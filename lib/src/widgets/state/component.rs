//! Component scopes and callback identities. Only the applied bindings
//! own closures. The allocator retains keys and numbers, never user state.
use super::{BuildContext, ButtonBinding, ClickHandler, StateError, StateStore};
use crate::material::MaterialTheme;
use crate::runtime::ServiceRegistry;
use crate::{ButtonId, Content, View, WidgetKey};
use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Repeatable factory retained for one boundary (M04.3, ADR-008). It runs
/// synchronously on the dispatching thread with a scoped `BuildContext`;
/// captures must be owned or shared (`Send + Sync + 'static`).
pub(crate) type RetainedFactory = Arc<dyn Fn(&mut BuildContext) -> View + Send + Sync>;

/// Feature that keeps a boundary on the root-rebuild path (M04.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetainedFeature {
    Focus,
    LayoutBuilder,
    VirtualWindow,
}

/// Per-owner feature usage recorded during a pass.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RetainedFeatures {
    pub focus: bool,
    pub layout_builder: bool,
    pub virtual_window: bool,
}

impl RetainedFeatures {
    /// Any feature that currently forces root fallback for this owner.
    pub(crate) fn blocks_regional(self) -> bool {
        self.focus || self.layout_builder || self.virtual_window
    }
}

/// One boundary declaration staged by `BuildContext::retained`.
pub(crate) struct RetainedRegistration {
    pub key: WidgetKey,
    pub parent: Option<WidgetKey>,
    pub factory: RetainedFactory,
    /// Resolved theme at declaration (local inheritance snapshot).
    pub theme: MaterialTheme,
    /// Resolved locale at declaration.
    pub locale: String,
    /// App service snapshot at declaration.
    pub services: Option<ServiceRegistry>,
    /// Scoped service overrides active at declaration.
    pub scoped_services: Vec<(TypeId, Arc<dyn Any + Send + Sync>)>,
    pub overlay_depth: usize,
}

/// Committed lifecycle metadata for one retained boundary. The registry
/// owns factories and bookkeeping only; the applied `View` tree remains
/// the single visual tree (ADR-008).
#[derive(Clone)]
pub(crate) struct RetainedRegion {
    pub parent: Option<WidgetKey>,
    pub factory: RetainedFactory,
    pub theme: MaterialTheme,
    pub locale: String,
    pub services: Option<ServiceRegistry>,
    pub scoped_services: Vec<(TypeId, Arc<dyn Any + Send + Sync>)>,
    pub overlay_depth: usize,
    /// Direct state claims of this boundary's last execution.
    pub claimed: HashSet<WidgetKey>,
    /// Managed callback sites of this boundary's last execution.
    pub callback_sites: HashMap<WidgetKey, ButtonId>,
    /// Animation controller keys claimed by this boundary directly.
    pub animation_keys: HashSet<WidgetKey>,
    pub features: RetainedFeatures,
}

/// Builds the committed region registry from a root pass outcome.
pub(crate) fn regions_from_outcome(
    outcome: &super::BuildOutcome,
) -> HashMap<WidgetKey, RetainedRegion> {
    outcome
        .retained_registrations
        .iter()
        .map(|registration| {
            let key = registration.key.clone();
            let owned = Some(key.clone());
            (
                key.clone(),
                RetainedRegion {
                    parent: registration.parent.clone(),
                    factory: registration.factory.clone(),
                    theme: registration.theme.clone(),
                    locale: registration.locale.clone(),
                    services: registration.services.clone(),
                    scoped_services: registration.scoped_services.clone(),
                    overlay_depth: registration.overlay_depth,
                    claimed: outcome
                        .claimed_by_owner
                        .get(&owned)
                        .cloned()
                        .unwrap_or_default(),
                    callback_sites: outcome
                        .callback_sites_by_owner
                        .get(&owned)
                        .cloned()
                        .unwrap_or_default(),
                    animation_keys: outcome
                        .animation_handles
                        .iter()
                        .filter(|(_, _, owner)| *owner == owned)
                        .map(|(key, _, _)| key.clone())
                        .collect(),
                    features: outcome
                        .features_by_owner
                        .get(&owned)
                        .copied()
                        .unwrap_or_default(),
                },
            )
        })
        .collect()
}

/// Builds the cell-to-owners planner index from a root pass outcome.
pub(crate) fn dependency_owners_from(
    outcome: &super::BuildOutcome,
) -> HashMap<usize, HashSet<Option<WidgetKey>>> {
    let mut map: HashMap<usize, HashSet<Option<WidgetKey>>> = HashMap::new();
    for (identity, owner) in &outcome.observed_owners {
        map.entry(*identity).or_default().insert(owner.clone());
    }
    map
}

const LIMIT: usize = 4096;
const BASE: u64 = 0xfffe_0000_0000_0000;
const END: u64 = 0xffff_0000_0000_0000;

fn reserved(id: ButtonId) -> bool {
    (BASE..END).contains(&id.0)
}

#[derive(Default)]
pub(crate) struct EventAllocator {
    active: HashMap<WidgetKey, ButtonId>,
    pub(super) issued: u64,
    legacy: Option<ButtonId>,
}

impl StateStore {
    /// Live-layout patches run outside component binding registration.
    /// They cannot install managed IDs or remove their owning regions.
    pub(crate) fn validate_live_patch(old: &View, new: &View) -> Result<(), StateError> {
        let mut mounted = HashSet::new();
        let mut enabled = HashSet::new();
        let mut legacy = None;
        collect(old, &mut mounted, &mut enabled, &mut legacy)?;
        legacy = None;
        collect(new, &mut mounted, &mut enabled, &mut legacy)?;
        if let Some(id) = legacy.or_else(|| mounted.into_iter().next()) {
            return Err(StateError::DuplicateBinding(id));
        }
        Ok(())
    }

    pub(crate) fn commit_events(&mut self, events: EventAllocator) {
        self.events = events;
    }

    /// Merges a successful regional pass into the committed allocator:
    /// sites owned by removed regions leave the map, staged sites join,
    /// and the incarnation counter only advances (M04.3).
    pub(crate) fn merge_events_regional(
        &mut self,
        staged: EventAllocator,
        removed_sites: &HashSet<WidgetKey>,
    ) {
        self.events
            .active
            .retain(|site, _| !removed_sites.contains(site));
        self.events.active.extend(staged.active);
        self.events.issued = staged.issued;
        if self.events.legacy.is_none() {
            self.events.legacy = staged.legacy;
        }
    }

    pub(crate) fn managed_event(&self, id: ButtonId) -> bool {
        self.events.issued != 0 && reserved(id)
    }
}

impl BuildContext<'_> {
    /// Enters an explicitly named instance. Use domain keys for rows.
    /// Existing absolute widget keys are never rewritten implicitly.
    pub fn with_component<R>(
        &mut self,
        name: impl Into<String>,
        build: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let key = self.local_key(name);
        if !self.components.insert(key.clone()) {
            self.record(StateError::DuplicateKey(key.clone()));
        }
        let previous = self.component.replace(key);
        let result = build(self);
        self.component = previous;
        result
    }

    /// Declares an independently rebuildable boundary (M04.3, ADR-008)
    /// and composes it now by running `factory` with this boundary as the
    /// current component scope and owner. The returned subtree root is
    /// marked with the boundary key so the runtime can replace it in
    /// place when only this boundary's dependencies change.
    ///
    /// The factory must be repeatable: capture owned values or shared
    /// handles (`Signal`, `Arc` services), never borrowed build inputs.
    /// Declare one boundary per instance with a stable domain name;
    /// duplicate declarations in one pass reject the build. Ordinary
    /// components without `retained` keep rebuilding with the root.
    ///
    /// ```
    /// use kairux::prelude::*;
    /// pub fn counter(ctx: &mut BuildContext, name: &str) -> View {
    ///     ctx.retained(name, |ctx| {
    ///         let count = ctx.signal(&ctx.local_key("count"), || 0u32);
    ///         let label = format!("Count: {}", ctx.observe(&count));
    ///         ui!(ctx; Button(label) {
    ///             on_click: move || count.update(|n| *n += 1)
    ///         })
    ///     })
    /// }
    /// ```
    pub fn retained(
        &mut self,
        name: impl Into<String>,
        factory: impl Fn(&mut BuildContext) -> View + Send + Sync + 'static,
    ) -> View {
        let key = self.local_key(name);
        if !self.retained_present.insert(key.clone()) {
            self.record(StateError::DuplicateKey(key.clone()));
        }
        let registration = RetainedRegistration {
            parent: self.retained_stack.last().cloned(),
            key: key.clone(),
            factory: Arc::new(factory),
            theme: self.theme().clone(),
            locale: self.locale().to_string(),
            services: self.services.clone(),
            scoped_services: self.scoped_services.clone(),
            overlay_depth: self.overlay_depth,
        };
        let factory = registration.factory.clone();
        self.staged_retained.push(registration);
        let previous = self.component.replace(key.clone());
        self.retained_stack.push(key.clone());
        let mut view = factory(self);
        self.retained_stack.pop();
        self.component = previous;
        if !view.retained_boundaries.contains(&key) {
            view.retained_boundaries.push(key);
        }
        view
    }

    /// Executes one retained factory for a regional rebuild (M04.3
    /// planner): the target becomes the current scope and owner, with its
    /// registered ancestors below it on the owner stack so nested
    /// declarations keep their parentage. Runtime-internal.
    pub(crate) fn execute_retained(
        &mut self,
        key: &WidgetKey,
        ancestors: &[WidgetKey],
        factory: &RetainedFactory,
    ) -> View {
        self.regional_root = Some(key.clone());
        self.component = Some(key.clone());
        self.retained_stack = ancestors.to_vec();
        self.retained_stack.push(key.clone());
        let mut view = factory(self);
        if !view.retained_boundaries.contains(key) {
            view.retained_boundaries.push(key.clone());
        }
        view
    }

    /// Mounted gesture detectors must appear exactly once in the
    /// built subtree, and no stale detector marker may appear
    /// (M05.2). A detector declared during the build but not
    /// inserted into the returned tree (conditional branches:
    /// responsive variants, `if` subtrees) is discarded together
    /// with its staged bindings instead of aborting the pass
    /// (KDX-R0.4): registration happens at `GestureDetector::
    /// build(ctx)` time, before the caller decides whether the
    /// resulting view is mounted, so "declared but unmounted"
    /// must be a discard, while "mounted twice" and stale
    /// markers remain hard errors. Discarded keys receive a
    /// fresh incarnation when they later mount (they are absent
    /// from the previous build's detector map), so no stale
    /// gesture state or callback can survive through them.
    pub(super) fn validate_detectors_mounted(&mut self, root: &View) -> Result<(), StateError> {
        let mut markers = Vec::new();
        root.collect_gesture_detectors(&mut markers);
        for marker in &markers {
            if !self
                .staged_detectors
                .iter()
                .any(|registration| &registration.key == marker)
            {
                return Err(StateError::DetectorNotMounted(marker.clone()));
            }
        }
        let mut unmounted: Vec<WidgetKey> = Vec::new();
        for registration in &self.staged_detectors {
            match markers
                .iter()
                .filter(|marker| *marker == &registration.key)
                .count()
            {
                0 => unmounted.push(registration.key.clone()),
                1 => {}
                _ => return Err(StateError::DetectorNotMounted(registration.key.clone())),
            }
        }
        if !unmounted.is_empty() {
            self.staged_detectors
                .retain(|registration| !unmounted.contains(&registration.key));
            self.gesture_bindings
                .retain(|binding| !unmounted.contains(&binding.detector));
        }
        Ok(())
    }

    /// Every declared boundary must be mounted exactly once in the built
    /// subtree, and no stale boundary marker may appear (M04.3).
    pub(super) fn validate_retained_mounted(&self, root: &View) -> Result<(), StateError> {
        let mut expected: Vec<WidgetKey> = self
            .staged_retained
            .iter()
            .map(|registration| registration.key.clone())
            .collect();
        if let Some(root_key) = &self.regional_root {
            expected.push(root_key.clone());
        }
        let mut markers = Vec::new();
        root.collect_retained_markers(&mut markers);
        for key in &expected {
            if markers.iter().filter(|marker| *marker == key).count() != 1 {
                return Err(StateError::RetainedNotMounted(key.clone()));
            }
        }
        for marker in &markers {
            if !expected.contains(marker) {
                return Err(StateError::RetainedNotMounted(marker.clone()));
            }
        }
        Ok(())
    }

    /// Derives an absolute key for state, focus or a nested component.
    pub fn local_key(&self, name: impl Into<String>) -> WidgetKey {
        match &self.component {
            Some(parent) => parent.child(name),
            None => WidgetKey::root(name),
        }
    }

    pub(crate) fn register_callback(
        &mut self,
        site: &str,
        callback: impl FnMut() + Send + 'static,
    ) -> ButtonId {
        let key = self.local_key(site);
        if let Some(&id) = self.callbacks.get(&key) {
            self.record(StateError::DuplicateBinding(id));
            return id;
        }
        let events = &self.store.events;
        if self.callbacks.len() == LIMIT || events.legacy.is_some() {
            self.record(
                events
                    .legacy
                    .map_or(StateError::EventCapacity, StateError::DuplicateBinding),
            );
            return ButtonId(BASE);
        }
        let id = if let Some(&id) = events.active.get(&key) {
            id
        } else {
            if self.issued == END - BASE {
                self.record(StateError::EventCapacity);
                return ButtonId(BASE);
            }
            let id = ButtonId(BASE + self.issued);
            self.issued += 1;
            id
        };
        let owner = self.current_owner();
        self.callbacks_by_owner
            .entry(owner.clone())
            .or_default()
            .insert(key.clone(), id);
        self.callbacks.insert(key, id);
        self.bindings.push(ButtonBinding {
            id,
            owner,
            handler: ClickHandler::Callback(Box::new(callback)),
        });
        id
    }

    pub(super) fn validate_callbacks(&mut self, root: &View) -> Result<EventAllocator, StateError> {
        let mut enabled = HashSet::new();
        let mut mounted = HashSet::new();
        let mut legacy = self.store.events.legacy;
        collect(root, &mut mounted, &mut enabled, &mut legacy)?;
        self.callbacks.retain(|_, id| mounted.remove(id));
        for sites in self.callbacks_by_owner.values_mut() {
            sites.retain(|site, _| self.callbacks.contains_key(site));
        }
        if let Some(id) = mounted.into_iter().next() {
            return Err(StateError::DuplicateBinding(id));
        }
        let explicit = self
            .bindings
            .iter()
            .filter(|b| matches!(b.handler, ClickHandler::State(..)))
            .map(ButtonBinding::id)
            .chain(self.pointer_bindings.iter().map(|b| b.id))
            .chain(self.focus_destinations.iter().filter_map(|d| d.button_id));
        if let Some(id) = explicit.into_iter().find(|&id| reserved(id)) {
            legacy = Some(id);
        }
        if let Some(id) = legacy
            && self.issued != 0
        {
            return Err(StateError::DuplicateBinding(id));
        }
        // A disabled or discarded builder cannot leave a callable binding.
        self.bindings
            .retain(|b| !matches!(b.handler, ClickHandler::Callback(_)) || enabled.remove(&b.id));
        if let Some(id) = enabled.into_iter().next() {
            return Err(StateError::DuplicateBinding(id));
        }
        Ok(EventAllocator {
            active: std::mem::take(&mut self.callbacks),
            issued: self.issued,
            legacy,
        })
    }
}

fn collect(
    view: &View,
    mounted: &mut HashSet<ButtonId>,
    enabled: &mut HashSet<ButtonId>,
    legacy: &mut Option<ButtonId>,
) -> Result<(), StateError> {
    if let Some(id) = view.callback_button {
        if !mounted.insert(id) || view.button.is_some_and(|button| button != id) {
            return Err(StateError::DuplicateBinding(id));
        }
        if view.button.is_some() {
            enabled.insert(id);
        }
    } else if let Some(id) = view.button
        && reserved(id)
    {
        *legacy = Some(id);
    }
    match &view.content {
        Content::Stack(_, children) => {
            for child in children {
                collect(child, mounted, enabled, legacy)?;
            }
        }
        Content::Scroll { child, .. }
        | Content::Box { child, .. }
        | Content::Reveal(_, child)
        | Content::SafeArea { child, .. } => collect(child, mounted, enabled, legacy)?,
        Content::Transform { child, .. } => collect(child, mounted, enabled, legacy)?,
        _ => {}
    }
    Ok(())
}
