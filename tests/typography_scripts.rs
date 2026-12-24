//! Reproducible shaping checks using the bundled Noto test fonts.
use kairux::typography::{
    Font, FontFamily, FontManager, FontParser, FontWeight, FontWidth, LayoutConfig, Rasterizer,
    TextLine, TextStyle,
};

fn shape(bytes: &[u8], text: &str) -> Vec<(u16, usize)> {
    let mut manager = FontManager::new();
    let font = manager
        .register(Font::new(FontFamily::custom("Test"), bytes))
        .unwrap();
    let result = manager
        .layout_with_font(font, text, &TextStyle::default(), &LayoutConfig::default())
        .unwrap();
    result
        .layout
        .lines
        .iter()
        .flat_map(|line| &line.glyphs)
        .map(|glyph| (glyph.id.0, glyph.byte_index))
        .collect()
}

const ARABIC: &[u8] = include_bytes!("fixtures/fonts/DejaVuSans.ttf");
const DEVANAGARI: &[u8] = include_bytes!("fixtures/fonts/NotoSansDevanagari-Regular.ttf");

#[test]
fn arabic_joins_and_preserves_source_offsets() {
    let joined = shape(ARABIC, "بيت");
    let isolated = shape(ARABIC, "ب");
    assert!(joined.iter().all(|(id, _)| *id != 0));
    assert_ne!(
        joined.iter().find(|(_, offset)| *offset == 0).unwrap().0,
        isolated[0].0
    );
    assert!(joined.windows(2).all(|pair| pair[0].1 >= pair[1].1));
}

#[test]
fn devanagari_short_i_precedes_base_visually() {
    let glyphs = shape(DEVANAGARI, "कि");
    assert!(glyphs.iter().all(|(id, _)| *id != 0));
    assert_eq!(glyphs.len(), 2);
    assert!(glyphs[0].1 > glyphs[1].1);
}

#[test]
fn persian_letters_join_contextually() {
    let joined = shape(ARABIC, "پپ");
    let isolated = shape(ARABIC, "پ");
    assert_ne!(
        joined.iter().find(|(_, offset)| *offset == 0).unwrap().0,
        isolated[0].0
    );
}

#[test]
fn noto_arabic_joins_contextually() {
    let noto = include_bytes!("fixtures/fonts/NotoSansArabic-Regular.ttf");
    let joined = shape(noto, "بيت");
    let isolated = shape(noto, "ب");
    let cluster: Vec<_> = joined.iter().filter(|(_, offset)| *offset == 0).collect();
    assert_ne!(cluster, isolated.iter().collect::<Vec<_>>());
}

#[test]
fn arabic_lam_alef_uses_ligature() {
    let joined = shape(ARABIC, "لا");
    assert_eq!(joined.len(), 1);
    assert_ne!(joined[0].0, 0);
}

#[test]
fn arabic_marks_do_not_break_joining() {
    let plain = shape(ARABIC, "بب");
    let marked = shape(ARABIC, "بَب");
    let first = marked.iter().find(|(_, offset)| *offset == 0).unwrap().0;
    assert_eq!(
        first,
        plain.iter().find(|(_, offset)| *offset == 0).unwrap().0
    );
}

#[test]
fn arabic_non_joiner_breaks_connection() {
    let joined = shape(ARABIC, "بب");
    let separated = shape(ARABIC, "ب\u{200c}ب");
    assert_ne!(
        joined.iter().find(|(_, offset)| *offset == 0).unwrap().0,
        separated.iter().find(|(_, offset)| *offset == 0).unwrap().0
    );
}

#[test]
fn multilingual_editing_preserves_graphemes() {
    use kairux::editing::TextEditingController;
    for cluster in ["بَ", "कि", "क्ष", "한", "か\u{3099}"] {
        let text = format!("A{cluster}Z");
        let mut editor = TextEditingController::with_text(&text);
        editor.set_cursor(1 + cluster.len()).unwrap();
        assert!(editor.delete_backward());
        assert_eq!(editor.text(), "AZ", "{cluster}");
        assert_eq!(editor.cursor(), 1);
    }
}

#[test]
fn rtl_geometry_and_keyboard_follow_visual_order() {
    use kairux::editing::{MultilineTextGeometry, TextEditingController};
    use kairux::typography::TextWrap;
    let mut fonts = FontManager::new();
    let font = fonts
        .register(Font::new(FontFamily::custom("Arabic"), ARABIC))
        .unwrap();
    let text = "بيت";
    let layout = fonts
        .layout_with_font(
            font,
            text,
            &TextStyle::new(24.0),
            &LayoutConfig::new().wrap(TextWrap::None),
        )
        .unwrap()
        .layout;
    let geo = MultilineTextGeometry::from_layout_result(&layout, text);
    assert!(geo.cursor_position(0).0 > geo.cursor_position(text.len()).0);
    let ranges = geo.selection_rects(0, text.len());
    assert_eq!(ranges.len(), 1);
    assert!(ranges[0].2 > 0.0);
    let mut edit = TextEditingController::with_text(text);
    edit.set_cursor(0).unwrap();
    assert!(edit.move_left());
    assert_eq!(edit.cursor(), "ب".len());
    assert!(edit.move_right());
    assert_eq!(edit.cursor(), 0);
}

#[test]
fn mixed_direction_selection_uses_visual_ranges() {
    use kairux::editing::MultilineTextGeometry;
    let mut fonts = FontManager::new();
    let font = fonts
        .register(Font::new(FontFamily::custom("Mixed"), ARABIC))
        .unwrap();
    let text = "abc אבג def";
    let layout = fonts
        .layout_with_font(font, text, &TextStyle::new(24.0), &LayoutConfig::default())
        .unwrap()
        .layout;
    let geo = MultilineTextGeometry::from_layout_result(&layout, text);
    let ranges = geo.selection_rects(0, "abc א".len());
    assert_eq!(ranges.len(), 2, "{ranges:?}");
    assert!(ranges.iter().all(|r| r.2 > 0.0));
}

#[test]
fn collection_faces_share_bytes_and_select_distinct_directories() {
    use kairux::typography::FontParser;
    fn face_at(bytes: &[u8], offset: usize) -> Vec<u8> {
        let mut face = bytes.to_vec();
        let count = u16::from_be_bytes([face[4], face[5]]) as usize;
        for i in 0..count {
            let p = 12 + i * 16 + 8;
            let old = u32::from_be_bytes(face[p..p + 4].try_into().unwrap());
            face[p..p + 4].copy_from_slice(&(old + offset as u32).to_be_bytes());
        }
        face
    }
    let first = 20;
    let second = (first + ARABIC.len() + 3) & !3;
    let mut collection = Vec::new();
    collection.extend_from_slice(b"ttcf");
    collection.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    collection.extend_from_slice(&2u32.to_be_bytes());
    collection.extend_from_slice(&(first as u32).to_be_bytes());
    collection.extend_from_slice(&(second as u32).to_be_bytes());
    collection.extend_from_slice(&face_at(ARABIC, first));
    collection.resize(second, 0);
    collection.extend_from_slice(&face_at(DEVANAGARI, second));
    let bytes: std::sync::Arc<[u8]> = collection.into();
    let base = Font::new(FontFamily::custom("Collection"), bytes);
    let face0 = base.clone().with_face_index(0);
    let face1 = base.clone().with_face_index(1);
    assert!(
        FontParser::parse(&face0)
            .unwrap()
            .glyph_id('א')
            .unwrap()
            .is_some()
    );
    assert!(
        FontParser::parse(&face1)
            .unwrap()
            .glyph_id('क')
            .unwrap()
            .is_some()
    );
    assert!(FontParser::parse(&base.with_face_index(2)).is_err());
}

/// CID-keyed CFF font with four font dictionaries and both
/// local and global subroutines.
const KOREAN_CFF: &[u8] = include_bytes!("fixtures/fonts/NotoSansCJKkr-Subset.otf");

fn test_font(bytes: &[u8]) -> Font {
    Font::new(FontFamily::custom("Korean"), bytes)
}

/// Wraps a standalone font in a collection whose second face
/// is the usable one.
fn collection(font: &[u8]) -> Vec<u8> {
    const HEADER: u32 = 20;
    let mut out = b"ttcf".to_vec();
    for value in [0x0001_0000, 2, u32::MAX, HEADER] {
        out.extend(value.to_be_bytes());
    }
    out.extend(font);
    let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
    for table in 0..tables {
        let at = HEADER as usize + 12 + table * 16 + 8;
        let offset = u32::from_be_bytes(out[at..at + 4].try_into().unwrap());
        out[at..at + 4].copy_from_slice(&(offset + HEADER).to_be_bytes());
    }
    out
}

#[test]
fn cff_outlines_match_the_reference_bounds() {
    let font = test_font(KOREAN_CFF);
    let parser = FontParser::parse(&font).unwrap();
    // (character, xMin, yMin, xMax, yMax, advance) in font
    // units, read from the same file with fontTools 4.69.
    for (character, x0, y0, x1, y1, advance) in [
        ('한', 52, -58, 885, 826, 920),
        ('국', 50, -78, 870, 784, 920),
        ('어', 66, -79, 794, 827, 920),
        ('中', 96, -79, 902, 840, 1000),
        ('A', 4, 0, 604, 733, 608),
    ] {
        let id = parser.glyph_id(character).unwrap().unwrap();
        // One pixel per font unit.
        let glyph = Rasterizer::rasterize(&parser, id, 1000.0).unwrap();
        let metrics = glyph.metrics();
        let bounds = (
            metrics.bearing_x,
            metrics.bearing_y - metrics.height as i32,
            metrics.bearing_x + metrics.width as i32,
            metrics.bearing_y,
        );
        assert_eq!(bounds, (x0, y0, x1, y1), "{character}");
        assert_eq!(metrics.advance_x, advance as f32, "{character}");
    }
}

#[test]
fn cff_collection_faces_render_like_the_standalone_font() {
    let bytes = collection(KOREAN_CFF);
    let standalone = test_font(KOREAN_CFF);
    let face = test_font(&bytes).with_face_index(1);
    let a = FontParser::parse(&standalone).unwrap();
    let b = FontParser::parse(&face).unwrap();
    let id = a.glyph_id('한').unwrap().unwrap();
    assert_eq!(b.glyph_id('한').unwrap(), Some(id));
    assert_eq!(
        Rasterizer::rasterize(&a, id, 32.0).unwrap().coverage(),
        Rasterizer::rasterize(&b, id, 32.0).unwrap().coverage()
    );
    assert!(FontParser::parse(&test_font(&bytes)).is_err());
    assert!(FontParser::parse(&test_font(&bytes).with_face_index(2)).is_err());
}

#[test]
fn korean_falls_back_to_a_test_font() {
    let mut manager = FontManager::with_builtin_fonts().unwrap();
    let korean = manager.register(test_font(KOREAN_CFF)).unwrap();
    manager.register_fallback(korean).unwrap();
    let result = manager
        .layout(
            &FontFamily::Roboto,
            "한국어 A",
            &TextStyle::default(),
            &LayoutConfig::default(),
        )
        .unwrap();
    let glyphs = &result.layout.lines[0].glyphs;
    assert!(glyphs.iter().all(|glyph| glyph.id.0 != 0));
    let fonts: Vec<bool> = glyphs.iter().map(|g| g.font_id == korean).collect();
    assert_eq!(fonts, [true, true, true, false, false]);
}

/// Variable CFF2 font (`wght` 100 to 900, default 100) with
/// `avar`, `HVAR` and overlapping contours.
const KOREAN_CFF2: &[u8] =
    include_bytes!("../lib/assets/fonts/NotoSansKR/NotoSansKR-VF-Subset.otf");

#[test]
fn cff2_outlines_and_advances_follow_the_font_weight() {
    // Bounds and advance at one pixel per font unit, rounded
    // outward, read from the same file with fontTools 4.69.
    let cases = [
        (FontWeight::Thin, '한', (64, -43, 878, 815), 920),
        (FontWeight::Thin, 'A', (11, 0, 563, 726), 574),
        (FontWeight::Regular, '한', (52, -58, 886, 827), 920),
        (FontWeight::Regular, 'A', (3, 0, 604, 734), 608),
        (FontWeight::Regular, 'W', (25, 0, 852, 734), 878),
        (FontWeight::Black, '한', (34, -81, 896, 845), 920),
        (FontWeight::Black, 'A', (-8, 0, 668, 745), 660),
    ];
    for (weight, character, expected, advance) in cases {
        let font = test_font(KOREAN_CFF2).with_weight(weight);
        let parser = FontParser::parse(&font).unwrap();
        let id = parser.glyph_id(character).unwrap().unwrap();
        let glyph = Rasterizer::rasterize(&parser, id, 1000.0).unwrap();
        let metrics = glyph.metrics();
        let bounds = (
            metrics.bearing_x,
            metrics.bearing_y - metrics.height as i32,
            metrics.bearing_x + metrics.width as i32,
            metrics.bearing_y,
        );
        assert_eq!(bounds, expected, "{character} at {weight:?}");
        assert_eq!(metrics.advance_x, advance as f32);
    }
}

/// Variable TrueType font: `wght` 100 to 900 (default 400) and
/// `wdth` 75 to 100 (default 100), with `avar` and `HVAR`.
const ROBOTO_VARIABLE: &[u8] = include_bytes!("../lib/assets/fonts/Roboto/Roboto-VF-Subset.ttf");

#[test]
fn truetype_outlines_and_advances_follow_weight_and_width() {
    // Bounds and advance in font units, read from the same file
    // with the fontTools 4.69 instancer. `ñ` is a composite.
    let cases = [
        (
            FontWeight::Thin,
            FontWidth::Normal,
            'g',
            (121, -436, 950, 1102),
            1123,
        ),
        (
            FontWeight::Thin,
            FontWidth::Normal,
            'ñ',
            (172, 0, 954, 1484),
            1121,
        ),
        (
            FontWeight::Black,
            FontWidth::Normal,
            '&',
            (56, -21, 1346, 1477),
            1381,
        ),
        (
            FontWeight::Black,
            FontWidth::Normal,
            'ñ',
            (89, 0, 1064, 1538),
            1156,
        ),
        (
            FontWeight::Black,
            FontWidth::Condensed,
            'g',
            (56, -426, 949, 1102),
            1039,
        ),
        (
            FontWeight::Black,
            FontWidth::Condensed,
            'ñ',
            (81, 0, 931, 1538),
            1017,
        ),
    ];
    let without_hvar = {
        let mut data = ROBOTO_VARIABLE.to_vec();
        let at = data.windows(4).position(|tag| tag == b"HVAR").unwrap();
        data[at..at + 4].copy_from_slice(b"skip");
        data
    };
    for (weight, width, character, expected, advance) in cases {
        for data in [ROBOTO_VARIABLE, &without_hvar] {
            let font = test_font(data).with_weight(weight).with_width(width);
            let parser = FontParser::parse(&font).unwrap();
            let id = parser.glyph_id(character).unwrap().unwrap();
            let glyph = Rasterizer::rasterize(&parser, id, 2048.0).unwrap();
            let metrics = glyph.metrics();
            let bounds = [
                metrics.bearing_x - expected.0,
                metrics.bearing_y - metrics.height as i32 - expected.1,
                metrics.bearing_x + metrics.width as i32 - expected.2,
                metrics.bearing_y - expected.3,
            ];
            // fontTools rounds each point; the bounds here are
            // those of the exact outline, rounded outward.
            assert!(
                bounds.iter().all(|difference| difference.abs() <= 1),
                "{character} at {weight:?} {width:?}: {bounds:?}"
            );
            assert_eq!(metrics.advance_x, advance as f32);
        }
    }
}

#[test]
fn unusable_truetype_variations_keep_the_default_outlines() {
    let default = test_font(ROBOTO_VARIABLE);
    let default = FontParser::parse(&default).unwrap();
    let id = default.glyph_id('g').unwrap().unwrap();
    let mut data = ROBOTO_VARIABLE.to_vec();
    let at = data.windows(4).position(|tag| tag == b"gvar").unwrap();
    let table = u32::from_be_bytes(data[at + 8..at + 12].try_into().unwrap()) as usize;
    data[table] = 9;
    let damaged = test_font(&data).with_weight(FontWeight::Black);
    let damaged = FontParser::parse(&damaged).unwrap();
    assert_eq!(
        Rasterizer::rasterize(&damaged, id, 40.0)
            .unwrap()
            .coverage(),
        Rasterizer::rasterize(&default, id, 40.0)
            .unwrap()
            .coverage(),
    );
}

#[test]
fn cff2_weights_of_one_file_coexist_in_a_manager() {
    let mut manager = FontManager::new();
    let family = FontFamily::custom("Korean");
    let mut advances = Vec::new();
    for weight in [FontWeight::Regular, FontWeight::Black] {
        manager
            .register(test_font(KOREAN_CFF2).with_weight(weight))
            .unwrap();
    }
    for weight in [FontWeight::Regular, FontWeight::Black] {
        let style = TextStyle {
            size: 1000.0,
            weight,
            ..TextStyle::default()
        };
        let result = manager
            .layout(&family, "A", &style, &LayoutConfig::default())
            .unwrap();
        advances.push(result.layout.logical_width());
    }
    assert_eq!(advances, [608.0, 660.0]);
}

/// Glyph ids and positions in font units, from the baseline.
fn positions(bytes: &[u8], text: &str) -> Vec<(u16, i32, i32)> {
    let mut manager = FontManager::new();
    let font = Font::new(FontFamily::custom("Test"), bytes);
    let units = FontParser::parse(&font).unwrap().metrics().units_per_em;
    let font = manager.register(font).unwrap();
    let style = TextStyle {
        size: f32::from(units),
        ..TextStyle::default()
    };
    let result = manager
        .layout_with_font(font, text, &style, &LayoutConfig::default())
        .unwrap();
    let line = &result.layout.lines[0];
    line.glyphs
        .iter()
        .map(|glyph| {
            (
                glyph.id.0,
                glyph.x.round() as i32,
                (line.baseline - glyph.y).round() as i32,
            )
        })
        .collect()
}

// Expected glyphs and positions below come from HarfBuzz 15.

#[test]
fn devanagari_syllables_match_harfbuzz() {
    let cases: &[(&str, &[(u16, i32)])] = &[
        // Short i before a conjunct, in the width that fits it.
        (
            "हिन्दी",
            &[(544, 0), (88, 259), (245, 790), (73, 1099), (33, 1630)],
        ),
        ("क्षिति", &[(551, 0), (90, 259), (545, 976), (71, 1235)]),
        // Reph moves to the end of its syllable.
        ("धर्म", &[(74, 0), (80, 615), (506, 1213)]),
        (
            "कीर्ति",
            &[(56, 0), (634, 768), (590, 1027), (71, 1286), (785, 1856)],
        ),
        // Ra below and stacked conjuncts.
        ("राष्ट्र", &[(82, 0), (31, 409), (467, 668), (508, 1178)]),
        ("स्त्री", &[(256, 0), (304, 389), (33, 941)]),
        // Marathi eyelash ra, and nukta.
        ("ऱ्या", &[(507, 0), (81, 309), (31, 889)]),
        (
            "ज़िन्दगी",
            &[
                (551, 0),
                (224, 259),
                (245, 1001),
                (73, 1310),
                (58, 1841),
                (33, 2404),
            ],
        ),
        // Joiners choose the half form or the visible halant.
        ("क्\u{200D}ष", &[(232, 0), (3, 550), (86, 550)]),
        ("क्\u{200C}ष", &[(56, 0), (103, 547), (3, 768), (86, 768)]),
    ];
    for (text, expected) in cases {
        let found: Vec<(u16, i32)> = positions(DEVANAGARI, text)
            .into_iter()
            .map(|(id, x, y)| {
                assert_eq!(y, 0, "{text}");
                (id, x)
            })
            .collect();
        assert_eq!(&found, expected, "{text}");
    }
}

#[test]
fn arabic_marks_attach_like_harfbuzz() {
    let noto = include_bytes!("fixtures/fonts/NotoSansArabic-Regular.ttf");
    // The vowel sits on the shadda, in either typing order.
    let stacked = [
        (370, 307, 40),
        (367, 315, -160),
        (316, 410, -23),
        (14, 0, 0),
    ];
    assert_eq!(positions(noto, "ب\u{0651}\u{064E}"), stacked);
    assert_eq!(positions(noto, "ب\u{064E}\u{0651}"), stacked);
    // Each mark belongs to its own letter of the ligature.
    assert_eq!(
        positions(noto, "لِلَّهِ"),
        [
            (426, 111, 0),
            (85, 0, 0),
            (370, 451, 456),
            (367, 459, 256),
            (70, 486, 0),
            (426, 774, 0),
            (72, 786, 0),
        ]
    );
}

#[test]
fn devanagari_wraps_only_between_words() {
    let mut manager = FontManager::new();
    let font = manager
        .register(Font::new(FontFamily::custom("Test"), DEVANAGARI))
        .unwrap();
    let text = "विद्यार्थियों हिन्दी क्षिति";
    let style = TextStyle::default();
    let wide = manager
        .layout_with_font(font, text, &style, &LayoutConfig::default())
        .unwrap()
        .layout
        .lines[0]
        .width;
    let config = LayoutConfig {
        max_width: Some(wide * 0.6),
        ..LayoutConfig::default()
    };
    let result = manager
        .layout_with_font(font, text, &style, &config)
        .unwrap();
    let lines = &result.layout.lines;
    let starts: Vec<usize> = lines
        .iter()
        .map(|line| {
            line.glyphs
                .iter()
                .map(|glyph| glyph.byte_index)
                .min()
                .unwrap()
        })
        .collect();
    assert_eq!(starts[0], 0);
    assert!(starts.len() > 1);
    for &start in &starts[1..] {
        assert!(text[..start].ends_with(' '), "{starts:?}");
    }
}

fn lines(bytes: &[u8], text: &str, style: &TextStyle, config: &LayoutConfig) -> Vec<TextLine> {
    let mut manager = FontManager::new();
    let font = manager
        .register(Font::new(FontFamily::custom("Test"), bytes))
        .unwrap();
    manager
        .layout_with_font(font, text, style, config)
        .unwrap()
        .layout
        .lines
        .clone()
}

const LATIN: &[u8] = include_bytes!("../lib/assets/fonts/Roboto/static/Roboto-Regular.ttf");

#[test]
fn accents_typed_apart_look_like_the_composed_letter() {
    for (bytes, apart, composed) in [
        (LATIN, "e\u{0301}", "é"),
        (LATIN, "i\u{0301}", "í"),
        (LATIN, "o\u{0302}\u{0323}", "ộ"),
        (LATIN, "\u{03B1}\u{0301}", "ά"),
        (ARABIC, "n\u{0303}", "ñ"),
        (ARABIC, "\u{0438}\u{0306}", "й"),
    ] {
        assert_eq!(shape(bytes, apart), shape(bytes, composed), "{composed}");
    }
    let korean = include_bytes!("fixtures/fonts/NotoSansCJKkr-Subset.otf");
    let syllable = shape(korean, "한");
    assert_ne!(syllable[0].0, 0);
    assert_eq!(shape(korean, "\u{1112}\u{1161}\u{11AB}"), syllable);
}

#[test]
fn soft_hyphen_shows_only_where_the_line_breaks() {
    let style = TextStyle::new(20.0);
    let word = |text: &str, config: &LayoutConfig| lines(LATIN, text, &style, config);
    let free = LayoutConfig::default();
    let hyphen = shape(LATIN, "\u{2010}")[0].0;
    let hyphens = |line: &TextLine| line.glyphs.iter().filter(|g| g.id.0 == hyphen).count();

    let whole = word("tipo\u{AD}grafía", &free);
    assert_eq!(hyphens(&whole[0]), 0);
    assert!((whole[0].width - word("tipografía", &free)[0].width).abs() < 0.5);

    // Every width: nothing overflows that can break, and the
    // hyphen appears exactly when the word is divided.
    let first = word("tipo", &free)[0].width + word("\u{2010}", &free)[0].width;
    let mut width = first + 0.1;
    while width < whole[0].width + 20.0 {
        let config = LayoutConfig::new().max_width(width);
        let wrapped = word("tipo\u{AD}grafía", &config);
        let divided = wrapped.len() > 1;
        assert_eq!(hyphens(&wrapped[0]), usize::from(divided), "width {width}");
        assert!(wrapped.iter().all(|line| line.width <= width + 0.01));
        assert_eq!(divided, width < whole[0].width, "width {width}");
        width += 3.0;
    }
}

#[test]
fn letter_spacing_keeps_marks_and_joined_letters_together() {
    let spaced = TextStyle::new(20.0).letter_spacing(4.0);
    let plain = TextStyle::new(20.0);
    let free = LayoutConfig::default();
    let width = |bytes, text: &str, style| lines(bytes, text, style, &free)[0].width;
    // Letters with a mark that has no composed form.
    let extra = width(ARABIC, "q\u{0301}q\u{0301}q", &spaced)
        - width(ARABIC, "q\u{0301}q\u{0301}q", &plain);
    assert!((extra - 8.0).abs() < 0.01, "{extra}");
    for (bytes, text) in [(ARABIC, "بَيْت"), (DEVANAGARI, "हिन्दी")] {
        assert_eq!(width(bytes, text, &spaced), width(bytes, text, &plain));
    }
}
