use super::modifiers::{ViewModifiers, box_modifiers};
use super::state::{BuildContext, StatefulWidget};
use super::{
    AccessibilityRole, Align, Button, Column, Row, SemanticsActions, SemanticsDesc, SizedBox,
    Widget, WidgetKey,
};
use crate::{ButtonId, Color, View};

const PRIMARY: Color = Color(30, 100, 220);
const OUTLINE: Color = Color(120, 120, 120);
const DISABLED: Color = Color(160, 160, 165);

/// State of a `RadioGroup`: at most one selected option.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RadioState {
    selected: Option<String>,
}

impl RadioState {
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }
}

struct RadioOption {
    value: String,
    label: View,
    enabled: bool,
}

/// Mutually exclusive selection group. The selection is a
/// single `Option<String>` in the group state (never
/// several booleans): by construction there cannot be two
/// selected options. Option `ButtonId`s are assigned
/// sequentially from `first_button_id` (the caller reserves
/// that range, as with any other manual id). If the
/// selected option disappears from the list, none is shown
/// selected and the value is kept in the state while the
/// group remains present (documented).
pub struct RadioGroup {
    key: WidgetKey,
    first_button_id: ButtonId,
    options: Vec<RadioOption>,
    initial: Option<String>,
    semantics_label: Option<String>,
    modifiers: ViewModifiers,
}

impl RadioGroup {
    pub fn new(key: WidgetKey, first_button_id: ButtonId) -> Self {
        Self {
            key,
            first_button_id,
            options: Vec::new(),
            initial: None,
            semantics_label: None,
            modifiers: ViewModifiers::default(),
        }
    }

    pub fn option(mut self, value: impl Into<String>, label: impl Widget) -> Self {
        self.options.push(RadioOption {
            value: value.into(),
            label: label.build(),
            enabled: true,
        });
        self
    }

    /// Option shown but disabled (no binding).
    pub fn disabled_option(mut self, value: impl Into<String>, label: impl Widget) -> Self {
        self.options.push(RadioOption {
            value: value.into(),
            label: label.build(),
            enabled: false,
        });
        self
    }

    /// Initial selection by value (first build only).
    pub fn initial(mut self, value: impl Into<String>) -> Self {
        self.initial = Some(value.into());
        self
    }

    /// Accessible name of the whole group ("Shipping").
    pub fn semantics_label(mut self, label: impl Into<String>) -> Self {
        self.semantics_label = Some(label.into());
        self
    }

    box_modifiers!();

    pub fn build(self, ctx: &mut BuildContext) -> View {
        let key = self.key.clone();
        let initial = self.initial.clone();
        let selected = ctx
            .state::<RadioState>(&key, || RadioState { selected: initial })
            .selected
            .clone();

        let mut column = Column::new().spacing(8);
        for (index, option) in self.options.into_iter().enumerate() {
            let is_selected = selected.as_deref() == Some(option.value.as_str());
            let dot_color = if !option.enabled {
                DISABLED
            } else if is_selected {
                PRIMARY
            } else {
                OUTLINE
            };
            let mut indicator = SizedBox::new().size(18, 18).rounded(9).outline(dot_color);
            if is_selected {
                indicator = indicator.child(Align::center(
                    SizedBox::new()
                        .size(9, 9)
                        .rounded(5)
                        .background(if option.enabled { PRIMARY } else { DISABLED }),
                ));
            }
            let row = Row::new()
                .spacing(8)
                .cross_alignment(crate::CrossAxisAlignment::Center)
                .child(indicator)
                .child(option.label)
                .build();
            // Named by its label content.
            let desc = SemanticsDesc::new(AccessibilityRole::Radio)
                .checked(is_selected)
                .enabled(option.enabled);
            if option.enabled {
                let button_id = ButtonId(self.first_button_id.0 + index as u64);
                let value = option.value.clone();
                ctx.bind_button(button_id, key.clone(), move |state: &mut RadioState| {
                    if state.selected.as_deref() == Some(value.as_str()) {
                        false
                    } else {
                        state.selected = Some(value.clone());
                        true
                    }
                });
                column = column.child(
                    Button::new("")
                        .id(button_id)
                        .child(row)
                        .build()
                        .semantics(desc.actions(SemanticsActions::ACTIVATE)),
                );
            } else {
                column = column.child(row.semantics(desc));
            }
        }
        let mut group = SemanticsDesc::new(AccessibilityRole::RadioGroup).widget_key(key);
        if let Some(label) = self.semantics_label {
            group = group.label(label);
        }
        self.modifiers.apply(column.build().semantics(group))
    }
}

impl StatefulWidget for RadioGroup {
    type State = RadioState;

    fn key(&self) -> &WidgetKey {
        &self.key
    }

    fn initial_state(&self) -> RadioState {
        RadioState {
            selected: self.initial.clone(),
        }
    }

    fn build(self, ctx: &mut BuildContext) -> View {
        RadioGroup::build(self, ctx)
    }
}
