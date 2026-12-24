//! Overlay stack and composition (Phase 07D).
//!
//! An [`OverlayStack`] is an application-owned, typed list
//! of overlay entries (id, kind, modality, payload). The
//! app builds one [`OverlayView`] per entry during its
//! build and composes everything through [`overlay_host`],
//! which renders the base view plus, per entry, an optional
//! modal barrier and a viewport-aware placement wrapper.
//! Later entries paint and hit-test above earlier ones;
//! a modal barrier blocks the base (and lower overlays)
//! because hit-testing resolves to the topmost area.
//!
//! Modal overlays are expected to be built inside
//! `BuildContext::with_overlay_scope` so focus cycling is
//! trapped inside them and focus is restored on close
//! (see `runtime::focus`). Bindings need no manual cleanup:
//! they are re-registered every build, so closing an
//! overlay drops its bindings on the next rebuild.
//!
//! Placement adapts to the [`ViewportInfo`] (Phase 07C):
//! dialogs center within the visible area, bottom sheets
//! and snackbars sit at the bottom above keyboard
//! occlusion, and anchored menus clamp/flip inside the
//! viewport instead of overflowing.

use crate::core::{Content, Flow};
use crate::{BoxConstraints, ButtonId, Color, HorizontalAlignment, View, Widget};

use super::animation::{AnimationSpec, SwitchTransition};
use super::constrained::ConstrainedBox;
use super::responsive::ViewportInfo;
use super::state::BuildContext;
use super::{Align, Button, Column, Row, SizedBox, VerticalAlignment, WidgetKey};

/// Stable overlay identity, assigned explicitly by the app
/// (same pattern as `ButtonId`: no automatic ids).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OverlayId(pub u64);

/// Visual kind of an overlay; drives default modality,
/// dismissal and placement in `overlay_host`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayKind {
    Dialog,
    AlertDialog,
    ContextMenu,
    PopupMenu,
    BottomSheet,
    Snackbar,
}

impl OverlayKind {
    /// Modal by default (all kinds except `Snackbar`).
    pub fn modal_by_default(&self) -> bool {
        !matches!(self, OverlayKind::Snackbar)
    }

    /// Dismissible by tapping the barrier by default.
    pub fn dismiss_by_default(&self) -> bool {
        !matches!(self, OverlayKind::Snackbar)
    }
}

/// One entry of an [`OverlayStack`]: identity, presentation
/// flags and the application's typed payload.
#[derive(Clone, Debug)]
pub struct OverlayEntry<D> {
    pub id: OverlayId,
    pub kind: OverlayKind,
    pub modal: bool,
    pub dismiss_on_barrier: bool,
    /// Marked for exit animation (Phase 07F): animated
    /// hosts render it fading/sliding out (barrier above
    /// the panel) until its controller completes, then the
    /// app prunes it from the stack.
    pub closing: bool,
    pub data: D,
}

impl<D> OverlayEntry<D> {
    pub fn new(id: OverlayId, kind: OverlayKind, data: D) -> Self {
        Self {
            id,
            kind,
            modal: kind.modal_by_default(),
            dismiss_on_barrier: kind.dismiss_by_default(),
            closing: false,
            data,
        }
    }

    pub fn modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    pub fn dismiss_on_barrier(mut self, dismiss: bool) -> Self {
        self.dismiss_on_barrier = dismiss;
        self
    }
}

/// Application-owned stack of overlays, bottom-to-top.
/// Mutated from click/back handlers, read during builds.
#[derive(Clone, Debug, Default)]
pub struct OverlayStack<D> {
    entries: Vec<OverlayEntry<D>>,
}

impl<D> OverlayStack<D> {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Pushes an entry on top. Duplicate ids are ignored
    /// (returns `false`) so re-clicks cannot double-open.
    pub fn push(&mut self, entry: OverlayEntry<D>) -> bool {
        if self.contains(entry.id) {
            return false;
        }
        self.entries.push(entry);
        true
    }

    /// Removes and returns the entry with `id`, if present.
    pub fn close(&mut self, id: OverlayId) -> Option<OverlayEntry<D>> {
        let index = self.entries.iter().position(|entry| entry.id == id)?;
        Some(self.entries.remove(index))
    }

    /// Marks an entry for exit animation instead of
    /// removing it now (Phase 07F). Animated hosts keep
    /// rendering it (barrier above the panel) until its
    /// controller completes; the app then removes it with
    /// `close`/`pop`/`retain`.
    pub fn begin_close(&mut self, id: OverlayId) -> bool {
        match self.entries.iter_mut().find(|entry| entry.id == id) {
            Some(entry) => {
                entry.closing = true;
                true
            }
            None => false,
        }
    }

    /// Removes and returns the topmost entry.
    pub fn pop(&mut self) -> Option<OverlayEntry<D>> {
        self.entries.pop()
    }

    /// The topmost entry (last pushed).
    pub fn top(&self) -> Option<&OverlayEntry<D>> {
        self.entries.last()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, OverlayEntry<D>> {
        self.entries.iter()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, id: OverlayId) -> bool {
        self.entries.iter().any(|entry| entry.id == id)
    }

    pub fn get(&self, id: OverlayId) -> Option<&OverlayEntry<D>> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// Whether any entry blocks interaction with the base.
    pub fn has_modal(&self) -> bool {
        self.entries.iter().any(|entry| entry.modal)
    }

    /// Drops every entry matching `keep == false`
    /// (e.g. replacing the current snackbar).
    pub fn retain(&mut self, keep: impl FnMut(&OverlayEntry<D>) -> bool) {
        self.entries.retain(keep);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// A built overlay, ready to compose: content view plus
/// presentation flags. Apps build these during their build
/// from their `OverlayStack` entries.
pub struct OverlayView {
    pub kind: OverlayKind,
    pub modal: bool,
    pub dismiss_on_barrier: bool,
    /// Anchor rectangle in logical px (x, y, width, height)
    /// for anchored menus (context/popup).
    pub anchor: Option<(f32, f32, f32, f32)>,
    /// Enter/exit animation (Phase 07F): controller key +
    /// spec claimed through the animated host. `closing`
    /// plays it in reverse and keeps the barrier above the
    /// panel until completion.
    pub anim_key: Option<WidgetKey>,
    pub anim_spec: Option<AnimationSpec>,
    pub transition: SwitchTransition,
    pub closing: bool,
    pub content: View,
}

impl OverlayView {
    pub fn new(kind: OverlayKind, content: impl Widget) -> Self {
        Self {
            kind,
            modal: kind.modal_by_default(),
            dismiss_on_barrier: kind.dismiss_by_default(),
            anchor: None,
            anim_key: None,
            anim_spec: None,
            transition: SwitchTransition::Fade,
            closing: false,
            content: content.build(),
        }
    }

    /// Enables enter/exit animation driven by a controller
    /// claimed under `key` in animated hosts.
    pub fn animated(
        mut self,
        key: WidgetKey,
        spec: AnimationSpec,
        transition: SwitchTransition,
    ) -> Self {
        self.anim_key = Some(key);
        self.anim_spec = Some(spec);
        self.transition = transition;
        self
    }

    pub fn closing(mut self, closing: bool) -> Self {
        self.closing = closing;
        self
    }

    pub fn modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    pub fn dismiss_on_barrier(mut self, dismiss: bool) -> Self {
        self.dismiss_on_barrier = dismiss;
        self
    }

    /// Anchors the overlay at a logical rect (e.g. captured
    /// from a pointer sample on the hosting control).
    pub fn anchor(mut self, x: f32, y: f32, width: f32, height: f32) -> Self {
        self.anchor = Some((x, y, width, height));
        self
    }
}

const SCRIM: Color = Color(0, 0, 0);
const SCRIM_OPACITY: u8 = 110;
/// Assumed menu size for clamp/flip estimates.
const MENU_ESTIMATE_W: f32 = 280.0;
const MENU_ESTIMATE_H: f32 = 180.0;

fn to_usize(value: f32) -> usize {
    if value.is_finite() && value > 0.0 {
        value.round() as usize
    } else {
        0
    }
}

fn full_wrapper(width: usize, height: usize, viewport: &ViewportInfo, child: View) -> View {
    // The overlay layer itself is arranged over the full
    // node rect by the engine (Flow::Overlay), so wrappers
    // must not impose the *frame* size: the host node may
    // be a sub-rect of the frame (e.g. a Scaffold body),
    // and an explicit frame-sized wrapper would overflow
    // it (snackbars clipped at the bottom, Phase 07D
    // device validation). Only an overlay keyboard needs
    // the explicit visible-height box; resized hosts
    // already shrank the node.
    if viewport.keyboard_height > 0.0 && width > 0 && height > 0 {
        SizedBox::new().size(width, height).child(child).build()
    } else {
        child
    }
}

fn constrained(content: View, max_width: f32, max_height: f32) -> View {
    ConstrainedBox::new(BoxConstraints {
        min_width: 0,
        max_width: (max_width > 0.0).then_some(to_usize(max_width)),
        min_height: 0,
        max_height: (max_height > 0.0).then_some(to_usize(max_height)),
    })
    .child(content)
    .build()
}

fn place(overlay: OverlayView, viewport: &ViewportInfo, width: usize, height: usize) -> View {
    use crate::widgets::{AccessibilityRole, SemanticsDesc, SemanticsLive};
    let desc = match overlay.kind {
        OverlayKind::Dialog | OverlayKind::AlertDialog | OverlayKind::BottomSheet => {
            SemanticsDesc::new(AccessibilityRole::Dialog)
        }
        OverlayKind::ContextMenu | OverlayKind::PopupMenu => {
            SemanticsDesc::new(AccessibilityRole::Generic)
        }
        // Nothing moves focus to a snackbar: it must speak
        // for itself.
        OverlayKind::Snackbar => {
            SemanticsDesc::new(AccessibilityRole::Generic).live(SemanticsLive::Polite)
        }
    }
    .modal(overlay.modal);
    place_panel(overlay, viewport, width, height).semantics(desc)
}

fn place_panel(overlay: OverlayView, viewport: &ViewportInfo, width: usize, height: usize) -> View {
    let avail_w = viewport.available_width();
    let avail_h = viewport.visible_height();
    let content = overlay.content;
    match overlay.kind {
        OverlayKind::Dialog | OverlayKind::AlertDialog => {
            let panel = constrained(
                content,
                (avail_w - 32.0).clamp(0.0, 560.0),
                (avail_h - 32.0).max(0.0),
            );
            full_wrapper(width, height, viewport, Align::center(panel).build())
        }
        OverlayKind::BottomSheet => {
            let panel = constrained(content, avail_w.min(640.0), avail_h);
            full_wrapper(
                width,
                height,
                viewport,
                Align::new(panel)
                    .horizontal(HorizontalAlignment::Center)
                    .vertical(VerticalAlignment::End)
                    .build(),
            )
        }
        OverlayKind::Snackbar => {
            // Bottom-anchored with a 16px margin; the
            // wrapper already ends at the visible height,
            // so keyboard occlusion is respected.
            let panel = Column::new()
                .spacing(0)
                .child(constrained(content, (avail_w - 32.0).max(0.0), avail_h))
                .child(SizedBox::new().height(16))
                .build();
            full_wrapper(
                width,
                height,
                viewport,
                Align::new(panel)
                    .horizontal(HorizontalAlignment::Center)
                    .vertical(VerticalAlignment::End)
                    .build(),
            )
        }
        OverlayKind::ContextMenu | OverlayKind::PopupMenu => {
            let (mut px, mut py) = match overlay.anchor {
                Some((x, y, _w, h)) => {
                    let below = y + h + 4.0;
                    let above = (y - MENU_ESTIMATE_H - 4.0).max(8.0);
                    let py = if below + MENU_ESTIMATE_H > avail_h {
                        above
                    } else {
                        below
                    };
                    (x, py)
                }
                None => (avail_w - MENU_ESTIMATE_W - 8.0, 96.0),
            };
            px = px.clamp(8.0, (avail_w - MENU_ESTIMATE_W - 8.0).max(8.0));
            py = py.clamp(8.0, (avail_h - 48.0).max(8.0));
            let panel = constrained(content, MENU_ESTIMATE_W, (avail_h - py - 8.0).max(48.0));
            let anchored = Column::new()
                .spacing(0)
                .child(SizedBox::new().height(to_usize(py)))
                .child(
                    Row::new()
                        .spacing(0)
                        .child(SizedBox::new().width(to_usize(px)))
                        .child(panel),
                )
                .build();
            full_wrapper(width, height, viewport, anchored)
        }
    }
}

/// Composes `base` with overlays on top in stack order.
///
/// With no overlays this returns `base` unchanged. Modal
/// entries get a full-area barrier button underneath their
/// panel: clicks outside the panel press `barrier_id`
/// (the app decides dismissal, typically popping the top
/// overlay when it is `dismiss_on_barrier`), and base
/// controls behind the barrier never receive the press.
/// Non-modal overlays add no barrier and leave the base
/// interactive outside their panel.
pub fn overlay_host(
    base: View,
    viewport: &ViewportInfo,
    overlays: Vec<OverlayView>,
    barrier_id: ButtonId,
) -> View {
    if overlays.is_empty() {
        return base;
    }
    let width = to_usize(viewport.available_width());
    let height = to_usize(viewport.visible_height());
    let mut children = vec![base];
    for overlay in overlays {
        if overlay.modal {
            children.push(barrier_view(width, height, barrier_id));
        }
        children.push(place(overlay, viewport, width, height));
    }
    View::new(Content::Stack(Flow::Overlay, children))
}

fn barrier_view(width: usize, height: usize, barrier_id: ButtonId) -> View {
    let barrier_size_w = if width == 0 { 1 } else { width };
    let barrier_size_h = if height == 0 { 1 } else { height };
    Button::new("")
        .id(barrier_id)
        .child(
            SizedBox::new()
                .size(barrier_size_w, barrier_size_h)
                .background(SCRIM)
                .opacity(SCRIM_OPACITY),
        )
        // The translucent scrim must not leak the
        // functional button mint default behind it.
        .clear_default_background()
        .padding(0)
        .build()
}

/// Animated variant of [`overlay_host`] (Phase 07F).
/// Entries with `anim_key`/`anim_spec` claim a controller
/// through the context: entering plays it once, `closing`
/// entries play it in reverse with the barrier *above*
/// the panel (nothing underneath — including the dying
/// panel's own buttons — receives presses) and are skipped
/// once completed (the app prunes them from its stack).
/// Entries without animation render exactly as in
/// `overlay_host`.
pub fn overlay_host_animated(
    base: View,
    ctx: &mut BuildContext,
    viewport: &ViewportInfo,
    overlays: Vec<OverlayView>,
    barrier_id: ButtonId,
) -> View {
    if overlays.is_empty() {
        return base;
    }
    let width = to_usize(viewport.available_width());
    let height = to_usize(viewport.visible_height());
    let mut children = vec![base];
    for overlay in overlays {
        let mut overlay = overlay;
        if let (Some(key), Some(spec)) = (&overlay.anim_key, overlay.anim_spec) {
            let controller = ctx.animation(key, spec);
            if overlay.closing {
                // Idempotent across rebuilds: only the first
                // build after closing flips direction.
                if controller.direction() > 0 {
                    controller.reverse();
                }
            } else {
                controller.play_if_new();
            }
            if overlay.closing && controller.is_completed() {
                continue;
            }
            let t = spec.curve.transform(controller.progress()).clamp(0.0, 1.0);
            overlay.content = match overlay.transition {
                SwitchTransition::Fade => overlay.content.opacity((t * 255.0).round() as u8),
                SwitchTransition::Scale => {
                    // Real scale about the panel center (the
                    // Transform default origin resolves
                    // against the arranged rect, so resizing
                    // keeps it centered), combined with the
                    // entrance fade. Hit testing stays exact:
                    // the compositor inverts the transform.
                    let factor = 0.85 + 0.15 * t;
                    let scaled = if (factor - 1.0).abs() < f32::EPSILON {
                        overlay.content
                    } else {
                        super::Transform::new()
                            .scale(factor)
                            .child_view(overlay.content)
                            .build()
                    };
                    scaled.opacity((t * 255.0).round() as u8)
                }
                SwitchTransition::Slide => Column::new()
                    .spacing(0)
                    .child(overlay.content)
                    .child(SizedBox::new().height(((1.0 - t) * 48.0).max(0.0) as usize))
                    .build(),
                SwitchTransition::SlideBack => Column::new()
                    .spacing(0)
                    .child(SizedBox::new().height(((1.0 - t) * 48.0).max(0.0) as usize))
                    .child(overlay.content)
                    .build(),
                SwitchTransition::None => overlay.content,
            };
        }
        if overlay.modal && overlay.closing {
            // Closing: panel first, barrier above it, so
            // neither the base nor the dying panel buttons
            // receive presses during the exit.
            let closing = overlay.closing;
            let placed = place(overlay, viewport, width, height);
            children.push(placed);
            if closing {
                children.push(barrier_view(width, height, barrier_id));
            }
            continue;
        }
        if overlay.modal {
            children.push(barrier_view(width, height, barrier_id));
        }
        children.push(place(overlay, viewport, width, height));
    }
    View::new(Content::Stack(Flow::Overlay, children))
}
