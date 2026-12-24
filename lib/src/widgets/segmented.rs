//! SegmentedControl (M07.3): single-selection segmented
//! buttons over the existing `Button` dispatch and
//! `RadioGroup` option pattern (sequential ids from
//! `first_button_id`, one `Option<V>` selection in state so
//! two options can never be selected at once).
//!
//! ToggleButton evaluation: no separate toggle-button
//! widget is introduced, because `Button` already expresses
//! it -- `ControlState::selected` drives the selected
//! styling and the semantics `selected` flag, and clicks
//! activate the button id through the same path. Dedicated
//! `Checkbox`/`Switch` remain for their check/switch roles
//! and visuals.

use super::modifiers::{ViewModifiers, box_modifiers};
use super::state::{BuildContext, StatefulWidget};
use super::style::{ComponentVariant, ControlState};
use super::{Button, Column, Expanded, Row, Surface, Text, Widget, WidgetKey};
use crate::runtime::{KeyChord, KeyCode};
use crate::{ButtonId, View};

/// One segment option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentedOption<V> {
    pub value: V,
    pub label: String,
    pub enabled: bool,
}

impl<V> SegmentedOption<V> {
    pub fn new(value: V, label: impl Into<String>) -> Self {
        Self {
            value,
            label: label.into(),
            enabled: true,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// Local state: at most one selected value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SegmentedState<V> {
    selected: Option<V>,
}

impl<V> SegmentedState<V> {
    pub fn selected(&self) -> Option<&V> {
        self.selected.as_ref()
    }
}

/// Single-selection segmented control. Uncontrolled by
/// default; `value(..)` makes it controlled (the argument
/// always wins for display; clicks still record the
/// internal state and activate the option id).
pub struct SegmentedControl<V> {
    key: WidgetKey,
    first_button_id: ButtonId,
    options: Vec<SegmentedOption<V>>,
    initial: Option<V>,
    controlled_value: Option<Option<V>>,
    enabled: bool,
    label_text: Option<String>,
    supporting_text: Option<String>,
    error_value: Option<String>,
    semantics_label: Option<String>,
    theme_override: Option<crate::MaterialTheme>,
    modifiers: ViewModifiers,
}

impl<V> SegmentedControl<V> {
    pub fn new(key: WidgetKey, first_button_id: ButtonId) -> Self {
        Self {
            key,
            first_button_id,
            options: Vec::new(),
            initial: None,
            controlled_value: None,
            enabled: true,
            label_text: None,
            supporting_text: None,
            error_value: None,
            semantics_label: None,
            theme_override: None,
            modifiers: ViewModifiers::default(),
        }
    }

    pub fn option(mut self, value: V, label: impl Into<String>) -> Self {
        self.options.push(SegmentedOption::new(value, label));
        self
    }

    pub fn options(mut self, options: Vec<SegmentedOption<V>>) -> Self {
        self.options = options;
        self
    }

    pub fn initial(mut self, value: V) -> Self {
        self.initial = Some(value);
        self
    }

    /// Controlled selection (always wins for display).
    pub fn value(mut self, value: V) -> Self {
        self.controlled_value = Some(Some(value));
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn label_text(mut self, label: impl Into<String>) -> Self {
        self.label_text = Some(label.into());
        self
    }

    pub fn supporting_text(mut self, text: impl Into<String>) -> Self {
        self.supporting_text = Some(text.into());
        self
    }

    /// Controlled error text below the control.
    pub fn error(mut self, error: Option<String>) -> Self {
        self.error_value = error;
        self
    }

    pub fn semantics_label(mut self, label: impl Into<String>) -> Self {
        self.semantics_label = Some(label.into());
        self
    }

    pub fn themed_with(mut self, theme: &crate::MaterialTheme) -> Self {
        self.theme_override = Some(theme.clone());
        self
    }

    box_modifiers!();
}

impl<V: Clone + PartialEq + Send + 'static> SegmentedControl<V> {
    pub fn build(self, ctx: &mut BuildContext) -> View {
        let key = self.key.clone();
        let initial = self.initial.clone();
        let options = self.options.clone();
        let theme = self
            .theme_override
            .clone()
            .unwrap_or_else(|| ctx.theme().clone());
        // Above/below-control texts sit on the page: they
        // resolve from the context theme, not the override.
        let page_theme = ctx.theme().clone();
        let master_enabled = self.enabled;

        let state_selected = {
            let state = ctx.state::<SegmentedState<V>>(&key, || SegmentedState {
                selected: initial.clone(),
            });
            state.selected.clone()
        };
        let shown = match &self.controlled_value {
            Some(controlled) => controlled.clone(),
            None => state_selected,
        };
        let shown_index = shown
            .as_ref()
            .and_then(|value| options.iter().position(|option| option.value == *value));

        let any_enabled = master_enabled && options.iter().any(|option| option.enabled);
        let focus_id = shown_index
            .filter(|index| options[*index].enabled)
            .or_else(|| options.iter().position(|option| option.enabled))
            .map(|index| ButtonId(self.first_button_id.0 + index as u64));
        if any_enabled && let Some(id) = focus_id {
            ctx.register_focus(&key, true, Some(id));
        }

        // Bindings. The group is a single Tab stop (its
        // focus destination points at the selected/first
        // enabled segment button), so arrow keys bound to
        // the group key move the selection between enabled
        // neighbours; Enter/Space activate the focused
        // segment through the normal button path.
        if master_enabled {
            for (index, option) in options.iter().enumerate() {
                if !option.enabled {
                    continue;
                }
                let option_id = ButtonId(self.first_button_id.0 + index as u64);
                let value = option.value.clone();
                ctx.bind_button(
                    option_id,
                    key.clone(),
                    move |state: &mut SegmentedState<V>| {
                        if state.selected.as_ref() == Some(&value) {
                            false
                        } else {
                            state.selected = Some(value.clone());
                            true
                        }
                    },
                );
            }
            if options.iter().any(|option| option.enabled) {
                let flags: Vec<bool> = options.iter().map(|o| o.enabled).collect();
                let left_values = options.iter().map(|o| o.value.clone()).collect::<Vec<V>>();
                let left_flags = flags.clone();
                ctx.bind_focused_key(
                    KeyChord::new(KeyCode::ArrowLeft),
                    key.clone(),
                    move |state: &mut SegmentedState<V>| {
                        step_from_selection(state, &left_values, &left_flags, false)
                    },
                );
                let right_values = options.iter().map(|o| o.value.clone()).collect::<Vec<V>>();
                ctx.bind_focused_key(
                    KeyChord::new(KeyCode::ArrowRight),
                    key.clone(),
                    move |state: &mut SegmentedState<V>| {
                        step_from_selection(state, &right_values, &flags, true)
                    },
                );
            }
        }

        // Segment buttons in one tonal track.
        let mut row = Row::new().spacing(4);
        for (index, option) in options.iter().enumerate() {
            let option_id = ButtonId(self.first_button_id.0 + index as u64);
            let is_selected = shown_index == Some(index);
            let state = ControlState {
                enabled: master_enabled && option.enabled,
                selected: is_selected,
                ..ControlState::default()
            };
            let button = Button::new(option.label.clone())
                .id(option_id)
                .variant_with_theme(
                    &theme,
                    if is_selected {
                        ComponentVariant::Primary
                    } else {
                        ComponentVariant::Secondary
                    },
                )
                .state(state)
                .enabled(master_enabled && option.enabled)
                .build_with_context(ctx);
            row = row.child(Expanded::new(button));
        }
        let track = Surface::new()
            .color(theme.colors.secondary_container)
            .radius(crate::widgets::logical_px(theme.tokens.shape.small))
            .padding(4)
            .child(row.build())
            .build();
        let mut desc = crate::widgets::SemanticsDesc::new(crate::widgets::AccessibilityRole::List)
            .enabled(master_enabled)
            .widget_key(key.clone());
        if let Some(label) = self
            .semantics_label
            .clone()
            .or_else(|| self.label_text.clone())
        {
            desc = desc.label(label);
        }
        if let Some(error) = &self.error_value {
            desc = desc.description(error.clone());
        } else if let Some(supporting) = &self.supporting_text {
            desc = desc.description(supporting.clone());
        }
        let track = track.semantics(desc);

        let mut column = Column::new().spacing(4).stretch();
        if let Some(label) = &self.label_text {
            column = column.child(
                Text::new(label.clone())
                    .style(page_theme.typography.body)
                    .color(page_theme.colors.on_surface)
                    .build(),
            );
        }
        column = column.child(track);
        if let Some(error) = &self.error_value {
            column = column.child(
                Text::new(error.clone())
                    .style(theme.typography.body)
                    .color(page_theme.colors.error)
                    .build(),
            );
        } else if let Some(supporting) = &self.supporting_text {
            column = column.child(
                Text::new(supporting.clone())
                    .style(page_theme.typography.body)
                    .color(page_theme.colors.on_surface_variant)
                    .build(),
            );
        }
        self.modifiers.apply(column.build())
    }
}

/// Moves the selection to the previous/next enabled
/// option relative to the current selection (or to the
/// nearest end when nothing is selected); returns whether
/// it changed.
fn step_from_selection<V: Clone + PartialEq>(
    state: &mut SegmentedState<V>,
    values: &[V],
    flags: &[bool],
    forward: bool,
) -> bool {
    let current = state
        .selected
        .as_ref()
        .and_then(|selected| values.iter().position(|value| value == selected));
    let target = match current {
        None => {
            if forward {
                flags.iter().position(|flag| *flag)
            } else {
                flags.iter().rposition(|flag| *flag)
            }
        }
        Some(index) => {
            if forward {
                (index + 1..values.len()).find(|candidate| flags[*candidate])
            } else {
                (0..index).rev().find(|candidate| flags[*candidate])
            }
        }
    };
    let Some(index) = target else {
        return false;
    };
    let next = values[index].clone();
    if state.selected.as_ref() == Some(&next) {
        return false;
    }
    state.selected = Some(next);
    true
}

impl<V: Clone + PartialEq + Send + 'static> StatefulWidget for SegmentedControl<V> {
    type State = SegmentedState<V>;

    fn key(&self) -> &WidgetKey {
        &self.key
    }

    fn initial_state(&self) -> SegmentedState<V> {
        SegmentedState {
            selected: self.initial.clone(),
        }
    }

    fn build(self, ctx: &mut BuildContext) -> View {
        SegmentedControl::build(self, ctx)
    }
}

impl<V: Clone + PartialEq + Send + 'static> Widget for SegmentedControl<V> {
    fn build(self) -> View {
        let mut store = super::state::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        SegmentedControl::build(self, &mut ctx)
    }

    fn build_with_context(self, ctx: &mut BuildContext) -> View {
        SegmentedControl::build(self, ctx)
    }
}
