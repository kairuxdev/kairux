//! Pointer shapes: the compositor draws them where it offers
//! `wp_cursor_shape`; elsewhere the user's cursor theme is
//! read through a runtime-loaded `libwayland-cursor`.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::rc::Rc;

use super::protocol::{Kind, req};
use super::sys::{Arg, Connection, Library, Proxy};
use crate::runtime::CursorKind;

/// `wp_cursor_shape_device_v1.shape`.
fn shape(kind: CursorKind) -> u32 {
    match kind {
        CursorKind::Default => 1,
        CursorKind::Pointer => 4,
        CursorKind::Text => 9,
        CursorKind::Crosshair => 8,
        CursorKind::Grab => 16,
        CursorKind::Grabbing => 17,
        CursorKind::ResizeHorizontal => 26,
        CursorKind::ResizeVertical => 27,
        CursorKind::NotAllowed => 15,
    }
}

/// CSS name, then the older X11 one.
fn theme_names(kind: CursorKind) -> [&'static CStr; 2] {
    match kind {
        CursorKind::Default => [c"default", c"left_ptr"],
        CursorKind::Pointer => [c"pointer", c"hand2"],
        CursorKind::Text => [c"text", c"xterm"],
        CursorKind::Crosshair => [c"crosshair", c"cross"],
        CursorKind::Grab => [c"grab", c"fleur"],
        CursorKind::Grabbing => [c"grabbing", c"fleur"],
        CursorKind::ResizeHorizontal => [c"ew-resize", c"sb_h_double_arrow"],
        CursorKind::ResizeVertical => [c"ns-resize", c"sb_v_double_arrow"],
        CursorKind::NotAllowed => [c"not-allowed", c"crossed_circle"],
    }
}

/// `struct wl_cursor`.
#[repr(C)]
struct ThemeCursor {
    image_count: u32,
    images: *mut *mut ThemeImage,
    name: *mut c_char,
}

/// `struct wl_cursor_image`.
#[repr(C)]
struct ThemeImage {
    width: u32,
    height: u32,
    hotspot_x: u32,
    hotspot_y: u32,
    delay: u32,
}

struct Theme {
    handle: *mut c_void,
    destroy: unsafe extern "C" fn(*mut c_void),
    get_cursor: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut ThemeCursor,
    get_buffer: unsafe extern "C" fn(*mut ThemeImage) -> Proxy,
    surface: Proxy,
}

impl Theme {
    fn load(connection: &Connection, compositor: Proxy, shm: Proxy) -> Option<Self> {
        let library = Library::open(c"libwayland-cursor.so.0")?;
        let size = std::env::var("XCURSOR_SIZE")
            .ok()
            .and_then(|value| value.parse::<c_int>().ok())
            .filter(|size| (8..=256).contains(size))
            .unwrap_or(24);
        // SAFETY: signatures from wayland-cursor.h; `shm` is
        // live and outlives the theme.
        unsafe {
            let load: unsafe extern "C" fn(*const c_char, c_int, Proxy) -> *mut c_void =
                library.function(c"wl_cursor_theme_load")?;
            let destroy = library.function(c"wl_cursor_theme_destroy")?;
            let get_cursor = library.function(c"wl_cursor_theme_get_cursor")?;
            let get_buffer = library.function(c"wl_cursor_image_get_buffer")?;
            let name = std::env::var("XCURSOR_THEME")
                .ok()
                .and_then(|name| std::ffi::CString::new(name).ok());
            let name = name.as_deref().map_or(std::ptr::null(), CStr::as_ptr);
            let handle = load(name, size, shm);
            (!handle.is_null()).then(|| Self {
                handle,
                destroy,
                get_cursor,
                get_buffer,
                surface: connection.create(
                    compositor,
                    req::COMPOSITOR_CREATE_SURFACE,
                    Kind::Surface,
                    &[Arg::New],
                ),
            })
        }
    }

    fn apply(&self, connection: &Connection, pointer: Proxy, serial: u32, kind: CursorKind) {
        // SAFETY: live theme; images and buffers belong to it.
        unsafe {
            let Some(cursor) = theme_names(kind)
                .iter()
                .find_map(|name| (self.get_cursor)(self.handle, name.as_ptr()).as_ref())
                .filter(|cursor| cursor.image_count > 0)
            else {
                return;
            };
            let image = *cursor.images;
            let buffer = (self.get_buffer)(image);
            let image = &*image;
            connection.request(
                self.surface,
                req::SURFACE_ATTACH,
                &[Arg::Object(buffer), Arg::Int(0), Arg::Int(0)],
            );
            connection.request(
                self.surface,
                req::SURFACE_DAMAGE_BUFFER,
                &[
                    Arg::Int(0),
                    Arg::Int(0),
                    Arg::Int(image.width as i32),
                    Arg::Int(image.height as i32),
                ],
            );
            connection.request(self.surface, req::SURFACE_COMMIT, &[]);
            connection.request(
                pointer,
                req::POINTER_SET_CURSOR,
                &[
                    Arg::Uint(serial),
                    Arg::Object(self.surface),
                    Arg::Int(image.hotspot_x as i32),
                    Arg::Int(image.hotspot_y as i32),
                ],
            );
        }
    }
}

enum Source {
    Shapes(Proxy),
    Theme(Theme),
    Unavailable,
}

pub(super) struct Cursor {
    connection: Rc<Connection>,
    pointer: Proxy,
    source: Source,
    shown: Option<CursorKind>,
}

impl Cursor {
    pub(super) fn new(
        connection: Rc<Connection>,
        pointer: Proxy,
        shapes: Proxy,
        compositor: Proxy,
        shm: Proxy,
    ) -> Self {
        let source = if shapes.is_null() {
            Theme::load(&connection, compositor, shm).map_or(Source::Unavailable, Source::Theme)
        } else {
            Source::Shapes(connection.create(
                shapes,
                req::CURSOR_SHAPE_GET_POINTER,
                Kind::CursorShapeDevice,
                &[Arg::New, Arg::Object(pointer)],
            ))
        };
        Self {
            connection,
            pointer,
            source,
            shown: None,
        }
    }

    /// The pointer entered the window: its shape is undefined
    /// until set again.
    pub(super) fn forget(&mut self) {
        self.shown = None;
    }

    /// `serial` is the one of the last enter event.
    pub(super) fn show(&mut self, serial: u32, kind: CursorKind) {
        if self.shown == Some(kind) {
            return;
        }
        self.shown = Some(kind);
        match &self.source {
            Source::Shapes(device) => self.connection.request(
                *device,
                req::CURSOR_SHAPE_SET,
                &[Arg::Uint(serial), Arg::Uint(shape(kind))],
            ),
            Source::Theme(theme) => theme.apply(&self.connection, self.pointer, serial, kind),
            Source::Unavailable => {}
        }
    }
}

impl Drop for Cursor {
    fn drop(&mut self) {
        match &self.source {
            // destroy
            Source::Shapes(device) => self.connection.destroy(*device, 0),
            // SAFETY: loaded by `Theme::load`, released once,
            // before the connection closes.
            Source::Theme(theme) => unsafe { (theme.destroy)(theme.handle) },
            Source::Unavailable => {}
        }
    }
}
