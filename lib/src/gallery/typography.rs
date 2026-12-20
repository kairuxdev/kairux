use super::GalleryApp;
use super::{section, wrapped_text};
use crate::material::MaterialTheme;
use crate::widgets::Text;
use crate::{Color, Column, FontStyle, FontWeight, FontWidth, View};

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
        ("Hindi", "हिन्दी · क्षिति", *b"HIN "),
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
            "Real Roboto accents, signs, and digits (no emoji or advanced shaping).",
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
                    "Emoji ZWJ sequence: 👨‍👩‍👧 (tofu where unsupported)",
                ))
                .child(
                    Text::new("Ligature: office file flow")
                        .color(on_surface),
                )
                .child(
                    Text::new("Fallback probe: OK ✓ done")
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
