//! Animation screen: the app-owned reveal controller plus the
//! Phase 07F declarative system (animated container/opacity/
//! size/padding/translation, curves, a manual controller with
//! play/pause/reverse/seek/cancel, scale+rotation through
//! `Tween` values in custom paint, navigation transitions via
//! `AnimatedSwitcher`, and animated dialog/bottom-sheet
//! overlays). Buttons 1300..=1399 belong to this screen.

use std::sync::Mutex;
use std::time::Duration;

use super::GalleryApp;
use super::{responsive_row, section, wrapped_text};
use crate::core::{Paint, PaintSink, Point, Rect, Vector};
use crate::material::MaterialTheme;
use crate::widgets::{
    AnimatedContainer, AnimatedOpacity, AnimatedPadding, AnimatedSize, AnimatedTranslation,
    AnimationController, AnimationSpec, BuildContext, Button, Checkbox, Column, Container, Curve,
    Custom, Navigator, OverlayEntry, OverlayId, OverlayKind, OverlayStack, OverlayView,
    RoutePreservation, Row, SizedBox, SwipeBackHandle, SwitchTransition, Text, TextField, Tween,
    VerticalScroll, Widget, WidgetKey, Wrap, bind_navigator_back, overlay_host_animated, reveal,
    route_key, sized_box, swipe_back_detector, transition_pair,
};
use crate::{ButtonId, Color, CustomPaint, ScrollId, View};

const BARRIER_ID: ButtonId = ButtonId(1399);
const DEMO_KEY: &str = "gallery-anim";

#[derive(Clone, Debug, PartialEq)]
enum DemoScreen {
    Root,
    Detail,
    Settings,
}

#[derive(Clone, Debug)]
enum DemoOverlay {
    Dialog,
    Sheet,
}

struct AnimDemoState {
    color_alt: bool,
    opacity_low: bool,
    size_big: bool,
    pad_big: bool,
    moved: bool,
    transition_cycle: u32,
    nav: Navigator<DemoScreen>,
    swipe: SwipeBackHandle,
    preservation: RoutePreservation,
    swipe_target: Option<DemoScreen>,
    swipe_target_entry: Option<u64>,
    swipe_last_view: std::sync::Arc<Mutex<Option<View>>>,
    overlays: OverlayStack<DemoOverlay>,
    manual: Mutex<Option<AnimationController>>,
    curves: Mutex<Vec<AnimationController>>,
    transform_ctl: Mutex<Option<AnimationController>>,
}

impl AnimDemoState {
    fn new() -> Self {
        Self {
            color_alt: false,
            opacity_low: false,
            size_big: false,
            pad_big: false,
            moved: false,
            transition_cycle: 0,
            nav: Navigator::new(DemoScreen::Root),
            swipe: SwipeBackHandle::new(),
            preservation: RoutePreservation::new(4, vec![ScrollId(97)]),
            swipe_target: None,
            swipe_target_entry: None,
            swipe_last_view: std::sync::Arc::new(Mutex::new(None)),
            overlays: OverlayStack::new(),
            manual: Mutex::new(None),
            curves: Mutex::new(Vec::new()),
            transform_ctl: Mutex::new(None),
        }
    }
}

fn demo_key() -> WidgetKey {
    WidgetKey::new(DEMO_KEY, "demo")
}

fn screen_label(screen: &DemoScreen) -> &'static str {
    match screen {
        DemoScreen::Root => "Root",
        DemoScreen::Detail => "Detail",
        DemoScreen::Settings => "Settings",
    }
}

struct TransformPaint {
    angle: f32,
    scale: f32,
}

impl CustomPaint for TransformPaint {
    fn measure(&self) -> (usize, usize) {
        (300, 130)
    }

    fn paint(&self, canvas: &mut dyn PaintSink) {
        canvas.draw_rounded_rect(
            Rect::new(0.0, 0.0, 300.0, 130.0),
            12.0,
            &Paint::solid(Color(24, 32, 44)),
        );
        canvas.save();
        canvas.translate(Vector::new(150.0, 65.0));
        canvas.rotate(self.angle);
        canvas.scale(self.scale, self.scale);
        canvas.draw_rounded_rect(
            Rect::new(-34.0, -24.0, 68.0, 48.0),
            8.0,
            &Paint::solid(Color(15, 213, 192)),
        );
        canvas.draw_circle(
            Point::new(0.0, 0.0),
            10.0,
            &Paint::solid(Color(255, 95, 143)),
        );
        canvas.restore();
    }
}

pub(super) fn build(app: &GalleryApp, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    ctx.set_theme(theme.clone());
    let viewport = ctx.viewport();
    let key = demo_key();
    let spec = AnimationSpec::new(Duration::from_millis(600), Curve::EaseInOut);
    let overlay_spec = AnimationSpec::new(Duration::from_millis(350), Curve::EaseOut);

    // Claim controllers first (the demo state is claimed once,
    // further below; claiming it twice in one build would be a
    // DuplicateKey).
    let manual_spec = AnimationSpec::new(Duration::from_millis(1000), Curve::Linear);
    let manual = ctx.animation(&WidgetKey::new(DEMO_KEY, "manual"), manual_spec);
    let curve_defs: [(&str, Curve); 6] = [
        ("Linear", Curve::Linear),
        ("EaseIn", Curve::EaseIn),
        ("EaseOut", Curve::EaseOut),
        ("EaseInOut", Curve::EaseInOut),
        (
            "CubicBezier",
            Curve::CubicBezier {
                x1: 0.2,
                y1: 0.9,
                x2: 0.35,
                y2: 1.2,
            },
        ),
        ("Spring", Curve::spring(2.5, 0.45)),
    ];
    let mut curve_handles = Vec::new();
    for (label, curve) in curve_defs {
        let bar_spec = AnimationSpec::new(Duration::from_millis(1000), curve);
        let controller = ctx.animation(
            &WidgetKey::new(DEMO_KEY, format!("curve-{label}")),
            bar_spec,
        );
        controller.play_if_new();
        curve_handles.push(controller);
    }
    let transform_spec = AnimationSpec::new(Duration::from_millis(1200), Curve::EaseInOut);
    let transform_ctl = ctx.animation(&WidgetKey::new(DEMO_KEY, "transform"), transform_spec);
    // Overlay controllers, pre-claimed so finished closing
    // entries can be pruned inside the single state claim.
    let overlay_controllers: Vec<(OverlayId, AnimationController)> = [1u64, 2]
        .into_iter()
        .map(|raw| {
            let id = OverlayId(raw);
            let controller = ctx.animation(
                &WidgetKey::new(DEMO_KEY, format!("overlay-{id:?}")),
                overlay_spec,
            );
            (id, controller)
        })
        .collect();

    // Single state claim: snapshot values and store handles
    // for the button bindings.
    let (
        color_alt,
        opacity_low,
        size_big,
        pad_big,
        moved,
        transition_cycle,
        nav_current,
        nav_history,
        nav_transition,
        nav_previous,
        swipe_target,
        swipe_target_entry,
        current_entry,
        entry_ids,
        preservation,
        swipe_handle,
        swipe_last_view,
        overlay_snapshot,
    ) = {
        let state = ctx.state::<AnimDemoState>(&key, AnimDemoState::new);
        *state
            .manual
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(manual.clone());
        *state
            .curves
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = curve_handles.clone();
        *state
            .transform_ctl
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(transform_ctl.clone());
        // Prune closing overlays whose exit finished (the
        // animated host already skips them; this releases
        // them from the stack for good).
        let done: Vec<OverlayId> = state
            .overlays
            .iter()
            .filter(|entry| entry.closing)
            .filter(|entry| {
                overlay_controllers
                    .iter()
                    .any(|(id, controller)| *id == entry.id && controller.is_completed())
            })
            .map(|entry| entry.id)
            .collect();
        if !done.is_empty() {
            state.overlays.retain(|entry| !done.contains(&entry.id));
        }
        // Swipe-back commit (M08.4): the gesture only
        // previewed; history changes exactly here, once.
        if state.swipe.take_decision() == Some(true) {
            state.nav.pop();
        }
        let current = state.nav.current().clone();
        let previous = state.nav.history().iter().rev().nth(1).cloned();
        // Capture the preview target at scrub start so the
        // settle keeps rendering toward it even after the
        // commit pop makes it the current screen.
        let scrub_progress = state.swipe.progress_signal().get();
        let settling = scrub_progress > 0.0 && scrub_progress < 1.0;
        if state.swipe.is_active() {
            if state.swipe_target.is_none() {
                state.swipe_target = previous.clone();
                state.swipe_target_entry = state.nav.entry_ids().iter().rev().nth(1).copied();
            }
        } else if !settling {
            state.swipe_target = None;
            state.swipe_target_entry = None;
        }
        let swipe_target = state.swipe_target.clone();
        let swipe_target_entry = state.swipe_target_entry;
        let current_entry = state.nav.current_entry_id();
        let entry_ids = state.nav.entry_ids().to_vec();
        let preservation = state.preservation.clone();
        let swipe_handle = state.swipe.clone();
        let swipe_last_view = state.swipe_last_view.clone();
        let (_, nav_transition) = state.nav.transition_token();
        let history = state
            .nav
            .history()
            .iter()
            .map(screen_label)
            .collect::<Vec<_>>()
            .join(" > ");
        let snapshot: Vec<(OverlayId, DemoOverlay, bool)> = state
            .overlays
            .iter()
            .map(|entry| (entry.id, entry.data.clone(), entry.closing))
            .collect();
        (
            state.color_alt,
            state.opacity_low,
            state.size_big,
            state.pad_big,
            state.moved,
            state.transition_cycle,
            current,
            history,
            nav_transition,
            previous,
            swipe_target,
            swipe_target_entry,
            current_entry,
            entry_ids,
            preservation,
            swipe_handle,
            swipe_last_view,
            snapshot,
        )
    };

    // Route-state preservation (M08.5): snapshot/restore
    // around entry switches and retain offstage scopes.
    preservation.prepare(ctx, current_entry, &entry_ids);

    // Bindings (1300..=1399 belong to this screen).
    let toggle = |ctx: &mut BuildContext, id: u64, f: fn(&mut AnimDemoState)| {
        ctx.bind_button(
            ButtonId(id),
            key.clone(),
            move |state: &mut AnimDemoState| {
                f(state);
                true
            },
        );
    };
    toggle(ctx, 1300, |s| s.color_alt = !s.color_alt);
    toggle(ctx, 1301, |s| s.opacity_low = !s.opacity_low);
    toggle(ctx, 1302, |s| s.size_big = !s.size_big);
    toggle(ctx, 1303, |s| s.pad_big = !s.pad_big);
    toggle(ctx, 1304, |s| s.moved = !s.moved);
    toggle(ctx, 1317, |s| s.transition_cycle += 1);

    let manual_op = |ctx: &mut BuildContext, id: u64, f: fn(&AnimationController)| {
        ctx.bind_button(
            ButtonId(id),
            key.clone(),
            move |state: &mut AnimDemoState| {
                let guard = state
                    .manual
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                match guard.as_ref() {
                    Some(controller) => {
                        f(controller);
                        true
                    }
                    None => false,
                }
            },
        );
    };
    manual_op(ctx, 1305, |c| c.play());
    manual_op(ctx, 1306, |c| c.pause());
    manual_op(ctx, 1307, |c| c.reverse());
    manual_op(ctx, 1308, |c| c.reset());
    manual_op(ctx, 1318, |c| c.seek(0.5));
    manual_op(ctx, 1319, |c| c.cancel());
    ctx.bind_button(ButtonId(1309), key.clone(), |state: &mut AnimDemoState| {
        let guard = state
            .curves
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for controller in guard.iter() {
            controller.restart();
        }
        true
    });
    ctx.bind_button(ButtonId(1310), key.clone(), |state: &mut AnimDemoState| {
        let guard = state
            .transform_ctl
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match guard.as_ref() {
            Some(controller) => {
                controller.restart();
                true
            }
            None => false,
        }
    });
    ctx.bind_button(ButtonId(1311), key.clone(), |state: &mut AnimDemoState| {
        state.nav.push(DemoScreen::Detail);
        true
    });
    ctx.bind_button(ButtonId(1312), key.clone(), |state: &mut AnimDemoState| {
        state.nav.pop().is_some()
    });
    ctx.bind_button(ButtonId(1313), key.clone(), |state: &mut AnimDemoState| {
        state.nav.replace(DemoScreen::Settings);
        true
    });
    ctx.bind_button(ButtonId(1314), key.clone(), |state: &mut AnimDemoState| {
        state.overlays.push(OverlayEntry::new(
            OverlayId(1),
            OverlayKind::Dialog,
            DemoOverlay::Dialog,
        ));
        true
    });
    ctx.bind_button(ButtonId(1315), key.clone(), |state: &mut AnimDemoState| {
        state.overlays.push(OverlayEntry::new(
            OverlayId(2),
            OverlayKind::BottomSheet,
            DemoOverlay::Sheet,
        ));
        true
    });
    ctx.bind_button(
        ButtonId(1316),
        key.clone(),
        |state: &mut AnimDemoState| match state.overlays.top() {
            Some(top) => state.overlays.begin_close(top.id),
            None => false,
        },
    );
    ctx.bind_button(
        BARRIER_ID,
        key.clone(),
        |state: &mut AnimDemoState| match state.overlays.top() {
            Some(top) if !top.closing && top.dismiss_on_barrier => {
                let id = top.id;
                state.overlays.begin_close(id)
            }
            _ => false,
        },
    );
    bind_navigator_back(ctx, key.clone(), |state: &mut AnimDemoState| &mut state.nav);
    ctx.bind_back(key.clone(), |state: &mut AnimDemoState| {
        match state.overlays.top() {
            Some(top) if !top.closing => {
                let id = top.id;
                state.overlays.begin_close(id)
            }
            _ => false,
        }
    });

    let button = |id: u64, label: &str| Button::new(label).id(ButtonId(id)).build();

    // Manual + curves visuals from the claimed controllers.
    let manual_width = manual.value(&Tween::new(0.0f32, 200.0)).round().max(0.0) as usize;
    let manual_label = format!(
        "progress {:.0}% · {:?}",
        manual.progress() * 100.0,
        manual.status()
    );
    let mut curve_bars = Column::new().spacing(4);
    for ((label, _), controller) in curve_defs.iter().zip(curve_handles.iter()) {
        let width = controller
            .value(&Tween::new(0.0f32, 200.0))
            .round()
            .max(0.0) as usize;
        curve_bars = curve_bars.child(
            Row::new()
                .spacing(8)
                .child(wrapped_text(theme, *label))
                .child(
                    sized_box(Some(width.max(1)), Some(16), None).background(theme.colors.primary),
                ),
        );
    }
    let angle = transform_ctl.value(&Tween::new(0.0f32, std::f32::consts::PI * 0.5));
    let scale = transform_ctl.value(&Tween::new(0.6f32, 1.25f32));

    // Animated overlay views. The cycle button selects
    // their transition kind; navigation transitions are
    // derived from the Navigator operation instead.
    let overlay_kind = match transition_cycle % 4 {
        0 => SwitchTransition::Fade,
        1 => SwitchTransition::Slide,
        2 => SwitchTransition::Scale,
        _ => SwitchTransition::None,
    };
    let mut overlay_views = Vec::new();
    for (id, data, closing) in overlay_snapshot {
        let anim_key = WidgetKey::new(DEMO_KEY, format!("overlay-{id:?}"));
        let (kind, content) = match data {
            DemoOverlay::Dialog => {
                let content = Column::new()
                    .spacing(8)
                    .padding(16)
                    .child(theme.styled_text(
                        "Animated dialog",
                        theme.typography.title,
                        theme.colors.on_surface,
                    ))
                    .child(wrapped_text(
                        theme,
                        "On close, the barrier stays over the panel: nothing behind receives the tap.",
                    ))
                    .child(Row::new().spacing(8).child(button(1316, "Close")))
                    .build();
                let content = Container::new()
                    .child(content)
                    .background(theme.colors.elevated)
                    .rounded(crate::widgets::logical_px(theme.tokens.shape.medium))
                    .padding(8)
                    .build();
                (OverlayKind::Dialog, content)
            }
            DemoOverlay::Sheet => {
                let content = Column::new()
                    .spacing(8)
                    .padding(16)
                    .child(wrapped_text(theme, "Animated bottom sheet"))
                    .child(button(1316, "Close"))
                    .build();
                let content = Container::new()
                    .child(content)
                    .background(theme.colors.elevated)
                    .rounded(crate::widgets::logical_px(theme.tokens.shape.medium))
                    .padding(8)
                    .build();
                (OverlayKind::BottomSheet, content)
            }
        };
        overlay_views.push(
            OverlayView::new(kind, content)
                .animated(anim_key, overlay_spec, overlay_kind)
                .closing(closing),
        );
    }

    // Navigation transition panel (helper-derived), with
    // interactive swipe-back preview (M08.4): while a
    // scrub (or its settle) is in flight, render the
    // outgoing snapshot sliding toward the previous
    // screen without touching history; the pop lands in
    // the snapshot block above when the gesture commits.
    let panel_for = |ctx: &mut BuildContext, screen: &DemoScreen, entry: u64| match screen {
        DemoScreen::Root => Container::new()
            .child(
                Column::new()
                    .spacing(8)
                    .child(wrapped_text(
                        theme,
                        "Root screen (preserves field, check, and scroll)",
                    ))
                    .child(
                        TextField::new(
                            route_key(entry, &WidgetKey::new(DEMO_KEY, "root-field")),
                            ButtonId(1320),
                        )
                        .placeholder("Type something")
                        .build(ctx),
                    )
                    .child(
                        Checkbox::new(
                            route_key(entry, &WidgetKey::new(DEMO_KEY, "root-check")),
                            ButtonId(1321),
                        )
                        .label("Remember check")
                        .build(ctx),
                    )
                    .child(SizedBox::new().height(110).child(
                        VerticalScroll::new(ScrollId(97)).child(Column::new().spacing(2).children(
                            (0..30).map(|i| {
                                Text::new(format!("Item {i}"))
                                    .color(theme.colors.on_surface)
                                    .build()
                            }),
                        )),
                    ))
                    .build(),
            )
            .background(theme.colors.primary_container)
            .rounded(12)
            .padding(16)
            .build(),
        DemoScreen::Detail => Container::new()
            .child(
                Column::new()
                    .spacing(8)
                    .child(wrapped_text(theme, "Detail screen"))
                    .child(
                        Checkbox::new(
                            route_key(entry, &WidgetKey::new(DEMO_KEY, "detail-check")),
                            ButtonId(1322),
                        )
                        .label("Detail check")
                        .build(ctx),
                    )
                    .build(),
            )
            .background(theme.colors.secondary_container)
            .rounded(12)
            .padding(16)
            .build(),
        DemoScreen::Settings => Container::new()
            .child(wrapped_text(theme, "Settings screen"))
            .background(theme.colors.tertiary_container)
            .rounded(12)
            .padding(16)
            .build(),
    };
    let nav_panel = panel_for(ctx, &nav_current, current_entry);
    let swipe_spec = AnimationSpec::new(Duration::from_millis(450), Curve::EaseInOut);
    let swipe_controller = ctx.animation(&WidgetKey::new(DEMO_KEY, "swipe-ctl"), swipe_spec);
    let _scrub_progress = ctx.observe(swipe_handle.progress_signal());
    let scrub_progress = swipe_controller.progress();
    let outgoing_snapshot = swipe_last_view
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let previewing = swipe_target.is_some()
        && outgoing_snapshot.is_some()
        && (swipe_handle.is_active()
            || (swipe_controller.is_active() && scrub_progress > 0.0 && scrub_progress < 1.0));
    let rendered_panel = if previewing {
        transition_pair(
            SwitchTransition::SlideBack,
            swipe_spec,
            scrub_progress,
            outgoing_snapshot.expect("checked above"),
            panel_for(
                ctx,
                swipe_target.as_ref().expect("checked above"),
                swipe_target_entry.unwrap_or(current_entry),
            ),
        )
    } else {
        *swipe_last_view
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(nav_panel.clone());
        let state = ctx
            .peek_state::<AnimDemoState>(&key)
            .expect("demo state claimed above");
        state
            .nav
            .switcher(WidgetKey::new(DEMO_KEY, "switcher"), swipe_spec, nav_panel)
            .build(ctx)
    };
    let switcher = if nav_previous.is_some() || swipe_target.is_some() || previewing {
        swipe_back_detector(
            WidgetKey::new(DEMO_KEY, "swipe-det"),
            swipe_controller.clone(),
            ctx.viewport().available_width(),
            swipe_handle.clone(),
            rendered_panel,
        )
        .build(ctx)
    } else {
        rendered_panel
    };

    // Reveal demo driven by the app-owned controller
    // (migrated off the legacy Transition in M08.3).
    let reveal_fraction = app.reveal.curved_progress();
    let value = (reveal_fraction.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16;
    let percent = (reveal_fraction.clamp(0.0, 1.0) * 100.0) as u32;
    let legacy_state = if app.reveal.is_active() {
        "running"
    } else {
        "stopped (scheduler is resting)"
    };

    let base = Column::new()
        .spacing(16)
        .stretch()
        .child(section(
            theme,
            "Reveal with AnimationController (app-owned)",
            "The bar reveals with transition progress (scheduler tick).",
            Column::new()
                .spacing(6)
                .stretch()
                .child(reveal(
                    value,
                    sized_box(Some(220), Some(26), None).background(theme.colors.primary),
                ))
                .child(theme.primary_progress(reveal_fraction)),
        ))
        .child(section(
            theme,
            "Legacy controls",
            format!("State: {legacy_state} · {percent} %"),
            responsive_row(
                ctx,
                vec![
                    Button::new("Start").id(ButtonId(81)).build(),
                    Button::new("Restart").id(ButtonId(82)).build(),
                    Button::new("Reverse direction").id(ButtonId(83)).build(),
                ],
            ),
        ))
        .child(section(
            theme,
            "Declarative property animation",
            "Changing the target mid-flight continues from the current value, with no jumps.",
            Column::new()
                .spacing(10)
                .child(
                    responsive_row(
                        ctx,
                        vec![
                            button(1300, "Color"),
                            button(1301, "Opacity"),
                            button(1302, "Size"),
                            button(1303, "Padding"),
                            button(1304, "Translation"),
                        ],
                    ),
                )
                .child(
                    AnimatedContainer::new(WidgetKey::new(DEMO_KEY, "container"))
                        .spec(spec)
                        .background(if color_alt {
                            Color(230, 90, 70)
                        } else {
                            Color(70, 130, 230)
                        })
                        .padding(14)
                        .rounded(12)
                        .elevation(2)
                        .child(wrapped_text(theme, "AnimatedContainer: color, padding, radius, elevation"))
                        .build(ctx),
                )
                .child(
                    AnimatedOpacity::new(WidgetKey::new(DEMO_KEY, "opacity"))
                        .spec(spec)
                        .opacity(if opacity_low { 70 } else { 255 })
                        .child(
                            Container::new()
                                .child(
                                    Text::new("AnimatedOpacity (paint/layer only)")
                                        .style(theme.typography.body)
                                        .color(theme.colors.on_primary)
                                        .wrap(crate::TextWrap::Word),
                                )
                                .background(theme.colors.primary)
                                .rounded(10)
                                .padding(12)
                                .build(),
                        )
                        .build(ctx),
                )
                .child(
                    AnimatedSize::new(WidgetKey::new(DEMO_KEY, "size"))
                        .spec(spec)
                        .size(
                            if size_big { 260 } else { 140 },
                            if size_big { 64 } else { 36 },
                        )
                        .child(
                            Container::new()
                                .child(
                                    Text::new("AnimatedSize")
                                        .style(theme.typography.body)
                                        .color(theme.colors.on_secondary_container),
                                )
                                .background(theme.colors.secondary_container)
                                .rounded(8)
                                .padding(8)
                                .build(),
                        )
                        .build(ctx),
                )
                .child(
                    AnimatedPadding::new(WidgetKey::new(DEMO_KEY, "padding"))
                        .spec(spec)
                        .padding(if pad_big { 30 } else { 8 })
                        .child(
                            Container::new()
                                .child(wrapped_text(theme, "AnimatedPadding"))
                                .background(theme.colors.tertiary_container)
                                .rounded(8)
                                .build(),
                        )
                        .build(ctx),
                )
                .child(
                    AnimatedTranslation::new(WidgetKey::new(DEMO_KEY, "translation"))
                        .spec(spec)
                        .translation(crate::Point::new(if moved { 130.0 } else { 0.0 }, 0.0))
                        .child(
                            Container::new()
                                .child(wrapped_text(theme, "AnimatedTranslation"))
                                .background(theme.colors.primary_container)
                                .rounded(8)
                                .padding(10)
                                .build(),
                        )
                        .build(ctx),
                ),
        ))
        .child(section(
            theme,
            "Simultaneous curves",
            "Six controllers at once; play restarts all of them. When finished, the Runtime rests.",
            Column::new()
                .spacing(8)
                .child(button(1309, "Play curves"))
                .child(curve_bars.build()),
        ))
        .child(section(
            theme,
            "Manual controller",
            format!("Play/Pause/Reverse/Reset/Seek/Cancel · {manual_label}"),
            Column::new()
                .spacing(8)
                .child(
                    responsive_row(
                        ctx,
                        vec![
                            button(1305, "Play"),
                            button(1306, "Pause"),
                            button(1307, "Reverse"),
                            button(1308, "Reset"),
                        ],
                    ),
                )
                .child(
                    Wrap::new()
                        .spacing(8)
                        .child(button(1318, "Seek 50%"))
                        .child(button(1319, "Cancel")),
                )
                .child(
                    sized_box(Some(manual_width.max(1)), Some(20), None)
                        .background(Color(220, 60, 60)),
                ),
        ))
        .child(section(
            theme,
            "Scale and rotation (Tween + custom paint)",
            "Views do not have a render transform yet: scale/rotation are interpolated as values and applied in paint.",
            Column::new()
                .spacing(8)
                .child(button(1310, "Play scale/rotation"))
                .child(Custom::from_paint(TransformPaint { angle, scale }).build()),
        ))
        .child(section(
            theme,
            "Navigation transition",
            format!(
                "Current: {} · History: {nav_history} · Derived type: {} (the incoming screen receives events; the outgoing one is a snapshot until finished; swipe right on Detail/Settings to go back)",
                screen_label(&nav_current),
                match nav_transition {
                    SwitchTransition::Fade => "Fade",
                    SwitchTransition::Slide => "Slide",
                    SwitchTransition::SlideBack => "SlideBack",
                    SwitchTransition::Scale => "Scale",
                    SwitchTransition::None => "None",
                }
            ),
            Column::new()
                .spacing(8)
                .child(
                    responsive_row(
                        ctx,
                        vec![
                            button(1311, "Push Detail"),
                            button(1312, "Pop"),
                            button(1313, "Replace Settings"),
                        ],
                    ),
                )
                .child(button(1317, "Change transition type"))
                .child(switcher),
        ))
        .child(section(
            theme,
            "Animated overlays",
            "Dialog and BottomSheet with enter/exit; on close, the barrier covers the dying panel.",
            Column::new()
                .spacing(8)
                .child(
                    responsive_row(
                        ctx,
                        vec![
                            button(1314, "Dialog"),
                            button(1315, "BottomSheet"),
                            button(1316, "Close (animated)"),
                        ],
                    ),
                ),
        ))
        .child(
            Text::new(
                "When the last animation finishes, tick stops requesting frames: no permanent loop or renders at rest.",
            )
            .color(theme.colors.on_surface_variant)
            .wrap(crate::TextWrap::Word),
        )
        .build();

    overlay_host_animated(base, ctx, &viewport, overlay_views, BARRIER_ID)
}
