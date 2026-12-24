use super::GalleryApp;
use super::section;
use crate::material::MaterialTheme;
use crate::widgets::{BuildContext, CounterWidget, Text, Wrap};
use crate::{Button, ButtonId, View};

fn counter_button(name: &str) -> ButtonId {
    match name {
        "a" => ButtonId(51),
        "b" => ButtonId(52),
        _ => ButtonId(53),
    }
}

pub(super) fn build(app: &GalleryApp, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let mut counters = Wrap::new().spacing(12);
    for key in &app.order {
        counters =
            counters.child(CounterWidget::new(key.clone(), counter_button(key.name())).build(ctx));
    }
    let retained = ctx.claimed_count();

    crate::Column::new()
        .spacing(16)
        .stretch()
        .child(section(
            theme,
            "Local counters",
            "Each counter is a CounterWidget with its own WidgetKey: state follows the key, not the position.",
            counters,
        ))
        .child(section(
            theme,
            "Identity controls",
            "Reordering reverses the order without swapping counters; removing frees state; restoring reinitializes it.",
            Wrap::new()
                .spacing(8)
                .child(Button::new("Reorder").id(ButtonId(71)))
                .child(Button::new("Remove c").id(ButtonId(72)))
                .child(Button::new("Restore c").id(ButtonId(73))),
        ))
        .child(section(
            theme,
            "State diagnostics",
            "States currently retained in the Runtime store (from this build).",
            Text::new(format!("Local states retained after this build: {retained}"))
                .color(theme.colors.on_surface)
                .wrap(crate::TextWrap::Word),
        ))
        .build()
}
