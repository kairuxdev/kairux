//! M05.4 interaction acceptance probes: provisional control
//! delivery, detector incarnation transfer, wheel/fling
//! interruption, controller ownership, nested fling transfer,
//! hover/tooltip timing (GST-06), fixed-extent virtualization
//! construction bounds across collection sizes, and physics
//! sampling-rate equivalence. Deterministic event sequences only.

#[path = "common/mod.rs"]
mod common;

use common::{primary_touch::down, primary_touch::move_to, primary_touch::up, wheel};
use kairux::prelude::*;
use kairux::runtime::{Event, PointerDevice, PointerId};
use kairux::widgets::{
    GestureDetector, ScrollController, ScrollView, Slider, SliderState, TextField, TextFieldState,
    Tooltip, VerticalScroll, VirtualList, VirtualListState,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn config() -> AppConfig {
    "width = 480\nheight = 640\ntheme = light\nfont = roboto\nbackend = cpu"
        .parse()
        .unwrap()
}

fn key(name: &str) -> WidgetKey {
    WidgetKey::new("acceptance", name)
}

fn find_button(rt: &mut Runtime<impl Application>, id: ButtonId) -> (usize, usize) {
    let (width, height) = rt.dimensions();
    let mut found = None;
    'scan: for yy in 0..height {
        for xx in 0..width {
            rt.pointer_down(xx, yy);
            if rt.pressed_button() == Some(id) {
                found = Some((xx, yy));
                break 'scan;
            }
            rt.pointer_up(xx, yy);
        }
    }
    rt.pointer_cancel();
    found.expect("button present")
}

fn tall_rows(count: usize) -> View {
    let mut column = Column::new();
    for i in 0..count {
        column = column.child(
            SizedBox::new()
                .height(40)
                .child(Text::new(format!("row {i}"))),
        );
    }
    column.build()
}

// ---------------------------------------------------------------- slider

struct SliderInScrollApp;

impl Application for SliderInScrollApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let mut column = Column::new().spacing(8);
        for i in 0..6 {
            column = column.child(Text::new(format!("spacer {i}")));
        }
        column = column.child(
            Slider::new(key("vol"), ButtonId(260))
                .range(0.0, 100.0)
                .initial(0.0)
                .build(ctx),
        );
        for i in 0..40 {
            column = column.child(Text::new(format!("row {i}")));
        }
        VerticalScroll::new(ScrollId(9)).child(column).build()
    }
}

fn slider_value(rt: &Runtime<SliderInScrollApp>) -> f32 {
    rt.widget_state::<SliderState>(&key("vol"))
        .map(|s| s.value())
        .unwrap_or(f32::NAN)
}

fn slider_rect(rt: &mut Runtime<SliderInScrollApp>) -> (usize, usize, usize, usize) {
    let (x, y) = find_button(rt, ButtonId(260));
    rt.pointer_down(x, y);
    let rect = rt.frame().pressed_area().expect("slider pressed").1;
    rt.pointer_cancel();
    rect
}

#[test]
fn slider_down_does_not_commit_and_vertical_scroll_restores_value() {
    let mut rt = Runtime::new(config(), SliderInScrollApp).unwrap();
    let (rx, ry, rw, rh) = slider_rect(&mut rt);
    let x = rx + rw - 5;
    let y = ry + rh / 2;
    down(&mut rt, x, y, 1_000_000);
    assert_eq!(
        slider_value(&rt),
        0.0,
        "provisional Down must not commit the slider value"
    );
    move_to(&mut rt, x, y - 30, 1_050_000);
    move_to(&mut rt, x, y - 70, 1_100_000);
    move_to(&mut rt, x, y - 110, 1_150_000);
    up(&mut rt, x, y - 110, 1_200_000);
    assert_eq!(
        slider_value(&rt),
        0.0,
        "losing the arena to scroll restores the pre-press value"
    );
    assert!(
        rt.frame().scroll_offset(ScrollId(9)) > 0,
        "the vertical drag scrolled the container"
    );
}

#[test]
fn slider_tap_still_commits_on_release() {
    let mut rt = Runtime::new(config(), SliderInScrollApp).unwrap();
    let (rx, ry, rw, rh) = slider_rect(&mut rt);
    let x = rx + rw - 5;
    let y = ry + rh / 2;
    down(&mut rt, x, y, 1_000_000);
    up(&mut rt, x, y, 1_050_000);
    assert!(
        slider_value(&rt) > 70.0,
        "tap near the right end commits on release: {}",
        slider_value(&rt)
    );
}

// ---------------------------------------------------------------- textfield

struct FieldInScrollApp;

impl Application for FieldInScrollApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let mut rows = Column::new().spacing(4);
        for i in 0..6 {
            rows = rows.child(Text::new(format!("spacer {i}")));
        }
        rows = rows.child(
            TextField::new(key("field"), ButtonId(910))
                .initial("Hola, Kairux")
                .build(ctx),
        );
        for i in 0..30 {
            rows = rows.child(Text::new(format!("row {i}")));
        }
        VerticalScroll::new(ScrollId(97)).child(rows).build()
    }
}

#[test]
fn textfield_vertical_drag_restores_pre_press_selection() {
    let mut rt = Runtime::new(config(), FieldInScrollApp).unwrap();
    // Locate the field rect first (scan presses must not pollute
    // the recorded selection), then commit a cursor placement by
    // tapping inside the field.
    let (fx, fy) = find_button(&mut rt, ButtonId(910));
    let rect = {
        rt.pointer_down(fx, fy);
        let rect = rt.frame().pressed_area().expect("field pressed").1;
        rt.pointer_cancel();
        rect
    };
    down(&mut rt, fx + 30, fy, 1_000_000);
    up(&mut rt, fx + 30, fy, 1_050_000);
    let recorded = rt
        .widget_state::<TextFieldState>(&key("field"))
        .unwrap()
        .controller()
        .selection_utf16();
    let x = rect.0 + 2;
    let y = rect.1 + rect.3 / 2;
    down(&mut rt, x, y, 2_000_000);
    move_to(&mut rt, x, y - 30, 2_050_000);
    move_to(&mut rt, x, y - 70, 2_100_000);
    move_to(&mut rt, x, y - 110, 2_150_000);
    up(&mut rt, x, y - 110, 2_200_000);
    let state = rt.widget_state::<TextFieldState>(&key("field")).unwrap();
    assert_eq!(state.controller().text(), "Hola, Kairux");
    assert_eq!(
        state.controller().selection_utf16(),
        recorded,
        "arena loss restores the pre-press selection"
    );
    assert!(
        rt.frame().scroll_offset(ScrollId(97)) > 0,
        "the vertical drag scrolled past the field"
    );
    assert_eq!(rt.focused_widget(), Some(&key("field")));
}

// ---------------------------------------------------------------- fling / physics lifecycle

struct PlainScrollApp;

impl Application for PlainScrollApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ScrollView::new(ScrollId(1))
            .physics(ScrollPhysics::Clamping)
            .child(tall_rows(60))
            .build(ctx)
    }
}

fn start_fling(rt: &mut Runtime<PlainScrollApp>) {
    down(rt, 240, 400, 1_000_000);
    move_to(rt, 240, 360, 1_016_000);
    move_to(rt, 240, 320, 1_032_000);
    move_to(rt, 240, 280, 1_048_000);
    up(rt, 240, 280, 1_064_000);
}

#[test]
fn wheel_interrupts_ballistic_fling() {
    let mut rt = Runtime::new(config(), PlainScrollApp).unwrap();
    start_fling(&mut rt);
    assert_eq!(
        rt.scroll_metrics(ScrollId(1)).unwrap().activity,
        kairux::widgets::ScrollActivityState::Ballistic
    );
    wheel(&mut rt, 240, 300, -300, 0);
    let after_wheel = rt.scroll_metrics(ScrollId(1)).unwrap();
    assert_eq!(
        after_wheel.activity,
        kairux::widgets::ScrollActivityState::Idle,
        "wheel input interrupts the fling instead of fighting it"
    );
    rt.tick(Instant::now() + Duration::from_millis(16)).unwrap();
    assert_eq!(
        rt.scroll_metrics(ScrollId(1)).unwrap().offset.1,
        after_wheel.offset.1,
        "no residual ballistic movement after wheel interruption"
    );
}

#[test]
fn large_elapsed_tick_settles_fling_to_idle() {
    let mut rt = Runtime::new(config(), PlainScrollApp).unwrap();
    start_fling(&mut rt);
    let now = Instant::now();
    rt.tick(now + Duration::from_secs(60)).unwrap();
    let settled = rt.scroll_metrics(ScrollId(1)).unwrap();
    assert_eq!(settled.activity, kairux::widgets::ScrollActivityState::Idle);
    assert!(settled.offset.1 > 0.0 && settled.offset.1 <= settled.max_offset.1);
    assert_eq!(rt.frame_wait(now + Duration::from_secs(60)), None);
}

#[test]
fn suspension_freezes_scroll_physics_until_resume() {
    let mut rt = Runtime::new(config(), PlainScrollApp).unwrap();
    start_fling(&mut rt);
    let during = rt.scroll_metrics(ScrollId(1)).unwrap().offset.1;
    rt.dispatch(Event::Suspended).unwrap();
    let base = Instant::now();
    rt.tick(base + Duration::from_secs(5)).unwrap();
    assert_eq!(
        rt.scroll_metrics(ScrollId(1)).unwrap().offset.1,
        during,
        "suspended ticks do not advance physics"
    );
    rt.dispatch(Event::Resumed).unwrap();
    // Tick instants stay monotonic with the suspended reference.
    rt.tick(base + Duration::from_secs(5) + Duration::from_millis(16))
        .unwrap();
    assert!(
        rt.scroll_metrics(ScrollId(1)).unwrap().offset.1 > during,
        "physics resumes after resume"
    );
}

fn fling_final_offset(step: Duration) -> f32 {
    let mut rt = Runtime::new(config(), PlainScrollApp).unwrap();
    start_fling(&mut rt);
    let mut now = Instant::now();
    for _ in 0..600 {
        now += step;
        rt.tick(now).unwrap();
        if rt.scroll_metrics(ScrollId(1)).unwrap().activity
            == kairux::widgets::ScrollActivityState::Idle
        {
            break;
        }
    }
    rt.scroll_metrics(ScrollId(1)).unwrap().offset.1
}

#[test]
fn ballistic_trajectory_is_sampling_rate_independent() {
    let at_60hz = fling_final_offset(Duration::from_millis(16));
    let at_90hz = fling_final_offset(Duration::from_micros(11_111));
    let at_120hz = fling_final_offset(Duration::from_micros(8_333));
    assert!(
        (at_60hz - at_90hz).abs() < 4.0 && (at_60hz - at_120hz).abs() < 4.0,
        "analytic decay integrates by elapsed time: 60Hz={at_60hz} 90Hz={at_90hz} 120Hz={at_120hz}"
    );
}

#[test]
fn reduced_motion_turns_programmatic_animation_into_jump() {
    struct AnimApp {
        controller: ScrollController,
    }
    impl Application for AnimApp {
        fn build(&self, _: &MaterialTheme) -> View {
            Column::new().build()
        }

        fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
            ScrollView::new(ScrollId(1))
                .controller(self.controller.clone())
                .child(tall_rows(60))
                .build(ctx)
        }
    }
    let controller = ScrollController::new(ScrollId(1));
    let mut rt = Runtime::new(
        config(),
        AnimApp {
            controller: controller.clone(),
        },
    )
    .unwrap();
    rt.set_reduced_motion(true);
    controller.animate_to_xy(0.0, 900.0, Duration::from_millis(300));
    rt.tick(Instant::now() + Duration::from_millis(16)).unwrap();
    let metrics = rt.scroll_metrics(ScrollId(1)).unwrap();
    assert_eq!(metrics.offset.1, 900.0, "reduced motion jumps immediately");
    assert_eq!(metrics.activity, kairux::widgets::ScrollActivityState::Idle);
}

// ---------------------------------------------------------------- nested fling transfer

struct NestedFlingApp {
    inner: ScrollController,
}

impl Application for NestedFlingApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        VerticalScroll::new(ScrollId(1))
            .child(
                Column::new()
                    .child(
                        SizedBox::new().size(480, 200).child_ctx(
                            ctx,
                            ScrollView::new(ScrollId(2))
                                .controller(self.inner.clone())
                                .child(tall_rows(30)),
                        ),
                    )
                    .child(tall_rows(60)),
            )
            .build()
    }
}

#[test]
fn fling_residual_transfers_to_outer_once_and_settles() {
    let inner = ScrollController::new(ScrollId(2));
    let mut rt = Runtime::new(
        config(),
        NestedFlingApp {
            inner: inner.clone(),
        },
    )
    .unwrap();
    // Inner range: 30*40 - 200 = 1000. Park 50px from its end.
    inner.jump_to_xy(0.0, 950.0);
    rt.tick(Instant::now() + Duration::from_millis(16)).unwrap();
    assert_eq!(rt.scroll_metrics(ScrollId(2)).unwrap().offset.1, 950.0);
    down(&mut rt, 240, 150, 1_000_000);
    move_to(&mut rt, 240, 110, 1_016_000);
    move_to(&mut rt, 240, 70, 1_032_000);
    move_to(&mut rt, 240, 30, 1_048_000);
    up(&mut rt, 240, 30, 1_064_000);
    let mut now = Instant::now();
    for _ in 0..400 {
        now += Duration::from_millis(16);
        rt.tick(now).unwrap();
        if rt.scroll_metrics(ScrollId(2)).unwrap().activity
            == kairux::widgets::ScrollActivityState::Idle
            && rt.scroll_metrics(ScrollId(1)).unwrap().activity
                == kairux::widgets::ScrollActivityState::Idle
        {
            break;
        }
    }
    let inner_metrics = rt.scroll_metrics(ScrollId(2)).unwrap();
    let outer_metrics = rt.scroll_metrics(ScrollId(1)).unwrap();
    assert_eq!(
        inner_metrics.offset.1, inner_metrics.max_offset.1,
        "inner fling reaches its end"
    );
    assert!(
        outer_metrics.offset.1 > 0.0,
        "residual velocity transferred outward once: {outer_metrics:?}"
    );
    assert_eq!(
        rt.frame_wait(now),
        None,
        "transferred fling settles to idle (no endless chaining)"
    );
}

// ---------------------------------------------------------------- controller ownership

struct ToggleScrollApp {
    present: Arc<AtomicBool>,
    second: Arc<AtomicBool>,
    first: ScrollController,
    second_controller: ScrollController,
}

impl Application for ToggleScrollApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        if !self.present.load(Ordering::SeqCst) {
            return Column::new().build();
        }
        let controller = if self.second.load(Ordering::SeqCst) {
            &self.second_controller
        } else {
            &self.first
        };
        ScrollView::new(ScrollId(1))
            .controller(controller.clone())
            .child(tall_rows(60))
            .build(ctx)
    }
}

#[test]
fn stale_controller_commands_never_drive_a_replacement_container() {
    let present = Arc::new(AtomicBool::new(true));
    let second = Arc::new(AtomicBool::new(false));
    let first = ScrollController::new(ScrollId(1));
    let second_controller = ScrollController::new(ScrollId(1));
    let mut rt = Runtime::new(
        config(),
        ToggleScrollApp {
            present: present.clone(),
            second: second.clone(),
            first: first.clone(),
            second_controller: second_controller.clone(),
        },
    )
    .unwrap();
    // Remove the container, issue commands on the detached
    // controller, then remount the same ScrollId driven by a
    // different controller instance.
    present.store(false, Ordering::SeqCst);
    rt.rebuild().unwrap();
    first.jump_to_xy(0.0, 500.0);
    present.store(true, Ordering::SeqCst);
    second.store(true, Ordering::SeqCst);
    rt.rebuild().unwrap();
    rt.tick(Instant::now() + Duration::from_millis(16)).unwrap();
    assert_eq!(
        rt.scroll_metrics(ScrollId(1)).unwrap().offset.1,
        0.0,
        "stale controller queue is never drained into the replacement"
    );
    second_controller.jump_to_xy(0.0, 300.0);
    rt.tick(Instant::now() + Duration::from_millis(32)).unwrap();
    assert_eq!(rt.scroll_metrics(ScrollId(1)).unwrap().offset.1, 300.0);
}

#[test]
fn command_issued_before_attachment_applies_once_mounted_before_drain() {
    let present = Arc::new(AtomicBool::new(false));
    let second = Arc::new(AtomicBool::new(false));
    let first = ScrollController::new(ScrollId(1));
    let mut rt = Runtime::new(
        config(),
        ToggleScrollApp {
            present: present.clone(),
            second,
            first: first.clone(),
            second_controller: ScrollController::new(ScrollId(1)),
        },
    )
    .unwrap();
    first.jump_to_xy(0.0, 400.0);
    // Mount before any tick/drain: the same controller instance
    // registers, so the queued command applies at the next drain.
    present.store(true, Ordering::SeqCst);
    rt.rebuild().unwrap();
    rt.tick(Instant::now() + Duration::from_millis(16)).unwrap();
    assert_eq!(rt.scroll_metrics(ScrollId(1)).unwrap().offset.1, 400.0);
}

// ---------------------------------------------------------------- detector incarnations

struct DetectorApp {
    show: Arc<AtomicBool>,
    taps: Arc<AtomicUsize>,
    doubles: Arc<AtomicUsize>,
}

impl Application for DetectorApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        if !self.show.load(Ordering::SeqCst) {
            return Column::new().build();
        }
        let taps = self.taps.clone();
        let doubles = self.doubles.clone();
        GestureDetector::new()
            .key(key("det"))
            .on_tap(move |_| {
                taps.fetch_add(1, Ordering::SeqCst);
            })
            .on_double_tap(move |_| {
                doubles.fetch_add(1, Ordering::SeqCst);
            })
            .child(
                SizedBox::new()
                    .size(200, 100)
                    .child(Text::new("Tap target")),
            )
            .build(ctx)
    }
}

fn detector_rt(
    show: bool,
) -> (
    Runtime<DetectorApp>,
    Arc<AtomicBool>,
    Arc<AtomicUsize>,
    Arc<AtomicUsize>,
) {
    let show = Arc::new(AtomicBool::new(show));
    let taps = Arc::new(AtomicUsize::new(0));
    let doubles = Arc::new(AtomicUsize::new(0));
    let rt = Runtime::new(
        config(),
        DetectorApp {
            show: show.clone(),
            taps: taps.clone(),
            doubles: doubles.clone(),
        },
    )
    .unwrap();
    (rt, show, taps, doubles)
}

#[test]
fn detector_removal_mid_gesture_and_reinsertion_never_transfer() {
    let (mut rt, show, taps, _doubles) = detector_rt(true);
    let (x, y) = (100, 50);
    // Begin a tap, remove the detector mid-gesture, then release:
    // neither the removed instance nor the gesture may complete.
    down(&mut rt, x, y, 1_000_000);
    show.store(false, Ordering::SeqCst);
    rt.rebuild().unwrap();
    up(&mut rt, x, y, 1_040_000);
    rt.tick(Instant::now() + Duration::from_millis(500))
        .unwrap();
    assert_eq!(taps.load(Ordering::SeqCst), 0);
    // Reinsert the same key: a fresh tap fires exactly once on the
    // replacement incarnation.
    show.store(true, Ordering::SeqCst);
    rt.rebuild().unwrap();
    let (x, y) = (100, 50);
    down(&mut rt, x, y, 2_000_000);
    up(&mut rt, x, y, 2_040_000);
    rt.tick(Instant::now() + Duration::from_millis(900))
        .unwrap();
    assert_eq!(
        taps.load(Ordering::SeqCst),
        1,
        "replacement fires its own tap"
    );
}

#[test]
fn deferred_single_tap_cannot_reach_a_replacement_instance() {
    let (mut rt, show, taps, _doubles) = detector_rt(true);
    let (x, y) = (100, 50);
    down(&mut rt, x, y, 1_000_000);
    up(&mut rt, x, y, 1_040_000); // parked: double tap configured
    show.store(false, Ordering::SeqCst);
    rt.rebuild().unwrap();
    show.store(true, Ordering::SeqCst);
    rt.rebuild().unwrap();
    rt.tick(Instant::now() + Duration::from_millis(600))
        .unwrap();
    assert_eq!(
        taps.load(Ordering::SeqCst),
        0,
        "the deferred tap belongs to the removed incarnation"
    );
}

// ---------------------------------------------------------------- GST-06 tooltip timing

struct TooltipApp;

impl Application for TooltipApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        Column::new()
            .spacing(8)
            .child(Text::new("tip demo").color(theme.colors.on_surface))
            .child(
                Tooltip::new(ButtonId(80), "Helpful tip")
                    .child(
                        Button::new("Hover me")
                            .id(ButtonId(80))
                            .build_with_context(ctx),
                    )
                    .build(ctx),
            )
            .build()
    }
}

#[test]
fn tooltip_waits_announces_once_and_frame_wait_rests() {
    let mut rt = Runtime::new(config(), TooltipApp).unwrap();
    let (x, y) = find_button(&mut rt, ButtonId(80));
    rt.dispatch(Event::Hover {
        x,
        y,
        device: PointerDevice::Mouse,
        pointer: PointerId::PRIMARY,
        time_us: 0,
    })
    .unwrap();
    let base = Instant::now();
    let wait = rt
        .frame_wait(base)
        .expect("pending tooltip schedules a wake");
    assert!(
        wait <= Duration::from_millis(500),
        "wake is bounded by the tooltip delay: {wait:?}"
    );
    rt.tick(base + Duration::from_millis(50)).unwrap();
    rt.render().unwrap();
    let early = rt.frame().pixels().to_vec();
    assert!(
        rt.frame_wait(base + Duration::from_millis(50)).is_some(),
        "still pending before the deadline"
    );
    rt.tick(base + Duration::from_millis(700)).unwrap();
    rt.render().unwrap();
    let late = rt.frame().pixels().to_vec();
    assert_ne!(early, late, "tooltip announced after the delay");
    assert_eq!(
        rt.frame_wait(base + Duration::from_millis(700)),
        None,
        "announced tooltip rests: no permanent polling"
    );
}

// ---------------------------------------------------------------- virtualization bounds

struct CountedVirtualApp {
    calls: Arc<AtomicUsize>,
    count: usize,
    removed_above: Arc<AtomicUsize>,
}

impl Application for CountedVirtualApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let calls = self.calls.clone();
        let mut list = VirtualList::new(key("virt"), ScrollId(7))
            .item_count(self.count)
            .item_height(40)
            .height(400)
            .overscan(2)
            .item_builder(move |index, _ctx| {
                calls.fetch_add(1, Ordering::SeqCst);
                Text::new(format!("item {index}")).build()
            });
        let removed = self.removed_above.load(Ordering::SeqCst);
        if removed > 0 {
            list = list.removed_above(removed);
        }
        list.build(ctx)
    }
}

#[test]
fn virtual_construction_is_window_bounded_at_any_collection_size() {
    for count in [1_000usize, 10_000, 100_000] {
        let calls = Arc::new(AtomicUsize::new(0));
        let removed = Arc::new(AtomicUsize::new(0));
        let mut rt = Runtime::new(
            config(),
            CountedVirtualApp {
                calls: calls.clone(),
                count,
                removed_above: removed,
            },
        )
        .unwrap();
        let initial = calls.load(Ordering::SeqCst);
        assert!(
            initial > 0 && initial <= 16,
            "count={count}: initial window constructions {initial}"
        );
        // Jump near the middle, then to the very end.
        wheel(&mut rt, 20, 200, (count as isize) * 20, 0);
        rt.flush().unwrap();
        let middle = calls.load(Ordering::SeqCst);
        assert!(
            middle - initial <= 16,
            "count={count}: middle jump built {} items",
            middle - initial
        );
        let state = rt
            .widget_state::<VirtualListState>(&key("virt"))
            .unwrap()
            .clone();
        assert!(
            state.last_window().1 - state.last_window().0 <= 16,
            "count={count}: window bounded at middle: {:?}",
            state.last_window()
        );
        assert!(
            state.retained_count() <= (middle - initial) + initial,
            "count={count}: retained entries bounded by constructions"
        );
        wheel(&mut rt, 20, 200, (count as isize) * 40, 0);
        rt.flush().unwrap();
        let state = rt
            .widget_state::<VirtualListState>(&key("virt"))
            .unwrap()
            .clone();
        assert_eq!(
            state.last_window().1,
            count,
            "count={count}: final item window reachable"
        );
    }
}

#[test]
fn anchoring_removed_above_shifts_offset_down() {
    let calls = Arc::new(AtomicUsize::new(0));
    let removed = Arc::new(AtomicUsize::new(0));
    let mut rt = Runtime::new(
        config(),
        CountedVirtualApp {
            calls,
            count: 10_000,
            removed_above: removed.clone(),
        },
    )
    .unwrap();
    wheel(&mut rt, 20, 200, 80_000, 0);
    rt.flush().unwrap();
    let before = rt
        .widget_state::<VirtualListState>(&key("virt"))
        .unwrap()
        .clone();
    removed.store(4, Ordering::SeqCst);
    rt.rebuild().unwrap();
    let after = rt.widget_state::<VirtualListState>(&key("virt")).unwrap();
    assert_eq!(after.last_offset(), before.last_offset() - 160);
    assert_eq!(after.last_window().0, before.last_window().0 - 4);
}
