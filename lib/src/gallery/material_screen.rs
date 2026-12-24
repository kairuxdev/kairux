use super::GalleryApp;
use super::section;
use crate::material::MaterialTheme;
use crate::widgets::{
    BuildContext, Button, Column, Icon, IconButton, IconGlyph, Row, Surface, SurfaceTone, Text,
    Wrap,
};
use crate::{ButtonId, Color, SizedBox, View};

pub(super) fn build(app: &GalleryApp, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let colors = &theme.colors;
    let swatch = |name: &str, color: Color| {
        Row::new()
            .spacing(8)
            .cross_alignment(crate::CrossAxisAlignment::Center)
            .child(
                SizedBox::new()
                    .size(36, 14)
                    .background(color)
                    .outline(Color(150, 150, 150)),
            )
            .child(Text::new(name.to_string()).color(theme.colors.on_surface))
    };

    let toggle_label = if app.dark {
        "Dark theme (tap for light)"
    } else {
        "Light theme (tap for dark)"
    };

    Column::new()
        .spacing(16)
        .stretch()
        .child(section(
            theme,
            "Theme",
            "Light/dark MaterialTheme from the scheme, built on the fly: the whole gallery recolors.",
            Button::new(toggle_label).id(ButtonId(91)),
        ))
        .child(section(
            theme,
            "Color roles",
            "Full ColorScheme of the active theme.",
            Column::new()
                .spacing(4)
                .child(swatch("surface", colors.surface))
                .child(swatch("on_surface", colors.on_surface))
                .child(swatch("on_surface_variant", colors.on_surface_variant))
                .child(swatch("elevated", colors.elevated))
                .child(swatch("primary", colors.primary))
                .child(swatch("on_primary", colors.on_primary))
                .child(swatch("primary_container", colors.primary_container))
                .child(swatch("on_primary_container", colors.on_primary_container))
                .child(swatch("secondary_container", colors.secondary_container))
                .child(swatch("on_secondary_container", colors.on_secondary_container))
                .child(swatch("tertiary_container", colors.tertiary_container))
                .child(swatch("on_tertiary_container", colors.on_tertiary_container)),
        ))
        .child(section(
            theme,
            "Theme mode (M07.1)",
            "Explicit Light/Dark are never overridden by the system; System follows the host appearance (on desktop, KAIRUX_SYSTEM_THEME).",
            Column::new()
                .spacing(8)
                .child(
                    Wrap::new()
                        .spacing(8)
                        .child(Button::new("Light").id(ButtonId(93)))
                        .child(Button::new("Dark").id(ButtonId(94)))
                        .child(Button::new("System").id(ButtonId(95))),
                )
                .child(Text::new(format!("Active mode: {:?}", app.theme_mode)).color(theme.colors.on_surface)),
        ))
        .child(section(
            theme,
            "Design tokens",
            "Logical scales of the active theme (spacing/shape/component).",
            Column::new()
                .spacing(4)
                .child(Text::new(format!(
                    "spacing xs={:.0} sm={:.0} md={:.0}",
                    theme.tokens.spacing.xs,
                    theme.tokens.spacing.sm,
                    theme.tokens.spacing.md
                )).color(theme.colors.on_surface))
                .child(Text::new(format!(
                    "spacing lg={:.0} xl={:.0}",
                    theme.tokens.spacing.lg,
                    theme.tokens.spacing.xl
                )).color(theme.colors.on_surface))
                .child(Text::new(format!(
                    "shape s={:.0} m={:.0} l={:.0}",
                    theme.tokens.shape.small,
                    theme.tokens.shape.medium,
                    theme.tokens.shape.large
                )).color(theme.colors.on_surface))
                .child(Text::new(format!(
                    "elevation card={} dialog={}",
                    theme.tokens.elevation.card,
                    theme.tokens.elevation.dialog
                )).color(theme.colors.on_surface))
                .child(Text::new(format!(
                    "component button={:.0} card={:.0}",
                    theme.tokens.component.button_padding,
                    theme.tokens.component.card_padding
                )).color(theme.colors.on_surface))
                .child(Text::new(format!(
                    "input={:.0} touch={:.0} avatar={:.0}",
                    theme.tokens.component.input_padding,
                    theme.tokens.component.touch_target,
                    theme.tokens.component.avatar_size
                )).color(theme.colors.on_surface)),
        ))
        .child(section(
            theme,
            "Scoped override",
            "A derived theme (own accent) applied only to this row; the rest keeps the active theme.",
            Column::new()
                .spacing(8)
                .child(theme.card(Text::new("Normal").color(theme.colors.on_surface).build()))
                .child(
                    crate::widgets::Card::new()
                        .themed(&theme.clone().with_accent(Color(120, 80, 200)))
                        .child(Text::new("Derived").color(theme.colors.on_surface).build())
                        .build(),
                )
                .child(
                    Button::new("Derived")
                        .themed(&theme.clone().with_accent(Color(120, 80, 200)))
                        .id(ButtonId(96)),
                ),
        ))
        .child(section(
            theme,
            "Control states",
            "Enabled, disabled, selected, and focused resolved from the theme.",
            Column::new()
                .spacing(8)
                .child(
                    Wrap::new()
                        .spacing(8)
                        .child(Button::new("Normal").themed(theme).id(ButtonId(97)))
                        .child(Button::new("Disabled").themed(theme).enabled(false).id(ButtonId(98))),
                )
                .child(
                    Wrap::new()
                        .spacing(8)
                        .child(Button::new("Selected").themed(theme).selected(true).id(ButtonId(99)))
                        .child(
                            Button::new("Focused").themed(theme)
                                .state(crate::widgets::ControlState::default().focused(true))
                                .id(ButtonId(100)),
                        ),
                ),
        ))
        .child(section(
            theme,
            "Icons (M07.2)",
            "Starter catalog on the 24-unit grid; color resolves from the active theme.",
            Column::new()
                .spacing(8)
                .child({
                    let mut row = Row::new().spacing(8);
                    for glyph in IconGlyph::ALL.iter().take(10) {
                        row = row.child_ctx(ctx, Icon::new(*glyph));
                    }
                    row
                })
                .child({
                    let mut row = Row::new().spacing(8);
                    for glyph in IconGlyph::ALL.iter().skip(10) {
                        row = row.child_ctx(ctx, Icon::new(*glyph).size(32.0));
                    }
                    row
                }),
        ))
        .child(section(
            theme,
            "IconButton",
            "Stable identity and accessible label required; states from the active theme.",
            Wrap::new()
                .spacing(8)
                .child_ctx(
                    ctx,
                    IconButton::new(ButtonId(101), IconGlyph::Search, "Search")
                        .tooltip("Search"),
                )
                .child_ctx(
                    ctx,
                    IconButton::new(ButtonId(102), IconGlyph::Settings, "Settings")
                        .enabled(false),
                )
                .child_ctx(
                    ctx,
                    IconButton::new(ButtonId(103), IconGlyph::Moon, "Dark")
                        .selected(true),
                ),
        ))
        .child(section(
            theme,
            "Surfaces",
            "Semantic theme tones and nested surfaces.",
            Column::new()
                .spacing(8)
                .child(
                    Row::new()
                        .spacing(8)
                        .child_ctx(
                            ctx,
                            Surface::new()
                                .tone(SurfaceTone::PrimaryContainer)
                                .padding(8)
                                .child(Text::new("Primary").color(theme.colors.on_primary_container)),
                        )
                        .child_ctx(
                            ctx,
                            Surface::new()
                                .tone(SurfaceTone::SecondaryContainer)
                                .padding(8)
                                .child(Text::new("Secondary").color(theme.colors.on_secondary_container)),
                        ),
                )
                .child({
                    let inner = Surface::new()
                        .tone(SurfaceTone::TertiaryContainer)
                        .padding(8)
                        .child(Text::new("Nested").color(theme.colors.on_tertiary_container))
                        .build_with_context(ctx);
                    Surface::new()
                        .tone(SurfaceTone::Elevated)
                        .padding(8)
                        .child(inner)
                        .build_with_context(ctx)
                }),
        ))
        .child(section(
            theme,
            "Themed components",
            "Card, badge, progress, and tonal button with scheme roles.",
            Column::new()
                .spacing(8)
                .child(theme.card(Text::new("Material card").color(theme.colors.on_surface).build()))
                .child(Row::new().spacing(8).child(theme.badge("Theme")).child(theme.filled_tonal_button(ButtonId(92), "Tonal")))
                .child(theme.primary_progress(0.65)),
        ))
        .build()
}
