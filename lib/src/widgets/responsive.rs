//! Responsive and adaptive layout primitives (Phase 07C).
//!
//! A [`ViewportInfo`] snapshot describes the space a build
//! is composing for: window logical size, density,
//! system-bar insets, orientation and virtual-keyboard
//! occlusion. [`Breakpoints`] map an available width to a
//! [`SizeClass`] (compact/medium/expanded, Material-3 style
//! window size classes by default). Applications branch on
//! the size class — typically through [`pick`] or directly
//! on `ctx.viewport()` inside `build_with_context` — while
//! keeping the same widget keys, scroll ids and state, so
//! distribution changes preserve application state.
//!
//! Semantics of the metrics (hosts differ, so be precise):
//!
//! - `logical_width/height` are the *window* logical size.
//!   They are derived from the frame size plus insets
//!   (`ViewportInfo::from_frame`), because hosts like
//!   Android already lay the frame out inside the content
//!   rect (below the status bar).
//! - `insets` are the system-bar areas of the window
//!   outside the frame's drawable area.
//! - `available_width/height` subtract the insets: the
//!   drawable area the frame was given. On an
//!   `adjustResize` host this already shrinks when the
//!   virtual keyboard opens.
//! - `keyboard_height` is height occluded *inside* the
//!   available area (overlay keyboards); it is `0` on
//!   resized hosts, where `keyboard_visible` still signals
//!   that the keyboard is open. `visible_height` subtracts
//!   it from the available height.
//!
//! There is no global viewport state: the Runtime installs
//! insets/keyboard metrics into each build's diagnostics
//! snapshot, and `BuildContext::viewport()` reads them.

/// Orientation of the window viewport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Portrait,
    Landscape,
}

/// Window size class by available width.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SizeClass {
    /// Phones in portrait (default: < 600 logical px).
    Compact,
    /// Large phones / tablets in portrait (600..840).
    Medium,
    /// Tablets landscape / desktops (>= 840).
    Expanded,
}

/// Window insets live in `core` since Phase M01 (ARQ-03)
/// so the engine can thread them without depending on
/// widgets; this re-export keeps the historical path.
pub use crate::core::WindowInsets;

/// Configurable width breakpoints for [`SizeClass`].
///
/// Defaults follow Material 3 window size classes
/// (compact < 600, medium < 840, expanded otherwise).
/// `new` sanitizes invalid bounds (non-finite, non-positive
/// or unordered) back to the defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Breakpoints {
    /// Widths below this are compact.
    pub compact_max_width: f32,
    /// Widths below this (and at/above the compact bound)
    /// are medium; widths at/above it are expanded.
    pub medium_max_width: f32,
}

impl Default for Breakpoints {
    fn default() -> Self {
        Self {
            compact_max_width: 600.0,
            medium_max_width: 840.0,
        }
    }
}

impl Breakpoints {
    pub const fn material3() -> Self {
        Self {
            compact_max_width: 600.0,
            medium_max_width: 840.0,
        }
    }

    pub fn new(compact_max_width: f32, medium_max_width: f32) -> Self {
        let defaults = Self::default();
        let compact = valid_bound(compact_max_width, defaults.compact_max_width);
        let medium = valid_bound(medium_max_width, defaults.medium_max_width);
        if medium <= compact {
            defaults
        } else {
            Self {
                compact_max_width: compact,
                medium_max_width: medium,
            }
        }
    }

    pub fn size_class(&self, width: f32) -> SizeClass {
        let width = clean(width);
        if width < self.compact_max_width {
            SizeClass::Compact
        } else if width < self.medium_max_width {
            SizeClass::Medium
        } else {
            SizeClass::Expanded
        }
    }

    /// True when `width` resolves to at least `class`.
    pub fn at_least(&self, width: f32, class: SizeClass) -> bool {
        self.size_class(width) >= class
    }
}

fn valid_bound(value: f32, fallback: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}

fn clean(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

/// Snapshot of the viewport a build composes for.
///
/// Prefer constructing it through `BuildContext::viewport()`
/// (Runtime-filled) or `ViewportInfo::from_frame`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewportInfo {
    /// Window logical width (frame width + horizontal insets).
    pub logical_width: f32,
    /// Window logical height (frame height + vertical insets).
    pub logical_height: f32,
    /// Effective frame density (1.0 when unknown).
    pub density: f32,
    /// System-bar insets outside the drawable area.
    pub insets: WindowInsets,
    /// A virtual keyboard is currently open (or covering
    /// the window on overlay hosts).
    pub keyboard_visible: bool,
    /// Logical height occluded by the keyboard *inside* the
    /// available area. Zero on hosts that resize the window
    /// for the keyboard (`adjustResize`): there the
    /// available size already shrank and `keyboard_visible`
    /// is the adaptation signal.
    pub keyboard_height: f32,
    /// Reduced motion preference in effect (Phase 07G):
    /// filled by the Runtime/BuildContext from diagnostics;
    /// plain `from_frame` constructions report `false`.
    pub reduced_motion: bool,
    /// User text scale in effect; plain constructions report
    /// `1.0`.
    pub text_scale: f32,
}

impl ViewportInfo {
    /// Builds a viewport from a frame size (the drawable
    /// area) plus host-reported insets/keyboard metrics.
    pub fn from_frame(
        frame_width: f32,
        frame_height: f32,
        density: f32,
        insets: WindowInsets,
        keyboard_visible: bool,
        keyboard_height: f32,
    ) -> Self {
        let insets = WindowInsets {
            top: clean(insets.top),
            left: clean(insets.left),
            bottom: clean(insets.bottom),
            right: clean(insets.right),
        };
        Self {
            logical_width: clean(frame_width) + insets.horizontal(),
            logical_height: clean(frame_height) + insets.vertical(),
            density: if density.is_finite() && density > 0.0 {
                density
            } else {
                1.0
            },
            insets,
            keyboard_visible,
            keyboard_height: clean(keyboard_height),
            reduced_motion: false,
            text_scale: 1.0,
        }
    }

    /// A plain window size with no insets or keyboard.
    pub fn new(logical_width: f32, logical_height: f32, density: f32) -> Self {
        Self::from_frame(
            logical_width,
            logical_height,
            density,
            WindowInsets::ZERO,
            false,
            0.0,
        )
    }

    pub fn orientation(&self) -> Orientation {
        if self.logical_width > self.logical_height {
            Orientation::Landscape
        } else {
            Orientation::Portrait
        }
    }

    pub fn is_portrait(&self) -> bool {
        self.orientation() == Orientation::Portrait
    }

    pub fn is_landscape(&self) -> bool {
        self.orientation() == Orientation::Landscape
    }

    /// Width/height ratio (0 when height is unknown).
    pub fn aspect_ratio(&self) -> f32 {
        if self.logical_height > 0.0 {
            self.logical_width / self.logical_height
        } else {
            0.0
        }
    }

    /// Size class of the *available* width under `breakpoints`.
    pub fn size_class(&self, breakpoints: &Breakpoints) -> SizeClass {
        breakpoints.size_class(self.available_width())
    }

    /// Drawable width after horizontal insets.
    pub fn available_width(&self) -> f32 {
        (self.logical_width - self.insets.horizontal()).max(0.0)
    }

    /// Drawable height after vertical insets. On resized
    /// (keyboard) hosts this already excludes the keyboard.
    pub fn available_height(&self) -> f32 {
        (self.logical_height - self.insets.vertical()).max(0.0)
    }

    /// Height actually visible above an overlay keyboard.
    pub fn visible_height(&self) -> f32 {
        (self.available_height() - self.keyboard_height).max(0.0)
    }
}

impl Default for ViewportInfo {
    fn default() -> Self {
        Self::new(0.0, 0.0, 1.0)
    }
}

/// Picks one of three values by the viewport's size class.
/// All three are built by the caller (eager values, e.g.
/// views), so prefer it for small switches; for large
/// subtrees branch on `size_class` directly to avoid
/// building discarded layouts.
pub fn pick<T>(
    viewport: &ViewportInfo,
    breakpoints: &Breakpoints,
    compact: T,
    medium: T,
    expanded: T,
) -> T {
    match viewport.size_class(breakpoints) {
        SizeClass::Compact => compact,
        SizeClass::Medium => medium,
        SizeClass::Expanded => expanded,
    }
}

// ---------------------------------------------------------------------
// KDX-R0.2: multidimensional classification (width + height + aspect).
//
// Width-only breakpoints cannot express short-but-wide or
// narrow-but-tall surfaces (a 1200x350 window and a 350x1200
// window are both "expanded"/"compact" by width alone yet need
// opposite adaptations). Classification therefore has three
// independent axes, all computed from *available logical*
// dimensions — never from a configured initial window size and
// never from the physical monitor resolution. Classes describe
// space, not devices: a compact desktop window and a phone in
// portrait legitimately classify alike.

/// Window size class by available height.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HeightClass {
    /// Short surfaces (< 360 logical px by default): content
    /// must collapse vertically (condensed headers, scroll).
    Compact,
    /// 360..640 logical px: reduced heroes, fewer stacked rows.
    Medium,
    /// >= 640 logical px: full vertical composition.
    Expanded,
}

/// Configurable height breakpoints for [`HeightClass`].
///
/// Defaults are content budgets, not device categories: a
/// typical shell needs a header (~48) plus a minimum hero
/// (~280) before anything scrolls, so below 360 the layout
/// must collapse; below 640 vertical rhythm is reduced.
/// Boundary behavior matches [`Breakpoints`]: values strictly
/// below a bound fall in the lower class, the bound itself
/// belongs to the higher class. `new` sanitizes invalid
/// bounds back to the defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeightBreakpoints {
    /// Heights below this are compact.
    pub compact_max_height: f32,
    /// Heights below this (and at/above the compact bound)
    /// are medium; heights at/above it are expanded.
    pub medium_max_height: f32,
}

impl Default for HeightBreakpoints {
    fn default() -> Self {
        Self {
            compact_max_height: 360.0,
            medium_max_height: 640.0,
        }
    }
}

impl HeightBreakpoints {
    pub const fn material3() -> Self {
        Self {
            compact_max_height: 360.0,
            medium_max_height: 640.0,
        }
    }

    pub fn new(compact_max_height: f32, medium_max_height: f32) -> Self {
        let defaults = Self::default();
        let compact = valid_bound(compact_max_height, defaults.compact_max_height);
        let medium = valid_bound(medium_max_height, defaults.medium_max_height);
        if medium <= compact {
            defaults
        } else {
            Self {
                compact_max_height: compact,
                medium_max_height: medium,
            }
        }
    }

    pub fn size_class(&self, height: f32) -> HeightClass {
        let height = clean(height);
        if height < self.compact_max_height {
            HeightClass::Compact
        } else if height < self.medium_max_height {
            HeightClass::Medium
        } else {
            HeightClass::Expanded
        }
    }

    /// True when `height` resolves to at least `class`.
    pub fn at_least(&self, height: f32, class: HeightClass) -> bool {
        self.size_class(height) >= class
    }
}

/// Aspect-ratio class of an available rect (`width / height`).
///
/// Classification only: actual layout must still respect the
/// real width/height constraints, not this label.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AspectClass {
    /// Ratio < 0.9.
    Portrait,
    /// Ratio in [0.9, 1.1].
    Square,
    /// Ratio in (1.1, 2.0).
    Landscape,
    /// Ratio >= 2.0 (ultrawide / panoramic).
    Ultrawide,
}

impl AspectClass {
    /// Classifies a width/height ratio. Non-finite or
    /// non-positive ratios (unknown space) classify as
    /// `Square`, the neutral label with no adaptation bias.
    pub fn from_ratio(ratio: f32) -> Self {
        if !ratio.is_finite() || ratio <= 0.0 {
            return AspectClass::Square;
        }
        if ratio < 0.9 {
            AspectClass::Portrait
        } else if ratio <= 1.1 {
            AspectClass::Square
        } else if ratio < 2.0 {
            AspectClass::Landscape
        } else {
            AspectClass::Ultrawide
        }
    }

    /// Classifies an available rect in logical pixels.
    /// A zero height with positive width is `Ultrawide`;
    /// a zero width with positive height is `Portrait`;
    /// a collapsed rect is `Square` (no adaptation bias).
    pub fn from_dimensions(width: f32, height: f32) -> Self {
        let width = clean(width);
        let height = clean(height);
        if width <= 0.0 && height <= 0.0 {
            return AspectClass::Square;
        }
        if height <= 0.0 {
            return AspectClass::Ultrawide;
        }
        if width <= 0.0 {
            return AspectClass::Portrait;
        }
        Self::from_ratio(width / height)
    }
}

/// The three classification axes of one available rect,
/// resolved together (see [`classify_container`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SizeClasses {
    pub width: SizeClass,
    pub height: HeightClass,
    pub aspect: AspectClass,
}

/// Classifies a container's constraints (container-relative
/// responsive behavior, KDX-R0.2 §11): a sidebar 300 logical
/// px wide inside a 1920 px window classifies compact even
/// though the window is expanded. Unbounded axes (e.g. height
/// inside a vertical scroll) classify conservatively: width
/// falls back to `Compact` only when the bound is a real
/// zero; an unbounded width is `Expanded`, an unbounded
/// height is `Expanded`, and aspect falls back to `Square`
/// unless both axes are bounded.
pub fn classify_container(
    constraints: &crate::BoxConstraints,
    width_breakpoints: &Breakpoints,
    height_breakpoints: &HeightBreakpoints,
) -> SizeClasses {
    let width = match constraints.max_width {
        Some(max) => width_breakpoints.size_class(max as f32),
        None => SizeClass::Expanded,
    };
    let height = match constraints.max_height {
        Some(max) => height_breakpoints.size_class(max as f32),
        None => HeightClass::Expanded,
    };
    let aspect = match (constraints.max_width, constraints.max_height) {
        (Some(w), Some(h)) => AspectClass::from_dimensions(w as f32, h as f32),
        _ => AspectClass::Square,
    };
    SizeClasses {
        width,
        height,
        aspect,
    }
}

/// Picks one of three values by the viewport's height class
/// (the vertical counterpart of [`pick`]).
pub fn pick_height<T>(
    viewport: &ViewportInfo,
    breakpoints: &HeightBreakpoints,
    compact: T,
    medium: T,
    expanded: T,
) -> T {
    match viewport.height_class(breakpoints) {
        HeightClass::Compact => compact,
        HeightClass::Medium => medium,
        HeightClass::Expanded => expanded,
    }
}

impl ViewportInfo {
    /// Height class of the *available* height under
    /// `breakpoints` (KDX-R0.2).
    pub fn height_class(&self, breakpoints: &HeightBreakpoints) -> HeightClass {
        breakpoints.size_class(self.available_height())
    }

    /// Aspect class of the available rect (KDX-R0.2).
    pub fn aspect_class(&self) -> AspectClass {
        AspectClass::from_dimensions(self.available_width(), self.available_height())
    }

    /// All three axes under the given breakpoints.
    pub fn size_classes(
        &self,
        width_breakpoints: &Breakpoints,
        height_breakpoints: &HeightBreakpoints,
    ) -> SizeClasses {
        SizeClasses {
            width: self.size_class(width_breakpoints),
            height: self.height_class(height_breakpoints),
            aspect: self.aspect_class(),
        }
    }
}

#[cfg(test)]
mod kdx_r0_classification_tests {
    use super::*;

    #[test]
    fn height_boundaries_are_deterministic() {
        let bp = HeightBreakpoints::default();
        assert_eq!(bp.size_class(359.9), HeightClass::Compact);
        assert_eq!(bp.size_class(360.0), HeightClass::Medium);
        assert_eq!(bp.size_class(639.9), HeightClass::Medium);
        assert_eq!(bp.size_class(640.0), HeightClass::Expanded);
        assert_eq!(bp.size_class(0.0), HeightClass::Compact);
        assert_eq!(bp.size_class(f32::NAN), HeightClass::Compact);
    }

    #[test]
    fn invalid_height_bounds_fall_back_to_defaults() {
        assert_eq!(
            HeightBreakpoints::new(-1.0, f32::NAN),
            HeightBreakpoints::default()
        );
        assert_eq!(
            HeightBreakpoints::new(500.0, 400.0),
            HeightBreakpoints::default(),
            "unordered bounds sanitize to defaults"
        );
        let custom = HeightBreakpoints::new(300.0, 500.0);
        assert_eq!(custom.compact_max_height, 300.0);
        assert_eq!(custom.size_class(299.0), HeightClass::Compact);
        assert_eq!(custom.size_class(300.0), HeightClass::Medium);
    }

    #[test]
    fn aspect_boundaries_are_deterministic() {
        assert_eq!(AspectClass::from_ratio(0.89), AspectClass::Portrait);
        assert_eq!(AspectClass::from_ratio(0.9), AspectClass::Square);
        assert_eq!(AspectClass::from_ratio(1.1), AspectClass::Square);
        assert_eq!(AspectClass::from_ratio(1.1001), AspectClass::Landscape);
        assert_eq!(AspectClass::from_ratio(1.999), AspectClass::Landscape);
        assert_eq!(AspectClass::from_ratio(2.0), AspectClass::Ultrawide);
        assert_eq!(AspectClass::from_ratio(f32::NAN), AspectClass::Square);
        assert_eq!(AspectClass::from_ratio(-2.0), AspectClass::Square);
        assert_eq!(AspectClass::from_dimensions(0.0, 0.0), AspectClass::Square);
        assert_eq!(
            AspectClass::from_dimensions(100.0, 0.0),
            AspectClass::Ultrawide
        );
        assert_eq!(
            AspectClass::from_dimensions(0.0, 100.0),
            AspectClass::Portrait
        );
    }

    #[test]
    fn container_classification_is_relative_to_the_container() {
        let wb = Breakpoints::default();
        let hb = HeightBreakpoints::default();
        // Narrow sidebar inside a huge window: compact width,
        // expanded (unbounded) height, neutral aspect.
        let sidebar = crate::BoxConstraints {
            min_width: 0,
            max_width: Some(300),
            min_height: 0,
            max_height: None,
        };
        let classes = classify_container(&sidebar, &wb, &hb);
        assert_eq!(classes.width, SizeClass::Compact);
        assert_eq!(classes.height, HeightClass::Expanded);
        assert_eq!(classes.aspect, AspectClass::Square);

        // Short-but-wide header band: expanded width, compact
        // height, ultrawide aspect.
        let band = crate::BoxConstraints {
            min_width: 0,
            max_width: Some(1200),
            min_height: 0,
            max_height: Some(350),
        };
        let classes = classify_container(&band, &wb, &hb);
        assert_eq!(classes.width, SizeClass::Expanded);
        assert_eq!(classes.height, HeightClass::Compact);
        assert_eq!(classes.aspect, AspectClass::Ultrawide);
    }

    #[test]
    fn viewport_height_and_aspect_use_available_size() {
        let vp = ViewportInfo::new(1200.0, 350.0, 1.0);
        assert_eq!(
            vp.height_class(&HeightBreakpoints::default()),
            HeightClass::Compact
        );
        assert_eq!(vp.aspect_class(), AspectClass::Ultrawide);
        let tall = ViewportInfo::new(350.0, 1200.0, 2.0);
        assert_eq!(tall.aspect_class(), AspectClass::Portrait);
        assert_eq!(
            tall.height_class(&HeightBreakpoints::default()),
            HeightClass::Expanded
        );
    }
}
