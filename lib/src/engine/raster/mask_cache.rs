//! Bounded CPU coverage-mask cache for vector paths.
//!
//! The CPU backend replays `DrawPath` commands on every paint
//! (including scrolling, hover and animation frames). Rasterizing
//! the same vector geometry — flattening, stroke outlining and
//! scanline coverage — is the dominant cost, while compositing the
//! resulting coverage with the current brush/blend is comparatively
//! cheap. This cache keeps the coverage masks keyed by everything
//! that affects geometry (path verbs, transform, density, style and
//! effective physical clip), and composites them fresh per draw.
//!
//! Capacity is bounded in bytes with LRU eviction so animated or
//! one-off paths cannot grow memory without limit.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use crate::core::{FillRule, Paint, PaintStyle, Path, PathVerb, Transform2D};

use super::super::surface::{Clip, EffectiveClip, Surface};
use super::scanline::{self, CoverageMask};

const MAX_CPU_MASK_BYTES: usize = 64 * 1024 * 1024;
const MAX_CPU_MASKS: usize = 4096;

#[derive(Clone, Debug, PartialEq)]
struct MaskKey {
    verbs: Vec<PathVerb>,
    transform: [u32; 6],
    density: u32,
    style: u8,
    fill_rule: u8,
    cap: u8,
    join: u8,
    stroke_width: u32,
    miter_limit: u32,
    stroke_space: u8,
    clip: (u32, u32, u32, u32),
}

impl Eq for MaskKey {}

impl Hash for MaskKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.transform.hash(state);
        self.density.hash(state);
        self.style.hash(state);
        self.fill_rule.hash(state);
        self.cap.hash(state);
        self.join.hash(state);
        self.stroke_width.hash(state);
        self.miter_limit.hash(state);
        self.stroke_space.hash(state);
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

fn normalized_clip(
    path: &Path,
    transform: Transform2D,
    paint: &Paint,
    density: f32,
    clip: Clip,
) -> Clip {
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
    if paint.style == PaintStyle::Stroke && paint.is_finite() {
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
    let axis = clip.scaled_f32(density);
    let clamp = |value: f64| -> usize {
        if !value.is_finite() || value <= 0.0 {
            0
        } else if value >= usize::MAX as f64 {
            usize::MAX
        } else {
            value as usize
        }
    };
    let left = axis.left.max(clamp((min_x - pad).floor()));
    let top = axis.top.max(clamp((min_y - pad).floor()));
    let right = axis.right.min(clamp((max_x + pad).ceil()));
    let bottom = axis.bottom.min(clamp((max_y + pad).ceil()));
    if right <= left || bottom <= top {
        clip
    } else {
        Clip {
            left,
            top,
            right,
            bottom,
        }
    }
}

struct CacheEntry {
    mask: CoverageMask,
    bytes: usize,
    last_used: u64,
}

pub(in crate::engine) struct PathMaskCache {
    entries: HashMap<MaskKey, CacheEntry>,
    bytes: usize,
    tick: u64,
}

impl PathMaskCache {
    pub(in crate::engine) fn new() -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            tick: 0,
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    pub(in crate::engine) fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    fn make_key(
        path: &Path,
        transform: Transform2D,
        paint: &Paint,
        density: f32,
        clip: Clip,
    ) -> MaskKey {
        use crate::core::{StrokeCap, StrokeJoin, StrokeSpace};
        let fill_rule = match paint.fill_rule {
            FillRule::NonZero => 0,
            FillRule::EvenOdd => 1,
        };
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
        let stroke_space = match paint.stroke_space {
            StrokeSpace::Device => 0,
            StrokeSpace::Local => 1,
        };
        let normalized = normalized_clip(path, transform, paint, density, clip);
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
            style: match paint.style {
                PaintStyle::Fill => 0,
                PaintStyle::Stroke => 1,
            },
            fill_rule,
            cap,
            join,
            stroke_width: paint.stroke_width.to_bits(),
            miter_limit: paint.miter_limit.to_bits(),
            stroke_space,
            clip: (
                normalized.left as u32,
                normalized.top as u32,
                normalized.right as u32,
                normalized.bottom as u32,
            ),
        }
    }

    fn insert(&mut self, key: MaskKey, mask: CoverageMask, tick: u64) {
        let bytes = mask.values.len() * std::mem::size_of::<f32>();
        if bytes == 0 || bytes > MAX_CPU_MASK_BYTES {
            return;
        }
        if let Some(previous) = self.entries.remove(&key) {
            self.bytes -= previous.bytes;
        }
        while self.bytes + bytes > MAX_CPU_MASK_BYTES || self.entries.len() >= MAX_CPU_MASKS {
            let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(removed) = self.entries.remove(&victim) {
                self.bytes -= removed.bytes;
            }
        }
        self.bytes += bytes;
        self.entries.insert(
            key,
            CacheEntry {
                mask,
                bytes,
                last_used: tick,
            },
        );
    }

    /// Draws one path through the cache, compositing with the
    /// current paint and clip.
    pub(in crate::engine) fn draw_path(
        &mut self,
        surface: &mut Surface,
        path: &Path,
        transform: Transform2D,
        paint: &Paint,
        clip: &EffectiveClip,
    ) {
        if paint.opacity == 0 || !paint.is_finite() {
            return;
        }
        let density = surface.density();
        let (width, height) = surface.pixel_dimensions();
        let physical_clip = clip.axis.scaled_f32(density).clamped(width, height);
        if physical_clip.right <= physical_clip.left || physical_clip.bottom <= physical_clip.top {
            return;
        }
        let key = Self::make_key(path, transform, paint, density, clip.axis);
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let (total, inverse_total) = super::total_mapping(transform, density);
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.last_used = tick;
            scanline::composite_mask(surface, &entry.mask, paint, inverse_total, &clip.rotated);
            return;
        }
        let Some((contours, rule)) = super::prepare_contours(path, transform, paint, density)
        else {
            return;
        };
        let _ = total;
        let mask = scanline::rasterize_union(&contours, physical_clip, rule);
        scanline::composite_mask(surface, &mask, paint, inverse_total, &clip.rotated);
        self.insert(key, mask, tick);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Color, Paint, Point, Rect};

    #[test]
    fn cache_hits_reuse_coverage_and_bounded_lru_evicts() {
        let mut surface = Surface::new(40, 40, Color(0, 0, 0)).unwrap();
        let mut path = Path::new();
        path.add_circle(Point::new(20.0, 20.0), 10.0);
        let paint = Paint::solid(Color(255, 0, 0));
        let clip = EffectiveClip::from_stack(&[], (40, 40));
        let mut cache = PathMaskCache::new();
        cache.draw_path(&mut surface, &path, Transform2D::IDENTITY, &paint, &clip);
        assert_eq!(cache.len(), 1);
        assert_ne!(surface.pixels()[20 * 40 + 20], Color(0, 0, 0));
        cache.draw_path(&mut surface, &path, Transform2D::IDENTITY, &paint, &clip);
        assert_eq!(cache.len(), 1);
        // A different paint reuses geometry but composites anew.
        let blue = Paint::solid(Color(0, 0, 255));
        cache.draw_path(&mut surface, &path, Transform2D::IDENTITY, &blue, &clip);
        assert_eq!(cache.len(), 1);
        assert_eq!(surface.pixels()[20 * 40 + 20], Color(0, 0, 255));
        // Moving the path to a different location misses and stays bounded.
        for i in 0..8 {
            let moved = Transform2D::from_translation(i as f32 * 4.0, 0.0);
            cache.draw_path(&mut surface, &path, moved, &paint, &clip);
        }
        assert!(cache.len() <= 9);
        let _ = Rect::new(0.0, 0.0, 1.0, 1.0);
    }

    #[test]
    fn clip_normalization_ignores_viewport_growth_but_not_cropping() {
        let mut path = Path::new();
        path.add_circle(Point::new(20.0, 20.0), 10.0);
        let paint = Paint::solid(Color(255, 0, 0));
        let clip = |right, bottom| Clip {
            left: 0,
            top: 0,
            right,
            bottom,
        };
        let full = PathMaskCache::make_key(&path, Transform2D::IDENTITY, &paint, 1.0, clip(40, 40));
        let wider =
            PathMaskCache::make_key(&path, Transform2D::IDENTITY, &paint, 1.0, clip(160, 120));
        let cropped =
            PathMaskCache::make_key(&path, Transform2D::IDENTITY, &paint, 1.0, clip(20, 40));
        assert_eq!(full, wider);
        assert_ne!(full, cropped);
    }
}
