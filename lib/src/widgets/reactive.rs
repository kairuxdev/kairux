//! Reactive values (Phase 07E): typed signals, derived
//! values and subscriptions on top of the existing widget
//! state store — not a second state system.
//!
//! A [`Signal`] is a cloneable handle to one observable
//! value. Signals are normally claimed per widget key with
//! `BuildContext::signal`, which installs the Runtime
//! invalidation notifier: an effective `set` merges a
//! rebuild into the Runtime's pending invalidation (the
//! existing consolidation mechanism — multiple sets before
//! a flush still cause a single root rebuild; there is no
//! granular per-widget rebuild while the Runtime rebuilds
//! the root, it just reuses the incremental layout cache).
//!
//! Widgets read signals during builds through
//! `BuildContext::observe`, which subscribes the build to
//! the signal for exactly one build cycle: subscriptions
//! from the previous applied build are dropped when the
//! next build applies, so disappearing widgets release
//! their subscriptions automatically. Long-lived
//! subscriptions can also be held explicitly via
//! [`Signal::subscribe`]; the returned [`Subscription`]
//! unsubscribes on drop, including when widget state
//! holding it is garbage-collected.
//!
//! [`Computed`] is a memoized derived value over signals
//! (pull-based): it recomputes only when a dependency
//! version changed since the last read. Dependency graphs
//! are built bottom-up (deps are fixed at construction),
//! so cycles cannot be constructed.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Monotonic cell ids (RT-15/RT-05): identities must never be
/// raw addresses — a dropped cell's address can be reused by a
/// new allocation, silently colliding in dedup/generation maps.
static NEXT_CELL_ID: AtomicU64 = AtomicU64::new(1);

fn next_cell_id() -> u64 {
    NEXT_CELL_ID.fetch_add(1, Ordering::SeqCst)
}

thread_local! {
    /// Cell ids whose user closure is currently running on this
    /// thread (RT-21 reentrancy detection, debug builds).
    static CLOSURE_ACCESS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// Marks `id` as being accessed through a user closure on this
/// thread; entering the same cell again while marked is a
/// reentrant access that would deadlock on its non-reentrant
/// mutex (asserted in debug builds).
// Read only by the debug-assertions tracking below.
#[cfg_attr(not(debug_assertions), allow(dead_code))]
struct AccessGuard {
    id: u64,
}

impl AccessGuard {
    fn enter(id: u64) -> Self {
        #[cfg(debug_assertions)]
        CLOSURE_ACCESS.with(|access| {
            let mut access = access.borrow_mut();
            debug_assert!(
                !access.contains(&id),
                "reentrant access to the same Signal/Computed from inside its own \
                 with/update closure would deadlock; read via get() outside the \
                 closure or from another thread"
            );
            access.push(id);
        });
        Self { id }
    }
}

impl Drop for AccessGuard {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        CLOSURE_ACCESS.with(|access| {
            let mut access = access.borrow_mut();
            if let Some(position) = access.iter().rposition(|active| *active == self.id) {
                access.remove(position);
            }
        });
    }
}

/// Erased version source for [`Computed`] dependencies.
pub trait SignalSource: Send + Sync {
    /// Monotonic version stamp, bumped on effective change.
    fn version(&self) -> u64;
    /// Subscribes `callback` to future changes; the returned
    /// guard unsubscribes on drop (as `Box<dyn Any>` so mixed
    /// signal types can share one guard list).
    fn subscribe_erased(
        &self,
        callback: Arc<dyn Fn() + Send + Sync>,
    ) -> Box<dyn std::any::Any + Send>;
}

type Listener = Arc<dyn Fn() + Send + Sync>;

struct Inner<T> {
    /// Monotonic cell id (RT-05/RT-15), never an address.
    id: u64,
    state: Mutex<(T, u64)>,
    // Listeners are value-less pings (called after the
    // value lock is released, so they may re-read the
    // signal); subscribers that need the value call
    // `get`/`with` themselves.
    listeners: Mutex<Vec<(u64, Listener)>>,
    next_listener: AtomicU64,
    notifier: Mutex<Option<std::sync::Weak<dyn Fn() + Send + Sync>>>,
}

/// A cloneable handle to an observable value.
pub struct Signal<T> {
    inner: Arc<Inner<T>>,
}

impl<T> Clone for Signal<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<T> Signal<T> {
    pub fn new(value: T) -> Self {
        Self {
            inner: Arc::new(Inner {
                id: next_cell_id(),
                state: Mutex::new((value, 0)),
                listeners: Mutex::new(Vec::new()),
                next_listener: AtomicU64::new(1),
                notifier: Mutex::new(None),
            }),
        }
    }

    /// Stable identity of the underlying cell (for erased
    /// dependency bookkeeping; not the version). Monotonic per
    /// allocation (RT-15): never an address, so a dropped
    /// signal's identity cannot collide with a later cell.
    pub(crate) fn identity(&self) -> usize {
        self.inner.id as usize
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, (T, u64)> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Clones the current value.
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.lock_state().0.clone()
    }

    /// Reads the current value without cloning it. The
    /// closure runs while the cell lock is held (RT-21): it
    /// must not access this same signal — that would deadlock
    /// (asserted in debug builds). Use `get` first (clone-out)
    /// when the closure needs to touch this signal.
    pub fn with<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        let _guard = AccessGuard::enter(self.inner.id);
        read(&self.lock_state().0)
    }

    pub fn version(&self) -> u64 {
        self.lock_state().1
    }

    /// Number of live subscriptions (diagnostics/tests).
    pub fn subscriber_count(&self) -> usize {
        self.inner
            .listeners
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// Applied and staged claims share a lease. The cell alone must
    /// never keep an unmounted component's runtime or hub alive.
    pub(crate) fn install_notifier(&self, notifier: Listener) -> Listener {
        let mut slot = self
            .inner
            .notifier
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(active) = slot.as_ref().and_then(std::sync::Weak::upgrade) {
            return active;
        }
        *slot = Some(Arc::downgrade(&notifier));
        notifier
    }

    fn notify(&self) {
        let listeners = self
            .inner
            .listeners
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|(_, callback)| callback.clone())
            .collect::<Vec<_>>();
        for callback in &listeners {
            callback();
        }
        let notifier = self
            .inner
            .notifier
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .and_then(std::sync::Weak::upgrade);
        if let Some(notifier) = notifier {
            notifier();
        }
    }

    /// Subscribes to future changes (value-less ping; read
    /// the new value with `get`/`with`). The callback runs
    /// synchronously on the thread calling `set`/`update`;
    /// keep it cheap (invalidation merges are ideal).
    pub fn subscribe(&self, callback: impl Fn() + Send + Sync + 'static) -> Subscription<T> {
        let id = self.inner.next_listener.fetch_add(1, Ordering::SeqCst);
        self.inner
            .listeners
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((id, Arc::new(callback)));
        Subscription {
            inner: self.inner.clone(),
            id,
            _marker: std::marker::PhantomData,
        }
    }

    /// Replaces the value; returns whether it effectively
    /// changed (and therefore notified). Equal values are a
    /// no-op: no version bump, no notifications.
    pub fn set(&self, value: T) -> bool
    where
        T: PartialEq,
    {
        let changed = {
            let mut state = self.lock_state();
            if state.0 == value {
                return false;
            }
            state.0 = value;
            state.1 = state.1.wrapping_add(1);
            true
        };
        if changed {
            self.notify();
        }
        changed
    }

    /// Mutates the value in place and always notifies
    /// (the closure may leave the value unchanged; prefer
    /// `set` when equality is known). The closure runs while
    /// the cell lock is held (RT-21): it must not access this
    /// same signal (deadlock; asserted in debug builds).
    pub fn update(&self, mutate: impl FnOnce(&mut T)) {
        {
            let _guard = AccessGuard::enter(self.inner.id);
            let mut state = self.lock_state();
            mutate(&mut state.0);
            state.1 = state.1.wrapping_add(1);
        }
        self.notify();
    }
}

impl<T: Send + Sync + 'static> SignalSource for Signal<T> {
    fn version(&self) -> u64 {
        self.version()
    }

    fn subscribe_erased(
        &self,
        callback: Arc<dyn Fn() + Send + Sync>,
    ) -> Box<dyn std::any::Any + Send> {
        Box::new(self.subscribe(move || callback()))
    }
}

/// RAII subscription guard: dropping it unsubscribes.
pub struct Subscription<T> {
    inner: Arc<Inner<T>>,
    id: u64,
    _marker: std::marker::PhantomData<fn() -> T>,
}

impl<T> Drop for Subscription<T> {
    fn drop(&mut self) {
        if let Ok(mut listeners) = self.inner.listeners.lock() {
            listeners.retain(|(id, _)| *id != self.id);
        } else if let Err(poisoned) = self.inner.listeners.lock() {
            poisoned.into_inner().retain(|(id, _)| *id != self.id);
        }
    }
}

/// Memoized derived value over signal dependencies.
pub struct Computed<T> {
    inner: Arc<ComputedInner<T>>,
}

struct ComputedInner<T> {
    /// Monotonic cell id (RT-15), never a handle address.
    id: u64,
    deps: Vec<Arc<dyn SignalSource>>,
    compute: Arc<dyn Fn() -> T + Send + Sync>,
    cache: Mutex<Option<(u64, T)>>,
}

impl<T> Clone for Computed<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<T> Computed<T> {
    pub fn new(
        deps: Vec<Arc<dyn SignalSource>>,
        compute: impl Fn() -> T + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Arc::new(ComputedInner {
                id: next_cell_id(),
                deps,
                compute: Arc::new(compute),
                cache: Mutex::new(None),
            }),
        }
    }

    /// Derived from a single signal.
    pub fn from_signal<S>(
        signal: &Signal<S>,
        compute: impl Fn(&S) -> T + Send + Sync + 'static,
    ) -> Self
    where
        S: Clone + Send + Sync + 'static,
    {
        let source: Arc<dyn SignalSource> = Arc::new(signal.clone());
        let signal = signal.clone();
        Self::new(vec![source], move || compute(&signal.get()))
    }

    /// Stable identity of the underlying cell (RT-15):
    /// monotonic per allocation, never the handle's address —
    /// temporary computeds at a reused stack slot must not
    /// collide in `observe_computed` dedup bookkeeping.
    pub(crate) fn identity(&self) -> usize {
        self.inner.id as usize
    }

    fn combined_version(&self) -> u64 {
        let mut stamp: u64 = 0;
        for dep in &self.inner.deps {
            stamp = stamp
                .wrapping_add(dep.version())
                .wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
        stamp
    }

    /// Current derived value, recomputed only when a
    /// dependency version changed since the last read.
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.with(|value| value.clone())
    }

    pub fn with<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        // The read closure runs under the cache lock on both
        // paths below (RT-21): reentering this computed from
        // inside it would deadlock (asserted in debug builds).
        let _guard = AccessGuard::enter(self.inner.id);
        let stamp = self.combined_version();
        {
            let cache = self
                .inner
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some((cached_stamp, value)) = cache.as_ref()
                && *cached_stamp == stamp
            {
                return read(value);
            }
        }
        let value = (self.inner.compute)();
        let mut cache = self
            .inner
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Another thread may have recomputed meanwhile;
        // either value is consistent with some dep state.
        *cache = Some((stamp, value));
        read(&cache.as_ref().expect("just stored").1)
    }
}

impl<T: Send + Sync> SignalSource for Computed<T> {
    fn version(&self) -> u64 {
        self.combined_version()
    }

    fn subscribe_erased(
        &self,
        callback: Arc<dyn Fn() + Send + Sync>,
    ) -> Box<dyn std::any::Any + Send> {
        // Held purely for its Drop side effect (unsubscribe).
        #[allow(dead_code)]
        struct Guards(Vec<Box<dyn std::any::Any + Send>>);
        let guards = self
            .inner
            .deps
            .iter()
            .map(|dep| dep.subscribe_erased(callback.clone()))
            .collect();
        Box::new(Guards(guards))
    }
}
