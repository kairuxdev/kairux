//! Bounded per-frame performance history (Phase 06A).
//!
//! A fixed-capacity ring of recent frame samples (no
//! allocation once warm, no unbounded growth). Percentiles
//! are computed on demand from a sorted copy of the ring
//! (<= `HISTORY_CAPACITY` values), never per frame on the
//! render path. Durations are stored as nanoseconds.

use std::collections::VecDeque;
use std::time::Duration;

/// Maximum retained frames (covers ~4 s at 60 Hz without
/// unbounded memory; older samples are evicted).
pub(crate) const HISTORY_CAPACITY: usize = 240;

/// One sampled frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FrameSample {
    pub frame_id: u64,
    pub total_ns: u64,
    pub layout_ns: u64,
    pub composition_ns: u64,
    pub raster_ns: u64,
    /// `None` when GPU timestamps were unavailable.
    pub gpu_execution_ns: Option<u64>,
    /// Duration of the build that produced this frame
    /// (0 when the frame needed no rebuild, e.g. reuse).
    pub build_ns: u64,
    /// Duration of the most recently completed event
    /// dispatch before this render (0 when none ran).
    pub event_ns: u64,
}

/// Aggregate statistics over the retained ring.
/// Percentiles use the nearest-rank method (see
/// [`percentile`]); p99 is only meaningful with at
/// least ~100 samples.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct HistorySummary {
    pub count: usize,
    pub median_ns: u64,
    pub p95_ns: u64,
    pub p99_ns: u64,
    pub min_ns: u64,
    pub max_ns: u64,
    /// Arithmetic mean of retained totals.
    pub mean_ns: u64,
    /// Mean absolute change between successive totals.
    pub jitter_ns: u64,
    /// Frames whose total exceeded 1000/30 ms.
    pub slow_frames: u64,
    /// Samples without a GPU timestamp measurement.
    pub gpu_missing: usize,
}

/// Percentile over a sorted slice (nearest-rank, index
/// clamped). `pct` is 0..=100.
pub(crate) fn percentile(sorted: &[u64], pct: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (pct * sorted.len()).div_ceil(100).max(1).min(sorted.len());
    sorted[rank - 1]
}

/// Bounded ring of recent frame samples.
#[derive(Debug)]
pub(crate) struct FrameHistory {
    samples: VecDeque<FrameSample>,
    capacity: usize,
    /// Monotonic generation, bumped on every push
    /// (summary cache key, M09.3).
    generation: u64,
    /// Cached `(generation, summary, totals_ms)` —
    /// recomputed only when the sample set changes.
    cache: std::sync::Mutex<Option<(u64, HistorySummary, Vec<f64>)>>,
}

impl Default for FrameHistory {
    fn default() -> Self {
        Self::new(HISTORY_CAPACITY)
    }
}

impl FrameHistory {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            samples: VecDeque::with_capacity(capacity.max(1)),
            capacity: capacity.max(1),
            generation: 0,
            cache: std::sync::Mutex::new(None),
        }
    }

    pub(crate) fn push(&mut self, sample: FrameSample) {
        if self.samples.len() >= self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
        self.generation = self.generation.wrapping_add(1);
    }

    #[allow(dead_code)]
    pub(crate) fn len(&self) -> usize {
        self.samples.len()
    }

    #[allow(dead_code)]
    pub(crate) fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Samples oldest -> newest.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &FrameSample> {
        self.samples.iter()
    }

    /// Count render durations exceeding a target interval when requested.
    pub(crate) fn over_budget(&self, interval: Duration) -> usize {
        self.samples
            .iter()
            .filter(|sample| u128::from(sample.total_ns) > interval.as_nanos())
            .count()
    }

    /// Total frame times (oldest -> newest), for sparkline
    /// rendering in diagnostics screens. Cached per
    /// generation (M09.3).
    pub(crate) fn totals_ms(&self) -> Vec<f64> {
        self.cached().1.clone()
    }

    /// Cached `(summary, totals)` for the current sample
    /// generation; recomputed only after a push (M09.3).
    fn cached(&self) -> (HistorySummary, Vec<f64>) {
        {
            let cache = self
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some((generation, summary, totals)) = cache.as_ref()
                && *generation == self.generation
            {
                return (*summary, totals.clone());
            }
        }
        let (summary, totals) = self.compute_summary();
        *self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((self.generation, summary, totals.clone()));
        (summary, totals)
    }

    fn compute_summary(&self) -> (HistorySummary, Vec<f64>) {
        let totals: Vec<f64> = self
            .samples
            .iter()
            .map(|s| s.total_ns as f64 / 1e6)
            .collect();
        if self.samples.is_empty() {
            return (HistorySummary::default(), totals);
        }
        let mut sorted: Vec<u64> = self.samples.iter().map(|s| s.total_ns).collect();
        sorted.sort_unstable();
        let jitter_ns = if self.samples.len() < 2 {
            0
        } else {
            let mut acc: u128 = 0;
            for pair in self.samples.iter().zip(self.samples.iter().skip(1)) {
                acc += pair.0.total_ns.abs_diff(pair.1.total_ns) as u128;
            }
            (acc / (self.samples.len() - 1) as u128) as u64
        };
        let mean_ns =
            (sorted.iter().map(|v| *v as u128).sum::<u128>() / sorted.len() as u128) as u64;
        let gpu_missing = self
            .samples
            .iter()
            .filter(|s| s.gpu_execution_ns.is_none())
            .count();
        (
            HistorySummary {
                count: self.samples.len(),
                median_ns: percentile(&sorted, 50),
                p95_ns: percentile(&sorted, 95),
                p99_ns: percentile(&sorted, 99),
                min_ns: sorted.first().copied().unwrap_or(0),
                max_ns: sorted.last().copied().unwrap_or(0),
                mean_ns,
                jitter_ns,
                slow_frames: sorted.iter().filter(|&&v| v > 33_333_333).count() as u64,
                gpu_missing,
            },
            totals,
        )
    }

    pub(crate) fn summarize(&self) -> HistorySummary {
        self.cached().0
    }
}

impl From<crate::engine::FrameStats> for FrameSample {
    fn from(stats: crate::engine::FrameStats) -> Self {
        Self {
            frame_id: stats.frame_id,
            total_ns: stats.total_duration.as_nanos() as u64,
            layout_ns: stats.layout_duration.as_nanos() as u64,
            composition_ns: stats.composition_duration.as_nanos() as u64,
            raster_ns: stats.raster_duration.as_nanos() as u64,
            gpu_execution_ns: stats
                .gpu_execution_duration
                .map(|d: Duration| d.as_nanos() as u64),
            build_ns: 0,
            event_ns: 0,
        }
    }
}

/// Export-safe scenario label (M09.3 privacy policy):
/// safe labels (short ASCII alphanumerics with space,
/// dash, underscore, dot or colon) pass through escaped;
/// anything else — including embedded secrets or control
/// characters — is replaced by an FNV-1a digest token so
/// caller-supplied text never reaches the export raw.
fn export_label(scenario: &str) -> String {
    let safe = !scenario.is_empty()
        && scenario.len() <= 64
        && scenario
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | ':'));
    if safe {
        return escape_json(scenario);
    }
    let mut hash: u32 = 0x811c_9dc5;
    for byte in scenario.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("redacted-{hash:08x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(total_ms: u64) -> FrameSample {
        FrameSample {
            frame_id: total_ms,
            total_ns: total_ms * 1_000_000,
            layout_ns: 0,
            composition_ns: 0,
            raster_ns: 0,
            gpu_execution_ns: None,
            build_ns: 0,
            event_ns: 0,
        }
    }

    #[test]
    fn ring_is_bounded_and_evicts_oldest() {
        let mut history = FrameHistory::new(3);
        for value in [1, 2, 3, 4, 5] {
            history.push(sample(value));
        }
        assert_eq!(history.len(), 3);
        let ids: Vec<u64> = history.iter().map(|s| s.frame_id).collect();
        assert_eq!(ids, vec![3, 4, 5]);
    }

    #[test]
    fn budget_counts_use_the_current_target() {
        let mut history = FrameHistory::new(3);
        for ms in [5, 8, 12] {
            history.push(sample(ms));
        }
        assert_eq!(history.over_budget(Duration::from_millis(10)), 1);
        assert_eq!(history.over_budget(Duration::from_millis(8)), 1);
        assert_eq!(history.over_budget(Duration::from_millis(6)), 2);
    }

    #[test]
    fn summary_percentiles_and_slow_frames() {
        let mut history = FrameHistory::new(240);
        for value in 1..=100 {
            history.push(sample(value));
        }
        history.push(sample(40)); // one slow frame (>33ms) duplicate value
        let summary = history.summarize();
        assert_eq!(summary.count, 101);
        assert_eq!(summary.min_ns, 1_000_000);
        assert_eq!(summary.max_ns, 100_000_000);
        assert_eq!(
            summary.median_ns,
            percentile(
                &{
                    let mut v: Vec<u64> = (1..=100u64).map(|x| x * 1_000_000).collect();
                    v.push(40_000_000);
                    v.sort_unstable();
                    v
                },
                50
            )
        );
        assert!(summary.p95_ns >= summary.median_ns);
        assert!(summary.p99_ns >= summary.p95_ns);
        // Values 34..=100 (67 values) plus the extra 40 exceed 33ms.
        assert_eq!(summary.slow_frames, 68);
        assert!(summary.jitter_ns > 0);
    }

    #[test]
    fn summary_cache_invalidates_and_reports_mean_and_missing_gpu() {
        let mut history = FrameHistory::new(4);
        history.push(sample(10));
        let first = history.summarize();
        assert_eq!(first.count, 1);
        assert_eq!(first.mean_ns, 10_000_000);
        assert_eq!(first.gpu_missing, 1);
        // Second call hits the cache: identical summary.
        assert_eq!(history.summarize(), first);
        // A push invalidates: totals and missing counts move.
        let mut second = sample(30);
        second.gpu_execution_ns = Some(5_000);
        history.push(second);
        let updated = history.summarize();
        assert_eq!(updated.count, 2);
        assert_eq!(updated.mean_ns, 20_000_000);
        assert_eq!(updated.gpu_missing, 1);
        assert_eq!(updated.max_ns, 30_000_000);
        // Wraparound at capacity keeps only the newest.
        history.push(sample(50));
        history.push(sample(70));
        history.push(sample(90));
        let wrapped = history.summarize();
        assert_eq!(wrapped.count, 4);
        assert_eq!(wrapped.max_ns, 90_000_000);
        assert_eq!(history.totals_ms().len(), 4);
    }

    #[test]
    fn empty_summary_is_zero() {
        let summary = FrameHistory::default().summarize();
        assert_eq!(summary.count, 0);
        assert_eq!(summary.median_ns, 0);
    }

    #[test]
    fn percentile_nearest_rank() {
        assert_eq!(percentile(&[], 95), 0);
        assert_eq!(percentile(&[10, 20, 30, 40], 50), 20);
        assert_eq!(percentile(&[10, 20, 30, 40], 95), 40);
        assert_eq!(percentile(&[10, 20, 30, 40], 99), 40);
    }
}

/// JSON string escaping for the export envelope (scenario
/// labels are the only free-form text exported).
fn escape_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

impl<A: crate::runtime::Application> crate::runtime::Runtime<A> {
    /// Exports the retained frame history plus current
    /// aggregates as JSON (own emitter, zero dependencies).
    /// Durations are nanoseconds; `null` marks unavailable
    /// GPU timestamps. Privacy boundary (M09.1): the GPU
    /// device identity is redacted to a generic label and
    /// no user text, widget keys or device identifiers
    /// are emitted — samples are numeric only.
    pub fn export_profile_json(&self, scenario: &str) -> String {
        let frame = self.frame();
        let gpu = frame.gpu_info();
        let summary = self.frame_history.summarize();
        let mut samples = String::new();
        for (i, s) in self.frame_history.iter().enumerate() {
            if i > 0 {
                samples.push(',');
            }
            let gpu_ns = s
                .gpu_execution_ns
                .map(|v| v.to_string())
                .unwrap_or_else(|| "null".to_string());
            samples.push_str(&format!(
                "{{\"frame_id\":{},\"total_ns\":{},\"layout_ns\":{},\"composition_ns\":{},\"raster_ns\":{},\"gpu_execution_ns\":{},\"build_ns\":{},\"event_ns\":{}}}",
                s.frame_id,
                s.total_ns,
                s.layout_ns,
                s.composition_ns,
                s.raster_ns,
                gpu_ns,
                s.build_ns,
                s.event_ns
            ));
        }
        format!(
            "{{\"kairux_profile_version\":1,\"version\":\"{}\",\"scenario\":\"{}\",\"platform\":\"{}\",\"arch\":\"{}\",\"backend_requested\":\"{}\",\"backend\":\"{}\",\"logical\":[{},{}],\"physical\":[{},{}],\"density\":{},\"history\":{{\"count\":{},\"median_ns\":{},\"p95_ns\":{},\"p99_ns\":{},\"min_ns\":{},\"max_ns\":{},\"mean_ns\":{},\"jitter_ns\":{},\"slow_frames\":{},\"gpu_missing\":{}}},\"frames\":{{\"requested\":{},\"executed\":{},\"presented\":{},\"skipped\":{}}},\"gpu\":{{\"device\":\"{}\",\"api\":\"{}\",\"present_mode\":\"{}\",\"surface_format\":\"{}\",\"surface_transform\":\"{}\",\"memory_bytes\":{},\"memory_peak_bytes\":{}}},\"samples\":[{}]}}",
            env!("CARGO_PKG_VERSION"),
            export_label(scenario),
            std::env::consts::OS,
            std::env::consts::ARCH,
            super::backend_requested_name(self.config().backend_preference()),
            self.frame().backend_name(),
            frame.dimensions().0,
            frame.dimensions().1,
            frame.pixel_dimensions().0,
            frame.pixel_dimensions().1,
            frame.density(),
            summary.count,
            summary.median_ns,
            summary.p95_ns,
            summary.p99_ns,
            summary.min_ns,
            summary.max_ns,
            summary.mean_ns,
            summary.jitter_ns,
            summary.slow_frames,
            summary.gpu_missing,
            self.frames_requested,
            self.frames_executed,
            self.frames_presented,
            gpu.skipped_frames,
            if gpu.device_name.is_empty() {
                "none"
            } else {
                "gpu-device"
            },
            escape_json(&gpu.api_version),
            escape_json(&gpu.present_mode),
            escape_json(&gpu.surface_format),
            escape_json(&gpu.surface_transform),
            gpu.memory_bytes,
            gpu.memory_peak_bytes,
            samples,
        )
    }

    /// CSV export of the retained samples (one row per
    /// frame; empty gpu_execution_ns = unavailable).
    pub fn export_profile_csv(&self) -> String {
        let mut out = String::from(
            "frame_id,total_ns,layout_ns,composition_ns,raster_ns,gpu_execution_ns,build_ns,event_ns\n",
        );
        for s in self.frame_history.iter() {
            let gpu_ns = s
                .gpu_execution_ns
                .map(|v| v.to_string())
                .unwrap_or_default();
            out.push_str(&format!(
                "{},{},{},{},{},{},{},{}\n",
                s.frame_id,
                s.total_ns,
                s.layout_ns,
                s.composition_ns,
                s.raster_ns,
                gpu_ns,
                s.build_ns,
                s.event_ns
            ));
        }
        out
    }
}

#[cfg(test)]
mod export_tests {
    use crate::gallery::GalleryApp;
    use crate::runtime::{AppConfig, Runtime};

    #[test]
    fn export_contains_history_and_escapes_scenario() {
        let mut runtime = Runtime::new(AppConfig::default(), GalleryApp::new()).unwrap();
        runtime.render().unwrap();
        let json = runtime.export_profile_json("lab \"quoted\" \\ test");
        assert!(json.contains("kairux_profile_version"));
        // Privacy boundary (M09.1): the device identity is
        // redacted to a generic label or absent, never the
        // raw GPU device name.
        assert!(
            json.contains("\"device\":\"gpu-device\"") || json.contains("\"device\":\"none\""),
            "device identity redacted in export: {json}"
        );
        assert!(
            !json.contains("device_name"),
            "no device_name key in export"
        );
        // Scenario policy (M09.3): unsafe labels are replaced
        // by a digest token, never echoed raw; safe labels
        // pass through escaped.
        assert!(
            json.contains("\"scenario\":\"redacted-"),
            "unsafe scenario redacted: {json}"
        );
        assert!(!json.contains("quoted"), "raw scenario text must not leak");
        let safe = runtime.export_profile_json("lab-1 ok");
        assert!(
            safe.contains("\"scenario\":\"lab-1 ok\""),
            "safe label preserved: {safe}"
        );
        assert!(json.contains("\"samples\":[{"));
        let csv = runtime.export_profile_csv();
        assert!(csv.starts_with("frame_id,total_ns,"));
        assert!(csv.lines().count() >= 2);
    }
}

/// Structural reconciliation counters for one rebuild
/// (06B): previous View tree vs new View tree.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ReconStats {
    pub visited: u64,
    pub unchanged: u64,
    pub updated: u64,
    pub inserted: u64,
    pub removed: u64,
    pub replaced: u64,
    pub reordered: u64,
    pub duplicates: u64,
}

pub(crate) fn count_nodes(view: &crate::View) -> u64 {
    use crate::Content;
    1 + match &view.content {
        Content::Stack(_, children) => children.iter().map(count_nodes).sum::<u64>(),
        Content::Scroll { child, .. }
        | Content::Box { child, .. }
        | Content::Reveal(_, child)
        | Content::SafeArea { child, .. } => count_nodes(child),
        _ => 0,
    }
}

/// Reconciles `old` vs `new` by structural position:
/// equal layout-hash subtrees are unchanged (identity
/// preserved, no recursion); kind changes are replaced;
/// same-kind differences recurse into children (matched
/// first by exact hash — reorders — then by position).
///
/// RT-11: child layout hashes are computed once per stack
/// level into arrays (previously inside the O(n·m) matching
/// loops), and paired recursions reuse the hashes already
/// computed instead of rehashing. "Unchanged" means
/// layout-hash equal: paint-only differences (colors, radius,
/// elevation, button id, …) deliberately count as unchanged
/// because the layout hash excludes paint fields — these
/// counters are profiling statistics only and never reuse
/// subtrees.
pub(crate) fn reconcile(old: &crate::View, new: &crate::View, stats: &mut ReconStats) {
    let (old_hash, _) = old.layout_hash();
    let (new_hash, _) = new.layout_hash();
    reconcile_with_hashes(old, new, old_hash, new_hash, stats);
}

fn reconcile_with_hashes(
    old: &crate::View,
    new: &crate::View,
    old_hash: u64,
    new_hash: u64,
    stats: &mut ReconStats,
) {
    use crate::Content;
    stats.visited += 1;
    if old_hash == new_hash {
        stats.unchanged += 1;
        return;
    }
    if old.kind_tag() != new.kind_tag() {
        stats.replaced += 1;
        return;
    }
    stats.updated += 1;
    match (&old.content, &new.content) {
        (Content::Stack(_, old_children), Content::Stack(_, new_children)) => {
            // Duplicate live-region names / scroll ids among
            // siblings: reported, never silently merged.
            let mut seen_regions: Vec<&str> = Vec::new();
            let mut seen_scrolls: Vec<crate::ScrollId> = Vec::new();
            for child in new_children {
                if let Some(name) = child.live_region_name() {
                    if seen_regions.contains(&name) {
                        stats.duplicates += 1;
                    } else {
                        seen_regions.push(name);
                    }
                }
                if let Content::Scroll { id, .. } = &child.content {
                    if seen_scrolls.contains(id) {
                        stats.duplicates += 1;
                    } else {
                        seen_scrolls.push(*id);
                    }
                }
            }
            // Hashes computed once per child (RT-11), not per
            // candidate pair.
            let old_hashes: Vec<u64> = old_children
                .iter()
                .map(|child| child.layout_hash().0)
                .collect();
            let new_hashes: Vec<u64> = new_children
                .iter()
                .map(|child| child.layout_hash().0)
                .collect();
            // Match by exact hash first (reorders keep identity).
            let mut old_used = vec![false; old_children.len()];
            let mut pairs: Vec<Option<usize>> = vec![None; new_children.len()];
            for (ni, &nh) in new_hashes.iter().enumerate() {
                for (oi, &oh) in old_hashes.iter().enumerate() {
                    if old_used[oi] {
                        continue;
                    }
                    if oh == nh {
                        pairs[ni] = Some(oi);
                        old_used[oi] = true;
                        if oi != ni {
                            stats.reordered += 1;
                            stats.visited += 1;
                            stats.unchanged += 1;
                        }
                        break;
                    }
                }
            }
            for (ni, nchild) in new_children.iter().enumerate() {
                match pairs[ni] {
                    Some(_) => {
                        // Exact-hash pair: unchanged, unless it
                        // moved (counted above as reordered).
                        stats.visited += usize::from(pairs[ni].unwrap() == ni) as u64;
                        if pairs[ni] == Some(ni) {
                            stats.unchanged += 1;
                        }
                    }
                    None => {
                        if ni < old_children.len() && !old_used[ni] {
                            old_used[ni] = true;
                            reconcile_with_hashes(
                                &old_children[ni],
                                nchild,
                                old_hashes[ni],
                                new_hashes[ni],
                                stats,
                            );
                        } else {
                            stats.inserted += count_nodes(nchild);
                        }
                    }
                }
            }
            for (oi, used) in old_used.iter().enumerate() {
                if !used {
                    stats.removed += count_nodes(&old_children[oi]);
                }
            }
        }
        (Content::Scroll { child: oc, .. }, Content::Scroll { child: nc, .. })
        | (Content::Reveal(_, oc), Content::Reveal(_, nc)) => {
            let (oh, _) = oc.layout_hash();
            let (nh, _) = nc.layout_hash();
            reconcile_with_hashes(oc, nc, oh, nh, stats);
        }
        (Content::Box { child: oc, .. }, Content::Box { child: nc, .. })
        | (Content::SafeArea { child: oc, .. }, Content::SafeArea { child: nc, .. }) => {
            let (oh, _) = oc.layout_hash();
            let (nh, _) = nc.layout_hash();
            reconcile_with_hashes(oc, nc, oh, nh, stats);
        }
        _ => {}
    }
}

#[cfg(test)]
mod reconcile_tests {
    use super::*;
    use crate::View;
    use crate::widgets::{Column, Text};

    fn col(texts: &[&str]) -> View {
        let mut column = Column::new();
        for text in texts {
            column = column.child(Text::new(*text).build());
        }
        column.build()
    }

    #[test]
    fn identical_trees_are_unchanged() {
        let mut stats = ReconStats::default();
        reconcile(&col(&["a", "b"]), &col(&["a", "b"]), &mut stats);
        assert_eq!(stats.visited, 1);
        assert_eq!(stats.unchanged, 1);
        assert_eq!(stats.updated, 0);
    }

    #[test]
    fn text_change_updates_one_leaf() {
        let mut stats = ReconStats::default();
        reconcile(&col(&["a", "b"]), &col(&["a", "c"]), &mut stats);
        assert_eq!(stats.updated, 2); // root stack + the changed text
        assert_eq!(stats.unchanged, 1); // "a" leaf
        assert_eq!(stats.replaced, 0);
    }

    #[test]
    fn insert_and_remove_count_subtree_nodes() {
        let mut stats = ReconStats::default();
        reconcile(&col(&["a"]), &col(&["a", "b", "c"]), &mut stats);
        assert_eq!(stats.inserted, 2);
        let mut stats = ReconStats::default();
        reconcile(&col(&["a", "b", "c"]), &col(&["a"]), &mut stats);
        assert_eq!(stats.removed, 2);
    }

    #[test]
    fn reorder_by_hash_preserves_identity() {
        let mut stats = ReconStats::default();
        reconcile(&col(&["a", "b", "c"]), &col(&["c", "a", "b"]), &mut stats);
        assert_eq!(stats.reordered, 3);
        assert_eq!(stats.inserted, 0);
        assert_eq!(stats.removed, 0);
    }

    #[test]
    fn kind_change_is_replaced() {
        let old = Text::new("x").build();
        let new = col(&["x"]);
        let mut stats = ReconStats::default();
        reconcile(&old, &new, &mut stats);
        assert_eq!(stats.replaced, 1);
    }

    #[test]
    fn unchanged_wide_tree_short_circuits_at_root() {
        // RT-11 acceptance shape: an unchanged 1k-node tree
        // reconciles by root hash equality without recursing.
        let labels: Vec<String> = (0..1000).map(|i| format!("item-{i}")).collect();
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let mut stats = ReconStats::default();
        reconcile(&col(&refs), &col(&refs), &mut stats);
        assert_eq!(stats.visited, 1);
        assert_eq!(stats.unchanged, 1);
    }

    #[test]
    fn safe_area_children_are_reconciled_and_counted() {
        use crate::widgets::SafeArea;
        let old = SafeArea::new(Text::new("a")).build();
        let new = SafeArea::new(col(&["a", "b"])).build();
        let mut stats = ReconStats::default();
        reconcile(&old, &new, &mut stats);
        assert_eq!(
            stats.replaced, 1,
            "SafeArea subtree must be visited: {stats:?}"
        );
        assert_eq!(
            stats.visited, 2,
            "SafeArea child pair must be reconciled: {stats:?}"
        );
        assert_eq!(count_nodes(&new), 4, "SafeArea child nodes must count");
    }

    #[test]
    fn duplicate_live_regions_counted() {
        let region = |name: &str| Text::new(name).build().live_region(name.to_string());
        let old = col(&["x"]);
        let new = Column::new()
            .child(region("dup"))
            .child(region("dup"))
            .build();
        let mut stats = ReconStats::default();
        reconcile(&old, &new, &mut stats);
        assert!(
            stats.duplicates >= 1,
            "duplicate live regions must be reported"
        );
    }
}
