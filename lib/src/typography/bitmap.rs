//! Color bitmaps of `CBLC`/`CBDT` fonts, scaled to the text
//! size.

use super::cff::{CffResult, bytes, uint};
use super::color::{Canvas, MAX_SIDE, Pixel};
use super::{FontParseError, FontParser, GlyphId, SubpixelOffset, png};

/// A strike: the bitmaps drawn for one size.
struct Strike {
    /// Offset and count of its index subtables.
    subtables: usize,
    count: usize,
    ppem: f32,
}

/// Bitmap of a glyph and its place in strike pixels.
struct Bitmap {
    image: png::Image,
    left: f32,
    top: f32,
    ppem: f32,
}

pub(super) fn has_bitmaps(parser: &FontParser<'_>) -> bool {
    parser.table(*b"CBLC").is_ok() && parser.table(*b"CBDT").is_ok()
}

/// Draws the bitmap of a glyph at `size` pixels per em; `None`
/// when the font has none for it.
pub(super) fn draw(
    parser: &FontParser<'_>,
    glyph: GlyphId,
    size: f32,
    offset: SubpixelOffset,
) -> CffResult<Option<Canvas>> {
    if !has_bitmaps(parser) {
        return Ok(None);
    }
    let Some(bitmap) = find(parser, glyph, size)? else {
        return Ok(None);
    };
    let scale = size / bitmap.ppem;
    let (left, top) = (
        bitmap.left * scale + offset.x(),
        bitmap.top * scale - offset.y(),
    );
    let (width, height) = (bitmap.image.width, bitmap.image.height);
    if width.max(height) as f32 * scale >= MAX_SIDE as f32 {
        return Err(FontParseError::InvalidGlyph);
    }
    let columns = Resampling::new(width, scale, left);
    // Rows go down from the top.
    let rows = Resampling::new(height, scale, -top);
    let Some(mut canvas) = Canvas::new(
        columns.start,
        -rows.start,
        columns.weights.len(),
        rows.weights.len(),
    ) else {
        return Err(FontParseError::InvalidGlyph);
    };
    let source: Vec<Pixel> = bitmap
        .image
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|rgba| {
            let alpha = f32::from(rgba[3]) / 255.0;
            let channel = |index: usize| f32::from(rgba[index]) / 255.0 * alpha;
            [channel(0), channel(1), channel(2), alpha]
        })
        .collect();
    // Across first, then down.
    let mut lines = vec![[0.0; 4]; canvas.width * height];
    for y in 0..height {
        for (x, (first, weights)) in columns.weights.iter().enumerate() {
            let source = &source[y * width + first..];
            lines[y * canvas.width + x] = blend(source.iter(), weights);
        }
    }
    for (y, (first, weights)) in rows.weights.iter().enumerate() {
        for x in 0..canvas.width {
            let column = lines[first * canvas.width + x..]
                .iter()
                .step_by(canvas.width);
            canvas.pixels[y * canvas.width + x] = blend(column, weights);
        }
    }
    Ok(Some(canvas))
}

fn blend<'a>(pixels: impl Iterator<Item = &'a Pixel>, weights: &[f32]) -> Pixel {
    let mut sum = [0.0; 4];
    for (pixel, weight) in pixels.zip(weights) {
        for (sum, channel) in sum.iter_mut().zip(pixel) {
            *sum += channel * weight;
        }
    }
    sum
}

/// Source pixels that make up each target pixel of an axis, with
/// a triangle filter as wide as the larger of both pixels.
struct Resampling {
    /// Position of the first target pixel.
    start: i32,
    /// First source pixel and the weights from it on.
    weights: Vec<(usize, Vec<f32>)>,
}

impl Resampling {
    fn new(length: usize, scale: f32, origin: f32) -> Self {
        let start = origin.floor();
        let end = (origin + length as f32 * scale).ceil();
        let radius = (1.0 / scale).max(1.0);
        let weights = (0..(end - start) as usize)
            .map(|target| {
                let center = (start + target as f32 + 0.5 - origin) / scale;
                let first = (center - radius).floor().max(0.0) as usize;
                let last = ((center + radius).ceil().max(0.0) as usize).min(length);
                let weights = (first.min(last)..last)
                    .map(|source| {
                        let distance = (source as f32 + 0.5 - center).abs();
                        (1.0 - distance / radius).max(0.0) / radius
                    })
                    .collect();
                (first.min(last), weights)
            })
            .collect();
        Self {
            start: start as i32,
            weights,
        }
    }
}

fn strikes(cblc: &[u8]) -> CffResult<Vec<Strike>> {
    if !matches!(uint(cblc, 0, 2)?, 2 | 3) {
        return Err(FontParseError::UnsupportedFormat);
    }
    let count = uint(cblc, 4, 4)?;
    bytes(cblc, 8, count.saturating_mul(48))?;
    let mut strikes = Vec::new();
    for strike in 0..count {
        let at = 8 + strike * 48;
        let (ppem, depth) = (uint(cblc, at + 45, 1)?, uint(cblc, at + 46, 1)?);
        if ppem != 0 && depth == 32 {
            strikes.push(Strike {
                subtables: uint(cblc, at, 4)?,
                count: uint(cblc, at + 8, 4)?,
                ppem: ppem as f32,
            });
        }
    }
    Ok(strikes)
}

fn find(parser: &FontParser<'_>, glyph: GlyphId, size: f32) -> CffResult<Option<Bitmap>> {
    let cblc = parser.table(*b"CBLC")?;
    let mut strikes = strikes(cblc)?;
    // The smallest one that does not need enlarging, then the
    // rest from large to small.
    strikes.sort_by(|a, b| match (a.ppem >= size, b.ppem >= size) {
        (true, true) => a.ppem.total_cmp(&b.ppem),
        (false, false) => b.ppem.total_cmp(&a.ppem),
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
    });
    for strike in strikes {
        if let Some(bitmap) = strike.bitmap(cblc, parser.table(*b"CBDT")?, glyph.0)? {
            return Ok(Some(bitmap));
        }
    }
    Ok(None)
}

impl Strike {
    fn bitmap(&self, cblc: &[u8], cbdt: &[u8], glyph: u16) -> CffResult<Option<Bitmap>> {
        let glyph = usize::from(glyph);
        let entries = bytes(cblc, self.subtables, self.count.saturating_mul(8))?;
        for entry in entries.as_chunks::<8>().0 {
            let (first, last) = (uint(entry, 0, 2)?, uint(entry, 2, 2)?);
            if !(first..=last).contains(&glyph) {
                continue;
            }
            let table = cblc
                .get(self.subtables.saturating_add(uint(entry, 4, 4)?)..)
                .ok_or(FontParseError::UnexpectedEnd)?;
            let Some((start, length)) = locate(table, glyph, first)? else {
                return Ok(None);
            };
            let data = bytes(cbdt, uint(table, 4, 4)?.saturating_add(start), length)?;
            return self.decode(table, data).map(Some);
        }
        Ok(None)
    }

    fn decode(&self, table: &[u8], data: &[u8]) -> CffResult<Bitmap> {
        // Height, width and bearings open both metrics formats.
        let (metrics, at) = match uint(table, 2, 2)? {
            17 => (data, 5),
            18 => (data, 8),
            19 => (bytes(table, 12, 8)?, 0),
            _ => return Err(FontParseError::UnsupportedFormat),
        };
        let bearing = |at: usize| uint(metrics, at, 1).map(|value| f32::from(value as u8 as i8));
        let file = bytes(data, at + 4, uint(data, at, 4)?)?;
        Ok(Bitmap {
            image: png::decode(file).ok_or(FontParseError::InvalidGlyph)?,
            left: bearing(2)?,
            top: bearing(3)?,
            ppem: self.ppem,
        })
    }
}

/// Offset and length of the data of a glyph covered by an index
/// subtable that starts at glyph `first`.
fn locate(table: &[u8], glyph: usize, first: usize) -> CffResult<Option<(usize, usize)>> {
    let index = glyph - first;
    let between = |start: usize, end: usize| {
        let length = end.checked_sub(start).ok_or(FontParseError::InvalidTable)?;
        Ok((length != 0).then_some((start, length)))
    };
    match uint(table, 0, 2)? {
        1 => between(
            uint(table, 8 + index * 4, 4)?,
            uint(table, 12 + index * 4, 4)?,
        ),
        2 => {
            let size = uint(table, 8, 4)?;
            Ok(Some((index.saturating_mul(size), size)))
        }
        3 => between(
            uint(table, 8 + index * 2, 2)?,
            uint(table, 10 + index * 2, 2)?,
        ),
        4 => {
            let count = uint(table, 8, 4)?;
            let pairs = bytes(table, 12, count.saturating_add(1).saturating_mul(4))?;
            for pair in 0..count {
                if uint(pairs, pair * 4, 2)? == glyph {
                    return between(uint(pairs, pair * 4 + 2, 2)?, uint(pairs, pair * 4 + 6, 2)?);
                }
            }
            Ok(None)
        }
        5 => {
            let size = uint(table, 8, 4)?;
            let count = uint(table, 20, 4)?;
            let glyphs = bytes(table, 24, count.saturating_mul(2))?;
            for index in 0..count {
                if uint(glyphs, index * 2, 2)? == glyph {
                    return Ok(Some((index.saturating_mul(size), size)));
                }
            }
            Ok(None)
        }
        _ => Err(FontParseError::UnsupportedFormat),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_keeps_the_total_of_inner_pixels() {
        for (scale, origin) in [(0.5, 0.0), (0.37, 0.25), (1.0, 0.0), (2.5, -3.75)] {
            let resampling = Resampling::new(40, scale, origin);
            assert_eq!(resampling.start, origin.floor() as i32);
            let middle = &resampling.weights[resampling.weights.len() / 2];
            let total: f32 = middle.1.iter().sum();
            assert!((total - 1.0).abs() < 0.02, "{scale}: {total}");
        }
        // One to one: every pixel copies its own.
        let same = Resampling::new(3, 1.0, 5.0);
        assert_eq!(same.start, 5);
        for (index, (first, weights)) in same.weights.iter().enumerate() {
            assert_eq!(weights[index - first], 1.0);
        }
    }

    #[test]
    fn index_subtables_locate_glyph_data() {
        let table = |format: u16, body: &[u8]| {
            let mut table = format.to_be_bytes().to_vec();
            table.extend([0, 17, 0, 0, 0, 4]);
            table.extend(body);
            table
        };
        let offsets = table(3, &[0, 0, 0, 10, 0, 10, 0, 30]);
        assert_eq!(locate(&offsets, 5, 5).unwrap(), Some((0, 10)));
        // An empty range is a missing glyph.
        assert_eq!(locate(&offsets, 6, 5).unwrap(), None);
        assert_eq!(locate(&offsets, 7, 5).unwrap(), Some((10, 20)));
        assert!(locate(&offsets, 8, 5).is_err());

        let equal = table(2, &[0, 0, 0, 9]);
        assert_eq!(locate(&equal, 8, 5).unwrap(), Some((27, 9)));
        let sparse = table(4, &[0, 0, 0, 2, 0, 5, 0, 0, 0, 9, 0, 8, 0, 0, 0, 20]);
        assert_eq!(locate(&sparse, 9, 5).unwrap(), Some((8, 12)));
        assert_eq!(locate(&sparse, 7, 5).unwrap(), None);
        let listed = [&[0, 0, 0, 7][..], &[0; 8], &[0, 0, 0, 2, 0, 5, 0, 9]].concat();
        assert_eq!(locate(&table(5, &listed), 9, 5).unwrap(), Some((7, 7)));
    }
}
