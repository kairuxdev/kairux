// The declarations follow the ABI of Xlib.h and Xutil.h.
pub(super) use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};

pub(super) type Display = c_void;
pub(super) type XImage = c_void;
pub(super) type Window = c_ulong;
pub(super) type Atom = c_ulong;
type GC = *mut c_void;
/// Input-method context (opaque in Xlib.h: `struct _XIC*`).
pub(super) type Xic = *mut c_void;
/// Input-method connection (opaque: `struct _XIM*`).
pub(super) type Xim = *mut c_void;
/// KeySym from Xlib.h (`unsigned long`).
pub(super) type KeySym = c_ulong;

pub(super) const KEY_PRESS: c_int = 2;
pub(super) const BUTTON_PRESS: c_int = 4;
pub(super) const BUTTON_RELEASE: c_int = 5;
pub(super) const MOTION_NOTIFY: c_int = 6;
pub(super) const EXPOSE: c_int = 12;
pub(super) const FOCUS_IN: c_int = 9;
pub(super) const FOCUS_OUT: c_int = 10;
pub(super) const DESTROY_NOTIFY: c_int = 17;
pub(super) const LEAVE_NOTIFY: c_int = 8;
pub(super) const CONFIGURE_NOTIFY: c_int = 22;
pub(super) const MIN_SIZE: c_long = 1 << 4;
pub(super) const CLIENT_MESSAGE: c_int = 33;
/// Selection event kinds (X.h): ownership lost, ownership
/// requested from us, conversion result for our request.
pub(super) const SELECTION_CLEAR: c_int = 29;
pub(super) const SELECTION_REQUEST: c_int = 30;
pub(super) const SELECTION_NOTIFY: c_int = 31;
/// Predefined atoms (X.h) and property modes used by the
/// clipboard selection exchange.
pub(super) const XA_ATOM: Atom = 4;
pub(super) const XA_STRING: Atom = 31;
pub(super) const PROP_MODE_REPLACE: c_int = 0;
/// `CurrentTime` for selection ownership/conversion calls: the
/// server substitutes its current time.
pub(super) const CURRENT_TIME: c_ulong = 0;
pub(super) const PRIMARY_BUTTON: c_uint = 1;
pub(super) const WHEEL_UP: c_uint = 4;
pub(super) const WHEEL_DOWN: c_uint = 5;
pub(super) const WHEEL_LEFT: c_uint = 6;
pub(super) const WHEEL_RIGHT: c_uint = 7;
pub(super) const Z_PIXMAP: c_int = 2;
pub(super) const TRUE_COLOR: c_int = 4;
/// KeyPressMask (1<<0) enables keyboard input from the
/// adapter (`keyboard.rs`); KeyReleaseMask is not selected:
/// there is no consumer of KeyRelease. PointerMotion (1<<6) and
/// ButtonMotion (1<<8) enable dragging captured controls
/// (`PointerMove`); the Runtime without capture ignores them
/// with no render cost.
pub(super) const WINDOW_EVENTS: c_long = (1 << 0)
    | (1 << 2)
    | (1 << 3)
    | (1 << 5)
    | (1 << 6)
    | (1 << 8)
    | (1 << 15)
    | (1 << 17)
    | (1 << 21);

/// X cursorfont shapes (cursorfont.h), Phase 07G.
pub(super) const XC_HAND2: c_uint = 60;
pub(super) const XC_XTERM: c_uint = 152;
pub(super) const XC_CROSSHAIR: c_uint = 34;
pub(super) const XC_FLEUR: c_uint = 52;
pub(super) const XC_SB_H_DOUBLE_ARROW: c_uint = 108;
pub(super) const XC_SB_V_DOUBLE_ARROW: c_uint = 116;
pub(super) const XC_PIRATE: c_uint = 88;
pub(super) const XC_LEFT_PTR: c_uint = 68;

/// Modifier masks of `XKeyEvent.state` (X.h).
pub(super) const SHIFT_MASK: c_uint = 1 << 0;
pub(super) const CONTROL_MASK: c_uint = 1 << 2;
pub(super) const MOD1_MASK: c_uint = 1 << 3;
pub(super) const MOD5_MASK: c_uint = 1 << 7;

/// Status values of `Xutf8LookupString`/`XmbLookupString` (Xlib.h).
pub(super) const LOOKUP_NONE: c_int = 1;
pub(super) const LOOKUP_CHARS: c_int = 2;
// LOOKUP_KEYSYM = 3: no characters; covered by the `None` branch.
pub(super) const LOOKUP_BOTH: c_int = 4;
pub(super) const BUFFER_OVERFLOW: c_int = -1;

/// Style requested from XCreateIC: no visible preedit or status
/// (XIMPreeditNothing | XIMStatusNothing; confirmed text only).
pub(super) const XIM_STYLE_NOTHING: c_ulong = 0x0008 | 0x0400;

/// glibc `LC_ALL` (verified by a C probe: 6).
pub(super) const LC_ALL: c_int = 6;

#[repr(C)]
pub(super) struct Visual {
    ext_data: *mut c_void,
    visual_id: c_ulong,
    pub class: c_int,
    pub red_mask: c_ulong,
    pub green_mask: c_ulong,
    pub blue_mask: c_ulong,
    bits_per_rgb: c_int,
    map_entries: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct ButtonEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    root: Window,
    subwindow: Window,
    pub time: c_ulong,
    pub x: c_int,
    pub y: c_int,
    x_root: c_int,
    y_root: c_int,
    pub state: c_uint,
    pub button: c_uint,
    same_screen: c_int,
}

/// `XKeyEvent` from Xlib.h (96 bytes; offsets verified with a
/// C probe: state at 80, keycode at 84).
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct KeyEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    root: Window,
    subwindow: Window,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    pub state: c_uint,
    pub keycode: c_uint,
    same_screen: c_int,
}

/// `XComposeStatus` from Xutil.h (16 bytes): composition
/// state of the no-XIM path (`XLookupString`).
#[repr(C)]
#[derive(Default)]
pub(super) struct ComposeStatus {
    compose_ptr: *mut c_void,
    chars_matched: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct ClientMessage {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    pub window: Window,
    pub message_type: Atom,
    pub format: c_int,
    // long[5] member of XClientMessageEvent.data for format == 32.
    pub data: [c_long; 5],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct ConfigureEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    event: Window,
    pub window: Window,
    /// Position relative to the parent (root) window,
    /// border included (XConfigureEvent x/y semantics).
    pub x: c_int,
    pub y: c_int,
    pub width: c_int,
    pub height: c_int,
    border_width: c_int,
    above: Window,
    override_redirect: c_int,
}

/// `XSelectionClearEvent` (Xlib.h, 64 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct SelectionClearEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    pub selection: Atom,
    time: c_ulong,
    owner: Window,
}

/// `XSelectionRequestEvent` (Xlib.h, 80 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct SelectionRequestEvent {
    kind: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    pub owner: Window,
    pub requestor: Window,
    pub selection: Atom,
    pub target: Atom,
    pub property: Atom,
    pub time: c_ulong,
}

/// `XSelectionEvent` (Xlib.h, 72 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct SelectionEvent {
    pub(super) kind: c_int,
    pub(super) serial: c_ulong,
    pub(super) send_event: c_int,
    pub(super) display: *mut Display,
    pub requestor: Window,
    pub selection: Atom,
    pub target: Atom,
    pub property: Atom,
    pub time: c_ulong,
}

#[repr(C)]
#[derive(Default)]
pub(super) struct SizeHints {
    pub flags: c_long,
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    pub min_width: c_int,
    pub min_height: c_int,
    max_width: c_int,
    max_height: c_int,
    width_increment: c_int,
    height_increment: c_int,
    min_aspect: [c_int; 2],
    max_aspect: [c_int; 2],
    base_width: c_int,
    base_height: c_int,
    win_gravity: c_int,
}

impl SizeHints {
    pub fn minimum(width: c_int, height: c_int) -> Self {
        Self {
            flags: MIN_SIZE,
            min_width: width,
            min_height: height,
            ..Self::default()
        }
    }
}

/// glibc `fd_set`: 1024 descriptors in 16 words.
#[repr(C)]
pub(super) struct FdSet {
    pub(super) bits: [c_ulong; 16],
}

#[repr(C)]
pub(super) struct Timeval {
    pub(super) tv_sec: c_long,
    pub(super) tv_usec: c_long,
}

#[repr(C)]
pub(super) union XEvent {
    pub kind: c_int,
    pub button: ButtonEvent,
    pub key: KeyEvent,
    pub client: ClientMessage,
    pub configure: ConfigureEvent,
    pub selection_clear: SelectionClearEvent,
    pub selection_request: SelectionRequestEvent,
    pub selection: SelectionEvent,
    pub pad: [c_long; 24],
}

#[link(name = "X11")]
unsafe extern "C" {
    pub(super) fn XInitThreads() -> c_int;
    pub(super) fn XSetErrorHandler(
        handler: Option<unsafe extern "C" fn(*mut Display, *mut c_void) -> c_int>,
    ) -> Option<unsafe extern "C" fn(*mut Display, *mut c_void) -> c_int>;
    pub(super) fn XOpenDisplay(name: *const c_char) -> *mut Display;
    pub(super) fn XCloseDisplay(display: *mut Display) -> c_int;
    pub(super) fn XDefaultScreen(display: *mut Display) -> c_int;
    pub(super) fn XDefaultVisual(display: *mut Display, screen: c_int) -> *mut Visual;
    pub(super) fn XDefaultDepth(display: *mut Display, screen: c_int) -> c_int;
    pub(super) fn XDefaultGC(display: *mut Display, screen: c_int) -> GC;
    pub(super) fn XRootWindow(display: *mut Display, screen: c_int) -> Window;
    pub(super) fn XInternAtom(
        display: *mut Display,
        name: *const c_char,
        only_if_exists: c_int,
    ) -> Atom;
    pub(super) fn XCreateSimpleWindow(
        display: *mut Display,
        parent: Window,
        x: c_int,
        y: c_int,
        width: c_uint,
        height: c_uint,
        border_width: c_uint,
        border: c_ulong,
        background: c_ulong,
    ) -> Window;
    pub(super) fn XSetWindowBackgroundPixmap(
        display: *mut Display,
        window: Window,
        pixmap: c_ulong,
    ) -> c_int;
    pub(super) fn XStoreName(display: *mut Display, window: Window, name: *const c_char) -> c_int;
    pub(super) fn XSetWMNormalHints(display: *mut Display, window: Window, hints: *mut SizeHints);
    pub(super) fn XSetWMProtocols(
        display: *mut Display,
        window: Window,
        protocols: *mut Atom,
        count: c_int,
    ) -> c_int;
    pub(super) fn XSelectInput(display: *mut Display, window: Window, mask: c_long) -> c_int;
    pub(super) fn XMapWindow(display: *mut Display, window: Window) -> c_int;
    pub(super) fn XNextEvent(display: *mut Display, event: *mut XEvent) -> c_int;
    pub(super) fn XPeekEvent(display: *mut Display, event: *mut XEvent) -> c_int;
    pub(super) fn XPending(display: *mut Display) -> c_int;
    pub(super) fn XGetGeometry(
        display: *mut Display,
        drawable: Window,
        root_return: *mut Window,
        x_return: *mut c_int,
        y_return: *mut c_int,
        width_return: *mut c_uint,
        height_return: *mut c_uint,
        border_width_return: *mut c_uint,
    ) -> c_int;
    pub(super) fn XConnectionNumber(display: *mut Display) -> c_int;
    pub(super) fn XFlush(display: *mut Display) -> c_int;
    pub(super) fn XCreateFontCursor(display: *mut Display, shape: c_uint) -> c_ulong;
    pub(super) fn XDefineCursor(display: *mut Display, window: Window, cursor: c_ulong) -> c_int;
    pub(super) fn XUndefineCursor(display: *mut Display, window: Window) -> c_int;
    // --- Input method (XIM/XIC) and key translation ---
    pub(super) fn XSetLocaleModifiers(modifiers: *const c_char) -> *mut c_char;
    pub(super) fn XOpenIM(
        display: *mut Display,
        rdb: *mut c_void,
        res_name: *mut c_char,
        res_class: *mut c_char,
    ) -> Xim;
    pub(super) fn XCloseIM(im: Xim) -> c_int;
    pub(super) fn XCreateIC(im: Xim, ...) -> Xic;
    pub(super) fn XDestroyIC(ic: Xic);
    pub(super) fn XSetICFocus(ic: Xic);
    pub(super) fn XUnsetICFocus(ic: Xic);
    pub(super) fn XFilterEvent(event: *mut XEvent, window: Window) -> c_int;
    pub(super) fn Xutf8LookupString(
        ic: Xic,
        event: *const KeyEvent,
        buffer: *mut c_char,
        bytes_buffer: c_int,
        keysym_return: *mut KeySym,
        status_return: *mut c_int,
    ) -> c_int;
    pub(super) fn XLookupString(
        event: *const KeyEvent,
        buffer: *mut c_char,
        bytes_buffer: c_int,
        keysym_return: *mut KeySym,
        status_in_out: *mut ComposeStatus,
    ) -> c_int;
    pub(super) fn XCreateImage(
        display: *mut Display,
        visual: *mut Visual,
        depth: c_uint,
        format: c_int,
        offset: c_int,
        data: *mut c_char,
        width: c_uint,
        height: c_uint,
        bitmap_pad: c_int,
        bytes_per_line: c_int,
    ) -> *mut XImage;
    pub(super) fn XDestroyImage(image: *mut XImage) -> c_int;
    pub(super) fn XPutPixel(image: *mut XImage, x: c_int, y: c_int, pixel: c_ulong) -> c_int;
    // --- Clipboard selection exchange (M10.2) ---
    pub(super) fn XSetSelectionOwner(
        display: *mut Display,
        selection: Atom,
        owner: Window,
        time: c_ulong,
    ) -> c_int;
    pub(super) fn XConvertSelection(
        display: *mut Display,
        selection: Atom,
        target: Atom,
        property: Atom,
        requestor: Window,
        time: c_ulong,
    ) -> c_int;
    pub(super) fn XChangeProperty(
        display: *mut Display,
        window: Window,
        property: Atom,
        type_: Atom,
        format: c_int,
        mode: c_int,
        data: *const u8,
        nelements: c_int,
    ) -> c_int;
    pub(super) fn XGetWindowProperty(
        display: *mut Display,
        window: Window,
        property: Atom,
        long_offset: c_long,
        long_length: c_long,
        delete: c_int,
        req_type: Atom,
        actual_type_return: *mut Atom,
        actual_format_return: *mut c_int,
        nitems_return: *mut c_ulong,
        bytes_after_return: *mut c_ulong,
        prop_return: *mut *mut u8,
    ) -> c_int;
    pub(super) fn XDeleteProperty(display: *mut Display, window: Window, property: Atom) -> c_int;
    pub(super) fn XSendEvent(
        display: *mut Display,
        window: Window,
        propagate: c_int,
        event_mask: c_long,
        event: *mut XEvent,
    ) -> c_int;
    pub(super) fn XFree(pointer: *mut c_void) -> c_int;
    /// Returns an Xlib-owned string; release with `XFree`.
    pub(super) fn XGetAtomName(display: *mut Display, atom: Atom) -> *mut c_char;
    /// Returns the RESOURCE_MANAGER property string owned
    /// by the display connection (do not free), or null.
    pub(super) fn XResourceManagerString(display: *mut Display) -> *mut c_char;
    pub(super) fn XPutImage(
        display: *mut Display,
        window: Window,
        gc: GC,
        image: *mut XImage,
        src_x: c_int,
        src_y: c_int,
        dest_x: c_int,
        dest_y: c_int,
        width: c_uint,
        height: c_uint,
    ) -> c_int;
}

unsafe extern "C" {
    pub(super) fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
    pub(super) fn calloc(count: usize, size: usize) -> *mut c_void;
    pub(super) fn free(pointer: *mut c_void);
    pub(super) fn select(
        nfds: c_int,
        readfds: *mut FdSet,
        writefds: *mut FdSet,
        exceptfds: *mut FdSet,
        timeout: *mut Timeval,
    ) -> c_int;
    pub(super) fn fcntl(fd: c_int, cmd: c_int, arg: c_int) -> c_int;
}

/// `fcntl` commands/flags used to make the async wake pipe
/// non-blocking (Phase 07E).
pub(super) const F_GETFL: c_int = 3;
pub(super) const F_SETFL: c_int = 4;
pub(super) const O_NONBLOCK: c_int = 2048;
