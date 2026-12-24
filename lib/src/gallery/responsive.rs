//! Phase 07C gallery screen: breakpoints, viewport metrics
//! (orientation, insets, keyboard), distribution changes
//! and long-word wrapping. Buttons 800..=803 belong here.

use super::GalleryApp;
use super::{responsive_row, section};
use crate::material::MaterialTheme;
use crate::widgets::{
    AdaptiveGrid, Align, Breakpoints, Button, Column, ComponentVariant, Container, Expanded,
    HeightBreakpoints, Responsive, Row, SizeClass, Text, TextField, WidgetKey,
};
use crate::{ButtonId, Color, SizedBox, TextWrap, View};

fn panel(theme: &MaterialTheme, label: &str, color: Color, on_color: Color) -> View {
    SizedBox::new()
        .width(160)
        .height(48)
        .background(color)
        .rounded(crate::widgets::logical_px(theme.tokens.shape.small))
        .child(Align::center(Text::new(label.to_string()).color(on_color)))
        .build()
}

pub(super) fn build(
    app: &GalleryApp,
    theme: &MaterialTheme,
    ctx: &mut crate::widgets::BuildContext,
) -> View {
    ctx.set_theme(theme.clone());
    let viewport = ctx.viewport();
    let breakpoints = Breakpoints::default();
    let auto_class = viewport.size_class(&breakpoints);
    let shown_class = match app.resp_mode {
        1 => SizeClass::Compact,
        2 => SizeClass::Medium,
        3 => SizeClass::Expanded,
        _ => auto_class,
    };
    let distribution = match shown_class {
        SizeClass::Compact => Column::new()
            .spacing(8)
            .child(panel(
                theme,
                "A",
                theme.colors.primary,
                theme.colors.on_primary,
            ))
            .child(panel(
                theme,
                "B",
                theme.colors.secondary_container,
                theme.colors.on_secondary_container,
            ))
            .child(panel(
                theme,
                "C",
                theme.colors.tertiary_container,
                theme.colors.on_tertiary_container,
            ))
            .build(),
        SizeClass::Medium => Column::new()
            .spacing(8)
            .child(
                Row::new()
                    .spacing(8)
                    .child(Expanded::new(panel(
                        theme,
                        "A",
                        theme.colors.primary,
                        theme.colors.on_primary,
                    )))
                    .child(Expanded::new(panel(
                        theme,
                        "B",
                        theme.colors.secondary_container,
                        theme.colors.on_secondary_container,
                    ))),
            )
            .child(panel(
                theme,
                "C",
                theme.colors.tertiary_container,
                theme.colors.on_tertiary_container,
            ))
            .build(),
        SizeClass::Expanded => Row::new()
            .spacing(8)
            .child(Expanded::new(panel(
                theme,
                "A",
                theme.colors.primary,
                theme.colors.on_primary,
            )))
            .child(Expanded::new(panel(
                theme,
                "B",
                theme.colors.secondary_container,
                theme.colors.on_secondary_container,
            )))
            .child(Expanded::new(panel(
                theme,
                "C",
                theme.colors.tertiary_container,
                theme.colors.on_tertiary_container,
            )))
            .build(),
    };

    let mode_button = |id: u64, label: &str| {
        Button::new(label)
            .id(ButtonId(id))
            .variant_with_theme(theme, ComponentVariant::Secondary)
            .build()
    };
    let line = |value: String| {
        theme.styled_text(
            value,
            theme.typography.supporting,
            theme.colors.on_surface_variant,
        )
    };

    Column::new()
        .spacing(16)
        .stretch()
        .child(section(
            theme,
            "Viewport metrics",
            "Window size, available area, orientation, class, and insets from BuildContext::viewport().",
            Column::new()
                .spacing(4)
                .child(line(format!(
                    "Window: {:.0}×{:.0} · available: {:.0}×{:.0} · density {:.2}",
                    viewport.logical_width,
                    viewport.logical_height,
                    viewport.available_width(),
                    viewport.available_height(),
                    viewport.density
                )))
                // KCP.01C: the authoritative physical surface
                // behind the logical viewport. Exact logical
                // (physical / density) may differ by <1px from
                // the integer layout size after rounding.
                .child(line({
                    let d = ctx.diagnostics();
                    format!(
                        "Surface: {}×{} physical @ {:.2} (exact logical {:.1}×{:.1})",
                        d.physical_width,
                        d.physical_height,
                        d.density,
                        d.physical_width as f32 / d.density,
                        d.physical_height as f32 / d.density
                    )
                }))
                // KCP.01D: density provenance and current
                // monitor (Linux XRandR) when the host can
                // determine them; unavailable is shown as such.
                .child(line({
                    let d = ctx.diagnostics();
                    match &d.display_monitor {
                        Some(name) => format!(
                            "Density source: {:?} · monitor: {name}",
                            d.density_source
                        ),
                        None => format!("Density source: {:?}", d.density_source),
                    }
                }))
                .child(line(format!(
                    "Orientation: {:?} · automatic class: {:?}",
                    viewport.orientation(),
                    auto_class
                )))
                .child(line(format!(
                    "Axes: W {:?} · H {:?} · {:?} ({:.2})",
                    auto_class,
                    viewport.height_class(&HeightBreakpoints::default()),
                    viewport.aspect_class(),
                    viewport.aspect_ratio()
                )))
                .child(line(format!(
                    "Insets: {:.0}/{:.0}/{:.0}/{:.0} · keyboard: {} · occlusion {:.0}",
                    viewport.insets.top,
                    viewport.insets.left,
                    viewport.insets.bottom,
                    viewport.insets.right,
                    viewport.keyboard_visible,
                    viewport.keyboard_height
                ))),
        ))
        .child(section(
            theme,
            "Adaptive distribution",
            "The same build switches from column to rows by class; force it with the buttons (800-803).",
            Column::new()
                .spacing(8)
                .child(
                    responsive_row(
                        ctx,
                        vec![
                            mode_button(800, "Auto"),
                            mode_button(801, "Compact"),
                            mode_button(802, "Medium"),
                            mode_button(803, "Expanded"),
                        ],
                    ),
                )
                .child(theme.card(distribution)),
        ))
        .child(section(
            theme,
            "Long words",
            "A URL without spaces breaks by characters within 220px; normal text wraps by words.",
            SizedBox::new()
                .width(220)
                .child(
                    Column::new()
                        .spacing(6)
                        .child(
                            Text::new("https://kairux.dev/a/very/long/path/to/test")
                                .style(theme.typography.body)
                                .color(theme.colors.on_surface)
                                .font_family(theme.typography.family.clone())
                                .wrap(TextWrap::Word),
                        )
                        .child(
                            Text::new(
                                "And a normal paragraph that wraps by words at the same bounded width.",
                            )
                            .style(theme.typography.body)
                            .color(theme.colors.on_surface_variant)
                            .font_family(theme.typography.family.clone())
                            .wrap(TextWrap::Word),
                        ),
                ),
        ))
        .child(section(
            theme,
            "Adaptive grid (KDX-R0)",
            "Column count derives from the container width via LayoutBuilder constraints: resize the window and cells reflow.",
            AdaptiveGrid::new(WidgetKey::new("gallery-responsive", "grid"))
                .min_item_width(160)
                .spacing(8, 8)
                .max_columns(6)
                .children(
                    ["G0", "G1", "G2", "G3", "G4", "G5", "G6", "G7"]
                        .into_iter()
                        .map(|label| {
                            panel(theme, label, theme.colors.primary_container, theme.colors.on_primary_container)
                        })
                        .collect::<Vec<_>>(),
                )
                .build_with_context(ctx),
        ))
        .child(section(
            theme,
            "Aspect ratio (KDX-R0)",
            "AspectRatio contain-fits its allotment; inside a column the height allotment is the remaining space, so this screen sizes the box from the viewport instead (the widget itself is covered by unit/integration tests).",
            {
                let (w, h) = crate::widgets::aspect_contain_size(
                    // Reserve the section card padding so the
                    // box never widens the 393px narrow budget.
                    Some((viewport.available_width() as usize).saturating_sub(40)),
                    Some(300),
                    16.0 / 9.0,
                );
                // Row (no stretch) so the fixed contain size
                // is not overridden by the section column.
                Row::new().child(
                    Container::new()
                        .width(w)
                        .height(h)
                        .background(theme.colors.primary)
                        .rounded(8)
                        .child(
                            Column::new()
                                .child(crate::widgets::Spacer::new())
                                .child(Align::center(
                                    Text::new("16:9").color(theme.colors.on_primary),
                                ))
                                .child(crate::widgets::Spacer::new()),
                        )
                        .build(),
                )
            },
        ))
        .child(section(
            theme,
            "Container-relative (KDX-R0)",
            "A 280px sidebar inside the full window: the switch classifies by its own allotment, not by the window width.",
            Container::new()
                .width(280)
                .child_ctx(
                    ctx,
                    Responsive::new(WidgetKey::new("gallery-responsive", "switch"))
                        .compact(Text::new("Compact container layout"))
                        .expanded(Text::new("Expanded container layout")),
                ),
        ))
        .child(section(
            theme,
            "Keyboard and insets",
            "The field keeps focus and IME; the bottom panel applies the top inset reported by the host.",
            Column::new()
                .spacing(8)
                .child(
                    TextField::new(WidgetKey::new("gallery-responsive", "field"), ButtonId(810))
                        .initial("Hello")
                        .placeholder("Type here")
                        .label(Text::new("Adaptive field").color(theme.colors.on_surface))
                        .helper(
                            Text::new(
                                "With the keyboard open, the window shrinks and the metrics above change.",
                            )
                            .style(theme.typography.supporting)
                            .color(theme.colors.on_surface_variant)
                            .wrap(TextWrap::Word),
                        )
                        .themed()
                        .build(ctx),
                )
                .child(
                    SizedBox::new()
                        .padding(viewport.insets.top.round().max(0.0) as usize)
                        .background(theme.colors.primary_container)
                        .rounded(crate::widgets::logical_px(theme.tokens.shape.small))
                        .child(Text::new(format!(
                            "Top inset applied: {:.0}px",
                            viewport.insets.top
                        ))),
                ),
        ))
        .build()
}
