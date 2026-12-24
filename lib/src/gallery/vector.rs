//! Vector Graphics screen: live demos of the engine's vector
//! rasterizer (shapes, curves, transforms, gradients, clipping
//! and alpha blending) drawn through a `CustomPaint` widget.
//!
//! Sliders (real stateful widgets) drive the paint parameters:
//! rotation, scale, stroke width, opacity and curve bend are
//! read back from local state on every build, so dragging a
//! slider repaints the scene through the full
//! Layout → DisplayList → CpuBackend pipeline.

use crate::core::{Brush, GradientStop, Paint, PaintSink, StrokeCap, StrokeJoin, Transform2D};
use crate::core::{Path, Point, Rect, Vector};
use crate::material::MaterialTheme;
use crate::widgets::{
    BuildContext, Column, Custom, Slider, SliderState, Text, Widget, WidgetKey, Wrap,
};
use crate::{Color, CustomPaint, View};

use super::{GalleryApp, section};

/// Parameters of the vector scene, driven by the sliders.
#[derive(Clone)]
struct VectorDemoPaint {
    rotation: f32,
    scale: f32,
    stroke_width: f32,
    opacity: u8,
    bend: f32,
}

impl CustomPaint for VectorDemoPaint {
    fn measure(&self) -> (usize, usize) {
        (340, 250)
    }

    fn paint(&self, canvas: &mut dyn PaintSink) {
        let panel = Paint::solid(Color(16, 26, 38));
        canvas.draw_rounded_rect(Rect::new(0.0, 0.0, 340.0, 250.0), 14.0, &panel);

        // Transform2D cell: rigid decompose-lerp between
        // identity and the rotated+scaled end state (the
        // rotation slider is `t` in [0, 2pi] -> [0, 1]);
        // component-wise lerp would shrink the square
        // mid-flight, decompose-lerp keeps it rigid.
        let start = Transform2D::from_translation(85.0, 72.0);
        let end = start
            .concat(Transform2D::from_rotation(self.rotation))
            .concat(Transform2D::from_scale(self.scale, self.scale));
        let t = (self.rotation / (2.0 * core::f32::consts::PI)).clamp(0.0, 1.0);
        let mid = start.lerp(end, t);
        let corners = [
            Point::new(-30.0, -30.0),
            Point::new(30.0, -30.0),
            Point::new(30.0, 30.0),
            Point::new(-30.0, 30.0),
        ]
        .map(|point| mid.map_point(point));
        let mut square = Path::new();
        square.move_to(corners[0]);
        for corner in &corners[1..] {
            square.line_to(*corner);
        }
        square.close();
        canvas.draw_path(
            &square,
            &Paint::solid(Color(42, 47, 94)).with_opacity(self.opacity),
        );

        // Circle: vertical linear gradient in local space.
        canvas.save();
        canvas.translate(Vector::new(85.0, 72.0));
        canvas.rotate(self.rotation);
        canvas.scale(self.scale, self.scale);
        canvas.draw_circle(
            Point::new(0.0, 0.0),
            34.0,
            &Paint {
                brush: Brush::LinearGradient {
                    from: Point::new(0.0, -34.0),
                    to: Point::new(0.0, 34.0),
                    top: Color(139, 124, 246),
                    bottom: Color(255, 95, 143),
                },
                opacity: self.opacity,
                ..Paint::default()
            },
        );
        canvas.restore();

        // Elliptical arcs (top-middle): endpoint-parameter
        // half arc below, center-parameter quarter arc above.
        canvas.save();
        canvas.translate(Vector::new(170.0, 40.0));
        let mut half = Path::new();
        half.move_to(Point::new(-38.0, 14.0));
        half.arc_to_point(Point::new(38.0, 14.0), 48.0, 30.0, 0.0, false, true);
        canvas.draw_path(
            &half,
            &Paint::stroke(Color(15, 213, 192), self.stroke_width * 0.8).with_opacity(self.opacity),
        );
        let mut quarter = Path::new();
        quarter.move_to(Point::new(38.0, 34.0));
        quarter.arc_to(
            Point::new(0.0, 34.0),
            38.0,
            14.0,
            0.0,
            -core::f32::consts::FRAC_PI_2,
            false,
        );
        canvas.draw_path(
            &quarter,
            &Paint::stroke(Color(255, 120, 180), self.stroke_width * 0.8)
                .with_opacity(self.opacity),
        );
        canvas.restore();

        // RoundedRect outline (top-right), rotated at half speed.
        canvas.save();
        canvas.translate(Vector::new(255.0, 72.0));
        canvas.rotate(self.rotation * 0.5);
        canvas.scale(self.scale, self.scale);
        canvas.draw_rounded_rect(
            Rect::new(-46.0, -33.0, 92.0, 66.0),
            18.0,
            &Paint::stroke(Color(15, 213, 192), self.stroke_width).with_opacity(self.opacity),
        );
        canvas.restore();

        // Path: filled + stroked triangle (bottom-left).
        canvas.save();
        canvas.translate(Vector::new(80.0, 188.0));
        canvas.scale(self.scale, self.scale);
        let mut triangle = Path::new();
        triangle.move_to(Point::new(-38.0, 28.0));
        triangle.line_to(Point::new(0.0, -32.0));
        triangle.line_to(Point::new(38.0, 28.0));
        triangle.close();
        canvas.draw_path(
            &triangle,
            &Paint::solid(Color(10, 60, 55)).with_opacity(self.opacity),
        );
        canvas.draw_path(
            &triangle,
            &Paint::stroke(Color(20, 224, 196), self.stroke_width).with_opacity(self.opacity),
        );
        canvas.restore();

        // Bezier: control polygon, curve and anchor dots.
        canvas.save();
        canvas.translate(Vector::new(190.0, 185.0));
        canvas.draw_ellipse(
            Point::new(0.0, 0.0),
            52.0,
            34.0,
            &Paint::stroke(Color(157, 127, 224), self.stroke_width * 0.7)
                .with_opacity(self.opacity),
        );
        let start = Point::new(-45.0, 25.0);
        let c1 = Point::new(-20.0, -self.bend);
        let c2 = Point::new(20.0, self.bend);
        let end = Point::new(45.0, -25.0);
        let guide = Paint::stroke(Color(120, 140, 160), 1.0);
        canvas.draw_line(start, c1, &guide);
        canvas.draw_line(end, c2, &guide);
        let mut curve = Path::new();
        curve.move_to(start);
        curve.cubic_to(c1, c2, end);
        canvas.draw_path(
            &curve,
            &Paint::stroke(Color(255, 120, 180), self.stroke_width).with_opacity(self.opacity),
        );
        for anchor in [start, c1, c2, end] {
            canvas.draw_circle(anchor, 3.0, &Paint::solid(Color(255, 255, 255)));
        }
        canvas.restore();

        // Alpha blending + clipping (bottom-right): a large
        // circle clipped to a small rect, over two translucent
        // overlapping circles.
        canvas.save();
        canvas.translate(Vector::new(282.0, 190.0));
        canvas.save();
        canvas.clip_rect(Rect::new(-42.0, -40.0, 84.0, 80.0));
        canvas.draw_circle(
            Point::new(0.0, 0.0),
            50.0,
            &Paint::solid(Color(232, 73, 15)).with_opacity(self.opacity),
        );
        canvas.restore();
        canvas.draw_circle(
            Point::new(-15.0, 0.0),
            26.0,
            &Paint::solid(Color(70, 90, 220)).with_opacity(self.opacity),
        );
        canvas.draw_circle(
            Point::new(15.0, 0.0),
            26.0,
            &Paint::solid(Color(230, 80, 90)).with_opacity(self.opacity),
        );
        canvas.restore();
    }
}

/// Advanced panel: translucent joins without double blending,
/// caps, miter limit fallback, radial and multi-stop gradients,
/// and exact rotated clipping — all through the same recording
/// Canvas. The selected join/cap come from the cycle buttons.
struct AdvancedPaint {
    rotation: f32,
    scale: f32,
    stroke_width: f32,
    opacity: u8,
    bend: f32,
    join: StrokeJoin,
    cap: StrokeCap,
}

impl CustomPaint for AdvancedPaint {
    fn measure(&self) -> (usize, usize) {
        (340, 300)
    }

    fn paint(&self, canvas: &mut dyn PaintSink) {
        let panel = Paint::solid(Color(16, 26, 38));
        canvas.draw_rounded_rect(Rect::new(0.0, 0.0, 340.0, 300.0), 14.0, &panel);
        let width = self.stroke_width.max(2.0);

        // Translucent L stroke with the selected join: the join
        // interior must blend once (no double-darkened corner).
        canvas.save();
        canvas.translate(Vector::new(70.0, 58.0));
        canvas.scale(self.scale, self.scale);
        let mut l_shape = Path::new();
        l_shape.move_to(Point::new(-32.0, 18.0));
        l_shape.line_to(Point::new(28.0, 18.0));
        l_shape.line_to(Point::new(28.0, -22.0));
        canvas.draw_path(
            &l_shape,
            &Paint::stroke(Color(255, 140, 60), width)
                .with_opacity(self.opacity)
                .with_join(self.join)
                .with_cap(self.cap),
        );
        canvas.restore();

        // Caps row: butt / round / square on three segments.
        for (index, cap) in [StrokeCap::Butt, StrokeCap::Round, StrokeCap::Square]
            .into_iter()
            .enumerate()
        {
            let y = 36.0 + index as f32 * 24.0;
            canvas.draw_line(
                Point::new(150.0, y),
                Point::new(230.0, y),
                &Paint::stroke(Color(15, 213, 192), width)
                    .with_opacity(self.opacity)
                    .with_cap(cap),
            );
        }

        // Radial gradient circle (top-right).
        canvas.draw_circle(
            Point::new(285.0, 58.0),
            30.0,
            &Paint {
                brush: Brush::radial(
                    Point::new(285.0, 58.0),
                    30.0,
                    vec![
                        GradientStop::new(0.0, Color(167, 139, 250)),
                        GradientStop::new(0.55, Color(255, 95, 143)),
                        GradientStop::with_alpha(1.0, Color(232, 73, 15), 200),
                    ],
                ),
                opacity: self.opacity,
                ..Paint::default()
            },
        );

        // Multi-stop linear bar (middle), alpha fading at the end.
        canvas.draw_rect(
            Rect::new(160.0, 128.0, 150.0, 22.0),
            &Paint {
                brush: Brush::linear_multi(
                    Point::new(160.0, 139.0),
                    Point::new(310.0, 139.0),
                    vec![
                        GradientStop::new(0.0, Color(139, 124, 246)),
                        GradientStop::with_alpha(0.5, Color(255, 95, 143), 200),
                        GradientStop::with_alpha(1.0, Color(232, 73, 15), 110),
                    ],
                ),
                opacity: self.opacity,
                ..Paint::default()
            },
        );

        // Sharp spike pointing right: the miter join at the tip
        // (limit 1.5) must fall back to bevel there.
        canvas.save();
        canvas.translate(Vector::new(70.0, 190.0));
        canvas.scale(self.scale, self.scale);
        let mut spike = Path::new();
        spike.move_to(Point::new(-40.0, 28.0));
        spike.line_to(Point::new(38.0, 0.0));
        spike.line_to(Point::new(-40.0, -28.0));
        canvas.draw_path(
            &spike,
            &Paint::stroke(Color(201, 168, 255), width)
                .with_opacity(self.opacity)
                .with_join(StrokeJoin::Miter)
                .with_miter_limit(1.5),
        );
        canvas.restore();

        // Rotated clipping (bottom-right): a big circle clipped
        // by a rotated rect — corners stay empty.
        canvas.save();
        canvas.translate(Vector::new(275.0, 200.0));
        canvas.save();
        canvas.rotate(self.rotation + self.bend.to_radians());
        canvas.clip_rect(Rect::new(-45.0, -28.0, 90.0, 56.0));
        canvas.draw_circle(
            Point::new(0.0, 0.0),
            42.0,
            &Paint::stroke(Color(255, 122, 60), width).with_opacity(self.opacity),
        );
        canvas.restore();
        canvas.restore();

        // Bezier echo with the bend slider (bottom-center-left).
        canvas.save();
        canvas.translate(Vector::new(150.0, 225.0));
        let mut curve = Path::new();
        curve.move_to(Point::new(-45.0, 20.0));
        curve.cubic_to(
            Point::new(-15.0, -self.bend),
            Point::new(15.0, self.bend),
            Point::new(45.0, -20.0),
        );
        canvas.draw_path(
            &curve,
            &Paint::stroke(Color(255, 120, 180), width).with_opacity(self.opacity),
        );
        canvas.restore();
    }
}

const JOIN_CYCLE: [StrokeJoin; 3] = [StrokeJoin::Miter, StrokeJoin::Round, StrokeJoin::Bevel];
const JOIN_LABELS: [&str; 3] = ["Miter", "Round", "Bevel"];
const CAP_CYCLE: [StrokeCap; 3] = [StrokeCap::Butt, StrokeCap::Round, StrokeCap::Square];
const CAP_LABELS: [&str; 3] = ["Butt", "Round", "Square"];

fn slider_value(ctx: &BuildContext, key: &WidgetKey, default: f32) -> f32 {
    ctx.peek_state::<SliderState>(key)
        .map(|state| state.value())
        .unwrap_or(default)
}

pub(super) fn build(app: &GalleryApp, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let _ = app;
    let rotation_key = WidgetKey::new("gallery-vector", "rotation");
    let scale_key = WidgetKey::new("gallery-vector", "scale");
    let stroke_key = WidgetKey::new("gallery-vector", "stroke");
    let opacity_key = WidgetKey::new("gallery-vector", "opacity");
    let bend_key = WidgetKey::new("gallery-vector", "bend");

    let demo = VectorDemoPaint {
        rotation: slider_value(ctx, &rotation_key, 20.0).to_radians(),
        scale: slider_value(ctx, &scale_key, 100.0) / 100.0,
        stroke_width: slider_value(ctx, &stroke_key, 3.0),
        opacity: (slider_value(ctx, &opacity_key, 90.0) * 255.0 / 100.0) as u8,
        bend: slider_value(ctx, &bend_key, 30.0),
    };

    let slider = |key: WidgetKey,
                  id: u64,
                  label: &'static str,
                  min: f32,
                  max: f32,
                  step: f32,
                  initial: f32,
                  ctx: &mut BuildContext| {
        Slider::new(key, crate::ButtonId(id))
            .range(min, max)
            .step(step)
            .initial(initial)
            .label(Text::new(label).color(theme.colors.on_surface))
            .build(ctx)
    };

    Column::new()
        .spacing(16)
        .stretch()
        .child(section(
            theme,
            "Vector Graphics",
            "Vector primitives rasterized by our own engine: from DisplayList commands to pixels with coverage antialiasing.",
            Custom::from_paint(demo.clone()).build(),
        ))
        .child(section(
            theme,
            "Controls",
            "Move the sliders: the scene repaints live with the same parameters.",
            Column::new()
                .spacing(10)
                .stretch()
                .child(slider(rotation_key, 950, "Rotation (degrees)", 0.0, 360.0, 15.0, 20.0, ctx))
                .child(slider(scale_key, 951, "Scale (%)", 50.0, 150.0, 10.0, 100.0, ctx))
                .child(slider(stroke_key, 952, "Stroke width", 1.0, 12.0, 1.0, 3.0, ctx))
                .child(slider(opacity_key, 953, "Opacity (%)", 10.0, 100.0, 10.0, 90.0, ctx))
                .child(slider(bend_key, 954, "Bezier curvature", -60.0, 60.0, 10.0, 30.0, ctx))
                .child(
                    Wrap::new()
                        .spacing(8)
                        .child(theme.filled_tonal_button(
                            crate::ButtonId(955),
                            format!("Join: {}", JOIN_LABELS[app.vector_join % 3]),
                        ))
                        .child(theme.filled_tonal_button(
                            crate::ButtonId(956),
                            format!("Cap: {}", CAP_LABELS[app.vector_cap % 3]),
                        )),
                ),
        ))
        .child(section(
            theme,
            "Advanced Graphics",
            "Alpha compositing in a single per-pixel pass, joins without double blending, caps, miter limit, gradients, and exact rotated clipping.",
            Custom::from_paint(AdvancedPaint {
                rotation: demo.rotation,
                scale: demo.scale,
                stroke_width: demo.stroke_width,
                opacity: demo.opacity,
                bend: demo.bend,
                join: JOIN_CYCLE[app.vector_join % 3],
                cap: CAP_CYCLE[app.vector_cap % 3],
            })
            .build(),
        ))
        .child(
            Text::new("Everything drawn here goes through DisplayList -> CpuBackend -> Surface (no GPU).")
                .wrap(crate::TextWrap::Word),
        )
        .build()
}
