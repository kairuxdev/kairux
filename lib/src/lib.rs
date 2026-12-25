// So `ui!` expansions (`::kairux::widgets::...`) also
// resolve when used inside this crate itself (Phase M02
// hygiene). Renamed external dependencies remain a
// documented limitation of the absolute-path emission.
extern crate self as kairux;

pub mod app;
pub mod colors;
pub mod core;
pub mod engine;
pub mod live_layout;
pub mod runtime;

mod state;

pub mod editing;
pub mod gallery;
pub mod material;
pub mod typography;
pub mod widgets;

#[cfg(target_os = "linux")]
#[path = "../../platforms/linux/mod.rs"]
pub mod linux;

#[cfg(target_os = "macos")]
#[path = "../../platforms/macos/mod.rs"]
pub mod macos;

#[cfg(target_os = "windows")]
#[path = "../../platforms/windows/mod.rs"]
pub mod windows;

// Pure Win32 input translation (WIN-01): compiled on
// Windows for the host and under test on every host so
// its rules are unit-verified without a Windows machine.
#[cfg(any(target_os = "windows", test))]
#[path = "../../platforms/windows/input.rs"]
pub(crate) mod windows_input;

pub use app::launch as run_app;
pub use app::{App, AppError, Home, launch_async, run_async};
pub use core::camera::{Camera, CameraDerived, CameraGenerations, CameraProjection, Viewport};
pub use core::spatial::{
    Aabb3d, Affine3D, BoundingSphere, Frustum, FrustumClass, Mat3, Mat4, Plane3D, Quat, Ray3D,
    Trs3, Vec3, Vec4,
};
pub(crate) use core::{Axis, Content, Flow};
pub use core::{
    BlendMode, Bounds, BoxConstraints, Brush, ButtonId, Color, ColorA, CrossAxisAlignment,
    CustomPaint, Decomposed2D, EdgePadding, FillRule, GradientStop, HorizontalAlignment,
    ImageFilter, Insets, LayerOptions, Length, MainAxisAlignment, OpacityMask, OverflowPolicy,
    Paint, PaintSink, PaintStyle, Path, Point, Premultiplied, Rect, ScrollDirection, ScrollId,
    ScrollPhysics, Size, StrokeCap, StrokeJoin, StrokeSpace, Transform2D, TransformOrigin, Vector,
    VerticalAlignment, View, button, column, horizontal_scroll, row, row_or_column, scroll_view,
    transform_view, vertical_scroll,
};
pub use core::{
    InstanceId, Joint, MAX_JOINTS, MAX_LIGHTS, MAX_TEXTURE_SIDE, MeshBounds, MeshData, MeshError,
    MeshId, PickBudgets, PickHit, PickReport, PickStatus, PrepareStats, PreparedInstance,
    PreparedScene, SceneError, SceneGenerations, SpatialInstance, SpatialLight, SpatialMaterial,
    SpatialPlacement, SpatialResources, SpatialScene, SpatialSkeleton, SpatialTexture, TextureId,
    TextureWrap, VertexJoints,
};
pub use editing::{EditError, TextEditingController, TextSelection};
pub use engine::{
    BackendPreference, Frame, FrameStats, GpuInfo, LayoutDebugConfig, NativeSurface, OverflowAxis,
    OverflowReport, PresentMode, VectorRasterMode,
};
/// The `ui!` declarative view compiler and the `app!`
/// Flutter-style application declaration (Phase M02,
/// std-only proc-macro in `kairux-macros`). Also available
/// through the prelude.
pub use kairux_macros::{app, ui};
pub use material::MaterialTheme;
/// The design-system theme type. Today this is
/// `MaterialTheme` (the only implemented system); the
/// generic `Theme` trait/system split is M07 work — see
/// `docs/modernization/public-api-spec.md` §Themes.
pub use material::MaterialTheme as Theme;
pub use runtime::{
    AppConfig, Application, AsyncValue, CancellationToken, CursorKind, DEFAULT_LOCALE,
    DensitySource, KeyChord, KeyCode, KeyModifiers, PointerDevice, Runtime, ServiceRegistry,
    SurfaceMetrics, TaskHandle, TaskHub, normalize_locale,
};
pub use state::State;
pub use typography::{
    FontFamily, FontStyle, FontWeight, FontWidth, TextAlign, TextStyle, TextWrap,
};
pub use widgets::Transition;
pub use widgets::{
    AccessibilityRole, AdaptiveGrid, Alert, AlertSeverity, Align, AnimStatus, AnimatedContainer,
    AnimatedOpacity, AnimatedPadding, AnimatedSize, AnimatedSwitcher, AnimatedTranslation,
    AnimationController, AnimationSpec, AppBar, AspectClass, AspectRatio, Avatar, Badge,
    Breakpoints, BuildContext, Button, ButtonParts, ButtonTemplate, Card, CardTemplate, Center,
    Checkbox, CheckboxTemplate, Chip, CircularProgress, Column, ComponentStyle, ComponentVariant,
    Computed, ConstrainedBox, Container, ControlState, CounterState, CounterWidget, CtxWidget,
    Curve, DANGER_BACKGROUND, DANGER_CONTENT, DataColumn, DataTable, DataTableState,
    DefaultButtonTemplate, DefaultCardTemplate, DefaultListTileTemplate, DefaultTextFieldTemplate,
    DefaultToggleTemplate, DiagnosticsInfo, Dialog, DialogAction, Divider, EmptyState,
    ExpandableTile, Expanded, Flexible, FlexibleFit, FormValidator, HeightBreakpoints, HeightClass,
    Icon, IconButton, IconGlyph, InspectorConstraints, InspectorNode, InspectorSnapshot,
    InspectorTransform, Interpolate, LayoutBuilder, LinearProgressIndicator, ListTile,
    ListTileParts, ListTileTemplate, NavKind, NavTransition, Navigator, Orientation, OverlayEntry,
    OverlayId, OverlayKind, OverlayStack, OverlayView, Padding, Positioned, RadioGroup, RadioState,
    RegionCount, Repeat, ResolvedStyle, Responsive, Row, RuntimeSnapshot, SafeArea, ScopeCount,
    SearchField, SegmentedControl, SegmentedOption, SegmentedState, Select, SelectOption,
    SelectState, SelectableChip, SemanticsAction, SemanticsActions, SemanticsDesc, SemanticsId,
    SemanticsLive, SemanticsNode, SemanticsRange, SemanticsScroll, SemanticsValue, Signal,
    SignalSource, SizeClass, SizeClasses, SizedBox, Skeleton, Slider, SliderState, SortDirection,
    Spacer, SpatialView, Stack, StackedButtonTemplate, StateError, StateRetention, StateStore,
    StatefulWidget, Subscription, Surface, SurfaceTone, Switch, SwitchTemplate, SwitchTransition,
    Text, TextField, TextFieldParts, TextFieldState, TextFieldTemplate, Toast, ToggleParts,
    Tooltip, Tween, ValidationTiming, VerticalScroll, ViewportInfo, VirtualList, VirtualListState,
    Widget, WidgetKey, WindowInsets, Wrap, adaptive_grid_columns, aspect_contain_size,
    classify_container, component_gallery, max_length_validator, min_length_validator,
    overlay_host, overlay_host_animated, pick, pick_height, pick_size_class, required_validator,
    resolve_control_style, sanitize, sanitize_for_mode, sanitize_multiline, state_style,
    token_style, transition_pair, variant_style,
};

/// Curated application surface (Phase M01, §3): everything
/// needed to write a conventional app with one import.
/// Advanced/extensibility APIs stay in their `kairux::*`
/// modules; diagnostics stay in [`debug`].
pub mod prelude {
    pub use crate::BackendPreference;
    pub use crate::Theme;
    pub use crate::app::{App, AppError, Home, launch_async, run_async};
    pub use crate::colors::Colors;
    pub use crate::core::{BoxConstraints, EdgePadding, Insets, Length, OverflowPolicy};
    pub use crate::material::{MaterialApp, MaterialTheme, Scaffold};
    pub use crate::runtime::{
        AppConfig, Application, Bindings, CursorKind, DEFAULT_LOCALE, KeyChord, KeyCode,
        KeyModifiers, PointerDevice, PointerId, Runtime, ServiceRegistry, SurfaceMetrics,
        normalize_locale,
    };
    pub use crate::typography::{FontFamily, FontWeight, TextAlign, TextStyle, TextWrap};
    pub use crate::widgets::{
        AdaptiveGrid, Align, AppBar, AspectClass, AspectRatio, Breakpoints, BuildContext, Button,
        Card, Center, Column, Computed, ConstrainedBox, Container, CtxWidget, Expanded, Flexible,
        GestureDetector, GestureEvent, Get, GetPage, HeightBreakpoints, HeightClass, LayoutBuilder,
        Navigator, Orientation, Padding, Positioned, Responsive, RouterHost, Row, SafeArea,
        ScrollBar, ScrollController, ScrollMetrics, ScrollView, Signal, SizedBox, Spacer, Stack,
        StatefulWidget, Subscription, Text, Transform, VerticalScroll, ViewportInfo, Widget,
        WindowInsets, Wrap,
    };
    pub use crate::{
        ButtonId, Color, ColorA, ScrollDirection, ScrollId, ScrollPhysics, SizeClass,
        TransformOrigin, View, WidgetKey,
    };
    pub use crate::{app, ui};
}

/// Component/layout vocabulary (Phase M01 facade): the
/// builders a declarative tree is composed from. Pure
/// re-exports — implementations stay in `widgets`/`core`.
pub mod ui {
    pub use crate::widgets::{
        Align, Button, Card, Center, Column, ConstrainedBox, Container, CtxWidget, Expanded,
        Flexible, LayoutBuilder, Padding, Positioned, Row, SafeArea, SizedBox, Spacer, Stack, Text,
        Transform, VerticalScroll, Widget, Wrap,
    };
    pub use crate::{ButtonId, Color, ColorA, ScrollId, View, WidgetKey};
}

/// Layout contracts and containers (Phase M01 facade).
pub mod layout {
    pub use crate::core::{
        BoxConstraints, CrossAxisAlignment, EdgePadding, HorizontalAlignment, Insets, Length,
        MainAxisAlignment, OverflowPolicy, VerticalAlignment, WindowInsets,
    };
    pub use crate::widgets::{
        Align, Center, Column, ConstrainedBox, Container, Expanded, Flexible, FlexibleFit,
        LayoutBuilder, Padding, Positioned, Row, SafeArea, SizedBox, Spacer, Stack, VerticalScroll,
        VirtualList, Wrap,
    };
}

/// Theme system (Phase M01 facade). Today there is one
/// system, Material; `Theme` is its alias. Generic theme
/// traits and additional systems are M07 work.
pub mod theme {
    pub use crate::Theme;
    pub use crate::material::{
        ColorScheme, ComponentTokens, DesignTokens, ElevationTokens, MaterialApp, MaterialTheme,
        MotionTokens, OpacityTokens, Scaffold, ShapeTokens, SpacingScale, Typography,
    };
}

/// Reactive state and build context (Phase M01 facade).
pub mod reactive {
    pub use crate::widgets::{
        BuildContext, Computed, CtxWidget, Signal, SignalSource, StateStore, StatefulWidget,
        Subscription, Widget, WidgetKey,
    };
}

/// Text widget, styles and editing (Phase M01 facade).
pub mod text {
    pub use crate::editing::{EditError, TextEditingController, TextSelection};
    pub use crate::typography::{
        FontFamily, FontStyle, FontWeight, FontWidth, TextAlign, TextStyle, TextWrap,
    };
    pub use crate::widgets::{Text, TextField, TextFieldState};
}

/// Animation controllers and declarative widgets (Phase M01 facade).
pub mod animation {
    pub use crate::widgets::{
        AnimStatus, AnimatedContainer, AnimatedOpacity, AnimatedPadding, AnimatedSize,
        AnimatedSwitcher, AnimatedTranslation, AnimationController, AnimationSpec, Curve,
        Interpolate, Repeat, SwitchTransition, Tween, transition_pair,
    };
}

/// Typed navigation and overlays (Phase M01 facade).
pub mod navigation {
    pub use crate::widgets::{
        Bindings, Get, GetPage, NavKind, NavTransition, Navigator, OverlayEntry, OverlayId,
        OverlayKind, OverlayStack, OverlayView, RouterHost, overlay_host, overlay_host_animated,
    };
}

/// Accessibility semantics vocabulary (Phase M01 facade).
pub mod accessibility {
    pub use crate::widgets::{
        AccessibilityRole, SemanticsAction, SemanticsActions, SemanticsDesc, SemanticsId,
        SemanticsLive, SemanticsNode, SemanticsRange, SemanticsScroll, SemanticsValue,
    };
}

/// Debug/diagnostics surface (Phase M01 facade): layout
/// inspector types and frame diagnostics. Compiled-in
/// types only; the inspector itself draws nothing in
/// release builds (Phase 07H.2).
pub mod debug {
    pub use crate::engine::{FrameStats, GpuInfo};
    pub use crate::widgets::DiagnosticsInfo;
    pub use crate::{LayoutDebugConfig, OverflowAxis, OverflowReport};
}

// Text constructors stay on the facade, not in `core`: they
// depend on the concrete `widgets::Text` widget, and the
// core must not depend on widgets.

/// Proportional text with edge smoothing and integrated typographic styles.
pub fn typography(value: impl Into<String>, style: TextStyle, color: Color) -> View {
    widgets::Text::new(value).style(style).color(color).build()
}

/// Proportional text with the default style (14 px, regular Roboto).
pub fn text(value: impl Into<String>, color: Color) -> View {
    typography(value, TextStyle::default(), color)
}

/// Draws text at `14 × scale` logical pixels.
/// A zero scale is treated as one. Physical size is applied
/// exactly once in layout, according to frame density.
pub fn text_scaled(value: impl Into<String>, color: Color, scale: usize) -> View {
    typography(value, TextStyle::new(14.0 * scale.max(1) as f32), color)
}
