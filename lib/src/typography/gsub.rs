//! Generalized GSUB execution (KTE.3B).
//!
//! Parses selected GSUB lookups into owned, validated plans
//! (KTE.3A `LayoutTable` infrastructure) and applies them
//! to transient shaping ranges over the authoritative
//! `GlyphItem` stream — no second glyph-stream authority.
//! Every lookup is fully validated at program-build time;
//! execution either applies a validated plan or leaves the
//! stream untouched (no partial mutations). Budgets come
//! from KTE.3A `ExecutionBudget`/`LookupGuard`, shared
//! across a whole paragraph (never reset per lookup).

use std::collections::HashMap;
use std::sync::Arc;

use super::GlyphId;
use super::kerning::Reader;
use super::opentype::{
    BudgetError, ExecutionBudget, GdefTable, GlyphClass, LayoutTable, LookupFlags, LookupGuard,
    coverage_glyphs,
};

/// Glyph item in the transient shaping stream (single
/// authoritative storage shared with final layout runs).
#[derive(Debug, Clone, Copy)]
pub(crate) struct GlyphItem {
    pub id: GlyphId,
    pub font_id: super::FontId,
    pub character: char,
    pub byte_index: usize,
    pub byte_end: usize,
    pub advance: f32,
    /// Ligature component count when this item was produced
    /// by ligature substitution (0 = not a ligature product);
    /// consumed by future mark-to-ligature positioning.
    pub components: u16,
    /// GPOS placement offsets in px (KTE.3C): x right,
    /// y up-positive (compose subtracts from baseline).
    pub x_offset: f32,
    pub y_offset: f32,
    /// GPOS yAdvance accumulated on this glyph (px, up+).
    pub y_advance: f32,
    /// Stable identity within one layout call (KTE.3B-H
    /// exact contextual remapping): survives substitutions
    /// that keep the item, never reused after removal.
    pub uid: u32,
}

/// Default-on GSUB features (KTE.3B policy): required-for-
/// correct-rendering features only. Stylistic/contextual
/// alternates (salt, aalt, titl, ...) are never executed
/// implicitly.
pub(crate) const ENABLED_FEATURES: &[&[u8; 4]] = &[
    b"abvm", b"blwm", b"ccmp", b"clig", b"dist", b"liga", b"locl", b"rclt",
];

/// Ordered Devanagari GSUB stages from the registered OpenType
/// shaping sequence. Syllable analysis and the intervening glyph
/// reordering are still required for complete Indic shaping.
const DEVANAGARI_GSUB_STAGES: &[&[u8; 4]] = &[
    b"ccmp", b"locl", b"nukt", b"akhn", b"rphf", b"rkrf", b"blwf", b"half", b"vatu", b"cjct",
    b"pres", b"abvs", b"blws", b"psts", b"haln", b"calt",
];

fn devanagari_gsub_stage(tag: &[u8; 4]) -> Option<u8> {
    DEVANAGARI_GSUB_STAGES
        .iter()
        .position(|stage| *stage == tag)
        .and_then(|stage| u8::try_from(stage).ok())
}

/// Paragraph-scoped execution state (aggregate budget).
pub(crate) struct ExecState {
    pub guard: LookupGuard,
    /// Current total output glyph count across the paragraph.
    pub output_glyphs: usize,
    /// Effective output cap for the current paragraph:
    /// min(budget ceiling, input-relative bound).
    output_cap: usize,
    /// Glyph-count limit of the current run's font.
    pub glyph_count: u16,
    next_uid: u32,
    /// Ligature component byte spans by item uid (KTE.3C
    /// mark-to-ligature contract), paragraph-scoped.
    pub ligature_parts: std::collections::HashMap<u32, std::sync::Arc<[(usize, usize)]>>,
    budget: ExecutionBudget,
}

impl ExecState {
    pub(crate) fn new(budget: ExecutionBudget, initial_glyphs: usize) -> Self {
        Self {
            guard: LookupGuard::new(budget),
            output_glyphs: initial_glyphs,
            output_cap: budget.max_output_glyphs,
            glyph_count: u16::MAX,
            next_uid: 0,
            ligature_parts: std::collections::HashMap::new(),
            budget,
        }
    }

    /// Reset per-paragraph counters: input-relative output
    /// cap = min(ceiling, max(4 * input, 65536)) and uid
    /// allocator seeded above all existing item uids.
    pub(crate) fn reset_paragraph(&mut self, paragraph: &[GlyphItem]) {
        self.output_glyphs = paragraph.len();
        let relative = (paragraph.len() * 4).max(65536);
        self.output_cap = self
            .budget
            .max_output_glyphs
            .min(relative.max(paragraph.len()));
        self.next_uid = paragraph
            .iter()
            .map(|i| i.uid)
            .max()
            .map(|m| m.saturating_add(1))
            .unwrap_or(0);
        self.ligature_parts.clear();
    }

    fn fresh_uid(&mut self) -> Result<u32, BudgetError> {
        let uid = self.next_uid;
        self.next_uid = self
            .next_uid
            .checked_add(1)
            .ok_or(BudgetError::OperationsExceeded)?;
        Ok(uid)
    }

    fn grow(&mut self, delta: i64) -> Result<(), BudgetError> {
        let next = (self.output_glyphs as i64 + delta).max(0) as usize;
        if next > self.output_cap {
            return Err(BudgetError::OperationsExceeded);
        }
        self.output_glyphs = next;
        Ok(())
    }
}

/// Owned, validated single-substitution plan.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SingleSub {
    /// coverage glyphs + constant delta (mod 65536).
    Delta { coverage: Vec<u16>, delta: i16 },
    /// coverage glyphs + explicit substitutes per index.
    Map {
        coverage: Vec<u16>,
        substitutes: Vec<u16>,
    },
}

impl SingleSub {
    fn apply(&self, gid: u16) -> Option<u16> {
        match self {
            Self::Delta { coverage, delta } => {
                if coverage.binary_search(&gid).is_ok() {
                    Some(gid.wrapping_add(*delta as u16))
                } else {
                    None
                }
            }
            Self::Map {
                coverage,
                substitutes,
            } => {
                let idx = coverage.binary_search(&gid).ok()?;
                substitutes.get(idx).copied()
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PlanKind {
    Single(Vec<SingleSub>),
    Multiple(Vec<MultipleSub>),
    Alternate(Vec<AlternateSub>),
    Ligature(Vec<LigatureSub>),
    Context(Vec<ContextSub>),
    Chained(Vec<ChainedSub>),
    Reverse(Vec<ReverseSub>),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MultipleSub {
    pub coverage: Vec<u16>,
    /// Replacement sequences indexed by coverage index.
    pub sequences: Vec<Vec<u16>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AlternateSub {
    pub coverage: Vec<u16>,
    /// Alternate sets indexed by coverage index.
    pub sets: Vec<Vec<u16>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LigatureSub {
    pub coverage: Vec<u16>,
    /// Ligature entries per coverage index (table order,
    /// longest-first enforced at parse for compatibility).
    pub sets: Vec<Vec<LigatureEntry>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LigatureEntry {
    /// Full component sequence including the first glyph.
    pub components: Vec<u16>,
    pub glyph: u16,
}

/// One position matcher in a contextual/chained rule.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PosMatcher {
    Glyph(u16),
    Class(u16),
    Coverage(Vec<u16>),
}

impl PosMatcher {
    #[allow(dead_code)] // contextual matching lands in KTE.3B.4
    fn matches(&self, gid: u16, classes: &ClassPlan) -> bool {
        match self {
            Self::Glyph(g) => *g == gid,
            Self::Class(c) => classes.class_of(gid) == *c,
            Self::Coverage(list) => list.binary_search(&gid).is_ok(),
        }
    }
}

/// Owned ClassDef plan (formats 1/2).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ClassPlan {
    Format1 { start: u16, classes: Vec<u16> },
    Format2 { ranges: Vec<(u16, u16, u16)> },
}

impl ClassPlan {
    #[allow(dead_code)] // contextual matching lands in KTE.3B.4
    pub(crate) fn class_of(&self, gid: u16) -> u16 {
        match self {
            Self::Format1 { start, classes } => match gid.checked_sub(*start) {
                Some(i) => classes.get(i as usize).copied().unwrap_or(0),
                None => 0,
            },
            Self::Format2 { ranges } => {
                let (mut lo, mut hi) = (0usize, ranges.len());
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let (s, e, c) = ranges[mid];
                    if gid < s {
                        hi = mid;
                    } else if gid > e {
                        lo = mid + 1;
                    } else {
                        return c;
                    }
                }
                0
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SeqAction {
    pub sequence_index: u16,
    pub lookup_id: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ContextRule {
    /// Matchers for every input position (incl. first).
    pub input: Vec<PosMatcher>,
    pub records: Vec<SeqAction>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ContextSub {
    /// Format 1: rules grouped by coverage index (first glyph).
    GlyphRules {
        coverage: Vec<u16>,
        rule_sets: Vec<Vec<ContextRule>>,
    },
    /// Format 2: rules grouped by first-glyph class value.
    ClassRules {
        coverage: Vec<u16>,
        class_def: Box<ClassPlan>,
        rule_sets: Vec<Vec<ContextRule>>,
    },
    /// Format 3: single coverage-based rule.
    CoverageRule(ContextRule),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ChainedRule {
    /// In stored order (closest to input first).
    pub backtrack: Vec<PosMatcher>,
    pub input: Vec<PosMatcher>,
    pub lookahead: Vec<PosMatcher>,
    pub records: Vec<SeqAction>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ChainedSub {
    GlyphRules {
        coverage: Vec<u16>,
        rule_sets: Vec<Vec<ChainedRule>>,
    },
    ClassRules {
        coverage: Vec<u16>,
        backtrack_def: Box<ClassPlan>,
        input_def: Box<ClassPlan>,
        lookahead_def: Box<ClassPlan>,
        rule_sets: Vec<Vec<ChainedRule>>,
    },
    CoverageRule(ChainedRule),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ReverseSub {
    pub coverage: Vec<u16>,
    pub substitutes: Vec<u16>,
    /// Closest-to-input first (spec order).
    pub backtrack_coverages: Vec<Vec<u16>>,
    pub lookahead_coverages: Vec<Vec<u16>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LookupPlan {
    pub id: u16,
    pub flags: LookupFlags,
    pub mark_filtering_set: Option<u16>,
    pub kind: PlanKind,
}

/// Parsed GSUB program for one (font, script tag): plans in
/// LookupList execution order plus id index for nesting.
#[derive(Debug, Clone, Default)]
pub(crate) struct GsubProgram {
    pub plans: Vec<LookupPlan>,
    by_id: HashMap<u16, usize>,
    joining_features: HashMap<u16, u8>,
}

impl GsubProgram {
    /// Retained heap estimate for this program's plans
    /// (vec capacities + headers + id-index estimate).
    /// Same accounting class as the layout-cache byte
    /// budget: logical retained bytes, not peak heap.
    pub(crate) fn retained_bytes(&self) -> usize {
        fn vb<T>(v: &Vec<T>) -> usize {
            std::mem::size_of::<Vec<T>>() + v.capacity() * std::mem::size_of::<T>()
        }
        fn matcher_bytes(m: &PosMatcher) -> usize {
            std::mem::size_of::<PosMatcher>()
                + match m {
                    PosMatcher::Coverage(list) => vb(list),
                    _ => 0,
                }
        }
        fn class_bytes(c: &ClassPlan) -> usize {
            match c {
                ClassPlan::Format1 { classes, .. } => vb(classes),
                ClassPlan::Format2 { ranges, .. } => vb(ranges),
            }
        }
        let mut total = vb(&self.plans) + self.by_id.len() * 48;
        for plan in &self.plans {
            total += std::mem::size_of::<LookupPlan>();
            match &plan.kind {
                PlanKind::Single(subs) => {
                    for sub in subs {
                        total += std::mem::size_of::<SingleSub>();
                        match sub {
                            SingleSub::Delta { coverage, .. } => total += vb(coverage),
                            SingleSub::Map {
                                coverage,
                                substitutes,
                            } => total += vb(coverage) + vb(substitutes),
                        }
                    }
                }
                PlanKind::Multiple(subs) => {
                    for sub in subs {
                        total += vb(&sub.coverage) + vb(&sub.sequences);
                        total += sub.sequences.iter().map(vb).sum::<usize>();
                    }
                }
                PlanKind::Alternate(subs) => {
                    for sub in subs {
                        total += vb(&sub.coverage) + vb(&sub.sets);
                        total += sub.sets.iter().map(vb).sum::<usize>();
                    }
                }
                PlanKind::Ligature(subs) => {
                    for sub in subs {
                        total += vb(&sub.coverage) + vb(&sub.sets);
                        for set in &sub.sets {
                            total += vb(set);
                            total += set
                                .iter()
                                .map(|e| std::mem::size_of::<LigatureEntry>() + vb(&e.components))
                                .sum::<usize>();
                        }
                    }
                }
                PlanKind::Context(subs) => {
                    for sub in subs {
                        let (cov, rules): (&Vec<u16>, Vec<&ContextRule>) = match sub {
                            ContextSub::GlyphRules {
                                coverage,
                                rule_sets,
                            } => (coverage, rule_sets.iter().flat_map(|s| s.iter()).collect()),
                            ContextSub::ClassRules {
                                coverage,
                                class_def,
                                rule_sets,
                            } => {
                                total += class_bytes(class_def);
                                (coverage, rule_sets.iter().flat_map(|s| s.iter()).collect())
                            }
                            ContextSub::CoverageRule(rule) => (&Vec::new(), vec![rule]),
                        };
                        total += vb(cov);
                        for r in rules {
                            total += vb(&r.input) + vb(&r.records);
                            total += r.input.iter().map(matcher_bytes).sum::<usize>();
                        }
                    }
                }
                PlanKind::Chained(subs) => {
                    for sub in subs {
                        let rules: Vec<&ChainedRule> = match sub {
                            ChainedSub::GlyphRules { rule_sets, .. } => {
                                rule_sets.iter().flat_map(|s| s.iter()).collect()
                            }
                            ChainedSub::ClassRules {
                                coverage: _,
                                backtrack_def,
                                input_def,
                                lookahead_def,
                                rule_sets,
                            } => {
                                total += class_bytes(backtrack_def)
                                    + class_bytes(input_def)
                                    + class_bytes(lookahead_def);
                                rule_sets.iter().flat_map(|s| s.iter()).collect()
                            }
                            ChainedSub::CoverageRule(rule) => vec![rule],
                        };
                        for r in rules {
                            total +=
                                vb(&r.backtrack) + vb(&r.input) + vb(&r.lookahead) + vb(&r.records);
                            total += r
                                .backtrack
                                .iter()
                                .chain(r.input.iter())
                                .chain(r.lookahead.iter())
                                .map(matcher_bytes)
                                .sum::<usize>();
                        }
                    }
                }
                PlanKind::Reverse(subs) => {
                    for sub in subs {
                        total += vb(&sub.coverage) + vb(&sub.substitutes);
                        total += sub.backtrack_coverages.iter().map(vb).sum::<usize>();
                        total += sub.lookahead_coverages.iter().map(vb).sum::<usize>();
                    }
                }
            }
        }
        total
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.plans.is_empty()
    }

    fn plan(&self, id: u16) -> Option<&LookupPlan> {
        self.by_id.get(&id).map(|&i| &self.plans[i])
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

fn coverage_vec(sub: &Reader<'_>, offset_at: usize) -> Option<Vec<u16>> {
    let cov = sub.offset16(offset_at)?;
    let glyphs = coverage_glyphs(&cov)?;
    Some(glyphs.iter().map(|g| g.0).collect())
}

/// Parse subtables of one lookup into a plan. `None` drops
/// the whole lookup (malformed or unsupported).
fn plan_for_lookup(
    table: &LayoutTable<'_>,
    id: u16,
    info: &super::opentype::LookupInfo,
    glyph_count: u16,
) -> Option<LookupPlan> {
    let kind = parse_kind(
        table,
        id,
        info.lookup_type,
        info.subtable_count,
        glyph_count,
    )?;
    Some(LookupPlan {
        id,
        flags: info.flags,
        mark_filtering_set: info.mark_filtering_set,
        kind,
    })
}

fn parse_kind(
    table: &LayoutTable<'_>,
    id: u16,
    lookup_type: u16,
    subtable_count: u16,
    glyph_count: u16,
) -> Option<PlanKind> {
    match lookup_type {
        1 => {
            let mut subs = Vec::new();
            for s in 0..subtable_count {
                let sub = table.subtable(id, s)?;
                let cov = coverage_vec(&sub, 2)?;
                subs.push(match sub.u16(0)? {
                    1 => SingleSub::Delta {
                        coverage: cov,
                        delta: sub.i16(4)?,
                    },
                    2 => {
                        let count = usize::from(sub.u16(4)?);
                        if count != cov.len() {
                            return None;
                        }
                        let mut substitutes = Vec::with_capacity(count);
                        for i in 0..count {
                            substitutes.push(sub.u16(6 + i * 2)?);
                        }
                        if substitutes.iter().any(|&g| g >= glyph_count) {
                            return None;
                        }
                        SingleSub::Map {
                            coverage: cov,
                            substitutes,
                        }
                    }
                    _ => return None,
                });
            }
            Some(PlanKind::Single(subs))
        }
        2 => {
            let mut subs = Vec::new();
            for s in 0..subtable_count {
                let sub = table.subtable(id, s)?;
                if sub.u16(0)? != 1 {
                    return None;
                }
                let cov = coverage_vec(&sub, 2)?;
                let seq_count = usize::from(sub.u16(4)?);
                if seq_count != cov.len() {
                    return None;
                }
                let mut sequences = Vec::with_capacity(seq_count);
                let mut total: usize = 0;
                for i in 0..seq_count {
                    let seq = sub.offset16(6 + i * 2)?;
                    let n = usize::from(seq.u16(0)?);
                    total += n;
                    if total > 65536 {
                        return None;
                    }
                    let mut glyphs = Vec::with_capacity(n);
                    for j in 0..n {
                        glyphs.push(seq.u16(2 + j * 2)?);
                    }
                    if glyphs.is_empty() || glyphs.iter().any(|&g| g >= glyph_count) {
                        return None;
                    }
                    sequences.push(glyphs);
                }
                subs.push(MultipleSub {
                    coverage: cov,
                    sequences,
                });
            }
            Some(PlanKind::Multiple(subs))
        }
        3 => {
            let mut subs = Vec::new();
            for s in 0..subtable_count {
                let sub = table.subtable(id, s)?;
                if sub.u16(0)? != 1 {
                    return None;
                }
                let cov = coverage_vec(&sub, 2)?;
                let set_count = usize::from(sub.u16(4)?);
                if set_count != cov.len() {
                    return None;
                }
                let mut sets = Vec::with_capacity(set_count);
                for i in 0..set_count {
                    let set = sub.offset16(6 + i * 2)?;
                    let n = usize::from(set.u16(0)?);
                    let mut glyphs = Vec::with_capacity(n);
                    for j in 0..n {
                        glyphs.push(set.u16(2 + j * 2)?);
                    }
                    if glyphs.iter().any(|&g| g >= glyph_count) {
                        return None;
                    }
                    sets.push(glyphs);
                }
                subs.push(AlternateSub {
                    coverage: cov,
                    sets,
                });
            }
            Some(PlanKind::Alternate(subs))
        }
        4 => {
            let mut subs = Vec::new();
            for s in 0..subtable_count {
                let sub = table.subtable(id, s)?;
                if sub.u16(0)? != 1 {
                    return None;
                }
                let cov = coverage_vec(&sub, 2)?;
                let set_count = usize::from(sub.u16(4)?);
                if set_count != cov.len() {
                    return None;
                }
                let mut sets: Vec<Vec<LigatureEntry>> = Vec::with_capacity(set_count);
                for (cov_idx, first) in cov.iter().enumerate() {
                    let set = sub.offset16(6 + cov_idx * 2)?;
                    let lig_count = usize::from(set.u16(0)?);
                    let mut entries = Vec::new();
                    for lig in 0..lig_count {
                        let rec = set.offset16(2 + lig * 2)?;
                        let glyph = rec.u16(0)?;
                        let components = usize::from(rec.u16(2)?);
                        if components == 0 {
                            return None;
                        }
                        let mut seq = vec![*first];
                        for c in 0..components - 1 {
                            seq.push(rec.u16(4 + c * 2)?);
                        }
                        if glyph >= glyph_count || seq.iter().any(|&g| g >= glyph_count) {
                            return None;
                        }
                        entries.push(LigatureEntry {
                            components: seq,
                            glyph,
                        });
                    }
                    entries.sort_by_key(|e| std::cmp::Reverse(e.components.len()));
                    sets.push(entries);
                }
                subs.push(LigatureSub {
                    coverage: cov,
                    sets,
                });
            }
            Some(PlanKind::Ligature(subs))
        }
        5 => {
            let subs: Vec<Reader<'_>> = (0..subtable_count)
                .map(|x| table.subtable(id, x))
                .collect::<Option<Vec<_>>>()?;
            Some(PlanKind::Context(parse_context_subs(&subs)?))
        }
        6 => {
            let subs: Vec<Reader<'_>> = (0..subtable_count)
                .map(|x| table.subtable(id, x))
                .collect::<Option<Vec<_>>>()?;
            Some(PlanKind::Chained(parse_chained_subs(&subs)?))
        }
        7 => {
            // Extension: inner type must be uniform; dispatch
            // through the same plan parser by rewriting type.
            let first = table.subtable(id, 0)?;
            if first.u16(0)? != 1 {
                return None;
            }
            let inner = first.u16(2)?;
            if inner == 7 || inner == 0 {
                return None;
            }
            // Parse each extension subtable under its inner type
            // by borrowing the resolved subtable readers.
            parse_extension_kind(table, id, inner, subtable_count, glyph_count)
        }
        8 => {
            let subs: Vec<Reader<'_>> = (0..subtable_count)
                .map(|x| table.subtable(id, x))
                .collect::<Option<Vec<_>>>()?;
            parse_reverse_subs(&subs)
        }
        _ => None,
    }
}

fn parse_extension_kind(
    table: &LayoutTable<'_>,
    id: u16,
    inner_type: u16,
    subtable_count: u16,
    glyph_count: u16,
) -> Option<PlanKind> {
    // Reuse per-type parsing by constructing the kind from
    // resolved subtable readers (same code paths as direct).
    let subs: Vec<Reader<'_>> = (0..subtable_count)
        .map(|s| {
            let raw = table.subtable(id, s)?;
            LayoutTable::extension_target(&raw, inner_type)
        })
        .collect::<Option<Vec<_>>>()?;
    match inner_type {
        1 => {
            let mut out = Vec::new();
            for sub in &subs {
                let cov = coverage_vec(sub, 2)?;
                out.push(match sub.u16(0)? {
                    1 => SingleSub::Delta {
                        coverage: cov,
                        delta: sub.i16(4)?,
                    },
                    2 => {
                        let count = usize::from(sub.u16(4)?);
                        if count != cov.len() {
                            return None;
                        }
                        let mut substitutes = Vec::with_capacity(count);
                        for i in 0..count {
                            substitutes.push(sub.u16(6 + i * 2)?);
                        }
                        if substitutes.iter().any(|&g| g >= glyph_count) {
                            return None;
                        }
                        SingleSub::Map {
                            coverage: cov,
                            substitutes,
                        }
                    }
                    _ => return None,
                });
            }
            Some(PlanKind::Single(out))
        }
        2 => {
            let mut out = Vec::new();
            for sub in &subs {
                if sub.u16(0)? != 1 {
                    return None;
                }
                let cov = coverage_vec(sub, 2)?;
                let seq_count = usize::from(sub.u16(4)?);
                if seq_count != cov.len() {
                    return None;
                }
                let mut sequences = Vec::with_capacity(seq_count);
                for i in 0..seq_count {
                    let seq = sub.offset16(6 + i * 2)?;
                    let n = usize::from(seq.u16(0)?);
                    let mut glyphs = Vec::with_capacity(n);
                    for j in 0..n {
                        glyphs.push(seq.u16(2 + j * 2)?);
                    }
                    if glyphs.is_empty() || glyphs.iter().any(|&g| g >= glyph_count) {
                        return None;
                    }
                    sequences.push(glyphs);
                }
                out.push(MultipleSub {
                    coverage: cov,
                    sequences,
                });
            }
            Some(PlanKind::Multiple(out))
        }
        3 => {
            let mut out = Vec::new();
            for sub in &subs {
                if sub.u16(0)? != 1 {
                    return None;
                }
                let cov = coverage_vec(sub, 2)?;
                let set_count = usize::from(sub.u16(4)?);
                if set_count != cov.len() {
                    return None;
                }
                let mut sets = Vec::with_capacity(set_count);
                for i in 0..set_count {
                    let set = sub.offset16(6 + i * 2)?;
                    let n = usize::from(set.u16(0)?);
                    let mut glyphs = Vec::with_capacity(n);
                    for j in 0..n {
                        glyphs.push(set.u16(2 + j * 2)?);
                    }
                    if glyphs.iter().any(|&g| g >= glyph_count) {
                        return None;
                    }
                    sets.push(glyphs);
                }
                out.push(AlternateSub {
                    coverage: cov,
                    sets,
                });
            }
            Some(PlanKind::Alternate(out))
        }
        4 => {
            let mut out = Vec::new();
            for sub in &subs {
                if sub.u16(0)? != 1 {
                    return None;
                }
                let cov = coverage_vec(sub, 2)?;
                let set_count = usize::from(sub.u16(4)?);
                if set_count != cov.len() {
                    return None;
                }
                let mut sets: Vec<Vec<LigatureEntry>> = Vec::with_capacity(set_count);
                for (cov_idx, first) in cov.iter().enumerate() {
                    let set = sub.offset16(6 + cov_idx * 2)?;
                    let lig_count = usize::from(set.u16(0)?);
                    let mut entries = Vec::new();
                    for lig in 0..lig_count {
                        let rec = set.offset16(2 + lig * 2)?;
                        let glyph = rec.u16(0)?;
                        let components = usize::from(rec.u16(2)?);
                        if components == 0 {
                            return None;
                        }
                        let mut seq = vec![*first];
                        for c in 0..components - 1 {
                            seq.push(rec.u16(4 + c * 2)?);
                        }
                        if glyph >= glyph_count || seq.iter().any(|&g| g >= glyph_count) {
                            return None;
                        }
                        entries.push(LigatureEntry {
                            components: seq,
                            glyph,
                        });
                    }
                    entries.sort_by_key(|e| std::cmp::Reverse(e.components.len()));
                    sets.push(entries);
                }
                out.push(LigatureSub {
                    coverage: cov,
                    sets,
                });
            }
            Some(PlanKind::Ligature(out))
        }
        5 => Some(PlanKind::Context(parse_context_subs(&subs)?)),
        6 => Some(PlanKind::Chained(parse_chained_subs(&subs)?)),
        8 => parse_reverse_subs(&subs),
        _ => None,
    }
}

fn parse_records(reader: &Reader<'_>, at: usize, count: usize) -> Option<Vec<SeqAction>> {
    let mut records = Vec::with_capacity(count);
    for i in 0..count {
        records.push(SeqAction {
            sequence_index: reader.u16(at + i * 4)?,
            lookup_id: reader.u16(at + i * 4 + 2)?,
        });
    }
    Some(records)
}

pub(crate) fn parse_context_subs(subs_in: &[Reader<'_>]) -> Option<Vec<ContextSub>> {
    let mut subs = Vec::new();
    for sub in subs_in {
        subs.push(match sub.u16(0)? {
            1 => {
                let cov = coverage_vec(sub, 2)?;
                let set_count = usize::from(sub.u16(4)?);
                let mut rule_sets: Vec<Vec<ContextRule>> = Vec::new();
                for i in 0..set_count {
                    let set_off = sub.u16(6 + i * 2)?;
                    if set_off == 0 {
                        rule_sets.push(Vec::new());
                        continue;
                    }
                    let set = sub.sub(set_off as usize)?;
                    let rule_count = usize::from(set.u16(0)?);
                    let mut rules = Vec::new();
                    for r in 0..rule_count {
                        let rule = set.offset16(2 + r * 2)?;
                        let glyph_count = usize::from(rule.u16(0)?);
                        if glyph_count == 0 {
                            return None;
                        }
                        let lookup_count = usize::from(rule.u16(2)?);
                        let first = *cov.get(i)?;
                        let mut input = vec![PosMatcher::Glyph(first)];
                        for g in 0..glyph_count - 1 {
                            input.push(PosMatcher::Glyph(rule.u16(4 + g * 2)?));
                        }
                        let records =
                            parse_records(&rule, 4 + (glyph_count - 1) * 2, lookup_count)?;
                        if records
                            .iter()
                            .any(|r| usize::from(r.sequence_index) >= input.len())
                        {
                            return None;
                        }
                        if records
                            .iter()
                            .any(|r| usize::from(r.sequence_index) >= input.len())
                        {
                            return None;
                        }
                        rules.push(ContextRule { input, records });
                    }
                    rule_sets.push(rules);
                }
                ContextSub::GlyphRules {
                    coverage: cov,
                    rule_sets,
                }
            }
            2 => {
                let cov = coverage_vec(sub, 2)?;
                let class_def_reader = sub.offset16(4)?;
                let class_def = parse_class_plan(&class_def_reader)?;
                let set_count = usize::from(sub.u16(6)?);
                let mut rule_sets: Vec<Vec<ContextRule>> = Vec::new();
                for i in 0..set_count {
                    let set_off = sub.u16(8 + i * 2)?;
                    if set_off == 0 {
                        rule_sets.push(Vec::new());
                        continue;
                    }
                    let set = sub.sub(set_off as usize)?;
                    let rule_count = usize::from(set.u16(0)?);
                    let mut rules = Vec::new();
                    for r in 0..rule_count {
                        let rule = set.offset16(2 + r * 2)?;
                        let glyph_count = usize::from(rule.u16(0)?);
                        if glyph_count == 0 {
                            return None;
                        }
                        let lookup_count = usize::from(rule.u16(2)?);
                        let mut input = vec![PosMatcher::Class(i as u16)];
                        for g in 0..glyph_count - 1 {
                            input.push(PosMatcher::Class(rule.u16(4 + g * 2)?));
                        }
                        let records =
                            parse_records(&rule, 4 + (glyph_count - 1) * 2, lookup_count)?;
                        if records
                            .iter()
                            .any(|r| usize::from(r.sequence_index) >= input.len())
                        {
                            return None;
                        }
                        if records
                            .iter()
                            .any(|r| usize::from(r.sequence_index) >= input.len())
                        {
                            return None;
                        }
                        rules.push(ContextRule { input, records });
                    }
                    rule_sets.push(rules);
                }
                ContextSub::ClassRules {
                    coverage: cov,
                    class_def: Box::new(class_def),
                    rule_sets,
                }
            }
            3 => {
                let glyph_count = usize::from(sub.u16(2)?);
                if glyph_count == 0 {
                    return None;
                }
                let lookup_count = usize::from(sub.u16(4)?);
                let mut input = Vec::with_capacity(glyph_count);
                for i in 0..glyph_count {
                    input.push(PosMatcher::Coverage(coverage_vec(sub, 6 + i * 2)?));
                }
                let records = parse_records(sub, 6 + glyph_count * 2, lookup_count)?;
                if records
                    .iter()
                    .any(|r| usize::from(r.sequence_index) >= input.len())
                {
                    return None;
                }
                ContextSub::CoverageRule(ContextRule { input, records })
            }
            _ => return None,
        });
    }
    Some(subs)
}

fn parse_chained_rule(
    rule: &Reader<'_>,
    kind: u8,
    classes: Option<(&ClassPlan, &ClassPlan, &ClassPlan)>,
) -> Option<ChainedRule> {
    // kind: 1 glyph, 2 class (classes provided), 3 handled elsewhere.
    let _ = kind;
    let backtrack_count = usize::from(rule.u16(0)?);
    let mut at = 2;
    let mut backtrack = Vec::with_capacity(backtrack_count);
    for _ in 0..backtrack_count {
        let v = rule.u16(at)?;
        at += 2;
        backtrack.push(match classes {
            Some((bt, _, _)) => {
                let _ = bt;
                PosMatcher::Class(v)
            }
            None => PosMatcher::Glyph(v),
        });
    }
    let input_count = usize::from(rule.u16(at)?);
    at += 2;
    if input_count == 0 {
        return None;
    }
    let mut input = Vec::with_capacity(input_count);
    for _ in 0..input_count - 1 {
        let v = rule.u16(at)?;
        at += 2;
        input.push(match classes {
            Some((_, inp, _)) => {
                let _ = inp;
                PosMatcher::Class(v)
            }
            None => PosMatcher::Glyph(v),
        });
    }
    let lookahead_count = usize::from(rule.u16(at)?);
    at += 2;
    let mut lookahead = Vec::with_capacity(lookahead_count);
    for _ in 0..lookahead_count {
        let v = rule.u16(at)?;
        at += 2;
        lookahead.push(match classes {
            Some((_, _, la)) => {
                let _ = la;
                PosMatcher::Class(v)
            }
            None => PosMatcher::Glyph(v),
        });
    }
    let lookup_count = usize::from(rule.u16(at)?);
    at += 2;
    let records = parse_records(rule, at, lookup_count)?;
    Some(ChainedRule {
        backtrack,
        input,
        lookahead,
        records,
    })
}

pub(crate) fn parse_chained_subs(subs_in: &[Reader<'_>]) -> Option<Vec<ChainedSub>> {
    let mut subs = Vec::new();
    for sub in subs_in {
        subs.push(match sub.u16(0)? {
            1 => {
                let cov = coverage_vec(sub, 2)?;
                let set_count = usize::from(sub.u16(4)?);
                let mut rule_sets: Vec<Vec<ChainedRule>> = Vec::new();
                for i in 0..set_count {
                    let set_off = sub.u16(6 + i * 2)?;
                    if set_off == 0 {
                        rule_sets.push(Vec::new());
                        continue;
                    }
                    let set = sub.sub(set_off as usize)?;
                    let rule_count = usize::from(set.u16(0)?);
                    let mut rules = Vec::new();
                    for r in 0..rule_count {
                        let rule = set.offset16(2 + r * 2)?;
                        let mut parsed = parse_chained_rule(&rule, 1, None)?;
                        // Input matchers exclude the first glyph
                        // (coverage); prepend it as Glyph matcher.
                        let first = *cov.get(i)?;
                        parsed.input.insert(0, PosMatcher::Glyph(first));
                        if parsed
                            .records
                            .iter()
                            .any(|r| usize::from(r.sequence_index) >= parsed.input.len())
                        {
                            return None;
                        }
                        rules.push(parsed);
                    }
                    rule_sets.push(rules);
                }
                ChainedSub::GlyphRules {
                    coverage: cov,
                    rule_sets,
                }
            }
            2 => {
                let cov = coverage_vec(sub, 2)?;
                let bt_reader = sub.offset16(4)?;
                let in_reader = sub.offset16(6)?;
                let la_reader = sub.offset16(8)?;
                let bt_def = parse_class_plan(&bt_reader)?;
                let in_def = parse_class_plan(&in_reader)?;
                let la_def = parse_class_plan(&la_reader)?;
                let set_count = usize::from(sub.u16(10)?);
                let mut rule_sets: Vec<Vec<ChainedRule>> = Vec::new();
                for i in 0..set_count {
                    let set_off = sub.u16(12 + i * 2)?;
                    if set_off == 0 {
                        rule_sets.push(Vec::new());
                        continue;
                    }
                    let set = sub.sub(set_off as usize)?;
                    let rule_count = usize::from(set.u16(0)?);
                    let mut rules = Vec::new();
                    for r in 0..rule_count {
                        let rule = set.offset16(2 + r * 2)?;
                        let mut parsed =
                            parse_chained_rule(&rule, 2, Some((&bt_def, &in_def, &la_def)))?;
                        parsed.input.insert(0, PosMatcher::Class(i as u16));
                        if parsed
                            .records
                            .iter()
                            .any(|r| usize::from(r.sequence_index) >= parsed.input.len())
                        {
                            return None;
                        }
                        rules.push(parsed);
                    }
                    rule_sets.push(rules);
                }
                ChainedSub::ClassRules {
                    coverage: cov,
                    backtrack_def: Box::new(bt_def),
                    input_def: Box::new(in_def),
                    lookahead_def: Box::new(la_def),
                    rule_sets,
                }
            }
            3 => {
                let mut at = 2;
                let bt_count = usize::from(sub.u16(at)?);
                at += 2;
                let mut backtrack = Vec::new();
                for _ in 0..bt_count {
                    backtrack.push(PosMatcher::Coverage(coverage_vec_at(sub, at)?));
                    at += 2;
                }
                let input_count = usize::from(sub.u16(at)?);
                at += 2;
                if input_count == 0 {
                    return None;
                }
                let mut input = Vec::new();
                for _ in 0..input_count {
                    input.push(PosMatcher::Coverage(coverage_vec_at(sub, at)?));
                    at += 2;
                }
                let la_count = usize::from(sub.u16(at)?);
                at += 2;
                let mut lookahead = Vec::new();
                for _ in 0..la_count {
                    lookahead.push(PosMatcher::Coverage(coverage_vec_at(sub, at)?));
                    at += 2;
                }
                let lookup_count = usize::from(sub.u16(at)?);
                at += 2;
                let records = parse_records(sub, at, lookup_count)?;
                if records
                    .iter()
                    .any(|r| usize::from(r.sequence_index) >= input.len())
                {
                    return None;
                }
                ChainedSub::CoverageRule(ChainedRule {
                    backtrack,
                    input,
                    lookahead,
                    records,
                })
            }
            _ => return None,
        });
    }
    Some(subs)
}

fn coverage_vec_at(sub: &Reader<'_>, at: usize) -> Option<Vec<u16>> {
    let off = usize::from(sub.u16(at)?);
    let cov = sub.sub(off)?;
    let glyphs = coverage_glyphs(&cov)?;
    Some(glyphs.iter().map(|g| g.0).collect())
}

pub(crate) fn parse_reverse_subs(subs_in: &[Reader<'_>]) -> Option<PlanKind> {
    let mut subs = Vec::new();
    for sub in subs_in {
        if sub.u16(0)? != 1 {
            return None;
        }
        let cov = coverage_vec(sub, 2)?;
        let bt_count = usize::from(sub.u16(4)?);
        let mut backtrack_coverages = Vec::with_capacity(bt_count);
        for i in 0..bt_count {
            backtrack_coverages.push(coverage_vec_at(sub, 6 + i * 2)?);
        }
        let la_at = 6 + bt_count * 2;
        let la_count = usize::from(sub.u16(la_at)?);
        let mut lookahead_coverages = Vec::with_capacity(la_count);
        for i in 0..la_count {
            lookahead_coverages.push(coverage_vec_at(sub, la_at + 2 + i * 2)?);
        }
        let gc_at = la_at + 2 + la_count * 2;
        let glyph_count = usize::from(sub.u16(gc_at)?);
        if glyph_count != cov.len() {
            return None;
        }
        let mut substitutes = Vec::with_capacity(glyph_count);
        for i in 0..glyph_count {
            substitutes.push(sub.u16(gc_at + 2 + i * 2)?);
        }
        subs.push(ReverseSub {
            coverage: cov,
            substitutes,
            backtrack_coverages,
            lookahead_coverages,
        });
    }
    Some(PlanKind::Reverse(subs))
}

/// Build the program for one font + script tag.
pub(crate) fn build_program(
    parser: &super::FontParser<'_>,
    script_tag: [u8; 4],
    language: Option<[u8; 4]>,
) -> Arc<GsubProgram> {
    let empty = Arc::new(GsubProgram::default());
    let Ok(data) = parser.table(*b"GSUB") else {
        return empty;
    };
    let Some(table) = LayoutTable::parse(data) else {
        return empty;
    };
    let mut ids = std::collections::BTreeSet::new();
    let mut joining_features = HashMap::new();
    let mut stages = HashMap::<u16, u8>::new();
    let mut devanagari_order = HashMap::<u16, (u8, u16)>::new();
    let devanagari = script_tag == *b"deva";
    let selection = if devanagari && table.script_tags().contains(b"dev2") {
        table.select_script(*b"dev2", language)
    } else {
        table.select_script(script_tag, language)
    };
    if let Some(selection) = selection {
        // Script-aware: features of the selected LangSys.
        let tag_of = |idx: u16| -> Option<[u8; 4]> { table.feature_tag_at(idx) };
        let mut wanted: Vec<u16> = selection.feature_indices.clone();
        if let Some(req) = selection.required_feature_index {
            wanted.push(req);
        }
        for idx in wanted {
            if let Some(tag) = tag_of(idx)
                && ((devanagari && devanagari_gsub_stage(&tag).is_some())
                    || (!devanagari && ENABLED_FEATURES.contains(&&tag))
                    || (script_tag == *b"arab"
                        && matches!(&tag, b"isol" | b"init" | b"medi" | b"fina" | b"rlig")))
                && let Some(looks) = table.feature_lookups_at(idx)
            {
                let indic_stage = devanagari.then(|| devanagari_gsub_stage(&tag)).flatten();
                if let Some(stage) = indic_stage {
                    for (lookup_order, lookup_id) in looks.iter().copied().enumerate() {
                        ids.insert(lookup_id);
                        let rank = (stage, u16::try_from(lookup_order).unwrap_or(u16::MAX));
                        devanagari_order
                            .entry(lookup_id)
                            .and_modify(|old| *old = (*old).min(rank))
                            .or_insert(rank);
                    }
                }
                if script_tag == *b"arab" {
                    let stage = match &tag {
                        b"ccmp" | b"locl" => 0,
                        b"isol" | b"init" | b"medi" | b"fina" => 1,
                        b"rlig" => 2,
                        _ => 3,
                    };
                    for id in &looks {
                        stages
                            .entry(*id)
                            .and_modify(|old| *old = (*old).min(stage))
                            .or_insert(stage);
                    }
                    let mask = match &tag {
                        b"isol" => 1,
                        b"init" => 2,
                        b"medi" => 4,
                        b"fina" => 8,
                        _ => 0,
                    };
                    if mask != 0 {
                        for id in &looks {
                            *joining_features.entry(*id).or_insert(0) |= mask;
                        }
                    }
                }
                if !devanagari {
                    ids.extend(looks);
                }
            }
        }
    } else {
        for tag in ENABLED_FEATURES {
            if let Some(looks) = table.all_feature_lookups(tag) {
                ids.extend(looks);
            }
        }
    }
    let mut plans = Vec::new();
    let mut by_id = HashMap::new();
    let mut ordered: Vec<_> = ids.into_iter().collect();
    ordered.sort_by_key(|id| {
        if devanagari {
            devanagari_order.get(id).copied().unwrap_or((u8::MAX, *id))
        } else {
            (stages.get(id).copied().unwrap_or(0), *id)
        }
    });
    for id in ordered {
        if let Some(info) = table.lookup(id)
            && let Some(plan) = plan_for_lookup(&table, id, &info, parser.metrics().glyph_count)
        {
            by_id.insert(id, plans.len());
            plans.push(plan);
        }
    }
    let program = Arc::new(GsubProgram {
        plans,
        by_id,
        joining_features,
    });
    if program.retained_bytes() > super::opentype::MAX_PLAN_BYTES {
        return Arc::new(GsubProgram::default());
    }
    program
}

/// Result of one successful application at a position.
struct Applied {
    /// Index to continue scanning from (absolute in segment vec).
    next: usize,
    /// Length delta of the whole segment vec.
    delta: i64,
    /// Concrete splice edits for exact position remapping
    /// (KTE.3D): removed indices + insertion point/count.
    edits: Vec<Edit>,
}

#[derive(Debug, Clone)]
struct Edit {
    removed: Vec<usize>,
    inserted_at: usize,
    inserted: usize,
}

fn apply_edit(map: &mut [Option<usize>], e: &Edit) {
    for slot in map.iter_mut() {
        let Some(p) = *slot else {
            continue;
        };
        if p != e.inserted_at && e.removed.contains(&p) {
            *slot = None;
            continue;
        }
        let removed_before = e.removed.iter().filter(|&&r| r < p).count() as i64;
        let inserted_before = if p > e.inserted_at {
            e.inserted as i64
        } else {
            0
        };
        *slot = Some((p as i64 - removed_before + inserted_before).max(0) as usize);
    }
}

/// Per-execution glyph-class cache: (glyph, class, attach class).
pub(crate) type ClassCache = Vec<(u16, Option<GlyphClass>, u16)>;

pub(crate) fn glyph_classes(
    cache: &mut ClassCache,
    gdef: Option<&GdefTable<'_>>,
    gid: u16,
) -> (Option<GlyphClass>, u16) {
    // Cache kept sorted by glyph id (binary search; inserts
    // are rare distinct-glyph events).
    match cache.binary_search_by_key(&gid, |&(g, _, _)| g) {
        Ok(idx) => {
            let (_, c, a) = cache[idx];
            (c, a)
        }
        Err(idx) => {
            let (c, a) = match gdef {
                Some(g) => (
                    g.glyph_class(GlyphId(gid)),
                    g.mark_attach_class(GlyphId(gid)).unwrap_or(0),
                ),
                None => (None, 0),
            };
            cache.insert(idx, (gid, c, a));
            (c, a)
        }
    }
}

/// Lookup-flag filtering for non-current glyphs in a match
/// (spec: flags never filter the current glyph). Missing
/// GDEF conservatively ignores nothing.
pub(crate) fn is_ignored(
    gid: u16,
    flags: LookupFlags,
    mark_set: Option<u16>,
    gdef: Option<&GdefTable<'_>>,
    cache: &mut ClassCache,
) -> bool {
    let Some(gdef) = gdef else {
        return false;
    };
    let (class, attach) = glyph_classes(cache, Some(gdef), gid);
    let Some(class) = class else {
        return false;
    };
    if flags.ignore_base_glyphs() && class == GlyphClass::Base {
        return true;
    }
    if flags.ignore_ligatures() && class == GlyphClass::Ligature {
        return true;
    }
    if class == GlyphClass::Mark {
        if flags.ignore_marks() {
            return true;
        }
        if flags.use_mark_filtering_set() {
            let keep = mark_set
                .and_then(|set| gdef.mark_glyph_set_contains(set, GlyphId(gid)))
                .unwrap_or(false);
            if !keep {
                return true;
            }
        } else if flags.mark_attachment_type() != 0
            && attach != u16::from(flags.mark_attachment_type())
        {
            return true;
        }
    }
    false
}

/// Next index >= from (and < hi) not filtered out by flags.
pub(crate) fn next_unignored(
    seg: &[GlyphItem],
    from: usize,
    hi: usize,
    flags: LookupFlags,
    mark_filtering_set: Option<u16>,
    gdef: Option<&GdefTable<'_>>,
    cache: &mut ClassCache,
) -> Option<usize> {
    let mut i = from;
    while i < hi {
        if !is_ignored(seg[i].id.0, flags, mark_filtering_set, gdef, cache) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Execute every plan of `program` over `seg[lo..hi]`, in
/// LookupList order. Stops all further work when the shared
/// budget is exhausted (stream remains valid).
#[allow(clippy::too_many_arguments)] // internal executor; grouping is churn
pub(crate) fn apply_program(
    seg: &mut Vec<GlyphItem>,
    lo: usize,
    hi: usize,
    program: &GsubProgram,
    state: &mut ExecState,
    adv: &mut dyn FnMut(super::FontId, GlyphId) -> f32,
    gdef: Option<&GdefTable<'_>>,
) {
    let mut hi = hi;
    let mut classes: ClassCache = Vec::new();
    for plan in &program.plans {
        let before = seg.len();
        exec_scan(
            seg,
            lo,
            &mut hi,
            plan,
            program,
            state,
            adv,
            gdef,
            &mut classes,
        );
        let _ = before;
        if state.guard.spend(0).is_err() {
            break;
        }
    }
}

#[allow(clippy::too_many_arguments)] // internal executor; grouping is churn
fn exec_scan(
    seg: &mut Vec<GlyphItem>,
    lo: usize,
    hi: &mut usize,
    plan: &LookupPlan,
    program: &GsubProgram,
    state: &mut ExecState,
    adv: &mut dyn FnMut(super::FontId, GlyphId) -> f32,
    gdef: Option<&GdefTable<'_>>,
    classes: &mut ClassCache,
) {
    if state.guard.enter(plan.id).is_err() {
        return;
    }
    if matches!(plan.kind, PlanKind::Reverse(_)) {
        // Reverse chained processing (spec): from the end of
        // the string toward the beginning. Distinct from any
        // bidi reordering — glyphs stay in logical order.
        let mut i = *hi;
        while i > lo {
            i -= 1;
            if state.guard.spend(1).is_err() {
                break;
            }
            let _ = apply_at(seg, lo, *hi, i, plan, program, state, adv, gdef, classes);
        }
        state.guard.leave(plan.id);
        return;
    }
    let mut i = lo;
    while i < *hi {
        if state.guard.spend(1).is_err() {
            break;
        }
        if let Some(&mask) = program.joining_features.get(&plan.id)
            && joining_form(seg, lo, *hi, i) & mask == 0
        {
            i += 1;
            continue;
        }
        match apply_at(seg, lo, *hi, i, plan, program, state, adv, gdef, classes) {
            Some(applied) => {
                *hi = (*hi as i64 + applied.delta).max(0) as usize;
                i = applied.next;
            }
            None => i += 1,
        }
    }
    state.guard.leave(plan.id);
}

// Joining is evaluated on source characters even after glyph substitution.
fn joining_form(seg: &[GlyphItem], lo: usize, hi: usize, pos: usize) -> u8 {
    use super::arabic::{Joining, joining};
    let current = joining(seg[pos].character);
    let previous = seg[lo..pos]
        .iter()
        .filter(|g| g.byte_index != seg[pos].byte_index)
        .rev()
        .map(|g| joining(g.character))
        .find(|kind| *kind != Joining::Transparent)
        .unwrap_or(Joining::None);
    let next = seg[pos + 1..hi]
        .iter()
        .filter(|g| g.byte_index != seg[pos].byte_index)
        .map(|g| joining(g.character))
        .find(|kind| *kind != Joining::Transparent)
        .unwrap_or(Joining::None);
    let joins_before = matches!(previous, Joining::Dual | Joining::Left | Joining::Causing)
        && matches!(current, Joining::Dual | Joining::Right | Joining::Causing);
    let joins_after = matches!(current, Joining::Dual | Joining::Left | Joining::Causing)
        && matches!(next, Joining::Dual | Joining::Right | Joining::Causing);
    match (joins_before, joins_after) {
        (false, false) => 1,
        (false, true) => 2,
        (true, true) => 4,
        (true, false) => 8,
    }
}

/// Try to apply `plan` with its first glyph at `pos`.
/// `None` = no match (no mutation).
/// Match an input sequence starting exactly at `start`
/// (current glyph is never flag-filtered). Returns the
/// concrete indices for every matcher position.
#[allow(clippy::too_many_arguments)] // internal executor; grouping is churn
pub(crate) fn match_input(
    seg: &[GlyphItem],
    start: usize,
    hi: usize,
    matchers: &[PosMatcher],
    flags: LookupFlags,
    mark_filtering_set: Option<u16>,
    gdef: Option<&GdefTable<'_>>,
    classes: &mut ClassCache,
    class_plan: &ClassPlan,
    state: &mut ExecState,
) -> Option<Vec<usize>> {
    if matchers.is_empty() || start >= hi {
        return None;
    }
    if !matchers[0].matches(seg[start].id.0, class_plan) {
        return None;
    }
    let mut indices = vec![start];
    let mut cursor = start;
    for m in &matchers[1..] {
        state.guard.spend(1).ok()?;
        let next = next_unignored(
            seg,
            cursor + 1,
            hi,
            flags,
            mark_filtering_set,
            gdef,
            classes,
        )?;
        if !m.matches(seg[next].id.0, class_plan) {
            return None;
        }
        indices.push(next);
        cursor = next;
    }
    Some(indices)
}

/// Match a backtrack sequence (stored closest-first) ending
/// immediately before `start`.
#[allow(clippy::too_many_arguments)] // internal executor; grouping is churn
pub(crate) fn match_backtrack(
    seg: &[GlyphItem],
    start: usize,
    lo: usize,
    matchers: &[PosMatcher],
    flags: LookupFlags,
    mark_filtering_set: Option<u16>,
    gdef: Option<&GdefTable<'_>>,
    classes: &mut ClassCache,
    class_plan: &ClassPlan,
    state: &mut ExecState,
) -> bool {
    let mut cursor = start;
    for m in matchers {
        if state.guard.spend(1).is_err() {
            return false;
        }
        // Walk down skipping ignored glyphs.
        let mut found = None;
        let mut i = cursor;
        while i > lo {
            i -= 1;
            if !is_ignored(seg[i].id.0, flags, mark_filtering_set, gdef, classes) {
                found = Some(i);
                break;
            }
        }
        match found {
            Some(idx) if m.matches(seg[idx].id.0, class_plan) => cursor = idx,
            _ => return false,
        }
    }
    true
}

/// Match a lookahead sequence starting after `from` (exclusive).
#[allow(clippy::too_many_arguments)] // internal executor; grouping is churn
pub(crate) fn match_lookahead(
    seg: &[GlyphItem],
    from: usize,
    hi: usize,
    matchers: &[PosMatcher],
    flags: LookupFlags,
    mark_filtering_set: Option<u16>,
    gdef: Option<&GdefTable<'_>>,
    classes: &mut ClassCache,
    class_plan: &ClassPlan,
    state: &mut ExecState,
) -> bool {
    let mut cursor = from;
    for m in matchers {
        if state.guard.spend(1).is_err() {
            return false;
        }
        match next_unignored(
            seg,
            cursor + 1,
            hi,
            flags,
            mark_filtering_set,
            gdef,
            classes,
        ) {
            Some(idx) if m.matches(seg[idx].id.0, class_plan) => cursor = idx,
            _ => return false,
        }
    }
    true
}

/// Apply a rule's nested lookup records with position
/// remapping. Returns (cursor_after_input, total_delta).
#[allow(clippy::too_many_arguments)] // internal executor; grouping is churn
fn apply_records(
    seg: &mut Vec<GlyphItem>,
    lo: usize,
    hi: usize,
    positions: &[usize],
    records: &[SeqAction],
    program: &GsubProgram,
    state: &mut ExecState,
    adv: &mut dyn FnMut(super::FontId, GlyphId) -> f32,
    gdef: Option<&GdefTable<'_>>,
    classes: &mut ClassCache,
) -> (usize, i64, Vec<Edit>) {
    // Exact position tracking (KTE.3B-H uid + KTE.3D edits):
    // pos_map entries are updated by every nested splice;
    // a record whose target was consumed is skipped, a
    // record targeting a replaced position hits the first
    // replacement item (spec sequence semantics).
    let mut pos_map: Vec<Option<usize>> = positions.iter().map(|&i| Some(i)).collect();
    let mut all_edits: Vec<Edit> = Vec::new();
    let mut total_delta: i64 = 0;
    let mut cur_hi = hi;
    for rec in records {
        if state.guard.spend(1).is_err() {
            break;
        }
        let Some(nested) = program.plan(rec.lookup_id) else {
            continue;
        };
        let nested = nested.clone();
        let Some(Some(target)) = pos_map.get(usize::from(rec.sequence_index)) else {
            continue;
        };
        if *target < lo || *target >= cur_hi || *target >= seg.len() {
            continue;
        }
        if state.guard.enter(nested.id).is_err() {
            continue;
        }
        let res = apply_at(
            seg, lo, cur_hi, *target, &nested, program, state, adv, gdef, classes,
        );
        state.guard.leave(nested.id);
        if let Some(ap) = res {
            cur_hi = (cur_hi as i64 + ap.delta).max(lo as i64) as usize;
            total_delta += ap.delta;
            for edit in &ap.edits {
                apply_edit(&mut pos_map, edit);
            }
            all_edits.extend(ap.edits);
        }
    }
    // Cursor: after the last surviving input item.
    let next = pos_map
        .iter()
        .rev()
        .find_map(|&p| p)
        .map(|p| p + 1)
        .unwrap_or(lo);
    (next, total_delta, all_edits)
}

#[allow(clippy::too_many_arguments)] // internal executor; grouping is churn
fn apply_at(
    seg: &mut Vec<GlyphItem>,
    lo: usize,
    hi: usize,
    pos: usize,
    plan: &LookupPlan,
    program: &GsubProgram,
    state: &mut ExecState,
    adv: &mut dyn FnMut(super::FontId, GlyphId) -> f32,
    gdef: Option<&GdefTable<'_>>,
    classes: &mut ClassCache,
) -> Option<Applied> {
    let _ = (lo, hi, program);
    match &plan.kind {
        PlanKind::Single(subs) => {
            let item = seg[pos];
            for sub in subs {
                if let Some(new_gid) = sub.apply(item.id.0)
                    && new_gid < state.glyph_count
                {
                    let it = &mut seg[pos];
                    it.id = GlyphId(new_gid);
                    it.advance = adv(it.font_id, GlyphId(new_gid));
                    it.components = 0;
                    state.ligature_parts.remove(&it.uid);
                    return Some(Applied {
                        next: pos + 1,
                        delta: 0,
                        edits: Vec::new(),
                    });
                }
            }
            None
        }
        PlanKind::Multiple(subs) => {
            let item = seg[pos];
            for sub in subs {
                if let Ok(idx) = sub.coverage.binary_search(&item.id.0) {
                    let seq = &sub.sequences[idx];
                    let delta = seq.len() as i64 - 1;
                    // Budget validated before any mutation.
                    if state.grow(delta).is_err() {
                        return None;
                    }
                    let mut replacements: Vec<GlyphItem> = Vec::with_capacity(seq.len());
                    for &g in seq {
                        let uid = match state.fresh_uid() {
                            Ok(u) => u,
                            Err(_) => return None,
                        };
                        replacements.push(GlyphItem {
                            id: GlyphId(g),
                            advance: adv(item.font_id, GlyphId(g)),
                            components: 0,
                            uid,
                            ..item
                        });
                    }
                    state.ligature_parts.remove(&item.uid);
                    let inserted = replacements.len();
                    let next = pos + inserted;
                    seg.splice(pos..pos + 1, replacements);
                    return Some(Applied {
                        next,
                        delta,
                        edits: vec![Edit {
                            removed: vec![pos],
                            inserted_at: pos,
                            inserted,
                        }],
                    });
                }
            }
            None
        }
        PlanKind::Alternate(subs) => {
            // Deterministic default: first alternate (index 0).
            // Feature-specific alternate selection (salt/aalt)
            // stays disabled (KTE.3B §10 conservative policy).
            let item = seg[pos];
            for sub in subs {
                if let Ok(idx) = sub.coverage.binary_search(&item.id.0)
                    && let Some(Some(alt)) = sub.sets.get(idx).map(|s| s.first())
                    && *alt < state.glyph_count
                {
                    let it = &mut seg[pos];
                    it.id = GlyphId(*alt);
                    it.advance = adv(it.font_id, GlyphId(*alt));
                    it.components = 0;
                    state.ligature_parts.remove(&it.uid);
                    return Some(Applied {
                        next: pos + 1,
                        delta: 0,
                        edits: Vec::new(),
                    });
                }
            }
            None
        }
        PlanKind::Ligature(subs) => {
            let item = seg[pos];
            for sub in subs {
                let Ok(idx) = sub.coverage.binary_search(&item.id.0) else {
                    continue;
                };
                for entry in &sub.sets[idx] {
                    // Match remaining components over the
                    // flag-filtered stream (skipped glyphs,
                    // e.g. marks under IGNORE_MARKS, survive).
                    let mut indices = vec![pos];
                    let mut cursor = pos;
                    let mut matched = true;
                    for &comp in &entry.components[1..] {
                        match next_unignored(
                            seg,
                            cursor + 1,
                            hi,
                            plan.flags,
                            plan.mark_filtering_set,
                            gdef,
                            classes,
                        ) {
                            Some(nidx) if seg[nidx].id.0 == comp => {
                                indices.push(nidx);
                                cursor = nidx;
                            }
                            _ => {
                                matched = false;
                                break;
                            }
                        }
                    }
                    if !matched {
                        continue;
                    }
                    let first = seg[pos];
                    let byte_end = seg[*indices.last().expect("matched")].byte_end;
                    let delta = 1 - indices.len() as i64;
                    if state.grow(delta).is_err() {
                        return None;
                    }
                    // Flatten nested ligature parts (KTE.3D):
                    // a component that is itself a ligature
                    // product contributes its recorded spans.
                    let mut parts: Vec<(usize, usize)> = Vec::new();
                    for &ci in &indices {
                        match state.ligature_parts.get(&seg[ci].uid) {
                            Some(sub) => parts.extend(sub.iter().copied()),
                            None => parts.push((seg[ci].byte_index, seg[ci].byte_end)),
                        }
                    }
                    state
                        .ligature_parts
                        .insert(first.uid, std::sync::Arc::from(parts));
                    seg[pos] = GlyphItem {
                        id: GlyphId(entry.glyph),
                        advance: adv(first.font_id, GlyphId(entry.glyph)),
                        byte_end,
                        components: indices.len() as u16,
                        ..first
                    };
                    for &drop_idx in indices[1..].iter().rev() {
                        seg.remove(drop_idx);
                    }
                    return Some(Applied {
                        next: pos + 1,
                        delta,
                        edits: vec![Edit {
                            removed: indices.clone(),
                            inserted_at: pos,
                            inserted: 1,
                        }],
                    });
                }
            }
            None
        }
        PlanKind::Context(subs) => {
            let empty_plan = ClassPlan::Format2 { ranges: Vec::new() };
            for sub in subs {
                let gid = seg[pos].id.0;
                let (rules, class_plan): (&[ContextRule], &ClassPlan) = match sub {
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
                    let Some(positions) = match_input(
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
                    let (next, delta, edits) = apply_records(
                        seg,
                        lo,
                        hi,
                        &positions,
                        &rule.records,
                        program,
                        state,
                        adv,
                        gdef,
                        classes,
                    );
                    return Some(Applied { next, delta, edits });
                }
            }
            None
        }
        PlanKind::Chained(subs) => {
            let empty_plan = ClassPlan::Format2 { ranges: Vec::new() };
            for sub in subs {
                let gid = seg[pos].id.0;
                // (rules, backtrack_plan, input_plan, lookahead_plan)
                let (rules, bt_plan, in_plan, la_plan): (
                    &[ChainedRule],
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
                    let Some(positions) = match_input(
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
                    if !match_backtrack(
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
                    if !match_lookahead(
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
                    let (next, delta, edits) = apply_records(
                        seg,
                        lo,
                        hi,
                        &positions,
                        &rule.records,
                        program,
                        state,
                        adv,
                        gdef,
                        classes,
                    );
                    return Some(Applied { next, delta, edits });
                }
            }
            None
        }
        PlanKind::Reverse(subs) => {
            let gid = seg[pos].id.0;
            for sub in subs {
                let Ok(idx) = sub.coverage.binary_search(&gid) else {
                    continue;
                };
                // Backtrack (closest first) over unignored glyphs.
                let mut cursor = pos;
                let mut bt_ok = true;
                for cov in &sub.backtrack_coverages {
                    let mut found = None;
                    let mut i = cursor;
                    while i > lo {
                        i -= 1;
                        if !is_ignored(
                            seg[i].id.0,
                            plan.flags,
                            plan.mark_filtering_set,
                            gdef,
                            classes,
                        ) {
                            found = Some(i);
                            break;
                        }
                    }
                    match found {
                        Some(prev) if cov.binary_search(&seg[prev].id.0).is_ok() => {
                            cursor = prev;
                        }
                        _ => {
                            bt_ok = false;
                            break;
                        }
                    }
                }
                if !bt_ok {
                    continue;
                }
                // Lookahead (logical order) over unignored glyphs.
                let mut cursor = pos;
                let mut la_ok = true;
                for cov in &sub.lookahead_coverages {
                    match next_unignored(
                        seg,
                        cursor + 1,
                        hi,
                        plan.flags,
                        plan.mark_filtering_set,
                        gdef,
                        classes,
                    ) {
                        Some(nidx) if cov.binary_search(&seg[nidx].id.0).is_ok() => {
                            cursor = nidx;
                        }
                        _ => {
                            la_ok = false;
                            break;
                        }
                    }
                }
                if !la_ok {
                    continue;
                }
                let new_gid = sub.substitutes[idx];
                let it = &mut seg[pos];
                it.id = GlyphId(new_gid);
                it.advance = adv(it.font_id, GlyphId(new_gid));
                it.components = 0;
                state.ligature_parts.remove(&it.uid);
                return Some(Applied {
                    next: pos,
                    delta: 0,
                    edits: Vec::new(),
                });
            }
            None
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::typography::{Font, FontFamily, FontParser};

    const ROBOTO: &[u8] = include_bytes!("../../assets/fonts/Roboto/static/Roboto-Regular.ttf");

    #[test]
    fn devanagari_gsub_program_uses_registered_feature_stages() {
        let font = Font::new(
            FontFamily::custom("Noto Devanagari"),
            include_bytes!("../../../tests/fixtures/fonts/NotoSansDevanagari-Regular.ttf")
                .as_slice(),
        );
        let parser = FontParser::parse(&font).unwrap();
        let table = LayoutTable::parse(parser.table(*b"GSUB").unwrap()).unwrap();
        let selection = table
            .select_script(*b"dev2", None)
            .or_else(|| table.select_script(*b"deva", None))
            .expect("fixture has a Devanagari language system");
        let program = build_program(&parser, *b"deva", None);
        let actual: Vec<_> = program.plans.iter().map(|plan| plan.id).collect();
        let actual_set: std::collections::BTreeSet<_> = actual.iter().copied().collect();

        let mut expected = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for stage in DEVANAGARI_GSUB_STAGES {
            let mut features = selection.feature_indices.clone();
            if let Some(required) = selection.required_feature_index {
                features.push(required);
            }
            for feature_index in features {
                if table.feature_tag_at(feature_index) != Some(**stage) {
                    continue;
                }
                for lookup_id in table
                    .feature_lookups_at(feature_index)
                    .expect("selected feature exists")
                {
                    if actual_set.contains(&lookup_id) && seen.insert(lookup_id) {
                        expected.push(lookup_id);
                    }
                }
            }
        }
        assert!(!expected.is_empty(), "fixture exercises Indic shaping");
        assert_eq!(actual, expected);
    }

    pub(crate) fn coverage_fmt1(glyphs: &[u16]) -> Vec<u8> {
        let mut v = vec![1u16, glyphs.len() as u16];
        for g in glyphs {
            v.push(*g);
        }
        v.iter().flat_map(|x| x.to_be_bytes()).collect()
    }

    pub(super) fn single_fmt1(glyphs: &[u16], delta: i16) -> Vec<u8> {
        let mut v = [1u16, 6, delta as u16]
            .iter()
            .flat_map(|x| x.to_be_bytes())
            .collect::<Vec<u8>>();
        v.extend(coverage_fmt1(glyphs));
        v
    }

    pub(super) fn single_fmt2(glyphs: &[u16], subs: &[u16]) -> Vec<u8> {
        let cov_off = 6 + subs.len() * 2;
        let mut hdr = vec![2u16, cov_off as u16, glyphs.len() as u16];
        hdr.extend_from_slice(subs);
        let mut v: Vec<u8> = hdr.iter().flat_map(|x| x.to_be_bytes()).collect();
        v.extend(coverage_fmt1(glyphs));
        v
    }

    pub(super) fn alternate_fmt1(glyphs: &[u16], sets: &[Vec<u16>]) -> Vec<u8> {
        // header: format, coverageOff, altSetCount, offsets...
        let header_len = 6 + sets.len() * 2;
        let cov_off = header_len as u16;
        let mut v: Vec<u8> = [1u16, cov_off, glyphs.len() as u16]
            .iter()
            .flat_map(|x| x.to_be_bytes())
            .collect();
        let mut set_offsets = Vec::new();
        let mut body: Vec<u8> = Vec::new();
        let cov = coverage_fmt1(glyphs);
        let mut cur = header_len + cov.len();
        for set in sets {
            set_offsets.push(cur as u16);
            let mut sb = vec![set.len() as u16];
            sb.extend(set.iter().copied());
            let bytes: Vec<u8> = sb.iter().flat_map(|x| x.to_be_bytes()).collect();
            cur += bytes.len();
            body.extend(bytes);
        }
        for o in set_offsets {
            v.extend(o.to_be_bytes());
        }
        v.extend(cov);
        v.extend(body);
        v
    }

    /// Assemble GSUB with one 'test' feature referencing every
    /// lookup; subtables appended after lookup headers.
    pub(crate) fn build_gsub(lookups: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
        let mut b: Vec<u8> = Vec::new();
        let put = |b: &mut Vec<u8>, v: u16| b.extend(v.to_be_bytes());
        // header 10 bytes
        put(&mut b, 1);
        put(&mut b, 0);
        put(&mut b, 0); // scriptListOffset = NULL
        put(&mut b, 0); // featureListOffset (patched)
        let lookup_list_at_pos = b.len();
        put(&mut b, 0); // lookupListOffset (patched)
        let feat_list_at = b.len();
        // FeatureList at feat_list_at
        put(&mut b, 1);
        b.extend_from_slice(b"test");
        let feat_rec_off_at = b.len();
        put(&mut b, 0);
        // Feature table
        let feature_at = b.len();
        put(&mut b, 0);
        put(&mut b, lookups.len() as u16);
        for i in 0..lookups.len() {
            put(&mut b, i as u16);
        }
        // LookupList
        let lookup_list_at = b.len();
        put(&mut b, lookups.len() as u16);
        let mut lookup_off_positions = Vec::new();
        for _ in lookups {
            lookup_off_positions.push(b.len());
            put(&mut b, 0);
        }
        // Lookup headers + subtables
        let mut lookup_ats = Vec::new();
        let mut sub_ats = Vec::new();
        for &(ty, flags, ref sub_bytes) in lookups {
            let lookup_at = b.len();
            lookup_ats.push(lookup_at);
            put(&mut b, ty);
            put(&mut b, flags);
            put(&mut b, 1);
            let sub_off_at = b.len();
            put(&mut b, 0);
            if flags & 0x10 != 0 {
                put(&mut b, 0); // markFilteringSet placeholder
            }
            let sub_at = b.len();
            sub_ats.push((sub_off_at, lookup_at, sub_at));
            b.extend_from_slice(sub_bytes);
        }
        // Patch offsets.
        let w =
            |b: &mut Vec<u8>, at: usize, v: u16| b[at..at + 2].copy_from_slice(&v.to_be_bytes());
        w(&mut b, 6, feat_list_at as u16);
        w(&mut b, 8, lookup_list_at as u16);
        w(&mut b, feat_rec_off_at, (feature_at - feat_list_at) as u16);
        for (i, &at) in lookup_off_positions.iter().enumerate() {
            w(&mut b, at, (lookup_ats[i] - lookup_list_at) as u16);
        }
        for &(sub_off_at, lookup_at, sub_at) in &sub_ats {
            w(&mut b, sub_off_at, (sub_at - lookup_at) as u16);
        }
        let _ = lookup_list_at_pos;
        b
    }

    pub(crate) fn item(gid: u16, byte_index: usize) -> GlyphItem {
        GlyphItem {
            id: GlyphId(gid),
            font_id: super::super::FontId(7),
            character: 'A',
            byte_index,
            byte_end: byte_index + 1,
            advance: 10.0,
            components: 3,
            x_offset: 0.0,
            y_offset: 0.0,
            y_advance: 0.0,
            uid: byte_index as u32,
        }
    }

    pub(super) fn program_for(data: &[u8]) -> GsubProgram {
        let table = LayoutTable::parse(data).unwrap();
        let mut program = GsubProgram::default();
        for id in table.all_feature_lookups(b"test").unwrap() {
            let info = table.lookup(id).unwrap();
            let plan = plan_for_lookup(&table, id, &info, u16::MAX).unwrap();
            program.by_id.insert(id, program.plans.len());
            program.plans.push(plan);
        }
        program
    }

    #[test]
    fn single_delta_and_map_execute() {
        let font = Font::new(FontFamily::Roboto, ROBOTO);
        let parser = FontParser::parse(&font).unwrap();
        let gid_a = parser.glyph_id('A').unwrap().unwrap().0;
        let gid_c = parser.glyph_id('C').unwrap().unwrap().0;
        let data = build_gsub(&[
            (1, 0, single_fmt1(&[gid_a], 1)),
            (1, 0, single_fmt2(&[gid_c], &[gid_a])),
        ]);
        let program = program_for(&data);
        assert_eq!(program.plans.len(), 2);
        let mut seg = vec![item(gid_a, 0), item(gid_c, 1)];
        let mut state = ExecState::new(ExecutionBudget::default(), seg.len());
        let mut adv_calls = 0usize;
        let mut adv = |_f: super::super::FontId, _g: GlyphId| {
            adv_calls += 1;
            42.0
        };
        apply_program(&mut seg, 0, 2, &program, &mut state, &mut adv, None);
        assert_eq!(seg[0].id.0, gid_a + 1);
        assert_eq!(seg[0].advance, 42.0);
        assert_eq!(seg[0].components, 0);
        assert_eq!(seg[1].id.0, gid_a);
        assert_eq!(adv_calls, 2);
    }

    #[test]
    fn alternate_executes_first_alternate() {
        let data = build_gsub(&[(3, 0, alternate_fmt1(&[10], &[vec![77, 78]]))]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0)];
        let mut state = ExecState::new(ExecutionBudget::default(), 1);
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 1, &program, &mut state, &mut adv, None);
        assert_eq!(seg[0].id.0, 77);
    }

    #[test]
    fn extension_dispatches_to_single() {
        // Extension subtable (type 7) wrapping Single fmt1.
        let inner = single_fmt1(&[10], 5);
        let mut ext: Vec<u8> = Vec::new();
        ext.extend(1u16.to_be_bytes());
        ext.extend(1u16.to_be_bytes()); // extensionLookupType = 1
        ext.extend(8u32.to_be_bytes()); // offset to inner at +8
        ext.extend(inner);
        let data = build_gsub(&[(7, 0, ext)]);
        let program = program_for(&data);
        assert!(
            matches!(program.plans[0].kind, PlanKind::Single(_)),
            "extension must dispatch to the inner plan kind"
        );
        let mut seg = vec![item(10, 0)];
        let mut state = ExecState::new(ExecutionBudget::default(), 1);
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 1, &program, &mut state, &mut adv, None);
        assert_eq!(seg[0].id.0, 15);
    }

    #[test]
    fn malformed_single_fails_closed() {
        // Format 2 claims 2 substitutes but coverage has 1.
        let mut sub = single_fmt2(&[10], &[11]);
        sub[4..6].copy_from_slice(&2u16.to_be_bytes()); // glyphCount = 2
        let data = build_gsub(&[(1, 0, sub)]);
        let table = LayoutTable::parse(&data).unwrap();
        let info = table.lookup(0).unwrap();
        assert!(plan_for_lookup(&table, 0, &info, u16::MAX).is_none());
    }
    pub(crate) fn context_fmt3(coverages: &[Vec<u16>], records: &[(u16, u16)]) -> Vec<u8> {
        // format3, glyphCount, lookupCount, coverageOffsets..., records
        let header_len = 6 + coverages.len() * 2;
        let mut v: Vec<u8> = [3u16, coverages.len() as u16, records.len() as u16]
            .iter()
            .flat_map(|x| x.to_be_bytes())
            .collect::<Vec<u8>>();
        let mut cur = header_len + records.len() * 4;
        let mut body: Vec<u8> = Vec::new();
        for cov in coverages {
            v.extend((cur as u16).to_be_bytes());
            let bytes = coverage_fmt1(cov);
            cur += bytes.len();
            body.extend(bytes);
        }
        for &(seq_idx, lookup_id) in records {
            v.extend(seq_idx.to_be_bytes());
            v.extend(lookup_id.to_be_bytes());
        }
        v.extend(body);
        v
    }

    pub(crate) fn chained_fmt1(
        first_glyph: u16,
        backtrack: &[u16],
        input_rest: &[u16],
        lookahead: &[u16],
        records: &[(u16, u16)],
    ) -> Vec<u8> {
        // Layout: header(6) setOff(2) | coverage(fmt1 [first]) |
        // ruleSet(count1, off) | rule...
        let header_len = 6 + 2;
        let cov = coverage_fmt1(&[first_glyph]);
        let cov_off = header_len as u16;
        let set_off = (header_len + cov.len()) as u16;
        let mut v: Vec<u8> = [1u16, cov_off, 1, set_off]
            .iter()
            .flat_map(|x| x.to_be_bytes())
            .collect();
        v.extend(cov);
        // RuleSet: count=1, ruleOffset=4 (rel to set)
        v.extend(1u16.to_be_bytes());
        v.extend(4u16.to_be_bytes());
        // Rule: backtrackCount, backtrack..., inputCount, inputRest...,
        // lookaheadCount, lookahead..., lookupCount, records
        v.extend((backtrack.len() as u16).to_be_bytes());
        for g in backtrack {
            v.extend(g.to_be_bytes());
        }
        v.extend(((input_rest.len() + 1) as u16).to_be_bytes());
        for g in input_rest {
            v.extend(g.to_be_bytes());
        }
        v.extend((lookahead.len() as u16).to_be_bytes());
        for g in lookahead {
            v.extend(g.to_be_bytes());
        }
        v.extend((records.len() as u16).to_be_bytes());
        for &(seq_idx, lookup_id) in records {
            v.extend(seq_idx.to_be_bytes());
            v.extend(lookup_id.to_be_bytes());
        }
        v
    }

    #[test]
    fn contextual_nested_single_applies_in_context() {
        // Context [A,B] -> nested lookup1 (single A->A+10) at seq 0.
        let data = build_gsub(&[
            (5, 0, context_fmt3(&[vec![10], vec![11]], &[(0, 1)])),
            (1, 0, single_fmt1(&[10], 10)),
        ]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(11, 1), item(10, 2)];
        let mut state = ExecState::new(ExecutionBudget::default(), 3);
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 3, &program, &mut state, &mut adv, None);
        // First A converted through context; second A has no B
        // after it... but lookup1 then scans whole segment and
        // converts any remaining A (LookupList order semantics).
        assert_eq!(seg[0].id.0, 20);
        assert_eq!(seg[2].id.0, 20);
    }

    #[test]
    fn chained_requires_backtrack_and_lookahead() {
        // Chain: backtrack [9], input [10], lookahead [11],
        // nested single 10->+5 at seq 0.
        let data = build_gsub(&[
            (6, 0, chained_fmt1(10, &[9], &[], &[11], &[(0, 1)])),
            (1, 0, single_fmt1(&[99], 0)),
        ]);
        let program = program_for(&data);
        let mut seg = vec![
            item(9, 0),
            item(10, 1),
            item(11, 2),
            item(10, 3),
            item(11, 4),
        ];
        let mut state = ExecState::new(ExecutionBudget::default(), 5);
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 5, &program, &mut state, &mut adv, None);
        assert_eq!(seg[1].id.0, 10, "nested lookup1 is a no-op for gid 10");
        // Replace nested with delta via second program: rebuild
        // with nested single mapping 10->15.
        let data = build_gsub(&[
            (6, 0, chained_fmt1(10, &[9], &[], &[11], &[(0, 1)])),
            (1, 0, single_fmt1(&[10], 5)),
        ]);
        let program = program_for(&data);
        let mut seg = vec![
            item(9, 0),
            item(10, 1),
            item(11, 2),
            item(10, 3),
            item(11, 4),
        ];
        let mut state = ExecState::new(ExecutionBudget::default(), 5);
        apply_program(&mut seg, 0, 5, &program, &mut state, &mut adv, None);
        assert_eq!(seg[1].id.0, 15);
        // Second 10: backtrack glyph is 11 (not 9) -> unchanged
        // by the chained rule; the trailing plain single-subst
        // lookup (LookupList order: id1 runs after id0) then
        // maps it too. Documented scan semantics: nested and
        // top-level applications both occur.
        assert_eq!(seg[3].id.0, 15);
    }

    #[test]
    fn contextual_self_reference_terminates() {
        // Contextual rule referencing its own lookup id: the
        // guard rejects the nested entry; execution terminates.
        let data = build_gsub(&[(5, 0, context_fmt3(&[vec![10]], &[(0, 0)]))]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0)];
        let mut state = ExecState::new(ExecutionBudget::default(), 1);
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 1, &program, &mut state, &mut adv, None);
        assert_eq!(seg[0].id.0, 10);
    }
    fn reverse_fmt1(
        coverage: &[u16],
        substitutes: &[u16],
        backtrack: &[Vec<u16>],
        lookahead: &[Vec<u16>],
    ) -> Vec<u8> {
        // header: fmt, covOff, btCount, btOffs, laCount, laOffs, glyphCount, subs
        let header_len =
            2 + 2 + 2 + backtrack.len() * 2 + 2 + lookahead.len() * 2 + 2 + substitutes.len() * 2;
        let mut body: Vec<u8> = Vec::new();
        let mut cur = header_len;
        let take_cov = |body: &mut Vec<u8>, cur: &mut usize, cov: &[u16]| -> u16 {
            let off = *cur as u16;
            let bytes = coverage_fmt1(cov);
            *cur += bytes.len();
            body.extend(bytes);
            off
        };
        let cov_off = take_cov(&mut body, &mut cur, coverage);
        let mut bt_offs = Vec::new();
        for cov in backtrack {
            bt_offs.push(take_cov(&mut body, &mut cur, cov));
        }
        let mut la_offs = Vec::new();
        for cov in lookahead {
            la_offs.push(take_cov(&mut body, &mut cur, cov));
        }
        let mut v: Vec<u8> = [1u16, cov_off, backtrack.len() as u16]
            .iter()
            .flat_map(|x| x.to_be_bytes())
            .collect();
        for o in bt_offs {
            v.extend(o.to_be_bytes());
        }
        v.extend((lookahead.len() as u16).to_be_bytes());
        for o in la_offs {
            v.extend(o.to_be_bytes());
        }
        v.extend((coverage.len() as u16).to_be_bytes());
        for g in substitutes {
            v.extend(g.to_be_bytes());
        }
        v.extend(body);
        v
    }

    #[test]
    fn reverse_chained_substitutes_with_context() {
        let data = build_gsub(&[(8, 0, reverse_fmt1(&[10], &[15], &[vec![9]], &[vec![11]]))]);
        let program = program_for(&data);
        let mut seg = vec![item(9, 0), item(10, 1), item(11, 2), item(10, 3)];
        let mut state = ExecState::new(ExecutionBudget::default(), 4);
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 4, &program, &mut state, &mut adv, None);
        assert_eq!(seg[1].id.0, 15);
        assert_eq!(seg[3].id.0, 10);
    }

    #[test]
    fn extension_contextual_dispatches() {
        let inner = context_fmt3(&[vec![10]], &[(0, 1)]);
        let mut ext: Vec<u8> = Vec::new();
        ext.extend(1u16.to_be_bytes());
        ext.extend(5u16.to_be_bytes());
        ext.extend(8u32.to_be_bytes());
        ext.extend(inner);
        let data = build_gsub(&[(7, 0, ext), (1, 0, single_fmt1(&[10], 3))]);
        let program = program_for(&data);
        assert!(matches!(program.plans[0].kind, PlanKind::Context(_)));
        let mut seg = vec![item(10, 0)];
        let mut state = ExecState::new(ExecutionBudget::default(), 1);
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 1, &program, &mut state, &mut adv, None);
        assert_eq!(seg[0].id.0, 13);
    }
    #[test]
    fn multiple_empty_sequence_is_rejected_normatively() {
        // Spec: deletion via Multiple is prohibited (glyphCount > 0).
        let data = build_gsub(&[(2, 0, super::multiple_tests::multiple_fmt1(&[10], &[vec![]]))]);
        let table = LayoutTable::parse(&data).unwrap();
        let info = table.lookup(0).unwrap();
        assert!(plan_for_lookup(&table, 0, &info, 100).is_none());
    }

    #[test]
    fn invalid_output_glyph_ids_rejected_at_parse() {
        // Single fmt2 substitute >= glyph_count.
        let data = build_gsub(&[(1, 0, single_fmt2(&[10], &[100]))]);
        let table = LayoutTable::parse(&data).unwrap();
        let info = table.lookup(0).unwrap();
        assert!(plan_for_lookup(&table, 0, &info, 100).is_none());
        let data = build_gsub(&[(1, 0, single_fmt2(&[10], &[99]))]);
        let table = LayoutTable::parse(&data).unwrap();
        let info = table.lookup(0).unwrap();
        assert!(plan_for_lookup(&table, 0, &info, 100).is_some());
        // Multiple output >= glyph_count.
        let data = build_gsub(&[(
            2,
            0,
            super::multiple_tests::multiple_fmt1(&[10], &[vec![150]]),
        )]);
        let table = LayoutTable::parse(&data).unwrap();
        let info = table.lookup(0).unwrap();
        assert!(plan_for_lookup(&table, 0, &info, 100).is_none());
        // Alternate set >= glyph_count.
        let data = build_gsub(&[(3, 0, alternate_fmt1(&[10], &[vec![100]]))]);
        let table = LayoutTable::parse(&data).unwrap();
        let info = table.lookup(0).unwrap();
        assert!(plan_for_lookup(&table, 0, &info, 100).is_none());
    }

    #[test]
    fn delta_overflow_skipped_at_execution() {
        let data = build_gsub(&[(1, 0, single_fmt1(&[10], 100))]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0)];
        let mut state = ExecState::new(ExecutionBudget::default(), 1);
        state.glyph_count = 50;
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 1, &program, &mut state, &mut adv, None);
        assert_eq!(seg[0].id.0, 10, "out-of-range delta result must not apply");
    }

    fn ligature_fmt1(first: u16, lig_glyph: u16, components_rest: &[u16]) -> Vec<u8> {
        // header: fmt, covOff, setCount, setOff | coverage | set | ligature
        let cov = coverage_fmt1(&[first]);
        let header_len = 8;
        let cov_off = header_len as u16;
        let set_off = (header_len + cov.len()) as u16;
        let lig_off_rel = 4u16; // within set: count(2)+offset(2)
        let mut v: Vec<u8> = [1u16, cov_off, 1, set_off]
            .iter()
            .flat_map(|x| x.to_be_bytes())
            .collect::<Vec<u8>>();
        v.extend(cov);
        v.extend(1u16.to_be_bytes());
        v.extend(lig_off_rel.to_be_bytes());
        v.extend(lig_glyph.to_be_bytes());
        v.extend(((components_rest.len() + 1) as u16).to_be_bytes());
        for g in components_rest {
            v.extend(g.to_be_bytes());
        }
        v
    }

    #[test]
    fn contextual_multiple_then_single_remaps_exactly() {
        // Context [10,11]: record0 = Multiple(10->[20,21]),
        // record1 = Single(11->99). After expansion the
        // original 11 item must still be the target (uid map).
        let data = build_gsub(&[
            (5, 0, context_fmt3(&[vec![10], vec![11]], &[(0, 1), (1, 2)])),
            (
                2,
                0,
                super::multiple_tests::multiple_fmt1(&[10], &[vec![20, 21]]),
            ),
            (1, 0, single_fmt2(&[11], &[99])),
        ]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(11, 1)];
        let mut state = ExecState::new(ExecutionBudget::default(), 2);
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 2, &program, &mut state, &mut adv, None);
        assert_eq!(
            seg.iter().map(|i| i.id.0).collect::<Vec<_>>(),
            vec![20, 21, 99]
        );
    }

    #[test]
    fn contextual_record_on_consumed_glyph_is_skipped() {
        // Context [10,11]: record0 = Ligature(10+11->30),
        // record1 = Single(11->99) must skip (item consumed).
        let data = build_gsub(&[
            (5, 0, context_fmt3(&[vec![10], vec![11]], &[(0, 1), (1, 2)])),
            (4, 0, ligature_fmt1(10, 30, &[11])),
            (1, 0, single_fmt2(&[11], &[99])),
        ]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(11, 1)];
        let mut state = ExecState::new(ExecutionBudget::default(), 2);
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 2, &program, &mut state, &mut adv, None);
        assert_eq!(seg.iter().map(|i| i.id.0).collect::<Vec<_>>(), vec![30]);
        assert_eq!(seg[0].components, 2);
        let parts = state
            .ligature_parts
            .get(&seg[0].uid)
            .expect("parts recorded");
        assert_eq!(parts.as_ref(), &[(0, 1), (1, 2)]);
    }

    fn synthetic_gdef_marks() -> Vec<u8> {
        // GDEF 1.2: glyphClassDef fmt2 {[10..11]=1,[30]=3}
        let mut gdef: Vec<u8> = Vec::new();
        let put = |b: &mut Vec<u8>, v: u16| b.extend(v.to_be_bytes());
        put(&mut gdef, 1);
        put(&mut gdef, 2);
        for _ in 0..5 {
            put(&mut gdef, 0);
        }
        let class_at = gdef.len();
        for v in [2u16, 2, 10, 11, 1, 30, 30, 3] {
            put(&mut gdef, v);
        }
        gdef[4..6].copy_from_slice(&(class_at as u16).to_be_bytes());
        gdef
    }

    #[test]
    fn ligature_preserves_skipped_marks_and_records_parts() {
        // Seg: base10, mark30, base11. Ligature 10+11->40 with
        // IGNORE_MARKS: mark survives after the ligature and
        // component parts exclude it.
        let data = build_gsub(&[(4, 0x0008, ligature_fmt1(10, 40, &[11]))]);
        let program = program_for(&data);
        let gdef_bytes = synthetic_gdef_marks();
        let gdef = GdefTable::parse(&gdef_bytes).unwrap();
        let mut seg = vec![item(10, 0), item(30, 1), item(11, 2)];
        let mut state = ExecState::new(ExecutionBudget::default(), 3);
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 3, &program, &mut state, &mut adv, Some(&gdef));
        assert_eq!(seg.iter().map(|i| i.id.0).collect::<Vec<_>>(), vec![40, 30]);
        let parts = state.ligature_parts.get(&seg[0].uid).expect("parts");
        assert_eq!(parts.as_ref(), &[(0, 1), (2, 3)]);
        assert_eq!(seg[0].components, 2);
    }
    #[test]
    fn gsub_program_memory_accounted() {
        use crate::typography::{FontManager, LayoutConfig, TextStyle};
        let font = Font::new(FontFamily::Roboto, ROBOTO);
        let parser = FontParser::parse(&font).unwrap();
        let program = parser.gsub_program(*b"latn", None);
        assert!(!program.is_empty());
        let bytes = program.retained_bytes();
        assert!(bytes > 0, "Roboto latn program must retain bytes");
        let mut mgr = FontManager::new();
        let pid = mgr.register(Font::new(FontFamily::Roboto, ROBOTO)).unwrap();
        let _ = mgr
            .layout_with_font(
                pid,
                "fi office",
                &TextStyle::new(20.0),
                &LayoutConfig::default(),
            )
            .unwrap();
        let stats = mgr.cache_stats();
        assert!(
            stats.gsub_bytes >= bytes,
            "manager accounting {} < program {}",
            stats.gsub_bytes,
            bytes
        );
    }

    #[test]
    fn input_relative_output_cap_binds() {
        // Paragraph of 200k glyphs: relative cap =
        // min(1_000_000, max(4*200k, 65536)) = 800_000.
        let paragraph = vec![item(1, 0); 200_000];
        let mut state = ExecState::new(ExecutionBudget::default(), 0);
        state.reset_paragraph(&paragraph);
        assert!(state.grow(600_000).is_ok());
        assert!(state.grow(1).is_err());
    }
    #[test]
    fn contextual_multiple_then_single_same_position() {
        // Records: (0 -> Multiple 10->[20,21]), (0 -> Single 20->99).
        // The second record must hit the first produced glyph.
        let data = build_gsub(&[
            (5, 0, context_fmt3(&[vec![10]], &[(0, 1), (0, 2)])),
            (
                2,
                0,
                super::multiple_tests::multiple_fmt1(&[10], &[vec![20, 21]]),
            ),
            (1, 0, single_fmt2(&[20], &[99])),
        ]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0)];
        let mut state = ExecState::new(ExecutionBudget::default(), 1);
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 1, &program, &mut state, &mut adv, None);
        assert_eq!(seg.iter().map(|i| i.id.0).collect::<Vec<_>>(), vec![99, 21]);
    }

    #[test]
    fn contextual_records_non_monotonic_order() {
        // Records apply in listed order regardless of position:
        // (1 -> Single 11->99) before (0 -> Single 10->88).
        let data = build_gsub(&[
            (5, 0, context_fmt3(&[vec![10], vec![11]], &[(1, 1), (0, 2)])),
            (1, 0, single_fmt2(&[11], &[99])),
            (1, 0, single_fmt2(&[10], &[88])),
        ]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(11, 1)];
        let mut state = ExecState::new(ExecutionBudget::default(), 2);
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 2, &program, &mut state, &mut adv, None);
        assert_eq!(seg.iter().map(|i| i.id.0).collect::<Vec<_>>(), vec![88, 99]);
    }

    #[test]
    fn nested_ligature_parts_flatten() {
        // Lookup0: [10,11]->40. Lookup1: [40,12]->50.
        // Final item parts must flatten to [(0,1),(1,2),(2,3)].
        let data = build_gsub(&[
            (4, 0, ligature_fmt1(10, 40, &[11])),
            (4, 0, ligature_fmt1(40, 50, &[12])),
        ]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0), item(11, 1), item(12, 2)];
        let mut state = ExecState::new(ExecutionBudget::default(), 3);
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 3, &program, &mut state, &mut adv, None);
        assert_eq!(seg.len(), 1);
        assert_eq!(seg[0].id.0, 50);
        assert_eq!(seg[0].components, 2);
        let parts = state.ligature_parts.get(&seg[0].uid).expect("parts");
        assert_eq!(parts.as_ref(), &[(0, 1), (1, 2), (2, 3)]);
    }
}
#[cfg(test)]
mod multiple_tests {
    use super::tests::{build_gsub, coverage_fmt1, item, program_for};
    use super::*;

    pub(super) fn multiple_fmt1(glyphs: &[u16], seqs: &[Vec<u16>]) -> Vec<u8> {
        // format, coverageOff, sequenceCount, offsets..., coverage, sequences
        let header_len = 6 + glyphs.len() * 2;
        let cov_off = header_len as u16;
        let mut v: Vec<u8> = [1u16, cov_off, glyphs.len() as u16]
            .iter()
            .flat_map(|x| x.to_be_bytes())
            .collect();
        let cov = coverage_fmt1(glyphs);
        let mut offsets = Vec::new();
        let mut cur = header_len + cov.len();
        let mut body: Vec<u8> = Vec::new();
        for seq in seqs {
            offsets.push(cur as u16);
            let mut sb = vec![seq.len() as u16];
            sb.extend(seq.iter().copied());
            let bytes: Vec<u8> = sb.iter().flat_map(|x| x.to_be_bytes()).collect();
            cur += bytes.len();
            body.extend(bytes);
        }
        for o in offsets {
            v.extend(o.to_be_bytes());
        }
        v.extend(cov);
        v.extend(body);
        v
    }

    #[test]
    fn multiple_expands_with_shared_cluster_span() {
        let data = build_gsub(&[(2, 0, multiple_fmt1(&[10], &[vec![11, 12, 13]]))]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 5)];
        seg[0].byte_end = 7;
        let mut state = ExecState::new(ExecutionBudget::default(), 1);
        let mut adv = |_f: super::super::FontId, g: GlyphId| g.0 as f32;
        apply_program(&mut seg, 0, 1, &program, &mut state, &mut adv, None);
        assert_eq!(seg.len(), 3);
        assert_eq!(
            seg.iter().map(|i| i.id.0).collect::<Vec<_>>(),
            vec![11, 12, 13]
        );
        assert!(seg.iter().all(|i| i.byte_index == 5 && i.byte_end == 7));
        assert_eq!(seg[1].advance, 12.0);
        assert_eq!(state.output_glyphs, 3);
    }

    #[test]
    fn multiple_budget_abort_leaves_stream_untouched() {
        let data = build_gsub(&[(2, 0, multiple_fmt1(&[10], &[vec![11, 12]]))]);
        let program = program_for(&data);
        let mut seg = vec![item(10, 0)];
        let mut state = ExecState::new(
            ExecutionBudget {
                max_operations: 1_000_000,
                max_depth: 8,
                max_output_glyphs: 1,
            },
            1,
        );
        let mut adv = |_f: super::super::FontId, _g: GlyphId| 1.0;
        apply_program(&mut seg, 0, 1, &program, &mut state, &mut adv, None);
        assert_eq!(seg.len(), 1);
        assert_eq!(seg[0].id.0, 10);
    }
}
