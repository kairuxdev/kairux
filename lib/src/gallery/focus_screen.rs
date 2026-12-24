use super::GalleryApp;
use super::{responsive_row, section};
use crate::material::MaterialTheme;
use crate::widgets::{
    BuildContext, Button, Column, Focusable, Row, Text, TextField, TextFieldState, VirtualList,
    WidgetKey, Wrap,
};
use crate::{ButtonId, ScrollId, View};

fn button_for(name: &str) -> ButtonId {
    match name {
        "a" => ButtonId(411),
        "b" => ButtonId(412),
        _ => ButtonId(413),
    }
}

pub(super) fn build(app: &GalleryApp, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let ink = theme.colors.on_surface;

    // Main destinations (live order in app.focus_order).
    let mut boxes = Column::new().spacing(8);
    for key in &app.focus_order {
        boxes = boxes.child(
            Focusable::new(key.clone())
                .button_id(button_for(key.name()))
                .padding(10)
                .child(
                    Row::new()
                        .spacing(8)
                        .child(Text::new(format!("Destination {}", key.name())).color(ink))
                        .child(Button::new("Tap").id(button_for(key.name()))),
                )
                .build(ctx),
        );
    }
    let disabled = Focusable::new(WidgetKey::new("focus", "off"))
        .enabled(false)
        .padding(10)
        .child(Text::new("Disabled").color(theme.colors.on_surface_variant))
        .build(ctx);

    let virtual_rows = VirtualList::new(WidgetKey::new("gallery-focus", "list"), ScrollId(80))
        .item_count(50)
        .item_height(40)
        .height(160)
        .overscan(2)
        .item_builder(move |index, ctx| {
            Focusable::new(WidgetKey::new(
                "gallery-focus-rows",
                format!("item-{index}"),
            ))
            .button_id(ButtonId(700_000 + index as u64))
            .padding(6)
            .child(
                Row::new()
                    .spacing(8)
                    .child(Text::new(format!("Row {index}")).color(ink))
                    .child(Button::new("Tap").id(ButtonId(700_000 + index as u64))),
            )
            .build(ctx)
        })
        .build(ctx);

    let focused_text = match ctx.focused_widget() {
        Some(key) => format!("{}:{}", key.scope(), key.name()),
        None => "none".to_string(),
    };
    let destinations = ctx.focus_destination_count();
    let (window_focused, last, _lifecycle, _invalidation) = {
        let d = ctx.diagnostics();
        (
            d.window_focused,
            format!(
                "{} -> {}",
                d.last_focus_from.as_deref().unwrap_or("-"),
                d.last_focus_to.as_deref().unwrap_or("-")
            ),
            d.lifecycle.clone(),
            d.pending_invalidation.clone(),
        )
    };

    let field_a_key = WidgetKey::new("focus", "field-a");
    let field_a = TextField::new(field_a_key.clone(), ButtonId(901))
        .initial("Hello, Kairux")
        .placeholder("Type here")
        .build(ctx);
    ctx.bind_button(
        ButtonId(911),
        field_a_key.clone(),
        |s: &mut TextFieldState| {
            s.note_action("insert á (button)");
            s.controller_mut().insert_text("á")
        },
    );
    ctx.bind_button(
        ButtonId(912),
        field_a_key.clone(),
        |s: &mut TextFieldState| {
            s.note_action("delete backward (button)");
            s.controller_mut().delete_backward()
        },
    );
    ctx.bind_button(
        ButtonId(913),
        field_a_key.clone(),
        |s: &mut TextFieldState| {
            s.note_action("select all (button)");
            s.controller_mut().select_all()
        },
    );
    // Live diagnostics for field A (real state values,
    // read right after building it in this same pass).
    let (field_a_diag, ime_diag) = {
        // peek_state: the field already claimed its state when built.
        let s = ctx.peek_state::<TextFieldState>(&field_a_key);
        let (text, ime) = match s {
            Some(s) => {
                let c = s.controller();
                let composing = c.composing_range();
                let comp_text = match composing.clone() {
                    Some(r) => format!(
                        "{}..{} ({})",
                        r.start,
                        r.end,
                        c.composing_text().unwrap_or("")
                    ),
                    None => "none".to_string(),
                };
                let sel_utf16 = c.selection_utf16();
                (
                    format!(
                        "UTF-8 cursor: {} · Selection: {}..{} · UTF-16: {}..{} · Scalars: {} · Last: {}",
                        c.cursor(),
                        c.selection().start(),
                        c.selection().end(),
                        sel_utf16.0,
                        sel_utf16.1,
                        crate::editing::scalar_count(c.text()),
                        s.last_action().unwrap_or("—")
                    ),
                    format!("Composition: {} · len_utf16: {}", comp_text, c.len_utf16()),
                )
            }
            None => ("UTF-8 cursor: —".to_string(), "Composition: —".to_string()),
        };
        (
            Text::new(text)
                .color(theme.colors.on_surface_variant)
                .wrap(crate::TextWrap::Word),
            Text::new(ime)
                .color(theme.colors.on_surface_variant)
                .wrap(crate::TextWrap::Word),
        )
    };
    #[cfg(target_os = "linux")]
    let keyboard_support = "Physical keyboard: X11/XIM active in this Linux session";
    #[cfg(not(target_os = "linux"))]
    let keyboard_support = "Physical keyboard: no native input on this platform (use the buttons)";
    let keyboard_support = Text::new(keyboard_support)
        .color(theme.colors.on_surface_variant)
        .wrap(crate::TextWrap::Word);

    Column::new()
        .spacing(16)
        .stretch()
        .child(section(
            theme,
            "Three focusable destinations",
            "Tap a destination's button to focus it (border/background). Reordering does not transfer focus: it follows the key.",
            Column::new().spacing(8).child(boxes).child(disabled),
        ))
        .child(section(
            theme,
            "Focus controls",
            "Next/Previous traverse in registration order without wrapping; Clear releases.",
            responsive_row(
                ctx,
                vec![
                    Button::new("Next").id(ButtonId(401)).build(),
                    Button::new("Previous").id(ButtonId(402)).build(),
                    Button::new("Clear").id(ButtonId(403)).build(),
                ],
            ),
        ))
        .child(section(
            theme,
            "Reorder, remove, and restore",
            "Removing A while A has focus releases it (no transfer). Restoring reinitializes it unfocused.",
            responsive_row(
                ctx,
                vec![
                    Button::new("Reorder").id(ButtonId(404)).build(),
                    Button::new("Remove A").id(ButtonId(405)).build(),
                    Button::new("Restore A").id(ButtonId(406)).build(),
                ],
            ),
        ))
        .child(section(
            theme,
            "Focus inside VirtualList",
            "Focus a row, scroll it out of the built window: logical focus is released on rebuild.",
            virtual_rows,
        ))
        .child(section(
            theme,
            "Text Editing Controller",
            "Two independent editors with local state; the buttons are one input (the physical keyboard writes to the TextFields below).",
            Column::new()
                .spacing(12)
                .child(
                    Focusable::new(WidgetKey::new("focus", "editor-a"))
                        .button_id(ButtonId(801))
                        .padding(8)
                        .child(editor_demo(theme, ctx, WidgetKey::new("editors", "a"), 801, "Hello"))
                        .build(ctx),
                )
                .child(editor_demo(theme, ctx, WidgetKey::new("editors", "b"), 821, "Ábaco")),
        ))
        .child(section(
            theme,
            "TextField",
            "Real field: tap to focus and place the cursor; on Linux type with the keyboard (Tab/Shift+Tab traverse, Escape releases focus). The buttons exercise the controller without a keyboard.",
            Column::new()
                .spacing(8)
                .child(
                    Column::new()
                        .spacing(6)
                        .child(field_a)
                        .child(
                            Wrap::new()
                                .spacing(8)
                                .child(
                                    Button::new("Insert á").id(ButtonId(911)),
                                )
                                .child(
                                    Button::new("Delete backward").id(ButtonId(912)),
                                )
                                .child(
                                    Button::new("Select all").id(ButtonId(913)),
                                ),
                        )
                        .child(field_a_diag)
                        .child(ime_diag)
                        .child(keyboard_support),
                )
                .child(
                    TextField::new(WidgetKey::new("focus", "field-b"), ButtonId(902))
                        .placeholder("Empty field with placeholder")
                        .build(ctx),
                )
                .child(
                    TextField::new(WidgetKey::new("focus", "field-accents"), ButtonId(906))
                        .initial("Canción: áéíóú ñ")
                        .placeholder("Type with accents")
                        .build(ctx),
                )
                .child(
                    TextField::new(WidgetKey::new("focus", "field-off"), ButtonId(903))
                        .initial("Disabled")
                        .enabled(false)
                        .build(ctx),
                )
                .child(
                    TextField::new(WidgetKey::new("focus", "field-ro"), ButtonId(904))
                        .initial("Read-only")
                        .readonly(true)
                        .build(ctx),
                )
                .child(
                    crate::widgets::SizedBox::new()
                        .width(260)
                        .child(
                            TextField::new(
                                WidgetKey::new("focus", "field-long"),
                                ButtonId(905),
                            )
                            .initial("A long text that must scroll horizontally when edited")
                            .build(ctx),
                        ),
                ),
        ))
        .child(section(
            theme,
            "TextField in VirtualList",
            "Each visible row is an editable field with its own identity.",
            VirtualList::new(WidgetKey::new("gallery-focus", "fields"), ScrollId(81))
                .item_count(20)
                .item_height(40)
                .height(160)
                .overscan(2)
                .item_builder(|index, ctx| {
                    TextField::new(
                        WidgetKey::new("gallery-focus-fields", format!("item-{index}")),
                        ButtonId(950 + index as u64),
                    )
                    .initial(format!("Row {index}"))
                    .build(ctx)
                })
                .build(ctx),
        ))
        .child(section(
            theme,
            "Focus diagnostics",
            "Real Focus Manager values from this build.",
            Column::new()
                .spacing(4)
                .child(Text::new(format!("Focused: {focused_text}")).color(ink))
                .child(Text::new(format!("Registered destinations: {destinations}")).color(ink))
                .child(Text::new(format!("Last transition: {last}")).color(ink))
                .child(Text::new(format!(
                    "Window focus: {}",
                    if window_focused { "yes" } else { "no" }
                )).color(ink)),
        ))
        .build()
}

fn editor_demo(
    theme: &MaterialTheme,
    ctx: &mut BuildContext,
    key: WidgetKey,
    base: u64,
    initial: &str,
) -> View {
    use crate::editing::{TextEditingController, scalar_count, utf16_len};
    let (shown, stats) = {
        let c = ctx.state::<TextEditingController>(&key, || {
            TextEditingController::with_text(initial.to_string())
        });
        let shown = if c.is_empty() {
            "(empty)".to_string()
        } else {
            c.text().to_string()
        };
        let stats = format!(
            "bytes={} scalars={} utf16={} cursor={} sel={}..{}",
            c.len_bytes(),
            scalar_count(c.text()),
            utf16_len(c.text()),
            c.cursor(),
            c.selection().start(),
            c.selection().end()
        );
        (shown, stats)
    };
    let id = |offset: u64| ButtonId(base + offset);
    let bind = |ctx: &mut BuildContext, offset: u64, op: fn(&mut TextEditingController) -> bool| {
        ctx.bind_button(id(offset), key.clone(), op);
    };
    bind(ctx, 0, |c| c.insert_text("ñ"));
    bind(ctx, 1, |c| c.insert_text("á"));
    bind(ctx, 2, |c| c.move_left());
    bind(ctx, 3, |c| c.move_right());
    bind(ctx, 4, |c| c.move_start());
    bind(ctx, 5, |c| c.move_end());
    bind(ctx, 6, |c| c.select_all());
    bind(ctx, 7, |c| c.delete_backward());
    bind(ctx, 8, |c| c.delete_forward());
    bind(ctx, 9, |c| c.clear());
    bind(ctx, 10, |c| c.replace_selection("XX"));

    Column::new()
        .spacing(6)
        .child(Text::new(shown).color(theme.colors.on_surface))
        .child(
            Text::new(stats)
                .style(theme.typography.supporting)
                .color(theme.colors.on_surface_variant),
        )
        .child(responsive_row(
            ctx,
            vec![
                Button::new("Insert ñ").id(id(0)).build(),
                Button::new("Insert á").id(id(1)).build(),
                Button::new("<").id(id(2)).build(),
                Button::new(">").id(id(3)).build(),
                Button::new("Start").id(id(4)).build(),
                Button::new("End").id(id(5)).build(),
            ],
        ))
        .child(responsive_row(
            ctx,
            vec![
                Button::new("Select all").id(id(6)).build(),
                Button::new("Delete backward").id(id(7)).build(),
                Button::new("Delete forward").id(id(8)).build(),
                Button::new("Clear").id(id(9)).build(),
                Button::new("Replace sel.").id(id(10)).build(),
            ],
        ))
        .build()
}
