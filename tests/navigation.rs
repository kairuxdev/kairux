//! Phase 07D: typed navigation (push/pop/replace/pop_to,
//! results, state preservation) and overlays (stack order,
//! modal barrier blocking, focus trap + restore, Back
//! priority, viewport/keyboard-aware placement, binding
//! cleanup on close).

#[path = "common/mod.rs"]
mod common;

use common::find_button_point as find_point;
use kairux::app::{AppConfig, Application};
use kairux::material::MaterialTheme;
use kairux::runtime::{Event, Runtime};
use kairux::widgets::{
    Breakpoints, BuildContext, Button, Checkbox, Column, Navigator, OverlayEntry, OverlayId,
    OverlayKind, OverlayStack, OverlayView, SizeClass, Text, TextField, ViewportInfo, WidgetKey,
    WindowInsets, overlay_host,
};
use kairux::{ButtonId, Color, Frame, SizedBox, View};

const RED: Color = Color(220, 40, 40);
const GREEN: Color = Color(40, 190, 60);
const BLUE: Color = Color(40, 80, 220);
const BARRIER_ID: ButtonId = ButtonId(910);

fn config(width: usize, height: usize) -> AppConfig {
    format!("width = {width}\nheight = {height}\ntheme = light\nfont = roboto")
        .parse()
        .unwrap()
}

fn key(name: &str) -> WidgetKey {
    WidgetKey::new("test-nav", name)
}

fn click<A: Application>(runtime: &mut Runtime<A>, id: ButtonId) {
    let (x, y) = find_point(runtime, id);
    runtime.pointer_down(x, y);
    assert!(runtime.pointer_up(x, y), "click on {id:?} accepted");
    runtime.render().unwrap();
}

// --- Navigator (pure) ---------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Screen {
    Home,
    Detail(String),
    Settings,
}

#[test]
fn navigator_push_pop_replace_popto_and_results() {
    let mut nav: Navigator<Screen, String> = Navigator::new(Screen::Home);
    assert_eq!(nav.current(), &Screen::Home);
    assert!(!nav.can_pop());
    assert_eq!(nav.pop(), None, "root is never popped");

    nav.push(Screen::Detail("a".to_string()));
    nav.push(Screen::Detail("b".to_string()));
    assert_eq!(nav.len(), 3);
    assert_eq!(nav.current(), &Screen::Detail("b".to_string()));

    // pop_to a missing screen changes nothing.
    assert!(!nav.pop_to(&Screen::Settings));
    assert_eq!(nav.len(), 3);

    // pop with a typed result.
    let popped = nav.pop_with_result("done-b".to_string());
    assert_eq!(popped, Some(Screen::Detail("b".to_string())));
    assert_eq!(nav.take_result(), Some("done-b".to_string()));
    assert_eq!(nav.take_result(), None, "result delivered exactly once");

    // replace keeps depth.
    nav.replace(Screen::Settings);
    assert_eq!(nav.current(), &Screen::Settings);
    assert_eq!(nav.len(), 2);

    // pop_to an existing screen and to the root.
    nav.push(Screen::Detail("c".to_string()));
    assert!(nav.pop_to(&Screen::Home));
    assert_eq!(nav.history(), &[Screen::Home]);
    nav.push(Screen::Detail("x".to_string()));
    assert_eq!(nav.pop_to_root(), 1);
    assert_eq!(nav.current(), &Screen::Home);

    // Independent navigators never share history.
    let mut other: Navigator<Screen> = Navigator::new(Screen::Settings);
    other.push(Screen::Home);
    assert_eq!(nav.len(), 1);
    assert_eq!(other.len(), 2);
}

// --- Navigator through the Runtime (state preservation) -----------------

struct NavApp {
    nav: Navigator<Screen, String>,
}

impl Application for NavApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let label = match self.nav.current() {
            Screen::Home => "Home".to_string(),
            Screen::Detail(name) => format!("Detail {name}"),
            Screen::Settings => "Settings".to_string(),
        };
        Column::new()
            .spacing(8)
            .child(Text::new(label).color(theme.colors.on_surface))
            .child(Button::new("Push A").id(ButtonId(10)))
            .child(Button::new("Push B").id(ButtonId(11)))
            .child(Button::new("Pop result").id(ButtonId(12)))
            .child(Button::new("Pop").id(ButtonId(13)))
            .child(Button::new("To root").id(ButtonId(14)))
            .child(
                Checkbox::new(key("check"), ButtonId(20))
                    .label("Persist")
                    .build(ctx),
            )
            .build()
    }

    fn on_click(&mut self, id: ButtonId) {
        match id {
            ButtonId(10) => self.nav.push(Screen::Detail("a".to_string())),
            ButtonId(11) => self.nav.push(Screen::Detail("b".to_string())),
            ButtonId(12) => {
                let _ = self.nav.pop_with_result("result-b".to_string());
            }
            ButtonId(13) => {
                let _ = self.nav.pop();
            }
            ButtonId(14) => {
                self.nav.pop_to_root();
            }
            _ => {}
        }
    }
}

#[test]
fn navigator_through_runtime_preserves_state_and_results() {
    let app = NavApp {
        nav: Navigator::new(Screen::Home),
    };
    let mut runtime = Runtime::new(config(320, 300), app).unwrap();

    click(&mut runtime, ButtonId(20));
    assert_eq!(runtime.widget_state::<bool>(&key("check")), Some(&true));

    click(&mut runtime, ButtonId(10));
    click(&mut runtime, ButtonId(11));
    assert_eq!(
        runtime.application().nav.current(),
        &Screen::Detail("b".to_string())
    );
    // State built under pushed screens still resolves.
    assert_eq!(runtime.widget_state::<bool>(&key("check")), Some(&true));

    click(&mut runtime, ButtonId(12));
    assert_eq!(
        runtime.application().nav.current(),
        &Screen::Detail("a".to_string())
    );
    assert_eq!(
        runtime.application().nav.take_result(),
        Some("result-b".to_string())
    );

    click(&mut runtime, ButtonId(14));
    assert_eq!(runtime.application().nav.current(), &Screen::Home);
    assert_eq!(runtime.widget_state::<bool>(&key("check")), Some(&true));
}

// --- Overlays through the Runtime ----------------------------------------

#[derive(Clone)]
enum Payload {
    EditDialog,
}

struct OverlayApp {
    overlays: OverlayStack<Payload>,
    base_clicks: u32,
    save_clicks: u32,
}

impl OverlayApp {
    fn new() -> Self {
        Self {
            overlays: OverlayStack::new(),
            base_clicks: 0,
            save_clicks: 0,
        }
    }

    fn dialog_open(&self) -> bool {
        self.overlays
            .top()
            .is_some_and(|entry| matches!(entry.data, Payload::EditDialog))
    }
}

impl Application for OverlayApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let base = Column::new()
            .spacing(8)
            .child(Button::new("Base").id(ButtonId(20)))
            .child(
                TextField::new(key("base-field"), ButtonId(21))
                    .initial("base")
                    .build(ctx),
            )
            .child(Button::new("Open dialog").id(ButtonId(22)))
            .build();
        let viewport = ctx.viewport();
        let mut views = Vec::new();
        if self.dialog_open() {
            let content = ctx.with_overlay_scope(|ctx| {
                Column::new()
                    .spacing(8)
                    .child(Text::new("Edit dialog").color(theme.colors.on_surface))
                    .child(
                        TextField::new(key("dialog-field"), ButtonId(23))
                            .initial("edit")
                            .build(ctx),
                    )
                    .child(Button::new("Save").id(ButtonId(24)))
                    .child(Button::new("Cancel").id(ButtonId(25)))
                    .build()
            });
            views.push(OverlayView::new(OverlayKind::Dialog, content).modal(true));
        }
        overlay_host(base, &viewport, views, BARRIER_ID)
    }

    fn on_back(&mut self) -> bool {
        self.overlays.pop().is_some()
    }

    fn on_click(&mut self, id: ButtonId) {
        match id {
            ButtonId(20) => self.base_clicks += 1,
            ButtonId(22) => {
                self.overlays.push(OverlayEntry::new(
                    OverlayId(1),
                    OverlayKind::Dialog,
                    Payload::EditDialog,
                ));
            }
            ButtonId(24) => {
                self.save_clicks += 1;
                let _ = self.overlays.pop();
            }
            ButtonId(25) => {
                let _ = self.overlays.pop();
            }
            BARRIER_ID
                if self
                    .overlays
                    .top()
                    .is_some_and(|entry| entry.dismiss_on_barrier) =>
            {
                let _ = self.overlays.pop();
            }
            _ => {}
        }
    }
}

#[test]
fn modal_barrier_blocks_base_and_dismisses_on_outside_tap() {
    let mut runtime = Runtime::new(config(320, 300), OverlayApp::new()).unwrap();
    let base_point = find_point(&mut runtime, ButtonId(20));

    click(&mut runtime, ButtonId(22));
    assert!(runtime.application().dialog_open());

    // Pressing where the base button sits now hits the barrier.
    runtime.pointer_down(base_point.0, base_point.1);
    assert_eq!(runtime.pressed_button(), Some(BARRIER_ID));
    runtime.pointer_up(base_point.0, base_point.1);
    runtime.render().unwrap();
    assert_eq!(
        runtime.application().base_clicks,
        0,
        "base never received the click"
    );
    assert!(
        !runtime.application().dialog_open(),
        "barrier tap dismissed"
    );

    // Reopen and tap a corner outside the panel: also barrier.
    click(&mut runtime, ButtonId(22));
    runtime.pointer_down(4, 4);
    runtime.pointer_up(4, 4);
    runtime.render().unwrap();
    assert!(!runtime.application().dialog_open());
}

#[test]
fn overlay_bindings_die_on_close() {
    let mut runtime = Runtime::new(config(320, 300), OverlayApp::new()).unwrap();
    click(&mut runtime, ButtonId(22));
    let save_point = find_point(&mut runtime, ButtonId(24));
    click(&mut runtime, ButtonId(25));
    assert!(!runtime.application().dialog_open());

    // The old Save location no longer reaches the handler.
    runtime.pointer_down(save_point.0, save_point.1);
    let pressed = runtime.pressed_button();
    runtime.pointer_up(save_point.0, save_point.1);
    runtime.render().unwrap();
    assert_ne!(pressed, Some(ButtonId(24)));
    assert_eq!(runtime.application().save_clicks, 0);
}

#[test]
fn focus_traps_inside_modal_and_restores_on_close() {
    let mut runtime = Runtime::new(config(320, 300), OverlayApp::new()).unwrap();
    click(&mut runtime, ButtonId(21));
    assert_eq!(runtime.focused_widget(), Some(&key("base-field")));

    click(&mut runtime, ButtonId(22));
    assert!(runtime.application().dialog_open());

    // Cycling cannot leave the dialog scope.
    runtime.dispatch(Event::FocusNext).unwrap();
    assert_eq!(runtime.focused_widget(), Some(&key("dialog-field")));
    runtime.dispatch(Event::FocusNext).unwrap();
    assert_eq!(
        runtime.focused_widget(),
        Some(&key("dialog-field")),
        "no wrap back to the base field"
    );
    // Programmatic requests outside the trap are refused.
    runtime
        .dispatch(Event::FocusRequested {
            key: key("base-field"),
        })
        .unwrap();
    assert_eq!(runtime.focused_widget(), Some(&key("dialog-field")));

    // Closing restores the pre-overlay focus.
    click(&mut runtime, ButtonId(25));
    assert_eq!(runtime.focused_widget(), Some(&key("base-field")));
}

#[test]
fn back_closes_ime_before_overlays() {
    let mut runtime = Runtime::new(config(320, 300), OverlayApp::new()).unwrap();
    click(&mut runtime, ButtonId(22));
    click(&mut runtime, ButtonId(23));
    assert_eq!(runtime.focused_widget(), Some(&key("dialog-field")));

    // Keyboard open: first Back only clears focus (IME side).
    runtime.set_keyboard_occlusion(180.0);
    let outcome = runtime.dispatch(Event::BackRequested).unwrap();
    assert!(outcome.render_needed);
    assert_eq!(runtime.focused_widget(), None);
    assert!(
        runtime.application().dialog_open(),
        "overlay survives the IME-close Back"
    );

    // Second Back reaches the overlay.
    runtime.dispatch(Event::BackRequested).unwrap();
    assert!(!runtime.application().dialog_open());
}

struct OnBackApp {
    depth: usize,
}

impl Application for OnBackApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        Column::new()
            .child(Text::new(format!("depth {}", self.depth)).color(theme.colors.on_surface))
            .child(Button::new("Push").id(ButtonId(30)))
            .build()
    }

    fn on_click(&mut self, id: ButtonId) {
        if id == ButtonId(30) {
            self.depth += 1;
        }
    }

    fn on_back(&mut self) -> bool {
        if self.depth > 0 {
            self.depth -= 1;
            true
        } else {
            false
        }
    }
}

#[test]
fn application_on_back_is_the_fallback_after_bindings() {
    let mut runtime = Runtime::new(config(320, 200), OnBackApp { depth: 0 }).unwrap();
    click(&mut runtime, ButtonId(30));
    click(&mut runtime, ButtonId(30));
    assert_eq!(runtime.application().depth, 2);

    let outcome = runtime.dispatch(Event::BackRequested).unwrap();
    assert!(outcome.rebuilt);
    assert_eq!(runtime.application().depth, 1);

    runtime.dispatch(Event::BackRequested).unwrap();
    assert_eq!(runtime.application().depth, 0);

    // Nothing left to consume: default outcome.
    let outcome = runtime.dispatch(Event::BackRequested).unwrap();
    assert_eq!(outcome, kairux::runtime::EventOutcome::default());
}

// --- Placement (render-level) ---------------------------------------------

fn render_view(view: &View, width: usize, height: usize) -> Vec<Color> {
    let mut frame = Frame::new(width, height, Color(250, 250, 250)).unwrap();
    frame.render(view).unwrap();
    frame.pixels().to_vec()
}

fn span_of(
    pixels: &[Color],
    width: usize,
    height: usize,
    color: Color,
) -> (usize, usize, usize, usize) {
    let mut found = (usize::MAX, usize::MAX, 0usize, 0usize);
    for y in 0..height {
        for x in 0..width {
            if pixels[y * width + x] == color {
                found.0 = found.0.min(x);
                found.1 = found.1.min(y);
                found.2 = found.2.max(x);
                found.3 = found.3.max(y);
            }
        }
    }
    found
}

#[test]
fn overlay_order_paints_later_entries_on_top() {
    let viewport = ViewportInfo::new(300.0, 200.0, 1.0);
    let base = SizedBox::new().size(300, 200).background(BLUE).build();
    let red = SizedBox::new().size(160, 120).background(RED).build();
    let green = SizedBox::new().size(80, 60).background(GREEN).build();
    let host = overlay_host(
        base,
        &viewport,
        vec![
            OverlayView::new(OverlayKind::Dialog, red).modal(false),
            OverlayView::new(OverlayKind::Dialog, green).modal(false),
        ],
        BARRIER_ID,
    );
    let pixels = render_view(&host, 300, 200);
    let (gx0, gy0, gx1, gy1) = span_of(&pixels, 300, 200, GREEN);
    assert!(gx1 > gx0 && gy1 > gy0, "top entry painted");
    // Center of the viewport is inside the green (top) panel.
    assert_eq!(pixels[100 * 300 + 150], GREEN);
    assert_eq!(pixels[10 * 300 + 10], BLUE, "base visible at corners");
}

#[test]
fn dialog_is_clamped_inside_the_viewport() {
    let viewport = ViewportInfo::new(200.0, 120.0, 1.0);
    let base = SizedBox::new().size(200, 120).background(BLUE).build();
    let huge = SizedBox::new().size(400, 400).background(RED).build();
    let host = overlay_host(
        base,
        &viewport,
        vec![OverlayView::new(OverlayKind::Dialog, huge)],
        BARRIER_ID,
    );
    let pixels = render_view(&host, 200, 120);
    assert!(
        !pixels.contains(&Color(90, 224, 190)),
        "the modal barrier scrim must not leak the mint default"
    );
    let (x0, y0, x1, y1) = span_of(&pixels, 200, 120, RED);
    assert!(
        x1 < 200 && y1 < 120,
        "panel stays inside: {x0},{y0}-{x1},{y1}"
    );
    assert!(x0 <= 16 && y0 <= 16, "panel margin respected: {x0},{y0}");
}

#[test]
fn bottom_sheet_sits_above_keyboard_occlusion() {
    // Overlay keyboard of 80px in a 300px window: the sheet
    // bottom must end at the visible height (220), not 300.
    let viewport = ViewportInfo::from_frame(300.0, 300.0, 1.0, WindowInsets::ZERO, true, 80.0);
    let base = SizedBox::new().size(300, 300).background(BLUE).build();
    let sheet = SizedBox::new().size(200, 40).background(RED).build();
    let host = overlay_host(
        base,
        &viewport,
        vec![OverlayView::new(OverlayKind::BottomSheet, sheet).modal(false)],
        BARRIER_ID,
    );
    let pixels = render_view(&host, 300, 300);
    let (_, _, _, y1) = span_of(&pixels, 300, 300, RED);
    assert_eq!(y1, 219, "sheet ends at the visible bottom (220)");
}

#[test]
fn anchored_popup_clamps_inside_viewport() {
    let viewport = ViewportInfo::new(300.0, 200.0, 1.0);
    let base = SizedBox::new().size(300, 200).background(BLUE).build();
    let popup = SizedBox::new().size(120, 60).background(RED).build();
    let host = overlay_host(
        base,
        &viewport,
        vec![
            OverlayView::new(OverlayKind::PopupMenu, popup)
                .modal(false)
                .anchor(280.0, 180.0, 16.0, 16.0),
        ],
        BARRIER_ID,
    );
    let pixels = render_view(&host, 300, 200);
    let (x0, y0, x1, y1) = span_of(&pixels, 300, 200, RED);
    assert!(
        x1 < 300 && y1 < 200,
        "anchored popup inside: {x0},{y0}-{x1},{y1}"
    );
    assert!(x0 < 280, "popup shifted left to fit: x0={x0}");
}

#[test]
fn breakpoints_gate_the_host_size_class() {
    // Same overlay, different size classes via 07C breakpoints.
    let bp = Breakpoints::default();
    assert_eq!(
        ViewportInfo::new(500.0, 800.0, 1.0).size_class(&bp),
        SizeClass::Compact
    );
    assert_eq!(
        ViewportInfo::new(700.0, 800.0, 1.0).size_class(&bp),
        SizeClass::Medium
    );
    assert_eq!(
        ViewportInfo::new(900.0, 800.0, 1.0).size_class(&bp),
        SizeClass::Expanded
    );
}

#[test]
fn navigator_transition_token_maps_direction_and_sequence() {
    use kairux::widgets::SwitchTransition;

    let mut nav: Navigator<Screen> = Navigator::new(Screen::Home);
    assert_eq!(nav.transition_token(), (0, SwitchTransition::None));

    nav.push(Screen::Detail("a".to_string()));
    let first = nav.transition_token();
    assert_eq!(first.1, SwitchTransition::Slide, "Push derives Slide");
    assert!(first.0 >= 1, "token advanced on push");
    // Peek semantics: stable until the next operation.
    assert_eq!(nav.transition_token(), first);

    nav.push(Screen::Settings);
    let second = nav.transition_token();
    assert!(second.0 > first.0, "each operation bumps the token");

    nav.pop();
    let popped = nav.transition_token();
    assert_eq!(
        popped.1,
        SwitchTransition::SlideBack,
        "Pop derives SlideBack"
    );
    assert!(popped.0 > second.0);

    nav.replace(Screen::Home);
    let replaced = nav.transition_token();
    assert_eq!(replaced.1, SwitchTransition::Fade, "Replace derives Fade");

    // pop_to records a Pop (back direction).
    nav.push(Screen::Detail("b".to_string()));
    assert!(nav.pop_to(&Screen::Home));
    assert_eq!(nav.transition_token().1, SwitchTransition::SlideBack);

    // Clones carry the sequence (state snapshots stay coherent).
    let cloned = nav.clone();
    assert_eq!(cloned.transition_token(), nav.transition_token());
}

// --- Back precedence with the navigator helper (M08.1) ---------------------

#[derive(Clone, Copy, PartialEq)]
enum BackScreen {
    Home,
    Detail,
}

struct BackState {
    nav: Navigator<BackScreen>,
    overlay_open: bool,
}

struct BackApp {
    on_back_called: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Application for BackApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let viewport = ctx.viewport();
        let key = key("back-nav");
        let (screen, overlay_open) = {
            let state = ctx.state::<BackState>(&key, || BackState {
                nav: Navigator::new(BackScreen::Home),
                overlay_open: false,
            });
            (*state.nav.current(), state.overlay_open)
        };
        ctx.bind_button(ButtonId(10), key.clone(), |s: &mut BackState| {
            s.nav.push(BackScreen::Detail);
            true
        });
        ctx.bind_button(ButtonId(11), key.clone(), |s: &mut BackState| {
            s.overlay_open = true;
            true
        });
        // Canonical order: navigator registered first,
        // overlay closer second (wins reverse dispatch).
        kairux::widgets::bind_navigator_back(ctx, key.clone(), |s: &mut BackState| &mut s.nav);
        ctx.bind_back(key.clone(), |s: &mut BackState| {
            if s.overlay_open {
                s.overlay_open = false;
                true
            } else {
                false
            }
        });
        ctx.bind_button(BARRIER_ID, key.clone(), |s: &mut BackState| {
            if s.overlay_open {
                s.overlay_open = false;
                true
            } else {
                false
            }
        });

        let label = match screen {
            BackScreen::Home => "Home",
            BackScreen::Detail => "Detail",
        };
        let base = Column::new()
            .spacing(8)
            .child(Text::new(label).color(theme.colors.on_surface))
            .child(Button::new("Push").id(ButtonId(10)))
            .child(Button::new("Open").id(ButtonId(11)))
            .build();
        let views = if overlay_open {
            vec![OverlayView::new(
                OverlayKind::Dialog,
                Text::new("OverlayPanel")
                    .color(theme.colors.on_surface)
                    .build(),
            )]
        } else {
            Vec::new()
        };
        overlay_host(base, &viewport, views, BARRIER_ID)
    }

    fn on_back(&mut self) -> bool {
        self.on_back_called
            .store(true, std::sync::atomic::Ordering::SeqCst);
        true
    }
}

fn has_semantics_label<A: Application>(runtime: &Runtime<A>, label: &str) -> bool {
    runtime
        .semantics_tree()
        .iter()
        .any(|node| node.label.as_deref() == Some(label))
}

#[test]
fn back_precedence_overlay_then_navigator_then_on_back() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let called = Arc::new(AtomicBool::new(false));
    let mut runtime = Runtime::new(
        config(320, 300),
        BackApp {
            on_back_called: called.clone(),
        },
    )
    .unwrap();

    click(&mut runtime, ButtonId(10)); // Push Detail
    assert!(has_semantics_label(&runtime, "Detail"));
    click(&mut runtime, ButtonId(11)); // Open overlay
    assert!(has_semantics_label(&runtime, "OverlayPanel"));

    // Back 1: overlay closes; navigator and on_back untouched.
    runtime.dispatch(Event::BackRequested).unwrap();
    runtime.render().unwrap();
    assert!(
        !has_semantics_label(&runtime, "OverlayPanel"),
        "overlay consumed Back"
    );
    assert!(
        has_semantics_label(&runtime, "Detail"),
        "navigator not popped yet"
    );
    assert!(!called.load(Ordering::SeqCst));

    // Back 2: navigator pops to Home.
    runtime.dispatch(Event::BackRequested).unwrap();
    runtime.render().unwrap();
    assert!(
        has_semantics_label(&runtime, "Home"),
        "navigator consumed Back"
    );
    assert!(!called.load(Ordering::SeqCst));

    // Back 3: only Application::on_back remains.
    runtime.dispatch(Event::BackRequested).unwrap();
    runtime.render().unwrap();
    assert!(called.load(Ordering::SeqCst), "on_back reached last");
}

// --- Interactive swipe back (M08.4) ------------------------------------------

struct SwipeTestState {
    nav: Navigator<Screen, String>,
    overlay_open: bool,
    target: Option<Screen>,
    last_view: std::sync::Arc<std::sync::Mutex<Option<View>>>,
}

struct SwipeTestApp {
    handle: kairux::widgets::SwipeBackHandle,
}

fn swipe_panel_for(theme: &MaterialTheme, screen: &Screen) -> View {
    let (label, color) = match screen {
        Screen::Home => ("HomeScreen", RED),
        Screen::Detail(_) => ("DetailScreen", GREEN),
        Screen::Settings => ("SettingsScreen", BLUE),
    };
    let _ = theme;
    SizedBox::new()
        .size(480, 200)
        .background(color)
        .child(Text::new(label).color(Color(255, 255, 255)))
        .build()
}

impl Application for SwipeTestApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        use kairux::widgets::{
            AnimationSpec, Curve, OverlayView, SwitchTransition, swipe_back_detector,
            transition_pair,
        };
        let viewport = ctx.viewport();
        let state_key = key("swipe-test");
        let handle = self.handle.clone();
        let (current, previous, target, overlay_open, last_view_arc) = {
            let state = ctx.state::<SwipeTestState>(&state_key, || SwipeTestState {
                nav: Navigator::new(Screen::Home),
                overlay_open: false,
                target: None,
                last_view: std::sync::Arc::new(std::sync::Mutex::new(None)),
            });
            if handle.take_decision() == Some(true) {
                state.nav.pop();
            }
            let previous = state.nav.history().iter().rev().nth(1).cloned();
            let progress = handle.progress_signal().get();
            let settling = progress > 0.0 && progress < 1.0;
            if handle.is_active() {
                if state.target.is_none() {
                    state.target = previous.clone();
                }
            } else if !settling {
                state.target = None;
            }
            (
                state.nav.current().clone(),
                previous,
                state.target.clone(),
                state.overlay_open,
                state.last_view.clone(),
            )
        };
        ctx.bind_button(ButtonId(10), state_key.clone(), |s: &mut SwipeTestState| {
            s.nav.push(Screen::Detail("d".to_string()));
            true
        });
        ctx.bind_button(ButtonId(11), state_key.clone(), |s: &mut SwipeTestState| {
            s.nav.pop_with_result("r1".to_string());
            true
        });
        ctx.bind_button(ButtonId(12), state_key.clone(), |s: &mut SwipeTestState| {
            s.overlay_open = true;
            true
        });
        ctx.bind_button(BARRIER_ID, state_key.clone(), |s: &mut SwipeTestState| {
            if s.overlay_open {
                s.overlay_open = false;
                true
            } else {
                false
            }
        });

        let spec = AnimationSpec::new(std::time::Duration::from_millis(1000), Curve::Linear);
        let controller = ctx.animation(&key("swipe-ctl"), spec);
        let _observed = ctx.observe(handle.progress_signal());
        let progress = controller.progress();
        let outgoing = last_view_arc
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let previewing = target.is_some()
            && outgoing.is_some()
            && (handle.is_active() || (controller.is_active() && progress > 0.0 && progress < 1.0));
        let panel = swipe_panel_for(theme, &current);
        let rendered = if previewing {
            transition_pair(
                SwitchTransition::SlideBack,
                spec,
                progress,
                outgoing.expect("checked above"),
                swipe_panel_for(theme, target.as_ref().expect("checked above")),
            )
        } else {
            *last_view_arc
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(panel.clone());
            panel
        };
        let rendered = if previous.is_some() || target.is_some() || previewing {
            swipe_back_detector(
                key("swipe-det"),
                controller.clone(),
                viewport.available_width(),
                handle.clone(),
                rendered,
            )
            .build(ctx)
        } else {
            rendered
        };
        let base = Column::new()
            .spacing(8)
            .child(Button::new("Push").id(ButtonId(10)))
            .child(Button::new("Pop result").id(ButtonId(11)))
            .child(Button::new("Open overlay").id(ButtonId(12)))
            .child(rendered)
            .build();
        if overlay_open {
            overlay_host(
                base,
                &viewport,
                vec![OverlayView::new(
                    OverlayKind::Dialog,
                    Text::new("OverlayPanel")
                        .color(theme.colors.on_surface)
                        .build(),
                )],
                BARRIER_ID,
            )
        } else {
            base
        }
    }
}

fn swipe_runtime() -> (Runtime<SwipeTestApp>, kairux::widgets::SwipeBackHandle) {
    let handle = kairux::widgets::SwipeBackHandle::new();
    let runtime = Runtime::new(
        config(480, 800),
        SwipeTestApp {
            handle: handle.clone(),
        },
    )
    .unwrap();
    (runtime, handle)
}

fn swipe_down(runtime: &mut Runtime<SwipeTestApp>, x: usize, y: usize, t: u64) {
    runtime
        .dispatch(Event::PointerDown {
            button: kairux::runtime::PointerButton::Primary,
            x,
            y,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: t,
            modifiers: Default::default(),
        })
        .unwrap();
}

fn swipe_move(runtime: &mut Runtime<SwipeTestApp>, x: usize, y: usize, t: u64) {
    runtime
        .dispatch(Event::PointerMove {
            button: kairux::runtime::PointerButton::Primary,
            x,
            y,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: t,
            modifiers: Default::default(),
        })
        .unwrap();
}

fn swipe_up(runtime: &mut Runtime<SwipeTestApp>, x: usize, y: usize, t: u64) {
    runtime
        .dispatch(Event::PointerUp {
            button: kairux::runtime::PointerButton::Primary,
            x,
            y,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: t,
            modifiers: Default::default(),
        })
        .unwrap();
}

/// Drives a horizontal pan starting near the panel's left
/// edge. `steps` are (dx_px, dt_us) increments.
fn swipe_pan(runtime: &mut Runtime<SwipeTestApp>, steps: &[(isize, u64)]) -> (usize, usize) {
    let node = runtime
        .semantics_tree()
        .iter()
        .find(|n| {
            n.label
                .as_deref()
                .is_some_and(|label| label == "DetailScreen" || label == "SettingsScreen")
        })
        .expect("detail panel text")
        .clone();
    let (x, y, _, _) = node.bounds;
    let start_x = (x as usize).saturating_add(10).max(10);
    let start_y = y as usize + 10;
    let mut t = 1_000_000u64;
    swipe_down(runtime, start_x, start_y, t);
    let mut cx = start_x as isize;
    for (dx, dt) in steps {
        t += dt;
        cx += dx;
        swipe_move(runtime, cx.max(0) as usize, start_y, t);
    }
    swipe_up(runtime, cx.max(0) as usize, start_y, t + 1);
    (cx.max(0) as usize, start_y)
}

fn settle(runtime: &mut Runtime<SwipeTestApp>, ticks: usize) {
    let mut now = std::time::Instant::now();
    for _ in 0..ticks {
        now += std::time::Duration::from_millis(33);
        runtime.tick(now).unwrap();
    }
    runtime.render().unwrap();
}

fn current_label_present(runtime: &Runtime<SwipeTestApp>, label: &str) -> bool {
    runtime
        .semantics_tree()
        .iter()
        .any(|node| node.label.as_deref() == Some(label))
}

#[test]
fn swipe_commit_pops_exactly_once_and_preserves_result() {
    let (mut runtime, handle) = swipe_runtime();
    runtime.render().unwrap();
    click(&mut runtime, ButtonId(10)); // Push Detail
    click(&mut runtime, ButtonId(11)); // Pop with result r1 -> Home, result stored
    click(&mut runtime, ButtonId(10)); // Push Detail again
    assert!(current_label_present(&runtime, "DetailScreen"));

    // Pan 70% of the 480px width, slow release.
    let mut steps = Vec::new();
    for _ in 0..7 {
        steps.push((48isize, 100_000u64));
    }
    swipe_pan(&mut runtime, &steps);
    // History untouched until the build consumes the commit.
    settle(&mut runtime, 40);

    assert!(
        current_label_present(&runtime, "HomeScreen"),
        "committed pop shows Home"
    );
    assert!(!handle.is_active());
    assert_eq!(
        handle.take_decision(),
        None,
        "decision consumed exactly once"
    );
    let state = runtime
        .widget_state::<SwipeTestState>(&key("swipe-test"))
        .expect("swipe state");
    assert_eq!(state.nav.len(), 1, "exactly one pop");
    assert_eq!(
        state.nav.peek_result().as_deref(),
        Some("r1"),
        "earlier route result preserved"
    );
    assert!(runtime.frame_wait(std::time::Instant::now()).is_none());
}

#[test]
fn swipe_cancel_and_reversal_preserve_stack() {
    let (mut runtime, _handle) = swipe_runtime();
    runtime.render().unwrap();
    click(&mut runtime, ButtonId(10));
    assert!(current_label_present(&runtime, "DetailScreen"));

    // Pan 25% slowly, release: cancel and settle back.
    let mut steps = Vec::new();
    for _ in 0..5 {
        steps.push((24isize, 120_000u64));
    }
    swipe_pan(&mut runtime, &steps);
    settle(&mut runtime, 40);
    assert!(
        current_label_present(&runtime, "DetailScreen"),
        "cancel keeps Detail"
    );
    assert!(!current_label_present(&runtime, "HomeScreen"));

    // Pan to 60% then reverse back to 10%: release cancels.
    let mut out_and_back = Vec::new();
    for _ in 0..6 {
        out_and_back.push((48isize, 60_000u64));
    }
    for _ in 0..5 {
        out_and_back.push((-48isize, 60_000u64));
    }
    swipe_pan(&mut runtime, &out_and_back);
    settle(&mut runtime, 40);
    assert!(
        current_label_present(&runtime, "DetailScreen"),
        "reversal cancels"
    );
    let state = runtime
        .widget_state::<SwipeTestState>(&key("swipe-test"))
        .expect("state");
    assert_eq!(state.nav.len(), 2, "stack preserved after reversals");
}

#[test]
fn swipe_fast_release_commits_below_progress_threshold() {
    let (mut runtime, _handle) = swipe_runtime();
    runtime.render().unwrap();
    click(&mut runtime, ButtonId(10));

    // 20% of width in ~80ms total: velocity >> 500px/s.
    let steps = [
        (24isize, 16_000u64),
        (24, 16_000),
        (24, 16_000),
        (24, 16_000),
    ];
    swipe_pan(&mut runtime, &steps);
    settle(&mut runtime, 40);
    assert!(
        current_label_present(&runtime, "HomeScreen"),
        "velocity commit popped"
    );
}

#[test]
fn swipe_overlay_blocks_gesture_and_precedence() {
    let (mut runtime, handle) = swipe_runtime();
    runtime.render().unwrap();
    click(&mut runtime, ButtonId(10)); // Detail
    click(&mut runtime, ButtonId(12)); // Open overlay
    assert!(current_label_present(&runtime, "OverlayPanel"));

    // A pan over the panel area now hits the modal
    // barrier, never the detector below it.
    let mut steps = Vec::new();
    for _ in 0..7 {
        steps.push((48isize, 100_000u64));
    }
    swipe_pan(&mut runtime, &steps);
    settle(&mut runtime, 10);
    assert!(
        current_label_present(&runtime, "OverlayPanel"),
        "overlay untouched"
    );
    assert!(
        current_label_present(&runtime, "DetailScreen"),
        "no pop under modal"
    );
    assert_eq!(handle.take_decision(), None, "detector never engaged");
}

#[test]
fn swipe_reduced_motion_settles_instantly() {
    let (mut runtime, _handle) = swipe_runtime();
    runtime.set_reduced_motion(true);
    runtime.render().unwrap();
    click(&mut runtime, ButtonId(10));

    // Cancel case: 25% release; one tick lands back at start.
    let mut steps = Vec::new();
    for _ in 0..5 {
        steps.push((24isize, 120_000u64));
    }
    swipe_pan(&mut runtime, &steps);
    let mut now = std::time::Instant::now();
    now += std::time::Duration::from_millis(33);
    runtime.tick(now).unwrap();
    runtime.render().unwrap();
    assert!(
        current_label_present(&runtime, "DetailScreen"),
        "reduced cancel settles immediately"
    );

    // Commit case: 70% release; one tick lands popped.
    let mut steps = Vec::new();
    for _ in 0..7 {
        steps.push((48isize, 100_000u64));
    }
    swipe_pan(&mut runtime, &steps);
    now += std::time::Duration::from_millis(33);
    runtime.tick(now).unwrap();
    runtime.render().unwrap();
    assert!(
        current_label_present(&runtime, "HomeScreen"),
        "reduced commit settles immediately"
    );
}

#[test]
fn swipe_interrupt_settle_and_resize_during_drag() {
    let (mut runtime, _handle) = swipe_runtime();
    runtime.render().unwrap();
    click(&mut runtime, ButtonId(10)); // Detail

    // Pan 25% and release: cancel settle starts reversing.
    let mut steps = Vec::new();
    for _ in 0..5 {
        steps.push((24isize, 120_000u64));
    }
    swipe_pan(&mut runtime, &steps);
    // Let the settle run a little, then grab again.
    let mut now = std::time::Instant::now();
    for _ in 0..3 {
        now += std::time::Duration::from_millis(33);
        runtime.tick(now).unwrap();
    }
    runtime.render().unwrap();
    assert!(
        current_label_present(&runtime, "DetailScreen"),
        "still settling on Detail"
    );

    // Resize mid-gesture: narrow the viewport, keep
    // dragging; normalization restarts from the grabbed
    // progress with the new width.
    let node = runtime
        .semantics_tree()
        .iter()
        .find(|n| n.label.as_deref() == Some("DetailScreen"))
        .expect("detail label")
        .clone();
    let (x, y, _, _) = node.bounds;
    let start_x = (x as usize).saturating_add(10).max(10);
    let start_y = y as usize + 10;
    swipe_down(&mut runtime, start_x, start_y, 5_000_000);
    swipe_move(&mut runtime, start_x + 40, start_y, 5_100_000);
    runtime
        .dispatch(Event::Resize {
            width: 240,
            height: 800,
            density: 1.0,
        })
        .unwrap();
    runtime.render().unwrap();
    swipe_move(&mut runtime, start_x + 40 + 144, start_y, 5_300_000);
    swipe_move(&mut runtime, start_x + 40 + 168, start_y, 5_400_000);
    swipe_up(&mut runtime, start_x + 40 + 168, start_y, 5_400_001);
    settle(&mut runtime, 40);
    assert!(
        current_label_present(&runtime, "HomeScreen"),
        "interrupted settle re-grabbed and committed"
    );
    let state = runtime
        .widget_state::<SwipeTestState>(&key("swipe-test"))
        .expect("state");
    assert_eq!(state.nav.len(), 1, "exactly one pop after interruption");
}

// --- Scrub invalidation ownership (M08.4 §10) -------------------------------

struct RegionalSwipeApp {
    retained: bool,
    handle: kairux::widgets::SwipeBackHandle,
    snaps: std::sync::Arc<std::sync::Mutex<Vec<(u64, u64)>>>,
}

fn regional_swipe_panel(
    ctx: &mut BuildContext,
    controller: &kairux::widgets::AnimationController,
    handle: &kairux::widgets::SwipeBackHandle,
    snaps: &std::sync::Arc<std::sync::Mutex<Vec<(u64, u64)>>>,
    width: f32,
) -> View {
    use kairux::widgets::swipe_back_detector;
    let d = ctx.diagnostics();
    snaps
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push((d.root_build_executions, d.regional_build_executions));
    let _observed = ctx.observe(handle.progress_signal());
    swipe_back_detector(
        key("regional-swipe-det"),
        controller.clone(),
        width,
        handle.clone(),
        SizedBox::new()
            .size(480, 200)
            .background(GREEN)
            .child(Text::new("DetailScreen").color(Color(255, 255, 255)))
            .build(),
    )
    .build(ctx)
}

impl Application for RegionalSwipeApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        use kairux::widgets::{AnimationSpec, Curve};
        let spec = AnimationSpec::new(std::time::Duration::from_millis(1000), Curve::Linear);
        let controller = ctx.animation(&key("regional-swipe-ctl"), spec);
        let width = ctx.viewport().available_width();
        if self.retained {
            let controller = controller.clone();
            let handle = self.handle.clone();
            let snaps = self.snaps.clone();
            ctx.retained("swipe-region", move |ctx| {
                regional_swipe_panel(ctx, &controller, &handle, &snaps, width)
            })
        } else {
            regional_swipe_panel(ctx, &controller, &self.handle, &self.snaps, width)
        }
    }
}

#[test]
fn swipe_scrub_invalidation_follows_retained_ownership() {
    use kairux::runtime::{PointerButton, PointerDevice, PointerId};

    for retained in [true, false] {
        let snaps = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut runtime = Runtime::new(
            config(480, 800),
            RegionalSwipeApp {
                retained,
                handle: kairux::widgets::SwipeBackHandle::new(),
                snaps: snaps.clone(),
            },
        )
        .unwrap();
        runtime.render().unwrap();
        let start = snaps.lock().unwrap().len();
        let down =
            |runtime: &mut Runtime<RegionalSwipeApp>, x: usize, y: usize, t: u64, up: bool| {
                let event = if up {
                    Event::PointerUp {
                        button: PointerButton::Primary,
                        x,
                        y,
                        pointer: PointerId::PRIMARY,
                        device: PointerDevice::Mouse,
                        time_us: t,
                        modifiers: Default::default(),
                    }
                } else {
                    Event::PointerDown {
                        button: PointerButton::Primary,
                        x,
                        y,
                        pointer: PointerId::PRIMARY,
                        device: PointerDevice::Mouse,
                        time_us: t,
                        modifiers: Default::default(),
                    }
                };
                runtime.dispatch(event).unwrap();
            };
        down(&mut runtime, 20, 30, 1_000_000, false);
        for i in 1..=8usize {
            runtime
                .dispatch(Event::PointerMove {
                    button: PointerButton::Primary,
                    x: 20 + i * 30,
                    y: 30,
                    pointer: PointerId::PRIMARY,
                    device: PointerDevice::Mouse,
                    time_us: 1_000_000 + (i as u64) * 50_000,
                    modifiers: Default::default(),
                })
                .unwrap();
            runtime.render().unwrap();
        }
        down(&mut runtime, 260, 30, 1_500_000, true);
        runtime.render().unwrap();

        let snaps = snaps.lock().unwrap();
        let first = &snaps[start];
        let last = snaps.last().expect("builds recorded");
        let root_delta = last.0 - first.0;
        let regional_delta = last.1 - first.1;
        if retained {
            assert!(
                regional_delta >= 4,
                "scrub rebuilds the region: {regional_delta}"
            );
            assert_eq!(
                root_delta, 0,
                "scrub skips root builds inside a retained region"
            );
        } else {
            assert!(
                root_delta >= 4,
                "root-owned scrub rebuilds root: {root_delta}"
            );
            assert_eq!(regional_delta, 0);
        }
    }
}

// --- Route-state preservation (M08.5) ----------------------------------------

#[test]
fn navigator_entry_identity_is_unique_per_entry() {
    let mut nav: Navigator<Screen> = Navigator::new(Screen::Home);
    let root = nav.current_entry_id();
    nav.push(Screen::Detail("x".to_string()));
    let first = nav.current_entry_id();
    nav.push(Screen::Detail("x".to_string()));
    let second = nav.current_entry_id();
    assert_ne!(root, first);
    assert_ne!(
        first, second,
        "equal route values still get distinct identities"
    );
    assert_eq!(nav.entry_ids().len(), 3);
    assert_eq!(nav.entry_ids()[0], root);

    nav.pop();
    assert_eq!(
        nav.current_entry_id(),
        first,
        "identity survives pop of the newer entry"
    );

    nav.replace(Screen::Settings);
    assert_ne!(
        nav.current_entry_id(),
        first,
        "replace mints a fresh identity"
    );
    let replaced = nav.current_entry_id();

    nav.push(Screen::Detail("y".to_string()));
    nav.pop_to_root();
    assert_eq!(nav.current_entry_id(), root);
    assert_eq!(nav.entry_ids(), &[root]);
    let _ = replaced;

    // Clone carries identities (snapshot coherence).
    let mut other: Navigator<Screen, String> = Navigator::new(Screen::Home);
    other.push(Screen::Settings);
    let cloned = other.clone();
    assert_eq!(cloned.entry_ids(), other.entry_ids());
}

struct PreserveState {
    nav: Navigator<Screen, String>,
    hide_field: bool,
    shrink: bool,
    target: Option<Screen>,
    target_entry: Option<u64>,
    last_view: std::sync::Arc<std::sync::Mutex<Option<View>>>,
}

struct PreserveApp {
    preservation: kairux::widgets::RoutePreservation,
    handle: kairux::widgets::SwipeBackHandle,
    scroll_snaps: std::sync::Arc<std::sync::Mutex<Vec<usize>>>,
}

const P_FIELD: ButtonId = ButtonId(930);
const P_CHECK: ButtonId = ButtonId(931);
const P_DCHECK: ButtonId = ButtonId(932);
const P_SCROLL: kairux::ScrollId = kairux::ScrollId(77);

impl Application for PreserveApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        use kairux::widgets::{
            AnimationSpec, Checkbox, Curve, SwitchTransition, TextField, VerticalScroll,
            swipe_back_detector, transition_pair,
        };
        let viewport = ctx.viewport();
        let skey = key("preserve-state");
        let handle = self.handle.clone();
        let (
            current,
            current_entry,
            entry_ids,
            hide_field,
            shrink,
            target,
            target_entry,
            previous,
            last_view_arc,
        ) = {
            let state = ctx.state::<PreserveState>(&skey, || PreserveState {
                nav: Navigator::new(Screen::Home),
                hide_field: false,
                shrink: false,
                target: None,
                target_entry: None,
                last_view: std::sync::Arc::new(std::sync::Mutex::new(None)),
            });
            if handle.take_decision() == Some(true) {
                state.nav.pop();
            }
            let previous = state.nav.history().iter().rev().nth(1).cloned();
            let progress = handle.progress_signal().get();
            let settling = progress > 0.0 && progress < 1.0;
            if handle.is_active() {
                if state.target.is_none() {
                    state.target = previous.clone();
                    state.target_entry = state.nav.entry_ids().iter().rev().nth(1).copied();
                }
            } else if !settling {
                state.target = None;
                state.target_entry = None;
            }
            (
                state.nav.current().clone(),
                state.nav.current_entry_id(),
                state.nav.entry_ids().to_vec(),
                state.hide_field,
                state.shrink,
                state.target.clone(),
                state.target_entry,
                previous.clone(),
                state.last_view.clone(),
            )
        };
        self.preservation.prepare(ctx, current_entry, &entry_ids);
        self.scroll_snaps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(ctx.scroll_offset(P_SCROLL));

        ctx.bind_button(ButtonId(10), skey.clone(), |s: &mut PreserveState| {
            s.nav.push(Screen::Detail("d".to_string()));
            true
        });
        ctx.bind_button(ButtonId(13), skey.clone(), |s: &mut PreserveState| {
            s.nav.pop();
            true
        });
        ctx.bind_button(ButtonId(14), skey.clone(), |s: &mut PreserveState| {
            s.hide_field = !s.hide_field;
            true
        });
        ctx.bind_button(ButtonId(15), skey.clone(), |s: &mut PreserveState| {
            s.shrink = !s.shrink;
            true
        });
        ctx.bind_button(ButtonId(16), skey.clone(), |s: &mut PreserveState| {
            s.nav.pop_to_root();
            true
        });

        let panel_for = |ctx: &mut BuildContext, screen: &Screen, entry: u64| match screen {
            Screen::Home => {
                let items = if shrink { 5 } else { 40 };
                let mut column = Column::new().spacing(4);
                if !hide_field {
                    column = column.child(
                        TextField::new(kairux::widgets::route_key(entry, &key("pfield")), P_FIELD)
                            .placeholder("Field")
                            .build(ctx),
                    );
                }
                column = column
                    .child(
                        Checkbox::new(kairux::widgets::route_key(entry, &key("pcheck")), P_CHECK)
                            .label("Check")
                            .build(ctx),
                    )
                    .child(
                        SizedBox::new()
                            .height(120)
                            .child(VerticalScroll::new(P_SCROLL).child(
                                Column::new().spacing(0).children((0..items).map(|i| {
                                    SizedBox::new()
                                        .height(20)
                                        .child(
                                            Text::new(format!("Item {i}"))
                                                .color(theme.colors.on_surface)
                                                .build(),
                                        )
                                        .build()
                                })),
                            ))
                            .build(),
                    );
                column.build()
            }
            Screen::Detail(_) => Column::new()
                .spacing(4)
                .child(Text::new("DetailScreen").color(theme.colors.on_surface))
                .child(
                    Checkbox::new(kairux::widgets::route_key(entry, &key("dcheck")), P_DCHECK)
                        .label("DCheck")
                        .build(ctx),
                )
                .build(),
            Screen::Settings => Text::new("SettingsScreen")
                .color(theme.colors.on_surface)
                .build(),
        };

        let spec = AnimationSpec::new(std::time::Duration::from_millis(1000), Curve::Linear);
        let controller = ctx.animation(&key("preserve-ctl"), spec);
        let _observed = ctx.observe(handle.progress_signal());
        let progress = controller.progress();
        let outgoing = last_view_arc
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let previewing = target.is_some()
            && outgoing.is_some()
            && (handle.is_active() || (controller.is_active() && progress > 0.0 && progress < 1.0));
        let panel = panel_for(ctx, &current, current_entry);
        let rendered = if previewing {
            transition_pair(
                SwitchTransition::SlideBack,
                spec,
                progress,
                outgoing.expect("checked above"),
                panel_for(
                    ctx,
                    target.as_ref().expect("checked above"),
                    target_entry.unwrap_or(current_entry),
                ),
            )
        } else {
            *last_view_arc
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(panel.clone());
            panel
        };
        let rendered = if previous.is_some() || previewing {
            swipe_back_detector(
                key("preserve-det"),
                controller.clone(),
                viewport.available_width(),
                handle.clone(),
                rendered,
            )
            .build(ctx)
        } else {
            rendered
        };

        Column::new()
            .spacing(8)
            .child(Button::new("Push").id(ButtonId(10)))
            .child(Button::new("Pop").id(ButtonId(13)))
            .child(Button::new("Hide field").id(ButtonId(14)))
            .child(Button::new("Shrink").id(ButtonId(15)))
            .child(Button::new("To root").id(ButtonId(16)))
            .child(rendered)
            .build()
    }
}

fn preserve_label_present(runtime: &Runtime<PreserveApp>, label: &str) -> bool {
    runtime
        .semantics_tree()
        .iter()
        .any(|node| node.label.as_deref() == Some(label))
}

fn preserve_runtime(
    max_preserved: usize,
) -> (
    Runtime<PreserveApp>,
    kairux::widgets::SwipeBackHandle,
    std::sync::Arc<std::sync::Mutex<Vec<usize>>>,
) {
    let handle = kairux::widgets::SwipeBackHandle::new();
    let scroll_snaps = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let runtime = Runtime::new(
        config(480, 800),
        PreserveApp {
            preservation: kairux::widgets::RoutePreservation::new(max_preserved, vec![P_SCROLL]),
            handle: handle.clone(),
            scroll_snaps: scroll_snaps.clone(),
        },
    )
    .unwrap();
    (runtime, handle, scroll_snaps)
}

fn preserve_scoped(runtime: &Runtime<PreserveApp>, entry: u64, name: &str) -> WidgetKey {
    let _ = runtime;
    kairux::widgets::route_key(entry, &key(name))
}

fn preserve_home_entry(runtime: &Runtime<PreserveApp>) -> u64 {
    runtime
        .widget_state::<PreserveState>(&key("preserve-state"))
        .expect("preserve state")
        .nav
        .current_entry_id()
}

fn preserve_type(runtime: &mut Runtime<PreserveApp>, text: &str) {
    runtime
        .dispatch(Event::TextInput(text.to_string()))
        .unwrap();
    runtime.render().unwrap();
}

#[test]
fn preservation_restores_text_check_scroll_and_focus() {
    let (mut runtime, _handle, scroll_snaps) = preserve_runtime(4);
    runtime.render().unwrap();
    let home_entry = preserve_home_entry(&runtime);
    let field_key = preserve_scoped(&runtime, home_entry, "pfield");
    let check_key = preserve_scoped(&runtime, home_entry, "pcheck");

    click(&mut runtime, P_FIELD);
    preserve_type(&mut runtime, "hola");
    assert_eq!(
        runtime.focused_widget(),
        Some(&field_key),
        "field focused after typing"
    );
    click(&mut runtime, P_CHECK);
    assert_eq!(runtime.widget_state::<bool>(&check_key), Some(&true));
    let focus_before_push = runtime.focused_widget().cloned();

    // Scroll the home list down.
    let item = runtime
        .semantics_tree()
        .iter()
        .find(|n| n.label.as_deref() == Some("Item 2"))
        .expect("scroll item")
        .clone();
    let (x, y, w, h) = item.bounds;
    runtime
        .dispatch(Event::Scroll {
            x: (x + w / 2.0) as usize,
            y: (y + h / 2.0) as usize,
            delta: 200,
            horizontal_delta: 0,
        })
        .unwrap();
    runtime.render().unwrap();

    click(&mut runtime, ButtonId(10)); // Push Detail (rebuild records the offset)
    let scrolled = *scroll_snaps
        .lock()
        .unwrap()
        .last()
        .expect("offset recorded");
    assert!(scrolled > 0, "list scrolled before push: {scrolled}");
    assert!(preserve_label_present(&runtime, "DetailScreen"));
    assert!(
        !preserve_label_present(&runtime, "Item 0"),
        "offstage Home contributes no semantics"
    );
    assert!(
        runtime.focused_widget() != Some(&field_key),
        "offstage focus inactive"
    );
    click(&mut runtime, ButtonId(13)); // Pop back Home
    let restored_text = runtime
        .widget_state::<kairux::widgets::TextFieldState>(&field_key)
        .map(|state| state.controller().text().to_string());
    assert_eq!(restored_text.as_deref(), Some("hola"), "text preserved");
    assert_eq!(
        runtime.widget_state::<bool>(&check_key),
        Some(&true),
        "check preserved"
    );
    let restored_offset = *scroll_snaps
        .lock()
        .unwrap()
        .last()
        .expect("offset recorded");
    assert_eq!(restored_offset, scrolled, "scroll offset restored");
    assert_eq!(
        runtime.focused_widget(),
        focus_before_push.as_ref(),
        "focus restored to the pre-push destination"
    );
}

#[test]
fn repeated_route_values_have_independent_state() {
    let (mut runtime, _handle, _snaps) = preserve_runtime(4);
    runtime.render().unwrap();
    click(&mut runtime, ButtonId(10)); // Detail entry A
    let entry_a = preserve_home_entry(&runtime);
    click(&mut runtime, P_DCHECK);
    let key_a = preserve_scoped(&runtime, entry_a, "dcheck");
    assert_eq!(runtime.widget_state::<bool>(&key_a), Some(&true));

    click(&mut runtime, ButtonId(10)); // Detail entry B (same route value)
    let entry_b = preserve_home_entry(&runtime);
    assert_ne!(entry_a, entry_b);
    let key_b = preserve_scoped(&runtime, entry_b, "dcheck");
    assert_ne!(
        runtime.widget_state::<bool>(&key_b),
        Some(&true),
        "entry B starts unchecked"
    );

    click(&mut runtime, P_DCHECK); // check B too, then pop to A
    click(&mut runtime, ButtonId(13));
    assert_eq!(
        runtime.widget_state::<bool>(&key_a),
        Some(&true),
        "entry A state preserved independently"
    );
}

#[test]
fn preservation_bound_reclaims_evicted_entries() {
    // Bound 1: with a deep stack the home entry falls out
    // of the preserved window and its state is reclaimed.
    let (mut runtime, _handle, _snaps) = preserve_runtime(1);
    runtime.render().unwrap();
    let home_entry = preserve_home_entry(&runtime);
    let field_key = preserve_scoped(&runtime, home_entry, "pfield");
    click(&mut runtime, P_FIELD);
    preserve_type(&mut runtime, "deep");
    for _ in 0..3 {
        click(&mut runtime, ButtonId(10));
    }
    runtime.render().unwrap();
    assert!(
        runtime
            .widget_state::<kairux::widgets::TextFieldState>(&field_key)
            .is_none(),
        "evicted beyond the bound: state reclaimed while deep"
    );
    click(&mut runtime, ButtonId(16)); // To root
    let text = runtime
        .widget_state::<kairux::widgets::TextFieldState>(&field_key)
        .map(|state| state.controller().text().to_string());
    assert_eq!(text.as_deref(), Some(""), "evicted entry restarts empty");

    // Bound 4: same depth keeps home state.
    let (mut runtime, _handle, _snaps) = preserve_runtime(4);
    runtime.render().unwrap();
    let home_entry = preserve_home_entry(&runtime);
    let field_key = preserve_scoped(&runtime, home_entry, "pfield");
    click(&mut runtime, P_FIELD);
    preserve_type(&mut runtime, "deep");
    for _ in 0..3 {
        click(&mut runtime, ButtonId(10));
    }
    click(&mut runtime, ButtonId(16));
    let text = runtime
        .widget_state::<kairux::widgets::TextFieldState>(&field_key)
        .map(|state| state.controller().text().to_string());
    assert_eq!(text.as_deref(), Some("deep"), "within bound: preserved");
}

#[test]
fn scroll_restore_clamps_and_focus_fallback_is_safe() {
    let (mut runtime, _handle, scroll_snaps) = preserve_runtime(4);
    runtime.render().unwrap();
    let home_entry = preserve_home_entry(&runtime);
    let field_key = preserve_scoped(&runtime, home_entry, "pfield");
    click(&mut runtime, P_FIELD);
    preserve_type(&mut runtime, "x");

    let item = runtime
        .semantics_tree()
        .iter()
        .find(|n| n.label.as_deref() == Some("Item 2"))
        .expect("scroll item")
        .clone();
    let (x, y, w, h) = item.bounds;
    runtime
        .dispatch(Event::Scroll {
            x: (x + w / 2.0) as usize,
            y: (y + h / 2.0) as usize,
            delta: 400,
            horizontal_delta: 0,
        })
        .unwrap();
    runtime.render().unwrap();
    click(&mut runtime, ButtonId(15)); // Shrink (rebuild records the offset)
    let scrolled = *scroll_snaps.lock().unwrap().last().expect("offset");
    assert!(scrolled > 100);

    click(&mut runtime, ButtonId(10)); // Detail (home already shrunk above)
    click(&mut runtime, ButtonId(14)); // Hide the home field
    runtime
        .dispatch(Event::Resize {
            width: 393,
            height: 840,
            density: 2.75,
        })
        .unwrap();
    runtime.render().unwrap();
    click(&mut runtime, ButtonId(13)); // Pop home (field hidden, list shrunk)

    let restored = *scroll_snaps.lock().unwrap().last().expect("offset");
    assert!(
        restored < scrolled,
        "restored offset clamped: {restored} < {scrolled}"
    );
    assert_eq!(
        runtime.focused_widget(),
        None,
        "removed destination: safe focus fallback"
    );
    let _ = field_key;
}
