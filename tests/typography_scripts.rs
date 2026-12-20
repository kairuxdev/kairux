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
