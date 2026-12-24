//! Bounded GPU coverage-mask cache for vector paths.
//!
//! Vector paths are rasterized on the CPU with the exact
//! shared rasterizer (flattening, stroke outlines, union
//! scanline coverage — one blend per pixel, fill rules and
//! caps/joins identical to the CPU backend), then uploaded
//! once as `R8_UNORM` masks and composited on the GPU with
//! per-fragment brush evaluation. Identity is the path
//! verbs plus transform, density, and the rasterization-
//! relevant paint style (fill rule or stroke parameters);
//! brush/blend/opacity are evaluated per draw and excluded
//! from the key. The clip component is normalized to the
//! path's transformed bounds so a larger viewport does not
//! invalidate masks that are not actually clipped.
//!
//! Capacity is explicit — at most `MAX_MASKS` entries and
//! `MAX_MASK_BYTES` — with LRU eviction into a retirement
//! list destroyed three frames later (past the
//! frames-in-flight window), mirroring the texture cache.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use crate::core::{Paint, PathVerb, Transform2D};

use super::vulkan::ffi::*;
use super::vulkan::memory::GpuImage;

pub(crate) const MAX_MASKS: usize = 1024;
#[cfg(test)]
pub(crate) const MAX_MASK_BYTES: usize = 256 * 1024 * 1024;

/// Mask identity (see module docs). Callers must not insert
/// keys with non-finite verb points (rasterization is
/// skipped for those), which keeps the manual `Eq` sound.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MaskKey {
    pub(crate) verbs: Vec<PathVerb>,
    pub(crate) transform: [u32; 6],
    pub(crate) density: u32,
    /// (kind, fill-rule-or-cap, join, stroke-width bits,
    /// miter-limit bits); width/miter are 0 for fills.
    pub(crate) style: (u8, u8, u8, u32, u32),
    /// Effective physical raster clip (left, top, right, bottom)
    /// intersected with the path's transformed bounds. Coverage
    /// bounds depend on it, but viewport growth beyond the path
    /// leaves it unchanged.
    pub(crate) clip: (u32, u32, u32, u32),
}

impl Eq for MaskKey {}

impl Hash for MaskKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.transform.hash(state);
        self.density.hash(state);
        self.style.hash(state);
        self.clip.hash(state);
        self.verbs.len().hash(state);
        for verb in &self.verbs {
            match verb {
                PathVerb::MoveTo(p) | PathVerb::LineTo(p) => {
                    (if matches!(verb, PathVerb::MoveTo(_)) {
                        0u8
                    } else {
                        1u8
                    })
                    .hash(state);
                    p.x.to_bits().hash(state);
                    p.y.to_bits().hash(state);
                }
                PathVerb::QuadTo { control, end } => {
                    2u8.hash(state);
                    control.x.to_bits().hash(state);
                    control.y.to_bits().hash(state);
                    end.x.to_bits().hash(state);
                    end.y.to_bits().hash(state);
                }
                PathVerb::CubicTo {
                    control1,
                    control2,
                    end,
                } => {
                    3u8.hash(state);
                    control1.x.to_bits().hash(state);
                    control1.y.to_bits().hash(state);
                    control2.x.to_bits().hash(state);
                    control2.y.to_bits().hash(state);
                    end.x.to_bits().hash(state);
                    end.y.to_bits().hash(state);
                }
                PathVerb::Close => 4u8.hash(state),
            }
        }
    }
}

/// Shrinks a physical clip to the path's conservative
/// transformed bounds (plus stroke/AA padding). Two clips
/// that both fully contain the path normalize identically,
/// so resizing the viewport or a larger ancestor clip no
/// longer evicts an otherwise reusable mask.
fn normalized_clip(
    path: &crate::core::Path,
    transform: Transform2D,
    paint: &Paint,
    density: f32,
    clip: (u32, u32, u32, u32),
) -> (u32, u32, u32, u32) {
    let bounds = path.bounds();
    if bounds.width <= 0.0 && bounds.height <= 0.0 {
        return clip;
    }
    let total = Transform2D::from_scale(density, density).concat(transform);
    let corners = [
        crate::core::Point::new(bounds.x, bounds.y),
        crate::core::Point::new(bounds.right(), bounds.y),
        crate::core::Point::new(bounds.x, bounds.bottom()),
        crate::core::Point::new(bounds.right(), bounds.bottom()),
    ];
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for corner in corners {
        let mapped = total.map_point(corner);
        if !mapped.is_finite() {
            return clip;
        }
        min_x = min_x.min(f64::from(mapped.x));
        min_y = min_y.min(f64::from(mapped.y));
        max_x = max_x.max(f64::from(mapped.x));
        max_y = max_y.max(f64::from(mapped.y));
    }
    let mut pad = 2.0f64;
    if paint.style == crate::core::PaintStyle::Stroke && paint.is_finite() {
        let scale = f64::from(
            transform.a.abs() + transform.b.abs() + transform.c.abs() + transform.d.abs(),
        )
        .max(1.0);
        let reach = f64::from(paint.stroke_width.abs())
            * f64::from(density.abs())
            * scale
            * f64::from(paint.miter_limit.abs().max(1.0))
            + 2.0;
        pad = pad.max(reach);
    }
    let max_axis = u32::MAX as f64;
    let clamp_u32 = |value: f64| -> u32 {
        if !value.is_finite() || value <= 0.0 {
            0
        } else if value >= max_axis {
            u32::MAX
        } else {
            value as u32
        }
    };
    let relevant_left = clamp_u32((min_x - pad).floor());
    let relevant_top = clamp_u32((min_y - pad).floor());
    let relevant_right = clamp_u32((max_x + pad).ceil());
    let relevant_bottom = clamp_u32((max_y + pad).ceil());
    let left = clip.0.max(relevant_left);
    let top = clip.1.max(relevant_top);
    let right = clip.2.min(relevant_right);
    let bottom = clip.3.min(relevant_bottom);
    if right <= left || bottom <= top {
        clip
    } else {
        (left, top, right, bottom)
    }
}

/// Builds the cache key for one path draw.
pub(crate) fn mask_key(
    path: &crate::core::Path,
    transform: Transform2D,
    paint: &Paint,
    density: f32,
    clip: (u32, u32, u32, u32),
) -> MaskKey {
    use crate::core::{FillRule, PaintStyle, StrokeCap, StrokeJoin};
    let style: (u8, u8, u8, u32, u32) = match paint.style {
        PaintStyle::Fill => {
            let rule = match paint.fill_rule {
                FillRule::NonZero => 0,
                FillRule::EvenOdd => 1,
            };
            (0, rule, 0, 0, 0)
        }
        PaintStyle::Stroke => {
            let cap = match paint.cap {
                StrokeCap::Butt => 0,
                StrokeCap::Round => 1,
                StrokeCap::Square => 2,
            };
            let join = match paint.join {
                StrokeJoin::Miter => 0,
                StrokeJoin::Round => 1,
                StrokeJoin::Bevel => 2,
            };
            (
                1,
                cap,
                join,
                paint.stroke_width.to_bits(),
                paint.miter_limit.to_bits(),
            )
        }
    };
    MaskKey {
        verbs: path.verbs().to_vec(),
        transform: [
            transform.a.to_bits(),
            transform.b.to_bits(),
            transform.c.to_bits(),
            transform.d.to_bits(),
            transform.e.to_bits(),
            transform.f.to_bits(),
        ],
        density: density.to_bits(),
        style,
        clip: normalized_clip(path, transform, paint, density, clip),
    }
}

pub(crate) struct MaskTexture {
    pub(crate) image: GpuImage,
    pub(crate) set: VkDescriptorSet,
    /// Same mask bound through the stencil-test vector
    /// pipeline's layout (transformed-clip draws).
    pub(crate) set_stencil: VkDescriptorSet,
    pub(crate) bytes: usize,
    pub(crate) last_used: u64,
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

pub(crate) struct PathMaskCache {
    entries: HashMap<MaskKey, MaskTexture>,
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
    retired: Vec<(u64, MaskTexture)>,
    hits: u64,
    misses: u64,
}

impl PathMaskCache {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::with_limits(MAX_MASKS, MAX_MASK_BYTES)
    }

    /// Cache with explicit caps (Phase 05E.0 budget).
    pub(crate) fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            max_entries,
            max_bytes,
            retired: Vec::new(),
            hits: 0,
            misses: 0,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    pub(crate) fn hits(&self) -> u64 {
        self.hits
    }

    pub(crate) fn misses(&self) -> u64 {
        self.misses
    }

    /// Looks up a mask, refreshing LRU and counting a hit;
    /// a miss is counted on return None.
    pub(crate) fn get_mut(&mut self, key: &MaskKey, frame: u64) -> Option<&mut MaskTexture> {
        match self.entries.get_mut(key) {
            Some(mask) => {
                mask.last_used = frame;
                self.hits += 1;
                Some(mask)
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn peek(&self, key: &MaskKey) -> bool {
        self.entries.contains_key(key)
    }

    /// Live descriptor sets (plain + stencil, entries +
    /// retired) for diagnostics utilization.
    pub(crate) fn set_count(&self) -> usize {
        let count_one =
            |m: &MaskTexture| usize::from(!m.set.is_null()) + usize::from(!m.set_stencil.is_null());
        self.entries.values().map(count_one).sum::<usize>()
            + self
                .retired
                .iter()
                .map(|(_, m)| count_one(m))
                .sum::<usize>()
    }

    pub(crate) fn insert(&mut self, key: MaskKey, mask: MaskTexture) {
        self.bytes += mask.bytes;
        self.entries.insert(key, mask);
    }

    /// Retires least-recently-used entries (never `keep`)
    /// until inserting `incoming_bytes` respects both caps.
    /// Retired masks become destroyable at `frame + 3`.
    pub(crate) fn retire_to_fit(&mut self, incoming_bytes: usize, keep: &MaskKey, frame: u64) {
        loop {
            let over_count = self.entries.len() >= self.max_entries;
            let over_bytes = self.bytes + incoming_bytes > self.max_bytes;
            if !over_count && !over_bytes {
                break;
            }
            let victim = self
                .entries
                .iter()
                .filter(|(key, _)| *key != keep)
                .min_by_key(|(_, mask)| mask.last_used)
                .map(|(key, _)| key.clone());
            let Some(victim) = victim else { break };
            let mask = self.entries.remove(&victim).expect("victim present");
            self.bytes -= mask.bytes;
            self.retired.push((frame + 3, mask));
        }
    }

    /// Drains every entry and retirement, returning all
    /// descriptor sets (caller frees them; images drop).
    /// Used when the vector pipeline layout is replaced.
    pub(crate) fn drain_sets(&mut self) -> Vec<VkDescriptorSet> {
        let mut sets: Vec<VkDescriptorSet> = Vec::new();
        for (_, mask) in self.entries.drain() {
            sets.push(mask.set);
            sets.push(mask.set_stencil);
        }
        for (_, mask) in self.retired.drain(..) {
            sets.push(mask.set);
            sets.push(mask.set_stencil);
        }
        self.bytes = 0;
        sets
    }

    /// Takes every retired mask regardless of frame
    /// (caller idles the device first, then frees sets).
    pub(crate) fn take_all_retired(&mut self) -> Vec<MaskTexture> {
        std::mem::take(&mut self.retired)
            .into_iter()
            .map(|(_, mask)| mask)
            .collect()
    }

    /// Takes masks whose deferred-destruction frame has
    /// arrived (caller frees their descriptor sets, then drops).
    pub(crate) fn take_ready(&mut self, frame: u64) -> Vec<MaskTexture> {
        let mut ready = Vec::new();
        let mut still = Vec::new();
        for (ready_at, mask) in self.retired.drain(..) {
            if frame >= ready_at {
                ready.push(mask);
            } else {
                still.push((ready_at, mask));
            }
        }
        self.retired = still;
        ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Paint, Path, Point};

    fn fake_mask(bytes: usize, last_used: u64) -> MaskTexture {
        MaskTexture {
            image: GpuImage::null_for_test(),
            set: VK_NULL_HANDLE,
            set_stencil: VK_NULL_HANDLE,
            bytes,
            last_used,
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        }
    }

    #[test]
    fn keys_distinguish_style_and_geometry() {
        let mut path = Path::new();
        path.move_to(Point::new(1.0, 2.0));
        path.line_to(Point::new(3.0, 4.0));
        let fill = Paint::default();
        let stroke = Paint::stroke(crate::core::Color(255, 0, 0), 2.0);
        let k_fill = mask_key(&path, Transform2D::IDENTITY, &fill, 1.0, (0, 0, 100, 80));
        let k_fill2 = mask_key(&path, Transform2D::IDENTITY, &fill, 1.0, (0, 0, 100, 80));
        let k_stroke = mask_key(&path, Transform2D::IDENTITY, &stroke, 1.0, (0, 0, 100, 80));
        let k_density = mask_key(&path, Transform2D::IDENTITY, &fill, 2.0, (0, 0, 100, 80));
        assert_eq!(k_fill, k_fill2);
        assert_ne!(k_fill, k_stroke);
        assert_ne!(k_fill, k_density);
        // Hash consistency for equal keys.
        use std::collections::hash_map::DefaultHasher;
        let mut h1 = DefaultHasher::new();
        let mut h2 = DefaultHasher::new();
        k_fill.hash(&mut h1);
        k_fill2.hash(&mut h2);
        assert_eq!(h1.finish(), h2.finish());
    }

    #[test]
    fn clip_normalization_ignores_viewport_growth_but_not_cropping() {
        let mut path = Path::new();
        path.move_to(Point::new(1.0, 2.0));
        path.line_to(Point::new(3.0, 4.0));
        let fill = Paint::default();
        let wide = mask_key(&path, Transform2D::IDENTITY, &fill, 1.0, (0, 0, 100, 80));
        let wider = mask_key(&path, Transform2D::IDENTITY, &fill, 1.0, (0, 0, 400, 300));
        let cropped = mask_key(&path, Transform2D::IDENTITY, &fill, 1.0, (0, 0, 2, 80));
        assert_eq!(wide, wider);
        assert_ne!(wide, cropped);
    }

    #[test]
    fn lru_retires_least_recently_used_first() {
        let mut cache = PathMaskCache::new();
        let make_key = |tag: u32| MaskKey {
            verbs: vec![PathVerb::MoveTo(Point::new(tag as f32, 0.0))],
            transform: [0; 6],
            density: 0,
            style: (0, 0, 0, 0, 0),
            clip: (0, 0, 0, 0),
        };
        cache.insert(make_key(1), fake_mask(100, 1));
        cache.insert(make_key(2), fake_mask(100, 5));
        cache.insert(make_key(3), fake_mask(100, 3));
        cache.retire_to_fit(MAX_MASK_BYTES, &make_key(2), 10);
        // Everything but the kept key was retired.
        assert_eq!(cache.len(), 1);
        assert!(cache.peek(&make_key(2)));
        assert_eq!(cache.take_ready(12).len(), 0);
        assert_eq!(cache.take_ready(13).len(), 2);
    }
}
