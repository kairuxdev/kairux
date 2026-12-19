//! Deterministic mutation smoke for the font parser
//! (production-hardening, IMP-0 follow-up).
//!
//! The own TrueType parser is the largest untrusted-input
//! surface in the framework (system font discovery feeds
//! arbitrary files into it). This harness mutates real
//! TTF seeds with a fixed-seed PRNG (no external crates,
//! no libFuzzer dependency) and asserts the parser's
//! contract on every input: it always returns (Ok with
//! in-budget metrics, or Err) and never panics, aborts,
//! or allocates unboundedly. Runs in the normal test
//! suite; iteration count is bounded so CI stays fast.
//! For continuous deep fuzzing, point cargo-fuzz/libFuzzer
//! at the same entry points when available.

use kairux::typography::{Font, FontFamily, FontParser};

/// SplitMix64: tiny deterministic PRNG (public-domain
/// algorithm), enough for mutation diversity.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut data = seed.to_vec();
    let mutations = 1 + rng.below(24);
    for _ in 0..mutations {
        if data.is_empty() {
            break;
        }
        match rng.below(5) {
            0 => {
                let at = rng.below(data.len());
                data[at] = rng.next() as u8;
            }
            1 => {
                let at = rng.below(data.len());
                let len = 1 + rng.below(16);
                for i in at..(at + len).min(data.len()) {
                    data[i] = rng.next() as u8;
                }
            }
            2 => {
                // Truncation at a random boundary.
                let keep = rng.below(data.len());
                data.truncate(keep);
            }
            3 => {
                // Zero-fill a span (exercises offset tables).
                let at = rng.below(data.len());
                let len = 1 + rng.below(32);
                for i in at..(at + len).min(data.len()) {
                    data[i] = 0;
                }
            }
            _ => {
                // 0xFF-fill a span (exercises signed fields).
                let at = rng.below(data.len());
                let len = 1 + rng.below(8);
                for i in at..(at + len).min(data.len()) {
                    data[i] = 0xFF;
                }
            }
        }
    }
    data
}

fn exercise(data: &[u8]) {
    // Contract: parse returns Ok/Err, never panics. If it
    // returns Ok, the parsed metrics must be in budget.
    let font = Font::new(FontFamily::Roboto, data.to_vec());
    if let Ok(parsed) = FontParser::parse(&font) {
        let metrics = parsed.metrics();
        assert!((16..=16384).contains(&metrics.units_per_em));
        assert!(metrics.glyph_count > 0);
    }
}

#[test]
fn font_parser_survives_deterministic_mutations() {
    let seeds: [&[u8]; 2] = [
        include_bytes!("../lib/assets/fonts/Roboto/static/Roboto-Regular.ttf"),
        include_bytes!("../lib/assets/fonts/Roboto/static/Roboto-Bold.ttf"),
    ];
    // Sanity: seeds themselves parse.
    for seed in seeds {
        let font = Font::new(FontFamily::Roboto, seed.to_vec());
        assert!(FontParser::parse(&font).is_ok(), "seed must parse");
    }

    let mut rng = Rng(0xC0FF_EE12_3456_789A);
    let total = 4_000usize;
    for i in 0..total {
        let seed = seeds[rng.below(seeds.len())];
        let mutated = mutate(&mut rng, seed);
        exercise(&mutated);
        // Also exercise header-only corruptions of the
        // offsets the parser trusts first (sfnt directory).
        if i % 97 == 0 && mutated.len() > 64 {
            let mut head = mutated.clone();
            for slot in head.iter_mut().take(12).skip(4) {
                *slot = 0xFF;
            }
            exercise(&head);
        }
    }
}
