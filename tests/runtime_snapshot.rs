//! M09.4 runtime/memory snapshot: counts accuracy,
//! scope/region ownership, subscription and task
//! accounting, reclamation, privacy and lifecycle.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[path = "common/mod.rs"]
mod common;

use common::config;
use kairux::app::Application;
use kairux::material::MaterialTheme;
use kairux::runtime::{Runtime, TaskHub};
use kairux::widgets::{
    BuildContext, Button, Column, Navigator, RoutePreservation, Signal, Text, WidgetKey,
};
use kairux::{ButtonId, View};

struct CountApp {
    drop_half: Arc<AtomicBool>,
    inspect_on: Arc<AtomicBool>,
    cache_seen: Arc<Mutex<Vec<bool>>>,
    signals: Vec<Signal<u32>>,
}

impl Application for CountApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        self.cache_seen
            .lock()
            .unwrap()
            .push(ctx.runtime_snapshot().is_some());
        ctx.set_runtime_inspection_enabled(self.inspect_on.load(Ordering::SeqCst));
        for signal in &self.signals {
            let _ = ctx.observe(signal);
        }
        for i in 0..100 {
            let key = WidgetKey::new("bench-a", format!("k{i}"));
            let _ = ctx.state::<u32>(&key, || 0);
        }
        if !self.drop_half.load(Ordering::SeqCst) {
            for i in 0..50 {
                let key = WidgetKey::new("bench-b", format!("k{i}"));
                let _ = ctx.state::<u32>(&key, || 0);
            }
        }
        let ink = theme.colors.on_surface;
        let region_signals = self.signals.clone();
        let region = ctx.retained("count-region", move |ctx| {
            for signal in &region_signals {
                let _ = ctx.observe(signal);
            }
            for i in 0..10 {
                let key = WidgetKey::new("bench-region", format!("k{i}"));
                let _ = ctx.state::<u32>(&key, || 0);
            }
            Text::new("Region").color(ink).build()
        });
        Column::new()
            .spacing(4)
            .child(Text::new("Counts").color(theme.colors.on_surface))
            .child(region)
            .build()
    }
}

type CountFixture = (
    Runtime<CountApp>,
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    Arc<Mutex<Vec<bool>>>,
);

fn count_app() -> CountFixture {
    let drop_half = Arc::new(AtomicBool::new(false));
    let inspect_on = Arc::new(AtomicBool::new(false));
    let cache_seen = Arc::new(Mutex::new(Vec::new()));
    let signals = (0..3).map(|_| Signal::new(0u32)).collect();
    let runtime = Runtime::new(
        config(480, 800),
        CountApp {
            drop_half: drop_half.clone(),
            inspect_on: inspect_on.clone(),
            cache_seen: cache_seen.clone(),
            signals,
        },
    )
    .unwrap();
    (runtime, drop_half, inspect_on, cache_seen)
}

#[test]
fn runtime_snapshot_counts_scopes_regions_and_subscriptions() {
    let (mut runtime, drop_half, _inspect, _seen) = count_app();
    runtime.render().unwrap();
    let snap = runtime.runtime_snapshot();
    assert!(
        snap.state_entries >= 160,
        "100 + 50 + region claims: {}",
        snap.state_entries
    );
    let counts: Vec<usize> = snap.scopes.iter().map(|s| s.entries).collect();
    assert!(counts.contains(&100), "bench-a scope counted: {counts:?}");
    assert!(counts.contains(&50), "bench-b scope counted: {counts:?}");
    assert!(
        counts.contains(&10),
        "bench-region scope counted: {counts:?}"
    );
    assert!(
        snap.root_claimed_entries >= 150,
        "root claims: {}",
        snap.root_claimed_entries
    );
    assert!(
        snap.retained_regions
            .iter()
            .any(|region| region.claimed >= 10),
        "retained region claims visible: {:?}",
        snap.retained_regions
    );
    assert!(
        snap.subscriptions_total >= 5,
        "3 root + region observations: {}",
        snap.subscriptions_total
    );
    assert!(
        snap.subscriptions_regional >= 1,
        "regional subscriptions counted"
    );

    // Reclamation: drop bench-b claims; GC counter moves.
    let before = snap.gc_reclaimed_total;
    let entries_before = snap.state_entries;
    drop_half.store(true, Ordering::SeqCst);
    runtime.invalidate();
    runtime.flush().unwrap();
    let after = runtime.runtime_snapshot();
    assert!(
        after.state_entries < entries_before,
        "entries dropped after unclaim"
    );
    assert!(after.gc_reclaimed_total > before, "GC reclamation counted");
    assert!(
        after.scopes.iter().all(|scope| scope.entries != 50),
        "bench-b scope gone: {:?}",
        after.scopes
    );
}

#[test]
fn runtime_snapshot_privacy_and_lifecycle() {
    let (mut runtime, _drop, inspect_on, cache_seen) = count_app();
    runtime.render().unwrap();
    // Direct on-demand conversion works without any claim.
    let snap = runtime.runtime_snapshot();
    assert!(snap.state_entries > 0);
    let rendered = format!("{snap:?}");
    assert!(!rendered.contains("bench-a"), "scope strings never exposed");
    assert!(!rendered.contains("bench-b"), "scope strings never exposed");
    assert!(
        !rendered.contains("count-region"),
        "region keys never exposed"
    );

    // Build cache: off -> None; claim on -> next build still
    // None (converted at commit), following build sees it.
    inspect_on.store(true, Ordering::SeqCst);
    runtime.invalidate();
    runtime.flush().unwrap();
    runtime.invalidate();
    runtime.flush().unwrap();
    runtime.invalidate();
    runtime.flush().unwrap();
    let seen = cache_seen.lock().unwrap().clone();
    assert_eq!(
        seen.first(),
        Some(&false),
        "cache empty while disabled: {seen:?}"
    );
    assert_eq!(
        seen.last(),
        Some(&true),
        "cache populated after claim commits: {seen:?}"
    );

    // Conversion is read-only: pixels unchanged by taking one.
    let before = runtime.frame().pixels().to_vec();
    let _ = runtime.runtime_snapshot();
    runtime.render().unwrap();
    assert_eq!(runtime.frame().pixels(), before.as_slice());
}

struct TaskProbeApp {
    hub: Arc<Mutex<Option<Arc<TaskHub>>>>,
}

impl Application for TaskProbeApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, _ctx: &mut BuildContext) -> View {
        Text::new("Tasks").color(theme.colors.on_surface).build()
    }

    fn services(&self, registry: &mut kairux::runtime::ServiceRegistry) {
        if let Some(hub) = registry.get::<TaskHub>() {
            *self.hub.lock().unwrap() = Some(hub);
        }
    }
}

#[test]
fn task_hub_counts_are_observable_without_consuming() {
    let app = TaskProbeApp {
        hub: Arc::new(Mutex::new(None)),
    };
    let hub_slot = app.hub.clone();
    let mut runtime = Runtime::new(config(480, 800), app).unwrap();
    runtime.render().unwrap();
    let hub = hub_slot
        .lock()
        .unwrap()
        .clone()
        .expect("hub registered by the runtime");
    for _ in 0..3 {
        let _handle = hub.spawn(|_token| Ok::<u32, String>(7));
    }
    // Workers run in real time, whatever time the ticks are given, and
    // stop counting as running just after their completion is queued.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let snap = loop {
        let now = std::time::Instant::now();
        runtime.tick(now).unwrap();
        let snap = runtime.runtime_snapshot();
        if (snap.tasks_delivered >= 3 && snap.tasks_running == 0) || now >= deadline {
            break snap;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert!(
        snap.tasks_submitted >= 3,
        "submitted counted: {}",
        snap.tasks_submitted
    );
    assert_eq!(snap.tasks_delivered, 3, "all three delivered after ticks");
    assert_eq!(snap.tasks_pending_delivery, 0, "delivery queue drained");
    assert_eq!(snap.tasks_running, 0, "workers idle after completion");
}

#[derive(Clone, PartialEq)]
enum PreserveScreen {
    Home,
    Detail,
}

struct PreserveMiniState {
    nav: Navigator<PreserveScreen>,
}

struct PreserveMiniApp {
    preservation: RoutePreservation,
}

impl Application for PreserveMiniApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let skey = WidgetKey::new("preserve-mini", "state");
        let (current, entry, ids) = {
            let state = ctx.state::<PreserveMiniState>(&skey, || PreserveMiniState {
                nav: Navigator::new(PreserveScreen::Home),
            });
            (
                state.nav.current().clone(),
                state.nav.current_entry_id(),
                state.nav.entry_ids().to_vec(),
            )
        };
        self.preservation.prepare(ctx, entry, &ids);
        ctx.bind_button(ButtonId(10), skey.clone(), |s: &mut PreserveMiniState| {
            s.nav.push(PreserveScreen::Detail);
            true
        });
        ctx.bind_button(ButtonId(13), skey.clone(), |s: &mut PreserveMiniState| {
            s.nav.pop_to_root();
            true
        });
        let body = match current {
            PreserveScreen::Home => Text::new("HomeScreen").color(theme.colors.on_surface),
            PreserveScreen::Detail => Text::new("DetailScreen").color(theme.colors.on_surface),
        };
        Column::new()
            .spacing(4)
            .child(Button::new("Push").id(ButtonId(10)).build())
            .child(Button::new("To root").id(ButtonId(13)).build())
            .child(body.build())
            .build()
    }
}

fn click_button(runtime: &mut Runtime<PreserveMiniApp>, id: ButtonId) {
    let node = runtime
        .semantics_tree()
        .iter()
        .find(|n| n.button_id == Some(id))
        .expect("button node")
        .clone();
    let (x, y, w, h) = node.bounds;
    let (cx, cy) = ((x + w / 2.0) as usize, (y + h / 2.0) as usize);
    assert!(runtime.pointer_down(cx, cy));
    runtime.pointer_up(cx, cy);
    runtime.render().unwrap();
}

#[test]
fn preserved_route_entries_observe_bound_and_reclaim() {
    let mut runtime = Runtime::new(
        config(480, 800),
        PreserveMiniApp {
            preservation: RoutePreservation::new(1, Vec::new()),
        },
    )
    .unwrap();
    runtime.render().unwrap();
    assert_eq!(runtime.runtime_snapshot().preserved_route_entries, 0);
    for _ in 0..3 {
        click_button(&mut runtime, ButtonId(10));
    }
    // Bound 1: only the most recent offstage entry retains.
    assert_eq!(runtime.runtime_snapshot().preserved_route_entries, 1);
    click_button(&mut runtime, ButtonId(13));
    assert_eq!(
        runtime.runtime_snapshot().preserved_route_entries,
        0,
        "reclaimed at root"
    );
}
