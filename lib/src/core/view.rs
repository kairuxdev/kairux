//! Declarative view representation.
//!
//! `View` describes structure, modifiers and content without
//! implementing painting or measurement: that belongs to the
//! engine (`frame`). The dependency toward `typography` is
//! real and deliberate: text content carries the typography
//! engine's `TextStyle` and `FontFamily`. Typography does not
//! depend on the core, so the direction is acyclic.
//!
//! Layout constraints are expressed as `BoxConstraints`
//! (minimum/maximum sizes per axis) through `Content::Box`
//! dimensions, the `constrained(..)`/`width(..)`/`height(..)`
//! modifiers on `View`, and the local constraints handed to
//! `LayoutBuilder` closures during measurement. `SafeArea`
//! nodes consume the unconsumed window insets the frame was
//! given, per enabled side, without double-counting nested
//! safe areas.

use super::{
    Axis, BlendMode, BoxConstraints, Color, ColorA, CrossAxisAlignment, EdgePadding,
    HorizontalAlignment, ImageFilter, LayerOptions, MainAxisAlignment, OverflowPolicy, Transform2D,
    Vector, VerticalAlignment,
};
use crate::typography::{FontFamily, TextAlign, TextStyle, TextWrap};

/// Stable identity of a component with local state
/// (Phase M01, moved from `widgets::key` per ARQ-03 so
/// core no longer depends on widgets).
///
/// A key is an author-chosen `(scope, name)` pair: the
/// scope documents who guarantees uniqueness (e.g. the
/// component or screen name). No automatic path hierarchy
/// is derived — the build system has no persistent
/// element tree to derive it from, and faking it would
/// introduce insertion-order dependence into identity.
///
/// Semantics:
/// - Same key (equal scope and name) = same component:
///   its local state survives rebuilds even if its
///   properties or sibling position change.
/// - Same `name` with a different `scope` = distinct,
///   independent components.
/// - Two components with the same key in one build =
///   error (`StateError::DuplicateKey`).
/// - Keys resolve by real equality (`Eq`), never by hash
///   or memory address; the hash only picks a map bucket.
/// - A key absent from a successfully applied build
///   releases its state; if it reappears later, state
///   re-initializes (transactional claim/GC in `StateStore`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WidgetKey {
    scope: String,
    name: String,
}

impl WidgetKey {
    /// Key with explicit scope: `(scope, name)`.
    pub fn new(scope: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            scope: scope.into(),
            name: name.into(),
        }
    }

    /// Scopeless key (empty scope); use only when the
    /// name is unique across the whole application.
    pub fn root(name: impl Into<String>) -> Self {
        Self::new("", name)
    }

    /// Length-prefix the parent scope to preserve the ordinary two-string
    /// contract even for names containing separators or Unicode.
    pub fn child(&self, name: impl Into<String>) -> Self {
        Self::new(
            format!("@{}:{}{}", self.scope.len(), self.scope, self.name),
            name,
        )
    }

    pub fn scope(&self) -> &str {
        &self.scope
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

/// Raw 8-bit-per-channel RGB image, row-packed, headerless
/// (moved from `widgets::image` in Phase M01, ARQ-03, so
/// `Content::Image` needs no widgets dependency; the
/// `cover()` widget constructor stays in `widgets`).
/// Pixel storage for [`RgbImage`]: borrowed static data
/// (zero-copy, the historical `new` path) or shared owned
/// data (size-keyed caches via `new_shared`).
#[derive(Clone, Debug)]
pub(crate) enum PixelStorage {
    Borrowed(&'static [u8]),
    Shared(std::sync::Arc<[u8]>),
}

impl std::ops::Deref for PixelStorage {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            PixelStorage::Borrowed(bytes) => bytes,
            PixelStorage::Shared(bytes) => bytes,
        }
    }
}

#[derive(Clone, Debug)]
pub struct RgbImage {
    pub(crate) pixels: PixelStorage,
    pub(crate) width: usize,
    pub(crate) height: usize,
}

impl RgbImage {
    /// Validates the buffer is exactly `width * height * 3`
    /// bytes (saturating checked arithmetic; `None` on
    /// any mismatch). Zero-copy: the static slice is
    /// borrowed; prefer [`RgbImage::new_shared`] when a
    /// runtime-owned buffer must be handed out repeatedly.
    pub fn new(pixels: &'static [u8], width: usize, height: usize) -> Option<Self> {
        if width == 0 || height == 0 || width.checked_mul(height)?.checked_mul(3)? != pixels.len() {
            return None;
        }
        Some(Self {
            pixels: PixelStorage::Borrowed(pixels),
            width,
            height,
        })
    }

    /// Shared-buffer constructor for cached rasters: clones
    /// are cheap `Arc` bumps, so a size-keyed cache can
    /// hand out the same decoded image every build without
    /// copying pixels. Same validation as [`RgbImage::new`].
    pub fn new_shared(pixels: std::sync::Arc<[u8]>, width: usize, height: usize) -> Option<Self> {
        if width == 0 || height == 0 || width.checked_mul(height)?.checked_mul(3)? != pixels.len() {
            return None;
        }
        Some(Self {
            pixels: PixelStorage::Shared(pixels),
            width,
            height,
        })
    }
}

/// Stable button routing identity within a view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ButtonId(pub u64);

/// Stable identity for a container's retained scroll offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScrollId(pub u64);

#[derive(Clone, Copy)]
pub(crate) enum Flow {
    Fixed(Axis),
    RowOrColumn,
    /// Overlapping stack (Phase 07D overlays): the first
    /// child is the base sized to the node; later children
    /// paint and hit-test above it in order, each arranged
    /// over the full node rect.
    Overlay,
    /// Greedy wrapping row (Phase 07H.2): children pack
    /// into lines within the available width; a child wider
    /// than the line gets a line of its own (and overflows,
    /// reported by the debug inspector unless allowed).
    Wrap,
}

/// Optional per-edge placement of a child inside an
/// overlapping `Stack` (Phase 07H.2 `Positioned`). Edges
/// left unset fall back to the start of the stack rect;
/// an unset opposite edge pairs with a set one to anchor
/// from the far side. Offsets are unsigned logical pixels,
/// so positioned children can overflow the far edges but
/// never bleed past the near ones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StackPosition {
    pub(crate) left: Option<usize>,
    pub(crate) top: Option<usize>,
    pub(crate) right: Option<usize>,
    pub(crate) bottom: Option<usize>,
}

/// Scroll axis of a scroll container (M05.3, ADR-019).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollDirection {
    #[default]
    Vertical,
    Horizontal,
}

/// Scroll physics policy of a container (M05.3, ADR-019).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollPhysics {
    /// Logical position clamps to [0, max]; remainders chain outward.
    #[default]
    Clamping,
    /// Beyond-bound drags become visual overscroll that springs back.
    Bouncing,
    /// User scrolling is disabled; programmatic commands still apply.
    Never,
}

/// Reference point of a render transformation, resolved against
/// the node's arranged layout rectangle (M06.2).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum TransformOrigin {
    /// The node's top-left corner.
    TopLeft,
    /// The node's center (default).
    #[default]
    Center,
    /// The node's bottom-right corner.
    BottomRight,
    /// Fractions of the node's size (`0.0` = left/top edge,
    /// `1.0` = right/bottom edge); values outside `[0, 1]` are
    /// allowed and resolve outside the rect.
    Fractional { x: f32, y: f32 },
    /// Explicit logical-pixel offset from the top-left corner.
    Point { x: f32, y: f32 },
}

impl TransformOrigin {
    /// Resolves the origin in node-local logical pixels for a
    /// node of the given size. Non-finite components resolve
    /// to `0.0` (safe fallback; never NaN geometry downstream).
    pub fn resolve(self, width: f32, height: f32) -> (f32, f32) {
        let clean = |v: f32| if v.is_finite() { v } else { 0.0 };
        let (width, height) = (clean(width).max(0.0), clean(height).max(0.0));
        match self {
            TransformOrigin::TopLeft => (0.0, 0.0),
            TransformOrigin::Center => (width / 2.0, height / 2.0),
            TransformOrigin::BottomRight => (width, height),
            TransformOrigin::Fractional { x, y } => (clean(x) * width, clean(y) * height),
            TransformOrigin::Point { x, y } => (clean(x), clean(y)),
        }
    }

    /// Hashable form for paint fingerprints (bit patterns).
    pub(crate) fn hash_bits(self) -> (u8, u32, u32) {
        match self {
            TransformOrigin::TopLeft => (0, 0, 0),
            TransformOrigin::Center => (1, 0, 0),
            TransformOrigin::BottomRight => (2, 0, 0),
            TransformOrigin::Fractional { x, y } => (3, x.to_bits(), y.to_bits()),
            TransformOrigin::Point { x, y } => (4, x.to_bits(), y.to_bits()),
        }
    }
}

/// Packed length sentinel for `Content::Box` (KPA-II.7):
/// `u32::MAX` means None; finite values saturate at
/// `u32::MAX - 1` (far beyond any frame).
pub(crate) const BOX_LEN_NONE: u32 = u32::MAX;

pub(crate) fn pack_len(value: Option<usize>) -> u32 {
    match value {
        None => BOX_LEN_NONE,
        Some(v) => v.min((u32::MAX - 1) as usize) as u32,
    }
}

pub(crate) fn unpack_len(value: u32) -> Option<usize> {
    if value == BOX_LEN_NONE {
        None
    } else {
        Some(value as usize)
    }
}

/// Editor snapshot payload for `Content::TextField`, boxed
/// in the variant (KPA-II.7): at ~168 B it previously sized
/// the whole `Content` enum for every node.
#[derive(Clone)]
pub(crate) struct TextFieldContent {
    pub(crate) text: String,
    pub(crate) color: Color,
    pub(crate) placeholder: Option<String>,
    pub(crate) style: TextStyle,
    pub(crate) family: FontFamily,
    /// Ordered start and end offsets in UTF-8 bytes.
    pub(crate) selection: (usize, usize),
    /// Cursor offset when focused.
    pub(crate) cursor: Option<usize>,
    /// Preferred horizontal offset in logical cells. The engine clamps it to
    /// keep the cursor visible.
    pub(crate) scroll_x: usize,
    pub(crate) multiline: bool,
    pub(crate) min_lines: usize,
    pub(crate) max_lines: usize,
    /// Preferred minimum outer width in logical pixels. The
    /// available width wins when it is smaller.
    pub(crate) min_width: usize,
    pub(crate) scroll_y: usize,
    pub(crate) placeholder_color: Color,
    pub(crate) selection_color: Color,
    pub(crate) cursor_color: Color,
}

pub(crate) enum Content {
    Image(RgbImage, usize, usize, u8),
    /// 3D scene with its preferred size.
    Spatial {
        content: std::sync::Arc<crate::core::SpatialContent>,
        width: usize,
        height: usize,
        placement: Option<crate::core::SpatialPlacement>,
    },
    Stack(Flow, Vec<View>),
    /// Render-only subtree transformation (M06.2): layout is
    /// fully transparent (the child measures and arranges as if
    /// unwrapped); the compositor applies `transform` around
    /// `origin` to the subtree's painted geometry, hit areas and
    /// clips. See `transformation-contract.md`.
    Transform {
        transform: Transform2D,
        origin: TransformOrigin,
        child: Box<View>,
    },
    Scroll {
        id: ScrollId,
        direction: ScrollDirection,
        physics: ScrollPhysics,
        child: Box<View>,
    },
    Box {
        child: Box<View>,
        // Packed lengths (KPA-II.7): u32::MAX = None; finite
        // frame sizes never approach the saturating clamp.
        width: u32,
        height: u32,
        min_width: u32,
        max_width: u32,
        min_height: u32,
        max_height: u32,
        halign: HorizontalAlignment,
        valign: VerticalAlignment,
    },
    Typography {
        value: String,
        color: Color,
        style: TextStyle,
        family: FontFamily,
        /// Line wrapping, historically disabled by default.
        wrap: TextWrap,
        align: TextAlign,
    },
    Reveal(u16, Box<View>),
    /// Editor controller snapshot at build time. The engine
    /// measures with plain text metrics and derives cursor
    /// positions from glyphs. In multiline mode the text wraps
    /// at the measured width, the box height follows the
    /// visual line count (bounded by `min_lines`/`max_lines`,
    /// with `max_lines == 0` meaning unbounded), and
    /// `scroll_y` is the preferred vertical offset in logical
    /// px (the compositor clamps it and keeps the cursor
    /// visible, like `scroll_x`).
    TextField(Box<TextFieldContent>),
    /// Custom vector painting: `measure()` reserves the
    /// logical box during layout; `paint()` records commands
    /// through a `PaintSink` during composition (see
    /// `crate::core::CustomPaint`).
    Custom(std::sync::Arc<dyn super::CustomPaint>),
    /// Safe area (Phase 07H.2): pads the child by the
    /// unconsumed window insets on each enabled side (plus
    /// the per-side minimums) and consumes them for its
    /// subtree, so nested safe areas never double-pad.
    SafeArea {
        child: Box<View>,
        left: bool,
        top: bool,
        right: bool,
        bottom: bool,
        minimum: EdgePadding,
    },
}

/// A view that can be nested in any container.
pub struct View {
    pub(crate) content: Content,
    live_region: Option<String>,
    pub(crate) background: Option<Color>,
    pub(crate) gradient_end: Option<Color>,
    pub(crate) outline: Option<Color>,
    pub(crate) elevation: u8,
    pub(crate) pressed_overlay: Option<(Color, u8)>,
    pub(crate) button: Option<ButtonId>,
    pub(crate) callback_button: Option<ButtonId>,
    pub(crate) padding: usize,
    pub(crate) gap: usize,
    pub(crate) flex: u32,
    pub(crate) stretch: bool,
    pub(crate) main_alignment: MainAxisAlignment,
    pub(crate) cross_alignment: CrossAxisAlignment,
    pub(crate) radius: usize,
    pub(crate) content_max_width: Option<usize>,
    /// Desired outer sizes (Phase M03 `Length` contract):
    /// resolved at measure time against the offered
    /// constraints; `None` = intrinsic. Parent flex/stretch
    /// allotment in arrange may still override the arranged
    /// rect (documented precedence in layout-contract.md).
    pub(crate) width_length: Option<super::Length>,
    pub(crate) height_length: Option<super::Length>,
    pub(crate) min_width_length: Option<super::Length>,
    pub(crate) max_width_length: Option<super::Length>,
    pub(crate) min_height_length: Option<super::Length>,
    pub(crate) max_height_length: Option<super::Length>,
    /// Virtual scroll marker set by `VirtualList`. The runtime rebuilds to
    /// refresh the visible row window when needed.
    pub(crate) virtualized: bool,
    /// Offscreen-layer options (group opacity / blend mode /
    /// filter) applied by the compositor around this node's
    /// whole subtree. `None` = no layer (the default, zero cost).
    pub(crate) layer_options: Option<LayerOptions>,
    /// Backdrop blur sigma (logical px) over this node's rect;
    /// `None` = disabled.
    pub(crate) backdrop_blur: Option<f32>,
    /// Accessibility descriptor (Phase 07G): collected by
    /// the compositor into the semantics tree. `None` =
    /// not exposed (decorative).
    pub(crate) semantics: Option<super::SemanticsDesc>,
    /// Overflow policy (Phase 07H.2): what happens when
    /// this node's content exceeds its allocated rect.
    pub(crate) overflow_policy: OverflowPolicy,
    /// Loose flex fit (Phase 07H.2 `FlexibleFit::Loose`):
    /// this child's flex share reserves space among its
    /// siblings, but the child itself keeps its measured
    /// size (start-aligned inside the share).
    pub(crate) flex_loose: bool,
    /// Optional placement inside an overlapping stack
    /// (Phase 07H.2 `Positioned`); ignored by other flows.
    pub(crate) stack_position: Option<StackPosition>,
    /// Marker installed by `LayoutBuilder` (Phase 07H.2):
    /// the Runtime's measure pass records the local
    /// constraints this node was measured with under this
    /// key, and the next build hands them back to the
    /// builder closure. Does not affect measure or paint.
    pub(crate) layout_builder_key: Option<WidgetKey>,
    /// Retained component boundaries rooted at this node
    /// (M04.3, ADR-008): composition metadata only. It does
    /// not affect measure or paint; the runtime uses it to
    /// locate the node a regional rebuild replaces. Nested
    /// boundaries sharing one root node list every key.
    pub(crate) retained_boundaries: Vec<WidgetKey>,
    /// Gesture detectors rooted at this node (M05.2): the
    /// compositor registers hit areas from these markers so the
    /// arena can match contacts to detectors without a second
    /// hit-testing tree. Does not affect measure or paint.
    pub(crate) gesture_detectors: Vec<WidgetKey>,
}

impl Content {
    fn mix_spatial(&self, hasher: &mut impl std::hash::Hasher) {
        if let Content::Spatial {
            content,
            width,
            height,
            placement,
        } = self
        {
            mix(hasher, 11u8);
            mix(hasher, content.fingerprint());
            mix(hasher, (*width, *height));
            mix(hasher, placement.as_ref().map(|p| p.identity()));
        }
    }
}

impl Clone for Content {
    fn clone(&self) -> Self {
        match self {
            Content::Image(image, width, height, opacity) => {
                Content::Image(image.clone(), *width, *height, *opacity)
            }
            Content::Spatial {
                content,
                width,
                height,
                placement,
            } => Content::Spatial {
                content: content.clone(),
                width: *width,
                height: *height,
                placement: placement.clone(),
            },
            Content::Stack(flow, views) => Content::Stack(*flow, views.clone()),
            Content::Scroll {
                id,
                direction,
                physics,
                child,
            } => Content::Scroll {
                id: *id,
                direction: *direction,
                physics: *physics,
                child: Box::new((**child).clone()),
            },
            Content::Box {
                child,
                width,
                height,
                min_width,
                max_width,
                min_height,
                max_height,
                halign,
                valign,
            } => Content::Box {
                child: Box::new((**child).clone()),
                width: *width,
                height: *height,
                min_width: *min_width,
                max_width: *max_width,
                min_height: *min_height,
                max_height: *max_height,
                halign: *halign,
                valign: *valign,
            },
            Content::Typography {
                value,
                color,
                style,
                family,
                wrap,
                align,
            } => Content::Typography {
                value: value.clone(),
                color: *color,
                style: *style,
                family: family.clone(),
                wrap: *wrap,
                align: *align,
            },
            Content::Reveal(progress, child) => {
                Content::Reveal(*progress, Box::new((**child).clone()))
            }
            Content::Transform {
                transform,
                origin,
                child,
            } => Content::Transform {
                transform: *transform,
                origin: *origin,
                child: Box::new((**child).clone()),
            },
            Content::TextField(c) => Content::TextField(c.clone()),
            Content::Custom(paint) => Content::Custom(paint.clone()),
            Content::SafeArea {
                child,
                left,
                top,
                right,
                bottom,
                minimum,
            } => Content::SafeArea {
                child: Box::new((**child).clone()),
                left: *left,
                top: *top,
                right: *right,
                bottom: *bottom,
                minimum: *minimum,
            },
        }
    }
}

impl Clone for View {
    fn clone(&self) -> Self {
        Self {
            content: self.content.clone(),
            live_region: self.live_region.clone(),
            background: self.background,
            gradient_end: self.gradient_end,
            outline: self.outline,
            elevation: self.elevation,
            pressed_overlay: self.pressed_overlay,
            button: self.button,
            callback_button: self.callback_button,
            padding: self.padding,
            gap: self.gap,
            flex: self.flex,
            stretch: self.stretch,
            main_alignment: self.main_alignment,
            cross_alignment: self.cross_alignment,
            radius: self.radius,
            content_max_width: self.content_max_width,
            width_length: self.width_length,
            height_length: self.height_length,
            min_width_length: self.min_width_length,
            max_width_length: self.max_width_length,
            min_height_length: self.min_height_length,
            max_height_length: self.max_height_length,
            virtualized: self.virtualized,
            layer_options: self.layer_options,
            backdrop_blur: self.backdrop_blur,
            semantics: self.semantics.clone(),
            overflow_policy: self.overflow_policy,
            flex_loose: self.flex_loose,
            stack_position: self.stack_position,
            layout_builder_key: self.layout_builder_key.clone(),
            retained_boundaries: self.retained_boundaries.clone(),
            gesture_detectors: self.gesture_detectors.clone(),
        }
    }
}

/// Fast non-cryptographic hasher for layout identities
/// (KPA-03B): cache keys are process-local and never
/// persisted or exposed, so SipHash's DoS resistance is
/// unnecessary; rotate-xor-multiply folds are several times
/// cheaper per field. Collision-freedom at our scales
/// (<=16k live keys) is unchanged in practice.
struct FxHasher {
    hash: u64,
}

impl FxHasher {
    fn new() -> Self {
        Self { hash: 0 }
    }

    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl std::hash::Hasher for FxHasher {
    fn finish(&self) -> u64 {
        self.hash
    }

    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut buf = [0u8; 8];
            buf[..chunk.len()].copy_from_slice(chunk);
            if chunk.len() < 8 {
                // Length sentinel (KPA-07B review): without it,
                // trailing zero bytes pad to the same word, so
                // e.g. "a" and "a\0" hashed identically.
                buf[chunk.len()] = 1;
            }
            self.add(u64::from_le_bytes(buf));
        }
    }

    fn write_u8(&mut self, n: u8) {
        self.add(u64::from(n));
    }
    fn write_u16(&mut self, n: u16) {
        self.add(u64::from(n));
    }
    fn write_u32(&mut self, n: u32) {
        self.add(u64::from(n));
    }
    fn write_u64(&mut self, n: u64) {
        self.add(n);
    }
    fn write_usize(&mut self, n: usize) {
        self.add(n as u64);
    }
    fn write_i8(&mut self, n: i8) {
        self.add(u64::from(n as u8));
    }
    fn write_i16(&mut self, n: i16) {
        self.add(u64::from(n as u16));
    }
    fn write_i32(&mut self, n: i32) {
        self.add(u64::from(n as u32));
    }
    fn write_i64(&mut self, n: i64) {
        self.add(n as u64);
    }
    fn write_isize(&mut self, n: isize) {
        self.add(n as u64);
    }
}

/// Allocation-free direct-child traversal in layout order
/// (KPA-03B): hashing previously collected a `Vec<&View>` at
/// every node (a heap allocation per single-child wrapper).
pub(crate) enum ChildViews<'a> {
    Empty,
    One(&'a View),
    Many(std::slice::Iter<'a, View>),
}

impl<'a> Iterator for ChildViews<'a> {
    type Item = &'a View;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Empty => None,
            Self::One(child) => {
                let child = *child;
                *self = Self::Empty;
                Some(child)
            }
            Self::Many(iter) => iter.next(),
        }
    }
}

fn mix(hasher: &mut impl std::hash::Hasher, value: impl std::hash::Hash) {
    value.hash(hasher);
}

fn mix_color(hasher: &mut impl std::hash::Hasher, c: Option<Color>) {
    use std::hash::Hash;
    match c {
        None => 0u8.hash(hasher),
        Some(c) => {
            1u8.hash(hasher);
            c.0.hash(hasher);
            c.1.hash(hasher);
            c.2.hash(hasher);
        }
    }
}

impl View {
    /// Structural hash of everything that can affect
    /// *measurement* of this subtree (06B incremental
    /// layout), plus whether the subtree contains Custom
    /// paint (whose `measure()` cannot be hashed — such
    /// subtrees are never cache-reused). Paint-only fields
    /// (colors, radius, elevation, layer options, button,
    /// pressed overlay, backdrop) are deliberately
    /// excluded: changing them reuses the cached measure.
    /// Hashes one view's own layout-affecting fields (everything
    /// `layout_hash` mixed before recursing into children) and
    /// returns whether the node itself is Custom paint. Shared
    /// by the streaming `layout_hash` and the bottom-up
    /// `fill_subtree_layout_hashes` so both cover identical inputs.
    fn layout_own_mix(view: &View, hasher: &mut impl std::hash::Hasher) -> bool {
        use std::hash::{Hash, Hasher};
        fn disc<T>(value: &T) -> u64 {
            let mut h = FxHasher::new();
            std::mem::discriminant(value).hash(&mut h);
            h.finish()
        }
        fn family_hash(family: &FontFamily) -> u64 {
            let mut h = FxHasher::new();
            match family {
                FontFamily::Roboto => 0u8.hash(&mut h),
                FontFamily::Custom(name) => {
                    1u8.hash(&mut h);
                    name.as_ref().hash(&mut h);
                }
            }
            h.finish()
        }
        fn style_hash(style: &crate::typography::TextStyle) -> u64 {
            let mut h = FxHasher::new();
            style.size.to_bits().hash(&mut h);
            style.weight.value().hash(&mut h);
            disc(&style.style).hash(&mut h);
            disc(&style.width).hash(&mut h);
            style.letter_spacing.to_bits().hash(&mut h);
            if style.language.is_some() {
                style.language.hash(&mut h);
            }
            style.line_height.map(|v| v.to_bits()).hash(&mut h);
            if !style.scales_with_system {
                false.hash(&mut h);
            }
            h.finish()
        }
        fn length_mix<H: Hasher>(hasher: &mut H, value: &Option<super::Length>) {
            use super::Length;
            match value {
                None => 0u8.hash(hasher),
                Some(Length::Auto) => 1u8.hash(hasher),
                Some(Length::Fixed(v)) => {
                    2u8.hash(hasher);
                    v.to_bits().hash(hasher);
                }
                Some(Length::Fill) => 3u8.hash(hasher),
                Some(Length::Percent(v)) => {
                    4u8.hash(hasher);
                    v.to_bits().hash(hasher);
                }
            }
        }
        mix(hasher, view.padding);
        mix(hasher, view.gap);
        mix(hasher, view.flex);
        mix(hasher, view.stretch);
        mix(hasher, disc(&view.main_alignment));
        mix(hasher, disc(&view.cross_alignment));
        mix(hasher, view.content_max_width);
        length_mix(hasher, &view.width_length);
        length_mix(hasher, &view.height_length);
        length_mix(hasher, &view.min_width_length);
        length_mix(hasher, &view.max_width_length);
        length_mix(hasher, &view.min_height_length);
        length_mix(hasher, &view.max_height_length);
        match &view.content {
            Content::Image(_, w, h, opacity) => {
                mix(hasher, 1u8);
                mix(hasher, *w);
                mix(hasher, *h);
                // Opacity changes paint only, but the layout
                // cache skeleton is shared with paint-keyed
                // reuse: excluding it made opacity-only changes
                // invisible (REN-01).
                mix(hasher, *opacity);
                false
            }
            Content::Stack(flow, children) => {
                mix(hasher, 2u8);
                match flow {
                    Flow::Fixed(Axis::Horizontal) => mix(hasher, 0u8),
                    Flow::Fixed(Axis::Vertical) => mix(hasher, 1u8),
                    Flow::RowOrColumn => mix(hasher, 2u8),
                    Flow::Overlay => mix(hasher, 3u8),
                    Flow::Wrap => mix(hasher, 4u8),
                }
                mix(hasher, children.len());
                false
            }
            Content::Scroll { .. } => {
                mix(hasher, 3u8);
                false
            }
            Content::Box {
                width,
                height,
                min_width,
                max_width,
                min_height,
                max_height,
                ..
            } => {
                mix(hasher, 4u8);
                mix(hasher, *width);
                mix(hasher, *height);
                mix(hasher, *min_width);
                mix(hasher, *max_width);
                mix(hasher, *min_height);
                mix(hasher, *max_height);
                false
            }
            Content::Typography {
                value,
                style,
                family,
                wrap,
                align,
                ..
            } => {
                mix(hasher, 5u8);
                mix(hasher, value.as_str());
                mix(hasher, style_hash(style));
                mix(hasher, family_hash(family));
                mix(hasher, disc(wrap));
                mix(hasher, disc(align));
                false
            }
            Content::TextField(c) => {
                let TextFieldContent {
                    text,
                    placeholder,
                    style,
                    family,
                    multiline,
                    min_lines,
                    max_lines,
                    min_width,
                    ..
                } = &**c;
                mix(hasher, 6u8);
                let shown: &str = if text.is_empty() {
                    placeholder.as_deref().unwrap_or("")
                } else {
                    text
                };
                mix(hasher, shown);
                mix(hasher, style_hash(style));
                mix(hasher, family_hash(family));
                // Measure-affecting mode only: selection, cursor
                // and scroll offsets are paint-only and excluded
                // so typing reuses the cached measurement.
                mix(hasher, *multiline);
                mix(hasher, *min_lines);
                mix(hasher, *max_lines);
                mix(hasher, *min_width);
                false
            }
            Content::Reveal(progress, _) => {
                mix(hasher, 7u8);
                mix(hasher, *progress);
                false
            }
            Content::Transform { .. } => {
                // Render-only: excluded from the layout identity
                // so transform-only changes reuse cached
                // measurements (M06.2 section 5).
                mix(hasher, 10u8);
                false
            }
            Content::Spatial { .. } => {
                view.content.mix_spatial(hasher);
                false
            }
            Content::Custom(paint) => {
                mix(hasher, 8u8);
                match paint.fingerprint() {
                    Some(fingerprint) => {
                        mix(hasher, fingerprint);
                        false
                    }
                    None => true,
                }
            }
            Content::SafeArea {
                left,
                top,
                right,
                bottom,
                minimum,
                ..
            } => {
                mix(hasher, 9u8);
                mix(hasher, *left);
                mix(hasher, *top);
                mix(hasher, *right);
                mix(hasher, *bottom);
                mix(hasher, minimum.left);
                mix(hasher, minimum.top);
                mix(hasher, minimum.right);
                mix(hasher, minimum.bottom);
                false
            }
        }
    }

    pub(crate) fn layout_hash(&self) -> (u64, bool) {
        use std::hash::Hasher;
        fn hash_node(view: &View, hasher: &mut impl std::hash::Hasher) -> bool {
            let mut has_custom = View::layout_own_mix(view, hasher);
            for child in view.children_views() {
                has_custom |= hash_node(child, hasher);
            }
            has_custom
        }
        let mut hasher = FxHasher::new();
        let has_custom = hash_node(self, &mut hasher);
        (hasher.finish(), has_custom)
    }

    /// Direct children in layout traversal order (shared by
    /// hashing, capture and restore walks).
    pub(crate) fn children_views(&self) -> ChildViews<'_> {
        match &self.content {
            Content::Stack(_, children) => ChildViews::Many(children.iter()),
            Content::Scroll { child, .. }
            | Content::Reveal(_, child)
            | Content::Box { child, .. }
            | Content::SafeArea { child, .. }
            | Content::Transform { child, .. } => ChildViews::One(child.as_ref()),
            _ => ChildViews::Empty,
        }
    }

    /// Bottom-up subtree layout hashes for every node in this
    /// tree (KPA-03): one O(n) pass computing each node's hash
    /// from its own fields (`layout_own_mix`, identical inputs
    /// to `layout_hash`) combined with child hashes in order.
    /// Unlike the streaming `layout_hash`, combined values
    /// differ — only internal consistency within a tree and
    /// across frames built by the same code matters (the
    /// layout cache is process-local). Iterative post-order:
    /// deep trees must not recurse.
    /// Fills `map` with this tree's bottom-up subtree hashes,
    /// reusing any capacity the caller already allocated
    /// (KPA-03B: the layout cache retains its hash map between
    /// measures instead of freeing and reallocating it).
    pub(crate) fn fill_subtree_layout_hashes(
        &self,
        map: &mut std::collections::HashMap<*const View, (u64, bool)>,
    ) {
        use std::hash::Hasher;
        let mut order: Vec<&View> = Vec::new();
        let mut stack: Vec<(&View, bool)> = vec![(self, false)];
        while let Some((view, expanded)) = stack.pop() {
            if expanded {
                order.push(view);
                continue;
            }
            stack.push((view, true));
            for child in view.children_views() {
                stack.push((child, false));
            }
        }
        map.clear();
        map.reserve(order.len());
        for view in order {
            let mut hasher = FxHasher::new();
            let mut has_custom = Self::layout_own_mix(view, &mut hasher);
            let mut h = hasher.finish();
            for child in view.children_views() {
                let (child_hash, child_custom) = map[&(child as *const View)];
                has_custom |= child_custom;
                h = (h ^ child_hash).wrapping_mul(0x0000_0100_0000_01b3);
                h ^= h >> 29;
            }
            map.insert(view as *const View, (h, has_custom));
        }
    }

    /// Content-kind discriminant (reconciliation: same
    /// position, different kind = replaced).
    pub(crate) fn kind_tag(&self) -> u8 {
        match &self.content {
            Content::Image(..) => 1,
            Content::Stack(..) => 2,
            Content::Scroll { .. } => 3,
            Content::Box { .. } => 4,
            Content::Typography { .. } => 5,
            Content::TextField(_) => 6,
            Content::Reveal(..) => 7,
            Content::Custom(_) => 8,
            Content::SafeArea { .. } => 9,
            Content::Transform { .. } => 10,
            Content::Spatial { .. } => 11,
        }
    }

    pub fn live_region(mut self, name: impl Into<String>) -> Self {
        self.live_region = Some(name.into());
        self
    }

    pub(crate) fn live_region_name(&self) -> Option<&str> {
        self.live_region.as_deref()
    }

    pub(crate) fn default_live_region(mut self, name: &str) -> Self {
        if self.live_region.is_none() {
            self.live_region = Some(name.to_owned());
        }
        self
    }

    pub(crate) fn find_live_region(&mut self, name: &str) -> Option<&mut Self> {
        if self.live_region.as_deref() == Some(name) {
            return Some(self);
        }
        match &mut self.content {
            Content::Stack(_, children) => children
                .iter_mut()
                .find_map(|child| child.find_live_region(name)),
            Content::Scroll { child, .. }
            | Content::Box { child, .. }
            | Content::Reveal(_, child)
            | Content::SafeArea { child, .. } => child.find_live_region(name),
            Content::Transform { child, .. } => child.find_live_region(name),
            _ => None,
        }
    }
    /// Retained boundary markers on this node and below, in
    /// traversal order (M04.3 validation of a staged subtree).
    pub(crate) fn collect_retained_markers(&self, out: &mut Vec<WidgetKey>) {
        out.extend(self.retained_boundaries.iter().cloned());
        match &self.content {
            Content::Stack(_, children) => {
                for child in children {
                    child.collect_retained_markers(out);
                }
            }
            Content::Scroll { child, .. }
            | Content::Box { child, .. }
            | Content::Reveal(_, child)
            | Content::SafeArea { child, .. } => child.collect_retained_markers(out),
            Content::Transform { child, .. } => child.collect_retained_markers(out),
            _ => {}
        }
    }

    /// Maps every retained boundary key in this tree to its
    /// child-index path from the root (stack children by index,
    /// single-child containers at index 0). Duplicate markers
    /// are reported in the second return value.
    pub(crate) fn retained_paths(
        &self,
    ) -> (
        std::collections::HashMap<WidgetKey, Vec<usize>>,
        Vec<WidgetKey>,
    ) {
        fn walk(
            view: &View,
            path: &mut Vec<usize>,
            map: &mut std::collections::HashMap<WidgetKey, Vec<usize>>,
            duplicates: &mut Vec<WidgetKey>,
        ) {
            for key in &view.retained_boundaries {
                if map.insert(key.clone(), path.clone()).is_some() && !duplicates.contains(key) {
                    duplicates.push(key.clone());
                }
            }
            match &view.content {
                Content::Stack(_, children) => {
                    for (index, child) in children.iter().enumerate() {
                        path.push(index);
                        walk(child, path, map, duplicates);
                        path.pop();
                    }
                }
                Content::Scroll { child, .. }
                | Content::Box { child, .. }
                | Content::Reveal(_, child)
                | Content::SafeArea { child, .. }
                | Content::Transform { child, .. } => {
                    path.push(0);
                    walk(child, path, map, duplicates);
                    path.pop();
                }
                _ => {}
            }
        }
        let mut map = std::collections::HashMap::new();
        let mut duplicates = Vec::new();
        walk(self, &mut Vec::new(), &mut map, &mut duplicates);
        (map, duplicates)
    }

    /// Read-only node at a child-index path (planner pre-checks).
    pub(crate) fn node_at(&self, path: &[usize]) -> Option<&View> {
        if path.is_empty() {
            return Some(self);
        }
        let (head, tail) = path.split_first()?;
        match &self.content {
            Content::Stack(_, children) => children.get(*head)?.node_at(tail),
            Content::Scroll { child, .. }
            | Content::Box { child, .. }
            | Content::Reveal(_, child)
            | Content::SafeArea { child, .. }
            | Content::Transform { child, .. }
                if *head == 0 =>
            {
                child.node_at(tail)
            }
            _ => None,
        }
    }

    /// Mutable node at a child-index path recorded by
    /// `retained_paths`; `None` when the tree shape changed.
    pub(crate) fn node_at_mut(&mut self, path: &[usize]) -> Option<&mut View> {
        if path.is_empty() {
            return Some(self);
        }
        let (head, tail) = path.split_first()?;
        match &mut self.content {
            Content::Stack(_, children) => children.get_mut(*head)?.node_at_mut(tail),
            Content::Scroll { child, .. }
            | Content::Box { child, .. }
            | Content::Reveal(_, child)
            | Content::SafeArea { child, .. }
            | Content::Transform { child, .. }
                if *head == 0 =>
            {
                child.node_at_mut(tail)
            }
            _ => None,
        }
    }

    /// Gesture detector markers on this node and below, in
    /// traversal order (M05.2 build validation).
    pub(crate) fn collect_gesture_detectors(&self, out: &mut Vec<WidgetKey>) {
        out.extend(self.gesture_detectors.iter().cloned());
        match &self.content {
            Content::Stack(_, children) => {
                for child in children {
                    child.collect_gesture_detectors(out);
                }
            }
            Content::Scroll { child, .. }
            | Content::Box { child, .. }
            | Content::Reveal(_, child)
            | Content::SafeArea { child, .. } => child.collect_gesture_detectors(out),
            Content::Transform { child, .. } => child.collect_gesture_detectors(out),
            _ => {}
        }
    }

    /// Does any node below carry this live-region name?
    pub(crate) fn contains_live_region(&self, name: &str) -> bool {
        if self.live_region.as_deref() == Some(name) {
            return true;
        }
        match &self.content {
            Content::Stack(_, children) => children
                .iter()
                .any(|child| child.contains_live_region(name)),
            Content::Scroll { child, .. }
            | Content::Box { child, .. }
            | Content::Reveal(_, child)
            | Content::SafeArea { child, .. } => child.contains_live_region(name),
            Content::Transform { child, .. } => child.contains_live_region(name),
            _ => false,
        }
    }

    pub(crate) fn replace_live_text(&mut self, before: &str, after: &str) -> bool {
        match &mut self.content {
            Content::Typography { value, .. } if value == before => {
                *value = after.to_owned();
                true
            }
            Content::Stack(_, children) => children.iter_mut().fold(false, |changed, child| {
                child.replace_live_text(before, after) | changed
            }),
            Content::Scroll { child, .. }
            | Content::Box { child, .. }
            | Content::Reveal(_, child)
            | Content::SafeArea { child, .. } => child.replace_live_text(before, after),
            Content::Transform { child, .. } => child.replace_live_text(before, after),
            _ => false,
        }
    }

    pub(crate) fn count_live_text(&self, text: &str) -> usize {
        match &self.content {
            Content::Typography { value, .. } => usize::from(value == text),
            Content::Stack(_, children) => children
                .iter()
                .map(|child| child.count_live_text(text))
                .sum(),
            Content::Scroll { child, .. }
            | Content::Box { child, .. }
            | Content::Reveal(_, child)
            | Content::SafeArea { child, .. } => child.count_live_text(text),
            Content::Transform { child, .. } => child.count_live_text(text),
            _ => 0,
        }
    }

    pub(crate) fn new(content: Content) -> Self {
        Self {
            content,
            live_region: None,
            background: None,
            gradient_end: None,
            outline: None,
            elevation: 0,
            pressed_overlay: None,
            button: None,
            callback_button: None,
            padding: 0,
            gap: 0,
            flex: 0,
            stretch: false,
            main_alignment: MainAxisAlignment::Start,
            cross_alignment: CrossAxisAlignment::Start,
            radius: 0,
            content_max_width: None,
            width_length: None,
            height_length: None,
            min_width_length: None,
            max_width_length: None,
            min_height_length: None,
            max_height_length: None,
            virtualized: false,
            layer_options: None,
            backdrop_blur: None,
            semantics: None,
            overflow_policy: OverflowPolicy::Visible,
            flex_loose: false,
            stack_position: None,
            layout_builder_key: None,
            retained_boundaries: Vec::new(),
            gesture_detectors: Vec::new(),
        }
    }

    /// Marks a virtual scroll region.
    pub(crate) fn mark_virtualized(mut self) -> Self {
        self.virtualized = true;
        self
    }

    /// Does this view contain a virtual region with this ID?
    pub fn contains_virtual_scroll(&self, id: ScrollId) -> bool {
        match &self.content {
            Content::Scroll {
                id: scroll_id,
                child,
                ..
            } => (self.virtualized && *scroll_id == id) || child.contains_virtual_scroll(id),
            Content::Stack(_, children) => children
                .iter()
                .any(|child| child.contains_virtual_scroll(id)),
            Content::Box { child, .. } => child.contains_virtual_scroll(id),
            Content::Reveal(_, child) => child.contains_virtual_scroll(id),
            Content::Transform { child, .. } => child.contains_virtual_scroll(id),
            Content::SafeArea { child, .. } => child.contains_virtual_scroll(id),
            Content::Typography { .. }
            | Content::TextField(_)
            | Content::Image(..)
            | Content::Spatial { .. }
            | Content::Custom(_) => false,
        }
    }

    pub fn background(mut self, color: Color) -> Self {
        self.background = Some(color);
        self.gradient_end = None;
        self
    }

    /// Vertical gradient between two colors.
    pub fn gradient(mut self, top: Color, bottom: Color) -> Self {
        self.background = Some(top);
        self.gradient_end = Some(bottom);
        self
    }

    /// One-pixel stroke along the inner background edge.
    pub fn outline(mut self, color: Color) -> Self {
        self.outline = Some(color);
        self
    }

    /// Soft shadow around the background. Zero disables elevation.
    pub fn elevation(mut self, depth: u8) -> Self {
        self.elevation = depth;
        self
    }

    fn layer_options_or_default(&mut self) -> &mut LayerOptions {
        self.layer_options.get_or_insert_with(LayerOptions::default)
    }

    /// Group opacity (0..255): the node subtree renders into an
    /// offscreen layer and blends onto its parent once, at this
    /// opacity — overlapping children do not double-blend.
    /// Visual only: layout and hit-testing are unchanged (the
    /// interactive area stays the layout rect).
    pub fn opacity(mut self, opacity: u8) -> Self {
        self.layer_options_or_default().opacity = opacity;
        self
    }

    /// Separable Gaussian blur (logical sigma) applied to this
    /// node's finished layer. Visual only (see `opacity`).
    pub fn blur(mut self, sigma: f32) -> Self {
        self.layer_options_or_default().filter = Some(ImageFilter::GaussianBlur { sigma });
        self
    }

    /// Experimental backdrop blur: blurs the content already
    /// drawn behind this node's rect (region-sized cost).
    /// Visual only (see `opacity`).
    /// Attaches an accessibility descriptor (Phase 07G);
    /// the compositor collects it into the semantics tree
    /// with this node's logical bounds.
    pub fn semantics(mut self, desc: super::SemanticsDesc) -> Self {
        self.semantics = Some(desc);
        self
    }

    pub fn backdrop_blur(mut self, sigma: f32) -> Self {
        self.backdrop_blur = Some(sigma);
        self
    }

    /// Blend mode of this node's layer onto its parent.
    pub fn blend_mode(mut self, mode: BlendMode) -> Self {
        self.layer_options_or_default().blend_mode = mode;
        self
    }

    /// Advanced drop shadow behind this node's layer: colored
    /// silhouette, offset/spread in logical pixels, Gaussian
    /// blur. Complements (does not replace) `elevation`.
    pub fn drop_shadow(
        mut self,
        color: ColorA,
        offset: Vector,
        blur_sigma: f32,
        spread: f32,
    ) -> Self {
        self.layer_options_or_default().filter = Some(ImageFilter::DropShadow {
            color,
            offset,
            blur_sigma,
            spread,
        });
        self
    }

    /// Background overlay while pressed.
    pub fn pressed_overlay(mut self, color: Color, coverage: u8) -> Self {
        self.pressed_overlay = Some((color, coverage));
        self
    }

    /// Background corner radius in pixels.
    pub fn rounded(mut self, radius: usize) -> Self {
        self.radius = radius;
        self
    }

    /// Centers and limits the content width of a vertical scroll container.
    pub fn content_max_width(mut self, width: usize) -> Self {
        self.content_max_width = Some(width);
        self
    }

    pub fn padding(mut self, pixels: usize) -> Self {
        self.padding = pixels;
        self
    }

    /// Weight for sharing extra main-axis space. Zero preserves intrinsic size.
    pub fn flex(mut self, weight: u32) -> Self {
        self.flex = weight;
        self
    }

    /// Stretches row or column children across the cross axis. Equivalent to
    /// `cross_alignment(CrossAxisAlignment::Stretch)`.
    pub fn stretch(mut self) -> Self {
        self.stretch = true;
        self.cross_alignment = CrossAxisAlignment::Stretch;
        self
    }

    /// Main-axis distribution of spare space not consumed by flexible children.
    pub fn main_alignment(mut self, alignment: MainAxisAlignment) -> Self {
        self.main_alignment = alignment;
        self
    }

    /// Cross-axis alignment of children.
    pub fn cross_alignment(mut self, alignment: CrossAxisAlignment) -> Self {
        self.cross_alignment = alignment;
        self.stretch = alignment == CrossAxisAlignment::Stretch;
        self
    }

    pub fn gap(mut self, pixels: usize) -> Self {
        self.gap = pixels;
        self
    }

    /// Alias of [`View::gap`] (Phase M01/API-06): builders
    /// expose both `spacing()` and `gap()` for stack
    /// spacing; the functional `View` surface keeps both
    /// names for the same setter.
    pub fn spacing(mut self, pixels: usize) -> Self {
        self.gap = pixels;
        self
    }

    /// Overflow policy (Phase 07H.2): how this node's
    /// content behaves when it exceeds its allocated rect.
    /// Default `Visible` preserves the historical paint.
    pub fn overflow(mut self, policy: OverflowPolicy) -> Self {
        self.overflow_policy = policy;
        self
    }

    /// Wraps this view in a size-constrained box
    /// (Phase 07H.2): the measured size is clamped to
    /// `constraints` per axis. The wrapper sits outside
    /// this view's own padding/background.
    pub fn constrained(self, constraints: BoxConstraints) -> Self {
        View::new(Content::Box {
            child: Box::new(self),
            width: pack_len(None),
            height: pack_len(None),
            min_width: pack_len((constraints.min_width > 0).then_some(constraints.min_width)),
            max_width: pack_len(constraints.max_width),
            min_height: pack_len((constraints.min_height > 0).then_some(constraints.min_height)),
            max_height: pack_len(constraints.max_height),
            halign: HorizontalAlignment::Start,
            valign: VerticalAlignment::Start,
        })
    }

    /// Desired outer width (Phase M03 `Length` contract;
    /// previously a `constrained` wrapper — same outer-size
    /// semantics, now resolved by the layout engine itself
    /// so `Percent`/`Fill` can see the offered reference).
    /// Integer/float literals convert via `Into<Length>`.
    /// A parent flex/stretch allotment may still override
    /// the arranged rect (see layout-contract.md).
    pub fn width(mut self, width: impl Into<super::Length>) -> Self {
        self.width_length = Some(width.into());
        self
    }

    /// Desired outer height (see [`View::width`]).
    pub fn height(mut self, height: impl Into<super::Length>) -> Self {
        self.height_length = Some(height.into());
        self
    }

    /// Desired outer size (see [`View::width`]).
    pub fn size(
        mut self,
        width: impl Into<super::Length>,
        height: impl Into<super::Length>,
    ) -> Self {
        self.width_length = Some(width.into());
        self.height_length = Some(height.into());
        self
    }

    /// Minimum outer width. On conflict with the maximum,
    /// the minimum wins (same normalization as
    /// `BoxConstraints::new`).
    pub fn min_width(mut self, width: impl Into<super::Length>) -> Self {
        self.min_width_length = Some(width.into());
        self
    }

    /// Maximum outer width (see [`View::min_width`] for
    /// conflict precedence).
    pub fn max_width(mut self, width: impl Into<super::Length>) -> Self {
        self.max_width_length = Some(width.into());
        self
    }

    /// Minimum outer height (see [`View::min_width`]).
    pub fn min_height(mut self, height: impl Into<super::Length>) -> Self {
        self.min_height_length = Some(height.into());
        self
    }

    /// Maximum outer height (see [`View::min_width`]).
    pub fn max_height(mut self, height: impl Into<super::Length>) -> Self {
        self.max_height_length = Some(height.into());
        self
    }

    /// Marks this view as loose-fitting flex content
    /// (Phase 07H.2): its flex share reserves space among
    /// siblings, but it keeps its measured size.
    pub(crate) fn set_flex_loose(mut self, loose: bool) -> Self {
        self.flex_loose = loose;
        self
    }

    /// Installs stack positioning (Phase 07H.2).
    pub(crate) fn set_stack_position(mut self, position: StackPosition) -> Self {
        self.stack_position = Some(position);
        self
    }

    /// Marks this subtree as the resolved output of the
    /// `LayoutBuilder` registered under `key` (Phase
    /// 07H.2), so the next measure pass can record the
    /// local constraints it was measured with.
    pub(crate) fn set_layout_builder_key(mut self, key: WidgetKey) -> Self {
        self.layout_builder_key = Some(key);
        self
    }
}

pub fn column(children: impl IntoIterator<Item = View>) -> View {
    View::new(Content::Stack(
        Flow::Fixed(Axis::Vertical),
        children.into_iter().collect(),
    ))
}

pub fn row(children: impl IntoIterator<Item = View>) -> View {
    View::new(Content::Stack(
        Flow::Fixed(Axis::Horizontal),
        children.into_iter().collect(),
    ))
}

/// Places children in a row when they fit the available width, otherwise a
/// column.
pub fn row_or_column(children: impl IntoIterator<Item = View>) -> View {
    View::new(Content::Stack(
        Flow::RowOrColumn,
        children.into_iter().collect(),
    ))
}

/// Clips the child to a scrollable viewport with the given axis and
/// physics (M05.3). Assign the viewport size with `flex`/explicit
/// sizing inside a column; at the root it fills the buffer.
pub fn scroll_view(
    id: ScrollId,
    direction: ScrollDirection,
    physics: ScrollPhysics,
    child: View,
) -> View {
    View::new(Content::Scroll {
        id,
        direction,
        physics,
        child: Box::new(child),
    })
}

/// Applies a render transformation to the child's painted
/// geometry around `origin` (M06.2). Layout is unaffected: the
/// child measures and arranges exactly as if unwrapped. A
/// non-finite transform resolves to identity at composition;
/// a singular transform paints nothing and hit-tests nothing.
pub fn transform_view(transform: Transform2D, origin: TransformOrigin, child: View) -> View {
    View::new(Content::Transform {
        transform,
        origin,
        child: Box::new(child),
    })
}

/// Clips the child to a vertically scrollable viewport. Assign height with `flex`
/// inside a column. At the root it fills the buffer.
pub fn vertical_scroll(id: ScrollId, child: View) -> View {
    scroll_view(
        id,
        ScrollDirection::Vertical,
        ScrollPhysics::Clamping,
        child,
    )
}

/// Clips the child to a horizontally scrollable viewport.
pub fn horizontal_scroll(id: ScrollId, child: View) -> View {
    scroll_view(
        id,
        ScrollDirection::Horizontal,
        ScrollPhysics::Clamping,
        child,
    )
}

/// A button with custom content, including other presentation components.
pub fn button(id: ButtonId, child: View) -> View {
    // Semantics (Phase 07G): a direct text child becomes
    // the button's accessible label. Deeper content gets
    // no label here (callers can attach `.semantics(..)`).
    let text_label = match &child.content {
        Content::Typography { value, .. } if !value.is_empty() => Some(value.clone()),
        _ => None,
    };
    let mut view = column([child]).padding(4).background(Color(90, 224, 190));
    view.button = Some(id);
    if let Some(label) = text_label {
        view = view.semantics(
            super::SemanticsDesc::new(super::AccessibilityRole::Button)
                .label(label)
                .actions(super::SemanticsActions::ACTIVATE),
        );
    }
    view
}

/// Persistent structural node identity (06C.0), computed
/// from the child-index path from the root plus the
/// content kind. Independent of content: the same node
/// keeps its id when its properties change; two siblings
/// with identical content still differ by position.
/// (Reordering moves ids with positions — explicit keys
/// via `live_region`/`button`/`ScrollId` remain the
/// identity for state/bindings, as before.)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct NodeId(pub u64);

impl View {
    pub(crate) fn node_id(path: &[usize], kind_tag: u8) -> NodeId {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        path.hash(&mut hasher);
        kind_tag.hash(&mut hasher);
        NodeId(hasher.finish())
    }

    /// Visual fingerprint (06C.0): everything that can
    /// change the painted result *without* changing the
    /// layout hash — colors, gradients, outlines,
    /// elevation, radius, pressed overlay, layer options,
    /// backdrop sigma, button presence, text color,
    /// TextField editing state, and image identity
    /// (data pointer + length + dimensions, matching the
    /// texture-cache identity policy). Custom subtrees whose
    /// painter supplies a `CustomPaint::fingerprint` mix that
    /// value and stay reusable; those returning `None` report
    /// `has_custom = true` (never reused).
    /// Resource changes that alter painting without
    /// touching the View (font registration) are covered
    /// by including the FontManager generation at the
    /// call site, not here.
    /// Shallow paint fingerprint (06C): only this node's
    /// own paint fields + leaf content, no children.
    /// Used by damage tracking to detect visual changes
    /// that do not move bounds.
    pub(crate) fn paint_fingerprint_shallow(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        mix_color(&mut hasher, self.background);
        mix_color(&mut hasher, self.gradient_end);
        mix_color(&mut hasher, self.outline);
        mix(&mut hasher, self.elevation);
        mix(&mut hasher, self.radius);
        mix(&mut hasher, self.button.map(|b| b.0));
        match &self.pressed_overlay {
            None => 0u8.hash(&mut hasher),
            Some((c, coverage)) => {
                1u8.hash(&mut hasher);
                mix_color(&mut hasher, Some(*c));
                mix(&mut hasher, coverage);
            }
        }
        match &self.layer_options {
            None => 0u8.hash(&mut hasher),
            Some(options) => {
                1u8.hash(&mut hasher);
                mix(&mut hasher, options.opacity);
                mix(&mut hasher, std::mem::discriminant(&options.blend_mode));
                match &options.filter {
                    None => 0u8.hash(&mut hasher),
                    Some(ImageFilter::GaussianBlur { sigma }) => {
                        1u8.hash(&mut hasher);
                        mix(&mut hasher, sigma.to_bits());
                    }
                    Some(ImageFilter::DropShadow {
                        color: dc,
                        offset,
                        blur_sigma,
                        spread,
                    }) => {
                        2u8.hash(&mut hasher);
                        mix(&mut hasher, (dc.r, dc.g, dc.b, dc.a));
                        mix(&mut hasher, offset.x.to_bits());
                        mix(&mut hasher, offset.y.to_bits());
                        mix(&mut hasher, blur_sigma.to_bits());
                        mix(&mut hasher, spread.to_bits());
                    }
                }
            }
        }
        match self.backdrop_blur {
            None => 0u8.hash(&mut hasher),
            Some(sigma) => {
                1u8.hash(&mut hasher);
                mix(&mut hasher, sigma.to_bits());
            }
        }
        fn style_mix<H: Hasher>(hasher: &mut H, style: &crate::typography::TextStyle) {
            style.size.to_bits().hash(hasher);
            style.weight.value().hash(hasher);
            std::mem::discriminant(&style.style).hash(hasher);
            std::mem::discriminant(&style.width).hash(hasher);
            style.letter_spacing.to_bits().hash(hasher);
            if style.language.is_some() {
                style.language.hash(hasher);
            }
            style.line_height.map(|v| v.to_bits()).hash(hasher);
            if !style.scales_with_system {
                false.hash(hasher);
            }
        }
        fn family_mix<H: Hasher>(hasher: &mut H, family: &FontFamily) {
            match family {
                FontFamily::Roboto => 0u8.hash(hasher),
                FontFamily::Custom(name) => {
                    1u8.hash(hasher);
                    name.as_ref().hash(hasher);
                }
            }
        }
        match &self.content {
            Content::Image(image, w, h, opacity) => {
                mix(&mut hasher, 1u8);
                mix(&mut hasher, image.pixels.as_ptr() as usize);
                mix(&mut hasher, image.pixels.len());
                mix(&mut hasher, w);
                mix(&mut hasher, h);
                mix(&mut hasher, opacity);
            }
            Content::Stack(_, _) => mix(&mut hasher, 2u8),
            Content::Scroll {
                direction, physics, ..
            } => {
                mix(&mut hasher, 3u8);
                mix(&mut hasher, std::mem::discriminant(direction));
                mix(&mut hasher, std::mem::discriminant(physics));
            }
            Content::Box { .. } => mix(&mut hasher, 4u8),
            Content::Typography {
                value,
                color: c,
                style,
                family,
                wrap,
                align,
                ..
            } => {
                mix(&mut hasher, 5u8);
                mix_color(&mut hasher, Some(*c));
                value.as_str().hash(&mut hasher);
                style_mix(&mut hasher, style);
                family_mix(&mut hasher, family);
                std::mem::discriminant(wrap).hash(&mut hasher);
                std::mem::discriminant(align).hash(&mut hasher);
            }
            Content::TextField(c) => {
                let TextFieldContent {
                    text,
                    placeholder,
                    style,
                    family,
                    color: c,
                    selection,
                    cursor,
                    scroll_x,
                    multiline,
                    min_lines,
                    max_lines,
                    min_width,
                    scroll_y,
                    placeholder_color,
                    selection_color,
                    cursor_color,
                } = &**c;
                mix(&mut hasher, 6u8);
                let shown: &str = if text.is_empty() {
                    placeholder.as_deref().unwrap_or("")
                } else {
                    text
                };
                shown.hash(&mut hasher);
                style_mix(&mut hasher, style);
                family_mix(&mut hasher, family);
                mix_color(&mut hasher, Some(*c));
                mix(&mut hasher, selection);
                mix(&mut hasher, cursor);
                mix(&mut hasher, scroll_x);
                mix(&mut hasher, *multiline);
                mix(&mut hasher, *min_lines);
                mix(&mut hasher, *max_lines);
                mix(&mut hasher, *min_width);
                mix(&mut hasher, *scroll_y);
                mix_color(&mut hasher, Some(*placeholder_color));
                mix_color(&mut hasher, Some(*selection_color));
                mix_color(&mut hasher, Some(*cursor_color));
            }
            Content::Reveal(..) => mix(&mut hasher, 7u8),
            Content::Spatial { .. } => self.content.mix_spatial(&mut hasher),
            Content::Custom(paint) => {
                mix(&mut hasher, 8u8);
                if let Some(fingerprint) = paint.fingerprint() {
                    mix(&mut hasher, fingerprint);
                }
            }
            Content::SafeArea { .. } => mix(&mut hasher, 9u8),
            Content::Transform {
                transform, origin, ..
            } => {
                mix(&mut hasher, 10u8);
                mix(&mut hasher, transform.a.to_bits());
                mix(&mut hasher, transform.b.to_bits());
                mix(&mut hasher, transform.c.to_bits());
                mix(&mut hasher, transform.d.to_bits());
                mix(&mut hasher, transform.e.to_bits());
                mix(&mut hasher, transform.f.to_bits());
                mix(&mut hasher, origin.hash_bits());
            }
        }
        mix(&mut hasher, std::mem::discriminant(&self.overflow_policy));
        hasher.finish()
    }

    /// Node-local paint fingerprint mix (KPA-II.1): every
    /// field/content mix of the legacy paint walk for this
    /// node only; child recursion lives in `fingerprints`.
    /// Returns whether this node is custom paint.
    fn paint_own_mix(view: &View, hasher: &mut impl std::hash::Hasher) -> bool {
        use std::hash::Hash;
        let mut has_custom = false;
        mix_color(hasher, view.background);
        mix_color(hasher, view.gradient_end);
        mix_color(hasher, view.outline);
        mix(hasher, view.elevation);
        mix(hasher, view.radius);
        mix(hasher, view.button.map(|b| b.0));
        match &view.pressed_overlay {
            None => 0u8.hash(hasher),
            Some((c, coverage)) => {
                1u8.hash(hasher);
                mix_color(hasher, Some(*c));
                mix(hasher, *coverage);
            }
        }
        match &view.layer_options {
            None => 0u8.hash(hasher),
            Some(options) => {
                1u8.hash(hasher);
                mix(hasher, options.opacity);
                mix(hasher, std::mem::discriminant(&options.blend_mode));
                match &options.filter {
                    None => 0u8.hash(hasher),
                    Some(ImageFilter::GaussianBlur { sigma }) => {
                        1u8.hash(hasher);
                        mix(hasher, sigma.to_bits());
                    }
                    Some(ImageFilter::DropShadow {
                        color,
                        offset,
                        blur_sigma,
                        spread,
                    }) => {
                        2u8.hash(hasher);
                        mix(hasher, (color.r, color.g, color.b, color.a));
                        mix(hasher, offset.x.to_bits());
                        mix(hasher, offset.y.to_bits());
                        mix(hasher, blur_sigma.to_bits());
                        mix(hasher, spread.to_bits());
                    }
                }
            }
        }
        match view.backdrop_blur {
            None => 0u8.hash(hasher),
            Some(sigma) => {
                1u8.hash(hasher);
                mix(hasher, sigma.to_bits());
            }
        }
        mix(hasher, std::mem::discriminant(&view.overflow_policy));
        // Structural bindings (M06.3 audit, M06.4 §5): none of
        // these change pixels or layout, but ReusePrevious
        // skips composition and would retain the previous
        // registrations — so any binding change must bust the
        // paint key and recompose (see ADR-R2).
        mix(hasher, view.callback_button.map(|b| b.0));
        for key in &view.gesture_detectors {
            mix(hasher, 31u8);
            mix(hasher, key.scope());
            mix(hasher, key.name());
        }
        if let Some(key) = &view.layout_builder_key {
            mix(hasher, 32u8);
            mix(hasher, key.scope());
            mix(hasher, key.name());
        }
        for key in &view.retained_boundaries {
            mix(hasher, 33u8);
            mix(hasher, key.scope());
            mix(hasher, key.name());
        }
        mix(hasher, &view.live_region);
        match &view.semantics {
            None => {
                0u8.hash(hasher);
            }
            Some(desc) => {
                1u8.hash(hasher);
                mix(hasher, desc.role);
                mix(hasher, &desc.label);
                mix(hasher, &desc.description);
                match &desc.value {
                    None => 0u8.hash(hasher),
                    Some(crate::core::SemanticsValue::Text(text)) => {
                        1u8.hash(hasher);
                        mix(hasher, text);
                    }
                    Some(crate::core::SemanticsValue::Number(n)) => {
                        2u8.hash(hasher);
                        mix(hasher, n.to_bits());
                    }
                    Some(crate::core::SemanticsValue::Bool(b)) => {
                        3u8.hash(hasher);
                        mix(hasher, b);
                    }
                }
                mix(hasher, desc.enabled);
                mix(hasher, desc.checked);
                mix(hasher, desc.selected);
                mix(hasher, desc.expanded);
                mix(hasher, desc.actions.0);
                // Only when set: plain descriptors keep their
                // historical fingerprint.
                if let Some(range) = desc.range {
                    mix(hasher, 34u8);
                    mix(hasher, (range.min.to_bits(), range.max.to_bits()));
                }
                if let Some(live) = desc.live {
                    mix(hasher, 35u8);
                    mix(hasher, live);
                }
                if desc.modal {
                    mix(hasher, 36u8);
                }
                match &desc.widget_key {
                    None => 0u8.hash(hasher),
                    Some(key) => {
                        1u8.hash(hasher);
                        mix(hasher, key.scope());
                        mix(hasher, key.name());
                    }
                }
            }
        }
        match &view.content {
            Content::Image(image, w, h, opacity) => {
                mix(hasher, 1u8);
                mix(hasher, image.pixels.as_ptr() as usize);
                mix(hasher, image.pixels.len());
                mix(hasher, *w);
                mix(hasher, *h);
                mix(hasher, *opacity);
            }
            Content::Stack(flow, children) => {
                mix(hasher, 2u8);
                match flow {
                    Flow::Fixed(Axis::Horizontal) => mix(hasher, 0u8),
                    Flow::Fixed(Axis::Vertical) => mix(hasher, 1u8),
                    Flow::RowOrColumn => mix(hasher, 2u8),
                    Flow::Overlay => mix(hasher, 3u8),
                    Flow::Wrap => mix(hasher, 4u8),
                }
                let _ = children;
            }
            Content::Scroll { .. } | Content::Reveal(_, _) => {
                mix(hasher, 3u8);
            }
            Content::SafeArea { .. } => {
                mix(hasher, 3u8);
            }
            Content::Transform {
                transform,
                origin,
                child: _,
            } => {
                mix(hasher, 10u8);
                mix(hasher, transform.a.to_bits());
                mix(hasher, transform.b.to_bits());
                mix(hasher, transform.c.to_bits());
                mix(hasher, transform.d.to_bits());
                mix(hasher, transform.e.to_bits());
                mix(hasher, transform.f.to_bits());
                mix(hasher, origin.hash_bits());
            }
            Content::Box { .. } => {
                mix(hasher, 4u8);
            }
            Content::Typography { color: c, .. } => {
                mix(hasher, 5u8);
                mix_color(hasher, Some(*c));
            }
            Content::TextField(c) => {
                let TextFieldContent {
                    color: c,
                    selection,
                    cursor,
                    scroll_x,
                    placeholder_color,
                    selection_color,
                    cursor_color,
                    ..
                } = &**c;
                mix(hasher, 6u8);
                mix_color(hasher, Some(*c));
                mix(hasher, *selection);
                mix(hasher, *cursor);
                mix(hasher, *scroll_x);
                mix_color(hasher, Some(*placeholder_color));
                mix_color(hasher, Some(*selection_color));
                mix_color(hasher, Some(*cursor_color));
            }
            Content::Spatial { .. } => view.content.mix_spatial(hasher),
            Content::Custom(paint) => {
                mix(hasher, 8u8);
                match paint.fingerprint() {
                    Some(fingerprint) => mix(hasher, fingerprint),
                    None => has_custom = true,
                }
            }
        }
        has_custom
    }

    /// Unified frame fingerprint (KPA-II.1): one pre-order
    /// walk computing the layout and paint hashes with
    /// independent hashers and field selection. Both outputs
    /// (value and custom flag) are exactly the legacy
    /// `layout_hash`/`paint_hash` results: the per-hasher mix
    /// sequence is unchanged because both legacy walks visited
    /// nodes in the same pre-order. The frame paint key keeps
    /// the two identities separate; this only removes the
    /// duplicate traversal. `layout_hash` remains for
    /// layout-only callers (history diffing, layout streaming)
    /// that must not pay paint mixing on subtrees.
    pub(crate) fn fingerprints(&self) -> ((u64, bool), (u64, bool)) {
        use std::hash::Hasher as _;
        fn walk(
            view: &View,
            layout_hasher: &mut impl std::hash::Hasher,
            paint_hasher: &mut impl std::hash::Hasher,
        ) -> (bool, bool) {
            let mut layout_custom = View::layout_own_mix(view, layout_hasher);
            let mut paint_custom = View::paint_own_mix(view, paint_hasher);
            for child in view.children_views() {
                let (child_layout, child_paint) = walk(child, layout_hasher, paint_hasher);
                layout_custom |= child_layout;
                paint_custom |= child_paint;
            }
            (layout_custom, paint_custom)
        }
        let mut layout_hasher = FxHasher::new();
        let mut paint_hasher = std::collections::hash_map::DefaultHasher::new();
        let (layout_custom, paint_custom) = walk(self, &mut layout_hasher, &mut paint_hasher);
        (
            (layout_hasher.finish(), layout_custom),
            (paint_hasher.finish(), paint_custom),
        )
    }
}

#[cfg(test)]
mod subtree_hash_tests {
    use super::*;
    use crate::widgets::{Column, Text};

    fn tree(leaf: &str) -> View {
        Column::new()
            .child(Text::new("a").build())
            .child(Column::new().child(Text::new(leaf).build()))
            .build()
    }

    fn hashes(view: &View) -> std::collections::HashMap<*const View, (u64, bool)> {
        let mut map = std::collections::HashMap::new();
        view.fill_subtree_layout_hashes(&mut map);
        map
    }

    fn root_hash(view: &View) -> (u64, bool) {
        hashes(view)[&(view as *const View)]
    }

    fn child_hashes(view: &View) -> Vec<(u64, bool)> {
        let map = hashes(view);
        view.children_views()
            .map(|c| map[&(c as *const View)])
            .collect()
    }

    #[test]
    fn subtree_hashes_are_deterministic_and_localized() {
        // KPA-03: identical trees hash identically at every
        // node; changing one leaf invalidates only its own
        // subtree and ancestors, never siblings.
        let a = tree("b");
        let b = tree("b");
        assert_eq!(root_hash(&a), root_hash(&b));
        assert_eq!(child_hashes(&a), child_hashes(&b));

        let c = tree("c");
        assert_ne!(root_hash(&a), root_hash(&c));
        let (a_children, c_children) = (child_hashes(&a), child_hashes(&c));
        assert_eq!(
            a_children[0], c_children[0],
            "unchanged sibling keeps its hash"
        );
        assert_ne!(a_children[1], c_children[1], "changed subtree rehashes");
    }

    #[test]
    fn trailing_nul_texts_hash_differently() {
        // KPA-07B hasher review: byte-slice hashing must mix
        // the length, or texts differing only by trailing
        // NULs collide into the same layout identity and
        // could reuse each other's skeletons.
        let a = Text::new("a").build();
        let b = Text::new("a\0").build();
        assert_ne!(a.layout_hash(), b.layout_hash());
        let c = Text::new("a\0\0").build();
        assert_ne!(a.layout_hash(), c.layout_hash());
        assert_ne!(b.layout_hash(), c.layout_hash());
    }

    #[test]
    fn subtree_hash_propagates_custom_flag() {
        struct Stub;
        impl crate::CustomPaint for Stub {
            fn measure(&self) -> (usize, usize) {
                (10, 10)
            }
            fn paint(&self, _canvas: &mut dyn crate::PaintSink) {}
        }
        let plain = tree("b");
        assert!(!root_hash(&plain).1);
        let custom = Column::new()
            .child(Text::new("a").build())
            .child(crate::widgets::Custom::from_paint(Stub))
            .build();
        assert!(root_hash(&custom).1, "Custom anywhere taints the root");
    }
}

#[cfg(test)]
mod fingerprint_tests {
    use super::*;
    use crate::Color;
    use crate::widgets::{Column, Custom, Text, Widget};

    struct Stub;
    impl crate::CustomPaint for Stub {
        fn measure(&self) -> (usize, usize) {
            (10, 10)
        }
        fn paint(&self, _c: &mut dyn crate::PaintSink) {}
    }

    fn wide3() -> View {
        Column::new()
            .child(Text::new("a").build())
            .child(Text::new("bb").build())
            .child(Text::new("ccc").build())
            .build()
    }

    #[test]
    fn fused_fingerprints_preserve_legacy_values() {
        // Golden values captured from the pre-fusion legacy
        // walks (KPA-II.1): fusion must not change either
        // identity, only the number of traversals.
        assert_eq!(
            Text::new("hello").build().fingerprints(),
            ((6352956210091349337, false), (299994487204608202, false))
        );
        assert_eq!(
            wide3().fingerprints(),
            ((12366523607150176618, false), (15141033982745059032, false))
        );
        let nested = Column::new()
            .child(Text::new("a").build())
            .child(Column::new().child(Text::new("b").build()))
            .child(Custom::from_paint(Stub))
            .build();
        assert_eq!(
            nested.fingerprints(),
            ((15475363369356375891, true), (6816507189136015148, true))
        );
        // The layout-only walk stays consistent with the fused
        // layout output for subtree callers.
        assert_eq!(nested.layout_hash(), nested.fingerprints().0);
    }

    #[test]
    fn paint_only_change_keeps_layout_identity() {
        let plain = Text::new("a").build();
        let painted = plain.clone().background(Color(10, 20, 30));
        let (layout_a, paint_a) = plain.fingerprints();
        let (layout_b, paint_b) = painted.fingerprints();
        assert_eq!(layout_a, layout_b, "background is paint-only");
        assert_ne!(paint_a, paint_b);
    }

    #[test]
    fn layout_only_change_keeps_paint_identity() {
        let a = Column::new()
            .padding(4)
            .child(Text::new("x").build())
            .build();
        let b = Column::new()
            .padding(16)
            .child(Text::new("x").build())
            .build();
        let (layout_a, paint_a) = a.fingerprints();
        let (layout_b, paint_b) = b.fingerprints();
        assert_ne!(layout_a, layout_b, "padding is layout identity");
        assert_eq!(paint_a, paint_b, "padding never mixes into paint");
    }

    struct Fingerprinted(u64);
    impl crate::CustomPaint for Fingerprinted {
        fn measure(&self) -> (usize, usize) {
            (10, 10)
        }
        fn paint(&self, _c: &mut dyn crate::PaintSink) {}
        fn fingerprint(&self) -> Option<u64> {
            Some(self.0)
        }
    }

    #[test]
    fn fingerprinted_custom_content_is_reusable_and_hash_sensitive() {
        let a = Custom::from_paint(Fingerprinted(7)).build();
        let same = Custom::from_paint(Fingerprinted(7)).build();
        let changed = Custom::from_paint(Fingerprinted(8)).build();

        assert_eq!(a.fingerprints(), same.fingerprints());
        let ((layout_a, layout_custom), (paint_a, paint_custom)) = a.fingerprints();
        assert!(
            !layout_custom && !paint_custom,
            "fingerprinted custom paint must not disable frame reuse"
        );
        let ((layout_b, _), (paint_b, _)) = changed.fingerprints();
        assert_ne!(layout_a, layout_b);
        assert_ne!(paint_a, paint_b);
        assert_ne!(
            a.paint_fingerprint_shallow(),
            changed.paint_fingerprint_shallow()
        );

        let column = Column::new().child(a).build();
        let ((_, layout_custom), (_, paint_custom)) = column.fingerprints();
        assert!(!layout_custom && !paint_custom);

        let tainted = Column::new().child(Custom::from_paint(Stub)).build();
        assert!(tainted.fingerprints().0.1);
        assert!(tainted.fingerprints().1.1);
    }

    #[test]
    fn child_reorder_changes_both_identities() {
        let a = wide3();
        let reordered = Column::new()
            .child(Text::new("ccc").build())
            .child(Text::new("bb").build())
            .child(Text::new("a").build())
            .build();
        let (layout_a, paint_a) = a.fingerprints();
        let (layout_b, paint_b) = reordered.fingerprints();
        assert_ne!(layout_a, layout_b);
        assert_ne!(paint_a, paint_b);
    }
}

#[cfg(test)]
mod pack_len_tests {
    use super::{BOX_LEN_NONE, pack_len, unpack_len};

    #[test]
    fn pack_unpack_round_trip_and_saturation() {
        assert_eq!(unpack_len(pack_len(None)), None);
        assert_eq!(unpack_len(pack_len(Some(0))), Some(0));
        assert_eq!(unpack_len(pack_len(Some(12345))), Some(12345));
        // Absurd sizes saturate below the sentinel instead of
        // aliasing None.
        assert_eq!(
            unpack_len(pack_len(Some(usize::MAX))),
            Some((u32::MAX - 1) as usize)
        );
        assert_eq!(pack_len(Some(usize::MAX)), u32::MAX - 1);
        assert_ne!(pack_len(Some(usize::MAX)), BOX_LEN_NONE);
    }
}
