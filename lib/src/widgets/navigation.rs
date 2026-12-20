//! Typed navigation stack (Phase 07D).
//!
//! [`Navigator`] owns a stack of typed screens (usually an
//! application enum) plus an optional pending result. It is
//! a plain value: applications store it in their `App`
//! struct or in widget state, mutate it from click/back
//! handlers, and read `current()` during builds. There is
//! no global navigation state and no string route names —
//! screens are Rust values.
//!
//! Section navigation is just more instances: an app can
//! keep one `Navigator` per tab/section, each preserving
//! its own history. Returning to a screen preserves it
//! because widget state is keyed (`WidgetKey`), scroll by
//! `ScrollId`, and bindings are re-registered each build;
//! navigation itself never resets those stores.
//!
//! Transitions (Phase 07F): every mutating operation
//! records a [`NavTransition`] (kind, from, to) readable
//! once via `take_transition`. Apps render it with
//! `AnimatedSwitcher`/`transition_pair`: the incoming
//! screen (`current()`) is the live one — its state,
//! bindings and events are active and it is painted (and
//! hit-tested) on top — while the outgoing screen is a
//! snapshot retained only until its transition completes.
//! Consecutive operations simply overwrite the record and
//! retarget the switcher from the current incoming view;
//! Back goes through the same `pop` path.
//!
//! M08.1 composition: [`Navigator::transition_token`]
//! derives the single `SwitchTransition` vocabulary and
//! a monotonic switch token from the last operation
//! (Push → `Slide`, Pop → `SlideBack`, Replace →
//! `Fade`), and [`Navigator::switcher`] wires both into
//! an `AnimatedSwitcher`. [`bind_navigator_back`]
//! registers the navigator's pop in the Runtime Back
//! chain (after IME and topmost-overlay bindings by
//! registration order, before `Application::on_back`).

use std::sync::Mutex;

use super::animation::{AnimatedSwitcher, AnimationSpec, SwitchTransition};
use super::reactive::Signal;
use super::state::BuildContext;
use super::{Widget, WidgetKey};

/// A typed stack of screens with an optional result slot.
///
/// `S` is the screen type (typically an enum), `R` the
/// result type a popped screen hands back (`()` when
/// results are not used).
/// What kind of navigation just happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavKind {
    Push,
    Pop,
    Replace,
}

/// A recorded navigation change (Phase 07F): the screen
/// left (`from`), the screen now active (`to`) and how.
#[derive(Clone, Debug, PartialEq)]
pub struct NavTransition<S> {
    pub kind: NavKind,
    pub from: S,
    pub to: S,
}

pub struct Navigator<S, R = ()> {
    stack: Vec<S>,
    /// Stable identity per stack entry (M08.5), aligned
    /// with `stack`: two entries holding equal route
    /// values still own distinct ids, so scoped state
    /// never leaks between them.
    entry_ids: Vec<u64>,
    next_entry_id: u64,
    result: Mutex<Option<R>>,
    transition: Mutex<Option<NavTransition<S>>>,
    /// Monotonic operations counter backing
    /// `transition_token` (M08.1): every recorded
    /// operation bumps it, so switchers see a fresh
    /// key exactly once per operation.
    transition_seq: Mutex<u64>,
}

impl<S, R> Clone for Navigator<S, R>
where
    S: Clone,
    R: Clone + Send,
{
    fn clone(&self) -> Self {
        Self {
            stack: self.stack.clone(),
            entry_ids: self.entry_ids.clone(),
            next_entry_id: self.next_entry_id,
            result: Mutex::new(self.lock_result().clone()),
            transition: Mutex::new(self.lock_transition().clone()),
            transition_seq: Mutex::new(*self.lock_seq()),
        }
    }
}

impl<S: Clone + PartialEq, R: Send> Navigator<S, R> {
    /// Creates a navigator rooted at `root` (depth 1).
    pub fn new(root: S) -> Self {
        Self {
            stack: vec![root],
            entry_ids: vec![0],
            next_entry_id: 1,
            result: Mutex::new(None),
            transition: Mutex::new(None),
            transition_seq: Mutex::new(0),
        }
    }

    fn record(&self, kind: NavKind, from: S, to: S) {
        *self.lock_transition() = Some(NavTransition { kind, from, to });
        let mut seq = self.lock_seq();
        *seq = seq.wrapping_add(1);
    }

    /// `(switch_key, transition)` for [`AnimatedSwitcher`]
    /// derived from the last recorded operation (M08.1):
    /// Push → `Slide`, Pop → `SlideBack`, Replace →
    /// `Fade`. The token is stable across builds until
    /// the next operation (peek semantics: it does not
    /// consume the record), and `0` with `None` before
    /// the first operation.
    pub fn transition_token(&self) -> (u64, SwitchTransition) {
        let kind = match self.lock_transition().as_ref() {
            None => SwitchTransition::None,
            Some(recorded) => match recorded.kind {
                NavKind::Push => SwitchTransition::Slide,
                NavKind::Pop => SwitchTransition::SlideBack,
                NavKind::Replace => SwitchTransition::Fade,
            },
        };
        (*self.lock_seq(), kind)
    }

    /// A configured [`AnimatedSwitcher`] for the current
    /// screen: token and transition derived by
    /// [`Navigator::transition_token`]; the caller builds
    /// it with `.build(ctx)`. The incoming screen is
    /// live/hit-tested; the outgoing one is a snapshot
    /// until the transition completes.
    pub fn switcher(
        &self,
        key: WidgetKey,
        spec: AnimationSpec,
        child: impl Widget,
    ) -> AnimatedSwitcher {
        let (token, kind) = self.transition_token();
        AnimatedSwitcher::new(key)
            .spec(spec)
            .transition(kind)
            .switch_key(token)
            .child(child)
    }

    /// Takes the last recorded transition, if any (read
    /// once; consecutive operations overwrite it).
    pub fn take_transition(&self) -> Option<NavTransition<S>> {
        self.lock_transition().take()
    }

    /// Peeks at the last recorded transition.
    pub fn peek_transition(&self) -> Option<NavTransition<S>> {
        self.lock_transition().clone()
    }

    /// The active (top) screen.
    pub fn current(&self) -> &S {
        self.stack
            .last()
            .expect("navigator stack is never empty (root cannot be popped)")
    }

    /// Full history, root first, active last.
    pub fn history(&self) -> &[S] {
        &self.stack
    }

    /// Stack depth including the root.
    pub fn len(&self) -> usize {
        self.stack.len()
    }

    pub fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }

    /// True when `pop` would leave the root.
    pub fn can_pop(&self) -> bool {
        self.stack.len() > 1
    }

    fn fresh_entry_id(&mut self) -> u64 {
        let id = self.next_entry_id;
        self.next_entry_id = self.next_entry_id.wrapping_add(1);
        id
    }

    /// Pushes a screen on top with a fresh entry identity.
    pub fn push(&mut self, screen: S) {
        let from = self.current().clone();
        self.record(NavKind::Push, from, screen.clone());
        self.stack.push(screen);
        let id = self.fresh_entry_id();
        self.entry_ids.push(id);
    }

    /// Stable identity of the active entry.
    pub fn current_entry_id(&self) -> u64 {
        *self
            .entry_ids
            .last()
            .expect("navigator stack is never empty (root cannot be popped)")
    }

    /// Stable identities of every entry, root first —
    /// aligned with [`Navigator::history`].
    pub fn entry_ids(&self) -> &[u64] {
        &self.entry_ids
    }

    /// Replaces the active screen without changing depth.
    pub fn replace(&mut self, screen: S) {
        if let Some(from) = self.stack.last().cloned() {
            self.record(NavKind::Replace, from, screen.clone());
            if let Some(top) = self.stack.last_mut() {
                *top = screen;
            }
            // A replaced entry is a new identity: the old
            // entry's preserved state is reclaimed.
            let id = self.fresh_entry_id();
            if let Some(slot) = self.entry_ids.last_mut() {
                *slot = id;
            }
        } else {
            self.stack.push(screen);
            let id = self.fresh_entry_id();
            self.entry_ids.push(id);
        }
    }

    /// Pops the active screen, returning it. At the root
    /// this is a no-op returning `None` (the root is never
    /// popped; hosts may exit when they see `None`).
    pub fn pop(&mut self) -> Option<S> {
        if self.can_pop() {
            let popped = self.stack.pop().expect("can_pop checked");
            self.entry_ids.pop();
            self.record(NavKind::Pop, popped.clone(), self.current().clone());
            Some(popped)
        } else {
            None
        }
    }

    /// Alias for `pop` (system Back semantics).
    pub fn back(&mut self) -> Option<S> {
        self.pop()
    }

    /// Pops the active screen and stores `result` for the
    /// screen underneath to consume with `take_result`.
    /// At the root nothing is popped or stored.
    pub fn pop_with_result(&mut self, result: R) -> Option<S> {
        let popped = self.pop()?;
        *self.lock_result() = Some(result);
        Some(popped)
    }

    /// Pops until `target` is active. Returns `false`
    /// (without changing anything) when `target` is not in
    /// the history. Already-active targets are a no-op
    /// returning `true`.
    pub fn pop_to(&mut self, target: &S) -> bool {
        let Some(index) = self.stack.iter().position(|screen| screen == target) else {
            return false;
        };
        if index + 1 < self.stack.len() {
            let from = self.current().clone();
            self.record(NavKind::Pop, from, self.stack[index].clone());
        }
        self.stack.truncate(index + 1);
        self.entry_ids.truncate(index + 1);
        true
    }

    /// Pops everything above the root; returns how many
    /// screens were popped.
    pub fn pop_to_root(&mut self) -> usize {
        let popped = self.stack.len().saturating_sub(1);
        if popped > 0 {
            let from = self.current().clone();
            self.record(NavKind::Pop, from, self.stack[0].clone());
        }
        self.stack.truncate(1);
        self.entry_ids.truncate(1);
        popped
    }

    /// Takes the pending result, if any. Callable from
    /// `build` (`&self`) through the interior lock; the
    /// value is delivered exactly once.
    pub fn take_result(&self) -> Option<R> {
        self.lock_result().take()
    }

    /// Drops any pending result without consuming it.
    pub fn clear_result(&self) {
        *self.lock_result() = None;
    }
}

impl<S, R: Send> Navigator<S, R> {
    fn lock_transition(&self) -> std::sync::MutexGuard<'_, Option<NavTransition<S>>> {
        self.transition
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock_seq(&self) -> std::sync::MutexGuard<'_, u64> {
        self.transition_seq
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock_result(&self) -> std::sync::MutexGuard<'_, Option<R>> {
        self.result
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl<S: Clone + PartialEq + Default, R: Send> Default for Navigator<S, R> {
    fn default() -> Self {
        Self::new(S::default())
    }
}

impl<S: Clone, R: Clone + Send> Navigator<S, R> {
    /// Clones the pending result without consuming it.
    pub fn peek_result(&self) -> Option<R> {
        self.lock_result().clone()
    }
}

/// Application router over [`Navigator`]: the named surface
/// for the Flutter-style declaration (`initialRoute` +
/// `getPages` roles) without string routes or global state.
///
/// The app owns one `Router` value — typically inside a
/// `Signal` in an `app!`/`Home` build, or a field of an
/// `Application` struct — plus a page dispatch function:
///
/// ```ignore
/// #[derive(Clone, PartialEq)]
/// enum AppRoute { Counter, About }
///
/// fn page(ctx: &mut BuildContext, route: &AppRoute) -> View {
///     match route {
///         AppRoute::Counter => counter_page(ctx),
///         AppRoute::About => about_page(ctx),
///     }
/// }
///
/// // In a build:
/// let router = ctx.signal(&ctx.local_key("router"),
///     || Router::new(AppRoute::Counter));
/// let current = ctx.observe(&router);
/// current.view(ctx, page) // or `view_animated` for transitions
/// // In a click handler:
/// router.update(|r| r.push(AppRoute::About));
/// router.update(|r| { r.pop(); });
/// ```
///
/// Routes are typed Rust values (payloads included), so
/// arguments travel in the enum variant itself; string
/// paths/deep links remain an app-owned mapping
/// (`path()`/`from_path()`) when wanted. The stack, entry
/// identities, transitions and results are exactly the
/// [`Navigator`] semantics — `Router` adds no second store.
pub struct Router<S, R = ()> {
    navigator: Navigator<S, R>,
}

impl<S: Clone, R: Clone + Send> Clone for Router<S, R> {
    fn clone(&self) -> Self {
        Self {
            navigator: self.navigator.clone(),
        }
    }
}

impl<S: Clone + PartialEq, R: Send> Router<S, R> {
    /// Creates a router rooted at the initial route.
    pub fn new(initial: S) -> Self {
        Self {
            navigator: Navigator::new(initial),
        }
    }

    /// The underlying typed stack (escape hatch for
    /// `bind_navigator_back`, swipe-back and preservation
    /// helpers that take a `Navigator`).
    pub fn navigator(&self) -> &Navigator<S, R> {
        &self.navigator
    }

    /// Mutable access to the underlying stack.
    pub fn navigator_mut(&mut self) -> &mut Navigator<S, R> {
        &mut self.navigator
    }

    /// The active (top) route.
    pub fn current(&self) -> &S {
        self.navigator.current()
    }

    /// Full history, root first, active last.
    pub fn history(&self) -> &[S] {
        self.navigator.history()
    }

    /// Stack depth including the root.
    pub fn len(&self) -> usize {
        self.navigator.len()
    }

    pub fn is_empty(&self) -> bool {
        self.navigator.is_empty()
    }

    /// True when `pop` would leave the root.
    pub fn can_pop(&self) -> bool {
        self.navigator.can_pop()
    }

    /// Stable identity of the active entry (state scoping).
    pub fn current_entry_id(&self) -> u64 {
        self.navigator.current_entry_id()
    }

    /// Pushes a route on top with a fresh entry identity.
    pub fn push(&mut self, route: S) {
        self.navigator.push(route);
    }

    /// Replaces the active route without changing depth.
    pub fn replace(&mut self, route: S) {
        self.navigator.replace(route);
    }

    /// Pops the active route (`None` at the root).
    pub fn pop(&mut self) -> Option<S> {
        self.navigator.pop()
    }

    /// Alias for `pop` (system Back semantics).
    pub fn back(&mut self) -> Option<S> {
        self.navigator.back()
    }

    /// Pops and stores `result` for the route underneath.
    pub fn pop_with_result(&mut self, result: R) -> Option<S> {
        self.navigator.pop_with_result(result)
    }

    /// Pops until `target` is active.
    pub fn pop_to(&mut self, target: &S) -> bool {
        self.navigator.pop_to(target)
    }

    /// Pops everything above the root.
    pub fn pop_to_root(&mut self) -> usize {
        self.navigator.pop_to_root()
    }

    /// Takes the pending result delivered exactly once.
    pub fn take_result(&self) -> Option<R> {
        self.navigator.take_result()
    }

    /// Drops any pending result without consuming it.
    pub fn clear_result(&self) {
        self.navigator.clear_result();
    }

    /// `(switch_key, transition)` of the last navigation.
    pub fn transition_token(&self) -> (u64, SwitchTransition) {
        self.navigator.transition_token()
    }

    /// Peeks at the last recorded transition.
    pub fn peek_transition(&self) -> Option<NavTransition<S>> {
        self.navigator.peek_transition()
    }

    /// Takes the last recorded transition (read once).
    pub fn take_transition(&self) -> Option<NavTransition<S>> {
        self.navigator.take_transition()
    }

    /// Builds the active page by dispatching the current
    /// route through the app's page function (the
    /// `getPages` role): `page(ctx, route) -> View`.
    pub fn view(
        &self,
        ctx: &mut BuildContext,
        page: impl FnOnce(&mut BuildContext, &S) -> crate::View,
    ) -> crate::View {
        page(ctx, self.current())
    }

    /// Like [`Router::view`], wrapping the page in the
    /// stack's `AnimatedSwitcher` so Push/Pop/Replace play
    /// their `Slide`/`SlideBack`/`Fade` transitions.
    pub fn view_animated(
        &self,
        ctx: &mut BuildContext,
        key: WidgetKey,
        spec: AnimationSpec,
        page: impl FnOnce(&mut BuildContext, &S) -> crate::View,
    ) -> crate::View {
        let child = page(ctx, self.current());
        self.navigator.switcher(key, spec, child).build(ctx)
    }
}

impl<S: Clone, R: Clone + Send> Router<S, R> {
    /// Clones the pending result without consuming it.
    pub fn peek_result(&self) -> Option<R> {
        self.navigator.peek_result()
    }
}

/// Route-stack equality: same history and entry identities.
/// Pending results, transition records and the operation
/// counter are delivery state, not navigation content.
/// This is what lets a `Router`/`Navigator` live in a
/// `Signal` (change detection compares before/after).
impl<S: PartialEq, R> PartialEq for Navigator<S, R> {
    fn eq(&self, other: &Self) -> bool {
        self.stack == other.stack && self.entry_ids == other.entry_ids
    }
}

impl<S: PartialEq, R> PartialEq for Router<S, R> {
    fn eq(&self, other: &Self) -> bool {
        self.navigator == other.navigator
    }
}

impl<S: Clone + PartialEq + Default, R: Send> Default for Router<S, R> {
    fn default() -> Self {
        Self::new(S::default())
    }
}

/// Registers this navigator's `pop` in the Runtime Back
/// chain for the state claimed under `key` (M08.1):
/// the handler runs in reverse registration order among
/// `bind_back` bindings, so register overlays after it
/// to let them take precedence (the canonical order is
/// IME → topmost overlay → deepest navigator →
/// `Application::on_back`). Consumed at most once per
/// Back press: returns `true` exactly when a screen was
/// popped.
pub fn bind_navigator_back<S, R, State>(
    ctx: &mut BuildContext,
    key: WidgetKey,
    mut extract: impl FnMut(&mut State) -> &mut Navigator<S, R> + Send + 'static,
) where
    S: Clone + PartialEq,
    R: Send,
    State: 'static,
{
    ctx.bind_back(key, move |state: &mut State| extract(state).pop().is_some());
}

/// Progress fraction at or above which releasing a
/// swipe-back gesture commits the pop (M08.4 policy).
pub const SWIPE_COMMIT_PROGRESS: f32 = 0.5;
/// Release speed (logical px/s along the gesture axis)
/// that commits even below [`SWIPE_COMMIT_PROGRESS`],
/// provided progress reached [`SWIPE_COMMIT_MIN_PROGRESS`].
pub const SWIPE_COMMIT_VELOCITY: f32 = 500.0;
/// Minimum progress for the velocity-based commit.
pub const SWIPE_COMMIT_MIN_PROGRESS: f32 = 0.15;

struct SwipeInner {
    progress: Signal<f32>,
    decision: Mutex<Option<bool>>,
    active: std::sync::atomic::AtomicBool,
    start_x: Mutex<f32>,
    start_progress: Mutex<f32>,
}

/// Shared state for an interactive swipe-back gesture
/// (M08.4): scrub callbacks write progress through the
/// signal (builds observe it, so updates invalidate
/// exactly the observing owner — root or its retained
/// region), while the release decision is consumed
/// exactly once by the build that commits or cancels
/// the pop. Navigation history is untouched until a
/// commit decision is consumed.
#[derive(Clone)]
pub struct SwipeBackHandle {
    inner: std::sync::Arc<SwipeInner>,
}

impl Default for SwipeBackHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl SwipeBackHandle {
    pub fn new() -> Self {
        Self {
            inner: std::sync::Arc::new(SwipeInner {
                progress: Signal::new(0.0),
                decision: Mutex::new(None),
                active: std::sync::atomic::AtomicBool::new(false),
                start_x: Mutex::new(0.0),
                start_progress: Mutex::new(0.0),
            }),
        }
    }

    /// The progress signal builds should observe.
    pub fn progress_signal(&self) -> &Signal<f32> {
        &self.inner.progress
    }

    /// Whether a scrub gesture is currently driving.
    pub fn is_active(&self) -> bool {
        self.inner.active.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Takes the release decision (`true` = commit the
    /// pop), clearing it so it is consumed exactly once.
    pub fn take_decision(&self) -> Option<bool> {
        self.inner
            .decision
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    fn set_active(&self, active: bool) {
        self.inner
            .active
            .store(active, std::sync::atomic::Ordering::SeqCst);
    }

    fn set_decision(&self, commit: bool) {
        *self
            .inner
            .decision
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(commit);
    }
}

/// Builds the swipe-back detector around `child`:
/// horizontal drags scrub `controller` (paused while
/// driving; on release it plays forward to commit or
/// reverses back to cancel), normalized by the logical
/// viewport `width`. Attach it to the navigated surface
/// only when a pop is available. Inner controls keep
/// gesture priority: the detector only receives
/// contacts not already claimed inside its subtree (a
/// modal barrier above it blocks it entirely), and the
/// axis-locked drag recognizer leaves vertical scrolls
/// to their owners.
pub fn swipe_back_detector(
    key: WidgetKey,
    controller: super::animation::AnimationController,
    width: f32,
    handle: SwipeBackHandle,
    child: impl Widget,
) -> super::gesture_detector::GestureDetector {
    let width = width.max(1.0);
    let start_controller = controller.clone();
    let start_handle = handle.clone();
    let update_controller = controller.clone();
    let update_handle = handle.clone();
    let end_controller = controller.clone();
    let end_handle = handle.clone();
    let cancel_controller = controller.clone();
    let cancel_handle = handle.clone();
    super::gesture_detector::GestureDetector::new()
        .key(key)
        .on_drag_start(move |event| {
            *start_handle
                .inner
                .start_x
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = event.position.0;
            *start_handle
                .inner
                .start_progress
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = start_controller.progress();
            if start_controller.direction() < 0 {
                start_controller.reverse();
            }
            start_controller.pause();
            start_handle.set_active(true);
            *start_handle
                .inner
                .decision
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        })
        .on_drag_update(move |event| {
            let start_x = *update_handle
                .inner
                .start_x
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let start_progress = *update_handle
                .inner
                .start_progress
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let progress = (start_progress + (event.position.0 - start_x) / width).clamp(0.0, 1.0);
            update_controller.seek(progress);
            update_controller.pause();
            update_handle.inner.progress.set(progress);
        })
        .on_drag_end(move |event| {
            let progress = end_controller.progress();
            let signed_velocity = event.velocity.0;
            let commit = progress >= SWIPE_COMMIT_PROGRESS
                || (progress >= SWIPE_COMMIT_MIN_PROGRESS
                    && signed_velocity >= SWIPE_COMMIT_VELOCITY);
            end_handle.set_active(false);
            end_handle.set_decision(commit);
            if commit {
                end_controller.play();
            } else {
                end_controller.reverse();
            }
        })
        .on_cancel(move |_event| {
            cancel_handle.set_active(false);
            cancel_handle.set_decision(false);
            cancel_controller.reverse();
        })
        .child(child)
}

/// Scoped widget key for one navigation entry (M08.5):
/// `base` under scope `"<base>#route/<entry>/"`, so two
/// entries holding equal route values claim disjoint
/// state, and the suffix `RoutePreservation` registers
/// for retention matches exactly this entry.
pub fn route_key(entry: u64, key: &WidgetKey) -> WidgetKey {
    WidgetKey::new(
        format!("{}#route/{entry}/", key.scope()),
        key.name().to_string(),
    )
}

#[derive(Default)]
struct SavedRoute {
    scroll: std::collections::HashMap<crate::ScrollId, usize>,
    focus: Option<WidgetKey>,
}

struct PreservationInner {
    last_entry: Option<u64>,
    saved: std::collections::HashMap<u64, SavedRoute>,
}

/// Opt-in route-state preservation (M08.5): call
/// [`RoutePreservation::prepare`] at the start of every
/// build that renders the navigator's current route.
/// Offstage entries keep their entry-scoped claims
/// (see [`route_key`]) without being built — no hit
/// areas, focus destinations, accessibility nodes,
/// layout or draw work — while the active entry saves
/// scroll/focus snapshots on switch-away and restores
/// them (clamped by the frame, validated by the focus
/// registry) on return. Retention is bounded: only the
/// `max_preserved` most recent offstage entries retain
/// their scoped state; older entries are reclaimed by
/// the usual StateStore GC. When an offstage route
/// receives a reactive update it simply stays stale
/// until it becomes active again (no offstage rebuilds).
#[derive(Clone)]
pub struct RoutePreservation {
    max_preserved: usize,
    scroll_ids: Vec<crate::ScrollId>,
    inner: std::sync::Arc<std::sync::Mutex<PreservationInner>>,
}

impl RoutePreservation {
    pub fn new(max_preserved: usize, scroll_ids: Vec<crate::ScrollId>) -> Self {
        Self {
            max_preserved,
            scroll_ids,
            inner: std::sync::Arc::new(std::sync::Mutex::new(PreservationInner {
                last_entry: None,
                saved: std::collections::HashMap::new(),
            })),
        }
    }

    /// Per-build entry point: snapshots the outgoing
    /// entry on switch, restores the incoming one, prunes
    /// snapshots of removed entries, and registers
    /// retention suffixes for preserved offstage entries.
    /// Returns the current entry id (for `route_key`).
    pub fn prepare(&self, ctx: &mut BuildContext, current_entry: u64, entry_ids: &[u64]) -> u64 {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if inner.last_entry != Some(current_entry) {
            if let Some(previous) = inner.last_entry {
                let mut saved = SavedRoute {
                    focus: ctx.focused_widget().cloned(),
                    ..SavedRoute::default()
                };
                for id in &self.scroll_ids {
                    saved.scroll.insert(*id, ctx.scroll_offset(*id));
                }
                inner.saved.insert(previous, saved);
            }
            if let Some(saved) = inner.saved.get(&current_entry) {
                for (id, offset) in &saved.scroll {
                    let delta = *offset as i64 - ctx.scroll_offset(*id) as i64;
                    if delta != 0 {
                        ctx.queue_scroll_adjustment(*id, (0.0, delta as f32));
                    }
                }
                if let Some(focus) = &saved.focus {
                    ctx.request_focus(focus);
                }
            }
            inner.last_entry = Some(current_entry);
        }
        // Reclaim snapshots of entries that left history.
        inner.saved.retain(|id, _| entry_ids.contains(id));
        // Bound: keep snapshots of the current entry plus
        // the most recent `max_preserved` offstage entries.
        let offstage: Vec<u64> = entry_ids
            .iter()
            .copied()
            .filter(|id| *id != current_entry)
            .collect();
        let keep_from = offstage.len().saturating_sub(self.max_preserved);
        let kept: std::collections::HashSet<u64> = offstage[keep_from..]
            .iter()
            .copied()
            .chain(std::iter::once(current_entry))
            .collect();
        inner.saved.retain(|id, _| kept.contains(id));
        for id in &offstage[keep_from..] {
            ctx.retain_scope_suffix(&format!("#route/{id}/"));
        }
        current_entry
    }
}
