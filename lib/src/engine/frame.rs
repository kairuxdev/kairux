use std::collections::HashMap;
use std::io::{self, Write};
use std::time::{Duration, Instant};

use crate::typography::{FontManager, FontManagerError};
use crate::{ButtonId, Color, ScrollId, View};

use super::backend::{CpuBackend, RenderBackend};
use super::commands::DrawCommand;
use super::compositor::Compositor;
use super::display_list::DisplayList;
use super::layout::Layout;
use super::layout_debug::{LayoutDebugConfig, OverflowReport};
use super::surface::{Clip, Surface};

/// Axis-aligned damage rectangle `(x0, y0, x1, y1)`.
type DamageRect = (i32, i32, i32, i32);
/// Stored per-node bounds entry: expanded rect, shallow
/// paint fingerprint, and whether the node paints itself.
type NodeBoundsEntry = (DamageRect, u64, bool);
/// Previous-frame node bounds by structural identity.
type NodeBoundsMap = HashMap<u64, NodeBoundsEntry>;

/// Exact point-in-clip test in layout space: with an inverse
/// transform the device point is mapped back first (M06.2);
/// singular inverses never reach here (registration skips
/// singular accumulations), but a missing inverse on a
/// transformed area also reads as no-hit rather than guessing.
pub(super) fn area_contains(
    clip: &Clip,
    inverse: Option<crate::core::Transform2D>,
    x: usize,
    y: usize,
) -> bool {
    match inverse {
        None => clip.contains(x, y),
        Some(inverse) => {
            // Stored inverse already maps device → layout.
            let layout = inverse.map_point(crate::core::Point::new(x as f32, y as f32));
            layout.x >= clip.left as f32
                && layout.y >= clip.top as f32
                && layout.x < clip.right as f32
                && layout.y < clip.bottom as f32
        }
    }
}

pub(super) struct HitArea {
    pub(super) id: ButtonId,
    pub(super) clip: Clip,
    /// Device→layout inverse when registered under a render
    /// transform (M06.2); `None` = axis-aligned identity.
    pub(super) inverse: Option<crate::core::Transform2D>,
}

/// Typographic hit areas recorded when painting a text
/// field: `(byte_offset, absolute_x, absolute_y)` per
/// boundary, `y` being the visual line top.
pub(super) struct TextHitArea {
    pub(super) id: ButtonId,
    pub(super) positions: Vec<(usize, i128, i128)>,
    /// Visual line height in logical px (at least 1).
    pub(super) line_height: i128,
    /// Device→layout inverse under a render transform.
    pub(super) inverse: Option<crate::core::Transform2D>,
}

pub(super) struct DetectorArea {
    pub(super) key: crate::widgets::WidgetKey,
    pub(super) clip: Clip,
    /// Device→layout inverse under a render transform.
    pub(super) inverse: Option<crate::core::Transform2D>,
}

#[derive(Clone, Copy)]
pub(crate) struct ScrollArea {
    pub(crate) id: ScrollId,
    pub(crate) clip: Clip,
    /// Device→layout inverse under a render transform.
    pub(crate) inverse: Option<crate::core::Transform2D>,
    /// Device-space AABB of the transformed viewport
    /// (broad phase for inverse hit tests).
    pub(crate) device_aabb: Option<crate::core::Rect>,
    pub(crate) direction: crate::core::ScrollDirection,
    pub(crate) physics: crate::core::ScrollPhysics,
    pub(crate) max_offset: (f32, f32),
    pub(crate) viewport: (usize, usize),
    pub(crate) content_extent: (usize, usize),
}

/// Canonical scroll state for one container (M05.3, ADR-019):
/// logical position (always clamped per physics at consumption)
/// plus visual-only overscroll beyond the bounds. Units are
/// logical pixels; fractions are preserved for physics.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ScrollState {
    pub(crate) position: (f32, f32),
    pub(crate) overscroll: (f32, f32),
}

impl ScrollState {
    /// Effective paint/hit offset: position plus overscroll.
    pub(crate) fn effective(&self) -> (f32, f32) {
        (
            self.position.0 + self.overscroll.0,
            self.position.1 + self.overscroll.1,
        )
    }
}

/// Retention budget for owned commands (M06.3): scenes whose
/// retained list would exceed either bound skip retention (and
/// therefore reuse/partial on the next frame) instead of growing
/// memory without limit.
const MAX_RETAINED_COMMANDS: usize = 100_000;
const MAX_RETAINED_BYTES: usize = 8 * 1024 * 1024;

/// Maximum visual overscroll in logical pixels (M05.3).
pub(crate) const MAX_OVERSCROLL_LOGICAL_PX: f32 = 120.0;

/// Resistance applied when converting leftover drag delta into
/// visual overscroll (M05.3): half of the delta becomes overscroll.
pub(crate) const OVERSCROLL_RESISTANCE: f32 = 0.5;

/// Result of one axis-aware scroll consumption (M05.3).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ScrollApply {
    /// Innermost container that moved (logical or overscroll).
    pub first_moved: Option<ScrollId>,
}

/// Measurements of the last render (diagnostics; see Gallery).
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStats {
    /// Measure-and-arrange time (`Layout`).
    pub layout_duration: Duration,
    /// DisplayList emission time (compositor).
    pub composition_duration: Duration,
    /// Execution time in the backend (CPU raster).
    pub raster_duration: Duration,
    /// Commands emitted in the last frame.
    pub draw_commands: usize,
    /// Bytes retained by the command Vec (capacity × size).
    pub display_list_bytes: usize,
    /// Deepest simultaneous layer nesting in the last frame.
    pub layers_active_max: usize,
    /// Layers completed in the last frame.
    pub layers_completed: usize,
    /// Intermediate surfaces allocated (backend lifetime).
    pub surfaces_allocated: u64,
    /// Pool checkouts served by a retained buffer (lifetime).
    pub surfaces_reused: u64,
    /// Bytes in live layer surfaces plus the retained pool.
    pub intermediate_bytes: usize,
    /// Peak intermediate bytes during the last frame.
    pub peak_intermediate_bytes: usize,
    /// Time compositing finished layers onto their parents.
    pub layer_composite_duration: Duration,
    /// Time in filters (blur/shadow/backdrop).
    pub filter_duration: Duration,
    /// Pixels touched by layer compositing/filtering.
    pub pixels_processed: u64,
    /// Premultiplied bytes copied into CPU backdrop snapshots
    /// during the last frame (region-sized; 0 on GPU).
    pub backdrop_snapshot_bytes: usize,
    /// Images drawn upscaled beyond 1.25x their source
    /// pixels in the last frame (CPU backend): the
    /// fixed-size-raster pixelation warning.
    pub image_upscale_warnings: usize,
    /// GPU draw calls submitted in the last frame (0 on CPU).
    pub gpu_draw_calls: usize,
    /// GPU memory held by the backend (0 on CPU).
    pub gpu_memory_bytes: usize,
    /// Unsupported operations skipped in the last frame.
    pub gpu_unsupported_count: u64,
    /// Time spent inside `vkQueueSubmit` (submission only,
    /// not GPU execution time).
    pub gpu_submit_duration: Duration,
    /// CPU time waiting on the previous frame's fence.
    pub gpu_fence_wait_duration: Duration,
    /// Explicit readback time in finish_frame (0 when the
    /// frame was presented natively without readback).
    pub gpu_readback_duration: Duration,
    /// GPU execution time from timestamp queries (ns; 0 when
    /// unavailable). Device time, not submission time.
    pub gpu_time_ns: u64,
    /// Rect batches submitted in the last frame.
    pub gpu_batches: usize,
    /// Successful GPU queue submissions (backend lifetime).
    pub gpu_submissions: u64,
    /// Layer pool allocation failures propagated as errors
    /// (backend lifetime).
    pub layer_alloc_failures: u64,
    /// Current vector-coverage SSBO capacity in bytes.
    pub coverage_ssbo_bytes: usize,
    /// Textures held in the GPU cache.
    pub gpu_textures: usize,
    /// Text draw calls in the last frame.
    pub gpu_text_draw_calls: usize,
    /// Glyphs in the GPU atlas.
    pub gpu_atlas_glyphs: usize,
    /// Vector triangles drawn in the last frame.
    pub gpu_vector_triangles: usize,
    /// CPU mask rasterization time in the last frame.
    pub gpu_tessellation_duration: Duration,
    /// Layers composited in the last frame.
    pub gpu_layers_completed: usize,
    /// Text/blend segment copies in the last frame.
    pub gpu_text_segment_copies_frame: u64,
    /// Peak pooled render-target bytes in the last frame.
    pub gpu_target_bytes_peak: usize,
    /// Monotonic id of the last rendered frame (0 before any).
    pub frame_id: u64,
    /// Wall time of the whole Frame::render_revealing call
    /// (layout + composition + backend execute + finish).
    /// Stage durations may overlap (backend raster includes
    /// submission waits), so stages do not sum to this total.
    pub total_duration: Duration,
    /// GPU execution time from timestamp queries. `None`
    /// when timestamps are unavailable (CPU backend, mirror
    /// mode without written queries, zero timestamp period).
    pub gpu_execution_duration: Option<Duration>,
    /// Submission `gpu_execution_duration` belongs to
    /// (`Some` iff the duration is available; M09.3).
    pub gpu_execution_submission: Option<u64>,
    /// CPU time inside vkAcquireNextImageKHR (native mode;
    /// `None` in mirror/CPU mode).
    pub gpu_acquire_duration: Option<Duration>,
    /// CPU time inside vkQueuePresentKHR (native mode; zero
    /// in mirror/CPU mode).
    pub gpu_present_duration: Duration,
    /// Frames skipped at acquire (backend lifetime).
    pub gpu_frames_skipped: u64,
    /// Layout-cache subtree hits in this frame (06B).
    pub layout_cache_hits: u64,
    /// Layout-cache misses (nodes actually measured) this frame.
    pub layout_cache_misses: u64,
    /// Merged damage regions vs the previous frame (06B).
    pub damage_regions: usize,
    /// Percentage of the viewport covered by damage (100 = full).
    pub damage_area_percent: f64,
    /// True when damage escalated to the full viewport.
    pub damage_full: bool,
    /// True when this frame was actually rasterized partially
    /// (06C: CPU partial / GPU persistent-target present).
    pub partial_raster: bool,
    /// True when this frame reused retained pixels through an
    /// integral scroll blit plus exposed-strip partial replay
    /// (KPA-II.4B). False on every other plan.
    pub scroll_blit: bool,
    /// True when the previous frame's pixels were reused
    /// wholesale (no backend execution this frame).
    pub reused_frame: bool,
    /// Commands avoided by retention/partial execution.
    pub commands_reused: usize,
    /// Commands actually executed by the backend.
    pub commands_executed: usize,
    /// Retained owned commands currently held.
    pub retained_commands: usize,
    /// Approximate retained owned-command bytes.
    pub retained_bytes: usize,
    /// Plan requested for this frame before backend gates:
    /// "reuse", "partial" or "full".
    pub requested_plan: &'static str,
    /// Plan actually executed (differs from requested when a
    /// gate or an execution fallback downgraded the frame).
    pub executed_plan: &'static str,
    /// Commands scanned by the backend this frame (0 on reuse:
    /// composition is skipped entirely).
    pub commands_scanned: usize,
    /// Draw commands skipped by partial bounds filtering.
    pub commands_skipped: usize,
    /// Pixels covered by the damage union (viewport area when
    /// the frame escalated to full damage).
    pub damage_pixels: usize,
    /// Why the executed plan was downgraded ("none" when the
    /// requested plan executed as-is).
    pub fallback_reason: &'static str,
    /// Retention evictions caused by the byte/count budget
    /// (backend lifetime).
    pub retained_evictions: u64,
    /// Backend render-target generation: increments whenever
    /// retained pixels are invalidated by a resize, surface
    /// recreation or device-loss class event.
    pub render_target_generation: u64,
    /// Layer-cache hits (backend lifetime cumulative).
    pub layer_cache_hits: u64,
    /// Layer-cache misses (backend lifetime cumulative).
    pub layer_cache_misses: u64,
    /// Effective vector coverage mode name (06D).
    pub vector_mode: &'static str,
    /// Native GPU coverage jobs (backend lifetime cumulative).
    pub vector_jobs_gpu: u64,
    /// Hybrid CPU-rasterized coverage jobs (cumulative).
    pub vector_jobs_hybrid: u64,
    /// Jobs routed hybrid despite GPU/Auto mode (cumulative).
    pub vector_fallbacks: u64,
    /// Compute dispatches recorded (cumulative).
    pub vector_dispatches: u64,
    /// Total edges submitted to compute (cumulative).
    pub vector_edges: u64,
    /// Why this backend was selected (06F adaptive policy):
    /// "explicit-cpu", "explicit-gpu", "auto-gpu-hardware",
    /// "auto-software-gpu", "auto-gpu-unavailable",
    /// "auto-cpu-no-vulkan-feature" or
    /// "auto-fallback-unsupported".
    pub backend_reason: &'static str,
}

/// Real GPU facts of the active backend (diagnostics).
/// Empty/default on CPU. Draw calls and memory report what
/// the last frame actually submitted/allocated; submission
/// time is CPU time inside `vkQueueSubmit`, not GPU time.
#[derive(Clone, Debug, Default)]
pub struct GpuInfo {
    /// True when the active backend is the Vulkan backend.
    pub available: bool,
    /// `VkPhysicalDevice` name (e.g. "AMD Radeon 610M ...").
    pub device_name: String,
    /// "Discrete GPU" / "Integrated GPU" / "Virtual GPU" /
    /// "Software (CPU)" / "Other".
    pub device_type: String,
    /// Vulkan API version of the device, decoded "1.x.y".
    pub api_version: String,
    /// Queried compute limits (KMF.8A): max workgroup count
    /// per dimension and invocations per workgroup.
    pub max_compute_workgroup_count: [u32; 3],
    pub max_compute_workgroup_invocations: u32,
    /// Draw calls submitted in the last frame.
    pub draw_calls: usize,
    /// Bytes of GPU resources currently held.
    pub memory_bytes: usize,
    /// KGA.2 spatial GPU meshes cached (0 when unused).
    pub spatial_meshes: usize,
    /// Requested live spatial vertex-buffer bytes.
    pub spatial_vertex_bytes: usize,
    /// Requested live spatial index-buffer bytes.
    pub spatial_index_bytes: usize,
    /// Live spatial vertex alloc bytes (Vulkan requirements).
    pub spatial_vertex_alloc_bytes: usize,
    /// Live spatial index alloc bytes (Vulkan requirements).
    pub spatial_index_alloc_bytes: usize,
    /// Spatial buffers pending deferred retirement.
    pub spatial_retired_bytes: usize,
    /// Completed spatial mesh uploads.
    pub spatial_uploads: u64,
    /// 3D views drawn so far. Views that did not change reuse
    /// their picture and do not count.
    pub spatial_views_drawn: u64,
    /// Selected spatial depth format (VkFormat; 0 = none).
    pub spatial_depth_format: u32,
    /// Spatial target extent (0 = not allocated).
    pub spatial_target_width: u32,
    pub spatial_target_height: u32,
    /// Allocated spatial target bytes (memory requirements).
    pub spatial_target_bytes: usize,
    /// Summary of skipped operations ("DrawPath×3, ...").
    pub unsupported_ops: String,
    /// Total skipped operations in the last frame.
    pub unsupported_count: u64,
    /// CPU time inside `vkQueueSubmit` at the last submit.
    pub submit_duration: Duration,
    /// Command preparation time (pre-scan/capacity/upload).
    pub prep_duration: Duration,
    /// Command recording time (begin..end of recording).
    pub record_duration: Duration,
    /// Time waiting on the previous frame's fence.
    pub fence_wait_duration: Duration,
    /// Explicit readback time (finish_frame).
    pub readback_duration: Duration,
    /// GPU execution nanoseconds from timestamp queries
    /// (0 = unavailable on this device/queue).
    pub gpu_time_ns: u64,
    /// Submission `gpu_time_ns` was measured from
    /// (0 = no valid read yet; M09.3 attribution).
    pub gpu_time_submission: u64,
    /// Explicit readbacks performed (backend lifetime).
    pub readbacks: u64,
    /// Bytes transferred GPU->CPU by the last readback.
    pub transfer_bytes: u64,
    /// CPU time inside `vkQueuePresentKHR` (native mode).
    pub present_duration: Duration,
    /// CPU time inside `vkAcquireNextImageKHR` (native mode;
    /// `None` in mirror/CPU mode).
    pub acquire_duration: Option<Duration>,
    /// "native" (swapchain) or "cpu-mirror" (readback).
    pub present_mode: String,
    /// Swapchain images alive (0 in mirror mode).
    pub swapchain_images: usize,
    /// Frames in flight (2 native, 1 mirror).
    pub frames_in_flight: usize,
    /// Frames skipped at acquire (timeout/hidden window).
    pub skipped_frames: u64,
    /// Swapchain recreations (backend lifetime; 0 in mirror mode).
    pub swapchain_recreations: u64,
    /// Main framebuffer bytes (color + depth/stencil + scratch).
    pub memory_framebuffer_bytes: usize,
    /// Geometry/staging buffer bytes (vertex/index/clip/effect).
    pub memory_vertex_bytes: usize,
    /// Glyph atlas page bytes (live + retired pages).
    pub memory_atlas_bytes: usize,
    /// Texture cache bytes (live entries).
    pub memory_texture_bytes: usize,
    /// Vector mask cache bytes (live entries).
    pub memory_mask_bytes: usize,
    /// Render-target pool bytes (in use + retained + pending).
    pub memory_pool_bytes: usize,
    /// Render targets destroyed (backend lifetime).
    pub targets_destroyed: u64,
    /// Aggregate cache budget ceiling in bytes (05E budget).
    pub budget_aggregate_bytes: usize,
    /// True when bounded subsystems exceed the aggregate
    /// budget (should not happen; reported, never hidden).
    pub budget_exceeded: bool,
    /// Peak total GPU bytes held this session.
    pub memory_peak_bytes: usize,
    /// Pool acquisitions that missed exact-size reuse.
    pub pool_reuse_misses: u64,
    /// Retained-layer cache hits (lifetime).
    pub layer_cache_hits: u64,
    /// Retained-layer cache misses (lifetime).
    pub layer_cache_misses: u64,
    /// Retained layer entries currently held.
    pub retained_layers: usize,
    /// Swapchain format name (e.g. "B8G8R8A8_UNORM"; empty in mirror mode).
    pub surface_format: String,
    /// Surface pre-transform name (e.g. "IDENTITY"; empty in mirror mode).
    pub surface_transform: String,
    /// Textures currently in the GPU texture cache.
    pub textures: usize,
    /// Glyph atlas pages alive.
    pub atlas_pages: usize,
    /// Glyphs in the atlas.
    pub atlas_glyphs: usize,
    /// Atlas cache hits (lifetime).
    pub atlas_hits: u64,
    /// Atlas cache misses (lifetime).
    pub atlas_misses: u64,
    /// Atlas upload batches (lifetime).
    pub atlas_uploads: u64,
    /// Bytes uploaded to the atlas (lifetime).
    pub atlas_upload_bytes: u64,
    /// Glyphs evicted by atlas flushes (lifetime).
    pub atlas_evictions: u64,
    /// Text draw calls in the last frame.
    pub text_draw_calls: usize,
    /// Coverage masks currently in the path-mask cache.
    pub path_masks: usize,
    /// Path-mask cache hits (lifetime).
    pub mask_hits: u64,
    /// Path-mask cache misses (lifetime).
    pub mask_misses: u64,
    /// Vector triangles drawn in the last frame.
    pub vector_triangles: usize,
    /// CPU mask rasterization time in the last frame.
    pub tessellation_duration: Duration,
    /// Vector coverage mode name ("auto"/"gpu"/"hybrid").
    pub vector_mode: &'static str,
    /// Selected queue family also supports compute (06D).
    pub compute_supported: bool,
    /// Native GPU coverage jobs (lifetime cumulative).
    pub vector_jobs_gpu: u64,
    /// Hybrid CPU-rasterized mask jobs (cumulative).
    pub vector_jobs_hybrid: u64,
    /// Fallback jobs in GPU/Auto mode (cumulative).
    pub vector_fallbacks: u64,
    /// Last fallback reason ("no-compute", "edge-limit"...).
    pub vector_fallback_last: &'static str,
    /// Edges submitted to compute (cumulative).
    pub vector_edges: u64,
    /// Banded edge references submitted (KMF.8, cumulative).
    pub vector_edge_refs: u64,
    /// Coverage bands dispatched (KMF.8, cumulative).
    pub vector_bands: u64,
    /// Estimated sample evaluations, last frame (KMF.8).
    pub vector_est_work: u64,
    /// Compute dispatches recorded (cumulative).
    pub vector_dispatches: u64,
    /// Edge bytes uploaded to the GPU (cumulative).
    pub vector_geometry_bytes: u64,
    /// CPU geometry-preparation time, last frame.
    pub vector_geometry_duration: Duration,
    /// Coverage dispatch submit+wait wall time, last frame
    /// (CPU time; not a measured GPU timestamp).
    pub vector_coverage_duration: Duration,
    /// Text/blend segment snapshot copies (backend lifetime).
    pub text_segment_copies: u64,
    /// Text/blend segment snapshot copies in the last frame.
    pub text_segment_copies_frame: u64,
    /// Bytes copied by segment snapshots (backend lifetime).
    pub text_segment_bytes: u64,
    /// Layers composited in the last frame.
    pub layers_completed: usize,
    /// Deepest layer nesting in the last frame.
    pub layer_depth_max: usize,
    /// Effect passes recorded in the last frame.
    pub effect_passes: usize,
    /// GPU time in Gaussian blur passes (timestamps;
    /// zero = unavailable or no such passes).
    pub blur_duration: Duration,
    /// GPU time in shadow passes (timestamps).
    pub shadow_duration: Duration,
    /// GPU time in opacity-mask passes (timestamps).
    pub mask_duration: Duration,
    /// GPU time in backdrop blur (timestamps).
    pub backdrop_duration: Duration,
    /// GPU time in layer compositing (timestamps).
    pub composite_duration: Duration,
    /// Pixels touched by layer/effect processing (last frame).
    pub pixels_processed: u64,
    /// Render targets currently checked out by layers.
    pub targets_active: usize,
    /// Render targets allocated (backend lifetime).
    pub targets_allocated: u64,
    /// Render target checkouts served by reuse (lifetime).
    pub targets_reused: u64,
    /// Bytes in targets currently in use by layers.
    pub target_bytes_in_use: usize,
    /// Bytes in retained (free) pooled targets.
    pub target_bytes_retained: usize,
    /// Bytes in targets pending deferred destruction.
    pub target_bytes_pending: usize,
    /// Peak pooled target bytes during the last frame.
    pub target_bytes_peak: usize,
    /// Descriptor sets currently live across all caches.
    pub descriptor_sets_live: usize,
    /// Texture cache hits (lifetime).
    pub texture_hits: u64,
    /// Texture cache misses / uploads (lifetime).
    pub texture_misses: u64,
    /// Rect batches submitted in the last frame.
    pub batches: usize,
    /// Successful queue submissions (backend lifetime).
    pub submissions: u64,
    /// Layer pool acquisitions that failed and propagated as
    /// errors instead of dropping content (lifetime).
    pub layer_alloc_failures: u64,
    /// Current vector-coverage SSBO capacity in bytes.
    pub coverage_ssbo_bytes: usize,
    /// GPU errors observed (backend lifetime).
    pub errors: u64,
    /// Most recent GPU error message, when any.
    pub last_error: String,
}

/// Graphics context and engine orchestrator.
///
/// Owns the rendering backend (currently the CPU backend, owner of its
/// `Surface`), the application's single `FontManager`
/// — its registered fonts and glyph cache persist
/// for the lifetime of the frame and are reused across renders; a
/// manager is never created per character, widget or frame — and the
/// interaction and scroll state between renders.
pub struct Frame {
    backend: Box<dyn RenderBackend>,
    hit_areas: Vec<HitArea>,
    /// Gesture detector hit areas from the last render (M05.2);
    /// cleared with the button hit areas.
    detector_areas: Vec<DetectorArea>,
    /// Semantics nodes collected by the last render
    /// (Phase 07G); cleared with the hit areas.
    semantics_nodes: Vec<crate::widgets::SemanticsNode>,
    /// Collect scrolled-out content too (assistive
    /// technology connected).
    semantics_offscreen: bool,
    /// Node outlined for assistive technology, and the
    /// outline drawn by the last composition.
    semantics_highlight: Option<crate::widgets::SemanticsId>,
    prev_highlight: Option<DamageRect>,
    scroll_areas: Vec<ScrollArea>,
    scroll_states: HashMap<ScrollId, ScrollState>,
    text_areas: Vec<TextHitArea>,
    pressed: Option<ButtonId>,
    typography: FontManager,
    last_stats: FrameStats,
    /// Strict GPU: reject scenes with unsupported operations
    /// instead of rendering them partially (see
    /// `with_backend_preference`).
    strict_gpu: bool,
    /// Original backend preference (06F adaptive policy).
    backend_preference: crate::BackendPreference,
    /// Selection reason recorded in frame statistics.
    backend_reason: &'static str,
    /// Auto already transitioned to CPU for a scene the GPU
    /// backend rejected; never switches back (no flip-flop).
    auto_resolved_cpu: bool,
    /// Monotonic rendered-frame counter (FrameStats::frame_id).
    frame_counter: u64,
    /// Incremental layout cache (06B); bypassable for the
    /// full reference path.
    layout_cache: super::layout_cache::LayoutCache,
    layout_cache_enabled: bool,
    /// Previous frame's absolute node bounds by identity
    /// path (damage tracking baseline).
    prev_bounds: NodeBoundsMap,
    /// Whether the previous computed frame contained a render
    /// transform (M06.2): forces full damage while either side
    /// is transformed, since layout-space damage rects cannot
    /// bound transformed pixels safely.
    prev_had_transform: bool,
    /// Retained-frame accounting + its plan key (06C):
    /// (layout hash, paint hash, font generation,
    /// pressed hash, scroll hash) of the last executed frame.
    /// KPA-06A: only the (count, estimated bytes) scalars are
    /// kept — the owned command clone they used to summarize
    /// had no execution consumer (reuse keeps backend pixels,
    /// partial executes from the fresh list), so retaining it
    /// only duplicated payloads every executed frame.
    prev_retained_commands: usize,
    prev_retained_bytes: usize,
    prev_paint_key: Option<PaintKey>,
    /// Previous executed frame's command list, retained for
    /// scroll-blit equivalence checks (KPA-II.4B). Moved (not
    /// cloned) after successful execution under the same
    /// count/byte budget as paint-key retention; dropped on
    /// any invalidation that clears `prev_paint_key` for
    /// backend/resource reasons.
    prev_commands: Option<super::display_list::DisplayList>,
    /// Physical dimensions + density bits of the frame that
    /// produced `prev_commands` (blit eligibility).
    prev_blit_dims: Option<(usize, usize, u32)>,
    /// Font generation of the frame that produced
    /// `prev_commands` (blit eligibility).
    prev_font_generation: u64,
    /// Command count of the last executed frame (valid even
    /// when retention was evicted by the byte budget).
    prev_draw_commands: usize,
    /// Retention evictions by the byte/count budget (lifetime).
    retained_evictions: u64,
    prev_scroll_offsets: HashMap<ScrollId, ScrollState>,
    /// Layout debug inspector configuration (Phase
    /// 07H.2); acted on only in debug builds.
    layout_debug: LayoutDebugConfig,
    /// Unconsumed window insets for `SafeArea` nodes
    /// (Phase 07H.2): set by the Runtime from window
    /// insets minus host-consumed area, plus overlay
    /// keyboard occlusion. Zero in direct Frame use
    /// unless installed via `set_safe_insets`.
    safe_insets: crate::widgets::WindowInsets,
    /// Overflow reports of the last render (debug builds
    /// with the overflow inspector on; empty otherwise).
    overflow_reports: Vec<OverflowReport>,
    /// Inspector capture state (M09.2): explicit opt-in,
    /// bounded node limit, latest raw snapshot.
    inspector_enabled: bool,
    inspector_limit: usize,
    inspector_raw: Option<crate::widgets::inspector::RawInspectorSnapshot>,
    /// Previous render's reports, for once-per distinct
    /// change logging (never per-frame spam).
    last_overflow_reports: Vec<OverflowReport>,
}

/// Walks a measured layout collecting `LayoutBuilder`
/// markers and the local constraints each marked node
/// was measured with (Phase 07H.2).
fn collect_layout_builder_constraints(
    layout: &Layout<'_>,
    collected: &mut HashMap<crate::widgets::WidgetKey, crate::BoxConstraints>,
) {
    if let Some(key) = &layout.view.layout_builder_key {
        collected.insert(key.clone(), layout.local_constraints);
    }
    for (_, _, child) in &layout.children {
        collect_layout_builder_constraints(child, collected);
    }
}

impl Frame {
    pub fn new(width: usize, height: usize, background: Color) -> io::Result<Self> {
        let surface = Surface::new(width, height, background)?;
        Self::from_backend(Box::new(CpuBackend::new(surface)), false)
    }

    /// Creates a frame with an explicit backend preference.
    /// `Gpu` fails with `Unsupported` when Vulkan is disabled
    /// at build time or no compatible device/context can be
    /// created (no silent fallback: the caller decides).
    /// `Auto` (06F) probes once at creation: Vulkan on
    /// eligible hardware (never on software/CPU Vulkan
    /// implementations), CPU otherwise; if an Auto-selected
    /// GPU backend later rejects a scene, the frame
    /// transitions permanently to CPU for that frame onward
    /// (state preserved, reason recorded) instead of
    /// alternating or erroring.
    pub fn with_backend_preference(
        width: usize,
        height: usize,
        background: Color,
        preference: crate::BackendPreference,
    ) -> io::Result<Self> {
        match preference {
            crate::BackendPreference::Cpu => Self::new(width, height, background),
            crate::BackendPreference::Gpu => {
                #[cfg(feature = "vulkan")]
                {
                    let backend = super::backend::GpuBackend::new(width, height, background, 1.0)
                        .map_err(io::Error::from)?;
                    let mut frame = Self::from_backend(Box::new(backend), true)?;
                    frame.backend_preference = preference;
                    frame.backend_reason = "explicit-gpu";
                    Ok(frame)
                }
                #[cfg(not(feature = "vulkan"))]
                {
                    let _ = (width, height, background);
                    Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "GPU backend requires the `vulkan` Cargo feature",
                    ))
                }
            }
            crate::BackendPreference::Auto => {
                #[cfg(feature = "vulkan")]
                {
                    match super::backend::GpuBackend::new(width, height, background, 1.0) {
                        Ok(backend)
                            if super::backend::auto_gpu_eligible(backend.device_type_code()) =>
                        {
                            let mut frame = Self::from_backend(Box::new(backend), false)?;
                            frame.backend_preference = preference;
                            frame.backend_reason = "auto-gpu-hardware";
                            Ok(frame)
                        }
                        Ok(_software) => {
                            let mut frame = Self::new(width, height, background)?;
                            frame.backend_preference = preference;
                            frame.backend_reason = "auto-software-gpu";
                            frame.auto_resolved_cpu = true;
                            Ok(frame)
                        }
                        Err(_) => {
                            let mut frame = Self::new(width, height, background)?;
                            frame.backend_preference = preference;
                            frame.backend_reason = "auto-gpu-unavailable";
                            frame.auto_resolved_cpu = true;
                            Ok(frame)
                        }
                    }
                }
                #[cfg(not(feature = "vulkan"))]
                {
                    let mut frame = Self::new(width, height, background)?;
                    frame.backend_preference = preference;
                    frame.backend_reason = "auto-cpu-no-vulkan-feature";
                    frame.auto_resolved_cpu = true;
                    Ok(frame)
                }
            }
        }
    }

    /// Permanent Auto transition to the CPU backend after a
    /// GPU-rejected scene: typography, layout cache and
    /// widget state live on the Frame and are preserved;
    /// retained GPU pixels are invalidated (full redraw).
    fn transition_to_cpu(&mut self) {
        let (pw, ph) = self.backend.pixel_dimensions();
        let density = self.backend.density();
        let background = self.backend.background_color();
        if let Ok(mut surface) = Surface::new(pw.max(1), ph.max(1), background) {
            let _ = surface.resize_physical_with_density(pw.max(1), ph.max(1), density);
            self.backend = Box::new(CpuBackend::new(surface));
        }
        self.strict_gpu = false;
        self.auto_resolved_cpu = true;
        self.backend_reason = "auto-fallback-unsupported";
        self.prev_retained_commands = 0;
        self.prev_retained_bytes = 0;
        self.prev_paint_key = None;
        self.prev_commands = None;
        self.prev_blit_dims = None;
        self.prev_draw_commands = 0;
        self.prev_bounds.clear();
    }

    /// Effective backend selection reason (see `FrameStats`).
    pub fn backend_reason(&self) -> &'static str {
        self.backend_reason
    }

    fn from_backend(
        backend: Box<dyn super::backend::RenderBackend>,
        strict_gpu: bool,
    ) -> io::Result<Self> {
        let typography = FontManager::with_builtin_fonts().map_err(io::Error::other)?;
        Ok(Self {
            backend,
            hit_areas: Vec::new(),
            detector_areas: Vec::new(),
            semantics_nodes: Vec::new(),
            semantics_offscreen: false,
            semantics_highlight: None,
            prev_highlight: None,
            scroll_areas: Vec::new(),
            scroll_states: HashMap::new(),
            text_areas: Vec::new(),
            pressed: None,
            typography,
            last_stats: FrameStats::default(),
            strict_gpu,
            backend_preference: crate::BackendPreference::Cpu,
            backend_reason: "explicit-cpu",
            auto_resolved_cpu: false,
            frame_counter: 0,
            layout_cache: super::layout_cache::LayoutCache::default(),
            layout_cache_enabled: true,
            prev_bounds: std::collections::HashMap::new(),
            prev_had_transform: false,
            prev_retained_commands: 0,
            prev_retained_bytes: 0,
            prev_paint_key: None,
            prev_commands: None,
            prev_blit_dims: None,
            prev_font_generation: 0,
            prev_draw_commands: 0,
            retained_evictions: 0,
            prev_scroll_offsets: HashMap::new(),
            layout_debug: LayoutDebugConfig::default(),
            safe_insets: crate::widgets::WindowInsets::ZERO,
            overflow_reports: Vec::new(),
            inspector_enabled: false,
            inspector_limit: 4096,
            inspector_raw: None,
            last_overflow_reports: Vec::new(),
        })
    }

    /// Persistent typographic manager for this surface.
    pub fn typography(&self) -> &FontManager {
        &self.typography
    }

    /// Mutable access to the persistent typographic manager.
    pub fn typography_mut(&mut self) -> &mut FontManager {
        &mut self.typography
    }

    /// User text scale in effect (1.0 by default).
    pub fn text_scale(&self) -> f32 {
        self.typography.text_scale()
    }

    /// Scales every text view, including explicit sizes, except
    /// styles that opt out with `TextStyle::scales_with_system`.
    /// Text drawn by custom painters is left to the painter.
    /// Values clamp to `0.5..=4.0`; non-finite or non-positive
    /// values are ignored. Returns whether the scale changed.
    pub fn set_text_scale(&mut self, scale: f32) -> bool {
        if !scale.is_finite() || scale <= 0.0 {
            return false;
        }
        let scale = scale.clamp(0.5, 4.0);
        if scale == self.typography.text_scale() {
            return false;
        }
        self.typography.set_text_scale(scale);
        self.invalidate_incremental_caches();
        true
    }

    /// Installs the layout debug inspector configuration
    /// (Phase 07H.2). In release builds the value is
    /// stored but never acted on: no drawing, collection
    /// or allocation happens for it.
    pub fn set_layout_debug(&mut self, config: LayoutDebugConfig) {
        self.layout_debug = config;
    }

    /// Current layout debug inspector configuration.
    pub fn layout_debug(&self) -> LayoutDebugConfig {
        self.layout_debug
    }

    /// Installs the unconsumed window insets `SafeArea`
    /// nodes pad against (Phase 07H.2), in logical px.
    /// The Runtime derives these from host window insets
    /// minus the area the host frame already excludes,
    /// plus overlay-keyboard occlusion.
    pub fn set_safe_insets(&mut self, insets: crate::widgets::WindowInsets) {
        self.safe_insets = insets;
    }

    /// Unconsumed safe insets currently installed.
    pub fn safe_insets(&self) -> crate::widgets::WindowInsets {
        self.safe_insets
    }

    /// Overflow reports from the last render (Phase
    /// 07H.2). Populated only in debug builds with the
    /// overflow inspector enabled; empty otherwise.
    pub fn overflow_reports(&self) -> &[OverflowReport] {
        &self.overflow_reports
    }

    /// Enables inspector capture for subsequent frames
    /// (debug builds only; stored but inert in release).
    pub(crate) fn set_inspector_enabled(&mut self, enabled: bool) {
        self.inspector_enabled = enabled;
        if enabled {
            // Force the next frame to compose (and thus
            // capture) instead of reusing the previous one.
            self.prev_paint_key = None;
        } else {
            self.inspector_raw = None;
        }
    }

    pub(crate) fn set_inspector_limit(&mut self, limit: usize) {
        self.inspector_limit = limit.max(1);
    }

    pub(crate) fn inspector_enabled(&self) -> bool {
        self.inspector_enabled
    }

    pub(crate) fn inspector_raw(&self) -> Option<&crate::widgets::inspector::RawInspectorSnapshot> {
        self.inspector_raw.as_ref()
    }

    /// Measures `root` at the frame size (no painting)
    /// and collects the local constraints each
    /// `LayoutBuilder`-marked node was measured with, by
    /// builder key (Phase 07H.2 two-pass build support).
    pub(crate) fn measure_layout_builders(
        &mut self,
        root: &View,
    ) -> Result<HashMap<crate::widgets::WidgetKey, crate::BoxConstraints>, FontManagerError> {
        let (width, height) = self.backend.dimensions();
        let layout = Layout::measure_sized(
            root,
            width,
            Some(height),
            self.safe_insets,
            &self.typography,
            self.density(),
            self.layout_cache_enabled.then_some(&mut self.layout_cache),
        )?;
        let mut collected = HashMap::new();
        collect_layout_builder_constraints(&layout, &mut collected);
        Ok(collected)
    }

    /// Changes the surface size. Renders again before it is read.
    pub fn resize(&mut self, width: usize, height: usize) -> io::Result<()> {
        self.resize_with_density_f32(width, height, self.backend.density())
    }

    /// Sets the logical dimensions at density 1× or 2× (legacy contract).
    pub fn resize_with_density(
        &mut self,
        width: usize,
        height: usize,
        density: usize,
    ) -> io::Result<()> {
        match density {
            1 | 2 => self.resize_with_density_f32(width, height, density as f32),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "densidad inválida",
            )),
        }
    }

    /// Sets the logical dimensions with a fractional density
    /// (`0 < density ≤ 8`, finite). The physical dimensions are
    /// `round(logical × density)` per axis.
    pub fn resize_with_density_f32(
        &mut self,
        width: usize,
        height: usize,
        density: f32,
    ) -> io::Result<()> {
        let before = (
            self.backend.dimensions(),
            self.backend.pixel_dimensions(),
            self.backend.density(),
        );
        self.backend.resize_with_density(width, height, density)?;
        self.after_resize(before);
        Ok(())
    }

    /// Sets by exact physical dimensions (e.g. a
    /// 1080×2400 native window) and fractional density;
    /// the logical dimensions are derived by rounding `physical / density`.
    pub fn resize_physical_with_density(
        &mut self,
        physical_width: usize,
        physical_height: usize,
        density: f32,
    ) -> io::Result<()> {
        let before = (
            self.backend.dimensions(),
            self.backend.pixel_dimensions(),
            self.backend.density(),
        );
        self.backend
            .resize_physical_with_density(physical_width, physical_height, density)?;
        self.after_resize(before);
        Ok(())
    }

    fn after_resize(&mut self, before: ((usize, usize), (usize, usize), f32)) {
        let after = (
            self.backend.dimensions(),
            self.backend.pixel_dimensions(),
            self.backend.density(),
        );
        if before != after {
            // Resize-only path: invalidate only what must change when the
            // surface geometry changes. `layout_cache` is cleared because the
            // parent constraints changed and cached entries are keyed by View
            // hash alone (they don't include the new box constraints).
            // `prev_paint_key`, `prev_commands` and `prev_blit_dims` are
            // cleared so the next render cannot take the fast `can_reuse`
            // path — the surface size changed, so the previous frame's
            // hit areas, semantics nodes and damage regions are stale.
            // `backend.trim_scratch_caches()` releases temporary GPU/CPU
            // scratch buffers from the previous surface size.
            // Input areas (hit/detector/scroll/text) are cleared because they
            // are keyed by absolute physical coordinates.
            //
            // Intentionally NOT cleared: `prev_bounds`, `prev_retained_commands`,
            // `prev_retained_bytes` and `prev_scroll_offsets`. These are
            // damage-tracking / retained-frame structures that don't depend
            // on surface dimensions and can be reused across the resize,
            // reducing the work of the next paint.
            self.backend.trim_scratch_caches();
            self.layout_cache.clear();
            self.prev_paint_key = None;
            self.prev_commands = None;
            self.prev_blit_dims = None;
            self.hit_areas.clear();
            self.detector_areas.clear();
            self.scroll_areas.clear();
            self.text_areas.clear();
            self.pressed = None;
        }
    }

    /// Current physical density (for change detection in Runtime).
    pub(crate) fn density(&self) -> f32 {
        self.backend.density()
    }

    /// Intrinsic size of the tree in its compact arrangement, in logical pixels.
    ///
    /// Measures with the same `FontManager` and the same constraints
    /// as painting, without rasterizing glyphs.
    pub fn intrinsic_size(&self, root: &View) -> Result<(usize, usize), FontManagerError> {
        let layout = Layout::measure(root, 0, &self.typography, self.density())?;
        Ok((layout.width, layout.height))
    }

    pub fn dimensions(&self) -> (usize, usize) {
        self.backend.dimensions()
    }

    /// Physical dimensions of the buffer returned by `pixels`.
    pub fn pixel_dimensions(&self) -> (usize, usize) {
        self.backend.pixel_dimensions()
    }

    /// Frame pixels if the backend exposes them (the CPU does;
    /// a future GPU backend need not). Empty in that case.
    pub fn pixels(&self) -> &[Color] {
        self.backend.pixels().unwrap_or(&[])
    }

    /// Active backend name (diagnostics).
    pub(crate) fn backend_name(&self) -> &'static str {
        self.backend.name()
    }

    /// GPU facts of the active backend (empty on CPU).
    pub fn gpu_info(&self) -> GpuInfo {
        self.backend.gpu_info()
    }

    /// Executes one explicit spatial render request on
    /// the active backend (KGA.4). CPU backend reports
    /// unsupported; Vulkan renders natively.
    pub fn execute_spatial_request(
        &mut self,
        request: &crate::SpatialRenderRequest,
    ) -> crate::SpatialRenderOutcome {
        self.backend.render_spatial(request)
    }

    /// Attaches a native window surface for direct GPU
    /// presentation (Linux/X11). Returns whether the
    /// backend accepted it; false keeps mirror presenting.
    pub fn set_native_surface(&mut self, surface: &crate::NativeSurface) -> bool {
        self.backend.set_native_surface(surface)
    }

    /// Detaches the native presentation surface, if any
    /// (device idled, swapchain destroyed). Hosts must
    /// call this before releasing the native window
    /// reference (e.g. Android `onNativeWindowDestroyed`).
    pub fn clear_native_surface(&mut self) {
        self.backend.clear_native_surface();
    }

    /// Updates where native presentation places the app
    /// content inside the full window surface (Android
    /// system-bar insets). GPU present only.
    pub fn set_present_offset(&mut self, x: i32, y: i32) {
        self.backend.set_present_offset(x, y);
    }

    /// Sets how vector path coverage is generated on the
    /// GPU backend (06D): `Hybrid` (CPU rasterizer +
    /// upload), `Gpu` (compute-shader coverage, hybrid
    /// fallback recorded when unsupported/over limits) or
    /// `Auto` (per-job choice). Default `Auto`. No effect
    /// on the CPU backend; unrelated to `BackendPreference`.
    pub fn set_vector_raster_mode(&mut self, mode: crate::engine::backend::VectorRasterMode) {
        self.backend.set_vector_raster_mode(mode);
    }

    /// Current vector coverage mode.
    pub fn vector_raster_mode(&self) -> crate::engine::backend::VectorRasterMode {
        self.backend.vector_raster_mode()
    }

    /// Enables/disables the incremental layout cache (06B).
    /// Disabled = the full reference measure path.
    pub fn set_layout_cache_enabled(&mut self, enabled: bool) {
        self.layout_cache_enabled = enabled;
        if !enabled {
            self.layout_cache.clear();
        }
    }

    /// (hits, misses, entries) accumulated by the layout cache.
    pub fn layout_cache_stats(&self) -> (u64, u64, usize) {
        (
            self.layout_cache.hits,
            self.layout_cache.misses,
            self.layout_cache.entries(),
        )
    }

    /// Drops all incremental caches (layout skeleton cache
    /// and previous-frame bounds). Global changes (resize,
    /// density, theme, font registration) call this through
    /// the normal invalidation paths; manual use is safe.
    pub fn invalidate_incremental_caches(&mut self) {
        self.backend.trim_scratch_caches();
        self.layout_cache.clear();
        self.prev_bounds.clear();
        self.prev_retained_commands = 0;
        self.prev_retained_bytes = 0;
        self.prev_paint_key = None;
        self.prev_commands = None;
        self.prev_blit_dims = None;
        self.prev_scroll_offsets.clear();
    }

    /// True when the backend presents natively (swapchain):
    /// hosts must not also present the CPU mirror.
    pub fn presents_natively(&self) -> bool {
        self.backend.present_mode() == crate::PresentMode::Native
    }

    /// Explicit GPU->CPU readback of the last frame into
    /// the mirror used by `pixels()`/`write_ppm`.
    pub fn readback(&mut self) {
        self.backend.readback();
    }

    /// Releases evictable GPU caches (memory pressure).
    /// Safe no-op on the CPU backend.
    pub fn release_gpu_caches(&mut self) {
        self.backend.release_gpu_caches();
    }

    /// Enables/disables automatic GPU readback per frame
    /// (offscreen mode; diagnostics/benchmarks).
    pub fn set_gpu_readback(&mut self, enabled: bool) {
        self.backend.set_readback_enabled(enabled);
    }

    /// Measurements of the last render (zero before the first).
    pub fn frame_stats(&self) -> FrameStats {
        self.last_stats
    }

    pub fn render(&mut self, root: &View) -> Result<(), FontManagerError> {
        self.render_revealing(root, None)
    }

    pub(crate) fn render_revealing(
        &mut self,
        root: &View,
        target: Option<ButtonId>,
    ) -> Result<(), FontManagerError> {
        let total_started = Instant::now();
        self.frame_counter += 1;
        let frame_id = self.frame_counter;
        // Hit/detector/semantics/scroll/text registrations are
        // cleared only when composition actually runs below: a
        // ReusePrevious frame keeps the previous registrations,
        // which are exact because the visual state is unchanged.
        let (width, height) = self.backend.dimensions();
        let layout_started = Instant::now();
        let cache_hits_before = self.layout_cache.hits;
        let cache_misses_before = self.layout_cache.misses;
        let mut layout = Layout::measure_sized(
            root,
            width,
            Some(height),
            self.safe_insets,
            &self.typography,
            self.density(),
            self.layout_cache_enabled.then_some(&mut self.layout_cache),
        )?;
        let layout_cache_hits = self.layout_cache.hits - cache_hits_before;
        let layout_cache_misses = self.layout_cache.misses - cache_misses_before;
        layout.arrange_root(width, height);
        if let Some(target) = target {
            let mut offsets = self.scroll_offsets_snapshot();
            layout.reveal_text_field(target, &mut offsets);
            for (id, offset) in offsets {
                if offset != self.scroll_offset(id) {
                    self.set_scroll_offset(id, offset);
                }
            }
        }
        let layout_duration = layout_started.elapsed();
        let scroll_changed = self.prev_scroll_offsets != self.scroll_states;
        // Damage vs previous frame: computed from the arranged
        // tree in device space (transform-aware since M06.3).
        let (mut damage_regions, mut damage_area_percent, mut damage_full, mut damage_rects) =
            self.compute_damage(&layout, width, height);
        // Paint key (06C, computed before composition since
        // M06.3): fingerprints are independent of emission, so
        // an unchanged frame can skip the compositor walk —
        // and its registration side effects — entirely.
        let (paint_key, has_custom) = {
            // KPA-II.1: one fused walk computes both
            // fingerprint identities (values unchanged).
            let ((layout_hash, layout_custom), (paint_hash, paint_custom)) = root.fingerprints();
            // Custom painters that return no fingerprint cannot be
            // checked for internal state changes without any View field
            // changing (same policy as the 06B layout cache). Such scenes
            // always execute in full; fingerprinted painters reuse/damage
            // like built-in content.
            let has_custom = layout_custom || paint_custom;
            use std::hash::{Hash, Hasher};
            let mut scroll_hasher = std::collections::hash_map::DefaultHasher::new();
            let mut folded = 0u64;
            for (id, state) in &self.scroll_states {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                id.0.hash(&mut h);
                state.position.0.to_bits().hash(&mut h);
                state.position.1.to_bits().hash(&mut h);
                state.overscroll.0.to_bits().hash(&mut h);
                state.overscroll.1.to_bits().hash(&mut h);
                folded ^= h.finish();
            }
            folded.hash(&mut scroll_hasher);
            // Inspector overlays change the emitted
            // commands without changing any fingerprint;
            // their config must key the plan (debug only).
            #[cfg(debug_assertions)]
            let debug_key = self.layout_debug.bits();
            #[cfg(not(debug_assertions))]
            let debug_key = 0u8;
            (
                (
                    layout_hash,
                    paint_hash,
                    self.typography.generation(),
                    self.pressed.map(|b| b.0).unwrap_or(0),
                    scroll_hasher.finish(),
                    debug_key,
                    self.semantics_highlight.map(|id| id.0),
                ),
                has_custom,
            )
        };
        let can_reuse = self.prev_paint_key == Some(paint_key)
            && damage_regions == 0
            && !has_custom
            && !self.backend.has_deferred_error()
            && self.backend.retains_frame();
        if can_reuse {
            // Reuse propagation (M09.1): lifetime counters
            // and resource gauges carry over from the last
            // executed frame; per-frame execution fields
            // reset (nothing executed this frame) and GPU
            // execution reports unavailable (None), never a
            // copied duration attributed to this frame.
            let retained_bytes: usize = self.prev_retained_bytes;
            let mut stats = self.last_stats;
            stats.frame_id = frame_id;
            stats.total_duration = total_started.elapsed();
            stats.layout_duration = layout_duration;
            stats.composition_duration = Duration::ZERO;
            stats.raster_duration = Duration::ZERO;
            stats.draw_commands = self.prev_draw_commands;
            stats.display_list_bytes = retained_bytes;
            stats.layers_completed = 0;
            stats.peak_intermediate_bytes = stats.intermediate_bytes;
            stats.layer_composite_duration = Duration::ZERO;
            stats.filter_duration = Duration::ZERO;
            stats.pixels_processed = 0;
            stats.backdrop_snapshot_bytes = 0;
            stats.gpu_draw_calls = 0;
            stats.gpu_submit_duration = Duration::ZERO;
            stats.gpu_fence_wait_duration = Duration::ZERO;
            stats.gpu_readback_duration = Duration::ZERO;
            stats.gpu_time_ns = 0;
            stats.gpu_batches = 0;
            stats.gpu_text_draw_calls = 0;
            stats.gpu_vector_triangles = 0;
            stats.gpu_tessellation_duration = Duration::ZERO;
            stats.gpu_layers_completed = 0;
            stats.gpu_text_segment_copies_frame = 0;
            stats.gpu_target_bytes_peak = 0;
            stats.gpu_execution_duration = None;
            stats.gpu_execution_submission = None;
            stats.gpu_acquire_duration = None;
            stats.gpu_present_duration = Duration::ZERO;
            stats.layout_cache_hits = layout_cache_hits;
            stats.layout_cache_misses = layout_cache_misses;
            stats.damage_regions = damage_regions;
            stats.damage_area_percent = damage_area_percent;
            stats.damage_full = damage_full;
            stats.partial_raster = false;
            stats.reused_frame = true;
            stats.scroll_blit = false;
            stats.commands_reused = self.prev_draw_commands;
            stats.commands_executed = 0;
            stats.commands_scanned = 0;
            stats.commands_skipped = 0;
            stats.damage_pixels = 0;
            stats.requested_plan = "reuse";
            stats.executed_plan = "reuse";
            stats.fallback_reason = "none";
            stats.retained_commands = self.prev_retained_commands;
            stats.retained_bytes = retained_bytes;
            stats.retained_evictions = self.retained_evictions;
            stats.render_target_generation = self.backend.render_target_generation();
            stats.backend_reason = self.backend_reason;
            self.last_stats = stats;
            return Ok(());
        }
        // Composition runs from here: previous registrations
        // are replaced wholesale by this frame's walk.
        self.hit_areas.clear();
        self.detector_areas.clear();
        self.semantics_nodes.clear();
        self.scroll_areas.clear();
        self.text_areas.clear();
        self.overflow_reports.clear();
        let clip = Clip {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let mut list = DisplayList::new();
        list.push(DrawCommand::Clear(self.backend.background_color()));
        list.push(DrawCommand::PushClip(clip));
        let composition_started = Instant::now();
        #[cfg(debug_assertions)]
        let mut inspector_capture = if self.inspector_enabled {
            Some(crate::widgets::inspector::RawCapture::new(
                self.inspector_limit,
            ))
        } else {
            None
        };
        #[cfg(not(debug_assertions))]
        let mut inspector_capture: Option<crate::widgets::inspector::RawCapture> = None;
        {
            let mut compositor = Compositor {
                semantics_ordinals: HashMap::new(),
                semantics_open: Vec::new(),
                semantics_offscreen: self.semantics_offscreen,
                semantics: &mut self.semantics_nodes,
                list: &mut list,
                hit_areas: &mut self.hit_areas,
                detector_areas: &mut self.detector_areas,
                scroll_areas: &mut self.scroll_areas,
                scroll_states: &mut self.scroll_states,
                text_areas: &mut self.text_areas,
                pressed: self.pressed,
                text_scale: self.typography.text_scale(),
                density: self.backend.density(),
                debug_config: self.layout_debug,
                overflow_reports: &mut self.overflow_reports,
                inspector: inspector_capture.as_mut(),
                damage: &damage_rects,
            };
            let mut debug_path: Vec<usize> = Vec::new();
            compositor.paint(
                &layout,
                0,
                0,
                clip,
                crate::core::Transform2D::IDENTITY,
                false,
                &mut debug_path,
            );
            #[cfg(debug_assertions)]
            compositor.debug_root_overlays();
        }
        if self.inspector_enabled {
            if let Some(capture) = inspector_capture {
                self.inspector_raw = Some(capture.finish(frame_id));
            }
        } else {
            self.inspector_raw = None;
        }
        let highlight = self.highlight_rect(width, height);
        if let Some(rect) = highlight {
            push_highlight(&mut list, rect);
        }
        if highlight != self.prev_highlight && !damage_full {
            let mut rects: Vec<_> = damage_rects
                .iter()
                .map(|r| (r.0.into(), r.1.into(), r.2.into(), r.3.into()))
                .collect();
            // One extra pixel: edges and sizes round apart at
            // fractional densities.
            rects.extend(self.prev_highlight.iter().chain(&highlight).map(|r| {
                (
                    i64::from(r.0 - 1).max(0),
                    i64::from(r.1 - 1).max(0),
                    i64::from(r.2 + 1).min(width as i64),
                    i64::from(r.3 + 1).min(height as i64),
                )
            }));
            (
                damage_regions,
                damage_area_percent,
                damage_full,
                damage_rects,
            ) = finish_damage(rects, width as i64, height as i64);
        }
        self.prev_highlight = highlight;
        list.push(DrawCommand::PopClip);
        let composition_duration = composition_started.elapsed();
        // Log each *new* overflow report once (Phase
        // 07H.2): identical consecutive reports stay
        // silent, so steady-state frames never spam.
        if self.overflow_reports != self.last_overflow_reports {
            for report in &self.overflow_reports {
                if !self.last_overflow_reports.contains(report) {
                    eprintln!(
                        "[kairux layout] overflow of {} logical px on {:?} of {} ({:?}) at path {:?}: allocated {:?}, measured {:?}",
                        report.amount,
                        report.axis,
                        report.kind,
                        report.label,
                        report.path,
                        report.allocated,
                        report.measured,
                    );
                }
            }
            self.last_overflow_reports = self.overflow_reports.clone();
        }
        if self.backend_preference == crate::BackendPreference::Auto
            && !self.auto_resolved_cpu
            && self.backend.is_gpu_backend()
            && !self.backend.supports_scene(list.commands())
        {
            self.transition_to_cpu();
        }
        if self.strict_gpu && !self.backend.supports_scene(list.commands()) {
            let gpu = self.backend.gpu_info();
            let mut stats = self.last_stats;
            stats.frame_id = frame_id;
            stats.total_duration = total_started.elapsed();
            stats.layout_duration = layout_duration;
            stats.composition_duration = composition_duration;
            stats.raster_duration = Duration::ZERO;
            stats.draw_commands = list.len();
            stats.display_list_bytes = list.estimated_bytes();
            stats.gpu_unsupported_count = gpu.unsupported_count + 1;
            stats.gpu_execution_duration = None;
            stats.gpu_execution_submission = None;
            stats.gpu_time_ns = 0;
            stats.commands_executed = 0;
            stats.reused_frame = false;
            self.last_stats = stats;
            let op = self
                .backend
                .unsupported_op(list.commands())
                .unwrap_or("unknown");
            return Err(FontManagerError::Unsupported(format!(
                "GPU backend cannot execute this scene: unsupported operation {op} (see Graphics Diagnostics)"
            )));
        }
        let has_backdrop = list
            .commands()
            .iter()
            .any(|c| matches!(c, DrawCommand::DrawBackdropBlur { .. }));
        // Transformed clips rely on stencil state rebuilt
        // per frame; partial replay would inherit stale
        // stencil counts outside the damage region.
        let has_transformed_clip = list
            .commands()
            .iter()
            .any(|c| matches!(c, DrawCommand::PushTransformedClip { .. }));
        // KPA-II.4B scroll reuse: when the current command list
        // is the previous list translated by a pure integral
        // vertical delta (plus viewport-confined entering/
        // leaving commands), shift the retained CPU
        // framebuffer and replay only the exposed strip and
        // entering/leaving bounds via the existing partial
        // path. Any doubt falls back to the ordinary plans
        // below (pixels untouched here).
        let prev_commands = self.prev_commands.take();
        let mut scroll_blit_applied = false;
        let density = f64::from(self.density());
        let viewport = (width as f64 / density, height as f64 / density);
        if !self.backend.is_gpu_backend()
            && self.backend.supports_partial()
            && self.backend.retains_frame()
            && self.prev_paint_key.is_some()
            && self.prev_font_generation == self.typography.generation()
            && self.prev_blit_dims == Some((width, height, self.density().to_bits()))
            && let Some(prev) = &prev_commands
            && let Some((dy, extra)) = scroll_blit_plan(prev.commands(), list.commands(), viewport)
        {
            {
                let dy_device = dy as f64 * density;
                if dy_device.fract() == 0.0 && dy_device != 0.0 {
                    let dy_device = dy_device as i64;
                    if dy_device.unsigned_abs() < height as u64
                        && self.backend.scroll_blit(0, dy_device)
                    {
                        scroll_blit_applied = true;
                        let mut rects: Vec<DamageRect> = Vec::new();
                        // Damage is logical, like every other
                        // plan; one extra pixel covers the
                        // rounding of fractional densities.
                        let clamp = |v: f64, max: usize| v.clamp(0.0, max as f64) as i32;
                        let mut push = |x0: f64, y0: f64, x1: f64, y1: f64| {
                            let rect = (
                                clamp(x0.floor(), width),
                                clamp(y0.floor(), height),
                                clamp(x1.ceil(), width),
                                clamp(y1.ceil(), height),
                            );
                            if rect.2 > rect.0 && rect.3 > rect.1 {
                                rects.push(rect);
                            }
                        };
                        let (w, h, shift) = (width as f64, height as f64, dy as f64);
                        if dy > 0 {
                            push(0.0, 0.0, w, shift + 1.0);
                        } else {
                            push(0.0, h + shift - 1.0, w, h);
                        }
                        for (x0, y0, x1, y1) in extra {
                            push(x0, y0, x1, y1);
                        }
                        damage_area_percent = rects
                            .iter()
                            .map(|r| (r.2 - r.0) as f64 * (r.3 - r.1) as f64)
                            .sum::<f64>()
                            * 100.0
                            / ((width * height).max(1) as f64);
                        damage_full = false;
                        damage_regions = rects.len();
                        damage_rects = rects;
                    }
                }
            }
        }
        let requested_plan = if self.prev_paint_key.is_some() && damage_regions == 0 {
            "reuse"
        } else if self.prev_paint_key.is_some() && !damage_full && damage_regions > 0 {
            "partial"
        } else {
            "full"
        };
        // Transformed clips rely on GPU stencil state rebuilt
        // per frame, so they block GPU partial; the CPU backend
        // replays clip regions exactly and may still go partial.
        let gpu_backend = self.backend.is_gpu_backend();
        let can_partial = (requested_plan == "partial" && !has_custom)
            || (scroll_blit_applied && !has_backdrop)
                && (!has_transformed_clip || !gpu_backend)
                && self.backend.supports_partial();
        // Inspector overlays are not damage-tracked;
        // repaint in full while any is on (debug only).
        #[cfg(debug_assertions)]
        let can_partial = can_partial && !self.layout_debug.any();
        let mut fallback_reason: &'static str = "none";
        if requested_plan == "partial" && !can_partial {
            fallback_reason = if has_custom {
                "custom-paint"
            } else if scroll_changed {
                "scroll-offset"
            } else if damage_full {
                "damage-full"
            } else if has_backdrop {
                "backdrop"
            } else if has_transformed_clip && gpu_backend {
                "transformed-clip"
            } else if !self.backend.supports_partial() {
                "backend-no-partial"
            } else {
                "inspector-overlay"
            };
        } else if requested_plan == "reuse" {
            // Reaching composition means the early reuse check
            // rejected this frame (custom paint cannot be
            // fingerprinted, or the backend retains no pixels).
            fallback_reason = if has_custom {
                "custom-paint"
            } else if self.backend.has_deferred_error() {
                "deferred-gpu-error"
            } else if self.prev_paint_key != Some(paint_key) {
                "binding-changed"
            } else {
                "backend-no-retention"
            };
        } else if requested_plan == "full" && damage_full {
            fallback_reason = if scroll_changed {
                "scroll-offset"
            } else {
                "damage-full"
            };
        }
        let mut partial_raster = false;
        let mut commands_executed = list.len();
        let mut commands_skipped = 0usize;
        let mut executed_plan: &'static str = if can_partial { "partial" } else { "full" };
        let result = if can_partial {
            partial_raster = true;
            self.backend.begin_frame();
            let rects: Vec<crate::core::Rect> = damage_rects
                .iter()
                .map(|r| {
                    crate::core::Rect::new(
                        r.0 as f32,
                        r.1 as f32,
                        (r.2 - r.0).max(0) as f32,
                        (r.3 - r.1).max(0) as f32,
                    )
                })
                .collect();
            // GPU present records every command it is given, so
            // it receives kept-command indices and skips the
            // rest during prepare/record (KPA-07A: no cloned
            // subset); CPU filters in-loop and needs neither.
            let filtered_indices;
            let keep: Option<&[u32]> = if gpu_backend {
                filtered_indices =
                    super::commands::filter_command_indices(list.commands(), &damage_rects);
                Some(&filtered_indices)
            } else {
                None
            };
            let kept_count = keep.map_or(0, <[u32]>::len);
            let r =
                self.backend
                    .execute_partial(list.commands(), &rects, keep, &mut self.typography);
            self.backend.finish_frame();
            if gpu_backend {
                commands_executed = kept_count;
                commands_skipped = list.len() - kept_count;
            } else {
                let (executed, skipped) = self.backend.partial_counts();
                if executed + skipped > 0 {
                    commands_executed = executed;
                    commands_skipped = skipped;
                }
            }
            r
        } else {
            self.backend.begin_frame();
            let r = self.backend.execute(list.commands(), &mut self.typography);
            self.backend.finish_frame();
            r
        };
        // Auto execution-error recovery (REN-03, Phase
        // M00.1): a fallback-eligible GPU execution failure
        // transitions permanently to CPU and re-executes
        // the same list once. Strict Gpu never falls back.
        let result = if result.is_err()
            && self.backend_preference == crate::BackendPreference::Auto
            && !self.auto_resolved_cpu
            && self.backend.is_gpu_backend()
            && self.backend.execution_error_fallback_eligible()
        {
            self.transition_to_cpu();
            partial_raster = false;
            executed_plan = "full";
            commands_executed = list.len();
            commands_skipped = 0;
            fallback_reason = "gpu-error-fallback";
            self.backend.begin_frame();
            let r = self.backend.execute(list.commands(), &mut self.typography);
            self.backend.finish_frame();
            r
        } else {
            result
        };
        let mut retain_list = false;
        if result.is_ok() {
            // Retain an owned copy of what was executed, bounded
            // by count and bytes: over-budget scenes drop
            // retention (and with it next-frame reuse) instead of
            // growing memory frame after frame.
            self.prev_draw_commands = list.len();
            let estimated_bytes: usize = list
                .commands()
                .iter()
                .map(super::commands::borrowed_retained_bytes)
                .sum();
            if list.len() <= MAX_RETAINED_COMMANDS && estimated_bytes <= MAX_RETAINED_BYTES {
                retain_list = true;
                self.prev_retained_commands = list.len();
                self.prev_retained_bytes = estimated_bytes;
                self.prev_paint_key = Some(paint_key);
            } else {
                if self.prev_paint_key.is_some() || self.prev_retained_commands > 0 {
                    self.retained_evictions += 1;
                }
                self.prev_retained_commands = 0;
                self.prev_retained_bytes = 0;
                self.prev_paint_key = None;
            }
        }
        // Rasterization duration is measured by the backend
        // itself (inside `execute`), not by this orchestrator.
        let raster_duration = self.backend.last_raster_duration();
        let layers = self.backend.layer_stats();
        let gpu = self.backend.gpu_info();
        self.last_stats = FrameStats {
            frame_id,
            total_duration: total_started.elapsed(),
            layout_duration,
            composition_duration,
            raster_duration,
            draw_commands: list.len(),
            display_list_bytes: list.estimated_bytes(),
            layers_active_max: layers.active_layers_max,
            layers_completed: layers.layers_completed,
            surfaces_allocated: layers.surfaces_allocated,
            surfaces_reused: layers.surfaces_reused,
            intermediate_bytes: layers.intermediate_bytes,
            peak_intermediate_bytes: layers.peak_intermediate_bytes,
            layer_composite_duration: layers.composite_duration,
            filter_duration: layers.filter_duration,
            pixels_processed: layers.pixels_processed,
            backdrop_snapshot_bytes: layers.backdrop_snapshot_bytes,
            image_upscale_warnings: layers.image_upscale_warnings,
            gpu_draw_calls: gpu.draw_calls,
            gpu_memory_bytes: gpu.memory_bytes,
            gpu_unsupported_count: gpu.unsupported_count,
            gpu_submit_duration: gpu.submit_duration,
            gpu_fence_wait_duration: gpu.fence_wait_duration,
            gpu_readback_duration: gpu.readback_duration,
            gpu_time_ns: gpu.gpu_time_ns,
            gpu_batches: gpu.batches,
            gpu_submissions: gpu.submissions,
            layer_alloc_failures: gpu.layer_alloc_failures,
            coverage_ssbo_bytes: gpu.coverage_ssbo_bytes,
            gpu_textures: gpu.textures,
            gpu_text_draw_calls: gpu.text_draw_calls,
            gpu_atlas_glyphs: gpu.atlas_glyphs,
            gpu_vector_triangles: gpu.vector_triangles,
            gpu_tessellation_duration: gpu.tessellation_duration,
            gpu_layers_completed: gpu.layers_completed,
            gpu_text_segment_copies_frame: gpu.text_segment_copies_frame,
            gpu_target_bytes_peak: gpu.target_bytes_peak,
            gpu_execution_duration: (gpu.gpu_time_ns > 0)
                .then(|| Duration::from_nanos(gpu.gpu_time_ns)),
            gpu_execution_submission: (gpu.gpu_time_ns > 0 && gpu.gpu_time_submission > 0)
                .then_some(gpu.gpu_time_submission),
            gpu_acquire_duration: gpu.acquire_duration,
            gpu_present_duration: gpu.present_duration,
            gpu_frames_skipped: gpu.skipped_frames,
            layout_cache_hits,
            layout_cache_misses,
            damage_regions,
            damage_area_percent,
            damage_full,
            partial_raster,
            scroll_blit: scroll_blit_applied,
            reused_frame: false,
            commands_reused: 0,
            commands_executed,
            retained_commands: self.prev_retained_commands,
            retained_bytes: self.prev_retained_bytes,
            requested_plan,
            executed_plan,
            commands_scanned: list.len(),
            commands_skipped,
            damage_pixels: if damage_full {
                width * height
            } else {
                damage_rects
                    .iter()
                    .map(|r| {
                        ((r.2 - r.0).max(0) as usize).saturating_mul((r.3 - r.1).max(0) as usize)
                    })
                    .sum()
            },
            fallback_reason,
            retained_evictions: self.retained_evictions,
            render_target_generation: self.backend.render_target_generation(),
            layer_cache_hits: gpu.layer_cache_hits,
            layer_cache_misses: gpu.layer_cache_misses,
            vector_mode: gpu.vector_mode,
            vector_jobs_gpu: gpu.vector_jobs_gpu,
            vector_jobs_hybrid: gpu.vector_jobs_hybrid,
            vector_fallbacks: gpu.vector_fallbacks,
            vector_dispatches: gpu.vector_dispatches,
            vector_edges: gpu.vector_edges,
            backend_reason: self.backend_reason,
        };
        if retain_list {
            self.prev_commands = Some(list);
            self.prev_blit_dims = Some((width, height, self.density().to_bits()));
            self.prev_font_generation = self.typography.generation();
        }
        result
    }

    /// Gesture detector keys whose areas contain a logical point,
    /// innermost (last painted) first (M05.2 arena registration).
    pub(crate) fn detectors_at(&self, x: usize, y: usize) -> Vec<crate::widgets::WidgetKey> {
        self.detector_areas
            .iter()
            .rev()
            .filter(|area| area_contains(&area.clip, area.inverse, x, y))
            .map(|area| area.key.clone())
            .collect()
    }

    /// Topmost button hit area at a logical point
    /// (Phase 07G hover tracking shares click hit-testing,
    /// including clipping, scroll offsets and overlap
    /// order: the last painted area wins).
    pub(crate) fn button_at(&self, x: usize, y: usize) -> Option<ButtonId> {
        self.hit_areas
            .iter()
            .rev()
            .find(|area| area_contains(&area.clip, area.inverse, x, y))
            .map(|area| area.id)
    }

    /// Records the primary-button press in buffer coordinates.
    pub fn pointer_down(&mut self, x: usize, y: usize) -> bool {
        let pressed = self.button_at(x, y);
        std::mem::replace(&mut self.pressed, pressed) != pressed
    }

    pub fn pressed_button(&self) -> Option<ButtonId> {
        self.pressed
    }

    /// Logical `(x, y, w, h)` rect of the topmost hit area
    /// for `id`, if any still exists after the last render
    /// (Phase 07G hover/cursor/semantics lookups).
    pub(crate) fn area_for_button(&self, id: ButtonId) -> Option<(usize, usize, usize, usize)> {
        let area = self.hit_areas.iter().rev().find(|area| area.id == id)?;
        let (left, top, right, bottom) = (
            area.clip.left,
            area.clip.top,
            area.clip.right,
            area.clip.bottom,
        );
        Some((
            left,
            top,
            right.saturating_sub(left),
            bottom.saturating_sub(top),
        ))
    }

    /// Snapshot of painted button rects (topmost hit area
    /// per id, logical px) for build-time consumers such
    /// as anchored overlays (M07.5): the rects describe
    /// the last completed render's layout.
    pub(crate) fn button_rects_snapshot(
        &self,
    ) -> std::collections::HashMap<ButtonId, (f32, f32, f32, f32)> {
        let mut rects = std::collections::HashMap::new();
        for area in self.hit_areas.iter().rev() {
            rects.entry(area.id).or_insert((
                area.clip.left as f32,
                area.clip.top as f32,
                (area.clip.right - area.clip.left) as f32,
                (area.clip.bottom - area.clip.top) as f32,
            ));
        }
        rects
    }

    /// Whether any hit area for `id` exists in the last
    /// render (Phase 07G stale-hover validation).
    pub(crate) fn has_button(&self, id: ButtonId) -> bool {
        self.hit_areas.iter().any(|area| area.id == id)
    }

    /// Semantics nodes collected by the last render
    /// (Phase 07G), in paint order (parents before
    /// children, so the tree order matches the visual
    /// tree's traversal).
    pub fn semantics_nodes(&self) -> &[crate::widgets::SemanticsNode] {
        &self.semantics_nodes
    }

    pub(crate) fn semantics_nodes_mut(&mut self) -> &mut [crate::widgets::SemanticsNode] {
        &mut self.semantics_nodes
    }

    /// Switches collection of scrolled-out semantics; returns
    /// whether it changed (the next render recomposes).
    pub(crate) fn set_semantics_offscreen(&mut self, enabled: bool) -> bool {
        if self.semantics_offscreen == enabled {
            return false;
        }
        self.semantics_offscreen = enabled;
        self.invalidate_incremental_caches();
        true
    }

    /// Outlines one semantics node above all content; returns
    /// whether the target changed.
    pub(crate) fn set_semantics_highlight(
        &mut self,
        id: Option<crate::widgets::SemanticsId>,
    ) -> bool {
        std::mem::replace(&mut self.semantics_highlight, id) != id
    }

    /// Outer edge of the outline around the visible part of
    /// the highlighted node, kept inside the viewport.
    fn highlight_rect(&self, width: usize, height: usize) -> Option<DamageRect> {
        let id = self.semantics_highlight?;
        let node = self.semantics_nodes.iter().find(|node| node.id == id)?;
        let (x, y, w, h) = node.visible_bounds?;
        let gap = HIGHLIGHT_WIDTH as f32;
        let rect = (
            ((x - gap).floor() as i32).max(0),
            ((y - gap).floor() as i32).max(0),
            ((x + w + gap).ceil() as i32).min(i32::try_from(width).unwrap_or(i32::MAX)),
            ((y + h + gap).ceil() as i32).min(i32::try_from(height).unwrap_or(i32::MAX)),
        );
        (rect.2 > rect.0 && rect.3 > rect.1).then_some(rect)
    }

    /// Logical `(x, y, w, h)` area of the pressed button, if one is
    /// registered (for controls with pointer capture).
    pub fn pressed_area(&self) -> Option<(ButtonId, (usize, usize, usize, usize))> {
        let id = self.pressed?;
        let area = self.hit_areas.iter().rev().find(|area| area.id == id)?;
        let (left, top, right, bottom) = (
            area.clip.left,
            area.clip.top,
            area.clip.right,
            area.clip.bottom,
        );
        Some((
            id,
            (
                left,
                top,
                right.saturating_sub(left),
                bottom.saturating_sub(top),
            ),
        ))
    }

    /// UTF-8 offset closest to `(x, y)` in the typographic area
    /// of the indicated button (tie-break: smaller offset). `None` if the
    /// button is not a text field registered in the last render.
    pub fn text_hit_offset(&self, id: ButtonId, x: usize, y: usize) -> Option<usize> {
        let area = self.text_areas.iter().rev().find(|area| area.id == id)?;
        // Under a render transform the query point is mapped
        // back into layout space before nearest-boundary lookup.
        let target = match area.inverse {
            Some(inverse) => {
                let point = inverse.map_point(crate::core::Point::new(x as f32, y as f32));
                (point.x as i128, point.y as i128)
            }
            None => (x as i128, y as i128),
        };
        // Nearest visual line first (distance to its
        // [top, top + line_height) band), then nearest
        // boundary within it; ties keep the smaller offset.
        // Single-line areas have one line, so this reduces
        // to the historical nearest-x rule.
        let line_height = area.line_height.max(1);
        let mut best: Option<(usize, i128, i128)> = None;
        for &(offset, pos_x, pos_y) in &area.positions {
            let dy = if target.1 < pos_y {
                pos_y - target.1
            } else if target.1 >= pos_y + line_height {
                target.1 - (pos_y + line_height) + 1
            } else {
                0
            };
            let dx = (pos_x - target.0).abs();
            let better = match best {
                None => true,
                Some((_, best_dy, best_dx)) => (dy, dx) < (best_dy, best_dx),
            };
            if better {
                best = Some((offset, dy, dx));
            }
        }
        best.map(|(offset, _, _)| offset)
    }

    /// Cancels a press when a gesture starts or the pointer is lost.
    pub fn pointer_cancel(&mut self) -> bool {
        self.pressed.take().is_some()
    }

    /// Activates the button if the press and release occur over the same control.
    pub fn pointer_up(&mut self, x: usize, y: usize) -> Option<ButtonId> {
        let pressed = self.pressed.take();
        pressed.filter(|&id| Some(id) == self.button_at(x, y))
    }

    /// Copy of the scroll offsets by `ScrollId` (so that
    /// a virtual list can be built in the current window).
    pub(crate) fn scroll_offsets_snapshot(&self) -> std::collections::HashMap<ScrollId, usize> {
        self.scroll_states
            .iter()
            .map(|(id, state)| (*id, state.position.1.max(0.0).round() as usize))
            .filter(|(_, offset)| *offset > 0)
            .collect()
    }

    /// Canonical state of one container (zero when never scrolled).
    pub(crate) fn scroll_state(&self, id: ScrollId) -> ScrollState {
        self.scroll_states.get(&id).copied().unwrap_or_default()
    }

    /// Sets the logical position of one container (clamped >= 0,
    /// non-finite components ignored). Overscroll is untouched.
    pub(crate) fn set_scroll_position(&mut self, id: ScrollId, position: (f32, f32)) {
        let state = self.scroll_states.entry(id).or_default();
        if position.0.is_finite() {
            state.position.0 = position.0.max(0.0);
        }
        if position.1.is_finite() {
            state.position.1 = position.1.max(0.0);
        }
    }

    /// Sets the visual overscroll of one container (spring steps).
    pub(crate) fn set_scroll_overscroll(&mut self, id: ScrollId, overscroll: (f32, f32)) {
        let state = self.scroll_states.entry(id).or_default();
        if overscroll.0.is_finite() {
            state.overscroll.0 = overscroll.0;
        }
        if overscroll.1.is_finite() {
            state.overscroll.1 = overscroll.1;
        }
    }

    /// All registered scroll areas from the last render, paint order.
    pub(crate) fn scroll_areas(&self) -> Vec<ScrollArea> {
        self.scroll_areas.clone()
    }

    /// Registered area for one container from the last render.
    pub(crate) fn scroll_area(&self, id: ScrollId) -> Option<ScrollArea> {
        self.scroll_areas
            .iter()
            .rev()
            .find(|area| area.id == id)
            .copied()
    }

    /// All registered areas containing a point, innermost first.
    pub(crate) fn scroll_areas_at_full(&self, x: usize, y: usize) -> Vec<ScrollArea> {
        self.scroll_areas
            .iter()
            .rev()
            .filter(|area| {
                // Broad phase on the device AABB, exact test in
                // layout space via the inverse transform.
                if let Some(aabb) = area.device_aabb {
                    let (px, py) = (x as f32, y as f32);
                    if px < aabb.x
                        || py < aabb.y
                        || px >= aabb.x + aabb.width
                        || py >= aabb.y + aabb.height
                    {
                        return false;
                    }
                }
                area_contains(&area.clip, area.inverse, x, y)
            })
            .copied()
            .collect()
    }

    pub(crate) fn set_scroll_offset(&mut self, id: ScrollId, offset: usize) {
        self.set_scroll_position(id, (self.scroll_state(id).position.0, offset as f32));
    }

    pub(crate) fn scroll_offsets_to_reveal(
        &self,
        root: &View,
        target: ButtonId,
    ) -> Result<HashMap<ScrollId, usize>, FontManagerError> {
        let (width, height) = self.dimensions();
        // LAY-13 (Phase M03): probe with the same sized
        // measure render uses (height bound + safe insets),
        // not the compat entry, so reveal geometry inside
        // a SafeArea matches the rendered tree.
        let mut layout = Layout::measure_sized(
            root,
            width,
            Some(height),
            self.safe_insets,
            &self.typography,
            self.density(),
            None,
        )?;
        layout.arrange_root(width, height);
        let mut offsets = self.scroll_offsets_snapshot();
        layout.reveal_text_field(target, &mut offsets);
        offsets.retain(|&id, offset| *offset != self.scroll_offset(id));
        Ok(offsets)
    }

    /// Current vertical offset of a scroll container
    /// (0 if never registered). Diagnostics for hosts/tests.
    pub fn scroll_offset(&self, id: ScrollId) -> usize {
        self.scroll_state(id).position.1.max(0.0).round() as usize
    }

    /// Scrolls the visible container under the pointer. A positive delta moves down.
    /// If it returns `true`, render again before processing another event.
    pub fn scroll_vertical(&mut self, x: usize, y: usize, delta: isize) -> bool {
        self.scroll_vertical_id(x, y, delta).is_some()
    }

    /// Like `scroll_vertical`, returning the scrolled `ScrollId`.
    /// Consumes one area's axis component: existing overscroll
    /// first (moving back toward the range), then the clamped
    /// logical position. Returns the applied logical delta and
    /// whether anything moved. `Never` physics consumes nothing.
    fn consume_area_component(
        state: &mut ScrollState,
        max_offset: f32,
        component: usize,
        delta: f32,
    ) -> (f32, bool) {
        let position = if component == 0 {
            &mut state.position.0
        } else {
            &mut state.position.1
        };
        let overscroll = if component == 0 {
            &mut state.overscroll.0
        } else {
            &mut state.overscroll.1
        };
        let mut remaining = delta;
        let mut moved = false;
        // Moving back toward the range first eats overscroll.
        if *overscroll > 0.0 && remaining < 0.0 {
            let take = overscroll.min(-remaining);
            *overscroll -= take;
            remaining += take;
            moved = true;
        } else if *overscroll < 0.0 && remaining > 0.0 {
            let take = (-*overscroll).min(remaining);
            *overscroll += take;
            remaining -= take;
            moved = true;
        }
        let next = (*position + remaining).clamp(0.0, max_offset.max(0.0));
        let applied = next - *position;
        *position = next;
        if applied != 0.0 {
            moved = true;
        }
        (applied, moved)
    }

    /// Converts leftover delta into visual overscroll on a bouncing
    /// area (resistance + cap). Returns the delta portion consumed
    /// by the conversion.
    fn apply_overscroll(state: &mut ScrollState, component: usize, delta: f32) -> f32 {
        let overscroll = if component == 0 {
            &mut state.overscroll.0
        } else {
            &mut state.overscroll.1
        };
        let wanted = delta * OVERSCROLL_RESISTANCE;
        let next =
            (*overscroll + wanted).clamp(-MAX_OVERSCROLL_LOGICAL_PX, MAX_OVERSCROLL_LOGICAL_PX);
        let applied_overscroll = next - *overscroll;
        *overscroll = next;
        if OVERSCROLL_RESISTANCE > 0.0 {
            applied_overscroll / OVERSCROLL_RESISTANCE
        } else {
            0.0
        }
    }

    /// Axis-aware scroll consumption at a logical point (M05.3):
    /// each component is consumed independently, innermost matching
    /// area first, with remainder chaining outward; any remainder
    /// after chaining becomes overscroll on the innermost bouncing
    /// area of that axis. Never-physics areas consume nothing (the
    /// delta chains past them). Detached `remaining` reports what
    /// nobody consumed (ballistic transfer input).
    pub(crate) fn scroll_by_at(&mut self, x: usize, y: usize, dx: f32, dy: f32) -> ScrollApply {
        let areas = self.scroll_areas_at_full(x, y);
        let mut remaining = (dx, dy);
        let mut first_moved = None;
        for area in &areas {
            let component = match area.direction {
                crate::core::ScrollDirection::Horizontal => 0,
                crate::core::ScrollDirection::Vertical => 1,
            };
            let delta = if component == 0 {
                remaining.0
            } else {
                remaining.1
            };
            if delta == 0.0 {
                continue;
            }
            if area.physics == crate::core::ScrollPhysics::Never {
                continue;
            }
            let max_offset = if component == 0 {
                area.max_offset.0
            } else {
                area.max_offset.1
            };
            let state = self.scroll_states.entry(area.id).or_default();
            let (applied, moved) =
                Self::consume_area_component(state, max_offset, component, delta);
            if component == 0 {
                remaining.0 -= applied;
            } else {
                remaining.1 -= applied;
            }
            if moved && first_moved.is_none() {
                first_moved = Some(area.id);
            }
        }
        // Overscroll conversion for whatever is left, innermost
        // bouncing area per axis.
        for component in 0..2 {
            let leftover = if component == 0 {
                remaining.0
            } else {
                remaining.1
            };
            if leftover == 0.0 {
                continue;
            }
            let Some(area) = areas.iter().find(|area| {
                area.physics == crate::core::ScrollPhysics::Bouncing
                    && (component == 0
                        && area.direction == crate::core::ScrollDirection::Horizontal
                        || component == 1
                            && area.direction == crate::core::ScrollDirection::Vertical)
            }) else {
                continue;
            };
            let state = self.scroll_states.entry(area.id).or_default();
            let converted = Self::apply_overscroll(state, component, leftover);
            if converted != 0.0 {
                if first_moved.is_none() {
                    first_moved = Some(area.id);
                }
                if component == 0 {
                    remaining.0 -= converted;
                } else {
                    remaining.1 -= converted;
                }
            }
        }
        if first_moved.is_some() {
            self.hit_areas.clear();
            self.detector_areas.clear();
            self.pressed = None;
        }
        ScrollApply { first_moved }
    }

    /// Scrolls one specific container (ballistic/programmatic steps,
    /// M05.3): consumes on its axis only, with overscroll conversion
    /// when the container bounces. Returns (consumed, remaining).
    pub(crate) fn scroll_area_by(
        &mut self,
        id: ScrollId,
        dx: f32,
        dy: f32,
    ) -> ((f32, f32), (f32, f32)) {
        let Some(area) = self.scroll_area(id) else {
            return ((0.0, 0.0), (dx, dy));
        };
        let component = match area.direction {
            crate::core::ScrollDirection::Horizontal => 0,
            crate::core::ScrollDirection::Vertical => 1,
        };
        let delta = if component == 0 { dx } else { dy };
        let max_offset = if component == 0 {
            area.max_offset.0
        } else {
            area.max_offset.1
        };
        let state = self.scroll_states.entry(id).or_default();
        let (applied, moved) = Self::consume_area_component(state, max_offset, component, delta);
        let mut remaining = delta - applied;
        let mut consumed_component = applied;
        if remaining != 0.0 && area.physics == crate::core::ScrollPhysics::Bouncing {
            let converted = Self::apply_overscroll(state, component, remaining);
            remaining -= converted;
            consumed_component += converted;
            if converted != 0.0 {
                self.hit_areas.clear();
                self.detector_areas.clear();
                self.pressed = None;
            }
        } else if moved {
            self.hit_areas.clear();
            self.detector_areas.clear();
            self.pressed = None;
        }
        // Snap sub-thousandth residuals (f32 cancellation noise from
        // `delta - applied`) to zero: callers branch on an exactly
        // zero remainder to distinguish a bound hit from full
        // consumption, and noise there killed ballistic flings
        // after their first step.
        if remaining.abs() < 0.001 {
            remaining = 0.0;
        }
        let consumed = if component == 0 {
            (consumed_component, 0.0)
        } else {
            (0.0, consumed_component)
        };
        let remaining_pair = if component == 0 {
            (remaining, dy)
        } else {
            (dx, remaining)
        };
        (consumed, remaining_pair)
    }

    /// Like `scroll_by_at` for the vertical axis, returning the
    /// scrolled `ScrollId` (wheel/assist compatibility).
    pub(crate) fn scroll_vertical_id(
        &mut self,
        x: usize,
        y: usize,
        delta: isize,
    ) -> Option<ScrollId> {
        self.scroll_by_at(x, y, 0.0, delta as f32).first_moved
    }

    pub fn write_ppm(&self, output: impl Write) -> io::Result<()> {
        // The CPU backend does expose pixels; without them there is no PPM.
        if self.backend.pixels().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "el backend activo no expone un framebuffer para PPM",
            ));
        }
        let mut output = output;
        self.backend.write_ppm(&mut output)
    }

    /// Presents two rows of pixels per line in an ANSI truecolor terminal.
    pub fn write_terminal(&self, output: impl Write) -> io::Result<()> {
        if self.backend.pixels().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "el backend activo no expone un framebuffer para terminal",
            ));
        }
        let mut output = output;
        self.backend.write_terminal(&mut output)
    }
}

/// Conservative effect margin (logical px) around a node's
/// bounds for damage purposes: elevation shadow, layer
/// filter spread, backdrop blur radius.
fn effect_margin(view: &View) -> i32 {
    // Saturating throughout: user-supplied sigmas can be huge,
    // and the margin is later scaled by transform norms. The
    // 16k logical-px cap only guards arithmetic; damage rects
    // are clipped to the surface before use, so a blur whose
    // true margin exceeds the viewport simply damages all of it.
    // Elevation: the native analytic shadow falls off over
    // 2*depth; under a rotation/scale the compositor instead
    // blurs an expanded silhouette (bottom expansion 1.5*depth
    // plus a 3*sigma fringe with sigma = 0.6*depth), reaching
    // 3.3*depth. Budget the larger extent for both paths.
    let mut margin = (f32::from(view.elevation) * 3.3).ceil() as i32;
    if let Some(options) = &view.layer_options {
        match &options.filter {
            Some(crate::core::ImageFilter::GaussianBlur { sigma }) => {
                margin = margin.saturating_add((sigma * 3.0).ceil() as i32);
            }
            Some(crate::core::ImageFilter::DropShadow {
                offset,
                blur_sigma,
                spread,
                ..
            }) => {
                margin = margin
                    .saturating_add(offset.x.abs().ceil() as i32)
                    .saturating_add(offset.y.abs().ceil() as i32)
                    .saturating_add((blur_sigma * 3.0).ceil() as i32)
                    .saturating_add(spread.ceil() as i32);
            }
            None => {}
        }
    }
    if let Some(sigma) = view.backdrop_blur {
        margin = margin.saturating_add((sigma * 3.0).ceil() as i32);
    }
    margin.min(16_384)
}

fn bounds_identity(path: &[usize], kind_tag: u8) -> u64 {
    crate::core::View::node_id(path, kind_tag).0
}

/// Whether the node paints pixels itself (background,
/// outline, elevation, pressed overlay, layer/backdrop
/// effects, or leaf content). Transparent containers
/// contribute damage only through their descendants.
fn paints_self(view: &View) -> bool {
    if view.background.is_some()
        || view.gradient_end.is_some()
        || view.outline.is_some()
        || view.elevation > 0
        || view.pressed_overlay.is_some()
        || view.backdrop_blur.is_some()
        || view.layer_options.is_some_and(|o| !o.is_identity())
    {
        return true;
    }
    matches!(
        view.content,
        crate::Content::Image(..)
            | crate::Content::Spatial { .. }
            | crate::Content::Typography { .. }
            | crate::Content::TextField { .. }
            | crate::Content::Custom(_)
    )
}

/// Whether any render-transform node carries a non-finite
/// matrix (M06.3): device bounds cannot be established for such
/// subtrees, so damage falls back to the full viewport. Finite
/// (even singular) transforms get exact device-space bounds via
/// `collect_bounds`, including the previous frame's tree.
fn layout_transform_unbounded(layout: &Layout<'_>) -> bool {
    let own = matches!(&layout.view.content, crate::Content::Transform { transform, .. } if !transform.is_finite());
    own || layout
        .children
        .iter()
        .any(|(_, _, child)| layout_transform_unbounded(child))
}

/// `scrolls` moves scrolled content to where it is painted and
/// `clip` is the device area its viewports leave visible.
#[allow(clippy::too_many_arguments)]
fn collect_bounds(
    layout: &Layout<'_>,
    abs_x: i32,
    abs_y: i32,
    to_device: crate::core::Transform2D,
    scrolls: &HashMap<ScrollId, ScrollState>,
    pressed: Option<ButtonId>,
    clip: DamageRect,
    path: &mut Vec<usize>,
    out: &mut NodeBoundsMap,
) {
    let mut margin = effect_margin(layout.view);
    // Glyph rasterization can paint a few pixels outside
    // the measured text bounds (AA fringe, overhang);
    // expand text damage so stale fringe is repainted.
    if matches!(
        layout.view.content,
        crate::Content::Typography { .. } | crate::Content::TextField { .. }
    ) {
        margin += 6;
    }
    // Effective device-space bounds (M06.3): transform the
    // layout rect's corners by the accumulated matrix (the same
    // composition the compositor applies) and expand by the
    // effect margin scaled by the transform's row norms, with
    // outward rounding. Finite transforms — including
    // reflections and singular collapses — stay exact enough
    // that moved/rotated content damages only where it paints.
    let (x0, y0) = (abs_x as f32, abs_y as f32);
    let (x1, y1) = (
        abs_x as f32 + layout.width as f32,
        abs_y as f32 + layout.height as f32,
    );
    let corners = [
        to_device.map_point(crate::core::Point::new(x0, y0)),
        to_device.map_point(crate::core::Point::new(x1, y0)),
        to_device.map_point(crate::core::Point::new(x1, y1)),
        to_device.map_point(crate::core::Point::new(x0, y1)),
    ];
    let scale_x = to_device.a.abs() + to_device.b.abs();
    let scale_y = to_device.c.abs() + to_device.d.abs();
    let expand_x = margin as f32 * scale_x + 1.0;
    let expand_y = margin as f32 * scale_y + 1.0;
    let rect = if corners.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
        (
            (corners.iter().map(|p| p.x).fold(f32::INFINITY, f32::min) - expand_x).floor() as i32,
            (corners.iter().map(|p| p.y).fold(f32::INFINITY, f32::min) - expand_y).floor() as i32,
            (corners
                .iter()
                .map(|p| p.x)
                .fold(f32::NEG_INFINITY, f32::max)
                + expand_x)
                .ceil() as i32,
            (corners
                .iter()
                .map(|p| p.y)
                .fold(f32::NEG_INFINITY, f32::max)
                + expand_y)
                .ceil() as i32,
        )
    } else {
        // Non-finite corners: cover the whole plane; the caller
        // escalates this frame to full damage before comparing.
        (i32::MIN, i32::MIN, i32::MAX, i32::MAX)
    };
    let visible = (
        rect.0.max(clip.0),
        rect.1.max(clip.1),
        rect.2.min(clip.2),
        rect.3.min(clip.3),
    );
    out.insert(
        bounds_identity(path, layout.view.kind_tag()),
        (
            visible,
            // The pressed look is painted from Frame state.
            layout.view.paint_fingerprint_shallow()
                ^ u64::from(super::compositor::is_pressed(layout, pressed)),
            paints_self(layout.view),
        ),
    );
    // Accumulated transform for children, mirroring the
    // compositor: a Transform node wraps its local matrix
    // around the resolved origin at its absolute position.
    let child_to_device = match &layout.view.content {
        crate::Content::Transform {
            transform, origin, ..
        } if transform.is_finite() => {
            let local = *transform;
            let (ox, oy) = origin.resolve(layout.width as f32, layout.height as f32);
            let wrap = crate::core::Transform2D::from_translation(ox, oy)
                .concat(local)
                .concat(crate::core::Transform2D::from_translation(-ox, -oy));
            to_device
                .concat(crate::core::Transform2D::from_translation(
                    abs_x as f32,
                    abs_y as f32,
                ))
                .concat(wrap)
                .concat(crate::core::Transform2D::from_translation(
                    -abs_x as f32,
                    -abs_y as f32,
                ))
        }
        _ => to_device,
    };
    let pad = layout.view.padding as i32;
    // Scrolled content, mirroring the compositor: same clamp
    // to the current range, same rounding.
    let mut shift = (0, 0);
    let mut child_clip = clip;
    if let (crate::Content::Scroll { id, .. }, Some((_, _, child))) =
        (&layout.view.content, layout.children.first())
    {
        let inset = layout.view.padding.saturating_mul(2);
        let max_x = child
            .width
            .saturating_sub(layout.width.saturating_sub(inset)) as f32;
        let max_y = child
            .height
            .saturating_sub(layout.height.saturating_sub(inset)) as f32;
        let mut state = scrolls.get(id).copied().unwrap_or_default();
        let clamp = |v: f32, max: f32| {
            if v.is_finite() {
                v.clamp(0.0, max)
            } else {
                0.0
            }
        };
        state.position = (
            clamp(state.position.0, max_x),
            clamp(state.position.1, max_y),
        );
        let (x, y) = state.effective();
        shift = (x.round() as i32, y.round() as i32);
        // `rect` already includes the outward margin.
        child_clip = visible;
    }
    for (index, (dx, dy, child)) in layout.children.iter().enumerate() {
        path.push(index);
        collect_bounds(
            child,
            (abs_x + pad + *dx as i32).saturating_sub(shift.0),
            (abs_y + pad + *dy as i32).saturating_sub(shift.1),
            child_to_device,
            scrolls,
            pressed,
            child_clip,
            path,
            out,
        );
        path.pop();
    }
}

impl Frame {
    /// Damage vs the previous frame (06B): changed/new/
    /// removed node bounds (effect-expanded), merged
    /// conservatively to full damage when regions are
    /// many or cover most of the viewport. Rasterization
    /// remains complete in this phase; this only tracks.
    fn compute_damage(
        &mut self,
        layout: &Layout<'_>,
        width: usize,
        height: usize,
    ) -> (usize, f64, bool, Vec<DamageRect>) {
        // Non-finite transforms (M06.3): device bounds cannot
        // be established, so current-or-previous presence takes
        // the full-damage fallback for this frame. Finite
        // transforms (M06.2 trees included) now produce exact
        // device-space bounds in `collect_bounds`, so small
        // changes inside transformed subtrees stay partial.
        let unbounded_transform = layout_transform_unbounded(layout);
        if unbounded_transform || self.prev_had_transform {
            let mut new_bounds: NodeBoundsMap = HashMap::new();
            let mut path = Vec::new();
            collect_bounds(
                layout,
                0,
                0,
                crate::core::Transform2D::IDENTITY,
                &self.scroll_states,
                self.pressed,
                (i32::MIN, i32::MIN, i32::MAX, i32::MAX),
                &mut path,
                &mut new_bounds,
            );
            self.prev_bounds = new_bounds;
            self.prev_scroll_offsets = self.scroll_states.clone();
            self.prev_had_transform = unbounded_transform;
            return (1, 100.0, true, Vec::new());
        }
        self.prev_had_transform = false;
        // Scroll changes move content we do not track per
        // node: conservative full damage (06C.2).
        if self.prev_scroll_offsets != self.scroll_states {
            let mut new_bounds: NodeBoundsMap = HashMap::new();
            let mut path = Vec::new();
            collect_bounds(
                layout,
                0,
                0,
                crate::core::Transform2D::IDENTITY,
                &self.scroll_states,
                self.pressed,
                (i32::MIN, i32::MIN, i32::MAX, i32::MAX),
                &mut path,
                &mut new_bounds,
            );
            self.prev_bounds = new_bounds;
            self.prev_scroll_offsets = self.scroll_states.clone();
            return (1, 100.0, true, Vec::new());
        }
        let mut new_bounds: NodeBoundsMap = HashMap::new();
        let mut path = Vec::new();
        collect_bounds(
            layout,
            0,
            0,
            crate::core::Transform2D::IDENTITY,
            &self.scroll_states,
            self.pressed,
            (i32::MIN, i32::MIN, i32::MAX, i32::MAX),
            &mut path,
            &mut new_bounds,
        );
        let (vw, vh) = (width as i64, height as i64);
        let clip_rect = |r: DamageRect| {
            let x0 = (r.0 as i64).clamp(0, vw);
            let y0 = (r.1 as i64).clamp(0, vh);
            let x1 = (r.2 as i64).clamp(0, vw).max(x0);
            let y1 = (r.3 as i64).clamp(0, vh).max(y0);
            (x0, y0, x1.max(x0), y1.max(y0))
        };
        // Rects clipped to nothing (content moved entirely
        // off-screen) contribute no damage: dropping them lets
        // an invisible change correctly reuse the frame instead
        // of degrading partial execution to a silent full pass.
        let push_rect = |rects: &mut Vec<(i64, i64, i64, i64)>, r: (i64, i64, i64, i64)| {
            if r.2 > r.0 && r.3 > r.1 {
                rects.push(r);
            }
        };
        let mut rects: Vec<(i64, i64, i64, i64)> = Vec::new();
        for (id, (rect, shallow, paints)) in &new_bounds {
            match self.prev_bounds.get(id) {
                None => {
                    if *paints {
                        push_rect(&mut rects, clip_rect(*rect));
                    }
                }
                Some((old, old_shallow, painted)) => {
                    let (new_clipped, old_clipped) = (clip_rect(*rect), clip_rect(*old));
                    // Transparent containers (no own paint)
                    // do not damage by bounds alone: their
                    // painted descendants already contributed
                    // their own rects above/below.
                    // One that stopped painting still has old
                    // pixels to erase.
                    if (*paints || *painted)
                        && (new_clipped != old_clipped || old_shallow != shallow)
                    {
                        push_rect(&mut rects, old_clipped);
                        push_rect(&mut rects, new_clipped);
                    }
                }
            }
        }
        for (id, (rect, _, paints)) in &self.prev_bounds {
            if *paints && !new_bounds.contains_key(id) {
                push_rect(&mut rects, clip_rect(*rect));
            }
        }
        self.prev_bounds = new_bounds;
        self.prev_scroll_offsets = self.scroll_states.clone();
        finish_damage(rects, vw, vh)
    }
}

/// Everything besides damage that decides whether the previous
/// frame's pixels are still exact.
type PaintKey = (u64, u64, u64, u64, u64, u8, Option<u64>);

const HIGHLIGHT_WIDTH: i32 = 4;

/// Black band with a white core, visible on any background.
fn push_highlight(list: &mut DisplayList, outer: DamageRect) {
    for (inset, thickness, color) in [
        (0, HIGHLIGHT_WIDTH, Color(0, 0, 0)),
        (1, HIGHLIGHT_WIDTH - 2, Color(255, 255, 255)),
    ] {
        let (x0, y0) = (outer.0 + inset, outer.1 + inset);
        let (x1, y1) = (outer.2 - inset, outer.3 - inset);
        for (left, top, right, bottom) in [
            (x0, y0, x1, y0 + thickness),
            (x0, y1 - thickness, x1, y1),
            (x0, y0 + thickness, x0 + thickness, y1 - thickness),
            (x1 - thickness, y0 + thickness, x1, y1 - thickness),
        ] {
            // Opposite bands of a tiny node may meet.
            let (left, top) = (left.max(x0), top.max(y0));
            let (right, bottom) = (right.min(x1), bottom.min(y1));
            if right <= left || bottom <= top {
                continue;
            }
            list.push(DrawCommand::FillRoundedRect {
                rect: super::painter::RoundedRect {
                    x: left.into(),
                    y: top.into(),
                    width: (right - left) as usize,
                    height: (bottom - top) as usize,
                    radius: 0,
                },
                top: color,
                bottom: color,
            });
        }
    }
}

/// Merges damage rects already clipped to the viewport into
/// `(regions, percent, full, rects)`.
fn finish_damage(
    rects: Vec<(i64, i64, i64, i64)>,
    vw: i64,
    vh: i64,
) -> (usize, f64, bool, Vec<DamageRect>) {
    // Merge overlapping/touching regions (bounded
    // passes): ancestors and descendants of a changed
    // node otherwise inflate the count past the
    // full-damage threshold for purely local changes.
    let mut merged: Vec<(i64, i64, i64, i64)> = Vec::new();
    for rect in rects {
        let mut cur = rect;
        let mut rest: Vec<(i64, i64, i64, i64)> = Vec::new();
        for other in merged {
            if cur.0 <= other.2 && other.0 <= cur.2 && cur.1 <= other.3 && other.1 <= cur.3 {
                cur = (
                    cur.0.min(other.0),
                    cur.1.min(other.1),
                    cur.2.max(other.2),
                    cur.3.max(other.3),
                );
            } else {
                rest.push(other);
            }
        }
        rest.push(cur);
        merged = rest;
    }
    let rects = merged;
    let viewport_area = (vw * vh).max(1) as f64;
    let area: f64 = rects
        .iter()
        .map(|r| ((r.2 - r.0) * (r.3 - r.1)).max(0) as f64)
        .sum();
    let percent = (area / viewport_area * 100.0).min(100.0);
    if rects.len() > 8 || percent > 50.0 {
        (1, 100.0, true, Vec::new())
    } else {
        let regions = rects.len();
        let clipped: Vec<DamageRect> = rects
            .iter()
            .map(|r| (r.0 as i32, r.1 as i32, r.2 as i32, r.3 as i32))
            .collect();
        (regions, percent, false, clipped)
    }
}

/// Axis-aligned rect in logical px (x0, y0, x1, y1).
type DamageRectF = (f64, f64, f64, f64);

/// Conservative device-space bounds (logical px) for damage
/// confinement checks. Overestimates are safe (they only make
/// eligibility stricter); `None` means "cannot bound", which
/// makes unmatched commands ineligible.
fn command_bounds(cmd: &DrawCommand) -> Option<DamageRectF> {
    use super::commands::DrawCommand as C;
    match cmd {
        C::Clear(_) => None,
        C::FillRoundedRect { rect, .. } => Some((
            rect.x as f64,
            rect.y as f64,
            (rect.x + rect.width as i128) as f64,
            (rect.y + rect.height as i128) as f64,
        )),
        C::DrawShadow { rect, depth } => {
            let m = f64::from(*depth) * 2.0 + 8.0;
            Some((
                rect.x as f64 - m,
                rect.y as f64 - m,
                (rect.x + rect.width as i128) as f64 + m,
                (rect.y + rect.height as i128) as f64 + m,
            ))
        }
        C::DrawImage {
            rect, transform, ..
        }
        | C::DrawSpatial {
            rect, transform, ..
        } => {
            let r = crate::core::Rect::new(
                rect.x as f32,
                rect.y as f32,
                rect.width as f32,
                rect.height as f32,
            );
            let m = transform.map_rect(r);
            Some((
                f64::from(m.x),
                f64::from(m.y),
                f64::from(m.x + m.width),
                f64::from(m.y + m.height),
            ))
        }
        C::DrawText {
            x,
            y,
            value,
            style,
            max_width,
            transform,
            ..
        } => {
            let origin = transform.map_point(crate::core::Point::new(*x as f32, *y as f32));
            let width_est =
                max_width.unwrap_or_else(|| value.chars().count() as f32 * style.size * 2.0);
            let height_est = style.size * 2.0;
            Some((
                f64::from(origin.x - width_est),
                f64::from(origin.y - height_est),
                f64::from(origin.x + width_est),
                f64::from(origin.y + height_est),
            ))
        }
        C::DrawPath {
            path, transform, ..
        } => {
            let b = path.bounds();
            let m = transform.map_rect(b);
            Some((
                f64::from(m.x),
                f64::from(m.y),
                f64::from(m.x + m.width),
                f64::from(m.y + m.height),
            ))
        }
        C::PushClip(_) | C::PushTransformedClip { .. } => clip_device_rect(cmd),
        _ => None,
    }
}

/// Device-space rect of a clip command, when it is
/// axis-aligned (plain clip, or a transformed clip under a
/// pure translation). `None` for non-axis clips.
fn clip_device_rect(cmd: &DrawCommand) -> Option<DamageRectF> {
    use super::commands::DrawCommand as C;
    match cmd {
        C::PushClip(clip) => Some((
            clip.left as f64,
            clip.top as f64,
            clip.right as f64,
            clip.bottom as f64,
        )),
        C::PushTransformedClip { rect, transform } => {
            if transform.a == 1.0
                && transform.d == 1.0
                && transform.b == 0.0
                && transform.c == 0.0
                && transform.e.is_finite()
                && transform.f.is_finite()
            {
                let x0 = f64::from(rect.x + transform.e);
                let y0 = f64::from(rect.y + transform.f);
                let x1 = f64::from(rect.x + rect.width + transform.e);
                let y1 = f64::from(rect.y + rect.height + transform.f);
                Some((x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Whether two commands are the same paint translated by
/// `(0, dy)` under the supported classes (KPA-II.4B).
/// Rect geometry is device-space for fills/shadows (baked by
/// the compositor) and layout-space for text/images/paths
/// (the translation lives in their transform). Clips must be
/// identical; layers/backdrop/masks are ineligible.
fn commands_match_shifted(p: &DrawCommand, c: &DrawCommand, dy: i128) -> bool {
    use super::commands::DrawCommand as C;
    fn transform_ok(p: &crate::core::Transform2D, c: &crate::core::Transform2D, dy: i128) -> bool {
        p.a == c.a
            && p.b == c.b
            && p.c == c.c
            && p.d == c.d
            && p.e == c.e
            && (c.f - p.f) == dy as f32
    }
    fn rect_shifted(
        pr: &super::painter::RoundedRect,
        cr: &super::painter::RoundedRect,
        dy: i128,
    ) -> bool {
        pr.x == cr.x
            && pr.width == cr.width
            && pr.height == cr.height
            && pr.radius == cr.radius
            && cr.y - pr.y == dy
    }
    match (p, c) {
        (C::Clear(a), C::Clear(b)) => a == b,
        (
            C::FillRoundedRect {
                rect: pr,
                top: pt,
                bottom: pb,
            },
            C::FillRoundedRect {
                rect: cr,
                top: ct,
                bottom: cb,
            },
        ) => pt == ct && pb == cb && rect_shifted(pr, cr, dy),
        (
            C::DrawShadow {
                rect: pr,
                depth: pd,
            },
            C::DrawShadow {
                rect: cr,
                depth: cd,
            },
        ) => pd == cd && rect_shifted(pr, cr, dy),
        (
            C::DrawImage {
                image: pi,
                rect: pr,
                opacity: po,
                transform: pt,
            },
            C::DrawImage {
                image: ci,
                rect: cr,
                opacity: co,
                transform: ct,
            },
        ) => {
            pi.pixels.as_ptr() == ci.pixels.as_ptr()
                && pi.pixels.len() == ci.pixels.len()
                && pi.width == ci.width
                && pi.height == ci.height
                && po == co
                && pr.width == cr.width
                && pr.height == cr.height
                && pr.radius == cr.radius
                && (cr.x as f32 + ct.e) == (pr.x as f32 + pt.e)
                && (cr.y as f32 + ct.f) - (pr.y as f32 + pt.f) == dy as f32
                && pt.a == ct.a
                && pt.b == ct.b
                && pt.c == ct.c
                && pt.d == ct.d
        }
        (
            C::DrawSpatial {
                content: pc,
                rect: pr,
                transform: pt,
            },
            C::DrawSpatial {
                content: cc,
                rect: cr,
                transform: ct,
            },
        ) => {
            pc.fingerprint() == cc.fingerprint()
                && rect_shifted(pr, cr, cr.y - pr.y)
                && (cr.y as f32 + ct.f) - (pr.y as f32 + pt.f) == dy as f32
                && (pt.a, pt.b, pt.c, pt.d, pt.e) == (ct.a, ct.b, ct.c, ct.d, ct.e)
        }
        (
            C::DrawText {
                x: px,
                y: py,
                value: pv,
                color: pc,
                family: pf,
                style: ps,
                wrap: pw,
                align: pa,
                max_width: pm,
                transform: pt,
            },
            C::DrawText {
                x: cx,
                y: cy,
                value: cv,
                color: cc,
                family: cf,
                style: cs,
                wrap: cw,
                align: ca,
                max_width: cm,
                transform: ct,
            },
        ) => {
            (*cx as f32 + ct.e) == (*px as f32 + pt.e)
                && (*cy as f32 + ct.f) - (*py as f32 + pt.f) == dy as f32
                && pv == cv
                && pc == cc
                && pf == cf
                && ps == cs
                && pw == cw
                && pa == ca
                && pm == cm
                && pt.a == ct.a
                && pt.b == ct.b
                && pt.c == ct.c
                && pt.d == ct.d
        }
        (
            C::DrawPath {
                path: pp,
                transform: pt,
                paint: pa,
            },
            C::DrawPath {
                path: cp,
                transform: ct,
                paint: ca,
            },
        ) => pp.verbs() == cp.verbs() && pa == ca && transform_ok(pt, ct, dy),
        (
            C::BeginLayer {
                options: po,
                bounds: pb,
            },
            C::BeginLayer {
                options: co,
                bounds: cb,
            },
        ) => {
            // Group-opacity layers only (no filters/backdrop):
            // bounds must be the previous bounds shifted by dy,
            // or identical for fixed-position layers.
            po.filter.is_none()
                && po.blend_mode == crate::core::BlendMode::SourceOver
                && co.filter.is_none()
                && co.blend_mode == crate::core::BlendMode::SourceOver
                && po.opacity == co.opacity
                && match (pb, cb) {
                    (None, None) => true,
                    (Some(pr), Some(cr)) => {
                        pr.x == cr.x
                            && pr.width == cr.width
                            && pr.height == cr.height
                            && ((cr.y - pr.y) == dy as f32 || cr.y == pr.y)
                    }
                    _ => false,
                }
        }
        (C::EndLayer, C::EndLayer) => true,
        (C::PushClip(a), C::PushClip(b)) => {
            a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
        }
        // Axis clips vs transformed clips (KPA-II.4B): under a
        // pure translation the compositor emits transformed
        // clips whose device rect is the axis clip shifted by
        // the translation — equivalent by construction.
        (C::PushClip(_), C::PushTransformedClip { .. })
        | (C::PushTransformedClip { .. }, C::PushClip(_))
        | (C::PushTransformedClip { .. }, C::PushTransformedClip { .. }) => {
            match (clip_device_rect(p), clip_device_rect(c)) {
                (Some(pr), Some(cr)) => {
                    pr.0 == cr.0
                        && pr.2 == cr.2
                        && (cr.1 - pr.1) == dy as f64
                        && (cr.3 - pr.3) == dy as f64
                }
                _ => false,
            }
        }
        (C::PopClip, C::PopClip) => true,
        _ => false,
    }
}

/// Candidate vertical dy values from the first few
/// geometrically comparable command pairs.
fn dy_candidates(prev: &[DrawCommand], cur: &[DrawCommand]) -> Vec<i128> {
    use super::commands::DrawCommand as C;
    fn pair_dy(p: &DrawCommand, c: &DrawCommand) -> Option<i128> {
        match (p, c) {
            (C::FillRoundedRect { rect: pr, .. }, C::FillRoundedRect { rect: cr, .. }) => {
                Some(cr.y - pr.y)
            }
            // DrawShadow rects are excluded as dy sources: the
            // compositor rounds their translation, which would
            // fabricate an integer candidate for fractional
            // content shifts. Shadows still match under a dy
            // derived from fill/text/image/path evidence.
            (
                C::DrawText {
                    y: py,
                    transform: pt,
                    ..
                },
                C::DrawText {
                    y: cy,
                    transform: ct,
                    ..
                },
            ) => {
                let d = (*cy as f32 + ct.f) - (*py as f32 + pt.f);
                if d.is_finite() && d.fract() == 0.0 {
                    Some(d as i128)
                } else {
                    None
                }
            }
            (
                C::DrawImage {
                    rect: pr,
                    transform: pt,
                    ..
                },
                C::DrawImage {
                    rect: cr,
                    transform: ct,
                    ..
                },
            ) => {
                let d = (cr.y as f32 + ct.f) - (pr.y as f32 + pt.f);
                if d.is_finite() && d.fract() == 0.0 {
                    Some(d as i128)
                } else {
                    None
                }
            }
            (C::DrawPath { transform: pt, .. }, C::DrawPath { transform: ct, .. }) => {
                let d = ct.f - pt.f;
                if d.is_finite() && d.fract() == 0.0 {
                    Some(d as i128)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
    let mut out: Vec<i128> = Vec::new();
    // Same-index pairs first: fixed chrome precedes the
    // scrolled region at identical indices in both lists.
    for (p, c) in prev.iter().zip(cur.iter()) {
        if let Some(d) = pair_dy(p, c) {
            if d != 0 && !out.contains(&d) {
                out.push(d);
            }
            if !out.is_empty() {
                break;
            }
        }
    }
    for p in prev.iter().take(8) {
        for c in cur.iter().take(8) {
            if let Some(d) = pair_dy(p, c)
                && d != 0
                && !out.contains(&d)
            {
                out.push(d);
            }
        }
    }
    out
}

/// Exact union area of logical rects clamped to the
/// viewport (coordinate-compression sweep; rect counts here
/// are command-scale, so the O(n^2) strip scan is bounded
/// and cheap relative to rasterization).
fn union_area(rects: &[DamageRectF], vw: f64, vh: f64) -> f64 {
    let clamped: Vec<DamageRectF> = rects
        .iter()
        .map(|r| {
            (
                r.0.max(0.0).min(vw),
                r.1.max(0.0).min(vh),
                r.2.max(0.0).min(vw),
                r.3.max(0.0).min(vh),
            )
        })
        .filter(|r| r.2 > r.0 && r.3 > r.1)
        .collect();
    if clamped.is_empty() {
        return 0.0;
    }
    let mut xs: Vec<f64> = Vec::with_capacity(clamped.len() * 2);
    for r in &clamped {
        xs.push(r.0);
        xs.push(r.2);
    }
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    xs.dedup();
    let mut area = 0.0f64;
    for pair in xs.windows(2) {
        let (x0, x1) = (pair[0], pair[1]);
        if x1 <= x0 {
            continue;
        }
        let mut ys: Vec<(f64, f64)> = clamped
            .iter()
            .filter(|r| r.0 <= x0 && r.2 >= x1)
            .map(|r| (r.1, r.3))
            .collect();
        if ys.is_empty() {
            continue;
        }
        ys.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let (mut cur0, mut cur1) = ys[0];
        let mut covered = 0.0;
        for &(y0, y1) in &ys[1..] {
            if y0 > cur1 {
                covered += cur1 - cur0;
                cur0 = y0;
                cur1 = y1;
            } else if y1 > cur1 {
                cur1 = y1;
            }
        }
        covered += cur1 - cur0;
        area += (x1 - x0) * covered;
    }
    area
}

/// Scroll-blit plan (KPA-II.4B): when `cur` is `prev`
/// translated by `(0, dy)` plus viewport-confined
/// entering/leaving commands, returns `(dy, extra_damage)`
/// where extra_damage (logical px) covers the bounds of
/// unmatched commands (entering: current coords; leaving:
/// shifted coords). `None` on any doubt — callers fall back
/// to the ordinary plans with pixels untouched.
fn scroll_blit_plan(
    prev: &[DrawCommand],
    cur: &[DrawCommand],
    viewport: (f64, f64),
) -> Option<(i128, Vec<DamageRectF>)> {
    use super::commands::DrawCommand as C;
    if prev.is_empty() || cur.is_empty() {
        return None;
    }
    let (vw, vh) = viewport;
    if !(vw > 0.0 && vh > 0.0 && vw.is_finite() && vh.is_finite()) {
        return None;
    }
    for dy in dy_candidates(prev, cur) {
        if dy.unsigned_abs() as f64 >= vh {
            continue;
        }
        // Region of the new frame covered by shifted old pixels.
        let (mut i, mut j) = (0usize, 0usize);
        let mut extra: Vec<DamageRectF> = Vec::new();
        let mut matched_any = false;
        let mut ok = true;
        // Unmatched clip pushes skipped on each side; their
        // PopClips may then be skipped without bounds.
        let (mut cur_push_depth, mut prev_push_depth) = (0usize, 0usize);
        while i < prev.len() && j < cur.len() {
            if commands_match_shifted(&prev[i], &cur[j], dy) {
                matched_any = true;
                i += 1;
                j += 1;
                continue;
            }
            // Current-only (entering) command: its bounds join
            // the damage set (partial replay redraws it over
            // the blitted pixels exactly).
            match &cur[j] {
                C::PopClip if cur_push_depth > 0 => {
                    cur_push_depth -= 1;
                    j += 1;
                    continue;
                }
                C::PushClip(_) | C::PushTransformedClip { .. } => {
                    if command_bounds(&cur[j]).is_some() {
                        cur_push_depth += 1;
                        j += 1;
                        continue;
                    }
                }
                _ => {
                    if let Some(b) = command_bounds(&cur[j]) {
                        extra.push(b);
                        j += 1;
                        continue;
                    }
                }
            }
            // Previous-only (leaving) command: shifted bounds
            // join the damage set (stale pixels there are
            // cleared and repainted by the partial replay).
            match &prev[i] {
                C::PopClip if prev_push_depth > 0 => {
                    prev_push_depth -= 1;
                    i += 1;
                    continue;
                }
                C::PushClip(_) | C::PushTransformedClip { .. } => {
                    if command_bounds(&prev[i]).is_some() {
                        prev_push_depth += 1;
                        i += 1;
                        continue;
                    }
                }
                _ => {
                    if let Some(b) = command_bounds(&prev[i]) {
                        extra.push((b.0, b.1 + dy as f64, b.2, b.3 + dy as f64));
                        i += 1;
                        continue;
                    }
                }
            }
            ok = false;
            break;
        }
        if !ok || !matched_any {
            continue;
        }
        // Tails: same damage/depth rules.
        while j < cur.len() && ok {
            match &cur[j] {
                C::PopClip if cur_push_depth > 0 => {
                    cur_push_depth -= 1;
                    j += 1;
                }
                C::PushClip(_) | C::PushTransformedClip { .. } => {
                    if command_bounds(&cur[j]).is_some() {
                        cur_push_depth += 1;
                        j += 1;
                    } else {
                        ok = false;
                    }
                }
                _ => match command_bounds(&cur[j]) {
                    Some(b) => {
                        extra.push(b);
                        j += 1;
                    }
                    None => ok = false,
                },
            }
        }
        while i < prev.len() && ok {
            match &prev[i] {
                C::PopClip if prev_push_depth > 0 => {
                    prev_push_depth -= 1;
                    i += 1;
                }
                C::PushClip(_) | C::PushTransformedClip { .. } => {
                    if command_bounds(&prev[i]).is_some() {
                        prev_push_depth += 1;
                        i += 1;
                    } else {
                        ok = false;
                    }
                }
                _ => match command_bounds(&prev[i]) {
                    Some(b) => {
                        extra.push((b.0, b.1 + dy as f64, b.2, b.3 + dy as f64));
                        i += 1;
                    }
                    None => ok = false,
                },
            }
        }
        if !ok {
            continue;
        }
        // Profitability: union of damage (strips + unmatched
        // bounds, clamped to the viewport) must stay below
        // half the viewport; otherwise the ordinary plans are
        // cheaper than blit + replay. Union (not summed rect
        // areas) so overlapping entering/leaving bounds do
        // not double-count (KPA-II.8).
        let strip = if dy > 0 {
            (0.0, 0.0, vw, dy as f64)
        } else {
            (0.0, vh + dy as f64, vw, vh)
        };
        let mut damage_rects: Vec<DamageRectF> = vec![strip];
        damage_rects.extend(extra.iter().copied());
        if union_area(&damage_rects, vw, vh) >= 0.5 * vw * vh {
            continue;
        }
        if ok {
            let _ = C::Clear(crate::Color(0, 0, 0));
            return Some((dy, extra));
        }
    }
    None
}

#[cfg(test)]
mod layout_fit_tests {
    use crate::app::Application;
    use crate::gallery::{GalleryApp, GalleryScreen};
    use crate::material::MaterialTheme;
    use crate::widgets::{BuildContext, StateStore};

    fn max_width(layout: &super::super::layout::Layout<'_>) -> usize {
        // Content inside a horizontal scroll container measures
        // wider than the viewport by design (it is clipped and
        // translated); only the container's own fitted width
        // participates in the narrow-viewport budget.
        if matches!(
            layout.view.content,
            crate::Content::Scroll {
                direction: crate::ScrollDirection::Horizontal,
                ..
            }
        ) {
            return layout.width;
        }
        layout
            .children
            .iter()
            .map(|(_, _, child)| max_width(child))
            .max()
            .unwrap_or(0)
            .max(layout.width)
    }

    /// Every gallery screen must fit a narrow phone
    /// viewport (393 logical px): no node may measure
    /// wider than the available width, or ancestors
    /// widen past the screen and content clips at the
    /// right edge (Phase 07G gallery layout audit).
    #[test]
    fn gallery_screens_fit_narrow_viewport() {
        let mut frame = super::Frame::new(393, 784, crate::Color(255, 255, 255)).unwrap();
        let theme = MaterialTheme::light();
        for density in [1.0f32, 2.75] {
            frame.resize_with_density_f32(393, 784, density).unwrap();
            for screen in GalleryScreen::ALL {
                let app = GalleryApp::with_screen(screen);
                let mut store = StateStore::default();
                let mut ctx = BuildContext::new(&mut store);
                let root = app.build_with_context(&theme, &mut ctx);
                let layout = super::super::layout::Layout::measure(
                    &root,
                    393,
                    &frame.typography,
                    frame.density(),
                )
                .unwrap();
                let widest = max_width(&layout);
                assert!(
                    widest <= 393,
                    "{screen:?} has a node measuring {widest}px at 393px viewport (density {density})"
                );
            }
        }
        let _ = &mut frame;
    }

    /// A single-line text field with long content clamps
    /// its measured width to the available width (it
    /// scrolls internally) instead of widening parents.
    #[test]
    fn text_field_measure_clamps_to_available_width() {
        use crate::widgets::{TextField, WidgetKey};
        let mut frame = super::Frame::new(393, 784, crate::Color(255, 255, 255)).unwrap();
        let mut store = StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        let view = TextField::new(WidgetKey::new("test", "field"), crate::ButtonId(1))
            .initial("Un texto largo que debe desplazarse horizontalmente al editarlo")
            .build(&mut ctx);
        let layout =
            super::super::layout::Layout::measure(&view, 300, &frame.typography, frame.density())
                .unwrap();
        assert!(
            layout.width <= 300,
            "text field measured {}px at 300px available",
            layout.width
        );
        let natural =
            super::super::layout::Layout::measure(&view, 0, &frame.typography, frame.density())
                .unwrap();
        assert!(natural.width > 300, "intrinsic probe keeps natural width");
        let _ = &mut frame;
    }

    #[test]
    fn union_area_does_not_double_count_overlaps() {
        use super::union_area;
        // Two 50x50 squares overlapping in a 25x25 corner:
        // union = 2500 + 2500 - 625 = 4375 (sum would be 5000).
        let rects = [(0.0, 0.0, 50.0, 50.0), (25.0, 25.0, 75.0, 75.0)];
        assert_eq!(union_area(&rects, 480.0, 800.0), 4375.0);
        // Clamping to the viewport.
        let outside = [(-10.0, -10.0, 100.0, 100.0)];
        assert_eq!(union_area(&outside, 480.0, 800.0), 10_000.0);
        assert_eq!(union_area(&[], 480.0, 800.0), 0.0);
    }
}
