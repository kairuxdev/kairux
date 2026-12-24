//! Vulkan instance/device creation and physical-device
//! selection for the offscreen 05A pipeline.
//!
//! Selection policy: candidates must expose a graphics queue
//! family and `R8G8B8A8_UNORM` color-attachment support.
//! Among those, dedicated GPUs score above integrated, which
//! score above virtual/software (Lavapipe and friends are
//! usable but never reported as hardware acceleration).
//! The chosen device's properties feed the diagnostics.

// The unsafe fns in this module uphold the invariants
// documented on create()/choose_and_create; call sites
// are confined to create()'s single unsafe block.
#![allow(unsafe_op_in_unsafe_fn)]

use std::ffi::CString;
use std::os::raw::c_void;
use std::ptr;

use super::ffi::*;
use super::loader::{
    GpuError, GpuResult, PFN_vkEnumerateInstanceLayerProperties, PFN_vkGetPhysicalDeviceProperties,
    VulkanLib, check,
};

/// Human-readable facts about the selected device.
#[derive(Clone, Debug)]
pub(crate) struct DeviceInfo {
    pub(crate) name: String,
    pub(crate) device_type: i32,
    pub(crate) api_version: u32,
    pub(crate) queue_family: u32,
    pub(crate) max_image_dimension_2d: u32,
    /// Depth/stencil format chosen for this device (the
    /// first candidate the driver actually exposes with
    /// depth-stencil attachment support; RADV, for
    /// example, reports zero features for D24S8, so the
    /// format must never be assumed).
    pub(crate) depth_stencil_format: u32,
    /// Color and depth attachments can have four samples.
    pub(crate) msaa_4x: bool,
    /// Queried compute limits (KMF.8A dispatch safety).
    pub(crate) max_compute_workgroup_count: [u32; 3],
    pub(crate) max_compute_workgroup_invocations: u32,
    /// The selected graphics queue family also advertises
    /// compute work (06D coverage dispatches run on the
    /// same queue; never assume graphics implies compute).
    pub(crate) compute_supported: bool,
    /// GPU timestamp tick period in nanoseconds.
    pub(crate) timestamp_period: f32,
}

impl DeviceInfo {
    pub(crate) fn type_name(&self) -> &'static str {
        match self.device_type {
            VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU => "Discrete GPU",
            VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU => "Integrated GPU",
            VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU => "Virtual GPU",
            VK_PHYSICAL_DEVICE_TYPE_CPU => "Software (CPU)",
            _ => "Other",
        }
    }

    pub(crate) fn api_version_string(&self) -> String {
        format!(
            "{}.{}.{}",
            (self.api_version >> 22) & 0x7f,
            (self.api_version >> 12) & 0x3ff,
            self.api_version & 0xfff
        )
    }
}

#[cfg(debug_assertions)]
thread_local! {
    /// Validation errors raised by calls of this thread, for
    /// the check when the context is dropped.
    static VALIDATION_ERRORS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Structured validation callback (Phase 05E.0): prints
/// severity, type, VUID/message id, message and involved
/// objects to stderr. Never aborts the failing call
/// (returns VK_FALSE): validation must report, not hide.
unsafe extern "system" fn validation_callback(
    severity: u32,
    message_type: u32,
    data: *const VkDebugUtilsMessengerCallbackDataEXT,
    _user_data: *mut c_void,
) -> u32 {
    // SAFETY: `data` is owned by the validation layer for
    // the duration of the callback; strings are valid
    // C strings for that duration.
    unsafe {
        let severity_name = if severity & VK_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT != 0 {
            "ERROR"
        } else if severity & VK_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT != 0 {
            "WARNING"
        } else if severity & VK_DEBUG_UTILS_MESSAGE_SEVERITY_INFO_BIT_EXT != 0 {
            "INFO"
        } else {
            "VERBOSE"
        };
        let type_name = if message_type & VK_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT != 0 {
            "validation"
        } else if message_type & VK_DEBUG_UTILS_MESSAGE_TYPE_PERFORMANCE_BIT_EXT != 0 {
            "performance"
        } else {
            "general"
        };
        #[cfg(debug_assertions)]
        if severity & VK_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT != 0 {
            VALIDATION_ERRORS.set(VALIDATION_ERRORS.get() + 1);
        }
        if data.is_null() {
            eprintln!("[kairux-vulkan] {severity_name} ({type_name})");
            return 0;
        }
        let id_name = if (*data).p_message_id_name.is_null() {
            "(no-id)".to_string()
        } else {
            std::ffi::CStr::from_ptr((*data).p_message_id_name)
                .to_string_lossy()
                .into_owned()
        };
        let message = if (*data).p_message.is_null() {
            String::new()
        } else {
            std::ffi::CStr::from_ptr((*data).p_message)
                .to_string_lossy()
                .into_owned()
        };
        let mut objects = String::new();
        if !(*data).p_objects.is_null() {
            for i in 0..(*data).object_count.min(4) {
                let obj = (*data).p_objects.add(i as usize);
                objects.push_str(&format!(
                    " [type={:#x} handle={:#x}]",
                    (*obj).object_type,
                    (*obj).object_handle
                ));
            }
        }
        eprintln!(
            "[kairux-vulkan] {severity_name} ({type_name}) {}#{}: {}{}",
            id_name,
            (*data).message_id_number,
            message,
            objects
        );
    }
    0
}

/// Score for device selection (higher wins). Pure so the
/// policy is unit-testable without hardware.
pub(crate) fn device_score(device_type: i32) -> i32 {
    match device_type {
        VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU => 300,
        VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU => 200,
        VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU => 50,
        VK_PHYSICAL_DEVICE_TYPE_CPU => 10,
        _ => 100,
    }
}

/// Owns the loader, instance, logical device and queue.
/// Destroyed explicitly (idle -> device -> instance) from
/// `Drop`, so partially-built contexts still clean up.
pub(crate) struct VulkanContext {
    pub(crate) lib: VulkanLib,
    pub(crate) instance: VkInstance,
    pub(crate) physical: VkPhysicalDevice,
    pub(crate) device: VkDevice,
    pub(crate) queue: VkQueue,
    pub(crate) info: DeviceInfo,
    pub(crate) memory_props: VkPhysicalDeviceMemoryProperties,
    /// Debug messenger handle (0 when validation is off or
    /// the extension is unavailable).
    pub(crate) debug_messenger: VkDebugUtilsMessengerEXT,
    /// VK_KHR_surface + xlib surface were available/enabled.
    pub(crate) surface_supported: bool,
    /// VK_KHR_swapchain was available/enabled on the device.
    pub(crate) swapchain_supported: bool,
    /// Device-wide pipeline cache shared by every graphics/compute
    /// pipeline created through this context. Drivers reuse
    /// compiled SPIR-V/ISA state from it across format and target
    /// recreation; VK_NULL_HANDLE when creation is unavailable.
    pub(crate) pipeline_cache: VkPipelineCache,
}

/// Reads physical-device properties through a generously
/// sized opaque buffer (the spec-fixed struct is < 512 bytes;
/// 1024 leaves margin without modeling the full limits
/// struct). Field offsets follow `vulkan_core.h`.
#[allow(clippy::type_complexity)] // internal property bundle; a struct would churn callers
fn read_properties(
    get_props: PFN_vkGetPhysicalDeviceProperties,
    physical: VkPhysicalDevice,
) -> (
    u32,
    u32,
    i32,
    String,
    u32,
    u32,
    f32,
    [u32; 3],
    u32,
    [u32; 3],
    bool,
) {
    let mut buffer = vec![0u8; 1024];
    // SAFETY: buffer is sized well above the spec-fixed
    // VkPhysicalDeviceProperties; only offsets < 512 read.
    unsafe {
        get_props(physical, buffer.as_mut_ptr().cast::<c_void>());
    }
    let read_u32 = |offset: usize| -> u32 {
        u32::from_ne_bytes(buffer[offset..offset + 4].try_into().unwrap())
    };
    let api_version = read_u32(0);
    let vendor_id = read_u32(8);
    let device_type = read_u32(16) as i32;
    let name_bytes = &buffer[20..276];
    let name_end = name_bytes
        .iter()
        .position(|b| *b == 0)
        .unwrap_or(name_bytes.len());
    let name = String::from_utf8_lossy(&name_bytes[..name_end]).into_owned();
    // limits starts at 296: name(256)+uuid(16) end at 292,
    // padded to the struct's 8-byte alignment.
    let max_image_dimension_2d = read_u32(296 + 4);
    let max_push_constants_size = read_u32(296 + 32);
    // Compute limits at VkPhysicalDeviceLimits offsets
    // 220..248 (offsetof-verified against vulkan_core.h:
    // maxComputeWorkGroupCount[3] @220, invocations @232,
    // maxComputeWorkGroupSize[3] @236).
    let compute_count = [
        read_u32(296 + 220),
        read_u32(296 + 224),
        read_u32(296 + 228),
    ];
    let compute_invocations = read_u32(296 + 232);
    let compute_size = [
        read_u32(296 + 236),
        read_u32(296 + 240),
        read_u32(296 + 244),
    ];
    // framebuffer{Color,Depth,Stencil}SampleCounts at limits
    // offsets 376, 380 and 384 (offsetof-verified).
    let samples = read_u32(296 + 376) & read_u32(296 + 380) & read_u32(296 + 384);
    // timestampPeriod at limits+424 (offsetof-verified;
    // limits starts at 296 inside the properties struct).
    let timestamp_period = f32::from_le_bytes(buffer[720..724].try_into().unwrap_or([0; 4]));
    (
        api_version,
        vendor_id,
        device_type,
        name,
        max_image_dimension_2d,
        max_push_constants_size,
        timestamp_period,
        compute_count,
        compute_invocations,
        compute_size,
        samples & VK_SAMPLE_COUNT_4_BIT != 0,
    )
}

/// Serializes context creation: the loader is opened and
/// instance-level entry points are resolved through a null
/// instance here, which crashed intermittently inside
/// `vkEnumerateInstanceExtensionProperties` when several
/// frames were created concurrently (parallel tests).
/// Creation is a rare, one-time-per-backend path, so the
/// serialization cost is irrelevant.
static CONTEXT_CREATION_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl VulkanContext {
    pub(crate) fn create() -> GpuResult<Self> {
        let _creation_guard = CONTEXT_CREATION_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // SAFETY: every call below passes loader-valid handles
        // and spec-sized buffers; VkResults are checked before
        // any handle is used. Partial failures destroy what
        // was already created (see the `instance` guard).
        unsafe {
            let mut lib = VulkanLib::load()?;

            let mut loader_version = 0u32;
            if let Some(enumerate_version) = lib.enumerate_instance_version {
                let _ = enumerate_version(&mut loader_version);
            }

            // Validation layer only when explicitly requested
            // (KAIRUX_VULKAN_VALIDATE=1) and present.
            let want_validation = std::env::var_os("KAIRUX_VULKAN_VALIDATE")
                .map(|v| v == "1")
                .unwrap_or(false);
            let mut layer_names: Vec<CString> = Vec::new();
            let mut validation_enabled = false;
            if want_validation {
                // Pre-instance enumeration is commonly (not
                // spec-guaranteed) resolvable via a null
                // instance; if not, validation stays off.
                let enumerate_layers: Option<PFN_vkEnumerateInstanceLayerProperties> = {
                    let c_name = CString::new("vkEnumerateInstanceLayerProperties").unwrap();
                    let pointer = (lib.get_instance_proc_addr)(VK_NULL_HANDLE, c_name.as_ptr());
                    if pointer.is_null() {
                        None
                    } else {
                        Some(std::mem::transmute_copy(&pointer))
                    }
                };
                let mut count = 0u32;
                let layers_result = match enumerate_layers {
                    Some(enumerate) => enumerate(&mut count, ptr::null_mut()),
                    None => -1,
                };
                if std::env::var_os("KAIRUX_VULKAN_DEBUG").is_some() {
                    eprintln!(
                        "[vulkan] validation requested={want_validation} layers_result={layers_result} count={count}"
                    );
                }
                if layers_result == VK_SUCCESS && count > 0 {
                    let mut layers = vec![VkLayerProperties::default(); count as usize];
                    let listed =
                        enumerate_layers.expect("resolved above")(&mut count, layers.as_mut_ptr());
                    if listed == VK_SUCCESS {
                        let target = b"VK_LAYER_KHRONOS_validation\0";
                        let present = layers.iter().any(|layer| {
                            layer.layer_name[..target.len()]
                                .iter()
                                .zip(target.iter())
                                .all(|(a, b)| *a as u8 == *b)
                        });
                        if present {
                            layer_names.push(CString::new("VK_LAYER_KHRONOS_validation").unwrap());
                            validation_enabled = true;
                        }
                    }
                }
            }
            let layer_ptrs: Vec<*const std::os::raw::c_char> =
                layer_names.iter().map(|n| n.as_ptr()).collect();

            // Surface extensions (WSI) when the loader offers
            // them; absent ones simply leave native
            // presentation unavailable (offscreen still works).
            let mut ext_names: Vec<CString> = Vec::new();
            let mut surface_supported = false;
            {
                let c_name = CString::new("vkEnumerateInstanceExtensionProperties").unwrap();
                let pointer = (lib.get_instance_proc_addr)(VK_NULL_HANDLE, c_name.as_ptr());
                if !pointer.is_null() {
                    let enumerate: super::loader::PFN_vkEnumerateInstanceExtensionProperties =
                        std::mem::transmute_copy(&pointer);
                    let mut count = 0u32;
                    if enumerate(ptr::null(), &mut count, ptr::null_mut()) == VK_SUCCESS
                        && count > 0
                    {
                        let mut props = vec![VkExtensionProperties::default(); count as usize];
                        if enumerate(ptr::null(), &mut count, props.as_mut_ptr()) == VK_SUCCESS {
                            let has = |target: &[u8]| {
                                props.iter().any(|prop| {
                                    prop.extension_name[..target.len()]
                                        .iter()
                                        .zip(target.iter())
                                        .all(|(a, b)| *a as u8 == *b)
                                })
                            };
                            let has_surface = has(b"VK_KHR_surface\0");
                            // Platform surface extensions for
                            // this target. A Linux process
                            // presents through either one,
                            // depending on the session.
                            #[cfg(target_os = "linux")]
                            let platform_exts = [
                                (&b"VK_KHR_xlib_surface\0"[..], "VK_KHR_xlib_surface"),
                                (b"VK_KHR_wayland_surface\0", "VK_KHR_wayland_surface"),
                            ];
                            #[cfg(target_os = "android")]
                            let platform_exts =
                                [(&b"VK_KHR_android_surface\0"[..], "VK_KHR_android_surface")];
                            #[cfg(not(any(target_os = "linux", target_os = "android")))]
                            let platform_exts: [(&[u8], &str); 0] = [];
                            if want_validation && has(b"VK_EXT_debug_utils\0") {
                                ext_names.push(CString::new("VK_EXT_debug_utils").unwrap());
                            }
                            if has_surface {
                                ext_names.push(CString::new("VK_KHR_surface").unwrap());
                                for (_, platform) in
                                    platform_exts.iter().filter(|(name, _)| has(name))
                                {
                                    ext_names.push(CString::new(*platform).unwrap());
                                    surface_supported = true;
                                }
                            }
                        }
                    }
                }
            }
            let ext_ptrs: Vec<*const std::os::raw::c_char> =
                ext_names.iter().map(|n| n.as_ptr()).collect();

            let app_name = CString::new("Kairux").unwrap();
            let engine_name = CString::new("Kairux").unwrap();
            let app_info = VkApplicationInfo {
                s_type: VK_STRUCTURE_TYPE_APPLICATION_INFO,
                p_next: ptr::null(),
                p_application_name: app_name.as_ptr(),
                application_version: 0,
                p_engine_name: engine_name.as_ptr(),
                engine_version: 0,
                api_version: 1 << 22, // Vulkan 1.0
            };
            let create_info = VkInstanceCreateInfo {
                s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                p_application_info: &app_info,
                enabled_layer_count: layer_ptrs.len() as u32,
                pp_enabled_layer_names: layer_ptrs.as_ptr(),
                enabled_extension_count: ext_ptrs.len() as u32,
                pp_enabled_extension_names: ext_ptrs.as_ptr(),
            };
            let mut instance: VkInstance = VK_NULL_HANDLE;
            check(
                (lib.create_instance)(&create_info, ptr::null(), &mut instance),
                "vkCreateInstance",
            )?;
            // From here on, failures must destroy the instance.
            if let Err(error) = lib.load_instance_fns(instance) {
                if let Some(destroy) = lib.destroy_instance {
                    destroy(instance, ptr::null());
                }
                return Err(error);
            }
            let destroy_instance = lib.destroy_instance;
            // Structured validation capture (05E.0). Failure
            // here leaves the layer's default output in
            // place; it is reported in debug mode, not hidden.
            let mut debug_messenger: VkDebugUtilsMessengerEXT = 0;
            if validation_enabled && let Some(create_messenger) = lib.create_debug_messenger {
                let messenger_info = VkDebugUtilsMessengerCreateInfoEXT {
                    s_type: VK_STRUCTURE_TYPE_DEBUG_UTILS_MESSENGER_CREATE_INFO_EXT,
                    p_next: ptr::null(),
                    flags: 0,
                    // INFO is excluded: the loader emits
                    // generic INFO chatter on every call and
                    // it drowns real diagnostics.
                    message_severity: VK_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT
                        | VK_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT,
                    message_type: VK_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT
                        | VK_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT
                        | VK_DEBUG_UTILS_MESSAGE_TYPE_PERFORMANCE_BIT_EXT,
                    pfn_user_callback: validation_callback,
                    p_user_data: ptr::null_mut(),
                };
                match create_messenger(instance, &messenger_info, ptr::null(), &mut debug_messenger)
                {
                    VK_SUCCESS => {
                        if std::env::var_os("KAIRUX_VULKAN_DEBUG").is_some() {
                            eprintln!("[vulkan] debug messenger created");
                        }
                    }
                    result => {
                        debug_messenger = 0;
                        if std::env::var_os("KAIRUX_VULKAN_DEBUG").is_some() {
                            eprintln!("[vulkan] vkCreateDebugUtilsMessengerEXT failed: {result}");
                        }
                    }
                }
            }
            let destroy_messenger_fn = lib.destroy_debug_messenger;
            let chosen = Self::choose_and_create(lib, instance, debug_messenger, surface_supported);
            match chosen {
                Ok(context) => Ok(context),
                Err(error) => {
                    if debug_messenger != 0
                        && let Some(destroy_messenger) = destroy_messenger_fn
                    {
                        destroy_messenger(instance, debug_messenger, ptr::null());
                    }
                    if let Some(destroy) = destroy_instance {
                        destroy(instance, ptr::null());
                    }
                    Err(error)
                }
            }
        }
    }

    // SAFETY: called only from create()'s unsafe block with
    // a live instance; handles/buffers validated there and
    // every Vulkan call's result checked before use.
    unsafe fn choose_and_create(
        mut lib: VulkanLib,
        instance: VkInstance,
        debug_messenger: VkDebugUtilsMessengerEXT,
        surface_supported: bool,
    ) -> GpuResult<VulkanContext> {
        let enumerate_devices = lib.dev(
            &lib.enumerate_physical_devices,
            "vkEnumeratePhysicalDevices",
        )?;
        let get_props = lib.dev(
            &lib.get_physical_device_properties,
            "vkGetPhysicalDeviceProperties",
        )?;
        let get_queue_families = lib.dev(
            &lib.get_physical_device_queue_family_properties,
            "vkGetPhysicalDeviceQueueFamilyProperties",
        )?;
        let get_format_props = lib.dev(
            &lib.get_physical_device_format_properties,
            "vkGetPhysicalDeviceFormatProperties",
        )?;
        let get_memory_props = lib.dev(
            &lib.get_physical_device_memory_properties,
            "vkGetPhysicalDeviceMemoryProperties",
        )?;
        let create_device_fn = lib.dev(&lib.create_device, "vkCreateDevice")?;
        let mut count = 0u32;
        check(
            enumerate_devices(instance, &mut count, ptr::null_mut()),
            "vkEnumeratePhysicalDevices(count)",
        )?;
        if count == 0 {
            return Err(GpuError::NoSuitableDevice);
        }
        let mut devices = vec![VK_NULL_HANDLE; count as usize];
        check(
            enumerate_devices(instance, &mut count, devices.as_mut_ptr()),
            "vkEnumeratePhysicalDevices(list)",
        )?;

        let mut best: Option<(i32, VkPhysicalDevice, DeviceInfo)> = None;
        for &physical in &devices {
            if physical.is_null() {
                continue;
            }
            let (
                api_version,
                vendor_id,
                device_type,
                name,
                max_dim_2d,
                max_push,
                timestamp_period,
                compute_count,
                compute_invocations,
                compute_size,
                msaa_4x,
            ) = read_properties(get_props, physical);
            if std::env::var_os("KAIRUX_VULKAN_DEBUG").is_some() {
                eprintln!(
                    "[vulkan] candidate {name:?} type={device_type} api={api_version:#x} vendor={vendor_id:#x} maxdim2d={max_dim_2d} push={max_push} compute_count={compute_count:?} compute_invocations={compute_invocations} compute_size={compute_size:?}"
                );
            }

            // Graphics queue family?
            let mut queue_count = 0u32;
            get_queue_families(physical, &mut queue_count, ptr::null_mut());
            if queue_count == 0 {
                continue;
            }
            let mut families = vec![VkQueueFamilyProperties::default(); queue_count as usize];
            get_queue_families(physical, &mut queue_count, families.as_mut_ptr());
            let Some(queue_family) = families.iter().position(|family| {
                family.queue_count > 0 && family.queue_flags & VK_QUEUE_GRAPHICS_BIT != 0
            }) else {
                if std::env::var_os("KAIRUX_VULKAN_DEBUG").is_some() {
                    eprintln!("[vulkan] {name:?}: no graphics queue (families={queue_count})");
                }
                continue;
            };
            // Color attachment format support?
            let mut format_props = VkFormatProperties::default();
            get_format_props(physical, VK_FORMAT_R8G8B8A8_UNORM, &mut format_props);
            if format_props.optimal_tiling_features & VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BIT == 0 {
                if std::env::var_os("KAIRUX_VULKAN_DEBUG").is_some() {
                    eprintln!(
                        "[vulkan] {name:?}: no color attachment buffer={:#x} linear={:#x} optimal={:#x}",
                        format_props.buffer_features,
                        format_props.linear_tiling_features,
                        format_props.optimal_tiling_features
                    );
                }
                continue;
            }
            // Depth/stencil format: probe candidates for
            // real attachment support instead of assuming
            // D24S8 everywhere.
            let mut depth_stencil_format = 0u32;
            for candidate in [
                VK_FORMAT_D24_UNORM_S8_UINT,
                VK_FORMAT_D32_SFLOAT_S8_UINT,
                VK_FORMAT_D16_UNORM_S8_UINT,
            ] {
                let mut ds_props = VkFormatProperties::default();
                get_format_props(physical, candidate, &mut ds_props);
                if ds_props.optimal_tiling_features & VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT
                    != 0
                {
                    depth_stencil_format = candidate;
                    break;
                }
            }
            if depth_stencil_format == 0 {
                if std::env::var_os("KAIRUX_VULKAN_DEBUG").is_some() {
                    eprintln!("[vulkan] {name:?}: no depth/stencil format supported");
                }
                continue;
            }
            let score = device_score(device_type);
            let info = DeviceInfo {
                name,
                device_type,
                api_version,
                queue_family: queue_family as u32,
                max_image_dimension_2d: max_dim_2d,
                depth_stencil_format,
                msaa_4x,
                max_compute_workgroup_count: compute_count,
                max_compute_workgroup_invocations: compute_invocations,
                compute_supported: families[queue_family].queue_flags & VK_QUEUE_COMPUTE_BIT != 0,
                timestamp_period,
            };
            if best
                .as_ref()
                .is_none_or(|(best_score, _, _)| score > *best_score)
            {
                best = Some((score, physical, info));
            }
        }
        let (_, physical, info) = best.ok_or(GpuError::NoSuitableDevice)?;

        // VK_KHR_swapchain when the device offers it.
        let mut device_ext_names: Vec<CString> = Vec::new();
        let mut swapchain_supported = false;
        if let Ok(enumerate_exts) = lib.dev(
            &lib.enumerate_device_extension_properties,
            "vkEnumerateDeviceExtensionProperties",
        ) {
            let mut count = 0u32;
            if enumerate_exts(physical, ptr::null(), &mut count, ptr::null_mut()) == VK_SUCCESS
                && count > 0
            {
                let mut props = vec![VkExtensionProperties::default(); count as usize];
                if enumerate_exts(physical, ptr::null(), &mut count, props.as_mut_ptr())
                    == VK_SUCCESS
                {
                    let target = b"VK_KHR_swapchain\0";
                    let present = props.iter().any(|prop| {
                        prop.extension_name[..target.len()]
                            .iter()
                            .zip(target.iter())
                            .all(|(a, b)| *a as u8 == *b)
                    });
                    if present {
                        device_ext_names.push(CString::new("VK_KHR_swapchain").unwrap());
                        swapchain_supported = true;
                    }
                }
            }
        }
        let device_ext_ptrs: Vec<*const std::os::raw::c_char> =
            device_ext_names.iter().map(|n| n.as_ptr()).collect();

        let priority = 1.0f32;
        let queue_info = VkDeviceQueueCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            queue_family_index: info.queue_family,
            queue_count: 1,
            p_queue_priorities: &priority,
        };
        let device_info = VkDeviceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            queue_create_info_count: 1,
            p_queue_create_infos: &queue_info,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: device_ext_ptrs.len() as u32,
            pp_enabled_extension_names: device_ext_ptrs.as_ptr(),
            p_enabled_features: ptr::null(),
        };
        let mut device: VkDevice = VK_NULL_HANDLE;
        check(
            create_device_fn(physical, &device_info, ptr::null(), &mut device),
            "vkCreateDevice",
        )?;
        let loaded = lib.load_device(device);
        if let Err(error) = loaded {
            if let Some(destroy) = lib.destroy_device {
                destroy(device, ptr::null());
            }
            // Restore not needed: creation fails wholesale.
            return Err(error);
        }
        let mut queue: VkQueue = VK_NULL_HANDLE;
        let Some(get_queue) = lib.get_device_queue else {
            if let Some(destroy) = lib.destroy_device {
                destroy(device, ptr::null());
            }
            return Err(GpuError::SymbolMissing("vkGetDeviceQueue"));
        };
        get_queue(device, info.queue_family, 0, &mut queue);
        let mut memory_props = VkPhysicalDeviceMemoryProperties::default();
        get_memory_props(physical, &mut memory_props);
        let mut pipeline_cache: VkPipelineCache = VK_NULL_HANDLE;
        if let Some(create_cache) = lib.create_pipeline_cache {
            let cache_info = VkPipelineCacheCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                initial_data_size: 0,
                p_initial_data: ptr::null(),
            };
            let created = create_cache(device, &cache_info, ptr::null(), &mut pipeline_cache);
            if created != VK_SUCCESS {
                pipeline_cache = VK_NULL_HANDLE;
            }
        }
        Ok(VulkanContext {
            lib,
            instance,
            physical,
            device,
            queue,
            info,
            memory_props,
            debug_messenger,
            surface_supported,
            swapchain_supported,
            pipeline_cache,
        })
    }

    /// Idle + destroy device + instance. Called from Drop;
    /// safe to call exactly once (handles are nulled after).
    pub(crate) fn destroy(&mut self) {
        // SAFETY: handles are the ones this context created
        // and are nulled after first destroy.
        unsafe {
            if !self.device.is_null() {
                if let Some(wait_idle) = self.lib.device_wait_idle {
                    let _ = wait_idle(self.device);
                }
                if !self.pipeline_cache.is_null() {
                    if let Some(destroy) = self.lib.destroy_pipeline_cache {
                        destroy(self.device, self.pipeline_cache, ptr::null());
                    }
                    self.pipeline_cache = VK_NULL_HANDLE;
                }
                if let Some(destroy) = self.lib.destroy_device {
                    destroy(self.device, ptr::null());
                }
                self.device = VK_NULL_HANDLE;
            }
            if self.debug_messenger != 0 {
                if let Some(destroy_messenger) = self.lib.destroy_debug_messenger {
                    destroy_messenger(self.instance, self.debug_messenger, ptr::null());
                }
                self.debug_messenger = 0;
            }
            if !self.instance.is_null() {
                if let Some(destroy) = self.lib.destroy_instance {
                    destroy(self.instance, ptr::null());
                }
                self.instance = VK_NULL_HANDLE;
            }
        }
    }
}

impl Drop for VulkanContext {
    fn drop(&mut self) {
        self.destroy();
        // Strict runs fail the test that caused the error; a
        // printed line in a passing test goes unnoticed.
        #[cfg(debug_assertions)]
        if VALIDATION_ERRORS.take() > 0
            && !std::thread::panicking()
            && std::env::var("KAIRUX_STRICT_GPU").is_ok_and(|v| v != "0")
        {
            panic!("the Vulkan validation layer reported errors (printed above)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_scoring_prefers_hardware_over_software() {
        assert!(
            device_score(VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU)
                > device_score(VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU)
        );
        assert!(
            device_score(VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU)
                > device_score(VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU)
        );
        assert!(
            device_score(VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU)
                > device_score(VK_PHYSICAL_DEVICE_TYPE_CPU)
        );
    }
}
