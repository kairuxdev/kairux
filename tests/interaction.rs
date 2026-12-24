//! Phase 07G interaction: real pointer hover with
//! enter/leave phases, capture, automatic control
//! states, native cursor resolution, keyboard focus
//! traversal/activation, scoped shortcuts (modal depth +
//! text-field guard), slider arrow keys, disabled-control
//! rules, and the dispatcher pending-rebuild regression.

#[path = "common/mod.rs"]
mod common;

use common::find_button_point as find_button;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use kairux::app::{AppConfig, Application};
use kairux::material::MaterialTheme;
use kairux::runtime::{
    CursorKind, Event, KeyChord, KeyCode, KeyModifiers, PointerButton, PointerDevice, Runtime,
};
use kairux::widgets::{
    BuildContext, Button, Card, Column, Focusable, PointerPhase, Slider, SliderState, Text,
    TextField, TextFieldState, WidgetKey,
};
use kairux::{ButtonId, View};

fn config() -> AppConfig {
    "width = 480\nheight = 640\ntheme = light\nfont = roboto\nbackend = cpu"
        .parse()
        .unwrap()
}

fn key(name: &str) -> WidgetKey {
    WidgetKey::new("test-interaction", name)
}

fn ctrl(ch: char) -> KeyChord {
    KeyChord {
        code: KeyCode::Char(ch),
        modifiers: KeyModifiers {
            control: true,
            ..KeyModifiers::default()
        },
    }
}

struct HoverApp {
    phases: Arc<Mutex<Vec<String>>>,
    clicks: Arc<AtomicUsize>,
    snapshot: Arc<Mutex<(bool, bool, bool)>>,
}

#[allow(dead_code)] // state-claim shape only
struct HoverState {
    pad: u8,
}

impl Application for HoverApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ctx.set_theme(theme.clone());
        let a11y_key = key("hover-state");
        let _ = ctx.state::<HoverState>(&a11y_key, || HoverState { pad: 0 });
        let phases = self.phases.clone();
        ctx.bind_pointer(
            ButtonId(10),
            a11y_key.clone(),
            move |_state: &mut HoverState, sample| {
                let label = match sample.phase {
                    PointerPhase::Enter => "enter",
                    PointerPhase::Leave => "leave",
                    PointerPhase::Down => "down",
                    PointerPhase::Move => "move",
                    PointerPhase::Up => "up",
                    PointerPhase::Cancel => "cancel",
                };
                phases.lock().unwrap().push(label.to_string());
                true
            },
        );
        let clicks = self.clicks.clone();
        ctx.bind_button(ButtonId(11), a11y_key, move |_state: &mut HoverState| {
            clicks.fetch_add(1, Ordering::SeqCst);
            true
        });
        *self.snapshot.lock().unwrap() = (
            ctx.is_hovered(ButtonId(10)),
            ctx.is_hovered(ButtonId(11)),
            ctx.is_pressed(ButtonId(10)),
        );
        ctx.set_cursor(ButtonId(10), CursorKind::Crosshair);
        Column::new()
            .spacing(8)
            .child(
                Button::new("Pad A")
                    .id(ButtonId(10))
                    .variant_with_theme(theme, kairux::widgets::ComponentVariant::Secondary)
                    .build_with_context(ctx),
            )
            .child(
                Button::new("Pad B")
                    .id(ButtonId(11))
                    .variant_with_theme(theme, kairux::widgets::ComponentVariant::Secondary)
                    .build_with_context(ctx),
            )
            .child(Text::new("hover demo").color(theme.colors.on_surface))
            .build()
    }
}

#[allow(clippy::type_complexity)] // test harness bundle
fn hover_runtime() -> (
    Runtime<HoverApp>,
    Arc<Mutex<Vec<String>>>,
    Arc<AtomicUsize>,
    Arc<Mutex<(bool, bool, bool)>>,
) {
    let phases = Arc::new(Mutex::new(Vec::new()));
    let clicks = Arc::new(AtomicUsize::new(0));
    let snapshot = Arc::new(Mutex::new((false, false, false)));
    let app = HoverApp {
        phases: phases.clone(),
        clicks: clicks.clone(),
        snapshot: snapshot.clone(),
    };
    (
        Runtime::new(config(), app).unwrap(),
        phases,
        clicks,
        snapshot,
    )
}

#[test]
fn hover_enter_leave_and_steady_move_does_not_invalidate() {
    let (mut runtime, phases, _clicks, snapshot) = hover_runtime();
    let (ax, ay) = find_button(&mut runtime, ButtonId(10));
    let (bx, by) = find_button(&mut runtime, ButtonId(11));
    phases.lock().unwrap().clear();

    // Enter A: rebuild happens exactly on the change.
    let outcome = runtime
        .dispatch(Event::Hover {
            x: ax,
            y: ay,
            device: PointerDevice::Mouse,
            pointer: kairux::runtime::PointerId::PRIMARY,
            time_us: 0,
        })
        .unwrap();
    assert!(outcome.render_needed && outcome.rebuilt, "enter rebuilds");
    assert_eq!(runtime.hovered_button(), Some(ButtonId(10)));
    assert_eq!(*snapshot.lock().unwrap(), (true, false, false));
    assert_eq!(*phases.lock().unwrap(), vec!["enter".to_string()]);

    // Steady movement inside A: no invalidation at all.
    let outcome = runtime
        .dispatch(Event::Hover {
            x: ax + 3,
            y: ay,
            device: PointerDevice::Mouse,
            pointer: kairux::runtime::PointerId::PRIMARY,
            time_us: 0,
        })
        .unwrap();
    assert_eq!(outcome, Default::default(), "steady hover is free");
    assert_eq!(phases.lock().unwrap().len(), 1);

    // Touch never creates artificial hover.
    let outcome = runtime
        .dispatch(Event::Hover {
            x: bx,
            y: by,
            device: PointerDevice::Touch,
            pointer: kairux::runtime::PointerId::PRIMARY,
            time_us: 0,
        })
        .unwrap();
    assert_eq!(outcome, Default::default());
    assert_eq!(runtime.hovered_button(), Some(ButtonId(10)));

    // Move to B: leave A fires (B has no pointer handler).
    let outcome = runtime
        .dispatch(Event::Hover {
            x: bx,
            y: by,
            device: PointerDevice::Mouse,
            pointer: kairux::runtime::PointerId::PRIMARY,
            time_us: 0,
        })
        .unwrap();
    assert!(outcome.render_needed);
    assert_eq!(runtime.hovered_button(), Some(ButtonId(11)));
    assert_eq!(*snapshot.lock().unwrap(), (false, true, false));
    assert_eq!(
        *phases.lock().unwrap(),
        vec!["enter".to_string(), "leave".to_string()]
    );

    // Leaving the window clears hover.
    runtime
        .dispatch(Event::PointerLeave {
            device: PointerDevice::Mouse,
            pointer: kairux::runtime::PointerId::PRIMARY,
            time_us: 0,
        })
        .unwrap();
    assert_eq!(runtime.hovered_button(), None);
    assert_eq!(*snapshot.lock().unwrap(), (false, false, false));
}

#[test]
fn cursor_resolution_follows_registration_and_press() {
    let (mut runtime, _phases, _clicks, _snapshot) = hover_runtime();
    let (ax, ay) = find_button(&mut runtime, ButtonId(10));
    assert_eq!(runtime.current_cursor(), CursorKind::Default);
    runtime
        .dispatch(Event::Hover {
            x: ax,
            y: ay,
            device: PointerDevice::Mouse,
            pointer: kairux::runtime::PointerId::PRIMARY,
            time_us: 0,
        })
        .unwrap();
    assert_eq!(runtime.current_cursor(), CursorKind::Crosshair);
    runtime
        .dispatch(Event::PointerLeave {
            device: PointerDevice::Mouse,
            pointer: kairux::runtime::PointerId::PRIMARY,
            time_us: 0,
        })
        .unwrap();
    assert_eq!(runtime.current_cursor(), CursorKind::Default);
}

struct SliderApp {
    captured: Arc<Mutex<Option<f32>>>,
}

impl Application for SliderApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ctx.set_theme(theme.clone());
        let slider_key = key("slider");
        let view = Slider::new(slider_key.clone(), ButtonId(20))
            .range(0.0, 100.0)
            .initial(50.0)
            .step(5.0)
            .build(ctx);
        if let Some(state) = ctx.peek_state::<SliderState>(&slider_key) {
            *self.captured.lock().unwrap() = Some(state.value());
        }
        Column::new()
            .spacing(8)
            .child(Text::new("slider").color(theme.colors.on_surface))
            .child(view)
            .build()
    }
}

impl SliderApp {
    fn value(&self) -> f32 {
        self.captured.lock().unwrap().unwrap_or(f32::NAN)
    }
}

#[test]
fn slider_pointer_capture_and_arrow_keys() {
    let captured = Arc::new(Mutex::new(None));
    let mut runtime = Runtime::new(
        config(),
        SliderApp {
            captured: captured.clone(),
        },
    )
    .unwrap();
    let (sx, sy) = find_button(&mut runtime, ButtonId(20));
    // Press near the left of the track, drag right: capture
    // keeps delivering moves to the slider.
    runtime.pointer_down(sx, sy);
    assert!(runtime.pointer_capture_active());
    runtime
        .dispatch(Event::PointerMove {
            button: PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x: sx + 200,
            y: sy,
        })
        .unwrap();
    runtime.pointer_up(sx + 200, sy);
    let after_drag = {
        let app = runtime.application();
        app.value()
    };
    assert!(after_drag > 50.0, "drag moved the value: {after_drag}");

    // Keyboard: focus the slider, arrows adjust by step.
    runtime
        .dispatch(Event::Key {
            chord: KeyChord::new(KeyCode::Tab),
        })
        .unwrap();
    runtime
        .dispatch(Event::Key {
            chord: KeyChord::new(KeyCode::ArrowLeft),
        })
        .unwrap();
    let after_left = runtime.application().value();
    assert!(after_left < after_drag, "left arrow decrements");
    runtime
        .dispatch(Event::Key {
            chord: KeyChord::new(KeyCode::Home),
        })
        .unwrap();
    assert_eq!(runtime.application().value(), 0.0);
    runtime
        .dispatch(Event::Key {
            chord: KeyChord::new(KeyCode::End),
        })
        .unwrap();
    assert_eq!(runtime.application().value(), 100.0);
}

/// Phase M01 contract: stateful widgets compose inside
/// plain containers through `child_ctx` (no manual
/// pre-building), mixed freely with pure children, and
/// keep identity/state across rebuilds.
struct CtxComposeApp;

impl Application for CtxComposeApp {
    fn build(&self, _theme: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ctx.set_theme(theme.clone());
        Column::new()
            .spacing(8)
            .child(Text::new("level").color(theme.colors.on_surface))
            .child_ctx(
                ctx,
                Slider::new(key("ctx-slider"), ButtonId(20))
                    .range(0.0, 100.0)
                    .initial(40.0),
            )
            .child(Card::new().child_ctx(
                ctx,
                TextField::new(key("ctx-field"), ButtonId(21)).initial("hola"),
            ))
            .build()
    }
}

#[test]
fn stateful_widgets_compose_via_child_ctx_and_keep_state() {
    let mut runtime = Runtime::new(config(), CtxComposeApp).unwrap();
    let (sx, sy) = find_button(&mut runtime, ButtonId(20));
    runtime.pointer_down(sx, sy);
    runtime
        .dispatch(Event::PointerMove {
            button: PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x: sx + 200,
            y: sy,
        })
        .unwrap();
    runtime.pointer_up(sx + 200, sy);
    runtime.render().unwrap();

    let slider_value = |runtime: &Runtime<CtxComposeApp>| {
        runtime
            .semantics_tree()
            .iter()
            .find(|n| n.role == kairux::AccessibilityRole::Slider)
            .and_then(|n| match &n.value {
                Some(kairux::SemanticsValue::Number(v)) => Some(*v),
                _ => None,
            })
    };
    let after_drag = slider_value(&runtime).expect("slider semantics value");
    assert!(after_drag > 40.0, "drag moved the slider: {after_drag}");

    // Identity: a rebuild keeps the claimed slider state
    // (same key), and the nested text field kept its text.
    runtime.rebuild().unwrap();
    runtime.render().unwrap();
    assert_eq!(slider_value(&runtime), Some(after_drag));
    let field_text = runtime
        .semantics_tree()
        .iter()
        .find(|n| n.role == kairux::AccessibilityRole::TextField)
        .and_then(|n| match &n.value {
            Some(kairux::SemanticsValue::Text(t)) => Some(t.clone()),
            _ => None,
        });
    assert_eq!(field_text.as_deref(), Some("hola"));
}

struct DupKeyApp;

impl Application for DupKeyApp {
    fn build(&self, _theme: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ctx.set_theme(theme.clone());
        let dup = || Slider::new(key("dup"), ButtonId(30)).range(0.0, 1.0);
        Column::new()
            .child_ctx(ctx, dup())
            .child_ctx(ctx, dup())
            .build()
    }
}

#[test]
fn duplicate_key_via_child_ctx_is_rejected() {
    // Identity contract (UI-05): two stateful widgets with
    // the same explicit key in one build is a build error,
    // never a silent merge.
    assert!(Runtime::new(config(), DupKeyApp).is_err());
}

struct KeyboardApp {
    activations: Arc<AtomicUsize>,
    shortcuts: Arc<AtomicUsize>,
    captured_text: Arc<Mutex<String>>,
}

#[allow(dead_code)]
struct KeyboardState {
    pad: u8,
}

impl Application for KeyboardApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ctx.set_theme(theme.clone());
        let state_key = key("keyboard-state");
        let _ = ctx.state::<KeyboardState>(&state_key, || KeyboardState { pad: 0 });
        let activations = self.activations.clone();
        ctx.bind_button(
            ButtonId(30),
            state_key.clone(),
            move |_: &mut KeyboardState| {
                activations.fetch_add(1, Ordering::SeqCst);
                true
            },
        );
        let shortcuts = self.shortcuts.clone();
        ctx.bind_key(
            ctrl('s'),
            state_key.clone(),
            move |_: &mut KeyboardState| {
                shortcuts.fetch_add(1, Ordering::SeqCst);
                true
            },
        );
        let plain_shortcuts = self.shortcuts.clone();
        ctx.bind_key(
            KeyChord::character('x'),
            state_key.clone(),
            move |_: &mut KeyboardState| {
                plain_shortcuts.fetch_add(100, Ordering::SeqCst);
                true
            },
        );
        let button = Focusable::new(key("focus-btn"))
            .button_id(ButtonId(30))
            .child(
                Button::new("Activate me")
                    .id(ButtonId(30))
                    .build_with_context(ctx),
            )
            .build(ctx);
        let field_key = key("field");
        let captured = self.captured_text.clone();
        let field = TextField::new(field_key.clone(), ButtonId(31))
            .initial("hi")
            .build(ctx);
        if let Some(state) = ctx.peek_state::<TextFieldState>(&field_key) {
            *captured.lock().unwrap() = state.controller().text().to_string();
        }
        Column::new()
            .spacing(8)
            .child(Text::new("keyboard").color(theme.colors.on_surface))
            .child(button)
            .child(field)
            .build()
    }
}

#[test]
fn keyboard_activation_shortcuts_and_text_precedence() {
    let activations = Arc::new(AtomicUsize::new(0));
    let shortcuts = Arc::new(AtomicUsize::new(0));
    let captured_text = Arc::new(Mutex::new(String::new()));
    let mut runtime = Runtime::new(
        config(),
        KeyboardApp {
            activations: activations.clone(),
            shortcuts: shortcuts.clone(),
            captured_text: captured_text.clone(),
        },
    )
    .unwrap();

    // Tab focuses the button destination first (registration
    // order: focusable button, then the text field).
    runtime
        .dispatch(Event::Key {
            chord: KeyChord::new(KeyCode::Tab),
        })
        .unwrap();
    assert_eq!(runtime.focused_widget(), Some(&key("focus-btn")));
    runtime
        .dispatch(Event::Key {
            chord: KeyChord::new(KeyCode::Enter),
        })
        .unwrap();
    assert_eq!(activations.load(Ordering::SeqCst), 1, "Enter activates");
    runtime
        .dispatch(Event::Key {
            chord: KeyChord::new(KeyCode::Space),
        })
        .unwrap();
    assert_eq!(activations.load(Ordering::SeqCst), 2, "Space activates");

    // Plain-char shortcut fires while no text field is focused.
    runtime
        .dispatch(Event::Key {
            chord: KeyChord::character('x'),
        })
        .unwrap();
    assert_eq!(shortcuts.load(Ordering::SeqCst), 100);

    // Focus the text field: plain x must type, Ctrl+S still
    // reaches the shortcut, Enter is text editing (newline
    // command ignored by the single-line policy, no insert).
    runtime
        .dispatch(Event::FocusRequested { key: key("field") })
        .unwrap();
    runtime
        .dispatch(Event::Key {
            chord: KeyChord::character('x'),
        })
        .unwrap();
    assert_eq!(shortcuts.load(Ordering::SeqCst), 100, "no shortcut theft");
    assert!(
        captured_text.lock().unwrap().contains('x'),
        "x reached the text: {:?}",
        captured_text.lock().unwrap()
    );
    runtime.dispatch(Event::Key { chord: ctrl('s') }).unwrap();
    assert_eq!(
        shortcuts.load(Ordering::SeqCst),
        101,
        "Ctrl+S scoped shortcut"
    );

    // Tab moves on (field is last; next wraps nowhere and
    // stays), Shift+Tab goes back to the button.
    runtime
        .dispatch(Event::Key {
            chord: KeyChord {
                code: KeyCode::Tab,
                modifiers: KeyModifiers {
                    shift: true,
                    ..KeyModifiers::default()
                },
            },
        })
        .unwrap();
    assert_eq!(runtime.focused_widget(), Some(&key("focus-btn")));
}

struct ScopeApp {
    show_overlay: bool,
    outer: Arc<AtomicUsize>,
    inner: Arc<AtomicUsize>,
}

#[allow(dead_code)]
struct ScopeState {
    pad: u8,
}

impl Application for ScopeApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ctx.set_theme(theme.clone());
        let state_key = key("scope-state");
        let _ = ctx.state::<ScopeState>(&state_key, || ScopeState { pad: 0 });
        let outer = self.outer.clone();
        ctx.bind_key(ctrl('k'), state_key.clone(), move |_: &mut ScopeState| {
            outer.fetch_add(1, Ordering::SeqCst);
            true
        });
        let mut column = Column::new()
            .spacing(8)
            .child(Text::new("base").color(theme.colors.on_surface))
            .child(Button::new("Toggle overlay").id(ButtonId(40)));
        if self.show_overlay {
            let inner = self.inner.clone();
            let inner_key = key("scope-inner");
            let _ = ctx.state::<ScopeState>(&inner_key, || ScopeState { pad: 0 });
            ctx.with_overlay_scope(|ctx| {
                ctx.bind_key(ctrl('k'), inner_key.clone(), move |_: &mut ScopeState| {
                    inner.fetch_add(1, Ordering::SeqCst);
                    true
                });
                Focusable::new(key("scope-focus"))
                    .child(Button::new("Inside").id(ButtonId(41)))
                    .build(ctx)
            });
            column = column.child(Text::new("overlay open").color(theme.colors.on_surface));
        }
        column.build()
    }

    fn on_click(&mut self, id: ButtonId) {
        if id == ButtonId(40) {
            self.show_overlay = !self.show_overlay;
        }
    }
}

#[test]
fn shortcuts_respect_modal_overlay_scope() {
    let outer = Arc::new(AtomicUsize::new(0));
    let inner = Arc::new(AtomicUsize::new(0));
    let mut runtime = Runtime::new(
        config(),
        ScopeApp {
            show_overlay: false,
            outer: outer.clone(),
            inner: inner.clone(),
        },
    )
    .unwrap();
    let press_k = |runtime: &mut Runtime<ScopeApp>| {
        runtime.dispatch(Event::Key { chord: ctrl('k') }).unwrap();
    };
    press_k(&mut runtime);
    assert_eq!(outer.load(Ordering::SeqCst), 1);

    let (tx, ty) = find_button(&mut runtime, ButtonId(40));
    runtime.pointer_down(tx, ty);
    runtime.pointer_up(tx, ty);
    runtime.render().unwrap();
    assert!(runtime.application().show_overlay);

    press_k(&mut runtime);
    assert_eq!(inner.load(Ordering::SeqCst), 1, "deepest scope wins");
    assert_eq!(outer.load(Ordering::SeqCst), 1, "base shortcut trapped out");

    let (tx, ty) = find_button(&mut runtime, ButtonId(40));
    runtime.pointer_down(tx, ty);
    runtime.pointer_up(tx, ty);
    runtime.render().unwrap();
    press_k(&mut runtime);
    assert_eq!(outer.load(Ordering::SeqCst), 2);
}

#[test]
fn disabled_controls_are_skipped_by_traversal_and_activation() {
    struct DisabledApp;
    impl Application for DisabledApp {
        fn build(&self, theme: &MaterialTheme) -> View {
            let mut store = kairux::widgets::StateStore::default();
            let mut ctx = BuildContext::new(&mut store);
            self.build_with_context(theme, &mut ctx)
        }
        fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
            Column::new()
                .spacing(8)
                .child(
                    Focusable::new(key("disabled-focus"))
                        .enabled(false)
                        .child(Button::new("Off").id(ButtonId(50)).enabled(false).build())
                        .build(ctx),
                )
                .child(
                    Focusable::new(key("enabled-focus"))
                        .button_id(ButtonId(51))
                        .child(Button::new("On").id(ButtonId(51)).build())
                        .build(ctx),
                )
                .child(Text::new("x").color(theme.colors.on_surface))
                .build()
        }
    }
    let mut runtime = Runtime::new(config(), DisabledApp).unwrap();
    runtime
        .dispatch(Event::Key {
            chord: KeyChord::new(KeyCode::Tab),
        })
        .unwrap();
    assert_eq!(
        runtime.focused_widget(),
        Some(&key("enabled-focus")),
        "disabled destination skipped"
    );
    // Direct focus requests to the disabled destination
    // are rejected with an error (existing FocusManager
    // contract) and leave focus untouched.
    let result = runtime.dispatch(Event::FocusRequested {
        key: key("disabled-focus"),
    });
    assert!(result.is_err(), "disabled destination refuses focus");
    assert_eq!(runtime.focused_widget(), Some(&key("enabled-focus")));
}

#[test]
fn dispatch_click_satisfies_pending_rebuild_regression() {
    // The 07E regression: an immediate rebuild after a click
    // must downgrade a pending Rebuild to Paint so flush
    // does not rebuild a second time.
    struct Counter {
        count: u32,
        builds: std::cell::Cell<usize>,
    }
    impl Application for Counter {
        fn build(&self, theme: &MaterialTheme) -> View {
            self.builds.set(self.builds.get() + 1);
            Column::new()
                .spacing(8)
                .child(Text::new(format!("n={}", self.count)).color(theme.colors.on_surface))
                .child(Button::new("inc").id(ButtonId(60)))
                .build()
        }
        fn on_click(&mut self, id: ButtonId) {
            if id == ButtonId(60) {
                self.count += 1;
            }
        }
    }
    let mut runtime = Runtime::new(
        config(),
        Counter {
            count: 0,
            builds: std::cell::Cell::new(0),
        },
    )
    .unwrap();
    let (x, y) = find_button(&mut runtime, ButtonId(60));
    runtime.invalidate();
    assert_eq!(
        runtime.pending_invalidation(),
        kairux::runtime::Invalidation::Rebuild
    );
    runtime
        .dispatch(Event::PointerDown {
            button: PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x,
            y,
        })
        .unwrap();
    runtime
        .dispatch(Event::PointerUp {
            button: PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x,
            y,
        })
        .unwrap();
    assert_eq!(runtime.application().count, 1);
    assert_eq!(
        runtime.pending_invalidation(),
        kairux::runtime::Invalidation::Paint,
        "immediate rebuild satisfies the pending rebuild"
    );
    let builds = runtime.application().builds.get();
    runtime.flush().unwrap();
    assert_eq!(
        runtime.application().builds.get(),
        builds,
        "flush must not rebuild again"
    );
    assert_eq!(
        runtime.pending_invalidation(),
        kairux::runtime::Invalidation::None
    );
}
