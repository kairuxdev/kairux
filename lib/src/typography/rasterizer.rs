use std::fmt;

use super::gvar;
use super::{
    AlignmentZone, FontParseError, FontParser, Glyph, GlyphId, GlyphMetrics, HintAxis, Hinting,
    HintingConfig, HintingMode, RasterConfig, RasterQuality, SubpixelOffset, bitmap, color,
};

const MAX_DIMENSION: usize = 4096;
pub(super) const MAX_POINTS: usize = 8192;
const MAX_EDGES: usize = 32768;

const MAX_COMPOSITE_DEPTH: usize = 16;
const MAX_COMPONENTS: usize = 256;

// TrueType composite glyph flags.
const ARG_1_AND_2_ARE_WORDS: u16 = 0x0001;
const ARGS_ARE_XY_VALUES: u16 = 0x0002;
const WE_HAVE_A_SCALE: u16 = 0x0008;
const MORE_COMPONENTS: u16 = 0x0020;
const WE_HAVE_AN_X_AND_Y_SCALE: u16 = 0x0040;
const WE_HAVE_A_TWO_BY_TWO: u16 = 0x0080;
const WE_HAVE_INSTRUCTIONS: u16 = 0x0100;
const USE_MY_METRICS: u16 = 0x0200;
const SCALED_COMPONENT_OFFSET: u16 = 0x0800;
const UNSCALED_COMPONENT_OFFSET: u16 = 0x1000;

#[derive(Debug)]
pub enum RasterError {
    Parse(FontParseError),
    InvalidOutline,
    InvalidSize,
    UnsupportedComposite,
    LimitExceeded,
    InvalidCoverage,
    InvalidConfig,
}

impl fmt::Display for RasterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(error) => write!(f, "{error}"),
            Self::InvalidOutline => write!(f, "Invalid glyph outline"),
            Self::InvalidSize => write!(f, "Invalid font size"),
            Self::UnsupportedComposite => {
                write!(f, "Unsupported composite glyph feature")
            }
            Self::LimitExceeded => {
                write!(f, "Rasterization limit exceeded")
            }
            Self::InvalidCoverage => write!(f, "Invalid glyph coverage"),
            Self::InvalidConfig => write!(f, "Invalid raster configuration"),
        }
    }
}

impl std::error::Error for RasterError {}

impl From<FontParseError> for RasterError {
    fn from(error: FontParseError) -> Self {
        Self::Parse(error)
    }
}

/// Vector point of a glyph outline. Off-curve points are
/// quadratic controls in `glyf` fonts and pairs of cubic
/// controls in CFF fonts.
#[derive(Debug, Clone, Copy)]
pub(super) struct Point {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) on_curve: bool,
}

impl Point {
    fn midpoint(self, other: Self) -> Self {
        Self {
            x: (self.x + other.x) * 0.5,
            y: (self.y + other.y) * 0.5,
            on_curve: true,
        }
    }
}

/// Affine transform.
#[derive(Debug, Clone, Copy)]
pub(super) struct Transform {
    pub(super) xx: f32,
    pub(super) xy: f32,
    pub(super) yx: f32,
    pub(super) yy: f32,
    pub(super) dx: f32,
    pub(super) dy: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            xx: 1.0,
            xy: 0.0,
            yx: 0.0,
            yy: 1.0,
            dx: 0.0,
            dy: 0.0,
        }
    }
}

impl Transform {
    pub(super) fn map(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.xx * x + self.xy * y + self.dx,
            self.yx * x + self.yy * y + self.dy,
        )
    }

    fn apply(&self, point: Point) -> Point {
        let (x, y) = self.map(point.x, point.y);
        Point { x, y, ..point }
    }

    /// The transform that applies `inner` first.
    pub(super) fn concat(&self, inner: &Self) -> Self {
        let (dx, dy) = self.map(inner.dx, inner.dy);
        Self {
            xx: self.xx * inner.xx + self.xy * inner.yx,
            xy: self.xx * inner.xy + self.xy * inner.yy,
            yx: self.yx * inner.xx + self.yy * inner.yx,
            yy: self.yx * inner.xy + self.yy * inner.yy,
            dx,
            dy,
        }
    }

    pub(super) fn inverse(&self) -> Option<Self> {
        let determinant = self.xx * self.yy - self.xy * self.yx;
        if !determinant.is_normal() {
            return None;
        }
        let linear = Self {
            xx: self.yy / determinant,
            xy: -self.xy / determinant,
            yx: -self.yx / determinant,
            yy: self.xx / determinant,
            dx: 0.0,
            dy: 0.0,
        };
        let (dx, dy) = linear.map(-self.dx, -self.dy);
        Some(Self { dx, dy, ..linear })
    }
}

/// Line segment generated during rasterization.
#[derive(Debug, Clone, Copy)]
struct Edge {
    start: Point,
    end: Point,
}

/// Sequential outline reader.
struct OutlineReader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> OutlineReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn u8(&mut self) -> Result<u8, RasterError> {
        let value = self
            .data
            .get(self.position)
            .copied()
            .ok_or(RasterError::InvalidOutline)?;

        self.position += 1;

        Ok(value)
    }

    fn u16(&mut self) -> Result<u16, RasterError> {
        Ok(u16::from_be_bytes([self.u8()?, self.u8()?]))
    }

    fn i16(&mut self) -> Result<i16, RasterError> {
        Ok(self.u16()? as i16)
    }

    fn i8(&mut self) -> Result<i8, RasterError> {
        Ok(self.u8()? as i8)
    }

    fn f2dot14(&mut self) -> Result<f32, RasterError> {
        Ok(f32::from(self.i16()?) / 16384.0)
    }

    fn skip(&mut self, length: usize) -> Result<(), RasterError> {
        let end = self
            .position
            .checked_add(length)
            .ok_or(RasterError::InvalidOutline)?;

        if end > self.data.len() {
            return Err(RasterError::InvalidOutline);
        }

        self.position = end;

        Ok(())
    }
}

/// Component of a composite glyph.
struct Component {
    glyph: GlyphId,
    flags: u16,
    args: (i32, i32),
    /// Without the offset.
    transform: Transform,
}

impl Component {
    fn read_all(data: &[u8]) -> Result<Vec<Self>, RasterError> {
        let mut reader = OutlineReader::new(data);
        reader.skip(10)?;
        let mut components = Vec::new();
        let mut has_instructions = false;
        loop {
            if components.len() >= MAX_COMPONENTS {
                return Err(RasterError::LimitExceeded);
            }
            let flags = reader.u16()?;
            let glyph = GlyphId(reader.u16()?);
            let words = flags & ARG_1_AND_2_ARE_WORDS != 0;
            let xy_values = flags & ARGS_ARE_XY_VALUES != 0;
            let args = match (words, xy_values) {
                (true, true) => (i32::from(reader.i16()?), i32::from(reader.i16()?)),
                (false, true) => (i32::from(reader.i8()?), i32::from(reader.i8()?)),
                (true, false) => (i32::from(reader.u16()?), i32::from(reader.u16()?)),
                (false, false) => (i32::from(reader.u8()?), i32::from(reader.u8()?)),
            };
            let mut transform = Transform::default();
            match flags & (WE_HAVE_A_SCALE | WE_HAVE_AN_X_AND_Y_SCALE | WE_HAVE_A_TWO_BY_TWO) {
                0 => {}
                WE_HAVE_A_SCALE => {
                    let scale = reader.f2dot14()?;
                    transform.xx = scale;
                    transform.yy = scale;
                }
                WE_HAVE_AN_X_AND_Y_SCALE => {
                    transform.xx = reader.f2dot14()?;
                    transform.yy = reader.f2dot14()?;
                }
                WE_HAVE_A_TWO_BY_TWO => {
                    transform.xx = reader.f2dot14()?;
                    transform.yx = reader.f2dot14()?;
                    transform.xy = reader.f2dot14()?;
                    transform.yy = reader.f2dot14()?;
                }
                _ => return Err(RasterError::InvalidOutline),
            }
            if flags & SCALED_COMPONENT_OFFSET != 0 && flags & UNSCALED_COMPONENT_OFFSET != 0 {
                return Err(RasterError::InvalidOutline);
            }
            components.push(Self {
                glyph,
                flags,
                args,
                transform,
            });
            has_instructions |= flags & WE_HAVE_INSTRUCTIONS != 0;
            if flags & MORE_COMPONENTS == 0 {
                break;
            }
        }
        if has_instructions {
            let length = usize::from(reader.u16()?);
            reader.skip(length)?;
        }
        Ok(components)
    }

    /// Whether the arguments are an offset, not point numbers.
    fn has_offset(&self) -> bool {
        self.flags & ARGS_ARE_XY_VALUES != 0
    }
}

/// Reader of the simple and composite outlines of a `glyf`
/// font at its design position, with limits and cycle detection.
struct GlyfReader<'p, 'f> {
    parser: &'p FontParser<'f>,
    visited: Vec<GlyphId>,
    glyphs: usize,
    /// Horizontal origin of the glyph read last.
    origin: f32,
}

impl<'p, 'f> GlyfReader<'p, 'f> {
    fn new(parser: &'p FontParser<'f>) -> Self {
        Self {
            parser,
            visited: Vec::new(),
            glyphs: 0,
            origin: 0.0,
        }
    }

    fn read(mut self, id: GlyphId) -> Result<Vec<Vec<Point>>, RasterError> {
        let mut contours = self.contours(id)?;
        if self.origin != 0.0 {
            for point in contours.iter_mut().flatten() {
                point.x -= self.origin;
            }
        }
        Ok(contours)
    }

    /// Outline of a glyph in font units.
    fn contours(&mut self, id: GlyphId) -> Result<Vec<Vec<Point>>, RasterError> {
        if self.visited.len() >= MAX_COMPOSITE_DEPTH || self.glyphs >= MAX_COMPONENTS {
            return Err(RasterError::LimitExceeded);
        }
        if self.visited.contains(&id) {
            return Err(RasterError::InvalidOutline);
        }
        self.glyphs += 1;
        let data = self.parser.glyph_data(id)?;
        if data.is_empty() {
            self.origin = 0.0;
            return Ok(Vec::new());
        }
        match OutlineReader::new(data).i16()? {
            0.. => self.simple(id, data),
            -1 => {
                self.visited.push(id);
                let result = self.composite(id, data);
                self.visited.pop();
                result
            }
            _ => Err(RasterError::InvalidOutline),
        }
    }

    /// Displacements of the outline points. Sets the origin: the
    /// one that gives the outline its left side bearing, moved
    /// with the first phantom point.
    fn deltas(
        &mut self,
        id: GlyphId,
        data: &[u8],
        points: &[(f32, f32)],
        contours: &[usize],
    ) -> Result<Vec<(f32, f32)>, RasterError> {
        let x_min = OutlineReader { data, position: 2 }.i16()?;
        let bearing = self.parser.horizontal_metrics(id)?.left_side_bearing;
        self.origin = f32::from(x_min) - f32::from(bearing);
        let deltas = if self.parser.is_varied() {
            self.parser
                .point_deltas(id, &gvar::Outline { points, contours })?
        } else {
            Vec::new()
        };
        if let Some(left) = deltas.get(points.len()) {
            self.origin += left.0;
        }
        Ok(deltas)
    }

    fn simple(&mut self, id: GlyphId, data: &[u8]) -> Result<Vec<Vec<Point>>, RasterError> {
        let (mut points, endpoints) = Self::parse_simple(data)?;
        let positions: Vec<(f32, f32)> = points.iter().map(|point| (point.x, point.y)).collect();
        let deltas = self.deltas(id, data, &positions, &endpoints)?;
        for (point, delta) in points.iter_mut().zip(deltas) {
            point.x += delta.0;
            point.y += delta.1;
        }
        let mut contours = Vec::with_capacity(endpoints.len());
        let mut start = 0;
        for end in endpoints {
            contours.push(points[start..=end].to_vec());
            start = end + 1;
        }
        Ok(contours)
    }

    /// Joins the component outlines in font units.
    fn composite(&mut self, id: GlyphId, data: &[u8]) -> Result<Vec<Vec<Point>>, RasterError> {
        let components = Component::read_all(data)?;
        let offsets: Vec<(f32, f32)> = components
            .iter()
            .map(|component| match component.has_offset() {
                true => (component.args.0 as f32, component.args.1 as f32),
                false => (0.0, 0.0),
            })
            .collect();
        let deltas = self.deltas(id, data, &offsets, &[])?;
        let mut origin = self.origin;
        let mut contours: Vec<Vec<Point>> = Vec::new();
        let mut total_points = 0_usize;
        for (index, component) in components.iter().enumerate() {
            let mut transform = component.transform;
            let mut outline = self.contours(component.glyph)?;
            if component.flags & USE_MY_METRICS != 0 {
                origin = self.origin;
            }
            total_points += outline.iter().map(Vec::len).sum::<usize>();
            if total_points > MAX_POINTS {
                return Err(RasterError::LimitExceeded);
            }
            if component.has_offset() {
                let delta = deltas.get(index).copied().unwrap_or_default();
                let (x, y) = (offsets[index].0 + delta.0, offsets[index].1 + delta.1);
                if component.flags & SCALED_COMPONENT_OFFSET != 0 {
                    transform.dx = transform.xx * x + transform.xy * y;
                    transform.dy = transform.yx * x + transform.yy * y;
                } else {
                    transform.dx = x;
                    transform.dy = y;
                }
            } else {
                let point = |contours: &[Vec<Point>], index: i32| {
                    contours
                        .iter()
                        .flatten()
                        .nth(index as usize)
                        .copied()
                        .ok_or(RasterError::InvalidOutline)
                };
                let parent = point(&contours, component.args.0)?;
                let child = transform.apply(point(&outline, component.args.1)?);
                transform.dx = parent.x - child.x;
                transform.dy = parent.y - child.y;
            }
            for point in outline.iter_mut().flatten() {
                *point = transform.apply(*point);
                if !point.x.is_finite() || !point.y.is_finite() {
                    return Err(RasterError::InvalidOutline);
                }
            }
            contours.extend(outline);
        }
        self.origin = origin;
        Ok(contours)
    }

    /// Parses the simple outlines of the glyf table: the points
    /// and the index of the last one of each contour.
    fn parse_simple(data: &[u8]) -> Result<(Vec<Point>, Vec<usize>), RasterError> {
        let mut reader = OutlineReader::new(data);

        let contour_count = reader.i16()?;

        if contour_count < 0 {
            return Err(RasterError::InvalidOutline);
        }

        // Ignore the original bounding box.
        reader.skip(8)?;

        if contour_count == 0 {
            return Ok((Vec::new(), Vec::new()));
        }

        let contour_count = contour_count as usize;

        if contour_count > MAX_POINTS {
            return Err(RasterError::LimitExceeded);
        }

        let mut endpoints = Vec::with_capacity(contour_count);

        for _ in 0..contour_count {
            endpoints.push(usize::from(reader.u16()?));
        }

        if endpoints.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(RasterError::InvalidOutline);
        }

        let point_count = endpoints
            .last()
            .copied()
            .ok_or(RasterError::InvalidOutline)?
            + 1;

        if point_count > MAX_POINTS {
            return Err(RasterError::LimitExceeded);
        }

        // Ignore hinting instructions for now.
        let instruction_length = usize::from(reader.u16()?);

        reader.skip(instruction_length)?;

        let mut flags = Vec::with_capacity(point_count);

        while flags.len() < point_count {
            let flag = reader.u8()?;

            flags.push(flag);

            // REPEAT_FLAG
            if flag & 0x08 != 0 {
                let repeat = usize::from(reader.u8()?);

                if flags.len() + repeat > point_count {
                    return Err(RasterError::InvalidOutline);
                }

                flags.extend(std::iter::repeat_n(flag, repeat));
            }
        }

        let xs = Self::read_coordinates(&mut reader, &flags, 0x02, 0x10)?;

        let ys = Self::read_coordinates(&mut reader, &flags, 0x04, 0x20)?;

        let points: Vec<Point> = (0..point_count)
            .map(|index| Point {
                x: xs[index] as f32,
                y: ys[index] as f32,
                on_curve: flags[index] & 0x01 != 0,
            })
            .collect();

        Ok((points, endpoints))
    }

    /// Decodes TrueType delta coordinates.
    fn read_coordinates(
        reader: &mut OutlineReader<'_>,
        flags: &[u8],
        short_flag: u8,
        same_flag: u8,
    ) -> Result<Vec<i32>, RasterError> {
        let mut coordinates = Vec::with_capacity(flags.len());

        let mut current = 0_i32;

        for &flag in flags {
            let delta = if flag & short_flag != 0 {
                let value = i32::from(reader.u8()?);

                if flag & same_flag != 0 { value } else { -value }
            } else if flag & same_flag != 0 {
                0
            } else {
                i32::from(reader.i16()?)
            };

            current = current
                .checked_add(delta)
                .ok_or(RasterError::InvalidOutline)?;

            if i16::try_from(current).is_err() {
                return Err(RasterError::InvalidOutline);
            }

            coordinates.push(current);
        }

        Ok(coordinates)
    }
}

/// Contours of a glyph and the kind of curves they have.
pub(super) struct Outline {
    contours: Vec<Vec<Point>>,
    cubic: bool,
}

/// Coverage of an area. `top` is its upper edge, upward from
/// the baseline.
pub(super) struct Mask {
    pub(super) left: i32,
    pub(super) top: i32,
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) coverage: Vec<u8>,
}

impl Outline {
    /// Reads a glyph in font units.
    pub(super) fn read(parser: &FontParser<'_>, id: GlyphId) -> Result<Self, RasterError> {
        let cff = parser.cff();
        let contours = match cff {
            Some((font, table)) => font.contours(table, id.0)?,
            None => GlyfReader::new(parser).read(id)?,
        };
        Ok(Self {
            contours,
            cubic: cff.is_some(),
        })
    }

    pub(super) fn transformed(mut self, transform: &Transform) -> Self {
        for point in self.contours.iter_mut().flatten() {
            *point = transform.apply(*point);
        }
        self
    }

    /// Left, bottom, right and top of the points, control points
    /// included; `None` for an empty outline.
    pub(super) fn bounds(&self) -> Option<[f32; 4]> {
        let mut points = self.contours.iter().flatten();
        let first = points.next()?;
        let start = [first.x, first.y, first.x, first.y];
        Some(points.fold(start, |bounds, point| {
            [
                bounds[0].min(point.x),
                bounds[1].min(point.y),
                bounds[2].max(point.x),
                bounds[3].max(point.y),
            ]
        }))
    }

    fn edges(&self, config: &RasterConfig) -> Result<Vec<Edge>, RasterError> {
        let flatten = if self.cubic {
            Rasterizer::flatten_cubic_contour
        } else {
            Rasterizer::flatten_contour
        };
        let mut edges = Vec::new();
        for contour in &self.contours {
            flatten(
                contour,
                &mut edges,
                config.curve_tolerance(),
                config.max_curve_depth(),
            )?;
        }
        Ok(edges)
    }

    /// Coverage inside an area given by its left and upper edges,
    /// width and height.
    pub(super) fn mask(
        &self,
        config: &RasterConfig,
        area: (i32, i32, usize, usize),
    ) -> Result<Mask, RasterError> {
        let edges = self.edges(config)?;
        let (area_left, area_top) = (area.0 as f32, area.1 as f32);
        let (area_right, area_bottom) = (area_left + area.2 as f32, area_top - area.3 as f32);
        let (left, bottom, right, top) = Rasterizer::bounds(&edges);
        let (left, right) = (left.max(area_left), right.min(area_right));
        let (bottom, top) = (bottom.max(area_bottom), top.min(area_top));
        // Also false for coordinates that are not numbers.
        if !(left < right && bottom < top) {
            return Ok(Mask {
                left: area.0,
                top: area.1,
                width: 0,
                height: 0,
                coverage: Vec::new(),
            });
        }
        let (width, height) = ((right - left) as usize, (top - bottom) as usize);
        Ok(Mask {
            left: left as i32,
            top: top as i32,
            width,
            height,
            coverage: Rasterizer::generate_coverage(
                &edges,
                left,
                top,
                width,
                height,
                config.samples(),
            ),
        })
    }
}

/// Kairux typographic rasterizer.
pub struct Rasterizer;

impl Rasterizer {
    /// Rasterizes a glyph at a specific size.
    ///
    /// The size and the resulting metrics are expressed
    /// in physical pixels.
    ///
    /// This method preserves the historical behaviour:
    /// it is equivalent to `RasterQuality::Balanced` (4 × 4 samples,
    /// curve tolerance of 0.125 px and depth 12),
    /// with no subpixel shift and no hinting.
    pub fn rasterize(
        parser: &FontParser<'_>,
        id: GlyphId,
        size: f32,
    ) -> Result<Glyph, RasterError> {
        Self::rasterize_with_config(
            parser,
            id,
            size,
            &RasterConfig::new(RasterQuality::Balanced),
            SubpixelOffset::ZERO,
            &HintingConfig::new(HintingMode::None),
        )
    }

    /// Rasterizes a glyph with an explicit configuration.
    ///
    /// `size` is expressed in physical pixels. The geometry is
    /// scaled from font units (positive Y upward,
    /// origin at the glyph origin on the
    /// baseline), geometric hinting is applied if active
    /// for that size, it is translated once by
    /// `offset`, and then flattened and supersampled.
    ///
    /// `offset` follows the `SubpixelPosition` convention:
    /// physical screen pixels, +x to the right and +y
    /// downward. When translating into the TrueType system (Y upward)
    /// the sign of Y is negated; inverting it would place the
    /// baseline 2·frac above its quantized position.
    ///
    /// The caller must draw the glyph at the integer position
    /// `pen + bearing`: the subpixel phase is already incorporated into
    /// the coverage and the bearings, so it must not
    /// be added again. `advance_x` never changes with
    /// quality, hinting or subpixel phase: it matches the
    /// advance from layout and kerning.
    pub fn rasterize_with_config(
        parser: &FontParser<'_>,
        id: GlyphId,
        size: f32,
        config: &RasterConfig,
        offset: SubpixelOffset,
        hinting: &HintingConfig,
    ) -> Result<Glyph, RasterError> {
        if !size.is_finite() || size <= 0.0 || size > MAX_DIMENSION as f32 {
            return Err(RasterError::InvalidSize);
        }

        // `RasterConfig` can only be built through the
        // `RasterQuality` levels, but the contract is validated
        // before using the derived values.
        if config.samples() == 0
            || config.samples() > 16
            || !config.curve_tolerance().is_finite()
            || config.curve_tolerance() <= 0.0
            || !hinting.is_valid()
        {
            return Err(RasterError::InvalidConfig);
        }

        let scale = parser.scale(size);
        let horizontal = parser.horizontal_metrics(id)?;

        let advance_x = f32::from(horizontal.advance_width) * scale;

        if let Some(canvas) = color::draw(parser, id, size, config, offset)? {
            return canvas
                .into_glyph(id, advance_x)
                .ok_or(RasterError::InvalidCoverage);
        }
        if let Some(canvas) = bitmap::draw(parser, id, size, offset)? {
            return canvas
                .into_glyph(id, advance_x)
                .ok_or(RasterError::InvalidCoverage);
        }
        if !parser.has_outlines() {
            return Self::empty_glyph(id, advance_x);
        }

        let mut outline = Outline::read(parser, id)?.transformed(&Transform {
            xx: scale,
            yy: scale,
            ..Transform::default()
        });

        // 1) Hinting in glyph space, before the subpixel
        //    phase: the variants of the same glyph share
        //    the adjustment and differ only in their translation.
        if hinting.is_enabled(size) {
            Self::apply_hinting(&mut outline.contours, parser, scale, size, hinting);
        }

        // 2) Subpixel phase, applied exactly once. `offset`
        //    comes from the physical screen position (+y
        //    downward, like `SubpixelPosition`); the TrueType
        //    system uses +y upward, so it is negated.
        let shift_x = offset.x();
        let shift_y = -offset.y();
        if shift_x != 0.0 || shift_y != 0.0 {
            for point in outline.contours.iter_mut().flatten() {
                point.x += shift_x;
                point.y += shift_y;
            }
        }

        let edges = outline.edges(config)?;

        if edges.is_empty() {
            return Self::empty_glyph(id, advance_x);
        }

        let (left, bottom, right, top) = Self::bounds(&edges);

        if [left, bottom, right, top]
            .iter()
            .any(|v| !v.is_finite() || v.abs() > 1_000_000.0)
        {
            return Err(RasterError::LimitExceeded);
        }
        let width = (right - left) as usize;
        let height = (top - bottom) as usize;

        if width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(RasterError::LimitExceeded);
        }

        width
            .checked_mul(height)
            .ok_or(RasterError::LimitExceeded)?;

        let coverage = Self::generate_coverage(&edges, left, top, width, height, config.samples());

        let metrics = GlyphMetrics {
            width,
            height,
            bearing_x: left as i32,
            bearing_y: top as i32,
            advance_x,
            advance_y: 0.0,
        };

        Glyph::new(id, metrics, coverage).ok_or(RasterError::InvalidCoverage)
    }

    /// Geometrically adjusts the scaled points to nearby
    /// alignment zones.
    ///
    /// The vertical zones are the baseline, the font's ascender and
    /// descender, and the upper and
    /// lower extremes of the glyph itself (cap heights, x-height,
    /// descenders and flat strokes). The horizontal ones are the
    /// left and right extremes; they are only applied when the
    /// mode admits that axis (`Light` preserves the X axis).
    /// `Hinting::align_coordinate` applies the effective intensity
    /// according to size and mode, and discards `advance_x`: the
    /// layout advance is not modified.
    fn apply_hinting(
        contours: &mut [Vec<Point>],
        parser: &FontParser<'_>,
        scale: f32,
        size: f32,
        hinting: &HintingConfig,
    ) {
        let mut left = f32::INFINITY;
        let mut bottom = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        let mut top = f32::NEG_INFINITY;

        for point in contours.iter().flatten() {
            left = left.min(point.x);
            bottom = bottom.min(point.y);
            right = right.max(point.x);
            top = top.max(point.y);
        }

        if !left.is_finite() || !bottom.is_finite() || !right.is_finite() || !top.is_finite() {
            return;
        }

        let metrics = parser.metrics();
        let ascender = f32::from(metrics.ascender) * scale;
        let descender = f32::from(metrics.descender) * scale;

        let mut vertical_zones = Hinting::vertical_zones(ascender, descender, None, None);

        for position in [top, bottom] {
            if let Some(zone) = AlignmentZone::snapped(position) {
                vertical_zones.push(zone);
            }
        }

        let mut horizontal_zones = Vec::with_capacity(2);

        for position in [left, right] {
            if let Some(zone) = AlignmentZone::snapped(position) {
                horizontal_zones.push(zone);
            }
        }

        for point in contours.iter_mut().flatten() {
            point.y = Hinting::align_coordinate(
                point.y,
                HintAxis::Vertical,
                size,
                &vertical_zones,
                hinting,
            );
            point.x = Hinting::align_coordinate(
                point.x,
                HintAxis::Horizontal,
                size,
                &horizontal_zones,
                hinting,
            );
        }
    }

    fn empty_glyph(id: GlyphId, advance_x: f32) -> Result<Glyph, RasterError> {
        let metrics = GlyphMetrics {
            advance_x,
            ..GlyphMetrics::default()
        };

        Glyph::new(id, metrics, Vec::<u8>::new()).ok_or(RasterError::InvalidCoverage)
    }

    /// Points that `gvar` can move in a `glyf` glyph: those of
    /// its contours, or one per component.
    pub(super) fn point_count(data: &[u8]) -> Result<usize, RasterError> {
        if data.is_empty() {
            return Ok(0);
        }
        let mut reader = OutlineReader::new(data);
        match reader.i16()? {
            0 => Ok(0),
            count @ 1.. => {
                reader.skip(8 + (count as usize - 1) * 2)?;
                Ok(usize::from(reader.u16()?) + 1)
            }
            _ => Ok(Component::read_all(data)?.len()),
        }
    }

    /// Converts a TrueType outline into segments.
    fn flatten_contour(
        points: &[Point],
        edges: &mut Vec<Edge>,
        tolerance: f32,
        max_depth: usize,
    ) -> Result<(), RasterError> {
        if points.is_empty() {
            return Ok(());
        }

        let first = points[0];
        let last = points[points.len() - 1];

        let (start, sequence) = if first.on_curve {
            (first, &points[1..])
        } else if last.on_curve {
            (last, &points[..points.len() - 1])
        } else {
            (last.midpoint(first), points)
        };

        let mut current = start;
        let mut control: Option<Point> = None;

        for &point in sequence {
            if point.on_curve {
                if let Some(previous) = control.take() {
                    Self::quadratic(current, previous, point, edges, tolerance, max_depth)?;
                } else {
                    Self::push_edge(current, point, edges)?;
                }

                current = point;
            } else if let Some(previous) = control {
                let middle = previous.midpoint(point);

                Self::quadratic(current, previous, middle, edges, tolerance, max_depth)?;

                current = middle;
                control = Some(point);
            } else {
                control = Some(point);
            }
        }

        if let Some(point) = control {
            Self::quadratic(current, point, start, edges, tolerance, max_depth)?;
        } else {
            Self::push_edge(current, start, edges)?;
        }

        Ok(())
    }

    /// Converts a CFF outline into segments: on-curve points
    /// joined by lines or by pairs of cubic controls.
    fn flatten_cubic_contour(
        points: &[Point],
        edges: &mut Vec<Edge>,
        tolerance: f32,
        max_depth: usize,
    ) -> Result<(), RasterError> {
        let Some((&start, mut rest)) = points.split_first() else {
            return Ok(());
        };
        let mut current = start;
        loop {
            rest = match *rest {
                [] => break,
                [point, ref tail @ ..] if point.on_curve => {
                    Self::push_edge(current, point, edges)?;
                    current = point;
                    tail
                }
                [a, b, end, ref tail @ ..] => {
                    Self::cubic([current, a, b, end], edges, tolerance, max_depth)?;
                    current = end;
                    tail
                }
                _ => return Err(RasterError::InvalidOutline),
            };
        }
        Self::push_edge(current, start, edges)
    }

    /// Adaptively approximates a cubic curve.
    fn cubic(
        curve: [Point; 4],
        edges: &mut Vec<Edge>,
        tolerance: f32,
        depth: usize,
    ) -> Result<(), RasterError> {
        let [p0, p1, p2, p3] = curve;
        // The chord deviation is at most 0.75 times the larger
        // second difference of the control points.
        let bend = |a: Point, b: Point, c: Point| {
            let dx = a.x - 2.0 * b.x + c.x;
            let dy = a.y - 2.0 * b.y + c.y;
            dx * dx + dy * dy
        };
        let limit = tolerance / 0.75;
        if depth == 0 || bend(p0, p1, p2).max(bend(p1, p2, p3)) <= limit * limit {
            return Self::push_edge(p0, p3, edges);
        }
        let a = p0.midpoint(p1);
        let b = p1.midpoint(p2);
        let c = p2.midpoint(p3);
        let ab = a.midpoint(b);
        let bc = b.midpoint(c);
        let middle = ab.midpoint(bc);
        Self::cubic([p0, a, ab, middle], edges, tolerance, depth - 1)?;
        Self::cubic([middle, bc, c, p3], edges, tolerance, depth - 1)
    }

    fn push_edge(start: Point, end: Point, edges: &mut Vec<Edge>) -> Result<(), RasterError> {
        if start.x == end.x && start.y == end.y {
            return Ok(());
        }

        if edges.len() >= MAX_EDGES {
            return Err(RasterError::LimitExceeded);
        }

        edges.push(Edge { start, end });

        Ok(())
    }

    /// Adaptively approximates a quadratic curve.
    fn quadratic(
        start: Point,
        control: Point,
        end: Point,
        edges: &mut Vec<Edge>,
        tolerance: f32,
        max_depth: usize,
    ) -> Result<(), RasterError> {
        Self::subdivide(start, control, end, edges, tolerance, max_depth, 0)
    }

    fn subdivide(
        start: Point,
        control: Point,
        end: Point,
        edges: &mut Vec<Edge>,
        tolerance: f32,
        max_depth: usize,
        depth: usize,
    ) -> Result<(), RasterError> {
        let dx = start.x - 2.0 * control.x + end.x;
        let dy = start.y - 2.0 * control.y + end.y;

        // The maximum deviation between the curve and its chord is
        // 0.25 * |(dx, dy)|. Subdivide until it does not exceed the
        // configured tolerance, expressed in physical pixels:
        // flatness <= (4 * tolerance)^2.
        let flatness = dx * dx + dy * dy;
        let limit = (4.0 * tolerance) * (4.0 * tolerance);

        if flatness <= limit || depth >= max_depth {
            return Self::push_edge(start, end, edges);
        }

        let a = start.midpoint(control);
        let b = control.midpoint(end);
        let middle = a.midpoint(b);

        Self::subdivide(start, a, middle, edges, tolerance, max_depth, depth + 1)?;

        Self::subdivide(middle, b, end, edges, tolerance, max_depth, depth + 1)
    }

    fn bounds(edges: &[Edge]) -> (f32, f32, f32, f32) {
        let mut left = f32::INFINITY;
        let mut bottom = f32::INFINITY;

        let mut right = f32::NEG_INFINITY;
        let mut top = f32::NEG_INFINITY;

        for edge in edges {
            for point in [edge.start, edge.end] {
                left = left.min(point.x);
                bottom = bottom.min(point.y);

                right = right.max(point.x);
                top = top.max(point.y);
            }
        }

        (left.floor(), bottom.floor(), right.ceil(), top.ceil())
    }

    /// Counts the samples of one row from `start` to `end`.
    fn add_samples(counts: &mut [u32], start: usize, end: usize, per_pixel: usize) {
        if start >= end {
            return;
        }
        let (first, last) = (start / per_pixel, end / per_pixel);
        if first == last {
            counts[first] += (end - start) as u32;
            return;
        }
        counts[first] += ((first + 1) * per_pixel - start) as u32;
        for count in &mut counts[first + 1..last] {
            *count += per_pixel as u32;
        }
        if last < counts.len() {
            counts[last] += (end - last * per_pixel) as u32;
        }
    }

    /// Generates a mask through supersampling.
    ///
    /// `samples_per_axis` reaches 16 (256 samples per pixel),
    /// so the accumulator is `u32`: a `u8` would overflow
    /// when counting sample 256. The typographic Y axis (positive
    /// upward) is inverted here: row 0 of the mask
    /// is the topmost one and `top` is the upper edge.
    fn generate_coverage(
        edges: &[Edge],
        left: f32,
        top: f32,
        width: usize,
        height: usize,
        samples_per_axis: usize,
    ) -> Vec<u8> {
        let mut counts = vec![0_u32; width * height];
        let samples = u32::try_from(samples_per_axis * samples_per_axis).unwrap_or(u32::MAX);
        let per_axis = samples_per_axis as f32;
        let columns = width * samples_per_axis;
        // Sample column whose center is at or after `x`.
        let column = |x: f32| {
            ((x - left) * per_axis - 0.5)
                .ceil()
                .clamp(0.0, columns as f32)
        };

        let mut row_edges: Vec<&Edge> = Vec::new();
        let mut intersections = Vec::new();

        for (y, counts) in counts.chunks_exact_mut(width.max(1)).enumerate() {
            let upper = top - y as f32;
            row_edges.clear();
            row_edges.extend(edges.iter().filter(|edge| {
                edge.start.y.min(edge.end.y) <= upper && edge.start.y.max(edge.end.y) >= upper - 1.0
            }));
            for sy in 0..samples_per_axis {
                let py = upper - (sy as f32 + 0.5) / per_axis;

                intersections.clear();

                for edge in &row_edges {
                    let a = edge.start;
                    let b = edge.end;

                    let direction = if a.y <= py && b.y > py {
                        1_i32
                    } else if b.y <= py && a.y > py {
                        -1_i32
                    } else {
                        continue;
                    };

                    let t = (py - a.y) / (b.y - a.y);
                    let x = a.x + t * (b.x - a.x);

                    intersections.push((column(x) as usize, direction));
                }

                intersections.sort_unstable_by_key(|crossing| crossing.0);

                // Non-zero winding rule: samples are inside
                // between the crossings where the winding leaves
                // zero and returns to it.
                let mut winding = 0_i32;
                let mut start = 0;
                for &(end, direction) in &intersections {
                    if winding != 0 {
                        Self::add_samples(counts, start, end, samples_per_axis);
                    }
                    winding += direction;
                    start = end;
                }
                if winding != 0 {
                    Self::add_samples(counts, start, columns, samples_per_axis);
                }
            }
        }

        counts
            .into_iter()
            .map(|count| ((count * 255 + samples / 2) / samples) as u8)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::typography::{Font, FontFamily};

    fn roboto() -> Font {
        Font::new(
            FontFamily::Roboto,
            include_bytes!("../../assets/fonts/Roboto/static/Roboto-Regular.ttf").as_slice(),
        )
    }

    #[test]
    fn rasterize_letter() {
        let font = roboto();

        let parser = FontParser::parse(&font).unwrap();

        let id = parser.glyph_id('A').unwrap().unwrap();

        let glyph = Rasterizer::rasterize(&parser, id, 32.0).unwrap();

        assert!(glyph.width() > 0);
        assert!(glyph.height() > 0);
        assert!(glyph.advance_x() > 0.0);

        assert_eq!(glyph.coverage().len(), glyph.width() * glyph.height(),);

        assert!(glyph.coverage().iter().any(|&value| value > 0));
    }

    #[test]
    fn rasterize_space() {
        let font = roboto();

        let parser = FontParser::parse(&font).unwrap();

        let id = parser.glyph_id(' ').unwrap().unwrap();

        let glyph = Rasterizer::rasterize(&parser, id, 16.0).unwrap();

        assert!(glyph.is_empty());
        assert!(glyph.advance_x() > 0.0);
    }

    #[test]
    fn reject_invalid_size() {
        let font = roboto();

        let parser = FontParser::parse(&font).unwrap();

        let id = parser.glyph_id('A').unwrap().unwrap();

        assert!(Rasterizer::rasterize(&parser, id, 0.0).is_err());

        assert!(Rasterizer::rasterize(&parser, id, f32::NAN).is_err());
    }

    #[test]
    fn rasterize_accented_characters() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        for character in "áéíóúÁÉÍÓÚñÑüÜ".chars() {
            let id = parser.glyph_id(character).unwrap().unwrap();
            let glyph = Rasterizer::rasterize(&parser, id, 32.0)
                .unwrap_or_else(|error| panic!("Failed to rasterize {character}: {error}"));
            assert!(glyph.width() > 0 && glyph.height() > 0);
            assert!(glyph.advance_x() > 0.0);
            assert_eq!(glyph.coverage().len(), glyph.width() * glyph.height());
            assert!(glyph.coverage().iter().any(|&value| value > 0));
            println!("{character} => {}x{}", glyph.width(), glyph.height());
        }
    }

    #[test]
    fn accent_increases_glyph_height() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let base = parser.glyph_id('a').unwrap().unwrap();
        let accented = parser.glyph_id('á').unwrap().unwrap();
        let base = Rasterizer::rasterize(&parser, base, 48.0).unwrap();
        let accented = Rasterizer::rasterize(&parser, accented, 48.0).unwrap();
        assert!(accented.height() > base.height());
    }

    #[test]
    fn composite_self_reference_is_rejected_not_hung() {
        // II.9H: a composite glyph whose first component refers
        // to itself must fail with a typed error (visited-set
        // cycle guard), never recurse forever or panic.
        const ROBOTO: &[u8] = include_bytes!("../../assets/fonts/Roboto/static/Roboto-Regular.ttf");
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let mut target: Option<(GlyphId, usize)> = None;
        for index in 0..parser.metrics().glyph_count {
            let id = GlyphId(index);
            let data = parser.glyph_data(id).unwrap();
            if data.len() >= 12 && i16::from_be_bytes([data[0], data[1]]) == -1 {
                // Font copies bytes into its Arc on construction;
                // offsets are relative to that allocation, which
                // preserves indices of the source bytes verbatim.
                let offset = (data.as_ptr() as usize) - (font.data().as_ptr() as usize);
                target = Some((id, offset));
                break;
            }
        }
        let (id, offset) = target.expect("roboto has composite glyphs");
        let mut mutated = ROBOTO.to_vec();
        // First component record: flags(2) at +10, glyphIndex(2) at +12.
        mutated[offset + 12..offset + 14].copy_from_slice(&id.0.to_be_bytes());
        let font2 =
            crate::typography::Font::new(crate::typography::FontFamily::Roboto, mutated.as_slice());
        let parser2 = FontParser::parse(&font2).unwrap();
        assert!(
            Rasterizer::rasterize(&parser2, id, 24.0).is_err(),
            "self-referencing composite must be a typed error"
        );
    }

    #[test]
    fn composite_glyph_multiple_sizes() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let id = parser.glyph_id('ñ').unwrap().unwrap();
        for size in [12.0, 16.0, 24.0, 32.0, 64.0] {
            let glyph = Rasterizer::rasterize(&parser, id, size).unwrap();
            assert_eq!(glyph.coverage().len(), glyph.width() * glyph.height());
            assert!(glyph.advance_x() > 0.0);
            assert!(glyph.coverage().iter().any(|&value| value > 0));
        }
    }

    #[test]
    fn rasterize_actual_composite_glyphs() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let mut tested = 0;
        for index in 0..parser.metrics().glyph_count {
            let id = GlyphId(index);
            let data = parser.glyph_data(id).unwrap();
            if data.len() < 10 || i16::from_be_bytes([data[0], data[1]]) != -1 {
                continue;
            }
            let glyph = Rasterizer::rasterize(&parser, id, 24.0)
                .unwrap_or_else(|error| panic!("Composite glyph {index}: {error}"));
            assert_eq!(glyph.coverage().len(), glyph.width() * glyph.height());
            tested += 1;
        }
        println!("Composite glyphs tested: {tested}");
        assert!(tested > 0);
    }

    fn configured(
        parser: &FontParser<'_>,
        id: GlyphId,
        size: f32,
        quality: RasterQuality,
        offset: SubpixelOffset,
        hinting: &HintingConfig,
    ) -> Glyph {
        Rasterizer::rasterize_with_config(
            parser,
            id,
            size,
            &RasterConfig::new(quality),
            offset,
            hinting,
        )
        .unwrap()
    }

    fn assert_same_glyph(a: &Glyph, b: &Glyph) {
        assert_eq!(a.coverage(), b.coverage());
        assert_eq!(a.width(), b.width());
        assert_eq!(a.height(), b.height());
        assert_eq!(a.metrics().bearing_x, b.metrics().bearing_x);
        assert_eq!(a.metrics().bearing_y, b.metrics().bearing_y);
        assert_eq!(a.advance_x(), b.advance_x());
    }

    #[test]
    fn rasterize_preserves_legacy_balanced_output() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let id = parser.glyph_id('O').unwrap().unwrap();
        let legacy = Rasterizer::rasterize(&parser, id, 32.0).unwrap();
        let balanced = configured(
            &parser,
            id,
            32.0,
            RasterQuality::Balanced,
            SubpixelOffset::ZERO,
            &HintingConfig::new(HintingMode::None),
        );
        assert_same_glyph(&legacy, &balanced);
    }

    #[test]
    fn quality_levels_change_coverage_without_changing_advance() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let id = parser.glyph_id('O').unwrap().unwrap();
        let none = HintingConfig::new(HintingMode::None);
        let low = configured(
            &parser,
            id,
            32.0,
            RasterQuality::Low,
            SubpixelOffset::ZERO,
            &none,
        );
        let ultra = configured(
            &parser,
            id,
            32.0,
            RasterQuality::Ultra,
            SubpixelOffset::ZERO,
            &none,
        );
        assert_ne!(low.coverage(), ultra.coverage());
        assert_eq!(low.advance_x(), ultra.advance_x());
        assert_eq!(low.coverage().len(), low.width() * low.height());
        assert_eq!(ultra.coverage().len(), ultra.width() * ultra.height());
        // Fully covered interior: with 16x16 = 256 samples a
        // u8 accumulator would overflow to 0 instead of producing 255.
        assert_eq!(ultra.coverage().iter().max(), Some(&255));
    }

    #[test]
    fn subpixel_offsets_shift_coverage_once() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let id = parser.glyph_id('A').unwrap().unwrap();
        let none = HintingConfig::new(HintingMode::None);
        let base = configured(
            &parser,
            id,
            24.0,
            RasterQuality::High,
            SubpixelOffset::ZERO,
            &none,
        );
        for offset in [
            SubpixelOffset::new(2, 0).unwrap(),
            SubpixelOffset::new(0, 2).unwrap(),
            SubpixelOffset::new(3, 1).unwrap(),
        ] {
            let shifted = configured(&parser, id, 24.0, RasterQuality::High, offset, &none);
            assert_ne!(base.coverage(), shifted.coverage(), "offset {offset:?}");
            assert_eq!(base.advance_x(), shifted.advance_x());
            assert_eq!(shifted.coverage().len(), shifted.width() * shifted.height());
            // The shift is smaller than one pixel, so the
            // dimensions can vary by at most one edge pixel.
            assert!(shifted.width().abs_diff(base.width()) <= 1);
            assert!(shifted.height().abs_diff(base.height()) <= 1);
            assert!(
                shifted
                    .metrics()
                    .bearing_x
                    .abs_diff(base.metrics().bearing_x)
                    <= 1
            );
            assert!(
                shifted
                    .metrics()
                    .bearing_y
                    .abs_diff(base.metrics().bearing_y)
                    <= 1
            );
        }
    }

    #[test]
    fn subpixel_y_moves_down_on_screen() {
        // `SubpixelOffset::y` is downward on screen (the
        // same convention as `SubpixelPosition` and layout).
        // In TrueType coordinates (Y upward) that is a
        // negative translation. If the sign were inverted, the
        // baseline would sit 2 * 0.75 px higher: for Roboto's
        // 'H' at 24 px, bearing_y would drop from 18 to 17
        // and the bottom row (the stem resting on the
        // baseline minus 0.75 px) would retain ~3/4 coverage.
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let id = parser.glyph_id('H').unwrap().unwrap();
        let none = HintingConfig::new(HintingMode::None);
        let base = configured(
            &parser,
            id,
            24.0,
            RasterQuality::High,
            SubpixelOffset::ZERO,
            &none,
        );
        let shifted_down = configured(
            &parser,
            id,
            24.0,
            RasterQuality::High,
            SubpixelOffset::new(0, 3).unwrap(),
            &none,
        );

        assert!(
            shifted_down.metrics().bearing_y < base.metrics().bearing_y,
            "screen-down shift must lower the TrueType bearing_y: {} !< {}",
            shifted_down.metrics().bearing_y,
            base.metrics().bearing_y,
        );

        let width = shifted_down.width();
        let bottom_row = &shifted_down.coverage()
            [(shifted_down.height() - 1) * width..shifted_down.height() * width];
        let bottom_max = *bottom_row.iter().max().unwrap_or(&0);
        assert!(
            bottom_max > 128 && bottom_max < 255,
            "baseline stem should keep ~3/4 coverage in the lowest band, got {bottom_max}"
        );
        assert_eq!(base.advance_x(), shifted_down.advance_x());
    }

    #[test]
    fn hinting_preserves_advance_and_is_normalized_at_large_sizes() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let id = parser.glyph_id('H').unwrap().unwrap();
        let none = HintingConfig::new(HintingMode::None);
        let light = HintingConfig::new(HintingMode::Light);
        let plain = configured(
            &parser,
            id,
            12.0,
            RasterQuality::High,
            SubpixelOffset::ZERO,
            &none,
        );
        let hinted = configured(
            &parser,
            id,
            12.0,
            RasterQuality::High,
            SubpixelOffset::ZERO,
            &light,
        );
        assert_eq!(plain.advance_x(), hinted.advance_x());
        assert_eq!(hinted.coverage().len(), hinted.width() * hinted.height());
        assert!(hinted.coverage().iter().any(|&value| value > 0));

        // Above max_size hinting is inactive and the
        // result matches None (the same normalization that
        // HintingKey applies in the cache).
        let strong = HintingConfig::new(HintingMode::Strong);
        let large_none = configured(
            &parser,
            id,
            32.0,
            RasterQuality::High,
            SubpixelOffset::ZERO,
            &none,
        );
        let large_strong = configured(
            &parser,
            id,
            32.0,
            RasterQuality::High,
            SubpixelOffset::ZERO,
            &strong,
        );
        assert_same_glyph(&large_none, &large_strong);
    }

    #[test]
    fn reject_invalid_hinting_config() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let id = parser.glyph_id('A').unwrap().unwrap();
        let bad = HintingConfig::new(HintingMode::Light).with_strength(f32::NAN);
        let result = Rasterizer::rasterize_with_config(
            &parser,
            id,
            16.0,
            &RasterConfig::default(),
            SubpixelOffset::ZERO,
            &bad,
        );
        assert!(matches!(result, Err(RasterError::InvalidConfig)));
    }

    #[test]
    fn composite_glyph_with_config_subpixel_and_hinting() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let id = parser.glyph_id('ñ').unwrap().unwrap();
        let hinting = HintingConfig::new(HintingMode::Normal);
        let glyph = configured(
            &parser,
            id,
            16.0,
            RasterQuality::Ultra,
            SubpixelOffset::new(1, 2).unwrap(),
            &hinting,
        );
        assert_eq!(glyph.coverage().len(), glyph.width() * glyph.height());
        assert!(glyph.advance_x() > 0.0);
        assert!(glyph.coverage().iter().any(|&value| value > 0));
    }
}
