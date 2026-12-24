//! M09.2 widget/layout inspector: snapshot hierarchy,
//! redaction, actual constraints, LAY-04 geometry,
//! transform/focus/overlay joins, truncation lifecycle
//! and disabled-state non-interference.

#[path = "common/mod.rs"]
mod common;

use common::config;
use kairux::app::Application;
use kairux::material::MaterialTheme;
use kairux::runtime::Runtime;
use kairux::widgets::{
    BuildContext, Button, Column, ConstrainedBox, Dialog, LayoutBuilder, SizedBox, Text, TextField,
    Transform, WidgetKey,
};
use kairux::{BoxConstraints, ButtonId, Color, View};

fn key(name: &str) -> WidgetKey {
    WidgetKey::new("insp", name)
}

const SECRET: &str = "hunter2secret";

struct InspApp {
    show_extra: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Application for InspApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = kairux::widgets::StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        self.build_with_context(theme, &mut ctx)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let extra = self.show_extra.load(std::sync::atomic::Ordering::SeqCst);
        let mut column = Column::new().spacing(4);
        column = column
            .child(Text::new("plain label").color(theme.colors.on_surface))
            .child(
                TextField::new(key("secret-field"), ButtonId(910))
                    .initial(SECRET)
                    .build(ctx),
            )
            .child(
                ConstrainedBox::new(BoxConstraints::max(190, 90))
                    .child(LayoutBuilder::new(key("lb"), |c| {
                        Text::new(format!("max={:?}", c.max_width))
                            .color(Color(10, 10, 10))
                            .build()
                    }))
                    .build(),
            )
            .child(
                ConstrainedBox::new(BoxConstraints::max(50, 400))
                    .child(
                        SizedBox::new()
                            .size(200, 24)
                            .background(Color(200, 30, 30))
                            .build(),
                    )
                    .build(),
            )
            .child(
                Transform::new().scale(2.0).child(
                    SizedBox::new()
                        .size(40, 20)
                        .child(Button::new("Scaled").id(ButtonId(911)).build()),
                ),
            );
        if extra {
            column = column.child(Text::new("ExtraNode").color(theme.colors.on_surface));
        }
        column
            .child(ctx.retained("insp-region", |_ctx| {
                Text::new("InsideRetained").color(Color(20, 20, 20)).build()
            }))
            .build()
    }
}

fn click_node(runtime: &mut Runtime<InspApp>, button_id: ButtonId) {
    let node = runtime
        .semantics_tree()
        .iter()
        .find(|n| n.button_id == Some(button_id))
        .expect("button node")
        .clone();
    let (x, y, w, h) = node.bounds;
    let (cx, cy) = ((x + w / 2.0) as usize, (y + h / 2.0) as usize);
    assert!(
        common::pointer_down(runtime, cx, cy, 1_000_000),
        "press hits {button_id:?}"
    );
    common::pointer_up(runtime, cx, cy, 1_000_001);
}

fn inspect_runtime(app: InspApp, w: usize, h: usize) -> Runtime<InspApp> {
    let extra = app.show_extra.clone();
    let mut runtime = Runtime::new(config(w, h), app).unwrap();
    runtime.set_inspector_enabled(true);
    // Force a recomposed frame (identical frames reuse):
    // flip the conditional node and click through a rebuild.
    extra.store(
        !extra.load(std::sync::atomic::Ordering::SeqCst),
        std::sync::atomic::Ordering::SeqCst,
    );
    click_node(&mut runtime, ButtonId(910));
    runtime.render().unwrap();
    runtime
}

#[test]
fn snapshot_hierarchy_identity_and_constraints() {
    let app = InspApp {
        show_extra: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
    };
    let mut runtime = inspect_runtime(app, 480, 800);
    let snapshot = runtime
        .inspector_snapshot()
        .expect("snapshot captured when enabled");
    assert!(snapshot.nodes.len() > 5);
    let root = &snapshot.nodes[0];
    assert!(
        root.path.is_empty() && root.parent.is_none(),
        "root first (pre-order)"
    );
    for node in &snapshot.nodes[1..] {
        assert!(
            node.parent.is_some(),
            "non-root nodes have parents: {node:?}"
        );
    }
    // Parent ordinals resolve to prefix paths.
    for node in &snapshot.nodes {
        if let Some(parent) = node.parent {
            assert_eq!(
                snapshot.nodes[parent as usize].path,
                node.path[..node.path.len() - 1],
                "parent linkage for {node:?}"
            );
        }
    }
    // LayoutBuilder node carries actual recorded constraints.
    let lb = snapshot
        .nodes
        .iter()
        .find(|n| n.has_layout_builder)
        .expect("layout builder node");
    let constraints = lb.constraints.expect("recorded constraints");
    assert_eq!(constraints.max_width, Some(190));
    // Measured vs allocated LAY-04 case: a 200px box inside
    // a 50px constraint. The child keeps its measured size
    // (allocated 200 by the parent's arrange), and the
    // 50px parent reports the right overflow.
    let wide = snapshot
        .nodes
        .iter()
        .find(|n| n.measured == (200, 24) && n.logical_bounds.2 == 200.0)
        .expect("wide measured node");
    let parent = snapshot
        .nodes
        .iter()
        .find(|n| Some(n.id) == wide.parent)
        .expect("constrained parent");
    assert_eq!(
        parent.logical_bounds.2, 50.0,
        "parent allocated by its constraint"
    );
    assert!(
        parent.overflow[2] >= 140,
        "right overflow on parent: {:?}",
        parent.overflow
    );
    // Retained boundary ownership by local index.
    let retained = snapshot
        .nodes
        .iter()
        .find(|n| n.retained_boundary.is_some())
        .expect("retained node");
    assert!(snapshot.retained_boundary_count >= 1);
    let _ = retained;
    runtime.render().unwrap();
}

#[test]
fn snapshot_redacts_text_and_never_exposes_keys() {
    let app = InspApp {
        show_extra: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
    };
    let mut runtime = inspect_runtime(app, 480, 800);
    let snapshot = runtime.inspector_snapshot().expect("snapshot");
    let rendered = format!("{snapshot:?}");
    assert!(!rendered.contains(SECRET), "field secret must never appear");
    assert!(
        !rendered.contains("secret-field"),
        "raw widget key scope/name must not appear"
    );
    assert!(
        !rendered.contains("hunter2"),
        "no secret substring anywhere"
    );
    let field = snapshot
        .nodes
        .iter()
        .find(|n| n.kind == "TextField")
        .expect("textfield node");
    assert_eq!(field.text_len, Some(SECRET.chars().count()));
    runtime.render().unwrap();
}

#[test]
fn snapshot_truncation_and_lifecycle() {
    let app = InspApp {
        show_extra: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
    };
    let mut runtime = Runtime::new(config(480, 800), app).unwrap();
    assert!(
        runtime.inspector_snapshot().is_none(),
        "disabled by default"
    );
    runtime.render().unwrap();
    assert!(runtime.inspector_snapshot().is_none(), "still disabled");

    runtime.set_inspector_node_limit(5);
    runtime.set_inspector_enabled(true);
    click_node(&mut runtime, ButtonId(910));
    runtime.render().unwrap();
    let snapshot = runtime.inspector_snapshot().expect("enabled capture");
    assert_eq!(snapshot.nodes.len(), 5);
    assert!(snapshot.truncated, "limit reached is reported");

    runtime.set_inspector_enabled(false);
    runtime.render().unwrap();
    assert!(
        runtime.inspector_snapshot().is_none(),
        "disable clears the snapshot"
    );
}

#[test]
fn snapshot_transform_focus_and_overlay_joins() {
    #[derive(Default)]
    struct FocusState {
        dialog_open: bool,
    }

    struct FocusApp;
    impl Application for FocusApp {
        fn build(&self, theme: &MaterialTheme) -> View {
            let mut store = kairux::widgets::StateStore::default();
            let mut ctx = BuildContext::new(&mut store);
            self.build_with_context(theme, &mut ctx)
        }
        fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
            let state_key = key("focus-state");
            let dialog_open = ctx
                .state::<FocusState>(&state_key, FocusState::default)
                .dialog_open;
            ctx.bind_button(ButtonId(925), state_key.clone(), |s: &mut FocusState| {
                s.dialog_open = true;
                true
            });
            let field = TextField::new(key("focus-field"), ButtonId(920)).build(ctx);
            let base = Column::new()
                .spacing(4)
                .child(Button::new("Open dialog").id(ButtonId(925)))
                .child(field)
                .child(
                    Transform::new().scale(2.0).child(
                        SizedBox::new()
                            .size(40, 20)
                            .child(Button::new("ScaledBtn").id(ButtonId(921)).build()),
                    ),
                )
                .build();
            let _ = theme;
            let views = if dialog_open {
                let dialog_content = ctx.with_overlay_scope(|ctx| {
                    Column::new()
                        .child(Text::new("DialogBody").color(Color(20, 20, 20)))
                        .child(TextField::new(key("dialog-field"), ButtonId(924)).build(ctx))
                        .build()
                });
                vec![
                    Dialog::new()
                        .title("Inspector dialog")
                        .content_ctx(ctx, dialog_content)
                        .actions(vec![kairux::widgets::DialogAction::new(
                            "DialogBtn",
                            ButtonId(922),
                        )])
                        .themed_with(theme)
                        .overlay(ctx),
                ]
            } else {
                Vec::new()
            };
            kairux::widgets::overlay_host(base, &ctx.viewport(), views, ButtonId(923))
        }
    }

    let mut runtime = Runtime::new(config(480, 800), FocusApp).unwrap();
    runtime.set_inspector_enabled(true);
    runtime.render().unwrap();
    runtime.request_focus(&key("focus-field")).unwrap();
    runtime.flush().unwrap();
    runtime.render().unwrap();
    // Open the dialog afterwards: base focus was captured
    // above (asserted below from the same snapshot), and
    // the dialog field must report trap depth 1.
    let open_node = runtime
        .semantics_tree()
        .iter()
        .find(|n| n.button_id == Some(ButtonId(925)))
        .expect("open dialog button")
        .clone();
    let (ox, oy, ow, oh) = open_node.bounds;
    assert!(runtime.pointer_down((ox + ow / 2.0) as usize, (oy + oh / 2.0) as usize));
    runtime.pointer_up((ox + ow / 2.0) as usize, (oy + oh / 2.0) as usize);
    runtime.render().unwrap();

    let snapshot = runtime.inspector_snapshot().expect("snapshot");
    let focused = snapshot
        .nodes
        .iter()
        .find(|n| n.focused)
        .expect("a focused node");
    assert_eq!(focused.kind, "TextField");
    assert_eq!(snapshot.focused_node, Some(focused.id));
    assert_eq!(focused.overlay_depth, Some(0), "base destination depth");

    let dialog_btn = snapshot
        .nodes
        .iter()
        .find(|n| n.button_id == Some(ButtonId(922)))
        .expect("dialog button node");
    let _ = dialog_btn;
    let dialog_field = snapshot
        .nodes
        .iter()
        .find(|n| n.kind == "TextField" && !n.focused)
        .expect("dialog text field node");
    assert_eq!(
        dialog_field.overlay_depth,
        Some(1),
        "overlay destination depth"
    );

    let scaled = snapshot
        .nodes
        .iter()
        .find(|n| n.button_id == Some(ButtonId(921)))
        .expect("scaled button node");
    let hit = scaled.hit_bounds.expect("transformed hit bounds");
    assert!(
        hit.2 <= scaled.logical_bounds.2,
        "layout-space hit rect is the registered clip (transform applies at query): hit {hit:?} logical {:?}",
        scaled.logical_bounds
    );
    assert!(
        scaled.presented_bounds.2 > scaled.logical_bounds.2 * 1.8,
        "presented bounds reflect the transform: {:?}",
        scaled.presented_bounds
    );
}

#[test]
fn snapshot_density_and_disabled_non_interference() {
    // Fractional density: physical = logical * density.
    let app = InspApp {
        show_extra: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
    };
    let extra = app.show_extra.clone();
    let mut runtime = Runtime::new(config(240, 400), app).unwrap();
    runtime.set_inspector_enabled(true);
    extra.store(true, std::sync::atomic::Ordering::SeqCst);
    click_node(&mut runtime, ButtonId(910));
    runtime
        .dispatch(kairux::runtime::Event::Resize {
            width: 240,
            height: 400,
            density: 2.0,
        })
        .unwrap();
    runtime.render().unwrap();
    let snapshot = runtime.inspector_snapshot().expect("snapshot");
    assert!(
        snapshot.density >= 2.0,
        "density applied: {}",
        snapshot.density
    );
    let node = snapshot
        .nodes
        .iter()
        .find(|n| n.kind == "Typography")
        .expect("text node");
    assert!(
        (node.physical_bounds.2 - node.presented_bounds.2 * snapshot.density).abs() < 0.01,
        "physical = presented * density"
    );

    // Disabled inspector: pixel-identical output vs enabled.
    let make = |enabled: bool| {
        let app = InspApp {
            show_extra: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
        };
        let mut runtime = Runtime::new(config(320, 300), app).unwrap();
        if enabled {
            runtime.set_inspector_enabled(true);
        }
        runtime.render().unwrap();
        runtime
    };
    let off = make(false);
    let on = make(true);
    assert_eq!(
        off.frame().pixels(),
        on.frame().pixels(),
        "inspector capture must not change rendering"
    );
    assert_eq!(
        off.frame().frame_stats().draw_commands,
        on.frame().frame_stats().draw_commands
    );
}
