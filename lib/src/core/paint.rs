//! Visual paint properties and the recording sink contract.
//!
//! `Paint`/`Brush` describe *how* geometry is filled or
//! stroked, independent of widgets. Everything exposed here is
//! implemented by the CPU backend: solid/linear/multi-stop and
//! radial brushes, fill/stroke with caps/joins/miter limit,
//! opacity, fill rule and blend mode, plus the layer/effect
//! surface of `super::effects` (layer options, filters, masks)
//! reached through the `PaintSink` layer methods below.
//!
//! Opacity blends over the current RGB surface with the same
//! coverage mixing the text/image paths already use; the
//! surface is deliberately not migrated to RGBA (see the phase
//! report): alpha lives in the paint, per draw.

use crate::Color;
use crate::core::color::{BlendMode, Premultiplied};

use super::effects::{LayerOptions, OpacityMask};
use super::vector::{Path, Point, Rect, Vector};

/// Interpolates gradient stops in premultiplied space at
/// parameter `t` (clamped), returning a premultiplied color.
fn interpolate_stops(stops: &[GradientStop], t: f32) -> Premultiplied {
    if stops.is_empty() {
        return Premultiplied::TRANSPARENT;
    }
    let t = t.clamp(0.0, 1.0);
    let premultiply = |stop: &GradientStop| {
        Premultiplied::from_color_a(crate::core::ColorA {
            r: stop.color.0,
            g: stop.color.1,
            b: stop.color.2,
            a: stop.alpha,
        })
    };
    if t <= stops[0].position || stops.len() == 1 {
        return premultiply(&stops[0]);
    }
    if t >= stops[stops.len() - 1].position {
        return premultiply(stops.last().unwrap());
    }
    for window in stops.windows(2) {
        let (a, b) = (&window[0], &window[1]);
        if t >= a.position && t <= b.position {
            let span = b.position - a.position;
            let local = if span > 0.0 {
                (t - a.position) / span
            } else {
                0.0
            };
            let (pa, pb) = (premultiply(a), premultiply(b));
            let lerp = |x: u8, y: u8| {
                (f32::from(x) + (f32::from(y) - f32::from(x)) * local)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            return Premultiplied::new(
                lerp(pa.r, pb.r),
                lerp(pa.g, pb.g),
                lerp(pa.b, pb.b),
                lerp(pa.a, pb.a),
            );
        }
    }
    premultiply(stops.last().unwrap())
}

/// How a path's interior is decided for filling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FillRule {
    /// Non-zero winding number (the classic default).
    #[default]
    NonZero,
    /// Odd-even crossing parity (holes punch through overlaps).
    EvenOdd,
}

/// Stroke cap style at open path ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StrokeCap {
    /// Flat end at the endpoint (no extension).
    #[default]
    Butt,
    /// Semicircle ending past the endpoint.
    Round,
    /// Flat end extended by half the stroke width.
    Square,
}

/// Stroke join style at interior vertices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StrokeJoin {
    /// Sharp outer miter point, beveling past the miter limit.
    #[default]
    Miter,
    /// Rounded outer arc.
    Round,
    /// Straight chord across the outer corner.
    Bevel,
}

/// Coordinate space in which a stroke outline is built
/// (KMF.3, MAT-04).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StrokeSpace {
    /// Historical compatibility semantics (default): the
    /// outline is built in device space with the scalar
    /// width `w * density * sqrt(|det(transform)|)`, so
    /// anisotropic transforms thicken/thin every direction
    /// by the same average factor.
    #[default]
    Device,
    /// Local-space geometric semantics: the outline is
    /// built in local coordinates at the authored width
    /// (caps/joins included) and then mapped through the
    /// full affine transform, so a vertical segment under
    /// `diag(4, 1)` is 4x thicker than a horizontal one,
    /// round caps become ellipses, and reflections/shears
    /// apply to the whole outline. Singular or non-finite
    /// transforms produce no outline.
    Local,
}

/// One stop of a multi-stop or radial gradient: `position` in
/// `0..=1` along the gradient axis (sorted ascending by the
/// `Brush` constructors), with its own alpha.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientStop {
    pub position: f32,
    pub color: Color,
    pub alpha: u8,
}

impl GradientStop {
    pub const fn new(position: f32, color: Color) -> Self {
        Self {
            position,
            color,
            alpha: 255,
        }
    }

    pub const fn with_alpha(position: f32, color: Color, alpha: u8) -> Self {
        Self {
            position,
            color,
            alpha,
        }
    }

    pub fn is_finite(self) -> bool {
        self.position.is_finite()
    }
}

/// Whether a paint fills the interior or strokes the outline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaintStyle {
    #[default]
    Fill,
    Stroke,
}

/// Color source for a paint.
#[derive(Clone, Debug, PartialEq)]
pub enum Brush {
    /// Flat color.
    Solid(Color),
    /// Linear gradient between two logical points; `t` is the
    /// projected position along `from → to`, clamped to 0..1.
    /// (Vertical gradients from the existing modifiers are the
    /// special case from=(x, top), to=(x, bottom).)
    LinearGradient {
        from: Point,
        to: Point,
        top: Color,
        bottom: Color,
    },
    /// Multi-stop linear gradient along the `from → to` axis.
    /// Stops interpolate in premultiplied space (see
    /// `Paint::sample`); use the constructor to sort/clamp them.
    LinearGradientMulti {
        from: Point,
        to: Point,
        stops: Vec<GradientStop>,
    },
    /// Radial gradient around `center`, reaching the last stop
    /// at `radius` (logical pixels; beyond it clamps).
    RadialGradient {
        center: Point,
        radius: f32,
        stops: Vec<GradientStop>,
    },
}

impl Brush {
    fn sorted_stops(mut stops: Vec<GradientStop>) -> Vec<GradientStop> {
        for stop in &mut stops {
            if !stop.position.is_finite() {
                stop.position = 0.0;
            }
            stop.position = stop.position.clamp(0.0, 1.0);
        }
        stops.sort_by(|a, b| a.position.total_cmp(&b.position));
        stops
    }

    /// Multi-stop linear gradient (stops sorted/clamped).
    pub fn linear_multi(from: Point, to: Point, stops: Vec<GradientStop>) -> Self {
        Self::LinearGradientMulti {
            from,
            to,
            stops: Self::sorted_stops(stops),
        }
    }

    /// Radial gradient (stops sorted/clamped).
    pub fn radial(center: Point, radius: f32, stops: Vec<GradientStop>) -> Self {
        Self::RadialGradient {
            center,
            radius,
            stops: Self::sorted_stops(stops),
        }
    }
}

/// Style bundle for one draw operation.
#[derive(Clone, Debug, PartialEq)]
pub struct Paint {
    pub brush: Brush,
    pub style: PaintStyle,
    /// Stroke width in local logical pixels (ignored when
    /// filling). Interpretation follows `stroke_space`:
    /// `Device` scales it by density and the transform's
    /// average linear scale; `Local` is the authored width
    /// of the local-space outline.
    pub stroke_width: f32,
    /// Coordinate space for stroke outline construction
    /// (see `StrokeSpace`); `Device` by default.
    pub stroke_space: StrokeSpace,
    /// Global opacity multiplier, 0 (invisible) .. 255 (opaque).
    pub opacity: u8,
    pub fill_rule: FillRule,
    /// Open-end treatment for strokes.
    pub cap: StrokeCap,
    /// Interior-vertex treatment for strokes.
    pub join: StrokeJoin,
    /// Miter length limit (ratio over half-width; below 1 acts
    /// as 1). Ignored unless `join` is `Miter`.
    pub miter_limit: f32,
    /// How this paint blends with the destination (premultiplied
    /// space). `SourceOver` (default) preserves Phase-03 behavior.
    pub blend_mode: BlendMode,
}

impl Default for Paint {
    fn default() -> Self {
        Self {
            brush: Brush::Solid(Color(0, 0, 0)),
            style: PaintStyle::Fill,
            stroke_width: 1.0,
            stroke_space: StrokeSpace::Device,
            opacity: 255,
            fill_rule: FillRule::NonZero,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            miter_limit: 4.0,
            blend_mode: BlendMode::SourceOver,
        }
    }
}

impl Premultiplied {
    fn to_color_a_tuple(self) -> (Color, u8) {
        let straight = self.to_color_a();
        (straight.rgb(), straight.a)
    }
}

impl Paint {
    /// Solid-fill paint.
    pub fn solid(color: Color) -> Self {
        Self {
            brush: Brush::Solid(color),
            ..Self::default()
        }
    }

    /// Solid-stroke paint with the given logical width.
    pub fn stroke(color: Color, width: f32) -> Self {
        Self {
            brush: Brush::Solid(color),
            style: PaintStyle::Stroke,
            stroke_width: width,
            ..Self::default()
        }
    }

    pub fn with_opacity(mut self, opacity: u8) -> Self {
        self.opacity = opacity;
        self
    }

    pub fn with_fill_rule(mut self, fill_rule: FillRule) -> Self {
        self.fill_rule = fill_rule;
        self
    }

    pub fn with_cap(mut self, cap: StrokeCap) -> Self {
        self.cap = cap;
        self
    }

    pub fn with_join(mut self, join: StrokeJoin) -> Self {
        self.join = join;
        self
    }

    pub fn with_miter_limit(mut self, limit: f32) -> Self {
        self.miter_limit = limit;
        self
    }

    /// Selects the stroke coordinate space (see
    /// `StrokeSpace`); `Device` is the historical default.
    pub fn with_stroke_space(mut self, space: StrokeSpace) -> Self {
        self.stroke_space = space;
        self
    }

    pub fn with_blend_mode(mut self, blend_mode: BlendMode) -> Self {
        self.blend_mode = blend_mode;
        self
    }

    /// Brush alpha at a logical point (0..255) without paying
    /// for the RGB unpremultiply — the opacity-mask fast path.
    pub fn sample_alpha(&self, point: Point) -> u8 {
        match &self.brush {
            Brush::Solid(_) | Brush::LinearGradient { .. } => 255,
            Brush::LinearGradientMulti { stops, .. } => {
                interpolate_stops(stops, self.gradient_t(point)).a
            }
            Brush::RadialGradient {
                center,
                radius,
                stops,
            } => {
                let t = if *radius > 0.0 && radius.is_finite() {
                    point.distance_to(*center) / *radius
                } else {
                    0.0
                };
                interpolate_stops(stops, t).a
            }
        }
    }

    /// Brush color at gradient parameter `t` (clamped 0..1);
    /// solid brushes ignore `t`. Multi-stop/radial brushes
    /// interpolate premultiplied stops and return the
    /// unpremultiplied RGB (use `sample` for the alpha too).
    pub fn color_at(&self, t: f32) -> Color {
        match &self.brush {
            Brush::Solid(color) => *color,
            Brush::LinearGradient { top, bottom, .. } => {
                (*top).mix(*bottom, (t.clamp(0.0, 1.0) * 255.0) as u8)
            }
            Brush::LinearGradientMulti { stops, .. } | Brush::RadialGradient { stops, .. } => {
                interpolate_stops(stops, t).to_color_a().rgb()
            }
        }
    }

    /// Samples the brush at a logical point: `(color, alpha)`
    /// with alpha 0..255 (before paint opacity and geometric
    /// coverage, which the rasterizer applies separately —
    /// each factor exactly once).
    pub fn sample(&self, point: Point) -> (Color, u8) {
        match &self.brush {
            Brush::Solid(color) => (*color, 255),
            Brush::LinearGradient { .. } => (self.color_at(self.gradient_t(point)), 255),
            Brush::LinearGradientMulti { stops, .. } => {
                interpolate_stops(stops, self.gradient_t(point)).to_color_a_tuple()
            }
            Brush::RadialGradient {
                center,
                radius,
                stops,
            } => {
                let t = if *radius > 0.0 && radius.is_finite() {
                    point.distance_to(*center) / *radius
                } else {
                    0.0
                };
                interpolate_stops(stops, t).to_color_a_tuple()
            }
        }
    }

    /// Gradient parameter for a logical point, or 0 for solid
    /// brushes / degenerate axes.
    pub fn gradient_t(&self, point: Point) -> f32 {
        if let Brush::LinearGradient { from, to, .. }
        | Brush::LinearGradientMulti { from, to, .. } = &self.brush
        {
            let (from, to) = (*from, *to);
            let axis = to - from;
            let len2 = axis.length_squared();
            if len2 > 0.0 && len2.is_finite() {
                let rel = Vector::new(point.x - from.x, point.y - from.y);
                rel.dot(axis) / len2
            } else {
                0.0
            }
        } else {
            0.0
        }
    }

    /// Local point where the gradient parameter is 0 (the
    /// linear `from` endpoint or the radial center; the
    /// origin for solids). Singular-transform sampling
    /// falls back here so CPU and GPU agree on t = 0
    /// (KMF.10A §12).
    pub fn gradient_origin(&self) -> Point {
        match &self.brush {
            Brush::LinearGradient { from, .. } | Brush::LinearGradientMulti { from, .. } => *from,
            Brush::RadialGradient { center, .. } => *center,
            Brush::Solid(_) => Point::ZERO,
        }
    }

    /// True when every geometric parameter is finite and the
    /// stroke width is non-negative.
    pub fn is_finite(&self) -> bool {
        let brush_ok = match &self.brush {
            Brush::Solid(_) => true,
            Brush::LinearGradient { from, to, .. } => from.is_finite() && to.is_finite(),
            Brush::LinearGradientMulti { from, to, stops } => {
                from.is_finite()
                    && to.is_finite()
                    && !stops.is_empty()
                    && stops.iter().all(|s| s.is_finite())
            }
            Brush::RadialGradient {
                center,
                radius,
                stops,
            } => {
                center.is_finite()
                    && radius.is_finite()
                    && *radius >= 0.0
                    && !stops.is_empty()
                    && stops.iter().all(|s| s.is_finite())
            }
        };
        brush_ok
            && self.stroke_width.is_finite()
            && self.stroke_width >= 0.0
            && self.miter_limit.is_finite()
            && self.miter_limit >= 0.0
    }
}

/// Recording sink for vector drawing: the operations a
/// `CustomPaint` (or the engine `Canvas`) can emit. The engine
/// implements it over a `DisplayList`; coordinates are logical
/// pixels, transforms are the sink's current state, and
/// `save`/`restore` snapshot transform + clip depth.
pub trait PaintSink {
    /// Authoritative resolved local bounds of the custom-paint
    /// content area in logical pixels, origin at the content
    /// top-left (M06.2, LAY-15): the arranged size the
    /// compositor resolved for this node, minus its padding.
    /// Painters must consume this instead of re-deriving size
    /// from viewport information. Default: empty rect for
    /// sinks without a resolved area (headless recording).
    fn local_bounds(&self) -> Rect {
        Rect::new(0.0, 0.0, 0.0, 0.0)
    }

    fn draw_rect(&mut self, rect: Rect, paint: &Paint);

    /// Draws a text run with its top-left at `at` (logical
    /// coordinates in the current transform space). The
    /// backend shapes it with the shared typography engine.
    /// Default: no-op for sinks without text support.
    fn draw_text(
        &mut self,
        _text: &str,
        _at: Point,
        _style: &crate::typography::TextStyle,
        _family: &crate::typography::FontFamily,
        _color: Color,
    ) {
    }
    fn draw_rounded_rect(&mut self, rect: Rect, radius: f32, paint: &Paint);
    fn draw_circle(&mut self, center: Point, radius: f32, paint: &Paint);
    fn draw_ellipse(&mut self, center: Point, rx: f32, ry: f32, paint: &Paint);
    fn draw_line(&mut self, from: Point, to: Point, paint: &Paint);
    fn draw_path(&mut self, path: &Path, paint: &Paint);
    fn save(&mut self);
    fn restore(&mut self);
    fn translate(&mut self, offset: Vector);
    fn scale(&mut self, sx: f32, sy: f32);
    /// Rotates by `radians` (positive = clockwise on screen,
    /// matching `Transform2D::from_rotation`).
    fn rotate(&mut self, radians: f32);
    fn clip_rect(&mut self, rect: Rect);

    /// Opens an offscreen layer (group opacity / filter / blend
    /// apply to the finished group, not per command). Bounds
    /// default to the current clip; prefer
    /// `save_layer_with_bounds` for small layers. Default: no-op
    /// (direct drawing) for sinks without layer support.
    fn save_layer(&mut self, _options: &LayerOptions) {}

    /// Opens a layer bounded to `bounds` (device logical space
    /// at this point of the recording, i.e. the current
    /// transform applies), expanded by the filter margin at
    /// execution so blur/shadows never clip themselves.
    fn save_layer_with_bounds(&mut self, _bounds: Rect, _options: &LayerOptions) {}

    /// Closes the innermost layer opened with `save_layer*`.
    /// Also discards clips pushed inside it (the backend
    /// truncates its clip stack to the layer's starting depth).
    fn restore_layer(&mut self) {}

    /// Pushes an opacity mask captured by the next `save_layer*`
    /// (and by layers opened while it is on the stack).
    fn push_opacity_mask(&mut self, _mask: &OpacityMask) {}

    /// Pops the innermost opacity mask.
    fn pop_opacity_mask(&mut self) {}

    /// Blurs the already-drawn content behind `rect` (logical,
    /// current transform applies) in place, with an opacity
    /// multiplier. Experimental: cost is proportional to the
    /// region plus its filter margin, never the whole frame
    /// unless the region is the whole frame.
    fn draw_backdrop_blur(&mut self, _rect: Rect, _sigma: f32, _opacity: u8) {}
}

/// A custom-painting content: how a widget that paints its own
/// vector graphics plugs into the `View` tree. `measure`
/// returns the logical size the layout should reserve;
/// `paint` records through the sink. Implemented by user
/// widgets and by the engine's Gallery demos alike.
pub trait CustomPaint: Send + Sync {
    fn measure(&self) -> (usize, usize);
    fn paint(&self, canvas: &mut dyn PaintSink);

    /// Optional deterministic fingerprint of every value that can
    /// affect `measure()` or `paint()`.
    ///
    /// Returning `Some` tells the frame compositor that this painter
    /// can participate in frame reuse and partial damage tracking:
    /// when the fingerprint is unchanged the painted frame can be
    /// reused (or only damaged regions repainted), and when it
    /// changes the frame key changes and the frame repaints. Painters
    /// whose output depends on mutable state not represented here
    /// must keep the conservative default `None`, which disables
    /// reuse for any tree containing them.
    fn fingerprint(&self) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paint_defaults_and_constructors() {
        let paint = Paint::default();
        assert_eq!(paint.style, PaintStyle::Fill);
        assert_eq!(paint.opacity, 255);
        assert_eq!(paint.fill_rule, FillRule::NonZero);
        assert!(paint.is_finite());

        let stroke = Paint::stroke(Color(9, 9, 9), 2.5).with_opacity(128);
        assert_eq!(stroke.style, PaintStyle::Stroke);
        assert_eq!(stroke.opacity, 128);
        assert!(stroke.is_finite());
        assert!(!Paint::stroke(Color(0, 0, 0), -1.0).is_finite());
        assert!(!Paint::stroke(Color(0, 0, 0), f32::NAN).is_finite());
    }

    #[test]
    fn gradient_color_and_parameter() {
        let paint = Paint {
            brush: Brush::LinearGradient {
                from: Point::new(0.0, 0.0),
                to: Point::new(100.0, 0.0),
                top: Color(0, 0, 0),
                bottom: Color(255, 255, 255),
            },
            ..Paint::default()
        };
        assert_eq!(paint.color_at(0.0), Color(0, 0, 0));
        assert_eq!(paint.color_at(1.0), Color(255, 255, 255));
        assert!(paint.gradient_t(Point::new(50.0, 99.0)) > 0.49);
        assert!(paint.gradient_t(Point::new(50.0, 99.0)) < 0.51);
        // Solid brushes ignore t; degenerate axes report 0.
        assert_eq!(Paint::solid(Color(7, 8, 9)).color_at(0.5), Color(7, 8, 9));
        let degenerate = Paint {
            brush: Brush::LinearGradient {
                from: Point::new(1.0, 1.0),
                to: Point::new(1.0, 1.0),
                top: Color(0, 0, 0),
                bottom: Color(255, 255, 255),
            },
            ..Paint::default()
        };
        assert_eq!(degenerate.gradient_t(Point::new(5.0, 5.0)), 0.0);
    }
}
