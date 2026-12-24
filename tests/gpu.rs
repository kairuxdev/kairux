//! Phase 05A GPU backend integration.
//!
//! Without the `vulkan` feature, a GPU preference must fail
//! cleanly (Unsupported) — never silently fall back. With
//! it, the test renders a small scene offscreen on real
//! Vulkan hardware when available and compares against the
//! CPU backend with explicit tolerances (SDF analytic AA vs
//! painter coverage differ legitimately at edges): mean
//! error per channel < 2, under 2% of samples beyond 8.
//! On machines without a Vulkan loader/device, GPU
//! creation goes through `common::gpu_frame`: it prints
//! an explicit SKIP line and returns (TST-09). With
//! `KAIRUX_STRICT_GPU=1` the same failure is a hard FAIL,
//! so a skipped test is never reported as executed.

#[path = "common/mod.rs"]
mod common;

#[allow(unused_imports)] // Column/Text used only in vulkan-gated tests
use kairux::widgets::{Column, Custom, Text, Widget};
use kairux::{
    BackendPreference, BlendMode, Brush, Color, CustomPaint, Frame, Paint, PaintSink, Path, Point,
    Rect,
};

struct Scene;
impl CustomPaint for Scene {
    fn measure(&self) -> (usize, usize) {
        (200, 120)
    }
    fn paint(&self, canvas: &mut dyn PaintSink) {
        canvas.draw_rect(
            Rect::new(0.0, 0.0, 200.0, 120.0),
            &Paint {
                brush: Brush::LinearGradient {
                    from: Point::new(0.0, 0.0),
                    to: Point::new(0.0, 120.0),
                    top: Color(255, 0, 0),
                    bottom: Color(0, 0, 255),
                },
                ..Paint::default()
            },
        );
        canvas.draw_rounded_rect(
            Rect::new(60.0, 35.0, 80.0, 50.0),
            10.0,
            &Paint::solid(Color(0, 220, 0)),
        );
        canvas.draw_rect(
            Rect::new(8.0, 8.0, 16.0, 16.0),
            &Paint::solid(Color(255, 255, 255)),
        );
    }
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_readback_is_allocated_only_when_requested() {
    let Some(mut gpu) = common::gpu_frame(200, 120, Color(10, 10, 10), "lazy readback") else {
        return;
    };
    assert!(gpu.pixels().is_empty());
    gpu.set_gpu_readback(false);
    let view = Custom::from_paint(Scene).build();
    gpu.render(&view).unwrap();
    assert!(gpu.pixels().is_empty());
    gpu.readback();
    assert_eq!(gpu.pixels()[60 * 200 + 100], Color(0, 220, 0));
    gpu.set_gpu_readback(false);
    assert!(gpu.pixels().is_empty());
    gpu.set_gpu_readback(true);
    gpu.render(&view).unwrap();
    gpu.readback();
    assert_eq!(gpu.pixels()[60 * 200 + 100], Color(0, 220, 0));
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_texture_cache_keeps_shared_image_identity_alive() {
    use kairux::widgets::{Container, RgbImage};
    use std::sync::Arc;

    let Some(mut gpu) = common::gpu_frame(200, 120, Color(0, 0, 0), "shared image identity") else {
        return;
    };
    let pixels: Arc<[u8]> = vec![240, 32, 16].into();
    let weak = Arc::downgrade(&pixels);
    let view = RgbImage::new_shared(pixels, 1, 1)
        .unwrap()
        .cover(200, 120)
        .build();
    gpu.render(&view).unwrap();
    assert_eq!(gpu.pixels()[60 * 200 + 100], Color(240, 32, 16));
    drop(view);
    let empty = Container::new().build();
    gpu.render(&empty).unwrap();
    gpu.render(&empty).unwrap();
    assert!(weak.upgrade().is_some(), "cached pointer must remain valid");
    gpu.release_gpu_caches();
    assert!(
        weak.upgrade().is_none(),
        "cache release must drop the source"
    );
}

/// Several different images in one frame must all be drawn.
#[cfg(feature = "vulkan")]
#[test]
fn gpu_draws_every_shared_image_of_a_column() {
    use kairux::widgets::{Column, RgbImage};

    let Some(mut gpu) = common::gpu_frame(100, 200, Color(0, 0, 0), "image column") else {
        return;
    };
    let colors = [[240, 32, 16], [16, 240, 32], [32, 16, 240], [200, 200, 40]];
    let view = colors
        .iter()
        .fold(Column::new(), |column, color| {
            let image = RgbImage::new_shared(color.repeat(60 * 30).into(), 60, 30).unwrap();
            column.child(image.cover(60, 30).build())
        })
        .build();
    for _ in 0..3 {
        gpu.render(&view).unwrap();
        for (index, [r, g, b]) in colors.into_iter().enumerate() {
            let pixel = gpu.pixels()[(15 + index * 30) * 100 + 30];
            assert_eq!(pixel, Color(r, g, b), "image {index}");
        }
    }
}

#[cfg(feature = "vulkan")]
#[test]
#[ignore = "run explicitly to measure Vulkan resource lifecycle on the local device"]
fn gpu_resource_lifecycle_report() {
    use kairux::widgets::{Column, Text};
    use kairux::{BackendPreference, Frame};
    use std::time::Instant;

    for (width, height) in [(954, 1072), (1920, 1080), (2560, 1440)] {
        for _ in 0..3 {
            let start = Instant::now();
            let mut frame = Frame::with_backend_preference(
                width,
                height,
                Color(6, 10, 21),
                BackendPreference::Gpu,
            )
            .expect("Vulkan device required for lifecycle report");
            let init_us = start.elapsed().as_micros();
            let cold = frame.gpu_info().memory_bytes;
            frame.set_gpu_readback(false);
            let disabled = frame.gpu_info().memory_bytes;
            let view = Column::new()
                .child(Text::new("Kairux graphics sample").size(24.0))
                .build();
            let start = Instant::now();
            frame.render(&view).unwrap();
            let first_us = start.elapsed().as_micros();
            let drawn = frame.gpu_info().memory_bytes;
            frame.readback();
            let info = frame.gpu_info();
            println!(
                "{width}x{height} device={} init_us={init_us} first_us={first_us} bytes_cold={cold} disabled={disabled} drawn={drawn} readback={}",
                info.device_name, info.memory_bytes
            );
        }
    }
}

#[test]
fn gpu_preference_without_vulkan_feature_errors() {
    #[cfg(not(feature = "vulkan"))]
    {
        let result =
            Frame::with_backend_preference(200, 120, Color(10, 10, 10), BackendPreference::Gpu);
        assert!(
            result.is_err(),
            "Gpu without the feature must fail explicitly"
        );
    }
    #[cfg(feature = "vulkan")]
    {
        // Covered by the offscreen test below.
    }
}

#[test]
fn cpu_preference_and_auto_stay_on_cpu() {
    let view = Custom::from_paint(Scene).build();
    // Explicit Cpu always stays on CPU (no Vulkan info).
    let mut cpu =
        Frame::with_backend_preference(200, 120, Color(10, 10, 10), BackendPreference::Cpu)
            .expect("CPU frame");
    assert_eq!(cpu.gpu_info().device_name, "");
    assert_eq!(cpu.backend_reason(), "explicit-cpu");
    cpu.render(&view).expect("CPU render");
    assert_eq!(cpu.pixels()[60 * 200 + 100], Color(0, 220, 0));
    // Auto (06F) resolves once: GPU on eligible hardware,
    // CPU otherwise; either way the scene renders correctly.
    let mut auto =
        Frame::with_backend_preference(200, 120, Color(10, 10, 10), BackendPreference::Auto)
            .expect("Auto frame");
    auto.render(&view).expect("Auto render");
    assert_eq!(auto.pixels()[60 * 200 + 100], Color(0, 220, 0));
    assert!(
        matches!(
            auto.backend_reason(),
            "auto-gpu-hardware"
                | "auto-software-gpu"
                | "auto-gpu-unavailable"
                | "auto-cpu-no-vulkan-feature"
        ),
        "auto reason: {}",
        auto.backend_reason()
    );
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_offscreen_render_matches_cpu_within_tolerance() {
    let view = Custom::from_paint(Scene).build();
    let Some(mut gpu) = common::gpu_frame(
        200,
        120,
        Color(10, 10, 10),
        "gpu_offscreen_render_matches_cpu_within_tolerance",
    ) else {
        return;
    };
    let info = gpu.gpu_info();
    assert!(info.available, "GPU backend must report availability");
    assert!(
        !info.device_name.is_empty(),
        "device name from Vulkan properties"
    );
    gpu.render(&view).expect("GPU render");
    assert_eq!(
        gpu.pixels()[60 * 200 + 100],
        Color(0, 220, 0),
        "center rect"
    );
    let square = gpu.pixels()[16 * 200 + 16];
    assert!(
        square.0 >= 250 && square.1 >= 250 && square.2 >= 250,
        "white square (SDF AA): {square:?}"
    );
    let stats = gpu.frame_stats();
    assert!(
        stats.gpu_draw_calls >= 1,
        "rects drawn on GPU (batched): {}",
        stats.gpu_draw_calls
    );
    assert!(stats.gpu_memory_bytes > 0, "GPU resources accounted");
    // Second frame reuses the fence/context safely.
    gpu.render(&view).expect("GPU render 2");
    assert_eq!(gpu.pixels()[60 * 200 + 100], Color(0, 220, 0));

    let mut cpu = Frame::new(200, 120, Color(10, 10, 10)).unwrap();
    cpu.render(&view).unwrap();
    let (mut sum, mut over) = (0u64, 0u64);
    let mut max_err = 0i32;
    for (a, b) in gpu.pixels().iter().zip(cpu.pixels().iter()) {
        for (x, y) in [(a.0, b.0), (a.1, b.1), (a.2, b.2)] {
            let d = (i32::from(x) - i32::from(y)).abs();
            sum += d as u64;
            max_err = max_err.max(d);
            if d > 8 {
                over += 1;
            }
        }
    }
    let samples = (200 * 120 * 3) as u64;
    let mean = sum as f64 / samples as f64;
    assert!(mean < 2.0, "mean channel error {mean} (max {max_err})");
    assert!(
        over * 100 < samples * 2,
        "samples over tolerance 8: {over}/{samples}"
    );
}

/// Mean/max channel error between two equal-length frames.
#[allow(dead_code)] // used only with the vulkan feature
fn channel_error(gpu_px: &[Color], cpu_px: &[Color]) -> (f64, i32, u64) {
    assert_eq!(gpu_px.len(), cpu_px.len());
    let (mut sum, mut over, mut max_err) = (0u64, 0u64, 0i32);
    for (a, b) in gpu_px.iter().zip(cpu_px.iter()) {
        for (x, y) in [(a.0, b.0), (a.1, b.1), (a.2, b.2)] {
            let d = (i32::from(x) - i32::from(y)).abs();
            sum += d as u64;
            max_err = max_err.max(d);
            if d > 8 {
                over += 1;
            }
        }
    }
    let samples = (gpu_px.len() * 3) as u64;
    (sum as f64 / samples as f64, max_err, over)
}

#[allow(dead_code)] // constructed only in vulkan-gated tests
struct VectorScene;
impl CustomPaint for VectorScene {
    fn measure(&self) -> (usize, usize) {
        (240, 200)
    }
    fn paint(&self, canvas: &mut dyn PaintSink) {
        // Filled circle (coverage mask path, not rect fast path).
        let mut c = Path::new();
        c.add_circle(Point::new(45.0, 45.0), 30.0);
        canvas.draw_path(&c, &Paint::solid(Color(220, 60, 60)));
        // Cubic stroke.
        let mut s = Path::new();
        s.move_to(Point::new(100.0, 80.0));
        s.cubic_to(
            Point::new(140.0, 10.0),
            Point::new(180.0, 110.0),
            Point::new(220.0, 40.0),
        );
        canvas.draw_path(&s, &Paint::stroke(Color(40, 220, 120), 5.0));
        // Rotated (stencil) clip: circle visible only inside.
        canvas.save();
        canvas.translate(kairux::Vector::new(185.0, 55.0));
        canvas.rotate(0.5);
        canvas.clip_rect(Rect::new(-38.0, -16.0, 76.0, 32.0));
        let mut cc = Path::new();
        cc.add_circle(Point::new(0.0, 0.0), 45.0);
        canvas.draw_path(&cc, &Paint::solid(Color(40, 40, 230)));
        canvas.restore();
        // Popped: this rect covers a clip-rejected point.
        canvas.draw_rect(
            Rect::new(195.0, 80.0, 14.0, 14.0),
            &Paint::solid(Color(230, 60, 200)),
        );
    }
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_vector_and_transformed_clip_match_cpu() {
    let view = Custom::from_paint(VectorScene).build();
    let Some(mut gpu) = common::gpu_frame(
        240,
        200,
        Color(12, 12, 16),
        "gpu_vector_and_transformed_clip_match_cpu",
    ) else {
        return;
    };
    gpu.render(&view).expect("GPU vector render");
    let info = gpu.gpu_info();
    assert!(info.path_masks >= 3, "masks cached: {}", info.path_masks);
    assert!(
        info.mask_misses >= 3,
        "first frame misses: {}",
        info.mask_misses
    );
    assert!(
        info.vector_triangles >= 6,
        "vector tris: {}",
        info.vector_triangles
    );
    assert_eq!(
        gpu.pixels()[45 * 240 + 45],
        Color(220, 60, 60),
        "circle center"
    );
    assert_eq!(
        gpu.pixels()[57 * 240 + 206],
        Color(40, 40, 230),
        "inside rotated clip"
    );
    assert_eq!(
        gpu.pixels()[87 * 240 + 202],
        Color(230, 60, 200),
        "pop released the clip (pink rect over rejected point)"
    );
    // Second identical frame: since 06C it is reused whole
    // (ReusePrevious) — no mask lookups at all. A changed
    // frame would hit the mask cache instead.
    gpu.render(&view).expect("GPU vector render 2");
    let info2 = gpu.gpu_info();
    assert!(
        gpu.frame_stats().reused_frame || info2.mask_hits >= 3,
        "second frame must reuse or hit mask cache: hits={}",
        info2.mask_hits
    );
    assert_eq!(info2.mask_misses, info.mask_misses, "no new misses");

    let mut cpu = Frame::new(240, 200, Color(12, 12, 16)).unwrap();
    cpu.render(&view).unwrap();
    let (mean, max_err, over) = channel_error(gpu.pixels(), cpu.pixels());
    assert!(mean < 2.0, "vector mean error {mean} (max {max_err})");
    assert!(
        over * 100 < (240 * 200 * 3) * 2,
        "vector samples over tolerance: {over}"
    );

    // Fractional density: same scene at 1.5x on both backends.
    gpu.resize_with_density_f32(240, 200, 1.5).unwrap();
    cpu.resize_with_density_f32(240, 200, 1.5).unwrap();
    gpu.render(&view).expect("GPU vector at density 1.5");
    cpu.render(&view).unwrap();
    let (mean, max_err, _) = channel_error(gpu.pixels(), cpu.pixels());
    assert!(mean < 2.0, "density 1.5 mean error {mean} (max {max_err})");
}

#[allow(dead_code)] // constructed only in vulkan-gated tests
struct AnisoLinearScene;
impl CustomPaint for AnisoLinearScene {
    fn measure(&self) -> (usize, usize) {
        (240, 120)
    }
    fn paint(&self, canvas: &mut dyn PaintSink) {
        // KMF.3-H: linear gradient under diag(4, 1); the
        // local point (0, 10) (device (0, 10)) is t = 0.5.
        canvas.save();
        canvas.scale(4.0, 1.0);
        canvas.draw_rect(
            Rect::new(0.0, 0.0, 50.0, 50.0),
            &Paint {
                brush: Brush::linear_multi(
                    Point::new(0.0, 0.0),
                    Point::new(10.0, 10.0),
                    vec![
                        kairux::GradientStop::new(0.0, Color(0, 0, 0)),
                        kairux::GradientStop::new(1.0, Color(255, 255, 255)),
                    ],
                ),
                ..Paint::default()
            },
        );
        canvas.restore();
    }
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_anisotropic_linear_gradient_matches_cpu() {
    let view = Custom::from_paint(AnisoLinearScene).build();
    let mut cpu = Frame::new(240, 120, Color(12, 12, 16)).unwrap();
    cpu.render(&view).unwrap();
    // Device (0, 10) is local (0, 10): t = 0.5 -> mid gray.
    let mid = cpu.pixels()[10 * 240];
    assert!(
        (100..=155).contains(&i32::from(mid.0)),
        "CPU t=0.5 midpoint: {mid:?}"
    );
    let Some(mut gpu) = common::gpu_frame(
        240,
        120,
        Color(12, 12, 16),
        "gpu_anisotropic_linear_gradient_matches_cpu",
    ) else {
        return;
    };
    gpu.render(&view).expect("GPU aniso linear render");
    let (mean, max_err, over) = channel_error(gpu.pixels(), cpu.pixels());
    assert!(mean < 2.0, "aniso linear mean error {mean} (max {max_err})");
    assert!(
        over * 100 < (240 * 120 * 3) * 2,
        "aniso linear samples over tolerance: {over}"
    );
}

#[allow(dead_code)] // constructed only in vulkan-gated tests
struct ThinStripScene;
impl CustomPaint for ThinStripScene {
    fn measure(&self) -> (usize, usize) {
        (200, 40)
    }
    fn paint(&self, canvas: &mut dyn PaintSink) {
        // Horizontal strip, 0.3 px tall at y 10.3..10.6
        // (slanted ends avoid the rect fast path).
        let mut h = Path::new();
        h.move_to(Point::new(0.0, 10.3));
        h.line_to(Point::new(100.0, 10.3));
        h.line_to(Point::new(102.0, 10.6));
        h.line_to(Point::new(2.0, 10.6));
        h.close();
        canvas.draw_path(&h, &Paint::solid(Color(255, 255, 255)));
        // Vertical curved strip (avoids the rect fast path):
        // spans x ~11.3..13.8 at y=20 (analytic coverage of
        // pixel (11, 20) is ~0.7 of its width).
        let mut v = Path::new();
        v.move_to(Point::new(10.3, 0.0));
        v.line_to(Point::new(10.6, 0.0));
        v.quad_to(Point::new(16.0, 20.0), Point::new(12.6, 40.0));
        v.line_to(Point::new(12.3, 40.0));
        v.close();
        canvas.draw_path(&v, &Paint::solid(Color(255, 255, 255)));
    }
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_thin_strip_coverage_matches_analytic() {
    // MAT-13/KMF.8: analytic coverage of a 0.3px strip is
    // 0.3 -> gray ~85 over the dark background. CPU scanline
    // integrates analytically (within a few LSB); GPU S=8
    // point sampling quantizes to 2/8 = 0.25 (within one
    // sample step of analytic). Algorithms intentionally
    // differ; both must meet the analytic contract.
    let view = Custom::from_paint(ThinStripScene).build();
    let mut cpu = Frame::new(200, 40, Color(12, 12, 16)).unwrap();
    cpu.render(&view).unwrap();
    let analytic = 85;
    let cpu_h = cpu.pixels()[10 * 200 + 50];
    let cpu_v = cpu.pixels()[20 * 200 + 11];
    // CPU scanline integrates with 4 sub-rows: the 0.3 strip
    // covers exactly 1 of 4 sub-rows (0.25) -> gray ~73.
    assert!(
        (i32::from(cpu_h.0) - 73).abs() <= 3,
        "CPU horizontal strip sub-row coverage: {cpu_h:?}"
    );
    assert!(
        (i32::from(cpu_v.0) - 182).abs() <= 20,
        "CPU vertical strip analytic ~0.7 coverage: {cpu_v:?}"
    );
    let Some(mut gpu) = common::gpu_frame(
        200,
        40,
        Color(12, 12, 16),
        "gpu_thin_strip_coverage_matches_analytic",
    ) else {
        return;
    };
    gpu.render(&view).unwrap();
    let gpu_h = gpu.pixels()[10 * 200 + 50];
    let gpu_v = gpu.pixels()[20 * 200 + 11];
    assert!(
        (i32::from(gpu_h.0) - analytic).abs() <= 35,
        "GPU horizontal strip within one sample step: {gpu_h:?}"
    );
    assert!(
        (i32::from(gpu_v.0) - 182).abs() <= 38,
        "GPU vertical strip within one sample step of analytic: {gpu_v:?}"
    );
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_text_matches_cpu_and_persists_across_frames() {
    let view = Column::new()
        .child(
            Text::new("Hola GPU 0123 — texto ñandú rápido")
                .size(20.0)
                .color(Color(255, 255, 255))
                .build(),
        )
        .child(
            Text::new("Segunda linea 456")
                .size(14.0)
                .color(Color(255, 220, 120))
                .build(),
        )
        .build();
    let Some(mut gpu) = common::gpu_frame(
        320,
        120,
        Color(10, 10, 10),
        "gpu_text_matches_cpu_and_persists_across_frames",
    ) else {
        return;
    };
    gpu.render(&view).expect("GPU text render");
    let info = gpu.gpu_info();
    assert!(
        info.atlas_glyphs > 0,
        "glyphs in atlas: {}",
        info.atlas_glyphs
    );
    assert!(
        info.atlas_uploads >= 1,
        "atlas uploads: {}",
        info.atlas_uploads
    );
    assert!(
        info.text_draw_calls >= 1,
        "text draws: {}",
        info.text_draw_calls
    );
    let frame1: Vec<Color> = gpu.pixels().to_vec();
    gpu.render(&view).expect("GPU text render 2");
    assert_eq!(
        gpu.pixels(),
        frame1.as_slice(),
        "second frame identical (buffers cleared, cache hits)"
    );
    let mut cpu = Frame::new(320, 120, Color(10, 10, 10)).unwrap();
    cpu.render(&view).unwrap();
    let (mean, max_err, over) = channel_error(gpu.pixels(), cpu.pixels());
    assert!(mean < 2.0, "text mean error {mean} (max {max_err})");
    assert!(
        over * 100 < (320 * 120 * 3) * 2,
        "text over tolerance: {over}"
    );
}

/// Letters that touch must not erase each other, and neither
/// must one text over another.
#[cfg(feature = "vulkan")]
#[test]
fn gpu_keeps_text_under_overlapping_glyphs() {
    struct Overlaid;
    impl CustomPaint for Overlaid {
        fn measure(&self) -> (usize, usize) {
            (320, 60)
        }
        fn paint(&self, canvas: &mut dyn PaintSink) {
            use kairux::typography::{FontFamily, TextStyle};
            let style = TextStyle {
                size: 32.0,
                ..TextStyle::default()
            };
            let mut text = |x, value: &str, color| {
                canvas.draw_text(
                    value,
                    Point::new(x, 10.0),
                    &style,
                    &FontFamily::Roboto,
                    color,
                );
            };
            text(10.0, "WWWWWW", Color(255, 60, 60));
            text(18.0, "OOOOOO", Color(60, 220, 255));
        }
    }

    let tight = Text::new("WAVE offset")
        .size(36.0)
        .letter_spacing(-8.0)
        .color(Color(255, 255, 255))
        .build();
    for view in [tight, Custom::new(std::sync::Arc::new(Overlaid)).build()] {
        let Some(mut gpu) = common::gpu_frame(320, 80, Color(10, 10, 10), "text overlap") else {
            return;
        };
        let mut cpu = Frame::new(320, 80, Color(10, 10, 10)).unwrap();
        for _ in 0..2 {
            gpu.render(&view).unwrap();
        }
        cpu.render(&view).unwrap();
        let (mean, max_err, _) = channel_error(gpu.pixels(), cpu.pixels());
        assert!(mean < 0.1 && max_err <= 6, "mean {mean} max {max_err}");
    }
}

/// Color glyphs next to letters, over them, rotated and in a
/// layer look the same on both backends.
#[cfg(feature = "vulkan")]
#[test]
fn gpu_emoji_match_cpu() {
    use kairux::typography::{Font, FontFamily};
    const FONTS: [&[u8]; 2] = [
        include_bytes!("fixtures/fonts/NotoColorEmoji-COLR-Subset.ttf"),
        include_bytes!("fixtures/fonts/NotoColorEmoji-CBDT-Subset.ttf"),
    ];
    let text = |spacing: f32| {
        Text::new("Va😀W👨\u{200D}👩\u{200D}👧o🇨🇴1\u{FE0F}\u{20E3}j")
            .size(30.0)
            .letter_spacing(spacing)
            .color(Color(255, 200, 200))
            .build()
    };
    let views = [
        text(0.0),
        text(-9.0),
        text(-9.0).opacity(140),
        kairux::core::transform_view(
            kairux::core::Transform2D::from_rotation(0.2),
            kairux::core::TransformOrigin::default(),
            text(0.0),
        ),
    ];
    for data in FONTS {
        for (index, view) in views.iter().enumerate() {
            let name = "gpu_emoji_match_cpu";
            let Some(mut gpu) = common::gpu_frame(320, 100, Color(20, 30, 40), name) else {
                return;
            };
            let mut cpu = Frame::new(320, 100, Color(20, 30, 40)).unwrap();
            for frame in [&mut gpu, &mut cpu] {
                let fonts = frame.typography_mut();
                let font = Font::new(FontFamily::custom("Emoji"), data);
                let id = fonts.register(font).unwrap();
                fonts.register_fallback(id).unwrap();
                for _ in 0..2 {
                    frame.render(view).unwrap();
                }
            }
            let (mean, max_err, over) = channel_error(gpu.pixels(), cpu.pixels());
            println!("view {index}: mean {mean} max {max_err} over {over}");
            let (mean_limit, max_limit) = match index {
                // A letter over an emoji is merged with it, which
                // leaves its edges without the gamma of the text.
                1 => (0.2, 80),
                // Rotated text samples its images differently.
                3 => (2.0, 255),
                _ => (0.1, 24),
            };
            assert!(
                mean < mean_limit && max_err <= max_limit,
                "view {index}: mean {mean} max {max_err}"
            );
        }
    }
}

#[allow(dead_code)] // constructed only in vulkan-gated tests
struct BlendScene;
impl CustomPaint for BlendScene {
    fn measure(&self) -> (usize, usize) {
        (80, 60)
    }
    fn paint(&self, canvas: &mut dyn PaintSink) {
        let mut c = Path::new();
        c.add_circle(Point::new(40.0, 30.0), 20.0);
        // 9-stop gradient: beyond the GPU shader's fixed
        // 8 stops — strict mode must reject explicitly.
        let stops: Vec<_> = (0..9)
            .map(|i| kairux::GradientStop::new(i as f32 / 8.0, Color(200, 100, 50)))
            .collect();
        canvas.draw_path(
            &c,
            &Paint {
                blend_mode: BlendMode::Multiply,
                brush: Brush::linear_multi(Point::new(20.0, 10.0), Point::new(60.0, 50.0), stops),
                ..Paint::default()
            },
        );
    }
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_strict_rejects_unsupported_blend_path() {
    let view = Custom::from_paint(BlendScene).build();
    let Some(mut gpu) = common::gpu_frame(
        80,
        60,
        Color(10, 10, 10),
        "gpu_strict_rejects_unsupported_blend_path",
    ) else {
        return;
    };
    let result = gpu.render(&view);
    assert!(
        result.is_err(),
        "strict GPU must reject >8-stop path gradients explicitly"
    );
}

#[allow(dead_code)] // constructed only in vulkan-gated tests
struct LayerScene;
impl CustomPaint for LayerScene {
    fn measure(&self) -> (usize, usize) {
        (240, 300)
    }
    fn paint(&self, canvas: &mut dyn PaintSink) {
        canvas.draw_rect(
            Rect::new(0.0, 0.0, 240.0, 300.0),
            &Paint::solid(Color(40, 44, 60)),
        );
        // Group opacity: overlap must blend once as a group.
        canvas.save_layer(&kairux::LayerOptions::default().with_opacity(128));
        canvas.draw_rect(
            Rect::new(10.0, 10.0, 70.0, 50.0),
            &Paint::solid(Color(255, 0, 0)),
        );
        canvas.draw_circle(
            Point::new(60.0, 45.0),
            25.0,
            &Paint::solid(Color(0, 0, 255)),
        );
        canvas.restore_layer();
        // Nested layers.
        canvas.save_layer(&kairux::LayerOptions::default().with_opacity(200));
        canvas.draw_rect(
            Rect::new(110.0, 10.0, 80.0, 60.0),
            &Paint::solid(Color(255, 255, 0)),
        );
        canvas.save_layer(&kairux::LayerOptions::default().with_opacity(128));
        canvas.draw_rect(
            Rect::new(130.0, 25.0, 50.0, 40.0),
            &Paint::solid(Color(0, 200, 0)),
        );
        canvas.restore_layer();
        canvas.restore_layer();
        // Gaussian blur layer.
        canvas.save_layer(
            &kairux::LayerOptions::default()
                .with_filter(kairux::ImageFilter::GaussianBlur { sigma: 3.0 }),
        );
        canvas.draw_rect(
            Rect::new(20.0, 90.0, 60.0, 40.0),
            &Paint::solid(Color(255, 255, 255)),
        );
        canvas.restore_layer();
        // Drop shadow layer.
        canvas.save_layer(&kairux::LayerOptions::default().with_filter(
            kairux::ImageFilter::DropShadow {
                color: kairux::ColorA::new(0, 0, 0, 200),
                offset: kairux::Vector::new(6.0, 4.0),
                blur_sigma: 2.0,
                spread: 2.0,
            },
        ));
        canvas.draw_rect(
            Rect::new(170.0, 90.0, 50.0, 40.0),
            &Paint::solid(Color(230, 230, 255)),
        );
        canvas.restore_layer();
        // Gradient opacity mask.
        canvas.push_opacity_mask(&kairux::OpacityMask::linear_gradient(
            Point::new(10.0, 150.0),
            Point::new(110.0, 150.0),
            vec![
                kairux::GradientStop::new(0.0, Color(255, 255, 255)),
                kairux::GradientStop::with_alpha(1.0, Color(255, 255, 255), 0),
            ],
        ));
        canvas.save_layer(&kairux::LayerOptions::default());
        canvas.draw_rect(
            Rect::new(10.0, 150.0, 100.0, 40.0),
            &Paint::solid(Color(80, 255, 140)),
        );
        canvas.restore_layer();
        canvas.pop_opacity_mask();
        // Path opacity mask.
        let mut mp = Path::new();
        mp.add_circle(Point::new(180.0, 170.0), 30.0);
        canvas.push_opacity_mask(&kairux::OpacityMask::path(
            mp,
            kairux::Transform2D::IDENTITY,
        ));
        canvas.save_layer(&kairux::LayerOptions::default());
        canvas.draw_rect(
            Rect::new(140.0, 140.0, 90.0, 70.0),
            &Paint::solid(Color(255, 170, 60)),
        );
        canvas.restore_layer();
        canvas.pop_opacity_mask();
        // Multiply layer blend.
        canvas.save_layer(&kairux::LayerOptions::default().with_blend_mode(BlendMode::Multiply));
        canvas.draw_rect(
            Rect::new(20.0, 220.0, 90.0, 50.0),
            &Paint::solid(Color(255, 120, 120)),
        );
        canvas.restore_layer();
        // Backdrop blur over drawn content.
        canvas.draw_backdrop_blur(Rect::new(120.0, 220.0, 90.0, 50.0), 3.0, 255);
        canvas.draw_rect(
            Rect::new(130.0, 230.0, 30.0, 30.0),
            &Paint::solid(Color(255, 255, 255)),
        );
    }
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_layers_effects_match_cpu() {
    let view = Column::new()
        .child(Custom::from_paint(LayerScene).build())
        .child(
            Text::new("texto en capa 0123")
                .size(16.0)
                .color(Color(255, 255, 255))
                .build()
                .opacity(180),
        )
        .build();
    let Some(mut gpu) =
        common::gpu_frame(240, 330, Color(12, 12, 16), "gpu_layers_effects_match_cpu")
    else {
        return;
    };
    gpu.render(&view).expect("GPU layers render");
    let info = gpu.gpu_info();
    assert!(
        info.layers_completed >= 6,
        "layers completed: {}",
        info.layers_completed
    );
    assert!(
        info.layer_depth_max >= 2,
        "nesting depth: {}",
        info.layer_depth_max
    );
    assert!(
        info.targets_allocated >= 6,
        "targets allocated: {}",
        info.targets_allocated
    );
    assert!(
        info.effect_passes >= 6,
        "effect passes: {}",
        info.effect_passes
    );
    gpu.render(&view).expect("GPU layers render 2");
    let info2 = gpu.gpu_info();
    assert!(
        info2.targets_reused > 0 || info2.targets_allocated == info.targets_allocated,
        "second frame reuses pooled targets (reused={}, allocated {}->{})",
        info2.targets_reused,
        info.targets_allocated,
        info2.targets_allocated
    );
    let mut cpu = Frame::new(240, 330, Color(12, 12, 16)).unwrap();
    cpu.render(&view).unwrap();
    let (mean, max_err, over) = channel_error(gpu.pixels(), cpu.pixels());
    assert!(mean < 2.0, "layers mean error {mean} (max {max_err})");
    assert!(
        over * 100 < (240 * 330 * 3) * 2,
        "layers samples over tolerance: {over}"
    );
}

#[allow(dead_code)] // constructed only in vulkan-gated tests
struct DeepLayerScene;
impl CustomPaint for DeepLayerScene {
    fn measure(&self) -> (usize, usize) {
        (240, 200)
    }
    fn paint(&self, canvas: &mut dyn PaintSink) {
        // 9 nested layers: beyond the GPU depth limit (8).
        for _ in 0..9 {
            canvas.save_layer(&kairux::LayerOptions::default().with_opacity(200));
        }
        canvas.draw_rect(
            Rect::new(10.0, 10.0, 20.0, 20.0),
            &Paint::solid(Color(255, 0, 0)),
        );
        for _ in 0..9 {
            canvas.restore_layer();
        }
    }
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_strict_rejects_excessive_layer_depth() {
    let view = Custom::from_paint(DeepLayerScene).build();
    let Some(mut gpu) = common::gpu_frame(
        240,
        200,
        Color(12, 12, 16),
        "gpu_strict_rejects_excessive_layer_depth",
    ) else {
        return;
    };
    assert!(
        gpu.render(&view).is_err(),
        "strict GPU must reject >8 nested layers explicitly"
    );
}

#[test]
fn cpu_backend_rejects_native_surface_attach() {
    // The CPU backend has no native presentation: attach
    // must report false and stay in mirror mode (the
    // Android CPU path then presents via ANativeWindow_lock).
    let mut frame = Frame::new(16, 16, Color(0, 0, 0)).unwrap();
    // SAFETY: the CPU backend rejects attachment without
    // ever dereferencing the surface (default trait impl
    // returns false), so a dangling handle suffices here
    // and is never passed to a driver.
    let surface =
        unsafe { kairux::NativeSurface::android(std::ptr::NonNull::dangling().as_ptr(), 0, 0) };
    assert!(!frame.set_native_surface(&surface));
    assert!(!frame.presents_natively());
    // Detach with nothing attached is a safe no-op.
    frame.clear_native_surface();
    assert!(!frame.presents_natively());
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_detach_without_attach_is_noop() {
    let Some(mut gpu) = common::gpu_frame(
        64,
        64,
        Color(12, 12, 16),
        "gpu_detach_without_attach_is_noop",
    ) else {
        return;
    };
    gpu.clear_native_surface();
    assert!(!gpu.presents_natively());
    let info = gpu.gpu_info();
    assert_eq!(info.surface_format, "");
    assert_eq!(info.surface_transform, "");
    assert_eq!(info.swapchain_recreations, 0);
}

#[test]
fn cpu_frame_stats_report_unavailable_gpu_metrics() {
    let mut frame = Frame::new(32, 32, Color(0, 0, 0)).unwrap();
    let view = Custom::from_paint(SolidScene).build();
    frame.render(&view).unwrap();
    let stats = frame.frame_stats();
    assert_eq!(stats.frame_id, 1);
    assert!(stats.total_duration > std::time::Duration::ZERO);
    // Unavailable is explicit, not zero-valued.
    assert_eq!(stats.gpu_execution_duration, None);
    assert_eq!(stats.gpu_acquire_duration, None);
    assert_eq!(stats.gpu_frames_skipped, 0);
}

struct SolidScene;
impl CustomPaint for SolidScene {
    fn measure(&self) -> (usize, usize) {
        (32, 32)
    }
    fn paint(&self, canvas: &mut dyn PaintSink) {
        canvas.draw_rect(
            Rect::new(2.0, 2.0, 10.0, 10.0),
            &Paint::solid(Color(200, 30, 30)),
        );
    }
}

#[allow(dead_code)] // constructed only in vulkan-gated tests
struct ChurnScene {
    size: f32,
    frame: u32,
}

impl CustomPaint for ChurnScene {
    fn measure(&self) -> (usize, usize) {
        (240, 200)
    }
    fn paint(&self, canvas: &mut dyn PaintSink) {
        let s = self.size;
        canvas.draw_rect(
            Rect::new(4.0, 4.0, s, s * 0.75),
            &Paint::solid(Color(40, 90, 200)),
        );
        canvas.save_layer_with_bounds(
            Rect::new(10.0, 10.0, s * 0.8, s * 0.6),
            &kairux::LayerOptions::default()
                .with_opacity(200)
                .with_filter(kairux::ImageFilter::GaussianBlur { sigma: 1.5 }),
        );
        canvas.draw_circle(
            kairux::Point::new(10.0 + s * 0.4, 10.0 + s * 0.3),
            s * 0.2,
            &Paint::solid(Color(240, 180, 40)),
        );
        canvas.restore_layer();
        canvas.draw_rect(
            Rect::new(20.0, 150.0, 30.0 + (self.frame % 7) as f32 * 3.0, 12.0),
            &Paint::solid(Color(30, 200, 120)),
        );
    }
}

/// Sustained stability (§21): thousands of frames with
/// changing layer sizes/texture churn must stay bounded
/// and error-free on the GPU backend.
#[cfg(feature = "vulkan")]
#[test]
fn gpu_sustained_churn_stays_bounded() {
    let Some(mut gpu) = common::gpu_frame(
        240,
        200,
        Color(12, 12, 16),
        "gpu_sustained_churn_stays_bounded",
    ) else {
        return;
    };
    let mut warm_memory = 0usize;
    for i in 0..2000u32 {
        let size = 40.0 + ((i % 13) as f32) * 9.0;
        let view = Custom::from_paint(ChurnScene { size, frame: i }).build();
        gpu.render(&view)
            .unwrap_or_else(|e| panic!("frame {i} failed: {e:?}"));
        if i == 100 {
            warm_memory = gpu.gpu_info().memory_bytes;
        }
        if i == 1999 {
            let info = gpu.gpu_info();
            assert_eq!(info.errors, 0, "gpu errors during sustained run");
            assert!(
                info.memory_bytes <= warm_memory + 512 * 1024,
                "memory grew unbounded: warm={warm_memory} final={}",
                info.memory_bytes
            );
            assert!(
                info.memory_peak_bytes <= info.budget_aggregate_bytes + 8 * 1024 * 1024,
                "peak {} exceeds aggregate budget {} by more than main-target allowance",
                info.memory_peak_bytes,
                info.budget_aggregate_bytes
            );
        }
    }
}

#[allow(dead_code)] // constructed only in vulkan-gated tests
struct BackdropScene {
    alt: bool,
}
impl CustomPaint for BackdropScene {
    fn measure(&self) -> (usize, usize) {
        (240, 200)
    }
    fn paint(&self, canvas: &mut dyn PaintSink) {
        // Background shapes the backdrop will blur.
        canvas.draw_rect(
            Rect::new(0.0, 0.0, 240.0, 200.0),
            &Paint {
                brush: kairux::Brush::LinearGradient {
                    from: kairux::Point::new(0.0, 0.0),
                    to: kairux::Point::new(240.0, 200.0),
                    top: if self.alt {
                        Color(30, 200, 90)
                    } else {
                        Color(200, 60, 60)
                    },
                    bottom: if self.alt {
                        Color(230, 200, 40)
                    } else {
                        Color(40, 80, 220)
                    },
                },
                ..Paint::default()
            },
        );
        canvas.draw_circle(
            kairux::Point::new(80.0, 90.0),
            45.0,
            &Paint::solid(Color(255, 220, 80)),
        );
        // Backdrop region extends past the right/bottom edges:
        // snapshot texels outside the copied intersection must
        // be defined (cleared), never stale pool contents.
        canvas.draw_backdrop_blur(Rect::new(150.0, 110.0, 160.0, 140.0), 6.0, 255);
        canvas.draw_rect(
            Rect::new(170.0, 130.0, 60.0, 50.0),
            &Paint::solid(Color(20, 200, 120)).with_opacity(180),
        );
    }
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_backdrop_is_deterministic_across_frames() {
    let Some(mut gpu) = common::gpu_frame(
        240,
        200,
        Color(12, 12, 16),
        "gpu_backdrop_is_deterministic_across_frames",
    ) else {
        return;
    };
    // Alternate two different scenes: stale pooled texels
    // from the other scene must never leak into the blur.
    let mut expected: Vec<Option<Vec<Color>>> = vec![None, None];
    for i in 0..12u32 {
        let alt = i % 2 == 1;
        let view = Custom::from_paint(BackdropScene { alt }).build();
        gpu.render(&view).unwrap();
        let slot = &mut expected[usize::from(alt)];
        match slot {
            None => *slot = Some(gpu.pixels().to_vec()),
            Some(prev) => assert_eq!(
                gpu.pixels(),
                prev.as_slice(),
                "backdrop frame {i} (alt={alt}) differs from its first render"
            ),
        }
    }
}

#[allow(dead_code)] // constructed only in vulkan-gated tests
struct ManyLayersScene;
impl CustomPaint for ManyLayersScene {
    fn measure(&self) -> (usize, usize) {
        (320, 240)
    }
    fn paint(&self, canvas: &mut dyn PaintSink) {
        canvas.draw_rect(
            Rect::new(0.0, 0.0, 320.0, 240.0),
            &Paint::solid(Color(30, 32, 40)),
        );
        // 80 distinct filterless layers: more than the
        // retained-layer cache capacity (32), so registration
        // evicts constantly. Eviction must never recycle an
        // entry already consumed by the current frame.
        for i in 0..80u32 {
            let x = 8.0 + (i % 8) as f32 * 38.0;
            let y = 8.0 + (i / 8) as f32 * 22.0;
            canvas.save_layer_with_bounds(
                Rect::new(x, y, 30.0, 16.0),
                &kairux::LayerOptions::default().with_opacity(190),
            );
            canvas.draw_rect(
                Rect::new(x + 2.0, y + 2.0, 26.0, 12.0),
                &Paint::solid(Color(
                    (40 + i * 37 % 200) as u8,
                    (60 + i * 53 % 180) as u8,
                    (80 + i * 71 % 160) as u8,
                )),
            );
            canvas.restore_layer();
        }
    }
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_retained_layer_eviction_never_recycles_live_entries() {
    let Some(mut gpu) = common::gpu_frame(
        320,
        240,
        Color(12, 12, 16),
        "gpu_retained_layer_eviction_never_recycles_live_entries",
    ) else {
        return;
    };
    let view = Custom::from_paint(ManyLayersScene).build();
    gpu.render(&view).unwrap();
    let mut expected: Option<Vec<Color>> = None;
    for frame in 0..5 {
        gpu.render(&view).unwrap();
        match &expected {
            None => expected = Some(gpu.pixels().to_vec()),
            Some(prev) => assert_eq!(
                gpu.pixels(),
                prev.as_slice(),
                "retained-layer frame {frame} differs from the first repeated render"
            ),
        }
    }
    let info = gpu.gpu_info();
    assert!(
        info.layer_cache_hits > 0 || info.layer_cache_misses > 0,
        "layer cache must be exercised by this scene"
    );
}

#[allow(dead_code)] // constructed only in vulkan-gated tests
struct LargeLayerScene {
    shade: u8,
}
impl CustomPaint for LargeLayerScene {
    fn measure(&self) -> (usize, usize) {
        (1000, 800)
    }
    fn paint(&self, canvas: &mut dyn PaintSink) {
        canvas.save_layer_with_bounds(
            Rect::new(0.0, 0.0, 1000.0, 800.0),
            &kairux::LayerOptions::default(),
        );
        canvas.draw_rect(
            Rect::new(0.0, 0.0, 1000.0, 800.0),
            &Paint::solid(Color(self.shade, 80, 120)),
        );
        canvas.restore_layer();
    }
}

/// Every frame leaves a new 10 MB layer in the retained cache. The
/// cache has to give its memory back before the target pool runs
/// out: an exhausted pool sends the app to the CPU renderer.
#[cfg(feature = "vulkan")]
#[test]
fn gpu_retained_layers_never_exhaust_the_target_pool() {
    let Some(mut gpu) = common::gpu_frame(
        1000,
        800,
        Color(12, 12, 16),
        "gpu_retained_layers_never_exhaust_the_target_pool",
    ) else {
        return;
    };
    for shade in 0..60u8 {
        let view = Custom::from_paint(LargeLayerScene { shade }).build();
        gpu.render(&view)
            .unwrap_or_else(|error| panic!("frame {shade}: {error}"));
        assert_eq!(gpu.pixels()[400 * 1000 + 500], Color(shade, 80, 120));
    }
}

#[allow(dead_code)] // constructed only in vulkan-gated tests
struct CoverageScene;
impl CustomPaint for CoverageScene {
    fn measure(&self) -> (usize, usize) {
        (320, 240)
    }
    fn paint(&self, canvas: &mut dyn PaintSink) {
        // EvenOdd donut (two same-direction circles): center
        // must stay hollow under the parity rule.
        let mut donut = Path::new();
        donut.add_circle(Point::new(70.0, 60.0), 40.0);
        donut.add_circle(Point::new(70.0, 60.0), 18.0);
        let mut evenodd = Paint::solid(Color(230, 120, 40));
        evenodd.fill_rule = kairux::FillRule::EvenOdd;
        canvas.draw_path(&donut, &evenodd);
        // NonZero ring: inner contour reversed, winding
        // cancels in the hole.
        let mut ring = Path::new();
        ring.add_rect(Rect::new(150.0, 20.0, 80.0, 80.0));
        ring.move_to(Point::new(175.0, 45.0));
        ring.line_to(Point::new(175.0, 75.0));
        ring.line_to(Point::new(205.0, 75.0));
        ring.line_to(Point::new(205.0, 45.0));
        ring.close();
        canvas.draw_path(&ring, &Paint::solid(Color(40, 180, 230)));
        // Thick translucent stroke with round join/cap: the
        // join must be a union (one blend), not double alpha.
        let mut stroke_path = Path::new();
        stroke_path.move_to(Point::new(40.0, 150.0));
        stroke_path.line_to(Point::new(110.0, 150.0));
        stroke_path.line_to(Point::new(110.0, 200.0));
        let mut stroke = Paint::stroke(Color(60, 220, 120), 16.0);
        stroke.opacity = 170;
        stroke.join = kairux::StrokeJoin::Round;
        stroke.cap = kairux::StrokeCap::Round;
        canvas.draw_path(&stroke_path, &stroke);
        // Multi-stop gradient fill (brush must not affect
        // coverage; gradient evaluates per fragment).
        let mut grad_circle = Path::new();
        grad_circle.add_circle(Point::new(240.0, 170.0), 42.0);
        canvas.draw_path(
            &grad_circle,
            &Paint {
                brush: Brush::linear_multi(
                    Point::new(200.0, 130.0),
                    Point::new(280.0, 210.0),
                    vec![
                        kairux::GradientStop::new(0.0, Color(255, 80, 80)),
                        kairux::GradientStop::new(0.5, Color(80, 255, 120)),
                        kairux::GradientStop::new(1.0, Color(80, 120, 255)),
                    ],
                ),
                ..Paint::default()
            },
        );
        // Rotated fill through the canvas transform.
        canvas.save();
        canvas.translate(kairux::Vector::new(270.0, 60.0));
        canvas.rotate(0.6);
        let mut diamond = Path::new();
        diamond.add_rect(Rect::new(-24.0, -14.0, 48.0, 28.0));
        canvas.draw_path(&diamond, &Paint::solid(Color(240, 220, 80)));
        canvas.restore();
    }
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_coverage_matches_hybrid_and_cpu() {
    use kairux::VectorRasterMode;
    let view = Custom::from_paint(CoverageScene).build();
    let mut cpu = Frame::new(320, 240, Color(14, 14, 18)).unwrap();
    cpu.render(&view).unwrap();
    let make_gpu = |mode: VectorRasterMode| {
        // TST-09 contract (see the module header): creation
        // error is an explicit SKIP (or a hard FAIL under
        // KAIRUX_STRICT_GPU=1), never a silent pass. Devices
        // that do appear must then support compute, asserted below.
        let mut gpu = common::gpu_frame(
            320,
            240,
            Color(14, 14, 18),
            "gpu_coverage_matches_hybrid_and_cpu",
        )?;
        gpu.set_vector_raster_mode(mode);
        gpu.render(&view).expect("gpu render");
        Some(gpu)
    };
    let Some(hybrid) = make_gpu(VectorRasterMode::Hybrid) else {
        return;
    };
    let (mean, max_err, over) = channel_error(hybrid.pixels(), cpu.pixels());
    assert!(mean < 2.0, "hybrid vs cpu mean {mean} (max {max_err})");
    assert!(
        over * 100 < (320 * 240 * 3) * 2,
        "hybrid vs cpu over8 {over}"
    );
    assert_eq!(hybrid.gpu_info().vector_jobs_hybrid, 5);
    assert_eq!(hybrid.gpu_info().vector_jobs_gpu, 0);

    let Some(gpu) = make_gpu(VectorRasterMode::Gpu) else {
        return;
    };
    let info = gpu.gpu_info();
    assert_eq!(info.vector_mode, "gpu");
    assert!(
        info.compute_supported,
        "this test device must support compute"
    );
    assert_eq!(info.vector_jobs_gpu, 5, "all five jobs native: {info:?}");
    assert_eq!(info.vector_jobs_hybrid, 0);
    assert_eq!(info.vector_fallbacks, 0);
    assert!(info.vector_dispatches >= 5);
    assert!(info.vector_edges > 0);
    let (mean, max_err, over) = channel_error(gpu.pixels(), cpu.pixels());
    assert!(
        mean < 2.0,
        "gpu coverage vs cpu mean {mean} (max {max_err})"
    );
    assert!(
        over * 100 < (320 * 240 * 3) * 2,
        "gpu coverage vs cpu over8 {over}"
    );
    let (mean_h, _, _) = channel_error(gpu.pixels(), hybrid.pixels());
    assert!(mean_h < 2.0, "gpu coverage vs hybrid mean {mean_h}");
    // Rule/geometry spot checks on the GPU-coverage frame.
    let px = gpu.pixels();
    assert_eq!(px[60 * 320 + 70], Color(14, 14, 18), "evenodd hole");
    assert_eq!(px[30 * 320 + 70], Color(230, 120, 40), "evenodd ring");
    assert_eq!(px[60 * 320 + 190], Color(14, 14, 18), "nonzero hole");
    assert_eq!(px[30 * 320 + 160], Color(40, 180, 230), "nonzero ring");
    assert_eq!(px[60 * 320 + 270], Color(240, 220, 80), "rotated fill");
    // Auto routes the small jobs to GPU and records the
    // large ones as hybrid fallbacks (calibrated work limit).
    let Some(auto) = make_gpu(VectorRasterMode::Auto) else {
        return;
    };
    let auto_info = auto.gpu_info();
    assert!(
        auto_info.vector_jobs_gpu >= 1,
        "auto must route small jobs to GPU: {auto_info:?}"
    );
    assert_eq!(
        auto_info.vector_jobs_gpu + auto_info.vector_jobs_hybrid,
        5,
        "every job accounted: {auto_info:?}"
    );
}

#[cfg(feature = "vulkan")]
#[test]
fn auto_backend_transitions_to_cpu_on_unsupported_scene() {
    // 06F: Auto selects GPU on hardware, never on software
    // Vulkan, and transitions permanently to CPU (instead
    // of erroring like explicit Gpu) when a scene is
    // rejected. On machines without an eligible GPU it
    // resolves to CPU at creation; either way rendering
    // the strict-reject scene must succeed.
    let view = Custom::from_paint(BlendScene).build();
    let mut frame =
        match Frame::with_backend_preference(80, 60, Color(10, 10, 10), BackendPreference::Auto) {
            Ok(frame) => frame,
            Err(_) => return,
        };
    let was_gpu = frame.gpu_info().available;
    let first_reason = frame.frame_stats().backend_reason;
    let result = frame.render(&view);
    assert!(
        result.is_ok(),
        "auto must never surface the strict GPU rejection: {result:?} (reason={first_reason})"
    );
    if was_gpu {
        assert_eq!(frame.backend_reason(), "auto-fallback-unsupported");
        assert!(
            !frame.gpu_info().available,
            "effective backend after transition must be CPU (no GPU info)"
        );
        // Stays on CPU (no flip-flop): second render also ok.
        frame.render(&view).unwrap();
        assert_eq!(frame.backend_reason(), "auto-fallback-unsupported");
    } else {
        assert!(
            matches!(
                frame.backend_reason(),
                "auto-software-gpu" | "auto-gpu-unavailable" | "auto-cpu-no-vulkan-feature"
            ),
            "cpu resolution reason: {}",
            frame.backend_reason()
        );
    }
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_same_size_resize_keeps_mirror_after_reused_frame() {
    // Regression (M06.1 Android HOT-resume blank surface):
    // a same-geometry resize must not destroy the render
    // target. Previously it reset the CPU mirror to the
    // background while the Frame reused the previous frame
    // without re-executing, presenting a blank frame.
    // Built-in widgets only: custom paint would bypass the
    // frame-reuse plan and mask the defect.
    let view = Column::new()
        .child(Text::new("hello world hello world"))
        .child(Text::new("second line of text"))
        .build();
    let Some(mut gpu) = common::gpu_frame(
        200,
        120,
        Color(10, 10, 10),
        "auto_backend_transitions_to_cpu_on_unsupported_scene",
    ) else {
        return;
    };
    gpu.render(&view).expect("GPU render");
    let rendered = gpu.pixels().to_vec();
    assert!(
        rendered.iter().any(|p| *p != Color(10, 10, 10)),
        "scene rendered before resize"
    );
    gpu.resize_physical_with_density(200, 120, 1.0)
        .expect("same-size physical resize");
    gpu.resize_with_density_f32(200, 120, 1.0)
        .expect("same-size logical resize");
    gpu.render(&view)
        .expect("GPU render after same-size resize");
    assert_eq!(
        gpu.pixels(),
        rendered.as_slice(),
        "mirror survives a same-geometry resize + reused frame"
    );
}

#[cfg(feature = "vulkan")]
#[test]
fn oversized_glyph_is_never_silently_dropped() {
    // REN-12: a glyph too large for the atlas page (or the
    // rasterizer size cap) must not vanish silently. Auto
    // falls back to CPU and still paints it; explicit GPU
    // surfaces an error instead of a blank glyph.
    use kairux::BackendPreference;
    use kairux::widgets::Text;

    let view = Text::new("W").size(300.0).build();
    let bg = Color(12, 12, 16);

    let mut auto = match Frame::with_backend_preference(300, 300, bg, BackendPreference::Auto) {
        Ok(frame) => frame,
        Err(_) => return,
    };
    auto.resize_with_density_f32(300, 300, 4.0).unwrap();
    auto.render(&view).unwrap();
    assert!(
        auto.pixels().iter().any(|p| *p != bg),
        "oversized glyph must paint via CPU fallback under Auto"
    );

    if let Ok(mut strict) = Frame::with_backend_preference(300, 300, bg, BackendPreference::Gpu) {
        strict.resize_with_density_f32(300, 300, 4.0).unwrap();
        let result = strict.render(&view);
        assert!(
            result.is_err() || strict.pixels().iter().any(|p| *p != bg),
            "strict GPU must error or paint, never present a blank glyph as success"
        );
    }
}

#[cfg(feature = "vulkan")]
#[test]
fn transformed_elevation_shadow_is_soft_on_gpu() {
    // M06.6 parity for the CPU regression in tests/transforms.rs:
    // a rotated elevation shadow must blur, not cliff, on GPU.
    use kairux::widgets::{Container, Row, SizedBox, Transform, Widget as _};

    let view = Column::new()
        .child(SizedBox::new().height(120))
        .child(
            Row::new().child(SizedBox::new().width(160)).child(
                Transform::new()
                    .rotation(0.5)
                    .child(
                        Container::new()
                            .size(80, 40)
                            .background(Color(255, 0, 0))
                            .elevation(16)
                            .build(),
                    )
                    .build(),
            ),
        )
        .build();
    let bgc = Color(241, 244, 240);

    let Some(mut frame) =
        common::gpu_frame(480, 640, bgc, "transformed_elevation_shadow_is_soft_on_gpu")
    else {
        return;
    };
    frame.render(&view).unwrap();
    let pixels = frame.pixels();
    let width = 480usize;
    let theta = 0.5f32;
    let (sin, cos) = theta.sin_cos();
    let sample = |t: f32| -> i32 {
        let rel_y = 20.0 + t;
        let x = (200.0 - rel_y * sin).round() as usize;
        let y = (140.0 + rel_y * cos).round() as usize;
        let c = pixels[y * width + x];
        i32::from(c.0) + i32::from(c.1) + i32::from(c.2)
    };
    let bg = i32::from(bgc.0) + i32::from(bgc.1) + i32::from(bgc.2);
    assert!(
        sample(4.0) < bg - 20,
        "GPU shadow present close in: {}",
        sample(4.0)
    );
    assert!(
        sample(32.0) < bg - 6,
        "GPU shadow fringe past the old hard edge: {} vs {bg}",
        sample(32.0)
    );
    let mut prev = sample(0.0);
    let mut max_step = 0i32;
    for i in 1..=24 {
        let cur = sample(i as f32 * 2.0);
        max_step = max_step.max((cur - prev).abs());
        prev = cur;
    }
    assert!(max_step < 90, "GPU shadow must not cliff: step {max_step}");
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_timestamp_attribution_and_reuse() {
    let view = Custom::from_paint(Scene).build();
    let Some(mut gpu) = common::gpu_frame(
        200,
        120,
        Color(10, 10, 10),
        "gpu_timestamp_attribution_and_reuse",
    ) else {
        return;
    };
    gpu.render(&view).expect("GPU render");
    let first = gpu.frame_stats();
    assert_eq!(
        first.gpu_execution_duration.is_some(),
        first.gpu_time_ns > 0,
        "execution availability must agree with the timestamp value: {first:?}"
    );
    assert_eq!(
        first.gpu_execution_submission.is_some(),
        first.gpu_execution_duration.is_some(),
        "submission association exists iff a duration was measured: {first:?}"
    );
    gpu.render(&view).expect("GPU re-render");
    let second = gpu.frame_stats();
    if second.reused_frame {
        assert_eq!(
            second.gpu_execution_duration, None,
            "reuse attributes no execution"
        );
        assert_eq!(
            second.gpu_execution_submission, None,
            "reuse carries no stale submission"
        );
        assert_eq!(second.gpu_time_ns, 0, "reuse carries no stale timestamp");
    } else {
        assert_eq!(
            second.gpu_execution_duration.is_some(),
            second.gpu_time_ns > 0,
            "executed frame stays consistent: {second:?}"
        );
    }
}
