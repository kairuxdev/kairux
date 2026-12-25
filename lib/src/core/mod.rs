//! Architectural core of Kairux: fundamental types with no
//! dependency on `Frame`, native platforms, or concrete
//! widgets.
//!
//! The dependency direction is:
//! `core → typography` (only for `TextStyle`/`FontFamily` in the
//! declarative view representation), and the remaining layers
//! (`frame`, `widgets`, `material`, `app`, platforms) depend
//! on the core through the public facade of `lib.rs`.
//! Typography does not depend on the core: it is a leaf over `std`.

pub mod camera;
mod color;
mod effects;
mod geometry;
mod light;
mod material;
pub mod mesh;
mod paint;
mod scene;
mod semantics;
#[cfg_attr(not(feature = "vulkan"), allow(dead_code))]
pub(crate) mod shadow;
mod skeleton;
pub mod spatial;
mod texture;
mod vector;
mod view;

pub use light::{MAX_LIGHTS, SpatialLight};
pub use material::SpatialMaterial;
pub use mesh::{MeshBounds, MeshData, MeshError};
pub(crate) use scene::SpatialContent;
pub use scene::{
    InstanceId, MeshId, PickBudgets, PickHit, PickReport, PickStatus, PrepareStats,
    PreparedInstance, PreparedScene, SceneError, SceneGenerations, SpatialInstance,
    SpatialPlacement, SpatialResources, SpatialScene,
};

pub use skeleton::{Joint, MAX_JOINTS, SpatialSkeleton, VertexJoints};
pub use texture::{MAX_TEXTURE_SIDE, SpatialTexture, TextureId, TextureWrap};

pub use color::{BlendMode, Color, ColorA, Premultiplied};
pub use effects::{ImageFilter, LayerOptions, OpacityMask};
pub use geometry::{
    BoxConstraints, CrossAxisAlignment, EdgePadding, HorizontalAlignment, Insets, Length,
    MainAxisAlignment, OverflowPolicy, VerticalAlignment, WindowInsets,
};
pub use paint::{
    Brush, CustomPaint, FillRule, GradientStop, Paint, PaintSink, PaintStyle, StrokeCap,
    StrokeJoin, StrokeSpace,
};
pub use semantics::{
    AccessibilityRole, SemanticsAction, SemanticsActions, SemanticsDesc, SemanticsId,
    SemanticsLive, SemanticsNode, SemanticsRange, SemanticsScroll, SemanticsValue,
};
pub(crate) use vector::orient2d_sign;
pub use vector::{Bounds, Decomposed2D, Path, Point, Rect, Size, Transform2D, Vector};
pub use view::{
    ButtonId, RgbImage, ScrollDirection, ScrollId, ScrollPhysics, TransformOrigin, View, WidgetKey,
    button, column, horizontal_scroll, row, row_or_column, scroll_view, transform_view,
    vertical_scroll,
};

pub(crate) use geometry::{Axis, clean_length};
pub(crate) use semantics::{SemanticsActionCall, semantics_id};
pub(crate) use vector::PathVerb;
pub(crate) use view::{Content, Flow, StackPosition, TextFieldContent, pack_len, unpack_len};
