//! Vector geometry foundation: floating-point points, vectors,
//! sizes, rects, affine transforms and paths.
//!
//! These types sit in `core` (like `Color`) because both the
//! declarative view tree and the engine rasterizer need them;
//! the integer logical-pixel geometry used by layout
//! (`BoxConstraints`, alignments) lives in `geometry.rs` and is
//! untouched. Vector coordinates are logical pixels as `f32`;
//! the backend scales them to physical pixels (density) at
//! rasterization time, preserving subpixel positions.
//!
//! Validation policy: constructors store values verbatim
//! (including non-finite ones, so callers can inspect them with
//! `is_finite`); rasterization sanitizes defensively. Degenerate
//! geometry (zero/negative size, zero determinant) is reported,
//! never panicked on.

use std::ops::{Add, Mul, Sub};

/// A 2D point in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const ZERO: Point = Point { x: 0.0, y: 0.0 };

    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }

    /// Linear interpolation towards `other` (`t` clamped by caller).
    pub fn lerp(self, other: Point, t: f32) -> Point {
        Point {
            x: self.x + (other.x - self.x) * t,
            y: self.y + (other.y - self.y) * t,
        }
    }

    pub fn distance_to(self, other: Point) -> f32 {
        // hypot avoids intermediate overflow/underflow of
        // dx*dx + dy*dy (KMF.1/MAT-01).
        (other.x - self.x).hypot(other.y - self.y)
    }
}

impl Add<Vector> for Point {
    type Output = Point;

    fn add(self, rhs: Vector) -> Point {
        Point {
            x: self.x + rhs.x,
            y: self.y + rhs.y,
        }
    }
}

impl Sub for Point {
    type Output = Vector;

    fn sub(self, rhs: Point) -> Vector {
        Vector {
            x: self.x - rhs.x,
            y: self.y - rhs.y,
        }
    }
}

impl Sub<Vector> for Point {
    type Output = Point;

    fn sub(self, rhs: Vector) -> Point {
        Point {
            x: self.x - rhs.x,
            y: self.y - rhs.y,
        }
    }
}

/// A 2D displacement (also a direction when normalized).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vector {
    pub x: f32,
    pub y: f32,
}

impl Vector {
    pub const ZERO: Vector = Vector { x: 0.0, y: 0.0 };

    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }

    pub fn length_squared(self) -> f32 {
        self.x * self.x + self.y * self.y
    }

    /// Euclidean length via `hypot`: finite whenever the
    /// true magnitude is representable in f32 (no spurious
    /// overflow at 1e20 or underflow at 1e-30, MAT-01).
    pub fn length(self) -> f32 {
        self.x.hypot(self.y)
    }

    /// Unit vector in the same direction, or `None` for a
    /// zero/non-finite vector. Uses maximum-component
    /// scaling (m = max|x|,|y|; q = v/m; result q/|q|) so
    /// normalization succeeds whenever the *direction* is
    /// representable, even when the magnitude itself
    /// overflows f32 (KMF.1/MAT-01).
    pub fn normalized(self) -> Option<Vector> {
        if !self.is_finite() {
            return None;
        }
        let m = self.x.abs().max(self.y.abs());
        if m == 0.0 {
            return None;
        }
        let qx = self.x / m;
        let qy = self.y / m;
        let len = qx.hypot(qy);
        if !(len.is_finite() && len > 0.0) {
            return None;
        }
        Some(Vector {
            x: qx / len,
            y: qy / len,
        })
    }

    pub fn dot(self, other: Vector) -> f32 {
        self.x * other.x + self.y * other.y
    }

    /// Component-wise linear interpolation (`t` not
    /// clamped; extrapolation follows the same formula).
    pub fn lerp(self, other: Vector, t: f32) -> Vector {
        Vector {
            x: self.x + (other.x - self.x) * t,
            y: self.y + (other.y - self.y) * t,
        }
    }

    /// Z component of the 3D cross product (signed area scale).
    pub fn cross(self, other: Vector) -> f32 {
        self.x * other.y - self.y * other.x
    }
}

impl Add for Vector {
    type Output = Vector;

    fn add(self, rhs: Vector) -> Vector {
        Vector {
            x: self.x + rhs.x,
            y: self.y + rhs.y,
        }
    }
}

impl Sub for Vector {
    type Output = Vector;

    fn sub(self, rhs: Vector) -> Vector {
        Vector {
            x: self.x - rhs.x,
            y: self.y - rhs.y,
        }
    }
}

impl Mul<f32> for Vector {
    type Output = Vector;

    fn mul(self, rhs: f32) -> Vector {
        Vector {
            x: self.x * rhs,
            y: self.y * rhs,
        }
    }
}

/// A 2D size in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

impl Size {
    pub const ZERO: Size = Size {
        width: 0.0,
        height: 0.0,
    };

    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }

    pub fn is_finite(self) -> bool {
        self.width.is_finite() && self.height.is_finite()
    }

    /// Zero or negative extent on either axis (or non-finite).
    pub fn is_degenerate(self) -> bool {
        !self.is_finite() || self.width <= 0.0 || self.height <= 0.0
    }

    pub fn area(self) -> f32 {
        self.width * self.height
    }
}

/// An axis-aligned rectangle in logical pixels, by origin and size.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Bounding box of a shape; same type as [`Rect`] (the name
/// documents intent at call sites, e.g. `Path::bounds`).
pub type Bounds = Rect;

impl Rect {
    /// The empty rect used as union identity.
    pub const EMPTY: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    };

    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Normalized rect spanning two opposite corners.
    pub fn from_corners(a: Point, b: Point) -> Self {
        Self {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
            width: (a.x - b.x).abs(),
            height: (a.y - b.y).abs(),
        }
    }

    pub fn left(self) -> f32 {
        self.x
    }

    pub fn top(self) -> f32 {
        self.y
    }

    pub fn right(self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    pub fn center(self) -> Point {
        Point {
            x: self.x + self.width / 2.0,
            y: self.y + self.height / 2.0,
        }
    }

    pub fn size(self) -> Size {
        Size {
            width: self.width,
            height: self.height,
        }
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
    }

    /// Zero/negative extent on either axis (or non-finite).
    pub fn is_degenerate(self) -> bool {
        !self.is_finite() || self.width <= 0.0 || self.height <= 0.0
    }

    pub fn contains(self, point: Point) -> bool {
        point.x >= self.left()
            && point.x < self.right()
            && point.y >= self.top()
            && point.y < self.bottom()
    }

    pub fn intersects(self, other: Rect) -> bool {
        self.left() < other.right()
            && other.left() < self.right()
            && self.top() < other.bottom()
            && other.top() < self.bottom()
    }

    /// Overlap of both rects, or `None` when disjoint/degenerate.
    pub fn intersection(self, other: Rect) -> Option<Rect> {
        if self.is_degenerate() || other.is_degenerate() {
            return None;
        }
        let x = self.left().max(other.left());
        let y = self.top().max(other.top());
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right > x && bottom > y {
            Some(Rect {
                x,
                y,
                width: right - x,
                height: bottom - y,
            })
        } else {
            None
        }
    }

    /// Smallest rect containing both (bounds union). `EMPTY` is
    /// the identity on either side.
    pub fn union(self, other: Rect) -> Rect {
        if self == Rect::EMPTY {
            return other;
        }
        if other == Rect::EMPTY {
            return self;
        }
        Rect::from_corners(
            Point {
                x: self.left().min(other.left()),
                y: self.top().min(other.top()),
            },
            Point {
                x: self.right().max(other.right()),
                y: self.bottom().max(other.bottom()),
            },
        )
    }

    /// Grows every side by `amount` (negative shrinks, possibly
    /// degenerating the result).
    pub fn expanded(self, amount: f32) -> Rect {
        Rect {
            x: self.x - amount,
            y: self.y - amount,
            width: self.width + amount * 2.0,
            height: self.height + amount * 2.0,
        }
    }
}

/// Affine 2D transform, stored row-major:
/// `x' = a*x + c*y + e`, `y' = b*x + d*y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform2D {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Default for Transform2D {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform2D {
    pub const IDENTITY: Transform2D = Transform2D {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    pub const fn new(a: f32, b: f32, c: f32, d: f32, e: f32, f: f32) -> Self {
        Self { a, b, c, d, e, f }
    }

    pub fn from_translation(tx: f32, ty: f32) -> Self {
        Self {
            e: tx,
            f: ty,
            ..Self::IDENTITY
        }
    }

    pub fn from_scale(sx: f32, sy: f32) -> Self {
        Self {
            a: sx,
            d: sy,
            ..Self::IDENTITY
        }
    }

    /// Rotation by `radians`. With the y-down screen axis a
    /// positive angle rotates clockwise on screen.
    pub fn from_rotation(radians: f32) -> Self {
        let (sin, cos) = radians.sin_cos();
        Self {
            a: cos,
            b: sin,
            c: -sin,
            d: cos,
            e: 0.0,
            f: 0.0,
        }
    }

    /// Skew: `x' = x + kx*y`, `y' = ky*x + y`.
    pub fn from_skew(kx: f32, ky: f32) -> Self {
        Self {
            a: 1.0,
            b: ky,
            c: kx,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        }
    }

    /// Composition `self ∘ other`: points are transformed by
    /// `other` first, then by `self`.
    pub fn concat(self, other: Transform2D) -> Transform2D {
        Transform2D {
            a: self.a * other.a + self.c * other.b,
            b: self.b * other.a + self.d * other.b,
            c: self.a * other.c + self.c * other.d,
            d: self.b * other.c + self.d * other.d,
            e: self.a * other.e + self.c * other.f + self.e,
            f: self.b * other.e + self.d * other.f + self.f,
        }
    }

    /// Composition alias: `self.then(other) == self.concat(other)`.
    pub fn then(self, other: Transform2D) -> Transform2D {
        self.concat(other)
    }

    pub fn determinant(self) -> f32 {
        self.a * self.d - self.b * self.c
    }

    /// Inverse transform, or `None` when singular,
    /// non-finite, or when any inverse component is not
    /// representable in f32.
    ///
    /// Determinant, reciprocal, coefficients and inverse
    /// translation are computed in f64 intermediates
    /// (KMF.1/MAT-02): uniform scales like 1e20 or 1e-25
    /// invert correctly even though their f32 determinant
    /// over/underflows. No arbitrary determinant threshold
    /// is applied — near-singular matrices invert whenever
    /// the result is representable; precision loss from
    /// f32 storage of the *input* remains (documented).
    #[inline]
    pub fn inverse(self) -> Option<Transform2D> {
        if !self.is_finite() {
            return None;
        }
        // Fast path (ordinary ranges): the historical f32
        // computation, taken only when every intermediate is
        // normal-finite — bit-identical to pre-KMF.1 results
        // there. Extremes fall through to the f64 path below.
        let det32 = self.determinant();
        if det32.is_finite() && det32.abs() >= f32::MIN_POSITIVE {
            let inv = 1.0 / det32;
            if inv.is_finite() {
                let (a, b, c, d) = (self.d * inv, -self.b * inv, -self.c * inv, self.a * inv);
                let e = -(a * self.e + c * self.f);
                let f = -(b * self.e + d * self.f);
                if a.is_finite()
                    && b.is_finite()
                    && c.is_finite()
                    && d.is_finite()
                    && e.is_finite()
                    && f.is_finite()
                {
                    return Some(Transform2D { a, b, c, d, e, f });
                }
            }
        }
        let (a, b, c, d, e, f) = (
            f64::from(self.a),
            f64::from(self.b),
            f64::from(self.c),
            f64::from(self.d),
            f64::from(self.e),
            f64::from(self.f),
        );
        let det = a * d - b * c;
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let inv = 1.0 / det;
        let (ia, ib, ic, id) = (d * inv, -b * inv, -c * inv, a * inv);
        let (ie, if_) = (-(ia * e + ic * f), -(ib * e + id * f));
        let narrow = |v: f64| -> Option<f32> {
            let v = v as f32;
            v.is_finite().then_some(v)
        };
        Some(Transform2D {
            a: narrow(ia)?,
            b: narrow(ib)?,
            c: narrow(ic)?,
            d: narrow(id)?,
            e: narrow(ie)?,
            f: narrow(if_)?,
        })
    }

    pub fn is_finite(self) -> bool {
        self.a.is_finite()
            && self.b.is_finite()
            && self.c.is_finite()
            && self.d.is_finite()
            && self.e.is_finite()
            && self.f.is_finite()
    }

    pub fn is_identity(self) -> bool {
        self == Self::IDENTITY
    }

    pub fn map_point(self, point: Point) -> Point {
        Point {
            x: self.a * point.x + self.c * point.y + self.e,
            y: self.b * point.x + self.d * point.y + self.f,
        }
    }

    /// Transforms a direction (linear part only, no translation).
    pub fn map_vector(self, vector: Vector) -> Vector {
        Vector {
            x: self.a * vector.x + self.c * vector.y,
            y: self.b * vector.x + self.d * vector.y,
        }
    }

    /// Bounds of the transformed rect (from its four corners).
    pub fn map_rect(self, rect: Rect) -> Rect {
        let corners = [
            Point {
                x: rect.x,
                y: rect.y,
            },
            Point {
                x: rect.right(),
                y: rect.y,
            },
            Point {
                x: rect.x,
                y: rect.bottom(),
            },
            Point {
                x: rect.right(),
                y: rect.bottom(),
            },
        ];
        let mapped = corners.map(|p| self.map_point(p));
        Rect::from_corners(mapped[0], mapped[3]).union(Rect::from_corners(mapped[1], mapped[2]))
    }

    /// Decomposes into translation, rotation, X-skew and
    /// scale (`T·R·SkewX·S`), or `None` when singular or
    /// non-finite. Policy: a negative determinant (mirror)
    /// is carried entirely by `scale.x`; shear beyond an
    /// X-skew cannot occur in 2D affine maps, so recompose
    /// is exact up to float error for every nonsingular
    /// finite input (round-trip tested).
    pub fn decompose(self) -> Option<Decomposed2D> {
        if !self.is_finite() {
            return None;
        }
        let det = self.determinant();
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let mut scale_x = (self.a * self.a + self.b * self.b).sqrt();
        if scale_x == 0.0 || !scale_x.is_finite() {
            return None;
        }
        if det < 0.0 {
            scale_x = -scale_x;
        }
        let (cos, sin) = (self.a / scale_x, self.b / scale_x);
        let scale_y = det / scale_x;
        if scale_y == 0.0 || !scale_y.is_finite() {
            return None;
        }
        let skew_x = (self.c * cos + self.d * sin) / scale_y;
        if !skew_x.is_finite() {
            return None;
        }
        Some(Decomposed2D {
            translation: Point::new(self.e, self.f),
            rotation: sin.atan2(cos),
            scale: Point::new(scale_x, scale_y),
            skew_x,
        })
    }

    /// Rigid interpolation through decomposition (angle
    /// takes the shortest arc), preserving orthonormality
    /// mid-flight where component-wise lerp does not. When
    /// either endpoint is singular or non-finite, falls back
    /// to component-wise lerp (the historical behavior).
    /// `t` is not clamped (extrapolation follows the same
    /// formula).
    pub fn lerp(self, other: Transform2D, t: f32) -> Transform2D {
        match (self.decompose(), other.decompose()) {
            (Some(a), Some(b)) => a.lerp(b, t).recompose(),
            _ => Transform2D {
                a: self.a + (other.a - self.a) * t,
                b: self.b + (other.b - self.b) * t,
                c: self.c + (other.c - self.c) * t,
                d: self.d + (other.d - self.d) * t,
                e: self.e + (other.e - self.e) * t,
                f: self.f + (other.f - self.f) * t,
            },
        }
    }
}

/// Translation/rotation/skew/scale parts of a
/// [`Transform2D`] (see [`Transform2D::decompose`]).
/// `rotation` is in radians (y-down: positive rotates
/// clockwise on screen); `skew_x` is the `from_skew(k, 0)`
/// factor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decomposed2D {
    pub translation: Point,
    pub rotation: f32,
    pub scale: Point,
    pub skew_x: f32,
}

impl Decomposed2D {
    /// Rebuilds `T·R·SkewX·S`.
    pub fn recompose(self) -> Transform2D {
        Transform2D::from_translation(self.translation.x, self.translation.y)
            .concat(Transform2D::from_rotation(self.rotation))
            .concat(Transform2D::from_skew(self.skew_x, 0.0))
            .concat(Transform2D::from_scale(self.scale.x, self.scale.y))
    }

    /// Component interpolation; rotation takes the
    /// shortest arc (delta wrapped to `(-pi, pi]`).
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let mut delta = other.rotation - self.rotation;
        let two_pi = 2.0 * core::f32::consts::PI;
        while delta > core::f32::consts::PI {
            delta -= two_pi;
        }
        while delta <= -core::f32::consts::PI {
            delta += two_pi;
        }
        Self {
            translation: self.translation.lerp(other.translation, t),
            rotation: self.rotation + delta * t,
            scale: self.scale.lerp(other.scale, t),
            skew_x: self.skew_x + (other.skew_x - self.skew_x) * t,
        }
    }
}

/// One verb of a [`Path`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PathVerb {
    MoveTo(Point),
    LineTo(Point),
    QuadTo {
        control: Point,
        end: Point,
    },
    CubicTo {
        control1: Point,
        control2: Point,
        end: Point,
    },
    Close,
}

/// A vector path: ordered contours of lines and Bézier curves.
///
/// Storage is a flat verb list (reused across clears); open
/// contours are filled as if closed by the rasterizer, closed
/// ones by `close()`. Bounds are the control-point hull
/// (conservative superset, exact for lines/rects).
#[derive(Clone, Debug, Default)]
pub struct Path {
    verbs: Vec<PathVerb>,
    current: Option<Point>,
    contour_start: Option<Point>,
}

const KAPPA: f32 = 0.552_284_7;

/// Circular-arc approximation constant (4 cubic segments).
/// Module-private helper for arc segment endpoints.
fn arc_point(center: Point, rx: f32, ry: f32, angle: f32) -> Point {
    Point {
        x: center.x + rx * angle.cos(),
        y: center.y + ry * angle.sin(),
    }
}

impl Path {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.verbs.is_empty()
    }

    pub(crate) fn verbs(&self) -> &[PathVerb] {
        &self.verbs
    }

    /// Number of contours (MoveTo verbs).
    pub fn contours(&self) -> usize {
        self.verbs
            .iter()
            .filter(|v| matches!(v, PathVerb::MoveTo(_)))
            .count()
    }

    /// Drops all verbs, retaining capacity.
    pub fn clear(&mut self) {
        self.verbs.clear();
        self.current = None;
        self.contour_start = None;
    }

    /// True when every stored point is finite.
    pub fn is_finite(&self) -> bool {
        self.verbs.iter().all(|verb| match verb {
            PathVerb::MoveTo(p) | PathVerb::LineTo(p) => p.is_finite(),
            PathVerb::QuadTo { control, end } => control.is_finite() && end.is_finite(),
            PathVerb::CubicTo {
                control1,
                control2,
                end,
            } => control1.is_finite() && control2.is_finite() && end.is_finite(),
            PathVerb::Close => true,
        })
    }

    /// Conservative bounds (control hull). `Rect::EMPTY` when
    /// empty or when every point is non-finite.
    ///
    /// Accumulation is manual min/max over an `Option`
    /// (KMF.2/MAT-03): routing through `Rect::union` lost
    /// the origin whenever the first included point was
    /// `(0,0)`, because a degenerate rect there equals
    /// `Rect::EMPTY` (the union identity). Non-finite
    /// points are skipped (previously they poisoned or
    /// were silently ignored via `f32::min/max` NaN rules;
    /// skipping is the documented conservative choice).
    pub fn bounds(&self) -> Rect {
        let mut acc: Option<(f32, f32, f32, f32)> = None;
        let mut include = |point: Point| {
            if !point.is_finite() {
                return;
            }
            match &mut acc {
                None => acc = Some((point.x, point.y, point.x, point.y)),
                Some((x0, y0, x1, y1)) => {
                    *x0 = x0.min(point.x);
                    *y0 = y0.min(point.y);
                    *x1 = x1.max(point.x);
                    *y1 = y1.max(point.y);
                }
            }
        };
        for verb in &self.verbs {
            match verb {
                PathVerb::MoveTo(p) | PathVerb::LineTo(p) => include(*p),
                PathVerb::QuadTo { control, end } => {
                    include(*control);
                    include(*end);
                }
                PathVerb::CubicTo {
                    control1,
                    control2,
                    end,
                } => {
                    include(*control1);
                    include(*control2);
                    include(*end);
                }
                PathVerb::Close => {}
            }
        }
        match acc {
            None => Rect::EMPTY,
            Some((x0, y0, x1, y1)) => Rect::from_corners(Point::new(x0, y0), Point::new(x1, y1)),
        }
    }

    pub fn move_to(&mut self, point: Point) {
        self.verbs.push(PathVerb::MoveTo(point));
        self.current = Some(point);
        self.contour_start = Some(point);
    }

    pub fn line_to(&mut self, point: Point) {
        // Without a current point, a line starts a contour here.
        if self.current.is_none() {
            self.move_to(point);
            return;
        }
        self.verbs.push(PathVerb::LineTo(point));
        self.current = Some(point);
    }

    pub fn quad_to(&mut self, control: Point, end: Point) {
        if self.current.is_none() {
            self.move_to(control);
        }
        self.verbs.push(PathVerb::QuadTo { control, end });
        self.current = Some(end);
    }

    pub fn cubic_to(&mut self, control1: Point, control2: Point, end: Point) {
        if self.current.is_none() {
            self.move_to(control1);
        }
        self.verbs.push(PathVerb::CubicTo {
            control1,
            control2,
            end,
        });
        self.current = Some(end);
    }

    /// Closes the current contour back to its start point.
    pub fn close(&mut self) {
        if let (Some(current), Some(start)) = (self.current, self.contour_start) {
            if current != start {
                self.verbs.push(PathVerb::LineTo(start));
            }
            self.verbs.push(PathVerb::Close);
            self.current = Some(start);
        }
    }

    /// Adds an axis-aligned rectangle contour (closed).
    pub fn add_rect(&mut self, rect: Rect) {
        if rect.is_degenerate() {
            return;
        }
        let (x, y) = (rect.x, rect.y);
        let (right, bottom) = (rect.right(), rect.bottom());
        self.move_to(Point::new(x, y));
        self.line_to(Point::new(right, y));
        self.line_to(Point::new(right, bottom));
        self.line_to(Point::new(x, bottom));
        self.close();
    }

    /// Adds a rounded-rectangle contour (uniform corner radius,
    /// clamped to half the smaller side; radius ≤ 0 is a rect).
    pub fn add_rounded_rect(&mut self, rect: Rect, radius: f32) {
        if rect.is_degenerate() {
            return;
        }
        let r = radius.clamp(0.0, rect.width.min(rect.height) / 2.0);
        if r <= 0.0 {
            self.add_rect(rect);
            return;
        }
        let (x, y) = (rect.x, rect.y);
        let (right, bottom) = (rect.right(), rect.bottom());
        self.move_to(Point::new(x + r, y));
        self.line_to(Point::new(right - r, y));
        self.quad_to(Point::new(right, y), Point::new(right, y + r));
        self.line_to(Point::new(right, bottom - r));
        self.quad_to(Point::new(right, bottom), Point::new(right - r, bottom));
        self.line_to(Point::new(x + r, bottom));
        self.quad_to(Point::new(x, bottom), Point::new(x, bottom - r));
        self.line_to(Point::new(x, y + r));
        self.quad_to(Point::new(x, y), Point::new(x + r, y));
        self.close();
    }

    /// Adds a full ellipse contour (4 cubic segments).
    /// Non-positive or non-finite radii add nothing.
    pub fn add_ellipse(&mut self, center: Point, rx: f32, ry: f32) {
        if !center.is_finite() || !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0 {
            return;
        }
        let start = Point::new(center.x + rx, center.y);
        self.move_to(start);
        for quarter in 0..4 {
            let a0 = (quarter as f32) * core::f32::consts::FRAC_PI_2;
            let a1 = a0 + core::f32::consts::FRAC_PI_2;
            let p0 = arc_point(center, rx, ry, a0);
            let p3 = arc_point(center, rx, ry, a1);
            // Tangent direction at angle a is (-rx*sin, ry*cos).
            let t0 = Vector::new(-rx * a0.sin(), ry * a0.cos());
            let t1 = Vector::new(-rx * a1.sin(), ry * a1.cos());
            self.cubic_to(p0 + t0 * KAPPA, p3 - t1 * KAPPA, p3);
        }
        self.close();
    }

    /// Adds a full circle contour (ellipse with rx == ry).
    pub fn add_circle(&mut self, center: Point, radius: f32) {
        self.add_ellipse(center, radius, radius);
    }

    /// Appends an elliptical arc in center parameterization:
    /// from `start_angle` sweeping to `end_angle` in the
    /// positive (clockwise on screen, y-down) direction when
    /// `clockwise` is set, negative otherwise. The sweep is
    /// normalized to `(0, 2π]` / `[-2π, 0)`; congruent start
    /// and end angles therefore sweep a full turn. If there
    /// is no current point it starts there; if the current
    /// point differs from the arc start, a line connects to
    /// it. The arc is emitted as cubic segments of at most
    /// 90° each. Non-finite inputs or non-positive radii add
    /// nothing.
    pub fn arc_to(
        &mut self,
        center: Point,
        rx: f32,
        ry: f32,
        start_angle: f32,
        end_angle: f32,
        clockwise: bool,
    ) {
        if !center.is_finite()
            || !rx.is_finite()
            || !ry.is_finite()
            || !start_angle.is_finite()
            || !end_angle.is_finite()
            || rx <= 0.0
            || ry <= 0.0
        {
            return;
        }
        let two_pi = 2.0 * core::f32::consts::PI;
        let mut sweep = (end_angle - start_angle) % two_pi;
        if clockwise {
            if sweep <= 0.0 {
                sweep += two_pi;
            }
        } else if sweep >= 0.0 {
            sweep -= two_pi;
        }
        self.push_arc(center, rx, ry, 0.0, start_angle, sweep);
    }

    /// Appends an elliptical arc in SVG endpoint
    /// parameterization: the arc from the current point to
    /// `end` with radii `rx`/`ry`, X-axis rotation in radians
    /// (y-down), `large_arc` selecting the wider sweep and
    /// `sweep` the positive (clockwise) direction. Radii are
    /// scaled up when too small to reach `end` (per spec).
    /// A zero radius degenerates to a straight line; with no
    /// current point (or `end` equal to it) nothing is added
    /// beyond starting the contour at `end`.
    pub fn arc_to_point(
        &mut self,
        end: Point,
        rx: f32,
        ry: f32,
        x_axis_rotation: f32,
        large_arc: bool,
        sweep: bool,
    ) {
        if !end.is_finite() || !rx.is_finite() || !ry.is_finite() || !x_axis_rotation.is_finite() {
            return;
        }
        let Some(start) = self.current else {
            self.move_to(end);
            return;
        };
        if start == end {
            return;
        }
        if rx == 0.0 || ry == 0.0 {
            self.line_to(end);
            return;
        }
        let (rx, ry) = (rx.abs(), ry.abs());
        let (sin_phi, cos_phi) = x_axis_rotation.sin_cos();
        let dx = (start.x - end.x) / 2.0;
        let dy = (start.y - end.y) / 2.0;
        let x1p = cos_phi * dx + sin_phi * dy;
        let y1p = -sin_phi * dx + cos_phi * dy;
        let (mut rx, mut ry) = (rx, ry);
        let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
        if lambda > 1.0 {
            let scale = lambda.sqrt();
            rx *= scale;
            ry *= scale;
        }
        let numerator = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
        let denominator = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
        let coef =
            if large_arc == sweep { -1.0 } else { 1.0 } * (numerator / denominator).max(0.0).sqrt();
        let cxp = coef * rx * y1p / ry;
        let cyp = coef * -ry * x1p / rx;
        let center = Point::new(
            cos_phi * cxp - sin_phi * cyp + (start.x + end.x) / 2.0,
            sin_phi * cxp + cos_phi * cyp + (start.y + end.y) / 2.0,
        );
        let angle = |x: f32, y: f32| y.atan2(x);
        let ux = (x1p - cxp) / rx;
        let uy = (y1p - cyp) / ry;
        let vx = (-x1p - cxp) / rx;
        let vy = (-y1p - cyp) / ry;
        let theta1 = angle(ux, uy);
        let mut delta = angle(ux * vx + uy * vy, ux * vy - uy * vx);
        if !sweep && delta > 0.0 {
            delta -= 2.0 * core::f32::consts::PI;
        }
        if sweep && delta < 0.0 {
            delta += 2.0 * core::f32::consts::PI;
        }
        self.push_arc(center, rx, ry, x_axis_rotation, theta1, delta);
    }

    /// Emits arc segments (each at most 90°) as cubics,
    /// starting at the current point (or moving to the arc
    /// start). `delta` is signed: positive sweeps toward
    /// increasing angle (clockwise on screen, y-down).
    fn push_arc(&mut self, center: Point, rx: f32, ry: f32, phi: f32, start: f32, delta: f32) {
        let point = |angle: f32| -> Point {
            let (sin_phi, cos_phi) = phi.sin_cos();
            let (sin, cos) = angle.sin_cos();
            let local = Point::new(rx * cos, ry * sin);
            Point::new(
                center.x + cos_phi * local.x - sin_phi * local.y,
                center.y + sin_phi * local.x + cos_phi * local.y,
            )
        };
        let derivative = |angle: f32| -> Vector {
            let (sin_phi, cos_phi) = phi.sin_cos();
            let (sin, cos) = angle.sin_cos();
            let local = Vector::new(-rx * sin, ry * cos);
            Vector::new(
                cos_phi * local.x - sin_phi * local.y,
                sin_phi * local.x + cos_phi * local.y,
            )
        };
        let arc_start = point(start);
        match self.current {
            None => self.move_to(arc_start),
            Some(current) if current != arc_start => self.line_to(arc_start),
            _ => {}
        }
        if delta == 0.0 {
            return;
        }
        let segments = ((delta.abs() / core::f32::consts::FRAC_PI_2).ceil() as usize).max(1);
        let step = delta / segments as f32;
        let kappa = 4.0 / 3.0 * (step / 4.0).tan();
        for index in 0..segments {
            let a0 = start + step * index as f32;
            let a1 = a0 + step;
            let p0 = point(a0);
            let p3 = point(a1);
            self.cubic_to(p0 + derivative(a0) * kappa, p3 - derivative(a1) * kappa, p3);
        }
    }
}

/// Exact sign of the orientation determinant
/// `(b-a) x (c-a)` (MAT-15 filtered predicate).
///
/// Stage A evaluates the determinant in f64 with
/// Shewchuk's error bound
/// `(3e + 16e^2) * (|dx1*dy2| + |dy1*dx2|)`, `e = 2^-53`:
/// outside the bound the f64 sign is provably the exact
/// sign for the given f32 inputs. Inside the bound an
/// exact expansion-arithmetic evaluation (Dekker
/// two-products and grow-expansions over the exact f64
/// differences of the f32 inputs) decides the sign, so
/// the result is exact for all finite f32 inputs —
/// unlike an absolute-epsilon cross test, whose meaning
/// changes with coordinate scale. Non-finite inputs
/// yield 0 (degenerate). This predicates signs only;
/// intersection *coordinates* remain approximate
/// constructions elsewhere.
pub(crate) fn orient2d_sign(a: Point, b: Point, c: Point) -> i8 {
    if !(a.x.is_finite()
        && a.y.is_finite()
        && b.x.is_finite()
        && b.y.is_finite()
        && c.x.is_finite()
        && c.y.is_finite())
    {
        return 0;
    }
    let (ax, ay) = (f64::from(a.x), f64::from(a.y));
    let dx1 = f64::from(b.x) - ax;
    let dy1 = f64::from(b.y) - ay;
    let dx2 = f64::from(c.x) - ax;
    let dy2 = f64::from(c.y) - ay;
    let detleft = dx1 * dy2;
    let detright = dy1 * dx2;
    let det = detleft - detright;
    let eps = f64::EPSILON * 0.5;
    let errbound = (3.0 * eps + 16.0 * eps * eps) * (detleft.abs() + detright.abs());
    if det > errbound {
        return 1;
    }
    if det < -errbound {
        return -1;
    }
    orient2d_exact(ax, ay, b, c)
}

fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    let bb = s - a;
    let e = (a - (s - bb)) + (b - bb);
    (s, e)
}

fn two_product(a: f64, b: f64) -> (f64, f64) {
    let p = a * b;
    let splitter = 134217729.0f64; // 2^27 + 1
    let ca = splitter * a;
    let ahi = ca - (ca - a);
    let alo = a - ahi;
    let cb = splitter * b;
    let bhi = cb - (cb - b);
    let blo = b - bhi;
    let e = ((ahi * bhi - p) + ahi * blo + alo * bhi) + alo * blo;
    (p, e)
}

fn grow_expansion(expansion: &mut Vec<f64>, b: f64) {
    let mut q = b;
    for slot in expansion.iter_mut() {
        let (s, e) = two_sum(*slot, q);
        *slot = e;
        q = s;
    }
    expansion.push(q);
}

fn add_product(expansion: &mut Vec<f64>, a: f64, b: f64, sign: f64) {
    let (p, e) = two_product(a, b);
    grow_expansion(expansion, sign * e);
    grow_expansion(expansion, sign * p);
}

fn orient2d_exact(ax: f64, ay: f64, b: Point, c: Point) -> i8 {
    let (dx1s, dx1e) = two_sum(f64::from(b.x), -ax);
    let (dy1s, dy1e) = two_sum(f64::from(b.y), -ay);
    let (dx2s, dx2e) = two_sum(f64::from(c.x), -ax);
    let (dy2s, dy2e) = two_sum(f64::from(c.y), -ay);
    let mut expansion: Vec<f64> = Vec::with_capacity(16);
    for (u, v) in [(dx1s, dy2s), (dx1s, dy2e), (dx1e, dy2s), (dx1e, dy2e)] {
        add_product(&mut expansion, u, v, 1.0);
    }
    for (u, v) in [(dy1s, dx2s), (dy1s, dx2e), (dy1e, dx2s), (dy1e, dx2e)] {
        add_product(&mut expansion, u, v, -1.0);
    }
    for &x in expansion.iter().rev() {
        if x > 0.0 {
            return 1;
        }
        if x < 0.0 {
            return -1;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn inverse_residuals_are_scale_aware() {
        // KMF.10A §6: R = I - A*A^-1 measured against the
        // scale-aware bound |R| <= tol * |A|_F * |A^-1|_F,
        // distinguishing representability from conditioning.
        fn residual_ok(m: Transform2D, tol: f64) -> bool {
            let Some(inv) = m.inverse() else {
                return false;
            };
            let (a, b, c, d) = (
                f64::from(m.a),
                f64::from(m.b),
                f64::from(m.c),
                f64::from(m.d),
            );
            let (ia, ib, ic, id) = (
                f64::from(inv.a),
                f64::from(inv.b),
                f64::from(inv.c),
                f64::from(inv.d),
            );
            let r = [
                a * ia + c * ib - 1.0,
                a * ic + c * id,
                b * ia + d * ib,
                b * ic + d * id - 1.0,
            ];
            let frob = |x: f64, y: f64, z: f64, w: f64| (x * x + y * y + z * z + w * w).sqrt();
            let bound = tol * frob(a, b, c, d) * frob(ia, ib, ic, id);
            r.iter().all(|v| v.abs() <= bound)
        }
        for m in [
            Transform2D::IDENTITY,
            Transform2D::from_rotation(0.7),
            Transform2D::from_scale(4.0, 1.0),
            Transform2D::from_scale(1e20, 1e20),
            Transform2D::from_scale(1e-25, 1e-25),
            Transform2D::from_skew(2.5, -1.5),
            Transform2D::from_scale(-3.0, 7.0),
        ] {
            assert!(residual_ok(m, 1e-6), "ordinary residual for {m:?}");
        }
        // Ill-conditioned but representable: diag(1, 1e-12)
        // has condition 1e12; the f32-stored inverse bounds
        // the achievable residual, asserted scale-aware.
        assert!(residual_ok(Transform2D::from_scale(1.0, 1e-12), 1e-4));
        // Near-singular with translation cancellation is
        // still invertible when the determinant is nonzero
        // in f64 intermediates.
        let shifted =
            Transform2D::from_translation(1e8, -1e8).concat(Transform2D::from_scale(1e-8, 1e-8));
        assert!(residual_ok(shifted, 1e-4));
        // Exactly singular -> None (representability).
        assert!(Transform2D::from_scale(0.0, 1.0).inverse().is_none());
        assert!(
            Transform2D {
                a: 1.0,
                b: 1.0,
                c: 2.0,
                d: 2.0,
                e: 5.0,
                f: 6.0,
            }
            .inverse()
            .is_none()
        );
    }

    #[test]
    fn orient2d_sign_matches_exact_integer_reference() {
        fn exact(a: (i128, i128), b: (i128, i128), c: (i128, i128)) -> i8 {
            let det = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
            det.signum() as i8
        }
        let pt = |x: i128, y: i128| Point::new(x as f32, y as f32);
        // Deterministic LCG over small integer coords (exact
        // in f32 and in the i128 reference).
        let mut state = 0x1234_5678_9ABC_DEF0u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 33) % 2001) as i128 - 1000
        };
        for _ in 0..20_000 {
            let (a, b, c) = ((next(), next()), (next(), next()), (next(), next()));
            assert_eq!(
                orient2d_sign(pt(a.0, a.1), pt(b.0, b.1), pt(c.0, c.1)),
                exact(a, b, c),
                "a={a:?} b={b:?} c={c:?}"
            );
        }
        // Near-collinear triples at large scale (f32 cross
        // thresholds misjudge these; the sign is exact).
        type PtI = (i128, i128);
        let cases: [(PtI, PtI, PtI); 4] = [
            ((0, 0), (1_000_000, 1_000_000), (2_000_000, 2_000_001)),
            ((0, 0), (1_000_000, 1_000_000), (2_000_000, 1_999_999)),
            ((0, 0), (1_000_000, 1_000_000), (2_000_000, 2_000_000)),
            ((-1_000_000, 5), (0, 0), (1_000_000, -5)),
        ];
        for (a, b, c) in cases {
            assert_eq!(
                orient2d_sign(pt(a.0, a.1), pt(b.0, b.1), pt(c.0, c.1)),
                exact(a, b, c),
                "a={a:?} b={b:?} c={c:?}"
            );
        }
    }

    #[test]
    fn point_vector_operations() {
        let p = Point::new(3.0, 4.0);
        assert_eq!(p + Vector::new(1.0, -1.0), Point::new(4.0, 3.0));
        assert_eq!(p - Point::ZERO, Vector::new(3.0, 4.0));
        assert!(approx(p.distance_to(Point::ZERO), 5.0));
        assert_eq!(
            Vector::new(3.0, 4.0).normalized(),
            Some(Vector::new(0.6, 0.8))
        );
        assert_eq!(Vector::ZERO.normalized(), None);
        assert_eq!(Vector::new(f32::NAN, 0.0).normalized(), None);
        assert!(approx(
            Vector::new(1.0, 2.0).dot(Vector::new(3.0, 4.0)),
            11.0
        ));
        assert!(approx(
            Vector::new(1.0, 0.0).cross(Vector::new(0.0, 1.0)),
            1.0
        ));
    }

    #[test]
    fn rect_intersection_union_and_degenerate() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(5.0, 5.0, 10.0, 10.0);
        assert_eq!(a.intersection(b), Some(Rect::new(5.0, 5.0, 5.0, 5.0)));
        assert_eq!(a.union(b), Rect::new(0.0, 0.0, 15.0, 15.0));
        assert_eq!(Rect::EMPTY.union(a), a);
        assert_eq!(a.union(Rect::EMPTY), a);
        assert!(a.contains(Point::new(0.0, 0.0)));
        assert!(!a.contains(Point::new(10.0, 5.0)));
        assert!(Rect::new(0.0, 0.0, 0.0, 5.0).is_degenerate());
        assert!(Rect::new(0.0, 0.0, f32::NAN, 5.0).is_degenerate());
        assert!(Rect::new(0.0, 0.0, -1.0, 5.0).is_degenerate());
        assert_eq!(
            Rect::from_corners(Point::new(5.0, 9.0), Point::new(1.0, 2.0)),
            Rect::new(1.0, 2.0, 4.0, 7.0)
        );
    }

    #[test]
    fn decompose_roundtrips_trs_skew_and_mirror() {
        let cases = [
            Transform2D::IDENTITY,
            Transform2D::from_translation(3.0, -2.0)
                .concat(Transform2D::from_rotation(0.7))
                .concat(Transform2D::from_scale(2.0, 0.5)),
            Transform2D::from_translation(-4.0, 9.0)
                .concat(Transform2D::from_rotation(-1.9))
                .concat(Transform2D::from_skew(0.35, 0.0))
                .concat(Transform2D::from_scale(1.5, 2.5)),
            // Mirror: negative determinant rides on scale.x.
            Transform2D::from_rotation(0.4).concat(Transform2D::from_scale(-2.0, 1.0)),
            // Shear built as from_skew(kx, ky) recomposes via
            // rotation+skewX+scale (exact for any affine).
            Transform2D::from_skew(0.2, -0.3)
                .concat(Transform2D::from_scale(3.0, 0.25))
                .concat(Transform2D::from_translation(1.0, 1.0)),
        ];
        for m in cases {
            let d = m.decompose().expect("nonsingular decomposes");
            let back = d.recompose();
            for (got, want) in [
                (back.a, m.a),
                (back.b, m.b),
                (back.c, m.c),
                (back.d, m.d),
                (back.e, m.e),
                (back.f, m.f),
            ] {
                assert!(approx(got, want), "{m:?} -> {back:?}");
            }
        }
        assert!(Transform2D::from_scale(0.0, 1.0).decompose().is_none());
        let mirrored = Transform2D::from_scale(-2.0, 1.0).decompose().unwrap();
        assert!(mirrored.scale.x < 0.0 && approx(mirrored.scale.y, 1.0));
    }

    #[test]
    fn rigid_lerp_preserves_orthonormality_midway() {
        let a = Transform2D::from_rotation(0.0);
        let b = Transform2D::from_rotation(core::f32::consts::FRAC_PI_2);
        let mid = a.lerp(b, 0.5);
        // Component-wise lerp would shrink det to ~0.5 here.
        assert!(approx(mid.determinant(), 1.0), "{mid:?}");
        assert!(approx(mid.a * mid.a + mid.b * mid.b, 1.0));
        // Shortest arc: 350deg -> 10deg crosses 0, not 180.
        let a = Transform2D::from_rotation(6.108_652_4); // 350deg
        let b = Transform2D::from_rotation(0.174_532_93); // 10deg
        let mid = a.lerp(b, 0.5);
        let d = mid.decompose().unwrap();
        assert!(d.rotation.abs() < 0.01, "rotation {}", d.rotation);
        // Singular fallback stays component-wise.
        let mid = Transform2D::IDENTITY.lerp(Transform2D::from_scale(0.0, 0.0), 0.5);
        assert!(approx(mid.a, 0.5) && approx(mid.d, 0.5));
    }

    #[test]
    fn arc_to_center_and_endpoint_match_analytic_expectations() {
        // Quarter arc, center params: (10,0) -> (0,10) y-down.
        let mut path = Path::new();
        path.move_to(Point::new(10.0, 0.0));
        path.arc_to(
            Point::new(0.0, 0.0),
            10.0,
            10.0,
            0.0,
            core::f32::consts::FRAC_PI_2,
            true,
        );
        let end = path.current.expect("arc end");
        assert!(approx(end.x, 0.0) && approx(end.y, 10.0), "{end:?}");
        let bounds = path.bounds();
        assert!(approx(bounds.x, 0.0) && approx(bounds.y, 0.0));
        assert!(approx(bounds.width, 10.0) && approx(bounds.height, 10.0));

        // Endpoint params, half circle sweep=true bulges +y.
        let mut half = Path::new();
        half.move_to(Point::new(10.0, 0.0));
        half.arc_to_point(Point::new(-10.0, 0.0), 10.0, 10.0, 0.0, false, true);
        let end = half.current.expect("arc end");
        assert!(approx(end.x, -10.0) && approx(end.y, 0.0), "{end:?}");
        let bounds = half.bounds();
        assert!(
            approx(bounds.y, 0.0) && approx(bounds.height, 10.0),
            "{bounds:?}"
        );

        // Endpoint params, sweep=false bulges -y.
        let mut half_ccw = Path::new();
        half_ccw.move_to(Point::new(10.0, 0.0));
        half_ccw.arc_to_point(Point::new(-10.0, 0.0), 10.0, 10.0, 0.0, false, false);
        let bounds = half_ccw.bounds();
        assert!(
            approx(bounds.y, -10.0) && approx(bounds.height, 10.0),
            "{bounds:?}"
        );

        // Congruent angles sweep a full turn.
        let mut full = Path::new();
        full.move_to(Point::new(10.0, 0.0));
        full.arc_to(Point::new(0.0, 0.0), 10.0, 5.0, 0.0, 0.0, true);
        let bounds = full.bounds();
        assert!(
            approx(bounds.width, 20.0) && approx(bounds.height, 10.0),
            "{bounds:?}"
        );
        let end = full.current.expect("arc end");
        assert!(approx(end.x, 10.0) && approx(end.y, 0.0), "{end:?}");
    }

    #[test]
    fn transform_constructors_and_inverse_roundtrip() {
        let t = Transform2D::from_translation(3.0, -2.0).concat(Transform2D::from_scale(2.0, 4.0));
        // concat applies scale first, then translation.
        assert_eq!(t.map_point(Point::new(1.0, 1.0)), Point::new(5.0, 2.0));
        let inv = t.inverse().expect("invertible");
        let p = Point::new(7.0, -3.0);
        let round = inv.map_point(t.map_point(p));
        assert!(approx(round.x, p.x) && approx(round.y, p.y));
        assert_eq!(Transform2D::from_scale(0.0, 1.0).inverse(), None);
        assert_eq!(Transform2D::from_scale(f32::INFINITY, 1.0).inverse(), None);
        // 90° rotation: (1,0) -> (0,1) with y pointing down.
        let r = Transform2D::from_rotation(core::f32::consts::FRAC_PI_2);
        let q = r.map_point(Point::new(1.0, 0.0));
        assert!(approx(q.x, 0.0) && approx(q.y, 1.0));
        // Skew: x' = x + kx*y.
        let s = Transform2D::from_skew(1.0, 0.0);
        assert_eq!(s.map_point(Point::new(1.0, 2.0)), Point::new(3.0, 2.0));
        // Bounds of a rect rotated 45° grow on both axes.
        let bounds = Transform2D::from_rotation(core::f32::consts::FRAC_PI_4)
            .map_rect(Rect::new(0.0, 0.0, 10.0, 10.0));
        assert!(bounds.width > 10.0 && bounds.height > 10.0 && bounds.width < 15.0);
        assert!(Transform2D::IDENTITY.is_identity());
        assert!(!Transform2D::from_translation(1.0, 0.0).is_identity());
    }

    #[test]
    fn path_bounds_rect_circle_and_contours() {
        let mut path = Path::new();
        assert!(path.is_empty());
        assert_eq!(path.bounds(), Rect::EMPTY);
        path.add_rect(Rect::new(2.0, 3.0, 10.0, 20.0));
        assert_eq!(path.bounds(), Rect::new(2.0, 3.0, 10.0, 20.0));
        assert_eq!(path.contours(), 1);

        let mut circle = Path::new();
        circle.add_circle(Point::new(10.0, 10.0), 5.0);
        let b = circle.bounds();
        assert!(
            approx(b.x, 5.0) && approx(b.y, 5.0) && approx(b.width, 10.0) && approx(b.height, 10.0),
            "{b:?}"
        );

        let mut multi = Path::new();
        multi.add_rect(Rect::new(0.0, 0.0, 4.0, 4.0));
        multi.add_ellipse(Point::new(20.0, 0.0), 3.0, 2.0);
        assert_eq!(multi.contours(), 2);
        multi.clear();
        assert!(multi.is_empty());
        assert_eq!(multi.bounds(), Rect::EMPTY);
    }

    #[test]
    fn path_degenerate_inputs_are_safe() {
        let mut path = Path::new();
        path.add_rect(Rect::new(0.0, 0.0, 0.0, 10.0));
        path.add_circle(Point::new(0.0, 0.0), 0.0);
        path.add_ellipse(Point::new(0.0, 0.0), -1.0, 5.0);
        path.add_ellipse(Point::new(f32::NAN, 0.0), 5.0, 5.0);
        assert!(path.is_empty());

        let mut bad = Path::new();
        bad.move_to(Point::new(f32::INFINITY, 0.0));
        bad.line_to(Point::new(1.0, 1.0));
        assert!(!bad.is_finite());

        // line_to without a prior move opens a contour at that point.
        let mut implicit = Path::new();
        implicit.line_to(Point::new(3.0, 4.0));
        assert_eq!(implicit.contours(), 1);
        assert_eq!(
            implicit.bounds(),
            Rect::from_corners(Point::new(3.0, 4.0), Point::new(3.0, 4.0))
        );
    }

    #[test]
    fn rounded_rect_bounds_match_rect_and_clamps_radius() {
        let mut path = Path::new();
        path.add_rounded_rect(Rect::new(1.0, 2.0, 30.0, 10.0), 999.0);
        assert_eq!(path.bounds(), Rect::new(1.0, 2.0, 30.0, 10.0));
        let mut plain = Path::new();
        plain.add_rounded_rect(Rect::new(1.0, 2.0, 30.0, 10.0), 0.0);
        assert_eq!(plain.bounds(), Rect::new(1.0, 2.0, 30.0, 10.0));
    }
    #[test]
    fn mat01_extreme_length_and_normalization() {
        // Overflow: true length ~1.414e20 (representable).
        let big = Vector::new(1e20, 1e20);
        let len = big.length();
        assert!(len.is_finite());
        let reference = (1e20f64).hypot(1e20) as f32;
        assert!((len - reference).abs() / reference < 1e-5);
        let n = big.normalized().expect("direction representable");
        let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
        assert!((n.x - inv_sqrt2).abs() < 1e-6 && (n.y - inv_sqrt2).abs() < 1e-6);
        // Underflow: true length ~1.414e-30 (normal f32 range).
        let tiny = Vector::new(1e-30, -1e-30);
        let len = tiny.length();
        assert!(len > 0.0 && len.is_finite());
        let reference = (1e-30f64).hypot(1e-30) as f32;
        assert!((len - reference).abs() / reference < 1e-5);
        let n = tiny.normalized().expect("direction representable");
        assert!((n.x - inv_sqrt2).abs() < 1e-6);
        assert!((n.y + inv_sqrt2).abs() < 1e-6);
        // Subnormal components: direction still normalizes.
        let sub = Vector::new(f32::from_bits(1), f32::from_bits(1));
        let n = sub.normalized().expect("subnormal direction");
        assert!((n.x - inv_sqrt2).abs() < 1e-3);
        // Mixed scale: dominant component preserved.
        let mixed = Vector::new(1e30, 1.0);
        let n = mixed.normalized().unwrap();
        assert!(n.x > 0.999999 && n.y.abs() < 1e-6);
        assert!((n.length() - 1.0).abs() < 1e-6);
        // Zero / NaN / Inf contracts preserved.
        assert_eq!(Vector::ZERO.normalized(), None);
        assert_eq!(Vector::new(f32::NAN, 1.0).normalized(), None);
        assert_eq!(Vector::new(f32::INFINITY, 1.0).normalized(), None);
        assert_eq!(Vector::new(1.0, f32::NEG_INFINITY).normalized(), None);
        // f32::MAX magnitude: length finite-ish boundary:
        // hypot(f32::MAX, 0) == f32::MAX (representable).
        assert_eq!(Vector::new(f32::MAX, 0.0).length(), f32::MAX);
        // length_squared semantics unchanged (may overflow).
        assert!(Vector::new(1e20, 1e20).length_squared().is_infinite());
        // Symmetry: negated vector normalizes negated.
        let a = Vector::new(3e18, -4e18).normalized().unwrap();
        let b = Vector::new(-3e18, 4e18).normalized().unwrap();
        assert!((a.x + b.x).abs() < 1e-6 && (a.y + b.y).abs() < 1e-6);
        // distance_to across extremes.
    }

    #[test]
    fn mat01_distance_extreme_finite() {
        let d = Point::new(-1e20, 0.0).distance_to(Point::new(1e20, 0.0));
        assert!(d.is_finite());
        assert!((d - 2e20).abs() / 2e20 < 1e-5);
    }
    fn rel_err(actual: f64, expected: f64) -> f64 {
        (actual - expected).abs() / expected.abs().max(1.0)
    }

    #[test]
    fn mat02_extreme_scales_invert() {
        // det overflows f32 (1e40) but inverse is representable.
        let inv = Transform2D::from_scale(1e20, 1e20)
            .inverse()
            .expect("invertible in f64");
        assert!(rel_err(f64::from(inv.a), 1e-20) < 1e-5);
        assert!(rel_err(f64::from(inv.d), 1e-20) < 1e-5);
        // det underflows f32 (1e-50) but inverse is representable.
        let inv = Transform2D::from_scale(1e-25, 1e-25)
            .inverse()
            .expect("invertible in f64");
        assert!(rel_err(f64::from(inv.a), 1e25) < 1e-5);
        // 1e-23 inverts to 1e23 (representable); 1e-39 (subnormal)
        // would need 1e39 > f32::MAX and is correctly rejected.
        assert!(Transform2D::from_scale(1e-23, 1e-23).inverse().is_some());
        assert!(Transform2D::from_scale(1e-39, 1e-39).inverse().is_none());
        // Anisotropic extreme.
        let ok = Transform2D::from_scale(1e18, 1e-18)
            .inverse()
            .expect("mixed extremes");
        assert!(rel_err(f64::from(ok.a), 1e-18) < 1e-5);
        assert!(rel_err(f64::from(ok.d), 1e18) < 1e-5);
    }

    #[test]
    fn mat02_roundtrip_against_f64_reference() {
        let cases: Vec<Transform2D> = vec![
            Transform2D::IDENTITY,
            Transform2D::from_translation(120.5, -40.25),
            Transform2D::from_rotation(0.7),
            Transform2D::from_scale(-2.0, 3.0),
            Transform2D::from_skew(0.3, -0.2),
            Transform2D::from_scale(1e15, 1.0),
            Transform2D::from_translation(1e6, 2e6).then(Transform2D::from_rotation(-0.4)),
        ];
        let p = Point::new(12.5, -3.75);
        for t in cases {
            let inv = t.inverse().expect("invertible");
            let back = inv.map_point(t.map_point(p));
            // Scale-aware: tolerance relative to |p| and the
            // transform's translation magnitude (f32 storage
            // of inputs already lost sub-ulp detail there).
            let tol = 1e-4 * (p.x.abs() + p.y.abs() + t.e.abs() + t.f.abs() + 1.0);
            assert!(
                (back.x - p.x).abs() <= tol && (back.y - p.y).abs() <= tol,
                "roundtrip {t:?} -> {back:?} vs {p:?}"
            );
            // Composition ≈ identity in f64 reference.
            let idm = t.then(inv);
            assert!(rel_err(f64::from(idm.a), 1.0) < 1e-4);
            assert!(rel_err(f64::from(idm.d), 1.0) < 1e-4);
        }
    }

    #[test]
    fn mat02_singular_and_nonfinite_rejected() {
        assert!(Transform2D::from_scale(0.0, 1.0).inverse().is_none());
        assert!(Transform2D::from_scale(1.0, 0.0).inverse().is_none());
        let zero_row = Transform2D {
            a: 1.0,
            b: 2.0,
            c: 2.0,
            d: 4.0,
            e: 0.0,
            f: 0.0,
        };
        assert!(zero_row.inverse().is_none());
        let nan_t = Transform2D {
            a: f32::NAN,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        };
        assert!(nan_t.inverse().is_none());
        let inf_t = Transform2D {
            a: f32::INFINITY,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        };
        assert!(inf_t.inverse().is_none());
        // Nearly singular but representable: det = 1e-12.
        let near = Transform2D::from_scale(1e-6, 1e-6);
        assert!(near.inverse().is_some());
    }
    #[test]
    fn mat03_path_bounds_preserve_origin() {
        // The reported fixture: origin must survive.
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.line_to(Point::new(5.0, 5.0));
        assert_eq!(path.bounds(), Rect::new(0.0, 0.0, 5.0, 5.0));
        // Reverse order also preserves it.
        let mut path = Path::new();
        path.move_to(Point::new(5.0, 5.0));
        path.line_to(Point::new(0.0, 0.0));
        assert_eq!(path.bounds(), Rect::new(0.0, 0.0, 5.0, 5.0));
        // Single origin point is a degenerate rect at origin
        // (distinct from "no geometry" only by construction;
        // bounds() returns it as a zero-area rect at origin).
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        assert_eq!(path.bounds(), Rect::new(0.0, 0.0, 0.0, 0.0));
        // Single off-origin point.
        let mut path = Path::new();
        path.move_to(Point::new(3.0, 4.0));
        assert_eq!(path.bounds(), Rect::new(3.0, 4.0, 0.0, 0.0));
        // Empty path: EMPTY.
        assert_eq!(Path::new().bounds(), Rect::EMPTY);
        // Negative coordinates.
        let mut path = Path::new();
        path.move_to(Point::new(-2.0, 3.0));
        path.line_to(Point::new(4.0, -1.0));
        assert_eq!(path.bounds(), Rect::new(-2.0, -1.0, 6.0, 4.0));
        // Horizontal segment at y=0.
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.line_to(Point::new(7.0, 0.0));
        assert_eq!(path.bounds(), Rect::new(0.0, 0.0, 7.0, 0.0));
        // Quad control hull including origin control.
        let mut path = Path::new();
        path.move_to(Point::new(2.0, 2.0));
        path.quad_to(Point::new(0.0, 0.0), Point::new(4.0, 4.0));
        assert_eq!(path.bounds(), Rect::new(0.0, 0.0, 4.0, 4.0));
        // Multiple contours.
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.line_to(Point::new(1.0, 1.0));
        path.move_to(Point::new(10.0, -5.0));
        path.line_to(Point::new(12.0, 3.0));
        assert_eq!(path.bounds(), Rect::new(0.0, -5.0, 12.0, 8.0));
        // All-non-finite path yields EMPTY (documented).
        let mut path = Path::new();
        path.move_to(Point::new(f32::NAN, 0.0));
        path.line_to(Point::new(f32::INFINITY, 1.0));
        assert_eq!(path.bounds(), Rect::EMPTY);
    }
}
