//! Phase 8.6: virtual lists — real lazy construction,
//! persistence off-viewport, and identity by item.

#[path = "common/mod.rs"]
mod common;

use common::find_button_point as find_point;
use std::cell::RefCell;
use std::rc::Rc;

use kairux::app::{AppConfig, Application};
use kairux::gallery::{GalleryApp, GalleryScreen};
use kairux::material::MaterialTheme;
use kairux::runtime::{Event, Runtime};
use kairux::widgets::{
    BuildContext, Column, CounterState, CounterWidget, Text, VirtualList, VirtualListState,
    WidgetKey, visible_range,
};
use kairux::{Button, ButtonId, Color, ScrollId, View};

const CLEAR: Color = Color(0, 0, 0);
const INK: Color = Color(255, 255, 255);

fn config() -> AppConfig {
    "width = 400\nheight = 400\ntheme = light\nfont = roboto"
        .parse()
        .unwrap()
}

type BuiltLog = Rc<RefCell<Vec<usize>>>;

struct LazyApp {
    built: BuiltLog,
    count: usize,
    row_height: usize,
    height: usize,
}

impl LazyApp {
    fn new(count: usize) -> (Self, BuiltLog) {
        let built: BuiltLog = Rc::new(RefCell::new(Vec::new()));
        (
            Self {
                built: built.clone(),
                count,
                row_height: 40,
                height: 200,
            },
            built,
        )
    }
}

impl Application for LazyApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let built = self.built.clone();
        Column::new()
            .child(
                VirtualList::new(WidgetKey::new("v", "main"), ScrollId(70))
                    .item_count(self.count)
                    .item_height(self.row_height)
                    .height(self.height)
                    .overscan(2)
                    .item_builder(move |index, _ctx| {
                        built.borrow_mut().push(index);
                        Text::new(format!("Fila {index}")).color(INK).build()
                    })
                    .build(ctx),
            )
            .build()
    }
}

fn scroll_to<A: Application>(runtime: &mut Runtime<A>, delta: isize) {
    runtime
        .dispatch(Event::Scroll {
            x: 20,
            y: 100,
            delta,
            horizontal_delta: 0,
        })
        .unwrap();
    runtime.render().unwrap();
}

#[test]
fn visible_range_math_is_bounded_and_saturating() {
    // offset 0: visible 0..5 + overscan 2
    assert_eq!(visible_range(0, 40, 200, 2, 100_000), (0, 7));
    // offset in the middle
    assert_eq!(visible_range(4000, 40, 200, 2, 100_000), (98, 107));
    // overflowing offset: clamp to total
    assert_eq!(visible_range(usize::MAX, 40, 200, 2, 100), (93, 100));
    // no items
    assert_eq!(visible_range(500, 40, 200, 2, 0), (0, 0));
    // row height 0 treated as 1
    assert_eq!(visible_range(10, 0, 100, 0, 1000).0, 10);
}

#[test]
fn builds_only_visible_rows_plus_overscan() {
    let (app, built) = LazyApp::new(100_000);
    let mut runtime = Runtime::new(config(), app).unwrap();
    assert_eq!(
        built.borrow().as_slice(),
        &[0, 1, 2, 3, 4, 5, 6],
        "viewport 200/40 = 5 visible + 2 overscan"
    );

    built.borrow_mut().clear();
    scroll_to(&mut runtime, 4000);
    assert_eq!(
        built.borrow().as_slice(),
        &[98, 99, 100, 101, 102, 103, 104, 105, 106],
        "the window repopulates when scrolling"
    );

    // Jump to the end: never out of range nor the whole set.
    built.borrow_mut().clear();
    scroll_to(&mut runtime, 10_000_000);
    let log = built.borrow();
    assert!(!log.is_empty() && *log.last().unwrap() < 100_000);
    assert!(log.len() <= 9, "window bounded at the end: {log:?}");
}

#[test]
fn scroll_back_to_top_rerenders_first_window() {
    let (app, built) = LazyApp::new(1000);
    let mut runtime = Runtime::new(config(), app).unwrap();
    scroll_to(&mut runtime, 8000);
    built.borrow_mut().clear();
    scroll_to(&mut runtime, -8000);
    assert_eq!(built.borrow().first(), Some(&0));
    assert!(built.borrow().len() <= 7);
}

struct PersistApp;

impl Application for PersistApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        Column::new()
            .stretch()
            .child(
                VirtualList::new(WidgetKey::new("v", "persist"), ScrollId(71))
                    .item_count(1000)
                    .item_height(48)
                    .height(240)
                    .overscan(2)
                    .item_builder(|index, ctx| {
                        CounterWidget::new(
                            WidgetKey::new("v-rows", format!("item-{index}")),
                            ButtonId(500_000 + index as u64),
                        )
                        .build(ctx)
                    })
                    .build(ctx),
            )
            .build()
    }
}

fn click<A: Application>(runtime: &mut Runtime<A>, id: ButtonId) {
    let (x, y) = find_point(runtime, id);
    runtime.pointer_down(x, y);
    assert!(runtime.pointer_up(x, y), "click on {id:?}");
    runtime.render().unwrap();
}

fn counter_of(runtime: &Runtime<PersistApp>, index: usize) -> Option<u32> {
    runtime
        .widget_state::<CounterState>(&WidgetKey::new("v-rows", format!("item-{index}")))
        .map(|s| s.count())
}

#[test]
fn row_state_persists_off_viewport_by_stable_key() {
    let mut runtime = Runtime::new(config(), PersistApp).unwrap();

    // Increment row 0's counter twice (visible).
    for _ in 0..2 {
        let (x, y) = find_point(&mut runtime, ButtonId(500_000));
        runtime.pointer_down(x, y);
        assert!(runtime.pointer_up(x, y));
        runtime.render().unwrap();
    }
    assert_eq!(counter_of(&runtime, 0), Some(2));
    let retained0 = runtime
        .widget_state::<VirtualListState>(&WidgetKey::new("v", "persist"))
        .map(|s| s.retained_count());
    assert!(
        retained0.unwrap_or(0) >= 1,
        "the visited row stays retained"
    );

    // Scroll far away: row 0 leaves the viewport…
    scroll_to(&mut runtime, 20_000);
    // …but its state stays retained (not freed by the GC).
    assert_eq!(counter_of(&runtime, 0), Some(2), "persists off-viewport");

    // Back to the top: the counter is still 2.
    scroll_to(&mut runtime, -20_000);
    assert_eq!(counter_of(&runtime, 0), Some(2));
    assert_eq!(counter_of(&runtime, 1), Some(0));
}

#[test]
fn virtual_list_renders_at_fractional_density() {
    let (app, _built) = LazyApp::new(100);
    let runtime = Runtime::new(config(), app).unwrap();
    let mut frame = kairux::Frame::new(400, 400, CLEAR).unwrap();
    frame.resize_with_density_f32(400, 400, 2.75).unwrap();
    frame.render(runtime.root()).unwrap();
    assert!(
        frame.pixels().contains(&INK),
        "visible rows painted at 2.75"
    );
}

#[test]
fn gallery_lists_screen_builds_with_retained_rows() {
    let config: AppConfig = "width = 640\nheight = 1000\ntheme = light\nfont = roboto"
        .parse()
        .unwrap();
    let runtime = Runtime::new(config, GalleryApp::with_screen(GalleryScreen::Lists)).unwrap();
    // The persistence list retains visited counter rows.
    let retained = runtime
        .widget_state::<VirtualListState>(&WidgetKey::new("gallery-lists", "persist"))
        .map(|s| s.retained_count())
        .unwrap_or(0);
    assert!(retained >= 3, "first rows retained: {retained}");
    assert!(runtime.local_state_len() >= 1);
    assert!(
        runtime.frame().pixels().contains(&INK),
        "the Lists screen paints rows"
    );
}

// --- Phase 8.6.1: stabilization ---

use kairux::widgets::{Slider, SliderState, StateRetention};

struct RetentionApp {
    retention: StateRetention,
}

impl Application for RetentionApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        Column::new()
            .stretch()
            .child(
                VirtualList::new(WidgetKey::new("v", "main"), ScrollId(71))
                    .item_count(1000)
                    .item_height(48)
                    .height(240)
                    .overscan(2)
                    .retention(self.retention)
                    .item_builder(|index, ctx| {
                        CounterWidget::new(
                            WidgetKey::new("ret-rows", format!("item-{index}")),
                            ButtonId(500_000 + index as u64),
                        )
                        .build(ctx)
                    })
                    .build(ctx),
            )
            .build()
    }
}

fn retained_count(runtime: &Runtime<RetentionApp>) -> usize {
    runtime
        .widget_state::<VirtualListState>(&WidgetKey::new("v", "main"))
        .map(|s| s.retained_count())
        .unwrap_or(0)
}

fn ret_counter(runtime: &Runtime<RetentionApp>, index: usize) -> Option<u32> {
    runtime
        .widget_state::<CounterState>(&WidgetKey::new("ret-rows", format!("item-{index}")))
        .map(|s| s.count())
}

#[test]
fn retention_visible_only_frees_offscreen_rows() {
    let mut runtime = Runtime::new(
        config(),
        RetentionApp {
            retention: StateRetention::VisibleOnly,
        },
    )
    .unwrap();
    let (x, y) = find_point(&mut runtime, ButtonId(500_000));
    runtime.pointer_down(x, y);
    assert!(runtime.pointer_up(x, y));
    runtime.render().unwrap();
    assert_eq!(ret_counter(&runtime, 0), Some(1));

    scroll_to(&mut runtime, 4000);
    assert_eq!(
        ret_counter(&runtime, 0),
        None,
        "VisibleOnly: freed when leaving the window"
    );
    scroll_to(&mut runtime, -4000);
    assert_eq!(ret_counter(&runtime, 0), Some(0), "reinitialized on return");
}

#[test]
fn retention_bounded_evicts_lru_but_protects_window() {
    let mut runtime = Runtime::new(
        config(),
        RetentionApp {
            retention: StateRetention::Bounded(2),
        },
    )
    .unwrap();
    // Click row 0 to give it state.
    let (x, y) = find_point(&mut runtime, ButtonId(500_000));
    runtime.pointer_down(x, y);
    assert!(runtime.pointer_up(x, y));
    runtime.render().unwrap();
    assert_eq!(ret_counter(&runtime, 0), Some(1));

    // Traverse many different windows.
    for _ in 0..10 {
        scroll_to(&mut runtime, 2400);
    }
    let retained = retained_count(&runtime);
    // Off-window <= 2 + claimed in the current window (<= 9 with overscan).
    assert!(retained <= 2 + 9, "bounded retention: {retained}");
    // The currently visible row can still be used.
    let visible_first = runtime
        .widget_state::<VirtualListState>(&WidgetKey::new("v", "main"))
        .map(|s| s.last_offset() / 48)
        .unwrap_or(0);
    let (x, y) = find_point(&mut runtime, ButtonId(500_000 + visible_first as u64));
    runtime.pointer_down(x, y);
    assert!(runtime.pointer_up(x, y));
    runtime.render().unwrap();
    assert_eq!(ret_counter(&runtime, visible_first), Some(1));
}

#[test]
fn retention_bounded_zero_still_protects_current_window() {
    let mut runtime = Runtime::new(
        config(),
        RetentionApp {
            retention: StateRetention::Bounded(0),
        },
    )
    .unwrap();
    let (x, y) = find_point(&mut runtime, ButtonId(500_000));
    runtime.pointer_down(x, y);
    assert!(runtime.pointer_up(x, y));
    runtime.render().unwrap();
    assert_eq!(ret_counter(&runtime, 0), Some(1), "visible: protected");
    scroll_to(&mut runtime, 4000);
    assert_eq!(
        ret_counter(&runtime, 0),
        None,
        "Bounded(0): freed off-window"
    );
}

struct ShrinkApp {
    count: usize,
}

impl Application for ShrinkApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        Column::new()
            .child(Button::new("Reducir a 10").id(ButtonId(90)))
            .child(
                VirtualList::new(WidgetKey::new("v", "shrink"), ScrollId(72))
                    .item_count(self.count)
                    .item_height(40)
                    .height(200)
                    .overscan(2)
                    .item_builder(|index, _ctx| Text::new(format!("Fila {index}")).build())
                    .build(ctx),
            )
            .build()
    }

    fn on_click(&mut self, id: ButtonId) {
        if id == ButtonId(90) {
            self.count = 10;
        }
    }
}

#[test]
fn shrinking_item_count_clamps_window_without_blank_screen() {
    let mut runtime = Runtime::new(config(), ShrinkApp { count: 100_000 }).unwrap();
    // Go near the end and shrink to 10: the window must
    // match the valid offset (last pages), not be empty.
    scroll_to(&mut runtime, 3_999_000);
    click(&mut runtime, ButtonId(90));
    let state = runtime
        .widget_state::<VirtualListState>(&WidgetKey::new("v", "shrink"))
        .expect("list state");
    assert_eq!(state.last_window().1, 10, "window to the new end");
    assert!(
        state.last_window().0 <= 5,
        "the window includes the visible end: {:?}",
        state.last_window()
    );
    assert!(
        state.last_offset() <= 200,
        "clamped offset: {}",
        state.last_offset()
    );
}

struct CaptureApp {
    order: Vec<u32>,
}

impl Application for CaptureApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let order = self.order.clone();
        Column::new()
            .stretch()
            .child(
                VirtualList::new(WidgetKey::new("v", "capture"), ScrollId(73))
                    .item_count(order.len())
                    .item_height(48)
                    .height(240)
                    .overscan(1)
                    .item_key({
                        let order_for_key = order.clone();
                        move |index| format!("item-{}", order_for_key[index])
                    })
                    .item_builder(move |index, ctx| {
                        let id = order[index];
                        Slider::new(
                            WidgetKey::new("cap-rows", format!("item-{id}")),
                            ButtonId(800 + index as u64),
                        )
                        .range(0.0, 100.0)
                        .initial(id as f32)
                        .build(ctx)
                    })
                    .build(ctx),
            )
            .build()
    }
}

fn capture_slider(runtime: &Runtime<CaptureApp>, id: u32) -> Option<f32> {
    runtime
        .widget_state::<SliderState>(&WidgetKey::new("cap-rows", format!("item-{id}")))
        .map(|s| s.value())
}

#[test]
fn capture_is_not_transferred_when_row_identity_changes() {
    let mut runtime = Runtime::new(
        config(),
        CaptureApp {
            order: vec![10, 20],
        },
    )
    .unwrap();
    // Down on row 0's slider (item 10, button 800) and drag.
    let (x, y) = find_point(&mut runtime, ButtonId(800));
    runtime
        .dispatch(Event::PointerDown {
            button: kairux::runtime::PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x,
            y,
        })
        .unwrap();
    let (_id, rect) = runtime.frame().pressed_area().unwrap();
    runtime
        .dispatch(Event::PointerMove {
            button: kairux::runtime::PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x: rect.0 + rect.2 - 1,
            y,
        })
        .unwrap();
    let dragged = capture_slider(&runtime, 10).unwrap();
    assert!(dragged > 90.0, "drag to the end: {dragged}");

    // Reorder during capture: button 800 now belongs to item 20.
    runtime
        .update(|app| {
            app.order.reverse();
            true
        })
        .unwrap();
    runtime.flush().unwrap();

    // The later Move must NOT mutate item 20's slider.
    runtime
        .dispatch(Event::PointerMove {
            button: kairux::runtime::PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x: rect.0,
            y,
        })
        .unwrap();
    assert_eq!(capture_slider(&runtime, 20), Some(20.0), "no transfer");
    assert_eq!(capture_slider(&runtime, 10), Some(dragged));
    runtime
        .dispatch(Event::PointerUp {
            button: kairux::runtime::PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x: rect.0,
            y,
        })
        .unwrap();
    assert_eq!(runtime.pressed_button(), None, "capture cancelled/released");
}

#[test]
fn pause_during_capture_releases_without_transfer() {
    let mut runtime = Runtime::new(
        config(),
        CaptureApp {
            order: vec![10, 20],
        },
    )
    .unwrap();
    let (x, y) = find_point(&mut runtime, ButtonId(801));
    runtime
        .dispatch(Event::PointerDown {
            button: kairux::runtime::PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x,
            y,
        })
        .unwrap();
    runtime.pause().unwrap();
    runtime.resume().unwrap();
    let before = capture_slider(&runtime, 20);
    runtime
        .dispatch(Event::PointerMove {
            button: kairux::runtime::PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x: 0,
            y,
        })
        .unwrap();
    assert_eq!(capture_slider(&runtime, 20), before);
}

#[test]
fn scroll_within_built_window_skips_rebuild() {
    let (app, built) = LazyApp::new(1000);
    let mut runtime = Runtime::new(config(), app).unwrap();
    // Initial window (0,7): scroll +40 changes it to (0,8) -> rebuild.
    scroll_to(&mut runtime, 40);
    built.borrow_mut().clear();
    // Scroll -10 (offset 30): window stays (0,8) -> no rebuild.
    let outcome = runtime
        .dispatch(Event::Scroll {
            x: 20,
            y: 100,
            delta: -10,
            horizontal_delta: 0,
        })
        .unwrap();
    assert!(outcome.render_needed, "repaints with the new offset");
    assert!(!outcome.rebuilt, "same window: no rebuild");
    assert!(
        built.borrow().is_empty(),
        "no row construction: {:?}",
        built.borrow()
    );
    runtime.render().unwrap();
    // Crossing the edge does rebuild.
    built.borrow_mut().clear();
    let outcome = runtime
        .dispatch(Event::Scroll {
            x: 20,
            y: 100,
            delta: 4000,
            horizontal_delta: 0,
        })
        .unwrap();
    assert!(outcome.rebuilt);
    assert!(!built.borrow().is_empty());
}
