//! Kairux runtime: application configuration, lifecycle and execution. Owns the
//! application, persistent frame (including the font manager and its cache) and
//! current root view. Native hosts translate operating system events and present
//! frames. Interaction, scrolling and rebuilds use existing frame contracts here.
//! The runtime depends on core, the engine and Material configuration, never a
//! specific platform. Core, typography and the engine do not depend on the
//! runtime.

mod async_task;
mod constructor;
mod diagnostics;
mod event;
pub mod focus;
mod gesture;
mod history;
mod invalidation;
mod keyboard_scroll;
mod lifecycle;
mod pointer;
mod regional;
mod scheduler;
mod scroll;
mod services;
mod viewport;

pub use async_task::{AsyncValue, CancellationToken, TaskHandle, TaskHub};
pub use event::{
    CursorKind, Event, EventOutcome, KeyChord, KeyCode, KeyModifiers, PointerButton, PointerDevice,
    PointerId,
};
pub use focus::{FocusCommand, FocusDestination, FocusError, FocusTransition};
pub use invalidation::Invalidation;
pub(crate) use invalidation::PendingSlot;
pub use lifecycle::LifecycleState;
pub use scheduler::{FrameOutcome, FrameScheduler, TickOutcome};
pub use services::{Bindings, ServiceRegistry};

use std::{
    ffi::{CStr, CString},
    io,
    str::FromStr,
    time::{Duration, Instant},
};

use crate::typography::FontManagerError;
use crate::widgets::{
    BackBinding, BuildContext, BuildOutcome, ButtonBinding, DetectorRegistration, DiagnosticsInfo,
    GestureBinding, GestureCallbackKind, GestureEvent, KeyBinding, OwnedSubscription,
    PointerBinding, PointerPhase, PointerSample, RetainedRegion, ScrollControllerInner, StateError,
    StateStore, ValueBinding, VirtualWindow, WidgetKey, dependency_owners_from,
    regions_from_outcome, visible_range,
};
use crate::{
    ButtonId, FontFamily, Frame, View,
    material::{MaterialTheme, ThemeMode},
};

/// Application startup configuration.
///
/// Configuration is a *preference* surface, not a metrics
/// authority (KCP.01A): `width`/`height` express the
/// requested initial window size on native hosts and the
/// explicit render size for offscreen/headless construction
/// (`Runtime::new`, `--ppm` export, tests). Once a native
/// surface exists, [`SurfaceMetrics`] reported by the host
/// are authoritative for layout and rendering; a window on
/// a 4K display may still have a small logical viewport.
/// `scale` is the requested integer density for desktop
/// hosts until a host reports a measured density.
///
/// # Declarative text form
///
/// The canonical text syntax is one `key: value` entry per
/// line (quoted strings welcome for free text):
///
/// ```text
/// title: "My App"
/// theme: dark
/// font: roboto
/// backend: cpu
/// width: 800
/// height: 600
/// scale: 2
/// ```
///
/// The legacy `key = value` spelling is still accepted so
/// existing projects (including old `window.rc` contents)
/// keep parsing unchanged. Keys are `title`, `width`,
/// `height`, `scale`, `theme`, `font`, `locale` and `backend`;
/// `#` starts a comment line.
/// Deterministic locale fallback when neither the app nor
/// the host supplies one (English-first policy).
pub const DEFAULT_LOCALE: &str = "en";

/// Normalizes a BCP 47-basic locale tag: trims whitespace,
/// converts `_` separators to `-`, lowercases the language
/// subtag, uppercases a two-letter region (`es-co` ->
/// `es-CO`), titlecases a four-letter script (`zh-hans` ->
/// `zh-Hans`) and lowercases everything else. Empty input
/// normalizes to empty (callers treat it as unset).
pub fn normalize_locale(value: &str) -> String {
    let cleaned: String = value
        .trim()
        .chars()
        .map(|c| if c == '_' { '-' } else { c })
        .collect();
    cleaned
        .split('-')
        .enumerate()
        .map(|(index, part)| {
            if index == 0 {
                part.to_ascii_lowercase()
            } else if part.len() == 2 && part.chars().all(|c| c.is_ascii_alphabetic()) {
                part.to_ascii_uppercase()
            } else if part.len() == 4 && part.chars().all(|c| c.is_ascii_alphabetic()) {
                let mut chars = part.chars();
                match chars.next() {
                    Some(first) => {
                        first.to_ascii_uppercase().to_string()
                            + &chars.as_str().to_ascii_lowercase()
                    }
                    None => String::new(),
                }
            } else {
                part.to_ascii_lowercase()
            }
        })
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

#[derive(Clone)]
pub struct AppConfig {
    title: CString,
    width: usize,
    height: usize,
    scale: usize,
    /// Whether `scale` was explicitly supplied (parser key
    /// or `with_scale`), as opposed to the implicit default
    /// (KCP.01D): only an explicit value pins the density;
    /// the implicit default permits native discovery.
    scale_explicit: bool,
    theme: MaterialTheme,
    theme_mode: ThemeMode,
    /// True once a concrete theme was installed explicitly
    /// (`with_theme`): explicit themes win over `ThemeMode`
    /// resolution (including system appearance changes).
    theme_explicit: bool,
    /// Explicit application locale (BCP 47, normalized at
    /// construction): `None` resolves from the system locale
    /// when a host reports one, else the framework fallback.
    locale: Option<String>,
    backend_preference: crate::BackendPreference,
    initial_route: String,
}

impl AppConfig {
    /// Initial named route used by declarative `RouterHost` applications.
    pub fn initial_route(&self) -> &str {
        &self.initial_route
    }

    /// Sets the initial named route. Empty names are ignored, matching the
    /// parser's validation and preserving the current value.
    pub fn with_initial_route(mut self, route: impl Into<String>) -> Self {
        let route = route.into();
        if !route.trim().is_empty() {
            self.initial_route = route;
        }
        self
    }

    pub fn title(&self) -> &CStr {
        &self.title
    }

    /// Requested logical window size (preference, KCP.01A).
    ///
    /// On native hosts this is only the initial size the
    /// host asks the window system for; the compositor may
    /// assign another size, which then arrives as
    /// [`SurfaceMetrics`] and governs layout. In explicit
    /// offscreen construction (`Runtime::new`, `render_app`)
    /// it is the exact render size.
    pub fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// Requested integer density for desktop hosts.
    ///
    /// Only meaningful as an override when explicit (see
    /// [`AppConfig::scale_explicit`]); the implicit default
    /// value 1 lets hosts resolve density natively
    /// (KCP.01D). Hosts use the resolved density for
    /// physical↔logical conversion until they can report a
    /// measured one (fractional-density discovery is
    /// deferred platform work, KCP.01C). It is not a
    /// substitute for consistent host metrics: every host
    /// resize branch must emit the same density it used to
    /// create the surface.
    pub fn scale(&self) -> usize {
        self.scale
    }

    /// Whether the density was explicitly requested via
    /// the `scale` key or [`AppConfig::with_scale`]
    /// (KCP.01D). When false, `scale()` is the implicit
    /// default (1) and native hosts may resolve the
    /// effective density from platform discovery instead.
    pub fn scale_explicit(&self) -> bool {
        self.scale_explicit
    }

    /// Replaces the requested integer density and marks it
    /// explicit (builder style, KCP.01D). Zero, or scales
    /// whose product with the current dimensions exceeds
    /// the parser's `i16` bound, are ignored (previous
    /// value and explicitness kept), matching `with_dimensions`.
    pub fn with_scale(mut self, scale: usize) -> Self {
        let valid = scale > 0
            && self
                .width
                .checked_mul(scale)
                .is_some_and(|v| v <= i16::MAX as usize)
            && self
                .height
                .checked_mul(scale)
                .is_some_and(|v| v <= i16::MAX as usize);
        if valid {
            self.scale = scale;
            self.scale_explicit = true;
        }
        self
    }

    pub fn theme(&self) -> &MaterialTheme {
        &self.theme
    }

    /// Replaces the root theme (builder style). An explicit
    /// theme wins over `ThemeMode` resolution, including
    /// host-reported system appearance changes.
    pub fn with_theme(mut self, theme: MaterialTheme) -> Self {
        self.theme = theme;
        self.theme_explicit = true;
        self
    }

    /// Appearance mode (M07.1): explicit `Light`/`Dark` are
    /// never overridden by the OS; `System` follows the
    /// host-reported appearance with a light fallback.
    pub fn theme_mode(&self) -> ThemeMode {
        self.theme_mode
    }

    /// Sets the appearance mode and clears any explicit
    /// theme installed by `with_theme` (mode resolution
    /// takes over again).
    pub fn with_theme_mode(mut self, mode: ThemeMode) -> Self {
        self.theme_mode = mode;
        self.theme_explicit = false;
        self
    }

    /// Whether a concrete theme was installed explicitly
    /// (wins over mode resolution).
    pub(crate) fn theme_is_explicit(&self) -> bool {
        self.theme_explicit
    }

    /// Explicitly configured locale (normalized BCP 47), if
    /// any. Builds read the resolved value through
    /// `BuildContext::locale` instead of this raw setting.
    pub fn locale(&self) -> Option<&str> {
        self.locale.as_deref()
    }

    /// Sets the application locale (builder style): the
    /// value is normalized (see [`normalize_locale`]); an
    /// empty value clears the explicit locale.
    pub fn with_locale(mut self, locale: impl Into<String>) -> Self {
        let normalized = normalize_locale(&locale.into());
        self.locale = (!normalized.is_empty()).then_some(normalized);
        self
    }

    /// Deterministic locale resolution: explicit locale
    /// wins, then the host-reported system locale (when a
    /// host supplies one), then the framework fallback
    /// ([`DEFAULT_LOCALE`]). All inputs are normalized.
    pub fn resolved_locale(&self, system: Option<&str>) -> String {
        if let Some(locale) = &self.locale {
            return locale.clone();
        }
        if let Some(system) = system {
            let normalized = normalize_locale(system);
            if !normalized.is_empty() {
                return normalized;
            }
        }
        DEFAULT_LOCALE.to_string()
    }

    /// Effective theme for a host-reported system appearance
    /// (`None` = unavailable: deterministic light fallback
    /// for `System`). Typography family of the configured
    /// theme is preserved across mode resolution.
    pub(crate) fn effective_theme(&self, system_dark: Option<bool>) -> MaterialTheme {
        if self.theme_explicit {
            return self.theme.clone();
        }
        ThemeMode::resolve(self.theme_mode, system_dark)
            .with_font_family(self.theme.typography.family.clone())
    }

    /// Backend preference for the app's `Frame` (builder
    /// style; keeps `Auto` unless changed).
    pub fn with_backend_preference(mut self, preference: crate::BackendPreference) -> Self {
        self.backend_preference = preference;
        self
    }

    /// Replaces the window title (builder style, Phase
    /// M01/API-12). Titles containing an interior NUL are
    /// ignored (the previous title is kept) because the
    /// title is stored as a `CString` for the hosts.
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        if let Ok(title) = CString::new(title.into()) {
            self.title = title;
        }
        self
    }

    /// Replaces the requested logical window size (builder
    /// style, Phase M01/API-12; preference semantics per
    /// KCP.01A — see [`AppConfig::dimensions`]). Zero
    /// dimensions, or sizes whose scaled product exceeds
    /// the parser's `i16` bound, are ignored (previous size
    /// kept), matching the `FromStr` validation rules.
    pub fn with_dimensions(mut self, width: usize, height: usize) -> Self {
        let valid = width > 0
            && height > 0
            && width
                .checked_mul(self.scale)
                .is_some_and(|v| v <= i16::MAX as usize)
            && height
                .checked_mul(self.scale)
                .is_some_and(|v| v <= i16::MAX as usize);
        if valid {
            self.width = width;
            self.height = height;
        }
        self
    }

    pub fn backend_preference(&self) -> crate::BackendPreference {
        self.backend_preference
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            title: c"K A I R U X".to_owned(),
            width: 640,
            height: 420,
            scale: 1,
            scale_explicit: false,
            theme: MaterialTheme::light(),
            theme_mode: ThemeMode::Light,
            theme_explicit: false,
            locale: None,
            backend_preference: crate::BackendPreference::Auto,
            initial_route: "/".to_string(),
        }
    }
}

/// Strips one pair of surrounding double quotes from a
/// config value, processing the usual backslash escapes
/// (`\"`, `\\`, `\n`, `\t`, `\r`). Unquoted values pass
/// through unchanged (legacy form); a lone or unterminated
/// quote is an error rather than a silent literal.
fn unquote_value(value: &str, invalid: &mut dyn FnMut(&str) -> io::Error) -> io::Result<String> {
    if !value.starts_with('"') {
        return Ok(value.to_string());
    }
    let mut out = String::with_capacity(value.len());
    let mut chars = value[1..].chars();
    loop {
        match chars.next() {
            None => return Err(invalid("unterminated quoted value")),
            Some('"') => {
                let rest: String = chars.collect();
                if rest.trim().is_empty() {
                    return Ok(out);
                }
                return Err(invalid("unexpected text after closing quote"));
            }
            Some('\\') => match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => return Err(invalid("unterminated quoted value")),
            },
            Some(ch) => out.push(ch),
        }
    }
}

impl FromStr for AppConfig {
    type Err = io::Error;

    fn from_str(contents: &str) -> io::Result<Self> {
        let mut config = Self::default();
        let mut mode = ThemeMode::Light;
        let mut font = FontFamily::default();
        let mut seen = std::collections::HashSet::new();

        for (index, line) in contents.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let invalid = |message: &str| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("app.rc, line {}: {message}", index + 1),
                )
            };
            // Canonical separator is ":" (see the type docs);
            // "=" remains accepted for legacy configurations.
            // A legacy line has its "=" before any ":" inside
            // the value (e.g. `title = App: Pro`), so pick the
            // separator that comes first.
            let (colon_at, equals_at) = (line.find(':'), line.find('='));
            let (key, value) = match (colon_at, equals_at) {
                (Some(c), Some(e)) if e < c => line.split_once('=').expect("both present"),
                (Some(_), _) => line.split_once(':').expect("both present"),
                (None, Some(_)) => line.split_once('=').expect("both present"),
                (None, None) => {
                    return Err(invalid("use key: value (or legacy key = value)"));
                }
            };
            let key = key.trim();
            let value = unquote_value(value.trim(), &mut |message| invalid(message))?;
            if !seen.insert(key) {
                return Err(invalid("duplicate key"));
            }
            let dimension = || {
                value
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| invalid("expected a positive integer"))
            };
            match key {
                "title" => {
                    if value.is_empty() {
                        return Err(invalid("empty title"));
                    }
                    config.title = CString::new(value)
                        .map_err(|_| invalid("title contains a null character"))?;
                }
                "width" => config.width = dimension()?,
                "height" => config.height = dimension()?,
                "scale" => {
                    config.scale = dimension()?;
                    config.scale_explicit = true;
                }
                "theme" => match value.as_str() {
                    "light" => mode = ThemeMode::Light,
                    "dark" => mode = ThemeMode::Dark,
                    "system" => mode = ThemeMode::System,
                    _ => return Err(invalid("theme accepts light, dark or system")),
                },
                "font" => match value.as_str() {
                    "roboto" => font = FontFamily::Roboto,
                    _ => return Err(invalid("font accepts roboto")),
                },
                "locale" => {
                    let normalized = normalize_locale(&value);
                    if normalized.is_empty() {
                        return Err(invalid("empty locale"));
                    }
                    config.locale = Some(normalized);
                }
                "initial_route" => {
                    if value.trim().is_empty() {
                        return Err(invalid("initial_route must not be empty"));
                    }
                    config.initial_route = value;
                }
                "backend" => match value.as_str() {
                    "auto" => config.backend_preference = crate::BackendPreference::Auto,
                    "cpu" => config.backend_preference = crate::BackendPreference::Cpu,
                    "gpu" => config.backend_preference = crate::BackendPreference::Gpu,
                    _ => return Err(invalid("backend accepts auto, cpu or gpu")),
                },
                _ => return Err(invalid("unknown key")),
            }
        }
        if [config.width, config.height].into_iter().any(|side| {
            side.checked_mul(config.scale)
                .is_none_or(|scaled| scaled > i16::MAX as usize)
        }) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "app.rc: scaled window dimensions exceed 32767 pixels",
            ));
        }
        config.theme_mode = mode;
        config.theme = ThemeMode::resolve(mode, None).with_font_family(font);
        Ok(config)
    }
}

/// Provenance of the effective density (KCP.01D).
///
/// Distinguishes measured/discovered density from
/// estimates and fallbacks so diagnostics never present a
/// fallback as detected native scale. Hosts install the
/// source alongside the metrics they apply; offscreen
/// construction reports `Offscreen`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DensitySource {
    /// Explicit `AppConfig` scale override.
    ExplicitOverride,
    /// XSettings window scaling factor (Linux hosts).
    XSettings,
    /// Measured native scale reported by the host (e.g.
    /// the AppKit backing scale factor on macOS).
    NativeScale,
    /// Xft.dpi hint (font DPI / 96): an estimate of
    /// effective scale, not a measured compositor scale.
    FontDpiHint,
    /// Safe default when no reliable source exists.
    #[default]
    Fallback,
    /// Offscreen/headless construction: density is fixed
    /// by the explicit construction contract.
    Offscreen,
}

/// Authoritative native surface metrics (KCP.01A).
///
/// The actual physical pixel dimensions of a native window
/// surface plus the effective density mapping them to
/// logical units:
///
/// ```text
/// logical_width  = physical_width  / density
/// logical_height = physical_height / density
/// ```
///
/// Physical dimensions are authoritative for the render
/// target and are stored exactly; logical dimensions are
/// derived by rounding (`round(physical / density)`, the
/// same rule the frame surface applies), so reconstructing
/// physical size from the rounded logical size may differ
/// by at most one physical pixel per axis on odd sizes.
/// Monitor dimensions are never surface metrics: a window
/// on a 4K display may have a much smaller surface.
///
/// This type is the single metrics contract shared by
/// native startup (`Runtime::new_with_surface_metrics`),
/// resize events and offscreen construction; there is no
/// second global viewport state. A zero-sized or invalid
/// surface is rejected by [`SurfaceMetrics::validate`]
/// before any frame allocation or application build.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceMetrics {
    physical_width: usize,
    physical_height: usize,
    density: f32,
}

impl SurfaceMetrics {
    /// Maximum supported density (8×), matching the frame
    /// surface validation bound.
    pub const MAX_DENSITY: f32 = 8.0;

    /// Creates validated metrics. Zero physical dimensions
    /// and non-finite or out-of-range densities are errors.
    pub fn new(physical_width: usize, physical_height: usize, density: f32) -> io::Result<Self> {
        let metrics = Self {
            physical_width,
            physical_height,
            density,
        };
        metrics.validate()?;
        Ok(metrics)
    }

    /// Checks the surface validity contract (KCP.01A §12):
    /// positive physical dimensions and a finite density in
    /// `(0, MAX_DENSITY]`. Minimized/hidden surfaces surface
    /// upstream as zero dimensions and are rejected here
    /// rather than allocated as fallback render targets.
    ///
    /// A surface whose derived logical size would round to
    /// zero on either axis (physical size below half the
    /// density, e.g. 3px at 8x) is likewise invalid: the
    /// frame surface rejects logical-zero targets, so such
    /// metrics are classified here as temporarily
    /// unavailable rather than allocated. Real window
    /// surfaces are orders of magnitude above this bound.
    pub fn validate(&self) -> io::Result<()> {
        if self.physical_width == 0 || self.physical_height == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "surface metrics: physical dimensions must be positive",
            ));
        }
        if !self.density.is_finite() || self.density <= 0.0 || self.density > Self::MAX_DENSITY {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "surface metrics: density must be finite and within (0, 8]",
            ));
        }
        let rounds_to_zero =
            |physical: usize| (physical as f64 / f64::from(self.density)).round() < 1.0;
        if rounds_to_zero(self.physical_width) || rounds_to_zero(self.physical_height) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "surface metrics: physical size too small for density (logical size would be zero)",
            ));
        }
        Ok(())
    }

    /// Actual surface width in physical pixels.
    pub fn physical_width(&self) -> usize {
        self.physical_width
    }

    /// Actual surface height in physical pixels.
    pub fn physical_height(&self) -> usize {
        self.physical_height
    }

    /// Effective density (logical = physical / density).
    pub fn density(&self) -> f32 {
        self.density
    }

    /// Logical viewport size derived from the physical
    /// size and density by rounding, clamped to at least
    /// 1×1 (a 1px surface at 8× density rounds to 0 logical
    /// pixels; the physical size remains authoritative).
    /// This matches the frame surface derivation exactly
    /// for every valid input.
    pub fn logical_dimensions(&self) -> (usize, usize) {
        (
            Self::logical(self.physical_width, self.density),
            Self::logical(self.physical_height, self.density),
        )
    }

    fn logical(physical: usize, density: f32) -> usize {
        let scaled = (physical as f64 / f64::from(density)).round();
        if scaled <= 1.0 { 1 } else { scaled as usize }
    }
}

/// Application root. Implementations retain state between clicks.
/// `on_init` stays an `async fn` so applications can implement it with a
/// plain `async fn`; the runtime polls it on the calling thread.
#[allow(async_fn_in_trait)]
pub trait Application {
    /// Override to supply custom startup settings.
    fn config(&self) -> io::Result<AppConfig> {
        Ok(AppConfig::default())
    }

    fn build(&self, theme: &MaterialTheme) -> View;

    /// Builds with local state (Phase 8.2). Defaults to `build`. Override for
    /// stateful components that claim state through `ctx`. The runtime preserves
    /// claimed state across builds and reclaims absent keys after successful
    /// builds only.
    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let _ = ctx;
        self.build(theme)
    }

    /// Advances transitions by elapsed time since the previous tick. Reports
    /// visual changes and whether more ticks are needed. Defaults to no work.
    fn tick(&mut self, _elapsed: Duration) -> TickOutcome {
        TickOutcome::default()
    }

    /// Opt-in periodic ticking (06F): when true, the host
    /// wakes the runtime at the frame interval even without
    /// animations or pending invalidations, so `tick` can
    /// poll/refresh on its own cadence (e.g. a dashboard).
    /// Default false: static apps never wake the host.
    fn wants_periodic_ticks(&self) -> bool {
        false
    }

    fn on_click(&mut self, _id: ButtonId) {}

    /// Optional vector coverage mode the runtime applies
    /// to the frame before every render (06D), e.g. a
    /// Performance Lab toggle. `None` leaves the frame's
    /// current mode untouched.
    fn vector_raster_mode(&self) -> Option<crate::VectorRasterMode> {
        None
    }

    /// State preserved by the Android development host across installations.
    /// Applications own the format and choose which values to save.
    fn save_reload_state(&self) -> Option<Vec<u8>> {
        None
    }

    /// Restores state before the first build. Ignore incompatible versions to
    /// allow continued development after format changes.
    fn restore_reload_state(&mut self, _bytes: &[u8]) {}

    /// Current value of a binding in a declarative live layout.
    fn live_value(&self, _name: &str) -> Option<String> {
        None
    }

    /// Registers app-scoped shared services (Phase 07E),
    /// called once by the Runtime before the first build.
    /// Builds resolve them with `BuildContext::service`.
    fn services(&self, _registry: &mut ServiceRegistry) {}

    /// Back/Escape handling (Phase 07D), consulted after
    /// the IME check and registered back bindings. Return
    /// `true` when the event was consumed (typically by
    /// closing an overlay or popping navigation); the
    /// Runtime rebuilds after a consumed event.
    fn on_back(&mut self) -> bool {
        let _ = self;
        false
    }

    /// Pending focus command after `on_click` (e.g. a
    /// gallery Next/Previous button). The Runtime executes
    /// it after the click rebuild; default: none.
    fn take_focus_command(&mut self) -> Option<FocusCommand> {
        let _ = self;
        None
    }

    /// Called once after each Active to Suspended transition. Receives only the
    /// application, without runtime lifecycle access.
    fn on_pause(&mut self) {}

    /// Called after resuming from suspension.
    fn on_resume(&mut self) {}

    /// Called once on termination. The runtime continues to own resources until
    /// drop.
    fn on_terminate(&mut self) {}

    /// Asynchronous initialization hook, run by [`run_async`](crate::run_async)
    /// and [`launch_async`](crate::launch_async) before the runtime starts.
    /// Defaults to no work.
    async fn on_init(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Coordinates application execution. Owns configuration, application, persistent
/// frame and current root. Creation builds and renders the initial view. Accepted
/// clicks may rebuild immediately; the host schedules rendering.
fn backend_requested_name(preference: crate::BackendPreference) -> String {
    match preference {
        crate::BackendPreference::Auto => "auto".to_string(),
        crate::BackendPreference::Cpu => "cpu".to_string(),
        crate::BackendPreference::Gpu => "gpu".to_string(),
    }
}

pub struct Runtime<A: Application> {
    live_text: Vec<(String, String)>,
    live_layouts: std::collections::BTreeMap<String, crate::live_layout::LiveLayout>,
    config: AppConfig,
    /// Host-reported system appearance (`None` until a host
    /// reports one; `ThemeMode::System` then falls back to
    /// light deterministically).
    system_dark: Option<bool>,
    /// Interaction-identity warnings from the last applied
    /// build (M07.2/API-21), surfaced in diagnostics.
    last_interaction_warnings: usize,
    /// Whether the last committed build registered root
    /// overlays (M07.4): resizes rebuild immediately then,
    /// so registered panels never keep stale coordinates.
    has_registered_overlays: bool,
    application: A,
    frame: Frame,
    root: View,
    /// Live dirty-identity set (RT-22 stage 1): signal and
    /// computed identities changed since the last rebuild
    /// snapshot; taken (emptied) at each rebuild start.
    dirty_signals: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<usize>>>,
    /// Signal/computed identities observed by the last
    /// applied build (RT-22 stage 1 bookkeeping).
    last_observed: Vec<usize>,
    /// Shared invalidation slot (Phase 07E): signals and
    /// async completions merge rebuild requests from any
    /// thread; consumed at frame boundaries on the UI thread.
    /// The epoch in `PendingSlot` guards clears against
    /// invalidations raised mid-build/mid-render (RT-01).
    pending: std::sync::Arc<std::sync::Mutex<PendingSlot>>,
    /// Background task hub (Phase 07E).
    hub: std::sync::Arc<crate::runtime::async_task::TaskHub>,
    /// App-scoped services (Phase 07E).
    services: ServiceRegistry,
    /// Subscription guards of the last applied build, owner-tagged (M04.3).
    signal_subscriptions: Vec<OwnedSubscription>,
    /// Retained component boundaries and lifecycle metadata (M04.3,
    /// ADR-008). Not a second visual tree: paths index into `root`.
    retained_regions: std::collections::HashMap<WidgetKey, RetainedRegion>,
    /// Scope suffixes retaining offstage route state
    /// (M08.5), replaced on root commits and unioned on
    /// regional commits.
    route_retention_suffixes: Vec<String>,
    /// Last converted inspector snapshot (M09.2).
    last_inspector_snapshot: Option<std::sync::Arc<crate::widgets::InspectorSnapshot>>,
    /// Runtime-inspection enablement + cache (M09.4).
    runtime_inspection_enabled: bool,
    last_runtime_snapshot: Option<std::sync::Arc<crate::widgets::RuntimeSnapshot>>,
    /// Last spatial outcome snapshot for builds (KGA.4).
    spatial_preview: Option<std::sync::Arc<crate::SpatialRenderOutcome>>,
    /// Requests drained from the last commit outcome,
    /// executed before the next render (KGA.4).
    pending_spatial: Vec<crate::SpatialRenderRequest>,
    /// Retained regions whose claimed animations changed
    /// on the last tick (M08.2): consumed by the regional
    /// planner as explicit rebuild targets when no
    /// reactive dirty set is pending.
    pending_animation_regions: Vec<WidgetKey>,
    /// Child-index path of each retained boundary in the applied tree.
    retained_paths: std::collections::HashMap<WidgetKey, Vec<usize>>,
    /// Cell identity -> owners that observed it at last application.
    dependency_owners:
        std::collections::HashMap<usize, std::collections::HashSet<Option<WidgetKey>>>,
    /// Direct claims made outside any retained boundary at last root build.
    root_claimed: std::collections::HashSet<WidgetKey>,
    /// Whether the applied tree contains any LayoutBuilder.
    has_layout_builders: bool,
    /// Root build executions (M04.3 metrics): actual
    /// `build_with_context` calls, including failed passes.
    root_build_executions: u64,
    /// Regional factory executions attempted by the planner.
    regional_build_executions: u64,
    /// A rebuild committed since the last history sample
    /// (M09.3 build attribution for frame samples).
    built_since_render: bool,
    /// Boundary requests accepted by the planner (cumulative).
    invalidated_boundaries: u64,
    /// Regional rebuilds committed (cumulative).
    rebuilt_boundaries: u64,
    /// Redundant requests merged away by planner deduplication.
    coalesced_rebuild_requests: u64,
    /// Root fallbacks recorded while retained regions exist.
    root_fallbacks: u64,
    last_root_fallback_reason: Option<String>,
    /// Animation controllers claimed by the last applied
    /// build (Phase 07F), advanced on every tick.
    animation_registry: std::collections::HashMap<WidgetKey, crate::widgets::AnimationController>,
    /// Keyboard bindings of the last applied build (07G).
    key_bindings: Vec<KeyBinding>,
    /// System cursors by button id, last applied build (07G).
    cursors: Vec<(ButtonId, CursorKind, Option<WidgetKey>)>,
    /// Semantics value-action handlers (07G).
    value_bindings: Vec<ValueBinding>,
    /// Tooltip anchors of the last applied build (07G).
    tooltip_anchors: Vec<(ButtonId, Option<WidgetKey>)>,
    /// Current hover target (07G), hover-capable devices only.
    hovered_button: Option<ButtonId>,
    hover_pos: (usize, usize),
    hover_since: Option<Instant>,
    hover_tooltip_announced: Option<ButtonId>,
    /// Last known clock (dispatch/tick instants) for hover age.
    now_hint: Instant,
    /// Host-reported reduced-motion override (07G); `None`
    /// falls back to the theme's motion tokens.
    reduced_motion_override: Option<bool>,
    lifecycle: LifecycleState,
    scheduler: FrameScheduler,
    /// Bounded recent-frame history (06A profiling).
    frame_history: history::FrameHistory,
    /// Duration of the last Application build (rebuild_root).
    last_build_duration: std::time::Duration,
    /// Duration of the last dispatched event handling.
    last_event_duration: std::time::Duration,
    /// Render requests that reached the frame renderer.
    frames_requested: u64,
    /// Render requests that completed successfully.
    frames_executed: u64,
    /// Executed frames that reached presentation (native
    /// present or mirror ready).
    frames_presented: u64,
    /// Reconciliation counters of the last rebuild (06B).
    recon_last: history::ReconStats,
    keyboard_scroll: keyboard_scroll::KeyboardScroll,
    /// Host-reported window insets (Phase 07C, logical px),
    /// installed into every build's diagnostics snapshot.
    window_insets: crate::widgets::WindowInsets,
    /// Provenance of the effective density (KCP.01D):
    /// installed by native hosts, carried into every
    /// build's diagnostics snapshot. Display metadata is
    /// diagnostic only — it never overrides the frame's
    /// authoritative surface metrics.
    density_source: DensitySource,
    /// Name of the monitor the window currently sits on,
    /// when the host can determine it (Linux XRandR,
    /// KCP.01D). Diagnostic only, like `density_source`.
    display_monitor: Option<String>,
    /// Window-inset area the host frame already excludes
    /// (Phase 07H.2): `None` assumes the host sized the
    /// frame inside the content rect, i.e. all reported
    /// insets are already consumed and `SafeArea` starts
    /// from zero (plus overlay-keyboard occlusion).
    consumed_insets: Option<crate::widgets::WindowInsets>,
    /// Layout debug inspector configuration in effect
    /// (Phase 07H.2): host-installed or claimed per build.
    layout_debug_config: crate::LayoutDebugConfig,
    /// LayoutBuilder local constraints from the last
    /// measure pass (Phase 07H.2), shared into builds.
    builder_constraints:
        std::sync::Arc<std::collections::HashMap<WidgetKey, crate::BoxConstraints>>,
    /// One-shot warning latch for unconverged/failed
    /// LayoutBuilder measure passes (RT-12/13, Phase M03);
    /// reset when a measure converges or builders go away.
    builder_unconverged_warned: bool,
    /// Virtual keyboard open on a resized host (Phase 07C;
    /// set by `rebuild_for_keyboard`).
    keyboard_visible: bool,
    /// Overlay keyboard occlusion in logical px (Phase 07C;
    /// hosts that do not resize report it here).
    keyboard_height: f32,
    /// Runtime-owned local state survives rebuilds and suspension until
    /// reclamation or runtime drop.
    store: StateStore,
    /// Click bindings replaced atomically on successful builds.
    bindings: Vec<ButtonBinding>,
    /// Pointer capture bindings from the last applied build.
    pointer_bindings: Vec<PointerBinding>,
    /// Focus-directed text editing bindings.
    text_bindings: Vec<crate::widgets::TextBinding>,
    /// Back handlers invoked in reverse registration order.
    back_bindings: Vec<BackBinding>,
    /// IME session generation changes with the focused editor or a recreated
    /// connection.
    ime_session: u64,
    ime_target_generation: u64,
    ime_last_editor: Option<WidgetKey>,
    /// Last click rebuild error from `pointer_up`, retrieved through
    /// `take_build_error`. `flush`, `rebuild` and `dispatch` return errors
    /// directly.
    last_build_error: Option<StateError>,
    /// Last applied virtual list windows. Scrolling within a window can skip
    /// rebuilding.
    virtual_windows: std::collections::HashMap<crate::ScrollId, VirtualWindow>,
    /// Active capture identity from pointer down. A replacement key on the same
    /// button cancels capture instead of transferring the gesture.
    capture_session: Option<(ButtonId, WidgetKey)>,
    /// Logical focus manager: applied registry and focused destination.
    focus: focus::FocusManager,
    /// Last focus command error from `pointer_up`.
    last_focus_error: Option<FocusError>,
    /// Tracked pointer contacts and their gesture arenas (M05.1).
    sequences: std::collections::HashMap<PointerId, gesture::PointerSequence>,
    /// Movement threshold separating tap from drag/scroll (M05.1).
    touch_slop_logical_px: f32,
    /// Cumulative arena resolutions (M05.1 diagnostics).
    accepted_gestures: u64,
    rejected_gestures: u64,
    cancelled_pointer_sequences: u64,
    /// Host wake callback shared with the task hub and every
    /// registered scroll controller (ADR-020): enqueued scroll
    /// commands must wake the host exactly like task completions.
    /// Interior slot because `set_wake_callback` takes `&self`.
    host_wake_slot: std::sync::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
    /// Linked scroll controllers by container id (M05.3).
    scroll_controllers: std::collections::HashMap<
        crate::ScrollId,
        (std::sync::Arc<ScrollControllerInner>, Option<WidgetKey>),
    >,
    /// Active scroll activities by container id (M05.3).
    scroll_activities: std::collections::HashMap<crate::ScrollId, scroll::ScrollActivity>,
    /// Cumulative scroll offset applications (M05.3 diagnostics).
    scroll_offset_updates: u64,
    fling_executions: u64,
    nested_residual_transfers: u64,
    /// Window items constructed by the last applied build (M05.3).
    virtualized_items_constructed: usize,
    /// Committed gesture detectors by key (M05.2).
    detectors: std::collections::HashMap<WidgetKey, DetectorRegistration>,
    /// Owned gesture callbacks of the last applied build (M05.2).
    gesture_bindings: Vec<GestureBinding>,
    /// Parked first tap awaiting double-tap resolution (M05.2).
    pending_double_tap: Option<gesture::PendingDoubleTap>,
    /// Active two-contact collective gesture, if any (M05.2).
    collective: Option<gesture::CollectiveGesture>,
    /// Double-tap window in host microseconds (M05.2).
    double_tap_interval_us: u64,
    /// Last (unwrapped host time, runtime instant) anchor (M05.2).
    host_anchor: Option<(u64, Instant)>,
    host_last_raw_us: Option<u64>,
    host_wrap_epoch_us: u64,
    /// Runtime clock epoch for unanchored host-time estimates (M05.2).
    clock_epoch: Instant,
    /// Set by `finish_surface_resize` when surface geometry changed;
    /// consumed by `render_revealing` to rebuild the root against the
    /// new viewport without an immediate full-framebuffer clear.
    resize_pending: bool,
}

/// Dropping the runtime shuts its task hub down (M04.4): tokens are
/// cancelled and producers blocked on the bounded completion queue are
/// released, so repeated create/drop cycles cannot strand worker
/// threads. This is cooperative only — running closures are never
/// forcibly terminated, and drop does not wait for them.
impl<A: Application> Drop for Runtime<A> {
    fn drop(&mut self) {
        self.hub.shutdown();
    }
}

/// Shared runtime inputs installed in each build context: invalidation slot, task
/// hub, app services and interaction snapshots.
struct BuildShared {
    pending: std::sync::Arc<std::sync::Mutex<PendingSlot>>,
    dirty: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<usize>>>,
    dirty_snapshot: std::sync::Arc<std::collections::HashSet<usize>>,
    hub: std::sync::Arc<TaskHub>,
    services: ServiceRegistry,
    /// Pointer snapshot for this build (Phase 07G).
    hovered: Option<ButtonId>,
    pressed: Option<ButtonId>,
    focused_button: Option<ButtonId>,
    hover_age: Duration,
    /// LayoutBuilder local constraints from the previous
    /// measure pass (Phase 07H.2).
    builder_constraints:
        std::sync::Arc<std::collections::HashMap<WidgetKey, crate::BoxConstraints>>,
    /// Detector incarnations from the last applied build (M05.3).
    previous_detectors: std::collections::HashMap<WidgetKey, u64>,
    /// Scroll metrics from the last render (M05.3 build snapshot).
    scroll_metrics: std::collections::HashMap<crate::ScrollId, crate::widgets::ScrollMetrics>,
    /// Host-reported system appearance for this build
    /// (M07.1 ThemeMode::System resolution input).
    system_dark: Option<bool>,
    /// Resolved application locale for this build
    /// (explicit > system > fallback; installed from
    /// `AppConfig` at runtime construction).
    locale: String,
    /// Scroll offsets snapshot for this build.
    scroll_offsets: std::collections::HashMap<crate::ScrollId, usize>,
    /// Painted button rects snapshot for this build
    /// (keyboard-opened Select anchoring, M07.5).
    painted_rects: std::sync::Arc<std::collections::HashMap<crate::ButtonId, (f32, f32, f32, f32)>>,
    /// Focused widget key snapshot for this build.
    focused: Option<WidgetKey>,
    /// Last inspector snapshot for build contexts (M09.2).
    inspector_snapshot: Option<std::sync::Arc<crate::widgets::InspectorSnapshot>>,
    /// Previous frame overflow reports for builds.
    overflow_reports: Vec<crate::OverflowReport>,
    /// Last runtime snapshot for build contexts (M09.4).
    runtime_snapshot: Option<std::sync::Arc<crate::widgets::RuntimeSnapshot>>,
    /// Previous frame's spatial outcome (KGA.4 preview).
    spatial_preview: Option<std::sync::Arc<crate::SpatialRenderOutcome>>,
}

fn build_with_store<A: Application>(
    application: &A,
    theme: &MaterialTheme,
    store: &mut StateStore,
    diagnostics: DiagnosticsInfo,
    shared: &BuildShared,
) -> Result<(View, BuildOutcome), StateError> {
    let mut ctx = BuildContext::new(store);
    ctx.set_theme(theme.clone());
    ctx.set_locale(shared.locale.clone());
    ctx.set_system_dark(shared.system_dark);
    ctx.set_pending_arc(shared.pending.clone());
    ctx.set_dirty_shared(shared.dirty.clone(), shared.dirty_snapshot.clone());
    ctx.set_task_hub(shared.hub.clone());
    ctx.set_services(shared.services.clone());
    ctx.set_diagnostics(diagnostics);
    ctx.set_spatial_preview(shared.spatial_preview.clone());
    ctx.set_scroll_offsets(shared.scroll_offsets.clone());
    ctx.set_painted_rects(shared.painted_rects.clone());
    ctx.set_focused_snapshot(shared.focused.clone());
    ctx.set_inspector_snapshot_cache(shared.inspector_snapshot.clone());
    ctx.set_overflow_reports(shared.overflow_reports.clone());
    ctx.set_runtime_snapshot_cache(shared.runtime_snapshot.clone());
    ctx.set_pointer_snapshot(
        shared.hovered,
        shared.pressed,
        shared.focused_button,
        shared.hover_age,
    );
    ctx.set_builder_constraints(shared.builder_constraints.clone());
    ctx.set_previous_detectors(shared.previous_detectors.clone());
    ctx.set_scroll_metrics_snapshot(shared.scroll_metrics.clone());
    let root = application.build_with_context(theme, &mut ctx);
    let outcome = ctx.finish(&root)?;
    Ok((root, outcome))
}

fn state_io(error: StateError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

/// Chord equality for shortcut/focused-key matching
/// (Phase 07G): exact modifiers, except Shift is ignored
/// when a command modifier is present and character
/// codes compare ASCII-case-insensitively then.
fn chord_matches(registered: KeyChord, pressed: KeyChord) -> bool {
    let codes_match = match (registered.code, pressed.code) {
        (KeyCode::Char(a), KeyCode::Char(b)) => {
            a == b || (pressed.modifiers.has_command_modifier() && a.eq_ignore_ascii_case(&b))
        }
        (a, b) => a == b,
    };
    codes_match
        && registered.modifiers.control == pressed.modifiers.control
        && registered.modifiers.alt == pressed.modifiers.alt
        && registered.modifiers.meta == pressed.modifiers.meta
        && registered.modifiers.alt_gr == pressed.modifiers.alt_gr
        && (registered.modifiers.shift == pressed.modifiers.shift
            || pressed.modifiers.has_command_modifier())
}

impl<A: Application> Runtime<A> {
    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    pub fn application(&self) -> &A {
        &self.application
    }

    pub fn application_mut(&mut self) -> &mut A {
        &mut self.application
    }

    /// Persistent frame retaining the font manager and cache across renders.
    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    /// Mutable frame access (e.g. attaching a native GPU
    /// surface from the platform host after window creation).
    pub fn frame_mut(&mut self) -> &mut Frame {
        &mut self.frame
    }

    /// Releases cached glyphs without unregistering fonts, for example on Android
    /// low memory notifications.
    pub fn clear_glyph_cache(&mut self) {
        self.frame.typography_mut().clear_cache();
        self.frame.release_gpu_caches();
    }

    /// Currently applied root view.
    pub fn root(&self) -> &View {
        &self.root
    }

    pub fn dimensions(&self) -> (usize, usize) {
        self.frame.dimensions()
    }

    /// Physical dimensions of the presented buffer.
    pub fn pixel_dimensions(&self) -> (usize, usize) {
        self.frame.pixel_dimensions()
    }

    pub fn pixels(&self) -> &[crate::Color] {
        self.frame.pixels()
    }

    /// Intrinsic root size measured with the same metrics used to paint.
    pub fn intrinsic_size(&self) -> Result<(usize, usize), FontManagerError> {
        self.frame.intrinsic_size(&self.root)
    }

    /// Renders the current root into the persistent frame. Success satisfies
    /// pending paint but not rebuild requests. Failure preserves pending work.
    fn ensure_active(&self, action: &str) -> io::Result<()> {
        match self.lifecycle {
            LifecycleState::Active => Ok(()),
            LifecycleState::Suspended => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("runtime suspended: cannot {action}"),
            )),
            LifecycleState::Terminated => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("runtime terminated: cannot {action}"),
            )),
        }
    }

    fn ensure_not_terminated(&self, action: &str) -> io::Result<()> {
        if self.lifecycle == LifecycleState::Terminated {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("runtime terminated: cannot {action}"),
            ));
        }
        Ok(())
    }

    pub fn render(&mut self) -> io::Result<()> {
        self.render_at(None)
    }

    /// Renders at a supplied instant or now. Only successful renders advance the
    /// scheduler.
    fn render_at(&mut self, at: Option<Instant>) -> io::Result<()> {
        self.render_revealing(at, None)
    }

    fn render_revealing(
        &mut self,
        at: Option<Instant>,
        target: Option<ButtonId>,
    ) -> io::Result<()> {
        self.ensure_active("render")?;
        let epoch = self.pending_epoch();
        self.sync_frame_layout_inputs();
        if let Some(mode) = self.application.vector_raster_mode() {
            self.frame.set_vector_raster_mode(mode);
        }
        self.frames_requested += 1;
        // If a surface resize happened since the last render, rebuild the
        // root against the new viewport before measuring. This avoids the
        // full framebuffer clear that caused the resize flicker: the root
        // view is preserved (not discarded), only its build_with_context is
        // re-invoked with the new ctx.viewport(), and the previous frame's
        // pixels are retained in the surface buffer until the new paint
        // overwrites them.
        if self.resize_pending {
            self.rebuild_root_forced().map_err(state_io)?;
        }
        self.frame
            .render_revealing(&self.root, target)
            .map_err(io::Error::other)?;
        self.sync_semantics_focus();
        self.frames_executed += 1;
        // A completed render reached presentation: native
        // present in finish_frame, or the CPU mirror ready.
        self.frames_presented += 1;
        let mut sample: history::FrameSample = self.frame.frame_stats().into();
        sample.build_ns = if self.built_since_render {
            self.last_build_duration.as_nanos() as u64
        } else {
            0
        };
        sample.event_ns = self.last_event_duration.as_nanos() as u64;
        self.built_since_render = false;
        self.frame_history.push(sample);
        if self.pending_now() == Invalidation::Paint {
            self.clear_pending(epoch);
        }
        self.scheduler.note_frame(at.unwrap_or_else(Instant::now));
        Ok(())
    }

    /// Rebuilds and renders the application root, consuming pending work on
    /// success.
    pub fn rebuild(&mut self) -> io::Result<()> {
        self.rebuild_after_viewport_change(false)
    }

    /// Executes spatial requests registered by the last
    /// commit on the backend (KGA.4 §26): the outcome
    /// becomes the preview snapshot for the next build.
    fn execute_pending_spatial(&mut self) {
        if self.pending_spatial.is_empty() {
            return;
        }
        let requests: Vec<crate::SpatialRenderRequest> = std::mem::take(&mut self.pending_spatial);
        for request in &requests {
            let outcome = self.frame.execute_spatial_request(request);
            self.spatial_preview = Some(std::sync::Arc::new(outcome));
        }
        // The preview lands in the NEXT build's snapshot:
        // schedule one rebuild so it is consumed (builders
        // guard re-registration by parameter hash).
        self.merge_pending(Invalidation::Rebuild);
    }

    /// Optionally reveals the active editor inside its scroll containers before
    /// presenting a smaller viewport.
    pub fn rebuild_after_viewport_change(&mut self, reveal_editor: bool) -> io::Result<()> {
        self.ensure_active("rebuild")?;
        let epoch = self.pending_epoch();
        self.rebuild_root_forced().map_err(state_io)?;
        self.execute_pending_spatial();
        let target = reveal_editor.then(|| self.active_editor_button()).flatten();
        self.render_revealing(None, target)?;
        self.clear_pending(epoch);
        Ok(())
    }

    fn active_editor_button(&self) -> Option<ButtonId> {
        if !self.has_active_text_editor() {
            return None;
        }
        let key = self.focus.focused()?;
        self.focus
            .destinations()
            .iter()
            .find(|destination| &destination.key == key)?
            .button_id
    }

    /// Rebuilds for a keyboard viewport change and animates editor scrolling. The
    /// host reports dismissal to restore previous offsets.
    pub fn rebuild_for_keyboard(&mut self, open: bool, now: Instant) -> io::Result<()> {
        self.ensure_active("update the keyboard area")?;
        // Phase 07C: builds during this rebuild already see
        // the keyboard state in their viewport snapshot. On
        // resized hosts the frame has already shrunk, so the
        // occlusion height stays 0 (see ViewportInfo docs).
        self.keyboard_visible = open;
        if !open {
            self.keyboard_height = 0.0;
        }
        let epoch = self.pending_epoch();
        self.rebuild_root_forced().map_err(state_io)?;
        self.finish_keyboard_reveal(open, now)?;
        self.render_at(Some(now))?;
        self.clear_pending(epoch);
        Ok(())
    }

    /// Editor-reveal tail shared by `rebuild_for_keyboard`
    /// and `resize_surface_for_keyboard` (KCP.01G): after a
    /// rebuild, begin scrolling the active editor into view
    /// when the keyboard opens, or restore prior offsets
    /// when it closes.
    pub(super) fn finish_keyboard_reveal(&mut self, open: bool, now: Instant) -> io::Result<()> {
        if open {
            self.keyboard_scroll.begin_reveal();
            if let Some(target) = self.active_editor_button() {
                let offsets = self
                    .frame
                    .scroll_offsets_to_reveal(&self.root, target)
                    .map_err(io::Error::other)?;
                for (id, offset) in offsets {
                    self.keyboard_scroll
                        .reveal(id, self.frame.scroll_offset(id), offset, now);
                }
            }
        } else {
            self.keyboard_scroll
                .restore(|id| self.frame.scroll_offset(id), now);
        }
        Ok(())
    }

    /// Current lifecycle state.
    pub fn lifecycle_state(&self) -> LifecycleState {
        self.lifecycle
    }

    /// True only while active.
    pub fn is_active(&self) -> bool {
        self.lifecycle == LifecycleState::Active
    }

    /// Suspends the application and cancels the active press. Preserves
    /// application, root, frame, fonts, typography cache and pending
    /// invalidations. GPU caches are released and recreated lazily on resume.
    /// Idempotent unless terminated.
    pub fn pause(&mut self) -> io::Result<()> {
        match self.lifecycle {
            LifecycleState::Active => {
                self.lifecycle = LifecycleState::Suspended;
                self.scheduler.suspend();
                self.frame.pointer_cancel();
                self.capture_session = None;
                self.cancel_all_sequences();
                self.application.on_pause();
                // Adaptive resource relief (06F): release
                // GPU caches while backgrounded; they are
                // recreated lazily on resume. Application
                // state, root view, typography and pending
                // invalidations are preserved.
                self.frame.release_gpu_caches();
                Ok(())
            }
            LifecycleState::Suspended => Ok(()),
            LifecycleState::Terminated => {
                self.ensure_not_terminated("suspend")?;
                unreachable!("ensure_not_terminated rejects Terminated")
            }
        }
    }

    /// Resumes after suspension, keeping the same resources
    /// and pending invalidations (applying them is `flush`'s
    /// work). Idempotent while active; error if terminated.
    pub fn resume(&mut self) -> io::Result<()> {
        match self.lifecycle {
            LifecycleState::Suspended => {
                self.lifecycle = LifecycleState::Active;
                self.application.on_resume();
                Ok(())
            }
            LifecycleState::Active => Ok(()),
            LifecycleState::Terminated => {
                self.ensure_not_terminated("resume")?;
                unreachable!("ensure_not_terminated rejects Terminated")
            }
        }
    }

    /// Terminates the application: final state, no further
    /// renders or interaction. Resources stay owned by the
    /// runtime until its `Drop`. Idempotent.
    pub fn terminate(&mut self) -> io::Result<()> {
        match self.lifecycle {
            LifecycleState::Active | LifecycleState::Suspended => {
                self.lifecycle = LifecycleState::Terminated;
                // RT-07: termination cancels every live task
                // token and stops the hub accepting new work.
                self.hub.shutdown();
                self.frame.pointer_cancel();
                self.capture_session = None;
                self.focus.clear_focus();
                self.application.on_terminate();
                Ok(())
            }
            LifecycleState::Terminated => Ok(()),
        }
    }

    /// Invalidation pending the next flush.
    pub fn pending_invalidation(&self) -> Invalidation {
        self.pending_now()
    }

    fn pending_now(&self) -> Invalidation {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .rank()
    }

    fn pending_epoch(&self) -> u64 {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .epoch()
    }

    fn merge_pending(&self, invalidation: Invalidation) {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .merge(invalidation);
    }

    /// Clears only if no merge happened since `epoch` was
    /// captured (RT-01): invalidations raised during the
    /// build/render this clear follows survive to the next
    /// flush instead of being erased.
    /// Advances the single runtime clock (GST-06 contract): the
    /// monotonic maximum of every instant observed through
    /// dispatch, tick and flush. Hover age, tooltip waits and
    /// build snapshots all read this one clock; host event
    /// timestamps (`time_us`) feed gesture deadlines through the
    /// separate ADR-016 anchor and are never compared against it.
    pub(super) fn advance_runtime_clock(&mut self, now: Instant) {
        if now > self.now_hint {
            self.now_hint = now;
        }
    }

    fn clear_pending(&self, epoch: u64) {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear_if_epoch(epoch);
    }

    /// Task hub for background work (Phase 07E).
    pub fn tasks(&self) -> std::sync::Arc<crate::runtime::async_task::TaskHub> {
        self.hub.clone()
    }

    /// Installs the host wake callback (invoked from worker
    /// threads when a task completes; see `TaskHub`).
    pub fn set_wake_callback(&self, callback: impl Fn() + Send + Sync + 'static) {
        let wake: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(callback);
        self.hub.set_wake_callback({
            let wake = wake.clone();
            move || wake()
        });
        *self
            .host_wake_slot
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(wake);
        self.install_scroll_wake();
    }

    /// Registers (or replaces) an app-scoped service.
    pub fn provide_service<T: Send + Sync + 'static>(&self, service: std::sync::Arc<T>) {
        self.services.provide(service);
    }

    /// Resolves an app-scoped service by type.
    pub fn service<T: Send + Sync + 'static>(&self) -> Option<std::sync::Arc<T>> {
        self.services.get()
    }

    /// Drains completed background tasks into signals and
    /// handles (Phase 07E). Called at tick/flush/dispatch
    /// boundaries on the UI thread; returns delivered count.
    pub fn drain_async(&mut self) -> usize {
        // RT-18: after termination nothing is delivered (the
        // hub is shut down; completions stay queued/dropped).
        if self.lifecycle != LifecycleState::Active {
            return 0;
        }
        let delivered = self.hub.deliver_all();
        if delivered > 0 {
            // Delivery itself is a state change (signals
            // bound to results may have no notifier of
            // their own, e.g. standalone handles).
            self.merge_pending(Invalidation::Rebuild);
        }
        delivered
    }

    /// Requests a root rebuild and render at the next flush. Multiple requests
    /// coalesce into a single rebuild and render.
    pub fn invalidate(&mut self) {
        self.merge_pending(Invalidation::Rebuild);
    }

    /// Replaces the root theme and schedules a rebuild, so
    /// every themed property (and the layout values derived
    /// from tokens) is re-resolved on the next frame.
    pub fn set_theme(&mut self, theme: MaterialTheme) {
        self.config.theme = theme;
        self.config.theme_explicit = true;
        self.invalidate();
    }

    /// Switches the appearance mode at runtime (M07.1):
    /// clears any explicit theme and re-resolves against
    /// the last host-reported system appearance.
    pub fn set_theme_mode(&mut self, mode: ThemeMode) {
        self.config.theme_mode = mode;
        self.config.theme_explicit = false;
        self.config.theme = self.config.effective_theme(self.system_dark);
        self.invalidate();
    }

    /// Host-reported system appearance (Android uiMode via
    /// the JNI bridge; Linux via the documented
    /// `KAIRUX_SYSTEM_THEME` env contract): stored, and when
    /// the mode is `System` (and no explicit theme was
    /// installed) the effective theme re-resolves and a
    /// rebuild is scheduled; explicit `Light`/`Dark` modes
    /// are never overridden.
    pub fn set_system_appearance(&mut self, dark: bool) {
        self.system_dark = Some(dark);
        if self.config.theme_mode() == ThemeMode::System && !self.config.theme_is_explicit() {
            let resolved = self.config.effective_theme(Some(dark));
            if resolved.colors.surface != self.config.theme().colors.surface
                || resolved.colors.primary != self.config.theme().colors.primary
            {
                self.config.theme = resolved;
                self.invalidate();
            }
        }
    }

    /// Last host-reported system appearance, if any.
    pub fn system_dark(&self) -> Option<bool> {
        self.system_dark
    }

    /// Installs host-reported window insets (Phase 07C,
    /// logical px). Stored for the next builds' viewport
    /// snapshots; hosts resizing the frame call this before
    /// rebuilding (the Android host does). Does not schedule
    /// a rebuild by itself.
    pub fn set_window_insets(&mut self, insets: crate::widgets::WindowInsets) {
        let clean = |value: f32| {
            if value.is_finite() && value > 0.0 {
                value
            } else {
                0.0
            }
        };
        self.window_insets = crate::widgets::WindowInsets {
            top: clean(insets.top),
            left: clean(insets.left),
            bottom: clean(insets.bottom),
            right: clean(insets.right),
        };
    }

    /// Installs the window-inset area the host frame
    /// already excludes from the drawable area (Phase
    /// 07H.2), so `SafeArea` only pads for the unconsumed
    /// remainder. `None` semantics (never calling this)
    /// assume the host consumed all reported insets —
    /// correct for content-rect hosts like Android. A
    /// full-bleed host (frame under the system bars)
    /// passes `WindowInsets::ZERO` to let `SafeArea`
    /// apply the insets itself. Does not schedule a
    /// rebuild by itself.
    pub fn set_consumed_insets(&mut self, insets: crate::widgets::WindowInsets) {
        let clean = |value: f32| {
            if value.is_finite() && value > 0.0 {
                value
            } else {
                0.0
            }
        };
        self.consumed_insets = Some(crate::widgets::WindowInsets {
            top: clean(insets.top),
            left: clean(insets.left),
            bottom: clean(insets.bottom),
            right: clean(insets.right),
        });
    }

    /// Consumed insets in effect: the installed value, or
    /// all window insets when none was installed.
    pub fn consumed_insets(&self) -> crate::widgets::WindowInsets {
        self.consumed_insets.unwrap_or(self.window_insets)
    }

    /// Installs the layout debug inspector configuration
    /// (Phase 07H.2) for subsequent renders. In release
    /// builds it is stored but never acted on. Builds
    /// may instead claim one per build through
    /// `BuildContext::set_layout_debug_config`.
    pub fn set_layout_debug_config(&mut self, config: crate::LayoutDebugConfig) {
        self.layout_debug_config = config;
        self.frame.set_layout_debug(config);
    }

    /// Layout debug inspector configuration in effect.
    pub fn layout_debug_config(&self) -> crate::LayoutDebugConfig {
        self.layout_debug_config
    }

    /// Overflow reports from the last render (Phase
    /// 07H.2; debug builds with the overflow inspector
    /// on, empty otherwise).
    pub fn overflow_reports(&self) -> &[crate::OverflowReport] {
        self.frame.overflow_reports()
    }

    /// Unconsumed insets handed to `SafeArea` measurement:
    /// window insets minus consumed area, plus overlay
    /// keyboard occlusion at the bottom. Resized hosts
    /// report zero occlusion, so the keyboard shrink is
    /// never applied twice.
    fn effective_safe_insets(&self) -> crate::widgets::WindowInsets {
        let consumed = self.consumed_insets.unwrap_or(self.window_insets);
        let mut safe = self.window_insets.saturating_sub(consumed);
        if self.keyboard_height.is_finite() && self.keyboard_height > 0.0 {
            safe.bottom += self.keyboard_height;
        }
        safe
    }

    /// Pushes the current safe insets + debug config
    /// into the frame (before renders and measure passes).
    fn sync_frame_layout_inputs(&mut self) {
        self.frame.set_safe_insets(self.effective_safe_insets());
        self.frame.set_layout_debug(self.layout_debug_config);
    }

    /// Reports overlay-keyboard occlusion in logical px
    /// (Phase 07C) for hosts that do not resize the window
    /// for the keyboard. A positive height also marks the
    /// keyboard visible; zero clears the occlusion.
    pub fn set_keyboard_occlusion(&mut self, height: f32) {
        self.keyboard_height = if height.is_finite() && height > 0.0 {
            height
        } else {
            0.0
        };
        self.keyboard_visible = self.keyboard_height != 0.0;
    }

    /// Current viewport snapshot (Phase 07C) from the live
    /// frame size plus installed insets/keyboard metrics.
    /// Builds normally read it through `BuildContext::viewport()`.
    pub fn viewport(&self) -> crate::widgets::ViewportInfo {
        let (logical_width, logical_height) = self.frame.dimensions();
        let mut viewport = crate::widgets::ViewportInfo::from_frame(
            logical_width as f32,
            logical_height as f32,
            self.frame.density(),
            self.window_insets,
            self.keyboard_visible || self.keyboard_height > 0.0,
            self.keyboard_height,
        );
        viewport.reduced_motion = self.reduced_motion();
        viewport.text_scale = self.text_scale();
        viewport
    }

    /// Enables runtime-inspection caching for builds
    /// (M09.4): while enabled, each commit converts a
    /// fresh snapshot for `BuildContext::runtime_snapshot`.
    /// Direct `runtime_snapshot()` calls always convert
    /// on demand regardless of this flag.
    pub fn set_runtime_inspection_enabled(&mut self, enabled: bool) {
        self.runtime_inspection_enabled = enabled;
        self.refresh_runtime_snapshot();
    }

    /// On-demand runtime/memory accounting snapshot
    /// (M09.4): converted from live registries on each
    /// call; never retains payloads or raw keys.
    pub fn runtime_snapshot(&self) -> crate::widgets::RuntimeSnapshot {
        self.build_runtime_snapshot()
    }

    fn refresh_runtime_snapshot(&mut self) {
        if self.runtime_inspection_enabled {
            self.last_runtime_snapshot = Some(std::sync::Arc::new(self.build_runtime_snapshot()));
        } else {
            self.last_runtime_snapshot = None;
        }
    }

    fn build_runtime_snapshot(&self) -> crate::widgets::RuntimeSnapshot {
        use crate::widgets::{RegionCount, RuntimeSnapshot, ScopeCount};
        let raw_scopes = self.store.scope_entry_counts();
        let scopes_truncated =
            raw_scopes.len() > crate::widgets::inspector::RUNTIME_SNAPSHOT_SCOPE_CAP;
        let scopes: Vec<ScopeCount> = raw_scopes
            .iter()
            .take(crate::widgets::inspector::RUNTIME_SNAPSHOT_SCOPE_CAP)
            .enumerate()
            .map(|(index, (_, entries))| ScopeCount {
                scope_id: index as u32,
                entries: *entries,
            })
            .collect();
        let mut region_keys: Vec<WidgetKey> = self.retained_regions.keys().cloned().collect();
        region_keys.sort_by(|a, b| {
            a.scope()
                .cmp(b.scope())
                .then_with(|| a.name().cmp(b.name()))
        });
        let retained_regions: Vec<RegionCount> = region_keys
            .iter()
            .enumerate()
            .map(|(index, key)| {
                let region = &self.retained_regions[key];
                RegionCount {
                    region_id: index as u32,
                    claimed: region.claimed.len(),
                    callbacks: region.callback_sites.len(),
                    animations: region.animation_keys.len(),
                }
            })
            .collect();
        let preserved_route_entries = self
            .route_retention_suffixes
            .iter()
            .filter_map(|suffix| {
                suffix
                    .strip_prefix("#route/")
                    .and_then(|rest| rest.strip_suffix('/'))
                    .and_then(|id| id.parse::<u64>().ok())
            })
            .collect::<std::collections::HashSet<u64>>()
            .len();
        let stats = self.frame.frame_stats();
        let glyph = self.frame.typography().cache_stats();
        let (phys_w, phys_h) = self.frame.pixel_dimensions();
        let tasks = self.hub.task_counts();
        RuntimeSnapshot {
            state_entries: self.store.len(),
            scopes,
            scopes_truncated,
            root_claimed_entries: self.root_claimed.len(),
            retained_regions,
            subscriptions_total: self.signal_subscriptions.len(),
            subscriptions_regional: self
                .signal_subscriptions
                .iter()
                .filter(|subscription| subscription.owner.is_some())
                .count(),
            animations_total: self.animation_registry.len(),
            animations_active: self
                .animation_registry
                .values()
                .filter(|controller| controller.is_active())
                .count(),
            scheduler_animation_active: self.scheduler.animation_active(),
            scroll_controllers: self.scroll_controllers.len(),
            scroll_activities_active: self.scroll_activities.len(),
            gesture_detectors: self.detectors.len(),
            gesture_bindings: self.gesture_bindings.len(),
            pointer_contacts: self.sequences.len(),
            focus_destinations: self.focus.destinations().len(),
            focused_present: self.focus.focused().is_some(),
            tasks_submitted: tasks.submitted,
            tasks_delivered: tasks.delivered,
            tasks_running: tasks.running,
            tasks_queued: tasks.queued_jobs,
            tasks_pending_delivery: tasks.pending_deliveries,
            preserved_route_entries,
            gc_reclaimed_total: self.store.gc_reclaimed_total(),
            glyph_cache_bytes: glyph.used_bytes,
            framebuffer_bytes_estimate: phys_w.saturating_mul(phys_h).saturating_mul(3),
            retained_commands_bytes_estimate: stats.retained_bytes,
            display_list_capacity_bytes: stats.display_list_bytes,
            intermediate_bytes: stats.intermediate_bytes,
            gpu_memory_bytes: stats.gpu_memory_bytes,
            gpu_memory_peak_bytes: self.frame.gpu_info().memory_peak_bytes,
        }
    }

    /// Enables inspector capture for subsequent frames
    /// (M09.2; capture runs in debug builds only).
    pub fn set_inspector_enabled(&mut self, enabled: bool) {
        self.frame.set_inspector_enabled(enabled);
        if !enabled {
            self.last_inspector_snapshot = None;
        }
    }

    /// Sets the inspector node limit for future captures.
    pub fn set_inspector_node_limit(&mut self, limit: usize) {
        self.frame.set_inspector_limit(limit);
    }

    /// Latest converted inspector snapshot, if capture
    /// ran on an applied frame (M09.2). Converts on
    /// demand from the frame's raw capture so it always
    /// reflects the most recently composed frame.
    pub fn inspector_snapshot(&self) -> Option<std::sync::Arc<crate::widgets::InspectorSnapshot>> {
        if !self.frame.inspector_enabled() {
            return None;
        }
        let raw = self.frame.inspector_raw()?.clone();
        let mut retained_keys: Vec<WidgetKey> = self.retained_regions.keys().cloned().collect();
        retained_keys.sort_by(|a, b| {
            a.scope()
                .cmp(b.scope())
                .then_with(|| a.name().cmp(b.name()))
        });
        let focus_infos: Vec<crate::widgets::inspector::InspectorFocusInfo<'_>> = self
            .focus
            .destinations()
            .iter()
            .map(|d| crate::widgets::inspector::InspectorFocusInfo {
                key: &d.key,
                button_id: d.button_id,
                overlay_depth: d.overlay_depth,
            })
            .collect();
        let hit_rects = self.frame.button_rects_snapshot();
        Some(std::sync::Arc::new(
            crate::widgets::inspector::convert_inspector_snapshot(
                raw,
                self.frame.density(),
                &focus_infos,
                self.focus.focused(),
                &hit_rects,
                &retained_keys,
            ),
        ))
    }

    /// Rebuilds the public inspector snapshot from the
    /// frame's raw capture joined with focus, hit-test
    /// and retained-boundary registries (M09.2).
    pub(crate) fn refresh_inspector_snapshot(&mut self) {
        if !self.frame.inspector_enabled() {
            self.last_inspector_snapshot = None;
            return;
        }
        let Some(raw) = self.frame.inspector_raw().cloned() else {
            return;
        };
        let mut retained_keys: Vec<WidgetKey> = self.retained_regions.keys().cloned().collect();
        retained_keys.sort_by(|a, b| {
            a.scope()
                .cmp(b.scope())
                .then_with(|| a.name().cmp(b.name()))
        });
        let focus_infos: Vec<crate::widgets::inspector::InspectorFocusInfo<'_>> = self
            .focus
            .destinations()
            .iter()
            .map(|d| crate::widgets::inspector::InspectorFocusInfo {
                key: &d.key,
                button_id: d.button_id,
                overlay_depth: d.overlay_depth,
            })
            .collect();
        let hit_rects = self.frame.button_rects_snapshot();
        let focused = self.focus.focused().cloned();
        self.last_inspector_snapshot = Some(std::sync::Arc::new(
            crate::widgets::inspector::convert_inspector_snapshot(
                raw,
                self.frame.density(),
                &focus_infos,
                focused.as_ref(),
                &hit_rects,
                &retained_keys,
            ),
        ));
    }

    /// Reduced motion currently in effect (Phase 07G):
    /// host override when set, else the theme tokens.
    pub fn reduced_motion(&self) -> bool {
        self.reduced_motion_override
            .unwrap_or(self.config.theme().tokens.motion.reduced_motion)
    }

    /// Installs the host-reported reduced-motion preference
    /// (Phase 07G; read-only device queries on hosts, never
    /// a settings write) and schedules a rebuild so motion
    /// tokens re-resolve.
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        if self.reduced_motion_override != Some(reduced) {
            self.reduced_motion_override = Some(reduced);
            self.invalidate();
        }
    }

    /// User text scale in effect (1.0 when never reported).
    pub fn text_scale(&self) -> f32 {
        self.frame.text_scale()
    }

    /// Installs the host-reported text scale and schedules a
    /// rebuild so builders can adapt to it. It multiplies any
    /// `MaterialTheme::with_font_scale` chosen by the app. See
    /// `Frame::set_text_scale` for the accepted range.
    pub fn set_text_scale(&mut self, scale: f32) {
        if self.frame.set_text_scale(scale) {
            self.invalidate();
        }
    }

    /// Current hover target button (Phase 07G), if any.
    pub fn hovered_button(&self) -> Option<ButtonId> {
        self.hovered_button
    }

    /// System cursor for the current pointer state
    /// (Phase 07G): the pressed control wins (Grab grows
    /// into Grabbing), then the hovered control's
    /// registered cursor, then Pointer over any enabled
    /// button, else Default. Hosts apply it natively.
    pub fn current_cursor(&self) -> CursorKind {
        let registered = |id: ButtonId| {
            self.cursors
                .iter()
                .rev()
                .find(|(existing, _, _)| *existing == id)
                .map(|(_, kind, _)| *kind)
        };
        if let Some(pressed) = self.frame.pressed_button()
            && let Some(kind) = registered(pressed)
        {
            return if kind == CursorKind::Grab {
                CursorKind::Grabbing
            } else {
                kind
            };
        }
        if let Some(hovered) = self.hovered_button {
            if let Some(kind) = registered(hovered) {
                return kind;
            }
            return CursorKind::Pointer;
        }
        CursorKind::Default
    }

    /// Requests a repaint without rebuilding.
    pub fn request_redraw(&mut self) {
        self.merge_pending(Invalidation::Paint);
    }

    /// Updates text in place without calling `Application::build` and preserves
    /// the patch across event-driven compositions.
    pub fn patch_live_text(&mut self, before: &str, after: &str) -> bool {
        if self.root.count_live_text(before) != 1 || self.root.count_live_text(after) != 0 {
            return false;
        }
        self.root.replace_live_text(before, after);
        if let Some((_, value)) = self.live_text.iter_mut().find(|(_, value)| value == before) {
            *value = after.to_owned();
        } else {
            self.live_text.push((before.to_owned(), after.to_owned()));
        }
        self.request_redraw();
        true
    }

    /// Replaces one declared region while retaining the application and runtime.
    pub fn patch_live_layout(&mut self, name: &str, source: &str) -> Result<(), String> {
        let layout = crate::live_layout::LiveLayout::parse(source)?;
        let region = self
            .root
            .find_live_region(name)
            .ok_or_else(|| format!("region {name} is missing from the active view"))?;
        let replacement = layout
            .build(self.config.theme(), |key| self.application.live_value(key))
            .live_region(name);
        StateStore::validate_live_patch(region, &replacement).map_err(|e| e.to_string())?;
        *region = replacement;
        self.frame.pointer_cancel();
        self.capture_session = None;
        self.live_layouts.insert(name.to_owned(), layout);
        // The patch replaces a subtree outside any build: retained
        // boundary paths may have shifted (M04.3 planner safety).
        let (paths, _) = self.root.retained_paths();
        self.retained_paths = paths;
        self.request_redraw();
        Ok(())
    }

    /// Pointer snapshot installed into the next build
    /// context (Phase 07G): hover/press targets, the
    /// focused destination's button, and hover age
    /// against the last known clock.
    fn pointer_snapshot_with(
        &self,
        focus: &focus::FocusManager,
    ) -> (
        Option<ButtonId>,
        Option<ButtonId>,
        Option<ButtonId>,
        Duration,
    ) {
        let focused_button = focus.focused().and_then(|key| {
            focus
                .destinations()
                .iter()
                .find(|d| &d.key == key)
                .and_then(|d| d.button_id)
        });
        let hover_age = self
            .hover_since
            .map(|since| self.now_hint.saturating_duration_since(since))
            .unwrap_or(Duration::ZERO);
        (
            self.hovered_button,
            self.frame.pressed_button(),
            focused_button,
            hover_age,
        )
    }

    /// Rebuilds the root applying the state context. If the
    /// build records an error, the previous root and bindings
    /// are kept and no state is released (GC only after an
    /// applied build). This is the forced root path: the
    /// planner in `regional.rs` only intercepts `rebuild_root`.
    /// Wraps `root` with each registered overlay in
    /// registration order (M07.4): later entries stack
    /// above earlier ones, each with its own barrier id.
    fn compose_registered_overlays(
        root: View,
        overlays: Vec<crate::widgets::RegisteredOverlay>,
        diagnostics: &crate::widgets::DiagnosticsInfo,
    ) -> View {
        let mut viewport = crate::widgets::ViewportInfo::from_frame(
            diagnostics.logical_width as f32,
            diagnostics.logical_height as f32,
            diagnostics.density,
            crate::widgets::WindowInsets {
                top: diagnostics.inset_top,
                left: diagnostics.inset_left,
                bottom: diagnostics.inset_bottom,
                right: diagnostics.inset_right,
            },
            diagnostics.keyboard_visible,
            diagnostics.keyboard_height,
        );
        viewport.reduced_motion = diagnostics.reduced_motion;
        viewport.text_scale = diagnostics.effective_text_scale();
        let mut composed = root;
        for entry in overlays {
            composed = crate::widgets::overlay_host(
                composed,
                &viewport,
                vec![entry.view],
                entry.barrier_id,
            );
        }
        composed
    }

    fn rebuild_root_forced(&mut self) -> Result<(), StateError> {
        // Any forced rebuild settles a pending surface resize: the
        // new root is built against the updated viewport metrics, so
        // the next render must not rebuild a second time.
        self.resize_pending = false;
        // A hovered control removed by the last applied
        // build is no longer hovered (Phase 07G): drop the
        // stale target before snapshotting. Hit areas
        // refresh on the next render, so this settles.
        if let Some(hovered) = self.hovered_button
            && !self.frame.has_button(hovered)
        {
            self.hovered_button = None;
            self.hover_since = None;
            self.hover_tooltip_announced = None;
        }
        // RT-17: multi-pass rebuilds are staged. Passes build
        // into local state (root, registries, focus shadow,
        // builder constraints); nothing is committed to `self`
        // until a pass completes without triggering another,
        // so a failing later pass leaves the previously
        // applied root and registries untouched. Journal new
        // entries and defer reclamation until the final pass.
        //
        // The diagnostics snapshot is taken before the store
        // is taken out, so `retained_states` reports the real
        // retained count instead of the emptied store (RT-17).
        let diagnostics = self.diagnostics_snapshot();
        let scroll_offsets = self.frame.scroll_offsets_snapshot();
        let painted_rects = std::sync::Arc::new(self.frame.button_rects_snapshot());
        let dirty_snapshot: std::sync::Arc<std::collections::HashSet<usize>> =
            std::sync::Arc::new(std::mem::take(
                &mut *self
                    .dirty_signals
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            ));
        let mut store = std::mem::take(&mut self.store);
        let mut inserted = Vec::new();
        let mut staged_focus = self.focus.clone();
        let mut staged_constraints = self.builder_constraints.clone();
        let mut staged_unconverged_warned = self.builder_unconverged_warned;
        let mut staged_root: Option<View> = None;
        let mut staged_outcome: Option<BuildOutcome> = None;
        let mut builder_corrections = 0u8;
        // At most three passes to settle released focus and changes to local
        // LayoutBuilder constraints after measurement.
        for _pass in 0..3 {
            let focused = staged_focus.focused().cloned();
            let build_started = Instant::now();
            let (hovered, pressed, focused_button, hover_age) =
                self.pointer_snapshot_with(&staged_focus);
            let built = build_with_store(
                &self.application,
                self.config.theme(),
                &mut store,
                diagnostics.clone(),
                &BuildShared {
                    pending: self.pending.clone(),
                    dirty: self.dirty_signals.clone(),
                    dirty_snapshot: dirty_snapshot.clone(),
                    hub: self.hub.clone(),
                    services: self.services.clone(),
                    hovered,
                    pressed,
                    focused_button,
                    hover_age,
                    builder_constraints: staged_constraints.clone(),
                    previous_detectors: self
                        .detectors
                        .iter()
                        .map(|(key, registration)| (key.clone(), registration.incarnation))
                        .collect(),
                    scroll_metrics: self.scroll_metrics_map(),
                    system_dark: self.system_dark,
                    locale: self.config.resolved_locale(None),
                    scroll_offsets: scroll_offsets.clone(),
                    painted_rects: painted_rects.clone(),
                    focused,
                    inspector_snapshot: self.last_inspector_snapshot.clone(),
                    overflow_reports: self.frame.overflow_reports().to_vec(),
                    runtime_snapshot: self.last_runtime_snapshot.clone(),
                    spatial_preview: self.spatial_preview.clone(),
                },
            );
            self.last_build_duration = build_started.elapsed();
            self.root_build_executions += 1;
            self.built_since_render = true;
            let patched = built.and_then(|(mut root, mut outcome)| {
                inserted.append(&mut outcome.inserted);
                let mut stats = history::ReconStats::default();
                let previous = staged_root.as_ref().unwrap_or(&self.root);
                history::reconcile(previous, &root, &mut stats);
                self.recon_last = stats;
                for (name, layout) in &self.live_layouts {
                    if let Some(region) = root.find_live_region(name) {
                        let replacement = layout
                            .build(self.config.theme(), |key| self.application.live_value(key))
                            .live_region(name);
                        StateStore::validate_live_patch(region, &replacement)?;
                        *region = replacement;
                    }
                }
                Ok((root, outcome))
            });
            let (mut root, outcome) = match patched {
                Ok(pair) => pair,
                Err(error) => {
                    store.rollback_insertions(inserted);
                    self.dirty_signals
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .extend(dirty_snapshot.iter().copied());
                    self.store = store;
                    return Err(error);
                }
            };
            for (before, after) in &self.live_text {
                root.replace_live_text(before, after);
            }
            let focus_released = staged_focus.apply_registry(outcome.destinations.clone());
            // LayoutBuilder pass (Phase 07H.2/M03, RT-12/13):
            // measure the staged tree; while allotments keep
            // changing, rebuild with them (at most 2
            // corrections, then warn once and render with the
            // last measured set). Measure errors keep the
            // previous constraints (warned once) instead of
            // silently storing an empty map. Builders that
            // disappeared prune their stale constraints.
            let mut builder_continue = false;
            if outcome.layout_builders.is_empty() {
                if !staged_constraints.is_empty() {
                    staged_constraints = std::sync::Arc::new(std::collections::HashMap::new());
                }
                staged_unconverged_warned = false;
            } else {
                self.sync_frame_layout_inputs();
                match self.frame.measure_layout_builders(&root) {
                    Ok(measured) => {
                        if measured != *staged_constraints {
                            if builder_corrections < 2 {
                                builder_corrections += 1;
                                staged_constraints = std::sync::Arc::new(measured);
                                builder_continue = true;
                            } else if !staged_unconverged_warned {
                                staged_unconverged_warned = true;
                                #[cfg(debug_assertions)]
                                eprintln!(
                                    "[kairux layout] LayoutBuilder constraints did not converge after 2 corrections; rendering with the last measured allotments"
                                );
                            }
                        } else {
                            staged_unconverged_warned = false;
                        }
                    }
                    Err(error) => {
                        if !staged_unconverged_warned {
                            staged_unconverged_warned = true;
                            eprintln!(
                                "[kairux layout] LayoutBuilder measure failed ({error}); keeping previous constraints"
                            );
                        }
                    }
                }
            }
            staged_root = Some(root);
            staged_outcome = Some(outcome);
            if builder_continue {
                continue;
            }
            if !focus_released {
                break;
            }
        }
        // Commit the last staged pass atomically.
        let (root, mut outcome) = (
            staged_root.expect("rebuild loop runs at least one pass"),
            staged_outcome.expect("rebuild loop runs at least one pass"),
        );
        // Root overlay composition (M07.4): widgets that
        // registered anchored panels (Select) float over
        // the full frame here, after LayoutBuilder passes
        // settled on the un-composed root. Empty in nearly
        // every build, so the common path pays one branch.
        self.has_registered_overlays = !outcome.overlays.is_empty();
        let root = if outcome.overlays.is_empty() {
            root
        } else {
            let overlays = std::mem::take(&mut outcome.overlays);
            Self::compose_registered_overlays(root, overlays, &diagnostics)
        };
        self.root = root;
        // Retained-boundary bookkeeping for the planner (M04.3), computed
        // before outcome fields move into the runtime registries.
        self.last_interaction_warnings = outcome.interaction_warnings;
        let virtualized_items_constructed: usize = outcome
            .windows
            .values()
            .map(|window| window.end.saturating_sub(window.first))
            .sum();
        let detector_map: std::collections::HashMap<WidgetKey, DetectorRegistration> = outcome
            .detectors
            .iter()
            .map(|registration| (registration.key.clone(), registration.clone()))
            .collect();
        let retained_regions = regions_from_outcome(&outcome);
        let dependency_owners = dependency_owners_from(&outcome);
        let root_claimed = outcome
            .claimed_by_owner
            .get(&None)
            .cloned()
            .unwrap_or_default();
        let has_layout_builders = !outcome.layout_builders.is_empty();
        let (retained_paths, _) = self.root.retained_paths();
        let retention_suffixes = outcome.retention_scope_suffixes.clone();
        let inspector_enabled = outcome.inspector_enabled;
        let runtime_inspection_enabled = outcome.runtime_inspection_enabled;
        self.pending_spatial = std::mem::take(&mut outcome.spatial_requests);
        let focus_requests = outcome.focus_requests.clone();
        store.retain_present(&outcome.retained, &retention_suffixes);
        store.commit_events(outcome.events);
        for (scroll_id, delta) in &outcome.scroll_adjustments {
            let current = self.frame.scroll_state(*scroll_id).position;
            self.frame
                .set_scroll_position(*scroll_id, (current.0 + delta.0, current.1 + delta.1));
        }
        self.retained_regions = retained_regions;
        self.retained_paths = retained_paths;
        self.dependency_owners = dependency_owners;
        self.root_claimed = root_claimed;
        self.has_layout_builders = has_layout_builders;
        self.bindings = outcome.bindings;
        self.pointer_bindings = outcome.pointer_bindings;
        self.back_bindings = outcome.back_bindings;
        self.signal_subscriptions = outcome.signal_subscriptions;
        self.animation_registry = outcome
            .animation_handles
            .into_iter()
            .map(|(key, controller, _)| (key, controller))
            .collect();
        self.key_bindings = outcome.key_bindings;
        self.cursors = outcome.cursors;
        self.value_bindings = outcome.value_bindings;
        self.tooltip_anchors = outcome.tooltip_anchors;
        self.text_bindings = outcome.text_bindings;
        self.virtual_windows = outcome.windows;
        self.detectors = detector_map;
        self.gesture_bindings = outcome.gesture_bindings;
        self.scroll_controllers = outcome
            .scroll_controllers
            .into_iter()
            .map(|(id, inner, owner)| (id, (inner, owner)))
            .collect();
        self.install_scroll_wake();
        self.virtualized_items_constructed = virtualized_items_constructed;
        self.last_observed = outcome.observed;
        if let Some(config) = outcome.layout_debug {
            self.layout_debug_config = config;
            self.frame.set_layout_debug(config);
        }
        self.focus = staged_focus;
        self.route_retention_suffixes = retention_suffixes;
        for request in &focus_requests {
            let _ = self.request_focus(request);
        }
        if let Some(enabled) = inspector_enabled {
            self.frame.set_inspector_enabled(enabled);
        }
        self.refresh_inspector_snapshot();
        if let Some(enabled) = runtime_inspection_enabled {
            self.runtime_inspection_enabled = enabled;
        }
        self.refresh_runtime_snapshot();
        self.builder_constraints = staged_constraints;
        self.builder_unconverged_warned = staged_unconverged_warned;
        self.store = store;
        Ok(())
    }

    /// Central entry point for typed events.
    ///
    /// Never renders: processes the event through the existing
    /// methods and reports whether the host must repaint and
    /// whether the root was rebuilt. At most one render per
    /// event, always afterwards and owned by the host. Resize
    /// errors propagate without outcome. An accepted click
    /// rebuilds immediately (`pointer_up` compatibility); a
    /// pending `Rebuild` invalidation is downgraded to `Paint`
    /// so `flush` does not rebuild twice, without retroactively
    /// coalescing rebuilds already performed.
    /// Dispatches an event, timing the handling itself
    /// (state update + any triggered rebuilds measured by
    /// `last_build_duration` separately).
    pub fn dispatch(&mut self, event: Event) -> io::Result<EventOutcome> {
        let started = Instant::now();
        self.advance_runtime_clock(started);
        let result = self.dispatch_inner(event);
        self.last_event_duration = started.elapsed();
        result
    }

    fn dispatch_inner(&mut self, event: Event) -> io::Result<EventOutcome> {
        self.ensure_not_terminated("process events")?;
        let suspended = self.lifecycle == LifecycleState::Suspended;
        if !suspended {
            self.drain_async();
        }
        let outcome = match event {
            Event::Suspended => {
                self.pause()?;
                EventOutcome::default()
            }
            Event::Resumed => {
                self.resume()?;
                // RT-18: completions queued while suspended are
                // drained right after resuming so the outcome
                // accounts for them (entry drain is skipped
                // while suspended).
                let delivered = self.drain_async();
                EventOutcome::new(
                    delivered > 0 || self.pending_now() != Invalidation::None,
                    false,
                )
            }
            Event::CloseRequested => {
                self.terminate()?;
                EventOutcome::default()
            }
            Event::Resize {
                width,
                height,
                density,
            } => self.resize_event(width, height, density)?,
            Event::RedrawRequested if suspended => {
                self.request_redraw();
                EventOutcome::default()
            }
            Event::RedrawRequested => EventOutcome::new(true, false),
            Event::PointerDown {
                button: PointerButton::Primary,
                x,
                y,
                pointer,
                device,
                time_us,
                modifiers,
            } if !suspended => {
                let (render_needed, rebuilt) =
                    self.pointer_down_envelope(x, y, pointer, device, time_us, modifiers);
                if let Some(error) = self.last_build_error.take() {
                    return Err(state_io(error));
                }
                EventOutcome::new(render_needed, rebuilt)
            }
            Event::PointerMove {
                button: PointerButton::Primary,
                x,
                y,
                pointer,
                device,
                time_us,
                modifiers,
            } if !suspended => {
                let (render_needed, rebuilt) =
                    self.pointer_move_envelope(x, y, pointer, device, time_us, modifiers);
                if let Some(error) = self.last_build_error.take() {
                    return Err(state_io(error));
                }
                EventOutcome::new(render_needed, rebuilt)
            }
            Event::PointerUp {
                button: PointerButton::Primary,
                x,
                y,
                pointer,
                device,
                time_us,
                modifiers,
            } if !suspended => {
                let (render_needed, rebuilt) =
                    self.pointer_up_envelope(x, y, pointer, device, time_us, modifiers);
                if let Some(error) = self.last_build_error.take() {
                    // Keep the applied root and return the error through dispatch
                    // only.
                    return Err(state_io(error));
                }
                EventOutcome::new(render_needed, rebuilt)
            }
            Event::FocusRequested { key } if !suspended => {
                self.dispatch_focus(FocusCommand::Request(key))?
            }
            Event::FocusNext if !suspended => self.dispatch_focus(FocusCommand::Next)?,
            Event::FocusPrevious if !suspended => self.dispatch_focus(FocusCommand::Previous)?,
            Event::FocusCleared if !suspended => self.dispatch_focus(FocusCommand::Clear)?,
            Event::BackRequested if !suspended => self.dispatch_back()?,
            Event::TextInput(text) if !suspended => {
                self.dispatch_edit(crate::editing::EditEvent::Text(text))?
            }
            Event::EditCommand(command) if !suspended => {
                self.dispatch_edit(crate::editing::EditEvent::Command(command))?
            }
            Event::ImeCommitText {
                text,
                new_cursor_position,
                session,
                target_generation,
            } if !suspended => self.dispatch_ime_event(
                session,
                target_generation,
                crate::editing::EditEvent::ImeCommit {
                    text,
                    new_cursor_position,
                },
            )?,
            Event::ImeSetComposing {
                text,
                new_cursor_position,
                session,
                target_generation,
            } if !suspended => self.dispatch_ime_event(
                session,
                target_generation,
                crate::editing::EditEvent::ImeSetComposing {
                    text,
                    new_cursor_position,
                },
            )?,
            Event::ImeSetComposingRegion {
                start_utf16,
                end_utf16,
                session,
                target_generation,
            } if !suspended => self.dispatch_ime_event(
                session,
                target_generation,
                crate::editing::EditEvent::ImeSetComposingRegion {
                    start_utf16,
                    end_utf16,
                },
            )?,
            Event::ImeFinishComposing {
                session,
                target_generation,
            } if !suspended => self.dispatch_ime_event(
                session,
                target_generation,
                crate::editing::EditEvent::ImeFinishComposing,
            )?,
            Event::ImeCancelComposing {
                session,
                target_generation,
            } if !suspended => self.dispatch_ime_event(
                session,
                target_generation,
                crate::editing::EditEvent::ImeCancelComposing,
            )?,
            Event::ImeSetSelection {
                start_utf16,
                end_utf16,
                session,
                target_generation,
            } if !suspended => self.dispatch_ime_event(
                session,
                target_generation,
                crate::editing::EditEvent::ImeSetSelection {
                    start_utf16,
                    end_utf16,
                },
            )?,
            Event::ImeDeleteSurrounding {
                before_utf16,
                after_utf16,
                session,
                target_generation,
            } if !suspended => self.dispatch_ime_event(
                session,
                target_generation,
                crate::editing::EditEvent::ImeDeleteSurrounding {
                    before_utf16,
                    after_utf16,
                },
            )?,
            Event::ImeDeleteSurroundingCodePoints {
                before,
                after,
                session,
                target_generation,
            } if !suspended => self.dispatch_ime_event(
                session,
                target_generation,
                crate::editing::EditEvent::ImeDeleteSurroundingCodePoints { before, after },
            )?,
            Event::ImeEditorAction { .. } if !suspended => EventOutcome::default(),
            Event::PointerCancel { pointer, .. } if !suspended => {
                EventOutcome::new(self.pointer_cancel_envelope(pointer), false)
            }
            Event::Hover {
                x,
                y,
                device,
                pointer: _,
                time_us: _,
            } if !suspended => self.dispatch_hover(x, y, device)?,
            Event::PointerLeave { .. } if !suspended => self.set_hover_target(None)?,
            Event::Key { chord } if !suspended => self.dispatch_key(chord)?,
            Event::Scroll {
                x,
                y,
                delta,
                horizontal_delta,
            } if !suspended => {
                let (changed, mut rebuilt, _scrolled) =
                    self.apply_scroll_at(x, y, horizontal_delta as f32, delta as f32);
                if changed {
                    // GST-05: a wheel takeover ends any captured
                    // gesture cleanly; tap/drag participants of the
                    // primary contact lose arbitration (M05.1). The
                    // captured binding receives Cancel so provisional
                    // control state can be restored (M05.4 §6).
                    if self.cancel_capture_binding(x, y) {
                        rebuilt = self.rebuild_after_click() || rebuilt;
                    }
                    if let Some(sequence) = self.sequences.get_mut(&PointerId::PRIMARY) {
                        let newly_rejected = sequence.arena.reject_tap_and_drag();
                        self.rejected_gestures += newly_rejected as u64;
                    }
                }
                if let Some(error) = self.last_build_error.take() {
                    return Err(state_io(error));
                }
                EventOutcome::new(changed, rebuilt)
            }
            // Ignore suspended input and handled redraws while preserving pending
            // invalidations.
            _ => EventOutcome::default(),
        };
        Ok(outcome)
    }
}
