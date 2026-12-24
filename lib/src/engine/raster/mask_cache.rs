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
//! Capacity is bounded in bytes with O(1) LRU eviction so animated or
//! one-off paths cannot grow memory without limit. Entries used in the
//! current frame are protected from eviction to avoid thrashing when
//! the working set exceeds capacity.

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

struct CacheNode {
    mask: CoverageMask,
    bytes: usize,
    last_used_frame: u64,
    key: MaskKey,
    prev: Option<usize>,
    next: Option<usize>,
    free: bool,
}

/// A node index into the arena-backed doubly-linked LRU list.
/// Indices are stable: nodes are never moved or removed from the
/// Vec, they are merely marked free and their index recycled.
type NodeIdx = usize;

pub(in crate::engine) struct PathMaskCache {
    /// Key -> node index for O(1) lookup.
    entries: HashMap<MaskKey, NodeIdx>,
    /// Arena of cache nodes. Indices are stable; freed slots go to
    /// `free_list` for reuse.
    nodes: Vec<CacheNode>,
    free_list: Vec<NodeIdx>,
    /// Head = most recently used, tail = least recently used.
    head: Option<NodeIdx>,
    tail: Option<NodeIdx>,
    bytes: usize,
    /// Monotonic frame counter, incremented at the start of each
    /// frame's paint pass. Used to protect entries touched this
    /// frame from eviction.
    frame_no: u64,
}

impl PathMaskCache {
    pub(in crate::engine) fn new() -> Self {
        Self {
            entries: HashMap::new(),
            nodes: Vec::new(),
            free_list: Vec::new(),
            head: None,
            tail: None,
            bytes: 0,
            frame_no: 0,
        }
    }

    /// Call once at the beginning of each frame's paint pass.
    pub(in crate::engine) fn begin_frame(&mut self) {
        self.frame_no = self.frame_no.wrapping_add(1);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    fn contains(
        &self,
        surface: &Surface,
        path: &Path,
        paint: &Paint,
        clip: &EffectiveClip,
    ) -> bool {
        let key = Self::make_key(
            path,
            Transform2D::IDENTITY,
            paint,
            surface.density(),
            clip.axis,
        );
        self.entries.contains_key(&key)
    }

    pub(in crate::engine) fn clear(&mut self) {
        self.entries.clear();
        self.nodes.clear();
        self.free_list.clear();
        self.head = None;
        self.tail = None;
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

    /// Remove a node from the linked list without touching the arena.
    fn detach(&mut self, idx: NodeIdx) {
        let node = &self.nodes[idx];
        let (prev, next) = (node.prev, node.next);
        match prev {
            Some(p) => self.nodes[p].next = next,
            None => self.head = next,
        }
        match next {
            Some(n) => self.nodes[n].prev = prev,
            None => self.tail = prev,
        }
    }

    /// Insert a node at the front of the LRU list (most recently used).
    fn attach_front(&mut self, idx: NodeIdx) {
        self.nodes[idx].prev = None;
        self.nodes[idx].next = self.head;
        match self.head {
            Some(h) => self.nodes[h].prev = Some(idx),
            None => self.tail = Some(idx),
        }
        self.head = Some(idx);
    }

    /// Move an existing node to the front of the LRU list.
    fn touch(&mut self, idx: NodeIdx) {
        if self.head != Some(idx) {
            self.detach(idx);
            self.attach_front(idx);
        }
    }

    /// Allocate a node index from the free list or grow the arena.
    fn alloc_node(&mut self) -> NodeIdx {
        if let Some(idx) = self.free_list.pop() {
            self.nodes[idx].free = false;
            idx
        } else {
            let idx = self.nodes.len();
            self.nodes.push(CacheNode {
                mask: CoverageMask {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                    values: Vec::new(),
                },
                bytes: 0,
                last_used_frame: 0,
                key: MaskKey {
                    verbs: Vec::new(),
                    transform: [0; 6],
                    density: 0,
                    style: 0,
                    fill_rule: 0,
                    cap: 0,
                    join: 0,
                    stroke_width: 0,
                    miter_limit: 0,
                    stroke_space: 0,
                    clip: (0, 0, 0, 0),
                },
                prev: None,
                next: None,
                free: false,
            });
            idx
        }
    }

    /// Mark a node as free and return its index to the free list.
    /// The mask and key buffers are released so freed slots do not
    /// hold memory outside the cache's byte accounting.
    fn free_node(&mut self, idx: NodeIdx) {
        let node = &mut self.nodes[idx];
        node.free = true;
        node.prev = None;
        node.next = None;
        node.bytes = 0;
        node.mask.values = Vec::new();
        node.key.verbs = Vec::new();
        self.free_list.push(idx);
    }

    /// Evicts the least-recently-used entry in O(1), unless it was used
    /// in the current frame.
    ///
    /// Every hit or insert stamps the entry with the current frame and
    /// moves it to the head, and `frame_no` only grows, so stamps never
    /// increase from head to tail. If the tail was used this frame,
    /// every entry was. In that case nothing is evicted and `false` is
    /// returned, so the caller skips the insertion. Evicting entries
    /// from the current frame would make a working set larger than the
    /// capacity miss on every draw (cyclic LRU thrashing). Skipping keeps
    /// a stable subset cached. Entries left over from earlier frames
    /// are still evicted, so the cache keeps renewing as the scene
    /// changes.
    fn evict_stale_lru(&mut self) -> bool {
        let Some(idx) = self.tail else {
            return false;
        };
        if self.nodes[idx].last_used_frame == self.frame_no {
            return false;
        }
        self.detach(idx);
        self.entries.remove(&self.nodes[idx].key);
        self.bytes -= self.nodes[idx].bytes;
        self.free_node(idx);
        true
    }

    fn insert(&mut self, key: MaskKey, mask: CoverageMask) {
        let bytes = mask.values.len() * std::mem::size_of::<f32>();
        if bytes == 0 || bytes > MAX_CPU_MASK_BYTES {
            return;
        }

        // If the key already exists, replace it in place.
        if let Some(&existing_idx) = self.entries.get(&key) {
            let old_bytes = self.nodes[existing_idx].bytes;
            self.bytes -= old_bytes;
            self.nodes[existing_idx].mask = mask;
            self.nodes[existing_idx].bytes = bytes;
            self.bytes += bytes;
            self.nodes[existing_idx].last_used_frame = self.frame_no;
            self.touch(existing_idx);
            return;
        }

        // Make room if over capacity. If only entries from the current
        // frame remain, skip the insertion (see `evict_stale_lru`).
        while self.bytes + bytes > MAX_CPU_MASK_BYTES || self.entries.len() >= MAX_CPU_MASKS {
            if !self.evict_stale_lru() {
                return;
            }
        }

        let idx = self.alloc_node();

        self.nodes[idx].mask = mask;
        self.nodes[idx].bytes = bytes;
        self.nodes[idx].last_used_frame = self.frame_no;
        self.nodes[idx].key = key.clone();
        self.nodes[idx].prev = None;
        self.nodes[idx].next = None;

        self.entries.insert(key, idx);
        self.bytes += bytes;
        self.attach_front(idx);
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
        let (total, inverse_total) = super::total_mapping(transform, density);

        // Hit: move to front and composite.
        if let Some(&idx) = self.entries.get(&key) {
            self.nodes[idx].last_used_frame = self.frame_no;
            self.touch(idx);
            scanline::composite_mask(
                surface,
                &self.nodes[idx].mask,
                paint,
                inverse_total,
                &clip.rotated,
            );
            return;
        }

        // Miss: rasterize.
        let Some((contours, rule)) = super::prepare_contours(path, transform, paint, density)
        else {
            return;
        };
        let _ = total;
        let mask = scanline::rasterize_union(&contours, physical_clip, rule);
        scanline::composite_mask(surface, &mask, paint, inverse_total, &clip.rotated);
        self.insert(key, mask);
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
        cache.begin_frame();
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

    #[test]
    fn current_frame_entries_protected_from_eviction() {
        let mut surface = Surface::new(2000, 2000, Color(0, 0, 0)).unwrap();
        let paint = Paint::solid(Color(255, 0, 0));
        let clip = EffectiveClip::from_stack(&[], (2000, 2000));
        let mut cache = PathMaskCache::new();

        // Frame 1: insert 100 distinct paths.
        cache.begin_frame();
        for i in 0..100u32 {
            let mut p = Path::new();
            p.add_circle(Point::new(i as f32 * 3.0 + 50.0, 1000.0), 20.0);
            cache.draw_path(&mut surface, &p, Transform2D::IDENTITY, &paint, &clip);
        }
        assert_eq!(cache.len(), 100);

        // Touch all 100 again in the same frame (hits, no new entries).
        for i in 0..100u32 {
            let mut p = Path::new();
            p.add_circle(Point::new(i as f32 * 3.0 + 50.0, 1000.0), 20.0);
            cache.draw_path(&mut surface, &p, Transform2D::IDENTITY, &paint, &clip);
        }
        assert_eq!(cache.len(), 100);

        // Frame 2: add 50 new distinct paths. Cache is far from capacity,
        // so nothing is evicted. Frame-1 entries are still present.
        cache.begin_frame();
        for i in 200..250u32 {
            let mut p = Path::new();
            p.add_circle(Point::new(i as f32 * 3.0 + 50.0, 1000.0), 20.0);
            cache.draw_path(&mut surface, &p, Transform2D::IDENTITY, &paint, &clip);
        }
        assert_eq!(cache.len(), 150);

        // All 100 frame-1 entries are still in the cache (hits).
        for i in 0..100u32 {
            let mut p = Path::new();
            p.add_circle(Point::new(i as f32 * 3.0 + 50.0, 1000.0), 20.0);
            cache.draw_path(&mut surface, &p, Transform2D::IDENTITY, &paint, &clip);
        }
        assert_eq!(cache.len(), 150);

        // Fill to capacity: add enough new paths to reach MAX_CPU_MASKS.
        // Paths beyond the clip's right edge produce empty masks and are
        // skipped by insert, so we vary Y as well to stay inside the clip.
        cache.begin_frame();
        let mut reached_capacity = false;
        for iy in 0..100u32 {
            for ix in 0..100u32 {
                let mut p = Path::new();
                p.add_circle(
                    Point::new(ix as f32 * 20.0 + 50.0, iy as f32 * 20.0 + 50.0),
                    8.0,
                );
                let _len_before = cache.len();
                cache.draw_path(&mut surface, &p, Transform2D::IDENTITY, &paint, &clip);
                if cache.len() == MAX_CPU_MASKS {
                    reached_capacity = true;
                    break;
                }
            }
            if reached_capacity {
                break;
            }
        }
        assert!(
            reached_capacity,
            "cache should reach capacity, got {}",
            cache.len()
        );
        assert_eq!(cache.len(), MAX_CPU_MASKS);

        // Draw the whole 10,000-path grid in this frame. Once the stale
        // frame-1/2 entries are gone, every entry belongs to the current
        // frame, so the remaining misses must be skipped. Evicting would
        // thrash: a cyclic working set larger than the capacity would
        // then miss on every draw.
        let grid = |ix: u32, iy: u32| {
            let mut p = Path::new();
            p.add_circle(
                Point::new(ix as f32 * 20.0 + 50.0, iy as f32 * 20.0 + 50.0),
                8.0,
            );
            p
        };
        let draw_grid = |cache: &mut PathMaskCache, surface: &mut Surface| {
            for iy in 0..100u32 {
                for ix in 0..100u32 {
                    cache.draw_path(surface, &grid(ix, iy), Transform2D::IDENTITY, &paint, &clip);
                }
            }
        };
        draw_grid(&mut cache, &mut surface);
        assert_eq!(cache.len(), MAX_CPU_MASKS);
        assert!(cache.contains(&surface, &grid(0, 0), &paint, &clip));

        // A new path inside the clip is not admitted while every entry is
        // from the current frame.
        let mut new_path = Path::new();
        new_path.add_circle(Point::new(1000.5, 1000.5), 8.0);
        cache.draw_path(
            &mut surface,
            &new_path,
            Transform2D::IDENTITY,
            &paint,
            &clip,
        );
        assert!(!cache.contains(&surface, &new_path, &paint, &clip));
        assert_eq!(cache.len(), MAX_CPU_MASKS);

        // Next frame: the same oversized working set keeps its cached
        // prefix (the first grid path stays resident) instead of cycling.
        cache.begin_frame();
        draw_grid(&mut cache, &mut surface);
        assert!(cache.contains(&surface, &grid(0, 0), &paint, &clip));
        assert_eq!(cache.len(), MAX_CPU_MASKS);

        // In a frame that has not touched the grid, entries from earlier
        // frames are stale and can be evicted, so the cache renews.
        cache.begin_frame();
        cache.draw_path(
            &mut surface,
            &new_path,
            Transform2D::IDENTITY,
            &paint,
            &clip,
        );
        assert!(cache.contains(&surface, &new_path, &paint, &clip));
        assert_eq!(cache.len(), MAX_CPU_MASKS);
    }
}
