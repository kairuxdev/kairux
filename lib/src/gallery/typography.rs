use super::GalleryApp;
use super::{section, wrapped_text};
use crate::material::MaterialTheme;
use crate::widgets::{RgbImage, Text};
use crate::{Color, Column, FontStyle, FontWeight, FontWidth, View};

/// Specimens of two variable fonts, rasterized once: CFF2 and
/// TrueType. They are small subsets, so they are drawn here
/// instead of being registered for the application.
fn variable_weights() -> Column {
    use crate::typography::{Font, FontManager, FontManagerError, LayoutConfig, SubpixelOffset};
    use std::sync::{Arc, OnceLock};

    const KOREAN: &[u8] = include_bytes!("../../assets/fonts/NotoSansKR/NotoSansKR-VF-Subset.otf");
    const ROBOTO: &[u8] = include_bytes!("../../assets/fonts/Roboto/Roboto-VF-Subset.ttf");
    /// Logical size of a specimen and its pixels per unit.
    const WIDTH: usize = 240;
    const HEIGHT: usize = 48;
    const SCALE: usize = 3;
    static SPECIMENS: OnceLock<Vec<RgbImage>> = OnceLock::new();

    fn specimen(
        (data, text): (&'static [u8], &str),
        weight: FontWeight,
        width: FontWidth,
    ) -> Result<Option<RgbImage>, FontManagerError> {
        let family = crate::FontFamily::custom("Specimen");
        let mut fonts = FontManager::new();
        let font = Font::new(family.clone(), data);
        fonts.register(font.with_weight(weight).with_width(width))?;
        let mut style = crate::TextStyle::new((32 * SCALE) as f32);
        style.weight = weight;
        style.width = width;
        let text = fonts.layout(&family, text, &style, &LayoutConfig::new())?;
        let (width, height) = (WIDTH * SCALE, HEIGHT * SCALE);
        let baseline = (36 * SCALE) as i32;
        let mut pixels = vec![255u8; width * height * 3];
        for placed in text.layout.lines.iter().flat_map(|line| &line.glyphs) {
            let size = style.size;
            let glyph = fonts.glyph_at(placed.font_id, placed.id, size, SubpixelOffset::ZERO)?;
            let metrics = glyph.metrics();
            for (index, coverage) in glyph.coverage().iter().enumerate() {
                let column = (index % metrics.width) as i32;
                let row = (index / metrics.width) as i32;
                let x = (8 * SCALE) as i32 + placed.x.round() as i32 + metrics.bearing_x + column;
                let y = baseline - metrics.bearing_y + row;
                if (0..width as i32).contains(&x) && (0..height as i32).contains(&y) {
                    let at = (y as usize * width + x as usize) * 3;
                    for channel in &mut pixels[at..at + 3] {
                        *channel = (*channel).min(255 - coverage);
                    }
                }
            }
        }
        Ok(RgbImage::new_shared(Arc::from(pixels), width, height))
    }

    let specimens = SPECIMENS.get_or_init(|| {
        let weights = [
            FontWeight::Thin,
            FontWeight::Regular,
            FontWeight::Bold,
            FontWeight::Black,
        ];
        let normal = |font| weights.map(|weight| (font, weight, FontWidth::Normal));
        let roboto = (ROBOTO, "Haga & OVA ñ");
        normal((KOREAN, "한국어 AW"))
            .into_iter()
            .chain(normal(roboto))
            .chain([(roboto, FontWeight::Bold, FontWidth::Condensed)])
            .filter_map(|(font, weight, width)| specimen(font, weight, width).ok().flatten())
            .collect()
    });
    specimens
        .iter()
        .fold(Column::new().spacing(4), |column, image| {
            column.child(image.clone().cover(WIDTH, HEIGHT).build())
        })
}

pub(super) fn build(app: &GalleryApp, theme: &MaterialTheme) -> View {
    let _ = app;
    let on_surface = theme.colors.on_surface;
    let styled = |label: &str, text: &str, style: crate::TextStyle, color: Color| {
        Column::new().spacing(2).child(
            Text::new(format!("{label}: {text}"))
                .style(style)
                .color(color),
        )
    };

    let mut roles = Column::new().spacing(8);
    for (name, style) in [
        ("display", theme.typography.display),
        ("headline", theme.typography.headline),
        ("title", theme.typography.title),
        ("body", theme.typography.body),
        ("label", theme.typography.label),
        ("supporting", theme.typography.supporting),
    ] {
        let sample = if name == "display" || name == "headline" {
            "Kairux"
        } else {
            "MaterialTheme roles"
        };
        roles = roles.child(styled(name, sample, style, on_surface));
    }

    let mut weights = Column::new().spacing(4);
    for (name, weight) in [
        ("Thin 100", FontWeight::Thin),
        ("ExtraLight 200", FontWeight::ExtraLight),
        ("Light 300", FontWeight::Light),
        ("Regular 400", FontWeight::Regular),
        ("Medium 500", FontWeight::Medium),
        ("SemiBold 600", FontWeight::SemiBold),
        ("Bold 700", FontWeight::Bold),
        ("ExtraBold 800", FontWeight::ExtraBold),
        ("Black 900", FontWeight::Black),
    ] {
        weights = weights.child(
            Text::new(format!("{name} — Typography"))
                .size(20.0)
                .weight(weight)
                .color(on_surface),
        );
    }

    let mut scripts = Column::new().stretch().spacing(6);
    for (label, sample, tag) in [
        ("Arabic", "سلام بالعالم 123", *b"ARA "),
        ("Arabic marks", "السَّلَامُ لَا", *b"ARA "),
        ("Persian", "فارسی · گچپ · پارسی", *b"FAR "),
        ("Urdu", "اردو · پاکستان", *b"URD "),
        ("Hindi", "हिन्दी · क्षिति · राष्ट्र · कीर्ति", *b"HIN "),
        ("Marathi", "मराठी · दुसऱ्या · सूर्य", *b"MAR "),
        ("Chinese", "中文 · 你好世界", *b"ZHS "),
        ("Japanese", "日本語 · こんにちは", *b"JAN "),
        ("Korean", "한국어 · 안녕하세요", *b"KOR "),
    ] {
        scripts = scripts
            .child(Text::new(label).size(13.0).color(on_surface))
            .child(
                Text::new(sample)
                    .language_tag(tag)
                    .size(26.0)
                    .color(on_surface),
            );
    }
    Column::new()
        .spacing(16)
        .stretch()
        .child(section(theme, "Writing systems", "System font fallback and localized shaping.", scripts))
        .child(section(
            theme,
            "MaterialTheme roles",
            "Six typographic roles from the scheme.",
            roles,
        ))
        .child(section(
            theme,
            "Sizes",
            "Size in logical pixels via Text::size.",
            Column::new()
                .spacing(4)
                .child(Text::new("12 px").size(12.0).color(on_surface))
                .child(Text::new("14 px").size(14.0).color(on_surface))
                .child(Text::new("20 px").size(20.0).color(on_surface))
                .child(Text::new("32 px").size(32.0).color(on_surface))
                .child(Text::new("44 px").size(44.0).color(on_surface)),
        ))
        .child(section(
            theme,
            "Weights (FontWeight)",
            "Built-in Roboto: the engine picks the closest font to the requested weight.",
            weights,
        ))
        .child(section(
            theme,
            "Variable fonts",
            "One Noto Sans KR file (CFF2) and one Roboto file (TrueType) at weights 100, 400, 700 and 900, and Roboto Condensed at 700.",
            variable_weights(),
        ))
        .child(section(
            theme,
            "Style and width",
            "Real FontStyle and FontWidth from the typographic engine.",
            Column::new()
                .spacing(4)
                .child(
                    Text::new("Normal")
                        .font_style(FontStyle::Normal)
                        .color(on_surface),
                )
                .child(
                    Text::new("Italic")
                        .font_style(FontStyle::Italic)
                        .color(on_surface),
                )
                .child(
                    Text::new("Oblique")
                        .font_style(FontStyle::Oblique)
                        .color(on_surface),
                )
                .child(
                    Text::new("Condensed")
                        .font_width(FontWidth::Condensed)
                        .color(on_surface),
                )
                .child(
                    Text::new("SemiCondensed")
                        .font_width(FontWidth::SemiCondensed)
                        .color(on_surface),
                )
                .child(
                    Text::new("Normal width")
                        .font_width(FontWidth::Normal)
                        .color(on_surface),
                ),
        ))
        .child(section(
            theme,
            "Spacing and line height",
            "Letter spacing and multiline line height.",
            Column::new()
                .spacing(6)
                .child(
                    Text::new("No spacing")
                        .letter_spacing(0.0)
                        .color(on_surface),
                )
                .child(
                    Text::new("Spacing 2")
                        .letter_spacing(2.0)
                        .color(on_surface),
                )
                .child(
                    Text::new("Spacing 6")
                        .letter_spacing(6.0)
                        .color(on_surface),
                )
                .child(
                    Text::new("Line one\nLine two\nLine three")
                        .line_height(2.0)
                        .color(on_surface),
                ),
        ))
        .child(section(
            theme,
            "Color and family",
            "Free color per text; Roboto is the built-in family.",
            Column::new()
                .spacing(4)
                .child(Text::new("Primary").color(theme.colors.primary))
                .child(Text::new("secondary").color(theme.colors.secondary_container))
                .child(Text::new("tertiary").color(theme.colors.tertiary_container))
                .child(Text::new("Roboto (only built-in)").color(on_surface)),
        ))
        .child(section(
            theme,
            "Supported characters",
            "Real Roboto accents, signs, and digits.",
            Text::new("ÁÉÍÓÚ áéíóú ñ ¡Hola! ¿Qué tal? 0123456789 +-=()").color(on_surface),
        ))
        .child(section(
            theme,
            "Unicode (M06.5)",
            "UAX #29 grapheme clusters (Unicode 15.0), GSUB liga subset, and cross-font fallback to .notdef where the font lacks a glyph.",
            Column::new()
                .spacing(4)
                .child(
                    Text::new("Combining: e\u{301} o\u{308} a\u{301} n\u{303}")
                        .color(on_surface),
                )
                .child(wrapped_text(
                    theme,
                    "Emoji: 😀 🔥 👍🏽 ❤️ 1️⃣ 🇨🇴 👨‍👩‍👧 · as text: ❤︎ ©",
                ))
                .child(
                    Text::new("😀 🌮 🚀 🐶")
                        .size(40.0)
                        .color(on_surface),
                )
                .child(
                    Text::new("Ligature: office file flow")
                        .color(on_surface),
                )
                .child(
                    Text::new("Fallback probe: OK ✓ done")
                        .color(on_surface),
                )
                .child(
                    Text::new("Accents typed apart: cafe\u{301} · n\u{303}andu\u{301} · \u{1112}\u{1161}\u{11AB}")
                        .color(on_surface),
                )
                .child(
                    Text::new("Soft hyphen: tipo\u{AD}gra\u{AD}fía")
                        .color(on_surface),
                )
                .child(
                    Text::new("Spaced: نَصّ · हिन्दी · e\u{308}q\u{301}a")
                        .letter_spacing(4.0)
                        .color(on_surface),
                )
                .child(wrapped_text(theme, "Line breaking: 中文没有空格。日本語の文章。 한국어 문장."))
                .child(wrapped_text(
                    theme,
                    "A well-known multiline paragraph that wraps at spaces and after hyphens while keeping closing punctuation attached to its word, even across several lines of narrow text.",
                )),
        ))
        .build()
}
