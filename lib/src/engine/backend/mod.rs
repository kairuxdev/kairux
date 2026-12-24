//! Render backend contract.
//!
//! The compositor emits an agnostic `DisplayList`; a backend
//! executes it. The contract does not assume a shared RGB
//! framebuffer: frame preparation/finalization, resizing and
//! execution belong to the backend; pixel readback is an
//! optional capability (`pixels()` returns `None` on a backend
//! without a CPU-accessible framebuffer, the future-GPU case)
//! and typography stays with the persistent `FontManager` that
//! `Frame` lends to each execution. Internal (`pub(super)`):
//! the engine's public API does not change.

use std::io::{self, Write};
use std::time::Duration;

use crate::Color;
use crate::typography::{FontManager, FontManagerError};

use super::commands::DrawCommand;
use super::frame::GpuInfo;

pub(super) mod cpu;

#[cfg(feature = "vulkan")]
pub(super) mod gpu;

pub(super) use cpu::CpuBackend;
#[cfg(feature = "vulkan")]
pub(super) use gpu::GpuBackend;

/// A native window surface the backend may present to
/// directly (as opposed to the CPU mirror). Populated by
/// the platform host after window creation.
///
/// The surface is opaque: safe code cannot fabricate one
/// from arbitrary pointers. Only the `unsafe` constructors
/// below mint a surface, and their safety contracts carry
/// the pointer-validity obligations the Vulkan drivers rely
/// on (SEC-05/H-01). Attaching the surface itself
/// (`Frame::set_native_surface`) is safe because the
/// invariants were established at construction.
// Without the `vulkan` feature nothing reads the surface
// (the public opaque type still exists); see the kind enum.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(feature = "vulkan"), allow(dead_code))]
pub struct NativeSurface {
    kind: NativeSurfaceKind,
}

// Fields are read through the accessors by the Vulkan WSI
// consumers; without the `vulkan` feature nothing reads them
// (the public opaque type still exists), hence dead_code.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(feature = "vulkan"), allow(dead_code))]
enum NativeSurfaceKind {
    Xlib {
        display: *mut std::os::raw::c_void,
        window: u64,
    },
    Wayland {
        display: *mut std::os::raw::c_void,
        surface: *mut std::os::raw::c_void,
    },
    Android {
        window: *mut std::os::raw::c_void,
        offset_x: i32,
        offset_y: i32,
    },
}

impl NativeSurface {
    /// Creates an X11 surface handle (`VK_KHR_xlib_surface`).
    ///
    /// # Safety
    ///
    /// - `display` must be a valid, open Xlib `Display*`
    ///   (from `XOpenDisplay`) and `window` a valid `Window`
    ///   belonging to that display.
    /// - Both must stay alive and unmoved (same connection,
    ///   same owning thread discipline as the host) until
    ///   the surface is detached with
    ///   `Frame::clear_native_surface` or the owning frame
    ///   is dropped. The display must not be closed while
    ///   a `VkSurfaceKHR` created from it may still exist.
    /// - If the display is shared with other threads, the
    ///   host must have initialized Xlib threading
    ///   (`XInitThreads`) as Vulkan requires.
    ///
    /// ```compile_fail
    /// use std::os::raw::c_void;
    /// // Safe code cannot mint a surface from raw pointers.
    /// let _surface = kairux::NativeSurface::xlib(std::ptr::null_mut::<c_void>(), 1);
    /// ```
    pub unsafe fn xlib(display: *mut std::os::raw::c_void, window: u64) -> Self {
        debug_assert!(!display.is_null(), "xlib surface display must be non-null");
        Self {
            kind: NativeSurfaceKind::Xlib { display, window },
        }
    }

    /// Creates a Wayland surface handle
    /// (`VK_KHR_wayland_surface`).
    ///
    /// # Safety
    ///
    /// - `display` must be a live `wl_display*` and `surface`
    ///   a `wl_surface*` of that connection, with a role
    ///   whose first configure was acknowledged and without
    ///   buffers attached by the host.
    /// - Both must outlive the attachment: until
    ///   `Frame::clear_native_surface`, or until the owning
    ///   frame is dropped.
    pub unsafe fn wayland(
        display: *mut std::os::raw::c_void,
        surface: *mut std::os::raw::c_void,
    ) -> Self {
        debug_assert!(!display.is_null() && !surface.is_null());
        Self {
            kind: NativeSurfaceKind::Wayland { display, surface },
        }
    }

    /// Creates an Android surface handle
    /// (`VK_KHR_android_surface`).
    ///
    /// # Safety
    ///
    /// - `window` must be a valid `ANativeWindow*` whose
    ///   acquired reference the caller holds until the
    ///   surface is detached with `Frame::clear_native_surface`
    ///   or the owning frame is dropped. The backend never
    ///   acquires or releases the window reference.
    /// - The window must not be destroyed or released
    ///   while attached, and the host must not present
    ///   through `ANativeWindow_lock` on it while attached.
    /// - `offset_x`/`offset_y` place the app content rect
    ///   inside the full window surface (system-bar insets
    ///   reported by `onContentRectChanged`); the GPU
    ///   present path copies the rendered content there
    ///   instead of drawing it over the status bar.
    pub unsafe fn android(window: *mut std::os::raw::c_void, offset_x: i32, offset_y: i32) -> Self {
        debug_assert!(!window.is_null(), "android surface window must be non-null");
        Self {
            kind: NativeSurfaceKind::Android {
                window,
                offset_x,
                offset_y,
            },
        }
    }

    // Read only by the Vulkan WSI consumers.
    #[cfg(feature = "vulkan")]
    pub(crate) fn xlib_parts(&self) -> Option<(*mut std::os::raw::c_void, u64)> {
        match self.kind {
            NativeSurfaceKind::Xlib { display, window } => Some((display, window)),
            _ => None,
        }
    }

    #[cfg(feature = "vulkan")]
    pub(crate) fn wayland_parts(
        &self,
    ) -> Option<(*mut std::os::raw::c_void, *mut std::os::raw::c_void)> {
        match self.kind {
            NativeSurfaceKind::Wayland { display, surface } => Some((display, surface)),
            _ => None,
        }
    }

    #[cfg(feature = "vulkan")]
    pub(crate) fn android_parts(&self) -> Option<(*mut std::os::raw::c_void, i32, i32)> {
        match self.kind {
            NativeSurfaceKind::Android {
                window,
                offset_x,
                offset_y,
            } => Some((window, offset_x, offset_y)),
            _ => None,
        }
    }
}

/// How finished frames reach the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PresentMode {
    /// Backend renders into a CPU-visible mirror; the host
    /// presents those pixels (CPU backend, GPU offscreen).
    #[default]
    CpuMirror,
    /// Backend presents natively (swapchain); no per-frame
    /// readback on the normal path.
    Native,
}

/// Which backend a frame should use. `Auto` probes the
/// device once at frame creation (Phase 06F): it selects
/// Vulkan on eligible hardware (never on software/CPU
/// Vulkan implementations such as llvmpipe), CPU otherwise,
/// and transitions permanently to CPU if the GPU backend
/// rejects a scene — never alternating per frame. The
/// effective backend and selection reason are reported in
/// frame statistics/diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackendPreference {
    #[default]
    Auto,
    Cpu,
    Gpu,
}

/// `VkPhysicalDeviceType` of software (CPU) Vulkan
/// implementations (llvmpipe and friends).
#[cfg(any(test, feature = "vulkan"))]
pub(crate) const CPU_DEVICE_TYPE: i32 = 4;

/// Auto-selection eligibility by device type: hardware
/// GPU types (integrated/discrete/virtual/other) are
/// eligible; software CPU implementations are not.
#[cfg(any(test, feature = "vulkan"))]
pub(crate) fn auto_gpu_eligible(device_type: i32) -> bool {
    device_type != CPU_DEVICE_TYPE
}

/// How vector path coverage is generated on the GPU
/// backend (Phase 06D). Unrelated to `BackendPreference`:
/// `Auto` here picks per job between native GPU coverage
/// and the hybrid CPU-rasterized mask route.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VectorRasterMode {
    /// CPU rasterizes coverage; GPU only composites
    /// (the pre-06D behavior, kept as reference/fallback).
    Hybrid,
    /// Coverage computed by a GPU compute shader whenever
    /// the device supports it and the job fits the limits;
    /// otherwise hybrid fallback (recorded in diagnostics).
    Gpu,
    /// Per-job choice by capability and estimated work.
    #[default]
    Auto,
}

impl VectorRasterMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Hybrid => "hybrid",
            Self::Gpu => "gpu",
            Self::Auto => "auto",
        }
    }
}

/// Executor of DisplayLists against a concrete target.
pub(super) trait RenderBackend {
    /// Stable backend name (diagnostics and tests).
    fn name(&self) -> &'static str;

    /// Prepares the frame (resets transient state, e.g. the
    /// clip stack). Does not touch pixels: clearing is a command.
    fn begin_frame(&mut self);

    /// Executes the commands in order, lending the persistent
    /// `FontManager` only to shape/rasterize text.
    fn execute(
        &mut self,
        commands: &[DrawCommand],
        fonts: &mut FontManager,
    ) -> Result<(), FontManagerError>;

    /// Closes the frame (on CPU there is no deferred
    /// presentation: the framebuffer is ready when `execute` ends).
    fn finish_frame(&mut self);

    /// Whether the most recent execution error belongs to a
    /// class the `Auto` policy may recover from by falling
    /// back to CPU (device lost, out of memory, surface
    /// lost, pool exhaustion). Phase M00.1 (REN-03): GPU
    /// execution errors were previously swallowed as `Ok`,
    /// so this distinction had nowhere to live.
    fn execution_error_fallback_eligible(&self) -> bool {
        false
    }

    /// True when a previous finish/present error is waiting to
    /// surface on the next execution (REN-03 deferred errors).
    /// ReusePrevious must not skip past it: the retained pixels
    /// were never successfully presented.
    fn has_deferred_error(&self) -> bool {
        false
    }

    /// Rasterization duration of the last `execute`.
    fn last_raster_duration(&self) -> Duration;

    /// Updates the native-present placement offset inside
    /// the window surface (Android content rect top-left).
    /// GPU backend only; stored and applied when the
    /// persistent present target is (re)built.
    fn set_present_offset(&mut self, _x: i32, _y: i32) {}

    /// Sets the vector coverage mode (GPU backend only;
    /// CPU rasterizes natively regardless).
    fn set_vector_raster_mode(&mut self, _mode: VectorRasterMode) {}

    /// True for the Vulkan GPU backend.
    fn is_gpu_backend(&self) -> bool {
        false
    }

    /// `VkPhysicalDeviceType` code of the selected device
    /// (-1 when not applicable, e.g. the CPU backend).
    #[cfg(feature = "vulkan")]
    fn device_type_code(&self) -> i32 {
        -1
    }

    /// Current vector coverage mode (`Auto` default).
    fn vector_raster_mode(&self) -> VectorRasterMode {
        VectorRasterMode::Auto
    }

    /// GPU facts for diagnostics (all-default on CPU).
    fn gpu_info(&self) -> GpuInfo {
        GpuInfo::default()
    }

    /// Executes one production spatial render request
    /// (KGA.4). Default: unsupported (CPU backend).
    fn render_spatial(
        &mut self,
        _request: &crate::SpatialRenderRequest,
    ) -> crate::SpatialRenderOutcome {
        crate::SpatialRenderOutcome::unsupported("backend has no native spatial renderer")
    }

    /// Attaches a native window surface for direct
    /// presentation. Returns whether attachment succeeded;
    /// false keeps the CPU-mirror presentation path.
    fn set_native_surface(&mut self, _surface: &NativeSurface) -> bool {
        false
    }

    /// Detaches a previously attached native surface:
    /// idles the device and destroys presentation
    /// resources (surface/swapchain). The host calls this
    /// *before* releasing the native window reference.
    /// No-op when nothing is attached.
    fn clear_native_surface(&mut self) {}

    /// Current presentation mode (see `PresentMode`).
    fn present_mode(&self) -> PresentMode {
        PresentMode::CpuMirror
    }

    /// Releases evictable GPU caches under memory pressure
    /// (Android low-memory). Implementations must idle the
    /// device before destroying anything still referenced
    /// by submitted work; a safe no-op on backends without
    /// caches. Never affects correctness of future frames.
    fn release_gpu_caches(&mut self) {}

    /// Lifecycle trim hook (KPA-09A): backends with large
    /// reusable scratch (CPU blur/shadow buffers) shrink
    /// excess capacity here. Called at cache-invalidation
    /// lifecycle points only, never per frame.
    fn trim_scratch_caches(&mut self) {}

    /// True when the backend keeps the last frame's pixels
    /// available for a ReusePrevious plan (CPU mirror,
    /// GPU offscreen target). Native swapchain images are
    /// NOT retained content, so present mode returns false.
    fn retains_frame(&self) -> bool {
        false
    }

    /// True when `execute_partial` repaints only damage
    /// regions over the retained frame.
    fn supports_partial(&self) -> bool {
        false
    }

    /// Executes with a base clip restricted to `damage`
    /// (logical rects): pixels outside damage keep their
    /// previous values. Default: full execution (honest
    /// fallback — callers check `supports_partial` first).
    fn execute_partial(
        &mut self,
        commands: &[DrawCommand],
        _damage: &[crate::core::Rect],
        _keep: Option<&[u32]>,
        fonts: &mut FontManager,
    ) -> Result<(), FontManagerError> {
        self.execute(commands, fonts)
    }

    /// `(executed, skipped)` command counts of the last
    /// `execute_partial`: commands the backend actually processed
    /// versus draw commands it proved disjoint from every damage
    /// region and did not rasterize. `(0, 0)` when the backend
    /// does not filter (honest full recording/replay).
    fn partial_counts(&self) -> (usize, usize) {
        (0, 0)
    }

    /// Shifts the retained framebuffer by a device-pixel
    /// delta (vertical scroll reuse, KPA-II.4B). Returns false
    /// on backends without a CPU-accessible retained frame;
    /// callers must treat false as "no pixels moved" and fall
    /// back to the ordinary plans.
    fn scroll_blit(&mut self, _dx: i64, _dy: i64) -> bool {
        false
    }

    /// Monotonic render-target generation: increments whenever
    /// retained pixels are invalidated (resize, surface or
    /// swapchain recreation, device loss). Diagnostics only;
    /// reuse decisions additionally key on scene fingerprints.
    fn render_target_generation(&self) -> u64 {
        0
    }

    /// Explicit readback of the last rendered frame into
    /// the CPU mirror (PPM/tests). No-op on CPU.
    fn readback(&mut self) {}

    /// Enables/disables the automatic per-frame readback
    /// (offscreen GPU mode). Disabled = mirror goes stale
    /// until `readback()` is called explicitly (bench A).
    fn set_readback_enabled(&mut self, _enabled: bool) {}

    /// Whether this backend can execute every command in
    /// the scene (strict GPU preference rejects otherwise).
    fn supports_scene(&self, commands: &[DrawCommand]) -> bool {
        self.unsupported_op(commands).is_none()
    }

    /// First unsupported operation in the scene, if any
    /// (diagnostics + strict-mode error messages).
    fn unsupported_op(&self, _commands: &[DrawCommand]) -> Option<&'static str> {
        None
    }

    /// Layer/compositing counters of the last frame
    /// (diagnostics). Default: all zero (backend without
    /// intermediate-surface support).
    fn layer_stats(&self) -> super::composition::LayerStats {
        super::composition::LayerStats::default()
    }

    /// Resizes like `Surface` (validation included).
    fn resize_with_density(&mut self, width: usize, height: usize, density: f32) -> io::Result<()>;

    /// Resizes by exact physical size (see `Surface`).
    fn resize_physical_with_density(
        &mut self,
        physical_width: usize,
        physical_height: usize,
        density: f32,
    ) -> io::Result<()>;

    /// Current logical dimensions.
    fn dimensions(&self) -> (usize, usize);

    /// Physical dimensions of the target.
    fn pixel_dimensions(&self) -> (usize, usize);

    /// Current physical density.
    fn density(&self) -> f32;

    /// Target background color (for the initial Clear command).
    fn background_color(&self) -> Color;

    /// CPU-accessible pixels, if the backend exposes them.
    fn pixels(&self) -> Option<&[Color]>;

    /// Exports the target as PPM (pixel-exposing backends only).
    fn write_ppm(&self, output: &mut dyn Write) -> io::Result<()>;

    /// Presents the target on an ANSI terminal (idem).
    fn write_terminal(&self, output: &mut dyn Write) -> io::Result<()>;
}

#[cfg(test)]
mod auto_policy_tests {
    use super::*;

    #[test]
    fn auto_never_selects_software_vulkan() {
        // VK_PHYSICAL_DEVICE_TYPE_CPU (llvmpipe & friends).
        assert!(!auto_gpu_eligible(CPU_DEVICE_TYPE));
        // Integrated / discrete / virtual / other hardware.
        assert!(auto_gpu_eligible(1));
        assert!(auto_gpu_eligible(2));
        assert!(auto_gpu_eligible(3));
        assert!(auto_gpu_eligible(0));
        assert!(auto_gpu_eligible(5));
    }
}
