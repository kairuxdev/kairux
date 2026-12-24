//! Wayland surface creation (`VK_KHR_wayland_surface`).

use std::ptr;

use super::super::ffi::*;
use super::super::instance::VulkanContext;
use super::super::loader::{GpuResult, check};

/// Creates a Wayland surface. `display`/`surface` come from
/// the live Wayland host that calls attach.
pub(crate) fn create(
    ctx: &VulkanContext,
    display: *mut std::os::raw::c_void,
    surface: *mut std::os::raw::c_void,
) -> GpuResult<VkSurfaceKHR> {
    // SAFETY: display/surface owned by the Wayland host;
    // result checked before the handle is used.
    unsafe {
        let lib = &ctx.lib;
        let create_surface = lib.dev(&lib.create_wayland_surface, "vkCreateWaylandSurfaceKHR")?;
        let info = VkWaylandSurfaceCreateInfoKHR {
            s_type: VK_STRUCTURE_TYPE_WAYLAND_SURFACE_CREATE_INFO_KHR,
            p_next: ptr::null(),
            flags: 0,
            display,
            surface,
        };
        let mut created: VkSurfaceKHR = VK_NULL_HANDLE;
        check(
            create_surface(ctx.instance, &info, ptr::null(), &mut created),
            "vkCreateWaylandSurfaceKHR",
        )?;
        Ok(created)
    }
}
