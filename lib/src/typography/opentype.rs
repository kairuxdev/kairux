//! OpenType Layout foundation (KTE.3A).
//!
//! Shared, borrowed-access parsing for the GSUB/GPOS common
//! structures — ScriptList/Script/LangSys, FeatureList,
//! LookupList, Coverage, ClassDef, GDEF, and lookup flags —
//! following the Microsoft OpenType Specification (v1.9.1):
//! "Common Table Formats", "GSUB", "GPOS", and "GDEF".
//! Every accessor is bounds-checked through `kerning::Reader`
//! and returns `Option`/`None` on malformed data; nothing
//! here executes substitutions or positioning (KTE.3B/3C),
//! allocates copies of complete lookup tables, or claims
//! full OpenType conformance.
//!
//! Script selection policy (documented choice where the
//! specification leaves shaping policy open): exact script
//! tag match, else the `DFLT` script record, else no
//! selection. Language selection: exact LangSys tag match,
//! else the default LangSys. Feature selection for a
//! script applies the LangSys feature indices plus the
//! required feature. The legacy union scan (all records
//! with a tag, regardless of script) remains available as
//! `all_feature_lookups` for the pre-existing liga/kern
//! paths until KTE.3B threads run script context through.

use super::GlyphId;
use super::kerning::Reader;
use super::unicode_props::{ScriptId, script_code};

/// Aggregate expansion cap for Coverage format 2 (H-04).
pub(crate) const MAX_COVERAGE_GLYPHS: usize = 65536;

/// Maximum retained bytes for one parsed GSUB/GPOS program
/// (per font+script). Programs exceeding it are discarded
/// (empty program: shaping falls back to unshaped glyphs,
/// layout remains valid). Roboto latn measures ~25 KB.
pub(crate) const MAX_PLAN_BYTES: usize = 8 * 1024 * 1024;

/// Hard parser bound: any count read from a table is a u16,
/// and every record array is length-checked against the
/// containing table before allocation (Reader::bytes), so
/// a malformed count fails closed instead of allocating.
#[allow(dead_code)] // KTE.3B/3C execution foundation (tested below)
pub(crate) const MAX_LOOKUP_COUNT: usize = 65535;

/// Execution budgets for future GSUB/GPOS evaluation
/// (KTE.3B/3C), established here as contracts. Defaults are
/// sized for single-run shaping workloads (≤10^5 glyphs,
/// tens of lookups): the operation budget bounds total
/// contextual matching steps, the depth bounds nested
/// lookup invocation, and the output bound caps glyph
/// stream growth from Multiple substitution. Exceeding a
/// budget is a deterministic soft failure (caller keeps
/// unshaped glyphs), never a panic or hang.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(dead_code)] // KTE.3B/3C execution foundation (tested below)
pub(crate) struct ExecutionBudget {
    pub max_operations: u64,
    pub max_depth: u32,
    pub max_output_glyphs: usize,
}

impl Default for ExecutionBudget {
    fn default() -> Self {
        Self {
            max_operations: 4_000_000,
            max_depth: 8,
            max_output_glyphs: 1_000_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // KTE.3B/3C execution foundation (tested below)
pub(crate) enum BudgetError {
    /// A lookup re-entered itself while still active.
    Cycle(u16),
    DepthExceeded,
    OperationsExceeded,
}

/// Active-lookup guard: cycle + depth + operation budget.
/// Valid repeated (non-nested) lookups are allowed: leaving
/// a lookup pops it from the active stack.
#[derive(Debug)]
#[allow(dead_code)] // KTE.3B/3C execution foundation (tested below)
pub(crate) struct LookupGuard {
    budget: ExecutionBudget,
    operations: u64,
    active: Vec<u16>,
}

#[allow(dead_code)] // KTE.3B/3C execution foundation (tested below)
impl LookupGuard {
    pub(crate) fn new(budget: ExecutionBudget) -> Self {
        Self {
            budget,
            operations: 0,
            active: Vec::new(),
        }
    }

    pub(crate) fn enter(&mut self, lookup_id: u16) -> Result<(), BudgetError> {
        if self.active.contains(&lookup_id) {
            return Err(BudgetError::Cycle(lookup_id));
        }
        if self.active.len() as u32 >= self.budget.max_depth {
            return Err(BudgetError::DepthExceeded);
        }
        self.active.push(lookup_id);
        Ok(())
    }

    pub(crate) fn leave(&mut self, lookup_id: u16) {
        if let Some(pos) = self.active.iter().rposition(|&id| id == lookup_id) {
            self.active.remove(pos);
        }
    }

    pub(crate) fn operations(&self) -> u64 {
        self.operations
    }

    pub(crate) fn spend(&mut self, operations: u64) -> Result<(), BudgetError> {
        self.operations = self.operations.saturating_add(operations);
        if self.operations > self.budget.max_operations {
            return Err(BudgetError::OperationsExceeded);
        }
        Ok(())
    }
}

/// Lookup flag bits (OpenType Layout common formats).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct LookupFlags(pub(crate) u16);

impl LookupFlags {
    pub(crate) const RIGHT_TO_LEFT: u16 = 0x0001;
    pub(crate) const IGNORE_BASE_GLYPHS: u16 = 0x0002;
    pub(crate) const IGNORE_LIGATURES: u16 = 0x0004;
    #[allow(dead_code)] // KTE.3B/3C foundation (tested below)
    pub(crate) const IGNORE_MARKS: u16 = 0x0008;
    pub(crate) const USE_MARK_FILTERING_SET: u16 = 0x0010;

    pub(crate) fn right_to_left(self) -> bool {
        self.0 & Self::RIGHT_TO_LEFT != 0
    }
    pub(crate) fn ignore_base_glyphs(self) -> bool {
        self.0 & Self::IGNORE_BASE_GLYPHS != 0
    }
    pub(crate) fn ignore_ligatures(self) -> bool {
        self.0 & Self::IGNORE_LIGATURES != 0
    }
    #[allow(dead_code)] // KTE.3B/3C foundation (tested below)
    pub(crate) fn ignore_marks(self) -> bool {
        self.0 & Self::IGNORE_MARKS != 0
    }
    pub(crate) fn use_mark_filtering_set(self) -> bool {
        self.0 & Self::USE_MARK_FILTERING_SET != 0
    }
    /// MARK_ATTACHMENT_TYPE_MASK (bits 8..15).
    pub(crate) fn mark_attachment_type(self) -> u8 {
        (self.0 >> 8) as u8
    }
}

/// One validated Lookup table header (no subtable copies).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LookupInfo {
    pub lookup_type: u16,
    pub flags: LookupFlags,
    pub subtable_count: u16,
    /// Present iff USE_MARK_FILTERING_SET: the u16 following
    /// the subtable offsets (validated in-bounds).
    pub mark_filtering_set: Option<u16>,
}

/// Result of script+language selection inside one table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScriptSelection {
    pub script_index: u16,
    /// Resolved LangSys offset relative to the Script table.
    pub langsys_offset: usize,
    pub required_feature_index: Option<u16>,
    pub feature_indices: Vec<u16>,
}

/// Borrowed GSUB/GPOS layout table (version 1.x headers).
#[derive(Debug, Clone, Copy)]
pub(crate) struct LayoutTable<'a> {
    data: &'a [u8],
}

impl<'a> LayoutTable<'a> {
    pub(crate) fn parse(data: &'a [u8]) -> Option<Self> {
        let reader = Reader::new(data);
        if reader.u16(0)? != 1 {
            return None;
        }
        // Materialize header bounds now (fail fast).
        reader.offset16(4)?;
        reader.offset16(6)?;
        reader.offset16(8)?;
        Some(Self { data })
    }

    fn reader(&self) -> Reader<'a> {
        Reader::new(self.data)
    }

    fn list_reader(&self, offset_at: usize) -> Option<Reader<'a>> {
        let reader = self.reader();
        let offset = reader.u16(offset_at)?;
        if offset == 0 {
            return None;
        }
        reader.offset16(offset_at)
    }

    /// ScriptList records' tags, in table order.
    pub(crate) fn script_tags(&self) -> Vec<[u8; 4]> {
        let Some(scripts) = self.list_reader(4) else {
            return Vec::new();
        };
        let Some(count) = scripts.u16(0) else {
            return Vec::new();
        };
        let mut tags = Vec::new();
        for i in 0..usize::from(count) {
            let pos = 2 + i * 6;
            match scripts.bytes(pos, 4) {
                Some(t) => tags.push([t[0], t[1], t[2], t[3]]),
                None => break,
            }
        }
        tags
    }

    /// Select a script (exact tag, else DFLT, else Latin) and language
    /// system (exact tag, else default). `None` when the
    /// table has no ScriptList or neither record exists.
    pub(crate) fn select_script(
        &self,
        script_tag: [u8; 4],
        lang_tag: Option<[u8; 4]>,
    ) -> Option<ScriptSelection> {
        let scripts = self.list_reader(4)?;
        let count = usize::from(scripts.u16(0)?);
        let mut chosen: Option<(u16, usize)> = None;
        let mut dflt: Option<(u16, usize)> = None;
        let mut latin: Option<(u16, usize)> = None;
        for i in 0..count {
            let pos = 2 + i * 6;
            let tag = scripts.bytes(pos, 4)?;
            let off = usize::from(scripts.u16(pos + 4)?);
            let entry = (i as u16, off);
            if tag == script_tag {
                chosen = Some(entry);
                break;
            }
            if tag == b"DFLT" {
                dflt = Some(entry);
            } else if tag == b"latn" {
                latin = Some(entry);
            }
        }
        let (script_index, script_off) = chosen.or(dflt).or(latin)?;
        let script = scripts.sub(script_off)?;
        let default_langsys_off = usize::from(script.u16(0)?);
        let lang_count = usize::from(script.u16(2)?);
        let mut langsys_off = default_langsys_off;
        if let Some(want) = lang_tag {
            for i in 0..lang_count {
                let pos = 4 + i * 6;
                if scripts_at(&script, pos, 4)? == want {
                    langsys_off = usize::from(script.u16(pos + 4)?);
                    break;
                }
            }
        }
        if langsys_off == 0 {
            return None;
        }
        let langsys = script.sub(langsys_off)?;
        // LangSys layout (spec 1.9.1): lookupOrderOffset
        // (reserved NULL), requiredFeatureIndex,
        // featureIndexCount, featureIndices[].
        let required_raw = langsys.u16(2)?;
        let feature_count = usize::from(langsys.u16(4)?);
        let mut feature_indices = Vec::with_capacity(feature_count);
        for i in 0..feature_count {
            feature_indices.push(langsys.u16(6 + i * 2)?);
        }
        Some(ScriptSelection {
            script_index,
            langsys_offset: langsys_off,
            required_feature_index: if required_raw == 0xFFFF {
                None
            } else {
                Some(required_raw)
            },
            feature_indices,
        })
    }

    /// FeatureList tags in table order (bounded diagnostics).
    pub(crate) fn feature_tags(&self) -> Vec<[u8; 4]> {
        let Some(features) = self.list_reader(6) else {
            return Vec::new();
        };
        let Some(count) = features.u16(0) else {
            return Vec::new();
        };
        let mut tags = Vec::new();
        for i in 0..usize::from(count) {
            match features.bytes(2 + i * 6, 4) {
                Some(t) => tags.push([t[0], t[1], t[2], t[3]]),
                None => break,
            }
        }
        tags
    }

    /// Tag of the FeatureRecord at `index` (diagnostics/selection).
    pub(crate) fn feature_tag_at(&self, index: u16) -> Option<[u8; 4]> {
        let features = self.list_reader(6)?;
        if usize::from(index) >= usize::from(features.u16(0)?) {
            return None;
        }
        let t = features.bytes(2 + usize::from(index) * 6, 4)?;
        Some([t[0], t[1], t[2], t[3]])
    }

    /// Lookup indices of the FeatureRecord at `index`.
    pub(crate) fn feature_lookups_at(&self, index: u16) -> Option<Vec<u16>> {
        let features = self.list_reader(6)?;
        if usize::from(index) >= usize::from(features.u16(0)?) {
            return None;
        }
        let off = usize::from(features.u16(2 + usize::from(index) * 6 + 4)?);
        self.feature_lookup_indices_at(off)
    }

    fn feature_lookup_indices_at(&self, feature_offset: usize) -> Option<Vec<u16>> {
        let features = self.list_reader(6)?;
        let feature = features.sub(feature_offset)?;
        let count = usize::from(feature.u16(2)?);
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            out.push(feature.u16(4 + i * 2)?);
        }
        Some(out)
    }

    /// Legacy union: lookup indices of every feature record
    /// with `feature_tag` (pre-KTE.3A liga/kern selection).
    pub(crate) fn all_feature_lookups(&self, feature_tag: &[u8; 4]) -> Option<Vec<u16>> {
        let features = self.list_reader(6)?;
        let count = usize::from(features.u16(0)?);
        let mut selected = std::collections::BTreeSet::new();
        for index in 0..count {
            let pos = 2 + index * 6;
            if features.bytes(pos, 4)? != feature_tag {
                continue;
            }
            let off = usize::from(features.u16(pos + 4)?);
            for id in self.feature_lookup_indices_at(off)? {
                selected.insert(id);
            }
        }
        Some(selected.into_iter().collect())
    }

    /// Script-aware selection: lookups of `feature_tag`
    /// among the selected script's LangSys features (plus
    /// the required feature when it carries the tag).
    /// `None` when the table has no ScriptList (caller
    /// falls back to the legacy union scan).
    #[allow(dead_code)] // script-aware selection for KTE.3B (tested below)
    pub(crate) fn selected_feature_lookups(
        &self,
        script_tag: [u8; 4],
        feature_tag: &[u8; 4],
    ) -> Option<Vec<u16>> {
        let selection = self.select_script(script_tag, None)?;
        let features = self.list_reader(6)?;
        let count = usize::from(features.u16(0)?);
        let feature_offset = |idx: u16| -> Option<usize> {
            let pos = 2 + usize::from(idx) * 6;
            if usize::from(idx) >= count {
                return None;
            }
            let off = usize::from(features.u16(pos + 4)?);
            if features.bytes(pos, 4)? != feature_tag {
                return None;
            }
            Some(off)
        };
        let mut selected = std::collections::BTreeSet::new();
        for &idx in &selection.feature_indices {
            if let Some(off) = feature_offset(idx) {
                for id in self.feature_lookup_indices_at(off)? {
                    selected.insert(id);
                }
            }
        }
        if let Some(req) = selection.required_feature_index
            && let Some(off) = feature_offset(req)
        {
            for id in self.feature_lookup_indices_at(off)? {
                selected.insert(id);
            }
        }
        Some(selected.into_iter().collect())
    }

    pub(crate) fn lookup_count(&self) -> usize {
        match self.list_reader(8).and_then(|l| l.u16(0)) {
            Some(c) => usize::from(c),
            None => 0,
        }
    }

    pub(crate) fn lookup(&self, index: u16) -> Option<LookupInfo> {
        let lookups = self.list_reader(8)?;
        if usize::from(index) >= usize::from(lookups.u16(0)?) {
            return None;
        }
        let lookup = lookups.offset16(2 + usize::from(index) * 2)?;
        let lookup_type = lookup.u16(0)?;
        let flags_raw = lookup.u16(2)?;
        let subtable_count = lookup.u16(4)?;
        let flags = LookupFlags(flags_raw);
        let mark_filtering_set = if flags.use_mark_filtering_set() {
            Some(lookup.u16(6 + usize::from(subtable_count) * 2)?)
        } else {
            None
        };
        Some(LookupInfo {
            lookup_type,
            flags,
            subtable_count,
            mark_filtering_set,
        })
    }

    /// Borrowed subtable reader (extension subtables are
    /// resolved by the caller via `extension_target`).
    pub(crate) fn subtable(&self, index: u16, sub: u16) -> Option<Reader<'a>> {
        let lookups = self.list_reader(8)?;
        let lookup = lookups.offset16(2 + usize::from(index) * 2)?;
        lookup.offset16(6 + usize::from(sub) * 2)
    }

    /// Extension subtable target (GSUB type 7 / GPOS type 9,
    /// extensionFormat 1): validates format and inner type.
    pub(crate) fn extension_target(
        subtable: &Reader<'a>,
        expected_inner_type: u16,
    ) -> Option<Reader<'a>> {
        if subtable.u16(0)? != 1 || subtable.u16(2)? != expected_inner_type {
            return None;
        }
        let off = subtable.u32(4)? as usize;
        subtable.sub(off)
    }
}

fn scripts_at(reader: &Reader<'_>, pos: usize, len: usize) -> Option<[u8; 4]> {
    let b = reader.bytes(pos, len)?;
    Some([b[0], b[1], b[2], b[3]])
}

/// Coverage index of `glyph` (binary search, no allocation).
/// Assumes spec-sorted records; unsorted input may miss
/// (treated as absent — safe failure direction).
#[allow(dead_code)] // GDEF mark sets / KTE.3B foundation (tested below)
pub(crate) fn coverage_index(table: &[u8], glyph: GlyphId) -> Option<u16> {
    let reader = Reader::new(table);
    match reader.u16(0)? {
        1 => {
            let count = usize::from(reader.u16(2)?);
            let gid = glyph.0;
            let (mut lo, mut hi) = (0usize, count);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let v = reader.u16(4 + mid * 2)?;
                if v < gid {
                    lo = mid + 1;
                } else if v > gid {
                    hi = mid;
                } else {
                    return u16::try_from(mid).ok();
                }
            }
            None
        }
        2 => {
            let count = usize::from(reader.u16(2)?);
            let gid = glyph.0;
            let (mut lo, mut hi) = (0usize, count);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let rec = 4 + mid * 6;
                let start = reader.u16(rec)?;
                let end = reader.u16(rec + 2)?;
                if gid < start {
                    hi = mid;
                } else if gid > end {
                    lo = mid + 1;
                } else {
                    let index = reader.u16(rec + 4)?;
                    return u16::try_from(usize::from(index) + usize::from(gid - start)).ok();
                }
            }
            None
        }
        _ => None,
    }
}

/// Coverage expansion in coverage order (H-04 hardened:
/// ascending non-overlapping ranges, sequential coverage
/// indices, aggregate cap). Moved from `shaping.rs`.
pub(crate) fn coverage_glyphs(coverage: &Reader<'_>) -> Option<Vec<GlyphId>> {
    match coverage.u16(0)? {
        1 => {
            let count = usize::from(coverage.u16(2)?);
            let mut glyphs = Vec::with_capacity(count);
            for index in 0..count {
                glyphs.push(GlyphId(coverage.u16(4 + index * 2)?));
            }
            Some(glyphs)
        }
        2 => {
            let count = usize::from(coverage.u16(2)?);
            let mut glyphs: Vec<GlyphId> = Vec::new();
            let mut prev_end: Option<u16> = None;
            for index in 0..count {
                let record = 4 + index * 6;
                let start = coverage.u16(record)?;
                let end = coverage.u16(record + 2)?;
                let coverage_index = usize::from(coverage.u16(record + 4)?);
                if end < start {
                    return None;
                }
                // Published fonts repeat the last glyph of a
                // range as the first of the next one.
                if prev_end.is_some_and(|prev| start < prev) {
                    return None;
                }
                if coverage_index != glyphs.len() {
                    return None;
                }
                let range_len = usize::from(end) - usize::from(start) + 1;
                if glyphs.len() + range_len > MAX_COVERAGE_GLYPHS {
                    return None;
                }
                glyphs.reserve(range_len);
                for glyph in start..=end {
                    glyphs.push(GlyphId(glyph));
                }
                prev_end = Some(end);
            }
            Some(glyphs)
        }
        _ => None,
    }
}

/// ClassDef lookup (formats 1 and 2, default class 0).
pub(crate) fn class_def_class(table: &[u8], glyph: GlyphId) -> Option<u16> {
    let reader = Reader::new(table);
    match reader.u16(0)? {
        1 => {
            let start_glyph = reader.u16(2)?;
            let count = usize::from(reader.u16(4)?);
            let Some(idx) = glyph.0.checked_sub(start_glyph) else {
                return Some(0);
            };
            let idx = usize::from(idx);
            if idx >= count {
                return Some(0);
            }
            reader.u16(6 + idx * 2)
        }
        2 => {
            let count = usize::from(reader.u16(2)?);
            let gid = glyph.0;
            let (mut lo, mut hi) = (0usize, count);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let rec = 4 + mid * 6;
                let start = reader.u16(rec)?;
                let end = reader.u16(rec + 2)?;
                if gid < start {
                    hi = mid;
                } else if gid > end {
                    lo = mid + 1;
                } else {
                    return reader.u16(rec + 4);
                }
            }
            Some(0)
        }
        _ => None,
    }
}

/// GDEF glyph classes (spec values 1..4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GlyphClass {
    Base = 1,
    Ligature = 2,
    Mark = 3,
    Component = 4,
}

impl GlyphClass {
    fn from_code(code: u16) -> Option<Self> {
        Some(match code {
            1 => Self::Base,
            2 => Self::Ligature,
            3 => Self::Mark,
            4 => Self::Component,
            _ => return None,
        })
    }
}

/// Borrowed GDEF table (versions 1.0/1.2/1.3).
#[derive(Debug, Clone, Copy)]
pub(crate) struct GdefTable<'a> {
    data: &'a [u8],
    #[allow(dead_code)] // read by mark_glyph_set_contains (3B/3C)
    mark_glyph_sets_off: usize,
}

impl<'a> GdefTable<'a> {
    pub(crate) fn parse(data: &'a [u8]) -> Option<Self> {
        let reader = Reader::new(data);
        if reader.u16(0)? != 1 {
            return None;
        }
        let minor = reader.u16(2)?;
        if !matches!(minor, 0 | 2 | 3) {
            return None;
        }
        // Validate the common offsets that exist in 1.0.
        let _ = reader.u16(4)?;
        let _ = reader.u16(6)?;
        let _ = reader.u16(8)?;
        let _ = reader.u16(10)?;
        let mark_glyph_sets_off = if minor >= 2 {
            usize::from(reader.u16(12)?)
        } else {
            0
        };
        Some(Self {
            data,
            mark_glyph_sets_off,
        })
    }

    fn class_def_at(&self, offset_at: usize) -> Option<&'a [u8]> {
        let reader = Reader::new(self.data);
        let off = usize::from(reader.u16(offset_at)?);
        if off == 0 {
            return None;
        }
        // Exact ClassDef length from its format header, so
        // reads cannot spill into neighbouring subtables.
        let fmt = reader.u16(off)?;
        let len = match fmt {
            1 => 6 + usize::from(reader.u16(off + 4)?) * 2,
            2 => 4 + usize::from(reader.u16(off + 2)?) * 6,
            _ => return None,
        };
        self.data.get(off..off.checked_add(len)?)
    }

    /// Glyph class from GlyphClassDef. `None` when GDEF or
    /// the class def is absent — absence is not proof that
    /// a glyph is not a mark.
    pub(crate) fn glyph_class(&self, glyph: GlyphId) -> Option<GlyphClass> {
        let table = self.class_def_at(4)?;
        let code = class_def_class(table, glyph)?;
        GlyphClass::from_code(code)
    }

    /// MarkAttachClass from MarkAttachClassDef (0 = none).
    pub(crate) fn mark_attach_class(&self, glyph: GlyphId) -> Option<u16> {
        let table = self.class_def_at(10)?;
        class_def_class(table, glyph)
    }

    /// Membership in a named mark glyph set (MarkGlyphSetsDef,
    /// GDEF 1.2+). `None` when unavailable/out of range.
    #[allow(dead_code)] // KTE.3B/3C foundation (tested below)
    pub(crate) fn mark_glyph_set_contains(&self, set_index: u16, glyph: GlyphId) -> Option<bool> {
        if self.mark_glyph_sets_off == 0 {
            return None;
        }
        let reader = Reader::new(self.data);
        let sets = reader.sub(self.mark_glyph_sets_off)?;
        if sets.u16(0)? != 1 {
            return None;
        }
        let count = usize::from(sets.u16(2)?);
        if usize::from(set_index) >= count {
            return None;
        }
        let cov_off = sets.u32(4 + usize::from(set_index) * 4)? as usize;
        if cov_off == 0 {
            return Some(false);
        }
        let coverage_start = self.mark_glyph_sets_off.checked_add(cov_off)?;
        let table = self.data.get(coverage_start..)?;
        Some(coverage_index(table, glyph).is_some())
    }
}

/// OpenType script tag for a Unicode script id.
/// Derived from the official `sc` code (lowercase, space
/// padded) with explicit overrides where OT tags differ;
/// `Common` maps to `DFLT`; Inherited/Unknown have no tag.
pub(crate) fn script_tag_for(script: ScriptId) -> Option<[u8; 4]> {
    let code = script_code(script);
    let lower = |s: &str| -> [u8; 4] {
        let mut out = [b' '; 4];
        for (i, b) in s.bytes().take(4).enumerate() {
            out[i] = b.to_ascii_lowercase();
        }
        out
    };
    Some(match code {
        "Zyyy" => *b"DFLT",
        "Zinh" | "Zzzz" => return None,
        "Han" => *b"hani",
        "Yiii" => *b"yi  ",
        "Nkoo" => *b"nko ",
        _ => lower(code),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::typography::unicode_props::script_by_name;

    fn u16s(vals: &[u16]) -> Vec<u8> {
        vals.iter().flat_map(|v| v.to_be_bytes()).collect()
    }

    /// Minimal synthetic GSUB: ScriptList{latn→LangSys{req:0xFFFF,
    /// featIdx[0]}}, FeatureList{liga→feat0, xxxx→feat1(empty)},
    /// LookupList{0: type4 sub0, 1: type7 flags USE_MFS set0}.
    fn synthetic_gsub() -> Vec<u8> {
        // Layout assembled sequentially; offsets patched by hand.
        let mut b: Vec<u8> = Vec::new();
        let mut patch16: Vec<(usize, usize)> = Vec::new();
        let put16 = |b: &mut Vec<u8>, v: u16| b.extend(v.to_be_bytes());
        // Header (14 bytes incl. featureVariations placeholder 0).
        put16(&mut b, 1); // major
        put16(&mut b, 0); // minor
        patch16.push((b.len(), 0));
        put16(&mut b, 0); // scriptListOffset
        patch16.push((b.len(), 0));
        put16(&mut b, 0); // featureListOffset
        patch16.push((b.len(), 0));
        put16(&mut b, 0); // lookupListOffset
        put16(&mut b, 0); // featureVariationsOffset (none)
        // ScriptList at 14: count1, record latn.
        let script_list_at = b.len();
        put16(&mut b, 1);
        b.extend_from_slice(b"latn");
        patch16.push((b.len(), 0));
        put16(&mut b, 0);
        // Script table: defaultLangSysOff, langSysCount=1, ENG record.
        let script_at = b.len();
        put16(&mut b, 0); // defaultLangSysOffset (patched)
        put16(&mut b, 1);
        b.extend_from_slice(b"ENG ");
        patch16.push((b.len(), 0));
        put16(&mut b, 0);
        // LangSys: lookupOrder=0, required=0xFFFF, count=1, [0].
        let langsys_at = b.len();
        put16(&mut b, 0);
        put16(&mut b, 0xFFFF);
        put16(&mut b, 1);
        put16(&mut b, 0);
        // FeatureList: count2: liga->0, xxxx->1.
        let feature_list_at = b.len();
        put16(&mut b, 2);
        b.extend_from_slice(b"liga");
        patch16.push((b.len(), 0));
        put16(&mut b, 0);
        b.extend_from_slice(b"xxxx");
        patch16.push((b.len(), 0));
        put16(&mut b, 0);
        // Feature 0: params 0, lookupCount 2, indices [0,1].
        let feat0_at = b.len();
        put16(&mut b, 0);
        put16(&mut b, 2);
        put16(&mut b, 0);
        put16(&mut b, 1);
        // Feature 1: params 0, lookupCount 0.
        let feat1_at = b.len();
        put16(&mut b, 0);
        put16(&mut b, 0);
        // LookupList: count2.
        let lookup_list_at = b.len();
        put16(&mut b, 2);
        patch16.push((b.len(), 0));
        put16(&mut b, 0);
        patch16.push((b.len(), 0));
        put16(&mut b, 0);
        // Lookup 0: type4 flags0 subtableCount1 suboff->sub0.
        let lookup0_at = b.len();
        put16(&mut b, 4);
        put16(&mut b, 0);
        put16(&mut b, 1);
        patch16.push((b.len(), 0));
        put16(&mut b, 0);
        // Lookup 1: type7 flags=USE_MFS, subtableCount1, suboff, mfs=0.
        let lookup1_at = b.len();
        put16(&mut b, 7);
        put16(&mut b, 0x10);
        put16(&mut b, 1);
        patch16.push((b.len(), 0));
        put16(&mut b, 0);
        put16(&mut b, 0); // markFilteringSet = 0
        // Subtable 0 (placeholder 6 bytes).
        let sub0_at = b.len();
        put16(&mut b, 1);
        put16(&mut b, 0);
        put16(&mut b, 0);
        // Subtable 1 (extension placeholder 8 bytes).
        let sub1_at = b.len();
        put16(&mut b, 1);
        put16(&mut b, 4);
        b.extend(0u32.to_be_bytes());
        // Patch offsets: (position, relative base for value).
        let write_rel = |b: &mut Vec<u8>, at: usize, base: usize, target: usize| {
            let v = (target - base) as u16;
            b[at..at + 2].copy_from_slice(&v.to_be_bytes());
        };
        // header offsets are relative to table start (0)
        for &(at, _) in &patch16[..3] {
            let target = [script_list_at, feature_list_at, lookup_list_at][at / 2 - 2];
            write_rel(&mut b, at, 0, target);
        }
        // scriptList record -> script table (relative to ScriptList)
        write_rel(&mut b, script_list_at + 6, script_list_at, script_at);
        // script defaultLangSys -> langsys (relative to Script)
        write_rel(&mut b, script_at, script_at, langsys_at);
        // ENG record -> langsys (relative to Script)
        write_rel(&mut b, script_at + 8, script_at, langsys_at);
        // feature records -> features (relative to FeatureList)
        write_rel(&mut b, feature_list_at + 6, feature_list_at, feat0_at);
        write_rel(&mut b, feature_list_at + 12, feature_list_at, feat1_at);
        // lookup records -> lookups (relative to LookupList)
        write_rel(&mut b, lookup_list_at + 2, lookup_list_at, lookup0_at);
        write_rel(&mut b, lookup_list_at + 4, lookup_list_at, lookup1_at);
        // subtable offsets (relative to each Lookup)
        write_rel(&mut b, lookup0_at + 6, lookup0_at, sub0_at);
        write_rel(&mut b, lookup1_at + 6, lookup1_at, sub1_at);
        b
    }

    #[test]
    fn synthetic_gsub_selection() {
        let data = synthetic_gsub();
        let table = LayoutTable::parse(&data).unwrap();
        assert_eq!(table.script_tags(), vec![*b"latn"]);
        let sel = table.select_script(*b"latn", None).unwrap();
        assert_eq!(sel.script_index, 0);
        assert_eq!(sel.required_feature_index, None);
        assert_eq!(sel.feature_indices, vec![0]);
        let eng = table.select_script(*b"latn", Some(*b"ENG ")).unwrap();
        assert_eq!(eng.feature_indices, vec![0]);
        // Unknown script without DFLT record: Latin serves.
        let other = table.select_script(*b"grek", None).unwrap();
        assert_eq!(other.feature_indices, vec![0]);
        let lookups = table.all_feature_lookups(b"liga").unwrap();
        assert_eq!(lookups, vec![0, 1]);
        let selected = table.selected_feature_lookups(*b"latn", b"liga").unwrap();
        assert_eq!(selected, vec![0, 1]);
        let info0 = table.lookup(0).unwrap();
        assert_eq!(info0.lookup_type, 4);
        assert_eq!(info0.mark_filtering_set, None);
        let info1 = table.lookup(1).unwrap();
        assert_eq!(info1.lookup_type, 7);
        assert_eq!(info1.mark_filtering_set, Some(0));
        assert!(info1.flags.use_mark_filtering_set());
        assert!(table.lookup(2).is_none());
        assert_eq!(table.lookup_count(), 2);
    }

    #[test]
    fn malformed_tables_fail_closed() {
        // Truncated header.
        assert!(LayoutTable::parse(&[0, 1]).is_none());
        assert!(LayoutTable::parse(&[]).is_none());
        // Wrong major version.
        assert!(LayoutTable::parse(&u16s(&[2, 0, 0, 0, 0])).is_none());
        // Huge counts in a tiny table: reads fail, no panic,
        // no unbounded allocation (selection returns None).
        let mut data = synthetic_gsub();
        data[6..8].copy_from_slice(&0xFFFFu16.to_be_bytes()); // featureListOffset bogus
        let table = LayoutTable::parse(&data);
        // Header parse may succeed (offset readable) but list
        // access must fail closed.
        if let Some(t) = table {
            assert!(t.all_feature_lookups(b"liga").is_none());
        }
        let mut data = synthetic_gsub();
        data.truncate(10);
        if let Some(t) = LayoutTable::parse(&data) {
            let _ = t.script_tags();
            let _ = t.feature_tags();
            let _ = t.lookup_count();
        }
    }

    #[test]
    fn coverage_binary_search_matches_glyphs() {
        // Format 1: [3, 7, 42]
        let mut f1 = u16s(&[1, 3, 3, 7, 42]);
        assert_eq!(coverage_index(&f1, GlyphId(3)), Some(0));
        assert_eq!(coverage_index(&f1, GlyphId(42)), Some(2));
        assert_eq!(coverage_index(&f1, GlyphId(4)), None);
        // Format 2: [10..12 @0], [20..20 @3]
        let f2 = u16s(&[2, 2, 10, 12, 0, 20, 20, 3]);
        f1.clear();
        assert_eq!(coverage_index(&f2, GlyphId(11)), Some(1));
        assert_eq!(coverage_index(&f2, GlyphId(20)), Some(3));
        assert_eq!(coverage_index(&f2, GlyphId(13)), None);
        // Unknown format.
        assert_eq!(coverage_index(&u16s(&[9, 0]), GlyphId(1)), None);
    }

    #[test]
    fn class_def_formats() {
        // Format 2: [65..66]=1, [67..67]=3.
        let f2 = u16s(&[2, 2, 65, 66, 1, 67, 67, 3]);
        assert_eq!(class_def_class(&f2, GlyphId(65)), Some(1));
        assert_eq!(class_def_class(&f2, GlyphId(67)), Some(3));
        assert_eq!(class_def_class(&f2, GlyphId(68)), Some(0));
        // Format 1: start 65, classes [1, 2].
        let f1 = u16s(&[1, 65, 2, 1, 2]);
        assert_eq!(class_def_class(&f1, GlyphId(66)), Some(2));
        assert_eq!(class_def_class(&f1, GlyphId(64)), Some(0));
        assert_eq!(class_def_class(&u16s(&[7, 0]), GlyphId(1)), None);
    }

    #[test]
    fn gdef_classification() {
        // GDEF 1.2: GlyphClassDef fmt2 {[65..66]=1,[67]=3},
        // MarkAttachClassDef fmt2 {[67]=2}, MarkGlyphSetsDef
        // 1 set with coverage format1 [67].
        let mut gdef: Vec<u8> = Vec::new();
        gdef.extend(u16s(&[1, 2])); // version 1.2
        let mut patch: Vec<usize> = Vec::new();
        for _ in 0..4 {
            patch.push(gdef.len());
            gdef.extend(0u16.to_be_bytes());
        }
        patch.push(gdef.len());
        gdef.extend(0u16.to_be_bytes()); // markGlyphSets offset slot (5th u16? no: offsets are 4..12)
        let glyph_class_at = gdef.len();
        gdef.extend(u16s(&[2, 2, 65, 66, 1, 67, 67, 3]));
        let attach_at = gdef.len();
        gdef.extend(u16s(&[2, 1, 67, 67, 2]));
        let sets_at = gdef.len();
        gdef.extend(u16s(&[1, 1])); // format, count
        let cov_rel_pos = gdef.len();
        gdef.extend(0u32.to_be_bytes()); // coverage offset (patched rel)
        let cov_at = gdef.len();
        gdef.extend(u16s(&[1, 1, 67]));
        let write =
            |b: &mut Vec<u8>, at: usize, v: u16| b[at..at + 2].copy_from_slice(&v.to_be_bytes());
        // Header offsets: glyphClassDef@4, attachList@6=0,
        // ligCaretList@8=0, markAttachClassDef@10, markGlyphSets@12.
        write(&mut gdef, 4, glyph_class_at as u16);
        write(&mut gdef, 10, attach_at as u16);
        write(&mut gdef, 12, sets_at as u16);
        let _ = patch;
        let _ = cov_rel_pos;
        write(&mut gdef, cov_rel_pos + 2, (cov_at - sets_at) as u16);
        let table = GdefTable::parse(&gdef).unwrap();
        assert_eq!(table.glyph_class(GlyphId(65)), Some(GlyphClass::Base));
        assert_eq!(table.glyph_class(GlyphId(67)), Some(GlyphClass::Mark));
        assert_eq!(table.glyph_class(GlyphId(9)), None);
        assert_eq!(table.mark_attach_class(GlyphId(67)), Some(2));
        assert_eq!(table.mark_glyph_set_contains(0, GlyphId(67)), Some(true));
        assert_eq!(table.mark_glyph_set_contains(0, GlyphId(65)), Some(false));
        assert_eq!(table.mark_glyph_set_contains(3, GlyphId(67)), None);
    }

    #[test]
    fn lookup_guard_cycles_depth_and_budget() {
        let mut guard = LookupGuard::new(ExecutionBudget {
            max_operations: 10,
            max_depth: 2,
            max_output_glyphs: 100,
        });
        guard.enter(1).unwrap();
        // Direct cycle while active.
        assert_eq!(guard.enter(1), Err(BudgetError::Cycle(1)));
        guard.enter(2).unwrap(); // depth now 2
        assert_eq!(guard.enter(3), Err(BudgetError::DepthExceeded));
        guard.leave(2);
        // Repeated sequential use is not a cycle.
        guard.leave(1);
        guard.enter(1).unwrap();
        guard.leave(1);
        guard.spend(10).unwrap();
        assert_eq!(guard.spend(1), Err(BudgetError::OperationsExceeded));
    }

    #[test]
    fn script_tag_mapping() {
        let tag = |name: &str| script_tag_for(script_by_name(name).unwrap());
        assert_eq!(tag("Latin"), Some(*b"latn"));
        assert_eq!(tag("Greek"), Some(*b"grek"));
        assert_eq!(tag("Cyrillic"), Some(*b"cyrl"));
        assert_eq!(tag("Arabic"), Some(*b"arab"));
        assert_eq!(tag("Han"), Some(*b"hani"));
        assert_eq!(tag("Common"), Some(*b"DFLT"));
        assert_eq!(tag("Inherited"), None);
        assert_eq!(tag("Unknown"), None);
        assert_eq!(tag("Nko"), Some(*b"nko "));
        assert_eq!(tag("Yi"), Some(*b"yi  "));
    }

    #[test]
    fn roboto_gsub_and_gpos_parse() {
        use crate::typography::{Font, FontFamily, FontParser};
        let font = Font::new(
            FontFamily::Roboto,
            include_bytes!("../../assets/fonts/Roboto/static/Roboto-Regular.ttf").as_slice(),
        );
        let parser = FontParser::parse(&font).unwrap();
        let gsub = parser.table(*b"GSUB").unwrap();
        let table = LayoutTable::parse(gsub).unwrap();
        assert!(table.script_tags().contains(b"latn"));
        let sel = table.select_script(*b"latn", None).unwrap();
        assert!(sel.feature_indices.len() + usize::from(sel.required_feature_index.is_some()) > 0);
        let liga = table.all_feature_lookups(b"liga").unwrap();
        assert!(!liga.is_empty());
        let gpos = parser.table(*b"GPOS").unwrap();
        let gtable = LayoutTable::parse(gpos).unwrap();
        assert!(!gtable.all_feature_lookups(b"kern").unwrap().is_empty());
    }
    #[test]
    fn coverage_expansion_hardening() {
        // Moved from shaping.rs (KTE.3B): expansion must reject
        // reversed/overlapping/unsorted/inconsistent records.
        fn fmt2(ranges: &[(u16, u16, u16)]) -> Vec<u8> {
            let mut bytes = Vec::new();
            bytes.extend_from_slice(&2u16.to_be_bytes());
            bytes.extend_from_slice(&(ranges.len() as u16).to_be_bytes());
            for &(start, end, index) in ranges {
                bytes.extend_from_slice(&start.to_be_bytes());
                bytes.extend_from_slice(&end.to_be_bytes());
                bytes.extend_from_slice(&index.to_be_bytes());
            }
            bytes
        }
        fn glyphs_of(ranges: &[(u16, u16, u16)]) -> Option<Vec<u16>> {
            let bytes = fmt2(ranges);
            coverage_glyphs(&super::super::kerning::Reader::new(&bytes))
                .map(|v| v.iter().map(|g| g.0).collect())
        }
        assert_eq!(
            glyphs_of(&[(0, 2, 0), (5, 6, 3), (10, 10, 5)]),
            Some(vec![0, 1, 2, 5, 6, 10])
        );
        assert_eq!(glyphs_of(&[(5, 2, 0)]), None);
        assert_eq!(glyphs_of(&[(0, 65535, 0), (0, 65535, 0)]), None);
        assert_eq!(glyphs_of(&[(0, 10, 0), (5, 20, 11)]), None);
        assert_eq!(glyphs_of(&[(10, 20, 0), (0, 5, 11)]), None);
        assert_eq!(glyphs_of(&[(0, 2, 1)]), None);
        let mut bytes = fmt2(&[(0, 2, 0), (5, 6, 3)]);
        bytes.truncate(bytes.len() - 3);
        assert_eq!(
            coverage_glyphs(&super::super::kerning::Reader::new(&bytes)),
            None
        );
    }
}
