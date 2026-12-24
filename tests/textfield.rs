//! Phase 8.7.3: TextField, typographic geometry, and editing events.

use std::time::{Duration, Instant};

use kairux::app::{AppConfig, Application};
use kairux::editing::{EditCommand, EditEvent, layout_geometry, scalar_count};
use kairux::gallery::{GalleryApp, GalleryScreen};
use kairux::material::MaterialTheme;
use kairux::runtime::{Event, PointerButton, Runtime};
use kairux::typography::FontManager;
use kairux::widgets::{
    BuildContext, Column, SizedBox, Text, TextField, TextFieldState, VerticalScroll, WidgetKey,
};
use kairux::{Button, ButtonId, Color, FontFamily, ScrollId, TextStyle, View};

const CURSOR: Color = Color(30, 100, 220);
const SELECTION_BG: Color = Color(170, 205, 255);

fn count_color<A: Application>(runtime: &Runtime<A>, color: Color) -> usize {
    runtime
        .frame()
        .pixels()
        .iter()
        .filter(|&&p| p == color)
        .count()
}

fn config() -> AppConfig {
    "width = 400\nheight = 400\ntheme = light\nfont = roboto"
        .parse()
        .unwrap()
}

fn key(name: &str) -> WidgetKey {
    WidgetKey::new("tf", name)
}

fn find_point<A: Application>(runtime: &mut Runtime<A>, id: ButtonId) -> (usize, usize) {
    let (width, height) = runtime.dimensions();
    for y in 0..height {
        for x in 0..width {
            runtime.pointer_down(x, y);
            if runtime.pressed_button() == Some(id) {
                runtime.pointer_cancel();
                return (x, y);
            }
        }
    }
    panic!("button {id:?} not found");
}

fn click<A: Application>(runtime: &mut Runtime<A>, id: ButtonId) {
    let (x, y) = find_point(runtime, id);
    runtime.pointer_down(x, y);
    assert!(runtime.pointer_up(x, y));
    runtime.render().unwrap();
}

fn click_field<A: Application>(runtime: &mut Runtime<A>, id: ButtonId) {
    let (x, y) = find_point(runtime, id);
    runtime.pointer_down(x, y);
    assert!(runtime.pointer_up(x, y));
    runtime.render().unwrap();
}

struct FieldApp {
    initial: String,
    disabled: bool,
    readonly: bool,
}

impl Default for FieldApp {
    fn default() -> Self {
        Self {
            initial: "Hola".to_string(),
            disabled: false,
            readonly: false,
        }
    }
}

impl Application for FieldApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        Column::new()
            .spacing(8)
            .child(
                TextField::new(key("main"), ButtonId(901))
                    .initial(self.initial.clone())
                    .enabled(!self.disabled)
                    .readonly(self.readonly)
                    .build(ctx),
            )
            .child(Button::new("Otro").id(ButtonId(902)))
            .build()
    }
}

fn field_text(runtime: &Runtime<FieldApp>) -> String {
    runtime
        .widget_state::<TextFieldState>(&key("main"))
        .map(|s| s.controller().text().to_string())
        .unwrap_or_default()
}

fn cursor_color_xs<A: Application>(runtime: &Runtime<A>) -> Vec<usize> {
    let (w, h) = runtime.dimensions();
    let pixels = runtime.frame().pixels();
    let mut xs = Vec::new();
    for y in 0..h {
        for x in 0..w {
            if pixels[y * w + x] == CURSOR {
                xs.push(x);
            }
        }
    }
    xs.sort_unstable();
    xs.dedup();
    xs
}

#[test]
fn geometry_cursor_positions_and_hit_roundtrip() {
    let fonts = FontManager::with_builtin_fonts().unwrap();
    let style = TextStyle::default();
    let text = "Wiñ ítems";
    let geometry = layout_geometry(&fonts, &FontFamily::default(), text, &style).unwrap();
    assert!(geometry.width() > 0.0);
    // Exact roundtrip at every distinguishable boundary.
    for (offset, _) in text.char_indices() {
        let x = geometry.cursor_x(offset);
        assert_eq!(geometry.hit_test(x), offset, "offset {offset} at x={x}");
    }
    assert_eq!(geometry.hit_test(geometry.cursor_x(text.len())), text.len());
    assert_eq!(
        geometry.hit_test(-50.0),
        0,
        "before the start: first offset"
    );
    assert_eq!(
        geometry.hit_test(10_000.0),
        text.len(),
        "after the end: last offset"
    );

    // Proportional Roboto: 'W' is much wider than 'i'.
    let wide = layout_geometry(&fonts, &FontFamily::default(), "WWWW", &style).unwrap();
    let narrow = layout_geometry(&fonts, &FontFamily::default(), "iiii", &style).unwrap();
    assert!(
        wide.width() > narrow.width() * 2.0,
        "real proportions: {} vs {}",
        wide.width(),
        narrow.width()
    );

    // Kerning: the AV pair takes less than the sum of separate advances.
    let av = layout_geometry(&fonts, &FontFamily::default(), "AV", &style).unwrap();
    let a = layout_geometry(&fonts, &FontFamily::default(), "A", &style).unwrap();
    let v = layout_geometry(&fonts, &FontFamily::default(), "V", &style).unwrap();
    assert!(
        av.width() < a.width() + v.width(),
        "kerning AV: {} < {} + {}",
        av.width(),
        a.width(),
        v.width()
    );

    // Empty: zero geometry without panic.
    let empty = layout_geometry(&fonts, &FontFamily::default(), "", &style).unwrap();
    assert_eq!(empty.cursor_x(0), 0.0);
    assert_eq!(empty.hit_test(30.0), 0);
}

// --- Runtime + focus + events integration ---

#[test]
fn tap_focuses_and_positions_cursor() {
    let mut runtime = Runtime::new(config(), FieldApp::default()).unwrap();
    assert_eq!(runtime.focused_widget(), None);
    click_field(&mut runtime, ButtonId(901));
    assert_eq!(runtime.focused_widget(), Some(&key("main")));
    assert!(
        !cursor_color_xs(&runtime).is_empty(),
        "the focused cursor paints"
    );

    // Tap near the start: the cursor jumps to the first boundary.
    let (fx, fy) = find_point(&mut runtime, ButtonId(901));
    runtime.pointer_down(fx, fy);
    let (_id, rect) = runtime.frame().pressed_area().unwrap();
    runtime.pointer_up(fx, fy);
    runtime.render().unwrap();
    runtime
        .dispatch(Event::PointerDown {
            button: PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x: rect.0 + 1,
            y: rect.1 + rect.3 / 2,
        })
        .unwrap();
    runtime
        .dispatch(Event::PointerUp {
            button: PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x: rect.0 + 1,
            y: rect.1 + rect.3 / 2,
        })
        .unwrap();
    let cursor = runtime
        .widget_state::<TextFieldState>(&key("main"))
        .map(|s| s.controller().cursor())
        .unwrap();
    assert!(
        cursor <= 2,
        "tap at the start leaves the cursor at the beginning: {cursor}"
    );
}

#[test]
fn focused_cursor_and_selection_do_not_fill_the_field() {
    // Regression 8.7.3: paint_surface (radius 0, solid color)
    // filled the whole clip; the 1 px cursor flooded the field.
    let mut runtime = Runtime::new(config(), FieldApp::default()).unwrap();
    click_field(&mut runtime, ButtonId(901));
    let (fx, fy) = find_point(&mut runtime, ButtonId(901));
    runtime.pointer_down(fx, fy);
    let (_id, rect) = runtime.frame().pressed_area().unwrap();
    runtime.pointer_up(fx, fy);
    runtime.render().unwrap();

    let cursor_pixels = count_color(&runtime, CURSOR);
    assert!(cursor_pixels > 0, "cursor visible with focus");
    assert!(
        cursor_pixels <= rect.3,
        "~1 px wide cursor ({} px for height {}), not the whole field",
        cursor_pixels,
        rect.3
    );
    let (w, _) = runtime.dimensions();
    let right_edge = runtime.frame().pixels()[(rect.1 + rect.3 / 2) * w + rect.0 + rect.2 - 1];
    assert_ne!(right_edge, CURSOR, "background intact at the right edge");
    assert_ne!(right_edge, SELECTION_BG);

    // Select all: background only under the text, text visible.
    runtime
        .dispatch(Event::EditCommand(EditCommand::SelectAll))
        .unwrap();
    runtime.render().unwrap();
    let selection_pixels = count_color(&runtime, SELECTION_BG);
    assert!(selection_pixels > 0, "selection painted");
    assert!(
        selection_pixels < rect.2 * rect.3,
        "the selection does not cover the whole field: {selection_pixels} of {}",
        rect.2 * rect.3
    );
    let dark_pixels = runtime
        .frame()
        .pixels()
        .iter()
        .filter(|p| p.0 < 80 && p.1 < 80 && p.2 < 80)
        .count();
    assert!(dark_pixels > 0, "the text stays visible over the selection");
}

#[test]
fn text_input_and_commands_route_only_with_focus_and_window() {
    let mut runtime = Runtime::new(config(), FieldApp::default()).unwrap();
    // No focus: rejected with no effect.
    let outcome = runtime.dispatch(Event::TextInput("á".to_string())).unwrap();
    assert_eq!(outcome, kairux::runtime::EventOutcome::default());
    assert_eq!(field_text(&runtime), "Hola");

    click_field(&mut runtime, ButtonId(901));
    // The tap left the cursor at the start; move it to the end to append.
    runtime
        .dispatch(Event::EditCommand(EditCommand::MoveEnd))
        .unwrap();
    runtime
        .dispatch(Event::TextInput("áé".to_string()))
        .unwrap();
    assert_eq!(field_text(&runtime), "Holaáé");
    runtime.render().unwrap();

    // No window focus: rejected.
    runtime.set_window_focused(false);
    runtime.dispatch(Event::TextInput("x".to_string())).unwrap();
    assert_eq!(field_text(&runtime), "Holaáé");
    runtime.set_window_focused(true);

    // Real commands.
    runtime
        .dispatch(Event::EditCommand(EditCommand::Backspace))
        .unwrap();
    assert_eq!(field_text(&runtime), "Holaá");
    runtime
        .dispatch(Event::EditCommand(EditCommand::SelectAll))
        .unwrap();
    runtime
        .dispatch(Event::TextInput("Nuevo".to_string()))
        .unwrap();
    assert_eq!(
        field_text(&runtime),
        "Nuevo",
        "insert replaces the selection"
    );
    runtime
        .dispatch(Event::EditCommand(EditCommand::MoveStart))
        .unwrap();
    runtime
        .dispatch(Event::EditCommand(EditCommand::Delete))
        .unwrap();
    assert_eq!(field_text(&runtime), "uevo");
    runtime.render().unwrap();
}

#[test]
fn drag_selects_and_does_not_click_other_buttons() {
    let mut runtime = Runtime::new(config(), FieldApp::default()).unwrap();
    click_field(&mut runtime, ButtonId(901));
    let (_id, rect) = {
        let (x, y) = find_point(&mut runtime, ButtonId(901));
        runtime.pointer_down(x, y);
        let area = runtime.frame().pressed_area().unwrap();
        runtime.pointer_up(x, y);
        runtime.render().unwrap();
        area
    };
    let y = rect.1 + rect.3 / 2;
    runtime
        .dispatch(Event::PointerDown {
            button: PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x: rect.0 + 2,
            y,
        })
        .unwrap();
    runtime
        .dispatch(Event::PointerMove {
            button: PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x: rect.0 + rect.2 - 2,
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
            x: rect.0 + rect.2 - 2,
            y,
        })
        .unwrap();
    runtime.render().unwrap();
    let selected = runtime
        .widget_state::<TextFieldState>(&key("main"))
        .map(|s| s.controller().selected_text().to_string())
        .unwrap_or_default();
    assert!(selected.len() >= 3, "drag selects text: {selected:?}");
    // The other button got no click during the drag.
    assert_eq!(runtime.pressed_button(), None);
}

#[test]
fn disabled_field_neither_focuses_nor_edits() {
    let mut runtime = Runtime::new(
        config(),
        FieldApp {
            disabled: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(matches!(
        runtime.request_focus(&key("main")),
        Err(kairux::runtime::FocusError::Disabled(_))
    ));
    runtime.dispatch(Event::TextInput("x".to_string())).unwrap();
    assert_eq!(field_text(&runtime), "Hola");
    assert!(cursor_color_xs(&runtime).is_empty(), "no visible cursor");
}

#[test]
fn readonly_field_focuses_and_selects_but_rejects_mutation() {
    let mut runtime = Runtime::new(
        config(),
        FieldApp {
            readonly: true,
            ..Default::default()
        },
    )
    .unwrap();
    click_field(&mut runtime, ButtonId(901));
    assert_eq!(runtime.focused_widget(), Some(&key("main")));
    runtime.dispatch(Event::TextInput("x".to_string())).unwrap();
    assert_eq!(field_text(&runtime), "Hola", "no mutation in read-only");
    runtime
        .dispatch(Event::EditCommand(EditCommand::Backspace))
        .unwrap();
    assert_eq!(field_text(&runtime), "Hola");
    // But moving the cursor does work.
    runtime
        .dispatch(Event::EditCommand(EditCommand::MoveStart))
        .unwrap();
    let cursor = runtime
        .widget_state::<TextFieldState>(&key("main"))
        .map(|s| s.controller().cursor());
    assert_eq!(cursor, Some(0));
}

#[test]
fn horizontal_scroll_keeps_cursor_visible_and_resize_keeps_clipping() {
    struct LongApp;
    impl Application for LongApp {
        fn build(&self, theme: &MaterialTheme) -> View {
            let mut store = kairux::widgets::StateStore::default();
            let mut ctx = BuildContext::new(&mut store);
            self.build_with_context(theme, &mut ctx)
        }
        fn build_with_context(&self, _t: &MaterialTheme, ctx: &mut BuildContext) -> View {
            Column::new()
                .child(
                    SizedBox::new().width(90).child(
                        TextField::new(key("long"), ButtonId(905))
                            .initial("Una frase suficientemente larga para desplazar")
                            .build(ctx),
                    ),
                )
                .build()
        }
    }
    let mut runtime = Runtime::new(config(), LongApp).unwrap();
    click(&mut runtime, ButtonId(905));
    runtime.render().unwrap();
    let xs = cursor_color_xs(&runtime);
    assert!(
        !xs.is_empty(),
        "cursor visible with scrolled text (cursor at end)"
    );
    assert!(
        xs.iter().all(|&x| x < 90),
        "the cursor stays inside the field (90px): {xs:?}"
    );

    // Back to the start: the cursor returns to the visible left.
    runtime
        .dispatch(Event::EditCommand(EditCommand::MoveStart))
        .unwrap();
    runtime.render().unwrap();
    // cursor_color_xs is for FieldApp; recompute here over the frame.
    let (w, h) = runtime.dimensions();
    let pixels = runtime.frame().pixels();
    let mut min_x = usize::MAX;
    for y in 0..h {
        for x in 0..w {
            if pixels[y * w + x] == CURSOR {
                min_x = min_x.min(x);
            }
        }
    }
    assert!(min_x < 24, "cursor at the left after MoveStart: x={min_x}");

    // Wider resize: still no overflow (clipping to the new viewport).
    runtime.resize(300, 300).unwrap();
    runtime.render().unwrap();
    assert_eq!(runtime.frame().dimensions(), (300, 300));
}

#[test]
fn suspension_preserves_editor_and_focus() {
    let mut runtime = Runtime::new(config(), FieldApp::default()).unwrap();
    click_field(&mut runtime, ButtonId(901));
    runtime
        .dispatch(Event::EditCommand(EditCommand::MoveEnd))
        .unwrap();
    runtime.dispatch(Event::TextInput("!".to_string())).unwrap();
    runtime.pause().unwrap();
    assert_eq!(field_text(&runtime), "Hola!");
    assert_eq!(runtime.focused_widget(), Some(&key("main")));
    runtime.dispatch(Event::TextInput("x".to_string())).unwrap();
    assert_eq!(field_text(&runtime), "Hola!", "suspended: no editing");
    runtime.resume().unwrap();
    runtime.dispatch(Event::TextInput("?".to_string())).unwrap();
    assert_eq!(field_text(&runtime), "Hola!?");
}

#[test]
fn gallery_textfields_are_real_and_independent() {
    let config: AppConfig = "width = 640\nheight = 1100\ntheme = light\nfont = roboto"
        .parse()
        .unwrap();
    let mut runtime = Runtime::new(config, GalleryApp::new()).unwrap();
    click(&mut runtime, GalleryScreen::FocusInput.nav_id());
    // Scroll in small steps until field A (901) enters
    // the viewport (the redesigned page is taller, and
    // large jumps could skip past the field).
    let mut found = false;
    for _ in 0..60 {
        // The field shrink-wraps its text (91px), so scan
        // a coarse grid across the width, not one column.
        let (w, h) = runtime.dimensions();
        'scan: for yy in 0..h {
            for xx in (0..w).step_by(8) {
                runtime.pointer_down(xx, yy);
                if runtime.pressed_button() == Some(ButtonId(901)) {
                    runtime.pointer_cancel();
                    // Comfortably inside the viewport (the
                    // test scrolls back up 110px next).
                    if yy < 800 {
                        found = true;
                        break 'scan;
                    }
                }
            }
        }
        if found {
            break;
        }
        // Scroll from y=200 (below the header): a point
        // lower down can land inside the nested
        // VirtualList viewport, which would swallow the
        // deltas instead of scrolling the page.
        runtime
            .dispatch(Event::Scroll {
                x: 320,
                y: 200,
                delta: 200,
                horizontal_delta: 0,
            })
            .unwrap();
        runtime.render().unwrap();
    }
    assert!(found, "field A (901) should scroll into view");
    let (x, y) = find_point(&mut runtime, ButtonId(901));
    assert!(runtime.scroll_vertical(x, y, -110));
    runtime.render().unwrap();
    // Field A (901) focuses with its tap and accepts event insertion.
    click(&mut runtime, ButtonId(901));
    assert_eq!(runtime.focused_widget().map(|k| k.name()), Some("field-a"));
    // Simulates keyboard viewport clipping. The full field
    // was below the new edge before scrolling.
    let (field_x, field_top) = find_point(&mut runtime, ButtonId(901));
    let field_height = (field_top..runtime.dimensions().1)
        .take_while(|&y| {
            runtime.pointer_down(field_x, y);
            let hit = runtime.pressed_button() == Some(ButtonId(901));
            runtime.pointer_cancel();
            hit
        })
        .count();
    let offset = runtime.frame().scroll_offset(ScrollId(50));
    let height = field_top.checked_sub(20).unwrap();
    let opened = Instant::now();
    runtime.resize(640, height).unwrap();
    runtime.rebuild_for_keyboard(true, opened).unwrap();
    assert_eq!(runtime.frame().scroll_offset(ScrollId(50)), offset);
    let frame = runtime.tick(opened + Duration::from_millis(120)).unwrap();
    assert!(frame.rendered && !frame.rebuilt);
    let intermediate = runtime.frame().scroll_offset(ScrollId(50));
    runtime.tick(opened + Duration::from_millis(250)).unwrap();
    let revealed = runtime.frame().scroll_offset(ScrollId(50));
    assert!(offset < intermediate && intermediate < revealed);
    let (x, y) = find_point(&mut runtime, ButtonId(901));
    assert!(y + field_height <= height);
    runtime.pointer_down(x, y + field_height - 1);
    assert_eq!(runtime.pressed_button(), Some(ButtonId(901)));
    runtime.pointer_cancel();
    runtime.dispatch(Event::TextInput("á".to_string())).unwrap();
    let text_a = runtime
        .widget_state::<TextFieldState>(&WidgetKey::new("focus", "field-a"))
        .map(|s| s.controller().text().to_string())
        .unwrap_or_default();
    assert!(text_a.contains('á'), "gallery editor A: {text_a}");
    let text_b = runtime
        .widget_state::<TextFieldState>(&WidgetKey::new("focus", "field-b"))
        .map(|s| s.controller().text().to_string())
        .unwrap_or_default();
    assert!(text_b.is_empty(), "editor B intact: {text_b}");
    let closed = opened + Duration::from_millis(500);
    runtime.resize(640, 1100).unwrap();
    runtime.rebuild_for_keyboard(false, closed).unwrap();
    let from = runtime.frame().scroll_offset(ScrollId(50));
    runtime.tick(closed + Duration::from_millis(120)).unwrap();
    let intermediate = runtime.frame().scroll_offset(ScrollId(50));
    assert!(
        offset < intermediate && intermediate < from,
        "restoration: original={offset}, intermediate={intermediate}, start={from}"
    );
    runtime.tick(closed + Duration::from_millis(250)).unwrap();
    assert_eq!(runtime.frame().scroll_offset(ScrollId(50)), offset);
    assert_eq!(
        find_point(&mut runtime, ButtonId(901)),
        (field_x, field_top)
    );
    let _ = EditEvent::Text(String::new());
    let _ = scalar_count("x");
}

#[test]
fn vertical_drag_on_field_inside_scroll_captures_without_scrolling() {
    // Audit 8.7.4 §12: a drag born on the field is
    // captured by the field (selection by x projection); the wheel
    // over the field does scroll the outer region (Linux path).
    struct ScrollApp;
    impl Application for ScrollApp {
        fn build(&self, theme: &MaterialTheme) -> View {
            let mut store = kairux::widgets::StateStore::default();
            let mut ctx = BuildContext::new(&mut store);
            self.build_with_context(theme, &mut ctx)
        }
        fn build_with_context(&self, _t: &MaterialTheme, ctx: &mut BuildContext) -> View {
            let mut rows = Column::new().spacing(4).child(
                TextField::new(key("scrolled"), ButtonId(910))
                    .initial("Hola, Kairux")
                    .build(ctx),
            );
            for i in 0..30 {
                rows = rows.child(Text::new(format!("Fila {i}")));
            }
            VerticalScroll::new(ScrollId(97))
                .child(rows.build())
                .build()
        }
    }
    let offset_of = |runtime: &Runtime<ScrollApp>| runtime.frame().scroll_offset(ScrollId(97));
    let mut runtime = Runtime::new(config(), ScrollApp).unwrap();
    click(&mut runtime, ButtonId(910));
    assert_eq!(runtime.focused_widget(), Some(&key("scrolled")));
    let (fx, fy) = find_point(&mut runtime, ButtonId(910));
    runtime.pointer_down(fx, fy);
    let (_id, rect) = runtime.frame().pressed_area().unwrap();
    runtime.pointer_up(fx, fy);
    runtime.render().unwrap();
    assert_eq!(offset_of(&runtime), 0);

    let x = rect.0 + 2;
    let y = rect.1 + rect.3 / 2;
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
        .dispatch(Event::PointerMove {
            button: PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x,
            y: y + 180,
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
            y: y + 180,
        })
        .unwrap();
    runtime.render().unwrap();
    assert_eq!(
        offset_of(&runtime),
        0,
        "vertical drag captured by the field does not scroll the outer region"
    );
    let state = runtime
        .widget_state::<TextFieldState>(&key("scrolled"))
        .unwrap();
    assert_eq!(state.controller().text(), "Hola, Kairux");
    assert_eq!(
        state.controller().selection().start(),
        state.controller().selection().end(),
        "same x ⇒ selection collapsed by projection"
    );
    assert_eq!(runtime.focused_widget(), Some(&key("scrolled")));

    // Cancelling a gesture mid-way keeps logical focus.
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
        .dispatch(Event::PointerCancel {
            pointer: kairux::runtime::PointerId::PRIMARY,
            time_us: 0,
        })
        .unwrap();
    assert_eq!(runtime.focused_widget(), Some(&key("scrolled")));

    // The wheel over the field does scroll the outer region.
    runtime
        .dispatch(Event::Scroll {
            x: rect.0 + rect.2 / 2,
            y,
            delta: 120,
            horizontal_delta: 0,
        })
        .unwrap();
    runtime.render().unwrap();
    assert!(
        offset_of(&runtime) > 0,
        "the wheel scrolls the VerticalScroll: {}",
        offset_of(&runtime)
    );
}

/// Unstretched fields in a 400 px window.
struct WidthApp;

impl WidthApp {
    const EMPTY: ButtonId = ButtonId(931);
    const COMPACT: ButtonId = ButtonId(932);
    const NARROW: ButtonId = ButtonId(933);
    const LONG: ButtonId = ButtonId(934);
}

impl Application for WidthApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        self.build_with_context(theme, &mut BuildContext::new(&mut store))
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let compact = kairux::widgets::ComponentStyle::new().min_width(60);
        Column::new()
            .child(TextField::new(key("empty"), Self::EMPTY).build(ctx))
            .child(
                TextField::new(key("compact"), Self::COMPACT)
                    .control_style(compact)
                    .build(ctx),
            )
            .child(
                SizedBox::new()
                    .width(120)
                    .child(TextField::new(key("narrow"), Self::NARROW).build(ctx)),
            )
            .child(
                TextField::new(key("long"), Self::LONG)
                    .initial("A field with text wider than its minimum")
                    .build(ctx),
            )
            .build()
    }
}

#[test]
fn short_fields_keep_a_usable_width() {
    let mut runtime = Runtime::new(config(), WidthApp).unwrap();
    runtime.render().unwrap();
    let mut rect = |id| {
        let (x, y) = find_point(&mut runtime, id);
        runtime.pointer_down(x, y);
        let mut right = x;
        while right < 400 && runtime.pressed_button() == Some(id) {
            runtime.pointer_cancel();
            right += 1;
            runtime.pointer_down(right, y);
        }
        runtime.pointer_cancel();
        right - x
    };
    assert_eq!(rect(WidthApp::EMPTY), 200);
    assert_eq!(rect(WidthApp::COMPACT), 60);
    assert_eq!(rect(WidthApp::NARROW), 120, "available width wins");
    assert!(rect(WidthApp::LONG) > 200, "content still grows the field");
}
