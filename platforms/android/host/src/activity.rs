//! Host state and `NativeActivity` callbacks.
//!
//! Ownership: `install` creates **one** `HostState<A>` in a
//! `Box` whose raw pointer lives in `ANativeActivity.instance`
//! (the field the NDK intends for app state). Input, lifecycle
//! and frame callbacks run on the activity main thread. On
//! destroy, the JNI reference and the `instance` pointer are
//! nulled before the state is freed.

use std::ffi::{c_int, c_void};
use std::panic::AssertUnwindSafe;
use std::time::Instant;
#[cfg(all(target_os = "android", debug_assertions))]
use std::{ffi::CStr, fs, io, path::PathBuf};

#[cfg(target_os = "android")]
use kairux::Color;
use kairux::app::Application;
use kairux::runtime::{DensitySource, Event, EventOutcome, Invalidation, Runtime, SurfaceMetrics};

use super::ffi::*;
use super::input;

use super::window::{self, NativeWindow};

/// Application + configuration awaiting the first valid
/// native surface (KCP.01G host-first initialization):
/// the Runtime is constructed only when real metrics
/// exist, so no build ever runs at preference dimensions.
pub(super) struct PendingRuntime<A: Application> {
    app: A,
    config: kairux::app::AppConfig,
}

/// Single host state for one activity.
pub(super) struct HostState<A: Application> {
    /// `None` until the first valid surface arrives (see
    /// `try_construct_runtime`); every callback guards on
    /// this instead of assuming a constructed Runtime.
    pub(super) runtime: Option<Runtime<A>>,
    pending: Option<PendingRuntime<A>>,
    /// Latest system preferences. The Activity reports them
    /// before the first surface, when no Runtime exists yet.
    pub(super) preferences: SystemPreferences,
    pub(super) window: Option<NativeWindow>,
    pub(super) input_queue: *mut c_void,
    pub(super) density: f32,
    /// Physical content rectangle (left, top, right, bottom)
    /// reported by onContentRectChanged, paired with the
    /// window size it was reported under; the full window
    /// when never reported. The pairing matters across
    /// rotation: a portrait rect reused against a landscape
    /// window would clamp into a wrong square (M07.3.1).
    pub(super) content_rect: Option<((i32, i32, i32, i32), (i32, i32))>,
    /// Physical content size before the IME cropped it.
    keyboard_viewport: Option<(usize, usize)>,
    pub(super) touch: super::input::TouchTranslator,
    pub(super) perf_enabled: bool,
    pub(super) perf: super::window::PerfCounters,
    pub(super) vm: *mut c_void,
    pub(super) activity: *mut c_void,
    pub(super) ime_visible: bool,
    pub(super) ime_last_generation: u64,
    /// Consecutive `tick` failures in `on_frame` (M06.6): a
    /// one-shot deferred GPU error is consumed by `execute`
    /// and succeeds on retry, so the vsync chain re-arms a
    /// bounded number of times instead of dying until the
    /// next unrelated input; a persistent fatal error stops
    /// re-arming after the bound (input/resume re-arm).
    tick_error_streak: u32,
    #[cfg(all(target_os = "android", debug_assertions))]
    reload_state: Option<(PathBuf, Option<Vec<u8>>)>,
    #[cfg(all(target_os = "android", debug_assertions))]
    live_text_file: Option<PathBuf>,
}

/// System preferences reported by the Activity; `None` until
/// reported.
#[derive(Clone, Copy, Default)]
pub(super) struct SystemPreferences {
    pub(super) dark: Option<bool>,
    pub(super) reduced_motion: Option<bool>,
    pub(super) text_scale: Option<f32>,
    /// An accessibility service is connected.
    pub(super) accessibility: bool,
    /// That service explores the screen by touch: finger
    /// hover belongs to it, not to the application.
    pub(super) touch_exploration: bool,
}

impl SystemPreferences {
    pub(super) fn apply<A: Application>(&self, runtime: &mut Runtime<A>) {
        if let Some(dark) = self.dark {
            runtime.set_system_appearance(dark);
        }
        if let Some(reduced) = self.reduced_motion {
            runtime.set_reduced_motion(reduced);
        }
        if let Some(scale) = self.text_scale {
            runtime.set_text_scale(scale);
        }
        runtime.set_accessibility_active(self.accessibility);
    }
}

impl<A: Application> HostState<A> {
    fn new(pending: PendingRuntime<A>) -> Self {
        Self {
            runtime: None,
            pending: Some(pending),
            preferences: SystemPreferences::default(),
            window: None,
            input_queue: std::ptr::null_mut(),
            density: 1.0,
            content_rect: None,
            keyboard_viewport: None,
            touch: super::input::TouchTranslator::new(),
            perf_enabled: std::env::var_os("KAIRUX_HOST_PERF")
                .map(|v| v == "1")
                .unwrap_or(false)
                || super::ffi::perf_property_enabled(),
            perf: super::window::PerfCounters::default(),
            vm: std::ptr::null_mut(),
            activity: std::ptr::null_mut(),
            ime_visible: false,
            ime_last_generation: 0,
            tick_error_streak: 0,
            #[cfg(all(target_os = "android", debug_assertions))]
            reload_state: None,
            #[cfg(all(target_os = "android", debug_assertions))]
            live_text_file: None,
        }
    }

    /// Presents the current framebuffer when there is a window
    /// and the runtime is active. Errors are logged, not hidden.
    pub(super) fn present_current(&mut self) {
        #[cfg(target_os = "android")]
        {
            let Some(runtime) = &self.runtime else {
                return;
            };
            if !runtime.is_active() {
                return;
            }
            let Some(window) = &self.window else { return };
            // GPU native presentation already happened in
            // finish_frame during render; presenting the
            // (stale) CPU mirror here would double-present
            // and must never touch the window with
            // ANativeWindow_lock while Vulkan owns it.
            if runtime.frame().presents_natively() {
                return;
            }
            let (window_width, window_height) = (window.width(), window.height());
            if window_width <= 0 || window_height <= 0 {
                return;
            }
            let raw = window.raw();
            let (left, top, _, _) = self.effective_rect(window_width, window_height);
            let background = runtime
                .frame()
                .pixels()
                .first()
                .copied()
                .unwrap_or(Color(0, 0, 0));
            let perf = if self.perf_enabled {
                Some(&mut self.perf)
            } else {
                None
            };
            if let Err(error) = window::present(
                runtime.frame(),
                raw,
                super::window::PresentPlacement {
                    offset_x: left,
                    offset_y: top,
                    window_width,
                    window_height,
                    background,
                },
                perf,
            ) {
                log_info(&format!("present failed: {error}"));
            }
        }
    }

    /// Present path for moments with no preceding render
    /// (resume, surface redraw): the CPU path re-presents
    /// the mirror, but native GPU presentation needs a
    /// fresh render+present (05E.3 black-screen fix).
    pub(super) fn render_for_present(&mut self) {
        let Some(runtime) = &self.runtime else {
            return;
        };
        let (active, native, needs_rebuild) = (
            runtime.is_active(),
            runtime.frame().presents_natively(),
            runtime.pending_invalidation() == Invalidation::Rebuild,
        );
        if active && native {
            // M06.6: a plain render ignores a pending Rebuild
            // (invalidations raised while suspended, e.g. a
            // resize), so the first presented frame after
            // resume would show the stale root. Rebuild first
            // when one is pending; the rebuild also renders.
            let result = if needs_rebuild {
                self.rebuild_timed(None)
            } else {
                self.render_timed()
            };
            if let Err(error) = result {
                log_info(&format!("render for present failed: {error}"));
            }
        } else {
            self.present_current();
        }
    }

    /// Effective physical content rectangle, clamped to the
    /// window: `(left, top, right, bottom)`.
    pub(super) fn effective_rect(
        &self,
        window_width: i32,
        window_height: i32,
    ) -> (i32, i32, i32, i32) {
        coherent_content_rect(self.content_rect, window_width, window_height).0
    }

    /// Position of the content rect inside the window.
    pub(super) fn content_origin(&self) -> (i32, i32) {
        #[cfg(target_os = "android")]
        if let Some(window) = &self.window {
            let (left, top, _, _) = self.effective_rect(window.width(), window.height());
            return (left, top);
        }
        (0, 0)
    }

    /// `Runtime::rebuild` with optional timing (same counter
    /// as `render_timed`: rebuild + composition).
    fn rebuild_timed(&mut self, keyboard: Option<bool>) -> std::io::Result<()> {
        let started = if self.perf_enabled {
            Some(Instant::now())
        } else {
            None
        };
        let result = {
            let Some(runtime) = &mut self.runtime else {
                return Ok(());
            };
            match keyboard {
                Some(open) => runtime.rebuild_for_keyboard(open, Instant::now()),
                None => runtime.rebuild(),
            }
        };
        if let Some(start) = started {
            self.perf.record_render(start.elapsed());
        }
        result
    }

    /// `Runtime::render` with optional composition timing.
    pub(super) fn render_timed(&mut self) -> std::io::Result<()> {
        let started = if self.perf_enabled {
            Some(Instant::now())
        } else {
            None
        };
        let Some(runtime) = &mut self.runtime else {
            return Ok(());
        };
        let result = runtime.render();
        if let Some(start) = started {
            self.perf.record_render(start.elapsed());
        }
        result
    }

    /// After a dispatch outcome: one render if requested and
    /// active, its presentation, and timer re-arming.
    pub(super) fn after_outcome(&mut self, outcome: EventOutcome) {
        if self.runtime.is_none() {
            return;
        }
        #[cfg(all(target_os = "android", debug_assertions))]
        if outcome.rebuilt {
            self.checkpoint_reload_state();
        }
        if outcome.render_needed
            && self
                .runtime
                .as_ref()
                .is_some_and(|runtime| runtime.is_active())
        {
            match self.render_timed() {
                Ok(()) => self.present_current(),
                Err(error) => log_info(&format!("render after event failed: {error}")),
            }
        }
        // Discover temporal work started by the event (e.g.
        // an animation launched from on_click): without this
        // tick nobody would call Application::tick the first
        // time and frame_wait would not know there is an
        // animation. The render above already anchored the
        // time reference, so this tick barely advances time.
        if self
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.is_active())
        {
            // SAFETY of unwrap: checked is_some_and above on
            // this sequential main-thread callback path.
            let tick = self
                .runtime
                .as_mut()
                .expect("runtime checked active above")
                .tick(Instant::now());
            match tick {
                Ok(tick) if tick.rendered => self.present_current(),
                Ok(_) => {}
                Err(error) => log_info(&format!("tick after event failed: {error}")),
            }
        }
        self.request_frame();
        self.sync_ime_visibility();
    }

    #[cfg(all(target_os = "android", debug_assertions))]
    fn checkpoint_reload_state(&mut self) {
        let Some((path, previous)) = &mut self.reload_state else {
            return;
        };
        let Some(snapshot) = self
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.application().save_reload_state())
        else {
            return;
        };
        if previous.as_ref() == Some(&snapshot) {
            return;
        }
        // Reinstall can end the process without a final callback.
        // A rename prevents the next process reading a partial file.
        let temp = path.with_extension("tmp");
        match fs::write(&temp, &snapshot).and_then(|()| fs::rename(&temp, path)) {
            Ok(()) => *previous = Some(snapshot),
            Err(error) => log_info(&format!("could not save reload state: {error}")),
        }
    }

    #[cfg(all(target_os = "android", debug_assertions))]
    pub(super) fn poll_live_text(&mut self) {
        if self
            .runtime
            .as_ref()
            .map_or(true, |runtime| !runtime.is_active())
        {
            return;
        }
        let Some(path) = &self.live_text_file else {
            return;
        };
        let consumed = path.with_extension("reading");
        if fs::rename(path, &consumed).is_err() {
            return;
        }
        let patch = fs::read_to_string(&consumed);
        let _ = fs::remove_file(consumed);
        let ack = path.with_extension("ack");
        let applied = patch.map_err(|error| error.to_string()).and_then(|patch| {
            // SAFETY of expect: the active-runtime guard at
            // entry on this sequential callback path.
            let runtime = self
                .runtime
                .as_mut()
                .expect("runtime checked active above");
            if let Some((region, source)) = patch
                .strip_prefix("layout\t")
                .and_then(|body| body.split_once('\n'))
            {
                runtime.patch_live_layout(region, source)
            } else if patch
                .split_once('\t')
                .is_some_and(|(before, after)| runtime.patch_live_text(before, after))
            {
                Ok(())
            } else {
                Err("previous text is not unique or not in the open view".into())
            }
        });
        if applied.is_ok() {
            match self
                .runtime
                .as_mut()
                .expect("runtime checked active above")
                .flush()
            {
                Ok(()) => self.present_current(),
                Err(error) => log_info(&format!("could not present live text: {error}")),
            }
        }
        let ack_text = applied.err().unwrap_or_else(|| "ok".into());
        if let Err(error) = fs::write(ack, ack_text) {
            log_info(&format!("could not acknowledge text change: {error}"));
        }
    }

    pub(super) fn sync_ime_visibility(&mut self) {
        let (active, generation) = match &mut self.runtime {
            Some(runtime) => {
                let generation = runtime.ime_snapshot().1;
                (runtime.has_active_text_editor(), generation)
            }
            None => return,
        };
        if self.activity.is_null() {
            self.ime_visible = active;
            self.ime_last_generation = generation;
            return;
        }
        #[cfg(target_os = "android")]
        {
            let activity = self.activity as *mut super::ffi::ANativeActivity;
            if active && !self.ime_visible {
                self.ime_visible = true;
                self.ime_last_generation = generation;
                super::jni_bridge::call_activity_void(b"showIme\0");
                unsafe { super::ffi::ANativeActivity_showSoftInput(activity, 0) };
                log_info("ime: showSoftInput requested");
            } else if !active && self.ime_visible {
                self.ime_visible = false;
                self.ime_last_generation = generation;
                super::jni_bridge::call_activity_void(b"hideIme\0");
                unsafe { super::ffi::ANativeActivity_hideSoftInput(activity, 0) };
                log_info("ime: hideSoftInput requested");
            } else if active && generation != self.ime_last_generation {
                self.ime_last_generation = generation;
                super::jni_bridge::call_activity_void(b"restartIme\0");
                unsafe { super::ffi::ANativeActivity_showSoftInput(activity, 0) };
                log_info("ime: editor changed, restartInput requested");
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            self.ime_visible = active;
            self.ime_last_generation = generation;
        }
    }

    pub(super) fn request_frame(&self) {
        #[cfg(target_os = "android")]
        if self.window.is_some()
            && self
                .runtime
                .as_ref()
                .is_some_and(|runtime| runtime.frame_wait(Instant::now()).is_some())
        {
            // SAFETY: this state belongs to the live activity on the main thread.
            unsafe { super::jni_bridge::request_frame(self.activity.cast()) };
        }
    }

    /// Forwards an explore-by-touch position (window px,
    /// negative on exit) to the Java accessibility bridge.
    pub(super) fn notify_explore(&self, x: f32, y: f32) {
        #[cfg(target_os = "android")]
        // SAFETY: this state belongs to the live activity on the main thread.
        unsafe {
            super::jni_bridge::notify_explore(self.activity.cast(), x, y)
        };
        #[cfg(not(target_os = "android"))]
        let _ = (x, y);
    }

    /// Applies the reported system preferences and requests the
    /// frame that shows them: no input event follows a change
    /// made in system settings.
    pub(super) fn apply_preferences(&mut self) {
        if let Some(runtime) = &mut self.runtime {
            self.preferences.apply(runtime);
        }
        self.request_frame();
    }

    pub(super) fn on_frame(&mut self) {
        if self.window.is_none()
            || self
                .runtime
                .as_ref()
                .map_or(true, |runtime| !runtime.is_active())
        {
            return;
        }
        let started = if self.perf_enabled {
            Some(Instant::now())
        } else {
            None
        };
        // SAFETY of expect: checked active above on this
        // sequential main-thread callback path.
        let tick = self
            .runtime
            .as_mut()
            .expect("runtime checked active above")
            .tick(Instant::now());
        match tick {
            Ok(outcome) => {
                self.tick_error_streak = 0;
                if outcome.rendered {
                    self.present_current();
                }
                self.request_frame();
            }
            Err(error) => {
                log_info(&format!("tick failed: {error}"));
                // M06.6: do not let the vsync chain die on a
                // transient error (the pending frame would
                // never retry until unrelated input). Re-arm
                // a bounded streak; `request_frame` still
                // gates on pending work, and retries are
                // vsync-paced, never a CPU spin.
                self.tick_error_streak = self.tick_error_streak.saturating_add(1);
                if self.tick_error_streak <= 5 {
                    self.request_frame();
                }
            }
        }
        if let Some(start) = started {
            self.perf.record_tick(start.elapsed());
        }
    }

    fn update_density(&mut self, activity: *const ANativeActivity) {
        if let Some(density) = window::density_from_activity(activity) {
            self.density = density;
        }
    }

    /// Attaches Vulkan native presentation to the current
    /// window when the GPU backend is active: explicit `Gpu`
    /// preference, or `Auto` resolved to a GPU backend
    /// (M06.1: Auto previously never attempted direct
    /// presentation on Android and always used the CPU
    /// mirror). Failure keeps the CPU mirror path and is
    /// logged with the effective mode; the CPU path and
    /// the Vulkan path are mutually exclusive.
    fn try_attach_gpu(&mut self) {
        #[cfg(target_os = "android")]
        {
            use kairux::BackendPreference;
            let Some(runtime) = &mut self.runtime else {
                return;
            };
            let preference = runtime.config().backend_preference();
            if preference == BackendPreference::Cpu {
                return;
            }
            if preference == BackendPreference::Auto && !runtime.frame().gpu_info().available {
                return;
            }
            let Some(window) = &self.window else { return };
            let raw = window.raw();
            let (offset_x, offset_y) = self
                .content_rect
                .map(|((l, t, _, _), _)| (l, t))
                .unwrap_or((0, 0));
            // SAFETY: `raw` is the ANativeWindow acquired in
            // onNativeWindowCreated; the host releases it
            // only after clear_native_surface (destroy path).
            let surface = unsafe { kairux::NativeSurface::android(raw, offset_x, offset_y) };
            let attached = runtime.frame_mut().set_native_surface(&surface);
            let info = runtime.frame().gpu_info();
            log_info(&format!(
                "gpu attach: attached={attached} available={} device={:?} error={:?}",
                info.available, info.device_name, info.last_error
            ));
        }
    }

    /// Constructs the deferred Runtime at the first valid
    /// native surface (KCP.01G host-first initialization):
    /// exact content-rect physical size + activity density
    /// + insets installed before the first build, backend
    /// probe at the real size, one-time service registration.
    /// Returns false when no valid surface exists yet (no
    /// window, zero window/content) or creation failed;
    /// callers retry on the next window/content callback.
    /// Exactly-once: a constructed Runtime is never
    /// reconstructed here and services register only here.
    fn try_construct_runtime(&mut self, require_rect: bool) -> bool {
        if self.runtime.is_some() {
            return true;
        }
        // KCP.01G: on the window_created/resized paths, wait
        // for the first content rect (it follows within a
        // millisecond on NativeActivity) so the single
        // construction already carries correct insets.
        // The content-rect/config/redraw paths pass false
        // and construct with whatever valid surface exists.
        if require_rect && self.content_rect.is_none() {
            return false;
        }
        let Some(window) = &self.window else {
            return false;
        };
        let (window_width, window_height) = (window.width(), window.height());
        if window_width <= 0 || window_height <= 0 {
            return false;
        }
        let ((left, top, right, bottom), _) =
            coherent_content_rect(self.content_rect, window_width, window_height);
        let (content_w, content_h) = (right - left, bottom - top);
        if content_w <= 0 || content_h <= 0 {
            return false;
        }
        let (width, height) = (content_w as usize, content_h as usize);
        let metrics = match SurfaceMetrics::new(width, height, self.density) {
            Ok(metrics) => metrics,
            Err(error) => {
                log_info(&format!(
                    "deferred runtime: invalid surface metrics: {error}"
                ));
                return false;
            }
        };
        let insets = if self.density > 0.0 {
            let inset = |physical: i32| -> f32 {
                (physical.max(0) as f32 / self.density).max(0.0)
            };
            kairux::WindowInsets {
                left: inset(left),
                top: inset(top),
                right: inset(window_width - right),
                bottom: inset(window_height - bottom),
            }
        } else {
            kairux::WindowInsets::ZERO
        };
        let Some(pending) = self.pending.take() else {
            return false;
        };
        // Backend override (05E.2), probed at the REAL
        // surface size instead of preference dimensions.
        let config = match super::ffi::backend_override() {
            Some(preference) => {
                log_info(&format!("backend override: {preference:?}"));
                let probe = if preference == kairux::BackendPreference::Gpu {
                    kairux::Frame::with_backend_preference(
                        width,
                        height,
                        pending.config.theme().colors.surface,
                        preference,
                    )
                    .map(|_| ())
                } else {
                    Ok(())
                };
                match probe {
                    Ok(()) => pending.config.with_backend_preference(preference),
                    Err(error) => {
                        log_info(&format!(
                            "gpu backend unavailable ({error}); falling back to CPU (Auto)"
                        ));
                        pending
                            .config
                            .with_backend_preference(kairux::BackendPreference::Auto)
                    }
                }
            }
            None => pending.config,
        };
        let mut runtime = match Runtime::new_with_surface_and_density_source(
            config,
            pending.app,
            metrics,
            DensitySource::NativeScale,
            None,
            insets,
        ) {
            Ok(runtime) => runtime,
            Err(error) => {
                log_info(&format!(
                    "could not create runtime at first surface: {error}"
                ));
                return false;
            }
        };
        // M06.7 integration: register /system/fonts faces as
        // the cross-font fallback chain (best-effort).
        match runtime.frame_mut().typography_mut().discover_system_fonts() {
            Ok(count) => log_info(&format!("registered {count} system fallback fonts")),
            Err(error) => log_info(&format!("system font discovery failed: {error}")),
        }
        #[cfg(target_os = "android")]
        {
            // Phase 07E: task completions wake the UI thread
            // through a JNI frame request from the worker.
            let vm_usize = self.vm as usize;
            let activity_usize = self.activity as usize;
            runtime.set_wake_callback(move || {
                super::jni_bridge::wake_from_worker(vm_usize, activity_usize)
            });
            // M10.2: single ClipboardService contract — the
            // Android provider resolves through the activity
            // ClipboardManager.
            runtime.provide_service(std::sync::Arc::new(
                kairux::editing::ClipboardService(std::sync::Arc::new(
                    super::jni_bridge::AndroidClipboard::new(vm_usize, activity_usize),
                )),
            ));
        }
        self.preferences.apply(&mut runtime);
        log_info("runtime constructed at first valid surface");
        self.runtime = Some(runtime);
        true
    }

    /// Brings the frame to the current content rectangle
    /// through the canonical exact-metrics path (KCP.01G):
    /// constructs the deferred Runtime when this is the
    /// first valid surface, installs insets before the
    /// single rebuild, applies keyboard-aware metrics, and
    /// presents. Identical metrics are deduplicated by
    /// `resize_surface` (no rebuild, no reallocation).
    fn resize_to_window(&mut self, require_rect: bool) {
        #[cfg(target_os = "android")]
        {
            let just_constructed =
                self.runtime.is_none() && self.try_construct_runtime(require_rect);
            if self.runtime.is_none() {
                return;
            }
            if just_constructed {
                // First valid surface: attach GPU at the exact
                // size the frame was constructed with and
                // present the constructor's first frame.
                self.try_attach_gpu();
                self.render_for_present();
                self.request_frame();
                return;
            }
            let Some(window) = &self.window else {
                log_info("resize_to_window: no window");
                return;
            };
            let (window_width, window_height) = (window.width(), window.height());
            if window_width <= 0 || window_height <= 0 {
                return;
            }
            let ((left, top, right, bottom), stale_rect) =
                coherent_content_rect(self.content_rect, window_width, window_height);
            {
                let runtime = self
                    .runtime
                    .as_mut()
                    .expect("runtime constructed above");
                if stale_rect {
                    // The stored rect belongs to the previous
                    // configuration (rotation): present the
                    // full-window frame unplaced until the fresh
                    // content rect arrives, instead of copying
                    // it at a stale offset.
                    runtime.frame_mut().set_present_offset(0, 0);
                }
            }
            let (content_w, content_h) = (right - left, bottom - top);
            if content_w <= 0 || content_h <= 0 {
                return;
            }
            let (width, height) = (content_w as usize, content_h as usize);
            let (previous_width, previous_height) = self
                .runtime
                .as_ref()
                .expect("runtime constructed above")
                .pixel_dimensions();
            // Keyboard tracking (unchanged semantics): the
            // decision is installed before the rebuild so the
            // single build observes it.
            let keyboard = {
                let runtime = self
                    .runtime
                    .as_ref()
                    .expect("runtime constructed above");
                if let Some((full_width, full_height)) = self.keyboard_viewport {
                    if width != full_width || height >= full_height {
                        self.keyboard_viewport = None;
                        // A width change is a rotation/resize,
                        // not a keyboard dismissal: keep the
                        // tracked IME visibility instead of
                        // forcing it closed for one rebuild.
                        Some(self.ime_visible)
                    } else if height != previous_height {
                        Some(true)
                    } else {
                        None
                    }
                } else if width == previous_width
                    && height < previous_height
                    && runtime.has_active_text_editor()
                {
                    self.keyboard_viewport = Some((width, previous_height));
                    Some(true)
                } else {
                    None
                }
            };
            // Phase 07C: report window insets (logical px)
            // from the effective content rect BEFORE the
            // rebuild so the single build observes them via
            // ctx.viewport(). The frame starts at the content
            // rect origin, so left/top are the system-bar
            // areas of the window outside the drawable frame.
            if self.density > 0.0 {
                let inset = |physical: i32| -> f32 {
                    (physical.max(0) as f32 / self.density).max(0.0)
                };
                self.runtime
                    .as_mut()
                    .expect("runtime constructed above")
                    .set_window_insets(kairux::WindowInsets {
                        left: inset(left),
                        top: inset(top),
                        right: inset(window_width - right),
                        bottom: inset(window_height - bottom),
                    });
            }
            let metrics = match SurfaceMetrics::new(width, height, self.density) {
                Ok(metrics) => metrics,
                Err(error) => {
                    log_info(&format!(
                        "resize_to_window: invalid surface metrics: {error}"
                    ));
                    return;
                }
            };
            let outcome = {
                let runtime = self
                    .runtime
                    .as_mut()
                    .expect("runtime constructed above");
                match keyboard {
                    Some(open) => {
                        runtime.resize_surface_for_keyboard(metrics, open, Instant::now())
                    }
                    None => runtime.resize_surface(metrics),
                }
            };
            let outcome = match outcome {
                Ok(outcome) => outcome,
                Err(error) => {
                    log_info(&format!("surface resize failed: {error}"));
                    return;
                }
            };
            if self
                .runtime
                .as_ref()
                .is_some_and(|runtime| runtime.is_active())
            {
                if outcome.render_needed {
                    let started = if self.perf_enabled {
                        Some(Instant::now())
                    } else {
                        None
                    };
                    let rendered = {
                        let runtime = self
                            .runtime
                            .as_mut()
                            .expect("runtime constructed above");
                        runtime.render()
                    };
                    if let Some(start) = started {
                        self.perf.record_render(start.elapsed());
                    }
                    if let Err(error) = rendered {
                        log_info(&format!("render after resize failed: {error}"));
                        return;
                    }
                    self.present_current();
                }
                if outcome.rebuilt {
                    let info = self
                        .runtime
                        .as_ref()
                        .expect("runtime constructed above")
                        .frame()
                        .gpu_info();
                    log_info(&format!(
                        "after resize render: mode={} errors={} last={:?} skipped={} draw_calls={} swapchain_images={}",
                        info.present_mode,
                        info.errors,
                        info.last_error,
                        info.skipped_frames,
                        info.draw_calls,
                        info.swapchain_images
                    ));
                }
                self.request_frame();
            }
        }
    }
}

/// Recovers the state from `activity.instance`.
/// SAFETY: the pointer is only installed in `install`
/// before callbacks are registered, nulled in `onDestroy`
/// before the box is freed, and all callbacks run on the
/// glue thread (sequential with each other).
unsafe fn state_mut<'a, A: Application>(
    activity: *mut ANativeActivity,
) -> Option<&'a mut HostState<A>> {
    if activity.is_null() {
        return None;
    }
    let raw = unsafe { (*activity).instance };
    if raw.is_null() {
        return None;
    }
    Some(unsafe { &mut *(raw as *mut HostState<A>) })
}

fn with_state<A: Application>(activity: *mut ANativeActivity, f: impl FnOnce(&mut HostState<A>)) {
    if let Some(state) = unsafe { state_mut(activity) } {
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| f(state)));
    }
}

macro_rules! lifecycle_callback {
    ($name:ident, $body:expr) => {
        unsafe extern "C" fn $name<A: Application>(activity: *mut ANativeActivity) {
            with_state::<A>(activity, $body);
        }
    };
}

lifecycle_callback!(cb_on_resume, |state: &mut HostState<A>| {
    log_info("host resumed");
    if let Some(runtime) = &mut state.runtime
        && let Err(error) = runtime.resume()
    {
        log_info(&format!("resume failed: {error}"));
    }
    state.render_for_present();
    state.request_frame();
});

lifecycle_callback!(cb_on_pause, |state: &mut HostState<A>| {
    log_info("host paused");
    // The touch translator must not drag a gesture across
    // suspension: the runtime already cancelled its press.
    state.touch.reset();
    if let Some(runtime) = &mut state.runtime
        && let Err(error) = runtime.pause()
    {
        log_info(&format!("pause failed: {error}"));
    }
});

lifecycle_callback!(cb_on_low_memory, |state: &mut HostState<A>| {
    if let Some(runtime) = &mut state.runtime {
        runtime.clear_glyph_cache();
        log_info("low memory: typography cache cleared");
    }
});

unsafe extern "C" fn cb_on_window_focus_changed<A: Application>(
    activity: *mut ANativeActivity,
    has_focus: c_int,
) {
    // Window focus is a host signal for the Runtime
    // (diagnostics and future keyboard input); the logical
    // component focus is preserved.
    with_state::<A>(activity, |state| {
        let outcome = {
            let Some(runtime) = &mut state.runtime else {
                return;
            };
            runtime.set_window_focused(has_focus != 0);
            if has_focus == 0 {
                // Losing focus cancels the press; it neither
                // suspends the app nor releases logical focus.
                state.touch.reset();
                runtime.dispatch(Event::PointerCancel { pointer: kairux::runtime::PointerId::PRIMARY, time_us: 0 })
            } else {
                Ok(EventOutcome::default())
            }
        };
        if has_focus == 0 && let Ok(outcome) = outcome {
            state.after_outcome(outcome);
        }
    });
}

macro_rules! window_callback {
    ($name:ident, $body:expr) => {
        unsafe extern "C" fn $name<A: Application>(
            activity: *mut ANativeActivity,
            window: *mut c_void,
        ) {
            let _ = window;
            with_state::<A>(activity, $body);
        }
    };
}

unsafe extern "C" fn cb_window_created<A: Application>(
    activity: *mut ANativeActivity,
    window: *mut c_void,
) {
    with_state::<A>(activity, |state| {
        log_info("cb_window_created");
        state.window = NativeWindow::acquire(window);
        state.update_density(activity);
        if state.runtime.is_none() {
            // First valid surface: resize_to_window constructs
            // at exact metrics once the content rect lands
            // (require_rect), attaches GPU, and presents.
            state.resize_to_window(true);
        } else {
            state.try_attach_gpu();
            state.resize_to_window(false);
        }
    });
}

window_callback!(cb_window_resized, |state: &mut HostState<A>| {
    log_info("cb_window_resized");
    state.resize_to_window(true);
});

window_callback!(cb_window_redraw_needed, |state: &mut HostState<A>| {
    if state.runtime.is_none() {
        // No content rect ever arrived: construct with the
        // full-window surface rather than never presenting.
        state.resize_to_window(false);
    } else {
        state.render_for_present();
    }
});

window_callback!(cb_window_destroyed, |state: &mut HostState<A>| {
    // GPU first (05E.3): idle + destroy the Vulkan surface
    // before the window reference is released, so no
    // submission can touch a dead ANativeWindow. Then the
    // guard drops our reference; afterwards the pointer
    // must never be touched again.
    log_info("window destroyed; clearing native surface");
    if let Some(runtime) = &mut state.runtime {
        runtime.frame_mut().clear_native_surface();
    }
    state.touch.reset();
    state.window = None;
});

unsafe extern "C" fn cb_on_destroy<A: Application>(activity: *mut ANativeActivity) {
    if activity.is_null() {
        return;
    }
    // SEC-01 (Phase M00.1): detach under HOST_LOCK first
    // (see detach_host_state_for_destroy), then drop
    // outside the lock. Previously this cleared and freed
    // without the lock, racing worker wakes that had
    // already loaded the state pointer.
    let raw = super::jni_bridge::detach_host_state_for_destroy(activity);
    if raw.is_null() {
        return;
    }
    let mut state = unsafe { Box::from_raw(raw as *mut HostState<A>) };
    if let Some(runtime) = &mut state.runtime
        && let Err(error) = runtime.terminate()
    {
        log_info(&format!("terminate failed: {error}"));
    }
    if state.perf_enabled {
        log_info(&state.perf.summary());
    }
    log_info("activity destroyed: runtime freed");
    // state is freed here, exactly once.
}

unsafe extern "C" fn cb_input_queue_created<A: Application>(
    activity: *mut ANativeActivity,
    queue: *mut c_void,
) {
    with_state::<A>(activity, |state| {
        state.input_queue = queue;
        input::attach_input_queue(state);
        state.request_frame();
    });
}

unsafe extern "C" fn cb_input_queue_destroyed<A: Application>(
    activity: *mut ANativeActivity,
    _queue: *mut c_void,
) {
    with_state::<A>(activity, |state| {
        input::detach_input_queue(state);
    });
}

unsafe extern "C" fn cb_on_content_rect_changed<A: Application>(
    activity: *mut ANativeActivity,
    rect: *const ARect,
) {
    with_state::<A>(activity, |state| {
        if rect.is_null() {
            return;
        }
        // SAFETY: the framework lends the ARect during the callback.
        let rect = unsafe { &*rect };
        #[cfg(target_os = "android")]
        let rect_dims = state
            .window
            .as_ref()
            .map(|window| (window.width(), window.height()))
            .unwrap_or((0, 0));
        #[cfg(not(target_os = "android"))]
        let rect_dims = (0, 0);
        state.content_rect = Some(((rect.left, rect.top, rect.right, rect.bottom), rect_dims));
        // Install the clamped effective offset, never the
        // raw rect origin: during rotation the fresh rect
        // can momentarily exceed the still-old window, and
        // an unclamped offset makes GPU presentation skip
        // every frame whose copy would leave the swapchain.
        #[cfg(target_os = "android")]
        if let Some(window) = &state.window {
            let (effective, _) =
                coherent_content_rect(state.content_rect, window.width(), window.height());
            if let Some(runtime) = &mut state.runtime {
                runtime
                    .frame_mut()
                    .set_present_offset(effective.0, effective.1);
            }
        }
        log_info(&format!(
            "content rect {} {} {} {}",
            rect.left, rect.top, rect.right, rect.bottom
        ));
        state.resize_to_window(false);
    });
}

unsafe extern "C" fn cb_on_configuration_changed<A: Application>(activity: *mut ANativeActivity) {
    with_state::<A>(activity, |state| {
        state.update_density(activity);
        state.resize_to_window(false);
    });
}

/// Installs the host state for `app` in the activity.
///
/// Registers callbacks and defers `Runtime` creation to
/// the first valid native surface (KCP.01G). A broken
/// application `config()` is logged and no state is
/// installed (the activity ends without content, leaked
/// memory or dangling callbacks).
pub(super) fn install<A: Application>(activity: *mut ANativeActivity, app: A) {
    if activity.is_null() {
        log_info("install without activity");
        return;
    }
    #[cfg(all(target_os = "android", debug_assertions))]
    let (app, reload_state) = {
        let mut app = app;
        // SAFETY: NativeActivity keeps the path alive until onDestroy.
        let data_path = unsafe { (*activity).internal_data_path };
        let state = if data_path.is_null() || app.save_reload_state().is_none() {
            None
        } else {
            let directory = unsafe { CStr::from_ptr(data_path) }.to_string_lossy();
            let path = PathBuf::from(directory.as_ref()).join("kairux-reload-state");
            let bytes = match fs::read(&path) {
                Ok(bytes) => {
                    app.restore_reload_state(&bytes);
                    Some(bytes)
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => {
                    log_info(&format!("could not read reload state: {error}"));
                    None
                }
            };
            Some((path, bytes))
        };
        (app, state)
    };
    // KCP.01G host-first initialization: resolve the
    // configuration now (fail fast on a broken config()),
    // but defer Runtime construction until the first valid
    // native surface — no build ever runs at preference
    // dimensions. Backend override/probe and one-time
    // service registration move to construction time (see
    // `try_construct_runtime`), where the real surface
    // size and density are known.
    let config = match app.config() {
        Ok(config) => config,
        Err(error) => {
            log_info(&format!("could not create runtime config: {error}"));
            return;
        }
    };
    let mut state = HostState::new(PendingRuntime { app, config });
    #[cfg(all(target_os = "android", debug_assertions))]
    {
        state.reload_state = reload_state;
        let data_path = unsafe { (*activity).internal_data_path };
        if !data_path.is_null() {
            let directory = unsafe { CStr::from_ptr(data_path) }.to_string_lossy();
            state.live_text_file = Some(PathBuf::from(directory.as_ref()).join("kairux-live-text"));
        }
    }
    state.activity = activity.cast();
    state.vm = unsafe { (*activity).vm };
    let raw = Box::into_raw(Box::new(state)) as *mut c_void;
    super::jni_bridge::register_host_state_raw(raw);
    // SAFETY: the framework owns activity/callbacks and they
    // live until onDestroy; instance is installed before any
    // later callback can arrive.
    unsafe {
        (*activity).instance = raw;
        let callbacks = (*activity).callbacks;
        if callbacks.is_null() {
            log_info("activity has no callback table");
            // SEC-02 (Phase M00.1): the global was already
            // registered above; clear it before freeing so
            // HOST_STATE never dangles at freed memory.
            super::jni_bridge::clear_host_state();
            drop(Box::from_raw(raw as *mut HostState<A>));
            (*activity).instance = std::ptr::null_mut();
            return;
        }
        (*callbacks).on_resume = Some(cb_on_resume::<A>);
        (*callbacks).on_pause = Some(cb_on_pause::<A>);
        (*callbacks).on_destroy = Some(cb_on_destroy::<A>);
        (*callbacks).on_window_focus_changed = Some(cb_on_window_focus_changed::<A>);
        (*callbacks).on_native_window_created = Some(cb_window_created::<A>);
        (*callbacks).on_native_window_resized = Some(cb_window_resized::<A>);
        (*callbacks).on_native_window_redraw_needed = Some(cb_window_redraw_needed::<A>);
        (*callbacks).on_native_window_destroyed = Some(cb_window_destroyed::<A>);
        (*callbacks).on_input_queue_created = Some(cb_input_queue_created::<A>);
        (*callbacks).on_input_queue_destroyed = Some(cb_input_queue_destroyed::<A>);
        (*callbacks).on_content_rect_changed = Some(cb_on_content_rect_changed::<A>);
        (*callbacks).on_configuration_changed = Some(cb_on_configuration_changed::<A>);
        (*callbacks).on_low_memory = Some(cb_on_low_memory::<A>);
    }
    log_info("host installed");
}

/// Resolves the content rectangle to use for a window of
/// the given size (M07.3.1): a stored rect is only trusted
/// when it was reported under the same window dimensions;
/// a rect from a previous configuration (rotation) is
/// stale and the full window is used until a fresh rect
/// arrives. Returns the clamped rect and whether stale
/// geometry was discarded.
fn coherent_content_rect(
    stored: Option<((i32, i32, i32, i32), (i32, i32))>,
    window_width: i32,
    window_height: i32,
) -> ((i32, i32, i32, i32), bool) {
    let (rect, stale) = match stored {
        Some((rect, dims)) if dims == (window_width, window_height) => (rect, false),
        Some(_) => ((0, 0, window_width, window_height), true),
        None => ((0, 0, window_width, window_height), false),
    };
    let (mut left, mut top, mut right, mut bottom) = rect;
    let max_x = window_width.max(0);
    let max_y = window_height.max(0);
    left = left.clamp(0, max_x);
    top = top.clamp(0, max_y);
    right = right.clamp(left, max_x);
    bottom = bottom.clamp(top, max_y);
    ((left, top, right, bottom), stale)
}

#[cfg(test)]
mod rotation_geometry_tests {
    use super::coherent_content_rect;

    #[test]
    fn portrait_rect_is_stale_under_landscape_window() {
        // Portrait content rect (1080x2400 window) reused
        // after rotating to a 2310x1080 window: must not
        // clamp into a 1080x1080 square.
        let stored = Some(((0, 80, 1080, 2400), (1080, 2400)));
        let (rect, stale) = coherent_content_rect(stored, 2310, 1080);
        assert!(stale);
        assert_eq!(rect, (0, 0, 2310, 1080));
    }

    #[test]
    fn same_window_rect_is_kept_and_clamped() {
        // IME-cropped rect under unchanged window dims.
        let stored = Some(((0, 80, 1080, 1500), (1080, 2400)));
        let (rect, stale) = coherent_content_rect(stored, 1080, 2400);
        assert!(!stale);
        assert_eq!(rect, (0, 80, 1080, 1500));
    }

    #[test]
    fn oversized_rect_same_window_clamps() {
        let stored = Some(((-10, 0, 1200, 2400), (1080, 2400)));
        let (rect, stale) = coherent_content_rect(stored, 1080, 2400);
        assert!(!stale);
        assert_eq!(rect, (0, 0, 1080, 2400));
    }

    #[test]
    fn landscape_rect_is_stale_under_portrait_window() {
        let stored = Some(((0, 244, 2310, 1080), (2310, 1080)));
        let (rect, stale) = coherent_content_rect(stored, 1080, 2400);
        assert!(stale);
        assert_eq!(rect, (0, 0, 1080, 2400));
    }

    #[test]
    fn missing_rect_means_full_window_not_stale() {
        let (rect, stale) = coherent_content_rect(None, 2310, 1080);
        assert!(!stale);
        assert_eq!(rect, (0, 0, 2310, 1080));
    }
}
