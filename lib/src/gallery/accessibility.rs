//! Phase 07G gallery screen: pointer interaction (real
//! hover, enter/leave phases, capture), native cursors,
//! keyboard navigation and scoped shortcuts, automatic
//! control states, tooltips, accessible roles/labels, an
//! inspectable semantics tree, accessible actions (the
//! same controls respond to clicks here; semantics
//! actions themselves are exercised by the test suite
//! through `Runtime::perform_semantics_action`) and
//! reduced motion. Buttons 1400..=1499 belong to here.

use super::GalleryApp;
use super::{responsive_row, section, wrapped_text};
use crate::material::MaterialTheme;
use crate::runtime::{CursorKind, KeyChord, KeyCode, KeyModifiers};
use crate::widgets::{
    AnimatedContainer, AnimationSpec, BuildContext, Button, Checkbox, Column, Container, Focusable,
    LinearProgressIndicator, PointerPhase, RadioGroup, Slider, Switch, Text, TextField, Tooltip,
    Widget, WidgetKey,
};
use crate::{ButtonId, Color, Frame, View};

const DEMO_KEY: &str = "gallery-a11y";

struct A11yDemoState {
    activations: u32,
    shortcuts: u32,
    last_phase: String,
    reduced: bool,
    color_alt: bool,
}

impl A11yDemoState {
    fn new() -> Self {
        Self {
            activations: 0,
            shortcuts: 0,
            last_phase: "—".to_string(),
            reduced: false,
            color_alt: false,
        }
    }
}

/// One-time cache for the semantics-inspector lines (see
/// the inspector block in `build`).
struct InspectorCache {
    lines: Vec<String>,
}

fn demo_key() -> WidgetKey {
    WidgetKey::new(DEMO_KEY, "demo")
}

pub(super) fn build(app: &GalleryApp, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let _ = app;
    ctx.set_theme(theme.clone());
    let key = demo_key();
    ctx.set_cursor(ButtonId(1401), CursorKind::Crosshair);

    let (activations, shortcuts, last_phase, reduced, color_alt) = {
        let state = ctx.state::<A11yDemoState>(&key, A11yDemoState::new);
        (
            state.activations,
            state.shortcuts,
            state.last_phase.clone(),
            state.reduced,
            state.color_alt,
        )
    };

    ctx.bind_button(ButtonId(1400), key.clone(), |state: &mut A11yDemoState| {
        state.activations += 1;
        true
    });
    ctx.bind_button(ButtonId(1406), key.clone(), |state: &mut A11yDemoState| {
        state.reduced = !state.reduced;
        true
    });
    ctx.bind_button(ButtonId(1407), key.clone(), |state: &mut A11yDemoState| {
        state.color_alt = !state.color_alt;
        true
    });
    ctx.bind_pointer(
        ButtonId(1403),
        key.clone(),
        |state: &mut A11yDemoState, sample| {
            let label = match sample.phase {
                PointerPhase::Enter => "enter",
                PointerPhase::Leave => "leave",
                PointerPhase::Down => "down",
                PointerPhase::Move => "move",
                PointerPhase::Up => "up",
                PointerPhase::Cancel => "cancel",
            };
            if state.last_phase == label {
                false
            } else {
                state.last_phase = label.to_string();
                true
            }
        },
    );
    ctx.bind_key(
        KeyChord {
            code: KeyCode::Char('s'),
            modifiers: KeyModifiers {
                control: true,
                ..KeyModifiers::default()
            },
        },
        key.clone(),
        |state: &mut A11yDemoState| {
            state.shortcuts += 1;
            true
        },
    );
    ctx.bind_key(
        KeyChord::character('x'),
        key.clone(),
        |state: &mut A11yDemoState| {
            state.shortcuts += 1;
            true
        },
    );

    let button = |id: u64, label: &str| Button::new(label).id(ButtonId(id)).build();
    let hovered = ctx.is_hovered(ButtonId(1400));
    let pressed = ctx.is_pressed(ButtonId(1400));
    let focused = ctx.is_button_focused(ButtonId(1400));
    let age_ms = ctx.hover_age().as_millis();

    let focus_button = Button::new("Focusable button")
        .id(ButtonId(1400))
        .themed(theme)
        .build_with_context(ctx);
    let tooltip_view = Tooltip::new(ButtonId(1400), "Tooltip after 500 ms of hover")
        .child(focus_button)
        .build(ctx);
    let focusable = Focusable::new(WidgetKey::new(DEMO_KEY, "focus1"))
        .button_id(ButtonId(1400))
        .child(tooltip_view)
        .build(ctx);

    let demo_theme = if reduced {
        let mut themed = theme.clone();
        themed.tokens.motion.reduced_motion = true;
        themed
    } else {
        theme.clone()
    };

    // Semantics inspector: render a small sample subtree
    // into a scratch frame and list the collected nodes.
    // The sample is static, so the scratch render runs once
    // (first build) and the lines are cached in demo state;
    // later builds clone the cached lines instead of
    // re-rendering 360x300 per build.
    let inspector_key = WidgetKey::new(DEMO_KEY, "inspector-cache");
    let cached_inspector = ctx
        .peek_state::<InspectorCache>(&inspector_key)
        .map(|cache| cache.lines.clone());
    let inspector_lines = match cached_inspector {
        Some(lines) => lines,
        None => {
            let sample = Column::new()
                .spacing(6)
                .child(Text::new("Semantics inspector").heading())
                .child(Button::new("Sample button").id(ButtonId(1490)))
                .child_ctx(
                    ctx,
                    Checkbox::new(WidgetKey::new(DEMO_KEY, "sample-check"), ButtonId(1491))
                        .label("Sample checkbox")
                        .initial(true),
                )
                .child(Text::new("Sample plain text"))
                .build();
            let mut frame = Frame::new(360, 300, theme.colors.surface).unwrap();
            frame.render(&sample).unwrap();
            let nodes = frame.semantics_nodes();
            let lines = nodes
                .iter()
                .map(|node| {
                    let parent = node
                        .parent
                        .and_then(|id| nodes.iter().find(|other| other.id == id))
                        .map(|parent| format!(" · in {:?}", parent.role))
                        .unwrap_or_default();
                    format!(
                        "{:?} · {} · actions:{}{parent}{}",
                        node.role,
                        node.label.as_deref().unwrap_or("—"),
                        node.actions.0,
                        if node.merged { " · merged" } else { "" }
                    )
                })
                .collect::<Vec<_>>();
            ctx.state::<InspectorCache>(&inspector_key, || InspectorCache { lines: Vec::new() })
                .lines = lines.clone();
            lines
        }
    };

    Column::new()
        .spacing(16)
        .stretch()
        .child(section(
            theme,
            "Hover, focus, and automatic activation",
            format!(
                "hovered: {hovered} · pressed: {pressed} · focused: {focused} · hover {age_ms} ms · activations: {activations}. Tab/Shift+Tab move focus; Enter/Space activate the focused control."
            ),
            Column::new()
                .spacing(8)
                .child(focusable)
                .child(
                    responsive_row(
                        ctx,
                        vec![
                            Button::new("Crosshair cursor: hover the pointer here")
                                .id(ButtonId(1401))
                                .build_with_context(ctx),
                            button(1407, "Change engine color"),
                        ],
                    ),
                ),
        ))
        .child(section(
            theme,
            "Pointer phases (enter/leave/down/move/up)",
            format!("Last recorded phase: {last_phase}. Only mouse/stylus generate hover; touch never invents hover."),
            Button::new("Pointer zone")
                .id(ButtonId(1403))
                .build(),
        ))
        .child(section(
            theme,
            "Keyboard: slider with arrows and scoped shortcuts",
            format!(
                "Shortcuts run: {shortcuts}. Ctrl+S always; bare x works only when the text field does not have focus (field characters are never intercepted)."
            ),
            Column::new()
                .spacing(8)
                .stretch()
                .child_ctx(
                    ctx,
                    Slider::new(WidgetKey::new(DEMO_KEY, "slider"), ButtonId(1402))
                        .themed()
.range(0.0, 100.0)
                        .initial(50.0)
                        .step(5.0)
                        .semantics_label("Volume"),
                )
                .child(wrapped_text(theme, "With the slider focused: arrows adjust, Home/End go to min/max.")),
        ))
        .child(section(
            theme,
            "Text field (shortcuts do not steal characters)",
            "Type here: bare x must reach the text while this field has focus.",
            Column::new().child_ctx(
                ctx,
                TextField::new(WidgetKey::new(DEMO_KEY, "field"), ButtonId(1410))
                    .initial("Hello")
                    .themed()
                    .semantics_label("Text field"),
            ),
        ))
        .child(section(
            theme,
            "Accessible roles (checkbox and switch)",
            "Both take focus (Tab), activate with Enter/Space, and expose checked on their semantics node.",
            Column::new()
                .spacing(8)
                .child_ctx(
                    ctx,
                    Checkbox::new(WidgetKey::new(DEMO_KEY, "check"), ButtonId(1404))
                        .label("I accept the terms")
                        .themed(),
                )
                .child_ctx(
                    ctx,
                    Switch::new(WidgetKey::new(DEMO_KEY, "switch"), ButtonId(1405))
                        .label("Dark mode")
                        .themed(),
                ),
        ))
        .child(section(
            theme,
            "Groups, names from content, and progress",
            "Options belong to a named group and take their name from their label; progress reports its value and range.",
            Column::new()
                .spacing(8)
                .stretch()
                .child_ctx(
                    ctx,
                    RadioGroup::new(WidgetKey::new(DEMO_KEY, "shipping"), ButtonId(1420))
                        .semantics_label("Shipping")
                        .option("air", Text::new("By air").color(theme.colors.on_surface))
                        .option("sea", Text::new("By sea").color(theme.colors.on_surface))
                        .initial("air"),
                )
                .child(LinearProgressIndicator::new(0.4).semantics_label("Upload")),
        ))
        .child(section(
            theme,
            "Inspectable semantics tree",
            "Nodes collected while composing a sample: role · label · actions mask · parent. Merged text is already spoken by its control.",
            Column::new()
                .spacing(2)
                .children(
                    inspector_lines
                        .into_iter()
                        .map(|line| wrapped_text(theme, line).build())
                        .collect::<Vec<_>>(),
                ),
        ))
        .child(section(
            theme,
            "System text scale",
            format!(
                "Current scale: {:.2}. Text follows the system setting, including explicit sizes; styles can opt out when glyphs must fit a fixed box.",
                ctx.text_scale()
            ),
            Column::new()
                .spacing(8)
                .child(Text::new("Follows the scale").size(18.0).color(theme.colors.on_surface))
                .child(
                    Text::new("Opted out")
                        .style(crate::TextStyle::new(18.0).scales_with_system(false))
                        .color(theme.colors.on_surface),
                ),
        ))
        .child(section(
            theme,
            "Reduced motion",
            format!(
                "Enabled: {reduced}. When enabled, the box below reaches its final color instantly (no decorative transition)."
            ),
            Column::new()
                .spacing(8)
                .child(button(1406, "Toggle reduced motion"))
                .child_ctx(
                    ctx,
                    AnimatedContainer::new(WidgetKey::new(DEMO_KEY, "motion-box"))
                        .spec(AnimationSpec::medium(&demo_theme))
                        .background(if color_alt {
                            Color(230, 90, 70)
                        } else {
                            Color(70, 130, 230)
                        })
                        .padding(12)
                        .rounded(10)
                        .child(wrapped_text(theme, "Animated box (or instant)")),
                ),
        ))
        .child(
            Container::new()
                .child(wrapped_text(
                    theme,
                    "Cursors come from the system (never drawn): desktops apply them natively; on Android only mouse/stylus have a cursor.",
                ))
                .padding(8)
                .build(),
        )
        .build()
}
