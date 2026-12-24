//! Virtualized list of fixed-height rows.
//!
//! Only the rows of the visible viewport plus `overscan` on
//! each side are built. Scrolling is still managed by the
//! Engine `Scroll` (offset by `ScrollId`, persistent across
//! rebuilds): when it changes, the `Runtime` rebuilds the
//! root when the region is marked as virtualized and this
//! build repopulates the window — unless the new offset is
//! still within the already-built window, in which case it
//! does not rebuild (see Runtime).
//!
//! # Retention (Phase 8.6.1)
//!
//! The keys rows claim when built are stored in
//! `VirtualListState` with their `item_key` (if the consumer
//! supplies `.item_key(..)`) and their last use. At the end
//! of each build the `[StateRetention]` policy is applied:
//!
//! - `VisibleOnly`: only the state of the window built in
//!   this pass survives; it is released when leaving the
//!   viewport.
//! - `KeepVisited` (default, 8.6 compatibility): everything
//!   visited is retained while the list lives.
//! - `Bounded(n)`: like `KeepVisited` but with at most `n`
//!   entries *outside* the built window; the excess is
//!   evicted by LRU (smallest `last_used` first). Keys
//!   claimed in this build are never evicted. An evicted
//!   row reinitializes its state when it returns.
//!
//! Retention is decided at the end of the build (with the
//! window already built) and communicated with
//! `BuildContext::retain`: the GC retains
//! `claimed ∪ retained` from this pass, so eviction frees
//! state in this same build.
//!
//! # Record identity and deletion
//!
//! Keep three things separate: the list identity (its
//! `WidgetKey`), the record identity (`item_key(index)` if
//! supplied), and the row component keys (those the builder
//! claims). To free the state of removed records without
//! scanning every index, the consumer passes
//! `.removed_item_keys([...])` in the build following the
//! removal: retained entries with that `item_key` are
//! dropped and their state is freed in that same pass.
//! Without `item_key`, cleanup is by policy (bounded LRU
//! or when the list unmounts).
//!
//! Viewport height (Phase M03, LAY-16): an explicit
//! `.height(..)` wins. Without it, a flex-weighted list
//! (`flex(1)` or more) takes its measured allotment via
//! the LayoutBuilder constraint pass (fallback: available
//! viewport height on the first build, 320 when unbounded);
//! a non-flex list keeps the historical 320 default.

use std::collections::HashSet;

use super::modifiers::{ViewModifiers, box_modifiers};
use super::state::{BuildContext, StatefulWidget};
use super::{Column, SizedBox, WidgetKey, sized_box, vertical_scroll};
use crate::{ScrollId, View};

/// Retention policy for row state outside the built window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StateRetention {
    /// Only the window built in this pass survives.
    VisibleOnly,
    /// Everything visited is retained while the list lives
    /// (Phase 8.6 behavior).
    #[default]
    KeepVisited,
    /// Like `KeepVisited` but with at most `n` entries outside
    /// the window; the excess is evicted by LRU.
    Bounded(usize),
}

#[derive(Debug, Clone)]
struct RetainedEntry {
    key: WidgetKey,
    item_key: Option<String>,
    last_used: u64,
}

/// Own state of a virtual list.
#[derive(Debug, Clone, Default)]
pub struct VirtualListState {
    retained: Vec<RetainedEntry>,
    tick: u64,
    last_window: (usize, usize),
    last_offset: usize,
}

impl VirtualListState {
    /// Number of retained row keys (including those of the
    /// window built in the last pass).
    pub fn retained_count(&self) -> usize {
        self.retained.len()
    }

    /// Is state retained for this row key?
    pub fn retains(&self, key: &WidgetKey) -> bool {
        self.retained.iter().any(|entry| &entry.key == key)
    }

    /// Last built interval `[first, end)`.
    pub fn last_window(&self) -> (usize, usize) {
        self.last_window
    }

    /// Offset applied in the last build (already clamped).
    pub fn last_offset(&self) -> usize {
        self.last_offset
    }
}

type ItemBuilder = Box<dyn FnMut(usize, &mut BuildContext) -> View>;
type ItemKeyFn = Box<dyn Fn(usize) -> String>;

/// Virtual list of `item_count` rows of `item_height` logical pixels.
pub struct VirtualList {
    key: WidgetKey,
    scroll_id: ScrollId,
    item_count: usize,
    item_height: usize,
    height: Option<usize>,
    overscan: usize,
    inserted_above: usize,
    removed_above: usize,
    retention: StateRetention,
    removed_item_keys: Vec<String>,
    item_key_fn: Option<ItemKeyFn>,
    builder: Option<ItemBuilder>,
    modifiers: ViewModifiers,
}

impl VirtualList {
    pub fn new(key: WidgetKey, scroll_id: ScrollId) -> Self {
        Self {
            key,
            scroll_id,
            item_count: 0,
            item_height: 40,
            height: None,
            overscan: 2,
            inserted_above: 0,
            removed_above: 0,
            retention: StateRetention::KeepVisited,
            removed_item_keys: Vec::new(),
            item_key_fn: None,
            builder: None,
            modifiers: ViewModifiers::default(),
        }
    }

    pub fn item_count(mut self, count: usize) -> Self {
        self.item_count = count;
        self
    }

    /// Fixed height of each row in logical pixels (minimum 1).
    pub fn item_height(mut self, height: usize) -> Self {
        self.item_height = height.max(1);
        self
    }

    /// Explicit viewport height in logical px. Without
    /// it, flex-weighted lists take their measured
    /// allotment (LAY-16) and others default to 320.
    pub fn height(mut self, height: usize) -> Self {
        self.height = Some(height);
        self
    }

    /// Extra rows built on each side of the viewport.
    pub fn overscan(mut self, overscan: usize) -> Self {
        self.overscan = overscan;
        self
    }

    /// Items inserted above the visible window since the last
    /// build (anchoring, ADR-021): the effective offset shifts by
    /// this many rows so the anchor item stays put. Report structural
    /// changes in the build where they happen.
    pub fn inserted_above(mut self, count: usize) -> Self {
        self.inserted_above = count;
        self
    }

    /// Items removed above the visible window since the last build
    /// (anchoring, ADR-021); see `inserted_above`.
    pub fn removed_above(mut self, count: usize) -> Self {
        self.removed_above = count;
        self
    }

    /// Retention policy for states outside the window.
    pub fn retention(mut self, retention: StateRetention) -> Self {
        self.retention = retention;
        self
    }

    /// Stable identity per record: evaluated only for built
    /// rows (never for the `item_count` indices). Allows
    /// dropping states with `removed_item_keys`.
    pub fn item_key(mut self, f: impl Fn(usize) -> String + 'static) -> Self {
        self.item_key_fn = Some(Box::new(f));
        self
    }

    /// Records removed since the last build: their retained
    /// states are dropped in this pass. This is an explicit
    /// consumer contract (no index scanning).
    pub fn removed_item_keys(mut self, keys: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.removed_item_keys = keys.into_iter().map(Into::into).collect();
        self
    }

    /// Lazy row builder: receives the item index and the
    /// context (for stateful rows, the key must be stable
    /// per item).
    pub fn item_builder(
        mut self,
        builder: impl FnMut(usize, &mut BuildContext) -> View + 'static,
    ) -> Self {
        self.builder = Some(Box::new(builder));
        self
    }

    box_modifiers!();

    /// Range `[first, end)` of indices to build for a given
    /// scroll offset (pure, saturating, and clamped at the end).
    pub fn visible_range(&self, offset: usize) -> (usize, usize) {
        visible_range(
            offset,
            self.item_height.max(1),
            self.height.unwrap_or(320),
            self.overscan,
            self.item_count,
        )
    }

    pub fn build(self, ctx: &mut BuildContext) -> View {
        // LAY-16 (Phase M03): explicit height wins; flex
        // lists take their measured allotment through the
        // LayoutBuilder constraint pass (probe key derives
        // deterministically from the list key); everything
        // else keeps the historical 320 default.
        if let Some(height) = self.height {
            return self.build_with_height(ctx, height);
        }
        if self.modifiers.flex_value() == 0 {
            return self.build_with_height(ctx, 320);
        }
        let probe_key = WidgetKey::new(self.key.scope(), format!("{}#viewport", self.key.name()));
        let viewport_h = match ctx.layout_constraints(&probe_key) {
            Some(recorded) => recorded.max_height.unwrap_or(320),
            None => ctx.viewport_constraints().max_height.unwrap_or(320),
        }
        .max(1);
        let probe =
            super::LayoutBuilder::new(probe_key, |_c| crate::column([])).build_with_context(ctx);
        let view = self.build_with_height(ctx, viewport_h);
        Column::new().child(probe).child(view).build()
    }

    fn build_with_height(mut self, ctx: &mut BuildContext, viewport_h: usize) -> View {
        let row_height = self.item_height.max(1);
        let total_height = self.item_count.saturating_mul(row_height);
        // Effective offset: clamped to the valid range for
        // the current content (if item_count shrank, the
        // snapshot may carry a larger offset: the window is
        // computed over the valid offset, with no empty screen).
        let max_offset = total_height.saturating_sub(viewport_h);
        // Anchoring (ADR-021): structural changes above the window
        // shift the effective offset so the anchor item stays put;
        // the stored offset is adjusted at commit by the same delta.
        let adjustment_px =
            (self.inserted_above as i64 - self.removed_above as i64) * row_height as i64;
        let offset = ((ctx.scroll_offset(self.scroll_id) as i64 + adjustment_px)
            .clamp(0, max_offset as i64)) as usize;
        if adjustment_px != 0 {
            ctx.queue_scroll_adjustment(self.scroll_id, (0.0, adjustment_px as f32));
        }

        let _ = ctx.state::<VirtualListState>(&self.key, VirtualListState::default);
        if let Some(state) = ctx.state_mut_existing::<VirtualListState>(&self.key) {
            state.tick += 1;
        }
        let tick = ctx
            .peek_state::<VirtualListState>(&self.key)
            .map(|s| s.tick)
            .unwrap_or(1);

        let (first, end) = visible_range(
            offset,
            row_height,
            viewport_h,
            self.overscan,
            self.item_count,
        );

        // Build only the window, absorbing the new keys
        // claimed by each row.
        let mut rows = Vec::with_capacity(end.saturating_sub(first));
        if let Some(mut builder) = self.builder.take() {
            for index in first..end {
                let before: HashSet<WidgetKey> = ctx.claimed_keys().into_iter().collect();
                let row = builder(index, ctx);
                // The slot is keyed by item so nodes keep their
                // identity while rows enter and leave the window;
                // a row that describes itself keeps its role.
                let name = match self.item_key_fn.as_ref() {
                    Some(item_key) => item_key(index),
                    None => index.to_string(),
                };
                let slot = crate::widgets::SemanticsDesc::new(if row.semantics.is_none() {
                    crate::widgets::AccessibilityRole::ListItem
                } else {
                    crate::widgets::AccessibilityRole::Generic
                })
                .widget_key(WidgetKey::new(
                    self.key.scope().to_string(),
                    format!("{}#row-{name}", self.key.name()),
                ));
                rows.push(
                    SizedBox::new()
                        .height(row_height)
                        .child(row)
                        .build()
                        .semantics(slot),
                );
                let fresh: Vec<WidgetKey> = ctx
                    .claimed_keys()
                    .into_iter()
                    .filter(|claimed| !before.contains(claimed))
                    .collect();
                if !fresh.is_empty() {
                    let item_key = self.item_key_fn.as_ref().map(|f| f(index));
                    if let Some(state) = ctx.state_mut_existing::<VirtualListState>(&self.key) {
                        absorb(&mut state.retained, fresh, item_key, tick);
                    }
                }
            }
            self.builder = Some(builder);
        }

        // Touch retained entries claimed in this pass and
        // apply the policy (protected = claimed now).
        let claimed: HashSet<WidgetKey> = ctx.claimed_keys().into_iter().collect();
        let removed: HashSet<&str> = self.removed_item_keys.iter().map(String::as_str).collect();
        if let Some(state) = ctx.state_mut_existing::<VirtualListState>(&self.key) {
            for entry in &mut state.retained {
                if claimed.contains(&entry.key) {
                    entry.last_used = tick;
                }
            }
            if !removed.is_empty() {
                state.retained.retain(|entry| {
                    entry
                        .item_key
                        .as_deref()
                        .is_none_or(|k| !removed.contains(k))
                });
            }
            match self.retention {
                StateRetention::VisibleOnly => {
                    state.retained.retain(|entry| claimed.contains(&entry.key));
                }
                StateRetention::KeepVisited => {}
                StateRetention::Bounded(max_outside) => {
                    evict_lru(&mut state.retained, &claimed, max_outside);
                }
            }
            state.last_window = (first, end);
            state.last_offset = offset;
        }

        // Register the window so the Runtime can avoid
        // rebuilding when the offset does not change it.
        ctx.set_virtual_window(
            self.scroll_id,
            crate::widgets::VirtualWindow {
                first,
                end,
                row_height,
                viewport_height: viewport_h,
                overscan: self.overscan,
                item_count: self.item_count,
            },
        );
        // Retain, for the GC, the entries the policy keeps.
        if let Some(state) = ctx.peek_state::<VirtualListState>(&self.key) {
            let keys: Vec<WidgetKey> = state.retained.iter().map(|e| e.key.clone()).collect();
            for retained_key in &keys {
                ctx.retain(retained_key);
            }
        }

        let top_padding = first.saturating_mul(row_height);
        let bottom_padding = self
            .item_count
            .saturating_sub(end)
            .saturating_mul(row_height);
        let mut content = Column::new().stretch();
        if top_padding > 0 {
            content = content.child(sized_box(None, Some(top_padding), None));
        }
        content = content.children(rows);
        if bottom_padding > 0 {
            content = content.child(sized_box(None, Some(bottom_padding), None));
        }
        let scrolled = vertical_scroll(self.scroll_id, content.build()).mark_virtualized();
        let view = SizedBox::new()
            .height(viewport_h)
            .child(scrolled)
            .build()
            .semantics(crate::widgets::SemanticsDesc::new(
                crate::widgets::AccessibilityRole::List,
            ));
        self.modifiers.apply(view)
    }
}

fn absorb(
    retained: &mut Vec<RetainedEntry>,
    fresh: Vec<WidgetKey>,
    item_key: Option<String>,
    tick: u64,
) {
    for key in fresh {
        if let Some(existing) = retained.iter_mut().find(|e| e.key == key) {
            existing.last_used = tick;
            if existing.item_key.is_none() {
                existing.item_key = item_key.clone();
            }
        } else {
            retained.push(RetainedEntry {
                key,
                item_key: item_key.clone(),
                last_used: tick,
            });
        }
    }
}

/// Evicts entries outside `claimed` beyond `max_outside`
/// by LRU (smallest `last_used` first; ties broken by insertion order).
fn evict_lru(retained: &mut Vec<RetainedEntry>, claimed: &HashSet<WidgetKey>, max_outside: usize) {
    let outside: Vec<usize> = retained
        .iter()
        .enumerate()
        .filter(|(_, entry)| !claimed.contains(&entry.key))
        .map(|(index, _)| index)
        .collect();
    if outside.len() <= max_outside {
        return;
    }
    let mut excess: Vec<usize> = outside;
    excess.sort_by_key(|&index| retained[index].last_used);
    let evict_count = excess.len() - max_outside;
    let evict: HashSet<usize> = excess.into_iter().take(evict_count).collect();
    let mut index = 0usize;
    retained.retain(|_| {
        let keep = !evict.contains(&index);
        index += 1;
        keep
    });
}

impl StatefulWidget for VirtualList {
    type State = VirtualListState;

    fn key(&self) -> &WidgetKey {
        &self.key
    }

    fn initial_state(&self) -> VirtualListState {
        VirtualListState::default()
    }

    fn build(self, ctx: &mut BuildContext) -> View {
        VirtualList::build(self, ctx)
    }
}

/// Built window registered in the context so the `Runtime`
/// can decide whether a scroll needs a rebuild.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtualWindow {
    pub first: usize,
    pub end: usize,
    pub row_height: usize,
    pub viewport_height: usize,
    pub overscan: usize,
    pub item_count: usize,
}

/// Window `[first, end)` for a given offset.
pub fn visible_range(
    offset: usize,
    row_height: usize,
    viewport_height: usize,
    overscan: usize,
    item_count: usize,
) -> (usize, usize) {
    let row_height = row_height.max(1);
    let viewport_height = viewport_height.max(1);
    // Clamp to this list's maximum valid offset.
    let max_offset = item_count
        .saturating_mul(row_height)
        .saturating_sub(viewport_height);
    let offset = offset.min(max_offset);
    let first_visible = offset / row_height;
    let last_visible_exclusive = offset.saturating_add(viewport_height).div_ceil(row_height);
    let first = first_visible.saturating_sub(overscan).min(item_count);
    let end = last_visible_exclusive
        .saturating_add(overscan)
        .min(item_count);
    (first, end.max(first))
}
