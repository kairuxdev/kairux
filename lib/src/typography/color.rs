//! Color glyphs drawn from outlines: layers of flat colors
//! (`COLR` version 0) and paint graphs with gradients,
//! transforms and compositing (version 1).
//!
//! Colors come from the first palette of `CPAL`. The text color
//! that a font can ask for is drawn black, because a glyph is
//! stored once for every color. Variable paints keep their
//! default values.

use super::cff::{CffResult, bytes, uint};
use super::rasterizer::{Mask, Outline, RasterError, Transform};
use super::variation::{f2dot14, fixed, i16_at};
use super::{
    FontParseError, FontParser, Glyph, GlyphId, GlyphMetrics, RasterConfig, SubpixelOffset,
};

/// Premultiplied color with channels from 0 to 1.
pub(super) type Pixel = [f32; 4];

/// Largest side of a color glyph.
pub(super) const MAX_SIDE: usize = 2048;
/// Nested paints, and paints of one glyph in total.
const MAX_DEPTH: usize = 32;
const MAX_PAINTS: usize = 8192;
/// Pixels written and canvas pixels kept while drawing a glyph.
const MAX_WORK: usize = 1 << 28;
const MAX_CANVAS_PIXELS: usize = 3 * MAX_SIDE * MAX_SIDE;

const TEXT_COLOR: usize = 0xFFFF;

/// Color image placed like a glyph mask.
#[derive(Debug, Clone)]
pub(super) struct Canvas {
    pub(super) left: i32,
    /// Upper edge, upward from the baseline.
    pub(super) top: i32,
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) pixels: Vec<Pixel>,
}

impl Canvas {
    /// Transparent canvas; `None` when it is too large.
    pub(super) fn new(left: i32, top: i32, width: usize, height: usize) -> Option<Self> {
        (width <= MAX_SIDE && height <= MAX_SIDE).then(|| Self {
            left,
            top,
            width,
            height,
            pixels: vec![[0.0; 4]; width * height],
        })
    }

    pub(super) fn into_glyph(self, id: GlyphId, advance_x: f32) -> Option<Glyph> {
        let byte = |value: f32| (value * 255.0).round() as u8;
        let mut rgba = Vec::with_capacity(self.pixels.len() * 4);
        for pixel in &self.pixels {
            let alpha = byte(pixel[3]);
            rgba.extend(pixel[..3].iter().map(|&channel| byte(channel).min(alpha)));
            rgba.push(alpha);
        }
        let metrics = GlyphMetrics {
            width: self.width,
            height: self.height,
            bearing_x: self.left,
            bearing_y: self.top,
            advance_x,
            advance_y: 0.0,
        };
        Glyph::with_color(id, metrics, rgba)
    }
}

/// Draws the glyph from its color layers; `None` when the font
/// has none for it.
pub(super) fn draw(
    parser: &FontParser<'_>,
    glyph: GlyphId,
    size: f32,
    config: &RasterConfig,
    offset: SubpixelOffset,
) -> Result<Option<Canvas>, RasterError> {
    let (Ok(colr), Ok(cpal)) = (parser.table(*b"COLR"), parser.table(*b"CPAL")) else {
        return Ok(None);
    };
    let Some(source) = find(colr, glyph.0)? else {
        return Ok(None);
    };
    let scale = parser.scale(size);
    // The phase goes down the screen, and outlines go up.
    let transform = Transform {
        xx: scale,
        yy: scale,
        dx: offset.x(),
        dy: -offset.y(),
        ..Transform::default()
    };
    let mut painter = Painter {
        parser,
        colr,
        cpal,
        config,
        paints: 0,
        work: 0,
        canvas_pixels: 0,
        open_glyphs: vec![glyph.0],
    };
    let bounds = match clip_box(colr, glyph.0)? {
        Some([left, bottom, right, top]) => {
            // Axis-aligned, because the transform is.
            let low = transform.map(left, bottom);
            let high = transform.map(right, top);
            Some([low.0, low.1, high.0, high.1])
        }
        None => painter.measure(&source, transform)?,
    };
    let Some([left, bottom, right, top]) = bounds else {
        return Ok(Some(
            Canvas::new(0, 0, 0, 0).ok_or(RasterError::LimitExceeded)?,
        ));
    };
    let (left, bottom) = (left.floor(), bottom.floor());
    let (width, height) = (right.ceil() - left, top.ceil() - bottom);
    let limit = MAX_SIDE as f32;
    let valid = width >= 0.0 && height >= 0.0 && left.abs() < 1e6 && bottom.abs() < 1e6;
    if !valid || width > limit || height > limit {
        return Err(RasterError::LimitExceeded);
    }
    let mut canvas = painter.canvas(
        left as i32,
        (bottom + height) as i32,
        width as usize,
        height as usize,
    )?;
    match source {
        Source::Layers(layers) => {
            for layer in layers.as_chunks::<4>().0 {
                let mask = painter.mask(uint(layer, 0, 2)? as u16, &transform, &canvas)?;
                let color = palette_color(cpal, uint(layer, 2, 2)?, 1.0)?;
                painter.fill(
                    &Brush::Solid(premultiplied(color)),
                    Some(&mask),
                    &mut canvas,
                )?;
            }
        }
        Source::Paint(paint) => painter.paint(paint, transform, None, &mut canvas, 0)?,
    }
    Ok(Some(canvas))
}

/// How a color glyph is described.
enum Source<'a> {
    /// Version 0 records: glyph and palette index.
    Layers(&'a [u8]),
    /// Offset of the root paint.
    Paint(usize),
}

/// Index of the record of `glyph` in an array sorted by glyph.
fn search(
    table: &[u8],
    start: usize,
    count: usize,
    size: usize,
    glyph: u16,
) -> CffResult<Option<usize>> {
    let records = bytes(table, start, count.saturating_mul(size))?;
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = low + (high - low) / 2;
        match uint(records, middle * size, 2)?.cmp(&usize::from(glyph)) {
            std::cmp::Ordering::Equal => return Ok(Some(start + middle * size)),
            std::cmp::Ordering::Less => low = middle + 1,
            std::cmp::Ordering::Greater => high = middle,
        }
    }
    Ok(None)
}

fn find(colr: &[u8], glyph: u16) -> CffResult<Option<Source<'_>>> {
    if uint(colr, 0, 2)? >= 1
        && let Some(paint) = base_paint(colr, glyph)?
    {
        return Ok(Some(Source::Paint(paint)));
    }
    let Some(record) = search(colr, uint(colr, 4, 4)?, uint(colr, 2, 2)?, 6, glyph)? else {
        return Ok(None);
    };
    let (first, count) = (uint(colr, record + 2, 2)?, uint(colr, record + 4, 2)?);
    if first + count > uint(colr, 12, 2)? {
        return Err(FontParseError::InvalidTable);
    }
    let start = uint(colr, 8, 4)?.saturating_add(first * 4);
    Ok(Some(Source::Layers(bytes(colr, start, count * 4)?)))
}

/// Offset of the version 1 paint of a glyph.
fn base_paint(colr: &[u8], glyph: u16) -> CffResult<Option<usize>> {
    let list = uint(colr, 14, 4)?;
    if list == 0 {
        return Ok(None);
    }
    let count = uint(colr, list, 4)?;
    let Some(record) = search(colr, list.saturating_add(4), count, 6, glyph)? else {
        return Ok(None);
    };
    Ok(Some(list.saturating_add(uint(colr, record + 2, 4)?)))
}

/// Left, bottom, right and top in font units.
fn clip_box(colr: &[u8], glyph: u16) -> CffResult<Option<[f32; 4]>> {
    if uint(colr, 0, 2)? == 0 {
        return Ok(None);
    }
    let list = uint(colr, 22, 4)?;
    if list == 0 {
        return Ok(None);
    }
    let start = list.saturating_add(5);
    let count = uint(colr, list.saturating_add(1), 4)?;
    let clips = bytes(colr, start, count.saturating_mul(7))?;
    let glyph = usize::from(glyph);
    for clip in clips.as_chunks::<7>().0 {
        if (uint(clip, 0, 2)?..=uint(clip, 2, 2)?).contains(&glyph) {
            let at = list.saturating_add(uint(clip, 4, 3)?).saturating_add(1);
            let edge = |index: usize| Ok(f32::from(i16_at(colr, at + index * 2)?));
            return Ok(Some([edge(0)?, edge(1)?, edge(2)?, edge(3)?]));
        }
    }
    Ok(None)
}

/// Color of the palette, not premultiplied.
fn palette_color(cpal: &[u8], index: usize, alpha: f32) -> CffResult<Pixel> {
    let alpha = alpha.clamp(0.0, 1.0);
    if index == TEXT_COLOR {
        return Ok([0.0, 0.0, 0.0, alpha]);
    }
    if index >= uint(cpal, 2, 2)? {
        return Err(FontParseError::InvalidTable);
    }
    let record = uint(cpal, 12, 2)? + index;
    let bgra = bytes(cpal, uint(cpal, 8, 4)?.saturating_add(record * 4), 4)?;
    let alpha = f32::from(bgra[3]) / 255.0 * alpha;
    let channel = |index: usize| f32::from(bgra[index]) / 255.0;
    Ok([channel(2), channel(1), channel(0), alpha])
}

fn premultiplied([red, green, blue, alpha]: Pixel) -> Pixel {
    [red * alpha, green * alpha, blue * alpha, alpha]
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Extend {
    Pad,
    Repeat,
    Reflect,
}

#[derive(Debug)]
struct ColorLine {
    extend: Extend,
    /// In ascending order; never empty. The specification asks
    /// to interpolate premultiplied linear light, but fonts are
    /// designed for the renderers of phones and browsers, which
    /// interpolate the values as they are stored.
    stops: Vec<(f32, Pixel)>,
}

impl ColorLine {
    fn parse(colr: &[u8], cpal: &[u8], at: usize, variable: bool) -> CffResult<Self> {
        let extend = match uint(colr, at, 1)? {
            1 => Extend::Repeat,
            2 => Extend::Reflect,
            _ => Extend::Pad,
        };
        let count = uint(colr, at + 1, 2)?;
        let size = if variable { 10 } else { 6 };
        let mut stops = bytes(colr, at + 3, count * size)?
            .chunks_exact(size)
            .map(|stop| {
                let color = palette_color(cpal, uint(stop, 2, 2)?, f2dot14(stop, 4)?)?;
                Ok((f2dot14(stop, 0)?, color))
            })
            .collect::<CffResult<Vec<_>>>()?;
        if stops.is_empty() {
            return Err(FontParseError::InvalidTable);
        }
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        Ok(Self { extend, stops })
    }

    /// Whether there is an interval to repeat, if it has to be.
    fn is_drawable(&self) -> bool {
        self.extend == Extend::Pad || self.stops[0].0 < self.stops[self.stops.len() - 1].0
    }

    fn color(&self, position: f32) -> Pixel {
        premultiplied(self.straight_color(position))
    }

    fn straight_color(&self, position: f32) -> Pixel {
        let (first, last) = (self.stops[0], self.stops[self.stops.len() - 1]);
        let span = last.0 - first.0;
        let position = match self.extend {
            Extend::Pad => position,
            Extend::Repeat => first.0 + (position - first.0).rem_euclid(span),
            Extend::Reflect => {
                let along = (position - first.0).rem_euclid(span * 2.0);
                first.0 + along.min(span * 2.0 - along)
            }
        };
        let after = self.stops.partition_point(|stop| stop.0 <= position);
        if after == 0 {
            return first.1;
        }
        let Some(&(end, to)) = self.stops.get(after) else {
            return last.1;
        };
        let (start, from) = self.stops[after - 1];
        let amount = (position - start) / (end - start);
        std::array::from_fn(|channel| from[channel] + (to[channel] - from[channel]) * amount)
    }
}

/// Gradient geometry in the coordinates of its paint.
#[derive(Debug, Clone, Copy)]
enum Shape {
    /// Start point, and the vector whose dot product with the
    /// distance to it gives the position.
    Linear {
        start: (f32, f32),
        along: (f32, f32),
    },
    Radial {
        start: (f32, f32, f32),
        end: (f32, f32, f32),
    },
    /// Center, and the angles of positions 0 and 1 in half turns.
    Sweep {
        center: (f32, f32),
        angles: (f32, f32),
    },
}

impl Shape {
    /// Position of a point along the color line; `None` where the
    /// gradient paints nothing.
    fn position(&self, x: f32, y: f32) -> Option<f32> {
        match *self {
            Self::Linear { start, along } => {
                Some((x - start.0) * along.0 + (y - start.1) * along.1)
            }
            Self::Radial { start, end } => {
                // The last circle through the point whose radius
                // is not negative.
                let (dx, dy, dr) = (end.0 - start.0, end.1 - start.1, end.2 - start.2);
                let (px, py) = (x - start.0, y - start.1);
                let a = dx * dx + dy * dy - dr * dr;
                let b = px * dx + py * dy + start.2 * dr;
                let c = px * px + py * py - start.2 * start.2;
                let valid = |t: &f32| t.is_finite() && start.2 + t * dr >= 0.0;
                if a.abs() < 1e-3 {
                    return Some(c / (2.0 * b)).filter(valid);
                }
                let root = b * b - a * c;
                if root < 0.0 {
                    return None;
                }
                let root = root.sqrt();
                let (t0, t1) = ((b + root) / a, (b - root) / a);
                Some(t0.max(t1))
                    .filter(valid)
                    .or_else(|| Some(t0.min(t1)).filter(valid))
            }
            Self::Sweep { center, angles } => {
                let angle = (y - center.1).atan2(x - center.0) / std::f32::consts::PI;
                let angle = if angle < 0.0 { angle + 2.0 } else { angle };
                let span = angles.1 - angles.0;
                Some(if span != 0.0 {
                    (angle - angles.0) / span
                } else if angle < angles.0 {
                    0.0
                } else {
                    1.0
                })
            }
        }
    }
}

enum Brush {
    /// Premultiplied.
    Solid(Pixel),
    Gradient {
        line: ColorLine,
        shape: Shape,
        /// From canvas pixels to the coordinates of the paint.
        inverse: Transform,
    },
}

struct Painter<'p, 'f> {
    parser: &'p FontParser<'f>,
    colr: &'f [u8],
    cpal: &'f [u8],
    config: &'p RasterConfig,
    paints: usize,
    work: usize,
    canvas_pixels: usize,
    /// Color glyphs being drawn, to detect cycles.
    open_glyphs: Vec<u16>,
}

type Bounds = Option<[f32; 4]>;

fn union(a: Bounds, b: Bounds) -> Bounds {
    match (a, b) {
        (Some(a), Some(b)) => Some([
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]),
        (a, b) => a.or(b),
    }
}

impl Painter<'_, '_> {
    fn canvas(
        &mut self,
        left: i32,
        top: i32,
        width: usize,
        height: usize,
    ) -> Result<Canvas, RasterError> {
        self.canvas_pixels += width * height;
        if self.canvas_pixels > MAX_CANVAS_PIXELS {
            return Err(RasterError::LimitExceeded);
        }
        Canvas::new(left, top, width, height).ok_or(RasterError::LimitExceeded)
    }

    fn release(&mut self, canvas: Canvas) {
        self.canvas_pixels -= canvas.width * canvas.height;
    }

    fn spend(&mut self, pixels: usize) -> Result<(), RasterError> {
        self.work += pixels;
        if self.work > MAX_WORK {
            return Err(RasterError::LimitExceeded);
        }
        Ok(())
    }

    /// Counts a paint and returns its format.
    fn enter(&mut self, at: usize, depth: usize) -> Result<usize, RasterError> {
        self.paints += 1;
        if self.paints > MAX_PAINTS || depth > MAX_DEPTH {
            return Err(RasterError::LimitExceeded);
        }
        Ok(uint(self.colr, at, 1)?)
    }

    fn mask(
        &mut self,
        glyph: u16,
        transform: &Transform,
        canvas: &Canvas,
    ) -> Result<Mask, RasterError> {
        let outline = Outline::read(self.parser, GlyphId(glyph))?.transformed(transform);
        let mask = outline.mask(
            self.config,
            (canvas.left, canvas.top, canvas.width, canvas.height),
        )?;
        self.spend(mask.width * mask.height)?;
        Ok(mask)
    }

    /// Paints of a list of layers.
    fn layers(&self, at: usize) -> CffResult<std::ops::Range<usize>> {
        let (count, first) = (uint(self.colr, at + 1, 1)?, uint(self.colr, at + 2, 4)?);
        let list = uint(self.colr, 18, 4)?;
        let end = first.saturating_add(count);
        if list == 0 || end > uint(self.colr, list, 4)? {
            return Err(FontParseError::InvalidTable);
        }
        Ok(first..end)
    }

    fn layer(&self, index: usize) -> CffResult<usize> {
        let list = uint(self.colr, 18, 4)?;
        let at = list.saturating_add(4).saturating_add(index * 4);
        Ok(list.saturating_add(uint(self.colr, at, 4)?))
    }

    /// Offset stored at `at + field`, relative to the paint.
    fn offset(&self, at: usize, field: usize) -> CffResult<usize> {
        match uint(self.colr, at + field, 3)? {
            0 => Err(FontParseError::InvalidTable),
            offset => Ok(at.saturating_add(offset)),
        }
    }

    /// Paint and matrix of a transform; formats 12 to 31.
    fn transform(&self, at: usize, format: usize) -> CffResult<(usize, Transform)> {
        use std::f32::consts::PI;
        let unit = |field: usize| Ok(f32::from(i16_at(self.colr, at + field)?));
        let ratio = |field: usize| f2dot14(self.colr, at + field);
        let mut matrix = Transform::default();
        // Where the center is, for the formats that have one.
        let mut center = None;
        // Odd formats are the variable forms of the even ones.
        match format & !1 {
            12 => {
                let table = self.offset(at, 4)?;
                let value = |index: usize| fixed(self.colr, table + index * 4);
                matrix = Transform {
                    xx: value(0)?,
                    yx: value(1)?,
                    xy: value(2)?,
                    yy: value(3)?,
                    dx: value(4)?,
                    dy: value(5)?,
                };
            }
            14 => (matrix.dx, matrix.dy) = (unit(4)?, unit(6)?),
            scale @ (16 | 18) => {
                (matrix.xx, matrix.yy) = (ratio(4)?, ratio(6)?);
                center = (scale == 18).then_some(8);
            }
            scale @ (20 | 22) => {
                (matrix.xx, matrix.yy) = (ratio(4)?, ratio(4)?);
                center = (scale == 22).then_some(6);
            }
            rotate @ (24 | 26) => {
                let (sin, cos) = (ratio(4)? * PI).sin_cos();
                (matrix.xx, matrix.xy) = (cos, -sin);
                (matrix.yx, matrix.yy) = (sin, cos);
                center = (rotate == 26).then_some(6);
            }
            skew => {
                matrix.xy = -(ratio(4)? * PI).tan();
                matrix.yx = (ratio(6)? * PI).tan();
                center = (skew == 30).then_some(8);
            }
        }
        if let Some(field) = center {
            let (x, y) = (unit(field)?, unit(field + 2)?);
            matrix.dx = x - matrix.xx * x - matrix.xy * y;
            matrix.dy = y - matrix.yx * x - matrix.yy * y;
        }
        Ok((self.offset(at, 1)?, matrix))
    }

    /// Box of the outlines that a color glyph draws, in pixels.
    fn measure(
        &mut self,
        source: &Source<'_>,
        transform: Transform,
    ) -> Result<Bounds, RasterError> {
        match *source {
            Source::Layers(layers) => {
                let mut bounds = None;
                for layer in layers.as_chunks::<4>().0 {
                    let glyph = GlyphId(uint(layer, 0, 2)? as u16);
                    let outline = Outline::read(self.parser, glyph)?.transformed(&transform);
                    bounds = union(bounds, outline.bounds());
                }
                Ok(bounds)
            }
            Source::Paint(paint) => self.measure_paint(paint, transform, 0),
        }
    }

    fn measure_paint(
        &mut self,
        at: usize,
        transform: Transform,
        depth: usize,
    ) -> Result<Bounds, RasterError> {
        match self.enter(at, depth)? {
            1 => {
                let mut bounds = None;
                for index in self.layers(at)? {
                    let paint = self.layer(index)?;
                    bounds = union(bounds, self.measure_paint(paint, transform, depth + 1)?);
                }
                Ok(bounds)
            }
            10 => {
                let glyph = GlyphId(uint(self.colr, at + 4, 2)? as u16);
                let outline = Outline::read(self.parser, glyph)?;
                Ok(outline.transformed(&transform).bounds())
            }
            11 => {
                let paint = self.open_glyph(at)?;
                let bounds = self.measure_paint(paint, transform, depth + 1);
                self.open_glyphs.pop();
                bounds
            }
            format @ 12..=31 => {
                let (paint, matrix) = self.transform(at, format)?;
                self.measure_paint(paint, transform.concat(&matrix), depth + 1)
            }
            32 => {
                let (source, backdrop) = (self.offset(at, 1)?, self.offset(at, 5)?);
                let source = self.measure_paint(source, transform, depth + 1)?;
                let backdrop = self.measure_paint(backdrop, transform, depth + 1)?;
                Ok(union(source, backdrop))
            }
            // A fill with nothing to limit it has no box.
            _ => Ok(None),
        }
    }

    /// Root paint of a reference to another color
    /// glyph, which stays open until the caller pops it.
    fn open_glyph(&mut self, at: usize) -> Result<usize, RasterError> {
        let glyph = uint(self.colr, at + 1, 2)? as u16;
        if self.open_glyphs.contains(&glyph) {
            return Err(RasterError::InvalidOutline);
        }
        let paint = base_paint(self.colr, glyph)?.ok_or(FontParseError::InvalidTable)?;
        self.open_glyphs.push(glyph);
        Ok(paint)
    }

    /// Draws a paint, limited to a mask if there is one.
    fn paint(
        &mut self,
        at: usize,
        transform: Transform,
        mask: Option<&Mask>,
        canvas: &mut Canvas,
        depth: usize,
    ) -> Result<(), RasterError> {
        let format = self.enter(at, depth)?;
        if let 12..=31 = format {
            let (paint, matrix) = self.transform(at, format)?;
            return self.paint(paint, transform.concat(&matrix), mask, canvas, depth + 1);
        }
        if let 2..=9 = format {
            return match self.brush(at, format, transform)? {
                Some(brush) => self.fill(&brush, mask, canvas),
                None => Ok(()),
            };
        }
        if let Some(mask) = mask {
            // Several shapes under one mask are joined first.
            let mut group = self.canvas(mask.left, mask.top, mask.width, mask.height)?;
            self.paint(at, transform, None, &mut group, depth + 1)?;
            self.join(&group, Some(mask), canvas)?;
            self.release(group);
            return Ok(());
        }
        match format {
            1 => {
                for index in self.layers(at)? {
                    let paint = self.layer(index)?;
                    self.paint(paint, transform, None, canvas, depth + 1)?;
                }
                Ok(())
            }
            10 => {
                let paint = self.offset(at, 1)?;
                let glyph = uint(self.colr, at + 4, 2)? as u16;
                let mask = self.mask(glyph, &transform, canvas)?;
                if mask.coverage.is_empty() {
                    return Ok(());
                }
                self.paint(paint, transform, Some(&mask), canvas, depth + 1)
            }
            11 => {
                let paint = self.open_glyph(at)?;
                let result = self.paint(paint, transform, None, canvas, depth + 1);
                self.open_glyphs.pop();
                result
            }
            32 => {
                let (source, backdrop) = (self.offset(at, 1)?, self.offset(at, 5)?);
                let mode = uint(self.colr, at + 4, 1)?;
                let (left, top) = (canvas.left, canvas.top);
                let (width, height) = (canvas.width, canvas.height);
                let mut below = self.canvas(left, top, width, height)?;
                self.paint(backdrop, transform, None, &mut below, depth + 1)?;
                let mut above = self.canvas(left, top, width, height)?;
                self.paint(source, transform, None, &mut above, depth + 1)?;
                self.spend(width * height)?;
                for (below, above) in below.pixels.iter_mut().zip(&above.pixels) {
                    *below = composite(mode, *above, *below);
                }
                self.release(above);
                self.join(&below, None, canvas)?;
                self.release(below);
                Ok(())
            }
            _ => Err(FontParseError::UnsupportedFormat.into()),
        }
    }

    /// Solid color or gradient; `None` when it paints nothing.
    fn brush(&self, at: usize, format: usize, transform: Transform) -> CffResult<Option<Brush>> {
        let colr = self.colr;
        if let 2 | 3 = format {
            let (index, alpha) = (uint(colr, at + 1, 2)?, f2dot14(colr, at + 3)?);
            let color = palette_color(self.cpal, index, alpha)?;
            return Ok(Some(Brush::Solid(premultiplied(color))));
        }
        let line = ColorLine::parse(colr, self.cpal, self.offset(at, 1)?, format % 2 == 1)?;
        let Some(inverse) = transform.inverse().filter(|_| line.is_drawable()) else {
            return Ok(None);
        };
        let unit = |field: usize| Ok::<_, FontParseError>(f32::from(i16_at(colr, at + field)?));
        let radius = |field: usize| Ok::<_, FontParseError>(uint(colr, at + field, 2)? as f32);
        let shape = match format & !1 {
            4 => {
                let start = (unit(4)?, unit(6)?);
                let end = (unit(8)? - start.0, unit(10)? - start.1);
                let rotation = (unit(12)? - start.0, unit(14)? - start.1);
                // Colors are constant along the rotation vector.
                let normal = (rotation.1, -rotation.0);
                let length = end.0 * normal.0 + end.1 * normal.1;
                if length == 0.0 {
                    return Ok(None);
                }
                Shape::Linear {
                    start,
                    along: (normal.0 / length, normal.1 / length),
                }
            }
            6 => {
                let start = (unit(4)?, unit(6)?, radius(8)?);
                let end = (unit(10)?, unit(12)?, radius(14)?);
                if start == end {
                    return Ok(None);
                }
                Shape::Radial { start, end }
            }
            _ => {
                // Stored one half turn less.
                let angles = (f2dot14(colr, at + 8)? + 1.0, f2dot14(colr, at + 10)? + 1.0);
                if angles.0 == angles.1 && line.extend != Extend::Pad {
                    return Ok(None);
                }
                let center = (unit(4)?, unit(6)?);
                Shape::Sweep { center, angles }
            }
        };
        Ok(Some(Brush::Gradient {
            line,
            shape,
            inverse,
        }))
    }

    fn fill(
        &mut self,
        brush: &Brush,
        mask: Option<&Mask>,
        canvas: &mut Canvas,
    ) -> Result<(), RasterError> {
        self.cover(mask, canvas, |x, y| match brush {
            Brush::Solid(color) => *color,
            Brush::Gradient {
                line,
                shape,
                inverse,
            } => {
                let (x, y) = inverse.map(x as f32 + 0.5, y as f32 - 0.5);
                shape
                    .position(x, y)
                    .map_or([0.0; 4], |position| line.color(position))
            }
        })
    }

    /// Draws a canvas over another that contains it.
    fn join(
        &mut self,
        source: &Canvas,
        mask: Option<&Mask>,
        canvas: &mut Canvas,
    ) -> Result<(), RasterError> {
        self.cover(mask, canvas, |x, y| {
            let row = (source.top - y) as usize;
            source.pixels[row * source.width + (x - source.left) as usize]
        })
    }

    /// Draws `color` over the canvas where the mask allows it.
    /// It receives the left and upper edges of each pixel.
    fn cover(
        &mut self,
        mask: Option<&Mask>,
        canvas: &mut Canvas,
        color: impl Fn(i32, i32) -> Pixel,
    ) -> Result<(), RasterError> {
        let (left, top, width, height) = match mask {
            Some(mask) => (mask.left, mask.top, mask.width, mask.height),
            None => (canvas.left, canvas.top, canvas.width, canvas.height),
        };
        self.spend(width * height)?;
        // A mask never leaves the canvas it was made for.
        let (first_row, first_column) =
            ((canvas.top - top) as usize, (left - canvas.left) as usize);
        for row in 0..height {
            let start = (first_row + row) * canvas.width + first_column;
            let line = &mut canvas.pixels[start..start + width];
            for (column, target) in line.iter_mut().enumerate() {
                let coverage = match mask {
                    Some(mask) => mask.coverage[row * width + column],
                    None => 255,
                };
                if coverage == 0 {
                    continue;
                }
                let coverage = f32::from(coverage) / 255.0;
                let source = color(left + column as i32, top - row as i32);
                let open = 1.0 - source[3] * coverage;
                for (target, source) in target.iter_mut().zip(source) {
                    *target = source * coverage + *target * open;
                }
            }
        }
        Ok(())
    }
}

fn hard_light(source: f32, backdrop: f32) -> f32 {
    if source <= 0.5 {
        2.0 * source * backdrop
    } else {
        1.0 - 2.0 * (1.0 - source) * (1.0 - backdrop)
    }
}

/// Combines premultiplied colors with a `COLR` composite mode.
fn composite(mode: usize, source: Pixel, backdrop: Pixel) -> Pixel {
    let (sa, ba) = (source[3], backdrop[3]);
    let weighted = |fs: f32, fb: f32| -> Pixel {
        std::array::from_fn(|index| (source[index] * fs + backdrop[index] * fb).min(1.0))
    };
    // Separable blend of the straight channels.
    let separable = |blend: fn(f32, f32) -> f32| -> Pixel {
        std::array::from_fn(|index| {
            if index == 3 {
                return sa + ba - sa * ba;
            }
            let (s, b) = (source[index], backdrop[index]);
            let straight = |value: f32, alpha: f32| if alpha > 0.0 { value / alpha } else { 0.0 };
            s * (1.0 - ba) + b * (1.0 - sa) + sa * ba * blend(straight(s, sa), straight(b, ba))
        })
    };
    match mode {
        0 => [0.0; 4],
        1 => source,
        2 => backdrop,
        3 => weighted(1.0, 1.0 - sa),
        4 => weighted(1.0 - ba, 1.0),
        5 => weighted(ba, 0.0),
        6 => weighted(0.0, sa),
        7 => weighted(1.0 - ba, 0.0),
        8 => weighted(0.0, 1.0 - sa),
        9 => weighted(ba, 1.0 - sa),
        10 => weighted(1.0 - ba, sa),
        11 => weighted(1.0 - ba, 1.0 - sa),
        12 => weighted(1.0, 1.0),
        13 => separable(|s, b| s + b - s * b),
        14 => separable(|s, b| hard_light(b, s)),
        15 => separable(f32::min),
        16 => separable(f32::max),
        17 => separable(|s, b| match (b, s) {
            (0.0, _) => 0.0,
            (_, 1.0..) => 1.0,
            _ => (b / (1.0 - s)).min(1.0),
        }),
        18 => separable(|s, b| match (b, s) {
            (1.0.., _) => 1.0,
            (_, ..=0.0) => 0.0,
            _ => 1.0 - ((1.0 - b) / s).min(1.0),
        }),
        19 => separable(hard_light),
        20 => separable(|s, b| {
            if s <= 0.5 {
                return b - (1.0 - 2.0 * s) * b * (1.0 - b);
            }
            let curve = if b <= 0.25 {
                ((16.0 * b - 12.0) * b + 4.0) * b
            } else {
                b.sqrt()
            };
            b + (2.0 * s - 1.0) * (curve - b)
        }),
        21 => separable(|s, b| (s - b).abs()),
        22 => separable(|s, b| s + b - 2.0 * s * b),
        23 => separable(|s, b| s * b),
        24..=27 => tone(mode, source, backdrop),
        _ => weighted(1.0, 1.0 - sa),
    }
}

/// Hue, saturation, color and luminosity modes.
fn tone(mode: usize, source: Pixel, backdrop: Pixel) -> Pixel {
    type Rgb = [f32; 3];
    let luminosity = |c: Rgb| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let highest = |c: Rgb| c[0].max(c[1]).max(c[2]);
    let lowest = |c: Rgb| c[0].min(c[1]).min(c[2]);
    let with_luminosity = |c: Rgb, target: f32| -> Rgb {
        let shift = target - luminosity(c);
        let c = c.map(|channel| channel + shift);
        let (low, high) = (lowest(c), highest(c));
        c.map(|channel| {
            if low < 0.0 {
                target + (channel - target) * target / (target - low)
            } else if high > 1.0 {
                target + (channel - target) * (1.0 - target) / (high - target)
            } else {
                channel
            }
        })
    };
    let with_saturation = |c: Rgb, target: f32| -> Rgb {
        let (low, high) = (lowest(c), highest(c));
        c.map(|channel| {
            if high > low {
                (channel - low) * target / (high - low)
            } else {
                0.0
            }
        })
    };
    let saturation = |c: Rgb| highest(c) - lowest(c);
    let straight = |pixel: Pixel| -> Rgb {
        std::array::from_fn(|index| {
            if pixel[3] > 0.0 {
                pixel[index] / pixel[3]
            } else {
                0.0
            }
        })
    };
    let (s, b) = (straight(source), straight(backdrop));
    let mixed = match mode {
        24 => with_luminosity(with_saturation(s, saturation(b)), luminosity(b)),
        25 => with_luminosity(with_saturation(b, saturation(s)), luminosity(b)),
        26 => with_luminosity(s, luminosity(b)),
        _ => with_luminosity(b, luminosity(s)),
    };
    let (sa, ba) = (source[3], backdrop[3]);
    std::array::from_fn(|index| match index {
        3 => sa + ba - sa * ba,
        _ => source[index] * (1.0 - ba) + backdrop[index] * (1.0 - sa) + sa * ba * mixed[index],
    })
}
