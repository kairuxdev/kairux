//! Native GPU vector coverage (Phase 06D).
//!
//! Geometry preparation stays shared with the CPU
//! rasterizer (`engine::raster::prepare_path_contours`:
//! adaptive flattening, stroke outlines, bounds); only the
//! per-pixel coverage evaluation moves to a compute shader
//! (`shaders/vector_coverage.comp`). The shader writes
//! packed coverage bytes into a storage buffer, which the
//! backend copies into the same `R8_UNORM` mask images the
//! hybrid path uploads — no readback, composition and all
//! effects downstream are unchanged.
//!
//! Routing is explicit and recorded: `VectorRasterMode::
//! Hybrid` always rasterizes on CPU; `Gpu` generates
//! coverage on GPU whenever the device supports compute
//! and the job fits the complexity limits, otherwise it
//! falls back to the hybrid path with a counted reason;
//! `Auto` additionally falls back when the estimated work
//! (pixels x edges x samples) makes the CPU scanline the
//! cheaper option. `BackendPreference::Auto` is unrelated
//! and still selects the CPU backend.

use std::ffi::CString;
use std::os::raw::c_void;
use std::ptr;

use super::vulkan::ffi::*;
use super::vulkan::instance::VulkanContext;
use super::vulkan::loader::{GpuResult, check};
use super::vulkan::memory::GpuBuffer;
use super::vulkan::pipeline::shader_module;
use crate::engine::backend::VectorRasterMode;

const COVERAGE_SPIRV: &[u8] = include_bytes!("shaders/vector_coverage.comp.spv");

/// Hard bound for one GPU coverage job (06D.0 limits),
/// now counted in banded edge *references* (KMF.8):
/// above it the hybrid CPU scanline path is used and the
/// fallback is counted. Sized so a single dispatch stays
/// well inside storage-buffer range limits.
pub(crate) const MAX_GPU_EDGES: usize = 262_144;
/// Horizontal band height in mask pixels (KMF.8 spatial
/// work reduction): each dispatch covers one band and
/// only edges whose y-range intersects the band.
pub(crate) const BAND_HEIGHT: u32 = 32;
pub(crate) const MAX_GPU_COVERAGE_PIXELS: usize = 16_777_216;
/// Estimated sample evaluations (pixels x edges x S^2)
/// above which `Auto` prefers the CPU edge-bucket scanline.
/// Calibrated on RADV (06D bench): at ~96M the GPU path
/// was ~40x slower cold than the hybrid scanline for
/// 1000-bezier scenes; 8M keeps Auto on GPU only where
/// per-job overhead (dispatch + copy) beats CPU mask
/// rasterization + upload (icons, small shapes).
pub(crate) const MAX_AUTO_WORK: u64 = 8_000_000;

/// Aggregate per-frame caps for packed GPU coverage work
/// (REN-08): many individually-valid jobs must not sum past
/// storage-buffer range limits or unbounded staging memory.
/// Jobs beyond the aggregate route to Hybrid (counted), never
/// clipped or dropped. 64 MiB stays below typical
/// `maxStorageBufferRange` values on desktop and mobile GPUs
/// while bounding worst-case coverage allocations.
pub(crate) const MAX_AGGREGATE_EDGE_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_AGGREGATE_OUT_BYTES: u64 = 64 * 1024 * 1024;

/// Pure admission check for one more GPU job against the
/// running per-frame aggregates (checked arithmetic; overflow
/// is rejection, never wraparound).
pub(crate) fn aggregate_fits(
    running_edge_bytes: u64,
    running_out_bytes: u64,
    edge_bytes: usize,
    out_bytes: usize,
) -> bool {
    running_edge_bytes
        .checked_add(edge_bytes as u64)
        .is_some_and(|total| total <= MAX_AGGREGATE_EDGE_BYTES)
        && running_out_bytes
            .checked_add(out_bytes as u64)
            .is_some_and(|total| total <= MAX_AGGREGATE_OUT_BYTES)
}

/// One coverage edge in mask-local physical pixels.
/// Matches the shader's `vec4` SSBO element exactly
/// (std430 vec4 = 16 bytes, 16-byte alignment).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct GpuEdge {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

/// One horizontal band of a coverage job (KMF.8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CoverageBand {
    pub y0: u32,
    pub height: u32,
    pub edge_offset: u32,
    pub edge_count: u32,
}

/// Groups mask-local segments into horizontal bands.
/// Ray-cast (+x) evaluation is exact per band: an edge
/// whose y-range does not intersect a band cannot cross
/// any sample ray inside it, for both fill rules. Edges
/// are duplicated once per spanned band; horizontal
/// edges (never crossing) are dropped. Returns `None`
/// when the total reference count would exceed
/// `MAX_GPU_EDGES` (checked before allocation).
pub(crate) fn build_bands(
    segments: &[(f32, f32, f32, f32)],
    height: u32,
) -> Option<(Vec<GpuEdge>, Vec<CoverageBand>)> {
    if height == 0 {
        return Some((Vec::new(), Vec::new()));
    }
    let band_count = height.div_ceil(BAND_HEIGHT) as usize;
    let span_of = |y0: f32, y1: f32| -> (usize, usize) {
        let bh = f64::from(BAND_HEIGHT);
        let lo = f64::from(y0.min(y1));
        let hi = f64::from(y0.max(y1));
        let first = (lo / bh).floor().clamp(0.0, (band_count - 1) as f64) as usize;
        let mut last = (hi / bh).ceil() as i64 - 1;
        if last < first as i64 {
            last = first as i64;
        }
        (first, (last as usize).min(band_count - 1))
    };
    let mut refs: usize = 0;
    for &(x0, y0, x1, y1) in segments {
        if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) || y0 == y1 {
            continue;
        }
        let (first, last) = span_of(y0, y1);
        refs = refs.checked_add(last - first + 1)?;
        if refs > MAX_GPU_EDGES {
            return None;
        }
    }
    let mut per_band: Vec<Vec<GpuEdge>> = (0..band_count).map(|_| Vec::new()).collect();
    for &(x0, y0, x1, y1) in segments {
        if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) || y0 == y1 {
            continue;
        }
        let (first, last) = span_of(y0, y1);
        let edge = GpuEdge { x0, y0, x1, y1 };
        for band in per_band.iter_mut().skip(first).take(last - first + 1) {
            band.push(edge);
        }
    }
    let mut edges: Vec<GpuEdge> = Vec::with_capacity(refs);
    let mut bands: Vec<CoverageBand> = Vec::with_capacity(band_count);
    for (i, band_edges) in per_band.into_iter().enumerate() {
        let y0 = i as u32 * BAND_HEIGHT;
        bands.push(CoverageBand {
            y0,
            height: BAND_HEIGHT.min(height - y0),
            edge_offset: edges.len() as u32,
            edge_count: band_edges.len() as u32,
        });
        edges.extend(band_edges);
    }
    Some((edges, bands))
}

/// Conservative sample-evaluation estimate for banded
/// work: sum over bands of pixels x refs x S^2, saturating
/// at u64::MAX (never a duration claim).
pub(crate) fn estimate_work(bands: &[CoverageBand], width: u32, samples: u32) -> u64 {
    let s2 = u64::from(samples) * u64::from(samples);
    bands.iter().fold(0u64, |acc, b| {
        acc.saturating_add(
            u64::from(width)
                .saturating_mul(u64::from(b.height))
                .saturating_mul(u64::from(b.edge_count))
                .saturating_mul(s2),
        )
    })
}

/// Push constants shared with `vector_coverage.comp`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CoveragePush {
    width: u32,
    height: u32,
    edge_count: u32,
    fill_rule: u32,
    samples: u32,
    edge_offset: u32,
    out_offset: u32,
    band_y: u32,
}

/// Routing decision for one mask job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathChoice {
    Gpu { samples: u32 },
    Hybrid { reason: &'static str },
}

/// Picks the coverage route for one job from its banded
/// edge references (KMF.8). Pure function (unit tested);
/// `compute_ok` is the device capability plus successful
/// pipeline creation.
pub(crate) fn decide(
    mode: VectorRasterMode,
    compute_ok: bool,
    bands: &[CoverageBand],
    width: u32,
    height: u32,
) -> PathChoice {
    if mode == VectorRasterMode::Hybrid {
        return PathChoice::Hybrid {
            reason: "mode=hybrid",
        };
    }
    if !compute_ok {
        return PathChoice::Hybrid {
            reason: "no-compute",
        };
    }
    let refs: u64 = bands.iter().map(|b| u64::from(b.edge_count)).sum();
    if refs == 0 || refs > MAX_GPU_EDGES as u64 {
        return PathChoice::Hybrid {
            reason: "edge-limit",
        };
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > MAX_GPU_COVERAGE_PIXELS as u64 {
        return PathChoice::Hybrid {
            reason: "pixel-limit",
        };
    }
    // Small jobs afford an 8x8 sample grid (near-analytic
    // edges); larger ones use 4x4, mirroring the CPU
    // rasterizer's 4 sub-rows.
    let samples: u32 = if pixels.saturating_mul(refs) <= 200_000 {
        8
    } else {
        4
    };
    if mode == VectorRasterMode::Auto {
        let work = estimate_work(bands, width, samples);
        if work > MAX_AUTO_WORK {
            return PathChoice::Hybrid {
                reason: "auto-work-limit",
            };
        }
    }
    PathChoice::Gpu { samples }
}

/// Converts prepared mask-local segments to GPU edges.
/// Exact order of the segment vec is preserved.
pub(crate) fn edges_from_segments(segments: &[(f32, f32, f32, f32)]) -> Vec<GpuEdge> {
    segments
        .iter()
        .map(|&(x0, y0, x1, y1)| GpuEdge { x0, y0, x1, y1 })
        .collect()
}

/// Compute pipeline + reusable buffers for coverage jobs.
/// Created lazily on the first GPU job; creation failure
/// latches `failed` and every later job uses the hybrid
/// path (counted as `no-compute`).
pub(crate) struct CoverageRuntime {
    pipeline: VkPipeline,
    layout: VkPipelineLayout,
    set_layout: VkDescriptorSetLayout,
    pool: VkDescriptorPool,
    /// Single descriptor set for the whole packed edge
    /// and output buffers; per-job slices are selected by
    /// push-constant offsets, so batched dispatches in one
    /// submission never need per-job sets.
    set: VkDescriptorSet,
    edges: Option<GpuBuffer>,
    output: Option<GpuBuffer>,
    edges_cap: usize,
    output_cap: usize,
    device: VkDevice,
    destroy_pipeline: Option<super::vulkan::loader::PFN_vkDestroyPipeline>,
    destroy_layout: Option<super::vulkan::loader::PFN_vkDestroyPipelineLayout>,
    destroy_set_layout: Option<super::vulkan::loader::PFN_vkDestroyDescriptorSetLayout>,
    destroy_pool: Option<super::vulkan::loader::PFN_vkDestroyDescriptorPool>,
}

impl CoverageRuntime {
    fn create(ctx: &VulkanContext) -> GpuResult<Self> {
        let lib = &ctx.lib;
        let mut rt = Self {
            pipeline: VK_NULL_HANDLE,
            layout: VK_NULL_HANDLE,
            set_layout: VK_NULL_HANDLE,
            pool: VK_NULL_HANDLE,
            set: VK_NULL_HANDLE,
            edges: None,
            output: None,
            edges_cap: 0,
            output_cap: 0,
            device: ctx.device,
            destroy_pipeline: lib.destroy_pipeline,
            destroy_layout: lib.destroy_pipeline_layout,
            destroy_set_layout: lib.destroy_descriptor_set_layout,
            destroy_pool: lib.destroy_descriptor_pool,
        };
        if let Err(error) = rt.build(ctx) {
            rt.destroy_all();
            return Err(error);
        }
        // SAFETY: pool/layout owned here; checked result.
        unsafe {
            let alloc_info = VkDescriptorSetAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
                p_next: ptr::null(),
                descriptor_pool: rt.pool,
                descriptor_set_count: 1,
                p_set_layouts: &rt.set_layout,
            };
            let mut set: VkDescriptorSet = VK_NULL_HANDLE;
            check(
                lib.dev(&lib.allocate_descriptor_sets, "vkAllocateDescriptorSets")?(
                    ctx.device,
                    &alloc_info,
                    &mut set,
                ),
                "vkAllocateDescriptorSets(coverage)",
            )?;
            rt.set = set;
        }
        Ok(rt)
    }

    fn build(&mut self, ctx: &VulkanContext) -> GpuResult<()> {
        // SAFETY: same invariants as `create` (see above);
        // every call below is on fully initialized infos.
        unsafe {
            let lib = &ctx.lib;
            let bindings = [
                VkDescriptorSetLayoutBinding {
                    binding: 0,
                    descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                    descriptor_count: 1,
                    stage_flags: VK_SHADER_STAGE_COMPUTE_BIT,
                    p_immutable_samplers: ptr::null(),
                },
                VkDescriptorSetLayoutBinding {
                    binding: 1,
                    descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                    descriptor_count: 1,
                    stage_flags: VK_SHADER_STAGE_COMPUTE_BIT,
                    p_immutable_samplers: ptr::null(),
                },
            ];
            let set_info = VkDescriptorSetLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                binding_count: bindings.len() as u32,
                p_bindings: bindings.as_ptr(),
            };
            let mut set_layout: VkDescriptorSetLayout = VK_NULL_HANDLE;
            check(
                lib.dev(
                    &lib.create_descriptor_set_layout,
                    "vkCreateDescriptorSetLayout",
                )?(ctx.device, &set_info, ptr::null(), &mut set_layout),
                "vkCreateDescriptorSetLayout(coverage)",
            )?;
            self.set_layout = set_layout;

            let push_range = VkPushConstantRange {
                stage_flags: VK_SHADER_STAGE_COMPUTE_BIT,
                offset: 0,
                size: size_of::<CoveragePush>() as u32,
            };
            let layout_info = VkPipelineLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                set_layout_count: 1,
                p_set_layouts: &self.set_layout,
                push_constant_range_count: 1,
                p_push_constant_ranges: &push_range,
            };
            let mut layout: VkPipelineLayout = VK_NULL_HANDLE;
            check(
                lib.dev(&lib.create_pipeline_layout, "vkCreatePipelineLayout")?(
                    ctx.device,
                    &layout_info,
                    ptr::null(),
                    &mut layout,
                ),
                "vkCreatePipelineLayout(coverage)",
            )?;
            self.layout = layout;

            let module = shader_module(ctx, COVERAGE_SPIRV, "vkCreateShaderModule(coverage)")?;
            let entry_point = CString::new("main").expect("static string");
            let stage = VkPipelineShaderStageCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage: VK_SHADER_STAGE_COMPUTE_BIT,
                module,
                p_name: entry_point.as_ptr(),
                p_specialization_info: ptr::null(),
            };
            let info = VkComputePipelineCreateInfo {
                s_type: VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage,
                layout: self.layout,
                base_pipeline_handle: VK_NULL_HANDLE,
                base_pipeline_index: -1,
            };
            let mut pipeline: VkPipeline = VK_NULL_HANDLE;
            let created = check(
                lib.dev(&lib.create_compute_pipelines, "vkCreateComputePipelines")?(
                    ctx.device,
                    ctx.pipeline_cache,
                    1,
                    &info,
                    ptr::null(),
                    &mut pipeline,
                ),
                "vkCreateComputePipelines(coverage)",
            );
            if let Some(destroy) = lib.destroy_shader_module {
                destroy(ctx.device, module, ptr::null());
            }
            created?;
            self.pipeline = pipeline;

            let sizes = [VkDescriptorPoolSize {
                ty: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                descriptor_count: 512,
            }];
            let pool_info = VkDescriptorPoolCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
                p_next: ptr::null(),
                flags: VK_DESCRIPTOR_POOL_CREATE_FREE_DESCRIPTOR_SET_BIT,
                max_sets: 256,
                pool_size_count: sizes.len() as u32,
                p_pool_sizes: sizes.as_ptr(),
            };
            let mut pool: VkDescriptorPool = VK_NULL_HANDLE;
            check(
                lib.dev(&lib.create_descriptor_pool, "vkCreateDescriptorPool")?(
                    ctx.device,
                    &pool_info,
                    ptr::null(),
                    &mut pool,
                ),
                "vkCreateDescriptorPool(coverage)",
            )?;
            self.pool = pool;
            Ok(())
        }
    }

    fn destroy_all(&mut self) {
        // SAFETY: handles were created by this runtime;
        // caller guarantees the device is idle (backend
        // teardown / failed construction).
        unsafe {
            let d = self.device;
            if !self.pipeline.is_null()
                && let Some(f) = self.destroy_pipeline
            {
                f(d, self.pipeline, ptr::null());
                self.pipeline = VK_NULL_HANDLE;
            }
            if !self.layout.is_null()
                && let Some(f) = self.destroy_layout
            {
                f(d, self.layout, ptr::null());
                self.layout = VK_NULL_HANDLE;
            }
            if !self.set_layout.is_null()
                && let Some(f) = self.destroy_set_layout
            {
                f(d, self.set_layout, ptr::null());
                self.set_layout = VK_NULL_HANDLE;
            }
            if !self.pool.is_null()
                && let Some(f) = self.destroy_pool
            {
                f(d, self.pool, ptr::null());
                self.pool = VK_NULL_HANDLE;
            }
        }
        self.edges = None;
        self.output = None;
    }

    /// Grows the edge/output buffers to fit one job and
    /// rewrites both descriptor bindings. Caller must have
    /// idled prior submissions using these buffers (true
    /// in the prepare phase after `wait_previous`).
    pub(crate) fn ensure_buffers(
        &mut self,
        ctx: &VulkanContext,
        edge_bytes: usize,
        out_bytes: usize,
    ) -> GpuResult<()> {
        self.grow_buffers(ctx, edge_bytes, out_bytes)?;
        self.write_descriptors(ctx)
    }

    /// Points the single descriptor set at the current
    /// whole edge/output buffers. Called after any grow
    /// in the prepare phase (device idle for these buffers).
    fn write_descriptors(&mut self, ctx: &VulkanContext) -> GpuResult<()> {
        // SAFETY: set + buffers owned here.
        unsafe {
            let lib = &ctx.lib;
            let edge_info = VkDescriptorBufferInfo {
                buffer: self.edges.as_ref().expect("ensured").buffer,
                offset: 0,
                range: VK_WHOLE_SIZE,
            };
            let out_info = VkDescriptorBufferInfo {
                buffer: self.output.as_ref().expect("ensured").buffer,
                offset: 0,
                range: VK_WHOLE_SIZE,
            };
            let writes = [
                VkWriteDescriptorSet {
                    s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                    p_next: ptr::null(),
                    dst_set: self.set,
                    dst_binding: 0,
                    dst_array_element: 0,
                    descriptor_count: 1,
                    descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                    p_image_info: ptr::null(),
                    p_buffer_info: &edge_info as *const VkDescriptorBufferInfo as *const c_void,
                    p_texel_buffer_view: ptr::null(),
                },
                VkWriteDescriptorSet {
                    s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                    p_next: ptr::null(),
                    dst_set: self.set,
                    dst_binding: 1,
                    dst_array_element: 0,
                    descriptor_count: 1,
                    descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                    p_image_info: ptr::null(),
                    p_buffer_info: &out_info as *const VkDescriptorBufferInfo as *const c_void,
                    p_texel_buffer_view: ptr::null(),
                },
            ];
            lib.dev(&lib.update_descriptor_sets, "vkUpdateDescriptorSets")?(
                ctx.device,
                writes.len() as u32,
                writes.as_ptr(),
                0,
                ptr::null(),
            );
        }
        Ok(())
    }

    fn grow_buffers(
        &mut self,
        ctx: &VulkanContext,
        edge_bytes: usize,
        out_bytes: usize,
    ) -> GpuResult<()> {
        let usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT;
        let flags = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
        if edge_bytes > self.edges_cap {
            self.edges = Some(GpuBuffer::create(
                ctx,
                edge_bytes.max(16) as VkDeviceSize,
                usage,
                flags,
            )?);
            self.edges_cap = edge_bytes;
        }
        if out_bytes > self.output_cap {
            self.output = Some(GpuBuffer::create(
                ctx,
                out_bytes.max(16) as VkDeviceSize,
                usage,
                flags,
            )?);
            self.output_cap = out_bytes;
        }
        Ok(())
    }

    /// Current edge + output SSBO capacity bytes (0 before
    /// the first grow).
    pub(crate) fn buffer_bytes(&self) -> usize {
        self.edges_cap + self.output_cap
    }

    /// Output SSBO handle for the caller's copy to image.
    pub(crate) fn output_buffer(&self) -> VkBuffer {
        self.output.as_ref().expect("ensured by dispatch").buffer
    }

    pub(crate) fn output_row_texels(&self, width: u32) -> u32 {
        (width.div_ceil(4)) * 4
    }

    /// Copies one job's edges into the shared edge buffer
    /// at `offset`. All jobs of a submission are uploaded
    /// before recording begins: host writes between
    /// dispatches of one submission would otherwise land
    /// before earlier dispatches execute.
    pub(crate) fn upload_edges(
        &mut self,
        ctx: &VulkanContext,
        offset: u64,
        edges: &[GpuEdge],
    ) -> GpuResult<()> {
        let buffer = self.edges.as_mut().expect("ensured");
        let mapped = buffer.map(ctx)?;
        let bytes = size_of_val(edges);
        // SAFETY: caller sized the buffer to the packed
        // total and offsets are cumulative job slices.
        unsafe {
            std::ptr::copy_nonoverlapping(
                edges.as_ptr() as *const u8,
                mapped.add(offset as usize),
                bytes,
            );
        }
        buffer.unmap(ctx);
        Ok(())
    }

    /// Records chunk-start barriers: host edge uploads
    /// become visible to compute, and the previous
    /// submission's buffer->image copy reads complete
    /// before this chunk's dispatches overwrite outputs.
    pub(crate) fn chunk_begin_barriers(
        &mut self,
        ctx: &VulkanContext,
        cmd: VkCommandBuffer,
    ) -> GpuResult<()> {
        // SAFETY: queue-family-ignored barriers over the
        // whole output buffer / all memory.
        unsafe {
            let lib = &ctx.lib;
            let host_barrier = VkMemoryBarrier {
                s_type: VK_STRUCTURE_TYPE_MEMORY_BARRIER,
                p_next: ptr::null(),
                src_access_mask: VK_ACCESS_HOST_WRITE_BIT,
                dst_access_mask: VK_ACCESS_SHADER_READ_BIT,
                src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
            };
            let pre = VkBufferMemoryBarrier {
                s_type: VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER,
                p_next: ptr::null(),
                src_access_mask: VK_ACCESS_TRANSFER_READ_BIT,
                dst_access_mask: VK_ACCESS_SHADER_WRITE_BIT,
                src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                buffer: self.output.as_ref().expect("ensured").buffer,
                offset: 0,
                size: VK_WHOLE_SIZE,
            };
            lib.dev(&lib.cmd_pipeline_barrier, "vkCmdPipelineBarrier")?(
                cmd,
                VK_PIPELINE_STAGE_HOST_BIT | VK_PIPELINE_STAGE_TRANSFER_BIT,
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                0,
                1,
                &host_barrier as *const VkMemoryBarrier as *const c_void,
                1,
                &pre as *const VkBufferMemoryBarrier as *const c_void,
                0,
                ptr::null(),
            );
        }
        Ok(())
    }

    /// Records the chunk-end barrier: compute writes
    /// become visible to the buffer->image copies.
    pub(crate) fn chunk_end_barrier(
        &mut self,
        ctx: &VulkanContext,
        cmd: VkCommandBuffer,
    ) -> GpuResult<()> {
        // SAFETY: queue-family-ignored buffer barrier over
        // the whole output buffer.
        unsafe {
            let lib = &ctx.lib;
            let barrier = VkBufferMemoryBarrier {
                s_type: VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER,
                p_next: ptr::null(),
                src_access_mask: VK_ACCESS_SHADER_WRITE_BIT,
                dst_access_mask: VK_ACCESS_TRANSFER_READ_BIT,
                src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                buffer: self.output.as_ref().expect("ensured").buffer,
                offset: 0,
                size: VK_WHOLE_SIZE,
            };
            lib.dev(&lib.cmd_pipeline_barrier, "vkCmdPipelineBarrier")?(
                cmd,
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                0,
                0,
                ptr::null(),
                1,
                &barrier as *const VkBufferMemoryBarrier as *const c_void,
                0,
                ptr::null(),
            );
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)] // one call site; grouping would hide job fields
    /// Checked dispatch geometry (KMF.8A): zero-work is
    /// explicit (`None` = skip), group counts use checked
    /// ceiling division and must fit the queried device
    /// limits (never assumed above the Vulkan minimums).
    pub(crate) fn plan_groups(
        width: u32,
        height: u32,
        edge_count: u32,
        max_count: [u32; 3],
    ) -> Result<Option<(u32, u32)>, super::vulkan::loader::GpuError> {
        use super::vulkan::loader::GpuError;
        if width == 0 || height == 0 || edge_count == 0 {
            return Ok(None);
        }
        let row_words = width.div_ceil(4);
        let groups_x = row_words.div_ceil(8);
        let groups_y = height.div_ceil(8);
        if groups_x > max_count[0] || groups_y > max_count[1] {
            return Err(GpuError::Unsupported(format!(
                "coverage dispatch {groups_x}x{groups_y} exceeds device workgroup limits {}x{}",
                max_count[0], max_count[1]
            )));
        }
        // Aggregate thread estimate (checked): documented
        // safety accounting, not a time claim. Per-submit
        // work stays bounded by caller chunking (64 jobs).
        let threads = u64::from(groups_x)
            .checked_mul(u64::from(groups_y))
            .and_then(|g| g.checked_mul(64))
            .ok_or_else(|| GpuError::Unsupported("coverage dispatch work overflow".to_string()))?;
        let _ = threads;
        Ok(Some((groups_x, groups_y)))
    }

    #[allow(clippy::too_many_arguments)] // internal dispatch; grouping hides the ABI contract
    pub(crate) fn dispatch(
        &mut self,
        ctx: &VulkanContext,
        cmd: VkCommandBuffer,
        edge_offset: u32,
        edge_count: u32,
        out_offset_words: u32,
        width: u32,
        height: u32,
        fill_rule: u32,
        samples: u32,
        band_y: u32,
        band_height: u32,
    ) -> GpuResult<()> {
        let Some((groups_x, groups_y)) = Self::plan_groups(
            width,
            band_height,
            edge_count,
            ctx.info.max_compute_workgroup_count,
        )?
        else {
            return Ok(()); // zero-work: nothing to dispatch
        };
        // SAFETY: pipeline/set/buffers owned here; push
        // constants fit the layout range; dispatch counts
        // cover the extent (shader guards per-pixel and
        // per-word); caller recorded chunk barriers.
        unsafe {
            let lib = &ctx.lib;
            lib.dev(&lib.cmd_bind_pipeline, "vkCmdBindPipeline")?(
                cmd,
                VK_PIPELINE_BIND_POINT_COMPUTE,
                self.pipeline,
            );
            lib.dev(&lib.cmd_bind_descriptor_sets, "vkCmdBindDescriptorSets")?(
                cmd,
                VK_PIPELINE_BIND_POINT_COMPUTE,
                self.layout,
                0,
                1,
                &self.set,
                0,
                ptr::null(),
            );
            let push = CoveragePush {
                width,
                height,
                edge_count,
                fill_rule,
                samples,
                edge_offset,
                out_offset: out_offset_words,
                band_y,
            };
            lib.dev(&lib.cmd_push_constants, "vkCmdPushConstants")?(
                cmd,
                self.layout,
                VK_SHADER_STAGE_COMPUTE_BIT,
                0,
                size_of::<CoveragePush>() as u32,
                &push as *const CoveragePush as *const c_void,
            );
            lib.dev(&lib.cmd_dispatch, "vkCmdDispatch")?(cmd, groups_x, groups_y, 1);
        }
        Ok(())
    }
}

impl Drop for CoverageRuntime {
    fn drop(&mut self) {
        self.destroy_all();
    }
}

/// Lazily created coverage runtime holder on the backend.
pub(crate) struct CoverageSlot {
    pub(crate) runtime: Option<CoverageRuntime>,
    pub(crate) failed: bool,
}

impl CoverageSlot {
    pub(crate) fn new() -> Self {
        Self {
            runtime: None,
            failed: false,
        }
    }

    /// Returns the runtime, creating it on first use.
    /// Creation failure latches and returns `None`.
    pub(crate) fn get(&mut self, ctx: &VulkanContext) -> Option<&mut CoverageRuntime> {
        if self.failed {
            return None;
        }
        if self.runtime.is_none() {
            match CoverageRuntime::create(ctx) {
                Ok(rt) => self.runtime = Some(rt),
                Err(_) => {
                    self.failed = true;
                    return None;
                }
            }
        }
        self.runtime.as_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_and_push_layouts_match_shader_abi() {
        use std::mem::offset_of;
        assert_eq!(size_of::<GpuEdge>(), 16);
        // std430 vec4 stride is 16; the host struct only
        // guarantees 4-byte alignment, which is fine: the
        // buffer allocation is aligned by VkMemoryRequirements
        // and uploads are byte copies at 16-byte offsets.
        assert_eq!(align_of::<GpuEdge>(), 4);
        assert_eq!(size_of::<CoveragePush>(), 32);
        assert_eq!(offset_of!(CoveragePush, band_y), 28);
        assert_eq!(offset_of!(CoveragePush, edge_offset), 20);
        assert_eq!(offset_of!(CoveragePush, out_offset), 24);
    }

    #[test]
    fn aggregate_admission_bounds_total_coverage_work() {
        // REN-08: many individually-valid jobs must not sum past
        // the aggregate caps; overflow is rejection, not wrap.
        assert!(aggregate_fits(0, 0, 1024, 1024));
        assert!(aggregate_fits(MAX_AGGREGATE_EDGE_BYTES - 16, 0, 16, 16));
        assert!(!aggregate_fits(MAX_AGGREGATE_EDGE_BYTES, 0, 16, 16));
        assert!(!aggregate_fits(0, MAX_AGGREGATE_OUT_BYTES, 16, 16));
        assert!(!aggregate_fits(u64::MAX, 0, 16, 16));
        assert!(!aggregate_fits(0, 0, usize::MAX, 16));
    }

    #[test]
    fn routing_decisions_are_explicit() {
        let auto = VectorRasterMode::Auto;
        let gpu = VectorRasterMode::Gpu;
        let hybrid = VectorRasterMode::Hybrid;
        let band = |count: u32| CoverageBand {
            y0: 0,
            height: 10,
            edge_offset: 0,
            edge_count: count,
        };
        let small_bands = [band(10)];
        assert_eq!(
            decide(hybrid, true, &small_bands, 10, 10),
            PathChoice::Hybrid {
                reason: "mode=hybrid"
            }
        );
        assert_eq!(
            decide(gpu, false, &small_bands, 10, 10),
            PathChoice::Hybrid {
                reason: "no-compute"
            }
        );
        assert_eq!(
            decide(gpu, true, &[band(MAX_GPU_EDGES as u32 + 1)], 10, 10),
            PathChoice::Hybrid {
                reason: "edge-limit"
            }
        );
        assert_eq!(
            decide(
                gpu,
                true,
                &small_bands,
                10,
                (MAX_GPU_COVERAGE_PIXELS / 10) as u32 + 1
            ),
            PathChoice::Hybrid {
                reason: "pixel-limit"
            }
        );
        // Small job: 8x8 samples; large job in Gpu mode: 4x4.
        assert_eq!(
            decide(gpu, true, &small_bands, 10, 10),
            PathChoice::Gpu { samples: 8 }
        );
        let segs: Vec<(f32, f32, f32, f32)> = (0..10_000)
            .map(|i| (0.0, (i % 1000) as f32, 1.0, (i % 1000) as f32 + 1.0))
            .collect();
        let (_, large_bands) = build_bands(&segs, 1000).expect("refs within budget");
        assert_eq!(
            decide(gpu, true, &large_bands, 1000, 1000),
            PathChoice::Gpu { samples: 4 }
        );
        // Auto rejects the same large job by banded work estimate.
        assert_eq!(
            decide(auto, true, &large_bands, 1000, 1000),
            PathChoice::Hybrid {
                reason: "auto-work-limit"
            }
        );
        assert_eq!(
            decide(auto, true, &small_bands, 10, 10),
            PathChoice::Gpu { samples: 8 }
        );
    }

    #[test]
    fn bands_partition_edges_exactly() {
        // Tall edge spans all 4 bands of a 100px mask;
        // horizontal edges are dropped; a short edge lands
        // in exactly one band.
        let segs = [
            (0.0f32, 0.0f32, 0.0f32, 100.0f32),
            (5.0, 40.0, 9.0, 41.0),
            (2.0, 33.0, 8.0, 33.0),
        ];
        let (edges, bands) = build_bands(&segs, 100).expect("within budget");
        assert_eq!(bands.len(), 4);
        assert_eq!(
            bands.iter().map(|b| b.height).collect::<Vec<_>>(),
            vec![32, 32, 32, 4]
        );
        assert_eq!(bands[0].edge_count, 1);
        assert_eq!(bands[1].edge_count, 2);
        assert_eq!(bands[2].edge_count, 1);
        assert_eq!(bands[3].edge_count, 1);
        assert_eq!(edges.len(), 5, "1 tall x4 bands + 1 short");
        // Offsets are cumulative and ordered.
        assert_eq!(bands[1].edge_offset, 1);
        assert_eq!(bands[2].edge_offset, 3);
        // Reference budget: many tall edges exceed it -> None
        // (no allocation of the exploded reference list).
        let tall: Vec<(f32, f32, f32, f32)> = (0..300_000)
            .map(|i| (i as f32, 0.0, i as f32, 64.0))
            .collect();
        assert!(build_bands(&tall, 64).is_none());
    }

    fn sample_inside(edges: &[(f32, f32, f32, f32)], p: (f32, f32), even_odd: bool) -> bool {
        let (mut winding, mut crossings) = (0i32, 0u32);
        for &(x0, y0, x1, y1) in edges {
            if (y0 <= p.1 && y1 > p.1) || (y1 <= p.1 && y0 > p.1) {
                let xint = x0 + (p.1 - y0) * (x1 - x0) / (y1 - y0);
                if xint > p.0 {
                    winding += if y1 > y0 { 1 } else { -1 };
                    crossings += 1;
                }
            }
        }
        if even_odd {
            crossings % 2 == 1
        } else {
            winding != 0
        }
    }

    #[test]
    fn banded_evaluation_matches_unbanded_winding() {
        // KMF.8 correctness: per-band edge subsets must give
        // identical inside/outside as the full edge list for
        // both fill rules, incl. holes and self-intersection.
        let rect = |x0: f32, y0: f32, x1: f32, y1: f32, rev: bool| -> Vec<(f32, f32, f32, f32)> {
            let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
            let mut out = Vec::new();
            for i in 0..4 {
                let a = corners[i];
                let b = corners[(i + 1) % 4];
                out.push(if rev {
                    (b.0, b.1, a.0, a.1)
                } else {
                    (a.0, a.1, b.0, b.1)
                });
            }
            out
        };
        let mut scenes: Vec<Vec<(f32, f32, f32, f32)>> = vec![
            // Big rect with reversed hole.
            [
                rect(2.0, 2.0, 118.0, 118.0, false),
                rect(40.0, 40.0, 80.0, 80.0, true),
            ]
            .concat(),
            // Bowtie (self-intersecting).
            vec![
                (10.0, 10.0, 110.0, 110.0),
                (110.0, 110.0, 110.0, 10.0),
                (110.0, 10.0, 10.0, 110.0),
                (10.0, 110.0, 10.0, 10.0),
            ],
            // Two triangles + a tall thin sliver.
            [
                vec![
                    (10.0, 10.0, 50.0, 10.0),
                    (50.0, 10.0, 30.0, 60.0),
                    (30.0, 60.0, 10.0, 10.0),
                ],
                vec![
                    (70.0, 70.0, 115.0, 70.0),
                    (115.0, 70.0, 92.0, 115.0),
                    (92.0, 115.0, 70.0, 70.0),
                ],
                vec![(60.0, 0.0, 62.0, 120.0), (62.0, 120.0, 60.0, 0.0)],
            ]
            .concat(),
        ];
        scenes.shrink_to_fit();
        for (si, segs) in scenes.iter().enumerate() {
            let (edges, bands) = build_bands(segs, 120).expect("within budget");
            for even_odd in [false, true] {
                for gy in 0..48 {
                    let py = gy as f32 * 2.5 + 0.31;
                    let band = &bands[(py / BAND_HEIGHT as f32) as usize];
                    let band_edges = &edges
                        [band.edge_offset as usize..(band.edge_offset + band.edge_count) as usize];
                    for gx in 0..48 {
                        let px = gx as f32 * 2.5 + 0.17;
                        let full = sample_inside(segs, (px, py), even_odd);
                        let banded_refs: Vec<(f32, f32, f32, f32)> = band_edges
                            .iter()
                            .map(|e| (e.x0, e.y0, e.x1, e.y1))
                            .collect();
                        let banded = sample_inside(&banded_refs, (px, py), even_odd);
                        assert_eq!(
                            full, banded,
                            "scene {si} even_odd={even_odd} at ({px},{py})"
                        );
                    }
                }
            }
        }
        // Plus the scenes come from polygons whose closing
        // edges are included above (rect helper closes).
    }
    #[test]
    fn dispatch_plan_zero_work_and_limits() {
        type R = Result<Option<(u32, u32)>, super::super::vulkan::loader::GpuError>;
        let plan =
            |w: u32, h: u32, e: u32, m: [u32; 3]| -> R { CoverageRuntime::plan_groups(w, h, e, m) };
        let generous = [65535, 65535, 65535];
        // Zero-work explicit skip.
        assert_eq!(plan(0, 10, 5, generous).unwrap(), None);
        assert_eq!(plan(10, 0, 5, generous).unwrap(), None);
        assert_eq!(plan(10, 10, 0, generous).unwrap(), None);
        // Ordinary sizes: 8px per workgroup in x after word packing.
        assert_eq!(plan(64, 64, 10, generous).unwrap(), Some((2, 8)));
        assert_eq!(plan(1, 1, 1, generous).unwrap(), Some((1, 1)));
        // Exceeding queried limits (even below spec max on x=65535
        // devices is fine; above queried limit errors).
        assert!(plan(3_000_000, 8, 10, generous).is_err());
        assert!(plan(8, 3_000_000, 10, generous).is_err());
        // Tight device limits honoured exactly at boundary.
        assert!(plan(1024, 8, 1, [32, 65535, 65535]).is_ok());
        assert!(plan(1032, 8, 1, [32, 65535, 65535]).is_err());
        // Absurd dimensions checked without overflow/panic.
        assert!(plan(u32::MAX, u32::MAX, u32::MAX, generous).is_err());
    }
}
