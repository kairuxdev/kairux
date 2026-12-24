use std::time::Duration;

use super::animation::{AnimationSpec, Curve, Repeat};
use super::state::BuildContext;
use super::{
    AccessibilityRole, Expanded, Row, SemanticsDesc, SemanticsValue, SizedBox, Widget, WidgetKey,
};
use crate::core::{Path, Point};
use crate::{Color, CustomPaint, Paint, PaintSink, View};

/// Determinate progress indicator: track with proportional
/// fill using `flex` weights (fill ∝ value, rest ∝
/// 1−value), with no animation of its own. The width is
/// defined by the parent (in a `Column` with `stretch`, or
/// assigned by flex): the row of segments expands to that
/// width.
///
/// Normalization: `NaN` and −∞ ⇒ 0; +∞ ⇒ 1; everything else
/// is clamped to `[0, 1]`. No indeterminate mode (no
/// temporary consumer).
pub struct LinearProgressIndicator {
    value: f32,
    thickness: usize,
    track_color: Color,
    progress_color: Color,
    radius: usize,
    padding: usize,
    semantics_label: Option<String>,
}

impl LinearProgressIndicator {
    pub fn new(value: f32) -> Self {
        Self {
            value: Self::normalized(value),
            thickness: 4,
            track_color: Color(220, 220, 220),
            progress_color: Color(30, 100, 220),
            semantics_label: None,
            radius: 2,
            padding: 0,
        }
    }

    pub fn normalized(value: f32) -> f32 {
        if value.is_nan() || value == f32::NEG_INFINITY {
            0.0
        } else if value == f32::INFINITY {
            1.0
        } else {
            value.clamp(0.0, 1.0)
        }
    }

    /// Effective normalized value already applied by `new`.
    pub fn value(&self) -> f32 {
        self.value
    }

    /// Thickness in logical pixels (effective minimum: 1).
    pub fn thickness(mut self, thickness: usize) -> Self {
        self.thickness = thickness.max(1);
        self
    }

    /// Accessible name of what is progressing ("Upload").
    pub fn semantics_label(mut self, label: impl Into<String>) -> Self {
        self.semantics_label = Some(label.into());
        self
    }

    pub fn track_color(mut self, color: Color) -> Self {
        self.track_color = color;
        self
    }

    pub fn progress_color(mut self, color: Color) -> Self {
        self.progress_color = color;
        self
    }

    /// Corner radius applied to each segment.
    pub fn radius(mut self, radius: usize) -> Self {
        self.radius = radius;
        self
    }

    pub fn padding(mut self, pixels: usize) -> Self {
        self.padding = pixels;
        self
    }

    pub fn build(self) -> View {
        const STEPS: u32 = 1000;
        let fill = (self.value * STEPS as f32).round() as u32;
        let rest = STEPS - fill;
        let segment = |color: Color, weight: u32| {
            Expanded::new(
                SizedBox::new()
                    .height(self.thickness)
                    .background(color)
                    .rounded(self.radius),
            )
            .flex(weight)
        };
        let row = Row::new()
            .child(segment(self.progress_color, fill))
            .child(segment(self.track_color, rest))
            .build();
        let row = if self.padding > 0 {
            row.padding(self.padding)
        } else {
            row
        };
        row.semantics(progress_semantics(Some(self.value), self.semantics_label))
    }
}

/// Percent value, or none while indeterminate.
fn progress_semantics(value: Option<f32>, label: Option<String>) -> SemanticsDesc {
    let mut desc = SemanticsDesc::new(AccessibilityRole::ProgressBar);
    if let Some(value) = value {
        let percent = f64::from((value * 100.0).round());
        desc = desc
            .value(SemanticsValue::Number(percent))
            .range(0.0, 100.0);
    }
    match label {
        Some(label) => desc.label(label),
        None => desc,
    }
}

impl Widget for LinearProgressIndicator {
    fn build(self) -> View {
        LinearProgressIndicator::build(self)
    }
}

/// Circular determinate/indeterminate progress (M07.4):
/// a ring arc painted through the shared vector pipeline.
/// Determinate arcs sweep from the top by the normalized
/// value; indeterminate arcs rotate continuously (context
/// builds drive them through the animation infrastructure,
/// reduced-motion hosts get a static arc by claiming no
/// controller). Pure builds of the indeterminate form
/// render one static arc.
pub struct CircularProgress {
    value: Option<f32>,
    key: Option<WidgetKey>,
    size: usize,
    thickness: f32,
    track_color: Color,
    progress_color: Color,
    semantics_label: Option<String>,
}

impl CircularProgress {
    pub fn determinate(value: f32) -> Self {
        Self {
            value: Some(LinearProgressIndicator::normalized(value)),
            key: None,
            size: 40,
            thickness: 4.0,
            track_color: Color(220, 220, 220),
            progress_color: Color(30, 100, 220),
            semantics_label: None,
        }
    }

    pub fn indeterminate(key: WidgetKey) -> Self {
        Self {
            value: None,
            key: Some(key),
            size: 40,
            thickness: 4.0,
            track_color: Color(220, 220, 220),
            progress_color: Color(30, 100, 220),
            semantics_label: None,
        }
    }

    pub fn size(mut self, pixels: usize) -> Self {
        self.size = pixels.max(4);
        self
    }

    /// Accessible name of what is progressing ("Upload").
    pub fn semantics_label(mut self, label: impl Into<String>) -> Self {
        self.semantics_label = Some(label.into());
        self
    }

    /// Ring thickness in logical px (at least 1).
    pub fn thickness(mut self, pixels: f32) -> Self {
        if pixels.is_finite() && pixels > 0.0 {
            self.thickness = pixels;
        }
        self
    }

    pub fn track_color(mut self, color: Color) -> Self {
        self.track_color = color;
        self
    }

    pub fn progress_color(mut self, color: Color) -> Self {
        self.progress_color = color;
        self
    }

    fn paint_view(&self, start_deg: f32, sweep_deg: f32) -> View {
        super::Custom::from_paint(CirclePaint {
            size: self.size,
            thickness: self.thickness,
            track_color: self.track_color,
            progress_color: self.progress_color,
            start_deg,
            sweep_deg,
        })
        .build()
        .semantics(progress_semantics(self.value, self.semantics_label.clone()))
    }

    pub fn build(self) -> View {
        match self.value {
            Some(value) => self.paint_view(-90.0, value * 360.0),
            // Pure build: one static arc (context builds animate).
            None => self.paint_view(-90.0, 270.0),
        }
    }

    pub fn build_with_context(self, ctx: &mut BuildContext) -> View {
        if let Some(value) = self.value {
            return self.paint_view(-90.0, value * 360.0);
        }
        let key = self.key.clone().expect("indeterminate has a key");
        if ctx.reduced_motion() {
            return self.paint_view(-90.0, 270.0);
        }
        let anim_key = WidgetKey::new(key.scope().to_string(), format!("{}#circular", key.name()));
        let spec =
            AnimationSpec::repeating(Duration::from_millis(1200), Curve::Linear, Repeat::Loop);
        let controller = ctx.animation(&anim_key, spec);
        controller.play_if_new();
        let rotation = spec.curve.transform(controller.progress()) * 360.0 - 90.0;
        self.paint_view(rotation, 270.0)
    }
}

impl Widget for CircularProgress {
    fn build(self) -> View {
        CircularProgress::build(self)
    }

    fn build_with_context(self, ctx: &mut BuildContext) -> View {
        CircularProgress::build_with_context(self, ctx)
    }
}

struct CirclePaint {
    size: usize,
    thickness: f32,
    track_color: Color,
    progress_color: Color,
    start_deg: f32,
    sweep_deg: f32,
}

impl CirclePaint {
    fn stroke(&self, color: Color) -> Paint {
        let mut paint = Paint::solid(color);
        paint.style = crate::PaintStyle::Stroke;
        paint.stroke_width = self.thickness;
        paint.cap = crate::StrokeCap::Round;
        paint.join = crate::StrokeJoin::Round;
        paint
    }

    fn arc(&self, center: Point, radius: f32, start_deg: f32, sweep_deg: f32) -> Path {
        let steps = ((sweep_deg.abs() / 6.0).ceil() as usize).max(1);
        let mut path = Path::new();
        for i in 0..=steps {
            let angle = (start_deg + sweep_deg * i as f32 / steps as f32).to_radians();
            let point = Point::new(
                center.x + radius * angle.cos(),
                center.y + radius * angle.sin(),
            );
            if i == 0 {
                path.move_to(point);
            } else {
                path.line_to(point);
            }
        }
        path
    }
}

impl CustomPaint for CirclePaint {
    fn measure(&self) -> (usize, usize) {
        (self.size, self.size)
    }

    fn paint(&self, canvas: &mut dyn PaintSink) {
        let size = self.size as f32;
        let center = Point::new(size / 2.0, size / 2.0);
        let radius = ((size - self.thickness) / 2.0).max(0.0);
        canvas.draw_path(
            &self.arc(center, radius, 0.0, 360.0),
            &self.stroke(self.track_color),
        );
        if self.sweep_deg > 0.0 {
            canvas.draw_path(
                &self.arc(center, radius, self.start_deg, self.sweep_deg),
                &self.stroke(self.progress_color),
            );
        }
    }

    fn fingerprint(&self) -> Option<u64> {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |value: u64| {
            hash ^= value;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        };
        mix(self.size as u64);
        mix(u64::from(self.thickness.to_bits()));
        mix(u64::from(self.start_deg.to_bits()));
        mix(u64::from(self.sweep_deg.to_bits()));
        for Color(r, g, b) in [self.track_color, self.progress_color] {
            mix(u64::from(r));
            mix(u64::from(g));
            mix(u64::from(b));
        }
        Some(hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::{DiagnosticsInfo, StateStore};

    fn finish_with(ctx: BuildContext, view: &View) -> usize {
        ctx.finish(view)
            .expect("build finishes")
            .animation_handles
            .len()
    }

    #[test]
    fn determinate_claims_no_animation() {
        let mut store = StateStore::default();
        let ctx = BuildContext::new(&mut store);
        let view = CircularProgress::determinate(0.5).build();
        assert_eq!(finish_with(ctx, &view), 0);
    }

    #[test]
    fn indeterminate_reduced_motion_claims_no_animation() {
        let mut store = StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        let diagnostics = DiagnosticsInfo {
            reduced_motion: true,
            ..DiagnosticsInfo::default()
        };
        ctx.set_diagnostics(diagnostics);
        let view = CircularProgress::indeterminate(WidgetKey::new("test", "spin"))
            .build_with_context(&mut ctx);
        assert_eq!(finish_with(ctx, &view), 0);
    }

    #[test]
    fn circle_fingerprint_tracks_geometry_and_colors() {
        let make = |thickness, track_color, progress_color, start_deg, sweep_deg| CirclePaint {
            size: 32,
            thickness,
            track_color,
            progress_color,
            start_deg,
            sweep_deg,
        };
        let base = make(4.0, Color(1, 2, 3), Color(4, 5, 6), -90.0, 180.0);
        let same = make(4.0, Color(1, 2, 3), Color(4, 5, 6), -90.0, 180.0);
        assert_eq!(base.fingerprint(), same.fingerprint());
        assert!(base.fingerprint().is_some());

        for other in [
            make(5.0, Color(1, 2, 3), Color(4, 5, 6), -90.0, 180.0),
            make(4.0, Color(1, 2, 4), Color(4, 5, 6), -90.0, 180.0),
            make(4.0, Color(1, 2, 3), Color(4, 5, 7), -90.0, 180.0),
            make(4.0, Color(1, 2, 3), Color(4, 5, 6), -45.0, 180.0),
            make(4.0, Color(1, 2, 3), Color(4, 5, 6), -90.0, 90.0),
        ] {
            assert_ne!(base.fingerprint(), other.fingerprint());
        }
    }

    #[test]
    fn indeterminate_claims_one_controller() {
        let mut store = StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        let view = CircularProgress::indeterminate(WidgetKey::new("test", "spin"))
            .build_with_context(&mut ctx);
        assert_eq!(finish_with(ctx, &view), 1);
    }
}
