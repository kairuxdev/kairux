//! Phase 8.7.2: TextEditingController, selection, and
//! UTF-8/UTF-16 conversions. Offsets are bytes on `char` boundaries.

#[path = "common/mod.rs"]
mod common;

use common::find_button_point as find_point;
use kairux::app::{AppConfig, Application};
use kairux::editing::{
    EditError, TextEditingController, clamp_to_boundary, is_valid_offset, scalar_count,
    utf8_offset_to_utf16, utf16_len, utf16_offset_to_utf8,
};
use kairux::gallery::{GalleryApp, GalleryScreen};
use kairux::material::MaterialTheme;
use kairux::runtime::Runtime;
use kairux::widgets::{BuildContext, Focusable, Text, WidgetKey};
use kairux::{ButtonId, View};

fn assert_invariants(c: &TextEditingController) {
    let text = c.text();
    let sel = c.selection();
    assert!(is_valid_offset(text, sel.anchor()), "anchor on a boundary");
    assert!(is_valid_offset(text, sel.focus()), "focus on a boundary");
    assert!(sel.start() <= sel.end() && sel.end() <= text.len());
    assert_eq!(c.selected_text(), &text[sel.start()..sel.end()]);
}

#[test]
fn empty_and_ascii_basics() {
    let mut c = TextEditingController::new();
    assert!(c.is_empty());
    assert_eq!(c.cursor(), 0);
    assert!(!c.delete_backward());
    assert!(!c.delete_forward());
    assert!(!c.move_left());
    assert!(c.insert_text("hola"));
    assert_eq!(c.text(), "hola");
    assert_eq!(c.cursor(), 4);
    assert!(c.move_left());
    assert_eq!(c.cursor(), 3);
    assert!(c.delete_forward());
    assert_eq!(c.text(), "hol");
    assert_invariants(&c);
}

#[test]
fn accents_multibyte_and_scalars_vs_graphemes() {
    // "áé" = 2 scalars, 4 bytes. "e" + combining U+0301 = 2 scalars
    // but 1 grapheme: the API works by scalars (documented).
    let mut c = TextEditingController::with_text("áé");
    assert_eq!(c.len_bytes(), 4);
    assert_eq!(scalar_count(c.text()), 2);
    assert_eq!(c.cursor(), 4, "cursor at end after with_text");
    assert!(c.delete_backward());
    assert_eq!(c.text(), "á");
    assert_eq!(c.cursor(), 2);

    let combining = "e\u{301}";
    assert_eq!(scalar_count(combining), 2, "2 scalars");
    let mut c = TextEditingController::with_text(combining);
    assert!(c.move_left());
    assert_eq!(
        c.cursor(),
        0,
        "cursor moves by grapheme cluster, not scalar"
    );
    assert!(!c.delete_backward(), "nothing before the cluster to delete");
    assert_eq!(
        c.text(),
        combining,
        "cluster is never split by ordinary editing"
    );
    assert_invariants(&c);
}

#[test]
fn four_byte_and_emoji_sequences_by_scalar() {
    // 😀 = U+1F600 (4 bytes, 2 UTF-16 units, 1 scalar).
    // ZWJ family: 👨‍👩‍👧 = 3 people + 2 ZWJ = 5 scalars.
    let mut c = TextEditingController::with_text("a😀b");
    assert_eq!(c.len_bytes(), 6);
    assert_eq!(scalar_count(c.text()), 3);
    assert_eq!(utf16_len(c.text()), 4);
    assert!(c.move_left());
    assert_eq!(c.cursor(), 5);
    assert!(c.move_left());
    assert_eq!(c.cursor(), 1, "skips the whole 4-byte scalar");
    assert!(c.delete_forward());
    assert_eq!(c.text(), "ab");
    assert_invariants(&c);

    let family = "👨‍👩‍👧";
    assert_eq!(scalar_count(family), 5);
    assert_eq!(
        kairux::editing::grapheme_boundaries(family),
        vec![0, family.len()],
        "the ZWJ sequence is a single extended grapheme cluster"
    );
    let mut c = TextEditingController::with_text(family);
    assert_eq!(c.cursor(), family.len());
    let mut steps = 0;
    while c.move_left() {
        steps += 1;
    }
    assert_eq!(steps, 1, "one grapheme step crosses the whole ZWJ sequence");
    assert_eq!(c.cursor(), 0);
}

#[test]
fn selection_directions_and_replacement() {
    let mut c = TextEditingController::with_text("abcdef");
    // Backward selection (anchor > focus).
    assert!(c.set_selection(4, 1).unwrap());
    assert!(!c.selection().is_collapsed());
    assert_eq!(c.selection().start(), 1);
    assert_eq!(c.selection().end(), 4);
    assert_eq!(c.cursor(), 1, "cursor at the focus end");
    assert_eq!(c.selected_text(), "bcd");
    // Insert replaces the whole selection.
    assert!(c.insert_text("XY"));
    assert_eq!(c.text(), "aXYef");
    assert_eq!(c.cursor(), 3);
    assert!(c.selection().is_collapsed());

    // Backspace with selection deletes the whole selection.
    assert!(c.set_selection(0, 3).unwrap());
    assert!(c.delete_backward());
    assert_eq!(c.text(), "ef");
    assert_eq!(c.cursor(), 0);

    // Forward delete with selection too.
    assert!(c.set_selection(0, 2).unwrap());
    assert!(c.delete_forward());
    assert!(c.is_empty());
    assert_invariants(&c);
}

#[test]
fn invalid_offsets_error_without_mutation() {
    let mut c = TextEditingController::with_text("áé"); // bytes 0,2,4
    let before = c.text().to_string();
    assert_eq!(
        c.set_cursor(1),
        Err(EditError::NotCharBoundary { offset: 1 })
    );
    assert_eq!(
        c.set_cursor(99),
        Err(EditError::InvalidOffset { offset: 99 })
    );
    assert_eq!(
        c.set_selection(0, 3),
        Err(EditError::NotCharBoundary { offset: 3 })
    );
    assert_eq!(c.text(), before, "no mutation after errors");
    assert_eq!(c.cursor(), 4, "cursor intact");

    // Clamped variant: drops to the previous boundary.
    assert!(c.set_cursor_clamped(3));
    assert_eq!(c.cursor(), 2);
    assert!(!c.set_cursor_clamped(2));
    assert!(c.set_cursor_clamped(999));
    assert_eq!(c.cursor(), 4);
}

#[test]
fn no_op_operations_report_false() {
    let mut c = TextEditingController::new();
    assert!(!c.set_cursor(0).unwrap());
    assert!(!c.select_all());
    assert!(!c.clear());
    assert!(!c.move_end());
    assert!(c.insert_text("x"));
    assert!(!c.move_end(), "already at the end");
    assert!(!c.set_text("x"), "same content: no change");
    assert!(c.set_text("xy"));
    assert_eq!(c.cursor(), 2, "set_text collapses to the end");
    assert!(c.clear());
    assert!(!c.clear());
    assert_invariants(&c);
}

#[test]
fn utf16_conversions_and_surrogate_split() {
    let text = "aé😀b"; // bytes: a0 é1-2 😀3-6 b7 ; utf16: a0 é1 😀2-3 b4
    assert_eq!(utf16_len(text), 5);
    for (byte, u16pos) in [(0usize, 0usize), (1, 1), (3, 2), (7, 4), (8, 5)] {
        assert_eq!(utf8_offset_to_utf16(text, byte).unwrap(), u16pos);
        assert_eq!(utf16_offset_to_utf8(text, u16pos).unwrap(), byte);
    }
    // Inside 😀's surrogate pair (utf16 3): explicit error.
    assert_eq!(
        utf16_offset_to_utf8(text, 3),
        Err(EditError::SurrogateSplit {
            utf16_offset: 3,
            byte_offset: 3
        })
    );
    assert_eq!(
        utf16_offset_to_utf8(text, 99),
        Err(EditError::InvalidUtf16Offset {
            offset: 99,
            len_utf16: 5
        })
    );
    assert_eq!(
        utf8_offset_to_utf16(text, 4),
        Err(EditError::NotCharBoundary { offset: 4 })
    );
    assert_eq!(
        utf8_offset_to_utf16(text, 50),
        Err(EditError::InvalidOffset { offset: 50 })
    );
    // Roundtrip at every boundary.
    for (byte, _) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        let u16pos = utf8_offset_to_utf16(text, byte).unwrap();
        assert_eq!(utf16_offset_to_utf8(text, u16pos).unwrap(), byte);
    }
    assert_eq!(clamp_to_boundary(text, 5), 3);
    assert_eq!(clamp_to_boundary(text, 999), 8);
}

#[test]
fn deterministic_operation_sequence_keeps_invariants() {
    // Simple deterministic LCG over mixed operations.
    let pool = ["a", "á", "😀", "xy", "é", ""];
    let mut c = TextEditingController::with_text("inicio");
    let mut state: u64 = 0x853c49e6748fea9b;
    let mut next = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as usize
    };
    for _ in 0..600 {
        match next() % 9 {
            0 => {
                let s = pool[next() % pool.len()];
                let _ = c.insert_text(s);
            }
            1 => {
                let _ = c.delete_backward();
            }
            2 => {
                let _ = c.delete_forward();
            }
            3 => {
                let _ = c.move_left();
            }
            4 => {
                let _ = c.move_right();
            }
            5 => {
                let _ = c.move_start();
            }
            6 => {
                let _ = c.move_end();
            }
            7 => {
                let _ = c.select_all();
            }
            _ => {
                let len = c.len_bytes();
                let a = clamp_to_boundary(c.text(), next() % (len + 2));
                let b = clamp_to_boundary(c.text(), next() % (len + 2));
                let _ = c.set_selection(a, b);
            }
        }
        assert_invariants(&c);
        // Every boundary conversion must roundtrip.
        let cursor_u16 = utf8_offset_to_utf16(c.text(), c.cursor()).unwrap();
        assert_eq!(
            utf16_offset_to_utf8(c.text(), cursor_u16).unwrap(),
            c.cursor()
        );
    }
}

#[test]
fn composing_replaced_and_commit_no_duplication() {
    let mut c = TextEditingController::new();
    assert!(c.set_composing_text("Ho", 1));
    assert_eq!(c.text(), "Ho");
    assert_eq!(c.composing_text(), Some("Ho"));
    assert_eq!(c.cursor(), 2);
    // replace composition
    assert!(c.set_composing_text("Hol", 1));
    assert_eq!(c.text(), "Hol");
    assert_eq!(c.composing_text(), Some("Hol"));
    // commit replaces composition, no duplication
    assert!(c.commit_text("Hola", 1));
    assert_eq!(c.text(), "Hola");
    assert_eq!(c.composing_range(), None);
    assert_eq!(c.cursor(), 4);
    // commit with no composition replaces selection
    c.set_selection(0, 4).unwrap();
    assert!(c.commit_text("á", 1));
    assert_eq!(c.text(), "á");
    assert_eq!(c.cursor(), "á".len());
    assert_invariants(&c);
}

#[test]
fn finish_vs_cancel_composing() {
    let mut c = TextEditingController::with_text("Hola");
    c.set_cursor(4).unwrap();
    assert!(c.set_composing_text(" mundo", 1));
    assert_eq!(c.text(), "Hola mundo");
    assert!(c.finish_composing_text());
    assert_eq!(c.text(), "Hola mundo");
    assert!(c.composing_range().is_none());
    // cancel removes composing content
    assert!(c.set_composing_text(" X", 1));
    assert_eq!(c.text(), "Hola mundo X");
    assert!(c.cancel_composing_text());
    assert_eq!(c.text(), "Hola mundo");
    assert_eq!(c.cursor(), "Hola mundo".len());
    assert_invariants(&c);
}

#[test]
fn android_new_cursor_position_semantics() {
    let mut c = TextEditingController::new();
    // >0: 1 => right after the inserted text
    c.commit_text("abc", 1);
    assert_eq!(c.cursor(), 3);
    c.clear();
    // <=0: 0 => start of inserted text, -1 => one UTF-16 unit before the start
    c.commit_text("abc", 0);
    assert_eq!(c.cursor(), 0);
    c.clear();
    c.commit_text("abc", -1);
    assert_eq!(c.cursor(), 0); // clamp to start
    c.clear();
    // with multibyte character (é = 2 bytes, 1 utf16)
    c.commit_text("aé😀b", 1);
    assert_eq!(c.cursor(), c.text().len());
    c.clear();
    c.commit_text("aé😀b", 0);
    assert_eq!(c.cursor(), 0);
    assert_invariants(&c);
}

#[test]
fn delete_surrounding_utf16_and_codepoints() {
    let mut c = TextEditingController::with_text("aé😀b");
    // cursor at end (after b), collapsed selection
    assert_eq!(c.cursor(), c.text().len());
    // delete 1 utf16 unit before selection start: 'b'
    assert!(c.delete_surrounding_text_utf16(1, 0));
    assert_eq!(c.text(), "aé😀");
    // delete 😀 (2 utf16 units) before
    assert!(c.delete_surrounding_text_utf16(2, 0));
    assert_eq!(c.text(), "aé");
    // deleting 1 unit inside surrogate pair should adjust (no divide scalar) => no-op
    let mut c2 = TextEditingController::with_text("😀");
    c2.set_cursor(c2.text().len()).unwrap();
    let changed = c2.delete_surrounding_text_utf16(1, 0);
    assert!(!changed);
    assert_eq!(c2.text(), "😀");
    assert_invariants(&c2);

    // Android semantics: does not remove the selection, only the outline.
    let mut csel = TextEditingController::with_text("abcd");
    csel.set_selection(1, 3).unwrap(); // selects "bc"
    assert!(csel.delete_surrounding_text_utf16(1, 1)); // deletes 'a' and 'd'
    assert_eq!(csel.text(), "bc");
    assert_eq!(csel.selected_text(), "bc");
    assert_invariants(&csel);

    let mut c3 = TextEditingController::with_text("a😀b");
    c3.set_cursor(1).unwrap(); // after 'a'
    assert!(c3.delete_surrounding_text_in_code_points(0, 1));
    assert_eq!(c3.text(), "ab");
    assert_invariants(&c3);
}

#[test]
fn selection_utf16_roundtrip() {
    let mut c = TextEditingController::with_text("aé😀");
    c.set_selection_utf16(0, 2).unwrap(); // a + é
    let (s, e) = c.selection_utf16();
    assert_eq!((s, e), (0, 2));
    assert_eq!(c.selected_text(), "aé");
    assert_invariants(&c);
}

// --- StateStore + Focus integration ---

fn config() -> AppConfig {
    "width = 400\nheight = 400\ntheme = light\nfont = roboto"
        .parse()
        .unwrap()
}

struct EditorsApp {
    show_b: bool,
    reverse: bool,
}

impl Application for EditorsApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let mut column = kairux::widgets::Column::new().spacing(8);
        let names: Vec<&str> = if self.reverse {
            vec!["b", "a"]
        } else {
            vec!["a", "b"]
        };
        for name in names {
            if name == "b" && !self.show_b {
                continue;
            }
            let key = WidgetKey::new("editors", name);
            let base = if name == "a" { 801 } else { 821 };
            let text = ctx
                .state::<TextEditingController>(&key, || {
                    TextEditingController::with_text(format!("Hola {name}"))
                })
                .text()
                .to_string();
            ctx.bind_button(
                ButtonId(base),
                key.clone(),
                |c: &mut TextEditingController| c.insert_text("!"),
            );
            ctx.bind_button(
                ButtonId(base + 1),
                key.clone(),
                |c: &mut TextEditingController| c.delete_backward(),
            );
            column = column.child(
                kairux::widgets::Column::new()
                    .spacing(4)
                    .child(Text::new(text))
                    .child(
                        kairux::widgets::Row::new()
                            .spacing(6)
                            .child(kairux::Button::new("Insertar !").id(ButtonId(base)))
                            .child(kairux::Button::new("Borrar").id(ButtonId(base + 1))),
                    ),
            );
        }
        column
            .child(
                Focusable::new(WidgetKey::new("focus", "ed"))
                    .child(Text::new("Zona enfocable"))
                    .build(ctx),
            )
            .build()
    }

    fn on_click(&mut self, id: ButtonId) {
        match id {
            ButtonId(90) => self.show_b = !self.show_b,
            ButtonId(91) => self.reverse = !self.reverse,
            _ => {}
        }
    }
}

fn click<A: Application>(runtime: &mut Runtime<A>, id: ButtonId) {
    let (x, y) = find_point(runtime, id);
    runtime.pointer_down(x, y);
    assert!(runtime.pointer_up(x, y));
    runtime.render().unwrap();
}

fn editor_text(runtime: &Runtime<EditorsApp>, name: &str) -> Option<String> {
    runtime
        .widget_state::<TextEditingController>(&WidgetKey::new("editors", name))
        .map(|c| c.text().to_string())
}

#[test]
fn editors_persist_independently_and_follow_keys_on_reorder() {
    let mut runtime = Runtime::new(
        config(),
        EditorsApp {
            show_b: true,
            reverse: false,
        },
    )
    .unwrap();
    click(&mut runtime, ButtonId(801));
    assert_eq!(editor_text(&runtime, "a").as_deref(), Some("Hola a!"));
    assert_eq!(editor_text(&runtime, "b"), Some("Hola b".to_string()));
    assert_ne!(editor_text(&runtime, "a"), editor_text(&runtime, "b"));

    // Reordering by key does not swap contents.
    runtime
        .update(|app| {
            app.reverse = true;
            true
        })
        .unwrap();
    runtime.flush().unwrap();
    assert_eq!(editor_text(&runtime, "a").as_deref(), Some("Hola a!"));

    // Suspension keeps both.
    runtime.pause().unwrap();
    runtime.resume().unwrap();
    assert_eq!(editor_text(&runtime, "a").as_deref(), Some("Hola a!"));
}

#[test]
fn removing_editor_frees_state_and_focus_is_not_transferred() {
    let mut runtime = Runtime::new(
        config(),
        EditorsApp {
            show_b: true,
            reverse: false,
        },
    )
    .unwrap();
    // Focus the zone and check requesting editor b's focus works.
    assert!(
        runtime
            .request_focus(&WidgetKey::new("focus", "ed"))
            .unwrap()
    );
    runtime.flush().unwrap();

    // Hide editor b: its state is freed on rebuild.
    runtime
        .update(|app| {
            app.show_b = false;
            true
        })
        .unwrap();
    runtime.flush().unwrap();
    assert_eq!(editor_text(&runtime, "b"), None);
    // Logical focus (in "ed", still present) is not transferred.
    assert_eq!(runtime.focused_widget().map(|k| k.name()), Some("ed"));

    // Reinsert b: fresh content from its initial.
    runtime
        .update(|app| {
            app.show_b = true;
            true
        })
        .unwrap();
    runtime.flush().unwrap();
    assert_eq!(editor_text(&runtime, "b"), Some("Hola b".to_string()));
}

#[test]
fn gallery_editors_are_real_and_independent() {
    let config: AppConfig = "width = 640\nheight = 1100\ntheme = light\nfont = roboto"
        .parse()
        .unwrap();
    let mut runtime = Runtime::new(config, GalleryApp::new()).unwrap();
    click(&mut runtime, GalleryScreen::FocusInput.nav_id());
    // Screen scroll to the editors (they sit after the
    // destinations): progressive, without assuming the exact height of the
    // previous sections.
    fn try_find<A: Application>(runtime: &mut Runtime<A>, id: ButtonId) -> Option<(usize, usize)> {
        let (width, height) = runtime.dimensions();
        for y in 0..height {
            for x in 0..width {
                runtime.pointer_down(x, y);
                if runtime.pressed_button() == Some(id) {
                    runtime.pointer_cancel();
                    return Some((x, y));
                }
            }
        }
        None
    }
    let mut point = None;
    for _ in 0..10 {
        if let Some(p) = try_find(&mut runtime, ButtonId(802)) {
            point = Some(p);
            break;
        }
        runtime
            .dispatch(kairux::runtime::Event::Scroll {
                x: 320,
                y: 500,
                delta: 350,
                horizontal_delta: 0,
            })
            .unwrap();
        runtime.render().unwrap();
    }
    let (x, y) = point.expect("button 802 not found after scrolling the screen");
    runtime.pointer_down(x, y);
    assert!(runtime.pointer_up(x, y));
    runtime.render().unwrap();
    let key_a = WidgetKey::new("editors", "a");
    let text_a = runtime
        .widget_state::<TextEditingController>(&key_a)
        .map(|c| c.text().to_string())
        .unwrap_or_default();
    assert!(
        text_a.contains('á'),
        "editor A received the accent: {text_a}"
    );
    let text_b = runtime
        .widget_state::<TextEditingController>(&WidgetKey::new("editors", "b"))
        .map(|c| c.text().to_string())
        .unwrap_or_default();
    assert!(!text_b.contains('á'), "editor B was untouched: {text_b}");
}

#[test]
fn extend_selection_start_and_end_keep_anchor() {
    // Phase 8.7.4: Shift+Home/Shift+End via the Linux adapter.
    let mut c = TextEditingController::with_text("áéíóú");
    // Cursor at end (with with_text): extending to start selects everything.
    assert!(c.extend_selection_start());
    assert_eq!(c.selection().anchor(), c.text().len());
    assert_eq!(c.selection().focus(), 0);
    assert_eq!(c.selected_text(), "áéíóú");
    // No change if focus is already at the start.
    assert!(!c.extend_selection_start());
    // Collapsing back to the end collapses the extension.
    assert!(c.extend_selection_end());
    assert!(c.selection().is_collapsed());
    assert_eq!(c.cursor(), c.text().len());
    assert_invariants(&c);

    let mut c = TextEditingController::with_text("Hola");
    assert!(c.move_start());
    assert!(c.extend_selection_end());
    assert_eq!(c.selection().anchor(), 0);
    assert_eq!(c.selection().focus(), 4);
    assert_eq!(c.selected_text(), "Hola");
    assert!(!c.extend_selection_end(), "already at the end");
    // Extending to the start from there leaves an empty selection at 0.
    assert!(c.extend_selection_start());
    assert_eq!(c.selection().start(), 0);
    assert_eq!(c.selection().end(), 0);
    assert_invariants(&c);
}

#[test]
fn line_navigation_preserves_scalar_column() {
    // Lines: "abcd" (0..4), "xy" (5..7), "w12345" (8..14).
    let mut c = TextEditingController::with_text("abcd\nxy\nw12345");
    c.set_cursor(11).unwrap(); // line 3, column 3
    assert!(c.move_up());
    assert_eq!(c.cursor(), 7, "line 2 has only 2 scalars: clamp to its end");
    assert!(c.move_up());
    assert_eq!(c.cursor(), 2, "line 1 column 2 preserved");
    assert!(c.move_up());
    assert_eq!(c.cursor(), 0, "first line: up goes to line start");
    assert!(!c.move_up(), "already at document start");
    assert!(c.move_down());
    assert_eq!(c.cursor(), 5, "down keeps column 0");
    assert!(c.move_down());
    assert_eq!(c.cursor(), 8);
    assert!(c.move_down());
    assert_eq!(c.cursor(), 14, "last line: down goes to line end");
    assert!(!c.move_down());
    assert_invariants(&c);
}

#[test]
fn line_navigation_handles_utf8_and_crlf() {
    // Multibyte scalars count as one column each.
    let mut c = TextEditingController::with_text("áé\nxy");
    c.set_cursor(4).unwrap(); // after "áé", column 2
    assert!(c.move_down());
    assert_eq!(c.cursor(), 7, "column 2 on line 2 (bytes, not chars)");
    assert!(c.move_up());
    assert_eq!(c.cursor(), 4);

    // CRLF: line end excludes the CR.
    let mut c = TextEditingController::with_text("ab\r\ncd");
    assert_eq!(c.line_end_of(0), 2);
    assert_eq!(c.line_start_of(5), 4);
    c.set_cursor(1).unwrap();
    assert!(c.move_down());
    assert_eq!(c.cursor(), 5, "column 1 on second line");

    // Extend selection vertically keeps the anchor.
    let mut c = TextEditingController::with_text("abcd\nxy\nw12345");
    c.set_cursor(11).unwrap();
    assert!(c.extend_selection_up());
    assert_eq!(c.selection().anchor(), 11);
    assert_eq!(c.selection().focus(), 7);
    assert!(c.insert_newline());
    assert_eq!(c.text(), "abcd\nxy\n345");
    assert_invariants(&c);
}

#[test]
fn multiline_geometry_cursor_hit_and_selection() {
    use kairux::editing::{MultilineTextGeometry, layout_geometry};
    use kairux::typography::{FontManager, TextStyle};
    let fonts = FontManager::with_builtin_fonts().unwrap();
    let style = TextStyle::new(16.0);
    let family = kairux::FontFamily::default();
    let g0 = layout_geometry(&fonts, &family, "abc", &style).unwrap();
    let g1 = layout_geometry(&fonts, &family, "de", &style).unwrap();
    let line_height = g0.height().max(1.0);
    let geo =
        MultilineTextGeometry::new(vec![g0.clone(), g1.clone()], vec![0, 4], line_height, 200.0);
    assert_eq!(geo.line_count(), 2);
    assert_eq!(geo.line_of(0), 0);
    assert_eq!(geo.line_of(4), 1);
    // Cursor at start of line 2 / middle of line 1.
    assert_eq!(geo.cursor_position(4), (0.0, line_height));
    let (x1, y1) = geo.cursor_position(1);
    assert!(x1 > 0.0 && y1 == 0.0);
    // Hit testing round-trips through cursor positions.
    assert_eq!(geo.offset_at(0.0, line_height + 1.0), 4);
    assert_eq!(geo.offset_at(x1, 1.0), 1);
    // Selection spanning both lines yields two rects.
    let rects = geo.selection_rects(1, 5);
    assert_eq!(rects.len(), 2);
    assert_eq!(rects[0].1, 0.0);
    assert!(rects[0].2 > 0.0, "first line segment has width");
    assert_eq!(rects[1].1, line_height);
    assert!(rects[1].2 > 0.0, "second line segment has width");
    let _ = (g0, g1);
}

#[test]
fn canvas_draw_text_renders_glyphs() {
    use kairux::widgets::{Custom, Widget};
    use kairux::{Color, CustomPaint, Frame, PaintSink, Point};
    struct TextPaint;
    impl CustomPaint for TextPaint {
        fn measure(&self) -> (usize, usize) {
            (200, 60)
        }
        fn paint(&self, canvas: &mut dyn PaintSink) {
            canvas.draw_text(
                "Hola",
                Point::new(10.0, 10.0),
                &kairux::TextStyle::new(20.0),
                &kairux::FontFamily::default(),
                Color(240, 240, 240),
            );
        }
    }
    let view = Custom::from_paint(TextPaint).build();
    let mut frame = Frame::new(200, 60, Color(10, 10, 10)).unwrap();
    frame.render(&view).unwrap();
    let lit = frame
        .pixels()
        .iter()
        .filter(|p| p.0 > 120 && p.1 > 120)
        .count();
    assert!(lit > 50, "draw_text must rasterize glyphs, lit={lit}");
}

#[test]
fn grapheme_segmentation_matches_unicode_15_conformance_fixture() {
    // Every case from the official GraphemeBreakTest-15.0.0
    // (tests/fixtures/grapheme_break_test.txt): `÷` marks a
    // break, `×` joins. This is the UAX #29 conformance gate
    // for the pinned Unicode 15.0 property tables.
    let fixture = include_str!("fixtures/grapheme_break_test.txt");
    let mut cases = 0usize;
    for line in fixture.lines() {
        let body = line.split('#').next().unwrap_or("").trim();
        if body.is_empty() {
            continue;
        }
        let mut text = String::new();
        let mut expected: Vec<usize> = Vec::new();
        for token in body.split_whitespace() {
            if token == "÷" {
                expected.push(text.len());
            } else if token == "×" {
                continue;
            } else {
                let cp = u32::from_str_radix(token, 16).expect("hex code point");
                let ch = char::from_u32(cp)
                    .unwrap_or_else(|| panic!("fixture code point {cp:X} is not a valid scalar"));
                text.push(ch);
            }
        }
        assert_eq!(
            kairux::editing::grapheme_boundaries(&text),
            expected,
            "segmentation mismatch for {body}"
        );
        cases += 1;
    }
    assert!(
        cases > 500,
        "fixture should contain the full 15.0 suite, got {cases}"
    );
}

#[test]
fn multiline_geometry_round_trips_offsets() {
    // TYP-08: per-line geometry built from a whole layout must
    // use line-local offsets so cursor/hit-test round-trip on
    // every line, including blank-line and CRLF cases.
    use kairux::widgets::WidgetKey;
    let _ = WidgetKey::root("geometry");
    let fonts = kairux::typography::FontManager::with_builtin_fonts().unwrap();
    let style = kairux::TextStyle::new(16.0);
    let config = kairux::typography::LayoutConfig::new().wrap(kairux::typography::TextWrap::None);
    for text in ["ab\ncd\n\nef", "one\r\ntwo\nthree"] {
        let managed = fonts
            .layout(
                &kairux::typography::FontFamily::Roboto,
                text,
                &style,
                &config,
            )
            .unwrap();
        let geo = kairux::editing::MultilineTextGeometry::from_layout_result(&managed.layout, text);
        assert!(geo.line_count() >= 3, "lines for {text:?}");
        // Every grapheme boundary round-trips cursor -> offset
        // (intra-cluster offsets like mid-CRLF have no distinct
        // visual position by definition).
        let offsets = kairux::editing::grapheme_boundaries(text);
        for off in offsets {
            let (x, y) = geo.cursor_position(off);
            assert_eq!(geo.offset_at(x, y), off, "round trip at {off} in {text:?}");
        }
        // Selection across lines yields one rect per touched line.
        let rects = geo.selection_rects(0, text.len());
        assert_eq!(
            rects.len(),
            geo.line_count(),
            "full selection spans all lines"
        );
    }
}
