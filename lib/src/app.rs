//! Desktop entry point. The runtime owns configuration and the `Application`
//! contract. This module selects the native host and adapts command-line
//! arguments to the shared build and render path.

use std::{
    fs::File,
    io::{self, BufWriter},
};

use crate::{
    BackendPreference, Frame, View,
    material::MaterialTheme,
    runtime::{Runtime, ServiceRegistry},
    widgets::{BuildContext, StateStore},
};

pub use crate::runtime::{AppConfig, Application};

/// Error type of the launch entry points (Phase M01):
/// the existing `io::Error` channel, named so application
/// signatures can write `fn main() -> Result<(), AppError>`.
pub type AppError = io::Error;

#[cfg(target_os = "linux")]
use crate::linux as native;
#[cfg(target_os = "macos")]
use crate::macos as native;
#[cfg(target_os = "windows")]
use crate::windows as native;

/// Loads the app configuration, selects the desktop host
/// and accepts `--ppm file.ppm` to export the first view.
/// This is the canonical root entry (`kairux::run_app`).
pub fn launch(application: impl Application) -> Result<(), AppError> {
    let config = application.config()?;
    launch_inner(config, application)
}

/// Registers discovered system fonts as the cross-font
/// fallback chain (M06.7 integration): builtins alone leave
/// every glyph outside Roboto at `.notdef` in real apps even
/// though `FontManager::discover_system_fonts` exists.
/// Best-effort by design (unreadable dirs/parse failures are
/// skipped inside discovery); wired at the real launch sites
/// only, never in `Runtime::new`, so unit tests stay
/// filesystem-independent.
pub(crate) fn discover_fallback_fonts<A: Application>(runtime: &mut Runtime<A>) {
    let _ = runtime.frame_mut().typography_mut().discover_system_fonts();
}

fn launch_inner(config: AppConfig, application: impl Application) -> Result<(), AppError> {
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        None => run_with_config(config, application),
        Some(flag) if flag == "--ppm" => {
            let path = args
                .next()
                .filter(|_| args.next().is_none())
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "use --ppm file.ppm"))?;
            let mut runtime = Runtime::new(config, application)?;
            discover_fallback_fonts(&mut runtime);
            runtime.render()?;
            runtime
                .frame()
                .write_ppm(BufWriter::new(File::create(path)?))
        }
        Some(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unknown argument; use --ppm file.ppm",
        )),
    }
}

/// Renders the current state with startup theme and logical size. Uses an
/// ephemeral store for preview and export, not persistent application execution.
/// This is explicit offscreen construction (KCP.01A): the configured
/// dimensions are the exact render size because no native surface exists.
pub fn render_app(config: &AppConfig, application: &impl Application) -> io::Result<Frame> {
    let (width, height) = config.dimensions();
    let mut frame = Frame::new(width, height, config.theme().colors.surface)?;
    let mut store = crate::widgets::StateStore::default();
    let mut ctx = crate::widgets::BuildContext::new(&mut store);
    ctx.set_theme(config.theme().clone());
    ctx.set_locale(config.resolved_locale(None));
    let root = application.build_with_context(config.theme(), &mut ctx);
    ctx.finish(&root)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    frame.render(&root).map_err(io::Error::other)?;
    Ok(frame)
}

/// Opens the desktop host with a persistent runtime that
/// rebuilds the view after each accepted click (Phase
/// M01: canonical two-argument entry; `run_app` below is
/// its deprecated alias).
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub fn run_with_config(config: AppConfig, application: impl Application) -> Result<(), AppError> {
    let scale = config.scale();
    // KCP.01A: the native host owns startup ordering. It
    // creates the window, learns the actual surface metrics
    // where the platform allows it, and only then constructs
    // the Runtime against those metrics, so the first
    // application build never runs at preference dimensions.
    native::run(config, application, scale)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub fn run_with_config(_config: AppConfig, _application: impl Application) -> Result<(), AppError> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "run_with_config requires a desktop host",
    ))
}

/// Deprecated alias of [`run_with_config`] (Phase M01,
/// API-02): the root `kairux::run_app` is [`launch`]; this
/// two-argument shape collided with it under one name.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[deprecated(
    since = "0.0.2",
    note = "use kairux::run_app (launch) or app::run_with_config"
)]
pub fn run_app(config: AppConfig, application: impl Application) -> Result<(), AppError> {
    run_with_config(config, application)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
#[deprecated(
    since = "0.0.2",
    note = "use kairux::run_app (launch) or app::run_with_config"
)]
pub fn run_app(config: AppConfig, application: impl Application) -> Result<(), AppError> {
    run_with_config(config, application)
}

/// Fluent launch adapter (Phase M01, §4): wraps an
/// existing `Application` plus configuration overrides
/// (title/theme/size/backend) without duplicating the
/// trait or the `Runtime`:
///
/// ```ignore
/// fn main() -> Result<(), AppError> {
///     App::new(Home).title("Kairux Application").theme(Theme::dark()).run()
/// }
/// ```
///
/// `run()` resolves the effective `AppConfig` (application
/// `config()` plus overrides) and enters the same launch
/// path as [`launch`] (including `--ppm`).
pub struct App<A: Application> {
    app: A,
    title: Option<String>,
    theme: Option<MaterialTheme>,
    theme_mode: Option<crate::material::ThemeMode>,
    dimensions: Option<(usize, usize)>,
    scale: Option<usize>,
    backend: Option<BackendPreference>,
}

impl<A: Application> App<A> {
    pub fn new(app: A) -> Self {
        Self {
            app,
            title: None,
            theme: None,
            theme_mode: None,
            dimensions: None,
            scale: None,
            backend: None,
        }
    }

    /// Window title override (invalid titles with an
    /// interior NUL are ignored by `AppConfig`).
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Root theme override.
    pub fn theme(mut self, theme: MaterialTheme) -> Self {
        self.theme = Some(theme);
        self
    }

    /// Appearance mode override (`Light`/`Dark`/`System`).
    pub fn theme_mode(mut self, mode: crate::material::ThemeMode) -> Self {
        self.theme_mode = Some(mode);
        self
    }

    /// Logical window size override (invalid sizes are
    /// ignored by `AppConfig::with_dimensions`).
    pub fn size(mut self, width: usize, height: usize) -> Self {
        self.dimensions = Some((width, height));
        self
    }

    /// Density override (KCP.01D): marks the requested
    /// scale explicit, pinning host density resolution to
    /// this value instead of native discovery. Invalid
    /// scales are ignored by `AppConfig::with_scale`.
    pub fn scale(mut self, scale: usize) -> Self {
        self.scale = Some(scale);
        self
    }

    /// Backend preference override.
    pub fn backend(mut self, preference: BackendPreference) -> Self {
        self.backend = Some(preference);
        self
    }

    /// Effective configuration: the application's own
    /// `config()` with every set override applied. Exposed
    /// for headless composition and tests; launching goes
    /// through [`App::run`].
    pub fn config(&self) -> Result<AppConfig, AppError> {
        let mut config = self.app.config()?;
        if let Some(title) = &self.title {
            config = config.with_title(title.clone());
        }
        if let Some(theme) = &self.theme {
            config = config.with_theme(theme.clone());
        }
        if let Some(mode) = self.theme_mode {
            config = config.with_theme_mode(mode);
        }
        if let Some((width, height)) = self.dimensions {
            config = config.with_dimensions(width, height);
        }
        if let Some(scale) = self.scale {
            config = config.with_scale(scale);
        }
        if let Some(preference) = self.backend {
            config = config.with_backend_preference(preference);
        }
        Ok(config)
    }

    /// Launches the application (same path as [`launch`]).
    pub fn run(self) -> Result<(), AppError> {
        let config = self.config()?;
        launch_inner(config, self.app)
    }

    /// Asynchronous launch: runs the wrapped application's
    /// `on_init` hook before starting the runtime, preserving the
    /// builder overrides (title, theme, backend, ...) applied here.
    pub async fn run_async(mut self) -> Result<(), AppError> {
        let config = self.config()?;
        self.app.on_init().await?;
        launch_inner(config, self.app)
    }
}

/// Flutter-style declarative application entry: the app is
/// declared by its startup settings (`title`, `theme`, `size`,
/// ...) plus a `home` builder.
///
/// `Home` is an [`Application`] adapter, not a second runtime:
/// the `build`/`build_with_context`/`config` contract is
/// still the authority. The `home` closure runs with the
/// active [`BuildContext`] (so `ctx.theme()` and
/// `ctx.signal`/`ctx.state` are available) and is expected
/// to return the screen's root view.
///
/// ```ignore
/// // lib/app.rs
/// use kairux::prelude::*;
///
/// pub fn app() -> impl Application {
///     Home::new(|ctx| ui!(ctx;
///         Scaffold {
///             title: "My App"
///             Text("Hello") { size: 24 }
///         }
///     ))
///     .title("My App")
///     .theme(Theme::dark())
/// }
///
/// // lib/main.rs
/// #[path = "src/app.rs"]
/// mod app;
///
/// fn main() -> std::io::Result<()> {
///     kairux::run_app(app::app())
/// }
/// ```
///
/// Applications that need lifecycle hooks (`on_pause`,
/// `save_reload_state`, live-layout values, replaced
/// click routing) keep implementing [`Application`]
/// directly; `Home` covers the conventional case.
/// Erased app-scoped binding stored by `Home`.
type AppBinding = dyn crate::runtime::Bindings;

pub struct Home<H> {
    home: H,
    config: AppConfig,
    initial_binding: Option<std::sync::Arc<AppBinding>>,
}

impl<H> Home<H>
where
    H: Fn(&mut BuildContext) -> View,
{
    pub fn new(home: H) -> Self {
        Self {
            home,
            config: AppConfig::default(),
            initial_binding: None,
        }
    }

    /// App-scoped bindings (the `initialBinding` role): the
    /// binding's `dependencies` run once with the runtime
    /// [`ServiceRegistry`] before the first build, exactly
    /// like [`Application::services`]. Pages resolve what it
    /// put with `BuildContext::service`. The `app!` sugar
    /// spells this as `initial_binding:`.
    pub fn initial_binding(mut self, binding: impl crate::runtime::Bindings + 'static) -> Self {
        self.initial_binding = Some(std::sync::Arc::new(binding));
        self
    }

    /// Replaces the whole startup configuration, matching the
    /// declarative `app.rc` text form (`title: ...`,
    /// `theme: dark`, ...). Builder overrides applied after
    /// this call win.
    pub fn config(mut self, config: AppConfig) -> Self {
        self.config = config;
        self
    }

    /// Application locale override (BCP 47; normalized by
    /// `AppConfig::with_locale`). Pages read the resolved
    /// value with `BuildContext::locale`.
    pub fn locale(mut self, locale: impl Into<String>) -> Self {
        self.config = self.config.with_locale(locale);
        self
    }

    /// Window title override.
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.config = self.config.with_title(title);
        self
    }

    /// Root theme override.
    pub fn theme(mut self, theme: MaterialTheme) -> Self {
        self.config = self.config.with_theme(theme);
        self
    }

    /// Appearance mode override (`Light`/`Dark`/`System`).
    pub fn theme_mode(mut self, mode: crate::material::ThemeMode) -> Self {
        self.config = self.config.with_theme_mode(mode);
        self
    }

    /// Optional initial logical window size preference
    /// (KCP.01A: the native host still owns the real surface).
    pub fn size(mut self, width: usize, height: usize) -> Self {
        self.config = self.config.with_dimensions(width, height);
        self
    }

    /// Explicit integer density override (KCP.01D).
    pub fn scale(mut self, scale: usize) -> Self {
        self.config = self.config.with_scale(scale);
        self
    }

    /// Rendering backend preference override.
    pub fn backend(mut self, preference: BackendPreference) -> Self {
        self.config = self.config.with_backend_preference(preference);
        self
    }
}

impl<H> Application for Home<H>
where
    H: Fn(&mut BuildContext) -> View,
{
    fn config(&self) -> io::Result<AppConfig> {
        Ok(self.config.clone())
    }

    fn services(&self, registry: &mut ServiceRegistry) {
        if let Some(binding) = &self.initial_binding {
            binding.dependencies(registry);
        }
    }

    fn build(&self, theme: &MaterialTheme) -> View {
        // Context-free preview path: ephemeral state store,
        // deterministic theme. Real runs go through
        // `build_with_context` with the runtime's store.
        let mut store = StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        ctx.set_theme(theme.clone());
        ctx.set_locale(self.config.resolved_locale(None));
        (self.home)(&mut ctx)
    }

    fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        // The runtime installs the effective theme on `ctx`
        // before building; `ctx.theme()` is the same source
        // of truth used by `ui!(ctx; ...)`.
        (self.home)(ctx)
    }
}

/// Asynchronous launch: runs the application's `on_init` hook
/// before starting the runtime. This is the async counterpart
/// to [`launch`] and [`launch_inner`].
pub async fn launch_async<A: Application>(mut application: A) -> Result<(), AppError> {
    // 1. Resolve configuration from the application.
    let config = application.config()?;

    // 2. Run async initialization hook before creating the Runtime.
    // This allows apps to set up databases, load remote config,
    // initialize caches, etc. before the first build.
    application.on_init().await?;

    // 3. Launch the runtime with the initialized application.
    launch_inner(config, application)
}

/// Convenience entry point for `async fn main()`.
/// Equivalent to `launch_async(app).await`.
pub async fn run_async<A: Application>(app: A) -> Result<(), AppError> {
    launch_async(app).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FontFamily, material::MaterialTheme};

    /// Canonical declarative form: `key: value` lines with
    /// quoted free text (KCP.01H follow-up). `theme` here is
    /// a bare enum word, exactly like the legacy spelling.
    #[test]
    fn reads_canonical_colon_syntax() {
        let config: AppConfig =
            "# Project\ntitle: \"My application\"\nwidth: 320\nheight: 240\nscale: 2\ntheme: dark\nfont: roboto\nbackend: cpu"
                .parse()
                .unwrap();
        assert_eq!(config.title().to_str().unwrap(), "My application");
        assert_eq!(config.dimensions(), (320, 240));
        assert_eq!(config.scale(), 2);
        assert!(config.scale_explicit());
        assert_eq!(config.theme_mode(), crate::material::ThemeMode::Dark);
        assert_eq!(config.theme().typography.family, FontFamily::Roboto);
        assert_eq!(config.backend_preference(), BackendPreference::Cpu);

        // Quoted enum words and quoted numbers are accepted.
        let quoted: AppConfig = "theme: \"dark\"\nwidth: \"320\"\n".parse().unwrap();
        assert_eq!(quoted.theme_mode(), crate::material::ThemeMode::Dark);
        assert_eq!(quoted.dimensions().0, 320);

        // Escapes inside quoted titles.
        let escaped: AppConfig = "title: \"Say \\\"hi\\\"\\tnow\"\n".parse().unwrap();
        assert_eq!(escaped.title().to_str().unwrap(), "Say \"hi\"\tnow");

        // Legacy `=` wins when it precedes a ":" in the value,
        // so old unquoted titles containing colons still parse.
        let legacy_colon: AppConfig = "title = App: Pro\nwidth = 320\n".parse().unwrap();
        assert_eq!(legacy_colon.title().to_str().unwrap(), "App: Pro");
    }

    /// Locale resolution: explicit > system > framework
    /// fallback, with BCP 47-basic normalization at
    /// construction (`es_co` -> `es-CO`).
    #[test]
    fn locale_resolves_explicit_then_system_then_fallback() {
        use crate::runtime::{DEFAULT_LOCALE, normalize_locale};

        assert_eq!(normalize_locale("es_co"), "es-CO");
        assert_eq!(normalize_locale("EN-us"), "en-US");
        assert_eq!(normalize_locale("zh-hans"), "zh-Hans");
        assert_eq!(normalize_locale("  es  "), "es");
        assert_eq!(normalize_locale(""), "");

        let explicit = AppConfig::default().with_locale("es_co");
        assert_eq!(explicit.locale(), Some("es-CO"));
        assert_eq!(explicit.resolved_locale(Some("en-US")), "es-CO");
        assert_eq!(explicit.resolved_locale(None), "es-CO");

        let unset = AppConfig::default();
        assert_eq!(unset.locale(), None);
        assert_eq!(unset.resolved_locale(Some("en_us")), "en-US");
        assert_eq!(unset.resolved_locale(None), DEFAULT_LOCALE);

        let parsed: AppConfig = "locale: es_co\n".parse().unwrap();
        assert_eq!(parsed.locale(), Some("es-CO"));
        assert_eq!(parsed.resolved_locale(None), "es-CO");
    }

    /// Legacy `key = value` spelling stays fully supported
    /// so existing projects and old window.rc contents keep
    /// parsing unchanged.
    #[test]
    fn reads_window_theme_and_font_from_app_rc() {
        let config: AppConfig =
            "# Project\ntitle = My application\nwidth = 320\nheight = 240\nscale = 2\ntheme = dark\nfont = roboto"
                .parse()
                .unwrap();
        assert_eq!(config.title().to_str().unwrap(), "My application");
        assert_eq!(config.dimensions(), (320, 240));
        assert_eq!(config.scale(), 2);
        assert_eq!(config.theme().typography.family, FontFamily::Roboto);
        assert_eq!(
            config.theme().colors.surface,
            MaterialTheme::dark().colors.surface
        );
    }

    #[test]
    fn app_builder_resolves_config_overrides() {
        // Phase M01 entry contract: App wraps the existing
        // Application + AppConfig without duplicating them.
        use crate::prelude::*;

        struct NoopApp;
        impl Application for NoopApp {
            fn build(&self, _theme: &MaterialTheme) -> crate::View {
                crate::column([])
            }
        }

        let app = App::new(NoopApp)
            .title("Test Title")
            .size(320, 240)
            .backend(BackendPreference::Cpu);
        let config = app.config().unwrap();
        assert_eq!(config.title().to_str().unwrap(), "Test Title");
        assert_eq!(config.dimensions(), (320, 240));
        assert_eq!(config.backend_preference(), BackendPreference::Cpu);

        // Invalid sizes keep the configured dimensions:
        // last size() call wins as the override, and an
        // invalid override is dropped at resolution.
        let app = App::new(NoopApp).size(320, 240).size(0, 10);
        assert_eq!(app.config().unwrap().dimensions(), (640, 420));
    }

    /// KCP.01D: only an explicitly supplied scale pins
    /// density; the implicit default permits discovery.
    #[test]
    fn scale_explicitness_tracks_supply() {
        let implicit: AppConfig = "width = 320\nheight = 240".parse().unwrap();
        assert!(!implicit.scale_explicit());
        assert_eq!(implicit.scale(), 1);

        let parsed: AppConfig = "scale = 2".parse().unwrap();
        assert!(parsed.scale_explicit());
        assert_eq!(parsed.scale(), 2);

        let built = AppConfig::default().with_scale(3);
        assert!(built.scale_explicit());
        assert_eq!(built.scale(), 3);

        // Invalid overrides keep previous value and flag.
        let kept = AppConfig::default().with_scale(0);
        assert!(!kept.scale_explicit());
        let kept_explicit: AppConfig = "scale = 2".parse().unwrap();
        let still = kept_explicit.with_scale(0);
        assert!(still.scale_explicit());
        assert_eq!(still.scale(), 2);

        // App builder scale override resolves explicit.
        struct NoopApp;
        impl Application for NoopApp {
            fn build(&self, _theme: &MaterialTheme) -> crate::View {
                crate::column([])
            }
        }
        let app = App::new(NoopApp).scale(2);
        let resolved = app.config().unwrap();
        assert!(resolved.scale_explicit());
        assert_eq!(resolved.scale(), 2);
    }

    #[test]
    fn rejects_config_entries_that_the_host_cannot_use() {
        for invalid in [
            "width = 0",
            "height = 320\nheight = 240",
            "theme = opaque",
            "scale = 100",
            "color = blue",
            // Only Roboto is currently bundled.
            "font = noto",
        ] {
            assert!(invalid.parse::<AppConfig>().is_err(), "{invalid}");
        }
    }

    #[test]
    fn initial_route_defaults_parses_and_validates() {
        let default = AppConfig::default();
        assert_eq!(default.initial_route(), "/");

        let colon: AppConfig = "initial_route: /settings\n".parse().unwrap();
        assert_eq!(colon.initial_route(), "/settings");
        let legacy: AppConfig = "initial_route = /profile\n".parse().unwrap();
        assert_eq!(legacy.initial_route(), "/profile");

        let built = AppConfig::default().with_initial_route("/home");
        assert_eq!(built.initial_route(), "/home");
        let kept = built.with_initial_route("   ");
        assert_eq!(kept.initial_route(), "/home", "empty override is ignored");

        assert!("initial_route:".parse::<AppConfig>().is_err());
        assert!("initial_route:   \n".parse::<AppConfig>().is_err());
    }

    #[test]
    fn async_launch_polls_on_init_before_starting_runtime() {
        use std::future::Future;
        use std::task::{Context, Poll, Waker};

        struct FailInit;
        impl Application for FailInit {
            fn build(&self, _theme: &MaterialTheme) -> crate::View {
                crate::column([])
            }

            async fn on_init(&mut self) -> io::Result<()> {
                Err(io::Error::other("init failed"))
            }
        }

        fn poll_once<F: Future>(future: F) -> Poll<F::Output> {
            let mut future = Box::pin(future);
            let mut cx = Context::from_waker(Waker::noop());
            future.as_mut().poll(&mut cx)
        }

        let failed = |poll: Poll<Result<(), AppError>>| match poll {
            Poll::Ready(Err(error)) => assert_eq!(error.to_string(), "init failed"),
            Poll::Ready(Ok(())) => panic!("on_init error must abort launch"),
            Poll::Pending => panic!("on_init error must resolve immediately"),
        };
        failed(poll_once(launch_async(FailInit)));
        failed(poll_once(App::new(FailInit).run_async()));
    }

    #[test]
    fn rejects_malformed_colon_syntax() {
        for invalid in [
            "title: \"unterminated",
            "title: \"ok\" trailing",
            "width: 0",
            "theme: opaque",
            "width 320",
            ": orphan",
            "title:",
        ] {
            assert!(invalid.parse::<AppConfig>().is_err(), "{invalid}");
        }
    }

    /// Flutter-style `Home` entry: the declaration supplies the
    /// startup config and a `home` builder that receives the
    /// runtime context (active theme and state store), so a
    /// conventional app needs no `impl Application` and no
    /// inline config string.
    #[test]
    fn home_entry_resolves_config_and_builds_with_context_theme_and_state() {
        use crate::prelude::*;

        let home = Home::new(|ctx| {
            let dark = ctx.theme().colors.surface == MaterialTheme::dark().colors.surface;
            let count = ctx.signal(&ctx.local_key("count"), || 0u32);
            let clicks = ctx.observe(&count);
            crate::ui!(ctx;
                Scaffold {
                    title: "Home"
                    Column {
                        spacing: 8
                        Text(format!("{clicks}:{dark}")) { size: 20 }
                        Button("Inc") {
                            on_click: move || {
                                count.update(|value| *value += 1);
                            }
                        }
                    }
                }
            )
        })
        .title("Mi App")
        .theme(MaterialTheme::dark())
        .size(320, 240);

        let config = Application::config(&home).unwrap();
        assert_eq!(config.title().to_str().unwrap(), "Mi App");
        assert_eq!(config.dimensions(), (320, 240));
        assert_eq!(
            config.theme().colors.surface,
            MaterialTheme::dark().colors.surface
        );

        let mut runtime = Runtime::new(
            "width: 320\nheight: 240\ntheme: dark\nbackend: cpu"
                .parse()
                .unwrap(),
            home,
        )
        .unwrap();
        runtime.render().unwrap();
        let labels = |runtime: &Runtime<Home<_>>| -> Vec<String> {
            runtime
                .semantics_tree()
                .iter()
                .filter_map(|node| node.label.clone())
                .collect()
        };
        assert!(
            labels(&runtime).iter().any(|label| label == "0:true"),
            "{:?}",
            labels(&runtime)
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
        assert!(
            labels(&runtime).iter().any(|label| label == "1:true"),
            "{:?}",
            labels(&runtime)
        );
    }
}
