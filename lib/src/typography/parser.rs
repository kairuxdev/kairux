use std::collections::HashMap;
use std::fmt;

use super::{Font, GlyphId};

/// Errors encountered while parsing a font.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontParseError {
    InvalidHeader,
    UnsupportedFormat,
    MissingTable([u8; 4]),
    InvalidTable,
    UnexpectedEnd,
    InvalidGlyph,
}

impl fmt::Display for FontParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHeader => {
                write!(f, "Invalid font header")
            }
            Self::UnsupportedFormat => {
                write!(f, "Unsupported font format")
            }
            Self::MissingTable(tag) => {
                write!(f, "Missing font table: {}", String::from_utf8_lossy(tag))
            }
            Self::InvalidTable => {
                write!(f, "Invalid font table")
            }
            Self::UnexpectedEnd => {
                write!(f, "Unexpected end of font data")
            }
            Self::InvalidGlyph => {
                write!(f, "Invalid glyph")
            }
        }
    }
}

impl std::error::Error for FontParseError {}

/// General metrics expressed in font units.
#[derive(Debug, Clone, Copy)]
pub struct FontMetrics {
    pub units_per_em: u16,
    pub ascender: i16,
    pub descender: i16,
    pub line_gap: i16,
    pub glyph_count: u16,
}

/// Horizontal metrics without rasterization.
#[derive(Debug, Clone, Copy)]
pub struct HorizontalMetrics {
    pub advance_width: u16,
    pub left_side_bearing: i16,
}

/// Record of a TrueType table.
#[derive(Debug, Clone, Copy)]
struct TableRecord {
    offset: usize,
    length: usize,
}

/// Safe big-endian data reader.
#[derive(Clone, Copy)]
struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data }
    }

    fn bytes(&self, offset: usize, length: usize) -> Result<&'a [u8], FontParseError> {
        let end = offset
            .checked_add(length)
            .ok_or(FontParseError::InvalidTable)?;

        self.data
            .get(offset..end)
            .ok_or(FontParseError::UnexpectedEnd)
    }

    fn u16(&self, offset: usize) -> Result<u16, FontParseError> {
        let bytes = self.bytes(offset, 2)?;

        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn i16(&self, offset: usize) -> Result<i16, FontParseError> {
        Ok(self.u16(offset)? as i16)
    }

    fn u32(&self, offset: usize) -> Result<u32, FontParseError> {
        let bytes = self.bytes(offset, 4)?;

        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
}

/// Shared parsed-program cache handle (KPA-04A/KTE.3B/C):
/// `(script tag, language tag)` -> built program, parsed
/// once per font instead of on every layout call.
type ProgramCache<P> = std::sync::Arc<
    std::sync::Mutex<std::collections::HashMap<([u8; 4], Option<[u8; 4]>), std::sync::Arc<P>>>,
>;

/// TrueType font parser.
#[derive(Clone)]
pub struct FontParser<'a> {
    reader: Reader<'a>,
    tables: std::sync::Arc<HashMap<[u8; 4], TableRecord>>,
    metrics: FontMetrics,
    loca_format: i16,
    horizontal_metric_count: u16,
    kern_cache: std::sync::Arc<std::sync::Mutex<HashMap<(u16, u16), i32>>>,
    /// Shared GSUB `liga` set cache (KPA-04A): parsed once per
    /// font instead of on every layout call.
    /// KTE.3B GSUB programs by script tag (shared per font).
    gsub_programs: ProgramCache<crate::typography::gsub::GsubProgram>,
    gpos_programs: ProgramCache<crate::typography::gpos::GposProgram>,
}

impl<'a> FontParser<'a> {
    pub fn parse(font: &'a Font) -> Result<Self, FontParseError> {
        let reader = Reader::new(font.data());

        if font.data().len() < 12 {
            return Err(FontParseError::InvalidHeader);
        }

        // Collection table offsets are absolute within the shared file.
        let directory = if reader.bytes(0, 4)? == b"ttcf" {
            let version = reader.u32(4)?;
            if !matches!(version, 0x0001_0000 | 0x0002_0000) {
                return Err(FontParseError::UnsupportedFormat);
            }
            let count = reader.u32(8)?;
            if font.face_index() >= count {
                return Err(FontParseError::InvalidHeader);
            }
            let entry = (font.face_index() as usize)
                .checked_mul(4)
                .and_then(|n| n.checked_add(12))
                .ok_or(FontParseError::InvalidHeader)?;
            reader.u32(entry)? as usize
        } else {
            if font.face_index() != 0 {
                return Err(FontParseError::InvalidHeader);
            }
            0
        };
        reader.bytes(directory, 12)?;
        if reader.u32(directory)? != 0x0001_0000 {
            return Err(FontParseError::UnsupportedFormat);
        }
        let table_count = usize::from(reader.u16(directory + 4)?);
        reader.bytes(directory, 12 + table_count * 16)?;

        let mut tables = HashMap::new();

        for index in 0..table_count {
            let position = directory + 12 + index * 16;

            let tag = reader.bytes(position, 4)?;

            let offset = reader.u32(position + 8)? as usize;
            let length = reader.u32(position + 12)? as usize;

            // Verify that the table lies within the file.
            reader.bytes(offset, length)?;

            // Duplicate tags are malformed (TYP-15): silently
            // overwriting would make table selection depend on
            // directory order.
            let key = [tag[0], tag[1], tag[2], tag[3]];
            if tables.contains_key(&key) {
                return Err(FontParseError::InvalidTable);
            }
            tables.insert(key, TableRecord { offset, length });
        }

        let mut parser = Self {
            reader,
            tables: std::sync::Arc::new(tables),
            metrics: FontMetrics {
                units_per_em: 0,
                ascender: 0,
                descender: 0,
                line_gap: 0,
                glyph_count: 0,
            },
            loca_format: 0,
            horizontal_metric_count: 0,
            kern_cache: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
            gsub_programs: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            gpos_programs: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
        };

        parser.read_metadata()?;

        Ok(parser)
    }

    /// Builds a parser from a cached parsed font (06B):
    /// the table directory and metrics are shared via Arc,
    /// no re-parse per glyph/layout call.
    pub fn from_parsed(parsed: &'a ParsedFont) -> Self {
        Self {
            reader: Reader::new(&parsed.data),
            tables: parsed.tables.clone(),
            metrics: parsed.metrics,
            loca_format: parsed.loca_format,
            horizontal_metric_count: parsed.horizontal_metric_count,
            kern_cache: parsed.kern_cache.clone(),
            gsub_programs: parsed.gsub_programs.clone(),
            gpos_programs: parsed.gpos_programs.clone(),
        }
    }

    /// GPOS execution program for `script_tag` (KTE.3C),
    /// parsed once per font+script and shared.
    pub(crate) fn gpos_program(
        &self,
        script_tag: [u8; 4],
        language: Option<[u8; 4]>,
    ) -> std::sync::Arc<crate::typography::gpos::GposProgram> {
        if let Ok(cache) = self.gpos_programs.lock()
            && let Some(p) = cache.get(&(script_tag, language))
        {
            return p.clone();
        }
        let program = crate::typography::gpos::build_gpos_program(self, script_tag, language);
        if let Ok(mut cache) = self.gpos_programs.lock()
            && cache.len() < 256
        {
            cache.insert((script_tag, language), program.clone());
        }
        program
    }

    /// GSUB execution program for `script_tag` (KTE.3B),
    /// parsed once per font+script and shared.
    pub(crate) fn gsub_program(
        &self,
        script_tag: [u8; 4],
        language: Option<[u8; 4]>,
    ) -> std::sync::Arc<crate::typography::gsub::GsubProgram> {
        if let Ok(cache) = self.gsub_programs.lock()
            && let Some(p) = cache.get(&(script_tag, language))
        {
            return p.clone();
        }
        let program = crate::typography::gsub::build_program(self, script_tag, language);
        if let Ok(mut cache) = self.gsub_programs.lock()
            && cache.len() < 256
        {
            cache.insert((script_tag, language), program.clone());
        }
        program
    }

    /// Shared per-font kerning-pair cache (TYP-03): pairs are
    /// resolved once per font instead of rescanning GPOS
    /// subtables on every spacing query.
    pub(crate) fn kern_cache(&self) -> std::sync::Arc<std::sync::Mutex<HashMap<(u16, u16), i32>>> {
        self.kern_cache.clone()
    }

    /// Returns the binary content of a table.
    pub fn table(&self, tag: [u8; 4]) -> Result<&'a [u8], FontParseError> {
        let record = self
            .tables
            .get(&tag)
            .ok_or(FontParseError::MissingTable(tag))?;

        self.reader.bytes(record.offset, record.length)
    }

    fn read_metadata(&mut self) -> Result<(), FontParseError> {
        let head = Reader::new(self.table(*b"head")?);
        let maxp = Reader::new(self.table(*b"maxp")?);
        let hhea = Reader::new(self.table(*b"hhea")?);

        let units_per_em = head.u16(18)?;

        if !(16..=16384).contains(&units_per_em) {
            return Err(FontParseError::InvalidTable);
        }

        let glyph_count = maxp.u16(4)?;
        let metric_count = hhea.u16(34)?;
        let loca_format = head.i16(50)?;

        if glyph_count == 0
            || metric_count == 0
            || metric_count > glyph_count
            || !matches!(loca_format, 0 | 1)
        {
            return Err(FontParseError::InvalidTable);
        }

        self.metrics = FontMetrics {
            units_per_em,
            ascender: hhea.i16(4)?,
            descender: hhea.i16(6)?,
            line_gap: hhea.i16(8)?,
            glyph_count,
        };

        self.loca_format = loca_format;
        self.horizontal_metric_count = metric_count;

        // Verify required tables.
        self.table(*b"cmap")?;
        self.table(*b"glyf")?;

        let loca_size = (usize::from(glyph_count) + 1) * if loca_format == 0 { 2 } else { 4 };

        let hmtx_size = usize::from(metric_count) * 4 + usize::from(glyph_count - metric_count) * 2;

        if self.table(*b"loca")?.len() < loca_size || self.table(*b"hmtx")?.len() < hmtx_size {
            return Err(FontParseError::InvalidTable);
        }

        Ok(())
    }

    pub fn metrics(&self) -> &FontMetrics {
        &self.metrics
    }

    /// Converts typographic units to pixels.
    pub fn scale(&self, font_size: f32) -> f32 {
        font_size / f32::from(self.metrics.units_per_em)
    }

    /// Returns the horizontal metrics of a glyph.
    pub fn horizontal_metrics(&self, glyph: GlyphId) -> Result<HorizontalMetrics, FontParseError> {
        let index = usize::from(glyph.0);
        let count = usize::from(self.horizontal_metric_count);

        if glyph.0 >= self.metrics.glyph_count {
            return Err(FontParseError::InvalidGlyph);
        }

        let hmtx = Reader::new(self.table(*b"hmtx")?);

        if index < count {
            Ok(HorizontalMetrics {
                advance_width: hmtx.u16(index * 4)?,
                left_side_bearing: hmtx.i16(index * 4 + 2)?,
            })
        } else {
            Ok(HorizontalMetrics {
                advance_width: hmtx.u16((count - 1) * 4)?,
                left_side_bearing: hmtx.i16(count * 4 + (index - count) * 2)?,
            })
        }
    }

    /// Locates the vector data of a glyph.
    pub fn glyph_data(&self, glyph: GlyphId) -> Result<&'a [u8], FontParseError> {
        let index = usize::from(glyph.0);

        if glyph.0 >= self.metrics.glyph_count {
            return Err(FontParseError::InvalidGlyph);
        }

        let loca = Reader::new(self.table(*b"loca")?);
        let glyf = Reader::new(self.table(*b"glyf")?);

        let (start, end) = if self.loca_format == 0 {
            (
                usize::from(loca.u16(index * 2)?) * 2,
                usize::from(loca.u16((index + 1) * 2)?) * 2,
            )
        } else {
            (
                loca.u32(index * 4)? as usize,
                loca.u32((index + 1) * 4)? as usize,
            )
        };

        let length = end.checked_sub(start).ok_or(FontParseError::InvalidGlyph)?;

        glyf.bytes(start, length)
    }

    /// Finds the identifier corresponding to a Unicode character.
    pub fn glyph_id(&self, character: char) -> Result<Option<GlyphId>, FontParseError> {
        let cmap = Reader::new(self.table(*b"cmap")?);
        let count = usize::from(cmap.u16(2)?);

        let mut format4 = None;
        let mut format12 = None;

        for index in 0..count {
            let position = 4 + index * 8;

            let platform = cmap.u16(position)?;
            let encoding = cmap.u16(position + 2)?;
            let offset = cmap.u32(position + 4)? as usize;

            let unicode = platform == 0 || (platform == 3 && matches!(encoding, 1 | 10));

            if !unicode {
                continue;
            }

            match cmap.u16(offset)? {
                4 => {
                    let length = usize::from(cmap.u16(offset + 2)?);

                    format4 = Some(Reader::new(cmap.bytes(offset, length)?));
                }
                12 => {
                    let length = cmap.u32(offset + 4)? as usize;

                    format12 = Some(Reader::new(cmap.bytes(offset, length)?));
                }
                _ => {}
            }
        }

        let code = character as u32;

        let glyph = if let Some(table) = format12 {
            Self::cmap_format12(&table, code)?
        } else if let Some(table) = format4 {
            Self::cmap_format4(&table, code)?
        } else {
            return Err(FontParseError::UnsupportedFormat);
        };

        match glyph {
            Some(0) | None => Ok(None),

            Some(id) if id < self.metrics.glyph_count => Ok(Some(GlyphId(id))),

            _ => Err(FontParseError::InvalidGlyph),
        }
    }

    fn cmap_format4(table: &Reader<'_>, code: u32) -> Result<Option<u16>, FontParseError> {
        if code > 0xFFFF {
            return Ok(None);
        }

        let code = code as u16;
        let segment_count_x2 = table.u16(6)?;

        if segment_count_x2 == 0 || segment_count_x2 % 2 != 0 {
            return Err(FontParseError::InvalidTable);
        }

        let count = usize::from(segment_count_x2 / 2);

        let end_codes = 14;
        let start_codes = end_codes + count * 2 + 2;
        let deltas = start_codes + count * 2;
        let ranges = deltas + count * 2;

        table.bytes(ranges, count * 2)?;

        for index in 0..count {
            let end = table.u16(end_codes + index * 2)?;
            let start = table.u16(start_codes + index * 2)?;

            if code < start || code > end {
                continue;
            }

            let delta = table.u16(deltas + index * 2)?;
            let range_position = ranges + index * 2;
            let range = usize::from(table.u16(range_position)?);

            let glyph = if range == 0 {
                code.wrapping_add(delta)
            } else {
                let position = range_position + range + usize::from(code - start) * 2;

                let id = table.u16(position)?;

                if id == 0 {
                    return Ok(None);
                }

                id.wrapping_add(delta)
            };

            return Ok(Some(glyph));
        }

        Ok(None)
    }

    fn cmap_format12(table: &Reader<'_>, code: u32) -> Result<Option<u16>, FontParseError> {
        let groups = table.u32(12)? as usize;

        let length = groups.checked_mul(12).ok_or(FontParseError::InvalidTable)?;

        table.bytes(16, length)?;

        for index in 0..groups {
            let position = 16 + index * 12;

            let start = table.u32(position)?;
            let end = table.u32(position + 4)?;
            let first_glyph = table.u32(position + 8)?;

            if code >= start && code <= end {
                let id = first_glyph
                    .checked_add(code - start)
                    .ok_or(FontParseError::InvalidGlyph)?;

                return u16::try_from(id)
                    .map(Some)
                    .map_err(|_| FontParseError::InvalidGlyph);
            }
        }

        Ok(None)
    }
}

/// Compact Unicode coverage ranges for `font`, extracted by
/// reading only the sfnt directory and the `cmap` table
/// (KPA-04B): path-backed fonts are never fully loaded for
/// candidate rejection. Subtable selection mirrors
/// `FontParser::glyph_id` exactly (last Unicode format-12,
/// else last Unicode format-4); ranges are a superset filter
/// (codes mapping to glyph 0 inside a range stay included —
/// the subsequent `glyph_id` probe stays authoritative), so
/// a covered=false answer is exact while covered=true may
/// still miss at glyph level. `None` on any malformed or
/// unsupported input (caller falls back to parse-and-probe).
pub(crate) fn cmap_coverage_ranges(
    font: &crate::typography::Font,
) -> Option<std::sync::Arc<Vec<(u32, u32)>>> {
    let header = font.read_range(0, 12)?;
    if u32::from_be_bytes([header[0], header[1], header[2], header[3]]) != 0x0001_0000 {
        return None;
    }
    let num_tables = usize::from(u16::from_be_bytes([header[4], header[5]]));
    let dir_len = num_tables.checked_mul(16)?;
    let directory = font.read_range(12, dir_len)?;
    let dir = Reader::new(&directory);
    let mut cmap_record = None;
    for i in 0..num_tables {
        let pos = i * 16;
        if dir.bytes(pos, 4).ok()? == b"cmap" {
            let offset = dir.u32(pos + 8).ok()? as usize;
            let length = dir.u32(pos + 12).ok()? as usize;
            cmap_record = Some((offset, length));
            break;
        }
    }
    let (cmap_offset, cmap_len) = cmap_record?;
    let cmap_bytes = font.read_range(cmap_offset, cmap_len)?;
    let cmap = Reader::new(&cmap_bytes);
    let count = usize::from(cmap.u16(2).ok()?);
    let mut format4: Option<Reader<'_>> = None;
    let mut format12: Option<Reader<'_>> = None;
    for index in 0..count {
        let position = 4 + index * 8;
        let platform = cmap.u16(position).ok()?;
        let encoding = cmap.u16(position + 2).ok()?;
        let offset = cmap.u32(position + 4).ok()? as usize;
        let unicode = platform == 0 || (platform == 3 && matches!(encoding, 1 | 10));
        if !unicode {
            continue;
        }
        match cmap.u16(offset).ok()? {
            4 => {
                let length = usize::from(cmap.u16(offset + 2).ok()?);
                format4 = Some(Reader::new(cmap.bytes(offset, length).ok()?));
            }
            12 => {
                let length = cmap.u32(offset + 4).ok()? as usize;
                format12 = Some(Reader::new(cmap.bytes(offset, length).ok()?));
            }
            _ => {}
        }
    }
    fn format12_ranges(table: &Reader<'_>) -> Option<Vec<(u32, u32)>> {
        let groups = table.u32(12).ok()? as usize;
        let length = groups.checked_mul(12)?;
        table.bytes(16, length).ok()?;
        let mut ranges = Vec::with_capacity(groups);
        for i in 0..groups {
            let pos = 16 + i * 12;
            let start = table.u32(pos).ok()?;
            let end = table.u32(pos + 4).ok()?;
            if start <= end {
                ranges.push((start, end));
            }
        }
        Some(ranges)
    }

    fn format4_ranges(table: &Reader<'_>) -> Option<Vec<(u32, u32)>> {
        let seg_count_x2 = table.u16(6).ok()?;
        if seg_count_x2 == 0 || seg_count_x2 % 2 != 0 {
            return None;
        }
        let count = usize::from(seg_count_x2 / 2);
        let end_codes = 14;
        let start_codes = end_codes + count * 2 + 2;
        table.bytes(start_codes, count * 2).ok()?;
        let mut ranges = Vec::with_capacity(count);
        for i in 0..count {
            let end = u32::from(table.u16(end_codes + i * 2).ok()?);
            let start = u32::from(table.u16(start_codes + i * 2).ok()?);
            if start <= end {
                ranges.push((start, end));
            }
        }
        Some(ranges)
    }

    let mut ranges: Vec<(u32, u32)> = match (format12, format4) {
        (Some(table), _) => format12_ranges(&table)?,
        (None, Some(table)) => format4_ranges(&table)?,
        (None, None) => return None,
    };
    ranges.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if start <= last.1.saturating_add(1) => {
                last.1 = last.1.max(end);
            }
            _ => merged.push((start, end)),
        }
    }
    Some(std::sync::Arc::new(merged))
}

/// Owned parsed-font cache entry (06B): table directory
/// and metrics parsed once per registered font; the font
/// bytes are shared with the registered `Font` via Arc.
pub struct ParsedFont {
    data: std::sync::Arc<[u8]>,
    tables: std::sync::Arc<std::collections::HashMap<[u8; 4], TableRecord>>,
    metrics: FontMetrics,
    loca_format: i16,
    horizontal_metric_count: u16,
    kern_cache: std::sync::Arc<std::sync::Mutex<HashMap<(u16, u16), i32>>>,
    gsub_programs: ProgramCache<crate::typography::gsub::GsubProgram>,
    gpos_programs: ProgramCache<crate::typography::gpos::GposProgram>,
}

impl ParsedFont {
    /// Retained GSUB program bytes (shared cache with parsers).
    pub(crate) fn gsub_retained_bytes(&self) -> usize {
        match self.gsub_programs.lock() {
            Ok(cache) => cache.values().map(|p| p.retained_bytes()).sum(),
            Err(poisoned) => poisoned
                .into_inner()
                .values()
                .map(|p| p.retained_bytes())
                .sum(),
        }
    }

    /// Retained GPOS program bytes.
    pub(crate) fn gpos_retained_bytes(&self) -> usize {
        match self.gpos_programs.lock() {
            Ok(cache) => cache.values().map(|p| p.retained_bytes()).sum(),
            Err(poisoned) => poisoned
                .into_inner()
                .values()
                .map(|p| p.retained_bytes())
                .sum(),
        }
    }
}

impl ParsedFont {
    /// Parses a font into its cacheable owned form.
    pub fn parse(font: &Font) -> Result<std::sync::Arc<Self>, FontParseError> {
        let parser = FontParser::parse(font)?;
        Ok(std::sync::Arc::new(Self {
            data: font.data_arc(),
            tables: parser.tables,
            metrics: parser.metrics,
            loca_format: parser.loca_format,
            horizontal_metric_count: parser.horizontal_metric_count,
            kern_cache: parser.kern_cache.clone(),
            gsub_programs: parser.gsub_programs.clone(),
            gpos_programs: parser.gpos_programs.clone(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::typography::FontFamily;

    const ROBOTO: &[u8] = include_bytes!("../../assets/fonts/Roboto/static/Roboto-Regular.ttf");

    /// TYP-15: every sampled truncation of a real font must
    /// fail cleanly (or parse lazily) — never panic.
    #[test]
    fn truncation_sweep_never_panics() {
        let mut lengths: Vec<usize> = (0..=64).collect();
        lengths.extend((0..ROBOTO.len()).step_by(997));
        lengths.push(ROBOTO.len() - 1);
        for len in lengths {
            let font = Font::new(FontFamily::Roboto, &ROBOTO[..len]);
            if let Ok(parser) = FontParser::parse(&font) {
                let _ = parser.glyph_id('A');
                let _ = parser.horizontal_metrics(GlyphId(1));
                let _ = parser.glyph_id('\u{10FFFF}');
            }
        }
    }

    #[test]
    fn coverage_ranges_agree_with_glyph_id_on_samples() {
        // KPA-04B: coverage ranges are a superset filter —
        // every char the parser maps must be inside a range,
        // and chars the parser cannot map must be outside.
        const ROBOTO: &[u8] = include_bytes!("../../assets/fonts/Roboto/static/Roboto-Regular.ttf");
        let font = crate::typography::Font::new(crate::typography::FontFamily::Roboto, ROBOTO);
        let ranges = cmap_coverage_ranges(&font).expect("roboto cmap readable");
        let parser = FontParser::parse(&font).unwrap();
        let contains = |code: u32| {
            let idx = ranges.partition_point(|&(start, _)| start <= code);
            idx > 0 && ranges[idx - 1].1 >= code
        };
        for ch in ['A', 'z', '0', ' ', '.', '\u{00E9}', '\u{0416}'] {
            assert!(contains(ch as u32), "{ch:?} must be covered");
            assert!(
                parser.glyph_id(ch).unwrap().is_some(),
                "{ch:?} must map in roboto"
            );
        }
        for ch in ['\u{2713}', '\u{2603}', '\u{10FFFF}'] {
            if parser.glyph_id(ch).unwrap().is_none() {
                assert!(!contains(ch as u32), "{ch:?} must not be covered");
            }
        }
    }

    #[test]
    fn duplicate_table_tag_is_rejected() {
        let mut data = vec![0u8; 44 + 54];
        data[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        data[4..6].copy_from_slice(&2u16.to_be_bytes());
        for index in 0..2 {
            let entry = 12 + index * 16;
            data[entry..entry + 4].copy_from_slice(b"head");
            data[entry + 8..entry + 12].copy_from_slice(&44u32.to_be_bytes());
            data[entry + 12..entry + 16].copy_from_slice(&54u32.to_be_bytes());
        }
        let font = Font::new(FontFamily::Roboto, data.as_slice());
        assert!(matches!(
            FontParser::parse(&font),
            Err(FontParseError::InvalidTable)
        ));
    }

    /// Builds a minimal font carrying one `cmap` directory
    /// record with the given declared offset/length (H-03
    /// fixtures): header (12 B) + one record (16 B) = 28 B.
    fn font_with_cmap_record(offset: u32, length: u32) -> Vec<u8> {
        let mut data = vec![0u8; 28];
        data[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        data[4..6].copy_from_slice(&1u16.to_be_bytes());
        data[12..16].copy_from_slice(b"cmap");
        data[20..24].copy_from_slice(&offset.to_be_bytes());
        data[24..28].copy_from_slice(&length.to_be_bytes());
        data
    }

    #[test]
    fn cmap_record_offset_beyond_eof_is_rejected() {
        let data = font_with_cmap_record(4096, 16);
        let font = Font::new(FontFamily::Roboto, data.as_slice());
        assert_eq!(cmap_coverage_ranges(&font), None);
        assert!(FontParser::parse(&font).is_err());
    }

    #[test]
    fn cmap_record_offset_length_overflow_is_rejected() {
        let data = font_with_cmap_record(u32::MAX - 4, 32);
        let font = Font::new(FontFamily::Roboto, data.as_slice());
        assert_eq!(cmap_coverage_ranges(&font), None);
        assert!(FontParser::parse(&font).is_err());
    }

    #[test]
    fn truncated_fonts_never_panic() {
        // II.9H adversarial sweep: every sampled truncation of a
        // real font must parse or fail with a typed error —
        // never panic, overflow, or allocate unboundedly.
        const ROBOTO: &[u8] = include_bytes!("../../assets/fonts/Roboto/static/Roboto-Regular.ttf");
        let mut lens: Vec<usize> = (0..64).collect();
        lens.extend((64..ROBOTO.len()).step_by(997));
        lens.push(ROBOTO.len());
        for len in lens {
            let font = Font::new(FontFamily::Roboto, &ROBOTO[..len]);
            let _ = cmap_coverage_ranges(&font);
            if let Ok(parser) = FontParser::parse(&font) {
                let _ = parser.metrics();
                let _ = parser.glyph_id('A');
            }
        }
    }

    #[test]
    fn corrupted_table_directory_never_panics() {
        // II.9H: extreme directory offsets/lengths in the first
        // records must fail closed, never read out of bounds.
        const ROBOTO: &[u8] = include_bytes!("../../assets/fonts/Roboto/static/Roboto-Regular.ttf");
        for record in 0..6usize {
            for (off_delta, len_value) in [(0u32, u32::MAX), (usize::MAX as u32, 16u32)] {
                let mut data = ROBOTO.to_vec();
                let entry = 12 + record * 16;
                if entry + 16 > data.len() {
                    continue;
                }
                let off_at = entry + 8;
                let orig: u32 = u32::from_be_bytes([
                    data[off_at],
                    data[off_at + 1],
                    data[off_at + 2],
                    data[off_at + 3],
                ]);
                let mutated = orig.wrapping_add(off_delta);
                data[off_at..off_at + 4].copy_from_slice(&mutated.to_be_bytes());
                data[entry + 12..entry + 16].copy_from_slice(&len_value.to_be_bytes());
                let font = Font::new(FontFamily::Roboto, data.as_slice());
                let _ = cmap_coverage_ranges(&font);
                if let Ok(parser) = FontParser::parse(&font) {
                    let _ = parser.metrics();
                    let _ = parser.glyph_id('A');
                }
            }
        }
    }

    #[test]
    fn cmap_record_huge_declared_length_is_rejected() {
        // Declared 2 GiB cmap at a valid offset in a 28-byte
        // file: must fail on bounds, never on allocation.
        let data = font_with_cmap_record(28, 1 << 31);
        let font = Font::new(FontFamily::Roboto, data.as_slice());
        assert_eq!(cmap_coverage_ranges(&font), None);
    }
}
