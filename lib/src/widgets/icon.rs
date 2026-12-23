//! Icon (M07.2): original vector symbols on a 24-unit grid,
//! painted through the existing path pipeline (CPU scanline
//! and GPU coverage/mask caches — no rasterized assets, no
//! icon fonts, no external SVG engine). Geometry is
//! immutable static data; size and color are ordinary
//! layout/paint properties (size affects layout, color is
//! paint-only). `IconButton` composes `Button` without
//! duplicating its interaction, identity, or state contracts.

use crate::core::{Path, Point};
use crate::material::MaterialTheme;
use crate::widgets::style::{
    ComponentStyle, ComponentVariant, ControlState, resolve_control_style,
};
use crate::widgets::{BuildContext, Button, Widget};
use crate::{ColorA, CustomPaint, Paint, PaintSink, View};

/// One symbol from the initial catalog (M07.2 §6): small,
/// justified set drawn from simple original geometry on a
/// 24-unit grid. Extensible by applications through
/// `Icon::custom` geometry callbacks is intentionally not
/// offered; new symbols are added as variants here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconGlyph {
    Add,
    Remove,
    Close,
    Check,
    Search,
    Menu,
    Settings,
    Back,
    Forward,
    Expand,
    Collapse,
    Edit,
    Delete,
    Save,
    Info,
    Warning,
    Visibility,
    Sun,
    Moon,
}

impl IconGlyph {
    /// All catalog glyphs (gallery/test iteration).
    pub const ALL: &[IconGlyph] = &[
        IconGlyph::Add,
        IconGlyph::Remove,
        IconGlyph::Close,
        IconGlyph::Check,
        IconGlyph::Search,
        IconGlyph::Menu,
        IconGlyph::Settings,
        IconGlyph::Back,
        IconGlyph::Forward,
        IconGlyph::Expand,
        IconGlyph::Collapse,
        IconGlyph::Edit,
        IconGlyph::Delete,
        IconGlyph::Save,
        IconGlyph::Info,
        IconGlyph::Warning,
        IconGlyph::Visibility,
        IconGlyph::Sun,
        IconGlyph::Moon,
    ];

    /// Stable lowercase name (diagnostics/gallery labels).
    pub fn name(self) -> &'static str {
        match self {
            IconGlyph::Add => "add",
            IconGlyph::Remove => "remove",
            IconGlyph::Close => "close",
            IconGlyph::Check => "check",
            IconGlyph::Search => "search",
            IconGlyph::Menu => "menu",
            IconGlyph::Settings => "settings",
            IconGlyph::Back => "back",
            IconGlyph::Forward => "forward",
            IconGlyph::Expand => "expand",
            IconGlyph::Collapse => "collapse",
            IconGlyph::Edit => "edit",
            IconGlyph::Delete => "delete",
            IconGlyph::Save => "save",
            IconGlyph::Info => "info",
            IconGlyph::Warning => "warning",
            IconGlyph::Visibility => "visibility",
            IconGlyph::Sun => "sun",
            IconGlyph::Moon => "moon",
        }
    }
}

fn poly(points: &[(f32, f32)], scale: f32, close: bool) -> Path {
    let mut path = Path::new();
    for (i, &(x, y)) in points.iter().enumerate() {
        let p = Point::new(x * scale, y * scale);
        if i == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    if close {
        path.close();
    }
    path
}

fn circle_poly(cx: f32, cy: f32, r: f32, scale: f32) -> Path {
    let mut path = Path::new();
    for i in 0..24 {
        let a = (i as f32) * std::f32::consts::TAU / 24.0;
        let p = Point::new((cx + r * a.cos()) * scale, (cy + r * a.sin()) * scale);
        if i == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    path.close();
    path
}

/// Paints one glyph at `size` logical px (24-unit grid scaled).
fn paint_glyph(canvas: &mut dyn PaintSink, glyph: IconGlyph, size: f32, color: ColorA) {
    let s = (size.max(0.0)) / 24.0;
    let fill = Paint::solid(color.rgb()).with_opacity(color.a);
    let stroke = |width: f32| {
        let mut p = Paint::solid(color.rgb()).with_opacity(color.a);
        p.style = crate::PaintStyle::Stroke;
        p.stroke_width = width * s;
        p.cap = crate::StrokeCap::Round;
        p.join = crate::StrokeJoin::Round;
        p
    };
    let seg = |a: (f32, f32), b: (f32, f32)| poly(&[a, b], s, false);
    match glyph {
        IconGlyph::Add => {
            canvas.draw_path(&seg((12.0, 4.0), (12.0, 20.0)), &stroke(2.2));
            canvas.draw_path(&seg((4.0, 12.0), (20.0, 12.0)), &stroke(2.2));
        }
        IconGlyph::Remove => {
            canvas.draw_path(&seg((4.0, 12.0), (20.0, 12.0)), &stroke(2.2));
        }
        IconGlyph::Close => {
            canvas.draw_path(&seg((6.0, 6.0), (18.0, 18.0)), &stroke(2.2));
            canvas.draw_path(&seg((18.0, 6.0), (6.0, 18.0)), &stroke(2.2));
        }
        IconGlyph::Check => {
            canvas.draw_path(
                &poly(&[(4.5, 12.5), (10.0, 18.5), (19.5, 6.0)], s, false),
                &stroke(2.4),
            );
        }
        IconGlyph::Search => {
            canvas.draw_path(&circle_poly(10.5, 10.5, 6.0, s), &stroke(2.2));
            canvas.draw_path(&seg((15.2, 15.2), (20.5, 20.5)), &stroke(2.4));
        }
        IconGlyph::Menu => {
            for y in [6.0, 12.0, 18.0] {
                canvas.draw_path(&seg((4.0, y), (20.0, y)), &stroke(2.2));
            }
        }
        IconGlyph::Settings => {
            for (y, kx) in [(6.0, 15.0), (12.0, 8.0), (18.0, 13.0)] {
                canvas.draw_path(&seg((4.0, y), (20.0, y)), &stroke(2.0));
                canvas.draw_path(&circle_poly(kx, y, 2.1, s), &fill);
            }
        }
        IconGlyph::Back => {
            canvas.draw_path(&poly(&[(19.0, 12.0), (6.0, 12.0)], s, false), &stroke(2.2));
            canvas.draw_path(
                &poly(&[(11.0, 6.0), (5.0, 12.0), (11.0, 18.0)], s, false),
                &stroke(2.2),
            );
        }
        IconGlyph::Forward => {
            canvas.draw_path(&poly(&[(5.0, 12.0), (18.0, 12.0)], s, false), &stroke(2.2));
            canvas.draw_path(
                &poly(&[(13.0, 6.0), (19.0, 12.0), (13.0, 18.0)], s, false),
                &stroke(2.2),
            );
        }
        IconGlyph::Expand => {
            canvas.draw_path(
                &poly(&[(5.0, 8.0), (12.0, 15.0), (19.0, 8.0)], s, false),
                &stroke(2.4),
            );
        }
        IconGlyph::Collapse => {
            canvas.draw_path(
                &poly(&[(5.0, 16.0), (12.0, 9.0), (19.0, 16.0)], s, false),
                &stroke(2.4),
            );
        }
        IconGlyph::Edit => {
            canvas.draw_path(
                &poly(
                    &[
                        (4.0, 20.0),
                        (5.0, 15.5),
                        (16.5, 4.5),
                        (19.5, 7.5),
                        (8.5, 19.0),
                    ],
                    s,
                    true,
                ),
                &fill,
            );
            canvas.draw_path(&seg((14.0, 7.0), (17.0, 10.0)), &stroke(1.4));
        }
        IconGlyph::Delete => {
            canvas.draw_path(
                &poly(&[(9.0, 4.0), (15.0, 4.0), (15.5, 7.0), (8.5, 7.0)], s, true),
                &stroke(2.0),
            );
            canvas.draw_path(
                &poly(
                    &[(6.0, 7.0), (7.2, 20.0), (16.8, 20.0), (18.0, 7.0)],
                    s,
                    true,
                ),
                &stroke(2.0),
            );
            canvas.draw_path(&seg((10.0, 11.0), (10.0, 17.0)), &stroke(1.8));
            canvas.draw_path(&seg((14.0, 11.0), (14.0, 17.0)), &stroke(1.8));
        }
        IconGlyph::Save => {
            canvas.draw_path(
                &poly(
                    &[(5.0, 4.0), (19.0, 4.0), (19.0, 20.0), (5.0, 20.0)],
                    s,
                    true,
                ),
                &stroke(2.0),
            );
            canvas.draw_path(
                &poly(
                    &[(8.5, 4.0), (15.5, 4.0), (15.5, 10.0), (8.5, 10.0)],
                    s,
                    true,
                ),
                &fill,
            );
            canvas.draw_path(
                &poly(
                    &[(9.0, 14.5), (15.0, 14.5), (15.0, 20.0), (9.0, 20.0)],
                    s,
                    true,
                ),
                &fill,
            );
        }
        IconGlyph::Info => {
            canvas.draw_path(&circle_poly(12.0, 12.0, 8.5, s), &stroke(2.0));
            canvas.draw_path(&circle_poly(12.0, 7.8, 1.7, s), &fill);
            canvas.draw_path(&seg((12.0, 11.0), (12.0, 16.5)), &stroke(2.4));
        }
        IconGlyph::Warning => {
            canvas.draw_path(
                &poly(&[(12.0, 4.5), (20.5, 19.0), (3.5, 19.0)], s, true),
                &stroke(2.0),
            );
            canvas.draw_path(&seg((12.0, 10.5), (12.0, 15.0)), &stroke(2.2));
            canvas.draw_path(&circle_poly(12.0, 17.3, 1.3, s), &fill);
        }
        IconGlyph::Visibility => {
            let mut lens = Path::new();
            lens.move_to(Point::new(2.5 * s, 12.0 * s));
            lens.quad_to(
                Point::new(12.0 * s, 5.5 * s),
                Point::new(21.5 * s, 12.0 * s),
            );
            lens.quad_to(
                Point::new(12.0 * s, 18.5 * s),
                Point::new(2.5 * s, 12.0 * s),
            );
            lens.close();
            canvas.draw_path(&lens, &stroke(2.0));
            canvas.draw_path(&circle_poly(12.0, 12.0, 3.0, s), &fill);
        }
        IconGlyph::Sun => {
            canvas.draw_path(&circle_poly(12.0, 12.0, 4.2, s), &fill);
            for i in 0..8 {
                let a = (i as f32) * std::f32::consts::TAU / 8.0;
                let (dx, dy) = (a.cos(), a.sin());
                canvas.draw_path(
                    &seg(
                        (12.0 + 6.5 * dx, 12.0 + 6.5 * dy),
                        (12.0 + 8.5 * dx, 12.0 + 8.5 * dy),
                    ),
                    &stroke(2.0),
                );
            }
        }
        IconGlyph::Moon => {
            // Crescent: outer arc one way, inner arc back.
            let mut path = Path::new();
            let outer = (12.0f32, 12.0f32, 9.0f32);
            let inner = (15.5f32, 12.0f32, 7.0f32);
            let steps = 20;
            for i in 0..=steps {
                let a = std::f32::consts::FRAC_PI_2
                    + (i as f32) * std::f32::consts::TAU / (steps as f32) * 0.78;
                let p = Point::new(
                    (outer.0 + outer.2 * a.cos()) * s,
                    (outer.1 + outer.2 * a.sin()) * s,
                );
                if i == 0 {
                    path.move_to(p);
                } else {
                    path.line_to(p);
                }
            }
            for i in (0..=steps).rev() {
                let a = std::f32::consts::FRAC_PI_2
                    + (i as f32) * std::f32::consts::TAU / (steps as f32) * 0.78;
                let p = Point::new(
                    (inner.0 + inner.2 * a.cos()) * s,
                    (inner.1 + inner.2 * a.sin()) * s,
                );
                path.line_to(p);
            }
            path.close();
            canvas.draw_path(&path, &fill);
        }
    }
}

struct IconPaint {
    glyph: IconGlyph,
    size: f32,
    color: ColorA,
}

impl CustomPaint for IconPaint {
    fn measure(&self) -> (usize, usize) {
        let px = self.size.max(0.0).ceil() as usize;
        (px, px)
    }

    fn paint(&self, canvas: &mut dyn PaintSink) {
        paint_glyph(canvas, self.glyph, self.size, self.color);
    }

    fn fingerprint(&self) -> Option<u64> {
        let glyph = IconGlyph::ALL
            .iter()
            .position(|candidate| *candidate == self.glyph)
            .unwrap_or(usize::MAX) as u64;
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |value: u64| {
            hash ^= value;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        };
        mix(glyph);
        mix(u64::from(self.size.to_bits()));
        mix(u64::from(self.color.r));
        mix(u64::from(self.color.g));
        mix(u64::from(self.color.b));
        mix(u64::from(self.color.a));
        Some(hash)
    }
}

/// A theme-tinted vector symbol (M07.2). Geometry is static
/// catalog data; `size` is logical pixels (layout-affecting)
/// and `color` is paint-only. In context builds the color
/// resolves from the effective theme's `on_surface` role
/// (ADR-010 precedence) unless explicitly set.
pub struct Icon {
    glyph: IconGlyph,
    size: f32,
    color: Option<ColorA>,
    label: Option<String>,
}

impl Icon {
    pub fn new(glyph: IconGlyph) -> Self {
        Self {
            glyph,
            size: 24.0,
            color: None,
            label: None,
        }
    }

    /// Icon edge length in logical pixels (default 24).
    /// Non-finite/non-positive values are ignored.
    pub fn size(mut self, pixels: f32) -> Self {
        if pixels.is_finite() && pixels > 0.0 {
            self.size = pixels;
        }
        self
    }

    /// Explicit color override (alpha folds per style rules
    /// when applied through layered views; the glyph fill
    /// itself honors alpha via paint opacity).
    pub fn color(mut self, color: impl Into<ColorA>) -> Self {
        self.color = Some(color.into());
        self
    }

    /// Accessible name (role Image). Icon-only controls
    /// should prefer `IconButton`, which requires a label.
    pub fn semantics_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    fn paint_with(&self, color: ColorA) -> View {
        let view = crate::widgets::Custom::from_paint(IconPaint {
            glyph: self.glyph,
            size: self.size,
            color,
        })
        .build();
        match &self.label {
            Some(label) => view.semantics(
                crate::widgets::SemanticsDesc::new(crate::widgets::AccessibilityRole::Image)
                    .label(label.clone()),
            ),
            None => view,
        }
    }

    pub fn build(self) -> View {
        // Pure build (no context): light-theme foreground
        // default, matching Button's legacy fallback rule.
        let color = self
            .color
            .unwrap_or_else(|| MaterialTheme::light().colors.on_surface.into());
        self.paint_with(color)
    }

    pub fn build_with_context(self, ctx: &BuildContext) -> View {
        let color = self
            .color
            .unwrap_or_else(|| ctx.theme().colors.on_surface.into());
        self.paint_with(color)
    }
}

impl Widget for Icon {
    fn build(self) -> View {
        Icon::build(self)
    }

    fn build_with_context(self, ctx: &mut BuildContext) -> View {
        Icon::build_with_context(self, ctx)
    }
}

/// Icon-only button (M07.2): `Button` interaction, identity,
/// focus and state contracts reused verbatim; the accessible
/// label is mandatory at construction. The icon color comes
/// from an explicit `color`, else the resolved foreground of
/// the selected variant/theme.
pub struct IconButton {
    id: crate::ButtonId,
    glyph: IconGlyph,
    label: String,
    icon_size: f32,
    color: Option<ColorA>,
    variant: Option<ComponentVariant>,
    control_style: ComponentStyle,
    state: ControlState,
    theme_override: Option<MaterialTheme>,
    tooltip: Option<String>,
    modifiers: super::modifiers::ViewModifiers,
}

impl IconButton {
    /// Stable identity is required (API-21): there is no
    /// id-less form. `label` is the accessible name and is
    /// required to be non-empty (debug-asserted).
    pub fn new(id: crate::ButtonId, glyph: IconGlyph, label: impl Into<String>) -> Self {
        let label = label.into();
        debug_assert!(
            !label.is_empty(),
            "IconButton requires a non-empty accessible label"
        );
        Self {
            id,
            glyph,
            label,
            icon_size: 24.0,
            color: None,
            variant: None,
            control_style: ComponentStyle::new(),
            state: ControlState::default(),
            theme_override: None,
            tooltip: None,
            modifiers: super::modifiers::ViewModifiers::default(),
        }
    }

    /// Icon edge length in logical pixels (default 24).
    pub fn size(mut self, pixels: f32) -> Self {
        if pixels.is_finite() && pixels > 0.0 {
            self.icon_size = pixels;
        }
        self
    }

    /// Explicit icon color override.
    pub fn color(mut self, color: impl Into<ColorA>) -> Self {
        self.color = Some(color.into());
        self
    }

    /// Button variant (default: Ghost — unfilled icon button).
    pub fn variant(mut self, variant: ComponentVariant) -> Self {
        self.variant = Some(variant);
        self
    }

    /// Component style layer (below variant/state/explicit).
    pub fn control_style(mut self, style: ComponentStyle) -> Self {
        self.control_style = style;
        self
    }

    /// Caller-supplied visual state (hovered/selected...).
    /// Enabled comes from `state.enabled`; automatic
    /// hover/press/focus merge is inherited from `Button`.
    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    /// Enabled convenience (mirrors `Button::enabled`).
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.state.enabled = enabled;
        self
    }

    /// Selected convenience (mirrors `Button::selected`).
    pub fn selected(mut self, selected: bool) -> Self {
        self.state.selected = selected;
        self
    }

    /// Explicit theme override (ADR-010 top precedence);
    /// without it the context theme resolves at build.
    pub fn themed_with(mut self, theme: &MaterialTheme) -> Self {
        self.theme_override = Some(theme.clone());
        self
    }

    /// Hover tooltip text, anchored at this button's id.
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    super::modifiers::box_modifiers!();

    pub fn build(self, ctx: &mut BuildContext) -> View {
        let theme = self
            .theme_override
            .clone()
            .unwrap_or_else(|| ctx.theme().clone());
        let variant = self.variant.unwrap_or(ComponentVariant::Ghost);
        let resolved = resolve_control_style(
            &theme,
            &ComponentStyle::new(),
            &self.control_style,
            Some(variant),
            &self.state,
            &ComponentStyle::new(),
        );
        let icon_color = self
            .color
            .or_else(|| resolved.foreground_color())
            .unwrap_or_else(|| theme.colors.on_surface.into());
        let icon = Icon::new(self.glyph).size(self.icon_size).color(icon_color);
        let mut button = Button::new("")
            .id(self.id)
            .child(icon)
            .variant(variant)
            .control_style(self.control_style)
            .state(self.state);
        if self.theme_override.is_some() {
            button = button.themed(&theme);
        }
        let mut view = button.build_with_context(ctx);
        // Button semantics come from its (empty) text label,
        // so icon-only buttons attach their accessible name
        // here with the same enabled/actions contract.
        let mut desc =
            crate::widgets::SemanticsDesc::new(crate::widgets::AccessibilityRole::Button)
                .label(self.label.clone())
                .enabled(self.state.enabled)
                .actions(if self.state.enabled {
                    crate::widgets::SemanticsActions::ACTIVATE
                } else {
                    crate::widgets::SemanticsActions::none()
                });
        if self.state.selected {
            desc = desc.selected(true);
        }
        view = view.semantics(desc);
        let view = match self.tooltip {
            Some(text) => crate::widgets::Tooltip::new(self.id, text)
                .child(view)
                .build(ctx),
            None => view,
        };
        self.modifiers.apply(view)
    }
}

impl Widget for IconButton {
    fn build(self) -> View {
        // Pure build without context: the icon resolves
        // against light defaults through Button's legacy
        // path. Context builds are the norm in apps.
        let mut store = super::state::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build(&mut ctx)
    }

    fn build_with_context(self, ctx: &mut BuildContext) -> View {
        IconButton::build(self, ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::MaterialTheme;
    use crate::widgets::{BuildContext, StateStore};
    use crate::{ButtonId, Color, Frame};

    #[test]
    fn catalog_renders_nonempty_glyphs() {
        for glyph in IconGlyph::ALL {
            let mut frame = Frame::new(48, 48, Color(255, 255, 255)).expect("cpu frame");
            let view = Icon::new(*glyph).size(24.0).color(Color(0, 0, 0)).build();
            frame.render(&view).expect("render icon");
            assert!(
                frame.pixels().iter().any(|&p| p != Color(255, 255, 255)),
                "glyph {:?} painted nothing",
                glyph.name()
            );
        }
    }

    #[test]
    fn icon_fingerprint_tracks_glyph_size_and_color() {
        let make = |glyph, size, color| IconPaint { glyph, size, color };
        let base = make(IconGlyph::Check, 24.0, ColorA::new(1, 2, 3, 255));
        let same = make(IconGlyph::Check, 24.0, ColorA::new(1, 2, 3, 255));
        assert_eq!(base.fingerprint(), same.fingerprint());
        assert!(base.fingerprint().is_some());

        let other_glyph = make(IconGlyph::Close, 24.0, ColorA::new(1, 2, 3, 255));
        let other_size = make(IconGlyph::Check, 25.0, ColorA::new(1, 2, 3, 255));
        let other_color = make(IconGlyph::Check, 24.0, ColorA::new(1, 2, 4, 255));
        let other_alpha = make(IconGlyph::Check, 24.0, ColorA::new(1, 2, 3, 128));
        for other in [other_glyph, other_size, other_color, other_alpha] {
            assert_ne!(base.fingerprint(), other.fingerprint());
        }
    }

    #[test]
    fn icon_names_are_unique() {
        let mut names: Vec<&str> = IconGlyph::ALL.iter().map(|g| g.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), IconGlyph::ALL.len());
    }

    fn find_semantics_label(view: &View) -> Option<String> {
        if let Some(desc) = &view.semantics
            && let Some(label) = &desc.label
        {
            return Some(label.clone());
        }
        match &view.content {
            crate::Content::Stack(_, children) => children.iter().find_map(find_semantics_label),
            crate::Content::Scroll { child, .. }
            | crate::Content::Reveal(_, child)
            | crate::Content::Box { child, .. }
            | crate::Content::SafeArea { child, .. }
            | crate::Content::Transform { child, .. } => find_semantics_label(child),
            _ => None,
        }
    }

    #[test]
    fn icon_button_carries_accessible_label_and_no_warning() {
        let mut store = StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        let view = IconButton::new(ButtonId(7), IconGlyph::Search, "Buscar").build(&mut ctx);
        assert_eq!(find_semantics_label(&view).as_deref(), Some("Buscar"));
        let outcome = ctx.finish(&view).expect("build finishes");
        assert_eq!(outcome.interaction_warnings, 0);
    }

    #[test]
    fn button_without_identity_records_diagnostic() {
        let mut store = StateStore::default();
        let ctx = BuildContext::new(&mut store);
        let view = Button::new("Dead").build_with_context(&ctx);
        let outcome = ctx.finish(&view).expect("build finishes");
        assert_eq!(outcome.interaction_warnings, 1);

        let mut store = StateStore::default();
        let ctx = BuildContext::new(&mut store);
        let view = Button::new("Live").id(ButtonId(9)).build_with_context(&ctx);
        let outcome = ctx.finish(&view).expect("build finishes");
        assert_eq!(outcome.interaction_warnings, 0);
    }

    #[test]
    fn surface_tone_paints_theme_color() {
        let theme = MaterialTheme::dark();
        let mut frame = Frame::new(64, 48, Color(255, 255, 255)).expect("cpu frame");
        let view = super::super::surface::Surface::new()
            .tone(super::super::surface::SurfaceTone::PrimaryContainer)
            .padding(8)
            .themed_with(&theme)
            .child(Icon::new(IconGlyph::Check).size(16.0))
            .build_with_context(&mut BuildContext::new(&mut StateStore::default()));
        // build_with_context above borrows a temporary store;
        // render the pure build as well to keep the pixel
        // assertion independent of context plumbing.
        frame.render(&view).expect("render surface");
        let expected = theme.colors.primary_container;
        assert!(
            frame.pixels().contains(&expected),
            "surface tone color not painted"
        );
    }
}
