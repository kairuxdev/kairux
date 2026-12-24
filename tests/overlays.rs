//! M07.4 overlays: Dialog/Toast lifecycle over the existing
//! overlay host, including viewport-resize behavior with a
//! dialog open (repositioning + fresh hit areas), plus
//! Skeleton/CircularProgress rendering.

#[path = "common/mod.rs"]
mod common;

use common::activate;
use kairux::app::{AppConfig, Application};
use kairux::material::MaterialTheme;
use kairux::runtime::{Event, Runtime};
use kairux::widgets::{
    AccessibilityRole, Alert, AlertSeverity, BuildContext, Button, CircularProgress, Column,
    ComponentVariant, Dialog, DialogAction, IconGlyph, Skeleton, Text, Toast, WidgetKey,
    overlay_host,
};
use kairux::{ButtonId, Color, Frame, View};

const OPEN_ID: ButtonId = ButtonId(1);
const BARRIER_ID: ButtonId = ButtonId(2);
const CANCEL_ID: ButtonId = ButtonId(3);
const DELETE_ID: ButtonId = ButtonId(4);
const TOAST_ID: ButtonId = ButtonId(5);
const UNDO_ID: ButtonId = ButtonId(6);

#[derive(Default)]
struct DemoState {
    dialog_open: bool,
    toast_open: bool,
    last: String,
}

struct OverlayApp;

impl Application for OverlayApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ctx.set_theme(theme.clone());
        let viewport = ctx.viewport();
        let key = WidgetKey::new("overlay-test", "demo");
        let (dialog_open, toast_open) = {
            let state = ctx.state::<DemoState>(&key, DemoState::default);
            (state.dialog_open, state.toast_open)
        };
        ctx.bind_button(OPEN_ID, key.clone(), |s: &mut DemoState| {
            s.dialog_open = true;
            true
        });
        ctx.bind_button(BARRIER_ID, key.clone(), |s: &mut DemoState| {
            if s.dialog_open {
                s.dialog_open = false;
                s.last = "barrier".to_string();
                true
            } else {
                false
            }
        });
        ctx.bind_button(CANCEL_ID, key.clone(), |s: &mut DemoState| {
            s.dialog_open = false;
            s.last = "cancel".to_string();
            true
        });
        ctx.bind_button(DELETE_ID, key.clone(), |s: &mut DemoState| {
            s.dialog_open = false;
            s.last = "delete".to_string();
            true
        });
        ctx.bind_back(key.clone(), |s: &mut DemoState| {
            if s.dialog_open {
                s.dialog_open = false;
                s.last = "back".to_string();
                true
            } else {
                false
            }
        });
        ctx.bind_button(TOAST_ID, key.clone(), |s: &mut DemoState| {
            s.toast_open = true;
            true
        });
        ctx.bind_button(UNDO_ID, key.clone(), |s: &mut DemoState| {
            s.toast_open = false;
            s.last = "undo".to_string();
            true
        });

        let base = Column::new()
            .spacing(8)
            .child(
                Button::new("Open dialog")
                    .id(OPEN_ID)
                    .variant_with_theme(theme, ComponentVariant::Secondary)
                    .build_with_context(ctx),
            )
            .child(
                Button::new("Show toast")
                    .id(TOAST_ID)
                    .variant_with_theme(theme, ComponentVariant::Secondary)
                    .build_with_context(ctx),
            )
            .child(
                Alert::new("Heads up")
                    .severity(AlertSeverity::Warning)
                    .title("Warning")
                    .themed_with(theme)
                    .build(ctx),
            )
            .build();

        let mut views = Vec::new();
        if dialog_open {
            views.push(
                Dialog::new()
                    .title("Delete draft?")
                    .icon(IconGlyph::Warning)
                    .content(
                        Text::new("This draft will be permanently deleted.")
                            .style(theme.typography.body)
                            .color(theme.colors.on_surface)
                            .build(),
                    )
                    .actions(vec![
                        DialogAction::new("Cancel", CANCEL_ID),
                        DialogAction::new("Delete", DELETE_ID).variant(ComponentVariant::Danger),
                    ])
                    .themed_with(theme)
                    .overlay(ctx),
            );
        }
        if toast_open
            && let Some(view) = Toast::new("Message sent")
                .icon(IconGlyph::Check)
                .action("Undo", UNDO_ID)
                .expires_after(
                    WidgetKey::new("overlay-test", "toast"),
                    std::time::Duration::from_millis(80),
                )
                .themed_with(theme)
                .overlay(ctx)
        {
            views.push(view);
        }
        overlay_host(base, &viewport, views, BARRIER_ID)
    }
}

fn config(width: usize, height: usize) -> AppConfig {
    format!("width = {width}\nheight = {height}\ntheme = light\nfont = roboto\nbackend = cpu")
        .parse()
        .unwrap()
}

fn runtime(width: usize, height: usize) -> Runtime<OverlayApp> {
    Runtime::new(config(width, height), OverlayApp).unwrap()
}

fn state(rt: &Runtime<OverlayApp>) -> &DemoState {
    rt.widget_state::<DemoState>(&WidgetKey::new("overlay-test", "demo"))
        .expect("demo state")
}

#[test]
fn dialog_opens_closes_by_action_and_barrier() {
    let mut rt = runtime(480, 800);
    assert!(activate(&mut rt, "Open dialog"));
    assert!(state(&rt).dialog_open);
    assert!(
        rt.semantics_tree()
            .iter()
            .any(|node| node.role == AccessibilityRole::Dialog),
        "dialog role present while open"
    );
    assert!(activate(&mut rt, "Delete"));
    assert!(!state(&rt).dialog_open);
    assert_eq!(state(&rt).last, "delete");

    // Barrier tap (top-right corner, outside the panel).
    assert!(activate(&mut rt, "Open dialog"));
    assert!(rt.pointer_down(470, 10));
    rt.pointer_up(470, 10);
    rt.flush().unwrap();
    rt.render().unwrap();
    assert!(!state(&rt).dialog_open, "barrier tap dismisses");
    assert_eq!(state(&rt).last, "barrier");
}

#[test]
fn dialog_repositions_on_resize_and_actions_still_hit() {
    let mut rt = runtime(480, 800);
    assert!(activate(&mut rt, "Open dialog"));
    let portrait = rt
        .semantics_tree()
        .iter()
        .find(|node| node.role == AccessibilityRole::Dialog)
        .expect("dialog node")
        .bounds;
    assert!(
        portrait.2 <= 480.0,
        "panel fits portrait width: {portrait:?}"
    );

    // Rotate to a short landscape viewport with the dialog open.
    rt.dispatch(Event::Resize {
        width: 840,
        height: 360,
        density: 2.75,
    })
    .unwrap();
    rt.render().unwrap();
    let landscape = rt
        .semantics_tree()
        .iter()
        .find(|node| node.role == AccessibilityRole::Dialog)
        .expect("dialog node after resize")
        .bounds;
    assert!(
        landscape.0 >= 0.0
            && landscape.1 >= 0.0
            && landscape.0 + landscape.2 <= 840.0
            && landscape.1 + landscape.3 <= 360.0,
        "panel repositioned inside landscape viewport: {landscape:?}"
    );
    // Hit areas are fresh: the action still activates at
    // its post-resize bounds.
    assert!(activate(&mut rt, "Cancel"));
    assert!(!state(&rt).dialog_open);
    assert_eq!(state(&rt).last, "cancel");
}

#[test]
fn toast_action_dismisses() {
    let mut rt = runtime(480, 800);
    assert!(activate(&mut rt, "Show toast"));
    assert!(state(&rt).toast_open);
    assert!(activate(&mut rt, "Undo"));
    assert!(!state(&rt).toast_open);
    assert_eq!(state(&rt).last, "undo");
}

#[test]
fn toast_expires_and_stops_scheduling() {
    let mut rt = runtime(480, 800);
    assert!(activate(&mut rt, "Show toast"));
    assert!(state(&rt).toast_open);
    assert!(
        rt.semantics_tree()
            .iter()
            .any(|node| node.label.as_deref() == Some("Message sent")),
        "toast visible before expiry"
    );
    // Advance past the 80ms expiry: the toast stops
    // producing a view and no frames remain scheduled.
    rt.tick(std::time::Instant::now() + std::time::Duration::from_millis(200))
        .unwrap();
    rt.flush().unwrap();
    rt.render().unwrap();
    assert!(
        rt.semantics_tree()
            .iter()
            .all(|node| node.label.as_deref() != Some("Message sent")),
        "toast expired"
    );
    assert_eq!(
        rt.frame_wait(std::time::Instant::now()),
        None,
        "no continued frame scheduling after expiration"
    );
}

struct AnimApp;

impl Application for AnimApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ctx.set_theme(theme.clone());
        let key = WidgetKey::new("anim-test", "demo");
        let shown = {
            let state = ctx.state::<bool>(&key, || true);
            *state
        };
        ctx.bind_button(ButtonId(90), key.clone(), move |state: &mut bool| {
            *state = !*state;
            true
        });
        let mut column = Column::new().spacing(8).child(
            Button::new("Toggle animations")
                .id(ButtonId(90))
                .variant_with_theme(theme, ComponentVariant::Secondary)
                .build_with_context(ctx),
        );
        if shown {
            column = column
                .child(
                    Skeleton::new(WidgetKey::new("anim-test", "sk"))
                        .width(120)
                        .height(16)
                        .build(ctx),
                )
                .child(
                    CircularProgress::indeterminate(WidgetKey::new("anim-test", "spin"))
                        .build_with_context(ctx),
                );
        }
        column.build()
    }
}

#[test]
fn removed_animated_components_release_scheduling() {
    let mut rt = Runtime::new(config(480, 800), AnimApp).unwrap();
    rt.render().unwrap();
    assert!(
        rt.frame_wait(std::time::Instant::now()).is_some(),
        "pulse/spinner keep frames scheduled while visible"
    );
    assert!(activate(&mut rt, "Toggle animations"));
    assert_eq!(
        rt.frame_wait(std::time::Instant::now()),
        None,
        "removing the animated components releases their claims"
    );
}

#[test]
fn circular_progress_and_skeleton_paint() {
    // Determinate arc paints the progress color.
    let mut frame = Frame::new(48, 48, Color(255, 255, 255)).expect("frame");
    let view = CircularProgress::determinate(0.75)
        .size(48)
        .progress_color(Color(30, 100, 220))
        .build();
    frame.render(&view).expect("render circular");
    assert!(
        frame.pixels().contains(&Color(30, 100, 220)),
        "determinate arc painted its progress color"
    );

    // Skeleton paints a non-background block.
    let mut frame = Frame::new(120, 32, Color(255, 255, 255)).expect("frame");
    let mut store = kairux::widgets::StateStore::default();
    let mut ctx = BuildContext::new(&mut store);
    let view = Skeleton::new(WidgetKey::new("overlay-test", "sk"))
        .width(120)
        .height(32)
        .radius(4)
        .color(Color(200, 200, 200))
        .build(&mut ctx);
    frame.render(&view).expect("render skeleton");
    assert!(
        frame.pixels().iter().any(|&p| p != Color(255, 255, 255)),
        "skeleton block painted"
    );
}

// --- Animated overlay Scale (M08.1) -----------------------------------------

const SCALE_OPEN_ID: ButtonId = ButtonId(30);
const SCALE_BARRIER_ID: ButtonId = ButtonId(31);
const SCALE_RED: Color = Color(220, 40, 40);

#[derive(Default)]
struct ScaleState {
    open: bool,
}

struct ScaleApp;

impl Application for ScaleApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        use kairux::widgets::{
            AnimationSpec, Curve, OverlayKind, OverlayView, SizedBox, SwitchTransition,
            overlay_host_animated,
        };
        ctx.set_theme(theme.clone());
        let viewport = ctx.viewport();
        let key = WidgetKey::new("overlay-scale", "demo");
        let open = ctx.state::<ScaleState>(&key, ScaleState::default).open;
        ctx.bind_button(SCALE_OPEN_ID, key.clone(), |s: &mut ScaleState| {
            s.open = true;
            true
        });
        ctx.bind_button(SCALE_BARRIER_ID, key.clone(), |s: &mut ScaleState| {
            if s.open {
                s.open = false;
                true
            } else {
                false
            }
        });
        let base = Column::new()
            .spacing(8)
            .child(Button::new("Open scale").id(SCALE_OPEN_ID))
            .build();
        let views = if open {
            vec![
                OverlayView::new(
                    OverlayKind::Dialog,
                    SizedBox::new().size(200, 100).background(SCALE_RED).build(),
                )
                .animated(
                    WidgetKey::new("overlay-scale", "anim"),
                    AnimationSpec::new(std::time::Duration::from_millis(1000), Curve::Linear),
                    SwitchTransition::Scale,
                ),
            ]
        } else {
            Vec::new()
        };
        overlay_host_animated(base, ctx, &viewport, views, SCALE_BARRIER_ID)
    }
}

fn scale_pixel(runtime: &Runtime<ScaleApp>, x: usize, y: usize) -> Color {
    let (width, _) = runtime.dimensions();
    runtime.frame().pixels()[y * width + x]
}

#[test]
fn overlay_scale_transition_scales_about_center_with_fade() {
    use std::time::{Duration, Instant};

    let config: AppConfig =
        "width = 480\nheight = 800\ntheme = light\nfont = roboto\nbackend = cpu"
            .parse()
            .unwrap();
    let mut runtime = Runtime::new(config, ScaleApp).unwrap();
    runtime.render().unwrap();

    // Open the panel (200x100 centered: x 140..340, y 350..450).
    let open = runtime
        .semantics_tree()
        .iter()
        .find(|node| node.label.as_deref() == Some("Open scale"))
        .expect("open button")
        .clone();
    let (x, y, w, h) = open.bounds;
    assert!(runtime.pointer_down((x + w / 2.0) as usize, (y + h / 2.0) as usize));
    runtime.pointer_up((x + w / 2.0) as usize, (y + h / 2.0) as usize);
    runtime.render().unwrap();

    // Mid-transition (~40%): scaled about the panel center
    // (factor ~0.91), so layout x=145 is painted away while
    // the center still shows the fading red.
    runtime
        .tick(Instant::now() + Duration::from_millis(400))
        .unwrap();
    runtime.render().unwrap();
    let corner = scale_pixel(&runtime, 470, 790);
    let edge = scale_pixel(&runtime, 145, 400);
    let center = scale_pixel(&runtime, 240, 400);
    assert_eq!(edge, corner, "scaled-away edge shows only the barrier");
    assert!(
        center.0 > corner.0 + 20,
        "center fades in over the barrier: {center:?} vs {corner:?}"
    );

    // Completed: full panel at layout bounds, pure red.
    runtime
        .tick(Instant::now() + Duration::from_millis(2_000))
        .unwrap();
    runtime.render().unwrap();
    assert_eq!(
        scale_pixel(&runtime, 145, 400),
        SCALE_RED,
        "completed panel reaches layout edge"
    );
    assert_eq!(scale_pixel(&runtime, 240, 400), SCALE_RED);

    // Reduced motion: the transition lands immediately.
    assert!(
        runtime.frame_wait(Instant::now()).is_none(),
        "claims released at rest"
    );
}

#[test]
fn overlay_scale_respects_reduced_motion() {
    use std::time::{Duration, Instant};

    let config: AppConfig =
        "width = 480\nheight = 800\ntheme = light\nfont = roboto\nbackend = cpu"
            .parse()
            .unwrap();
    let mut runtime = Runtime::new(config, ScaleApp).unwrap();
    runtime.set_reduced_motion(true);
    runtime.render().unwrap();
    let open = runtime
        .semantics_tree()
        .iter()
        .find(|node| node.label.as_deref() == Some("Open scale"))
        .expect("open button")
        .clone();
    let (x, y, w, h) = open.bounds;
    assert!(runtime.pointer_down((x + w / 2.0) as usize, (y + h / 2.0) as usize));
    runtime.pointer_up((x + w / 2.0) as usize, (y + h / 2.0) as usize);
    runtime
        .tick(Instant::now() + Duration::from_millis(16))
        .unwrap();
    runtime.render().unwrap();
    assert_eq!(
        scale_pixel(&runtime, 145, 400),
        SCALE_RED,
        "reduced motion lands the panel at full scale/opacity"
    );
    assert!(runtime.frame_wait(Instant::now()).is_none());
}
