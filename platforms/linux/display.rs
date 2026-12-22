//! Linux native display discovery (KCP.01D): XRandR monitor
//! enumeration through a runtime-loaded `libXrandr` (no
//! link-time dependency — a missing library or extension is
//! a documented fallback, never a startup failure),
//! deterministic monitor selection, and effective-density
//! resolution with explicit provenance.
//!
//! Ownership: every native result is copied into owned Rust
//! data before the native structures are released
//! (`XRRFreeMonitors` / `XFree`). The library handle itself
//! is intentionally never `dlclose`d, mirroring the Vulkan
//! loader policy: entry points resolved from it stay valid
//! for the host's lifetime.
//!
//! Monitor geometry is supplementary diagnostics and
//! selection input only. The drawable surface reported by
//! X11 window events remains the sole authority for
//! `SurfaceMetrics`; monitor dimensions never become
//! layout constraints.

use std::ffi::{CStr, c_char, c_int, c_uint, c_ulong, c_ushort, c_void};
use std::ptr;
use std::time::Duration;

use super::x11::*;
use crate::runtime::DensitySource;

#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

const RTLD_NOW: c_int = 2;

/// X11 `Bool` is `int` in the Xlib ABI.
type Bool = c_int;
/// `RROutput` is an `XID` (`unsigned long` on LP64, randr.h).
type RROutput = c_ulong;

/// `XRRMonitorInfo` (Xrandr.h, RandR 1.5). Layout verified
/// against the system header; the size assertion guards
/// the LP64 ABI on supported targets.
#[repr(C)]
struct MonitorInfoRaw {
    name: c_ulong,
    primary: Bool,
    automatic: Bool,
    noutput: c_int,
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    mwidth: c_int,
    mheight: c_int,
    outputs: *const RROutput,
}

const _: () = assert!(std::mem::size_of::<MonitorInfoRaw>() == 56);

type QueryExtensionFn = unsafe extern "C" fn(*mut Display, *mut c_int, *mut c_int) -> Bool;
type QueryVersionFn = unsafe extern "C" fn(*mut Display, *mut c_int, *mut c_int) -> c_int;
type SelectInputFn = unsafe extern "C" fn(*mut Display, Window, c_int);
type GetMonitorsFn =
    unsafe extern "C" fn(*mut Display, Window, Bool, *mut c_int) -> *mut MonitorInfoRaw;
type FreeMonitorsFn = unsafe extern "C" fn(*mut MonitorInfoRaw);

// RandR 1.2 structures used to resolve each active output's mode.
#[repr(C)]
struct ModeInfoRaw {
    id: c_ulong,
    width: c_uint,
    height: c_uint,
    dot_clock: c_ulong,
    h_sync_start: c_uint,
    h_sync_end: c_uint,
    h_total: c_uint,
    h_skew: c_uint,
    v_sync_start: c_uint,
    v_sync_end: c_uint,
    v_total: c_uint,
    name: *mut c_char,
    name_length: c_uint,
    flags: c_ulong,
}

#[repr(C)]
struct ScreenResourcesRaw {
    timestamp: c_ulong,
    config_timestamp: c_ulong,
    ncrtc: c_int,
    crtcs: *mut c_ulong,
    noutput: c_int,
    outputs: *mut RROutput,
    nmode: c_int,
    modes: *mut ModeInfoRaw,
}

#[repr(C)]
struct CrtcInfoRaw {
    timestamp: c_ulong,
    x: c_int,
    y: c_int,
    width: c_uint,
    height: c_uint,
    mode: c_ulong,
    rotation: c_ushort,
    noutput: c_int,
    outputs: *mut RROutput,
    rotations: c_ushort,
    npossible: c_int,
    possible: *mut RROutput,
}

type ResourcesFn = unsafe extern "C" fn(*mut Display, Window) -> *mut ScreenResourcesRaw;
type FreeResourcesFn = unsafe extern "C" fn(*mut ScreenResourcesRaw);
type CrtcFn =
    unsafe extern "C" fn(*mut Display, *mut ScreenResourcesRaw, c_ulong) -> *mut CrtcInfoRaw;
type FreeCrtcFn = unsafe extern "C" fn(*mut CrtcInfoRaw);

struct RateQueries {
    resources: ResourcesFn,
    free_resources: FreeResourcesFn,
    crtc: CrtcFn,
    free_crtc: FreeCrtcFn,
}

fn mode_interval(clock: c_ulong, h_total: u32, v_total: u32, flags: c_ulong) -> Option<Duration> {
    if clock == 0 || h_total == 0 || v_total == 0 {
        return None;
    }
    let mut hz = clock as f64 / f64::from(h_total) / f64::from(v_total);
    if flags & 0x10 != 0 {
        hz *= 2.0; // Interlaced mode.
    }
    if flags & 0x20 != 0 {
        hz *= 0.5; // Double scan.
    }
    (1.0..=1000.0)
        .contains(&hz)
        .then(|| Duration::from_secs_f64(1.0 / hz))
}

impl RateQueries {
    fn load(resolve: &impl Fn(&'static CStr) -> Option<usize>) -> Option<Self> {
        // SAFETY: symbols have the signatures declared by Xrandr.h.
        Some(Self {
            resources: unsafe {
                std::mem::transmute::<usize, ResourcesFn>(resolve(c"XRRGetScreenResourcesCurrent")?)
            },
            free_resources: unsafe {
                std::mem::transmute::<usize, FreeResourcesFn>(resolve(c"XRRFreeScreenResources")?)
            },
            crtc: unsafe { std::mem::transmute::<usize, CrtcFn>(resolve(c"XRRGetCrtcInfo")?) },
            free_crtc: unsafe {
                std::mem::transmute::<usize, FreeCrtcFn>(resolve(c"XRRFreeCrtcInfo")?)
            },
        })
    }

    fn intervals(
        &self,
        display: *mut Display,
        root: Window,
    ) -> std::collections::HashMap<RROutput, Duration> {
        let mut result = std::collections::HashMap::new();
        // SAFETY: display and root are live. The resource arrays and CRTC
        // arrays are read only while their owning XRandR allocation is live.
        unsafe {
            let resources = (self.resources)(display, root);
            if resources.is_null() {
                return result;
            }
            let r = &*resources;
            if r.ncrtc > 0 && !r.crtcs.is_null() && r.nmode > 0 && !r.modes.is_null() {
                let modes = std::slice::from_raw_parts(r.modes, r.nmode as usize);
                for &id in std::slice::from_raw_parts(r.crtcs, r.ncrtc as usize) {
                    let crtc = (self.crtc)(display, resources, id);
                    if crtc.is_null() {
                        continue;
                    }
                    let c = &*crtc;
                    if c.noutput > 0
                        && !c.outputs.is_null()
                        && let Some(mode) = modes.iter().find(|m| m.id == c.mode)
                        && let Some(interval) =
                            mode_interval(mode.dot_clock, mode.h_total, mode.v_total, mode.flags)
                    {
                        for &output in std::slice::from_raw_parts(c.outputs, c.noutput as usize) {
                            result.insert(output, interval);
                        }
                    }
                    (self.free_crtc)(crtc);
                }
            }
            (self.free_resources)(resources);
        }
        result
    }
}

/// Owned copy of one active monitor's geometry. Physical
/// millimeters are deliberately not retained: physical DPI
/// is never used as the effective UI density (KCP.01D §8),
/// and unused fields would be dead data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MonitorInfo {
    pub(super) name: String,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) primary: bool,
    pub(super) refresh_interval: Option<Duration>,
}

/// Loaded libXrandr entry points plus the extension event
/// base. Construction is all-or-nothing: any missing
/// library, symbol, extension, or a server older than
/// RandR 1.5 yields `None` (safe fallback).
struct RandR {
    select_input: SelectInputFn,
    get_monitors: GetMonitorsFn,
    free_monitors: FreeMonitorsFn,
    event_base: c_int,
    rates: Option<RateQueries>,
}

impl RandR {
    /// Loads `libXrandr.so.2` with the platform `dlopen`
    /// (same pattern as the Vulkan loader) and resolves the
    /// entry points this host needs.
    ///
    /// # Safety invariants
    ///
    /// `display` is the live X11 connection owned by the
    /// caller. Extension/version queries are synchronous
    /// round trips on that connection. All returned
    /// pointers are either copied out immediately or kept
    /// as opaque handles; the library is never unloaded.
    fn load(display: *mut Display) -> Option<Self> {
        // SAFETY: fixed C string; dlopen with RTLD_NOW
        // resolves all undefined symbols at load or fails
        // cleanly with null.
        let handle = unsafe { dlopen(c"libXrandr.so.2".as_ptr(), RTLD_NOW) };
        if handle.is_null() {
            return None;
        }
        let resolve = |name: &'static CStr| -> Option<usize> {
            // SAFETY: `handle` came from the dlopen above and
            // is never closed during the host lifetime.
            let pointer = unsafe { dlsym(handle, name.as_ptr()) };
            if pointer.is_null() {
                None
            } else {
                Some(pointer as usize)
            }
        };
        let query_extension: QueryExtensionFn =
            unsafe { std::mem::transmute(resolve(c"XRRQueryExtension")?) };
        let query_version: QueryVersionFn =
            unsafe { std::mem::transmute(resolve(c"XRRQueryVersion")?) };
        let select_input: SelectInputFn =
            unsafe { std::mem::transmute(resolve(c"XRRSelectInput")?) };
        let get_monitors: GetMonitorsFn =
            unsafe { std::mem::transmute(resolve(c"XRRGetMonitors")?) };
        let free_monitors: FreeMonitorsFn =
            unsafe { std::mem::transmute(resolve(c"XRRFreeMonitors")?) };

        let (mut event_base, mut error_base) = (0, 0);
        // SAFETY: display is live; out-params are stack locals.
        if unsafe { query_extension(display, &mut event_base, &mut error_base) } == 0 {
            return None;
        }
        let (mut major, mut minor) = (0, 0);
        unsafe { query_version(display, &mut major, &mut minor) };
        // XRRGetMonitors requires RandR 1.5.
        if !(major > 1 || (major == 1 && minor >= 5)) {
            return None;
        }
        Some(Self {
            select_input,
            get_monitors,
            free_monitors,
            event_base,
            rates: RateQueries::load(&resolve),
        })
    }

    /// Refreshes the owned monitor snapshot. A failed query
    /// returns `None`; callers keep the previous snapshot.
    ///
    /// # Safety invariants
    ///
    /// `display`/`root` are the live connection and its root
    /// window. The returned array and each `outputs` array
    /// are released exactly once by `XRRFreeMonitors` after
    /// every field (including the atom name string, copied
    /// then `XFree`d) has been copied into owned data.
    fn refresh_monitors(&self, display: *mut Display, root: Window) -> Option<Vec<MonitorInfo>> {
        let intervals = self
            .rates
            .as_ref()
            .map(|rates| rates.intervals(display, root))
            .unwrap_or_default();
        let mut count: c_int = 0;
        // SAFETY: get_active=1 restricts to active outputs;
        // `count` receives the array length per the header.
        let raw = unsafe { (self.get_monitors)(display, root, 1, &mut count) };
        if raw.is_null() || count < 0 {
            return None;
        }
        let mut monitors = Vec::with_capacity(count as usize);
        for i in 0..count as usize {
            // SAFETY: index within the server-returned array
            // of `count` elements.
            let entry = unsafe { &*raw.add(i) };
            if entry.width <= 0 || entry.height <= 0 {
                continue;
            }
            let name = {
                // SAFETY: XGetAtomName returns an Xlib-owned
                // string (or null); copied below and then
                // released with XFree exactly once.
                let text = unsafe { XGetAtomName(display, entry.name as Atom) };
                if text.is_null() {
                    format!("monitor-{i}")
                } else {
                    // SAFETY: non-null result is a valid
                    // NUL-terminated string owned by Xlib.
                    let copied = unsafe { CStr::from_ptr(text) }
                        .to_string_lossy()
                        .into_owned();
                    unsafe { XFree(text.cast()) };
                    copied
                }
            };
            monitors.push(MonitorInfo {
                name,
                x: entry.x,
                y: entry.y,
                width: entry.width,
                height: entry.height,
                primary: entry.primary != 0,
                // Mirrored outputs may have different modes. Use the
                // slowest known interval for their shared monitor.
                refresh_interval: if entry.noutput > 0 && !entry.outputs.is_null() {
                    unsafe { std::slice::from_raw_parts(entry.outputs, entry.noutput as usize) }
                        .iter()
                        .filter_map(|output| intervals.get(output).copied())
                        .max()
                } else {
                    None
                },
            });
        }
        // SAFETY: matches the allocation returned above;
        // releases the array and every outputs array.
        unsafe { (self.free_monitors)(raw) };
        Some(monitors)
    }
}

/// Cached native display state owned by the Linux host.
/// Refreshed at startup and on RandR change notifications
/// only — never polled per frame.
pub(super) struct DisplayState {
    randr: Option<RandR>,
    pub(super) monitors: Vec<MonitorInfo>,
    xft_dpi: Option<f64>,
    scaling_factor: Option<i32>,
}

impl DisplayState {
    /// Loads RandR (best effort), selects change
    /// notifications on the root window, and takes the
    /// initial snapshot plus settings reads.
    ///
    /// # Safety invariants
    ///
    /// `display`/`root` are the live connection and root
    /// window owned by the caller for the whole session.
    pub(super) fn new(display: *mut Display, root: Window) -> Self {
        let randr = RandR::load(display);
        if let Some(rr) = &randr {
            // RRScreenChangeNotifyMask | RRCrtcChangeNotifyMask
            // | RROutputChangeNotifyMask (randr.h): any of
            // these means "re-read the snapshot", selected
            // once here; the event loop never polls.
            unsafe { (rr.select_input)(display, root, 0b111) };
        }
        let mut state = Self {
            randr,
            monitors: Vec::new(),
            xft_dpi: None,
            scaling_factor: None,
        };
        state.refresh(display, root);
        state
    }

    /// Re-reads monitors and scaling settings after a
    /// native change notification (or at startup). Failed
    /// monitor queries keep the previous snapshot; failed
    /// settings reads clear to absent (next precedence
    /// level applies).
    ///
    /// # Safety invariants
    ///
    /// Same lifetime requirements as `new`.
    pub(super) fn refresh(&mut self, display: *mut Display, root: Window) {
        if let Some(rr) = &self.randr
            && let Some(monitors) = rr.refresh_monitors(display, root)
        {
            self.monitors = monitors;
        }
        self.xft_dpi = read_xft_dpi(display, root);
        self.scaling_factor = read_scaling_factor(display, root);
    }

    /// Whether an X event kind belongs to RandR (screen
    /// change is `base + 0`, notify is `base + 1`).
    pub(super) fn is_randr_event(&self, kind: c_int) -> bool {
        match self.randr.as_ref().map(|rr| rr.event_base) {
            Some(base) => kind == base || kind == base + 1,
            None => false,
        }
    }

    /// Resolves the effective density for the current
    /// snapshot when there is no explicit override.
    pub(super) fn resolved_density(&self, explicit: Option<f32>) -> (f32, DensitySource) {
        resolve_density(explicit, self.scaling_factor, self.xft_dpi)
    }
}

/// Effective-density precedence (KCP.01D §16):
/// explicit override → XSettings window scaling factor
/// (the compositor's effective UI scale) → Xft.dpi hint
/// (font DPI / 96, an estimate) → safe fallback 1.0.
/// Physical panel DPI is never a density source.
///
/// Invalid intermediate values fall through to the next
/// level instead of being clamped into place.
pub(super) fn resolve_density(
    explicit: Option<f32>,
    scaling_factor: Option<i32>,
    xft_dpi: Option<f64>,
) -> (f32, DensitySource) {
    if let Some(value) = explicit
        && value.is_finite()
        && value > 0.0
        && value <= crate::SurfaceMetrics::MAX_DENSITY
    {
        return (value, DensitySource::ExplicitOverride);
    }
    if let Some(factor) = scaling_factor
        && (1..=8).contains(&factor)
    {
        return (factor as f32, DensitySource::XSettings);
    }
    if let Some(dpi) = xft_dpi
        && dpi.is_finite()
        && (24.0..=768.0).contains(&dpi)
    {
        return ((dpi / 96.0) as f32, DensitySource::FontDpiHint);
    }
    (1.0, DensitySource::Fallback)
}

/// Deterministic monitor selection by largest intersection
/// area with the window's root-coordinate rect `(x, y, w,
/// h)`. Ties resolve to the primary monitor, then to the
/// lowest index. With no intersection at all (off-screen
/// or nowhere), the primary monitor wins, else the first.
/// All arithmetic is `i128`, so full-range `i32` geometry
/// cannot overflow.
pub(super) fn select_monitor(
    monitors: &[MonitorInfo],
    window: (i32, i32, i32, i32),
) -> Option<usize> {
    if monitors.is_empty() {
        return None;
    }
    let (wx, wy) = (i128::from(window.0), i128::from(window.1));
    let (wr, wb) = (wx + i128::from(window.2), wy + i128::from(window.3));
    let area = |m: &MonitorInfo| -> i128 {
        let iw = (wr.min(i128::from(m.x) + i128::from(m.width)) - wx.max(i128::from(m.x))).max(0);
        let ih = (wb.min(i128::from(m.y) + i128::from(m.height)) - wy.max(i128::from(m.y))).max(0);
        iw * ih
    };
    let mut best = 0usize;
    let mut best_area = -1i128;
    for (index, monitor) in monitors.iter().enumerate() {
        let candidate = area(monitor);
        let better = candidate > best_area
            || (candidate == best_area && monitor.primary && !monitors[best].primary);
        if better {
            best = index;
            best_area = candidate;
        }
    }
    Some(best)
}

/// Parses `Xft.dpi` from an X resource string
/// (`RESOURCE_MANAGER` contents). Keys match
/// case-insensitively; `!` comment lines are ignored.
pub(super) fn parse_xft_dpi(resources: &str) -> Option<f64> {
    for line in resources.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('!') {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("Xft.dpi") {
            let token = value.split_whitespace().next()?;
            if let Ok(dpi) = token.parse::<f64>()
                && dpi.is_finite()
                && dpi > 0.0
            {
                return Some(dpi);
            }
        }
    }
    None
}

/// Reads `Xft.dpi` from the RESOURCE_MANAGER string, then
/// the XSettings `Gtk/Xft/DPI` int64 (dpi × 1024) when the
/// resource database has no value.
///
/// # Safety invariants
///
/// `display`/`root` are live; the resource string is
/// owned by the connection and only read here.
fn read_xft_dpi(display: *mut Display, root: Window) -> Option<f64> {
    // SAFETY: XResourceManagerString returns a connection-
    // owned NUL-terminated string or null; read-only here.
    let text = unsafe { XResourceManagerString(display) };
    if !text.is_null() {
        // SAFETY: non-null result is a valid NUL-terminated
        // connection-owned string; copied before any use.
        let owned = unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned();
        if let Some(dpi) = parse_xft_dpi(&owned) {
            return Some(dpi);
        }
    }
    read_xsettings(display, root).and_then(|settings| xft_dpi_from_settings(&settings))
}

/// Reads `Gdk/WindowScalingFactor` via XSettings.
///
/// # Safety invariants
///
/// Same lifetime requirements as `read_xft_dpi`.
fn read_scaling_factor(display: *mut Display, root: Window) -> Option<i32> {
    read_xsettings(display, root).and_then(|settings| scaling_factor_from(&settings))
}

/// Reads and parses the `_XSETTINGS_SETTINGS` property.
/// The property is absent under most Wayland compositors
/// (including this project's reference environment);
/// absence is a normal `None`, never an error path.
///
/// # Safety invariants
///
/// `display`/`root` are live. The returned byte buffer is
/// Xlib-owned, copied into a Rust `Vec`, then released
/// with `XFree` exactly once.
fn read_xsettings(display: *mut Display, root: Window) -> Option<Vec<(String, XSettingValue)>> {
    // SAFETY: interning an atom name is a synchronous
    // connection round trip; only_if_exists=0 creates it.
    let atom = unsafe { XInternAtom(display, c"_XSETTINGS_SETTINGS".as_ptr(), 0) };
    let (mut actual_type, mut actual_format, mut nitems, mut bytes_after) =
        (0 as Atom, 0, 0 as c_ulong, 0 as c_ulong);
    let mut prop: *mut u8 = ptr::null_mut();
    // SAFETY: AnyPropertyType (0) matches the property
    // regardless of its stored type; length is bounded to
    // 64K longs (256 KiB) and bytes are copied before free.
    let status = unsafe {
        XGetWindowProperty(
            display,
            root,
            atom,
            0,
            65_536,
            0,
            0,
            &mut actual_type,
            &mut actual_format,
            &mut nitems,
            &mut bytes_after,
            &mut prop,
        )
    };
    if status != 0 || prop.is_null() || actual_format != 8 {
        if !prop.is_null() {
            unsafe { XFree(prop.cast()) };
        }
        return None;
    }
    // SAFETY: `nitems` bytes at `prop` were filled by the
    // successful query; copied before the single XFree.
    let bytes = unsafe { std::slice::from_raw_parts(prop, nitems as usize) }.to_vec();
    unsafe { XFree(prop.cast()) };
    Some(parse_xsettings(&bytes))
}

/// One parsed XSettings value. Types this host does not
/// consume collapse to `Other` (skipped structurally).
#[derive(Debug, Clone, PartialEq)]
pub(super) enum XSettingValue {
    Int(i32),
    Int64(i64),
    Other,
}

/// Parses an XSettings byte stream (freedesktop spec):
/// byte-order byte, serial word, setting count, then
/// entries of name-length/type/name/value with 4-byte
/// padding. Truncated or malformed tails stop the parse
/// and keep what was collected; this runs only on
/// transition events, never per frame.
pub(super) fn parse_xsettings(bytes: &[u8]) -> Vec<(String, XSettingValue)> {
    let little = match bytes.first() {
        Some(0x6c | 0) => true,
        Some(0x42 | 1) => false,
        _ => return Vec::new(),
    };
    let u16_at = |at: usize| -> Option<u16> {
        let b = bytes.get(at..at + 2)?;
        Some(if little {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b = bytes.get(at..at + 4)?;
        Some(if little {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    };
    let i64_at = |at: usize| -> Option<i64> {
        let b = bytes.get(at..at + 8)?;
        Some(if little {
            i64::from_le_bytes(b.try_into().ok()?)
        } else {
            i64::from_be_bytes(b.try_into().ok()?)
        })
    };
    let Some(count) = u32_at(4) else {
        return Vec::new();
    };
    let align4 = |n: usize| n.div_ceil(4) * 4;
    let mut settings = Vec::new();
    let mut pos = 8usize;
    for _ in 0..count {
        let Some(name_len) = u16_at(pos).map(|v| v as usize) else {
            break;
        };
        let Some(&ty) = bytes.get(pos + 2) else { break };
        let name_start = pos + 4;
        let Some(name_bytes) = bytes.get(name_start..name_start + name_len) else {
            break;
        };
        let name = String::from_utf8_lossy(name_bytes).into_owned();
        pos += 4 + align4(name_len);
        let value = match ty {
            0 => {
                let Some(raw) = u32_at(pos) else { break };
                pos += 4;
                XSettingValue::Int(raw as i32)
            }
            1 => {
                let Some(len) = u32_at(pos).map(|v| v as usize) else {
                    break;
                };
                pos += 4 + align4(len);
                if pos > bytes.len() {
                    break;
                }
                XSettingValue::Other
            }
            2 => {
                let Some(raw) = i64_at(pos) else { break };
                pos += 8;
                XSettingValue::Int64(raw)
            }
            3 => {
                pos += 8;
                if pos > bytes.len() {
                    break;
                }
                XSettingValue::Other
            }
            4 => {
                pos += 4;
                if pos > bytes.len() {
                    break;
                }
                XSettingValue::Other
            }
            _ => break,
        };
        settings.push((name, value));
    }
    settings
}

fn scaling_factor_from(settings: &[(String, XSettingValue)]) -> Option<i32> {
    settings
        .iter()
        .find_map(|(name, value)| match (name.as_str(), value) {
            ("Gdk/WindowScalingFactor", XSettingValue::Int(factor)) if *factor >= 1 => {
                Some(*factor)
            }
            _ => None,
        })
}

fn xft_dpi_from_settings(settings: &[(String, XSettingValue)]) -> Option<f64> {
    settings
        .iter()
        .find_map(|(name, value)| match (name.as_str(), value) {
            ("Gtk/Xft/DPI", XSettingValue::Int64(scaled)) if *scaled > 0 => {
                Some(*scaled as f64 / 1024.0)
            }
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::{
        DensitySource, MonitorInfo, mode_interval, parse_xft_dpi, parse_xsettings, resolve_density,
        select_monitor,
    };

    #[test]
    fn refresh_intervals_use_the_active_mode() {
        for hz in [60, 100, 120, 144, 165, 240] {
            let interval = mode_interval(hz * 1000, 100, 10, 0).unwrap();
            assert!((1.0 / interval.as_secs_f64() - hz as f64).abs() < 0.001);
        }
        assert_eq!(
            mode_interval(60_000, 100, 10, 0x10),
            mode_interval(120_000, 100, 10, 0)
        );
        assert_eq!(
            mode_interval(120_000, 100, 10, 0x20),
            mode_interval(60_000, 100, 10, 0)
        );
        assert!(mode_interval(0, 100, 10, 0).is_none());
        assert!(mode_interval(100, 0, 10, 0).is_none());
        assert!(mode_interval(100, 100, 0, 0).is_none());
        assert!(mode_interval(1, 100, 10, 0).is_none());
    }

    fn monitor(name: &str, x: i32, y: i32, w: i32, h: i32, primary: bool) -> MonitorInfo {
        MonitorInfo {
            name: name.to_string(),
            x,
            y,
            width: w,
            height: h,
            primary,
            refresh_interval: None,
        }
    }

    #[test]
    fn selection_picks_largest_intersection() {
        let monitors = [
            monitor("left", 0, 0, 1920, 1080, true),
            monitor("right", 1920, 0, 1920, 1080, false),
        ];
        assert_eq!(select_monitor(&monitors, (100, 100, 800, 600)), Some(0));
        assert_eq!(select_monitor(&monitors, (2000, 100, 800, 600)), Some(1));
        // Spanning the boundary: larger share wins.
        assert_eq!(select_monitor(&monitors, (1700, 0, 800, 600)), Some(1));
        assert_eq!(select_monitor(&monitors, (1500, 0, 800, 600)), Some(0));
    }

    #[test]
    fn selection_handles_negative_origins_and_vertical_stack() {
        let monitors = [
            monitor("top", 0, -1080, 1920, 1080, false),
            monitor("main", 0, 0, 1920, 1080, true),
            monitor("far-left", -1920, 0, 1920, 1080, false),
        ];
        assert_eq!(select_monitor(&monitors, (100, -900, 400, 400)), Some(0));
        assert_eq!(select_monitor(&monitors, (-1900, 100, 400, 400)), Some(2));
        assert_eq!(select_monitor(&monitors, (100, 100, 400, 400)), Some(1));
    }

    #[test]
    fn selection_tie_breaks_to_primary_then_first() {
        let monitors = [
            monitor("a", 0, 0, 1000, 1000, false),
            monitor("b", 1000, 0, 1000, 1000, true),
        ];
        // Window fully outside both: equal zero area -> primary.
        assert_eq!(select_monitor(&monitors, (5000, 5000, 100, 100)), Some(1));
        // Exact half-and-half span: equal nonzero area -> primary.
        assert_eq!(select_monitor(&monitors, (500, 0, 1000, 100)), Some(1));
        let no_primary = [
            monitor("a", 0, 0, 1000, 1000, false),
            monitor("b", 1000, 0, 1000, 1000, false),
        ];
        assert_eq!(select_monitor(&no_primary, (5000, 5000, 100, 100)), Some(0));
        assert_eq!(select_monitor(&[], (0, 0, 100, 100)), None);
    }

    #[test]
    fn selection_survives_extreme_coordinates() {
        let monitors = [
            monitor("extreme", i32::MIN, i32::MIN, i32::MAX, i32::MAX, false),
            monitor("near", 0, 0, 1920, 1080, true),
        ];
        assert_eq!(select_monitor(&monitors, (10, 10, 100, 100)), Some(1));
        assert_eq!(
            select_monitor(&monitors, (i32::MIN, i32::MIN, 100, 100)),
            Some(0)
        );
    }

    #[test]
    fn density_precedence_explicit_then_xsettings_then_xft_then_fallback() {
        assert_eq!(
            resolve_density(Some(2.0), Some(3), Some(288.0)),
            (2.0, DensitySource::ExplicitOverride)
        );
        assert_eq!(
            resolve_density(None, Some(2), Some(288.0)),
            (2.0, DensitySource::XSettings)
        );
        assert_eq!(
            resolve_density(None, None, Some(144.0)),
            (1.5, DensitySource::FontDpiHint)
        );
        assert_eq!(
            resolve_density(None, None, None),
            (1.0, DensitySource::Fallback)
        );
    }

    #[test]
    fn density_invalid_values_fall_through_without_clamping() {
        // Invalid explicit (above the supported bound) does not pin.
        assert_eq!(
            resolve_density(Some(100.0), Some(2), None),
            (2.0, DensitySource::XSettings)
        );
        assert_eq!(
            resolve_density(Some(f32::NAN), None, None),
            (1.0, DensitySource::Fallback)
        );
        // Out-of-range scaling factor / dpi are skipped.
        assert_eq!(
            resolve_density(None, Some(0), Some(96.0)),
            (1.0, DensitySource::FontDpiHint)
        );
        assert_eq!(
            resolve_density(None, Some(99), Some(10_000.0)),
            (1.0, DensitySource::Fallback)
        );
        assert_eq!(
            resolve_density(None, None, Some(72.0)),
            (0.75, DensitySource::FontDpiHint)
        );
    }

    #[test]
    fn xft_resource_parsing() {
        assert_eq!(parse_xft_dpi("Xft.dpi:\t96\n"), Some(96.0));
        assert_eq!(parse_xft_dpi("xft.dpi: 144.5\nOther: 1\n"), Some(144.5));
        assert_eq!(parse_xft_dpi("! Xft.dpi: 200\nXft.antialias: 1\n"), None);
        assert_eq!(parse_xft_dpi("Xft.dpi: bogus\n"), None);
        assert_eq!(parse_xft_dpi(""), None);
    }

    #[test]
    fn xsettings_parsing_both_endians() {
        // Synthetic little-endian stream: one int setting
        // (name padded to 4) and one int64 setting.
        let mut le = vec![0x6cu8, 0, 1, 0, 2, 0, 0, 0];
        let push_entry = |buf: &mut Vec<u8>, name: &str, ty: u8, value: &[u8]| {
            buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
            buf.push(ty);
            buf.push(0);
            buf.extend_from_slice(name.as_bytes());
            while !buf.len().is_multiple_of(4) {
                buf.push(0);
            }
            buf.extend_from_slice(value);
        };
        push_entry(&mut le, "Gdk/WindowScalingFactor", 0, &2i32.to_le_bytes());
        push_entry(&mut le, "Gtk/Xft/DPI", 2, &(144i64 * 1024).to_le_bytes());
        let settings = parse_xsettings(&le);
        assert_eq!(settings.len(), 2);
        assert_eq!(
            super::scaling_factor_from(&settings),
            Some(2),
            "{settings:?}"
        );
        assert_eq!(super::xft_dpi_from_settings(&settings), Some(144.0));

        // Big-endian variant with a string setting skipped.
        let mut be = vec![0x42u8, 0, 0, 1, 0, 0, 0, 2];
        let push_entry_be = |buf: &mut Vec<u8>, name: &str, ty: u8, value: &[u8]| {
            buf.extend_from_slice(&(name.len() as u16).to_be_bytes());
            buf.push(ty);
            buf.push(0);
            buf.extend_from_slice(name.as_bytes());
            while !buf.len().is_multiple_of(4) {
                buf.push(0);
            }
            buf.extend_from_slice(value);
        };
        // String value: length-prefixed and padded.
        let mut text = Vec::new();
        text.extend_from_slice(&3u32.to_be_bytes());
        text.extend_from_slice(b"abc\x00");
        push_entry_be(&mut be, "Gtk/ThemeName", 1, &text);
        push_entry_be(&mut be, "Gdk/WindowScalingFactor", 0, &3i32.to_be_bytes());
        let settings = parse_xsettings(&be);
        assert_eq!(settings.len(), 2, "{settings:?}");
        assert_eq!(super::scaling_factor_from(&settings), Some(3));
    }

    #[test]
    fn xsettings_parsing_rejects_garbage_safely() {
        assert!(parse_xsettings(&[]).is_empty());
        assert!(parse_xsettings(&[0xff, 1, 2, 3]).is_empty());
        // Truncated entry stops without panicking.
        assert!(parse_xsettings(&[0x6c, 0, 0, 0, 1, 0, 0, 0, 5, 0]).is_empty());
    }
}
