//! Typed shared services (Phase 07E).
//!
//! A [`ServiceRegistry`] maps service types to shared
//! instances (`Arc<T>`). Applications register app-scoped
//! services through `Application::services` (called once by
//! the Runtime before the first build) or hosts via
//! `Runtime::provide_service`. Builds resolve services
//! with `BuildContext::service`; `BuildContext::with_service`
//! shadows one for a subtree. This is deliberately not a
//! dependency-injection container: no construction, no
//! factories, just shared instances with clear lifetimes —
//! the registry lives in the Runtime and drops with it.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct ServiceRegistry {
    inner: Arc<Mutex<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>>,
}

impl ServiceRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers (or replaces) the shared instance for `T`.
    pub fn provide<T: Send + Sync + 'static>(&self, service: Arc<T>) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(TypeId::of::<T>(), service as Arc<dyn Any + Send + Sync>);
    }

    /// The `Get.put` role: wraps `service` in an `Arc`,
    /// registers it as the shared instance for `T` and
    /// returns the handle. Registrations live as long as
    /// the runtime (the "permanent" default), so bindings
    /// stay one-liners inside `Bindings::dependencies`.
    pub fn put<T: Send + Sync + 'static>(&self, service: T) -> Arc<T> {
        let service = Arc::new(service);
        self.provide(service.clone());
        service
    }

    /// Resolves the shared instance for `T`, if registered.
    pub fn get<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        let erased = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&TypeId::of::<T>())?
            .clone();
        erased.downcast::<T>().ok()
    }

    pub fn contains<T: Send + Sync + 'static>(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains_key(&TypeId::of::<T>())
    }

    /// Snapshot of every registered entry, for installing
    /// this registry as a build subtree's scoped services
    /// (page bindings in `RouterHost`).
    pub(crate) fn snapshot_entries(&self) -> Vec<(TypeId, Arc<dyn Any + Send + Sync>)> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|(id, service)| (*id, service.clone()))
            .collect()
    }
}

/// Declarative service registration (the GetX `Bindings`
/// role): an app declares one for the whole application
/// (`initial_binding`) and optionally one per page
/// (`GetPage::binding`); each puts its services into the
/// registry it is handed. No container, factories or
/// lifecycle beyond the registry's own lifetime.
pub trait Bindings: Send + Sync {
    fn dependencies(&self, registry: &mut ServiceRegistry);
}
