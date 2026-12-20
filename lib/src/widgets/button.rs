use super::modifiers::{ViewModifiers, box_modifiers};
use super::state::BuildContext;
use super::style::{
    ButtonParts, ButtonTemplate, ComponentStyle, ComponentVariant, ControlState, ResolvedStyle,
    resolve_control_style, state_style,
};
use super::{DefaultButtonTemplate, Text, Widget};
use crate::material::MaterialTheme;
use crate::runtime::CursorKind;
use crate::{ButtonId, Color, TextStyle, View};

/// Legacy default label color (kept for unstyled buttons).
const LEGACY_LABEL_COLOR: Color = Color(22, 47, 43);

/// Declarative button.
///
/// Use an explicit `id` or register an owned `callback`.
/// Without either (or with `enabled(false)`) the
/// result is a non-clickable container with the same visual
/// structure; the application receives no `on_click`. The
/// default label is the `Text::new` one, stylable with
/// `text_style`/`text_color` (explicit layer) or with a
/// component style; `child` replaces the label entirely.
///
/// Phase 07B styling: `themed(theme)`/`variant_with_theme`
/// resolve metrics from design tokens, `control_style(..)`
/// is the component layer, `state(..)` the visual-state
/// layer, and the direct box modifiers are the explicit
/// layer (highest precedence). `template(..)` swaps the
/// visual structure (leading/label/trailing slots) without
/// touching the button identity or click routing.
pub struct Button {
    id: Option<ButtonId>,
    callback: bool,
    label: String,
    label_style: Option<TextStyle>,
    label_color: Option<crate::ColorA>,
    custom: Option<View>,
    leading: Option<View>,
    trailing: Option<View>,
    theme: Option<MaterialTheme>,
    variant: Option<ComponentVariant>,
    control_style: ComponentStyle,
    state: ControlState,
    template: Option<Box<dyn ButtonTemplate>>,
    transparent_default: bool,
    semantics_label: Option<String>,
    cursor: Option<CursorKind>,
    modifiers: ViewModifiers,
}

impl Button {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            id: None,
            callback: false,
            label: label.into(),
            label_style: None,
            label_color: None,
            custom: None,
            leading: None,
            trailing: None,
            theme: None,
            variant: None,
            control_style: ComponentStyle::new(),
            state: ControlState::default(),
            template: None,
            transparent_default: false,
            semantics_label: None,
            cursor: None,
            modifiers: ViewModifiers::default(),
        }
    }

    /// Stable button identity (destination of `Application::on_click`).
    pub fn id(mut self, id: ButtonId) -> Self {
        self.callback = false;
        self.id = Some(id);
        self
    }

    /// Alias of [`Button::id`] named for event syntax
    /// (Phase M01, §8 of the spec): `Button::new("Start").on_click(START)`
    /// is the const-id routing form the `ui!` macro
    /// expands to. State-bound closures go through
    /// `BuildContext::bind_button` instead; there is one
    /// dispatch architecture, not two.
    pub fn on_click(self, id: ButtonId) -> Self {
        self.id(id)
    }

    /// Binds an owned callback at a stable local event site in the current
    /// component. Repeated sites require distinct component scopes.
    /// The `ui!` macro supplies the site's source location.
    ///
    /// ```
    /// use kairux::prelude::*;
    /// fn counter(ctx: &mut BuildContext, name: &str) -> View {
    ///     ctx.with_component(name, |ctx| {
    ///         let count = ctx.signal(&ctx.local_key("count"), || 0u32);
    ///         let label = format!("Count: {}", ctx.observe(&count));
    ///         ui!(ctx; Button(label) {
    ///             on_click: move || count.update(|n| *n += 1)
    ///         })
    ///     })
    /// }
    /// ```
    pub fn callback(
        mut self,
        ctx: &mut BuildContext,
        site: &str,
        handler: impl FnMut() + Send + 'static,
    ) -> Self {
        self.id = Some(ctx.register_callback(site, handler));
        self.callback = true;
        self
    }

    /// Custom content; replaces the text label.
    pub fn child(mut self, child: impl Widget) -> Self {
        self.custom = Some(child.build());
        self
    }

    /// Leading slot (icon/avatar), before the label.
    pub fn leading(mut self, leading: impl Widget) -> Self {
        self.leading = Some(leading.build());
        self
    }

    /// Trailing slot (icon/badge), after the label.
    pub fn trailing(mut self, trailing: impl Widget) -> Self {
        self.trailing = Some(trailing.build());
        self
    }

    /// Typography of the label (ignored with `child`).
    /// Explicit layer: wins over variant/state/component styles.
    pub fn text_style(mut self, style: TextStyle) -> Self {
        self.label_style = Some(style);
        self
    }

    /// Color of the label (ignored with `child`).
    /// Explicit layer: wins over variant/state/component styles.
    pub fn text_color(mut self, color: impl Into<crate::ColorA>) -> Self {
        self.label_color = Some(color.into());
        self
    }

    /// Resolves token/variant metrics from `theme` (cloned
    /// into the builder; no global state is involved).
    pub fn themed(mut self, theme: &MaterialTheme) -> Self {
        self.theme = Some(theme.clone());
        self
    }

    /// Sets the variant and the theme it resolves from.
    pub fn variant_with_theme(mut self, theme: &MaterialTheme, variant: ComponentVariant) -> Self {
        self.theme = Some(theme.clone());
        self.variant = Some(variant);
        self
    }

    /// Sets the variant, keeping any theme set with `themed`
    /// (or the light defaults when none was set).
    pub fn variant(mut self, variant: ComponentVariant) -> Self {
        self.variant = Some(variant);
        self
    }

    /// Component style layer (precedence below variant,
    /// state and explicit modifiers).
    pub fn control_style(mut self, style: ComponentStyle) -> Self {
        self.control_style = style;
        self
    }

    /// Visual state snapshot (enabled/selected/...).
    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    /// Accessible label (Phase 07G). Buttons with a text
    /// label expose it automatically; custom-content
    /// buttons need this to join the semantics tree.
    pub fn semantics_label(mut self, label: impl Into<String>) -> Self {
        self.semantics_label = Some(label.into());
        self
    }

    /// System cursor shown while this button is hovered
    /// (Phase 07G). Unset keeps the runtime default
    /// (`Pointer` over enabled buttons); `Default` keeps the
    /// ordinary arrow for apps that do not want a cursor change.
    pub fn cursor(mut self, kind: CursorKind) -> Self {
        self.cursor = Some(kind);
        self
    }

    /// Builds with automatic interaction state (Phase
    /// 07G): hovered/pressed/focused merge from the
    /// Runtime's pointer/focus snapshot for this button
    /// id, so apps need not supply them manually.
    /// Explicit `.state(..)` values are OR-merged (an
    /// explicit `true` is never cleared by the snapshot).
    pub fn build_with_context(mut self, ctx: &BuildContext) -> View {
        // API-21 identity diagnostic: an interactive button
        // with neither an id nor a callback can never be
        // clicked (it builds as a plain column). Record it
        // so diagnostics surface the misuse instead of
        // silently rendering a dead control. Intentionally
        // non-interactive visuals belong in Container/Text.
        if self.id.is_none() && !self.callback {
            ctx.record_interaction_warning();
        }
        // API-20 precedence: an explicit `themed(theme)`
        // wins; otherwise a variant/control-styled button
        // resolves from the context theme (subtree override
        // or application root) instead of light defaults.
        // Fully unstyled buttons keep the legacy look.
        if self.theme.is_none() && (self.variant.is_some() || !self.control_style.is_empty()) {
            self.theme = Some(ctx.theme().clone());
        }
        if let Some(id) = self.id {
            if ctx.is_hovered(id) {
                self.state.hovered = true;
            }
            if ctx.is_pressed(id) {
                self.state.pressed = true;
            }
            if ctx.is_button_focused(id) {
                self.state.focused = true;
            }
        }
        self.build()
    }

    /// Convenience for `state.enabled`: a disabled button
    /// renders the same structure but is not clickable.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.state.enabled = enabled;
        self
    }

    /// Convenience for `state.selected`.
    pub fn selected(mut self, selected: bool) -> Self {
        self.state.selected = selected;
        self
    }

    /// Visual structure template. Identity, hit-testing and
    /// click routing are unaffected.
    pub fn template(mut self, template: impl ButtonTemplate + 'static) -> Self {
        self.template = Some(Box::new(template));
        self
    }

    /// Suppresses the legacy mint default background when
    /// the resolved style carries no background. Used by
    /// composite controls (ListTile, toggles) that wrap
    /// this button internally on behalf of a styled host.
    pub(crate) fn clear_default_background(mut self) -> Self {
        self.transparent_default = true;
        self
    }

    box_modifiers!();

    pub fn build(self) -> View {
        // Explicit layer: direct modifiers plus the label
        // setters, which are the highest-precedence layer.
        let mut explicit = self.modifiers.explicit_style();
        if let Some(color) = self.label_color {
            explicit = explicit.content_color(color);
        }
        if let Some(style) = self.label_style {
            explicit = explicit.typography(style);
        }
        let defaults = ComponentStyle::new().content_color(LEGACY_LABEL_COLOR);
        let resolved: ResolvedStyle = match &self.theme {
            Some(theme) => resolve_control_style(
                theme,
                &defaults,
                &self.control_style,
                self.variant,
                &self.state,
                &explicit,
            ),
            None if self.variant.is_some() => resolve_control_style(
                &MaterialTheme::light(),
                &defaults,
                &self.control_style,
                self.variant,
                &self.state,
                &explicit,
            ),
            None => {
                // No theme: legacy behavior, plus the
                // caller-supplied state resolved against the
                // light defaults only when it deviates.
                let mut layers = vec![defaults, ComponentStyle::new(), self.control_style];
                if self.state != ControlState::default() {
                    layers.push(state_style(&MaterialTheme::light(), &self.state));
                }
                layers.push(explicit);
                ResolvedStyle::resolve(&layers)
            }
        };

        let text_label = (!self.label.is_empty()).then(|| self.label.clone());
        let content = match self.custom {
            Some(view) => view,
            None => Text::new(self.label)
                .style(resolved.text_style().unwrap_or_default())
                .color(
                    resolved
                        .foreground_color()
                        .map(|c| c.rgb())
                        .unwrap_or(LEGACY_LABEL_COLOR),
                )
                .build(),
        };
        let parts = ButtonParts {
            leading: self.leading,
            trailing: self.trailing,
            label: content,
        };
        let inner = match self.template {
            Some(template) => template.render(parts, &resolved),
            None => DefaultButtonTemplate.render(parts, &resolved),
        };
        let clickable = self.state.enabled;
        let mut base = match (self.id, clickable) {
            (Some(id), true) => crate::button(id, inner),
            _ => crate::column([inner]),
        };
        if self.callback {
            base.callback_button = self.id;
        }
        // The functional button's mint default is a legacy
        // unstyled look. Once a button is styled (theme,
        // variant, component style or state), a resolution
        // without background (e.g. Ghost) must be truly
        // transparent instead of leaking that default.
        let styled = self.theme.is_some()
            || self.variant.is_some()
            || !self.control_style.is_empty()
            || self.state != ControlState::default()
            || self.transparent_default;
        if styled && resolved.background_color().is_none() {
            base.background = None;
            base.gradient_end = None;
        }
        let mut modifiers = self.modifiers;
        // Translucent label color (API-24): fold its alpha
        // into the button's group opacity (documented
        // style-layer semantics; opaque colors unchanged).
        if let Some(fg) = resolved.foreground_color()
            && fg.a < 255
        {
            modifiers.fold_opacity(fg.a);
        }
        modifiers.apply_style(&resolved);
        // Applying modifiers may wrap the button view (the
        // min-size wrapper for variant touch targets): the
        // wrapper carries this widget's semantics below, so
        // it must keep the button identity or its semantics
        // node cannot be activated.
        // Only the hit-test identity is copied, and only
        // for plain (non-callback) buttons: for callback
        // buttons the inner view alone carries the managed
        // identity -- the Runtime's callback collector
        // would read a copied reserved id on the wrapper
        // as a legacy binding (DuplicateBinding).
        let base_button = base.button;
        let base_is_callback = base.callback_button.is_some();
        let mut view = modifiers.apply(base);
        if view.button.is_none() && !base_is_callback {
            view.button = base_button;
        }
        // Semantics (Phase 07G): text-labelled and
        // explicitly labelled buttons join the tree;
        // unlabelled custom-content buttons stay out
        // (and internal composite buttons don't nest).
        let label = self.semantics_label.clone().or(text_label);
        match label {
            Some(label) => {
                let mut desc =
                    crate::widgets::SemanticsDesc::new(crate::widgets::AccessibilityRole::Button)
                        .label(label)
                        .enabled(self.state.enabled)
                        .actions(if self.state.enabled && self.id.is_some() {
                            crate::widgets::SemanticsActions::ACTIVATE
                        } else {
                            crate::widgets::SemanticsActions::none()
                        });
                if self.callback
                    && let Some(id) = self.id
                {
                    desc = desc.widget_key(crate::WidgetKey::new("@callback", id.0.to_string()));
                }
                if self.state.selected {
                    desc = desc.selected(true);
                }
                view.semantics(desc)
            }
            None => view,
        }
    }
}

impl Widget for Button {
    fn build(self) -> View {
        Button::build(self)
    }

    fn build_with_context(self, ctx: &mut BuildContext) -> View {
        // The inherent snapshot build (hover/focus state
        // merging, Phase 07G) is the context-aware path;
        // the pure build() above remains for ctx-free use.
        let id = self.id;
        let cursor = self.cursor;
        let view = Button::build_with_context(self, ctx);
        if let (Some(id), Some(kind)) = (id, cursor) {
            ctx.set_cursor(id, kind);
        }
        view
    }
}
