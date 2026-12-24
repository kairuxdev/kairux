//! International Unicode property lookup (KTE.1 foundation).
//!
//! Data-only layer over the generated Unicode 15.0.0 tables in
//! `unicode_props_tables`.
//! This module answers *property* questions — bidirectional
//! class, script, joining, line-break class, East Asian Width,
//! bracket mirroring — for any Unicode scalar value. It does
//! **not** implement the algorithms that consume these
//! properties (UAX #9 bidi algorithm, script itemization,
//! Arabic/Indic shaping, UAX #14 line breaking); those are
//! later KTE increments. Property availability must never be
//! described as shaping or rendering support for a script.
//!
//! Default semantics follow each source file's `@missing`
//! directives (folded into the full-partition tables by the
//! generator): unassigned code points get property-specific
//! defaults (e.g. block-dependent Bidi_Class), not one
//! universal value. `Script_Extensions` falls back to the
//! `Script` value when a code point has no explicit entry.
//! Sparse tables (Joining_Type/Group, mirrored sets) omit
//! their default value entirely.
//!
//! All lookups are immutable binary searches over static
//! tables: no heap allocation, no startup initialization.

use super::unicode_props_tables::{
    BIDI_CLASS_NAMES, BIDI_CLASS_RANGES, BIDI_MIRRORED_RANGES, BIDI_MIRRORING_GLYPH,
    BIDI_PAIRED_BRACKET, EAST_ASIAN_WIDTH_NAMES, EAST_ASIAN_WIDTH_RANGES, JOINING_GROUP_NAMES,
    JOINING_GROUP_RANGES, JOINING_TYPE_NAMES, JOINING_TYPE_RANGES, LINE_BREAK_NAMES,
    LINE_BREAK_RANGES, SCRIPT_CODES, SCRIPT_EXT_POOL, SCRIPT_EXTENSIONS_RANGES, SCRIPT_NAMES,
    SCRIPT_RANGES,
};

/// Unicode version of the generated property tables.
pub(crate) const UNICODE_VERSION: &str = super::unicode_props_tables::UNICODE_VERSION;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
// Variant names mirror the UCD short Bidi_Class codes (L, AL,
// NSM, ...) on purpose; name() returns the long property name.
#[allow(clippy::upper_case_acronyms)]
pub(crate) enum BidiClass {
    L = 0,
    R,
    AL,
    EN,
    ES,
    ET,
    AN,
    CS,
    B,
    S,
    WS,
    ON,
    BN,
    NSM,
    LRE,
    LRO,
    RLE,
    RLO,
    PDF,
    LRI,
    RLI,
    FSI,
    PDI,
}

impl BidiClass {
    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Self::L,
            1 => Self::R,
            2 => Self::AL,
            3 => Self::EN,
            4 => Self::ES,
            5 => Self::ET,
            6 => Self::AN,
            7 => Self::CS,
            8 => Self::B,
            9 => Self::S,
            10 => Self::WS,
            11 => Self::ON,
            12 => Self::BN,
            13 => Self::NSM,
            14 => Self::LRE,
            15 => Self::LRO,
            16 => Self::RLE,
            17 => Self::RLO,
            18 => Self::PDF,
            19 => Self::LRI,
            20 => Self::RLI,
            21 => Self::FSI,
            22 => Self::PDI,
            _ => return None,
        })
    }

    /// Long UCD property name (e.g. `"Arabic_Letter"`).
    pub(crate) fn name(self) -> &'static str {
        BIDI_CLASS_NAMES[self as usize]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum JoiningType {
    U = 0,
    C,
    D,
    L,
    R,
    T,
}

impl JoiningType {
    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Self::U,
            1 => Self::C,
            2 => Self::D,
            3 => Self::L,
            4 => Self::R,
            5 => Self::T,
            _ => return None,
        })
    }

    pub(crate) fn name(self) -> &'static str {
        JOINING_TYPE_NAMES[self as usize]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
// Variant names mirror the UCD short Line_Break codes (AL, ZWJ,
// ...) on purpose; name() returns the same short code.
#[allow(clippy::upper_case_acronyms)]
pub(crate) enum LineBreakClass {
    AI = 0,
    AL,
    B2,
    BA,
    BB,
    BK,
    CB,
    CJ,
    CL,
    CM,
    CP,
    CR,
    EB,
    EM,
    EX,
    GL,
    H2,
    H3,
    HL,
    HY,
    ID,
    IN,
    IS,
    JL,
    JT,
    JV,
    LF,
    NL,
    NS,
    NU,
    OP,
    PO,
    PR,
    QU,
    RI,
    SA,
    SG,
    SP,
    SY,
    WJ,
    ZW,
    ZWJ,
    XX,
}

impl LineBreakClass {
    fn from_code(code: u8) -> Option<Self> {
        // Discriminants follow LINE_BREAK_NAMES order (generator).
        const TABLE: &[LineBreakClass] = &[
            LineBreakClass::AI,
            LineBreakClass::AL,
            LineBreakClass::B2,
            LineBreakClass::BA,
            LineBreakClass::BB,
            LineBreakClass::BK,
            LineBreakClass::CB,
            LineBreakClass::CJ,
            LineBreakClass::CL,
            LineBreakClass::CM,
            LineBreakClass::CP,
            LineBreakClass::CR,
            LineBreakClass::EB,
            LineBreakClass::EM,
            LineBreakClass::EX,
            LineBreakClass::GL,
            LineBreakClass::H2,
            LineBreakClass::H3,
            LineBreakClass::HL,
            LineBreakClass::HY,
            LineBreakClass::ID,
            LineBreakClass::IN,
            LineBreakClass::IS,
            LineBreakClass::JL,
            LineBreakClass::JT,
            LineBreakClass::JV,
            LineBreakClass::LF,
            LineBreakClass::NL,
            LineBreakClass::NS,
            LineBreakClass::NU,
            LineBreakClass::OP,
            LineBreakClass::PO,
            LineBreakClass::PR,
            LineBreakClass::QU,
            LineBreakClass::RI,
            LineBreakClass::SA,
            LineBreakClass::SG,
            LineBreakClass::SP,
            LineBreakClass::SY,
            LineBreakClass::WJ,
            LineBreakClass::ZW,
            LineBreakClass::ZWJ,
            LineBreakClass::XX,
        ];
        TABLE.get(code as usize).copied()
    }

    /// Short UCD class code (e.g. `"AL"`).
    pub(crate) fn name(self) -> &'static str {
        LINE_BREAK_NAMES[self as usize]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum EastAsianWidth {
    N = 0,
    Na,
    W,
    F,
    H,
    A,
}

impl EastAsianWidth {
    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Self::N,
            1 => Self::Na,
            2 => Self::W,
            3 => Self::F,
            4 => Self::H,
            5 => Self::A,
            _ => return None,
        })
    }

    /// Short UCD code (`"N"`, `"Na"`, `"W"`, `"F"`, `"H"`, `"A"`).
    pub(crate) fn name(self) -> &'static str {
        EAST_ASIAN_WIDTH_NAMES[self as usize]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum BracketType {
    Open = 0,
    Close,
    Neutral,
}

impl BracketType {
    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Self::Open,
            1 => Self::Close,
            2 => Self::Neutral,
            _ => return None,
        })
    }
}

/// Script property value identifier (index into the generated
/// long-name table, assigned in alphabetical order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ScriptId(pub(crate) u16);

impl ScriptId {
    pub(crate) fn name(self) -> &'static str {
        SCRIPT_NAMES
            .get(self.0 as usize)
            .copied()
            .unwrap_or("<unknown>")
    }
}

/// Joining_Group identifier (index into the generated name table).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct JoiningGroupId(pub(crate) u16);

impl JoiningGroupId {
    pub(crate) fn name(self) -> &'static str {
        JOINING_GROUP_NAMES
            .get(self.0 as usize)
            .copied()
            .unwrap_or("<unknown>")
    }
}

/// Result of a `Script_Extensions` lookup: either the explicit
/// packed list from the table or the single `Script` fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScriptExtensionsList {
    Table(&'static [u16]),
    Single(ScriptId),
}

impl ScriptExtensionsList {
    pub(crate) fn len(self) -> usize {
        match self {
            Self::Table(list) => list.len(),
            Self::Single(_) => 1,
        }
    }

    pub(crate) fn get(self, index: usize) -> Option<ScriptId> {
        match self {
            Self::Table(list) => list.get(index).map(|&id| ScriptId(id)),
            Self::Single(id) => {
                if index == 0 {
                    Some(id)
                } else {
                    None
                }
            }
        }
    }
}

fn lookup_u8(table: &[(u32, u32, u8)], cp: u32) -> Option<u8> {
    let idx = table.partition_point(|&(start, _, _)| start <= cp);
    if idx == 0 {
        return None;
    }
    let (_, end, value) = table[idx - 1];
    if cp <= end { Some(value) } else { None }
}

fn lookup_u16(table: &[(u32, u32, u16)], cp: u32) -> Option<u16> {
    let idx = table.partition_point(|&(start, _, _)| start <= cp);
    if idx == 0 {
        return None;
    }
    let (_, end, value) = table[idx - 1];
    if cp <= end { Some(value) } else { None }
}

fn bidi_class_cp(cp: u32) -> BidiClass {
    lookup_u8(BIDI_CLASS_RANGES, cp)
        .and_then(BidiClass::from_code)
        .unwrap_or(BidiClass::L)
}

fn script_cp(cp: u32) -> ScriptId {
    lookup_u16(SCRIPT_RANGES, cp).map_or_else(|| ScriptId(unknown_script()), ScriptId)
}

fn unknown_script() -> u16 {
    SCRIPT_NAMES
        .iter()
        .position(|&name| name == "Unknown")
        .unwrap_or(0) as u16
}

fn script_extensions_cp(cp: u32) -> ScriptExtensionsList {
    let idx = SCRIPT_EXTENSIONS_RANGES.partition_point(|&(start, _, _)| start <= cp);
    if idx > 0 {
        let (_, end, offset) = SCRIPT_EXTENSIONS_RANGES[idx - 1];
        if cp <= end {
            let pool = &SCRIPT_EXT_POOL[offset as usize..];
            let len = pool
                .iter()
                .position(|&id| id == 0xFFFF)
                .unwrap_or(pool.len());
            // SAFETY of the bound: the generator terminates every
            // list with 0xFFFF and the table test pins this shape.
            return ScriptExtensionsList::Table(&pool[..len]);
        }
    }
    ScriptExtensionsList::Single(script_cp(cp))
}

fn joining_type_cp(cp: u32) -> JoiningType {
    lookup_u8(JOINING_TYPE_RANGES, cp)
        .and_then(JoiningType::from_code)
        .unwrap_or(JoiningType::U)
}

fn joining_group_cp(cp: u32) -> u16 {
    lookup_u16(JOINING_GROUP_RANGES, cp).unwrap_or_else(|| {
        JOINING_GROUP_NAMES
            .iter()
            .position(|&name| name == "No_Joining_Group")
            .unwrap_or(0) as u16
    })
}

fn in_ranges(table: &[(u32, u32)], cp: u32) -> bool {
    let idx = table.partition_point(|&(start, _)| start <= cp);
    idx > 0 && cp <= table[idx - 1].1
}

/// Bidi_Paired_Bracket + Bidi_Paired_Bracket_Type for `ch`.
pub(crate) fn bidi_paired_bracket(ch: char) -> Option<(char, BracketType)> {
    let cp = ch as u32;
    let idx = BIDI_PAIRED_BRACKET.partition_point(|&(start, _, _)| start <= cp);
    if idx == 0 {
        return None;
    }
    let (start, pair, code) = BIDI_PAIRED_BRACKET[idx - 1];
    if start != cp {
        return None;
    }
    Some((char::from_u32(pair)?, BracketType::from_code(code)?))
}

/// Bidi_Mirrored (`true` when the property value is Y).
pub(crate) fn bidi_mirrored(ch: char) -> bool {
    in_ranges(BIDI_MIRRORED_RANGES, ch as u32)
}

/// Bidi_Mirroring_Glyph: the glyph to display when mirrored.
pub(crate) fn bidi_mirroring_glyph(ch: char) -> Option<char> {
    let cp = ch as u32;
    let idx = BIDI_MIRRORING_GLYPH.partition_point(|&(start, _)| start <= cp);
    if idx == 0 {
        return None;
    }
    let (start, glyph) = BIDI_MIRRORING_GLYPH[idx - 1];
    if start != cp {
        return None;
    }
    char::from_u32(glyph)
}

/// Bidi_Class of `ch` (defaults folded in per @missing).
pub(crate) fn bidi_class(ch: char) -> BidiClass {
    bidi_class_cp(ch as u32)
}

/// Script identifier by generated long name (e.g. `"Latin"`).
/// Official `sc` code for a script id (e.g. `"Latn"`).
pub(crate) fn script_code(id: ScriptId) -> &'static str {
    SCRIPT_CODES.get(id.0 as usize).copied().unwrap_or("")
}

pub(crate) fn script_by_name(name: &str) -> Option<ScriptId> {
    SCRIPT_NAMES
        .iter()
        .position(|&n| n == name)
        .map(|i| ScriptId(i as u16))
}

/// Script of `ch` (`Unknown` where the UCD assigns none).
pub(crate) fn script(ch: char) -> ScriptId {
    script_cp(ch as u32)
}

/// Script_Extensions of `ch`; falls back to `[script(ch)]` when
/// the code point has no explicit Script_Extensions entry.
pub(crate) fn script_extensions(ch: char) -> ScriptExtensionsList {
    script_extensions_cp(ch as u32)
}

/// Joining_Type of `ch` (Non_Joining where unlisted).
pub(crate) fn joining_type(ch: char) -> JoiningType {
    joining_type_cp(ch as u32)
}

/// Joining_Group of `ch` (No_Joining_Group outside ArabicShaping).
pub(crate) fn joining_group(ch: char) -> JoiningGroupId {
    JoiningGroupId(joining_group_cp(ch as u32))
}

/// Line_Break class of `ch` (XX where unlisted).
pub(crate) fn line_break_class(ch: char) -> LineBreakClass {
    lookup_u8(LINE_BREAK_RANGES, ch as u32)
        .and_then(LineBreakClass::from_code)
        .unwrap_or(LineBreakClass::XX)
}

/// East_Asian_Width of `ch` (Neutral where unlisted).
pub(crate) fn east_asian_width(ch: char) -> EastAsianWidth {
    lookup_u8(EAST_ASIAN_WIDTH_RANGES, ch as u32)
        .and_then(EastAsianWidth::from_code)
        .unwrap_or(EastAsianWidth::N)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script_of(ch: char) -> &'static str {
        script(ch).name()
    }

    #[test]
    fn ascii_and_latin_properties() {
        assert_eq!(script_of('A'), "Latin");
        assert_eq!(bidi_class('A'), BidiClass::L);
        assert_eq!(line_break_class('A'), LineBreakClass::AL);
        assert_eq!(east_asian_width('A'), EastAsianWidth::Na);
        assert_eq!(script_of('é'), "Latin");
        assert_eq!(bidi_class(' '), BidiClass::WS);
        assert_eq!(line_break_class(' '), LineBreakClass::SP);
    }

    #[test]
    fn script_samples_across_systems() {
        assert_eq!(script_of('α'), "Greek");
        assert_eq!(script_of('Ж'), "Cyrillic");
        assert_eq!(script_of('א'), "Hebrew");
        assert_eq!(script_of('\u{627}'), "Arabic");
        assert_eq!(script_of('\u{905}'), "Devanagari");
        assert_eq!(script_of('\u{4E2D}'), "Han");
        assert_eq!(script_of('\u{301}'), "Inherited");
        assert_eq!(script_of('\u{1F600}'), "Common");
        assert_eq!(script_of('\u{10400}'), "Deseret");
    }

    #[test]
    fn bidi_defaults_are_block_specific() {
        // Explicit assignments.
        assert_eq!(bidi_class('\u{5D0}'), BidiClass::R);
        assert_eq!(bidi_class('\u{627}'), BidiClass::AL);
        assert_eq!(bidi_class('\u{660}'), BidiClass::AN);
        // Unassigned inside the Hebrew block defaults to R via
        // @missing, not to the general L default.
        assert_eq!(bidi_class('\u{5EB}'), BidiClass::R);
        // Unassigned in a neutral block defaults to L.
        assert_eq!(bidi_class('\u{378}'), BidiClass::L);
        // Noncharacters are BN; currency block defaults to ET.
        assert_eq!(bidi_class('\u{FFFE}'), BidiClass::BN);
        assert_eq!(bidi_class('\u{20BD}'), BidiClass::ET);
        assert_eq!(bidi_class('\u{301}'), BidiClass::NSM);
    }

    #[test]
    fn joining_properties() {
        assert_eq!(joining_type('\u{627}'), JoiningType::R);
        assert_eq!(joining_type('\u{628}'), JoiningType::D);
        assert_eq!(joining_type('\u{301}'), JoiningType::T);
        assert_eq!(joining_type('\u{200D}'), JoiningType::C);
        assert_eq!(joining_type('A'), JoiningType::U);
        assert_eq!(joining_group('\u{627}').name(), "ALEF");
        assert_eq!(joining_group('A').name(), "No_Joining_Group");
    }

    #[test]
    fn line_break_and_width_samples() {
        assert_eq!(line_break_class('\u{1F600}'), LineBreakClass::ID);
        assert_eq!(line_break_class('\u{4E2D}'), LineBreakClass::ID);
        assert_eq!(line_break_class('\u{5D0}'), LineBreakClass::HL);
        assert_eq!(east_asian_width('\u{4E2D}'), EastAsianWidth::W);
        assert_eq!(east_asian_width('\u{1F600}'), EastAsianWidth::W);
        assert_eq!(east_asian_width('\u{FF01}'), EastAsianWidth::F);
        assert_eq!(east_asian_width('\u{FF61}'), EastAsianWidth::H);
        assert_eq!(east_asian_width('\u{301}'), EastAsianWidth::A);
    }

    #[test]
    fn script_extensions_fallback_and_lists() {
        // No explicit entry: falls back to the Script value.
        let ext = script_extensions('A');
        assert_eq!(ext.len(), 1);
        assert_eq!(ext.get(0), Some(script('A')));
        // Explicit multi-script entries from the UCD.
        let has = |ext: ScriptExtensionsList, name: &str| {
            let id = ScriptId(SCRIPT_NAMES.iter().position(|&n| n == name).unwrap() as u16);
            (0..ext.len()).any(|i| ext.get(i) == Some(id))
        };
        let ext = script_extensions('\u{30FC}');
        assert!(has(ext, "Hiragana"));
        assert!(has(ext, "Katakana"));
        let ext = script_extensions('\u{1CD5}');
        assert!(has(ext, "Bengali"));
        assert!(has(ext, "Devanagari"));
    }

    #[test]
    fn paired_brackets_and_mirroring() {
        assert_eq!(bidi_paired_bracket('('), Some((')', BracketType::Open)));
        assert_eq!(bidi_paired_bracket(')'), Some(('(', BracketType::Close)));
        assert_eq!(bidi_paired_bracket('a'), None);
        assert!(bidi_mirrored('('));
        assert!(!bidi_mirrored('a'));
        assert_eq!(bidi_mirroring_glyph('('), Some(')'));
        assert_eq!(bidi_mirroring_glyph(')'), Some('('));
    }

    fn assert_partition_u8(name: &str, table: &[(u32, u32, u8)]) {
        assert!(!table.is_empty(), "{name} empty");
        assert_eq!(table[0].0, 0, "{name} must start at 0");
        assert_eq!(
            table[table.len() - 1].1,
            0x10FFFF,
            "{name} must end at 10FFFF"
        );
        for w in table.windows(2) {
            assert!(w[0].0 <= w[0].1, "{name} reversed range");
            assert_eq!(w[1].0, w[0].1 + 1, "{name} gap/overlap");
        }
    }

    fn assert_partition_u16(name: &str, table: &[(u32, u32, u16)]) {
        assert!(!table.is_empty(), "{name} empty");
        assert_eq!(table[0].0, 0, "{name} must start at 0");
        assert_eq!(
            table[table.len() - 1].1,
            0x10FFFF,
            "{name} must end at 10FFFF"
        );
        for w in table.windows(2) {
            assert!(w[0].0 <= w[0].1, "{name} reversed range");
            assert_eq!(w[1].0, w[0].1 + 1, "{name} gap/overlap");
        }
    }

    #[test]
    fn full_partitions_cover_every_code_point() {
        assert_partition_u8("bidi", BIDI_CLASS_RANGES);
        assert_partition_u16("script", SCRIPT_RANGES);
        assert_partition_u8("line_break", LINE_BREAK_RANGES);
        assert_partition_u8("eaw", EAST_ASIAN_WIDTH_RANGES);
        for w in JOINING_TYPE_RANGES.windows(2) {
            assert!(w[1].0 > w[0].1, "joining_type overlap");
        }
        for w in JOINING_GROUP_RANGES.windows(2) {
            assert!(w[1].0 > w[0].1, "joining_group overlap");
        }
        for w in BIDI_MIRRORED_RANGES.windows(2) {
            assert!(w[1].0 > w[0].1, "mirrored overlap");
        }
        // Script_Extensions pool lists are sentinel-terminated.
        for &(_, _, offset) in SCRIPT_EXTENSIONS_RANGES {
            let pool = &SCRIPT_EXT_POOL[offset as usize..];
            assert!(pool.contains(&0xFFFF), "unterminated SCX list");
        }
    }

    #[test]
    fn out_of_range_code_points_fall_back_safely() {
        // Internal cp lookups never panic, even for surrogate
        // values or values above U+10FFFF (char APIs cannot
        // receive those, but the partition logic must be total).
        assert_eq!(bidi_class_cp(0xD800), BidiClass::L);
        assert_eq!(bidi_class_cp(0x110000), BidiClass::L);
        assert_eq!(script_cp(0x378).name(), "Unknown");
        assert_eq!(joining_type_cp(0x110000), JoiningType::U);
        assert!(!in_ranges(BIDI_MIRRORED_RANGES, 0x110000));
    }

    #[test]
    fn enum_names_match_generated_tables() {
        // Discriminant order is pinned against the generated
        // name tables for every code (guards Rust/generator drift).
        for code in 0..BIDI_CLASS_NAMES.len() as u8 {
            assert_eq!(
                BidiClass::from_code(code).unwrap().name(),
                BIDI_CLASS_NAMES[code as usize]
            );
        }
        for code in 0..JOINING_TYPE_NAMES.len() as u8 {
            assert_eq!(
                JoiningType::from_code(code).unwrap().name(),
                JOINING_TYPE_NAMES[code as usize]
            );
        }
        for code in 0..LINE_BREAK_NAMES.len() as u8 {
            assert_eq!(
                LineBreakClass::from_code(code).unwrap().name(),
                LINE_BREAK_NAMES[code as usize]
            );
        }
        for code in 0..EAST_ASIAN_WIDTH_NAMES.len() as u8 {
            assert_eq!(
                EastAsianWidth::from_code(code).unwrap().name(),
                EAST_ASIAN_WIDTH_NAMES[code as usize]
            );
        }
        assert_eq!(
            UNICODE_VERSION,
            super::super::unicode_props_tables::UNICODE_VERSION
        );
    }
    #[test]
    #[ignore = "measurement harness: run --release --ignored --nocapture"]
    fn lookup_latency_measurement() {
        use std::time::Instant;
        // Sequential sweep over every scalar value, four
        // properties per code point (binary searches only).
        let t = Instant::now();
        let mut acc: u64 = 0;
        for cp in 0..=0x10FFFFu32 {
            let Some(ch) = char::from_u32(cp) else {
                continue;
            };
            acc += bidi_class(ch) as u64;
            acc += script(ch).0 as u64;
            acc += line_break_class(ch) as u64;
            acc += east_asian_width(ch) as u64;
        }
        let seq = t.elapsed();
        let n = 0x110000u64;
        eprintln!(
            "SEQLOOK 4 props x {n} cps: {seq:?} ({:.1} ns/lookup)",
            seq.as_nanos() as f64 / (4.0 * n as f64)
        );
        // Mixed-script workload: repeated sample string.
        let sample: Vec<char> = "AαЖא\u{627}अ\u{4E2D}e\u{301}😀".chars().collect();
        let t = Instant::now();
        let mut acc2: u64 = 0;
        for _ in 0..100_000 {
            for &ch in &sample {
                acc2 += joining_type(ch) as u64;
                acc2 += joining_group(ch).0 as u64;
                acc2 += script_extensions(ch).len() as u64;
            }
        }
        let mixed = t.elapsed();
        eprintln!(
            "MIXEDLOOK 3 props x {} samples: {:?} (acc {acc} {acc2})",
            100_000 * sample.len(),
            mixed
        );
    }
}
