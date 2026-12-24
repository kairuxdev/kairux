//! M06.2 subtree transformation contracts: rendered geometry
//! (translation/rotation/scale/mirror/singular), inverse-transform
//! hit testing, scroll composition, CustomPaint local bounds,
//! state preservation, `ui!` integration, and CPU/Vulkan parity.

#[path = "common/mod.rs"]
mod common;
use common::{primary_touch::down, primary_touch::move_to, primary_touch::up};

use kairux::prelude::*;
use kairux::widgets::{Custom, ScrollController, ScrollView, Transform};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const BG: Color = Color(241, 244, 240);
const RED: Color = Color(255, 0, 0);

fn config() -> AppConfig {
    "width = 480\nheight = 640\ntheme = light\nfont = roboto\nbackend = cpu"
        .parse()
        .unwrap()
}

fn pixel(rt: &Runtime<impl Application>, x: usize, y: usize) -> Color {
    let (w, _) = rt.dimensions();
    rt.frame().pixels()[y * w + x]
}

struct BoxApp {
    transform: Transform,
    box_size: (usize, usize),
}

impl Application for BoxApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, _ctx: &mut BuildContext) -> View {
        Column::new()
            .child(
                self.transform
                    .clone()
                    .child(
                        SizedBox::new()
                            .size(self.box_size.0, self.box_size.1)
                            .background(RED),
                    )
                    .build(),
            )
            .build()
    }
}

fn box_runtime(transform: Transform, box_size: (usize, usize)) -> Runtime<BoxApp> {
    Runtime::new(
        config(),
        BoxApp {
            transform,
            box_size,
        },
    )
    .unwrap()
}

#[test]
fn translation_moves_painted_geometry_only() {
    let mut rt = box_runtime(Transform::new().translation(60.0, 40.0), (40, 40));
    rt.render().unwrap();
    assert_eq!(pixel(&rt, 80, 60), RED, "translated box painted at offset");
    assert_eq!(pixel(&rt, 20, 20), BG, "original layout spot stays empty");
    assert_eq!(pixel(&rt, 59, 60), BG);
    assert_eq!(pixel(&rt, 100, 39), BG);
}

#[test]
fn negative_translation_shifts_back() {
    let mut rt = Runtime::new(config(), OffsetApp).unwrap();
    rt.render().unwrap();
    // Layout box at (100,80)-(140,120); translated by (-60,-40)
    // it paints at (40,40)-(80,80).
    assert_eq!(pixel(&rt, 60, 60), RED, "negative translation painted spot");
    assert_eq!(pixel(&rt, 120, 100), BG, "layout spot vacated");
}

struct OffsetApp;

impl Application for OffsetApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, _ctx: &mut BuildContext) -> View {
        Column::new()
            .child(SizedBox::new().height(80))
            .child(
                Row::new().child(SizedBox::new().width(100)).child(
                    Transform::new()
                        .translation(-60.0, -40.0)
                        .child(SizedBox::new().size(40, 40).background(RED)),
                ),
            )
            .build()
    }
}

#[test]
fn rotation_swaps_visual_extents_around_center() {
    let mut rt = box_runtime(
        Transform::new().rotation(std::f32::consts::FRAC_PI_2),
        (80, 20),
    );
    rt.render().unwrap();
    // Layout rect (0,0,80,20), center (40,10). Rotated 90° CW:
    // occupies x in [30,50], y in [-30,50].
    assert_eq!(pixel(&rt, 40, 40), RED, "rotated body extends downward");
    assert_eq!(pixel(&rt, 10, 10), BG, "layout corner rotated away");
    assert_eq!(pixel(&rt, 70, 10), BG, "layout far corner rotated away");
    assert_eq!(pixel(&rt, 40, 5), RED, "center column painted");
}

#[test]
fn scale_around_center_grows_painted_area() {
    let mut rt = box_runtime(Transform::new().scale(2.0), (40, 40));
    rt.render().unwrap();
    assert_eq!(pixel(&rt, 55, 55), RED, "scaled coverage reaches (55,55)");
    assert_eq!(pixel(&rt, 65, 65), BG, "outside scaled coverage");
    assert_eq!(pixel(&rt, 5, 5), RED, "center-origin scale keeps middle");
}

#[test]
fn mirror_scale_keeps_hit_and_paint_coherent() {
    let mut rt = box_runtime(Transform::new().scale_xy(-1.0, 1.0), (40, 20));
    rt.render().unwrap();
    assert_eq!(
        pixel(&rt, 30, 10),
        RED,
        "mirrored box still covers its rect"
    );
}

#[test]
fn singular_transform_paints_nothing() {
    let mut rt = box_runtime(Transform::new().scale(0.0), (40, 40));
    rt.render().unwrap();
    assert!(
        rt.frame().pixels().iter().all(|p| *p == BG),
        "zero-scale subtree is invisible"
    );
}

#[test]
fn nested_transforms_compose() {
    struct NestedApp;
    impl Application for NestedApp {
        fn build(&self, _: &MaterialTheme) -> View {
            Column::new().build()
        }
        fn build_with_context(&self, _: &MaterialTheme, _ctx: &mut BuildContext) -> View {
            Column::new()
                .child(
                    Transform::new()
                        .translation(100.0, 100.0)
                        .child(
                            Transform::new()
                                .rotation(std::f32::consts::FRAC_PI_2)
                                .child(SizedBox::new().size(80, 20).background(RED)),
                        )
                        .build(),
                )
                .build()
        }
    }
    let mut rt = Runtime::new(config(), NestedApp).unwrap();
    rt.render().unwrap();
    // Inner box center (40,10) rotated about itself, then translated:
    // painted strip around (140,110) vertical: x in [130,150], y in [70,150].
    assert_eq!(pixel(&rt, 140, 140), RED, "nested composed coverage");
    assert_eq!(
        pixel(&rt, 105, 105),
        BG,
        "layout corner empty after nesting"
    );
}

struct ClickApp {
    clicks: Arc<AtomicUsize>,
    rotate: Arc<AtomicBool>,
}

impl Application for ClickApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let mut t = Transform::new();
        if self.rotate.load(Ordering::SeqCst) {
            t = t.rotation(std::f32::consts::FRAC_PI_4);
        }
        let counter_key = WidgetKey::new("transforms", "counter");
        let count = ctx
            .state::<Signal<u32>>(&counter_key, || Signal::new(0u32))
            .clone();
        let label = format!("count {}", ctx.observe(&count));
        let clicks = self.clicks.clone();
        let counter = count.clone();
        let button = Button::new(label)
            .id(ButtonId(88))
            .min_width(80)
            .min_height(40)
            .callback(ctx, "inc", move || {
                clicks.fetch_add(1, Ordering::SeqCst);
                counter.set(counter.get() + 1);
            });
        Column::new()
            .child(t.child_ctx(ctx, button))
            .build()
            .background(theme.colors.surface)
    }

    fn on_click(&mut self, id: ButtonId) {
        if id == ButtonId(88) {
            self.clicks.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[test]
fn rotated_button_hits_by_inverse_transform() {
    let clicks = Arc::new(AtomicUsize::new(0));
    let rotate = Arc::new(AtomicBool::new(true));
    let mut rt = Runtime::new(
        config(),
        ClickApp {
            clicks: clicks.clone(),
            rotate,
        },
    )
    .unwrap();
    rt.render().unwrap();
    // Button layout rect (0,0,80,40), center (40,20), rotated 45° CW.
    // Point 30px along the rotated long axis: (61,41) must hit.
    down(&mut rt, 61, 41, 1_000_000);
    up(&mut rt, 61, 41, 1_050_000);
    assert_eq!(clicks.load(Ordering::SeqCst), 1, "rotated-axis point hits");
    // Device point (78,2) inverse-maps to layout (54,-20):
    // outside the rect, must miss even though it sits near the
    // layout bounding box.
    down(&mut rt, 78, 2, 2_000_000);
    up(&mut rt, 78, 2, 2_050_000);
    assert_eq!(
        clicks.load(Ordering::SeqCst),
        1,
        "layout-only corner misses"
    );
}

#[test]
fn transform_change_preserves_component_state() {
    let clicks = Arc::new(AtomicUsize::new(0));
    let rotate = Arc::new(AtomicBool::new(false));
    let mut rt = Runtime::new(
        config(),
        ClickApp {
            clicks: clicks.clone(),
            rotate: rotate.clone(),
        },
    )
    .unwrap();
    rt.render().unwrap();
    down(&mut rt, 40, 20, 1_000_000);
    up(&mut rt, 40, 20, 1_050_000);
    assert_eq!(clicks.load(Ordering::SeqCst), 1);
    // Rotate the subtree: identity and state must survive, and
    // the rotated target keeps working.
    rotate.store(true, Ordering::SeqCst);
    rt.rebuild().unwrap();
    down(&mut rt, 61, 41, 2_000_000);
    up(&mut rt, 61, 41, 2_050_000);
    assert_eq!(
        clicks.load(Ordering::SeqCst),
        2,
        "state + hits survive rotation change"
    );
}

#[test]
fn singular_transform_never_hits() {
    struct SingularClickApp {
        clicks: Arc<AtomicUsize>,
    }
    impl Application for SingularClickApp {
        fn build(&self, _: &MaterialTheme) -> View {
            Column::new().build()
        }
        fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
            Transform::new()
                .scale(0.0)
                .child_ctx(
                    ctx,
                    SizedBox::new()
                        .size(80, 40)
                        .child(Button::new("x").id(ButtonId(89))),
                )
                .build()
        }
        fn on_click(&mut self, id: ButtonId) {
            if id == ButtonId(89) {
                self.clicks.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
    let clicks = Arc::new(AtomicUsize::new(0));
    let mut rt = Runtime::new(
        config(),
        SingularClickApp {
            clicks: clicks.clone(),
        },
    )
    .unwrap();
    rt.render().unwrap();
    down(&mut rt, 40, 20, 1_000_000);
    up(&mut rt, 40, 20, 1_050_000);
    assert_eq!(
        clicks.load(Ordering::SeqCst),
        0,
        "singular geometry never hits"
    );
}

#[test]
fn scroll_inside_transform_still_scrolls() {
    struct App {
        controller: ScrollController,
    }
    impl Application for App {
        fn build(&self, _: &MaterialTheme) -> View {
            Column::new().build()
        }
        fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
            Transform::new()
                .translation(30.0, 10.0)
                .child_ctx(
                    ctx,
                    ScrollView::new(ScrollId(3))
                        .controller(self.controller.clone())
                        .child({
                            let mut c = Column::new();
                            for i in 0..40 {
                                c = c.child(
                                    SizedBox::new()
                                        .height(40)
                                        .child(Text::new(format!("row {i}"))),
                                );
                            }
                            c
                        }),
                )
                .build()
        }
    }
    let controller = ScrollController::new(ScrollId(3));
    let mut rt = Runtime::new(
        config(),
        App {
            controller: controller.clone(),
        },
    )
    .unwrap();
    rt.render().unwrap();
    controller.jump_to_xy(0.0, 500.0);
    rt.tick(std::time::Instant::now() + Duration::from_millis(16))
        .unwrap();
    // Drag upward inside the translated viewport (starts x=30).
    down(&mut rt, 150, 300, 1_000_000);
    move_to(&mut rt, 150, 260, 1_050_000);
    move_to(&mut rt, 150, 200, 1_100_000);
    up(&mut rt, 150, 200, 1_150_000);
    assert!(
        rt.scroll_metrics(ScrollId(3)).unwrap().offset.1 > 0.0,
        "drag inside transformed ScrollView scrolls: {:?}",
        rt.scroll_metrics(ScrollId(3))
    );
    controller.jump_to_xy(0.0, 0.0);
    rt.tick(std::time::Instant::now() + Duration::from_millis(16))
        .unwrap();
    assert_eq!(rt.scroll_metrics(ScrollId(3)).unwrap().offset.1, 0.0);
}

#[test]
fn custom_paint_receives_authoritative_local_bounds() {
    #[derive(Clone)]
    struct Recorder(Arc<Mutex<kairux::Rect>>);
    impl kairux::CustomPaint for Recorder {
        fn measure(&self) -> (usize, usize) {
            (50, 30)
        }
        fn paint(&self, canvas: &mut dyn kairux::PaintSink) {
            *self.0.lock().unwrap() = canvas.local_bounds();
            canvas.draw_rect(canvas.local_bounds(), &kairux::Paint::solid(RED));
        }
    }
    struct App {
        seen: Arc<Mutex<kairux::Rect>>,
    }
    impl Application for App {
        fn build(&self, _: &MaterialTheme) -> View {
            Column::new().build()
        }
        fn build_with_context(&self, _: &MaterialTheme, _ctx: &mut BuildContext) -> View {
            Column::new()
                .padding(5)
                .child(
                    Transform::new()
                        .rotation(0.3)
                        .child(Custom::from_paint(Recorder(self.seen.clone()))),
                )
                .build()
        }
    }
    let seen = Arc::new(Mutex::new(kairux::Rect::new(0.0, 0.0, 0.0, 0.0)));
    let mut rt = Runtime::new(config(), App { seen: seen.clone() }).unwrap();
    rt.render().unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        kairux::Rect::new(0.0, 0.0, 50.0, 30.0),
        "paint receives the resolved local bounds"
    );
}

const GO: ButtonId = ButtonId(88);

#[test]
fn ui_macro_transform_compiles_and_hits() {
    struct App {
        clicks: Arc<AtomicUsize>,
    }
    impl Application for App {
        fn build(&self, _: &MaterialTheme) -> View {
            Column::new().build()
        }
        fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
            ui!(ctx;
                Transform {
                    rotation: 0.0,
                    scale: 1.0,
                    origin: TransformOrigin::Center,
                    Button("Go") {
                        on_click: GO
                    }
                }
            )
        }
        fn on_click(&mut self, id: ButtonId) {
            if id == GO {
                self.clicks.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
    let clicks = Arc::new(AtomicUsize::new(0));
    let mut rt = Runtime::new(
        config(),
        App {
            clicks: clicks.clone(),
        },
    )
    .unwrap();
    rt.render().unwrap();
    down(&mut rt, 20, 10, 1_000_000);
    up(&mut rt, 20, 10, 1_050_000);
    assert_eq!(
        clicks.load(Ordering::SeqCst),
        1,
        "ui! Transform subtree interactive"
    );
}

#[cfg(feature = "vulkan")]
#[test]
fn transformed_scene_cpu_gpu_parity() {
    let view = Transform::new()
        .rotation(0.6)
        .scale(1.3)
        .child(
            Column::new()
                .child(SizedBox::new().size(120, 60).background(Color(200, 40, 40)))
                .child(Text::new("parity text")),
        )
        .build();
    let mut cpu = kairux::Frame::new(240, 180, BG).unwrap();
    cpu.render(&view).unwrap();
    let Some(mut gpu) = common::gpu_frame(240, 180, BG, "transformed_scene_cpu_gpu_parity") else {
        return;
    };
    gpu.render(&view).expect("GPU transformed render");
    let (mut sum, mut over, mut n) = (0u64, 0u64, 0u64);
    for (a, b) in gpu.pixels().iter().zip(cpu.pixels().iter()) {
        for (x, y) in [(a.0, b.0), (a.1, b.1), (a.2, b.2)] {
            let d = (i32::from(x) - i32::from(y)).unsigned_abs() as u64;
            sum += d;
            n += 1;
            if d > 24 {
                over += 1;
            }
        }
    }
    assert!(
        n > 0 && sum / n <= 3 && over * 100 / n.max(1) <= 2,
        "transformed parity mean={} over24={over}/{n}",
        sum / n.max(1)
    );
}

#[test]
fn animated_translation_supports_negative_offsets_without_layout_growth() {
    struct App;
    impl Application for App {
        fn build(&self, _: &MaterialTheme) -> View {
            Column::new().build()
        }
        fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
            Row::new()
                .child(SizedBox::new().width(100))
                .child(
                    kairux::widgets::AnimatedTranslation::new(WidgetKey::new("t", "anim"))
                        .translation(kairux::Point::new(-60.0, 10.0))
                        .child(SizedBox::new().size(40, 40).background(RED))
                        .build(ctx),
                )
                .build()
        }
    }
    let mut rt = Runtime::new(config(), App).unwrap();
    rt.render().unwrap();
    // Layout spot is (100,0)-(140,40); render shift (-60,+10)
    // paints at (40,10)-(80,50) while layout stays put.
    assert_eq!(
        pixel(&rt, 60, 30),
        RED,
        "negative animated translation paints shifted"
    );
    assert_eq!(pixel(&rt, 120, 20), BG, "layout spot not painted");
}

#[test]
fn gesture_pan_drives_transform_scale() {
    #[derive(Clone)]
    struct St {
        scale: Signal<f32>,
    }
    struct App {
        seen: Arc<Mutex<f32>>,
    }
    impl Application for App {
        fn build(&self, _: &MaterialTheme) -> View {
            Column::new().build()
        }
        fn build_with_context(&self, _: &MaterialTheme, ctx: &mut BuildContext) -> View {
            let st = ctx
                .state::<St>(&WidgetKey::new("t", "pan"), || St {
                    scale: Signal::new(1.0),
                })
                .clone();
            let seen = self.seen.clone();
            let scale_signal = st.scale.clone();
            let scale_now = ctx.observe(&st.scale);
            let scaled = Transform::new()
                .scale(scale_now)
                .child(SizedBox::new().size(40, 40).background(RED));
            let detector = GestureDetector::new()
                .key(WidgetKey::new("t", "pan-det"))
                .on_pan_update(move |event| {
                    let next = (scale_signal.get() + event.delta.1 * 0.01).clamp(0.4, 3.0);
                    scale_signal.set(next);
                    *seen.lock().unwrap() = next;
                })
                .child_ctx(ctx, scaled)
                .build(ctx);
            Column::new().child(detector).build()
        }
    }
    let seen = Arc::new(Mutex::new(1.0f32));
    let mut rt = Runtime::new(config(), App { seen: seen.clone() }).unwrap();
    rt.render().unwrap();
    down(&mut rt, 20, 20, 1_000_000);
    move_to(&mut rt, 20, 60, 1_050_000);
    move_to(&mut rt, 20, 120, 1_100_000);
    up(&mut rt, 20, 120, 1_150_000);
    rt.render().unwrap();
    let scale = *seen.lock().unwrap();
    assert!(scale > 1.3, "pan updates drove scale to {scale}");
    // Box 40x40 at (0,0) scaled >1.3 about center (20,20):
    // painted coverage extends past (45,45).
    assert_eq!(pixel(&rt, 45, 45), RED, "gesture-scaled box painted larger");
}

/// REN-05 regression: CPU text must respect rotated clips
/// exactly (per-pixel inverse test), not just the axis bounds.
#[test]
fn cpu_text_respects_rotated_clip_exactly() {
    struct ClippedText;
    impl kairux::CustomPaint for ClippedText {
        fn measure(&self) -> (usize, usize) {
            (200, 120)
        }
        fn paint(&self, canvas: &mut dyn kairux::PaintSink) {
            canvas.rotate(0.6);
            canvas.clip_rect(kairux::Rect::new(0.0, 0.0, 60.0, 20.0));
            canvas.draw_text(
                "HELLO WORLD HELLO",
                kairux::Point::new(0.0, 14.0),
                &kairux::TextStyle::default(),
                &kairux::FontFamily::default(),
                RED,
            );
        }
    }
    let view = Custom::from_paint(ClippedText).build();
    let mut frame = kairux::Frame::new(200, 120, BG).unwrap();
    frame.render(&view).unwrap();
    let px = |x: usize, y: usize| frame.pixels()[y * 200 + x];
    // Glyphs near local x=70 sit at device ~(52,48): inside the
    // clip AABB (axis clip would paint them) but outside the
    // rotated rect (local x > 60), so exact clipping rejects.
    assert!(
        px(52, 48) == BG && px(58, 45) == BG,
        "text outside the rotated clip is not painted: {:?} {:?}",
        px(52, 48),
        px(58, 45)
    );
    // Inside the clip some glyph pixels exist.
    assert!(
        frame
            .pixels()
            .iter()
            .any(|p| *p == RED || (p.0 > 200 && p.1 < 120)),
        "clipped text still paints inside the region"
    );
}

struct ElevatedRotatedApp;

impl Application for ElevatedRotatedApp {
    fn build(&self, _: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _: &MaterialTheme, _ctx: &mut BuildContext) -> View {
        Column::new()
            .child(SizedBox::new().height(120))
            .child(
                Row::new().child(SizedBox::new().width(160)).child(
                    Transform::new()
                        .rotation(0.5)
                        .child(
                            Container::new()
                                .size(80, 40)
                                .background(RED)
                                .elevation(16)
                                .build(),
                        )
                        .build(),
                ),
            )
            .build()
    }
}

/// M06.6 regression: an elevation shadow under rotation must
/// fall off gradually (blurred silhouette), not end in the
/// hard cliff of the former expanded-rect approximation.
/// Samples run along the outward normal below the box's
/// bottom edge: silhouette bottom is 1.5*depth = 24px past
/// the edge, blur sigma 0.6*depth, fringe ends ~53px past.
#[test]
fn transformed_elevation_shadow_falls_off_gradually() {
    let mut rt = Runtime::new(config(), ElevatedRotatedApp).unwrap();
    rt.render().unwrap();
    // Box layout rect (160,120,80,40), rotation about its
    // center (200,140). Local point rel (0, 20+t) (t beyond
    // the bottom edge) maps to center + R(0.5) * rel.
    let theta = 0.5f32;
    let (sin, cos) = theta.sin_cos();
    let sample = |t: f32| -> i32 {
        let rel_y = 20.0 + t;
        let dx = -rel_y * sin;
        let dy = rel_y * cos;
        let x = (200.0 + dx).round() as usize;
        let y = (140.0 + dy).round() as usize;
        let c = pixel(&rt, x, y);
        i32::from(c.0) + i32::from(c.1) + i32::from(c.2)
    };
    let bg = i32::from(BG.0) + i32::from(BG.1) + i32::from(BG.2);
    // Shadow present well inside the silhouette and still
    // (faintly) past its hard edge — impossible before the fix.
    for t in [4.0f32, 20.0, 28.0, 36.0] {
        assert!(
            sample(t) < bg - 6,
            "shadow must darken the surface at t={t}: {} vs bg {bg}",
            sample(t)
        );
    }
    // At t=44 (20px past the silhouette edge, ~2 sigma) only a
    // trace remains — but any darkening proves the falloff is
    // gradual: the hard-edged version is exactly bg there.
    assert!(
        sample(44.0) < bg,
        "fringe must still darken at t=44: {} vs bg {bg}",
        sample(44.0)
    );
    // Fully faded far outside the fringe.
    assert_eq!(sample(80.0), bg, "no shadow residue at t=80");
    // No cliff: consecutive 2px steps change luminance gently.
    let mut prev = sample(0.0);
    let mut max_step = 0i32;
    for i in 1..=28 {
        let cur = sample(i as f32 * 2.0);
        max_step = max_step.max((cur - prev).abs());
        prev = cur;
    }
    assert!(
        max_step < 75,
        "shadow edge must not cliff (max 2px luminance step {max_step}, hard edge was ~200)"
    );
}

fn elevated_rotated_view(depth: u8) -> View {
    Column::new()
        .child(SizedBox::new().height(120))
        .child(
            Row::new().child(SizedBox::new().width(160)).child(
                Transform::new()
                    .rotation(0.5)
                    .child(
                        Container::new()
                            .size(80, 40)
                            .background(RED)
                            .elevation(depth)
                            .build(),
                    )
                    .build(),
            ),
        )
        .build()
}

/// M06.6 damage coverage: shrinking a transformed elevation
/// must repaint the whole old blurred fringe — no stale
/// shadow pixels may survive a Partial frame.
#[test]
fn transformed_shadow_shrink_leaves_no_stale_fringe() {
    use kairux::BackendPreference;
    use kairux::engine::Frame;

    let mut frame = Frame::with_backend_preference(480, 640, BG, BackendPreference::Cpu).unwrap();
    frame.render(&elevated_rotated_view(16)).unwrap();
    frame.render(&elevated_rotated_view(2)).unwrap();
    let reused_or_partial = frame.pixels().to_vec();

    let mut reference =
        Frame::with_backend_preference(480, 640, BG, BackendPreference::Cpu).unwrap();
    reference.render(&elevated_rotated_view(2)).unwrap();
    assert_eq!(
        reused_or_partial,
        reference.pixels(),
        "partial repaint after elevation shrink must match a clean full render everywhere"
    );
}
