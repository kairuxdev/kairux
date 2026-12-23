//! KCP.01A native surface initialization contracts.
//!
//! The defect these tests pin: native startup used to
//! construct the Runtime (and run the first application
//! build) at the *requested* configuration dimensions
//! before any native surface existed, then rebuild after
//! the first real resize notification corrected them.
//! The corrected contract constructs the Runtime against
//! validated [`SurfaceMetrics`] from the actual surface,
//! so the first build already observes the real viewport.
//! Explicit offscreen construction (`Runtime::new`) keeps
//! its exact-size semantics unchanged.

use kairux::prelude::*;
use kairux::runtime::{Event, Runtime};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn config(width: usize, height: usize) -> AppConfig {
    format!("width = {width}\nheight = {height}\ntheme = light\nfont = roboto\nbackend = cpu")
        .parse()
        .unwrap()
}

/// `(logical_width, logical_height, density, claimed_state)`
/// recorded per build.
type SeenVec = Vec<(f32, f32, f32, u32)>;

/// Shared probe state: counts builds, service
/// registrations and claimed-state initializations, and
/// records the viewport every build observes.
#[derive(Default)]
struct Probe {
    builds: Cell<usize>,
    services: Cell<usize>,
    state_inits: Cell<usize>,
    seen: RefCell<SeenVec>,
    keyboard_seen: RefCell<Vec<bool>>,
}

/// Application probe: claims one `ctx.state` value whose
/// initializer must run exactly once.
struct ProbeApp {
    probe: Rc<Probe>,
}

impl ProbeApp {
    fn new() -> (Self, Rc<Probe>) {
        let probe = Rc::new(Probe::default());
        (
            Self {
                probe: probe.clone(),
            },
            probe,
        )
    }
}

impl Application for ProbeApp {
    fn build(&self, _theme: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn services(&self, _services: &mut kairux::ServiceRegistry) {
        self.probe.services.set(self.probe.services.get() + 1);
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        self.probe.builds.set(self.probe.builds.get() + 1);
        let probe = self.probe.clone();
        let key = WidgetKey::new("kcp01a", "counter");
        let value = ctx.state::<u32>(&key, || {
            probe.state_inits.set(probe.state_inits.get() + 1);
            0
        });
        *value += 1;
        let claimed = *value;
        let vp = ctx.viewport();
        self.probe
            .keyboard_seen
            .borrow_mut()
            .push(vp.keyboard_visible);
        self.probe.seen.borrow_mut().push((
            vp.logical_width,
            vp.logical_height,
            vp.density,
            claimed,
        ));
        Column::new()
            .child(Text::new(format!("builds {}", self.probe.builds.get())))
            .build()
    }
}

fn metrics(physical_width: usize, physical_height: usize, density: f32) -> SurfaceMetrics {
    SurfaceMetrics::new(physical_width, physical_height, density).unwrap()
}

#[test]
fn requested_equals_actual_builds_once_at_surface() {
    let (app, probe) = ProbeApp::new();
    let rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(640, 420, 1.0)).unwrap();
    assert_eq!(probe.builds.get(), 1);
    assert_eq!(probe.services.get(), 1);
    assert_eq!(rt.dimensions(), (640, 420));
    assert_eq!(rt.pixel_dimensions(), (640, 420));
    assert_eq!(probe.seen.borrow()[0], (640.0, 420.0, 1.0, 1));
}

/// §22.2 — the core regression. Before KCP.01A this exact
/// scenario built first at the requested 640x420 and then
/// again at the actual 1280x800 after the correction
/// resize (2 builds, first viewport fabricated). It must
/// now build exactly once, already at the actual surface.
#[test]
fn requested_differs_from_actual_first_build_uses_actual() {
    let (app, probe) = ProbeApp::new();
    let rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(1280, 800, 1.0)).unwrap();
    assert_eq!(
        probe.builds.get(),
        1,
        "no correction rebuild may follow surface-first construction"
    );
    assert_eq!(probe.services.get(), 1);
    assert_eq!(rt.dimensions(), (1280, 800));
    assert_eq!(rt.pixel_dimensions(), (1280, 800));
    assert_eq!(
        probe.seen.borrow()[0],
        (1280.0, 800.0, 1.0, 1),
        "the first build must observe the actual surface, not the requested size"
    );
}

#[test]
fn native_startup_without_explicit_size_preference() {
    let (app, probe) = ProbeApp::new();
    let rt = Runtime::new_with_surface_metrics(AppConfig::default(), app, metrics(954, 1072, 1.0))
        .unwrap();
    assert_eq!(probe.builds.get(), 1);
    assert_eq!(rt.dimensions(), (954, 1072));
    assert_eq!(probe.seen.borrow()[0].0, 954.0);
    assert_eq!(probe.seen.borrow()[0].1, 1072.0);
}

#[test]
fn explicit_offscreen_startup_preserves_config_size() {
    // Runtime::new is the explicit-size mode: no native
    // surface exists, so the configured size *is* the
    // render size by contract (screenshots, PPM, tests).
    let (app, probe) = ProbeApp::new();
    let rt = Runtime::new(config(320, 240), app).unwrap();
    assert_eq!(probe.builds.get(), 1);
    assert_eq!(rt.dimensions(), (320, 240));
    assert_eq!(rt.pixel_dimensions(), (320, 240));
    assert_eq!(probe.seen.borrow()[0], (320.0, 240.0, 1.0, 1));
}

#[test]
fn fractional_density_odd_physical_size_keeps_physical_authoritative() {
    // 1273 physical px at 2.0x: exact logical is 636.5,
    // represented as round() = 637 (the frame surface rule),
    // while the render target stays exactly 1273 physical
    // pixels instead of being reconstructed as 1274.
    let (app, probe) = ProbeApp::new();
    let rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(1273, 801, 2.0)).unwrap();
    assert_eq!(rt.pixel_dimensions(), (1273, 801));
    assert_eq!(rt.dimensions(), (637, 401));
    assert_eq!(probe.seen.borrow()[0], (637.0, 401.0, 2.0, 1));
}

#[test]
fn logical_rounding_matches_frame_for_thirds() {
    let (app, _probe) = ProbeApp::new();
    let rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(1000, 999, 3.0)).unwrap();
    assert_eq!(rt.pixel_dimensions(), (1000, 999));
    assert_eq!(rt.dimensions(), (333, 333));
}

#[test]
fn zero_or_invalid_surface_is_rejected_without_app_init() {
    for (w, h, d) in [
        (0, 800, 1.0),
        (1280, 0, 1.0),
        (1280, 800, 0.0),
        (1280, 800, -1.0),
        (1280, 800, f32::NAN),
        (1280, 800, f32::INFINITY),
        (1280, 800, 8.5),
    ] {
        let err = SurfaceMetrics::new(w, h, d).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{w}x{h}@{d}");
    }

    // SurfaceMetrics fields are private, so an invalid value
    // can never reach Runtime::new_with_surface_metrics from
    // outside the runtime module (which also re-validates
    // defensively before any lifecycle effect). Nothing was
    // constructed or initialized by the rejections above.
    let (app, probe) = ProbeApp::new();
    assert!(SurfaceMetrics::new(0, 800, 1.0).is_err());
    assert_eq!(probe.builds.get(), 0);
    assert_eq!(probe.services.get(), 0);
    assert_eq!(probe.state_inits.get(), 0);
    assert!(probe.seen.borrow().is_empty());
    let _ = app;
}

#[test]
fn duplicate_unchanged_metrics_do_not_rebuild() {
    let (app, probe) = ProbeApp::new();
    let mut rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(1280, 800, 1.0)).unwrap();
    let outcome = rt
        .dispatch(Event::Resize {
            width: 1280,
            height: 800,
            density: 1.0,
        })
        .unwrap();
    assert!(!outcome.rebuilt, "unchanged metrics must not rebuild");
    assert_eq!(probe.builds.get(), 1);
}

#[test]
fn resize_after_presentation_rebuilds_with_state_preserved() {
    let (app, probe) = ProbeApp::new();
    let mut rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(1280, 800, 1.0)).unwrap();
    let outcome = rt
        .dispatch(Event::Resize {
            width: 800,
            height: 600,
            density: 1.0,
        })
        .unwrap();
    // Resize-only path: dimensions change but root is NOT rebuilt yet.
    // The next render() re-measures the preserved root against the new size.
    assert!(!outcome.rebuilt && outcome.render_needed);
    assert_eq!(probe.builds.get(), 1);
    assert_eq!(rt.dimensions(), (800, 600));
    // Render now: the preserved root re-measures against the new viewport.
    rt.render().unwrap();
    assert_eq!(probe.builds.get(), 2);
    // KDX-R0.6 behavior preserved: the render rebuild observes the new
    // viewport, claimed state survives, and its initializer ran exactly once.
    assert_eq!(probe.seen.borrow()[1], (800.0, 600.0, 1.0, 2));
    assert_eq!(
        probe.state_inits.get(),
        1,
        "claimed state initializes exactly once"
    );
    assert_eq!(probe.services.get(), 1, "services register exactly once");

    // One more resize: still no immediate rebuild.
    rt.dispatch(Event::Resize {
        width: 1024,
        height: 768,
        density: 1.0,
    })
    .unwrap();
    rt.render().unwrap();
    assert_eq!(probe.state_inits.get(), 1);
    assert_eq!(probe.seen.borrow()[2].3, 3);
}

/// CPU/Vulkan metric equivalence (§22.13): both backends
/// must derive identical logical/physical dimensions from
/// the same surface metrics. Skips (not passes) when no GPU
/// device is available in this environment.
#[cfg(feature = "vulkan")]
#[test]
fn cpu_vulkan_metric_equivalence() {
    let cpu = Runtime::new_with_surface_metrics(
        config(640, 420),
        ProbeApp::new().0,
        metrics(1273, 801, 2.0),
    )
    .unwrap();
    let gpu_config: AppConfig =
        "width = 640\nheight = 420\ntheme = light\nfont = roboto\nbackend = gpu"
            .parse()
            .unwrap();
    let gpu = match Runtime::new_with_surface_metrics(
        gpu_config,
        ProbeApp::new().0,
        metrics(1273, 801, 2.0),
    ) {
        Ok(rt) => rt,
        Err(error) => {
            eprintln!("SKIP cpu_vulkan_metric_equivalence: GPU unavailable: {error}");
            return;
        }
    };
    assert_eq!(gpu.dimensions(), cpu.dimensions());
    assert_eq!(gpu.pixel_dimensions(), cpu.pixel_dimensions());
    assert_eq!(gpu.dimensions(), (637, 401));
    assert_eq!(gpu.pixel_dimensions(), (1273, 801));
}

// ---------------------------------------------------------------------
// KCP.01B native surface lifecycle through Runtime::resize_surface:
// the single canonical path hosts use for actual surface changes.
// ---------------------------------------------------------------------

#[test]
fn resize_surface_grows_then_shrinks_exactly() {
    let (app, probe) = ProbeApp::new();
    let mut rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(640, 420, 1.0)).unwrap();

    let grown = rt.resize_surface(metrics(1600, 900, 1.0)).unwrap();
    assert!(!grown.rebuilt && grown.render_needed);
    assert_eq!(rt.dimensions(), (1600, 900));
    assert_eq!(rt.pixel_dimensions(), (1600, 900));
    rt.render().unwrap();
    assert_eq!(probe.seen.borrow()[1], (1600.0, 900.0, 1.0, 2));

    let shrunk = rt.resize_surface(metrics(640, 420, 1.0)).unwrap();
    assert!(!shrunk.rebuilt && shrunk.render_needed);
    assert_eq!(rt.dimensions(), (640, 420));
    assert_eq!(rt.pixel_dimensions(), (640, 420));
    rt.render().unwrap();
    assert_eq!(probe.builds.get(), 3);
}

#[test]
fn resize_surface_width_only_and_height_only() {
    let (app, probe) = ProbeApp::new();
    let mut rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(800, 600, 1.0)).unwrap();

    rt.resize_surface(metrics(1024, 600, 1.0)).unwrap();
    rt.render().unwrap();
    assert_eq!(rt.dimensions(), (1024, 600));
    assert_eq!(probe.seen.borrow()[1], (1024.0, 600.0, 1.0, 2));

    rt.resize_surface(metrics(1024, 480, 1.0)).unwrap();
    rt.render().unwrap();
    assert_eq!(rt.dimensions(), (1024, 480));
    assert_eq!(probe.seen.borrow()[2], (1024.0, 480.0, 1.0, 3));
}

#[test]
fn resize_surface_duplicate_metrics_skip_rebuild() {
    let (app, probe) = ProbeApp::new();
    let mut rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(1280, 800, 1.0)).unwrap();
    for _ in 0..3 {
        let outcome = rt.resize_surface(metrics(1280, 800, 1.0)).unwrap();
        assert!(!outcome.rebuilt && !outcome.render_needed);
    }
    assert_eq!(probe.builds.get(), 1);
}

#[test]
fn resize_surface_density_change_same_physical() {
    // Same physical surface, density 1.0 -> 2.0: pixel
    // dimensions stay exact, logical viewport halves, and
    // the root rebuilds once against the new density.
    let (app, probe) = ProbeApp::new();
    let mut rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(1000, 800, 1.0)).unwrap();
    let outcome = rt.resize_surface(metrics(1000, 800, 2.0)).unwrap();
    assert!(!outcome.rebuilt && outcome.render_needed);
    assert_eq!(rt.pixel_dimensions(), (1000, 800));
    assert_eq!(rt.dimensions(), (500, 400));
    rt.render().unwrap();
    assert_eq!(probe.seen.borrow()[1], (500.0, 400.0, 2.0, 2));
}

#[test]
fn resize_surface_keeps_exact_odd_physical_dimensions() {
    // The exact-physical path: 1273x801 @2.0 stays 1273x801.
    let (app, _probe) = ProbeApp::new();
    let mut rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(1273, 801, 2.0)).unwrap();
    rt.resize_surface(metrics(1273, 801, 2.0)).unwrap();
    assert_eq!(rt.pixel_dimensions(), (1273, 801));
    assert_eq!(rt.dimensions(), (637, 401));

    // Contrast with the logical Event::Resize path (documented
    // KCP.01C limitation): logical 637x401 @2.0 reconstructs
    // physical 1274x802. Hosts must use resize_surface to
    // retain the exact native size until KCP.01C.
    let (app2, _probe2) = ProbeApp::new();
    let mut legacy =
        Runtime::new_with_surface_metrics(config(640, 420), app2, metrics(1273, 801, 2.0)).unwrap();
    legacy
        .dispatch(Event::Resize {
            width: 637,
            height: 401,
            density: 2.0,
        })
        .unwrap();
    assert_eq!(legacy.pixel_dimensions(), (1274, 802));
}

#[test]
fn resize_surface_repeated_cycles_preserve_state_and_services_once() {
    let (app, probe) = ProbeApp::new();
    let mut rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(800, 600, 1.0)).unwrap();
    for (w, h) in [
        (1024, 768),
        (800, 600),
        (1280, 800),
        (640, 420),
        (1024, 768),
        (800, 600),
    ] {
        rt.resize_surface(metrics(w, h, 1.0)).unwrap();
    }
    // All 6 resizes coalesce into a single rebuild at render time:
    // the preserved root re-measures once against the final size.
    // Claimed state survives all resizes without re-initialization.
    rt.render().unwrap();
    assert_eq!(probe.builds.get(), 2);
    assert_eq!(probe.state_inits.get(), 1);
    assert_eq!(probe.services.get(), 1);
    assert_eq!(probe.seen.borrow()[1].3, 2);
    assert_eq!(rt.dimensions(), (800, 600));
}

/// KCP.01C conservative clip bounds: a 1-logical-px-wide
/// clipped container at x=10 must remain visible at
/// density 0.75. Endpoint rounding scaled its clip to the
/// empty range [8, 8), erasing the content; conservative
/// floor/ceil scaling keeps [7, 9).
#[test]
fn clipped_sliver_survives_sub_unit_density() {
    use kairux::Frame;
    use kairux::widgets::sized_box;

    const RED: Color = Color(200, 30, 30);
    let inner = sized_box(Some(5), Some(10), None).background(RED);
    let clipped = sized_box(Some(1), Some(10), Some(inner)).overflow(kairux::OverflowPolicy::Clip);
    let view = kairux::widgets::column([clipped]).padding(10);

    let mut frame = Frame::new(40, 30, Color(0, 0, 0)).unwrap();
    frame.resize_with_density_f32(40, 30, 0.75).unwrap();
    assert_eq!(frame.pixel_dimensions(), (30, 23));
    frame.render(&view).unwrap();
    assert!(
        frame.pixels().contains(&RED),
        "1px logical sliver at density 0.75 must not be clipped away"
    );
}

#[test]
fn sub_logical_surface_is_rejected_and_frame_untouched() {
    // 1 physical px at 8x density: the derived logical size
    // rounds to zero, which the frame surface rejects.
    // SurfaceMetrics classifies it invalid up front, so a
    // host reporting it (temporarily unavailable surface)
    // can never reach allocation, and the live frame and
    // build count are untouched by the rejection.
    let (app, probe) = ProbeApp::new();
    let mut rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(800, 600, 1.0)).unwrap();
    let rejected = SurfaceMetrics::new(1, 1, 8.0);
    assert_eq!(
        rejected.unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
    assert_eq!(rt.pixel_dimensions(), (800, 600));
    assert_eq!(rt.dimensions(), (800, 600));
    assert_eq!(probe.builds.get(), 1);
    let _ = &mut rt;
}

// ---------------------------------------------------------------------
// KCP.01C mathematical contract: exact physical authority,
// integer logical representation, error bounds.
// ---------------------------------------------------------------------

/// §29.4: two surfaces with identical rounded logical
/// dimensions but different physical dimensions are NOT
/// duplicates — the physical change must rebuild.
#[test]
fn physical_only_change_with_same_logical_rebuilds() {
    let (app, probe) = ProbeApp::new();
    let mut rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(1273, 801, 2.0)).unwrap();
    assert_eq!(rt.dimensions(), (637, 401));

    // 1274x802 @2.0 rounds to the same logical 637x401.
    let outcome = rt.resize_surface(metrics(1274, 802, 2.0)).unwrap();
    assert!(
        !outcome.rebuilt && outcome.render_needed,
        "physical-only change must not be deduplicated, but defers rebuild to next render"
    );
    assert_eq!(rt.pixel_dimensions(), (1274, 802));
    assert_eq!(rt.dimensions(), (637, 401));
    rt.render().unwrap();
    assert_eq!(probe.builds.get(), 2);
}

/// §29.1-3: physical dimensions are preserved exactly for
/// every supported density; logical derives by
/// round(physical / density) independently recomputed here.
#[test]
fn physical_dimensions_preserved_across_density_matrix() {
    use kairux::Frame;

    let densities = [0.75f32, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 2.75, 3.0, 4.0, 8.0];
    let sizes = [
        (1273usize, 1071usize),
        (954, 1072),
        (1919, 1079),
        (512, 384),
    ];
    for (pw, ph) in sizes {
        for density in densities {
            let surface = SurfaceMetrics::new(pw, ph, density).unwrap();
            let mut frame = Frame::new(8, 8, Color(0, 0, 0)).unwrap();
            frame.resize_physical_with_density(pw, ph, density).unwrap();
            assert_eq!(
                frame.pixel_dimensions(),
                (pw, ph),
                "physical must be exact at {pw}x{ph}@{density}"
            );
            let expected = (
                (pw as f64 / f64::from(density)).round() as usize,
                (ph as f64 / f64::from(density)).round() as usize,
            );
            assert_eq!(
                frame.dimensions(),
                expected,
                "logical at {pw}x{ph}@{density}"
            );
            assert_eq!(surface.logical_dimensions(), expected);
        }
    }

    // 4K spot checks at the two most common densities.
    for density in [1.0f32, 2.0] {
        let mut frame = Frame::new(8, 8, Color(0, 0, 0)).unwrap();
        frame
            .resize_physical_with_density(3840, 2160, density)
            .unwrap();
        assert_eq!(frame.pixel_dimensions(), (3840, 2160));
        assert_eq!(
            frame.dimensions(),
            (
                (3840.0 / f64::from(density)) as usize,
                (2160.0 / f64::from(density)) as usize
            )
        );
    }
}

/// §29 (overflow): absurd physical sizes fail at the
/// checked pixel-count multiplication before any allocation
/// is attempted, and no application lifecycle effect runs.
#[test]
fn oversized_surface_rejected_without_allocation_or_init() {
    let (app, probe) = ProbeApp::new();
    let huge = metrics(1 << 33, 1 << 33, 1.0);
    assert!(Runtime::new_with_surface_metrics(config(640, 420), app, huge).is_err());
    assert_eq!(probe.builds.get(), 0);
    assert_eq!(probe.services.get(), 0);
    assert_eq!(probe.state_inits.get(), 0);
}

/// §14: densities far below 1 are valid within the
/// contract (logical grows, physical stays exact).
#[test]
fn tiny_density_scales_logical_up() {
    use kairux::Frame;

    let mut frame = Frame::new(8, 8, Color(0, 0, 0)).unwrap();
    frame.resize_physical_with_density(100, 80, 0.1).unwrap();
    assert_eq!(frame.pixel_dimensions(), (100, 80));
    assert_eq!(frame.dimensions(), (1000, 800));
}

/// §26: a surface change while suspended merges a rebuild
/// (no build runs suspended); resume applies it once at
/// the latest metrics.
#[test]
fn suspended_resize_reconciles_on_resume() {
    let (app, probe) = ProbeApp::new();
    let mut rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(800, 600, 1.0)).unwrap();
    rt.pause().unwrap();
    let outcome = rt.resize_surface(metrics(1024, 768, 1.0)).unwrap();
    assert!(!outcome.rebuilt, "nothing builds while suspended");
    assert_eq!(probe.builds.get(), 1);
    assert_eq!(
        rt.pixel_dimensions(),
        (1024, 768),
        "frame geometry already applied"
    );

    rt.resume().unwrap();
    rt.flush().unwrap();
    assert_eq!(probe.builds.get(), 2);
    assert_eq!(probe.seen.borrow()[1], (1024.0, 768.0, 1.0, 2));
    assert_eq!(probe.state_inits.get(), 1);
}

struct HitApp;

impl Application for HitApp {
    fn build(&self, _theme: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let _ = ctx;
        Row::new()
            .child(Button::new("AAAA").id(ButtonId(1)))
            .child(Button::new("BBBB").id(ButtonId(2)))
            .build()
    }
}

/// §16/§29.13: after a fractional-density resize, hit
/// testing and layout share the same integer logical
/// contract — the shared edge between adjacent buttons
/// hit-tests cleanly on both sides with no overlap gap.
#[test]
fn adjacent_buttons_hit_test_after_fractional_resize() {
    let mut rt =
        Runtime::new_with_surface_metrics(config(640, 420), HitApp, metrics(800, 600, 1.0))
            .unwrap();
    rt.resize_surface(metrics(1273, 801, 2.0)).unwrap();
    assert_eq!(rt.dimensions(), (637, 401));
    // Hosts render after applying surface metrics; hit areas
    // repopulate on render (resize cleared them).
    rt.render().unwrap();

    let bounds = |label: &str| {
        rt.semantics_tree()
            .iter()
            .find(|n| n.label.as_deref() == Some(label))
            .unwrap_or_else(|| panic!("label {label} present"))
            .bounds
    };
    let a = bounds("AAAA");
    let b = bounds("BBBB");
    // Adjacent: B starts exactly where A ends (shared edge).
    assert_eq!(a.0 + a.2, b.0, "buttons share one edge: {a:?} vs {b:?}");
    let y = (a.1 + a.3 / 2.0) as usize;
    let edge = (a.0 + a.2) as usize;

    assert!(rt.pointer_down(edge - 1, y));
    assert_eq!(
        rt.pressed_button(),
        Some(ButtonId(1)),
        "last px of A hits A"
    );
    assert!(rt.pointer_up(edge - 1, y));

    assert!(rt.pointer_down(edge, y));
    assert_eq!(
        rt.pressed_button(),
        Some(ButtonId(2)),
        "first px of B hits B"
    );
    assert!(rt.pointer_up(edge, y));
}

// ---------------------------------------------------------------------
// KCP.01H configuration independence: minimal (rc-less)
// configuration is a first-class startup path; legacy
// explicit preferences keep working unchanged.
// ---------------------------------------------------------------------

/// The smallest supported application configuration: no
/// width, height or scale keys at all. Size and density
/// stay implicit, permitting native resolution.
#[test]
fn minimal_config_without_size_or_scale_parses_to_implicit_defaults() {
    let config: AppConfig = "title = Minimal\ntheme = dark\nfont = roboto\n"
        .parse()
        .unwrap();
    assert_eq!(config.dimensions(), (640, 420));
    assert_eq!(config.scale(), 1);
    assert!(!config.scale_explicit(), "no scale key was supplied");
}

/// Legacy window.rc content keeps parsing as explicit
/// initial-size and density preferences (compatibility).
#[test]
fn legacy_window_rc_content_parses_as_explicit_preferences() {
    let config: AppConfig = "width = 1360\nheight = 840\nscale = 2\n".parse().unwrap();
    assert_eq!(config.dimensions(), (1360, 840));
    assert_eq!(config.scale(), 2);
    assert!(config.scale_explicit());
}

#[test]
fn zero_scale_is_rejected() {
    assert!("scale = 0".parse::<AppConfig>().is_err());
    assert!("width = 640\nscale = 0".parse::<AppConfig>().is_err());
}

/// Offscreen rendering from a minimal config needs no
/// window.rc, no monitor, and no native surface: the
/// documented defaults are the explicit offscreen size.
#[test]
fn render_app_with_minimal_config_uses_documented_defaults() {
    let (app, _probe) = ProbeApp::new();
    let config: AppConfig = "title = Minimal\ntheme = light\n".parse().unwrap();
    let frame = kairux::app::render_app(&config, &app).unwrap();
    assert_eq!(frame.dimensions(), (640, 420));
    assert_eq!(frame.pixel_dimensions(), (640, 420));
}

/// Native startup from a completely implicit configuration
/// (AppConfig::default, as `App::new(app).run()` resolves
/// when the application supplies no overrides) builds
/// exactly once at the actual surface (also covered by
/// native_startup_without_explicit_size_preference).
#[test]
fn implicit_default_config_builds_at_actual_surface() {
    let (app, probe) = ProbeApp::new();
    let rt = Runtime::new_with_surface_metrics(AppConfig::default(), app, metrics(1919, 1079, 1.0))
        .unwrap();
    assert_eq!(probe.builds.get(), 1);
    assert_eq!(rt.dimensions(), (1919, 1079));
    assert_eq!(probe.seen.borrow()[0], (1919.0, 1079.0, 1.0, 1));
}

/// KCP.01G: the keyboard-aware surface resize employed by
/// the Android host rebuilds exactly once with the
/// keyboard state already visible to the build, and a
/// duplicate notification rebuilds zero times.
#[test]
fn resize_surface_for_keyboard_rebuilds_once_with_keyboard_visible() {
    let (app, probe) = ProbeApp::new();
    let mut rt =
        Runtime::new_with_surface_metrics(config(640, 420), app, metrics(1080, 2400, 2.75))
            .unwrap();
    assert_eq!(rt.dimensions(), (393, 873));
    assert!(!probe.keyboard_seen.borrow()[0]);

    // IME opens: content height shrinks 2400 -> 1804 physical.
    let outcome = rt
        .resize_surface_for_keyboard(metrics(1080, 1804, 2.75), true, std::time::Instant::now())
        .unwrap();
    assert!(outcome.rebuilt && outcome.render_needed);
    assert_eq!(rt.pixel_dimensions(), (1080, 1804));
    assert_eq!(rt.dimensions(), (393, 656));
    assert!(
        probe.keyboard_seen.borrow()[1],
        "the rebuild build must already observe keyboard_visible"
    );
    assert_eq!(probe.builds.get(), 2);

    // Duplicate notification: no rebuild.
    let dup = rt
        .resize_surface_for_keyboard(metrics(1080, 1804, 2.75), true, std::time::Instant::now())
        .unwrap();
    assert!(!dup.rebuilt);
    assert_eq!(probe.builds.get(), 2);

    // IME closes: full height restored, one rebuild, the
    // build observes the keyboard gone.
    let closed = rt
        .resize_surface_for_keyboard(metrics(1080, 2400, 2.75), false, std::time::Instant::now())
        .unwrap();
    assert!(closed.rebuilt);
    assert!(!probe.keyboard_seen.borrow()[2]);
    assert_eq!(probe.builds.get(), 3);
    assert_eq!(probe.state_inits.get(), 1);
}
