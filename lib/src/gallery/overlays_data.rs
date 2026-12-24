//! M07.4 gallery screen: professional overlays (Dialog,
//! Toast) over the existing overlay host, a virtualized
//! DataTable, and feedback components (EmptyState, Alert,
//! Skeleton, CircularProgress). Button ids 1600..=1899
//! belong to this screen.

use super::{section, wrapped_text};
use crate::material::MaterialTheme;
use crate::widgets::{
    Alert, AlertSeverity, BuildContext, Button, CircularProgress, Column, DataColumn, DataTable,
    DataTableState, Dialog, DialogAction, EmptyState, IconGlyph, Row, Skeleton, Text, Toast,
    WidgetKey, Wrap, overlay_host,
};
use crate::{ButtonId, ScrollId, View};

const OPEN_DIALOG_ID: ButtonId = ButtonId(1600);
const DIALOG_BARRIER_ID: ButtonId = ButtonId(1601);
const DIALOG_CANCEL_ID: ButtonId = ButtonId(1602);
const DIALOG_DELETE_ID: ButtonId = ButtonId(1603);
const SHOW_TOAST_ID: ButtonId = ButtonId(1604);
const TOAST_ACTION_ID: ButtonId = ButtonId(1605);
const HIDE_TOAST_ID: ButtonId = ButtonId(1606);
const EMPTY_ACTION_ID: ButtonId = ButtonId(1610);
const ALERT_DISMISS_ID: ButtonId = ButtonId(1611);
// DataTable rows occupy 1700..=1899 (200 rows).
const TABLE_FIRST_ROW_ID: ButtonId = ButtonId(1700);
// Header buttons occupy 1650..=1652.
const TABLE_FIRST_HEADER_ID: ButtonId = ButtonId(1650);
const TABLE_SCROLL: ScrollId = ScrollId(1700);
const TABLE_H_SCROLL: ScrollId = ScrollId(1701);
const CIRCULAR_KEY: &str = "gallery-overlays-data";

#[derive(Debug, Clone, Default)]
struct OverlaysDemoState {
    dialog_open: bool,
    sort_column: Option<usize>,
    sort_descending: bool,
    /// Live toasts as (serial, message); bounded to three
    /// by the show handler (oldest drops first).
    toasts: Vec<(u64, String)>,
    next_toast: u64,
    last_event: String,
}

fn demo_key() -> WidgetKey {
    WidgetKey::new(CIRCULAR_KEY, "demo")
}

pub(super) fn build(
    _app: &super::GalleryApp,
    theme: &MaterialTheme,
    ctx: &mut BuildContext,
) -> View {
    ctx.set_theme(theme.clone());
    let viewport = ctx.viewport();
    let key = demo_key();

    let (dialog_open, toasts, last_event, sort_column, sort_descending) = {
        let state = ctx.state::<OverlaysDemoState>(&key, OverlaysDemoState::default);
        (
            state.dialog_open,
            state.toasts.clone(),
            state.last_event.clone(),
            state.sort_column,
            state.sort_descending,
        )
    };
    ctx.bind_button(
        OPEN_DIALOG_ID,
        key.clone(),
        |state: &mut OverlaysDemoState| {
            state.dialog_open = true;
            true
        },
    );
    ctx.bind_button(
        DIALOG_BARRIER_ID,
        key.clone(),
        |state: &mut OverlaysDemoState| {
            if state.dialog_open {
                state.dialog_open = false;
                state.last_event = "Dialog dismissed (barrier)".to_string();
                true
            } else {
                false
            }
        },
    );
    ctx.bind_button(
        DIALOG_CANCEL_ID,
        key.clone(),
        |state: &mut OverlaysDemoState| {
            state.dialog_open = false;
            state.last_event = "Dialog cancelled".to_string();
            true
        },
    );
    ctx.bind_button(
        DIALOG_DELETE_ID,
        key.clone(),
        |state: &mut OverlaysDemoState| {
            state.dialog_open = false;
            state.last_event = "Draft deleted".to_string();
            true
        },
    );
    ctx.bind_back(key.clone(), |state: &mut OverlaysDemoState| {
        if state.dialog_open {
            state.dialog_open = false;
            state.last_event = "Dialog dismissed (back)".to_string();
            true
        } else {
            false
        }
    });
    ctx.bind_button(
        SHOW_TOAST_ID,
        key.clone(),
        |state: &mut OverlaysDemoState| {
            let serial = state.next_toast;
            state.next_toast += 1;
            let message =
                ["Message sent", "Draft saved", "Sync complete"][(serial % 3) as usize].to_string();
            state.toasts.push((serial, message));
            while state.toasts.len() > 3 {
                state.toasts.remove(0);
            }
            true
        },
    );
    ctx.bind_button(
        TOAST_ACTION_ID,
        key.clone(),
        |state: &mut OverlaysDemoState| {
            state.toasts.pop();
            state.last_event = "Toast action: Undo".to_string();
            true
        },
    );
    ctx.bind_button(
        HIDE_TOAST_ID,
        key.clone(),
        |state: &mut OverlaysDemoState| {
            state.toasts.pop();
            true
        },
    );
    ctx.bind_button(
        EMPTY_ACTION_ID,
        key.clone(),
        |state: &mut OverlaysDemoState| {
            state.last_event = "EmptyState action".to_string();
            true
        },
    );
    ctx.bind_button(
        ALERT_DISMISS_ID,
        key.clone(),
        |state: &mut OverlaysDemoState| {
            state.last_event = "Alert dismissed".to_string();
            true
        },
    );
    for col in 0..3usize {
        let header_id = ButtonId(TABLE_FIRST_HEADER_ID.0 + col as u64);
        ctx.bind_button(
            header_id,
            key.clone(),
            move |state: &mut OverlaysDemoState| {
                if state.sort_column == Some(col) {
                    state.sort_descending = !state.sort_descending;
                } else {
                    state.sort_column = Some(col);
                    state.sort_descending = false;
                }
                true
            },
        );
    }

    let mut order: Vec<usize> = (0..200).collect();
    match sort_column {
        Some(1) => {
            if sort_descending {
                order.sort_by(|&a, &b| (b % 3).cmp(&(a % 3)).then(a.cmp(&b)));
            } else {
                order.sort_by(|&a, &b| (a % 3).cmp(&(b % 3)).then(a.cmp(&b)));
            }
        }
        Some(2) => {
            let score = |i: &usize| (i * 37) % 100;
            if sort_descending {
                order.sort_by(|&a, &b| score(&b).cmp(&score(&a)).then(a.cmp(&b)));
            } else {
                order.sort_by(|&a, &b| score(&a).cmp(&score(&b)).then(a.cmp(&b)));
            }
        }
        Some(0) if sort_descending => order.reverse(),
        _ => {}
    }
    let rows: Vec<Vec<String>> = order
        .iter()
        .map(|&i| {
            vec![
                format!("User {i:03}"),
                ["Admin", "Editor", "Viewer"][i % 3].to_string(),
                format!("{}", (i * 37) % 100),
            ]
        })
        .collect();
    let row_ids: Vec<String> = order.iter().map(|i| format!("user-{i}")).collect();
    let selected = ctx
        .peek_state::<DataTableState>(&WidgetKey::new(CIRCULAR_KEY, "table"))
        .and_then(|state| state.selected());
    let selected_text = match selected {
        Some(id) => format!("Selected row: {id}"),
        None => "No row selected".to_string(),
    };

    let button = |id: ButtonId, label: &str| {
        Button::new(label)
            .id(id)
            .variant_with_theme(theme, crate::widgets::ComponentVariant::Secondary)
            .build_with_context(ctx)
    };

    let base = Column::new()
        .spacing(12)
        .stretch()
        .child(section(
            theme,
            "Dialog",
            "Modal panel through the overlay host: barrier, actions and Back dismiss; placement follows the viewport.",
            Column::new()
                .spacing(8)
                .child(button(OPEN_DIALOG_ID, "Open dialog"))
                .child(wrapped_text(theme, format!("Latest event: {last_event}"))),
        ))
        .child(section(
            theme,
            "Toast",
            "Non-modal snackbar panel; the application owns its lifetime.",
            Wrap::new()
                .spacing(8)
                .child(button(SHOW_TOAST_ID, "Show toast"))
                .child(button(HIDE_TOAST_ID, "Hide toast")),
        ))
        .child(section(
            theme,
            "DataTable",
            "Virtualized rows over the existing VirtualList; click a row to select it.",
            Column::new()
                .spacing(8)
                .stretch()
                .child(
                    DataTable::new(
                        WidgetKey::new(CIRCULAR_KEY, "table"),
                        TABLE_SCROLL,
                    )
                    .columns(vec![
                        DataColumn::new("Name"),
                        DataColumn::new("Role").width(140),
                        DataColumn::new("Score")
                            .width(90)
                            .align(crate::TextAlign::End),
                    ])
                    .rows(rows)
                    .row_ids(row_ids)
                    .sort_state(sort_column.map(|col| {
                        (
                            col,
                            if sort_descending {
                                crate::widgets::SortDirection::Descending
                            } else {
                                crate::widgets::SortDirection::Ascending
                            },
                        )
                    }))
                    .first_header_button_id(TABLE_FIRST_HEADER_ID)
                    .height(280)
                    .selectable(TABLE_FIRST_ROW_ID)
                    .horizontal_scroll(TABLE_H_SCROLL)
                    .themed_with(theme)
                    .build(ctx),
                )
                .child(wrapped_text(theme, selected_text)),
        ))
        .child(section(
            theme,
            "Feedback",
            "EmptyState, severity alerts, skeleton placeholders and circular progress.",
            Column::new()
                .spacing(12)
                .stretch()
                .child(
                    EmptyState::new("No results")
                        .icon(IconGlyph::Search)
                        .message("Try a different search term.")
                        .action("Clear search", EMPTY_ACTION_ID)
                        .themed_with(theme)
                        .build(ctx),
                )
                .child(
                    Alert::new("A new version is available.")
                        .severity(AlertSeverity::Info)
                        .title("Update")
                        .themed_with(theme)
                        .build(ctx),
                )
                .child(
                    Alert::new("Saved successfully.")
                        .severity(AlertSeverity::Success)
                        .themed_with(theme)
                        .build(ctx),
                )
                .child(
                    Alert::new("Storage is almost full.")
                        .severity(AlertSeverity::Warning)
                        .title("Low space")
                        .themed_with(theme)
                        .build(ctx),
                )
                .child(
                    Alert::new("Could not delete the item.")
                        .severity(AlertSeverity::Error)
                        .title("Delete failed")
                        .dismiss(ALERT_DISMISS_ID)
                        .themed_with(theme)
                        .build(ctx),
                )
                .child(
                    Column::new()
                        .spacing(8)
                        .stretch()
                        .child(
                            Skeleton::new(WidgetKey::new(CIRCULAR_KEY, "sk1"))
                                .width(220)
                                .height(20)
                                .build(ctx),
                        )
                        .child(
                            Skeleton::new(WidgetKey::new(CIRCULAR_KEY, "sk2"))
                                .width(160)
                                .height(14)
                                .build(ctx),
                        )
                        .child(
                            Skeleton::new(WidgetKey::new(CIRCULAR_KEY, "sk3"))
                                .height(48)
                                .radius(8)
                                .build(ctx),
                        ),
                )
                .child(
                    Row::new()
                        .spacing(16)
                        .cross_alignment(crate::CrossAxisAlignment::Center)
                        .child(
                            CircularProgress::determinate(0.7)
                                .progress_color(theme.colors.primary)
                                .track_color(theme.colors.secondary_container)
                                .build(),
                        )
                        .child(
                            CircularProgress::indeterminate(WidgetKey::new(
                                CIRCULAR_KEY,
                                "spinner",
                            ))
                            .progress_color(theme.colors.primary)
                            .track_color(theme.colors.secondary_container)
                            .build_with_context(ctx),
                        )
                        .child(Text::new("70%").color(theme.colors.on_surface).build()),
                ),
        ))
        .build();

    let mut views = Vec::new();
    if dialog_open {
        views.push(
            Dialog::new()
                .title("Delete draft?")
                .icon(IconGlyph::Warning)
                .content(
                    Text::new("This draft will be permanently deleted.")
                        .style(theme.typography.body)
                        .color(theme.colors.on_surface)
                        .build(),
                )
                .actions(vec![
                    DialogAction::new("Cancel", DIALOG_CANCEL_ID),
                    DialogAction::new("Delete", DIALOG_DELETE_ID)
                        .variant(crate::widgets::ComponentVariant::Danger),
                ])
                .themed_with(theme)
                .overlay(ctx),
        );
    }
    let mut expired_toasts: Vec<u64> = Vec::new();
    for (serial, message) in &toasts {
        let toast_key = WidgetKey::new(CIRCULAR_KEY, format!("toast-{serial}"));
        match Toast::new(message.clone())
            .icon(IconGlyph::Check)
            .action("Undo", TOAST_ACTION_ID)
            .expires_after(toast_key, std::time::Duration::from_secs(4))
            .themed_with(theme)
            .overlay(ctx)
        {
            Some(view) => views.push(view),
            None => expired_toasts.push(*serial),
        }
    }
    if !expired_toasts.is_empty()
        && let Some(state) = ctx.state_mut_existing::<OverlaysDemoState>(&key)
    {
        state
            .toasts
            .retain(|(serial, _)| !expired_toasts.contains(serial));
    }
    overlay_host(base, &viewport, views, DIALOG_BARRIER_ID)
}
