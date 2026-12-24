use super::modifiers::{ViewModifiers, box_modifiers};
use super::state::{BuildContext, PointerPhase, PointerSample, StatefulWidget};
use super::style::DANGER_BACKGROUND;
use super::style::{
    ComponentStyle, ControlState, DefaultTextFieldTemplate, ResolvedStyle, TextFieldParts,
    TextFieldTemplate, state_style,
};
use super::{Icon, IconGlyph, Text, Widget, WidgetKey};
use crate::editing::{EditCommand, EditEvent, TextEditingController};
use crate::{ButtonId, Color, Content, FontFamily, TextStyle, View};

const TEXT_INK: Color = Color(40, 40, 40);
const PLACEHOLDER: Color = Color(150, 150, 155);
const SELECTION: Color = Color(170, 205, 255);
const CURSOR: Color = Color(30, 100, 220);
const DISABLED: Color = Color(170, 170, 175);
const SUPPORTING: Color = Color(100, 100, 108);
const ICON_TINT: Color = Color(110, 110, 115);

/// When a field's validator runs for display (M07.3).
/// `OnBlur` (default): errors appear after the field loses
/// focus (touched) and then track the text live. `OnSubmit`:
/// errors appear after a submit attempt (Enter in the
/// field, or `TextFieldState::request_validation`).
/// `Immediate`: always. Clearing is automatic in every
/// mode: the error recomputes from the current text on
/// each build, so fixing the value clears it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ValidationTiming {
    Immediate,
    #[default]
    OnBlur,
    OnSubmit,
}

/// A synchronous field validator: `Some(message)` is the
/// error to show, `None` is valid. Application-owned
/// business rules stay outside the widget; validators are
/// pure functions of the text.
pub type FormValidator = Box<dyn Fn(&str) -> Option<String> + Send>;

/// Validator: the (trimmed) text must be non-empty.
pub fn required_validator(message: impl Into<String>) -> FormValidator {
    let message = message.into();
    Box::new(move |text: &str| {
        if text.trim().is_empty() {
            Some(message.clone())
        } else {
            None
        }
    })
}

/// Validator: the text must hold at least `min` characters.
pub fn min_length_validator(min: usize, message: impl Into<String>) -> FormValidator {
    let message = message.into();
    Box::new(move |text: &str| {
        if text.chars().count() < min {
            Some(message.clone())
        } else {
            None
        }
    })
}

/// Validator: the text must hold at most `max` characters.
pub fn max_length_validator(max: usize, message: impl Into<String>) -> FormValidator {
    let message = message.into();
    Box::new(move |text: &str| {
        if text.chars().count() > max {
            Some(message.clone())
        } else {
            None
        }
    })
}

/// Local state of a `TextField`: the controller (single
/// source of the content) plus the field's own horizontal
/// scroll offset and the in-progress drag anchor.
#[derive(Debug, Clone, Default)]
pub struct TextFieldState {
    controller: TextEditingController,
    scroll_x: usize,
    drag_anchor: Option<usize>,
    /// Selection (anchor, focus) captured at the provisional
    /// `Down` (M05.4 §6): an arena-loss `Cancel` restores it, so a
    /// press awarded to scroll leaves the committed selection
    /// untouched. Cleared on `Up` (commit point).
    drag_restore: Option<(usize, usize)>,
    /// Label of the last applied editing operation
    /// (gallery diagnostic; no buffer content).
    last_action: Option<&'static str>,
    enabled: bool,
    readonly: bool,
    /// Preferred vertical scroll offset in logical px
    /// (multiline mode; the compositor clamps it and keeps
    /// the cursor visible).
    scroll_y: usize,
    /// Editing mode last synchronized by the widget build.
    /// The controller text always satisfies this mode's
    /// sanitization policy (TYP-09 boundary).
    multiline: bool,
    /// The field has lost focus at least once (OnBlur
    /// validation timing).
    touched: bool,
    was_focused: bool,
    /// A submit attempt was requested (OnSubmit timing):
    /// Enter in a single-line field or an explicit
    /// `request_validation` call.
    validation_requested: bool,
}

impl TextFieldState {
    pub fn new_enabled(initial: String, enabled: bool, readonly: bool) -> Self {
        Self {
            controller: TextEditingController::with_text(initial),
            scroll_x: 0,
            scroll_y: 0,
            drag_anchor: None,
            drag_restore: None,
            last_action: None,
            enabled,
            readonly,
            multiline: false,
            touched: false,
            was_focused: false,
            validation_requested: false,
        }
    }

    pub fn controller(&self) -> &TextEditingController {
        &self.controller
    }

    pub fn controller_mut(&mut self) -> &mut TextEditingController {
        &mut self.controller
    }

    pub fn scroll_x(&self) -> usize {
        self.scroll_x
    }

    pub fn scroll_y(&self) -> usize {
        self.scroll_y
    }

    pub fn is_multiline(&self) -> bool {
        self.multiline
    }

    /// Clears the text (and both scroll offsets). Used by
    /// composite controls such as `SearchField`; returns
    /// whether anything changed.
    pub fn clear_text(&mut self) -> bool {
        let changed = self.controller.clear();
        if changed {
            self.scroll_x = 0;
            self.scroll_y = 0;
        }
        changed
    }

    /// Synchronizes the editing mode (TYP-09 single
    /// sanitization boundary): the stored text is rewritten
    /// under the mode policy, preserving the selection by
    /// character index. Called by `TextField::build` before
    /// any read, so keyboard, IME, semantics, programmatic
    /// and initial text all converge to one invariant.
    pub fn sync_mode(&mut self, multiline: bool) {
        self.multiline = multiline;
        let (cleaned, map) = sanitize_for_mode_map(self.controller.text(), multiline);
        if cleaned != self.controller.text() {
            let selection = self.controller.selection();
            let current = self.controller.text().to_string();
            let map_offset = |offset: usize| -> usize {
                let clamped = crate::editing::clamp_to_boundary(&current, offset);
                let char_index = current[..clamped].chars().count();
                map[char_index.min(map.len() - 1)]
            };
            let anchor = map_offset(selection.anchor());
            let focus = map_offset(selection.focus());
            self.controller.set_text(cleaned);
            let _ = self.controller.set_selection(anchor, focus);
        }
        if !multiline {
            self.scroll_y = 0;
        }
    }

    /// Last applied editing operation (fixed label, never
    /// user content).
    pub fn last_action(&self) -> Option<&'static str> {
        self.last_action
    }

    /// Records the last operation (diagnostic).
    pub fn note_action(&mut self, label: &'static str) {
        self.last_action = Some(label);
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }
    pub fn is_readonly(&self) -> bool {
        self.readonly
    }

    pub fn touched(&self) -> bool {
        self.touched
    }

    pub fn validation_requested(&self) -> bool {
        self.validation_requested
    }

    /// Records a submit attempt for `OnSubmit` validation
    /// timing. Returns whether the flag changed.
    pub fn request_validation(&mut self) -> bool {
        let changed = !self.validation_requested;
        self.validation_requested = true;
        changed
    }
    pub fn sync_flags(&mut self, enabled: bool, readonly: bool) {
        self.enabled = enabled;
        self.readonly = readonly;
    }
}

/// Text editor, single-line by default and multiline in
/// configuration (`multiline`/`min_lines`/`max_lines`) over
/// the same controller and geometry (TYP-07).
///
/// - Registers the focus destination with its `WidgetKey`
///   (the same identity as its state): tapping the field
///   focuses it and positions the cursor from real
///   typographic geometry. Multiline hit-testing resolves
///   the visual line from the pointer height.
/// - Dragging selects (anchored at Down); dragging out of
///   the field does not scroll the exterior (pointer
///   capture) nor transfer the gesture to another editor
///   if identity changes (Runtime session guard).
/// - Edit events (`TextInput`/`EditCommand`) only arrive
///   with logical focus + window focus; without focus they
///   are rejected without effect. Read-only: focus and
///   selection yes, mutations no. Disabled: neither.
/// - One sanitization boundary for every insertion path
///   (TYP-09): single-line mode replaces line breaks, tabs
///   and controls with spaces (keyboard, IME commit and
///   composing, semantics set-value, initial text and
///   programmatic assignment all converge here at build);
///   multiline mode normalizes CRLF/CR to LF, maps tabs to
///   a space and drops other controls. `InsertNewline`
///   inserts a break only in multiline mode; in
///   single-line mode it is a no-op (see validation:
///   a submit attempt).
/// - Cursor fixed visible with focus (no blinking in this
///   phase).
pub struct TextField {
    key: WidgetKey,
    button_id: ButtonId,
    initial: String,
    placeholder: Option<String>,
    enabled: bool,
    readonly: bool,
    semantics_label: Option<String>,
    style: TextStyle,
    family: FontFamily,
    text_color: Color,
    placeholder_color: Color,
    selection_color: Color,
    cursor_color: Color,
    themed: bool,
    theme_override: Option<crate::MaterialTheme>,
    control_style: ComponentStyle,
    state: ControlState,
    multiline: bool,
    min_lines: usize,
    max_lines: usize,
    label_text: Option<String>,
    supporting_text: Option<String>,
    error_controlled: bool,
    error_value: Option<String>,
    required: bool,
    leading_icon: Option<IconGlyph>,
    trailing_icon: Option<IconGlyph>,
    validator: Option<FormValidator>,
    validation_timing: ValidationTiming,
    label_view: Option<View>,
    helper_view: Option<View>,
    prefix_view: Option<View>,
    suffix_view: Option<View>,
    template: Option<Box<dyn TextFieldTemplate>>,
    modifiers: ViewModifiers,
}

impl TextField {
    pub fn new(key: WidgetKey, button_id: ButtonId) -> Self {
        Self {
            key,
            button_id,
            initial: String::new(),
            placeholder: None,
            enabled: true,
            readonly: false,
            semantics_label: None,
            style: TextStyle::default(),
            family: FontFamily::default(),
            text_color: TEXT_INK,
            placeholder_color: PLACEHOLDER,
            selection_color: SELECTION,
            cursor_color: CURSOR,
            themed: false,
            theme_override: None,
            control_style: ComponentStyle::new(),
            state: ControlState::default(),
            multiline: false,
            min_lines: 0,
            max_lines: 0,
            label_text: None,
            supporting_text: None,
            error_controlled: false,
            error_value: None,
            required: false,
            leading_icon: None,
            trailing_icon: None,
            validator: None,
            validation_timing: ValidationTiming::OnBlur,
            label_view: None,
            helper_view: None,
            prefix_view: None,
            suffix_view: None,
            template: None,
            modifiers: ViewModifiers::with_surface(None::<crate::ColorA>, 8, 6),
        }
    }

    pub fn initial(mut self, text: impl Into<String>) -> Self {
        self.initial = text.into();
        self
    }

    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = Some(placeholder.into());
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn readonly(mut self, readonly: bool) -> Self {
        self.readonly = readonly;
        self
    }

    /// Multiline editing (TYP-07): explicit line breaks,
    /// wrapping at the field width, up/down navigation over
    /// logical lines and an internal vertical viewport.
    /// Default minimum height is 3 lines (see `min_lines`).
    pub fn multiline(mut self, multiline: bool) -> Self {
        self.multiline = multiline;
        self
    }

    /// Minimum visual lines the box reserves (enables
    /// multiline mode when greater than 1).
    pub fn min_lines(mut self, lines: usize) -> Self {
        self.min_lines = lines;
        if lines > 1 {
            self.multiline = true;
        }
        self
    }

    /// Maximum visual lines before the internal viewport
    /// scrolls (0 = unbounded, the box grows with content;
    /// enables multiline mode when greater than 0).
    pub fn max_lines(mut self, lines: usize) -> Self {
        self.max_lines = lines;
        if lines > 0 {
            self.multiline = true;
        }
        self
    }

    pub fn style(mut self, style: TextStyle) -> Self {
        self.style = style;
        self
    }

    pub fn font_family(mut self, family: FontFamily) -> Self {
        self.family = family;
        self
    }

    pub fn text_color(mut self, color: Color) -> Self {
        self.text_color = color;
        self
    }

    pub fn placeholder_color(mut self, color: Color) -> Self {
        self.placeholder_color = color;
        self
    }

    pub fn selection_color(mut self, color: Color) -> Self {
        self.selection_color = color;
        self
    }

    pub fn cursor_color(mut self, color: Color) -> Self {
        self.cursor_color = color;
        self
    }

    /// Resolves visual values from the theme in scope in
    /// the `BuildContext`. Without it (and without a
    /// control style), the legacy fixed palette is kept.
    /// Accessible label for semantics (Phase 07G).
    pub fn semantics_label(mut self, label: impl Into<String>) -> Self {
        self.semantics_label = Some(label.into());
        self
    }

    pub fn themed(mut self) -> Self {
        self.themed = true;
        self
    }

    /// Explicit theme override (API-20 precedence: this
    /// wins over the context/subtree theme; without it,
    /// `themed()` resolves from the `BuildContext` theme).
    pub fn themed_with(mut self, theme: &crate::MaterialTheme) -> Self {
        self.theme_override = Some(theme.clone());
        self
    }

    /// Component style layer (background/typography/
    /// padding/radius/outline/motion of the field box).
    pub fn control_style(mut self, style: ComponentStyle) -> Self {
        self.control_style = style;
        self
    }

    /// Caller-supplied visual state (hovered/selected...).
    /// Enabled/focused always come from this widget.
    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    /// Label slot rendered above the field by the default
    /// template (or wherever a custom template places it).
    pub fn label(mut self, label: impl Widget) -> Self {
        self.label_view = Some(label.build());
        self
    }

    /// Helper-text slot rendered below the field.
    pub fn helper(mut self, helper: impl Widget) -> Self {
        self.helper_view = Some(helper.build());
        self
    }

    /// Prefix slot before the field (icon/text).
    pub fn prefix(mut self, prefix: impl Widget) -> Self {
        self.prefix_view = Some(prefix.build());
        self
    }

    /// Suffix slot after the field (icon/text/badge).
    pub fn suffix(mut self, suffix: impl Widget) -> Self {
        self.suffix_view = Some(suffix.build());
        self
    }

    /// Text label above the field (convenience over the
    /// `label` widget slot; an explicit `label` widget
    /// wins when both are set). With `required(true)` the
    /// label gains an asterisk marker.
    pub fn label_text(mut self, label: impl Into<String>) -> Self {
        self.label_text = Some(label.into());
        self
    }

    /// Supporting text below the field. Replaced by the
    /// error text while an error is displayed.
    pub fn supporting_text(mut self, text: impl Into<String>) -> Self {
        self.supporting_text = Some(text.into());
        self
    }

    /// Controlled error: `Some` always displays (and wins
    /// over the validator); `None` displays nothing and
    /// also suppresses the validator. The application owns
    /// clearing it (e.g. on submit, from form state).
    pub fn error(mut self, error: Option<String>) -> Self {
        self.error_controlled = true;
        self.error_value = error;
        self
    }

    /// Controlled error text (shorthand for `error(Some(..))`).
    pub fn error_text(mut self, text: impl Into<String>) -> Self {
        self.error_controlled = true;
        self.error_value = Some(text.into());
        self
    }

    /// Marks the field required: an asterisk is appended
    /// to the label. Pair with `required_validator` (or a
    /// controlled `error`) for the validation message.
    pub fn required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }

    /// Leading icon from the catalog, tinted from the
    /// theme. An explicit `prefix` widget wins over it.
    pub fn leading_icon(mut self, glyph: IconGlyph) -> Self {
        self.leading_icon = Some(glyph);
        self
    }

    /// Trailing icon from the catalog, tinted from the
    /// theme. An explicit `suffix` widget wins over it.
    pub fn trailing_icon(mut self, glyph: IconGlyph) -> Self {
        self.trailing_icon = Some(glyph);
        self
    }

    /// Synchronous validator (see `FormValidator`). Runs
    /// at build over the current text, so errors clear
    /// themselves as soon as the value becomes valid.
    pub fn validator(
        mut self,
        validator: impl Fn(&str) -> Option<String> + Send + 'static,
    ) -> Self {
        self.validator = Some(Box::new(validator));
        self
    }

    /// When the validator's error becomes visible
    /// (default `OnBlur`).
    pub fn validation_timing(mut self, timing: ValidationTiming) -> Self {
        self.validation_timing = timing;
        self
    }

    /// Visual structure template around the field. Focus
    /// registration, pointer capture, text bindings and the
    /// IME snapshot stay in this widget untouched.
    pub fn template(mut self, template: impl TextFieldTemplate + 'static) -> Self {
        self.template = Some(Box::new(template));
        self
    }

    box_modifiers!();

    pub fn build(self, ctx: &mut BuildContext) -> View {
        let key = self.key.clone();
        let initial = self.initial.clone();
        let init_enabled = self.enabled;
        let init_readonly = self.readonly;
        let focused = self.enabled && ctx.is_focused(&key);
        let state = ctx.state::<TextFieldState>(&key, || {
            TextFieldState::new_enabled(initial, init_enabled, init_readonly)
        });
        // Effective mode and the TYP-09 boundary: whatever
        // path wrote the controller, the stored text
        // satisfies the mode policy before anything reads it.
        let multiline = self.multiline || self.min_lines > 1 || self.max_lines > 0;
        let effective_min_lines = if self.min_lines > 0 {
            self.min_lines.max(1)
        } else if multiline {
            3
        } else {
            1
        };
        let effective_max_lines = if multiline { self.max_lines } else { 0 };
        state.sync_mode(multiline);
        state.sync_flags(self.enabled, self.readonly);
        if state.was_focused && !focused {
            state.touched = true;
        }
        state.was_focused = focused;
        let (
            text,
            selection,
            cursor_offset,
            cursor_affinity,
            scroll_x,
            scroll_y,
            touched,
            validation_requested,
        ) = {
            let controller = &state.controller;
            (
                controller.text().to_string(),
                (controller.selection().start(), controller.selection().end()),
                controller.cursor(),
                controller.caret_affinity(),
                state.scroll_x,
                state.scroll_y,
                state.touched,
                state.validation_requested,
            )
        };
        ctx.register_focus(&key, self.enabled, Some(self.button_id));
        ctx.set_cursor(
            self.button_id,
            if self.enabled {
                crate::runtime::CursorKind::Text
            } else {
                crate::runtime::CursorKind::NotAllowed
            },
        );
        if self.enabled && !self.readonly {
            let value_key = key.clone();
            ctx.register_value_action(value_key, move |state: &mut TextFieldState, call| {
                use crate::widgets::{SemanticsActionCall, SemanticsValue};
                match call {
                    SemanticsActionCall::SetValue(SemanticsValue::Text(text)) => state
                        .controller
                        .set_text(sanitize_for_mode(&text, multiline)),
                    _ => false,
                }
            });
        }

        // Style resolution (Phase 07B). Unstyled fields keep
        // the legacy palette and preset metrics pixel for
        // pixel; direct color/style setters are the
        // explicit layer on top of the themed layers.
        let styled = self.themed || self.theme_override.is_some() || !self.control_style.is_empty();
        let theme = self
            .theme_override
            .clone()
            .unwrap_or_else(|| ctx.theme().clone());
        // Label and supporting text sit on the page around
        // the field, so they resolve from the context theme
        // even when the field box itself is overridden.
        let page_theme = ctx.theme().clone();
        let mut visual_state = self.state;
        visual_state.enabled = self.enabled;
        visual_state.focused = self.enabled && ctx.is_focused(&key);
        let defaults = ComponentStyle::new()
            .content_color(self.text_color)
            .typography(self.style);
        let token_layer = if styled {
            ComponentStyle::new()
                .background(theme.colors.elevated)
                .content_color(theme.colors.on_surface)
                .typography(theme.typography.body)
                .padding(crate::widgets::logical_px(
                    theme.tokens.component.input_padding,
                ))
                .radius(crate::widgets::logical_px(theme.tokens.shape.small))
        } else {
            ComponentStyle::new()
        };
        let state_layer = if styled {
            state_style(&theme, &visual_state)
        } else {
            ComponentStyle::new()
        };
        let mut explicit = self.modifiers.explicit_style();
        if self.text_color != TEXT_INK {
            explicit = explicit.content_color(self.text_color);
        }
        if self.style != TextStyle::default() {
            explicit = explicit.typography(self.style);
        }
        let resolved: ResolvedStyle = ResolvedStyle::resolve(&[
            defaults,
            token_layer,
            self.control_style,
            state_layer,
            explicit,
        ]);
        let mut modifiers = self.modifiers;
        modifiers.apply_style(&resolved);

        let padding = modifiers.padding_value();
        let readonly = self.readonly;
        let enabled = self.enabled;
        // Scroll-estimate line height for keyboard-driven
        // cursor visibility (the compositor re-derives the
        // exact effective offset at paint time).
        let line_hint = {
            let style = resolved.text_style().unwrap_or(self.style);
            let hint = style.size * style.line_height.unwrap_or(1.25);
            if hint.is_finite() && hint > 0.0 {
                hint.ceil() as usize
            } else {
                1
            }
        };
        let visible_lines = if effective_max_lines > 0 {
            effective_max_lines
        } else {
            usize::MAX
        };
        if enabled {
            let handler_key = key.clone();
            ctx.bind_pointer(
                self.button_id,
                handler_key,
                move |state: &mut TextFieldState, sample: &PointerSample| {
                    pointer_edit(state, sample, readonly, padding, multiline)
                },
            );
            let text_key = key.clone();
            ctx.bind_text(
                text_key,
                self.button_id,
                move |state: &mut TextFieldState, event: &EditEvent| {
                    state.sync_flags(enabled, readonly);
                    state.sync_mode(multiline);
                    apply_edit_event(state, event, readonly, multiline, line_hint, visible_lines)
                },
            );
            ctx.bind_text_snapshot(key.clone(), |state: &TextFieldState| {
                let c = state.controller();
                let (a, f) = c.selection_utf16();
                let (s0, e0) = if a <= f { (a, f) } else { (f, a) };
                let comp = c.composing_range().and_then(|r| {
                    let s = crate::editing::utf8_offset_to_utf16(c.text(), r.start).ok()?;
                    let e = crate::editing::utf8_offset_to_utf16(c.text(), r.end).ok()?;
                    Some((s, e))
                });
                Some(crate::widgets::TextSnapshot {
                    text: c.text().to_string(),
                    selection_utf16: (s0, e0),
                    composing_utf16: comp,
                    multiline: state.is_multiline(),
                })
            });
        }

        let display = sanitize_for_mode(&text, multiline);
        let placeholder = self
            .placeholder
            .clone()
            .map(|text| sanitize_for_mode(&text, multiline));
        let placeholder_color = if !self.enabled {
            if styled {
                theme.colors.on_surface_variant
            } else {
                DISABLED
            }
        } else if self.placeholder_color != PLACEHOLDER {
            self.placeholder_color
        } else if styled {
            theme.colors.on_surface_variant
        } else {
            self.placeholder_color
        };
        let selection_color = if !self.enabled {
            Color(220, 220, 225)
        } else if self.selection_color != SELECTION {
            self.selection_color
        } else if styled {
            theme.colors.primary_container
        } else {
            self.selection_color
        };
        let cursor_color = if self.cursor_color != CURSOR {
            self.cursor_color
        } else if styled {
            theme.colors.primary
        } else {
            self.cursor_color
        };
        let family = if self.family != FontFamily::default() {
            self.family.clone()
        } else if styled {
            theme.typography.family.clone()
        } else {
            self.family.clone()
        };
        let content = Content::TextField(Box::new(crate::core::TextFieldContent {
            text: display,
            placeholder,
            style: resolved.text_style().unwrap_or(self.style),
            family,
            selection,
            cursor: if focused { Some(cursor_offset) } else { None },
            cursor_affinity,
            scroll_x,
            multiline,
            min_lines: effective_min_lines,
            max_lines: effective_max_lines,
            scroll_y,
            placeholder_color,
            selection_color,
            cursor_color,
            color: if self.enabled {
                resolved
                    .foreground_color()
                    .map(|c| c.rgb())
                    .unwrap_or(self.text_color)
            } else if styled {
                theme.colors.on_surface_variant
            } else {
                DISABLED
            },
        }));
        let mut view = View::new(content);
        view.button = Some(self.button_id);
        // The preset padding (8) enters through modifiers in
        // apply(); a resolved style has already overwritten
        // it when a themed/control layer set one.
        let mut field_desc =
            crate::widgets::SemanticsDesc::new(crate::widgets::AccessibilityRole::TextField)
                .value(crate::widgets::SemanticsValue::Text(text.clone()))
                .enabled(enabled)
                .widget_key(key.clone());
        let mut field_actions = crate::widgets::SemanticsActions::FOCUS;
        if enabled && !readonly {
            field_actions = field_actions.union(crate::widgets::SemanticsActions::SET_VALUE);
        }
        field_desc = field_desc.actions(field_actions);
        if let Some(label) = self.semantics_label.clone() {
            field_desc = field_desc.label(label);
        }
        // Validation resolution (M07.3): controlled error
        // wins; otherwise the validator shows per timing.
        // The scheme has no error role yet, so errors use
        // the shared danger color in every theme.
        let validator_error = self
            .validator
            .as_ref()
            .and_then(|validator| validator(&text))
            .filter(|error| !error.is_empty());
        let show_validator_error = match self.validation_timing {
            ValidationTiming::Immediate => true,
            ValidationTiming::OnBlur => touched,
            ValidationTiming::OnSubmit => validation_requested,
        };
        let displayed_error = if self.error_controlled {
            self.error_value.clone().filter(|error| !error.is_empty())
        } else if show_validator_error {
            validator_error
        } else {
            None
        };
        if let Some(description) = displayed_error
            .clone()
            .or_else(|| self.supporting_text.clone())
        {
            field_desc = field_desc.description(description);
        }
        let field = modifiers.apply(view).semantics(field_desc);

        let label_view = match (self.label_view, &self.label_text) {
            (Some(view), _) => Some(if self.required {
                super::Row::new()
                    .spacing(2)
                    .child(view)
                    .child(Text::new("*").color(DANGER_BACKGROUND).build())
                    .build()
            } else {
                view
            }),
            (None, Some(text)) => {
                let label = if self.required {
                    format!("{text} *")
                } else {
                    text.clone()
                };
                Some(
                    Text::new(label)
                        .style(if styled {
                            page_theme.typography.body
                        } else {
                            self.style
                        })
                        .color(if styled {
                            page_theme.colors.on_surface
                        } else {
                            TEXT_INK
                        })
                        .build(),
                )
            }
            (None, None) => None,
        };
        let icon_color = if styled {
            theme.colors.on_surface_variant
        } else {
            ICON_TINT
        };
        let prefix_view = self.prefix_view.or_else(|| {
            self.leading_icon
                .map(|glyph| Icon::new(glyph).size(20.0).color(icon_color).build())
        });
        let suffix_view = self.suffix_view.or_else(|| {
            self.trailing_icon
                .map(|glyph| Icon::new(glyph).size(20.0).color(icon_color).build())
        });
        let helper_view = if let Some(error) = &displayed_error {
            Some(
                Text::new(error.clone())
                    .style(if styled {
                        theme.typography.body
                    } else {
                        self.style
                    })
                    .color(DANGER_BACKGROUND)
                    .build(),
            )
        } else if let Some(supporting) = &self.supporting_text {
            Some(
                Text::new(supporting.clone())
                    .style(if styled {
                        page_theme.typography.body
                    } else {
                        self.style
                    })
                    .color(if styled {
                        page_theme.colors.on_surface_variant
                    } else {
                        SUPPORTING
                    })
                    .build(),
            )
        } else {
            self.helper_view
        };
        let parts = TextFieldParts {
            label: label_view,
            prefix: prefix_view,
            field,
            suffix: suffix_view,
            helper: helper_view,
        };
        match self.template {
            Some(template) => template.render(parts, &resolved),
            None => DefaultTextFieldTemplate.render(parts, &resolved),
        }
    }
}

impl StatefulWidget for TextField {
    type State = TextFieldState;

    fn key(&self) -> &WidgetKey {
        &self.key
    }

    fn initial_state(&self) -> TextFieldState {
        TextFieldState::new_enabled(self.initial.clone(), self.enabled, self.readonly)
    }

    fn build(self, ctx: &mut BuildContext) -> View {
        TextField::build(self, ctx)
    }
}

/// Single-line policy: line breaks, tabs and controls are
/// shown as a space. Kept for compatibility; new code goes
/// through `sanitize_for_mode` at the insertion boundary.
pub fn sanitize(text: &str) -> String {
    sanitize_for_mode(text, false)
}

/// Multiline policy (TYP-09): CRLF and CR normalize to LF,
/// tabs become one space, and every other control
/// (including C1 controls and DEL) is dropped. Line breaks
/// are preserved; logical lines are the `\n`-separated
/// segments of the normalized text.
pub fn sanitize_multiline(text: &str) -> String {
    sanitize_for_mode(text, true)
}

/// Applies the mode policy to `text` (see `sanitize` and
/// `sanitize_multiline`). This is the single sanitization
/// boundary for keyboard, IME, semantics, initial and
/// programmatic text in `TextField`.
pub fn sanitize_for_mode(text: &str, multiline: bool) -> String {
    sanitize_for_mode_map(text, multiline).0
}

/// Sanitizes and records, for every character boundary of
/// the input (index 0..=char count), the byte offset of
/// that boundary in the cleaned text, so a selection can be
/// remapped across normalization.
fn sanitize_for_mode_map(text: &str, multiline: bool) -> (String, Vec<usize>) {
    let mut cleaned = String::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.chars().count() + 1);
    map.push(0);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if multiline && c == '\r' && chars.peek() == Some(&'\n') {
            cleaned.push('\n');
            map.push(cleaned.len());
            chars.next();
            map.push(cleaned.len());
        } else if multiline && (c == '\r' || c == '\n') {
            cleaned.push('\n');
            map.push(cleaned.len());
        } else if multiline && c == '\t' {
            cleaned.push(' ');
            map.push(cleaned.len());
        } else if multiline && c.is_control() {
            map.push(cleaned.len());
        } else if !multiline && c.is_control() {
            cleaned.push(' ');
            map.push(cleaned.len());
        } else {
            cleaned.push(c);
            map.push(cleaned.len());
        }
    }
    (cleaned, map)
}

fn pointer_edit(
    state: &mut TextFieldState,
    sample: &PointerSample,
    readonly: bool,
    padding: usize,
    multiline: bool,
) -> bool {
    let Some(offset) = sample.text_offset else {
        return false;
    };
    let mut changed = false;
    match sample.phase {
        PointerPhase::Down => {
            // Provisional delivery (M05.4 §6): remember the
            // committed selection so an arena-loss Cancel below
            // can restore it untouched.
            state.drag_restore = Some(state.controller.selection_utf16());
            state.drag_anchor = Some(offset);
            changed |= state
                .controller
                .set_cursor_with_affinity(
                    offset,
                    sample
                        .text_affinity
                        .unwrap_or(crate::editing::CaretAffinity::Downstream),
                )
                .unwrap_or(false);
        }
        PointerPhase::Move => {
            if let Some(anchor) = state.drag_anchor {
                changed |= state
                    .controller
                    .set_selection(anchor, offset)
                    .unwrap_or(false);
            } else {
                changed |= state
                    .controller
                    .set_cursor_with_affinity(
                        offset,
                        sample
                            .text_affinity
                            .unwrap_or(crate::editing::CaretAffinity::Downstream),
                    )
                    .unwrap_or(false);
            }
        }
        PointerPhase::Up => {
            state.drag_anchor = None;
            state.drag_restore = None;
        }
        PointerPhase::Cancel => {
            state.drag_anchor = None;
            if let Some((anchor, focus)) = state.drag_restore.take() {
                changed |= state
                    .controller
                    .set_selection(anchor, focus)
                    .unwrap_or(false);
            }
        }
        // Hover transitions do not move cursor/selection.
        PointerPhase::Enter | PointerPhase::Leave => {}
    }
    if changed {
        state.last_action = Some(match sample.phase {
            PointerPhase::Down => "pointer cursor",
            PointerPhase::Move => "pointer selection",
            PointerPhase::Up | PointerPhase::Cancel => "pointer cursor",
            PointerPhase::Enter | PointerPhase::Leave => "pointer cursor",
        });
        adjust_scroll(state, sample, padding);
        if multiline {
            adjust_scroll_y(state, sample, padding);
        }
    }
    let _ = readonly; // selection/cursor are allowed read-only
    changed
}

/// Vertical counterpart of `adjust_scroll`: keeps the
/// pointer's line inside the field's inner height.
fn adjust_scroll_y(state: &mut TextFieldState, sample: &PointerSample, padding: usize) {
    let (_rx, ry, _rw, rh) = sample.rect;
    let inner = rh.saturating_sub(padding.saturating_mul(2));
    if inner == 0 {
        return;
    }
    let rel = sample.y.saturating_sub(ry);
    if rel < state.scroll_y {
        state.scroll_y = rel;
    } else if rel >= state.scroll_y + inner {
        state.scroll_y = rel - inner + 1;
    }
}

fn adjust_scroll(state: &mut TextFieldState, sample: &PointerSample, padding: usize) {
    let (_rx, _ry, rw, _rh) = sample.rect;
    let inner = rw.saturating_sub(padding.saturating_mul(2));
    if inner == 0 {
        return;
    }
    let rel = sample.x.saturating_sub(sample.rect.0);
    if rel < state.scroll_x {
        state.scroll_x = rel;
    } else if rel >= state.scroll_x + inner {
        state.scroll_x = rel - inner + 1;
    }
}

fn apply_edit_event(
    state: &mut TextFieldState,
    event: &EditEvent,
    readonly: bool,
    multiline: bool,
    line_hint: usize,
    visible_lines: usize,
) -> bool {
    let (changed, label) = match event {
        EditEvent::Text(inserted) => {
            if readonly {
                return false;
            }
            let cleaned = sanitize_for_mode(inserted, multiline);
            (state.controller.insert_text(&cleaned), "inserted text")
        }
        EditEvent::MoveVertical {
            offset,
            affinity,
            preferred_x_bits,
            extend,
        } => (
            state.controller.move_to_visual_position(
                *offset,
                *affinity,
                f32::from_bits(*preferred_x_bits),
                *extend,
            ),
            if *extend {
                "extend vertical selection"
            } else {
                "move vertically"
            },
        ),
        EditEvent::Command(command) => match command {
            EditCommand::Backspace => {
                (!readonly && state.controller.delete_backward(), "backspace")
            }
            // Multiline: a real line break. Single-line: the
            // command is a submit attempt (handled by the
            // caller through `validation_requested`; here it
            // edits nothing).
            EditCommand::InsertNewline => {
                if multiline {
                    (
                        !readonly && state.controller.insert_newline(),
                        "inserted newline",
                    )
                } else {
                    // Single-line Enter is a submit attempt:
                    // it edits nothing but raises the flag
                    // `OnSubmit` validation timing reads.
                    (state.request_validation(), "validation requested")
                }
            }
            EditCommand::Delete => (
                !readonly && state.controller.delete_forward(),
                "delete forward",
            ),
            EditCommand::MoveLeft => (state.controller.move_left(), "move left"),
            EditCommand::MoveRight => (state.controller.move_right(), "move right"),
            // Home/End: line boundaries when multiline,
            // buffer boundaries when single-line (identical
            // there, since there is only one line).
            EditCommand::MoveStart => {
                let changed = if multiline {
                    let target = state.controller.line_start_of(state.controller.cursor());
                    state.controller.set_cursor(target).unwrap_or(false)
                } else {
                    state.controller.move_start()
                };
                (changed, "move to line start")
            }
            EditCommand::MoveEnd => {
                let changed = if multiline {
                    let target = state.controller.line_end_of(state.controller.cursor());
                    state.controller.set_cursor(target).unwrap_or(false)
                } else {
                    state.controller.move_end()
                };
                (changed, "move to line end")
            }
            EditCommand::MoveUp => (state.controller.move_up(), "move up"),
            EditCommand::MoveDown => (state.controller.move_down(), "move down"),
            EditCommand::SelectAll => (state.controller.select_all(), "select all"),
            EditCommand::ExtendSelectionLeft => (
                state.controller.extend_selection_left(),
                "extend selection left",
            ),
            EditCommand::ExtendSelectionRight => (
                state.controller.extend_selection_right(),
                "extend selection right",
            ),
            EditCommand::ExtendSelectionStart => {
                let changed = if multiline {
                    let focus = state.controller.cursor();
                    let target = state.controller.line_start_of(focus);
                    let anchor = state.controller.selection().anchor();
                    state
                        .controller
                        .set_selection(anchor, target)
                        .unwrap_or(false)
                } else {
                    state.controller.extend_selection_start()
                };
                (changed, "extend selection to line start")
            }
            EditCommand::ExtendSelectionUp => (
                state.controller.extend_selection_up(),
                "extend selection up",
            ),
            EditCommand::ExtendSelectionDown => (
                state.controller.extend_selection_down(),
                "extend selection down",
            ),
            EditCommand::ExtendSelectionEnd => {
                let changed = if multiline {
                    let focus = state.controller.cursor();
                    let target = state.controller.line_end_of(focus);
                    let anchor = state.controller.selection().anchor();
                    state
                        .controller
                        .set_selection(anchor, target)
                        .unwrap_or(false)
                } else {
                    state.controller.extend_selection_end()
                };
                (changed, "extend selection to line end")
            }
        },
        EditEvent::ImeCommit {
            text,
            new_cursor_position,
        } => {
            let cleaned = sanitize_for_mode(text, multiline);
            (
                !readonly && state.controller.commit_text(&cleaned, *new_cursor_position),
                "ime commit",
            )
        }
        EditEvent::ImeSetComposing {
            text,
            new_cursor_position,
        } => {
            let cleaned = sanitize_for_mode(text, multiline);
            (
                !readonly
                    && state
                        .controller
                        .set_composing_text(&cleaned, *new_cursor_position),
                "ime composing",
            )
        }
        EditEvent::ImeSetComposingRegion {
            start_utf16,
            end_utf16,
        } => (
            !readonly
                && state
                    .controller
                    .set_composing_region_utf16(*start_utf16, *end_utf16)
                    .unwrap_or(false),
            "ime composing region",
        ),
        EditEvent::ImeFinishComposing => (
            !readonly && state.controller.finish_composing_text(),
            "ime finish",
        ),
        EditEvent::ImeCancelComposing => (
            !readonly && state.controller.cancel_composing_text(),
            "ime cancel",
        ),
        EditEvent::ImeSetSelection {
            start_utf16,
            end_utf16,
        } => (
            state
                .controller
                .set_selection_utf16(*start_utf16, *end_utf16)
                .unwrap_or(false),
            "ime set selection",
        ),
        EditEvent::ImeDeleteSurrounding {
            before_utf16,
            after_utf16,
        } => (
            !readonly
                && state
                    .controller
                    .delete_surrounding_text_utf16(*before_utf16, *after_utf16),
            "ime delete surrounding",
        ),
        EditEvent::ImeDeleteSurroundingCodePoints { before, after } => (
            !readonly
                && state
                    .controller
                    .delete_surrounding_text_in_code_points(*before, *after),
            "ime delete surrounding",
        ),
    };
    if changed {
        state.last_action = Some(label);
        if multiline {
            ensure_cursor_line_visible(state, line_hint, visible_lines);
        }
    }
    changed
}

/// Keeps the cursor's logical line inside the bounded
/// viewport (`visible_lines`); a no-op when unbounded.
/// Wrapped visual lines are aligned exactly by the
/// compositor's effective offset; this tracks the stored
/// preference the pointer path also updates.
fn ensure_cursor_line_visible(state: &mut TextFieldState, line_hint: usize, visible_lines: usize) {
    if line_hint == 0 || visible_lines == 0 || visible_lines == usize::MAX {
        return;
    }
    let cursor = state.controller.cursor();
    let line = state.controller.text()[..cursor]
        .chars()
        .filter(|c| *c == '\n')
        .count();
    let cy = line.saturating_mul(line_hint);
    let inner = visible_lines.saturating_mul(line_hint);
    if cy < state.scroll_y {
        state.scroll_y = cy;
    } else if cy >= state.scroll_y.saturating_add(inner) {
        state.scroll_y = cy.saturating_sub(inner).saturating_add(line_hint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_line_policy_replaces_all_controls() {
        assert_eq!(sanitize("a\nb\rc\td"), "a b c d");
        // C1 controls (two-byte UTF-8) become one space;
        // the insertion boundary makes length changes
        // safe now (TYP-09).
        assert_eq!(sanitize("a\u{85}b"), "a b");
        assert_eq!(sanitize_for_mode("a\u{7f}b", false), "a b");
    }

    #[test]
    fn multiline_policy_normalizes_breaks_and_drops_controls() {
        assert_eq!(sanitize_multiline("a\r\nb\rc\nd"), "a\nb\nc\nd");
        assert_eq!(sanitize_multiline("a\tb\u{85}c\u{7f}d"), "a bcd");
        assert_eq!(sanitize_for_mode("a\nb", true), "a\nb");
    }

    #[test]
    fn sync_mode_single_line_rewrites_text_and_keeps_selection() {
        let mut state = TextFieldState::new_enabled("ab\ncd".to_string(), true, false);
        state
            .controller_mut()
            .set_selection(1, 4)
            .expect("selection");
        state.sync_mode(false);
        assert_eq!(state.controller().text(), "ab cd");
        // Character indexes preserved: anchor after 'a',
        // focus after 'c' in the cleaned text.
        assert_eq!(state.controller().selection().anchor(), 1);
        assert_eq!(state.controller().selection().focus(), 4);
    }

    #[test]
    fn sync_mode_multiline_normalizes_crlf_and_keeps_selection() {
        let mut state = TextFieldState::new_enabled("ab\r\ncd".to_string(), true, false);
        state.controller_mut().set_cursor(5).expect("cursor");
        state.sync_mode(true);
        assert_eq!(state.controller().text(), "ab\ncd");
        assert!(state.is_multiline());
        // Offset 5 (after 'c') maps past the collapsed CRLF.
        assert_eq!(state.controller().cursor(), 4);
    }

    #[test]
    fn validator_helpers_match_contract() {
        let required = required_validator("Required");
        assert_eq!(required("").as_deref(), Some("Required"));
        assert_eq!(required("   ").as_deref(), Some("Required"));
        assert_eq!(required(" x "), None);
        let min = min_length_validator(3, "Too short");
        assert_eq!(min("ab").as_deref(), Some("Too short"));
        assert_eq!(min("abc"), None);
        let max = max_length_validator(2, "Too long");
        assert_eq!(max("abc").as_deref(), Some("Too long"));
        assert_eq!(max("ab"), None);
    }

    #[test]
    fn sync_mode_multiline_keeps_breaks() {
        let mut state = TextFieldState::new_enabled("a\nb".to_string(), true, false);
        state.sync_mode(true);
        assert_eq!(state.controller().text(), "a\nb");
        assert!(state.is_multiline());
    }
}
