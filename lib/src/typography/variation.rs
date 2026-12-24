//! Variation data shared by CFF2 and TrueType fonts: axis
//! coordinates and item variation stores.
//!
//! A variable font is used at one fixed design position,
//! chosen when it is parsed: the `wght` and `wdth` axes
//! follow the font's `FontWeight` and `FontWidth`, and every
//! other axis keeps its default. Region scalars can therefore be computed once.

use super::FontParseError;
use super::cff::{CffResult, bytes, uint};

/// Region scalars one store may expand to. Several data
/// subtables can share a long region list.
const MAX_SCALARS: usize = 1 << 16;

pub(super) fn i16_at(data: &[u8], offset: usize) -> CffResult<i16> {
    Ok(uint(data, offset, 2)? as u16 as i16)
}

pub(super) fn f2dot14(data: &[u8], offset: usize) -> CffResult<f32> {
    Ok(f32::from(i16_at(data, offset)?) / 16384.0)
}

pub(super) fn fixed(data: &[u8], offset: usize) -> CffResult<f32> {
    Ok((uint(data, offset, 4)? as u32 as i32) as f32 / 65536.0)
}

/// Normalized coordinates (-1 to 1), one per `fvar` axis,
/// with the weight and width axes at the given values.
pub(super) fn coordinates(
    fvar: &[u8],
    avar: Option<&[u8]>,
    weight: f32,
    width: f32,
) -> CffResult<Vec<f32>> {
    let axes = uint(fvar, 4, 2)?;
    let count = uint(fvar, 8, 2)?;
    let size = uint(fvar, 10, 2)?;
    if size < 20 {
        return Err(FontParseError::InvalidTable);
    }
    let mut coordinates = Vec::new();
    for axis in 0..count {
        let at = axes + axis * size;
        let value = match bytes(fvar, at, 4)? {
            b"wght" => weight,
            b"wdth" => width,
            _ => {
                coordinates.push(0.0);
                continue;
            }
        };
        let (min, default, max) = (
            fixed(fvar, at + 4)?,
            fixed(fvar, at + 8)?,
            fixed(fvar, at + 12)?,
        );
        if !(min <= default && default <= max) {
            return Err(FontParseError::InvalidTable);
        }
        let value = value.clamp(min, max);
        coordinates.push(if value < default {
            (value - default) / (default - min)
        } else if value > default {
            (value - default) / (max - default)
        } else {
            0.0
        });
    }
    if let Some(avar) = avar {
        apply_avar(avar, &mut coordinates)?;
    }
    Ok(coordinates)
}

/// Applies the per-axis segment maps of an `avar` table.
fn apply_avar(avar: &[u8], coordinates: &mut [f32]) -> CffResult<()> {
    if uint(avar, 0, 2)? != 1 {
        return Err(FontParseError::UnsupportedFormat);
    }
    if uint(avar, 6, 2)? != coordinates.len() {
        return Err(FontParseError::InvalidTable);
    }
    let mut at = 8;
    for coordinate in coordinates {
        let count = uint(avar, at, 2)?;
        at += 2;
        let value = *coordinate;
        let mut previous: Option<(f32, f32)> = None;
        for entry in 0..count {
            let from = f2dot14(avar, at + entry * 4)?;
            let to = f2dot14(avar, at + entry * 4 + 2)?;
            if value <= from {
                *coordinate = match previous {
                    Some((from0, to0)) if from > from0 => {
                        to0 + (value - from0) / (from - from0) * (to - to0)
                    }
                    _ => to,
                };
                break;
            }
            previous = Some((from, to));
        }
        at += count * 4;
    }
    Ok(())
}

/// Influence of one region along one axis.
pub(super) fn axis_scalar(start: f32, peak: f32, end: f32, value: f32) -> f32 {
    let invalid = start > peak || peak > end || (start < 0.0 && end > 0.0);
    if peak == 0.0 || invalid || value == peak {
        1.0
    } else if value <= start || value >= end {
        0.0
    } else if value < peak {
        (value - start) / (peak - start)
    } else {
        (end - value) / (end - peak)
    }
}

/// One item variation data subtable.
#[derive(Debug)]
struct ItemData {
    /// Offset of the delta rows.
    rows: usize,
    items: usize,
    /// Leading deltas stored in the wider integer type.
    wide: usize,
    long: bool,
    scalars: Vec<f32>,
}

/// Item variation store evaluated at fixed coordinates.
#[derive(Debug, Default)]
pub(super) struct VariationStore {
    data: Vec<ItemData>,
}

impl VariationStore {
    /// Reads the store at `offset` of `table`.
    pub(super) fn parse(table: &[u8], offset: usize, coordinates: &[f32]) -> CffResult<Self> {
        let store = table.get(offset..).ok_or(FontParseError::UnexpectedEnd)?;
        if uint(store, 0, 2)? != 1 {
            return Err(FontParseError::UnsupportedFormat);
        }
        let list = uint(store, 2, 4)?;
        let axes = uint(store, list, 2)?;
        let region_count = uint(store, list + 2, 2)?;
        if axes != coordinates.len() {
            return Err(FontParseError::InvalidTable);
        }
        // Bounds the loop below even with zero axes.
        bytes(store, list + 4, region_count * axes * 6)?;
        let mut regions = Vec::with_capacity(region_count);
        for region in 0..region_count {
            let mut scalar = 1.0;
            for (axis, &value) in coordinates.iter().enumerate() {
                let at = list + 4 + (region * axes + axis) * 6;
                scalar *= axis_scalar(
                    f2dot14(store, at)?,
                    f2dot14(store, at + 2)?,
                    f2dot14(store, at + 4)?,
                    value,
                );
            }
            regions.push(scalar);
        }

        let count = uint(store, 6, 2)?;
        let mut data = Vec::new();
        let mut total = 0;
        for entry in 0..count {
            let at = uint(store, 8 + entry * 4, 4)?;
            let words = uint(store, at + 2, 2)?;
            let indexes = uint(store, at + 4, 2)?;
            total += indexes;
            if total > MAX_SCALARS || words & 0x7FFF > indexes {
                return Err(FontParseError::InvalidTable);
            }
            let scalars = (0..indexes)
                .map(|index| {
                    let region = uint(store, at + 6 + index * 2, 2)?;
                    regions
                        .get(region)
                        .copied()
                        .ok_or(FontParseError::InvalidTable)
                })
                .collect::<CffResult<Vec<f32>>>()?;
            data.push(ItemData {
                rows: offset + at + 6 + indexes * 2,
                items: uint(store, at, 2)?,
                wide: words & 0x7FFF,
                long: words & 0x8000 != 0,
                scalars,
            });
        }
        Ok(Self { data })
    }

    /// Region scalars of data subtable `index`.
    pub(super) fn scalars(&self, index: usize) -> Option<&[f32]> {
        self.data.get(index).map(|data| data.scalars.as_slice())
    }

    /// Interpolated delta of one item. Indexes outside the
    /// store mean "no variation".
    fn delta(&self, table: &[u8], outer: usize, inner: usize) -> CffResult<f32> {
        let Some(data) = self.data.get(outer).filter(|data| inner < data.items) else {
            return Ok(0.0);
        };
        let (wide, narrow) = if data.long { (4, 2) } else { (2, 1) };
        let regions = data.scalars.len();
        let row_size = data.wide * wide + (regions - data.wide) * narrow;
        let mut at = data.rows + inner * row_size;
        let mut sum = 0.0;
        for (region, scalar) in data.scalars.iter().enumerate() {
            let size = if region < data.wide { wide } else { narrow };
            let raw = uint(table, at, size)?;
            at += size;
            let value = match size {
                1 => f32::from(raw as u8 as i8),
                2 => f32::from(raw as u16 as i16),
                _ => raw as u32 as i32 as f32,
            };
            sum += value * scalar;
        }
        Ok(sum)
    }
}

/// Glyph-to-item mapping of an `HVAR` table.
#[derive(Debug, Clone, Copy)]
struct IndexMap {
    entries: usize,
    count: usize,
    entry_size: usize,
    inner_bits: usize,
}

/// Advance-width variations (`HVAR`).
#[derive(Debug)]
pub(super) struct AdvanceVariations {
    store: VariationStore,
    map: Option<IndexMap>,
}

impl AdvanceVariations {
    pub(super) fn parse(hvar: &[u8], coordinates: &[f32]) -> CffResult<Self> {
        if uint(hvar, 0, 2)? != 1 {
            return Err(FontParseError::UnsupportedFormat);
        }
        let store = VariationStore::parse(hvar, uint(hvar, 4, 4)?, coordinates)?;
        let at = uint(hvar, 8, 4)?;
        let map = if at == 0 {
            None
        } else {
            let count_size = match uint(hvar, at, 1)? {
                0 => 2,
                1 => 4,
                _ => return Err(FontParseError::UnsupportedFormat),
            };
            let format = uint(hvar, at + 1, 1)?;
            Some(IndexMap {
                entries: at + 2 + count_size,
                count: uint(hvar, at + 2, count_size)?,
                entry_size: ((format >> 4) & 3) + 1,
                inner_bits: (format & 15) + 1,
            })
        };
        Ok(Self { store, map })
    }

    /// Advance delta of `glyph` in font units.
    pub(super) fn delta(&self, hvar: &[u8], glyph: usize) -> CffResult<f32> {
        let (outer, inner) = match self.map {
            // The last entry also covers later glyphs.
            Some(map) if map.count > 0 => {
                let at = map.entries + glyph.min(map.count - 1) * map.entry_size;
                let entry = uint(hvar, at, map.entry_size)?;
                (entry >> map.inner_bits, entry & ((1 << map.inner_bits) - 1))
            }
            _ => (0, glyph),
        };
        self.store.delta(hvar, outer, inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_scalars_follow_the_tent() {
        assert_eq!(axis_scalar(0.0, 1.0, 1.0, 0.25), 0.25);
        assert_eq!(axis_scalar(0.0, 0.5, 1.0, 0.75), 0.5);
        assert_eq!(axis_scalar(0.0, 0.5, 1.0, 0.0), 0.0);
        assert_eq!(axis_scalar(-1.0, -1.0, 0.0, 0.5), 0.0);
        // A zero peak does not constrain the axis.
        assert_eq!(axis_scalar(0.0, 0.0, 0.0, 0.7), 1.0);
    }

    #[test]
    fn weight_is_clamped_normalized_and_remapped() {
        let mut fvar = vec![0, 1, 0, 0, 0, 16, 0, 2, 0, 2, 0, 20, 0, 0, 0, 0];
        for (tag, values) in [(b"opsz", [8, 20, 60]), (b"wght", [200, 400, 900])] {
            fvar.extend(tag);
            for value in values {
                fvar.extend((value * 65536i32).to_be_bytes());
            }
            fvar.extend([0; 4]);
        }
        let at = |weight| coordinates(&fvar, None, weight, 100.0).unwrap();
        assert_eq!(at(400.0), [0.0, 0.0]);
        assert_eq!(at(300.0), [0.0, -0.5]);
        assert_eq!(at(650.0), [0.0, 0.5]);
        assert_eq!(at(1000.0), [0.0, 1.0]);

        let mut wide = fvar.clone();
        wide[16..36].copy_from_slice(&[0; 20]);
        wide[16..20].copy_from_slice(b"wdth");
        for (at, value) in [(20, 50i32), (24, 100), (28, 200)] {
            wide[at..at + 4].copy_from_slice(&(value * 65536).to_be_bytes());
        }
        assert_eq!(coordinates(&wide, None, 400.0, 75.0).unwrap(), [-0.5, 0.0]);

        // Identity for opsz; 0.5 maps to 0.25 for wght.
        let mut avar = vec![0, 1, 0, 0, 0, 0, 0, 2, 0, 0, 0, 4];
        for (from, to) in [(-1.0, -1.0), (0.0, 0.0), (0.5, 0.25), (1.0, 1.0)] {
            for value in [from, to] {
                avar.extend(((value * 16384.0) as i16).to_be_bytes());
            }
        }
        let mapped = |weight| coordinates(&fvar, Some(&avar), weight, 100.0).unwrap()[1];
        assert_eq!(mapped(650.0), 0.25);
        assert_eq!(mapped(775.0), 0.625);
        assert_eq!(mapped(900.0), 1.0);
    }
}
