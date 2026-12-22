//! Layer compositing infrastructure: the offscreen layer
//! state, the bounded intermediate-surface pool, and the
//! per-frame layer statistics the backend reports.
//!
//! Blend mathematics itself lives in `core::color`
//! (`Premultiplied::blend`); this module owns the surfaces
//! those blends run over. Filters live in `engine::effects`.

pub(super) mod layer;
pub(super) mod surface_pool;

use std::time::Duration;

pub(super) use surface_pool::SurfacePool;

/// Per-frame and cumulative layer counters (diagnostics).
/// Times/actives describe the last executed frame; allocated
/// and reused counts are cumulative for the backend's life.
/// Zero means "nothing measured" — values are never estimated.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct LayerStats {
    /// Deepest simultaneous layer nesting in the last frame.
    pub(super) active_layers_max: usize,
    /// Layers completed (composited) in the last frame.
    pub(super) layers_completed: usize,
    /// Intermediate surfaces allocated since creation.
    pub(super) surfaces_allocated: u64,
    /// Pool checkouts served by a retained buffer.
    pub(super) surfaces_reused: u64,
    /// Bytes in live layer surfaces plus the retained pool.
    pub(super) intermediate_bytes: usize,
    /// Peak of the above during the last frame.
    pub(super) peak_intermediate_bytes: usize,
    /// Time spent compositing finished layers onto parents.
    pub(super) composite_duration: Duration,
    /// Time spent in filters (blur/shadow) and backdrop blur.
    pub(super) filter_duration: Duration,
    /// Pixels touched by layer compositing/filtering.
    pub(super) pixels_processed: u64,
    /// Premultiplied bytes copied into backdrop snapshots
    /// during the last frame (CPU backend; region-sized).
    pub(super) backdrop_snapshot_bytes: usize,
    /// Images drawn upscaled beyond 1.25x their source
    /// pixels in the last frame (CPU backend): the raster
    /// quality warning for fixed-size cached rasters.
    pub(super) image_upscale_warnings: usize,
}
