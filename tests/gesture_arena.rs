//! M05.1 gesture arena contracts: synthetic normalized pointer
//! sequences (stable ids, devices, monotonic timestamps) arbitrated
//! by the runtime between tap, axis-drag and scroll participants.

#[path = "common/mod.rs"]
mod common;

use common::{center, touch::down, touch::move_to, touch::up};
use kairux::prelude::*;
use kairux::runtime::{Event, PointerDevice, PointerId};
use kairux::widgets::{Slider, SliderState, TextField, VerticalScroll};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn config() -> AppConfig {
    "width = 480\nheight = 640\ntheme = light\nfont = roboto\nbackend = cpu"
        .parse()
        .unwrap()
}

fn tall_rows(count: usize) -> View {
    let mut column = Column::new();
    for i in 0..count {
        column = column.child(Text::new(format!("row {i}")));
    }
    column.build()
}

struct ScrollTapApp {
    clicks: Arc<AtomicUsize>,
}

impl Application for ScrollTapApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, _ctx: &mut BuildContext) -> View {
        VerticalScroll::new(ScrollId(1))
            .child(
                Column::new()
                    .child(tall_rows(10))
                    .child(Button::new("Tap me").id(ButtonId(10)))
                    .child(tall_rows(60)),
            )
            .build()
    }

    fn on_click(&mut self, id: ButtonId) {
        if id == ButtonId(10) {
            self.clicks.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[test]
fn tap_inside_scroll_still_clicks_without_movement() {
    let clicks = Arc::new(AtomicUsize::new(0));
    let mut rt = Runtime::new(
        config(),
        ScrollTapApp {
            clicks: clicks.clone(),
        },
    )
    .unwrap();
    let (x, y) = center(&rt, "Tap me");
    down(&mut rt, 1, x, y, 1_000_000);
    up(&mut rt, 1, x, y, 1_100_000);
    assert_eq!(clicks.load(Ordering::SeqCst), 1);
    assert_eq!(rt.active_pointer_contacts(), 0);
    assert!(rt.accepted_gestures() >= 1, "tap accepted on release");
}

#[test]
fn vertical_drag_scrolls_and_cancels_the_tap() {
    let clicks = Arc::new(AtomicUsize::new(0));
    let mut rt = Runtime::new(
        config(),
        ScrollTapApp {
            clicks: clicks.clone(),
        },
    )
    .unwrap();
    let (x, y) = center(&rt, "Tap me");
    down(&mut rt, 1, x, y, 1_000_000);
    move_to(&mut rt, 1, x, y.saturating_sub(80), 1_050_000); // crosses slop: scroll claims
    move_to(&mut rt, 1, x, y.saturating_sub(160), 1_100_000); // drag continues
    up(&mut rt, 1, x, y.saturating_sub(160), 1_150_000);
    assert_eq!(
        clicks.load(Ordering::SeqCst),
        0,
        "rejected tap never clicks"
    );
    assert!(
        rt.frame().scroll_offset(ScrollId(1)) > 0,
        "scroll participant applied the drag"
    );
    assert!(rt.rejected_gestures() >= 1, "tap rejection is counted");
    assert_eq!(rt.active_pointer_contacts(), 0);
}

struct SliderScrollApp;

impl Application for SliderScrollApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let slider = Slider::new(WidgetKey::new("arena", "slider"), ButtonId(20))
            .range(0.0, 100.0)
            .initial(25.0)
            .step(5.0)
            .build(ctx);
        VerticalScroll::new(ScrollId(2))
            .child(
                Column::new()
                    .child(tall_rows(15))
                    .child(slider)
                    .child(tall_rows(60)),
            )
            .build()
    }
}

fn find_press_point<A: Application>(rt: &mut Runtime<A>, id: ButtonId) -> (usize, usize) {
    let (width, height) = rt.dimensions();
    for y in 0..height {
        for x in 0..width {
            rt.pointer_down(x, y);
            if rt.pressed_button() == Some(id) {
                rt.pointer_cancel();
                return (x, y);
            }
        }
    }
    panic!("button {id:?} not found");
}

fn slider_value(rt: &Runtime<impl Application>) -> f32 {
    rt.widget_state::<SliderState>(&WidgetKey::new("arena", "slider"))
        .expect("slider state claimed")
        .value()
}

#[test]
fn horizontal_drag_keeps_slider_capture_outside_bounds() {
    let mut rt = Runtime::new(config(), SliderScrollApp).unwrap();
    let (start_x, start_y) = find_press_point(&mut rt, ButtonId(20));
    down(&mut rt, 1, start_x, start_y, 1_000_000);
    // Far beyond the slider's own bounds: capture keeps delivering.
    move_to(&mut rt, 1, start_x + 400, start_y, 1_050_000);
    up(&mut rt, 1, start_x + 400, start_y, 1_100_000);
    assert_eq!(slider_value(&rt), 100.0);
    assert_eq!(rt.frame().scroll_offset(ScrollId(2)), 0);
}

#[test]
fn vertical_drag_wins_over_slider_capture() {
    let mut rt = Runtime::new(config(), SliderScrollApp).unwrap();
    let (start_x, start_y) = find_press_point(&mut rt, ButtonId(20));
    down(&mut rt, 1, start_x, start_y, 1_000_000);
    let value_at_down = slider_value(&rt);
    move_to(&mut rt, 1, start_x, start_y.saturating_sub(80), 1_050_000);
    move_to(&mut rt, 1, start_x, start_y.saturating_sub(200), 1_100_000);
    up(&mut rt, 1, start_x, start_y.saturating_sub(200), 1_150_000);
    assert_eq!(
        slider_value(&rt),
        value_at_down,
        "vertical acceptance revokes slider capture (GST-08 policy)"
    );
    assert!(rt.frame().scroll_offset(ScrollId(2)) > 0);
}

struct PlainButtonApp {
    clicks: Arc<AtomicUsize>,
}

impl Application for PlainButtonApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new()
            .child(Button::new("Plain").id(ButtonId(30)))
            .build()
    }

    fn on_click(&mut self, id: ButtonId) {
        if id == ButtonId(30) {
            self.clicks.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[test]
fn excursion_beyond_slop_rejects_tap_even_when_returning() {
    let clicks = Arc::new(AtomicUsize::new(0));
    let mut rt = Runtime::new(
        config(),
        PlainButtonApp {
            clicks: clicks.clone(),
        },
    )
    .unwrap();
    let (x, y) = center(&rt, "Plain");
    down(&mut rt, 1, x, y, 1_000_000);
    move_to(&mut rt, 1, x + 60, y, 1_050_000);
    move_to(&mut rt, 1, x, y, 1_100_000);
    up(&mut rt, 1, x, y, 1_150_000);
    assert_eq!(clicks.load(Ordering::SeqCst), 0);
    assert!(rt.rejected_gestures() >= 1);
}

#[test]
fn cancel_ends_the_sequence_without_a_click() {
    let clicks = Arc::new(AtomicUsize::new(0));
    let mut rt = Runtime::new(
        config(),
        PlainButtonApp {
            clicks: clicks.clone(),
        },
    )
    .unwrap();
    let (x, y) = center(&rt, "Plain");
    down(&mut rt, 3, x, y, 1_000_000);
    rt.dispatch(Event::PointerCancel {
        pointer: PointerId(3),
        time_us: 1_050_000,
    })
    .unwrap();
    up(&mut rt, 3, x, y, 1_100_000);
    assert_eq!(clicks.load(Ordering::SeqCst), 0);
    assert_eq!(rt.cancelled_pointer_sequences(), 1);
    assert_eq!(rt.active_pointer_contacts(), 0);
    assert_eq!(rt.pressed_button(), None);
}

struct TwoButtonsApp {
    a_clicks: Arc<AtomicUsize>,
    b_clicks: Arc<AtomicUsize>,
}

impl Application for TwoButtonsApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new()
            .child(Button::new("A").id(ButtonId(40)))
            .child(Button::new("B").id(ButtonId(41)))
            .build()
    }

    fn on_click(&mut self, id: ButtonId) {
        if id == ButtonId(40) {
            self.a_clicks.fetch_add(1, Ordering::SeqCst);
        }
        if id == ButtonId(41) {
            self.b_clicks.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[test]
fn simultaneous_contacts_keep_independent_sequences() {
    let (a_clicks, b_clicks) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let mut rt = Runtime::new(
        config(),
        TwoButtonsApp {
            a_clicks: a_clicks.clone(),
            b_clicks: b_clicks.clone(),
        },
    )
    .unwrap();
    let (ax, ay) = center(&rt, "A");
    let (bx, by) = center(&rt, "B");
    down(&mut rt, 1, ax, ay, 1_000_000);
    down(&mut rt, 2, bx, by, 1_010_000);
    assert_eq!(rt.active_pointer_contacts(), 2);
    assert_eq!(
        rt.pressed_button(),
        Some(ButtonId(40)),
        "secondary contact never steals the single Frame press"
    );
    up(&mut rt, 2, bx, by, 1_050_000);
    assert_eq!(
        b_clicks.load(Ordering::SeqCst),
        0,
        "non-primary tap never clicks"
    );
    assert_eq!(rt.active_pointer_contacts(), 1);
    up(&mut rt, 1, ax, ay, 1_100_000);
    assert_eq!(a_clicks.load(Ordering::SeqCst), 1);
    assert_eq!(rt.active_pointer_contacts(), 0);
}

#[test]
fn hover_never_moves_while_a_contact_is_active() {
    let mut rt = Runtime::new(
        config(),
        PlainButtonApp {
            clicks: Arc::new(AtomicUsize::new(0)),
        },
    )
    .unwrap();
    let (x, y) = center(&rt, "Plain");
    down(&mut rt, 1, x, y, 1_000_000);
    assert_eq!(rt.hovered_button(), Some(ButtonId(30)));
    rt.dispatch(Event::Hover {
        x: 5,
        y: 5,
        device: PointerDevice::Mouse,
        pointer: PointerId::PRIMARY,
        time_us: 1_050_000,
    })
    .unwrap();
    assert_eq!(
        rt.hovered_button(),
        Some(ButtonId(30)),
        "GST-10: motion during a press is not hover"
    );
    up(&mut rt, 1, x, y, 1_100_000);
}

struct NestedScrollApp;

impl Application for NestedScrollApp {
    fn build(&self, _: &MaterialTheme) -> View {
        VerticalScroll::new(ScrollId(1))
            .child(
                Column::new()
                    .child(
                        kairux::widgets::SizedBox::new()
                            .size(400, 400)
                            .child(VerticalScroll::new(ScrollId(2)).child(tall_rows(30))),
                    )
                    .child(tall_rows(60)),
            )
            .build()
    }
}

#[test]
fn nested_drag_chains_remainder_to_the_outer_scroll() {
    let mut rt = Runtime::new(config(), NestedScrollApp).unwrap();
    // Start inside the inner region, drag upward: the claim
    // move's accumulated delta applies at claim time
    // (KCP.01G follow-up finger-follow fix), so the full
    // 350 logical px of travel is conserved across the chain.
    down(&mut rt, 1, 200, 350, 1_000_000);
    move_to(&mut rt, 1, 200, 270, 1_050_000); // claims scroll; accumulated delta applied
    move_to(&mut rt, 1, 200, 0, 1_100_000); // remaining 270 logical px, finger-follow
    up(&mut rt, 1, 200, 0, 1_150_000);
    let inner = rt.frame().scroll_offset(ScrollId(2));
    let outer = rt.frame().scroll_offset(ScrollId(1));
    assert!(inner > 0 && outer > 0, "inner {inner} outer {outer}");
    assert_eq!(
        inner + outer,
        350,
        "GST-04 remainder chaining keeps the total travel"
    );
}

#[test]
fn touch_slop_is_configurable_and_sanitized() {
    let mut rt = Runtime::new(
        config(),
        PlainButtonApp {
            clicks: Arc::new(AtomicUsize::new(0)),
        },
    )
    .unwrap();
    assert_eq!(rt.touch_slop(), 14.0);
    rt.set_touch_slop(-1.0);
    assert_eq!(rt.touch_slop(), 14.0, "negative values are ignored");
    rt.set_touch_slop(f32::NAN);
    assert_eq!(rt.touch_slop(), 14.0, "non-finite values are ignored");
    rt.set_touch_slop(2.0);
    assert_eq!(rt.touch_slop(), 2.0);
}

// KDX-R0.4: a detector declared during a build whose view is
// not inserted (conditional branch) must be discarded with its
// callbacks instead of aborting the whole build. Mounted
// duplicates remain errors.
struct ConditionalDetectorApp {
    show: Arc<std::sync::atomic::AtomicBool>,
    taps: Arc<AtomicUsize>,
}

impl Application for ConditionalDetectorApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let taps = self.taps.clone();
        let detector = kairux::widgets::GestureDetector::new()
            .key(WidgetKey::new("test", "conditional-nav"))
            .on_tap(move |_| {
                taps.fetch_add(1, Ordering::SeqCst);
            })
            .child(Text::new("Tap me"))
            .build(ctx);
        if self.show.load(Ordering::SeqCst) {
            Column::new().child(detector).build()
        } else {
            // The detector was declared above but is not
            // mounted in this branch (responsive variant).
            Column::new().child(Text::new("Fallback")).build()
        }
    }
}

fn tap_at(rt: &mut Runtime<impl Application>, label: &str) {
    let (x, y) = center(rt, label);
    down(rt, 1, x, y, 1_000_000);
    up(rt, 1, x, y, 1_050_000);
}

#[test]
fn declared_but_unmounted_detector_is_discarded_without_error() {
    let taps = Arc::new(AtomicUsize::new(0));
    let mut rt = Runtime::new(
        config(),
        ConditionalDetectorApp {
            show: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            taps: taps.clone(),
        },
    )
    .unwrap();
    tap_at(&mut rt, "Fallback");
    assert_eq!(
        taps.load(Ordering::SeqCst),
        0,
        "discarded callbacks never fire"
    );
}

#[test]
fn toggling_a_conditional_detector_preserves_no_stale_callbacks() {
    let show = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let taps = Arc::new(AtomicUsize::new(0));
    let mut rt = Runtime::new(
        config(),
        ConditionalDetectorApp {
            show: show.clone(),
            taps: taps.clone(),
        },
    )
    .unwrap();
    tap_at(&mut rt, "Tap me");
    assert_eq!(taps.load(Ordering::SeqCst), 1);

    show.store(false, Ordering::SeqCst);
    rt.rebuild().unwrap();
    tap_at(&mut rt, "Fallback");
    assert_eq!(
        taps.load(Ordering::SeqCst),
        1,
        "removed detector stays silent"
    );

    show.store(true, Ordering::SeqCst);
    rt.rebuild().unwrap();
    tap_at(&mut rt, "Tap me");
    assert_eq!(
        taps.load(Ordering::SeqCst),
        2,
        "reinserted detector receives taps under a fresh incarnation"
    );
}

#[test]
fn duplicate_detector_keys_still_error() {
    struct DuplicateApp;
    impl Application for DuplicateApp {
        fn build(&self, _: &MaterialTheme) -> View {
            Column::new().build()
        }
        fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
            let first = kairux::widgets::GestureDetector::new()
                .key(WidgetKey::new("test", "dup"))
                .on_tap(|_| {})
                .child(Text::new("One"))
                .build(ctx);
            let second = kairux::widgets::GestureDetector::new()
                .key(WidgetKey::new("test", "dup"))
                .on_tap(|_| {})
                .child(Text::new("Two"))
                .build(ctx);
            Column::new().child(first).child(second).build()
        }
    }
    let result = Runtime::new(config(), DuplicateApp);
    assert!(
        result.is_err(),
        "duplicate detector keys must reject the build"
    );
}

struct FieldScrollApp;

impl Application for FieldScrollApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let field = TextField::new(field_key(), ButtonId(20))
            .initial("Hello, Kairux")
            .build(ctx);
        VerticalScroll::new(ScrollId(1))
            .child(
                Column::new()
                    .child(tall_rows(10))
                    .child(field)
                    .child(tall_rows(60)),
            )
            .build()
    }
}

fn field_key() -> WidgetKey {
    WidgetKey::new("arena", "field")
}

fn field_center() -> (usize, usize) {
    // A throwaway runtime: probing presses move the focus.
    let mut rt = Runtime::new(config(), FieldScrollApp).unwrap();
    for y in 0..rt.dimensions().1 {
        rt.pointer_down(20, y);
        if rt.pressed_button() == Some(ButtonId(20)) {
            let (_, rect) = rt.frame().pressed_area().unwrap();
            return (rect.0 + rect.2 / 2, rect.1 + rect.3 / 2);
        }
        rt.pointer_cancel();
    }
    panic!("field not found");
}

/// A finger that scrolls over a text field must not focus it: on
/// Android that opens the keyboard, which then takes the Back key.
#[test]
fn touch_scroll_over_a_field_does_not_focus_it() {
    let mut rt = Runtime::new(config(), FieldScrollApp).unwrap();
    let (x, y) = field_center();
    down(&mut rt, 1, x, y, 1_000_000);
    assert_eq!(rt.focused_widget(), None, "the press decides nothing");
    move_to(&mut rt, 1, x, y.saturating_sub(80), 1_050_000);
    up(&mut rt, 1, x, y.saturating_sub(80), 1_100_000);
    assert!(rt.frame().scroll_offset(ScrollId(1)) > 0);
    assert_eq!(rt.focused_widget(), None);
}

#[test]
fn touch_tap_and_selection_drag_focus_the_field() {
    let mut rt = Runtime::new(config(), FieldScrollApp).unwrap();
    let (x, y) = field_center();
    down(&mut rt, 1, x, y, 1_000_000);
    up(&mut rt, 1, x, y, 1_100_000);
    assert_eq!(rt.focused_widget(), Some(&field_key()));

    let mut rt = Runtime::new(config(), FieldScrollApp).unwrap();
    down(&mut rt, 1, x, y, 1_000_000);
    move_to(&mut rt, 1, x - 60, y, 1_050_000);
    assert_eq!(rt.focused_widget(), Some(&field_key()), "drag selects");
    up(&mut rt, 1, x - 60, y, 1_100_000);
    assert_eq!(rt.focused_widget(), Some(&field_key()));
}
