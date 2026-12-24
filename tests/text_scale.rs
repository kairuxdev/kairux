//! System text scale: measurement, painting, caches, opt-out
//! and builder access.

use kairux::app::{AppConfig, Application};
use kairux::material::MaterialTheme;
use kairux::runtime::Runtime;
use kairux::typography::TextWrap;
use kairux::widgets::{
    AccessibilityRole, Avatar, BuildContext, Column, SemanticsNode, SizedBox, StateStore, Text,
    TextField, WidgetKey,
};
use kairux::{ButtonId, Color, Frame, View};

const INK: Color = Color(0, 0, 0);
const PAPER: Color = Color(255, 255, 255);

fn frame() -> Frame {
    Frame::new(320, 240, PAPER).unwrap()
}

fn size(frame: &Frame, view: &View) -> (usize, usize) {
    frame.intrinsic_size(view).unwrap()
}

#[test]
fn explicit_sizes_measure_exactly_like_the_scaled_size() {
    let mut scaled = frame();
    assert!(scaled.set_text_scale(2.0));
    let text = |px: f32| Text::new("Scaled text").size(px).color(INK).build();
    assert_eq!(size(&scaled, &text(15.0)), size(&frame(), &text(30.0)));
}

#[test]
fn cached_frames_repaint_at_the_new_scale_and_back() {
    // A fixed box keeps every bound equal across scales, so only
    // cache invalidation can trigger the repaint.
    let view = |px: f32| {
        SizedBox::new()
            .size(300, 200)
            .child(Text::new("Repaint me").size(px).color(INK))
            .build()
    };
    let mut live = frame();
    live.render(&view(16.0)).unwrap();
    let original = live.pixels().to_vec();

    live.set_text_scale(1.5);
    live.render(&view(16.0)).unwrap();
    let mut reference = frame();
    reference.render(&view(24.0)).unwrap();
    assert!(live.pixels() == reference.pixels());

    live.set_text_scale(1.0);
    live.render(&view(16.0)).unwrap();
    assert!(live.pixels() == original.as_slice());
}

#[test]
fn wrapped_text_grows_taller_instead_of_wider() {
    let view = || {
        SizedBox::new()
            .width(120)
            .child(
                Text::new("several words that need wrapping")
                    .color(INK)
                    .wrap(TextWrap::Word),
            )
            .build()
    };
    let base = size(&frame(), &view());
    let mut scaled = frame();
    scaled.set_text_scale(2.0);
    let large = size(&scaled, &view());
    assert_eq!(large.0, base.0);
    assert!(large.1 > base.1 * 2, "{base:?} -> {large:?}");
}

#[test]
fn avatar_initials_ignore_the_scale() {
    let view = Avatar::new("AB").build();
    let mut live = frame();
    live.render(&view).unwrap();
    let original = live.pixels().to_vec();
    live.set_text_scale(2.0);
    live.render(&view).unwrap();
    assert!(live.pixels() == original.as_slice());
}

#[test]
fn invalid_scales_are_ignored_and_extremes_clamp() {
    let mut frame = frame();
    for invalid in [f32::NAN, f32::INFINITY, 0.0, -1.0, 1.0] {
        assert!(!frame.set_text_scale(invalid));
    }
    frame.set_text_scale(100.0);
    assert_eq!(frame.text_scale(), 4.0);
    frame.set_text_scale(0.01);
    assert_eq!(frame.text_scale(), 0.5);
}

struct App;

impl Application for App {
    fn build(&self, theme: &MaterialTheme) -> View {
        let mut store = StateStore::default();
        self.build_with_context(theme, &mut BuildContext::new(&mut store))
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        assert_eq!(ctx.text_scale(), ctx.viewport().text_scale);
        Column::new()
            .child(Text::new(format!("scale {}", ctx.text_scale())))
            .child(
                TextField::new(WidgetKey::new("scale", "field"), ButtonId(1))
                    .initial("hello")
                    .build(ctx),
            )
            .build()
    }
}

fn node(runtime: &Runtime<App>, role: AccessibilityRole) -> SemanticsNode {
    let tree = runtime.semantics_tree();
    tree.iter().find(|node| node.role == role).unwrap().clone()
}

#[test]
fn runtime_rebuilds_so_builders_and_fields_follow_the_scale() {
    let config: AppConfig =
        "width = 320\nheight = 240\ntheme = light\nfont = roboto\nbackend = cpu"
            .parse()
            .unwrap();
    let mut runtime = Runtime::new(config, App).unwrap();
    runtime.render().unwrap();
    let before = node(&runtime, AccessibilityRole::TextField).bounds.3;
    assert_eq!(
        node(&runtime, AccessibilityRole::Text).label.as_deref(),
        Some("scale 1")
    );

    runtime.set_text_scale(2.0);
    runtime.flush().unwrap();
    runtime.render().unwrap();
    assert_eq!(
        node(&runtime, AccessibilityRole::Text).label.as_deref(),
        Some("scale 2")
    );
    assert!(node(&runtime, AccessibilityRole::TextField).bounds.3 > before);
}
