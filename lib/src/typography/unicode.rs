//! Extended grapheme cluster segmentation (UAX #29).
//!
//! The canonical Unicode segmentation for the whole
//! framework: editing (cursor/selection/deletion), text
//! layout (line-break opportunities) and shaping all consume
//! these boundaries so they can never disagree. Property
//! tables are pinned to Unicode 15.0.0 (see
//! `unicode_tables`).

use super::unicode_tables::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Gcb {
    Control,
    Cr,
    Extend,
    L,
    Lf,
    Lv,
    Lvt,
    Prepend,
    RegionalIndicator,
    SpacingMark,
    T,
    V,
    Zwj,
    Other,
}

/// Clamps `offset` to `[0, len]` and lowers it to the preceding boundary.
pub fn clamp_to_boundary(text: &str, offset: usize) -> usize {
    let mut clamped = offset.min(text.len());
    while clamped > 0 && !text.is_char_boundary(clamped) {
        clamped -= 1;
    }
    clamped
}

fn in_ranges(table: &[(u32, u32)], cp: u32) -> bool {
    // Sorted, non-overlapping ranges: binary search by start.
    let mut lo = 0usize;
    let mut hi = table.len();
    while lo < hi {
        let mid = (lo + hi) / 2;
        let (start, end) = table[mid];
        if cp < start {
            hi = mid;
        } else if cp > end {
            lo = mid + 1;
        } else {
            return true;
        }
    }
    false
}

fn gcb_class(character: char) -> Gcb {
    let cp = character as u32;
    if in_ranges(EXTEND, cp) {
        Gcb::Extend
    } else if in_ranges(CONTROL, cp) {
        Gcb::Control
    } else if in_ranges(CR, cp) {
        Gcb::Cr
    } else if in_ranges(LF, cp) {
        Gcb::Lf
    } else if in_ranges(HANGUL_L, cp) {
        Gcb::L
    } else if in_ranges(HANGUL_V, cp) {
        Gcb::V
    } else if in_ranges(HANGUL_T, cp) {
        Gcb::T
    } else if in_ranges(HANGUL_LV, cp) {
        Gcb::Lv
    } else if in_ranges(HANGUL_LVT, cp) {
        Gcb::Lvt
    } else if in_ranges(PREPEND, cp) {
        Gcb::Prepend
    } else if in_ranges(REGIONAL_INDICATOR, cp) {
        Gcb::RegionalIndicator
    } else if in_ranges(SPACING_MARK, cp) {
        Gcb::SpacingMark
    } else if in_ranges(ZWJ, cp) {
        Gcb::Zwj
    } else {
        Gcb::Other
    }
}

fn is_extended_pictographic(character: char) -> bool {
    in_ranges(EXTENDED_PICTOGRAPHIC, character as u32)
}

/// Whether a grapheme cluster shows as an emoji and not as text
/// (UTS #51): by default, or because of a variation selector, a
/// skin tone, a keycap or the emoji it is joined with.
pub(super) fn is_emoji(cluster: &str) -> bool {
    let mut rest = cluster.chars();
    let Some(first) = rest.next() else {
        return false;
    };
    if !in_ranges(EMOJI, first as u32) {
        return false;
    }
    match rest.clone().next() {
        Some('\u{FE0E}') => false,
        Some('\u{FE0F}' | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}') => true,
        Some('\u{200D}') => rest.nth(1).is_some_and(is_extended_pictographic),
        _ => in_ranges(EMOJI_PRESENTATION, first as u32),
    }
}

/// Byte offsets of every extended grapheme cluster boundary in
/// `text`, including 0 and `text.len()`.
pub fn grapheme_boundaries(text: &str) -> Vec<usize> {
    let chars: Vec<(usize, char, Gcb)> = text
        .char_indices()
        .map(|(index, ch)| (index, ch, gcb_class(ch)))
        .collect();
    let mut boundaries = vec![0];
    if chars.is_empty() {
        return boundaries;
    }
    // Regional indicators since the last break (GB12/GB13):
    // a break between two RIs happens only after an even count.
    let mut ri_since_break = usize::from(chars[0].2 == Gcb::RegionalIndicator);
    for i in 1..chars.len() {
        let prev = chars[i - 1].2;
        let curr = chars[i].2;
        let no_break = match (prev, curr) {
            // GB3: do not break CR x LF.
            (Gcb::Cr, Gcb::Lf) => true,
            // GB4/GB5: break after/before Control, CR, LF.
            (Gcb::Control | Gcb::Cr | Gcb::Lf, _) => false,
            (_, Gcb::Control | Gcb::Cr | Gcb::Lf) => false,
            // GB6: Hangul L syllable sequences.
            (Gcb::L, Gcb::L | Gcb::V | Gcb::Lv | Gcb::Lvt) => true,
            // GB7: LV/V syllables with V/T.
            (Gcb::Lv | Gcb::V, Gcb::V | Gcb::T) => true,
            // GB8: LVT/T syllables with T.
            (Gcb::Lvt | Gcb::T, Gcb::T) => true,
            // GB9: do not break before Extend or ZWJ.
            (_, Gcb::Extend | Gcb::Zwj) => true,
            // GB9a: do not break before SpacingMark.
            (_, Gcb::SpacingMark) => true,
            // GB9b: do not break after Prepend.
            (Gcb::Prepend, _) => true,
            // GB9c: consonant (extend | linker)* linker
            // (extend | linker)* × consonant.
            _ if super::indic_conjunct::kind(chars[i].1)
                == super::indic_conjunct::Kind::Consonant =>
            {
                use super::indic_conjunct::{Kind, kind};
                let mut j = i;
                let mut linker = false;
                while j > 0 {
                    j -= 1;
                    match kind(chars[j].1) {
                        Kind::Linker => linker = true,
                        Kind::Extend => {}
                        Kind::Consonant => break,
                        Kind::None => break,
                    }
                }
                linker && kind(chars[j].1) == Kind::Consonant
            }
            // GB11: emoji ZWJ sequence — ExtPict Extend* ZWJ x ExtPict.
            (Gcb::Zwj, _) if is_extended_pictographic(chars[i].1) => {
                let mut j = i - 1;
                let mut found = false;
                while j > 0 {
                    j -= 1;
                    if chars[j].2 == Gcb::Extend {
                        continue;
                    }
                    found = is_extended_pictographic(chars[j].1);
                    break;
                }
                found
            }
            // GB12/GB13: regional-indicator pairs.
            (Gcb::RegionalIndicator, Gcb::RegionalIndicator) => ri_since_break % 2 == 1,
            _ => false,
        };
        if !no_break {
            boundaries.push(chars[i].0);
            ri_since_break = 0;
        }
        if curr == Gcb::RegionalIndicator {
            ri_since_break += 1;
        }
    }
    boundaries.push(text.len());
    boundaries
}

/// First grapheme boundary strictly after `offset` (clamped
/// down to a char boundary first); `text.len()` at the end.
pub fn next_grapheme_boundary(text: &str, offset: usize) -> usize {
    let clamped = clamp_to_boundary(text, offset);
    for boundary in grapheme_boundaries(text) {
        if boundary > clamped {
            return boundary;
        }
    }
    text.len()
}

/// Last grapheme boundary strictly before `offset` (clamped
/// down to a char boundary first); 0 at the start.
pub fn prev_grapheme_boundary(text: &str, offset: usize) -> usize {
    let clamped = clamp_to_boundary(text, offset);
    let mut result = 0;
    for boundary in grapheme_boundaries(text) {
        if boundary >= clamped {
            break;
        }
        result = boundary;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_tables_match_the_pinned_data() {
        let data = include_str!("../../../scripts/ucd/15.0.0/emoji-data.txt");
        for (name, table) in [("Emoji", EMOJI), ("Emoji_Presentation", EMOJI_PRESENTATION)] {
            let mut expected = std::collections::BTreeSet::new();
            for line in data.lines() {
                let line = line.split('#').next().unwrap_or("");
                let Some((range, property)) = line.split_once(';') else {
                    continue;
                };
                if property.trim() == name {
                    let (first, last) = range
                        .trim()
                        .split_once("..")
                        .unwrap_or((range.trim(), range.trim()));
                    let parse = |hex| u32::from_str_radix(hex, 16).unwrap();
                    expected.extend(parse(first)..=parse(last));
                }
            }
            let actual: std::collections::BTreeSet<u32> = table
                .iter()
                .flat_map(|&(first, last)| first..=last)
                .collect();
            assert_eq!(actual, expected, "{name}");
        }
    }

    #[test]
    fn emoji_presentation_of_clusters() {
        for emoji in [
            "😀",
            "❤\u{FE0F}",
            "1\u{FE0F}\u{20E3}",
            "#\u{20E3}",
            "☝🏽",
            "🇨🇴",
            "👨\u{200D}👩\u{200D}👧",
            "❤\u{200D}🔥",
        ] {
            assert!(is_emoji(emoji), "{emoji:?}");
        }
        for text in [
            "1",
            "©",
            "❤",
            "a\u{FE0F}",
            "😀\u{FE0E}",
            "",
            "é",
            "1\u{0301}",
        ] {
            assert!(!is_emoji(text), "{text:?}");
        }
    }
}
