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
//! is created on first spatial use). CPU `MeshData` stays the resource
//! authority; this module is its backend-owned GPU table.

use std::collections::HashMap;
use std::ptr;

use crate::core::mesh::MeshData;
use crate::core::spatial::Mat4;
use crate::core::{MeshId, SpatialResources};

use super::GpuBackend;
use super::vulkan::ffi::*;
use super::vulkan::instance::VulkanContext;
use super::vulkan::loader::{GpuError, GpuResult, check};
use super::vulkan::memory::{GpuBuffer, GpuImage};
use super::vulkan::pipeline::{create_framebuffer, shader_module};

/// Position-only vertex stride: one `Vec3` (12 B) at
/// offset 0, format `R32G32B32_SFLOAT` (KGA.2 §8). The CPU
/// `Vec3` array is serialized explicitly, never aliased as
/// a shader ABI.
pub(crate) const SPATIAL_VERTEX_STRIDE: usize = 12;
/// Push-constant block: Mat4 (64 B, column-major) + color
/// (16 B) = 80 B, within the 128 B guaranteed minimum.
/// Offsets verified in the compiled SPIR-V (ColMajor,
/// MatrixStride 16, color at 64).
pub(crate) const SPATIAL_PUSH_BYTES: usize = 80;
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
    revision: u64,
    index_count: u32,
    /// Requested bytes (what the upload asked for).
    vertex_bytes: usize,
    index_bytes: usize,
    /// Vulkan memory-requirement bytes (>= requested).
    vertex_req: usize,
    index_req: usize,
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
                for pipeline in [self.cw, self.ccw] {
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

/// Identity of the picture of a view: its content and the
/// extent it is drawn at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SpatialViewKey {
    content: u64,
    logical: (i128, i128),
    physical: (u32, u32),
}

/// One indexed draw with everything resolved.
struct SpatialDraw {
    vertex: VkBuffer,
    index: VkBuffer,
    index_count: u32,
    mvp: Mat4,
    color: [f32; 4],
    reflected: bool,
}

/// A view to draw before the 2D passes of this frame.
struct SpatialPass {
    target: u64,
    key: SpatialViewKey,
    draws: Vec<SpatialDraw>,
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
    retired_targets: Vec<(u64, SpatialTargetGpu)>,
    device_token: usize,
    live_vertex_bytes: usize,
    live_index_bytes: usize,
    live_vertex_req: usize,
    live_index_req: usize,
    retired_bytes: usize,
    uploads: u64,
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
            self.spatial.device_token = token;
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
        let owned = self.spatial_upload_mesh(mesh, revision)?;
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
        let vertex_bytes = mesh
            .positions
            .len()
            .checked_mul(SPATIAL_VERTEX_STRIDE)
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
        // positions first, then indices.
        self.staging_scratch.clear();
        for p in &mesh.positions {
            for v in [p.x, p.y, p.z] {
                self.staging_scratch.extend_from_slice(&v.to_ne_bytes());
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
            revision,
            index_count,
            vertex_bytes,
            index_bytes,
            vertex_req,
            index_req,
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
        let ctx = &self.ctx;
        let lib = &ctx.lib;
        let (depth_format, has_stencil) = select_spatial_depth_format(ctx);
        // Dropping it on an error destroys what exists.
        let mut built = SpatialPipelines {
            render_pass: VK_NULL_HANDLE,
            layout: VK_NULL_HANDLE,
            cw: VK_NULL_HANDLE,
            ccw: VK_NULL_HANDLE,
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
            let push_range = VkPushConstantRange {
                stage_flags: VK_SHADER_STAGE_VERTEX_BIT,
                offset: 0,
                size: SPATIAL_PUSH_BYTES as u32,
            };
            let layout_info = VkPipelineLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                set_layout_count: 0,
                p_set_layouts: ptr::null(),
                push_constant_range_count: 1,
                p_push_constant_ranges: &push_range,
            };
            let create_layout = lib.dev(&lib.create_pipeline_layout, "vkCreatePipelineLayout")?;
            check(
                create_layout(ctx.device, &layout_info, ptr::null(), &mut built.layout),
                "vkCreatePipelineLayout(spatial)",
            )?;
        }
        let create = |front_face| {
            self.spatial_create_pipeline(
                ctx,
                built.render_pass,
                built.layout,
                front_face,
                VK_CULL_MODE_BACK_BIT,
                samples,
            )
        };
        let cw = create(VK_FRONT_FACE_CLOCKWISE);
        let ccw = create(VK_FRONT_FACE_COUNTER_CLOCKWISE);
        let mut failed = None;
        for (slot, made) in [(&mut built.cw, cw), (&mut built.ccw, ccw)] {
            match made {
                Ok(pipeline) => *slot = pipeline,
                Err(error) => failed = Some(error),
            }
        }
        if let Some(error) = failed {
            return Err(error);
        }
        self.spatial.pipelines[usize::from(samples != VK_SAMPLE_COUNT_1_BIT)] = Some(built);
        Ok(())
    }

    /// Spatial pipeline: position-only inputs (stride 12,
    /// `R32G32B32_SFLOAT` at 0), push-constant MVP+color,
    /// depth test LESS with writes, no blending (opaque).
    /// BACK culling; the front face is a parameter: CCW for
    /// det>=0 models and CW for reflections.
    /// Dynamic viewport/scissor so resizes do not rebuild.
    fn spatial_create_pipeline(
        &self,
        ctx: &VulkanContext,
        render_pass: VkRenderPass,
        layout: VkPipelineLayout,
        front_face: u32,
        cull_mode: VkFlags,
        samples: u32,
    ) -> GpuResult<VkPipeline> {
        // SAFETY: same pattern as GpuPipeline::create.
        unsafe {
            let lib = &ctx.lib;
            let vert = shader_module(
                ctx,
                SPATIAL_VERT_SPIRV,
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
            let binding = VkVertexInputBindingDescription {
                binding: 0,
                stride: SPATIAL_VERTEX_STRIDE as u32,
                input_rate: VK_VERTEX_INPUT_RATE_VERTEX,
            };
            let attribute = VkVertexInputAttributeDescription {
                location: 0,
                binding: 0,
                format: VK_FORMAT_R32G32B32_SFLOAT,
                offset: 0,
            };
            let vertex_input = VkPipelineVertexInputStateCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                vertex_binding_description_count: 1,
                p_vertex_binding_descriptions: &binding,
                vertex_attribute_description_count: 1,
                p_vertex_attribute_descriptions: &attribute,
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
                cull_mode,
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

    /// Resolves the eligible instances of a packet into
    /// draws, uploading the meshes the cache lacks.
    fn spatial_draws(
        &mut self,
        resources: &SpatialResources,
        packet: &crate::PreparedScene,
        camera: &crate::CameraDerived,
        max_uploads: usize,
        stats: &mut crate::SpatialRenderStats,
    ) -> GpuResult<Vec<SpatialDraw>> {
        let mut items: Vec<SpatialDraw> = Vec::new();
        let mut uploads_used = 0usize;
        for entry in packet.eligible() {
            let Some(revision) = entry.mesh_revision else {
                stats.stale_skipped += 1;
                continue;
            };
            if resources.revision_of(entry.mesh) != Some(revision) {
                stats.stale_skipped += 1;
                continue;
            }
            let det = entry.transform.determinant();
            if det == 0.0 || !det.is_finite() {
                stats.degenerate_skipped += 1;
                continue;
            }
            let key = SpatialMeshKey::new(resources.store_id(), entry.mesh);
            let cached = self
                .spatial
                .meshes
                .get(&key)
                .is_some_and(|g| g.revision == revision);
            if cached {
                stats.cache_hits += 1;
            } else {
                stats.cache_misses += 1;
                if uploads_used >= max_uploads {
                    stats.deferred_uploads += 1;
                    continue;
                }
                match self.spatial_ensure_mesh(resources, entry.mesh) {
                    Ok(Some(())) => {
                        uploads_used += 1;
                        stats.uploads += 1;
                    }
                    Ok(None) => continue, // empty mesh: nothing to draw
                    Err(e) => return Err(e),
                }
            }
            let Some(gpu) = self.spatial.meshes.get(&key) else {
                continue;
            };
            items.push(SpatialDraw {
                vertex: gpu.vertex.buffer,
                index: gpu.index.buffer,
                index_count: gpu.index_count,
                mvp: camera.view_proj * entry.transform.to_mat4(),
                color: super::color_to_f32(entry.color),
                reflected: det < 0.0,
            });
        }
        Ok(items)
    }

    /// Records the render pass of one target. The caller
    /// began `cmd` and is outside any other pass.
    fn spatial_record_pass(
        &self,
        cmd: VkCommandBuffer,
        target_id: u64,
        items: &[SpatialDraw],
        clear_color: [f32; 4],
    ) -> GpuResult<()> {
        // SAFETY: the draws reference cache-owned buffers that
        // stay alive (retirement is frame-margined).
        unsafe {
            let lib = &self.ctx.lib;
            let target = self.spatial_target(target_id).expect("acquired above");
            let pipelines = self
                .spatial_pipelines(target.samples())
                .expect("acquired above");
            let extent = VkExtent2D {
                width: target.width,
                height: target.height,
            };
            let clears = [
                VkClearValue {
                    color: VkClearColorValueF32 {
                        float32: clear_color,
                    },
                },
                depth_clear_value(1.0),
            ];
            let begin_info = VkRenderPassBeginInfo {
                s_type: VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO,
                p_next: ptr::null(),
                render_pass: pipelines.render_pass,
                framebuffer: target.framebuffer,
                render_area: VkRect2D {
                    offset: VkOffset2D { x: 0, y: 0 },
                    extent,
                },
                clear_value_count: clears.len() as u32,
                p_clear_values: clears.as_ptr(),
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
            let mut current: Option<VkPipeline> = None;
            for item in items {
                let pipeline = if item.reflected {
                    pipelines.cw
                } else {
                    pipelines.ccw
                };
                if current != Some(pipeline) {
                    bind_pipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
                    current = Some(pipeline);
                }
                let mut push = [0f32; 20];
                for c in 0..4 {
                    let col = item.mvp.col(c);
                    push[c * 4] = col.x;
                    push[c * 4 + 1] = col.y;
                    push[c * 4 + 2] = col.z;
                    push[c * 4 + 3] = col.w;
                }
                push[16..20].copy_from_slice(&item.color);
                push_constants(
                    cmd,
                    pipelines.layout,
                    VK_SHADER_STAGE_VERTEX_BIT,
                    0,
                    SPATIAL_PUSH_BYTES as u32,
                    push.as_ptr() as *const std::ffi::c_void,
                );
                let offsets: [u64; 1] = [0];
                bind_vertex(cmd, 0, 1, &item.vertex, offsets.as_ptr());
                bind_index(cmd, item.index, 0, VK_INDEX_TYPE_UINT32);
                draw_indexed(cmd, item.index_count, 1, 0, 0, 0);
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
        Ok(())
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
        let mut stats = crate::SpatialRenderStats::default();
        let draws =
            self.spatial_draws(&content.resources, &packet, &camera, usize::MAX, &mut stats)?;
        let id = self.spatial_acquire_target(key.physical.0, key.physical.1)?;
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
        self.spatial.passes.push(SpatialPass {
            target: id,
            key,
            draws,
        });
        Ok(())
    }

    /// Draws the changed views into their targets.
    pub(crate) fn spatial_record_views(&mut self, cmd: VkCommandBuffer) -> GpuResult<()> {
        for pass in std::mem::take(&mut self.spatial.passes) {
            self.spatial_record_pass(cmd, pass.target, &pass.draws, [0.0; 4])?;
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

    /// Production spatial render (KGA.4): consumes a
    /// prepared packet + derived camera, draws eligible
    /// instances from the revision-keyed GPU cache with
    /// per-instance MVP push constants (CPU-composed
    /// `view_proj * model`, f32 — documented approximation;
    /// picking keeps exact transforms separately). Face
    /// policy: front CCW for det>=0 models, CW for
    /// reflections, BACK culling.
    /// Synchronous fence contract (KGA.5 owns
    /// async frame slots). Uploads are capped per call.
    pub(crate) fn spatial_render_production(
        &mut self,
        request: &crate::SpatialRenderRequest,
    ) -> GpuResult<crate::SpatialRenderOutcome> {
        use crate::{SpatialRenderOutcome, SpatialRenderStats};
        use std::time::Instant;

        if request.packet.store_id != request.resources.store_id() {
            return Err(GpuError::Unsupported(
                "prepared packet belongs to a different resource store".to_string(),
            ));
        }
        let width = request.viewport.physical_width;
        let height = request.viewport.physical_height;
        if width == 0 || height == 0 {
            return Err(GpuError::Unsupported(
                "spatial viewport physical extent is zero".to_string(),
            ));
        }
        let mut stats = SpatialRenderStats {
            culled_instances: request.packet.stats.culled,
            ..Default::default()
        };
        let prep_start = Instant::now();
        let target_id = self.spatial_acquire_target(width, height)?;
        let items = self.spatial_draws(
            &request.resources,
            &request.packet,
            &request.camera,
            request.max_uploads_per_frame,
            &mut stats,
        )?;
        stats.drawn_instances = items.len();
        stats.draw_calls = items.len() as u64;
        stats.triangles = items.iter().map(|i| u64::from(i.index_count / 3)).sum();
        stats.prep_us = prep_start.elapsed().as_micros() as u64;

        let readback_buffer: Option<GpuBuffer> = if request.readback {
            let bytes = (width as usize)
                .checked_mul(height as usize)
                .and_then(|p| p.checked_mul(4))
                .ok_or_else(|| GpuError::Unsupported("readback size overflow".to_string()))?;
            if bytes > MAX_SPATIAL_UPLOAD_BYTES {
                return Err(GpuError::Unsupported(
                    "readback target over staging budget".to_string(),
                ));
            }
            Some(GpuBuffer::create(
                &self.ctx,
                bytes as u64,
                VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            )?)
        } else {
            None
        };

        // SAFETY: items reference cache-owned buffers that
        // stay alive (retirement is frame-margined); the
        // synchronous fence below completes before return.
        unsafe {
            let record_start = Instant::now();
            self.commands.wait_previous(&self.ctx)?;
            self.commands.begin(&self.ctx)?;
            let cmd = self.commands.buffer;
            self.spatial_record_pass(cmd, target_id, &items, request.clear_color)?;
            let lib = &self.ctx.lib;
            let target = self.spatial_target(target_id).expect("acquired above");
            if let Some(buffer) = &readback_buffer {
                self.barrier_image(
                    cmd,
                    target.color.image,
                    VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                    VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                    VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
                    VK_ACCESS_TRANSFER_READ_BIT,
                )?;
                let copy = VkBufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: VkImageSubresourceLayers {
                        aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: VkOffset3D { x: 0, y: 0, z: 0 },
                    image_extent: VkExtent3D {
                        width,
                        height,
                        depth: 1,
                    },
                };
                lib.dev(&lib.cmd_copy_image_to_buffer, "vkCmdCopyImageToBuffer")?(
                    cmd,
                    target.color.image,
                    VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                    buffer.buffer,
                    1,
                    &copy,
                );
            }
            self.commands.submit(&self.ctx)?;
            stats.record_submit_us = record_start.elapsed().as_micros() as u64;
            let wait_start = Instant::now();
            self.commands.wait_previous(&self.ctx)?;
            stats.fence_wait_us = wait_start.elapsed().as_micros() as u64;
        }
        // The GPU is done with it: the next request may take it.
        if let Some(target) = self.spatial.targets.iter_mut().find(|t| t.id == target_id) {
            target.last_used = 0;
        }
        let pixels = match readback_buffer {
            Some(mut buffer) => {
                let mapped = buffer.map(&self.ctx)?;
                let len = buffer.size as usize;
                // SAFETY: completion fenced above.
                let out = unsafe { std::slice::from_raw_parts(mapped, len) }.to_vec();
                buffer.unmap(&self.ctx);
                Some(out)
            }
            None => None,
        };
        Ok(SpatialRenderOutcome {
            rendered: true,
            reason: None,
            pixels,
            width,
            height,
            stats,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SpatialScene;
    use crate::core::mesh::fixtures;
    use crate::core::spatial::{Affine3D, Vec3};

    fn strict() -> bool {
        std::env::var("KAIRUX_STRICT_GPU").is_ok_and(|v| v != "0")
    }

    fn backend_or_skip() -> Option<GpuBackend> {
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

    fn production_request(
        resources: crate::SpatialResources,
        scene: &crate::SpatialScene,
        camera: &mut crate::Camera,
        max_uploads: usize,
    ) -> crate::SpatialRenderRequest {
        let viewport =
            crate::Viewport::new(crate::Rect::new(0.0, 0.0, 64.0, 64.0), 64, 64, 1.0).unwrap();
        camera.set_aspect(viewport.aspect().unwrap());
        let derived = camera.derived().unwrap();
        let packet = scene.prepare(&resources, Some(&derived.frustum));
        crate::SpatialRenderRequest {
            resources,
            packet,
            camera: derived,
            viewport,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            readback: true,
            max_uploads_per_frame: max_uploads,
        }
    }

    fn prod_camera() -> crate::Camera {
        crate::Camera::look_at(
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::ZERO,
            crate::CameraProjection::Perspective { fov_y_radians: 1.0 },
            0.1,
            100.0,
        )
        .unwrap()
    }

    fn center_px(pixels: &[u8]) -> [u8; 4] {
        let i = (32 * 64 + 32) * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
    }

    #[test]
    fn production_depth_order_independent() {
        let Some(mut backend) = backend_or_skip() else {
            return;
        };
        let mut resources = SpatialResources::new();
        let cube = resources.insert(fixtures::cube()).unwrap();
        let tri = resources.insert(fixtures::triangle()).unwrap();
        let mut scene = SpatialScene::new();
        scene
            .add_instance(&resources, cube, Affine3D::IDENTITY, true)
            .unwrap();
        scene
            .add_instance(
                &resources,
                tri,
                Affine3D::from_translation(Vec3::new(0.0, 0.0, 0.5)),
                true,
            )
            .unwrap();
        let mut camera = prod_camera();
        let mut req = production_request(resources, &scene, &mut camera, 8);
        let out_a = backend.spatial_render_production(&req).unwrap();
        // Reverse draw order (same store/instances/colors:
        // only packet entry order changes).
        req.packet.entries.reverse();
        let out_b = backend.spatial_render_production(&req).unwrap();
        assert!(out_a.rendered && out_b.rendered);
        assert_eq!(out_a.stats.drawn_instances, 2);
        assert_eq!(
            center_px(out_a.pixels.as_ref().unwrap()),
            center_px(out_b.pixels.as_ref().unwrap()),
            "depth wins regardless of draw order"
        );
        assert_ne!(
            center_px(out_a.pixels.as_ref().unwrap()),
            [0, 0, 0, 255],
            "center covered by geometry"
        );
    }

    #[test]
    fn production_reflection_and_far_clip() {
        let Some(mut backend) = backend_or_skip() else {
            return;
        };
        // Reflected single triangle (det < 0): correct
        // front-face policy keeps it visible.
        let mut resources = SpatialResources::new();
        let tri = resources.insert(fixtures::triangle()).unwrap();
        let mut scene = SpatialScene::new();
        scene
            .add_instance(
                &resources,
                tri,
                Affine3D::from_linear_translation(
                    crate::core::spatial::Mat3::from_diagonal(Vec3::new(-1.6, 1.6, 1.6)),
                    Vec3::new(0.0, 0.0, -1.0),
                ),
                true,
            )
            .unwrap();
        let mut camera = prod_camera();
        let out = backend
            .spatial_render_production(&production_request(resources, &scene, &mut camera, 8))
            .unwrap();
        assert_eq!(out.stats.drawn_instances, 1);
        assert_ne!(
            center_px(out.pixels.as_ref().unwrap()),
            [0, 0, 0, 255],
            "reflected triangle must be visible (front-face policy)"
        );

        // Beyond far plane: center stays clear.
        let mut resources = SpatialResources::new();
        let cube = resources.insert(fixtures::cube()).unwrap();
        let mut scene = SpatialScene::new();
        scene
            .add_instance(
                &resources,
                cube,
                Affine3D::from_translation(Vec3::new(0.0, 0.0, -500.0)),
                true,
            )
            .unwrap();
        let mut camera = prod_camera();
        let out = backend
            .spatial_render_production(&production_request(resources, &scene, &mut camera, 8))
            .unwrap();
        // Frustum classification in prepare excludes it (or
        // clipping does): either way center is clear.
        assert_eq!(
            center_px(out.pixels.as_ref().unwrap()),
            [0, 0, 0, 255],
            "far-clipped geometry must not paint center"
        );
    }

    #[test]
    fn production_stale_packet_and_cross_store() {
        let Some(mut backend) = backend_or_skip() else {
            return;
        };
        let mut resources = SpatialResources::new();
        let cube = resources.insert(fixtures::cube()).unwrap();
        let mut scene = SpatialScene::new();
        scene
            .add_instance(&resources, cube, Affine3D::IDENTITY, true)
            .unwrap();
        let mut camera = prod_camera();
        camera.set_aspect(1.0);
        let derived = camera.derived().unwrap();
        let packet = scene.prepare(&resources, Some(&derived.frustum));
        // Replace content AFTER preparing: packet revision
        // is stale and must be skipped, not drawn.
        resources.replace(cube, fixtures::quad()).unwrap();
        let viewport =
            crate::Viewport::new(crate::Rect::new(0.0, 0.0, 64.0, 64.0), 64, 64, 1.0).unwrap();
        let req = crate::SpatialRenderRequest {
            resources,
            packet,
            camera: derived,
            viewport,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            readback: true,
            max_uploads_per_frame: 8,
        };
        let out = backend.spatial_render_production(&req).unwrap();
        assert_eq!(out.stats.drawn_instances, 0);
        assert!(out.stats.stale_skipped >= 1);

        // Cross-store packet rejected.
        let mut other = SpatialResources::new();
        let id2 = other.insert(fixtures::cube()).unwrap();
        let mut scene2 = SpatialScene::new();
        scene2
            .add_instance(&other, id2, Affine3D::IDENTITY, true)
            .unwrap();
        let mut camera2 = prod_camera();
        camera2.set_aspect(1.0);
        let derived2 = camera2.derived().unwrap();
        let foreign_packet = scene2.prepare(&other, Some(&derived2.frustum));
        let mut mine = SpatialResources::new();
        mine.insert(fixtures::cube()).unwrap();
        let req2 = crate::SpatialRenderRequest {
            resources: mine,
            packet: foreign_packet,
            camera: derived2,
            viewport: crate::Viewport::new(crate::Rect::new(0.0, 0.0, 64.0, 64.0), 64, 64, 1.0)
                .unwrap(),
            clear_color: [0.0, 0.0, 0.0, 1.0],
            readback: true,
            max_uploads_per_frame: 8,
        };
        assert!(backend.spatial_render_production(&req2).is_err());
    }

    #[test]
    fn production_upload_cap_defers_and_resize_retires() {
        let Some(mut backend) = backend_or_skip() else {
            return;
        };
        let mut resources = SpatialResources::new();
        let cube = resources.insert(fixtures::cube()).unwrap();
        let mut scene = SpatialScene::new();
        scene
            .add_instance(&resources, cube, Affine3D::IDENTITY, true)
            .unwrap();
        // Zero upload budget on a cold cache: deferred.
        let mut camera = prod_camera();
        let out = backend
            .spatial_render_production(&production_request(resources, &scene, &mut camera, 0))
            .unwrap();
        assert_eq!(out.stats.drawn_instances, 0);
        assert_eq!(out.stats.deferred_uploads, 1);
        // Resize: target recreated, old bundle retired.
        let mut camera = prod_camera();
        let mut resources2 = SpatialResources::new();
        let cube2 = resources2.insert(fixtures::cube()).unwrap();
        let mut scene2 = SpatialScene::new();
        scene2
            .add_instance(&resources2, cube2, Affine3D::IDENTITY, true)
            .unwrap();
        camera.set_aspect(2.0);
        let derived = camera.derived().unwrap();
        let viewport =
            crate::Viewport::new(crate::Rect::new(0.0, 0.0, 128.0, 64.0), 128, 64, 1.0).unwrap();
        let packet = scene2.prepare(&resources2, Some(&derived.frustum));
        let out2 = backend
            .spatial_render_production(&crate::SpatialRenderRequest {
                resources: resources2,
                packet,
                camera: derived,
                viewport,
                clear_color: [0.0, 0.0, 0.0, 1.0],
                readback: false,
                max_uploads_per_frame: 8,
            })
            .unwrap();
        assert_eq!((out2.width, out2.height), (128, 64));
        assert_eq!(out2.stats.drawn_instances, 1);
        backend.spatial_process_retired_forced();
    }

    #[test]
    fn production_instance_lab_1000() {
        use std::time::Instant;
        let Some(mut backend) = backend_or_skip() else {
            return;
        };
        let mut resources = SpatialResources::new();
        let cube = resources.insert(fixtures::cube()).unwrap();
        let mut scene = SpatialScene::new();
        for i in 0..1000u32 {
            let x = (i % 32) as f32 * 0.7 - 11.0;
            let y = (i / 32) as f32 * 0.7 - 11.0;
            scene
                .add_instance(
                    &resources,
                    cube,
                    Affine3D::from_translation(Vec3::new(x, y, -2.0)),
                    true,
                )
                .unwrap();
        }
        let mut camera = prod_camera();
        camera.set_position(Vec3::new(0.0, 0.0, 14.0));
        let t = Instant::now();
        let req = production_request(resources, &scene, &mut camera, 4);
        let eligible = req.packet.eligible_count();
        let out = backend.spatial_render_production(&req).unwrap();
        eprintln!(
            "PERF production_1000_instances: {:?} drawn={} tris={} uploads={} culled={}",
            t.elapsed(),
            out.stats.drawn_instances,
            out.stats.triangles,
            out.stats.uploads,
            out.stats.culled_instances
        );
        // Frustum culls grid corners (correct); every
        // eligible instance draws from ONE shared upload.
        assert_eq!(out.stats.drawn_instances, eligible);
        assert!(
            eligible < 1000 && eligible > 100,
            "corners culled: {eligible}"
        );
        assert_eq!(out.stats.triangles, eligible as u64 * 12);
        assert_eq!(out.stats.uploads, 1, "one shared upload for all instances");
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
