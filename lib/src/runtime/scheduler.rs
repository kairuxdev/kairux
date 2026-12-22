//! Temporal frame scheduling.
//!
//! The scheduler only tracks monotonic time (`Instant`): it does not
//! read the system clock in its logic except at the public
//! entry points of `Runtime` that record that a frame
//! has just been executed. Tests inject controlled
//! instants, with no sleeps and no dependence on the machine.
//!
//! It is not VSync synchronization: it is a target
//! timer interval. The actual physical refresh of each display is still
//! decided by the buffer presented by the host.

use std::time::{Duration, Instant};

use super::*;

/// Result of `Application::tick`: separates "the interface changed"
/// from "the animation is still active", because they are not the same thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TickOutcome {
    /// The visual state of the application changed on this tick.
    pub changed: bool,
    /// Temporal work (an animation) is still pending and the
    /// host must schedule another tick.
    pub needs_next_frame: bool,
}

impl TickOutcome {
    pub const fn new(changed: bool, needs_next_frame: bool) -> Self {
        Self {
            changed,
            needs_next_frame,
        }
    }
}

/// Result of `Runtime::tick` for this call: separates
/// rebuild from rendering (like `EventOutcome`), plus
/// whether frame time is still needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameOutcome {
    /// A render was executed (a `flush` with work).
    pub rendered: bool,
    /// The `flush` rebuilt the root. It is only `true` together with
    /// `rendered`: otherwise there is no hidden rebuild.
    pub rebuilt: bool,
    /// Temporal work is still pending.
    pub needs_next_frame: bool,
}

impl FrameOutcome {
    pub const fn new(rendered: bool, rebuilt: bool, needs_next_frame: bool) -> Self {
        Self {
            rendered,
            rebuilt,
            needs_next_frame,
        }
    }
}

/// Target frame cadence and time references.
///
/// It does not duplicate invalidation: the Runtime remains the sole
/// source of truth for pending work; the scheduler
/// only knows when the next frame is due and whether the
/// application declared temporal activity.
#[derive(Debug, Clone)]
pub struct FrameScheduler {
    interval: Duration,
    explicit_interval: bool,
    /// Next due time on the absolute grid anchored to the
    /// first frame. Recording a frame advances from the
    /// scheduled due time (not from the actual render
    /// instant), so residual time between ticks and the
    /// interval is neither lost nor allowed to accumulate drift.
    next_frame_at: Option<Instant>,
    last_tick_at: Option<Instant>,
    animation_active: bool,
    reference_stale: bool,
}

impl Default for FrameScheduler {
    fn default() -> Self {
        Self::new(Duration::from_secs(1) / 60)
    }
}

impl FrameScheduler {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval: Self::valid_interval(interval),
            explicit_interval: false,
            next_frame_at: None,
            last_tick_at: None,
            animation_active: false,
            reference_stale: false,
        }
    }

    pub fn interval(&self) -> Duration {
        self.interval
    }

    pub fn set_interval(&mut self, interval: Duration) {
        self.explicit_interval = true;
        self.update_interval(interval);
    }

    fn valid_interval(interval: Duration) -> Duration {
        if interval.is_zero() {
            Duration::from_secs(1) / 60
        } else {
            interval
        }
    }

    fn update_interval(&mut self, interval: Duration) {
        let interval = Self::valid_interval(interval);
        if self.interval != interval {
            self.interval = interval;
            // A new cadence starts a fresh grid at the next frame.
            self.next_frame_at = None;
        }
    }

    fn set_display_interval(&mut self, interval: Option<Duration>) {
        if !self.explicit_interval {
            self.update_interval(interval.unwrap_or(Duration::from_secs(1) / 60));
        }
    }

    pub fn animation_active(&self) -> bool {
        self.animation_active
    }

    pub fn set_animation_active(&mut self, active: bool) {
        self.animation_active = active;
    }

    /// Marks the time reference as stale: the next
    /// `begin_tick` will return zero duration instead of including
    /// suspended time (no jumps on resume).
    pub fn suspend(&mut self) {
        self.reference_stale = true;
    }

    /// Resets the time reference to `now` (ticks while suspended).
    pub fn reset_reference(&mut self, now: Instant) {
        self.last_tick_at = Some(now);
        self.reference_stale = false;
    }

    /// Records that a frame was executed at `now`. It also
    /// resets the tick reference: an animation that
    /// has just started (e.g. on the click that just
    /// rendered) must not suddenly receive all the time
    /// the host spent blocked without frames.
    ///
    /// The next due time advances from the scheduled one in
    /// interval steps until it lies in the future: missed
    /// slots are skipped (there is never a burst of catch-up
    /// frames) and the residual is preserved, so
    /// ticks every 16 ms at 60 Hz (16.67 ms) yield one frame per
    /// tick, discarding only the first incomplete tick, instead
    /// of losing half the cadence.
    pub fn note_frame(&mut self, now: Instant) {
        self.last_tick_at = Some(now);
        self.next_frame_at = Some(match self.next_frame_at {
            None => now.checked_add(self.interval).unwrap_or(now),
            Some(due) if due <= now => {
                // Preserve the original grid in constant time, even after
                // hours of inactivity or a suspended host.
                let remainder = now.duration_since(due).as_nanos() % self.interval.as_nanos();
                let remaining = self.interval.as_nanos() - remainder;
                let step = Duration::new(
                    (remaining / 1_000_000_000) as u64,
                    (remaining % 1_000_000_000) as u32,
                );
                now.checked_add(step).unwrap_or(now)
            }
            Some(due) => due,
        });
    }

    /// Duration since the previous tick, and new reference.
    /// The first call (or the first after a suspension with no
    /// intervening ticks) returns zero.
    pub fn begin_tick(&mut self, now: Instant) -> Duration {
        if self.reference_stale {
            self.reference_stale = false;
            self.last_tick_at = Some(now);
            return Duration::ZERO;
        }
        let elapsed = match self.last_tick_at {
            Some(last) => now.saturating_duration_since(last),
            None => Duration::ZERO,
        };
        self.last_tick_at = Some(now);
        elapsed
    }

    /// Is a frame due at `now` according to the interval?
    /// With no previous frame, one is always due.
    pub fn is_due(&self, now: Instant) -> bool {
        match self.next_frame_at {
            None => true,
            Some(due) => now >= due,
        }
    }

    /// Time remaining until the next due frame.
    pub fn time_until_due(&self, now: Instant) -> Duration {
        match self.next_frame_at {
            None => Duration::ZERO,
            Some(due) => due.saturating_duration_since(now),
        }
    }
}

/// Runtime scheduling entry points (ARQ-02 extraction):
/// flush, frame pacing, tick and app update.
impl<A: Application> Runtime<A> {
    /// Applies the pending invalidation, at most once:
    /// `None` does nothing, `Paint` renders, `Rebuild`
    /// rebuilds and renders. If rendering fails, the
    /// invalidation is kept for a later `flush` (in the
    /// `Rebuild` case the already-rebuilt root is rebuilt
    /// again on retry).
    pub fn flush(&mut self) -> io::Result<()> {
        if self.lifecycle == LifecycleState::Suspended {
            // Suspended: never renders and never drops pending work.
            return Ok(());
        }
        self.ensure_active("apply invalidations")?;
        let _ = self.flush_inner(None)?;
        Ok(())
    }

    /// Like `flush`, recording the frame at `at` when it renders.
    /// Returns `(rendered, rebuilt)` sampled inside the flush
    /// after the async drain (RT-18): a completion drained here
    /// that merges `Rebuild` counts as rebuilt even when the
    /// pending rank was only `Paint` before the drain.
    fn flush_inner(&mut self, at: Option<Instant>) -> io::Result<(bool, bool)> {
        // GST-06: builds snapshot hover age against the runtime
        // clock, so a flush after idle must observe the current
        // instant instead of the last dispatch/tick hint.
        self.advance_runtime_clock(at.unwrap_or_else(Instant::now));
        self.drain_async();
        // Snapshot after draining: merges from completions
        // are part of this flush's work; merges during the
        // rebuild/render below bump the epoch and survive
        // (RT-01) instead of being erased by the clear.
        let epoch = self.pending_epoch();
        match self.pending_now() {
            Invalidation::None => Ok((false, false)),
            Invalidation::Paint => {
                self.render_at(at)?;
                self.clear_pending(epoch);
                Ok((true, false))
            }
            Invalidation::Rebuild => {
                self.rebuild_root().map_err(state_io)?;
                self.render_at(at)?;
                self.clear_pending(epoch);
                Ok((true, true))
            }
        }
    }

    /// Current temporal scheduler.
    pub fn scheduler(&self) -> &FrameScheduler {
        &self.scheduler
    }

    /// Target frame cadence (e.g. 30, 60, 90, 120 Hz;
    /// any value in 1..=1000). It does not claim synchronization
    /// with the physical refresh: it is a timer interval.
    pub fn set_target_frame_rate(&mut self, hz: u32) -> io::Result<()> {
        self.ensure_not_terminated("configure the frame rate")?;
        if hz == 0 || hz > 1000 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("frecuencia de frame inválida: {hz} Hz"),
            ));
        }
        self.scheduler.set_interval(Duration::from_secs(1) / hz);
        Ok(())
    }

    /// Sets an explicit target frame interval. Subsequent display
    /// cadence updates do not override this application target.
    /// This timer does not replace native presentation synchronization.
    pub fn set_frame_interval(&mut self, interval: Duration) {
        self.scheduler.set_interval(interval);
    }

    /// Updates the host's estimated display cadence unless the application
    /// explicitly selected a target. `None` restores the 60 Hz fallback.
    /// This timer is not a substitute for native presentation synchronization.
    pub fn set_display_frame_interval(&mut self, interval: Option<Duration>) {
        self.scheduler.set_display_interval(interval);
    }

    /// Current target frame interval.
    pub fn frame_interval(&self) -> Duration {
        self.scheduler.interval()
    }

    /// Time the host may wait before the next
    /// temporal frame, or `None` to block indefinitely
    /// (no animation or pending work, while suspended or
    /// after termination). Deterministic with respect to `now`.
    pub fn frame_wait(&self, now: Instant) -> Option<Duration> {
        if !self.is_active() {
            return None;
        }
        // Async completions wake the host immediately
        // (Phase 07E): the next tick drains them.
        if self.hub.has_pending() {
            return Some(Duration::ZERO);
        }
        let tooltip_wait = self.tooltip_wait(now);
        let gesture_wait = self.next_gesture_deadline_wait(now);
        let scroll_wait = self.next_scroll_wait();
        if !self.scheduler.animation_active()
            && !self.keyboard_scroll.is_active()
            && self.pending_now() == Invalidation::None
            && !self.application.wants_periodic_ticks()
            && !self.animation_registry.values().any(|c| c.is_active())
            && tooltip_wait.is_none()
            && gesture_wait.is_none()
            && scroll_wait.is_none()
        {
            return None;
        }
        let mut wait = self.scheduler.time_until_due(now);
        if let Some(remaining) = tooltip_wait {
            wait = wait.min(remaining);
        }
        if let Some(remaining) = gesture_wait {
            wait = wait.min(remaining);
        }
        if let Some(remaining) = scroll_wait {
            wait = wait.min(remaining);
        }
        Some(wait)
    }

    /// Advances temporal work at `now` (host monotonic
    /// clock): lets the application step, invalidates if it
    /// changed, and runs at most one `flush` if the target
    /// interval elapsed. Never renders while suspended
    /// (resets the time reference to avoid accumulating debt)
    /// and errors if terminated.
    pub fn tick(&mut self, now: Instant) -> io::Result<FrameOutcome> {
        self.ensure_not_terminated("run a tick")?;
        self.advance_runtime_clock(now);
        if self.lifecycle == LifecycleState::Suspended {
            self.scheduler.reset_reference(now);
            return Ok(FrameOutcome::new(
                false,
                false,
                self.scheduler.animation_active(),
            ));
        }

        // Async completions land before the app tick so
        // results are visible to it in the same frame.
        let delivered = self.drain_async();
        // Gesture deadlines (M05.2): expired double-tap windows and
        // due long presses resolve before the app tick.
        self.process_gesture_deadlines(now);
        let elapsed = self.scheduler.begin_tick(now);
        // Scroll physics (M05.3): ballistic/spring/programmatic
        // activities and controller commands advance by elapsed
        // monotonic time before the application tick.
        self.process_scroll_activities(elapsed);
        let step = self.application.tick(elapsed);
        if step.changed {
            self.invalidate();
        }
        // Claimed animation controllers advance by real
        // elapsed time (Phase 07F); suspended ticks never
        // reach here, and the scheduler reference resets
        // while suspended, so resume does not jump.
        // Unified reduced-motion authority (M08.2): the
        // Runtime predicate decides here, at advance time.
        // Decorative controllers land on their final state
        // immediately; functional timers (Toast expiry)
        // advance by real elapsed time unaffected. An
        // override installed after the first build therefore
        // takes effect in both directions without poisoning
        // specs at claim time.
        let reduced = self.reduced_motion();
        let mut animations_changed = false;
        let mut animations_active = false;
        let mut changed_keys: Vec<WidgetKey> = Vec::new();
        for (key, controller) in &self.animation_registry {
            let changed = if reduced && !controller.is_functional() {
                if controller.is_active() {
                    controller.finish();
                    true
                } else {
                    false
                }
            } else {
                controller.advance(elapsed)
            };
            if changed {
                animations_changed = true;
                changed_keys.push(key.clone());
            }
            animations_active |= controller.is_active();
        }
        if animations_changed {
            // Selective invalidation (M08.2): when every
            // changed controller is claimed inside a
            // retained boundary, queue those regions for
            // the regional planner instead of forcing a
            // root rebuild. Any root-owned controller (or
            // unmapped key) keeps the conservative root
            // path via the normal Rebuild merge below.
            let mut regions: Vec<WidgetKey> = Vec::new();
            let mut all_owned = !changed_keys.is_empty();
            for key in &changed_keys {
                match self
                    .retained_regions
                    .iter()
                    .find(|(_, region)| region.animation_keys.contains(key))
                {
                    Some((region_key, _)) => {
                        if !regions.contains(region_key) {
                            regions.push(region_key.clone());
                        }
                    }
                    None => {
                        all_owned = false;
                        break;
                    }
                }
            }
            if all_owned {
                self.pending_animation_regions = regions;
            }
            self.merge_pending(Invalidation::Rebuild);
        }
        self.scheduler
            .set_animation_active(step.needs_next_frame || animations_active);

        // Tooltip reveal (Phase 07G): announce exactly once
        // when continuous hover crosses the delay.
        let mut tooltip_announced_now = false;
        if let Some(id) = self.hovered_button
            && self.tooltip_anchors.iter().any(|(anchor, _)| *anchor == id)
            && self.hover_tooltip_announced != Some(id)
            && let Some(since) = self.hover_since
            && now.saturating_duration_since(since) >= crate::widgets::TOOLTIP_DELAY
        {
            self.hover_tooltip_announced = Some(id);
            self.merge_pending(Invalidation::Rebuild);
            tooltip_announced_now = true;
        }

        if !self.scheduler.is_due(now)
            && delivered == 0
            && !animations_changed
            && !tooltip_announced_now
        {
            return Ok(FrameOutcome::new(
                false,
                false,
                step.needs_next_frame
                    || animations_active
                    || self.keyboard_scroll.is_active()
                    || self.pending_now() != Invalidation::None,
            ));
        }

        let mut scroll_invalidation = Invalidation::None;
        self.keyboard_scroll.advance(now, |id, offset| {
            if self.frame.scroll_offset(id) != offset {
                self.frame.set_scroll_offset(id, offset);
                let invalidation = if self.root.contains_virtual_scroll(id) {
                    Invalidation::Rebuild
                } else {
                    Invalidation::Paint
                };
                scroll_invalidation = scroll_invalidation.merge(invalidation);
            }
        });
        self.merge_pending(scroll_invalidation);
        // RT-18: rebuilt is sampled inside the flush (after
        // its async drain), not before it.
        let (rendered, rebuilt) = self.flush_inner(Some(now))?;
        if !rendered && self.scheduler.is_due(now) {
            // A due frame with no pending work still advances
            // the grid. Without this, `time_until_due` stays
            // at zero forever after the first idle due slot
            // and hosts that poll with `frame_wait` busy-loop
            // calling `tick` (KDX-R0.5: ~100% of one core in
            // debug NIVORA, quantization notwithstanding).
            // `note_frame` skips missed slots without bursting,
            // so idle cadence becomes one tick per interval.
            self.scheduler.note_frame(now);
        }
        Ok(FrameOutcome::new(
            rendered,
            rebuilt,
            step.needs_next_frame
                || animations_active
                || self.keyboard_scroll.is_active()
                || self.pending_now() != Invalidation::None,
        ))
    }

    /// Runs `update` on the application and, only if it returns
    /// `true` (there was a change, e.g. `State::set`), requests a
    /// batched rebuild. This is the way to integrate
    /// `State` without subscriptions: whoever mutates decides whether there was a
    /// change. Mutating via `application_mut()` does not invalidate by
    /// itself; `invalidate()` or this path is required. While
    /// suspended it still runs and retains the invalidation; after
    /// termination it returns an error without running the closure.
    pub fn update(&mut self, update: impl FnOnce(&mut A) -> bool) -> io::Result<bool> {
        self.ensure_not_terminated("update the application")?;
        let changed = update(&mut self.application);
        if changed {
            self.invalidate();
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_idle_keeps_the_original_grid_without_catch_up() {
        let base = Instant::now();
        let interval = Duration::from_secs(1) / 144;
        let mut scheduler = FrameScheduler::new(interval);
        scheduler.note_frame(base);
        let now = base + Duration::from_secs(86_400);
        scheduler.note_frame(now);
        let wait = scheduler.time_until_due(now);
        assert!(wait > Duration::ZERO && wait <= interval);
        assert_eq!((now - base + wait).as_nanos() % interval.as_nanos(), 0);
    }

    #[test]
    fn invalid_intervals_and_display_changes_are_safe() {
        let base = Instant::now();
        let mut scheduler = FrameScheduler::new(Duration::ZERO);
        assert_eq!(scheduler.interval(), Duration::from_secs(1) / 60);
        scheduler.note_frame(base);
        let fast = Duration::from_secs(1) / 144;
        scheduler.set_display_interval(Some(fast));
        assert_eq!(scheduler.interval(), fast);
        assert!(scheduler.is_due(base));
        scheduler.set_interval(Duration::from_secs(1) / 120);
        scheduler.set_display_interval(Some(fast));
        assert_eq!(scheduler.interval(), Duration::from_secs(1) / 120);
        scheduler.set_interval(Duration::ZERO);
        assert_eq!(scheduler.interval(), Duration::from_secs(1) / 60);
    }

    fn at(base: Instant, millis: u64) -> Instant {
        base + Duration::from_millis(millis)
    }

    #[test]
    fn default_interval_is_60_hz() {
        let scheduler = FrameScheduler::default();
        assert_eq!(scheduler.interval(), Duration::from_secs(1) / 60);
        assert!(!scheduler.animation_active());
    }

    #[test]
    fn first_frame_is_due_and_then_interval_governs() {
        let base = Instant::now();
        let mut scheduler = FrameScheduler::new(Duration::from_millis(10));

        assert!(scheduler.is_due(base));
        assert_eq!(scheduler.time_until_due(base), Duration::ZERO);

        scheduler.note_frame(base);
        assert!(!scheduler.is_due(at(base, 9)));
        assert_eq!(
            scheduler.time_until_due(at(base, 9)),
            Duration::from_millis(1)
        );
        assert!(scheduler.is_due(at(base, 10)));
        assert_eq!(scheduler.time_until_due(at(base, 25)), Duration::ZERO);
    }

    #[test]
    fn begin_tick_measures_elapsed_and_resets_after_suspension() {
        let base = Instant::now();
        let mut scheduler = FrameScheduler::new(Duration::from_millis(16));

        assert_eq!(scheduler.begin_tick(base), Duration::ZERO);
        assert_eq!(
            scheduler.begin_tick(at(base, 40)),
            Duration::from_millis(40)
        );
        assert_eq!(scheduler.begin_tick(at(base, 45)), Duration::from_millis(5));

        scheduler.suspend();
        assert_eq!(scheduler.begin_tick(at(base, 10_000)), Duration::ZERO);
        assert_eq!(
            scheduler.begin_tick(at(base, 10_016)),
            Duration::from_millis(16)
        );
    }

    #[test]
    fn reset_reference_discards_suspended_time() {
        let base = Instant::now();
        let mut scheduler = FrameScheduler::new(Duration::from_millis(16));

        scheduler.begin_tick(base);
        scheduler.suspend();
        scheduler.reset_reference(at(base, 5_000));
        assert_eq!(
            scheduler.begin_tick(at(base, 5_020)),
            Duration::from_millis(20)
        );
    }

    /// Simulates host ticks every `step_ms` for `horizon_ms`
    /// while counting renders (due + `note_frame` on that tick).
    fn simulate(step_ms: u64, interval: Duration, horizon_ms: u64) -> usize {
        let base = Instant::now();
        let mut scheduler = FrameScheduler::new(interval);
        scheduler.note_frame(base);
        let mut renders = 0;
        let mut t = step_ms;
        while t <= horizon_ms {
            let now = at(base, t);
            if scheduler.is_due(now) {
                renders += 1;
                scheduler.note_frame(now);
            }
            t += step_ms;
        }
        renders
    }

    #[test]
    fn absolute_grid_preserves_cadence_at_16_and_17_ms_steps() {
        let hz60 = Duration::from_secs(1) / 60;
        // Before the absolute grid: ~31 renders in 1 s with
        // 16 ms steps. Now the cadence is preserved.
        let at16 = simulate(16, hz60, 1000);
        assert!((59..=62).contains(&at16), "16 ms steps rendered {at16}");
        let at17 = simulate(17, hz60, 1000);
        assert!((57..=60).contains(&at17), "17 ms steps rendered {at17}");
    }

    #[test]
    fn absolute_grid_scales_with_target_frequency() {
        let at30 = simulate(16, Duration::from_secs(1) / 30, 1000);
        assert!((28..=32).contains(&at30), "30 Hz rendered {at30}");
        let at90 = simulate(16, Duration::from_secs(1) / 90, 1000);
        assert_eq!(at90, 62, "90 Hz is tick-bound at 16 ms steps");
        let at120 = simulate(16, Duration::from_secs(1) / 120, 1000);
        assert_eq!(at120, 62, "120 Hz is tick-bound at 16 ms steps");
    }

    #[test]
    fn late_wake_skips_missed_slots_without_burst() {
        let base = Instant::now();
        let mut scheduler = FrameScheduler::new(Duration::from_millis(10));
        scheduler.note_frame(base);

        // Waking up 10 s late: a single due slot, and the
        // next one lies in the future of the grid (no
        // catch-up burst in the same tick).
        let late = at(base, 10_000);
        assert!(scheduler.is_due(late));
        scheduler.note_frame(late);
        assert!(!scheduler.is_due(late));
        let wait = scheduler.time_until_due(late);
        assert!(wait > Duration::ZERO && wait <= Duration::from_millis(10));
    }

    #[test]
    fn irregular_steps_keep_the_grid_phase() {
        let base = Instant::now();
        let mut scheduler = FrameScheduler::new(Duration::from_millis(20));
        scheduler.note_frame(base);

        // 7 ms + 29 ms + 33 ms ≈ two intervals (40 ms): at most two
        // renders, never an accumulated burst.
        let mut renders = 0;
        for offset in [7u64, 36, 69] {
            let now = at(base, offset);
            if scheduler.is_due(now) {
                renders += 1;
                scheduler.note_frame(now);
            }
        }
        assert_eq!(renders, 2);
    }

    #[test]
    fn tick_outcome_separates_changed_from_active() {
        assert_eq!(TickOutcome::default(), TickOutcome::new(false, false));
        assert_eq!(
            TickOutcome::new(true, false),
            TickOutcome {
                changed: true,
                needs_next_frame: false
            }
        );
        assert_eq!(
            FrameOutcome::default(),
            FrameOutcome::new(false, false, false)
        );
    }
}
