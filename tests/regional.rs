//! M04.3: granular component rebuilding contract tests. Execution
//! counters (application closures and runtime metrics) prove which
//! factories actually ran; labels alone never count as evidence.

#[path = "common/mod.rs"]
mod common;

use common::{node, node_prefix};
use kairux::prelude::*;
use kairux::{SemanticsAction, SemanticsNode};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
};

fn runtime<A: Application>(app: A) -> Runtime<A> {
    common::runtime(app, 640, 900)
}

fn activate<A: Application>(rt: &mut Runtime<A>, node: &SemanticsNode) {
    assert!(rt.perform_semantics_action(node.id, SemanticsAction::Activate));
    rt.flush().unwrap();
}

fn click_label<A: Application>(rt: &mut Runtime<A>, label: &str) {
    let target = node(rt, label);
    activate(rt, &target);
}

fn click_prefix<A: Application>(rt: &mut Runtime<A>, prefix: &str) {
    let target = node_prefix(rt, prefix);
    activate(rt, &target);
}

fn exec() -> Arc<AtomicUsize> {
    Arc::new(AtomicUsize::new(0))
}

fn count(counter: &Arc<AtomicUsize>) -> usize {
    counter.load(Ordering::SeqCst)
}

struct IndependentApp {
    amber_exec: Arc<AtomicUsize>,
    blue_exec: Arc<AtomicUsize>,
}

fn counter_factory(
    execs: Arc<AtomicUsize>,
    name: &'static str,
    step: u32,
) -> impl Fn(&mut BuildContext) -> View + Send + Sync + 'static {
    move |ctx| {
        execs.fetch_add(1, Ordering::SeqCst);
        let value = ctx.signal(&ctx.local_key("count"), || 0u32);
        let current = ctx.observe(&value);
        let label = format!("{name}: {current}");
        ui!(ctx; Button(label) {
            on_click: move || value.update(|n| *n += step)
        })
    }
}

impl Application for IndependentApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let amber = ctx.retained(
            "amber",
            counter_factory(self.amber_exec.clone(), "Amber", 1),
        );
        let blue = ctx.retained("blue", counter_factory(self.blue_exec.clone(), "Blue", 2));
        Column::new().child(amber).child(blue).build()
    }
}

#[test]
fn independent_counters_rebuild_without_root_or_sibling() {
    let (amber_exec, blue_exec) = (exec(), exec());
    let mut rt = runtime(IndependentApp {
        amber_exec: amber_exec.clone(),
        blue_exec: blue_exec.clone(),
    });
    assert_eq!(rt.root_build_executions(), 1);
    assert_eq!((count(&amber_exec), count(&blue_exec)), (1, 1));
    let blue_before = node(&rt, "Blue: 0");

    click_label(&mut rt, "Amber: 0");
    assert_eq!(rt.root_build_executions(), 1, "root must not execute");
    assert_eq!(rt.regional_build_executions(), 1);
    assert_eq!((count(&amber_exec), count(&blue_exec)), (2, 1));
    node(&rt, "Amber: 1");
    assert_eq!(node(&rt, "Blue: 0").label, blue_before.label);

    let amber_id = node(&rt, "Amber: 1").button_id;
    click_label(&mut rt, "Blue: 0");
    assert_eq!(rt.root_build_executions(), 1);
    assert_eq!((count(&amber_exec), count(&blue_exec)), (2, 2));
    node(&rt, "Blue: 2");
    assert_eq!(
        node(&rt, "Amber: 1").button_id,
        amber_id,
        "managed identity is stable"
    );
    assert_eq!(
        rt.widget_state::<Signal<u32>>(&WidgetKey::root("amber").child("count"))
            .unwrap()
            .get(),
        1
    );
}

struct SharedApp {
    amber_exec: Arc<AtomicUsize>,
    blue_exec: Arc<AtomicUsize>,
    shared: Signal<u32>,
}

impl Application for SharedApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let make = |name: &'static str, execs: Arc<AtomicUsize>, shared: Signal<u32>| {
            move |ctx: &mut BuildContext| {
                execs.fetch_add(1, Ordering::SeqCst);
                let value = ctx.signal(&ctx.local_key("count"), || 0u32);
                let current = ctx.observe(&value);
                let shared_now = ctx.observe(&shared);
                let label = format!("{name}: {current} shared {shared_now}");
                let shared_click = shared.clone();
                ui!(ctx; Button(label) {
                    on_click: move || {
                        value.update(|n| *n += 1);
                        shared_click.update(|n| *n += 1);
                    }
                })
            }
        };
        let amber = ctx.retained(
            "amber",
            make("Amber", self.amber_exec.clone(), self.shared.clone()),
        );
        let blue = ctx.retained(
            "blue",
            make("Blue", self.blue_exec.clone(), self.shared.clone()),
        );
        Column::new().child(amber).child(blue).build()
    }
}

#[test]
fn shared_signal_rebuilds_only_subscribed_boundaries() {
    let (amber_exec, blue_exec) = (exec(), exec());
    let mut rt = runtime(SharedApp {
        amber_exec: amber_exec.clone(),
        blue_exec: blue_exec.clone(),
        shared: Signal::new(0),
    });
    click_prefix(&mut rt, "Amber:");
    assert_eq!(rt.root_build_executions(), 1);
    assert_eq!((count(&amber_exec), count(&blue_exec)), (2, 2));
    assert_eq!(rt.regional_build_executions(), 2);
    node(&rt, "Amber: 1 shared 1");
    node(&rt, "Blue: 0 shared 1");
}

struct NestedApp {
    parent_exec: Arc<AtomicUsize>,
    child_exec: Arc<AtomicUsize>,
    shared: Signal<u32>,
    own: Signal<u32>,
}

impl Application for NestedApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let parent_exec = self.parent_exec.clone();
        let child_exec = self.child_exec.clone();
        let shared_parent = self.shared.clone();
        let shared_child = self.shared.clone();
        let own = self.own.clone();
        let parent = ctx.retained("parent", move |ctx| {
            parent_exec.fetch_add(1, Ordering::SeqCst);
            let shared_now = ctx.observe(&shared_parent);
            let child_exec = child_exec.clone();
            let own = own.clone();
            let shared_child = shared_child.clone();
            let child = ctx.retained("child", move |ctx| {
                child_exec.fetch_add(1, Ordering::SeqCst);
                let own_now = ctx.observe(&own);
                let shared_now = ctx.observe(&shared_child);
                Text::new(format!("Child own {own_now} shared {shared_now}")).build()
            });
            Column::new()
                .child(Text::new(format!("Parent shared {shared_now}")))
                .child(child)
                .build()
        });
        Column::new().child(parent).build()
    }
}

#[test]
fn nested_boundaries_deduplicate_and_rebuild_independently() {
    let (parent_exec, child_exec) = (exec(), exec());
    let shared = Signal::new(0u32);
    let own = Signal::new(0u32);
    let mut rt = runtime(NestedApp {
        parent_exec: parent_exec.clone(),
        child_exec: child_exec.clone(),
        shared: shared.clone(),
        own: own.clone(),
    });
    own.set(3);
    rt.flush().unwrap();
    assert_eq!((count(&parent_exec), count(&child_exec)), (1, 2));
    assert_eq!(rt.root_build_executions(), 1);
    node(&rt, "Child own 3 shared 0");

    let invalidated_before = rt.regional_build_executions();
    shared.set(9);
    rt.flush().unwrap();
    assert_eq!((count(&parent_exec), count(&child_exec)), (2, 3));
    assert_eq!(rt.root_build_executions(), 1);
    assert_eq!(
        rt.regional_build_executions() - invalidated_before,
        1,
        "ancestor absorbs the descendant request"
    );
    node(&rt, "Parent shared 9");
    node(&rt, "Child own 3 shared 9");
}

struct RollbackApp {
    mode: Arc<AtomicU32>,
    execs: Arc<AtomicUsize>,
}

#[test]
fn failed_regional_build_preserves_applied_region_and_binding() {
    let mode = Arc::new(AtomicU32::new(0));
    let execs = exec();
    let mut rt = runtime(RollbackApp {
        mode: mode.clone(),
        execs: execs.clone(),
    });
    let count_key = WidgetKey::root("region").child("count");
    let signal = rt.widget_state::<Signal<u32>>(&count_key).unwrap().clone();
    mode.store(1, Ordering::SeqCst);
    signal.set(10);
    assert!(rt.flush().is_err(), "duplicate claim must surface");
    assert_eq!(
        rt.root_build_executions(),
        2,
        "regional attempt fell back to root"
    );
    node(&rt, "Region: 0");
    let dup_key = WidgetKey::root("region").child("dup");
    assert!(rt.widget_state::<u32>(&dup_key).is_none());

    mode.store(0, Ordering::SeqCst);
    click_label(&mut rt, "Region: 0");
    node(&rt, "Region: 11");
    assert_eq!(rt.root_build_executions(), 2, "recovery is regional");
    assert_eq!(
        count(&execs),
        4,
        "initial, regional attempt, root attempt, recovery"
    );
}

impl Application for RollbackApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let execs = self.execs.clone();
        let mode = self.mode.clone();
        let region = ctx.retained("region", move |ctx| {
            execs.fetch_add(1, Ordering::SeqCst);
            let value = ctx.signal(&ctx.local_key("count"), || 0u32);
            let current = ctx.observe(&value);
            if mode.load(Ordering::SeqCst) == 1 {
                let dup = ctx.local_key("dup");
                ctx.state::<u32>(&dup, || 0);
                ctx.state::<u32>(&dup, || 0);
            }
            let label = format!("Region: {current}");
            ui!(ctx; Button(label) {
                on_click: move || value.update(|n| *n += 1)
            })
        });
        Column::new().child(region).build()
    }
}

struct RootDependencyApp {
    ext: Signal<u32>,
    region_exec: Arc<AtomicUsize>,
}

impl Application for RootDependencyApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let root_now = ctx.observe(&self.ext);
        let execs = self.region_exec.clone();
        let ext = self.ext.clone();
        let region = ctx.retained("region", move |ctx| {
            execs.fetch_add(1, Ordering::SeqCst);
            let now = ctx.observe(&ext);
            let label = format!("Region: {now}");
            let ext_click = ext.clone();
            ui!(ctx; Button(label) {
                on_click: move || ext_click.update(|n| *n += 1)
            })
        });
        Column::new()
            .child(Text::new(format!("Root: {root_now}")))
            .child(region)
            .build()
    }
}

#[test]
fn root_owned_dependency_falls_back_with_recorded_reason() {
    let region_exec = exec();
    let ext = Signal::new(0u32);
    let mut rt = runtime(RootDependencyApp {
        ext: ext.clone(),
        region_exec: region_exec.clone(),
    });
    ext.set(5);
    rt.flush().unwrap();
    assert_eq!(rt.root_build_executions(), 2);
    assert_eq!(rt.regional_build_executions(), 0);
    assert_eq!(rt.root_fallback_count(), 1);
    assert_eq!(rt.last_root_fallback_reason(), Some("root-dependency"));
    node(&rt, "Region: 5");
    assert_eq!(
        count(&region_exec),
        2,
        "factory reran inside the root build"
    );
}

struct StructuralApp {
    show: Signal<bool>,
    blue_exec: Arc<AtomicUsize>,
}

impl Application for StructuralApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let show = ctx.observe(&self.show);
        let body = if show {
            let execs = self.blue_exec.clone();
            ctx.retained("blue", move |ctx| {
                execs.fetch_add(1, Ordering::SeqCst);
                let value = ctx.signal(&ctx.local_key("count"), || 0u32);
                let current = ctx.observe(&value);
                let label = format!("Blue: {current}");
                ui!(ctx; Button(label) {
                    on_click: move || value.update(|n| *n += 1)
                })
            })
        } else {
            Text::new("Blue removed").build()
        };
        Column::new().child(body).build()
    }
}

#[test]
fn removal_releases_regional_registrations_and_reinsertion_resets() {
    let blue_exec = exec();
    let show = Signal::new(true);
    let mut rt = runtime(StructuralApp {
        show: show.clone(),
        blue_exec: blue_exec.clone(),
    });
    click_label(&mut rt, "Blue: 0");
    click_label(&mut rt, "Blue: 1");
    let count_key = WidgetKey::root("blue").child("count");
    let orphan = rt.widget_state::<Signal<u32>>(&count_key).unwrap().clone();
    assert_eq!(rt.retained_factory_count(), 1);
    assert!(rt.regional_subscription_count() > 0);

    show.set(false);
    rt.flush().unwrap();
    node(&rt, "Blue removed");
    assert!(rt.widget_state::<Signal<u32>>(&count_key).is_none());
    assert_eq!(rt.retained_factory_count(), 0);
    assert_eq!(rt.regional_subscription_count(), 0);
    orphan.set(99);
    assert_eq!(
        rt.pending_invalidation(),
        kairux::runtime::Invalidation::None,
        "removed boundary must not schedule work"
    );

    show.set(true);
    rt.flush().unwrap();
    node(&rt, "Blue: 0");
}

struct SvcClient(usize);

fn region_with_context(ctx: &mut BuildContext, prop: u32) -> View {
    ctx.retained("region", move |ctx| {
        let value = ctx.signal(&ctx.local_key("count"), || 0u32);
        let current = ctx.observe(&value);
        let primary = ctx.theme().colors.primary;
        let service = ctx.service::<SvcClient>().map(|client| client.0);
        let label = format!(
            "Region p{prop} c{current} rgb{}-{}-{} svc{}",
            primary.0,
            primary.1,
            primary.2,
            service.map_or_else(|| "none".to_string(), |v| v.to_string())
        );
        ui!(ctx; Button(label) {
            on_click: move || value.update(|n| *n += 1)
        })
    })
}

struct ContextApp {
    prop: Signal<u32>,
    theme_on: Signal<bool>,
    service_on: Signal<bool>,
    client: Arc<SvcClient>,
}

impl Application for ContextApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let prop = ctx.observe(&self.prop);
        let theme_on = ctx.observe(&self.theme_on);
        let service_on = ctx.observe(&self.service_on);
        let theme = if theme_on {
            MaterialTheme::dark()
        } else {
            MaterialTheme::light()
        };
        let client = self.client.clone();
        let region = ctx.with_theme(theme, |ctx| {
            if service_on {
                ctx.with_service(client, |ctx| region_with_context(ctx, prop))
            } else {
                region_with_context(ctx, prop)
            }
        });
        Column::new().child(region).build()
    }
}

fn rgb_label(theme: &MaterialTheme) -> String {
    let primary = theme.colors.primary;
    format!("rgb{}-{}-{}", primary.0, primary.1, primary.2)
}

#[test]
fn parent_properties_theme_and_services_stay_correct_regionally() {
    let prop = Signal::new(0u32);
    let theme_on = Signal::new(false);
    let service_on = Signal::new(true);
    let mut rt = runtime(ContextApp {
        prop: prop.clone(),
        theme_on: theme_on.clone(),
        service_on: service_on.clone(),
        client: Arc::new(SvcClient(42)),
    });
    let light = rgb_label(&MaterialTheme::light());
    let dark = rgb_label(&MaterialTheme::dark());
    node_prefix(&rt, &format!("Region p0 c0 {light} svc42"));

    click_prefix(&mut rt, "Region ");
    assert_eq!(rt.root_build_executions(), 1);
    node_prefix(&rt, &format!("Region p0 c1 {light} svc42"));

    prop.set(7);
    rt.flush().unwrap();
    assert_eq!(rt.root_build_executions(), 2);
    node_prefix(&rt, &format!("Region p7 c1 {light} svc42"));

    theme_on.set(true);
    rt.flush().unwrap();
    node_prefix(&rt, &format!("Region p7 c1 {dark} svc42"));

    let roots = rt.root_build_executions();
    click_prefix(&mut rt, "Region ");
    assert_eq!(rt.root_build_executions(), roots);
    node_prefix(&rt, &format!("Region p7 c2 {dark} svc42"));

    service_on.set(false);
    rt.flush().unwrap();
    node_prefix(&rt, &format!("Region p7 c2 {dark} svcnone"));
    let roots = rt.root_build_executions();
    click_prefix(&mut rt, "Region ");
    assert_eq!(rt.root_build_executions(), roots);
    node_prefix(&rt, &format!("Region p7 c3 {dark} svcnone"));
}

struct AsyncRegionApp {
    execs: Arc<AtomicUsize>,
}

impl Application for AsyncRegionApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let execs = self.execs.clone();
        let region = ctx.retained("async-region", move |ctx| {
            execs.fetch_add(1, Ordering::SeqCst);
            let result = ctx.signal::<kairux::AsyncValue<u32>>(&ctx.local_key("result"), || {
                kairux::AsyncValue::Idle
            });
            let tasks = ctx.tasks();
            let state = ctx.observe(&result);
            let label = format!("Async: {state:?}");
            ui!(ctx; Button(label) {
                on_click: move || {
                    tasks.spawn_into(&result, |_| Ok(7u32));
                }
            })
        });
        Column::new().child(region).build()
    }
}

#[test]
fn worker_completion_rebuilds_the_async_region_only() {
    let execs = exec();
    let mut rt = runtime(AsyncRegionApp {
        execs: execs.clone(),
    });
    click_label(&mut rt, "Async: Idle");
    assert_eq!(rt.root_build_executions(), 1);
    // The instant task may already have published by the flush inside
    // the click; Loading is transient on this path. Success is polled.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while node_prefix(&rt, "Async:").label.as_deref() != Some("Async: Success(7)") {
        assert!(
            std::time::Instant::now() < deadline,
            "worker did not publish"
        );
        std::thread::yield_now();
        rt.flush().unwrap();
    }
    assert_eq!(rt.root_build_executions(), 1);
    assert!(count(&execs) >= 3);
}

struct ConcurrentApp {
    a_exec: Arc<AtomicUsize>,
    b_exec: Arc<AtomicUsize>,
    sa: Signal<u32>,
    sb: Signal<u32>,
    arm: Arc<AtomicBool>,
}

impl Application for ConcurrentApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let a_exec = self.a_exec.clone();
        let b_exec = self.b_exec.clone();
        let sa = self.sa.clone();
        let sb_for_a = self.sb.clone();
        let arm = self.arm.clone();
        let a = ctx.retained("a-region", move |ctx| {
            a_exec.fetch_add(1, Ordering::SeqCst);
            if arm.swap(false, Ordering::SeqCst) {
                sb_for_a.set(99);
            }
            let now = ctx.observe(&sa);
            Text::new(format!("A: {now}")).build()
        });
        let sb = self.sb.clone();
        let b = ctx.retained("b-region", move |ctx| {
            b_exec.fetch_add(1, Ordering::SeqCst);
            let now = ctx.observe(&sb);
            Text::new(format!("B: {now}")).build()
        });
        Column::new().child(a).child(b).build()
    }
}

#[test]
fn invalidation_during_regional_execution_is_not_lost() {
    let (a_exec, b_exec) = (exec(), exec());
    let arm = Arc::new(AtomicBool::new(false));
    let sa = Signal::new(0u32);
    let mut rt = runtime(ConcurrentApp {
        a_exec: a_exec.clone(),
        b_exec: b_exec.clone(),
        sa: sa.clone(),
        sb: Signal::new(0),
        arm: arm.clone(),
    });
    arm.store(true, Ordering::SeqCst);
    sa.set(1);
    rt.flush().unwrap();
    assert_eq!(rt.root_build_executions(), 1);
    node(&rt, "A: 1");
    node(&rt, "B: 99");
    assert_eq!((count(&a_exec), count(&b_exec)), (2, 2));
    let regional = rt.regional_build_executions();
    rt.flush().unwrap();
    assert_eq!(rt.regional_build_executions(), regional, "consumed once");
}

struct LiveSiblingApp {
    execs: Arc<AtomicUsize>,
}

impl Application for LiveSiblingApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let execs = self.execs.clone();
        let region = ctx.retained("counter", move |ctx| {
            execs.fetch_add(1, Ordering::SeqCst);
            let value = ctx.signal(&ctx.local_key("count"), || 0u32);
            let current = ctx.observe(&value);
            let label = format!("Counter: {current}");
            ui!(ctx; Button(label) {
                on_click: move || value.update(|n| *n += 1)
            })
        });
        Column::new()
            .child(region)
            .child(Text::new("zone").build().live_region("zone"))
            .build()
    }
}

#[test]
fn live_patch_keeps_regional_paths_consistent() {
    let execs = exec();
    let mut rt = runtime(LiveSiblingApp {
        execs: execs.clone(),
    });
    rt.patch_live_layout("zone", "text - patched").unwrap();
    rt.flush().unwrap();
    node(&rt, "patched");
    let roots = rt.root_build_executions();
    click_label(&mut rt, "Counter: 0");
    assert_eq!(rt.root_build_executions(), roots);
    node(&rt, "Counter: 1");
    assert_eq!(count(&execs), 2);
}

struct PerfApp {
    execs: Vec<Arc<AtomicUsize>>,
}

impl Application for PerfApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let mut column = Column::new();
        for (index, execs) in self.execs.iter().enumerate() {
            let execs = execs.clone();
            let name = format!("counter-{index}");
            let region = ctx.retained(name, move |ctx| {
                execs.fetch_add(1, Ordering::SeqCst);
                let value = ctx.signal(&ctx.local_key("count"), || 0u32);
                let current = ctx.observe(&value);
                Text::new(format!("counter {current}")).build()
            });
            column = column.child(region);
        }
        column.build()
    }
}

fn median_ms(mut durations: Vec<std::time::Duration>) -> (f64, f64) {
    durations.sort();
    let ms = |d: &std::time::Duration| d.as_secs_f64() * 1e3;
    let median = ms(&durations[durations.len() / 2]);
    let p95 = ms(&durations[(durations.len() as f64 * 0.95).ceil() as usize - 1]);
    (median, p95)
}

/// Measurement harness (M04.3 §18): same app, config and backend; build
/// durations come from the runtime's own build timer, excluding render.
/// Run explicitly with `--ignored --nocapture`.
#[test]
#[ignore = "measurement harness; run with --ignored --nocapture"]
fn regional_build_measurements() {
    let execs: Vec<Arc<AtomicUsize>> = (0..40).map(|_| exec()).collect();
    let mut rt = runtime(PerfApp {
        execs: execs.clone(),
    });
    let handle = rt
        .widget_state::<Signal<u32>>(&WidgetKey::root("counter-7").child("count"))
        .unwrap()
        .clone();

    handle.set(1);
    rt.flush().unwrap(); // warmup
    let roots_before = rt.root_build_executions();
    let mut regional = Vec::new();
    for value in 2..=16u32 {
        handle.set(value);
        rt.flush().unwrap();
        regional.push(rt.last_build_duration());
    }
    assert_eq!(rt.root_build_executions(), roots_before);
    assert_eq!(
        count(&execs[8]),
        1,
        "sibling factory never reran regionally"
    );

    let mut root = Vec::new();
    for value in 17..=31u32 {
        handle.set(value);
        rt.rebuild().unwrap();
        root.push(rt.last_build_duration());
    }
    let (regional_median, regional_p95) = median_ms(regional);
    let (root_median, root_p95) = median_ms(root);
    eprintln!(
        "M04.3 measurements (build only, CPU backend): \
         regional median {regional_median:.3} ms p95 {regional_p95:.3} ms; \
         root median {root_median:.3} ms p95 {root_p95:.3} ms; \
         root executions {} regional executions {} fallbacks {} retained factories {}",
        rt.root_build_executions(),
        rt.regional_build_executions(),
        rt.root_fallback_count(),
        rt.retained_factory_count(),
    );
}
