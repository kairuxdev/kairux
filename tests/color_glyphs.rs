//! Color glyphs and emoji: the pixels of both font formats, the
//! choice of font and the drawing inside text.
use kairux::typography::{
    Font, FontFamily, FontManager, FontParser, Glyph, GlyphId, HintingConfig, HintingMode,
    LayoutConfig, RasterConfig, RasterQuality, Rasterizer, SubpixelOffset, TextStyle,
};

/// One glyph per paint format, extend mode and composite mode.
const COLOR_TEST: &[u8] = include_bytes!("fixtures/fonts/KairuxColor-Test.ttf");
/// Noto Color Emoji with `COLR` version 1 outlines.
const EMOJI_COLR: &[u8] = include_bytes!("fixtures/fonts/NotoColorEmoji-COLR-Subset.ttf");
/// Noto Color Emoji with `CBDT` bitmaps, and no outlines.
const EMOJI_CBDT: &[u8] = include_bytes!("fixtures/fonts/NotoColorEmoji-CBDT-Subset.ttf");
const ROBOTO: &[u8] = include_bytes!("../lib/assets/fonts/Roboto/static/Roboto-Regular.ttf");

fn font(data: &[u8]) -> Font {
    Font::new(FontFamily::custom("Test"), data)
}

fn draw(parser: &FontParser<'_>, glyph: u16, size: f32) -> Glyph {
    Rasterizer::rasterize_with_config(
        parser,
        GlyphId(glyph),
        size,
        &RasterConfig::new(RasterQuality::High),
        SubpixelOffset::ZERO,
        &HintingConfig::new(HintingMode::None),
    )
    .unwrap()
}

#[test]
fn outline_layers_match_reference_pixels() {
    // Pixels drawn by Skia; see fixtures/fonts/README.md.
    let fonts = [
        ("KairuxColor-Test", font(COLOR_TEST)),
        ("NotoColorEmoji-COLR-Subset", font(EMOJI_COLR)),
    ];
    let mut compared = 0;
    for (name, font) in &fonts {
        let parser = FontParser::parse(font).unwrap();
        let mut drawn: Option<(u16, Glyph)> = None;
        for line in include_str!("fixtures/fonts/color-glyphs.txt").lines() {
            let mut fields = line.split(' ');
            if fields.next() != Some(name) {
                continue;
            }
            let numbers: Vec<i32> = fields.map(|field| field.parse().unwrap()).collect();
            let [id, x, y, expected @ ..] = &numbers[..] else {
                panic!("{line}");
            };
            let id = *id as u16;
            if drawn.as_ref().is_none_or(|glyph| glyph.0 != id) {
                drawn = Some((id, draw(&parser, id, 100.0)));
            }
            let glyph = &drawn.as_ref().unwrap().1;
            let metrics = glyph.metrics();
            let (column, row) = (x - metrics.bearing_x, y + metrics.bearing_y);
            let index = row as usize * metrics.width + column as usize;
            let actual = match glyph.color() {
                Some(pixels) => &pixels[index * 4..index * 4 + 4],
                // Glyphs without layers take the text color.
                None => &[0, 0, 0, glyph.coverage()[index]],
            };
            for (actual, expected) in actual.iter().zip(expected) {
                assert!(
                    (i32::from(*actual) - expected).abs() <= 5,
                    "{line}: {actual}"
                );
            }
            compared += 1;
        }
    }
    assert!(compared > 500, "{compared}");
}

#[test]
fn bitmaps_scale_with_the_text() {
    let font = font(EMOJI_CBDT);
    let parser = FontParser::parse(&font).unwrap();
    let id = parser.glyph_id('😀').unwrap().unwrap();
    // The strike has 109 pixels per em, and 136 by 128 bitmaps
    // that rise 101 pixels: at half the size, half a pixel more.
    for (size, width, height) in [(109.0, 136, 128), (54.5, 68, 65), (218.0, 272, 256)] {
        let glyph = draw(&parser, id.0, size);
        assert_eq!((glyph.width(), glyph.height()), (width, height));
        let pixels = glyph.color().unwrap();
        // The face is yellow, and its corners are empty.
        let middle = (height / 4 * width + width / 2) * 4;
        let [red, green, blue, alpha] = pixels[middle..middle + 4].try_into().unwrap();
        assert!(red > 230 && green > 180 && blue < 120 && alpha == 255);
        assert_eq!(pixels[..4], [0; 4]);
    }
}

#[test]
fn a_color_glyph_moves_with_the_subpixel_phase() {
    for data in [EMOJI_COLR, EMOJI_CBDT] {
        let font = font(data);
        let parser = FontParser::parse(&font).unwrap();
        let id = parser.glyph_id('😀').unwrap().unwrap();
        // Center of the ink, from the origin and downward.
        let center = |offset| {
            let glyph = Rasterizer::rasterize_with_config(
                &parser,
                id,
                40.0,
                &RasterConfig::default(),
                offset,
                &HintingConfig::new(HintingMode::None),
            )
            .unwrap();
            let metrics = *glyph.metrics();
            let (mut x, mut y, mut total) = (0.0, 0.0, 0.0);
            for (index, &alpha) in glyph.coverage().iter().enumerate() {
                let weight = f64::from(alpha);
                x += weight * (index % metrics.width) as f64;
                y += weight * (index / metrics.width) as f64;
                total += weight;
            }
            (
                x / total + f64::from(metrics.bearing_x),
                y / total - f64::from(metrics.bearing_y),
            )
        };
        let still = center(SubpixelOffset::ZERO);
        let moved = center(SubpixelOffset::new(2, 1).unwrap());
        assert!((moved.0 - still.0 - 0.5).abs() < 0.03);
        assert!((moved.1 - still.1 - 0.25).abs() < 0.03);
    }
}

/// Roboto with the given fallback fonts.
fn manager(fallbacks: &[&[u8]]) -> (FontManager, Vec<kairux::typography::FontId>) {
    let mut manager = FontManager::new();
    let mut ids = vec![manager.register(font(ROBOTO)).unwrap()];
    for data in fallbacks {
        let id = manager.register(font(data)).unwrap();
        manager.register_fallback(id).unwrap();
        ids.push(id);
    }
    (manager, ids)
}

/// Index of the font and byte of the text for each glyph.
fn glyphs(fallbacks: &[&[u8]], text: &str) -> Vec<(usize, usize)> {
    let (manager, ids) = manager(fallbacks);
    let result = manager
        .layout_with_font(
            ids[0],
            text,
            &TextStyle::default(),
            &LayoutConfig::default(),
        )
        .unwrap();
    result
        .layout
        .lines
        .iter()
        .flat_map(|line| &line.glyphs)
        .map(|glyph| {
            let font = ids.iter().position(|&id| id == glyph.font_id).unwrap();
            (font, glyph.byte_index)
        })
        .collect()
}

#[test]
fn emoji_sequences_become_one_glyph() {
    // A family, a flag, and a keycap with its selector.
    let text = "a👨\u{200D}👩\u{200D}👧🇨🇴1\u{FE0F}\u{20E3}b";
    let flag = text.find('🇨').unwrap();
    let keycap = text.find('1').unwrap();
    assert_eq!(
        glyphs(&[EMOJI_CBDT], text),
        [(0, 0), (1, 1), (1, flag), (1, keycap), (0, text.len() - 1)]
    );
    // The selector inside a sequence does not split it.
    assert_eq!(
        glyphs(&[EMOJI_COLR], "❤\u{FE0F}\u{200D}🔥❤\u{200D}🔥"),
        [(1, 0), (1, 13)]
    );
    // Hidden characters of an unsupported flag draw nothing.
    let (manager, ids) = manager(&[]);
    let tags = "a\u{E0067}\u{E0062}\u{E007F}";
    let layout = |text| {
        let style = TextStyle::default();
        manager
            .layout_with_font(ids[0], text, &style, &LayoutConfig::default())
            .unwrap()
            .layout
            .logical_width()
    };
    assert_eq!(layout(tags), layout("a"));
}

#[test]
fn digits_and_text_symbols_stay_in_the_text_font() {
    // The emoji font has a glyph for the digit too.
    assert_eq!(glyphs(&[EMOJI_CBDT], "1"), [(0, 0)]);
    // DejaVu has the heart as text, after the color font.
    let dejavu: &[u8] = include_bytes!("fixtures/fonts/DejaVuSans.ttf");
    let fallbacks = [EMOJI_COLR, dejavu];
    assert_eq!(glyphs(&fallbacks, "❤"), [(2, 0)]);
    assert_eq!(glyphs(&fallbacks, "❤\u{FE0E}")[0], (2, 0));
    assert_eq!(glyphs(&fallbacks, "❤\u{FE0F}"), [(1, 0)]);
    // DejaVu has this face as well, but it is an emoji.
    assert_eq!(glyphs(&[dejavu, EMOJI_COLR], "😀"), [(2, 0)]);
    // Without another font, color is better than nothing.
    assert_eq!(glyphs(&[EMOJI_COLR], "❤"), [(1, 0)]);
}

#[test]
fn emoji_keep_their_colors_in_text_and_layers() {
    use kairux::{Color, Frame, Text};
    for data in [EMOJI_COLR, EMOJI_CBDT] {
        for opacity in [255, 128] {
            let view = Text::new("😀")
                .size(40.0)
                .color(Color(0, 0, 255))
                .build()
                .opacity(opacity);
            let mut frame = Frame::new(60, 60, Color(0, 0, 0)).unwrap();
            let fonts = frame.typography_mut();
            let id = fonts.register(font(data)).unwrap();
            fonts.register_fallback(id).unwrap();
            frame.render(&view).unwrap();
            let scale = |value: u32| (value * u32::from(opacity) / 255) as u8;
            let face = |pixel: &&Color| {
                pixel.0 > scale(235) && pixel.1 > scale(180) && pixel.2 < scale(140)
            };
            let faces = frame.pixels().iter().filter(face).count();
            assert!(faces > 300, "{faces} at {opacity}");
            let text_color = |pixel: &Color| pixel.2 > pixel.0.max(pixel.1).saturating_add(20);
            assert!(!frame.pixels().iter().any(text_color), "{opacity}");
        }
    }
}
