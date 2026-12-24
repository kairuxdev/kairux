//! M05.2 gesture recognizers: double tap deferral, long-press
//! deadlines, drag/pan typed events with velocity, collective
//! pinch/rotation, GestureDetector in builders and in `ui!`.

#[path = "common/mod.rs"]
mod common;

use common::{center, touch::down, touch::move_to, touch::up};
use kairux::prelude::*;
use kairux::runtime::{Event, PointerId};
use kairux::widgets::{GestureDetector, GestureEvent};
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

type Log = Arc<Mutex<Vec<String>>>;

fn zone() -> View {
    SizedBox::new()
        .size(400, 300)
        .child(Text::new("Zone"))
        .build()
}

struct DetectorApp {
    log: Log,
    configure: fn(GestureDetector) -> GestureDetector,
}

impl Application for DetectorApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let log = self.log.clone();
        let tap = {
            let log = log.clone();
            move |_event: &GestureEvent| log.lock().unwrap().push("tap".into())
        };
        let double = {
            let log = log.clone();
            move |_event: &GestureEvent| log.lock().unwrap().push("double".into())
        };
        let long = {
            let log = log.clone();
            move |_event: &GestureEvent| log.lock().unwrap().push("long".into())
        };
        let detector = (self.configure)(
            GestureDetector::new()
                .key(WidgetKey::new("rec", "detector"))
                .on_tap(tap)
                .on_double_tap(double)
                .on_long_press(long),
        );
        Column::new()
            .child(detector.child(zone()).build(ctx))
            .build()
    }
}

fn app(configure: fn(GestureDetector) -> GestureDetector) -> (Runtime<DetectorApp>, Log) {
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let rt = Runtime::new(
        config(),
        DetectorApp {
            log: log.clone(),
            configure,
        },
    )
    .unwrap();
    (rt, log)
}

fn identity(d: GestureDetector) -> GestureDetector {
    d
}

#[test]
fn double_tap_defers_single_tap_then_fires_once() {
    let (mut rt, log) = app(identity);
    let (x, y) = center(&rt, "Zone");
    down(&mut rt, 1, x, y, 1_000_000);
    up(&mut rt, 1, x, y, 1_100_000);
    assert!(
        log.lock().unwrap().is_empty(),
        "single tap deferred: {log:?}"
    );
    down(&mut rt, 1, x, y, 1_200_000);
    up(&mut rt, 1, x, y, 1_250_000);
    assert_eq!(*log.lock().unwrap(), vec!["double".to_string()]);
    // A third tap starts a fresh cycle and expires into a single tap.
    down(&mut rt, 1, x, y, 1_300_000);
    up(&mut rt, 1, x, y, 1_350_000);
    rt.tick(Instant::now() + Duration::from_millis(400))
        .unwrap();
    assert_eq!(
        *log.lock().unwrap(),
        vec!["double".to_string(), "tap".to_string()]
    );
}

#[test]
fn deferred_single_tap_expires_via_tick_deadline() {
    let (mut rt, log) = app(identity);
    let (x, y) = center(&rt, "Zone");
    down(&mut rt, 1, x, y, 1_000_000);
    up(&mut rt, 1, x, y, 1_100_000);
    assert!(log.lock().unwrap().is_empty());
    let wait = rt.frame_wait(Instant::now()).expect("deadline advertised");
    assert!(wait <= Duration::from_millis(300), "wait {wait:?}");
    rt.tick(Instant::now() + Duration::from_millis(400))
        .unwrap();
    assert_eq!(*log.lock().unwrap(), vec!["tap".to_string()]);
    assert_eq!(
        rt.frame_wait(Instant::now()),
        None,
        "idle again after expiry"
    );
}

#[test]
fn tap_without_double_tap_has_no_latency() {
    fn configure(d: GestureDetector) -> GestureDetector {
        // Rebuild a detector with only on_tap by using the factory
        // app's default set minus double: handled below via a
        // dedicated app instead.
        d
    }
    let _ = configure;
    struct TapOnlyApp {
        log: Log,
    }
    impl Application for TapOnlyApp {
        fn build(&self, _: &MaterialTheme) -> View {
            Column::new().build()
        }
        fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
            let log = self.log.clone();
            GestureDetector::new()
                .key(WidgetKey::new("rec", "tap-only"))
                .on_tap(move |_event: &GestureEvent| log.lock().unwrap().push("tap".into()))
                .child(zone())
                .build(ctx)
        }
    }
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let mut rt = Runtime::new(config(), TapOnlyApp { log: log.clone() }).unwrap();
    let (x, y) = center(&rt, "Zone");
    down(&mut rt, 1, x, y, 1_000_000);
    up(&mut rt, 1, x, y, 1_100_000);
    assert_eq!(
        *log.lock().unwrap(),
        vec!["tap".to_string()],
        "fires on release"
    );
}

#[test]
fn second_tap_outside_tolerance_releases_deferred_single() {
    let (mut rt, log) = app(identity);
    let (x, y) = center(&rt, "Zone");
    down(&mut rt, 1, x, y, 1_000_000);
    up(&mut rt, 1, x, y, 1_100_000);
    down(&mut rt, 1, x + 100, y, 1_200_000);
    up(&mut rt, 1, x + 100, y, 1_250_000);
    assert_eq!(
        *log.lock().unwrap(),
        vec!["tap".to_string()],
        "first tap released"
    );
    rt.tick(Instant::now() + Duration::from_millis(400))
        .unwrap();
    assert_eq!(
        *log.lock().unwrap(),
        vec!["tap".to_string(), "tap".to_string()],
        "second tap expires as its own single"
    );
}

#[test]
fn long_press_fires_at_deadline_and_suppresses_tap() {
    let (mut rt, log) = app(identity);
    let (x, y) = center(&rt, "Zone");
    down(&mut rt, 1, x, y, 1_000_000);
    rt.tick(Instant::now() + Duration::from_millis(600))
        .unwrap();
    assert_eq!(*log.lock().unwrap(), vec!["long".to_string()]);
    up(&mut rt, 1, x, y, 1_700_000);
    assert_eq!(
        *log.lock().unwrap(),
        vec!["long".to_string()],
        "no tap after long press"
    );
}

#[test]
fn long_press_is_cancelled_by_movement_beyond_slop() {
    let (mut rt, log) = app(identity);
    let (x, y) = center(&rt, "Zone");
    down(&mut rt, 1, x, y, 1_000_000);
    move_to(&mut rt, 1, x + 60, y, 1_050_000);
    rt.tick(Instant::now() + Duration::from_millis(600))
        .unwrap();
    up(&mut rt, 1, x + 60, y, 1_100_000);
    assert!(
        log.lock().unwrap().is_empty(),
        "rejected long press and tap stay silent"
    );
}

type PanLog = Arc<Mutex<Vec<(String, (f32, f32), (f32, f32), (f32, f32))>>>;

struct PanApp {
    events: PanLog,
}

impl Application for PanApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let events = self.events.clone();
        let record = |label: &'static str| {
            let events = events.clone();
            move |event: &GestureEvent| {
                events.lock().unwrap().push((
                    label.to_string(),
                    event.position,
                    event.total_displacement,
                    event.velocity,
                ));
            }
        };
        GestureDetector::new()
            .key(WidgetKey::new("rec", "pan"))
            .on_pan_start(record("start"))
            .on_pan_update(record("update"))
            .on_pan_end(record("end"))
            .on_cancel(record("cancel"))
            .child(zone())
            .build(ctx)
    }
}

#[test]
fn pan_reports_start_update_end_with_velocity() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut rt = Runtime::new(
        config(),
        PanApp {
            events: events.clone(),
        },
    )
    .unwrap();
    let (x, y) = center(&rt, "Zone");
    down(&mut rt, 1, x, y, 1_000_000);
    move_to(&mut rt, 1, x + 30, y + 40, 1_050_000);
    move_to(&mut rt, 1, x + 90, y + 40, 1_150_000);
    up(&mut rt, 1, x + 90, y + 40, 1_200_000);
    let events = events.lock().unwrap();
    assert_eq!(events.len(), 3, "{events:?}");
    assert_eq!(events[0].0, "start");
    assert_eq!(events[0].2, (30.0, 40.0), "total displacement at start");
    assert_eq!(events[1].0, "update");
    assert_eq!(events[1].2, (90.0, 40.0));
    // Least-squares over (0,0),(50ms,+30/+40),(150ms,+90/+40):
    // x slope is 600 px/s for the collinear x samples.
    assert!(
        (550.0..=650.0).contains(&events[1].3.0),
        "velocity x estimate: {}",
        events[1].3.0
    );
    assert_eq!(events[2].0, "end");
}

#[test]
fn cancelled_pan_fires_cancel_not_end() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut rt = Runtime::new(
        config(),
        PanApp {
            events: events.clone(),
        },
    )
    .unwrap();
    let (x, y) = center(&rt, "Zone");
    down(&mut rt, 1, x, y, 1_000_000);
    move_to(&mut rt, 1, x + 40, y, 1_050_000);
    rt.dispatch(Event::PointerCancel {
        pointer: PointerId(1),
        time_us: 1_100_000,
    })
    .unwrap();
    let labels: Vec<String> = events
        .lock()
        .unwrap()
        .iter()
        .map(|event| event.0.clone())
        .collect();
    assert_eq!(labels, vec!["start".to_string(), "cancel".to_string()]);
}

struct TransformApp {
    events: Arc<Mutex<Vec<(String, f32, f32)>>>,
}

impl Application for TransformApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let events = self.events.clone();
        let record = |label: &'static str| {
            let events = events.clone();
            move |event: &GestureEvent| {
                events
                    .lock()
                    .unwrap()
                    .push((label.to_string(), event.scale, event.rotation));
            }
        };
        GestureDetector::new()
            .key(WidgetKey::new("rec", "transform"))
            .on_scale_start(record("scale-start"))
            .on_scale_update(record("scale-update"))
            .on_scale_end(record("scale-end"))
            .on_rotation_start(record("rotation-start"))
            .on_rotation_update(record("rotation-update"))
            .on_rotation_end(record("rotation-end"))
            .child(zone())
            .build(ctx)
    }
}

#[test]
fn pinch_and_rotation_cooperate_over_two_contacts() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut rt = Runtime::new(
        config(),
        TransformApp {
            events: events.clone(),
        },
    )
    .unwrap();
    let node = rt
        .semantics_tree()
        .iter()
        .find(|n| n.label.as_deref() == Some("Zone"))
        .unwrap()
        .clone();
    let (zx, zy, _zw, zh) = node.bounds;
    let (ax, ay) = (zx as usize + 100, (zy + zh / 2.0) as usize);
    let (bx, by) = (ax + 100, ay);
    down(&mut rt, 1, ax, ay, 1_000_000);
    down(&mut rt, 2, bx, by, 1_010_000);
    assert_eq!(rt.active_pointer_contacts(), 2);
    // Rotate contact 2 by +90 degrees around contact 1 (span stays 100).
    move_to(&mut rt, 2, ax, ay + 100, 1_050_000);
    // Then stretch the span, keeping the rotated direction.
    move_to(&mut rt, 2, ax, ay + 200, 1_100_000);
    up(&mut rt, 2, ax, ay + 200, 1_150_000);
    up(&mut rt, 1, ax, ay, 1_200_000);
    let events = events.lock().unwrap();
    let labels: Vec<&str> = events.iter().map(|e| e.0.as_str()).collect();
    assert_eq!(
        labels,
        vec![
            "scale-start",
            "rotation-start",
            "scale-update",
            "rotation-update",
            "scale-end",
            "rotation-end"
        ],
        "{events:?}"
    );
    let rotation_start = &events[1];
    assert!(
        (rotation_start.2 - std::f32::consts::FRAC_PI_2).abs() < 0.01,
        "quarter turn accumulated by the first move: {}",
        rotation_start.2
    );
    let scaled = &events[2];
    assert!((scaled.1 - 2.0).abs() < 0.01, "span doubled: {}", scaled.1);
    assert_eq!(rt.active_pointer_contacts(), 0);
}

#[test]
fn ui_macro_gesture_detector_compiles_and_fires() {
    struct UiApp {
        log: Log,
    }
    impl Application for UiApp {
        fn build(&self, _: &MaterialTheme) -> View {
            Column::new().build()
        }

        fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
            let log = self.log.clone();
            let taps = {
                let log = log.clone();
                move |_event: &GestureEvent| log.lock().unwrap().push("tap".into())
            };
            let pans = {
                let log = log.clone();
                move |_event: &GestureEvent| log.lock().unwrap().push("pan".into())
            };
            ui!(ctx;
                GestureDetector {
                    key: ctx.local_key("ui-detector"),
                    on_tap: taps,
                    on_pan_update: pans,
                    Container {
                        width: 300.0,
                        height: 200.0,
                        Text("Zone") {}
                    }
                }
            )
        }
    }
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let mut rt = Runtime::new(config(), UiApp { log: log.clone() }).unwrap();
    let (x, y) = center(&rt, "Zone");
    down(&mut rt, 1, x, y, 1_000_000);
    up(&mut rt, 1, x, y, 1_050_000);
    assert_eq!(*log.lock().unwrap(), vec!["tap".to_string()]);
    down(&mut rt, 1, x, y, 1_100_000);
    move_to(&mut rt, 1, x + 40, y, 1_150_000);
    move_to(&mut rt, 1, x + 80, y, 1_200_000);
    up(&mut rt, 1, x + 80, y, 1_250_000);
    assert_eq!(
        *log.lock().unwrap(),
        vec!["tap".to_string(), "pan".to_string()]
    );
}

struct RegionalDetectorApp {
    show: Signal<bool>,
    taps: Arc<AtomicUsize>,
    execs: Arc<AtomicUsize>,
}

impl Application for RegionalDetectorApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let body = if ctx.observe(&self.show) {
            let execs = self.execs.clone();
            let taps = self.taps.clone();
            ctx.retained("zone", move |ctx| {
                execs.fetch_add(1, Ordering::SeqCst);
                let count = ctx.signal(&ctx.local_key("count"), || 0u32);
                let seen = ctx.observe(&count);
                let taps_cb = taps.clone();
                GestureDetector::new()
                    .key(ctx.local_key("detector"))
                    .on_tap(move |_event| {
                        taps_cb.fetch_add(1, Ordering::SeqCst);
                        count.update(|n| *n += 1);
                    })
                    .child(
                        SizedBox::new()
                            .size(300, 150)
                            .child(Text::new(format!("Zone {seen}"))),
                    )
                    .build(ctx)
            })
        } else {
            Text::new("gone").build()
        };
        Column::new().child(body).build()
    }
}

#[test]
fn regional_detector_rebuilds_and_unregisters_with_its_boundary() {
    let show = Signal::new(true);
    let taps = Arc::new(AtomicUsize::new(0));
    let execs = Arc::new(AtomicUsize::new(0));
    let mut rt = Runtime::new(
        config(),
        RegionalDetectorApp {
            show: show.clone(),
            taps: taps.clone(),
            execs: execs.clone(),
        },
    )
    .unwrap();
    let (x, y) = center(&rt, "Zone 0");
    let roots = rt.root_build_executions();
    down(&mut rt, 1, x, y, 1_000_000);
    up(&mut rt, 1, x, y, 1_050_000);
    assert_eq!(taps.load(Ordering::SeqCst), 1);
    assert_eq!(
        rt.root_build_executions(),
        roots,
        "tap rebuilt regionally only"
    );
    assert_eq!(execs.load(Ordering::SeqCst), 2);
    rt.render().unwrap();
    center(&rt, "Zone 1");

    show.set(false);
    rt.flush().unwrap();
    rt.render().unwrap();
    down(&mut rt, 1, x, y, 1_100_000);
    up(&mut rt, 1, x, y, 1_150_000);
    assert_eq!(
        taps.load(Ordering::SeqCst),
        1,
        "removed detector stays silent"
    );

    show.set(true);
    rt.flush().unwrap();
    let (x, y) = center(&rt, "Zone 0");
    down(&mut rt, 1, x, y, 1_200_000);
    up(&mut rt, 1, x, y, 1_250_000);
    assert_eq!(
        taps.load(Ordering::SeqCst),
        2,
        "reinserted detector fires again"
    );
}
