//! Composition walk: consumes the Layout result and emits a
//! `DisplayList` (it no longer rasterizes onto the surface),
//! while still registering the interactive areas.
//!
//! Paint order, clipping and scroll are the same as when it
//! painted directly: the list's clip stack (PushClip/PopClip)
//! reproduces the clips this walk used to pass to Painter —
//! PushClip in Box/Reveal (the node's `bounds`), in a Scroll's
//! visible content and in a TextField's content (its
//! `bounds`); everything else inherits the ancestor clip, as
//! before. Interaction info (hit areas, scroll areas, offsets)
//! is still registered here because it is Layout output, not
//! backend output.

use std::collections::HashMap;

use crate::core::{
    AccessibilityRole, ImageFilter, LayerOptions, Paint, Path, Point, Rect, SemanticsActions,
    SemanticsDesc, SemanticsId, SemanticsNode, SemanticsScroll, Transform2D,
};
use crate::{Color, Content, ScrollId};

use super::canvas::Canvas;
use super::commands::DrawCommand;
use super::display_list::DisplayList;
use super::frame::{DetectorArea, HitArea, ScrollArea, TextHitArea};
use super::layout::Layout;
#[cfg(debug_assertions)]
use super::layout_debug::OverflowAxis;
use super::layout_debug::{LayoutDebugConfig, OverflowReport};
use super::painter::RoundedRect;
use super::surface::Clip;

/// Composition context for a single walk: emits commands into
/// the list and registers interactive areas.
pub(super) struct Compositor<'list> {
    pub(super) list: &'list mut DisplayList,
    pub(super) semantics: &'list mut Vec<crate::widgets::SemanticsNode>,
    /// Nodes already collected per base id: repeats take
    /// the next ordinal, so ids stay unique in O(1).
    pub(super) semantics_ordinals: HashMap<SemanticsId, usize>,
    /// Collected ancestors of the view being painted.
    pub(super) semantics_open: Vec<OpenSemantics>,
    /// Also collect scrolled-out content (assistive
    /// technology connected); otherwise culled subtrees
    /// cost nothing.
    pub(super) semantics_offscreen: bool,
    pub(super) hit_areas: &'list mut Vec<HitArea>,
    pub(super) detector_areas: &'list mut Vec<DetectorArea>,
    pub(super) scroll_areas: &'list mut Vec<ScrollArea>,
    pub(super) scroll_states: &'list mut HashMap<ScrollId, super::frame::ScrollState>,
    pub(super) text_areas: &'list mut Vec<TextHitArea>,
    pub(super) pressed: Option<crate::ButtonId>,
    /// Same user text scale the layout pass measured with.
    pub(super) text_scale: f32,
    /// Physical pixels per logical pixel.
    pub(super) density: f32,
    /// Layout debug inspector configuration (Phase 07H.2).
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub(super) debug_config: LayoutDebugConfig,
    /// Overflow reports collected this walk (debug only;
    /// always empty in release).
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub(super) overflow_reports: &'list mut Vec<OverflowReport>,
    /// Inspector capture accumulator (M09.2); `None` when
    /// inspection is disabled. Capture only ever runs in
    /// debug builds (see `capture_inspector`).
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub(super) inspector: Option<&'list mut crate::widgets::inspector::RawCapture>,
    /// This frame's damage rects `(x0, y0, x1, y1)` logical,
    /// for the damage inspector overlay.
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub(super) damage: &'list [(i32, i32, i32, i32)],
}

/// A collected node whose subtree is still being walked.
pub(super) struct OpenSemantics {
    index: usize,
    /// Pressable view without a descriptor: kept only when
    /// its content provides a name.
    inferred: bool,
}

type LogicalRect = (f32, f32, f32, f32);

/// Semantics collection: one node per described view, linked
/// to its closest collected ancestor.
impl Compositor<'_> {
    fn open_semantics(
        &mut self,
        view: &crate::View,
        bounds: LogicalRect,
        visible: Option<LogicalRect>,
    ) {
        if let Some(desc) = &view.semantics {
            self.push_semantics(desc, None, view.button, bounds, visible, false);
        } else if view.button.is_some()
            && !self
                .semantics_open
                .last()
                .is_some_and(|open| is_control(&self.semantics[open.index]))
        {
            let desc =
                SemanticsDesc::new(AccessibilityRole::Button).actions(SemanticsActions::ACTIVATE);
            self.push_semantics(&desc, None, view.button, bounds, visible, true);
        }
    }

    fn open_scroll_semantics(
        &mut self,
        scroll: SemanticsScroll,
        bounds: LogicalRect,
        visible: Option<LogicalRect>,
    ) {
        if scroll.max_offset.0 <= 0.0 && scroll.max_offset.1 <= 0.0 {
            return;
        }
        let mut actions = SemanticsActions::none();
        if scroll.position.0 < scroll.max_offset.0 || scroll.position.1 < scroll.max_offset.1 {
            actions = actions.union(SemanticsActions::SCROLL_FORWARD);
        }
        if scroll.position.0 > 0.0 || scroll.position.1 > 0.0 {
            actions = actions.union(SemanticsActions::SCROLL_BACKWARD);
        }
        let desc = SemanticsDesc::new(AccessibilityRole::ScrollArea).actions(actions);
        self.push_semantics(&desc, Some(scroll), None, bounds, visible, false);
    }

    fn push_semantics(
        &mut self,
        desc: &SemanticsDesc,
        scroll: Option<SemanticsScroll>,
        button_id: Option<crate::ButtonId>,
        bounds: LogicalRect,
        visible: Option<LogicalRect>,
        inferred: bool,
    ) {
        let parent = self
            .semantics_open
            .last()
            .map(|open| self.semantics[open.index].id);
        let base = match scroll {
            Some(scroll) => SemanticsId::for_scroll(scroll.id),
            None => crate::widgets::semantics_id(
                desc.widget_key.as_ref(),
                desc.role,
                desc.label.as_deref(),
                parent,
            ),
        };
        let ordinal = self.semantics_ordinals.entry(base).or_insert(0);
        let id = base.with_ordinal(*ordinal);
        *ordinal += 1;
        let mut actions = desc.actions;
        if self
            .semantics_open
            .iter()
            .any(|open| self.semantics[open.index].scroll.is_some())
        {
            actions = actions.union(SemanticsActions::SCROLL_TO);
        }
        if desc.modal {
            let mut ancestors = self.semantics_open.iter().map(|open| open.index).peekable();
            for (index, node) in self.semantics.iter_mut().enumerate() {
                if ancestors.next_if_eq(&index).is_none() {
                    node.blocked = true;
                }
            }
        }
        self.semantics_open.push(OpenSemantics {
            index: self.semantics.len(),
            inferred,
        });
        self.semantics.push(SemanticsNode {
            id,
            parent,
            role: desc.role,
            label: desc.label.clone(),
            description: desc.description.clone(),
            value: desc.value.clone(),
            bounds,
            visible_bounds: visible,
            button_id,
            widget_key: desc.widget_key.clone(),
            enabled: desc.enabled,
            checked: desc.checked,
            selected: desc.selected,
            expanded: desc.expanded,
            actions,
            range: desc.range,
            live: desc.live,
            modal: desc.modal,
            focused: false,
            blocked: false,
            merged: false,
            scroll,
        });
    }

    /// Closes every node opened above `depth`, resolving the
    /// names that come from content.
    fn close_semantics(&mut self, depth: usize) {
        while self.semantics_open.len() > depth {
            let Some(open) = self.semantics_open.pop() else {
                return;
            };
            let (head, content) = self.semantics.split_at_mut(open.index + 1);
            let node = &mut head[open.index];
            let is_text = |child: &SemanticsNode| {
                matches!(
                    child.role,
                    AccessibilityRole::Text | AccessibilityRole::Heading | AccessibilityRole::Image
                ) && !child.merged
            };
            if is_control(node) {
                let mut name: Vec<&str> = Vec::new();
                for child in content.iter_mut().filter(|child| is_text(child)) {
                    child.merged = true;
                    if let Some(label) = child.label.as_deref()
                        && !label.is_empty()
                        && node.description.as_deref() != Some(label)
                    {
                        name.push(label);
                    }
                }
                if node.label.is_none() && !name.is_empty() {
                    node.label = Some(name.join(", "));
                }
            } else if node.label.is_none() && node.live.is_some() {
                let text: Vec<&str> = content
                    .iter()
                    .filter(|child| is_text(child))
                    .filter_map(|child| child.label.as_deref())
                    .collect();
                if !text.is_empty() {
                    node.label = Some(text.join(", "));
                }
            } else if node.label.is_none() && node.role == AccessibilityRole::Dialog {
                node.label = content
                    .iter()
                    .find(|child| child.role == AccessibilityRole::Heading)
                    .or_else(|| content.iter().find(|child| is_text(child)))
                    .and_then(|child| child.label.clone());
            }
            if open.inferred && node.label.is_none() {
                let (id, parent) = (node.id, node.parent);
                for child in content {
                    if child.parent == Some(id) {
                        child.parent = parent;
                    }
                }
                self.semantics.remove(open.index);
            }
        }
    }

    /// Collects a subtree that paint culled, so assistive
    /// technology can still reach content scrolled out of
    /// view. Zero-size subtrees are collapsed on purpose and
    /// stay hidden.
    fn collect_offscreen_semantics(&mut self, layout: &Layout<'_>, x: i128, y: i128) {
        if layout.width == 0 || layout.height == 0 {
            return;
        }
        let depth = self.semantics_open.len();
        let bounds = (
            x as f32,
            y as f32,
            layout.width as f32,
            layout.height as f32,
        );
        self.open_semantics(layout.view, bounds, None);
        let mut content = (
            x + layout.view.padding as i128,
            y + layout.view.padding as i128,
        );
        if let Content::Scroll { id, .. } = &layout.view.content
            && let Some((_, _, child)) = layout.children.first()
        {
            let inset = layout.view.padding.saturating_mul(2);
            let viewport = (
                layout.width.saturating_sub(inset) as f32,
                layout.height.saturating_sub(inset) as f32,
            );
            let position = self
                .scroll_states
                .get(id)
                .copied()
                .unwrap_or_default()
                .position;
            let scroll = SemanticsScroll {
                id: *id,
                position,
                max_offset: (
                    (child.width as f32 - viewport.0).max(0.0),
                    (child.height as f32 - viewport.1).max(0.0),
                ),
                viewport,
            };
            let bounds = (content.0 as f32, content.1 as f32, viewport.0, viewport.1);
            self.open_scroll_semantics(scroll, bounds, None);
            content.0 -= position.0.round() as i128;
            content.1 -= position.1.round() as i128;
        }
        for (dx, dy, child) in &layout.children {
            self.collect_offscreen_semantics(
                child,
                content.0 + *dx as i128,
                content.1 + *dy as i128,
            );
        }
        self.close_semantics(depth);
    }
}

/// Announced as one unit together with its text content.
fn is_control(node: &SemanticsNode) -> bool {
    node.role.is_control()
        || (node.role == AccessibilityRole::ListItem
            && node.actions.contains(SemanticsActions::ACTIVATE))
}

impl<'list> Compositor<'list> {
    /// Pushes a layout-space clip rect: axis clip when the
    /// accumulated transform is identity (exact legacy
    /// behavior), exact transformed clip otherwise.
    fn push_clip(&mut self, clip: Clip, rect: Rect, to_device: Transform2D) {
        if to_device.is_identity() {
            self.list.push(DrawCommand::PushClip(clip));
        } else {
            self.list.push(DrawCommand::PushTransformedClip {
                rect,
                transform: to_device,
            });
        }
    }

    /// Fills a rounded rect (layout space): optimized fill when
    /// untransformed, transformed path otherwise (gradient
    /// endpoints mapped into device space, as Canvas does).
    fn push_fill(&mut self, rect: RoundedRect, top: Color, bottom: Color, to_device: Transform2D) {
        if to_device.is_identity() {
            self.list
                .push(DrawCommand::FillRoundedRect { rect, top, bottom });
            return;
        }
        // KPA-II.4B: pure integral translation takes the same
        // span-fill path with the rect baked to device space,
        // pixel-identical to identity rendering at that
        // position (mirrors the canvas R06.2 contract).
        if to_device.a == 1.0
            && to_device.d == 1.0
            && to_device.b == 0.0
            && to_device.c == 0.0
            && to_device.e.is_finite()
            && to_device.f.is_finite()
            && to_device.e.fract() == 0.0
            && to_device.f.fract() == 0.0
        {
            let moved = RoundedRect {
                x: rect.x + to_device.e as i128,
                y: rect.y + to_device.f as i128,
                ..rect
            };
            self.list.push(DrawCommand::FillRoundedRect {
                rect: moved,
                top,
                bottom,
            });
            return;
        }
        let mut path = Path::new();
        path.add_rounded_rect(
            Rect::new(
                rect.x as f32,
                rect.y as f32,
                rect.width as f32,
                rect.height as f32,
            ),
            rect.radius as f32,
        );
        let paint = if top == bottom {
            Paint::solid(top)
        } else {
            Paint {
                brush: crate::core::Brush::LinearGradient {
                    from: to_device.map_point(Point::new(rect.x as f32, rect.y as f32)),
                    to: to_device.map_point(Point::new(
                        rect.x as f32,
                        (rect.y + rect.height as i128) as f32,
                    )),
                    top,
                    bottom,
                },
                ..Paint::default()
            }
        };
        self.list.push(DrawCommand::DrawPath {
            path,
            transform: to_device,
            paint,
        });
    }

    /// Elevation shadow (M06.6): the native analytic command
    /// whenever the accumulated transform is a pure translation
    /// (identity included) — the rect simply moves. Under any
    /// rotation/scale/mirror the analytic path cannot follow,
    /// so the expanded silhouette is rasterized into its own
    /// layer and Gaussian-blurred (sigma 0.6*depth, the same
    /// precedent both backends use for in-layer shadows), which
    /// keeps the falloff instead of a hard-edged halo. The
    /// silhouette sits in its own layer so the blur never
    /// touches the card fill painted right after it. Bounds
    /// are the device-space AABB; backends add the filter
    /// margin, and `effect_margin` reserves the matching
    /// damage extent for elevation.
    fn push_shadow(&mut self, rect: RoundedRect, depth: u8, to_device: Transform2D) {
        let translation_only =
            to_device.a == 1.0 && to_device.b == 0.0 && to_device.c == 0.0 && to_device.d == 1.0;
        if translation_only {
            let moved = RoundedRect {
                x: rect.x + to_device.e.round() as i128,
                y: rect.y + to_device.f.round() as i128,
                ..rect
            };
            self.list
                .push(DrawCommand::DrawShadow { rect: moved, depth });
            return;
        }
        let expand = f32::from(depth);
        let logical = Rect::new(
            rect.x as f32 - expand,
            rect.y as f32 - expand * 0.5,
            rect.width as f32 + 2.0 * expand,
            rect.height as f32 + 2.0 * expand,
        );
        let mut path = Path::new();
        path.add_rounded_rect(logical, rect.radius as f32 + expand);
        let peak = (24.0 + f64::from(depth.min(16)) * 3.0)
            .round()
            .clamp(0.0, 255.0) as u8;
        self.list.push(DrawCommand::BeginLayer {
            options: LayerOptions {
                filter: Some(ImageFilter::GaussianBlur {
                    sigma: expand * 0.6,
                }),
                ..LayerOptions::default()
            },
            bounds: Some(to_device.map_rect(logical)),
        });
        self.list.push(DrawCommand::DrawPath {
            path,
            transform: to_device,
            paint: Paint {
                // Matches the native painter's shadow color.
                brush: crate::core::Brush::Solid(Color(0, 15, 11)),
                opacity: peak,
                ..Paint::default()
            },
        });
        self.list.push(DrawCommand::EndLayer);
    }

    // The walk carries layout position, clip, accumulated
    // transform, overflow suppression and the debug path as
    // separate parameters by design (one recursive walk).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint(
        &mut self,
        layout: &Layout<'_>,
        x: i128,
        y: i128,
        clip: Clip,
        to_device: Transform2D,
        suppress_overflow: bool,
        path: &mut Vec<usize>,
    ) {
        let depth = self.semantics_open.len();
        self.paint_node(layout, x, y, clip, to_device, suppress_overflow, path);
        self.close_semantics(depth);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_node(
        &mut self,
        layout: &Layout<'_>,
        x: i128,
        y: i128,
        clip: Clip,
        to_device: Transform2D,
        suppress_overflow: bool,
        path: &mut Vec<usize>,
    ) {
        // Render transformation accumulated for this subtree
        // (M06.2): `to_device` maps layout space to device
        // space. A Transform node composes its local matrix
        // around its resolved origin; a singular or non-finite
        // accumulation paints nothing and registers nothing.
        let to_device = match &layout.view.content {
            Content::Transform {
                transform, origin, ..
            } => {
                let local = if transform.is_finite() {
                    *transform
                } else {
                    Transform2D::IDENTITY
                };
                let (ox, oy) = origin.resolve(layout.width as f32, layout.height as f32);
                let wrap = Transform2D::from_translation(ox, oy)
                    .concat(local)
                    .concat(Transform2D::from_translation(-ox, -oy));
                let composed = to_device
                    .concat(Transform2D::from_translation(x as f32, y as f32))
                    .concat(wrap)
                    .concat(Transform2D::from_translation(-(x as f32), -(y as f32)));
                if composed.inverse().is_none() {
                    return;
                }
                composed
            }
            _ => to_device,
        };
        // Inspector capture (M09.2) at paint entry: covers
        // every laid-out node, including clip-culled ones
        // the walk is about to skip below.
        #[cfg(debug_assertions)]
        self.capture_inspector(layout, x, y, clip, to_device, path);
        let intersected = clip.intersect(x, y, layout.width, layout.height);
        // Under a non-identity transform the layout-space rect
        // may be disjoint from the layout clip while its device
        // image still intersects the device clip: paint proceeds
        // (device clips decide visibility) with empty hit bounds.
        let transformed_disjoint = intersected.is_none() && !to_device.is_identity();
        let bounds = match intersected {
            Some(bounds) => bounds,
            None if transformed_disjoint => Clip {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            None => {
                if self.semantics_offscreen
                    && self
                        .semantics_open
                        .iter()
                        .any(|open| self.semantics[open.index].scroll.is_some())
                {
                    self.collect_offscreen_semantics(layout, x, y);
                }
                // LAY-07 (Phase M03): zero-size nodes intersect
                // nothing and would otherwise escape the
                // inspector entirely (a zero-height Scroll with
                // content renders nothing, silently). In debug
                // builds, still visit degenerate subtrees so
                // the overlay can report them.
                #[cfg(debug_assertions)]
                {
                    if matches!(layout.view.content, Content::Scroll { .. }) && layout.height == 0 {
                        self.debug_overlay(layout, x, y, suppress_overflow, path);
                    } else if layout.width == 0 || layout.height == 0 {
                        let content_x = x + layout.view.padding as i128;
                        let content_y = y + layout.view.padding as i128;
                        for (dx, dy, child) in &layout.children {
                            self.paint(
                                child,
                                content_x + *dx as i128,
                                content_y + *dy as i128,
                                clip,
                                to_device,
                                suppress_overflow,
                                path,
                            );
                        }
                    }
                }
                return;
            }
        };
        // Visual effects wrap the whole subtree (background,
        // content and children) in an offscreen layer. Layout
        // and hit areas registered below are untouched: effects
        // never enlarge the interactive area. Identity options
        // (the default) emit nothing and cost nothing.
        let layer_options = layout
            .view
            .layer_options
            .filter(|options| !options.is_identity());
        let node_rect = Rect::new(
            x as f32,
            y as f32,
            layout.width as f32,
            layout.height as f32,
        );
        // Layout-space rect backing device clip pushes: the
        // ancestor-intersected bounds, or the full node rect
        // when layout-disjoint but device-intersecting.
        let clip_rect = if transformed_disjoint {
            node_rect
        } else {
            Rect::new(
                bounds.left as f32,
                bounds.top as f32,
                (bounds.right - bounds.left) as f32,
                (bounds.bottom - bounds.top) as f32,
            )
        };
        let device_inverse = if to_device.is_identity() {
            None
        } else {
            to_device.inverse()
        };
        let device_bounds = |rect: Rect| -> Rect {
            if to_device.is_identity() {
                rect
            } else {
                to_device.map_rect(rect)
            }
        };
        // Semantics collection (Phase 07G): nodes are recorded
        // in paint order with logical bounds and stay open
        // until this subtree finishes (see `paint`).
        let logical = |rect: Rect| (rect.x, rect.y, rect.width, rect.height);
        let visible = logical(device_bounds(clip_rect));
        self.open_semantics(
            layout.view,
            logical(device_bounds(node_rect)),
            Some(visible),
        );
        if let Some(sigma) = layout
            .view
            .backdrop_blur
            .filter(|s| *s > 0.0 && s.is_finite())
        {
            self.list.push(DrawCommand::DrawBackdropBlur {
                rect: device_bounds(node_rect),
                sigma,
                opacity: 255,
            });
        }
        if let Some(options) = layer_options {
            self.list.push(DrawCommand::BeginLayer {
                options,
                bounds: Some(device_bounds(node_rect)),
            });
        }
        if let Some(top) = layout.view.background {
            let pressed = is_pressed(layout, self.pressed);
            let overlay = layout.view.pressed_overlay.filter(|_| pressed);
            let tint = |color: Color| {
                overlay.map_or(color, |(overlay, coverage)| color.mix(overlay, coverage))
            };
            let radius = layout
                .view
                .radius
                .min(layout.width / 2)
                .min(layout.height / 2);
            let depth = if pressed {
                layout.view.elevation / 2
            } else {
                layout.view.elevation
            };
            let rect = RoundedRect {
                x,
                y,
                width: layout.width,
                height: layout.height,
                radius,
            };
            if depth > 0 {
                self.push_shadow(rect, depth, to_device);
            }
            let bottom = tint(layout.view.gradient_end.unwrap_or(top));
            let top = tint(top);
            // The fill used to paint with clip = node bounds
            // (not the inherited one): at fractional density that
            // clip is what guarantees shared edges with no gaps.
            // The shadow, instead, used the inherited clip
            // (emitted above, outside this Push/Pop).
            self.push_clip(bounds, clip_rect, to_device);
            if let Some(outline) = layout.view.outline {
                // Border = full fill + inset interior, as the
                // former two-step paint_surface did.
                self.push_fill(rect, outline, outline, to_device);
                if layout.width > 2 && layout.height > 2 {
                    self.push_fill(rect.inset(), top, bottom, to_device);
                }
            } else {
                self.push_fill(rect, top, bottom, to_device);
            }
            self.list.push(DrawCommand::PopClip);
        } else if let Some(outline) = layout.view.outline
            && layout.width > 0
            && layout.height > 0
        {
            // Nothing to inset over: stroke the border itself,
            // so what lies behind stays visible.
            let mut path = Path::new();
            path.add_rounded_rect(
                Rect::new(
                    x as f32 + 0.5,
                    y as f32 + 0.5,
                    layout.width as f32 - 1.0,
                    layout.height as f32 - 1.0,
                ),
                (layout
                    .view
                    .radius
                    .min(layout.width / 2)
                    .min(layout.height / 2) as f32
                    - 0.5)
                    .max(0.0),
            );
            self.push_clip(bounds, clip_rect, to_device);
            self.list.push(DrawCommand::DrawPath {
                path,
                transform: to_device,
                paint: Paint::stroke(outline, 1.0),
            });
            self.list.push(DrawCommand::PopClip);
        }
        if let Some(id) = layout.view.button {
            self.hit_areas.push(HitArea {
                id,
                clip: bounds,
                inverse: device_inverse,
            });
        }
        for key in &layout.view.gesture_detectors {
            self.detector_areas.push(DetectorArea {
                key: key.clone(),
                clip: bounds,
                inverse: device_inverse,
            });
        }
        // OverflowPolicy::Clip (Phase 07H.2): clip the
        // content paint to this node's rect. Kinds that
        // already clip to bounds (Box/Reveal/SafeArea/
        // Custom/TextField/Image and Scroll's viewport)
        // need no extra clip. Hit areas above are
        // registered from `bounds` either way.
        let clip_for_content = layout.view.overflow_policy == crate::OverflowPolicy::Clip
            && !matches!(
                layout.view.content,
                Content::Box { .. }
                    | Content::Reveal(..)
                    | Content::SafeArea { .. }
                    | Content::Custom(_)
                    | Content::TextField { .. }
                    | Content::Image(..)
                    | Content::Spatial { .. }
                    | Content::Scroll { .. }
                    | Content::Transform { .. }
            );
        if clip_for_content {
            self.push_clip(bounds, clip_rect, to_device);
        }
        let content_x = x + layout.view.padding as i128;
        let content_y = y + layout.view.padding as i128;
        match &layout.view.content {
            Content::Image(image, _, _, opacity) => {
                let inset = layout.view.padding.saturating_mul(2);
                // The image also painted with clip = bounds.
                self.push_clip(bounds, clip_rect, to_device);
                self.list.push(DrawCommand::DrawImage {
                    image: image.clone(),
                    rect: RoundedRect {
                        x: content_x,
                        y: content_y,
                        width: layout.width.saturating_sub(inset),
                        height: layout.height.saturating_sub(inset),
                        radius: layout.view.radius,
                    },
                    opacity: *opacity,
                    transform: to_device,
                });
                self.list.push(DrawCommand::PopClip);
            }
            Content::Spatial {
                content, placement, ..
            } => {
                let inset = layout.view.padding.saturating_mul(2);
                let rect = RoundedRect {
                    x: content_x,
                    y: content_y,
                    width: layout.width.saturating_sub(inset),
                    height: layout.height.saturating_sub(inset),
                    radius: layout.view.radius,
                };
                if let Some(placement) = placement {
                    placement.set(
                        Rect::new(
                            rect.x as f32,
                            rect.y as f32,
                            rect.width as f32,
                            rect.height as f32,
                        ),
                        to_device,
                        self.density,
                    );
                }
                self.push_clip(bounds, clip_rect, to_device);
                self.list.push(DrawCommand::DrawSpatial {
                    content: content.clone(),
                    rect,
                    transform: to_device,
                });
                self.list.push(DrawCommand::PopClip);
            }
            Content::Typography {
                value,
                color,
                style,
                family,
                wrap,
                align,
            } => {
                // Paint breaks at the MEASURED width
                // (LAY-15, Phase M03): the painter re-layouts
                // with this max_width, so feeding it the
                // arranged width let stretch/flex allotments
                // silently re-wrap text differently from
                // measure. Ancestor clips still bound the
                // painted result to the arranged rect.
                let inner_width = layout
                    .measured_width
                    .saturating_sub(layout.view.padding.saturating_mul(2));
                self.list.push(DrawCommand::DrawText {
                    x: content_x,
                    y: content_y,
                    value: value.clone(),
                    color: *color,
                    family: family.clone(),
                    style: style.scaled(self.text_scale),
                    wrap: *wrap,
                    align: *align,
                    max_width: Some(inner_width as f32),
                    transform: to_device,
                });
            }
            Content::Scroll {
                id,
                direction,
                physics,
                ..
            } => {
                let inset = layout.view.padding.saturating_mul(2);
                let width = layout.width.saturating_sub(inset);
                let height = layout.height.saturating_sub(inset);
                if let Some(viewport) = bounds.intersect(content_x, content_y, width, height) {
                    let (offset_x, offset_y, child) = &layout.children[0];
                    let max_offset = (
                        child.width.saturating_sub(width) as f32,
                        child.height.saturating_sub(height) as f32,
                    );
                    let mut state = self.scroll_states.get(id).copied().unwrap_or_default();
                    // Write-back clamp (GST-13 lossy policy): the
                    // stored logical position never exceeds the
                    // current range; overscroll is visual only.
                    let clamp_component = |v: f32, max: f32| {
                        if v.is_finite() {
                            v.clamp(0.0, max.max(0.0))
                        } else {
                            0.0
                        }
                    };
                    state.position.0 = clamp_component(state.position.0, max_offset.0);
                    state.position.1 = clamp_component(state.position.1, max_offset.1);
                    if state.position == (0.0, 0.0) && state.overscroll == (0.0, 0.0) {
                        self.scroll_states.remove(id);
                    } else {
                        self.scroll_states.insert(*id, state);
                    }
                    self.scroll_areas.push(ScrollArea {
                        id: *id,
                        clip: viewport,
                        inverse: device_inverse,
                        device_aabb: if to_device.is_identity() {
                            None
                        } else {
                            Some(to_device.map_rect(Rect::new(
                                viewport.left as f32,
                                viewport.top as f32,
                                (viewport.right - viewport.left) as f32,
                                (viewport.bottom - viewport.top) as f32,
                            )))
                        },
                        direction: *direction,
                        physics: *physics,
                        max_offset,
                        viewport: (width, height),
                        content_extent: (child.width, child.height),
                    });
                    let area = Rect::new(
                        content_x as f32,
                        content_y as f32,
                        width as f32,
                        height as f32,
                    );
                    let visible_area = Rect::new(
                        viewport.left as f32,
                        viewport.top as f32,
                        (viewport.right - viewport.left) as f32,
                        (viewport.bottom - viewport.top) as f32,
                    );
                    self.open_scroll_semantics(
                        SemanticsScroll {
                            id: *id,
                            position: state.position,
                            max_offset,
                            viewport: (width as f32, height as f32),
                        },
                        logical(device_bounds(area)),
                        Some(logical(device_bounds(visible_area))),
                    );
                    let effective = state.effective();
                    let child_x =
                        content_x + *offset_x as i128 - effective.0.max(-1.0e9).round() as i128;
                    let child_y =
                        content_y + *offset_y as i128 - effective.1.max(-1.0e9).round() as i128;
                    // The child rect is the full content extent at
                    // its translated origin; intersecting with the
                    // viewport width instead would wrongly cull
                    // every item once a horizontal offset exceeds
                    // one viewport (visible at the content end).
                    if let Some(content_clip) =
                        viewport.intersect(child_x, child_y, child.width, child.height)
                    {
                        let viewport_rect = Rect::new(
                            viewport.left as f32,
                            viewport.top as f32,
                            (viewport.right - viewport.left) as f32,
                            (viewport.bottom - viewport.top) as f32,
                        );
                        self.push_clip(content_clip, viewport_rect, to_device);
                        self.push_debug_path(path, 0);
                        // The Scroll node itself is exempt
                        // (its content extent is the scrollable
                        // range), but descendants are not: an
                        // inner box overflowing its own
                        // constraints inside scrolled content
                        // is still a layout bug worth flagging.
                        // The scrolled child is arranged at its
                        // natural size, so no false positives
                        // arise at the top of the subtree.
                        self.paint(
                            child,
                            child_x,
                            child_y,
                            content_clip,
                            to_device,
                            suppress_overflow,
                            path,
                        );
                        self.pop_debug_path(path);
                        self.list.push(DrawCommand::PopClip);
                    }
                }
            }
            Content::TextField(c) => {
                let crate::core::TextFieldContent {
                    text,
                    color,
                    placeholder,
                    style,
                    family,
                    selection,
                    cursor,
                    scroll_x,
                    multiline,
                    min_lines: _,
                    max_lines: _,
                    min_width: _,
                    scroll_y,
                    placeholder_color,
                    selection_color,
                    cursor_color,
                } = &**c;
                let inset = layout.view.padding.saturating_mul(2);
                let inner_w = layout.width.saturating_sub(inset) as f32;
                let inner_h = layout.height.saturating_sub(inset);
                let shown: &str = if text.is_empty() {
                    placeholder.as_deref().unwrap_or("")
                } else {
                    text
                };
                // Prefer the downstream edge at directional boundaries.
                let pos_of = |offset: usize| -> (f32, f32) {
                    if let Some(&(cell, y)) =
                        layout.text_cells.iter().find(|(c, _)| c.start == offset)
                    {
                        return (if cell.rtl { cell.right } else { cell.left }, y);
                    }
                    if let Some(&(cell, y)) =
                        layout.text_cells.iter().find(|(c, _)| c.end == offset)
                    {
                        return (if cell.rtl { cell.left } else { cell.right }, y);
                    }
                    layout
                        .text_positions
                        .iter()
                        .find(|&&(byte, _, _)| byte == offset)
                        .map(|&(_, x, y)| (x, y))
                        .unwrap_or((0.0, 0.0))
                };
                // Horizontal scroll is single-line only:
                // multiline text wraps instead.
                let eff_x = if *multiline {
                    0.0
                } else {
                    let text_w = layout
                        .text_positions
                        .iter()
                        .map(|&(_, x, _)| x)
                        .fold(0.0f32, f32::max);
                    let max_scroll = (text_w - inner_w).max(0.0);
                    let mut eff = (*scroll_x as f32).clamp(0.0, max_scroll);
                    if let Some(cursor_offset) = cursor {
                        let cx = pos_of(*cursor_offset).0;
                        if cx < eff {
                            eff = cx;
                        } else if cx >= eff + inner_w {
                            eff = cx - inner_w + 1.0;
                        }
                        eff = eff.clamp(0.0, max_scroll);
                    }
                    eff
                };
                // Vertical scroll is multiline only and
                // follows the same keep-cursor-visible rule
                // over the natural text height.
                let eff_y = if *multiline {
                    let max_scroll = (layout.text_height as f32 - inner_h as f32).max(0.0);
                    let mut eff = (*scroll_y as f32).clamp(0.0, max_scroll);
                    if let Some(cursor_offset) = cursor {
                        let cy = pos_of(*cursor_offset).1;
                        if cy < eff {
                            eff = cy;
                        } else if cy >= eff + inner_h as f32 {
                            eff = cy - inner_h as f32 + 1.0;
                        }
                        eff = eff.clamp(0.0, max_scroll);
                    }
                    eff
                } else {
                    0.0
                };
                let eff_x_i = eff_x as i128;
                let eff_y_i = eff_y as i128;
                // All field content goes under its bounds: the
                // clip the former walk passed to selection,
                // typography and cursor alike.
                self.push_clip(bounds, clip_rect, to_device);
                // A logical selection can occupy several visual runs.
                if selection.1 > selection.0 {
                    let mut ranges: Vec<(f32, f32, f32)> = Vec::new();
                    for &(cell, y) in layout.text_cells.iter() {
                        if cell.start >= selection.1 || cell.end <= selection.0 {
                            continue;
                        }
                        if let Some(last) = ranges.last_mut()
                            && last.2 == y
                            && cell.left <= last.1 + 0.01
                        {
                            last.1 = last.1.max(cell.right);
                        } else {
                            ranges.push((cell.left, cell.right, y));
                        }
                    }
                    for (left, right, y) in ranges {
                        let x0 = content_x + left as i128 - eff_x_i;
                        let x1 = content_x + right as i128 - eff_x_i;
                        if x1 <= x0 {
                            continue;
                        }
                        self.push_fill(
                            RoundedRect {
                                x: x0,
                                y: if *multiline {
                                    content_y + y as i128 - eff_y_i
                                } else {
                                    content_y
                                },
                                width: (x1 - x0) as usize,
                                height: if *multiline {
                                    layout.text_line_height.max(1)
                                } else {
                                    inner_h
                                },
                                radius: 0,
                            },
                            *selection_color,
                            *selection_color,
                            to_device,
                        );
                    }
                }
                // Typographic hit-testing (absolute positions).
                if let Some(id) = layout.view.button {
                    let positions = layout
                        .text_positions
                        .iter()
                        .map(|&(byte, x, y)| {
                            (
                                byte,
                                content_x + x as i128 - eff_x_i,
                                content_y + y as i128 - eff_y_i,
                            )
                        })
                        .collect();
                    self.text_areas.push(TextHitArea {
                        id,
                        positions,
                        line_height: layout.text_line_height.max(1) as i128,
                        inverse: device_inverse,
                    });
                }
                self.list.push(DrawCommand::DrawText {
                    x: content_x - eff_x_i,
                    y: content_y - eff_y_i,
                    transform: to_device,
                    value: shown.to_string(),
                    color: if text.is_empty() {
                        *placeholder_color
                    } else {
                        *color
                    },
                    family: family.clone(),
                    style: style.scaled(self.text_scale),
                    // Paint wraps at the measured width (the
                    // same bound measure used), never wider.
                    wrap: if *multiline {
                        crate::typography::TextWrap::Word
                    } else {
                        crate::typography::TextWrap::None
                    },
                    align: crate::typography::TextAlign::Start,
                    max_width: if *multiline {
                        Some(layout.measured_width.saturating_sub(inset) as f32)
                    } else {
                        None
                    },
                });
                // Cursor (over text and selection).
                if let Some(cursor_offset) = cursor {
                    let (cx, cy) = pos_of(*cursor_offset);
                    let (cursor_y, cursor_h) = if *multiline {
                        (
                            content_y + cy as i128 - eff_y_i,
                            layout.text_line_height.max(1),
                        )
                    } else {
                        (content_y, inner_h)
                    };
                    self.push_fill(
                        RoundedRect {
                            x: content_x + cx as i128 - eff_x_i,
                            y: cursor_y,
                            width: 1,
                            height: cursor_h,
                            radius: 0,
                        },
                        *cursor_color,
                        *cursor_color,
                        to_device,
                    );
                }
                self.list.push(DrawCommand::PopClip);
            }
            Content::Custom(paint) => {
                // Custom vector content paints under its bounds,
                // in local coordinates from the content origin.
                self.push_clip(bounds, clip_rect, to_device);
                {
                    let mut canvas =
                        Canvas::with_origin(self.list, content_x as f32, content_y as f32);
                    canvas.premultiply_global(to_device);
                    canvas.set_local_bounds(Rect::new(
                        0.0,
                        0.0,
                        layout
                            .width
                            .saturating_sub(layout.view.padding.saturating_mul(2))
                            as f32,
                        layout
                            .height
                            .saturating_sub(layout.view.padding.saturating_mul(2))
                            as f32,
                    ));
                    paint.paint(&mut canvas);
                }
                self.list.push(DrawCommand::PopClip);
            }
            Content::Transform { .. } => {
                // Passthrough with the composed transform already
                // folded into `to_device` at entry. No clip is
                // pushed here: a render transform is layout-
                // transparent, so visual overflow beyond the
                // layout rect must not be clipped by this node
                // (ancestor clips still apply on the stack).
                let (dx, dy, child) = &layout.children[0];
                self.push_debug_path(path, 0);
                let child_suppress = suppress_overflow
                    || layout.view.overflow_policy == crate::OverflowPolicy::Allow;
                self.paint(
                    child,
                    content_x + *dx as i128,
                    content_y + *dy as i128,
                    bounds,
                    to_device,
                    child_suppress,
                    path,
                );
                self.pop_debug_path(path);
            }
            Content::Box { .. } | Content::Reveal(..) | Content::SafeArea { .. } => {
                let (dx, dy, child) = &layout.children[0];
                self.push_clip(bounds, clip_rect, to_device);
                self.push_debug_path(path, 0);
                // OverflowPolicy::Allow is inherited: an
                // allowing container opts its whole subtree
                // out of reporting (Phase 07H.2).
                let child_suppress = suppress_overflow
                    || layout.view.overflow_policy == crate::OverflowPolicy::Allow;
                self.paint(
                    child,
                    content_x + *dx as i128,
                    content_y + *dy as i128,
                    bounds,
                    to_device,
                    child_suppress,
                    path,
                );
                self.pop_debug_path(path);
                self.list.push(DrawCommand::PopClip);
            }
            Content::Stack(..) => {
                let overlays = matches!(
                    layout.view.content,
                    Content::Stack(crate::core::Flow::Overlay, _)
                );
                let child_suppress = suppress_overflow
                    || layout.view.overflow_policy == crate::OverflowPolicy::Allow;
                for (index, (dx, dy, child)) in layout.children.iter().enumerate() {
                    self.push_debug_path(path, index);
                    // Overlay layers above the base may
                    // legitimately extend past the base
                    // rect: they are exempt from overflow
                    // reporting (bounds overlays still draw).
                    let suppress = child_suppress || (overlays && index > 0);
                    self.paint(
                        child,
                        content_x + *dx as i128,
                        content_y + *dy as i128,
                        clip,
                        to_device,
                        suppress,
                        path,
                    );
                    self.pop_debug_path(path);
                }
            }
        }
        if clip_for_content {
            self.list.push(DrawCommand::PopClip);
        }
        // Layout debug inspector (Phase 07H.2): compiled
        // out entirely in release builds.
        #[cfg(debug_assertions)]
        self.debug_overlay(layout, x, y, suppress_overflow, path);
        if layer_options.is_some() {
            self.list.push(DrawCommand::EndLayer);
        }
    }

    #[cfg(debug_assertions)]
    fn push_debug_path(&self, path: &mut Vec<usize>, index: usize) {
        if self.debug_config.overflow || self.inspector.is_some() {
            path.push(index);
        }
    }

    #[cfg(not(debug_assertions))]
    fn push_debug_path(&self, _path: &mut Vec<usize>, _index: usize) {}

    #[cfg(debug_assertions)]
    fn pop_debug_path(&self, path: &mut Vec<usize>) {
        if self.debug_config.overflow || self.inspector.is_some() {
            path.pop();
        }
    }

    #[cfg(not(debug_assertions))]
    fn pop_debug_path(&self, _path: &mut Vec<usize>) {}

    /// Root-level inspector overlays drawn after the whole
    /// tree painted (Phase 07H.2): hit-test regions and
    /// damage rects. Debug builds only.
    #[cfg(debug_assertions)]
    pub(super) fn debug_root_overlays(&mut self) {
        if self.debug_config.hit_regions {
            let clips: Vec<Clip> = self.hit_areas.iter().map(|area| area.clip).collect();
            for clip in clips {
                let (w, h) = (
                    clip.right.saturating_sub(clip.left),
                    clip.bottom.saturating_sub(clip.top),
                );
                self.debug_outline(
                    clip.left as i128,
                    clip.top as i128,
                    w,
                    h,
                    Color(120, 255, 140),
                );
            }
        }
        if self.debug_config.damage {
            let rects: Vec<(i32, i32, i32, i32)> = self.damage.to_vec();
            for (x0, y0, x1, y1) in rects {
                self.debug_outline(
                    x0 as i128,
                    y0 as i128,
                    (x1 - x0).max(0) as usize,
                    (y1 - y0).max(0) as usize,
                    Color(255, 120, 255),
                );
            }
        }
    }

    /// Captures one node into the inspector snapshot
    /// (M09.2, debug builds only): records measured vs
    /// allocated geometry, actual constraints, transform,
    /// effective clip and overflow amounts from the live
    /// layout pass. Text payloads are reduced to lengths
    /// here; raw widget keys stay crate-internal for the
    /// Runtime-boundary conversion.
    #[cfg(debug_assertions)]
    fn capture_inspector(
        &mut self,
        layout: &Layout<'_>,
        x: i128,
        y: i128,
        clip: Clip,
        to_device: crate::core::Transform2D,
        path: &[usize],
    ) {
        use crate::widgets::inspector::{
            InspectorConstraints, InspectorTransform, RawInspectorNode, presented_aabb,
        };
        let Some(capture) = self.inspector.as_deref_mut() else {
            return;
        };
        if capture.is_full() {
            capture.mark_truncated();
            return;
        }
        let view = layout.view;
        let (kind, scroll_id, transform, text_len) = match &view.content {
            Content::Image(..) => ("Image", None, None, None),
            Content::Spatial { .. } => ("SpatialView", None, None, None),
            Content::Stack(flow, _) => (
                match flow {
                    crate::core::Flow::Overlay => "StackOverlay",
                    _ => "Stack",
                },
                None,
                None,
                None,
            ),
            Content::Transform {
                transform, origin, ..
            } => {
                let (origin_kind, origin_xy) = match origin {
                    crate::core::TransformOrigin::TopLeft => (0u8, (0.0, 0.0)),
                    crate::core::TransformOrigin::Center => (1u8, (0.5, 0.5)),
                    crate::core::TransformOrigin::BottomRight => (2u8, (1.0, 1.0)),
                    crate::core::TransformOrigin::Fractional { x, y } => (3u8, (*x, *y)),
                    crate::core::TransformOrigin::Point { x, y } => (4u8, (*x, *y)),
                };
                (
                    "Transform",
                    None,
                    Some(InspectorTransform {
                        a: transform.a,
                        b: transform.b,
                        c: transform.c,
                        d: transform.d,
                        e: transform.e,
                        f: transform.f,
                        origin_kind,
                        origin_xy,
                    }),
                    None,
                )
            }
            Content::Scroll { id, .. } => ("Scroll", Some(*id), None, None),
            Content::Box { .. } => ("Box", None, None, None),
            Content::Typography { value, .. } => {
                ("Typography", None, None, Some(value.chars().count()))
            }
            Content::Reveal(..) => ("Reveal", None, None, None),
            Content::TextField(c) => ("TextField", None, None, Some(c.text.chars().count())),
            Content::Custom(..) => ("Custom", None, None, None),
            Content::SafeArea { .. } => ("SafeArea", None, None, None),
        };
        let (sem_role, label_len, value_len, widget_key) = match &view.semantics {
            Some(desc) => (
                Some(desc.role),
                desc.label.as_ref().map(|label| label.chars().count()),
                desc.value.as_ref().and_then(|value| match value {
                    crate::widgets::SemanticsValue::Text(text) => Some(text.chars().count()),
                    _ => None,
                }),
                desc.widget_key.clone(),
            ),
            None => (None, None, None, None),
        };
        let logical = (
            x as f32,
            y as f32,
            layout.width as f32,
            layout.height as f32,
        );
        let suppressed = view.overflow_policy == crate::OverflowPolicy::Allow;
        let overflow = if suppressed {
            [0, 0, 0, 0]
        } else {
            let (left, top, right, bottom) = overflow_amounts(layout);
            [left, top, right, bottom]
        };
        capture.push(RawInspectorNode {
            path: path.to_vec(),
            kind,
            button_id: view.button.or(view.callback_button),
            scroll_id,
            widget_key,
            logical,
            presented: presented_aabb(to_device, logical),
            measured: (layout.measured_width, layout.measured_height),
            constraints: view
                .layout_builder_key
                .as_ref()
                .map(|_| InspectorConstraints::from(layout.local_constraints)),
            transform,
            clip: (
                clip.left as f32,
                clip.top as f32,
                clip.right as f32,
                clip.bottom as f32,
            ),
            overflow,
            semantics_role: sem_role,
            label_len,
            value_len,
            text_len,
            retained_keys: view.retained_boundaries.clone(),
            has_gesture_detector: !view.gesture_detectors.is_empty(),
            has_layout_builder: view.layout_builder_key.is_some(),
        });
    }

    /// Per-node inspector overlays (Phase 07H.2), drawn
    /// over the node's painted subtree. Debug builds only;
    /// never registers hit areas, semantics or damage.
    #[cfg(debug_assertions)]
    fn debug_overlay(
        &mut self,
        layout: &Layout<'_>,
        x: i128,
        y: i128,
        suppress_overflow: bool,
        path: &[usize],
    ) {
        let config = self.debug_config;
        if !config.any() {
            return;
        }
        let (w, h) = (layout.width, layout.height);
        if config.overflow
            && !suppress_overflow
            && layout.view.overflow_policy != crate::OverflowPolicy::Allow
            // Scrollable overflow is valid by design —
            // except a degenerate zero-height Scroll with
            // content, which renders nothing (LAY-07).
            && !(matches!(layout.view.content, Content::Scroll { .. }) && layout.height > 0)
        {
            let (left, top, right, bottom) = overflow_amounts(layout);
            let amounts = [
                (OverflowAxis::Left, left),
                (OverflowAxis::Top, top),
                (OverflowAxis::Right, right),
                (OverflowAxis::Bottom, bottom),
            ];
            let mut any = false;
            for (axis, amount) in amounts {
                if amount == 0 {
                    continue;
                }
                any = true;
                self.overflow_reports.push(OverflowReport {
                    kind: overflow_kind_name(layout),
                    label: layout
                        .view
                        .live_region_name()
                        .map(str::to_owned)
                        .or_else(|| {
                            layout
                                .view
                                .semantics
                                .as_ref()
                                .and_then(|desc| desc.label.clone())
                        }),
                    path: path.to_vec(),
                    axis,
                    amount,
                    allocated: (w, h),
                    measured: (layout.measured_width, layout.measured_height),
                    bounds: (x as f32, y as f32, w as f32, h as f32),
                });
                let band = (6 + amount / 8).min(20) as i128;
                let (bx, by, bw, bh) = match axis {
                    OverflowAxis::Right => (x + w as i128 - band, y, band, h as i128),
                    OverflowAxis::Left => (x, y, band, h as i128),
                    OverflowAxis::Bottom => (x, y + h as i128 - band, w as i128, band),
                    OverflowAxis::Top => (x, y, w as i128, band),
                };
                self.debug_hazard_band(bx, by, bw.max(0) as usize, bh.max(0) as usize);
            }
            let _ = any;
        }
        if config.bounds {
            self.debug_outline(x, y, w, h, Color(0, 200, 255));
        }
        if config.padding {
            let (pl, pt, pr, pb) = layout.safe_pad;
            let inset = layout.view.padding;
            if inset > 0 || pl + pt + pr + pb > 0 {
                self.debug_outline(
                    x + (inset + pl) as i128,
                    y + (inset + pt) as i128,
                    w.saturating_sub(2 * inset + pl + pr),
                    h.saturating_sub(2 * inset + pt + pb),
                    Color(255, 140, 0),
                );
            }
        }
        if config.safe_area && matches!(layout.view.content, Content::SafeArea { .. }) {
            let (pl, pt, pr, pb) = layout.safe_pad;
            if pl + pt + pr + pb > 0 {
                let inset = layout.view.padding;
                self.debug_outline(
                    x + inset as i128,
                    y + inset as i128,
                    w.saturating_sub(2 * inset),
                    h.saturating_sub(2 * inset),
                    Color(255, 0, 255),
                );
            }
        }
        if config.constraints && (layout.measured_width != w || layout.measured_height != h) {
            self.debug_outline(
                x,
                y,
                layout.measured_width,
                layout.measured_height,
                Color(255, 60, 60),
            );
        }
        if config.baselines && layout.baseline > 0 && w > 0 {
            self.debug_fill(x, y + layout.baseline as i128, w, 1, Color(170, 120, 255));
        }
    }

    #[cfg(debug_assertions)]
    fn debug_fill(&mut self, x: i128, y: i128, w: usize, h: usize, color: Color) {
        if w == 0 || h == 0 {
            return;
        }
        self.list.push(DrawCommand::FillRoundedRect {
            rect: RoundedRect {
                x,
                y,
                width: w,
                height: h,
                radius: 0,
            },
            top: color,
            bottom: color,
        });
    }

    #[cfg(debug_assertions)]
    fn debug_outline(&mut self, x: i128, y: i128, w: usize, h: usize, color: Color) {
        if w == 0 || h == 0 {
            return;
        }
        self.debug_fill(x, y, w, 1, color);
        if h > 1 {
            self.debug_fill(x, y + h as i128 - 1, w, 1, color);
        }
        if h > 2 {
            self.debug_fill(x, y + 1, 1, h - 2, color);
            if w > 1 {
                self.debug_fill(x + w as i128 - 1, y + 1, 1, h - 2, color);
            }
        }
    }

    /// Yellow/black hazard checkerboard over a band rect.
    #[cfg(debug_assertions)]
    fn debug_hazard_band(&mut self, x: i128, y: i128, w: usize, h: usize) {
        const CELL: i128 = 6;
        let yellow = Color(255, 214, 0);
        let black = Color(20, 20, 20);
        let mut cy = 0i128;
        while (cy as usize) < h {
            let mut cx = 0i128;
            while (cx as usize) < w {
                let cell_w = (w as i128 - cx).clamp(0, CELL) as usize;
                let cell_h = (h as i128 - cy).clamp(0, CELL) as usize;
                let even = ((cx / CELL) + (cy / CELL)) % 2 == 0;
                self.debug_fill(
                    x + cx,
                    y + cy,
                    cell_w,
                    cell_h,
                    if even { yellow } else { black },
                );
                cx += CELL;
            }
            cy += CELL;
        }
    }
}

/// Whether the node shows the pressed look: it is the pressed
/// button, or the minimum-size box drawn around it.
pub(super) fn is_pressed(layout: &Layout<'_>, pressed: Option<crate::ButtonId>) -> bool {
    pressed.is_some()
        && (layout.view.button == pressed
            || (layout.view.button.is_none()
                && layout.view.pressed_overlay.is_some()
                && layout
                    .children
                    .iter()
                    .any(|(_, _, child)| child.view.button == pressed)))
}

/// Spill amounts `(left, top, right, bottom)` in logical
/// px for one node: how far its measured content extends
/// past its allocated rect. Children contribute their
/// measured sizes at their arranged offsets (offsets are
/// unsigned, so far-edge spill is exact; near-edge spill
/// is attributed for aligned single-child boxes whose
/// oversized child saturates the offset to zero).
#[cfg(debug_assertions)]
fn overflow_amounts(layout: &Layout<'_>) -> (usize, usize, usize, usize) {
    let padding = layout.view.padding;
    let (mut extent_r, mut extent_b) = (0usize, 0usize);
    // Overlay layers above the base are exempt by design
    // (LAY-06): only the base child defines the extent.
    let overlay = matches!(
        layout.view.content,
        Content::Stack(crate::core::Flow::Overlay, _)
    );
    for (index, (dx, dy, child)) in layout.children.iter().enumerate() {
        if overlay && index > 0 {
            continue;
        }
        extent_r = extent_r.max(
            padding
                .saturating_add(*dx)
                .saturating_add(child.measured_width),
        );
        extent_b = extent_b.max(
            padding
                .saturating_add(*dy)
                .saturating_add(child.measured_height),
        );
    }
    if layout.children.is_empty() {
        extent_r = layout.measured_width;
        extent_b = layout.measured_height;
    }
    let mut right = extent_r.saturating_sub(layout.width);
    let mut bottom = extent_b.saturating_sub(layout.height);
    // LAY-04 (Phase M03): also compare against the offered
    // constraints. When a parent "grows" the allocated
    // rect to the measured size, allocated-based spill
    // reads zero even though the content exceeds what was
    // offered (root/stretch false negatives).
    if let Some(max_w) = layout.local_constraints.max_width {
        right = right.max(extent_r.saturating_sub(max_w));
    }
    if let Some(max_h) = layout.local_constraints.max_height {
        bottom = bottom.max(extent_b.saturating_sub(max_h));
    }
    let (mut left, mut top) = (0usize, 0usize);
    if let Some((_, _, child)) = layout.children.first() {
        let (halign, valign) = match &layout.view.content {
            Content::Box { halign, valign, .. } => (*halign, *valign),
            _ => (
                crate::HorizontalAlignment::Start,
                crate::VerticalAlignment::Start,
            ),
        };
        let excess_w = child.measured_width.saturating_sub(child.width);
        let excess_h = child.measured_height.saturating_sub(child.height);
        match halign {
            crate::HorizontalAlignment::End => {
                left = excess_w;
                right = right.saturating_sub(excess_w);
            }
            crate::HorizontalAlignment::Center => {
                left = excess_w / 2;
                right = right.saturating_sub(excess_w / 2);
            }
            crate::HorizontalAlignment::Start => {}
        }
        match valign {
            crate::VerticalAlignment::End => {
                top = excess_h;
                bottom = bottom.saturating_sub(excess_h);
            }
            crate::VerticalAlignment::Center => {
                top = excess_h / 2;
                bottom = bottom.saturating_sub(excess_h / 2);
            }
            crate::VerticalAlignment::Start => {}
        }
    }
    (left, top, right, bottom)
}

/// Content kind name for overflow reports.
#[cfg(debug_assertions)]
fn overflow_kind_name(layout: &Layout<'_>) -> &'static str {
    use crate::core::Flow;
    match &layout.view.content {
        Content::Image(..) => "Image",
        Content::Spatial { .. } => "SpatialView",
        Content::Stack(flow, _) => match flow {
            Flow::Fixed(crate::core::Axis::Horizontal) => "Row",
            Flow::Fixed(crate::core::Axis::Vertical) => "Column",
            Flow::RowOrColumn => "RowOrColumn",
            Flow::Overlay => "Stack",
            Flow::Wrap => "Wrap",
        },
        Content::Scroll { direction, .. } => match direction {
            crate::core::ScrollDirection::Vertical => "VerticalScroll",
            crate::core::ScrollDirection::Horizontal => "HorizontalScroll",
        },
        Content::Box { .. } => "Box",
        Content::Typography { .. } => "Text",
        Content::TextField { .. } => "TextField",
        Content::Reveal(..) => "Reveal",
        Content::Custom(_) => "Custom",
        Content::SafeArea { .. } => "SafeArea",
        Content::Transform { .. } => "Transform",
    }
}
