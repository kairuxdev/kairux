//! M05.3 scroll engine contracts: axis-aware consumption, physics
//! by elapsed time, fling interruption, controller commands,
//! metrics notification dedupe, fixed-extent virtualization counts
//! and structural anchoring.

#[path = "common/mod.rs"]
mod common;

use common::{touch::down, touch::move_to, touch::up, wheel};
use kairux::prelude::*;
use kairux::widgets::{
    ScrollBar, ScrollController, ScrollView, VerticalScroll, VirtualList, VirtualListState,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

fn config() -> AppConfig {
    "width = 480\nheight = 640\ntheme = light\nfont = roboto\nbackend = cpu"
        .parse()
        .unwrap()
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

fn wide_row(count: usize) -> View {
    let mut row = Row::new();
    for i in 0..count {
        row = row.child(
            SizedBox::new()
                .size(100, 60)
                .child(Text::new(format!("col {i}"))),
        );
    }
    row.build()
}

struct VerticalApp {
    physics: ScrollPhysics,
    controller: Option<ScrollController>,
}

impl Application for VerticalApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let mut view = ScrollView::new(ScrollId(1)).physics(self.physics);
        if let Some(controller) = &self.controller {
            view = view.controller(controller.clone());
        }
        view.child(tall_rows(60)).build(ctx)
    }
}

fn vertical_app(physics: ScrollPhysics) -> Runtime<VerticalApp> {
    Runtime::new(
        config(),
        VerticalApp {
            physics,
            controller: None,
        },
    )
    .unwrap()
}

#[test]
fn vertical_drag_scrolls_and_fling_settles_to_idle() {
    let mut rt = vertical_app(ScrollPhysics::Clamping);
    down(&mut rt, 1, 240, 400, 1_000_000);
    move_to(&mut rt, 1, 240, 360, 1_016_000); // claims scroll
    move_to(&mut rt, 1, 240, 320, 1_032_000);
    move_to(&mut rt, 1, 240, 280, 1_048_000);
    up(&mut rt, 1, 240, 280, 1_064_000);
    let after_drag = rt.scroll_metrics(ScrollId(1)).unwrap();
    assert!(after_drag.offset.1 > 0.0, "drag applied: {after_drag:?}");
    assert!(
        rt.fling_executions() >= 1,
        "fast release must start a fling (velocity ~2500px/s)"
    );
    let mut now = Instant::now();
    for _ in 0..300 {
        now += Duration::from_millis(16);
        rt.tick(now).unwrap();
        if rt.scroll_metrics(ScrollId(1)).unwrap().activity
            == kairux::widgets::ScrollActivityState::Idle
        {
            break;
        }
    }
    let settled = rt.scroll_metrics(ScrollId(1)).unwrap();
    assert_eq!(settled.activity, kairux::widgets::ScrollActivityState::Idle);
    assert!(
        settled.offset.1 > after_drag.offset.1 + 20.0,
        "ballistic travelled further: {} -> {}",
        after_drag.offset.1,
        settled.offset.1
    );
    assert_eq!(rt.frame_wait(now), None, "settled scroll returns to idle");
}

#[test]
fn new_contact_interrupts_a_fling() {
    let mut rt = vertical_app(ScrollPhysics::Clamping);
    down(&mut rt, 1, 240, 400, 1_000_000);
    move_to(&mut rt, 1, 240, 360, 1_016_000);
    move_to(&mut rt, 1, 240, 320, 1_032_000);
    up(&mut rt, 1, 240, 320, 1_048_000);
    assert_eq!(
        rt.scroll_metrics(ScrollId(1)).unwrap().activity,
        kairux::widgets::ScrollActivityState::Ballistic
    );
    down(&mut rt, 2, 240, 300, 1_100_000);
    assert_ne!(
        rt.scroll_metrics(ScrollId(1)).unwrap().activity,
        kairux::widgets::ScrollActivityState::Ballistic,
        "new contact interrupts the fling"
    );
    up(&mut rt, 2, 240, 300, 1_150_000);
}

fn bouncing_runtime() -> Runtime<VerticalApp> {
    let mut rt = vertical_app(ScrollPhysics::Bouncing);
    wheel(&mut rt, 240, 300, 1_000_000, 0);
    rt.flush().unwrap();
    rt
}

fn overscroll_scenario(step: Duration) -> f32 {
    let mut rt = bouncing_runtime();
    let end_offset = rt.scroll_metrics(ScrollId(1)).unwrap().offset.1;
    assert!(end_offset > 0.0);
    // Slow upward drags past the end: claim move skipped, two more
    // moves convert to overscroll with long pauses (no fling).
    down(&mut rt, 1, 240, 300, 1_000_000);
    move_to(&mut rt, 1, 240, 260, 1_100_000);
    move_to(&mut rt, 1, 240, 220, 1_500_000);
    move_to(&mut rt, 1, 240, 180, 1_900_000);
    up(&mut rt, 1, 240, 180, 1_950_000);
    let start = rt.scroll_metrics(ScrollId(1)).unwrap();
    assert!(start.overscroll.1 > 10.0, "overscroll built: {start:?}");
    let mut now = Instant::now();
    for _ in 0..200 {
        now += step;
        rt.tick(now).unwrap();
        if rt.scroll_metrics(ScrollId(1)).unwrap().overscroll.1 < 0.6 {
            break;
        }
    }
    rt.scroll_metrics(ScrollId(1)).unwrap().overscroll.1
}

#[test]
fn bouncing_spring_is_elapsed_time_based_not_frame_based() {
    let at_60hz = overscroll_scenario(Duration::from_millis(16));
    let at_120hz = overscroll_scenario(Duration::from_millis(8));
    assert!(
        (at_60hz - at_120hz).abs() < 1.5,
        "spring settlement is sampling-rate independent: {at_60hz} vs {at_120hz}"
    );
    assert!(at_60hz < 0.6, "spring settled: {at_60hz}");
}

#[test]
fn never_physics_blocks_user_scroll_but_not_programmatic() {
    let controller = ScrollController::new(ScrollId(1));
    let mut rt = Runtime::new(
        config(),
        VerticalApp {
            physics: ScrollPhysics::Never,
            controller: Some(controller.clone()),
        },
    )
    .unwrap();
    wheel(&mut rt, 240, 300, 500, 0);
    assert_eq!(rt.scroll_metrics(ScrollId(1)).unwrap().offset.1, 0.0);
    down(&mut rt, 1, 240, 400, 1_000_000);
    move_to(&mut rt, 1, 240, 300, 1_050_000);
    move_to(&mut rt, 1, 240, 200, 1_100_000);
    up(&mut rt, 1, 240, 200, 1_150_000);
    assert_eq!(rt.scroll_metrics(ScrollId(1)).unwrap().offset.1, 0.0);
    controller.jump_to_xy(0.0, 300.0);
    rt.tick(Instant::now() + Duration::from_millis(20)).unwrap();
    assert_eq!(rt.scroll_metrics(ScrollId(1)).unwrap().offset.1, 300.0);
}

struct ControllerApp {
    controller: ScrollController,
}

impl Application for ControllerApp {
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

#[test]
fn controller_commands_metrics_and_observer_dedupe() {
    let controller = ScrollController::new(ScrollId(1));
    let seen: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    {
        let seen = seen.clone();
        controller.observe_metrics(move |metrics| {
            seen.lock().unwrap().push(metrics.offset.1);
        });
    }
    let mut rt = Runtime::new(
        config(),
        ControllerApp {
            controller: controller.clone(),
        },
    )
    .unwrap();
    controller.jump_to_xy(0.0, 500.0);
    rt.tick(Instant::now() + Duration::from_millis(20)).unwrap();
    assert_eq!(rt.scroll_metrics(ScrollId(1)).unwrap().offset.1, 500.0);
    controller.jump_to_xy(0.0, 500.0);
    rt.tick(Instant::now() + Duration::from_millis(40)).unwrap();
    let after_repeat = seen.lock().unwrap().len();
    assert_eq!(
        after_repeat, 1,
        "identical metrics are not republished: {seen:?}"
    );

    controller.scroll_by_xy(0.0, 100.0);
    rt.tick(Instant::now() + Duration::from_millis(60)).unwrap();
    assert_eq!(rt.scroll_metrics(ScrollId(1)).unwrap().offset.1, 600.0);

    controller.scroll_to_end();
    rt.tick(Instant::now() + Duration::from_millis(80)).unwrap();
    let end = rt.scroll_metrics(ScrollId(1)).unwrap();
    assert_eq!(end.offset.1, end.max_offset.1);

    controller.animate_to_xy(0.0, 0.0, Duration::from_millis(300));
    let mut now = Instant::now();
    let mut positions = Vec::new();
    for _ in 0..40 {
        now += Duration::from_millis(16);
        rt.tick(now).unwrap();
        positions.push(rt.scroll_metrics(ScrollId(1)).unwrap().offset.1);
        if positions.last().copied() == Some(0.0) {
            break;
        }
    }
    assert!(
        positions.len() > 2,
        "animation takes multiple frames: {positions:?}"
    );
    assert!(
        positions.windows(2).all(|w| w[0] >= w[1]),
        "monotone ease-out: {positions:?}"
    );
    assert_eq!(positions.last(), Some(&0.0));

    // stop freezes a fresh animation in place.
    controller.animate_to_xy(0.0, 900.0, Duration::from_millis(300));
    now += Duration::from_millis(16);
    rt.tick(now).unwrap();
    controller.stop();
    rt.tick(now + Duration::from_millis(16)).unwrap();
    let frozen = rt.scroll_metrics(ScrollId(1)).unwrap().offset.1;
    rt.tick(now + Duration::from_millis(500)).unwrap();
    assert_eq!(rt.scroll_metrics(ScrollId(1)).unwrap().offset.1, frozen);
    assert!(
        frozen > 0.0 && frozen < 900.0,
        "stopped mid-flight: {frozen}"
    );

    // ensure_visible: range [900, 1000] in a 640 viewport from 0.
    controller.jump_to_xy(0.0, 0.0);
    rt.tick(now + Duration::from_millis(520)).unwrap();
    controller.ensure_visible((0.0, 900.0), (0.0, 100.0));
    rt.tick(now + Duration::from_millis(540)).unwrap();
    assert_eq!(rt.scroll_metrics(ScrollId(1)).unwrap().offset.1, 360.0);

    // Absent container: commands drop silently, metrics stay None.
    let ghost = ScrollController::new(ScrollId(99));
    ghost.jump_to_xy(0.0, 100.0);
    rt.tick(now + Duration::from_millis(560)).unwrap();
    assert!(rt.scroll_metrics(ScrollId(99)).is_none());
}

struct HorizontalApp;

impl Application for HorizontalApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ScrollView::new(ScrollId(5))
            .direction(kairux::core::ScrollDirection::Horizontal)
            .child(wide_row(30))
            .build(ctx)
    }
}

#[test]
fn horizontal_drag_and_wheel_scroll_the_x_axis_only() {
    let mut rt = Runtime::new(config(), HorizontalApp).unwrap();
    down(&mut rt, 1, 300, 100, 1_000_000);
    move_to(&mut rt, 1, 260, 100, 1_050_000);
    move_to(&mut rt, 1, 200, 100, 1_100_000);
    up(&mut rt, 1, 200, 100, 1_150_000);
    let metrics = rt.scroll_metrics(ScrollId(5)).unwrap();
    assert!(metrics.offset.0 > 0.0, "horizontal drag: {metrics:?}");
    assert_eq!(metrics.offset.1, 0.0);
    wheel(&mut rt, 200, 100, 0, 120);
    let metrics = rt.scroll_metrics(ScrollId(5)).unwrap();
    assert!(metrics.offset.0 >= 120.0, "wheel horizontal: {metrics:?}");
}

#[test]
fn horizontal_end_of_content_still_paints_visible_items() {
    // Regression: the compositor intersected the scrolled child
    // rect with the viewport using the visible width instead of
    // the content width, so offsets beyond one viewport width
    // painted nothing at all.
    let mut rt = Runtime::new(config(), HorizontalApp).unwrap();
    let at_start = rt.frame().frame_stats().draw_commands;
    wheel(&mut rt, 200, 100, 0, 1_000_000);
    rt.render().unwrap();
    let metrics = rt.scroll_metrics(ScrollId(5)).unwrap();
    assert_eq!(metrics.offset.0, metrics.max_offset.0);
    let at_end = rt.frame().frame_stats().draw_commands;
    assert!(
        at_end + 2 >= at_start,
        "end of content paints its visible window: start={at_start} end={at_end}"
    );
}

struct CrossNestedApp;

impl Application for CrossNestedApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, _ctx: &mut BuildContext) -> View {
        VerticalScroll::new(ScrollId(1))
            .child(
                Column::new()
                    .child(
                        SizedBox::new().size(480, 150).child(
                            ScrollView::new(ScrollId(2))
                                .direction(kairux::core::ScrollDirection::Horizontal)
                                .child(wide_row(30)),
                        ),
                    )
                    .child(tall_rows(60)),
            )
            .build()
    }
}

#[test]
fn cross_axis_nesting_consumes_per_axis_independently() {
    let mut rt = Runtime::new(config(), CrossNestedApp).unwrap();
    // Horizontal drag inside the inner horizontal region.
    down(&mut rt, 1, 300, 100, 1_000_000);
    move_to(&mut rt, 1, 260, 100, 1_050_000);
    move_to(&mut rt, 1, 200, 100, 1_100_000);
    up(&mut rt, 1, 200, 100, 1_150_000);
    assert!(rt.scroll_metrics(ScrollId(2)).unwrap().offset.0 > 0.0);
    assert_eq!(rt.scroll_metrics(ScrollId(1)).unwrap().offset.1, 0.0);
    // Vertical drag inside the inner region chains to the outer.
    down(&mut rt, 1, 200, 100, 1_200_000);
    move_to(&mut rt, 1, 200, 60, 1_250_000);
    move_to(&mut rt, 1, 200, 20, 1_300_000);
    up(&mut rt, 1, 200, 20, 1_350_000);
    let outer = rt.scroll_metrics(ScrollId(1)).unwrap();
    assert!(outer.offset.1 > 0.0, "vertical chained outward: {outer:?}");
}

struct VirtualApp {
    calls: Arc<AtomicUsize>,
    inserted: Arc<AtomicUsize>,
}

impl Application for VirtualApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let calls = self.calls.clone();
        let inserted = self.inserted.load(Ordering::SeqCst);
        let mut list = VirtualList::new(WidgetKey::new("virt", "list"), ScrollId(7))
            .item_count(100_000)
            .item_height(40)
            .height(400)
            .overscan(2)
            .item_builder(move |index, _ctx| {
                calls.fetch_add(1, Ordering::SeqCst);
                Text::new(format!("item {index}")).build()
            });
        if inserted > 0 {
            list = list.inserted_above(inserted);
        }
        list.build(ctx)
    }
}

#[test]
fn virtual_list_constructs_only_the_window_at_any_offset() {
    let calls = Arc::new(AtomicUsize::new(0));
    let inserted = Arc::new(AtomicUsize::new(0));
    let mut rt = Runtime::new(
        config(),
        VirtualApp {
            calls: calls.clone(),
            inserted: inserted.clone(),
        },
    )
    .unwrap();
    let initial = calls.load(Ordering::SeqCst);
    assert!(
        initial > 0 && initial <= 16,
        "initial window only: {initial}"
    );
    wheel(&mut rt, 20, 200, 2_000_000, 0);
    rt.flush().unwrap();
    let after_jump = calls.load(Ordering::SeqCst);
    assert!(
        after_jump - initial <= 16,
        "jump constructs one window, not the collection: +{}",
        after_jump - initial
    );
    let state = rt
        .widget_state::<VirtualListState>(&WidgetKey::new("virt", "list"))
        .unwrap();
    assert!(
        state.last_window().0 > 40_000,
        "window near jump: {:?}",
        state.last_window()
    );
    wheel(&mut rt, 20, 200, 100_000_000, 0);
    rt.flush().unwrap();
    let state = rt
        .widget_state::<VirtualListState>(&WidgetKey::new("virt", "list"))
        .unwrap();
    assert_eq!(
        state.last_window().1,
        100_000,
        "last item reachable at the end"
    );

    // Anchoring: five items inserted above the window shift offset.
    wheel(&mut rt, 20, 200, -3_998_000, 0);
    rt.flush().unwrap();
    let before = rt
        .widget_state::<VirtualListState>(&WidgetKey::new("virt", "list"))
        .unwrap()
        .clone();
    inserted.store(5, Ordering::SeqCst);
    rt.rebuild().unwrap();
    let after = rt
        .widget_state::<VirtualListState>(&WidgetKey::new("virt", "list"))
        .unwrap();
    assert_eq!(
        after.last_offset(),
        before.last_offset() + 200,
        "offset anchored"
    );
    assert_eq!(after.last_window().0, before.last_window().0 + 5);
}

#[test]
fn drag_and_wheel_publish_metrics_to_controller_observers() {
    let controller = ScrollController::new(ScrollId(1));
    let seen: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    {
        let seen = seen.clone();
        controller.observe_metrics(move |metrics| {
            seen.lock().unwrap().push(metrics.offset.1);
        });
    }
    let mut rt = Runtime::new(
        config(),
        VerticalApp {
            physics: ScrollPhysics::Clamping,
            controller: Some(controller.clone()),
        },
    )
    .unwrap();
    down(&mut rt, 1, 240, 400, 1_000_000);
    move_to(&mut rt, 1, 240, 360, 1_050_000);
    move_to(&mut rt, 1, 240, 300, 1_100_000);
    up(&mut rt, 1, 240, 300, 1_150_000);
    let after_drag = seen.lock().unwrap().clone();
    assert!(
        after_drag.last().copied().unwrap_or(0.0) > 0.0,
        "drag publishes observer metrics: {after_drag:?}"
    );
    let count_after_drag = after_drag.len();
    wheel(&mut rt, 240, 300, 120, 0);
    let after_wheel = seen.lock().unwrap().clone();
    assert!(
        after_wheel.len() > count_after_drag
            && after_wheel.last().copied().unwrap_or(0.0)
                > after_drag.last().copied().unwrap_or(0.0),
        "wheel publishes further metrics: {after_wheel:?}"
    );
}

#[test]
fn controller_commands_wake_the_host() {
    let wakes = Arc::new(AtomicUsize::new(0));
    let controller = ScrollController::new(ScrollId(1));
    let mut rt = Runtime::new(
        config(),
        VerticalApp {
            physics: ScrollPhysics::Clamping,
            controller: Some(controller.clone()),
        },
    )
    .unwrap();
    {
        let wakes = wakes.clone();
        rt.set_wake_callback(move || {
            wakes.fetch_add(1, Ordering::SeqCst);
        });
    }
    controller.jump_to_xy(0.0, 100.0);
    assert!(
        wakes.load(Ordering::SeqCst) >= 1,
        "enqueued command wakes the host so the drain can run"
    );
    rt.tick(Instant::now() + Duration::from_millis(20)).unwrap();
    assert_eq!(rt.scroll_metrics(ScrollId(1)).unwrap().offset.1, 100.0);
    // A rebuilt registration keeps the wake installed.
    rt.rebuild().unwrap();
    let before = wakes.load(Ordering::SeqCst);
    controller.jump_to_xy(0.0, 200.0);
    assert!(wakes.load(Ordering::SeqCst) > before);
}

#[test]
fn scrollbar_thumb_drag_drives_the_controller() {
    struct BarApp {
        controller: ScrollController,
    }
    impl Application for BarApp {
        fn build(&self, _: &MaterialTheme) -> View {
            Column::new().build()
        }

        fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
            Row::new()
                .child(
                    SizedBox::new().size(200, 640).child(
                        ScrollView::new(ScrollId(1))
                            .controller(self.controller.clone())
                            .child(tall_rows(60))
                            .build(ctx),
                    ),
                )
                .child(
                    ScrollBar::new(ScrollId(1))
                        .thumb_id(ButtonId(77))
                        .controller(self.controller.clone())
                        .build(ctx),
                )
                .build()
        }
    }
    let controller = ScrollController::new(ScrollId(1));
    let mut rt = Runtime::new(
        config(),
        BarApp {
            controller: controller.clone(),
        },
    )
    .unwrap();
    controller.jump_to_xy(0.0, 800.0);
    rt.tick(Instant::now() + Duration::from_millis(20)).unwrap();
    rt.rebuild().unwrap(); // refresh scrollbar thumb from new metrics
    // Find the thumb by scanning presses like other suites do.
    let mut point = None;
    'scan: for sy in 0..640 {
        for sx in 190..230 {
            rt.pointer_down(sx, sy);
            if rt.pressed_button() == Some(ButtonId(77)) {
                rt.pointer_cancel();
                point = Some((sx, sy));
                break 'scan;
            }
            rt.pointer_up(sx, sy);
        }
    }
    let (sx, sy) = point.expect("thumb hit area found");
    down(&mut rt, 1, sx, sy, 1_000_000);
    move_to(&mut rt, 1, sx, sy + 100, 1_050_000); // pan claims (start)
    move_to(&mut rt, 1, sx, sy + 200, 1_100_000); // update drives the jump
    up(&mut rt, 1, sx, sy + 200, 1_150_000);
    rt.tick(Instant::now() + Duration::from_millis(40)).unwrap();
    let offset = rt.scroll_metrics(ScrollId(1)).unwrap().offset.1;
    assert!(offset > 800.0, "thumb drag jumped further: {offset}");
}

/// KCP.01G follow-up (scroll discordance analysis): the
/// pre-fix gate covered only upward drags. Downward drags
/// (finger down, content up) must decrease the offset
/// symmetrically, and a single-move drag must apply its
/// full travel at claim time instead of discarding the
/// claiming move's delta.
#[test]
fn vertical_downward_drag_and_single_move_apply_full_travel() {
    let mut rt = vertical_app(ScrollPhysics::Clamping);
    // Finger up: offset grows by the full travel.
    down(&mut rt, 1, 240, 400, 1_000_000);
    move_to(&mut rt, 1, 240, 360, 1_200_000);
    move_to(&mut rt, 1, 240, 320, 1_400_000);
    move_to(&mut rt, 1, 240, 280, 1_600_000);
    up(&mut rt, 1, 240, 280, 1_800_000);
    let after_up = rt.scroll_metrics(ScrollId(1)).unwrap().offset.1;
    assert_eq!(after_up, 120.0, "full upward travel applies: {after_up}");

    // Finger down (slow steps, no fling): offset returns to 0.
    down(&mut rt, 1, 240, 280, 3_000_000);
    move_to(&mut rt, 1, 240, 320, 3_200_000);
    move_to(&mut rt, 1, 240, 360, 3_400_000);
    move_to(&mut rt, 1, 240, 400, 3_600_000);
    up(&mut rt, 1, 240, 400, 3_800_000);
    let after_down = rt.scroll_metrics(ScrollId(1)).unwrap().offset.1;
    assert_eq!(
        after_down, 0.0,
        "downward drag returns to top: {after_down}"
    );

    // Single huge MOVE (one event): the accumulated travel
    // applies at claim instead of being discarded.
    let mut rt = vertical_app(ScrollPhysics::Clamping);
    down(&mut rt, 1, 240, 580, 1_000_000);
    move_to(&mut rt, 1, 240, 340, 1_400_000);
    up(&mut rt, 1, 240, 340, 1_800_000);
    let jumped = rt.scroll_metrics(ScrollId(1)).unwrap().offset.1;
    assert_eq!(
        jumped, 240.0,
        "single-move drag applies full travel: {jumped}"
    );
}

/// Horizontal mirror of the downward-drag contract: a
/// rightward drag (finger right) decreases the x offset.
#[test]
fn horizontal_rightward_drag_decreases_offset() {
    let mut rt = Runtime::new(config(), HorizontalApp).unwrap();
    down(&mut rt, 1, 300, 100, 1_000_000);
    move_to(&mut rt, 1, 260, 100, 1_200_000);
    move_to(&mut rt, 1, 200, 100, 1_400_000);
    up(&mut rt, 1, 200, 100, 1_600_000);
    let after_left = rt.scroll_metrics(ScrollId(5)).unwrap().offset.0;
    assert!(after_left > 0.0, "leftward drag: {after_left}");

    down(&mut rt, 1, 200, 100, 3_000_000);
    move_to(&mut rt, 1, 240, 100, 3_200_000);
    move_to(&mut rt, 1, 300, 100, 3_400_000);
    up(&mut rt, 1, 300, 100, 3_600_000);
    let after_right = rt.scroll_metrics(ScrollId(5)).unwrap().offset.0;
    assert_eq!(
        after_right, 0.0,
        "rightward drag returns to start: {after_right}"
    );
}
