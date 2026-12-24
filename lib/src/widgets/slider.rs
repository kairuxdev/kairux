use super::modifiers::{ViewModifiers, box_modifiers};
use super::state::{BuildContext, PointerPhase, PointerSample, StatefulWidget};
use super::{Column, Expanded, Row, SizedBox, Text, Widget, WidgetKey};
use crate::{ButtonId, Color, View};

const PRIMARY: Color = Color(30, 100, 220);
const TRACK: Color = Color(200, 200, 205);
const DISABLED: Color = Color(170, 170, 175);
const INK: Color = Color(40, 40, 40);

/// Colors of the parts of a slider.
struct Palette {
    fill: Color,
    track: Color,
    value: Color,
    focus: Color,
}

impl Palette {
    /// Without a theme, the legacy fixed colors.
    fn resolve(theme: Option<&crate::MaterialTheme>, enabled: bool) -> Self {
        let (fill, track, value, focus) = match (theme.map(|theme| &theme.colors), enabled) {
            (None, true) => (PRIMARY, TRACK, INK, PRIMARY),
            (None, false) => (DISABLED, Color(215, 215, 220), DISABLED, PRIMARY),
            (Some(colors), true) => (
                colors.primary,
                colors.primary_container,
                colors.on_surface,
                colors.primary,
            ),
            (Some(colors), false) => (
                colors.on_surface_variant,
                colors.primary_container,
                colors.on_surface_variant,
                colors.primary,
            ),
        };
        Self {
            fill,
            track,
            value,
            focus,
        }
    }
}

/// Local state of a `Slider`.
#[derive(Debug, Clone, Copy)]
pub struct SliderState {
    value: f32,
    /// Committed value captured at the provisional `Down`
    /// (M05.4 §6): a `Cancel` delivered when the arena takes the
    /// gesture away (scroll claim, wheel takeover) restores it, so
    /// a press that never owned the interaction leaves the value
    /// untouched. Cleared on `Up` (commit point).
    pre_press_value: Option<f32>,
}

impl SliderState {
    pub fn value(&self) -> f32 {
        self.value
    }
}

/// Normalizes and snaps a value to the range (with
/// optional snapping). `NaN`/−∞ ⇒ minimum; `+∞` ⇒ maximum;
/// everything else is clamped.
fn normalize(value: f32, min: f32, max: f32, step: Option<f32>) -> f32 {
    if max <= min {
        return min;
    }
    let mut value = if value.is_nan() || value == f32::NEG_INFINITY {
        min
    } else if value == f32::INFINITY {
        max
    } else {
        value.clamp(min, max)
    };
    if let Some(step) = step
        && step > 0.0
        && step.is_finite()
    {
        value = ((value - min) / step).round() * step + min;
        value = value.clamp(min, max);
    }
    value
}

fn value_at(sample: &PointerSample, min: f32, max: f32, step: Option<f32>) -> f32 {
    let (rect_x, _rect_y, rect_w, _rect_h) = sample.rect;
    if rect_w == 0 || max <= min {
        return min;
    }
    let rel = sample.x.saturating_sub(rect_x);
    let fraction = if rel >= rect_w {
        1.0
    } else {
        rel as f32 / rect_w as f32
    };
    normalize(min + fraction * (max - min), min, max, step)
}

/// Determinate slider control with pointer capture
/// (`PointerPhase::Down/Move/Up` from the `Runtime`): tap
/// to jump to the value, drag to traverse (clamped outside
/// the rect), release outside also counts. Without capture
/// there is no binding and dragging neither scrolls nor
/// activates buttons: the host translates movements to
/// `PointerMove` only while the `Runtime` reports active
/// capture.
pub struct Slider {
    key: WidgetKey,
    button_id: ButtonId,
    min: f32,
    max: f32,
    step: Option<f32>,
    initial: f32,
    enabled: bool,
    label: Option<View>,
    semantics_label: Option<String>,
    themed: bool,
    theme_override: Option<crate::MaterialTheme>,
    modifiers: ViewModifiers,
}

impl Slider {
    pub fn new(key: WidgetKey, button_id: ButtonId) -> Self {
        Self {
            key,
            button_id,
            min: 0.0,
            max: 1.0,
            step: None,
            initial: 0.0,
            enabled: true,
            label: None,
            semantics_label: None,
            themed: false,
            theme_override: None,
            modifiers: ViewModifiers::default(),
        }
    }

    /// Range `[min, max]` (finite; if `max <= min`, everything is `min`).
    pub fn range(mut self, min: f32, max: f32) -> Self {
        self.min = if min.is_finite() { min } else { 0.0 };
        self.max = if max.is_finite() && max > self.min {
            max
        } else {
            self.min
        };
        self
    }

    /// Snapping increment (ignored unless finite and positive).
    pub fn step(mut self, step: f32) -> Self {
        self.step = if step.is_finite() && step > 0.0 {
            Some(step)
        } else {
            None
        };
        self
    }

    pub fn initial(mut self, value: f32) -> Self {
        self.initial = value;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Accessible label text (Phase 07G semantics).
    pub fn semantics_label(mut self, label: impl Into<String>) -> Self {
        self.semantics_label = Some(label.into());
        self
    }

    pub fn label(mut self, label: impl Widget) -> Self {
        self.label = Some(label.build());
        self
    }

    /// Resolves the colors from the theme in scope in the
    /// `BuildContext`. Without it, legacy fixed colors are
    /// kept.
    pub fn themed(mut self) -> Self {
        self.themed = true;
        self
    }

    /// Explicit theme override: wins over the theme in scope.
    pub fn themed_with(mut self, theme: &crate::MaterialTheme) -> Self {
        self.theme_override = Some(theme.clone());
        self
    }

    box_modifiers!();

    pub fn build(self, ctx: &mut BuildContext) -> View {
        let key = self.key.clone();
        let (min, max, step) = (self.min, self.max, self.step);
        let initial = normalize(self.initial, min, max, step);
        let value = ctx
            .state::<SliderState>(&key, || SliderState {
                value: initial,
                pre_press_value: None,
            })
            .value;
        if self.enabled {
            ctx.bind_pointer(
                self.button_id,
                key.clone(),
                move |state: &mut SliderState, sample| {
                    // M05.4 §6: `Down` is provisional delivery — it
                    // records the pre-press value but commits
                    // nothing, so a press that the arena awards to
                    // scroll cannot jump the thumb. `Move` commits
                    // (provisional moves stay within slop; claimed
                    // drags commit fully), `Up` commits and clears
                    // the restore point, and arena-loss `Cancel`
                    // restores the pre-press value.
                    match sample.phase {
                        PointerPhase::Down => {
                            state.pre_press_value = Some(state.value);
                            false
                        }
                        PointerPhase::Move | PointerPhase::Up => {
                            if sample.phase == PointerPhase::Up {
                                state.pre_press_value = None;
                            }
                            let next = value_at(sample, min, max, step);
                            if next != state.value {
                                state.value = next;
                                return true;
                            }
                            false
                        }
                        PointerPhase::Cancel => match state.pre_press_value.take() {
                            Some(previous) if state.value != previous => {
                                state.value = previous;
                                true
                            }
                            _ => false,
                        },
                        PointerPhase::Enter | PointerPhase::Leave => false,
                    }
                },
            );
        }

        // Focus destination WITHOUT button association
        // (Phase 07G): Tab traversal and arrow keys reach
        // the slider, but pressing/dragging it must not
        // steal logical focus (capture stays independent
        // of focus, historical policy).
        ctx.register_focus(&key, self.enabled, None);
        ctx.set_cursor(
            self.button_id,
            if self.enabled {
                crate::runtime::CursorKind::Grab
            } else {
                crate::runtime::CursorKind::NotAllowed
            },
        );
        if self.enabled {
            let arrow_step = step.unwrap_or(((max - min) / 100.0).max(0.0));
            let make_dec = move || {
                move |state: &mut SliderState| {
                    let next = normalize(state.value - arrow_step, min, max, step);
                    if next != state.value {
                        state.value = next;
                        true
                    } else {
                        false
                    }
                }
            };
            let make_inc = move || {
                move |state: &mut SliderState| {
                    let next = normalize(state.value + arrow_step, min, max, step);
                    if next != state.value {
                        state.value = next;
                        true
                    } else {
                        false
                    }
                }
            };
            use crate::runtime::{KeyChord, KeyCode};
            ctx.bind_focused_key(KeyChord::new(KeyCode::ArrowLeft), key.clone(), make_dec());
            ctx.bind_focused_key(KeyChord::new(KeyCode::ArrowDown), key.clone(), make_dec());
            ctx.bind_focused_key(KeyChord::new(KeyCode::ArrowRight), key.clone(), make_inc());
            ctx.bind_focused_key(KeyChord::new(KeyCode::ArrowUp), key.clone(), make_inc());
            ctx.bind_focused_key(
                KeyChord::new(KeyCode::Home),
                key.clone(),
                move |state: &mut SliderState| {
                    let next = normalize(min, min, max, step);
                    if next != state.value {
                        state.value = next;
                        true
                    } else {
                        false
                    }
                },
            );
            ctx.bind_focused_key(
                KeyChord::new(KeyCode::End),
                key.clone(),
                move |state: &mut SliderState| {
                    let next = normalize(max, min, max, step);
                    if next != state.value {
                        state.value = next;
                        true
                    } else {
                        false
                    }
                },
            );
            ctx.register_value_action(key.clone(), move |state: &mut SliderState, call| {
                use crate::widgets::{SemanticsActionCall, SemanticsValue};
                let next = match call {
                    SemanticsActionCall::Increment => {
                        normalize(state.value + arrow_step, min, max, step)
                    }
                    SemanticsActionCall::Decrement => {
                        normalize(state.value - arrow_step, min, max, step)
                    }
                    SemanticsActionCall::SetValue(SemanticsValue::Number(v)) => {
                        normalize(v as f32, min, max, step)
                    }
                    SemanticsActionCall::SetValue(_) => return false,
                };
                if next != state.value {
                    state.value = next;
                    true
                } else {
                    false
                }
            });
        }

        let theme = match self.theme_override {
            Some(theme) => Some(theme),
            None => self.themed.then(|| ctx.theme().clone()),
        };
        let palette = Palette::resolve(theme.as_ref(), self.enabled);
        let fraction = if max > min {
            ((value - min) / (max - min)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let fill_weight = (fraction * 1000.0).round() as u32;
        let track = Row::new()
            .spacing(2)
            .cross_alignment(crate::CrossAxisAlignment::Center)
            .child(
                Expanded::new(
                    SizedBox::new()
                        .height(4)
                        .rounded(2)
                        .background(palette.fill),
                )
                .flex(fill_weight),
            )
            .child(
                SizedBox::new()
                    .size(16, 16)
                    .rounded(8)
                    .background(palette.fill),
            )
            .child(
                Expanded::new(
                    SizedBox::new()
                        .height(4)
                        .rounded(2)
                        .background(palette.track),
                )
                .flex(1000 - fill_weight),
            )
            .build();
        // The capture area is the stretched `Container` with
        // the button field set: `Button` does not stretch its
        // internal column and the track would stay at its
        // natural width.
        let track_button = if self.enabled {
            let mut view = super::container(track);
            view.button = Some(self.button_id);
            view
        } else {
            track
        };
        let mut value_text = Text::new(format!("{value:.2}"))
            .color(palette.value)
            .build();
        // The slider node already carries the value.
        value_text.semantics = None;
        let row = Row::new()
            .spacing(8)
            .cross_alignment(crate::CrossAxisAlignment::Center)
            .child(Expanded::new(track_button))
            .child(value_text);
        let row = row.build();

        let mut column = Column::new().spacing(4).stretch();
        if let Some(label) = self.label {
            column = column.child(label);
        }
        column = column.child(row);
        let mut desc =
            crate::widgets::SemanticsDesc::new(crate::widgets::AccessibilityRole::Slider)
                .value(crate::widgets::SemanticsValue::Number(f64::from(value)))
                .range(f64::from(min), f64::from(max))
                .enabled(self.enabled)
                .widget_key(key.clone())
                .actions(if self.enabled {
                    crate::widgets::SemanticsActions::SET_VALUE
                        .union(crate::widgets::SemanticsActions::INCREMENT)
                        .union(crate::widgets::SemanticsActions::DECREMENT)
                        .union(crate::widgets::SemanticsActions::FOCUS)
                } else {
                    crate::widgets::SemanticsActions::none()
                });
        if let Some(label) = &self.semantics_label {
            desc = desc.label(label.clone());
        }
        let mut view = column.build().semantics(desc);
        if self.enabled && ctx.is_focused(&key) {
            view = view.outline(palette.focus);
        }
        self.modifiers.apply(view)
    }
}

impl StatefulWidget for Slider {
    type State = SliderState;

    fn key(&self) -> &WidgetKey {
        &self.key
    }

    fn initial_state(&self) -> SliderState {
        SliderState {
            value: normalize(self.initial, self.min, self.max, self.step),
            pre_press_value: None,
        }
    }

    fn build(self, ctx: &mut BuildContext) -> View {
        Slider::build(self, ctx)
    }
}
