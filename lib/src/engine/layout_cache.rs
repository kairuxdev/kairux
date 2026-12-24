//! Owned layout-measure cache (Phase 06B incremental layout).
//!
//! A `Layout` borrows its `View`, so it cannot outlive the
//! tree that produced it. What *can* be retained between
//! frames is the measured skeleton: sizes, axis, child
//! structure and text positions (all owned). On a hit the
//! skeleton is re-bound to the new tree's `View` nodes by
//! structural walk — child order and kinds are guaranteed
//! identical because the cache key is the subtree hash
//! (see `View::layout_hash`). Subtrees containing Custom
//! paint are never cached (their `measure()` cannot be
//! hashed), and the whole cache is bypassable for the
//! full-reference path (`Frame::set_layout_cache_enabled`).

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use crate::Content;
use crate::core::Axis;

use super::layout::Layout;

#[derive(Clone)]
pub(crate) struct CachedLayout {
    width: usize,
    height: usize,
    axis: Option<Axis>,
    /// Shared child skeletons (KPA-03): descendants are the
    /// same allocations as their own cache entries, so deep
    /// trees retain O(n) unique skeleton memory instead of
    /// O(n^2) duplicated subtrees.
    children: Vec<Arc<CachedLayout>>,
    text_positions: std::sync::Arc<[(usize, f32, f32, crate::editing::CaretAffinity)]>,
    text_cells: Arc<[(crate::editing::VisualCell, f32)]>,
    text_height: usize,
    text_line_height: usize,
    measured_width: usize,
    measured_height: usize,
    safe_pad: (usize, usize, usize, usize),
    safe_key: u64,
    baseline: usize,
    local_constraints: crate::BoxConstraints,
}

/// Cache key: (subtree hash, available width, font
/// generation, density bits, height-bound bits, safe
/// insets bits). The height bound and safe insets join
/// the key in Phase 07H.2 because both can change
/// measured sizes.
pub(crate) type LayoutCacheKey = (u64, u64, u64, u64, u32, u64, u64, u64);

impl CachedLayout {
    /// Builds the shared skeleton for `layout`, reusing the
    /// cache's already-inserted child skeletons (by child
    /// cache key) wherever they match — freshly measured
    /// children were inserted during the same measure pass,
    /// so ancestors normally share them instead of copying
    /// the whole subtree again (KPA-03). Returns the skeleton
    /// plus the bytes this capture uniquely owns (own struct,
    /// text positions and the child-pointer vec, plus any
    /// fresh descendant captures; shared descendants are
    /// already accounted under their own entries).
    pub(crate) fn capture_shared(
        layout: &Layout<'_>,
        cache: &LayoutCache,
        generation: u64,
        density_bits: u32,
    ) -> (Arc<CachedLayout>, usize) {
        // Estimate: skeleton struct + Arc header + text data
        // + child-pointer buffer (shared descendants are
        // accounted under their own entries, not here).
        let mut bytes = size_of::<CachedLayout>()
            + 2 * size_of::<usize>()
            + layout.text_positions.len()
                * size_of::<(usize, f32, f32, crate::editing::CaretAffinity)>()
            + layout.text_cells.len() * size_of::<(crate::editing::VisualCell, f32)>()
            + layout.children.len() * size_of::<Arc<CachedLayout>>();
        let mut children = Vec::with_capacity(layout.children.len());
        for (_, _, child) in &layout.children {
            // Lookup by the child's own measured identity:
            // its subtree hash (memoized map), its local
            // constraints and the safe-inset key it was
            // measured with (KPA-03B: a SafeArea parent passes
            // the consumed insets down, so the parent's key
            // would never match the child's entry).
            let shared = cache
                .hashes
                .get(&(child.view as *const crate::View))
                .and_then(|&(h, _)| {
                    let c = &child.local_constraints;
                    let key = (
                        h,
                        c.max_width.map_or(u64::MAX, |w| w as u64),
                        c.min_width as u64,
                        generation,
                        density_bits,
                        c.max_height.map_or(u64::MAX, |h| h as u64),
                        c.min_height as u64,
                        child.safe_key,
                    );
                    cache.peek_arc(&key)
                });
            let child_arc = match shared {
                Some(arc) => arc,
                None => {
                    let (arc, fresh_bytes) =
                        Self::capture_shared(child, cache, generation, density_bits);
                    bytes += fresh_bytes;
                    arc
                }
            };
            children.push(child_arc);
        }
        (
            Arc::new(CachedLayout {
                width: layout.width,
                height: layout.height,
                axis: layout.axis,
                children,
                text_positions: layout.text_positions.clone(),
                text_cells: layout.text_cells.clone(),
                text_height: layout.text_height,
                text_line_height: layout.text_line_height,
                measured_width: layout.measured_width,
                measured_height: layout.measured_height,
                safe_pad: layout.safe_pad,
                safe_key: layout.safe_key,
                baseline: layout.baseline,
                local_constraints: layout.local_constraints,
            }),
            bytes,
        )
    }

    pub(crate) fn restore<'a>(&self, view: &'a crate::View) -> Layout<'a> {
        // KPA-03B: walk children in place (no per-node
        // child_views allocation on the hit path).
        let children: Vec<(usize, usize, Layout<'a>)> = match &view.content {
            Content::Stack(_, kids) => kids
                .iter()
                .zip(self.children.iter())
                .map(|(child_view, cached)| (0, 0, cached.restore(child_view)))
                .collect(),
            Content::Scroll { child, .. }
            | Content::Reveal(_, child)
            | Content::Box { child, .. }
            | Content::SafeArea { child, .. }
            | Content::Transform { child, .. } => {
                vec![(0, 0, self.children[0].restore(child))]
            }
            _ => Vec::new(),
        };
        debug_assert_eq!(children.len(), self.children.len());
        Layout {
            view,
            axis: self.axis,
            width: self.width,
            height: self.height,
            children,
            text_positions: self.text_positions.clone(),
            text_cells: self.text_cells.clone(),
            text_height: self.text_height,
            text_line_height: self.text_line_height,
            measured_width: self.measured_width,
            measured_height: self.measured_height,
            safe_pad: self.safe_pad,
            safe_key: self.safe_key,
            baseline: self.baseline,
            local_constraints: self.local_constraints,
        }
    }
}

/// Bounded content-addressed cache: (subtree hash,
/// available width, font generation, density bits,
/// height bound, safe insets) -> measured skeleton.
/// Density is part of the key because measured text
/// widths are taken at presentation density.
pub(crate) struct LayoutCache {
    map: HashMap<LayoutCacheKey, (Arc<CachedLayout>, usize)>,
    /// Insertion order for batch eviction (KPA-01B).
    order: VecDeque<LayoutCacheKey>,
    used_bytes: usize,
    /// Per-measure subtree hashes (KPA-03): cleared by
    /// `measure_sized` at each top-level measure and rebuilt
    /// lazily on its first miss (KPA-03B), reusing the retained
    /// allocation; only consulted during that measure (keys
    /// are pointers into the live tree).
    pub(super) hashes: HashMap<*const crate::View, (u64, bool)>,
    /// Accounted bytes of skeletons whose direct cache entry
    /// was evicted but which remain reachable from retained
    /// parent skeletons (KPA-03B, section 9): keyed by allocation
    /// so each unique skeleton is counted exactly once across
    /// direct + detached sets until its last retained
    /// reference is released.
    detached: HashMap<*const CachedLayout, usize>,
    pub(crate) hits: u64,
    pub(crate) misses: u64,
    /// Retention limits (defaults are the production bounds
    /// below; tests may shrink them via `with_limits`).
    max_entries: usize,
    max_bytes: usize,
}

impl Default for LayoutCache {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            used_bytes: 0,
            hashes: HashMap::new(),
            detached: HashMap::new(),
            hits: 0,
            misses: 0,
            max_entries: MAX_ENTRIES,
            max_bytes: MAX_BYTES,
        }
    }
}

/// Retention bounds for skeletons (KPA-01B, raised in
/// KPA-II.8): entry count and estimated bytes, oldest-first
/// batch eviction. The former clear-all at 1024 entries
/// thrashed on trees larger than the cap (a 10k-row tree
/// re-measured everything every frame, ~53 ms). The 16384
/// entry cap still thrashed on ~30k-node wide trees (each
/// eviction walks the skeleton graph allocating a HashSet),
/// while the 64 MB byte bound already limits real memory —
/// so the entry cap is now a loose safety bound and bytes
/// are the binding constraint. Deep trees are byte-bound
/// (their skeletons duplicate descendant structure per
/// level until skeleton sharing landed in KPA-03 — measured
/// ~60 MB at depth 1000, tolerable under the byte cap).
/// (KPA-03B: bytes include skeletons retained only through
/// parent references after their direct entry was evicted —
/// see `LayoutCache::detached` — so the byte bound covers
/// every reachable allocation.)
const MAX_ENTRIES: usize = 262_144;
const MAX_BYTES: usize = 64 * 1024 * 1024;

impl LayoutCache {
    pub(crate) fn get(&mut self, key: LayoutCacheKey) -> Option<&CachedLayout> {
        match self.map.get(&key) {
            Some((cached, _)) => {
                self.hits += 1;
                Some(cached)
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    /// Shared skeleton lookup without hit/miss accounting
    /// (capture-time reuse; measure hits go through `get`).
    pub(crate) fn peek_arc(&self, key: &LayoutCacheKey) -> Option<Arc<CachedLayout>> {
        self.map.get(key).map(|(arc, _)| arc.clone())
    }

    /// Test-only small-budget construction (KPA-II.9 §6):
    /// exercises saturation/eviction paths without allocating
    /// anywhere near the production 64 MB budget.
    #[cfg(test)]
    fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            max_entries,
            max_bytes,
            ..Self::default()
        }
    }

    pub(crate) fn insert(&mut self, key: LayoutCacheKey, cached: Arc<CachedLayout>, bytes: usize) {
        if bytes > self.max_bytes {
            return;
        }
        if self.map.contains_key(&key) {
            self.release_entry(key);
        } else {
            self.order.push_back(key);
        }
        while self.used_bytes + bytes > self.max_bytes || self.map.len() >= self.max_entries {
            match self.order.pop_front() {
                Some(oldest) => self.release_entry(oldest),
                None => break,
            }
        }
        self.used_bytes += bytes;
        self.map.insert(key, (cached, bytes));
    }

    /// Removes the direct entry for `key`, if any, settling
    /// its byte accounting (KPA-03B): the evicted skeleton (and
    /// any detached descendants reachable only through it) is
    /// subtracted only once no retained skeleton references it
    /// anymore; while a parent still references it, its bytes
    /// move to `detached` and stay counted. Reachability is
    /// probed with `Weak` upgrades after dropping every clone
    /// this release took, so shared descendants referenced by
    /// several parents are released with the last one.
    fn release_entry(&mut self, key: LayoutCacheKey) {
        let Some((arc, bytes)) = self.map.remove(&key) else {
            return;
        };
        let removed_ptr = Arc::as_ptr(&arc);
        // Collect the reachable skeleton graph uniquely.
        let mut seen: std::collections::HashSet<*const CachedLayout> =
            std::collections::HashSet::new();
        let mut reachable: Vec<Arc<CachedLayout>> = Vec::new();
        let mut stack: Vec<Arc<CachedLayout>> = vec![arc];
        while let Some(node) = stack.pop() {
            if !seen.insert(Arc::as_ptr(&node)) {
                continue;
            }
            for child in &node.children {
                stack.push(child.clone());
            }
            reachable.push(node);
        }
        let probes: Vec<(*const CachedLayout, std::sync::Weak<CachedLayout>)> = reachable
            .iter()
            .map(|node| (Arc::as_ptr(node), Arc::downgrade(node)))
            .collect();
        drop(reachable);
        for (ptr, weak) in probes {
            if ptr == removed_ptr {
                if weak.upgrade().is_some() {
                    // Still referenced by a retained parent (or
                    // the parent being inserted): keep its bytes
                    // counted as detached.
                    self.detached.insert(ptr, bytes);
                } else {
                    self.used_bytes = self.used_bytes.saturating_sub(bytes);
                }
            } else if let Some(detached_bytes) = self.detached.get(&ptr).copied()
                && weak.upgrade().is_none()
            {
                self.detached.remove(&ptr);
                self.used_bytes = self.used_bytes.saturating_sub(detached_bytes);
            }
        }
    }

    pub(crate) fn entries(&self) -> usize {
        self.map.len()
    }

    pub(crate) fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.hashes.clear();
        self.detached.clear();
        self.used_bytes = 0;
        self.hits = 0;
        self.misses = 0;
    }
}

#[cfg(test)]
mod detached_accounting_tests {
    use super::*;

    fn key(n: u64) -> LayoutCacheKey {
        (n, 0, 0, 0, 0, 0, 0, 0)
    }

    fn skeleton(children: Vec<Arc<CachedLayout>>) -> Arc<CachedLayout> {
        Arc::new(CachedLayout {
            width: 1,
            height: 1,
            axis: None,
            children,
            text_positions: Arc::from(&[][..]),
            text_cells: Arc::from(&[][..]),
            text_height: 0,
            text_line_height: 0,
            measured_width: 1,
            measured_height: 1,
            safe_pad: (0, 0, 0, 0),
            safe_key: 0,
            baseline: 0,
            local_constraints: crate::BoxConstraints::unbounded(),
        })
    }

    #[test]
    fn evicted_child_stays_accounted_until_parent_released() {
        // KPA-03B section 9: an evicted direct entry whose
        // skeleton is still referenced by a retained parent
        // keeps its bytes counted exactly once, and releases
        // them when the parent goes away.
        let mut cache = LayoutCache::default();
        let leaf = skeleton(Vec::new());
        let leaf_ptr = Arc::as_ptr(&leaf);
        cache.insert(key(1), leaf.clone(), 100);
        let parent = skeleton(vec![leaf]);
        cache.insert(key(2), parent, 10);
        assert_eq!(cache.used_bytes, 110);

        cache.release_entry(key(1));
        assert_eq!(cache.used_bytes, 110, "parent retains the leaf");
        assert!(cache.detached.contains_key(&leaf_ptr));

        cache.release_entry(key(2));
        assert_eq!(cache.used_bytes, 0);
        assert!(cache.detached.is_empty());
    }

    #[test]
    fn detached_child_releases_with_last_parent() {
        let mut cache = LayoutCache::default();
        let leaf = skeleton(Vec::new());
        cache.insert(key(1), leaf.clone(), 100);
        cache.insert(key(2), skeleton(vec![leaf.clone()]), 10);
        cache.insert(key(3), skeleton(vec![leaf]), 10);
        assert_eq!(cache.used_bytes, 120);

        cache.release_entry(key(1));
        assert_eq!(cache.used_bytes, 120);
        cache.release_entry(key(2));
        assert_eq!(cache.used_bytes, 110, "second parent still retains it");
        cache.release_entry(key(3));
        assert_eq!(cache.used_bytes, 0);
        assert!(cache.detached.is_empty());
    }

    #[test]
    fn direct_child_survives_parent_release() {
        let mut cache = LayoutCache::default();
        let leaf = skeleton(Vec::new());
        cache.insert(key(1), leaf.clone(), 100);
        cache.insert(key(2), skeleton(vec![leaf]), 10);

        cache.release_entry(key(2));
        assert_eq!(cache.used_bytes, 100, "child direct entry still counts");
        assert!(cache.detached.is_empty());

        cache.release_entry(key(1));
        assert_eq!(cache.used_bytes, 0);
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    fn leaf() -> Arc<CachedLayout> {
        Arc::new(CachedLayout {
            width: 1,
            height: 1,
            axis: None,
            children: Vec::new(),
            text_positions: std::sync::Arc::from(&[][..]),
            text_cells: Arc::from(&[][..]),
            text_height: 0,
            text_line_height: 0,
            measured_width: 1,
            measured_height: 1,
            safe_pad: (0, 0, 0, 0),
            safe_key: 0,
            baseline: 0,
            local_constraints: crate::BoxConstraints::unbounded(),
        })
    }

    fn key(n: u64) -> LayoutCacheKey {
        (n, 0, 0, 0, 0, 0, 0, 0)
    }

    #[test]
    fn small_budget_saturates_and_evicts_oldest_first() {
        // Entry cap binds first: 3 entries max.
        let mut cache = LayoutCache::with_limits(3, 1_000_000);
        for n in 0..6 {
            cache.insert(key(n), leaf(), 100);
        }
        assert_eq!(cache.map.len(), 3);
        assert_eq!(cache.used_bytes, 300);
        assert!(cache.peek_arc(&key(0)).is_none(), "oldest evicted");
        assert!(cache.peek_arc(&key(5)).is_some(), "newest retained");

        // Byte cap binds: 4 entries x 100 B under a 350 B budget.
        let mut cache = LayoutCache::with_limits(1024, 350);
        for n in 0..6 {
            cache.insert(key(n), leaf(), 100);
        }
        assert!(cache.used_bytes <= 350, "used={}", cache.used_bytes);
        assert_eq!(cache.used_bytes, cache.map.len() * 100);
        // Oversized single entries are refused, never retained.
        cache.insert(key(99), leaf(), 351);
        assert!(cache.peek_arc(&key(99)).is_none());
        // Re-inserting an existing key replaces without leaking count.
        let before = cache.used_bytes;
        cache.insert(key(5), leaf(), 100);
        assert_eq!(cache.used_bytes, before);
    }
}
