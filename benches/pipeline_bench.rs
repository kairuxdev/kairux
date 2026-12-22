//! Draw-pipeline benchmark (layout + composition + raster).
//!
//! Deterministic scene (no time, no randomness) exercising the
//! engine's real primitives: gradients, radii, outlines, shadows,
//! RGB image, wrapped text and clipped scroll. For each physical
//! resolution the typography cache is warmed and the median and
//! p95 of `Frame::render` are measured in release, together with
//! a pixel checksum (must match before and after the
//! DisplayList/RenderBackend refactor).
//!
//! Usage: `cargo bench --bench pipeline_bench`

use std::time::{Duration, Instant};

use kairux::widgets::{Card, Column, Container, Custom, Row, Text, VerticalScroll, Widget};
use kairux::{
    Color, CustomPaint, FontWeight, Frame, Paint, PaintSink, Point, Rect, ScrollId, View,
};

/// Imagen sintética 96x64 con degradado diagonal (determinista).
fn bench_image() -> kairux::widgets::RgbImage {
    let (width, height) = (96usize, 64usize);
    let mut pixels = vec![0u8; width * height * 3];
    for y in 0..height {
        for x in 0..width {
            let i = (y * width + x) * 3;
            pixels[i] = ((x * 255) / width) as u8;
            pixels[i + 1] = ((y * 255) / height) as u8;
            pixels[i + 2] = (((x + y) * 255) / (width + height)) as u8;
        }
    }
    // RgbImage wants &'static [u8]: the bench leaks on purpose
    // (it lives as long as the process, like an embedded resource).
    let leaked: &'static [u8] = Box::leak(pixels.into_boxed_slice());
    kairux::widgets::RgbImage::new(leaked, width, height).expect("imagen válida")
}

fn scene() -> View {
    let mut rows = Vec::new();
    for i in 0..40 {
        rows.push(
            Text::new(format!("Fila de scroll {i} — texto de medición y pintado"))
                .size(15.0)
                .color(Color(210, 225, 235))
                .build(),
        );
    }
    Column::new()
        .spacing(8)
        .padding(12)
        .background(Color(24, 32, 44))
        .child(
            Text::new("Pipeline bench — layout + paint")
                .size(20.0)
                .weight(FontWeight::Bold)
                .color(Color(240, 248, 255)),
        )
        .child(
            Row::new()
                .spacing(8)
                .child(
                    Card::new()
                        .child(
                            Text::new("Tarjeta con degradado, radio y sombra")
                                .size(14.0)
                                .color(Color(230, 240, 250)),
                        )
                        .build()
                        .background(Color(40, 90, 160))
                        .gradient(Color(40, 90, 160), Color(20, 40, 90))
                        .rounded(12)
                        .elevation(4)
                        .padding(10),
                )
                .child(
                    Container::new()
                        .child(
                            Text::new("Borde y radio")
                                .size(14.0)
                                .color(Color(255, 220, 180)),
                        )
                        .build()
                        .background(Color(90, 50, 30))
                        .outline(Color(255, 180, 90))
                        .rounded(10)
                        .padding(10),
                )
                .child(bench_image().cover(180, 110)),
        )
        .child(
            VerticalScroll::new(ScrollId(7))
                .child(Column::new().spacing(6).children(rows))
                .build()
                .flex(1),
        )
        .build()
}

/// Vector scene for the Phase-02 scenarios: `count` deterministic
/// primitives painted through a `CustomPaint` (the same recording
/// path the Gallery demo uses). Positions come from a fixed formula
/// (no randomness, no time) so runs are comparable across versions.
struct PrimScene {
    count: usize,
    kind: PrimKind,
}

#[derive(Clone, Copy, PartialEq)]
enum PrimKind {
    Circles,
    Beziers,
    RotatedRects,
    ClippedCircles,
    TranslucentStrokes,
    RadialGradients,
    TransformedClips,
    SmallLayers,
    NestedLayers,
    BlurRegions,
    ShadowLayers,
    MaskLayers,
    BackdropRegions,
    CombinedLayers,
}

fn prim_color(i: usize) -> Color {
    match i % 4 {
        0 => Color(20, 200, 220),
        1 => Color(240, 120, 40),
        2 => Color(170, 130, 255),
        _ => Color(47, 230, 168),
    }
}

impl CustomPaint for PrimScene {
    fn measure(&self) -> (usize, usize) {
        (1280, 720)
    }

    fn paint(&self, canvas: &mut dyn PaintSink) {
        match self.kind {
            PrimKind::Circles => {
                for i in 0..self.count {
                    let x = 40.0 + ((i * 73) % 1200) as f32;
                    let y = 40.0 + ((i * 151) % 640) as f32;
                    canvas.draw_circle(
                        Point::new(x, y),
                        4.0 + (i % 5) as f32,
                        &Paint::solid(prim_color(i)),
                    );
                }
            }
            PrimKind::Beziers => {
                for i in 0..self.count {
                    let x = 60.0 + ((i * 97) % 1160) as f32;
                    let y = 60.0 + ((i * 131) % 600) as f32;
                    let bend = 30.0 + (i % 40) as f32;
                    let mut path = kairux::Path::new();
                    path.move_to(Point::new(x - 30.0, y));
                    path.cubic_to(
                        Point::new(x - 10.0, y - bend),
                        Point::new(x + 10.0, y + bend),
                        Point::new(x + 30.0, y),
                    );
                    canvas.draw_path(&path, &Paint::stroke(prim_color(i), 2.0));
                }
            }
            PrimKind::RotatedRects => {
                for i in 0..self.count {
                    let x = 60.0 + ((i * 83) % 1160) as f32;
                    let y = 60.0 + ((i * 109) % 600) as f32;
                    canvas.save();
                    canvas.translate(kairux::Vector::new(x, y));
                    canvas.rotate((i as f32) * 0.37);
                    canvas.draw_rounded_rect(
                        Rect::new(-16.0, -10.0, 32.0, 20.0),
                        5.0,
                        &Paint::solid(prim_color(i)),
                    );
                    canvas.restore();
                }
            }
            PrimKind::TranslucentStrokes => {
                // L-shaped translucent strokes: the join must
                // blend once via the union coverage mask.
                for i in 0..self.count {
                    let x = 60.0 + ((i * 89) % 1160) as f32;
                    let y = 60.0 + ((i * 137) % 600) as f32;
                    let mut path = kairux::Path::new();
                    path.move_to(Point::new(x - 30.0, y + 15.0));
                    path.line_to(Point::new(x + 20.0, y + 15.0));
                    path.line_to(Point::new(x + 20.0, y - 25.0));
                    canvas.draw_path(
                        &path,
                        &Paint::stroke(prim_color(i), 5.0)
                            .with_opacity(128)
                            .with_join(kairux::StrokeJoin::Round),
                    );
                }
            }
            PrimKind::RadialGradients => {
                for i in 0..self.count {
                    let x = 40.0 + ((i * 73) % 1200) as f32;
                    let y = 40.0 + ((i * 151) % 640) as f32;
                    canvas.draw_circle(
                        Point::new(x, y),
                        8.0 + (i % 5) as f32,
                        &Paint {
                            brush: kairux::Brush::radial(
                                Point::new(x, y),
                                8.0 + (i % 5) as f32,
                                vec![
                                    kairux::GradientStop::new(0.0, Color(255, 255, 255)),
                                    kairux::GradientStop::new(1.0, prim_color(i)),
                                ],
                            ),
                            ..Paint::default()
                        },
                    );
                }
            }
            PrimKind::TransformedClips => {
                // One rotated clip region, many circles inside it:
                // per-pixel rotated tests only over the mask.
                canvas.save();
                canvas.translate(kairux::Vector::new(640.0, 360.0));
                canvas.rotate(0.6);
                canvas.clip_rect(Rect::new(-300.0, -200.0, 600.0, 400.0));
                for i in 0..self.count {
                    let x = -580.0 + ((i * 73) % 1160) as f32;
                    let y = -320.0 + ((i * 151) % 640) as f32;
                    canvas.draw_circle(Point::new(x, y), 6.0, &Paint::solid(prim_color(i)));
                }
                canvas.restore();
            }
            PrimKind::SmallLayers => {
                // Bounded offscreen layers (60x40): pool reuse
                // should dominate after the first frame.
                for i in 0..self.count {
                    let x = 40.0 + ((i * 73) % 1180) as f32;
                    let y = 40.0 + ((i * 151) % 620) as f32;
                    canvas.save_layer_with_bounds(
                        Rect::new(x, y, 60.0, 40.0),
                        &kairux::LayerOptions::default().with_opacity(200),
                    );
                    canvas.draw_circle(
                        Point::new(x + 25.0, y + 20.0),
                        14.0,
                        &Paint::solid(prim_color(i)),
                    );
                    canvas.draw_rect(
                        Rect::new(x + 8.0, y + 28.0, 44.0, 6.0),
                        &Paint::solid(Color(240, 244, 252)),
                    );
                    canvas.restore_layer();
                }
            }
            PrimKind::NestedLayers => {
                for i in 0..self.count {
                    let x = 40.0 + ((i * 89) % 1160) as f32;
                    let y = 40.0 + ((i * 137) % 600) as f32;
                    canvas.save_layer_with_bounds(
                        Rect::new(x, y, 90.0, 70.0),
                        &kairux::LayerOptions::default().with_opacity(220),
                    );
                    canvas.draw_rounded_rect(
                        Rect::new(x + 8.0, y + 8.0, 74.0, 54.0),
                        10.0,
                        &Paint::solid(prim_color(i)),
                    );
                    canvas.save_layer_with_bounds(
                        Rect::new(x + 25.0, y + 20.0, 40.0, 30.0),
                        &kairux::LayerOptions::default()
                            .with_opacity(180)
                            .with_blend_mode(kairux::BlendMode::Multiply),
                    );
                    canvas.draw_circle(
                        Point::new(x + 45.0, y + 35.0),
                        16.0,
                        &Paint::solid(Color(255, 220, 120)),
                    );
                    canvas.restore_layer();
                    canvas.restore_layer();
                }
            }
            PrimKind::BlurRegions => {
                // 120x90 regions, sigma cycles 1/4/10 by index.
                for i in 0..self.count {
                    let x = 40.0 + ((i * 73) % 1120) as f32;
                    let y = 40.0 + ((i * 151) % 580) as f32;
                    let sigma = [1.0, 4.0, 10.0][i % 3];
                    canvas.save_layer_with_bounds(
                        Rect::new(x, y, 120.0, 90.0),
                        &kairux::LayerOptions::default()
                            .with_filter(kairux::ImageFilter::GaussianBlur { sigma }),
                    );
                    canvas.draw_circle(
                        Point::new(x + 45.0, y + 45.0),
                        28.0,
                        &Paint::solid(prim_color(i)),
                    );
                    canvas.draw_rounded_rect(
                        Rect::new(x + 70.0, y + 25.0, 40.0, 40.0),
                        8.0,
                        &Paint::solid(Color(240, 244, 252)),
                    );
                    canvas.restore_layer();
                }
            }
            PrimKind::ShadowLayers => {
                for i in 0..self.count {
                    let x = 40.0 + ((i * 83) % 1140) as f32;
                    let y = 40.0 + ((i * 109) % 600) as f32;
                    canvas.save_layer_with_bounds(
                        Rect::new(x, y, 90.0, 70.0),
                        &kairux::LayerOptions::default().with_filter(
                            kairux::ImageFilter::DropShadow {
                                color: kairux::ColorA::new(0, 0, 0, 170),
                                offset: kairux::Vector::new(4.0, 6.0),
                                blur_sigma: 3.0,
                                spread: 2.0,
                            },
                        ),
                    );
                    canvas.draw_rounded_rect(
                        Rect::new(x + 12.0, y + 12.0, 66.0, 46.0),
                        10.0,
                        &Paint::solid(prim_color(i)),
                    );
                    canvas.restore_layer();
                }
            }
            PrimKind::MaskLayers => {
                canvas.push_opacity_mask(&kairux::OpacityMask::linear_gradient(
                    Point::new(0.0, 0.0),
                    Point::new(1280.0, 0.0),
                    vec![
                        kairux::GradientStop::new(0.0, Color(255, 255, 255)),
                        kairux::GradientStop::with_alpha(1.0, Color(255, 255, 255), 60),
                    ],
                ));
                for i in 0..self.count {
                    let x = 40.0 + ((i * 73) % 1160) as f32;
                    let y = 40.0 + ((i * 151) % 620) as f32;
                    canvas.save_layer_with_bounds(
                        Rect::new(x, y, 70.0, 50.0),
                        &kairux::LayerOptions::default(),
                    );
                    canvas.draw_circle(
                        Point::new(x + 35.0, y + 25.0),
                        20.0,
                        &Paint::solid(prim_color(i)),
                    );
                    canvas.restore_layer();
                }
                canvas.pop_opacity_mask();
            }
            PrimKind::BackdropRegions => {
                // Busy backdrop drawn once per frame, then
                // region-sized backdrop blurs + frosted cards.
                for i in 0..24 {
                    let x = 60.0 + ((i * 211) % 1160) as f32;
                    let y = 60.0 + ((i * 97) % 600) as f32;
                    canvas.draw_circle(
                        Point::new(x, y),
                        30.0 + (i % 4) as f32 * 6.0,
                        &Paint::solid(prim_color(i)),
                    );
                }
                for i in 0..self.count {
                    let x = 40.0 + ((i * 73) % 1100) as f32;
                    let y = 40.0 + ((i * 151) % 580) as f32;
                    canvas.draw_backdrop_blur(Rect::new(x, y, 110.0, 70.0), 3.0, 255);
                    canvas.save_layer_with_bounds(
                        Rect::new(x + 15.0, y + 12.0, 80.0, 46.0),
                        &kairux::LayerOptions::default().with_opacity(160),
                    );
                    canvas.draw_rounded_rect(
                        Rect::new(x + 15.0, y + 12.0, 80.0, 46.0),
                        10.0,
                        &Paint::solid(Color(240, 244, 252)),
                    );
                    canvas.restore_layer();
                }
            }
            PrimKind::CombinedLayers => {
                canvas.draw_rect(
                    Rect::new(0.0, 0.0, 1280.0, 720.0),
                    &Paint {
                        brush: kairux::Brush::LinearGradient {
                            from: Point::new(0.0, 0.0),
                            to: Point::new(0.0, 720.0),
                            top: Color(30, 40, 70),
                            bottom: Color(80, 50, 110),
                        },
                        ..Paint::default()
                    },
                );
                for i in 0..self.count {
                    let x = 40.0 + ((i * 73) % 1120) as f32;
                    let y = 40.0 + ((i * 151) % 580) as f32;
                    canvas.save_layer_with_bounds(
                        Rect::new(x, y, 110.0, 80.0),
                        &kairux::LayerOptions {
                            opacity: 210,
                            blend_mode: kairux::BlendMode::SourceOver,
                            filter: Some(kairux::ImageFilter::DropShadow {
                                color: kairux::ColorA::new(0, 0, 0, 150),
                                offset: kairux::Vector::new(5.0, 8.0),
                                blur_sigma: 5.0,
                                spread: 2.0,
                            }),
                        },
                    );
                    canvas.draw_rounded_rect(
                        Rect::new(x + 10.0, y + 10.0, 90.0, 60.0),
                        12.0,
                        &Paint::solid(Color(238, 242, 250)),
                    );
                    canvas.save_layer_with_bounds(
                        Rect::new(x + 60.0, y + 18.0, 36.0, 36.0),
                        &kairux::LayerOptions::default()
                            .with_blend_mode(kairux::BlendMode::Multiply),
                    );
                    canvas.draw_circle(
                        Point::new(x + 78.0, y + 36.0),
                        17.0,
                        &Paint::solid(Color(255, 196, 64)),
                    );
                    canvas.restore_layer();
                    canvas.restore_layer();
                }
            }
            PrimKind::ClippedCircles => {
                canvas.save();
                canvas.clip_rect(Rect::new(440.0, 220.0, 400.0, 280.0));
                for i in 0..self.count {
                    let x = 40.0 + ((i * 73) % 1200) as f32;
                    let y = 40.0 + ((i * 151) % 640) as f32;
                    canvas.draw_circle(Point::new(x, y), 6.0, &Paint::solid(prim_color(i)));
                }
                canvas.restore();
            }
        }
    }
}

/// Times one vector scenario at 1280x720 (warmup + median of 15).
fn bench_vector(name: &str, scene: PrimScene) {
    let view = Custom::from_paint(scene).build();
    let mut frame = Frame::new(1280, 720, Color(10, 16, 24)).expect("frame");
    for _ in 0..3 {
        frame.render(&view).expect("warmup");
    }
    let mut totals = Vec::new();
    let (mut layouts, mut composes, mut rasters) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..15 {
        let start = Instant::now();
        frame.render(&view).expect("render");
        totals.push(start.elapsed());
        let stats = frame.frame_stats();
        layouts.push(stats.layout_duration);
        composes.push(stats.composition_duration);
        rasters.push(stats.raster_duration);
    }
    let (median, p95) = median_p95(totals);
    let (lm, _) = median_p95(layouts);
    let (cm, _) = median_p95(composes);
    let (rm, _) = median_p95(rasters);
    let last = frame.frame_stats();
    println!(
        "vector {name}: mediana={:.3} ms p95={:.3} ms (layout={:.3} composición={:.3} raster={:.3}) comandos={} checksum={}",
        median.as_secs_f64() * 1e3,
        p95.as_secs_f64() * 1e3,
        lm.as_secs_f64() * 1e3,
        cm.as_secs_f64() * 1e3,
        rm.as_secs_f64() * 1e3,
        last.draw_commands,
        checksum(&frame),
    );
}

fn checksum(frame: &Frame) -> u64 {
    let mut sum = 0u64;
    for &Color(r, g, b) in frame.pixels() {
        sum = sum
            .wrapping_add(u64::from(r) * 3)
            .wrapping_add(u64::from(g) * 5)
            .wrapping_add(u64::from(b) * 7);
    }
    sum
}

fn median_p95(mut samples: Vec<Duration>) -> (Duration, Duration) {
    samples.sort();
    let n = samples.len();
    let median = samples[n / 2];
    let p95 = samples[((n as f64 * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(n - 1)];
    (median, p95)
}

/// Phase-05A GPU offscreen scenarios: the same deterministic
/// rect scene rendered through the Vulkan backend at three
/// resolutions (supported subset only: clears + rounded /
/// gradient rects). Printed separately from CPU numbers;
/// submit time is CPU time in vkQueueSubmit, raster time is
/// wall time of execute+readback in this offscreen mode.
#[cfg(feature = "vulkan")]
fn bench_gpu_rects() {
    use kairux::widgets::Custom;
    struct RectScene {
        count: usize,
    }
    impl kairux::CustomPaint for RectScene {
        fn measure(&self) -> (usize, usize) {
            (1280, 720)
        }
        fn paint(&self, canvas: &mut dyn kairux::PaintSink) {
            for i in 0..self.count {
                let x = 20.0 + ((i * 73) % 1180) as f32;
                let y = 20.0 + ((i * 151) % 640) as f32;
                canvas.draw_rounded_rect(
                    Rect::new(x, y, 36.0, 24.0),
                    6.0,
                    &Paint::solid(prim_color(i)),
                );
            }
        }
    }
    // One context reused across sizes via resize (also
    // exercises the resize path). A = offscreen without
    // per-frame readback; B = with the explicit readback.
    let mut frame = match Frame::with_backend_preference(
        2560,
        1440,
        Color(10, 16, 24),
        kairux::BackendPreference::Gpu,
    ) {
        Ok(frame) => frame,
        Err(error) => {
            println!("gpu rects: unavailable ({error})");
            return;
        }
    };
    for count in [100usize, 1000, 10000] {
        frame
            .resize_with_density_f32(1280, 720, 1.0)
            .expect("resize");
        let view = Custom::from_paint(RectScene { count }).build();
        frame.set_gpu_readback(false);
        for _ in 0..3 {
            frame.render(&view).expect("warmup A");
        }
        let mut a_times = Vec::new();
        for _ in 0..15 {
            let start = Instant::now();
            frame.render(&view).expect("render A");
            a_times.push(start.elapsed());
        }
        frame.set_gpu_readback(true);
        frame.render(&view).expect("checksum render");
        let checksum_a = checksum(&frame);
        let mut b_times = Vec::new();
        for _ in 0..15 {
            let start = Instant::now();
            frame.render(&view).expect("render B");
            b_times.push(start.elapsed());
        }
        let (a_med, a_p95) = median_p95(a_times);
        let (b_med, b_p95) = median_p95(b_times);
        let stats = frame.frame_stats();
        println!(
            "gpu rects-{count} A(sin-readback): mediana={:.3} ms p95={:.3} ms | B(con-readback): mediana={:.3} ms p95={:.3} ms | draws={} batches={} submit={:.3} ms checksum={}",
            a_med.as_secs_f64() * 1e3,
            a_p95.as_secs_f64() * 1e3,
            b_med.as_secs_f64() * 1e3,
            b_p95.as_secs_f64() * 1e3,
            stats.gpu_draw_calls,
            stats.gpu_batches,
            stats.gpu_submit_duration.as_secs_f64() * 1e3,
            checksum_a,
        );
    }

    // Resolution scaling at 1000 rects (mode B).
    let view = Custom::from_paint(RectScene { count: 1000 }).build();
    for (w, h) in [(640, 420), (1280, 720), (1920, 1080), (2560, 1440)] {
        frame.resize_with_density_f32(w, h, 1.0).expect("resize");
        for _ in 0..3 {
            frame.render(&view).expect("warmup");
        }
        let mut times = Vec::new();
        for _ in 0..7 {
            let start = Instant::now();
            frame.render(&view).expect("render");
            times.push(start.elapsed());
        }
        let (median, p95) = median_p95(times);
        println!(
            "gpu rects-1000@{w}x{h}: mediana={:.3} ms p95={:.3} ms checksum={}",
            median.as_secs_f64() * 1e3,
            p95.as_secs_f64() * 1e3,
            checksum(&frame),
        );
    }

    // Gradients (radial + multi-stop diagonal rects via DrawPath).
    struct GradScene;
    impl kairux::CustomPaint for GradScene {
        fn measure(&self) -> (usize, usize) {
            (1280, 720)
        }
        fn paint(&self, canvas: &mut dyn kairux::PaintSink) {
            for i in 0..100 {
                let x = 20.0 + ((i * 73) % 1120) as f32;
                let y = 20.0 + ((i * 151) % 580) as f32;
                if i % 2 == 0 {
                    canvas.draw_rect(
                        Rect::new(x, y, 90.0, 60.0),
                        &Paint {
                            brush: kairux::Brush::radial(
                                Point::new(x + 45.0, y + 30.0),
                                55.0,
                                vec![
                                    kairux::GradientStop::new(0.0, Color(255, 255, 255)),
                                    kairux::GradientStop::new(1.0, prim_color(i)),
                                ],
                            ),
                            ..Paint::default()
                        },
                    );
                } else {
                    canvas.draw_rect(
                        Rect::new(x, y, 90.0, 60.0),
                        &Paint {
                            brush: kairux::Brush::linear_multi(
                                Point::new(x, y),
                                Point::new(x + 90.0, y + 60.0),
                                vec![
                                    kairux::GradientStop::new(0.0, prim_color(i)),
                                    kairux::GradientStop::new(0.5, Color(255, 255, 255)),
                                    kairux::GradientStop::new(1.0, Color(20, 20, 30)),
                                ],
                            ),
                            ..Paint::default()
                        },
                    );
                }
            }
        }
    }
    frame
        .resize_with_density_f32(1280, 720, 1.0)
        .expect("resize");
    let grad_view = Custom::from_paint(GradScene).build();
    for _ in 0..3 {
        frame.render(&grad_view).expect("warmup grad");
    }
    let mut times = Vec::new();
    for _ in 0..15 {
        let start = Instant::now();
        frame.render(&grad_view).expect("render grad");
        times.push(start.elapsed());
    }
    let (median, p95) = median_p95(times);
    println!(
        "gpu gradients-100: mediana={:.3} ms p95={:.3} ms checksum={}",
        median.as_secs_f64() * 1e3,
        p95.as_secs_f64() * 1e3,
        checksum(&frame),
    );

    // Images (texture cache: 100 thumbs of one static image).
    let mut pixels = vec![0u8; 16 * 16 * 3];
    for y in 0..16 {
        for x in 0..16 {
            let i = (y * 16 + x) * 3;
            pixels[i] = (x * 16) as u8;
            pixels[i + 1] = (y * 16) as u8;
            pixels[i + 2] = 200;
        }
    }
    let leaked: &'static [u8] = Box::leak(pixels.into_boxed_slice());
    let image = kairux::widgets::RgbImage::new(leaked, 16, 16).expect("image");
    let mut rows = Vec::new();
    for _ in 0..10 {
        let mut cells = Vec::new();
        for _ in 0..10 {
            cells.push(image.clone().cover(96, 64));
        }
        rows.push(Row::new().children(cells).build());
    }
    let img_view = Column::new().children(rows).build();
    for _ in 0..3 {
        frame.render(&img_view).expect("warmup img");
    }
    let mut times = Vec::new();
    for _ in 0..15 {
        let start = Instant::now();
        frame.render(&img_view).expect("render img");
        times.push(start.elapsed());
    }
    let (median, p95) = median_p95(times);
    let info = frame.gpu_info();
    println!(
        "gpu images-100: mediana={:.3} ms p95={:.3} ms draws={} textures={} hits={} misses={} checksum={}",
        median.as_secs_f64() * 1e3,
        p95.as_secs_f64() * 1e3,
        info.draw_calls,
        info.textures,
        info.texture_hits,
        info.texture_misses,
        checksum(&frame),
    );

    // Glyphs (atlas cold upload vs warm cache hits).
    frame
        .resize_with_density_f32(1280, 720, 1.0)
        .expect("resize");
    let mut text_rows = Vec::new();
    for row in 0..12 {
        text_rows.push(
            kairux::widgets::Text::new(format!("Fila {row} — texto GPU 0123456789 ñandú rápido"))
                .size(20.0)
                .color(Color(240, 240, 240))
                .build(),
        );
    }
    let text_view = Column::new().children(text_rows).build();
    let cold_start = Instant::now();
    frame.render(&text_view).expect("cold glyph render");
    let cold = cold_start.elapsed();
    let mut times = Vec::new();
    for _ in 0..15 {
        let start = Instant::now();
        frame.render(&text_view).expect("render glyphs");
        times.push(start.elapsed());
    }
    let (median, p95) = median_p95(times);
    let info = frame.gpu_info();
    println!(
        "gpu glyphs: cold={:.3} ms warm mediana={:.3} ms p95={:.3} ms pages={} glyphs={} hits={} misses={} uploads={} upload_bytes={} text_draws={} checksum={}",
        cold.as_secs_f64() * 1e3,
        median.as_secs_f64() * 1e3,
        p95.as_secs_f64() * 1e3,
        info.atlas_pages,
        info.atlas_glyphs,
        info.atlas_hits,
        info.atlas_misses,
        info.atlas_uploads,
        info.atlas_upload_bytes,
        info.text_draw_calls,
        checksum(&frame),
    );

    // Vector coverage mode for the path scenarios below
    // (KAIRUX_BENCH_VECTOR_MODE=hybrid|gpu|auto; default auto).
    let vector_mode = match std::env::var("KAIRUX_BENCH_VECTOR_MODE").as_deref() {
        Ok("hybrid") => kairux::VectorRasterMode::Hybrid,
        Ok("gpu") => kairux::VectorRasterMode::Gpu,
        _ => kairux::VectorRasterMode::Auto,
    };
    frame.set_vector_raster_mode(vector_mode);

    // Vector paths (mask rasterization cold vs cache-warm).
    for (name, scene) in [
        (
            "circles-1000",
            PrimScene {
                count: 1000,
                kind: PrimKind::Circles,
            },
        ),
        (
            "beziers-1000",
            PrimScene {
                count: 1000,
                kind: PrimKind::Beziers,
            },
        ),
    ] {
        let view = Custom::from_paint(scene).build();
        let cold_start = Instant::now();
        frame.render(&view).expect("cold path render");
        let cold = cold_start.elapsed();
        let cold_info = frame.gpu_info();
        let mut times = Vec::new();
        for _ in 0..15 {
            let start = Instant::now();
            frame.render(&view).expect("render paths");
            times.push(start.elapsed());
        }
        let (median, p95) = median_p95(times);
        let info = frame.gpu_info();
        println!(
            "gpu paths-{name} [{mode}]: cold={:.3} ms (tess {:.3} ms) warm mediana={:.3} ms p95={:.3} ms masks={} hits={} misses={} tris={} vec_gpu={} vec_hybrid={} vec_fb={} disp={} edges={} checksum={}",
            cold.as_secs_f64() * 1e3,
            cold_info.tessellation_duration.as_secs_f64() * 1e3,
            median.as_secs_f64() * 1e3,
            p95.as_secs_f64() * 1e3,
            info.path_masks,
            info.mask_hits,
            info.mask_misses,
            info.vector_triangles,
            info.vector_jobs_gpu,
            info.vector_jobs_hybrid,
            info.vector_fallbacks,
            info.vector_dispatches,
            info.vector_edges,
            checksum(&frame),
            mode = vector_mode.name(),
        );
    }

    // GPU layers & effects (Phase 05D): the Phase-04 scenarios
    // through pooled render targets (no readback in mode A
    // is not toggled here; timings include the explicit
    // readback only when median_p95 samples after checksum).
    for (name, scene) in [
        (
            "layers-100",
            PrimScene {
                count: 100,
                kind: PrimKind::SmallLayers,
            },
        ),
        (
            "nested-100",
            PrimScene {
                count: 100,
                kind: PrimKind::NestedLayers,
            },
        ),
        (
            "blur-100",
            PrimScene {
                count: 100,
                kind: PrimKind::BlurRegions,
            },
        ),
        (
            "shadow-100",
            PrimScene {
                count: 100,
                kind: PrimKind::ShadowLayers,
            },
        ),
        (
            "mask-100",
            PrimScene {
                count: 100,
                kind: PrimKind::MaskLayers,
            },
        ),
        (
            "backdrop-100",
            PrimScene {
                count: 100,
                kind: PrimKind::BackdropRegions,
            },
        ),
    ] {
        let view = Custom::from_paint(scene).build();
        let cold_start = Instant::now();
        frame.render(&view).expect("cold layer render");
        let cold = cold_start.elapsed();
        let mut times = Vec::new();
        for _ in 0..15 {
            let start = Instant::now();
            frame.render(&view).expect("render layers");
            times.push(start.elapsed());
        }
        let (median, p95) = median_p95(times);
        let info = frame.gpu_info();
        println!(
            "gpu {name}: cold={:.3} ms warm mediana={:.3} ms p95={:.3} ms layers={} depth={} effect_passes={} targets_alloc={} reused={} bytes_peak={} blur={:.3}ms shadow={:.3}ms mask={:.3}ms backdrop={:.3}ms composite={:.3}ms checksum={}",
            cold.as_secs_f64() * 1e3,
            median.as_secs_f64() * 1e3,
            p95.as_secs_f64() * 1e3,
            info.layers_completed,
            info.layer_depth_max,
            info.effect_passes,
            info.targets_allocated,
            info.targets_reused,
            info.target_bytes_peak,
            info.blur_duration.as_secs_f64() * 1e3,
            info.shadow_duration.as_secs_f64() * 1e3,
            info.mask_duration.as_secs_f64() * 1e3,
            info.backdrop_duration.as_secs_f64() * 1e3,
            info.composite_duration.as_secs_f64() * 1e3,
            checksum(&frame),
        );
    }
}

/// IMP-1 math micro-benchmarks: rigid (decompose) transform
/// lerp vs the historical component-wise lerp — quality
/// (worst determinant deviation over rotation sweeps) and
/// cost per operation in release. Deterministic inputs.
fn math_bench() {
    use std::hint::black_box;

    use kairux::{Affine3D, Path, Point, Quat, Transform2D, Vec3};

    let component_lerp = |a: Transform2D, b: Transform2D, t: f32| Transform2D {
        a: a.a + (b.a - a.a) * t,
        b: a.b + (b.b - a.b) * t,
        c: a.c + (b.c - a.c) * t,
        d: a.d + (b.d - a.d) * t,
        e: a.e + (b.e - a.e) * t,
        f: a.f + (b.f - a.f) * t,
    };

    // Quality gate: pure-rotation sweeps must keep det == 1.
    let (mut worst_component, mut worst_rigid) = (0.0f32, 0.0f32);
    for degrees in [30.0f32, 90.0, 135.0, 179.0] {
        let a = Transform2D::IDENTITY;
        let b = Transform2D::from_rotation(degrees.to_radians());
        for step in 0..=20 {
            let t = step as f32 / 20.0;
            worst_component =
                worst_component.max((component_lerp(a, b, t).determinant() - 1.0).abs());
            worst_rigid = worst_rigid.max((a.lerp(b, t).determinant() - 1.0).abs());
        }
    }
    println!(
        "math: rotation-sweep worst |det-1| componente={worst_component:.4} rigido={worst_rigid:.4}"
    );

    fn measure<F: FnMut() -> R, R>(label: &str, mut f: F) {
        let mut best = Duration::MAX;
        for _ in 0..5 {
            let start = Instant::now();
            for _ in 0..2000 {
                black_box(f());
            }
            best = best.min(start.elapsed() / 2000);
        }
        println!("math: {label} {:.1} ns/op", best.as_secs_f64() * 1e9);
    }

    let a2 = Transform2D::from_translation(10.0, 20.0);
    let b2 = Transform2D::from_translation(110.0, -40.0)
        .concat(Transform2D::from_rotation(1.2))
        .concat(Transform2D::from_scale(1.5, 0.75));
    // Varying `t` per iteration keeps the compiler from
    // hoisting the whole loop (constant inputs).
    let mut step = 0u32;
    measure("Transform2D component lerp (baseline)", || {
        let t = (step % 101) as f32 / 100.0;
        step += 1;
        component_lerp(a2, b2, t)
    });
    let mut step = 0u32;
    measure("Transform2D rigid lerp (decompose)", || {
        let t = (step % 101) as f32 / 100.0;
        step += 1;
        a2.lerp(b2, t)
    });

    let a3 = Affine3D::IDENTITY;
    let b3 = Affine3D::from_translation(Vec3::new(5.0, -3.0, 2.0))
        .compose(Affine3D::from_rotation_quat(
            Quat::from_axis_angle(Vec3::UNIT_Y, 1.1).unwrap(),
        ))
        .compose(Affine3D::from_scale(Vec3::new(1.5, 0.75, 2.0)));
    measure("Affine3D rigid lerp (TRS+slerp)", || a3.lerp(b3, 0.37));

    measure("Path::arc_to_point half-ellipse", || {
        let mut path = Path::new();
        path.move_to(Point::new(50.0, 0.0));
        path.arc_to_point(Point::new(-50.0, 0.0), 50.0, 30.0, 0.0, false, true);
        path.bounds().width
    });
}

fn main() {
    math_bench();
    let view = scene();
    for (width, height) in [(640, 420), (1280, 720), (1920, 1080), (2560, 1440)] {
        let mut frame = Frame::new(width, height, Color(24, 32, 44)).expect("frame");
        // First render (cold typography cache) + warmup.
        let cold_start = Instant::now();
        frame.render(&view).expect("render frío");
        let cold = cold_start.elapsed();
        for _ in 0..5 {
            frame.render(&view).expect("render de calentamiento");
        }
        let mut samples = Vec::new();
        for _ in 0..30 {
            let start = Instant::now();
            frame.render(&view).expect("render medido");
            samples.push(start.elapsed());
        }
        let (median, p95) = median_p95(samples);
        println!(
            "{width}x{height}: frío={:.3} ms  mediana={:.3} ms  p95={:.3} ms  checksum={}  píxeles={}",
            cold.as_secs_f64() * 1e3,
            median.as_secs_f64() * 1e3,
            p95.as_secs_f64() * 1e3,
            checksum(&frame),
            frame.pixels().len(),
        );
        // Per-phase breakdown (DisplayList pipeline only):
        // medians of layout/composition/raster.
        let (mut layouts, mut composes, mut rasters) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..10 {
            frame.render(&view).expect("render por fases");
            let stats = frame.frame_stats();
            layouts.push(stats.layout_duration);
            composes.push(stats.composition_duration);
            rasters.push(stats.raster_duration);
        }
        let last = frame.frame_stats();
        let (lm, _) = median_p95(layouts);
        let (cm, _) = median_p95(composes);
        let (rm, _) = median_p95(rasters);
        println!(
            "  fases: layout={:.3} ms  composición={:.3} ms  raster={:.3} ms  comandos={}  lista={} B",
            lm.as_secs_f64() * 1e3,
            cm.as_secs_f64() * 1e3,
            rm.as_secs_f64() * 1e3,
            last.draw_commands,
            last.display_list_bytes,
        );
    }

    // Phase 06B incremental layout: same static scene rendered
    // repeatedly; second+ renders reuse measured subtrees.
    // Layout-phase medians with the cache on vs off isolate
    // the avoided measurement work (build/composition are
    // unchanged by design in 06B).
    {
        let mut frame = Frame::new(1280, 720, Color(24, 32, 44)).expect("frame");
        for _ in 0..5 {
            frame.render(&view).expect("warmup incremental");
        }
        let mut layouts_on = Vec::new();
        for _ in 0..30 {
            frame.render(&view).expect("render incremental");
            layouts_on.push(frame.frame_stats().layout_duration);
        }
        let (on_hit, on_miss, _) = frame.layout_cache_stats();
        frame.set_layout_cache_enabled(false);
        let mut layouts_off = Vec::new();
        for _ in 0..30 {
            frame.render(&view).expect("render full");
            layouts_off.push(frame.frame_stats().layout_duration);
        }
        let (on_med, _) = median_p95(layouts_on);
        let (off_med, _) = median_p95(layouts_off);
        println!(
            "incremental-layout 1280x720: con-caché layout={:.3} ms (hits={} misses={})  sin-caché layout={:.3} ms  checksum={}",
            on_med.as_secs_f64() * 1e3,
            on_hit,
            on_miss,
            off_med.as_secs_f64() * 1e3,
            checksum(&frame),
        );
    }

    // Phase-02 vector scenarios at a fixed 1280x720 (the pipeline
    // resolutions above are the regression baseline; these add
    // primitive-count scaling on top of the same engine).
    bench_vector(
        "circulos-100",
        PrimScene {
            count: 100,
            kind: PrimKind::Circles,
        },
    );
    bench_vector(
        "circulos-1000",
        PrimScene {
            count: 1000,
            kind: PrimKind::Circles,
        },
    );
    bench_vector(
        "circulos-10000",
        PrimScene {
            count: 10000,
            kind: PrimKind::Circles,
        },
    );
    bench_vector(
        "bezier-1000",
        PrimScene {
            count: 1000,
            kind: PrimKind::Beziers,
        },
    );
    bench_vector(
        "rotados-1000",
        PrimScene {
            count: 1000,
            kind: PrimKind::RotatedRects,
        },
    );
    bench_vector(
        "clipping-1000",
        PrimScene {
            count: 1000,
            kind: PrimKind::ClippedCircles,
        },
    );
    bench_vector(
        "translucent-strokes-1000",
        PrimScene {
            count: 1000,
            kind: PrimKind::TranslucentStrokes,
        },
    );
    bench_vector(
        "radial-gradients-1000",
        PrimScene {
            count: 1000,
            kind: PrimKind::RadialGradients,
        },
    );
    bench_vector(
        "transformed-clips-1000",
        PrimScene {
            count: 1000,
            kind: PrimKind::TransformedClips,
        },
    );
    bench_vector(
        "layers-10",
        PrimScene {
            count: 10,
            kind: PrimKind::SmallLayers,
        },
    );
    bench_vector(
        "layers-100",
        PrimScene {
            count: 100,
            kind: PrimKind::SmallLayers,
        },
    );
    bench_vector(
        "layers-1000",
        PrimScene {
            count: 1000,
            kind: PrimKind::SmallLayers,
        },
    );
    bench_vector(
        "nested-layers-100",
        PrimScene {
            count: 100,
            kind: PrimKind::NestedLayers,
        },
    );
    bench_vector(
        "blur-regions-100",
        PrimScene {
            count: 100,
            kind: PrimKind::BlurRegions,
        },
    );
    bench_vector(
        "shadow-layers-100",
        PrimScene {
            count: 100,
            kind: PrimKind::ShadowLayers,
        },
    );
    bench_vector(
        "mask-layers-1000",
        PrimScene {
            count: 1000,
            kind: PrimKind::MaskLayers,
        },
    );
    bench_vector(
        "backdrop-regions-100",
        PrimScene {
            count: 100,
            kind: PrimKind::BackdropRegions,
        },
    );
    #[cfg(feature = "vulkan")]
    bench_gpu_rects();
    bench_vector(
        "combined-layers-100",
        PrimScene {
            count: 100,
            kind: PrimKind::CombinedLayers,
        },
    );
}
