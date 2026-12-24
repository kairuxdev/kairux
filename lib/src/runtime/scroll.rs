//! Scroll activities, controller draining and metrics (M05.3,
//! ADR-019/020): ballistic fling with exponential decay, overscroll
//! spring-back, programmatic animation and command queues — all
//! integrated with elapsed monotonic time through the one scheduler.

use super::*;
use crate::widgets::{ScrollActivityState, ScrollCommand, ScrollControllerInner, ScrollMetrics};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

/// Minimum release velocity that starts a fling (logical px/s).
pub(crate) const FLING_MIN_VELOCITY: f32 = 50.0;
/// Release velocity clamp for flings (logical px/s).
pub(crate) const FLING_MAX_VELOCITY: f32 = 8_000.0;
/// Ballistic velocity decay time constant (seconds).
const BALLISTIC_TAU_SECS: f32 = 0.25;
/// Overscroll spring decay time constant (seconds).
const SPRING_TAU_SECS: f32 = 0.09;
/// Velocity below which a fling settles (logical px/s).
const FLING_SETTLE_VELOCITY: f32 = 25.0;
/// Maximum ballistic parent transfers per fling (energy bound).
const MAX_BALLISTIC_TRANSFERS: u32 = 8;

#[derive(Clone, Debug)]
pub(crate) enum ScrollActivity {
    Ballistic {
        anchor: (usize, usize),
        velocity: (f32, f32),
        transfers: u32,
    },
    SpringBack,
    Programmatic {
        from: (f32, f32),
        to: (f32, f32),
        elapsed: Duration,
        duration: Duration,
    },
}

impl<A: Application> Runtime<A> {
    /// Cumulative fling executions started (M05.3 diagnostics).
    pub fn fling_executions(&self) -> u64 {
        self.fling_executions
    }

    /// Cumulative scroll offset applications (M05.3 diagnostics).
    pub fn scroll_offset_updates(&self) -> u64 {
        self.scroll_offset_updates
    }

    /// Metrics snapshot for one container, from the last render.
    pub fn scroll_metrics(&self, id: crate::ScrollId) -> Option<ScrollMetrics> {
        let area = self.frame.scroll_area(id)?;
        Some(self.metrics_for_area(&area))
    }

    pub(super) fn metrics_for_area(&self, area: &crate::engine::ScrollArea) -> ScrollMetrics {
        let state = self.frame.scroll_state(area.id);
        ScrollMetrics {
            offset: state.position,
            viewport_extent: area.viewport,
            content_extent: area.content_extent,
            max_offset: area.max_offset,
            overscroll: state.overscroll,
            direction: area.direction,
            activity: self.activity_state(area.id),
        }
    }

    pub(super) fn activity_state(&self, id: crate::ScrollId) -> ScrollActivityState {
        match self.scroll_activities.get(&id) {
            Some(ScrollActivity::Ballistic { .. }) => ScrollActivityState::Ballistic,
            Some(ScrollActivity::SpringBack) => ScrollActivityState::SpringBack,
            Some(ScrollActivity::Programmatic { .. }) => ScrollActivityState::Programmatic,
            None => {
                let dragging = self.sequences.values().any(|sequence| {
                    sequence.scroll_target == Some(id)
                        && matches!(
                            sequence.arena.winner_kind(),
                            Some(
                                crate::runtime::gesture::RecognizerKind::VerticalScroll
                                    | crate::runtime::gesture::RecognizerKind::HorizontalScroll
                            )
                        )
                });
                if dragging {
                    ScrollActivityState::Dragging
                } else {
                    ScrollActivityState::Idle
                }
            }
        }
    }

    /// Metrics for every container in the last render (build snapshot).
    pub(super) fn scroll_metrics_map(&self) -> HashMap<crate::ScrollId, ScrollMetrics> {
        let mut map = HashMap::new();
        for area in self.frame.scroll_areas() {
            map.entry(area.id)
                .or_insert_with(|| self.metrics_for_area(&area));
        }
        map
    }

    /// Installs the current host wake callback into every
    /// registered controller inner (ADR-020), so enqueued commands
    /// wake the host even when no frame is otherwise pending.
    /// Called when the wake callback is set and after each commit
    /// that (re)registers controllers.
    pub(super) fn install_scroll_wake(&self) {
        let wake = self
            .host_wake_slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(wake) = wake else {
            return;
        };
        for (inner, _) in self.scroll_controllers.values() {
            *inner.wake.lock().unwrap_or_else(|e| e.into_inner()) = Some(wake.clone());
        }
    }

    pub(super) fn publish_scroll_metrics(&self, id: crate::ScrollId) {
        let Some(metrics) = self.scroll_metrics(id) else {
            return;
        };
        if let Some((inner, _)) = self.scroll_controllers.get(&id) {
            inner.publish(metrics);
        }
    }

    /// Starts a ballistic fling after an accepted scroll gesture
    /// ends (velocity already in offset space, px/s).
    pub(super) fn start_fling(
        &mut self,
        scroll_id: crate::ScrollId,
        anchor: (usize, usize),
        velocity: (f32, f32),
    ) {
        let Some(area) = self.frame.scroll_area(scroll_id) else {
            return;
        };
        let axis_velocity = match area.direction {
            crate::core::ScrollDirection::Vertical => velocity.1,
            crate::core::ScrollDirection::Horizontal => velocity.0,
        };
        if !axis_velocity.is_finite() || axis_velocity.abs() < FLING_MIN_VELOCITY {
            if self.frame.scroll_state(scroll_id).overscroll != (0.0, 0.0) {
                self.scroll_activities
                    .insert(scroll_id, ScrollActivity::SpringBack);
            }
            return;
        }
        let clamped = axis_velocity.clamp(-FLING_MAX_VELOCITY, FLING_MAX_VELOCITY);
        let velocity = match area.direction {
            crate::core::ScrollDirection::Vertical => (0.0, clamped),
            crate::core::ScrollDirection::Horizontal => (clamped, 0.0),
        };
        self.scroll_activities.insert(
            scroll_id,
            ScrollActivity::Ballistic {
                anchor,
                velocity,
                transfers: 0,
            },
        );
        self.fling_executions += 1;
        self.publish_scroll_metrics(scroll_id);
    }

    /// Frame wait contributed by scroll activities (ADR-019): zero
    /// while ballistic/spring motion needs frames now, the
    /// remaining animation time (capped cadence) while a
    /// programmatic animation runs, none when idle.
    pub(super) fn next_scroll_wait(&self) -> Option<Duration> {
        let mut wait: Option<Duration> = None;
        for activity in self.scroll_activities.values() {
            let candidate = match activity {
                ScrollActivity::Ballistic { .. } | ScrollActivity::SpringBack => {
                    return Some(Duration::ZERO);
                }
                ScrollActivity::Programmatic {
                    elapsed, duration, ..
                } => {
                    let remaining = duration.saturating_sub(*elapsed);
                    remaining.min(Duration::from_millis(16))
                }
            };
            wait = Some(wait.map_or(candidate, |current: Duration| current.min(candidate)));
        }
        wait
    }

    fn drain_scroll_commands(&mut self) {
        let controllers: Vec<(crate::ScrollId, Arc<ScrollControllerInner>)> = self
            .scroll_controllers
            .iter()
            .map(|(id, (inner, _))| (*id, inner.clone()))
            .collect();
        for (scroll_id, inner) in controllers {
            let commands: Vec<ScrollCommand> = {
                let mut queue = inner.queue.lock().unwrap_or_else(|e| e.into_inner());
                queue.drain(..).collect()
            };
            for command in commands {
                self.apply_scroll_command(scroll_id, command);
            }
        }
    }

    fn apply_scroll_command(&mut self, scroll_id: crate::ScrollId, command: ScrollCommand) {
        let Some(area) = self.frame.scroll_area(scroll_id) else {
            return; // absent container: command dropped (ADR-020)
        };
        let current = self.frame.scroll_state(scroll_id).position;
        let primary_component = |both: (f32, f32)| match area.direction {
            crate::core::ScrollDirection::Vertical => both.1,
            crate::core::ScrollDirection::Horizontal => both.0,
        };
        match command {
            ScrollCommand::JumpTo { x, y } => {
                self.scroll_activities.remove(&scroll_id);
                let target = Self::clamp_target_pub(&area, (x, y), current);
                self.jump_scroll_position(scroll_id, target);
            }
            ScrollCommand::JumpPrimary { offset } => {
                self.scroll_activities.remove(&scroll_id);
                let target = match area.direction {
                    crate::core::ScrollDirection::Vertical => (current.0, offset),
                    crate::core::ScrollDirection::Horizontal => (offset, current.1),
                };
                let target = Self::clamp_target_pub(&area, target, current);
                self.jump_scroll_position(scroll_id, target);
            }
            ScrollCommand::ScrollBy { x, y } => {
                self.scroll_activities.remove(&scroll_id);
                let target = Self::clamp_target_pub(
                    &area,
                    (
                        current.0 + if x.is_finite() { x } else { 0.0 },
                        current.1 + if y.is_finite() { y } else { 0.0 },
                    ),
                    current,
                );
                self.jump_scroll_position(scroll_id, target);
            }
            ScrollCommand::AnimateTo { x, y, duration } => {
                let to = Self::clamp_target_pub(&area, (x, y), current);
                if duration.is_zero() || self.reduced_motion() {
                    self.scroll_activities.remove(&scroll_id);
                    self.jump_scroll_position(scroll_id, to);
                } else {
                    self.scroll_activities.insert(
                        scroll_id,
                        ScrollActivity::Programmatic {
                            from: current,
                            to,
                            elapsed: Duration::ZERO,
                            duration,
                        },
                    );
                }
            }
            ScrollCommand::Stop => {
                self.scroll_activities.remove(&scroll_id);
            }
            ScrollCommand::ScrollToStart => {
                self.scroll_activities.remove(&scroll_id);
                let target = match area.direction {
                    crate::core::ScrollDirection::Vertical => (current.0, 0.0),
                    crate::core::ScrollDirection::Horizontal => (0.0, current.1),
                };
                self.jump_scroll_position(scroll_id, target);
            }
            ScrollCommand::ScrollToEnd => {
                self.scroll_activities.remove(&scroll_id);
                let target = match area.direction {
                    crate::core::ScrollDirection::Vertical => (current.0, area.max_offset.1),
                    crate::core::ScrollDirection::Horizontal => (area.max_offset.0, current.1),
                };
                self.jump_scroll_position(scroll_id, target);
            }
            ScrollCommand::EnsureVisible { offset, extent } => {
                self.scroll_activities.remove(&scroll_id);
                let viewport = match area.direction {
                    crate::core::ScrollDirection::Vertical => area.viewport.1 as f32,
                    crate::core::ScrollDirection::Horizontal => area.viewport.0 as f32,
                };
                let start = primary_component(offset);
                let size = primary_component(extent).max(0.0);
                let pos = primary_component(current);
                let next = if start < pos {
                    start
                } else if start + size > pos + viewport {
                    start + size - viewport
                } else {
                    pos
                };
                let target = match area.direction {
                    crate::core::ScrollDirection::Vertical => (current.0, next),
                    crate::core::ScrollDirection::Horizontal => (next, current.1),
                };
                let target = Self::clamp_target_pub(&area, target, current);
                self.jump_scroll_position(scroll_id, target);
            }
        }
        self.publish_scroll_metrics(scroll_id);
    }

    fn clamp_target_pub(
        area: &crate::engine::ScrollArea,
        target: (f32, f32),
        current: (f32, f32),
    ) -> (f32, f32) {
        let sanitize = |v: f32, max: f32, fallback: f32| {
            if v.is_finite() {
                v.clamp(0.0, max.max(0.0))
            } else {
                fallback
            }
        };
        (
            sanitize(target.0, area.max_offset.0, current.0),
            sanitize(target.1, area.max_offset.1, current.1),
        )
    }

    pub(super) fn jump_scroll_position(&mut self, scroll_id: crate::ScrollId, target: (f32, f32)) {
        let before = self.frame.scroll_state(scroll_id).position;
        self.frame.set_scroll_position(scroll_id, target);
        if before != target {
            self.scroll_offset_updates += 1;
        }
    }

    /// Advances ballistic/spring/programmatic activities by elapsed
    /// monotonic time and drains controller commands (M05.3).
    pub(super) fn process_scroll_activities(&mut self, elapsed: Duration) {
        // Commands drain even on zero-elapsed ticks (immediate jumps
        // issued from callbacks must not wait for the next frame).
        self.drain_scroll_commands();
        if elapsed.is_zero() {
            return;
        }
        let dt = elapsed.as_secs_f32();
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let ids: Vec<crate::ScrollId> = self.scroll_activities.keys().copied().collect();
        for scroll_id in ids {
            let Some(activity) = self.scroll_activities.remove(&scroll_id) else {
                continue;
            };
            match activity {
                ScrollActivity::Ballistic {
                    anchor,
                    velocity,
                    transfers,
                } => {
                    self.step_ballistic(scroll_id, anchor, velocity, transfers, dt);
                }
                ScrollActivity::SpringBack => {
                    self.step_spring_back(scroll_id, dt);
                }
                ScrollActivity::Programmatic {
                    from,
                    to,
                    elapsed: done,
                    duration,
                } => {
                    let done = done + elapsed;
                    let progress = if duration.is_zero() {
                        1.0
                    } else {
                        (done.as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0)
                    };
                    let ease = 1.0 - (1.0 - progress).powi(3);
                    let position = (
                        from.0 + (to.0 - from.0) * ease,
                        from.1 + (to.1 - from.1) * ease,
                    );
                    let before = self.frame.scroll_state(scroll_id).position;
                    self.frame.set_scroll_position(scroll_id, position);
                    if before != position {
                        self.scroll_offset_updates += 1;
                    }
                    self.publish_scroll_metrics(scroll_id);
                    if progress < 1.0 {
                        self.scroll_activities.insert(
                            scroll_id,
                            ScrollActivity::Programmatic {
                                from,
                                to,
                                elapsed: done,
                                duration,
                            },
                        );
                    }
                }
            }
        }
    }

    fn step_ballistic(
        &mut self,
        scroll_id: crate::ScrollId,
        anchor: (usize, usize),
        velocity: (f32, f32),
        transfers: u32,
        dt: f32,
    ) {
        let Some(area) = self.frame.scroll_area(scroll_id) else {
            return;
        };
        let decay = (-dt / BALLISTIC_TAU_SECS).exp();
        let displacement = (
            velocity.0 * BALLISTIC_TAU_SECS * (1.0 - decay),
            velocity.1 * BALLISTIC_TAU_SECS * (1.0 - decay),
        );
        let (consumed, remaining) =
            self.frame
                .scroll_area_by(scroll_id, displacement.0, displacement.1);
        let decayed = (velocity.0 * decay, velocity.1 * decay);
        let axis_velocity = match area.direction {
            crate::core::ScrollDirection::Vertical => decayed.1,
            crate::core::ScrollDirection::Horizontal => decayed.0,
        };
        let leftover = match area.direction {
            crate::core::ScrollDirection::Vertical => remaining.1,
            crate::core::ScrollDirection::Horizontal => remaining.0,
        };
        let moved = consumed != (0.0, 0.0);
        if moved {
            self.scroll_offset_updates += 1;
        }
        self.publish_scroll_metrics(scroll_id);
        if leftover != 0.0 {
            // Bound hit: transfer residual velocity outward once per
            // container (bounded chain), else settle/spring back.
            let parent = if transfers < MAX_BALLISTIC_TRANSFERS {
                self.frame
                    .scroll_areas_at_full(anchor.0, anchor.1)
                    .into_iter()
                    .find(|candidate| {
                        candidate.id != scroll_id && candidate.direction == area.direction
                    })
                    .map(|candidate| candidate.id)
            } else {
                None
            };
            match parent {
                Some(parent_id) if axis_velocity.abs() >= FLING_MIN_VELOCITY => {
                    self.nested_residual_transfers += 1;
                    self.scroll_activities.insert(
                        parent_id,
                        ScrollActivity::Ballistic {
                            anchor,
                            velocity: decayed,
                            transfers: transfers + 1,
                        },
                    );
                    self.publish_scroll_metrics(parent_id);
                }
                _ => {
                    if self.frame.scroll_state(scroll_id).overscroll != (0.0, 0.0) {
                        self.scroll_activities
                            .insert(scroll_id, ScrollActivity::SpringBack);
                    }
                }
            }
            return;
        }
        if axis_velocity.abs() < FLING_SETTLE_VELOCITY {
            if self.frame.scroll_state(scroll_id).overscroll != (0.0, 0.0) {
                self.scroll_activities
                    .insert(scroll_id, ScrollActivity::SpringBack);
                self.publish_scroll_metrics(scroll_id);
            }
            return;
        }
        self.scroll_activities.insert(
            scroll_id,
            ScrollActivity::Ballistic {
                anchor,
                velocity: decayed,
                transfers,
            },
        );
    }

    fn step_spring_back(&mut self, scroll_id: crate::ScrollId, dt: f32) {
        if self.frame.scroll_area(scroll_id).is_none() {
            return;
        }
        let state = self.frame.scroll_state(scroll_id);
        let decay = (-dt / SPRING_TAU_SECS).exp();
        let mut overscroll = (state.overscroll.0 * decay, state.overscroll.1 * decay);
        if overscroll.0.abs() < 0.5 {
            overscroll.0 = 0.0;
        }
        if overscroll.1.abs() < 0.5 {
            overscroll.1 = 0.0;
        }
        self.frame.set_scroll_overscroll(scroll_id, overscroll);
        if overscroll != (0.0, 0.0) {
            self.scroll_activities
                .insert(scroll_id, ScrollActivity::SpringBack);
        }
        self.publish_scroll_metrics(scroll_id);
    }
}
