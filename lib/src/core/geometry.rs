//! Layout-orientation geometric primitives.
//!
//! Today the only geometric concept shared between the
//! declarative representation (`core::view`) and layout
//! (`frame`) is a container's main axis. There are no public
//! point or rectangle types: the engine works with integer
//! logical pixels and private painting rectangles.

/// Distribution of children along the main axis of
/// a stack when there is spare space (with no `flex` consuming it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MainAxisAlignment {
    /// Packed at the start (historical behavior).
    #[default]
    Start,
    /// Centered group; the odd remainder stays at the end.
    Center,
    /// Packed at the end.
    End,
    /// Space between children; with one child it is equivalent to `Start`.
    SpaceBetween,
    /// Space around each child (half on each side).
    SpaceAround,
    /// Equal spaces between and around the children.
    SpaceEvenly,
}

/// Position of each child on the cross axis of a stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CrossAxisAlignment {
    /// At the start (historical behavior without `stretch`).
    #[default]
    Start,
    /// Centered on the cross axis.
    Center,
    /// At the end of the cross axis.
    End,
    /// Stretched across the whole cross axis (= `View::stretch`).
    Stretch,
}

/// Horizontal alignment of a child within a box (`Align`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HorizontalAlignment {
    #[default]
    Start,
    Center,
    End,
}

/// Vertical alignment of a child within a box (`Align`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VerticalAlignment {
    #[default]
    Start,
    Center,
    End,
}

/// Size constraints in logical pixels for a container.
///
/// `None` on a maximum means "no explicit limit" (the
/// size is decided by the child or the available space), never an
/// arithmetic infinity: resolutions are saturating.
/// Impossible ranges (`max < min`) are resolved in the
/// constructor by normalizing the maximum up to the minimum (the
/// minimum wins), so an instance built with `new` always satisfies
/// `min ≤ max` when there is a maximum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoxConstraints {
    pub min_width: usize,
    pub max_width: Option<usize>,
    pub min_height: usize,
    pub max_height: Option<usize>,
}

impl Default for BoxConstraints {
    fn default() -> Self {
        Self::unbounded()
    }
}

impl BoxConstraints {
    /// Builds while normalizing impossible ranges (the minimum wins).
    pub fn new(
        min_width: usize,
        max_width: Option<usize>,
        min_height: usize,
        max_height: Option<usize>,
    ) -> Self {
        Self {
            min_width,
            max_width: max_width.map(|max| max.max(min_width)),
            min_height,
            max_height: max_height.map(|max| max.max(min_height)),
        }
    }

    /// No minimums or maximums: the content decides the size.
    pub fn unbounded() -> Self {
        Self {
            min_width: 0,
            max_width: None,
            min_height: 0,
            max_height: None,
        }
    }

    /// Exact size on both axes.
    pub fn exact(width: usize, height: usize) -> Self {
        Self {
            min_width: width,
            max_width: Some(width),
            min_height: height,
            max_height: Some(height),
        }
    }

    /// Maximums only (minimums at zero).
    pub fn max(max_width: usize, max_height: usize) -> Self {
        Self::new(0, Some(max_width), 0, Some(max_height))
    }

    /// Clamp `value` to `[min_width, max_width]`, saturating.
    pub fn clamp_width(&self, value: usize) -> usize {
        let value = match self.max_width {
            Some(max) => value.min(max),
            None => value,
        };
        value.max(self.min_width)
    }

    /// Clamp `value` to `[min_height, max_height]`, saturating.
    pub fn clamp_height(&self, value: usize) -> usize {
        let value = match self.max_height {
            Some(max) => value.min(max),
            None => value,
        };
        value.max(self.min_height)
    }

    pub fn is_width_exact(&self) -> bool {
        self.max_width == Some(self.min_width)
    }

    pub fn is_height_exact(&self) -> bool {
        self.max_height == Some(self.min_height)
    }

    /// Removes fixed padding from both axes (saturating,
    /// ranges re-normalized so `min <= max` still holds and
    /// an exact size stays exact at the reduced value).
    pub fn deflate(self, horizontal: usize, vertical: usize) -> Self {
        Self::new(
            self.min_width.saturating_sub(horizontal),
            self.max_width.map(|max| {
                max.saturating_sub(horizontal)
                    .max(self.min_width.saturating_sub(horizontal))
            }),
            self.min_height.saturating_sub(vertical),
            self.max_height.map(|max| {
                max.saturating_sub(vertical)
                    .max(self.min_height.saturating_sub(vertical))
            }),
        )
    }
}

/// Per-side padding in logical pixels (Phase 07H.2).
///
/// Used as the minimum padding of `SafeArea` sides and as a
/// general asymmetric-inset value. Unlike `WindowInsets`
/// (host-reported, fractional), these are app-chosen minimums
/// in whole logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EdgePadding {
    pub left: usize,
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
}

impl EdgePadding {
    pub const ZERO: Self = Self {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };

    pub const fn new(left: usize, top: usize, right: usize, bottom: usize) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn all(value: usize) -> Self {
        Self {
            left: value,
            top: value,
            right: value,
            bottom: value,
        }
    }

    pub const fn symmetric(horizontal: usize, vertical: usize) -> Self {
        Self {
            left: horizontal,
            top: vertical,
            right: horizontal,
            bottom: vertical,
        }
    }

    pub fn horizontal_total(&self) -> usize {
        self.left.saturating_add(self.right)
    }

    pub fn vertical_total(&self) -> usize {
        self.top.saturating_add(self.bottom)
    }

    pub fn is_zero(&self) -> bool {
        *self == Self::ZERO
    }
}

/// System-bar insets of the window, in logical pixels:
/// areas of the window outside the frame's drawable area
/// (status bar, navigation bar, ...).
///
/// Moved here from `widgets::responsive` in Phase M01
/// (ARQ-03) so the engine can thread unconsumed insets
/// through measurement without depending on widgets; the
/// old path remains as a re-export shim.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WindowInsets {
    pub top: f32,
    pub left: f32,
    pub bottom: f32,
    pub right: f32,
}

/// A length that is finite and not negative.
pub(crate) fn clean_length(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

impl WindowInsets {
    pub const ZERO: Self = Self {
        top: 0.0,
        left: 0.0,
        bottom: 0.0,
        right: 0.0,
    };

    pub fn horizontal(&self) -> f32 {
        (clean_length(self.left) + clean_length(self.right)).max(0.0)
    }

    pub fn vertical(&self) -> f32 {
        (clean_length(self.top) + clean_length(self.bottom)).max(0.0)
    }

    pub fn is_empty(&self) -> bool {
        self.horizontal() == 0.0 && self.vertical() == 0.0
    }

    /// Per-side saturating subtraction (Phase 07H.2):
    /// the part of these insets *not* already consumed by
    /// a host frame rect or an ancestor `SafeArea`, so
    /// nested safe areas never pad twice for the same
    /// system-bar area.
    pub fn saturating_sub(&self, consumed: WindowInsets) -> Self {
        Self {
            top: (clean_length(self.top) - clean_length(consumed.top)).max(0.0),
            left: (clean_length(self.left) - clean_length(consumed.left)).max(0.0),
            bottom: (clean_length(self.bottom) - clean_length(consumed.bottom)).max(0.0),
            right: (clean_length(self.right) - clean_length(consumed.right)).max(0.0),
        }
    }
}

/// Per-side fractional insets alias (Phase M03, ADR-L3):
/// named `Insets` in the public vocabulary; the canonical
/// type remains [`WindowInsets`] (system-bar areas). Layout
/// padding is a separate concept ([`EdgePadding`] minimums
/// and uniform `View::padding`); keyboard occlusion is a
/// distinct `ViewportInfo` metric, never folded into insets
/// except at the SafeArea boundary (07H.2 contract).
pub type Insets = WindowInsets;

/// A dimension along one axis (Phase M03, ADR-L1).
///
/// - `Auto` — intrinsic size (the historical default when
///   no dimension setter was called).
/// - `Fixed(px)` — fractional logical pixels, resolved to
///   whole logical px at measure time by rounding
///   (half away from zero, `f32::round`).
/// - `Fill` — take the reference size (the parent's offered
///   max on that axis when bounded, intrinsic otherwise);
///   inside a flex parent it also weighs as flex 1 tight.
/// - `Percent(fraction)` — fraction of the reference size
///   (`1.0` = 100%); with an unbounded reference it behaves
///   as `Auto`.
///
/// Sanitization (documented, not silent): negative,
/// `NaN` and infinite inputs clamp to `0.0` in the
/// constructors and `From` conversions. Percentages above
/// `1.0` are legal (overflow is reported, never clipped
/// away silently).
///
/// `ui!` literal policy (M02 grammar, decided in M03): a
/// bare numeric literal (`120.0` or `120`) means
/// `Fixed`; the keywords `Fill`/`Auto` and `Percent(v)` map
/// directly. The macro parser will *reject* negative/NaN
/// literals at compile time; the clamping here is the
/// programmatic-API defense.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Length {
    #[default]
    Auto,
    Fixed(f32),
    Fill,
    Percent(f32),
}

impl Length {
    pub const AUTO: Self = Self::Auto;
    pub const FILL: Self = Self::Fill;

    /// Fixed logical pixels (fractional allowed;
    /// sanitized per the type docs).
    pub fn fixed(value: f32) -> Self {
        Self::Fixed(clean_length(value))
    }

    /// Fraction (`1.0` = 100%) of the reference size.
    pub fn percent(fraction: f32) -> Self {
        Self::Percent(clean_length(fraction))
    }

    /// Resolves against `reference` (the offered max on
    /// this axis, `None` when unbounded), falling back to
    /// `intrinsic` for `Auto` and for `Fill`/`Percent`
    /// without a reference. Result is whole logical px.
    pub fn resolve_px(self, reference: Option<usize>, intrinsic: usize) -> usize {
        fn round_px(value: f32) -> usize {
            if !value.is_finite() || value <= 0.0 {
                0
            } else {
                value.round().min(usize::MAX as f32) as usize
            }
        }
        match self {
            Self::Auto => intrinsic,
            Self::Fixed(value) => round_px(clean_length(value)),
            Self::Fill => reference.unwrap_or(intrinsic),
            Self::Percent(fraction) => match reference {
                Some(reference) => round_px(reference as f32 * clean_length(fraction)),
                None => intrinsic,
            },
        }
    }
}

impl From<usize> for Length {
    fn from(value: usize) -> Self {
        Self::Fixed(value as f32)
    }
}

impl From<u32> for Length {
    fn from(value: u32) -> Self {
        Self::Fixed(value as f32)
    }
}

impl From<i32> for Length {
    fn from(value: i32) -> Self {
        Self::fixed(value as f32)
    }
}

impl From<f32> for Length {
    fn from(value: f32) -> Self {
        Self::fixed(value)
    }
}

impl From<f64> for Length {
    fn from(value: f64) -> Self {
        Self::fixed(value as f32)
    }
}

/// What happens when a node's content exceeds the rect the
/// layout allocated for it (Phase 07H.2 overflow policies).
///
/// - `Visible` (default, historical behavior): overflow
///   paints outside the allocated rect, subject only to
///   ancestor clips (Box/Scroll/Reveal/viewport). The debug
///   overflow inspector reports it.
/// - `Clip`: the subtree is clipped to the allocated rect;
///   the inspector still reports the clipped amount.
/// - `Allow`: overflow paints outside and is never reported
///   (intentional bleed, badges, caret/extensions).
///
/// Scrollable content is not overflow: nodes inside a
/// `VerticalScroll` are exempt from reporting, as are
/// overlay-stack layers above the base.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverflowPolicy {
    #[default]
    Visible,
    Clip,
    Allow,
}

/// Main axis along which children are laid out.
#[derive(Clone, Copy)]
pub(crate) enum Axis {
    Horizontal,
    Vertical,
}

impl Axis {
    /// Reorders `(along, across)` according to the axis.
    pub(crate) fn orient(self, along: usize, across: usize) -> (usize, usize) {
        match self {
            Self::Horizontal => (along, across),
            Self::Vertical => (across, along),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orient_maps_along_and_across() {
        assert_eq!(Axis::Horizontal.orient(10, 3), (10, 3));
        assert_eq!(Axis::Vertical.orient(10, 3), (3, 10));
    }

    #[test]
    fn length_resolution_and_sanitization() {
        // Bounded reference.
        assert_eq!(Length::AUTO.resolve_px(Some(200), 33), 33);
        assert_eq!(Length::fixed(10.4).resolve_px(Some(200), 33), 10);
        assert_eq!(Length::fixed(10.5).resolve_px(Some(200), 33), 11);
        assert_eq!(Length::FILL.resolve_px(Some(200), 33), 200);
        assert_eq!(Length::percent(0.25).resolve_px(Some(200), 33), 50);
        assert_eq!(Length::percent(1.5).resolve_px(Some(200), 33), 300);
        // Unbounded reference: Fill/Percent fall back to intrinsic.
        assert_eq!(Length::FILL.resolve_px(None, 33), 33);
        assert_eq!(Length::percent(0.5).resolve_px(None, 33), 33);
        // Sanitization: negative/NaN/infinite clamp to 0.
        assert_eq!(Length::fixed(-4.0).resolve_px(Some(200), 33), 0);
        assert_eq!(Length::fixed(f32::NAN).resolve_px(Some(200), 33), 0);
        assert_eq!(Length::fixed(f32::INFINITY).resolve_px(Some(200), 33), 0);
        assert_eq!(Length::percent(f32::NAN).resolve_px(Some(200), 33), 0);
        // Conversions.
        assert_eq!(Length::from(12usize), Length::Fixed(12.0));
        assert_eq!(Length::from(12.5f32), Length::Fixed(12.5));
        assert_eq!(Length::from(-3i32), Length::Fixed(0.0));
    }
}
