//! Native presentation via Wayland, without link-time
//! dependencies: `libwayland-client` and `libxkbcommon` are
//! loaded at run time, and the X11 host takes over without
//! them (see `Host::open`).

mod clipboard;
mod cursor;
mod input;
mod protocol;
mod shm;
mod sys;

use std::ffi::CString;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::keyboard::KeyAction;
use super::{WHEEL_STEP, linux_surface_metrics, logical_pointer};
use crate::runtime::{
    AppConfig, Application, DensitySource, Event, PointerButton, PointerDevice, PointerId, Runtime,
};
use clipboard::WaylandClipboard;
use cursor::Cursor;
use input::Keyboard;
use protocol::{Kind, req};
use shm::Swapchain;
use sys::{Arg, Connection, Proxy, WlEvent};

/// How long a frame may stay unacknowledged before the window
/// counts as hidden. Hidden windows keep ticking at this pace:
/// their timers and tasks still advance.
const HIDDEN_INTERVAL: Duration = Duration::from_secs(1);
/// `BTN_LEFT` (linux/input-event-codes.h).
const BUTTON_LEFT: u32 = 0x110;
/// `zxdg_toplevel_decoration_v1.mode.server_side`.
const DECORATION_SERVER_SIDE: u32 = 2;
/// Denominator of `wp_fractional_scale_v1`.
const FRACTIONAL_ONE: f64 = 120.0;
/// Largest side a compositor or GPU can be expected to take.
const MAX_EXTENT: f64 = 16_384.0;

struct Output {
    global: u32,
    proxy: Proxy,
    name: Option<String>,
    interval: Option<Duration>,
    scale: i32,
}

#[derive(Default)]
struct Globals {
    outputs: Vec<Output>,
    seat_capabilities: u32,
    bound: Vec<(Kind, Proxy)>,
}

impl Globals {
    fn get(&self, kind: Kind) -> Proxy {
        self.bound
            .iter()
            .find(|(bound, _)| *bound == kind)
            .map_or(std::ptr::null_mut(), |(_, proxy)| *proxy)
    }

    fn announce(&mut self, connection: &Connection, event: &WlEvent) {
        // global(name, interface, version)
        const WANTED: [(Kind, u32); 11] = [
            (Kind::Compositor, 4),
            (Kind::Shm, 1),
            (Kind::Seat, 8),
            (Kind::DataDeviceManager, 3),
            (Kind::WmBase, 6),
            (Kind::DecorationManager, 1),
            (Kind::Viewporter, 1),
            (Kind::FractionalScaleManager, 1),
            (Kind::CursorShapeManager, 1),
            (Kind::TextInputManager, 1),
            (Kind::Output, 4),
        ];
        let Some(&(kind, supported)) = WANTED.iter().find(|(kind, _)| kind.name() == event.text(1))
        else {
            return;
        };
        let (global, version) = (event.uint(0), event.uint(2).min(supported));
        if kind != Kind::Output && !self.get(kind).is_null() {
            return; // A second seat: only the first is used.
        }
        let proxy = connection.bind(event.target, global, kind, version);
        if kind == Kind::Output {
            self.outputs.push(Output {
                global,
                proxy,
                name: None,
                interval: None,
                scale: 1,
            });
        } else {
            self.bound.push((kind, proxy));
        }
    }

    fn output_event(&mut self, event: &WlEvent) {
        let Some(output) = self.outputs.iter_mut().find(|o| o.proxy == event.target) else {
            return;
        };
        match event.opcode {
            // mode(flags, width, height, refresh in mHz)
            1 if event.uint(0) & 1 != 0 => {
                output.interval = (event.int(3) > 0)
                    .then(|| Duration::from_secs_f64(1000.0 / f64::from(event.int(3))));
            }
            3 => output.scale = event.int(0).max(1),
            4 => output.name = Some(event.text(0).to_owned()),
            _ => {}
        }
    }
}

/// A connected session able to host a window.
pub(super) struct Host {
    connection: Rc<Connection>,
    globals: Globals,
    keyboard: Keyboard,
}

impl Host {
    /// Connects and checks what the window needs. `None`
    /// means X11 is the better host here. `required` skips
    /// the one check that is about looks: without
    /// server-side decorations (GNOME) the window has no
    /// title bar, while its X11 counterpart does.
    pub(super) fn open(required: bool) -> Option<Self> {
        let connection = Rc::new(Connection::open()?);
        connection.registry();
        let mut globals = Globals::default();
        // First the globals, then their initial state.
        for _ in 0..2 {
            connection.roundtrip().ok()?;
            while let Some(event) = connection.next_event() {
                match (event.kind, event.opcode) {
                    (Kind::Registry, 0) => globals.announce(&connection, &event),
                    (Kind::Output, _) => globals.output_event(&event),
                    (Kind::Seat, 0) => globals.seat_capabilities = event.uint(0),
                    _ => {}
                }
            }
        }
        let needed = [Kind::Compositor, Kind::Shm, Kind::WmBase];
        if needed.iter().any(|&kind| globals.get(kind).is_null())
            || connection.version(globals.get(Kind::Compositor)) < 4
            || (!required && globals.get(Kind::DecorationManager).is_null())
        {
            return None;
        }
        Some(Self {
            keyboard: Keyboard::new()?,
            connection,
            globals,
        })
    }
}

/// Window size in compositor units plus the scale that turns
/// them into pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Geometry {
    size: (i32, i32),
    scale: f64,
}

impl Geometry {
    /// Rounds half away from zero, as the fractional-scale
    /// protocol prescribes.
    fn physical(self) -> (u32, u32) {
        let side = |units: i32| {
            (f64::from(units.max(1)) * self.scale)
                .round()
                .clamp(1.0, MAX_EXTENT) as u32
        };
        (side(self.size.0), side(self.size.1))
    }

    fn density(self, explicit: Option<f32>) -> f32 {
        explicit.unwrap_or(self.scale as f32)
    }

    /// The size the application prefers, in compositor units.
    fn preferred(logical: (usize, usize), scale: f64, explicit: Option<f32>) -> (i32, i32) {
        let ratio = explicit.map_or(1.0, |density| f64::from(density) / scale);
        let side = |units: usize| (units as f64 * ratio).round().clamp(1.0, MAX_EXTENT) as i32;
        (side(logical.0), side(logical.1))
    }
}

/// Scrolling of one axis within a pointer frame. A wheel
/// reports notches besides its distance; a touchpad, only the
/// distance, whose fractions carry over.
#[derive(Default)]
struct Axis {
    distance: f64,
    notches: Option<f64>,
    carry: f64,
}

impl Axis {
    /// Whole logical pixels to scroll.
    fn take(&mut self, to_logical: f64) -> isize {
        let distance = match self.notches.take() {
            Some(notches) => notches * WHEEL_STEP as f64,
            None => self.distance * to_logical,
        };
        self.distance = 0.0;
        self.carry += distance;
        let whole = self.carry.trunc();
        self.carry -= whole;
        whole as isize
    }
}

#[derive(Default)]
struct Mouse {
    position: (f64, f64),
    enter_serial: u32,
    inside: bool,
    pressed: bool,
    vertical: Axis,
    horizontal: Axis,
}

/// Input-method state, applied together on `done`.
#[derive(Default)]
struct Composition {
    enabled_for: Option<u64>,
    focused: bool,
    commit: Option<String>,
    preedit: Option<String>,
    composing: bool,
}

struct Window<'a, A: Application> {
    connection: Rc<Connection>,
    globals: Globals,
    keyboard: Keyboard,
    runtime: &'a mut Runtime<A>,
    explicit_density: Option<f32>,
    geometry: Geometry,
    fractional: bool,
    surface: Proxy,
    xdg_surface: Proxy,
    viewport: Proxy,
    swapchain: Swapchain,
    clipboard: Option<Arc<WaylandClipboard>>,
    pointer: Proxy,
    cursor: Option<Cursor>,
    keyboard_proxy: Proxy,
    touch: Proxy,
    text_input: Proxy,
    /// Outputs that show the window, most recent last.
    shown_on: Vec<Proxy>,
    mouse: Mouse,
    touches: Vec<(i32, (f64, f64))>,
    composition: Composition,
    /// Size and serial of a configure not applied yet.
    configured_size: Option<(i32, i32)>,
    configure_serial: Option<u32>,
    new_scale: Option<f64>,
    needs_render: bool,
    /// Outstanding frame callback and when it was requested.
    frame: Option<(Proxy, Instant)>,
    closed: bool,
}

/// A size of zero leaves the choice to the client.
fn configured(event: &WlEvent) -> Option<(i32, i32)> {
    let (width, height) = (event.int(0), event.int(1));
    (width > 0 && height > 0).then_some((width, height))
}

pub(super) fn run<A: Application>(
    host: Host,
    config: AppConfig,
    application: A,
    scale: usize,
) -> io::Result<()> {
    let Host {
        connection,
        mut globals,
        keyboard,
    } = host;
    let explicit_density = config.scale_explicit().then_some(scale as f32);
    let logical = config.dimensions();

    let surface = connection.create(
        globals.get(Kind::Compositor),
        req::COMPOSITOR_CREATE_SURFACE,
        Kind::Surface,
        &[Arg::New],
    );
    let xdg_surface = connection.create(
        globals.get(Kind::WmBase),
        req::WM_GET_XDG_SURFACE,
        Kind::XdgSurface,
        &[Arg::New, Arg::Object(surface)],
    );
    let toplevel = connection.create(
        xdg_surface,
        req::XDG_GET_TOPLEVEL,
        Kind::Toplevel,
        &[Arg::New],
    );
    connection.request(
        toplevel,
        req::TOPLEVEL_SET_TITLE,
        &[Arg::Str(config.title())],
    );
    // Desktops match windows to launchers by this name.
    if let Some(id) = std::env::current_exe()
        .ok()
        .and_then(|path| CString::new(path.file_name()?.to_str()?).ok())
    {
        connection.request(toplevel, req::TOPLEVEL_SET_APP_ID, &[Arg::Str(&id)]);
    }
    let decoration = connection.create(
        globals.get(Kind::DecorationManager),
        req::DECORATION_GET,
        Kind::Decoration,
        &[Arg::New, Arg::Object(toplevel)],
    );
    connection.request(
        decoration,
        req::DECORATION_SET_MODE,
        &[Arg::Uint(DECORATION_SERVER_SIDE)],
    );
    // Fractional scales need both extensions.
    let fractional = !globals.get(Kind::Viewporter).is_null()
        && !globals.get(Kind::FractionalScaleManager).is_null();
    let mut viewport = std::ptr::null_mut();
    if fractional {
        viewport = connection.create(
            globals.get(Kind::Viewporter),
            req::VIEWPORTER_GET,
            Kind::Viewport,
            &[Arg::New, Arg::Object(surface)],
        );
        connection.create(
            globals.get(Kind::FractionalScaleManager),
            req::FRACTIONAL_GET,
            Kind::FractionalScale,
            &[Arg::New, Arg::Object(surface)],
        );
    }
    connection.request(surface, req::SURFACE_COMMIT, &[]);

    // The Runtime starts at the size the compositor assigns.
    let mut assigned = None;
    let mut serial = None;
    let mut native_scale = globals
        .outputs
        .iter()
        .map(|output| f64::from(output.scale))
        .fold(1.0, f64::max);
    let mut early = Vec::new();
    while serial.is_none() {
        connection.roundtrip()?;
        while let Some(event) = connection.next_event() {
            match (event.kind, event.opcode) {
                (Kind::Toplevel, 0) => assigned = configured(&event),
                (Kind::XdgSurface, 0) => serial = Some(event.uint(0)),
                (Kind::FractionalScale, 0) => {
                    native_scale = f64::from(event.uint(0)).max(1.0) / FRACTIONAL_ONE;
                }
                (Kind::Output, _) => globals.output_event(&event),
                _ => early.push(event),
            }
        }
    }
    let geometry = Geometry {
        size: assigned
            .unwrap_or_else(|| Geometry::preferred(logical, native_scale, explicit_density)),
        scale: native_scale,
    };
    let (width, height) = geometry.physical();
    let metrics = linux_surface_metrics(width, height, geometry.density(explicit_density))?;
    let source = if explicit_density.is_some() {
        DensitySource::ExplicitOverride
    } else {
        DensitySource::NativeScale
    };
    // Declared after `connection`: the frame's GPU surface is
    // destroyed while the connection is still open.
    let mut runtime = Runtime::new_with_surface_and_density_source(
        config,
        application,
        metrics,
        source,
        None,
        crate::widgets::WindowInsets::ZERO,
    )?;
    crate::app::discover_fallback_fonts(&mut runtime);
    super::apply_environment(&mut runtime);

    let (mut wake_reader, wake_writer) = io::pipe()?;
    let wake_writer = Mutex::new(wake_writer);
    runtime.set_wake_callback(move || {
        if let Ok(mut writer) = wake_writer.lock() {
            let _ = writer.write_all(b"w");
        }
    });

    let seat = globals.get(Kind::Seat);
    let clipboard =
        (!seat.is_null() && !globals.get(Kind::DataDeviceManager).is_null()).then(|| {
            Arc::new(WaylandClipboard::new(
                connection.clone(),
                globals.get(Kind::DataDeviceManager),
                seat,
            ))
        });
    if let Some(clipboard) = &clipboard {
        let provider: Arc<dyn crate::editing::Clipboard> = clipboard.clone();
        runtime.provide_service(Arc::new(crate::editing::ClipboardService(provider)));
    }

    let (natural_width, natural_height) = runtime.intrinsic_size().map_err(io::Error::other)?;
    let minimum = Geometry::preferred(
        (natural_width, natural_height),
        geometry.scale,
        explicit_density,
    );
    connection.request(
        toplevel,
        req::TOPLEVEL_SET_MIN_SIZE,
        &[
            Arg::Int(minimum.0.min(geometry.size.0)),
            Arg::Int(minimum.1.min(geometry.size.1)),
        ],
    );

    let text_input = if seat.is_null() {
        seat
    } else {
        connection.create(
            globals.get(Kind::TextInputManager),
            req::TEXT_INPUT_GET,
            Kind::TextInput,
            &[Arg::New, Arg::Object(seat)],
        )
    };
    let capabilities = globals.seat_capabilities;
    let mut window = Window {
        swapchain: Swapchain::new(connection.clone(), globals.get(Kind::Shm)),
        connection: connection.clone(),
        globals,
        keyboard,
        runtime: &mut runtime,
        explicit_density,
        geometry,
        fractional,
        surface,
        xdg_surface,
        viewport,
        clipboard,
        pointer: std::ptr::null_mut(),
        cursor: None,
        keyboard_proxy: std::ptr::null_mut(),
        touch: std::ptr::null_mut(),
        text_input,
        shown_on: Vec::new(),
        mouse: Mouse::default(),
        touches: Vec::new(),
        composition: Composition::default(),
        configured_size: None,
        configure_serial: None,
        new_scale: None,
        needs_render: false,
        frame: None,
        closed: false,
    };
    window.set_capabilities(capabilities);
    // The first buffer must follow this acknowledgement.
    window.acknowledge(serial.unwrap_or_default());
    window.apply_surface_scale();
    // SAFETY: both proxies are live and outlive the frame
    // (see the declaration order above); the surface was
    // configured and has no buffer.
    let native = unsafe { crate::NativeSurface::wayland(connection.display(), surface) };
    window.runtime.frame_mut().set_native_surface(&native);
    window.render()?;
    for event in early {
        window.handle(event)?;
    }
    while !window.closed {
        window.step(&mut wake_reader)?;
    }
    drop(window);
    // Its swapchain goes first, while the window exists.
    runtime.frame_mut().clear_native_surface();
    runtime.terminate()
}

impl<A: Application> Window<'_, A> {
    fn acknowledge(&self, serial: u32) {
        self.connection.request(
            self.xdg_surface,
            req::XDG_ACK_CONFIGURE,
            &[Arg::Uint(serial)],
        );
    }

    /// Tells the compositor how pixels map to window units;
    /// takes effect with the next frame.
    fn apply_surface_scale(&self) {
        if self.fractional {
            self.connection.request(
                self.viewport,
                req::VIEWPORT_SET_DESTINATION,
                &[
                    Arg::Int(self.geometry.size.0),
                    Arg::Int(self.geometry.size.1),
                ],
            );
        } else {
            self.connection.request(
                self.surface,
                req::SURFACE_SET_BUFFER_SCALE,
                &[Arg::Int(self.geometry.scale as i32)],
            );
        }
    }

    fn render(&mut self) -> io::Result<()> {
        self.runtime.render()?;
        self.present()
    }

    /// Shows the frame just rendered and asks when to draw
    /// the next one.
    fn present(&mut self) -> io::Result<()> {
        self.needs_render = false;
        let frame = self.runtime.frame();
        // The GPU backend attached its own buffer already.
        if !frame.presents_natively() {
            self.swapchain
                .attach(self.surface, frame.pixel_dimensions(), frame.pixels())?;
        }
        if self.frame.is_none() {
            let callback = self.connection.create(
                self.surface,
                req::SURFACE_FRAME,
                Kind::Callback,
                &[Arg::New],
            );
            self.frame = Some((callback, Instant::now()));
        }
        self.connection
            .request(self.surface, req::SURFACE_COMMIT, &[]);
        self.connection.flush();
        Ok(())
    }

    /// Time left before drawing without an answer to the last
    /// frame; `None` when it was answered.
    fn frame_hold(&self, now: Instant) -> Option<Duration> {
        self.frame
            .map(|(_, asked)| (asked + HIDDEN_INTERVAL).saturating_duration_since(now))
            .filter(|left| !left.is_zero())
    }

    fn step(&mut self, wake: &mut io::PipeReader) -> io::Result<()> {
        let now = Instant::now();
        let mut timeout = if self.needs_render {
            Some(Duration::ZERO)
        } else {
            self.runtime.frame_wait(now)
        };
        if let Some(hold) = self.frame_hold(now) {
            timeout = timeout.map(|timeout| timeout.max(hold));
        }
        if let Some(repeat) = self.keyboard.repeat_wait(now) {
            timeout = Some(timeout.map_or(repeat, |timeout| timeout.min(repeat)));
        }
        if self.connection.wait(wake.as_raw_fd(), timeout)? {
            // One read drains it: at most this many wake-ups
            // are pending, and any left fire again.
            let _ = wake.read(&mut [0u8; 256])?;
        }
        while let Some(event) = self.connection.next_event() {
            self.handle(event)?;
            if self.closed {
                return Ok(());
            }
        }
        self.apply_configure()?;
        let now = Instant::now();
        while let Some(action) = self.keyboard.take_repeat(now) {
            self.key(action)?;
        }
        if self.frame_hold(now).is_none() {
            // Without an answer the window is hidden: wait
            // again from now, for the same callback.
            if let Some((_, asked)) = &mut self.frame {
                *asked = now;
            }
            if self.needs_render {
                self.render()?;
            }
            if self.runtime.is_active() && self.runtime.tick(now)?.rendered {
                self.present()?;
            }
        }
        self.sync_text_input();
        self.update_cursor();
        Ok(())
    }

    /// Applies the latest size and scale at once: a resize
    /// drag queues more of them than frames can be drawn.
    fn apply_configure(&mut self) -> io::Result<()> {
        let serial = self.configure_serial.take();
        let mut geometry = self.geometry;
        if serial.is_some()
            && let Some(size) = self.configured_size.take()
        {
            geometry.size = size;
        }
        if let Some(scale) = self.new_scale.take() {
            geometry.scale = scale;
        }
        if let Some(serial) = serial {
            self.acknowledge(serial);
        }
        if geometry != self.geometry {
            let (width, height) = geometry.physical();
            let density = geometry.density(self.explicit_density);
            let metrics = linux_surface_metrics(width, height, density)?;
            self.geometry = geometry;
            self.apply_surface_scale();
            self.runtime.resize_surface(metrics)?;
            // Not held back: the compositor may be waiting for
            // this frame to finish its own transition.
            self.render()?;
        } else if serial.is_some() {
            // Makes the acknowledgement effective.
            self.connection
                .request(self.surface, req::SURFACE_COMMIT, &[]);
        }
        Ok(())
    }

    /// Input that acts on what is on screen needs the effects
    /// of the previous one to be built; motion does not.
    fn dispatch(&mut self, event: Event) -> io::Result<()> {
        let continuous = matches!(
            event,
            Event::Hover { .. } | Event::PointerMove { .. } | Event::Scroll { .. }
        );
        if self.needs_render && !continuous {
            self.render()?;
        }
        if self.runtime.dispatch(event)?.render_needed {
            self.needs_render = true;
            if !continuous {
                self.render()?;
            }
        }
        Ok(())
    }

    fn key(&mut self, action: KeyAction) -> io::Result<()> {
        match action {
            KeyAction::Key(chord) => self.dispatch(Event::Key { chord }),
            KeyAction::Text(text) => self.dispatch(Event::TextInput(text)),
            KeyAction::None => Ok(()),
        }
    }

    /// Surface units to logical pixels.
    fn to_logical(&self) -> f64 {
        self.geometry.scale / f64::from(self.geometry.density(self.explicit_density))
    }

    fn locate(&self, position: (f64, f64)) -> (usize, usize) {
        let (width, height) = self.geometry.physical();
        let density = self.geometry.density(self.explicit_density);
        let scale = self.geometry.scale;
        (
            logical_pointer((position.0 * scale).floor() as i32, width, density),
            logical_pointer((position.1 * scale).floor() as i32, height, density),
        )
    }

    fn note_serial(&self, serial: u32) {
        if let Some(clipboard) = &self.clipboard {
            clipboard.note_serial(serial);
        }
    }

    fn update_cursor(&mut self) {
        if self.mouse.inside
            && let Some(cursor) = &mut self.cursor
        {
            cursor.show(self.mouse.enter_serial, self.runtime.current_cursor());
        }
    }

    /// Follows devices as they are plugged and unplugged.
    fn set_capabilities(&mut self, capabilities: u32) {
        let seat = self.globals.get(Kind::Seat);
        let connection = self.connection.clone();
        let update = |proxy: &mut Proxy, bit: u32, kind: Kind, get: u32, release: u32| {
            let present = capabilities & bit != 0;
            if present && proxy.is_null() {
                *proxy = connection.create(seat, get, kind, &[Arg::New]);
            } else if !present && !proxy.is_null() {
                // The release request exists since version 3.
                if connection.version(*proxy) >= 3 {
                    connection.destroy(*proxy, release);
                }
                *proxy = std::ptr::null_mut();
            }
        };
        if capabilities & 1 == 0 {
            self.cursor = None;
            self.mouse = Mouse::default();
        }
        update(
            &mut self.pointer,
            1,
            Kind::Pointer,
            req::SEAT_GET_POINTER,
            req::POINTER_RELEASE,
        );
        update(
            &mut self.keyboard_proxy,
            2,
            Kind::Keyboard,
            req::SEAT_GET_KEYBOARD,
            req::KEYBOARD_RELEASE,
        );
        update(
            &mut self.touch,
            4,
            Kind::Touch,
            req::SEAT_GET_TOUCH,
            req::TOUCH_RELEASE,
        );
        if !self.pointer.is_null() && self.cursor.is_none() {
            self.cursor = Some(Cursor::new(
                self.connection.clone(),
                self.pointer,
                self.globals.get(Kind::CursorShapeManager),
                self.globals.get(Kind::Compositor),
                self.globals.get(Kind::Shm),
            ));
        }
    }

    /// Reports the output that shows the window. Without
    /// fractional scaling its integer scale applies too.
    fn update_output(&mut self) {
        let Some(output) = self
            .shown_on
            .last()
            .and_then(|proxy| self.globals.outputs.iter().find(|o| o.proxy == *proxy))
        else {
            return;
        };
        self.runtime.set_display_monitor(output.name.clone());
        self.runtime.set_display_frame_interval(output.interval);
        if !self.fractional {
            self.new_scale = Some(f64::from(output.scale));
        }
    }

    fn handle(&mut self, event: WlEvent) -> io::Result<()> {
        match event.kind {
            Kind::WmBase => {
                self.connection
                    .request(event.target, req::WM_PONG, &[Arg::Uint(event.uint(0))]);
            }
            Kind::Toplevel => match event.opcode {
                0 => self.configured_size = configured(&event),
                1 => self.closed = true,
                _ => {}
            },
            Kind::XdgSurface => self.configure_serial = Some(event.uint(0)),
            Kind::FractionalScale => {
                self.new_scale = Some(f64::from(event.uint(0)).max(1.0) / FRACTIONAL_ONE);
            }
            Kind::Callback => {
                if self.frame.is_some_and(|(frame, _)| frame == event.target) {
                    self.frame = None;
                }
                self.connection.release(event.target);
            }
            Kind::Buffer => self.swapchain.release(event.target),
            Kind::Registry => match event.opcode {
                0 => self.globals.announce(&self.connection, &event),
                _ => self.remove_global(event.uint(0)),
            },
            Kind::Output => {
                self.globals.output_event(&event);
                // done: the state above is complete.
                if event.opcode == 2 {
                    self.update_output();
                }
            }
            Kind::Surface if event.target == self.surface => {
                let output = event.object(0);
                self.shown_on.retain(|shown| *shown != output);
                if event.opcode == 0 {
                    self.shown_on.push(output);
                }
                self.update_output();
            }
            Kind::Seat if event.opcode == 0 => self.set_capabilities(event.uint(0)),
            Kind::Pointer => self.pointer_event(&event)?,
            Kind::Keyboard => self.keyboard_event(event)?,
            Kind::Touch => self.touch_event(&event)?,
            Kind::TextInput => self.text_input_event(&event)?,
            Kind::DataDevice | Kind::DataOffer | Kind::DataSource => {
                if let Some(clipboard) = &self.clipboard {
                    clipboard.handle(event);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn remove_global(&mut self, global: u32) {
        let Some(index) = self.globals.outputs.iter().position(|o| o.global == global) else {
            return;
        };
        let output = self.globals.outputs.remove(index);
        self.shown_on.retain(|shown| *shown != output.proxy);
        if self.connection.version(output.proxy) >= 3 {
            self.connection.destroy(output.proxy, req::OUTPUT_RELEASE);
        }
        self.update_output();
    }

    fn pointer_event(&mut self, event: &WlEvent) -> io::Result<()> {
        let micros = |index: usize| u64::from(event.uint(index)) * 1_000;
        match event.opcode {
            // enter(serial, surface, x, y)
            0 => {
                self.mouse.enter_serial = event.uint(0);
                self.mouse.position = (event.fixed(2), event.fixed(3));
                self.mouse.inside = true;
                if let Some(cursor) = &mut self.cursor {
                    cursor.forget();
                }
                self.pointer_motion(0)?;
            }
            1 => {
                self.mouse.inside = false;
                self.dispatch(Event::PointerLeave {
                    device: PointerDevice::Mouse,
                    pointer: PointerId::PRIMARY,
                    time_us: 0,
                })?;
            }
            // motion(time, x, y)
            2 => {
                self.mouse.position = (event.fixed(1), event.fixed(2));
                self.pointer_motion(micros(0))?;
            }
            // button(serial, time, button, state)
            3 => {
                self.note_serial(event.uint(0));
                if event.uint(2) != BUTTON_LEFT {
                    return Ok(());
                }
                self.mouse.pressed = event.uint(3) == 1;
                self.contact(
                    PointerId::PRIMARY,
                    PointerDevice::Mouse,
                    self.mouse.position,
                    micros(1),
                    self.mouse.pressed,
                )?;
            }
            // axis(time, axis, value)
            4 => {
                self.axis(event.uint(1)).distance += event.fixed(2);
                // Frames group these events since version 5.
                if self.connection.version(event.target) < 5 {
                    self.scroll()?;
                }
            }
            5 => self.scroll()?,
            // axis_discrete(axis, notches), then its
            // replacement axis_value120(axis, notches × 120).
            8 | 9 => {
                let unit = if event.opcode == 9 { 120.0 } else { 1.0 };
                *self.axis(event.uint(0)).notches.get_or_insert(0.0) +=
                    f64::from(event.int(1)) / unit;
            }
            _ => {}
        }
        Ok(())
    }

    fn axis(&mut self, axis: u32) -> &mut Axis {
        if axis == 0 {
            &mut self.mouse.vertical
        } else {
            &mut self.mouse.horizontal
        }
    }

    fn scroll(&mut self) -> io::Result<()> {
        let to_logical = self.to_logical();
        let mut delta = self.mouse.vertical.take(to_logical);
        let mut horizontal_delta = self.mouse.horizontal.take(to_logical);
        if (delta, horizontal_delta) == (0, 0) {
            return Ok(());
        }
        // Shift swaps axes, as in the X11 host.
        if self.keyboard.modifiers().shift {
            std::mem::swap(&mut delta, &mut horizontal_delta);
        }
        let (x, y) = self.locate(self.mouse.position);
        self.dispatch(Event::Scroll {
            x,
            y,
            delta,
            horizontal_delta,
        })
    }

    fn pointer_motion(&mut self, time_us: u64) -> io::Result<()> {
        if self.mouse.pressed {
            return self.contact_move(
                PointerId::PRIMARY,
                PointerDevice::Mouse,
                self.mouse.position,
                time_us,
            );
        }
        let (x, y) = self.locate(self.mouse.position);
        self.dispatch(Event::Hover {
            x,
            y,
            device: PointerDevice::Mouse,
            pointer: PointerId::PRIMARY,
            time_us,
        })
    }

    fn contact(
        &mut self,
        pointer: PointerId,
        device: PointerDevice,
        position: (f64, f64),
        time_us: u64,
        down: bool,
    ) -> io::Result<()> {
        let (x, y) = self.locate(position);
        let modifiers = self.keyboard.modifiers();
        let button = PointerButton::Primary;
        self.dispatch(if down {
            Event::PointerDown {
                button,
                pointer,
                device,
                time_us,
                modifiers,
                x,
                y,
            }
        } else {
            Event::PointerUp {
                button,
                pointer,
                device,
                time_us,
                modifiers,
                x,
                y,
            }
        })
    }

    fn contact_move(
        &mut self,
        pointer: PointerId,
        device: PointerDevice,
        position: (f64, f64),
        time_us: u64,
    ) -> io::Result<()> {
        let (x, y) = self.locate(position);
        self.dispatch(Event::PointerMove {
            button: PointerButton::Primary,
            pointer,
            device,
            time_us,
            modifiers: self.keyboard.modifiers(),
            x,
            y,
        })
    }

    fn touch_event(&mut self, event: &WlEvent) -> io::Result<()> {
        let micros = |index: usize| u64::from(event.uint(index)) * 1_000;
        let pointer = |id: i32| PointerId(id as u32);
        match event.opcode {
            // down(serial, time, surface, id, x, y)
            0 => {
                self.note_serial(event.uint(0));
                let (id, position) = (event.int(3), (event.fixed(4), event.fixed(5)));
                self.touches.retain(|(held, _)| *held != id);
                self.touches.push((id, position));
                self.contact(pointer(id), PointerDevice::Touch, position, micros(1), true)
            }
            // up(serial, time, id)
            1 => {
                let id = event.int(2);
                let Some(index) = self.touches.iter().position(|(held, _)| *held == id) else {
                    return Ok(());
                };
                let (_, position) = self.touches.remove(index);
                self.contact(
                    pointer(id),
                    PointerDevice::Touch,
                    position,
                    micros(1),
                    false,
                )
            }
            // motion(time, id, x, y)
            2 => {
                let (id, position) = (event.int(1), (event.fixed(2), event.fixed(3)));
                let Some(held) = self.touches.iter_mut().find(|(held, _)| *held == id) else {
                    return Ok(());
                };
                held.1 = position;
                self.contact_move(pointer(id), PointerDevice::Touch, position, micros(0))
            }
            // cancel: the compositor took the gesture.
            4 => {
                for (id, _) in std::mem::take(&mut self.touches) {
                    self.dispatch(Event::PointerCancel {
                        pointer: pointer(id),
                        time_us: 0,
                    })?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn keyboard_event(&mut self, mut event: WlEvent) -> io::Result<()> {
        match event.opcode {
            // keymap(format, fd, size)
            0 => {
                let size = event.uint(2);
                if let Some(fd) = event.take_fd(1)
                    && event.uint(0) == 1
                {
                    self.keyboard.set_keymap(fd, size);
                }
            }
            1 => {
                self.note_serial(event.uint(0));
                self.runtime.set_window_focused(true);
            }
            2 => {
                self.keyboard.reset();
                self.runtime.set_window_focused(false);
                self.mouse.pressed = false;
                self.dispatch(Event::PointerCancel {
                    pointer: PointerId::PRIMARY,
                    time_us: 0,
                })?;
            }
            // key(serial, time, key, state)
            3 => {
                self.note_serial(event.uint(0));
                if event.uint(3) == 1 {
                    let action = self.keyboard.press(event.uint(2), Instant::now());
                    self.key(action)?;
                } else {
                    self.keyboard.release(event.uint(2));
                }
            }
            4 => self.keyboard.set_modifiers(
                event.uint(1),
                event.uint(2),
                event.uint(3),
                event.uint(4),
            ),
            5 => self.keyboard.set_repeat(event.int(0), event.int(1)),
            _ => {}
        }
        Ok(())
    }

    /// Offers the input method only while a text field has
    /// the focus, starting over for each field.
    fn sync_text_input(&mut self) {
        if self.text_input.is_null() {
            return;
        }
        let target = (self.composition.focused && self.runtime.has_active_text_editor())
            .then(|| self.runtime.ime_target_generation());
        if target == self.composition.enabled_for {
            return;
        }
        self.composition.enabled_for = target;
        self.composition.composing = false;
        let opcode = if target.is_some() {
            req::TEXT_INPUT_ENABLE
        } else {
            req::TEXT_INPUT_DISABLE
        };
        self.connection.request(self.text_input, opcode, &[]);
        self.connection
            .request(self.text_input, req::TEXT_INPUT_COMMIT, &[]);
    }

    fn text_input_event(&mut self, event: &WlEvent) -> io::Result<()> {
        match event.opcode {
            0 => self.composition.focused = true,
            1 => {
                self.composition.focused = false;
                // Leaving disables it on the other side.
                self.composition.enabled_for = None;
            }
            2 => self.composition.preedit = Some(event.text(0).to_owned()),
            3 => self.composition.commit = Some(event.text(0).to_owned()),
            5 => {
                let commit = self.composition.commit.take().filter(|t| !t.is_empty());
                let preedit = self.composition.preedit.take().filter(|t| !t.is_empty());
                if self.composition.enabled_for.is_none() {
                    return Ok(());
                }
                let session = self.runtime.ime_session();
                let target_generation = self.runtime.ime_target_generation();
                let was_composing =
                    std::mem::replace(&mut self.composition.composing, preedit.is_some());
                if let Some(text) = commit {
                    self.dispatch(Event::ImeCommitText {
                        text,
                        new_cursor_position: 1,
                        session,
                        target_generation,
                    })?;
                } else if was_composing && preedit.is_none() {
                    self.dispatch(Event::ImeCancelComposing {
                        session,
                        target_generation,
                    })?;
                }
                if let Some(text) = preedit {
                    self.dispatch(Event::ImeSetComposing {
                        text,
                        new_cursor_position: 1,
                        session,
                        target_generation,
                    })?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_scales_round_to_whole_pixels() {
        let geometry = Geometry {
            size: (801, 600),
            scale: 1.25,
        };
        assert_eq!(geometry.physical(), (1001, 750));
        assert_eq!(geometry.density(None), 1.25);
        assert_eq!(geometry.density(Some(2.0)), 2.0);
        let empty = Geometry {
            size: (0, 1),
            scale: 0.5,
        };
        assert_eq!(empty.physical(), (1, 1));
    }

    #[test]
    fn explicit_density_keeps_the_requested_logical_size() {
        assert_eq!(Geometry::preferred((800, 600), 1.5, None), (800, 600));
        let size = Geometry::preferred((800, 600), 1.25, Some(2.0));
        let (width, height) = Geometry { size, scale: 1.25 }.physical();
        assert_eq!((width / 2, height / 2), (800, 600));
    }

    #[test]
    fn wheels_scroll_by_notches_and_touchpads_by_distance() {
        let mut axis = Axis {
            distance: 15.0,
            notches: Some(1.0),
            carry: 0.0,
        };
        assert_eq!(axis.take(1.0), WHEEL_STEP);
        assert_eq!(axis.take(1.0), 0);
        // Slow movements add up instead of being lost.
        let mut total = 0;
        for _ in 0..10 {
            axis.distance = 0.4;
            total += axis.take(1.0);
        }
        assert!((3..=4).contains(&total), "{total}");
        axis.carry = 0.0;
        axis.distance = -3.0;
        assert_eq!(axis.take(1.0), -3);
    }
}
