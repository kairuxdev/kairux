//! Gesture arena (M05.1, ADR-014): per-contact arbitration between
//! competing recognizers, owned by the runtime dispatcher. The arena
//! is not a second event system and does not hit-test: participants
//! are registered from the existing `Frame` hit path at contact
//! start, and outcomes route through the existing click/capture/
//! scroll paths in `pointer.rs`.

use super::event::{PointerDevice, PointerId};
use crate::ButtonId;

/// Maximum simultaneous tracked contacts (M05.1 resource bound);
/// excess contacts are ignored by the runtime.
pub(crate) const MAX_ACTIVE_CONTACTS: usize = 16;

/// Default movement threshold in logical pixels separating a tap
/// from a drag/scroll. Carries over the Android host's former
/// constant, expressed density-independently; configurable via
/// `Runtime::set_touch_slop`.
pub(crate) const DEFAULT_TOUCH_SLOP_LOGICAL_PX: f32 = 14.0;

/// Lifecycle state of one recognizer participant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GestureState {
    Pending,
    Accepted,
    Rejected,
    Cancelled,
    Completed,
}

/// Recognizer family (diagnostics and arena routing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecognizerKind {
    Tap,
    AxisDrag,
    VerticalScroll,
    LongPress,
    DetectorDrag,
    Pan,
    CollectiveProbe,
    HorizontalScroll,
}

/// Who a tap participant completes for (M05.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TapTarget {
    Button(ButtonId),
    Detector(crate::WidgetKey),
}

/// Axis lock direction for detector drags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DragAxis {
    Horizontal,
    Vertical,
    Both,
}

/// Per-move verdict returned by a recognizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MoveVerdict {
    Pending,
    Claim,
    Reject,
}

/// Immutable per-event view handed to recognizers.
pub(crate) struct SequenceSnapshot {
    pub start: (usize, usize),
    pub current: (usize, usize),
    pub last: (usize, usize),
    pub slop_logical_px: f32,
}

impl SequenceSnapshot {
    /// Signed displacement from the contact start.
    pub(crate) fn displacement(&self) -> (i32, i32) {
        (
            self.current.0 as i32 - self.start.0 as i32,
            self.current.1 as i32 - self.start.1 as i32,
        )
    }

    /// Whether the contact has travelled beyond the slop threshold
    /// on either axis.
    pub(crate) fn beyond_slop(&self) -> bool {
        let (dx, dy) = self.displacement();
        let slop = self.slop_logical_px.max(0.0);
        (dx.unsigned_abs() as f32) > slop || (dy.unsigned_abs() as f32) > slop
    }
}

/// Internal recognizer contract (M05.2 extends the participant set;
/// tap/axis-drag/scroll are the M05.1 representatives).
pub(crate) trait GestureRecognizer: Send {
    fn kind(&self) -> RecognizerKind;
    fn state(&self) -> GestureState;
    /// Detector key this participant belongs to, if any (M05.2).
    fn detector(&self) -> Option<&crate::WidgetKey> {
        None
    }
    /// Detector mounting incarnation frozen at registration
    /// (M05.3 §20); 0 for non-detector participants.
    fn incarnation(&self) -> u64 {
        0
    }

    fn on_move(&mut self, snapshot: &SequenceSnapshot) -> MoveVerdict;
    /// Tap-style resolution on release: a still-pending tap completes.
    fn on_up(&mut self) {}
    fn reject(&mut self);
    fn on_cancel(&mut self);
    /// Marks this participant accepted (tick-claimed long press).
    fn settle_accepted(&mut self) {}
    /// Long-press deadline in host microseconds, if this participant has one.
    fn long_press_deadline(&self) -> Option<u64> {
        None
    }
}

/// Tap on a plain button: pending through movement inside slop,
/// rejected by any beyond-slop travel, completed on release.
pub(crate) struct TapRecognizer {
    pub target: TapTarget,
    pub incarnation: u64,
    state: GestureState,
}

impl TapRecognizer {
    pub(crate) fn new(button: ButtonId) -> Self {
        Self {
            target: TapTarget::Button(button),
            incarnation: 0,
            state: GestureState::Pending,
        }
    }

    pub(crate) fn for_detector(detector: crate::WidgetKey, incarnation: u64) -> Self {
        Self {
            target: TapTarget::Detector(detector),
            incarnation,
            state: GestureState::Pending,
        }
    }
}

impl GestureRecognizer for TapRecognizer {
    fn kind(&self) -> RecognizerKind {
        RecognizerKind::Tap
    }

    fn state(&self) -> GestureState {
        self.state
    }

    fn detector(&self) -> Option<&crate::WidgetKey> {
        match &self.target {
            TapTarget::Detector(key) => Some(key),
            TapTarget::Button(_) => None,
        }
    }

    fn incarnation(&self) -> u64 {
        self.incarnation
    }

    fn on_move(&mut self, snapshot: &SequenceSnapshot) -> MoveVerdict {
        if snapshot.beyond_slop() {
            self.state = GestureState::Rejected;
            MoveVerdict::Reject
        } else {
            MoveVerdict::Pending
        }
    }

    fn on_up(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Completed;
        }
    }

    fn reject(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Rejected;
        }
    }

    fn on_cancel(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Cancelled;
        }
    }
}

/// Horizontal axis-locked drag for pointer-binding controls
/// (slider/text capture). Vertical-dominant travel rejects it so
/// the scroll participant can win (GST-08 policy, ADR-012).
pub(crate) struct AxisDragRecognizer {
    state: GestureState,
}

impl AxisDragRecognizer {
    pub(crate) fn new() -> Self {
        Self {
            state: GestureState::Pending,
        }
    }
}

impl GestureRecognizer for AxisDragRecognizer {
    fn kind(&self) -> RecognizerKind {
        RecognizerKind::AxisDrag
    }

    fn state(&self) -> GestureState {
        self.state
    }

    fn on_move(&mut self, snapshot: &SequenceSnapshot) -> MoveVerdict {
        let (dx, dy) = snapshot.displacement();
        let (adx, ady) = (dx.unsigned_abs() as f32, dy.unsigned_abs() as f32);
        let slop = snapshot.slop_logical_px.max(0.0);
        if ady > slop && ady >= adx {
            self.state = GestureState::Rejected;
            MoveVerdict::Reject
        } else if adx > slop && adx > ady {
            self.state = GestureState::Accepted;
            MoveVerdict::Claim
        } else {
            MoveVerdict::Pending
        }
    }

    fn reject(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Rejected;
        }
    }

    fn on_cancel(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Cancelled;
        }
    }
}

/// Vertical scroll participant: claims vertical-dominant travel
/// beyond slop (ties go vertical, preserving the pre-arena Android
/// behavior where any vertical drag scrolled).
pub(crate) struct VerticalScrollRecognizer {
    state: GestureState,
}

impl VerticalScrollRecognizer {
    pub(crate) fn new() -> Self {
        Self {
            state: GestureState::Pending,
        }
    }
}

impl GestureRecognizer for VerticalScrollRecognizer {
    fn kind(&self) -> RecognizerKind {
        RecognizerKind::VerticalScroll
    }

    fn state(&self) -> GestureState {
        self.state
    }

    fn on_move(&mut self, snapshot: &SequenceSnapshot) -> MoveVerdict {
        let (dx, dy) = snapshot.displacement();
        let (adx, ady) = (dx.unsigned_abs() as f32, dy.unsigned_abs() as f32);
        let slop = snapshot.slop_logical_px.max(0.0);
        if ady > slop && ady >= adx {
            self.state = GestureState::Accepted;
            MoveVerdict::Claim
        } else if adx > slop && adx > ady {
            self.state = GestureState::Rejected;
            MoveVerdict::Reject
        } else {
            MoveVerdict::Pending
        }
    }

    fn reject(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Rejected;
        }
    }

    fn on_cancel(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Cancelled;
        }
    }
}

/// Outcome of one arena move evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArenaMove {
    /// Nobody accepted yet; tap may still complete.
    Pending,
    /// Participant index won (first acceptance this move or earlier).
    Claimed(usize),
    /// Every participant rejected: unnamed drag/scroll won.
    RejectedAll,
}

/// Long-press participant (M05.2): pending until its deadline is
/// claimed by the runtime tick path, or rejected by travel beyond
/// slop / competing acceptance.
pub(crate) struct LongPressRecognizer {
    detector: crate::WidgetKey,
    deadline_us: u64,
    incarnation: u64,
    state: GestureState,
}

impl LongPressRecognizer {
    pub(crate) fn new(detector: crate::WidgetKey, deadline_us: u64, incarnation: u64) -> Self {
        Self {
            detector,
            deadline_us,
            incarnation,
            state: GestureState::Pending,
        }
    }
}

impl GestureRecognizer for LongPressRecognizer {
    fn kind(&self) -> RecognizerKind {
        RecognizerKind::LongPress
    }

    fn state(&self) -> GestureState {
        self.state
    }

    fn detector(&self) -> Option<&crate::WidgetKey> {
        Some(&self.detector)
    }

    fn incarnation(&self) -> u64 {
        self.incarnation
    }

    fn on_move(&mut self, snapshot: &SequenceSnapshot) -> MoveVerdict {
        if snapshot.beyond_slop() {
            self.state = GestureState::Rejected;
            MoveVerdict::Reject
        } else {
            MoveVerdict::Pending
        }
    }

    fn reject(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Rejected;
        }
    }

    fn on_cancel(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Cancelled;
        }
    }

    fn settle_accepted(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Accepted;
        }
    }

    fn long_press_deadline(&self) -> Option<u64> {
        Some(self.deadline_us)
    }
}

/// Detector axis-drag (M05.2): claims on dominant-axis travel beyond
/// slop and locks that axis; wrong-axis-dominant travel rejects.
pub(crate) struct DetectorDragRecognizer {
    detector: crate::WidgetKey,
    axis: DragAxis,
    locked: Option<DragAxis>,
    incarnation: u64,
    state: GestureState,
}

impl DetectorDragRecognizer {
    pub(crate) fn new(detector: crate::WidgetKey, axis: DragAxis, incarnation: u64) -> Self {
        Self {
            detector,
            axis,
            incarnation,
            locked: None,
            state: GestureState::Pending,
        }
    }
}

impl GestureRecognizer for DetectorDragRecognizer {
    fn kind(&self) -> RecognizerKind {
        RecognizerKind::DetectorDrag
    }

    fn state(&self) -> GestureState {
        self.state
    }

    fn detector(&self) -> Option<&crate::WidgetKey> {
        Some(&self.detector)
    }

    fn incarnation(&self) -> u64 {
        self.incarnation
    }

    fn on_move(&mut self, snapshot: &SequenceSnapshot) -> MoveVerdict {
        let (dx, dy) = snapshot.displacement();
        let (adx, ady) = (dx.unsigned_abs() as f32, dy.unsigned_abs() as f32);
        let slop = snapshot.slop_logical_px.max(0.0);
        if self.locked.is_some() {
            return MoveVerdict::Claim;
        }
        let horizontal = adx > slop && adx > ady;
        let vertical = ady > slop && ady >= adx;
        let claim = match self.axis {
            DragAxis::Horizontal => horizontal.then_some(DragAxis::Horizontal),
            DragAxis::Vertical => vertical.then_some(DragAxis::Vertical),
            DragAxis::Both => {
                if horizontal {
                    Some(DragAxis::Horizontal)
                } else if vertical {
                    Some(DragAxis::Vertical)
                } else {
                    None
                }
            }
        };
        match claim {
            Some(axis) => {
                self.locked = Some(axis);
                self.state = GestureState::Accepted;
                MoveVerdict::Claim
            }
            None => {
                let wrong = match self.axis {
                    DragAxis::Horizontal => ady > slop && ady >= adx,
                    DragAxis::Vertical => adx > slop && adx > ady,
                    DragAxis::Both => false,
                };
                if wrong {
                    self.state = GestureState::Rejected;
                    MoveVerdict::Reject
                } else {
                    MoveVerdict::Pending
                }
            }
        }
    }

    fn reject(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Rejected;
        }
    }

    fn on_cancel(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Cancelled;
        }
    }
}

/// Free pan participant (M05.2): claims on any beyond-slop travel.
pub(crate) struct PanRecognizer {
    detector: crate::WidgetKey,
    incarnation: u64,
    state: GestureState,
}

impl PanRecognizer {
    pub(crate) fn new(detector: crate::WidgetKey, incarnation: u64) -> Self {
        Self {
            detector,
            incarnation,
            state: GestureState::Pending,
        }
    }
}

impl GestureRecognizer for PanRecognizer {
    fn kind(&self) -> RecognizerKind {
        RecognizerKind::Pan
    }

    fn state(&self) -> GestureState {
        self.state
    }

    fn detector(&self) -> Option<&crate::WidgetKey> {
        Some(&self.detector)
    }

    fn incarnation(&self) -> u64 {
        self.incarnation
    }

    fn on_move(&mut self, snapshot: &SequenceSnapshot) -> MoveVerdict {
        if snapshot.beyond_slop() {
            self.state = GestureState::Accepted;
            MoveVerdict::Claim
        } else {
            MoveVerdict::Pending
        }
    }

    fn reject(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Rejected;
        }
    }

    fn on_cancel(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Cancelled;
        }
    }
}

/// Marks a contact as collective-eligible for one detector (M05.2
/// ADR-017). Never claims alone: formation is a runtime-level
/// decision when a second contact shares the detector.
pub(crate) struct CollectiveProbeRecognizer {
    detector: crate::WidgetKey,
    incarnation: u64,
    state: GestureState,
}

impl CollectiveProbeRecognizer {
    pub(crate) fn new(detector: crate::WidgetKey, incarnation: u64) -> Self {
        Self {
            detector,
            incarnation,
            state: GestureState::Pending,
        }
    }
}

impl GestureRecognizer for CollectiveProbeRecognizer {
    fn kind(&self) -> RecognizerKind {
        RecognizerKind::CollectiveProbe
    }

    fn state(&self) -> GestureState {
        self.state
    }

    fn detector(&self) -> Option<&crate::WidgetKey> {
        Some(&self.detector)
    }

    fn incarnation(&self) -> u64 {
        self.incarnation
    }

    fn on_move(&mut self, _snapshot: &SequenceSnapshot) -> MoveVerdict {
        MoveVerdict::Pending
    }

    fn on_up(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Completed;
        }
    }

    fn reject(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Rejected;
        }
    }

    fn on_cancel(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Cancelled;
        }
    }
}

/// Bounded least-squares velocity estimator (M05.2): fits a line over
/// samples inside a rolling window instead of differencing the last
/// two samples, so irregular intervals and jitter do not blow up.
/// Repeated timestamps collapse into the previous sample; old samples
/// age out; fewer than two distinct times reads as zero.
pub(crate) struct VelocityTracker {
    samples: std::collections::VecDeque<(u64, f64, f64)>,
}

pub(crate) const VELOCITY_WINDOW_US: u64 = 100_000;
pub(crate) const VELOCITY_MAX_SAMPLES: usize = 20;

impl VelocityTracker {
    pub(crate) fn new() -> Self {
        Self {
            samples: std::collections::VecDeque::new(),
        }
    }

    pub(crate) fn push(&mut self, time_us: u64, x: f64, y: f64) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        if let Some(last) = self.samples.back_mut()
            && last.0 == time_us
        {
            last.1 = x;
            last.2 = y;
            return;
        }
        self.samples.push_back((time_us, x, y));
        while self.samples.len() > VELOCITY_MAX_SAMPLES {
            self.samples.pop_front();
        }
        let newest = self.samples.back().map(|sample| sample.0).unwrap_or(0);
        while self
            .samples
            .front()
            .is_some_and(|sample| newest.saturating_sub(sample.0) > VELOCITY_WINDOW_US)
        {
            self.samples.pop_front();
        }
    }

    /// Estimated velocity in logical pixels per second.
    pub(crate) fn estimate(&self) -> (f32, f32) {
        let n = self.samples.len() as f64;
        if n < 2.0 {
            return (0.0, 0.0);
        }
        let mean_t = self.samples.iter().map(|s| s.0 as f64).sum::<f64>() / n;
        let mean_x = self.samples.iter().map(|s| s.1).sum::<f64>() / n;
        let mean_y = self.samples.iter().map(|s| s.2).sum::<f64>() / n;
        let mut s_tt = 0.0f64;
        let mut s_tx = 0.0f64;
        let mut s_ty = 0.0f64;
        for &(t, x, y) in &self.samples {
            let dt = (t as f64 - mean_t) / 1_000_000.0;
            s_tt += dt * dt;
            s_tx += dt * (x - mean_x);
            s_ty += dt * (y - mean_y);
        }
        if s_tt.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            return (0.0, 0.0);
        }
        let sanitize = |v: f64| {
            if v.is_finite() {
                v.clamp(-1_000_000.0, 1_000_000.0) as f32
            } else {
                0.0
            }
        };
        (sanitize(s_tx / s_tt), sanitize(s_ty / s_tt))
    }
}

/// Active two-contact collective transform gesture (M05.2 ADR-017).
pub(crate) struct CollectiveGesture {
    pub detector: crate::WidgetKey,
    pub incarnation: u64,
    pub contacts: [PointerId; 2],
    pub start_focal: (f64, f64),
    pub last_focal: (f64, f64),
    pub initial_span: f64,
    pub initial_angle: f64,
    pub last_angle: f64,
    pub accumulated_rotation: f64,
    pub started: bool,
}

impl CollectiveGesture {
    pub(crate) fn contains(&self, pointer: PointerId) -> bool {
        self.contacts.contains(&pointer)
    }
}

/// Default long-press hold duration (M05.2 ADR-016).
pub(crate) const DEFAULT_LONG_PRESS_US: u64 = 500_000;

/// A completed first tap parked while double-tap recognition is
/// pending (ADR-015). The stored event fires as the single tap if
/// the window expires or the second attempt resolves otherwise.
pub(crate) struct PendingDoubleTap {
    pub detector: crate::WidgetKey,
    pub incarnation: u64,
    pub position: (usize, usize),
    pub expires_us: u64,
    pub event: crate::widgets::GestureEvent,
}

/// Span and angle of the segment between two logical points.
pub(crate) fn span_and_angle(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    ((dx * dx + dy * dy).sqrt(), dy.atan2(dx))
}

/// Shortest signed angular step from `previous` to `current`,
/// normalized to (-PI, PI] so wraparound never jumps.
pub(crate) fn wrapped_angle_delta(previous: f64, current: f64) -> f64 {
    use std::f64::consts::TAU;
    let delta = (current - previous) % TAU;
    if delta > std::f64::consts::PI {
        delta - TAU
    } else if delta <= -std::f64::consts::PI {
        delta + TAU
    } else {
        delta
    }
}

/// Horizontal mirror of the vertical scroll participant (M05.3):
/// claims horizontal-dominant travel beyond slop.
pub(crate) struct HorizontalScrollRecognizer {
    state: GestureState,
}

impl HorizontalScrollRecognizer {
    pub(crate) fn new() -> Self {
        Self {
            state: GestureState::Pending,
        }
    }
}

impl GestureRecognizer for HorizontalScrollRecognizer {
    fn kind(&self) -> RecognizerKind {
        RecognizerKind::HorizontalScroll
    }

    fn state(&self) -> GestureState {
        self.state
    }

    fn on_move(&mut self, snapshot: &SequenceSnapshot) -> MoveVerdict {
        let (dx, dy) = snapshot.displacement();
        let (adx, ady) = (dx.unsigned_abs() as f32, dy.unsigned_abs() as f32);
        let slop = snapshot.slop_logical_px.max(0.0);
        if adx > slop && adx >= ady {
            self.state = GestureState::Accepted;
            MoveVerdict::Claim
        } else if ady > slop && ady > adx {
            self.state = GestureState::Rejected;
            MoveVerdict::Reject
        } else {
            MoveVerdict::Pending
        }
    }

    fn reject(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Rejected;
        }
    }

    fn on_cancel(&mut self) {
        if self.state == GestureState::Pending {
            self.state = GestureState::Cancelled;
        }
    }
}

/// Per-contact arbitration over registered participants, in
/// registration order (innermost control first). First claim wins;
/// all other pending participants are rejected immediately.
pub(crate) struct GestureArena {
    participants: Vec<Box<dyn GestureRecognizer>>,
    winner: Option<usize>,
}

impl GestureArena {
    pub(crate) fn new(participants: Vec<Box<dyn GestureRecognizer>>) -> Self {
        Self {
            participants,
            winner: None,
        }
    }

    pub(crate) fn winner(&self) -> Option<usize> {
        self.winner
    }

    pub(crate) fn winner_kind(&self) -> Option<RecognizerKind> {
        self.winner.map(|index| self.participants[index].kind())
    }

    pub(crate) fn kind_at(&self, index: usize) -> RecognizerKind {
        self.participants[index].kind()
    }

    pub(crate) fn has_kind(&self, kind: RecognizerKind) -> bool {
        self.participants.iter().any(|p| p.kind() == kind)
    }

    fn rejected_count(&self) -> usize {
        self.participants
            .iter()
            .filter(|p| p.state() == GestureState::Rejected)
            .count()
    }

    /// Evaluates one move. Returns the outcome and how many
    /// participants newly transitioned to `Rejected` (diagnostics).
    pub(crate) fn on_move(&mut self, snapshot: &SequenceSnapshot) -> (ArenaMove, usize) {
        let before = self.rejected_count();
        if let Some(index) = self.winner {
            return (ArenaMove::Claimed(index), 0);
        }
        for index in 0..self.participants.len() {
            if self.participants[index].on_move(snapshot) == MoveVerdict::Claim {
                self.winner = Some(index);
                for (other, participant) in self.participants.iter_mut().enumerate() {
                    if other != index {
                        participant.reject();
                    }
                }
                return (ArenaMove::Claimed(index), self.rejected_count() - before);
            }
        }
        let outcome = if !self.participants.is_empty()
            && self
                .participants
                .iter()
                .all(|p| p.state() == GestureState::Rejected)
        {
            ArenaMove::RejectedAll
        } else {
            ArenaMove::Pending
        };
        (outcome, self.rejected_count() - before)
    }

    /// Resolves release: a still-pending tap completes and its index
    /// is returned. Other recognizers keep their state.
    pub(crate) fn on_up(&mut self) -> Option<usize> {
        for (index, participant) in self.participants.iter_mut().enumerate() {
            if participant.kind() == RecognizerKind::Tap
                && participant.state() == GestureState::Pending
            {
                participant.on_up();
                return Some(index);
            }
        }
        None
    }

    /// Wheel takeover: tap and axis-drag lose immediately.
    pub(crate) fn incarnation_at(&self, index: usize) -> u64 {
        self.participants[index].incarnation()
    }

    pub(crate) fn detector_at(&self, index: usize) -> Option<crate::WidgetKey> {
        self.participants[index].detector().cloned()
    }

    pub(crate) fn tap_target_at(&self, index: usize) -> Option<TapTarget> {
        if self.participants[index].kind() != RecognizerKind::Tap {
            return None;
        }
        // TapRecognizer is the only Tap-kind participant; recover its
        // target through the detector accessor plus stored button id
        // is not retained here, so detector taps report their key and
        // button taps are identified by the caller via the pressed
        // button. Kept minimal: detector taps only.
        self.participants[index]
            .detector()
            .cloned()
            .map(TapTarget::Detector)
    }

    /// Pending long-press deadline for `detector`, if this arena has one.
    pub(crate) fn pending_long_press(&self, detector: &crate::WidgetKey) -> Option<u64> {
        self.participants.iter().find_map(|participant| {
            if participant.kind() == RecognizerKind::LongPress
                && participant.detector() == Some(detector)
                && participant.state() == GestureState::Pending
            {
                // Deadline is stored on the concrete recognizer; read
                // it back through a downcast-free accessor below.
                Some(participant.long_press_deadline()?)
            } else {
                None
            }
        })
    }

    /// Claims the pending long-press participant for `detector`
    /// (tick path): sets the winner and rejects the rest.
    /// Returns (participant index, newly rejected count).
    pub(crate) fn claim_long_press(
        &mut self,
        detector: &crate::WidgetKey,
    ) -> Option<(usize, usize)> {
        let before = self.rejected_count();
        let index = self.participants.iter().position(|participant| {
            participant.kind() == RecognizerKind::LongPress
                && participant.detector() == Some(detector)
                && participant.state() == GestureState::Pending
        })?;
        self.winner = Some(index);
        self.participants[index].settle_accepted();
        for (other, participant) in self.participants.iter_mut().enumerate() {
            if other != index {
                participant.reject();
            }
        }
        Some((index, self.rejected_count() - before))
    }

    /// Rejects every pending participant (collective formation).
    pub(crate) fn reject_all(&mut self) -> usize {
        let before = self.rejected_count();
        for participant in &mut self.participants {
            participant.reject();
        }
        self.winner = None;
        self.rejected_count() - before
    }

    pub(crate) fn reject_tap_and_drag(&mut self) -> usize {
        let before = self.rejected_count();
        for participant in &mut self.participants {
            if participant.kind() != RecognizerKind::VerticalScroll {
                participant.reject();
            }
        }
        self.rejected_count() - before
    }

    pub(crate) fn on_cancel(&mut self) {
        for participant in &mut self.participants {
            participant.on_cancel();
        }
    }
}

/// One tracked pointer contact and its arena.
pub(crate) struct PointerSequence {
    pub(crate) device: PointerDevice,
    pub(crate) is_primary: bool,
    pub(crate) start: (usize, usize),

    pub(crate) last: (usize, usize),
    pub(crate) arena: GestureArena,
    /// Whether the winner acceptance was already counted.
    pub(crate) winner_counted: bool,
    /// Detector keys hit at contact start, innermost first (M05.2).
    pub(crate) detectors: Vec<crate::WidgetKey>,
    /// Bounded velocity samples for this contact (M05.2).
    pub(crate) velocity: VelocityTracker,
    /// Innermost scroll container that accepted this contact's
    /// drag (M05.3 fling target), once known.
    pub(crate) scroll_target: Option<crate::ScrollId>,
    /// Focus destination of a touch that may still become a
    /// scroll: requested once the contact is a tap or a drag of
    /// the control, never when the scroll wins.
    pub(crate) deferred_focus: Option<crate::WidgetKey>,
}
