//! M07.4 completion: Select floating placement (above the
//! field when space below is insufficient, no content
//! displacement, safe dismissal on viewport change) and
//! Select-inside-Dialog nesting with focus containment
//! and restoration.

#[path = "common/mod.rs"]
mod common;

use common::activate;
use kairux::app::{AppConfig, Application};
use kairux::material::MaterialTheme;
use kairux::runtime::{Event, Runtime};
use kairux::widgets::{
    AccessibilityRole, BuildContext, Button, Column, ComponentVariant, Dialog, DialogAction,
    Select, SelectState, SizedBox, Text, TextField, WidgetKey, overlay_host,
};
use kairux::{ButtonId, ScrollId, View};

fn config(width: usize, height: usize) -> AppConfig {
    format!("width = {width}\nheight = {height}\ntheme = light\nfont = roboto\nbackend = cpu")
        .parse()
        .unwrap()
}

fn node_bounds<A: Application>(rt: &Runtime<A>, label: &str) -> (f32, f32, f32, f32) {
    rt.semantics_tree()
        .iter()
        .find(|node| node.label.as_deref() == Some(label))
        .unwrap_or_else(|| panic!("missing node {label}"))
        .bounds
}

fn select_app(select_key: WidgetKey) -> Select<String> {
    Select::new(
        select_key,
        ButtonId(50),
        ButtonId(51),
        ButtonId(54),
        ScrollId(54),
    )
    .placeholder("Pick")
    .semantics_label("Choice")
    .option("alpha".to_string(), "Alpha")
    .option("beta".to_string(), "Beta")
    .option("gamma".to_string(), "Gamma")
}

struct PlacementApp;

impl Application for PlacementApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ctx.set_theme(theme.clone());
        Column::new()
            .spacing(8)
            .stretch()
            .child(
                Text::new("Top")
                    .style(theme.typography.body)
                    .color(theme.colors.on_surface)
                    .build(),
            )
            .child(SizedBox::new().height(560).build())
            .child(
                select_app(WidgetKey::new("select-test", "sel"))
                    .themed_with(theme)
                    .build(ctx),
            )
            .child(
                Text::new("BelowMarker")
                    .style(theme.typography.body)
                    .color(theme.colors.on_surface)
                    .build(),
            )
            .build()
    }
}

#[test]
fn select_keyboard_open_anchors_at_field() {
    let mut rt = Runtime::new(config(480, 800), PlacementApp).unwrap();
    let field = node_bounds(&rt, "Choice");
    rt.request_focus(&WidgetKey::new("select-test", "sel"))
        .unwrap();
    rt.flush().unwrap();
    rt.dispatch(Event::Key {
        chord: kairux::runtime::KeyChord::new(kairux::runtime::KeyCode::Enter),
    })
    .unwrap();
    rt.flush().unwrap();
    rt.render().unwrap();
    let beta = node_bounds(&rt, "Beta");
    assert!(
        (beta.0 - field.0).abs() < 60.0,
        "keyboard-opened panel anchors at the field (beta x={} field x={})",
        beta.0,
        field.0
    );
    let state = rt
        .widget_state::<SelectState<String>>(&WidgetKey::new("select-test", "sel"))
        .expect("select state");
    assert!(state.anchor().is_some(), "painted rect became the anchor");
    assert!(state.is_open());
}

#[test]
fn select_flips_above_and_does_not_displace_content() {
    let mut rt = Runtime::new(config(480, 800), PlacementApp).unwrap();
    let below_before = node_bounds(&rt, "BelowMarker");
    let field_before = node_bounds(&rt, "Choice");

    assert!(activate(&mut rt, "Choice"));
    let beta = node_bounds(&rt, "Beta");
    let field_after = node_bounds(&rt, "Choice");
    assert_eq!(field_before, field_after, "field itself does not move");
    assert!(
        beta.1 + beta.3 <= field_after.1 + 2.0,
        "panel flips above the field when space below is short: beta={beta:?} field={field_after:?}"
    );
    let below_after = node_bounds(&rt, "BelowMarker");
    assert_eq!(
        below_before, below_after,
        "ordinary content below is not displaced"
    );

    // Viewport change with the panel open and a pointer
    // anchor from the old viewport: dismiss safely.
    rt.dispatch(Event::Resize {
        width: 840,
        height: 360,
        density: 2.75,
    })
    .unwrap();
    // The Android host rebuilds explicitly on resize; flush
    // drives the same pending rebuild here.
    rt.flush().unwrap();
    rt.render().unwrap();
    assert!(
        rt.semantics_tree()
            .iter()
            .all(|node| node.label.as_deref() != Some("Beta")),
        "panel dismissed after viewport change with stale anchor"
    );
    let state = rt
        .widget_state::<SelectState<String>>(&WidgetKey::new("select-test", "sel"))
        .expect("select state");
    assert!(!state.is_open());
}

// --- Select inside Dialog -------------------------------------------

const OPEN_DIALOG_ID: ButtonId = ButtonId(70);
const DIALOG_BARRIER_ID: ButtonId = ButtonId(71);
const DIALOG_CANCEL_ID: ButtonId = ButtonId(72);

#[derive(Default)]
struct DialogAppState {
    dialog_open: bool,
}

struct DialogApp;

impl Application for DialogApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ctx.set_theme(theme.clone());
        let viewport = ctx.viewport();
        let key = WidgetKey::new("select-dialog-test", "demo");
        let dialog_open = {
            let state = ctx.state::<DialogAppState>(&key, DialogAppState::default);
            state.dialog_open
        };
        ctx.bind_button(OPEN_DIALOG_ID, key.clone(), |s: &mut DialogAppState| {
            s.dialog_open = true;
            true
        });
        ctx.bind_button(DIALOG_BARRIER_ID, key.clone(), |s: &mut DialogAppState| {
            if s.dialog_open {
                s.dialog_open = false;
                true
            } else {
                false
            }
        });
        ctx.bind_button(DIALOG_CANCEL_ID, key.clone(), |s: &mut DialogAppState| {
            s.dialog_open = false;
            true
        });

        let base = Column::new()
            .spacing(8)
            .child(
                TextField::new(WidgetKey::new("select-dialog-test", "field"), ButtonId(73))
                    .initial("base")
                    .semantics_label("BaseField")
                    .themed()
                    .build(ctx),
            )
            .child(
                Button::new("Open dialog")
                    .id(OPEN_DIALOG_ID)
                    .variant_with_theme(theme, ComponentVariant::Secondary)
                    .build_with_context(ctx),
            )
            .build();

        let mut views = Vec::new();
        if dialog_open {
            views.push(
                Dialog::new()
                    .title("Pick one")
                    .content_ctx(
                        ctx,
                        select_app(WidgetKey::new("select-dialog-test", "dsel")).themed_with(theme),
                    )
                    .actions(vec![DialogAction::new("Cancel", DIALOG_CANCEL_ID)])
                    .themed_with(theme)
                    .overlay(ctx),
            );
        }
        overlay_host(base, &viewport, views, DIALOG_BARRIER_ID)
    }
}

#[test]
fn select_inside_dialog_orders_barriers_and_restores_focus() {
    let mut rt = Runtime::new(config(480, 800), DialogApp).unwrap();
    let field_key = WidgetKey::new("select-dialog-test", "field");
    rt.request_focus(&field_key).unwrap();
    rt.flush().unwrap();
    assert_eq!(rt.focused_widget(), Some(&field_key));

    assert!(activate(&mut rt, "Open dialog"));
    assert!(
        rt.semantics_tree()
            .iter()
            .any(|node| node.role == AccessibilityRole::Dialog),
        "dialog open"
    );

    // Tab is trapped at the dialog depth: it moves focus
    // to the Select field inside the dialog, not around
    // the base page.
    rt.dispatch(Event::Key {
        chord: kairux::runtime::KeyChord::new(kairux::runtime::KeyCode::Tab),
    })
    .unwrap();
    rt.flush().unwrap();
    rt.render().unwrap();
    assert_eq!(
        rt.focused_widget(),
        Some(&WidgetKey::new("select-dialog-test", "dsel")),
        "Tab enters the dialog scope"
    );

    // Open the nested Select and pick Beta.
    assert!(activate(&mut rt, "Choice"));
    assert!(activate(&mut rt, "Beta"));
    let select_state = rt
        .widget_state::<SelectState<String>>(&WidgetKey::new("select-dialog-test", "dsel"))
        .expect("nested select state");
    assert_eq!(select_state.selected().map(String::as_str), Some("beta"));
    assert!(
        rt.semantics_tree()
            .iter()
            .any(|node| node.role == AccessibilityRole::Dialog),
        "dialog stays open after the pick"
    );

    // Reopen the Select and tap the barrier at the corner:
    // the Select (composed last, on top) dismisses; the
    // Dialog underneath stays open.
    assert!(activate(&mut rt, "Choice"));
    assert!(rt.pointer_down(470, 10));
    rt.pointer_up(470, 10);
    rt.flush().unwrap();
    rt.render().unwrap();
    let select_state = rt
        .widget_state::<SelectState<String>>(&WidgetKey::new("select-dialog-test", "dsel"))
        .expect("nested select state");
    assert!(!select_state.is_open(), "top barrier dismisses the select");
    assert!(
        rt.semantics_tree()
            .iter()
            .any(|node| node.role == AccessibilityRole::Dialog),
        "dialog survives the select barrier tap"
    );

    // Close the dialog: focus returns to the base field.
    assert!(activate(&mut rt, "Cancel"));
    assert!(
        !rt.semantics_tree()
            .iter()
            .any(|node| node.role == AccessibilityRole::Dialog)
    );
    assert_eq!(
        rt.focused_widget(),
        Some(&field_key),
        "focus restored to the base field after dismissal"
    );
}

struct DarkSelectApp;

impl Application for DarkSelectApp {
    fn build(&self, _theme: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ctx.set_theme(MaterialTheme::dark());
        select_app(WidgetKey::new("select-dark", "sel")).build(ctx)
    }
}

#[test]
fn open_options_have_the_elevated_background_of_the_theme() {
    let elevated = MaterialTheme::dark().colors.elevated;
    let mut rt = Runtime::new(config(400, 400), DarkSelectApp).unwrap();
    let count = |rt: &Runtime<DarkSelectApp>| {
        let pixels = rt.frame().pixels();
        pixels.iter().filter(|pixel| **pixel == elevated).count()
    };
    let closed = count(&rt);
    assert!(activate(&mut rt, "Choice"));
    rt.rebuild().unwrap();
    assert!(count(&rt) > closed + 1000);
}
