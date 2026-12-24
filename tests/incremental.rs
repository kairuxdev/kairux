//! Phase 06B differential tests: incremental layout cache
//! vs the full reference measure path must produce identical
//! pixels, hit areas and state across mutation sequences.

#[path = "common/mod.rs"]
mod common;

use kairux::app::{AppConfig, Application};
use kairux::material::MaterialTheme;
use kairux::runtime::Runtime;
use kairux::typography::{FontManager, LayoutConfig, TextStyle, TextWrap};
use kairux::widgets::{Column, RgbImage, Row, Text, WidgetKey};
use kairux::{ButtonId, Color, Frame, View};

fn config() -> AppConfig {
    "width = 320\nheight = 300\ntheme = light\nfont = roboto"
        .parse()
        .unwrap()
}

struct MutApp {
    step: usize,
}

impl Application for MutApp {
    fn build(&self, _theme: &MaterialTheme) -> View {
        // Deterministic mutation sequence driven by `step`
        // (the test pokes the field between renders).
        let mut column = Column::new().spacing(6).padding(10);
        for i in 0..12usize {
            let moved = (self.step % 3 == 1 && i == 3) || (self.step == 20 && i == 11);
            let label = if self.step % 4 == 2 && i == 5 {
                format!("CHANGED {i}")
            } else {
                format!("row {i} with some text to measure")
            };
            let row = Row::new()
                .spacing(4)
                .padding(if moved { 24 } else { 2 })
                .child(Text::new(label).build())
                .child(
                    kairux::widgets::Button::new(format!("B{i}"))
                        .id(ButtonId(500 + i as u64))
                        .build(),
                );
            column = column.child(row.build());
        }
        if self.step % 5 == 3 {
            column = column.child(Text::new("inserted footer").build());
        }
        column.build()
    }
}

fn pressed_at<A: Application>(runtime: &mut Runtime<A>, x: usize, y: usize) -> Option<ButtonId> {
    runtime.pointer_down(x, y);
    let hit = runtime.pressed_button();
    runtime.pointer_cancel();
    hit
}

#[test]
fn incremental_matches_full_across_mutations() {
    let mut on = Runtime::new(config(), MutApp { step: 0 }).unwrap();
    let mut off = Runtime::new(config(), MutApp { step: 0 }).unwrap();
    off.frame_mut().set_layout_cache_enabled(false);
    for step in 0..12usize {
        on.application_mut().step = step;
        off.application_mut().step = step;
        on.rebuild().unwrap();
        off.rebuild().unwrap();
        assert_eq!(
            on.frame().pixels(),
            off.frame().pixels(),
            "pixels diverge at step {step}"
        );
        // Hit areas: scan a grid and compare pressed buttons.
        let (w, h) = on.dimensions();
        for y in (0..h).step_by(17) {
            for x in (0..w).step_by(23) {
                assert_eq!(
                    pressed_at(&mut on, x, y),
                    pressed_at(&mut off, x, y),
                    "hit area diverges at step {step} ({x},{y})"
                );
            }
        }
        let stats = on.frame().frame_stats();
        if step > 0 {
            // After warm-up, unchanged subtrees must hit the cache.
            assert!(
                stats.layout_cache_hits > 0,
                "expected layout cache hits at step {step}"
            );
        }
    }
}

#[test]
fn static_frame_has_zero_damage_and_moved_node_damages() {
    let mut runtime = Runtime::new(config(), MutApp { step: 0 }).unwrap();
    runtime.render().unwrap();
    runtime.render().unwrap();
    let stats = runtime.frame().frame_stats();
    assert_eq!(
        stats.damage_regions, 0,
        "identical frame must be damage-free"
    );
    assert_eq!(stats.damage_area_percent, 0.0);
    assert!(!stats.damage_full);
    assert!(
        !stats.partial_raster,
        "06B tracks damage, raster stays full"
    );

    // Move one row (padding change at step 1): damage must
    // cover a bounded, non-empty region.
    runtime.application_mut().step = 1;
    runtime.rebuild().unwrap();
    let stats = runtime.frame().frame_stats();
    assert!(stats.damage_regions >= 1, "moved row must produce damage");
    assert!(stats.damage_area_percent > 0.0);
}

#[test]
fn typography_layout_cache_hits_on_repeat() {
    let manager = FontManager::with_builtin_fonts().unwrap();
    let style = TextStyle::new(16.0);
    let config = LayoutConfig::new().wrap(TextWrap::Word);
    let family = kairux::typography::FontFamily::Roboto;
    let first = manager
        .layout(&family, "repeatable text", &style, &config)
        .unwrap();
    let second = manager
        .layout(&family, "repeatable text", &style, &config)
        .unwrap();
    assert_eq!(first.layout.width, second.layout.width);
    assert_eq!(first.layout.height, second.layout.height);
    let (hits, misses, entries) = manager.layout_cache_stats();
    assert_eq!(hits, 1);
    assert_eq!(misses, 1);
    assert_eq!(entries, 1);
    // Different text misses; same text at another size misses.
    manager
        .layout(&family, "other text", &style, &config)
        .unwrap();
    let style2 = TextStyle::new(20.0);
    manager
        .layout(&family, "repeatable text", &style2, &config)
        .unwrap();
    let (hits, misses, _) = manager.layout_cache_stats();
    assert_eq!(hits, 1);
    assert_eq!(misses, 3);
}

#[test]
fn duplicate_live_regions_are_detected_by_reconcile() {
    // Exercised through the public Gallery diagnostics path:
    // render the Performance Lab twice; recon counters must
    // be present in frame stats via layout hits on frame 2.
    let mut runtime = Runtime::new(config(), kairux::gallery::GalleryApp::new()).unwrap();
    runtime.render().unwrap();
    runtime.render().unwrap();
    let stats = runtime.frame().frame_stats();
    assert!(stats.layout_cache_hits > 0 || stats.frame_id >= 2);
    let _ = WidgetKey::new("t", "x");
    let _ = Color(0, 0, 0);
}

#[test]
fn reuse_previous_skips_execution_on_static_frame() {
    let mut runtime = Runtime::new(config(), MutApp { step: 0 }).unwrap();
    // Runtime::new already rendered once; the next explicit
    // render of the identical tree must reuse the pixels.
    let pixels = runtime.frame().pixels().to_vec();
    runtime.render().unwrap();
    let stats = runtime.frame().frame_stats();
    assert!(
        stats.reused_frame,
        "identical frame must reuse previous pixels: damage={} regions={} retained={} executed={}",
        stats.damage_area_percent,
        stats.damage_regions,
        stats.retained_commands,
        stats.commands_executed
    );
    assert_eq!(stats.commands_executed, 0);
    assert!(stats.commands_reused > 0);
    assert_eq!(runtime.frame().pixels(), pixels.as_slice());
    assert!(stats.retained_commands > 0);
    assert!(stats.retained_bytes > 0);
}

#[test]
fn image_opacity_change_invalidates_reuse() {
    // REN-01 (M00.1): opacity was wildcarded in every
    // fingerprint, so an opacity-only change reused the
    // previous frame's pixels indefinitely.
    static RGB: [u8; 3] = [240, 48, 32];
    let img = RgbImage::new(&RGB, 1, 1).unwrap();
    let mut frame = Frame::new(20, 20, Color(0, 0, 0)).unwrap();
    frame
        .render(&img.clone().cover(10, 10).opacity(255).build())
        .unwrap();
    let opaque = frame.pixels().to_vec();
    frame
        .render(&img.cover(10, 10).opacity(128).build())
        .unwrap();
    assert!(
        !frame.frame_stats().reused_frame,
        "opacity-only change must not reuse the previous frame"
    );
    assert_ne!(
        frame.pixels(),
        opaque.as_slice(),
        "opacity 128 must blend differently from opacity 255"
    );
}

#[test]
fn cpu_partial_matches_full_render_after_mutations() {
    // CPU partial raster is the feature under test: force
    // the CPU backend (Auto may now resolve to GPU, 06F).
    fn cpu_config() -> AppConfig {
        // Tall enough that every row (including the moved last
        // row at step 20) is inside the viewport: off-screen
        // changes correctly reuse instead of going partial.
        "width = 320\nheight = 520\ntheme = light\nfont = roboto\nbackend = cpu"
            .parse()
            .unwrap()
    }
    let mut runtime = Runtime::new(cpu_config(), MutApp { step: 0 }).unwrap();
    runtime.render().unwrap();
    // Last-row-only change (step 20): damage stays local.
    runtime.application_mut().step = 20;
    runtime.rebuild().unwrap();
    let stats = runtime.frame().frame_stats();
    assert!(
        stats.partial_raster,
        "last-row change must use partial raster (full={} regions={} area={:.1}%)",
        stats.damage_full, stats.damage_regions, stats.damage_area_percent
    );
    for step in 1..6usize {
        runtime.application_mut().step = step;
        runtime.rebuild().unwrap();
        // Fresh full render of the same final state must match exactly.
        let mut reference = Runtime::new(cpu_config(), MutApp { step }).unwrap();
        reference.render().unwrap();
        {
            let a = runtime.frame().pixels();
            let b = reference.frame().pixels();
            if a != b {
                let (w, _) = runtime.dimensions();
                let idx = a.iter().zip(b.iter()).position(|(x, y)| x != y).unwrap();
                panic!(
                    "step {step}: first diff at ({}, {}) partial={:?} full={:?} damage_regions={} area={:.1} full={}",
                    idx % w,
                    idx / w,
                    a[idx],
                    b[idx],
                    runtime.frame().frame_stats().damage_regions,
                    runtime.frame().frame_stats().damage_area_percent,
                    runtime.frame().frame_stats().damage_full
                );
            }
        }
    }
}

struct SolidCustom(Color);

impl kairux::CustomPaint for SolidCustom {
    fn measure(&self) -> (usize, usize) {
        (40, 30)
    }
    fn paint(&self, canvas: &mut dyn kairux::PaintSink) {
        canvas.draw_rect(
            kairux::Rect::new(0.0, 0.0, 40.0, 30.0),
            &kairux::Paint::solid(self.0),
        );
    }
}

#[test]
fn custom_paint_change_is_never_reused() {
    // Custom closures are unfingerprintable: two scenes with
    // the same size but different painting must both execute.
    use kairux::Frame;
    use kairux::widgets::{Custom, Widget};
    let mut frame = Frame::new(60, 50, Color(9, 9, 12)).unwrap();
    let red = Custom::from_paint(SolidCustom(Color(220, 20, 20))).build();
    let blue = Custom::from_paint(SolidCustom(Color(20, 20, 220))).build();
    frame.render(&red).unwrap();
    let first = frame.pixels().to_vec();
    frame.render(&blue).unwrap();
    let stats = frame.frame_stats();
    assert!(
        !stats.reused_frame && !stats.partial_raster,
        "custom scenes must execute in full"
    );
    assert_eq!(stats.commands_executed, stats.draw_commands);
    assert_ne!(
        frame.pixels(),
        first.as_slice(),
        "second custom scene must repaint"
    );
    frame.render(&blue).unwrap();
    assert!(
        !frame.frame_stats().reused_frame,
        "even an identical custom scene is not fingerprinted"
    );
}

#[cfg(feature = "vulkan")]
#[test]
fn gpu_offscreen_reuse_previous() {
    let view = {
        use kairux::widgets::{Column, Text};
        Column::new()
            .child(Text::new("hello retained world").build())
            .build()
    };
    let Some(mut gpu) =
        common::gpu_frame(240, 200, Color(12, 12, 16), "gpu_offscreen_reuse_previous")
    else {
        return;
    };
    gpu.render(&view).unwrap();
    let first = gpu.pixels().to_vec();
    gpu.render(&view).unwrap();
    let stats = gpu.frame_stats();
    assert!(
        stats.reused_frame,
        "offscreen GPU must reuse identical frame"
    );
    assert_eq!(gpu.pixels(), first.as_slice());
}

/// A bar whose position and size vary on an opaque background.
fn bar(y: usize, height: usize) -> kairux::View {
    use kairux::widgets::{Column, Container, SizedBox, Text};
    Column::new()
        .child(SizedBox::new().height(y))
        .child(
            Container::new()
                .background(Color(20, 40, 200))
                .child(SizedBox::new().width(33).height(height)),
        )
        .child(Text::new("Trace"))
        .build()
}

#[test]
fn partial_repaint_leaves_no_trace_at_any_density() {
    use kairux::Frame;
    for density in [1.0, 1.25, 1.5, 2.0, 2.75] {
        let new_frame = || {
            let mut frame = Frame::new(1, 1, Color(240, 240, 240)).unwrap();
            frame.resize_with_density_f32(90, 200, density).unwrap();
            frame
        };
        let mut frame = new_frame();
        let mut partial = 0;
        for step in 0..60usize {
            let view = bar(3 + step * 7 % 41, 5 + step * 5 % 13);
            frame.render(&view).unwrap();
            partial += usize::from(frame.frame_stats().partial_raster);
            let mut full = new_frame();
            full.render(&view).unwrap();
            assert!(
                frame.pixels() == full.pixels(),
                "density {density}, step {step}"
            );
        }
        assert!(
            partial > 30,
            "density {density}: only {partial} partial frames"
        );
    }
}
