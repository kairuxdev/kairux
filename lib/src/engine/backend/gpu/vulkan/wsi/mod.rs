//! Platform window-system integration (Phase 05E.1):
//! surface creation is the only platform-specific step;
//! querying, format/mode selection and the swapchain are
//! shared. Ownership invariant for every variant: the
//! host that created the native window keeps its
//! reference alive for the whole attach period and calls
//! `clear_native_surface` on the backend *before*
//! releasing it; the created `VkSurfaceKHR` is owned by
//! the swapchain and destroyed with it.

pub(crate) mod android;
pub(crate) mod wayland;
pub(crate) mod xlib;

use std::ptr;

use super::ffi::*;
use super::instance::VulkanContext;
use super::loader::{GpuError, GpuResult, check};
use super::swapchain::{select_present_mode, select_surface_format};
use crate::NativeSurface;

/// Query result shared by all platforms.
pub(crate) struct SurfaceQuery {
    pub(crate) surface: VkSurfaceKHR,
    pub(crate) format: u32,
    pub(crate) present_mode: u32,
    pub(crate) caps: VkSurfaceCapabilitiesKHR,
}

/// Creates the platform surface for a native window.
pub(crate) fn create_surface(
    ctx: &VulkanContext,
    surface: &NativeSurface,
) -> GpuResult<VkSurfaceKHR> {
    if let Some((display, window)) = surface.xlib_parts() {
        return xlib::create(ctx, display, window);
    }
    if let Some((display, surface)) = surface.wayland_parts() {
        return wayland::create(ctx, display, surface);
    }
    let (window, _, _) = surface.android_parts().expect("surface has a platform");
    android::create(ctx, window)
}

/// Re-queries surface capabilities for an existing
/// surface (M07.3.1): rotation changes the window extent
/// and current transform, so swapchain recreation must
/// not reuse the capabilities captured at attach time.
pub(crate) fn query_caps(
    ctx: &VulkanContext,
    surface: VkSurfaceKHR,
) -> GpuResult<VkSurfaceCapabilitiesKHR> {
    // SAFETY: surface was created by this instance and is
    // owned by the swapchain; the query result is checked.
    unsafe {
        let lib = &ctx.lib;
        let mut caps = VkSurfaceCapabilitiesKHR::default();
        let get_caps = lib.dev(
            &lib.get_physical_device_surface_capabilities,
            "vkGetPhysicalDeviceSurfaceCapabilitiesKHR",
        )?;
        check(
            get_caps(ctx.physical, surface, &mut caps),
            "vkGetPhysicalDeviceSurfaceCapabilitiesKHR",
        )?;
        Ok(caps)
    }
}

/// Creates the surface and queries support/format/mode/caps
/// for the context queue family. Caller owns the surface.
pub(crate) fn query_surface(
    ctx: &VulkanContext,
    surface: &NativeSurface,
) -> GpuResult<SurfaceQuery> {
    // SAFETY: surface comes from create_surface on this
    // instance; every query result is checked and the
    // surface is destroyed on failure before returning.
    unsafe {
        let lib = &ctx.lib;
        let avoid_blocking = surface.wayland_parts().is_some();
        let surface = create_surface(ctx, surface)?;
        let cleanup = |error: GpuError| {
            if let Some(destroy) = lib.destroy_surface {
                destroy(ctx.instance, surface, ptr::null());
            }
            error
        };
        let mut supported: VkBool32 = VK_FALSE;
        let support_fn = match lib.dev(
            &lib.get_physical_device_surface_support,
            "vkGetPhysicalDeviceSurfaceSupportKHR",
        ) {
            Ok(f) => f,
            Err(error) => return Err(cleanup(error)),
        };
        let queried = support_fn(ctx.physical, ctx.info.queue_family, surface, &mut supported);
        if queried != VK_SUCCESS || supported == VK_FALSE {
            return Err(cleanup(GpuError::Unsupported(
                "queue family cannot present to this surface".into(),
            )));
        }
        let mut caps = VkSurfaceCapabilitiesKHR::default();
        let get_caps = match lib.dev(
            &lib.get_physical_device_surface_capabilities,
            "vkGetPhysicalDeviceSurfaceCapabilitiesKHR",
        ) {
            Ok(f) => f,
            Err(error) => return Err(cleanup(error)),
        };
        if let Err(error) = check(
            get_caps(ctx.physical, surface, &mut caps),
            "vkGetPhysicalDeviceSurfaceCapabilitiesKHR",
        ) {
            return Err(cleanup(error));
        }
        let get_formats = match lib.dev(
            &lib.get_physical_device_surface_formats,
            "vkGetPhysicalDeviceSurfaceFormatsKHR",
        ) {
            Ok(f) => f,
            Err(error) => return Err(cleanup(error)),
        };
        let mut format_count = 0u32;
        let _ = get_formats(ctx.physical, surface, &mut format_count, ptr::null_mut());
        if format_count == 0 {
            return Err(cleanup(GpuError::NoSuitableDevice));
        }
        let mut format_list = vec![VkSurfaceFormatKHR::default(); format_count as usize];
        let _ = get_formats(
            ctx.physical,
            surface,
            &mut format_count,
            format_list.as_mut_ptr(),
        );
        format_list.truncate(format_count as usize);
        let pairs: Vec<(u32, u32)> = format_list
            .iter()
            .map(|f| (f.format, f.color_space))
            .collect();
        let Some((format, _)) = select_surface_format(&pairs) else {
            return Err(cleanup(GpuError::NoSuitableDevice));
        };
        let get_modes = match lib.dev(
            &lib.get_physical_device_surface_present_modes,
            "vkGetPhysicalDeviceSurfacePresentModesKHR",
        ) {
            Ok(f) => f,
            Err(error) => return Err(cleanup(error)),
        };
        let mut mode_count = 0u32;
        let _ = get_modes(ctx.physical, surface, &mut mode_count, ptr::null_mut());
        let mut modes = vec![0u32; mode_count.max(1) as usize];
        let _ = get_modes(ctx.physical, surface, &mut mode_count, modes.as_mut_ptr());
        modes.truncate(mode_count as usize);
        let Some(present_mode) = select_present_mode(&modes, avoid_blocking) else {
            return Err(cleanup(GpuError::NoSuitableDevice));
        };
        Ok(SurfaceQuery {
            surface,
            format,
            present_mode,
            caps,
        })
    }
}
