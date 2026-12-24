//! Outline variations of TrueType fonts (`gvar`).
//!
//! The tuple scalars depend only on the design position,
//! which is fixed when the font is parsed. Deltas are decoded
//! when a glyph is read.

use super::FontParseError;
use super::cff::{CffResult, bytes, uint};
use super::rasterizer::MAX_POINTS;
use super::variation::{AdvanceVariations, axis_scalar, f2dot14};

/// Points after those of the outline: the origin, the advance
/// and their vertical counterparts.
pub(super) const PHANTOM_POINTS: usize = 4;

const LONG_OFFSETS: usize = 0x0001;
const SHARED_POINT_NUMBERS: usize = 0x8000;
const EMBEDDED_PEAK: usize = 0x8000;
const INTERMEDIATE_REGION: usize = 0x4000;
const PRIVATE_POINT_NUMBERS: usize = 0x2000;

/// Points of a glyph before it is varied.
pub(super) struct Outline<'a> {
    /// Without the phantom points.
    pub(super) points: &'a [(f32, f32)],
    /// Index of the last point of each contour. Points that the
    /// font leaves out move with their contour; a composite glyph
    /// has one point per component and no contours.
    pub(super) contours: &'a [usize],
}

/// Variations of a font at a design position.
#[derive(Debug)]
pub(super) struct GlyphVariations {
    coordinates: Vec<f32>,
    /// `HVAR` data, when the font has it.
    pub(super) advances: Option<AdvanceVariations>,
}

/// Sequential reader of packed point numbers and deltas.
struct Packed<'a> {
    data: &'a [u8],
    at: usize,
}

impl Packed<'_> {
    fn next(&mut self, size: usize) -> CffResult<usize> {
        let value = uint(self.data, self.at, size)?;
        self.at += size;
        Ok(value)
    }

    /// Point numbers of a tuple; `None` stands for all points.
    fn points(&mut self) -> CffResult<Option<Vec<usize>>> {
        let first = self.next(1)?;
        let count = if first & 0x80 != 0 {
            (first & 0x7F) << 8 | self.next(1)?
        } else {
            first
        };
        if count == 0 {
            return Ok(None);
        }
        let mut points = Vec::with_capacity(count);
        let mut point = 0;
        while points.len() < count {
            let control = self.next(1)?;
            let size = if control & 0x80 != 0 { 2 } else { 1 };
            for _ in 0..=control & 0x7F {
                if points.len() == count {
                    return Err(FontParseError::InvalidTable);
                }
                point += self.next(size)?;
                points.push(point);
            }
        }
        Ok(Some(points))
    }

    fn deltas(&mut self, count: usize) -> CffResult<Vec<f32>> {
        let mut deltas = Vec::with_capacity(count);
        while deltas.len() < count {
            let control = self.next(1)?;
            let run = (control & 0x3F) + 1;
            if deltas.len() + run > count {
                return Err(FontParseError::InvalidTable);
            }
            for _ in 0..run {
                deltas.push(match control & 0xC0 {
                    0x80 => 0.0,
                    0x40 => f32::from(self.next(2)? as u16 as i16),
                    0x00 => f32::from(self.next(1)? as u8 as i8),
                    _ => self.next(4)? as u32 as i32 as f32,
                });
            }
        }
        Ok(deltas)
    }
}

impl GlyphVariations {
    pub(super) fn parse(
        gvar: &[u8],
        glyph_count: u16,
        coordinates: Vec<f32>,
        advances: Option<AdvanceVariations>,
    ) -> CffResult<Self> {
        if uint(gvar, 0, 2)? != 1 {
            return Err(FontParseError::UnsupportedFormat);
        }
        let entry = if uint(gvar, 14, 2)? & LONG_OFFSETS != 0 {
            4
        } else {
            2
        };
        if uint(gvar, 4, 2)? != coordinates.len() || uint(gvar, 12, 2)? != usize::from(glyph_count)
        {
            return Err(FontParseError::InvalidTable);
        }
        bytes(gvar, 20, (usize::from(glyph_count) + 1) * entry)?;
        let shared = uint(gvar, 6, 2)? * coordinates.len() * 2;
        bytes(gvar, uint(gvar, 8, 4)?, shared)?;
        Ok(Self {
            coordinates,
            advances,
        })
    }

    /// Variation data of a glyph; empty when it does not vary.
    fn glyph_data<'a>(&self, gvar: &'a [u8], glyph: u16) -> CffResult<&'a [u8]> {
        let offset = |index: usize| {
            if uint(gvar, 14, 2)? & LONG_OFFSETS != 0 {
                uint(gvar, 20 + index * 4, 4)
            } else {
                Ok(uint(gvar, 20 + index * 2, 2)? * 2)
            }
        };
        let (start, end) = (offset(usize::from(glyph))?, offset(usize::from(glyph) + 1)?);
        let length = end.checked_sub(start).ok_or(FontParseError::InvalidTable)?;
        bytes(gvar, uint(gvar, 16, 4)? + start, length)
    }

    /// Influence of a tuple whose header extends to `at`, which
    /// moves past the coordinates stored in it.
    fn scalar(&self, gvar: &[u8], data: &[u8], index: usize, at: &mut usize) -> CffResult<f32> {
        let size = self.coordinates.len() * 2;
        let peaks = if index & EMBEDDED_PEAK != 0 {
            *at += size;
            bytes(data, *at - size, size)?
        } else {
            let index = index & 0x0FFF;
            if index >= uint(gvar, 6, 2)? {
                return Err(FontParseError::InvalidTable);
            }
            bytes(gvar, uint(gvar, 8, 4)? + index * size, size)?
        };
        let region = if index & INTERMEDIATE_REGION != 0 {
            *at += size * 2;
            Some(bytes(data, *at - size * 2, size * 2)?)
        } else {
            None
        };
        let mut scalar = 1.0;
        for (axis, &value) in self.coordinates.iter().enumerate() {
            let peak = f2dot14(peaks, axis * 2)?;
            let (start, end) = match region {
                Some(region) => (
                    f2dot14(region, axis * 2)?,
                    f2dot14(region, size + axis * 2)?,
                ),
                None => (peak.min(0.0), peak.max(0.0)),
            };
            scalar *= axis_scalar(start, peak, end, value);
        }
        Ok(scalar)
    }

    /// Displacement of every point of a glyph and of its phantom
    /// points; empty when it does not vary.
    pub(super) fn deltas(
        &self,
        gvar: &[u8],
        glyph: u16,
        outline: &Outline<'_>,
    ) -> CffResult<Vec<(f32, f32)>> {
        let data = self.glyph_data(gvar, glyph)?;
        if data.is_empty() {
            return Ok(Vec::new());
        }
        let total = outline.points.len() + PHANTOM_POINTS;
        if total > MAX_POINTS + PHANTOM_POINTS {
            return Err(FontParseError::InvalidGlyph);
        }
        let count = uint(data, 0, 2)?;
        let mut serialized = uint(data, 2, 2)?;
        let shared = if count & SHARED_POINT_NUMBERS != 0 {
            let mut packed = Packed {
                data,
                at: serialized,
            };
            let points = packed.points()?;
            serialized = packed.at;
            points
        } else {
            None
        };

        let mut sum = vec![(0.0, 0.0); total];
        let mut tuple = Vec::new();
        let mut touched = Vec::new();
        let mut at = 4;
        for _ in 0..count & 0x0FFF {
            let size = uint(data, at, 2)?;
            let index = uint(data, at + 2, 2)?;
            at += 4;
            let scalar = self.scalar(gvar, data, index, &mut at)?;
            let start = serialized;
            serialized += size;
            if scalar == 0.0 {
                continue;
            }
            let mut packed = Packed {
                data: bytes(data, start, size)?,
                at: 0,
            };
            let private;
            let points = if index & PRIVATE_POINT_NUMBERS != 0 {
                private = packed.points()?;
                &private
            } else {
                &shared
            };
            let listed = points.as_ref().map_or(total, Vec::len);
            let xs = packed.deltas(listed)?;
            let ys = packed.deltas(listed)?;
            let Some(points) = points else {
                for (sum, delta) in sum.iter_mut().zip(xs.into_iter().zip(ys)) {
                    sum.0 += delta.0 * scalar;
                    sum.1 += delta.1 * scalar;
                }
                continue;
            };
            tuple.clear();
            tuple.resize(total, (0.0, 0.0));
            touched.clear();
            touched.resize(total, false);
            for (&point, delta) in points.iter().zip(xs.into_iter().zip(ys)) {
                // Numbers past the outline are ignored.
                if let Some(slot) = tuple.get_mut(point) {
                    *slot = delta;
                    touched[point] = true;
                }
            }
            let mut first = 0;
            for &last in outline.contours {
                if last >= outline.points.len() || last < first {
                    return Err(FontParseError::InvalidGlyph);
                }
                interpolate(
                    &outline.points[first..=last],
                    &touched[first..=last],
                    &mut tuple[first..=last],
                );
                first = last + 1;
            }
            for (sum, delta) in sum.iter_mut().zip(&tuple) {
                sum.0 += delta.0 * scalar;
                sum.1 += delta.1 * scalar;
            }
        }
        Ok(sum)
    }
}

/// Moves the untouched points of a contour with the nearest
/// touched points before and after them.
fn interpolate(points: &[(f32, f32)], touched: &[bool], deltas: &mut [(f32, f32)]) {
    let count = points.len();
    let Some(first) = touched.iter().position(|&touched| touched) else {
        return;
    };
    let mut before = first;
    for step in 1..=count {
        let after = (first + step) % count;
        if !touched[after] {
            continue;
        }
        let mut index = (before + 1) % count;
        while index != after {
            let axis = |of: fn((f32, f32)) -> f32| {
                inferred(
                    of(points[index]),
                    (of(points[before]), of(deltas[before])),
                    (of(points[after]), of(deltas[after])),
                )
            };
            deltas[index] = (axis(|point| point.0), axis(|point| point.1));
            index = (index + 1) % count;
        }
        before = after;
    }
}

/// Delta at `value` given two references with their deltas.
fn inferred(value: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    if a.0 == b.0 {
        return if a.1 == b.1 { a.1 } else { 0.0 };
    }
    let (low, high) = if a.0 < b.0 { (a, b) } else { (b, a) };
    if value <= low.0 {
        low.1
    } else if value >= high.0 {
        high.1
    } else {
        low.1 + (value - low.0) / (high.0 - low.0) * (high.1 - low.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_left_out_follow_their_neighbours() {
        let points = [(0.0, 0.0), (50.0, 0.0), (100.0, 0.0), (120.0, 40.0)];
        let mut deltas = [(10.0, 5.0), (0.0, 0.0), (30.0, 5.0), (0.0, 0.0)];
        interpolate(&points, &[true, false, true, false], &mut deltas);
        // Halfway, and beyond the last reference.
        assert_eq!(deltas[1], (20.0, 5.0));
        assert_eq!(deltas[3], (30.0, 5.0));

        // A single reference moves the whole contour.
        let mut deltas = [(0.0, 0.0), (7.0, -2.0), (0.0, 0.0), (0.0, 0.0)];
        interpolate(&points, &[false, true, false, false], &mut deltas);
        assert_eq!(deltas, [(7.0, -2.0); 4]);
    }

    #[test]
    fn packed_numbers_and_deltas() {
        let mut packed = Packed {
            // Three points: 2, 5 and 5 + 300.
            data: &[3, 1, 2, 3, 0x80, 1, 44],
            at: 0,
        };
        assert_eq!(packed.points().unwrap(), Some(vec![2, 5, 305]));
        let mut packed = Packed {
            data: &[0x81, 0x01, 0xFF, 2, 0x40, 1, 0],
            at: 0,
        };
        assert_eq!(packed.deltas(5).unwrap(), [0.0, 0.0, -1.0, 2.0, 256.0]);
        let mut packed = Packed {
            data: &[0x83],
            at: 0,
        };
        assert!(packed.deltas(3).is_err());
    }
}
