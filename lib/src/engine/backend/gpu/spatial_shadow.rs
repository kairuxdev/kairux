//! Shadow map of the 3D views: the depth of what the light
//! meets first, which the fragment shader compares.
//!
//! One map serves all the views, which are drawn one after
//! another, and all the frames: every frame slot has been waited
//! when views are prepared, so it may be replaced there. It is
//! one texel until a scene has shadows, because the pipelines
//! always need one bound.

use std::ptr;

use super::GpuBackend;
use super::spatial::{SPATIAL_PUSH_BYTES, SpatialPipelineKind};
use super::vulkan::ffi::*;
use super::vulkan::instance::VulkanContext;
use super::vulkan::loader::{
    GpuResult, PFN_vkDestroyFramebuffer, PFN_vkDestroyPipeline, PFN_vkDestroyPipelineLayout,
    PFN_vkDestroyRenderPass, PFN_vkDestroySampler, check,
};
use super::vulkan::memory::GpuImage;
use super::vulkan::pipeline::create_framebuffer;

/// Frames without shadows before the map is given back.
const IDLE_FRAMES: u64 = 120;

/// The map with what draws and reads it. Destroys it all on drop.
pub(super) struct SpatialShadows {
    pub(super) render_pass: VkRenderPass,
    pub(super) layout: VkPipelineLayout,
    /// For rigid objects and for those with a pose.
    pub(super) pipelines: [VkPipeline; 2],
    pub(super) sampler: VkSampler,
    pub(super) image: Option<GpuImage>,
    pub(super) framebuffer: VkFramebuffer,
    pub(super) side: u32,
    /// Whether the image was ever drawn, which gives it the
    /// layout that the descriptor names.
    pub(super) drawn: bool,
    /// Last frame that had shadows.
    last_used: u64,
    format: u32,
    device: VkDevice,
    destroy_render_pass: Option<PFN_vkDestroyRenderPass>,
    destroy_layout: Option<PFN_vkDestroyPipelineLayout>,
    destroy_pipeline: Option<PFN_vkDestroyPipeline>,
    destroy_sampler: Option<PFN_vkDestroySampler>,
    destroy_framebuffer: Option<PFN_vkDestroyFramebuffer>,
}

/// A depth format that shaders can read, and whether the device
/// blends its comparisons. Every device reads D16.
fn shadow_format(ctx: &VulkanContext) -> GpuResult<(u32, bool)> {
    let lib = &ctx.lib;
    let get = lib.dev(
        &lib.get_physical_device_format_properties,
        "vkGetPhysicalDeviceFormatProperties",
    )?;
    let blends = [VK_FORMAT_D32_SFLOAT, VK_FORMAT_D16_UNORM]
        .into_iter()
        .find(|format| {
            let wanted = VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT
                | VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT
                | VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT;
            let mut props = VkFormatProperties::default();
            // SAFETY: the call fills the struct.
            unsafe { get(ctx.physical, *format, &mut props) };
            props.optimal_tiling_features & wanted == wanted
        });
    Ok((blends.unwrap_or(VK_FORMAT_D16_UNORM), blends.is_some()))
}

impl SpatialShadows {
    fn create(ctx: &VulkanContext, lighting_layout: VkDescriptorSetLayout) -> GpuResult<Self> {
        let lib = &ctx.lib;
        let (format, blends) = shadow_format(ctx)?;
        // Dropping it on an error destroys what exists.
        let mut built = Self {
            render_pass: VK_NULL_HANDLE,
            layout: VK_NULL_HANDLE,
            pipelines: [VK_NULL_HANDLE; 2],
            sampler: VK_NULL_HANDLE,
            image: None,
            framebuffer: VK_NULL_HANDLE,
            side: 0,
            drawn: false,
            last_used: 0,
            format,
            device: ctx.device,
            destroy_render_pass: lib.destroy_render_pass,
            destroy_layout: lib.destroy_pipeline_layout,
            destroy_pipeline: lib.destroy_pipeline,
            destroy_sampler: lib.destroy_sampler,
            destroy_framebuffer: lib.destroy_framebuffer,
        };
        let attachment = VkAttachmentDescription {
            flags: 0,
            format,
            samples: VK_SAMPLE_COUNT_1_BIT,
            load_op: VK_ATTACHMENT_LOAD_OP_CLEAR,
            store_op: VK_ATTACHMENT_STORE_OP_STORE,
            stencil_load_op: VK_ATTACHMENT_LOAD_OP_DONT_CARE,
            stencil_store_op: VK_ATTACHMENT_STORE_OP_DONT_CARE,
            initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
            final_layout: VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL,
        };
        let depth = VkAttachmentReference {
            attachment: 0,
            layout: VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
        };
        let subpass = VkSubpassDescription {
            flags: 0,
            pipeline_bind_point: VK_PIPELINE_BIND_POINT_GRAPHICS,
            input_attachment_count: 0,
            p_input_attachments: ptr::null(),
            color_attachment_count: 0,
            p_color_attachments: ptr::null(),
            p_resolve_attachments: ptr::null(),
            p_depth_stencil_attachment: &depth,
            preserve_attachment_count: 0,
            p_preserve_attachments: ptr::null(),
        };
        // The view before this one has read the map; the one
        // after it waits for the new depth.
        let dependencies = [
            VkSubpassDependency {
                src_subpass: VK_SUBPASS_EXTERNAL,
                dst_subpass: 0,
                src_stage_mask: VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT
                    | VK_PIPELINE_STAGE_LATE_FRAGMENT_TESTS_BIT,
                dst_stage_mask: VK_PIPELINE_STAGE_EARLY_FRAGMENT_TESTS_BIT
                    | VK_PIPELINE_STAGE_LATE_FRAGMENT_TESTS_BIT,
                src_access_mask: VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
                dst_access_mask: VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_READ_BIT
                    | VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
                dependency_flags: 0,
            },
            VkSubpassDependency {
                src_subpass: 0,
                dst_subpass: VK_SUBPASS_EXTERNAL,
                src_stage_mask: VK_PIPELINE_STAGE_EARLY_FRAGMENT_TESTS_BIT
                    | VK_PIPELINE_STAGE_LATE_FRAGMENT_TESTS_BIT,
                dst_stage_mask: VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                src_access_mask: VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
                dst_access_mask: VK_ACCESS_SHADER_READ_BIT,
                dependency_flags: 0,
            },
        ];
        let pass_info = VkRenderPassCreateInfo {
            s_type: VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            attachment_count: 1,
            p_attachments: &attachment,
            subpass_count: 1,
            p_subpasses: &subpass,
            dependency_count: dependencies.len() as u32,
            p_dependencies: dependencies.as_ptr(),
        };
        let push = VkPushConstantRange {
            stage_flags: VK_SHADER_STAGE_VERTEX_BIT,
            offset: 0,
            size: SPATIAL_PUSH_BYTES as u32,
        };
        let layout_info = VkPipelineLayoutCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            set_layout_count: 1,
            p_set_layouts: &lighting_layout,
            push_constant_range_count: 1,
            p_push_constant_ranges: &push,
        };
        let filter = if blends {
            VK_FILTER_LINEAR
        } else {
            VK_FILTER_NEAREST
        };
        let sampler_info = VkSamplerCreateInfo {
            s_type: VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            mag_filter: filter,
            min_filter: filter,
            mipmap_mode: VK_SAMPLER_MIPMAP_MODE_NEAREST,
            address_mode_u: VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
            address_mode_v: VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
            address_mode_w: VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
            mip_lod_bias: 0.0,
            anisotropy_enable: VK_FALSE,
            max_anisotropy: 1.0,
            compare_enable: VK_TRUE,
            compare_op: VK_COMPARE_OP_LESS_OR_EQUAL,
            min_lod: 0.0,
            max_lod: 0.0,
            border_color: 0,
            unnormalized_coordinates: VK_FALSE,
        };
        // SAFETY: stack create-infos; checked results.
        unsafe {
            check(
                lib.dev(&lib.create_render_pass, "vkCreateRenderPass")?(
                    ctx.device,
                    &pass_info,
                    ptr::null(),
                    &mut built.render_pass,
                ),
                "vkCreateRenderPass(spatial shadow)",
            )?;
            check(
                lib.dev(&lib.create_pipeline_layout, "vkCreatePipelineLayout")?(
                    ctx.device,
                    &layout_info,
                    ptr::null(),
                    &mut built.layout,
                ),
                "vkCreatePipelineLayout(spatial shadow)",
            )?;
            check(
                lib.dev(&lib.create_sampler, "vkCreateSampler")?(
                    ctx.device,
                    &sampler_info,
                    ptr::null(),
                    &mut built.sampler,
                ),
                "vkCreateSampler(spatial shadow)",
            )?;
        }
        Ok(built)
    }

    /// Replaces the map. Not while the GPU uses it.
    fn resize(&mut self, ctx: &VulkanContext, side: u32) -> GpuResult<()> {
        self.drop_map();
        let image = GpuImage::create_shadow_map(ctx, side, self.format)?;
        self.framebuffer = create_framebuffer(ctx, self.render_pass, &[image.view], side, side)?;
        self.image = Some(image);
        self.side = side;
        Ok(())
    }

    fn drop_map(&mut self) {
        if let Some(destroy) = self.destroy_framebuffer
            && !self.framebuffer.is_null()
        {
            // SAFETY: owned here, and out of use (see the callers).
            unsafe { destroy(self.device, self.framebuffer, ptr::null()) };
        }
        self.framebuffer = VK_NULL_HANDLE;
        self.image = None;
        self.side = 0;
        self.drawn = false;
    }

    pub(super) fn bytes(&self) -> usize {
        self.image.as_ref().map_or(0, |image| image.bytes)
    }
}

impl Drop for SpatialShadows {
    fn drop(&mut self) {
        self.drop_map();
        // SAFETY: same contract as the spatial pipelines: the
        // device is idle here; null handles were never created.
        unsafe {
            if let Some(destroy) = self.destroy_pipeline {
                for pipeline in self.pipelines {
                    if !pipeline.is_null() {
                        destroy(self.device, pipeline, ptr::null());
                    }
                }
            }
            if let Some(destroy) = self.destroy_layout
                && !self.layout.is_null()
            {
                destroy(self.device, self.layout, ptr::null());
            }
            if let Some(destroy) = self.destroy_render_pass
                && !self.render_pass.is_null()
            {
                destroy(self.device, self.render_pass, ptr::null());
            }
            if let Some(destroy) = self.destroy_sampler
                && !self.sampler.is_null()
            {
                destroy(self.device, self.sampler, ptr::null());
            }
        }
    }
}

impl GpuBackend {
    pub(super) fn spatial_create_shadows(
        &self,
        lighting_layout: VkDescriptorSetLayout,
    ) -> GpuResult<SpatialShadows> {
        SpatialShadows::create(&self.ctx, lighting_layout)
    }

    /// Texels of a side of the map of a scene with shadows.
    pub(super) fn spatial_shadow_side(&self) -> u32 {
        let largest = self.ctx.info.max_image_dimension_2d;
        self.budget.spatial_shadow_side.min(largest)
    }

    /// Builds the pipeline that draws rigid or posed objects in
    /// the map.
    pub(super) fn spatial_ensure_shadow_pipeline(&mut self, skinned: bool) -> GpuResult<()> {
        let shadows = self.spatial.shadows.as_ref();
        let shadows = shadows.expect("built with the target");
        let index = usize::from(skinned);
        if shadows.pipelines[index].is_null() {
            let (render_pass, layout) = (shadows.render_pass, shadows.layout);
            let kind = SpatialPipelineKind::Shadow;
            let built = self.spatial_create_pipeline(render_pass, layout, kind, skinned)?;
            let shadows = self.spatial.shadows.as_mut();
            shadows.expect("just seen").pipelines[index] = built;
        }
        Ok(())
    }

    /// Gives the map the size that the views of this frame need.
    /// Returns whether it is a new one.
    pub(super) fn spatial_fit_shadow_map(&mut self, needed: bool) -> GpuResult<bool> {
        let (frame, full) = (self.frame_no, self.spatial_shadow_side());
        let Some(shadows) = &mut self.spatial.shadows else {
            return Ok(false);
        };
        if needed {
            shadows.last_used = frame;
        }
        let side = if needed {
            full
        } else if shadows.side == 0 || shadows.last_used + IDLE_FRAMES < frame {
            1
        } else {
            shadows.side
        };
        if side == shadows.side {
            return Ok(false);
        }
        shadows.resize(&self.ctx, side)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::super::spatial::tests::backend_or_skip;
    use super::*;

    #[test]
    fn the_map_is_large_only_while_there_are_shadows() {
        let Some(mut backend) = backend_or_skip() else {
            return;
        };
        backend.frame_no = 10;
        assert!(!backend.spatial_fit_shadow_map(true).unwrap(), "no 3D yet");
        backend.spatial_acquire_target(64, 64).unwrap();
        let side = |b: &GpuBackend| b.spatial.shadows.as_ref().unwrap().side;
        assert!(backend.spatial_fit_shadow_map(false).unwrap());
        assert_eq!(side(&backend), 1);
        assert!(!backend.spatial_fit_shadow_map(false).unwrap());

        assert!(backend.spatial_fit_shadow_map(true).unwrap());
        assert_eq!(side(&backend), backend.spatial_shadow_side());
        let bytes = backend.spatial.shadows.as_ref().unwrap().bytes();
        assert!(backend.spatial_diagnostics().target_bytes > bytes);

        // A pause in the shadows keeps it for a while.
        backend.frame_no += IDLE_FRAMES;
        assert!(!backend.spatial_fit_shadow_map(false).unwrap());
        backend.frame_no += 1;
        assert!(backend.spatial_fit_shadow_map(false).unwrap());
        assert_eq!(side(&backend), 1);
    }
}
