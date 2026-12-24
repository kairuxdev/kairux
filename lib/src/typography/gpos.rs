//! Generalized GPOS execution (KTE.3C).
//!
//! Parses selected GPOS lookups into owned, validated plans
//! (KTE.3A `LayoutTable` infrastructure) and applies them
//! to the authoritative shaping stream after GSUB, in
//! LookupList order, sharing the paragraph `ExecState`
//! budget. Positioning adjusts `GlyphItem` advances and
//! placement offsets only — glyphs are never inserted or
//! removed, and composition folds offsets into final
//! positions exactly once (owner-font scale, KMF.5).
//!
//! ValueRecord device/variation offsets are parsed and
//! skipped (their adjustments are not applied — variable
//! fonts are out of scope); Anchor contour-point/device
//! variants use their explicit x/y coordinates.

use std::collections::HashMap;
use std::sync::Arc;

use super::gsub::{
    ChainedSub, ClassCache, ClassPlan, ContextSub, ExecState, GlyphItem, SeqAction,
    parse_chained_subs, parse_context_subs,
};
use super::kerning::Reader;
use super::opentype::{GdefTable, GlyphClass, LayoutTable, LookupFlags, coverage_glyphs};

/// Default-on GPOS features (KTE.3C policy).
pub(crate) const ENABLED_GPOS_FEATURES: &[&[u8; 4]] = &[
    b"abvm", b"blwm", b"curs", b"dist", b"kern", b"mark", b"mkmk",
];

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct ValueRecord {
    pub x_placement: i16,
    pub y_placement: i16,
    pub x_advance: i16,
    pub y_advance: i16,
}

pub(crate) fn value_record_size(format: u16) -> Option<usize> {
    if format & 0xFF00 != 0 {
        return None;
    }
    Some(format.count_ones() as usize * 2)
}

pub(crate) fn read_value_record(
    reader: &Reader<'_>,
    pos: usize,
    format: u16,
) -> Option<ValueRecord> {
    let size = value_record_size(format)?;
    reader.bytes(pos, size)?;
    let mut at = pos;
    let take = |bit: u16, reader: &Reader<'_>, at: &mut usize| -> u16 {
        if format & bit != 0 {
            let v = reader.u16(*at).unwrap_or(0);
            *at += 2;
            v
        } else {
            0
        }
    };
    let x_placement = take(0x0001, reader, &mut at) as i16;
    let y_placement = take(0x0002, reader, &mut at) as i16;
    let x_advance = take(0x0004, reader, &mut at) as i16;
    let y_advance = take(0x0008, reader, &mut at) as i16;
    // Device/variation offset fields: present in the record
    // layout, parsed past, adjustments not applied.
    let _ = take(0x0010, reader, &mut at);
    let _ = take(0x0020, reader, &mut at);
    let _ = take(0x0040, reader, &mut at);
    let _ = take(0x0080, reader, &mut at);
    Some(ValueRecord {
        x_placement,
        y_placement,
        x_advance,
        y_advance,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Anchor {
    pub x: i16,
    pub y: i16,
}

pub(crate) fn read_anchor(reader: &Reader<'_>) -> Option<Anchor> {
    // Formats 2 and 3 only append a contour point or device
    // tables, which are ignored.
    match reader.u16(0)? {
        1..=3 => Some(Anchor {
            x: reader.i16(2)?,
            y: reader.i16(4)?,
        }),
        _ => None,
    }
}

fn coverage_vec(sub: &Reader<'_>, offset_at: usize) -> Option<Vec<u16>> {
    let cov = sub.offset16(offset_at)?;
    let glyphs = coverage_glyphs(&cov)?;
    Some(glyphs.iter().map(|g| g.0).collect())
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SinglePosSub {
    Shared {
        coverage: Vec<u16>,
        record: ValueRecord,
    },
    PerGlyph {
        coverage: Vec<u16>,
        records: Vec<ValueRecord>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PairValue {
    pub second: u16,
    pub first: ValueRecord,
    pub second_rec: ValueRecord,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PairPosSub {
    pub coverage: Vec<u16>,
    /// Format 1: pair sets per coverage index (sorted by second).
    pub pair_sets: Vec<Vec<PairValue>>,
    /// Format 2: class-based records (row-major).
    pub class_data: Option<PairClassData>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PairClassData {
    pub class1: ClassPlan,
    pub class2: ClassPlan,
    pub count1: u16,
    pub count2: u16,
    pub records: Vec<(ValueRecord, ValueRecord)>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MarkRecord {
    pub class: u16,
    pub anchor: Option<Anchor>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MarkBaseSub {
    pub mark_coverage: Vec<u16>,
    pub base_coverage: Vec<u16>,
    pub marks: Vec<MarkRecord>,
    /// [base coverage index][mark class] anchor.
    pub bases: Vec<Vec<Option<Anchor>>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MarkLigSub {
    pub mark_coverage: Vec<u16>,
    pub lig_coverage: Vec<u16>,
    pub marks: Vec<MarkRecord>,
    /// [lig coverage index][component][mark class] anchor.
    pub ligatures: Vec<Vec<Vec<Option<Anchor>>>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MarkMarkSub {
    pub mark1_coverage: Vec<u16>,
    pub mark2_coverage: Vec<u16>,
    pub marks: Vec<MarkRecord>,
    /// [mark2 coverage index][mark1 class] anchor.
    pub mark2s: Vec<Vec<Option<Anchor>>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CursiveSub {
    pub coverage: Vec<u16>,
    /// Per coverage index entry/exit anchors (None = NULL).
    pub entry: Vec<Option<Anchor>>,
    pub exit: Vec<Option<Anchor>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum GposKind {
    Single(Vec<SinglePosSub>),
    Pair(Vec<PairPosSub>),
    MarkBase(Vec<MarkBaseSub>),
    MarkLig(Vec<MarkLigSub>),
    MarkMark(Vec<MarkMarkSub>),
    Cursive(Vec<CursiveSub>),
    Context(Vec<ContextSub>),
    Chained(Vec<ChainedSub>),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GposLookupPlan {
    pub id: u16,
    pub flags: LookupFlags,
    pub mark_filtering_set: Option<u16>,
    pub from_kern: bool,
    pub kind: GposKind,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct GposProgram {
    pub plans: Vec<GposLookupPlan>,
    by_id: HashMap<u16, usize>,
    /// Lookups that only contextual rules call.
    nested: HashMap<u16, GposLookupPlan>,
    pub has_kern: bool,
}

impl GposProgram {
    pub(crate) fn is_empty(&self) -> bool {
        self.plans.is_empty()
    }

    pub(crate) fn plan(&self, id: u16) -> Option<&GposLookupPlan> {
        self.by_id
            .get(&id)
            .map(|&i| &self.plans[i])
            .or_else(|| self.nested.get(&id))
    }

    /// Retained heap estimate (same accounting class as
    /// GSUB programs, KTE.3B-H).
    pub(crate) fn retained_bytes(&self) -> usize {
        fn vb<T>(v: &Vec<T>) -> usize {
            std::mem::size_of::<Vec<T>>() + v.capacity() * std::mem::size_of::<T>()
        }
        let mut total = vb(&self.plans) + (self.by_id.len() + self.nested.len()) * 48;
        for plan in self.plans.iter().chain(self.nested.values()) {
            total += std::mem::size_of::<GposLookupPlan>();
            match &plan.kind {
                GposKind::Single(subs) => {
                    for sub in subs {
                        match sub {
                            SinglePosSub::Shared { coverage, .. } => total += vb(coverage),
                            SinglePosSub::PerGlyph { coverage, records } => {
                                total += vb(coverage) + vb(records)
                            }
                        }
                    }
                }
                GposKind::MarkBase(subs) => {
                    for sub in subs {
                        total += vb(&sub.mark_coverage) + vb(&sub.base_coverage) + vb(&sub.marks);
                        total += sub.bases.iter().map(vb).sum::<usize>();
                    }
                }
                GposKind::MarkLig(subs) => {
                    for sub in subs {
                        total += vb(&sub.mark_coverage) + vb(&sub.lig_coverage) + vb(&sub.marks);
                        total += sub
                            .ligatures
                            .iter()
                            .map(|comps| comps.iter().map(vb).sum::<usize>() + vb(comps))
                            .sum::<usize>();
                    }
                }
                GposKind::Context(subs) => {
                    for sub in subs {
                        let rules: Vec<&super::gsub::ContextRule> = match sub {
                            ContextSub::GlyphRules {
                                coverage,
                                rule_sets,
                            } => {
                                total += vb(coverage);
                                rule_sets.iter().flat_map(|s| s.iter()).collect()
                            }
                            ContextSub::ClassRules {
                                coverage,
                                class_def,
                                rule_sets,
                            } => {
                                total += vb(coverage)
                                    + match class_def.as_ref() {
                                        ClassPlan::Format1 { classes, .. } => vb(classes),
                                        ClassPlan::Format2 { ranges, .. } => vb(ranges),
                                    };
                                rule_sets.iter().flat_map(|s| s.iter()).collect()
                            }
                            ContextSub::CoverageRule(rule) => vec![rule],
                        };
                        for r in rules {
                            total += vb(&r.input) + vb(&r.records);
                        }
                    }
                }
                GposKind::Chained(subs) => {
                    for sub in subs {
                        let rules: Vec<&super::gsub::ChainedRule> = match sub {
                            ChainedSub::GlyphRules {
                                coverage,
                                rule_sets,
                            } => {
                                total += vb(coverage);
                                rule_sets.iter().flat_map(|s| s.iter()).collect()
                            }
                            ChainedSub::ClassRules {
                                coverage,
                                backtrack_def,
                                input_def,
                                lookahead_def,
                                rule_sets,
                            } => {
                                let cb = |c: &ClassPlan| match c {
                                    ClassPlan::Format1 { classes, .. } => vb(classes),
                                    ClassPlan::Format2 { ranges, .. } => vb(ranges),
                                };
                                total += vb(coverage)
                                    + cb(backtrack_def)
                                    + cb(input_def)
                                    + cb(lookahead_def);
                                rule_sets.iter().flat_map(|s| s.iter()).collect()
                            }
                            ChainedSub::CoverageRule(rule) => vec![rule],
                        };
                        for r in rules {
                            total +=
                                vb(&r.backtrack) + vb(&r.input) + vb(&r.lookahead) + vb(&r.records);
                        }
                    }
                }
                GposKind::Cursive(subs) => {
                    for sub in subs {
                        total += vb(&sub.coverage) + vb(&sub.entry) + vb(&sub.exit);
                    }
                }
                GposKind::MarkMark(subs) => {
                    for sub in subs {
                        total += vb(&sub.mark1_coverage) + vb(&sub.mark2_coverage) + vb(&sub.marks);
                        total += sub.mark2s.iter().map(vb).sum::<usize>();
                    }
                }
                GposKind::Pair(subs) => {
                    for sub in subs {
                        total += vb(&sub.coverage) + vb(&sub.pair_sets);
                        total += sub.pair_sets.iter().map(vb).sum::<usize>();
                        if let Some(cd) = &sub.class_data {
                            total += vb(&cd.records);
                        }
                    }
                }
            }
        }
        total
    }
}

fn parse_class_plan(reader: &Reader<'_>) -> Option<ClassPlan> {
    match reader.u16(0)? {
        1 => {
            let start = reader.u16(2)?;
            let count = usize::from(reader.u16(4)?);
            let mut classes = Vec::with_capacity(count);
            for i in 0..count {
                classes.push(reader.u16(6 + i * 2)?);
            }
            Some(ClassPlan::Format1 { start, classes })
        }
        2 => {
            let count = usize::from(reader.u16(2)?);
            let mut ranges = Vec::with_capacity(count);
            for i in 0..count {
                let rec = 4 + i * 6;
                let s = reader.u16(rec)?;
                let e = reader.u16(rec + 2)?;
                let c = reader.u16(rec + 4)?;
                if e < s {
                    return None;
                }
                ranges.push((s, e, c));
            }
            Some(ClassPlan::Format2 { ranges })
        }
        _ => None,
    }
}

fn parse_single_subs(subs: &[Reader<'_>]) -> Option<Vec<SinglePosSub>> {
    let mut out = Vec::new();
    for sub in subs {
        let cov = coverage_vec(sub, 2)?;
        out.push(match sub.u16(0)? {
            1 => {
                let format = sub.u16(4)?;
                SinglePosSub::Shared {
                    coverage: cov,
                    record: read_value_record(sub, 6, format)?,
                }
            }
            2 => {
                let format = sub.u16(4)?;
                let count = usize::from(sub.u16(6)?);
                if count != cov.len() {
                    return None;
                }
                let size = value_record_size(format)?;
                let mut records = Vec::with_capacity(count);
                for i in 0..count {
                    records.push(read_value_record(sub, 8 + i * size, format)?);
                }
                SinglePosSub::PerGlyph {
                    coverage: cov,
                    records,
                }
            }
            _ => return None,
        });
    }
    Some(out)
}

fn parse_pair_subs(subs: &[Reader<'_>]) -> Option<Vec<PairPosSub>> {
    let mut out = Vec::new();
    for sub in subs {
        if sub.u16(0)? != 1 && sub.u16(0)? != 2 {
            return None;
        }
        let cov = coverage_vec(sub, 2)?;
        let fmt1 = sub.u16(4)?;
        let fmt2 = sub.u16(6)?;
        let size1 = value_record_size(fmt1)?;
        let size2 = value_record_size(fmt2)?;
        match sub.u16(0)? {
            1 => {
                let set_count = usize::from(sub.u16(8)?);
                if set_count != cov.len() {
                    return None;
                }
                let mut pair_sets = Vec::with_capacity(set_count);
                for i in 0..set_count {
                    let set = sub.offset16(10 + i * 2)?;
                    let count = usize::from(set.u16(0)?);
                    let rec_size = 2 + size1 + size2;
                    set.bytes(2, count.checked_mul(rec_size)?)?;
                    let mut pairs = Vec::with_capacity(count);
                    let mut prev: Option<u16> = None;
                    for j in 0..count {
                        let at = 2 + j * rec_size;
                        let second = set.u16(at)?;
                        if prev.is_some_and(|p| second <= p) {
                            return None; // spec: sorted ascending
                        }
                        prev = Some(second);
                        pairs.push(PairValue {
                            second,
                            first: read_value_record(&set, at + 2, fmt1)?,
                            second_rec: read_value_record(&set, at + 2 + size1, fmt2)?,
                        });
                    }
                    pair_sets.push(pairs);
                }
                out.push(PairPosSub {
                    coverage: cov,
                    pair_sets,
                    class_data: None,
                });
            }
            2 => {
                let c1_reader = sub.offset16(8)?;
                let c2_reader = sub.offset16(10)?;
                let class1 = parse_class_plan(&c1_reader)?;
                let class2 = parse_class_plan(&c2_reader)?;
                let count1 = sub.u16(12)?;
                let count2 = sub.u16(14)?;
                let total = usize::from(count1).checked_mul(usize::from(count2))?;
                let rec_size = size1 + size2;
                let mut records = Vec::with_capacity(total);
                for i in 0..total {
                    let at = 16 + i * rec_size;
                    sub.bytes(at, rec_size)?;
                    records.push((
                        read_value_record(sub, at, fmt1)?,
                        read_value_record(sub, at + size1, fmt2)?,
                    ));
                }
                out.push(PairPosSub {
                    coverage: cov,
                    pair_sets: Vec::new(),
                    class_data: Some(PairClassData {
                        class1,
                        class2,
                        count1,
                        count2,
                        records,
                    }),
                });
            }
            _ => return None,
        }
    }
    Some(out)
}

fn parse_mark_array(
    sub: &Reader<'_>,
    array_off_at: usize,
    coverage_len: usize,
    class_count: u16,
) -> Option<Vec<MarkRecord>> {
    let arr = sub.offset16(array_off_at)?;
    let count = usize::from(arr.u16(0)?);
    if count != coverage_len {
        return None;
    }
    let mut marks = Vec::with_capacity(count);
    for i in 0..count {
        let rec = 2 + i * 4;
        let class = arr.u16(rec)?;
        if class >= class_count {
            return None;
        }
        let anchor_off = usize::from(arr.u16(rec + 2)?);
        let anchor = if anchor_off == 0 {
            None
        } else {
            Some(read_anchor(&arr.sub(anchor_off)?)?)
        };
        marks.push(MarkRecord { class, anchor });
    }
    Some(marks)
}

/// Anchor matrix of a BaseArray, Mark2Array or LigatureAttach
/// table: a row count, then one inline row of offsets from the
/// start of the table per base, mark or component.
fn parse_anchor_rows(table: &Reader<'_>, class_count: u16) -> Option<Vec<Vec<Option<Anchor>>>> {
    let count = usize::from(table.u16(0)?);
    let classes = usize::from(class_count);
    let mut rows = Vec::with_capacity(count);
    for row in 0..count {
        let mut anchors = Vec::with_capacity(classes);
        for class in 0..classes {
            let offset = usize::from(table.u16(2 + (row * classes + class) * 2)?);
            anchors.push(if offset == 0 {
                None
            } else {
                Some(read_anchor(&table.sub(offset)?)?)
            });
        }
        rows.push(anchors);
    }
    Some(rows)
}

fn parse_markbase_subs(subs: &[Reader<'_>]) -> Option<Vec<MarkBaseSub>> {
    let mut out = Vec::new();
    for sub in subs {
        if sub.u16(0)? != 1 {
            return None;
        }
        let mark_cov = coverage_vec(sub, 2)?;
        let base_cov = coverage_vec(sub, 4)?;
        let class_count = sub.u16(6)?;
        let marks = parse_mark_array(sub, 8, mark_cov.len(), class_count)?;
        let bases = parse_anchor_rows(&sub.offset16(10)?, class_count)?;
        if bases.len() != base_cov.len() {
            return None;
        }
        out.push(MarkBaseSub {
            mark_coverage: mark_cov,
            base_coverage: base_cov,
            marks,
            bases,
        });
    }
    Some(out)
}

fn parse_marklig_subs(subs: &[Reader<'_>]) -> Option<Vec<MarkLigSub>> {
    let mut out = Vec::new();
    for sub in subs {
        if sub.u16(0)? != 1 {
            return None;
        }
        let mark_cov = coverage_vec(sub, 2)?;
        let lig_cov = coverage_vec(sub, 4)?;
        let class_count = sub.u16(6)?;
        let marks = parse_mark_array(sub, 8, mark_cov.len(), class_count)?;
        let arr = sub.offset16(10)?;
        let count = usize::from(arr.u16(0)?);
        if count != lig_cov.len() {
            return None;
        }
        let mut ligatures = Vec::with_capacity(count);
        for i in 0..count {
            ligatures.push(parse_anchor_rows(&arr.offset16(2 + i * 2)?, class_count)?);
        }
        out.push(MarkLigSub {
            mark_coverage: mark_cov,
            lig_coverage: lig_cov,
            marks,
            ligatures,
        });
    }
    Some(out)
}

fn parse_markmark_subs(subs: &[Reader<'_>]) -> Option<Vec<MarkMarkSub>> {
    let mut out = Vec::new();
    for sub in subs {
        if sub.u16(0)? != 1 {
            return None;
        }
        let m1_cov = coverage_vec(sub, 2)?;
        let m2_cov = coverage_vec(sub, 4)?;
        let class_count = sub.u16(6)?;
        let marks = parse_mark_array(sub, 8, m1_cov.len(), class_count)?;
        let mark2s = parse_anchor_rows(&sub.offset16(10)?, class_count)?;
        if mark2s.len() != m2_cov.len() {
            return None;
        }
        out.push(MarkMarkSub {
            mark1_coverage: m1_cov,
            mark2_coverage: m2_cov,
            marks,
            mark2s,
        });
    }
    Some(out)
}

fn parse_cursive_subs(subs: &[Reader<'_>]) -> Option<Vec<CursiveSub>> {
    let mut out = Vec::new();
    for sub in subs {
        if sub.u16(0)? != 1 {
            return None;
        }
        let cov = coverage_vec(sub, 2)?;
        let count = usize::from(sub.u16(4)?);
        if count != cov.len() {
            return None;
        }
        let mut entry = Vec::with_capacity(count);
        let mut exit = Vec::with_capacity(count);
        for i in 0..count {
            let rec = 6 + i * 4;
            let e_off = usize::from(sub.u16(rec)?);
            let x_off = usize::from(sub.u16(rec + 2)?);
            entry.push(if e_off == 0 {
                None
            } else {
                Some(read_anchor(&sub.sub(e_off)?)?)
            });
            exit.push(if x_off == 0 {
                None
            } else {
                Some(read_anchor(&sub.sub(x_off)?)?)
            });
        }
        out.push(CursiveSub {
            coverage: cov,
            entry,
            exit,
        });
    }
    Some(out)
}

fn subs_of<'a>(table: &LayoutTable<'a>, id: u16, count: u16) -> Option<Vec<Reader<'a>>> {
    (0..count)
        .map(|s| table.subtable(id, s))
        .collect::<Option<Vec<_>>>()
}

fn plan_for_lookup(
    table: &LayoutTable<'_>,
    id: u16,
    info: &super::opentype::LookupInfo,
    from_kern: bool,
) -> Option<GposLookupPlan> {
    let kind = match info.lookup_type {
        1 => GposKind::Single(parse_single_subs(&subs_of(
            table,
            id,
            info.subtable_count,
        )?)?),
        2 => GposKind::Pair(parse_pair_subs(&subs_of(table, id, info.subtable_count)?)?),
        4 => GposKind::MarkBase(parse_markbase_subs(&subs_of(
            table,
            id,
            info.subtable_count,
        )?)?),
        5 => GposKind::MarkLig(parse_marklig_subs(&subs_of(
            table,
            id,
            info.subtable_count,
        )?)?),
        6 => GposKind::MarkMark(parse_markmark_subs(&subs_of(
            table,
            id,
            info.subtable_count,
        )?)?),
        7 => GposKind::Context(parse_context_subs(&subs_of(
            table,
            id,
            info.subtable_count,
        )?)?),
        8 => GposKind::Chained(parse_chained_subs(&subs_of(
            table,
            id,
            info.subtable_count,
        )?)?),
        3 => GposKind::Cursive(parse_cursive_subs(&subs_of(
            table,
            id,
            info.subtable_count,
        )?)?),
        9 => {
            // Extension: inner type uniform across subtables.
            let first = table.subtable(id, 0)?;
            if first.u16(0)? != 1 {
                return None;
            }
            let inner = first.u16(2)?;
            if inner == 9 || inner == 0 {
                return None;
            }
            let resolved: Vec<Reader<'_>> = (0..info.subtable_count)
                .map(|s| {
                    let raw = table.subtable(id, s)?;
                    LayoutTable::extension_target(&raw, inner)
                })
                .collect::<Option<Vec<_>>>()?;
            match inner {
                1 => GposKind::Single(parse_single_subs(&resolved)?),
                2 => GposKind::Pair(parse_pair_subs(&resolved)?),
                4 => GposKind::MarkBase(parse_markbase_subs(&resolved)?),
                5 => GposKind::MarkLig(parse_marklig_subs(&resolved)?),
                6 => GposKind::MarkMark(parse_markmark_subs(&resolved)?),
                3 => GposKind::Cursive(parse_cursive_subs(&resolved)?),
                7 => GposKind::Context(parse_context_subs(&resolved)?),
                8 => GposKind::Chained(parse_chained_subs(&resolved)?),
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(GposLookupPlan {
        id,
        flags: info.flags,
        mark_filtering_set: info.mark_filtering_set,
        from_kern,
        kind,
    })
}

pub(crate) fn build_gpos_program(
    parser: &super::FontParser<'_>,
    script_tag: [u8; 4],
    language: Option<[u8; 4]>,
) -> Arc<GposProgram> {
    let empty = Arc::new(GposProgram::default());
    let Ok(data) = parser.table(*b"GPOS") else {
        return empty;
    };
    let Some(table) = LayoutTable::parse(data) else {
        return empty;
    };
    // (lookup id, from_kern)
    let mut wanted: std::collections::BTreeMap<u16, bool> = std::collections::BTreeMap::new();
    let mut add_feature = |idx: u16, tag: [u8; 4]| {
        if ENABLED_GPOS_FEATURES.contains(&&tag)
            && let Some(looks) = table.feature_lookups_at(idx)
        {
            let kern = tag == *b"kern";
            for id in looks {
                let e = wanted.entry(id).or_insert(false);
                *e = *e || kern;
            }
        }
    };
    let selection = if script_tag == *b"deva" && table.script_tags().contains(b"dev2") {
        table.select_script(*b"dev2", language)
    } else {
        table.select_script(script_tag, language)
    };
    if let Some(selection) = selection {
        let mut indices = selection.feature_indices.clone();
        if let Some(req) = selection.required_feature_index {
            indices.push(req);
        }
        for idx in indices {
            if let Some(tag) = table.feature_tag_at(idx) {
                add_feature(idx, tag);
            }
        }
    } else if table.script_tags().is_empty() {
        for tag in ENABLED_GPOS_FEATURES {
            if let Some(looks) = table.all_feature_lookups(tag) {
                let kern = **tag == *b"kern";
                for id in looks {
                    let e = wanted.entry(id).or_insert(false);
                    *e = *e || kern;
                }
            }
        }
    }
    let mut plans = Vec::new();
    let mut by_id = HashMap::new();
    let mut has_kern = false;
    for (id, from_kern) in wanted {
        if let Some(info) = table.lookup(id)
            && let Some(plan) = plan_for_lookup(&table, id, &info, from_kern)
        {
            has_kern |= from_kern;
            by_id.insert(id, plans.len());
            plans.push(plan);
        }
    }
    let calls = |plan: &GposLookupPlan| match &plan.kind {
        GposKind::Context(subs) => super::gsub::context_calls(subs).collect(),
        GposKind::Chained(subs) => super::gsub::chained_calls(subs).collect(),
        _ => Vec::new(),
    };
    let nested = super::gsub::parse_nested(
        &by_id,
        plans.iter().flat_map(calls).collect(),
        |id| plan_for_lookup(&table, id, &table.lookup(id)?, false),
        calls,
    );
    let program = Arc::new(GposProgram {
        plans,
        by_id,
        nested,
        has_kern,
    });
    if program.retained_bytes() > super::opentype::MAX_PLAN_BYTES {
        return Arc::new(GposProgram::default());
    }
    program
}

fn apply_value(item: &mut GlyphItem, rec: &ValueRecord, scale: f32) -> bool {
    let nx = item.x_offset + f32::from(rec.x_placement) * scale;
    let ny = item.y_offset + f32::from(rec.y_placement) * scale;
    let na = item.advance + f32::from(rec.x_advance) * scale;
    let nyy = item.y_advance + f32::from(rec.y_advance) * scale;
    if !(nx.is_finite() && ny.is_finite() && na.is_finite() && nyy.is_finite()) {
        return false;
    }
    item.x_offset = nx;
    item.y_offset = ny;
    item.advance = na;
    item.y_advance = nyy;
    true
}

struct AppliedG {
    next: usize,
}

/// Glyph that another one is placed on. Offsets stay relative
/// to it until `finish_positions`, because later lookups can
/// still move either glyph.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Attachment {
    parent: usize,
    cursive: bool,
}

/// Joins the entry of the glyph at `pos` to the exit of the
/// previous glyph that the lookup flags do not filter.
#[allow(clippy::too_many_arguments)] // internal executor; grouping is churn
fn apply_cursive(
    seg: &mut [GlyphItem],
    lo: usize,
    pos: usize,
    sub: &CursiveSub,
    plan: &GposLookupPlan,
    state: &mut ExecState,
    scale: f32,
    gdef: Option<&GdefTable<'_>>,
    classes: &mut ClassCache,
) -> bool {
    let anchor = |anchors: &[Option<Anchor>], glyph: &GlyphItem| {
        let index = sub.coverage.binary_search(&glyph.id.0).ok()?;
        let anchor = (*anchors.get(index)?)?;
        Some((f32::from(anchor.x) * scale, f32::from(anchor.y) * scale))
    };
    let Some(entry) = anchor(&sub.entry, &seg[pos]) else {
        return false;
    };
    let previous = (lo..pos).rev().find(|&index| {
        !super::gsub::is_invisible(seg[index].character)
            && !super::gsub::is_ignored(
                seg[index].id.0,
                plan.flags,
                plan.mark_filtering_set,
                gdef,
                classes,
            )
    });
    let Some((previous, exit)) =
        previous.and_then(|index| Some((index, anchor(&sub.exit, &seg[index])?)))
    else {
        return false;
    };
    if state.rtl {
        let extra = exit.0 + seg[previous].x_offset;
        seg[previous].advance -= extra;
        seg[previous].x_offset -= extra;
        seg[pos].advance = entry.0 + seg[pos].x_offset;
    } else {
        seg[previous].advance = exit.0 + seg[previous].x_offset;
        let extra = entry.0 + seg[pos].x_offset;
        seg[pos].advance -= extra;
        seg[pos].x_offset -= extra;
    }
    // The flag says which end of the word stays on the baseline.
    let (child, parent, dy) = if plan.flags.right_to_left() {
        (previous, pos, entry.1 - exit.1)
    } else {
        (pos, previous, exit.1 - entry.1)
    };
    reverse_cursive_chain(seg, lo, child, parent, state);
    seg[child].y_offset = dy;
    state.attachments[child - lo] = Some(Attachment {
        parent,
        cursive: true,
    });
    if state.attachments[parent - lo].is_some_and(|parent| parent.parent == child) {
        state.attachments[parent - lo] = None;
        seg[parent].y_offset = 0.0;
    }
    true
}

/// Makes the glyphs that `child` already hangs from hang from
/// it instead, so that it can move to a new parent.
fn reverse_cursive_chain(
    seg: &mut [GlyphItem],
    lo: usize,
    child: usize,
    new_parent: usize,
    state: &mut ExecState,
) {
    let mut chain = Vec::new();
    let mut glyph = child;
    while let Some(attachment) = state.attachments[glyph - lo].filter(|link| link.cursive) {
        state.attachments[glyph - lo] = None;
        if attachment.parent == new_parent {
            break;
        }
        chain.push((glyph, attachment.parent));
        glyph = attachment.parent;
    }
    for (glyph, parent) in chain.into_iter().rev() {
        seg[parent].y_offset = -seg[glyph].y_offset;
        state.attachments[parent - lo] = Some(Attachment {
            parent: glyph,
            cursive: true,
        });
    }
}

/// Turns the offsets of attached glyphs into offsets from their
/// own pen, once no more lookups or kerning can move anything.
/// `zero_marks` removes the width of the marks first.
pub(crate) fn finish_positions(
    seg: &mut [GlyphItem],
    lo: usize,
    hi: usize,
    state: &mut ExecState,
    gdef: Option<&GdefTable<'_>>,
    zero_marks: bool,
) {
    if zero_marks && gdef.is_some() {
        let mut classes: ClassCache = Vec::new();
        for item in &mut seg[lo..hi] {
            if super::gsub::glyph_classes(&mut classes, gdef, item.id.0).0 == Some(GlyphClass::Mark)
            {
                item.advance = 0.0;
                item.y_advance = 0.0;
            }
        }
    }
    let mut links = std::mem::take(&mut state.attachments);
    if links.iter().all(Option::is_none) {
        return;
    }
    // Pen position before each glyph.
    let mut pens = Vec::with_capacity(hi - lo + 1);
    let mut pen = (0.0f64, 0.0f64);
    pens.push(pen);
    for item in &seg[lo..hi] {
        pen = (
            pen.0 + f64::from(item.advance),
            pen.1 + f64::from(item.y_advance),
        );
        pens.push(pen);
    }
    let mut chain = Vec::new();
    for index in lo..hi {
        // Parents settle before the glyphs on them. Taking each
        // link once also ends any loop a damaged font could make.
        let mut glyph = index;
        while let Some(link) = links.get_mut(glyph - lo).and_then(Option::take) {
            chain.push((glyph, link));
            glyph = link.parent;
        }
        while let Some((glyph, link)) = chain.pop() {
            let parent = seg[link.parent];
            let (at, from) = (glyph - lo, link.parent - lo);
            let mut y = f64::from(seg[glyph].y_offset) + f64::from(parent.y_offset);
            if !link.cursive {
                // A right-to-left run is drawn in reverse, so
                // there the mark comes before its base.
                let back = if state.rtl {
                    pens[from + 1].0 - pens[at + 1].0
                } else {
                    pens[at].0 - pens[from].0
                };
                let x = f64::from(seg[glyph].x_offset) + f64::from(parent.x_offset) - back;
                if x.is_finite() {
                    seg[glyph].x_offset = x as f32;
                }
            }
            y -= pens[at].1 - pens[from].1;
            if y.is_finite() {
                seg[glyph].y_offset = y as f32;
            }
        }
    }
}

/// Execute GPOS plans over `seg[lo..hi]` (single run font).
#[allow(clippy::too_many_arguments)] // internal executor; grouping is churn
pub(crate) fn apply_gpos_program(
    seg: &mut [GlyphItem],
    lo: usize,
    hi: usize,
    program: &GposProgram,
    state: &mut ExecState,
    scale: f32,
    gdef: Option<&GdefTable<'_>>,
    kerning_enabled: bool,
) {
    let mut classes: ClassCache = Vec::new();
    state.joiners = super::gsub::Joiners::Transparent;
    state.attachments.clear();
    state.attachments.resize(hi - lo, None);
    for plan in &program.plans {
        if plan.from_kern && !kerning_enabled {
            continue;
        }
        if state.guard.enter(plan.id).is_err() {
            continue;
        }
        let mut i = lo;
        while i < hi {
            if state.guard.spend(1).is_err() {
                break;
            }
            if super::gsub::is_ignored(
                seg[i].id.0,
                plan.flags,
                plan.mark_filtering_set,
                gdef,
                &mut classes,
            ) {
                i += 1;
                continue;
            }
            match apply_at_gpos(
                seg,
                lo,
                hi,
                i,
                plan,
                program,
                state,
                scale,
                gdef,
                &mut classes,
            ) {
                Some(ap) => i = ap.next,
                None => i += 1,
            }
        }
        state.guard.leave(plan.id);
        if state.guard.spend(0).is_err() {
            break;
        }
    }
}

/// Places the mark at `pos` on `base_anchor` of the item at
/// `base_idx` (both anchors in font units).
#[allow(clippy::too_many_arguments)] // internal executor; grouping is churn
fn align_mark(
    seg: &mut [GlyphItem],
    lo: usize,
    pos: usize,
    base_idx: usize,
    base_anchor: Anchor,
    mark_anchor: Anchor,
    state: &mut ExecState,
    scale: f32,
) {
    seg[pos].x_offset = (f32::from(base_anchor.x) - f32::from(mark_anchor.x)) * scale;
    seg[pos].y_offset = (f32::from(base_anchor.y) - f32::from(mark_anchor.y)) * scale;
    state.attachments[pos - lo] = Some(Attachment {
        parent: base_idx,
        cursive: false,
    });
}

/// Previous glyph that is not filtered by the lookup flags,
/// when it is in `coverage`. Marks attach to bases and
/// ligatures across other marks (`skip_marks`), and to
/// another mark only when it is the previous glyph.
#[allow(clippy::too_many_arguments)] // internal executor; grouping is churn
fn find_base(
    seg: &[GlyphItem],
    pos: usize,
    lo: usize,
    coverage: &[u16],
    skip_marks: bool,
    plan: &GposLookupPlan,
    gdef: Option<&GdefTable<'_>>,
    classes: &mut ClassCache,
) -> Option<usize> {
    let mut flags = plan.flags;
    if !skip_marks {
        flags.0 &= !(LookupFlags::IGNORE_BASE_GLYPHS
            | LookupFlags::IGNORE_LIGATURES
            | LookupFlags::IGNORE_MARKS);
    }
    let mut i = pos;
    while i > lo {
        i -= 1;
        if super::gsub::is_ignored(seg[i].id.0, flags, plan.mark_filtering_set, gdef, classes) {
            continue;
        }
        let is_mark =
            super::gsub::glyph_classes(classes, gdef, seg[i].id.0).0 == Some(GlyphClass::Mark);
        if (skip_marks && is_mark) || super::gsub::is_invisible(seg[i].character) {
            continue;
        }
        return coverage.binary_search(&seg[i].id.0).ok().map(|_| i);
    }
    None
}

/// Component of a ligature that a mark belongs to: the last one
/// that ends before the mark in the text.
fn component_of(ligature: &GlyphItem, mark: &GlyphItem, state: &ExecState) -> usize {
    let component = state.ligature_parts.get(&ligature.uid).map_or(0, |parts| {
        parts
            .iter()
            .take_while(|&&(_, end)| end <= mark.byte_index)
            .count()
            .saturating_sub(1)
    });
    match ligature.components {
        0 => component,
        count => component.min(count as usize - 1),
    }
}

/// Apply nested GPOS records at snapshot positions.
/// GPOS never inserts/removes glyphs, so indices stay
/// valid; returns cursor after the input sequence.
#[allow(clippy::too_many_arguments)] // internal executor; grouping is churn
fn apply_records_gpos(
    seg: &mut [GlyphItem],
    lo: usize,
    hi: usize,
    positions: &[usize],
    records: &[SeqAction],
    program: &GposProgram,
    state: &mut ExecState,
    scale: f32,
    gdef: Option<&GdefTable<'_>>,
    classes: &mut ClassCache,
) -> usize {
    for rec in records {
        if state.guard.spend(1).is_err() {
            break;
        }
        let Some(nested) = program.plan(rec.lookup_id) else {
            continue;
        };
        let nested = nested.clone();
        let Some(&target) = positions.get(usize::from(rec.sequence_index)) else {
            continue;
        };
        if target < lo || target >= hi {
            continue;
        }
        if state.guard.enter(nested.id).is_err() {
            continue;
        }
        let _ = apply_at_gpos(
            seg, lo, hi, target, &nested, program, state, scale, gdef, classes,
        );
        state.guard.leave(nested.id);
    }
    positions.last().map(|&p| p + 1).unwrap_or(lo)
}

#[allow(clippy::too_many_arguments)] // internal executor; grouping is churn
fn apply_at_gpos(
    seg: &mut [GlyphItem],
    lo: usize,
    hi: usize,
    pos: usize,
    plan: &GposLookupPlan,
    program: &GposProgram,
    state: &mut ExecState,
    scale: f32,
    gdef: Option<&GdefTable<'_>>,
    classes: &mut ClassCache,
) -> Option<AppliedG> {
    match &plan.kind {
        GposKind::Single(subs) => {
            let gid = seg[pos].id.0;
            for sub in subs {
                let rec = match sub {
                    SinglePosSub::Shared { coverage, record } => {
                        if coverage.binary_search(&gid).is_ok() {
                            Some(*record)
                        } else {
                            None
                        }
                    }
                    SinglePosSub::PerGlyph { coverage, records } => coverage
                        .binary_search(&gid)
                        .ok()
                        .and_then(|idx| records.get(idx).copied()),
                };
                if let Some(rec) = rec {
                    let mut item = seg[pos];
                    if apply_value(&mut item, &rec, scale) {
                        seg[pos] = item;
                        return Some(AppliedG { next: pos + 1 });
                    }
                }
            }
            None
        }
        GposKind::Pair(subs) => {
            let gid = seg[pos].id.0;
            for sub in subs {
                let (first_rec, second_rec, second_idx) = if let Some(cd) = &sub.class_data {
                    if sub.coverage.binary_search(&gid).is_err() {
                        continue;
                    }
                    let second_idx = super::gsub::next_match(
                        seg,
                        pos + 1..hi,
                        plan.flags,
                        plan.mark_filtering_set,
                        gdef,
                        classes,
                        super::gsub::is_invisible,
                        |item| !super::gsub::is_invisible(item.character),
                    )?;
                    let c1 = cd.class1.class_of(gid);
                    let c2 = cd.class2.class_of(seg[second_idx].id.0);
                    if c1 >= cd.count1 || c2 >= cd.count2 {
                        continue;
                    }
                    let rec_idx = usize::from(c1) * usize::from(cd.count2) + usize::from(c2);
                    let Some(&(r1, r2)) = cd.records.get(rec_idx) else {
                        continue;
                    };
                    (r1, r2, second_idx)
                } else {
                    match sub
                        .coverage
                        .binary_search(&gid)
                        .ok()
                        .and_then(|idx| sub.pair_sets.get(idx))
                    {
                        Some(set) if !set.is_empty() => {
                            let second_idx = super::gsub::next_match(
                                seg,
                                pos + 1..hi,
                                plan.flags,
                                plan.mark_filtering_set,
                                gdef,
                                classes,
                                super::gsub::is_invisible,
                                |item| !super::gsub::is_invisible(item.character),
                            )?;
                            let sgid = seg[second_idx].id.0;
                            match set.binary_search_by_key(&sgid, |p| p.second) {
                                Ok(pi) => (set[pi].first, set[pi].second_rec, second_idx),
                                Err(_) => continue,
                            }
                        }
                        _ => continue,
                    }
                };
                let mut first_item = seg[pos];
                let mut second_item = seg[second_idx];
                let ok1 = apply_value(&mut first_item, &first_rec, scale);
                let ok2 = apply_value(&mut second_item, &second_rec, scale);
                if ok1 {
                    seg[pos] = first_item;
                }
                if ok2 {
                    seg[second_idx] = second_item;
                }
                if ok1 || ok2 {
                    // Pair progression: continue at second glyph.
                    return Some(AppliedG { next: second_idx });
                }
            }
            None
        }
        GposKind::Context(subs) => {
            let empty_plan = ClassPlan::Format2 { ranges: Vec::new() };
            for sub in subs {
                let gid = seg[pos].id.0;
                let (rules, class_plan): (&[super::gsub::ContextRule], &ClassPlan) = match sub {
                    ContextSub::GlyphRules {
                        coverage,
                        rule_sets,
                    } => match coverage.binary_search(&gid) {
                        Ok(idx) => match rule_sets.get(idx) {
                            Some(r) => (r.as_slice(), &empty_plan),
                            None => continue,
                        },
                        Err(_) => continue,
                    },
                    ContextSub::ClassRules {
                        coverage,
                        class_def,
                        rule_sets,
                    } => {
                        if coverage.binary_search(&gid).is_err() {
                            continue;
                        }
                        let cls = class_def.class_of(gid) as usize;
                        match rule_sets.get(cls) {
                            Some(r) => (r.as_slice(), class_def.as_ref()),
                            None => continue,
                        }
                    }
                    ContextSub::CoverageRule(rule) => (std::slice::from_ref(rule), &empty_plan),
                };
                for rule in rules {
                    // state is not threaded into matchers here;
                    // budget is charged per record + scan position.
                    let Some(positions) = super::gsub::match_input(
                        seg,
                        pos,
                        hi,
                        &rule.input,
                        plan.flags,
                        plan.mark_filtering_set,
                        gdef,
                        classes,
                        class_plan,
                        state,
                    ) else {
                        continue;
                    };
                    let next = apply_records_gpos(
                        seg,
                        lo,
                        hi,
                        &positions,
                        &rule.records,
                        program,
                        state,
                        scale,
                        gdef,
                        classes,
                    );
                    return Some(AppliedG { next });
                }
            }
            None
        }
        GposKind::Chained(subs) => {
            let empty_plan = ClassPlan::Format2 { ranges: Vec::new() };
            for sub in subs {
                let gid = seg[pos].id.0;
                let (rules, bt_plan, in_plan, la_plan): (
                    &[super::gsub::ChainedRule],
                    &ClassPlan,
                    &ClassPlan,
                    &ClassPlan,
                ) = match sub {
                    ChainedSub::GlyphRules {
                        coverage,
                        rule_sets,
                    } => match coverage.binary_search(&gid) {
                        Ok(idx) => match rule_sets.get(idx) {
                            Some(r) => (r.as_slice(), &empty_plan, &empty_plan, &empty_plan),
                            None => continue,
                        },
                        Err(_) => continue,
                    },
                    ChainedSub::ClassRules {
                        coverage,
                        backtrack_def,
                        input_def,
                        lookahead_def,
                        rule_sets,
                    } => {
                        if coverage.binary_search(&gid).is_err() {
                            continue;
                        }
                        let cls = input_def.class_of(gid) as usize;
                        match rule_sets.get(cls) {
                            Some(r) => (
                                r.as_slice(),
                                backtrack_def.as_ref(),
                                input_def.as_ref(),
                                lookahead_def.as_ref(),
                            ),
                            None => continue,
                        }
                    }
                    ChainedSub::CoverageRule(rule) => (
                        std::slice::from_ref(rule),
                        &empty_plan,
                        &empty_plan,
                        &empty_plan,
                    ),
                };
                for rule in rules {
                    let Some(positions) = super::gsub::match_input(
                        seg,
                        pos,
                        hi,
                        &rule.input,
                        plan.flags,
                        plan.mark_filtering_set,
                        gdef,
                        classes,
                        in_plan,
                        state,
                    ) else {
                        continue;
                    };
                    if !super::gsub::match_backtrack(
                        seg,
                        pos,
                        lo,
                        &rule.backtrack,
                        plan.flags,
                        plan.mark_filtering_set,
                        gdef,
                        classes,
                        bt_plan,
                        state,
                    ) {
                        continue;
                    }
                    let input_end = *positions.last().expect("input matched");
                    if !super::gsub::match_lookahead(
                        seg,
                        input_end,
                        hi,
                        &rule.lookahead,
                        plan.flags,
                        plan.mark_filtering_set,
                        gdef,
                        classes,
                        la_plan,
                        state,
                    ) {
                        continue;
                    }
                    let next = apply_records_gpos(
                        seg,
                        lo,
                        hi,
                        &positions,
                        &rule.records,
                        program,
                        state,
                        scale,
                        gdef,
                        classes,
                    );
                    return Some(AppliedG { next });
                }
            }
            None
        }
        GposKind::Cursive(subs) => subs
            .iter()
            .any(|sub| apply_cursive(seg, lo, pos, sub, plan, state, scale, gdef, classes))
            .then_some(AppliedG { next: pos + 1 }),
        GposKind::MarkBase(subs) => {
            let gid = seg[pos].id.0;
            for sub in subs {
                let Ok(mi) = sub.mark_coverage.binary_search(&gid) else {
                    continue;
                };
                let Some(mark_rec) = sub.marks.get(mi) else {
                    continue;
                };
                let Some(mark_anchor) = mark_rec.anchor else {
                    continue;
                };
                let Some(base_idx) =
                    find_base(seg, pos, lo, &sub.base_coverage, true, plan, gdef, classes)
                else {
                    continue;
                };
                let Ok(bi) = sub.base_coverage.binary_search(&seg[base_idx].id.0) else {
                    continue;
                };
                let Some(Some(base_anchor)) = sub
                    .bases
                    .get(bi)
                    .and_then(|row| row.get(mark_rec.class as usize))
                else {
                    continue;
                };
                align_mark(
                    seg,
                    lo,
                    pos,
                    base_idx,
                    *base_anchor,
                    mark_anchor,
                    state,
                    scale,
                );
                return Some(AppliedG { next: pos + 1 });
            }
            None
        }
        GposKind::MarkLig(subs) => {
            let gid = seg[pos].id.0;
            for sub in subs {
                let Ok(mi) = sub.mark_coverage.binary_search(&gid) else {
                    continue;
                };
                let Some(mark_rec) = sub.marks.get(mi) else {
                    continue;
                };
                let Some(mark_anchor) = mark_rec.anchor else {
                    continue;
                };
                let Some(base_idx) =
                    find_base(seg, pos, lo, &sub.lig_coverage, true, plan, gdef, classes)
                else {
                    continue;
                };
                let Ok(bi) = sub.lig_coverage.binary_search(&seg[base_idx].id.0) else {
                    continue;
                };
                let Some(comps) = sub.ligatures.get(bi) else {
                    continue;
                };
                let effective = component_of(&seg[base_idx], &seg[pos], state);
                let Some(Some(base_anchor)) = comps
                    .get(effective)
                    .and_then(|row| row.get(mark_rec.class as usize))
                else {
                    continue;
                };
                align_mark(
                    seg,
                    lo,
                    pos,
                    base_idx,
                    *base_anchor,
                    mark_anchor,
                    state,
                    scale,
                );
                return Some(AppliedG { next: pos + 1 });
            }
            None
        }
        GposKind::MarkMark(subs) => {
            let gid = seg[pos].id.0;
            for sub in subs {
                let Ok(mi) = sub.mark1_coverage.binary_search(&gid) else {
                    continue;
                };
                let Some(mark_rec) = sub.marks.get(mi) else {
                    continue;
                };
                let Some(mark_anchor) = mark_rec.anchor else {
                    continue;
                };
                // Preceding glyph (flag-filtered) must be a
                // covered mark2 — spec applies precisely then.
                let Some(base_idx) = find_base(
                    seg,
                    pos,
                    lo,
                    &sub.mark2_coverage,
                    false,
                    plan,
                    gdef,
                    classes,
                ) else {
                    continue;
                };
                let Ok(bi) = sub.mark2_coverage.binary_search(&seg[base_idx].id.0) else {
                    continue;
                };
                // Marks of different ligature components do not
                // stack.
                let owner = seg[lo..base_idx].iter().rposition(|item| {
                    super::gsub::glyph_classes(classes, gdef, item.id.0).0 != Some(GlyphClass::Mark)
                });
                if let Some(owner) = owner.map(|index| &seg[lo + index])
                    && component_of(owner, &seg[pos], state)
                        != component_of(owner, &seg[base_idx], state)
                {
                    continue;
                }
                let Some(Some(base_anchor)) = sub
                    .mark2s
                    .get(bi)
                    .and_then(|row| row.get(mark_rec.class as usize))
                else {
                    continue;
                };
                align_mark(
                    seg,
                    lo,
                    pos,
                    base_idx,
                    *base_anchor,
                    mark_anchor,
                    state,
                    scale,
                );
                return Some(AppliedG { next: pos + 1 });
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::gsub::tests::{build_gsub, item};
    use super::super::opentype::ExecutionBudget;
    use super::*;

    pub(super) fn u16s_bytes(vals: &[u16]) -> Vec<u8> {
        vals.iter().flat_map(|v| v.to_be_bytes()).collect()
    }

    pub(super) fn coverage_fmt1(glyphs: &[u16]) -> Vec<u8> {
        let mut v = vec![1u16, glyphs.len() as u16];
        v.extend_from_slice(glyphs);
        u16s_bytes(&v)
    }

    fn record_bytes(format: u16, values: &[i16]) -> Vec<u8> {
        assert_eq!(values.len(), format.count_ones() as usize);
        u16s_bytes(&values.iter().map(|&v| v as u16).collect::<Vec<_>>())
    }

    pub(super) fn single_shared(glyphs: &[u16], format: u16, values: &[i16]) -> Vec<u8> {
        let rec = record_bytes(format, values);
        let cov_off = (6 + rec.len()) as u16;
        let mut v = u16s_bytes(&[1, cov_off, format]);
        v.extend(rec);
        v.extend(coverage_fmt1(glyphs));
        v
    }

    fn single_per_glyph(glyphs: &[u16], format: u16, records: &[Vec<i16>]) -> Vec<u8> {
        let rec_size = format.count_ones() as usize * 2;
        let cov_off = (8 + records.len() * rec_size) as u16;
        let mut v = u16s_bytes(&[2, cov_off, format, glyphs.len() as u16]);
        for r in records {
            v.extend(record_bytes(format, r));
        }
        v.extend(coverage_fmt1(glyphs));
        v
    }

    fn class_def_fmt2(ranges: &[(u16, u16, u16)]) -> Vec<u8> {
        let mut v = vec![2u16, ranges.len() as u16];
        for &(s, e, c) in ranges {
            v.extend([s, e, c]);
        }
        u16s_bytes(&v)
    }

    #[allow(clippy::type_complexity)] // synthetic table builder
    fn pair_fmt1(
        firsts: &[u16],
        sets: &[Vec<(u16, Vec<i16>, Vec<i16>)>],
        fmt1: u16,
        fmt2: u16,
    ) -> Vec<u8> {
        // header(10) + setOffsets(2*n) | coverage | pairSets
        let header_len = 10 + firsts.len() * 2;
        let cov = coverage_fmt1(firsts);
        let mut v: Vec<u8> = u16s_bytes(&[1, header_len as u16, fmt1, fmt2, firsts.len() as u16]);
        let mut cur = header_len + cov.len();
        let mut body: Vec<u8> = Vec::new();
        for set in sets {
            v.extend((cur as u16).to_be_bytes());
            let mut sb = vec![set.len() as u16];
            for &(second, ref v1, ref v2) in set {
                let mut rec = vec![second];
                rec.extend(v1.iter().map(|&x| x as u16));
                rec.extend(v2.iter().map(|&x| x as u16));
                sb.extend(rec);
            }
            let bytes = u16s_bytes(&sb);
            cur += bytes.len();
            body.extend(bytes);
        }
        v.extend(cov);
        v.extend(body);
        v
    }

    #[allow(clippy::type_complexity, clippy::too_many_arguments)] // synthetic table builder
    fn pair_fmt2(
        coverage: &[u16],
        c1: &[(u16, u16, u16)],
        c2: &[(u16, u16, u16)],
        count1: u16,
        count2: u16,
        records: &[Vec<i16>],
        fmt1: u16,
        fmt2: u16,
    ) -> Vec<u8> {
        // header(16): fmt, covOff, c1Off, c2Off, count1, count2
        let rec_size = (fmt1.count_ones() + fmt2.count_ones()) as usize * 2;
        let header_len = 16 + records.len() * rec_size;
        let cov = coverage_fmt1(coverage);
        let cd1 = class_def_fmt2(c1);
        let cd2 = class_def_fmt2(c2);
        let cov_off = header_len as u16;
        let c1_off = (header_len + cov.len()) as u16;
        let c2_off = (header_len + cov.len() + cd1.len()) as u16;
        let mut v = u16s_bytes(&[2, cov_off, fmt1, fmt2, c1_off, c2_off, count1, count2]);
        for rec in records {
            v.extend(record_bytes(fmt1, &rec[..fmt1.count_ones() as usize]));
            v.extend(record_bytes(fmt2, &rec[fmt1.count_ones() as usize..]));
        }
        v.extend(cov);
        v.extend(cd1);
        v.extend(cd2);
        v
    }

    fn program_for(data: &[u8]) -> GposProgram {
        let table = LayoutTable::parse(data).unwrap();
        let mut program = GposProgram::default();
        for id in table.all_feature_lookups(b"test").unwrap() {
            let info = table.lookup(id).unwrap();
            let plan = plan_for_lookup(&table, id, &info, false).unwrap();
            program.by_id.insert(id, program.plans.len());
            program.plans.push(plan);
        }
        program
    }

    fn exec(seg: &mut [GlyphItem], program: &GposProgram, scale: f32) -> ExecState {
        let mut state = ExecState::new(ExecutionBudget::default(), seg.len());
        state.reset_paragraph(seg);
        apply_gpos_program(seg, 0, seg.len(), program, &mut state, scale, None, true);
        finish_positions(seg, 0, seg.len(), &mut state, None, true);
        state
    }

    #[test]
    fn single_shared_adjusts_placement_and_advance() {
        // format xPlacement|xAdvance (0x0005): xPla=5, xAdv=20.
        let data = build_gsub(&[(1, 0, single_shared(&[10], 0x0005, &[5, 20]))]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(11, 1)];
        seg[0].advance = 100.0;
        exec(&mut seg, &program, 2.0);
        assert_eq!(seg[0].x_offset, 10.0);
        assert_eq!(seg[0].advance, 140.0);
        assert_eq!(seg[1].x_offset, 0.0);
    }

    #[test]
    fn single_per_glyph_and_device_skip() {
        // fmt2 with xAdvance|yAdvance|xAdvDevice (0x004C):
        // record = [xAdv, yAdv, deviceOff ignored].
        let data = build_gsub(&[(
            1,
            0,
            single_per_glyph(&[10, 11], 0x004C, &[vec![7, 3, 999], vec![-2, 0, 888]]),
        )]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(11, 1)];
        for it in &mut seg {
            it.advance = 50.0;
        }
        exec(&mut seg, &program, 1.0);
        assert_eq!(seg[0].advance, 57.0);
        assert_eq!(seg[0].y_advance, 3.0);
        assert_eq!(seg[1].advance, 48.0);
    }

    #[test]
    fn pair_fmt1_applies_both_records() {
        // Pair (10,11): v1 xAdvance=-100, v2 xPlacement=4.
        let data = build_gsub(&[(
            2,
            0,
            pair_fmt1(&[10], &[vec![(11, vec![-100], vec![4])]], 0x0004, 0x0001),
        )]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(11, 1), item(10, 2)];
        for it in &mut seg {
            it.advance = 200.0;
        }
        exec(&mut seg, &program, 0.5);
        assert_eq!(seg[0].advance, 150.0);
        assert_eq!(seg[1].x_offset, 2.0);
        assert_eq!(seg[2].advance, 200.0);
    }

    #[test]
    fn pair_fmt2_class_records() {
        // classes: 10->1, 11->2 ; record[1][2] xAdvance=-40.
        let mut records: Vec<Vec<i16>> = vec![vec![0, 0]; 9];
        records[5] = vec![-40, 0]; // class1=1, class2=2, stride 3
        let data = build_gsub(&[(
            2,
            0,
            pair_fmt2(
                &[10],
                &[(10, 10, 1)],
                &[(11, 11, 2)],
                3,
                3,
                &records,
                0x0004,
                0x0004,
            ),
        )]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(11, 1)];
        for it in &mut seg {
            it.advance = 100.0;
        }
        exec(&mut seg, &program, 1.0);
        assert_eq!(seg[0].advance, 60.0);
    }

    #[test]
    fn extension_pair_dispatches() {
        let inner = pair_fmt1(&[10], &[vec![(11, vec![-30], vec![])]], 0x0004, 0x0000);
        let mut ext: Vec<u8> = Vec::new();
        ext.extend(1u16.to_be_bytes());
        ext.extend(2u16.to_be_bytes());
        ext.extend(8u32.to_be_bytes());
        ext.extend(inner);
        let data = build_gsub(&[(9, 0, ext)]);
        let program = program_for(&data);
        assert!(matches!(program.plans[0].kind, GposKind::Pair(_)));
        let mut seg = vec![item(10, 0), item(11, 1)];
        for it in &mut seg {
            it.advance = 100.0;
        }
        exec(&mut seg, &program, 1.0);
        assert_eq!(seg[0].advance, 70.0);
    }

    #[test]
    fn malformed_value_format_rejected() {
        // Reserved bits set in ValueFormat -> lookup dropped.
        // (Built raw: record_bytes would assert on popcount.)
        let mut sub = u16s_bytes(&[1, 10, 0xFF05, 5, 20]);
        sub.extend(coverage_fmt1(&[10]));
        let data = build_gsub(&[(1, 0, sub)]);
        let table = LayoutTable::parse(&data).unwrap();
        let info = table.lookup(0).unwrap();
        assert!(plan_for_lookup(&table, 0, &info, false).is_none());
    }
    #[test]
    fn contextual_gpos_nested_single_adjusts() {
        use super::super::gsub::tests::context_fmt3;
        // Context [10,11] -> nested SinglePos (11: xAdvance -20).
        let data = build_gsub(&[
            (7, 0, context_fmt3(&[vec![10], vec![11]], &[(1, 1)])),
            (1, 0, single_shared(&[11], 0x0004, &[-20])),
        ]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(11, 1), item(11, 2)];
        for it in &mut seg {
            it.advance = 100.0;
        }
        exec(&mut seg, &program, 1.0);
        // seg[1]: nested application (-20) + top-level scan of
        // lookup1 in LookupList order (-20) = 60. seg[2]: no
        // context match (needs leading 10), top-level only = 80.
        assert_eq!(seg[1].advance, 60.0);
        assert_eq!(seg[2].advance, 80.0);
    }

    #[test]
    fn chained_gpos_requires_context() {
        use super::super::gsub::tests::chained_fmt1;
        let data = build_gsub(&[
            (8, 0, chained_fmt1(10, &[9], &[], &[11], &[(0, 1)])),
            (1, 0, single_shared(&[10], 0x0001, &[3])),
        ]);
        let program = program_for(&data);
        let mut seg = vec![
            item(9, 0),
            item(10, 1),
            item(11, 2),
            item(10, 3),
            item(11, 4),
        ];
        exec(&mut seg, &program, 1.0);
        // seg[1]: nested (+3) + top-level SinglePos scan (+3).
        assert_eq!(seg[1].x_offset, 6.0);
        assert_eq!(seg[3].x_offset, 3.0, "trailing SinglePos scan also applies");
    }

    #[test]
    fn extension_contextual_dispatches() {
        use super::super::gsub::tests::context_fmt3;
        let inner = context_fmt3(&[vec![10]], &[(0, 1)]);
        let mut ext: Vec<u8> = Vec::new();
        ext.extend(1u16.to_be_bytes());
        ext.extend(7u16.to_be_bytes());
        ext.extend(8u32.to_be_bytes());
        ext.extend(inner);
        let data = build_gsub(&[(9, 0, ext), (1, 0, single_shared(&[10], 0x0004, &[25]))]);
        let program = program_for(&data);
        assert!(matches!(program.plans[0].kind, GposKind::Context(_)));
        let mut seg = vec![item(10, 0)];
        seg[0].advance = 100.0;
        exec(&mut seg, &program, 1.0);
        // Nested single applied once via context, then the
        // top-level SinglePos lookup applies again in order.
        assert_eq!(seg[0].advance, 150.0);
    }
}

#[cfg(test)]
mod mark_tests {
    use super::super::gsub::tests::{build_gsub, item};
    use super::super::opentype::ExecutionBudget;
    use super::tests::{coverage_fmt1, u16s_bytes};
    use super::*;

    fn anchor_bytes(x: i16, y: i16) -> Vec<u8> {
        let mut v = vec![1u16];
        v.push(x as u16);
        v.push(y as u16);
        v.iter().flat_map(|w| w.to_be_bytes()).collect()
    }

    fn opt_anchor_bytes(a: Option<(i16, i16)>) -> Vec<u8> {
        match a {
            Some((x, y)) => anchor_bytes(x, y),
            None => Vec::new(),
        }
    }

    /// MarkArray section: count, records(class, anchorOff rel), anchors.
    fn mark_array(marks: &[(u16, Option<(i16, i16)>)]) -> Vec<u8> {
        let header = 2 + marks.len() * 4;
        let mut v: Vec<u8> = (marks.len() as u16).to_be_bytes().to_vec();
        let mut body: Vec<u8> = Vec::new();
        let mut cur = header;
        for &(class, anchor) in marks {
            v.extend(class.to_be_bytes());
            let off = if anchor.is_some() { cur } else { 0 };
            v.extend((off as u16).to_be_bytes());
            let bytes = opt_anchor_bytes(anchor);
            cur += bytes.len();
            body.extend(bytes);
        }
        v.extend(body);
        v
    }

    /// BaseArray, Mark2Array or LigatureAttach: count, inline
    /// rows of anchor offsets, anchors.
    fn anchor_rows(rows: &[Vec<Option<(i16, i16)>>]) -> Vec<u8> {
        let cells = || rows.iter().flatten().copied();
        let mut at = 2 + cells().count() * 2;
        let mut v: Vec<u8> = (rows.len() as u16).to_be_bytes().to_vec();
        for anchor in cells() {
            let offset = if anchor.is_some() { at } else { 0 };
            v.extend((offset as u16).to_be_bytes());
            at += opt_anchor_bytes(anchor).len();
        }
        v.extend(cells().flat_map(opt_anchor_bytes));
        v
    }

    fn markbase_sub(
        mark_cov: &[u16],
        base_cov: &[u16],
        marks: &[(u16, Option<(i16, i16)>)],
        bases: &[Vec<Option<(i16, i16)>>],
    ) -> Vec<u8> {
        let header_len = 12;
        let mc = coverage_fmt1(mark_cov);
        let bc = coverage_fmt1(base_cov);
        let ma = mark_array(marks);
        let ba = anchor_rows(bases);
        let mut v = u16s_bytes(&[
            1,
            header_len as u16,
            (header_len + mc.len()) as u16,
            marks.iter().map(|m| m.0).max().unwrap_or(0) + 1,
            (header_len + mc.len() + bc.len()) as u16,
            (header_len + mc.len() + bc.len() + ma.len()) as u16,
        ]);
        v.extend(mc);
        v.extend(bc);
        v.extend(ma);
        v.extend(ba);
        v
    }

    #[allow(clippy::type_complexity)] // synthetic table builder
    fn marklig_sub(
        mark_cov: &[u16],
        lig_cov: &[u16],
        marks: &[(u16, Option<(i16, i16)>)],
        ligatures: &[Vec<Vec<Option<(i16, i16)>>>],
    ) -> Vec<u8> {
        // LigatureArray section.
        let mut lig_array: Vec<u8> = (ligatures.len() as u16).to_be_bytes().to_vec();
        let mut lig_body: Vec<u8> = Vec::new();
        let mut cur = 2 + ligatures.len() * 2;
        for comps in ligatures {
            lig_array.extend((cur as u16).to_be_bytes());
            let attach = anchor_rows(comps);
            cur += attach.len();
            lig_body.extend(attach);
        }
        lig_array.extend(lig_body);
        let header_len = 12;
        let mc = coverage_fmt1(mark_cov);
        let lc = coverage_fmt1(lig_cov);
        let ma = mark_array(marks);
        let class_count = marks.iter().map(|m| m.0).max().unwrap_or(0) + 1;
        let mut v = u16s_bytes(&[
            1,
            header_len as u16,
            (header_len + mc.len()) as u16,
            class_count,
            (header_len + mc.len() + lc.len()) as u16,
            (header_len + mc.len() + lc.len() + ma.len()) as u16,
        ]);
        v.extend(mc);
        v.extend(lc);
        v.extend(ma);
        v.extend(lig_array);
        v
    }

    fn program_for(data: &[u8]) -> GposProgram {
        let table = LayoutTable::parse(data).unwrap();
        let mut program = GposProgram::default();
        for id in table.all_feature_lookups(b"test").unwrap() {
            let info = table.lookup(id).unwrap();
            let plan = plan_for_lookup(&table, id, &info, false).unwrap();
            program.by_id.insert(id, program.plans.len());
            program.plans.push(plan);
        }
        program
    }

    fn exec(seg: &mut [GlyphItem], program: &GposProgram, scale: f32) -> ExecState {
        let mut state = ExecState::new(ExecutionBudget::default(), seg.len());
        state.reset_paragraph(seg);
        apply_gpos_program(seg, 0, seg.len(), program, &mut state, scale, None, true);
        finish_positions(seg, 0, seg.len(), &mut state, None, true);
        state
    }

    #[test]
    fn markbase_aligns_mark_anchor_to_base() {
        let data = build_gsub(&[(
            4,
            0,
            markbase_sub(
                &[30],
                &[10],
                &[(0, Some((10, 20)))],
                &[vec![Some((50, 80))]],
            ),
        )]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(30, 1)];
        seg[0].advance = 100.0;
        seg[1].advance = 0.0;
        exec(&mut seg, &program, 1.0);
        assert_eq!(seg[1].x_offset, -60.0);
        assert_eq!(seg[1].y_offset, 60.0);
        assert_eq!(seg[0].x_offset, 0.0);
    }

    #[test]
    fn marks_follow_a_letter_that_moves_later() {
        let mark = markbase_sub(
            &[30],
            &[10],
            &[(0, Some((10, 20)))],
            &[vec![Some((50, 80))]],
        );
        // Placement (7, 3) and advance -20 on the letter.
        let shift = super::tests::single_shared(&[10], 0x0007, &[7, 3, -20]);
        let program = program_for(&build_gsub(&[(4, 0, mark), (1, 0, shift)]));
        for rtl in [false, true] {
            let mut seg = vec![item(10, 0), item(30, 1)];
            seg[0].advance = 100.0;
            seg[1].advance = 0.0;
            let mut state = ExecState::new(ExecutionBudget::default(), 2);
            state.reset_paragraph(&seg);
            state.rtl = rtl;
            apply_gpos_program(&mut seg, 0, 2, &program, &mut state, 1.0, None, true);
            finish_positions(&mut seg, 0, 2, &mut state, None, true);
            // Relative to the mark's own pen, which is after the
            // letter, or at its start from right to left.
            let pen = if rtl { 0.0 } else { 80.0 };
            assert_eq!(seg[1].x_offset, 40.0 + 7.0 - pen, "rtl {rtl}");
            assert_eq!(seg[1].y_offset, 60.0 + 3.0);
        }
    }

    #[test]
    fn marklig_uses_recorded_component_anchor() {
        let data = build_gsub(&[(
            5,
            0,
            marklig_sub(
                &[30],
                &[40],
                &[(0, Some((10, 20)))],
                &[vec![vec![Some((10, 10))], vec![Some((44, 70))]]],
            ),
        )]);
        let program = program_for(&data);
        let mut seg = vec![item(40, 0), item(30, 2)];
        seg[0].advance = 120.0;
        seg[0].byte_end = 2;
        seg[0].components = 2;
        seg[1].advance = 0.0;
        let mut state = ExecState::new(ExecutionBudget::default(), 2);
        state.reset_paragraph(&seg);
        state.ligature_parts.insert(
            seg[0].uid,
            std::sync::Arc::from([(0usize, 1usize), (1, 2)].as_slice()),
        );
        apply_gpos_program(&mut seg, 0, 2, &program, &mut state, 1.0, None, true);
        finish_positions(&mut seg, 0, 2, &mut state, None, true);
        assert_eq!(seg[1].x_offset, (44.0 - 10.0) - 120.0);
        assert_eq!(seg[1].y_offset, 50.0);
    }

    #[test]
    fn markmark_chains_off_previous_mark() {
        let data = build_gsub(&[(
            6,
            0,
            markbase_sub(&[31], &[30], &[(0, Some((5, 5)))], &[vec![Some((20, 30))]]),
        )]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(30, 1), item(31, 2)];
        seg[0].advance = 100.0;
        seg[1].advance = 0.0;
        seg[2].advance = 0.0;
        exec(&mut seg, &program, 1.0);
        assert_eq!(seg[2].x_offset, 15.0);
        assert_eq!(seg[2].y_offset, 25.0);
    }
    #[allow(clippy::type_complexity)] // synthetic table builder
    fn cursive_sub(
        coverage: &[u16],
        records: &[(Option<(i16, i16)>, Option<(i16, i16)>)],
    ) -> Vec<u8> {
        // header(6) + records(4 each) | coverage | anchors(entry0,exit0,...)
        let header_len = 6 + records.len() * 4;
        let cov = coverage_fmt1(coverage);
        let cov_off = header_len as u16;
        let mut anchors_base = header_len + cov.len();
        let mut v: Vec<u8> = u16s_bytes(&[1, cov_off, records.len() as u16]);
        let mut body: Vec<u8> = Vec::new();
        for &(entry, exit) in records {
            let e_off = if entry.is_some() { anchors_base } else { 0 };
            if let Some((x, y)) = entry {
                let b = anchor_bytes(x, y);
                anchors_base += b.len();
                body.extend(b);
            }
            let x_off = if exit.is_some() { anchors_base } else { 0 };
            if let Some((x, y)) = exit {
                let b = anchor_bytes(x, y);
                anchors_base += b.len();
                body.extend(b);
            }
            v.extend((e_off as u16).to_be_bytes());
            v.extend((x_off as u16).to_be_bytes());
        }
        v.extend(cov);
        v.extend(body);
        v
    }

    #[test]
    fn cursive_ltr_aligns_entry_to_exit() {
        // glyph10 exit(100,10); glyph11 entry(20,5): the entry
        // of 11 lands on the exit of 10.
        let data = build_gsub(&[(
            3,
            0,
            cursive_sub(&[10, 11], &[(None, Some((100, 10))), (Some((20, 5)), None)]),
        )]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(11, 1)];
        seg[0].advance = 100.0;
        seg[1].advance = 80.0;
        exec(&mut seg, &program, 1.0);
        assert_eq!(seg[0].advance, 100.0);
        assert_eq!((seg[1].advance, seg[1].x_offset), (60.0, -20.0));
        assert_eq!(seg[1].y_offset, 5.0);
        assert_eq!(seg[0].y_offset, 0.0);
    }

    #[test]
    fn cursive_words_descend_to_the_last_letter() {
        // Right to left, each letter starts 10 above the end of
        // the next one, and the last one is on the baseline.
        let both = (Some((60, 0)), Some((0, 10)));
        let data = build_gsub(&[(3, 0x0001, cursive_sub(&[10], &[both]))]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(10, 1), item(10, 2)];
        for glyph in &mut seg {
            glyph.advance = 70.0;
        }
        let mut state = ExecState::new(ExecutionBudget::default(), 3);
        state.reset_paragraph(&seg);
        state.rtl = true;
        apply_gpos_program(&mut seg, 0, 3, &program, &mut state, 1.0, None, true);
        finish_positions(&mut seg, 0, 3, &mut state, None, true);
        let placed: Vec<_> = seg.iter().map(|g| (g.advance, g.y_offset)).collect();
        assert_eq!(placed, [(70.0, -20.0), (60.0, -10.0), (60.0, 0.0)]);
    }

    #[test]
    fn cursive_rtl_flag_adjusts_first_glyph() {
        // Same anchors, RIGHT_TO_LEFT flag: first glyph y moves
        // to align its exit with second's entry; x advance rule
        // is unchanged (line direction).
        let data = build_gsub(&[(
            3,
            0x0001,
            cursive_sub(&[10, 11], &[(None, Some((100, 10))), (Some((20, 5)), None)]),
        )]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(11, 1)];
        seg[0].advance = 100.0;
        seg[1].advance = 80.0;
        exec(&mut seg, &program, 1.0);
        assert_eq!(seg[0].advance, 100.0);
        assert_eq!((seg[1].advance, seg[1].x_offset), (60.0, -20.0));
        assert_eq!(seg[0].y_offset, -5.0);
        assert_eq!(seg[1].y_offset, 0.0);
    }
}
