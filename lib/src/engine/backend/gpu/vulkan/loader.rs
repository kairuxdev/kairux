//! Runtime loading of the Vulkan loader library.
//!
//! No link-time dependency and no external crates: the loader
//! (`libvulkan.so.1` / `vulkan-1.dll`) is opened with the
//! platform's own `dlopen`/`LoadLibraryA` (declared directly
//! below) and every entry point is resolved through
//! `vkGetInstanceProcAddr` / `vkGetDeviceProcAddr` into typed
//! function pointers. A missing loader or symbol is a clean
//! `GpuError`, never a link failure — systems without Vulkan
//! simply keep the CPU backend.
//!
//! The library handle is intentionally never `dlclose`d: the
//! context lives for the backend's lifetime and unloading a
//! loader under a live instance would be unsound.

#![allow(non_camel_case_types)]

#[cfg(not(windows))]
use std::ffi::c_int;
use std::ffi::{CString, c_char};
use std::fmt;
use std::os::raw::c_void;

use super::ffi::*;

#[cfg(unix)]
#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

#[cfg(windows)]
unsafe extern "system" {
    fn LoadLibraryA(lp_lib_file_name: *const c_char) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const c_char) -> *mut c_void;
}

#[cfg(not(windows))]
const RTLD_NOW: c_int = 2;

#[derive(Debug)]
pub(crate) enum GpuError {
    LoaderNotFound(String),
    SymbolMissing(&'static str),
    Vk(VkResult, &'static str),
    NoSuitableDevice,
    Unsupported(String),
    Font(crate::typography::FontManagerError),
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GpuError::LoaderNotFound(path) => write!(f, "Vulkan loader not found ({path})"),
            GpuError::SymbolMissing(name) => write!(f, "Vulkan symbol missing: {name}"),
            GpuError::Vk(code, what) => {
                write!(f, "Vulkan error {codecode} in {what}", codecode = code)
            }
            GpuError::NoSuitableDevice => write!(f, "no compatible Vulkan device"),
            GpuError::Unsupported(what) => write!(f, "unsupported: {what}"),
            GpuError::Font(error) => write!(f, "font: {error}"),
        }
    }
}

impl std::error::Error for GpuError {}

impl From<GpuError> for std::io::Error {
    fn from(error: GpuError) -> Self {
        std::io::Error::new(std::io::ErrorKind::Unsupported, error)
    }
}

pub(crate) type GpuResult<T> = Result<T, GpuError>;

pub(crate) fn check(result: VkResult, what: &'static str) -> GpuResult<()> {
    if result == VK_SUCCESS {
        Ok(())
    } else {
        Err(GpuError::Vk(result, what))
    }
}

/// Opens the platform Vulkan loader by trying the usual names.
unsafe fn open_loader() -> GpuResult<*mut c_void> {
    #[cfg(windows)]
    let names: &[&str] = &["vulkan-1.dll"];
    #[cfg(target_os = "macos")]
    let names: &[&str] = &["libvulkan.dylib", "libvulkan.so.1", "libvulkan.so"];
    #[cfg(not(any(windows, target_os = "macos")))]
    let names: &[&str] = &["libvulkan.so.1", "libvulkan.so"];

    let mut tried = String::new();
    for name in names {
        if !tried.is_empty() {
            tried.push_str(", ");
        }
        tried.push_str(name);
        let c_name = CString::new(*name).expect("static library name");
        #[cfg(windows)]
        let handle = unsafe { LoadLibraryA(c_name.as_ptr()) };
        #[cfg(not(windows))]
        let handle = unsafe { dlopen(c_name.as_ptr(), RTLD_NOW) };
        if !handle.is_null() {
            return Ok(handle);
        }
    }
    Err(GpuError::LoaderNotFound(tried))
}

unsafe fn resolve<T>(pointer: *const c_void, name: &'static str) -> GpuResult<T>
where
    T: Copy,
{
    if pointer.is_null() {
        return Err(GpuError::SymbolMissing(name));
    }
    // SAFETY: `pointer` came from dlsym/GetProcAddress for the
    // named Vulkan entry point; T is that entry point's exact
    // signature from ffi.rs, so the transmute is sound.
    Ok(unsafe { std::mem::transmute_copy(&pointer) })
}

unsafe fn sym_from(handle: *mut c_void, name: &'static str) -> GpuResult<*const c_void> {
    let c_name = CString::new(name).expect("static symbol name");
    #[cfg(windows)]
    let pointer = unsafe { GetProcAddress(handle, c_name.as_ptr()) };
    #[cfg(not(windows))]
    let pointer = unsafe { dlsym(handle, c_name.as_ptr()) };
    if pointer.is_null() {
        Err(GpuError::SymbolMissing(name))
    } else {
        Ok(pointer as *const c_void)
    }
}

// Entry-point signatures (Vulkan 1.0 core subset used by 05A).
pub(crate) type PFN_vkGetInstanceProcAddr =
    unsafe extern "system" fn(VkInstance, *const c_char) -> *const c_void;
pub(crate) type PFN_vkCreateInstance = unsafe extern "system" fn(
    *const VkInstanceCreateInfo,
    *const c_void,
    *mut VkInstance,
) -> VkResult;
pub(crate) type PFN_vkDestroyInstance = unsafe extern "system" fn(VkInstance, *const c_void);
pub(crate) type PFN_vkEnumerateInstanceVersion = unsafe extern "system" fn(*mut u32) -> VkResult;
pub(crate) type PFN_vkEnumerateInstanceLayerProperties =
    unsafe extern "system" fn(*mut u32, *mut VkLayerProperties) -> VkResult;
pub(crate) type PFN_vkEnumerateInstanceExtensionProperties =
    unsafe extern "system" fn(*const c_char, *mut u32, *mut VkExtensionProperties) -> VkResult;
pub(crate) type PFN_vkEnumeratePhysicalDevices =
    unsafe extern "system" fn(VkInstance, *mut u32, *mut VkPhysicalDevice) -> VkResult;
pub(crate) type PFN_vkGetPhysicalDeviceProperties =
    unsafe extern "system" fn(VkPhysicalDevice, *mut c_void);
pub(crate) type PFN_vkGetPhysicalDeviceMemoryProperties =
    unsafe extern "system" fn(VkPhysicalDevice, *mut VkPhysicalDeviceMemoryProperties);
pub(crate) type PFN_vkGetPhysicalDeviceQueueFamilyProperties =
    unsafe extern "system" fn(VkPhysicalDevice, *mut u32, *mut VkQueueFamilyProperties);
pub(crate) type PFN_vkGetPhysicalDeviceFormatProperties =
    unsafe extern "system" fn(VkPhysicalDevice, u32, *mut VkFormatProperties);
pub(crate) type PFN_vkCreateDevice = unsafe extern "system" fn(
    VkPhysicalDevice,
    *const VkDeviceCreateInfo,
    *const c_void,
    *mut VkDevice,
) -> VkResult;
pub(crate) type PFN_vkDestroyDevice = unsafe extern "system" fn(VkDevice, *const c_void);
pub(crate) type PFN_vkGetDeviceQueue = unsafe extern "system" fn(VkDevice, u32, u32, *mut VkQueue);
pub(crate) type PFN_vkGetDeviceProcAddr =
    unsafe extern "system" fn(VkDevice, *const c_char) -> *const c_void;
pub(crate) type PFN_vkDeviceWaitIdle = unsafe extern "system" fn(VkDevice) -> VkResult;
pub(crate) type PFN_vkQueueWaitIdle = unsafe extern "system" fn(VkQueue) -> VkResult;
pub(crate) type PFN_vkQueueSubmit =
    unsafe extern "system" fn(VkQueue, u32, *const VkSubmitInfo, VkFence) -> VkResult;
pub(crate) type PFN_vkCreateBuffer = unsafe extern "system" fn(
    VkDevice,
    *const VkBufferCreateInfo,
    *const c_void,
    *mut VkBuffer,
) -> VkResult;
pub(crate) type PFN_vkDestroyBuffer = unsafe extern "system" fn(VkDevice, VkBuffer, *const c_void);
pub(crate) type PFN_vkGetBufferMemoryRequirements =
    unsafe extern "system" fn(VkDevice, VkBuffer, *mut VkMemoryRequirements);
pub(crate) type PFN_vkAllocateMemory = unsafe extern "system" fn(
    VkDevice,
    *const VkMemoryAllocateInfo,
    *const c_void,
    *mut VkDeviceMemory,
) -> VkResult;
pub(crate) type PFN_vkFreeMemory =
    unsafe extern "system" fn(VkDevice, VkDeviceMemory, VkDeviceSize);
pub(crate) type PFN_vkBindBufferMemory =
    unsafe extern "system" fn(VkDevice, VkBuffer, VkDeviceMemory, VkDeviceSize) -> VkResult;
pub(crate) type PFN_vkMapMemory = unsafe extern "system" fn(
    VkDevice,
    VkDeviceMemory,
    VkDeviceSize,
    VkDeviceSize,
    u32,
    *mut *mut c_void,
) -> VkResult;
pub(crate) type PFN_vkUnmapMemory = unsafe extern "system" fn(VkDevice, VkDeviceMemory);
pub(crate) type PFN_vkCreateImage = unsafe extern "system" fn(
    VkDevice,
    *const VkImageCreateInfo,
    *const c_void,
    *mut VkImage,
) -> VkResult;
pub(crate) type PFN_vkDestroyImage = unsafe extern "system" fn(VkDevice, VkImage, *const c_void);
pub(crate) type PFN_vkGetImageMemoryRequirements =
    unsafe extern "system" fn(VkDevice, VkImage, *mut VkMemoryRequirements);
pub(crate) type PFN_vkBindImageMemory =
    unsafe extern "system" fn(VkDevice, VkImage, VkDeviceMemory, VkDeviceSize) -> VkResult;
pub(crate) type PFN_vkCreateImageView = unsafe extern "system" fn(
    VkDevice,
    *const VkImageViewCreateInfo,
    *const c_void,
    *mut VkImageView,
) -> VkResult;
pub(crate) type PFN_vkDestroyImageView =
    unsafe extern "system" fn(VkDevice, VkImageView, *const c_void);
pub(crate) type PFN_vkCreateShaderModule = unsafe extern "system" fn(
    VkDevice,
    *const VkShaderModuleCreateInfo,
    *const c_void,
    *mut VkShaderModule,
) -> VkResult;
pub(crate) type PFN_vkDestroyShaderModule =
    unsafe extern "system" fn(VkDevice, VkShaderModule, *const c_void);
pub(crate) type PFN_vkCreatePipelineCache = unsafe extern "system" fn(
    VkDevice,
    *const VkPipelineCacheCreateInfo,
    *const c_void,
    *mut VkPipelineCache,
) -> VkResult;
pub(crate) type PFN_vkDestroyPipelineCache =
    unsafe extern "system" fn(VkDevice, VkPipelineCache, *const c_void);
pub(crate) type PFN_vkCreateRenderPass = unsafe extern "system" fn(
    VkDevice,
    *const VkRenderPassCreateInfo,
    *const c_void,
    *mut VkRenderPass,
) -> VkResult;
pub(crate) type PFN_vkDestroyRenderPass =
    unsafe extern "system" fn(VkDevice, VkRenderPass, *const c_void);
pub(crate) type PFN_vkCreateFramebuffer = unsafe extern "system" fn(
    VkDevice,
    *const VkFramebufferCreateInfo,
    *const c_void,
    *mut VkFramebuffer,
) -> VkResult;
pub(crate) type PFN_vkDestroyFramebuffer =
    unsafe extern "system" fn(VkDevice, VkFramebuffer, *const c_void);
pub(crate) type PFN_vkCreatePipelineLayout = unsafe extern "system" fn(
    VkDevice,
    *const VkPipelineLayoutCreateInfo,
    *const c_void,
    *mut VkPipelineLayout,
) -> VkResult;
pub(crate) type PFN_vkDestroyPipelineLayout =
    unsafe extern "system" fn(VkDevice, VkPipelineLayout, *const c_void);
pub(crate) type PFN_vkCreateGraphicsPipelines = unsafe extern "system" fn(
    VkDevice,
    VkPipelineCache,
    u32,
    *const VkGraphicsPipelineCreateInfo,
    *const c_void,
    *mut VkPipeline,
) -> VkResult;
pub(crate) type PFN_vkCreateComputePipelines = unsafe extern "system" fn(
    VkDevice,
    VkPipelineCache,
    u32,
    *const VkComputePipelineCreateInfo,
    *const c_void,
    *mut VkPipeline,
) -> VkResult;
pub(crate) type PFN_vkCmdDispatch = unsafe extern "system" fn(VkCommandBuffer, u32, u32, u32);
pub(crate) type PFN_vkDestroyPipeline =
    unsafe extern "system" fn(VkDevice, VkPipeline, *const c_void);
pub(crate) type PFN_vkCreateCommandPool = unsafe extern "system" fn(
    VkDevice,
    *const VkCommandPoolCreateInfo,
    *const c_void,
    *mut VkCommandPool,
) -> VkResult;
pub(crate) type PFN_vkDestroyCommandPool =
    unsafe extern "system" fn(VkDevice, VkCommandPool, *const c_void);
pub(crate) type PFN_vkAllocateCommandBuffers = unsafe extern "system" fn(
    VkDevice,
    *const VkCommandBufferAllocateInfo,
    *mut VkCommandBuffer,
) -> VkResult;
pub(crate) type PFN_vkFreeCommandBuffers =
    unsafe extern "system" fn(VkDevice, VkCommandPool, u32, *const VkCommandBuffer);
pub(crate) type PFN_vkResetCommandBuffer =
    unsafe extern "system" fn(VkCommandBuffer, u32) -> VkResult;
pub(crate) type PFN_vkBeginCommandBuffer =
    unsafe extern "system" fn(VkCommandBuffer, *const VkCommandBufferBeginInfo) -> VkResult;
pub(crate) type PFN_vkEndCommandBuffer = unsafe extern "system" fn(VkCommandBuffer) -> VkResult;
pub(crate) type PFN_vkCmdBeginRenderPass =
    unsafe extern "system" fn(VkCommandBuffer, *const VkRenderPassBeginInfo, u32);
pub(crate) type PFN_vkCmdEndRenderPass = unsafe extern "system" fn(VkCommandBuffer);
pub(crate) type PFN_vkCmdNextSubpass = unsafe extern "system" fn(VkCommandBuffer, u32);
pub(crate) type PFN_vkCmdBindPipeline = unsafe extern "system" fn(VkCommandBuffer, u32, VkPipeline);
pub(crate) type PFN_vkCmdBindVertexBuffers =
    unsafe extern "system" fn(VkCommandBuffer, u32, u32, *const VkBuffer, *const VkDeviceSize);
pub(crate) type PFN_vkCmdBindIndexBuffer =
    unsafe extern "system" fn(VkCommandBuffer, VkBuffer, VkDeviceSize, u32);
pub(crate) type PFN_vkCmdSetViewport =
    unsafe extern "system" fn(VkCommandBuffer, u32, u32, *const VkViewport);
pub(crate) type PFN_vkCmdSetScissor =
    unsafe extern "system" fn(VkCommandBuffer, u32, u32, *const VkRect2D);
pub(crate) type PFN_vkCmdSetStencilReference =
    unsafe extern "system" fn(VkCommandBuffer, VkFlags, u32);
pub(crate) type PFN_vkCmdPushConstants =
    unsafe extern "system" fn(VkCommandBuffer, VkPipelineLayout, VkFlags, u32, u32, *const c_void);
pub(crate) type PFN_vkCmdDrawIndexed =
    unsafe extern "system" fn(VkCommandBuffer, u32, u32, u32, i32, u32);
pub(crate) type PFN_vkCmdCopyBuffer =
    unsafe extern "system" fn(VkCommandBuffer, VkBuffer, VkBuffer, u32, *const VkBufferCopy);
pub(crate) type PFN_vkCmdCopyBufferToImage = unsafe extern "system" fn(
    VkCommandBuffer,
    VkBuffer,
    VkImage,
    u32,
    u32,
    *const VkBufferImageCopy,
);
pub(crate) type PFN_vkCmdCopyImageToBuffer = unsafe extern "system" fn(
    VkCommandBuffer,
    VkImage,
    u32,
    VkBuffer,
    u32,
    *const VkBufferImageCopy,
);
pub(crate) type PFN_vkCmdCopyImage =
    unsafe extern "system" fn(VkCommandBuffer, VkImage, u32, VkImage, u32, u32, *const VkImageCopy);
pub(crate) type PFN_vkCmdBlitImage = unsafe extern "system" fn(
    VkCommandBuffer,
    VkImage,
    u32,
    VkImage,
    u32,
    u32,
    *const VkImageBlit,
    u32,
);
pub(crate) type PFN_vkCmdClearColorImage = unsafe extern "system" fn(
    VkCommandBuffer,
    VkImage,
    u32,
    *const VkClearColorValue,
    u32,
    *const VkImageSubresourceRange,
);
pub(crate) type PFN_vkCreateFence = unsafe extern "system" fn(
    VkDevice,
    *const VkFenceCreateInfo,
    *const c_void,
    *mut VkFence,
) -> VkResult;
pub(crate) type PFN_vkDestroyFence = unsafe extern "system" fn(VkDevice, VkFence, *const c_void);
pub(crate) type PFN_vkWaitForFences =
    unsafe extern "system" fn(VkDevice, u32, *const VkFence, VkBool32, u64) -> VkResult;
pub(crate) type PFN_vkResetFences =
    unsafe extern "system" fn(VkDevice, u32, *const VkFence) -> VkResult;
pub(crate) type PFN_vkCreateQueryPool = unsafe extern "system" fn(
    VkDevice,
    *const VkQueryPoolCreateInfo,
    *const c_void,
    *mut VkQueryPool,
) -> VkResult;
pub(crate) type PFN_vkDestroyQueryPool =
    unsafe extern "system" fn(VkDevice, VkQueryPool, *const c_void);
pub(crate) type PFN_vkCmdResetQueryPool =
    unsafe extern "system" fn(VkCommandBuffer, VkQueryPool, u32, u32);
pub(crate) type PFN_vkCmdWriteTimestamp =
    unsafe extern "system" fn(VkCommandBuffer, VkFlags, VkQueryPool, u32);
pub(crate) type PFN_vkEnumerateDeviceExtensionProperties = unsafe extern "system" fn(
    VkPhysicalDevice,
    *const c_char,
    *mut u32,
    *mut VkExtensionProperties,
) -> VkResult;
pub(crate) type PFN_vkCreateAndroidSurfaceKHR = unsafe extern "system" fn(
    VkInstance,
    *const VkAndroidSurfaceCreateInfoKHR,
    *const c_void,
    *mut VkSurfaceKHR,
) -> VkResult;
pub(crate) type PFN_vkCreateXlibSurfaceKHR = unsafe extern "system" fn(
    VkInstance,
    *const VkXlibSurfaceCreateInfoKHR,
    *const c_void,
    *mut VkSurfaceKHR,
) -> VkResult;
pub(crate) type PFN_vkCreateWaylandSurfaceKHR = unsafe extern "system" fn(
    VkInstance,
    *const VkWaylandSurfaceCreateInfoKHR,
    *const c_void,
    *mut VkSurfaceKHR,
) -> VkResult;
pub(crate) type PFN_vkDestroySurfaceKHR =
    unsafe extern "system" fn(VkInstance, VkSurfaceKHR, *const c_void);
pub(crate) type PFN_vkGetPhysicalDeviceSurfaceSupportKHR =
    unsafe extern "system" fn(VkPhysicalDevice, u32, VkSurfaceKHR, *mut VkBool32) -> VkResult;
pub(crate) type PFN_vkGetPhysicalDeviceSurfaceCapabilitiesKHR =
    unsafe extern "system" fn(
        VkPhysicalDevice,
        VkSurfaceKHR,
        *mut VkSurfaceCapabilitiesKHR,
    ) -> VkResult;
pub(crate) type PFN_vkGetPhysicalDeviceSurfaceFormatsKHR = unsafe extern "system" fn(
    VkPhysicalDevice,
    VkSurfaceKHR,
    *mut u32,
    *mut VkSurfaceFormatKHR,
) -> VkResult;
pub(crate) type PFN_vkGetPhysicalDeviceSurfacePresentModesKHR =
    unsafe extern "system" fn(VkPhysicalDevice, VkSurfaceKHR, *mut u32, *mut u32) -> VkResult;
pub(crate) type PFN_vkCreateSwapchainKHR = unsafe extern "system" fn(
    VkDevice,
    *const VkSwapchainCreateInfoKHR,
    *const c_void,
    *mut VkSwapchainKHR,
) -> VkResult;
pub(crate) type PFN_vkDestroySwapchainKHR =
    unsafe extern "system" fn(VkDevice, VkSwapchainKHR, *const c_void);
pub(crate) type PFN_vkGetSwapchainImagesKHR =
    unsafe extern "system" fn(VkDevice, VkSwapchainKHR, *mut u32, *mut VkImage) -> VkResult;
pub(crate) type PFN_vkAcquireNextImageKHR = unsafe extern "system" fn(
    VkDevice,
    VkSwapchainKHR,
    u64,
    VkSemaphore,
    VkFence,
    *mut u32,
) -> VkResult;
pub(crate) type PFN_vkQueuePresentKHR =
    unsafe extern "system" fn(VkQueue, *const VkPresentInfoKHR) -> VkResult;
pub(crate) type PFN_vkCreateSemaphore = unsafe extern "system" fn(
    VkDevice,
    *const VkSemaphoreCreateInfo,
    *const c_void,
    *mut VkSemaphore,
) -> VkResult;
pub(crate) type PFN_vkDestroySemaphore =
    unsafe extern "system" fn(VkDevice, VkSemaphore, *const c_void);
pub(crate) type PFN_vkCreateSampler = unsafe extern "system" fn(
    VkDevice,
    *const VkSamplerCreateInfo,
    *const c_void,
    *mut VkSampler,
) -> VkResult;
pub(crate) type PFN_vkDestroySampler =
    unsafe extern "system" fn(VkDevice, VkSampler, *const c_void);
pub(crate) type PFN_vkCreateDescriptorSetLayout = unsafe extern "system" fn(
    VkDevice,
    *const VkDescriptorSetLayoutCreateInfo,
    *const c_void,
    *mut VkDescriptorSetLayout,
) -> VkResult;
pub(crate) type PFN_vkDestroyDescriptorSetLayout =
    unsafe extern "system" fn(VkDevice, VkDescriptorSetLayout, *const c_void);
pub(crate) type PFN_vkResetDescriptorPool =
    unsafe extern "system" fn(VkDevice, VkDescriptorPool, VkFlags) -> VkResult;
pub(crate) type PFN_vkCreateDescriptorPool = unsafe extern "system" fn(
    VkDevice,
    *const VkDescriptorPoolCreateInfo,
    *const c_void,
    *mut VkDescriptorPool,
) -> VkResult;
pub(crate) type PFN_vkDestroyDescriptorPool =
    unsafe extern "system" fn(VkDevice, VkDescriptorPool, *const c_void);
pub(crate) type PFN_vkAllocateDescriptorSets = unsafe extern "system" fn(
    VkDevice,
    *const VkDescriptorSetAllocateInfo,
    *mut VkDescriptorSet,
) -> VkResult;
pub(crate) type PFN_vkFreeDescriptorSets =
    unsafe extern "system" fn(VkDevice, VkDescriptorPool, u32, *const VkDescriptorSet) -> VkResult;
pub(crate) type PFN_vkUpdateDescriptorSets =
    unsafe extern "system" fn(VkDevice, u32, *const VkWriteDescriptorSet, u32, *const c_void);
pub(crate) type PFN_vkCmdBindDescriptorSets = unsafe extern "system" fn(
    VkCommandBuffer,
    u32,
    VkPipelineLayout,
    u32,
    u32,
    *const VkDescriptorSet,
    u32,
    *const u32,
);
pub(crate) type PFN_vkCmdPipelineBarrier = unsafe extern "system" fn(
    VkCommandBuffer,
    VkFlags,
    VkFlags,
    VkFlags,
    u32,
    *const c_void,
    u32,
    *const c_void,
    u32,
    *const VkImageMemoryBarrier,
);
pub(crate) type PFN_vkGetQueryPoolResults = unsafe extern "system" fn(
    VkDevice,
    VkQueryPool,
    u32,
    u32,
    usize,
    *mut c_void,
    VkDeviceSize,
    VkFlags,
) -> VkResult;

/// All entry points the 05A pipeline calls, resolved once.
/// Instance-level functions load at `load()`; device-level
/// ones load in `load_device()` after `vkCreateDevice`.
pub(crate) struct VulkanLib {
    // Never read: the library stays loaded for the whole process.
    #[allow(dead_code)]
    pub(crate) dl_handle: *mut c_void,
    pub(crate) get_instance_proc_addr: PFN_vkGetInstanceProcAddr,
    pub(crate) create_instance: PFN_vkCreateInstance,
    pub(crate) destroy_instance: Option<PFN_vkDestroyInstance>,
    pub(crate) enumerate_instance_version: Option<PFN_vkEnumerateInstanceVersion>,
    pub(crate) enumerate_instance_layer_properties: Option<PFN_vkEnumerateInstanceLayerProperties>,
    pub(crate) enumerate_instance_extension_properties:
        Option<PFN_vkEnumerateInstanceExtensionProperties>,
    pub(crate) enumerate_physical_devices: Option<PFN_vkEnumeratePhysicalDevices>,
    pub(crate) get_physical_device_properties: Option<PFN_vkGetPhysicalDeviceProperties>,
    pub(crate) get_physical_device_memory_properties:
        Option<PFN_vkGetPhysicalDeviceMemoryProperties>,
    pub(crate) get_physical_device_queue_family_properties:
        Option<PFN_vkGetPhysicalDeviceQueueFamilyProperties>,
    pub(crate) get_physical_device_format_properties:
        Option<PFN_vkGetPhysicalDeviceFormatProperties>,
    pub(crate) create_device: Option<PFN_vkCreateDevice>,
    pub(crate) get_device_proc_addr: Option<PFN_vkGetDeviceProcAddr>,
    pub(crate) enumerate_device_extension_properties:
        Option<PFN_vkEnumerateDeviceExtensionProperties>,
    pub(crate) create_debug_messenger: Option<PFN_vkCreateDebugUtilsMessengerEXT>,
    pub(crate) destroy_debug_messenger: Option<PFN_vkDestroyDebugUtilsMessengerEXT>,
    pub(crate) create_android_surface: Option<PFN_vkCreateAndroidSurfaceKHR>,
    pub(crate) create_xlib_surface: Option<PFN_vkCreateXlibSurfaceKHR>,
    pub(crate) create_wayland_surface: Option<PFN_vkCreateWaylandSurfaceKHR>,
    pub(crate) destroy_surface: Option<PFN_vkDestroySurfaceKHR>,
    pub(crate) get_physical_device_surface_support:
        Option<PFN_vkGetPhysicalDeviceSurfaceSupportKHR>,
    pub(crate) get_physical_device_surface_capabilities:
        Option<PFN_vkGetPhysicalDeviceSurfaceCapabilitiesKHR>,
    pub(crate) get_physical_device_surface_formats:
        Option<PFN_vkGetPhysicalDeviceSurfaceFormatsKHR>,
    pub(crate) get_physical_device_surface_present_modes:
        Option<PFN_vkGetPhysicalDeviceSurfacePresentModesKHR>,
    // Device-level (filled by load_device).
    pub(crate) destroy_device: Option<PFN_vkDestroyDevice>,
    pub(crate) get_device_queue: Option<PFN_vkGetDeviceQueue>,
    pub(crate) device_wait_idle: Option<PFN_vkDeviceWaitIdle>,
    pub(crate) queue_wait_idle: Option<PFN_vkQueueWaitIdle>,
    pub(crate) queue_submit: Option<PFN_vkQueueSubmit>,
    pub(crate) create_buffer: Option<PFN_vkCreateBuffer>,
    pub(crate) destroy_buffer: Option<PFN_vkDestroyBuffer>,
    pub(crate) get_buffer_memory_requirements: Option<PFN_vkGetBufferMemoryRequirements>,
    pub(crate) allocate_memory: Option<PFN_vkAllocateMemory>,
    pub(crate) free_memory: Option<PFN_vkFreeMemory>,
    pub(crate) bind_buffer_memory: Option<PFN_vkBindBufferMemory>,
    pub(crate) map_memory: Option<PFN_vkMapMemory>,
    pub(crate) unmap_memory: Option<PFN_vkUnmapMemory>,
    pub(crate) create_image: Option<PFN_vkCreateImage>,
    pub(crate) destroy_image: Option<PFN_vkDestroyImage>,
    pub(crate) get_image_memory_requirements: Option<PFN_vkGetImageMemoryRequirements>,
    pub(crate) bind_image_memory: Option<PFN_vkBindImageMemory>,
    pub(crate) create_image_view: Option<PFN_vkCreateImageView>,
    pub(crate) destroy_image_view: Option<PFN_vkDestroyImageView>,
    pub(crate) create_shader_module: Option<PFN_vkCreateShaderModule>,
    pub(crate) destroy_shader_module: Option<PFN_vkDestroyShaderModule>,
    pub(crate) create_pipeline_cache: Option<PFN_vkCreatePipelineCache>,
    pub(crate) destroy_pipeline_cache: Option<PFN_vkDestroyPipelineCache>,
    pub(crate) create_render_pass: Option<PFN_vkCreateRenderPass>,
    pub(crate) destroy_render_pass: Option<PFN_vkDestroyRenderPass>,
    pub(crate) create_framebuffer: Option<PFN_vkCreateFramebuffer>,
    pub(crate) destroy_framebuffer: Option<PFN_vkDestroyFramebuffer>,
    pub(crate) create_pipeline_layout: Option<PFN_vkCreatePipelineLayout>,
    pub(crate) destroy_pipeline_layout: Option<PFN_vkDestroyPipelineLayout>,
    pub(crate) create_graphics_pipelines: Option<PFN_vkCreateGraphicsPipelines>,
    pub(crate) create_compute_pipelines: Option<PFN_vkCreateComputePipelines>,
    pub(crate) cmd_dispatch: Option<PFN_vkCmdDispatch>,
    pub(crate) destroy_pipeline: Option<PFN_vkDestroyPipeline>,
    pub(crate) create_command_pool: Option<PFN_vkCreateCommandPool>,
    pub(crate) destroy_command_pool: Option<PFN_vkDestroyCommandPool>,
    pub(crate) allocate_command_buffers: Option<PFN_vkAllocateCommandBuffers>,
    pub(crate) free_command_buffers: Option<PFN_vkFreeCommandBuffers>,
    pub(crate) reset_command_buffer: Option<PFN_vkResetCommandBuffer>,
    pub(crate) begin_command_buffer: Option<PFN_vkBeginCommandBuffer>,
    pub(crate) end_command_buffer: Option<PFN_vkEndCommandBuffer>,
    pub(crate) cmd_begin_render_pass: Option<PFN_vkCmdBeginRenderPass>,
    pub(crate) cmd_end_render_pass: Option<PFN_vkCmdEndRenderPass>,
    pub(crate) cmd_next_subpass: Option<PFN_vkCmdNextSubpass>,
    pub(crate) cmd_bind_pipeline: Option<PFN_vkCmdBindPipeline>,
    pub(crate) cmd_bind_vertex_buffers: Option<PFN_vkCmdBindVertexBuffers>,
    pub(crate) cmd_bind_index_buffer: Option<PFN_vkCmdBindIndexBuffer>,
    pub(crate) cmd_set_viewport: Option<PFN_vkCmdSetViewport>,
    pub(crate) cmd_set_scissor: Option<PFN_vkCmdSetScissor>,
    pub(crate) cmd_set_stencil_reference: Option<PFN_vkCmdSetStencilReference>,
    pub(crate) cmd_push_constants: Option<PFN_vkCmdPushConstants>,
    pub(crate) cmd_draw_indexed: Option<PFN_vkCmdDrawIndexed>,
    pub(crate) cmd_copy_image_to_buffer: Option<PFN_vkCmdCopyImageToBuffer>,
    pub(crate) cmd_copy_image: Option<PFN_vkCmdCopyImage>,
    pub(crate) cmd_blit_image: Option<PFN_vkCmdBlitImage>,
    pub(crate) cmd_clear_color_image: Option<PFN_vkCmdClearColorImage>,
    pub(crate) cmd_copy_buffer: Option<PFN_vkCmdCopyBuffer>,
    pub(crate) cmd_copy_buffer_to_image: Option<PFN_vkCmdCopyBufferToImage>,
    pub(crate) create_fence: Option<PFN_vkCreateFence>,
    pub(crate) destroy_fence: Option<PFN_vkDestroyFence>,
    pub(crate) wait_for_fences: Option<PFN_vkWaitForFences>,
    pub(crate) reset_fences: Option<PFN_vkResetFences>,
    pub(crate) create_query_pool: Option<PFN_vkCreateQueryPool>,
    pub(crate) destroy_query_pool: Option<PFN_vkDestroyQueryPool>,
    pub(crate) cmd_reset_query_pool: Option<PFN_vkCmdResetQueryPool>,
    pub(crate) cmd_write_timestamp: Option<PFN_vkCmdWriteTimestamp>,
    pub(crate) get_query_pool_results: Option<PFN_vkGetQueryPoolResults>,
    pub(crate) create_swapchain: Option<PFN_vkCreateSwapchainKHR>,
    pub(crate) destroy_swapchain: Option<PFN_vkDestroySwapchainKHR>,
    pub(crate) get_swapchain_images: Option<PFN_vkGetSwapchainImagesKHR>,
    pub(crate) acquire_next_image: Option<PFN_vkAcquireNextImageKHR>,
    pub(crate) queue_present: Option<PFN_vkQueuePresentKHR>,
    pub(crate) create_semaphore: Option<PFN_vkCreateSemaphore>,
    pub(crate) destroy_semaphore: Option<PFN_vkDestroySemaphore>,
    pub(crate) create_sampler: Option<PFN_vkCreateSampler>,
    pub(crate) destroy_sampler: Option<PFN_vkDestroySampler>,
    pub(crate) create_descriptor_set_layout: Option<PFN_vkCreateDescriptorSetLayout>,
    pub(crate) destroy_descriptor_set_layout: Option<PFN_vkDestroyDescriptorSetLayout>,
    pub(crate) create_descriptor_pool: Option<PFN_vkCreateDescriptorPool>,
    pub(crate) reset_descriptor_pool: Option<PFN_vkResetDescriptorPool>,
    pub(crate) destroy_descriptor_pool: Option<PFN_vkDestroyDescriptorPool>,
    pub(crate) allocate_descriptor_sets: Option<PFN_vkAllocateDescriptorSets>,
    pub(crate) free_descriptor_sets: Option<PFN_vkFreeDescriptorSets>,
    pub(crate) update_descriptor_sets: Option<PFN_vkUpdateDescriptorSets>,
    pub(crate) cmd_bind_descriptor_sets: Option<PFN_vkCmdBindDescriptorSets>,
    pub(crate) cmd_pipeline_barrier: Option<PFN_vkCmdPipelineBarrier>,
}

impl VulkanLib {
    /// Opens the loader and resolves instance-level entry
    /// points. Missing required symbols are an error.
    pub(crate) fn load() -> GpuResult<Self> {
        // SAFETY: open_loader handles nulls; the two globals
        // resolved here are spec-guaranteed via a null
        // instance. Instance-level functions are resolved
        // later with a real instance (see load_instance_fns):
        // per spec, a null instance only exposes globals.
        unsafe {
            let handle = open_loader()?;
            let get_instance_proc_addr: PFN_vkGetInstanceProcAddr = resolve(
                sym_from(handle, "vkGetInstanceProcAddr")?,
                "vkGetInstanceProcAddr",
            )?;
            let from_null = |name: &'static str| -> *const c_void {
                let c_name = CString::new(name).expect("static symbol name");
                get_instance_proc_addr(VK_NULL_HANDLE, c_name.as_ptr())
            };
            let create_instance: PFN_vkCreateInstance =
                resolve(from_null("vkCreateInstance"), "vkCreateInstance")?;
            let enumerate_instance_version = match from_null("vkEnumerateInstanceVersion") {
                p if p.is_null() => None,
                p => resolve(p, "vkEnumerateInstanceVersion").ok(),
            };
            Ok(Self {
                dl_handle: handle,
                create_instance,
                enumerate_instance_version,
                get_instance_proc_addr,
                destroy_instance: None,
                enumerate_instance_layer_properties: None,
                enumerate_instance_extension_properties: None,
                enumerate_physical_devices: None,
                get_physical_device_properties: None,
                get_physical_device_memory_properties: None,
                get_physical_device_queue_family_properties: None,
                get_physical_device_format_properties: None,
                create_device: None,
                get_device_proc_addr: None,
                enumerate_device_extension_properties: None,
                create_debug_messenger: None,
                destroy_debug_messenger: None,
                create_android_surface: None,
                create_xlib_surface: None,
                create_wayland_surface: None,
                destroy_surface: None,
                get_physical_device_surface_support: None,
                get_physical_device_surface_capabilities: None,
                get_physical_device_surface_formats: None,
                get_physical_device_surface_present_modes: None,
                destroy_device: None,
                get_device_queue: None,
                device_wait_idle: None,
                queue_wait_idle: None,
                queue_submit: None,
                create_buffer: None,
                destroy_buffer: None,
                get_buffer_memory_requirements: None,
                allocate_memory: None,
                free_memory: None,
                bind_buffer_memory: None,
                map_memory: None,
                unmap_memory: None,
                create_image: None,
                destroy_image: None,
                get_image_memory_requirements: None,
                bind_image_memory: None,
                create_image_view: None,
                destroy_image_view: None,
                create_shader_module: None,
                destroy_shader_module: None,
                create_pipeline_cache: None,
                destroy_pipeline_cache: None,
                create_render_pass: None,
                destroy_render_pass: None,
                create_framebuffer: None,
                destroy_framebuffer: None,
                create_pipeline_layout: None,
                destroy_pipeline_layout: None,
                create_graphics_pipelines: None,
                create_compute_pipelines: None,
                cmd_dispatch: None,
                destroy_pipeline: None,
                create_command_pool: None,
                destroy_command_pool: None,
                allocate_command_buffers: None,
                free_command_buffers: None,
                reset_command_buffer: None,
                begin_command_buffer: None,
                end_command_buffer: None,
                cmd_begin_render_pass: None,
                cmd_end_render_pass: None,
                cmd_next_subpass: None,
                cmd_bind_pipeline: None,
                cmd_bind_vertex_buffers: None,
                cmd_bind_index_buffer: None,
                cmd_set_viewport: None,
                cmd_set_scissor: None,
                cmd_set_stencil_reference: None,
                cmd_push_constants: None,
                cmd_draw_indexed: None,
                cmd_copy_image_to_buffer: None,
                cmd_copy_image: None,
                cmd_blit_image: None,
                cmd_clear_color_image: None,
                cmd_copy_buffer: None,
                cmd_copy_buffer_to_image: None,
                create_fence: None,
                destroy_fence: None,
                wait_for_fences: None,
                reset_fences: None,
                create_query_pool: None,
                destroy_query_pool: None,
                cmd_reset_query_pool: None,
                cmd_write_timestamp: None,
                get_query_pool_results: None,
                create_swapchain: None,
                destroy_swapchain: None,
                get_swapchain_images: None,
                acquire_next_image: None,
                queue_present: None,
                create_semaphore: None,
                destroy_semaphore: None,
                create_sampler: None,
                destroy_sampler: None,
                create_descriptor_set_layout: None,
                destroy_descriptor_set_layout: None,
                create_descriptor_pool: None,
                reset_descriptor_pool: None,
                destroy_descriptor_pool: None,
                allocate_descriptor_sets: None,
                free_descriptor_sets: None,
                update_descriptor_sets: None,
                cmd_bind_descriptor_sets: None,
                cmd_pipeline_barrier: None,
            })
        }
    }

    /// Resolves instance-level entry points with a live
    /// instance handle (the spec-correct way to obtain them).
    pub(crate) fn load_instance_fns(&mut self, instance: VkInstance) -> GpuResult<()> {
        // SAFETY: instance is a live Vulkan instance created
        // through this same loader.
        unsafe {
            let from_instance = |name: &'static str| -> GpuResult<*const c_void> {
                let c_name = CString::new(name).expect("static symbol name");
                let pointer = (self.get_instance_proc_addr)(instance, c_name.as_ptr());
                if pointer.is_null() {
                    Err(GpuError::SymbolMissing(name))
                } else {
                    Ok(pointer)
                }
            };
            macro_rules! inst {
                ($slot:ident, $name:literal, $ty:ty) => {
                    self.$slot = Some(resolve::<$ty>(from_instance($name)?, $name)?)
                };
            }
            inst!(destroy_instance, "vkDestroyInstance", PFN_vkDestroyInstance);
            // Optional on Android: its loader only exposes
            // layer/extension enumeration pre-instance
            // (resolved there in instance::create); a
            // missing post-instance pointer must not fail
            // device setup (found on physical hardware).
            if let Ok(pointer) = from_instance("vkEnumerateInstanceLayerProperties") {
                self.enumerate_instance_layer_properties =
                    resolve::<PFN_vkEnumerateInstanceLayerProperties>(
                        pointer,
                        "vkEnumerateInstanceLayerProperties",
                    )
                    .ok();
            }
            if let Ok(pointer) = from_instance("vkEnumerateInstanceExtensionProperties") {
                self.enumerate_instance_extension_properties =
                    resolve::<PFN_vkEnumerateInstanceExtensionProperties>(
                        pointer,
                        "vkEnumerateInstanceExtensionProperties",
                    )
                    .ok();
            }
            inst!(
                enumerate_physical_devices,
                "vkEnumeratePhysicalDevices",
                PFN_vkEnumeratePhysicalDevices
            );
            inst!(
                get_physical_device_properties,
                "vkGetPhysicalDeviceProperties",
                PFN_vkGetPhysicalDeviceProperties
            );
            inst!(
                get_physical_device_memory_properties,
                "vkGetPhysicalDeviceMemoryProperties",
                PFN_vkGetPhysicalDeviceMemoryProperties
            );
            inst!(
                get_physical_device_queue_family_properties,
                "vkGetPhysicalDeviceQueueFamilyProperties",
                PFN_vkGetPhysicalDeviceQueueFamilyProperties
            );
            inst!(
                get_physical_device_format_properties,
                "vkGetPhysicalDeviceFormatProperties",
                PFN_vkGetPhysicalDeviceFormatProperties
            );
            inst!(create_device, "vkCreateDevice", PFN_vkCreateDevice);
            inst!(
                get_device_proc_addr,
                "vkGetDeviceProcAddr",
                PFN_vkGetDeviceProcAddr
            );
            inst!(
                enumerate_device_extension_properties,
                "vkEnumerateDeviceExtensionProperties",
                PFN_vkEnumerateDeviceExtensionProperties
            );
            // Optional entry points (platform/extension
            // dependent): absence must not fail instance
            // setup — surface support is negotiated later.
            if let Ok(pointer) = from_instance("vkCreateAndroidSurfaceKHR") {
                self.create_android_surface =
                    resolve::<PFN_vkCreateAndroidSurfaceKHR>(pointer, "vkCreateAndroidSurfaceKHR")
                        .ok();
            }
            if let Ok(pointer) = from_instance("vkCreateXlibSurfaceKHR") {
                self.create_xlib_surface =
                    resolve::<PFN_vkCreateXlibSurfaceKHR>(pointer, "vkCreateXlibSurfaceKHR").ok();
            }
            if let Ok(pointer) = from_instance("vkCreateWaylandSurfaceKHR") {
                self.create_wayland_surface =
                    resolve::<PFN_vkCreateWaylandSurfaceKHR>(pointer, "vkCreateWaylandSurfaceKHR")
                        .ok();
            }
            if let Ok(pointer) = from_instance("vkCreateDebugUtilsMessengerEXT") {
                self.create_debug_messenger = resolve::<PFN_vkCreateDebugUtilsMessengerEXT>(
                    pointer,
                    "vkCreateDebugUtilsMessengerEXT",
                )
                .ok();
            }
            if let Ok(pointer) = from_instance("vkDestroyDebugUtilsMessengerEXT") {
                self.destroy_debug_messenger = resolve::<PFN_vkDestroyDebugUtilsMessengerEXT>(
                    pointer,
                    "vkDestroyDebugUtilsMessengerEXT",
                )
                .ok();
            }
            inst!(
                destroy_surface,
                "vkDestroySurfaceKHR",
                PFN_vkDestroySurfaceKHR
            );
            inst!(
                get_physical_device_surface_support,
                "vkGetPhysicalDeviceSurfaceSupportKHR",
                PFN_vkGetPhysicalDeviceSurfaceSupportKHR
            );
            inst!(
                get_physical_device_surface_capabilities,
                "vkGetPhysicalDeviceSurfaceCapabilitiesKHR",
                PFN_vkGetPhysicalDeviceSurfaceCapabilitiesKHR
            );
            inst!(
                get_physical_device_surface_formats,
                "vkGetPhysicalDeviceSurfaceFormatsKHR",
                PFN_vkGetPhysicalDeviceSurfaceFormatsKHR
            );
            inst!(
                get_physical_device_surface_present_modes,
                "vkGetPhysicalDeviceSurfacePresentModesKHR",
                PFN_vkGetPhysicalDeviceSurfacePresentModesKHR
            );
            Ok(())
        }
    }

    /// Resolves device-level entry points after `vkCreateDevice`.
    pub(crate) fn load_device(&mut self, device: VkDevice) -> GpuResult<()> {
        // SAFETY: device is a live logical device; pointers
        // come from its own proc-addr table.
        unsafe {
            let get_device_proc_addr =
                self.dev(&self.get_device_proc_addr, "vkGetDeviceProcAddr")?;
            let from_device = |name: &'static str| -> GpuResult<*const c_void> {
                let c_name = CString::new(name).expect("static symbol name");
                let pointer = get_device_proc_addr(device, c_name.as_ptr());
                if pointer.is_null() {
                    Err(GpuError::SymbolMissing(name))
                } else {
                    Ok(pointer)
                }
            };
            macro_rules! dev {
                ($name:literal, $ty:ty) => {
                    Some(resolve::<$ty>(from_device($name)?, $name)?)
                };
            }
            self.destroy_device = dev!("vkDestroyDevice", PFN_vkDestroyDevice);
            self.get_device_queue = dev!("vkGetDeviceQueue", PFN_vkGetDeviceQueue);
            self.device_wait_idle = dev!("vkDeviceWaitIdle", PFN_vkDeviceWaitIdle);
            self.queue_wait_idle = dev!("vkQueueWaitIdle", PFN_vkQueueWaitIdle);
            self.queue_submit = dev!("vkQueueSubmit", PFN_vkQueueSubmit);
            self.create_buffer = dev!("vkCreateBuffer", PFN_vkCreateBuffer);
            self.destroy_buffer = dev!("vkDestroyBuffer", PFN_vkDestroyBuffer);
            self.get_buffer_memory_requirements = dev!(
                "vkGetBufferMemoryRequirements",
                PFN_vkGetBufferMemoryRequirements
            );
            self.allocate_memory = dev!("vkAllocateMemory", PFN_vkAllocateMemory);
            self.free_memory = dev!("vkFreeMemory", PFN_vkFreeMemory);
            self.bind_buffer_memory = dev!("vkBindBufferMemory", PFN_vkBindBufferMemory);
            self.map_memory = dev!("vkMapMemory", PFN_vkMapMemory);
            self.unmap_memory = dev!("vkUnmapMemory", PFN_vkUnmapMemory);
            self.create_image = dev!("vkCreateImage", PFN_vkCreateImage);
            self.destroy_image = dev!("vkDestroyImage", PFN_vkDestroyImage);
            self.get_image_memory_requirements = dev!(
                "vkGetImageMemoryRequirements",
                PFN_vkGetImageMemoryRequirements
            );
            self.bind_image_memory = dev!("vkBindImageMemory", PFN_vkBindImageMemory);
            self.create_image_view = dev!("vkCreateImageView", PFN_vkCreateImageView);
            self.destroy_image_view = dev!("vkDestroyImageView", PFN_vkDestroyImageView);
            self.create_shader_module = dev!("vkCreateShaderModule", PFN_vkCreateShaderModule);
            self.destroy_shader_module = dev!("vkDestroyShaderModule", PFN_vkDestroyShaderModule);
            self.create_pipeline_cache = dev!("vkCreatePipelineCache", PFN_vkCreatePipelineCache);
            self.destroy_pipeline_cache =
                dev!("vkDestroyPipelineCache", PFN_vkDestroyPipelineCache);
            self.create_render_pass = dev!("vkCreateRenderPass", PFN_vkCreateRenderPass);
            self.destroy_render_pass = dev!("vkDestroyRenderPass", PFN_vkDestroyRenderPass);
            self.create_framebuffer = dev!("vkCreateFramebuffer", PFN_vkCreateFramebuffer);
            self.destroy_framebuffer = dev!("vkDestroyFramebuffer", PFN_vkDestroyFramebuffer);
            self.create_pipeline_layout =
                dev!("vkCreatePipelineLayout", PFN_vkCreatePipelineLayout);
            self.destroy_pipeline_layout =
                dev!("vkDestroyPipelineLayout", PFN_vkDestroyPipelineLayout);
            self.create_graphics_pipelines =
                dev!("vkCreateGraphicsPipelines", PFN_vkCreateGraphicsPipelines);
            self.create_compute_pipelines =
                dev!("vkCreateComputePipelines", PFN_vkCreateComputePipelines);
            self.cmd_dispatch = dev!("vkCmdDispatch", PFN_vkCmdDispatch);
            self.destroy_pipeline = dev!("vkDestroyPipeline", PFN_vkDestroyPipeline);
            self.create_command_pool = dev!("vkCreateCommandPool", PFN_vkCreateCommandPool);
            self.destroy_command_pool = dev!("vkDestroyCommandPool", PFN_vkDestroyCommandPool);
            self.allocate_command_buffers =
                dev!("vkAllocateCommandBuffers", PFN_vkAllocateCommandBuffers);
            self.free_command_buffers = dev!("vkFreeCommandBuffers", PFN_vkFreeCommandBuffers);
            self.reset_command_buffer = dev!("vkResetCommandBuffer", PFN_vkResetCommandBuffer);
            self.begin_command_buffer = dev!("vkBeginCommandBuffer", PFN_vkBeginCommandBuffer);
            self.end_command_buffer = dev!("vkEndCommandBuffer", PFN_vkEndCommandBuffer);
            self.cmd_begin_render_pass = dev!("vkCmdBeginRenderPass", PFN_vkCmdBeginRenderPass);
            self.cmd_end_render_pass = dev!("vkCmdEndRenderPass", PFN_vkCmdEndRenderPass);
            self.cmd_next_subpass = dev!("vkCmdNextSubpass", PFN_vkCmdNextSubpass);
            self.cmd_bind_pipeline = dev!("vkCmdBindPipeline", PFN_vkCmdBindPipeline);
            self.cmd_bind_vertex_buffers =
                dev!("vkCmdBindVertexBuffers", PFN_vkCmdBindVertexBuffers);
            self.cmd_bind_index_buffer = dev!("vkCmdBindIndexBuffer", PFN_vkCmdBindIndexBuffer);
            self.cmd_set_viewport = dev!("vkCmdSetViewport", PFN_vkCmdSetViewport);
            self.cmd_set_scissor = dev!("vkCmdSetScissor", PFN_vkCmdSetScissor);
            self.cmd_set_stencil_reference =
                dev!("vkCmdSetStencilReference", PFN_vkCmdSetStencilReference);
            self.cmd_push_constants = dev!("vkCmdPushConstants", PFN_vkCmdPushConstants);
            self.cmd_draw_indexed = dev!("vkCmdDrawIndexed", PFN_vkCmdDrawIndexed);
            self.cmd_copy_image_to_buffer =
                dev!("vkCmdCopyImageToBuffer", PFN_vkCmdCopyImageToBuffer);
            self.cmd_copy_buffer = dev!("vkCmdCopyBuffer", PFN_vkCmdCopyBuffer);
            self.cmd_copy_buffer_to_image =
                dev!("vkCmdCopyBufferToImage", PFN_vkCmdCopyBufferToImage);
            self.cmd_copy_image = dev!("vkCmdCopyImage", PFN_vkCmdCopyImage);
            self.cmd_blit_image = dev!("vkCmdBlitImage", PFN_vkCmdBlitImage);
            self.cmd_clear_color_image = dev!("vkCmdClearColorImage", PFN_vkCmdClearColorImage);
            self.create_fence = dev!("vkCreateFence", PFN_vkCreateFence);
            self.destroy_fence = dev!("vkDestroyFence", PFN_vkDestroyFence);
            self.wait_for_fences = dev!("vkWaitForFences", PFN_vkWaitForFences);
            self.reset_fences = dev!("vkResetFences", PFN_vkResetFences);
            self.create_query_pool = dev!("vkCreateQueryPool", PFN_vkCreateQueryPool);
            self.destroy_query_pool = dev!("vkDestroyQueryPool", PFN_vkDestroyQueryPool);
            self.cmd_reset_query_pool = dev!("vkCmdResetQueryPool", PFN_vkCmdResetQueryPool);
            self.cmd_write_timestamp = dev!("vkCmdWriteTimestamp", PFN_vkCmdWriteTimestamp);
            self.get_query_pool_results = dev!("vkGetQueryPoolResults", PFN_vkGetQueryPoolResults);
            self.create_swapchain = dev!("vkCreateSwapchainKHR", PFN_vkCreateSwapchainKHR);
            self.destroy_swapchain = dev!("vkDestroySwapchainKHR", PFN_vkDestroySwapchainKHR);
            self.get_swapchain_images =
                dev!("vkGetSwapchainImagesKHR", PFN_vkGetSwapchainImagesKHR);
            self.acquire_next_image = dev!("vkAcquireNextImageKHR", PFN_vkAcquireNextImageKHR);
            self.queue_present = dev!("vkQueuePresentKHR", PFN_vkQueuePresentKHR);
            self.create_semaphore = dev!("vkCreateSemaphore", PFN_vkCreateSemaphore);
            self.destroy_semaphore = dev!("vkDestroySemaphore", PFN_vkDestroySemaphore);
            self.create_sampler = dev!("vkCreateSampler", PFN_vkCreateSampler);
            self.destroy_sampler = dev!("vkDestroySampler", PFN_vkDestroySampler);
            self.create_descriptor_set_layout = dev!(
                "vkCreateDescriptorSetLayout",
                PFN_vkCreateDescriptorSetLayout
            );
            self.destroy_descriptor_set_layout = dev!(
                "vkDestroyDescriptorSetLayout",
                PFN_vkDestroyDescriptorSetLayout
            );
            self.reset_descriptor_pool = dev!("vkResetDescriptorPool", PFN_vkResetDescriptorPool);
            self.create_descriptor_pool =
                dev!("vkCreateDescriptorPool", PFN_vkCreateDescriptorPool);
            self.destroy_descriptor_pool =
                dev!("vkDestroyDescriptorPool", PFN_vkDestroyDescriptorPool);
            self.allocate_descriptor_sets =
                dev!("vkAllocateDescriptorSets", PFN_vkAllocateDescriptorSets);
            self.free_descriptor_sets = dev!("vkFreeDescriptorSets", PFN_vkFreeDescriptorSets);
            self.update_descriptor_sets =
                dev!("vkUpdateDescriptorSets", PFN_vkUpdateDescriptorSets);
            self.cmd_bind_descriptor_sets =
                dev!("vkCmdBindDescriptorSets", PFN_vkCmdBindDescriptorSets);
            self.cmd_pipeline_barrier = dev!("vkCmdPipelineBarrier", PFN_vkCmdPipelineBarrier);
            Ok(())
        }
    }

    /// Unwraps a required device-level entry point (presence
    /// was verified by `load_device`).
    pub(crate) fn dev<T: Copy>(&self, slot: &Option<T>, name: &'static str) -> GpuResult<T> {
        slot.ok_or(GpuError::SymbolMissing(name))
    }
}
