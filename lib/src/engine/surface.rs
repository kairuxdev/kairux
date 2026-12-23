//! Graphics surface: RGB framebuffer and low-level pixel
//! operations.
//!
//! It knows nothing about `View`, `Content`, layout, widgets or the
//! `FontManager`. Gamma blending of typographic masks does not
//! live here: Painter applies it with the received gamma mode.
//!
//! Coordinates: logical dimensions are integers (what
//! Layout measures and distributes); physical dimensions are stored
//! exactly and are normally `round(logical × density)`. A
//! resize by physical dimensions preserves those exact physical
//! dimensions even though dividing by the density may not be integral
//! (e.g. 1080 px at 2.75× ⇒ 393 logical), without forcing the
//! native window to an artificial size.
//!
//! Rounding policy: fill geometry transforms each
//! endpoint/edge with `round(value × density)` (halves
//! away from zero), so adjacent rectangles share edges
//! without gaps or overlaps; at densities 1 and 2 the
//! result is exact. Clip rectangles use the same
//! endpoint rounding plus a non-empty coverage guarantee
//! (KCP.01C): endpoint rounding alone could scale a
//! non-empty logical clip to an empty physical clip at
//! density < 1 (a 1px clip at x=10, density 0.75, rounds
//! to [8, 8)), erasing the clipped content, so an axis
//! that would collapse expands from `floor(min × density)`
//! to cover the origin+size fill extent of the same
//! bounds. Full floor/ceil clip expansion was evaluated
//! and rejected with evidence: it breaks scroll-blit
//! pixel identity (the blitted frame must stay
//! pixel-identical to a full render), while the guarantee
//! changes pixels only where content was previously —
//! incorrectly — invisible. Callers clamp scaled clips
//! to the physical target.
use std::io::{self, Write};

use crate::Color;
use crate::core::{ColorA, Premultiplied, Rect, Transform2D};

/// Clipping rectangle in logical pixels. It is scaled to
/// physical pixels only at painting time.
#[derive(Clone, Copy)]
pub(crate) struct Clip {
    pub(crate) left: usize,
    pub(crate) top: usize,
    pub(crate) right: usize,
    pub(crate) bottom: usize,
}

impl Clip {
    /// Scales all edges to physical pixels by endpoint
    /// rounding, with the KCP.01C non-empty coverage
    /// guarantee: an axis whose logical range is non-empty
    /// but rounds to empty expands from
    /// `floor(min × density)` to cover the origin+size
    /// fill extent of the same bounds. Callers clamp the
    /// result to the physical target.
    pub(super) fn scaled_f32(self, density: f32) -> Self {
        let (left, right) = scaled_axis(self.left, self.right, density);
        let (top, bottom) = scaled_axis(self.top, self.bottom, density);
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Clamps the clip to a physical size. Necessary after scaling
    /// logical clips on surfaces whose physical dimensions
    /// are not divisible by the density (e.g. 873 logical ×
    /// 2.75 rounds to 2401 > 2400 exact physical).
    pub(super) fn clamped(self, width: usize, height: usize) -> Self {
        Self {
            left: self.left.min(width),
            top: self.top.min(height),
            right: self.right.min(width),
            bottom: self.bottom.min(height),
        }
    }

    pub(super) fn contains(self, x: usize, y: usize) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }

    pub(super) fn intersect(self, x: i128, y: i128, width: usize, height: usize) -> Option<Self> {
        let left = x.max(self.left as i128);
        let top = y.max(self.top as i128);
        let right = (x + width as i128).min(self.right as i128);
        let bottom = (y + height as i128).min(self.bottom as i128);
        (left < right && top < bottom).then_some(Self {
            left: left as usize,
            top: top as usize,
            right: right as usize,
            bottom: bottom as usize,
        })
    }
}

/// One entry of the backend clip stack: either an axis-aligned
/// logical clip or a transformed rect clip (rotated clips keep
/// their local rect + inverse transform for exact per-pixel
/// tests, plus their axis bounds for fast row skipping).
#[derive(Clone, Copy)]
pub(super) enum ClipRegion {
    Axis(Clip),
    Transformed {
        rect: Rect,
        inverse: Transform2D,
        bounds: Clip,
    },
}

impl ClipRegion {
    pub(super) fn axis_bounds(&self) -> Clip {
        match self {
            ClipRegion::Axis(clip) => *clip,
            ClipRegion::Transformed { bounds, .. } => *bounds,
        }
    }
}

/// Clip resolved for one draw call: the folded axis-aligned
/// bounds (for the fast painter paths) plus any rotated
/// regions (tested per pixel by the vector rasterizer).
#[derive(Clone)]
pub(super) struct EffectiveClip {
    pub(super) axis: Clip,
    pub(super) rotated: Vec<(Rect, Transform2D)>,
}

impl EffectiveClip {
    // Used by raster tests; kept as the canonical constructor.
    #[allow(dead_code)]
    pub(super) fn axis_only(axis: Clip) -> Self {
        Self {
            axis,
            rotated: Vec::new(),
        }
    }

    /// Folds a clip stack over the full logical rect.
    pub(super) fn from_stack(stack: &[ClipRegion], logical: (usize, usize)) -> Self {
        let mut axis = Clip {
            left: 0,
            top: 0,
            right: logical.0,
            bottom: logical.1,
        };
        let mut rotated = Vec::new();
        for region in stack {
            let bounds = region.axis_bounds();
            axis = Clip {
                left: axis.left.max(bounds.left),
                top: axis.top.max(bounds.top),
                right: axis.right.min(bounds.right),
                bottom: axis.bottom.min(bounds.bottom),
            };
            if let ClipRegion::Transformed { rect, inverse, .. } = region {
                rotated.push((*rect, *inverse));
            }
        }
        Self { axis, rotated }
    }
}

/// Maximum supported density (8×): covers any real screen
/// with margin (0.75×–4× in practice) and keeps dimension
/// calculations in ranges where `f64` is exact for
/// integer pixels. The total pixel count is also
/// validated with `checked_mul` before allocating.
pub(super) const MAX_DENSITY: f32 = 8.0;

/// Validates a fractional density without modifying anything.
pub(super) fn validate_density(density: f32) -> io::Result<()> {
    if density.is_finite() && density > 0.0 && density <= MAX_DENSITY {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "densidad inválida",
        ))
    }
}

/// `round(logical × density)` with a range check.
pub(super) fn physical_dimension(logical: usize, density: f32) -> Option<usize> {
    let scaled = (logical as f64 * f64::from(density)).round();
    if scaled.is_finite() && (0.0..18446744073709551616.0).contains(&scaled) {
        Some(scaled as usize)
    } else {
        None
    }
}

/// `round(physical / density)` with a range check.
pub(super) fn logical_dimension(physical: usize, density: f32) -> Option<usize> {
    let scaled = (physical as f64 / f64::from(density)).round();
    if scaled.is_finite() && (0.0..18446744073709551616.0).contains(&scaled) {
        Some(scaled as usize)
    } else {
        None
    }
}

/// Scaled size saturating to `usize::MAX` on overflow
/// (saturation semantics of the previous calculations).
pub(super) fn scaled_size(value: usize, density: f32) -> usize {
    physical_dimension(value, density).unwrap_or(usize::MAX)
}

/// `floor(value × density)`, used only by the clip
/// non-empty guarantee (KCP.01C). Products of a `usize`
/// logical value and a validated density (0 < d ≤ 8) are
/// finite in f64, and the float-to-int cast saturates.
pub(super) fn scaled_floor(value: usize, density: f32) -> usize {
    let scaled = (value as f64 * f64::from(density)).floor();
    if scaled > 0.0 { scaled as usize } else { 0 }
}

/// Rounds one clip axis to physical pixels, expanding a
/// collapsed non-empty range so it still covers what the
/// origin+size fill model would paint for the same bounds
/// (`round(min × density)` origin, `round(width ×
/// density)` size), starting at `floor(min × density)`
/// (KCP.01C). An empty logical range stays empty, and
/// non-collapsed axes keep plain endpoint rounding.
fn scaled_axis(min: usize, max: usize, density: f32) -> (usize, usize) {
    let (lo, hi) = (scaled_size(min, density), scaled_size(max, density));
    if min < max && lo >= hi {
        let lo = scaled_floor(min, density);
        let fill_end = scaled_size(min, density).saturating_add(scaled_size(max - min, density));
        (lo, fill_end.max(lo + 1))
    } else {
        (lo, hi)
    }
}

/// Scaled and rounded signed coordinate.
pub(super) fn scaled_coord(value: i128, density: f32) -> i128 {
    (value as f64 * f64::from(density)).round() as i128
}

/// 8-bit-per-channel RGB buffer, in row order, with
/// integer logical dimensions, exact physical dimensions
/// and fractional density.
pub(super) struct Surface {
    logical_width: usize,
    logical_height: usize,
    physical_width: usize,
    physical_height: usize,
    density: f32,
    pixels: Vec<Color>,
    background: Color,
}

impl Surface {
    pub(super) fn new(width: usize, height: usize, background: Color) -> io::Result<Self> {
        let count = Self::pixel_count(width, height)?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(count).map_err(io::Error::other)?;
        pixels.resize(count, background);
        Ok(Self {
            logical_width: width,
            logical_height: height,
            physical_width: width,
            physical_height: height,
            density: 1.0,
            pixels,
            background,
        })
    }

    fn pixel_count(width: usize, height: usize) -> io::Result<usize> {
        if width == 0 || height == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "superficie vacía",
            ));
        }
        width.checked_mul(height).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "superficie demasiado grande")
        })
    }

    fn too_large() -> io::Error {
        io::Error::new(io::ErrorKind::InvalidInput, "superficie demasiado grande")
    }

    /// Sets the logical dimensions with a fractional density
    /// (validated, with the physical count checked before
    /// modifying the current surface).
    #[allow(dead_code)] // Surface-parity API validated by unit tests; layers use resize_physical
    pub(super) fn resize_with_density(
        &mut self,
        width: usize,
        height: usize,
        density: f32,
    ) -> io::Result<()> {
        validate_density(density)?;
        let physical_width = physical_dimension(width, density).ok_or_else(Self::too_large)?;
        let physical_height = physical_dimension(height, density).ok_or_else(Self::too_large)?;
        self.resize_checked(width, height, physical_width, physical_height, density)
    }

    /// Sets by exact physical dimensions (e.g. a native
    /// window of 1080×2400 at 2.75×): the logical dimensions are
    /// derived by rounding `physical / density` and may not
    /// exactly reconstruct the physical dimensions when fed back.
    #[allow(dead_code)] // Surface-parity API validated by unit tests; layers use resize_physical
    pub(super) fn resize_physical_with_density(
        &mut self,
        physical_width: usize,
        physical_height: usize,
        density: f32,
    ) -> io::Result<()> {
        validate_density(density)?;
        let width = logical_dimension(physical_width, density).ok_or_else(Self::too_large)?;
        let height = logical_dimension(physical_height, density).ok_or_else(Self::too_large)?;
        self.resize_checked(width, height, physical_width, physical_height, density)
    }

    fn resize_checked(
        &mut self,
        width: usize,
        height: usize,
        physical_width: usize,
        physical_height: usize,
        density: f32,
    ) -> io::Result<()> {
        // Empty-size validation over both geometries before touching anything.
        Self::pixel_count(width, height)?;
        let count = Self::pixel_count(physical_width, physical_height)?;
        if (width, height, physical_width, physical_height, density)
            == (
                self.logical_width,
                self.logical_height,
                self.physical_width,
                self.physical_height,
                self.density,
            )
        {
            return Ok(());
        }
        self.pixels
            .try_reserve(count.saturating_sub(self.pixels.len()))
            .map_err(io::Error::other)?;
        // Resize-only path: preserve existing pixels so the previous frame is
        // not erased before the next render paints over it. This avoids the
        // visible flicker of a solid background color during window resize.
        // New pixels (when the surface grows) are initialized with `background`;
        // existing pixels are kept intact.
        self.pixels.resize(count, self.background);
        self.logical_width = width;
        self.logical_height = height;
        self.physical_width = physical_width;
        self.physical_height = physical_height;
        self.density = density;
        Ok(())
    }

    /// Logical dimensions.
    pub(super) fn dimensions(&self) -> (usize, usize) {
        (self.logical_width, self.logical_height)
    }

    pub(super) fn density(&self) -> f32 {
        self.density
    }

    /// Exact physical dimensions of the buffer returned by `pixels`.
    pub(super) fn pixel_dimensions(&self) -> (usize, usize) {
        (self.physical_width, self.physical_height)
    }

    pub(super) fn pixels(&self) -> &[Color] {
        &self.pixels
    }

    pub(super) fn pixels_mut(&mut self) -> &mut [Color] {
        &mut self.pixels
    }

    pub(super) fn background(&self) -> Color {
        self.background
    }

    /// Fills the surface with a given color (the CPU backend's
    /// Clear command).
    pub(super) fn fill_all(&mut self, color: Color) {
        self.pixels.fill(color);
    }

    pub(super) fn fill_pixels(&mut self, clip: Clip, color: Color) {
        for row in clip.top..clip.bottom {
            let offset = row * self.pixel_dimensions().0;
            self.pixels[offset + clip.left..offset + clip.right].fill(color);
        }
    }

    /// Blends a color onto a pixel with direct sRGB coverage.
    pub(super) fn blend(&mut self, x: usize, y: usize, color: Color, coverage: u8) {
        let width = self.pixel_dimensions().0;
        let target = &mut self.pixels[y * width + x];
        *target = target.mix(color, coverage);
    }

    /// Low-level access to a physical pixel; the caller
    /// guarantees it is inside the buffer (via `Clip`).
    pub(super) fn pixel_mut(&mut self, x: usize, y: usize) -> &mut Color {
        let width = self.pixel_dimensions().0;
        &mut self.pixels[y * width + x]
    }

    pub(super) fn write_ppm(&self, mut output: impl Write) -> io::Result<()> {
        let (width, height) = self.pixel_dimensions();
        write!(output, "P6\n{width} {height}\n255\n")?;
        for &Color(red, green, blue) in &self.pixels {
            output.write_all(&[red, green, blue])?;
        }
        output.flush()
    }

    /// Presents two rows of pixels per line in an ANSI truecolor terminal.
    pub(super) fn write_terminal(&self, mut output: impl Write) -> io::Result<()> {
        let (width, height) = self.pixel_dimensions();
        for y in (0..height).step_by(2) {
            let mut previous = None;
            for x in 0..width {
                let Color(r, g, b) = self.pixels[y * width + x];
                let Color(br, bg, bb) = if y + 1 < height {
                    self.pixels[(y + 1) * width + x]
                } else {
                    self.background
                };
                let colors = (r, g, b, br, bg, bb);
                if previous != Some(colors) {
                    write!(output, "\x1b[38;2;{r};{g};{b};48;2;{br};{bg};{bb}m")?;
                    previous = Some(colors);
                }
                write!(output, "▀")?;
            }
            writeln!(output, "\x1b[0m")?;
        }
        output.flush()
    }
}

/// RGBA8 surface with premultiplied storage (Phase 03).
///
/// The main framebuffer deliberately stays RGB8 (hosts and PPM
/// consume it directly; migrating it was measured as unjustified
/// in the phase report). This surface exists where true
/// intermediate transparency must be preserved — compositing
/// translucent layers without flattening to opaque — and as
/// the validation target for alpha values (PAM export).
/// Geometry/density rules mirror `Surface` exactly.
pub(super) struct RgbaSurface {
    logical_width: usize,
    logical_height: usize,
    physical_width: usize,
    physical_height: usize,
    density: f32,
    pixels: Vec<Premultiplied>,
    background: Premultiplied,
}

// The density-based constructors/accessors below mirror
// `Surface` and are exercised by unit tests (PAM alpha
// validation); the layer path uses the physical-size API.
#[allow(dead_code)]
impl RgbaSurface {
    /// Transparent surface of an exact physical size (layer
    /// targets and the surface pool; density stays 1.0 because
    /// layer geometry is already in physical pixels).
    pub(super) fn new_transparent_physical(width: usize, height: usize) -> io::Result<Self> {
        Self::new(width, height, ColorA::default())
    }

    /// Resizes to an exact physical size and clears to
    /// transparent (pool reuse path).
    pub(super) fn resize_physical(&mut self, width: usize, height: usize) -> io::Result<()> {
        let count = Surface::pixel_count(width, height)?;
        self.pixels
            .try_reserve(count.saturating_sub(self.pixels.len()))
            .map_err(io::Error::other)?;
        self.pixels.resize(count, Premultiplied::TRANSPARENT);
        self.pixels.fill(Premultiplied::TRANSPARENT);
        self.logical_width = width;
        self.logical_height = height;
        self.physical_width = width;
        self.physical_height = height;
        self.density = 1.0;
        self.background = Premultiplied::TRANSPARENT;
        Ok(())
    }

    /// Clears every pixel to transparent black.
    pub(super) fn clear_transparent(&mut self) {
        self.pixels.fill(Premultiplied::TRANSPARENT);
    }

    /// Row-major premultiplied pixels (stride = physical width).
    pub(super) fn pixels(&self) -> &[Premultiplied] {
        &self.pixels
    }

    pub(super) fn pixels_mut(&mut self) -> &mut [Premultiplied] {
        &mut self.pixels
    }

    /// Bytes held by the pixel buffer.
    pub(super) fn byte_len(&self) -> usize {
        self.pixels.len() * core::mem::size_of::<Premultiplied>()
    }

    pub(super) fn premult_at(&self, x: usize, y: usize) -> Premultiplied {
        if x < self.physical_width && y < self.physical_height {
            self.pixels[y * self.physical_width + x]
        } else {
            Premultiplied::TRANSPARENT
        }
    }

    pub(super) fn set_premult(&mut self, x: usize, y: usize, value: Premultiplied) {
        if x < self.physical_width && y < self.physical_height {
            self.pixels[y * self.physical_width + x] = value;
        }
    }

    /// Blends one premultiplied source pixel under `mode`.
    /// Out-of-bounds writes are ignored.
    pub(super) fn blend_pixel(
        &mut self,
        x: usize,
        y: usize,
        source: Premultiplied,
        mode: crate::core::BlendMode,
    ) {
        if x < self.physical_width && y < self.physical_height {
            let index = y * self.physical_width + x;
            self.pixels[index] = source.blend(mode, self.pixels[index]);
        }
    }

    /// Multiplies every channel by `factor`/255 (group opacity
    /// and mask factors, applied exactly once per pixel).
    pub(super) fn scale_alpha(&mut self, factor: u8) {
        if factor == 255 {
            return;
        }
        for pixel in &mut self.pixels {
            *pixel = pixel.scaled(factor);
        }
    }
    pub(super) fn new(width: usize, height: usize, background: ColorA) -> io::Result<Self> {
        let count = Surface::pixel_count(width, height)?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(count).map_err(io::Error::other)?;
        let bg = background.premultiplied();
        pixels.resize(count, bg);
        Ok(Self {
            logical_width: width,
            logical_height: height,
            physical_width: width,
            physical_height: height,
            density: 1.0,
            pixels,
            background: bg,
        })
    }

    #[allow(dead_code)] // Surface-parity API validated by unit tests; layers use resize_physical
    pub(super) fn resize_with_density(
        &mut self,
        width: usize,
        height: usize,
        density: f32,
    ) -> io::Result<()> {
        validate_density(density)?;
        let physical_width = physical_dimension(width, density)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "surface too large"))?;
        let physical_height = physical_dimension(height, density)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "surface too large"))?;
        self.resize_checked(width, height, physical_width, physical_height, density)
    }

    #[allow(dead_code)] // Surface-parity API validated by unit tests; layers use resize_physical
    pub(super) fn resize_physical_with_density(
        &mut self,
        physical_width: usize,
        physical_height: usize,
        density: f32,
    ) -> io::Result<()> {
        validate_density(density)?;
        let width = logical_dimension(physical_width, density)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "surface too large"))?;
        let height = logical_dimension(physical_height, density)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "surface too large"))?;
        self.resize_checked(width, height, physical_width, physical_height, density)
    }

    fn resize_checked(
        &mut self,
        width: usize,
        height: usize,
        physical_width: usize,
        physical_height: usize,
        density: f32,
    ) -> io::Result<()> {
        Surface::pixel_count(width, height)?;
        let count = Surface::pixel_count(physical_width, physical_height)?;
        if (width, height, physical_width, physical_height, density)
            == (
                self.logical_width,
                self.logical_height,
                self.physical_width,
                self.physical_height,
                self.density,
            )
        {
            return Ok(());
        }
        self.pixels
            .try_reserve(count.saturating_sub(self.pixels.len()))
            .map_err(io::Error::other)?;
        // Resize-only path: preserve existing pixels so the previous frame is
        // not erased before the next render paints over it. This avoids the
        // visible flicker of a solid background color during window resize.
        // New pixels (when the surface grows) are initialized with `background`;
        // existing pixels are kept intact.
        self.pixels.resize(count, self.background);
        self.logical_width = width;
        self.logical_height = height;
        self.physical_width = physical_width;
        self.physical_height = physical_height;
        self.density = density;
        Ok(())
    }

    pub(super) fn dimensions(&self) -> (usize, usize) {
        (self.logical_width, self.logical_height)
    }

    pub(super) fn pixel_dimensions(&self) -> (usize, usize) {
        (self.physical_width, self.physical_height)
    }

    pub(super) fn density(&self) -> f32 {
        self.density
    }

    /// Straight-alpha pixel at physical coordinates, or `None`
    /// outside the buffer (no panics on bad coordinates).
    pub(super) fn pixel(&self, x: usize, y: usize) -> Option<ColorA> {
        (x < self.physical_width && y < self.physical_height)
            .then(|| self.pixels[y * self.physical_width + x].to_color_a())
    }

    /// Source-over blend of a premultiplied source at one pixel.
    /// Out-of-bounds writes are ignored.
    pub(super) fn blend_over(&mut self, x: usize, y: usize, source: Premultiplied) {
        if x >= self.physical_width || y >= self.physical_height {
            return;
        }
        let index = y * self.physical_width + x;
        self.pixels[index] = source.source_over(self.pixels[index]);
    }

    /// Composites the whole surface over an opaque background
    /// into an RGB `Surface` of the same physical size.
    pub(super) fn composite_over_rgb(
        &self,
        background: Color,
        out: &mut Surface,
    ) -> io::Result<()> {
        if out.pixel_dimensions() != self.pixel_dimensions() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "RGBA/RGB surface size mismatch",
            ));
        }
        for (index, pixel) in self.pixels.iter().enumerate() {
            let y = index / self.physical_width;
            let x = index % self.physical_width;
            *out.pixel_mut(x, y) = pixel.over_opaque(background);
        }
        Ok(())
    }

    /// Binary PAM (P7) with straight RGBA bytes — the alpha
    /// validation format (PPM cannot represent transparency).
    pub(super) fn write_pam(&self, mut output: impl Write) -> io::Result<()> {
        write!(
            output,
            "P7\nWIDTH {}\nHEIGHT {}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n",
            self.physical_width, self.physical_height
        )?;
        for pixel in &self.pixels {
            let straight = pixel.to_color_a();
            output.write_all(&[straight.r, straight.g, straight.b, straight.a])?;
        }
        output.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// KCP.01C: endpoint rounding can collapse a non-empty
    /// logical clip to an empty physical clip ([10, 11) at
    /// 0.75x rounds to [8, 8)); the guarantee expands the
    /// collapsed axis to the pixel at floor(min*density).
    /// Axes that do not collapse keep endpoint rounding.
    #[test]
    fn clip_scaling_is_conservative_and_never_empty() {
        let clip = Clip {
            left: 10,
            top: 5,
            right: 11,
            bottom: 9,
        }
        .scaled_f32(0.75);
        assert_eq!(
            (clip.left, clip.top, clip.right, clip.bottom),
            (7, 4, 9, 7),
            "x collapses (round 8..8) -> floor(10*.75)=7 .. fill end round(10*.75)+round(1*.75)=9; y rounds 4..7"
        );

        // Density 1 is the identity, and integer densities
        // scale exactly as before.
        let base = Clip {
            left: 3,
            top: 4,
            right: 9,
            bottom: 10,
        };
        let unit = base.scaled_f32(1.0);
        assert_eq!(
            (unit.left, unit.top, unit.right, unit.bottom),
            (3, 4, 9, 10)
        );
        let doubled = base.scaled_f32(2.0);
        assert_eq!(
            (doubled.left, doubled.top, doubled.right, doubled.bottom),
            (6, 8, 18, 20)
        );
    }

    #[test]
    fn new_surface_has_logical_and_physical_dimensions() {
        let surface = Surface::new(10, 6, Color(1, 2, 3)).unwrap();
        assert_eq!(surface.dimensions(), (10, 6));
        assert_eq!(surface.pixel_dimensions(), (10, 6));
        assert_eq!(surface.density(), 1.0);
        assert_eq!(surface.pixels().len(), 60);
        assert!(surface.pixels().iter().all(|&c| c == Color(1, 2, 3)));
    }

    #[test]
    fn resize_with_density_scales_physical_buffer_once() {
        let mut surface = Surface::new(10, 6, Color(9, 9, 9)).unwrap();
        surface.resize_with_density(10, 6, 2.0).unwrap();
        assert_eq!(surface.dimensions(), (10, 6));
        assert_eq!(surface.pixel_dimensions(), (20, 12));
        assert_eq!(surface.pixels().len(), 240);

        surface.resize_with_density(4, 3, 1.0).unwrap();
        assert_eq!(surface.pixel_dimensions(), (4, 3));
        assert_eq!(surface.pixels().len(), 12);
    }

    #[test]
    fn resize_to_same_size_preserves_pixels() {
        let mut surface = Surface::new(4, 4, Color(0, 0, 0)).unwrap();
        surface.blend(1, 1, Color(255, 255, 255), 255);
        surface.resize_with_density(4, 4, 1.0).unwrap();
        assert_eq!(surface.pixels()[5], Color(255, 255, 255));
    }

    #[test]
    fn resize_preserves_existing_pixels_and_fills_growth_with_background() {
        let mut surface = Surface::new(4, 4, Color(9, 9, 9)).unwrap();
        surface.blend(0, 0, Color(255, 255, 255), 255);
        surface.resize_with_density(6, 6, 1.0).unwrap();
        assert_eq!(surface.pixels()[0], Color(255, 255, 255));
        assert_eq!(surface.pixels()[surface.pixels().len() - 1], Color(9, 9, 9));
        // Shrinking keeps the retained prefix and drops the rest.
        surface.resize_with_density(2, 2, 1.0).unwrap();
        assert_eq!(surface.pixels().len(), 4);
        assert_eq!(surface.pixels()[0], Color(255, 255, 255));

        let mut rgba = RgbaSurface::new(4, 4, ColorA::new(9, 9, 9, 255)).unwrap();
        rgba.blend_over(0, 0, ColorA::new(255, 255, 255, 255).premultiplied());
        rgba.resize_with_density(6, 6, 1.0).unwrap();
        assert_eq!(
            rgba.pixels()[0],
            ColorA::new(255, 255, 255, 255).premultiplied()
        );
        assert_eq!(
            rgba.pixels()[rgba.pixels().len() - 1],
            ColorA::new(9, 9, 9, 255).premultiplied()
        );
    }

    #[test]
    fn reject_invalid_dimensions_and_density() {
        assert!(Surface::new(0, 4, Color(0, 0, 0)).is_err());
        assert!(Surface::new(4, 0, Color(0, 0, 0)).is_err());
        let mut surface = Surface::new(4, 4, Color(0, 0, 0)).unwrap();
        surface.blend(1, 1, Color(255, 255, 255), 255);
        for density in [0.0, -1.0, f32::NAN, f32::INFINITY, 9.0] {
            assert!(
                surface.resize_with_density(4, 4, density).is_err(),
                "density {density} must be rejected"
            );
            assert!(surface.resize_physical_with_density(8, 8, density).is_err());
        }
        assert!(surface.resize_with_density(0, 4, 1.0).is_err());
        assert!(surface.resize_with_density(usize::MAX, 2, 1.0).is_err());
        assert!(surface.resize_physical_with_density(0, 8, 1.0).is_err());
        // Nothing changed: dimensions, density and contents intact.
        assert_eq!(surface.dimensions(), (4, 4));
        assert_eq!(surface.pixel_dimensions(), (4, 4));
        assert_eq!(surface.density(), 1.0);
        assert_eq!(surface.pixels()[5], Color(255, 255, 255));
    }

    #[test]
    fn fractional_densities_round_physical_dimensions() {
        // (density, physical size of 10×6 rounding each axis)
        let cases = [
            (0.75, (8, 5)),
            (1.0, (10, 6)),
            (1.25, (13, 8)),
            (1.5, (15, 9)),
            (2.0, (20, 12)),
            (2.625, (26, 16)),
            (2.75, (28, 17)),
            (3.0, (30, 18)),
            (4.0, (40, 24)),
        ];
        for (density, expected) in cases {
            let mut surface = Surface::new(10, 6, Color(0, 0, 0)).unwrap();
            surface.resize_with_density(10, 6, density).unwrap();
            assert_eq!(surface.dimensions(), (10, 6), "density {density}");
            assert_eq!(surface.pixel_dimensions(), expected, "density {density}");
            assert_eq!(surface.density(), density);
            assert_eq!(surface.pixels().len(), expected.0 * expected.1);
        }
    }

    #[test]
    fn resize_by_physical_dimensions_preserves_them_exactly() {
        // 1080×2400 physical panel at 2.75×: derived logical sizes.
        let mut surface = Surface::new(10, 6, Color(0, 0, 0)).unwrap();
        surface
            .resize_physical_with_density(1080, 2400, 2.75)
            .unwrap();
        assert_eq!(surface.pixel_dimensions(), (1080, 2400));
        assert_eq!(surface.dimensions(), (393, 873));
        assert_eq!(surface.pixels().len(), 1080 * 2400);
    }

    #[test]
    fn rgba_surface_blends_and_validates_alpha() {
        let mut surface = RgbaSurface::new(10, 6, ColorA::new(0, 0, 0, 0)).unwrap();
        assert_eq!(surface.pixel_dimensions(), (10, 6));
        assert_eq!(surface.pixel(0, 0), Some(ColorA::new(0, 0, 0, 0)));
        assert_eq!(surface.pixel(10, 0), None);
        // Half-transparent white over transparent black: straight
        // white at alpha 128, stored premultiplied.
        surface.blend_over(2, 2, ColorA::new(255, 255, 255, 128).premultiplied());
        assert_eq!(surface.pixel(2, 2), Some(ColorA::new(255, 255, 255, 128)));
        // A second identical layer over it: alpha rises to ~192,
        // color stays white (premultiplied accumulation).
        surface.blend_over(2, 2, ColorA::new(255, 255, 255, 128).premultiplied());
        let layered = surface.pixel(2, 2).unwrap();
        assert!((190..=194).contains(&layered.a), "alpha={}", layered.a);
        assert_eq!(layered.rgb(), Color(255, 255, 255));
        // Out-of-bounds writes are ignored, never panic.
        surface.blend_over(999, 999, Premultiplied::TRANSPARENT);
    }

    #[test]
    fn rgba_surface_composites_over_rgb_and_writes_pam() {
        let mut surface = RgbaSurface::new(4, 2, ColorA::new(0, 0, 0, 0)).unwrap();
        surface.blend_over(1, 0, ColorA::new(255, 0, 0, 128).premultiplied());
        let mut rgb = Surface::new(4, 2, Color(0, 0, 0)).unwrap();
        surface
            .composite_over_rgb(Color(0, 0, 0), &mut rgb)
            .unwrap();
        assert_eq!(rgb.pixels()[1], Color(128, 0, 0));
        assert_eq!(rgb.pixels()[0], Color(0, 0, 0));

        let mut pam = Vec::new();
        surface.write_pam(&mut pam).unwrap();
        let header = b"P7\nWIDTH 4\nHEIGHT 2\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n";
        assert!(pam.starts_with(header), "cabecera PAM inesperada");
        assert_eq!(pam.len(), header.len() + 4 * 2 * 4);
        // Pixel (1,0): straight red at alpha 128.
        let offset = header.len() + 4;
        assert_eq!(&pam[offset..offset + 4], &[255, 0, 0, 128]);
    }

    #[test]
    fn rgba_surface_resize_validates_density() {
        let mut surface = RgbaSurface::new(10, 6, ColorA::new(0, 0, 0, 0)).unwrap();
        surface.resize_with_density(10, 6, 2.0).unwrap();
        assert_eq!(surface.pixel_dimensions(), (20, 12));
        assert_eq!(surface.dimensions(), (10, 6));
        assert!(surface.resize_with_density(10, 6, f32::NAN).is_err());
        assert_eq!(surface.pixel_dimensions(), (20, 12));
    }

    #[test]
    fn density_change_with_same_physical_size_is_detected_by_state() {
        // 4×4 logical at 1.0 → 1.1: physical size rounds to the same value (4), the
        // stored density does change (used by the typographic manager).
        let mut surface = Surface::new(4, 4, Color(0, 0, 0)).unwrap();
        surface.resize_with_density(4, 4, 1.1).unwrap();
        assert_eq!(surface.density(), 1.1);
        assert_eq!(surface.pixel_dimensions(), (4, 4));
    }
}
