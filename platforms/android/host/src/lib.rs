//! Kairux Android graphics host.
//!
//! `NativeActivity` loads this library and calls
//! `ANativeActivity_onCreate`, which installs a
//! `HostState<GalleryApp>` with the shared **Kairux Widget Gallery**
//! (the same application that runs on Linux with the
//! `widget-gallery` crate from the sibling `kairux-ejemplos` repo). The window,
//! touch input, lifecycle, and scheduler live in
//! the `activity`/`window`/`input` modules; this
//! file only provides the entry point. Other applications
//! can reuse the installation by creating their `HostState` with
//! their own `Application` via `activity::install`.

// On desktop the host has no entry point: activity and
// callbacks are unused and are allowed here instead of
// duplicating cfg per function. On Android there is no allow.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

mod activity;
mod any_app;
mod ffi;
mod input;
mod jni_bridge;
mod semantics;
mod window;

include!(concat!(env!("OUT_DIR"), "/host_app.rs"));

#[cfg(target_os = "android")]
use std::ffi::c_void;
#[cfg(target_os = "android")]
use std::panic::AssertUnwindSafe;

/// Sends panic messages to logcat: Android discards stderr, and
/// a panic contained at the JNI boundary would leave no trace.
#[cfg(target_os = "android")]
fn log_panics() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            ffi::log_info(&info.to_string().replace('\0', " "));
            previous(info);
        }));
    });
}

/// Entry point looked up by `NativeActivity` in this library.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn ANativeActivity_onCreate(
    activity: *mut c_void,
    _saved_state: *mut c_void,
    _saved_state_size: usize,
) {
    log_panics();
    let app = host_app();
    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
        activity::install(activity.cast::<ffi::ANativeActivity>(), app);
    }));
}

#[cfg(test)]
mod tests {
    use kairux::app::Application;
    use kairux::gallery::{GalleryApp, GalleryScreen, NAV_BACK_ID};
    use kairux::runtime::Runtime;
    use kairux::{ButtonId, CounterState, WidgetKey};

    fn click_button<A: Application>(runtime: &mut Runtime<A>, id: ButtonId) {
        let (width, height) = runtime.dimensions();
        for y in 0..height {
            for x in 0..width {
                runtime.pointer_down(x, y);
                if runtime.pressed_button() == Some(id) {
                    assert!(runtime.pointer_up(x, y));
                    runtime.render().unwrap();
                    return;
                }
            }
        }
        panic!("botón {id:?} no encontrado en la galería");
    }

    #[test]
    fn gallery_navigation_and_local_counters_work_on_host() {
        let mut runtime = Runtime::from_application(GalleryApp::new()).unwrap();
        assert_eq!(runtime.application().screen(), GalleryScreen::Overview);
        assert_eq!(runtime.local_state_len(), 0, "Overview no retiene estados");

        click_button(
            &mut runtime,
            GalleryScreen::StateIdentity.nav_id(),
        );
        assert_eq!(
            runtime.application().screen(),
            GalleryScreen::StateIdentity
        );

        let key_a = WidgetKey::new("gallery-state", "a");
        click_button(&mut runtime, ButtonId(51));
        click_button(&mut runtime, ButtonId(51));
        assert_eq!(
            runtime.widget_state::<CounterState>(&key_a).map(|s| s.count()),
            Some(2)
        );
        assert_eq!(
            runtime
                .widget_state::<CounterState>(&WidgetKey::new("gallery-state", "b"))
                .map(|s| s.count()),
            Some(0)
        );

        // Going back releases the screen's states (documented GC).
        click_button(&mut runtime, NAV_BACK_ID);
        assert_eq!(runtime.application().screen(), GalleryScreen::Overview);
        assert_eq!(runtime.local_state_len(), 0);
    }
}
