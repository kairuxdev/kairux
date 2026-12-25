//! Native Vulkan spatial resources (KGA.2): device-owned
//! vertex/index buffers cached by `(MeshId, content
//! revision)`, bounded staging uploads on the existing
//! synchronous prepare-phase submit path, deferred
//! retirement at the texture cache's 3-frame margin, a
//! budgeted set of color+depth targets (one per view and
//! extent), and the render of prepared 3D scenes into them.
//!
//! Camera, materials and scene walk live elsewhere.
//! Ordinary 2D frames never touch this state (everything
//! is created on first spatial use). CPU `MeshData` stays the
//! resource authority; this module is its backend-owned GPU table.

use std::collections::HashMap;
use std::ptr;

use crate::core::mesh::MeshData;
use crate::core::shadow::ShadowView;
use crate::core::spatial::{Affine3D, Mat4, Vec3};
use crate::core::{MeshId, SpatialResources, TextureId};

use super::GpuBackend;
use super::spatial_shadow::SpatialShadows;
use super::spatial_texture::{SpatialMaps, SpatialTextures};
use super::vulkan::ffi::*;
use super::vulkan::instance::VulkanContext;
use super::vulkan::loader::{GpuError, GpuResult, check};
use super::vulkan::memory::{GpuBuffer, GpuImage};
use super::vulkan::pipeline::{create_framebuffer, shader_module};

/// Vertex: position and normal, three `f32` each, and texture
/// coordinates, two. The CPU arrays are serialized explicitly, never aliased as a
/// shader ABI.
pub(crate) const SPATIAL_VERTEX_STRIDE: usize = 32;
/// Joints of a vertex: four `u16` and their weights, four `f32`.
/// They follow the vertices of the mesh in the same buffer.
const SPATIAL_VERTEX_JOINTS_STRIDE: usize = 24;
/// A joint of a pose: the rows of its transform.
const SPATIAL_JOINT_FLOATS: usize = 12;
/// Most bytes of poses in a frame. Devices read at least 128 MiB
/// from one storage buffer.
const MAX_SPATIAL_POSE_BYTES: usize = 64 * 1024 * 1024;
/// Instance: the rows of its transform and its material.
const SPATIAL_INSTANCE_FLOATS: usize = 20;
/// Bytes from the lighting of a view to that of the next: the
/// largest offset alignment a device may ask for is 256.
const SPATIAL_LIGHTING_STRIDE: usize = 512;
/// Push constants of the vertex shader: the camera matrix,
/// column-major, and where the joints of a draw are, two `u32`.
/// Those of the fragment shader follow: the maps of the material,
/// a bit each.
const SPATIAL_CAMERA_PUSH_BYTES: usize = 64;
pub(crate) const SPATIAL_PUSH_BYTES: usize = SPATIAL_CAMERA_PUSH_BYTES + 8;
const SPATIAL_MAPS_PUSH_BYTES: usize = 4;
/// Aggregate live vertex-buffer budget (requested bytes).
pub(crate) const MAX_SPATIAL_VERTEX_BYTES: usize = 384 * 1024 * 1024;
/// Aggregate live index-buffer budget (requested bytes).
pub(crate) const MAX_SPATIAL_INDEX_BYTES: usize = 128 * 1024 * 1024;
/// Pending-retirement SOFT budget (KRA.3 §8 clarification):
/// new uploads refuse while the backlog exceeds this
/// (they proceed again as frames age the retirements out;
/// no forced idle is used). Retirement itself is never
/// refused — pending bytes can exceed this transiently
/// under churn because destruction safety outranks memory
/// reclamation. It is a pressure threshold, NOT a hard
/// allocation bound.
pub(crate) const MAX_SPATIAL_RETIRED_BYTES: usize = 256 * 1024 * 1024;
/// Per-upload staging bound (one mesh's positions+indices;
/// validated CPU meshes top out near 24 MiB).
pub(crate) const MAX_SPATIAL_UPLOAD_BYTES: usize = 64 * 1024 * 1024;
/// Cached GPU meshes (mirrors the CPU store cap).
pub(crate) const MAX_SPATIAL_MESHES: usize = 1024;
/// Frames before retired spatial resources are destroyed
/// (same margin as the texture cache).
pub(crate) const SPATIAL_RETIRE_MARGIN: u64 = 3;
/// Frames an unused target is kept for its view to return.
const SPATIAL_TARGET_IDLE_FRAMES: u64 = 120;
/// Shaders (owned, compiled with glslc; the push
/// layout above was verified against the SPIR-V).
const SPATIAL_VERT_SPIRV: &[u8] = include_bytes!("shaders/spatial.vert.spv");
const SPATIAL_SKINNED_VERT_SPIRV: &[u8] = include_bytes!("shaders/spatial_skinned.vert.spv");
const SPATIAL_FRAG_SPIRV: &[u8] = include_bytes!("shaders/spatial.frag.spv");

/// Cache identity (KGA.3 §5): identical `(slot,
/// generation)` handles from independent stores must never
/// alias on one device, so the store identity is part of
/// every key (revision rides in the entry).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SpatialMeshKey {
    store: u64,
    mesh: MeshId,
}

impl SpatialMeshKey {
    fn new(store: u64, mesh: MeshId) -> Self {
        Self { store, mesh }
    }
}

/// One cached GPU mesh: device-local vertex+index buffers
/// for one `(store, MeshId, revision)`.
pub(crate) struct SpatialMeshGpu {
    vertex: GpuBuffer,
    index: GpuBuffer,
    /// Where the joints start in `vertex`.
    joints_offset: u64,
    revision: u64,
    index_count: u32,
    /// Requested bytes (what the upload asked for).
    vertex_bytes: usize,
    index_bytes: usize,
    /// Vulkan memory-requirement bytes (>= requested).
    vertex_req: usize,
    index_req: usize,
    /// The store the mesh comes from.
    source: std::sync::Weak<()>,
}

impl SpatialMeshGpu {
    fn total_bytes(&self) -> usize {
        self.vertex_bytes + self.index_bytes
    }
}

/// What every spatial target shares: the render pass, the
/// push-constant layout and one pipeline per front face
/// (CCW for `det >= 0` models, CW for reflections; the
/// vertex shader turns y down). Viewport and scissor are
/// dynamic, so no extent appears here and a resize builds
/// none of this again. There is one for each sample count.
pub(crate) struct SpatialPipelines {
    render_pass: VkRenderPass,
    layout: VkPipelineLayout,
    cw: VkPipeline,
    ccw: VkPipeline,
    /// The same two for meshes with a pose, built when the first
    /// one is drawn.
    skinned_cw: VkPipeline,
    skinned_ccw: VkPipeline,
    depth_format: u32,
    has_stencil: bool,
    device: VkDevice,
    destroy_render_pass: Option<super::vulkan::loader::PFN_vkDestroyRenderPass>,
    destroy_pipeline: Option<super::vulkan::loader::PFN_vkDestroyPipeline>,
    destroy_layout: Option<super::vulkan::loader::PFN_vkDestroyPipelineLayout>,
}

impl Drop for SpatialPipelines {
    fn drop(&mut self) {
        // SAFETY: same backend contract as GpuImage drops
        // (device idled or frame fenced before this point);
        // null handles are partial creations.
        unsafe {
            if let Some(destroy) = self.destroy_pipeline {
                for pipeline in [self.cw, self.ccw, self.skinned_cw, self.skinned_ccw] {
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
        }
    }
}

/// What a pipeline draws.
#[derive(Clone, Copy)]
pub(super) enum SpatialPipelineKind {
    /// The picture of a view, with this front face.
    Picture { front_face: u32, samples: u32 },
    /// The depth that a light meets.
    Shadow,
}

/// The descriptor through which the pipelines read the
/// lighting of the view they draw, the poses of the frame and
/// the shadow map.
struct SpatialLighting {
    set_layout: VkDescriptorSetLayout,
    pool: VkDescriptorPool,
    set: VkDescriptorSet,
    buffer: Option<GpuBuffer>,
    /// Joints of the poses, `SPATIAL_JOINT_FLOATS` each.
    poses: Option<GpuBuffer>,
    device: VkDevice,
    destroy_set_layout: Option<super::vulkan::loader::PFN_vkDestroyDescriptorSetLayout>,
    destroy_pool: Option<super::vulkan::loader::PFN_vkDestroyDescriptorPool>,
}

impl SpatialLighting {
    fn create(ctx: &VulkanContext) -> GpuResult<Self> {
        let lib = &ctx.lib;
        // Dropping it on an error destroys what exists.
        let mut built = Self {
            set_layout: VK_NULL_HANDLE,
            pool: VK_NULL_HANDLE,
            set: VK_NULL_HANDLE,
            buffer: None,
            poses: None,
            device: ctx.device,
            destroy_set_layout: lib.destroy_descriptor_set_layout,
            destroy_pool: lib.destroy_descriptor_pool,
        };
        // SAFETY: stack create-infos; checked results.
        unsafe {
            let bindings = [
                (
                    VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC,
                    VK_SHADER_STAGE_FRAGMENT_BIT,
                ),
                (
                    VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                    VK_SHADER_STAGE_VERTEX_BIT,
                ),
                (
                    VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                    VK_SHADER_STAGE_FRAGMENT_BIT,
                ),
            ];
            let sizes = bindings.map(|(ty, _)| VkDescriptorPoolSize {
                ty,
                descriptor_count: 1,
            });
            let mut next = 0..;
            let bindings = bindings.map(|(ty, stage)| VkDescriptorSetLayoutBinding {
                binding: next.next().expect("endless"),
                descriptor_type: ty,
                descriptor_count: 1,
                stage_flags: stage,
                p_immutable_samplers: ptr::null(),
            });
            let layout_info = VkDescriptorSetLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                binding_count: bindings.len() as u32,
                p_bindings: bindings.as_ptr(),
            };
            check(
                lib.dev(
                    &lib.create_descriptor_set_layout,
                    "vkCreateDescriptorSetLayout",
                )?(ctx.device, &layout_info, ptr::null(), &mut built.set_layout),
                "vkCreateDescriptorSetLayout(spatial)",
            )?;
            let pool_info = VkDescriptorPoolCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                max_sets: 1,
                pool_size_count: sizes.len() as u32,
                p_pool_sizes: sizes.as_ptr(),
            };
            check(
                lib.dev(&lib.create_descriptor_pool, "vkCreateDescriptorPool")?(
                    ctx.device,
                    &pool_info,
                    ptr::null(),
                    &mut built.pool,
                ),
                "vkCreateDescriptorPool(spatial)",
            )?;
            let set_info = VkDescriptorSetAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
                p_next: ptr::null(),
                descriptor_pool: built.pool,
                descriptor_set_count: 1,
                p_set_layouts: &built.set_layout,
            };
            check(
                lib.dev(&lib.allocate_descriptor_sets, "vkAllocateDescriptorSets")?(
                    ctx.device,
                    &set_info,
                    &mut built.set,
                ),
                "vkAllocateDescriptorSets(spatial)",
            )?;
        }
        Ok(built)
    }

    /// Writes the lighting and the poses of the views of a frame.
    fn upload(&mut self, ctx: &VulkanContext, lighting: &[f32], poses: &[f32]) -> GpuResult<()> {
        for (binding, slot, data, usage, ty, range) in [
            (
                0,
                &mut self.buffer,
                lighting,
                VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT,
                VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC,
                SPATIAL_LIGHTING_STRIDE as u64,
            ),
            (
                1,
                &mut self.poses,
                poses,
                VK_BUFFER_USAGE_STORAGE_BUFFER_BIT,
                VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                VK_WHOLE_SIZE,
            ),
        ] {
            if !write_frame_buffer(ctx, slot, data, usage)? {
                continue;
            }
            let info = VkDescriptorBufferInfo {
                buffer: slot.as_ref().expect("just written").buffer,
                offset: 0,
                range,
            };
            let write = VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: ptr::null(),
                dst_set: self.set,
                dst_binding: binding,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: ty,
                p_image_info: ptr::null(),
                p_buffer_info: (&raw const info).cast(),
                p_texel_buffer_view: ptr::null(),
            };
            // SAFETY: the set and the buffer are owned here, and no
            // frame in flight uses the set (see `instance_buffer`).
            unsafe {
                ctx.lib
                    .dev(&ctx.lib.update_descriptor_sets, "vkUpdateDescriptorSets")?(
                    ctx.device,
                    1,
                    &write,
                    0,
                    ptr::null(),
                );
            }
        }
        Ok(())
    }

    fn bind_shadow_map(&self, ctx: &VulkanContext, shadows: &SpatialShadows) -> GpuResult<()> {
        let info = VkDescriptorImageInfo {
            sampler: shadows.sampler,
            image_view: shadows.image.as_ref().map_or(VK_NULL_HANDLE, |i| i.view),
            image_layout: VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL,
        };
        let write = VkWriteDescriptorSet {
            s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
            p_next: ptr::null(),
            dst_set: self.set,
            dst_binding: 2,
            dst_array_element: 0,
            descriptor_count: 1,
            descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
            p_image_info: &info,
            p_buffer_info: ptr::null(),
            p_texel_buffer_view: ptr::null(),
        };
        // SAFETY: as `upload`.
        unsafe {
            ctx.lib
                .dev(&ctx.lib.update_descriptor_sets, "vkUpdateDescriptorSets")?(
                ctx.device,
                1,
                &write,
                0,
                ptr::null(),
            );
        }
        Ok(())
    }
}

impl Drop for SpatialLighting {
    fn drop(&mut self) {
        // SAFETY: as `SpatialPipelines`.
        unsafe {
            if let Some(destroy) = self.destroy_pool
                && !self.pool.is_null()
            {
                destroy(self.device, self.pool, ptr::null());
            }
            if let Some(destroy) = self.destroy_set_layout
                && !self.set_layout.is_null()
            {
                destroy(self.device, self.set_layout, ptr::null());
            }
        }
    }
}

/// Copies data that changes every frame into a buffer the GPU
/// reads, replacing it when it is too small. Every frame slot
/// has been waited when views are prepared, so none reads it.
/// Returns whether the buffer is a new one.
fn write_frame_buffer(
    ctx: &VulkanContext,
    slot: &mut Option<GpuBuffer>,
    data: &[f32],
    usage: VkFlags,
) -> GpuResult<bool> {
    let bytes = size_of_val(data);
    if bytes == 0 {
        return Ok(false);
    }
    let replaced = slot.as_ref().is_none_or(|b| (b.size as usize) < bytes);
    if replaced {
        *slot = None;
        *slot = Some(GpuBuffer::create(
            ctx,
            bytes.next_power_of_two() as u64,
            usage,
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
        )?);
    }
    let buffer = slot.as_mut().expect("just ensured");
    let mapped = buffer.map(ctx)?;
    // SAFETY: the buffer holds at least `bytes`.
    unsafe {
        ptr::copy_nonoverlapping(data.as_ptr().cast::<u8>(), mapped, bytes);
    }
    buffer.unmap(ctx);
    Ok(replaced)
}

/// Adds the rows of a transform that moves to `translation`.
fn extend_with_rows(data: &mut Vec<f32>, place: &Affine3D, translation: Vec3) {
    let [x, y, z] = [0, 1, 2].map(|i| place.linear.col(i));
    data.extend_from_slice(&[x.x, y.x, z.x, translation.x]);
    data.extend_from_slice(&[x.y, y.y, z.y, translation.y]);
    data.extend_from_slice(&[x.z, y.z, z.z, translation.z]);
}

/// Identity of the picture of a view: its content and the
/// extent it is drawn at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SpatialViewKey {
    content: u64,
    logical: (i128, i128),
    physical: (u32, u32),
}

/// The instances of one mesh, drawn by one command.
struct SpatialDraw {
    vertex: VkBuffer,
    index: VkBuffer,
    index_count: u32,
    first_instance: u32,
    instances: u32,
    reflected: bool,
    maps: SpatialMaps,
    pose: Option<SpatialPose>,
}

/// The poses of the instances of a draw, one after another.
#[derive(Clone, Copy)]
struct SpatialPose {
    /// Of the joints of the vertices, in the vertex buffer.
    offset: u64,
    /// First joint of instance 0 of the frame, which may not be
    /// among those of the draw, and joints of each instance. The
    /// first one wraps around when it is negative.
    joints: [u32; 2],
}

/// A view to draw before the 2D passes of this frame.
struct SpatialPass {
    target: u64,
    key: SpatialViewKey,
    view_proj: Mat4,
    /// Index of its lighting.
    lighting: usize,
    draws: Vec<SpatialDraw>,
    /// What the light of its shadows sees, from there.
    shadow: Option<(Mat4, Vec<SpatialDraw>)>,
}

/// Where and how a list of draws is recorded.
struct SpatialStage<'a> {
    render_pass: VkRenderPass,
    framebuffer: VkFramebuffer,
    extent: (u32, u32),
    clears: &'a [VkClearValue],
    layout: VkPipelineLayout,
    /// Whether the draws bind the maps of their materials.
    mapped: bool,
    view_proj: &'a Mat4,
    /// Index of the lighting.
    lighting: usize,
}

/// One spatial render target: color and depth images with
/// their framebuffer. Views of the same extent take turns
/// on it across frames; views of one frame never share it.
pub(crate) struct SpatialTargetGpu {
    id: u64,
    /// Picture the 2D passes sample.
    color: GpuImage,
    depth: GpuImage,
    /// Four samples a pixel, averaged into `color`.
    multisampled: Option<GpuImage>,
    framebuffer: VkFramebuffer,
    width: u32,
    height: u32,
    /// Last frame that used it.
    last_used: u64,
    /// Picture it holds (`SpatialViewKey`), once drawn.
    shows: Option<SpatialViewKey>,
    /// Samples `color` in the image pipelines.
    set: VkDescriptorSet,
    device: VkDevice,
    destroy_framebuffer: Option<super::vulkan::loader::PFN_vkDestroyFramebuffer>,
}

impl SpatialTargetGpu {
    fn bytes(&self) -> usize {
        self.color.bytes + self.depth.bytes + self.multisampled.as_ref().map_or(0, |i| i.bytes)
    }

    fn samples(&self) -> u32 {
        if self.multisampled.is_some() {
            VK_SAMPLE_COUNT_4_BIT
        } else {
            VK_SAMPLE_COUNT_1_BIT
        }
    }
}

impl Drop for SpatialTargetGpu {
    fn drop(&mut self) {
        // SAFETY: same backend contract as GpuBuffer/
        // GpuImage drops (device idled or frame fenced
        // before any drop point reaches here).
        unsafe {
            if let Some(destroy) = self.destroy_framebuffer
                && !self.framebuffer.is_null()
            {
                destroy(self.device, self.framebuffer, ptr::null());
            }
        }
    }
}

/// Actual spatial GPU accounting for diagnostics. Vertex/
/// index bytes are requested sizes; target bytes are
/// Vulkan memory-requirement sizes (the allocator's own
/// numbers, not estimates).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpatialGpuDiagnostics {
    pub meshes: usize,
    pub vertex_bytes: usize,
    pub index_bytes: usize,
    /// Live Vulkan memory-requirement bytes (>= requested).
    pub vertex_alloc_bytes: usize,
    pub index_alloc_bytes: usize,
    pub retired_bytes: usize,
    pub uploads: u64,
    pub views_drawn: u64,
    pub depth_format: u32,
    pub target_width: u32,
    pub target_height: u32,
    pub target_bytes: usize,
    pub textures: usize,
    /// Vulkan memory-requirement bytes, smaller sizes included.
    pub texture_bytes: usize,
}

/// Backend-owned spatial GPU table. One per `GpuBackend`
/// (one logical device); never a global cache.
#[derive(Default)]
pub(crate) struct SpatialGpuState {
    meshes: HashMap<SpatialMeshKey, SpatialMeshGpu>,
    retired: Vec<(u64, SpatialMeshGpu)>,
    /// Without and with multisampling.
    pipelines: [Option<SpatialPipelines>; 2],
    targets: Vec<SpatialTargetGpu>,
    next_target: u64,
    /// Views of this frame whose picture changed.
    passes: Vec<SpatialPass>,
    /// Instances of those views, `SPATIAL_INSTANCE_FLOATS` each.
    instances: Vec<f32>,
    instance_buffer: Option<GpuBuffer>,
    /// Poses of those instances.
    poses: Vec<f32>,
    /// Lighting of those views, `SPATIAL_LIGHTING_STRIDE` apart.
    lighting_data: Vec<f32>,
    lighting: Option<SpatialLighting>,
    pub(super) shadows: Option<SpatialShadows>,
    pub(super) textures: Option<SpatialTextures>,
    retired_targets: Vec<(u64, SpatialTargetGpu)>,
    device_token: usize,
    live_vertex_bytes: usize,
    live_index_bytes: usize,
    live_vertex_req: usize,
    live_index_req: usize,
    retired_bytes: usize,
    pub(super) uploads: u64,
    views_drawn: u64,
}

/// Retirement-backlog admission (pure): new uploads are
/// refused while pending-retirement bytes exceed the cap;
/// retirement itself is never refused (safety first).
fn retirement_backlog_allows_uploads(retired_bytes: usize) -> bool {
    retired_bytes <= MAX_SPATIAL_RETIRED_BYTES
}

/// Aggregate budget admission (pure; unit-tested directly).
fn spatial_budget_admits(
    live_vertex: usize,
    live_index: usize,
    add_vertex: usize,
    add_index: usize,
) -> bool {
    live_vertex
        .checked_add(add_vertex)
        .is_some_and(|t| t <= MAX_SPATIAL_VERTEX_BYTES)
        && live_index
            .checked_add(add_index)
            .is_some_and(|t| t <= MAX_SPATIAL_INDEX_BYTES)
}

/// Depth-only format selection by capability (KGA.2 §16):
/// D32_SFLOAT, then D16_UNORM (optimal-tiling depth
/// attachment required), else the backend's existing
/// depth+stencil format. Returns `(format, has_stencil)`.
fn select_spatial_depth_format(ctx: &VulkanContext) -> (u32, bool) {
    // SAFETY: props struct fully initialized by the call.
    unsafe {
        let lib = &ctx.lib;
        if let Ok(get_props) = lib.dev(
            &lib.get_physical_device_format_properties,
            "vkGetPhysicalDeviceFormatProperties",
        ) {
            for candidate in [VK_FORMAT_D32_SFLOAT, VK_FORMAT_D16_UNORM] {
                let mut props = VkFormatProperties::default();
                get_props(ctx.physical, candidate, &mut props);
                if props.optimal_tiling_features & VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT
                    != 0
                {
                    return (candidate, false);
                }
            }
        }
    }
    (ctx.info.depth_stencil_format, true)
}

impl GpuBackend {
    /// Device-token guard: the cache is bound to one
    /// logical device. A token change retires everything
    /// (defensive; a backend never changes device today).
    fn spatial_sync_device(&mut self) {
        let token = self.ctx.device as usize;
        if self.spatial.device_token == 0 {
            self.spatial.device_token = token;
            return;
        }
        if self.spatial.device_token != token {
            let frame = self.frame_no + SPATIAL_RETIRE_MARGIN;
            let meshes: Vec<_> = self.spatial.meshes.drain().collect();
            for (_, mesh) in meshes {
                self.spatial.retired_bytes += mesh.total_bytes();
                self.spatial.retired.push((frame, mesh));
            }
            self.spatial.live_vertex_bytes = 0;
            self.spatial.live_index_bytes = 0;
            self.spatial.live_vertex_req = 0;
            self.spatial.live_index_req = 0;
            for target in std::mem::take(&mut self.spatial.targets) {
                self.spatial.retired_targets.push((frame, target));
            }
            self.spatial.pipelines = [None, None];
            self.spatial.lighting = None;
            self.spatial.shadows = None;
            self.spatial.textures = None;
            self.spatial.instance_buffer = None;
            self.spatial.device_token = token;
        }
    }

    /// Retires the meshes and textures that the application
    /// dropped.
    pub(crate) fn spatial_trim_resources(&mut self) {
        if let Some(textures) = &mut self.spatial.textures {
            textures.age(self.budget.spatial_texture_bytes, self.frame_no);
        }
        let dead: Vec<SpatialMeshKey> = self
            .spatial
            .meshes
            .iter()
            .filter(|(_, mesh)| mesh.source.strong_count() == 0)
            .map(|(key, _)| *key)
            .collect();
        for key in dead {
            self.spatial_release_mesh(key.store, key.mesh);
        }
    }

    fn spatial_retire_mesh(&mut self, mesh: SpatialMeshGpu) {
        // Bounded-retirement policy (KRA.2 §8): drain aged
        // entries FIRST so the backlog tracks only the
        // in-flight window; retirement itself is never
        // refused (safety: buffers must outlive GPU work),
        // and new uploads are gated while the backlog is
        // over budget (see spatial_ensure_mesh).
        self.spatial_process_retired();
        self.spatial.live_vertex_bytes -= mesh.vertex_bytes;
        self.spatial.live_index_bytes -= mesh.index_bytes;
        self.spatial.live_vertex_req -= mesh.vertex_req;
        self.spatial.live_index_req -= mesh.index_req;
        self.spatial.retired_bytes += mesh.total_bytes();
        let ready = self.frame_no + SPATIAL_RETIRE_MARGIN;
        self.spatial.retired.push((ready, mesh));
    }

    /// Drains retirements aged past the margin (called on
    /// the texture-retirement processing points). Drops
    /// happen here, where frame fencing guarantees no
    /// in-flight submission references the buffers.
    pub(crate) fn spatial_process_retired(&mut self) {
        if self.spatial.retired.is_empty() && self.spatial.retired_targets.is_empty() {
            return;
        }
        let frame = self.frame_no;
        let mut keep: Vec<(u64, SpatialMeshGpu)> = Vec::new();
        for (ready, mesh) in std::mem::take(&mut self.spatial.retired) {
            if ready <= frame {
                self.spatial.retired_bytes -= mesh.total_bytes();
            } else {
                keep.push((ready, mesh));
            }
        }
        self.spatial.retired = keep;
        let mut keep_t: Vec<(u64, SpatialTargetGpu)> = Vec::new();
        for (ready, target) in std::mem::take(&mut self.spatial.retired_targets) {
            if ready <= frame {
                self.free_sets_filtered(&[target.set]);
            } else {
                keep_t.push((ready, target));
            }
        }
        self.spatial.retired_targets = keep_t;
    }

    /// Forced drain at device-idle points only.
    pub(crate) fn spatial_process_retired_forced(&mut self) {
        for (_, mesh) in std::mem::take(&mut self.spatial.retired) {
            self.spatial.retired_bytes -= mesh.total_bytes();
            drop(mesh);
        }
        for (_, target) in std::mem::take(&mut self.spatial.retired_targets) {
            self.free_sets_filtered(&[target.set]);
        }
        if let Some(textures) = &mut self.spatial.textures {
            textures.drop_retired();
        }
    }

    /// Evicts one cached mesh to the retirement list
    /// (explicit owner call on CPU removal, or stale
    /// detection during ensure/prune).
    pub(crate) fn spatial_release_mesh(&mut self, store: u64, id: MeshId) {
        if let Some(mesh) = self.spatial.meshes.remove(&SpatialMeshKey::new(store, id)) {
            self.spatial_retire_mesh(mesh);
        }
    }

    /// Ensures device buffers exist for `(id, revision)`.
    /// `Ok(None)` = empty mesh (nothing allocated, nothing
    /// to draw). Stale handles are `Err(Unsupported)`.
    pub(crate) fn spatial_ensure_mesh(
        &mut self,
        resources: &SpatialResources,
        id: MeshId,
    ) -> GpuResult<Option<()>> {
        self.spatial_sync_device();
        let key = SpatialMeshKey::new(resources.store_id(), id);
        let Some(revision) = resources.revision_of(id) else {
            self.spatial_release_mesh(resources.store_id(), id);
            return Err(GpuError::Unsupported(
                "spatial mesh handle does not resolve (stale or unknown)".to_string(),
            ));
        };
        let mesh = resources.get(id).expect("revision implies live");
        if mesh.positions.is_empty() || mesh.indices.is_empty() {
            return Ok(None);
        }
        if self
            .spatial
            .meshes
            .get(&key)
            .is_some_and(|cached| cached.revision == revision)
        {
            return Ok(Some(()));
        }
        if !self.spatial.meshes.contains_key(&key)
            && self.spatial.meshes.len() >= MAX_SPATIAL_MESHES
        {
            return Err(GpuError::Unsupported(
                "spatial GPU mesh count budget exceeded".to_string(),
            ));
        }
        if !retirement_backlog_allows_uploads(self.spatial.retired_bytes) {
            return Err(GpuError::Unsupported(
                "spatial retirement backlog over budget; retry after frames advance".to_string(),
            ));
        }
        let mut owned = self.spatial_upload_mesh(mesh, revision)?;
        owned.source = resources.alive();
        self.spatial.uploads += 1;
        if let Some(old) = self.spatial.meshes.insert(key, owned) {
            // Replaced revision: old buffers retire at the
            // frame margin (live totals already exclude
            // them via spatial_retire_mesh accounting).
            self.spatial_retire_mesh(old);
        }
        Ok(Some(()))
    }

    /// Creates device-local buffers and uploads positions +
    /// indices in one bounded staging submit (the existing
    /// synchronous prepare-phase contract: submit + fence
    /// wait before return, so the shared staging regions
    /// are never overwritten while in flight).
    fn spatial_upload_mesh(&mut self, mesh: &MeshData, revision: u64) -> GpuResult<SpatialMeshGpu> {
        let joints_stride = mesh
            .joints
            .as_ref()
            .map_or(0, |_| SPATIAL_VERTEX_JOINTS_STRIDE);
        let vertex_bytes = mesh
            .positions
            .len()
            .checked_mul(SPATIAL_VERTEX_STRIDE + joints_stride)
            .ok_or_else(|| GpuError::Unsupported("vertex byte size overflow".to_string()))?;
        let index_bytes = mesh
            .indices
            .len()
            .checked_mul(size_of::<u32>())
            .ok_or_else(|| GpuError::Unsupported("index byte size overflow".to_string()))?;
        if !spatial_budget_admits(
            self.spatial.live_vertex_bytes,
            self.spatial.live_index_bytes,
            vertex_bytes,
            index_bytes,
        ) {
            return Err(GpuError::Unsupported(
                "aggregate spatial GPU byte budget exceeded".to_string(),
            ));
        }
        let total = vertex_bytes
            .checked_add(index_bytes)
            .ok_or_else(|| GpuError::Unsupported("upload byte size overflow".to_string()))?;
        if total > MAX_SPATIAL_UPLOAD_BYTES {
            return Err(GpuError::Unsupported(
                "single spatial upload over staging budget".to_string(),
            ));
        }
        // Serialize explicitly (native-endian f32/u32 byte
        // streams, as everywhere in the staging path);
        // vertices first, then indices.
        self.staging_scratch.clear();
        for (i, p) in mesh.positions.iter().enumerate() {
            let n = mesh.normals.as_ref().map_or(Vec3::ZERO, |n| n[i]);
            let [u, v] = mesh.tex_coords.as_ref().map_or([0.0; 2], |t| t[i]);
            for v in [p.x, p.y, p.z, n.x, n.y, n.z, u, v] {
                self.staging_scratch.extend_from_slice(&v.to_ne_bytes());
            }
        }
        for vertex in mesh.joints.iter().flatten() {
            for joint in vertex.joints {
                self.staging_scratch.extend_from_slice(&joint.to_ne_bytes());
            }
            for weight in vertex.weights {
                self.staging_scratch
                    .extend_from_slice(&weight.to_ne_bytes());
            }
        }
        for &i in &mesh.indices {
            self.staging_scratch.extend_from_slice(&i.to_ne_bytes());
        }
        debug_assert_eq!(self.staging_scratch.len(), total);

        let vertex = GpuBuffer::create(
            &self.ctx,
            vertex_bytes as u64,
            VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_VERTEX_BUFFER_BIT,
            VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
        )?;
        let index = GpuBuffer::create(
            &self.ctx,
            index_bytes as u64,
            VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_INDEX_BUFFER_BIT,
            VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
        )?;
        // Admission on actual Vulkan requirements (KGA.3
        // §7): requested-byte pre-checks underestimate the
        // allocator's granularity. Buffers are not yet
        // submitted, so dropping them here is safe.
        let vertex_req = usize::try_from(vertex.requirements_size).unwrap_or(usize::MAX);
        let index_req = usize::try_from(index.requirements_size).unwrap_or(usize::MAX);
        if self
            .spatial
            .live_vertex_req
            .checked_add(vertex_req)
            .is_none_or(|t| t > MAX_SPATIAL_VERTEX_BYTES)
            || self
                .spatial
                .live_index_req
                .checked_add(index_req)
                .is_none_or(|t| t > MAX_SPATIAL_INDEX_BYTES)
        {
            return Err(GpuError::Unsupported(
                "aggregate spatial GPU requirement budget exceeded".to_string(),
            ));
        }
        let staging = self.refill_staging()?;

        // SAFETY: staging holds both payloads (len ==
        // total checked above); destinations were just
        // created with exact sizes; barriers publish the
        // transfer writes before shader reads.
        unsafe {
            self.commands.wait_previous(&self.ctx)?;
            self.commands.begin(&self.ctx)?;
            let cmd = self.commands.buffer;
            let lib = &self.ctx.lib;
            let copy = lib.dev(&lib.cmd_copy_buffer, "vkCmdCopyBuffer")?;
            copy(
                cmd,
                staging,
                vertex.buffer,
                1,
                &VkBufferCopy {
                    src_offset: 0,
                    dst_offset: 0,
                    size: vertex_bytes as u64,
                },
            );
            copy(
                cmd,
                staging,
                index.buffer,
                1,
                &VkBufferCopy {
                    src_offset: vertex_bytes as u64,
                    dst_offset: 0,
                    size: index_bytes as u64,
                },
            );
            let barrier = lib.dev(&lib.cmd_pipeline_barrier, "vkCmdPipelineBarrier")?;
            let barriers = [
                VkBufferMemoryBarrier {
                    s_type: VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER,
                    p_next: ptr::null(),
                    src_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
                    dst_access_mask: VK_ACCESS_VERTEX_ATTRIBUTE_READ_BIT,
                    src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                    buffer: vertex.buffer,
                    offset: 0,
                    size: VK_WHOLE_SIZE,
                },
                VkBufferMemoryBarrier {
                    s_type: VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER,
                    p_next: ptr::null(),
                    src_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
                    dst_access_mask: VK_ACCESS_INDEX_READ_BIT,
                    src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                    buffer: index.buffer,
                    offset: 0,
                    size: VK_WHOLE_SIZE,
                },
            ];
            barrier(
                cmd,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                VK_PIPELINE_STAGE_VERTEX_SHADER_BIT | VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
                0,
                0,
                ptr::null(),
                barriers.len() as u32,
                barriers.as_ptr() as *const std::ffi::c_void,
                0,
                ptr::null(),
            );
            self.commands.submit(&self.ctx)?;
            // Synchronous completion (existing staging
            // contract): fence wait before refill reuse.
            self.commands.wait_previous(&self.ctx)?;
        }
        let index_count = mesh.indices.len() as u32;
        let gpu = SpatialMeshGpu {
            vertex,
            index,
            joints_offset: (mesh.positions.len() * SPATIAL_VERTEX_STRIDE) as u64,
            revision,
            index_count,
            vertex_bytes,
            index_bytes,
            vertex_req,
            index_req,
            source: std::sync::Weak::new(),
        };
        self.spatial.live_vertex_bytes += vertex_bytes;
        self.spatial.live_vertex_req += vertex_req;
        self.spatial.live_index_bytes += index_bytes;
        self.spatial.live_index_req += index_req;
        Ok(gpu)
    }

    /// Current spatial accounting for diagnostics.
    pub(crate) fn spatial_diagnostics(&self) -> SpatialGpuDiagnostics {
        // The extent reported is that of the latest view.
        let latest = self.spatial.targets.iter().max_by_key(|t| t.last_used);
        let (target_width, target_height) = latest.map_or((0, 0), |t| (t.width, t.height));
        let target_bytes = self
            .spatial
            .targets
            .iter()
            .map(SpatialTargetGpu::bytes)
            .chain(self.spatial.shadows.as_ref().map(SpatialShadows::bytes))
            .sum();
        let depth_format = self
            .spatial
            .pipelines
            .iter()
            .flatten()
            .next()
            .map_or(0, |p| p.depth_format);
        SpatialGpuDiagnostics {
            meshes: self.spatial.meshes.len(),
            vertex_bytes: self.spatial.live_vertex_bytes,
            index_bytes: self.spatial.live_index_bytes,
            vertex_alloc_bytes: self.spatial.live_vertex_req,
            index_alloc_bytes: self.spatial.live_index_req,
            retired_bytes: self.spatial.retired_bytes,
            uploads: self.spatial.uploads,
            views_drawn: self.spatial.views_drawn,
            depth_format,
            target_width,
            target_height,
            target_bytes,
            textures: self.spatial.textures.as_ref().map_or(0, |t| t.count()),
            texture_bytes: self.spatial.textures.as_ref().map_or(0, |t| t.bytes()),
        }
    }
}
/// Depth clear value through the union's bits (the Rust
/// `VkClearValue` mirrors the color member; layout is the
/// same 16 bytes as `VkClearDepthStencilValue`).
fn depth_clear_value(depth: f32) -> VkClearValue {
    let mut bytes = [0u8; 16];
    bytes[0..4].copy_from_slice(&depth.to_ne_bytes());
    // SAFETY: same size/alignment as VkClearValue.
    unsafe { std::mem::transmute_copy(&bytes) }
}

impl GpuBackend {
    /// A target of `(width, height)` that no view of this
    /// frame uses yet, created when none is free. Returns
    /// its id. The most recently used one is preferred: a
    /// view that changes every frame keeps its own target
    /// and leaves those of still views alone. Invalid
    /// extents fail before allocation; so does a frame whose
    /// own views do not fit in the budget.
    pub(crate) fn spatial_acquire_target(&mut self, width: u32, height: u32) -> GpuResult<u64> {
        self.spatial_sync_device();
        if width == 0 || height == 0 {
            return Err(GpuError::Unsupported(
                "spatial target extent must be non-zero".to_string(),
            ));
        }
        let max_dim = self.ctx.info.max_image_dimension_2d;
        if width > max_dim || height > max_dim {
            return Err(GpuError::Unsupported(format!(
                "spatial target extent {width}x{height} exceeds device limit {max_dim}"
            )));
        }
        let frame = self.frame_no;
        let free = self
            .spatial
            .targets
            .iter()
            .filter(|t| t.width == width && t.height == height && t.last_used < frame)
            .max_by_key(|t| (t.samples(), t.last_used))
            .map(|t| (t.id, t.samples()));
        // Smooth edges when they fit, plain ones otherwise. A
        // plain target that is free is only replaced when no
        // other has to go, so that views do not take turns
        // evicting each other.
        let budget = self.budget.spatial_target_bytes;
        let kept: usize = self
            .spatial
            .targets
            .iter()
            .filter(|t| free.is_some() || t.last_used == frame)
            .map(SpatialTargetGpu::bytes)
            .sum();
        let smooth = self.spatial_estimate(width, height, VK_SAMPLE_COUNT_4_BIT);
        let samples = if self.ctx.info.msaa_4x && kept + smooth <= budget {
            VK_SAMPLE_COUNT_4_BIT
        } else {
            VK_SAMPLE_COUNT_1_BIT
        };
        if let Some((id, held)) = free
            && held >= samples
        {
            let target = self.spatial.targets.iter_mut().find(|t| t.id == id);
            target.expect("just found").last_used = frame;
            return Ok(id);
        }
        self.spatial_ensure_pipelines(samples)?;
        let incoming = self.spatial_estimate(width, height, samples);
        self.spatial_trim_targets(incoming);
        let live: usize = self
            .spatial
            .targets
            .iter()
            .map(SpatialTargetGpu::bytes)
            .sum();
        if live + incoming > budget {
            return Err(GpuError::Unsupported(format!(
                "spatial target {width}x{height} does not fit in the target budget"
            )));
        }
        let mut built = self.spatial_create_target(width, height, samples)?;
        built.last_used = frame;
        self.spatial.next_target += 1;
        built.id = self.spatial.next_target;
        let id = built.id;
        self.spatial.targets.push(built);
        Ok(id)
    }

    /// Retires targets no view has used for a while, then the
    /// least recently used ones until `incoming` bytes fit.
    /// Those of this frame always stay.
    pub(crate) fn spatial_trim_targets(&mut self, incoming: usize) {
        let frame = self.frame_no;
        let budget = self.budget.spatial_target_bytes;
        loop {
            let live: usize = self
                .spatial
                .targets
                .iter()
                .map(SpatialTargetGpu::bytes)
                .sum();
            let oldest = self
                .spatial
                .targets
                .iter()
                .enumerate()
                .min_by_key(|(_, t)| t.last_used)
                .map(|(index, t)| (index, t.last_used));
            match oldest {
                Some((index, last))
                    if last + SPATIAL_TARGET_IDLE_FRAMES < frame
                        || (last < frame && live + incoming > budget) =>
                {
                    let target = self.spatial.targets.swap_remove(index);
                    self.spatial
                        .retired_targets
                        .push((frame + SPATIAL_RETIRE_MARGIN, target));
                }
                _ => return,
            }
        }
    }

    /// Bytes a target takes: the picture, and color and depth
    /// for each sample (depth of at most 8 bytes).
    fn spatial_estimate(&self, width: u32, height: u32, samples: u32) -> usize {
        let depth = if select_spatial_depth_format(&self.ctx).1 {
            8
        } else {
            4
        };
        let bytes = if samples == VK_SAMPLE_COUNT_1_BIT {
            4 + depth
        } else {
            4 + (4 + depth) * samples as usize
        };
        width as usize * height as usize * bytes
    }

    fn spatial_pipelines(&self, samples: u32) -> Option<&SpatialPipelines> {
        self.spatial.pipelines[usize::from(samples != VK_SAMPLE_COUNT_1_BIT)].as_ref()
    }

    fn spatial_target(&self, id: u64) -> Option<&SpatialTargetGpu> {
        self.spatial.targets.iter().find(|t| t.id == id)
    }

    fn spatial_create_target(
        &self,
        width: u32,
        height: u32,
        samples: u32,
    ) -> GpuResult<SpatialTargetGpu> {
        let ctx = &self.ctx;
        let pipelines = self
            .spatial_pipelines(samples)
            .expect("ensured by the caller");
        let color = GpuImage::create_color_target(ctx, width, height)?;
        let depth = GpuImage::create_transient_attachment(
            ctx,
            width,
            height,
            VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT,
            pipelines.depth_format,
            if pipelines.has_stencil {
                VK_IMAGE_ASPECT_DEPTH_BIT | VK_IMAGE_ASPECT_STENCIL_BIT
            } else {
                VK_IMAGE_ASPECT_DEPTH_BIT
            },
            samples,
        )?;
        let multisampled = if samples == VK_SAMPLE_COUNT_1_BIT {
            None
        } else {
            Some(GpuImage::create_transient_attachment(
                ctx,
                width,
                height,
                VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
                VK_FORMAT_R8G8B8A8_UNORM,
                VK_IMAGE_ASPECT_COLOR_BIT,
                samples,
            )?)
        };
        let views = match &multisampled {
            Some(image) => vec![image.view, depth.view, color.view],
            None => vec![color.view, depth.view],
        };
        let framebuffer = create_framebuffer(ctx, pipelines.render_pass, &views, width, height)?;
        Ok(SpatialTargetGpu {
            id: 0,
            color,
            depth,
            multisampled,
            framebuffer,
            width,
            height,
            last_used: 0,
            shows: None,
            set: VK_NULL_HANDLE,
            device: ctx.device,
            destroy_framebuffer: ctx.lib.destroy_framebuffer,
        })
    }

    /// Builds what all targets share on first spatial use.
    fn spatial_ensure_pipelines(&mut self, samples: u32) -> GpuResult<()> {
        if self.spatial_pipelines(samples).is_some() {
            return Ok(());
        }
        if self.spatial.lighting.is_none() {
            self.spatial.lighting = Some(SpatialLighting::create(&self.ctx)?);
        }
        let maps_layout = self.spatial_ensure_textures()?;
        let lighting_layout = self
            .spatial
            .lighting
            .as_ref()
            .expect("just ensured")
            .set_layout;
        if self.spatial.shadows.is_none() {
            self.spatial.shadows = Some(self.spatial_create_shadows(lighting_layout)?);
        }
        let ctx = &self.ctx;
        let lib = &ctx.lib;
        let (depth_format, has_stencil) = select_spatial_depth_format(ctx);
        // Dropping it on an error destroys what exists.
        let mut built = SpatialPipelines {
            render_pass: VK_NULL_HANDLE,
            layout: VK_NULL_HANDLE,
            cw: VK_NULL_HANDLE,
            ccw: VK_NULL_HANDLE,
            skinned_cw: VK_NULL_HANDLE,
            skinned_ccw: VK_NULL_HANDLE,
            depth_format,
            has_stencil,
            device: ctx.device,
            destroy_render_pass: lib.destroy_render_pass,
            destroy_pipeline: lib.destroy_pipeline,
            destroy_layout: lib.destroy_pipeline_layout,
        };
        // SAFETY: stack create-infos; checked results.
        unsafe {
            let resolves = samples != VK_SAMPLE_COUNT_1_BIT;
            let picture = VkAttachmentDescription {
                flags: 0,
                format: VK_FORMAT_R8G8B8A8_UNORM,
                samples: VK_SAMPLE_COUNT_1_BIT,
                load_op: VK_ATTACHMENT_LOAD_OP_CLEAR,
                store_op: VK_ATTACHMENT_STORE_OP_STORE,
                stencil_load_op: 0,
                stencil_store_op: 0,
                initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
                // Sampled by the 2D passes that follow.
                final_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            };
            let depth_desc = VkAttachmentDescription {
                flags: 0,
                format: depth_format,
                samples,
                load_op: VK_ATTACHMENT_LOAD_OP_CLEAR,
                store_op: VK_ATTACHMENT_STORE_OP_DONT_CARE,
                stencil_load_op: if has_stencil {
                    VK_ATTACHMENT_LOAD_OP_CLEAR
                } else {
                    VK_ATTACHMENT_LOAD_OP_DONT_CARE
                },
                stencil_store_op: VK_ATTACHMENT_STORE_OP_DONT_CARE,
                initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
                final_layout: VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
            };
            let drawn = VkAttachmentDescription {
                samples,
                store_op: VK_ATTACHMENT_STORE_OP_DONT_CARE,
                final_layout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
                ..picture
            };
            let resolved = VkAttachmentDescription {
                load_op: VK_ATTACHMENT_LOAD_OP_DONT_CARE,
                ..picture
            };
            let attachments = if resolves {
                [drawn, depth_desc, resolved]
            } else {
                [picture, depth_desc, resolved]
            };
            let resolve_ref = VkAttachmentReference {
                attachment: 2,
                layout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
            };
            let color_ref = VkAttachmentReference {
                attachment: 0,
                layout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
            };
            let depth_ref = VkAttachmentReference {
                attachment: 1,
                layout: VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
            };
            let subpass = VkSubpassDescription {
                flags: 0,
                pipeline_bind_point: VK_PIPELINE_BIND_POINT_GRAPHICS,
                input_attachment_count: 0,
                p_input_attachments: ptr::null(),
                color_attachment_count: 1,
                p_color_attachments: &color_ref,
                p_resolve_attachments: if resolves { &resolve_ref } else { ptr::null() },
                p_depth_stencil_attachment: &depth_ref,
                preserve_attachment_count: 0,
                p_preserve_attachments: ptr::null(),
            };
            let dependencies = [
                VkSubpassDependency {
                    src_subpass: VK_SUBPASS_EXTERNAL,
                    dst_subpass: 0,
                    src_stage_mask: VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT
                        | VK_PIPELINE_STAGE_LATE_FRAGMENT_TESTS_BIT,
                    dst_stage_mask: VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT
                        | VK_PIPELINE_STAGE_EARLY_FRAGMENT_TESTS_BIT,
                    src_access_mask: VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
                    dst_access_mask: VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT
                        | VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_READ_BIT
                        | VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
                    dependency_flags: 0,
                },
                VkSubpassDependency {
                    src_subpass: 0,
                    dst_subpass: VK_SUBPASS_EXTERNAL,
                    src_stage_mask: VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT
                        | VK_PIPELINE_STAGE_LATE_FRAGMENT_TESTS_BIT,
                    dst_stage_mask: VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                    src_access_mask: VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
                    dst_access_mask: VK_ACCESS_SHADER_READ_BIT,
                    dependency_flags: 0,
                },
            ];
            let rp_info = VkRenderPassCreateInfo {
                s_type: VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                attachment_count: if resolves { 3 } else { 2 },
                p_attachments: attachments.as_ptr(),
                subpass_count: 1,
                p_subpasses: &subpass,
                dependency_count: dependencies.len() as u32,
                p_dependencies: dependencies.as_ptr(),
            };
            let create_rp = lib.dev(&lib.create_render_pass, "vkCreateRenderPass")?;
            check(
                create_rp(ctx.device, &rp_info, ptr::null(), &mut built.render_pass),
                "vkCreateRenderPass(spatial)",
            )?;
            // One shared push-constant layout; one
            // pipeline per front face.
            let push_ranges = [
                VkPushConstantRange {
                    stage_flags: VK_SHADER_STAGE_VERTEX_BIT,
                    offset: 0,
                    size: SPATIAL_PUSH_BYTES as u32,
                },
                VkPushConstantRange {
                    stage_flags: VK_SHADER_STAGE_FRAGMENT_BIT,
                    offset: SPATIAL_PUSH_BYTES as u32,
                    size: SPATIAL_MAPS_PUSH_BYTES as u32,
                },
            ];
            let set_layouts = [lighting_layout, maps_layout];
            let layout_info = VkPipelineLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                set_layout_count: set_layouts.len() as u32,
                p_set_layouts: set_layouts.as_ptr(),
                push_constant_range_count: push_ranges.len() as u32,
                p_push_constant_ranges: push_ranges.as_ptr(),
            };
            let create_layout = lib.dev(&lib.create_pipeline_layout, "vkCreatePipelineLayout")?;
            check(
                create_layout(ctx.device, &layout_info, ptr::null(), &mut built.layout),
                "vkCreatePipelineLayout(spatial)",
            )?;
        }
        let create = |front_face| {
            let kind = SpatialPipelineKind::Picture {
                front_face,
                samples,
            };
            self.spatial_create_pipeline(built.render_pass, built.layout, kind, false)
        };
        let cw = create(VK_FRONT_FACE_CLOCKWISE);
        let ccw = create(VK_FRONT_FACE_COUNTER_CLOCKWISE);
        built.cw = *cw.as_ref().unwrap_or(&VK_NULL_HANDLE);
        built.ccw = *ccw.as_ref().unwrap_or(&VK_NULL_HANDLE);
        cw.and(ccw)?;
        self.spatial.pipelines[usize::from(samples != VK_SAMPLE_COUNT_1_BIT)] = Some(built);
        Ok(())
    }

    /// Builds the pipelines for meshes with a pose, next to those
    /// without one.
    fn spatial_ensure_skinned(&mut self, samples: u32) -> GpuResult<()> {
        let index = usize::from(samples != VK_SAMPLE_COUNT_1_BIT);
        let held = self.spatial.pipelines[index].as_ref();
        let held = held.expect("built with the target");
        let (mut cw, mut ccw) = (held.skinned_cw, held.skinned_ccw);
        // What is built is kept even if the other fails.
        let mut built = Ok(());
        for (pipeline, front_face) in [
            (&mut cw, VK_FRONT_FACE_CLOCKWISE),
            (&mut ccw, VK_FRONT_FACE_COUNTER_CLOCKWISE),
        ] {
            if pipeline.is_null() && built.is_ok() {
                let kind = SpatialPipelineKind::Picture {
                    front_face,
                    samples,
                };
                built = self
                    .spatial_create_pipeline(held.render_pass, held.layout, kind, true)
                    .map(|made| *pipeline = made);
            }
        }
        let held = self.spatial.pipelines[index].as_mut();
        let held = held.expect("built with the target");
        (held.skinned_cw, held.skinned_ccw) = (cw, ccw);
        built
    }

    /// Spatial pipeline: vertices and instances as above, depth
    /// test LESS with writes, no blending (opaque).
    /// Pictures cull BACK faces; the front one is a parameter: CCW
    /// for det>=0 models and CW for reflections. Shadows have
    /// neither colors nor a fragment shader, and both sides of
    /// open meshes cast them.
    /// Dynamic viewport/scissor so resizes do not rebuild.
    pub(super) fn spatial_create_pipeline(
        &self,
        render_pass: VkRenderPass,
        layout: VkPipelineLayout,
        kind: SpatialPipelineKind,
        skinned: bool,
    ) -> GpuResult<VkPipeline> {
        let ctx = &self.ctx;
        let (front_face, samples, colored) = match kind {
            SpatialPipelineKind::Picture {
                front_face,
                samples,
            } => (front_face, samples, true),
            SpatialPipelineKind::Shadow => (VK_FRONT_FACE_CLOCKWISE, VK_SAMPLE_COUNT_1_BIT, false),
        };
        // SAFETY: same pattern as GpuPipeline::create.
        unsafe {
            let lib = &ctx.lib;
            let vert = shader_module(
                ctx,
                if skinned {
                    SPATIAL_SKINNED_VERT_SPIRV
                } else {
                    SPATIAL_VERT_SPIRV
                },
                "vkCreateShaderModule(spatial.vert)",
            )?;
            let frag = match shader_module(
                ctx,
                SPATIAL_FRAG_SPIRV,
                "vkCreateShaderModule(spatial.frag)",
            ) {
                Ok(m) => m,
                Err(e) => {
                    if let Some(d) = lib.destroy_shader_module {
                        d(ctx.device, vert, ptr::null());
                    }
                    return Err(e);
                }
            };
            let main_name = std::ffi::CString::new("main").unwrap();
            let stages = [
                VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    stage: VK_SHADER_STAGE_VERTEX_BIT,
                    module: vert,
                    p_name: main_name.as_ptr(),
                    p_specialization_info: ptr::null(),
                },
                VkPipelineShaderStageCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    stage: VK_SHADER_STAGE_FRAGMENT_BIT,
                    module: frag,
                    p_name: main_name.as_ptr(),
                    p_specialization_info: ptr::null(),
                },
            ];
            let bindings = [
                VkVertexInputBindingDescription {
                    binding: 0,
                    stride: SPATIAL_VERTEX_STRIDE as u32,
                    input_rate: VK_VERTEX_INPUT_RATE_VERTEX,
                },
                VkVertexInputBindingDescription {
                    binding: 1,
                    stride: (SPATIAL_INSTANCE_FLOATS * 4) as u32,
                    input_rate: VK_VERTEX_INPUT_RATE_INSTANCE,
                },
                VkVertexInputBindingDescription {
                    binding: 2,
                    stride: SPATIAL_VERTEX_JOINTS_STRIDE as u32,
                    input_rate: VK_VERTEX_INPUT_RATE_VERTEX,
                },
            ];
            let joints = [
                (8, VK_FORMAT_R16G16B16A16_UINT, 0),
                (9, VK_FORMAT_R32G32B32A32_SFLOAT, 8),
            ]
            .map(
                |(location, format, offset)| VkVertexInputAttributeDescription {
                    location,
                    binding: 2,
                    format,
                    offset,
                },
            );
            // Rigid meshes have neither the last binding nor its
            // attributes.
            let bindings = &bindings[..if skinned { 3 } else { 2 }];
            let joints = joints.into_iter().filter(|_| skinned);
            let per_vertex = [
                VK_FORMAT_R32G32B32_SFLOAT,
                VK_FORMAT_R32G32B32_SFLOAT,
                VK_FORMAT_R32G32_SFLOAT,
            ];
            let per_vertex =
                (0..)
                    .zip(per_vertex)
                    .map(|(i, format)| VkVertexInputAttributeDescription {
                        location: i,
                        binding: 0,
                        format,
                        offset: i * 12,
                    });
            let per_instance = (0..SPATIAL_INSTANCE_FLOATS as u32 / 4).map(|i| {
                VkVertexInputAttributeDescription {
                    location: 3 + i,
                    binding: 1,
                    format: VK_FORMAT_R32G32B32A32_SFLOAT,
                    offset: i * 16,
                }
            });
            let attributes: Vec<_> = per_vertex.chain(per_instance).chain(joints).collect();
            let vertex_input = VkPipelineVertexInputStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                vertex_binding_description_count: bindings.len() as u32,
                p_vertex_binding_descriptions: bindings.as_ptr(),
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
                cull_mode: if colored {
                    VK_CULL_MODE_BACK_BIT
                } else {
                    VK_CULL_MODE_NONE
                },
                front_face,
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
                rasterization_samples: samples,
                sample_shading_enable: VK_FALSE,
                min_sample_shading: 1.0,
                p_sample_mask: ptr::null(),
                alpha_to_coverage_enable: VK_FALSE,
                alpha_to_one_enable: VK_FALSE,
            };
            let stencil_state = VkStencilOpState {
                fail_op: VK_STENCIL_OP_KEEP,
                pass_op: VK_STENCIL_OP_KEEP,
                depth_fail_op: VK_STENCIL_OP_KEEP,
                compare_op: VK_COMPARE_OP_ALWAYS,
                compare_mask: 0,
                write_mask: 0,
                reference: 0,
            };
            let depth_stencil = VkPipelineDepthStencilStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                depth_test_enable: VK_TRUE,
                depth_write_enable: VK_TRUE,
                depth_compare_op: VK_COMPARE_OP_LESS,
                depth_bounds_test_enable: VK_FALSE,
                stencil_test_enable: VK_FALSE,
                front: stencil_state,
                back: stencil_state,
                min_depth_bounds: 0.0,
                max_depth_bounds: 1.0,
            };
            let blend_attachment = VkPipelineColorBlendAttachmentState {
                blend_enable: VK_FALSE,
                src_color_blend_factor: VK_BLEND_FACTOR_ONE,
                dst_color_blend_factor: VK_BLEND_FACTOR_ONE,
                color_blend_op: VK_BLEND_OP_ADD,
                src_alpha_blend_factor: VK_BLEND_FACTOR_ONE,
                dst_alpha_blend_factor: VK_BLEND_FACTOR_ONE,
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
                attachment_count: u32::from(colored),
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
            let pipeline_info = VkGraphicsPipelineCreateInfo {
                s_type: VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage_count: if colored { stages.len() as u32 } else { 1 },
                p_stages: stages.as_ptr(),
                p_vertex_input_state: &vertex_input,
                p_input_assembly_state: &input_assembly,
                p_tessellation_state: ptr::null(),
                p_viewport_state: &viewport_state,
                p_rasterization_state: &rasterization,
                p_multisample_state: &multisample,
                p_depth_stencil_state: &depth_stencil,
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
                VK_NULL_HANDLE,
                1,
                &pipeline_info,
                ptr::null(),
                &mut pipeline,
            );
            if let Some(d) = lib.destroy_shader_module {
                d(ctx.device, vert, ptr::null());
                d(ctx.device, frag, ptr::null());
            }
            if created != VK_SUCCESS {
                // Layout is owned by `SpatialPipelines` and
                // shared by both pipelines: never destroyed here.
                return Err(GpuError::Vk(created, "vkCreateGraphicsPipelines(spatial)"));
            }
            Ok(pipeline)
        }
    }

    /// Resolves the eligible instances of a packet into one
    /// draw for each mesh with the same maps, uploading the
    /// meshes and textures the cache lacks. Instances with a pose
    /// are drawn apart from those of the mesh at rest. Among
    /// surfaces at the same depth, the mesh that comes first in the
    /// scene wins. Shadows do not need the maps (`mapped`).
    fn spatial_draws(
        &mut self,
        resources: &SpatialResources,
        scene: &crate::SpatialScene,
        packet: &crate::PreparedScene,
        eye: Vec3,
        mapped: bool,
    ) -> GpuResult<Vec<SpatialDraw>> {
        type Group = (MeshId, bool, bool, [Option<TextureId>; 3]);
        let mut groups: Vec<(Group, Vec<&crate::PreparedInstance>)> = Vec::new();
        let mut found: HashMap<Group, usize> = HashMap::new();
        for entry in packet.eligible() {
            let det = entry.transform.determinant();
            if det == 0.0 || !det.is_finite() {
                continue;
            }
            let posed = scene.posed(resources, entry.instance, entry.mesh);
            let key = (
                entry.mesh,
                det < 0.0,
                posed.is_some(),
                if mapped {
                    entry.material.maps()
                } else {
                    [None; 3]
                },
            );
            let group = *found.entry(key).or_insert_with(|| {
                groups.push((key, Vec::new()));
                groups.len() - 1
            });
            groups[group].1.push(entry);
        }
        let mut draws = Vec::with_capacity(groups.len());
        for ((mesh, reflected, posed, maps), entries) in groups {
            if self.spatial_ensure_mesh(resources, mesh)?.is_none() {
                continue; // Empty mesh: nothing to draw.
            }
            // Maps need to know where the picture goes.
            let placed = resources.get(mesh).is_some_and(|m| m.tex_coords.is_some());
            let maps = if placed { maps } else { [None; 3] };
            let maps = self.spatial_maps(resources, maps)?;
            let key = SpatialMeshKey::new(resources.store_id(), mesh);
            let Some(gpu) = self.spatial.meshes.get(&key) else {
                continue;
            };
            let first = (self.spatial.instances.len() / SPATIAL_INSTANCE_FLOATS) as u32;
            let mut pose = None;
            if posed {
                let data = &mut self.spatial.poses;
                let start = (data.len() / SPATIAL_JOINT_FLOATS) as u32;
                let mut joints = 0;
                for entry in &entries {
                    let found = scene.posed(resources, entry.instance, entry.mesh);
                    let (places, _) = found.expect("grouped by it");
                    joints = places.len() as u32;
                    if (data.len() + places.len() * SPATIAL_JOINT_FLOATS) * size_of::<f32>()
                        > MAX_SPATIAL_POSE_BYTES
                    {
                        return Err(GpuError::Unsupported(
                            "spatial pose budget exceeded".to_string(),
                        ));
                    }
                    for place in places {
                        extend_with_rows(data, place, place.translation);
                    }
                }
                pose = Some(SpatialPose {
                    offset: gpu.joints_offset,
                    joints: [start.wrapping_sub(first.wrapping_mul(joints)), joints],
                });
            }
            let data = &mut self.spatial.instances;
            draws.push(SpatialDraw {
                vertex: gpu.vertex.buffer,
                index: gpu.index.buffer,
                index_count: gpu.index_count,
                first_instance: first,
                instances: entries.len() as u32,
                reflected,
                maps,
                pose,
            });
            for entry in entries {
                let place = &entry.transform;
                extend_with_rows(data, place, place.translation - eye);
                data.extend_from_slice(&entry.material.packed());
            }
        }
        Ok(draws)
    }

    /// Records one color+depth pass over an acquired target.
    fn spatial_record_pass(&self, cmd: VkCommandBuffer, pass: &SpatialPass) -> GpuResult<()> {
        let target = self.spatial_target(pass.target).expect("acquired above");
        let pipelines = self
            .spatial_pipelines(target.samples())
            .expect("acquired above");
        let clears = [
            VkClearValue {
                color: VkClearColorValueF32 {
                    // Transparent: the view has its own background.
                    float32: [0.0; 4],
                },
            },
            depth_clear_value(1.0),
        ];
        let stage = SpatialStage {
            render_pass: pipelines.render_pass,
            framebuffer: target.framebuffer,
            extent: (target.width, target.height),
            clears: &clears,
            layout: pipelines.layout,
            mapped: true,
            view_proj: &pass.view_proj,
            lighting: pass.lighting,
        };
        self.spatial_record_stage(cmd, &stage, &pass.draws, |item| {
            match (item.pose.is_some(), item.reflected) {
                (false, true) => pipelines.cw,
                (false, false) => pipelines.ccw,
                (true, true) => pipelines.skinned_cw,
                (true, false) => pipelines.skinned_ccw,
            }
        })
    }

    /// Records the shadow map of a view, empty when it has none.
    fn spatial_record_shadow(&self, cmd: VkCommandBuffer, pass: &SpatialPass) -> GpuResult<()> {
        let shadows = self.spatial.shadows.as_ref();
        let shadows = shadows.expect("built with the target");
        let (view_proj, draws) = match &pass.shadow {
            Some((view_proj, draws)) => (view_proj, draws.as_slice()),
            None => (&pass.view_proj, &[][..]),
        };
        let stage = SpatialStage {
            render_pass: shadows.render_pass,
            framebuffer: shadows.framebuffer,
            extent: (shadows.side, shadows.side),
            clears: &[depth_clear_value(1.0)],
            layout: shadows.layout,
            mapped: false,
            view_proj,
            lighting: pass.lighting,
        };
        self.spatial_record_stage(cmd, &stage, draws, |item| {
            shadows.pipelines[usize::from(item.pose.is_some())]
        })
    }

    fn spatial_record_stage(
        &self,
        cmd: VkCommandBuffer,
        stage: &SpatialStage,
        draws: &[SpatialDraw],
        pipeline_of: impl Fn(&SpatialDraw) -> VkPipeline,
    ) -> GpuResult<()> {
        // SAFETY: the draws reference cache-owned buffers that
        // stay alive (retirement is frame-margined).
        unsafe {
            let lib = &self.ctx.lib;
            let extent = VkExtent2D {
                width: stage.extent.0,
                height: stage.extent.1,
            };
            let begin_info = VkRenderPassBeginInfo {
                s_type: VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO,
                p_next: ptr::null(),
                render_pass: stage.render_pass,
                framebuffer: stage.framebuffer,
                render_area: VkRect2D {
                    offset: VkOffset2D { x: 0, y: 0 },
                    extent,
                },
                clear_value_count: stage.clears.len() as u32,
                p_clear_values: stage.clears.as_ptr(),
            };
            lib.dev(&lib.cmd_begin_render_pass, "vkCmdBeginRenderPass")?(
                cmd,
                &begin_info,
                VK_SUBPASS_CONTENTS_INLINE,
            );
            let viewport = VkViewport {
                x: 0.0,
                y: 0.0,
                width: extent.width as f32,
                height: extent.height as f32,
                min_depth: 0.0,
                max_depth: 1.0,
            };
            lib.dev(&lib.cmd_set_viewport, "vkCmdSetViewport")?(cmd, 0, 1, &viewport);
            let scissor = VkRect2D {
                offset: VkOffset2D { x: 0, y: 0 },
                extent,
            };
            lib.dev(&lib.cmd_set_scissor, "vkCmdSetScissor")?(cmd, 0, 1, &scissor);
            let bind_pipeline = lib.dev(&lib.cmd_bind_pipeline, "vkCmdBindPipeline")?;
            let push_constants = lib.dev(&lib.cmd_push_constants, "vkCmdPushConstants")?;
            let bind_vertex = lib.dev(&lib.cmd_bind_vertex_buffers, "vkCmdBindVertexBuffers")?;
            let bind_index = lib.dev(&lib.cmd_bind_index_buffer, "vkCmdBindIndexBuffer")?;
            let draw_indexed = lib.dev(&lib.cmd_draw_indexed, "vkCmdDrawIndexed")?;
            let mut push = [0f32; SPATIAL_CAMERA_PUSH_BYTES / 4];
            for (c, column) in push.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let col = stage.view_proj.col(c);
                *column = [col.x, col.y, col.z, col.w];
            }
            push_constants(
                cmd,
                stage.layout,
                VK_SHADER_STAGE_VERTEX_BIT,
                0,
                SPATIAL_CAMERA_PUSH_BYTES as u32,
                push.as_ptr() as *const std::ffi::c_void,
            );
            if let Some(lighting) = &self.spatial.lighting {
                let offset = (stage.lighting * SPATIAL_LIGHTING_STRIDE) as u32;
                lib.dev(&lib.cmd_bind_descriptor_sets, "vkCmdBindDescriptorSets")?(
                    cmd,
                    VK_PIPELINE_BIND_POINT_GRAPHICS,
                    stage.layout,
                    0,
                    1,
                    &lighting.set,
                    1,
                    &offset,
                );
            }
            if let Some(instances) = &self.spatial.instance_buffer {
                bind_vertex(cmd, 1, 1, &instances.buffer, &0);
            }
            let bind_sets = lib.dev(&lib.cmd_bind_descriptor_sets, "vkCmdBindDescriptorSets")?;
            let textures = self
                .spatial
                .textures
                .as_ref()
                .expect("built with the pipelines");
            let mut current: Option<VkPipeline> = None;
            for item in draws {
                let pipeline = pipeline_of(item);
                if current != Some(pipeline) {
                    bind_pipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
                    current = Some(pipeline);
                }
                if stage.mapped {
                    bind_sets(
                        cmd,
                        VK_PIPELINE_BIND_POINT_GRAPHICS,
                        stage.layout,
                        1,
                        1,
                        &textures.set(item.maps),
                        0,
                        ptr::null(),
                    );
                    push_constants(
                        cmd,
                        stage.layout,
                        VK_SHADER_STAGE_FRAGMENT_BIT,
                        SPATIAL_PUSH_BYTES as u32,
                        SPATIAL_MAPS_PUSH_BYTES as u32,
                        (&raw const item.maps.used).cast(),
                    );
                }
                if let Some(pose) = item.pose {
                    push_constants(
                        cmd,
                        stage.layout,
                        VK_SHADER_STAGE_VERTEX_BIT,
                        SPATIAL_CAMERA_PUSH_BYTES as u32,
                        size_of_val(&pose.joints) as u32,
                        pose.joints.as_ptr().cast(),
                    );
                    bind_vertex(cmd, 2, 1, &item.vertex, &pose.offset);
                }
                bind_vertex(cmd, 0, 1, &item.vertex, &0);
                bind_index(cmd, item.index, 0, VK_INDEX_TYPE_UINT32);
                draw_indexed(
                    cmd,
                    item.index_count,
                    item.instances,
                    0,
                    0,
                    item.first_instance,
                );
            }
            lib.dev(&lib.cmd_end_render_pass, "vkCmdEndRenderPass")?(cmd);
        }
        Ok(())
    }

    fn spatial_view_key(
        &self,
        content: &crate::core::SpatialContent,
        rect: &crate::engine::painter::RoundedRect,
    ) -> SpatialViewKey {
        let physical = |size: i128| (size as f32 * self.density).round().max(0.0) as u32;
        SpatialViewKey {
            content: content.fingerprint(),
            logical: (rect.width as i128, rect.height as i128),
            physical: (physical(rect.width as i128), physical(rect.height as i128)),
        }
    }

    /// What the image pipelines sample for a view of this
    /// frame. `None` when it is off screen or did not fit.
    pub(crate) fn spatial_view_set(
        &self,
        content: &crate::core::SpatialContent,
        rect: &crate::engine::painter::RoundedRect,
    ) -> Option<VkDescriptorSet> {
        let key = self.spatial_view_key(content, rect);
        self.spatial
            .targets
            .iter()
            .find(|t| t.shows == Some(key))
            .map(|t| t.set)
    }

    /// Gives every 3D view on screen a target and collects the
    /// draws of those whose picture changed. A view that does
    /// not fit or cannot be prepared is reported and left out;
    /// the rest of the frame still draws.
    pub(crate) fn spatial_prepare_views(
        &mut self,
        commands: &[super::DrawCommand],
    ) -> GpuResult<()> {
        self.spatial.passes.clear();
        self.spatial.instances.clear();
        self.spatial.poses.clear();
        self.spatial.lighting_data.clear();
        if let Some(textures) = &mut self.spatial.textures {
            textures.start_frame();
        }
        // Pictures that are still good are claimed first, so that
        // a changed view never takes the target of one after it.
        let mut changed = Vec::new();
        for (idx, command) in commands.iter().enumerate() {
            let super::DrawCommand::DrawSpatial {
                content,
                rect,
                transform,
            } = command
            else {
                continue;
            };
            let bounds = transform.map_rect(crate::core::Rect::new(
                rect.x as f32,
                rect.y as f32,
                rect.width as f32,
                rect.height as f32,
            ));
            let on_screen = bounds.width > 0.0
                && bounds.height > 0.0
                && bounds.right() > 0.0
                && bounds.bottom() > 0.0
                && bounds.x < self.logical.0 as f32
                && bounds.y < self.logical.1 as f32;
            let key = self.spatial_view_key(content, rect);
            if !on_screen || key.physical.0 == 0 || key.physical.1 == 0 {
                continue;
            }
            let frame = self.frame_no;
            if let Some(target) = self
                .spatial
                .targets
                .iter_mut()
                .find(|t| t.shows == Some(key))
            {
                target.last_used = frame;
            } else if self.partial_keeps(idx) {
                changed.push((content, key));
            }
        }
        for (content, key) in changed {
            if self.spatial.passes.iter().any(|p| p.key == key) {
                continue;
            }
            match self.spatial_prepare_view(content, key) {
                Ok(()) => {}
                Err(GpuError::Unsupported(_)) => self.unsupported("DrawSpatial"),
                Err(error) => return Err(error),
            }
        }
        write_frame_buffer(
            &self.ctx,
            &mut self.spatial.instance_buffer,
            &self.spatial.instances,
            VK_BUFFER_USAGE_VERTEX_BUFFER_BIT,
        )?;
        if let Some(textures) = &mut self.spatial.textures {
            textures.write_sets(&self.ctx)?;
        }
        let shaded = self.spatial.passes.iter().any(|p| p.shadow.is_some());
        let new_map = self.spatial_fit_shadow_map(shaded)?;
        match &mut self.spatial.lighting {
            Some(lighting) => {
                if new_map && let Some(shadows) = &self.spatial.shadows {
                    lighting.bind_shadow_map(&self.ctx, shadows)?;
                }
                lighting.upload(&self.ctx, &self.spatial.lighting_data, &self.spatial.poses)
            }
            None => Ok(()),
        }
    }

    fn spatial_prepare_view(
        &mut self,
        content: &crate::core::SpatialContent,
        key: SpatialViewKey,
    ) -> GpuResult<()> {
        let aspect = key.logical.0 as f32 / key.logical.1 as f32;
        let camera = content
            .camera_for(aspect)
            .ok_or_else(|| GpuError::Unsupported("camera has no finite matrices".to_string()))?;
        let packet = content
            .scene
            .prepare(&content.resources, Some(&camera.frustum));
        let draws = self.spatial_draws(
            &content.resources,
            &content.scene,
            &packet,
            camera.position,
            true,
        )?;
        let side = self.spatial_shadow_side();
        let map = ShadowView::fit(&content.scene, &content.resources, &camera, &packet, side);
        let mut shadow = None;
        if let Some(map) = &map {
            let (scene, eye) = (&content.scene, camera.position);
            let draws = self.spatial_draws(&content.resources, scene, &map.casters, eye, false)?;
            shadow = Some((map.view_proj, draws));
        }
        let id = self.spatial_acquire_target(key.physical.0, key.physical.1)?;
        if draws.iter().any(|draw| draw.pose.is_some()) {
            let samples = self.spatial_target(id).expect("acquired above").samples();
            self.spatial_ensure_skinned(samples)?;
        }
        for draw in shadow.iter().flat_map(|(_, draws)| draws) {
            self.spatial_ensure_shadow_pipeline(draw.pose.is_some())?;
        }
        let view = {
            let target = self.spatial_target(id).expect("acquired above");
            target.set.is_null().then_some(target.color.view)
        };
        let set = match view {
            Some(view) => {
                // Plain and stencil image pipelines declare the
                // same layout, so one set serves both.
                let layout = self
                    .image_pipeline
                    .as_ref()
                    .expect("ensured for DrawSpatial")
                    .set_layout;
                Some(self.alloc_sampler_set(layout, view)?)
            }
            None => None,
        };
        let target = self
            .spatial
            .targets
            .iter_mut()
            .find(|t| t.id == id)
            .expect("acquired above");
        if let Some(set) = set {
            target.set = set;
        }
        let data = &mut self.spatial.lighting_data;
        let lighting = data.len() * 4 / SPATIAL_LIGHTING_STRIDE;
        data.extend(content.scene.packed_lighting(
            camera.position,
            camera.backward,
            !camera.is_perspective,
            map.as_ref(),
        ));
        data.resize((lighting + 1) * SPATIAL_LIGHTING_STRIDE / 4, 0.0);
        self.spatial.passes.push(SpatialPass {
            target: id,
            key,
            view_proj: camera.view_proj_from_eye(),
            lighting,
            draws,
            shadow,
        });
        Ok(())
    }

    /// Draws the changed views into their targets.
    pub(crate) fn spatial_record_views(&mut self, cmd: VkCommandBuffer) -> GpuResult<()> {
        for pass in std::mem::take(&mut self.spatial.passes) {
            // The first time the map is only cleared: every view
            // has it bound.
            let fresh = self.spatial.shadows.as_ref().is_some_and(|s| !s.drawn);
            if fresh || pass.shadow.is_some() {
                self.spatial_record_shadow(cmd, &pass)?;
                if let Some(shadows) = &mut self.spatial.shadows {
                    shadows.drawn = true;
                }
            }
            self.spatial_record_pass(cmd, &pass)?;
            let casters = pass.shadow.as_ref().map_or(0, |(_, draws)| draws.len());
            self.stats.draw_calls += pass.draws.len() + casters;
            self.spatial.views_drawn += 1;
            // Only now: a frame that was never recorded leaves
            // the previous picture in the target.
            if let Some(target) = self
                .spatial
                .targets
                .iter_mut()
                .find(|t| t.id == pass.target)
            {
                target.shows = Some(pass.key);
            }
        }
        Ok(())
    }

    /// Frees every target. Only with the device idle.
    pub(crate) fn spatial_release_targets(&mut self) {
        for target in std::mem::take(&mut self.spatial.targets) {
            self.free_sets_filtered(&[target.set]);
        }
        self.spatial_process_retired_forced();
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::core::mesh::fixtures;

    fn strict() -> bool {
        std::env::var("KAIRUX_STRICT_GPU").is_ok_and(|v| v != "0")
    }

    pub(in super::super) fn backend_or_skip() -> Option<GpuBackend> {
        match GpuBackend::new(64, 64, crate::Color(0, 0, 0), 1.0) {
            Ok(b) => Some(b),
            Err(e) => {
                if strict() {
                    panic!("KAIRUX_STRICT_GPU=1 requires Vulkan: {e}");
                }
                eprintln!("SKIP spatial test (no Vulkan device): {e}");
                None
            }
        }
    }

    #[test]
    fn retirement_backlog_gate_blocks_uploads_only() {
        assert!(retirement_backlog_allows_uploads(0));
        assert!(retirement_backlog_allows_uploads(MAX_SPATIAL_RETIRED_BYTES));
        assert!(!retirement_backlog_allows_uploads(
            MAX_SPATIAL_RETIRED_BYTES + 1
        ));
        // Integration: poke the backlog over cap (in-module
        // fixture, like generation-exhaustion pokes); new
        // uploads refuse while cache hits still serve.
        let Some(mut backend) = backend_or_skip() else {
            return;
        };
        let mut resources = SpatialResources::new();
        let cube = resources.insert(fixtures::cube()).unwrap();
        backend.spatial_ensure_mesh(&resources, cube).unwrap();
        backend.spatial.retired_bytes = MAX_SPATIAL_RETIRED_BYTES + 1;
        // Cache hit still serves.
        assert!(backend.spatial_ensure_mesh(&resources, cube).is_ok());
        // Replacement (needs upload) is refused by the gate.
        resources.replace(cube, fixtures::quad()).unwrap();
        assert!(backend.spatial_ensure_mesh(&resources, cube).is_err());
    }

    #[test]
    fn budget_admission_is_checked() {
        assert!(spatial_budget_admits(0, 0, 12, 4));
        assert!(spatial_budget_admits(
            MAX_SPATIAL_VERTEX_BYTES - 12,
            0,
            12,
            4
        ));
        assert!(!spatial_budget_admits(
            MAX_SPATIAL_VERTEX_BYTES - 12,
            0,
            13,
            4
        ));
        assert!(!spatial_budget_admits(usize::MAX - 1, 0, 12, 0));
    }

    #[test]
    fn meshes_and_targets_are_reused_replaced_and_retired() {
        let Some(mut backend) = backend_or_skip() else {
            return;
        };
        let mut resources = SpatialResources::new();
        let cube = resources.insert(fixtures::cube()).unwrap();
        let tri = resources.insert(fixtures::triangle()).unwrap();
        backend.spatial_ensure_mesh(&resources, cube).unwrap();
        backend.spatial_ensure_mesh(&resources, tri).unwrap();
        backend.spatial_acquire_target(64, 64).unwrap();

        let d = backend.spatial_diagnostics();
        eprintln!("spatial diagnostics: {d:?}");
        assert_eq!(d.meshes, 2);
        assert!(d.depth_format != 0, "depth format selected by capability");
        assert_eq!(d.target_width, 64);

        // Reuse: no new upload when revision unchanged.
        backend.spatial_ensure_mesh(&resources, cube).unwrap();
        assert_eq!(backend.spatial_diagnostics().uploads, d.uploads);

        // Replacement: revision bump forces re-upload and
        // retires the old buffers.
        resources.replace(cube, fixtures::cube()).unwrap();
        backend.spatial_ensure_mesh(&resources, cube).unwrap();
        let d2 = backend.spatial_diagnostics();
        assert_eq!(d2.uploads, d.uploads + 1);
        assert!(d2.retired_bytes > 0, "replaced buffers pending retirement");

        backend.spatial_process_retired_forced();
        assert_eq!(backend.spatial_diagnostics().retired_bytes, 0);

        // Stale handle and empty mesh contracts.
        let stale = MeshId {
            slot: cube.slot,
            generation: cube.generation + 9,
        };
        assert!(backend.spatial_ensure_mesh(&resources, stale).is_err());
        let empty = resources.insert(MeshData::default()).unwrap();
        assert_eq!(
            backend.spatial_ensure_mesh(&resources, empty).unwrap(),
            None
        );

        // Invalid target extent fails before allocation.
        assert!(backend.spatial_acquire_target(0, 64).is_err());
        assert!(backend.spatial_acquire_target(u32::MAX, 64).is_err());
    }

    #[test]
    fn targets_follow_their_views_and_the_budget() {
        let Some(mut backend) = backend_or_skip() else {
            return;
        };
        backend.frame_no = 10;
        let moving = backend.spatial_acquire_target(64, 64).unwrap();
        let still = backend.spatial_acquire_target(64, 64).unwrap();
        assert_ne!(moving, still, "views of one frame never share a target");
        let pipelines = |b: &GpuBackend| {
            let p = b.spatial.pipelines.iter().flatten().next().unwrap();
            (p.render_pass as usize, p.cw as usize, p.ccw as usize)
        };
        let built = pipelines(&backend);

        // Only one view changes: it keeps the target it had last.
        backend.frame_no = 11;
        let again = backend.spatial_acquire_target(64, 64).unwrap();
        backend.frame_no = 12;
        assert_eq!(backend.spatial_acquire_target(64, 64).unwrap(), again);

        // A resize adds a target and builds no pipeline.
        backend.spatial_acquire_target(96, 48).unwrap();
        assert_eq!(pipelines(&backend), built);
        assert_eq!(backend.spatial.targets.len(), 3);

        // Older frames give way to the budget; this one does not.
        backend.frame_no = 13;
        backend.spatial_acquire_target(32, 32).unwrap();
        backend.budget.spatial_target_bytes =
            backend.spatial_estimate(128, 128, VK_SAMPLE_COUNT_1_BIT);
        let big = backend.spatial_acquire_target(128, 128);
        assert!(big.is_err(), "the 32x32 view of this frame is in use");
        backend.frame_no = 14;
        let plain = backend.spatial_acquire_target(128, 128).unwrap();
        assert_eq!(backend.spatial.targets.len(), 1);
        let samples = |b: &GpuBackend, id| b.spatial_target(id).unwrap().samples();
        assert_eq!(samples(&backend, plain), 1, "four samples do not fit");

        // With room to spare the same view gets smooth edges.
        backend.frame_no = 15;
        backend.budget.spatial_target_bytes = 512 << 20;
        let smooth = backend.spatial_acquire_target(128, 128).unwrap();
        assert_eq!(samples(&backend, smooth), 4);
        backend.frame_no = 16;
        assert_eq!(backend.spatial_acquire_target(128, 128).unwrap(), smooth);

        // Views that left the screen release their memory.
        backend.frame_no += SPATIAL_TARGET_IDLE_FRAMES + 1;
        backend.spatial_trim_targets(0);
        assert!(backend.spatial.targets.is_empty());
        backend.spatial_process_retired_forced();
        assert!(backend.spatial.retired_targets.is_empty());
    }

    #[test]
    fn meshes_go_away_with_their_store() {
        let Some(mut backend) = backend_or_skip() else {
            return;
        };
        let mut kept = SpatialResources::new();
        let cube = kept.insert(fixtures::cube()).unwrap();
        backend.spatial_ensure_mesh(&kept, cube).unwrap();
        // More stores than the cache holds, one at a time.
        for _ in 0..MAX_SPATIAL_MESHES + 1 {
            let mut store = SpatialResources::new();
            let mesh = store.insert(fixtures::triangle()).unwrap();
            backend.spatial_ensure_mesh(&store, mesh).unwrap();
            drop(store);
            backend.frame_no += 1;
            backend.spatial_trim_resources();
        }
        assert_eq!(backend.spatial_diagnostics().meshes, 1);
        assert!(backend.spatial.retired.len() <= SPATIAL_RETIRE_MARGIN as usize + 1);
        backend.spatial_process_retired_forced();
        assert_eq!(backend.spatial_diagnostics().retired_bytes, 0);
    }

    #[test]
    fn independent_stores_never_alias_gpu_meshes() {
        let Some(mut backend) = backend_or_skip() else {
            return;
        };
        let mut store_a = SpatialResources::new();
        let mut store_b = SpatialResources::new();
        let id_a = store_a.insert(fixtures::cube()).unwrap();
        let id_b = store_b.insert(fixtures::cube()).unwrap();
        assert_eq!(id_a, id_b, "identical handles by construction");
        backend.spatial_ensure_mesh(&store_a, id_a).unwrap();
        let uploads = backend.spatial_diagnostics().uploads;
        // Same handle+revision from another store must NOT
        // hit store A's cache entry.
        backend.spatial_ensure_mesh(&store_b, id_b).unwrap();
        let d = backend.spatial_diagnostics();
        assert_eq!(d.uploads, uploads + 1);
        assert_eq!(d.meshes, 2, "both stores cached independently");
        assert!(d.vertex_alloc_bytes >= d.vertex_bytes);
        assert!(d.index_alloc_bytes >= d.index_bytes);
    }

    /// Release-workload samples (KGA.2 §27): first upload,
    /// cache reuse, replace+reupload, target create /
    /// reuse / resize, forced retirement. CPU wall times
    /// of the synchronous prepare-phase paths; GPU execution
    /// is fenced inside each sample and not labeled
    /// separately. Run with `--release --nocapture`.
    fn run_samples(
        backend: &mut GpuBackend,
        resources: &SpatialResources,
        label: &str,
        mut f: impl FnMut(&mut GpuBackend, &SpatialResources),
    ) {
        use std::time::Instant;
        let mut times = Vec::new();
        for _ in 0..5 {
            let t = Instant::now();
            f(backend, resources);
            times.push(t.elapsed().as_secs_f64() * 1e3);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        eprintln!("PERF {label}: median={:.3}ms samples={times:?}", times[2]);
    }

    #[test]
    fn spatial_perf_samples() {
        use std::time::Instant;
        let Some(mut backend) = backend_or_skip() else {
            return;
        };
        let mut resources = SpatialResources::new();
        let cube = resources.insert(fixtures::cube()).unwrap();
        run_samples(
            &mut backend,
            &resources,
            "ensure_first_and_reuse",
            |b, r| {
                b.spatial_ensure_mesh(r, cube).unwrap();
            },
        );
        run_samples(&mut backend, &resources, "target_reuse", |b, _| {
            b.frame_no += 1;
            b.spatial_acquire_target(64, 64).unwrap();
        });
        run_samples(
            &mut backend,
            &resources,
            "target_resize_roundtrip",
            |b, _| {
                b.frame_no += 1;
                b.spatial_acquire_target(128, 96).unwrap();
                b.frame_no += 1;
                b.spatial_acquire_target(64, 64).unwrap();
            },
        );
        run_samples(&mut backend, &resources, "retire_forced_drain", |b, _| {
            b.spatial_process_retired_forced();
        });
        // Replacement must move the revision to measure an
        // actual re-upload each sample.
        let mut times = Vec::new();
        for _ in 0..5 {
            resources.replace(cube, fixtures::cube()).unwrap();
            let t = Instant::now();
            backend.spatial_ensure_mesh(&resources, cube).unwrap();
            times.push(t.elapsed().as_secs_f64() * 1e3);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        eprintln!(
            "PERF replace_reupload: median={:.3}ms samples={times:?}",
            times[2]
        );
        let d = backend.spatial_diagnostics();
        eprintln!("PERF final diagnostics: {d:?}");
    }
}
