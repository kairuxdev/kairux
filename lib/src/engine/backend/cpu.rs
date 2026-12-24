//! CPU backend: executes the DisplayList with Kairux's current
//! algorithms (Painter + Surface + FontManager) on the main
//! RGB target, rewriting none of them. The clip stack mirrors
//! the compositor's PushClip/PopClip; every primitive receives
//! the effective clip (stack top), just as when the compositor
//! passed explicit clips to `Painter`.
//!
//! Layers (Phase 04): while a layer is open, commands render
//! into an offscreen premultiplied `RgbaSurface` from the
//! bounded surface pool instead of the main surface — paths
//! through the vector rasterizer's RGBA composite, rects as
//! gradient path fills, images bilinearly, text by glyph
//! coverage — then `EndLayer` applies filter, mask and group
//! opacity (in that order) and blends the result onto the
//! parent once per pixel.

use std::io::{self, Write};
use std::time::{Duration, Instant};

use crate::Color;
use crate::core::{
    BlendMode, Brush, ColorA, ImageFilter, LayerOptions, OpacityMask, Paint, Path, Point,
    Premultiplied, Rect, Transform2D,
};
use crate::typography::{FontManager, FontManagerError, LayoutConfig};

use super::super::commands::{DrawCommand, command_device_bounds};
use super::super::composition::layer::LayerState;
use super::super::composition::{LayerStats, SurfacePool};
use super::super::effects::{blur, mask::MaskEntry, shadow};
use super::super::painter::{Painter, TypographyPaint, physical_transform, rotated_clips_allow};
use super::super::raster;
use super::super::surface::{Clip, ClipRegion, EffectiveClip, Surface, scaled_coord};
use super::RenderBackend;

/// Hard cap on intermediate layer pixels (16M px ≈ 64 MiB of
/// premultiplied RGBA): larger requests degrade to an empty
/// layer instead of risking an unbounded allocation.
const MAX_LAYER_PIXELS: usize = 16_777_216;

/// Hard cap on simultaneously open layers, mirroring the GPU
/// planner's `MAX_LAYER_DEPTH` (REN-16, Phase M00.1): deeper
/// nesting degrades to empty layers instead of allocating
/// unbounded live surfaces. The pool bounds *retained*
/// surfaces only, never live ones.
const MAX_LAYER_DEPTH: usize = 8;

/// Software backend over its own RGB `Surface`, with a layer
/// stack and a bounded intermediate-surface pool.
pub(in super::super) struct CpuBackend {
    surface: Surface,
    clip_stack: Vec<ClipRegion>,
    layers: Vec<LayerState>,
    masks: Vec<MaskEntry>,
    pool: SurfacePool,
    stats: LayerStats,
    last_raster_duration: Duration,
    /// Partial-execution base clip + damage rects (06C.4);
    /// `None` outside `execute_partial`.
    partial_clip: Option<Clip>,
    partial_rects: Vec<Clip>,
    /// Commands processed / bounds-skipped by the last
    /// `execute_partial` (M06.3 diagnostics).
    partial_executed: usize,
    partial_skipped: usize,
    /// Increments on every successful surface resize.
    target_generation: u64,
    /// KPA-06A reusable filter scratch (blur tmp + shadow
    /// temporaries); contents overwritten per call.
    blur_scratch: blur::BlurScratch,
    shadow_scratch: shadow::ShadowScratch,
    /// Bounded coverage-mask cache for CPU vector paths.
    path_cache: raster::PathMaskCache,
}

impl CpuBackend {
    pub(in super::super) fn new(surface: Surface) -> Self {
        Self {
            surface,
            clip_stack: Vec::new(),
            layers: Vec::new(),
            masks: Vec::new(),
            pool: SurfacePool::new(),
            stats: LayerStats::default(),
            last_raster_duration: Duration::ZERO,
            partial_clip: None,
            partial_rects: Vec::new(),
            partial_executed: 0,
            partial_skipped: 0,
            target_generation: 0,
            blur_scratch: blur::BlurScratch::new(),
            shadow_scratch: shadow::ShadowScratch::new(),
            path_cache: raster::PathMaskCache::new(),
        }
    }

    /// Effective clip (axis fold + rotated regions) for the
    /// next painter/vector operation.
    fn effective_clip(&self) -> EffectiveClip {
        let mut effective = EffectiveClip::from_stack(&self.clip_stack, self.surface.dimensions());
        if let Some(base) = &self.partial_clip {
            effective.axis.left = effective.axis.left.max(base.left);
            effective.axis.top = effective.axis.top.max(base.top);
            effective.axis.right = effective.axis.right.min(base.right);
            effective.axis.bottom = effective.axis.bottom.min(base.bottom);
            if effective.axis.right < effective.axis.left {
                effective.axis.right = effective.axis.left;
            }
            if effective.axis.bottom < effective.axis.top {
                effective.axis.bottom = effective.axis.top;
            }
        }
        effective
    }

    fn note_peak(&mut self) {
        let live: usize = self
            .layers
            .iter()
            .filter_map(|layer| layer.surface.as_ref().map(|s| s.byte_len()))
            .sum();
        let total = live + self.pool.retained_bytes();
        self.stats.intermediate_bytes = total;
        if total > self.stats.peak_intermediate_bytes {
            self.stats.peak_intermediate_bytes = total;
        }
    }

    fn sync_pool_counters(&mut self) {
        self.stats.surfaces_allocated = self.pool.allocated();
        self.stats.surfaces_reused = self.pool.reused();
    }

    /// Opens a layer: resolves its device-physical rect
    /// (bounds ∩ current clip, expanded by the filter margin,
    /// clamped to the framebuffer) and checks out a pooled
    /// surface. Degenerate or oversized rects open an empty
    /// layer whose draws are discarded (never a panic).
    fn begin_layer(&mut self, options: LayerOptions, bounds: Option<Rect>) {
        let density = self.surface.density();
        let (main_w, main_h) = self.surface.pixel_dimensions();
        let clip = self.effective_clip().axis;
        let requested = bounds.unwrap_or_else(|| {
            Rect::new(
                clip.left as f32,
                clip.top as f32,
                clip.right.saturating_sub(clip.left) as f32,
                clip.bottom.saturating_sub(clip.top) as f32,
            )
        });
        let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
        let (ml, mt, mr, mb) = options
            .filter
            .map(|filter| filter.margin())
            .unwrap_or((0.0, 0.0, 0.0, 0.0));
        let lo_x = (finite(requested.x) - ml).max(clip.left as f32);
        let lo_y = (finite(requested.y) - mt).max(clip.top as f32);
        let hi_x = (finite(requested.right()) + mr).min(clip.right as f32);
        let hi_y = (finite(requested.bottom()) + mb).min(clip.bottom as f32);
        let origin_x = (lo_x * density).floor().max(0.0) as i64;
        let origin_y = (lo_y * density).floor().max(0.0) as i64;
        let right = ((hi_x * density).ceil().max(0.0) as i64).min(main_w as i64);
        let bottom = ((hi_y * density).ceil().max(0.0) as i64).min(main_h as i64);
        let width = (right - origin_x).max(0) as usize;
        let height = (bottom - origin_y).max(0) as usize;
        let pixels = width.saturating_mul(height);
        let surface = if width == 0
            || height == 0
            || pixels > MAX_LAYER_PIXELS
            || self.layers.len() >= MAX_LAYER_DEPTH
        {
            None
        } else {
            match self.pool.acquire(width, height) {
                Ok((surface, _)) => Some(surface),
                Err(_) => None,
            }
        };
        let mask = self.masks.last().cloned();
        self.layers.push(LayerState {
            surface,
            origin_x,
            origin_y,
            options,
            clip_depth: self.clip_stack.len(),
            mask,
        });
        self.stats.active_layers_max = self.stats.active_layers_max.max(self.layers.len());
        self.sync_pool_counters();
        self.note_peak();
    }

    /// Closes the innermost layer (no-op when none is open):
    /// filter -> mask -> group opacity -> one blend per pixel
    /// onto the parent, surface back to the pool, clips opened
    /// inside the layer truncated.
    fn end_top_layer(&mut self) {
        let Some(state) = self.layers.pop() else {
            return;
        };
        self.clip_stack.truncate(state.clip_depth);
        let Some(mut surface) = state.surface else {
            return;
        };
        let density = self.surface.density();
        let (width, height) = surface.pixel_dimensions();
        let composite_started = Instant::now();
        let filter_started = Instant::now();
        match state.options.filter {
            Some(ImageFilter::GaussianBlur { sigma }) => {
                blur::gaussian_blur_scratch(&mut surface, sigma * density, &mut self.blur_scratch);
                self.stats.pixels_processed = self
                    .stats
                    .pixels_processed
                    .saturating_add((width * height) as u64);
            }
            Some(ImageFilter::DropShadow {
                color,
                offset,
                blur_sigma,
                spread,
            }) => {
                let processed = shadow::apply_drop_shadow_scratch(
                    &mut surface,
                    color,
                    (
                        (offset.x * density).round() as i64,
                        (offset.y * density).round() as i64,
                    ),
                    blur_sigma * density,
                    spread * density,
                    &mut self.shadow_scratch,
                );
                self.stats.pixels_processed = self.stats.pixels_processed.saturating_add(processed);
            }
            None => {}
        }
        self.stats.filter_duration += filter_started.elapsed();
        if let Some(mask) = &state.mask {
            let processed = mask.apply_to(&mut surface, state.origin_x, state.origin_y, density);
            self.stats.pixels_processed = self.stats.pixels_processed.saturating_add(processed);
        }
        if state.options.opacity < 255 {
            surface.scale_alpha(state.options.opacity);
        }
        let mode = state.options.blend_mode;
        let mut processed = 0u64;
        // Parent layer (nested) first; otherwise the main RGB
        // surface. Borrowing: state is owned, layers/surface are
        // disjoint fields reached sequentially.
        if let Some(parent) = self.layers.last_mut() {
            if let Some(parent_surface) = parent.surface.as_mut() {
                let (parent_w, parent_h) = parent_surface.pixel_dimensions();
                let skip_transparent = matches!(
                    mode,
                    BlendMode::SourceOver
                        | BlendMode::DestinationOver
                        | BlendMode::Multiply
                        | BlendMode::Screen
                );
                // Intersection of the layer rect (device space)
                // with the parent surface, in layer-local coords.
                let dx0 = state.origin_x - parent.origin_x;
                let dy0 = state.origin_y - parent.origin_y;
                let x_lo = (-dx0).max(0) as usize;
                let y_lo = (-dy0).max(0) as usize;
                let x_hi = (parent_w as i64 - dx0).min(width as i64).max(0) as usize;
                let y_hi = (parent_h as i64 - dy0).min(height as i64).max(0) as usize;
                let src_pixels = surface.pixels();
                let dst_pixels = parent_surface.pixels_mut();
                for y in y_lo..y_hi {
                    let src_row = &src_pixels[y * width + x_lo..y * width + x_hi];
                    let dst_row = &mut dst_pixels[(dy0 as usize + y) * parent_w
                        + (dx0 as usize + x_lo)
                        ..(dy0 as usize + y) * parent_w + (dx0 as usize + x_hi)];
                    for (dst_px, &source) in dst_row.iter_mut().zip(src_row.iter()) {
                        if source.a == 0 && skip_transparent {
                            continue;
                        }
                        *dst_px = source.blend(mode, *dst_px);
                        processed += 1;
                    }
                }
            }
        } else {
            let (main_w, main_h) = self.surface.pixel_dimensions();
            let skip_transparent = matches!(
                mode,
                BlendMode::SourceOver
                    | BlendMode::DestinationOver
                    | BlendMode::Multiply
                    | BlendMode::Screen
            );
            let dx0 = state.origin_x;
            let dy0 = state.origin_y;
            let x_lo = (-dx0).max(0) as usize;
            let y_lo = (-dy0).max(0) as usize;
            let x_hi = (main_w as i64 - dx0).min(width as i64).max(0) as usize;
            let y_hi = (main_h as i64 - dy0).min(height as i64).max(0) as usize;
            let background = self.surface.background();
            let src_pixels = surface.pixels();
            let dst_pixels = self.surface.pixels_mut();
            for y in y_lo..y_hi {
                let src_row = &src_pixels[y * width + x_lo..y * width + x_hi];
                let dst_row = &mut dst_pixels[(dy0 as usize + y) * main_w + (dx0 as usize + x_lo)
                    ..(dy0 as usize + y) * main_w + (dx0 as usize + x_hi)];
                for (dst_px, &source) in dst_row.iter_mut().zip(src_row.iter()) {
                    if source.a == 0 && skip_transparent {
                        continue;
                    }
                    let blended = source.blend(mode, Premultiplied::from_rgb(*dst_px));
                    // Alpha-reducing modes erase toward
                    // transparent; present over the frame
                    // background instead of black.
                    *dst_px = if blended.a == 255 {
                        blended.to_color_a().rgb()
                    } else {
                        blended
                            .source_over(Premultiplied::from_rgb(background))
                            .to_color_a()
                            .rgb()
                    };
                    processed += 1;
                }
            }
        }
        self.stats.pixels_processed = self.stats.pixels_processed.saturating_add(processed);
        self.stats.composite_duration += composite_started.elapsed();
        self.stats.layers_completed += 1;
        self.pool.release(surface);
        self.sync_pool_counters();
        self.note_peak();
    }

    /// Fills the top layer's clipped rect with an opaque color
    /// (the layer-target Clear).
    fn fill_layer_clear(&mut self, color: Color) {
        let density = self.surface.density();
        let (main_w, main_h) = self.surface.pixel_dimensions();
        let device_clip = self
            .effective_clip()
            .axis
            .scaled_f32(density)
            .clamped(main_w, main_h);
        let Some(layer) = self.layers.last_mut() else {
            return;
        };
        let Some(surface) = layer.surface.as_mut() else {
            return;
        };
        let premult = Premultiplied::from_rgb(color);
        let (width, height) = surface.pixel_dimensions();
        let left = (device_clip.left as i64 - layer.origin_x).clamp(0, width as i64) as usize;
        let top = (device_clip.top as i64 - layer.origin_y).clamp(0, height as i64) as usize;
        let right = (device_clip.right as i64 - layer.origin_x).clamp(0, width as i64) as usize;
        let bottom = (device_clip.bottom as i64 - layer.origin_y).clamp(0, height as i64) as usize;
        for y in top..bottom {
            for x in left..right {
                surface.set_premult(x, y, premult);
            }
        }
    }

    /// Backdrop blur: snapshot the region (plus margin) from
    /// the current parent target, blur the snapshot, and
    /// composite it back over the same region. Region-sized
    /// work only; the rest of the frame is never copied.
    fn draw_backdrop_blur(&mut self, rect: Rect, sigma: f32, opacity: u8) {
        if opacity == 0 || rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let density = self.surface.density();
        let clip = self.effective_clip().axis;
        let margin = (3.0 * sigma.max(0.0)).ceil();
        let lo_x = (rect.x - margin).max(clip.left as f32);
        let lo_y = (rect.y - margin).max(clip.top as f32);
        let hi_x = (rect.right() + margin).min(clip.right as f32);
        let hi_y = (rect.bottom() + margin).min(clip.bottom as f32);
        let origin_x = (lo_x * density).floor().max(0.0) as i64;
        let origin_y = (lo_y * density).floor().max(0.0) as i64;
        let (main_w, main_h) = self.surface.pixel_dimensions();
        let right = ((hi_x * density).ceil().max(0.0) as i64).min(main_w as i64);
        let bottom = ((hi_y * density).ceil().max(0.0) as i64).min(main_h as i64);
        let width = (right - origin_x).max(0) as usize;
        let height = (bottom - origin_y).max(0) as usize;
        if width == 0 || height == 0 || width.saturating_mul(height) > MAX_LAYER_PIXELS {
            return;
        }
        let started = Instant::now();
        let Ok((mut snapshot, _)) = self.pool.acquire(width, height) else {
            return;
        };
        // Snapshot the parent target's region into premultiplied
        // form, blur it, then composite it straight back.
        let in_layer = !self.layers.is_empty();
        if in_layer {
            let parent_missing = self
                .layers
                .last()
                .is_none_or(|layer| layer.surface.is_none());
            if parent_missing {
                self.pool.release(snapshot);
                return;
            }
            let layer = self.layers.last_mut().expect("checked above");
            let parent = layer.surface.as_mut().expect("checked above");
            for y in 0..height {
                for x in 0..width {
                    let dx = origin_x + x as i64 - layer.origin_x;
                    let dy = origin_y + y as i64 - layer.origin_y;
                    let value = if dx >= 0 && dy >= 0 {
                        parent.premult_at(dx as usize, dy as usize)
                    } else {
                        Premultiplied::TRANSPARENT
                    };
                    snapshot.set_premult(x, y, value);
                }
            }
            blur::gaussian_blur_scratch(&mut snapshot, sigma * density, &mut self.blur_scratch);
            if opacity < 255 {
                snapshot.scale_alpha(opacity);
            }
            for y in 0..height {
                for x in 0..width {
                    let dx = origin_x + x as i64 - layer.origin_x;
                    let dy = origin_y + y as i64 - layer.origin_y;
                    if dx >= 0 && dy >= 0 {
                        // Re-borrow parent after snapshot ops
                        // (sequential, disjoint locals).
                        let source = snapshot.premult_at(x, y);
                        if source.a > 0 {
                            parent.blend_pixel(
                                dx as usize,
                                dy as usize,
                                source,
                                BlendMode::SourceOver,
                            );
                        }
                    }
                }
            }
        } else {
            // Region copy only (REN-10): rows are read straight
            // from the live surface slice — no full-frame clone.
            {
                let main_pixels = self.surface.pixels();
                for y in 0..height {
                    for x in 0..width {
                        let device_x = (origin_x + x as i64) as usize;
                        let device_y = (origin_y + y as i64) as usize;
                        let value =
                            Premultiplied::from_rgb(main_pixels[device_y * main_w + device_x]);
                        snapshot.set_premult(x, y, value);
                    }
                }
            }
            blur::gaussian_blur_scratch(&mut snapshot, sigma * density, &mut self.blur_scratch);
            if opacity < 255 {
                snapshot.scale_alpha(opacity);
            }
            let pixels = self.surface.pixels_mut();
            for y in 0..height {
                for x in 0..width {
                    let source = snapshot.premult_at(x, y);
                    if source.a == 0 {
                        continue;
                    }
                    let device_x = (origin_x + x as i64) as usize;
                    let device_y = (origin_y + y as i64) as usize;
                    let index = device_y * main_w + device_x;
                    pixels[index] = source
                        .blend(
                            BlendMode::SourceOver,
                            Premultiplied::from_rgb(pixels[index]),
                        )
                        .to_color_a()
                        .rgb();
                }
            }
        }
        self.stats.filter_duration += started.elapsed();
        self.stats.backdrop_snapshot_bytes = self
            .stats
            .backdrop_snapshot_bytes
            .saturating_add(width * height * 4);
        self.stats.pixels_processed = self
            .stats
            .pixels_processed
            .saturating_add((width * height) as u64);
        self.pool.release(snapshot);
        self.sync_pool_counters();
    }
}

/// Bilinear RGB sampling of an `RgbImage` at fractional source
/// coordinates (layer-target image draws).
fn sample_bilinear(image: &crate::widgets::RgbImage, sx: f32, sy: f32) -> (u8, u8, u8) {
    let width = image.width as i64;
    let height = image.height as i64;
    let sample = |x: i64, y: i64| -> [f32; 3] {
        let cx = x.clamp(0, width - 1) as usize;
        let cy = y.clamp(0, height - 1) as usize;
        let index = (cy * image.width + cx) * 3;
        [
            f32::from(image.pixels[index]),
            f32::from(image.pixels[index + 1]),
            f32::from(image.pixels[index + 2]),
        ]
    };
    let x0 = sx.floor() as i64;
    let y0 = sy.floor() as i64;
    let fx = sx - x0 as f32;
    let fy = sy - y0 as f32;
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let (s00, s10, s01, s11) = (
        sample(x0, y0),
        sample(x0 + 1, y0),
        sample(x0, y0 + 1),
        sample(x0 + 1, y0 + 1),
    );
    let channel = |i: usize| -> u8 {
        let top = lerp(s00[i], s10[i], fx);
        let bottom = lerp(s01[i], s11[i], fx);
        lerp(top, bottom, fy).round().clamp(0.0, 255.0) as u8
    };
    (channel(0), channel(1), channel(2))
}

/// Text into a layer surface: same layout/glyph pipeline as
/// `Painter::draw_typography`, but coverage blends
/// premultiplied SourceOver (the gamma table applies only on
/// the opaque main path; documented divergence).
#[allow(clippy::too_many_arguments)]
fn draw_text_rgba(
    surface: &mut super::super::surface::RgbaSurface,
    origin_x: i64,
    origin_y: i64,
    density: f32,
    fonts: &mut FontManager,
    x: i128,
    y: i128,
    value: &str,
    color: Color,
    family: &crate::typography::FontFamily,
    style: crate::typography::TextStyle,
    wrap: crate::typography::TextWrap,
    align: crate::typography::TextAlign,
    max_width: Option<f32>,
    device_clip: Clip,
    transform: Transform2D,
    rotated_clips: &[(Rect, Transform2D)],
) -> Result<(), FontManagerError> {
    // Transformed sampling (M06.2) shared with the main path:
    // singular transforms paint nothing.
    let phys = if transform.is_identity() {
        None
    } else {
        match (physical_transform(transform, density),) {
            (Some(fwd),) => fwd.inverse().map(|inv| (fwd, inv)),
            _ => return Ok(()),
        }
    };
    let mut config = LayoutConfig::new().density(density).wrap(wrap).align(align);
    if wrap != crate::typography::TextWrap::None
        && let Some(width) = max_width
        && width > 0.0
    {
        config = config.max_width(width);
    }
    let managed = fonts.layout(family, value, &style, &config)?;
    let origin_px_x = scaled_coord(x, density);
    let origin_px_y = scaled_coord(y, density);
    for line in &managed.layout.lines {
        for positioned in &line.glyphs {
            let glyph = fonts.glyph_ref_at(
                positioned.font_id,
                positioned.id,
                managed.layout.font_size,
                positioned.position.offset,
            )?;
            let left = origin_px_x
                + i128::from(positioned.position.x)
                + i128::from(glyph.metrics().bearing_x);
            let top = origin_px_y + i128::from(positioned.position.y)
                - i128::from(glyph.metrics().bearing_y);
            if let Some((fwd_pt, inv_pt)) = phys {
                let (gw, gh) = (glyph.width(), glyph.height());
                let corners = [
                    fwd_pt.map_point(Point::new(left as f32, top as f32)),
                    fwd_pt.map_point(Point::new((left + gw as i128) as f32, top as f32)),
                    fwd_pt.map_point(Point::new(
                        (left + gw as i128) as f32,
                        (top + gh as i128) as f32,
                    )),
                    fwd_pt.map_point(Point::new(left as f32, (top + gh as i128) as f32)),
                ];
                let min_x = corners.iter().map(|pt| pt.x).fold(f32::INFINITY, f32::min);
                let max_x = corners
                    .iter()
                    .map(|pt| pt.x)
                    .fold(f32::NEG_INFINITY, f32::max);
                let min_y = corners.iter().map(|pt| pt.y).fold(f32::INFINITY, f32::min);
                let max_y = corners
                    .iter()
                    .map(|pt| pt.y)
                    .fold(f32::NEG_INFINITY, f32::max);
                if min_x.is_finite()
                    && max_x.is_finite()
                    && min_y.is_finite()
                    && max_y.is_finite()
                    && let Some(area) = device_clip.intersect(
                        min_x.floor() as i128,
                        min_y.floor() as i128,
                        (max_x.ceil() - min_x.floor()).max(0.0) as usize,
                        (max_y.ceil() - min_y.floor()).max(0.0) as usize,
                    )
                {
                    for row in area.top..area.bottom {
                        let local_y = row as i64 - origin_y;
                        if local_y < 0 {
                            continue;
                        }
                        for column in area.left..area.right {
                            let local_x = column as i64 - origin_x;
                            if local_x < 0 {
                                continue;
                            }
                            let layout_pt =
                                inv_pt.map_point(Point::new(column as f32 + 0.5, row as f32 + 0.5));
                            let gx = layout_pt.x - left as f32;
                            let gy = layout_pt.y - top as f32;
                            if gx < 0.0 || gy < 0.0 || gx >= gw as f32 || gy >= gh as f32 {
                                continue;
                            }
                            if !rotated_clips_allow(
                                rotated_clips,
                                column as f32 + 0.5,
                                row as f32 + 0.5,
                                density,
                            ) {
                                continue;
                            }
                            let source = glyph.source_at(gy as usize * gw + gx as usize, color);
                            if source.a > 0 {
                                surface.blend_pixel(
                                    local_x as usize,
                                    local_y as usize,
                                    source,
                                    BlendMode::SourceOver,
                                );
                            }
                        }
                    }
                }
                continue;
            }
            if let Some(area) = device_clip.intersect(left, top, glyph.width(), glyph.height()) {
                for row in area.top..area.bottom {
                    let local_y = row as i128 - origin_y as i128;
                    if local_y < 0 {
                        continue;
                    }
                    let offset = (row as i128 - top) as usize * glyph.width();
                    for column in area.left..area.right {
                        let local_x = column as i128 - origin_x as i128;
                        if local_x < 0 {
                            continue;
                        }
                        if !rotated_clips_allow(
                            rotated_clips,
                            column as f32 + 0.5,
                            row as f32 + 0.5,
                            density,
                        ) {
                            continue;
                        }
                        let source =
                            glyph.source_at(offset + (column as i128 - left) as usize, color);
                        if source.a > 0 {
                            surface.blend_pixel(
                                local_x as usize,
                                local_y as usize,
                                source,
                                BlendMode::SourceOver,
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

impl RenderBackend for CpuBackend {
    fn release_gpu_caches(&mut self) {
        // CPU has no GPU caches; pausing is the lifecycle
        // point to release excess scratch capacity and cached
        // vector masks (KPA-09A).
        self.path_cache.clear();
        self.trim_scratch_caches();
    }

    fn trim_scratch_caches(&mut self) {
        self.blur_scratch.trim();
        self.shadow_scratch.trim();
    }

    fn name(&self) -> &'static str {
        "cpu"
    }

    fn begin_frame(&mut self) {
        self.partial_clip = None;
        self.partial_rects.clear();
        self.clip_stack.clear();
        // Release any surface left open by a malformed list.
        while let Some(mut state) = self.layers.pop() {
            if let Some(surface) = state.surface.take() {
                self.pool.release(surface);
            }
        }
        self.masks.clear();
        self.stats.active_layers_max = 0;
        // Advance the cache's frame counter so entries used in the
        // previous frame become eligible for eviction, while entries
        // used in the current frame are protected from eviction.
        self.path_cache.begin_frame();
        self.stats.layers_completed = 0;
        self.stats.peak_intermediate_bytes = 0;
        self.stats.composite_duration = Duration::ZERO;
        self.stats.backdrop_snapshot_bytes = 0;
        self.stats.image_upscale_warnings = 0;
        self.stats.filter_duration = Duration::ZERO;
        self.stats.pixels_processed = 0;
        self.sync_pool_counters();
        self.note_peak();
    }

    fn retains_frame(&self) -> bool {
        true
    }

    fn supports_partial(&self) -> bool {
        true
    }

    fn execute_partial(
        &mut self,
        commands: &[DrawCommand],
        damage: &[crate::core::Rect],
        _keep: Option<&[u32]>,
        fonts: &mut FontManager,
    ) -> Result<(), FontManagerError> {
        // Per-rectangle repaint (06C.4): for each damage
        // rect, clear it and re-execute the command list
        // clipped to that rect. A single bounding-box clip
        // would double-blend unchanged content between
        // disjoint rects (text AA, translucency).
        let clips: Vec<Clip> = damage
            .iter()
            .map(|r| Clip {
                left: r.x.max(0.0) as usize,
                top: r.y.max(0.0) as usize,
                right: (r.x + r.width).max(0.0) as usize,
                bottom: (r.y + r.height).max(0.0) as usize,
            })
            .filter(|c| c.right > c.left && c.bottom > c.top)
            .collect();
        if clips.is_empty() {
            return self.execute(commands, fonts);
        }
        self.partial_executed = 0;
        self.partial_skipped = 0;
        for clip in &clips {
            self.partial_clip = Some(*clip);
            self.partial_rects = vec![*clip];
            let result = self.execute(commands, fonts);
            self.partial_clip = None;
            self.partial_rects.clear();
            result?;
        }
        Ok(())
    }

    fn partial_counts(&self) -> (usize, usize) {
        (self.partial_executed, self.partial_skipped)
    }

    /// Vertical framebuffer translation by memmove
    /// (KPA-II.4B): row ranges overlap safely via
    /// `copy_within`. Horizontal deltas and whole-frame
    /// displacements are refused (conservative fallback);
    /// pixels in the exposed strip are stale until the
    /// caller's partial replay redraws them.
    fn scroll_blit(&mut self, dx: i64, dy: i64) -> bool {
        if dx != 0 || dy == 0 {
            return false;
        }
        let (w, h) = self.surface.pixel_dimensions();
        let Some(dy_abs) = dy.checked_abs() else {
            return false;
        };
        if dy_abs >= h as i64 {
            return false;
        }
        let d = dy_abs as usize;
        let pixels = self.surface.pixels_mut();
        if pixels.len() != w.saturating_mul(h) {
            return false;
        }
        if dy < 0 {
            // Content moves up: row r takes row r + d.
            pixels.copy_within(d * w..w * h, 0);
        } else {
            // Content moves down: row r takes row r - d.
            pixels.copy_within(0..(h - d) * w, d * w);
        }
        true
    }

    fn execute(
        &mut self,
        commands: &[DrawCommand],
        fonts: &mut FontManager,
    ) -> Result<(), FontManagerError> {
        let started = Instant::now();
        for command in commands {
            // Partial bounds filtering (M06.3): inside a partial
            // replay, a draw command whose conservative device
            // bounds are disjoint from the damage clip cannot
            // affect any repainted pixel, so its raster work
            // (text shaping included) is skipped. Structural
            // commands report no bounds and always run; nothing
            // is skipped inside layers or opacity masks, whose
            // filtered/grouped results can depend on pixels
            // outside the damage region.
            if let Some(area) = self.partial_clip {
                let disjoint = self.layers.is_empty()
                    && self.masks.is_empty()
                    && command_device_bounds(command).is_some_and(|bounds| {
                        bounds.2 <= area.left as i32
                            || bounds.0 >= area.right as i32
                            || bounds.3 <= area.top as i32
                            || bounds.1 >= area.bottom as i32
                    });
                if disjoint {
                    self.partial_skipped += 1;
                    continue;
                }
                self.partial_executed += 1;
            }
            match command {
                DrawCommand::Clear(color) => {
                    if !self.partial_rects.is_empty() && self.layers.is_empty() {
                        // Partial repaint (06C.4): clear only
                        // the damage regions; clean pixels
                        // keep their previous values.
                        let rects = std::mem::take(&mut self.partial_rects);
                        for clip in &rects {
                            Painter::paint_surface(
                                &mut self.surface,
                                *clip,
                                super::super::painter::RoundedRect {
                                    x: clip.left as i128,
                                    y: clip.top as i128,
                                    width: clip.right.saturating_sub(clip.left),
                                    height: clip.bottom.saturating_sub(clip.top),
                                    radius: 0,
                                },
                                (*color, *color),
                            );
                        }
                        self.partial_rects = rects;
                    } else if self.layers.is_empty() {
                        self.surface.fill_all(*color);
                    } else {
                        self.fill_layer_clear(*color);
                    }
                }
                DrawCommand::FillRoundedRect { rect, top, bottom } => {
                    if self.layers.is_empty() {
                        let clip = self.effective_clip().axis;
                        Painter::paint_surface(&mut self.surface, clip, *rect, (*top, *bottom));
                    } else {
                        let effective = self.effective_clip();
                        let density = self.surface.density();
                        let logical = Rect::new(
                            rect.x as f32,
                            rect.y as f32,
                            rect.width as f32,
                            rect.height as f32,
                        );
                        let mut path = Path::new();
                        path.add_rounded_rect(logical, rect.radius as f32);
                        let paint = Paint {
                            brush: Brush::LinearGradient {
                                from: Point::new(rect.x as f32, rect.y as f32),
                                to: Point::new(rect.x as f32, rect.y as f32 + rect.height as f32),
                                top: *top,
                                bottom: *bottom,
                            },
                            ..Paint::default()
                        };
                        if let Some(layer) = self.layers.last_mut()
                            && let Some(surface) = layer.surface.as_mut()
                        {
                            raster::draw_path_rgba(
                                surface,
                                layer.origin_x,
                                layer.origin_y,
                                &path,
                                crate::core::Transform2D::IDENTITY,
                                &paint,
                                &effective,
                                density,
                            );
                        }
                    }
                }
                DrawCommand::DrawShadow { rect, depth } => {
                    if self.layers.is_empty() {
                        let clip = self.effective_clip().axis;
                        Painter::shadow(
                            &mut self.surface,
                            clip,
                            (rect.x, rect.y),
                            (rect.width, rect.height),
                            rect.radius,
                            *depth,
                        );
                    } else {
                        let effective = self.effective_clip();
                        let density = self.surface.density();
                        let expand = *depth as f32;
                        let logical = Rect::new(
                            rect.x as f32 - expand,
                            rect.y as f32 - expand * 0.5,
                            rect.width as f32 + 2.0 * expand,
                            rect.height as f32 + 2.0 * expand,
                        );
                        let mut path = Path::new();
                        path.add_rounded_rect(logical, rect.radius as f32 + expand);
                        let (main_w, main_h) = self.surface.pixel_dimensions();
                        let device_clip =
                            effective.axis.scaled_f32(density).clamped(main_w, main_h);
                        let (mx, my, mw, mh, mut coverage) = raster::rasterize_path_coverage(
                            &path,
                            crate::core::Transform2D::IDENTITY,
                            density,
                            device_clip,
                        );
                        let mut blur_tmp = std::mem::take(self.shadow_scratch.blur_tmp());
                        if let Some(layer) = self.layers.last_mut()
                            && let Some(surface) = layer.surface.as_mut()
                        {
                            let processed = shadow::composite_coverage_shadow_scratch(
                                surface,
                                &mut coverage,
                                mw,
                                mh,
                                mx as i64 - layer.origin_x,
                                my as i64 - layer.origin_y,
                                ColorA::new(0, 15, 11, 200),
                                expand * density * 0.6,
                                &mut blur_tmp,
                            );
                            self.stats.pixels_processed =
                                self.stats.pixels_processed.saturating_add(processed);
                        }
                        *self.shadow_scratch.blur_tmp() = blur_tmp;
                    }
                }
                DrawCommand::DrawImage {
                    image,
                    rect,
                    opacity,
                    transform,
                } => {
                    // Upscale diagnostic: destination physical
                    // size beyond 1.25x the source pixels means
                    // a fixed-size raster is being stretched
                    // (the classic cached-bitmap pixelation).
                    {
                        let density = self.surface.density();
                        let dest = transform.map_rect(crate::core::Rect::new(
                            rect.x as f32,
                            rect.y as f32,
                            rect.width as f32,
                            rect.height as f32,
                        ));
                        let scale = ((dest.width * density) / image.width as f32)
                            .max((dest.height * density) / image.height as f32);
                        if scale > 1.25 {
                            self.stats.image_upscale_warnings =
                                self.stats.image_upscale_warnings.saturating_add(1);
                        }
                    }
                    if self.layers.is_empty() {
                        let effective = self.effective_clip();
                        let clip = effective.axis;
                        Painter::draw_image(
                            &mut self.surface,
                            image.clone(),
                            clip,
                            *rect,
                            *opacity,
                            *transform,
                            &effective.rotated,
                        );
                    } else {
                        let effective = self.effective_clip();
                        let clip = effective.axis;
                        let rotated_clips = effective.rotated.clone();
                        let density = self.surface.density();
                        let device_clip = clip.scaled_f32(density).clamped(
                            self.surface.pixel_dimensions().0,
                            self.surface.pixel_dimensions().1,
                        );
                        if let Some(layer) = self.layers.last_mut()
                            && let Some(surface) = layer.surface.as_mut()
                            && !transform.is_identity()
                        {
                            // Transformed sampling into the layer
                            // (M06.2): device pixels inverse-map
                            // into layout space; cover fit and
                            // bilinear sampling match the axis path.
                            if let Some(fwd) = physical_transform(*transform, density)
                                && let Some(inv) = fwd.inverse()
                            {
                                let left = scaled_coord(rect.x, density) as f32;
                                let top = scaled_coord(rect.y, density) as f32;
                                let width = (rect.width as f64 * f64::from(density)).round() as f32;
                                let height =
                                    (rect.height as f64 * f64::from(density)).round() as f32;
                                let corners = [
                                    fwd.map_point(Point::new(left, top)),
                                    fwd.map_point(Point::new(left + width, top)),
                                    fwd.map_point(Point::new(left + width, top + height)),
                                    fwd.map_point(Point::new(left, top + height)),
                                ];
                                let min_x =
                                    corners.iter().map(|pt| pt.x).fold(f32::INFINITY, f32::min);
                                let max_x = corners
                                    .iter()
                                    .map(|pt| pt.x)
                                    .fold(f32::NEG_INFINITY, f32::max);
                                let min_y =
                                    corners.iter().map(|pt| pt.y).fold(f32::INFINITY, f32::min);
                                let max_y = corners
                                    .iter()
                                    .map(|pt| pt.y)
                                    .fold(f32::NEG_INFINITY, f32::max);
                                if min_x.is_finite()
                                    && max_x.is_finite()
                                    && min_y.is_finite()
                                    && max_y.is_finite()
                                {
                                    let x0 = (min_x.floor() as i64).max(device_clip.left as i64);
                                    let y0 = (min_y.floor() as i64).max(device_clip.top as i64);
                                    let x1 = (max_x.ceil() as i64).min(device_clip.right as i64);
                                    let y1 = (max_y.ceil() as i64).min(device_clip.bottom as i64);
                                    for device_y in y0..y1 {
                                        let local_y = device_y - layer.origin_y;
                                        if local_y < 0 {
                                            continue;
                                        }
                                        for device_x in x0..x1 {
                                            let local_x = device_x - layer.origin_x;
                                            if local_x < 0 {
                                                continue;
                                            }
                                            if !rotated_clips_allow(
                                                &rotated_clips,
                                                device_x as f32 + 0.5,
                                                device_y as f32 + 0.5,
                                                density,
                                            ) {
                                                continue;
                                            }
                                            let layout_pt = inv.map_point(Point::new(
                                                device_x as f32 + 0.5,
                                                device_y as f32 + 0.5,
                                            ));
                                            let lx = layout_pt.x - left;
                                            let ly = layout_pt.y - top;
                                            if lx < 0.0 || ly < 0.0 || lx >= width || ly >= height {
                                                continue;
                                            }
                                            let u = lx / width.max(1.0) * image.width as f32 - 0.5;
                                            let v =
                                                ly / height.max(1.0) * image.height as f32 - 0.5;
                                            let (r, g, b) = sample_bilinear(image, u, v);
                                            let source = Premultiplied::from_color_a(ColorA::new(
                                                r, g, b, *opacity,
                                            ));
                                            surface.blend_pixel(
                                                local_x as usize,
                                                local_y as usize,
                                                source,
                                                BlendMode::SourceOver,
                                            );
                                        }
                                    }
                                }
                            }
                        } else if let Some(layer) = self.layers.last_mut()
                            && let Some(surface) = layer.surface.as_mut()
                        {
                            // Device-physical destination rect.
                            let left = scaled_coord(rect.x, density) as i64;
                            let top = scaled_coord(rect.y, density) as i64;
                            let right =
                                left + (rect.width as f64 * f64::from(density)).round() as i64;
                            let bottom =
                                top + (rect.height as f64 * f64::from(density)).round() as i64;
                            let x0 = left.max(device_clip.left as i64);
                            let y0 = top.max(device_clip.top as i64);
                            let x1 = right.min(device_clip.right as i64);
                            let y1 = bottom.min(device_clip.bottom as i64);
                            for device_y in y0..y1 {
                                let local_y = device_y - layer.origin_y;
                                if local_y < 0 {
                                    continue;
                                }
                                for device_x in x0..x1 {
                                    let local_x = device_x - layer.origin_x;
                                    if local_x < 0 {
                                        continue;
                                    }
                                    if !rotated_clips_allow(
                                        &rotated_clips,
                                        device_x as f32 + 0.5,
                                        device_y as f32 + 0.5,
                                        density,
                                    ) {
                                        continue;
                                    }
                                    let u = (device_x - left) as f32 / (right - left).max(1) as f32
                                        * image.width as f32
                                        - 0.5;
                                    let v = (device_y - top) as f32 / (bottom - top).max(1) as f32
                                        * image.height as f32
                                        - 0.5;
                                    let (r, g, b) = sample_bilinear(image, u, v);
                                    let source =
                                        Premultiplied::from_color_a(ColorA::new(r, g, b, *opacity));
                                    surface.blend_pixel(
                                        local_x as usize,
                                        local_y as usize,
                                        source,
                                        BlendMode::SourceOver,
                                    );
                                }
                            }
                        }
                    }
                }
                // This backend has no 3D: what the view has behind
                // it (its background) stays visible.
                DrawCommand::DrawSpatial { .. } => {
                    static NOTICE: std::sync::Once = std::sync::Once::new();
                    NOTICE.call_once(|| {
                        eprintln!("kairux: 3D views need the Vulkan renderer; only their background is drawn");
                    });
                }
                DrawCommand::DrawText {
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
                } => {
                    if self.layers.is_empty() {
                        let effective = self.effective_clip();
                        let clip = effective.axis;
                        Painter::draw_typography(
                            &mut self.surface,
                            fonts,
                            TypographyPaint {
                                x: *x,
                                y: *y,
                                value,
                                color: *color,
                                family,
                                style,
                                clip,
                                wrap: *wrap,
                                align: *align,
                                max_width: *max_width,
                                transform: *transform,
                                rotated_clips: &effective.rotated,
                            },
                        )?;
                    } else {
                        let density = self.surface.density();
                        let (main_w, main_h) = self.surface.pixel_dimensions();
                        let effective = self.effective_clip();
                        let rotated_clips = effective.rotated.clone();
                        let device_clip =
                            effective.axis.scaled_f32(density).clamped(main_w, main_h);
                        if let Some(layer) = self.layers.last_mut()
                            && let Some(surface) = layer.surface.as_mut()
                        {
                            draw_text_rgba(
                                surface,
                                layer.origin_x,
                                layer.origin_y,
                                density,
                                fonts,
                                *x,
                                *y,
                                value,
                                *color,
                                family,
                                *style,
                                *wrap,
                                *align,
                                *max_width,
                                device_clip,
                                *transform,
                                &rotated_clips,
                            )?;
                        }
                    }
                }
                DrawCommand::DrawPath {
                    path,
                    transform,
                    paint,
                } => {
                    if self.layers.is_empty() {
                        let effective = self.effective_clip();
                        self.path_cache.draw_path(
                            &mut self.surface,
                            path,
                            *transform,
                            paint,
                            &effective,
                        );
                    } else {
                        let effective = self.effective_clip();
                        let density = self.surface.density();
                        if let Some(layer) = self.layers.last_mut()
                            && let Some(surface) = layer.surface.as_mut()
                        {
                            raster::draw_path_rgba(
                                surface,
                                layer.origin_x,
                                layer.origin_y,
                                path,
                                *transform,
                                paint,
                                &effective,
                                density,
                            );
                        }
                    }
                }
                DrawCommand::PushClip(clip) => self.clip_stack.push(ClipRegion::Axis(*clip)),
                DrawCommand::PushTransformedClip { rect, transform } => {
                    // Rotated clips keep their exact rect test
                    // (per-pixel in the rasterizer); a singular
                    // transform clips everything away.
                    match transform.inverse() {
                        Some(inverse) => {
                            let bounds = transform.map_rect(*rect);
                            self.clip_stack.push(ClipRegion::Transformed {
                                rect: *rect,
                                inverse,
                                bounds: Clip {
                                    left: bounds.x.floor().max(0.0) as usize,
                                    top: bounds.y.floor().max(0.0) as usize,
                                    right: bounds.right().ceil().max(0.0) as usize,
                                    bottom: bounds.bottom().ceil().max(0.0) as usize,
                                },
                            });
                        }
                        None => self.clip_stack.push(ClipRegion::Axis(Clip {
                            left: 0,
                            top: 0,
                            right: 0,
                            bottom: 0,
                        })),
                    }
                }
                // Empty stack on a malformed list: ignored
                // (execution must not fail on a stray PopClip).
                DrawCommand::PopClip => {
                    self.clip_stack.pop();
                }
                DrawCommand::BeginLayer { options, bounds } => {
                    self.begin_layer(*options, *bounds);
                }
                DrawCommand::EndLayer => {
                    self.end_top_layer();
                }
                DrawCommand::DrawBackdropBlur {
                    rect,
                    sigma,
                    opacity,
                } => {
                    self.draw_backdrop_blur(*rect, *sigma, *opacity);
                }
                DrawCommand::PushOpacityMask(mask) => {
                    let entry = match mask {
                        OpacityMask::Gradient(paint, transform) => Some(MaskEntry::Gradient(
                            paint.clone(),
                            // Identity shortcut: sampling is
                            // already in local == device space.
                            if *transform == crate::core::Transform2D::IDENTITY {
                                crate::engine::effects::mask::GradientInverse::Identity
                            } else {
                                match transform.inverse() {
                                    Some(inv) => {
                                        crate::engine::effects::mask::GradientInverse::Inverse(inv)
                                    }
                                    None => crate::engine::effects::mask::GradientInverse::Singular,
                                }
                            },
                        )),
                        OpacityMask::Path(path, transform) => {
                            let density = self.surface.density();
                            let (main_w, main_h) = self.surface.pixel_dimensions();
                            let device_clip = self
                                .effective_clip()
                                .axis
                                .scaled_f32(density)
                                .clamped(main_w, main_h);
                            let (mx, my, mw, mh, values) = raster::rasterize_path_coverage(
                                path,
                                *transform,
                                density,
                                device_clip,
                            );
                            let alphas: Vec<u8> = values
                                .iter()
                                .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
                                .collect();
                            Some(MaskEntry::Raster {
                                origin_x: mx as i64,
                                origin_y: my as i64,
                                width: mw,
                                height: mh,
                                alphas,
                            })
                        }
                    };
                    if let Some(entry) = entry {
                        self.masks.push(entry);
                    }
                }
                DrawCommand::PopOpacityMask => {
                    self.masks.pop();
                }
            }
        }
        // Defensive balance: a malformed list that leaves layers
        // open still composites them in order (never panics,
        // never leaks pooled surfaces).
        while !self.layers.is_empty() {
            self.end_top_layer();
        }
        self.last_raster_duration = started.elapsed();
        Ok(())
    }

    fn finish_frame(&mut self) {}

    fn last_raster_duration(&self) -> Duration {
        self.last_raster_duration
    }

    fn layer_stats(&self) -> LayerStats {
        let mut stats = self.stats;
        stats.surfaces_allocated = self.pool.allocated();
        stats.surfaces_reused = self.pool.reused();
        let live: usize = self
            .layers
            .iter()
            .filter_map(|layer| layer.surface.as_ref().map(|s| s.byte_len()))
            .sum();
        stats.intermediate_bytes = live + self.pool.retained_bytes();
        stats
    }

    fn resize_with_density(&mut self, width: usize, height: usize, density: f32) -> io::Result<()> {
        let result = self.surface.resize_with_density(width, height, density);
        if result.is_ok() {
            self.target_generation += 1;
        }
        result
    }

    fn resize_physical_with_density(
        &mut self,
        physical_width: usize,
        physical_height: usize,
        density: f32,
    ) -> io::Result<()> {
        let result =
            self.surface
                .resize_physical_with_density(physical_width, physical_height, density);
        if result.is_ok() {
            self.target_generation += 1;
        }
        result
    }

    fn render_target_generation(&self) -> u64 {
        self.target_generation
    }

    fn dimensions(&self) -> (usize, usize) {
        self.surface.dimensions()
    }

    fn pixel_dimensions(&self) -> (usize, usize) {
        self.surface.pixel_dimensions()
    }

    fn density(&self) -> f32 {
        self.surface.density()
    }

    fn background_color(&self) -> Color {
        self.surface.background()
    }

    fn pixels(&self) -> Option<&[Color]> {
        Some(self.surface.pixels())
    }

    fn write_ppm(&self, output: &mut dyn Write) -> io::Result<()> {
        self.surface.write_ppm(output)
    }

    fn write_terminal(&self, output: &mut dyn Write) -> io::Result<()> {
        self.surface.write_terminal(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Paint, Transform2D};
    use crate::engine::commands::DrawCommand;
    use crate::engine::display_list::DisplayList;
    use crate::engine::painter::RoundedRect;
    use crate::typography::{FontFamily, TextStyle};

    fn backend(width: usize, height: usize) -> CpuBackend {
        CpuBackend::new(Surface::new(width, height, Color(0, 0, 0)).unwrap())
    }

    #[test]
    fn layer_depth_is_capped() {
        // REN-16 (M00.1): nesting beyond MAX_LAYER_DEPTH
        // degrades to empty layers (mirrors GPU planner)
        // instead of allocating unbounded live surfaces.
        // The magenta fill sits at depth 12 and must never
        // reach the framebuffer; the green fill at depth 1
        // must.
        let mut backend = backend(20, 20);
        let mut fonts = FontManager::with_builtin_fonts().unwrap();
        let mut list = DisplayList::new();
        let fill = |list: &mut DisplayList, color: Color| {
            list.push(DrawCommand::FillRoundedRect {
                rect: RoundedRect {
                    x: 0,
                    y: 0,
                    width: 20,
                    height: 20,
                    radius: 0,
                },
                top: color,
                bottom: color,
            });
        };
        for depth in 0..12 {
            list.push(DrawCommand::BeginLayer {
                options: crate::LayerOptions::default(),
                bounds: None,
            });
            if depth == 0 {
                fill(&mut list, Color(30, 200, 30));
            }
            if depth == 11 {
                fill(&mut list, Color(255, 0, 255));
            }
        }
        for _ in 0..12 {
            list.push(DrawCommand::EndLayer);
        }
        backend.execute(list.commands(), &mut fonts).unwrap();
        let center = backend.surface.pixels()[10 * 20 + 10];
        assert_eq!(center, Color(30, 200, 30));
        assert_ne!(center, Color(255, 0, 255));
    }

    #[test]
    fn fill_respects_push_clip_bounds() {
        let mut backend = backend(20, 10);
        let mut fonts = FontManager::with_builtin_fonts().unwrap();
        let mut list = DisplayList::new();
        list.push(DrawCommand::PushClip(Clip {
            left: 2,
            top: 0,
            right: 10,
            bottom: 10,
        }));
        list.push(DrawCommand::FillRoundedRect {
            rect: RoundedRect {
                x: 0,
                y: 0,
                width: 20,
                height: 10,
                radius: 0,
            },
            top: Color(255, 0, 0),
            bottom: Color(255, 0, 0),
        });
        list.push(DrawCommand::PopClip);
        backend.execute(list.commands(), &mut fonts).unwrap();
        assert_eq!(backend.surface.pixels()[5 * 20 + 5], Color(255, 0, 0));
        assert_eq!(backend.surface.pixels()[5 * 20 + 1], Color(0, 0, 0));
        assert_eq!(backend.surface.pixels()[5 * 20 + 15], Color(0, 0, 0));
    }

    #[test]
    fn gradient_and_rounded_corners_execute() {
        let mut backend = backend(20, 10);
        let mut fonts = FontManager::with_builtin_fonts().unwrap();
        let mut list = DisplayList::new();
        list.push(DrawCommand::FillRoundedRect {
            rect: RoundedRect {
                x: 2,
                y: 2,
                width: 16,
                height: 6,
                radius: 3,
            },
            top: Color(200, 0, 0),
            bottom: Color(0, 0, 200),
        });
        backend.execute(list.commands(), &mut fonts).unwrap();
        let pixels = backend.surface.pixels();
        assert_eq!(pixels[2 * 20 + 2], Color(0, 0, 0));
        assert_ne!(pixels[3 * 20 + 10], Color(0, 0, 0));
        assert_ne!(pixels[6 * 20 + 10], Color(0, 0, 0));
    }

    #[test]
    fn text_command_paints_glyph_coverage() {
        let mut backend = backend(120, 40);
        let mut fonts = FontManager::with_builtin_fonts().unwrap();
        let family = FontFamily::default();
        let mut list = DisplayList::new();
        list.push(DrawCommand::DrawText {
            x: 2,
            y: 2,
            value: "Hola".to_string(),
            color: Color(255, 255, 255),
            family: family.clone(),
            style: TextStyle::default(),
            wrap: crate::typography::TextWrap::None,
            align: crate::typography::TextAlign::Start,
            max_width: None,
            transform: Transform2D::IDENTITY,
        });
        backend.execute(list.commands(), &mut fonts).unwrap();
        assert!(
            backend
                .surface
                .pixels()
                .iter()
                .any(|&c| c != Color(0, 0, 0)),
            "text must paint coverage over the background"
        );
    }

    #[test]
    fn transformed_clip_rejects_pixels_outside_the_rotated_rect() {
        let mut backend = backend(40, 30);
        let mut fonts = FontManager::with_builtin_fonts().unwrap();
        let transform = Transform2D::from_translation(20.0, 15.0)
            .concat(Transform2D::from_rotation(core::f32::consts::FRAC_PI_4));
        let mut path = crate::core::Path::new();
        path.add_rect(crate::core::Rect::new(-30.0, -30.0, 60.0, 60.0));
        let mut list = DisplayList::new();
        list.push(DrawCommand::Clear(Color(0, 0, 0)));
        list.push(DrawCommand::PushTransformedClip {
            rect: crate::core::Rect::new(-10.0, -10.0, 20.0, 20.0),
            transform,
        });
        list.push(DrawCommand::DrawPath {
            path,
            transform: Transform2D::IDENTITY,
            paint: Paint::solid(Color(255, 0, 0)),
        });
        list.push(DrawCommand::PopClip);
        backend.execute(list.commands(), &mut fonts).unwrap();
        let pixels = backend.surface.pixels();
        assert_eq!(pixels[15 * 40 + 20], Color(255, 0, 0));
        assert_eq!(pixels[4 * 40 + 9], Color(0, 0, 0));
        assert_eq!(pixels[15 * 40 + 36], Color(0, 0, 0));
    }

    #[test]
    fn empty_list_and_unbalanced_pop_are_noops() {
        let mut backend = backend(10, 10);
        let mut fonts = FontManager::with_builtin_fonts().unwrap();
        backend.execute(&[], &mut fonts).unwrap();
        backend
            .execute(&[DrawCommand::PopClip], &mut fonts)
            .unwrap();
        assert!(
            backend
                .surface
                .pixels()
                .iter()
                .all(|&c| c == Color(0, 0, 0))
        );
        assert_eq!(
            backend.last_raster_duration(),
            backend.last_raster_duration()
        );
    }

    fn rect_path(x: f32, y: f32, w: f32, h: f32) -> Path {
        let mut path = Path::new();
        path.add_rect(Rect::new(x, y, w, h));
        path
    }

    #[test]
    fn group_opacity_blends_once_not_per_command() {
        // Two overlapping circles at opacity 128 inside a layer
        // with group opacity 128: the overlap must equal a
        // single 128 blend over black (128), not the double
        // blend (~192) that per-command opacity would give.
        let mut backend = backend(40, 30);
        let mut fonts = FontManager::with_builtin_fonts().unwrap();
        let mut list = DisplayList::new();
        list.push(DrawCommand::Clear(Color(0, 0, 0)));
        list.push(DrawCommand::BeginLayer {
            options: LayerOptions::default().with_opacity(128),
            bounds: Some(Rect::new(0.0, 0.0, 40.0, 30.0)),
        });
        list.push(DrawCommand::DrawPath {
            path: {
                let mut p = Path::new();
                p.add_circle(Point::new(15.0, 15.0), 10.0);
                p
            },
            transform: Transform2D::IDENTITY,
            paint: Paint::solid(Color(255, 255, 255)),
        });
        list.push(DrawCommand::DrawPath {
            path: {
                let mut p = Path::new();
                p.add_circle(Point::new(25.0, 15.0), 10.0);
                p
            },
            transform: Transform2D::IDENTITY,
            paint: Paint::solid(Color(255, 255, 255)),
        });
        list.push(DrawCommand::EndLayer);
        backend.execute(list.commands(), &mut fonts).unwrap();
        let pixels = backend.surface.pixels();
        assert_eq!(
            pixels[15 * 40 + 20],
            Color(128, 128, 128),
            "overlap blends once"
        );
        assert_eq!(pixels[15 * 40 + 8], Color(128, 128, 128), "single coverage");
    }

    #[test]
    fn nested_layers_and_empty_layer_are_safe() {
        let mut backend = backend(30, 20);
        let mut fonts = FontManager::with_builtin_fonts().unwrap();
        let mut list = DisplayList::new();
        list.push(DrawCommand::Clear(Color(0, 0, 0)));
        // Empty layer: no draws inside.
        list.push(DrawCommand::BeginLayer {
            options: LayerOptions::default(),
            bounds: Some(Rect::new(0.0, 0.0, 5.0, 5.0)),
        });
        list.push(DrawCommand::EndLayer);
        // Nested layers with a small inner bounds.
        list.push(DrawCommand::BeginLayer {
            options: LayerOptions::default().with_opacity(255),
            bounds: Some(Rect::new(5.0, 5.0, 20.0, 10.0)),
        });
        list.push(DrawCommand::BeginLayer {
            options: LayerOptions::default().with_opacity(128),
            bounds: Some(Rect::new(10.0, 7.0, 8.0, 6.0)),
        });
        list.push(DrawCommand::DrawPath {
            path: rect_path(10.0, 7.0, 8.0, 6.0),
            transform: Transform2D::IDENTITY,
            paint: Paint::solid(Color(255, 0, 0)),
        });
        list.push(DrawCommand::EndLayer);
        list.push(DrawCommand::EndLayer);
        // Stray EndLayer: ignored.
        list.push(DrawCommand::EndLayer);
        backend.execute(list.commands(), &mut fonts).unwrap();
        let pixels = backend.surface.pixels();
        assert_eq!(pixels[10 * 30 + 14], Color(128, 0, 0));
        assert_eq!(pixels[10 * 30 + 2], Color(0, 0, 0));
        let stats = backend.layer_stats();
        assert_eq!(stats.active_layers_max, 2);
        assert_eq!(stats.layers_completed, 3);
        assert!(
            stats.surfaces_reused >= 1,
            "second frame surfaces come from the pool"
        );
    }

    #[test]
    fn layer_blur_and_shadow_filters_run() {
        let mut backend = backend(40, 30);
        let mut fonts = FontManager::with_builtin_fonts().unwrap();
        let mut list = DisplayList::new();
        list.push(DrawCommand::Clear(Color(0, 0, 0)));
        list.push(DrawCommand::BeginLayer {
            options: LayerOptions::default().with_filter(ImageFilter::GaussianBlur { sigma: 2.0 }),
            bounds: Some(Rect::new(5.0, 5.0, 20.0, 20.0)),
        });
        list.push(DrawCommand::DrawPath {
            path: rect_path(10.0, 10.0, 10.0, 10.0),
            transform: Transform2D::IDENTITY,
            paint: Paint::solid(Color(255, 255, 255)),
        });
        list.push(DrawCommand::EndLayer);
        list.push(DrawCommand::BeginLayer {
            options: LayerOptions::default().with_filter(ImageFilter::DropShadow {
                color: ColorA::new(255, 0, 0, 255),
                offset: crate::core::Vector::new(4.0, 3.0),
                blur_sigma: 1.0,
                spread: 0.0,
            }),
            bounds: Some(Rect::new(22.0, 5.0, 16.0, 20.0)),
        });
        list.push(DrawCommand::DrawPath {
            path: rect_path(24.0, 10.0, 8.0, 8.0),
            transform: Transform2D::IDENTITY,
            paint: Paint::solid(Color(255, 255, 255)),
        });
        list.push(DrawCommand::EndLayer);
        backend.execute(list.commands(), &mut fonts).unwrap();
        let pixels = backend.surface.pixels();
        // Blurred block: center still bright, corner softened.
        assert!(pixels[15 * 40 + 15].0 > 200, "{:?}", pixels[15 * 40 + 15]);
        assert!(
            pixels[9 * 40 + 9].0 < 200,
            "blur softens edges: {:?}",
            pixels[9 * 40 + 9]
        );
        // Red shadow peeks right/below the white block.
        let shadowed = pixels[14 * 40 + 34];
        assert!(
            shadowed.0 > shadowed.2 && shadowed.0 > 40,
            "shadow pixel {shadowed:?}"
        );
        assert!(backend.layer_stats().filter_duration > Duration::ZERO);
    }

    #[test]
    fn backdrop_blur_softens_only_its_region() {
        let mut backend = backend(40, 20);
        let mut fonts = FontManager::with_builtin_fonts().unwrap();
        let mut list = DisplayList::new();
        list.push(DrawCommand::Clear(Color(0, 0, 0)));
        // Hard edge at x=20: white left, black right.
        list.push(DrawCommand::DrawPath {
            path: rect_path(0.0, 0.0, 20.0, 20.0),
            transform: Transform2D::IDENTITY,
            paint: Paint::solid(Color(255, 255, 255)),
        });
        // Region (10..30, 5..15) with sigma 2 (margin 6):
        // expanded x 4..36, y 0..20 — the edge softens inside.
        list.push(DrawCommand::DrawBackdropBlur {
            rect: Rect::new(10.0, 5.0, 20.0, 10.0),
            sigma: 2.0,
            opacity: 255,
        });
        backend.execute(list.commands(), &mut fonts).unwrap();
        let pixels = backend.surface.pixels();
        let inside = pixels[10 * 40 + 20].0;
        assert!(
            inside > 40 && inside < 215,
            "edge softened inside region: {inside}"
        );
        // Outside the expanded region the edge stays hard.
        assert_eq!(pixels[10 * 40 + 2], Color(255, 255, 255));
        assert_eq!(pixels[10 * 40 + 38], Color(0, 0, 0));
    }

    #[test]
    fn gradient_and_path_masks_apply_at_layer_end() {
        let mut backend = backend(40, 20);
        let mut fonts = FontManager::with_builtin_fonts().unwrap();
        let mut list = DisplayList::new();
        list.push(DrawCommand::Clear(Color(0, 0, 0)));
        // Gradient mask: opaque left -> transparent right.
        list.push(DrawCommand::PushOpacityMask(OpacityMask::linear_gradient(
            Point::new(0.0, 0.0),
            Point::new(40.0, 0.0),
            vec![
                crate::core::GradientStop::new(0.0, Color(255, 255, 255)),
                crate::core::GradientStop::with_alpha(1.0, Color(255, 255, 255), 0),
            ],
        )));
        list.push(DrawCommand::BeginLayer {
            options: LayerOptions::default(),
            bounds: Some(Rect::new(0.0, 0.0, 40.0, 20.0)),
        });
        list.push(DrawCommand::DrawPath {
            path: rect_path(0.0, 0.0, 40.0, 20.0),
            transform: Transform2D::IDENTITY,
            paint: Paint::solid(Color(255, 255, 255)),
        });
        list.push(DrawCommand::EndLayer);
        list.push(DrawCommand::PopOpacityMask);
        // Path mask: only the circle area survives.
        list.push(DrawCommand::PushOpacityMask(OpacityMask::path(
            {
                let mut p = Path::new();
                p.add_circle(Point::new(30.0, 10.0), 5.0);
                p
            },
            Transform2D::IDENTITY,
        )));
        list.push(DrawCommand::BeginLayer {
            options: LayerOptions::default(),
            bounds: Some(Rect::new(20.0, 0.0, 20.0, 20.0)),
        });
        list.push(DrawCommand::DrawPath {
            path: rect_path(20.0, 0.0, 20.0, 20.0),
            transform: Transform2D::IDENTITY,
            paint: Paint::solid(Color(255, 0, 0)),
        });
        list.push(DrawCommand::EndLayer);
        list.push(DrawCommand::PopOpacityMask);
        backend.execute(list.commands(), &mut fonts).unwrap();
        let pixels = backend.surface.pixels();
        assert!(
            pixels[10 * 40 + 2].0 > 200,
            "mask opaque at left: {:?}",
            pixels[10 * 40 + 2]
        );
        assert!(
            pixels[10 * 40 + 38].0 < 30,
            "gradient mask fades right: {:?}",
            pixels[10 * 40 + 38]
        );
        assert_eq!(pixels[10 * 40 + 30], Color(255, 0, 0));
        // (30,2) is outside the path mask: the red layer adds
        // nothing there, leaving the gradient layer's gray.
        let outside = pixels[2 * 40 + 30];
        assert_eq!(
            outside.0, outside.1,
            "no red outside path mask: {outside:?}"
        );
        assert!(outside.0 < 90, "gradient value at x=30: {outside:?}");
    }
}
