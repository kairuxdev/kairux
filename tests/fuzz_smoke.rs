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

use kairux::typography::{
    Font, FontFamily, FontManager, FontParser, FontWeight, GlyphId, LayoutConfig, Rasterizer,
    TextStyle,
};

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

const CFF2_SEED: &[u8] = include_bytes!("../lib/assets/fonts/NotoSansKR/NotoSansKR-VF-Subset.otf");
const GVAR_SEED: &[u8] = include_bytes!("../lib/assets/fonts/Roboto/Roboto-VF-Subset.ttf");
const CFF_SEED: &[u8] = include_bytes!("fixtures/fonts/NotoSansCJKkr-Subset.otf");

#[test]
fn font_parser_survives_deterministic_mutations() {
    let seeds: [&[u8]; 5] = [
        include_bytes!("../lib/assets/fonts/Roboto/static/Roboto-Regular.ttf"),
        include_bytes!("../lib/assets/fonts/Roboto/static/Roboto-Bold.ttf"),
        CFF_SEED,
        CFF2_SEED,
        GVAR_SEED,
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

/// Calls `check` with fonts where only the named tables are
/// damaged, so most of them still parse.
fn mutate_tables(
    seed: &[u8],
    tags: &[&[u8; 4]],
    rng: &mut Rng,
    rounds: usize,
    mut check: impl FnMut(Font, &mut Rng),
) {
    let field = |at: usize| u32::from_be_bytes(seed[at..at + 4].try_into().unwrap()) as usize;
    let count = usize::from(u16::from_be_bytes([seed[4], seed[5]]));
    let tables: Vec<(usize, usize)> = (0..count)
        .map(|table| 12 + table * 16)
        .filter(|&at| tags.iter().any(|tag| seed[at..at + 4] == tag[..]))
        .map(|at| (field(at + 8), field(at + 12)))
        .collect();
    assert_eq!(tables.len(), tags.len());

    for _ in 0..rounds {
        let mut data = seed.to_vec();
        for _ in 0..1 + rng.below(6) {
            let (start, length) = tables[rng.below(tables.len())];
            data[start + rng.below(length)] = rng.next() as u8;
        }
        let font = Font::new(FontFamily::Roboto, data).with_weight(FontWeight::Black);
        check(font, rng);
    }
}

/// Rasterizes every glyph of the damaged fonts. Returns how
/// many glyphs rendered and how many inputs or glyphs were
/// rejected.
fn rasterize_mutations(
    seed: &[u8],
    tags: &[&[u8; 4]],
    rounds: usize,
    rng_seed: u64,
) -> (usize, usize) {
    let (mut rendered, mut rejected) = (0usize, 0usize);
    mutate_tables(seed, tags, &mut Rng(rng_seed), rounds, |font, _| {
        let Ok(parser) = FontParser::parse(&font) else {
            rejected += 1;
            return;
        };
        for glyph in 0..parser.metrics().glyph_count {
            match Rasterizer::rasterize(&parser, GlyphId(glyph), 12.0) {
                Ok(_) => rendered += 1,
                Err(_) => rejected += 1,
            }
        }
    });
    (rendered, rejected)
}

// Both outcomes must happen for these harnesses to be useful.

#[test]
fn cff_interpreter_survives_deterministic_mutations() {
    let (rendered, rejected) =
        rasterize_mutations(CFF_SEED, &[b"CFF "], 3_000, 0x0DDB_1A5E_5BAD_5EED);
    assert!(rendered > 1_000 && rejected > 100, "{rendered} {rejected}");
}

#[test]
fn cff2_variations_survive_deterministic_mutations() {
    let (rendered, rejected) = rasterize_mutations(
        CFF2_SEED,
        &[b"CFF2", b"HVAR", b"fvar", b"avar"],
        3_000,
        0x5EED_0FF2_0DDB_A115,
    );
    assert!(rendered > 1_000 && rejected > 100, "{rendered} {rejected}");
}

#[test]
fn gvar_survives_deterministic_mutations() {
    let (rendered, rejected) = rasterize_mutations(
        GVAR_SEED,
        &[b"gvar", b"HVAR", b"fvar", b"glyf"],
        3_000,
        0x6A7A_5EED_0DDB_A115,
    );
    assert!(rendered > 1_000 && rejected > 100, "{rendered} {rejected}");
}

#[test]
fn color_layers_survive_deterministic_mutations() {
    let (rendered, rejected) = rasterize_mutations(
        include_bytes!("fixtures/fonts/KairuxColor-Test.ttf"),
        &[b"COLR", b"CPAL"],
        600,
        0xC010_5EED_0DDB_A115,
    );
    assert!(rendered > 1_000 && rejected > 100, "{rendered} {rejected}");
}

#[test]
fn color_bitmaps_survive_deterministic_mutations() {
    let (rendered, rejected) = rasterize_mutations(
        include_bytes!("fixtures/fonts/NotoColorEmoji-CBDT-Subset.ttf"),
        &[b"CBLC", b"CBDT"],
        60,
        0xCBD7_5EED_0DDB_A115,
    );
    assert!(rendered > 100 && rejected > 20, "{rendered} {rejected}");
}

/// Letters, signs and joiners of Devanagari in any order.
fn random_syllables(rng: &mut Rng) -> String {
    (0..1 + rng.below(24))
        .map(|_| match rng.below(8) {
            0 => '\u{094D}',
            1 => '\u{0930}',
            2 => '\u{093F}',
            3 => ['\u{200C}', '\u{200D}', '\u{093C}', ' '][rng.below(4)],
            _ => char::from_u32(0x0900 + rng.below(0x80) as u32).unwrap(),
        })
        .collect()
}

fn layout(font: Font, text: &str) -> bool {
    let mut manager = FontManager::new();
    let Ok(font) = manager.register(font) else {
        return false;
    };
    let config = LayoutConfig {
        max_width: Some(60.0),
        ..LayoutConfig::default()
    };
    manager
        .layout_with_font(font, text, &TextStyle::default(), &config)
        .is_ok()
}

const DEVANAGARI_SEED: &[u8] = include_bytes!("fixtures/fonts/NotoSansDevanagari-Regular.ttf");

#[test]
fn devanagari_shaper_accepts_any_order_of_signs() {
    let mut rng = Rng(0x0DEA_5EED_1234_5678);
    let mut manager = FontManager::new();
    let font = manager
        .register(Font::new(FontFamily::Roboto, DEVANAGARI_SEED))
        .unwrap();
    for _ in 0..3_000 {
        let text = random_syllables(&mut rng);
        let result = manager
            .layout_with_font(font, &text, &TextStyle::default(), &LayoutConfig::default())
            .unwrap();
        for glyph in result.layout.lines.iter().flat_map(|line| &line.glyphs) {
            assert!(text.is_char_boundary(glyph.byte_index), "{text:?}");
            assert!(glyph.x.is_finite() && glyph.y.is_finite(), "{text:?}");
        }
    }
}

#[test]
fn shaping_survives_damaged_layout_tables() {
    let mut accepted = 0;
    mutate_tables(
        DEVANAGARI_SEED,
        &[b"GSUB", b"GPOS", b"GDEF"],
        &mut Rng(0x6B5B_0DD5_EED5_0001),
        400,
        |font, rng| accepted += usize::from(layout(font, &random_syllables(rng))),
    );
    assert!(accepted > 100, "{accepted}");
}
