//! Dialog (M07.4): a modal panel composed through the
//! existing overlay host. `Dialog` is only the panel
//! (title, content, actions); openness and dismissal stay
//! application-owned through `OverlayStack` exactly like
//! the gallery overlay demos: push an entry to open, pop it
//! from action clicks, the barrier (when dismissible) or
//! Back. Placement (centering, viewport clamping) comes
//! from `overlay_host` with `OverlayKind::Dialog` /
//! `AlertDialog`, so the panel repositions correctly
//! under any viewport size, including rotation.

use super::state::{BuildContext, StateStore};
use super::style::ComponentVariant;
use super::{
    Button, Column, Expanded, Icon, IconGlyph, OverlayKind, OverlayView, Row, Spacer, Surface,
    SurfaceTone, Text, VerticalScroll, Widget,
};
use crate::{ButtonId, ScrollId, View};

/// One dialog action button. Clicking it activates its
/// `ButtonId` through the normal dispatch; the application
/// decides dismissal (typically popping its overlay entry
/// in `on_click`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogAction {
    pub label: String,
    pub id: ButtonId,
    pub variant: ComponentVariant,
    pub enabled: bool,
}

impl DialogAction {
    pub fn new(label: impl Into<String>, id: ButtonId) -> Self {
        Self {
            label: label.into(),
            id,
            variant: ComponentVariant::Secondary,
            enabled: true,
        }
    }

    pub fn variant(mut self, variant: ComponentVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// Deferred content builder executed at panel build
/// time (inside the overlay focus scope via `overlay()`).
type ContentBuilder = Box<dyn FnOnce(&mut BuildContext) -> View + 'static>;

/// Modal dialog panel (see the module docs for the
/// ownership contract). Defaults: dismissible by barrier
/// tap, no actions, content required for a useful dialog.
pub struct Dialog {
    title: Option<String>,
    icon: Option<IconGlyph>,
    /// Deferred content builder: executed inside
    /// `build`, which `overlay()` wraps in the focus
    /// scope, so destinations registered by the content
    /// (text fields, selects) land at overlay depth.
    content: Option<ContentBuilder>,
    actions: Vec<DialogAction>,
    kind: OverlayKind,
    dismissible: bool,
    scroll_id: Option<ScrollId>,
    theme_override: Option<crate::MaterialTheme>,
}

impl Dialog {
    pub fn new() -> Self {
        Self {
            title: None,
            icon: None,
            content: None,
            actions: Vec::new(),
            kind: OverlayKind::Dialog,
            dismissible: true,
            scroll_id: None,
            theme_override: None,
        }
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Leading icon beside the title (catalog glyph).
    pub fn icon(mut self, glyph: IconGlyph) -> Self {
        self.icon = Some(glyph);
        self
    }

    pub fn content(mut self, content: impl Widget + 'static) -> Self {
        self.content = Some(Box::new(move |_ctx| content.build()));
        self
    }

    /// Context-built content, deferred until `build` runs
    /// (inside the overlay focus scope when composed via
    /// `overlay()`), so nested focusable widgets register
    /// at overlay depth. The `ctx` parameter is kept for
    /// call-site symmetry with other builders and is not
    /// used to build eagerly.
    pub fn content_ctx(
        mut self,
        _ctx: &mut BuildContext,
        content: impl super::CtxWidget + 'static,
    ) -> Self {
        self.content = Some(Box::new(move |ctx| content.build_with_context(ctx)));
        self
    }

    pub fn action(mut self, action: DialogAction) -> Self {
        self.actions.push(action);
        self
    }

    pub fn actions(mut self, actions: Vec<DialogAction>) -> Self {
        self.actions = actions;
        self
    }

    /// Overlay kind for placement/semantics
    /// (`Dialog` default, `AlertDialog` for confirmations).
    pub fn kind(mut self, kind: OverlayKind) -> Self {
        self.kind = kind;
        self
    }

    /// Whether tapping the barrier dismisses (default
    /// true). Back/Escape dismissal is the application's
    /// `bind_back` handler, per the overlay contract.
    pub fn dismissible(mut self, dismissible: bool) -> Self {
        self.dismissible = dismissible;
        self
    }

    /// Makes the content scroll internally when it exceeds
    /// the constrained panel height (viewport-relative).
    pub fn scroll_id(mut self, scroll_id: ScrollId) -> Self {
        self.scroll_id = Some(scroll_id);
        self
    }

    pub fn themed_with(mut self, theme: &crate::MaterialTheme) -> Self {
        self.theme_override = Some(theme.clone());
        self
    }

    pub fn build(self, ctx: &mut BuildContext) -> View {
        let theme = self
            .theme_override
            .clone()
            .unwrap_or_else(|| ctx.theme().clone());
        let padding = theme.tokens.spacing.lg.round().max(0.0) as usize;
        let mut column = Column::new().spacing(12).stretch();

        if self.title.is_some() || self.icon.is_some() {
            let mut header = Row::new()
                .spacing(8)
                .cross_alignment(crate::CrossAxisAlignment::Center);
            if let Some(glyph) = self.icon {
                header = header.child(
                    Icon::new(glyph)
                        .size(24.0)
                        .color(theme.colors.on_surface_variant)
                        .build(),
                );
            }
            if let Some(title) = &self.title {
                header = header.child(Expanded::new(
                    Text::new(title.clone())
                        .heading()
                        .style(theme.typography.title)
                        .color(theme.colors.on_surface)
                        .build(),
                ));
            }
            column = column.child(header.build());
        }

        if let Some(build_content) = self.content {
            let content = build_content(ctx);
            let content = match self.scroll_id {
                Some(scroll_id) => {
                    Expanded::new(VerticalScroll::new(scroll_id).child(content).build()).build()
                }
                None => content,
            };
            column = column.child(content);
        }

        if !self.actions.is_empty() {
            let mut row = Row::new().spacing(8).child(Spacer::new().build());
            for action in &self.actions {
                row = row.child(
                    Button::new(action.label.clone())
                        .id(action.id)
                        .variant_with_theme(&theme, action.variant)
                        .enabled(action.enabled)
                        .build_with_context(ctx),
                );
            }
            column = column.child(row.build());
        }

        Surface::new()
            .tone(SurfaceTone::Elevated)
            .padding(padding)
            .radius(crate::widgets::logical_px(theme.tokens.shape.medium))
            .elevation(3)
            .themed_with(&theme)
            .child(column.build())
            .build_with_context(ctx)
    }

    /// Wraps the panel as a modal `OverlayView` for
    /// `overlay_host` / `overlay_host_animated`. The panel
    /// builds inside an overlay focus scope: focus cycling
    /// stays inside the dialog while it is open, and the
    /// Runtime restores the previous focus on dismissal
    /// (Phase 07D scope semantics).
    pub fn overlay(self, ctx: &mut BuildContext) -> OverlayView {
        let kind = self.kind;
        let dismissible = self.dismissible;
        let panel = ctx.with_overlay_scope(|ctx| self.build(ctx));
        OverlayView::new(kind, panel).dismiss_on_barrier(dismissible)
    }
}

impl Default for Dialog {
    fn default() -> Self {
        Self::new()
    }
}

impl Widget for Dialog {
    fn build(self) -> View {
        let mut store = StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        Dialog::build(self, &mut ctx)
    }

    fn build_with_context(self, ctx: &mut BuildContext) -> View {
        Dialog::build(self, ctx)
    }
}
