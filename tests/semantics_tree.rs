//! Structure and state of the semantics tree that host
//! bridges consume: hierarchy, names read from content,
//! modal blocking, focus, ranges, live nodes and scrolling
//! content into view.

use kairux::app::{AppConfig, Application};
use kairux::material::MaterialTheme;
use kairux::runtime::Runtime;
use kairux::widgets::{
    AccessibilityRole, BuildContext, Button, CircularProgress, Column, LinearProgressIndicator,
    OverlayKind, OverlayView, RadioGroup, Row, SemanticsAction, SemanticsActions, SemanticsLive,
    SemanticsNode, SemanticsRange, SemanticsValue, SizedBox, Slider, StateStore, Switch, Text,
    VerticalScroll, VirtualList, WidgetKey, overlay_host,
};
use kairux::{ButtonId, ScrollId, View};

type Screen = fn(&mut BuildContext) -> View;

struct App(Screen);

impl Application for App {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = StateStore::default();
        self.build_with_context(theme, &mut BuildContext::new(&mut store))
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        (self.0)(ctx)
    }
}

fn runtime(screen: Screen) -> Runtime<App> {
    let config: AppConfig =
        "width = 320\nheight = 400\ntheme = light\nfont = roboto\nbackend = cpu"
            .parse()
            .unwrap();
    Runtime::new(config, App(screen)).unwrap()
}

fn key(name: &str) -> WidgetKey {
    WidgetKey::new("semantics-tree", name)
}

fn labelled<'a>(
    runtime: &'a Runtime<App>,
    role: AccessibilityRole,
    label: &str,
) -> &'a SemanticsNode {
    runtime
        .semantics_tree()
        .iter()
        .find(|node| node.role == role && node.label.as_deref() == Some(label))
        .unwrap_or_else(|| panic!("no {role:?} {label:?} in {:#?}", runtime.semantics_tree()))
}

fn by_role(runtime: &Runtime<App>, role: AccessibilityRole) -> &SemanticsNode {
    runtime
        .semantics_tree()
        .iter()
        .find(|node| node.role == role)
        .unwrap_or_else(|| panic!("no {role:?}"))
}

fn act(runtime: &mut Runtime<App>, node: &SemanticsNode, action: SemanticsAction) -> bool {
    let done = runtime.perform_semantics_action(node.id, action);
    runtime.render().unwrap();
    done
}

#[test]
fn parents_precede_children_and_ids_are_unique() {
    let runtime = runtime(|ctx| {
        Column::new()
            .child(Button::new("Delete").id(ButtonId(1)))
            .child(Button::new("Delete").id(ButtonId(2)))
            .child(
                RadioGroup::new(key("group"), ButtonId(10))
                    .option("a", Text::new("Air"))
                    .option("b", Text::new("Sea"))
                    .build(ctx),
            )
            .build()
    });
    let tree = runtime.semantics_tree();
    for (index, node) in tree.iter().enumerate() {
        assert!(tree[..index].iter().all(|earlier| earlier.id != node.id));
        if let Some(parent) = node.parent {
            assert!(tree[..index].iter().any(|earlier| earlier.id == parent));
        }
    }
    let group = by_role(&runtime, AccessibilityRole::RadioGroup).id;
    let sea = labelled(&runtime, AccessibilityRole::Radio, "Sea");
    assert_eq!(sea.parent, Some(group));
}

#[test]
fn a_button_with_custom_content_takes_its_name_and_absorbs_its_text() {
    let runtime = runtime(|_| {
        Column::new()
            .child(
                Button::new("").id(ButtonId(1)).child(
                    Row::new()
                        .child(Text::new("Inbox"))
                        .child(Text::new("4 unread")),
                ),
            )
            .child(
                Button::new("")
                    .id(ButtonId(2))
                    .child(SizedBox::new().size(20, 20)),
            )
            .child(Text::new("Footer"))
            .build()
    });
    let button = labelled(&runtime, AccessibilityRole::Button, "Inbox, 4 unread");
    assert_eq!(button.button_id, Some(ButtonId(1)));
    assert!(button.actions.contains(SemanticsActions::ACTIVATE));
    assert!(labelled(&runtime, AccessibilityRole::Text, "Inbox").merged);
    assert!(!labelled(&runtime, AccessibilityRole::Text, "Footer").merged);
    assert!(
        runtime
            .semantics_tree()
            .iter()
            .all(|node| node.button_id != Some(ButtonId(2))),
        "a nameless pressable area is not announced"
    );
}

#[test]
fn radio_options_expose_and_change_their_selection() {
    let mut runtime = runtime(|ctx| {
        RadioGroup::new(key("shipping"), ButtonId(10))
            .semantics_label("Shipping")
            .option("air", Text::new("Air"))
            .option("sea", Text::new("Sea"))
            .disabled_option("rail", Text::new("Rail"))
            .initial("air")
            .build(ctx)
    });
    labelled(&runtime, AccessibilityRole::RadioGroup, "Shipping");
    let sea = labelled(&runtime, AccessibilityRole::Radio, "Sea").clone();
    assert_eq!(sea.checked, Some(false));
    assert!(act(&mut runtime, &sea, SemanticsAction::Activate));
    let checked = |label| labelled(&runtime, AccessibilityRole::Radio, label).checked;
    assert_eq!(checked("Sea"), Some(true));
    assert_eq!(checked("Air"), Some(false));
    let rail = labelled(&runtime, AccessibilityRole::Radio, "Rail").clone();
    assert!(!rail.enabled);
    assert!(!act(&mut runtime, &rail, SemanticsAction::Activate));
}

#[test]
fn ranged_controls_report_their_bounds() {
    let runtime = runtime(|ctx| {
        Column::new()
            .stretch()
            .child(
                Slider::new(key("temperature"), ButtonId(1))
                    .range(-10.0, 30.0)
                    .initial(20.0)
                    .semantics_label("Temperature")
                    .build(ctx),
            )
            .child(LinearProgressIndicator::new(0.25).semantics_label("Upload"))
            .child(CircularProgress::indeterminate(key("busy")).semantics_label("Loading"))
            .build()
    });
    let slider = labelled(&runtime, AccessibilityRole::Slider, "Temperature");
    let range = |min, max| Some(SemanticsRange { min, max });
    assert_eq!(slider.range, range(-10.0, 30.0));
    let upload = labelled(&runtime, AccessibilityRole::ProgressBar, "Upload");
    assert_eq!(upload.value, Some(SemanticsValue::Number(25.0)));
    assert_eq!(upload.range, range(0.0, 100.0));
    let loading = labelled(&runtime, AccessibilityRole::ProgressBar, "Loading");
    assert_eq!(loading.value, None, "indeterminate");
}

#[test]
fn a_modal_blocks_everything_outside_it() {
    let mut runtime = runtime(|ctx| {
        let viewport = ctx.viewport();
        let overlay = |kind, text: &str| {
            let content = Column::new()
                .child(Text::new(text).heading())
                .child(Button::new(format!("Close {text}")).id(ButtonId(2)))
                .build();
            OverlayView::new(kind, content)
        };
        overlay_host(
            Button::new("Base").id(ButtonId(1)).build(),
            &viewport,
            vec![
                overlay(OverlayKind::Dialog, "First"),
                overlay(OverlayKind::BottomSheet, "Second"),
                overlay(OverlayKind::Snackbar, "Saved"),
            ],
            ButtonId(9),
        )
    });
    let base = labelled(&runtime, AccessibilityRole::Button, "Base").clone();
    assert!(base.blocked);
    assert!(!act(&mut runtime, &base, SemanticsAction::Activate));
    assert!(labelled(&runtime, AccessibilityRole::Dialog, "First").blocked);
    let top = labelled(&runtime, AccessibilityRole::Dialog, "Second");
    assert!(top.modal && !top.blocked);
    assert!(!labelled(&runtime, AccessibilityRole::Button, "Close Second").blocked);
    let live = runtime
        .semantics_tree()
        .iter()
        .find(|node| node.live == Some(SemanticsLive::Polite))
        .expect("snackbars announce themselves");
    assert!(!live.modal && !live.blocked);
    assert_eq!(live.label.as_deref(), Some("Saved"));
}

#[test]
fn the_focused_node_follows_logical_focus() {
    let mut runtime = runtime(|ctx| {
        Column::new()
            .child(
                Switch::new(key("wifi"), ButtonId(1))
                    .label("Wi-Fi")
                    .build(ctx),
            )
            .child(Switch::new(key("nfc"), ButtonId(2)).label("NFC").build(ctx))
            .build()
    });
    let focused = |runtime: &Runtime<App>| {
        runtime
            .semantics_tree()
            .iter()
            .filter(|node| node.focused)
            .filter_map(|node| node.label.clone())
            .collect::<Vec<_>>()
    };
    assert!(focused(&runtime).is_empty());
    let nfc = labelled(&runtime, AccessibilityRole::Switch, "NFC").clone();
    assert!(act(&mut runtime, &nfc, SemanticsAction::Focus));
    assert_eq!(focused(&runtime), ["NFC"]);
    runtime.clear_focus().unwrap();
    runtime.rebuild().unwrap();
    runtime.render().unwrap();
    assert!(focused(&runtime).is_empty());
}

fn long_page(_: &mut BuildContext) -> View {
    let mut column = Column::new().stretch();
    for index in 0..40u64 {
        column = column.child(
            SizedBox::new()
                .height(50)
                .child(Button::new(format!("Row {index}")).id(ButtonId(index))),
        );
    }
    VerticalScroll::new(ScrollId(1)).child(column).build()
}

#[test]
fn offscreen_content_is_collected_only_for_assistive_technology() {
    let mut runtime = runtime(long_page);
    let find = |runtime: &Runtime<App>, label: &str| {
        runtime
            .semantics_tree()
            .iter()
            .find(|node| node.label.as_deref() == Some(label))
            .cloned()
    };
    assert!(find(&runtime, "Row 30").is_none());
    runtime.set_accessibility_active(true);
    runtime.rebuild().unwrap();
    runtime.render().unwrap();
    let hidden = find(&runtime, "Row 30").expect("reachable while scrolled out");
    assert_eq!(hidden.visible_bounds, None);
    assert_eq!(hidden.bounds.1, 1500.0);
    assert!(!act(&mut runtime, &hidden, SemanticsAction::Activate));

    assert!(act(&mut runtime, &hidden, SemanticsAction::ScrollTo));
    let shown = find(&runtime, "Row 30").unwrap();
    assert_eq!(shown.id, hidden.id, "identity survives scrolling");
    assert_eq!(shown.visible_bounds, Some(shown.bounds));
    assert!(
        !act(&mut runtime, &shown, SemanticsAction::ScrollTo),
        "nothing to move once visible"
    );
}

#[test]
fn scroll_to_moves_every_nested_container() {
    let mut runtime = runtime(|_| {
        let mut inner = Column::new();
        for index in 0..20 {
            inner = inner.child(
                SizedBox::new()
                    .height(40)
                    .child(Text::new(format!("Cell {index}"))),
            );
        }
        VerticalScroll::new(ScrollId(1))
            .child(
                Column::new()
                    .child(SizedBox::new().height(900))
                    .child(
                        SizedBox::new()
                            .height(200)
                            .child(VerticalScroll::new(ScrollId(2)).child(inner)),
                    )
                    .child(SizedBox::new().height(900)),
            )
            .build()
    });
    runtime.set_accessibility_active(true);
    runtime.rebuild().unwrap();
    runtime.render().unwrap();
    let cell = labelled(&runtime, AccessibilityRole::Text, "Cell 15").clone();
    assert_eq!(cell.visible_bounds, None);
    assert!(act(&mut runtime, &cell, SemanticsAction::ScrollTo));
    let cell = labelled(&runtime, AccessibilityRole::Text, "Cell 15");
    assert_eq!(cell.visible_bounds, Some(cell.bounds));
}

#[test]
fn a_scroll_area_pages_until_its_ends() {
    let mut runtime = runtime(long_page);
    let area = by_role(&runtime, AccessibilityRole::ScrollArea).clone();
    assert!(area.actions.contains(SemanticsActions::SCROLL_FORWARD));
    assert!(!area.actions.contains(SemanticsActions::SCROLL_BACKWARD));
    assert!(act(&mut runtime, &area, SemanticsAction::ScrollForward));
    assert_eq!(runtime.frame().scroll_offset(ScrollId(1)), 320);
    for _ in 0..10 {
        act(&mut runtime, &area, SemanticsAction::ScrollForward);
    }
    let area = by_role(&runtime, AccessibilityRole::ScrollArea).clone();
    assert!(!area.actions.contains(SemanticsActions::SCROLL_FORWARD));
    assert!(area.actions.contains(SemanticsActions::SCROLL_BACKWARD));
}

#[test]
fn virtual_rows_keep_their_identity_while_the_window_moves() {
    let mut runtime = runtime(|ctx| {
        VirtualList::new(key("list"), ScrollId(7))
            .item_count(1000)
            .item_height(40)
            .height(200)
            .overscan(3)
            .item_builder(|index, _| Text::new(format!("Item {index}")).build())
            .build(ctx)
    });
    let id = |runtime: &Runtime<App>| labelled(runtime, AccessibilityRole::Text, "Item 4").id;
    let before = id(&runtime);
    let area = by_role(&runtime, AccessibilityRole::ScrollArea).clone();
    assert!(act(&mut runtime, &area, SemanticsAction::ScrollForward));
    assert_eq!(id(&runtime), before);
    labelled(&runtime, AccessibilityRole::Text, "Item 7");
}

#[test]
fn accessibility_focus_outline_moves_cleanly_at_fractional_density() {
    let outlined = |row: usize, start: Option<usize>| {
        let mut runtime = runtime(long_page);
        runtime.set_accessibility_active(true);
        runtime
            .frame_mut()
            .resize_with_density_f32(320, 400, 2.75)
            .unwrap();
        runtime.rebuild().unwrap();
        for row in start.into_iter().chain([row]) {
            let label = format!("Row {row}");
            let id = labelled(&runtime, AccessibilityRole::Button, &label).id;
            runtime.set_accessibility_focus(Some(id));
            runtime.render().unwrap();
        }
        pixels(&runtime)
    };
    for row in 0..7 {
        assert!(outlined(row, None) == outlined(row, Some((row + 3) % 7)));
    }
}

fn pixels(runtime: &Runtime<App>) -> Vec<kairux::Color> {
    runtime.frame().pixels().to_vec()
}

/// Pixels of a runtime that never drew anything else.
fn fresh(screen: Screen, scroll_pages: usize, focus: Option<&str>) -> Vec<kairux::Color> {
    let mut runtime = runtime(screen);
    runtime.set_accessibility_active(true);
    runtime.rebuild().unwrap();
    for _ in 0..scroll_pages {
        let area = by_role(&runtime, AccessibilityRole::ScrollArea).clone();
        assert!(act(&mut runtime, &area, SemanticsAction::ScrollForward));
    }
    if let Some(label) = focus {
        let id = labelled(&runtime, AccessibilityRole::Button, label).id;
        runtime.set_accessibility_focus(Some(id));
    }
    // A full repaint, whatever the incremental path did.
    runtime.frame_mut().invalidate_incremental_caches();
    runtime.render().unwrap();
    pixels(&runtime)
}

#[test]
fn accessibility_focus_outline_follows_its_node_and_leaves_no_trace() {
    let mut runtime = runtime(long_page);
    runtime.set_accessibility_active(true);
    runtime.rebuild().unwrap();
    runtime.render().unwrap();
    let plain = pixels(&runtime);
    let row = |runtime: &Runtime<App>, label: &str| {
        labelled(runtime, AccessibilityRole::Button, label).clone()
    };
    let second = row(&runtime, "Row 2");
    let fourth = row(&runtime, "Row 4");

    runtime.set_accessibility_focus(Some(second.id));
    runtime.render().unwrap();
    assert!(runtime.frame().frame_stats().partial_raster);
    let (width, _) = runtime.frame().pixel_dimensions();
    let (x, y, ..) = second.bounds;
    let core = pixels(&runtime)[(y as usize - 2) * width + x as usize + 10];
    assert_eq!(core, kairux::Color(255, 255, 255));
    assert!(pixels(&runtime) == fresh(long_page, 0, Some("Row 2")));

    // An unchanged outline costs nothing.
    runtime.render().unwrap();
    assert!(runtime.frame().frame_stats().reused_frame);

    runtime.set_accessibility_focus(Some(fourth.id));
    runtime.render().unwrap();
    assert!(pixels(&runtime) == fresh(long_page, 0, Some("Row 4")));

    // Scrolled out: no outline. Back in view: drawn again.
    let area = by_role(&runtime, AccessibilityRole::ScrollArea).clone();
    assert!(act(&mut runtime, &area, SemanticsAction::ScrollForward));
    runtime.render().unwrap();
    assert!(pixels(&runtime) == fresh(long_page, 1, None));
    assert!(act(&mut runtime, &area, SemanticsAction::ScrollBackward));
    runtime.render().unwrap();
    assert!(pixels(&runtime) == fresh(long_page, 0, Some("Row 4")));

    // The service disconnected.
    runtime.set_accessibility_active(false);
    runtime.rebuild().unwrap();
    runtime.render().unwrap();
    assert!(pixels(&runtime) == plain);
}
