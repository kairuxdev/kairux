//! Declarative vocabulary over Kairux's tree and layout.
//!
//! # Model (Phase 8.1)
//!
//! Widgets are *by-value constructors* that translate to the
//! existing `View`/`Content` with `build(self) -> View`: there
//! is no second persistent tree, no reconciliation, and no
//! `Box<dyn Widget>`. Composition is by ownership: each
//! `child(...)` consumes the child widget (or an already
//! built `View`) and moves it into the final tree; insertion
//! order is draw and layout order. Conditional composition
//! is ordinary Rust (`if`, iterators, `Option`): no macros
//! are needed.
//!
//! The [`Widget`] trait exists so `child`/`children` accept
//! any widget (including `View` itself and custom user
//! components) with static dispatch, without requiring
//! prior conversions. The earlier functional constructors
//! (`column`, `button`, `vertical_scroll`, …) are kept as
//! compatible API and are exactly what the builders invoke.
//!
//! Builders apply their modifiers in a fixed order
//! documented in `modifiers` — a single semantics, that of
//! `View` — and only expose properties the engine
//! represents today.
//!
//! ```text
//! Column::new().spacing(16).padding(24)
//!     .child(Text::new("Hello, Kairux").size(32.0).weight(FontWeight::Bold))
//!     .child(Button::new("Incrementar").id(INCREMENT))
//!     .build()
//! ```
use crate::{Color, Content, HorizontalAlignment, TextStyle, VerticalAlignment, View};
pub use crate::{button, column, row, row_or_column, vertical_scroll};

/// A declarative constructor that translates to a `View`.
///
/// `build` consumes the widget by value (ownership): there
/// is no cloning and no retained state. A custom component
/// only needs to implement this trait; it can also be a
/// function returning a `View`, directly insertable.
pub trait Widget {
    fn build(self) -> View;

    /// Context-aware build (Phase M01, ADR-001): defaults
    /// to the pure `build`. Widgets that read build-time
    /// snapshots (hover/focus, local constraints) override
    /// this instead of growing a second entry point, and
    /// containers reach it through `CtxWidget`.
    fn build_with_context(self, _ctx: &mut BuildContext) -> View
    where
        Self: Sized,
    {
        self.build()
    }
}

/// An already-built `View` is a trivial widget: it allows
/// mixing functional and declarative views among the same
/// children.
impl Widget for View {
    fn build(self) -> View {
        self
    }
}

/// A widget that builds against the live `BuildContext`
/// (Phase M01 component contract, API-13/UI-04).
///
/// Pure widgets ([`Widget`]) build through the blanket
/// impl below; stateful widgets build through their
/// existing `build(ctx)` entry points. Containers accept
/// both through `child()` (pure) and `child_ctx(ctx, …)`
/// (context-aware), so stateful controls compose inside
/// any container without manual pre-building:
///
/// ```ignore
/// fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
///     Column::new()
///         .child(Text::new("Level"))
///         .child_ctx(ctx, Slider::new(key, ButtonId(1)))
///         .build()
/// }
/// ```
///
/// The context is threaded explicitly at the insertion
/// point — no type erasure, no deferred thunks, no second
/// tree: `build_with_context` runs exactly when the
/// inherent/trait `build(ctx)` would have run in the old
/// manual pattern. See `docs/modernization/component-contract.md`
/// (ADR-001) for the rejected alternatives.
pub trait CtxWidget {
    fn build_with_context(self, ctx: &mut BuildContext) -> View;
}

impl<T: Widget> CtxWidget for T {
    fn build_with_context(self, ctx: &mut BuildContext) -> View {
        Widget::build_with_context(self, ctx)
    }
}

/// Manual `CtxWidget` impls for widgets with inherent
/// `build(ctx)` entry points (stateful controls and the
/// animated family): each delegates to its existing
/// build, preserving state-claiming order exactly. A
/// blanket impl over `StatefulWidget` was rejected by
/// coherence (E0119 against the `Widget` blanket above);
/// see ADR-001 in `docs/modernization/component-contract.md`.
macro_rules! ctx_widget {
    ($($t:ty),+ $(,)?) => {
        $(impl CtxWidget for $t {
            fn build_with_context(self, ctx: &mut BuildContext) -> View {
                self.build(ctx)
            }
        })+
    };
}

ctx_widget!(
    Slider,
    TextField,
    Checkbox,
    Switch,
    RadioGroup,
    SelectableChip,
    ExpandableTile,
    CounterWidget,
    VirtualList,
    AnimatedContainer,
    AnimatedOpacity,
    AnimatedSize,
    AnimatedPadding,
    AnimatedTranslation,
    AnimatedSwitcher,
    Focusable,
    Tooltip
);

/// Proportional text with an explicit style; alias of `crate::typography`.
pub fn text(value: impl Into<String>, style: TextStyle, color: Color) -> View {
    crate::typography(value, style, color)
}

mod adaptive_layout;
mod align;
pub mod inspector;
pub use inspector::{
    InspectorConstraints, InspectorNode, InspectorSnapshot, InspectorTransform, RegionCount,
    RuntimeSnapshot, ScopeCount,
};
mod animation;
mod appbar;
mod avatar;
mod badge;
mod button;
mod card;
mod center;
mod checkbox;
mod chip;
mod column;
mod constrained;
mod container;
mod counter;
mod custom;
mod data_table;
mod dialog;
mod divider;
mod expandable;
mod feedback;
mod flex;
mod focusable;
mod gallery;
mod gesture_detector;
mod key;
mod layout_builder;
mod list_tile;
pub mod modifiers;
mod navigation;
mod overlay;
mod padding;
mod progress;
mod radio;
mod reactive;
mod responsive;
mod safe_area;
mod scroll;
mod semantics;
mod sized_box;
mod skeleton;
mod slider;
mod spatial_view;
mod stack;
mod state;
mod style;
mod switch;
mod toast;
mod tooltip;
mod virtual_list;
mod wrap;
pub(crate) use style::logical_px;
mod text;
mod textfield;

pub use adaptive_layout::{
    AdaptiveGrid, AspectRatio, Responsive, adaptive_grid_columns, aspect_contain_size,
};
pub use align::Align;
pub use animation::{
    AnimStatus, AnimatedContainer, AnimatedOpacity, AnimatedPadding, AnimatedSize,
    AnimatedSwitcher, AnimatedTranslation, AnimationController, AnimationSpec, Curve, Interpolate,
    Repeat, SwitchTransition, Transition, Tween, transition_pair,
};
pub use appbar::AppBar;
pub use avatar::Avatar;
pub use badge::Badge;
pub use button::Button;
pub use card::Card;
pub use center::{Center, center};
pub use checkbox::Checkbox;
pub use chip::{Chip, SelectableChip};
pub use column::{Column, Row};
pub use constrained::ConstrainedBox;
pub use container::Container;
pub use counter::{CounterState, CounterWidget};
pub use custom::Custom;
pub use data_table::{DataColumn, DataTable, DataTableState, SortDirection};
pub use dialog::{Dialog, DialogAction};
pub use divider::Divider;
pub use expandable::ExpandableTile;
pub use feedback::{Alert, AlertSeverity, EmptyState};
pub use flex::{Expanded, Flexible, FlexibleFit, Spacer};
pub use focusable::Focusable;
pub use gallery::{GALLERY_COUNTER_IDS, GALLERY_TILE_ID, component_gallery};
pub use key::WidgetKey;
pub use layout_builder::LayoutBuilder;
pub use list_tile::ListTile;
pub use modifiers::ViewModifiers;
pub use navigation::{
    Bindings, Get, GetPage, NavKind, NavTransition, Navigator, RoutePreservation, RouterHost,
    SWIPE_COMMIT_MIN_PROGRESS, SWIPE_COMMIT_PROGRESS, SWIPE_COMMIT_VELOCITY, SwipeBackHandle,
    bind_navigator_back, route_key, swipe_back_detector,
};
pub use overlay::{
    OverlayEntry, OverlayId, OverlayKind, OverlayStack, OverlayView, overlay_host,
    overlay_host_animated,
};
pub use padding::Padding;
pub use progress::{CircularProgress, LinearProgressIndicator};
pub use radio::{RadioGroup, RadioState};
pub use reactive::{Computed, Signal, SignalSource, Subscription};
pub use responsive::{
    AspectClass, Breakpoints, HeightBreakpoints, HeightClass, Orientation, SizeClass, SizeClasses,
    ViewportInfo, WindowInsets, classify_container, pick, pick as pick_size_class, pick_height,
};
pub use safe_area::SafeArea;
pub use scroll::VerticalScroll;
pub use skeleton::Skeleton;
pub use slider::{Slider, SliderState};
pub use stack::{Positioned, Stack};
pub use switch::Switch;
pub use toast::Toast;
pub use wrap::Wrap;
mod scroll_bar;
mod scroll_view;
mod search_field;
mod segmented;
mod select;
mod transform;
pub(crate) use gesture_detector::GestureCallbackKind;
pub use gesture_detector::{GestureDetector, GestureEvent};
pub use scroll_bar::ScrollBar;
pub use scroll_view::{ScrollActivityState, ScrollController, ScrollMetrics, ScrollView};
pub(crate) use scroll_view::{ScrollCommand, ScrollControllerInner};
pub use semantics::{
    AccessibilityRole, SemanticsAction, SemanticsActions, SemanticsDesc, SemanticsId,
    SemanticsLive, SemanticsNode, SemanticsRange, SemanticsScroll, SemanticsValue,
};
pub(crate) use semantics::{SemanticsActionCall, semantics_id};
pub use sized_box::SizedBox;
pub use spatial_view::SpatialView;
pub(crate) use state::{
    BackBinding, BuildOutcome, ButtonBinding, DetectorRegistration, GestureBinding, KeyBinding,
    OwnedSubscription, PointerBinding, RegisteredOverlay, RetainedRegion, TextBinding,
    ValueBinding, dependency_owners_from, regions_from_outcome,
};
pub use state::{
    BuildContext, DiagnosticsInfo, PointerPhase, PointerSample, StateError, StateStore,
    StatefulWidget, TextSnapshot,
};
pub use style::{
    ButtonParts, ButtonTemplate, CardTemplate, CheckboxTemplate, ComponentStyle, ComponentVariant,
    ControlState, DANGER_BACKGROUND, DANGER_CONTENT, DefaultButtonTemplate, DefaultCardTemplate,
    DefaultListTileTemplate, DefaultTextFieldTemplate, DefaultToggleTemplate, ListTileParts,
    ListTileTemplate, ResolvedStyle, StackedButtonTemplate, SwitchTemplate, TextFieldParts,
    TextFieldTemplate, ToggleParts, resolve_control_style, state_style, token_style, variant_style,
};
pub use text::Text;
pub use tooltip::{TOOLTIP_DELAY, Tooltip};
pub use transform::Transform;
pub use virtual_list::{
    StateRetention, VirtualList, VirtualListState, VirtualWindow, visible_range,
};
mod icon;
mod image;
mod surface;
pub use icon::{Icon, IconButton, IconGlyph};
pub use image::{Image, RgbImage};
pub use search_field::SearchField;
pub use segmented::{SegmentedControl, SegmentedOption, SegmentedState};
pub use select::{Select, SelectOption, SelectState};
pub use surface::{Surface, SurfaceTone};
pub use textfield::{
    FormValidator, TextField, TextFieldState, ValidationTiming, max_length_validator,
    min_length_validator, required_validator, sanitize, sanitize_for_mode, sanitize_multiline,
};

/// Decoratable container with the `View` modifiers.
pub fn container(child: View) -> View {
    column([child]).stretch()
}

/// Reserves optional dimensions. With `None`, uses the child's size on that axis.
pub fn sized_box(width: Option<usize>, height: Option<usize>, child: Option<View>) -> View {
    View::new(Content::Box {
        child: Box::new(child.unwrap_or_else(|| column([]))),
        width: crate::core::pack_len(width),
        height: crate::core::pack_len(height),
        min_width: crate::core::pack_len(None),
        max_width: crate::core::pack_len(None),
        min_height: crate::core::pack_len(None),
        max_height: crate::core::pack_len(None),
        halign: HorizontalAlignment::Start,
        valign: VerticalAlignment::Start,
    })
}

/// Requests a share of the remaining main-axis space.
pub fn expanded(child: View) -> View {
    child.flex(1)
}

/// Reveals the child vertically without changing its measured width. Siblings
/// are laid out with the revealed height and hidden content stays out of clicks.
pub fn reveal(progress: u16, child: View) -> View {
    View::new(Content::Reveal(progress, Box::new(child)))
}
