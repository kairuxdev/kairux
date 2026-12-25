//! GPU (Vulkan) backend — Phase 05A scope: offscreen
//! rendering of the supported subset (`Clear` +
//! `FillRoundedRect` solid/gradient/rounded) through a real
//! Vulkan pipeline, with explicit readback into a CPU mirror
//! for `pixels()`/PPM. Everything else (text, paths, images,
//! layers, effects, transformed clips) is counted as
//! unsupported in the diagnostics instead of being silently
//! mis-rendered — full parity arrives in 05B–05D.
//!
//! Rendering itself happens on the GPU (SDF coverage +
//! gradient in the fragment shader, alpha blending in
//! hardware); the CPU only supplies transformed vertices —
//! the framebuffer is never rendered on CPU and uploaded.
//! Native presentation (swapchain) is a pending milestone:
//! this backend presents through the readback mirror until
//! then, which diagnostics state explicitly.

mod budget;
mod composition;
mod creation;
mod effects;
mod glyph_atlas;
mod path_mask_cache;
mod prepared;
mod spatial;
mod spatial_shadow;
mod spatial_texture;
mod texture_cache;
mod vector;
pub(super) mod vulkan;

use std::io::{self, Write};
use std::time::{Duration, Instant};

use crate::Color;
use crate::core::{Paint, Point, Rect, Transform2D};
use crate::typography::{FontManager, FontManagerError, GammaMode, Glyph, LayoutConfig, TextWrap};

use self::creation::*;
use self::path_mask_cache::{MaskKey, PathMaskCache};
use self::prepared::*;
use self::texture_cache::{GpuTexture, TextureCache, TextureKey};
use self::vulkan::commands::CommandResources;
use self::vulkan::ffi::*;
use self::vulkan::instance::VulkanContext;
use self::vulkan::loader::{GpuError, GpuResult, check};
use self::vulkan::memory::{GpuBuffer, GpuImage};
use self::vulkan::pipeline::{
    GpuImagePipeline, GpuPipeline, GpuRenderPasses, StencilMode, create_framebuffer,
};
use super::super::commands::DrawCommand;
use super::super::frame::GpuInfo;
use super::super::painter::RoundedRect;
use super::super::surface::{Clip, Surface};
use super::super::surface::{scaled_coord, scaled_size};
use super::RenderBackend;

/// Initial vertex buffer capacity (bytes); grows on demand
/// between frames (previous submission already waited).
/// Bytes per rect vertex (66 floats, layout in pipeline.rs).
const RECT_VERTEX_BYTES: usize = 264;
const RECT_VERTEX_FLOATS: usize = 66;

#[derive(Default)]
struct GpuStats {
    draw_calls: usize,
    memory_bytes: usize,
    unsupported: Vec<(&'static str, u64)>,
    unsupported_count: u64,
    submit_duration: Duration,
    prep_duration: Duration,
    record_duration: Duration,
    fence_wait_duration: Duration,
    readback_duration: Duration,
    gpu_time_ns: u64,
    /// Submission the current `gpu_time_ns` belongs to
    /// (0 = no valid read yet; M09.3 attribution).
    gpu_time_submission: u64,
    readbacks: u64,
    transfer_bytes: u64,
    present_duration: Duration,
    acquire_duration: Duration,
    memory_peak_bytes: usize,
    skipped_frames: u64,
    swapchain_recreations: u64,
    text_draw_calls: usize,
    glyph_errors: u64,
    text_segment_copies: u64,
    text_segment_copies_frame: u64,
    text_segment_bytes: u64,
    vector_triangles: usize,
    tessellation_duration: Duration,
    // 06D native coverage counters (jobs cumulative;
    // durations reset per frame like tessellation).
    vector_jobs_gpu: u64,
    vector_jobs_hybrid: u64,
    vector_fallbacks: u64,
    vector_fallback_last: &'static str,
    vector_edges: u64,
    /// Banded edge references submitted (KMF.8, cumulative).
    vector_edge_refs: u64,
    /// Coverage bands dispatched (KMF.8, cumulative).
    vector_bands: u64,
    /// Estimated sample evaluations, last frame (KMF.8;
    /// reset per frame in prepare_vertices).
    vector_est_work: u64,
    vector_dispatches: u64,
    vector_geometry_bytes: u64,
    vector_geometry_duration: Duration,
    vector_coverage_duration: Duration,
    // Phase 05D effect/layer counters (last frame unless noted).
    layers_completed: usize,
    layer_depth_max: usize,
    effect_passes: usize,
    blur_duration: Duration,
    shadow_duration: Duration,
    mask_duration: Duration,
    backdrop_duration: Duration,
    composite_duration: Duration,
    pixels_processed: u64,
    targets_allocated: u64,
    targets_reused: u64,
    target_bytes_peak: usize,
    batches: usize,
    /// Layer/backdrop/shadow pool acquisitions that failed
    /// and propagated as errors (REN-09, lifetime).
    layer_alloc_failures: u64,
    /// Current coverage SSBO capacity in bytes.
    coverage_ssbo_bytes: usize,
    errors: u64,
    last_error: String,
}

impl GpuStats {
    fn note_unsupported(&mut self, op: &'static str) {
        self.unsupported_count += 1;
        if let Some((_, count)) = self.unsupported.iter_mut().find(|(name, _)| *name == op) {
            *count += 1;
        } else {
            self.unsupported.push((op, 1));
        }
    }

    fn note_error(&mut self, error: &GpuError) {
        self.errors += 1;
        self.last_error = error.to_string();
    }

    fn unsupported_summary(&self) -> String {
        self.unsupported
            .iter()
            .map(|(name, count)| format!("{name}×{count}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Offscreen Vulkan backend. Declared with `ctx` last so
/// drop order is: resources first, context (device +
/// instance) last — plus an explicit idle-wait in Drop.
/// Persistent present target (06C.5): a retained
/// color+depth image the scene renders into before a
/// GPU copy to the acquired swapchain image. Its content
/// survives between frames, which is what makes partial
/// (damage-scissored) presentation possible without ever
/// assuming swapchain image contents.
pub(crate) struct PersistentTarget {
    color: GpuImage,
    depth: GpuImage,
    /// Text-pass scratch sized to this target (content
    /// size when placed, swapchain size otherwise).
    text_scratch: Option<GpuImage>,
    text_scratch_layout: u32,
    fb_clear: VkFramebuffer,
    fb_load: VkFramebuffer,
    fb_text: VkFramebuffer,
    extent: (u32, u32),
    format: u32,
    /// Content-sized target placed at an offset inside
    /// the (larger) swapchain image (Android insets).
    placed: bool,
}

pub(crate) struct GpuBackend {
    /// KGA.2 spatial GPU resources (mesh cache, target):
    /// backend-owned, lazily allocated, untouched by
    /// ordinary 2D frames.
    spatial: spatial::SpatialGpuState,
    pipeline: GpuPipeline,
    color_image: Option<GpuImage>,
    depth_image: Option<GpuImage>,
    /// Text-segment scratch (pre-segment copy of the
    /// target, read as input attachment while glyphs blend
    /// into the target). Layouts are tracked manually
    /// because segment copies happen between pass instances.
    scratch_off: Option<GpuImage>,
    scratch_off_layout: u32,
    scratch_present: Option<GpuImage>,
    scratch_present_layout: u32,
    scratch_present_format: u32,
    scratch_present_extent: (u32, u32),
    /// Per-swapchain-image text framebuffers
    /// [scratch, depth, target].
    present_text_fbs: Vec<VkFramebuffer>,
    /// Persistent present target (06C.5); None until the
    /// first successful build after attach. When present,
    /// all native-present frames render here first.
    persistent: Option<PersistentTarget>,
    /// Retained rasterized layers (06C.3).
    retained_layers: self::composition::RetainedLayers,
    /// Whether the persistent target holds a valid frame.
    persistent_valid: bool,
    /// Render-target generation (M06.3 diagnostics): increments
    /// when retained pixels are invalidated or recreated.
    target_generation: u64,
    /// Native-present placement offset inside the window
    /// surface (Android content-rect top-left). Zero on
    /// desktop and before insets are known.
    present_offset: (i32, i32),
    /// Active partial-render logical clip (06C.5).
    partial_logical_clip: Option<Clip>,
    /// Kept command indices for the in-flight partial frame
    /// (KPA-07A): `None` outside `execute_partial`. Prepare and
    /// record phases skip non-kept commands instead of the
    /// frame cloning a filtered command subset.
    partial_keep: Option<Vec<u32>>,
    /// Ordered cursor into `partial_keep` (KPA-07B): every
    /// prepare/record phase traverses command indices in
    /// ascending order, so membership is answered by advancing
    /// a cursor instead of binary-searching per command.
    /// `partial_last` is the last queried index (`None` at the
    /// start of a traversal); a smaller query resets the cursor.
    partial_cursor: usize,
    partial_last: Option<u32>,
    framebuffers_off: [VkFramebuffer; 3],
    passes_off: GpuRenderPasses,
    passes_present: Option<GpuRenderPasses>,
    destroy_framebuffer: Option<self::vulkan::loader::PFN_vkDestroyFramebuffer>,
    vertex_buffer: Option<GpuBuffer>,
    index_buffer: Option<GpuBuffer>,
    readback_buffer: Option<GpuBuffer>,
    commands: CommandResources,
    query_pool: VkQueryPool,
    /// Whether the main query pool was reset+written by a
    /// recorded frame (see FrameSlot::queries_written).
    main_queries_written: bool,
    destroy_query_pool: Option<self::vulkan::loader::PFN_vkDestroyQueryPool>,
    logical: (usize, usize),
    physical: (usize, usize),
    density: f32,
    background: Color,
    mirror: Vec<Color>,
    clip_stack: Vec<Clip>,
    stats: GpuStats,
    last_raster_duration: Duration,
    vertices: Vec<f32>,
    indices: Vec<u32>,
    swapchain: Option<self::vulkan::swapchain::Swapchain>,
    present_pipeline: Option<GpuPipeline>,
    frame_slots: Vec<FrameSlot>,
    /// Monotonic submission counter (M09.3): incremented
    /// per `execute`, stamped onto slots/pools so a
    /// timestamp read names the submission it measures.
    next_submission: u64,
    current_submission: u64,
    pool_submission: u64,
    frame_index: usize,
    last_present_slot: usize,
    last_image_index: usize,
    pending_present: Option<(usize, usize)>,
    swapchain_dirty: bool,
    mirror_valid: bool,
    offscreen_frame_valid: bool,
    native_frame_available: bool,
    /// Deferred execution error from `finish_frame`
    /// (present/readback): surfaced by the next
    /// `execute`/`execute_partial` call instead of being
    /// swallowed (REN-03, Phase M00.1).
    deferred_error: Option<GpuError>,
    /// Whether the last execution error is in a class the
    /// `Auto` policy may recover from on the CPU backend.
    last_execution_fallback: bool,
    readback_enabled: bool,
    image_pipeline: Option<GpuImagePipeline>,
    image_stencil_pipeline: Option<GpuImagePipeline>,
    image_stencil_format: u32,
    rect_stencil_pipeline: Option<GpuPipeline>,
    rect_stencil_format: u32,
    clip_inc_pipeline: Option<GpuImagePipeline>,
    clip_dec_pipeline: Option<GpuImagePipeline>,
    clip_pipeline_format: u32,
    clip_vertex_buffer: Option<GpuBuffer>,
    clip_index_buffer: Option<GpuBuffer>,
    clip_vertices: Vec<f32>,
    clip_indices: Vec<u32>,
    vector_pipeline: Option<GpuImagePipeline>,
    vector_stencil_pipeline: Option<GpuImagePipeline>,
    vector_stencil_format: u32,
    vector_pipeline_format: u32,
    vector_vertex_buffer: Option<GpuBuffer>,
    vector_index_buffer: Option<GpuBuffer>,
    vector_vertices: Vec<f32>,
    vector_indices: Vec<u32>,
    mask_cache: PathMaskCache,
    vector_mode: crate::engine::backend::VectorRasterMode,
    coverage: self::vector::CoverageSlot,
    /// Phase 05D pooled render targets + deferred set frees.
    target_pool: self::composition::TargetPool,
    pending_set_frees: Vec<(u64, Vec<VkDescriptorSet>)>,
    passes_pool_present: Option<GpuRenderPasses>,
    /// Current recording target rectangle (device-physical
    /// origin + size); set by record_into, restored after.
    rec_origin_x: i32,
    rec_origin_y: i32,
    rec_width: u32,
    rec_height: u32,
    // Phase 05D effect pipelines: main-format group
    // (offscreen RGBA or swapchain) and pool-format group
    // (pool-target render passes share the format).
    composite_pipeline: Option<GpuImagePipeline>,
    composite_stencil_pipeline: Option<GpuImagePipeline>,
    blend_pipeline: Option<GpuImagePipeline>,
    blend_stencil_pipeline: Option<GpuImagePipeline>,
    shadow_analytic_pipeline: Option<GpuImagePipeline>,
    shadow_analytic_stencil_pipeline: Option<GpuImagePipeline>,
    vector_blend_pipeline: Option<GpuImagePipeline>,
    vector_blend_stencil_pipeline: Option<GpuImagePipeline>,
    effect_main_format: u32,
    blur_pipeline: Option<GpuImagePipeline>,
    mask_grad_pipeline: Option<GpuImagePipeline>,
    mask_raster_pipeline: Option<GpuImagePipeline>,
    tint_pipeline: Option<GpuImagePipeline>,
    tint_stencil_pipeline: Option<GpuImagePipeline>,
    shadow_extract_pipeline: Option<GpuImagePipeline>,
    effect_pool_format: u32,
    effect_vertex_buffer: Option<GpuBuffer>,
    effect_index_buffer: Option<GpuBuffer>,
    effect_vertices: Vec<f32>,
    effect_indices: Vec<u32>,
    vector_blend_vertex_buffer: Option<GpuBuffer>,
    vector_blend_index_buffer: Option<GpuBuffer>,
    vector_blend_vertices: Vec<f32>,
    vector_blend_indices: Vec<u32>,
    /// Lazily allocated blend descriptor sets keyed by
    /// (snapshot view, layer/mask view, stencil variant).
    blend_sets: std::collections::HashMap<(usize, usize, bool), VkDescriptorSet>,
    vector_blend_sets: std::collections::HashMap<(usize, usize, bool), VkDescriptorSet>,
    /// Timestamp segment labels for the current/last frame:
    /// (begin slot, end slot, category 0..4).
    ts_labels: Vec<(u32, u32, u8)>,
    ts_next: u32,
    ts_open: Option<(u32, u8)>,
    text_pipeline: Option<GpuImagePipeline>,
    text_stencil_pipeline: Option<GpuImagePipeline>,
    text_stencil_format: u32,
    text_pipeline_format: u32,
    atlas: self::glyph_atlas::GlyphAtlas,
    atlas_available: bool,
    atlas_config: Option<String>,
    text_fb_sets: std::collections::HashMap<(usize, usize, bool), VkDescriptorSet>,
    text_gen_seen: u64,
    text_vertex_buffer: Option<GpuBuffer>,
    text_index_buffer: Option<GpuBuffer>,
    text_vertices: Vec<f32>,
    text_indices: Vec<u32>,
    image_pipeline_format: u32,
    sampler: VkSampler,
    descriptor_pool: VkDescriptorPool,
    texture_cache: TextureCache,
    image_vertex_buffer: Option<GpuBuffer>,
    image_index_buffer: Option<GpuBuffer>,
    image_vertices: Vec<f32>,
    image_indices: Vec<u32>,
    staging_scratch: Vec<u8>,
    /// Reusable synchronous staging buffer (KPA-07B): grown
    /// to the largest batch seen, never shrunk, and only
    /// refilled after the previous upload's submit+wait
    /// completed, so its regions are never overwritten while
    /// GPU execution still references them.
    staging_buffer: Option<GpuBuffer>,
    frame_no: u64,
    /// Aggregate cache/pool ceilings (05E.0 budget).
    budget: self::budget::MemoryBudget,
    ctx: VulkanContext,
}

/// One textured quad of the image pipeline.
struct ImageQuad {
    rect: RoundedRect,
    uv: ([f32; 2], [f32; 2]),
    opacity: f32,
    transform: Transform2D,
}

impl GpuBackend {
    /// Whether command `idx` belongs to the in-flight partial
    /// frame's kept set (always true outside partial frames).
    fn partial_keeps(&mut self, idx: usize) -> bool {
        if self.partial_keep.is_none() {
            return true;
        }
        let target = idx as u32;
        // A smaller index than the previous query means a new
        // traversal started (phases run back to back); restart
        // the cursor. Within a traversal queries only advance.
        if matches!(self.partial_last, Some(last) if target < last) {
            self.partial_cursor = 0;
        }
        self.partial_last = Some(target);
        loop {
            let kept = self.partial_keep.as_ref().expect("checked above");
            match kept.get(self.partial_cursor) {
                Some(&next) if next < target => self.partial_cursor += 1,
                Some(&next) => return next == target,
                None => return false,
            }
        }
    }

    /// Ensures the reusable staging buffer holds
    /// `staging_scratch` and returns its handle. Grows the
    /// buffer only when the batch exceeds its capacity.
    /// Contract: every caller submits and fence-waits its
    /// transfer before returning (prepare-phase uploads on
    /// `self.commands`), so no pending GPU work can still
    /// reference the previous contents when this refills.
    /// Memory is host-visible + host-coherent (the existing
    /// staging memory type), so no flush/invalidate ranges
    /// are required.
    fn refill_staging(&mut self) -> GpuResult<VkBuffer> {
        let needed = self.staging_scratch.len().max(1) as VkDeviceSize;
        if self
            .staging_buffer
            .as_ref()
            .is_none_or(|buffer| buffer.size < needed)
        {
            self.staging_buffer = Some(GpuBuffer::create(
                &self.ctx,
                needed,
                VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            )?);
        }
        let buffer = self.staging_buffer.as_mut().expect("just ensured");
        let mapped = buffer.map(&self.ctx)?;
        // SAFETY: scratch length <= buffer size (ensured
        // above); the mapped range is the whole allocation.
        unsafe {
            std::ptr::copy_nonoverlapping(
                self.staging_scratch.as_ptr(),
                mapped,
                self.staging_scratch.len(),
            );
        }
        buffer.unmap(&self.ctx);
        Ok(buffer.buffer)
    }

    pub(crate) fn new(
        logical_width: usize,
        logical_height: usize,
        background: Color,
        density: f32,
    ) -> GpuResult<Self> {
        let ctx = VulkanContext::create()?;
        let budget = self::budget::MemoryBudget::for_target_os();
        let passes_off = GpuRenderPasses::create(
            &ctx,
            VK_FORMAT_R8G8B8A8_UNORM,
            VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
        )?;
        let pipeline = GpuPipeline::create(&ctx, passes_off.clear, 0, StencilMode::Disabled)?;
        let physical = (
            crate::engine::surface::physical_dimension(logical_width, density)
                .unwrap_or(logical_width),
            crate::engine::surface::physical_dimension(logical_height, density)
                .unwrap_or(logical_height),
        );
        let commands = CommandResources::create(&ctx)?;
        let query_pool = create_query_pool(&ctx)?;
        let mut backend = Self {
            pipeline,
            rect_stencil_pipeline: None,
            rect_stencil_format: VK_FORMAT_R8G8B8A8_UNORM,
            color_image: None,
            scratch_off: None,
            scratch_off_layout: VK_IMAGE_LAYOUT_UNDEFINED,
            scratch_present: None,
            scratch_present_layout: VK_IMAGE_LAYOUT_UNDEFINED,
            scratch_present_format: 0,
            scratch_present_extent: (0, 0),
            present_text_fbs: Vec::new(),
            persistent: None,
            retained_layers: self::composition::RetainedLayers::default(),
            persistent_valid: false,
            target_generation: 0,
            present_offset: (0, 0),
            partial_logical_clip: None,
            partial_keep: None,
            partial_cursor: 0,
            partial_last: None,
            framebuffers_off: [VK_NULL_HANDLE; 3],
            depth_image: None,
            passes_off,
            passes_present: None,
            destroy_framebuffer: ctx.lib.destroy_framebuffer,
            vertex_buffer: None,
            index_buffer: None,
            readback_buffer: None,
            commands,
            query_pool,
            main_queries_written: false,
            destroy_query_pool: ctx.lib.destroy_query_pool,
            logical: (logical_width, logical_height),
            physical,
            density,
            background,
            mirror: Vec::new(),
            clip_stack: Vec::new(),
            stats: GpuStats::default(),
            last_raster_duration: Duration::ZERO,
            vertices: Vec::new(),
            indices: Vec::new(),
            swapchain: None,
            present_pipeline: None,
            frame_slots: Vec::new(),
            next_submission: 0,
            current_submission: 0,
            pool_submission: 0,
            frame_index: 0,
            last_present_slot: 0,
            last_image_index: 0,
            pending_present: None,
            swapchain_dirty: false,
            mirror_valid: true,
            offscreen_frame_valid: false,
            native_frame_available: false,
            deferred_error: None,
            last_execution_fallback: false,
            readback_enabled: true,
            image_pipeline: None,
            image_stencil_pipeline: None,
            image_stencil_format: 0,
            clip_inc_pipeline: None,
            clip_dec_pipeline: None,
            clip_pipeline_format: 0,
            clip_vertex_buffer: None,
            clip_index_buffer: None,
            clip_vertices: Vec::new(),
            clip_indices: Vec::new(),
            vector_pipeline: None,
            vector_stencil_pipeline: None,
            vector_stencil_format: 0,
            vector_pipeline_format: 0,
            vector_vertex_buffer: None,
            vector_index_buffer: None,
            vector_vertices: Vec::new(),
            vector_indices: Vec::new(),
            mask_cache: PathMaskCache::with_limits(
                self::path_mask_cache::MAX_MASKS,
                budget.mask_bytes,
            ),
            vector_mode: Default::default(),
            coverage: self::vector::CoverageSlot::new(),
            target_pool: self::composition::TargetPool::with_limits(
                budget.pool_entries,
                budget.pool_bytes,
            ),
            pending_set_frees: Vec::new(),
            passes_pool_present: None,
            rec_origin_x: 0,
            rec_origin_y: 0,
            rec_width: physical.0 as u32,
            rec_height: physical.1 as u32,
            composite_pipeline: None,
            composite_stencil_pipeline: None,
            blend_pipeline: None,
            blend_stencil_pipeline: None,
            shadow_analytic_pipeline: None,
            shadow_analytic_stencil_pipeline: None,
            vector_blend_pipeline: None,
            vector_blend_stencil_pipeline: None,
            effect_main_format: 0,
            blur_pipeline: None,
            mask_grad_pipeline: None,
            mask_raster_pipeline: None,
            tint_pipeline: None,
            tint_stencil_pipeline: None,
            shadow_extract_pipeline: None,
            effect_pool_format: 0,
            effect_vertex_buffer: None,
            effect_index_buffer: None,
            effect_vertices: Vec::new(),
            effect_indices: Vec::new(),
            vector_blend_vertex_buffer: None,
            vector_blend_index_buffer: None,
            vector_blend_vertices: Vec::new(),
            vector_blend_indices: Vec::new(),
            blend_sets: std::collections::HashMap::new(),
            vector_blend_sets: std::collections::HashMap::new(),
            ts_labels: Vec::new(),
            ts_next: 2,
            ts_open: None,
            text_pipeline: None,
            text_stencil_pipeline: None,
            text_stencil_format: 0,
            text_pipeline_format: 0,
            atlas: self::glyph_atlas::GlyphAtlas::with_pages(
                1024,
                budget.atlas_pages,
                budget.color_atlas_pages(),
            ),
            atlas_available: false,
            atlas_config: None,
            text_fb_sets: std::collections::HashMap::new(),
            text_gen_seen: 0,
            text_vertex_buffer: None,
            text_index_buffer: None,
            text_vertices: Vec::new(),
            text_indices: Vec::new(),
            image_pipeline_format: 0,
            sampler: VK_NULL_HANDLE,
            descriptor_pool: VK_NULL_HANDLE,
            texture_cache: TextureCache::with_limits(
                self::texture_cache::MAX_TEXTURES,
                budget.texture_bytes,
            ),
            image_vertex_buffer: None,
            image_index_buffer: None,
            image_vertices: Vec::new(),
            image_indices: Vec::new(),
            staging_scratch: Vec::new(),
            staging_buffer: None,
            frame_no: 0,
            budget,
            ctx,
            spatial: spatial::SpatialGpuState::default(),
        };
        // Native hosts may attach before the first frame. Defer the
        // offscreen color attachments until an offscreen frame is needed.
        backend.create_target(physical, false)?;
        backend.init_image_resources()?;
        Ok(backend)
    }

    fn ensure_index_capacity(&mut self, needed_bytes: usize) -> GpuResult<()> {
        let current = self
            .index_buffer
            .as_ref()
            .map(|buffer| buffer.size as usize)
            .unwrap_or(0);
        if current >= needed_bytes {
            return Ok(());
        }
        self.index_buffer = None;
        let buffer = GpuBuffer::create(
            &self.ctx,
            needed_bytes.max(24) as VkDeviceSize,
            VK_BUFFER_USAGE_INDEX_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
        )?;
        self.index_buffer = Some(buffer);
        self.refresh_memory_stat();
        Ok(())
    }

    fn create_target(&mut self, physical: (usize, usize), offscreen: bool) -> GpuResult<()> {
        self.offscreen_frame_valid = false;
        self.native_frame_available = false;
        self.free_all_text_fb_sets();
        self.destroy_offscreen_fbs();
        self.color_image = None;
        self.scratch_off = None;
        self.scratch_off_layout = VK_IMAGE_LAYOUT_UNDEFINED;
        self.depth_image = None;
        self.readback_buffer = None;
        let (width, height) = physical;
        let count = width
            .checked_mul(height)
            .ok_or_else(|| GpuError::Unsupported("framebuffer too large".into()))?;
        if count == 0 {
            self.physical = physical;
            self.mirror = Vec::new();
            self.mirror_valid = true;
            return Ok(());
        }
        // Pixel storage is only needed after a GPU readback. In native
        // mode the window system presents directly from the swapchain.
        self.mirror = Vec::new();
        self.mirror_valid = false;
        let depth = GpuImage::create_depth_target(&self.ctx, width as u32, height as u32)?;
        if !offscreen {
            self.depth_image = Some(depth);
            self.physical = physical;
            self.refresh_memory_stat();
            return Ok(());
        }
        let image = GpuImage::create_color_target(&self.ctx, width as u32, height as u32)?;
        let scratch = GpuImage::create_color_scratch(
            &self.ctx,
            width as u32,
            height as u32,
            VK_FORMAT_R8G8B8A8_UNORM,
        )?;
        let mut fbs = [VK_NULL_HANDLE; 3];
        let mut created: Vec<VkFramebuffer> = Vec::new();
        let mut build = || -> GpuResult<()> {
            for (slot, rp) in [
                self.passes_off.clear,
                self.passes_off.load,
                self.passes_off.text,
            ]
            .iter()
            .enumerate()
            {
                // Text framebuffer: [scratch, depth, target].
                let attachments: &[VkImageView] = if slot == 2 {
                    &[scratch.view, depth.view, image.view]
                } else {
                    &[image.view, depth.view]
                };
                let fb =
                    create_framebuffer(&self.ctx, *rp, attachments, width as u32, height as u32)?;
                fbs[slot] = fb;
                created.push(fb);
            }
            Ok(())
        };
        if let Err(error) = build() {
            if let Some(destroy) = self.destroy_framebuffer {
                for fb in created {
                    // SAFETY: created by this backend above.
                    unsafe {
                        destroy(self.ctx.device, fb, std::ptr::null());
                    }
                }
            }
            return Err(error);
        }
        self.framebuffers_off = fbs;
        self.scratch_off = Some(scratch);
        self.scratch_off_layout = VK_IMAGE_LAYOUT_UNDEFINED;
        self.color_image = Some(image);
        self.depth_image = Some(depth);
        self.physical = physical;
        self.refresh_memory_stat();
        Ok(())
    }

    fn ensure_readback_buffer(&mut self) -> GpuResult<()> {
        if self.readback_buffer.is_some() {
            return Ok(());
        }
        let bytes = self
            .physical
            .0
            .checked_mul(self.physical.1)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| GpuError::Unsupported("readback too large".into()))?;
        let readback = GpuBuffer::create(
            &self.ctx,
            bytes as VkDeviceSize,
            VK_BUFFER_USAGE_TRANSFER_DST_BIT,
            // HOST_CACHED matters: reading the copy back from
            // write-combining memory measured ~300 ms at
            // 1280x720 (05B.0 diagnosis); cached reads are
            // orders of magnitude faster for the mirror.
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT
                | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT
                | VK_MEMORY_PROPERTY_HOST_CACHED_BIT,
        )?;
        self.readback_buffer = Some(readback);
        self.refresh_memory_stat();
        Ok(())
    }

    fn destroy_offscreen_fbs(&mut self) {
        if let Some(destroy) = self.destroy_framebuffer {
            for fb in self.framebuffers_off {
                if !fb.is_null() {
                    // SAFETY: framebuffers created by this backend.
                    unsafe {
                        destroy(self.ctx.device, fb, std::ptr::null());
                    }
                }
            }
        }
        self.framebuffers_off = [VK_NULL_HANDLE; 3];
    }

    /// Native presentation records into the persistent target or the
    /// swapchain. Neither path uses the offscreen color attachments.
    /// The depth attachment remains shared with the swapchain framebuffers.
    fn release_offscreen_colors(&mut self) {
        self.idle();
        self.offscreen_frame_valid = false;
        self.destroy_offscreen_fbs();
        self.color_image = None;
        self.scratch_off = None;
        self.scratch_off_layout = VK_IMAGE_LAYOUT_UNDEFINED;
        self.readback_buffer = None;
        self.refresh_memory_stat();
    }

    /// Real allocated bytes by category (06A memory
    /// diagnostics; each image's bytes come from
    /// VkMemoryRequirements, buffers from their allocation
    /// size). Categories are disjoint: framebuffer targets,
    /// geometry/staging buffers, glyph atlas, texture and
    /// mask caches, and the render-target pool. Swapchain
    /// images are driver-owned and not counted.
    fn memory_breakdown(&self) -> (usize, usize, usize, usize, usize, usize) {
        let mut framebuffer: usize = [
            &self.color_image,
            &self.depth_image,
            &self.scratch_off,
            &self.scratch_present,
        ]
        .into_iter()
        .flatten()
        .map(|image| image.bytes)
        .sum();
        if let Some(target) = &self.persistent {
            framebuffer += target.color.bytes + target.depth.bytes;
            framebuffer += target.text_scratch.as_ref().map_or(0, |image| image.bytes);
        }
        let vertex = [
            &self.vertex_buffer,
            &self.index_buffer,
            &self.readback_buffer,
            &self.image_vertex_buffer,
            &self.image_index_buffer,
            &self.clip_vertex_buffer,
            &self.clip_index_buffer,
            &self.vector_vertex_buffer,
            &self.vector_index_buffer,
            &self.text_vertex_buffer,
            &self.text_index_buffer,
            &self.effect_vertex_buffer,
            &self.effect_index_buffer,
            &self.vector_blend_vertex_buffer,
            &self.vector_blend_index_buffer,
            // Retained reusable staging (KPA-07B): its
            // capacity is largest-batch resident memory and
            // must count toward reported GPU memory.
            &self.staging_buffer,
        ]
        .into_iter()
        .flatten()
        .map(|buffer| buffer.size as usize)
        .sum();
        let atlas = self.atlas.total_bytes();
        let textures = self.texture_cache.bytes();
        let masks = self.mask_cache.bytes();
        let pool = self.target_pool.bytes_in_use()
            + self.target_pool.bytes_retained()
            + self.target_pool.bytes_pending();
        (framebuffer, vertex, atlas, textures, masks, pool)
    }

    fn refresh_memory_stat(&mut self) {
        let (fb, vertex, atlas, textures, masks, pool) = self.memory_breakdown();
        let bytes = fb + vertex + atlas + textures + masks + pool;
        self.stats.memory_bytes = bytes;
        if bytes > self.stats.memory_peak_bytes {
            self.stats.memory_peak_bytes = bytes;
        }
    }

    fn ensure_vertex_capacity(&mut self, needed_bytes: usize) -> GpuResult<()> {
        let current = self
            .vertex_buffer
            .as_ref()
            .map(|buffer| buffer.size as usize)
            .unwrap_or(0);
        if current >= needed_bytes {
            return Ok(());
        }
        // Caller guarantees the previous submission was
        // waited on (execute start), so replacing is safe.
        self.vertex_buffer = None;
        let buffer = GpuBuffer::create(
            &self.ctx,
            needed_bytes.max(8) as VkDeviceSize,
            VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
        )?;
        self.vertex_buffer = Some(buffer);
        self.refresh_memory_stat();
        Ok(())
    }

    fn effective_scissor(&self) -> VkRect2D {
        let mut logical = Clip {
            left: 0,
            top: 0,
            right: self.logical.0,
            bottom: self.logical.1,
        };
        for clip in &self.clip_stack {
            logical = Clip {
                left: logical.left.max(clip.left),
                top: logical.top.max(clip.top),
                right: logical.right.min(clip.right),
                bottom: logical.bottom.min(clip.bottom),
            };
        }
        if let Some(partial) = &self.partial_logical_clip {
            logical = Clip {
                left: logical.left.max(partial.left),
                top: logical.top.max(partial.top),
                right: logical.right.min(partial.right),
                bottom: logical.bottom.min(partial.bottom),
            };
        }
        let physical = logical
            .scaled_f32(self.density)
            .clamped(self.physical.0, self.physical.1);
        // Map device-physical clip into the recording
        // target's local pixels (identity for the main
        // target, origin-offset for layer targets).
        if self.rec_width == 0 || self.rec_height == 0 {
            return VkRect2D {
                offset: VkOffset2D {
                    x: physical.left as i32,
                    y: physical.top as i32,
                },
                extent: VkExtent2D {
                    width: (physical.right - physical.left) as u32,
                    height: (physical.bottom - physical.top) as u32,
                },
            };
        }
        let left =
            (physical.left as i32 - self.rec_origin_x).clamp(0, self.rec_width as i32) as u32;
        let top = (physical.top as i32 - self.rec_origin_y).clamp(0, self.rec_height as i32) as u32;
        let right =
            (physical.right as i32 - self.rec_origin_x).clamp(0, self.rec_width as i32) as u32;
        let bottom =
            (physical.bottom as i32 - self.rec_origin_y).clamp(0, self.rec_height as i32) as u32;
        VkRect2D {
            offset: VkOffset2D {
                x: left as i32,
                y: top as i32,
            },
            extent: VkExtent2D {
                width: right.saturating_sub(left),
                height: bottom.saturating_sub(top),
            },
        }
    }

    /// Device-physical x to NDC x in the recording target.
    fn rec_ndc_x(&self, dev_phys_x: f32) -> f32 {
        let w = if self.rec_width == 0 {
            self.physical.0.max(1)
        } else {
            self.rec_width as usize
        };
        let ox = if self.rec_width == 0 {
            0
        } else {
            self.rec_origin_x
        };
        (dev_phys_x - ox as f32) / w as f32 * 2.0 - 1.0
    }

    fn rec_ndc_y(&self, dev_phys_y: f32) -> f32 {
        let h = if self.rec_height == 0 {
            self.physical.1.max(1)
        } else {
            self.rec_height as usize
        };
        let oy = if self.rec_height == 0 {
            0
        } else {
            self.rec_origin_y
        };
        (dev_phys_y - oy as f32) / h as f32 * 2.0 - 1.0
    }

    fn unsupported(&mut self, op: &'static str) {
        self.stats.note_unsupported(op);
    }
}

fn content_fits(offset: (i32, i32), size: (u32, u32), extent: (u32, u32)) -> bool {
    let fits = |origin, length, limit| {
        u32::try_from(origin)
            .ok()
            .and_then(|start| start.checked_add(length))
            .is_some_and(|end| end <= limit)
    };
    fits(offset.0, size.0, extent.0) && fits(offset.1, size.1, extent.1)
}

#[test]
fn presented_content_bounds() {
    assert!(content_fits((0, 24), (400, 776), (400, 800)));
    assert!(!content_fits((0, 25), (400, 776), (400, 800)));
    assert!(!content_fits((-1, 0), (400, 800), (400, 800)));
    assert!(!content_fits((1, 0), (u32::MAX, 1), (u32::MAX, 1)));
}

impl Drop for GpuBackend {
    fn drop(&mut self) {
        // Idle the device before any field drops so pending
        // work never references destroyed resources. Fields
        // then drop in declaration order (ctx last).
        if !self.ctx.device.is_null()
            && let Some(wait_idle) = self.ctx.lib.device_wait_idle
        {
            // SAFETY: live device owned by ctx.
            unsafe {
                let _ = wait_idle(self.ctx.device);
            }
        }
        self.free_all_text_fb_sets();
        {
            let sets = self.mask_cache.drain_sets();
            if !sets.is_empty()
                && let Some(free_sets) = self.ctx.lib.free_descriptor_sets
            {
                // SAFETY: sets allocated from this pool;
                // device idled at drop start.
                unsafe {
                    free_sets(
                        self.ctx.device,
                        self.descriptor_pool,
                        sets.len() as u32,
                        sets.as_ptr(),
                    );
                }
            }
        }
        self.destroy_present_text_fbs();
        self.destroy_persistent();
        // Offscreen framebuffers were leaked here until
        // 05E.0 validation (3 objects at vkDestroyDevice).
        self.destroy_offscreen_fbs();
        {
            let mut sets = Vec::new();
            for (_, pending) in self.pending_set_frees.drain(..) {
                sets.extend(pending);
            }
            self.free_sets_filtered(&sets);
        }
        self.target_pool.clear_all();
        self.retained_layers.clear();
        if !self.descriptor_pool.is_null() {
            if let Some(destroy) = self.ctx.lib.destroy_descriptor_pool {
                // SAFETY: pool created by new(); device idle.
                unsafe {
                    destroy(self.ctx.device, self.descriptor_pool, std::ptr::null());
                }
            }
            self.descriptor_pool = VK_NULL_HANDLE;
        }
        if !self.sampler.is_null() {
            if let Some(destroy) = self.ctx.lib.destroy_sampler {
                // SAFETY: sampler created by new(); device idle.
                unsafe {
                    destroy(self.ctx.device, self.sampler, std::ptr::null());
                }
            }
            self.sampler = VK_NULL_HANDLE;
        }
        if !self.query_pool.is_null() {
            if let Some(destroy) = self.destroy_query_pool {
                // SAFETY: pool created by new(); device idle.
                unsafe {
                    destroy(self.ctx.device, self.query_pool, std::ptr::null());
                }
            }
            self.query_pool = VK_NULL_HANDLE;
        }
    }
}

/// Error-class contract for GPU execution failures
/// (REN-03, Phase M00.1):
/// - *scene unsupported* is rejected pre-execution by
///   `unsupported_op` (strict Gpu fails there, Auto may
///   transition before any draw);
/// - *device lost / out-of-memory / surface lost / pool
///   exhaustion* are fallback-eligible in `Auto` (the
///   Frame re-executes the same list on CPU);
/// - everything else (font errors, loader/symbol errors,
///   unexpected Vulkan codes) propagates as a render error
///   in every mode — never reported as success.
fn gpu_error_fallback_eligible(error: &GpuError) -> bool {
    match error {
        GpuError::Vk(code, _) => matches!(
            *code,
            VK_ERROR_DEVICE_LOST
                | VK_ERROR_OUT_OF_HOST_MEMORY
                | VK_ERROR_OUT_OF_DEVICE_MEMORY
                | VK_ERROR_SURFACE_LOST_KHR
        ),
        GpuError::Unsupported(_) => true,
        _ => false,
    }
}

fn gpu_error_to_frame_error(error: GpuError) -> FontManagerError {
    match error {
        GpuError::Font(inner) => inner,
        other => FontManagerError::Unsupported(format!("GPU execution failed: {other}")),
    }
}

impl RenderBackend for GpuBackend {
    fn name(&self) -> &'static str {
        "gpu-vulkan"
    }

    fn begin_frame(&mut self) {
        self.clip_stack.clear();
        self.stats.draw_calls = 0;
        self.stats.text_draw_calls = 0;
        self.stats.vector_triangles = 0;
        self.stats.text_segment_copies_frame = 0;
        self.stats.layers_completed = 0;
        self.stats.layer_depth_max = 0;
        self.stats.effect_passes = 0;
        self.stats.blur_duration = Duration::ZERO;
        self.stats.shadow_duration = Duration::ZERO;
        self.stats.mask_duration = Duration::ZERO;
        self.stats.backdrop_duration = Duration::ZERO;
        self.stats.composite_duration = Duration::ZERO;
        // Per-frame timestamp attribution (M09.1): cleared
        // until this frame's read succeeds; an unavailable
        // read reports no measurement, never the previous
        // frame's duration.
        self.stats.gpu_time_ns = 0;
        self.stats.gpu_time_submission = 0;
        self.stats.pixels_processed = 0;
        self.stats.target_bytes_peak = 0;
    }

    fn execute(
        &mut self,
        commands: &[DrawCommand],
        fonts: &mut FontManager,
    ) -> Result<(), FontManagerError> {
        // A present/readback error deferred from the
        // previous finish_frame surfaces now (REN-03):
        // the frame that produced it was never presented,
        // but the error must not vanish.
        if let Some(deferred) = self.deferred_error.take() {
            self.last_execution_fallback = gpu_error_fallback_eligible(&deferred);
            return Err(gpu_error_to_frame_error(deferred));
        }
        self.next_submission = self.next_submission.wrapping_add(1).max(1);
        self.current_submission = self.next_submission;
        self.pool_submission = self.current_submission;
        let started = Instant::now();
        let result = self.execute_inner(commands, fonts);
        self.last_raster_duration = started.elapsed();
        match result {
            Ok(()) => {
                self.last_execution_fallback = false;
                Ok(())
            }
            Err(error) => {
                self.stats.note_error(&error);
                self.last_execution_fallback = gpu_error_fallback_eligible(&error);
                Err(gpu_error_to_frame_error(error))
            }
        }
    }

    fn execution_error_fallback_eligible(&self) -> bool {
        self.last_execution_fallback
    }

    fn has_deferred_error(&self) -> bool {
        self.deferred_error.is_some()
    }

    fn finish_frame(&mut self) {
        if self.swapchain.is_some() {
            self.present_pending();
            return;
        }
        if !self.readback_enabled {
            // Bench/diagnostics mode: skip the copy; the
            // mirror is stale until an explicit readback().
            self.mirror_valid = false;
            return;
        }
        if let Err(error) = self.readback() {
            self.stats.note_error(&error);
            // Deferred: surfaces on the next execute()
            // (REN-03) instead of vanishing here.
            if self.deferred_error.is_none() {
                self.deferred_error = Some(error);
            }
        }
    }

    fn last_raster_duration(&self) -> Duration {
        self.last_raster_duration
    }

    fn layer_stats(&self) -> super::super::composition::LayerStats {
        let mut stats = super::super::composition::LayerStats::default();
        stats.active_layers_max = self.stats.layer_depth_max;
        stats.layers_completed = self.stats.layers_completed;
        stats.surfaces_allocated = self.stats.targets_allocated;
        stats.surfaces_reused = self.stats.targets_reused;
        stats.intermediate_bytes = self.target_pool.bytes_in_use()
            + self.target_pool.bytes_retained()
            + self.target_pool.bytes_pending();
        stats.peak_intermediate_bytes = self.stats.target_bytes_peak;
        stats.composite_duration = self.stats.composite_duration;
        stats.filter_duration = self.stats.blur_duration
            + self.stats.shadow_duration
            + self.stats.mask_duration
            + self.stats.backdrop_duration;
        stats.pixels_processed = self.stats.pixels_processed;
        stats
    }

    fn is_gpu_backend(&self) -> bool {
        true
    }

    fn device_type_code(&self) -> i32 {
        self.ctx.info.device_type
    }

    fn set_present_offset(&mut self, x: i32, y: i32) {
        if self.present_offset != (x, y) {
            self.present_offset = (x, y);
            // M06.6: the persistent target's placement is
            // captured at rebuild time, so an origin-only
            // change (same size — the resize path no-ops)
            // would present stale pixels at the wrong offset.
            // Invalidate like the error path: next present
            // rebuilds and clear-paints a full frame.
            self.persistent_valid = false;
            self.target_generation += 1;
        }
    }

    fn set_vector_raster_mode(&mut self, mode: crate::engine::backend::VectorRasterMode) {
        self.vector_mode = mode;
    }

    fn vector_raster_mode(&self) -> crate::engine::backend::VectorRasterMode {
        self.vector_mode
    }

    fn gpu_info(&self) -> GpuInfo {
        let (mem_fb, mem_vertex, mem_atlas, mem_textures, mem_masks, mem_pool) =
            self.memory_breakdown();
        GpuInfo {
            available: true,
            device_name: self.ctx.info.name.clone(),
            device_type: self.ctx.info.type_name().to_string(),
            api_version: self.ctx.info.api_version_string(),
            max_compute_workgroup_count: self.ctx.info.max_compute_workgroup_count,
            max_compute_workgroup_invocations: self.ctx.info.max_compute_workgroup_invocations,
            draw_calls: self.stats.draw_calls,
            memory_bytes: self.stats.memory_bytes,
            spatial_meshes: self.spatial_diagnostics().meshes,
            spatial_vertex_bytes: self.spatial_diagnostics().vertex_bytes,
            spatial_index_bytes: self.spatial_diagnostics().index_bytes,
            spatial_vertex_alloc_bytes: self.spatial_diagnostics().vertex_alloc_bytes,
            spatial_index_alloc_bytes: self.spatial_diagnostics().index_alloc_bytes,
            spatial_retired_bytes: self.spatial_diagnostics().retired_bytes,
            spatial_uploads: self.spatial_diagnostics().uploads,
            spatial_views_drawn: self.spatial_diagnostics().views_drawn,
            spatial_depth_format: self.spatial_diagnostics().depth_format,
            spatial_target_width: self.spatial_diagnostics().target_width,
            spatial_target_height: self.spatial_diagnostics().target_height,
            spatial_target_bytes: self.spatial_diagnostics().target_bytes,
            spatial_textures: self.spatial_diagnostics().textures,
            spatial_texture_bytes: self.spatial_diagnostics().texture_bytes,
            unsupported_ops: self.stats.unsupported_summary(),
            unsupported_count: self.stats.unsupported_count,
            submit_duration: self.stats.submit_duration,
            prep_duration: self.stats.prep_duration,
            record_duration: self.stats.record_duration,
            fence_wait_duration: self.stats.fence_wait_duration,
            readback_duration: self.stats.readback_duration,
            gpu_time_ns: self.stats.gpu_time_ns,
            gpu_time_submission: self.stats.gpu_time_submission,
            readbacks: self.stats.readbacks,
            transfer_bytes: self.stats.transfer_bytes,
            present_duration: self.stats.present_duration,
            acquire_duration: (self.swapchain.is_some())
                .then_some(self.stats.acquire_duration)
                .filter(|d| *d != Duration::ZERO),
            memory_framebuffer_bytes: mem_fb,
            memory_vertex_bytes: mem_vertex,
            memory_atlas_bytes: mem_atlas,
            memory_texture_bytes: mem_textures,
            memory_mask_bytes: mem_masks,
            memory_pool_bytes: mem_pool,
            targets_destroyed: self.target_pool.destroyed(),
            budget_aggregate_bytes: self.budget.aggregate_bytes(),
            budget_exceeded: mem_atlas + mem_textures + mem_masks + mem_pool
                > self.budget.aggregate_bytes(),
            memory_peak_bytes: self.stats.memory_peak_bytes,
            pool_reuse_misses: self.target_pool.reuse_misses(),
            layer_cache_hits: self.retained_layers.hits,
            layer_cache_misses: self.retained_layers.misses,
            retained_layers: self.retained_layers.len(),
            present_mode: if self.swapchain.is_some() {
                "native".to_string()
            } else {
                "cpu-mirror".to_string()
            },
            swapchain_images: self.swapchain.as_ref().map_or(0, |sc| sc.images.len()),
            frames_in_flight: if self.swapchain.is_some() {
                self.frame_slots.len()
            } else {
                1
            },
            skipped_frames: self.stats.skipped_frames,
            swapchain_recreations: self.stats.swapchain_recreations,
            surface_format: self
                .swapchain
                .as_ref()
                .map(|sc| format_name(sc.format))
                .unwrap_or_default(),
            surface_transform: self
                .swapchain
                .as_ref()
                .map(|sc| transform_name(sc.caps.current_transform))
                .unwrap_or_default(),
            atlas_pages: self.atlas.page_count(),
            atlas_glyphs: self.atlas.glyph_count(),
            atlas_hits: self.atlas.hits(),
            atlas_misses: self.atlas.misses(),
            atlas_uploads: self.atlas.uploads(),
            atlas_upload_bytes: self.atlas.upload_bytes(),
            atlas_evictions: self.atlas.evictions(),
            text_draw_calls: self.stats.text_draw_calls,
            path_masks: self.mask_cache.len(),
            mask_hits: self.mask_cache.hits(),
            mask_misses: self.mask_cache.misses(),
            vector_triangles: self.stats.vector_triangles,
            tessellation_duration: self.stats.tessellation_duration,
            vector_mode: self.vector_mode.name(),
            compute_supported: self.ctx.info.compute_supported,
            vector_jobs_gpu: self.stats.vector_jobs_gpu,
            vector_jobs_hybrid: self.stats.vector_jobs_hybrid,
            vector_fallbacks: self.stats.vector_fallbacks,
            vector_fallback_last: self.stats.vector_fallback_last,
            vector_edges: self.stats.vector_edges,
            vector_edge_refs: self.stats.vector_edge_refs,
            vector_bands: self.stats.vector_bands,
            vector_est_work: self.stats.vector_est_work,
            vector_dispatches: self.stats.vector_dispatches,
            vector_geometry_bytes: self.stats.vector_geometry_bytes,
            vector_geometry_duration: self.stats.vector_geometry_duration,
            vector_coverage_duration: self.stats.vector_coverage_duration,
            text_segment_copies: self.stats.text_segment_copies,
            text_segment_copies_frame: self.stats.text_segment_copies_frame,
            text_segment_bytes: self.stats.text_segment_bytes,
            layers_completed: self.stats.layers_completed,
            layer_depth_max: self.stats.layer_depth_max,
            effect_passes: self.stats.effect_passes,
            blur_duration: self.stats.blur_duration,
            shadow_duration: self.stats.shadow_duration,
            mask_duration: self.stats.mask_duration,
            backdrop_duration: self.stats.backdrop_duration,
            composite_duration: self.stats.composite_duration,
            pixels_processed: self.stats.pixels_processed,
            targets_active: self.target_pool.active_count(),
            targets_allocated: self.stats.targets_allocated,
            targets_reused: self.stats.targets_reused,
            target_bytes_in_use: self.target_pool.bytes_in_use(),
            target_bytes_retained: self.target_pool.bytes_retained(),
            target_bytes_pending: self.target_pool.bytes_pending(),
            target_bytes_peak: self.stats.target_bytes_peak,
            descriptor_sets_live: self.text_fb_sets.len()
                + self.texture_cache.set_count()
                + self.mask_cache.set_count()
                + self
                    .pending_set_frees
                    .iter()
                    .map(|(_, sets)| sets.len())
                    .sum::<usize>(),
            textures: self.texture_cache.len(),
            texture_hits: self.texture_cache.hits(),
            texture_misses: self.texture_cache.misses(),
            batches: self.stats.batches,
            submissions: self.commands.submissions(),
            layer_alloc_failures: self.stats.layer_alloc_failures,
            coverage_ssbo_bytes: self.stats.coverage_ssbo_bytes,
            errors: self.stats.errors,
            last_error: self.stats.last_error.clone(),
        }
    }

    fn render_target_generation(&self) -> u64 {
        self.target_generation
    }

    fn retains_frame(&self) -> bool {
        // Offscreen color target persists between frames;
        // swapchain images do not carry guaranteed content.
        self.swapchain.is_none()
    }

    fn supports_partial(&self) -> bool {
        // Native-present partial via the persistent target
        // (06C.5); offscreen stays full (ReusePrevious
        // covers the static case there).
        self.swapchain.is_some() && self.persistent.is_some() && self.persistent_valid
    }

    fn execute_partial(
        &mut self,
        commands: &[DrawCommand],
        damage: &[crate::core::Rect],
        keep: Option<&[u32]>,
        fonts: &mut FontManager,
    ) -> Result<(), FontManagerError> {
        if self.swapchain.is_none() || self.persistent.is_none() {
            return self.execute(commands, fonts);
        }
        if let Some(deferred) = self.deferred_error.take() {
            self.last_execution_fallback = gpu_error_fallback_eligible(&deferred);
            return Err(gpu_error_to_frame_error(deferred));
        }
        // Intersect damage rects into one logical clip
        // (bbox): disjoint rects still repaint correctly
        // because every command re-executes under the
        // clip; pixels outside the bbox are untouched.
        let bbox = damage.iter().fold(None::<Clip>, |acc, r| {
            let c = Clip {
                left: r.x.max(0.0) as usize,
                top: r.y.max(0.0) as usize,
                right: (r.x + r.width).max(0.0) as usize,
                bottom: (r.y + r.height).max(0.0) as usize,
            };
            Some(match acc {
                None => c,
                Some(b) => Clip {
                    left: b.left.min(c.left),
                    top: b.top.min(c.top),
                    right: b.right.max(c.right),
                    bottom: b.bottom.max(c.bottom),
                },
            })
        });
        self.partial_logical_clip = bbox;
        self.partial_keep = keep.map(<[u32]>::to_vec);
        self.partial_cursor = 0;
        self.partial_last = None;
        let result = self.execute_present(commands, fonts);
        self.partial_keep = None;
        self.partial_cursor = 0;
        self.partial_last = None;
        self.partial_logical_clip = None;
        match result {
            Ok(()) => Ok(()),
            Err(error) => {
                self.stats.note_error(&error);
                // Fall back to a full frame next time: the
                // persistent contents are no longer trusted.
                self.persistent_valid = false;
                self.target_generation += 1;
                // REN-03: propagate (Frame may re-execute
                // on CPU under Auto) instead of reporting
                // success for a frame that did not present.
                self.last_execution_fallback = gpu_error_fallback_eligible(&error);
                Err(gpu_error_to_frame_error(error))
            }
        }
    }

    fn set_native_surface(&mut self, surface: &crate::NativeSurface) -> bool {
        self.attach_native(surface)
    }

    fn clear_native_surface(&mut self) {
        self.detach_native();
    }

    fn release_gpu_caches(&mut self) {
        // Memory-pressure relief (06A): idle first so no
        // in-flight submission can reference what drops
        // below; then drain cache entries (images drop
        // with them), free their descriptor sets, retire
        // atlas pages through the normal frame+3 path and
        // clear the render-target pool. All resources are
        // re-created lazily on next use.
        self.idle();
        let texture_sets = self.texture_cache.drain_sets();
        self.free_sets_filtered(&texture_sets);
        drop(texture_sets);
        let mask_sets = self.mask_cache.drain_sets();
        self.free_sets_filtered(&mask_sets);
        drop(mask_sets);
        self.spatial_release_targets();
        self.atlas.flush_all(self.frame_no);
        self.target_pool.clear_all();
        self.retained_layers.clear();
        self.refresh_memory_stat();
    }

    fn present_mode(&self) -> crate::PresentMode {
        if self.swapchain.is_some() {
            crate::PresentMode::Native
        } else {
            crate::PresentMode::CpuMirror
        }
    }

    fn readback(&mut self) {
        if let Err(error) = self.readback() {
            self.stats.note_error(&error);
            if self.deferred_error.is_none() {
                self.deferred_error = Some(error);
            }
        }
    }

    fn set_readback_enabled(&mut self, enabled: bool) {
        self.readback_enabled = enabled;
        if !enabled {
            if self.readback_buffer.is_some() {
                self.idle();
                self.readback_buffer = None;
                self.refresh_memory_stat();
            }
            self.mirror = Vec::new();
            self.mirror_valid = false;
        }
    }

    fn supports_scene(&self, commands: &[DrawCommand]) -> bool {
        self.unsupported_op(commands).is_none()
    }

    fn unsupported_op(&self, commands: &[DrawCommand]) -> Option<&'static str> {
        if !self.atlas_available
            && commands
                .iter()
                .any(|command| matches!(command, DrawCommand::DrawText { .. }))
        {
            return Some("DrawText");
        }
        scene_unsupported_op_budget(
            commands,
            self.density,
            self.logical,
            self.physical,
            self.budget.pool_bytes,
            self.budget.pool_entries,
        )
    }

    fn resize_with_density(&mut self, width: usize, height: usize, density: f32) -> io::Result<()> {
        let physical = (
            crate::engine::surface::physical_dimension(width, density).unwrap_or(width),
            crate::engine::surface::physical_dimension(height, density).unwrap_or(height),
        );
        // Same-geometry resize is a no-op (mirrors the CPU
        // surface contract): recreating the target here would
        // reset the mirror to the background while the Frame
        // correctly reuses the previous frame without
        // re-executing, publishing a blank frame. This is the
        // Android HOME → HOT-resume defect (M06.1): lifecycle
        // callbacks replay same-size resizes after resume.
        if self.physical == physical
            && self.density == density
            && (self.color_image.is_some() || self.swapchain.is_some())
        {
            self.logical = (width, height);
            return Ok(());
        }
        self.idle();
        self.logical = (width, height);
        self.density = density;
        self.create_target(physical, self.swapchain.is_none())
            .map_err(io::Error::from)?;
        self.target_generation += 1;
        if self.swapchain.is_some() {
            self.swapchain_dirty = true;
        }
        Ok(())
    }

    fn resize_physical_with_density(
        &mut self,
        physical_width: usize,
        physical_height: usize,
        density: f32,
    ) -> io::Result<()> {
        // Same-geometry no-op, as in `resize_with_density` above.
        if self.physical == (physical_width, physical_height)
            && self.density == density
            && (self.color_image.is_some() || self.swapchain.is_some())
        {
            return Ok(());
        }
        self.idle();
        self.density = density;
        self.logical = (
            crate::engine::surface::logical_dimension(physical_width, density)
                .unwrap_or(physical_width),
            crate::engine::surface::logical_dimension(physical_height, density)
                .unwrap_or(physical_height),
        );
        self.create_target((physical_width, physical_height), self.swapchain.is_none())
            .map_err(io::Error::from)?;
        self.target_generation += 1;
        if self.swapchain.is_some() {
            self.swapchain_dirty = true;
        }
        Ok(())
    }

    fn dimensions(&self) -> (usize, usize) {
        self.logical
    }

    fn pixel_dimensions(&self) -> (usize, usize) {
        self.physical
    }

    fn density(&self) -> f32 {
        self.density
    }

    fn background_color(&self) -> Color {
        self.background
    }

    fn pixels(&self) -> Option<&[Color]> {
        if !self.mirror_valid {
            None
        } else {
            Some(&self.mirror)
        }
    }

    fn write_ppm(&self, output: &mut dyn Write) -> io::Result<()> {
        if !self.mirror_valid {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "GPU mirror is stale; call readback() first",
            ));
        }
        let (width, height) = self.physical;
        write!(output, "P6\n{width} {height}\n255\n")?;
        for color in &self.mirror {
            output.write_all(&[color.0, color.1, color.2])?;
        }
        output.flush()
    }

    fn write_terminal(&self, output: &mut dyn Write) -> io::Result<()> {
        if !self.mirror_valid {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "GPU mirror is stale; call readback() first",
            ));
        }
        let mut surface = Surface::new(
            self.physical.0.max(1),
            self.physical.1.max(1),
            self.background,
        )?;
        surface.pixels_mut().copy_from_slice(&self.mirror);
        surface.write_terminal(output)
    }
}

impl GpuBackend {
    /// Detaches the native surface (05E.1 lifecycle):
    /// idles the device, destroys text framebuffers bound
    /// to swapchain views, then drops swapchain, present
    /// passes and present scratch. Safe to call when
    /// nothing is attached. Offscreen colors are recreated on the
    /// next offscreen frame if native presentation was active.
    fn detach_native(&mut self) {
        if self.swapchain.is_none() {
            return;
        }
        self.idle();
        self.free_all_text_fb_sets();
        self.destroy_present_text_fbs();
        self.destroy_persistent();
        self.swapchain = None;
        self.native_frame_available = false;
        self.passes_present = None;
        self.scratch_present = None;
        self.scratch_present_layout = VK_IMAGE_LAYOUT_UNDEFINED;
        self.pending_present = None;
        self.swapchain_dirty = false;
        self.refresh_memory_stat();
    }

    /// Attach the native surface, keeping the offscreen path if
    /// swapchain creation fails.
    fn attach_native(&mut self, surface: &crate::NativeSurface) -> bool {
        if let Some((_, offset_x, offset_y)) = surface.android_parts() {
            self.present_offset = (offset_x, offset_y);
        }
        if self.swapchain.is_some() {
            return true;
        }
        if !self.ctx.surface_supported || !self.ctx.swapchain_supported {
            return false;
        }
        let query = match self::vulkan::wsi::query_surface(&self.ctx, surface) {
            Ok(query) => query,
            Err(_) => {
                return false;
            }
        };
        // Trust the surface capabilities: some drivers report
        // a fixed currentExtent before the window is viewable
        // (RADV/Xlib reported 954x1072 for a 320x200 window in
        // probes — verified against a C reference). Resize
        // our targets to the clamped extent; the host's
        // Resize dispatch later re-drives the physical size
        // to the real window size. A placed content rect
        // (Android system bars) is smaller than the window by
        // design and keeps its own size, exactly as on
        // swapchain recreation: adopting the window extent
        // here drew the first frames under the status bar.
        let desired = (self.physical.0 as u32, self.physical.1 as u32);
        let extent = self::vulkan::swapchain::clamp_extent(
            desired,
            (
                query.caps.current_extent.width,
                query.caps.current_extent.height,
            ),
            (
                query.caps.min_image_extent.width,
                query.caps.min_image_extent.height,
            ),
            (
                query.caps.max_image_extent.width,
                query.caps.max_image_extent.height,
            ),
        );
        if extent != desired
            && self.present_offset == (0, 0)
            && self
                .create_target((extent.0 as usize, extent.1 as usize), false)
                .is_err()
        {
            if let Some(destroy) = self.ctx.lib.destroy_surface {
                unsafe {
                    destroy(self.ctx.instance, query.surface, std::ptr::null());
                }
            }
            return false;
        }
        let desired = (self.physical.0 as u32, self.physical.1 as u32);
        let format = query.format;
        let passes_present = match self::vulkan::pipeline::GpuRenderPasses::create(
            &self.ctx,
            format,
            VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
        ) {
            Ok(passes) => passes,
            Err(_) => {
                if let Some(destroy) = self.ctx.lib.destroy_surface {
                    unsafe {
                        destroy(self.ctx.instance, query.surface, std::ptr::null());
                    }
                }
                return false;
            }
        };
        let present_pipeline = if format != VK_FORMAT_R8G8B8A8_UNORM {
            match GpuPipeline::create(&self.ctx, passes_present.clear, 0, StencilMode::Disabled) {
                Ok(pipe) => Some(pipe),
                Err(_) => {
                    if let Some(destroy) = self.ctx.lib.destroy_surface {
                        unsafe {
                            destroy(self.ctx.instance, query.surface, std::ptr::null());
                        }
                    }
                    return false;
                }
            }
        } else {
            None
        };
        let render_pass = passes_present.clear;
        // Pool render passes (swapchain format, TransferSrc
        // final layout for offscreen pool images) plus a
        // clean slate for pooled targets/effect sets.
        // Pool passes share the present passes' final
        // layout so one pipeline set is description-
        // compatible with both (06C validation fix:
        // VUID-02684 mixed TRANSFER-final pool passes
        // with PRESENT-final pipelines inside layers).
        let passes_pool_present = match self::vulkan::pipeline::GpuRenderPasses::create(
            &self.ctx,
            format,
            VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
        ) {
            Ok(passes) => passes,
            Err(_) => {
                if let Some(destroy) = self.ctx.lib.destroy_surface {
                    unsafe {
                        destroy(self.ctx.instance, query.surface, std::ptr::null());
                    }
                }
                return false;
            }
        };
        self.idle();
        self.target_pool.clear_all();
        self.retained_layers.clear();
        self.flush_lazy_blend_sets();
        self.passes_pool_present = Some(passes_pool_present);
        let depth_view = self
            .depth_image
            .as_ref()
            .map(|depth| depth.view)
            .unwrap_or(VK_NULL_HANDLE);
        let surface_handle = query.surface;
        let swapchain = match self::vulkan::swapchain::Swapchain::create(
            &self.ctx,
            query,
            &passes_present,
            depth_view,
            None,
            desired,
        ) {
            Ok(sc) => sc,
            Err(_) => {
                // `create` failed before taking ownership of the
                // surface: destroy it here (as every other failure
                // branch above) so a failed attach leaks nothing.
                if let Some(destroy) = self.ctx.lib.destroy_surface {
                    unsafe {
                        destroy(self.ctx.instance, surface_handle, std::ptr::null());
                    }
                }
                return false;
            }
        };
        let mut slots = Vec::new();
        for _ in 0..2 {
            match make_frame_slot(&self.ctx) {
                Ok(slot) => slots.push(slot),
                Err(_) => return false,
            }
        }
        let _ = render_pass;
        self.present_pipeline = present_pipeline;
        self.passes_present = Some(passes_present);
        self.swapchain = Some(swapchain);
        self.rebuild_persistent();
        self.release_offscreen_colors();
        self.mirror = Vec::new();
        self.mirror_valid = false;
        self.frame_slots = slots;
        self.frame_index = 0;
        self.swapchain_dirty = false;
        self.native_frame_available = false;
        true
    }

    /// Presents the pending acquired image (finish_frame in
    /// native mode) and advances the frame slot rotation.
    fn present_pending(&mut self) {
        let Some((slot_idx, image_idx)) = self.pending_present.take() else {
            return;
        };
        // SAFETY: semaphore/slot/image from this frame's
        // execute_present; device alive until backend drop.
        unsafe {
            let started = Instant::now();
            let (swapchain_handle, render_sem) = {
                let sc = self.swapchain.as_ref().expect("present path");
                (sc.swapchain, sc.render_semaphores[image_idx])
            };
            let present_info = VkPresentInfoKHR {
                s_type: VK_STRUCTURE_TYPE_PRESENT_INFO_KHR,
                p_next: std::ptr::null(),
                wait_semaphore_count: 1,
                p_wait_semaphores: &render_sem,
                swapchain_count: 1,
                p_swapchains: &swapchain_handle,
                p_image_indices: &(image_idx as u32),
                p_results: std::ptr::null_mut(),
            };
            let present = match self
                .ctx
                .lib
                .dev(&self.ctx.lib.queue_present, "vkQueuePresentKHR")
            {
                Ok(f) => f,
                Err(error) => {
                    self.stats.note_error(&error);
                    if self.deferred_error.is_none() {
                        self.deferred_error = Some(error);
                    }
                    return;
                }
            };
            let result = present(self.ctx.queue, &present_info);
            self.native_frame_available =
                result == VK_SUCCESS || result == VK_SUBOPTIMAL_KHR_RESULT;
            self.stats.present_duration = started.elapsed();
            match result {
                VK_SUCCESS => {}
                VK_SUBOPTIMAL_KHR_RESULT | VK_ERROR_OUT_OF_DATE_KHR_RESULT => {
                    self.swapchain_dirty = true;
                }
                other => {
                    self.stats
                        .note_error(&GpuError::Vk(other, "vkQueuePresentKHR"));
                    self.swapchain_dirty = true;
                    // Failure-class present errors (device
                    // lost, OOM, surface lost) defer to the
                    // next execute() so Auto can fall back
                    // (REN-03); OUT_OF_DATE/SUBOPTIMAL stay
                    // handled by swapchain recreation above.
                    let error = GpuError::Vk(other, "vkQueuePresentKHR");
                    if gpu_error_fallback_eligible(&error) && self.deferred_error.is_none() {
                        self.deferred_error = Some(error);
                    }
                }
            }
            self.last_present_slot = slot_idx;
            self.frame_index = (slot_idx + 1) % self.frame_slots.len().max(1);
            self.mirror_valid = false;
            if !self.mirror.is_empty() {
                self.mirror = Vec::new();
                self.readback_buffer = None;
                self.refresh_memory_stat();
            }
        }
    }

    fn init_image_resources(&mut self) -> GpuResult<()> {
        self.sampler = create_sampler(&self.ctx)?;
        self.descriptor_pool = create_descriptor_pool(&self.ctx)?;
        // Atlas availability: R8_UNORM sampled support +
        // a sane page size for this device.
        let sampled = {
            let get_props = self.ctx.lib.dev(
                &self.ctx.lib.get_physical_device_format_properties,
                "vkGetPhysicalDeviceFormatProperties",
            )?;
            let mut props = VkFormatProperties::default();
            // SAFETY: props is a valid out-struct.
            unsafe {
                get_props(self.ctx.physical, VK_FORMAT_R8_UNORM, &mut props);
            }
            props.optimal_tiling_features & VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT != 0
        };
        let page_dim = page_dim_for_device(self.ctx.info.max_image_dimension_2d);
        self.atlas_available = sampled && page_dim >= 256;
        if self.atlas_available {
            self.atlas = self::glyph_atlas::GlyphAtlas::with_pages(
                page_dim,
                self.budget.atlas_pages,
                self.budget.color_atlas_pages(),
            );
        }
        Ok(())
    }

    /// Prepare only the pipeline families used by this display list.
    /// Effect and stencil families are deliberately conservative because
    /// nested layers can use several variants of each family.
    fn ensure_scene_pipelines(&mut self, commands: &[DrawCommand]) -> GpuResult<()> {
        let mut image = false;
        let mut text = false;
        let mut vector = false;
        let mut stencil = false;
        let mut effects = false;
        for command in commands {
            match command {
                DrawCommand::DrawImage { .. } | DrawCommand::DrawSpatial { .. } => image = true,
                DrawCommand::DrawText { .. } => text = true,
                DrawCommand::DrawPath { paint, .. } => {
                    vector = true;
                    effects |= paint.blend_mode != crate::core::BlendMode::SourceOver;
                }
                DrawCommand::PushTransformedClip { .. } => stencil = true,
                DrawCommand::DrawShadow { .. }
                | DrawCommand::BeginLayer { .. }
                | DrawCommand::DrawBackdropBlur { .. }
                | DrawCommand::PushOpacityMask(_) => effects = true,
                _ => {}
            }
        }
        let (format, clear, text_pass, pool_clear) = if let Some(sc) = &self.swapchain {
            let passes = self.passes_present.as_ref().expect("present passes");
            let pool = self.passes_pool_present.as_ref().expect("pool passes");
            (sc.format, passes.clear, passes.text, pool.clear)
        } else {
            (
                VK_FORMAT_R8G8B8A8_UNORM,
                self.passes_off.clear,
                self.passes_off.text,
                self.passes_off.clear,
            )
        };
        if image {
            self.ensure_image_pipeline_for_format(format, clear)?;
        }
        if text {
            self.ensure_text_pipeline_for_format(format, text_pass)?;
        }
        if vector {
            self.ensure_vector_pipeline_for_format(format, clear)?;
        }
        if stencil {
            self.ensure_stencil_pipelines_for_format(format, clear, text_pass)?;
        }
        if effects {
            self.ensure_effect_main_pipelines(format, clear, text_pass)?;
            self.ensure_pool_pipelines(format, pool_clear)?;
        }
        if self.swapchain.is_some() && (text || effects) {
            self.ensure_present_scratch(text_pass)?;
        }
        Ok(())
    }

    /// Allocate the destination snapshot only for text or effects that
    /// sample it. The caller has waited for the native frame slots.
    fn ensure_present_scratch(&mut self, text_pass: VkRenderPass) -> GpuResult<()> {
        if let Some(target) = self.persistent.as_mut() {
            if target.text_scratch.is_some() {
                return Ok(());
            }
            let (width, height) = target.extent;
            let scratch = GpuImage::create_color_scratch(&self.ctx, width, height, target.format)?;
            let fb = create_framebuffer(
                &self.ctx,
                text_pass,
                &[scratch.view, target.depth.view, target.color.view],
                width,
                height,
            )?;
            target.text_scratch = Some(scratch);
            target.text_scratch_layout = VK_IMAGE_LAYOUT_UNDEFINED;
            target.fb_text = fb;
            self.refresh_memory_stat();
        } else if self.scratch_present.is_none() {
            self.rebuild_present_text()?;
        }
        Ok(())
    }

    fn main_scratch_view(&self) -> VkImageView {
        if let Some(target) = &self.persistent {
            target
                .text_scratch
                .as_ref()
                .map_or(VK_NULL_HANDLE, |image| image.view)
        } else if self.swapchain.is_some() {
            self.scratch_present
                .as_ref()
                .map_or(VK_NULL_HANDLE, |image| image.view)
        } else {
            self.scratch_off
                .as_ref()
                .map_or(VK_NULL_HANDLE, |image| image.view)
        }
    }

    /// (Re)creates the vector pipeline for a render-pass
    /// format (offscreen vs swapchain), idling first when
    /// replacing a live pipeline.
    fn ensure_vector_pipeline_for_format(
        &mut self,
        format: u32,
        render_pass_clear: VkRenderPass,
    ) -> GpuResult<()> {
        if self.vector_pipeline.is_some() && self.vector_pipeline_format == format {
            return Ok(());
        }
        if self.vector_pipeline.is_some() {
            self.idle();
            // Mask descriptor sets reference the old
            // pipeline's set layout: free and drop them.
            let sets = self.mask_cache.drain_sets();
            if !sets.is_empty()
                && let Some(free_sets) = self.ctx.lib.free_descriptor_sets
            {
                // SAFETY: sets allocated from this pool;
                // device idled above.
                unsafe {
                    free_sets(
                        self.ctx.device,
                        self.descriptor_pool,
                        sets.len() as u32,
                        sets.as_ptr(),
                    );
                }
            }
            self.refresh_memory_stat();
        }
        let pipe =
            GpuImagePipeline::create_vector(&self.ctx, render_pass_clear, StencilMode::Disabled)?;
        self.vector_pipeline = Some(pipe);
        self.vector_pipeline_format = format;
        Ok(())
    }

    /// Frees non-null descriptor sets from this pool.
    fn free_sets_filtered(&mut self, sets: &[VkDescriptorSet]) {
        let live: Vec<VkDescriptorSet> =
            sets.iter().copied().filter(|set| !set.is_null()).collect();
        if live.is_empty() {
            return;
        }
        if let Some(free_sets) = self.ctx.lib.free_descriptor_sets {
            // SAFETY: sets allocated from this pool; callers
            // idle the device before replacing layouts.
            unsafe {
                free_sets(
                    self.ctx.device,
                    self.descriptor_pool,
                    live.len() as u32,
                    live.as_ptr(),
                );
            }
        }
    }

    /// Frees lazy blend/vector-blend descriptor sets (their
    /// pipeline layouts are being replaced). Caller idles first.
    fn flush_lazy_blend_sets(&mut self) {
        let mut all: Vec<VkDescriptorSet> = Vec::new();
        for set in self.blend_sets.values() {
            all.push(*set);
        }
        for set in self.vector_blend_sets.values() {
            all.push(*set);
        }
        self.blend_sets.clear();
        self.vector_blend_sets.clear();
        self.free_sets_filtered(&all);
    }

    /// (Re)creates main-format effect pipelines for a new
    /// render-pass format (attach), idling first when any
    /// live pipeline is replaced.
    fn ensure_effect_main_pipelines(
        &mut self,
        format: u32,
        rp_clear: VkRenderPass,
        rp_text: VkRenderPass,
    ) -> GpuResult<()> {
        let needs = self.effect_main_format != format
            || self.composite_pipeline.is_none()
            || self.composite_stencil_pipeline.is_none()
            || self.blend_pipeline.is_none()
            || self.blend_stencil_pipeline.is_none()
            || self.shadow_analytic_pipeline.is_none()
            || self.shadow_analytic_stencil_pipeline.is_none()
            || self.vector_blend_pipeline.is_none()
            || self.vector_blend_stencil_pipeline.is_none();
        if !needs {
            return Ok(());
        }
        self.idle();
        self.flush_lazy_blend_sets();
        // Flush deferred effect sets (old layouts).
        let mut pending: Vec<VkDescriptorSet> = Vec::new();
        for (_, sets) in self.pending_set_frees.drain(..) {
            pending.extend(sets);
        }
        self.free_sets_filtered(&pending);
        self.composite_pipeline = Some(GpuImagePipeline::create_composite(
            &self.ctx,
            rp_clear,
            StencilMode::Disabled,
        )?);
        self.composite_stencil_pipeline = Some(GpuImagePipeline::create_composite(
            &self.ctx,
            rp_clear,
            StencilMode::TestAtLeastDepth,
        )?);
        self.blend_pipeline = Some(GpuImagePipeline::create_blend(
            &self.ctx,
            rp_text,
            StencilMode::Disabled,
        )?);
        self.blend_stencil_pipeline = Some(GpuImagePipeline::create_blend(
            &self.ctx,
            rp_text,
            StencilMode::TestAtLeastDepth,
        )?);
        self.shadow_analytic_pipeline = Some(GpuImagePipeline::create_shadow_analytic(
            &self.ctx,
            rp_clear,
            StencilMode::Disabled,
        )?);
        self.shadow_analytic_stencil_pipeline = Some(GpuImagePipeline::create_shadow_analytic(
            &self.ctx,
            rp_clear,
            StencilMode::TestAtLeastDepth,
        )?);
        self.vector_blend_pipeline = Some(GpuImagePipeline::create_vector_blend(
            &self.ctx,
            rp_text,
            StencilMode::Disabled,
        )?);
        self.vector_blend_stencil_pipeline = Some(GpuImagePipeline::create_vector_blend(
            &self.ctx,
            rp_text,
            StencilMode::TestAtLeastDepth,
        )?);
        self.effect_main_format = format;
        Ok(())
    }

    /// (Re)creates pool-format effect pipelines for the
    /// pool render passes (attach), idling when replacing.
    fn ensure_pool_pipelines(&mut self, format: u32, rp_pool_clear: VkRenderPass) -> GpuResult<()> {
        let needs = self.effect_pool_format != format
            || self.blur_pipeline.is_none()
            || self.mask_grad_pipeline.is_none()
            || self.mask_raster_pipeline.is_none()
            || self.tint_pipeline.is_none()
            || self.tint_stencil_pipeline.is_none()
            || self.shadow_extract_pipeline.is_none();
        if !needs {
            return Ok(());
        }
        self.idle();
        self.blur_pipeline = Some(GpuImagePipeline::create_blur(&self.ctx, rp_pool_clear)?);
        self.mask_grad_pipeline = Some(GpuImagePipeline::create_mask_grad(
            &self.ctx,
            rp_pool_clear,
        )?);
        self.mask_raster_pipeline = Some(GpuImagePipeline::create_mask_raster(
            &self.ctx,
            rp_pool_clear,
        )?);
        self.tint_pipeline = Some(GpuImagePipeline::create_tint(
            &self.ctx,
            rp_pool_clear,
            StencilMode::Disabled,
        )?);
        self.tint_stencil_pipeline = Some(GpuImagePipeline::create_tint(
            &self.ctx,
            rp_pool_clear,
            StencilMode::TestAtLeastDepth,
        )?);
        self.shadow_extract_pipeline = Some(GpuImagePipeline::create_shadow_extract(
            &self.ctx,
            rp_pool_clear,
        )?);
        self.effect_pool_format = format;
        Ok(())
    }

    /// (Re)creates every stencil-variant pipeline for a
    /// render-pass format (rect/image/vector/text test
    /// variants plus the clip increment/decrement writers),
    /// flushing descriptor sets bound to replaced layouts.
    fn ensure_stencil_pipelines_for_format(
        &mut self,
        format: u32,
        rp_clear: VkRenderPass,
        rp_text: VkRenderPass,
    ) -> GpuResult<()> {
        let needs = self.rect_stencil_format != format
            || self.image_stencil_format != format
            || self.vector_stencil_format != format
            || self.clip_pipeline_format != format
            || (self.atlas_available && self.text_stencil_format != format)
            || self.rect_stencil_pipeline.is_none()
            || self.image_stencil_pipeline.is_none()
            || self.vector_stencil_pipeline.is_none()
            || self.clip_inc_pipeline.is_none()
            || self.clip_dec_pipeline.is_none()
            || (self.atlas_available && self.text_stencil_pipeline.is_none());
        if !needs {
            return Ok(());
        }
        self.idle();
        self.free_all_text_fb_sets();
        let mask_sets = self.mask_cache.drain_sets();
        self.free_sets_filtered(&mask_sets);
        let tex_sets = self.texture_cache.drain_sets();
        self.free_sets_filtered(&tex_sets);
        self.rect_stencil_pipeline = Some(GpuPipeline::create(
            &self.ctx,
            rp_clear,
            0,
            StencilMode::TestAtLeastDepth,
        )?);
        self.rect_stencil_format = format;
        self.image_stencil_pipeline = Some(GpuImagePipeline::create(
            &self.ctx,
            rp_clear,
            StencilMode::TestAtLeastDepth,
        )?);
        self.image_stencil_format = format;
        self.vector_stencil_pipeline = Some(GpuImagePipeline::create_vector(
            &self.ctx,
            rp_clear,
            StencilMode::TestAtLeastDepth,
        )?);
        self.vector_stencil_format = format;
        self.clip_inc_pipeline = Some(GpuImagePipeline::create_clip(
            &self.ctx,
            rp_clear,
            StencilMode::ClipIncrement,
        )?);
        self.clip_dec_pipeline = Some(GpuImagePipeline::create_clip(
            &self.ctx,
            rp_clear,
            StencilMode::ClipDecrement,
        )?);
        self.clip_pipeline_format = format;
        if self.atlas_available {
            self.text_stencil_pipeline = Some(GpuImagePipeline::create_text(
                &self.ctx,
                rp_text,
                StencilMode::TestAtLeastDepth,
            )?);
            self.text_stencil_format = format;
        }
        self.refresh_memory_stat();
        Ok(())
    }

    /// (Re)creates the text pipeline for a render-pass
    /// format (offscreen vs swapchain), idling first when
    /// replacing a live pipeline.
    fn ensure_text_pipeline_for_format(
        &mut self,
        format: u32,
        render_pass_text: VkRenderPass,
    ) -> GpuResult<()> {
        if !self.atlas_available {
            return Ok(());
        }
        if self.text_pipeline.is_some() && self.text_pipeline_format == format {
            return Ok(());
        }
        if self.text_pipeline.is_some() {
            self.idle();
            self.free_all_text_fb_sets();
        }
        let pipe =
            GpuImagePipeline::create_text(&self.ctx, render_pass_text, StencilMode::Disabled)?;
        self.text_pipeline = Some(pipe);
        self.text_pipeline_format = format;
        Ok(())
    }

    /// (Re)creates the image pipeline for a render-pass
    /// format (offscreen 37 vs swapchain format). Idles
    /// first when replacing a live pipeline.
    fn ensure_image_pipeline_for_format(
        &mut self,
        format: u32,
        render_pass: VkRenderPass,
    ) -> GpuResult<()> {
        if self.image_pipeline.is_some() && self.image_pipeline_format == format {
            return Ok(());
        }
        if self.image_pipeline.is_some() {
            self.idle();
            // Texture sets reference the replaced layout.
            let sets = self.texture_cache.drain_sets();
            self.free_sets_filtered(&sets);
            self.refresh_memory_stat();
        }
        let pipe = GpuImagePipeline::create(&self.ctx, render_pass, StencilMode::Disabled)?;
        self.image_pipeline = Some(pipe);
        self.image_pipeline_format = format;
        Ok(())
    }

    fn ensure_image_capacity(&mut self, verts_bytes: usize, indices_bytes: usize) -> GpuResult<()> {
        let cur_v = self
            .image_vertex_buffer
            .as_ref()
            .map_or(0, |b| b.size as usize);
        if cur_v < verts_bytes {
            self.image_vertex_buffer = None;
            self.image_vertex_buffer = Some(GpuBuffer::create(
                &self.ctx,
                verts_bytes.max(48) as VkDeviceSize,
                VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            )?);
        }
        let cur_i = self
            .image_index_buffer
            .as_ref()
            .map_or(0, |b| b.size as usize);
        if cur_i < indices_bytes {
            self.image_index_buffer = None;
            self.image_index_buffer = Some(GpuBuffer::create(
                &self.ctx,
                indices_bytes.max(24) as VkDeviceSize,
                VK_BUFFER_USAGE_INDEX_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            )?);
        }
        self.refresh_memory_stat();
        Ok(())
    }

    fn process_retired_textures(&mut self) {
        let ready = self.texture_cache.take_ready(self.frame_no);
        if ready.is_empty() {
            return;
        }
        if let Some(free_sets) = self.ctx.lib.free_descriptor_sets {
            for texture in &ready {
                // SAFETY: sets allocated from this pool; the
                // textures' last use is >= 3 frames old and
                // both frame slots have been waited since.
                unsafe {
                    free_sets(self.ctx.device, self.descriptor_pool, 1, &texture.set);
                    if !texture.set_stencil.is_null() {
                        free_sets(
                            self.ctx.device,
                            self.descriptor_pool,
                            1,
                            &texture.set_stencil,
                        );
                    }
                }
            }
        }
        // Textures drop here (images/views destroyed).
    }

    fn prepare_textures(&mut self, commands: &[DrawCommand]) -> GpuResult<()> {
        // Collect misses first (deduplicated by identity):
        // the batch transfers in one staging submit below
        // instead of one create+submit+fence per texture
        // (KPA-07B). Cache residency policy is unchanged:
        // the batch is admitted against the caps as a unit
        // (`retire_for_batch`) and retired textures keep
        // their frame+3 deferred destruction.
        let mut pending: Vec<(TextureKey, crate::widgets::RgbImage)> = Vec::new();
        let mut seen: std::collections::HashSet<TextureKey> = std::collections::HashSet::new();
        for (idx, command) in commands.iter().enumerate() {
            if !self.partial_keeps(idx) {
                continue;
            }
            if let DrawCommand::DrawImage { image, .. } = command {
                let key = texture_key(image);
                if self.texture_cache.peek(&key) {
                    self.texture_cache.get_mut(&key, self.frame_no);
                } else if seen.insert(key) {
                    pending.push((key, image.clone()));
                }
            }
        }
        if pending.is_empty() {
            return Ok(());
        }
        let total_bytes: usize = pending
            .iter()
            .map(|(_, image)| image.width * image.height * 4)
            .sum();
        self.texture_cache
            .retire_for_batch(pending.len(), total_bytes, self.frame_no);
        self.process_retired_textures();
        self.spatial_process_retired();

        // Expand RGB -> RGBA into the reusable scratch and
        // create every target before the single transfer.
        struct Job {
            key: TextureKey,
            image: GpuImage,
            source: crate::widgets::RgbImage,
            offset: u64,
            width: u32,
            height: u32,
            bytes: usize,
        }
        self.staging_scratch.clear();
        let mut jobs: Vec<Job> = Vec::with_capacity(pending.len());
        for &(key, ref image) in &pending {
            let (width, height) = (image.width as u32, image.height as u32);
            let bytes = image.width * image.height * 4;
            let offset = self.staging_scratch.len() as u64;
            for px in image.pixels.as_chunks::<3>().0 {
                self.staging_scratch
                    .extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            let gpu_image = GpuImage::create_texture(&self.ctx, width, height)?;
            jobs.push(Job {
                key,
                image: gpu_image,
                source: image.clone(),
                offset,
                width,
                height,
                bytes,
            });
        }
        let staging_buffer = self.refill_staging()?;

        // One transfer submit for the whole batch on the
        // offscreen command resources (idle here: prepare
        // runs after the previous frame's fence wait, and
        // the wait below completes before any refill).
        unsafe {
            self.commands.wait_previous(&self.ctx)?;
            self.commands.begin(&self.ctx)?;
            let cmd = self.commands.buffer;
            let lib = &self.ctx.lib;
            let barrier_fn = lib.dev(&lib.cmd_pipeline_barrier, "vkCmdPipelineBarrier")?;
            for job in &jobs {
                let range = VkImageSubresourceRange {
                    aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                };
                let barrier_to_dst = VkImageMemoryBarrier {
                    s_type: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
                    p_next: std::ptr::null(),
                    src_access_mask: 0,
                    dst_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
                    old_layout: VK_IMAGE_LAYOUT_UNDEFINED,
                    new_layout: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                    image: job.image.image,
                    subresource_range: range,
                };
                barrier_fn(
                    cmd,
                    VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    0,
                    0,
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                    1,
                    &barrier_to_dst,
                );
                let copy = VkBufferImageCopy {
                    buffer_offset: job.offset,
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
                        width: job.width,
                        height: job.height,
                        depth: 1,
                    },
                };
                lib.dev(&lib.cmd_copy_buffer_to_image, "vkCmdCopyBufferToImage")?(
                    cmd,
                    staging_buffer,
                    job.image.image,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    1,
                    &copy,
                );
                let barrier_to_read = VkImageMemoryBarrier {
                    src_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
                    dst_access_mask: VK_ACCESS_SHADER_READ_BIT,
                    old_layout: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    new_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                    ..barrier_to_dst
                };
                barrier_fn(
                    cmd,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                    0,
                    0,
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                    1,
                    &barrier_to_read,
                );
            }
            self.commands.submit(&self.ctx)?;
            self.commands.wait_previous(&self.ctx)?;
        }

        // Descriptor sets for every uploaded texture (plain
        // + stencil pipeline layouts), then cache insertion.
        for job in jobs {
            let set = {
                let layout = self
                    .image_pipeline
                    .as_ref()
                    .expect("created in new")
                    .set_layout;
                self.alloc_sampler_set(layout, job.image.view)?
            };
            let set_stencil = match self.image_stencil_pipeline.as_ref() {
                Some(pipe) => {
                    let layout = pipe.set_layout;
                    self.alloc_sampler_set(layout, job.image.view)?
                }
                None => VK_NULL_HANDLE,
            };
            self.texture_cache.insert(
                job.key,
                GpuTexture {
                    image: job.image,
                    _source: job.source,
                    set,
                    set_stencil,
                    bytes: job.bytes,
                    last_used: self.frame_no,
                },
            );
        }
        self.refresh_memory_stat();
        Ok(())
    }

    /// Allocates a combined-image-sampler descriptor set
    /// for one image view under the given set layout.
    fn alloc_sampler_set(
        &mut self,
        set_layout: VkDescriptorSetLayout,
        image_view: VkImageView,
    ) -> GpuResult<VkDescriptorSet> {
        let alloc_info = VkDescriptorSetAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
            p_next: std::ptr::null(),
            descriptor_pool: self.descriptor_pool,
            descriptor_set_count: 1,
            p_set_layouts: &set_layout,
        };
        let mut set: VkDescriptorSet = VK_NULL_HANDLE;
        let allocate = self.ctx.lib.dev(
            &self.ctx.lib.allocate_descriptor_sets,
            "vkAllocateDescriptorSets",
        )?;
        // SAFETY: pool/layout from this backend.
        unsafe {
            if let Err(error) = check(
                allocate(self.ctx.device, &alloc_info, &mut set),
                "vkAllocateDescriptorSets",
            ) {
                // Pool exhausted by deferred retirements:
                // idle (all frames done) and free retired
                // sets immediately, then retry once.
                self.idle();
                self.process_retired_forced();
                check(
                    allocate(self.ctx.device, &alloc_info, &mut set),
                    "vkAllocateDescriptorSets(retry)",
                )
                .map_err(|_| error)?;
            }
        }
        let image_info = VkDescriptorImageInfo {
            sampler: self.sampler,
            image_view,
            image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let write = VkWriteDescriptorSet {
            s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
            p_next: std::ptr::null(),
            dst_set: set,
            dst_binding: 0,
            dst_array_element: 0,
            descriptor_count: 1,
            descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
            p_image_info: &image_info,
            p_buffer_info: std::ptr::null(),
            p_texel_buffer_view: std::ptr::null(),
        };
        // SAFETY: set freshly allocated; write is complete.
        unsafe {
            self.ctx.lib.dev(
                &self.ctx.lib.update_descriptor_sets,
                "vkUpdateDescriptorSets",
            )?(self.ctx.device, 1, &write, 0, std::ptr::null());
        }
        Ok(set)
    }

    /// Records one textured quad (cover UVs, rounded SDF clip
    /// in the image shader). Pipeline/descriptor binding is
    /// the caller's job (record_scene DrawImage arm).
    fn draw_image_quad(
        &mut self,
        cmd: VkCommandBuffer,
        quad: &ImageQuad,
        set: VkDescriptorSet,
        layout: VkPipelineLayout,
    ) -> GpuResult<()> {
        // SAFETY: pass begun + image pipeline bound by caller;
        // descriptor set from the texture cache (prepared).
        unsafe {
            let lib = &self.ctx.lib;
            let (rect, transform) = (&quad.rect, quad.transform);
            let logical = Rect::new(
                rect.x as f32,
                rect.y as f32,
                rect.width as f32,
                rect.height as f32,
            );
            let (uv_min, uv_size) = quad.uv;
            let base_vert = (self.image_vertices.len() / 12) as u32;
            let first_index = self.image_indices.len() as u32;
            let (x, y) = (logical.x, logical.y);
            let (x1, y1) = (logical.x + logical.width, logical.y + logical.height);
            let density = if self.density > 0.0 {
                self.density
            } else {
                1.0
            };
            let corners = [
                (x, y, 0.0f32, 0.0f32),
                (x1, y, 1.0, 0.0),
                (x1, y1, 1.0, 1.0),
                (x, y1, 0.0, 1.0),
            ];
            for (px, py, cu, cv) in corners {
                // NDC follows the transformed corners; the
                // shader's rounded-corner test keeps the local
                // (pre-transform) coordinates in the attributes.
                let device = transform.map_point(crate::core::Point::new(px, py));
                self.image_vertices.extend_from_slice(&[
                    self.rec_ndc_x(device.x * density),
                    self.rec_ndc_y(device.y * density),
                    px,
                    py,
                    logical.x,
                    logical.y,
                    logical.width,
                    logical.height,
                    rect.radius as f32,
                    uv_min[0] + cu * uv_size[0],
                    uv_min[1] + cv * uv_size[1],
                    quad.opacity,
                ]);
            }
            self.image_indices.extend_from_slice(&[
                base_vert,
                base_vert + 1,
                base_vert + 2,
                base_vert,
                base_vert + 2,
                base_vert + 3,
            ]);
            let scissor = self.effective_scissor();
            lib.dev(&lib.cmd_set_scissor, "vkCmdSetScissor")?(cmd, 0, 1, &scissor);
            let vertex_buffer = self
                .image_vertex_buffer
                .as_ref()
                .expect("capacity ensured")
                .buffer;
            lib.dev(&lib.cmd_bind_vertex_buffers, "vkCmdBindVertexBuffers")?(
                cmd,
                0,
                1,
                &vertex_buffer,
                // Indices are absolute (`base_vert`).
                &0,
            );
            let index_buffer = self
                .image_index_buffer
                .as_ref()
                .expect("capacity ensured")
                .buffer;
            lib.dev(&lib.cmd_bind_index_buffer, "vkCmdBindIndexBuffer")?(
                cmd,
                index_buffer,
                0,
                VK_INDEX_TYPE_UINT32,
            );
            lib.dev(&lib.cmd_bind_descriptor_sets, "vkCmdBindDescriptorSets")?(
                cmd,
                VK_PIPELINE_BIND_POINT_GRAPHICS,
                layout,
                0,
                1,
                &set,
                0,
                std::ptr::null(),
            );
            lib.dev(&lib.cmd_draw_indexed, "vkCmdDrawIndexed")?(cmd, 6, 1, first_index, 0, 0);
            self.stats.draw_calls += 1;
            Ok(())
        }
    }

    /// Prepares text runs for this frame: lays out every
    /// DrawText with the shared FontManager (same metrics,
    /// hinting, subpixel phases and gamma as the CPU
    /// painter), uploads missing glyph masks to the atlas
    /// in one batch, and returns per-command prepared runs
    /// aligned with `commands` (None = no text there).
    fn prepare_glyphs(
        &mut self,
        commands: &[DrawCommand],
        fonts: &mut FontManager,
    ) -> GpuResult<Vec<Option<PreparedRun>>> {
        let mut runs: Vec<Option<PreparedRun>> = (0..commands.len()).map(|_| None).collect();
        if !self.atlas_available {
            return Ok(runs);
        }
        // Raster-config snapshot: any change flushes the atlas
        // (masks may have been rasterized differently).
        let snap = format!("{:?}|{:?}", fonts.raster_config(), fonts.hinting_config());
        if self.atlas_config.as_deref() != Some(snap.as_str()) {
            self.atlas.flush_all(self.frame_no);
            self.atlas_config = Some(snap);
        }

        struct Tentative {
            key: self::glyph_atlas::GlyphKey,
            left: i32,
            top: i32,
            w: u32,
            h: u32,
            color: bool,
        }
        let mut builders: Vec<Option<(Vec<Tentative>, Color, Transform2D)>> =
            (0..commands.len()).map(|_| None).collect();
        let mut pending: Vec<(self::glyph_atlas::GlyphKey, Glyph)> = Vec::new();
        let mut pending_keys: std::collections::HashSet<self::glyph_atlas::GlyphKey> =
            std::collections::HashSet::new();

        for (idx, command) in commands.iter().enumerate() {
            if !self.partial_keeps(idx) {
                continue;
            }
            let DrawCommand::DrawText {
                x,
                y,
                value,
                color,
                family,
                style,
                wrap,
                align,
                max_width,
                transform,
            } = command
            else {
                continue;
            };
            let mut cfg = LayoutConfig::new()
                .density(self.density)
                .wrap(*wrap)
                .align(*align);
            if *wrap != TextWrap::None
                && let Some(w) = max_width
                && *w > 0.0
            {
                cfg = cfg.max_width(*w);
            }
            let managed = fonts
                .layout(family, value, style, &cfg)
                .map_err(GpuError::Font)?;
            let origin_x = scaled_coord(*x, self.density);
            let origin_y = scaled_coord(*y, self.density);
            let clamp_i32 = |v: i128| v.clamp(i32::MIN as i128, i32::MAX as i128) as i32;
            let mut placed = Vec::new();
            let mut lines = Vec::with_capacity(managed.layout.lines.len());
            for line in &managed.layout.lines {
                lines.push(placed.len());
                for positioned in &line.glyphs {
                    let glyph = fonts
                        .glyph_ref_at(
                            positioned.font_id,
                            positioned.id,
                            managed.layout.font_size,
                            positioned.position.offset,
                        )
                        .map_err(GpuError::Font)?;
                    if glyph.width() == 0 || glyph.height() == 0 {
                        continue;
                    }
                    let key = (
                        positioned.font_id.0,
                        positioned.id.0,
                        managed.layout.font_size.to_bits(),
                        positioned.position.offset.x_index(),
                        positioned.position.offset.y_index(),
                        0,
                    );
                    let left = origin_x
                        + i128::from(positioned.position.x)
                        + i128::from(glyph.metrics().bearing_x);
                    let top = origin_y + i128::from(positioned.position.y)
                        - i128::from(glyph.metrics().bearing_y);
                    placed.push(PlacedGlyph {
                        key,
                        glyph: glyph.into_owned(),
                        x: clamp_i32(left),
                        y: clamp_i32(top),
                    });
                }
            }
            let masks = merge_overlaps(&placed, &lines, *color, |key| {
                // Counts the hit or the miss.
                self.atlas.lookup(key).is_some() || !pending_keys.insert(*key)
            });
            let mut quads = Vec::with_capacity(placed.len());
            for (glyph, merged) in placed.into_iter().zip(masks) {
                quads.push(Tentative {
                    key: merged.key,
                    color: merged.color,
                    left: glyph.x,
                    top: glyph.y,
                    w: glyph.glyph.width() as u32,
                    h: glyph.glyph.height() as u32,
                });
                if let Some(image) = merged.image {
                    pending.push((merged.key, image));
                }
            }
            builders[idx] = Some((quads, *color, *transform));
        }
        if !pending.is_empty() {
            self.upload_glyphs_batch(&pending)?;
        }
        if self.atlas.generation() != self.text_gen_seen {
            self.free_all_text_fb_sets();
            self.text_gen_seen = self.atlas.generation();
        }
        self.process_retired_atlas();
        let dim = self.atlas.page_dim() as f32;
        let gamma_linear = fonts.gamma_mode() == GammaMode::Linear;
        let mut total_quads = 0usize;
        for (idx, builder) in builders.into_iter().enumerate() {
            if let Some((tentative, color, transform)) = builder {
                let mut quads = Vec::new();
                for t in tentative {
                    if let Some(rect) = self.atlas.peek(&t.key) {
                        quads.push(PreparedGlyphQuad {
                            page: rect.page,
                            uv: [
                                rect.x as f32 / dim,
                                rect.y as f32 / dim,
                                (rect.x + rect.w) as f32 / dim,
                                (rect.y + rect.h) as f32 / dim,
                            ],
                            x: t.left,
                            y: t.top,
                            w: t.w,
                            h: t.h,
                            color: t.color,
                        });
                    }
                }
                total_quads += quads.len();
                runs[idx] = Some(PreparedRun {
                    bounds: self.text_bounds(&quads, transform),
                    quads,
                    color,
                    gamma_linear,
                    transform,
                });
            }
        }
        self.ensure_text_capacity(total_quads * 4 * 32 + 32, total_quads * 24 + 24)?;
        Ok(runs)
    }

    /// Physical-space form of a run transform, which applies to
    /// quads that already are in physical pixels.
    fn physical_run_transform(&self, transform: Transform2D) -> Transform2D {
        let density = if self.density > 0.0 && self.density.is_finite() {
            self.density
        } else {
            1.0
        };
        Transform2D::from_scale(density, density)
            .concat(transform)
            .concat(Transform2D::from_scale(1.0 / density, 1.0 / density))
    }

    fn text_bounds(&self, quads: &[PreparedGlyphQuad], transform: Transform2D) -> [f32; 4] {
        let transform = self.physical_run_transform(transform);
        let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for quad in quads {
            let (x, y) = (quad.x as f32, quad.y as f32);
            let (right, bottom) = (x + quad.w as f32, y + quad.h as f32);
            for (x, y) in [(x, y), (right, y), (right, bottom), (x, bottom)] {
                let point = transform.map_point(crate::core::Point::new(x, y));
                bounds[0] = bounds[0].min(point.x);
                bounds[1] = bounds[1].min(point.y);
                bounds[2] = bounds[2].max(point.x);
                bounds[3] = bounds[3].max(point.y);
            }
        }
        bounds
    }

    /// Uploads all newly packed glyph masks in one staging
    /// submit (barriers per touched page around its copies).
    fn upload_glyphs_batch(
        &mut self,
        pending: &[(self::glyph_atlas::GlyphKey, Glyph)],
    ) -> GpuResult<()> {
        // REN-12: a glyph larger than an atlas page must surface
        // as an error (Auto falls back to CPU and renders it;
        // strict GPU fails loudly) — never a silently missing
        // quad. Checked before any packing so a rejected batch
        // leaves the atlas untouched.
        for (_, glyph) in pending {
            if !self::glyph_atlas::GlyphAtlas::glyph_fits_page(
                glyph.width() as u32,
                glyph.height() as u32,
                self.atlas.page_dim(),
            ) {
                self.stats.glyph_errors += 1;
                return Err(GpuError::Unsupported(
                    "glyph larger than atlas page".to_string(),
                ));
            }
        }
        let mut placements: Vec<(usize, self::glyph_atlas::AtlasRect, usize)> = Vec::new();
        let mut touched: Vec<usize> = Vec::new();
        for (idx, (key, glyph)) in pending.iter().enumerate() {
            match self.atlas.pack(
                &self.ctx,
                *key,
                glyph.color().is_some(),
                glyph.width() as u32,
                glyph.height() as u32,
                self.frame_no,
            ) {
                Ok(rect) => {
                    if rect.page == usize::MAX {
                        continue;
                    }
                    if !touched.contains(&rect.page) {
                        touched.push(rect.page);
                    }
                    placements.push((rect.page, rect, idx));
                }
                Err(error) => {
                    // Mid-batch failure (e.g. page creation OOM):
                    // flush so half-packed entries whose uploads
                    // never happened cannot be hit next frame,
                    // then propagate instead of dropping glyphs.
                    self.stats.glyph_errors += 1;
                    self.atlas.flush_all(self.frame_no);
                    return Err(error);
                }
            }
        }
        if placements.is_empty() {
            return Ok(());
        }
        // Concatenate masks in placement order.
        self.staging_scratch.clear();
        let mut offsets: Vec<u64> = Vec::with_capacity(placements.len());
        for &(_, _, idx) in &placements {
            let glyph = &pending[idx].1;
            if glyph.color().is_some() {
                // A copy starts at a whole pixel of the page.
                let aligned = self.staging_scratch.len().next_multiple_of(4);
                self.staging_scratch.resize(aligned, 0);
            }
            offsets.push(self.staging_scratch.len() as u64);
            self.staging_scratch
                .extend_from_slice(glyph.color().unwrap_or(glyph.coverage()));
        }
        let staging_buffer = self.refill_staging()?;
        // SAFETY: own command resources; pages' layouts are
        // tracked by the atlas; copies stay inside regions.
        unsafe {
            self.commands.wait_previous(&self.ctx)?;
            self.commands.begin(&self.ctx)?;
            let cmd = self.commands.buffer;
            let lib = &self.ctx.lib;
            let barrier_fn = lib.dev(&lib.cmd_pipeline_barrier, "vkCmdPipelineBarrier")?;
            for &page_idx in &touched {
                let page = self.atlas.page_image(page_idx).expect("packed page");
                let old_layout = match self.atlas.page_layout(page_idx) {
                    self::glyph_atlas::PageLayout::Undefined => VK_IMAGE_LAYOUT_UNDEFINED,
                    self::glyph_atlas::PageLayout::ShaderReadOnly => {
                        VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL
                    }
                };
                let range = VkImageSubresourceRange {
                    aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                };
                let barrier_to_dst = VkImageMemoryBarrier {
                    s_type: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
                    p_next: std::ptr::null(),
                    src_access_mask: if old_layout == VK_IMAGE_LAYOUT_UNDEFINED {
                        0
                    } else {
                        VK_ACCESS_SHADER_READ_BIT
                    },
                    dst_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
                    old_layout,
                    new_layout: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                    image: page.image,
                    subresource_range: range,
                };
                barrier_fn(
                    cmd,
                    VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    0,
                    0,
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                    1,
                    &barrier_to_dst,
                );
                for (placement_idx, &(placement_page, rect, _)) in placements.iter().enumerate() {
                    if placement_page != page_idx {
                        continue;
                    }
                    let glyph = &pending[placements[placement_idx].2].1;
                    let copy = VkBufferImageCopy {
                        buffer_offset: offsets[placement_idx],
                        buffer_row_length: glyph.width() as u32,
                        buffer_image_height: glyph.height() as u32,
                        image_subresource: VkImageSubresourceLayers {
                            aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                            mip_level: 0,
                            base_array_layer: 0,
                            layer_count: 1,
                        },
                        image_offset: VkOffset3D {
                            x: rect.x as i32,
                            y: rect.y as i32,
                            z: 0,
                        },
                        image_extent: VkExtent3D {
                            width: rect.w,
                            height: rect.h,
                            depth: 1,
                        },
                    };
                    lib.dev(&lib.cmd_copy_buffer_to_image, "vkCmdCopyBufferToImage")?(
                        cmd,
                        staging_buffer,
                        page.image,
                        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                        1,
                        &copy,
                    );
                }
                let barrier_to_read = VkImageMemoryBarrier {
                    src_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
                    dst_access_mask: VK_ACCESS_SHADER_READ_BIT,
                    old_layout: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    new_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                    ..barrier_to_dst
                };
                barrier_fn(
                    cmd,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                    0,
                    0,
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                    1,
                    &barrier_to_read,
                );
            }
            self.commands.submit(&self.ctx)?;
            self.commands.wait_previous(&self.ctx)?;
        }
        for &page_idx in &touched {
            self.atlas.mark_uploaded(page_idx);
        }
        self.atlas.note_upload(self.staging_scratch.len() as u64);
        Ok(())
    }

    fn ensure_text_capacity(&mut self, verts_bytes: usize, indices_bytes: usize) -> GpuResult<()> {
        let cur_v = self
            .text_vertex_buffer
            .as_ref()
            .map_or(0, |b| b.size as usize);
        if cur_v < verts_bytes {
            self.text_vertex_buffer = None;
            self.text_vertex_buffer = Some(GpuBuffer::create(
                &self.ctx,
                verts_bytes.max(32) as VkDeviceSize,
                VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            )?);
        }
        let cur_i = self
            .text_index_buffer
            .as_ref()
            .map_or(0, |b| b.size as usize);
        if cur_i < indices_bytes {
            self.text_index_buffer = None;
            self.text_index_buffer = Some(GpuBuffer::create(
                &self.ctx,
                indices_bytes.max(24) as VkDeviceSize,
                VK_BUFFER_USAGE_INDEX_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            )?);
        }
        self.refresh_memory_stat();
        Ok(())
    }

    /// Descriptor set for (framebuffer view, atlas page):
    /// binding 0 = input attachment (the framebuffer color),
    /// binding 1 = atlas page sampler. Allocated lazily and
    /// freed whenever framebuffers/pages are destroyed.
    fn ensure_text_fb_set(
        &mut self,
        fb_view: VkImageView,
        page: usize,
        stencil_variant: bool,
    ) -> GpuResult<VkDescriptorSet> {
        let key = (fb_view as usize, page, stencil_variant);
        if let Some(set) = self.text_fb_sets.get(&key) {
            return Ok(*set);
        }
        let pipe = if stencil_variant {
            self.text_stencil_pipeline
                .as_ref()
                .expect("text stencil pipeline in new/attach")
        } else {
            self.text_pipeline
                .as_ref()
                .expect("text pipeline in new/attach")
        };
        let page_image = self.atlas.page_image(page).expect("prepared page");
        let mut set: VkDescriptorSet = VK_NULL_HANDLE;
        {
            let alloc_info = VkDescriptorSetAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
                p_next: std::ptr::null(),
                descriptor_pool: self.descriptor_pool,
                descriptor_set_count: 1,
                p_set_layouts: &pipe.set_layout,
            };
            let allocate = self.ctx.lib.dev(
                &self.ctx.lib.allocate_descriptor_sets,
                "vkAllocateDescriptorSets",
            )?;
            // SAFETY: pool/layout from this backend.
            unsafe {
                check(
                    allocate(self.ctx.device, &alloc_info, &mut set),
                    "vkAllocateDescriptorSets(text)",
                )?;
            }
        }
        let input_info = VkDescriptorImageInfo {
            sampler: VK_NULL_HANDLE,
            image_view: fb_view,
            image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let atlas_info = VkDescriptorImageInfo {
            sampler: self.sampler,
            image_view: page_image.view,
            image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let writes = [
            VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: std::ptr::null(),
                dst_set: set,
                dst_binding: 0,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT,
                p_image_info: &input_info,
                p_buffer_info: std::ptr::null(),
                p_texel_buffer_view: std::ptr::null(),
            },
            VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: std::ptr::null(),
                dst_set: set,
                dst_binding: 1,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                p_image_info: &atlas_info,
                p_buffer_info: std::ptr::null(),
                p_texel_buffer_view: std::ptr::null(),
            },
        ];
        // SAFETY: set freshly allocated; writes are complete.
        unsafe {
            self.ctx.lib.dev(
                &self.ctx.lib.update_descriptor_sets,
                "vkUpdateDescriptorSets",
            )?(
                self.ctx.device,
                writes.len() as u32,
                writes.as_ptr(),
                0,
                std::ptr::null(),
            );
        }
        self.text_fb_sets.insert(key, set);
        Ok(set)
    }

    fn free_all_text_fb_sets(&mut self) {
        if self.text_fb_sets.is_empty() {
            return;
        }
        let sets: Vec<VkDescriptorSet> = self.text_fb_sets.values().copied().collect();
        self.text_fb_sets.clear();
        if let Some(free_sets) = self.ctx.lib.free_descriptor_sets {
            // SAFETY: sets allocated from this pool. Callers
            // run either after `idle()` (resize/recreate/drop)
            // or inside prepare, where every frame slot's
            // fence has just been waited (present path) or the
            // single command buffer's previous submission has
            // completed (offscreen path) — so no in-flight
            // submission can still reference these sets.
            unsafe {
                free_sets(
                    self.ctx.device,
                    self.descriptor_pool,
                    sets.len() as u32,
                    sets.as_ptr(),
                );
            }
        }
    }

    /// Records one prepared text run (already in the text
    /// subpass): glyphs batched per atlas page, order kept.
    fn draw_text_run(
        &mut self,
        cmd: VkCommandBuffer,
        run: &PreparedRun,
        layout: VkPipelineLayout,
        fb_color_view: VkImageView,
        stencil_variant: bool,
        force_encoded: bool,
    ) -> GpuResult<()> {
        // SAFETY: in text subpass with text pipeline bound;
        // descriptor sets from ensure_text_fb_set.
        unsafe {
            let color = [
                f32::from(run.color.0) / 255.0,
                f32::from(run.color.1) / 255.0,
                f32::from(run.color.2) / 255.0,
            ];
            // Layer targets blend text premultiplied
            // (encoded), matching draw_text_rgba on CPU;
            // the gamma table applies only on the opaque
            // main surface.
            let gamma = if force_encoded {
                0.0
            } else if run.gamma_linear {
                1.0
            } else {
                0.0
            };
            let phys_transform = self.physical_run_transform(run.transform);
            let mut cur_page: Option<usize> = None;
            let mut first_index = 0u32;
            let mut count = 0u32;
            for quad in &run.quads {
                if cur_page != Some(quad.page) {
                    if count > 0 {
                        self.ctx
                            .lib
                            .dev(&self.ctx.lib.cmd_draw_indexed, "vkCmdDrawIndexed")?(
                            cmd,
                            count,
                            1,
                            first_index,
                            0,
                            0,
                        );
                        self.stats.draw_calls += 1;
                        self.stats.text_draw_calls += 1;
                        count = 0;
                    }
                    let set = self.ensure_text_fb_set(fb_color_view, quad.page, stencil_variant)?;
                    self.ctx.lib.dev(
                        &self.ctx.lib.cmd_bind_descriptor_sets,
                        "vkCmdBindDescriptorSets",
                    )?(
                        cmd,
                        VK_PIPELINE_BIND_POINT_GRAPHICS,
                        layout,
                        0,
                        1,
                        &set,
                        0,
                        std::ptr::null(),
                    );
                    cur_page = Some(quad.page);
                    first_index = self.text_indices.len() as u32;
                }
                // The shader takes its colors from the atlas.
                let gamma = if quad.color { 2.0 } else { gamma };
                let base = (self.text_vertices.len() / 8) as u32;
                let (x, y) = (quad.x as f32, quad.y as f32);
                let (x1, y1) = (x + quad.w as f32, y + quad.h as f32);
                let corners = [
                    (x, y, quad.uv[0], quad.uv[1]),
                    (x1, y, quad.uv[2], quad.uv[1]),
                    (x1, y1, quad.uv[2], quad.uv[3]),
                    (x, y1, quad.uv[0], quad.uv[3]),
                ];
                for (px, py, u, v) in corners {
                    let device = phys_transform.map_point(crate::core::Point::new(px, py));
                    self.text_vertices.extend_from_slice(&[
                        self.rec_ndc_x(device.x),
                        self.rec_ndc_y(device.y),
                        u,
                        v,
                        color[0],
                        color[1],
                        color[2],
                        gamma,
                    ]);
                }
                self.text_indices.extend_from_slice(&[
                    base,
                    base + 1,
                    base + 2,
                    base,
                    base + 2,
                    base + 3,
                ]);
                count += 6;
            }
            if count > 0 {
                self.ctx
                    .lib
                    .dev(&self.ctx.lib.cmd_draw_indexed, "vkCmdDrawIndexed")?(
                    cmd,
                    count,
                    1,
                    first_index,
                    0,
                    0,
                );
                self.stats.draw_calls += 1;
                self.stats.text_draw_calls += 1;
            }
            Ok(())
        }
    }

    /// Single-image layout barrier (outside render passes).
    #[allow(clippy::too_many_arguments)]
    fn barrier_image(
        &self,
        cmd: VkCommandBuffer,
        image: VkImage,
        old_layout: u32,
        new_layout: u32,
        src_stage: VkFlags,
        dst_stage: VkFlags,
        src_access: VkFlags,
        dst_access: VkFlags,
    ) -> GpuResult<()> {
        // SAFETY: cmd recording; image ranges owned here.
        unsafe {
            let barrier = VkImageMemoryBarrier {
                s_type: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
                p_next: std::ptr::null(),
                src_access_mask: src_access,
                dst_access_mask: dst_access,
                old_layout,
                new_layout,
                src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                image,
                subresource_range: VkImageSubresourceRange {
                    aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                },
            };
            self.ctx
                .lib
                .dev(&self.ctx.lib.cmd_pipeline_barrier, "vkCmdPipelineBarrier")?(
                cmd,
                src_stage,
                dst_stage,
                0,
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                1,
                &barrier,
            );
            Ok(())
        }
    }

    /// Full-extent image copy (text segment snapshot).
    fn copy_image(
        &self,
        cmd: VkCommandBuffer,
        src: VkImage,
        dst: VkImage,
        extent: (u32, u32),
    ) -> GpuResult<()> {
        // SAFETY: both images sized `extent`, in transfer layouts.
        unsafe {
            let layers = VkImageSubresourceLayers {
                aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            };
            let copy = VkImageCopy {
                src_subresource: layers,
                src_offset: VkOffset3D { x: 0, y: 0, z: 0 },
                dst_subresource: layers,
                dst_offset: VkOffset3D { x: 0, y: 0, z: 0 },
                extent: VkExtent3D {
                    width: extent.0,
                    height: extent.1,
                    depth: 1,
                },
            };
            self.ctx
                .lib
                .dev(&self.ctx.lib.cmd_copy_image, "vkCmdCopyImage")?(
                cmd,
                src,
                VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                dst,
                VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                1,
                &copy,
            );
            Ok(())
        }
    }

    /// Copies a whole target into its scratch snapshot and
    /// leaves both images in the input-attachment render
    /// pass's initial layouts ([scratch]=TRANSFER_SRC,
    /// [target]=its final layout). Returns the scratch's
    /// new tracked layout (TRANSFER_SRC). Called between
    /// pass instances at each text/blend segment start.
    fn snapshot_segment(
        &mut self,
        cmd: VkCommandBuffer,
        target_image: VkImage,
        target_final: u32,
        scratch_image: VkImage,
        scratch_layout: u32,
        extent: (u32, u32),
    ) -> GpuResult<u32> {
        if target_image.is_null() || scratch_image.is_null() {
            return Err(GpuError::Unsupported("segment snapshot unavailable".into()));
        }
        // Between pass instances; tracked layouts match
        // the actual image states (see segment flow).
        {
            if scratch_layout != VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL {
                self.barrier_image(
                    cmd,
                    scratch_image,
                    scratch_layout,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    0,
                    VK_ACCESS_TRANSFER_WRITE_BIT,
                )?;
            }
            // Always barrier the target before the copy:
            // when layouts already match this is a pure
            // execution/memory dependency (previous B-segment
            // color writes -> this copy read).
            self.barrier_image(
                cmd,
                target_image,
                target_final,
                VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
                VK_ACCESS_TRANSFER_READ_BIT,
            )?;
            self.copy_image(cmd, target_image, scratch_image, extent)?;
            self.stats.text_segment_copies += 1;
            self.stats.text_segment_copies_frame += 1;
            self.stats.text_segment_bytes += (extent.0 as u64) * (extent.1 as u64) * 4;
            self.barrier_image(
                cmd,
                scratch_image,
                VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                VK_ACCESS_TRANSFER_WRITE_BIT,
                VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
            )?;
            if target_final != VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL {
                self.barrier_image(
                    cmd,
                    target_image,
                    VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                    target_final,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                    VK_ACCESS_TRANSFER_READ_BIT,
                    VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
                )?;
            }
        }
        Ok(VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL)
    }

    /// Tracked scratch layout of a recording target.
    fn scratch_layout_of(&self, target: &self::composition::RecordTarget) -> u32 {
        match target.scratch_owner {
            self::composition::ScratchOwner::OffscreenMain => self.scratch_off_layout,
            self::composition::ScratchOwner::PresentMain => self
                .persistent
                .as_ref()
                .map_or(self.scratch_present_layout, |p| p.text_scratch_layout),
            self::composition::ScratchOwner::Pool(idx) => self.target_pool.get(idx).scratch_layout,
        }
    }

    fn store_scratch_layout(&mut self, target: &self::composition::RecordTarget, layout: u32) {
        match target.scratch_owner {
            self::composition::ScratchOwner::OffscreenMain => {
                self.scratch_off_layout = layout;
            }
            self::composition::ScratchOwner::PresentMain => {
                if let Some(p) = self.persistent.as_mut() {
                    p.text_scratch_layout = layout;
                } else {
                    self.scratch_present_layout = layout;
                }
            }
            self::composition::ScratchOwner::Pool(idx) => {
                self.target_pool.get_mut(idx).scratch_layout = layout;
            }
        }
    }

    fn destroy_present_text_fbs(&mut self) {
        if let Some(destroy) = self.destroy_framebuffer {
            for fb in self.present_text_fbs.drain(..) {
                if !fb.is_null() {
                    // SAFETY: framebuffers created by this backend.
                    unsafe {
                        destroy(self.ctx.device, fb, std::ptr::null());
                    }
                }
            }
        } else {
            self.present_text_fbs.clear();
        }
    }

    /// (Re)creates the present-mode text scratch and its
    /// per-image text framebuffers for the current
    /// swapchain. Caller must have idled the device.
    fn destroy_persistent(&mut self) {
        if self.persistent.is_some() {
            self.target_generation += 1;
        }
        // color/depth drop with the struct at the end of the
        // `if` scope.
        if let Some(target) = self.persistent.take()
            && let Some(destroy) = self.destroy_framebuffer
        {
            // SAFETY: framebuffers created by this backend.
            unsafe {
                for fb in [target.fb_clear, target.fb_load, target.fb_text] {
                    if !fb.is_null() {
                        destroy(self.ctx.device, fb, std::ptr::null());
                    }
                }
            }
        }
        self.persistent_valid = false;
    }

    /// (Re)creates the persistent present target for the
    /// current swapchain format/extent. Caller idled the
    /// device. Failure leaves `persistent = None` (direct
    /// swapchain path remains available).
    fn rebuild_persistent(&mut self) {
        self.destroy_persistent();
        let Some(sc) = self.swapchain.as_ref() else {
            return;
        };
        if sc.caps.supported_usage_flags & VK_IMAGE_USAGE_TRANSFER_DST_BIT == 0 {
            // Cannot copy into this surface's images.
            return;
        }
        let (format, sc_width, sc_height) = (sc.format, sc.extent.width, sc.extent.height);
        // Android placement: render content-sized and copy
        // at the content-rect offset into the full-window
        // swapchain image (mirrors the CPU mirror path).
        let placed = self.present_offset != (0, 0);
        let (width, height) = if placed {
            let (w, h) = (self.physical.0 as u32, self.physical.1 as u32);
            if !content_fits(self.present_offset, (w, h), (sc_width, sc_height)) {
                return;
            }
            (w, h)
        } else {
            (sc_width, sc_height)
        };
        let Some(passes) = self.passes_present.as_ref() else {
            return;
        };
        let (rp_clear, rp_load) = (passes.clear, passes.load);
        let color = match GpuImage::create_color_scratch(&self.ctx, width, height, format) {
            Ok(c) => c,
            Err(_) => return,
        };
        let depth = match GpuImage::create_depth_target(&self.ctx, width, height) {
            Ok(d) => d,
            Err(_) => return,
        };
        let fb_clear = create_framebuffer(
            &self.ctx,
            rp_clear,
            &[color.view, depth.view],
            width,
            height,
        );
        let fb_load =
            create_framebuffer(&self.ctx, rp_load, &[color.view, depth.view], width, height);
        let (fb_clear, fb_load) = match (fb_clear, fb_load) {
            (Ok(a), Ok(b)) => (a, b),
            _ => return,
        };
        self.persistent = Some(PersistentTarget {
            color,
            depth,
            text_scratch: None,
            text_scratch_layout: VK_IMAGE_LAYOUT_UNDEFINED,
            fb_clear,
            fb_load,
            fb_text: VK_NULL_HANDLE,
            extent: (width, height),
            format,
            placed,
        });
        self.persistent_valid = false;
    }

    fn rebuild_present_text(&mut self) -> GpuResult<()> {
        self.destroy_present_text_fbs();
        self.free_all_text_fb_sets();
        let (format, width, height, views) = {
            let sc = self.swapchain.as_ref().expect("present path");
            (
                sc.format,
                sc.extent.width,
                sc.extent.height,
                sc.views.clone(),
            )
        };
        let scratch = GpuImage::create_color_scratch(&self.ctx, width, height, format)?;
        let depth_view = self
            .depth_image
            .as_ref()
            .map(|depth| depth.view)
            .unwrap_or(VK_NULL_HANDLE);
        let rp_text = self.passes_present.as_ref().expect("present passes").text;
        let mut fbs: Vec<VkFramebuffer> = Vec::new();
        for view in &views {
            match create_framebuffer(
                &self.ctx,
                rp_text,
                &[scratch.view, depth_view, *view],
                width,
                height,
            ) {
                Ok(fb) => fbs.push(fb),
                Err(error) => {
                    if let Some(destroy) = self.destroy_framebuffer {
                        for fb in fbs {
                            // SAFETY: created above.
                            unsafe {
                                destroy(self.ctx.device, fb, std::ptr::null());
                            }
                        }
                    }
                    return Err(error);
                }
            }
        }
        self.scratch_present = Some(scratch);
        self.scratch_present_layout = VK_IMAGE_LAYOUT_UNDEFINED;
        self.scratch_present_format = format;
        self.scratch_present_extent = (width, height);
        self.present_text_fbs = fbs;
        self.refresh_memory_stat();
        Ok(())
    }

    /// Opens a timestamp segment (effect category 0..4:
    /// blur/shadow/mask/backdrop/composite). No-op when
    /// the pool is null or slots are exhausted.
    fn ts_begin(&mut self, cmd: VkCommandBuffer, pool: VkQueryPool, cat: u8) {
        if pool.is_null() || self.ts_next + 1 > 63 {
            return;
        }
        let slot = self.ts_next;
        self.ts_next += 1;
        // SAFETY: cmd recording; pool owned by this backend.
        unsafe {
            if let Ok(write) = self
                .ctx
                .lib
                .dev(&self.ctx.lib.cmd_write_timestamp, "vkCmdWriteTimestamp")
            {
                write(cmd, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, pool, slot);
            }
        }
        self.ts_open = Some((slot, cat));
    }

    fn ts_end(&mut self, cmd: VkCommandBuffer, pool: VkQueryPool) {
        let Some((slot, cat)) = self.ts_open.take() else {
            return;
        };
        if pool.is_null() || self.ts_next > 63 {
            return;
        }
        let end_slot = self.ts_next;
        self.ts_next += 1;
        // SAFETY: cmd recording; pool owned by this backend.
        unsafe {
            if let Ok(write) = self
                .ctx
                .lib
                .dev(&self.ctx.lib.cmd_write_timestamp, "vkCmdWriteTimestamp")
            {
                write(cmd, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, pool, end_slot);
            }
        }
        self.ts_labels.push((slot, end_slot, cat));
    }

    fn idle(&mut self) {
        if !self.ctx.device.is_null()
            && let Some(wait_idle) = self.ctx.lib.device_wait_idle
        {
            // SAFETY: live device.
            unsafe {
                let _ = wait_idle(self.ctx.device);
            }
        }
    }

    fn execute_inner(
        &mut self,
        commands: &[DrawCommand],
        fonts: &mut FontManager,
    ) -> GpuResult<()> {
        if self.swapchain.is_some() {
            return self.execute_present(commands, fonts);
        }
        // Detaching a native surface releases its offscreen color targets.
        // Restore them only if a subsequent frame actually needs them.
        if self.color_image.is_none() && self.physical.0 != 0 && self.physical.1 != 0 {
            self.idle();
            self.create_target(self.physical, true)?;
        }
        self.ensure_scene_pipelines(commands)?;
        // Handles come from this backend's own context;
        // recording only happens between begin/submit with
        // the fence waited on beforehand; buffer growth
        // happens before recording (pre-scan).
        {
            let fence_started = Instant::now();
            self.commands.wait_previous(&self.ctx)?;
            self.stats.fence_wait_duration = fence_started.elapsed();
            let prep_started = Instant::now();
            let prepared = self.prepare_vertices(commands, fonts)?;
            self.stats.prep_duration = prep_started.elapsed();
            let record_started = Instant::now();
            self.commands.begin(&self.ctx)?;
            let cmd = self.commands.buffer;
            self.record_scene(commands, cmd, None, self.query_pool, Some(&prepared))?;
            self.main_queries_written = true;
            self.upload_vertices()?;
            self.stats.record_duration = record_started.elapsed();
            let submit_started = Instant::now();
            self.commands.submit(&self.ctx)?;
            self.offscreen_frame_valid = true;
            self.stats.submit_duration = submit_started.elapsed();
            Ok(())
        }
    }

    /// Pre-scans the scene for the vertex upper bound and
    /// ensures the persistent vertex buffer can hold it.
    /// Frees every retired mask/texture set immediately.
    /// Caller must have idled the device (pool-exhaustion
    /// retry path in alloc_sampler_set).
    fn process_retired_forced(&mut self) {
        let masks = self.mask_cache.take_all_retired();
        let mut sets: Vec<VkDescriptorSet> = Vec::new();
        for mask in &masks {
            sets.push(mask.set);
            sets.push(mask.set_stencil);
        }
        self.free_sets_filtered(&sets);
        drop(masks);
        let textures = self.texture_cache.take_all_retired();
        let mut sets: Vec<VkDescriptorSet> = Vec::new();
        for texture in &textures {
            sets.push(texture.set);
            sets.push(texture.set_stencil);
        }
        self.free_sets_filtered(&sets);
        self.spatial_process_retired_forced();
    }

    /// Drops atlas pages retired at least 3 frames ago
    /// (M06.6): descriptor sets referencing them were freed
    /// when the atlas generation changed in `prepare_glyphs`,
    /// and frame+3 retirement guarantees both frame slots
    /// have been waited since their last use — the same
    /// discipline as textures/masks. Without this drain the
    /// retired list (and its 1 MiB pages) grew unboundedly
    /// across flushes (REN-13/§3 leak).
    fn process_retired_atlas(&mut self) {
        let ready = self.atlas.take_retired(self.frame_no);
        // Pages drop here (images/views destroyed).
        drop(ready);
    }

    fn process_retired_masks(&mut self) {
        let ready = self.mask_cache.take_ready(self.frame_no);
        if ready.is_empty() {
            return;
        }
        {
            // Lazy blend sets referencing retired mask views
            // die with them (views may be reused afterwards).
            let mut stale: Vec<VkDescriptorSet> = Vec::new();
            let retired_views: Vec<usize> = ready.iter().map(|m| m.image.view as usize).collect();
            self.vector_blend_sets.retain(|key, set| {
                if retired_views.contains(&key.1) {
                    stale.push(*set);
                    false
                } else {
                    true
                }
            });
            self.free_sets_filtered(&stale);
        }
        if let Some(free_sets) = self.ctx.lib.free_descriptor_sets {
            for mask in &ready {
                // SAFETY: sets allocated from this pool; the
                // masks' last use is >= 3 frames old and both
                // frame slots have been waited since.
                unsafe {
                    free_sets(self.ctx.device, self.descriptor_pool, 1, &mask.set);
                    if !mask.set_stencil.is_null() {
                        free_sets(self.ctx.device, self.descriptor_pool, 1, &mask.set_stencil);
                    }
                }
            }
        }
        // Masks drop here (images/views destroyed).
    }

    /// Prepares coverage masks for every non-rect vector
    /// path: cache hits reuse uploads; misses rasterize on
    /// the CPU with the shared rasterizer and upload in one
    /// staging batch. Rect paths keep the fast rect path at
    /// record time and are skipped here.
    fn prepare_masks(&mut self, commands: &[DrawCommand]) -> GpuResult<MaskOutputs> {
        let mut out_paths: Vec<Option<PreparedPath>> = (0..commands.len()).map(|_| None).collect();
        let mut out_shadows: Vec<Option<PreparedPath>> =
            (0..commands.len()).map(|_| None).collect();
        let mut out_masks: Vec<Option<PreparedMask>> = (0..commands.len()).map(|_| None).collect();
        self.process_retired_masks();
        // Raster source for a pending mask: borrowed from
        // the command stream (paths) or synthesized owned
        // geometry (in-layer shadow silhouettes).
        enum RasterSource<'a> {
            Borrowed(&'a crate::core::Path, crate::core::Transform2D, &'a Paint),
            Owned(crate::core::Path, crate::core::Transform2D, Paint),
        }
        struct Pending<'a> {
            key: MaskKey,
            dsts: Vec<MaskDst>,
            source: RasterSource<'a>,
            clip: (u32, u32, u32, u32),
        }
        let mut pending: Vec<Pending<'_>> = Vec::new();
        let mut pending_pos: std::collections::HashMap<MaskKey, usize> =
            std::collections::HashMap::new();
        let mut axis_stack: Vec<Clip> = Vec::new();
        let mut layer_depth: usize = 0;
        let full_clip = (0u32, 0u32, self.physical.0 as u32, self.physical.1 as u32);
        // Copied out so the closure does not borrow `self`
        // across the loop's `partial_keeps` calls (KPA-07B).
        let (logical_w, logical_h) = self.logical;
        let (physical_w, physical_h) = self.physical;
        let density = self.density;
        let device_clip = move |axis_stack: &[Clip]| -> (u32, u32, u32, u32) {
            let mut clip = Clip {
                left: 0,
                top: 0,
                right: logical_w,
                bottom: logical_h,
            };
            for entry in axis_stack {
                clip.left = clip.left.max(entry.left);
                clip.top = clip.top.max(entry.top);
                clip.right = clip.right.min(entry.right);
                clip.bottom = clip.bottom.min(entry.bottom);
            }
            let scaled = clip.scaled_f32(density).clamped(physical_w, physical_h);
            (
                scaled.left as u32,
                scaled.top as u32,
                scaled.right as u32,
                scaled.bottom as u32,
            )
        };
        let solid_white = Paint::solid(Color(255, 255, 255));
        for (idx, command) in commands.iter().enumerate() {
            if !self.partial_keeps(idx) {
                continue;
            }
            match command {
                DrawCommand::PushClip(clip) => axis_stack.push(*clip),
                DrawCommand::PopClip => {
                    axis_stack.pop();
                }
                DrawCommand::PushTransformedClip { rect, transform } => {
                    let bounds = transform.map_rect(*rect);
                    axis_stack.push(Clip {
                        left: bounds.x.floor().max(0.0) as usize,
                        top: bounds.y.floor().max(0.0) as usize,
                        right: bounds.right().ceil().max(0.0) as usize,
                        bottom: bounds.bottom().ceil().max(0.0) as usize,
                    });
                }
                DrawCommand::BeginLayer { .. } => layer_depth += 1,
                DrawCommand::EndLayer => layer_depth = layer_depth.saturating_sub(1),
                DrawCommand::DrawPath {
                    path,
                    transform,
                    paint,
                } => {
                    let rect_fast = paint.style == crate::core::PaintStyle::Fill
                        && paint.blend_mode == crate::core::BlendMode::SourceOver
                        && path_rect_logical(path, *transform, self.density).is_some()
                        && pack_gradient(paint, *transform).is_some();
                    if rect_fast
                        || !paint.is_finite()
                        || !path.is_finite()
                        || pack_gradient(paint, *transform).is_none()
                    {
                        continue;
                    }
                    let key = self::path_mask_cache::mask_key(
                        path,
                        *transform,
                        paint,
                        self.density,
                        full_clip,
                    );
                    if let Some(mask) = self.mask_cache.get_mut(&key, self.frame_no) {
                        out_paths[idx] = Some(PreparedPath {
                            set: mask.set,
                            set_stencil: mask.set_stencil,
                            set_blend: VK_NULL_HANDLE,
                            set_blend_stencil: VK_NULL_HANDLE,
                            view: mask.image.view,
                            x: mask.x,
                            y: mask.y,
                            w: mask.width,
                            h: mask.height,
                        });
                    } else if let Some(&pos) = pending_pos.get(&key) {
                        pending[pos].dsts.push(MaskDst::Path(idx));
                    } else {
                        pending_pos.insert(key.clone(), pending.len());
                        pending.push(Pending {
                            key,
                            dsts: vec![MaskDst::Path(idx)],
                            source: RasterSource::Borrowed(path, *transform, paint),
                            clip: full_clip,
                        });
                    }
                }
                DrawCommand::DrawShadow { rect, depth } if layer_depth > 0 => {
                    // In-layer shadow silhouette (CPU semantics:
                    // expanded rounded rect, mask bounded by the
                    // current device clip).
                    let expand = f32::from(*depth);
                    let logical = Rect::new(
                        rect.x as f32 - expand,
                        rect.y as f32 - expand * 0.5,
                        rect.width as f32 + 2.0 * expand,
                        rect.height as f32 + 2.0 * expand,
                    );
                    let mut owned_path = crate::core::Path::new();
                    owned_path.add_rounded_rect(logical, rect.radius as f32 + expand);
                    let clip = device_clip(&axis_stack);
                    let key = self::path_mask_cache::mask_key(
                        &owned_path,
                        crate::core::Transform2D::IDENTITY,
                        &solid_white,
                        self.density,
                        clip,
                    );
                    if let Some(mask) = self.mask_cache.get_mut(&key, self.frame_no) {
                        out_shadows[idx] = Some(PreparedPath {
                            set: mask.set,
                            set_stencil: mask.set_stencil,
                            set_blend: VK_NULL_HANDLE,
                            set_blend_stencil: VK_NULL_HANDLE,
                            view: mask.image.view,
                            x: mask.x,
                            y: mask.y,
                            w: mask.width,
                            h: mask.height,
                        });
                    } else if let Some(&pos) = pending_pos.get(&key) {
                        pending[pos].dsts.push(MaskDst::Shadow(idx));
                    } else {
                        pending_pos.insert(key.clone(), pending.len());
                        pending.push(Pending {
                            key,
                            dsts: vec![MaskDst::Shadow(idx)],
                            source: RasterSource::Owned(
                                owned_path,
                                crate::core::Transform2D::IDENTITY,
                                solid_white.clone(),
                            ),
                            clip,
                        });
                    }
                }
                DrawCommand::PushOpacityMask(mask) => {
                    match mask {
                        crate::core::OpacityMask::Gradient(paint, transform) => {
                            // CPU sample_alpha ignores paint
                            // opacity; normalize it away so the
                            // packed stops carry true alphas.
                            let mut normalized = paint.clone();
                            normalized.opacity = 255;
                            out_masks[idx] = Some(PreparedMask::Gradient(normalized, *transform));
                        }
                        crate::core::OpacityMask::Path(path, transform) => {
                            if !path.is_finite() {
                                continue;
                            }
                            let clip = device_clip(&axis_stack);
                            let key = self::path_mask_cache::mask_key(
                                path,
                                *transform,
                                &solid_white,
                                self.density,
                                clip,
                            );
                            if let Some(mask) = self.mask_cache.get_mut(&key, self.frame_no) {
                                out_masks[idx] = Some(PreparedMask::Raster(PreparedPath {
                                    set: mask.set,
                                    set_stencil: mask.set_stencil,
                                    set_blend: VK_NULL_HANDLE,
                                    set_blend_stencil: VK_NULL_HANDLE,
                                    view: mask.image.view,
                                    x: mask.x,
                                    y: mask.y,
                                    w: mask.width,
                                    h: mask.height,
                                }));
                            } else if let Some(&pos) = pending_pos.get(&key) {
                                pending[pos].dsts.push(MaskDst::Opacity(idx));
                            } else {
                                pending_pos.insert(key.clone(), pending.len());
                                pending.push(Pending {
                                    key,
                                    dsts: vec![MaskDst::Opacity(idx)],
                                    source: RasterSource::Borrowed(path, *transform, &solid_white),
                                    clip,
                                });
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        // Pre-allocate advanced-blend descriptor sets for
        // main-target paths (allocation during recording is
        // avoided for these; layer paths allocate lazily).
        {
            let main_scratch_view = self.main_scratch_view();
            if !main_scratch_view.is_null() {
                let mut depth = 0usize;
                for (idx, command) in commands.iter().enumerate() {
                    if !self.partial_keeps(idx) {
                        continue;
                    }
                    match command {
                        DrawCommand::BeginLayer { .. } => depth += 1,
                        DrawCommand::EndLayer => depth = depth.saturating_sub(1),
                        DrawCommand::DrawPath { paint, .. }
                            if depth == 0
                                && paint.blend_mode != crate::core::BlendMode::SourceOver =>
                        {
                            if let Some(pp) = out_paths[idx].as_mut() {
                                pp.set_blend = self.ensure_vector_blend_set(
                                    main_scratch_view,
                                    pp.view,
                                    false,
                                )?;
                                pp.set_blend_stencil =
                                    self.ensure_vector_blend_set(main_scratch_view, pp.view, true)?;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        if pending.is_empty() {
            return Ok((out_paths, out_shadows, out_masks));
        }
        // Coverage generation per pending mask (06D):
        // shared geometry preparation runs once; each job
        // routes to GPU compute coverage or the hybrid CPU
        // scanline by mode/capability/limits (recorded).
        enum ReadyPayload {
            Cpu(Vec<u8>),
            Gpu {
                edges: Vec<self::vector::GpuEdge>,
                bands: Vec<self::vector::CoverageBand>,
                fill_rule: u32,
                samples: u32,
            },
        }
        struct ReadyMask {
            key: MaskKey,
            dsts: Vec<MaskDst>,
            x: u32,
            y: u32,
            w: u32,
            h: u32,
            payload: ReadyPayload,
        }
        let tess_started = Instant::now();
        let mut ready: Vec<ReadyMask> = Vec::new();
        // Aggregate GPU coverage admission (REN-08): packed
        // edge/output SSBO totals for this frame, budgeted
        // before any buffer is sized.
        let mut aggregate_edges: u64 = 0;
        let mut aggregate_out: u64 = 0;
        for item in pending {
            let (path, transform, paint) = match &item.source {
                RasterSource::Borrowed(path, transform, paint) => (*path, *transform, *paint),
                RasterSource::Owned(path, transform, paint) => (path, *transform, paint),
            };
            let clip = Clip {
                left: item.clip.0 as usize,
                top: item.clip.1 as usize,
                right: item.clip.2 as usize,
                bottom: item.clip.3 as usize,
            };
            let geom_started = Instant::now();
            let prepared =
                super::super::raster::prepare_path_contours(path, transform, paint, self.density);
            let Some((contours, rule)) = prepared else {
                ready.push(ReadyMask {
                    key: item.key,
                    dsts: item.dsts,
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 0,
                    payload: ReadyPayload::Cpu(Vec::new()),
                });
                continue;
            };
            let geometry = super::super::raster::path_geometry_from_contours(&contours, rule, clip);
            self.stats.vector_geometry_duration += geom_started.elapsed();
            let Some(geometry) = geometry else {
                ready.push(ReadyMask {
                    key: item.key,
                    dsts: item.dsts,
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 0,
                    payload: ReadyPayload::Cpu(Vec::new()),
                });
                continue;
            };
            // Hybrid rasterization for this job (fallback or
            // explicit mode): shared scanline semantics.
            let hybrid = |this: &mut Self,
                          contours: &[_],
                          rule: crate::core::FillRule,
                          clip: Clip|
             -> (u32, u32, u32, u32, Vec<u8>) {
                let (x, y, w, h, values) =
                    super::super::raster::rasterize_contours_mask(contours, rule, clip);
                let _ = this;
                let bytes: Vec<u8> = values
                    .iter()
                    .map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8)
                    .collect();
                (x as u32, y as u32, w as u32, h as u32, bytes)
            };
            let compute_ok = self.ctx.info.compute_supported && !self.coverage.failed;
            // KMF.8: banded edge references (exact for the
            // +x ray-cast model) drive routing and work
            // estimates. Bands dispatch only when the
            // estimated work at least halves; otherwise the
            // legacy single dispatch over distinct edges is
            // used unchanged (dispatch overhead would
            // otherwise dominate tall-edge workloads).
            let (gpu_edges, gpu_bands) =
                match self::vector::build_bands(&geometry.segments, geometry.height as u32) {
                    Some((bedges, bbands)) => {
                        let unbanded = (geometry.width as u64)
                            .saturating_mul(geometry.height as u64)
                            .saturating_mul(geometry.segments.len() as u64)
                            .saturating_mul(16);
                        let banded_work =
                            self::vector::estimate_work(&bbands, geometry.width as u32, 4);
                        if bbands.len() > 1 && banded_work.saturating_mul(2) < unbanded {
                            (bedges, bbands)
                        } else {
                            (
                                self::vector::edges_from_segments(&geometry.segments),
                                vec![self::vector::CoverageBand {
                                    y0: 0,
                                    height: geometry.height as u32,
                                    edge_offset: 0,
                                    edge_count: geometry.segments.len() as u32,
                                }],
                            )
                        }
                    }
                    None => (
                        self::vector::edges_from_segments(&geometry.segments),
                        vec![self::vector::CoverageBand {
                            y0: 0,
                            height: geometry.height as u32,
                            edge_offset: 0,
                            edge_count: geometry.segments.len() as u32,
                        }],
                    ),
                };
            let choice = self::vector::decide(
                self.vector_mode,
                compute_ok,
                &gpu_bands,
                geometry.width as u32,
                geometry.height as u32,
            );
            let mut gpu_payload: Option<ReadyPayload> = None;
            match choice {
                self::vector::PathChoice::Gpu { samples }
                    if self.coverage.get(&self.ctx).is_some()
                        && self::vector::aggregate_fits(
                            aggregate_edges,
                            aggregate_out,
                            gpu_edges.len() * std::mem::size_of::<self::vector::GpuEdge>(),
                            geometry.width.div_ceil(4) * geometry.height * 4,
                        ) =>
                {
                    let (banded_edges, bands) = (gpu_edges, gpu_bands);
                    aggregate_edges +=
                        (banded_edges.len() * std::mem::size_of::<self::vector::GpuEdge>()) as u64;
                    aggregate_out += (geometry.width.div_ceil(4) * geometry.height * 4) as u64;
                    self.stats.vector_jobs_gpu += 1;
                    self.stats.vector_edges += geometry.segments.len() as u64;
                    self.stats.vector_edge_refs += banded_edges.len() as u64;
                    self.stats.vector_bands += bands.len() as u64;
                    self.stats.vector_est_work =
                        self.stats
                            .vector_est_work
                            .saturating_add(self::vector::estimate_work(
                                &bands,
                                geometry.width as u32,
                                samples,
                            ));
                    self.stats.vector_geometry_bytes +=
                        (banded_edges.len() * size_of::<self::vector::GpuEdge>()) as u64;
                    gpu_payload = Some(ReadyPayload::Gpu {
                        edges: banded_edges,
                        bands,
                        fill_rule: match geometry.rule {
                            crate::core::FillRule::NonZero => 0,
                            crate::core::FillRule::EvenOdd => 1,
                        },
                        samples,
                    });
                }
                self::vector::PathChoice::Gpu { .. } => {
                    // Runtime creation failed between the
                    // capability check and here, or the aggregate
                    // frame budget is exhausted: counted hybrid
                    // fallback, never silent.
                    self.stats.vector_jobs_hybrid += 1;
                    self.stats.vector_fallbacks += 1;
                    self.stats.vector_fallback_last = if self.coverage.get(&self.ctx).is_none() {
                        "no-compute"
                    } else {
                        "aggregate-limit"
                    };
                }
                self::vector::PathChoice::Hybrid { reason } => {
                    self.stats.vector_jobs_hybrid += 1;
                    if reason != "mode=hybrid" {
                        self.stats.vector_fallbacks += 1;
                        self.stats.vector_fallback_last = reason;
                    }
                }
            }
            if let Some(payload) = gpu_payload {
                ready.push(ReadyMask {
                    key: item.key,
                    dsts: item.dsts,
                    x: geometry.x as u32,
                    y: geometry.y as u32,
                    w: geometry.width as u32,
                    h: geometry.height as u32,
                    payload,
                });
            } else {
                let (x, y, w, h, bytes) = hybrid(self, &contours, rule, clip);
                ready.push(ReadyMask {
                    key: item.key,
                    dsts: item.dsts,
                    x,
                    y,
                    w,
                    h,
                    payload: ReadyPayload::Cpu(bytes),
                });
            }
        }
        self.stats.tessellation_duration += tess_started.elapsed();
        // Batch upload (one staging submit for all masks).
        let mut images: Vec<Option<GpuImage>> = Vec::with_capacity(ready.len());
        let mut offsets: Vec<u64> = Vec::with_capacity(ready.len());
        self.staging_scratch.clear();
        for item in &ready {
            if item.w == 0 || item.h == 0 {
                images.push(None);
                offsets.push(0);
            } else {
                images.push(Some(GpuImage::create_atlas_page(
                    &self.ctx, item.w, item.h,
                )?));
                offsets.push(self.staging_scratch.len() as u64);
                if let ReadyPayload::Cpu(bytes) = &item.payload {
                    self.staging_scratch.extend_from_slice(bytes);
                }
            }
        }
        if images.iter().any(Option::is_some) {
            let staging_buffer = self.refill_staging()?;
            // Grow coverage buffers BEFORE recording any
            // dispatch/copy (recreating a buffer here
            // would destroy a handle an already-recorded
            // copy reads), and pack every job's edges
            // into the shared edge buffer at cumulative
            // offsets: host uploads must all land before
            // the submission executes, or later jobs'
            // edges would overwrite earlier dispatches.
            let mut gpu_edge_offsets: Vec<u64> = vec![0; ready.len()];
            let mut gpu_out_offsets: Vec<u32> = vec![0; ready.len()];
            {
                let (mut total_edges, mut total_out) = (0usize, 0usize);
                for item in &ready {
                    if let ReadyPayload::Gpu { edges, .. } = &item.payload {
                        total_edges = total_edges.saturating_add(
                            edges.len() * std::mem::size_of::<self::vector::GpuEdge>(),
                        );
                        let row_words = (item.w as usize).div_ceil(4);
                        total_out = total_out.saturating_add(row_words * item.h as usize * 4);
                    }
                }
                if total_edges > 0
                    && let Some(rt) = self.coverage.get(&self.ctx)
                {
                    rt.ensure_buffers(&self.ctx, total_edges, total_out)?;
                    self.stats.coverage_ssbo_bytes = rt.buffer_bytes();
                    let mut offset = 0u64;
                    let mut out_words = 0u32;
                    for (slot, item) in ready.iter().enumerate() {
                        if let ReadyPayload::Gpu { edges, .. } = &item.payload {
                            gpu_edge_offsets[slot] = offset;
                            gpu_out_offsets[slot] = out_words;
                            rt.upload_edges(&self.ctx, offset, edges)?;
                            offset +=
                                (edges.len() * std::mem::size_of::<self::vector::GpuEdge>()) as u64;
                            let words = (item.w as usize).div_ceil(4) * item.h as usize;
                            let words = u32::try_from(words).map_err(|_| {
                                GpuError::Unsupported("coverage output words overflow u32".into())
                            })?;
                            out_words = out_words.checked_add(words).ok_or_else(|| {
                                GpuError::Unsupported("coverage output words overflow u32".into())
                            })?;
                        }
                    }
                }
            }
            let coverage_started = Instant::now();
            let mut any_gpu = false;
            // SAFETY: own command resources; each chunk is
            // submitted and waited before its descriptor sets
            // are freed and the buffer is reset for the next
            // chunk. Copies stay inside each mask's extent.
            unsafe {
                for chunk_start in (0..ready.len()).step_by(64) {
                    self.commands.wait_previous(&self.ctx)?;
                    self.commands.begin(&self.ctx)?;
                    let cmd = self.commands.buffer;
                    let lib = &self.ctx.lib;
                    let barrier_fn = lib.dev(&lib.cmd_pipeline_barrier, "vkCmdPipelineBarrier")?;
                    // Pass 1 (GPU jobs only): one batched set of
                    // dispatches between chunk barriers; jobs
                    // write disjoint regions of the packed
                    // output buffer selected by push offsets.
                    if ready
                        .iter()
                        .skip(chunk_start)
                        .take(64)
                        .any(|i| matches!(i.payload, ReadyPayload::Gpu { .. }))
                    {
                        any_gpu = true;
                        let rt = self
                            .coverage
                            .get(&self.ctx)
                            .expect("coverage runtime created at decision");
                        rt.chunk_begin_barriers(&self.ctx, cmd)?;
                        for (slot, item) in ready.iter().enumerate().skip(chunk_start).take(64) {
                            if let ReadyPayload::Gpu {
                                edges,
                                bands,
                                fill_rule,
                                samples,
                            } = &item.payload
                            {
                                let edge_words = u32::try_from(gpu_edge_offsets[slot] / 16)
                                    .map_err(|_| {
                                        GpuError::Unsupported(
                                            "coverage edge offset overflow u32".into(),
                                        )
                                    })?;
                                let edge_count = u32::try_from(edges.len()).map_err(|_| {
                                    GpuError::Unsupported("coverage edge count overflow u32".into())
                                })?;
                                for band in bands {
                                    let band_words = edge_words
                                        .checked_add(band.edge_offset)
                                        .ok_or_else(|| {
                                            GpuError::Unsupported(
                                                "coverage band offset overflow u32".into(),
                                            )
                                        })?;
                                    rt.dispatch(
                                        &self.ctx,
                                        cmd,
                                        band_words,
                                        band.edge_count,
                                        gpu_out_offsets[slot],
                                        item.w,
                                        item.h,
                                        *fill_rule,
                                        *samples,
                                        band.y0,
                                        band.height,
                                    )?;
                                    if band.edge_count > 0 {
                                        self.stats.vector_dispatches += 1;
                                    }
                                }
                                let _ = edge_count;
                            }
                        }
                        rt.chunk_end_barrier(&self.ctx, cmd)?;
                    }
                    for (slot, item) in ready.iter().enumerate().skip(chunk_start).take(64) {
                        let Some(image) = &images[slot] else { continue };
                        let range = VkImageSubresourceRange {
                            aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                            base_mip_level: 0,
                            level_count: 1,
                            base_array_layer: 0,
                            layer_count: 1,
                        };
                        let barrier_to_dst = VkImageMemoryBarrier {
                            s_type: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
                            p_next: std::ptr::null(),
                            src_access_mask: 0,
                            dst_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
                            old_layout: VK_IMAGE_LAYOUT_UNDEFINED,
                            new_layout: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                            src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                            dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                            image: image.image,
                            subresource_range: range,
                        };
                        barrier_fn(
                            cmd,
                            VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
                            VK_PIPELINE_STAGE_TRANSFER_BIT,
                            0,
                            0,
                            std::ptr::null(),
                            0,
                            std::ptr::null(),
                            1,
                            &barrier_to_dst,
                        );
                        // Source selection: CPU staging bytes
                        // or this job's region of the packed
                        // compute output buffer (pass 1 above
                        // recorded every dispatch of the chunk).
                        let (src_buffer, src_offset, row_length) = match &item.payload {
                            ReadyPayload::Cpu(_) => (staging_buffer, offsets[slot], item.w),
                            ReadyPayload::Gpu { .. } => {
                                let rt = self
                                    .coverage
                                    .runtime
                                    .as_ref()
                                    .expect("coverage runtime created at decision");
                                (
                                    rt.output_buffer(),
                                    gpu_out_offsets[slot] as u64 * 4,
                                    rt.output_row_texels(item.w),
                                )
                            }
                        };
                        let copy = VkBufferImageCopy {
                            buffer_offset: src_offset,
                            buffer_row_length: row_length,
                            buffer_image_height: item.h,
                            image_subresource: VkImageSubresourceLayers {
                                aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                                mip_level: 0,
                                base_array_layer: 0,
                                layer_count: 1,
                            },
                            image_offset: VkOffset3D { x: 0, y: 0, z: 0 },
                            image_extent: VkExtent3D {
                                width: item.w,
                                height: item.h,
                                depth: 1,
                            },
                        };
                        lib.dev(&lib.cmd_copy_buffer_to_image, "vkCmdCopyBufferToImage")?(
                            cmd,
                            src_buffer,
                            image.image,
                            VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                            1,
                            &copy,
                        );
                        let barrier_to_read = VkImageMemoryBarrier {
                            src_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
                            dst_access_mask: VK_ACCESS_SHADER_READ_BIT,
                            old_layout: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                            new_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                            ..barrier_to_dst
                        };
                        barrier_fn(
                            cmd,
                            VK_PIPELINE_STAGE_TRANSFER_BIT,
                            VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                            0,
                            0,
                            std::ptr::null(),
                            0,
                            std::ptr::null(),
                            1,
                            &barrier_to_read,
                        );
                    }
                    self.commands.submit(&self.ctx)?;
                    self.commands.wait_previous(&self.ctx)?;
                }
            }
            if any_gpu {
                self.stats.vector_coverage_duration += coverage_started.elapsed();
            }
        }
        // Descriptor sets + cache insertion.
        for (item, image) in ready.into_iter().zip(images) {
            match image {
                None => {
                    let empty = PreparedPath {
                        set: VK_NULL_HANDLE,
                        set_stencil: VK_NULL_HANDLE,
                        set_blend: VK_NULL_HANDLE,
                        set_blend_stencil: VK_NULL_HANDLE,
                        view: VK_NULL_HANDLE,
                        x: item.x,
                        y: item.y,
                        w: 0,
                        h: 0,
                    };
                    for dst in item.dsts {
                        assign_prepared(
                            dst,
                            empty,
                            &mut out_paths,
                            &mut out_shadows,
                            &mut out_masks,
                        );
                    }
                }
                Some(image) => {
                    let bytes = (item.w as usize) * (item.h as usize);
                    self.mask_cache
                        .retire_to_fit(bytes, &item.key, self.frame_no);
                    self.process_retired_masks();
                    let set = {
                        let layout = self
                            .vector_pipeline
                            .as_ref()
                            .expect("created in new")
                            .set_layout;
                        self.alloc_sampler_set(layout, image.view)?
                    };
                    let set_stencil = match self.vector_stencil_pipeline.as_ref() {
                        Some(pipe) => {
                            let layout = pipe.set_layout;
                            self.alloc_sampler_set(layout, image.view)?
                        }
                        None => VK_NULL_HANDLE,
                    };
                    let prepared = PreparedPath {
                        set,
                        set_stencil,
                        set_blend: VK_NULL_HANDLE,
                        set_blend_stencil: VK_NULL_HANDLE,
                        view: image.view,
                        x: item.x,
                        y: item.y,
                        w: item.w,
                        h: item.h,
                    };
                    self.mask_cache.insert(
                        item.key,
                        self::path_mask_cache::MaskTexture {
                            image,
                            set,
                            set_stencil,
                            bytes,
                            last_used: self.frame_no,
                            x: item.x,
                            y: item.y,
                            width: item.w,
                            height: item.h,
                        },
                    );
                    {
                        let mut prepared = prepared;
                        // Main-target blend paths get their
                        // blend sets pre-allocated here (the
                        // pre-pass above only covers cache hits).
                        let main_scratch_view = self.main_scratch_view();
                        let needs_blend = item.dsts.iter().any(|dst| {
                            matches!(dst, MaskDst::Path(i)
                                if matches!(&commands[*i], DrawCommand::DrawPath { paint, .. }
                                    if paint.blend_mode != crate::core::BlendMode::SourceOver))
                        });
                        if needs_blend && !main_scratch_view.is_null() {
                            prepared.set_blend = self.ensure_vector_blend_set(
                                main_scratch_view,
                                prepared.view,
                                false,
                            )?;
                            prepared.set_blend_stencil = self.ensure_vector_blend_set(
                                main_scratch_view,
                                prepared.view,
                                true,
                            )?;
                        }
                        for dst in item.dsts {
                            assign_prepared(
                                dst,
                                prepared,
                                &mut out_paths,
                                &mut out_shadows,
                                &mut out_masks,
                            );
                        }
                    }
                }
            }
        }
        self.refresh_memory_stat();
        Ok((out_paths, out_shadows, out_masks))
    }

    fn ensure_vector_capacity(
        &mut self,
        verts_bytes: usize,
        indices_bytes: usize,
    ) -> GpuResult<()> {
        let cur_v = self
            .vector_vertex_buffer
            .as_ref()
            .map_or(0, |b| b.size as usize);
        if cur_v < verts_bytes {
            self.vector_vertex_buffer = None;
            self.vector_vertex_buffer = Some(GpuBuffer::create(
                &self.ctx,
                verts_bytes.max(224) as VkDeviceSize,
                VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            )?);
        }
        let cur_i = self
            .vector_index_buffer
            .as_ref()
            .map_or(0, |b| b.size as usize);
        if cur_i < indices_bytes {
            self.vector_index_buffer = None;
            self.vector_index_buffer = Some(GpuBuffer::create(
                &self.ctx,
                indices_bytes.max(24) as VkDeviceSize,
                VK_BUFFER_USAGE_INDEX_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            )?);
        }
        self.refresh_memory_stat();
        Ok(())
    }

    fn process_pending_set_frees(&mut self) {
        let mut due: Vec<VkDescriptorSet> = Vec::new();
        let mut keep: Vec<(u64, Vec<VkDescriptorSet>)> = Vec::new();
        for (ready, sets) in self.pending_set_frees.drain(..) {
            if self.frame_no >= ready {
                due.extend(sets);
            } else {
                keep.push((ready, sets));
            }
        }
        self.pending_set_frees = keep;
        self.free_sets_filtered(&due);
    }

    /// Allocates a two-image descriptor set (both bindings
    /// combined samplers unless types say otherwise).
    fn alloc_two_sets(
        &mut self,
        set_layout: VkDescriptorSetLayout,
        view0: VkImageView,
        type0: u32,
        view1: VkImageView,
        type1: u32,
    ) -> GpuResult<VkDescriptorSet> {
        let alloc_info = VkDescriptorSetAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
            p_next: std::ptr::null(),
            descriptor_pool: self.descriptor_pool,
            descriptor_set_count: 1,
            p_set_layouts: &set_layout,
        };
        let mut set: VkDescriptorSet = VK_NULL_HANDLE;
        let allocate = self.ctx.lib.dev(
            &self.ctx.lib.allocate_descriptor_sets,
            "vkAllocateDescriptorSets",
        )?;
        // SAFETY: pool/layout from this backend.
        unsafe {
            if let Err(error) = check(
                allocate(self.ctx.device, &alloc_info, &mut set),
                "vkAllocateDescriptorSets",
            ) {
                self.idle();
                self.process_retired_forced();
                check(
                    allocate(self.ctx.device, &alloc_info, &mut set),
                    "vkAllocateDescriptorSets(retry)",
                )
                .map_err(|_| error)?;
            }
        }
        let info0 = VkDescriptorImageInfo {
            sampler: self.sampler,
            image_view: view0,
            image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let info1 = VkDescriptorImageInfo {
            sampler: self.sampler,
            image_view: view1,
            image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let writes = [
            VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: std::ptr::null(),
                dst_set: set,
                dst_binding: 0,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: type0,
                p_image_info: &info0,
                p_buffer_info: std::ptr::null(),
                p_texel_buffer_view: std::ptr::null(),
            },
            VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: std::ptr::null(),
                dst_set: set,
                dst_binding: 1,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: type1,
                p_image_info: &info1,
                p_buffer_info: std::ptr::null(),
                p_texel_buffer_view: std::ptr::null(),
            },
        ];
        // SAFETY: set freshly allocated; writes complete.
        unsafe {
            self.ctx.lib.dev(
                &self.ctx.lib.update_descriptor_sets,
                "vkUpdateDescriptorSets",
            )?(
                self.ctx.device,
                writes.len() as u32,
                writes.as_ptr(),
                0,
                std::ptr::null(),
            );
        }
        Ok(set)
    }

    fn ensure_effect_capacity(
        &mut self,
        verts_bytes: usize,
        indices_bytes: usize,
    ) -> GpuResult<()> {
        let cur_v = self
            .effect_vertex_buffer
            .as_ref()
            .map_or(0, |b| b.size as usize);
        if cur_v < verts_bytes {
            self.effect_vertex_buffer = None;
            self.effect_vertex_buffer = Some(GpuBuffer::create(
                &self.ctx,
                verts_bytes.max(72) as VkDeviceSize,
                VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            )?);
        }
        let cur_i = self
            .effect_index_buffer
            .as_ref()
            .map_or(0, |b| b.size as usize);
        if cur_i < indices_bytes {
            self.effect_index_buffer = None;
            self.effect_index_buffer = Some(GpuBuffer::create(
                &self.ctx,
                indices_bytes.max(24) as VkDeviceSize,
                VK_BUFFER_USAGE_INDEX_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            )?);
        }
        self.refresh_memory_stat();
        Ok(())
    }

    fn ensure_vector_blend_capacity(
        &mut self,
        verts_bytes: usize,
        indices_bytes: usize,
    ) -> GpuResult<()> {
        let cur_v = self
            .vector_blend_vertex_buffer
            .as_ref()
            .map_or(0, |b| b.size as usize);
        if cur_v < verts_bytes {
            self.vector_blend_vertex_buffer = None;
            self.vector_blend_vertex_buffer = Some(GpuBuffer::create(
                &self.ctx,
                verts_bytes.max(244) as VkDeviceSize,
                VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            )?);
        }
        let cur_i = self
            .vector_blend_index_buffer
            .as_ref()
            .map_or(0, |b| b.size as usize);
        if cur_i < indices_bytes {
            self.vector_blend_index_buffer = None;
            self.vector_blend_index_buffer = Some(GpuBuffer::create(
                &self.ctx,
                indices_bytes.max(24) as VkDeviceSize,
                VK_BUFFER_USAGE_INDEX_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            )?);
        }
        self.refresh_memory_stat();
        Ok(())
    }

    /// Allocates descriptor sets for every planned layer
    /// filter/mask/composite and backdrop/shadow pass.
    /// Sets are freed deferred at frame + 3 (both slots
    /// waited by then); pool exhaustion retries after an
    /// idle forced-retire flush (see alloc_sampler_set).
    #[allow(clippy::field_reassign_with_default)]
    fn prepare_effect_sets(
        &mut self,
        _commands: &[DrawCommand],
        plan: &self::composition::PlanOutput,
        opacity_masks: &[Option<PreparedMask>],
    ) -> GpuResult<EffectSets> {
        let command_count = plan.layers.len();
        let mut layer_sets: Vec<Option<LayerSets>> = (0..command_count).map(|_| None).collect();
        let mut backdrop_sets: Vec<Option<BackdropSets>> =
            (0..command_count).map(|_| None).collect();
        let mut shadow_sets: Vec<Option<ShadowSets>> = (0..command_count).map(|_| None).collect();
        if !plan.layers.iter().any(Option::is_some)
            && !plan.backdrops.iter().any(Option::is_some)
            && !plan.shadows.iter().any(Option::is_some)
        {
            return Ok((layer_sets, backdrop_sets, shadow_sets));
        }
        let mut pending: Vec<VkDescriptorSet> = Vec::new();
        macro_rules! alloc1 {
            ($layout:expr, $view:expr) => {{
                let set = self.alloc_sampler_set($layout, $view)?;
                pending.push(set);
                set
            }};
        }
        let blur_layout = self
            .blur_pipeline
            .as_ref()
            .expect("created in new")
            .set_layout;
        let extract_layout = self
            .shadow_extract_pipeline
            .as_ref()
            .expect("created in new")
            .set_layout;
        let tint_layout = self
            .tint_pipeline
            .as_ref()
            .expect("created in new")
            .set_layout;
        let tint_stencil_layout = self
            .tint_stencil_pipeline
            .as_ref()
            .expect("created in new")
            .set_layout;
        let composite_layout = self
            .composite_pipeline
            .as_ref()
            .expect("created in new")
            .set_layout;
        let composite_stencil_layout = self
            .composite_stencil_pipeline
            .as_ref()
            .expect("created in new")
            .set_layout;
        let mask_grad_layout = self
            .mask_grad_pipeline
            .as_ref()
            .expect("created in new")
            .set_layout;
        let mask_raster_layout = self
            .mask_raster_pipeline
            .as_ref()
            .expect("created in new")
            .set_layout;

        for (idx, plan_opt) in plan.layers.iter().enumerate() {
            let Some(lp) = plan_opt else { continue };
            if lp.entry == self::composition::NO_ENTRY {
                continue;
            }
            let mut sets = LayerSets::default();
            let layer_view = self.target_pool.get(lp.entry).color.view;
            let cur_entry = match lp.options.filter {
                Some(crate::core::ImageFilter::DropShadow { .. }) => {
                    lp.filter_tmps.get(2).copied().unwrap_or(lp.entry)
                }
                _ => lp.entry,
            };
            let cur_view = self.target_pool.get(cur_entry).color.view;
            match lp.options.filter {
                Some(crate::core::ImageFilter::GaussianBlur { .. }) => {
                    if let Some(&tmp0) = lp.filter_tmps.first() {
                        let tmp_view = self.target_pool.get(tmp0).color.view;
                        sets.set_layer_blur = alloc1!(blur_layout, layer_view);
                        sets.set_tmp_blur = alloc1!(blur_layout, tmp_view);
                    }
                }
                Some(crate::core::ImageFilter::DropShadow { .. }) => {
                    if let (Some(&ta), Some(&tb), Some(&tc)) = (
                        lp.filter_tmps.first(),
                        lp.filter_tmps.get(1),
                        lp.filter_tmps.get(2),
                    ) {
                        let _ = tc;
                        let va = self.target_pool.get(ta).color.view;
                        let vb = self.target_pool.get(tb).color.view;
                        sets.set_layer_extract = alloc1!(extract_layout, layer_view);
                        sets.set_tmp_a_blur = alloc1!(blur_layout, va);
                        sets.set_tmp_b_blur = alloc1!(blur_layout, vb);
                        sets.set_tmp_a_tint = alloc1!(tint_layout, va);
                        sets.set_layer_composite = alloc1!(composite_layout, layer_view);
                    }
                }
                None => {}
            }
            if let Some(mask_cmd) = lp.mask_cmd
                && let Some(mask) = opacity_masks.get(mask_cmd).and_then(|m| m.as_ref())
            {
                match mask {
                    PreparedMask::Gradient(..) => {
                        sets.set_cur_mask_grad = alloc1!(mask_grad_layout, cur_view);
                    }
                    PreparedMask::Raster(pp) => {
                        let set = self.alloc_two_sets(
                            mask_raster_layout,
                            cur_view,
                            VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                            pp.view,
                            VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                        )?;
                        pending.push(set);
                        sets.set_cur_mask_raster = set;
                    }
                }
            }
            // Composite samples the post-mask surface when a
            // mask pass runs (mask_tmp), else the post-filter one.
            let comp_view = match lp.mask_tmp {
                Some(tmp) if lp.mask_cmd.is_some() => self.target_pool.get(tmp).color.view,
                _ => cur_view,
            };
            sets.set_cur_composite = alloc1!(composite_layout, comp_view);
            sets.set_cur_composite_stencil = alloc1!(composite_stencil_layout, comp_view);
            layer_sets[idx] = Some(sets);
        }
        for (idx, plan_opt) in plan.backdrops.iter().enumerate() {
            let Some(bp) = plan_opt else { continue };
            let snap_view = self.target_pool.get(bp.entry).color.view;
            let tmp_view = self.target_pool.get(bp.tmp2).color.view;
            let mut sets = BackdropSets::default();
            sets.set_snap_blur = alloc1!(blur_layout, snap_view);
            sets.set_tmp_blur = alloc1!(blur_layout, tmp_view);
            sets.set_snap_composite = alloc1!(composite_layout, snap_view);
            sets.set_snap_composite_stencil = alloc1!(composite_stencil_layout, snap_view);
            backdrop_sets[idx] = Some(sets);
        }
        for (idx, plan_opt) in plan.shadows.iter().enumerate() {
            let Some(sp) = plan_opt else { continue };
            let va = self.target_pool.get(sp.tmp_a).color.view;
            let vb = self.target_pool.get(sp.tmp_b).color.view;
            let mut sets = ShadowSets::default();
            sets.set_tmp_a_blur = alloc1!(blur_layout, va);
            sets.set_tmp_b_blur = alloc1!(blur_layout, vb);
            sets.set_tmp_a_tint = alloc1!(tint_layout, va);
            sets.set_tmp_a_tint_stencil = alloc1!(tint_stencil_layout, va);
            shadow_sets[idx] = Some(sets);
        }
        if !pending.is_empty() {
            self.pending_set_frees.push((self.frame_no + 3, pending));
        }
        Ok((layer_sets, backdrop_sets, shadow_sets))
    }

    fn prepare_vertices(
        &mut self,
        commands: &[DrawCommand],
        fonts: &mut FontManager,
    ) -> GpuResult<PreparedScene> {
        self.stats.batches = 0;
        self.stats.tessellation_duration = Duration::ZERO;
        self.stats.vector_geometry_duration = Duration::ZERO;
        self.stats.vector_est_work = 0;
        self.stats.vector_coverage_duration = Duration::ZERO;
        self.frame_no += 1;
        self.process_retired_textures();
        self.spatial_trim_targets(0);
        self.spatial_trim_resources();
        self.spatial_process_retired();
        let mut quads = 0usize;
        let mut image_quads = 0usize;
        let mut vector_quads = 0usize;
        let mut clip_quads = 0usize;
        let mut blend_quads = 0usize;
        for (idx, command) in commands.iter().enumerate() {
            if !self.partial_keeps(idx) {
                continue;
            }
            match command {
                DrawCommand::Clear(_) | DrawCommand::FillRoundedRect { .. } => quads += 1,
                DrawCommand::DrawImage { .. } | DrawCommand::DrawSpatial { .. } => {
                    image_quads += 1;
                }
                DrawCommand::DrawPath {
                    path,
                    transform,
                    paint,
                } if paint.style == crate::core::PaintStyle::Fill
                    && paint.blend_mode == crate::core::BlendMode::SourceOver
                    && path_rect_logical(path, *transform, self.density).is_some() =>
                {
                    quads += 1;
                }
                DrawCommand::DrawPath { paint, .. } => {
                    vector_quads += 1;
                    if paint.blend_mode != crate::core::BlendMode::SourceOver {
                        blend_quads += 1;
                    }
                }
                DrawCommand::PushTransformedClip { .. } => clip_quads += 1,
                _ => {}
            }
        }
        self.ensure_vertex_capacity(quads * 4 * RECT_VERTEX_BYTES + RECT_VERTEX_BYTES)?;
        self.ensure_index_capacity(quads * 24 + 24)?;
        if image_quads > 0 {
            self.ensure_image_capacity(image_quads * 4 * 48 + 48, image_quads * 24 + 24)?;
        }
        if vector_quads > 0 {
            self.ensure_vector_capacity(vector_quads * 4 * 224 + 224, vector_quads * 24 + 24)?;
        }
        if clip_quads > 0 {
            self.ensure_clip_capacity(clip_quads * 4 * 8 + 32, clip_quads * 24 + 24)?;
        }
        self.vertices.clear();
        self.indices.clear();
        self.image_vertices.clear();
        self.image_indices.clear();
        self.text_vertices.clear();
        self.text_indices.clear();
        self.vector_vertices.clear();
        self.vector_indices.clear();
        self.clip_vertices.clear();
        self.clip_indices.clear();
        self.effect_vertices.clear();
        self.effect_indices.clear();
        self.vector_blend_vertices.clear();
        self.vector_blend_indices.clear();
        self.process_pending_set_frees();
        self.prepare_textures(commands)?;
        self.spatial_prepare_views(commands)?;
        let text = self.prepare_glyphs(commands, fonts)?;
        let (paths, shadow_masks, opacity_masks) = self.prepare_masks(commands)?;
        // Layer planning (pool acquisitions + bounds).
        // Offscreen execute waited the previous fence, so
        // every retirement is GPU-safe to reclaim now.
        if self.swapchain.is_none() {
            self.target_pool.sweep_all_retired();
        }
        let shadow_mask_sizes: Vec<Option<(u32, u32)>> = shadow_masks
            .iter()
            .map(|m| {
                m.as_ref()
                    .filter(|pp| pp.w > 0 && pp.h > 0)
                    .map(|pp| (pp.w, pp.h))
            })
            .collect();
        let mut plan = self.plan_scene(commands, &shadow_mask_sizes);
        if matches!(plan.unsupported, Some("LayerPoolExhausted")) {
            // Retained layers and targets of frames in flight can
            // hold the memory this scene needs. Wait for the GPU,
            // take all of it back and plan once more.
            self.idle();
            self.retained_layers.clear();
            self.target_pool.reclaim_all();
            plan = self.plan_scene(commands, &shadow_mask_sizes);
        }
        self.stats.targets_allocated = self.target_pool.allocated();
        self.stats.targets_reused = self.target_pool.reused();
        self.stats.target_bytes_peak = self
            .stats
            .target_bytes_peak
            .max(self.target_pool.total_bytes());
        if matches!(plan.unsupported, Some("LayerPoolExhausted")) {
            // REN-09: pool exhaustion must never silently omit
            // layer/backdrop/shadow content. Propagating leaves
            // Auto to its documented CPU fallback and strict GPU
            // to an explicit error; degenerate (oversize/depth)
            // layers keep their existing counted-drop behavior.
            self.stats.layer_alloc_failures += 1;
            return Err(GpuError::Unsupported(
                "render target pool exhausted during layer planning".to_string(),
            ));
        }
        // Effect/blend buffer capacities from the plan.
        self.ensure_effect_capacity(plan.effect_quads * 4 * 72 + 72, plan.effect_quads * 24 + 24)?;
        self.ensure_vector_blend_capacity(blend_quads * 4 * 244 + 244, blend_quads * 24 + 24)?;
        {
            let extra_vec = plan.shadows.iter().filter(|s| s.is_some()).count()
                + plan
                    .layers
                    .iter()
                    .flatten()
                    .filter(|lp| {
                        lp.mask_cmd.is_some_and(|mc| {
                            matches!(
                                opacity_masks.get(mc),
                                Some(Some(PreparedMask::Gradient(..)))
                            )
                        })
                    })
                    .count();
            if extra_vec > 0 {
                let total = vector_quads + extra_vec;
                self.ensure_vector_capacity(total * 4 * 224 + 224, total * 24 + 24)?;
            }
        }
        let (layer_sets, backdrop_sets, shadow_sets) =
            self.prepare_effect_sets(commands, &plan, &opacity_masks)?;
        Ok(PreparedScene {
            text,
            paths,
            layers: plan.layers,
            layer_sets,
            backdrops: plan.backdrops,
            backdrop_sets,
            shadows: plan.shadows,
            shadow_sets,
            shadow_masks,
            opacity_masks,
        })
    }

    /// Assigns pooled targets to the layers, backdrops and
    /// shadows of a scene.
    fn plan_scene(
        &mut self,
        commands: &[DrawCommand],
        shadow_mask_sizes: &[Option<(u32, u32)>],
    ) -> self::composition::planner::PlanOutput {
        let (rp_clear, rp_load, rp_text) = if self.swapchain.is_some() {
            let passes = self
                .passes_pool_present
                .as_ref()
                .expect("pool passes created at attach");
            (passes.clear, passes.load, passes.text)
        } else {
            (
                self.passes_off.clear,
                self.passes_off.load,
                self.passes_off.text,
            )
        };
        let params = self::composition::TargetCreateParams {
            ctx: &self.ctx,
            rp_clear,
            rp_load,
            rp_text,
            final_layout: if self.swapchain.is_some() {
                VK_IMAGE_LAYOUT_PRESENT_SRC_KHR
            } else {
                VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL
            },
            format: self.effect_pool_format,
            destroy_fb: self.destroy_framebuffer,
        };
        self::composition::planner::plan_layers(
            &mut self.target_pool,
            &mut self.retained_layers,
            &params,
            commands,
            self.density,
            self.logical,
            self.physical,
            self.frame_no,
            shadow_mask_sizes,
        )
    }

    /// Records one scene into `cmd` (already begun) against
    /// the given render pass/framebuffer/pipeline: timestamp
    /// reset+start, lazy renderpass begin on first draw,
    /// the command loop, end pass, timestamp end. Shared by
    /// the offscreen and native-present paths.
    #[allow(clippy::too_many_arguments, unused_assignments)]
    fn record_scene(
        &mut self,
        commands: &[DrawCommand],
        cmd: VkCommandBuffer,
        present_image: Option<usize>,
        query_pool: VkQueryPool,
        prepared: Option<&PreparedScene>,
    ) -> GpuResult<()> {
        let target = self.main_record_target(present_image);
        self.ts_labels.clear();
        self.ts_next = 2;
        self.ts_open = None;
        // SAFETY: cmd is in recording state (caller began
        // it); query pool owned by this backend.
        unsafe {
            if !query_pool.is_null() {
                self.ctx
                    .lib
                    .dev(&self.ctx.lib.cmd_reset_query_pool, "vkCmdResetQueryPool")?(
                    cmd, query_pool, 0, 64,
                );
                self.ctx
                    .lib
                    .dev(&self.ctx.lib.cmd_write_timestamp, "vkCmdWriteTimestamp")?(
                    cmd,
                    VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT,
                    query_pool,
                    0,
                );
            }
        }
        // Before any 2D pass: the views are sampled inside them.
        self.spatial_record_views(cmd)?;
        self.record_into(cmd, &target, commands, 0, prepared, query_pool, true, 0)
    }

    /// Builds the recording target for the main surface
    /// (offscreen image or the acquired swapchain image).
    fn main_record_target(&self, present_image: Option<usize>) -> self::composition::RecordTarget {
        match present_image {
            None => self::composition::RecordTarget {
                rp_clear: self.passes_off.clear,
                rp_load: self.passes_off.load,
                rp_text: self.passes_off.text,
                fb_clear: self.framebuffers_off[0],
                fb_load: self.framebuffers_off[1],
                fb_text: self.framebuffers_off[2],
                color_image: self
                    .color_image
                    .as_ref()
                    .map_or(VK_NULL_HANDLE, |img| img.image),
                scratch_image: self
                    .scratch_off
                    .as_ref()
                    .map_or(VK_NULL_HANDLE, |img| img.image),
                input_view: self
                    .scratch_off
                    .as_ref()
                    .map_or(VK_NULL_HANDLE, |img| img.view),
                scratch_owner: self::composition::ScratchOwner::OffscreenMain,
                final_layout: VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                origin_x: 0,
                origin_y: 0,
                width: self.physical.0 as u32,
                height: self.physical.1 as u32,
                is_layer: false,
                rect_pipeline: self.pipeline.pipeline,
            },
            Some(image_index) => {
                let passes = self.passes_present.as_ref().expect("present passes");
                let sc = self.swapchain.as_ref().expect("present path");
                if let Some(persistent) = &self.persistent {
                    // Render into the persistent target; the
                    // acquired swapchain image only receives
                    // the final copy (06C.5). Partial frames
                    // force the LOAD passes so clean regions
                    // keep their previous contents.
                    let partial = self.partial_logical_clip.is_some() && self.persistent_valid;
                    return self::composition::RecordTarget {
                        rp_clear: if partial { passes.load } else { passes.clear },
                        rp_load: passes.load,
                        rp_text: passes.text,
                        fb_clear: if partial {
                            persistent.fb_load
                        } else {
                            persistent.fb_clear
                        },
                        fb_load: persistent.fb_load,
                        fb_text: persistent.fb_text,
                        color_image: persistent.color.image,
                        scratch_image: persistent
                            .text_scratch
                            .as_ref()
                            .map_or(VK_NULL_HANDLE, |image| image.image),
                        input_view: persistent
                            .text_scratch
                            .as_ref()
                            .map_or(VK_NULL_HANDLE, |image| image.view),
                        scratch_owner: self::composition::ScratchOwner::PresentMain,
                        final_layout: VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
                        origin_x: 0,
                        origin_y: 0,
                        width: persistent.extent.0,
                        height: persistent.extent.1,
                        is_layer: false,
                        rect_pipeline: self.present_pipeline_handle(),
                    };
                }
                self::composition::RecordTarget {
                    rp_clear: passes.clear,
                    rp_load: passes.load,
                    rp_text: passes.text,
                    fb_clear: sc.framebuffers[image_index][0],
                    fb_load: sc.framebuffers[image_index][1],
                    fb_text: self
                        .present_text_fbs
                        .get(image_index)
                        .copied()
                        .unwrap_or(VK_NULL_HANDLE),
                    color_image: sc.images[image_index],
                    scratch_image: self
                        .scratch_present
                        .as_ref()
                        .map_or(VK_NULL_HANDLE, |img| img.image),
                    input_view: self
                        .scratch_present
                        .as_ref()
                        .map_or(VK_NULL_HANDLE, |img| img.view),
                    scratch_owner: self::composition::ScratchOwner::PresentMain,
                    final_layout: VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
                    origin_x: 0,
                    origin_y: 0,
                    width: self.physical.0 as u32,
                    height: self.physical.1 as u32,
                    is_layer: false,
                    rect_pipeline: self.present_pipeline_handle(),
                }
            }
        }
    }

    /// Builds the recording target for one pooled layer.
    fn layer_record_target(
        &self,
        plan: &self::composition::LayerPlan,
    ) -> self::composition::RecordTarget {
        let entry = self.target_pool.get(plan.entry);
        self::composition::RecordTarget {
            rp_clear: entry.rp_clear,
            rp_load: entry.rp_load,
            rp_text: entry.rp_text,
            fb_clear: entry.fb_clear,
            fb_load: entry.fb_load,
            fb_text: entry.fb_text,
            color_image: entry.color.image,
            scratch_image: entry.scratch.image,
            input_view: entry.scratch.view,
            scratch_owner: self::composition::ScratchOwner::Pool(plan.entry),
            final_layout: entry.final_layout,
            origin_x: plan.origin_x as i32,
            origin_y: plan.origin_y as i32,
            width: plan.width,
            height: plan.height,
            is_layer: true,
            rect_pipeline: if self.swapchain.is_some() {
                self.present_pipeline_handle()
            } else {
                self.pipeline.pipeline
            },
        }
    }

    #[allow(clippy::too_many_arguments, unused_assignments)]
    fn record_into(
        &mut self,
        cmd: VkCommandBuffer,
        target: &self::composition::RecordTarget,
        commands: &[DrawCommand],
        base: usize,
        prepared: Option<&PreparedScene>,
        query_pool: VkQueryPool,
        top_level: bool,
        depth: usize,
    ) -> GpuResult<()> {
        // SAFETY: cmd is in recording state (caller began it);
        // handles belong to this backend's context. Segment
        // state machine: A instances (subpass 0, clear first
        // then load) carry rects/images/vector; B segments
        // (text render pass subpass 1) carry text runs and
        // advanced-blend paths so gamma/blend math can read
        // the destination snapshot — order is strictly
        // preserved across switches. Layers recurse into
        // pooled targets with their own stencil state.
        unsafe {
            let rp_clear = target.rp_clear;
            let rp_load = target.rp_load;
            let rp_text = target.rp_text;
            let fb_clear = target.fb_clear;
            let fb_load = target.fb_load;
            let fb_text = target.fb_text;
            let rect_pipeline = target.rect_pipeline;
            let input_view = target.input_view;
            let tw = target.width;
            let th = target.height;
            let (text_pipeline_handle, text_layout_h) = self
                .text_pipeline
                .as_ref()
                .map_or((VK_NULL_HANDLE, VK_NULL_HANDLE), |pipe| {
                    (pipe.pipeline, pipe.layout)
                });
            let vector_pipeline_handle = self
                .vector_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.pipeline);
            let vector_layout_h = self
                .vector_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.layout);
            let rect_stencil_h = self
                .rect_stencil_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.pipeline);
            let image_stencil_h = self
                .image_stencil_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.pipeline);
            let image_stencil_layout = self
                .image_stencil_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.layout);
            let text_stencil_h = self
                .text_stencil_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.pipeline);
            let text_stencil_layout = self
                .text_stencil_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.layout);
            let vector_stencil_h = self
                .vector_stencil_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.pipeline);
            let vector_stencil_layout = self
                .vector_stencil_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.layout);
            let vector_blend_h = self
                .vector_blend_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.pipeline);
            let vector_blend_layout = self
                .vector_blend_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.layout);
            let vector_blend_stencil_h = self
                .vector_blend_stencil_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.pipeline);
            let vector_blend_stencil_layout = self
                .vector_blend_stencil_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.layout);
            let clip_inc_h = self
                .clip_inc_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.pipeline);
            let clip_dec_h = self
                .clip_dec_pipeline
                .as_ref()
                .map_or(VK_NULL_HANDLE, |pipe| pipe.pipeline);
            let saved_rec = (
                self.rec_origin_x,
                self.rec_origin_y,
                self.rec_width,
                self.rec_height,
            );
            self.rec_origin_x = target.origin_x;
            self.rec_origin_y = target.origin_y;
            self.rec_width = tw;
            self.rec_height = th;
            let mut clear_color = self.background;
            let mut started = false;
            let mut in_text = false;
            // Bounds of the text drawn since the last snapshot.
            let mut segment_text: Vec<[f32; 4]> = Vec::new();
            let mut b_kind: Option<BKind> = None;
            // Global command index through which the loop
            // is inside a just-recorded layer range (the
            // parent loop must not re-execute layer content).
            let mut skip_until: i64 = -1;
            let mut first_instance = true;
            let mut image_bound = false;
            let mut vector_bound = false;
            // Transformed-clip (stencil) state for this
            // recording: nesting depth plus the entry stack
            // mirroring the backend axis clip stack.
            let mut clip_depth: u32 = 0;
            let mut clip_entries: Vec<ClipEntry> = Vec::new();
            let mut clip_bound = false;
            let mut rect_stencil_bound = false;

            macro_rules! begin_a {
                () => {
                    if !started && !in_text {
                        let (rp, fb) = if first_instance {
                            (rp_clear, fb_clear)
                        } else {
                            (rp_load, fb_load)
                        };
                        let clear_vals = [
                            VkClearValue {
                                color: VkClearColorValueF32 {
                                    float32: if target.is_layer {
                                        [0.0; 4]
                                    } else {
                                        color_to_f32(clear_color)
                                    },
                                },
                            },
                            VkClearValue {
                                color: VkClearColorValueF32 { float32: [0.0; 4] },
                            },
                        ];
                        let begin_info = VkRenderPassBeginInfo {
                            s_type: VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO,
                            p_next: std::ptr::null(),
                            render_pass: rp,
                            framebuffer: fb,
                            render_area: VkRect2D {
                                offset: VkOffset2D { x: 0, y: 0 },
                                extent: VkExtent2D {
                                    width: tw,
                                    height: th,
                                },
                            },
                            clear_value_count: if first_instance { 2 } else { 0 },
                            p_clear_values: if first_instance {
                                clear_vals.as_ptr()
                            } else {
                                std::ptr::null()
                            },
                        };
                        self.ctx
                            .lib
                            .dev(&self.ctx.lib.cmd_begin_render_pass, "vkCmdBeginRenderPass")?(
                            cmd,
                            &begin_info,
                            VK_SUBPASS_CONTENTS_INLINE,
                        );
                        self.ctx
                            .lib
                            .dev(&self.ctx.lib.cmd_bind_pipeline, "vkCmdBindPipeline")?(
                            cmd,
                            VK_PIPELINE_BIND_POINT_GRAPHICS,
                            if clip_depth > 0 {
                                rect_stencil_h
                            } else {
                                rect_pipeline
                            },
                        );
                        rect_stencil_bound = clip_depth > 0;
                        if clip_depth > 0 {
                            self.ctx.lib.dev(
                                &self.ctx.lib.cmd_set_stencil_reference,
                                "vkCmdSetStencilReference",
                            )?(cmd, VK_STENCIL_FACE_FRONT_AND_BACK_BIT, clip_depth);
                        }
                        let viewport = VkViewport {
                            x: 0.0,
                            y: 0.0,
                            width: tw as f32,
                            height: th as f32,
                            min_depth: 0.0,
                            max_depth: 1.0,
                        };
                        self.ctx
                            .lib
                            .dev(&self.ctx.lib.cmd_set_viewport, "vkCmdSetViewport")?(
                            cmd, 0, 1, &viewport,
                        );
                        let index_buffer =
                            self.index_buffer.as_ref().expect("capacity ensured").buffer;
                        self.ctx
                            .lib
                            .dev(&self.ctx.lib.cmd_bind_index_buffer, "vkCmdBindIndexBuffer")?(
                            cmd,
                            index_buffer,
                            0,
                            VK_INDEX_TYPE_UINT32,
                        );
                        let vertex_buffer = self
                            .vertex_buffer
                            .as_ref()
                            .expect("capacity ensured")
                            .buffer;
                        let zero_offset: VkDeviceSize = 0;
                        self.ctx.lib.dev(
                            &self.ctx.lib.cmd_bind_vertex_buffers,
                            "vkCmdBindVertexBuffers",
                        )?(cmd, 0, 1, &vertex_buffer, &zero_offset);
                        started = true;
                        first_instance = false;
                        // Fresh A instance binds the rect
                        // pipeline; other pipelines unbind.
                        image_bound = false;
                        vector_bound = false;
                        clip_bound = false;
                    }
                };
            }
            macro_rules! end_pass {
                () => {{
                    self.ctx
                        .lib
                        .dev(&self.ctx.lib.cmd_end_render_pass, "vkCmdEndRenderPass")?(cmd);
                    started = false;
                    in_text = false;
                }};
            }
            // Rect batching state (flush on scissor change).
            let mut batch_scissor: Option<VkRect2D> = None;
            let mut batch_first: u32 = 0;
            let mut batch_count: u32 = 0;
            macro_rules! flush_batch {
                () => {
                    if batch_count > 0 {
                        let scissor = batch_scissor.expect("batch scissor");
                        self.ctx
                            .lib
                            .dev(&self.ctx.lib.cmd_set_scissor, "vkCmdSetScissor")?(
                            cmd, 0, 1, &scissor,
                        );
                        if rect_stencil_bound {
                            self.ctx.lib.dev(
                                &self.ctx.lib.cmd_set_stencil_reference,
                                "vkCmdSetStencilReference",
                            )?(cmd, VK_STENCIL_FACE_FRONT_AND_BACK_BIT, clip_depth);
                        }
                        self.ctx
                            .lib
                            .dev(&self.ctx.lib.cmd_draw_indexed, "vkCmdDrawIndexed")?(
                            cmd,
                            batch_count,
                            1,
                            batch_first,
                            0,
                            0,
                        );
                        self.stats.draw_calls += 1;
                        self.stats.batches += 1;
                        batch_count = 0;
                        batch_scissor = None;
                    }
                };
            }
            macro_rules! append_batched {
                ($rect:expr, $grad:expr, $radius:expr) => {{
                    begin_a!();
                    if image_bound || vector_bound || clip_bound {
                        flush_batch!();
                        self.ctx
                            .lib
                            .dev(&self.ctx.lib.cmd_bind_pipeline, "vkCmdBindPipeline")?(
                            cmd,
                            VK_PIPELINE_BIND_POINT_GRAPHICS,
                            if clip_depth > 0 {
                                rect_stencil_h
                            } else {
                                rect_pipeline
                            },
                        );
                        rect_stencil_bound = clip_depth > 0;
                        image_bound = false;
                        vector_bound = false;
                        clip_bound = false;
                        // Other pipelines (image/vector/clip)
                        // bound their own buffers; restore the
                        // rect buffers for the batched draws.
                        let index_buffer =
                            self.index_buffer.as_ref().expect("capacity ensured").buffer;
                        self.ctx
                            .lib
                            .dev(&self.ctx.lib.cmd_bind_index_buffer, "vkCmdBindIndexBuffer")?(
                            cmd,
                            index_buffer,
                            0,
                            VK_INDEX_TYPE_UINT32,
                        );
                        let vertex_buffer = self
                            .vertex_buffer
                            .as_ref()
                            .expect("capacity ensured")
                            .buffer;
                        let zero_offset: VkDeviceSize = 0;
                        self.ctx.lib.dev(
                            &self.ctx.lib.cmd_bind_vertex_buffers,
                            "vkCmdBindVertexBuffers",
                        )?(cmd, 0, 1, &vertex_buffer, &zero_offset);
                    }
                    let scissor = self.effective_scissor();
                    if batch_count > 0 && batch_scissor != Some(scissor) {
                        flush_batch!();
                    }
                    if batch_count == 0 {
                        batch_scissor = Some(scissor);
                        batch_first = self.indices.len() as u32;
                    }
                    self.append_rect($rect, &$grad, $radius);
                    batch_count += 6;
                }};
            }

            macro_rules! draw_clip_writer {
                ($pipe:expr, $first:expr) => {{
                    self.ctx
                        .lib
                        .dev(&self.ctx.lib.cmd_bind_pipeline, "vkCmdBindPipeline")?(
                        cmd,
                        VK_PIPELINE_BIND_POINT_GRAPHICS,
                        $pipe,
                    );
                    let vertex_buffer = self
                        .clip_vertex_buffer
                        .as_ref()
                        .expect("capacity ensured")
                        .buffer;
                    let zero_offset: VkDeviceSize = 0;
                    self.ctx.lib.dev(
                        &self.ctx.lib.cmd_bind_vertex_buffers,
                        "vkCmdBindVertexBuffers",
                    )?(cmd, 0, 1, &vertex_buffer, &zero_offset);
                    let index_buffer = self
                        .clip_index_buffer
                        .as_ref()
                        .expect("capacity ensured")
                        .buffer;
                    self.ctx
                        .lib
                        .dev(&self.ctx.lib.cmd_bind_index_buffer, "vkCmdBindIndexBuffer")?(
                        cmd,
                        index_buffer,
                        0,
                        VK_INDEX_TYPE_UINT32,
                    );
                    let full = VkRect2D {
                        offset: VkOffset2D { x: 0, y: 0 },
                        extent: VkExtent2D {
                            width: tw,
                            height: th,
                        },
                    };
                    self.ctx
                        .lib
                        .dev(&self.ctx.lib.cmd_set_scissor, "vkCmdSetScissor")?(
                        cmd, 0, 1, &full
                    );
                    self.ctx
                        .lib
                        .dev(&self.ctx.lib.cmd_draw_indexed, "vkCmdDrawIndexed")?(
                        cmd, 6, 1, $first, 0, 0,
                    );
                }};
            }

            for (local_idx, command) in commands.iter().enumerate() {
                let cmd_idx = base + local_idx;
                if (cmd_idx as i64) <= skip_until {
                    continue;
                }
                if !self.partial_keeps(cmd_idx) {
                    continue;
                }
                let was_text = in_text;
                let b_continues = in_text
                    && ((b_kind == Some(BKind::Text)
                        && matches!(command, DrawCommand::DrawText { .. }))
                        || (b_kind == Some(BKind::VectorBlend)
                            && matches!(
                                command,
                                DrawCommand::DrawPath { paint, .. }
                                    if paint.blend_mode != crate::core::BlendMode::SourceOver
                            )));
                if in_text && !b_continues {
                    end_pass!();
                    b_kind = None;
                }
                match command {
                    DrawCommand::Clear(color) => {
                        clear_color = *color;
                        if started || was_text {
                            append_batched!(
                                Rect::new(0.0, 0.0, self.logical.0 as f32, self.logical.1 as f32),
                                pack_vertical(*color, *color, 255),
                                0.0
                            );
                        }
                    }
                    DrawCommand::FillRoundedRect { rect, top, bottom } => {
                        let logical = Rect::new(
                            rect.x as f32,
                            rect.y as f32,
                            rect.width as f32,
                            rect.height as f32,
                        );
                        append_batched!(
                            logical,
                            pack_vertical(*top, *bottom, 255),
                            rect.radius as f32
                        );
                    }
                    DrawCommand::PushClip(clip) => {
                        self.clip_stack.push(*clip);
                        clip_entries.push(ClipEntry::Axis);
                    }
                    DrawCommand::PushTransformedClip { rect, transform } => {
                        flush_batch!();
                        begin_a!();
                        let bounds = transform.map_rect(*rect);
                        self.clip_stack.push(Clip {
                            left: bounds.x.floor().max(0.0) as usize,
                            top: bounds.y.floor().max(0.0) as usize,
                            right: bounds.right().ceil().max(0.0) as usize,
                            bottom: bounds.bottom().ceil().max(0.0) as usize,
                        });
                        if clip_inc_h.is_null() {
                            // No writer pipeline (creation
                            // failed earlier): degrade to the
                            // axis bounds above and say so.
                            self.unsupported("TransformedClip");
                            clip_entries.push(ClipEntry::Axis);
                        } else {
                            let density = if self.density > 0.0 {
                                self.density
                            } else {
                                1.0
                            };
                            let mut corners = [(0.0f32, 0.0f32); 4];
                            let raw = [
                                (rect.x, rect.y),
                                (rect.x + rect.width, rect.y),
                                (rect.x + rect.width, rect.y + rect.height),
                                (rect.x, rect.y + rect.height),
                            ];
                            for (i, (lx, ly)) in raw.iter().enumerate() {
                                let p = transform.map_point(Point::new(*lx, *ly));
                                corners[i] =
                                    (self.rec_ndc_x(p.x * density), self.rec_ndc_y(p.y * density));
                            }
                            let first = self.append_clip_quad(corners);
                            draw_clip_writer!(clip_inc_h, first);
                            clip_depth += 1;
                            clip_bound = true;
                            image_bound = false;
                            vector_bound = false;
                            clip_entries.push(ClipEntry::Transformed { first_index: first });
                        }
                    }
                    DrawCommand::PopClip => {
                        self.clip_stack.pop();
                        if let Some(ClipEntry::Transformed { first_index }) = clip_entries.pop() {
                            flush_batch!();
                            begin_a!();
                            if !clip_dec_h.is_null() {
                                draw_clip_writer!(clip_dec_h, first_index);
                            }
                            clip_depth = clip_depth.saturating_sub(1);
                            clip_bound = true;
                            image_bound = false;
                            vector_bound = false;
                        }
                    }
                    DrawCommand::DrawShadow { rect, depth } => {
                        let mut shadow_drawn = false;
                        if target.is_layer {
                            let plan = prepared
                                .and_then(|scene| scene.shadows.get(cmd_idx))
                                .and_then(|plan| plan.as_ref())
                                .copied();
                            let pp = prepared
                                .and_then(|scene| scene.shadow_masks.get(cmd_idx))
                                .and_then(|pp| pp.as_ref())
                                .copied();
                            let sets = prepared
                                .and_then(|scene| scene.shadow_sets.get(cmd_idx))
                                .and_then(|sets| sets.as_ref())
                                .copied();
                            match (plan, pp, sets) {
                                (Some(sp), Some(pp), Some(sets)) if pp.w > 0 && pp.h > 0 => {
                                    flush_batch!();
                                    if in_text {
                                        end_pass!();
                                        b_kind = None;
                                    }
                                    self.ts_begin(cmd, query_pool, self::effects::TS_SHADOW);
                                    self.draw_shadow_silhouette(cmd, sp.tmp_a, &pp)?;
                                    self.blur_passes(
                                        cmd,
                                        sp.tmp_a,
                                        sp.tmp_b,
                                        sets.set_tmp_a_blur,
                                        sets.set_tmp_b_blur,
                                        sp.sigma_phys,
                                    )?;
                                    self.ensure_entry_sampled(cmd, sp.tmp_a)?;
                                    begin_a!();
                                    let stencil = clip_depth > 0;
                                    let pipe = if stencil {
                                        self.tint_stencil_pipeline.as_ref()
                                    } else {
                                        self.tint_pipeline.as_ref()
                                    }
                                    .expect("created in new");
                                    self.bind_pipeline_only(cmd, pipe.pipeline)?;
                                    if stencil {
                                        self.ctx.lib.dev(
                                            &self.ctx.lib.cmd_set_stencil_reference,
                                            "vkCmdSetStencilReference",
                                        )?(
                                            cmd, VK_STENCIL_FACE_FRONT_AND_BACK_BIT, clip_depth
                                        );
                                    }
                                    let set = if stencil {
                                        sets.set_tmp_a_tint_stencil
                                    } else {
                                        sets.set_tmp_a_tint
                                    };
                                    self.bind_set_only(cmd, pipe.layout, set)?;
                                    self.bind_effect_buffers(cmd)?;
                                    let scissor = self.effective_scissor();
                                    self.ctx
                                        .lib
                                        .dev(&self.ctx.lib.cmd_set_scissor, "vkCmdSetScissor")?(
                                        cmd, 0, 1, &scissor,
                                    );
                                    let tint =
                                        crate::core::ColorA::new(0, 15, 11, 200).premultiplied();
                                    let ndc = Self::dev_rect_ndc(
                                        target,
                                        pp.x as f32,
                                        pp.y as f32,
                                        pp.w as f32,
                                        pp.h as f32,
                                    );
                                    let first = self.append_effect_quad(
                                        ndc,
                                        Self::FULL_UV,
                                        Self::ZERO_LOGICAL,
                                        [0.0; 4],
                                        [0.0; 4],
                                        [
                                            f32::from(tint.r) / 255.0,
                                            f32::from(tint.g) / 255.0,
                                            f32::from(tint.b) / 255.0,
                                            f32::from(tint.a) / 255.0,
                                        ],
                                    );
                                    self.draw_quad(cmd, first)?;
                                    self.stats.draw_calls += 1;
                                    self.stats.effect_passes += 1;
                                    self.ts_end(cmd, query_pool);
                                    image_bound = false;
                                    vector_bound = false;
                                    clip_bound = true;
                                    shadow_drawn = true;
                                }
                                _ => {}
                            }
                        } else {
                            // Analytic elevation shadow (Painter::shadow
                            // semantics on the opaque main surface).
                            flush_batch!();
                            begin_a!();
                            self.ts_begin(cmd, query_pool, self::effects::TS_SHADOW);
                            let stencil = clip_depth > 0;
                            let pipe = if stencil {
                                self.shadow_analytic_stencil_pipeline.as_ref()
                            } else {
                                self.shadow_analytic_pipeline.as_ref()
                            }
                            .expect("created in new");
                            self.bind_pipeline_only(cmd, pipe.pipeline)?;
                            if stencil {
                                self.ctx.lib.dev(
                                    &self.ctx.lib.cmd_set_stencil_reference,
                                    "vkCmdSetStencilReference",
                                )?(
                                    cmd, VK_STENCIL_FACE_FRONT_AND_BACK_BIT, clip_depth
                                );
                            }
                            self.bind_effect_buffers(cmd)?;
                            let scissor = self.effective_scissor();
                            self.ctx
                                .lib
                                .dev(&self.ctx.lib.cmd_set_scissor, "vkCmdSetScissor")?(
                                cmd, 0, 1, &scissor,
                            );
                            let density = self.density;
                            let x = scaled_coord(rect.x, density);
                            let y = scaled_coord(rect.y, density);
                            let w = scaled_size(rect.width, density);
                            let h = scaled_size(rect.height, density);
                            let radius = scaled_size(rect.radius, density);
                            let offset = scaled_size(usize::from(*depth), density);
                            let spread = offset.saturating_mul(2);
                            let area_left = (x - spread as i128).max(scissor.offset.x as i128);
                            let area_top =
                                (y + offset as i128 - spread as i128).max(scissor.offset.y as i128);
                            let area_right = (x + w as i128 + spread as i128)
                                .min(scissor.offset.x as i128 + scissor.extent.width as i128);
                            let area_bottom = (y + h as i128 + spread as i128)
                                .min(scissor.offset.y as i128 + scissor.extent.height as i128);
                            if area_right > area_left && area_bottom > area_top {
                                let left_edge =
                                    (x + radius as i128).clamp(area_left, area_right) as f32;
                                let right_edge = (x + w as i128 - radius as i128)
                                    .clamp(area_left, area_right)
                                    as f32;
                                let ndc = Self::dev_rect_ndc(
                                    target,
                                    area_left as f32,
                                    area_top as f32,
                                    (area_right - area_left) as f32,
                                    (area_bottom - area_top) as f32,
                                );
                                let logical = [
                                    (area_left as f32, area_top as f32),
                                    (area_right as f32, area_top as f32),
                                    (area_right as f32, area_bottom as f32),
                                    (area_left as f32, area_bottom as f32),
                                ];
                                let peak = 24.0 + f32::from((*depth).min(16)) * 3.0;
                                let first = self.append_effect_quad(
                                    ndc,
                                    [
                                        (left_edge, right_edge),
                                        (left_edge, right_edge),
                                        (left_edge, right_edge),
                                        (left_edge, right_edge),
                                    ],
                                    logical,
                                    [x as f32, y as f32, w as f32, h as f32],
                                    [radius as f32, offset as f32, spread as f32, peak],
                                    [0.0, 15.0 / 255.0, 11.0 / 255.0, 1.0],
                                );
                                self.draw_quad(cmd, first)?;
                                self.stats.draw_calls += 1;
                                shadow_drawn = true;
                            }
                            self.ts_end(cmd, query_pool);
                            image_bound = false;
                            vector_bound = false;
                            clip_bound = true;
                        }
                        if !shadow_drawn {
                            self.unsupported("DrawShadow");
                        }
                    }
                    DrawCommand::DrawImage { .. } | DrawCommand::DrawSpatial { .. } => {
                        let (sets, quad) = match command {
                            DrawCommand::DrawImage {
                                image,
                                rect,
                                opacity,
                                transform,
                            } => (
                                self.texture_cache.peek_sets(&texture_key(image)),
                                ImageQuad {
                                    rect: *rect,
                                    uv: cover_uv(
                                        rect.width as f32,
                                        rect.height as f32,
                                        image.width as f32,
                                        image.height as f32,
                                    ),
                                    opacity: f32::from(*opacity) / 255.0,
                                    transform: *transform,
                                },
                            ),
                            DrawCommand::DrawSpatial {
                                content,
                                rect,
                                transform,
                            } => {
                                // Off screen, or already reported.
                                let Some(set) = self.spatial_view_set(content, rect) else {
                                    continue;
                                };
                                (
                                    Some((set, set)),
                                    ImageQuad {
                                        rect: *rect,
                                        uv: ([0.0; 2], [1.0; 2]),
                                        // Premultiplied (see image.frag).
                                        opacity: -1.0,
                                        transform: *transform,
                                    },
                                )
                            }
                            _ => unreachable!("matched above"),
                        };
                        flush_batch!();
                        begin_a!();
                        let (image_pipeline_handle, image_layout) = if clip_depth > 0 {
                            (image_stencil_h, image_stencil_layout)
                        } else {
                            (
                                self.image_pipeline
                                    .as_ref()
                                    .map_or(VK_NULL_HANDLE, |pipe| pipe.pipeline),
                                self.image_pipeline
                                    .as_ref()
                                    .map_or(VK_NULL_HANDLE, |pipe| pipe.layout),
                            )
                        };
                        if !image_pipeline_handle.is_null() {
                            match sets {
                                Some((plain_set, stencil_set)) => {
                                    let set = if clip_depth > 0 {
                                        stencil_set
                                    } else {
                                        plain_set
                                    };
                                    if set.is_null() {
                                        self.unsupported("DrawImage");
                                    } else {
                                        if !image_bound || clip_bound {
                                            self.ctx.lib.dev(
                                                &self.ctx.lib.cmd_bind_pipeline,
                                                "vkCmdBindPipeline",
                                            )?(
                                                cmd,
                                                VK_PIPELINE_BIND_POINT_GRAPHICS,
                                                image_pipeline_handle,
                                            );
                                            if clip_depth > 0 {
                                                self.ctx.lib.dev(
                                                    &self.ctx.lib.cmd_set_stencil_reference,
                                                    "vkCmdSetStencilReference",
                                                )?(
                                                    cmd,
                                                    VK_STENCIL_FACE_FRONT_AND_BACK_BIT,
                                                    clip_depth,
                                                );
                                            }
                                            image_bound = true;
                                            vector_bound = false;
                                            clip_bound = false;
                                        }
                                        self.draw_image_quad(cmd, &quad, set, image_layout)?;
                                    }
                                }
                                None => self.unsupported("DrawImage"),
                            }
                        } else {
                            self.unsupported("DrawImage");
                        }
                    }
                    DrawCommand::DrawText { .. } => {
                        flush_batch!();
                        let run = prepared
                            .and_then(|scene| scene.text.get(cmd_idx))
                            .and_then(|run| run.as_ref());
                        match run {
                            Some(run) if !text_pipeline_handle.is_null() && !fb_text.is_null() => {
                                // A snapshot holds nothing of the
                                // runs drawn since, so text over
                                // other text needs a new one.
                                let over_text = segment_text.iter().any(|other: &[f32; 4]| {
                                    run.bounds[0] < other[2]
                                        && other[0] < run.bounds[2]
                                        && run.bounds[1] < other[3]
                                        && other[1] < run.bounds[3]
                                });
                                if !in_text || over_text {
                                    segment_text.clear();
                                    // The snapshot is a copy, so no
                                    // pass may be open, not even the
                                    // one of the text it goes over.
                                    if started || in_text {
                                        end_pass!();
                                    } else if first_instance {
                                        begin_a!();
                                        end_pass!();
                                    }
                                    // Snapshot the target into
                                    // the scratch (input
                                    // attachment source) before
                                    // blending into the target.
                                    {
                                        let layout = self.scratch_layout_of(target);
                                        let new_layout = self.snapshot_segment(
                                            cmd,
                                            target.color_image,
                                            target.final_layout,
                                            target.scratch_image,
                                            layout,
                                            (tw, th),
                                        )?;
                                        self.store_scratch_layout(target, new_layout);
                                    }
                                    let begin_info = VkRenderPassBeginInfo {
                                        s_type: VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO,
                                        p_next: std::ptr::null(),
                                        render_pass: rp_text,
                                        framebuffer: fb_text,
                                        render_area: VkRect2D {
                                            offset: VkOffset2D { x: 0, y: 0 },
                                            extent: VkExtent2D {
                                                width: tw,
                                                height: th,
                                            },
                                        },
                                        clear_value_count: 0,
                                        p_clear_values: std::ptr::null(),
                                    };
                                    self.ctx.lib.dev(
                                        &self.ctx.lib.cmd_begin_render_pass,
                                        "vkCmdBeginRenderPass",
                                    )?(
                                        cmd, &begin_info, VK_SUBPASS_CONTENTS_INLINE
                                    );
                                    self.ctx
                                        .lib
                                        .dev(&self.ctx.lib.cmd_next_subpass, "vkCmdNextSubpass")?(
                                        cmd,
                                        VK_SUBPASS_CONTENTS_INLINE,
                                    );
                                    self.ctx.lib.dev(
                                        &self.ctx.lib.cmd_bind_pipeline,
                                        "vkCmdBindPipeline",
                                    )?(
                                        cmd,
                                        VK_PIPELINE_BIND_POINT_GRAPHICS,
                                        if clip_depth > 0 {
                                            text_stencil_h
                                        } else {
                                            text_pipeline_handle
                                        },
                                    );
                                    if clip_depth > 0 {
                                        self.ctx.lib.dev(
                                            &self.ctx.lib.cmd_set_stencil_reference,
                                            "vkCmdSetStencilReference",
                                        )?(
                                            cmd, VK_STENCIL_FACE_FRONT_AND_BACK_BIT, clip_depth
                                        );
                                    }
                                    let viewport = VkViewport {
                                        x: 0.0,
                                        y: 0.0,
                                        width: tw as f32,
                                        height: th as f32,
                                        min_depth: 0.0,
                                        max_depth: 1.0,
                                    };
                                    self.ctx
                                        .lib
                                        .dev(&self.ctx.lib.cmd_set_viewport, "vkCmdSetViewport")?(
                                        cmd, 0, 1, &viewport,
                                    );
                                    let scissor = self.effective_scissor();
                                    self.ctx
                                        .lib
                                        .dev(&self.ctx.lib.cmd_set_scissor, "vkCmdSetScissor")?(
                                        cmd, 0, 1, &scissor,
                                    );
                                    let vertex_buffer = self
                                        .text_vertex_buffer
                                        .as_ref()
                                        .expect("capacity ensured")
                                        .buffer;
                                    let zero_offset: VkDeviceSize = 0;
                                    self.ctx.lib.dev(
                                        &self.ctx.lib.cmd_bind_vertex_buffers,
                                        "vkCmdBindVertexBuffers",
                                    )?(
                                        cmd, 0, 1, &vertex_buffer, &zero_offset
                                    );
                                    let index_buffer = self
                                        .text_index_buffer
                                        .as_ref()
                                        .expect("capacity ensured")
                                        .buffer;
                                    self.ctx.lib.dev(
                                        &self.ctx.lib.cmd_bind_index_buffer,
                                        "vkCmdBindIndexBuffer",
                                    )?(
                                        cmd, index_buffer, 0, VK_INDEX_TYPE_UINT32
                                    );
                                    in_text = true;
                                    b_kind = Some(BKind::Text);
                                }
                                segment_text.push(run.bounds);
                                self.draw_text_run(
                                    cmd,
                                    run,
                                    if clip_depth > 0 {
                                        text_stencil_layout
                                    } else {
                                        text_layout_h
                                    },
                                    input_view,
                                    clip_depth > 0,
                                    target.is_layer,
                                )?;
                            }
                            _ => self.unsupported("DrawText"),
                        }
                    }
                    DrawCommand::DrawPath {
                        path,
                        transform,
                        paint,
                    } => {
                        if paint.blend_mode != crate::core::BlendMode::SourceOver {
                            // Advanced blend: B-segment with the
                            // destination snapshot (input
                            // attachment), like text.
                            flush_batch!();
                            let prepared_path = prepared
                                .and_then(|scene| scene.paths.get(cmd_idx))
                                .and_then(|path| path.as_ref());
                            let mut drawn = false;
                            if let Some(pp) = prepared_path
                                && !vector_blend_h.is_null()
                            {
                                if pp.w == 0 || pp.h == 0 {
                                    drawn = true;
                                } else if let Some(grad) = pack_gradient(paint, *transform) {
                                    // One snapshot per blend draw: consecutive
                                    // blend draws must read the destination
                                    // updated by previous draws (no stale reads).
                                    if in_text {
                                        end_pass!();
                                        b_kind = None;
                                    }
                                    {
                                        if started {
                                            end_pass!();
                                        } else if first_instance {
                                            begin_a!();
                                            end_pass!();
                                        }
                                        {
                                            let layout = self.scratch_layout_of(target);
                                            let new_layout = self.snapshot_segment(
                                                cmd,
                                                target.color_image,
                                                target.final_layout,
                                                target.scratch_image,
                                                layout,
                                                (tw, th),
                                            )?;
                                            self.store_scratch_layout(target, new_layout);
                                        }
                                        let begin_info = VkRenderPassBeginInfo {
                                            s_type: VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO,
                                            p_next: std::ptr::null(),
                                            render_pass: rp_text,
                                            framebuffer: fb_text,
                                            render_area: VkRect2D {
                                                offset: VkOffset2D { x: 0, y: 0 },
                                                extent: VkExtent2D {
                                                    width: tw,
                                                    height: th,
                                                },
                                            },
                                            clear_value_count: 0,
                                            p_clear_values: std::ptr::null(),
                                        };
                                        self.ctx.lib.dev(
                                            &self.ctx.lib.cmd_begin_render_pass,
                                            "vkCmdBeginRenderPass",
                                        )?(
                                            cmd, &begin_info, VK_SUBPASS_CONTENTS_INLINE
                                        );
                                        self.ctx.lib.dev(
                                            &self.ctx.lib.cmd_next_subpass,
                                            "vkCmdNextSubpass",
                                        )?(
                                            cmd, VK_SUBPASS_CONTENTS_INLINE
                                        );
                                        self.ctx.lib.dev(
                                            &self.ctx.lib.cmd_bind_pipeline,
                                            "vkCmdBindPipeline",
                                        )?(
                                            cmd,
                                            VK_PIPELINE_BIND_POINT_GRAPHICS,
                                            if clip_depth > 0 {
                                                vector_blend_stencil_h
                                            } else {
                                                vector_blend_h
                                            },
                                        );
                                        if clip_depth > 0 {
                                            self.ctx.lib.dev(
                                                &self.ctx.lib.cmd_set_stencil_reference,
                                                "vkCmdSetStencilReference",
                                            )?(
                                                cmd, VK_STENCIL_FACE_FRONT_AND_BACK_BIT, clip_depth
                                            );
                                        }
                                        let viewport = VkViewport {
                                            x: 0.0,
                                            y: 0.0,
                                            width: tw as f32,
                                            height: th as f32,
                                            min_depth: 0.0,
                                            max_depth: 1.0,
                                        };
                                        self.ctx.lib.dev(
                                            &self.ctx.lib.cmd_set_viewport,
                                            "vkCmdSetViewport",
                                        )?(
                                            cmd, 0, 1, &viewport
                                        );
                                        let scissor = self.effective_scissor();
                                        self.ctx.lib.dev(
                                            &self.ctx.lib.cmd_set_scissor,
                                            "vkCmdSetScissor",
                                        )?(
                                            cmd, 0, 1, &scissor
                                        );
                                        let vertex_buffer = self
                                            .vector_blend_vertex_buffer
                                            .as_ref()
                                            .expect("capacity ensured")
                                            .buffer;
                                        let zero_offset: VkDeviceSize = 0;
                                        self.ctx.lib.dev(
                                            &self.ctx.lib.cmd_bind_vertex_buffers,
                                            "vkCmdBindVertexBuffers",
                                        )?(
                                            cmd, 0, 1, &vertex_buffer, &zero_offset
                                        );
                                        let index_buffer = self
                                            .vector_blend_index_buffer
                                            .as_ref()
                                            .expect("capacity ensured")
                                            .buffer;
                                        self.ctx.lib.dev(
                                            &self.ctx.lib.cmd_bind_index_buffer,
                                            "vkCmdBindIndexBuffer",
                                        )?(
                                            cmd, index_buffer, 0, VK_INDEX_TYPE_UINT32
                                        );
                                        in_text = true;
                                        b_kind = Some(BKind::VectorBlend);
                                    }
                                    let set = self.ensure_vector_blend_set(
                                        input_view,
                                        pp.view,
                                        clip_depth > 0,
                                    )?;
                                    self.ctx.lib.dev(
                                        &self.ctx.lib.cmd_bind_descriptor_sets,
                                        "vkCmdBindDescriptorSets",
                                    )?(
                                        cmd,
                                        VK_PIPELINE_BIND_POINT_GRAPHICS,
                                        if clip_depth > 0 {
                                            vector_blend_stencil_layout
                                        } else {
                                            vector_blend_layout
                                        },
                                        0,
                                        1,
                                        &set,
                                        0,
                                        std::ptr::null(),
                                    );
                                    let scissor = self.effective_scissor();
                                    self.ctx
                                        .lib
                                        .dev(&self.ctx.lib.cmd_set_scissor, "vkCmdSetScissor")?(
                                        cmd, 0, 1, &scissor,
                                    );
                                    let first_index = self.append_vector_blend_quad(
                                        pp,
                                        &grad,
                                        paint.blend_mode,
                                        !target.is_layer,
                                    );
                                    self.ctx
                                        .lib
                                        .dev(&self.ctx.lib.cmd_draw_indexed, "vkCmdDrawIndexed")?(
                                        cmd,
                                        6,
                                        1,
                                        first_index,
                                        0,
                                        0,
                                    );
                                    self.stats.draw_calls += 1;
                                    self.stats.vector_triangles += 2;
                                    drawn = true;
                                }
                            }
                            if !drawn {
                                self.unsupported("DrawPath");
                            }
                        } else {
                            let rect_grad = if paint.style == crate::core::PaintStyle::Fill
                                && paint.blend_mode == crate::core::BlendMode::SourceOver
                            {
                                path_rect_logical(path, *transform, self.density).and_then(|rect| {
                                    pack_gradient(paint, *transform).map(|grad| (rect, grad))
                                })
                            } else {
                                None
                            };
                            match rect_grad {
                                Some((rect, grad)) => {
                                    append_batched!(rect, grad, 0.0);
                                }
                                None => {
                                    let prepared_path = prepared
                                        .and_then(|scene| scene.paths.get(cmd_idx))
                                        .and_then(|path| path.as_ref());
                                    let mut drawn = false;
                                    if let Some(pp) = prepared_path
                                        && !vector_pipeline_handle.is_null()
                                    {
                                        if pp.w == 0 || pp.h == 0 {
                                            // Prepared empty mask:
                                            // CPU draws nothing too.
                                            drawn = true;
                                        } else if let Some(grad) = pack_gradient(paint, *transform)
                                        {
                                            flush_batch!();
                                            begin_a!();
                                            if !vector_bound || clip_bound {
                                                self.ctx.lib.dev(
                                                    &self.ctx.lib.cmd_bind_pipeline,
                                                    "vkCmdBindPipeline",
                                                )?(
                                                    cmd,
                                                    VK_PIPELINE_BIND_POINT_GRAPHICS,
                                                    if clip_depth > 0 {
                                                        vector_stencil_h
                                                    } else {
                                                        vector_pipeline_handle
                                                    },
                                                );
                                                if clip_depth > 0 {
                                                    self.ctx.lib.dev(
                                                        &self.ctx.lib.cmd_set_stencil_reference,
                                                        "vkCmdSetStencilReference",
                                                    )?(
                                                        cmd,
                                                        VK_STENCIL_FACE_FRONT_AND_BACK_BIT,
                                                        clip_depth,
                                                    );
                                                }
                                                let vertex_buffer = self
                                                    .vector_vertex_buffer
                                                    .as_ref()
                                                    .expect("capacity ensured")
                                                    .buffer;
                                                let zero_offset: VkDeviceSize = 0;
                                                self.ctx.lib.dev(
                                                    &self.ctx.lib.cmd_bind_vertex_buffers,
                                                    "vkCmdBindVertexBuffers",
                                                )?(
                                                    cmd, 0, 1, &vertex_buffer, &zero_offset
                                                );
                                                let index_buffer = self
                                                    .vector_index_buffer
                                                    .as_ref()
                                                    .expect("capacity ensured")
                                                    .buffer;
                                                self.ctx.lib.dev(
                                                    &self.ctx.lib.cmd_bind_index_buffer,
                                                    "vkCmdBindIndexBuffer",
                                                )?(
                                                    cmd, index_buffer, 0, VK_INDEX_TYPE_UINT32
                                                );
                                                vector_bound = true;
                                                image_bound = false;
                                                clip_bound = false;
                                            }
                                            let chosen_set = if clip_depth > 0 {
                                                pp.set_stencil
                                            } else {
                                                pp.set
                                            };
                                            if chosen_set.is_null() {
                                                drawn = false;
                                            } else {
                                                self.ctx.lib.dev(
                                                    &self.ctx.lib.cmd_bind_descriptor_sets,
                                                    "vkCmdBindDescriptorSets",
                                                )?(
                                                    cmd,
                                                    VK_PIPELINE_BIND_POINT_GRAPHICS,
                                                    if clip_depth > 0 {
                                                        vector_stencil_layout
                                                    } else {
                                                        vector_layout_h
                                                    },
                                                    0,
                                                    1,
                                                    &chosen_set,
                                                    0,
                                                    std::ptr::null(),
                                                );
                                                let scissor = self.effective_scissor();
                                                self.ctx.lib.dev(
                                                    &self.ctx.lib.cmd_set_scissor,
                                                    "vkCmdSetScissor",
                                                )?(
                                                    cmd, 0, 1, &scissor
                                                );
                                                let first_index =
                                                    self.append_vector_quad(pp, &grad);
                                                self.ctx.lib.dev(
                                                    &self.ctx.lib.cmd_draw_indexed,
                                                    "vkCmdDrawIndexed",
                                                )?(
                                                    cmd, 6, 1, first_index, 0, 0
                                                );
                                                self.stats.draw_calls += 1;
                                                self.stats.vector_triangles += 2;
                                                drawn = true;
                                            }
                                        }
                                    }
                                    if !drawn {
                                        self.unsupported("DrawPath");
                                    }
                                }
                            }
                        }
                    }
                    DrawCommand::BeginLayer { .. } => {
                        flush_batch!();
                        if in_text {
                            end_pass!();
                            b_kind = None;
                        } else if started {
                            end_pass!();
                        }
                        let plan = prepared
                            .and_then(|scene| scene.layers.get(cmd_idx))
                            .and_then(|plan| plan.as_ref());
                        match plan {
                            Some(plan)
                                if plan.retained && plan.entry != self::composition::NO_ENTRY =>
                            {
                                // Retained layer (06C.3): surface
                                // content is still valid; skip
                                // recording, composite only.
                                skip_until = plan.end_idx as i64;
                                let sets = prepared
                                    .and_then(|scene| scene.layer_sets.get(cmd_idx))
                                    .and_then(|sets| sets.as_ref())
                                    .copied();
                                first_instance = self.end_layer_composite(
                                    cmd,
                                    target,
                                    plan,
                                    sets.as_ref(),
                                    prepared,
                                    clip_depth,
                                    first_instance,
                                    query_pool,
                                )?;
                                started = false;
                                in_text = false;
                                b_kind = None;
                                image_bound = false;
                                vector_bound = false;
                                clip_bound = false;
                                rect_stencil_bound = false;
                                self.stats.layers_completed += 1;
                            }
                            Some(plan) if plan.entry != self::composition::NO_ENTRY => {
                                skip_until = plan.end_idx as i64;
                                self.stats.layer_depth_max =
                                    self.stats.layer_depth_max.max(depth + 1);
                                let saved_clip_len = self.clip_stack.len();
                                let end_global = plan.end_idx.min(base + commands.len());
                                let local_begin = cmd_idx + 1 - base;
                                let local_end = end_global - base;
                                let layer_target = self.layer_record_target(plan);
                                // Bucketed entries can be larger
                                // than the plan: clear the whole
                                // allocation so filter passes
                                // never sample stale pool texels
                                // outside the content rect.
                                {
                                    let entry = self.target_pool.get(plan.entry);
                                    if entry.width != plan.width || entry.height != plan.height {
                                        let (rp, fb, w, h) = (
                                            entry.rp_clear,
                                            entry.fb_clear,
                                            entry.width,
                                            entry.height,
                                        );
                                        self.begin_pass_raw(cmd, rp, fb, w, h, Some([0.0; 4]))?;
                                        self.end_pass_raw(cmd)?;
                                    }
                                }
                                let sets = prepared
                                    .and_then(|scene| scene.layer_sets.get(cmd_idx))
                                    .and_then(|sets| sets.as_ref())
                                    .copied();
                                self.record_into(
                                    cmd,
                                    &layer_target,
                                    &commands[local_begin..local_end],
                                    cmd_idx + 1,
                                    prepared,
                                    query_pool,
                                    false,
                                    depth + 1,
                                )?;
                                self.clip_stack.truncate(saved_clip_len);
                                first_instance = self.end_layer_composite(
                                    cmd,
                                    target,
                                    plan,
                                    sets.as_ref(),
                                    prepared,
                                    clip_depth,
                                    first_instance,
                                    query_pool,
                                )?;
                                started = false;
                                in_text = false;
                                b_kind = None;
                                image_bound = false;
                                vector_bound = false;
                                clip_bound = false;
                                rect_stencil_bound = false;
                                self.stats.layers_completed += 1;
                            }
                            Some(plan) => {
                                // Degenerate layer: CPU drops the
                                // content (empty surface).
                                skip_until = plan.end_idx as i64;
                            }
                            None => self.unsupported("BeginLayer"),
                        }
                    }
                    DrawCommand::EndLayer => {
                        // Handled by BeginLayer ranges; a stray
                        // EndLayer is ignored (like the CPU path).
                    }
                    DrawCommand::DrawBackdropBlur { .. } => {
                        let plan = prepared
                            .and_then(|scene| scene.backdrops.get(cmd_idx))
                            .and_then(|plan| plan.as_ref())
                            .copied();
                        if let Some(bp) = plan {
                            let sets = prepared
                                .and_then(|scene| scene.backdrop_sets.get(cmd_idx))
                                .and_then(|sets| sets.as_ref())
                                .copied();
                            flush_batch!();
                            if in_text {
                                end_pass!();
                                b_kind = None;
                            } else if started {
                                end_pass!();
                            } else if first_instance {
                                begin_a!();
                                end_pass!();
                            }
                            if let Some(sets) = sets {
                                first_instance = self.run_backdrop(
                                    cmd,
                                    target,
                                    &bp,
                                    &sets,
                                    clip_depth,
                                    first_instance,
                                    query_pool,
                                )?;
                            }
                            started = false;
                            in_text = false;
                            b_kind = None;
                            image_bound = false;
                            vector_bound = false;
                            clip_bound = false;
                            rect_stencil_bound = false;
                        }
                    }
                    DrawCommand::PushOpacityMask(_) | DrawCommand::PopOpacityMask => {
                        // Captured by the planner at BeginLayer;
                        // no recording-time effect.
                    }
                }
            }
            flush_batch!();
            if in_text {
                end_pass!();
            } else {
                begin_a!();
                end_pass!();
            }
            if top_level && !query_pool.is_null() {
                self.ctx
                    .lib
                    .dev(&self.ctx.lib.cmd_write_timestamp, "vkCmdWriteTimestamp")?(
                    cmd,
                    VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT,
                    query_pool,
                    1,
                );
            }
            if let self::composition::ScratchOwner::Pool(idx) = target.scratch_owner {
                self.target_pool.get_mut(idx).color_layout = target.final_layout;
            }
            self.rec_origin_x = saved_rec.0;
            self.rec_origin_y = saved_rec.1;
            self.rec_width = saved_rec.2;
            self.rec_height = saved_rec.3;
            Ok(())
        }
    }

    /// Uploads the CPU-built vertex slice (host-coherent:
    /// map+copy is the whole transfer, no flush by design).
    fn upload_vertices(&mut self) -> GpuResult<()> {
        if !self.vector_blend_vertices.is_empty() {
            if let Some(buffer) = self.vector_blend_vertex_buffer.as_mut() {
                let mapped = buffer.map(&self.ctx)?;
                // SAFETY: mapped region sized by prescan.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.vector_blend_vertices.as_ptr().cast::<u8>(),
                        mapped,
                        self.vector_blend_vertices.len() * 4,
                    );
                }
                buffer.unmap(&self.ctx);
            }
            if let Some(buffer) = self.vector_blend_index_buffer.as_mut() {
                let mapped = buffer.map(&self.ctx)?;
                // SAFETY: mapped region sized by prescan.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.vector_blend_indices.as_ptr().cast::<u8>(),
                        mapped,
                        self.vector_blend_indices.len() * 4,
                    );
                }
                buffer.unmap(&self.ctx);
            }
        }
        if !self.effect_vertices.is_empty() {
            if let Some(buffer) = self.effect_vertex_buffer.as_mut() {
                let mapped = buffer.map(&self.ctx)?;
                // SAFETY: mapped region sized by prescan.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.effect_vertices.as_ptr().cast::<u8>(),
                        mapped,
                        self.effect_vertices.len() * 4,
                    );
                }
                buffer.unmap(&self.ctx);
            }
            if let Some(buffer) = self.effect_index_buffer.as_mut() {
                let mapped = buffer.map(&self.ctx)?;
                // SAFETY: mapped region sized by prescan.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.effect_indices.as_ptr().cast::<u8>(),
                        mapped,
                        self.effect_indices.len() * 4,
                    );
                }
                buffer.unmap(&self.ctx);
            }
        }
        if !self.clip_vertices.is_empty() {
            if let Some(buffer) = self.clip_vertex_buffer.as_mut() {
                let mapped = buffer.map(&self.ctx)?;
                // SAFETY: mapped region sized by prescan.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.clip_vertices.as_ptr().cast::<u8>(),
                        mapped,
                        self.clip_vertices.len() * 4,
                    );
                }
                buffer.unmap(&self.ctx);
            }
            if let Some(buffer) = self.clip_index_buffer.as_mut() {
                let mapped = buffer.map(&self.ctx)?;
                // SAFETY: mapped region sized by prescan.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.clip_indices.as_ptr().cast::<u8>(),
                        mapped,
                        self.clip_indices.len() * 4,
                    );
                }
                buffer.unmap(&self.ctx);
            }
        }
        if !self.vector_vertices.is_empty() {
            if let Some(buffer) = self.vector_vertex_buffer.as_mut() {
                let mapped = buffer.map(&self.ctx)?;
                // SAFETY: mapped region sized by prescan.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.vector_vertices.as_ptr().cast::<u8>(),
                        mapped,
                        self.vector_vertices.len() * 4,
                    );
                }
                buffer.unmap(&self.ctx);
            }
            if let Some(buffer) = self.vector_index_buffer.as_mut() {
                let mapped = buffer.map(&self.ctx)?;
                // SAFETY: mapped region sized by prescan.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.vector_indices.as_ptr().cast::<u8>(),
                        mapped,
                        self.vector_indices.len() * 4,
                    );
                }
                buffer.unmap(&self.ctx);
            }
        }
        if !self.text_vertices.is_empty() {
            if let Some(buffer) = self.text_vertex_buffer.as_mut() {
                let mapped = buffer.map(&self.ctx)?;
                // SAFETY: mapped region sized by prescan.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.text_vertices.as_ptr().cast::<u8>(),
                        mapped,
                        self.text_vertices.len() * 4,
                    );
                }
                buffer.unmap(&self.ctx);
            }
            if let Some(buffer) = self.text_index_buffer.as_mut() {
                let mapped = buffer.map(&self.ctx)?;
                // SAFETY: mapped region sized by prescan.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.text_indices.as_ptr().cast::<u8>(),
                        mapped,
                        self.text_indices.len() * 4,
                    );
                }
                buffer.unmap(&self.ctx);
            }
        }
        if !self.image_vertices.is_empty() {
            if let Some(buffer) = self.image_vertex_buffer.as_mut() {
                let mapped = buffer.map(&self.ctx)?;
                // SAFETY: mapped region sized by prescan.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.image_vertices.as_ptr().cast::<u8>(),
                        mapped,
                        self.image_vertices.len() * 4,
                    );
                }
                buffer.unmap(&self.ctx);
            }
            if let Some(buffer) = self.image_index_buffer.as_mut() {
                let mapped = buffer.map(&self.ctx)?;
                // SAFETY: mapped region sized by prescan.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.image_indices.as_ptr().cast::<u8>(),
                        mapped,
                        self.image_indices.len() * 4,
                    );
                }
                buffer.unmap(&self.ctx);
            }
        }
        if self.vertices.is_empty() {
            return Ok(());
        }
        if !self.indices.is_empty() {
            let buffer = self.index_buffer.as_mut().expect("capacity ensured");
            let mapped = buffer.map(&self.ctx)?;
            // SAFETY: mapped region is `indices.len() * 4` bytes
            // and the source slice has exactly that length.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    self.indices.as_ptr().cast::<u8>(),
                    mapped,
                    self.indices.len() * 4,
                );
            }
            buffer.unmap(&self.ctx);
        }
        // SAFETY: buffer sized by prepare_vertices pre-scan.
        unsafe {
            let buffer = self.vertex_buffer.as_mut().expect("capacity ensured");
            let mapped = buffer.map(&self.ctx)?;
            std::ptr::copy_nonoverlapping(
                self.vertices.as_ptr().cast::<u8>(),
                mapped,
                self.vertices.len() * 4,
            );
            buffer.unmap(&self.ctx);
            Ok(())
        }
    }

    /// Native-present execution: wait slot fence, acquire a
    /// swapchain image, record into it, submit behind the
    /// acquire semaphore (presentation happens in
    /// finish_frame). Two frames in flight via slot rotation.
    fn execute_present(
        &mut self,
        commands: &[DrawCommand],
        fonts: &mut FontManager,
    ) -> GpuResult<()> {
        // SAFETY: same invariants as execute_inner, plus the
        // acquire/render semaphore pairing documented inline.
        unsafe {
            if self.swapchain_dirty {
                self.idle();
                self.recreate_swapchain()?;
            }
            let slot_idx = self.frame_index;
            let fence_started = Instant::now();
            // REN-04 (Phase M00.1, elevated to P0): vertex/
            // text/vector upload buffers are shared across
            // frame slots, and prepare/upload below host-
            // writes (and may destroy/replace) them. Waiting
            // only this slot's fence raced the other slot's
            // in-flight submission still reading those
            // buffers. Wait every slot before prepare: the
            // upload phase serializes, recording/submit/
            // present still pipeline afterwards. Per-slot
            // upload buffers remain the M06 optimization.
            for slot in &mut self.frame_slots {
                slot.resources.wait_previous(&self.ctx)?;
            }
            self.stats.fence_wait_duration = fence_started.elapsed();
            self.ensure_scene_pipelines(commands)?;
            let slot_pool = self.frame_slots[slot_idx].query_pool;
            let written = self.frame_slots[slot_idx].queries_written;
            let read_submission = self.frame_slots[slot_idx].submission;
            self.read_timestamps(slot_pool, written, read_submission);
            self.frame_slots[slot_idx].submission = self.current_submission;

            let prep_started = Instant::now();
            let prepared = self.prepare_vertices(commands, fonts)?;
            self.stats.prep_duration = prep_started.elapsed();

            // Acquire (retry once after recreation).
            let mut image_index: u32 = 0;
            let acquire_sem = self.frame_slots[slot_idx].acquire_sem;
            let mut attempt = 0;
            loop {
                let swapchain_handle = self.swapchain.as_ref().expect("present path").swapchain;
                let acquire = self
                    .ctx
                    .lib
                    .dev(&self.ctx.lib.acquire_next_image, "vkAcquireNextImageKHR")?;
                let acquire_started = Instant::now();
                let result = acquire(
                    self.ctx.device,
                    swapchain_handle,
                    1_000_000_000,
                    acquire_sem,
                    VK_NULL_HANDLE,
                    &mut image_index,
                );
                self.stats.acquire_duration = acquire_started.elapsed();
                match result {
                    VK_SUCCESS => break,
                    VK_SUBOPTIMAL_KHR_RESULT => {
                        self.swapchain_dirty = true;
                        break;
                    }
                    VK_TIMEOUT_RESULT => {
                        self.stats.skipped_frames += 1;
                        return Ok(());
                    }
                    VK_ERROR_OUT_OF_DATE_KHR_RESULT if attempt == 0 => {
                        attempt += 1;
                        self.idle();
                        self.recreate_swapchain()?;
                        continue;
                    }
                    other => {
                        return Err(GpuError::Vk(other, "vkAcquireNextImageKHR"));
                    }
                }
            }

            let record_started = Instant::now();
            self.frame_slots[slot_idx].resources.begin(&self.ctx)?;
            let cmd = self.frame_slots[slot_idx].resources.buffer;
            let slot_pool = self.frame_slots[slot_idx].query_pool;
            self.record_scene(
                commands,
                cmd,
                Some(image_index as usize),
                slot_pool,
                Some(&prepared),
            )?;
            self.upload_vertices()?;
            // Persistent-target presentation (06C.5): copy
            // the retained frame into the acquired image.
            if let Some(p) = self.persistent.as_ref() {
                let (persistent_image, extent, placed) = (p.color.image, p.extent, p.placed);
                let swap_image =
                    self.swapchain.as_ref().expect("present path").images[image_index as usize];
                self.barrier_image(
                    cmd,
                    persistent_image,
                    VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
                    VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                    VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
                    VK_ACCESS_TRANSFER_READ_BIT,
                )?;
                self.barrier_image(
                    cmd,
                    swap_image,
                    VK_IMAGE_LAYOUT_UNDEFINED,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    0,
                    VK_ACCESS_TRANSFER_WRITE_BIT,
                )?;
                if placed {
                    // Fill the bars area with the frame
                    // clear color so no stale texels show
                    // outside the placed content rect.
                    let clear_color = commands
                        .iter()
                        .find_map(|c| match c {
                            DrawCommand::Clear(color) => Some(*color),
                            _ => None,
                        })
                        .unwrap_or(self.background);
                    let clear = VkClearColorValue {
                        float32: color_to_f32(clear_color),
                    };
                    let range = VkImageSubresourceRange {
                        aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    };
                    // SAFETY: cmd recording; swap image is
                    // in TRANSFER_DST layout from barrier.
                    self.ctx
                        .lib
                        .dev(&self.ctx.lib.cmd_clear_color_image, "vkCmdClearColorImage")?(
                        cmd,
                        swap_image,
                        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                        &clear,
                        1,
                        &range,
                    );
                }
                self.copy_image_region(
                    cmd,
                    persistent_image,
                    swap_image,
                    (0, 0),
                    if placed { self.present_offset } else { (0, 0) },
                    extent,
                )?;
                self.barrier_image(
                    cmd,
                    swap_image,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT,
                    VK_ACCESS_TRANSFER_WRITE_BIT,
                    0,
                )?;
                self.barrier_image(
                    cmd,
                    persistent_image,
                    VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                    VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                    VK_ACCESS_TRANSFER_READ_BIT,
                    VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
                )?;
            }
            self.stats.record_duration = record_started.elapsed();
            let signal_sem = self
                .swapchain
                .as_ref()
                .expect("present path")
                .render_semaphores[image_index as usize];
            let submit_started = Instant::now();
            self.frame_slots[slot_idx].resources.submit_with(
                &self.ctx,
                Some(acquire_sem),
                VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                Some(signal_sem),
            )?;
            self.stats.submit_duration = submit_started.elapsed();
            if self.persistent.is_some() {
                self.persistent_valid = true;
            }
            self.frame_slots[slot_idx].queries_written = true;
            self.pending_present = Some((slot_idx, image_index as usize));
            self.last_image_index = image_index as usize;
            Ok(())
        }
    }

    fn recreate_swapchain(&mut self) -> GpuResult<()> {
        self.native_frame_available = false;
        // Keep depth/offscreen targets matched to the extent
        // the driver will actually give us.
        if let Some(sc) = self.swapchain.as_ref() {
            // Fresh caps for the same reason as in
            // `Swapchain::recreate` (M07.3.1 follow-up): the
            // stored snapshot predates any rotation. A
            // failed query leaves the target as-is here;
            // `recreate` below propagates the error before
            // anything presents.
            let caps = self::vulkan::wsi::query_caps(&self.ctx, sc.surface).unwrap_or(sc.caps);
            let extent = self::vulkan::swapchain::clamp_extent(
                (self.physical.0 as u32, self.physical.1 as u32),
                (caps.current_extent.width, caps.current_extent.height),
                (caps.min_image_extent.width, caps.min_image_extent.height),
                (caps.max_image_extent.width, caps.max_image_extent.height),
            );
            if extent != (self.physical.0 as u32, self.physical.1 as u32)
                && self.present_offset == (0, 0)
            {
                self.create_target((extent.0 as usize, extent.1 as usize), false)?;
            }
        }
        self.free_all_text_fb_sets();
        // Text framebuffers reference the old swapchain views.
        self.destroy_present_text_fbs();
        let desired = (self.physical.0 as u32, self.physical.1 as u32);
        let depth_view = self
            .depth_image
            .as_ref()
            .map(|depth| depth.view)
            .unwrap_or(VK_NULL_HANDLE);
        let passes = self.passes_present.as_ref().expect("present passes");
        match self.swapchain.as_mut() {
            Some(sc) => sc.recreate(&self.ctx, passes, depth_view, desired),
            None => Ok(()),
        }?;
        // Text framebuffers reference the old swapchain views and are
        // rebuilt lazily when a subsequent scene needs a snapshot.
        self.scratch_present = None;
        self.scratch_present_layout = VK_IMAGE_LAYOUT_UNDEFINED;
        if self.swapchain.is_some() {
            self.rebuild_persistent();
            self.release_offscreen_colors();
        }
        self.stats.swapchain_recreations += 1;
        self.swapchain_dirty = false;
        Ok(())
    }

    fn present_pipeline_handle(&self) -> VkPipeline {
        self.present_pipeline
            .as_ref()
            .map_or(self.pipeline.pipeline, |pipe| pipe.pipeline)
    }

    /// Appends one clip-writer quad (NDC corners) and
    /// returns its first index. The same quad serves the
    /// push (increment) and pop (decrement) draws.
    fn append_clip_quad(&mut self, corners: [(f32, f32); 4]) -> u32 {
        let base = (self.clip_vertices.len() / 2) as u32;
        let first_index = self.clip_indices.len() as u32;
        for (x, y) in corners {
            self.clip_vertices.extend_from_slice(&[x, y]);
        }
        self.clip_indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        first_index
    }

    fn ensure_clip_capacity(&mut self, verts_bytes: usize, indices_bytes: usize) -> GpuResult<()> {
        let cur_v = self
            .clip_vertex_buffer
            .as_ref()
            .map_or(0, |b| b.size as usize);
        if cur_v < verts_bytes {
            self.clip_vertex_buffer = None;
            self.clip_vertex_buffer = Some(GpuBuffer::create(
                &self.ctx,
                verts_bytes.max(32) as VkDeviceSize,
                VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            )?);
        }
        let cur_i = self
            .clip_index_buffer
            .as_ref()
            .map_or(0, |b| b.size as usize);
        if cur_i < indices_bytes {
            self.clip_index_buffer = None;
            self.clip_index_buffer = Some(GpuBuffer::create(
                &self.ctx,
                indices_bytes.max(24) as VkDeviceSize,
                VK_BUFFER_USAGE_INDEX_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            )?);
        }
        self.refresh_memory_stat();
        Ok(())
    }

    /// Appends one advanced-blend vector quad (61-float
    /// stride: vector layout + blend mode + opaque/bg).
    fn append_vector_blend_quad(
        &mut self,
        pp: &PreparedPath,
        grad: &GradAttrs,
        blend_mode: crate::core::BlendMode,
        opaque_dst: bool,
    ) -> u32 {
        let base = (self.vector_blend_vertices.len() / 61) as u32;
        let first_index = self.vector_blend_indices.len() as u32;
        let density = if self.density > 0.0 {
            self.density
        } else {
            1.0
        };
        let (x, y) = (pp.x as f32, pp.y as f32);
        let (x1, y1) = (x + pp.w as f32, y + pp.h as f32);
        let (mut stops, mut positions, mut count, mut kind) =
            (grad.stops, grad.positions, grad.count, grad.kind);
        if kind < 0.5 {
            let a = grad.top[3];
            let pm = [grad.top[0] * a, grad.top[1] * a, grad.top[2] * a, a];
            stops[0] = pm;
            stops[1] = pm;
            positions = [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
            count = 2.0;
            kind = 1.0;
        }
        let mode = self::composition::blend::blend_mode_index(blend_mode);
        let bg = self.background;
        let tail = [
            mode,
            f32::from(bg.0) / 255.0,
            f32::from(bg.1) / 255.0,
            f32::from(bg.2) / 255.0,
            if opaque_dst { 1.0 } else { 0.0 },
        ];
        let corners = [
            (x, y, 0.0f32, 0.0f32),
            (x1, y, 1.0, 0.0),
            (x1, y1, 1.0, 1.0),
            (x, y1, 0.0, 1.0),
        ];
        for (px, py, u, v) in corners {
            self.vector_blend_vertices.extend_from_slice(&[
                self.rec_ndc_x(px),
                self.rec_ndc_y(py),
                px / density,
                py / density,
                u,
                v,
                grad.from[0],
                grad.from[1],
                grad.to[0],
                grad.to[1],
                grad.center[0],
                grad.center[1],
                grad.radius,
                kind,
            ]);
            for stop in &stops {
                self.vector_blend_vertices.extend_from_slice(stop);
            }
            self.vector_blend_vertices
                .extend_from_slice(&positions[0..4]);
            self.vector_blend_vertices
                .extend_from_slice(&positions[4..8]);
            self.vector_blend_vertices.extend_from_slice(&[count, 0.0]);
            self.vector_blend_vertices.extend_from_slice(&tail);
        }
        self.vector_blend_indices.extend_from_slice(&[
            base,
            base + 1,
            base + 2,
            base,
            base + 2,
            base + 3,
        ]);
        first_index
    }

    /// Allocates a two-binding set: input attachment
    /// (binding 0, null sampler) + combined sampler.
    fn alloc_input_sampler_set(
        &mut self,
        set_layout: VkDescriptorSetLayout,
        input_view: VkImageView,
        tex_view: VkImageView,
    ) -> GpuResult<VkDescriptorSet> {
        let alloc_info = VkDescriptorSetAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
            p_next: std::ptr::null(),
            descriptor_pool: self.descriptor_pool,
            descriptor_set_count: 1,
            p_set_layouts: &set_layout,
        };
        let mut set: VkDescriptorSet = VK_NULL_HANDLE;
        let allocate = self.ctx.lib.dev(
            &self.ctx.lib.allocate_descriptor_sets,
            "vkAllocateDescriptorSets",
        )?;
        // SAFETY: pool/layout from this backend.
        unsafe {
            if let Err(error) = check(
                allocate(self.ctx.device, &alloc_info, &mut set),
                "vkAllocateDescriptorSets",
            ) {
                self.idle();
                self.process_retired_forced();
                check(
                    allocate(self.ctx.device, &alloc_info, &mut set),
                    "vkAllocateDescriptorSets(retry)",
                )
                .map_err(|_| error)?;
            }
        }
        let input_info = VkDescriptorImageInfo {
            sampler: VK_NULL_HANDLE,
            image_view: input_view,
            image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let tex_info = VkDescriptorImageInfo {
            sampler: self.sampler,
            image_view: tex_view,
            image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        };
        let writes = [
            VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: std::ptr::null(),
                dst_set: set,
                dst_binding: 0,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_INPUT_ATTACHMENT,
                p_image_info: &input_info,
                p_buffer_info: std::ptr::null(),
                p_texel_buffer_view: std::ptr::null(),
            },
            VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: std::ptr::null(),
                dst_set: set,
                dst_binding: 1,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                p_image_info: &tex_info,
                p_buffer_info: std::ptr::null(),
                p_texel_buffer_view: std::ptr::null(),
            },
        ];
        // SAFETY: set freshly allocated; writes complete.
        unsafe {
            self.ctx.lib.dev(
                &self.ctx.lib.update_descriptor_sets,
                "vkUpdateDescriptorSets",
            )?(
                self.ctx.device,
                writes.len() as u32,
                writes.as_ptr(),
                0,
                std::ptr::null(),
            );
        }
        Ok(set)
    }

    fn ensure_vector_blend_set(
        &mut self,
        scratch_view: VkImageView,
        mask_view: VkImageView,
        stencil_variant: bool,
    ) -> GpuResult<VkDescriptorSet> {
        let key = (scratch_view as usize, mask_view as usize, stencil_variant);
        if let Some(set) = self.vector_blend_sets.get(&key) {
            return Ok(*set);
        }
        let layout = if stencil_variant {
            self.vector_blend_stencil_pipeline
                .as_ref()
                .expect("created in new")
                .set_layout
        } else {
            self.vector_blend_pipeline
                .as_ref()
                .expect("created in new")
                .set_layout
        };
        let set = self.alloc_input_sampler_set(layout, scratch_view, mask_view)?;
        self.vector_blend_sets.insert(key, set);
        Ok(set)
    }

    fn ensure_blend_set(
        &mut self,
        scratch_view: VkImageView,
        tex_view: VkImageView,
        stencil_variant: bool,
    ) -> GpuResult<VkDescriptorSet> {
        let key = (scratch_view as usize, tex_view as usize, stencil_variant);
        if let Some(set) = self.blend_sets.get(&key) {
            return Ok(*set);
        }
        let layout = if stencil_variant {
            self.blend_stencil_pipeline
                .as_ref()
                .expect("created in new")
                .set_layout
        } else {
            self.blend_pipeline
                .as_ref()
                .expect("created in new")
                .set_layout
        };
        let set = self.alloc_input_sampler_set(layout, scratch_view, tex_view)?;
        self.blend_sets.insert(key, set);
        Ok(set)
    }

    /// Appends one coverage-mask quad (56-float vertices +
    /// 6 indices) and returns its first index. Solid brushes
    /// (grad kind 0) are encoded as a two-stop linear ramp
    /// so the shader has a single sampling path.
    fn append_vector_quad(&mut self, pp: &PreparedPath, grad: &GradAttrs) -> u32 {
        let base = (self.vector_vertices.len() / 56) as u32;
        let first_index = self.vector_indices.len() as u32;
        let density = if self.density > 0.0 {
            self.density
        } else {
            1.0
        };
        let (x, y) = (pp.x as f32, pp.y as f32);
        let (x1, y1) = (x + pp.w as f32, y + pp.h as f32);
        let (mut stops, mut positions, mut count, mut kind) =
            (grad.stops, grad.positions, grad.count, grad.kind);
        if kind < 0.5 {
            let a = grad.top[3];
            let pm = [grad.top[0] * a, grad.top[1] * a, grad.top[2] * a, a];
            stops[0] = pm;
            stops[1] = pm;
            positions = [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
            count = 2.0;
            kind = 1.0;
        }
        let corners = [
            (x, y, 0.0f32, 0.0f32),
            (x1, y, 1.0, 0.0),
            (x1, y1, 1.0, 1.0),
            (x, y1, 0.0, 1.0),
        ];
        for (px, py, u, v) in corners {
            self.vector_vertices.extend_from_slice(&[
                self.rec_ndc_x(px),
                self.rec_ndc_y(py),
                px / density,
                py / density,
                u,
                v,
                grad.from[0],
                grad.from[1],
                grad.to[0],
                grad.to[1],
                grad.center[0],
                grad.center[1],
                grad.radius,
                kind,
            ]);
            for stop in &stops {
                self.vector_vertices.extend_from_slice(stop);
            }
            self.vector_vertices.extend_from_slice(&positions[0..4]);
            self.vector_vertices.extend_from_slice(&positions[4..8]);
            self.vector_vertices.extend_from_slice(&[count, 0.0]);
        }
        self.vector_indices.extend_from_slice(&[
            base,
            base + 1,
            base + 2,
            base,
            base + 2,
            base + 3,
        ]);
        first_index
    }

    /// Appends one SDF rect (57-float vertices + 6 indices)
    /// to the frame's vertex/index staging slices. Recording
    /// happens in flush_rect_batch (batched indexed draw).
    fn append_rect(&mut self, rect: Rect, grad: &GradAttrs, radius: f32) {
        let base = (self.vertices.len() / RECT_VERTEX_FLOATS) as u32;
        let (x, y) = (rect.x, rect.y);
        let (x1, y1) = (rect.x + rect.width, rect.y + rect.height);
        let density = if self.density > 0.0 {
            self.density
        } else {
            1.0
        };
        for (px, py) in [(x, y), (x1, y), (x1, y1), (x, y1)] {
            // px/py are logical; NDC needs physical pixels
            // in the recording target.
            let nx = self.rec_ndc_x(px * density);
            let ny = self.rec_ndc_y(py * density);
            self.vertices.extend_from_slice(&[
                nx,
                ny,
                px,
                py,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                radius,
                grad.top[0],
                grad.top[1],
                grad.top[2],
                grad.top[3],
                grad.bottom[0],
                grad.bottom[1],
                grad.bottom[2],
                grad.bottom[3],
                grad.from[0],
                grad.from[1],
                grad.to[0],
                grad.to[1],
                grad.center[0],
                grad.center[1],
                grad.radius,
                grad.kind,
            ]);
            for stop in grad.stops {
                self.vertices.extend_from_slice(&stop);
            }
            self.vertices.extend_from_slice(&grad.positions);
            self.vertices.push(grad.count);
        }
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    /// Explicit readback (finish_frame offscreen path, or
    /// Frame::readback in native mode): copies the current
    /// render target (offscreen image or presented swapchain
    /// image, barrier-transitioned) into the CPU mirror.
    fn readback(&mut self) -> GpuResult<()> {
        if self.swapchain.is_some() {
            return self.readback_presented();
        }
        if !self.offscreen_frame_valid {
            let count = self
                .physical
                .0
                .checked_mul(self.physical.1)
                .ok_or_else(|| GpuError::Unsupported("mirror too large".into()))?;
            self.mirror.resize(count, self.background);
            self.mirror.fill(self.background);
            self.mirror_valid = true;
            return Ok(());
        }
        if self.physical.0 == 0 || self.physical.1 == 0 {
            return Ok(());
        }
        self.ensure_readback_buffer()?;
        // SAFETY: same invariants as execute_inner; the copy
        // source layout is the renderpass final layout.
        unsafe {
            let readback_started = Instant::now();
            self.commands.wait_previous(&self.ctx)?;
            let main_written = self.main_queries_written;
            let pool_submission = self.pool_submission;
            self.read_timestamps(self.query_pool, main_written, pool_submission);
            self.commands.begin(&self.ctx)?;
            let cmd = self.commands.buffer;
            let lib = &self.ctx.lib;
            let copy = self.copy_region();
            let image = self.color_image.as_ref().expect("checked above").image;
            let readback = self
                .readback_buffer
                .as_ref()
                .expect("readback buffer prepared")
                .buffer;
            lib.dev(&lib.cmd_copy_image_to_buffer, "vkCmdCopyImageToBuffer")?(
                cmd,
                image,
                VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                readback,
                1,
                &copy,
            );
            self.commands.submit(&self.ctx)?;
            self.commands.wait_previous(&self.ctx)?;
            self.finish_mirror(readback_started, false)?;
            Ok(())
        }
    }

    fn copy_region(&self) -> VkBufferImageCopy {
        VkBufferImageCopy {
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
                width: self.physical.0 as u32,
                height: self.physical.1 as u32,
                depth: 1,
            },
        }
    }

    /// Maps the readback buffer into the mirror (caller has
    /// waited for the copy submission) and updates stats.
    fn finish_mirror(&mut self, readback_started: Instant, bgra: bool) -> GpuResult<()> {
        let count = self
            .physical
            .0
            .checked_mul(self.physical.1)
            .ok_or_else(|| GpuError::Unsupported("mirror too large".into()))?;
        self.mirror.resize(count, self.background);
        // SAFETY: copy submission fenced+waited by caller;
        // buffer is host-visible/coherent/cached.
        unsafe {
            let buffer = self
                .readback_buffer
                .as_mut()
                .expect("readback buffer prepared");
            let mapped = buffer.map(&self.ctx)?;
            let bytes = std::slice::from_raw_parts(mapped, self.mirror.len() * 4);
            for (pixel, rgba) in self.mirror.iter_mut().zip(bytes.as_chunks::<4>().0) {
                *pixel = if bgra {
                    Color(rgba[2], rgba[1], rgba[0])
                } else {
                    Color(rgba[0], rgba[1], rgba[2])
                };
            }
            buffer.unmap(&self.ctx);
            self.mirror_valid = true;
            self.stats.readbacks += 1;
            self.stats.transfer_bytes = (self.physical.0 * self.physical.1 * 4) as u64;
            self.stats.readback_duration = readback_started.elapsed();
            Ok(())
        }
    }

    /// Read the retained target. A presented swapchain image is no longer
    /// acquired by the application and cannot be used for readback.
    fn readback_presented(&mut self) -> GpuResult<()> {
        if !self.native_frame_available || self.swapchain_dirty || !self.persistent_valid {
            return Err(GpuError::Unsupported(
                "no current native frame to read back".into(),
            ));
        }
        let target = self.persistent.as_ref().ok_or_else(|| {
            GpuError::Unsupported("native readback requires a persistent target".into())
        })?;
        if self.physical.0 > target.extent.0 as usize || self.physical.1 > target.extent.1 as usize
        {
            return Err(GpuError::Unsupported(
                "readback outside persistent target".into(),
            ));
        }
        let image = target.color.image;
        let bgra = matches!(
            target.format,
            VK_FORMAT_B8G8R8A8_UNORM | VK_FORMAT_B8G8R8A8_SRGB
        );
        let started = Instant::now();
        // The persistent target may still be in use by either frame slot.
        self.idle();
        self.ensure_readback_buffer()?;
        self.commands.begin(&self.ctx)?;
        let cmd = self.commands.buffer;
        self.barrier_image(
            cmd,
            image,
            VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
            VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
            VK_PIPELINE_STAGE_TRANSFER_BIT,
            VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
            VK_ACCESS_TRANSFER_READ_BIT,
        )?;
        let copy = self.copy_region();
        let buffer = self
            .readback_buffer
            .as_ref()
            .expect("readback buffer prepared")
            .buffer;
        unsafe {
            self.ctx.lib.dev(
                &self.ctx.lib.cmd_copy_image_to_buffer,
                "vkCmdCopyImageToBuffer",
            )?(
                cmd,
                image,
                VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                buffer,
                1,
                &copy,
            );
        }
        self.barrier_image(
            cmd,
            image,
            VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
            VK_PIPELINE_STAGE_TRANSFER_BIT,
            VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
            VK_ACCESS_TRANSFER_READ_BIT,
            VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
        )?;
        self.commands.submit(&self.ctx)?;
        self.commands.wait_previous(&self.ctx)?;
        self.finish_mirror(started, bgra)
    }

    /// Reads GPU timestamps from `pool` (its fence already
    /// waited by the caller). No-op when unavailable.
    fn read_timestamps(&mut self, pool: VkQueryPool, written: bool, submission: u64) {
        if pool.is_null() || !written || self.ctx.info.timestamp_period <= 0.0 {
            return;
        }
        // SAFETY: pool/results are this backend's own; the
        // owning fence was waited before this call (slot
        // or offscreen), so written results are ready.
        // WAIT_BIT is deliberately NOT used: on a fresh
        // pool the first read has no written queries and
        // Adreno blocks forever waiting for them (RADV
        // happened to return zeros). A non-waiting read
        // returns NOT_READY there and stats stay put.
        unsafe {
            let Ok(get_results) = self.ctx.lib.dev(
                &self.ctx.lib.get_query_pool_results,
                "vkGetQueryPoolResults",
            ) else {
                return;
            };
            let mut ticks = [0u64; 2];
            let result = get_results(
                self.ctx.device,
                pool,
                0,
                2,
                std::mem::size_of_val(&ticks),
                ticks.as_mut_ptr().cast::<std::os::raw::c_void>(),
                8,
                VK_QUERY_RESULT_64_BIT,
            );
            if result == VK_SUCCESS && ticks[1] >= ticks[0] {
                let delta =
                    (ticks[1] - ticks[0]) as f64 * f64::from(self.ctx.info.timestamp_period);
                self.stats.gpu_time_ns = delta.round() as u64;
                self.stats.gpu_time_submission = submission;
            }
            // Per-effect segment durations (labels recorded
            // during the frame that just finished). Only
            // slots up to the last written one are read:
            // WAIT_BIT on never-written queries would block
            // forever.
            if !self.ts_labels.is_empty() {
                let written = self
                    .ts_labels
                    .iter()
                    .map(|&(_, end, _)| end + 1)
                    .max()
                    .unwrap_or(2)
                    .max(2);
                let mut all = [0u64; 64];
                let read = get_results(
                    self.ctx.device,
                    pool,
                    0,
                    written,
                    std::mem::size_of_val(&all),
                    all.as_mut_ptr().cast::<std::os::raw::c_void>(),
                    8,
                    VK_QUERY_RESULT_64_BIT,
                );
                if read == VK_SUCCESS {
                    let labels = std::mem::take(&mut self.ts_labels);
                    let period = f64::from(self.ctx.info.timestamp_period);
                    for (begin, end, cat) in labels {
                        if (end as usize) < all.len() && all[end as usize] >= all[begin as usize] {
                            let ns = (all[end as usize] - all[begin as usize]) as f64 * period;
                            let dur = Duration::from_nanos(ns.round() as u64);
                            match cat {
                                0 => self.stats.blur_duration += dur,
                                1 => self.stats.shadow_duration += dur,
                                2 => self.stats.mask_duration += dur,
                                3 => self.stats.backdrop_duration += dur,
                                _ => self.stats.composite_duration += dur,
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Brush, GradientStop, Path, Point};

    #[test]
    fn offscreen_colors_are_allocated_only_when_requested() {
        let mut backend = match GpuBackend::new(320, 200, Color(0, 0, 0), 1.0) {
            Ok(backend) => backend,
            Err(error) => {
                assert!(
                    !std::env::var("KAIRUX_STRICT_GPU").is_ok_and(|v| v != "0"),
                    "Vulkan required for target allocation test: {error:?}"
                );
                return;
            }
        };
        assert!(backend.depth_image.is_some());
        assert!(backend.color_image.is_none());
        assert!(backend.scratch_off.is_none());
        backend.create_target((320, 200), true).unwrap();
        assert!(backend.color_image.is_some());
        assert!(backend.scratch_off.is_some());
        backend.release_offscreen_colors();
        assert!(backend.color_image.is_none());
        assert!(backend.scratch_off.is_none());
        assert!(backend.depth_image.is_some());
    }

    #[test]
    fn simple_scenes_do_not_create_effect_or_text_pipelines() {
        let mut backend = match GpuBackend::new(320, 200, Color(0, 0, 0), 1.0) {
            Ok(backend) => backend,
            Err(error) => {
                assert!(
                    !std::env::var("KAIRUX_STRICT_GPU").is_ok_and(|v| v != "0"),
                    "Vulkan required for pipeline allocation test: {error:?}"
                );
                return;
            }
        };
        backend
            .ensure_scene_pipelines(&[DrawCommand::Clear(Color(0, 0, 0))])
            .unwrap();
        assert!(backend.text_pipeline.is_none());
        assert!(backend.image_pipeline.is_none());
        assert!(backend.vector_pipeline.is_none());
        assert!(backend.composite_pipeline.is_none());
        assert!(backend.blur_pipeline.is_none());
        backend
            .ensure_scene_pipelines(&[DrawCommand::BeginLayer {
                options: Default::default(),
                bounds: None,
            }])
            .unwrap();
        assert!(backend.composite_pipeline.is_some());
        assert!(backend.blur_pipeline.is_some());
        assert!(backend.text_pipeline.is_none());
    }

    /// Layers retained by one frame must not leave the next one
    /// without targets, even when its pool holds only three.
    #[test]
    fn full_target_pool_is_reclaimed_before_failing() {
        let mut backend = match GpuBackend::new(320, 200, Color(0, 0, 0), 1.0) {
            Ok(backend) => backend,
            Err(error) => {
                assert!(
                    !std::env::var("KAIRUX_STRICT_GPU").is_ok_and(|v| v != "0"),
                    "Vulkan required for target pool test: {error:?}"
                );
                return;
            }
        };
        backend.target_pool = self::composition::TargetPool::with_limits(16, 3 * 320 * 256 * 12);
        let mut fonts = FontManager::new();
        for frame in 0..6u8 {
            let mut scene = vec![DrawCommand::Clear(Color(0, 0, 0))];
            for layer in 0..2u8 {
                scene.push(DrawCommand::BeginLayer {
                    options: Default::default(),
                    bounds: None,
                });
                scene.push(DrawCommand::FillRoundedRect {
                    rect: RoundedRect {
                        x: i128::from(layer) * 160,
                        y: 0,
                        width: 160,
                        height: 200,
                        radius: 0,
                    },
                    top: Color(frame, layer, 9),
                    bottom: Color(frame, layer, 9),
                });
                scene.push(DrawCommand::EndLayer);
            }
            backend.execute(&scene, &mut fonts).unwrap();
        }
        assert!(backend.target_pool.total_bytes() <= backend.target_pool.max_bytes());
    }

    #[test]
    fn gpu_error_classes_distinguish_fallback_from_fatal() {
        // REN-03 (M00.1): device-lost/OOM/surface-lost and
        // pool exhaustion may recover on CPU under Auto;
        // font/symbol/loader errors must propagate as-is.
        for code in [
            VK_ERROR_DEVICE_LOST,
            VK_ERROR_OUT_OF_HOST_MEMORY,
            VK_ERROR_OUT_OF_DEVICE_MEMORY,
            VK_ERROR_SURFACE_LOST_KHR,
        ] {
            assert!(
                gpu_error_fallback_eligible(&GpuError::Vk(code, "test")),
                "code {code} must be fallback-eligible"
            );
        }
        assert!(gpu_error_fallback_eligible(&GpuError::Unsupported(
            "pool exhausted".to_string()
        )));
        assert!(!gpu_error_fallback_eligible(&GpuError::Vk(
            VK_ERROR_OUT_OF_DATE_KHR_RESULT,
            "test"
        )));
        assert!(!gpu_error_fallback_eligible(&GpuError::SymbolMissing(
            "vkQueueSubmit"
        )));
        assert!(!gpu_error_fallback_eligible(&GpuError::LoaderNotFound(
            "libvulkan.so".to_string()
        )));
        // Mapping preserves font errors verbatim and
        // labels Vulkan failures as unsupported execution.
        let font_error = gpu_error_to_frame_error(GpuError::Font(
            crate::typography::FontManagerError::GlyphNotFound('x'),
        ));
        assert!(font_error.to_string().contains('x'));
        let vk_error =
            gpu_error_to_frame_error(GpuError::Vk(VK_ERROR_DEVICE_LOST, "vkQueueSubmit"));
        assert!(vk_error.to_string().contains("GPU execution failed"));
    }

    #[test]
    fn pack_gradient_kinds_and_stops() {
        let vertical = pack_vertical(Color(255, 0, 0), Color(0, 0, 255), 255);
        assert_eq!(vertical.kind, 0.0);
        assert_eq!(vertical.count, 0.0);

        let multi = pack_gradient(
            &Paint {
                brush: Brush::linear_multi(
                    Point::new(0.0, 0.0),
                    Point::new(10.0, 0.0),
                    vec![
                        GradientStop::new(0.0, Color(255, 0, 0)),
                        GradientStop::with_alpha(0.5, Color(0, 255, 0), 128),
                        GradientStop::new(1.0, Color(0, 0, 255)),
                    ],
                ),
                ..Paint::default()
            },
            crate::core::Transform2D::IDENTITY,
        )
        .expect("multi packs");
        assert_eq!(multi.kind, 1.0);
        assert_eq!(multi.count, 3.0);
        assert_eq!(multi.positions[1], 0.5);
        // Middle stop premultiplied at alpha 128: green ~0.5.
        assert!(
            (multi.stops[1][1] - 0.5).abs() < 0.01,
            "{:?}",
            multi.stops[1]
        );
        assert!((multi.stops[1][3] - 128.0 / 255.0).abs() < 0.01);

        let radial = pack_gradient(
            &Paint {
                brush: Brush::radial(
                    Point::new(5.0, 5.0),
                    10.0,
                    vec![GradientStop::new(0.0, Color(9, 9, 9))],
                ),
                ..Paint::default()
            },
            crate::core::Transform2D::from_translation(100.0, 50.0),
        )
        .expect("radial packs");
        assert_eq!(radial.kind, 2.0);
        assert_eq!(radial.center, [105.0, 55.0]);
        assert_eq!(radial.radius, 10.0, "radius stays local (axes carry scale)");
        assert_eq!(radial.from, [10.0, 0.0], "ellipse axis u = A*(r,0)");
        assert_eq!(radial.to, [0.0, 10.0], "ellipse axis v = A*(0,r)");

        // Anisotropic scale: axes stretch per-direction (the
        // shader solves rel = alpha*u + beta*v, t = |ab|).
        let scaled = pack_gradient(
            &Paint {
                brush: Brush::radial(
                    Point::new(5.0, 5.0),
                    10.0,
                    vec![GradientStop::new(0.0, Color(9, 9, 9))],
                ),
                ..Paint::default()
            },
            crate::core::Transform2D::from_scale(4.0, 1.0),
        )
        .expect("scaled radial packs");
        assert_eq!(scaled.from, [40.0, 0.0]);
        assert_eq!(scaled.to, [0.0, 10.0]);

        // KMF.3-H: linear packing stores the covector
        // g = A^-T d / (d.d); under diag(4, 1) with
        // d = (10, 10): g = (2.5, 10) / 200 = (0.0125, 0.05),
        // so device point (0, 10) evaluates t = 0.5 exactly
        // (device-endpoint projection would give 0.0588).
        let linear = pack_gradient(
            &Paint {
                brush: Brush::linear_multi(
                    Point::new(0.0, 0.0),
                    Point::new(10.0, 10.0),
                    vec![
                        GradientStop::new(0.0, Color(255, 255, 255)),
                        GradientStop::with_alpha(1.0, Color(255, 255, 255), 0),
                    ],
                ),
                ..Paint::default()
            },
            crate::core::Transform2D::from_scale(4.0, 1.0),
        )
        .expect("linear packs");
        assert_eq!(linear.from, [0.0, 0.0]);
        assert!(
            (linear.to[0] - 0.0125).abs() < 1e-7,
            "g.x: {}",
            linear.to[0]
        );
        assert!((linear.to[1] - 0.05).abs() < 1e-7, "g.y: {}", linear.to[1]);
        let t_at = linear.to[0] * 0.0 + linear.to[1] * 10.0;
        assert!((t_at - 0.5).abs() < 1e-6, "t at device (0,10): {t_at}");

        // More than 8 stops: None (never truncated).
        let many = pack_gradient(
            &Paint {
                brush: Brush::linear_multi(
                    Point::new(0.0, 0.0),
                    Point::new(1.0, 0.0),
                    (0..9)
                        .map(|i| GradientStop::new(i as f32 / 8.0, Color(0, 0, 0)))
                        .collect(),
                ),
                ..Paint::default()
            },
            crate::core::Transform2D::IDENTITY,
        );
        assert!(many.is_none());
    }

    #[test]
    fn path_rect_detection_accepts_only_axis_aligned_rects() {
        let mut rect = Path::new();
        rect.add_rect(Rect::new(10.0, 20.0, 30.0, 40.0));
        assert_eq!(
            path_rect_logical(&rect, crate::core::Transform2D::IDENTITY, 1.0),
            Some(Rect::new(10.0, 20.0, 30.0, 40.0))
        );
        assert_eq!(
            path_rect_logical(&rect, crate::core::Transform2D::IDENTITY, 2.0),
            Some(Rect::new(10.0, 20.0, 30.0, 40.0))
        );
        let mut circle = Path::new();
        circle.add_circle(Point::new(25.0, 25.0), 10.0);
        assert_eq!(
            path_rect_logical(&circle, crate::core::Transform2D::IDENTITY, 1.0),
            None
        );
        let rotated = crate::core::Transform2D::from_rotation(std::f32::consts::FRAC_PI_6);
        assert_eq!(path_rect_logical(&rect, rotated, 1.0), None);
    }

    #[test]
    fn cover_uv_crops_centered() {
        let (min, size) = cover_uv(200.0, 50.0, 100.0, 100.0);
        assert!((size[0] - 1.0).abs() < 1e-6);
        assert!((size[1] - 0.25).abs() < 1e-6);
        assert!((min[1] - 0.375).abs() < 1e-6);
        let (min, size) = cover_uv(100.0, 100.0, 50.0, 50.0);
        assert_eq!(min, [0.0, 0.0]);
        assert_eq!(size, [1.0, 1.0]);
        assert_eq!(cover_uv(0.0, 10.0, 10.0, 10.0), ([0.0, 0.0], [1.0, 1.0]));
    }

    #[test]
    fn scene_compat_classifies_operations() {
        assert_eq!(scene_unsupported_op(&[], 1.0, (100, 100), (100, 100)), None);
        let mut path = Path::new();
        path.add_circle(Point::new(5.0, 5.0), 3.0);
        // Vector paths (05C coverage masks) are supported.
        let scene = vec![DrawCommand::DrawPath {
            path: path.clone(),
            transform: crate::core::Transform2D::IDENTITY,
            paint: Paint::solid(Color(1, 2, 3)),
        }];
        assert_eq!(
            scene_unsupported_op(&scene, 1.0, (100, 100), (100, 100)),
            None
        );
        // Advanced blends are supported in 05D (snapshot
        // blending); >8 gradient stops stay unsupported.
        let scene = vec![DrawCommand::DrawPath {
            path: path.clone(),
            transform: crate::core::Transform2D::IDENTITY,
            paint: Paint {
                blend_mode: crate::core::BlendMode::Multiply,
                ..Paint::solid(Color(1, 2, 3))
            },
        }];
        assert_eq!(
            scene_unsupported_op(&scene, 1.0, (100, 100), (100, 100)),
            None
        );
        let stops: Vec<_> = (0..9)
            .map(|i| crate::core::GradientStop::new(i as f32 / 8.0, Color(1, 2, 3)))
            .collect();
        let scene = vec![DrawCommand::DrawPath {
            path,
            transform: crate::core::Transform2D::IDENTITY,
            paint: Paint {
                brush: crate::core::Brush::linear_multi(
                    Point::new(0.0, 0.0),
                    Point::new(10.0, 0.0),
                    stops,
                ),
                ..Paint::default()
            },
        }];
        assert_eq!(
            scene_unsupported_op(&scene, 1.0, (100, 100), (100, 100)),
            Some("DrawPath")
        );
        // Transformed clips (stencil) are supported.
        let scene = vec![
            DrawCommand::PushTransformedClip {
                rect: Rect::new(0.0, 0.0, 10.0, 10.0),
                transform: crate::core::Transform2D::IDENTITY,
            },
            DrawCommand::PopClip,
        ];
        assert_eq!(
            scene_unsupported_op(&scene, 1.0, (100, 100), (100, 100)),
            None
        );
        // Layers are supported in 05D; oversize layers
        // (beyond the CPU pixel cap) are rejected explicitly.
        let scene = vec![DrawCommand::BeginLayer {
            options: crate::core::LayerOptions::default(),
            bounds: Some(Rect::new(0.0, 0.0, 10.0, 10.0)),
        }];
        assert_eq!(
            scene_unsupported_op(&scene, 1.0, (100, 100), (100, 100)),
            None
        );
        let scene = vec![DrawCommand::BeginLayer {
            options: crate::core::LayerOptions::default(),
            bounds: Some(Rect::new(0.0, 0.0, 5000.0, 5000.0)),
        }];
        assert_eq!(
            scene_unsupported_op(&scene, 1.0, (6000, 6000), (6000, 6000)),
            Some("BeginLayer")
        );
    }
}
