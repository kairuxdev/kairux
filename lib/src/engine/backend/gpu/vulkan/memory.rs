//! GPU memory allocation helpers (05A strategy).
//!
//! Simple and explicit: one allocation per resource (no
//! sub-allocator yet), device-local memory for the color
//! image, host-visible + host-coherent memory for vertex,
//! index and readback buffers (legal for direct CPU access
//! on the platforms Vulkan targets; a staging-buffer split
//! is a later optimization, documented in the report).
//! Every resource is RAII: dropping the wrapper destroys the
//! Vulkan object and frees its memory exactly once, which
//! keeps partial-initialization cleanup trivially correct.

use std::ptr;

use super::ffi::*;
use super::instance::VulkanContext;
use super::loader::{GpuError, GpuResult, check};

/// Finds a memory type whose bits intersect `type_bits` and
/// whose property flags cover `required`.
pub(crate) fn find_memory_type(
    props: &VkPhysicalDeviceMemoryProperties,
    type_bits: u32,
    required: VkFlags,
) -> Option<u32> {
    (0..props.memory_type_count.min(32)).find(|&index| {
        type_bits & (1u32 << index) != 0
            && props.memory_types[index as usize].property_flags & required == required
    })
}

/// A Vulkan buffer plus its bound memory. Destroyed on drop.
pub(crate) struct GpuBuffer {
    device: VkDevice,
    // Copied-out entry points so Drop needs no context borrow.
    destroy: Option<super::loader::PFN_vkDestroyBuffer>,
    free_memory: Option<super::loader::PFN_vkFreeMemory>,
    unmap: Option<super::loader::PFN_vkUnmapMemory>,
    pub(crate) buffer: VkBuffer,
    pub(crate) memory: VkDeviceMemory,
    /// Requested buffer size (what callers asked for).
    pub(crate) size: VkDeviceSize,
    /// `VkMemoryRequirements.size` from creation time:
    /// the actual allocation granularity (>= size). Kept
    /// distinct so diagnostics never conflate requested
    /// bytes with allocated requirements (KGA.2 §15).
    pub(crate) requirements_size: VkDeviceSize,
    mapped: *mut std::os::raw::c_void,
}

impl GpuBuffer {
    pub(crate) fn create(
        ctx: &VulkanContext,
        size: VkDeviceSize,
        usage: VkFlags,
        memory_flags: VkFlags,
    ) -> GpuResult<Self> {
        // SAFETY: info structs are fully initialized stack
        // values; results checked; on failure whatever was
        // created is destroyed before returning.
        unsafe {
            let lib = &ctx.lib;
            let create_buffer = lib.dev(&lib.create_buffer, "vkCreateBuffer")?;
            let create_info = VkBufferCreateInfo {
                s_type: VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                size,
                usage,
                sharing_mode: 0, // EXCLUSIVE
                queue_family_index_count: 0,
                p_queue_family_indices: ptr::null(),
            };
            let mut buffer: VkBuffer = VK_NULL_HANDLE;
            check(
                create_buffer(ctx.device, &create_info, ptr::null(), &mut buffer),
                "vkCreateBuffer",
            )?;
            let mut requirements = VkMemoryRequirements::default();
            lib.dev(
                &lib.get_buffer_memory_requirements,
                "vkGetBufferMemoryRequirements",
            )?(ctx.device, buffer, &mut requirements);
            let Some(memory_type) = find_memory_type(
                &ctx.memory_props,
                requirements.memory_type_bits,
                memory_flags,
            ) else {
                if let Some(destroy) = lib.destroy_buffer {
                    destroy(ctx.device, buffer, ptr::null());
                }
                return Err(GpuError::Unsupported(format!(
                    "no memory type for buffer usage {usage:#x}"
                )));
            };
            let alloc_info = VkMemoryAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                p_next: ptr::null(),
                allocation_size: requirements.size,
                memory_type_index: memory_type,
            };
            let mut memory: VkDeviceMemory = VK_NULL_HANDLE;
            let allocate = lib.dev(&lib.allocate_memory, "vkAllocateMemory")?;
            if let Err(error) = check(
                allocate(ctx.device, &alloc_info, ptr::null(), &mut memory),
                "vkAllocateMemory",
            ) {
                if let Some(destroy) = lib.destroy_buffer {
                    destroy(ctx.device, buffer, ptr::null());
                }
                return Err(error);
            }
            let bind = lib.dev(&lib.bind_buffer_memory, "vkBindBufferMemory")?;
            let result = bind(ctx.device, buffer, memory, 0);
            if result != VK_SUCCESS {
                if let Some(destroy) = lib.destroy_buffer {
                    destroy(ctx.device, buffer, ptr::null());
                }
                if let Some(free) = lib.free_memory {
                    free(ctx.device, memory, 0);
                }
                return Err(GpuError::Vk(result, "vkBindBufferMemory"));
            }
            Ok(Self {
                device: ctx.device,
                destroy: lib.destroy_buffer,
                free_memory: lib.free_memory,
                unmap: lib.unmap_memory,
                buffer,
                memory,
                size,
                requirements_size: requirements.size,
                mapped: ptr::null_mut(),
            })
        }
    }

    /// Maps the whole allocation host-visible (idempotent
    /// while mapped). Caller guarantees host-visible memory.
    pub(crate) fn map(&mut self, ctx: &VulkanContext) -> GpuResult<*mut u8> {
        if !self.mapped.is_null() {
            return Ok(self.mapped.cast::<u8>());
        }
        // SAFETY: memory is bound and host-visible by
        // construction flags at creation sites that map.
        unsafe {
            let map_memory = ctx.lib.dev(&ctx.lib.map_memory, "vkMapMemory")?;
            let mut pointer: *mut std::os::raw::c_void = ptr::null_mut();
            check(
                map_memory(ctx.device, self.memory, 0, self.size, 0, &mut pointer),
                "vkMapMemory",
            )?;
            self.mapped = pointer;
            Ok(pointer.cast::<u8>())
        }
    }

    pub(crate) fn unmap(&mut self, ctx: &VulkanContext) {
        if !self.mapped.is_null() {
            // SAFETY: paired with a successful map above.
            unsafe {
                if let Some(unmap) = self.unmap {
                    unmap(ctx.device, self.memory);
                }
            }
            let _ = ctx;
            self.mapped = ptr::null_mut();
        }
    }
}

impl Drop for GpuBuffer {
    fn drop(&mut self) {
        // Mapped memory is unmapped first (SEC-06/H-10):
        // freeing host memory while still mapped is invalid
        // even though current callers unmap eagerly.
        if !self.mapped.is_null() {
            // SAFETY: paired with a successful map; the
            // unmap entry point was copied out at creation.
            unsafe {
                if let Some(unmap) = self.unmap {
                    unmap(self.device, self.memory);
                }
            }
            self.mapped = ptr::null_mut();
        }
        // SAFETY: backend idles the device before dropping
        // resources (see VulkanContext::destroy ordering:
        // GpuBackend waits idle in its Drop before fields
        // drop), so no submission can reference these.
        unsafe {
            if !self.buffer.is_null() {
                if let Some(destroy) = self.destroy {
                    destroy(self.device, self.buffer, ptr::null());
                }
                self.buffer = VK_NULL_HANDLE;
            }
            if !self.memory.is_null() {
                if let Some(free) = self.free_memory {
                    free(self.device, self.memory, 0);
                }
                self.memory = VK_NULL_HANDLE;
            }
        }
    }
}

/// Color render-target image with its view and memory.
pub(crate) struct GpuImage {
    device: VkDevice,
    env: Option<EnvFns>,
    pub(crate) image: VkImage,
    pub(crate) view: VkImageView,
    pub(crate) memory: VkDeviceMemory,
    pub(crate) bytes: usize,
}

#[derive(Clone, Copy)]
struct EnvFns {
    destroy_image: Option<super::loader::PFN_vkDestroyImage>,
    destroy_view: Option<super::loader::PFN_vkDestroyImageView>,
    free_memory: Option<super::loader::PFN_vkFreeMemory>,
}

impl GpuImage {
    /// Creates an `R8G8B8A8_UNORM` optimal-tiling image for
    /// color attachment + transfer-source readback.
    pub(crate) fn create_color_target(
        ctx: &VulkanContext,
        width: u32,
        height: u32,
    ) -> GpuResult<Self> {
        Self::create_with_usage(
            ctx,
            width,
            height,
            VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT
                | VK_IMAGE_USAGE_TRANSFER_SRC_BIT
                | VK_IMAGE_USAGE_SAMPLED_BIT
                | VK_IMAGE_USAGE_INPUT_ATTACHMENT_BIT,
            VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
            VK_FORMAT_R8G8B8A8_UNORM,
            VK_IMAGE_ASPECT_COLOR_BIT,
            VK_SAMPLE_COUNT_1_BIT,
            1,
        )
    }

    /// Depth/stencil target shared by all framebuffers of a
    /// given size (transformed-clip stencil lives here).
    pub(crate) fn create_depth_target(
        ctx: &VulkanContext,
        width: u32,
        height: u32,
    ) -> GpuResult<Self> {
        Self::create_with_usage(
            ctx,
            width,
            height,
            VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT,
            VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
            ctx.info.depth_stencil_format,
            VK_IMAGE_ASPECT_DEPTH_BIT | VK_IMAGE_ASPECT_STENCIL_BIT,
            VK_SAMPLE_COUNT_1_BIT,
            1,
        )
    }

    /// Attachment of the 3D views that only their render pass
    /// uses. Tile-based GPUs can keep it out of memory.
    pub(crate) fn create_transient_attachment(
        ctx: &VulkanContext,
        width: u32,
        height: u32,
        usage: VkFlags,
        format: u32,
        aspect: VkFlags,
        samples: u32,
    ) -> GpuResult<Self> {
        let create = |memory_flags| {
            Self::create_with_usage(
                ctx,
                width,
                height,
                usage | VK_IMAGE_USAGE_TRANSIENT_ATTACHMENT_BIT,
                memory_flags,
                format,
                aspect,
                samples,
                1,
            )
        };
        let lazy = VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT | VK_MEMORY_PROPERTY_LAZILY_ALLOCATED_BIT;
        match create(lazy) {
            Err(GpuError::Unsupported(_)) => create(VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT),
            result => result,
        }
    }

    /// Depth that shaders read, `side` texels wide and tall.
    pub(crate) fn create_shadow_map(
        ctx: &VulkanContext,
        side: u32,
        format: u32,
    ) -> GpuResult<Self> {
        Self::create_with_usage(
            ctx,
            side,
            side,
            VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
            VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
            format,
            VK_IMAGE_ASPECT_DEPTH_BIT,
            VK_SAMPLE_COUNT_1_BIT,
            1,
        )
    }

    /// Color scratch copy of the current target: holds a
    /// snapshot of the destination while a text segment
    /// blends glyphs into the target (an input attachment
    /// must not alias the color attachment written by the
    /// same subpass).
    pub(crate) fn create_color_scratch(
        ctx: &VulkanContext,
        width: u32,
        height: u32,
        format: u32,
    ) -> GpuResult<Self> {
        Self::create_with_usage(
            ctx,
            width,
            height,
            VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT
                | VK_IMAGE_USAGE_TRANSFER_SRC_BIT
                | VK_IMAGE_USAGE_TRANSFER_DST_BIT
                | VK_IMAGE_USAGE_SAMPLED_BIT
                | VK_IMAGE_USAGE_INPUT_ATTACHMENT_BIT,
            VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
            format,
            VK_IMAGE_ASPECT_COLOR_BIT,
            VK_SAMPLE_COUNT_1_BIT,
            1,
        )
    }

    /// R8 coverage page for the glyph atlas.
    pub(crate) fn create_atlas_page(
        ctx: &VulkanContext,
        width: u32,
        height: u32,
    ) -> GpuResult<Self> {
        Self::create_with_usage(
            ctx,
            width,
            height,
            VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
            VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
            VK_FORMAT_R8_UNORM,
            VK_IMAGE_ASPECT_COLOR_BIT,
            VK_SAMPLE_COUNT_1_BIT,
            1,
        )
    }

    /// Sampled texture image (upload target for DrawImage).
    pub(crate) fn create_texture(ctx: &VulkanContext, width: u32, height: u32) -> GpuResult<Self> {
        Self::create_with_usage(
            ctx,
            width,
            height,
            VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
            VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
            VK_FORMAT_R8G8B8A8_UNORM,
            VK_IMAGE_ASPECT_COLOR_BIT,
            VK_SAMPLE_COUNT_1_BIT,
            1,
        )
    }

    /// Sampled image with room for `levels` sizes, which are
    /// copied from one another.
    pub(crate) fn create_mipmapped_texture(
        ctx: &VulkanContext,
        width: u32,
        height: u32,
        format: u32,
        levels: u32,
    ) -> GpuResult<Self> {
        Self::create_with_usage(
            ctx,
            width,
            height,
            VK_IMAGE_USAGE_TRANSFER_SRC_BIT
                | VK_IMAGE_USAGE_TRANSFER_DST_BIT
                | VK_IMAGE_USAGE_SAMPLED_BIT,
            VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
            format,
            VK_IMAGE_ASPECT_COLOR_BIT,
            VK_SAMPLE_COUNT_1_BIT,
            levels,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn create_with_usage(
        ctx: &VulkanContext,
        width: u32,
        height: u32,
        usage: VkFlags,
        memory_flags: VkFlags,
        format: u32,
        aspect_mask: VkFlags,
        samples: u32,
        mip_levels: u32,
    ) -> GpuResult<Self> {
        // SAFETY: as GpuBuffer::create; partial failures
        // destroy in reverse order.
        unsafe {
            let lib = &ctx.lib;
            let create_image = lib.dev(&lib.create_image, "vkCreateImage")?;
            let create_info = VkImageCreateInfo {
                s_type: VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                image_type: VK_IMAGE_TYPE_2D,
                format,
                extent: VkExtent3D {
                    width,
                    height,
                    depth: 1,
                },
                mip_levels,
                array_layers: 1,
                samples,
                tiling: VK_IMAGE_TILING_OPTIMAL,
                usage,
                sharing_mode: 0,
                queue_family_index_count: 0,
                p_queue_family_indices: ptr::null(),
                initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
            };
            let mut image: VkImage = VK_NULL_HANDLE;
            check(
                create_image(ctx.device, &create_info, ptr::null(), &mut image),
                "vkCreateImage",
            )?;
            let destroy_image = lib.destroy_image;
            let mut requirements = VkMemoryRequirements::default();
            lib.dev(
                &lib.get_image_memory_requirements,
                "vkGetImageMemoryRequirements",
            )?(ctx.device, image, &mut requirements);
            let Some(memory_type) = find_memory_type(
                &ctx.memory_props,
                requirements.memory_type_bits,
                memory_flags,
            ) else {
                if let Some(destroy) = destroy_image {
                    destroy(ctx.device, image, ptr::null());
                }
                return Err(GpuError::Unsupported(
                    "no device-local memory for color target".into(),
                ));
            };
            let alloc_info = VkMemoryAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                p_next: ptr::null(),
                allocation_size: requirements.size,
                memory_type_index: memory_type,
            };
            let mut memory: VkDeviceMemory = VK_NULL_HANDLE;
            let allocate = lib.dev(&lib.allocate_memory, "vkAllocateMemory")?;
            let allocated = allocate(ctx.device, &alloc_info, ptr::null(), &mut memory);
            if allocated != VK_SUCCESS {
                if let Some(destroy) = destroy_image {
                    destroy(ctx.device, image, ptr::null());
                }
                return Err(GpuError::Vk(allocated, "vkAllocateMemory(image)"));
            }
            let bind = lib.dev(&lib.bind_image_memory, "vkBindImageMemory")?;
            let bound = bind(ctx.device, image, memory, 0);
            if bound != VK_SUCCESS {
                if let Some(destroy) = destroy_image {
                    destroy(ctx.device, image, ptr::null());
                }
                if let Some(free) = lib.free_memory {
                    free(ctx.device, memory, 0);
                }
                return Err(GpuError::Vk(bound, "vkBindImageMemory"));
            }
            let view_info = VkImageViewCreateInfo {
                s_type: VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                image,
                view_type: VK_IMAGE_VIEW_TYPE_2D,
                format,
                components: VkComponentMapping {
                    r: VK_COMPONENT_SWIZZLE_IDENTITY,
                    g: VK_COMPONENT_SWIZZLE_IDENTITY,
                    b: VK_COMPONENT_SWIZZLE_IDENTITY,
                    a: VK_COMPONENT_SWIZZLE_IDENTITY,
                },
                subresource_range: VkImageSubresourceRange {
                    aspect_mask,
                    base_mip_level: 0,
                    level_count: mip_levels,
                    base_array_layer: 0,
                    layer_count: 1,
                },
            };
            let mut view: VkImageView = VK_NULL_HANDLE;
            let create_view = lib.dev(&lib.create_image_view, "vkCreateImageView")?;
            let viewed = create_view(ctx.device, &view_info, ptr::null(), &mut view);
            if viewed != VK_SUCCESS {
                if let Some(destroy) = destroy_image {
                    destroy(ctx.device, image, ptr::null());
                }
                if let Some(free) = lib.free_memory {
                    free(ctx.device, memory, 0);
                }
                return Err(GpuError::Vk(viewed, "vkCreateImageView"));
            }
            Ok(Self {
                device: ctx.device,
                env: Some(EnvFns {
                    destroy_image: lib.destroy_image,
                    destroy_view: lib.destroy_image_view,
                    free_memory: lib.free_memory,
                }),
                image,
                view,
                memory,
                bytes: requirements.size as usize,
            })
        }
    }
}

impl GpuImage {
    #[cfg(test)]
    pub(crate) fn null_for_test() -> Self {
        Self {
            device: VK_NULL_HANDLE,
            env: None,
            image: VK_NULL_HANDLE,
            view: VK_NULL_HANDLE,
            memory: VK_NULL_HANDLE,
            bytes: 0,
        }
    }
}

impl Drop for GpuImage {
    fn drop(&mut self) {
        // SAFETY: device idled by the backend before drop
        // (same ordering contract as GpuBuffer).
        unsafe {
            if let Some(env) = self.env {
                if !self.view.is_null() {
                    if let Some(destroy) = env.destroy_view {
                        destroy(self.device, self.view, ptr::null());
                    }
                    self.view = VK_NULL_HANDLE;
                }
                if !self.image.is_null() {
                    if let Some(destroy) = env.destroy_image {
                        destroy(self.device, self.image, ptr::null());
                    }
                    self.image = VK_NULL_HANDLE;
                }
                if !self.memory.is_null() {
                    if let Some(free) = env.free_memory {
                        free(self.device, self.memory, 0);
                    }
                    self.memory = VK_NULL_HANDLE;
                }
            }
        }
    }
}
