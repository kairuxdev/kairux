//! Unicode 15.0.0 canonical normalization (UAX #15, KTE.1B):
//! recursive canonical decomposition, canonical ordering by
//! Canonical Combining Class, canonical composition (with
//! Full_Composition_Exclusion filtering baked into the
//! generated pair table) and algorithmic Hangul handling.
//!
//! Data comes from `unicode_norm_tables` (generated
//! from the vendored official 15.0.0 UCD). Compatibility decompositions are never
//! applied. This module is crate-internal: the shaping
//! pipeline uses annotated scalars carrying original UTF-8
//! byte ranges (source preservation), while the string
//! helpers serve tests and diagnostics.

use super::unicode_norm_tables::{
    CCC_RANGES, COMPOSE_PAIRS, DECOMP_KEYS, DECOMP_VALUES, NFC_QC_NO_RANGES, NFD_QC_NO_RANGES,
};

/// Hangul syllable algorithm constants (UAX #15 §3.12 table).
const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT; // 588
const S_COUNT: u32 = N_COUNT * L_COUNT; // 11172

/// Maximum recursion depth for canonical decomposition.
/// The generated 15.0.0 DAG measures depth 3 (plus one
/// algorithmic Hangul level); 8 is a defensive bound that
/// valid data can never approach.
const MAX_DECOMP_DEPTH: u32 = 8;

/// A scalar plus its half-open range in the original UTF-8
/// source. Decomposition pieces inherit the parent range;
/// a composed scalar spans the union of its inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NormScalar {
    pub ch: char,
    pub start: u32,
    pub end: u32,
}

impl NormScalar {
    pub(crate) fn new(ch: char, start: u32, end: u32) -> Self {
        Self { ch, start, end }
    }
}

/// Puts the marks of each letter in the order fonts expect.
/// Canonical order (NFC) has shadda after the vowel signs, and
/// the Hebrew points before the dots inside the letter, but
/// they are drawn from the letter outwards.
pub(super) fn order_marks(glyphs: &mut [super::gsub::GlyphItem]) {
    for index in 1..glyphs.len() {
        let mut at = index;
        while at > 0 {
            let (previous, class) = (
                drawing_class(glyphs[at - 1].character),
                drawing_class(glyphs[at].character),
            );
            if class == 0 || previous <= class {
                break;
            }
            glyphs.swap(at - 1, at);
            at -= 1;
        }
    }
}

fn drawing_class(character: char) -> u8 {
    match canonical_combining_class(character) {
        // Hebrew: shin and sin dots, dagesh, rafe and holam,
        // then the vowels.
        24 => 10,
        25 => 11,
        21 => 12,
        23 => 13,
        19 => 14,
        class @ 11..=13 => class + 4,
        class @ 15..=18 => class + 3,
        10 => 22,
        14 => 23,
        20 => 24,
        22 => 25,
        // Arabic: shadda, then the vowel signs.
        33 => 27,
        class @ 27..=32 => class + 1,
        class => class,
    }
}

/// Splits Thai and Lao AM into its ring and its vowel, with the
/// ring under any tone mark typed before it.
pub(super) fn split_am(cluster: &str, start: usize) -> Option<Vec<NormScalar>> {
    if !cluster.contains(['\u{0E33}', '\u{0EB3}']) {
        return None;
    }
    let mut out: Vec<NormScalar> = Vec::with_capacity(cluster.len());
    for (at, character) in cluster.char_indices() {
        let from = (start + at) as u32;
        let to = from + character.len_utf8() as u32;
        let (ring, vowel) = match character {
            '\u{0E33}' => ('\u{0E4D}', '\u{0E32}'),
            '\u{0EB3}' => ('\u{0ECD}', '\u{0EB2}'),
            _ => {
                out.push(NormScalar::new(character, from, to));
                continue;
            }
        };
        let above = |scalar: &NormScalar| {
            matches!(
                scalar.ch,
                '\u{0E31}' | '\u{0E34}'..='\u{0E37}' | '\u{0E3B}' | '\u{0E47}'..='\u{0E4E}'
                    | '\u{0EB1}' | '\u{0EB4}'..='\u{0EB7}' | '\u{0EBB}' | '\u{0EC8}'..='\u{0ECD}'
            )
        };
        let marks = out.iter().rev().take_while(|scalar| above(scalar)).count();
        out.insert(out.len() - marks, NormScalar::new(ring, from, to));
        out.push(NormScalar::new(vowel, from, to));
    }
    Some(out)
}

/// Whether canonical normalization can change how the
/// character is drawn, alone or with its neighbours.
pub(super) fn may_normalize(ch: char) -> bool {
    canonical_combining_class(ch) != 0
        || has_canonical_decomposition(ch)
        || matches!(ch, '\u{1100}'..='\u{11FF}' | '\u{0E33}' | '\u{0EB3}')
}

/// Canonical combining class (0 when unlisted).
pub(crate) fn canonical_combining_class(ch: char) -> u8 {
    let cp = ch as u32;
    match CCC_RANGES.binary_search_by(|&(s, e, _)| {
        if cp < s {
            std::cmp::Ordering::Greater
        } else if cp > e {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Equal
        }
    }) {
        Ok(i) => CCC_RANGES[i].2,
        Err(_) => 0,
    }
}

/// Direct (non-recursive) canonical decomposition targets
/// from the generated table; Hangul syllables return `None`
/// here (algorithmic, see `decompose_hangul`).
fn direct_decomposition(cp: u32) -> Option<&'static [u32]> {
    match DECOMP_KEYS.binary_search_by(|&(k, _, _)| k.cmp(&cp)) {
        Ok(i) => {
            let (_, offset, len) = DECOMP_KEYS[i];
            let start = offset as usize;
            Some(&DECOMP_VALUES[start..start + len as usize])
        }
        Err(_) => None,
    }
}

/// Hangul syllable decomposition: `None` outside the
/// algorithmic syllable block.
fn decompose_hangul(cp: u32) -> Option<(char, char, Option<char>)> {
    if !(S_BASE..S_BASE + S_COUNT).contains(&cp) {
        return None;
    }
    let s_index = cp - S_BASE;
    let l = L_BASE + s_index / N_COUNT;
    let v = V_BASE + (s_index % N_COUNT) / T_COUNT;
    let t = s_index % T_COUNT;
    let to_char = |c: u32| char::from_u32(c).expect("Hangul jamo are valid scalars");
    let trail = if t == 0 {
        None
    } else {
        Some(to_char(T_BASE + t))
    };
    Some((to_char(l), to_char(v), trail))
}

/// Hangul composition of an (L, V) or (LV, T) pair.
fn compose_hangul(a: char, b: char) -> Option<char> {
    let a = a as u32;
    let b = b as u32;
    if (L_BASE..L_BASE + L_COUNT).contains(&a) && (V_BASE..V_BASE + V_COUNT).contains(&b) {
        let index = (a - L_BASE) * N_COUNT + (b - V_BASE) * T_COUNT;
        return char::from_u32(S_BASE + index);
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&a)
        && (a - S_BASE).is_multiple_of(T_COUNT)
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&b)
    {
        return char::from_u32(a + (b - T_BASE));
    }
    None
}

/// Composition of one (starter, combining) pair: Hangul
/// algorithm first, then the generated pair table (which
/// already excludes Full_Composition_Exclusion composites).
fn compose_pair(a: char, b: char) -> Option<char> {
    if let Some(c) = compose_hangul(a, b) {
        return Some(c);
    }
    let key = (a as u32, b as u32);
    match COMPOSE_PAIRS.binary_search_by(|&(x, y, _)| (x, y).cmp(&key)) {
        Ok(i) => char::from_u32(COMPOSE_PAIRS[i].2),
        Err(_) => None,
    }
}

/// Whether the scalar can expand under canonical
/// decomposition (table or Hangul algorithmic). Used as the
/// shaping fast-path gate together with `ccc != 0`.
pub(crate) fn has_canonical_decomposition(ch: char) -> bool {
    let cp = ch as u32;
    (S_BASE..S_BASE + S_COUNT).contains(&cp) || direct_decomposition(cp).is_some()
}

/// Whether any scalar fails the NFC quick check (= N).
/// Y/M results do not skip normalization (M means the
/// answer depends on context); N ranges only let callers
/// prove non-normalized input cheaply.
pub(crate) fn nfc_quick_no(ch: char) -> bool {
    in_ranges(NFC_QC_NO_RANGES, ch as u32)
}

/// Whether any scalar fails the NFD quick check (= N).
pub(crate) fn nfd_quick_no(ch: char) -> bool {
    in_ranges(NFD_QC_NO_RANGES, ch as u32)
}

fn in_ranges(ranges: &[(u32, u32)], cp: u32) -> bool {
    ranges
        .binary_search_by(|&(s, e)| {
            if cp < s {
                std::cmp::Ordering::Greater
            } else if cp > e {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// Output sink for decomposition (heap Vec or fixed stack
/// buffer; the stack path lets shaping evaluate small
/// grapheme clusters with zero allocation).
trait ScalarSink {
    fn push_item(&mut self, item: NormScalar);
    fn len(&self) -> usize;
}

impl ScalarSink for Vec<NormScalar> {
    fn push_item(&mut self, item: NormScalar) {
        self.push(item);
    }
    fn len(&self) -> usize {
        Vec::len(self)
    }
}

struct StackSink<'a> {
    buf: &'a mut [NormScalar],
    len: usize,
}

impl ScalarSink for StackSink<'_> {
    fn push_item(&mut self, item: NormScalar) {
        // Callers pass a cap no larger than the buffer and
        // check `len() > cap` after every push; the guard
        // here is belt-and-braces against a stale cap.
        if self.len < self.buf.len() {
            self.buf[self.len] = item;
            self.len += 1;
        }
    }
    fn len(&self) -> usize {
        self.len
    }
}

/// Recursive canonical decomposition of one annotated
/// scalar into `out`; false when the depth bound or the
/// caller's output cap is exceeded (checked per push, so
/// at most one scalar past the cap is ever produced).
fn decompose_one<S: ScalarSink>(
    ch: char,
    start: u32,
    end: u32,
    depth: u32,
    cap: usize,
    out: &mut S,
) -> bool {
    if depth > MAX_DECOMP_DEPTH {
        return false;
    }
    let cp = ch as u32;
    if let Some((l, v, t)) = decompose_hangul(cp) {
        for piece in [l, v].into_iter().chain(t) {
            out.push_item(NormScalar::new(piece, start, end));
            if out.len() > cap {
                return false;
            }
        }
        return true;
    }
    match direct_decomposition(cp) {
        None => {
            out.push_item(NormScalar::new(ch, start, end));
            out.len() <= cap
        }
        Some(targets) => {
            for &target in targets {
                let piece = match char::from_u32(target) {
                    Some(c) => c,
                    None => return false,
                };
                if !decompose_one(piece, start, end, depth + 1, cap, out) {
                    return false;
                }
            }
            true
        }
    }
}

/// Stable canonical ordering (UAX #15): within each run of
/// non-starters following a starter (or at the start), sort
/// by combining class preserving relative order of equals.
/// Runs are sorted with the stable merge sort (O(n log n));
/// there is no quadratic path on adversarial sequences.
fn canonical_order(items: &mut [NormScalar]) {
    let mut start = 0;
    while start < items.len() {
        let mut end = start + 1;
        while end < items.len() && canonical_combining_class(items[end].ch) != 0 {
            end += 1;
        }
        let sort_from = if canonical_combining_class(items[start].ch) == 0 {
            start + 1
        } else {
            start
        };
        items[sort_from..end].sort_by_key(|item| canonical_combining_class(item.ch));
        start = end;
    }
}

/// Full NFD of annotated input: recursive canonical
/// decomposition followed by canonical ordering. `cap` is
/// the maximum output scalar count (validated by the
/// caller before allocation); `None` on overflow.
pub(crate) fn decompose_annotated(input: &[NormScalar], cap: usize) -> Option<Vec<NormScalar>> {
    let mut out: Vec<NormScalar> = Vec::with_capacity(input.len().min(cap));
    for item in input {
        if !decompose_one(item.ch, item.start, item.end, 0, cap, &mut out) {
            return None;
        }
        if out.len() > cap {
            return None;
        }
    }
    canonical_order(&mut out);
    Some(out)
}

/// NFD into a fixed stack buffer: the decomposed length,
/// or `None` when it exceeds the buffer (callers fall back
/// to the heap path). No allocation.
pub(crate) fn decompose_stack(input: &[NormScalar], buf: &mut [NormScalar]) -> Option<usize> {
    let mut sink = StackSink { buf, len: 0 };
    for item in input {
        if !decompose_one(item.ch, item.start, item.end, 0, sink.buf.len(), &mut sink) {
            return None;
        }
    }
    canonical_order(&mut sink.buf[..sink.len]);
    Some(sink.len)
}

/// NFC composition (UAX #15 D117) in place over
/// canonically ordered decomposed input: returns the new
/// length (consumed scalars are compacted away). A
/// combining scalar composes with the last starter only
/// when it is not blocked (previous combining class is 0
/// or lower than this scalar's) and a composition pair
/// exists. Composed scalars span the union of both source
/// ranges. The write index never passes the read index,
/// so in-place compaction is sound. `accept` can refuse a
/// composite, for example one that the font does not have.
pub(crate) fn compose_in_place(
    items: &mut [NormScalar],
    mut accept: impl FnMut(char) -> bool,
) -> usize {
    let mut write = 0usize;
    let mut starter: Option<usize> = None;
    let mut last_cc: u8 = 0;
    for r in 0..items.len() {
        let item = items[r];
        let cc = canonical_combining_class(item.ch);
        if let Some(si) = starter
            && (last_cc == 0 || last_cc < cc)
            && let Some(composite) = compose_pair(items[si].ch, item.ch)
            && accept(composite)
        {
            items[si].ch = composite;
            items[si].start = items[si].start.min(item.start);
            items[si].end = items[si].end.max(item.end);
            continue;
        }
        items[write] = item;
        if cc == 0 {
            starter = Some(write);
            last_cc = 0;
        } else {
            last_cc = cc;
        }
        write += 1;
    }
    write
}

/// NFC composition of canonically ordered decomposed input.
pub(crate) fn compose_annotated(input: &[NormScalar]) -> Vec<NormScalar> {
    let mut out: Vec<NormScalar> = input.to_vec();
    let len = compose_in_place(&mut out, |_| true);
    out.truncate(len);
    out
}

/// Annotated scalars of a string with UTF-8 byte ranges.
pub(crate) fn annotate(text: &str) -> Vec<NormScalar> {
    text.char_indices()
        .map(|(i, ch)| NormScalar::new(ch, i as u32, (i + ch.len_utf8()) as u32))
        .collect()
}

/// NFD of a string (allocation bounded by the same caps as
/// the annotated path).
pub(crate) fn nfd_str(text: &str) -> String {
    let input = annotate(text);
    match decompose_annotated(&input, expansion_cap(input.len())) {
        Some(items) => items.iter().map(|i| i.ch).collect(),
        None => text.to_owned(),
    }
}

/// NFC of a string: NFD (decompose + order) then compose.
pub(crate) fn nfc_str(text: &str) -> String {
    let input = annotate(text);
    match decompose_annotated(&input, expansion_cap(input.len())) {
        Some(items) => compose_annotated(&items).iter().map(|i| i.ch).collect(),
        None => text.to_owned(),
    }
}

/// Output scalar cap for `input_len` scalars. The measured
/// maximum full expansion in the generated 15.0.0 table is
/// 4 per scalar; 8x plus slack is a defensive bound that
/// valid data never reaches.
pub(crate) fn expansion_cap(input_len: usize) -> usize {
    input_len.saturating_mul(8).saturating_add(16)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scalars(text: &str) -> Vec<char> {
        text.chars().collect()
    }

    #[test]
    fn combining_classes_match_unicode_data() {
        assert_eq!(canonical_combining_class('a'), 0);
        assert_eq!(canonical_combining_class('\u{0308}'), 230);
        assert_eq!(canonical_combining_class('\u{0327}'), 202);
        assert_eq!(canonical_combining_class('\u{0345}'), 240);
        assert_eq!(canonical_combining_class('\u{1100}'), 0);
        assert!(has_canonical_decomposition('\u{00F6}'));
        assert!(has_canonical_decomposition('\u{AC00}'));
        assert!(!has_canonical_decomposition('a'));
        assert!(
            nfc_quick_no('\u{0340}'),
            "U+0340 is NFC_QC=N in 15.0.0 data"
        );
        assert!(
            nfd_quick_no('\u{00C5}'),
            "U+00C5 is NFD_QC=N in 15.0.0 data"
        );
        assert!(!nfc_quick_no('a'));
    }

    #[test]
    fn decomposition_and_composition_roundtrip_with_ranges() {
        // o + combining diaeresis (bytes 0..1, 1..3).
        let input = annotate("o\u{0308}");
        let decomposed = decompose_annotated(&input, expansion_cap(input.len())).unwrap();
        assert_eq!(decomposed, input, "already fully decomposed");
        let composed = compose_annotated(&decomposed);
        assert_eq!(composed.len(), 1);
        assert_eq!(composed[0].ch, '\u{00F6}');
        assert_eq!((composed[0].start, composed[0].end), (0, 3));
        // Reverse: precomposed decomposes with inherited ranges.
        let pre = annotate("\u{00F6}");
        let back = decompose_annotated(&pre, expansion_cap(pre.len())).unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].ch, 'o');
        assert_eq!(back[1].ch, '\u{0308}');
        assert!(back.iter().all(|i| (i.start, i.end) == (0, 2)));
    }

    #[test]
    fn recursive_decomposition_depth() {
        // U+212B ANGSTROM -> U+00C5 -> A + U+030A (depth 2).
        assert_eq!(nfd_str("\u{212B}"), "A\u{030A}");
        assert_eq!(nfc_str("\u{212B}"), "\u{00C5}");
        // U+1F9B? no: U+FB00 is compatibility (ff ligature) and
        // must never expand canonically.
        assert_eq!(nfd_str("\u{FB00}"), "\u{FB00}");
        assert_eq!(nfc_str("\u{FB00}"), "\u{FB00}");
    }

    #[test]
    fn canonical_ordering_is_stable_and_by_class() {
        // ccc 230 before 202 in input; NFD reorders to 202, 230.
        assert_eq!(nfd_str("a\u{0308}\u{0327}"), "a\u{0327}\u{0308}");
        // Equal classes keep relative order (both 230).
        assert_eq!(nfd_str("a\u{0300}\u{0308}"), "a\u{0300}\u{0308}");
        // Leading marks order among themselves.
        assert_eq!(nfd_str("\u{0308}\u{0327}a"), "\u{0327}\u{0308}a");
        // Multiple starters: ordering never crosses a starter.
        assert_eq!(nfd_str("a\u{0308}b\u{0327}"), "a\u{0308}b\u{0327}");
        // Long adversarial run stays correct (and fast).
        let mut long = String::from("a");
        for _ in 0..500 {
            long.push('\u{0308}');
            long.push('\u{0327}');
        }
        let ordered = nfd_str(&long);
        assert_eq!(ordered.chars().nth(1), Some('\u{0327}'));
        assert_eq!(ordered.chars().nth(1000), Some('\u{0308}'));
    }

    #[test]
    fn composition_blocking_and_exclusions() {
        // a + acute(230) + dotbelow(220) reorders to
        // a + dotbelow + acute; a+dotbelow composes to
        // U+1EA1 and acute cannot then compose on it.
        assert_eq!(nfc_str("a\u{0301}\u{0323}"), "\u{1EA1}\u{0301}");
        // Singleton decomposition U+0958 decomposes but never
        // recomposes (Full_Composition_Exclusion).
        assert_eq!(nfd_str("\u{0958}"), "\u{0915}\u{093C}");
        // Excluded from composition, so NFC leaves it decomposed.
        assert_eq!(nfc_str("\u{0958}"), "\u{0915}\u{093C}");
        // Non-starter decomposition U+0344 (dialytika tonos)
        // decomposes to two marks and never recomposes.
        assert_eq!(nfd_str("\u{0344}"), "\u{0308}\u{0301}");
        assert_eq!(nfc_str("\u{0344}"), "\u{0308}\u{0301}");
    }

    #[test]
    fn hangul_algorithmic_roundtrips_and_boundaries() {
        // First syllable AC00 = L1100 + V1161.
        assert_eq!(nfd_str("\u{AC00}"), "\u{1100}\u{1161}");
        assert_eq!(nfc_str("\u{1100}\u{1161}"), "\u{AC00}");
        // LV + T: AC00 + 11A8 -> AC01.
        assert_eq!(nfc_str("\u{1100}\u{1161}\u{11A8}"), "\u{AC01}");
        // Last syllable D7A3 = L1112 + V1175 + T11C2.
        assert_eq!(nfd_str("\u{D7A3}"), "\u{1112}\u{1175}\u{11C2}");
        assert_eq!(nfc_str("\u{1112}\u{1175}\u{11C2}"), "\u{D7A3}");
        // Bare vowel + trailing jamo do not compose.
        assert_eq!(nfc_str("\u{1161}\u{11A8}"), "\u{1161}\u{11A8}");
        // L + T without vowel does not compose.
        assert_eq!(nfc_str("\u{1100}\u{11A8}"), "\u{1100}\u{11A8}");
    }

    #[test]
    fn nfc_nfd_idempotent_and_mutually_consistent() {
        for sample in [
            "hello",
            "o\u{0308}",
            "\u{00F6}",
            "a\u{0301}\u{0327}\u{0958}",
            "\u{1100}\u{1161}\u{11A8}abc\u{212B}",
            "\u{0391}\u{0301}\u{0308}plain",
        ] {
            let nfc = nfc_str(sample);
            let nfd = nfd_str(sample);
            assert_eq!(nfc_str(&nfc), nfc, "NFC idempotent: {sample:?}");
            assert_eq!(nfd_str(&nfd), nfd, "NFD idempotent: {sample:?}");
            assert_eq!(nfc_str(&nfd), nfc, "NFC(NFD(x)) = NFC(x): {sample:?}");
            assert_eq!(nfd_str(&nfc), nfd, "NFD(NFC(x)) = NFD(x): {sample:?}");
        }
    }

    #[test]
    fn expansion_cap_rejects_overflow() {
        let input = annotate("\u{00F6}\u{00F6}\u{00F6}");
        assert!(decompose_annotated(&input, 3).is_none());
        assert!(decompose_annotated(&input, expansion_cap(input.len())).is_some());
    }

    /// Full Unicode 15.0.0 NormalizationTest.txt conformance
    /// for the implemented NFC/NFD contracts. Columns c4/c5
    /// (NFKC/NFKD) are compatibility forms and excluded:
    /// approximately 19k records, 10 assertions per record
    /// (including canonical relations over the NFKC/NFKD
    /// columns c4/c5, without implementing them).
    #[test]
    fn unicode_normalization_test_corpus() {
        const CORPUS: &str = include_str!("../../../scripts/ucd/15.0.0/NormalizationTest.txt");
        let mut records = 0usize;
        let mut failures: Vec<String> = Vec::new();
        let parse = |field: &str| -> String {
            field
                .split_whitespace()
                .map(|tok| {
                    let cp = u32::from_str_radix(tok, 16).expect("hex scalar");
                    char::from_u32(cp).expect("valid scalar in corpus")
                })
                .collect()
        };
        for line in CORPUS.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() || line.starts_with('@') {
                continue;
            }
            let cols: Vec<&str> = line.trim_end_matches(';').split(';').collect();
            assert_eq!(cols.len(), 5, "corpus columns: {line}");
            records += 1;
            let c1 = parse(cols[0]);
            let c2 = parse(cols[1]);
            let c3 = parse(cols[2]);
            let c4 = parse(cols[3]);
            let c5 = parse(cols[4]);
            // Canonical relations over all five columns:
            // c2=NFC(c1), c3=NFD(c1)=NFD(c2), c4=NFKC(c1)
            // is NFC-stable, c5=NFKD(c1) is NFD-stable, and
            // canonical normalization maps between them
            // without implementing compatibility forms.
            let checks = [
                (nfc_str(&c1), &c2, "NFC(c1)=c2"),
                (nfc_str(&c2), &c2, "NFC(c2)=c2"),
                (nfd_str(&c1), &c3, "NFD(c1)=c3"),
                (nfd_str(&c2), &c3, "NFD(c2)=c3"),
                (nfd_str(&c3), &c3, "NFD(c3)=c3"),
                (nfc_str(&c3), &c2, "NFC(c3)=c2"),
                (nfc_str(&c4), &c4, "NFC(c4)=c4"),
                (nfd_str(&c4), &c5, "NFD(c4)=c5"),
                (nfc_str(&c5), &c4, "NFC(c5)=c4"),
                (nfd_str(&c5), &c5, "NFD(c5)=c5"),
            ];
            for (got, want, label) in checks {
                if &got != want && failures.len() < 5 {
                    let hex = |s: &str| -> String {
                        s.chars()
                            .map(|c| format!("{:04X}", c as u32))
                            .collect::<Vec<_>>()
                            .join(" ")
                    };
                    failures.push(format!(
                        "{label} input=[{}] got=[{}] want=[{}]",
                        hex(&c1),
                        hex(&got),
                        hex(want)
                    ));
                }
            }
        }
        assert!(records > 15_000, "corpus records parsed: {records}");
        assert!(
            failures.is_empty(),
            "conformance failures:\n{}",
            failures.join("\n")
        );
        eprintln!("NormalizationTest 15.0.0: {records} records, 10 assertions each, 0 failures");
    }

    /// Scalar-space sweep (KTE.4 §19 residual): the corpus
    /// cannot enumerate every scalar, so sample the whole
    /// scalar space deterministically (stride 97 over
    /// 0..=0x10FFFF, skipping surrogates) plus explicit
    /// unassigned/noncharacter/private-use edges, and
    /// verify the canonical relations for single scalars.
    #[test]
    fn scalar_space_sweep_relations() {
        let mut checked = 0usize;
        let mut check = |cp: u32| {
            let Some(ch) = char::from_u32(cp) else {
                return;
            };
            checked += 1;
            let s = ch.to_string();
            let nfc = nfc_str(&s);
            let nfd = nfd_str(&s);
            assert_eq!(nfc_str(&nfc), nfc, "NFC idempotent U+{cp:04X}");
            assert_eq!(nfd_str(&nfd), nfd, "NFD idempotent U+{cp:04X}");
            assert_eq!(nfc_str(&nfd), nfc, "NFC(NFD) U+{cp:04X}");
            assert_eq!(nfd_str(&nfc), nfd, "NFD(NFC) U+{cp:04X}");
        };
        let mut cp = 0u32;
        while cp <= 0x10FFFF {
            check(cp);
            cp += 97;
        }
        for edge in [
            0x0378, 0x0379, 0x0380, 0x0530, 0x0897, 0x1C88, 0x2FE0, 0x31EF, 0xE000, 0xF8FF, 0xFDD0,
            0xFDEF, 0xFFFE, 0xFFFF, 0x10000, 0x1FFFE, 0xE0001, 0xE0020, 0xE01EF, 0x10FFFE,
            0x10FFFF,
        ] {
            check(edge);
        }
        assert!(checked > 10_000, "sweep coverage: {checked}");
        eprintln!("scalar sweep: {checked} scalars, relations hold");
    }

    #[test]
    fn annotated_ranges_cover_source() {
        let items = annotate("aé\u{0308}b");
        assert_eq!(scalars("aé\u{0308}b").len(), items.len());
        assert_eq!(items[1].ch, 'é');
        assert_eq!((items[1].start, items[1].end), (1, 3));
        assert_eq!((items[3].start, items[3].end), (5, 6));
    }
}
