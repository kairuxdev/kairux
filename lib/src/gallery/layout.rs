use super::GalleryApp;
use super::{responsive_row, section, wrapped_text};
use crate::material::MaterialTheme;
use crate::ui;
use crate::widgets::{
    Align, BuildContext, Button, Center, Container, GestureDetector, LayoutBuilder, Padding,
    Positioned, SafeArea, Signal, Stack, Text, Transform, WidgetKey,
};
use crate::{
    BoxConstraints, ButtonId, Color, Column, ConstrainedBox, CrossAxisAlignment, EdgePadding,
    Expanded, HorizontalAlignment, LayoutDebugConfig, MainAxisAlignment, OverflowPolicy, Row,
    ScrollId, SizedBox, Spacer, VerticalAlignment, View,
};

/// Render-transform demo state (M06.2).
#[derive(Clone)]
struct TransformDemoState {
    taps: Signal<u32>,
    scale: Signal<f32>,
}

/// Phase 07H.2 diagnostics demo state (buttons 1700..);
/// M09.2 adds per-family overlay bits, the live-tree
/// capture toggle, and the selected node path.
struct LayoutDiagState {
    mask: u8,
    tree_on: bool,
    selected_path: Option<Vec<usize>>,
}

impl LayoutDiagState {
    fn new() -> Self {
        Self {
            mask: 0,
            tree_on: false,
            selected_path: None,
        }
    }
}

fn diag_key() -> WidgetKey {
    WidgetKey::new("gallery-layout", "diag")
}

fn lb_key() -> WidgetKey {
    WidgetKey::new("gallery-layout", "builder")
}

const RED: Color = Color(200, 30, 30);
const GREEN: Color = Color(30, 200, 30);
const BLUE: Color = Color(30, 30, 220);
const TRACK: Color = Color(120, 130, 160);
const INK: Color = Color(255, 255, 255);

fn bx(color: Color, w: usize, h: usize) -> View {
    SizedBox::new().size(w, h).background(color).build()
}

/// LayoutBuilder demo child (Phase 07H.2): stacks when
/// the local allotment is narrow, rows when it is wide,
/// and shows the maximum width it was handed.
fn lb_child(c: BoxConstraints) -> View {
    // Dark text: readable both on the TRACK box and on
    // the page background (the page-context builder has
    // no backdrop of its own).
    let label = Text::new(format!("max={:?}", c.max_width))
        .color(Color(35, 40, 35))
        .build();
    if c.max_width.is_some_and(|w| w < 260) {
        Column::new()
            .spacing(4)
            .child(label)
            .child(bx(RED, 40, 14))
            .child(bx(GREEN, 40, 14))
            .build()
    } else {
        Row::new()
            .spacing(4)
            .child(label)
            .child(bx(RED, 40, 14))
            .child(bx(GREEN, 40, 14))
            .build()
    }
}

fn main_row(alignment: MainAxisAlignment) -> View {
    SizedBox::new()
        .width(280)
        .height(18)
        .background(TRACK)
        .child(
            Row::new()
                .main_alignment(alignment)
                .child(bx(RED, 14, 10))
                .child(bx(GREEN, 14, 10))
                .child(bx(BLUE, 14, 10)),
        )
        .build()
}

pub(super) fn build(app: &GalleryApp, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let _ = app;
    ctx.set_theme(theme.clone());
    let ink = theme.colors.on_surface;

    // Phase 07H.2 diagnostics: the toggle claims the
    // inspector config for the frame built from this
    // build (debug builds only; release ignores it).
    let snapshot_cache = ctx.inspector_snapshot().cloned();
    let (inspector_mask, tree_on, selected_path) = {
        let key = diag_key();
        let state = ctx.state::<LayoutDiagState>(&key, LayoutDiagState::new);
        if let (Some(path), Some(snapshot)) = (&state.selected_path, &snapshot_cache)
            && !snapshot.nodes.iter().any(|node| &node.path == path)
        {
            // Selected node was removed/rebuilt: clear the
            // stale selection instead of retaining it.
            state.selected_path = None;
        }
        (state.mask, state.tree_on, state.selected_path.clone())
    };
    let inspector_on = inspector_mask != 0;
    ctx.bind_button(ButtonId(1701), diag_key(), |state: &mut LayoutDiagState| {
        state.mask = if state.mask == 0 { 0xFF } else { 0 };
        true
    });
    for (index, bit) in [1u8, 2, 4, 8, 16, 32, 64, 128].iter().enumerate() {
        let bit = *bit;
        ctx.bind_button(
            ButtonId(1740 + index as u64),
            diag_key(),
            move |state: &mut LayoutDiagState| {
                state.mask ^= bit;
                true
            },
        );
    }
    ctx.bind_button(ButtonId(1748), diag_key(), |state: &mut LayoutDiagState| {
        state.tree_on = !state.tree_on;
        true
    });
    ctx.bind_button(ButtonId(1749), diag_key(), |state: &mut LayoutDiagState| {
        if let Some(path) = &mut state.selected_path
            && path.len() > 1
        {
            path.pop();
            true
        } else {
            false
        }
    });
    ctx.set_layout_debug_config(LayoutDebugConfig {
        overflow: inspector_mask & 1 != 0,
        bounds: inspector_mask & 2 != 0,
        padding: inspector_mask & 4 != 0,
        safe_area: inspector_mask & 8 != 0,
        hit_regions: inspector_mask & 16 != 0,
        constraints: inspector_mask & 32 != 0,
        baselines: inspector_mask & 64 != 0,
        damage: inspector_mask & 128 != 0,
    });
    ctx.set_inspector_enabled(tree_on);
    let overflow_reports = ctx.overflow_reports().to_vec();
    let overflow_count = overflow_reports.len();
    if let Some(snapshot) = &snapshot_cache {
        for (index, node) in snapshot.nodes.iter().take(40).enumerate() {
            let path = node.path.clone();
            ctx.bind_button(
                ButtonId(1750 + index as u64),
                diag_key(),
                move |state: &mut LayoutDiagState| {
                    state.selected_path = Some(path.clone());
                    true
                },
            );
        }
    }
    let _ = inspector_on;

    let column_row = Column::new()
        .spacing(6)
        .child(
            Column::new()
                .spacing(2)
                .child(bx(RED, 30, 8))
                .child(bx(GREEN, 20, 8)),
        )
        .child(
            Row::new()
                .spacing(2)
                .child(bx(BLUE, 8, 14))
                .child(bx(RED, 8, 20)),
        )
        .build();

    let container_padding = Row::new()
        .spacing(8)
        .child(
            Container::new()
                .child(Text::new("Container").color(INK))
                .background(BLUE)
                .padding(6),
        )
        .child(
            Padding::new(6)
                .child(Text::new("Padding").color(ink))
                .background(GREEN),
        )
        .build();

    let align_grid = Column::new()
        .spacing(6)
        .child(
            SizedBox::new()
                .size(150, 48)
                .background(TRACK)
                .child(Center::new(bx(RED, 16, 16))),
        )
        .child(
            Row::new()
                .spacing(6)
                .child(
                    SizedBox::new().size(56, 40).background(TRACK).child(
                        Align::new(bx(RED, 12, 12))
                            .horizontal(HorizontalAlignment::Start)
                            .vertical(VerticalAlignment::Start),
                    ),
                )
                .child(
                    SizedBox::new().size(56, 40).background(TRACK).child(
                        Align::new(bx(GREEN, 12, 12))
                            .horizontal(HorizontalAlignment::Center)
                            .vertical(VerticalAlignment::Center),
                    ),
                )
                .child(
                    SizedBox::new().size(56, 40).background(TRACK).child(
                        Align::new(bx(BLUE, 12, 12))
                            .horizontal(HorizontalAlignment::End)
                            .vertical(VerticalAlignment::End),
                    ),
                ),
        )
        .build();

    let sizes = Row::new()
        .spacing(8)
        .child(
            Column::new()
                .spacing(6)
                .child(SizedBox::new().size(70, 22).background(RED))
                .child(
                    ConstrainedBox::new(BoxConstraints::new(50, None, 16, None))
                        .child(bx(GREEN, 8, 8))
                        .background(GREEN),
                )
                .child(
                    ConstrainedBox::new(BoxConstraints::max(34, 12))
                        .child(bx(BLUE, 80, 20))
                        .background(BLUE),
                ),
        )
        .build();

    let flex_demo = Column::new()
        .spacing(6)
        .stretch()
        .child(
            Row::new()
                .child(Text::new("izq").color(ink))
                .child(Spacer::new())
                .child(Text::new("der").color(ink)),
        )
        .child(
            Row::new()
                .child(Expanded::new(bx(RED, 0, 12)))
                .child(Expanded::new(bx(GREEN, 0, 12)).flex(2))
                .child(Expanded::new(bx(BLUE, 0, 12)).flex(3)),
        )
        .build();

    let main_alignments = Column::new()
        .spacing(6)
        .child(Text::new("Start").color(ink))
        .child(main_row(MainAxisAlignment::Start))
        .child(Text::new("Center").color(ink))
        .child(main_row(MainAxisAlignment::Center))
        .child(Text::new("End").color(ink))
        .child(main_row(MainAxisAlignment::End))
        .child(Text::new("SpaceBetween").color(ink))
        .child(main_row(MainAxisAlignment::SpaceBetween))
        .child(Text::new("SpaceAround").color(ink))
        .child(main_row(MainAxisAlignment::SpaceAround))
        .child(Text::new("SpaceEvenly").color(ink))
        .child(main_row(MainAxisAlignment::SpaceEvenly))
        .build();

    let cross_cell = |child: View| SizedBox::new().size(60, 16).background(TRACK).child(child);
    let cross_alignments = Row::new()
        .spacing(10)
        .child(cross_cell(
            Column::new()
                .cross_alignment(CrossAxisAlignment::Start)
                .child(bx(RED, 12, 10))
                .build(),
        ))
        .child(cross_cell(
            Column::new()
                .cross_alignment(CrossAxisAlignment::Center)
                .child(bx(GREEN, 12, 10))
                .build(),
        ))
        .child(cross_cell(
            Column::new()
                .cross_alignment(CrossAxisAlignment::End)
                .child(bx(BLUE, 12, 10))
                .build(),
        ))
        .child(
            SizedBox::new()
                .width(60)
                .background(TRACK)
                .child(Column::new().stretch().child(bx(RED, 12, 10))),
        )
        .build();

    let overflow = SizedBox::new()
        .size(90, 26)
        .background(TRACK)
        .child(
            Column::new()
                .child(bx(RED, 40, 14))
                .child(bx(GREEN, 40, 14))
                .child(bx(BLUE, 40, 14)),
        )
        .build();

    let nested = ConstrainedBox::new(BoxConstraints::max(150, 60))
        .child(
            Column::new()
                .spacing(4)
                .child(
                    Row::new()
                        .spacing(4)
                        .child(bx(RED, 16, 12))
                        .child(Expanded::new(bx(GREEN, 0, 12))),
                )
                .child(Text::new("nested").color(ink)),
        )
        .background(BLUE)
        .padding(6)
        .build();

    // Phase 07H.2 diagnostics demos.
    let overflow_box = |policy: OverflowPolicy, label: &'static str| {
        Column::new()
            .spacing(2)
            .child(
                ConstrainedBox::new(BoxConstraints::max(90, 26))
                    .background(TRACK)
                    .overflow(policy)
                    .child(
                        Column::new()
                            .child(bx(RED, 40, 14))
                            .child(bx(GREEN, 40, 14))
                            .child(bx(BLUE, 40, 14)),
                    ),
            )
            .child(Text::new(label).color(ink))
            .build()
    };
    let flag_labels = [
        (1740u64, 1u8, "Overflow"),
        (1741, 2, "Bounds"),
        (1742, 4, "Padding"),
        (1743, 8, "SafeArea"),
        (1744, 16, "Hit"),
        (1745, 32, "Constraints"),
        (1746, 64, "Baselines"),
        (1747, 128, "Damage"),
    ];
    let mut inspector_column = Column::new().spacing(6);
    inspector_column = inspector_column
        .child(
            Button::new(if inspector_on {
                "Layout inspector: ON (all)"
            } else {
                "Layout inspector: OFF (all)"
            })
            .id(ButtonId(1701)),
        )
        .child(responsive_row(
            ctx,
            flag_labels
                .iter()
                .map(|(id, bit, label)| {
                    let on = inspector_mask & bit != 0;
                    Button::new(format!("{label}: {}", if on { "ON" } else { "OFF" }))
                        .id(ButtonId(*id))
                        .build()
                })
                .collect(),
        ))
        .child(wrapped_text(
            theme,
            format!(
                "With the inspector active (debug builds only) overflows show yellow/black stripes. Last-frame reports: {overflow_count}."
            ),
        ));
    for report in overflow_reports.iter().take(6) {
        inspector_column = inspector_column.child(wrapped_text(
            theme,
            format!(
                "overflow {} {:?} +{}px alloc {:?} measured {:?} path {:?}",
                report.kind,
                report.axis,
                report.amount,
                report.allocated,
                report.measured,
                report.path
            ),
        ));
    }
    inspector_column = inspector_column.child(responsive_row(
        ctx,
        vec![
            overflow_box(OverflowPolicy::Visible, "Visible"),
            overflow_box(OverflowPolicy::Clip, "Clip"),
            overflow_box(OverflowPolicy::Allow, "Allow"),
        ],
    ));
    // Live tree panel (M09.2): snapshot from the previous
    // applied frame, redacted; click a row to inspect it.
    inspector_column = inspector_column
        .child(
            Button::new(if tree_on {
                "Live tree: capturing"
            } else {
                "Live tree: capture snapshot"
            })
            .id(ButtonId(1748)),
        )
        .child(Button::new("Select parent").id(ButtonId(1749)));
    if tree_on {
        match &snapshot_cache {
            Some(snapshot) => {
                inspector_column = inspector_column.child(wrapped_text(
                    theme,
                    format!(
                        "Snapshot frame {} · {} nodes{} (texts redacted: lengths only)",
                        snapshot.frame_id,
                        snapshot.nodes.len(),
                        if snapshot.truncated {
                            " (truncated)"
                        } else {
                            ""
                        }
                    ),
                ));
                for (index, node) in snapshot.nodes.iter().take(40).enumerate() {
                    let indent = "  ".repeat(node.path.len());
                    let marker = if node.focused { " [focus]" } else { "" };
                    let selected = selected_path.as_ref() == Some(&node.path);
                    inspector_column = inspector_column.child(
                        Button::new(format!("{indent}{} #{}{marker}", node.kind, node.id))
                            .id(ButtonId(1750 + index as u64))
                            .selected(selected)
                            .build(),
                    );
                }
                if let Some(selected) = selected_path
                    .as_ref()
                    .and_then(|path| snapshot.nodes.iter().find(|node| &node.path == path))
                {
                    inspector_column = inspector_column.child(wrapped_text(
                        theme,
                        format!(
                            "Selected #{} {} · logical {:?} · physical {:?} · measured {:?} · constraints {:?} · overflow {:?} · hit {:?} · focus depth {:?} · role {:?} · text {} chars",
                            selected.id,
                            selected.kind,
                            selected.logical_bounds,
                            selected.physical_bounds,
                            selected.measured,
                            selected.constraints,
                            selected.overflow,
                            selected.hit_bounds,
                            selected.overlay_depth,
                            selected.semantics_role,
                            selected.text_len.unwrap_or(0),
                        ),
                    ));
                }
            }
            None => {
                inspector_column = inspector_column.child(wrapped_text(
                    theme,
                    "No snapshot yet: it is captured on the next applied frame.",
                ));
            }
        }
    }
    let inspector_demo = inspector_column.build();

    let safe_demo = responsive_row(
        ctx,
        vec![
            SafeArea::new(bx(GREEN, 54, 26))
                .minimum(EdgePadding::new(16, 20, 16, 8))
                .background(TRACK)
                .build(),
            SafeArea::new(bx(BLUE, 54, 26))
                .minimum_all(10)
                .top(false)
                .background(TRACK)
                .build(),
        ],
    );

    let lb_demo = Column::new()
        .spacing(6)
        .child(
            ConstrainedBox::new(BoxConstraints::max(190, 90))
                .background(TRACK)
                .padding(6)
                .child(LayoutBuilder::new(lb_key(), lb_child).build_with_context(ctx)),
        )
        .child(
            LayoutBuilder::new(WidgetKey::new("gallery-layout", "builder-page"), lb_child)
                .build_with_context(ctx),
        )
        .build();

    // Migrated to `ui!` (Phase M02): identical setters,
    // values and order as the builder form it replaces.
    let wrap_demo = ui! {
        Wrap {
            spacing: 6.0,
            SizedBox { width: 70.0, height: 18.0, background: RED }
            SizedBox { width: 50.0, height: 18.0, background: GREEN }
            SizedBox { width: 90.0, height: 18.0, background: BLUE }
            SizedBox { width: 40.0, height: 18.0, background: RED }
            SizedBox { width: 80.0, height: 18.0, background: GREEN }
            SizedBox { width: 60.0, height: 18.0, background: BLUE }
        }
    };

    // Align-Start inside the SizedBox pins the stack to
    // its base size (a stretched section would anchor
    // `right` at the page edge instead).
    let stack_demo = SizedBox::new()
        .size(170, 64)
        .child(
            Align::new(
                Stack::new()
                    .child(bx(TRACK, 150, 64))
                    .child(Positioned::new(bx(RED, 26, 18)).right(8).top(6))
                    .child(Positioned::new(bx(GREEN, 26, 18)).left(8).bottom(6)),
            )
            .horizontal(HorizontalAlignment::Start)
            .vertical(VerticalAlignment::Start),
        )
        .build();

    // Migrated to `ui!` (Phase M02): `loose: true` is the
    // flag form of the argless `loose()` setter.
    let flexible_demo = ui! {
        SizedBox {
            width: 200.0,
            height: 20.0,
            background: TRACK,
            Row {
                Flexible {
                    loose: true,
                    SizedBox { width: 12.0, height: 12.0, background: RED }
                }
                SizedBox { width: 24.0, height: 12.0, background: GREEN }
                Flexible {
                    SizedBox { width: 12.0, height: 12.0, background: BLUE }
                }
            }
        }
    };

    // Phase M02 `ui!` showcase: Length keywords, SafeArea,
    // conditionals, iteration, Scroll, const-id event
    // routing (ButtonId 1701 is the inspector toggle bound
    // above) and a stateful Slider through the explicit
    // `ui!(ctx; ...)` form. Claim/insertion order follows
    // source order.
    let ui_demo = ui!(ctx;
        Column {
            spacing: 8.0,
            padding: 8.0,
            stretch: true,
            Text("Declarative ui!") { font_size: 20.0, color: ink }
            Container {
                width: Percent(80.0),
                height: Auto,
                background: BLUE,
                padding: 6.0,
                Text("Percent(80.0) = 80% of the width") { color: INK }
            }
            SafeArea {
                minimum_all: 8.0,
                background: TRACK,
                Text("SafeArea via ui!") { color: ink }
            }
            if inspector_on {
                Text("if branch: inspector active") { color: ink }
            } else {
                Text("else branch: inspector inactive") { color: ink }
            }
            for i in 0..3 {
                Text(format!("ui row {i}")) { color: ink }
            }
            Slider(
                WidgetKey::new("gallery-layout", "ui-slider"),
                ButtonId(1702),
            ) {
                range: (0.0, 100.0),
                initial: 40.0,
                step: 5.0,
                themed: true,
            }
            Button(if inspector_on {
                "Inspector ON (tap to turn off)"
            } else {
                "Inspector OFF (tap to turn on)"
            }) {
                on_click: ButtonId(1701)
            }
            SizedBox {
                width: 220.0,
                height: 84.0,
                VerticalScroll(ScrollId(1703)) {
                    Column {
                        spacing: 4.0,
                        for i in 0..6 {
                            Text(format!("scroll ui {i}")) { color: ink }
                        }
                    }
                }
            }
        }
    );

    Column::new()
        .spacing(16)
        .stretch()
        .child(section(
            theme,
            "Column and Row",
            "Vertical and horizontal stacks with gap.",
            column_row,
        ))
        .child(section(
            theme,
            "Container and Padding",
            "A child with background, or a uniform inset.",
            container_padding,
        ))
        .child(section(
            theme,
            "Center and Align",
            "Centering and alignment inside assigned boxes.",
            align_grid,
        ))
        .child(section(
            theme,
            "SizedBox and ConstrainedBox",
            "Exact, minimum, and maximum sizes.",
            sizes,
        ))
        .child(section(
            theme,
            "Spacer and Expanded (flex)",
            "Weights 1:2:3; the remainder goes to the last flexible.",
            flex_demo,
        ))
        .child(section(
            theme,
            "MainAxisAlignment",
            "Six distributions along the main axis.",
            main_alignments,
        ))
        .child(section(
            theme,
            "CrossAxisAlignment",
            "Cross-axis position: Start, Center, End, and Stretch.",
            cross_alignments,
        ))
        .child(section(
            theme,
            "Overflow and clipping",
            "Content larger than the box: clipped to its bounds.",
            overflow,
        ))
        .child(section(
            theme,
            "Nested composition",
            "Flexible row inside a constrained box.",
            nested,
        ))
        .child(section(
            theme,
            "Overflow diagnostics (07H.2)",
            "Stripes at the overflowing edge and Visible/Clip/Allow policies per node.",
            inspector_demo,
        ))
        .child(section(
            theme,
            "SafeArea",
            "Per-side minimums; unconsumed insets apply once when nesting.",
            safe_demo,
        ))
        .child(section(
            theme,
            "LayoutBuilder",
            "Measured local constraints: narrow box stacks, page width rows.",
            lb_demo,
        ))
        .child(section(
            theme,
            "Wrap",
            "Greedy packing into lines within the available width.",
            wrap_demo,
        ))
        .child(section(
            theme,
            "Stack and Positioned",
            "Overlapping layers anchored by edges over the base.",
            stack_demo,
        ))
        .child(section(
            theme,
            "Flexible (tight/loose)",
            "Loose keeps its measured size inside the reserved space; tight fills it.",
            flexible_demo,
        ))
        .child(section(
            theme,
            "Declarative ui! (M02)",
            "Length, SafeArea, if/for, Scroll, id events, and a stateful Slider written with the ui! macro.",
            ui_demo,
        ))
        .child(section(
            theme,
            "Render transforms (M06.2)",
            "Layout is untouched: rotation, scale and translation paint around the transform origin, hit testing follows the inverse transform, and drag changes the gesture-driven scale.",
            {
                let demo = ctx
                    .state::<TransformDemoState>(
                        &WidgetKey::new("gallery-layout", "transform"),
                        || TransformDemoState {
                            taps: Signal::new(0),
                            scale: Signal::new(1.0),
                        },
                    )
                    .clone();
                let taps = demo.taps.clone();
                let gesture_scale = demo.scale.clone();
                let taps_now = ctx.observe(&demo.taps);
                let scale_now = ctx.observe(&demo.scale);
                let rotated_button = Button::new(format!("rotated taps: {taps_now}"))
                    .callback(ctx, "transform-tap", move || {
                        taps.set(taps.get() + 1);
                    });
                let scaled_box = Transform::new()
                    .scale(scale_now)
                    .child(bx(RED, 48, 32));
                let gesture_detector = GestureDetector::new()
                    .key(WidgetKey::new("gallery-layout", "transform-gesture"))
                    .on_pan_update(move |event| {
                        let next = (gesture_scale.get() + event.delta.1 * 0.005).clamp(0.4, 2.5);
                        gesture_scale.set(next);
                    })
                    .child_ctx(ctx, scaled_box)
                    .build(ctx);
                Column::new()
                    .spacing(10)
                    .child(
                        Row::new()
                            .spacing(16)
                            .child(
                                Transform::new()
                                    .rotation(0.6)
                                    .child(bx(RED, 56, 28)),
                            )
                            .child(
                                Transform::new()
                                    .scale(1.6)
                                    .child(bx(GREEN, 40, 24)),
                            )
                            .child(
                                Transform::new()
                                    .translation(0.0, 10.0)
                                    .child(bx(BLUE, 48, 24)),
                            ),
                    )
                    // M06.6: elevation shadows stay blurred
                    // under rotation (silhouette layer), not
                    // hard-edged halos.
                    .child(
                        Row::new()
                            .spacing(12)
                            .child(
                                Transform::new()
                                    .rotation(-0.35)
                                    .child(
                                        Container::new()
                                            .size(56, 28)
                                            .background(RED)
                                            .elevation(10)
                                            .build(),
                                    ),
                            )
                            .child(Text::new("elevated + rotated").color(ink)),
                    )
                    .child(
                        Row::new()
                            .spacing(12)
                            .child(
                                Transform::new()
                                    .rotation(-0.25)
                                    .child_ctx(ctx, rotated_button),
                            )
                            .child(Text::new("button rotated -0.25 rad").color(ink)),
                    )
                    .child(gesture_detector)
                    .child(
                        Text::new(format!(
                            "drag the red box vertically: scale {:.2} (pinch needs two fingers)",
                            ctx.observe(&demo.scale)
                        ))
                        .color(ink),
                    )
                    .build()
            },
        ))
        .build()
}
