//! M07.4 DataTable completion: 10,000-row virtualization
//! workload over VirtualList, stable row identity across
//! sorting/filtering/reordering (selection by row id, never
//! by position), stale-selection removal, header alignment,
//! and scroll/selection validity across viewport resizes.

#[path = "common/mod.rs"]
mod common;

use common::activate;
use std::time::Instant;

use kairux::app::{AppConfig, Application};
use kairux::material::MaterialTheme;
use kairux::runtime::{Event, Runtime};
use kairux::widgets::{
    BuildContext, Button, Column, DataColumn, DataTable, DataTableState, SortDirection, Text,
    WidgetKey,
};
use kairux::{ButtonId, ScrollId, View};

const HEADER_BASE: ButtonId = ButtonId(200);
const ROW_BASE: ButtonId = ButtonId(1000);
const FILTER_BUTTON: ButtonId = ButtonId(999);
const ROW_COUNT: usize = 10_000;

fn table_key() -> WidgetKey {
    WidgetKey::new("table-test", "table")
}

#[derive(Default)]
struct SortState {
    column: Option<usize>,
    descending: bool,
    filtered: bool,
}

struct TableApp {
    rows: Vec<(String, String, i64)>,
}

impl TableApp {
    fn new() -> Self {
        Self {
            rows: (0..ROW_COUNT)
                .map(|i| {
                    (
                        format!("user-{i}"),
                        format!("User {i}"),
                        ((i * 37) % 100) as i64,
                    )
                })
                .collect(),
        }
    }
}

impl Application for TableApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ctx.set_theme(theme.clone());
        let sort_key = WidgetKey::new("table-test", "sort");
        let (sort_column, descending, filtered) = {
            let state = ctx.state::<SortState>(&sort_key, SortState::default);
            (state.column, state.descending, state.filtered)
        };
        for col in 0..2usize {
            let header_id = ButtonId(HEADER_BASE.0 + col as u64);
            let bind_key = sort_key.clone();
            ctx.bind_button(header_id, bind_key, move |state: &mut SortState| {
                if state.column == Some(col) {
                    state.descending = !state.descending;
                } else {
                    state.column = Some(col);
                    state.descending = false;
                }
                true
            });
        }
        ctx.bind_button(FILTER_BUTTON, sort_key.clone(), |state: &mut SortState| {
            state.filtered = true;
            true
        });

        let mut ordered: Vec<&(String, String, i64)> = self
            .rows
            .iter()
            .filter(|(id, _, _)| !filtered || id != "user-2")
            .collect();
        match sort_column {
            Some(1) => {
                if descending {
                    ordered.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
                } else {
                    ordered.sort_by(|a, b| a.2.cmp(&b.2).then(a.0.cmp(&b.0)));
                }
            }
            Some(0) => {
                if descending {
                    ordered.sort_by(|a, b| b.1.cmp(&a.1));
                } else {
                    ordered.sort_by(|a, b| a.1.cmp(&b.1));
                }
            }
            None => {}
            Some(_) => {}
        }
        let rows: Vec<Vec<String>> = ordered
            .iter()
            .map(|(_, name, score)| vec![name.clone(), score.to_string()])
            .collect();
        let ids: Vec<String> = ordered.iter().map(|(id, _, _)| id.clone()).collect();

        Column::new()
            .spacing(8)
            .stretch()
            .child(
                Button::new("Filter out user 2")
                    .id(FILTER_BUTTON)
                    .build_with_context(ctx),
            )
            .child(
                DataTable::new(table_key(), ScrollId(1))
                    .columns(vec![
                        DataColumn::new("Name"),
                        DataColumn::new("Score")
                            .width(90)
                            .align(kairux::TextAlign::End),
                    ])
                    .rows(rows)
                    .row_ids(ids)
                    .sort_state(sort_column.map(|col| {
                        (
                            col,
                            if descending {
                                SortDirection::Descending
                            } else {
                                SortDirection::Ascending
                            },
                        )
                    }))
                    .first_header_button_id(HEADER_BASE)
                    .selectable(ROW_BASE)
                    .horizontal_scroll(ScrollId(2))
                    .themed_with(theme)
                    .flex(1)
                    .build(ctx),
            )
            .child(
                Text::new("footer")
                    .style(theme.typography.body)
                    .color(theme.colors.on_surface)
                    .build(),
            )
            .build()
    }
}

fn config(width: usize, height: usize) -> AppConfig {
    format!("width = {width}\nheight = {height}\ntheme = light\nfont = roboto\nbackend = cpu")
        .parse()
        .unwrap()
}

/// Built row labels (`User {i}` cell nodes) with bounds.
fn user_rows(rt: &Runtime<TableApp>) -> Vec<(usize, (f32, f32, f32, f32))> {
    let mut rows: Vec<(usize, (f32, f32, f32, f32))> = rt
        .semantics_tree()
        .iter()
        .filter_map(|node| {
            let index: usize = node.label.as_deref()?.strip_prefix("User ")?.parse().ok()?;
            Some((index, node.bounds))
        })
        .collect();
    rows.sort_by_key(|row| row.0);
    rows
}

fn tap_label(rt: &mut Runtime<TableApp>, label: &str) {
    let (_index, bounds) = user_rows(rt)
        .into_iter()
        .find(|(index, _)| format!("User {index}") == label)
        .unwrap_or_else(|| panic!("missing row {label}"));
    let (x, y, w, h) = bounds;
    let (cx, cy) = ((x + w / 2.0) as usize, (y + h / 2.0) as usize);
    assert!(rt.pointer_down(cx, cy), "press hits {label}");
    rt.pointer_up(cx, cy);
    rt.flush().unwrap();
    rt.render().unwrap();
}

fn selected_id(rt: &Runtime<TableApp>) -> Option<String> {
    rt.widget_state::<DataTableState>(&table_key())
        .expect("table state")
        .selected()
        .map(str::to_string)
}

#[test]
fn table_virtualizes_10k_rows() {
    let started = Instant::now();
    let mut rt = Runtime::new(config(480, 800), TableApp::new()).unwrap();
    rt.render().unwrap();
    let elapsed = started.elapsed();
    let rows = user_rows(&rt);
    eprintln!(
        "10k workload: logical={ROW_COUNT} materialized={} initial_build={elapsed:?}",
        rows.len()
    );
    assert!(
        rows.len() < 100,
        "only a window is materialized, got {}",
        rows.len()
    );
    assert_eq!(rows.first().map(|r| r.0), Some(0));
}

#[test]
fn selection_by_identity_survives_sort_and_filter() {
    let mut rt = Runtime::new(config(480, 800), TableApp::new()).unwrap();
    tap_label(&mut rt, "User 2");
    assert_eq!(selected_id(&rt).as_deref(), Some("user-2"));

    // Sort by Score descending via the header button: the
    // row order changes, the selection (by id) must not.
    assert!(activate(&mut rt, "Score"));
    assert_eq!(selected_id(&rt).as_deref(), Some("user-2"));
    let sort_state = rt
        .widget_state::<SortState>(&WidgetKey::new("table-test", "sort"))
        .expect("sort state");
    assert_eq!(sort_state.column, Some(1));
    assert!(!sort_state.descending);

    // Filter the selected row out: stale selection clears.
    assert!(activate(&mut rt, "Filter out user 2"));
    assert_eq!(selected_id(&rt), None, "stale selection removed");
}

#[test]
fn table_scroll_resize_and_alignment() {
    let mut rt = Runtime::new(config(480, 800), TableApp::new()).unwrap();
    tap_label(&mut rt, "User 2");
    assert_eq!(selected_id(&rt).as_deref(), Some("user-2"));

    rt.dispatch(Event::Scroll {
        x: 240,
        y: 400,
        delta: 600,
        horizontal_delta: 0,
    })
    .unwrap();
    rt.flush().unwrap();
    rt.render().unwrap();
    let rows = user_rows(&rt);
    assert!(
        rows.first().map(|r| r.0).unwrap_or(0) > 2,
        "window advanced after scroll: first={:?}",
        rows.first()
    );

    rt.dispatch(Event::Resize {
        width: 840,
        height: 360,
        density: 2.75,
    })
    .unwrap();
    rt.flush().unwrap();
    rt.render().unwrap();
    let rows = user_rows(&rt);
    assert!(!rows.is_empty(), "rows visible after resize");
    assert_eq!(selected_id(&rt).as_deref(), Some("user-2"));

    // Header and first-column cells share the left edge.
    let header_x = rt
        .semantics_tree()
        .iter()
        .find(|node| node.label.as_deref() == Some("Name"))
        .expect("header node")
        .bounds
        .0;
    let (_first, first_bounds) = *rows.first().expect("a row");
    assert!(
        (header_x - first_bounds.0).abs() < 2.0,
        "header x {header_x} aligns with first cell x {}",
        first_bounds.0
    );
}
