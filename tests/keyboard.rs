//! Phase 8.7.4: Runtime-level keyboard flow.
//!
//! These tests dispatch the `Event`s the Linux adapter
//! (`platforms/linux/keyboard.rs`) emits after translating Xlib —
//! i.e. they simulate translation without an X11 server. Real
//! reception (XIM/XLookupString) was validated separately in the
//! phase (C ABI/behavior probe, XSendEvent injection
//! on the gallery, and manual procedure); here we
//! pin the end-to-end contract: keystrokes →
//! TextInput/EditCommand/Focus → editor state.

#[path = "common/mod.rs"]
mod common;

use kairux::app::Application;
use kairux::editing::EditCommand;
use kairux::gallery::{GalleryApp, GalleryScreen};
use kairux::material::MaterialTheme;
use kairux::runtime::{Event, Runtime};
use kairux::widgets::{BuildContext, Column, SizedBox, TextField, TextFieldState, WidgetKey};
use kairux::{ButtonId, View};

fn config() -> kairux::app::AppConfig {
    common::config(400, 400)
}

fn key(name: &str) -> WidgetKey {
    WidgetKey::new("kb", name)
}

struct KbApp;

impl Application for KbApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        Column::new()
            .spacing(8)
            .child(
                TextField::new(key("a"), ButtonId(910))
                    .placeholder("Campo A")
                    .build(ctx),
            )
            .child(
                TextField::new(key("b"), ButtonId(911))
                    .initial("B")
                    .build(ctx),
            )
            .child(
                TextField::new(key("off"), ButtonId(912))
                    .initial("off")
                    .enabled(false)
                    .build(ctx),
            )
            .child(
                TextField::new(key("ro"), ButtonId(913))
                    .initial("Solo")
                    .readonly(true)
                    .build(ctx),
            )
            .build()
    }
}

fn find_point<A: Application>(runtime: &mut Runtime<A>, id: ButtonId) -> (usize, usize) {
    common::find_button_point(runtime, id)
}

fn click_field<A: Application>(runtime: &mut Runtime<A>, id: ButtonId) {
    let (x, y) = find_point(runtime, id);
    runtime.pointer_down(x, y);
    assert!(runtime.pointer_up(x, y));
    runtime.render().unwrap();
}

fn text_of<A: Application>(runtime: &Runtime<A>, name: &str) -> String {
    runtime
        .widget_state::<TextFieldState>(&key(name))
        .map(|s| s.controller().text().to_string())
        .unwrap_or_default()
}

fn type_text<A: Application>(runtime: &mut Runtime<A>, text: &str) {
    // One TextInput per confirmed keystroke, as the adapter emits.
    common::type_text(runtime, text);
    runtime.render().unwrap();
}

fn command<A: Application>(runtime: &mut Runtime<A>, command: EditCommand) {
    common::edit_command(runtime, command);
    runtime.render().unwrap();
}

struct WrappedMultilineApp;

impl Application for WrappedMultilineApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let field = TextField::new(key("wrapped"), ButtonId(914))
            .initial("abcdefghijklmno\nshort\nabcdefghijklmno")
            .multiline(true)
            .max_lines(6)
            .build(ctx);
        Column::new()
            .child(SizedBox::new().size(112, 160).child(field))
            .build()
    }
}

#[test]
fn wrapped_multiline_vertical_keys_use_rendered_caret_geometry() {
    let mut runtime = Runtime::new(config(), WrappedMultilineApp).unwrap();
    let (x, y) = find_point(&mut runtime, ButtonId(914));
    runtime.pointer_down(x + 70, y + 12);
    assert!(runtime.pointer_up(x + 70, y + 12));
    runtime.render().unwrap();
    let before = runtime
        .widget_state::<TextFieldState>(&key("wrapped"))
        .unwrap()
        .controller()
        .cursor();
    command(&mut runtime, EditCommand::MoveDown);
    let after = runtime
        .widget_state::<TextFieldState>(&key("wrapped"))
        .unwrap()
        .controller()
        .cursor();
    assert_ne!(
        before, after,
        "ArrowDown should move to the next visual line"
    );
    let preferred = runtime
        .widget_state::<TextFieldState>(&key("wrapped"))
        .unwrap()
        .controller()
        .preferred_visual_x();
    assert!(
        preferred.is_some(),
        "vertical movement stores its visual column"
    );
    command(&mut runtime, EditCommand::MoveDown);
    assert_eq!(
        runtime
            .widget_state::<TextFieldState>(&key("wrapped"))
            .unwrap()
            .controller()
            .preferred_visual_x(),
        preferred,
        "repeated vertical movement keeps the original visual column"
    );
    runtime.resize(360, 360).unwrap();
    runtime.render().unwrap();
    command(&mut runtime, EditCommand::MoveUp);
    assert_eq!(
        runtime
            .widget_state::<TextFieldState>(&key("wrapped"))
            .unwrap()
            .controller()
            .preferred_visual_x(),
        preferred,
        "resize recomputes line geometry without losing the desired column"
    );
    type_text(&mut runtime, "x");
    assert_eq!(
        runtime
            .widget_state::<TextFieldState>(&key("wrapped"))
            .unwrap()
            .controller()
            .preferred_visual_x(),
        None,
        "editing invalidates the previous vertical column"
    );
}

#[test]
fn gallery_mixed_arabic_multiline_editor_survives_resize_and_edit() {
    let cfg = common::config(480, 1400);
    let mut runtime =
        Runtime::new(cfg, GalleryApp::with_screen(GalleryScreen::EngineLabs)).unwrap();
    let (lab_x, lab_y) = find_point(&mut runtime, ButtonId(2106));
    runtime.pointer_down(lab_x, lab_y);
    assert!(runtime.pointer_up(lab_x, lab_y));
    runtime.render().unwrap();
    let key = WidgetKey::new("gallery-labs", "type-field");
    let (x, y) = find_point(&mut runtime, ButtonId(2601));
    runtime.pointer_down(x.saturating_add(60), y.saturating_add(12));
    assert!(runtime.pointer_up(x.saturating_add(60), y.saturating_add(12)));
    runtime.render().unwrap();
    command(&mut runtime, EditCommand::MoveDown);
    let preferred = runtime
        .widget_state::<TextFieldState>(&key)
        .unwrap()
        .controller()
        .preferred_visual_x();
    assert!(preferred.is_some());
    command(&mut runtime, EditCommand::ExtendSelectionDown);
    runtime.resize(420, 900).unwrap();
    runtime.render().unwrap();
    type_text(&mut runtime, "x");
    assert_eq!(
        runtime
            .widget_state::<TextFieldState>(&key)
            .unwrap()
            .controller()
            .preferred_visual_x(),
        None
    );
}

#[test]
fn typing_stream_moves_deletes_and_replaces_selection() {
    let mut runtime = Runtime::new(config(), KbApp).unwrap();
    click_field(&mut runtime, ButtonId(910));
    assert_eq!(runtime.focused_widget(), Some(&key("a")));

    for ch in ["H", "o", "l", "a"] {
        type_text(&mut runtime, ch);
    }
    assert_eq!(text_of(&runtime, "a"), "Hola");
    // Confirmed multibyte chunk (e.g. after a dead key).
    type_text(&mut runtime, "áé");
    assert_eq!(text_of(&runtime, "a"), "Holaáé");

    command(&mut runtime, EditCommand::MoveLeft);
    command(&mut runtime, EditCommand::MoveLeft);
    command(&mut runtime, EditCommand::Backspace);
    assert_eq!(
        text_of(&runtime, "a"),
        "Holáé",
        "deletes one scalar (the 'a'), not one byte"
    );
    command(&mut runtime, EditCommand::Delete);
    assert_eq!(
        text_of(&runtime, "a"),
        "Holé",
        "Delete deletes the next scalar (á)"
    );

    // Shift+→ ×2 then typing replaces the selection.
    command(&mut runtime, EditCommand::MoveStart);
    command(&mut runtime, EditCommand::ExtendSelectionRight);
    command(&mut runtime, EditCommand::ExtendSelectionRight);
    type_text(&mut runtime, "A");
    assert_eq!(text_of(&runtime, "a"), "Alé");

    // Ctrl+A (SelectAll) + typing: replaces everything.
    command(&mut runtime, EditCommand::SelectAll);
    type_text(&mut runtime, "Nuevo");
    assert_eq!(text_of(&runtime, "a"), "Nuevo");

    // The other field was untouched.
    assert_eq!(text_of(&runtime, "b"), "B");
}

#[test]
fn shift_home_end_extend_and_delete() {
    let mut runtime = Runtime::new(config(), KbApp).unwrap();
    click_field(&mut runtime, ButtonId(910));
    type_text(&mut runtime, "Canción");
    command(&mut runtime, EditCommand::ExtendSelectionStart);
    let selected = runtime
        .widget_state::<TextFieldState>(&key("a"))
        .map(|s| s.controller().selected_text().to_string())
        .unwrap_or_default();
    assert_eq!(
        selected, "Canción",
        "Shift+Home from the end selects everything"
    );
    command(&mut runtime, EditCommand::Backspace);
    assert_eq!(text_of(&runtime, "a"), "");

    type_text(&mut runtime, "áéíóú");
    command(&mut runtime, EditCommand::MoveStart);
    command(&mut runtime, EditCommand::ExtendSelectionEnd);
    command(&mut runtime, EditCommand::Delete);
    assert_eq!(
        text_of(&runtime, "a"),
        "",
        "Shift+End + Delete empties the field"
    );
}

#[test]
fn tab_skips_disabled_and_stops_at_last_escape_clears() {
    let mut runtime = Runtime::new(config(), KbApp).unwrap();
    click_field(&mut runtime, ButtonId(910));

    runtime.dispatch(Event::FocusNext).unwrap();
    runtime.render().unwrap();
    assert_eq!(runtime.focused_widget(), Some(&key("b")));
    command(&mut runtime, EditCommand::MoveEnd);
    type_text(&mut runtime, "!");
    assert_eq!(text_of(&runtime, "b"), "B!");
    assert_eq!(
        text_of(&runtime, "a"),
        "",
        "typing goes only to the focused destination"
    );

    // Next: skips the disabled field and reaches the read-only one.
    runtime.dispatch(Event::FocusNext).unwrap();
    runtime.render().unwrap();
    assert_eq!(runtime.focused_widget(), Some(&key("ro")));
    type_text(&mut runtime, "x");
    assert_eq!(
        text_of(&runtime, "ro"),
        "Solo",
        "read-only rejects insertion"
    );
    command(&mut runtime, EditCommand::MoveStart);

    // Last destination: no wrapping (8.7.1 policy kept).
    runtime.dispatch(Event::FocusNext).unwrap();
    runtime.render().unwrap();
    assert_eq!(runtime.focused_widget(), Some(&key("ro")));

    // Shift+Tab goes back, skipping the disabled field.
    runtime.dispatch(Event::FocusPrevious).unwrap();
    runtime.render().unwrap();
    assert_eq!(runtime.focused_widget(), Some(&key("b")));

    // Escape ⇒ FocusCleared: text no longer reaches any field.
    runtime.dispatch(Event::FocusCleared).unwrap();
    runtime.render().unwrap();
    assert_eq!(runtime.focused_widget(), None);
    let outcome = runtime.dispatch(Event::TextInput("z".to_string())).unwrap();
    assert_eq!(outcome, kairux::runtime::EventOutcome::default());
    assert_eq!(text_of(&runtime, "b"), "B!");
}

#[test]
fn keyboard_input_requires_window_focus_and_active_runtime() {
    let mut runtime = Runtime::new(config(), KbApp).unwrap();
    click_field(&mut runtime, ButtonId(910));
    type_text(&mut runtime, "a");

    // No window focus: neither text nor commands.
    runtime.set_window_focused(false);
    let outcome = runtime.dispatch(Event::TextInput("b".to_string())).unwrap();
    assert_eq!(outcome, kairux::runtime::EventOutcome::default());
    let outcome = runtime
        .dispatch(Event::EditCommand(EditCommand::Backspace))
        .unwrap();
    assert_eq!(outcome, kairux::runtime::EventOutcome::default());
    assert_eq!(text_of(&runtime, "a"), "a");
    runtime.set_window_focused(true);

    // Suspended: no editing; logical focus is kept.
    runtime.pause().unwrap();
    runtime.dispatch(Event::TextInput("b".to_string())).unwrap();
    assert_eq!(text_of(&runtime, "a"), "a");
    assert_eq!(runtime.focused_widget(), Some(&key("a")));
    runtime.resume().unwrap();
    type_text(&mut runtime, "b");
    assert_eq!(text_of(&runtime, "a"), "ab");

    // No-op operation (Backspace at start) requests no render:
    // the Linux host does not repaint after a rejected keystroke.
    command(&mut runtime, EditCommand::MoveStart);
    let outcome = runtime
        .dispatch(Event::EditCommand(EditCommand::Backspace))
        .unwrap();
    assert_eq!(outcome, kairux::runtime::EventOutcome::default());
    assert_eq!(text_of(&runtime, "a"), "ab");
}

#[test]
fn clipboard_copy_cut_paste_through_registered_provider() {
    use std::sync::{Arc, Mutex};

    use kairux::editing::{Clipboard, ClipboardService};
    use kairux::runtime::{KeyChord, KeyCode, KeyModifiers};

    struct TestClipboard {
        text: Mutex<Option<String>>,
    }
    impl Clipboard for TestClipboard {
        fn set_text(&self, text: &str) {
            *self.text.lock().unwrap() = Some(text.to_string());
        }
        fn get_text(&self) -> Option<String> {
            self.text.lock().unwrap().clone()
        }
    }

    fn chord(code: KeyCode) -> Event {
        Event::Key {
            chord: KeyChord {
                code,
                modifiers: KeyModifiers {
                    control: true,
                    ..KeyModifiers::default()
                },
            },
        }
    }

    let provider = Arc::new(TestClipboard {
        text: Mutex::new(None),
    });
    let mut runtime = Runtime::new(config(), KbApp).unwrap();
    runtime.provide_service(Arc::new(ClipboardService(provider.clone())));

    click_field(&mut runtime, ButtonId(910));
    type_text(&mut runtime, "hola");
    command(&mut runtime, EditCommand::SelectAll);

    // Ctrl+C copies the selection without editing.
    runtime.dispatch(chord(KeyCode::Char('c'))).unwrap();
    runtime.render().unwrap();
    assert_eq!(provider.get_text().as_deref(), Some("hola"));
    assert_eq!(text_of(&runtime, "a"), "hola");

    // Ctrl+X copies and removes the selection.
    runtime.dispatch(chord(KeyCode::Char('x'))).unwrap();
    runtime.render().unwrap();
    assert_eq!(provider.get_text().as_deref(), Some("hola"));
    assert_eq!(text_of(&runtime, "a"), "");

    // Ctrl+V pastes the provider text at the cursor.
    provider.set_text("¡pegado!");
    runtime.dispatch(chord(KeyCode::Char('v'))).unwrap();
    runtime.render().unwrap();
    assert_eq!(text_of(&runtime, "a"), "¡pegado!");

    // Readonly field: copy works, cut cannot delete.
    click_field(&mut runtime, ButtonId(913));
    command(&mut runtime, EditCommand::SelectAll);
    runtime.dispatch(chord(KeyCode::Char('x'))).unwrap();
    runtime.render().unwrap();
    assert_eq!(provider.get_text().as_deref(), Some("Solo"));
    assert_eq!(text_of(&runtime, "ro"), "Solo");
}

#[test]
fn clipboard_chords_are_inert_without_provider() {
    use kairux::runtime::{KeyChord, KeyCode, KeyModifiers};

    let mut runtime = Runtime::new(config(), KbApp).unwrap();
    click_field(&mut runtime, ButtonId(910));
    type_text(&mut runtime, "hola");
    command(&mut runtime, EditCommand::SelectAll);
    for ch in ['c', 'x', 'v'] {
        runtime
            .dispatch(Event::Key {
                chord: KeyChord {
                    code: KeyCode::Char(ch),
                    modifiers: KeyModifiers {
                        control: true,
                        ..KeyModifiers::default()
                    },
                },
            })
            .unwrap();
        runtime.render().unwrap();
    }
    // Historical behavior: no provider, no clipboard
    // effect, and the control chords never insert text.
    assert_eq!(text_of(&runtime, "a"), "hola");
}
