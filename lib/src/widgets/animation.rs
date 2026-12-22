//! Declarative animations (Phase 07F): an
//! [`AnimationController`] driven by the Runtime scheduler,
//! typed [`Tween`] interpolation, easing [`Curve`]s, and
//! animated widgets that keep their state by widget key
//! across rebuilds.
//!
//! Time model: controllers advance by elapsed wall time
//! fed from `Runtime::tick` (monotonic), never by frame
//! count, so speed is frame-rate independent. When a
//! target changes mid-flight, animations continue from
//! the currently interpolated value — no restart from the
//! previous origin. Paint-only properties (opacity,
//! colors) reuse the incremental layout cache; size and
//! padding changes go through layout as before.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::material::MaterialTheme;
use crate::{Affine3D, Color, Point, Quat, Size, Transform2D, Vec3, Vector};

use super::state::BuildContext;
use super::{Container, Padding, SizedBox, Widget, WidgetKey};
use crate::View;
use crate::core::{Content, Flow};

/// Generates a plain animated-modifier setter (API-19
/// consolidation): stores the target value consumed by the
/// widget's existing interpolation state machine. Generated
/// code is identical to the hand-written setters it replaces.
macro_rules! animated_setter {
    ($name:ident, $field:ident, $ty:ty) => {
        pub fn $name(mut self, value: $ty) -> Self {
            self.$field = value;
            self
        }
    };
}

/// Generates an optional-value animated setter:
/// `value` is stored as `Some(value)` (background/size style
/// targets whose absence means "leave unset").
macro_rules! animated_setter_some {
    ($name:ident, $field:ident, $ty:ty) => {
        pub fn $name(mut self, value: $ty) -> Self {
            self.$field = Some(value);
            self
        }
    };
}

/// Generates the shared `spec`/`child` builder pair every
/// animated widget exposes (identical declarations).
macro_rules! animated_common {
    () => {
        pub fn spec(mut self, spec: AnimationSpec) -> Self {
            self.spec = spec;
            self
        }

        pub fn child(mut self, child: impl Widget) -> Self {
            self.child = Some(child.build());
            self
        }
    };
}

/// Timing curve applied to normalized progress.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Curve {
    Linear,
    EaseIn,
    EaseOut,
    #[default]
    EaseInOut,
    CubicBezier {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
    },
    /// Normalized-time analytic spring (damped oscillator
    /// in normalized time, not a physical simulation):
    /// underdamped below a damping ratio of 1 (overshoots),
    /// critically damped at 1, truly overdamped above 1.
    Spring {
        frequency: f32,
        damping_ratio: f32,
    },
}

fn clean_unit(t: f32) -> f32 {
    if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    // Solve x(u) = t for u in [0,1] (Newton with bisection
    // fallback), then return y(u). x control points are
    // clamped to [0,1] so x(u) is monotonic.
    let x1 = x1.clamp(0.0, 1.0);
    let x2 = x2.clamp(0.0, 1.0);
    let axis = |a: f32, b: f32, u: f32| -> f32 {
        let v = 1.0 - u;
        3.0 * v * v * u * a + 3.0 * v * u * u * b + u * u * u
    };
    let slope = |u: f32| -> f32 {
        let v = 1.0 - u;
        3.0 * v * v * x1 + 6.0 * v * u * (x2 - x1) + 3.0 * u * u * (1.0 - x2)
    };
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    let mut u = t;
    for _ in 0..24 {
        let x = axis(x1, x2, u);
        let err = x - t;
        if err.abs() < 1e-6 {
            break;
        }
        if err > 0.0 {
            hi = u;
        } else {
            lo = u;
        }
        let derivative = slope(u);
        let next = if derivative.abs() > 1e-6 {
            u - err / derivative
        } else {
            (lo + hi) / 2.0
        };
        u = if next.is_finite() && next > lo && next < hi {
            next
        } else {
            (lo + hi) / 2.0
        };
    }
    axis(y1, y2, u)
}

impl Curve {
    pub fn linear() -> Self {
        Curve::Linear
    }
    pub fn ease_in() -> Self {
        Curve::EaseIn
    }
    pub fn ease_out() -> Self {
        Curve::EaseOut
    }
    pub fn ease_in_out() -> Self {
        Curve::EaseInOut
    }
    /// Spring with the given cycles over the duration and
    /// damping ratio. The ratio is clamped to `[0.05, 1.5]`:
    /// below 1 the response is underdamped and overshoots;
    /// at 1 it is critically damped; above 1 it is the true
    /// overdamped response (two real poles, no overshoot).
    pub fn spring(frequency: f32, damping_ratio: f32) -> Self {
        Curve::Spring {
            frequency,
            damping_ratio,
        }
    }

    /// Maps normalized progress t in \[0,1\] (clamped) to an
    /// eased value. Output is not clamped: bezier/spring
    /// curves may overshoot, which `lerp` extrapolates.
    pub fn transform(&self, t: f32) -> f32 {
        let t = clean_unit(t);
        match *self {
            Curve::Linear => t,
            Curve::EaseIn => cubic_bezier(0.42, 0.0, 1.0, 1.0, t),
            Curve::EaseOut => cubic_bezier(0.0, 0.0, 0.58, 1.0, t),
            Curve::EaseInOut => cubic_bezier(0.42, 0.0, 0.58, 1.0, t),
            Curve::CubicBezier { x1, y1, x2, y2 } => cubic_bezier(x1, y1, x2, y2, t),
            Curve::Spring {
                frequency,
                damping_ratio,
            } => {
                let zeta = if damping_ratio.is_finite() {
                    damping_ratio.clamp(0.05, 1.5)
                } else {
                    0.6
                };
                let freq = if frequency.is_finite() && frequency > 0.0 {
                    frequency
                } else {
                    3.0
                };
                let omega = 2.0 * std::f32::consts::PI * freq;
                if zeta < 1.0 {
                    // Underdamped step response:
                    // x(t) = 1 - e^(-ζωt) * (cos(ωd t) +
                    //        (ζω/ωd) * sin(ωd t))
                    let wd = omega * (1.0 - zeta * zeta).sqrt();
                    let decay = (-zeta * omega * t).exp();
                    1.0 - decay * ((wd * t).cos() + (zeta * omega / wd) * (wd * t).sin())
                } else if zeta > 1.0 {
                    // True overdamped step response (two
                    // real poles at -ω(ζ∓δ), δ = √(ζ²-1)):
                    // x(t) = 1 - e^(-ζωt) * (cosh(δωt) +
                    //        (ζ/δ) * sinh(δωt)), evaluated
                    // through the pole exponentials
                    // e^(-aωt) and e^(-bωt) in f64. Both
                    // exponents are non-positive, so a huge
                    // ωt underflows to the settled value 1
                    // instead of overflowing cosh/sinh, and
                    // the (ζ-1)(ζ+1) discriminant keeps the
                    // near-critical limit accurate.
                    let zeta = f64::from(zeta);
                    let u = f64::from(omega) * f64::from(t);
                    let delta = ((zeta - 1.0) * (zeta + 1.0)).sqrt();
                    let e_slow = (-(zeta - delta) * u).exp();
                    let e_fast = (-(zeta + delta) * u).exp();
                    let term = (zeta / delta) * 0.5 * (e_slow - e_fast) + 0.5 * (e_slow + e_fast);
                    (1.0 - term) as f32
                } else {
                    // Critically damped step response.
                    1.0 - (-omega * t).exp() * (1.0 + omega * t)
                }
            }
        }
    }
}

/// How an animation behaves at its ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeat {
    /// Play once, then complete.
    Once,
    /// Wrap to the start forever.
    Loop,
    /// Bounce back and forth forever.
    PingPong,
    /// Loop `n` total cycles, then complete.
    Times(u32),
}

/// Duration + curve + repeat for an animation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimationSpec {
    pub duration: Duration,
    pub curve: Curve,
    pub repeat: Repeat,
    /// Functional timers (e.g. Toast expiry) are not
    /// decorative motion: the reduced-motion claim gate
    /// leaves them untouched (M08.2 unified contract).
    pub is_functional: bool,
}

impl AnimationSpec {
    pub fn new(duration: Duration, curve: Curve) -> Self {
        Self {
            duration,
            curve,
            repeat: Repeat::Once,
            is_functional: false,
        }
    }

    pub fn repeating(duration: Duration, curve: Curve, repeat: Repeat) -> Self {
        Self {
            duration,
            curve,
            repeat,
            is_functional: false,
        }
    }

    /// Marks this spec as a functional timer rather than
    /// decorative motion: reduced motion never collapses
    /// its duration (M08.2).
    pub fn functional(mut self) -> Self {
        self.is_functional = true;
        self
    }

    /// From the theme's fast motion token. Durations are
    /// never collapsed here: the single reduced-motion
    /// authority is the Runtime predicate applied when
    /// controllers advance (M08.2), so an explicit host
    /// override wins over the theme token in both
    /// directions.
    pub fn fast(theme: &MaterialTheme) -> Self {
        Self::new(token_duration(theme.tokens.motion.fast), Curve::EaseOut)
    }

    /// From the theme's medium motion token (see `fast`).
    pub fn medium(theme: &MaterialTheme) -> Self {
        Self::new(token_duration(theme.tokens.motion.medium), Curve::EaseInOut)
    }

    /// From the theme's slow motion token (see `fast`).
    pub fn slow(theme: &MaterialTheme) -> Self {
        Self::new(token_duration(theme.tokens.motion.slow), Curve::EaseInOut)
    }
}

fn token_duration(millis: u32) -> Duration {
    Duration::from_millis(u64::from(millis))
}

impl Default for AnimationSpec {
    fn default() -> Self {
        Self::new(Duration::from_millis(200), Curve::EaseInOut)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimStatus {
    Stopped,
    Playing,
    Paused,
    Completed,
    Cancelled,
}

struct AnimInner {
    spec: AnimationSpec,
    progress: f64,
    direction: i32,
    status: AnimStatus,
    cycles_left: Option<u32>,
    started: bool,
}

/// Handle to a running animation. Cloneable; claiming the
/// same handle through `BuildContext::animation` across
/// builds keeps identity, and the Runtime advances all
/// claimed controllers from its tick.
#[derive(Clone)]
pub struct AnimationController {
    inner: Arc<Mutex<AnimInner>>,
}

impl AnimationController {
    pub fn new(spec: AnimationSpec) -> Self {
        Self {
            inner: Arc::new(Mutex::new(AnimInner {
                spec,
                progress: 0.0,
                direction: 1,
                status: AnimStatus::Stopped,
                cycles_left: match spec.repeat {
                    Repeat::Times(n) => Some(n),
                    _ => None,
                },
                started: false,
            })),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, AnimInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Updates duration/curve/repeat, preserving progress
    /// and status (used when a claimed spec changes).
    pub fn configure(&self, spec: AnimationSpec) {
        let mut inner = self.lock();
        // Cycle countdown is progress state, not spec
        // (RT-09, Phase M00.1): resetting it on every
        // per-build claim made Repeat::Times(n) behave as
        // infinite Loop. Only a changed repeat resets it.
        let repeat_changed = inner.spec.repeat != spec.repeat;
        inner.spec = spec;
        if repeat_changed && let Repeat::Times(n) = spec.repeat {
            inner.cycles_left = Some(n);
        }
    }

    pub fn progress(&self) -> f32 {
        self.lock().progress as f32
    }

    pub fn status(&self) -> AnimStatus {
        self.lock().status
    }

    pub fn is_active(&self) -> bool {
        self.lock().status == AnimStatus::Playing
    }

    pub fn is_completed(&self) -> bool {
        self.lock().status == AnimStatus::Completed
    }

    pub fn duration(&self) -> Duration {
        self.lock().spec.duration
    }

    /// Whether this controller's spec is a functional
    /// timer (exempt from reduced-motion finishing).
    pub fn is_functional(&self) -> bool {
        self.lock().spec.is_functional
    }

    /// Starts (or resumes) playing from current progress.
    pub fn play(&self) {
        let mut inner = self.lock();
        inner.started = true;
        if inner.status == AnimStatus::Completed || inner.status == AnimStatus::Cancelled {
            inner.progress = if inner.direction > 0 { 0.0 } else { 1.0 };
            inner.cycles_left = match inner.spec.repeat {
                Repeat::Times(n) => Some(n),
                _ => None,
            };
        }
        inner.status = AnimStatus::Playing;
    }

    /// Plays only the first time (declarative widgets use
    /// this on creation when they should animate in).
    pub fn play_if_new(&self) {
        let mut inner = self.lock();
        if !inner.started {
            inner.started = true;
            if inner.status == AnimStatus::Stopped {
                inner.status = AnimStatus::Playing;
            }
        }
    }

    pub fn pause(&self) {
        let mut inner = self.lock();
        if inner.status == AnimStatus::Playing {
            inner.status = AnimStatus::Paused;
        }
    }

    pub fn resume(&self) {
        self.play();
    }

    /// Halts at the current progress (status `Stopped`).
    pub fn stop(&self) {
        self.lock().status = AnimStatus::Stopped;
    }

    /// Cancels: freezes progress and marks the status so
    /// widgets/hosts can release associated resources.
    pub fn cancel(&self) {
        self.lock().status = AnimStatus::Cancelled;
    }

    /// Back to the start (direction-dependent end), stopped.
    pub fn reset(&self) {
        let mut inner = self.lock();
        inner.progress = if inner.direction > 0 { 0.0 } else { 1.0 };
        inner.status = AnimStatus::Stopped;
        inner.cycles_left = match inner.spec.repeat {
            Repeat::Times(n) => Some(n),
            _ => None,
        };
    }

    /// Flips direction and plays (from either end this
    /// starts moving back across the range).
    pub fn reverse(&self) {
        let mut inner = self.lock();
        inner.direction *= -1;
        inner.started = true;
        inner.status = AnimStatus::Playing;
    }

    /// Seeks to normalized progress (clamped). Status is
    /// preserved, except seeking to the far end while
    /// playing completes on the next advance.
    pub fn seek(&self, progress: f32) {
        let mut inner = self.lock();
        inner.progress = if progress.is_finite() {
            f64::from(progress.clamp(0.0, 1.0))
        } else {
            0.0
        };
    }

    /// Advances by elapsed wall time. Returns true when
    /// progress or status changed (caller should repaint /
    /// rebuild). Frame-rate independent: only the elapsed
    /// real time and the configured duration matter.
    pub fn advance(&self, elapsed: Duration) -> bool {
        let mut inner = self.lock();
        if inner.status != AnimStatus::Playing {
            return false;
        }
        let duration_ms = inner.spec.duration.as_secs_f64() * 1000.0;
        if duration_ms <= 0.0 {
            inner.progress = if inner.direction > 0 { 1.0 } else { 0.0 };
            inner.status = AnimStatus::Completed;
            return true;
        }
        // Constant-time periodic reduction (KMF.6A, MAT-09):
        // the signed travel is folded modulo the period in
        // O(1) instead of iterating once per cycle, so an
        // arbitrarily long suspension or hitch costs the
        // same as a single frame. `magnitude` is measured in
        // whole cycles (duration units); `raw` is the
        // unfolded progress before any wrap or reflection.
        let magnitude = elapsed.as_secs_f64() * 1000.0 / duration_ms;
        let forward = inner.direction >= 0;
        let raw = if forward {
            inner.progress + magnitude
        } else {
            inner.progress - magnitude
        };
        // Wrapped position: forward travel landing exactly
        // on a boundary restarts at 0; backward travel
        // landing exactly on a boundary rests at 1 (the end
        // it crossed into). Both seams match the former
        // iterative semantics.
        let wrapped = |value: f64| {
            let phase = value.rem_euclid(1.0);
            if !forward && phase == 0.0 { 1.0 } else { phase }
        };
        let mut next = raw;
        let mut completed = false;
        match inner.spec.repeat {
            Repeat::Once => {
                if forward && raw >= 1.0 {
                    next = 1.0;
                    completed = true;
                } else if !forward && raw <= 0.0 {
                    next = 0.0;
                    completed = true;
                }
            }
            Repeat::Loop => {
                next = wrapped(raw);
            }
            Repeat::PingPong => {
                // Triangle-wave folding in the unfolded
                // coordinate over the period-2 domain: the
                // phase maps to progress with direction +1
                // below 1 and -1 at or above 1, for any
                // number of elapsed cycles.
                let unfolded = if forward {
                    inner.progress
                } else {
                    2.0 - inner.progress
                };
                let phase = (unfolded + magnitude).rem_euclid(2.0);
                if phase >= 1.0 {
                    next = 2.0 - phase;
                    inner.direction = -1;
                } else {
                    next = phase;
                    inner.direction = 1;
                }
            }
            Repeat::Times(_) => {
                // Boundary crossings in the travel
                // direction, counted arithmetically.
                let crossings = if forward {
                    if raw >= 1.0 { raw.floor() } else { 0.0 }
                } else if raw <= 0.0 {
                    (-raw).floor() + 1.0
                } else {
                    0.0
                };
                let left = inner.cycles_left.unwrap_or(1);
                if crossings >= f64::from(left.max(1)) {
                    next = if forward { 1.0 } else { 0.0 };
                    completed = true;
                    inner.cycles_left = Some(left.min(1));
                } else {
                    inner.cycles_left = Some(left - crossings as u32);
                    next = wrapped(raw);
                }
            }
        }
        if completed {
            inner.status = AnimStatus::Completed;
        }
        let changed = (next - inner.progress).abs() > f64::EPSILON || completed;
        inner.progress = next.clamp(0.0, 1.0);
        changed
    }

    /// Current play direction: `1` forward, `-1` backward.
    pub fn direction(&self) -> i32 {
        self.lock().direction
    }

    /// Restarts from progress 0 playing forward (used when
    /// a declarative widget retargets mid-flight).
    pub fn restart(&self) {
        let mut inner = self.lock();
        inner.direction = 1;
        inner.progress = 0.0;
        inner.started = true;
        inner.status = AnimStatus::Playing;
        inner.cycles_left = match inner.spec.repeat {
            Repeat::Times(n) => Some(n),
            _ => None,
        };
    }

    /// Jumps to the final state in the current direction
    /// and completes (Phase 07G reduced motion: decorative
    /// animations finish instantly without overshoot or
    /// repeat cycling).
    pub fn finish(&self) {
        let mut inner = self.lock();
        inner.started = true;
        inner.progress = if inner.direction > 0 { 1.0 } else { 0.0 };
        inner.status = AnimStatus::Completed;
    }

    /// Interpolated value of `tween` at the current curved
    /// progress.
    pub fn value<T: Interpolate>(&self, tween: &Tween<T>) -> T {
        let inner = self.lock();
        let curve = inner.spec.curve;
        let progress = inner.progress as f32;
        drop(inner);
        tween.evaluate(curve.transform(progress))
    }

    /// Current curved progress (curve applied).
    pub fn curved_progress(&self) -> f32 {
        let inner = self.lock();
        inner.spec.curve.transform(inner.progress as f32)
    }
}

/// Typed interpolation between two values of the same type.
/// `t` may exceed \[0,1\] for overshooting curves (spring /
/// bezier y outside \[0,1\]); implementations extrapolate
/// linearly and clamp where the type requires it (colors).
pub trait Interpolate: Clone + Send + Sync + Sized {
    fn lerp(start: Self, end: Self, t: f32) -> Self;
}

fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

impl Interpolate for f32 {
    fn lerp(start: Self, end: Self, t: f32) -> Self {
        lerp_f32(start, end, t)
    }
}

impl Interpolate for u8 {
    fn lerp(start: Self, end: Self, t: f32) -> Self {
        lerp_f32(f32::from(start), f32::from(end), t)
            .round()
            .clamp(0.0, 255.0) as u8
    }
}

impl Interpolate for usize {
    fn lerp(start: Self, end: Self, t: f32) -> Self {
        lerp_f32(start as f32, end as f32, t).round().max(0.0) as usize
    }
}

/// Color interpolation is per-channel in (gamma-encoded)
/// RGB space, matching how colors are authored here;
/// channels are rounded and clamped to \[0,255\] after
/// extrapolation.
impl Interpolate for Color {
    fn lerp(start: Self, end: Self, t: f32) -> Self {
        let channel = |a: u8, b: u8| -> u8 {
            lerp_f32(f32::from(a), f32::from(b), t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Color(
            channel(start.0, end.0),
            channel(start.1, end.1),
            channel(start.2, end.2),
        )
    }
}

impl Interpolate for Point {
    fn lerp(start: Self, end: Self, t: f32) -> Self {
        Point {
            x: lerp_f32(start.x, end.x, t),
            y: lerp_f32(start.y, end.y, t),
        }
    }
}

impl Interpolate for Size {
    fn lerp(start: Self, end: Self, t: f32) -> Self {
        Size {
            width: lerp_f32(start.width, end.width, t),
            height: lerp_f32(start.height, end.height, t),
        }
    }
}

impl Interpolate for Vector {
    fn lerp(start: Self, end: Self, t: f32) -> Self {
        Vector {
            x: lerp_f32(start.x, end.x, t),
            y: lerp_f32(start.y, end.y, t),
        }
    }
}

/// Transform interpolation goes through decomposition
/// (`Transform2D::lerp`): rotation follows the shortest
/// arc and orthonormality is preserved mid-flight, unlike
/// component-wise lerp of the affine coefficients.
impl Interpolate for Transform2D {
    fn lerp(start: Self, end: Self, t: f32) -> Self {
        start.lerp(end, t)
    }
}

impl Interpolate for Quat {
    fn lerp(start: Self, end: Self, t: f32) -> Self {
        start.slerp(end, t)
    }
}

impl Interpolate for Vec3 {
    fn lerp(start: Self, end: Self, t: f32) -> Self {
        start.lerp(end, t)
    }
}

/// Affine 3D interpolation goes through TRS decomposition
/// (`Affine3D::lerp`, quaternion slerp), preserving
/// orthonormality mid-flight.
impl Interpolate for Affine3D {
    fn lerp(start: Self, end: Self, t: f32) -> Self {
        start.lerp(end, t)
    }
}

/// A begin/end pair evaluated at a (curved) progress.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tween<T> {
    pub begin: T,
    pub end: T,
}

impl<T: Interpolate> Tween<T> {
    pub fn new(begin: T, end: T) -> Self {
        Self { begin, end }
    }

    pub fn evaluate(&self, t: f32) -> T {
        T::lerp(self.begin.clone(), self.end.clone(), t)
    }
}

// --- Declarative animated widgets ---------------------------------------

fn anim_key(key: &WidgetKey) -> WidgetKey {
    WidgetKey::new(key.scope(), format!("{}:anim", key.name()))
}

fn opt_color_lerp(from: Option<Color>, to: Option<Color>, t: f32) -> Option<Color> {
    match (from, to) {
        (Some(a), Some(b)) => Some(Color::lerp(a, b, t)),
        (_, target) => target,
    }
}

/// Container whose background, padding, radius and
/// elevation animate toward their targets. Changing a
/// target mid-flight continues from the interpolated
/// value. Color/padding/radius/elevation are the only
/// animated properties; the child rebuilds as usual.
pub struct AnimatedContainer {
    key: WidgetKey,
    spec: AnimationSpec,
    child: Option<View>,
    background: Option<Color>,
    padding: usize,
    rounded: usize,
    elevation: u8,
}

#[derive(Default)]
struct AnimatedContainerState {
    from_bg: Option<Color>,
    from_padding: usize,
    from_rounded: usize,
    from_elevation: u8,
    target_bg: Option<Color>,
    target_padding: usize,
    target_rounded: usize,
    target_elevation: u8,
    initialized: bool,
}

impl AnimatedContainer {
    pub fn new(key: WidgetKey) -> Self {
        Self {
            key,
            spec: AnimationSpec::default(),
            child: None,
            background: None,
            padding: 0,
            rounded: 0,
            elevation: 0,
        }
    }

    animated_common!();
    animated_setter_some!(background, background, Color);
    animated_setter!(padding, padding, usize);
    animated_setter!(rounded, rounded, usize);
    animated_setter!(elevation, elevation, u8);

    pub fn build(self, ctx: &mut BuildContext) -> View {
        let controller = ctx.animation(&anim_key(&self.key), self.spec);
        let state = ctx.state::<AnimatedContainerState>(&self.key, AnimatedContainerState::default);
        let mut t = self.spec.curve.transform(controller.progress());
        let current = |state: &AnimatedContainerState, t: f32| {
            (
                opt_color_lerp(state.from_bg, state.target_bg, t),
                usize::lerp(state.from_padding, state.target_padding, t),
                usize::lerp(state.from_rounded, state.target_rounded, t),
                u8::lerp(state.from_elevation, state.target_elevation, t),
            )
        };
        if !state.initialized {
            state.from_bg = self.background;
            state.from_padding = self.padding;
            state.from_rounded = self.rounded;
            state.from_elevation = self.elevation;
            state.target_bg = self.background;
            state.target_padding = self.padding;
            state.target_rounded = self.rounded;
            state.target_elevation = self.elevation;
            state.initialized = true;
        } else if state.target_bg != self.background
            || state.target_padding != self.padding
            || state.target_rounded != self.rounded
            || state.target_elevation != self.elevation
        {
            let (bg, padding, rounded, elevation) = current(state, t);
            state.from_bg = bg;
            state.from_padding = padding;
            state.from_rounded = rounded;
            state.from_elevation = elevation;
            state.target_bg = self.background;
            state.target_padding = self.padding;
            state.target_rounded = self.rounded;
            state.target_elevation = self.elevation;
            controller.restart();
            t = 0.0;
        }
        let (bg, padding, rounded, elevation) = current(state, t);
        let mut container = Container::new()
            .child(self.child.unwrap_or_else(|| crate::column([])))
            .padding(padding)
            .rounded(rounded)
            .elevation(elevation);
        if let Some(color) = bg {
            container = container.background(color);
        }
        container.build()
    }
}

/// Animates group opacity toward `opacity` (0..=255).
/// Opacity is a paint/layer property: the layout cache is
/// unaffected, only composition repaints.
pub struct AnimatedOpacity {
    key: WidgetKey,
    spec: AnimationSpec,
    opacity: u8,
    child: Option<View>,
}

struct AnimatedOpacityState {
    from: f32,
    target: f32,
    initialized: bool,
}

impl AnimatedOpacity {
    pub fn new(key: WidgetKey) -> Self {
        Self {
            key,
            spec: AnimationSpec::default(),
            opacity: 255,
            child: None,
        }
    }

    animated_common!();
    animated_setter!(opacity, opacity, u8);

    pub fn build(self, ctx: &mut BuildContext) -> View {
        let controller = ctx.animation(&anim_key(&self.key), self.spec);
        let target = f32::from(self.opacity);
        let state = ctx.state::<AnimatedOpacityState>(&self.key, || AnimatedOpacityState {
            from: target,
            target,
            initialized: true,
        });
        let mut t = self.spec.curve.transform(controller.progress());
        if state.initialized && state.target != target {
            state.from = lerp_f32(state.from, state.target, t);
            state.target = target;
            controller.restart();
            t = 0.0;
        }
        let value = lerp_f32(state.from, state.target, t);
        let opacity = value.round().clamp(0.0, 255.0) as u8;
        self.child
            .unwrap_or_else(|| crate::column([]))
            .opacity(opacity)
    }
}

/// Animates explicit width/height toward their targets
/// (layout property: measured size changes per frame).
pub struct AnimatedSize {
    key: WidgetKey,
    spec: AnimationSpec,
    width: Option<usize>,
    height: Option<usize>,
    child: Option<View>,
}

struct AnimatedSizeState {
    from_w: f32,
    from_h: f32,
    target_w: Option<usize>,
    target_h: Option<usize>,
    initialized: bool,
}

impl AnimatedSize {
    pub fn new(key: WidgetKey) -> Self {
        Self {
            key,
            spec: AnimationSpec::default(),
            width: None,
            height: None,
            child: None,
        }
    }

    animated_common!();
    animated_setter_some!(width, width, usize);
    animated_setter_some!(height, height, usize);

    pub fn size(mut self, width: usize, height: usize) -> Self {
        self.width = Some(width);
        self.height = Some(height);
        self
    }

    pub fn build(self, ctx: &mut BuildContext) -> View {
        let controller = ctx.animation(&anim_key(&self.key), self.spec);
        let state = ctx.state::<AnimatedSizeState>(&self.key, || AnimatedSizeState {
            from_w: 0.0,
            from_h: 0.0,
            target_w: self.width,
            target_h: self.height,
            initialized: false,
        });
        let mut t = self.spec.curve.transform(controller.progress());
        if !state.initialized {
            state.from_w = self.width.unwrap_or(0) as f32;
            state.from_h = self.height.unwrap_or(0) as f32;
            state.target_w = self.width;
            state.target_h = self.height;
            state.initialized = true;
        } else if state.target_w != self.width || state.target_h != self.height {
            state.from_w = match (state.target_w, self.width) {
                (Some(from), Some(_)) => lerp_f32(state.from_w, from as f32, t),
                _ => self.width.unwrap_or(0) as f32,
            };
            state.from_h = match (state.target_h, self.height) {
                (Some(from), Some(_)) => lerp_f32(state.from_h, from as f32, t),
                _ => self.height.unwrap_or(0) as f32,
            };
            state.target_w = self.width;
            state.target_h = self.height;
            controller.restart();
            t = 0.0;
        }
        let mut sized = SizedBox::new().child(self.child.unwrap_or_else(|| crate::column([])));
        if let Some(target) = state.target_w {
            let from = if state.target_w.is_some() {
                state.from_w
            } else {
                target as f32
            };
            sized = sized.width(usize::lerp(from.round().max(0.0) as usize, target, t));
        }
        if let Some(target) = state.target_h {
            let from = if state.target_h.is_some() {
                state.from_h
            } else {
                target as f32
            };
            sized = sized.height(usize::lerp(from.round().max(0.0) as usize, target, t));
        }
        sized.build()
    }
}

/// Animates uniform padding toward its target (layout).
pub struct AnimatedPadding {
    key: WidgetKey,
    spec: AnimationSpec,
    padding: usize,
    child: Option<View>,
}

struct AnimatedPaddingState {
    from: usize,
    target: usize,
}

impl AnimatedPadding {
    pub fn new(key: WidgetKey) -> Self {
        Self {
            key,
            spec: AnimationSpec::default(),
            padding: 0,
            child: None,
        }
    }

    animated_common!();
    animated_setter!(padding, padding, usize);

    pub fn build(self, ctx: &mut BuildContext) -> View {
        let controller = ctx.animation(&anim_key(&self.key), self.spec);
        let state = ctx.state::<AnimatedPaddingState>(&self.key, || AnimatedPaddingState {
            from: self.padding,
            target: self.padding,
        });
        let mut t = self.spec.curve.transform(controller.progress());
        if state.target != self.padding {
            state.from = usize::lerp(state.from, state.target, t);
            state.target = self.padding;
            controller.restart();
            t = 0.0;
        }
        let current = usize::lerp(state.from, state.target, t);
        Padding::new(current)
            .child(self.child.unwrap_or_else(|| crate::column([])))
            .build()
    }
}

/// Animates a render translation toward its target via the
/// M06.2 subtree transform: layout size and sibling positions
/// are unaffected, and negative offsets are supported
/// (previously approximated with leading spacers, positive
/// offsets only).
pub struct AnimatedTranslation {
    key: WidgetKey,
    spec: AnimationSpec,
    translation: Point,
    child: Option<View>,
}

struct AnimatedTranslationState {
    from: Point,
    target: Point,
}

impl AnimatedTranslation {
    pub fn new(key: WidgetKey) -> Self {
        Self {
            key,
            spec: AnimationSpec::default(),
            translation: Point::ZERO,
            child: None,
        }
    }

    animated_common!();
    animated_setter!(translation, translation, Point);

    pub fn build(self, ctx: &mut BuildContext) -> View {
        let controller = ctx.animation(&anim_key(&self.key), self.spec);
        let target = self.translation;
        let state = ctx.state::<AnimatedTranslationState>(&self.key, || AnimatedTranslationState {
            from: target,
            target,
        });
        let mut t = self.spec.curve.transform(controller.progress());
        if state.target != target {
            state.from = Point::lerp(state.from, state.target, t);
            state.target = target;
            controller.restart();
            t = 0.0;
        }
        let current = Point::lerp(state.from, state.target, t);
        let child = self.child.unwrap_or_else(|| crate::column([]));
        if current.x == 0.0 && current.y == 0.0 {
            child
        } else {
            super::Transform::new()
                .translation(current.x, current.y)
                .child_view(child)
                .build()
        }
    }
}

/// Compatibility adapter for the removed legacy
/// `motion::Transition` smoothstep engine (API-30,
/// M08.3): a plain `Copy` value type preserving the
/// old `new/value/retarget/advance/finish` surface for
/// the two published examples that still store it by
/// value, with easing delegated to the authoritative
/// [`Curve::EaseInOut`] transform. Internal consumers
/// use claimed [`AnimationController`]s instead; this
/// adapter is scheduled for removal when those examples
/// migrate under separate authorization.
#[derive(Clone, Copy)]
pub struct Transition {
    from: u16,
    target: u16,
    elapsed_ms: u32,
    duration_ms: u32,
}

impl Transition {
    pub const fn new(value: u16) -> Self {
        Self {
            from: value,
            target: value,
            elapsed_ms: 0,
            duration_ms: 0,
        }
    }

    pub fn value(self) -> u16 {
        if self.elapsed_ms >= self.duration_ms {
            return self.target;
        }
        let t = self.elapsed_ms as f32 / self.duration_ms as f32;
        let eased = Curve::EaseInOut.transform(t);
        (f32::from(self.from) + (f32::from(self.target) - f32::from(self.from)) * eased).round()
            as u16
    }

    pub fn retarget(&mut self, target: u16, duration_ms: u32) {
        if self.target == target {
            return;
        }
        self.from = self.value();
        self.target = target;
        self.elapsed_ms = 0;
        self.duration_ms = if self.from == target { 0 } else { duration_ms };
    }

    /// Advances the transition. Returns whether it was
    /// active during this call (including the completing
    /// call and zero-elapsed calls while active).
    pub fn advance(&mut self, elapsed_ms: u32) -> bool {
        if self.elapsed_ms >= self.duration_ms {
            return false;
        }
        self.elapsed_ms = self
            .elapsed_ms
            .saturating_add(elapsed_ms)
            .min(self.duration_ms);
        true
    }

    pub fn finish(&mut self) {
        self.elapsed_ms = self.duration_ms;
    }
}

/// Transition style for [`AnimatedSwitcher`],
/// [`transition_pair`] and animated overlays: the single
/// public transition vocabulary (API-07, M08.1). `Scale`
/// applies a real subtree scale (0.85 → 1.0 toward the
/// incoming view) via the M06.2 render transform around
/// the subtree center; `Fade` remains opacity-only;
/// `Slide` enters from the end edge and `SlideBack` from
/// the start edge, both as render translations (no layout
/// pass is affected). Navigator-derived kinds map here
/// through `Navigator::transition_token`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchTransition {
    Fade,
    Slide,
    SlideBack,
    Scale,
    None,
}

fn transition_wrap(view: View, kind: SwitchTransition, alpha: f32, slide_in: bool) -> View {
    match kind {
        SwitchTransition::Scale => {
            let a = alpha.clamp(0.0, 1.0);
            let factor = 0.85 + 0.15 * a;
            if (factor - 1.0).abs() < f32::EPSILON {
                view
            } else {
                super::Transform::new()
                    .scale(factor)
                    .child_view(view)
                    .build()
            }
        }
        SwitchTransition::Fade => view.opacity((alpha.clamp(0.0, 1.0) * 255.0).round() as u8),
        SwitchTransition::Slide | SwitchTransition::SlideBack => {
            if slide_in {
                // Transform-only entrance: the incoming view
                // starts 64px past its edge (end for Slide,
                // start for SlideBack) and settles to rest.
                let remaining = 1.0 - alpha.clamp(0.0, 1.0);
                let offset = if matches!(kind, SwitchTransition::Slide) {
                    remaining * 64.0
                } else {
                    -remaining * 64.0
                };
                if offset.abs() < f32::EPSILON {
                    view
                } else {
                    super::Transform::new()
                        .translation(offset, 0.0)
                        .child_view(view)
                        .build()
                }
            } else {
                view.opacity((alpha.clamp(0.0, 1.0) * 255.0).round() as u8)
            }
        }
        SwitchTransition::None => view,
    }
}

/// Composes a navigation-style transition between two
/// built views at `progress` (raw, uncurved; `spec.curve`
/// is applied). At progress >= 1 only `to` remains; at
/// progress <= 0 only `from` remains. The outgoing view
/// is a snapshot: apps keep the last built view (see
/// `AnimatedSwitcher`) — the incoming screen is already
/// current for state/events during the transition.
pub fn transition_pair(
    kind: SwitchTransition,
    spec: AnimationSpec,
    progress: f32,
    from: View,
    to: View,
) -> View {
    if matches!(kind, SwitchTransition::None) || progress >= 1.0 {
        return to;
    }
    if progress <= 0.0 {
        return from;
    }
    let t = spec.curve.transform(progress);
    let outgoing = transition_wrap(from, kind, 1.0 - t, false);
    let incoming = transition_wrap(to, kind, t, true);
    View::new(Content::Stack(Flow::Overlay, vec![outgoing, incoming]))
}

/// Switches between children by stable `switch_key`,
/// cross-fading/sliding from the previous child's last
/// built view. Retargeting mid-transition restarts from
/// the current incoming view (no jump to the old origin).
pub struct AnimatedSwitcher {
    key: WidgetKey,
    spec: AnimationSpec,
    transition: SwitchTransition,
    switch_key: u64,
    child: Option<View>,
}

struct AnimatedSwitcherState {
    current_id: Option<u64>,
    outgoing: Option<View>,
    last_view: Option<View>,
}

impl AnimatedSwitcher {
    pub fn new(key: WidgetKey) -> Self {
        Self {
            key,
            spec: AnimationSpec::default(),
            transition: SwitchTransition::Fade,
            switch_key: 0,
            child: None,
        }
    }

    pub fn spec(mut self, spec: AnimationSpec) -> Self {
        self.spec = spec;
        self
    }

    pub fn transition(mut self, transition: SwitchTransition) -> Self {
        self.transition = transition;
        self
    }

    /// Stable identity of the child being shown; changing
    /// it starts a transition from the previous child.
    pub fn switch_key(mut self, switch_key: u64) -> Self {
        self.switch_key = switch_key;
        self
    }

    pub fn child(mut self, child: impl Widget) -> Self {
        self.child = Some(child.build());
        self
    }

    pub fn build(self, ctx: &mut BuildContext) -> View {
        let controller = ctx.animation(&anim_key(&self.key), self.spec);
        let state = ctx.state::<AnimatedSwitcherState>(&self.key, || AnimatedSwitcherState {
            current_id: None,
            outgoing: None,
            last_view: None,
        });
        let incoming_pure = self.child.unwrap_or_else(|| crate::column([]));
        if state.current_id.is_some() && state.current_id != Some(self.switch_key) {
            state.outgoing = state.last_view.take();
            controller.restart();
        }
        state.current_id = Some(self.switch_key);
        if controller.is_completed() {
            state.outgoing = None;
        }
        let result = if let Some(outgoing) = state.outgoing.clone()
            && controller.progress() < 1.0
            && !matches!(self.transition, SwitchTransition::None)
        {
            transition_pair(
                self.transition,
                self.spec,
                controller.progress(),
                outgoing,
                incoming_pure.clone(),
            )
        } else {
            state.outgoing = None;
            incoming_pure.clone()
        };
        state.last_view = Some(incoming_pure);
        result
    }
}
