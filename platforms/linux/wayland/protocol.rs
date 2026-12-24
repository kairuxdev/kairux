//! Objects this host uses, and the wire tables of the
//! extensions that `libwayland-client` does not carry.
//!
//! Tables follow the upstream XML: requests and events in
//! order, each with its signature (`?` nullable, digits the
//! version that added it) and the interfaces of its objects.

macro_rules! kinds {
    ($($variant:ident $name:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(super) enum Kind { $($variant,)* }

        impl Kind {
            pub(super) const ALL: &'static [Kind] = &[$(Kind::$variant,)*];

            pub(super) const fn name(self) -> &'static str {
                match self { $(Kind::$variant => $name,)* }
            }
        }
    };
}

kinds! {
    Registry "wl_registry",
    Callback "wl_callback",
    Compositor "wl_compositor",
    Surface "wl_surface",
    Shm "wl_shm",
    ShmPool "wl_shm_pool",
    Buffer "wl_buffer",
    Seat "wl_seat",
    Pointer "wl_pointer",
    Keyboard "wl_keyboard",
    Touch "wl_touch",
    Output "wl_output",
    DataDeviceManager "wl_data_device_manager",
    DataDevice "wl_data_device",
    DataSource "wl_data_source",
    DataOffer "wl_data_offer",
    WmBase "xdg_wm_base",
    XdgSurface "xdg_surface",
    Toplevel "xdg_toplevel",
    DecorationManager "zxdg_decoration_manager_v1",
    Decoration "zxdg_toplevel_decoration_v1",
    Viewporter "wp_viewporter",
    Viewport "wp_viewport",
    FractionalScaleManager "wp_fractional_scale_manager_v1",
    FractionalScale "wp_fractional_scale_v1",
    CursorShapeManager "wp_cursor_shape_manager_v1",
    CursorShapeDevice "wp_cursor_shape_device_v1",
    TextInputManager "zwp_text_input_manager_v3",
    TextInput "zwp_text_input_v3",
}

impl Kind {
    /// Declared by `libwayland-client` itself.
    pub(super) fn is_core(self) -> bool {
        self.name().starts_with("wl_")
    }
}

pub(super) type Message = (&'static str, &'static str, &'static [&'static str]);

pub(super) struct Extension {
    pub(super) kind: Kind,
    pub(super) version: u32,
    pub(super) requests: &'static [Message],
    pub(super) events: &'static [Message],
}

pub(super) const EXTENSIONS: &[Extension] = &[
    Extension {
        kind: Kind::WmBase,
        version: 6,
        requests: &[
            ("destroy", "", &[]),
            ("create_positioner", "n", &[]),
            ("get_xdg_surface", "no", &["xdg_surface", "wl_surface"]),
            ("pong", "u", &[]),
        ],
        events: &[("ping", "u", &[])],
    },
    Extension {
        kind: Kind::XdgSurface,
        version: 6,
        requests: &[
            ("destroy", "", &[]),
            ("get_toplevel", "n", &["xdg_toplevel"]),
            ("get_popup", "n?oo", &["", "xdg_surface", ""]),
            ("set_window_geometry", "iiii", &[]),
            ("ack_configure", "u", &[]),
        ],
        events: &[("configure", "u", &[])],
    },
    Extension {
        kind: Kind::Toplevel,
        version: 6,
        requests: &[
            ("destroy", "", &[]),
            ("set_parent", "?o", &["xdg_toplevel"]),
            ("set_title", "s", &[]),
            ("set_app_id", "s", &[]),
            ("show_window_menu", "ouii", &["wl_seat"]),
            ("move", "ou", &["wl_seat"]),
            ("resize", "ouu", &["wl_seat"]),
            ("set_max_size", "ii", &[]),
            ("set_min_size", "ii", &[]),
            ("set_maximized", "", &[]),
            ("unset_maximized", "", &[]),
            ("set_fullscreen", "?o", &["wl_output"]),
            ("unset_fullscreen", "", &[]),
            ("set_minimized", "", &[]),
        ],
        events: &[
            ("configure", "iia", &[]),
            ("close", "", &[]),
            ("configure_bounds", "4ii", &[]),
            ("wm_capabilities", "5a", &[]),
        ],
    },
    Extension {
        kind: Kind::DecorationManager,
        version: 1,
        requests: &[
            ("destroy", "", &[]),
            (
                "get_toplevel_decoration",
                "no",
                &["zxdg_toplevel_decoration_v1", "xdg_toplevel"],
            ),
        ],
        events: &[],
    },
    Extension {
        kind: Kind::Decoration,
        version: 1,
        requests: &[
            ("destroy", "", &[]),
            ("set_mode", "u", &[]),
            ("unset_mode", "", &[]),
        ],
        events: &[("configure", "u", &[])],
    },
    Extension {
        kind: Kind::Viewporter,
        version: 1,
        requests: &[
            ("destroy", "", &[]),
            ("get_viewport", "no", &["wp_viewport", "wl_surface"]),
        ],
        events: &[],
    },
    Extension {
        kind: Kind::Viewport,
        version: 1,
        requests: &[
            ("destroy", "", &[]),
            ("set_source", "ffff", &[]),
            ("set_destination", "ii", &[]),
        ],
        events: &[],
    },
    Extension {
        kind: Kind::FractionalScaleManager,
        version: 1,
        requests: &[
            ("destroy", "", &[]),
            (
                "get_fractional_scale",
                "no",
                &["wp_fractional_scale_v1", "wl_surface"],
            ),
        ],
        events: &[],
    },
    Extension {
        kind: Kind::FractionalScale,
        version: 1,
        requests: &[("destroy", "", &[])],
        events: &[("preferred_scale", "u", &[])],
    },
    Extension {
        kind: Kind::CursorShapeManager,
        version: 1,
        requests: &[
            ("destroy", "", &[]),
            (
                "get_pointer",
                "no",
                &["wp_cursor_shape_device_v1", "wl_pointer"],
            ),
            (
                "get_tablet_tool_v2",
                "no",
                &["wp_cursor_shape_device_v1", ""],
            ),
        ],
        events: &[],
    },
    Extension {
        kind: Kind::CursorShapeDevice,
        version: 1,
        requests: &[("destroy", "", &[]), ("set_shape", "uu", &[])],
        events: &[],
    },
    Extension {
        kind: Kind::TextInputManager,
        version: 1,
        requests: &[
            ("destroy", "", &[]),
            ("get_text_input", "no", &["zwp_text_input_v3", "wl_seat"]),
        ],
        events: &[],
    },
    Extension {
        kind: Kind::TextInput,
        version: 1,
        requests: &[
            ("destroy", "", &[]),
            ("enable", "", &[]),
            ("disable", "", &[]),
            ("set_surrounding_text", "sii", &[]),
            ("set_text_change_cause", "u", &[]),
            ("set_content_type", "uu", &[]),
            ("set_cursor_rectangle", "iiii", &[]),
            ("commit", "", &[]),
        ],
        events: &[
            ("enter", "o", &["wl_surface"]),
            ("leave", "o", &["wl_surface"]),
            ("preedit_string", "?sii", &[]),
            ("commit_string", "?s", &[]),
            ("delete_surrounding_text", "uu", &[]),
            ("done", "u", &[]),
        ],
    },
];

/// Request opcodes, by object.
pub(super) mod req {
    pub(crate) const COMPOSITOR_CREATE_SURFACE: u32 = 0;
    pub(crate) const SURFACE_ATTACH: u32 = 1;
    pub(crate) const SURFACE_FRAME: u32 = 3;
    pub(crate) const SURFACE_COMMIT: u32 = 6;
    pub(crate) const SURFACE_SET_BUFFER_SCALE: u32 = 8;
    pub(crate) const SURFACE_DAMAGE_BUFFER: u32 = 9;
    pub(crate) const SHM_CREATE_POOL: u32 = 0;
    pub(crate) const POOL_CREATE_BUFFER: u32 = 0;
    pub(crate) const POOL_DESTROY: u32 = 1;
    pub(crate) const BUFFER_DESTROY: u32 = 0;
    pub(crate) const SEAT_GET_POINTER: u32 = 0;
    pub(crate) const SEAT_GET_KEYBOARD: u32 = 1;
    pub(crate) const SEAT_GET_TOUCH: u32 = 2;
    pub(crate) const POINTER_SET_CURSOR: u32 = 0;
    pub(crate) const POINTER_RELEASE: u32 = 1;
    pub(crate) const KEYBOARD_RELEASE: u32 = 0;
    pub(crate) const TOUCH_RELEASE: u32 = 0;
    pub(crate) const OUTPUT_RELEASE: u32 = 0;
    pub(crate) const DATA_MANAGER_CREATE_SOURCE: u32 = 0;
    pub(crate) const DATA_MANAGER_GET_DEVICE: u32 = 1;
    pub(crate) const SOURCE_OFFER: u32 = 0;
    pub(crate) const SOURCE_DESTROY: u32 = 1;
    pub(crate) const DEVICE_SET_SELECTION: u32 = 1;
    pub(crate) const OFFER_RECEIVE: u32 = 1;
    pub(crate) const OFFER_DESTROY: u32 = 2;
    pub(crate) const WM_GET_XDG_SURFACE: u32 = 2;
    pub(crate) const WM_PONG: u32 = 3;
    pub(crate) const XDG_GET_TOPLEVEL: u32 = 1;
    pub(crate) const XDG_ACK_CONFIGURE: u32 = 4;
    pub(crate) const TOPLEVEL_SET_TITLE: u32 = 2;
    pub(crate) const TOPLEVEL_SET_APP_ID: u32 = 3;
    pub(crate) const TOPLEVEL_SET_MIN_SIZE: u32 = 8;
    pub(crate) const DECORATION_GET: u32 = 1;
    pub(crate) const DECORATION_SET_MODE: u32 = 1;
    pub(crate) const VIEWPORTER_GET: u32 = 1;
    pub(crate) const VIEWPORT_SET_DESTINATION: u32 = 2;
    pub(crate) const FRACTIONAL_GET: u32 = 1;
    pub(crate) const CURSOR_SHAPE_GET_POINTER: u32 = 1;
    pub(crate) const CURSOR_SHAPE_SET: u32 = 1;
    pub(crate) const TEXT_INPUT_GET: u32 = 1;
    pub(crate) const TEXT_INPUT_ENABLE: u32 = 1;
    pub(crate) const TEXT_INPUT_DISABLE: u32 = 2;
    pub(crate) const TEXT_INPUT_COMMIT: u32 = 7;
}
