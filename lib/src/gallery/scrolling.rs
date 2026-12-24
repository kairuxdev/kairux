use super::GalleryApp;
use super::section;
use crate::material::MaterialTheme;
use crate::widgets::{
    BuildContext, Column, ExpandableTile, GestureDetector, ListTile, Row, Signal, Slider, Text,
    VerticalScroll, WidgetKey, Wrap,
};
use crate::widgets::{ScrollController, ScrollView};
use crate::{Button, ButtonId, ScrollDirection, ScrollId, ScrollPhysics, SizedBox, View};
use std::time::Duration;

pub(super) fn build(app: &GalleryApp, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let _ = app;
    let mut tiles = Column::new().spacing(4);
    for i in 1..=10 {
        tiles = tiles.child(
            ListTile::new()
                .title(Text::new(format!("Element {i}")).color(theme.colors.on_surface))
                .subtitle(
                    Text::new("Row inside the scroll region")
                        .color(theme.colors.on_surface_variant),
                ),
        );
    }
    // A real button inside the list (id 61): still clickable after scrolling.
    let with_button = tiles.child(
        ListTile::new()
            .id(ButtonId(61))
            .title(Text::new("Button inside the scroll").color(theme.colors.on_surface))
            .subtitle(
                Text::new("Drag the list: it must not activate by accident")
                    .color(theme.colors.on_surface_variant),
            ),
    );

    let long_lines = Column::new().spacing(4).children(
        (1..=24)
            .map(|i| Text::new(format!("Scrollable line {i:02}")).color(theme.colors.on_surface)),
    );

    #[derive(Clone)]
    struct ArenaDemo {
        controller: ScrollController,
        observed: bool,
        horizontal_offset: Signal<f32>,
        clicks: Signal<u32>,
        doubles: Signal<u32>,
        longs: Signal<u32>,
        pans: Signal<u32>,
        scale: Signal<f32>,
        rotation: Signal<f32>,
        detector_visible: Signal<bool>,
        detector_taps: Signal<u32>,
    }
    let arena_key = WidgetKey::new("gallery-scrolling", "arena");
    let arena = ctx
        .state::<ArenaDemo>(&arena_key, || ArenaDemo {
            controller: ScrollController::new(ScrollId(69)),
            observed: false,
            horizontal_offset: Signal::new(0.0),
            clicks: Signal::new(0),
            doubles: Signal::new(0),
            longs: Signal::new(0),
            pans: Signal::new(0),
            scale: Signal::new(1.0),
            rotation: Signal::new(0.0),
            detector_visible: Signal::new(true),
            detector_taps: Signal::new(0),
        })
        .clone();
    if !arena.observed {
        let offset_signal = arena.horizontal_offset.clone();
        arena.controller.observe_metrics(move |metrics| {
            offset_signal.set(metrics.primary_offset());
        });
        if let Some(state) = ctx.state_mut_existing::<ArenaDemo>(&arena_key) {
            state.observed = true;
        }
    }
    let arena_clicks = ctx.observe(&arena.clicks);
    let arena_doubles = ctx.observe(&arena.doubles);
    let arena_longs = ctx.observe(&arena.longs);
    let arena_pans = ctx.observe(&arena.pans);
    let arena_scale = ctx.observe(&arena.scale);
    let arena_rotation = ctx.observe(&arena.rotation);
    let arena_clicks_signal = arena.clicks.clone();
    let arena_doubles_signal = arena.doubles.clone();
    let arena_longs_signal = arena.longs.clone();
    let arena_pans_signal = arena.pans.clone();
    let arena_scale_signal = arena.scale.clone();
    let arena_rotation_signal = arena.rotation.clone();

    Column::new()
        .spacing(16)
        .stretch()
        .child(section(
            theme,
            "List with ListTile and button",
            "140-high region: scroll and tap the last row.",
            SizedBox::new()
                .height(140)
                .child(VerticalScroll::new(ScrollId(60)).child(with_button)),
        ))
        .child(section(
            theme,
            "Long content",
            "24 lines in 100 of height, clipped at the edges.",
            SizedBox::new()
                .height(100)
                .child(VerticalScroll::new(ScrollId(62)).child(long_lines)),
        ))
        .child(section(
            theme,
            "Nested scroll",
            "Inner 80 inside the outer: each drag scrolls the region where it started.",
            SizedBox::new().height(150).child(
                VerticalScroll::new(ScrollId(63)).child(
                    Column::new()
                        .spacing(6)
                        .child(Text::new("Outer 1").color(theme.colors.on_surface))
                        .child(SizedBox::new().height(80).child(
                            VerticalScroll::new(ScrollId(64)).child(
                                Column::new().spacing(4).children((1..=12).map(|i| {
                                    Text::new(format!("Inner {i:02}"))
                                        .color(theme.colors.on_surface)
                                })),
                            ),
                        ))
                        .child(Text::new("Outer 2").color(theme.colors.on_surface))
                        .child(Button::new("Button after the nested scroll").id(ButtonId(67))),
                ),
            ),
        ))
        .child(section(
            theme,
            "Gesture arena: tap, slider and scroll",
            "Tap, double-tap or long-press the button; drag vertically to scroll (the tap is cancelled); drag the slider horizontally to move it, vertically to scroll instead. Two fingers drive scale and rotation.",
            SizedBox::new().height(190).child(
                VerticalScroll::new(ScrollId(66)).child(
                    GestureDetector::new()
                        .key(WidgetKey::new("gallery-scrolling", "arena-detector"))
                        .on_double_tap(move |_event| {
                            arena_doubles_signal.update(|n| *n += 1)
                        })
                        .on_long_press(move |_event| {
                            arena_longs_signal.update(|n| *n += 1)
                        })
                        .on_pan_update(move |_event| {
                            arena_pans_signal.update(|n| *n += 1)
                        })
                        .on_scale_update(move |event| {
                            arena_scale_signal.set(event.scale);
                        })
                        .on_rotation_update(move |event| {
                            arena_rotation_signal.set(event.rotation);
                        })
                        .child(Column::new()
                        .spacing(8)
                        .child(Text::new(format!("Arena clicks: {arena_clicks}")).color(theme.colors.on_surface))
                        .child(
                            Button::new("Tap in scroll")
                                .callback(ctx, "arena-tap", move || {
                                    arena_clicks_signal.update(|n| *n += 1)
                                }),
                        )
                        .child(
                            Text::new(format!(
                                "doubles {arena_doubles} · long {arena_longs} · pans {arena_pans} · scale {arena_scale:.2} · rot {arena_rotation:.2}"
                            ))
                            .color(theme.colors.on_surface),
                        )
                        .child(
                            Slider::new(
                                WidgetKey::new("gallery-scrolling", "arena-slider"),
                                ButtonId(68),
                            )
                            .themed()
.range(0.0, 100.0)
                            .initial(40.0)
                            .build(ctx),
                        )
                        .children((1..=20).map(|i| {
                            Text::new(format!("Arena row {i:02}")).color(theme.colors.on_surface)
                        })))
                        .build(ctx),
                ),
            ),
        ))
        .child(section(
            theme,
            "ScrollView: horizontal, physics and controller",
            "Drag sideways, or drive it with the controller buttons. The offset label follows observer metrics.",
            Column::new()
                .spacing(8)
                .child(
                    SizedBox::new()
                        .size(super::page_width(ctx), 70)
                        .child(
                            ScrollView::new(ScrollId(69))
                                .direction(ScrollDirection::Horizontal)
                                .physics(ScrollPhysics::Bouncing)
                                .controller(arena.controller.clone())
                                .child(
                                    Row::new().children((1..=16).map(|i| {
                                        SizedBox::new()
                                            .size(90, 70)
                                            .child(Text::new(format!("H{i:02}")))
                                    })),
                                )
                                .build(ctx),
                        ),
                )
                .child(
                    Text::new(format!(
                        "Horizontal offset: {:.0}",
                        ctx.observe(&arena.horizontal_offset)
                    ))
                    .color(theme.colors.on_surface),
                )
                .child(
                    Wrap::new()
                        .spacing(8)
                        .child(
                            Button::new("Jump to end").callback(ctx, "scroll-jump-end", {
                                let controller = arena.controller.clone();
                                move || controller.jump_to_xy(1_000_000_000.0, 0.0)
                            }),
                        )
                        .child(
                            Button::new("Animate to start").callback(ctx, "scroll-anim-start", {
                                let controller = arena.controller.clone();
                                move || {
                                    controller.animate_to_xy(0.0, 0.0, Duration::from_millis(300))
                                }
                            }),
                        )
                        .child(
                            Button::new("Stop").callback(ctx, "scroll-stop", {
                                let controller = arena.controller.clone();
                                move || controller.stop()
                            }),
                        ),
                ),
        ))
        .child(section(
            theme,
            "Removal during interaction",
            "Tap the target, then remove it within the double-tap window and restore it: the deferred tap belongs to the removed mounting and must not reach the replacement (counter stays put).",
            Column::new()
                .spacing(8)
                .child(
                    Text::new(format!(
                        "Detector taps: {}",
                        ctx.observe(&arena.detector_taps)
                    ))
                    .color(theme.colors.on_surface),
                )
                .child(
                    Wrap::new()
                        .spacing(8)
                        .child(
                            Button::new("Remove / restore").callback(ctx, "detector-toggle", {
                                let visible = arena.detector_visible.clone();
                                move || { visible.set(!visible.get()); }
                            }),
                        )
                        .child(
                            if ctx.observe(&arena.detector_visible) {
                                GestureDetector::new()
                                    .key(WidgetKey::new("gallery-scrolling", "detector"))
                                    .on_tap({
                                        let taps = arena.detector_taps.clone();
                                        move |_| { taps.set(taps.get() + 1); }
                                    })
                                    .on_double_tap({
                                        let taps = arena.detector_taps.clone();
                                        move |_| { taps.set(taps.get() + 10); }
                                    })
                                    .child(
                                        SizedBox::new()
                                            .size(220, 64)
                                            .child(Text::new("Tap target").color(theme.colors.on_surface)),
                                    )
                                    .build(ctx)
                            } else {
                                Text::new("(detector removed)").color(theme.colors.on_surface)
                                    .build()
                            },
                        ),
                ),
        ))
        .child(section(
            theme,
            "Expandable inside scroll",
            "Scroll the screen and expand the panel: its content takes real layout space.",
            ExpandableTile::new(WidgetKey::new("gallery-scrolling", "exp"), ButtonId(232))
                .title(Text::new("Panel in scroll").color(theme.colors.on_surface))
                .content(Column::new().spacing(4).children((1..=6).map(|i| {
                    Text::new(format!("Expanded content {i}")).color(theme.colors.on_surface)
                })))
                .build(ctx),
        ))
        .build()
}
