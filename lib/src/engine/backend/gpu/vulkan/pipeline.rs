//! The 05A graphics pipeline: one render pass over an
//! `R8G8B8A8_UNORM` target and one pipeline drawing
//! SDF-rounded, vertically graded quads (the GPU form of
//! `FillRoundedRect`). Shaders are ours (`shaders/rect.*`),
//! compiled offline with `glslc` and committed as SPIR-V;
//! see the comments in the shader sources for the exact
//! regeneration commands. No runtime shader compiler.

#![allow(dead_code)]

use std::ptr;

use super::ffi::*;
use super::instance::VulkanContext;
use super::loader::{GpuResult, check};

/// Per-rect data travels as vertex attributes, not push
/// constants. Root cause audit (05B): the 05A FFI used the
/// pre-1.4 `vkCmdPushConstants` signature; since Vulkan 1.4
/// the entry point takes the pipeline layout as its second
/// argument (`vulkan_core.h` PFN_vkCmdPushConstants), and
/// calling the old form segfaults inside the ICD — verified
/// with a minimal Rust probe and a C reference probe built
/// against the official headers (the C version with the
/// current signature runs fine on RADV and llvmpipe).
/// Attributes remain the portable choice across loader
/// versions; push constants can return behind a
/// loader-version check in a later phase.
/// Stencil configuration of a pipeline variant.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StencilMode {
    /// No stencil test (plain draws).
    Disabled,
    /// Pass where stencil >= current transformed-clip
    /// depth (reference set dynamically per draw). The
    /// stencil comparison is `reference compareOp stencil`,
    /// so this uses LESS_OR_EQUAL (reference <= stencil).
    /// `>=` (not `==`) tolerates fan-seam pixels that the
    /// writer counted twice.
    TestAtLeastDepth,
    /// Clip-push writer: increment stencil where covered.
    ClipIncrement,
    /// Clip-pop writer: decrement stencil where covered.
    ClipDecrement,
}

fn depth_stencil_state(mode: StencilMode) -> VkPipelineDepthStencilStateCreateInfo {
    let op_state = |pass_op: u32, compare_op: u32, write_mask: u32| VkStencilOpState {
        fail_op: VK_STENCIL_OP_KEEP,
        pass_op,
        depth_fail_op: VK_STENCIL_OP_KEEP,
        compare_op,
        compare_mask: 0xFF,
        write_mask,
        reference: 0,
    };
    let (stencil_test, front) = match mode {
        StencilMode::Disabled => (
            VK_FALSE,
            op_state(VK_STENCIL_OP_KEEP, VK_COMPARE_OP_ALWAYS, 0),
        ),
        StencilMode::TestAtLeastDepth => (
            VK_TRUE,
            op_state(VK_STENCIL_OP_KEEP, VK_COMPARE_OP_LESS_OR_EQUAL, 0),
        ),
        StencilMode::ClipIncrement => (
            VK_TRUE,
            op_state(
                VK_STENCIL_OP_INCREMENT_AND_CLAMP,
                VK_COMPARE_OP_ALWAYS,
                0xFF,
            ),
        ),
        StencilMode::ClipDecrement => (
            VK_TRUE,
            op_state(
                VK_STENCIL_OP_DECREMENT_AND_CLAMP,
                VK_COMPARE_OP_ALWAYS,
                0xFF,
            ),
        ),
    };
    VkPipelineDepthStencilStateCreateInfo {
        s_type: VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO,
        p_next: ptr::null(),
        flags: 0,
        // Stencil modes keep depth testing enabled with an
        // ALWAYS compare (no depth writes): with depth
        // testing disabled, stencil pass operations are not
        // guaranteed to execute on all drivers.
        depth_test_enable: if stencil_test == VK_TRUE {
            VK_TRUE
        } else {
            VK_FALSE
        },
        depth_write_enable: VK_FALSE,
        depth_compare_op: VK_COMPARE_OP_ALWAYS,
        depth_bounds_test_enable: VK_FALSE,
        stencil_test_enable: stencil_test,
        front,
        back: front,
        min_depth_bounds: 0.0,
        max_depth_bounds: 1.0,
    }
}

/// The three renderpass variants every target needs:
/// `clear` (first pass instance, loadOp CLEAR, initial
/// UNDEFINED), `load` (later instances, initial = the
/// target's final layout), and `text` (two subpasses for
/// gamma-correct text blending). The text variant carries
/// three attachments: [scratch, depth-stencil, target].
/// Before a text segment the backend copies the target
/// into the scratch image; subpass 1 then reads the
/// scratch as an input attachment and writes the blended
/// result into the target color attachment. (Reading and
/// writing the same attachment within one subpass is a
/// forbidden feedback loop in Vulkan, hence the copy.)
/// Pipelines created for `clear` are compatible with
/// `load` (same formats and subpass-0 layouts), and the
/// text pipeline binds subpass 1 of `text`.
pub(crate) struct GpuRenderPasses {
    pub(crate) clear: VkRenderPass,
    pub(crate) load: VkRenderPass,
    pub(crate) text: VkRenderPass,
    device: VkDevice,
    destroy: Option<super::loader::PFN_vkDestroyRenderPass>,
}

impl GpuRenderPasses {
    pub(crate) fn create(ctx: &VulkanContext, format: u32, final_layout: u32) -> GpuResult<Self> {
        // SAFETY: stack create-infos; checked results;
        // partial creations destroyed before returning.
        unsafe {
            let lib = &ctx.lib;
            let create_rp = lib.dev(&lib.create_render_pass, "vkCreateRenderPass")?;
            let mut made: Vec<VkRenderPass> = Vec::new();
            let build = |which: u8| -> GpuResult<VkRenderPass> {
                let clear_first = which == 0;
                let color_desc = VkAttachmentDescription {
                    flags: 0,
                    format,
                    samples: VK_SAMPLE_COUNT_1_BIT,
                    load_op: if clear_first {
                        VK_ATTACHMENT_LOAD_OP_CLEAR
                    } else {
                        VK_ATTACHMENT_LOAD_OP_LOAD
                    },
                    store_op: VK_ATTACHMENT_STORE_OP_STORE,
                    stencil_load_op: 0,
                    stencil_store_op: 0,
                    initial_layout: if clear_first {
                        VK_IMAGE_LAYOUT_UNDEFINED
                    } else {
                        final_layout
                    },
                    final_layout,
                };
                let depth_desc = VkAttachmentDescription {
                    flags: 0,
                    format: ctx.info.depth_stencil_format,
                    samples: VK_SAMPLE_COUNT_1_BIT,
                    load_op: if clear_first {
                        VK_ATTACHMENT_LOAD_OP_CLEAR
                    } else {
                        VK_ATTACHMENT_LOAD_OP_LOAD
                    },
                    store_op: VK_ATTACHMENT_STORE_OP_STORE,
                    stencil_load_op: if clear_first {
                        VK_ATTACHMENT_LOAD_OP_CLEAR
                    } else {
                        VK_ATTACHMENT_LOAD_OP_LOAD
                    },
                    stencil_store_op: VK_ATTACHMENT_STORE_OP_STORE,
                    initial_layout: if clear_first {
                        VK_IMAGE_LAYOUT_UNDEFINED
                    } else {
                        VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL
                    },
                    final_layout: VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                };
                let attachments: Vec<VkAttachmentDescription> = if which == 2 {
                    // [scratch, depth, target]: the scratch
                    // holds the pre-segment copy of the target
                    // (read as input in subpass 1); the target
                    // is only written by glyph fragments.
                    let scratch_desc = VkAttachmentDescription {
                        flags: 0,
                        format,
                        samples: VK_SAMPLE_COUNT_1_BIT,
                        load_op: VK_ATTACHMENT_LOAD_OP_LOAD,
                        store_op: VK_ATTACHMENT_STORE_OP_STORE,
                        stencil_load_op: 0,
                        stencil_store_op: 0,
                        initial_layout: VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                        final_layout: VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                    };
                    vec![scratch_desc, depth_desc, color_desc]
                } else {
                    vec![color_desc, depth_desc]
                };
                let color_ref = VkAttachmentReference {
                    attachment: 0,
                    layout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
                };
                let depth_ref = VkAttachmentReference {
                    attachment: 1,
                    layout: VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                };
                let depth_read_ref = VkAttachmentReference {
                    attachment: 1,
                    layout: VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL,
                };
                let input_ref = VkAttachmentReference {
                    attachment: 0,
                    layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                };
                let dst_ref = VkAttachmentReference {
                    attachment: 2,
                    layout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
                };
                let subpass_main = VkSubpassDescription {
                    flags: 0,
                    pipeline_bind_point: VK_PIPELINE_BIND_POINT_GRAPHICS,
                    input_attachment_count: 0,
                    p_input_attachments: ptr::null(),
                    color_attachment_count: 1,
                    p_color_attachments: &color_ref,
                    p_resolve_attachments: ptr::null(),
                    p_depth_stencil_attachment: &depth_ref,
                    preserve_attachment_count: 0,
                    p_preserve_attachments: ptr::null(),
                };
                let ext_dep = |src: u32, dst: u32| VkSubpassDependency {
                    src_subpass: src,
                    dst_subpass: dst,
                    src_stage_mask: VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT
                        | VK_PIPELINE_STAGE_EARLY_FRAGMENT_TESTS_BIT,
                    // Depth/stencil writes happen in the
                    // early-fragment-tests stage; the color
                    // stage alone does not support the depth
                    // access mask (VUID validation).
                    dst_stage_mask: VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT
                        | VK_PIPELINE_STAGE_EARLY_FRAGMENT_TESTS_BIT,
                    src_access_mask: 0,
                    dst_access_mask: VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT
                        | VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
                    dependency_flags: 0,
                };
                let final_dep = |src: u32| VkSubpassDependency {
                    src_subpass: src,
                    dst_subpass: VK_SUBPASS_EXTERNAL,
                    src_stage_mask: VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT
                        | VK_PIPELINE_STAGE_EARLY_FRAGMENT_TESTS_BIT,
                    dst_stage_mask: if final_layout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL {
                        VK_PIPELINE_STAGE_TRANSFER_BIT
                    } else {
                        VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT
                    },
                    src_access_mask: VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
                    dst_access_mask: if final_layout == VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL {
                        VK_ACCESS_TRANSFER_READ_BIT
                    } else {
                        0
                    },
                    dependency_flags: 0,
                };
                let (subpasses, dependencies): (
                    Vec<VkSubpassDescription>,
                    Vec<VkSubpassDependency>,
                ) = if which == 2 {
                    let subpass_text = VkSubpassDescription {
                        flags: 0,
                        pipeline_bind_point: VK_PIPELINE_BIND_POINT_GRAPHICS,
                        input_attachment_count: 1,
                        p_input_attachments: &input_ref,
                        color_attachment_count: 1,
                        p_color_attachments: &dst_ref,
                        p_resolve_attachments: ptr::null(),
                        p_depth_stencil_attachment: &depth_read_ref,
                        preserve_attachment_count: 0,
                        p_preserve_attachments: ptr::null(),
                    };
                    let between = VkSubpassDependency {
                        src_subpass: 0,
                        dst_subpass: 1,
                        src_stage_mask: VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                        dst_stage_mask: VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                        src_access_mask: VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
                        dst_access_mask: VK_ACCESS_SHADER_READ_BIT,
                        dependency_flags: 0,
                    };
                    (
                        vec![subpass_main, subpass_text],
                        vec![ext_dep(VK_SUBPASS_EXTERNAL, 0), between, final_dep(1)],
                    )
                } else {
                    (
                        vec![subpass_main],
                        vec![ext_dep(VK_SUBPASS_EXTERNAL, 0), final_dep(0)],
                    )
                };
                let info = VkRenderPassCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    attachment_count: attachments.len() as u32,
                    p_attachments: attachments.as_ptr(),
                    subpass_count: subpasses.len() as u32,
                    p_subpasses: subpasses.as_ptr(),
                    dependency_count: dependencies.len() as u32,
                    p_dependencies: dependencies.as_ptr(),
                };
                let mut handle: VkRenderPass = VK_NULL_HANDLE;
                check(
                    create_rp(ctx.device, &info, ptr::null(), &mut handle),
                    "vkCreateRenderPass",
                )?;
                Ok(handle)
            };
            for which in 0u8..3 {
                match build(which) {
                    Ok(handle) => made.push(handle),
                    Err(error) => {
                        if let Some(destroy) = lib.destroy_render_pass {
                            for handle in made {
                                destroy(ctx.device, handle, ptr::null());
                            }
                        }
                        return Err(error);
                    }
                }
            }
            Ok(Self {
                clear: made[0],
                load: made[1],
                text: made[2],
                device: ctx.device,
                destroy: lib.destroy_render_pass,
            })
        }
    }
}

impl Drop for GpuRenderPasses {
    fn drop(&mut self) {
        // SAFETY: device idled before drop (backend contract).
        unsafe {
            if let Some(destroy) = self.destroy {
                for handle in [self.clear, self.load, self.text] {
                    if !handle.is_null() {
                        destroy(self.device, handle, ptr::null());
                    }
                }
            }
        }
    }
}

pub(crate) struct GpuPipeline {
    pub(crate) layout: VkPipelineLayout,
    pub(crate) pipeline: VkPipeline,
    device: VkDevice,
    fns: Option<PipeFns>,
}

#[derive(Clone, Copy)]
struct PipeFns {
    destroy_layout: Option<super::loader::PFN_vkDestroyPipelineLayout>,
    destroy_pipeline: Option<super::loader::PFN_vkDestroyPipeline>,
}

const VERT_SPIRV: &[u8] = include_bytes!("../shaders/rect.vert.spv");
const FRAG_SPIRV: &[u8] = include_bytes!("../shaders/rect.frag.spv");

pub(crate) fn shader_module(
    ctx: &VulkanContext,
    spirv: &[u8],
    what: &'static str,
) -> GpuResult<VkShaderModule> {
    // SAFETY: spirv is our committed glslc output; its length
    // is a multiple of 4 and the words are read as u32s.
    unsafe {
        let create = ctx
            .lib
            .dev(&ctx.lib.create_shader_module, "vkCreateShaderModule")?;
        debug_assert_eq!(spirv.len() % 4, 0, "SPIR-V is word-aligned");
        let words: Vec<u32> = spirv
            .chunks(4)
            .map(|chunk| u32::from_le_bytes(chunk.try_into().unwrap()))
            .collect();
        let info = VkShaderModuleCreateInfo {
            s_type: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            code_size: spirv.len(),
            p_code: words.as_ptr(),
        };
        let mut module: VkShaderModule = VK_NULL_HANDLE;
        check(create(ctx.device, &info, ptr::null(), &mut module), what)?;
        Ok(module)
    }
}

impl GpuPipeline {
    pub(crate) fn create(
        ctx: &VulkanContext,
        render_pass: VkRenderPass,
        subpass: u32,
        stencil: StencilMode,
    ) -> GpuResult<Self> {
        // SAFETY: all create-infos are fully initialized
        // stack values referencing live locals for the call
        // duration; shader modules are destroyed right after
        // pipeline creation (legal once the pipeline exists).
        unsafe {
            let lib = &ctx.lib;
            let ds_state = depth_stencil_state(stencil);

            let vert = shader_module(ctx, VERT_SPIRV, "vkCreateShaderModule(vert)")?;
            let frag = match shader_module(ctx, FRAG_SPIRV, "vkCreateShaderModule(frag)") {
                Ok(module) => module,
                Err(error) => {
                    if let Some(destroy) = lib.destroy_shader_module {
                        destroy(ctx.device, vert, ptr::null());
                    }
                    return Err(error);
                }
            };

            let layout_info = VkPipelineLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                set_layout_count: 0,
                p_set_layouts: ptr::null(),
                push_constant_range_count: 0,
                p_push_constant_ranges: ptr::null(),
            };
            let mut layout: VkPipelineLayout = VK_NULL_HANDLE;
            let create_layout = lib.dev(&lib.create_pipeline_layout, "vkCreatePipelineLayout")?;
            if let Err(error) = check(
                create_layout(ctx.device, &layout_info, ptr::null(), &mut layout),
                "vkCreatePipelineLayout",
            ) {
                if let Some(destroy) = lib.destroy_shader_module {
                    destroy(ctx.device, vert, ptr::null());
                    destroy(ctx.device, frag, ptr::null());
                }
                return Err(error);
            }

            let vert_name = std::ffi::CString::new("main").unwrap();
            let vert_name_ptr = vert_name.as_ptr();
            let stages = [
                VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    stage: VK_SHADER_STAGE_VERTEX_BIT,
                    module: vert,
                    p_name: vert_name_ptr,
                    p_specialization_info: ptr::null(),
                },
                VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    stage: VK_SHADER_STAGE_FRAGMENT_BIT,
                    module: frag,
                    p_name: vert_name_ptr,
                    p_specialization_info: ptr::null(),
                },
            ];
            let binding = VkVertexInputBindingDescription {
                binding: 0,
                stride: 264,
                input_rate: VK_VERTEX_INPUT_RATE_VERTEX,
            };
            let attribute =
                |location: u32, format: u32, offset: u32| VkVertexInputAttributeDescription {
                    location,
                    binding: 0,
                    format,
                    offset,
                };
            let attributes = [
                attribute(0, VK_FORMAT_R32G32_SFLOAT, 0),          // NDC pos
                attribute(1, VK_FORMAT_R32G32_SFLOAT, 8),          // logical pos
                attribute(2, VK_FORMAT_R32G32_SFLOAT, 16),         // rect min
                attribute(3, VK_FORMAT_R32G32_SFLOAT, 24),         // rect size
                attribute(4, VK_FORMAT_R32_SFLOAT, 32),            // radius
                attribute(5, VK_FORMAT_R32G32B32A32_SFLOAT, 36),   // top color
                attribute(6, VK_FORMAT_R32G32B32A32_SFLOAT, 52),   // bottom color
                attribute(7, VK_FORMAT_R32G32_SFLOAT, 68),         // gradient from
                attribute(8, VK_FORMAT_R32G32_SFLOAT, 76),         // gradient to
                attribute(9, VK_FORMAT_R32G32_SFLOAT, 84),         // radial center
                attribute(10, VK_FORMAT_R32_SFLOAT, 92),           // radial radius
                attribute(11, VK_FORMAT_R32_SFLOAT, 96),           // gradient kind
                attribute(12, VK_FORMAT_R32G32B32A32_SFLOAT, 100), // stop 0 premult
                attribute(13, VK_FORMAT_R32G32B32A32_SFLOAT, 116), // stop 1
                attribute(14, VK_FORMAT_R32G32B32A32_SFLOAT, 132), // stop 2
                attribute(15, VK_FORMAT_R32G32B32A32_SFLOAT, 148), // stop 3
                attribute(16, VK_FORMAT_R32G32B32A32_SFLOAT, 164), // stop 4
                attribute(17, VK_FORMAT_R32G32B32A32_SFLOAT, 180), // stop 5
                attribute(18, VK_FORMAT_R32G32B32A32_SFLOAT, 196), // stop 6
                attribute(19, VK_FORMAT_R32G32B32A32_SFLOAT, 212), // stop 7
                attribute(20, VK_FORMAT_R32G32B32A32_SFLOAT, 228), // stop positions 0-3
                attribute(21, VK_FORMAT_R32G32B32A32_SFLOAT, 244), // stop positions 4-7
                attribute(22, VK_FORMAT_R32_SFLOAT, 260),          // stop count
            ];
            let vertex_input = VkPipelineVertexInputStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                vertex_binding_description_count: 1,
                p_vertex_binding_descriptions: &binding,
                vertex_attribute_description_count: attributes.len() as u32,
                p_vertex_attribute_descriptions: attributes.as_ptr(),
            };
            let input_assembly = VkPipelineInputAssemblyStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                topology: VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
                primitive_restart_enable: VK_FALSE,
            };
            let viewport_state = VkPipelineViewportStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                viewport_count: 1,
                p_viewports: ptr::null(),
                scissor_count: 1,
                p_scissors: ptr::null(),
            };
            let rasterization = VkPipelineRasterizationStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                depth_clamp_enable: VK_FALSE,
                rasterizer_discard_enable: VK_FALSE,
                polygon_mode: VK_POLYGON_MODE_FILL,
                cull_mode: VK_CULL_MODE_NONE,
                front_face: VK_FRONT_FACE_COUNTER_CLOCKWISE,
                depth_bias_enable: VK_FALSE,
                depth_bias_constant_factor: 0.0,
                depth_bias_clamp: 0.0,
                depth_bias_slope_factor: 0.0,
                line_width: 1.0,
            };
            let multisample = VkPipelineMultisampleStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                rasterization_samples: VK_SAMPLE_COUNT_1_BIT,
                sample_shading_enable: VK_FALSE,
                min_sample_shading: 1.0,
                p_sample_mask: ptr::null(),
                alpha_to_coverage_enable: VK_FALSE,
                alpha_to_one_enable: VK_FALSE,
            };
            let blend_attachment = VkPipelineColorBlendAttachmentState {
                blend_enable: VK_TRUE,
                src_color_blend_factor: VK_BLEND_FACTOR_SRC_ALPHA,
                dst_color_blend_factor: VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
                color_blend_op: VK_BLEND_OP_ADD,
                src_alpha_blend_factor: VK_BLEND_FACTOR_ONE,
                dst_alpha_blend_factor: VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
                alpha_blend_op: VK_BLEND_OP_ADD,
                color_write_mask: VK_COLOR_COMPONENT_RED_BIT
                    | VK_COLOR_COMPONENT_GREEN_BIT
                    | VK_COLOR_COMPONENT_BLUE_BIT
                    | VK_COLOR_COMPONENT_ALPHA_BIT,
            };
            let color_blend = VkPipelineColorBlendStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                logic_op_enable: VK_FALSE,
                logic_op: 0,
                attachment_count: 1,
                p_attachments: &blend_attachment,
                blend_constants: [0.0; 4],
            };
            let mut dynamic_states = vec![VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR];
            if stencil != StencilMode::Disabled {
                dynamic_states.push(VK_DYNAMIC_STATE_STENCIL_REFERENCE);
            }
            let dynamic_state = VkPipelineDynamicStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                dynamic_state_count: dynamic_states.len() as u32,
                p_dynamic_states: dynamic_states.as_ptr(),
            };
            let pipeline_info = VkGraphicsPipelineCreateInfo {
                s_type: VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage_count: stages.len() as u32,
                p_stages: stages.as_ptr(),
                p_vertex_input_state: &vertex_input,
                p_input_assembly_state: &input_assembly,
                p_tessellation_state: ptr::null(),
                p_viewport_state: &viewport_state,
                p_rasterization_state: &rasterization,
                p_multisample_state: &multisample,
                p_depth_stencil_state: &ds_state,
                p_color_blend_state: &color_blend,
                p_dynamic_state: &dynamic_state,
                layout,
                render_pass,
                subpass,
                base_pipeline_handle: VK_NULL_HANDLE,
                base_pipeline_index: -1,
            };
            let mut pipeline: VkPipeline = VK_NULL_HANDLE;
            let create_pipelines =
                lib.dev(&lib.create_graphics_pipelines, "vkCreateGraphicsPipelines")?;
            let created = create_pipelines(
                ctx.device,
                ctx.pipeline_cache,
                1,
                &pipeline_info,
                ptr::null(),
                &mut pipeline,
            );
            // Shader modules are no longer needed either way.
            if let Some(destroy) = lib.destroy_shader_module {
                destroy(ctx.device, vert, ptr::null());
                destroy(ctx.device, frag, ptr::null());
            }
            if created != VK_SUCCESS {
                if let Some(destroy) = lib.destroy_pipeline_layout {
                    destroy(ctx.device, layout, ptr::null());
                }
                return Err(super::loader::GpuError::Vk(
                    created,
                    "vkCreateGraphicsPipelines",
                ));
            }

            Ok(Self {
                layout,
                pipeline,
                device: ctx.device,
                fns: Some(PipeFns {
                    destroy_layout: lib.destroy_pipeline_layout,
                    destroy_pipeline: lib.destroy_pipeline,
                }),
            })
        }
    }
}

impl Drop for GpuPipeline {
    fn drop(&mut self) {
        // SAFETY: device idled before drop (backend contract).
        unsafe {
            if let Some(fns) = self.fns.take() {
                if !self.pipeline.is_null() {
                    if let Some(destroy) = fns.destroy_pipeline {
                        destroy(self.device, self.pipeline, ptr::null());
                    }
                    self.pipeline = VK_NULL_HANDLE;
                }
                if !self.layout.is_null() {
                    if let Some(destroy) = fns.destroy_layout {
                        destroy(self.device, self.layout, ptr::null());
                    }
                    self.layout = VK_NULL_HANDLE;
                }
            }
        }
    }
}

const IMAGE_VERT_SPIRV: &[u8] = include_bytes!("../shaders/image.vert.spv");
const IMAGE_FRAG_SPIRV: &[u8] = include_bytes!("../shaders/image.frag.spv");

/// Texture pipeline (images): own layout with one combined
/// image-sampler set, shared render pass format with the
/// rect pipeline. The render pass is borrowed (owned by the
/// rect GpuPipeline), never destroyed here.
pub(crate) struct GpuImagePipeline {
    pub(crate) pipeline: VkPipeline,
    pub(crate) layout: VkPipelineLayout,
    pub(crate) set_layout: VkDescriptorSetLayout,
    device: VkDevice,
    fns: Option<ImagePipeFns>,
}

#[derive(Clone, Copy)]
struct ImagePipeFns {
    destroy_pipeline: Option<super::loader::PFN_vkDestroyPipeline>,
    destroy_layout: Option<super::loader::PFN_vkDestroyPipelineLayout>,
    destroy_set_layout: Option<super::loader::PFN_vkDestroyDescriptorSetLayout>,
}

impl GpuImagePipeline {
    pub(crate) fn create(
        ctx: &VulkanContext,
        render_pass: VkRenderPass,
        stencil: StencilMode,
    ) -> GpuResult<Self> {
        // SAFETY: stack create-infos; modules destroyed after
        // pipeline creation; partial failures unwind in order.
        unsafe {
            let lib = &ctx.lib;
            let binding = VkDescriptorSetLayoutBinding {
                binding: 0,
                descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                descriptor_count: 1,
                stage_flags: VK_SHADER_STAGE_FRAGMENT_BIT,
                p_immutable_samplers: ptr::null(),
            };
            let set_layout_info = VkDescriptorSetLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                binding_count: 1,
                p_bindings: &binding,
            };
            let mut set_layout: VkDescriptorSetLayout = VK_NULL_HANDLE;
            let create_set_layout = lib.dev(
                &lib.create_descriptor_set_layout,
                "vkCreateDescriptorSetLayout",
            )?;
            check(
                create_set_layout(ctx.device, &set_layout_info, ptr::null(), &mut set_layout),
                "vkCreateDescriptorSetLayout",
            )?;
            let vert = shader_module(ctx, IMAGE_VERT_SPIRV, "vkCreateShaderModule(image.vert)")?;
            let frag =
                match shader_module(ctx, IMAGE_FRAG_SPIRV, "vkCreateShaderModule(image.frag)") {
                    Ok(module) => module,
                    Err(error) => {
                        if let Some(destroy) = lib.destroy_descriptor_set_layout {
                            destroy(ctx.device, set_layout, ptr::null());
                        }
                        if let Some(destroy) = lib.destroy_shader_module {
                            destroy(ctx.device, vert, ptr::null());
                        }
                        return Err(error);
                    }
                };
            let layout_info = VkPipelineLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                set_layout_count: 1,
                p_set_layouts: &set_layout,
                push_constant_range_count: 0,
                p_push_constant_ranges: ptr::null(),
            };
            let mut layout: VkPipelineLayout = VK_NULL_HANDLE;
            let create_layout = lib.dev(&lib.create_pipeline_layout, "vkCreatePipelineLayout")?;
            let layout_result = check(
                create_layout(ctx.device, &layout_info, ptr::null(), &mut layout),
                "vkCreatePipelineLayout(image)",
            );
            if let Err(error) = layout_result {
                if let Some(destroy) = lib.destroy_shader_module {
                    destroy(ctx.device, vert, ptr::null());
                    destroy(ctx.device, frag, ptr::null());
                }
                if let Some(destroy) = lib.destroy_descriptor_set_layout {
                    destroy(ctx.device, set_layout, ptr::null());
                }
                return Err(error);
            }

            let entry = c"main".as_ptr();
            let stages = [
                VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    stage: VK_SHADER_STAGE_VERTEX_BIT,
                    module: vert,
                    p_name: entry,
                    p_specialization_info: ptr::null(),
                },
                VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    stage: VK_SHADER_STAGE_FRAGMENT_BIT,
                    module: frag,
                    p_name: entry,
                    p_specialization_info: ptr::null(),
                },
            ];
            let binding_desc = VkVertexInputBindingDescription {
                binding: 0,
                stride: 48,
                input_rate: VK_VERTEX_INPUT_RATE_VERTEX,
            };
            let attribute =
                |location: u32, format: u32, offset: u32| VkVertexInputAttributeDescription {
                    location,
                    binding: 0,
                    format,
                    offset,
                };
            let attributes = [
                attribute(0, VK_FORMAT_R32G32_SFLOAT, 0),
                attribute(1, VK_FORMAT_R32G32_SFLOAT, 8),
                attribute(2, VK_FORMAT_R32G32_SFLOAT, 16),
                attribute(3, VK_FORMAT_R32G32_SFLOAT, 24),
                attribute(4, VK_FORMAT_R32_SFLOAT, 32),
                attribute(5, VK_FORMAT_R32G32_SFLOAT, 36),
                attribute(6, VK_FORMAT_R32G32_SFLOAT, 44),
            ];
            let vertex_input = VkPipelineVertexInputStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                vertex_binding_description_count: 1,
                p_vertex_binding_descriptions: &binding_desc,
                vertex_attribute_description_count: attributes.len() as u32,
                p_vertex_attribute_descriptions: attributes.as_ptr(),
            };
            let input_assembly = VkPipelineInputAssemblyStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                topology: VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
                primitive_restart_enable: VK_FALSE,
            };
            let viewport_state = VkPipelineViewportStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                viewport_count: 1,
                p_viewports: ptr::null(),
                scissor_count: 1,
                p_scissors: ptr::null(),
            };
            let rasterization = VkPipelineRasterizationStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                depth_clamp_enable: VK_FALSE,
                rasterizer_discard_enable: VK_FALSE,
                polygon_mode: VK_POLYGON_MODE_FILL,
                cull_mode: VK_CULL_MODE_NONE,
                front_face: VK_FRONT_FACE_COUNTER_CLOCKWISE,
                depth_bias_enable: VK_FALSE,
                depth_bias_constant_factor: 0.0,
                depth_bias_clamp: 0.0,
                depth_bias_slope_factor: 0.0,
                line_width: 1.0,
            };
            let multisample = VkPipelineMultisampleStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                rasterization_samples: VK_SAMPLE_COUNT_1_BIT,
                sample_shading_enable: VK_FALSE,
                min_sample_shading: 1.0,
                p_sample_mask: ptr::null(),
                alpha_to_coverage_enable: VK_FALSE,
                alpha_to_one_enable: VK_FALSE,
            };
            let blend_attachment = VkPipelineColorBlendAttachmentState {
                blend_enable: VK_TRUE,
                src_color_blend_factor: VK_BLEND_FACTOR_SRC_ALPHA,
                dst_color_blend_factor: VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
                color_blend_op: VK_BLEND_OP_ADD,
                src_alpha_blend_factor: VK_BLEND_FACTOR_ONE,
                dst_alpha_blend_factor: VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
                alpha_blend_op: VK_BLEND_OP_ADD,
                color_write_mask: VK_COLOR_COMPONENT_RED_BIT
                    | VK_COLOR_COMPONENT_GREEN_BIT
                    | VK_COLOR_COMPONENT_BLUE_BIT
                    | VK_COLOR_COMPONENT_ALPHA_BIT,
            };
            let color_blend = VkPipelineColorBlendStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                logic_op_enable: VK_FALSE,
                logic_op: 0,
                attachment_count: 1,
                p_attachments: &blend_attachment,
                blend_constants: [0.0; 4],
            };
            let mut dynamic_states = vec![VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR];
            if stencil != StencilMode::Disabled {
                dynamic_states.push(VK_DYNAMIC_STATE_STENCIL_REFERENCE);
            }
            let dynamic_state = VkPipelineDynamicStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                dynamic_state_count: dynamic_states.len() as u32,
                p_dynamic_states: dynamic_states.as_ptr(),
            };
            let ds_state = depth_stencil_state(stencil);
            let pipeline_info = VkGraphicsPipelineCreateInfo {
                s_type: VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage_count: stages.len() as u32,
                p_stages: stages.as_ptr(),
                p_vertex_input_state: &vertex_input,
                p_input_assembly_state: &input_assembly,
                p_tessellation_state: ptr::null(),
                p_viewport_state: &viewport_state,
                p_rasterization_state: &rasterization,
                p_multisample_state: &multisample,
                p_depth_stencil_state: &ds_state,
                p_color_blend_state: &color_blend,
                p_dynamic_state: &dynamic_state,
                layout,
                render_pass,
                subpass: 0,
                base_pipeline_handle: VK_NULL_HANDLE,
                base_pipeline_index: -1,
            };
            let mut pipeline: VkPipeline = VK_NULL_HANDLE;
            let create_pipelines =
                lib.dev(&lib.create_graphics_pipelines, "vkCreateGraphicsPipelines")?;
            let created = create_pipelines(
                ctx.device,
                ctx.pipeline_cache,
                1,
                &pipeline_info,
                ptr::null(),
                &mut pipeline,
            );
            if let Some(destroy) = lib.destroy_shader_module {
                destroy(ctx.device, vert, ptr::null());
                destroy(ctx.device, frag, ptr::null());
            }
            if created != VK_SUCCESS {
                if let Some(destroy) = lib.destroy_pipeline_layout {
                    destroy(ctx.device, layout, ptr::null());
                }
                if let Some(destroy) = lib.destroy_descriptor_set_layout {
                    destroy(ctx.device, set_layout, ptr::null());
                }
                return Err(super::loader::GpuError::Vk(
                    created,
                    "vkCreateGraphicsPipelines(image)",
                ));
            }
            Ok(Self {
                pipeline,
                layout,
                set_layout,
                device: ctx.device,
                fns: Some(ImagePipeFns {
                    destroy_pipeline: lib.destroy_pipeline,
                    destroy_layout: lib.destroy_pipeline_layout,
                    destroy_set_layout: lib.destroy_descriptor_set_layout,
                }),
            })
        }
    }
}

impl Drop for GpuImagePipeline {
    fn drop(&mut self) {
        // SAFETY: device idled before drop (backend contract).
        // The render pass is borrowed and intentionally not
        // destroyed here.
        unsafe {
            if let Some(fns) = self.fns.take() {
                if !self.pipeline.is_null() {
                    if let Some(destroy) = fns.destroy_pipeline {
                        destroy(self.device, self.pipeline, ptr::null());
                    }
                    self.pipeline = VK_NULL_HANDLE;
                }
                if !self.layout.is_null() {
                    if let Some(destroy) = fns.destroy_layout {
                        destroy(self.device, self.layout, ptr::null());
                    }
                    self.layout = VK_NULL_HANDLE;
                }
                if !self.set_layout.is_null() {
                    if let Some(destroy) = fns.destroy_set_layout {
                        destroy(self.device, self.set_layout, ptr::null());
                    }
                    self.set_layout = VK_NULL_HANDLE;
                }
            }
        }
    }
}

const TEXT_VERT_SPIRV: &[u8] = include_bytes!("../shaders/text.vert.spv");
const TEXT_FRAG_SPIRV: &[u8] = include_bytes!("../shaders/text.frag.spv");

impl GpuImagePipeline {
    /// Text pipeline: subpass 1 of the text render pass,
    /// reading the destination as an input attachment for
    /// gamma-correct blending (blend stages disabled; the
    /// fragment shader composites over the loaded color).
    pub(crate) fn create_text(
        ctx: &VulkanContext,
        render_pass: VkRenderPass,
        stencil: StencilMode,
    ) -> GpuResult<Self> {
        // SAFETY: stack create-infos; modules destroyed after
        // pipeline creation; partial failures unwind in order.
        unsafe {
            let lib = &ctx.lib;
            let bindings = [
                VkDescriptorSetLayoutBinding {
                    binding: 0,
                    descriptor_type: VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT,
                    descriptor_count: 1,
                    stage_flags: VK_SHADER_STAGE_FRAGMENT_BIT,
                    p_immutable_samplers: ptr::null(),
                },
                VkDescriptorSetLayoutBinding {
                    binding: 1,
                    descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                    descriptor_count: 1,
                    stage_flags: VK_SHADER_STAGE_FRAGMENT_BIT,
                    p_immutable_samplers: ptr::null(),
                },
            ];
            let set_layout_info = VkDescriptorSetLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                binding_count: bindings.len() as u32,
                p_bindings: bindings.as_ptr(),
            };
            let mut set_layout: VkDescriptorSetLayout = VK_NULL_HANDLE;
            let create_set_layout = lib.dev(
                &lib.create_descriptor_set_layout,
                "vkCreateDescriptorSetLayout",
            )?;
            check(
                create_set_layout(ctx.device, &set_layout_info, ptr::null(), &mut set_layout),
                "vkCreateDescriptorSetLayout(text)",
            )?;
            let vert = shader_module(ctx, TEXT_VERT_SPIRV, "vkCreateShaderModule(text.vert)")?;
            let frag = match shader_module(ctx, TEXT_FRAG_SPIRV, "vkCreateShaderModule(text.frag)")
            {
                Ok(module) => module,
                Err(error) => {
                    if let Some(destroy) = lib.destroy_shader_module {
                        destroy(ctx.device, vert, ptr::null());
                    }
                    if let Some(destroy) = lib.destroy_descriptor_set_layout {
                        destroy(ctx.device, set_layout, ptr::null());
                    }
                    return Err(error);
                }
            };
            let layout_info = VkPipelineLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                set_layout_count: 1,
                p_set_layouts: &set_layout,
                push_constant_range_count: 0,
                p_push_constant_ranges: ptr::null(),
            };
            let mut layout: VkPipelineLayout = VK_NULL_HANDLE;
            let create_layout = lib.dev(&lib.create_pipeline_layout, "vkCreatePipelineLayout")?;
            if let Err(error) = check(
                create_layout(ctx.device, &layout_info, ptr::null(), &mut layout),
                "vkCreatePipelineLayout(text)",
            ) {
                if let Some(destroy) = lib.destroy_shader_module {
                    destroy(ctx.device, vert, ptr::null());
                    destroy(ctx.device, frag, ptr::null());
                }
                if let Some(destroy) = lib.destroy_descriptor_set_layout {
                    destroy(ctx.device, set_layout, ptr::null());
                }
                return Err(error);
            }
            let entry = c"main".as_ptr();
            let stages = [
                VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    stage: VK_SHADER_STAGE_VERTEX_BIT,
                    module: vert,
                    p_name: entry,
                    p_specialization_info: ptr::null(),
                },
                VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    stage: VK_SHADER_STAGE_FRAGMENT_BIT,
                    module: frag,
                    p_name: entry,
                    p_specialization_info: ptr::null(),
                },
            ];
            let binding_desc = VkVertexInputBindingDescription {
                binding: 0,
                stride: 32,
                input_rate: VK_VERTEX_INPUT_RATE_VERTEX,
            };
            let attribute =
                |location: u32, format: u32, offset: u32| VkVertexInputAttributeDescription {
                    location,
                    binding: 0,
                    format,
                    offset,
                };
            let attributes = [
                attribute(0, VK_FORMAT_R32G32_SFLOAT, 0),
                attribute(1, VK_FORMAT_R32G32_SFLOAT, 8),
                attribute(2, VK_FORMAT_R32G32B32_SFLOAT, 16),
                attribute(3, VK_FORMAT_R32_SFLOAT, 28),
            ];
            let vertex_input = VkPipelineVertexInputStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                vertex_binding_description_count: 1,
                p_vertex_binding_descriptions: &binding_desc,
                vertex_attribute_description_count: attributes.len() as u32,
                p_vertex_attribute_descriptions: attributes.as_ptr(),
            };
            let input_assembly = VkPipelineInputAssemblyStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                topology: VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
                primitive_restart_enable: VK_FALSE,
            };
            let viewport_state = VkPipelineViewportStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                viewport_count: 1,
                p_viewports: ptr::null(),
                scissor_count: 1,
                p_scissors: ptr::null(),
            };
            let rasterization = VkPipelineRasterizationStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                depth_clamp_enable: VK_FALSE,
                rasterizer_discard_enable: VK_FALSE,
                polygon_mode: VK_POLYGON_MODE_FILL,
                cull_mode: VK_CULL_MODE_NONE,
                front_face: VK_FRONT_FACE_COUNTER_CLOCKWISE,
                depth_bias_enable: VK_FALSE,
                depth_bias_constant_factor: 0.0,
                depth_bias_clamp: 0.0,
                depth_bias_slope_factor: 0.0,
                line_width: 1.0,
            };
            let multisample = VkPipelineMultisampleStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                rasterization_samples: VK_SAMPLE_COUNT_1_BIT,
                sample_shading_enable: VK_FALSE,
                min_sample_shading: 1.0,
                p_sample_mask: ptr::null(),
                alpha_to_coverage_enable: VK_FALSE,
                alpha_to_one_enable: VK_FALSE,
            };
            // Blend disabled: the fragment shader composites
            // over the loaded destination itself (gamma).
            let blend_attachment = VkPipelineColorBlendAttachmentState {
                blend_enable: VK_FALSE,
                src_color_blend_factor: VK_BLEND_FACTOR_ONE,
                dst_color_blend_factor: VK_BLEND_FACTOR_ZERO,
                color_blend_op: VK_BLEND_OP_ADD,
                src_alpha_blend_factor: VK_BLEND_FACTOR_ONE,
                dst_alpha_blend_factor: VK_BLEND_FACTOR_ZERO,
                alpha_blend_op: VK_BLEND_OP_ADD,
                color_write_mask: VK_COLOR_COMPONENT_RED_BIT
                    | VK_COLOR_COMPONENT_GREEN_BIT
                    | VK_COLOR_COMPONENT_BLUE_BIT
                    | VK_COLOR_COMPONENT_ALPHA_BIT,
            };
            let color_blend = VkPipelineColorBlendStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                logic_op_enable: VK_FALSE,
                logic_op: 0,
                attachment_count: 1,
                p_attachments: &blend_attachment,
                blend_constants: [0.0; 4],
            };
            let mut dynamic_states = vec![VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR];
            if stencil != StencilMode::Disabled {
                dynamic_states.push(VK_DYNAMIC_STATE_STENCIL_REFERENCE);
            }
            let dynamic_state = VkPipelineDynamicStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                dynamic_state_count: dynamic_states.len() as u32,
                p_dynamic_states: dynamic_states.as_ptr(),
            };
            let ds_state = depth_stencil_state(stencil);
            let pipeline_info = VkGraphicsPipelineCreateInfo {
                s_type: VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage_count: stages.len() as u32,
                p_stages: stages.as_ptr(),
                p_vertex_input_state: &vertex_input,
                p_input_assembly_state: &input_assembly,
                p_tessellation_state: ptr::null(),
                p_viewport_state: &viewport_state,
                p_rasterization_state: &rasterization,
                p_multisample_state: &multisample,
                p_depth_stencil_state: &ds_state,
                p_color_blend_state: &color_blend,
                p_dynamic_state: &dynamic_state,
                layout,
                render_pass,
                subpass: 1,
                base_pipeline_handle: VK_NULL_HANDLE,
                base_pipeline_index: -1,
            };
            let mut pipeline: VkPipeline = VK_NULL_HANDLE;
            let create_pipelines =
                lib.dev(&lib.create_graphics_pipelines, "vkCreateGraphicsPipelines")?;
            let created = create_pipelines(
                ctx.device,
                ctx.pipeline_cache,
                1,
                &pipeline_info,
                ptr::null(),
                &mut pipeline,
            );
            if let Some(destroy) = lib.destroy_shader_module {
                destroy(ctx.device, vert, ptr::null());
                destroy(ctx.device, frag, ptr::null());
            }
            if created != VK_SUCCESS {
                if let Some(destroy) = lib.destroy_pipeline_layout {
                    destroy(ctx.device, layout, ptr::null());
                }
                if let Some(destroy) = lib.destroy_descriptor_set_layout {
                    destroy(ctx.device, set_layout, ptr::null());
                }
                return Err(super::loader::GpuError::Vk(
                    created,
                    "vkCreateGraphicsPipelines(text)",
                ));
            }
            Ok(Self {
                pipeline,
                layout,
                set_layout,
                device: ctx.device,
                fns: Some(ImagePipeFns {
                    destroy_pipeline: lib.destroy_pipeline,
                    destroy_layout: lib.destroy_pipeline_layout,
                    destroy_set_layout: lib.destroy_descriptor_set_layout,
                }),
            })
        }
    }
}

const VECTOR_VERT_SPIRV: &[u8] = include_bytes!("../shaders/vector.vert.spv");
const VECTOR_FRAG_SPIRV: &[u8] = include_bytes!("../shaders/vector.frag.spv");

impl GpuImagePipeline {
    /// Vector-path pipeline (subpass 0): samples the
    /// coverage-mask texture at binding 0 and evaluates the
    /// paint brush per fragment; fixed-function encoded
    /// SourceOver blending matches the CPU surface blend.
    pub(crate) fn create_vector(
        ctx: &VulkanContext,
        render_pass: VkRenderPass,
        stencil: StencilMode,
    ) -> GpuResult<Self> {
        // SAFETY: stack create-infos; modules destroyed after
        // pipeline creation; partial failures unwind in order.
        unsafe {
            let lib = &ctx.lib;
            let binding = VkDescriptorSetLayoutBinding {
                binding: 0,
                descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                descriptor_count: 1,
                stage_flags: VK_SHADER_STAGE_FRAGMENT_BIT,
                p_immutable_samplers: ptr::null(),
            };
            let set_layout_info = VkDescriptorSetLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                binding_count: 1,
                p_bindings: &binding,
            };
            let mut set_layout: VkDescriptorSetLayout = VK_NULL_HANDLE;
            let create_set_layout = lib.dev(
                &lib.create_descriptor_set_layout,
                "vkCreateDescriptorSetLayout",
            )?;
            check(
                create_set_layout(ctx.device, &set_layout_info, ptr::null(), &mut set_layout),
                "vkCreateDescriptorSetLayout(vector)",
            )?;
            let vert = shader_module(ctx, VECTOR_VERT_SPIRV, "vkCreateShaderModule(vector.vert)")?;
            let frag =
                match shader_module(ctx, VECTOR_FRAG_SPIRV, "vkCreateShaderModule(vector.frag)") {
                    Ok(module) => module,
                    Err(error) => {
                        if let Some(destroy) = lib.destroy_shader_module {
                            destroy(ctx.device, vert, ptr::null());
                        }
                        if let Some(destroy) = lib.destroy_descriptor_set_layout {
                            destroy(ctx.device, set_layout, ptr::null());
                        }
                        return Err(error);
                    }
                };
            let layout_info = VkPipelineLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                set_layout_count: 1,
                p_set_layouts: &set_layout,
                push_constant_range_count: 0,
                p_push_constant_ranges: ptr::null(),
            };
            let mut layout: VkPipelineLayout = VK_NULL_HANDLE;
            let create_layout = lib.dev(&lib.create_pipeline_layout, "vkCreatePipelineLayout")?;
            if let Err(error) = check(
                create_layout(ctx.device, &layout_info, ptr::null(), &mut layout),
                "vkCreatePipelineLayout(vector)",
            ) {
                if let Some(destroy) = lib.destroy_shader_module {
                    destroy(ctx.device, vert, ptr::null());
                    destroy(ctx.device, frag, ptr::null());
                }
                if let Some(destroy) = lib.destroy_descriptor_set_layout {
                    destroy(ctx.device, set_layout, ptr::null());
                }
                return Err(error);
            }
            let entry = c"main".as_ptr();
            let stages = [
                VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    stage: VK_SHADER_STAGE_VERTEX_BIT,
                    module: vert,
                    p_name: entry,
                    p_specialization_info: ptr::null(),
                },
                VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    stage: VK_SHADER_STAGE_FRAGMENT_BIT,
                    module: frag,
                    p_name: entry,
                    p_specialization_info: ptr::null(),
                },
            ];
            let binding_desc = VkVertexInputBindingDescription {
                binding: 0,
                stride: 224,
                input_rate: VK_VERTEX_INPUT_RATE_VERTEX,
            };
            let attribute =
                |location: u32, format: u32, offset: u32| VkVertexInputAttributeDescription {
                    location,
                    binding: 0,
                    format,
                    offset,
                };
            let mut attributes = vec![
                attribute(0, VK_FORMAT_R32G32_SFLOAT, 0),
                attribute(1, VK_FORMAT_R32G32_SFLOAT, 8),
                attribute(2, VK_FORMAT_R32G32_SFLOAT, 16),
                attribute(3, VK_FORMAT_R32G32_SFLOAT, 24),
                attribute(4, VK_FORMAT_R32G32_SFLOAT, 32),
                attribute(5, VK_FORMAT_R32G32_SFLOAT, 40),
                attribute(6, VK_FORMAT_R32_SFLOAT, 48),
                attribute(7, VK_FORMAT_R32_SFLOAT, 52),
            ];
            for i in 0..8u32 {
                attributes.push(attribute(8 + i, VK_FORMAT_R32G32B32A32_SFLOAT, 56 + i * 16));
            }
            attributes.push(attribute(16, VK_FORMAT_R32G32B32A32_SFLOAT, 184));
            attributes.push(attribute(17, VK_FORMAT_R32G32B32A32_SFLOAT, 200));
            attributes.push(attribute(18, VK_FORMAT_R32_SFLOAT, 216));
            let vertex_input = VkPipelineVertexInputStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                vertex_binding_description_count: 1,
                p_vertex_binding_descriptions: &binding_desc,
                vertex_attribute_description_count: attributes.len() as u32,
                p_vertex_attribute_descriptions: attributes.as_ptr(),
            };
            let input_assembly = VkPipelineInputAssemblyStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                topology: VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
                primitive_restart_enable: VK_FALSE,
            };
            let viewport_state = VkPipelineViewportStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                viewport_count: 1,
                p_viewports: ptr::null(),
                scissor_count: 1,
                p_scissors: ptr::null(),
            };
            let rasterization = VkPipelineRasterizationStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                depth_clamp_enable: VK_FALSE,
                rasterizer_discard_enable: VK_FALSE,
                polygon_mode: VK_POLYGON_MODE_FILL,
                cull_mode: VK_CULL_MODE_NONE,
                front_face: VK_FRONT_FACE_COUNTER_CLOCKWISE,
                depth_bias_enable: VK_FALSE,
                depth_bias_constant_factor: 0.0,
                depth_bias_clamp: 0.0,
                depth_bias_slope_factor: 0.0,
                line_width: 1.0,
            };
            let multisample = VkPipelineMultisampleStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                rasterization_samples: VK_SAMPLE_COUNT_1_BIT,
                sample_shading_enable: VK_FALSE,
                min_sample_shading: 1.0,
                p_sample_mask: ptr::null(),
                alpha_to_coverage_enable: VK_FALSE,
                alpha_to_one_enable: VK_FALSE,
            };
            let blend_attachment = VkPipelineColorBlendAttachmentState {
                blend_enable: VK_TRUE,
                src_color_blend_factor: VK_BLEND_FACTOR_SRC_ALPHA,
                dst_color_blend_factor: VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
                color_blend_op: VK_BLEND_OP_ADD,
                src_alpha_blend_factor: VK_BLEND_FACTOR_ONE,
                dst_alpha_blend_factor: VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
                alpha_blend_op: VK_BLEND_OP_ADD,
                color_write_mask: VK_COLOR_COMPONENT_RED_BIT
                    | VK_COLOR_COMPONENT_GREEN_BIT
                    | VK_COLOR_COMPONENT_BLUE_BIT
                    | VK_COLOR_COMPONENT_ALPHA_BIT,
            };
            let color_blend = VkPipelineColorBlendStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                logic_op_enable: VK_FALSE,
                logic_op: 0,
                attachment_count: 1,
                p_attachments: &blend_attachment,
                blend_constants: [0.0; 4],
            };
            let mut dynamic_states = vec![VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR];
            if stencil != StencilMode::Disabled {
                dynamic_states.push(VK_DYNAMIC_STATE_STENCIL_REFERENCE);
            }
            let dynamic_state = VkPipelineDynamicStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                dynamic_state_count: dynamic_states.len() as u32,
                p_dynamic_states: dynamic_states.as_ptr(),
            };
            let ds_state = depth_stencil_state(stencil);
            let pipeline_info = VkGraphicsPipelineCreateInfo {
                s_type: VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage_count: stages.len() as u32,
                p_stages: stages.as_ptr(),
                p_vertex_input_state: &vertex_input,
                p_input_assembly_state: &input_assembly,
                p_tessellation_state: ptr::null(),
                p_viewport_state: &viewport_state,
                p_rasterization_state: &rasterization,
                p_multisample_state: &multisample,
                p_depth_stencil_state: &ds_state,
                p_color_blend_state: &color_blend,
                p_dynamic_state: &dynamic_state,
                layout,
                render_pass,
                subpass: 0,
                base_pipeline_handle: VK_NULL_HANDLE,
                base_pipeline_index: -1,
            };
            let mut pipeline: VkPipeline = VK_NULL_HANDLE;
            let create_pipelines =
                lib.dev(&lib.create_graphics_pipelines, "vkCreateGraphicsPipelines")?;
            let created = create_pipelines(
                ctx.device,
                ctx.pipeline_cache,
                1,
                &pipeline_info,
                ptr::null(),
                &mut pipeline,
            );
            if let Some(destroy) = lib.destroy_shader_module {
                destroy(ctx.device, vert, ptr::null());
                destroy(ctx.device, frag, ptr::null());
            }
            if created != VK_SUCCESS {
                if let Some(destroy) = lib.destroy_pipeline_layout {
                    destroy(ctx.device, layout, ptr::null());
                }
                if let Some(destroy) = lib.destroy_descriptor_set_layout {
                    destroy(ctx.device, set_layout, ptr::null());
                }
                return Err(super::loader::GpuError::Vk(
                    created,
                    "vkCreateGraphicsPipelines(vector)",
                ));
            }
            Ok(Self {
                pipeline,
                layout,
                set_layout,
                device: ctx.device,
                fns: Some(ImagePipeFns {
                    destroy_pipeline: lib.destroy_pipeline,
                    destroy_layout: lib.destroy_pipeline_layout,
                    destroy_set_layout: lib.destroy_descriptor_set_layout,
                }),
            })
        }
    }
}

const CLIP_VERT_SPIRV: &[u8] = include_bytes!("../shaders/clip.vert.spv");
const CLIP_FRAG_SPIRV: &[u8] = include_bytes!("../shaders/clip.frag.spv");

impl GpuImagePipeline {
    /// Transformed-clip writer pipeline (subpass 0): draws
    /// a quad with color writes masked off; the stencil ops
    /// in `depth_stencil_state` (increment on push,
    /// decrement on pop) are the only effect.
    pub(crate) fn create_clip(
        ctx: &VulkanContext,
        render_pass: VkRenderPass,
        stencil: StencilMode,
    ) -> GpuResult<Self> {
        // SAFETY: stack create-infos; modules destroyed after
        // pipeline creation; partial failures unwind in order.
        unsafe {
            let lib = &ctx.lib;
            let vert = shader_module(ctx, CLIP_VERT_SPIRV, "vkCreateShaderModule(clip.vert)")?;
            let frag = match shader_module(ctx, CLIP_FRAG_SPIRV, "vkCreateShaderModule(clip.frag)")
            {
                Ok(module) => module,
                Err(error) => {
                    if let Some(destroy) = lib.destroy_shader_module {
                        destroy(ctx.device, vert, ptr::null());
                    }
                    return Err(error);
                }
            };
            let layout_info = VkPipelineLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                set_layout_count: 0,
                p_set_layouts: ptr::null(),
                push_constant_range_count: 0,
                p_push_constant_ranges: ptr::null(),
            };
            let mut layout: VkPipelineLayout = VK_NULL_HANDLE;
            let create_layout = lib.dev(&lib.create_pipeline_layout, "vkCreatePipelineLayout")?;
            if let Err(error) = check(
                create_layout(ctx.device, &layout_info, ptr::null(), &mut layout),
                "vkCreatePipelineLayout(clip)",
            ) {
                if let Some(destroy) = lib.destroy_shader_module {
                    destroy(ctx.device, vert, ptr::null());
                    destroy(ctx.device, frag, ptr::null());
                }
                return Err(error);
            }
            let entry = c"main".as_ptr();
            let stages = [
                VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    stage: VK_SHADER_STAGE_VERTEX_BIT,
                    module: vert,
                    p_name: entry,
                    p_specialization_info: ptr::null(),
                },
                VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    stage: VK_SHADER_STAGE_FRAGMENT_BIT,
                    module: frag,
                    p_name: entry,
                    p_specialization_info: ptr::null(),
                },
            ];
            let binding_desc = VkVertexInputBindingDescription {
                binding: 0,
                stride: 8,
                input_rate: VK_VERTEX_INPUT_RATE_VERTEX,
            };
            let attributes = [VkVertexInputAttributeDescription {
                location: 0,
                binding: 0,
                format: VK_FORMAT_R32G32_SFLOAT,
                offset: 0,
            }];
            let vertex_input = VkPipelineVertexInputStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                vertex_binding_description_count: 1,
                p_vertex_binding_descriptions: &binding_desc,
                vertex_attribute_description_count: attributes.len() as u32,
                p_vertex_attribute_descriptions: attributes.as_ptr(),
            };
            let input_assembly = VkPipelineInputAssemblyStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                topology: VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
                primitive_restart_enable: VK_FALSE,
            };
            let viewport_state = VkPipelineViewportStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                viewport_count: 1,
                p_viewports: ptr::null(),
                scissor_count: 1,
                p_scissors: ptr::null(),
            };
            let rasterization = VkPipelineRasterizationStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                depth_clamp_enable: VK_FALSE,
                rasterizer_discard_enable: VK_FALSE,
                polygon_mode: VK_POLYGON_MODE_FILL,
                cull_mode: VK_CULL_MODE_NONE,
                front_face: VK_FRONT_FACE_COUNTER_CLOCKWISE,
                depth_bias_enable: VK_FALSE,
                depth_bias_constant_factor: 0.0,
                depth_bias_clamp: 0.0,
                depth_bias_slope_factor: 0.0,
                line_width: 1.0,
            };
            let multisample = VkPipelineMultisampleStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                rasterization_samples: VK_SAMPLE_COUNT_1_BIT,
                sample_shading_enable: VK_FALSE,
                min_sample_shading: 1.0,
                p_sample_mask: ptr::null(),
                alpha_to_coverage_enable: VK_FALSE,
                alpha_to_one_enable: VK_FALSE,
            };
            // No color writes: stencil ops are the effect.
            let blend_attachment = VkPipelineColorBlendAttachmentState {
                blend_enable: VK_FALSE,
                src_color_blend_factor: VK_BLEND_FACTOR_ONE,
                dst_color_blend_factor: VK_BLEND_FACTOR_ZERO,
                color_blend_op: VK_BLEND_OP_ADD,
                src_alpha_blend_factor: VK_BLEND_FACTOR_ONE,
                dst_alpha_blend_factor: VK_BLEND_FACTOR_ZERO,
                alpha_blend_op: VK_BLEND_OP_ADD,
                color_write_mask: 0,
            };
            let color_blend = VkPipelineColorBlendStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                logic_op_enable: VK_FALSE,
                logic_op: 0,
                attachment_count: 1,
                p_attachments: &blend_attachment,
                blend_constants: [0.0; 4],
            };
            let dynamic_states = [VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR];
            let dynamic_state = VkPipelineDynamicStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                dynamic_state_count: dynamic_states.len() as u32,
                p_dynamic_states: dynamic_states.as_ptr(),
            };
            let ds_state = depth_stencil_state(stencil);
            let pipeline_info = VkGraphicsPipelineCreateInfo {
                s_type: VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage_count: stages.len() as u32,
                p_stages: stages.as_ptr(),
                p_vertex_input_state: &vertex_input,
                p_input_assembly_state: &input_assembly,
                p_tessellation_state: ptr::null(),
                p_viewport_state: &viewport_state,
                p_rasterization_state: &rasterization,
                p_multisample_state: &multisample,
                p_depth_stencil_state: &ds_state,
                p_color_blend_state: &color_blend,
                p_dynamic_state: &dynamic_state,
                layout,
                render_pass,
                subpass: 0,
                base_pipeline_handle: VK_NULL_HANDLE,
                base_pipeline_index: -1,
            };
            let mut pipeline: VkPipeline = VK_NULL_HANDLE;
            let create_pipelines =
                lib.dev(&lib.create_graphics_pipelines, "vkCreateGraphicsPipelines")?;
            let created = create_pipelines(
                ctx.device,
                ctx.pipeline_cache,
                1,
                &pipeline_info,
                ptr::null(),
                &mut pipeline,
            );
            if let Some(destroy) = lib.destroy_shader_module {
                destroy(ctx.device, vert, ptr::null());
                destroy(ctx.device, frag, ptr::null());
            }
            if created != VK_SUCCESS {
                if let Some(destroy) = lib.destroy_pipeline_layout {
                    destroy(ctx.device, layout, ptr::null());
                }
                return Err(super::loader::GpuError::Vk(
                    created,
                    "vkCreateGraphicsPipelines(clip)",
                ));
            }
            Ok(Self {
                pipeline,
                layout,
                set_layout: VK_NULL_HANDLE,
                device: ctx.device,
                fns: Some(ImagePipeFns {
                    destroy_pipeline: lib.destroy_pipeline,
                    destroy_layout: lib.destroy_pipeline_layout,
                    destroy_set_layout: lib.destroy_descriptor_set_layout,
                }),
            })
        }
    }
}

const QUAD_VERT_SPIRV: &[u8] = include_bytes!("../shaders/quad.vert.spv");
const BLUR_FRAG_SPIRV: &[u8] = include_bytes!("../shaders/blur.frag.spv");
const COMPOSITE_FRAG_SPIRV: &[u8] = include_bytes!("../shaders/composite.frag.spv");
const BLEND_FRAG_SPIRV: &[u8] = include_bytes!("../shaders/blend.frag.spv");
const TINT_FRAG_SPIRV: &[u8] = include_bytes!("../shaders/tint.frag.spv");
const SHADOW_EXTRACT_FRAG_SPIRV: &[u8] = include_bytes!("../shaders/shadow_extract.frag.spv");
const SHADOW_ANALYTIC_FRAG_SPIRV: &[u8] = include_bytes!("../shaders/shadow_analytic.frag.spv");
const MASK_GRAD_FRAG_SPIRV: &[u8] = include_bytes!("../shaders/mask_grad.frag.spv");
const MASK_RASTER_FRAG_SPIRV: &[u8] = include_bytes!("../shaders/mask_raster.frag.spv");
const VECTOR_BLEND_VERT_SPIRV: &[u8] = include_bytes!("../shaders/vector_blend.vert.spv");
const VECTOR_BLEND_FRAG_SPIRV: &[u8] = include_bytes!("../shaders/vector_blend.frag.spv");

/// Fixed-function blending kinds for effect pipelines.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum QuadBlend {
    /// No blending (shader output replaces destination).
    Disabled,
    /// Premultiplied SourceOver: ONE / ONE_MINUS_SRC_ALPHA.
    PremultSourceOver,
    /// Straight-alpha SourceOver: SRC_ALPHA / ONE_MINUS_SRC_ALPHA.
    StraightSourceOver,
}

/// Quad vertex layout (18 floats): see quad.vert.
const QUAD_ATTRS: [(u32, u32, u32); 6] = [
    (0, VK_FORMAT_R32G32_SFLOAT, 0),
    (1, VK_FORMAT_R32G32_SFLOAT, 8),
    (2, VK_FORMAT_R32G32_SFLOAT, 16),
    (3, VK_FORMAT_R32G32B32A32_SFLOAT, 24),
    (4, VK_FORMAT_R32G32B32A32_SFLOAT, 40),
    (5, VK_FORMAT_R32G32B32A32_SFLOAT, 56),
];

fn vector_attributes() -> Vec<(u32, u32, u32)> {
    let mut attrs = vec![
        (0, VK_FORMAT_R32G32_SFLOAT, 0),
        (1, VK_FORMAT_R32G32_SFLOAT, 8),
        (2, VK_FORMAT_R32G32_SFLOAT, 16),
        (3, VK_FORMAT_R32G32_SFLOAT, 24),
        (4, VK_FORMAT_R32G32_SFLOAT, 32),
        (5, VK_FORMAT_R32G32_SFLOAT, 40),
        (6, VK_FORMAT_R32_SFLOAT, 48),
        (7, VK_FORMAT_R32_SFLOAT, 52),
    ];
    for i in 0..8u32 {
        attrs.push((8 + i, VK_FORMAT_R32G32B32A32_SFLOAT, 56 + i * 16));
    }
    attrs.push((16, VK_FORMAT_R32G32B32A32_SFLOAT, 184));
    attrs.push((17, VK_FORMAT_R32G32B32A32_SFLOAT, 200));
    attrs.push((18, VK_FORMAT_R32_SFLOAT, 216));
    attrs
}

fn vector_blend_attributes() -> Vec<(u32, u32, u32)> {
    let mut attrs = vector_attributes();
    attrs.push((19, VK_FORMAT_R32_SFLOAT, 224));
    attrs.push((20, VK_FORMAT_R32G32B32A32_SFLOAT, 228));
    attrs
}

impl GpuImagePipeline {
    /// Generic effect-pipeline creator (Phase 05D): one
    /// descriptor set layout from `bindings`
    /// (binding, descriptor type) pairs in fragment stage,
    /// or no sets when empty.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_quad_pipeline(
        ctx: &VulkanContext,
        render_pass: VkRenderPass,
        subpass: u32,
        stencil: StencilMode,
        blend: QuadBlend,
        bindings: &[(u32, u32)],
        vert_spv: &[u8],
        frag_spv: &[u8],
        stride: u32,
        attributes: &[(u32, u32, u32)],
        label: &'static str,
    ) -> GpuResult<Self> {
        // SAFETY: stack create-infos; modules destroyed after
        // pipeline creation; partial failures unwind in order.
        unsafe {
            let lib = &ctx.lib;
            let mut set_layout: VkDescriptorSetLayout = VK_NULL_HANDLE;
            if !bindings.is_empty() {
                let layout_bindings: Vec<VkDescriptorSetLayoutBinding> = bindings
                    .iter()
                    .map(|&(binding, ty)| VkDescriptorSetLayoutBinding {
                        binding,
                        descriptor_type: ty,
                        descriptor_count: 1,
                        stage_flags: VK_SHADER_STAGE_FRAGMENT_BIT,
                        p_immutable_samplers: ptr::null(),
                    })
                    .collect();
                let set_layout_info = VkDescriptorSetLayoutCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    binding_count: layout_bindings.len() as u32,
                    p_bindings: layout_bindings.as_ptr(),
                };
                let create_set_layout = lib.dev(
                    &lib.create_descriptor_set_layout,
                    "vkCreateDescriptorSetLayout",
                )?;
                check(
                    create_set_layout(ctx.device, &set_layout_info, ptr::null(), &mut set_layout),
                    "vkCreateDescriptorSetLayout(effect)",
                )?;
            }
            let vert = match shader_module(ctx, vert_spv, "vkCreateShaderModule(effect.vert)") {
                Ok(module) => module,
                Err(error) => {
                    if !set_layout.is_null()
                        && let Some(destroy) = lib.destroy_descriptor_set_layout
                    {
                        destroy(ctx.device, set_layout, ptr::null());
                    }
                    return Err(error);
                }
            };
            let frag = match shader_module(ctx, frag_spv, "vkCreateShaderModule(effect.frag)") {
                Ok(module) => module,
                Err(error) => {
                    if let Some(destroy) = lib.destroy_shader_module {
                        destroy(ctx.device, vert, ptr::null());
                    }
                    if !set_layout.is_null()
                        && let Some(destroy) = lib.destroy_descriptor_set_layout
                    {
                        destroy(ctx.device, set_layout, ptr::null());
                    }
                    return Err(error);
                }
            };
            let layout_info = VkPipelineLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                set_layout_count: if set_layout.is_null() { 0 } else { 1 },
                p_set_layouts: if set_layout.is_null() {
                    ptr::null()
                } else {
                    &set_layout
                },
                push_constant_range_count: 0,
                p_push_constant_ranges: ptr::null(),
            };
            let mut layout: VkPipelineLayout = VK_NULL_HANDLE;
            let create_layout = lib.dev(&lib.create_pipeline_layout, "vkCreatePipelineLayout")?;
            if let Err(error) = check(
                create_layout(ctx.device, &layout_info, ptr::null(), &mut layout),
                "vkCreatePipelineLayout(effect)",
            ) {
                if let Some(destroy) = lib.destroy_shader_module {
                    destroy(ctx.device, vert, ptr::null());
                    destroy(ctx.device, frag, ptr::null());
                }
                if !set_layout.is_null()
                    && let Some(destroy) = lib.destroy_descriptor_set_layout
                {
                    destroy(ctx.device, set_layout, ptr::null());
                }
                return Err(error);
            }
            let entry = c"main".as_ptr();
            let stages = [
                VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    stage: VK_SHADER_STAGE_VERTEX_BIT,
                    module: vert,
                    p_name: entry,
                    p_specialization_info: ptr::null(),
                },
                VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    stage: VK_SHADER_STAGE_FRAGMENT_BIT,
                    module: frag,
                    p_name: entry,
                    p_specialization_info: ptr::null(),
                },
            ];
            let binding_desc = VkVertexInputBindingDescription {
                binding: 0,
                stride,
                input_rate: VK_VERTEX_INPUT_RATE_VERTEX,
            };
            let attr_descs: Vec<VkVertexInputAttributeDescription> = attributes
                .iter()
                .map(
                    |&(location, format, offset)| VkVertexInputAttributeDescription {
                        location,
                        binding: 0,
                        format,
                        offset,
                    },
                )
                .collect();
            let vertex_input = VkPipelineVertexInputStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                vertex_binding_description_count: 1,
                p_vertex_binding_descriptions: &binding_desc,
                vertex_attribute_description_count: attr_descs.len() as u32,
                p_vertex_attribute_descriptions: attr_descs.as_ptr(),
            };
            let input_assembly = VkPipelineInputAssemblyStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                topology: VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
                primitive_restart_enable: VK_FALSE,
            };
            let viewport_state = VkPipelineViewportStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                viewport_count: 1,
                p_viewports: ptr::null(),
                scissor_count: 1,
                p_scissors: ptr::null(),
            };
            let rasterization = VkPipelineRasterizationStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                depth_clamp_enable: VK_FALSE,
                rasterizer_discard_enable: VK_FALSE,
                polygon_mode: VK_POLYGON_MODE_FILL,
                cull_mode: VK_CULL_MODE_NONE,
                front_face: VK_FRONT_FACE_COUNTER_CLOCKWISE,
                depth_bias_enable: VK_FALSE,
                depth_bias_constant_factor: 0.0,
                depth_bias_clamp: 0.0,
                depth_bias_slope_factor: 0.0,
                line_width: 1.0,
            };
            let multisample = VkPipelineMultisampleStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                rasterization_samples: VK_SAMPLE_COUNT_1_BIT,
                sample_shading_enable: VK_FALSE,
                min_sample_shading: 1.0,
                p_sample_mask: ptr::null(),
                alpha_to_coverage_enable: VK_FALSE,
                alpha_to_one_enable: VK_FALSE,
            };
            let (blend_enable, src_c, dst_c, src_a) = match blend {
                QuadBlend::Disabled => (
                    VK_FALSE,
                    VK_BLEND_FACTOR_ONE,
                    VK_BLEND_FACTOR_ZERO,
                    VK_BLEND_FACTOR_ONE,
                ),
                QuadBlend::PremultSourceOver => (
                    VK_TRUE,
                    VK_BLEND_FACTOR_ONE,
                    VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
                    VK_BLEND_FACTOR_ONE,
                ),
                QuadBlend::StraightSourceOver => (
                    VK_TRUE,
                    VK_BLEND_FACTOR_SRC_ALPHA,
                    VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
                    VK_BLEND_FACTOR_ONE,
                ),
            };
            let blend_attachment = VkPipelineColorBlendAttachmentState {
                blend_enable,
                src_color_blend_factor: src_c,
                dst_color_blend_factor: dst_c,
                color_blend_op: VK_BLEND_OP_ADD,
                src_alpha_blend_factor: src_a,
                dst_alpha_blend_factor: VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
                alpha_blend_op: VK_BLEND_OP_ADD,
                color_write_mask: VK_COLOR_COMPONENT_RED_BIT
                    | VK_COLOR_COMPONENT_GREEN_BIT
                    | VK_COLOR_COMPONENT_BLUE_BIT
                    | VK_COLOR_COMPONENT_ALPHA_BIT,
            };
            let color_blend = VkPipelineColorBlendStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                logic_op_enable: VK_FALSE,
                logic_op: 0,
                attachment_count: 1,
                p_attachments: &blend_attachment,
                blend_constants: [0.0; 4],
            };
            let mut dynamic_states = vec![VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR];
            if stencil != StencilMode::Disabled {
                dynamic_states.push(VK_DYNAMIC_STATE_STENCIL_REFERENCE);
            }
            let dynamic_state = VkPipelineDynamicStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                dynamic_state_count: dynamic_states.len() as u32,
                p_dynamic_states: dynamic_states.as_ptr(),
            };
            let ds_state = depth_stencil_state(stencil);
            let pipeline_info = VkGraphicsPipelineCreateInfo {
                s_type: VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage_count: stages.len() as u32,
                p_stages: stages.as_ptr(),
                p_vertex_input_state: &vertex_input,
                p_input_assembly_state: &input_assembly,
                p_tessellation_state: ptr::null(),
                p_viewport_state: &viewport_state,
                p_rasterization_state: &rasterization,
                p_multisample_state: &multisample,
                p_depth_stencil_state: &ds_state,
                p_color_blend_state: &color_blend,
                p_dynamic_state: &dynamic_state,
                layout,
                render_pass,
                subpass,
                base_pipeline_handle: VK_NULL_HANDLE,
                base_pipeline_index: -1,
            };
            let mut pipeline: VkPipeline = VK_NULL_HANDLE;
            let create_pipelines =
                lib.dev(&lib.create_graphics_pipelines, "vkCreateGraphicsPipelines")?;
            let created = create_pipelines(
                ctx.device,
                ctx.pipeline_cache,
                1,
                &pipeline_info,
                ptr::null(),
                &mut pipeline,
            );
            if let Some(destroy) = lib.destroy_shader_module {
                destroy(ctx.device, vert, ptr::null());
                destroy(ctx.device, frag, ptr::null());
            }
            if created != VK_SUCCESS {
                if let Some(destroy) = lib.destroy_pipeline_layout {
                    destroy(ctx.device, layout, ptr::null());
                }
                if !set_layout.is_null()
                    && let Some(destroy) = lib.destroy_descriptor_set_layout
                {
                    destroy(ctx.device, set_layout, ptr::null());
                }
                return Err(super::loader::GpuError::Vk(created, label));
            }
            Ok(Self {
                pipeline,
                layout,
                set_layout,
                device: ctx.device,
                fns: Some(ImagePipeFns {
                    destroy_pipeline: lib.destroy_pipeline,
                    destroy_layout: lib.destroy_pipeline_layout,
                    destroy_set_layout: lib.destroy_descriptor_set_layout,
                }),
            })
        }
    }

    pub(crate) fn create_blur(ctx: &VulkanContext, render_pass: VkRenderPass) -> GpuResult<Self> {
        Self::create_quad_pipeline(
            ctx,
            render_pass,
            0,
            StencilMode::Disabled,
            QuadBlend::Disabled,
            &[(0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER)],
            QUAD_VERT_SPIRV,
            BLUR_FRAG_SPIRV,
            72,
            &QUAD_ATTRS,
            "vkCreateGraphicsPipelines(blur)",
        )
    }

    pub(crate) fn create_composite(
        ctx: &VulkanContext,
        render_pass: VkRenderPass,
        stencil: StencilMode,
    ) -> GpuResult<Self> {
        Self::create_quad_pipeline(
            ctx,
            render_pass,
            0,
            stencil,
            QuadBlend::PremultSourceOver,
            &[(0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER)],
            QUAD_VERT_SPIRV,
            COMPOSITE_FRAG_SPIRV,
            72,
            &QUAD_ATTRS,
            "vkCreateGraphicsPipelines(composite)",
        )
    }

    pub(crate) fn create_blend(
        ctx: &VulkanContext,
        render_pass_text: VkRenderPass,
        stencil: StencilMode,
    ) -> GpuResult<Self> {
        Self::create_quad_pipeline(
            ctx,
            render_pass_text,
            1,
            stencil,
            QuadBlend::Disabled,
            &[
                (0, VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT),
                (1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER),
            ],
            QUAD_VERT_SPIRV,
            BLEND_FRAG_SPIRV,
            72,
            &QUAD_ATTRS,
            "vkCreateGraphicsPipelines(blend)",
        )
    }

    pub(crate) fn create_tint(
        ctx: &VulkanContext,
        render_pass: VkRenderPass,
        stencil: StencilMode,
    ) -> GpuResult<Self> {
        Self::create_quad_pipeline(
            ctx,
            render_pass,
            0,
            stencil,
            QuadBlend::PremultSourceOver,
            &[(0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER)],
            QUAD_VERT_SPIRV,
            TINT_FRAG_SPIRV,
            72,
            &QUAD_ATTRS,
            "vkCreateGraphicsPipelines(tint)",
        )
    }

    pub(crate) fn create_shadow_extract(
        ctx: &VulkanContext,
        render_pass: VkRenderPass,
    ) -> GpuResult<Self> {
        Self::create_quad_pipeline(
            ctx,
            render_pass,
            0,
            StencilMode::Disabled,
            QuadBlend::Disabled,
            &[(0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER)],
            QUAD_VERT_SPIRV,
            SHADOW_EXTRACT_FRAG_SPIRV,
            72,
            &QUAD_ATTRS,
            "vkCreateGraphicsPipelines(shadow-extract)",
        )
    }

    pub(crate) fn create_shadow_analytic(
        ctx: &VulkanContext,
        render_pass: VkRenderPass,
        stencil: StencilMode,
    ) -> GpuResult<Self> {
        Self::create_quad_pipeline(
            ctx,
            render_pass,
            0,
            stencil,
            QuadBlend::StraightSourceOver,
            &[],
            QUAD_VERT_SPIRV,
            SHADOW_ANALYTIC_FRAG_SPIRV,
            72,
            &QUAD_ATTRS,
            "vkCreateGraphicsPipelines(shadow-analytic)",
        )
    }

    pub(crate) fn create_mask_grad(
        ctx: &VulkanContext,
        render_pass: VkRenderPass,
    ) -> GpuResult<Self> {
        Self::create_quad_pipeline(
            ctx,
            render_pass,
            0,
            StencilMode::Disabled,
            QuadBlend::Disabled,
            &[(0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER)],
            VECTOR_VERT_SPIRV,
            MASK_GRAD_FRAG_SPIRV,
            224,
            &vector_attributes(),
            "vkCreateGraphicsPipelines(mask-grad)",
        )
    }

    pub(crate) fn create_mask_raster(
        ctx: &VulkanContext,
        render_pass: VkRenderPass,
    ) -> GpuResult<Self> {
        Self::create_quad_pipeline(
            ctx,
            render_pass,
            0,
            StencilMode::Disabled,
            QuadBlend::Disabled,
            &[
                (0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER),
                (1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER),
            ],
            QUAD_VERT_SPIRV,
            MASK_RASTER_FRAG_SPIRV,
            72,
            &QUAD_ATTRS,
            "vkCreateGraphicsPipelines(mask-raster)",
        )
    }

    pub(crate) fn create_vector_blend(
        ctx: &VulkanContext,
        render_pass_text: VkRenderPass,
        stencil: StencilMode,
    ) -> GpuResult<Self> {
        Self::create_quad_pipeline(
            ctx,
            render_pass_text,
            1,
            stencil,
            QuadBlend::Disabled,
            &[
                (0, VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT),
                (1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER),
            ],
            VECTOR_BLEND_VERT_SPIRV,
            VECTOR_BLEND_FRAG_SPIRV,
            244,
            &vector_blend_attributes(),
            "vkCreateGraphicsPipelines(vector-blend)",
        )
    }
}

/// Creates a framebuffer from attachment views
/// ([color, depth-stencil] in this backend).
pub(crate) fn create_framebuffer(
    ctx: &VulkanContext,
    render_pass: VkRenderPass,
    attachments: &[VkImageView],
    width: u32,
    height: u32,
) -> GpuResult<VkFramebuffer> {
    // SAFETY: views belong to images with matching format
    // and size (checked by callers' construction order).
    unsafe {
        let create = ctx
            .lib
            .dev(&ctx.lib.create_framebuffer, "vkCreateFramebuffer")?;
        let info = VkFramebufferCreateInfo {
            s_type: VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            render_pass,
            attachment_count: attachments.len() as u32,
            p_attachments: attachments.as_ptr(),
            width,
            height,
            layers: 1,
        };
        let mut framebuffer: VkFramebuffer = VK_NULL_HANDLE;
        check(
            create(ctx.device, &info, ptr::null(), &mut framebuffer),
            "vkCreateFramebuffer",
        )?;
        Ok(framebuffer)
    }
}
