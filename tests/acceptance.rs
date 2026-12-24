//! M04.4 runtime acceptance contracts: TaskHub shutdown behavior,
//! reactive consistency under concurrency, regional transaction
//! coherence, factory resource lifecycle, context refresh, a real
//! loopback service round trip and repeated-cycle stability.

#[path = "common/mod.rs"]
mod common;

use common::{node, node_prefix};
use kairux::prelude::*;
use kairux::{SemanticsAction, SemanticsNode};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

fn runtime<A: Application>(app: A) -> Runtime<A> {
    common::runtime(app, 640, 900)
}

fn activate<A: Application>(rt: &mut Runtime<A>, target: &SemanticsNode) {
    assert!(rt.perform_semantics_action(target.id, SemanticsAction::Activate));
    rt.flush().unwrap();
}

struct IdleApp;

impl Application for IdleApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }
}

#[test]
fn idle_runtime_reports_no_frame_wait_until_work_arrives() {
    let mut rt = runtime(IdleApp);
    assert_eq!(
        rt.frame_wait(Instant::now()),
        None,
        "no permanent polling when idle"
    );
    let signal = Signal::new(kairux::AsyncValue::<u32>::Idle);
    rt.tasks()
        .spawn_into(&signal, |_token| Ok::<_, String>(1u32));
    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.tasks().pending_count() == 0 {
        assert!(Instant::now() < deadline, "worker must publish");
        std::thread::yield_now();
    }
    assert_eq!(
        rt.frame_wait(Instant::now()),
        Some(Duration::ZERO),
        "queued completion wakes the host immediately"
    );
    rt.flush().unwrap();
    assert_eq!(signal.get(), kairux::AsyncValue::Success(1));
    assert_eq!(
        rt.frame_wait(Instant::now()),
        None,
        "host returns to idle after consuming work"
    );
}

#[test]
fn shutdown_and_drop_do_not_wait_for_noncooperative_work() {
    let mut rt = runtime(IdleApp);
    let handle = rt.tasks().spawn(|_token| {
        // Deliberately ignores the cooperative token.
        std::thread::sleep(Duration::from_secs(30));
        Ok::<_, String>(1u32)
    });
    let started = Instant::now();
    rt.terminate().unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "terminate must not join worker threads"
    );
    let started = Instant::now();
    drop(rt);
    drop(handle);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "drop must not wait for non-cooperative work either"
    );
}

#[test]
fn concurrent_signal_updates_and_computed_are_deterministic() {
    let signal = Arc::new(Signal::new(0u32));
    let mut threads = Vec::new();
    for _ in 0..8 {
        let signal = signal.clone();
        threads.push(std::thread::spawn(move || {
            for _ in 0..250 {
                signal.update(|value| *value += 1);
            }
        }));
    }
    for thread in threads {
        thread.join().unwrap();
    }
    assert_eq!(signal.get(), 2000);
    let computed = Computed::from_signal(&signal, |value| *value * 2);
    assert_eq!(computed.get(), 4000);
}

struct SelfAdvancingApp {
    signal: Signal<u32>,
    execs: Arc<AtomicUsize>,
}

impl Application for SelfAdvancingApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let execs = self.execs.clone();
        let signal = self.signal.clone();
        let region = ctx.retained("counter", move |ctx| {
            execs.fetch_add(1, Ordering::SeqCst);
            let current = ctx.observe(&signal);
            if current < 10 {
                signal.set(current + 1);
            }
            Text::new(format!("Count: {current}")).build()
        });
        Column::new().child(region).build()
    }
}

#[test]
fn regional_round_limit_preserves_pending_until_completion() {
    let execs = Arc::new(AtomicUsize::new(0));
    let mut rt = runtime(SelfAdvancingApp {
        signal: Signal::new(0),
        execs: execs.clone(),
    });
    rt.flush().unwrap();
    assert!(
        matches!(
            rt.pending_invalidation(),
            kairux::runtime::Invalidation::Rebuild
        ),
        "work raised during reconstruction must survive the round limit"
    );
    let mut flushes = 1;
    while node_prefix(&rt, "Count:").label.as_deref() != Some("Count: 10") {
        assert!(flushes < 10, "self-advancing region must converge");
        rt.flush().unwrap();
        flushes += 1;
    }
    assert_eq!(
        execs.load(Ordering::SeqCst),
        11,
        "one execution per value 0..=10, no redundant rounds after completion"
    );
    assert_eq!(
        rt.pending_invalidation(),
        kairux::runtime::Invalidation::None
    );
}

struct PartialApp {
    ext: Signal<u32>,
    fail_b: Arc<AtomicBool>,
}

impl Application for PartialApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let make = |name: &'static str, fail: Option<Arc<AtomicBool>>| {
            let ext = self.ext.clone();
            move |ctx: &mut BuildContext| {
                let now = ctx.observe(&ext);
                if let Some(fail) = &fail
                    && fail.load(Ordering::SeqCst)
                {
                    let dup = ctx.local_key("dup");
                    ctx.state::<u32>(&dup, || 0);
                    ctx.state::<u32>(&dup, || 0);
                }
                let label = format!("{name}: {now}");
                let ext_click = ext.clone();
                ui!(ctx; Button(label) {
                    on_click: move || ext_click.update(|n| *n += 1)
                })
            }
        };
        let a = ctx.retained("a-region", make("A", None));
        let b = ctx.retained("b-region", make("B", Some(self.fail_b.clone())));
        Column::new().child(a).child(b).build()
    }
}

#[test]
fn partial_plan_commits_per_boundary_then_recovers_coherently() {
    let fail_b = Arc::new(AtomicBool::new(false));
    let ext = Signal::new(0u32);
    let mut rt = runtime(PartialApp {
        ext: ext.clone(),
        fail_b: fail_b.clone(),
    });
    fail_b.store(true, Ordering::SeqCst);
    ext.set(5);
    assert!(rt.flush().is_err(), "B fails regionally and at the root");
    assert_eq!(rt.root_build_executions(), 2, "one fallback root attempt");
    rt.render().unwrap();
    // Per-boundary transaction (documented): A was applied before B
    // failed; the fallback root preserved that coherent hybrid tree.
    node(&rt, "A: 5");
    node(&rt, "B: 0");

    fail_b.store(false, Ordering::SeqCst);
    ext.set(6);
    rt.flush().unwrap();
    assert_eq!(rt.root_build_executions(), 2, "recovery is regional");
    node(&rt, "A: 6");
    node(&rt, "B: 6");
    let b = node(&rt, "B: 6");
    activate(&mut rt, &b);
    node(&rt, "A: 7");
    node(&rt, "B: 7");
}

struct Capture {
    drops: Arc<AtomicUsize>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

struct DropApp {
    show: Signal<bool>,
    drops: Arc<AtomicUsize>,
}

impl Application for DropApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let body = if ctx.observe(&self.show) {
            let parent_capture = Arc::new(Capture {
                drops: self.drops.clone(),
            });
            let drops_child = self.drops.clone();
            ctx.retained("parent", move |ctx| {
                let _held = &parent_capture;
                let child_capture = Arc::new(Capture {
                    drops: drops_child.clone(),
                });
                let child = ctx.retained("child", move |_ctx| {
                    let _held = &child_capture;
                    Text::new("child").build()
                });
                Column::new().child(child).build()
            })
        } else {
            Text::new("gone").build()
        };
        Column::new().child(body).build()
    }
}

#[test]
fn removed_factories_release_captured_resources() {
    let drops = Arc::new(AtomicUsize::new(0));
    let show = Signal::new(true);
    let mut rt = runtime(DropApp {
        show: show.clone(),
        drops: drops.clone(),
    });
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    show.set(false);
    rt.flush().unwrap();
    assert_eq!(
        drops.load(Ordering::SeqCst),
        2,
        "parent and nested child factories both dropped"
    );
    show.set(true);
    rt.flush().unwrap();
    assert_eq!(drops.load(Ordering::SeqCst), 2, "new captures are alive");
    show.set(false);
    rt.flush().unwrap();
    assert_eq!(drops.load(Ordering::SeqCst), 4);
}

struct EchoClient {
    addr: String,
}

impl EchoClient {
    fn request(&self, message: &str) -> Result<String, String> {
        use std::net::TcpStream;
        let mut stream = TcpStream::connect(&self.addr).map_err(|e| e.to_string())?;
        stream
            .write_all(format!("{message}\n").as_bytes())
            .map_err(|e| e.to_string())?;
        let mut line = String::new();
        BufReader::new(stream)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        Ok(line.trim().to_string())
    }
}

struct LoopbackApp {
    client: Arc<EchoClient>,
}

impl Application for LoopbackApp {
    fn services(&self, registry: &mut kairux::ServiceRegistry) {
        registry.provide(self.client.clone());
    }

    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let region = ctx.retained("echo", |ctx| {
            let result = ctx.signal::<kairux::AsyncValue<String>>(&ctx.local_key("result"), || {
                kairux::AsyncValue::Idle
            });
            let tasks = ctx.tasks();
            let client = ctx.service::<EchoClient>().expect("service provided");
            let state = ctx.observe(&result);
            let label = format!("Echo: {state:?}");
            ui!(ctx; Button(label) {
                on_click: move || {
                    let client = client.clone();
                    tasks.spawn_into(&result, move |_token| client.request("ping"));
                }
            })
        });
        Column::new().child(region).build()
    }
}

#[test]
fn loopback_service_round_trip_publishes_regionally() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                let mut stream = stream;
                let _ = writeln!(stream, "echo:{}", line.trim());
            }
        }
    });
    let mut rt = runtime(LoopbackApp {
        client: Arc::new(EchoClient { addr }),
    });
    let target = node(&rt, "Echo: Idle");
    activate(&mut rt, &target);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !node_prefix(&rt, "Echo:")
        .label
        .as_deref()
        .is_some_and(|label| label.contains("echo:ping"))
    {
        assert!(Instant::now() < deadline, "loopback reply must arrive");
        std::thread::yield_now();
        rt.flush().unwrap();
    }
    assert_eq!(
        rt.root_build_executions(),
        1,
        "completion rebuilt regionally"
    );
}

struct CycleApp {
    show: Signal<bool>,
}

impl Application for CycleApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let body = if ctx.observe(&self.show) {
            ctx.retained("blue", |ctx| {
                let value = ctx.signal(&ctx.local_key("count"), || 0u32);
                let current = ctx.observe(&value);
                Text::new(format!("Blue: {current}")).build()
            })
        } else {
            Text::new("hidden").build()
        };
        Column::new().child(body).build()
    }
}

#[test]
fn repeated_create_remove_and_task_cycles_keep_counts_stable() {
    let show = Signal::new(true);
    let mut rt = runtime(CycleApp { show: show.clone() });
    for _ in 0..25 {
        show.set(false);
        rt.flush().unwrap();
        assert_eq!(rt.retained_factory_count(), 0);
        assert_eq!(rt.regional_subscription_count(), 0);
        assert_eq!(rt.local_state_len(), 0);
        show.set(true);
        rt.flush().unwrap();
        assert_eq!(rt.retained_factory_count(), 1);
        assert_eq!(rt.local_state_len(), 1);
    }
    let signal = Signal::new(kairux::AsyncValue::<u32>::Idle);
    for _ in 0..100 {
        rt.tasks()
            .spawn_into(&signal, |_token| Ok::<_, String>(1u32));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !matches!(signal.get(), kairux::AsyncValue::Success(1)) {
            assert!(Instant::now() < deadline, "task cycle must complete");
            std::thread::yield_now();
            rt.flush().unwrap();
        }
    }
    assert_eq!(rt.tasks().pending_count(), 0);
}

struct ViewportApp;

impl Application for ViewportApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let region = ctx.retained("region", |ctx| {
            let value = ctx.signal(&ctx.local_key("count"), || 0u32);
            let current = ctx.observe(&value);
            let width = ctx.viewport().available_width() as usize;
            let label = format!("W{width} C{current}");
            ui!(ctx; Button(label) {
                on_click: move || value.update(|n| *n += 1)
            })
        });
        Column::new().child(region).build()
    }
}

#[test]
fn regional_rebuild_uses_fresh_viewport_after_resize() {
    let mut rt = runtime(ViewportApp);
    node_prefix(&rt, "W640 C0");
    rt.resize(320, 240).unwrap();
    rt.render().unwrap(); // refresh semantics bounds at the new size
    let roots = rt.root_build_executions();
    let target = node_prefix(&rt, "W640");
    activate(&mut rt, &target);
    assert_eq!(rt.root_build_executions(), roots);
    node_prefix(&rt, "W320 C1");
}
