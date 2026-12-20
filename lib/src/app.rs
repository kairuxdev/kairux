//! Desktop entry point. The runtime owns configuration and the `Application`
//! contract. This module selects the native host and adapts command-line
//! arguments to the shared build and render path.

use std::{
    fs::File,
    io::{self, BufWriter},
};

use crate::{BackendPreference, Frame, material::MaterialTheme, runtime::Runtime};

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
}
