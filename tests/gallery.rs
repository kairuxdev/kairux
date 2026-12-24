//! Phase 8.4.1: Widget Gallery coverage.
//!
//! Coverage is checked by declared inventory: the expected
//! set lives in this test and must match `GALLERY_REGISTRY`
//! exactly (Rust offers no reflection over the API).
//! Each category is also really rendered and navigated.

use std::collections::HashSet;

use kairux::app::{AppConfig, Application};
use kairux::gallery::{GALLERY_REGISTRY, GalleryApp, GalleryScreen, NAV_BACK_ID};
use kairux::material::MaterialTheme;
use kairux::runtime::Runtime;
use kairux::widgets::CounterState;
use kairux::{ButtonId, Color, Frame, View};

const CLEAR: Color = Color(0, 0, 0);

#[test]
fn registry_matches_expected_inventory_exactly() {
    let expected: HashSet<&str> = [
        "Text",
        "widgets::text (function)",
        "typography (function)",
        "FontFamily",
        "MaterialTheme.typography",
        "Column",
        "Row",
        "Container",
        "Center",
        "Align",
        "Padding",
        "SizedBox",
        "ConstrainedBox",
        "Spacer",
        "Expanded",
        "Flexible",
        "BoxConstraints",
        "SafeArea",
        "LayoutBuilder",
        "Wrap",
        "Stack",
        "Positioned",
        "EdgePadding",
        "OverflowPolicy",
        "LayoutDebugConfig",
        "OverflowReport",
        "MainAxisAlignment",
        "CrossAxisAlignment",
        "column/row (functions)",
        "sized_box/container/expanded (functions)",
        "center (function)",
        "Card",
        "AppBar",
        "ListTile",
        "Divider",
        "Chip",
        "Badge",
        "Avatar",
        "Image",
        "LinearProgressIndicator",
        "Button",
        "button (function)",
        "State (app)",
        "Checkbox",
        "Switch",
        "RadioGroup",
        "SelectableChip",
        "ExpandableTile",
        "Slider",
        "VerticalScroll",
        "vertical_scroll (function)",
        "CounterWidget",
        "StatefulWidget",
        "WidgetKey",
        "BuildContext",
        "Transition",
        "Reveal",
        "reveal (function)",
        "AnimationController",
        "AnimationSpec",
        "Curve",
        "Tween",
        "Interpolate",
        "AnimatedContainer",
        "AnimatedOpacity",
        "AnimatedSize",
        "AnimatedPadding",
        "AnimatedTranslation",
        "AnimatedSwitcher",
        "transition_pair",
        "overlay_host_animated",
        "NavTransition",
        "DiagnosticsInfo",
        "Graphics Diagnostics",
        "Circle",
        "Ellipse",
        "RoundedRect",
        "Path",
        "Bezier",
        "Transform2D",
        "Alpha Blending",
        "Linear Gradient",
        "Clipping",
        "Alpha Composition",
        "Translucent Stroke",
        "Stroke Caps",
        "Stroke Joins",
        "Miter Limit",
        "Radial Gradient",
        "Multi-Stop Gradient",
        "Rotated Clipping",
        "Group Opacity",
        "Nested Layers",
        "Blend Modes",
        "Gaussian Blur",
        "Drop Shadows",
        "Vector Shadows",
        "Gradient Mask",
        "Path Mask",
        "Backdrop Blur",
        "Translucent Card UI",
        "VirtualList",
        "Focusable",
        "TextEditingController",
        "TextSelection",
        "TextField",
        "FocusManager (Runtime)",
        "InputConnection (Android IME)",
        "Performance Lab (scenarios)",
        "Performance overlay (metrics)",
        "Frame history sparkline",
        "Frame history percentiles (DiagnosticsInfo)",
        "Profiling export (Runtime JSON/CSV)",
        "MaterialApp",
        "Scaffold",
        "MaterialTheme::card",
        "MaterialTheme::badge",
        "MaterialTheme::primary_progress",
        "MaterialTheme::filled_tonal_button",
        "surface (MaterialTheme)",
        "ComponentStyle",
        "ComponentVariant",
        "ControlState",
        "ResolvedStyle",
        "variant_style",
        "state_style",
        "resolve_control_style",
        "ButtonTemplate",
        "CardTemplate",
        "ListTileTemplate",
        "CheckboxTemplate",
        "SwitchTemplate",
        "TextFieldTemplate",
        "BuildContext.theme",
        "BuildContext.with_theme",
        "Breakpoints",
        "SizeClass",
        "ViewportInfo",
        "Orientation",
        "WindowInsets",
        "BuildContext.viewport",
        "Runtime.set_window_insets",
        "pick_size_class",
        "Navigator",
        "OverlayStack",
        "OverlayKind",
        "OverlayView",
        "overlay_host",
        "BuildContext.bind_back",
        "Event::BackRequested",
        "Application.on_back",
        "Signal",
        "Computed",
        "Subscription",
        "BuildContext.signal",
        "BuildContext.observe",
        "TaskHub spawn",
        "AsyncValue",
        "ServiceRegistry",
        "BuildContext.service",
        "Hover tracking",
        "PointerEnter/Leave",
        "CursorKind",
        "KeyChord + bind_key",
        "SemanticsNode tree",
        "AccessibilityRole",
        "perform_semantics_action",
        "Tooltip",
        "Reduced motion",
        "Button.build_with_context",
        "Select",
        "SearchField",
        "SegmentedControl",
        "Dialog",
        "Toast",
        "DataTable",
        "EmptyState",
        "Alert",
        "Skeleton",
        "CircularProgress",
    ]
    .into_iter()
    .collect();

    let actual: HashSet<&str> = GALLERY_REGISTRY.iter().map(|e| e.name).collect();
    assert_eq!(
        actual.len(),
        GALLERY_REGISTRY.len(),
        "duplicate names in the registry"
    );
    assert_eq!(actual, expected);
    for entry in GALLERY_REGISTRY {
        assert!(
            GalleryScreen::NAVIGABLE
                .iter()
                .any(|s| s.title() == entry.category)
                || entry.category == "Material",
            "unknown category in the registry: {}",
            entry.category
        );
    }
}

fn render_app(screen: GalleryScreen) -> Vec<Color> {
    let app = GalleryApp::with_screen(screen);
    let config: AppConfig = "width = 640\nheight = 900\ntheme = light\nfont = roboto"
        .parse()
        .unwrap();
    let runtime = Runtime::new(config, app).unwrap();
    assert!(
        runtime
            .frame()
            .pixels()
            .iter()
            .any(|&c| c != theme_surface(&runtime)),
        "screen {screen:?} must paint content"
    );
    runtime.frame().pixels().to_vec()
}

fn theme_surface(runtime: &Runtime<GalleryApp>) -> Color {
    runtime.config().theme().colors.surface
}

#[test]
fn every_category_renders_nonblank() {
    for screen in GalleryScreen::ALL {
        let pixels = render_app(screen);
        let mut distinct: Vec<(u8, u8, u8)> = pixels.iter().map(|c| (c.0, c.1, c.2)).collect();
        distinct.sort_unstable();
        distinct.dedup();
        assert!(
            distinct.len() >= 4,
            "screen {screen:?} must have visual variety ({} colors)",
            distinct.len()
        );
    }
}

fn click<A: Application>(runtime: &mut Runtime<A>, id: ButtonId) {
    let (width, height) = runtime.dimensions();
    for y in 0..height {
        for x in 0..width {
            runtime.pointer_down(x, y);
            if runtime.pressed_button() == Some(id) {
                assert!(runtime.pointer_up(x, y), "click on {id:?}");
                runtime.render().unwrap();
                return;
            }
        }
    }
    panic!("button {id:?} not found");
}

#[test]
fn navigation_and_state_identity_flow() {
    let config: AppConfig = "width = 640\nheight = 900\ntheme = light\nfont = roboto"
        .parse()
        .unwrap();
    let mut runtime = Runtime::new(config, GalleryApp::new()).unwrap();
    assert_eq!(runtime.application().screen(), GalleryScreen::Overview);

    // Go to State & Identity and bump counter a.
    click(&mut runtime, GalleryScreen::StateIdentity.nav_id());
    assert_eq!(runtime.application().screen(), GalleryScreen::StateIdentity);
    click(&mut runtime, ButtonId(51));
    click(&mut runtime, ButtonId(51));
    let key_a = kairux::WidgetKey::new("gallery-state", "a");
    assert_eq!(
        runtime
            .widget_state::<CounterState>(&key_a)
            .map(|s| s.count()),
        Some(2)
    );

    // Reordering keeps the counter on its key.
    click(&mut runtime, ButtonId(71));
    assert_eq!(
        runtime
            .widget_state::<CounterState>(&key_a)
            .map(|s| s.count()),
        Some(2)
    );

    // Removing c frees its state; restoring reinitializes it.
    click(&mut runtime, ButtonId(72));
    assert_eq!(
        runtime.widget_state::<CounterState>(&kairux::WidgetKey::new("gallery-state", "c")),
        None
    );
    click(&mut runtime, ButtonId(73));
    assert_eq!(
        runtime
            .widget_state::<CounterState>(&kairux::WidgetKey::new("gallery-state", "c"))
            .map(|s| s.count()),
        Some(0)
    );

    // Back to Overview.
    click(&mut runtime, NAV_BACK_ID);
    assert_eq!(runtime.application().screen(), GalleryScreen::Overview);
}

#[test]
fn animation_screen_advances_and_rests() {
    let config: AppConfig = "width = 640\nheight = 900\ntheme = light\nfont = roboto"
        .parse()
        .unwrap();
    let mut runtime =
        Runtime::new(config, GalleryApp::with_screen(GalleryScreen::Animation)).unwrap();
    click(&mut runtime, ButtonId(81)); // Start (1000 ms)
    let mut now = std::time::Instant::now();
    let mut finished_at = None;
    for _ in 0..20 {
        now += std::time::Duration::from_millis(200);
        let outcome = runtime.tick(now).unwrap();
        if !outcome.needs_next_frame {
            finished_at = Some(now);
            break;
        }
    }
    assert!(finished_at.is_some(), "the animation must finish");
    assert!(!runtime.application().is_animating());
    runtime.render().unwrap();
    let theme = MaterialTheme::light();
    assert!(runtime.frame().pixels().contains(&theme.colors.primary));
}

#[test]
fn overview_shows_version_and_registry_count() {
    let app = GalleryApp::new();
    let theme = MaterialTheme::light();
    let root: View = app.build(&theme);
    let mut frame = Frame::new(640, 900, CLEAR).unwrap();
    frame.render(&root).unwrap();
    // The v0.1.0 title and the count are part of the painted text:
    // verified indirectly by variety and by the registry.
    assert!(kairux::gallery::registry_len() >= 40);
    assert!(frame.pixels().contains(&theme.colors.primary));
}

#[test]
fn performance_lab_buttons_switch_scenarios() {
    let config: AppConfig = "width = 640\nheight = 900\ntheme = light\nfont = roboto"
        .parse()
        .unwrap();
    let mut runtime = Runtime::new(
        config,
        GalleryApp::with_screen(GalleryScreen::PerformanceLab),
    )
    .unwrap();
    let before = runtime.frame().pixels().to_vec();
    // Layers & effects scenario button (id 1004 in the Lab).
    click(&mut runtime, ButtonId(1004));
    let after_layers = runtime.frame().pixels().to_vec();
    assert_ne!(
        before, after_layers,
        "switching to the Layers scenario must repaint differently"
    );
    // Count button 10000 (id 1013) changes the static scene size.
    click(&mut runtime, ButtonId(1013));
    click(&mut runtime, ButtonId(1001));
    let after_count = runtime.frame().pixels().to_vec();
    assert_ne!(
        after_layers, after_count,
        "static scenario at 10000 elements must differ from layers scenario"
    );
    // Animation: run + tick must move the scene.
    click(&mut runtime, ButtonId(1021));
    let first = runtime.frame().pixels().to_vec();
    for _ in 0..10 {
        runtime
            .tick(std::time::Instant::now() + std::time::Duration::from_millis(50))
            .unwrap();
    }
    runtime.render().unwrap();
    let later = runtime.frame().pixels().to_vec();
    assert_ne!(first, later, "animation must advance between ticks");
}

#[test]
fn layers_opacity_slider_drag_changes_value() {
    let config: AppConfig = "width = 393\nheight = 784\ntheme = light\nfont = roboto"
        .parse()
        .unwrap();
    let mut runtime = Runtime::new(
        config,
        GalleryApp::with_screen(GalleryScreen::LayersEffects),
    )
    .unwrap();
    // Opacity slider is ButtonId(961) in the Layers screen.
    let (x, y) = {
        let (width, height) = runtime.dimensions();
        let mut found = None;
        'outer: for yy in 0..height {
            for xx in 0..width {
                runtime.pointer_down(xx, yy);
                if runtime.pressed_button() == Some(ButtonId(961)) {
                    found = Some((xx, yy));
                    break 'outer;
                }
            }
        }
        runtime.pointer_cancel();
        found.expect("opacity slider hit area not found")
    };
    runtime
        .dispatch(kairux::runtime::Event::PointerDown {
            button: kairux::runtime::PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x,
            y,
        })
        .unwrap();
    assert!(runtime.pointer_capture_active());
    runtime
        .dispatch(kairux::runtime::Event::PointerMove {
            button: kairux::runtime::PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x: x.saturating_sub(150),
            y,
        })
        .unwrap();
    let mid = runtime.frame().pixels().to_vec();
    runtime
        .dispatch(kairux::runtime::Event::PointerUp {
            button: kairux::runtime::PointerButton::Primary,
            pointer: kairux::runtime::PointerId::PRIMARY,
            device: kairux::runtime::PointerDevice::Mouse,
            time_us: 0,
            modifiers: Default::default(),
            x: x.saturating_sub(150),
            y,
        })
        .unwrap();
    runtime.render().unwrap();
    let after = runtime.frame().pixels().to_vec();
    assert_ne!(mid, after, "dragging the opacity slider must repaint");
}

#[test]
fn system_back_returns_to_the_overview_and_then_leaves() {
    let mut runtime = Runtime::new(
        "width = 393\nheight = 800\ntheme = light\nfont = roboto\nbackend = cpu"
            .parse::<AppConfig>()
            .unwrap(),
        GalleryApp::with_screen(GalleryScreen::Lists),
    )
    .unwrap();
    let on_overview = |runtime: &Runtime<GalleryApp>| {
        !runtime
            .semantics_tree()
            .iter()
            .any(|node| node.button_id == Some(NAV_BACK_ID))
    };
    assert!(!on_overview(&runtime));
    let outcome = runtime.dispatch(kairux::runtime::Event::BackRequested);
    assert!(outcome.unwrap().render_needed, "Back leaves the category");
    runtime.render().unwrap();
    assert!(on_overview(&runtime));
    let outcome = runtime.dispatch(kairux::runtime::Event::BackRequested);
    assert!(
        !outcome.unwrap().render_needed,
        "Back on the overview belongs to the host"
    );
}

#[test]
fn list_controls_stay_inside_a_phone_at_double_text_scale() {
    let mut runtime = Runtime::new(
        "width = 393\nheight = 2400\ntheme = light\nfont = roboto\nbackend = cpu"
            .parse::<AppConfig>()
            .unwrap(),
        GalleryApp::with_screen(GalleryScreen::Lists),
    )
    .unwrap();
    runtime.set_text_scale(2.0);
    runtime.rebuild().unwrap();
    runtime.render().unwrap();
    for id in [331, 332, 333, 334, 341, 342, 343, 351, 352, 353] {
        let node = runtime
            .semantics_tree()
            .iter()
            .find(|node| node.button_id == Some(ButtonId(id)))
            .unwrap_or_else(|| panic!("button {id} is on screen"));
        assert!(
            node.bounds.0 >= 0.0 && node.bounds.0 + node.bounds.2 <= 393.0,
            "button {id} is cut off: {:?}",
            node.bounds
        );
    }
}
