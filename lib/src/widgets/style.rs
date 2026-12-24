//! Declarative component styles and control templates (Phase 07B).
//!
//! A [`ComponentStyle`] is a typed, partial style value: every
//! field is optional and `None` means "no opinion". Styles are
//! resolved by layering partial values (see
//! [`resolve_control_style`]):
//!
//! 1. widget defaults,
//! 2. theme tokens (`variant_style`/`state_style` read the
//!    `DesignTokens` and color roles of a `MaterialTheme`),
//! 3. the component style supplied by the application,
//! 4. the component variant,
//! 5. the visual state (see [`ControlState`]),
//! 6. explicit customization (direct modifiers such as
//!    `.background(..)`/`.padding(..)` on the widget builder).
//!
//! Later layers win field by field: a layer only overrides the
//! fields it actually sets. There is no CSS and no stringly
//! typed property system; everything is plain Rust values.
//!
//! Control templates ([`ButtonTemplate`], [`CardTemplate`],
//! [`ListTileTemplate`], [`CheckboxTemplate`],
//! [`SwitchTemplate`], [`TextFieldTemplate`]) only decide the
//! visual structure around a control's slots. Identity,
//! hit-testing, focus, bindings and IME stay in the widget that
//! owns them: a template receives already-built slot views and
//! returns a composed view, and the owning widget applies the
//! resolved style to that result. Templates never store
//! callbacks, so no stale callback can survive in a visual
//! representation cache.

use crate::material::MaterialTheme;
use crate::{Color, ColorA, TextStyle, View};

/// Converts a logical-pixel token (`f32`, API-23) to the
/// layout engine's integer logical pixels: clamped at zero
/// and rounded once, here at the single conversion boundary.
pub(crate) fn logical_px(value: f32) -> usize {
    if value.is_finite() && value > 0.0 {
        value.round() as usize
    } else {
        0
    }
}

use super::{Column, Expanded, Row, container};

/// Visual variant of a control. Variants are semantic slots
/// filled from the theme (`variant_style`), not fixed colors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ComponentVariant {
    /// Filled with the primary role.
    #[default]
    Primary,
    /// Filled with the secondary-container role.
    Secondary,
    /// Transparent background, primary content.
    Ghost,
    /// Destructive action (built-in danger colors; the
    /// `ColorScheme` has no error role yet).
    Danger,
}

/// Danger palette shared by `ComponentVariant::Danger`.
pub const DANGER_BACKGROUND: Color = Color(198, 40, 40);
/// Content color on `DANGER_BACKGROUND`.
pub const DANGER_CONTENT: Color = Color(255, 255, 255);

/// Visual state of a control at build time.
///
/// `enabled` is behavioral for widgets that support it
/// (a disabled button is not clickable). `focused`, `hovered`,
/// `pressed` and `selected` are caller-supplied snapshots:
/// the runtime tracks logical focus, and pressed feedback is
/// also produced by the compositor through `pressed_overlay`;
/// hover is not tracked by the runtime yet, so applications
/// that need it supply it from their own pointer handling.
///
/// Combined states resolve field by field in this order:
/// selected, then focused, then hovered, then pressed, then
/// disabled (see `state_style`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlState {
    pub enabled: bool,
    pub focused: bool,
    pub hovered: bool,
    pub pressed: bool,
    pub selected: bool,
}

impl Default for ControlState {
    fn default() -> Self {
        Self {
            enabled: true,
            focused: false,
            hovered: false,
            pressed: false,
            selected: false,
        }
    }
}

impl ControlState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    pub fn pressed(mut self, pressed: bool) -> Self {
        self.pressed = pressed;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
}

/// A partial, typed component style. `None` fields carry no
/// opinion and lose to any lower layer during resolution.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ComponentStyle {
    // API-24: style colors are `ColorA` so translucency is
    // expressible at the style layer; opaque `Color` values
    // convert via `From` (alpha 255). Application to opaque
    // `View` surfaces folds alpha < 255 into the widget's
    // group opacity (see `ViewModifiers::apply_style`).
    background: Option<ColorA>,
    content_color: Option<ColorA>,
    text_style: Option<TextStyle>,
    padding: Option<usize>,
    outline: Option<ColorA>,
    radius: Option<usize>,
    elevation: Option<u8>,
    opacity: Option<u8>,
    min_width: Option<usize>,
    min_height: Option<usize>,
    pressed_overlay: Option<(ColorA, u8)>,
}

impl ComponentStyle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn background(mut self, color: impl Into<ColorA>) -> Self {
        self.background = Some(color.into());
        self
    }

    /// Color of the textual content (label, field text...).
    pub fn content_color(mut self, color: impl Into<ColorA>) -> Self {
        self.content_color = Some(color.into());
        self
    }

    /// Typography of the textual content.
    pub fn typography(mut self, style: TextStyle) -> Self {
        self.text_style = Some(style);
        self
    }

    pub fn padding(mut self, pixels: usize) -> Self {
        self.padding = Some(pixels);
        self
    }

    /// Border color. Named `outline` after the existing
    /// `View::outline` modifier.
    pub fn outline(mut self, color: impl Into<ColorA>) -> Self {
        self.outline = Some(color.into());
        self
    }

    pub fn radius(mut self, pixels: usize) -> Self {
        self.radius = Some(pixels);
        self
    }

    pub fn elevation(mut self, depth: u8) -> Self {
        self.elevation = Some(depth);
        self
    }

    /// Group opacity (0..=255).
    pub fn opacity(mut self, opacity: u8) -> Self {
        self.opacity = Some(opacity);
        self
    }

    pub fn min_width(mut self, pixels: usize) -> Self {
        self.min_width = Some(pixels);
        self
    }

    pub fn min_height(mut self, pixels: usize) -> Self {
        self.min_height = Some(pixels);
        self
    }

    pub fn pressed_overlay(mut self, color: impl Into<ColorA>, coverage: u8) -> Self {
        self.pressed_overlay = Some((color.into(), coverage));
        self
    }

    pub fn background_color(&self) -> Option<ColorA> {
        self.background
    }

    pub fn foreground_color(&self) -> Option<ColorA> {
        self.content_color
    }

    pub fn text_style(&self) -> Option<TextStyle> {
        self.text_style
    }

    pub fn padding_value(&self) -> Option<usize> {
        self.padding
    }

    pub fn outline_color(&self) -> Option<ColorA> {
        self.outline
    }

    pub fn radius_value(&self) -> Option<usize> {
        self.radius
    }

    pub fn elevation_value(&self) -> Option<u8> {
        self.elevation
    }

    pub fn opacity_value(&self) -> Option<u8> {
        self.opacity
    }

    pub fn min_width_value(&self) -> Option<usize> {
        self.min_width
    }

    pub fn min_height_value(&self) -> Option<usize> {
        self.min_height
    }

    pub fn pressed_overlay_value(&self) -> Option<(ColorA, u8)> {
        self.pressed_overlay
    }

    /// True when no field carries an opinion.
    pub fn is_empty(&self) -> bool {
        self.background.is_none()
            && self.content_color.is_none()
            && self.text_style.is_none()
            && self.padding.is_none()
            && self.outline.is_none()
            && self.radius.is_none()
            && self.elevation.is_none()
            && self.opacity.is_none()
            && self.min_width.is_none()
            && self.min_height.is_none()
            && self.pressed_overlay.is_none()
    }

    /// Layers `other` over `self`: fields set in `other` win.
    pub fn overlay(mut self, other: ComponentStyle) -> Self {
        if other.background.is_some() {
            self.background = other.background;
        }
        if other.content_color.is_some() {
            self.content_color = other.content_color;
        }
        if other.text_style.is_some() {
            self.text_style = other.text_style;
        }
        if other.padding.is_some() {
            self.padding = other.padding;
        }
        if other.outline.is_some() {
            self.outline = other.outline;
        }
        if other.radius.is_some() {
            self.radius = other.radius;
        }
        if other.elevation.is_some() {
            self.elevation = other.elevation;
        }
        if other.opacity.is_some() {
            self.opacity = other.opacity;
        }
        if other.min_width.is_some() {
            self.min_width = other.min_width;
        }
        if other.min_height.is_some() {
            self.min_height = other.min_height;
        }
        if other.pressed_overlay.is_some() {
            self.pressed_overlay = other.pressed_overlay;
        }
        self
    }
}

/// The result of resolving every style layer for a control.
/// Same fields as [`ComponentStyle`]; the difference is only
/// semantic (a resolved style is final for one build).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ResolvedStyle {
    style: ComponentStyle,
}

impl ResolvedStyle {
    /// Folds style layers in order; later layers win.
    pub fn resolve(layers: &[ComponentStyle]) -> Self {
        let mut style = ComponentStyle::new();
        for layer in layers {
            style = style.overlay(*layer);
        }
        Self { style }
    }

    pub fn as_component_style(&self) -> ComponentStyle {
        self.style
    }

    pub fn background_color(&self) -> Option<ColorA> {
        self.style.background_color()
    }

    pub fn foreground_color(&self) -> Option<ColorA> {
        self.style.foreground_color()
    }

    pub fn text_style(&self) -> Option<TextStyle> {
        self.style.text_style()
    }

    pub fn padding_value(&self) -> Option<usize> {
        self.style.padding_value()
    }

    pub fn outline_color(&self) -> Option<ColorA> {
        self.style.outline_color()
    }

    pub fn radius_value(&self) -> Option<usize> {
        self.style.radius_value()
    }

    pub fn elevation_value(&self) -> Option<u8> {
        self.style.elevation_value()
    }

    pub fn opacity_value(&self) -> Option<u8> {
        self.style.opacity_value()
    }

    pub fn min_width_value(&self) -> Option<usize> {
        self.style.min_width_value()
    }

    pub fn min_height_value(&self) -> Option<usize> {
        self.style.min_height_value()
    }

    pub fn pressed_overlay_value(&self) -> Option<(ColorA, u8)> {
        self.style.pressed_overlay_value()
    }
}

/// Style contributed by a variant, read from the theme's
/// color roles and design tokens (button metrics).
pub fn variant_style(theme: &MaterialTheme, variant: ComponentVariant) -> ComponentStyle {
    let colors = &theme.colors;
    let common = ComponentStyle::new()
        .typography(theme.typography.label)
        .padding(logical_px(theme.tokens.component.button_padding))
        .radius(logical_px(theme.tokens.shape.medium))
        .min_height(logical_px(theme.tokens.component.touch_target));
    match variant {
        ComponentVariant::Primary => common
            .background(colors.primary)
            .content_color(colors.on_primary)
            .elevation(theme.tokens.elevation.raised)
            .pressed_overlay(colors.on_primary, theme.tokens.opacity.pressed_overlay),
        ComponentVariant::Secondary => common
            .background(colors.secondary_container)
            .content_color(colors.on_secondary_container)
            .elevation(0)
            .pressed_overlay(
                colors.on_secondary_container,
                theme.tokens.opacity.pressed_overlay,
            ),
        ComponentVariant::Ghost => common
            .content_color(colors.primary)
            .elevation(0)
            .pressed_overlay(colors.primary, theme.tokens.opacity.pressed_overlay),
        ComponentVariant::Danger => common
            .background(DANGER_BACKGROUND)
            .content_color(DANGER_CONTENT)
            .elevation(theme.tokens.elevation.raised)
            .pressed_overlay(DANGER_CONTENT, theme.tokens.opacity.pressed_overlay),
    }
}

/// Style contributed by a visual state, read from the theme.
/// Combination order (field by field): selected, focused,
/// hovered, pressed, disabled.
pub fn state_style(theme: &MaterialTheme, state: &ControlState) -> ComponentStyle {
    let colors = &theme.colors;
    let mut style = ComponentStyle::new();
    if state.selected {
        style = style
            .background(colors.primary_container)
            .content_color(colors.on_primary_container);
    }
    if state.focused {
        style = style.outline(colors.primary);
    }
    if state.hovered {
        style = style.pressed_overlay(colors.on_surface, theme.tokens.opacity.hover_overlay);
    }
    if state.pressed {
        style = style.pressed_overlay(colors.primary, theme.tokens.opacity.pressed_overlay);
    }
    if !state.enabled {
        style = style
            .opacity(theme.tokens.opacity.disabled)
            .content_color(colors.on_surface_variant)
            .elevation(0);
    }
    style
}

/// Generic token layer for button-like controls.
pub fn token_style(theme: &MaterialTheme) -> ComponentStyle {
    ComponentStyle::new()
        .typography(theme.typography.label)
        .padding(logical_px(theme.tokens.component.button_padding))
        .radius(logical_px(theme.tokens.shape.medium))
        .min_height(logical_px(theme.tokens.component.touch_target))
}

/// Resolves a control style with the documented precedence:
/// defaults, theme tokens, component style, variant, visual
/// state, explicit customization.
pub fn resolve_control_style(
    theme: &MaterialTheme,
    defaults: &ComponentStyle,
    component: &ComponentStyle,
    variant: Option<ComponentVariant>,
    state: &ControlState,
    explicit: &ComponentStyle,
) -> ResolvedStyle {
    let variant_layer = variant
        .map(|variant| variant_style(theme, variant))
        .unwrap_or_default();
    let mut state_layer = state_style(theme, state);
    // A filled variant keeps its own pairing when disabled:
    // the surface's text color is unreadable over its fill.
    if !state.enabled && !state.selected && variant_layer.background.is_some() {
        state_layer.content_color = variant_layer.content_color;
    }
    ResolvedStyle::resolve(&[
        *defaults,
        token_style(theme),
        *component,
        variant_layer,
        state_layer,
        *explicit,
    ])
}

// --- Control templates -------------------------------------------------
//
// A template receives slot views (already built by the owning
// widget) plus the resolved style, and composes them into the
// visual structure. It never assigns identity, focus or
// bindings: those stay with the widget.

/// Slots of a `Button`: optional leading/trailing content
/// around the label (or the custom child).
pub struct ButtonParts {
    pub leading: Option<View>,
    pub label: View,
    pub trailing: Option<View>,
}

/// Visual structure of a button. Implementations only compose
/// the slot views; the widget applies the resolved style to
/// the returned root.
pub trait ButtonTemplate: Send {
    fn render(&self, parts: ButtonParts, style: &ResolvedStyle) -> View;
}

impl<F> ButtonTemplate for F
where
    F: Fn(ButtonParts, &ResolvedStyle) -> View + Send,
{
    fn render(&self, parts: ButtonParts, style: &ResolvedStyle) -> View {
        self(parts, style)
    }
}

/// Default button structure: one row, leading | label | trailing.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultButtonTemplate;

impl ButtonTemplate for DefaultButtonTemplate {
    fn render(&self, parts: ButtonParts, _style: &ResolvedStyle) -> View {
        if parts.leading.is_none() && parts.trailing.is_none() {
            return parts.label;
        }
        let mut row = Row::new()
            .spacing(8)
            .cross_alignment(crate::CrossAxisAlignment::Center);
        if let Some(leading) = parts.leading {
            row = row.child(leading);
        }
        row = row.child(Expanded::new(parts.label));
        if let Some(trailing) = parts.trailing {
            row = row.child(trailing);
        }
        row.build()
    }
}

/// Stacked button structure: leading, label and trailing in a
/// column. Same partitions as the default, different layout.
#[derive(Clone, Copy, Debug, Default)]
pub struct StackedButtonTemplate;

impl ButtonTemplate for StackedButtonTemplate {
    fn render(&self, parts: ButtonParts, _style: &ResolvedStyle) -> View {
        let mut column = Column::new()
            .spacing(4)
            .cross_alignment(crate::CrossAxisAlignment::Center);
        if let Some(leading) = parts.leading {
            column = column.child(leading);
        }
        column = column.child(parts.label);
        if let Some(trailing) = parts.trailing {
            column = column.child(trailing);
        }
        column.build()
    }
}

/// Visual structure of a card around its single child slot.
pub trait CardTemplate: Send {
    fn render(&self, child: View, style: &ResolvedStyle) -> View;
}

impl<F> CardTemplate for F
where
    F: Fn(View, &ResolvedStyle) -> View + Send,
{
    fn render(&self, child: View, style: &ResolvedStyle) -> View {
        self(child, style)
    }
}

/// Default card structure: the child in a plain container;
/// the widget applies background/radius/padding/elevation.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultCardTemplate;

impl CardTemplate for DefaultCardTemplate {
    fn render(&self, child: View, _style: &ResolvedStyle) -> View {
        container(child)
    }
}

/// Slots of a `ListTile`.
#[derive(Default)]
pub struct ListTileParts {
    pub leading: Option<View>,
    pub title: Option<View>,
    pub subtitle: Option<View>,
    pub trailing: Option<View>,
    /// Gap between slots (the widget's `spacing(..)`).
    pub spacing: usize,
}

/// Visual structure of a list tile row.
pub trait ListTileTemplate: Send {
    fn render(&self, parts: ListTileParts, style: &ResolvedStyle) -> View;
}

impl<F> ListTileTemplate for F
where
    F: Fn(ListTileParts, &ResolvedStyle) -> View + Send,
{
    fn render(&self, parts: ListTileParts, style: &ResolvedStyle) -> View {
        self(parts, style)
    }
}

/// Default list-tile structure: leading, expanded
/// title/subtitle column, trailing.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultListTileTemplate;

impl ListTileTemplate for DefaultListTileTemplate {
    fn render(&self, parts: ListTileParts, _style: &ResolvedStyle) -> View {
        let mut texts = Column::new().gap(2);
        let mut has_text = false;
        if let Some(title) = parts.title {
            texts = texts.child(title);
            has_text = true;
        }
        if let Some(subtitle) = parts.subtitle {
            texts = texts.child(subtitle);
            has_text = true;
        }
        let mut row = Row::new()
            .spacing(if parts.spacing == 0 {
                12
            } else {
                parts.spacing
            })
            .cross_alignment(crate::CrossAxisAlignment::Center);
        if let Some(leading) = parts.leading {
            row = row.child(leading);
        }
        if has_text {
            row = row.child(Expanded::new(texts));
        }
        if let Some(trailing) = parts.trailing {
            row = row.child(trailing);
        }
        row.build()
    }
}

/// Slots shared by toggle controls (`Checkbox`, `Switch`):
/// the already-built indicator/track plus an optional label.
pub struct ToggleParts {
    pub indicator: View,
    pub label: Option<View>,
}

/// Visual structure of a checkbox.
pub trait CheckboxTemplate: Send {
    fn render(&self, parts: ToggleParts, style: &ResolvedStyle) -> View;
}

impl<F> CheckboxTemplate for F
where
    F: Fn(ToggleParts, &ResolvedStyle) -> View + Send,
{
    fn render(&self, parts: ToggleParts, style: &ResolvedStyle) -> View {
        self(parts, style)
    }
}

/// Visual structure of a switch.
pub trait SwitchTemplate: Send {
    fn render(&self, parts: ToggleParts, style: &ResolvedStyle) -> View;
}

impl<F> SwitchTemplate for F
where
    F: Fn(ToggleParts, &ResolvedStyle) -> View + Send,
{
    fn render(&self, parts: ToggleParts, style: &ResolvedStyle) -> View {
        self(parts, style)
    }
}

/// Default toggle structure: indicator first, label after it.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultToggleTemplate;

fn render_toggle(parts: ToggleParts) -> View {
    let mut row = Row::new()
        .spacing(8)
        .cross_alignment(crate::CrossAxisAlignment::Center)
        .child(parts.indicator);
    if let Some(label) = parts.label {
        row = row.child(label);
    }
    row.build()
}

impl CheckboxTemplate for DefaultToggleTemplate {
    fn render(&self, parts: ToggleParts, _style: &ResolvedStyle) -> View {
        render_toggle(parts)
    }
}

impl SwitchTemplate for DefaultToggleTemplate {
    fn render(&self, parts: ToggleParts, _style: &ResolvedStyle) -> View {
        render_toggle(parts)
    }
}

/// Slots of a `TextField`. `field` is the fully built editing
/// view (focus registration, pointer/text bindings and IME
/// snapshot stay in the widget); templates only compose
/// decorations around it.
pub struct TextFieldParts {
    pub label: Option<View>,
    pub prefix: Option<View>,
    pub field: View,
    pub suffix: Option<View>,
    pub helper: Option<View>,
}

/// Visual structure around a text field.
pub trait TextFieldTemplate: Send {
    fn render(&self, parts: TextFieldParts, style: &ResolvedStyle) -> View;
}

impl<F> TextFieldTemplate for F
where
    F: Fn(TextFieldParts, &ResolvedStyle) -> View + Send,
{
    fn render(&self, parts: TextFieldParts, style: &ResolvedStyle) -> View {
        self(parts, style)
    }
}

/// Default text-field structure: label above, prefix/field/
/// suffix row, helper below. With no decorations it is the
/// field itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultTextFieldTemplate;

impl TextFieldTemplate for DefaultTextFieldTemplate {
    fn render(&self, parts: TextFieldParts, _style: &ResolvedStyle) -> View {
        if parts.label.is_none()
            && parts.prefix.is_none()
            && parts.suffix.is_none()
            && parts.helper.is_none()
        {
            return parts.field;
        }
        let mut column = Column::new().spacing(4);
        if let Some(label) = parts.label {
            column = column.child(label);
        }
        if parts.prefix.is_some() || parts.suffix.is_some() {
            let mut row = Row::new()
                .spacing(8)
                .cross_alignment(crate::CrossAxisAlignment::Center);
            if let Some(prefix) = parts.prefix {
                row = row.child(prefix);
            }
            row = row.child(Expanded::new(parts.field));
            if let Some(suffix) = parts.suffix {
                row = row.child(suffix);
            }
            column = column.child(row.build());
        } else {
            column = column.child(parts.field);
        }
        if let Some(helper) = parts.helper {
            column = column.child(helper);
        }
        column.build()
    }
}
