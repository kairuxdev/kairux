//! Reproducible shaping checks using the bundled Noto test fonts.
use kairux::typography::{Font, FontFamily, FontManager, LayoutConfig, TextStyle};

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
fn devanagari_subset_shapes_conjuncts_and_reorders_prebase_i() {
    let conjunct = shape(DEVANAGARI, "क्ष");
    assert_eq!(conjunct.len(), 1, "akhand conjunct should form one glyph");
    assert_ne!(conjunct[0].0, 0);

    let conjunct_with_i = shape(DEVANAGARI, "क्षि");
    assert_eq!(
        conjunct_with_i
            .iter()
            .map(|(_, byte)| *byte)
            .collect::<Vec<_>>(),
        [9, 0],
        "pre-base i should draw before its conjunct while preserving source offsets"
    );

    let repeated = shape(DEVANAGARI, "किकि");
    assert_eq!(
        repeated.iter().map(|(_, byte)| *byte).collect::<Vec<_>>(),
        [3, 0, 9, 6],
        "each pre-base i should stay with its own consonant"
    );
    assert!(repeated.iter().all(|(id, _)| *id != 0));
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
fn positioned_glyph_exposes_cluster_and_gpos_offsets() {
    use kairux::typography::TextLayout;
    let bytes = include_bytes!("fixtures/fonts/NotoSansArabic-Regular.ttf");
    let font = Font::new(FontFamily::custom("Arabic marks"), bytes.as_slice());
    let parser = kairux::typography::FontParser::parse(&font).unwrap();
    let result = TextLayout::layout(
        &parser,
        "بَب",
        &TextStyle::new(28.0),
        &LayoutConfig::default(),
    )
    .unwrap();
    let glyphs: Vec<_> = result.lines.iter().flat_map(|line| &line.glyphs).collect();

    assert!(glyphs.iter().all(|glyph| !glyph.cluster_range().is_empty()));
    assert!(
        glyphs
            .iter()
            .all(|glyph| { (glyph.x - glyph.pen_x - glyph.x_offset).abs() < 0.001 })
    );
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
fn mixed_direction_caret_keeps_both_visual_sides_of_boundary() {
    use kairux::editing::{CaretAffinity, MultilineTextGeometry, TextEditingController};
    let mut fonts = FontManager::new();
    let font = fonts
        .register(Font::new(FontFamily::custom("Mixed bidi"), ARABIC))
        .unwrap();
    let text = "aאבb";
    let layout = fonts
        .layout_with_font(font, text, &TextStyle::new(24.0), &LayoutConfig::default())
        .unwrap()
        .layout;
    let geo = MultilineTextGeometry::from_layout_result(&layout, text);
    let boundary = "a".len();
    let upstream = geo.cursor_position_with_affinity(boundary, CaretAffinity::Upstream);
    let downstream = geo.cursor_position_with_affinity(boundary, CaretAffinity::Downstream);
    assert_ne!(
        upstream.0, downstream.0,
        "bidi boundary has two visual sides"
    );
    let upstream_hit = geo.offset_at_with_affinity(upstream.0, upstream.1);
    let downstream_hit = geo.offset_at_with_affinity(downstream.0, downstream.1);
    assert_eq!(
        upstream_hit.byte_offset,
        boundary,
        "stops={:?}",
        geo.line_geometry(0).unwrap().caret_positions()
    );
    assert_eq!(upstream_hit.affinity, CaretAffinity::Upstream);
    assert_eq!(
        downstream_hit.byte_offset,
        boundary,
        "stops={:?}",
        geo.line_geometry(0).unwrap().caret_positions()
    );
    assert_eq!(downstream_hit.affinity, CaretAffinity::Downstream);

    let mut editor = TextEditingController::with_text(text);
    editor
        .set_cursor_with_affinity(boundary, CaretAffinity::Upstream)
        .unwrap();
    assert!(editor.move_right());
    assert_eq!(editor.cursor(), 5);
    assert_eq!(editor.caret_affinity(), CaretAffinity::Upstream);
    assert!(editor.move_left());
    assert_eq!(editor.cursor(), boundary);
    assert_eq!(editor.caret_affinity(), CaretAffinity::Upstream);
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
