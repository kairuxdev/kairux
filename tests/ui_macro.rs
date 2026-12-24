//! Phase M02: `ui!` declarative compiler — valid
//! expansions render identically to the builder API,
//! control flow and custom components work, and invalid
//! declarations fail compilation with targeted diagnostics
//! (nested-cargo harness, no extra dependencies).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use kairux::Frame;
use kairux::app::{AppConfig, Application};
use kairux::material::MaterialTheme;
use kairux::prelude::*;
use kairux::runtime::Runtime;
use kairux::widgets::BuildContext;

const START: ButtonId = ButtonId(1);

fn config() -> AppConfig {
    "width = 320\nheight = 240\ntheme = light\nfont = roboto\nbackend = cpu"
        .parse()
        .unwrap()
}

struct SketchApp {
    clicks: Arc<AtomicUsize>,
}

impl Application for SketchApp {
    fn build(&self, _theme: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _theme: &MaterialTheme, _ctx: &mut BuildContext) -> View {
        // The canonical sketch from the phase spec.
        ui! {
            Column {
                spacing: 12,
                padding: 16,

                Text("Welcome") {
                    font_size: 28
                }

                Button("Start") {
                    on_click: START
                }
            }
        }
    }

    fn on_click(&mut self, id: ButtonId) {
        if id == START {
            self.clicks.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[test]
fn canonical_sketch_compiles_and_routes_clicks() {
    let clicks = Arc::new(AtomicUsize::new(0));
    let mut runtime = Runtime::new(
        config(),
        SketchApp {
            clicks: clicks.clone(),
        },
    )
    .unwrap();
    runtime.render().unwrap();
    let node = runtime
        .semantics_tree()
        .iter()
        .find(|n| n.button_id == Some(START))
        .expect("button semantics node");
    let (cx, cy) = (
        (node.bounds.0 + node.bounds.2 / 2.0) as usize,
        (node.bounds.1 + node.bounds.3 / 2.0) as usize,
    );
    runtime.pointer_down(cx, cy);
    runtime.pointer_up(cx, cy);
    assert_eq!(
        clicks.load(Ordering::SeqCst),
        1,
        "on_click const routing works"
    );
}

#[test]
fn ui_expansion_matches_builder_pixels() {
    let via_ui = ui! {
        Column {
            spacing: 6,
            padding: 8,
            Text("Hello world") { font_size: 18 }
            Row {
                spacing: 4,
                Button("One") { on_click: START }
                Button("Two") {}
            }
            SafeArea {
                minimum_all: 6.0,
                Text("safe") {}
            }
        }
    };
    let via_builders = Column::new()
        .spacing(6)
        .padding(8)
        .child(Text::new("Hello world").size(18.0))
        .child(
            Row::new()
                .spacing(4)
                .child(Button::new("One").on_click(START))
                .child(Button::new("Two")),
        )
        .child(SafeArea::new(Text::new("safe")).minimum_all(6))
        .build();
    let mut a = Frame::new(240, 200, Color(0, 0, 0)).unwrap();
    let mut b = Frame::new(240, 200, Color(0, 0, 0)).unwrap();
    a.render(&via_ui).unwrap();
    b.render(&via_builders).unwrap();
    assert_eq!(
        a.pixels(),
        b.pixels(),
        "ui! must expand to identical rendering"
    );
}

struct CtxApp;

impl Application for CtxApp {
    fn build(&self, _theme: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        ui!(ctx;
            Column {
                spacing: 8.0,
                Text("Level") {}
                Slider(WidgetKey::new("ui-test", "s1"), ButtonId(9)) {
                    range: (0.0, 100.0),
                    initial: 25.0,
                    step: 5.0,
                }
                if true {
                    Text("always") {}
                } else {
                    Text("never") {}
                }
                for i in 0..3 {
                    Text(format!("item {i}")) {}
                }
            }
        )
    }
}

#[test]
fn ctx_form_stateful_and_control_flow() {
    let mut runtime = Runtime::new(config(), CtxApp).unwrap();
    runtime.render().unwrap();
    // Slider (stateful, composed via child_ctx internally) present with initial value.
    let slider = runtime
        .semantics_tree()
        .iter()
        .find(|n| n.role == kairux::AccessibilityRole::Slider)
        .expect("slider node");
    assert_eq!(slider.value, Some(kairux::SemanticsValue::Number(25.0)));
    // Conditional + iteration children exist with stable labels.
    let labels: Vec<String> = runtime
        .semantics_tree()
        .iter()
        .filter_map(|n| n.label.clone())
        .collect();
    assert!(labels.iter().any(|l| l == "always"));
    assert!(!labels.iter().any(|l| l == "never"));
    for i in 0..3 {
        assert!(labels.iter().any(|l| l == &format!("item {i}")));
    }
    // State identity survives a rebuild (slider still 25).
    runtime.rebuild().unwrap();
    runtime.render().unwrap();
    let slider = runtime
        .semantics_tree()
        .iter()
        .find(|n| n.role == kairux::AccessibilityRole::Slider)
        .unwrap();
    assert_eq!(slider.value, Some(kairux::SemanticsValue::Number(25.0)));
}

/// Reusable screen frame: `Scaffold`/`AppBar` declare in
/// `ui!` exactly like leaf widgets (single child = body,
/// `title:` shorthand for the bar), and whole numbers are
/// accepted for pixel/float props (`spacing: 16`,
/// `size: 24`) without decimal literals.
#[test]
fn scaffold_appbar_and_integer_numbers_expand_like_builders() {
    let via_ui = ui! {
        Scaffold {
            title: "Mi App"
            Column {
                spacing: 16
                padding: 24
                Text("Clicks: 0") { size: 24 }
                Button("Incrementar") { on_click: START }
            }
        }
    };
    let via_builders = kairux::material::Scaffold::new(
        Column::new()
            .spacing(16)
            .padding(24)
            .child(Text::new("Clicks: 0").size(24.0))
            .child(Button::new("Incrementar").on_click(START)),
    )
    .title("Mi App")
    .build(&MaterialTheme::light());
    let mut a = Frame::new(320, 240, Color(0, 0, 0)).unwrap();
    let mut b = Frame::new(320, 240, Color(0, 0, 0)).unwrap();
    a.render(&via_ui).unwrap();
    b.render(&via_builders).unwrap();
    assert_eq!(
        a.pixels(),
        b.pixels(),
        "declarative Scaffold must match the builder form"
    );
    let labels: Vec<String> = a
        .semantics_nodes()
        .iter()
        .filter_map(|n| n.label.clone())
        .collect();
    assert!(labels.iter().any(|l| l == "Mi App"), "{labels:?}");
    assert!(labels.iter().any(|l| l == "Clicks: 0"), "{labels:?}");

    // Standalone AppBar with a plain-string title slot.
    let bar = ui! {
        AppBar {
            title: Some(Text::new("Bar").build()),
            height: 44
        }
    };
    let mut frame = Frame::new(200, 80, Color(0, 0, 0)).unwrap();
    frame.render(&bar).unwrap();
    let labels: Vec<String> = frame
        .semantics_nodes()
        .iter()
        .filter_map(|n| n.label.clone())
        .collect();
    assert!(labels.iter().any(|l| l == "Bar"), "{labels:?}");

    // Context form: the frame resolves the configured
    // (dark) theme through `BuildContext`, identically.
    let mut store = kairux::widgets::StateStore::default();
    let mut ctx_owned = BuildContext::new(&mut store);
    ctx_owned.set_theme(MaterialTheme::dark());
    let ctx = &mut ctx_owned;
    let themed = ui!(ctx;
        Scaffold {
            title: "Dark"
            Text("body") { size: 16 }
        }
    );
    let expected = kairux::material::Scaffold::new(Text::new("body").size(16.0))
        .title("Dark")
        .build(&MaterialTheme::dark());
    let mut a = Frame::new(200, 120, Color(0, 0, 0)).unwrap();
    let mut b = Frame::new(200, 120, Color(0, 0, 0)).unwrap();
    a.render(&themed).unwrap();
    b.render(&expected).unwrap();
    assert_eq!(
        a.pixels(),
        b.pixels(),
        "ctx Scaffold must use the ctx theme"
    );
}

/// Slots take components as written in a children block and
/// need only the wanted properties, in both macro forms.
#[test]
fn declarative_appbar_slots_match_the_builder_form() {
    let pixels = |view: &kairux::View| {
        let mut frame = Frame::new(240, 200, Color(0, 0, 0)).unwrap();
        frame.render(view).unwrap();
        frame.pixels().to_vec()
    };
    let expected = kairux::material::Scaffold::new(Center::new(Text::new("Body")))
        .background(Colors::BLACK)
        .appbar(
            AppBar::new()
                .background(Colors::RED)
                .title(Text::new("hola").size(20.0))
                .trailing(kairux::Badge::count(5)),
        );
    let declared = ui! {
        Scaffold {
            background: Colors::BLACK,
            appbar: AppBar {
                background: Colors::RED,
                title: Text("hola") { size: 20 },
                trailing: kairux::Badge::count(5),
            },
            body: Center(
                Text("Body")
            )
        }
    };
    let expected = pixels(&expected.build(&MaterialTheme::light()));
    assert_eq!(pixels(&declared), expected);
    // The background reaches every edge of the strip.
    for at in [0, 239, 55 * 240, 55 * 240 + 239] {
        assert_eq!(expected[at], Colors::RED, "pixel {at}");
    }
    assert_eq!(expected[199 * 240], Colors::BLACK);

    // Stateful builds resolve the context inside a slot.
    let mut store = kairux::widgets::StateStore::default();
    let mut owned = BuildContext::new(&mut store);
    owned.set_theme(MaterialTheme::dark());
    let ctx = &mut owned;
    let themed = ui!(ctx;
        Scaffold {
            appbar: AppBar {
                title: "Dark",
                trailing: Button("Go") { on_click: move || {} },
            }
            Text("body")
        }
    );
    let themed = pixels(&themed);
    let theme = MaterialTheme::dark();
    assert_eq!(themed[0], theme.colors.elevated);
    assert!(!themed.contains(&Colors::WHITE), "no light fill in dark");
    assert!(
        themed[..240 * 80].contains(&theme.colors.on_surface),
        "plain title follows the dark theme"
    );

    // A full Rust struct literal keeps working.
    let literal = ui! {
        Scaffold {
            appbar: AppBar {
                title: Some(Text::new("x").build()),
                background: Colors::RED,
                ..Default::default()
            },
            body: Text("Body"),
        }
    };
    assert_eq!(pixels(&literal)[0], Colors::RED);
}

/// The bar is 56 px tall by default and `height` replaces that
/// total; margins and padding never add to it.
#[test]
fn appbar_height_is_the_total_and_nothing_undeclared_is_drawn() {
    let strip = |view: &kairux::View| {
        let mut frame = Frame::new(160, 160, Color(0, 0, 0)).unwrap();
        frame.render(view).unwrap();
        let column = |x: usize| {
            (0..160)
                .take_while(|y| frame.pixels()[y * 160 + x] == Colors::RED)
                .count()
        };
        assert_eq!(column(0), column(159));
        column(0)
    };
    let default = ui! { Scaffold { appbar: AppBar { background: Colors::RED } } };
    let tall = ui! { Scaffold { appbar: AppBar { background: Colors::RED, height: 80 } } };
    let short = ui! {
        Scaffold { appbar: AppBar { background: Colors::RED, height: 40, padding: 24 } }
    };
    assert_eq!([strip(&default), strip(&tall), strip(&short)], [56, 80, 40]);

    // Without `leading` the strip holds only its background.
    let mut frame = Frame::new(160, 160, Color(0, 0, 0)).unwrap();
    frame.render(&default).unwrap();
    assert!(frame.pixels()[..56 * 160].iter().all(|p| *p == Colors::RED));
}

#[test]
fn scaffold_bar_is_optional_and_accepts_any_view() {
    let theme = MaterialTheme::light();
    let first = |scaffold: kairux::material::Scaffold| {
        let mut frame = Frame::new(120, 120, Color(0, 0, 0)).unwrap();
        frame.render(&scaffold.build(&theme)).unwrap();
        frame.pixels()[0]
    };
    let scaffold = || kairux::material::Scaffold::new(Text::new("x")).background(Colors::BLACK);
    assert_eq!(first(scaffold()), Colors::BLACK, "no bar declared");
    assert_eq!(
        first(scaffold().appbar(theme.text("Bar"))),
        theme.colors.elevated
    );
}

/// Flutter-style app declaration: one `app!` block carries the
/// startup settings (`title`, `theme`), build state and the
/// `home` screen, and `main` only calls `run_app(app::app())`.
fn flutter_style_app() -> impl Application {
    app! {
        title: "Mi App",
        theme: dark,
        let count = ctx.signal(&ctx.local_key("count"), || 0u32);
        let clicks = ctx.observe(&count);
        home: Scaffold {
            title: "Mi App"
            Column {
                spacing: 16
                padding: 24
                Text(format!("Clicks: {clicks}")) { size: 24 }
                Button("Incrementar") {
                    on_click: move || {
                        count.update(|value| *value += 1);
                    }
                }
            }
        }
    }
}

#[test]
fn app_macro_declares_settings_and_home_like_flutter() {
    let declared = flutter_style_app();
    let resolved = Application::config(&declared).unwrap();
    assert_eq!(resolved.title().to_str().unwrap(), "Mi App");
    assert_eq!(resolved.theme_mode(), kairux::material::ThemeMode::Dark);

    let config = resolved
        .with_dimensions(320, 240)
        .with_backend_preference(BackendPreference::Cpu);
    let mut runtime = Runtime::new(config, flutter_style_app()).unwrap();
    runtime.render().unwrap();

    // The declared `theme: dark` reaches the Scaffold through the
    // runtime's context theme (bottom-left background pixel).
    let pixels = runtime.frame().pixels();
    assert_eq!(pixels[239 * 320], MaterialTheme::dark().colors.surface);

    let labels = |runtime: &Runtime<_>| -> Vec<String> {
        runtime
            .semantics_tree()
            .iter()
            .filter_map(|node| node.label.clone())
            .collect()
    };
    let current = labels(&runtime);
    assert!(current.iter().any(|label| label == "Mi App"), "{current:?}");
    assert!(
        current.iter().any(|label| label == "Clicks: 0"),
        "{current:?}"
    );

    let node = runtime
        .semantics_tree()
        .iter()
        .find(|node| node.button_id.is_some())
        .expect("button semantics node");
    let (cx, cy) = (
        (node.bounds.0 + node.bounds.2 / 2.0) as usize,
        (node.bounds.1 + node.bounds.3 / 2.0) as usize,
    );
    runtime.pointer_down(cx, cy);
    runtime.pointer_up(cx, cy);
    runtime.render().unwrap();
    let current = labels(&runtime);
    assert!(
        current.iter().any(|label| label == "Clicks: 1"),
        "{current:?}"
    );
}

#[test]
fn app_macro_accepts_title_and_theme_expressions_and_defaults() {
    let minimal = app! {
        locale: "fr",
        home: Scaffold {
            title: "Minimal"
            Text("body") { size: 16 }
        }
    };
    let config = Application::config(&minimal).unwrap();
    assert_eq!(config.title().to_str().unwrap(), "K A I R U X");
    assert_eq!(config.locale(), Some("fr"));

    let explicit = app! {
        title: format!("Custom {}", 1),
        theme: Theme::dark(),
        home: Column {
            Text("x") {}
        }
    };
    let config = Application::config(&explicit).unwrap();
    assert_eq!(config.title().to_str().unwrap(), "Custom 1");
    assert_eq!(
        config.theme().colors.surface,
        MaterialTheme::dark().colors.surface
    );
}

/// App-scoped binding (the `initialBinding` role): puts the
/// shared service pages resolve.
struct AppBindings;

impl Bindings for AppBindings {
    fn dependencies(&self, registry: &mut ServiceRegistry) {
        registry.put(Greeter("hello from service"));
    }
}

/// Page-scoped binding (the `GetPage.binding` role): visible
/// only while its page is the active entry.
struct HomeBinding;

impl Bindings for HomeBinding {
    fn dependencies(&self, registry: &mut ServiceRegistry) {
        registry.put(PageSlogan("binding slogan"));
    }
}

struct Greeter(&'static str);
struct PageSlogan(&'static str);

/// Route table (the `AppRoutes` role): stable names, the
/// initial route, and one `GetPage` per page.
struct AppRoutes;

impl AppRoutes {
    const HOME: &'static str = "/home";
    const ABOUT: &'static str = "/about";

    fn initial() -> &'static str {
        Self::HOME
    }

    fn pages() -> Vec<GetPage> {
        vec![
            GetPage::new(Self::HOME, |ctx, get| {
                let slogan = ctx
                    .service::<PageSlogan>()
                    .map(|slogan| slogan.0)
                    .unwrap_or("missing slogan");
                let greeting = ctx
                    .service::<Greeter>()
                    .map(|greeter| greeter.0)
                    .unwrap_or("missing");
                let locale = ctx.locale().to_string();
                let go = get.clone();
                let missing = get.clone();
                ui!(ctx;
                    Column {
                        spacing: 8
                        Text(greeting) { size: 14 }
                        Text(locale) { size: 14 }
                        Text(slogan) { size: 14 }
                        Text("home page") { size: 20 }
                        Button("Go about") {
                            on_click: move || go.to_named(AppRoutes::ABOUT)
                        }
                        Button("Go missing") {
                            on_click: move || missing.to_named("/missing")
                        }
                    }
                )
            })
            .binding(HomeBinding),
            GetPage::new(Self::ABOUT, |ctx, get| {
                let back = get.clone();
                ui!(ctx;
                    Column {
                        spacing: 8
                        Text("about page") { size: 20 }
                        Button("Back") {
                            on_click: move || back.back()
                        }
                    }
                )
            }),
        ]
    }
}

/// Fallback page for unknown route names (`unknown_route`).
fn not_found_page(ctx: &mut BuildContext, get: &Get) -> View {
    let route = get.current_route();
    let back = get.clone();
    ui!(ctx;
        Column {
            spacing: 8
            Text(format!("missing: {route}")) { size: 20 }
            Button("Back") {
                on_click: move || back.back()
            }
        }
    )
}

#[test]
fn app_macro_getx_pages_bindings_and_named_routes() {
    let app = app! {
        title: "Routed App",
        theme: light,
        locale: "es_co",
        initial_binding: AppBindings,
        initial_route: AppRoutes::initial(),
        pages: AppRoutes::pages(),
        unknown_route: not_found_page,
    };

    let resolved = Application::config(&app).unwrap();
    assert_eq!(resolved.locale(), Some("es-CO"));
    let mut runtime = Runtime::new(resolved, app).unwrap();
    let labels = |runtime: &Runtime<_>| -> Vec<String> {
        runtime
            .semantics_tree()
            .iter()
            .filter_map(|node| node.label.clone())
            .collect()
    };
    let tap = |runtime: &mut Runtime<_>, label: &str| {
        runtime.render().unwrap();
        let node = runtime
            .semantics_tree()
            .iter()
            .find(|node| node.button_id.is_some() && node.label.as_deref() == Some(label))
            .cloned()
            .unwrap_or_else(|| panic!("button {label} missing"));
        let (cx, cy) = (
            (node.bounds.0 + node.bounds.2 / 2.0) as usize,
            (node.bounds.1 + node.bounds.3 / 2.0) as usize,
        );
        runtime.pointer_down(cx, cy);
        runtime.pointer_up(cx, cy);
        runtime.render().unwrap();
    };

    runtime.render().unwrap();
    let initial = labels(&runtime);
    assert!(
        initial.iter().any(|label| label == "hello from service"),
        "{initial:?}"
    );
    assert!(initial.iter().any(|label| label == "es-CO"), "{initial:?}");
    assert!(
        initial.iter().any(|label| label == "binding slogan"),
        "{initial:?}"
    );
    assert!(
        initial.iter().any(|label| label == "home page"),
        "{initial:?}"
    );

    tap(&mut runtime, "Go about");
    let about = labels(&runtime);
    assert!(about.iter().any(|label| label == "about page"), "{about:?}");
    assert!(
        !about.iter().any(|label| label == "binding slogan"),
        "page binding must not leak into other pages: {about:?}"
    );

    tap(&mut runtime, "Back");
    let home = labels(&runtime);
    assert!(home.iter().any(|label| label == "home page"), "{home:?}");

    tap(&mut runtime, "Go missing");
    let missing = labels(&runtime);
    assert!(
        missing.iter().any(|label| label == "missing: /missing"),
        "{missing:?}"
    );

    tap(&mut runtime, "Back");
    let home = labels(&runtime);
    assert!(home.iter().any(|label| label == "home page"), "{home:?}");
}

/// Custom component by builder convention (PascalCase →
/// `Name::new(args)` + `Widget`).
struct Badge2 {
    text: String,
}

impl Badge2 {
    fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

impl Widget for Badge2 {
    fn build(self) -> View {
        Text::new(self.text).color(Color(255, 255, 255)).build()
    }
}

/// Custom component by function convention (lowercase path
/// called directly, must return a builder or a View).
fn chip2(label: &str) -> View {
    Button::new(label).build()
}

#[test]
fn custom_components_participate_in_ui() {
    let tree = ui! {
        Column {
            Badge2("hello") {}
            chip2("okay") {}
        }
    };
    let mut frame = Frame::new(200, 120, Color(0, 0, 0)).unwrap();
    frame.render(&tree).unwrap();
    let labels: Vec<String> = frame
        .semantics_nodes()
        .iter()
        .filter_map(|n| n.label.clone())
        .collect();
    assert!(labels.iter().any(|l| l == "hello"), "{labels:?}");
    assert!(labels.iter().any(|l| l == "okay"), "{labels:?}");
}

#[test]
fn length_keywords_resolve_in_ui() {
    // `Container` is the `Length`-typed component (M03):
    // Percent(50.0) in ui! means 50% (fraction 0.5), Fill
    // and Auto map to the keywords. Equivalence is checked
    // against the exact builder form, pixel for pixel.
    let via_ui = ui! {
        Container {
            width: Percent(50.0),
            height: Fill,
            background: Color(30, 90, 160),
            Text("x") {}
        }
    };
    let via_builders = Container::new()
        .width(Length::percent(0.5))
        .height(Length::Fill)
        .background(Color(30, 90, 160))
        .child(Text::new("x"))
        .build();
    let mut a = Frame::new(200, 100, Color(0, 0, 0)).unwrap();
    let mut b = Frame::new(200, 100, Color(0, 0, 0)).unwrap();
    a.render(&via_ui).unwrap();
    b.render(&via_builders).unwrap();
    assert_eq!(
        a.pixels(),
        b.pixels(),
        "Length keywords must match the builder form"
    );

    // Whole-pixel dimensions keep the historical coercion.
    let tree = ui! {
        SizedBox {
            width: 120.0,
            height: 40.0,
        }
    };
    let mut a = Frame::new(200, 100, Color(0, 0, 0)).unwrap();
    let mut b = Frame::new(200, 100, Color(0, 0, 0)).unwrap();
    a.render(&tree).unwrap();
    b.render(&SizedBox::new().size(120, 40).build()).unwrap();
    assert_eq!(a.pixels(), b.pixels());
}

/// Regression (found by migrating the BrasaCine example):
/// a method-call property value (`c.mix(..)`) must not be
/// mistaken for a child-node start, and a bare `if`/`else`
/// expression as a property value must keep its `else`.
#[test]
fn prop_values_method_calls_and_if_expressions() {
    let flag = true;
    let via_ui = ui! {
        Column {
            spacing: 4.0,
            Container {
                background: Color(10, 20, 30).mix(Color(200, 40, 40), 128),
                padding: 6.0,
                Text("blend") { color: if flag { Color(1, 2, 3) } else { Color(9, 9, 9) } }
            }
        }
    };
    let via_builders = Column::new()
        .spacing(4)
        .child(
            Container::new()
                .background(Color(10, 20, 30).mix(Color(200, 40, 40), 128))
                .padding(6)
                .child(Text::new("blend").color(Color(1, 2, 3))),
        )
        .build();
    let mut a = Frame::new(200, 100, Color(0, 0, 0)).unwrap();
    let mut b = Frame::new(200, 100, Color(0, 0, 0)).unwrap();
    a.render(&via_ui).unwrap();
    b.render(&via_builders).unwrap();
    assert_eq!(a.pixels(), b.pixels());
}

/// Values that already have the target type go through the same
/// numeric properties. Clippy runs on this file in CI: it must not
/// report the cast that the macro adds.
#[test]
fn numeric_props_accept_typed_values_without_lints() {
    let (gap, side): (usize, usize) = (6, 40);
    let size: f32 = 18.0;
    let image = kairux::widgets::RgbImage::new(&[9, 90, 200], 1, 1).unwrap();
    let via_ui = ui! {
        Column {
            spacing: gap
            SizedBox { size: (side, side) background: Color(200, 0, 0) }
            Text("typed") { size: size }
            Image(image.clone()) { width: side height: side }
        }
    };
    let via_builders = Column::new()
        .spacing(gap)
        .child(
            SizedBox::new()
                .size(side, side)
                .background(Color(200, 0, 0)),
        )
        .child(Text::new("typed").size(size))
        .child(image.cover(side, side))
        .build();
    let mut a = Frame::new(200, 160, Color(0, 0, 0)).unwrap();
    let mut b = Frame::new(200, 160, Color(0, 0, 0)).unwrap();
    a.render(&via_ui).unwrap();
    b.render(&via_builders).unwrap();
    assert_eq!(a.pixels(), b.pixels());
}

/// Compile-failure diagnostics (nested cargo check on a
/// temp crate depending on kairux by path; std only).
#[test]
fn invalid_declarations_fail_with_targeted_diagnostics() {
    use std::process::Command;

    let root = std::env::temp_dir().join(format!("kairux-ui-fail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    let manifest = format!(
        "[package]\nname = \"ui-fail-probe\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n\
         [dependencies]\nkairux = {{ path = {:?} }}\n",
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .display()
            .to_string()
    );
    std::fs::write(root.join("Cargo.toml"), manifest).unwrap();
    let target_dir = root.join("target");

    let cases: &[(&str, &str, &str)] = &[
        (
            "unknown prop",
            "fn f() -> kairux::View { ui! { Column { bogus_prop: 1 } } }",
            "unknown property `bogus_prop`",
        ),
        (
            "duplicate prop",
            "fn f() -> kairux::View { ui! { Column { spacing: 1.0, spacing: 2.0 } } }",
            "duplicate property `spacing`",
        ),
        (
            "missing identity",
            "fn f(ctx: &mut kairux::BuildContext) -> kairux::View { ui!(ctx; Slider { range: (0.0, 1.0) }) }",
            "requires identity",
        ),
        (
            "negative length",
            "fn f() -> kairux::View { ui! { Container { width: -5.0 } } }",
            "negative length",
        ),
        (
            "stateful without context",
            "fn f() -> kairux::View { ui! { Slider(key: kairux::WidgetKey::root(\"s\"), id: kairux::ButtonId(3)) {} } }",
            "requires a build context",
        ),
        (
            "closure handler",
            "fn f() -> kairux::View { ui! { Button(\"x\") { on_click: |id| {} } } }",
            "closure handlers require ui!(ctx; ...)",
        ),
        (
            "ambiguous callback identity",
            "fn f(ctx: &mut BuildContext) -> View { ui!(ctx; Button(\"x\") { id: ButtonId(5), on_click: move || {} }) }",
            "choose exactly one of id, on_click or callback",
        ),
        (
            "borrowed callback",
            "fn f(ctx: &mut BuildContext, s: &str) -> View { ui!(ctx; Button(\"x\") { on_click: move || { println!(\"{s}\"); } }) }",
            "escapes",
        ),
        (
            "prop inside if block",
            "fn f() -> kairux::View { ui! { Column { if true { spacing: 1.0 } } } }",
            "is not allowed inside a `if` block",
        ),
        (
            "app without home",
            "pub fn app() -> impl Application { app! { title: \"App\" } }",
            "requires a `home:` component",
        ),
        (
            "app unexpected header token",
            "pub fn app() -> impl Application { app! { bogus: 1, home: Scaffold { Text(\"x\") {} } } }",
            "unexpected token in app!",
        ),
        (
            "app duplicate title",
            "pub fn app() -> impl Application { app! { title: \"a\", title: \"b\", home: Scaffold { Text(\"x\") {} } } }",
            "duplicate `title:` in app!",
        ),
        (
            "app duplicate locale",
            "pub fn app() -> impl Application { app! { locale: \"es\", locale: \"en\", home: Scaffold { Text(\"x\") {} } } }",
            "duplicate `locale:` in app!",
        ),
        (
            "app duplicate initial_binding",
            "pub fn app() -> impl Application { app! { initial_binding: B, initial_binding: B, home: Scaffold { Text(\"x\") {} } } }",
            "duplicate `initial_binding:` in app!",
        ),
        (
            "app pages without initial_route",
            "pub fn app() -> impl Application { app! { pages: vec![], } }",
            "`pages:` requires `initial_route:` in app!",
        ),
        (
            "app home and pages roots",
            "pub fn app() -> impl Application { app! { initial_route: \"/\", pages: vec![], home: Scaffold { Text(\"x\") {} } } }",
            "mutually exclusive roots in app!",
        ),
        (
            "app unknown_route without pages",
            "pub fn app() -> impl Application { app! { unknown_route: not_found, home: Scaffold { Text(\"x\") {} } } }",
            "`unknown_route:` requires `pages:` in app!",
        ),
        (
            "app invalid home root",
            "pub fn app() -> impl Application { app! { home: 42 } }",
            "requires a single root component",
        ),
    ];

    for (label, body, expect) in cases {
        std::fs::write(
            src.join("lib.rs"),
            format!("use kairux::prelude::*;\nuse kairux::ui;\n{body}\n"),
        )
        .unwrap();
        let out = Command::new(env!("CARGO"))
            .args(["check", "--quiet"])
            .current_dir(&root)
            .env("CARGO_TARGET_DIR", &target_dir)
            .output()
            .expect("cargo check runs");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success(),
            "case {label}: expected compile failure\n{stderr}"
        );
        assert!(
            stderr.contains(expect),
            "case {label}: expected diagnostic containing {expect:?}\n---\n{stderr}"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}
