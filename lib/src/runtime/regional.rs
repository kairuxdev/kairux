//! Granular rebuild planner (M04.3, ADR-008): dirty reactive identities
//! are mapped to the retained boundaries that observed them, those
//! factories rerun against the shared store, and each successful region
//! replaces its subtree and registry entries transactionally. Anything
//! the planner cannot prove safe falls back to the forced root rebuild
//! with a recorded reason; root executions are never counted as regional.

use super::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

enum RegionalOutcome {
    Done,
    Fallback,
}

enum Plan {
    Targets {
        targets: Vec<WidgetKey>,
        coalesced: u64,
    },
    Fallback(&'static str),
}

enum RegionalFailure {
    /// The staged build failed validation; the forced root rebuild
    /// either surfaces the same error or succeeds in root context.
    Build,
    Unsupported,
    DuplicateBinding,
}

/// Snapshots shared by every target of one regional plan, taken before
/// the store is taken out (retained-state counts stay truthful).
struct RegionalShared {
    diagnostics: DiagnosticsInfo,
    scroll_offsets: HashMap<crate::ScrollId, usize>,
    focused: Option<WidgetKey>,
    hovered: Option<ButtonId>,
    pressed: Option<ButtonId>,
    focused_button: Option<ButtonId>,
    hover_age: Duration,
    dirty_snapshot: Arc<HashSet<usize>>,
    previous_detectors: std::collections::HashMap<WidgetKey, u64>,
    scroll_metrics: std::collections::HashMap<crate::ScrollId, crate::widgets::ScrollMetrics>,
}

impl<A: Application> Runtime<A> {
    /// Application root build executions (actual `build_with_context`
    /// calls, including failed passes), M04.3 metrics.
    pub fn root_build_executions(&self) -> u64 {
        self.root_build_executions
    }

    /// Regional factory executions attempted by the planner.
    pub fn regional_build_executions(&self) -> u64 {
        self.regional_build_executions
    }

    /// Root fallbacks recorded while retained regions exist.
    pub fn root_fallback_count(&self) -> u64 {
        self.root_fallbacks
    }

    /// Most recent recorded root fallback reason.
    pub fn last_root_fallback_reason(&self) -> Option<&str> {
        self.last_root_fallback_reason.as_deref()
    }

    /// Active retained component boundaries.
    pub fn retained_factory_count(&self) -> usize {
        self.retained_regions.len()
    }

    /// Active subscriptions owned by retained boundaries.
    pub fn regional_subscription_count(&self) -> usize {
        self.signal_subscriptions
            .iter()
            .filter(|subscription| subscription.owner.is_some())
            .count()
    }

    /// Duration of the last build (root passes or regional plan sum).
    pub fn last_build_duration(&self) -> Duration {
        self.last_build_duration
    }

    /// Planned entry point used by flush and click-triggered rebuilds.
    /// Viewport, keyboard and explicit `rebuild()` paths call the forced
    /// root rebuild directly (their context changed by definition).
    pub(super) fn rebuild_root(&mut self) -> Result<(), StateError> {
        match self.try_regional_rebuild() {
            RegionalOutcome::Done => Ok(()),
            RegionalOutcome::Fallback => self.rebuild_root_forced(),
        }
    }

    fn record_fallback(&mut self, reason: &'static str) {
        if !self.retained_regions.is_empty() {
            self.root_fallbacks += 1;
            self.last_root_fallback_reason = Some(reason.to_string());
        }
    }

    fn restore_dirty(&self, snapshot: &HashSet<usize>) {
        self.dirty_signals
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .extend(snapshot.iter().copied());
    }

    /// Registered ancestors of `key`, rootmost first (cycle-guarded).
    fn ancestors_of(&self, key: &WidgetKey) -> Vec<WidgetKey> {
        let mut chain = Vec::new();
        let mut seen = HashSet::from([key.clone()]);
        let mut cursor = self
            .retained_regions
            .get(key)
            .and_then(|region| region.parent.clone());
        while let Some(parent) = cursor {
            if !seen.insert(parent.clone()) {
                break;
            }
            cursor = self
                .retained_regions
                .get(&parent)
                .and_then(|region| region.parent.clone());
            chain.push(parent);
        }
        chain.reverse();
        chain
    }

    fn depth_of(&self, key: &WidgetKey) -> usize {
        self.ancestors_of(key).len()
    }

    /// `key` plus every registered descendant (parent-link closure).
    fn descendants_including(&self, key: &WidgetKey) -> HashSet<WidgetKey> {
        let mut out = HashSet::from([key.clone()]);
        let mut frontier = vec![key.clone()];
        while let Some(parent) = frontier.pop() {
            for (candidate, region) in &self.retained_regions {
                if region.parent.as_ref() == Some(&parent) && out.insert(candidate.clone()) {
                    frontier.push(candidate.clone());
                }
            }
        }
        out
    }

    fn plan_regional(&self, dirty: &HashSet<usize>) -> Plan {
        if self.retained_regions.is_empty() {
            return Plan::Fallback("no-retained-regions");
        }
        if self.has_layout_builders {
            return Plan::Fallback("layout-builders-present");
        }
        let mut assignments = 0u64;
        let mut targets: HashSet<WidgetKey> = HashSet::new();
        for identity in dirty {
            let Some(owners) = self.dependency_owners.get(identity) else {
                return Plan::Fallback("unowned-dependency");
            };
            if owners.is_empty() {
                return Plan::Fallback("unowned-dependency");
            }
            if owners.contains(&None) {
                return Plan::Fallback("root-dependency");
            }
            assignments += owners.len() as u64;
            for owner in owners.iter().flatten() {
                targets.insert(owner.clone());
            }
        }
        // Deterministic order: shallowest first, then key order.
        let mut sorted: Vec<WidgetKey> = targets.into_iter().collect();
        sorted.sort_by(|a, b| {
            self.depth_of(a)
                .cmp(&self.depth_of(b))
                .then_with(|| a.scope().cmp(b.scope()))
                .then_with(|| a.name().cmp(b.name()))
        });
        let mut kept: Vec<WidgetKey> = Vec::new();
        for target in sorted {
            if kept
                .iter()
                .any(|ancestor| self.ancestors_of(&target).contains(ancestor))
            {
                continue; // absorbed by the ancestor's rebuild
            }
            // Pre-checks: a single unsafe target falls the whole plan back
            // before any factory executes.
            let removed = self.descendants_including(&target);
            if let Some(reason) = self.region_target_blocker(&target, &removed) {
                return Plan::Fallback(reason);
            }
            kept.push(target);
        }
        let coalesced = assignments.saturating_sub(kept.len() as u64);
        Plan::Targets {
            targets: kept,
            coalesced,
        }
    }

    /// Why `target` (with its descendant closure `removed`)
    /// cannot be rebuilt regionally right now, if so. Shared
    /// by the reactive planner and the animation planner
    /// (M08.2) so both apply identical safety checks.
    fn region_target_blocker(
        &self,
        target: &WidgetKey,
        removed: &HashSet<WidgetKey>,
    ) -> Option<&'static str> {
        if !self.retained_regions.contains_key(target) {
            return Some("missing-boundary");
        }
        let path = self.retained_paths.get(target)?;
        if removed
            .iter()
            .any(|key| self.retained_regions[key].features.blocks_regional())
        {
            return Some("unsupported-feature");
        }
        let subtree = self.root.node_at(path)?;
        if !subtree.retained_boundaries.contains(target) {
            return Some("missing-boundary");
        }
        if self
            .live_layouts
            .keys()
            .any(|name| subtree.contains_live_region(name))
        {
            return Some("live-region");
        }
        if self
            .live_text
            .iter()
            .any(|(before, _)| subtree.count_live_text(before) > 0)
        {
            return Some("live-text");
        }
        if let Some(focused) = self.focus.focused()
            && removed
                .iter()
                .any(|key| self.retained_regions[key].claimed.contains(focused))
        {
            return Some("focused-claim");
        }
        None
    }

    /// Validates and orders animation-driven targets
    /// (M08.2): shallowest first (ancestors absorb
    /// descendants), every target viable.
    fn animation_targets(&self, requested: Vec<WidgetKey>) -> Result<Vec<WidgetKey>, &'static str> {
        let mut sorted: Vec<WidgetKey> = requested;
        sorted.sort_by(|a, b| {
            self.depth_of(a)
                .cmp(&self.depth_of(b))
                .then_with(|| a.scope().cmp(b.scope()))
                .then_with(|| a.name().cmp(b.name()))
        });
        sorted.dedup();
        let mut kept: Vec<WidgetKey> = Vec::new();
        for target in sorted {
            if kept
                .iter()
                .any(|ancestor| self.ancestors_of(&target).contains(ancestor))
            {
                continue;
            }
            let removed = self.descendants_including(&target);
            if let Some(reason) = self.region_target_blocker(&target, &removed) {
                return Err(reason);
            }
            kept.push(target);
        }
        Ok(kept)
    }

    fn try_regional_rebuild(&mut self) -> RegionalOutcome {
        // Mirror the forced path's stale-hover drop before snapshotting.
        if let Some(hovered) = self.hovered_button
            && !self.frame.has_button(hovered)
        {
            self.hovered_button = None;
            self.hover_since = None;
            self.hover_tooltip_announced = None;
        }
        // Bounded planner rounds (like root passes): invalidations raised
        // while a factory executes replan within this rebuild; after the
        // bound the live dirty set and pending epoch carry them to the
        // next flush instead of looping inside one call.
        let mut total = Duration::ZERO;
        let mut executed_any = false;
        for _round in 0..3 {
            let dirty_snapshot: Arc<HashSet<usize>> = Arc::new(std::mem::take(
                &mut *self
                    .dirty_signals
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            ));
            if dirty_snapshot.is_empty() && self.pending_animation_regions.is_empty() {
                // Nothing reactive is dirty. Only a planner round that
                // already rebuilt counts as done; otherwise this rebuild
                // was requested by a click or flush with non-reactive
                // causes and belongs to the forced root path.
                if executed_any {
                    self.last_build_duration = total;
                    return RegionalOutcome::Done;
                }
                return RegionalOutcome::Fallback;
            }
            let (targets, coalesced) = if dirty_snapshot.is_empty() {
                // Animation-driven rebuild (M08.2): the tick
                // queued regions whose claimed controllers
                // changed. Any blocker falls back to the
                // forced root path (correctness first).
                let requested = std::mem::take(&mut self.pending_animation_regions);
                match self.animation_targets(requested) {
                    Ok(targets) => (targets, 0),
                    Err(reason) => {
                        self.record_fallback(reason);
                        return RegionalOutcome::Fallback;
                    }
                }
            } else {
                match self.plan_regional(&dirty_snapshot) {
                    Plan::Fallback(reason) => {
                        self.record_fallback(reason);
                        self.restore_dirty(&dirty_snapshot);
                        self.pending_animation_regions.clear();
                        return RegionalOutcome::Fallback;
                    }
                    Plan::Targets { targets, coalesced } => (targets, coalesced),
                }
            };
            self.invalidated_boundaries += targets.len() as u64;
            self.coalesced_rebuild_requests += coalesced;
            // Snapshots before the store is taken out (truthful retained counts).
            let (hovered, pressed, focused_button, hover_age) =
                self.pointer_snapshot_with(&self.focus.clone());
            let shared = RegionalShared {
                diagnostics: self.diagnostics_snapshot(),
                scroll_offsets: self.frame.scroll_offsets_snapshot(),
                focused: self.focus.focused().cloned(),
                hovered,
                pressed,
                focused_button,
                hover_age,
                dirty_snapshot: dirty_snapshot.clone(),
                previous_detectors: self
                    .detectors
                    .iter()
                    .map(|(key, registration)| (key.clone(), registration.incarnation))
                    .collect(),
                scroll_metrics: self.scroll_metrics_map(),
            };
            let mut store = std::mem::take(&mut self.store);
            let mut round_failed = false;
            for target in &targets {
                match self.rebuild_one_region(&mut store, target, &shared) {
                    Ok(elapsed) => total += elapsed,
                    Err(failure) => {
                        let reason = match failure {
                            RegionalFailure::Build => "regional-build-failed",
                            RegionalFailure::Unsupported => "unsupported-feature",
                            RegionalFailure::DuplicateBinding => "duplicate-binding",
                        };
                        self.record_fallback(reason);
                        self.restore_dirty(&dirty_snapshot);
                        round_failed = true;
                        break;
                    }
                }
            }
            self.store = store;
            if round_failed {
                return RegionalOutcome::Fallback;
            }
            executed_any = true;
            let still_dirty = !self
                .dirty_signals
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .is_empty();
            if !still_dirty {
                break;
            }
        }
        self.last_build_duration = total;
        RegionalOutcome::Done
    }

    fn rebuild_one_region(
        &mut self,
        store: &mut StateStore,
        target: &WidgetKey,
        shared: &RegionalShared,
    ) -> Result<Duration, RegionalFailure> {
        let region = self
            .retained_regions
            .get(target)
            .cloned()
            .ok_or(RegionalFailure::Unsupported)?;
        let ancestors = self.ancestors_of(target);
        let removed = self.descendants_including(target);
        let pre_live: HashSet<usize> = self
            .dirty_signals
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();

        let mut ctx = BuildContext::new(store);
        ctx.set_theme(region.theme.clone());
        ctx.set_locale(region.locale.clone());
        if let Some(services) = &region.services {
            ctx.set_services(services.clone());
        }
        ctx.set_scoped_services(region.scoped_services.clone());
        ctx.set_overlay_depth(region.overlay_depth);
        ctx.set_pending_arc(self.pending.clone());
        ctx.set_dirty_shared(self.dirty_signals.clone(), shared.dirty_snapshot.clone());
        ctx.set_task_hub(self.hub.clone());
        ctx.set_diagnostics(shared.diagnostics.clone());
        ctx.set_scroll_offsets(shared.scroll_offsets.clone());
        ctx.set_focused_snapshot(shared.focused.clone());
        ctx.set_inspector_snapshot_cache(self.last_inspector_snapshot.clone());
        ctx.set_overflow_reports(self.frame.overflow_reports().to_vec());
        ctx.set_runtime_snapshot_cache(self.last_runtime_snapshot.clone());
        ctx.set_pointer_snapshot(
            shared.hovered,
            shared.pressed,
            shared.focused_button,
            shared.hover_age,
        );
        ctx.set_builder_constraints(self.builder_constraints.clone());
        ctx.set_previous_detectors(shared.previous_detectors.clone());
        ctx.set_scroll_metrics_snapshot(shared.scroll_metrics.clone());

        self.regional_build_executions += 1;
        self.built_since_render = true;
        let started = Instant::now();
        let mut view = ctx.execute_retained(target, &ancestors, &region.factory);
        let mut outcome = ctx.finish(&view).map_err(|_| RegionalFailure::Build)?;
        self.last_interaction_warnings = outcome.interaction_warnings;
        let elapsed = started.elapsed();

        // Post-checks run before any committed registry changes.
        if outcome
            .features_by_owner
            .values()
            .any(|features| features.blocks_regional())
        {
            store.rollback_insertions(std::mem::take(&mut outcome.inserted));
            return Err(RegionalFailure::Unsupported);
        }
        let surviving_ids: HashSet<ButtonId> = self
            .bindings
            .iter()
            .filter(|binding| binding.owner.as_ref().is_none_or(|o| !removed.contains(o)))
            .map(|binding| binding.id())
            .chain(
                self.pointer_bindings
                    .iter()
                    .filter(|binding| binding.owner.as_ref().is_none_or(|o| !removed.contains(o)))
                    .map(|binding| binding.id()),
            )
            .collect();
        let staged_ids: HashSet<ButtonId> = outcome
            .bindings
            .iter()
            .map(|binding| binding.id())
            .chain(outcome.pointer_bindings.iter().map(|binding| binding.id()))
            .collect();
        if staged_ids.intersection(&surviving_ids).next().is_some() {
            store.rollback_insertions(std::mem::take(&mut outcome.inserted));
            return Err(RegionalFailure::DuplicateBinding);
        }
        let nested_regions = regions_from_outcome(&outcome);

        // Swap the subtree first: a shape mismatch aborts before commit.
        let path = self
            .retained_paths
            .get(target)
            .cloned()
            .ok_or(RegionalFailure::Unsupported)?;
        let ancestor_keys: HashSet<WidgetKey> = ancestors.iter().cloned().collect();
        {
            let Some(node) = self.root.node_at_mut(&path) else {
                store.rollback_insertions(std::mem::take(&mut outcome.inserted));
                return Err(RegionalFailure::Unsupported);
            };
            if !node.retained_boundaries.contains(target) {
                store.rollback_insertions(std::mem::take(&mut outcome.inserted));
                return Err(RegionalFailure::Unsupported);
            }
            // Preserve markers of ancestors sharing this root node; the
            // target marker and any re-registered descendants are on the
            // new subtree already.
            for marker in node.retained_boundaries.clone() {
                if (marker == *target || ancestor_keys.contains(&marker))
                    && !view.retained_boundaries.contains(&marker)
                {
                    view.retained_boundaries.push(marker);
                }
            }
            *node = view;
        }

        // Hover target removed by this region: drop it before registries move.
        let staged_binding_ids = staged_ids;
        if let Some(hovered) = self.hovered_button {
            let was_owned = self.bindings.iter().any(|binding| {
                binding.id() == hovered
                    && binding
                        .owner
                        .as_ref()
                        .is_some_and(|owner| removed.contains(owner))
            });
            if was_owned && !staged_binding_ids.contains(&hovered) {
                self.hovered_button = None;
                self.hover_since = None;
                self.hover_tooltip_announced = None;
            }
        }

        // State retention: recompute the global set without any global GC
        // from this region alone; unrelated claims survive untouched.
        let mut new_claims = self.root_claimed.clone();
        for (key, existing) in &self.retained_regions {
            if !removed.contains(key) {
                new_claims.extend(existing.claimed.iter().cloned());
            }
        }
        for set in outcome.claimed_by_owner.values() {
            new_claims.extend(set.iter().cloned());
        }
        for suffix in &outcome.retention_scope_suffixes {
            if !self.route_retention_suffixes.contains(suffix) {
                self.route_retention_suffixes.push(suffix.clone());
            }
        }
        store.retain_present(&new_claims, &self.route_retention_suffixes);
        for (scroll_id, delta) in &outcome.scroll_adjustments {
            let current = self.frame.scroll_state(*scroll_id).position;
            self.frame
                .set_scroll_position(*scroll_id, (current.0 + delta.0, current.1 + delta.1));
        }

        let removed_sites: HashSet<WidgetKey> = removed
            .iter()
            .flat_map(|key| {
                self.retained_regions
                    .get(key)
                    .map(|existing| existing.callback_sites.keys().cloned())
                    .unwrap_or_default()
            })
            .collect();
        store.merge_events_regional(std::mem::take(&mut outcome.events), &removed_sites);

        for key in &removed {
            if let Some(existing) = self.retained_regions.get(key) {
                for animation_key in &existing.animation_keys {
                    self.animation_registry.remove(animation_key);
                }
            }
        }
        for (key, controller, _) in &outcome.animation_handles {
            self.animation_registry
                .insert(key.clone(), controller.clone());
        }

        self.bindings
            .retain(|binding| binding.owner.as_ref().is_none_or(|o| !removed.contains(o)));
        self.bindings.append(&mut outcome.bindings);
        self.pointer_bindings
            .retain(|binding| binding.owner.as_ref().is_none_or(|o| !removed.contains(o)));
        self.pointer_bindings.append(&mut outcome.pointer_bindings);
        self.text_bindings
            .retain(|binding| binding.owner.as_ref().is_none_or(|o| !removed.contains(o)));
        self.text_bindings.append(&mut outcome.text_bindings);
        self.back_bindings
            .retain(|binding| binding.owner.as_ref().is_none_or(|o| !removed.contains(o)));
        self.back_bindings.append(&mut outcome.back_bindings);
        self.key_bindings
            .retain(|binding| binding.owner.as_ref().is_none_or(|o| !removed.contains(o)));
        self.key_bindings.append(&mut outcome.key_bindings);
        self.value_bindings
            .retain(|binding| binding.owner.as_ref().is_none_or(|o| !removed.contains(o)));
        self.value_bindings.append(&mut outcome.value_bindings);
        self.cursors
            .retain(|(_, _, owner)| owner.as_ref().is_none_or(|o| !removed.contains(o)));
        self.cursors.append(&mut outcome.cursors);
        self.tooltip_anchors
            .retain(|(_, owner)| owner.as_ref().is_none_or(|o| !removed.contains(o)));
        self.tooltip_anchors.append(&mut outcome.tooltip_anchors);
        self.signal_subscriptions.retain(|subscription| {
            subscription
                .owner
                .as_ref()
                .is_none_or(|o| !removed.contains(o))
        });
        self.signal_subscriptions
            .append(&mut outcome.signal_subscriptions);
        self.gesture_bindings
            .retain(|binding| binding.owner.as_ref().is_none_or(|o| !removed.contains(o)));
        self.gesture_bindings.append(&mut outcome.gesture_bindings);
        self.scroll_controllers
            .retain(|_, (_, owner)| owner.as_ref().is_none_or(|o| !removed.contains(o)));
        for (id, inner, owner) in &outcome.scroll_controllers {
            self.scroll_controllers
                .insert(*id, (inner.clone(), owner.clone()));
        }
        self.install_scroll_wake();
        self.detectors.retain(|_, registration| {
            registration
                .owner
                .as_ref()
                .is_none_or(|o| !removed.contains(o))
        });
        for registration in &outcome.detectors {
            self.detectors
                .insert(registration.key.clone(), registration.clone());
        }

        for key in &removed {
            self.retained_regions.remove(key);
        }
        let mut updated = region;
        updated.claimed = outcome
            .claimed_by_owner
            .get(&Some(target.clone()))
            .cloned()
            .unwrap_or_default();
        updated.callback_sites = outcome
            .callback_sites_by_owner
            .get(&Some(target.clone()))
            .cloned()
            .unwrap_or_default();
        updated.features = outcome
            .features_by_owner
            .get(&Some(target.clone()))
            .copied()
            .unwrap_or_default();
        updated.animation_keys = outcome
            .animation_handles
            .iter()
            .filter(|(_, _, owner)| *owner == Some(target.clone()))
            .map(|(key, _, _)| key.clone())
            .collect();
        self.retained_regions.insert(target.clone(), updated);
        self.retained_regions.extend(nested_regions);

        for owners in self.dependency_owners.values_mut() {
            owners.retain(|owner| owner.as_ref().is_none_or(|key| !removed.contains(key)));
        }
        self.dependency_owners
            .retain(|_, owners| !owners.is_empty());
        for (identity, owner) in &outcome.observed_owners {
            self.dependency_owners
                .entry(*identity)
                .or_default()
                .insert(owner.clone());
        }
        self.last_observed = outcome.observed.clone();

        let (paths, _) = self.root.retained_paths();
        self.retained_paths = paths;

        // Identities dirtied before this execution and observed by it are
        // consumed; identities arriving during execution stay live.
        let observed_now: HashSet<usize> = outcome.observed.iter().copied().collect();
        self.dirty_signals
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|identity| !(pre_live.contains(identity) && observed_now.contains(identity)));

        self.rebuilt_boundaries += 1;
        if let Some(enabled) = outcome.inspector_enabled {
            self.frame.set_inspector_enabled(enabled);
        }
        self.refresh_inspector_snapshot();
        if let Some(enabled) = outcome.runtime_inspection_enabled {
            self.runtime_inspection_enabled = enabled;
        }
        self.refresh_runtime_snapshot();
        Ok(elapsed)
    }
}
