use super::GalleryApp;
use super::section;
use crate::material::MaterialTheme;
use crate::widgets::{
    BuildContext, Button, Checkbox, Column, CounterWidget, ExpandableTile, ListTile, RadioGroup,
    Row, SelectableChip, Slider, SliderState, Switch, Text, WidgetKey,
};
use crate::{ButtonId, View};

pub(super) fn build(app: &GalleryApp, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let _ = app;
    Column::new()
        .spacing(16)
        .stretch()
        .child(section(
            theme,
            "Buttons",
            "Flat, themed tonal, with a custom child and no identity (inert).",
            Column::new()
                .spacing(8)
                .child(Button::new("Flat").id(ButtonId(62)))
                .child(theme.filled_tonal_button(ButtonId(63), "Themed tonal"))
                .child(
                    Button::new("").id(ButtonId(64)).child(
                        Column::new()
                            .child(Text::new("With child:").color(theme.colors.on_surface))
                            .child(
                                Text::new(format!("App counter: {}", app.app_clicks.get()))
                                    .color(theme.colors.on_surface),
                            ),
                    ),
                )
                .child(Button::new("No identity (inert)")),
        ))
        .child(section(
            theme,
            "Interactive ListTile",
            "The whole row is a button (id 65).",
            ListTile::new()
                .id(ButtonId(65))
                .title(Text::new("Interactive row").color(theme.colors.on_surface))
                .subtitle(
                    Text::new("Tap me and watch the log").color(theme.colors.on_surface_variant),
                ),
        ))
        .child(section(
            theme,
            "CounterWidget",
            "Counter with independent local state (State & Identity screen for more controls).",
            Row::new().spacing(12).child(
                CounterWidget::new(WidgetKey::new("gallery-interactive", "solo"), ButtonId(66))
                    .build(ctx),
            ),
        ))
        .child(section(
            theme,
            "Checkbox",
            "Two independent and one disabled (checked).",
            Column::new()
                .spacing(8)
                .child(
                    Checkbox::new(
                        WidgetKey::new("gallery-interactive", "check-a"),
                        ButtonId(201),
                    )
                    .label("Accept the terms")
                    .build(ctx),
                )
                .child(
                    Checkbox::new(
                        WidgetKey::new("gallery-interactive", "check-b"),
                        ButtonId(202),
                    )
                    .label("Subscribe to news")
                    .initial(true)
                    .build(ctx),
                )
                .child(
                    Checkbox::new(
                        WidgetKey::new("gallery-interactive", "check-off"),
                        ButtonId(203),
                    )
                    .label("Disabled (checked)")
                    .initial(true)
                    .enabled(false)
                    .build(ctx),
                ),
        ))
        .child(section(
            theme,
            "Switch",
            "Switch enabled and disabled.",
            Column::new()
                .spacing(8)
                .child(
                    Switch::new(
                        WidgetKey::new("gallery-interactive", "switch-a"),
                        ButtonId(204),
                    )
                    .label("Notifications")
                    .build(ctx),
                )
                .child(
                    Switch::new(
                        WidgetKey::new("gallery-interactive", "switch-off"),
                        ButtonId(205),
                    )
                    .label("Disabled")
                    .initial(true)
                    .enabled(false)
                    .build(ctx),
                ),
        ))
        .child(section(
            theme,
            "RadioGroup",
            "Exclusive selection: light initially, one disabled.",
            RadioGroup::new(
                WidgetKey::new("gallery-interactive", "radio"),
                ButtonId(210),
            )
            .option("claro", Text::new("Light").color(theme.colors.on_surface))
            .option("oscuro", Text::new("Dark").color(theme.colors.on_surface))
            .disabled_option(
                "sistema",
                Text::new("System (disabled)").color(theme.colors.on_surface_variant),
            )
            .initial("claro")
            .build(ctx),
        ))
        .child(section(
            theme,
            "SelectableChip",
            "Three independent selectable chips.",
            Row::new()
                .spacing(8)
                .child(
                    SelectableChip::new(
                        WidgetKey::new("gallery-interactive", "chip-a"),
                        ButtonId(221),
                        "Alpha",
                    )
                    .initial(true)
                    .build(ctx),
                )
                .child(
                    SelectableChip::new(
                        WidgetKey::new("gallery-interactive", "chip-b"),
                        ButtonId(222),
                        "Beta",
                    )
                    .build(ctx),
                )
                .child(
                    SelectableChip::new(
                        WidgetKey::new("gallery-interactive", "chip-c"),
                        ButtonId(223),
                        "Gamma",
                    )
                    .initial(true)
                    .enabled(false)
                    .build(ctx),
                ),
        ))
        .child(section(
            theme,
            "ExpandableTile",
            "Interactive header and content with a button inside.",
            ExpandableTile::new(WidgetKey::new("gallery-interactive", "exp"), ButtonId(230))
                .title(Text::new("Expandable panel").color(theme.colors.on_surface))
                .content(
                    Column::new()
                        .spacing(6)
                        .child(
                            Text::new("Expanded content goes here.").color(theme.colors.on_surface),
                        )
                        .child(Button::new("Button inside").id(ButtonId(231))),
                )
                .build(ctx),
        ))
        .child(section(
            theme,
            "Slider",
            "Drag the thumb or tap the track; the progress below follows the same value.",
            slider_with_progress(theme, ctx),
        ))
        .child(section(
            theme,
            "Event log",
            "Latest event received by the gallery app.",
            Text::new(format!("Latest event: {}", app.last_event.get()))
                .color(theme.colors.on_surface),
        ))
        .build()
}

fn slider_with_progress(theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let key = WidgetKey::new("gallery-interactive", "slider");
    let slider = Slider::new(key.clone(), ButtonId(240))
        .themed()
        .range(0.0, 100.0)
        .step(5.0)
        .initial(25.0)
        .label(Text::new("Volume").color(theme.colors.on_surface))
        .build(ctx);
    let value = ctx
        .peek_state::<SliderState>(&key)
        .map(|state| state.value())
        .unwrap_or(0.0);
    Column::new()
        .spacing(6)
        .stretch()
        .child(slider)
        .child(theme.primary_progress(value / 100.0))
        .build()
}
