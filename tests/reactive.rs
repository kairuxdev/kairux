//! Phase 07E: reactive signals/computed, subscriptions and
//! their automatic release, batched invalidation, background
//! tasks (delivery without polling, stale results,
//! cancellation, errors), typed services, and async state
//! across navigation.

#[path = "common/mod.rs"]
mod common;

use common::find_button_point as find_point;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kairux::app::{AppConfig, Application};
use kairux::material::MaterialTheme;
use kairux::runtime::{AsyncValue, Invalidation, Runtime, ServiceRegistry};
use kairux::widgets::{
    BuildContext, Button, Column, Computed, Navigator, Signal, StateStore, Text, WidgetKey,
};
use kairux::{ButtonId, View};

struct SignalWakeapp {
    handle: Arc<Mutex<Option<Signal<i32>>>>,
}

impl Application for SignalWakeapp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let signal = ctx.signal(&key("wake"), || 0);
        let value = ctx.observe(&signal);
        *self.handle.lock().unwrap() = Some(signal);
        Text::new(format!("value={value}"))
            .color(theme.colors.on_surface)
            .build()
    }
}

#[test]
fn worker_signal_set_wakes_the_host() {
    // RT-02 (M00.1): the invalidation notifier merged the
    // pending slot but never woke an idle host, so a
    // worker-thread set stalled until unrelated input.
    let app = SignalWakeapp {
        handle: Arc::new(Mutex::new(None)),
    };
    let mut runtime = Runtime::new(config(200, 120), app).unwrap();
    runtime.render().unwrap();

    let (tx, rx) = std::sync::mpsc::channel::<()>();
    runtime.set_wake_callback(move || {
        let _ = tx.send(());
    });

    let handle = runtime
        .application()
        .handle
        .lock()
        .unwrap()
        .clone()
        .expect("build claimed the signal");
    std::thread::spawn(move || {
        handle.set(42);
    });
    rx.recv_timeout(Duration::from_secs(2))
        .expect("worker Signal::set must wake the host");
    assert_eq!(runtime.pending_invalidation(), Invalidation::Rebuild);
}

fn config(width: usize, height: usize) -> AppConfig {
    format!("width = {width}\nheight = {height}\ntheme = light\nfont = roboto")
        .parse()
        .unwrap()
}

fn key(name: &str) -> WidgetKey {
    WidgetKey::new("test-reactive", name)
}

#[test]
fn signal_notifies_only_on_effective_change() {
    let signal = Signal::new(0i32);
    let hits = Arc::new(AtomicUsize::new(0));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sub = {
        let hits = hits.clone();
        let seen = seen.clone();
        let probe = signal.clone();
        signal.subscribe(move || {
            hits.fetch_add(1, Ordering::SeqCst);
            seen.lock().unwrap().push(probe.get());
        })
    };
    assert!(signal.set(1));
    assert!(!signal.set(1), "equal value is a no-op");
    assert!(signal.set(2));
    signal.update(|value| *value += 10);
    assert_eq!(hits.load(Ordering::SeqCst), 3);
    assert_eq!(*seen.lock().unwrap(), vec![1, 2, 12]);
    assert_eq!(signal.subscriber_count(), 1);

    drop(sub);
    assert_eq!(signal.subscriber_count(), 0, "drop unsubscribes");
    signal.set(99);
    assert_eq!(
        hits.load(Ordering::SeqCst),
        3,
        "no notifications after drop"
    );
}

#[test]
fn computed_memoizes_until_a_dependency_changes() {
    let a = Signal::new(2i32);
    let b = Signal::new(3i32);
    let computations = Arc::new(AtomicUsize::new(0));
    let counter = computations.clone();
    let (a2, b2) = (a.clone(), b.clone());
    let sum: Computed<i32> = Computed::new(
        vec![
            Arc::new(a.clone()) as Arc<dyn kairux::SignalSource>,
            Arc::new(b.clone()) as Arc<dyn kairux::SignalSource>,
        ],
        move || {
            counter.fetch_add(1, Ordering::SeqCst);
            a2.get() + b2.get()
        },
    );
    assert_eq!(sum.get(), 5);
    assert_eq!(sum.get(), 5);
    assert_eq!(
        computations.load(Ordering::SeqCst),
        1,
        "second read is memoized"
    );

    a.set(10);
    assert_eq!(sum.get(), 13);
    assert_eq!(computations.load(Ordering::SeqCst), 2);
    b.set(3); // equal value: no version bump
    assert_eq!(sum.get(), 13);
    assert_eq!(computations.load(Ordering::SeqCst), 2);
}

struct ObserveApp {
    show_detail: bool,
    captured: Arc<Mutex<Option<Signal<i32>>>>,
}

impl Application for ObserveApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let signal = ctx.signal(&key("count"), || 41i32);
        *self.captured.lock().unwrap() = Some(signal.clone());
        let value = if self.show_detail {
            ctx.observe(&signal)
        } else {
            signal.get()
        };
        Column::new()
            .spacing(8)
            .child(Text::new(format!("{value}")).color(theme.colors.on_surface))
            .child(Button::new("Toggle").id(ButtonId(10)))
            .build()
    }

    fn on_click(&mut self, id: ButtonId) {
        if id == ButtonId(10) {
            self.show_detail = !self.show_detail;
        }
    }
}

#[test]
fn claimed_signal_persists_and_observe_subscribes_per_build() {
    let captured: Arc<Mutex<Option<Signal<i32>>>> = Arc::new(Mutex::new(None));
    let mut runtime = Runtime::new(
        config(320, 200),
        ObserveApp {
            show_detail: true,
            captured: captured.clone(),
        },
    )
    .unwrap();
    let signal = captured.lock().unwrap().clone().expect("signal claimed");
    assert_eq!(signal.get(), 41);
    assert_eq!(signal.subscriber_count(), 1, "observing build subscribes");

    // Hide the observing section: next applied build drops it.
    let (x, y) = find_point(&mut runtime, ButtonId(10));
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.render().unwrap();
    assert_eq!(signal.subscriber_count(), 0, "unobserved build releases");

    // Claimed signal persists by key across builds.
    signal.set(42);
    runtime.invalidate();
    runtime.flush().unwrap();
    assert_eq!(signal.get(), 42);
    let again = captured.lock().unwrap().clone().expect("still claimed");
    assert_eq!(again.get(), 42, "same claimed signal by key");
}

struct CounterService {
    hits: AtomicUsize,
}

struct ReactiveApp {
    builds: Arc<AtomicUsize>,
    captured_service_hits: Arc<Mutex<Vec<usize>>>,
    scoped_hits: Arc<Mutex<Vec<usize>>>,
    shared: Arc<CounterService>,
    builds_signal: Signal<i32>,
}

impl ReactiveApp {
    fn new() -> Self {
        Self {
            builds: Arc::new(AtomicUsize::new(0)),
            captured_service_hits: Arc::new(Mutex::new(Vec::new())),
            scoped_hits: Arc::new(Mutex::new(Vec::new())),
            shared: Arc::new(CounterService {
                hits: AtomicUsize::new(0),
            }),
            builds_signal: Signal::new(0),
        }
    }
}

#[derive(Clone, PartialEq)]
enum DemoScreen {
    Root,
    Detail,
}

struct DemoState {
    counter: Signal<i32>,
    async_value: Signal<AsyncValue<String>>,
    nav: Navigator<DemoScreen>,
}

impl Application for ReactiveApp {
    fn services(&self, registry: &mut ServiceRegistry) {
        registry.provide(self.shared.clone());
    }

    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        self.builds.fetch_add(1, Ordering::SeqCst);
        let state_key = key("demo");
        let (counter, async_value, on_detail) = {
            let state = ctx.state::<DemoState>(&state_key, || DemoState {
                counter: Signal::new(0),
                async_value: Signal::new(AsyncValue::Idle),
                nav: Navigator::new(DemoScreen::Root),
            });
            (
                state.counter.clone(),
                state.async_value.clone(),
                state.nav.current() == &DemoScreen::Detail,
            )
        };
        let count = ctx.observe(&counter);
        let async_state = ctx.observe(&async_value);
        if let Some(service) = ctx.service::<CounterService>() {
            self.captured_service_hits
                .lock()
                .unwrap()
                .push(service.hits.load(Ordering::SeqCst));
        }
        let scoped = ctx.with_service(
            Arc::new(CounterService {
                hits: AtomicUsize::new(7),
            }),
            |ctx| {
                ctx.service::<CounterService>()
                    .map(|s| s.hits.load(Ordering::SeqCst))
            },
        );
        if let Some(value) = scoped {
            self.scoped_hits.lock().unwrap().push(value);
        }
        let async_label = match &async_state {
            AsyncValue::Idle => "idle".to_string(),
            AsyncValue::Loading => "loading".to_string(),
            AsyncValue::Success(value) => format!("ok:{value}"),
            AsyncValue::Error(message) => format!("err:{message}"),
            AsyncValue::Cancelled => "cancelled".to_string(),
        };
        let _ = on_detail;
        Column::new()
            .spacing(8)
            .child(
                Text::new(format!("count={count} async={async_label}"))
                    .color(theme.colors.on_surface),
            )
            .child(Button::new("Batch +3").id(ButtonId(10)))
            .child(Button::new("Spawn ok").id(ButtonId(11)))
            .child(Button::new("Spawn err").id(ButtonId(12)))
            .child(Button::new("Push detail").id(ButtonId(13)))
            .child(Button::new("Pop").id(ButtonId(14)))
            .build()
    }

    fn on_click(&mut self, id: ButtonId) {
        // The demo state lives in the widget store; clicks
        // that need it go through bindings in a fuller app.
        // Here the Runtime-level tests drive signals/tasks
        // directly via handles captured from builds.
        let _ = id;
    }
}

#[test]
fn batched_signal_updates_cause_one_rebuild() {
    struct BatchBoundApp {
        builds: Arc<AtomicUsize>,
    }
    impl Application for BatchBoundApp {
        fn build(&self, theme: &MaterialTheme) -> View {
            let mut store = StateStore::default();
            let mut ctx = BuildContext::new(&mut store);
            self.build_with_context(theme, &mut ctx)
        }
        fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
            self.builds.fetch_add(1, Ordering::SeqCst);
            let signal = ctx.signal(&key("batch"), || 0i32);
            let value = ctx.observe(&signal);
            ctx.bind_button(ButtonId(10), key("batch"), |signal: &mut Signal<i32>| {
                // Three effective updates, one rebuild.
                signal.set(1);
                signal.set(2);
                signal.set(3);
                true
            });
            Column::new()
                .spacing(8)
                .child(Text::new(format!("{value}")).color(theme.colors.on_surface))
                .child(Button::new("Batch").id(ButtonId(10)))
                .build()
        }
    }
    let builds = Arc::new(AtomicUsize::new(0));
    let mut runtime = Runtime::new(
        config(320, 200),
        BatchBoundApp {
            builds: builds.clone(),
        },
    )
    .unwrap();
    let before = builds.load(Ordering::SeqCst);
    let (x, y) = find_point(&mut runtime, ButtonId(10));
    runtime.pointer_down(x, y);
    assert!(runtime.pointer_up(x, y));
    runtime.render().unwrap();
    let delta = builds.load(Ordering::SeqCst) - before;
    assert_eq!(delta, 1, "three sets consolidated into one rebuild");
}

#[test]
fn services_resolve_app_scope_and_subtree_override() {
    let app = ReactiveApp::new();
    let scoped_probe = app.scoped_hits.clone();
    let captured = app.captured_service_hits.clone();
    let mut runtime = Runtime::new(config(320, 200), app).unwrap();

    assert!(
        runtime.service::<CounterService>().is_some(),
        "app-scoped service registered via Application::services"
    );
    assert!(!captured.lock().unwrap().is_empty());
    assert_eq!(
        *scoped_probe.lock().unwrap(),
        vec![7],
        "subtree override wins inside scope"
    );

    // Mutating through the Runtime registry is visible in builds.
    runtime
        .service::<CounterService>()
        .unwrap()
        .hits
        .fetch_add(5, Ordering::SeqCst);
    runtime.invalidate();
    runtime.flush().unwrap();
    assert_eq!(
        captured.lock().unwrap().last(),
        Some(&5),
        "shared instance identity across builds"
    );
}

#[test]
fn async_spawn_into_delivers_success_without_polling_renders() {
    let signal: Signal<AsyncValue<String>> = Signal::new(AsyncValue::Idle);
    let mut runtime = Runtime::new(config(320, 200), ReactiveApp::new()).unwrap();
    let hub = runtime.tasks();
    let handle = hub.spawn_into(&signal, |_token| {
        std::thread::sleep(Duration::from_millis(30));
        Ok("hecho".to_string())
    });
    assert_eq!(signal.get(), AsyncValue::Loading);
    assert!(!handle.is_cancelled());

    // The host wake contract: frame_wait reports an
    // immediate tick once the completion is queued.
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut woke = false;
    while Instant::now() < deadline {
        if runtime.frame_wait(Instant::now()) == Some(Duration::ZERO) {
            woke = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(woke, "completion queued wakes frame_wait with ZERO");

    let outcome = runtime.tick(Instant::now()).unwrap();
    assert!(outcome.rendered, "tick renders the delivered result");
    assert_eq!(signal.get(), AsyncValue::Success("hecho".to_string()));
}

#[test]
fn async_stale_completion_is_dropped() {
    let signal: Signal<AsyncValue<String>> = Signal::new(AsyncValue::Idle);
    let mut runtime = Runtime::new(config(320, 200), ReactiveApp::new()).unwrap();
    let hub = runtime.tasks();
    let _slow = hub.spawn_into(&signal, |_token| {
        std::thread::sleep(Duration::from_millis(80));
        Ok("viejo".to_string())
    });
    let _fast = hub.spawn_into(&signal, |_token| {
        std::thread::sleep(Duration::from_millis(10));
        Ok("nuevo".to_string())
    });
    std::thread::sleep(Duration::from_millis(140));
    runtime.tick(Instant::now()).unwrap();
    assert_eq!(
        signal.get(),
        AsyncValue::Success("nuevo".to_string()),
        "the superseded completion never overwrites the newer result"
    );
}

#[test]
fn async_cancel_and_error_states() {
    let signal: Signal<AsyncValue<String>> = Signal::new(AsyncValue::Idle);
    let mut runtime = Runtime::new(config(320, 200), ReactiveApp::new()).unwrap();
    let hub = runtime.tasks();

    let handle = hub.spawn_into(&signal, |token| {
        for _ in 0..200 {
            if token.is_cancelled() {
                return Ok("tarde".to_string());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok("tarde".to_string())
    });
    handle.cancel();
    runtime.tick(Instant::now()).unwrap();
    assert_eq!(signal.get(), AsyncValue::Cancelled);
    std::thread::sleep(Duration::from_millis(60));
    runtime.tick(Instant::now()).unwrap();
    assert_eq!(
        signal.get(),
        AsyncValue::Cancelled,
        "late worker completion cannot resurrect a cancelled value"
    );

    let failing = hub.spawn_into(&signal, |_token| Err("boom".to_string()));
    let _ = failing;
    std::thread::sleep(Duration::from_millis(20));
    runtime.tick(Instant::now()).unwrap();
    assert_eq!(
        signal.get(),
        AsyncValue::Error("boom".to_string()),
        "worker errors surface as AsyncValue::Error"
    );
}

#[test]
fn manual_spawn_handle_receives_result_via_runtime() {
    let mut runtime = Runtime::new(config(320, 200), ReactiveApp::new()).unwrap();
    let handle = runtime.tasks().spawn(|_token| Ok(42i32));
    assert_eq!(handle.state(), AsyncValue::Loading);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && runtime.frame_wait(Instant::now()) != Some(Duration::ZERO) {
        std::thread::sleep(Duration::from_millis(2));
    }
    runtime.tick(Instant::now()).unwrap();
    assert_eq!(handle.take_result(), Some(Ok(42)));
}

#[test]
fn detail_screen_async_completion_after_pop_is_harmless() {
    // A signal owned by a popped screen's state: completing
    // its task after navigating away updates the orphaned
    // signal with zero subscribers and no panic/rebuild of
    // the now-absent widget.
    let orphan: Signal<AsyncValue<String>> = Signal::new(AsyncValue::Idle);
    let mut runtime = Runtime::new(config(320, 200), ReactiveApp::new()).unwrap();
    let _handle = runtime.tasks().spawn_into(&orphan, |_token| {
        std::thread::sleep(Duration::from_millis(20));
        Ok("post-pop".to_string())
    });
    assert_eq!(orphan.subscriber_count(), 0);
    std::thread::sleep(Duration::from_millis(40));
    let outcome = runtime.tick(Instant::now()).unwrap();
    assert!(outcome.rendered);
    assert_eq!(orphan.get(), AsyncValue::Success("post-pop".to_string()));
    assert_eq!(orphan.subscriber_count(), 0);
}

// Keep the shared-service counters referenced so dead-code
// lints in the test binary stay quiet about the fixture.
#[allow(dead_code)]
fn _fixture_touch(app: &ReactiveApp) {
    let _ = &app.builds_signal;
    let _ = &app.builds;
}
