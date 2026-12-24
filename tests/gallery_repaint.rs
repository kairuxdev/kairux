//! Walks every Gallery screen with taps, wheel scrolling and
//! animation frames, and checks after each step that the
//! incremental frame equals a complete repaint.

use std::time::{Duration, Instant};

use kairux::app::AppConfig;
use kairux::gallery::{GalleryApp, GalleryScreen};
use kairux::runtime::{Event, KeyModifiers, PointerButton, PointerDevice, PointerId, Runtime};

fn check(runtime: &mut Runtime<GalleryApp>, what: &str, failures: &mut Vec<String>) {
    let stats = runtime.frame().frame_stats();
    let incremental = runtime.frame().pixels().to_vec();
    runtime.frame_mut().invalidate_incremental_caches();
    runtime.render().unwrap();
    let full = runtime.frame().pixels();
    if incremental == full {
        return;
    }
    let (width, _) = runtime.frame().pixel_dimensions();
    let wrong: Vec<(usize, usize)> = (0..full.len())
        .filter(|&i| full[i] != incremental[i])
        .map(|i| (i % width, i / width))
        .collect();
    let max = (0..full.len())
        .map(|i| {
            let (a, b) = (full[i], incremental[i]);
            a.0.abs_diff(b.0)
                .max(a.1.abs_diff(b.1))
                .max(a.2.abs_diff(b.2))
        })
        .max();
    let columns = wrong.iter().map(|p| p.0);
    failures.push(format!(
        "{what}: {} px, max delta {max:?}, x {:?}..{:?}, y {}..{}, plan {}, blit {}, regions {}",
        wrong.len(),
        columns.clone().min().unwrap(),
        columns.max().unwrap(),
        wrong[0].1,
        wrong[wrong.len() - 1].1,
        stats.executed_plan,
        stats.scroll_blit,
        stats.damage_regions,
    ));
}

fn walk(screen: GalleryScreen, density: f32, steps: u64) -> Vec<String> {
    let config: AppConfig =
        "width = 393\nheight = 840\ntheme = light\nfont = roboto\nbackend = cpu"
            .parse()
            .unwrap();
    let mut runtime = Runtime::new(config, GalleryApp::with_screen(screen)).unwrap();
    runtime
        .frame_mut()
        .resize_with_density_f32(393, 840, density)
        .unwrap();
    runtime.rebuild().unwrap();
    runtime.render().unwrap();
    let mut failures = Vec::new();
    let mut now = Instant::now();
    let mut seed = 0x9E37_79B9u64 ^ (screen as u64 + 1);
    let mut next = |limit: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % limit
    };
    let started = now;
    for step in 0..steps {
        let (x, y) = (next(393) as usize, 100 + next(720) as usize);
        let time_us = (now - started).as_micros() as u64;
        let (pointer, device) = (PointerId::PRIMARY, PointerDevice::Touch);
        let (button, modifiers) = (PointerButton::Primary, KeyModifiers::default());
        let action = ["tap", "press", "wheel down", "wheel up", "tick"][next(5) as usize];
        let events = match action {
            "tap" | "press" => vec![
                Event::PointerDown {
                    button,
                    x,
                    y,
                    pointer,
                    device,
                    time_us,
                    modifiers,
                },
                Event::PointerUp {
                    button,
                    x,
                    y,
                    pointer,
                    device,
                    time_us,
                    modifiers,
                },
            ],
            "wheel down" | "wheel up" => {
                let size = 1 + next(60) as isize;
                let delta = if action == "wheel down" { size } else { -size };
                vec![Event::Scroll {
                    x,
                    y,
                    delta,
                    horizontal_delta: 0,
                }]
            }
            _ => vec![],
        };
        for (index, event) in events.into_iter().enumerate() {
            runtime.dispatch(event).unwrap();
            runtime.render().unwrap();
            let what = format!("{screen:?} @{density} step {step} {action}.{index} at {x},{y}");
            check(&mut runtime, &what, &mut failures);
        }
        for _ in 0..2 {
            now += Duration::from_millis(17);
            runtime.tick(now).unwrap();
            runtime.render().unwrap();
        }
        let what = format!("{screen:?} @{density} step {step} after {action}");
        check(&mut runtime, &what, &mut failures);
    }
    failures
}

#[test]
fn incremental_frames_match_full_repaints() {
    // For longer walks: KAIRUX_WALK_DENSITY=2.75 KAIRUX_WALK_STEPS=250
    // with `--release`.
    let density = std::env::var("KAIRUX_WALK_DENSITY").map_or(1.0, |v| v.parse().unwrap());
    let steps = std::env::var("KAIRUX_WALK_STEPS").map_or(40, |v| v.parse().unwrap());
    let screens = GalleryScreen::ALL;
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(&screen) =
                    screens.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let found = walk(screen, density, steps);
                    failures.lock().unwrap().extend(found);
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
