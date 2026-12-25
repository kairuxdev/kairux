//! Minimal hand-written Vulkan FFI types and constants.
//!
//! Only the slice of the Vulkan 1.0 ABI the 05A offscreen
//! pipeline needs. Numeric constants were transcribed from the
//! official `vulkan_core.h` (verified against the NDK copy);
//! structs are `repr(C)` with spec field order. Handles are
//! opaque pointers (`VK_NULL_HANDLE` = null); every creation
//! goes through the loader's typed function pointers, and all
//! `unsafe` is confined to `loader.rs` / `instance.rs` call
//! sites that uphold the documented invariants (valid handles,
//! checked `VkResult`s, buffers sized for the spec's writes).
//!
//! Deliberately absent: the giant limits/features structs
//! (device properties are read through a sized opaque buffer,
//! features are passed as null = all disabled) and any
//! surface/swapchain types (native presentation is a later
//! milestone; see the phase report).

#![allow(non_camel_case_types)]

use std::os::raw::{c_char, c_int, c_void};

pub(crate) type VkBool32 = u32;
pub(crate) type VkFlags = u32;
pub(crate) type VkResult = c_int;
pub(crate) type VkDeviceSize = u64;

pub(crate) type VkInstance = *mut c_void;
pub(crate) type VkPhysicalDevice = *mut c_void;
pub(crate) type VkDevice = *mut c_void;
pub(crate) type VkQueue = *mut c_void;
pub(crate) type VkBuffer = *mut c_void;
pub(crate) type VkDeviceMemory = *mut c_void;
pub(crate) type VkImage = *mut c_void;
pub(crate) type VkImageView = *mut c_void;
pub(crate) type VkShaderModule = *mut c_void;
pub(crate) type VkPipelineLayout = *mut c_void;
pub(crate) type VkPipeline = *mut c_void;
pub(crate) type VkPipelineCache = *mut c_void;
pub(crate) type VkRenderPass = *mut c_void;
pub(crate) type VkFramebuffer = *mut c_void;
pub(crate) type VkCommandPool = *mut c_void;
pub(crate) type VkCommandBuffer = *mut c_void;
pub(crate) type VkFence = *mut c_void;
pub(crate) type VkQueryPool = *mut c_void;
pub(crate) type VkSurfaceKHR = *mut c_void;
pub(crate) type VkSwapchainKHR = *mut c_void;
pub(crate) type VkSemaphore = *mut c_void;
pub(crate) type VkSampler = *mut c_void;
pub(crate) type VkDescriptorSetLayout = *mut c_void;
pub(crate) type VkDescriptorPool = *mut c_void;
pub(crate) type VkDescriptorSet = *mut c_void;

pub(crate) const VK_NULL_HANDLE: *mut c_void = std::ptr::null_mut();
pub(crate) const VK_TRUE: VkBool32 = 1;
pub(crate) const VK_FALSE: VkBool32 = 0;
pub(crate) const VK_SUCCESS: VkResult = 0;
pub(crate) const VK_ERROR_OUT_OF_HOST_MEMORY: VkResult = -1;
pub(crate) const VK_ERROR_OUT_OF_DEVICE_MEMORY: VkResult = -2;
pub(crate) const VK_ERROR_DEVICE_LOST: VkResult = -4;
pub(crate) const VK_TIMEOUT: u64 = u64::MAX; // indefinite wait

// VkStructureType values (vulkan_core.h).
pub(crate) const VK_STRUCTURE_TYPE_APPLICATION_INFO: c_int = 0;
pub(crate) const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: c_int = 1;
pub(crate) const VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO: c_int = 2;
pub(crate) const VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO: c_int = 3;
pub(crate) const VK_STRUCTURE_TYPE_SUBMIT_INFO: c_int = 4;
pub(crate) const VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO: c_int = 5;
pub(crate) const VK_STRUCTURE_TYPE_FENCE_CREATE_INFO: c_int = 8;
pub(crate) const VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO: c_int = 12;
pub(crate) const VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO: c_int = 14;
pub(crate) const VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO: c_int = 15;
pub(crate) const VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO: c_int = 16;
pub(crate) const VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO: c_int = 17;
pub(crate) const VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO: c_int = 18;
pub(crate) const VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO: c_int = 19;
pub(crate) const VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO: c_int = 20;
pub(crate) const VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO: c_int = 22;
pub(crate) const VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO: c_int = 23;
pub(crate) const VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO: c_int = 24;
pub(crate) const VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO: c_int = 26;
pub(crate) const VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO: c_int = 27;
pub(crate) const VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO: c_int = 28;
pub(crate) const VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO: c_int = 30;
pub(crate) const VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO: c_int = 37;
pub(crate) const VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO: c_int = 38;
pub(crate) const VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO: c_int = 39;
pub(crate) const VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO: c_int = 40;
pub(crate) const VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO: c_int = 42;
pub(crate) const VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO: c_int = 43;
pub(crate) const VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO: c_int = 11;
pub(crate) const VK_QUERY_TYPE_TIMESTAMP: u32 = 2;
pub(crate) const VK_QUERY_RESULT_64_BIT: VkFlags = 0x0000_0001;
pub(crate) const VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT: VkFlags = 0x0000_0001;
pub(crate) const VK_TIMEOUT_RESULT: VkResult = 2;
pub(crate) const VK_SUBOPTIMAL_KHR_RESULT: VkResult = 1000001003;
pub(crate) const VK_ERROR_OUT_OF_DATE_KHR_RESULT: VkResult = -1000001004;
pub(crate) const VK_ERROR_SURFACE_LOST_KHR: VkResult = -1000000000;
pub(crate) const VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR: c_int = 1000001000;
pub(crate) const VK_STRUCTURE_TYPE_PRESENT_INFO_KHR: c_int = 1000001001;
pub(crate) const VK_STRUCTURE_TYPE_XLIB_SURFACE_CREATE_INFO_KHR: c_int = 1000004000;
pub(crate) const VK_STRUCTURE_TYPE_WAYLAND_SURFACE_CREATE_INFO_KHR: c_int = 1000006000;
pub(crate) const VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO: c_int = 9;
pub(crate) const VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO: c_int = 31;
pub(crate) const VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO: c_int = 32;
pub(crate) const VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO: c_int = 33;
pub(crate) const VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO: c_int = 34;
pub(crate) const VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET: c_int = 35;
pub(crate) const VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER: c_int = 45;
pub(crate) const VK_PRESENT_MODE_MAILBOX_KHR: u32 = 1;
pub(crate) const VK_PRESENT_MODE_FIFO_KHR: u32 = 2;
pub(crate) const VK_COLOR_SPACE_SRGB_NONLINEAR_KHR: u32 = 0;
pub(crate) const VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR: VkFlags = 0x1;
pub(crate) const VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR: VkFlags = 0x1;
pub(crate) const VK_FORMAT_B8G8R8A8_UNORM: u32 = 44;
pub(crate) const VK_FORMAT_R8G8B8A8_SRGB: u32 = 43;
pub(crate) const VK_FORMAT_B8G8R8A8_SRGB: u32 = 50;
pub(crate) const VK_FILTER_NEAREST: u32 = 0;
pub(crate) const VK_FILTER_LINEAR: u32 = 1;
pub(crate) const VK_SAMPLER_ADDRESS_MODE_REPEAT: u32 = 0;
pub(crate) const VK_SAMPLER_ADDRESS_MODE_MIRRORED_REPEAT: u32 = 1;
pub(crate) const VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE: u32 = 2;
pub(crate) const VK_SAMPLER_MIPMAP_MODE_LINEAR: u32 = 1;
pub(crate) const VK_SAMPLER_MIPMAP_MODE_NEAREST: u32 = 0;
pub(crate) const VK_LOD_CLAMP_NONE: f32 = 1000.0;
pub(crate) const VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER: u32 = 1;
pub(crate) const VK_DESCRIPTOR_POOL_CREATE_FREE_DESCRIPTOR_SET_BIT: VkFlags = 0x1;
pub(crate) const VK_ACCESS_SHADER_READ_BIT: VkFlags = 0x0000_0020;
pub(crate) const VK_ACCESS_TRANSFER_WRITE_BIT: VkFlags = 0x0000_1000;
/// Values verified against vulkan_core.h (offsetof/enum probe).
pub(crate) const VK_ACCESS_INDEX_READ_BIT: VkFlags = 0x0000_0002;
pub(crate) const VK_ATTACHMENT_LOAD_OP_DONT_CARE: u32 = 2;
pub(crate) const VK_ATTACHMENT_STORE_OP_DONT_CARE: u32 = 1;
pub(crate) const VK_PIPELINE_STAGE_LATE_FRAGMENT_TESTS_BIT: VkFlags = 0x0000_0200;
pub(crate) const VK_ACCESS_VERTEX_ATTRIBUTE_READ_BIT: VkFlags = 0x0000_0004;
pub(crate) const VK_PIPELINE_STAGE_VERTEX_SHADER_BIT: VkFlags = 0x0000_0008;
pub(crate) const VK_COMPARE_OP_LESS: u32 = 1;
pub(crate) const VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL: u32 = 7;
pub(crate) const VK_FORMAT_D24_UNORM_S8_UINT: u32 = 129;
/// Depth-only formats (KGA.2 spatial target selection);
/// values verified against vulkan_core.h.
pub(crate) const VK_FORMAT_D16_UNORM: u32 = 124;
pub(crate) const VK_FORMAT_D32_SFLOAT: u32 = 126;
pub(crate) const VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT: VkFlags = 0x0000_0020;
pub(crate) const VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL: u32 = 3;
pub(crate) const VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL: u32 = 4;
pub(crate) const VK_IMAGE_ASPECT_DEPTH_BIT: VkFlags = 0x0000_0002;
pub(crate) const VK_IMAGE_ASPECT_STENCIL_BIT: VkFlags = 0x0000_0004;
pub(crate) const VK_STENCIL_OP_KEEP: u32 = 0;
pub(crate) const VK_STENCIL_OP_INCREMENT_AND_CLAMP: u32 = 3;
pub(crate) const VK_STENCIL_OP_DECREMENT_AND_CLAMP: u32 = 4;
pub(crate) const VK_COMPARE_OP_LESS_OR_EQUAL: u32 = 3;
pub(crate) const VK_STENCIL_FACE_FRONT_AND_BACK_BIT: VkFlags = 0x3;
pub(crate) const VK_COMPARE_OP_ALWAYS: u32 = 7;
pub(crate) const VK_DYNAMIC_STATE_STENCIL_REFERENCE: u32 = 8;
pub(crate) const VK_PIPELINE_STAGE_EARLY_FRAGMENT_TESTS_BIT: VkFlags = 0x0000_0100;
pub(crate) const VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT: VkFlags = 0x0000_0400;
pub(crate) const VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_READ_BIT: VkFlags = 0x0000_0200;
pub(crate) const VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO: c_int = 25;
pub(crate) const VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT: VkFlags = 0x0000_0080;
pub(crate) const VK_PIPELINE_STAGE_ALL_COMMANDS_BIT: VkFlags = 0x0001_0000;
pub(crate) const VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL: u32 = 5;
pub(crate) const VK_IMAGE_LAYOUT_PRESENT_SRC_KHR: u32 = 1000001002;
pub(crate) const VK_QUEUE_FAMILY_IGNORED: u32 = 0xFFFF_FFFF;

pub(crate) const VK_FORMAT_R8G8B8A8_UNORM: u32 = 37;
pub(crate) const VK_FORMAT_R32G32_SFLOAT: u32 = 103;
pub(crate) const VK_FORMAT_R8_UNORM: u32 = 9;
pub(crate) const VK_FORMAT_R32G32B32_SFLOAT: u32 = 106;
pub(crate) const VK_FORMAT_D16_UNORM_S8_UINT: u32 = 128;
pub(crate) const VK_FORMAT_D32_SFLOAT_S8_UINT: u32 = 130;
pub(crate) const VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT: VkFlags = 0x0000_0200;
pub(crate) const VK_IMAGE_USAGE_TRANSIENT_ATTACHMENT_BIT: VkFlags = 0x0000_0040;
pub(crate) const VK_IMAGE_USAGE_INPUT_ATTACHMENT_BIT: VkFlags = 0x0000_0080;
pub(crate) const VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT: u32 = 10;
pub(crate) const VK_FORMAT_R32_SFLOAT: u32 = 100;
pub(crate) const VK_FORMAT_R16G16B16A16_UINT: u32 = 95;
pub(crate) const VK_FORMAT_R32G32B32A32_SFLOAT: u32 = 109;
pub(crate) const VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BIT: VkFlags = 0x0000_0080;
pub(crate) const VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT: VkFlags = 0x0000_0001;
pub(crate) const VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT: VkFlags = 0x0000_1000;

pub(crate) const VK_IMAGE_TYPE_2D: u32 = 1;
pub(crate) const VK_IMAGE_TILING_OPTIMAL: u32 = 0;
pub(crate) const VK_IMAGE_VIEW_TYPE_2D: u32 = 1;
pub(crate) const VK_IMAGE_ASPECT_COLOR_BIT: VkFlags = 0x0000_0001;
pub(crate) const VK_SAMPLE_COUNT_1_BIT: u32 = 0x0000_0001;
pub(crate) const VK_SAMPLE_COUNT_4_BIT: u32 = 0x0000_0004;

pub(crate) const VK_IMAGE_USAGE_TRANSFER_SRC_BIT: VkFlags = 0x0000_0001;
pub(crate) const VK_IMAGE_USAGE_TRANSFER_DST_BIT: VkFlags = 0x0000_0002;
pub(crate) const VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT: VkFlags = 0x0000_0010;
pub(crate) const VK_IMAGE_USAGE_SAMPLED_BIT: VkFlags = 0x0000_0004;
pub(crate) const VK_BUFFER_USAGE_TRANSFER_SRC_BIT: VkFlags = 0x0000_0001;
pub(crate) const VK_BUFFER_USAGE_TRANSFER_DST_BIT: VkFlags = 0x0000_0002;
pub(crate) const VK_BUFFER_USAGE_VERTEX_BUFFER_BIT: VkFlags = 0x0000_0080;
pub(crate) const VK_BUFFER_USAGE_INDEX_BUFFER_BIT: VkFlags = 0x0000_0040;

pub(crate) const VK_IMAGE_LAYOUT_UNDEFINED: u32 = 0;
pub(crate) const VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL: u32 = 2;
pub(crate) const VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL: u32 = 6;
pub(crate) const VK_ATTACHMENT_LOAD_OP_CLEAR: u32 = 1;
pub(crate) const VK_ATTACHMENT_LOAD_OP_LOAD: u32 = 0;
pub(crate) const VK_ATTACHMENT_STORE_OP_STORE: u32 = 0;
pub(crate) const VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT: VkFlags = 0x0000_0100;
pub(crate) const VK_ACCESS_TRANSFER_READ_BIT: VkFlags = 0x0000_0800;
pub(crate) const VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT: VkFlags = 0x0000_0400;
pub(crate) const VK_PIPELINE_STAGE_TRANSFER_BIT: VkFlags = 0x0000_1000;
pub(crate) const VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT: VkFlags = 0x0000_2000;
pub(crate) const VK_SUBPASS_EXTERNAL: u32 = 0xFFFF_FFFF;
pub(crate) const VK_QUEUE_GRAPHICS_BIT: VkFlags = 0x0000_0001;

pub(crate) const VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT: VkFlags = 0x0000_0001;
pub(crate) const VK_MEMORY_PROPERTY_LAZILY_ALLOCATED_BIT: VkFlags = 0x0000_0010;
pub(crate) const VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT: VkFlags = 0x0000_0002;
pub(crate) const VK_MEMORY_PROPERTY_HOST_COHERENT_BIT: VkFlags = 0x0000_0004;
pub(crate) const VK_MEMORY_PROPERTY_HOST_CACHED_BIT: VkFlags = 0x0000_0008;

pub(crate) const VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU: c_int = 1;
pub(crate) const VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU: c_int = 2;
pub(crate) const VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU: c_int = 3;
pub(crate) const VK_PHYSICAL_DEVICE_TYPE_CPU: c_int = 4;

pub(crate) const VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST: u32 = 3;
pub(crate) const VK_POLYGON_MODE_FILL: u32 = 0;
pub(crate) const VK_FRONT_FACE_COUNTER_CLOCKWISE: u32 = 0;
/// Values verified against vulkan_core.h.
pub(crate) const VK_FRONT_FACE_CLOCKWISE: u32 = 1;
pub(crate) const VK_CULL_MODE_BACK_BIT: VkFlags = 0x0000_0002;
pub(crate) const VK_CULL_MODE_NONE: VkFlags = 0;
pub(crate) const VK_BLEND_FACTOR_ZERO: u32 = 0;
pub(crate) const VK_BLEND_FACTOR_ONE: u32 = 1;
pub(crate) const VK_BLEND_FACTOR_SRC_ALPHA: u32 = 6;
pub(crate) const VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA: u32 = 7;
pub(crate) const VK_BLEND_OP_ADD: u32 = 0;
pub(crate) const VK_COLOR_COMPONENT_RED_BIT: VkFlags = 0x1;
pub(crate) const VK_COLOR_COMPONENT_GREEN_BIT: VkFlags = 0x2;
pub(crate) const VK_COLOR_COMPONENT_BLUE_BIT: VkFlags = 0x4;
pub(crate) const VK_COLOR_COMPONENT_ALPHA_BIT: VkFlags = 0x8;
pub(crate) const VK_SHADER_STAGE_VERTEX_BIT: VkFlags = 0x0000_0001;
pub(crate) const VK_SHADER_STAGE_FRAGMENT_BIT: VkFlags = 0x0000_0010;
pub(crate) const VK_DYNAMIC_STATE_VIEWPORT: u32 = 0;
pub(crate) const VK_DYNAMIC_STATE_SCISSOR: u32 = 1;
pub(crate) const VK_VERTEX_INPUT_RATE_VERTEX: u32 = 0;
pub(crate) const VK_VERTEX_INPUT_RATE_INSTANCE: u32 = 1;
pub(crate) const VK_INDEX_TYPE_UINT32: u32 = 1;
pub(crate) const VK_PIPELINE_BIND_POINT_GRAPHICS: u32 = 0;
pub(crate) const VK_PIPELINE_BIND_POINT_COMPUTE: u32 = 1;
pub(crate) const VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO: c_int = 29;
pub(crate) const VK_QUEUE_COMPUTE_BIT: VkFlags = 0x0000_0002;
pub(crate) const VK_SHADER_STAGE_COMPUTE_BIT: VkFlags = 0x0000_0020;
pub(crate) const VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT: VkFlags = 0x0000_0800;
pub(crate) const VK_ACCESS_SHADER_WRITE_BIT: VkFlags = 0x0000_0040;
pub(crate) const VK_DESCRIPTOR_TYPE_STORAGE_BUFFER: u32 = 7;
pub(crate) const VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC: u32 = 8;
pub(crate) const VK_WHOLE_SIZE: VkDeviceSize = u64::MAX;
pub(crate) const VK_STRUCTURE_TYPE_MEMORY_BARRIER: c_int = 46;
pub(crate) const VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER: c_int = 44;
pub(crate) const VK_PIPELINE_STAGE_HOST_BIT: VkFlags = 0x0000_4000;
pub(crate) const VK_ACCESS_HOST_WRITE_BIT: VkFlags = 0x0000_4000;
pub(crate) const VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT: VkFlags = 0x0000_0010;
pub(crate) const VK_BUFFER_USAGE_STORAGE_BUFFER_BIT: VkFlags = 0x0000_0020;
pub(crate) const VK_SUBPASS_CONTENTS_INLINE: u32 = 0;
pub(crate) const VK_COMMAND_BUFFER_LEVEL_PRIMARY: u32 = 0;
pub(crate) const VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT: VkFlags = 0x0000_0002;
pub(crate) const VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT: VkFlags = 0x0000_0001;
pub(crate) const VK_COMPONENT_SWIZZLE_IDENTITY: u32 = 0;

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct VkExtent2D {
    pub width: u32,
    pub height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkExtent3D {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct VkOffset2D {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkOffset3D {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct VkRect2D {
    pub offset: VkOffset2D,
    pub extent: VkExtent2D,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkApplicationInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub p_application_name: *const c_char,
    pub application_version: u32,
    pub p_engine_name: *const c_char,
    pub engine_version: u32,
    pub api_version: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkInstanceCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub p_application_info: *const VkApplicationInfo,
    pub enabled_layer_count: u32,
    pub pp_enabled_layer_names: *const *const c_char,
    pub enabled_extension_count: u32,
    pub pp_enabled_extension_names: *const *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkMemoryHeap {
    pub size: VkDeviceSize,
    pub flags: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkMemoryType {
    pub property_flags: VkFlags,
    pub heap_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkPhysicalDeviceMemoryProperties {
    pub memory_type_count: u32,
    pub memory_types: [VkMemoryType; 32],
    pub memory_heap_count: u32,
    pub memory_heaps: [VkMemoryHeap; 16],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkQueueFamilyProperties {
    pub queue_flags: VkFlags,
    pub queue_count: u32,
    pub timestamp_bit_count: u32,
    pub min_image_transfer_granularity: VkExtent3D,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkFormatProperties {
    pub linear_tiling_features: VkFlags,
    pub optimal_tiling_features: VkFlags,
    pub buffer_features: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkDeviceQueueCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub queue_family_index: u32,
    pub queue_count: u32,
    pub p_queue_priorities: *const f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkDeviceCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub queue_create_info_count: u32,
    pub p_queue_create_infos: *const VkDeviceQueueCreateInfo,
    pub enabled_layer_count: u32,
    pub pp_enabled_layer_names: *const *const c_char,
    pub enabled_extension_count: u32,
    pub pp_enabled_extension_names: *const *const c_char,
    pub p_enabled_features: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkMemoryRequirements {
    pub size: VkDeviceSize,
    pub alignment: VkDeviceSize,
    pub memory_type_bits: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkMemoryAllocateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub allocation_size: VkDeviceSize,
    pub memory_type_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkBufferCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub size: VkDeviceSize,
    pub usage: VkFlags,
    pub sharing_mode: u32,
    pub queue_family_index_count: u32,
    pub p_queue_family_indices: *const u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkImageCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub image_type: u32,
    pub format: u32,
    pub extent: VkExtent3D,
    pub mip_levels: u32,
    pub array_layers: u32,
    pub samples: u32,
    pub tiling: u32,
    pub usage: VkFlags,
    pub sharing_mode: u32,
    pub queue_family_index_count: u32,
    pub p_queue_family_indices: *const u32,
    pub initial_layout: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkComponentMapping {
    pub r: u32,
    pub g: u32,
    pub b: u32,
    pub a: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkImageSubresourceRange {
    pub aspect_mask: VkFlags,
    pub base_mip_level: u32,
    pub level_count: u32,
    pub base_array_layer: u32,
    pub layer_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkImageViewCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub image: VkImage,
    pub view_type: u32,
    pub format: u32,
    pub components: VkComponentMapping,
    pub subresource_range: VkImageSubresourceRange,
}

#[repr(C)]
pub(crate) struct VkPipelineCacheCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub initial_data_size: usize,
    pub p_initial_data: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkShaderModuleCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub code_size: usize,
    pub p_code: *const u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkPipelineShaderStageCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub stage: VkFlags,
    pub module: VkShaderModule,
    pub p_name: *const c_char,
    pub p_specialization_info: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkVertexInputBindingDescription {
    pub binding: u32,
    pub stride: u32,
    pub input_rate: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkVertexInputAttributeDescription {
    pub location: u32,
    pub binding: u32,
    pub format: u32,
    pub offset: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkPipelineVertexInputStateCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub vertex_binding_description_count: u32,
    pub p_vertex_binding_descriptions: *const VkVertexInputBindingDescription,
    pub vertex_attribute_description_count: u32,
    pub p_vertex_attribute_descriptions: *const VkVertexInputAttributeDescription,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkPipelineInputAssemblyStateCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub topology: u32,
    pub primitive_restart_enable: VkBool32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkPipelineViewportStateCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub viewport_count: u32,
    pub p_viewports: *const VkViewport,
    pub scissor_count: u32,
    pub p_scissors: *const VkRect2D,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkViewport {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub min_depth: f32,
    pub max_depth: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkPipelineRasterizationStateCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub depth_clamp_enable: VkBool32,
    pub rasterizer_discard_enable: VkBool32,
    pub polygon_mode: u32,
    pub cull_mode: VkFlags,
    pub front_face: u32,
    pub depth_bias_enable: VkBool32,
    pub depth_bias_constant_factor: f32,
    pub depth_bias_clamp: f32,
    pub depth_bias_slope_factor: f32,
    pub line_width: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkPipelineMultisampleStateCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub rasterization_samples: u32,
    pub sample_shading_enable: VkBool32,
    pub min_sample_shading: f32,
    pub p_sample_mask: *const u32,
    pub alpha_to_coverage_enable: VkBool32,
    pub alpha_to_one_enable: VkBool32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkPipelineColorBlendAttachmentState {
    pub blend_enable: VkBool32,
    pub src_color_blend_factor: u32,
    pub dst_color_blend_factor: u32,
    pub color_blend_op: u32,
    pub src_alpha_blend_factor: u32,
    pub dst_alpha_blend_factor: u32,
    pub alpha_blend_op: u32,
    pub color_write_mask: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkPipelineColorBlendStateCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub logic_op_enable: VkBool32,
    pub logic_op: u32,
    pub attachment_count: u32,
    pub p_attachments: *const VkPipelineColorBlendAttachmentState,
    pub blend_constants: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkPipelineDynamicStateCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub dynamic_state_count: u32,
    pub p_dynamic_states: *const u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkPushConstantRange {
    pub stage_flags: VkFlags,
    pub offset: u32,
    pub size: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkPipelineLayoutCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub set_layout_count: u32,
    pub p_set_layouts: *const VkPipelineLayout,
    pub push_constant_range_count: u32,
    pub p_push_constant_ranges: *const VkPushConstantRange,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkGraphicsPipelineCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub stage_count: u32,
    pub p_stages: *const VkPipelineShaderStageCreateInfo,
    pub p_vertex_input_state: *const VkPipelineVertexInputStateCreateInfo,
    pub p_input_assembly_state: *const VkPipelineInputAssemblyStateCreateInfo,
    pub p_tessellation_state: *const c_void,
    pub p_viewport_state: *const VkPipelineViewportStateCreateInfo,
    pub p_rasterization_state: *const VkPipelineRasterizationStateCreateInfo,
    pub p_multisample_state: *const VkPipelineMultisampleStateCreateInfo,
    pub p_depth_stencil_state: *const VkPipelineDepthStencilStateCreateInfo,
    pub p_color_blend_state: *const VkPipelineColorBlendStateCreateInfo,
    pub p_dynamic_state: *const VkPipelineDynamicStateCreateInfo,
    pub layout: VkPipelineLayout,
    pub render_pass: VkRenderPass,
    pub subpass: u32,
    pub base_pipeline_handle: VkPipeline,
    pub base_pipeline_index: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkAttachmentDescription {
    pub flags: VkFlags,
    pub format: u32,
    pub samples: u32,
    pub load_op: u32,
    pub store_op: u32,
    pub stencil_load_op: u32,
    pub stencil_store_op: u32,
    pub initial_layout: u32,
    pub final_layout: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkAttachmentReference {
    pub attachment: u32,
    pub layout: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkSubpassDescription {
    pub flags: VkFlags,
    pub pipeline_bind_point: u32,
    pub input_attachment_count: u32,
    pub p_input_attachments: *const VkAttachmentReference,
    pub color_attachment_count: u32,
    pub p_color_attachments: *const VkAttachmentReference,
    pub p_resolve_attachments: *const VkAttachmentReference,
    pub p_depth_stencil_attachment: *const VkAttachmentReference,
    pub preserve_attachment_count: u32,
    pub p_preserve_attachments: *const u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkSubpassDependency {
    pub src_subpass: u32,
    pub dst_subpass: u32,
    pub src_stage_mask: VkFlags,
    pub dst_stage_mask: VkFlags,
    pub src_access_mask: VkFlags,
    pub dst_access_mask: VkFlags,
    pub dependency_flags: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkRenderPassCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub attachment_count: u32,
    pub p_attachments: *const VkAttachmentDescription,
    pub subpass_count: u32,
    pub p_subpasses: *const VkSubpassDescription,
    pub dependency_count: u32,
    pub p_dependencies: *const VkSubpassDependency,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkFramebufferCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub render_pass: VkRenderPass,
    pub attachment_count: u32,
    pub p_attachments: *const VkImageView,
    pub width: u32,
    pub height: u32,
    pub layers: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkCommandPoolCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub queue_family_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkCommandBufferAllocateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub command_pool: VkCommandPool,
    pub level: u32,
    pub command_buffer_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkCommandBufferBeginInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub p_inheritance_info: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkClearColorValueF32 {
    pub float32: [f32; 4],
}

/// VkClearColorValue union view used by vkCmdClearColorImage
/// (float32 member; 16-byte layout identical).
pub(crate) type VkClearColorValue = VkClearColorValueF32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkClearValue {
    pub color: VkClearColorValueF32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkRenderPassBeginInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub render_pass: VkRenderPass,
    pub framebuffer: VkFramebuffer,
    pub render_area: VkRect2D,
    pub clear_value_count: u32,
    pub p_clear_values: *const VkClearValue,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkSubmitInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub wait_semaphore_count: u32,
    pub p_wait_semaphores: *const VkFence,
    pub p_wait_dst_stage_mask: *const VkFlags,
    pub command_buffer_count: u32,
    pub p_command_buffers: *const VkCommandBuffer,
    pub signal_semaphore_count: u32,
    pub p_signal_semaphores: *const VkFence,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkFenceCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkImageSubresourceLayers {
    pub aspect_mask: VkFlags,
    pub mip_level: u32,
    pub base_array_layer: u32,
    pub layer_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkBufferCopy {
    pub src_offset: VkDeviceSize,
    pub dst_offset: VkDeviceSize,
    pub size: VkDeviceSize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkBufferImageCopy {
    pub buffer_offset: VkDeviceSize,
    pub buffer_row_length: u32,
    pub buffer_image_height: u32,
    pub image_subresource: VkImageSubresourceLayers,
    pub image_offset: VkOffset3D,
    pub image_extent: VkExtent3D,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkImageCopy {
    pub src_subresource: VkImageSubresourceLayers,
    pub src_offset: VkOffset3D,
    pub dst_subresource: VkImageSubresourceLayers,
    pub dst_offset: VkOffset3D,
    pub extent: VkExtent3D,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkImageBlit {
    pub src_subresource: VkImageSubresourceLayers,
    pub src_offsets: [VkOffset3D; 2],
    pub dst_subresource: VkImageSubresourceLayers,
    pub dst_offsets: [VkOffset3D; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkLayerProperties {
    pub layer_name: [c_char; 256],
    pub spec_version: u32,
    pub implementation_version: u32,
    pub description: [c_char; 256],
}

/// `VK_EXT_debug_utils` messenger (Phase 05E.0 structured
/// validation capture; handle is a non-dispatchable u64).
pub(crate) type VkDebugUtilsMessengerEXT = u64;
pub(crate) const VK_STRUCTURE_TYPE_DEBUG_UTILS_MESSENGER_CREATE_INFO_EXT: c_int = 1_000_128_004;
pub(crate) const VK_DEBUG_UTILS_MESSAGE_SEVERITY_INFO_BIT_EXT: u32 = 0x0000_0010;
pub(crate) const VK_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT: u32 = 0x0000_0100;
pub(crate) const VK_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT: u32 = 0x0000_1000;
pub(crate) const VK_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT: u32 = 0x0000_0001;
pub(crate) const VK_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT: u32 = 0x0000_0002;
pub(crate) const VK_DEBUG_UTILS_MESSAGE_TYPE_PERFORMANCE_BIT_EXT: u32 = 0x0000_0004;

pub(crate) type PFN_vkDebugUtilsMessengerCallbackEXT = unsafe extern "system" fn(
    u32,
    u32,
    *const VkDebugUtilsMessengerCallbackDataEXT,
    *mut c_void,
) -> u32;

#[repr(C)]
pub(crate) struct VkDebugUtilsMessengerCreateInfoEXT {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: u32,
    pub message_severity: u32,
    pub message_type: u32,
    pub pfn_user_callback: PFN_vkDebugUtilsMessengerCallbackEXT,
    pub p_user_data: *mut c_void,
}

#[repr(C)]
pub(crate) struct VkDebugUtilsObjectNameInfoEXT {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub object_type: u32,
    pub object_handle: u64,
    pub p_object_name: *const c_char,
}

#[repr(C)]
pub(crate) struct VkDebugUtilsMessengerCallbackDataEXT {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: u32,
    pub p_message_id_name: *const c_char,
    pub message_id_number: i32,
    pub p_message: *const c_char,
    pub queue_label_count: u32,
    pub p_queue_labels: *const c_void,
    pub command_buffer_label_count: u32,
    pub p_command_buffer_labels: *const c_void,
    pub object_count: u32,
    pub p_objects: *const VkDebugUtilsObjectNameInfoEXT,
}

pub(crate) type PFN_vkCreateDebugUtilsMessengerEXT = unsafe extern "system" fn(
    VkInstance,
    *const VkDebugUtilsMessengerCreateInfoEXT,
    *const c_void,
    *mut VkDebugUtilsMessengerEXT,
) -> VkResult;
pub(crate) type PFN_vkDestroyDebugUtilsMessengerEXT =
    unsafe extern "system" fn(VkInstance, VkDebugUtilsMessengerEXT, *const c_void);

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkExtensionProperties {
    pub extension_name: [c_char; 256],
    pub spec_version: u32,
}

impl Default for VkLayerProperties {
    fn default() -> Self {
        Self {
            layer_name: [0; 256],
            spec_version: 0,
            implementation_version: 0,
            description: [0; 256],
        }
    }
}

impl Default for VkExtensionProperties {
    fn default() -> Self {
        Self {
            extension_name: [0; 256],
            spec_version: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkQueryPoolCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub query_type: u32,
    pub query_count: u32,
    pub pipeline_statistics: VkFlags,
}

pub(crate) const VK_STRUCTURE_TYPE_ANDROID_SURFACE_CREATE_INFO_KHR: c_int = 1_000_008_000;

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkAndroidSurfaceCreateInfoKHR {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    /// `ANativeWindow*` owned by the Android host.
    pub window: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkWaylandSurfaceCreateInfoKHR {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub display: *mut c_void,
    pub surface: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkXlibSurfaceCreateInfoKHR {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub display: *mut c_void,
    pub window: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkSurfaceCapabilitiesKHR {
    pub min_image_count: u32,
    pub max_image_count: u32,
    pub current_extent: VkExtent2D,
    pub min_image_extent: VkExtent2D,
    pub max_image_extent: VkExtent2D,
    pub max_image_array_layers: u32,
    pub supported_transforms: VkFlags,
    pub current_transform: VkFlags,
    pub supported_composite_alpha: VkFlags,
    pub supported_usage_flags: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkSurfaceFormatKHR {
    pub format: u32,
    pub color_space: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkSwapchainCreateInfoKHR {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub surface: VkSurfaceKHR,
    pub min_image_count: u32,
    pub image_format: u32,
    pub image_color_space: u32,
    pub image_extent: VkExtent2D,
    pub image_array_layers: u32,
    pub image_usage: VkFlags,
    pub image_sharing_mode: u32,
    pub queue_family_index_count: u32,
    pub p_queue_family_indices: *const u32,
    pub pre_transform: VkFlags,
    pub composite_alpha: VkFlags,
    pub present_mode: u32,
    pub clipped: VkBool32,
    pub old_swapchain: VkSwapchainKHR,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkPresentInfoKHR {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub wait_semaphore_count: u32,
    pub p_wait_semaphores: *const VkSemaphore,
    pub swapchain_count: u32,
    pub p_swapchains: *const VkSwapchainKHR,
    pub p_image_indices: *const u32,
    pub p_results: *mut VkResult,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkSemaphoreCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkSamplerCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub mag_filter: u32,
    pub min_filter: u32,
    pub mipmap_mode: u32,
    pub address_mode_u: u32,
    pub address_mode_v: u32,
    pub address_mode_w: u32,
    pub mip_lod_bias: f32,
    pub anisotropy_enable: VkBool32,
    pub max_anisotropy: f32,
    pub compare_enable: VkBool32,
    pub compare_op: u32,
    pub min_lod: f32,
    pub max_lod: f32,
    pub border_color: u32,
    pub unnormalized_coordinates: VkBool32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkComputePipelineCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub stage: VkPipelineShaderStageCreateInfo,
    pub layout: VkPipelineLayout,
    pub base_pipeline_handle: VkPipeline,
    pub base_pipeline_index: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkDescriptorBufferInfo {
    pub buffer: VkBuffer,
    pub offset: VkDeviceSize,
    pub range: VkDeviceSize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkBufferMemoryBarrier {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub src_access_mask: VkFlags,
    pub dst_access_mask: VkFlags,
    pub src_queue_family_index: u32,
    pub dst_queue_family_index: u32,
    pub buffer: VkBuffer,
    pub offset: VkDeviceSize,
    pub size: VkDeviceSize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkMemoryBarrier {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub src_access_mask: VkFlags,
    pub dst_access_mask: VkFlags,
    pub src_queue_family_index: u32,
    pub dst_queue_family_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkDescriptorSetLayoutBinding {
    pub binding: u32,
    pub descriptor_type: u32,
    pub descriptor_count: u32,
    pub stage_flags: VkFlags,
    pub p_immutable_samplers: *const VkSampler,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkDescriptorSetLayoutCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub binding_count: u32,
    pub p_bindings: *const VkDescriptorSetLayoutBinding,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkDescriptorPoolSize {
    pub ty: u32,
    pub descriptor_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkDescriptorPoolCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub max_sets: u32,
    pub pool_size_count: u32,
    pub p_pool_sizes: *const VkDescriptorPoolSize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkDescriptorSetAllocateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub descriptor_pool: VkDescriptorPool,
    pub descriptor_set_count: u32,
    pub p_set_layouts: *const VkDescriptorSetLayout,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkDescriptorImageInfo {
    pub sampler: VkSampler,
    pub image_view: VkImageView,
    pub image_layout: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkWriteDescriptorSet {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub dst_set: VkDescriptorSet,
    pub dst_binding: u32,
    pub dst_array_element: u32,
    pub descriptor_count: u32,
    pub descriptor_type: u32,
    pub p_image_info: *const VkDescriptorImageInfo,
    pub p_buffer_info: *const c_void,
    pub p_texel_buffer_view: *const VkImageView,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkImageMemoryBarrier {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub src_access_mask: VkFlags,
    pub dst_access_mask: VkFlags,
    pub old_layout: u32,
    pub new_layout: u32,
    pub src_queue_family_index: u32,
    pub dst_queue_family_index: u32,
    pub image: VkImage,
    pub subresource_range: VkImageSubresourceRange,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct VkStencilOpState {
    pub fail_op: u32,
    pub pass_op: u32,
    pub depth_fail_op: u32,
    pub compare_op: u32,
    pub compare_mask: u32,
    pub write_mask: u32,
    pub reference: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct VkPipelineDepthStencilStateCreateInfo {
    pub s_type: c_int,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub depth_test_enable: VkBool32,
    pub depth_write_enable: VkBool32,
    pub depth_compare_op: u32,
    pub depth_bounds_test_enable: VkBool32,
    pub stencil_test_enable: VkBool32,
    pub front: VkStencilOpState,
    pub back: VkStencilOpState,
    pub min_depth_bounds: f32,
    pub max_depth_bounds: f32,
}

#[cfg(test)]
mod abi_tests {
    use super::*;

    #[test]
    fn struct_sizes_match_the_vulkan_abi() {
        // Sizes pinned against vulkan_core.h layouts on
        // 64-bit targets (pointer-sized handles).
        assert_eq!(size_of::<VkExtent2D>(), 8);
        assert_eq!(size_of::<VkExtent3D>(), 12);
        assert_eq!(size_of::<VkMemoryRequirements>(), 24);
        assert_eq!(size_of::<VkQueueFamilyProperties>(), 24);
        assert_eq!(size_of::<VkViewport>(), 24);
        assert_eq!(size_of::<VkClearValue>(), 16);
        assert_eq!(size_of::<VkVertexInputBindingDescription>(), 12);
        assert_eq!(size_of::<VkVertexInputAttributeDescription>(), 16);
        assert_eq!(size_of::<VkAttachmentReference>(), 8);
        assert_eq!(size_of::<VkPushConstantRange>(), 12);
        assert_eq!(align_of::<VkMemoryRequirements>(), 8);
        assert_eq!(align_of::<VkPhysicalDeviceMemoryProperties>(), 8);
        // Sizes verified against vulkan_core.h offsetof probe:
        assert_eq!(size_of::<VkPipelineLayoutCreateInfo>(), 48);
        assert_eq!(size_of::<VkGraphicsPipelineCreateInfo>(), 144);
        assert_eq!(size_of::<VkQueryPoolCreateInfo>(), 32);
        assert_eq!(size_of::<VkSurfaceCapabilitiesKHR>(), 52);
        assert_eq!(size_of::<VkSwapchainCreateInfoKHR>(), 104);
        assert_eq!(size_of::<VkPresentInfoKHR>(), 64);
        assert_eq!(size_of::<VkDescriptorSetLayoutBinding>(), 24);
        // 06D compute additions, verified against
        // vulkan_core.h (sizeof/offsetof probe).
        assert_eq!(size_of::<VkComputePipelineCreateInfo>(), 96);
        assert_eq!(size_of::<VkDescriptorBufferInfo>(), 24);
        assert_eq!(size_of::<VkBufferMemoryBarrier>(), 56);
        assert_eq!(size_of::<VkMemoryBarrier>(), 32);
        assert_eq!(size_of::<VkWriteDescriptorSet>(), 64);
        assert_eq!(size_of::<VkImageMemoryBarrier>(), 72);
        assert_eq!(size_of::<VkImageBlit>(), 80);
        assert_eq!(size_of::<VkStencilOpState>(), 28);
        assert_eq!(size_of::<VkPipelineDepthStencilStateCreateInfo>(), 104);
        // 05E.0: sizes/offsets verified against
        // vulkan_core.h (the description field is 256, not
        // 512 — that bug broke layer enumeration).
        assert_eq!(size_of::<VkLayerProperties>(), 520);
        assert_eq!(size_of::<VkDebugUtilsMessengerCreateInfoEXT>(), 48);
        assert_eq!(size_of::<VkDebugUtilsMessengerCallbackDataEXT>(), 96);
        assert_eq!(
            std::mem::offset_of!(VkDebugUtilsMessengerCallbackDataEXT, p_message_id_name),
            24
        );
        assert_eq!(
            std::mem::offset_of!(VkDebugUtilsMessengerCallbackDataEXT, message_id_number),
            32
        );
        assert_eq!(
            std::mem::offset_of!(VkDebugUtilsMessengerCallbackDataEXT, p_message),
            40
        );
        assert_eq!(
            std::mem::offset_of!(VkDebugUtilsMessengerCallbackDataEXT, object_count),
            80
        );
        assert_eq!(
            std::mem::offset_of!(VkDebugUtilsMessengerCallbackDataEXT, p_objects),
            88
        );
        assert_eq!(size_of::<VkDebugUtilsObjectNameInfoEXT>(), 40);
        // Android surface create info (05E.2), verified
        // against the NDK vulkan headers: sType+pNext+
        // flags+window with padding = 32 bytes.
        assert_eq!(size_of::<VkAndroidSurfaceCreateInfoKHR>(), 32);
        assert_eq!(
            std::mem::offset_of!(VkAndroidSurfaceCreateInfoKHR, window),
            24
        );
        assert_eq!(
            VK_STRUCTURE_TYPE_ANDROID_SURFACE_CREATE_INFO_KHR,
            1_000_008_000
        );
    }

    #[test]
    fn format_and_usage_constants_match_the_spec() {
        // Pinned against vulkan_core.h (VK_FORMAT_* /
        // VK_IMAGE_USAGE_* / feature bits). The R32G32B32
        // SFLOAT entry was 107 (vec4 UINT) until 05E.0.
        assert_eq!(VK_FORMAT_R8_UNORM, 9);
        assert_eq!(VK_FORMAT_R8G8B8A8_UNORM, 37);
        assert_eq!(VK_FORMAT_B8G8R8A8_UNORM, 44);
        assert_eq!(VK_FORMAT_R32_SFLOAT, 100);
        assert_eq!(VK_FORMAT_R32G32_SFLOAT, 103);
        assert_eq!(VK_FORMAT_R32G32B32_SFLOAT, 106);
        assert_eq!(VK_FORMAT_R16G16B16A16_UINT, 95);
        assert_eq!(VK_FORMAT_R32G32B32A32_SFLOAT, 109);
        assert_eq!(VK_FORMAT_D16_UNORM, 124);
        assert_eq!(VK_FORMAT_D32_SFLOAT, 126);
        assert_eq!(VK_FORMAT_D16_UNORM_S8_UINT, 128);
        assert_eq!(VK_FORMAT_D24_UNORM_S8_UINT, 129);
        assert_eq!(VK_FORMAT_D32_SFLOAT_S8_UINT, 130);
        assert_eq!(VK_IMAGE_USAGE_TRANSFER_SRC_BIT, 0x1);
        assert_eq!(VK_IMAGE_USAGE_TRANSFER_DST_BIT, 0x2);
        assert_eq!(VK_IMAGE_USAGE_SAMPLED_BIT, 0x4);
        assert_eq!(VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT, 0x10);
        assert_eq!(VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT, 0x20);
        assert_eq!(VK_IMAGE_USAGE_TRANSIENT_ATTACHMENT_BIT, 0x40);
        assert_eq!(VK_IMAGE_USAGE_INPUT_ATTACHMENT_BIT, 0x80);
        assert_eq!(VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT, 0x1);
        assert_eq!(VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT, 0x1000);
        assert_eq!(VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BIT, 0x80);
        assert_eq!(VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT, 0x200);
        assert_eq!(
            VK_STRUCTURE_TYPE_DEBUG_UTILS_MESSENGER_CREATE_INFO_EXT,
            1_000_128_004
        );
    }
}
