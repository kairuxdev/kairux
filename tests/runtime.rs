use kairux::{
    ButtonId, Color, ScrollId, State, TextStyle, Transition, View,
    app::{AppConfig, Application},
    button, column,
    material::MaterialTheme,
    runtime::{
        Event, EventOutcome, FrameOutcome, Invalidation, LifecycleState, PointerButton, Runtime,
        TickOutcome,
    },
    text, typography, vertical_scroll,
    widgets::{BuildContext, Button, Column, Signal, Text, WidgetKey, reveal, sized_box},
};

const INCREMENT: ButtonId = ButtonId(1);
const SCROLLED: ButtonId = ButtonId(1);
const FOOTER: ButtonId = ButtonId(2);
const INK: Color = Color(255, 255, 255);
const ACTION: Color = Color(30, 70, 120);

struct CounterApp {
    count: u32,
    builds: std::cell::Cell<usize>,
    pauses: std::cell::Cell<usize>,
    resumes: std::cell::Cell<usize>,
    terminations: std::cell::Cell<usize>,
}

impl Application for CounterApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        self.builds.set(self.builds.get() + 1);
        column([
            theme.text(format!("Clics: {}", self.count)),
            theme.filled_tonal_button(INCREMENT, "Incrementar"),
        ])
        .gap(6)
    }

    fn on_click(&mut self, id: ButtonId) {
        if id == INCREMENT {
            self.count += 1;
        }
    }

    fn on_pause(&mut self) {
        self.pauses.set(self.pauses.get() + 1);
    }

    fn on_resume(&mut self) {
        self.resumes.set(self.resumes.get() + 1);
    }

    fn on_terminate(&mut self) {
        self.terminations.set(self.terminations.get() + 1);
    }
}

fn counter_runtime() -> Runtime<CounterApp> {
    let config: AppConfig = "width = 160\nheight = 90\ntheme = light\nfont = roboto\nbackend = cpu"
        .parse()
        .unwrap();
    Runtime::new(
        config,
        CounterApp {
            count: 0,
            builds: std::cell::Cell::new(0),
            pauses: std::cell::Cell::new(0),
            resumes: std::cell::Cell::new(0),
            terminations: std::cell::Cell::new(0),
        },
    )
    .unwrap()
}

#[test]
fn initialization_renders_the_first_view() {
    let runtime = counter_runtime();

    assert_eq!(runtime.application().count, 0);
    assert_eq!(runtime.dimensions(), (160, 90));
    assert_eq!(runtime.config().dimensions(), (160, 90));

    let stats = runtime.frame().typography().cache_stats();
    assert!(stats.misses > 0, "initial render must rasterize glyphs");
    assert!(stats.entries > 0);
    assert!(
        runtime
            .frame()
            .pixels()
            .iter()
            .any(|&c| c != runtime.config().theme().colors.surface)
    );
}

#[test]
fn from_application_uses_the_application_config() {
    struct DefaultApp;

    impl Application for DefaultApp {
        fn build(&self, theme: &MaterialTheme) -> View {
            theme.text("Hola")
        }
    }

    let runtime = Runtime::from_application(DefaultApp).unwrap();
    assert_eq!(runtime.dimensions(), (640, 420));
}

#[test]
fn frame_and_glyph_cache_persist_between_renders() {
    let mut runtime = counter_runtime();

    let first = runtime.frame().typography().cache_stats();
    let pixels = runtime.frame().pixels().to_vec();

    // Resize forces execution (identical frames are reused
    // whole since 06C); glyphs must hit the cache.
    runtime.resize(120, 90).unwrap();
    runtime.render().unwrap();
    let second = runtime.frame().typography().cache_stats();
    assert_eq!(second.misses, first.misses, "re-render must hit the cache");
    assert!(second.hits > first.hits);
    assert_eq!(second.entries, first.entries);
    let _ = pixels;

    // Resize neither creates a new FontManager nor empties the cache.
    runtime.resize(120, 90).unwrap();
    runtime.render().unwrap();
    let third = runtime.frame().typography().cache_stats();
    assert_eq!(third.misses, first.misses);
    assert_eq!(third.entries, first.entries);
}

#[test]
fn pointer_up_applies_click_rebuilds_and_reports_repaint() {
    let mut runtime = counter_runtime();
    let before = runtime.frame().pixels().to_vec();

    // The button occupies the lower zone (after the text and gap).
    assert!(runtime.pointer_down(20, 35));
    assert_eq!(runtime.pressed_button(), Some(INCREMENT));
    assert!(runtime.pointer_up(20, 35), "a completed press must repaint");
    assert_eq!(runtime.application().count, 1);
    assert_eq!(runtime.pressed_button(), None);

    runtime.render().unwrap();
    assert_ne!(
        runtime.frame().pixels(),
        before,
        "Clics: 0 -> Clics: 1 must change the painting"
    );

    // A release with no prior press applies no click.
    assert!(!runtime.pointer_up(20, 35));
    assert_eq!(runtime.application().count, 1);
}

#[test]
fn pointer_cancel_discards_the_press() {
    let mut runtime = counter_runtime();

    assert!(runtime.pointer_down(20, 35));
    assert!(runtime.pointer_cancel());
    assert_eq!(runtime.pressed_button(), None);
    assert!(!runtime.pointer_up(20, 35));
    assert_eq!(runtime.application().count, 0);
    assert!(!runtime.pointer_cancel());
}

struct ScrollApp;

impl Application for ScrollApp {
    fn build(&self, _theme: &MaterialTheme) -> View {
        column([
            text("A", INK),
            vertical_scroll(
                ScrollId(1),
                column([
                    text("B", INK),
                    text("C", INK),
                    button(SCROLLED, text("D", INK))
                        .padding(0)
                        .background(ACTION),
                ]),
            )
            .flex(1),
            button(FOOTER, text("E", INK)).padding(0),
        ])
    }
}

#[test]
fn scroll_moves_the_viewport_and_survives_repaint() {
    let config: AppConfig = "width = 24\nheight = 60\ntheme = light\nfont = roboto"
        .parse()
        .unwrap();
    let mut runtime = Runtime::new(config, ScrollApp).unwrap();

    assert!(!runtime.scroll_vertical(0, 10, 20));
    assert!(runtime.scroll_vertical(0, 20, 20));
    runtime.render().unwrap();

    let pixels = runtime.frame().pixels().to_vec();
    assert_eq!(pixels[31 * 24 + 4], ACTION);

    runtime.render().unwrap();
    assert_eq!(
        runtime.frame().pixels(),
        pixels,
        "scroll offset must persist between renders"
    );
}

#[test]
fn resize_and_density_keep_logical_measurement() {
    let mut runtime = counter_runtime();
    let logical = runtime.intrinsic_size().unwrap();

    runtime.resize_with_density(160, 90, 2).unwrap();
    assert_eq!(runtime.dimensions(), (160, 90));
    assert_eq!(runtime.pixel_dimensions(), (320, 180));
    assert_eq!(runtime.frame().pixels().len(), 320 * 180);
    assert_eq!(runtime.intrinsic_size().unwrap(), logical);

    runtime.render().unwrap();
    runtime.resize(80, 45).unwrap();
    assert_eq!(runtime.pixel_dimensions(), (160, 90));
    assert_eq!(runtime.intrinsic_size().unwrap(), logical);
}

struct MissingGlyphApp;

impl Application for MissingGlyphApp {
    fn build(&self, _theme: &MaterialTheme) -> View {
        typography("😀", TextStyle::new(16.0), Color(0, 0, 0))
    }
}

#[test]
fn missing_glyph_falls_back_to_notdef_instead_of_failing() {
    // TYP-01 (M00.1) supersedes the previous contract
    // (hard initialization error): an emoji missing from
    // Roboto now renders as .notdef and the frame presents.
    let config: AppConfig = "width = 80\nheight = 40".parse().unwrap();
    let mut runtime =
        Runtime::new(config, MissingGlyphApp).expect("missing glyph must not fail startup");
    runtime.render().unwrap();
    assert!(runtime.frame().frame_stats().draw_commands > 0);
}

struct FailingConfigApp;

impl Application for FailingConfigApp {
    fn config(&self) -> std::io::Result<AppConfig> {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "configuration boom",
        ))
    }

    fn build(&self, _theme: &MaterialTheme) -> View {
        text("Hola", Color(0, 0, 0))
    }
}

fn primary_down(x: usize, y: usize) -> Event {
    Event::PointerDown {
        button: PointerButton::Primary,
        pointer: kairux::runtime::PointerId::PRIMARY,
        device: kairux::runtime::PointerDevice::Mouse,
        time_us: 0,
        modifiers: Default::default(),
        x,
        y,
    }
}

fn primary_up(x: usize, y: usize) -> Event {
    Event::PointerUp {
        button: PointerButton::Primary,
        pointer: kairux::runtime::PointerId::PRIMARY,
        device: kairux::runtime::PointerDevice::Mouse,
        time_us: 0,
        modifiers: Default::default(),
        x,
        y,
    }
}

#[test]
fn dispatch_complete_click_rebuilds_once_and_never_renders_itself() {
    let mut runtime = counter_runtime();
    let before = runtime.frame().pixels().to_vec();

    let down = runtime.dispatch(primary_down(20, 35)).unwrap();
    assert_eq!(down, EventOutcome::new(true, false));
    assert_eq!(runtime.frame().pixels(), before, "dispatch must not render");

    let up = runtime.dispatch(primary_up(20, 35)).unwrap();
    assert_eq!(up, EventOutcome::new(true, true));
    assert_eq!(runtime.application().count, 1);
    assert_eq!(
        runtime.frame().pixels(),
        before,
        "rebuild must not render either; the host renders once"
    );

    runtime.render().unwrap();
    assert_ne!(runtime.frame().pixels(), before);

    // Releasing again with no press: nothing changes or rebuilds.
    let again = runtime.dispatch(primary_up(20, 35)).unwrap();
    assert_eq!(again, EventOutcome::new(false, false));
    assert_eq!(runtime.application().count, 1);
}

#[test]
fn dispatch_release_outside_repaints_without_click_or_rebuild() {
    let mut runtime = counter_runtime();
    let before = runtime.frame().pixels().to_vec();

    runtime.dispatch(primary_down(20, 35)).unwrap();
    let up = runtime.dispatch(primary_up(0, 0)).unwrap();

    // render_needed (pressed state clears) with no click:
    // render and rebuild are different things.
    assert_eq!(up, EventOutcome::new(true, false));
    assert_eq!(runtime.application().count, 0);

    runtime.render().unwrap();
    assert_eq!(
        runtime.frame().pixels(),
        before,
        "cancelled press must restore the initial painting"
    );
}

#[test]
fn dispatch_cancel_and_inactive_events() {
    let mut runtime = counter_runtime();

    // With no active interaction there is nothing to repaint or rebuild.
    assert_eq!(
        runtime
            .dispatch(Event::PointerCancel {
                pointer: kairux::runtime::PointerId::PRIMARY,
                time_us: 0
            })
            .unwrap(),
        EventOutcome::new(false, false)
    );
    assert_eq!(
        runtime.dispatch(primary_down(0, 0)).unwrap(),
        EventOutcome::new(false, false)
    );
    assert_eq!(
        runtime.dispatch(primary_up(20, 35)).unwrap(),
        EventOutcome::new(false, false)
    );
    assert_eq!(runtime.application().count, 0);

    runtime.dispatch(primary_down(20, 35)).unwrap();
    assert_eq!(
        runtime
            .dispatch(Event::PointerCancel {
                pointer: kairux::runtime::PointerId::PRIMARY,
                time_us: 0
            })
            .unwrap(),
        EventOutcome::new(true, false)
    );
    assert_eq!(runtime.pressed_button(), None);
    assert_eq!(runtime.application().count, 0);
    assert_eq!(
        runtime.dispatch(primary_up(20, 35)).unwrap(),
        EventOutcome::new(false, false)
    );
}

fn scroll_runtime() -> Runtime<ScrollApp> {
    let config: AppConfig = "width = 24\nheight = 60\ntheme = light\nfont = roboto"
        .parse()
        .unwrap();
    Runtime::new(config, ScrollApp).unwrap()
}

#[test]
fn dispatch_scroll_inside_and_outside_the_viewport() {
    let mut runtime = scroll_runtime();

    let outside = runtime
        .dispatch(Event::Scroll {
            x: 0,
            y: 10,
            delta: 20,
            horizontal_delta: 0,
        })
        .unwrap();
    assert_eq!(outside, EventOutcome::new(false, false));

    let inside = runtime
        .dispatch(Event::Scroll {
            x: 0,
            y: 20,
            delta: 20,
            horizontal_delta: 0,
        })
        .unwrap();
    assert_eq!(inside, EventOutcome::new(true, false));
    runtime.render().unwrap();
    assert_eq!(runtime.frame().pixels()[31 * 24 + 4], ACTION);

    // To the maximum and then no effect.
    assert!(
        runtime
            .dispatch(Event::Scroll {
                x: 0,
                y: 20,
                delta: 20,
                horizontal_delta: 0,
            })
            .unwrap()
            .render_needed
    );
    assert_eq!(
        runtime
            .dispatch(Event::Scroll {
                x: 0,
                y: 20,
                delta: 20,
                horizontal_delta: 0,
            })
            .unwrap(),
        EventOutcome::new(false, false)
    );
}

#[test]
fn dispatch_resize_density_and_invalid_values() {
    let mut runtime = counter_runtime();

    assert_eq!(
        runtime
            .dispatch(Event::Resize {
                width: 160,
                height: 90,
                density: 1.0
            })
            .unwrap(),
        EventOutcome::new(false, false),
        "same size needs no repaint"
    );
    assert_eq!(
        runtime
            .dispatch(Event::Resize {
                width: 120,
                height: 90,
                density: 1.0
            })
            .unwrap(),
        // KDX-R0.6: a changed viewport is reported but the root
        // rebuild is deferred to the next render() (no immediate
        // full-framebuffer clear, avoiding resize flicker).
        EventOutcome::new(true, false)
    );
    assert_eq!(runtime.dimensions(), (120, 90));

    assert!(
        runtime
            .dispatch(Event::Resize {
                width: 120,
                height: 90,
                density: 2.0
            })
            .unwrap()
            .render_needed
    );
    assert_eq!(runtime.pixel_dimensions(), (240, 180));

    // 3.0 is already a valid fractional density; 0.0 is not.
    let Err(error) = runtime.dispatch(Event::Resize {
        width: 120,
        height: 90,
        density: 0.0,
    }) else {
        panic!("invalid density must propagate an error");
    };
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(runtime.dimensions(), (120, 90));
    assert_eq!(runtime.pixel_dimensions(), (240, 180));
}

#[test]
fn dispatch_redraw_requested_only_asks_for_repaint() {
    let mut runtime = counter_runtime();
    let before = runtime.frame().pixels().to_vec();

    assert_eq!(
        runtime.dispatch(Event::RedrawRequested).unwrap(),
        EventOutcome::new(true, false)
    );
    assert_eq!(runtime.frame().pixels(), before);

    runtime.render().unwrap();
    assert_eq!(runtime.frame().pixels(), before);
    assert_eq!(runtime.application().count, 0);
}

#[test]
fn invalidation_starts_empty_and_flush_without_work_is_noop() {
    let mut runtime = counter_runtime();
    assert_eq!(runtime.pending_invalidation(), Invalidation::None);
    assert_eq!(runtime.application().builds.get(), 1, "initial build only");

    let hits = runtime.frame().typography().cache_stats().hits;
    runtime.flush().unwrap();
    assert_eq!(runtime.application().builds.get(), 1);
    assert_eq!(runtime.frame().typography().cache_stats().hits, hits);
}

#[test]
fn multiple_repaints_coalesce_into_a_single_render() {
    let mut runtime = counter_runtime();

    // Hit cost of exactly one render (with content
    // change: identical frames are reused without
    // executing since 06C).
    runtime.application_mut().count += 1;
    let before = runtime.frame().typography().cache_stats().hits;
    runtime.rebuild().unwrap();
    let one_render = runtime.frame().typography().cache_stats().hits - before;
    assert!(one_render > 0);

    runtime.request_redraw();
    runtime.request_redraw();
    runtime.request_redraw();
    assert_eq!(runtime.pending_invalidation(), Invalidation::Paint);

    runtime.application_mut().count += 1;
    runtime.invalidate();
    let builds_before_flush = runtime.application().builds.get();
    let before = runtime.frame().typography().cache_stats().hits;
    runtime.flush().unwrap();
    assert_eq!(
        runtime.frame().typography().cache_stats().hits - before,
        one_render,
        "three redraw requests must render exactly once"
    );
    assert_eq!(
        runtime.application().builds.get(),
        builds_before_flush + 1,
        "coalesced flush rebuilds exactly once"
    );
    assert_eq!(runtime.pending_invalidation(), Invalidation::None);
}

#[test]
fn multiple_invalidations_coalesce_into_one_rebuild_and_render() {
    let mut runtime = counter_runtime();

    let before = runtime.frame().typography().cache_stats().hits;
    runtime.render().unwrap();
    let one_render = runtime.frame().typography().cache_stats().hits - before;

    // Paint and Rebuild in any order keep Rebuild.
    runtime.request_redraw();
    runtime.invalidate();
    runtime.request_redraw();
    runtime.invalidate();
    assert_eq!(runtime.pending_invalidation(), Invalidation::Rebuild);

    let before = runtime.frame().typography().cache_stats().hits;
    runtime.flush().unwrap();
    assert_eq!(
        runtime.application().builds.get(),
        2,
        "initial build + one coalesced rebuild"
    );
    assert_eq!(
        runtime.frame().typography().cache_stats().hits - before,
        one_render,
        "coalesced flush must render exactly once"
    );
    assert_eq!(runtime.pending_invalidation(), Invalidation::None);
}

struct StatefulApp {
    counter: State<u32>,
}

impl Application for StatefulApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        theme.text(format!("Valor: {}", self.counter.get()))
    }
}

#[test]
fn state_changes_drive_invalidation_only_when_they_change() {
    let config: AppConfig = "width = 160\nheight = 60".parse().unwrap();
    let mut runtime = Runtime::new(
        config,
        StatefulApp {
            counter: State::new(0),
        },
    )
    .unwrap();

    // Same value: State::set returns false and does not invalidate.
    assert!(!runtime.update(|app| app.counter.set(0)).unwrap());
    assert_eq!(runtime.pending_invalidation(), Invalidation::None);

    // Real change: Rebuild is requested and flush applies it once.
    assert!(runtime.update(|app| app.counter.set(7)).unwrap());
    assert_eq!(runtime.pending_invalidation(), Invalidation::Rebuild);
    runtime.flush().unwrap();
    assert_eq!(runtime.pending_invalidation(), Invalidation::None);

    assert!(runtime.update(|app| app.counter.update(|v| v + 1)).unwrap());
    assert_eq!(*runtime.application().counter.get(), 8);
    runtime.flush().unwrap();
}

#[test]
fn direct_application_mutation_does_not_invalidate_by_itself() {
    let mut runtime = counter_runtime();

    runtime.application_mut().count = 9;
    assert_eq!(
        runtime.pending_invalidation(),
        Invalidation::None,
        "application_mut() is not reactive on its own"
    );

    runtime.invalidate();
    runtime.flush().unwrap();
    assert_eq!(runtime.application().count, 9);
}

struct ToggleApp {
    broken: bool,
    builds: std::cell::Cell<usize>,
}

impl Application for ToggleApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        theme.text("Hola")
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        self.builds.set(self.builds.get() + 1);
        if self.broken {
            // Real build failure (duplicate state claim):
            // the pre-M00.1 version of this fixture broke
            // via the emoji MissingGlyph hard error that
            // TYP-01 removed.
            let key = WidgetKey::new("toggle", "dup");
            let _ = ctx.state::<u32>(&key, || 0);
            let _ = ctx.state::<u32>(&key, || 0);
        }
        theme.text("Hola")
    }
}

#[test]
fn failed_flush_preserves_the_pending_rebuild() {
    let config: AppConfig = "width = 120\nheight = 50".parse().unwrap();
    let mut runtime = Runtime::new(
        config,
        ToggleApp {
            broken: false,
            builds: std::cell::Cell::new(0),
        },
    )
    .unwrap();
    assert_eq!(runtime.application().builds.get(), 1);

    runtime
        .update(|app| {
            app.broken = true;
            true
        })
        .unwrap();
    assert_eq!(runtime.pending_invalidation(), Invalidation::Rebuild);
    assert!(runtime.flush().is_err());
    assert_eq!(
        runtime.pending_invalidation(),
        Invalidation::Rebuild,
        "a failed flush must not lose the pending work"
    );

    runtime.application_mut().broken = false;
    runtime.flush().unwrap();
    assert_eq!(runtime.pending_invalidation(), Invalidation::None);
    assert_eq!(
        runtime.application().builds.get(),
        3,
        "failed attempt + successful retry, documented rebuild repetition"
    );
}

#[test]
fn dispatch_click_satisfies_pending_rebuild_without_rebuilding_again() {
    let mut runtime = counter_runtime();

    runtime.application_mut().count += 1;
    let before = runtime.frame().typography().cache_stats().hits;
    runtime.rebuild().unwrap();
    let one_render = runtime.frame().typography().cache_stats().hits - before;
    runtime.application_mut().count -= 1;

    runtime.invalidate();
    assert_eq!(runtime.pending_invalidation(), Invalidation::Rebuild);

    runtime.dispatch(primary_down(20, 35)).unwrap();
    let up = runtime.dispatch(primary_up(20, 35)).unwrap();
    assert_eq!(up, EventOutcome::new(true, true));
    assert_eq!(runtime.application().count, 1);
    assert_eq!(
        runtime.pending_invalidation(),
        Invalidation::Paint,
        "immediate rebuild satisfies Rebuild, leaving only the render"
    );

    let builds = runtime.application().builds.get();
    let before = runtime.frame().typography().cache_stats();
    runtime.flush().unwrap();
    assert_eq!(
        runtime.application().builds.get(),
        builds,
        "flush must not rebuild again"
    );
    // Total requests (hits+misses) of one render: the new
    // digit is a miss on this first render, the rest hits.
    // (If the tree was already the last executed one, flush
    // reuses it without executing: also "exactly once".)
    let after = runtime.frame().typography().cache_stats();
    let delta = (after.hits - before.hits) + (after.misses - before.misses);
    assert!(
        delta == one_render || runtime.frame().frame_stats().reused_frame,
        "flush renders exactly once (delta={delta}, one_render={one_render})"
    );
    assert_eq!(runtime.pending_invalidation(), Invalidation::None);
}

#[test]
fn lifecycle_starts_active_and_transitions_are_idempotent() {
    let mut runtime = counter_runtime();
    assert_eq!(runtime.lifecycle_state(), LifecycleState::Active);
    assert!(runtime.is_active());

    runtime.pause().unwrap();
    assert_eq!(runtime.lifecycle_state(), LifecycleState::Suspended);
    assert!(!runtime.is_active());
    runtime.pause().unwrap();
    assert_eq!(runtime.application().pauses.get(), 1, "pause callback once");

    runtime.resume().unwrap();
    assert_eq!(runtime.lifecycle_state(), LifecycleState::Active);
    runtime.resume().unwrap();
    assert_eq!(
        runtime.application().resumes.get(),
        1,
        "resume callback once"
    );

    runtime.terminate().unwrap();
    assert_eq!(runtime.lifecycle_state(), LifecycleState::Terminated);
    runtime.terminate().unwrap();
    assert_eq!(
        runtime.application().terminations.get(),
        1,
        "terminate callback exactly once"
    );

    // Terminated is final: nothing reactivates it or applies work.
    assert_eq!(
        runtime.pause().unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
    assert_eq!(
        runtime.resume().unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
    assert_eq!(
        runtime.render().unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
    assert_eq!(
        runtime.flush().unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
    assert!(
        runtime
            .update(|app| {
                app.count = 42;
                true
            })
            .is_err()
    );
    assert_eq!(
        runtime.application().count,
        0,
        "closure must not run when terminated"
    );
    assert_eq!(runtime.lifecycle_state(), LifecycleState::Terminated);
    // Resources stay alive in the terminated runtime.
    assert_eq!(runtime.dimensions(), (160, 90));
    assert!(!runtime.frame().pixels().is_empty());
    assert!(runtime.frame().typography().cache_stats().entries > 0);
}

#[test]
fn pause_cancels_the_press_and_blocks_input_and_render() {
    let mut runtime = counter_runtime();

    runtime.dispatch(primary_down(20, 35)).unwrap();
    assert_eq!(runtime.pressed_button(), Some(INCREMENT));

    runtime.pause().unwrap();
    assert_eq!(runtime.pressed_button(), None, "pause cancels the press");

    // Direct methods and dispatch ignore suspended input.
    assert!(!runtime.pointer_down(20, 35));
    assert!(!runtime.pointer_up(20, 35));
    assert!(!runtime.scroll_vertical(0, 20, 5));
    assert_eq!(
        runtime.dispatch(primary_down(20, 35)).unwrap(),
        EventOutcome::default()
    );
    assert_eq!(
        runtime.dispatch(primary_up(20, 35)).unwrap(),
        EventOutcome::default()
    );
    assert_eq!(runtime.application().count, 0);

    // Suspended flush is a no-op; explicit render/rebuild are errors.
    let hits = runtime.frame().typography().cache_stats().hits;
    runtime.flush().unwrap();
    assert_eq!(runtime.frame().typography().cache_stats().hits, hits);
    assert_eq!(
        runtime.render().unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
    assert_eq!(
        runtime.rebuild().unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
}

#[test]
fn invalidations_during_suspension_survive_resume_as_one_flush() {
    let mut runtime = counter_runtime();
    let misses_before = runtime.frame().typography().cache_stats().misses;

    runtime.pause().unwrap();
    runtime.invalidate();
    runtime.request_redraw();
    runtime.invalidate();
    assert_eq!(runtime.pending_invalidation(), Invalidation::Rebuild);

    runtime.flush().unwrap();
    assert_eq!(runtime.pending_invalidation(), Invalidation::Rebuild);
    assert_eq!(
        runtime.application().builds.get(),
        1,
        "no work while suspended"
    );

    runtime.resume().unwrap();
    assert_eq!(
        runtime.application().builds.get(),
        1,
        "resume alone rebuilds nothing"
    );
    runtime.flush().unwrap();
    assert_eq!(runtime.application().builds.get(), 2, "exactly one rebuild");
    assert_eq!(runtime.pending_invalidation(), Invalidation::None);
    assert_eq!(
        runtime.frame().typography().cache_stats().misses,
        misses_before,
        "cache survives suspension and resume"
    );
}

#[test]
fn resize_while_suspended_rebuilds_once_on_resume() {
    // M06.6: geometry changes during suspension must merge a
    // Rebuild (the root was built against the old viewport),
    // not a Paint — otherwise resume presents the stale root
    // measured at the new size.
    let mut runtime = counter_runtime();
    assert_eq!(runtime.application().builds.get(), 1);

    runtime.pause().unwrap();
    runtime.resize_physical_with_density(320, 180, 1.0).unwrap();
    assert_eq!(
        runtime.pending_invalidation(),
        Invalidation::Rebuild,
        "suspended resize merges Rebuild"
    );
    assert_eq!(
        runtime.application().builds.get(),
        1,
        "nothing builds while suspended"
    );

    runtime.resume().unwrap();
    assert_eq!(
        runtime.application().builds.get(),
        1,
        "resume alone builds nothing"
    );
    runtime.flush().unwrap();
    assert_eq!(
        runtime.application().builds.get(),
        2,
        "exactly one rebuild on resume"
    );
    assert_eq!(runtime.pending_invalidation(), Invalidation::None);
    assert_eq!(runtime.dimensions(), (320, 180));
}

#[test]
fn lifecycle_events_dispatch_like_the_methods() {
    let mut runtime = counter_runtime();

    runtime.dispatch(primary_down(20, 35)).unwrap();
    let suspended = runtime.dispatch(Event::Suspended).unwrap();
    assert_eq!(suspended, EventOutcome::default());
    assert_eq!(runtime.lifecycle_state(), LifecycleState::Suspended);
    assert_eq!(runtime.pressed_button(), None, "suspend cancels the press");
    assert_eq!(runtime.application().pauses.get(), 1);

    // Resumed with no pending work requests no render.
    let resumed = runtime.dispatch(Event::Resumed).unwrap();
    assert_eq!(resumed, EventOutcome::new(false, false));
    assert_eq!(runtime.application().resumes.get(), 1);

    // With pending work, Resumed announces it for flush.
    runtime.pause().unwrap();
    runtime.invalidate();
    let resumed = runtime.dispatch(Event::Resumed).unwrap();
    assert_eq!(resumed, EventOutcome::new(true, false));
    runtime.flush().unwrap();
    assert_eq!(runtime.pending_invalidation(), Invalidation::None);

    let closed = runtime.dispatch(Event::CloseRequested).unwrap();
    assert_eq!(closed, EventOutcome::default());
    assert_eq!(runtime.lifecycle_state(), LifecycleState::Terminated);
    assert_eq!(runtime.application().terminations.get(), 1);
    assert!(runtime.dispatch(Event::RedrawRequested).is_err());
    assert!(runtime.dispatch(Event::Resumed).is_err());
}

#[test]
fn resize_while_suspended_becomes_pending_rebuild() {
    let mut runtime = counter_runtime();

    runtime.pause().unwrap();
    let outcome = runtime
        .dispatch(Event::Resize {
            width: 120,
            height: 90,
            density: 1.0,
        })
        .unwrap();
    assert_eq!(
        outcome,
        EventOutcome::default(),
        "no render while suspended"
    );
    assert_eq!(runtime.dimensions(), (120, 90));
    // M06.6: the root was built against the old viewport, so
    // a suspended resize merges Rebuild, not Paint.
    assert_eq!(runtime.pending_invalidation(), Invalidation::Rebuild);

    let resumed = runtime.dispatch(Event::Resumed).unwrap();
    assert!(resumed.render_needed);
    runtime.flush().unwrap();
    assert_eq!(runtime.pending_invalidation(), Invalidation::None);
    assert_eq!(
        runtime.application().builds.get(),
        2,
        "resume flush rebuilds the root at the new viewport"
    );
}

struct AnimatedApp {
    transition: Transition,
    builds: std::cell::Cell<usize>,
}

impl Application for AnimatedApp {
    fn build(&self, theme: &MaterialTheme) -> View {
        self.builds.set(self.builds.get() + 1);
        column([
            theme.text("Animación"),
            reveal(
                self.transition.value(),
                sized_box(Some(60), Some(12), None).background(Color(200, 30, 30)),
            ),
            theme.filled_tonal_button(INCREMENT, "Animar"),
        ])
        .gap(6)
    }

    fn on_click(&mut self, id: ButtonId) {
        if id == INCREMENT {
            self.transition.retarget(u16::MAX, 1000);
        }
    }

    fn tick(&mut self, elapsed: std::time::Duration) -> TickOutcome {
        let before = self.transition.value();
        let millis = u32::try_from(elapsed.as_millis()).unwrap_or(u32::MAX);
        let active = self.transition.advance(millis);
        let value = self.transition.value();
        TickOutcome::new(value != before, active && value != u16::MAX)
    }
}

fn animated_runtime() -> Runtime<AnimatedApp> {
    let config: AppConfig =
        "width = 200\nheight = 120\ntheme = light\nfont = roboto\nbackend = cpu"
            .parse()
            .unwrap();
    Runtime::new(
        config,
        AnimatedApp {
            transition: Transition::new(0),
            builds: std::cell::Cell::new(0),
        },
    )
    .unwrap()
}

#[test]
fn tick_advances_transition_and_stops_without_extra_frames() {
    use std::time::{Duration, Instant};

    let base = Instant::now();
    let mut runtime = animated_runtime();
    assert_eq!(runtime.frame_wait(base), None, "no work yet");

    runtime.dispatch(primary_down(20, 40)).unwrap();
    let up = runtime.dispatch(primary_up(20, 40)).unwrap();
    assert!(up.rebuilt);
    runtime.render().unwrap();

    // First tick: time reference, discovers the animation.
    let first = runtime.tick(base).unwrap();
    assert!(first.needs_next_frame);
    assert!(!first.rendered);
    assert!(runtime.frame_wait(base).is_some());

    let at100 = runtime.tick(base + Duration::from_millis(100)).unwrap();
    assert_eq!(at100, FrameOutcome::new(true, true, true));
    let v100 = runtime.application().transition.value();
    assert!(v100 > 0 && v100 < u16::MAX);
    let pixels100 = runtime.frame().pixels().to_vec();

    let at200 = runtime.tick(base + Duration::from_millis(200)).unwrap();
    assert!(at200.rendered && at200.needs_next_frame);
    let v200 = runtime.application().transition.value();
    assert!(v200 > v100 && v200 < u16::MAX);

    let done = runtime.tick(base + Duration::from_millis(1200)).unwrap();
    assert_eq!(done, FrameOutcome::new(true, true, false));
    assert_eq!(runtime.application().transition.value(), u16::MAX);
    assert_ne!(runtime.frame().pixels(), pixels100);

    let extra = runtime.tick(base + Duration::from_millis(2000)).unwrap();
    assert_eq!(extra, FrameOutcome::new(false, false, false));
    assert_eq!(runtime.frame_wait(base + Duration::from_millis(2000)), None);
}

#[test]
fn suspension_freezes_animation_without_temporal_jump() {
    use std::time::{Duration, Instant};

    let base = Instant::now();
    let mut runtime = animated_runtime();
    runtime.dispatch(primary_down(20, 40)).unwrap();
    runtime.dispatch(primary_up(20, 40)).unwrap();
    runtime.render().unwrap();
    runtime.tick(base).unwrap();
    runtime.tick(base + Duration::from_millis(100)).unwrap();
    let frozen = runtime.application().transition.value();
    assert!(frozen > 0 && frozen < u16::MAX);

    runtime.pause().unwrap();
    let suspended = runtime.tick(base + Duration::from_millis(5000)).unwrap();
    assert_eq!(suspended, FrameOutcome::new(false, false, true));
    assert_eq!(runtime.application().transition.value(), frozen);
    assert_eq!(runtime.frame_wait(base + Duration::from_millis(5000)), None);

    runtime.resume().unwrap();
    let resumed = runtime.tick(base + Duration::from_millis(5100)).unwrap();
    assert!(resumed.rendered && resumed.needs_next_frame);
    let after = runtime.application().transition.value();
    assert!(
        after > frozen && after < u16::MAX,
        "progress continues without the suspended gap"
    );
}

#[test]
fn scheduler_rate_validation_and_terminated_tick() {
    let mut runtime = counter_runtime();
    assert_eq!(
        runtime.scheduler().interval(),
        std::time::Duration::from_secs(1) / 60
    );
    assert!(runtime.set_target_frame_rate(0).is_err());
    assert_eq!(
        runtime.scheduler().interval(),
        std::time::Duration::from_secs(1) / 60,
        "invalid rate must not change the interval"
    );
    runtime.set_target_frame_rate(120).unwrap();
    assert_eq!(
        runtime.scheduler().interval(),
        std::time::Duration::from_secs(1) / 120
    );

    runtime.terminate().unwrap();
    assert!(runtime.tick(std::time::Instant::now()).is_err());
    assert!(runtime.set_target_frame_rate(60).is_err());
}

#[test]
fn dispatch_resize_fractional_density_and_legacy_rejection() {
    let mut runtime = counter_runtime();
    let logical = runtime.intrinsic_size().unwrap();

    // The legacy integer method still accepts only 1|2.
    assert!(runtime.resize_with_density(160, 90, 3).is_err());
    assert_eq!(runtime.dimensions(), (160, 90));
    assert_eq!(runtime.pixel_dimensions(), (160, 90));

    let outcome = runtime
        .dispatch(Event::Resize {
            width: 160,
            height: 90,
            density: 2.75,
        })
        .unwrap();
    // Density changed (pixel dims changed): reported, root rebuild
    // deferred to next render (KDX-R0.6 semantics, no immediate
    // full-framebuffer clear).
    assert_eq!(outcome, EventOutcome::new(true, false));
    assert_eq!(runtime.dimensions(), (160, 90), "logical size unchanged");
    assert_eq!(runtime.pixel_dimensions(), (440, 248)); // 90*2.75=247.5 -> 248
    assert_eq!(runtime.intrinsic_size().unwrap(), logical);

    // Repeating the same fractional density is not a change.
    let again = runtime
        .dispatch(Event::Resize {
            width: 160,
            height: 90,
            density: 2.75,
        })
        .unwrap();
    assert_eq!(again, EventOutcome::new(false, false));

    runtime.render().unwrap();
    assert!(
        runtime
            .frame()
            .pixels()
            .iter()
            .any(|&c| c != Color(241, 244, 240))
    );
}

#[test]
fn config_errors_propagate_from_application() {
    let Err(error) = Runtime::from_application(FailingConfigApp) else {
        panic!("failing config must propagate");
    };
    assert!(error.to_string().contains("configuration boom"));
}

#[test]
fn frame_interval_setter_governs_pacing() {
    use std::time::{Duration, Instant};

    let mut runtime = animated_runtime();
    // 120 Hz target interval.
    runtime.set_frame_interval(Duration::from_secs(1) / 120);
    assert_eq!(runtime.frame_interval(), Duration::from_secs(1) / 120);

    runtime.dispatch(primary_down(20, 40)).unwrap();
    runtime.dispatch(primary_up(20, 40)).unwrap();
    runtime.render().unwrap();
    // TST-F1: anchor the synthetic grid after the real
    // render above, so creation/render time under load can
    // never skew the tick offsets below.
    let base = Instant::now();
    let first = runtime.tick(base).unwrap();
    assert!(first.needs_next_frame);
    // A rendered tick re-anchors the grid: the next wait
    // fits inside one 120 Hz interval.
    let rendered = runtime.tick(base + Duration::from_millis(100)).unwrap();
    assert!(rendered.rendered);
    let wait = runtime
        .frame_wait(base + Duration::from_millis(100))
        .expect("animation due soon");
    assert!(
        wait <= Duration::from_secs(1) / 120 + Duration::from_millis(1),
        "wait {wait:?} must fit the 120 Hz interval"
    );
    // Not due 4 ms after the rendered tick; due on the grid
    // by +20 ms (residual preserved, never a catch-up burst:
    // at most one render per tick).
    let early = runtime.tick(base + Duration::from_millis(104)).unwrap();
    assert!(!early.rendered, "no frame before the interval elapses");
    let due = runtime.tick(base + Duration::from_millis(120)).unwrap();
    assert!(due.rendered, "frame due after the 120 Hz interval");
}

#[test]
fn periodic_ticks_opt_in_wakes_the_host() {
    use std::time::{Duration, Instant};
    // An app that wants periodic ticks (06F dashboard-style)
    // gets frame waits even with no animation or invalidation;
    // a static app gets none (host blocks indefinitely).
    struct PeriodicApp;
    impl kairux::app::Application for PeriodicApp {
        fn build(&self, theme: &MaterialTheme) -> View {
            theme.text("periodic")
        }
        fn tick(&mut self, _elapsed: Duration) -> TickOutcome {
            TickOutcome::new(false, true)
        }
        fn wants_periodic_ticks(&self) -> bool {
            true
        }
    }
    let config: AppConfig = "width = 200\nheight = 120\ntheme = light\nfont = roboto"
        .parse()
        .unwrap();
    let mut runtime = Runtime::new(config, PeriodicApp).unwrap();
    let base = Instant::now();
    assert!(
        runtime.frame_wait(base).is_some(),
        "periodic opt-in must schedule a wakeup before any tick"
    );
    let outcome = runtime.tick(base).unwrap();
    assert!(outcome.needs_next_frame);
    assert!(!outcome.rendered, "unchanged tick renders nothing");
    assert!(runtime.frame_wait(base).is_some());

    let idle = animated_runtime();
    assert_eq!(
        idle.frame_wait(base),
        None,
        "static app (no opt-in) must not wake the host"
    );
}

#[test]
fn idle_due_tick_advances_the_frame_grid() {
    use std::time::{Duration, Instant};
    // KDX-R0.5: a periodic-tick app whose tick changes nothing
    // must not leave `frame_wait` at zero after a due slot:
    // hosts poll with that timeout, so a permanently overdue
    // grid busy-loops `tick` at ~100% of one core even though
    // nothing renders. The due-but-idle tick advances the
    // grid by one slot (missed slots skipped, never burst).
    struct PeriodicApp;
    impl kairux::app::Application for PeriodicApp {
        fn build(&self, theme: &MaterialTheme) -> View {
            theme.text("periodic")
        }
        fn tick(&mut self, _elapsed: Duration) -> TickOutcome {
            TickOutcome::new(false, true)
        }
        fn wants_periodic_ticks(&self) -> bool {
            true
        }
    }
    let config: AppConfig = "width = 200\nheight = 120\ntheme = light\nfont = roboto"
        .parse()
        .unwrap();
    let mut runtime = Runtime::new(config, PeriodicApp).unwrap();
    let base = Instant::now();

    let idle_due = runtime.tick(base + Duration::from_millis(50)).unwrap();
    assert!(!idle_due.rendered, "unchanged idle tick renders nothing");
    assert!(idle_due.needs_next_frame);

    let wait = runtime
        .frame_wait(base + Duration::from_millis(51))
        .expect("periodic app keeps scheduling wakeups");
    assert!(
        wait > Duration::from_millis(5),
        "frame_wait must pace to the next grid slot, got {wait:?} (busy loop if zero)"
    );
    assert!(
        wait <= Duration::from_secs(1) / 60 + Duration::from_millis(2),
        "wait {wait:?} must fit one 60 Hz interval"
    );

    let early = runtime.tick(base + Duration::from_millis(55)).unwrap();
    assert!(!early.rendered, "no frame before the next slot is due");
}

struct EpochApp {
    poked: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: std::sync::Arc<std::sync::Mutex<Option<Signal<i32>>>>,
}

impl Application for EpochApp {
    fn build(&self, _theme: &MaterialTheme) -> View {
        Column::new().build()
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        let signal = ctx.signal(&WidgetKey::new("epoch", "sig"), || 0);
        let value = ctx.observe(&signal);
        *self.handle.lock().unwrap() = Some(signal.clone());
        if self.poked.swap(false, std::sync::atomic::Ordering::SeqCst) {
            // Mid-build set, after this build already read
            // the signal: the new value is NOT satisfied by
            // the in-flight build (RT-01).
            signal.set(1);
        }
        Text::new(format!("v={value}"))
            .color(theme.colors.on_surface)
            .build()
    }
}

#[test]
fn mid_build_signal_set_survives_the_flush_clear() {
    // RT-01 (M00.1): the pending slot had no epoch, so
    // flush cleared the invalidation merged during its own
    // rebuild and the mid-build set never re-rendered.
    let config: AppConfig =
        "width = 200\nheight = 120\ntheme = light\nfont = roboto\nbackend = cpu"
            .parse()
            .unwrap();
    let mut runtime = Runtime::new(
        config,
        EpochApp {
            poked: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            handle: std::sync::Arc::new(std::sync::Mutex::new(None)),
        },
    )
    .unwrap();
    runtime.render().unwrap();
    let label = |runtime: &Runtime<EpochApp>| {
        runtime
            .semantics_tree()
            .iter()
            .find_map(|n| n.label.clone())
            .unwrap_or_default()
    };
    assert_eq!(label(&runtime), "v=0");

    // Arm the mid-build set, then invalidate from outside.
    runtime
        .application()
        .poked
        .store(true, std::sync::atomic::Ordering::SeqCst);
    runtime
        .application()
        .handle
        .lock()
        .unwrap()
        .clone()
        .expect("signal claimed at startup")
        .set(5);
    runtime.flush().unwrap();
    assert_eq!(
        label(&runtime),
        "v=5",
        "first flush shows the observed value"
    );

    // The mid-build set(1) must have survived the flush
    // clear: one more flush rebuilds and shows it.
    runtime.flush().unwrap();
    assert_eq!(
        label(&runtime),
        "v=1",
        "mid-build invalidation must not be erased by the consuming flush"
    );
}

/// RT-17: a failing second rebuild pass must leave the
/// previously applied root (and registries) untouched, and
/// the diagnostics snapshot must report the real retained
/// state count (the store is no longer emptied before the
/// snapshot is taken).
#[test]
fn failing_second_pass_leaves_applied_root() {
    use std::sync::{Arc, Mutex};

    struct StagedApp {
        retained_seen: Arc<Mutex<Vec<usize>>>,
    }

    impl Application for StagedApp {
        fn build(&self, _theme: &MaterialTheme) -> View {
            Column::new().build()
        }

        fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
            self.retained_seen
                .lock()
                .unwrap()
                .push(ctx.diagnostics().retained_states);
            let counter_key = WidgetKey::new("rt17", "counter");
            let build_no = {
                let counter = ctx.state::<u32>(&counter_key, || 0);
                *counter += 1;
                *counter
            };
            if build_no == 1 {
                // Initial applied build: a focus destination
                // the test focuses, plus an ordinary label.
                ctx.register_focus(&WidgetKey::new("rt17", "victim"), true, None);
                Text::new("root-v1").build()
            } else if build_no == 2 {
                // First pass of the manual rebuild: the victim
                // destination disappears, releasing focus and
                // forcing a second pass.
                Text::new("root-v2").build()
            } else {
                // Second pass fails the whole build with a
                // duplicate claim.
                let dup = WidgetKey::new("rt17", "dup");
                ctx.state::<u32>(&dup, || 0);
                ctx.state::<u32>(&dup, || 0);
                Text::new("root-v3").build()
            }
        }
    }

    let retained_seen = Arc::new(Mutex::new(Vec::new()));
    let app_config: AppConfig =
        "width = 160\nheight = 90\ntheme = light\nfont = roboto\nbackend = cpu"
            .parse()
            .unwrap();
    let mut runtime = Runtime::new(
        app_config,
        StagedApp {
            retained_seen: retained_seen.clone(),
        },
    )
    .unwrap();
    let victim = WidgetKey::new("rt17", "victim");
    assert!(runtime.request_focus(&victim).unwrap());
    let result = runtime.rebuild();
    assert!(
        result.is_err(),
        "second pass must fail the rebuild: {result:?}"
    );
    runtime.render().unwrap();
    let labels: Vec<String> = runtime
        .semantics_tree()
        .iter()
        .filter_map(|node| node.label.clone())
        .collect();
    assert!(
        labels.iter().any(|label| label == "root-v1"),
        "applied root must survive the failed second pass: {labels:?}"
    );
    assert!(
        !labels.iter().any(|label| label == "root-v2"),
        "staged first pass must not leak into the applied root: {labels:?}"
    );
    let seen = retained_seen.lock().unwrap();
    assert!(
        seen.iter().skip(1).all(|count| *count >= 1),
        "retained_states must report claimed states after the first build: {seen:?}"
    );
}

/// RT-10: one PointerDown that both invokes a pointer
/// binding and focuses its associated destination must
/// coalesce into exactly one root rebuild.
#[test]
fn pointer_down_coalesces_to_one_rebuild() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CoalesceApp {
        builds: Arc<AtomicUsize>,
    }

    impl Application for CoalesceApp {
        fn build(&self, _theme: &MaterialTheme) -> View {
            Column::new().build()
        }

        fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
            self.builds.fetch_add(1, Ordering::SeqCst);
            let pointer_key = WidgetKey::new("rt10", "pointer-state");
            ctx.state::<u32>(&pointer_key, || 0);
            ctx.bind_pointer(
                ButtonId(7),
                pointer_key,
                |state: &mut u32, _sample: &kairux::widgets::PointerSample| {
                    *state += 1;
                    true
                },
            );
            ctx.register_focus(&WidgetKey::new("rt10", "dest"), true, Some(ButtonId(7)));
            Column::new()
                .child(Button::new("target").id(ButtonId(7)))
                .build()
        }
    }

    let builds = Arc::new(AtomicUsize::new(0));
    let app_config: AppConfig =
        "width = 320\nheight = 240\ntheme = light\nfont = roboto\nbackend = cpu"
            .parse()
            .unwrap();
    let mut runtime = Runtime::new(
        app_config,
        CoalesceApp {
            builds: builds.clone(),
        },
    )
    .unwrap();
    runtime.render().unwrap();
    let node = runtime
        .semantics_tree()
        .iter()
        .find(|node| node.button_id == Some(ButtonId(7)))
        .expect("target button");
    let (cx, cy) = (
        (node.bounds.0 + node.bounds.2 / 2.0) as usize,
        (node.bounds.1 + node.bounds.3 / 2.0) as usize,
    );
    builds.store(0, Ordering::SeqCst);
    assert!(runtime.pointer_down(cx, cy));
    assert_eq!(
        builds.load(Ordering::SeqCst),
        1,
        "one PointerDown must rebuild exactly once"
    );
    assert_eq!(
        runtime.focused_widget(),
        Some(&WidgetKey::new("rt10", "dest")),
        "focus association still applied"
    );
}

/// RT-22 stage 1: effective signal changes are captured as
/// dirty identities and snapshotted into the next build;
/// the following rebuild starts from an empty snapshot.
#[test]
fn dirty_capture_from_observe() {
    use std::sync::{Arc, Mutex};

    struct DirtyApp {
        dirty_seen: Arc<Mutex<Vec<usize>>>,
    }

    impl Application for DirtyApp {
        fn build(&self, _theme: &MaterialTheme) -> View {
            Column::new().build()
        }

        fn build_with_context(&self, _theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
            self.dirty_seen
                .lock()
                .unwrap()
                .push(ctx.dirty_signal_count());
            let signal = ctx.signal::<u32>(&WidgetKey::new("rt22", "sig"), || 10);
            let value = ctx.observe(&signal);
            Text::new(format!("v={value}")).build()
        }
    }

    let dirty_seen = Arc::new(Mutex::new(Vec::new()));
    let app_config: AppConfig =
        "width = 320\nheight = 240\ntheme = light\nfont = roboto\nbackend = cpu"
            .parse()
            .unwrap();
    let mut runtime = Runtime::new(
        app_config,
        DirtyApp {
            dirty_seen: dirty_seen.clone(),
        },
    )
    .unwrap();
    runtime.render().unwrap();
    let signal = runtime
        .widget_state::<Signal<u32>>(&WidgetKey::new("rt22", "sig"))
        .expect("claimed signal")
        .clone();
    signal.set(20);
    runtime.flush().unwrap();
    runtime.invalidate();
    runtime.flush().unwrap();
    let seen = dirty_seen.lock().unwrap();
    assert_eq!(seen.first(), Some(&0), "first build starts clean: {seen:?}");
    assert!(
        seen.get(1).is_some_and(|count| *count >= 1),
        "change must be captured dirty for the next build: {seen:?}"
    );
    assert_eq!(
        seen.get(2),
        Some(&0),
        "snapshot is consumed by the rebuild: {seen:?}"
    );
}
