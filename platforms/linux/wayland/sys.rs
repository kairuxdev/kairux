//! Client side of the Wayland wire through a runtime-loaded
//! `libwayland-client` (no link-time dependency: systems
//! without it use the X11 host).
//!
//! Every event of every object goes through one dispatcher
//! that copies its arguments into owned Rust values and
//! queues them; the host handles the queue in safe code,
//! outside of libwayland's callbacks.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::ptr;
use std::time::Duration;

use super::protocol::{EXTENSIONS, Kind, Message};

unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn poll(fds: *mut PollFd, count: std::ffi::c_ulong, timeout: c_int) -> c_int;
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

const RTLD_NOW: c_int = 2;
const POLLIN: i16 = 1;

/// Waits until one descriptor is readable (or closed) and
/// reports each; `None` blocks indefinitely.
pub(super) fn wait_readable<const N: usize>(
    fds: [RawFd; N],
    timeout: Option<Duration>,
) -> io::Result<[bool; N]> {
    let mut polled = fds.map(|fd| PollFd {
        fd,
        events: POLLIN,
        revents: 0,
    });
    // Rounded up: waking early would only spin.
    let millis = timeout.map_or(-1, |t| {
        c_int::try_from(t.as_micros().div_ceil(1000)).unwrap_or(c_int::MAX)
    });
    // SAFETY: `polled` is a live array of N entries.
    if unsafe { poll(polled.as_mut_ptr(), N as _, millis) } < 0 {
        let error = io::Error::last_os_error();
        // A signal is an early wake-up; callers loop anyway.
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
        return Ok([false; N]);
    }
    Ok(polled.map(|entry| entry.revents != 0))
}

/// Entry points of one shared library.
pub(super) struct Library(*mut c_void);

impl Library {
    pub(super) fn open(name: &CStr) -> Option<Self> {
        // SAFETY: C string; the handle is never closed, so
        // everything resolved from it stays valid.
        let handle = unsafe { dlopen(name.as_ptr(), RTLD_NOW) };
        (!handle.is_null()).then_some(Self(handle))
    }

    pub(super) fn symbol(&self, name: &CStr) -> Option<*mut c_void> {
        // SAFETY: live handle and C string.
        let symbol = unsafe { dlsym(self.0, name.as_ptr()) };
        (!symbol.is_null()).then_some(symbol)
    }

    /// # Safety
    ///
    /// `F` must be the `extern "C"` function pointer type of
    /// `name` in the library's header.
    pub(super) unsafe fn function<F: Copy>(&self, name: &CStr) -> Option<F> {
        const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
        self.symbol(name)
            .map(|symbol| unsafe { std::mem::transmute_copy(&symbol) })
    }
}

pub(super) type Proxy = *mut c_void;

/// `struct wl_interface` (wayland-util.h).
#[repr(C)]
pub(super) struct Interface {
    name: *const c_char,
    version: c_int,
    method_count: c_int,
    methods: *const RawMessage,
    event_count: c_int,
    events: *const RawMessage,
}

/// `struct wl_message`.
#[repr(C)]
struct RawMessage {
    name: *const c_char,
    signature: *const c_char,
    types: *const *const Interface,
}

#[repr(C)]
struct RawArray {
    size: usize,
    alloc: usize,
    data: *mut c_void,
}

/// `union wl_argument`.
#[repr(C)]
#[derive(Clone, Copy)]
union RawArg {
    i: i32,
    u: u32,
    s: *const c_char,
    o: Proxy,
    a: *const RawArray,
}

/// One request argument.
#[derive(Clone, Copy)]
pub(super) enum Arg<'a> {
    Int(i32),
    Uint(u32),
    Str(&'a CStr),
    /// Null for an absent nullable object.
    Object(Proxy),
    /// Placeholder where the created object goes.
    New,
    /// Borrowed; libwayland duplicates it before sending.
    Fd(RawFd),
}

/// One event argument, owned.
#[derive(Debug)]
pub(super) enum Value {
    Int(i32),
    Uint(u32),
    Fixed(f64),
    Str(Option<String>),
    Object(Proxy),
    Array,
    Fd(OwnedFd),
}

#[derive(Debug)]
pub(super) struct WlEvent {
    pub(super) kind: Kind,
    pub(super) target: Proxy,
    pub(super) opcode: u32,
    pub(super) args: Vec<Value>,
}

impl WlEvent {
    pub(super) fn int(&self, index: usize) -> i32 {
        match self.args.get(index) {
            Some(Value::Int(value)) => *value,
            Some(Value::Uint(value)) => *value as i32,
            _ => 0,
        }
    }

    pub(super) fn uint(&self, index: usize) -> u32 {
        self.int(index) as u32
    }

    pub(super) fn fixed(&self, index: usize) -> f64 {
        match self.args.get(index) {
            Some(Value::Fixed(value)) => *value,
            _ => 0.0,
        }
    }

    pub(super) fn text(&self, index: usize) -> &str {
        match self.args.get(index) {
            Some(Value::Str(Some(value))) => value,
            _ => "",
        }
    }

    pub(super) fn object(&self, index: usize) -> Proxy {
        match self.args.get(index) {
            Some(Value::Object(proxy)) => *proxy,
            _ => ptr::null_mut(),
        }
    }

    pub(super) fn take_fd(&mut self, index: usize) -> Option<OwnedFd> {
        match self.args.get_mut(index) {
            Some(slot @ Value::Fd(_)) => match std::mem::replace(slot, Value::Array) {
                Value::Fd(fd) => Some(fd),
                _ => None,
            },
            _ => None,
        }
    }
}

type Dispatcher = unsafe extern "C" fn(
    *const c_void,
    *mut c_void,
    u32,
    *const RawMessage,
    *const RawArg,
) -> c_int;

struct Functions {
    connect: unsafe extern "C" fn(*const c_char) -> Proxy,
    disconnect: unsafe extern "C" fn(Proxy),
    get_fd: unsafe extern "C" fn(Proxy) -> c_int,
    get_error: unsafe extern "C" fn(Proxy) -> c_int,
    flush: unsafe extern "C" fn(Proxy) -> c_int,
    roundtrip: unsafe extern "C" fn(Proxy) -> c_int,
    dispatch_pending: unsafe extern "C" fn(Proxy) -> c_int,
    prepare_read: unsafe extern "C" fn(Proxy) -> c_int,
    read_events: unsafe extern "C" fn(Proxy) -> c_int,
    cancel_read: unsafe extern "C" fn(Proxy),
    marshal: unsafe extern "C" fn(Proxy, u32, *const Interface, u32, u32, *mut RawArg) -> Proxy,
    add_dispatcher: AddDispatcher,
    version: unsafe extern "C" fn(Proxy) -> u32,
    destroy: unsafe extern "C" fn(Proxy),
}

const MARSHAL_FLAG_DESTROY: u32 = 1;

type AddDispatcher = unsafe extern "C" fn(Proxy, Dispatcher, *const c_void, *mut c_void) -> c_int;

/// What the dispatcher needs to know about one kind of object.
struct Context {
    kind: Kind,
    shared: *const Shared,
}

struct Shared {
    queue: RefCell<VecDeque<WlEvent>>,
    add_dispatcher: AddDispatcher,
    /// Indexed by `Kind`; filled once the box has its address.
    contexts: Vec<Context>,
}

impl Shared {
    fn listen(&self, proxy: Proxy, kind: Kind) {
        let context = &raw const self.contexts[kind as usize];
        // SAFETY: a live proxy of `kind`; the context lives in
        // the connection's box, which outlives every callback.
        unsafe { (self.add_dispatcher)(proxy, dispatch, context.cast(), ptr::null_mut()) };
    }
}

pub(super) struct Connection {
    display: Proxy,
    functions: Functions,
    interfaces: HashMap<&'static str, *const Interface>,
    shared: Box<Shared>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: opened by `open`, closed once. Frees the
        // connection's objects; no callback runs afterwards.
        unsafe { (self.functions.disconnect)(self.display) };
    }
}

/// Queues one event with owned arguments.
///
/// # Safety
///
/// Called by libwayland with the context registered in
/// `Shared::listen` and arguments that match `message`.
unsafe extern "C" fn dispatch(
    context: *const c_void,
    target: *mut c_void,
    opcode: u32,
    message: *const RawMessage,
    args: *const RawArg,
) -> c_int {
    let context = unsafe { &*context.cast::<Context>() };
    let shared = unsafe { &*context.shared };
    let signature = unsafe { CStr::from_ptr((*message).signature) }.to_bytes();
    let mut values = Vec::new();
    for code in signature.iter().filter(|c| c.is_ascii_alphabetic()) {
        let arg = unsafe { *args.add(values.len()) };
        values.push(unsafe {
            match code {
                b'i' => Value::Int(arg.i),
                b'u' => Value::Uint(arg.u),
                b'f' => Value::Fixed(f64::from(arg.i) / 256.0),
                b's' => Value::Str(
                    (!arg.s.is_null())
                        .then(|| CStr::from_ptr(arg.s).to_string_lossy().into_owned()),
                ),
                b'h' => Value::Fd(OwnedFd::from_raw_fd(arg.i)),
                b'a' => Value::Array,
                _ => Value::Object(arg.o),
            }
        });
    }
    // The only object the server creates. It must listen now:
    // its first events may already be queued behind this one.
    if context.kind == Kind::DataDevice
        && opcode == 0
        && let Some(Value::Object(offer)) = values.first()
    {
        shared.listen(*offer, Kind::DataOffer);
    }
    shared.queue.borrow_mut().push_back(WlEvent {
        kind: context.kind,
        target,
        opcode,
        args: values,
    });
    0
}

/// Copies a protocol table into the C layout. Leaked: proxies
/// refer to it until the process ends, and there is one
/// connection per run.
fn build_messages(
    messages: &'static [Message],
    interfaces: &HashMap<&'static str, *const Interface>,
) -> *const RawMessage {
    let built: Vec<RawMessage> = messages
        .iter()
        .map(|&(name, signature, types)| {
            let count = signature.bytes().filter(u8::is_ascii_alphabetic).count();
            let types: Vec<*const Interface> = (0..count)
                .map(|index| {
                    types
                        .get(index)
                        .and_then(|name| interfaces.get(name))
                        .copied()
                        .unwrap_or(ptr::null())
                })
                .collect();
            RawMessage {
                name: leak_string(name),
                signature: leak_string(signature),
                types: Box::leak(types.into_boxed_slice()).as_ptr(),
            }
        })
        .collect();
    Box::leak(built.into_boxed_slice()).as_ptr()
}

fn leak_string(text: &str) -> *const c_char {
    CString::new(text).expect("protocol name").into_raw()
}

impl Connection {
    /// Connects to the session's compositor; `None` without
    /// one, or without a usable `libwayland-client`.
    pub(super) fn open() -> Option<Self> {
        let library = Library::open(c"libwayland-client.so.0")?;
        // SAFETY: signatures from wayland-client-core.h. The
        // `_flags` variant requires libwayland 1.20 (2021).
        let functions = unsafe {
            Functions {
                connect: library.function(c"wl_display_connect")?,
                disconnect: library.function(c"wl_display_disconnect")?,
                get_fd: library.function(c"wl_display_get_fd")?,
                get_error: library.function(c"wl_display_get_error")?,
                flush: library.function(c"wl_display_flush")?,
                roundtrip: library.function(c"wl_display_roundtrip")?,
                dispatch_pending: library.function(c"wl_display_dispatch_pending")?,
                prepare_read: library.function(c"wl_display_prepare_read")?,
                read_events: library.function(c"wl_display_read_events")?,
                cancel_read: library.function(c"wl_display_cancel_read")?,
                marshal: library.function(c"wl_proxy_marshal_array_flags")?,
                add_dispatcher: library.function(c"wl_proxy_add_dispatcher")?,
                version: library.function(c"wl_proxy_get_version")?,
                destroy: library.function(c"wl_proxy_destroy")?,
            }
        };
        let mut interfaces: HashMap<&'static str, *const Interface> = HashMap::new();
        for kind in Kind::ALL.iter().filter(|kind| kind.is_core()) {
            let symbol = CString::new(format!("{}_interface", kind.name())).ok()?;
            interfaces.insert(kind.name(), library.symbol(&symbol)?.cast());
        }
        // Extensions refer to each other: reserve every
        // address first, then fill them in.
        let slots: Vec<*mut Interface> = EXTENSIONS
            .iter()
            .map(|extension| {
                let slot = Box::into_raw(Box::new(Interface {
                    name: ptr::null(),
                    version: 0,
                    method_count: 0,
                    methods: ptr::null(),
                    event_count: 0,
                    events: ptr::null(),
                }));
                interfaces.insert(extension.kind.name(), slot);
                slot
            })
            .collect();
        for (extension, slot) in EXTENSIONS.iter().zip(slots) {
            let interface = Interface {
                name: leak_string(extension.kind.name()),
                version: extension.version as c_int,
                method_count: extension.requests.len() as c_int,
                methods: build_messages(extension.requests, &interfaces),
                event_count: extension.events.len() as c_int,
                events: build_messages(extension.events, &interfaces),
            };
            // SAFETY: allocated above, not yet shared.
            unsafe { slot.write(interface) };
        }
        // SAFETY: null selects the session's WAYLAND_DISPLAY.
        let display = unsafe { (functions.connect)(ptr::null()) };
        if display.is_null() {
            return None;
        }
        let mut shared = Box::new(Shared {
            queue: RefCell::default(),
            add_dispatcher: functions.add_dispatcher,
            contexts: Vec::new(),
        });
        let address: *const Shared = &raw const *shared;
        shared.contexts = Kind::ALL
            .iter()
            .map(|&kind| Context {
                kind,
                shared: address,
            })
            .collect();
        Some(Self {
            display,
            functions,
            interfaces,
            shared,
        })
    }

    pub(super) fn display(&self) -> Proxy {
        self.display
    }

    fn marshal(
        &self,
        proxy: Proxy,
        opcode: u32,
        creates: Option<(Kind, u32)>,
        flags: u32,
        args: &[Arg],
    ) -> Proxy {
        if proxy.is_null() {
            return ptr::null_mut();
        }
        let mut raw: Vec<RawArg> = args
            .iter()
            .map(|arg| match *arg {
                Arg::Int(i) => RawArg { i },
                Arg::Uint(u) => RawArg { u },
                Arg::Str(text) => RawArg { s: text.as_ptr() },
                Arg::Object(o) => RawArg { o },
                Arg::New => RawArg { o: ptr::null_mut() },
                Arg::Fd(i) => RawArg { i },
            })
            .collect();
        let interface = creates.map_or(ptr::null(), |(kind, _)| self.interfaces[kind.name()]);
        // SAFETY: `proxy` is a live object of this connection
        // and every caller passes the arguments that its
        // request declares.
        let created = unsafe {
            let version =
                creates.map_or_else(|| (self.functions.version)(proxy), |(_, version)| version);
            (self.functions.marshal)(proxy, opcode, interface, version, flags, raw.as_mut_ptr())
        };
        if let Some((kind, _)) = creates
            && !created.is_null()
        {
            self.shared.listen(created, kind);
        }
        created
    }

    pub(super) fn request(&self, proxy: Proxy, opcode: u32, args: &[Arg]) {
        self.marshal(proxy, opcode, None, 0, args);
    }

    /// Sends a request that creates an object of `kind`, with
    /// the version of its parent.
    pub(super) fn create(&self, parent: Proxy, opcode: u32, kind: Kind, args: &[Arg]) -> Proxy {
        if parent.is_null() {
            return ptr::null_mut();
        }
        // SAFETY: live proxy.
        let version = unsafe { (self.functions.version)(parent) };
        self.marshal(parent, opcode, Some((kind, version)), 0, args)
    }

    /// Sends a destructor request and releases the object.
    pub(super) fn destroy(&self, proxy: Proxy, opcode: u32) {
        self.marshal(proxy, opcode, None, MARSHAL_FLAG_DESTROY, &[]);
    }

    /// Releases an object that has no destructor request,
    /// such as a callback that already fired.
    pub(super) fn release(&self, proxy: Proxy) {
        // SAFETY: live proxy, not used afterwards.
        unsafe { (self.functions.destroy)(proxy) };
    }

    pub(super) fn registry(&self) -> Proxy {
        self.marshal(self.display, 1, Some((Kind::Registry, 1)), 0, &[Arg::New])
    }

    pub(super) fn bind(&self, registry: Proxy, name: u32, kind: Kind, version: u32) -> Proxy {
        let interface = CString::new(kind.name()).expect("protocol name");
        self.marshal(
            registry,
            0,
            Some((kind, version)),
            0,
            &[
                Arg::Uint(name),
                Arg::Str(&interface),
                Arg::Uint(version),
                Arg::New,
            ],
        )
    }

    pub(super) fn version(&self, proxy: Proxy) -> u32 {
        // SAFETY: live proxy.
        unsafe { (self.functions.version)(proxy) }
    }

    /// Sends what is buffered. A full socket keeps the rest
    /// for the next call.
    pub(super) fn flush(&self) {
        // SAFETY: live connection.
        unsafe { (self.functions.flush)(self.display) };
    }

    fn check(&self, result: c_int) -> io::Result<()> {
        if result >= 0 {
            return Ok(());
        }
        // SAFETY: live connection.
        let code = unsafe { (self.functions.get_error)(self.display) };
        Err(io::Error::other(format!(
            "the Wayland connection failed: {}",
            io::Error::from_raw_os_error(code)
        )))
    }

    /// Waits until the compositor has processed every
    /// request sent so far; its replies are then queued.
    pub(super) fn roundtrip(&self) -> io::Result<()> {
        // SAFETY: live connection, never called from `dispatch`.
        self.check(unsafe { (self.functions.roundtrip)(self.display) })
    }

    pub(super) fn next_event(&self) -> Option<WlEvent> {
        self.shared.queue.borrow_mut().pop_front()
    }

    /// Waits for events, for `wake` or for the timeout, and
    /// queues what arrived. Returns whether `wake` fired.
    pub(super) fn wait(&self, wake: RawFd, timeout: Option<Duration>) -> io::Result<bool> {
        // SAFETY (whole body): the documented prepare/read
        // sequence of wl_display_prepare_read, on the thread
        // that owns the connection.
        while unsafe { (self.functions.prepare_read)(self.display) } != 0 {
            self.check(unsafe { (self.functions.dispatch_pending)(self.display) })?;
        }
        self.flush();
        let pending = !self.shared.queue.borrow().is_empty();
        let timeout = if pending {
            Some(Duration::ZERO)
        } else {
            timeout
        };
        let fd = unsafe { (self.functions.get_fd)(self.display) };
        let ready = wait_readable([fd, wake], timeout);
        if matches!(ready, Ok([true, _])) {
            self.check(unsafe { (self.functions.read_events)(self.display) })?;
        } else {
            unsafe { (self.functions.cancel_read)(self.display) };
        }
        let [_, woken] = ready?;
        self.check(unsafe { (self.functions.dispatch_pending)(self.display) })?;
        Ok(woken)
    }
}
