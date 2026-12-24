//! CFF and CFF2 outlines (`OTTO` fonts).
//!
//! `CffFont` records where the CharStrings, subroutines and
//! font dictionaries live inside the `CFF ` or `CFF2` table; it owns
//! no glyph data. `CffFont::contours` interprets one Type 2
//! charstring into cubic contours in font units.
//!
//! Font bytes are untrusted: every read is bounds-checked,
//! and stack size, subroutine depth, executed operations and
//! emitted points are all capped. Stem hints are skipped.
//! Advances come from `hmtx`, so charstring widths are
//! discarded. The arithmetic operators and the accented
//! character form of `endchar` are not supported: OpenType
//! fonts are not expected to use them.

use super::FontParseError;
use super::rasterizer::{MAX_POINTS, Point, RasterError};
use super::variation::VariationStore;

/// Argument stack limits of Type 2 and CFF2 charstrings.
const CFF_STACK: usize = 48;
const MAX_STACK: usize = 513;
/// Type 2 subroutine nesting limit.
const MAX_SUBR_DEPTH: usize = 10;
/// Operators and operands one glyph may execute. Nested
/// subroutines can otherwise expand exponentially.
const MAX_STEPS: usize = 200_000;
/// DICT operand limit (the larger one, from CFF2).
const MAX_DICT_OPERANDS: usize = 513;

pub(super) type CffResult<T> = Result<T, FontParseError>;

pub(super) fn bytes(data: &[u8], offset: usize, length: usize) -> CffResult<&[u8]> {
    let end = offset
        .checked_add(length)
        .ok_or(FontParseError::InvalidTable)?;
    data.get(offset..end).ok_or(FontParseError::UnexpectedEnd)
}

/// Big-endian unsigned integer of one to four bytes.
pub(super) fn uint(data: &[u8], offset: usize, size: usize) -> CffResult<usize> {
    Ok(bytes(data, offset, size)?
        .iter()
        .fold(0usize, |value, byte| (value << 8) | usize::from(*byte)))
}

/// Location of a CFF INDEX. Entry bounds are checked on
/// access, so opening a 65,000-glyph font stays cheap.
#[derive(Debug, Clone, Copy, Default)]
struct Index {
    count: usize,
    offset_size: usize,
    offsets: usize,
    /// Entry offsets are relative to the byte before the data.
    base: usize,
}

impl Index {
    /// Reads the INDEX at `offset` and the position after it.
    /// The entry count takes two bytes in CFF, four in CFF2.
    fn read(table: &[u8], offset: usize, count_size: usize) -> CffResult<(Self, usize)> {
        let count = uint(table, offset, count_size)?;
        let offset = offset + count_size;
        if count == 0 {
            return Ok((Self::default(), offset));
        }
        let offset_size = uint(table, offset, 1)?;
        if !(1..=4).contains(&offset_size) {
            return Err(FontParseError::InvalidTable);
        }
        let offsets = offset + 1;
        let length = count
            .checked_add(1)
            .and_then(|entries| entries.checked_mul(offset_size))
            .ok_or(FontParseError::InvalidTable)?;
        bytes(table, offsets, length)?;
        let index = Self {
            count,
            offset_size,
            offsets,
            base: offsets + length - 1,
        };
        let end = index.entry_offset(table, count)?;
        Ok((index, end))
    }

    fn entry_offset(&self, table: &[u8], entry: usize) -> CffResult<usize> {
        let relative = uint(
            table,
            self.offsets + entry * self.offset_size,
            self.offset_size,
        )?;
        if relative == 0 {
            return Err(FontParseError::InvalidTable);
        }
        self.base
            .checked_add(relative)
            .ok_or(FontParseError::InvalidTable)
    }

    fn get<'a>(&self, table: &'a [u8], entry: usize) -> CffResult<&'a [u8]> {
        if entry >= self.count {
            return Err(FontParseError::InvalidTable);
        }
        let start = self.entry_offset(table, entry)?;
        let end = self.entry_offset(table, entry + 1)?;
        let length = end.checked_sub(start).ok_or(FontParseError::InvalidTable)?;
        bytes(table, start, length)
    }

    /// Subroutine numbers are stored minus this bias.
    fn subr_bias(&self) -> i32 {
        match self.count {
            0..=1239 => 107,
            1240..=33899 => 1131,
            _ => 32768,
        }
    }
}

/// DICT entries the outline path needs.
#[derive(Debug, Default)]
struct Dict {
    char_strings: Option<usize>,
    /// Size and offset of the Private DICT.
    private: Option<(usize, usize)>,
    /// Local subroutines, relative to the Private DICT.
    subrs: Option<usize>,
    fd_array: Option<usize>,
    fd_select: Option<usize>,
    matrix: Option<[f64; 6]>,
    charstring_type: Option<usize>,
    /// Default variation data subtable of a Private DICT.
    vsindex: usize,
    variation_store: Option<usize>,
}

impl Dict {
    fn parse(data: &[u8]) -> CffResult<Self> {
        let mut dict = Self::default();
        let mut operands: Vec<f64> = Vec::new();
        let mut at = 0;
        while at < data.len() {
            let first = data[at];
            at += 1;
            let value = match first {
                0..=24 => {
                    let operator = if first == 12 {
                        at += 1;
                        0x0C00 | uint(data, at - 1, 1)?
                    } else {
                        usize::from(first)
                    };
                    dict.set(operator, &operands)?;
                    operands.clear();
                    continue;
                }
                28 => {
                    at += 2;
                    f64::from(uint(data, at - 2, 2)? as u16 as i16)
                }
                29 => {
                    at += 4;
                    f64::from(uint(data, at - 4, 4)? as u32 as i32)
                }
                30 => real(data, &mut at)?,
                32..=246 => f64::from(first) - 139.0,
                247..=254 => {
                    at += 1;
                    let low = uint(data, at - 1, 1)? as f64;
                    if first < 251 {
                        (f64::from(first) - 247.0) * 256.0 + low + 108.0
                    } else {
                        -(f64::from(first) - 251.0) * 256.0 - low - 108.0
                    }
                }
                _ => return Err(FontParseError::InvalidTable),
            };
            if operands.len() >= MAX_DICT_OPERANDS {
                return Err(FontParseError::InvalidTable);
            }
            operands.push(value);
        }
        Ok(dict)
    }

    fn set(&mut self, operator: usize, operands: &[f64]) -> CffResult<()> {
        let offset = |position: usize| -> CffResult<usize> {
            match operands.get(position) {
                Some(value) if *value >= 0.0 && *value <= f64::from(u32::MAX) => {
                    Ok(*value as usize)
                }
                _ => Err(FontParseError::InvalidTable),
            }
        };
        match operator {
            17 => self.char_strings = Some(offset(0)?),
            18 => self.private = Some((offset(0)?, offset(1)?)),
            19 => self.subrs = Some(offset(0)?),
            22 => self.vsindex = offset(0)?,
            24 => self.variation_store = Some(offset(0)?),
            0x0C06 => self.charstring_type = Some(offset(0)?),
            0x0C07 => {
                let matrix: [f64; 6] = operands
                    .try_into()
                    .map_err(|_| FontParseError::InvalidTable)?;
                if matrix.iter().any(|value| !value.is_finite()) {
                    return Err(FontParseError::InvalidTable);
                }
                self.matrix = Some(matrix);
            }
            0x0C24 => self.fd_array = Some(offset(0)?),
            0x0C25 => self.fd_select = Some(offset(0)?),
            _ => {}
        }
        Ok(())
    }
}

/// Packed-decimal DICT real number.
fn real(data: &[u8], at: &mut usize) -> CffResult<f64> {
    let mut text = String::new();
    loop {
        let byte = uint(data, *at, 1)?;
        *at += 1;
        for nibble in [byte >> 4, byte & 15] {
            match nibble {
                0..=9 => text.push(char::from(b'0' + nibble as u8)),
                10 => text.push('.'),
                11 => text.push('E'),
                12 => text.push_str("E-"),
                14 => text.push('-'),
                15 => return text.parse().map_err(|_| FontParseError::InvalidTable),
                _ => return Err(FontParseError::InvalidTable),
            }
        }
        if text.len() > 64 {
            return Err(FontParseError::InvalidTable);
        }
    }
}

/// Glyph to font-dictionary mapping of a CID-keyed font.
#[derive(Debug, Clone, Copy)]
enum FdSelect {
    /// The font has a single dictionary.
    Single,
    /// One byte per glyph from this offset.
    Bytes(usize),
    /// Sorted ranges plus a sentinel. A range is its first
    /// glyph (`wide` in four bytes, else two) followed by
    /// the dictionary number (two bytes or one).
    Ranges {
        offset: usize,
        count: usize,
        wide: bool,
    },
}

impl FdSelect {
    fn read(table: &[u8], offset: usize, glyphs: usize) -> CffResult<Self> {
        match uint(table, offset, 1)? {
            0 => {
                bytes(table, offset + 1, glyphs)?;
                Ok(Self::Bytes(offset + 1))
            }
            format @ (3 | 4) => {
                let wide = format == 4;
                let (glyph_size, range_size) = if wide { (4, 6) } else { (2, 3) };
                let count = uint(table, offset + 1, glyph_size)?;
                let offset = offset + 1 + glyph_size;
                let length = count
                    .checked_mul(range_size)
                    .and_then(|length| length.checked_add(glyph_size))
                    .ok_or(FontParseError::InvalidTable)?;
                bytes(table, offset, length)?;
                if count == 0 {
                    return Err(FontParseError::InvalidTable);
                }
                Ok(Self::Ranges {
                    offset,
                    count,
                    wide,
                })
            }
            _ => Err(FontParseError::UnsupportedFormat),
        }
    }

    fn dictionary(&self, table: &[u8], glyph: usize) -> CffResult<usize> {
        match *self {
            Self::Single => Ok(0),
            Self::Bytes(offset) => uint(table, offset + glyph, 1),
            Self::Ranges {
                offset,
                count,
                wide,
            } => {
                let (glyph_size, dict_size) = if wide { (4, 2) } else { (2, 1) };
                let size = glyph_size + dict_size;
                // Last range whose first glyph is <= `glyph`.
                let (mut low, mut high) = (0, count);
                while low < high {
                    let middle = (low + high) / 2;
                    if uint(table, offset + middle * size, glyph_size)? <= glyph {
                        low = middle + 1;
                    } else {
                        high = middle;
                    }
                }
                let range = low.checked_sub(1).ok_or(FontParseError::InvalidTable)?;
                uint(table, offset + range * size + glyph_size, dict_size)
            }
        }
    }
}

/// Per-dictionary outline data.
#[derive(Debug, Clone, Copy)]
struct FontDict {
    local_subrs: Index,
    /// Charstring space to font units; `None` is identity.
    matrix: Option<[f32; 6]>,
    /// Initial variation data subtable.
    vsindex: usize,
}

impl FontDict {
    fn read(
        table: &[u8],
        dict: &Dict,
        inherited: Option<[f64; 6]>,
        units_per_em: u16,
        count_size: usize,
    ) -> CffResult<Self> {
        let mut local_subrs = Index::default();
        let mut vsindex = 0;
        if let Some((size, offset)) = dict.private {
            let private = Dict::parse(bytes(table, offset, size)?)?;
            vsindex = private.vsindex;
            if let Some(subrs) = private.subrs {
                let at = offset
                    .checked_add(subrs)
                    .ok_or(FontParseError::InvalidTable)?;
                local_subrs = Index::read(table, at, count_size)?.0;
            }
        }
        let matrix = match (inherited, dict.matrix) {
            (Some(outer), Some(inner)) => Some(concat(inner, outer)),
            (outer, inner) => inner.or(outer),
        };
        Ok(Self {
            local_subrs,
            matrix: matrix.and_then(|m| to_font_units(m, units_per_em)),
            vsindex,
        })
    }
}

/// Applies `inner` first, then `outer`.
fn concat(inner: [f64; 6], outer: [f64; 6]) -> [f64; 6] {
    let [a, b, c, d, e, f] = inner;
    let [p, q, r, s, t, u] = outer;
    [
        a * p + b * r,
        a * q + b * s,
        c * p + d * r,
        c * q + d * s,
        e * p + f * r + t,
        e * q + f * s + u,
    ]
}

/// Rescales a FontMatrix (which maps to a 1-unit em) to font
/// units. The usual 1/unitsPerEm matrix becomes `None`.
fn to_font_units(matrix: [f64; 6], units_per_em: u16) -> Option<[f32; 6]> {
    let scaled = matrix.map(|value| (value * f64::from(units_per_em)) as f32);
    let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let same = scaled
        .iter()
        .zip(identity)
        .all(|(value, expected)| (value - expected).abs() < 1e-3);
    (!same).then_some(scaled)
}

/// Parsed layout of a `CFF ` or `CFF2` table.
#[derive(Debug)]
pub(crate) struct CffFont {
    char_strings: Index,
    global_subrs: Index,
    select: FdSelect,
    fonts: Vec<FontDict>,
    /// Present only in CFF2 tables.
    variations: Option<VariationStore>,
}

impl CffFont {
    /// Reads a `CFF ` table.
    pub(crate) fn parse(table: &[u8], glyphs: u16, units_per_em: u16) -> CffResult<Self> {
        if uint(table, 0, 1)? != 1 {
            return Err(FontParseError::UnsupportedFormat);
        }
        let (_, at) = Index::read(table, uint(table, 2, 1)?, 2)?;
        let (top_dicts, at) = Index::read(table, at, 2)?;
        let (_, at) = Index::read(table, at, 2)?;
        let top = Dict::parse(top_dicts.get(table, 0)?)?;
        if top.charstring_type.is_some_and(|kind| kind != 2) {
            return Err(FontParseError::UnsupportedFormat);
        }
        Self::build(table, &top, at, glyphs, units_per_em, None)
    }

    /// Reads a `CFF2` table at normalized axis `coordinates`.
    pub(super) fn parse_cff2(
        table: &[u8],
        glyphs: u16,
        units_per_em: u16,
        coordinates: &[f32],
    ) -> CffResult<Self> {
        if uint(table, 0, 1)? != 2 {
            return Err(FontParseError::UnsupportedFormat);
        }
        let start = uint(table, 2, 1)?;
        let length = uint(table, 3, 2)?;
        let top = Dict::parse(bytes(table, start, length)?)?;
        if top.fd_array.is_none() {
            return Err(FontParseError::InvalidTable);
        }
        let variations = match top.variation_store {
            // The store follows its own 16-bit length.
            Some(offset) => VariationStore::parse(table, offset + 2, coordinates)?,
            None => VariationStore::default(),
        };
        Self::build(
            table,
            &top,
            start + length,
            glyphs,
            units_per_em,
            Some(variations),
        )
    }

    fn build(
        table: &[u8],
        top: &Dict,
        global_subrs: usize,
        glyphs: u16,
        units_per_em: u16,
        variations: Option<VariationStore>,
    ) -> CffResult<Self> {
        let count_size = if variations.is_some() { 4 } else { 2 };
        let (global_subrs, _) = Index::read(table, global_subrs, count_size)?;
        let offset = top.char_strings.ok_or(FontParseError::InvalidTable)?;
        let (char_strings, _) = Index::read(table, offset, count_size)?;
        if char_strings.count < usize::from(glyphs) {
            return Err(FontParseError::InvalidTable);
        }

        let (select, fonts) = match top.fd_array {
            None => (
                FdSelect::Single,
                vec![FontDict::read(table, top, None, units_per_em, count_size)?],
            ),
            Some(offset) => {
                let (dicts, _) = Index::read(table, offset, count_size)?;
                // Real fonts have a few dozen at most.
                if dicts.count == 0 || dicts.count > 256 {
                    return Err(FontParseError::InvalidTable);
                }
                let fonts = (0..dicts.count)
                    .map(|entry| {
                        let dict = Dict::parse(dicts.get(table, entry)?)?;
                        FontDict::read(table, &dict, top.matrix, units_per_em, count_size)
                    })
                    .collect::<CffResult<Vec<_>>>()?;
                let select = match top.fd_select {
                    Some(offset) => FdSelect::read(table, offset, char_strings.count)?,
                    // CFF2 omits it when there is one dictionary.
                    None if variations.is_some() && fonts.len() == 1 => FdSelect::Single,
                    None => return Err(FontParseError::InvalidTable),
                };
                (select, fonts)
            }
        };
        Ok(Self {
            char_strings,
            global_subrs,
            select,
            fonts,
            variations,
        })
    }

    /// Contours of `glyph` in font units. Each one starts
    /// on the curve; off-curve points come in cubic pairs.
    pub(super) fn contours(
        &self,
        table: &[u8],
        glyph: u16,
    ) -> Result<Vec<Vec<Point>>, RasterError> {
        let glyph = usize::from(glyph);
        let code = self.char_strings.get(table, glyph)?;
        let font = self
            .fonts
            .get(self.select.dictionary(table, glyph)?)
            .ok_or(RasterError::InvalidOutline)?;
        let mut interpreter = Interpreter {
            table,
            global_subrs: self.global_subrs,
            local_subrs: font.local_subrs,
            stack: [0.0; MAX_STACK],
            len: 0,
            x: 0.0,
            y: 0.0,
            variations: self.variations.as_ref(),
            vsindex: font.vsindex,
            contours: Vec::new(),
            points: 0,
            steps: 0,
            stems: 0,
            // CFF2 charstrings carry no width.
            width_seen: self.variations.is_some(),
        };
        interpreter.run(code, 0)?;
        let mut contours = interpreter.contours;
        for point in contours.iter_mut().flatten() {
            if let Some([a, b, c, d, e, f]) = font.matrix {
                (point.x, point.y) = (a * point.x + c * point.y + e, b * point.x + d * point.y + f);
            }
            if !point.x.is_finite() || !point.y.is_finite() {
                return Err(RasterError::InvalidOutline);
            }
        }
        Ok(contours)
    }
}

/// Whether the charstring that just ran ended the glyph.
#[derive(PartialEq, Eq)]
enum Flow {
    Continue,
    End,
}

struct Interpreter<'a> {
    table: &'a [u8],
    global_subrs: Index,
    local_subrs: Index,
    stack: [f32; MAX_STACK],
    len: usize,
    variations: Option<&'a VariationStore>,
    vsindex: usize,
    x: f32,
    y: f32,
    contours: Vec<Vec<Point>>,
    points: usize,
    steps: usize,
    stems: usize,
    width_seen: bool,
}

impl Interpreter<'_> {
    fn push(&mut self, value: f32) -> Result<(), RasterError> {
        if self.variations.is_none() && self.len >= CFF_STACK {
            return Err(RasterError::InvalidOutline);
        }
        *self
            .stack
            .get_mut(self.len)
            .ok_or(RasterError::InvalidOutline)? = value;
        self.len += 1;
        Ok(())
    }

    fn pop(&mut self) -> Result<f32, RasterError> {
        self.len = self.len.checked_sub(1).ok_or(RasterError::InvalidOutline)?;
        Ok(self.stack[self.len])
    }

    /// CFF2 `blend`: replaces `n` defaults and their deltas
    /// with `n` interpolated values.
    fn blend(&mut self, variations: &VariationStore) -> Result<(), RasterError> {
        let scalars = variations
            .scalars(self.vsindex)
            .ok_or(RasterError::InvalidOutline)?;
        let count = self.pop()?;
        if !(0.0..=MAX_STACK as f32).contains(&count) {
            return Err(RasterError::InvalidOutline);
        }
        let count = count as usize;
        let start = self
            .len
            .checked_sub(count * (scalars.len() + 1))
            .ok_or(RasterError::InvalidOutline)?;
        for value in 0..count {
            let deltas = start + count + value * scalars.len();
            let change: f32 = self.stack[deltas..]
                .iter()
                .zip(scalars)
                .map(|(delta, scalar)| delta * scalar)
                .sum();
            self.stack[start + value] += change;
        }
        self.len = start + count;
        Ok(())
    }

    /// Takes the operands, dropping the optional glyph width
    /// that may precede the first stack-clearing operator.
    fn take(&mut self, has_width: bool) -> ([f32; MAX_STACK], usize) {
        let mut args = self.stack;
        let mut len = self.len;
        if !self.width_seen && has_width && len > 0 {
            args.copy_within(1..len, 0);
            len -= 1;
        }
        self.width_seen = true;
        self.len = 0;
        (args, len)
    }

    fn take_stems(&mut self) {
        let (_, len) = self.take(self.len % 2 == 1);
        self.stems += len / 2;
    }

    fn emit(&mut self, on_curve: bool) -> Result<(), RasterError> {
        self.points += 1;
        if self.points > MAX_POINTS {
            return Err(RasterError::LimitExceeded);
        }
        let point = Point {
            x: self.x,
            y: self.y,
            on_curve,
        };
        self.contours
            .last_mut()
            .ok_or(RasterError::InvalidOutline)?
            .push(point);
        Ok(())
    }

    fn move_by(&mut self, dx: f32, dy: f32) -> Result<(), RasterError> {
        self.x += dx;
        self.y += dy;
        self.contours.push(Vec::new());
        self.emit(true)
    }

    fn line(&mut self, dx: f32, dy: f32) -> Result<(), RasterError> {
        self.x += dx;
        self.y += dy;
        self.emit(true)
    }

    fn curve(&mut self, deltas: [f32; 6]) -> Result<(), RasterError> {
        for (index, delta) in deltas.as_chunks::<2>().0.iter().enumerate() {
            self.x += delta[0];
            self.y += delta[1];
            self.emit(index == 2)?;
        }
        Ok(())
    }

    /// `rrcurveto`-style runs of six deltas.
    fn curves(&mut self, args: &[f32]) -> Result<(), RasterError> {
        for d in args.as_chunks::<6>().0 {
            self.curve(*d)?;
        }
        Ok(())
    }

    fn lines(&mut self, args: &[f32]) -> Result<(), RasterError> {
        for d in args.as_chunks::<2>().0 {
            self.line(d[0], d[1])?;
        }
        Ok(())
    }

    fn call(&mut self, subrs: Index, depth: usize) -> Result<Flow, RasterError> {
        let number = self.pop()? as i32 + subrs.subr_bias();
        let number = usize::try_from(number).map_err(|_| RasterError::InvalidOutline)?;
        let table = self.table;
        self.run(subrs.get(table, number)?, depth + 1)
    }

    fn run(&mut self, code: &[u8], depth: usize) -> Result<Flow, RasterError> {
        if depth > MAX_SUBR_DEPTH {
            return Err(RasterError::LimitExceeded);
        }
        let mut at = 0;
        while let Some(&op) = code.get(at) {
            at += 1;
            self.steps += 1;
            if self.steps > MAX_STEPS {
                return Err(RasterError::LimitExceeded);
            }
            match op {
                // hstem, vstem, hstemhm, vstemhm
                1 | 3 | 18 | 23 => self.take_stems(),
                // hintmask, cntrmask: may carry implicit vstems.
                19 | 20 => {
                    self.take_stems();
                    let length = self.stems.div_ceil(8);
                    bytes(code, at, length)?;
                    at += length;
                }
                // rmoveto
                21 => {
                    let (args, len) = self.take(self.len > 2);
                    let [dx, dy] = exact(&args[..len])?;
                    self.move_by(dx, dy)?;
                }
                // hmoveto, vmoveto
                22 | 4 => {
                    let (args, len) = self.take(self.len > 1);
                    let [delta] = exact(&args[..len])?;
                    if op == 22 {
                        self.move_by(delta, 0.0)?;
                    } else {
                        self.move_by(0.0, delta)?;
                    }
                }
                // rlineto
                5 => {
                    let (args, len) = self.take(false);
                    self.lines(&args[..len])?;
                }
                // hlineto, vlineto
                6 | 7 => {
                    let (args, len) = self.take(false);
                    let mut horizontal = op == 6;
                    for &delta in &args[..len] {
                        if horizontal {
                            self.line(delta, 0.0)?;
                        } else {
                            self.line(0.0, delta)?;
                        }
                        horizontal = !horizontal;
                    }
                }
                // rrcurveto
                8 => {
                    let (args, len) = self.take(false);
                    self.curves(&args[..len])?;
                }
                // callsubr, callgsubr
                10 | 29 => {
                    let subrs = if op == 10 {
                        self.local_subrs
                    } else {
                        self.global_subrs
                    };
                    if self.call(subrs, depth)? == Flow::End {
                        return Ok(Flow::End);
                    }
                }
                // return (implicit at the end of CFF2 code)
                11 if self.variations.is_none() => return Ok(Flow::Continue),
                // vsindex, blend (CFF2 only)
                15 | 16 => {
                    let variations = self.variations.ok_or(RasterError::InvalidOutline)?;
                    if op == 16 {
                        self.blend(variations)?;
                    } else {
                        // Negative values saturate to zero.
                        self.vsindex = self.pop()? as usize;
                        self.len = 0;
                    }
                }
                12 => {
                    let escape = uint(code, at, 1)?;
                    at += 1;
                    self.flex(escape)?;
                }
                // endchar. Four operands would request the
                // unsupported accented-character form.
                14 if self.variations.is_none() => {
                    let (_, len) = self.take(self.len == 1 || self.len == 5);
                    if len != 0 {
                        return Err(RasterError::UnsupportedComposite);
                    }
                    return Ok(Flow::End);
                }
                // rcurveline
                24 => {
                    let (args, len) = self.take(false);
                    let split = len.checked_sub(2).ok_or(RasterError::InvalidOutline)?;
                    self.curves(&args[..split])?;
                    self.lines(&args[split..len])?;
                }
                // rlinecurve
                25 => {
                    let (args, len) = self.take(false);
                    let split = len.checked_sub(6).ok_or(RasterError::InvalidOutline)?;
                    self.lines(&args[..split])?;
                    self.curves(&args[split..len])?;
                }
                // vvcurveto, hhcurveto
                26 | 27 => {
                    let (args, len) = self.take(false);
                    let odd = len % 2;
                    let mut cross = if odd == 1 { args[0] } else { 0.0 };
                    for d in args[odd..len].as_chunks::<4>().0 {
                        self.curve(if op == 26 {
                            [cross, d[0], d[1], d[2], 0.0, d[3]]
                        } else {
                            [d[0], cross, d[1], d[2], d[3], 0.0]
                        })?;
                        cross = 0.0;
                    }
                }
                // vhcurveto, hvcurveto
                30 | 31 => {
                    let (args, len) = self.take(false);
                    let args = &args[..len];
                    let curves = len / 4;
                    let mut horizontal = op == 31;
                    for (index, d) in args.as_chunks::<4>().0.iter().enumerate() {
                        // A fifth operand bends the last end point.
                        let extra = if index + 1 == curves && len % 4 == 1 {
                            args[len - 1]
                        } else {
                            0.0
                        };
                        self.curve(if horizontal {
                            [d[0], 0.0, d[1], d[2], extra, d[3]]
                        } else {
                            [0.0, d[0], d[1], d[2], d[3], extra]
                        })?;
                        horizontal = !horizontal;
                    }
                }
                28 => {
                    self.push(f32::from(uint(code, at, 2)? as u16 as i16))?;
                    at += 2;
                }
                32..=246 => self.push(f32::from(op) - 139.0)?,
                247..=250 => {
                    let low = uint(code, at, 1)? as f32;
                    at += 1;
                    self.push((f32::from(op) - 247.0) * 256.0 + low + 108.0)?;
                }
                251..=254 => {
                    let low = uint(code, at, 1)? as f32;
                    at += 1;
                    self.push(-(f32::from(op) - 251.0) * 256.0 - low - 108.0)?;
                }
                // 16.16 fixed point
                255 => {
                    let raw = uint(code, at, 4)? as u32 as i32;
                    at += 4;
                    self.push(raw as f32 / 65536.0)?;
                }
                _ => return Err(RasterError::InvalidOutline),
            }
        }
        Ok(Flow::Continue)
    }

    fn flex(&mut self, escape: usize) -> Result<(), RasterError> {
        let (args, len) = self.take(false);
        let args = &args[..len];
        match escape {
            // hflex
            34 => {
                let [x1, x2, y2, x3, x4, x5, x6] = exact(args)?;
                self.curve([x1, 0.0, x2, y2, x3, 0.0])?;
                self.curve([x4, 0.0, x5, -y2, x6, 0.0])
            }
            // flex; the last operand is the flex depth.
            35 => {
                let deltas: [f32; 13] = exact(args)?;
                self.curves(&deltas[..12])
            }
            // hflex1
            36 => {
                let [x1, y1, x2, y2, x3, x4, x5, y5, x6] = exact(args)?;
                self.curve([x1, y1, x2, y2, x3, 0.0])?;
                self.curve([x4, 0.0, x5, y5, x6, -(y1 + y2 + y5)])
            }
            // flex1: the last delta follows the dominant axis
            // and the other axis returns to the start.
            37 => {
                let d: [f32; 11] = exact(args)?;
                let dx: f32 = d[..10].iter().step_by(2).sum();
                let dy: f32 = d[1..10].iter().step_by(2).sum();
                let (x6, y6) = if dx.abs() > dy.abs() {
                    (d[10], -dy)
                } else {
                    (-dx, d[10])
                };
                self.curves(&d[..6])?;
                self.curve([d[6], d[7], d[8], d[9], x6, y6])
            }
            _ => Err(RasterError::InvalidOutline),
        }
    }
}

/// Requires exactly `N` operands.
fn exact<const N: usize>(args: &[f32]) -> Result<[f32; N], RasterError> {
    args.try_into().map_err(|_| RasterError::InvalidOutline)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `(x, y, on_curve)` points.
    type Contour = Vec<(f32, f32, bool)>;

    /// One-byte charstring or DICT integer.
    fn n(value: i32) -> u8 {
        u8::try_from(value + 139).expect("one-byte operand")
    }

    fn index(entries: &[&[u8]]) -> Vec<u8> {
        let mut out = (entries.len() as u16).to_be_bytes().to_vec();
        if entries.is_empty() {
            return out;
        }
        out.push(2);
        let mut offset = 1u16;
        out.extend(offset.to_be_bytes());
        for entry in entries {
            offset += entry.len() as u16;
            out.extend(offset.to_be_bytes());
        }
        entries.iter().for_each(|entry| out.extend(*entry));
        out
    }

    /// Name-keyed font whose glyphs are `glyphs`, with an
    /// optional FontMatrix DICT entry.
    fn font(glyphs: &[&[u8]], global: &[&[u8]], matrix: &[u8]) -> Vec<u8> {
        let build = |offset: u16| {
            let mut top = matrix.to_vec();
            top.push(28);
            top.extend(offset.to_be_bytes());
            top.push(17);
            let mut table = vec![1, 0, 4, 2];
            table.extend(index(&[b"T"]));
            table.extend(index(&[&top]));
            table.extend(index(&[]));
            table.extend(index(global));
            table
        };
        let mut table = build(build(0).len() as u16);
        table.extend(index(glyphs));
        table
    }

    fn outline(code: &[u8]) -> Result<Vec<Contour>, RasterError> {
        outline_with(code, &[], &[])
    }

    fn outline_with(
        code: &[u8],
        global: &[&[u8]],
        matrix: &[u8],
    ) -> Result<Vec<Contour>, RasterError> {
        let table = font(&[code], global, matrix);
        let font = CffFont::parse(&table, 1, 1000).expect("valid table");
        Ok(font
            .contours(&table, 0)?
            .into_iter()
            .map(|c| c.into_iter().map(|p| (p.x, p.y, p.on_curve)).collect())
            .collect())
    }

    /// End points of the curves and lines of one contour.
    fn ends(code: &[u8]) -> Vec<(f32, f32)> {
        let contours = outline(code).expect("valid charstring");
        assert_eq!(contours.len(), 1);
        contours[0]
            .iter()
            .filter(|p| p.2)
            .map(|p| (p.0, p.1))
            .collect()
    }

    #[test]
    fn width_operand_is_discarded_only_once() {
        // width 50, then rmoveto 10 20, hlineto 5 6 7
        let code = [n(50), n(10), n(20), 21, n(5), n(6), n(7), 6, 14];
        assert_eq!(
            ends(&code),
            [(10.0, 20.0), (15.0, 20.0), (15.0, 26.0), (22.0, 26.0)]
        );
        assert!(outline(&[n(50), n(1), 22, n(9), n(1), 22, 14]).is_err());
    }

    #[test]
    fn hint_masks_skip_one_bit_per_stem() {
        // Nine stems (one hstemhm, eight implicit vstems)
        // need a two-byte mask; its bytes are not operators.
        let mut code = vec![n(0), n(1), 18];
        code.extend([n(1); 16]);
        code.extend([19, 14, 14]);
        code.extend([n(3), n(4), 21, n(5), 7, 14]);
        assert_eq!(ends(&code), [(3.0, 4.0), (3.0, 9.0)]);
    }

    #[test]
    fn curve_operators_reach_their_end_points() {
        let start = [n(0), 22];
        let run = |tail: &[u8]| ends(&[&start[..], tail, &[14]].concat());
        // rrcurveto
        assert_eq!(
            run(&[n(1), n(2), n(3), n(4), n(5), n(6), 8])[1],
            (9.0, 12.0)
        );
        // hvcurveto with the extra end coordinate
        assert_eq!(run(&[n(1), n(2), n(3), n(4), n(5), 31])[1], (8.0, 7.0));
        // vhcurveto with the extra end coordinate
        assert_eq!(run(&[n(1), n(2), n(3), n(4), n(5), 30])[1], (6.0, 9.0));
        // hhcurveto and vvcurveto with a cross delta
        assert_eq!(run(&[n(9), n(1), n(2), n(3), n(4), 27])[1], (7.0, 12.0));
        assert_eq!(run(&[n(9), n(1), n(2), n(3), n(4), 26])[1], (11.0, 8.0));
        // rcurveline and rlinecurve
        let curve_line = [n(1), n(1), n(1), n(1), n(1), n(1), n(5), n(6), 24];
        assert_eq!(run(&curve_line)[1..], [(3.0, 3.0), (8.0, 9.0)]);
        let line_curve = [n(5), n(6), n(1), n(1), n(1), n(1), n(1), n(1), 25];
        assert_eq!(run(&line_curve)[1..], [(5.0, 6.0), (8.0, 9.0)]);
    }

    #[test]
    fn flex_operators_emit_two_curves() {
        let start = [n(0), 22];
        let run = |tail: &[u8]| ends(&[&start[..], tail, &[14]].concat());
        let hflex = [n(1), n(2), n(3), n(4), n(5), n(6), n(7), 12, 34];
        assert_eq!(run(&hflex)[1..], [(7.0, 3.0), (25.0, 0.0)]);
        let flex = [[n(1); 13].as_slice(), &[12, 35]].concat();
        assert_eq!(run(&flex)[1..], [(3.0, 3.0), (6.0, 6.0)]);
        let hflex1 = [[n(1); 9].as_slice(), &[12, 36]].concat();
        assert_eq!(run(&hflex1)[1..], [(3.0, 2.0), (6.0, 0.0)]);
        // Mostly horizontal, so y returns to the start.
        let flex1 = [[n(9), n(1)].repeat(5).as_slice(), &[n(4), 12, 37]].concat();
        assert_eq!(run(&flex1)[1..], [(27.0, 3.0), (49.0, 0.0)]);
    }

    #[test]
    fn subroutines_share_the_stack_and_may_end_the_glyph() {
        // Biased number 0 is written as -107.
        let subr: &[u8] = &[n(20), 21, n(7), 6, 14];
        let contours = outline_with(&[n(10), n(-107), 29], &[subr], &[]).unwrap();
        assert_eq!(contours, [[(10.0, 20.0, true), (17.0, 20.0, true)]]);
    }

    #[test]
    fn runaway_charstrings_are_bounded() {
        let endless: &[u8] = &[n(-107), 29];
        assert!(matches!(
            outline_with(endless, &[endless], &[]),
            Err(RasterError::LimitExceeded)
        ));
        // Ten levels of hundred-way fan-out.
        let fan: Vec<Vec<u8>> = (0..10)
            .map(|level| [n(level + 1 - 107), 29].repeat(100))
            .collect();
        let fan: Vec<&[u8]> = fan.iter().map(Vec::as_slice).collect();
        assert!(outline_with(&[n(-107), 29], &fan, &[]).is_err());
        assert!(outline(&[n(1); 49]).is_err(), "stack overflow");
        assert!(outline(&[n(1), 5, 14]).is_ok(), "odd operand is ignored");
        assert!(outline(&[n(1), n(1), 5, 14]).is_err(), "line before moveto");
        assert!(outline(&[255, 0, 0]).is_err(), "truncated operand");
        assert!(outline(&[29]).is_err(), "missing subroutine number");
    }

    #[test]
    fn font_matrix_rescales_to_font_units() {
        // [0.002 0 0 0.002 0 0] with 1000 units per em.
        let real = [30, 0xA0, 0x02, 0xFF];
        let mut matrix = real.to_vec();
        matrix.extend([n(0), n(0)]);
        matrix.extend(real);
        matrix.extend([n(0), n(0), 12, 7]);
        let contours = outline_with(&[n(10), n(20), 21, 14], &[], &matrix).unwrap();
        let (x, y, _) = contours[0][0];
        assert!((x - 20.0).abs() < 1e-3 && (y - 40.0).abs() < 1e-3);
    }

    #[test]
    fn fd_select_formats_agree() {
        let bytes = [0u8, 0, 0, 1, 1, 2];
        let ranges = [3u8, 0, 3, 0, 0, 0, 0, 2, 1, 0, 4, 2, 0, 5];
        let mut wide = vec![4u8, 0, 0, 0, 3];
        for (first, dict) in [(0u32, 0u16), (2, 1), (4, 2)] {
            wide.extend(first.to_be_bytes());
            wide.extend(dict.to_be_bytes());
        }
        wide.extend(5u32.to_be_bytes());
        let direct = FdSelect::read(&bytes, 0, 5).unwrap();
        let ranged = FdSelect::read(&ranges, 0, 5).unwrap();
        let wide_ranged = FdSelect::read(&wide, 0, 5).unwrap();
        for (glyph, expected) in [0, 0, 1, 1, 2].into_iter().enumerate() {
            assert_eq!(direct.dictionary(&bytes, glyph).unwrap(), expected);
            assert_eq!(ranged.dictionary(&ranges, glyph).unwrap(), expected);
            assert_eq!(wide_ranged.dictionary(&wide, glyph).unwrap(), expected);
        }
    }
}
