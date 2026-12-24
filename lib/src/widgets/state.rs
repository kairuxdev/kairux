//! Persistent local state (Phase 8.2). The runtime owns one [`StateStore`]
//! mapping explicit widget keys to type-erased data. [`BuildContext`] tracks
//! claims, bindings, staged insertions and the first build error. A failed pass
//! drops new values, rolls back earlier insertions and preserves the applied root
//! and registries. Only a successful final pass releases absent keys. Type checks
//! use `TypeId` and safe `Any` downcasts; incompatible claims report
//! [`StateError::TypeMismatch`]. State survives suspension and is released when
//! the runtime drops, without process persistence. Retention is transactional;
//! writes to pre-existing values by handlers or builders are not reversible
//! because arbitrary `Any` values need not be cloneable.

use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet};
use std::fmt;

use std::sync::Arc;

use crate::ButtonId;
use crate::material::MaterialTheme;
use crate::runtime::{CursorKind, Invalidation, KeyChord, ServiceRegistry, TaskHub};

use super::animation::{AnimationController, AnimationSpec};
use super::key::WidgetKey;
use super::reactive::{Computed, Signal, SignalSource};

mod component;

pub(crate) use component::{RetainedRegion, dependency_owners_from, regions_from_outcome};

/// First local state error. Reject the build and keep the applied root, bindings
/// and retained keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateError {
    /// A key was claimed twice in one pass.
    DuplicateKey(WidgetKey),
    /// A key already holds a different state type.
    TypeMismatch {
        key: WidgetKey,
        expected: TypeId,
        actual: TypeId,
    },
    /// A button identity was reused or conflicts with the callback namespace.
    DuplicateBinding(ButtonId),
    /// The callback budget or incarnation space was exhausted.
    EventCapacity,
    /// A binding requires a matching typed state claim in the same pass.
    BindingWithoutState { id: ButtonId, key: WidgetKey },
    /// Two focus destinations claimed the same key in one pass.
    DuplicateFocusDestination(WidgetKey),
    /// A retained boundary was not mounted exactly once in the built
    /// subtree, or a stale boundary marker reached the build (M04.3).
    RetainedNotMounted(WidgetKey),
    /// A gesture detector was mounted more than once in the built
    /// subtree, or a stale detector marker reached the build
    /// (M05.2). Declared-but-unmounted detectors (conditional
    /// branches) are discarded at validation instead (KDX-R0.4).
    DetectorNotMounted(WidgetKey),
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EventCapacity => f.write_str("callback identity capacity exhausted"),
            Self::DuplicateKey(key) => {
                write!(f, "duplicate widget key: {}:{}", key.scope(), key.name())
            }
            Self::TypeMismatch {
                key,
                expected,
                actual,
            } => write!(
                f,
                "incompatible state type for {}:{} (expected {:?}, existing {:?})",
                key.scope(),
                key.name(),
                expected,
                actual
            ),
            Self::DuplicateBinding(id) => {
                write!(
                    f,
                    "button {} registered by two components or reserved for callbacks",
                    id.0
                )
            }
            Self::DuplicateFocusDestination(key) => {
                write!(
                    f,
                    "duplicate focus destination: {}:{}",
                    key.scope(),
                    key.name()
                )
            }
            Self::DetectorNotMounted(key) => write!(
                f,
                "gesture detector {}:{} is not mounted exactly once in this build",
                key.scope(),
                key.name()
            ),
            Self::RetainedNotMounted(key) => write!(
                f,
                "retained boundary {}:{} is not mounted exactly once in this build",
                key.scope(),
                key.name()
            ),
            Self::BindingWithoutState { id, key } => write!(
                f,
                "button {} registered for {}:{} without matching state claimed in this build",
                id.0,
                key.scope(),
                key.name()
            ),
        }
    }
}

impl std::error::Error for StateError {}

/// Runtime-owned heterogeneous local state. Public construction supports
/// ephemeral tests and previews; normal access goes through the runtime.
#[derive(Default)]
pub struct StateStore {
    entries: HashMap<WidgetKey, Box<dyn Any>>,
    /// Entries dropped by GC retention (M09.4).
    gc_reclaimed_total: u64,
    events: component::EventAllocator,
    /// Monotonic per-key detector incarnation counter (M05.3 §20):
    /// never reused, so a reinserted detector cannot inherit a
    /// gesture started under its predecessor.
    detector_incarnations: std::collections::HashMap<WidgetKey, u64>,
}

impl StateStore {
    /// Next detector incarnation for `key` (starts at 1, never reused).
    pub(crate) fn next_detector_incarnation(&mut self, key: &WidgetKey) -> u64 {
        let entry = self.detector_incarnations.entry(key.clone()).or_insert(0);
        *entry += 1;
        *entry
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn contains(&self, key: &WidgetKey) -> bool {
        self.entries.contains_key(key)
    }

    fn type_of(&self, key: &WidgetKey) -> Option<TypeId> {
        self.entries.get(key).map(|state| (**state).type_id())
    }

    pub(crate) fn get_any(&self, key: &WidgetKey) -> Option<&(dyn Any + 'static)> {
        self.entries.get(key).map(|b| &**b)
    }

    pub(crate) fn get_ref<S: 'static>(&self, key: &WidgetKey) -> Option<&S> {
        self.entries
            .get(key)
            .and_then(|state| state.downcast_ref::<S>())
    }

    /// Releases state absent from the committed claim and
    /// retention sets. Keys whose scope ends with a
    /// retained suffix survive too (route preservation,
    /// M08.5: offstage entries keep their scoped claims
    /// without being rebuilt).
    pub(crate) fn retain_present(
        &mut self,
        present: &HashSet<WidgetKey>,
        scope_suffixes: &[String],
    ) {
        let before = self.entries.len();
        self.entries.retain(|key, _| {
            present.contains(key)
                || scope_suffixes
                    .iter()
                    .any(|suffix| key.scope().ends_with(suffix.as_str()))
        });
        self.gc_reclaimed_total = self
            .gc_reclaimed_total
            .saturating_add((before - self.entries.len()) as u64);
    }

    /// Cumulative entries dropped by GC retention (M09.4).
    pub(crate) fn gc_reclaimed_total(&self) -> u64 {
        self.gc_reclaimed_total
    }

    /// Entry counts grouped by widget scope, sorted by
    /// scope (M09.4). Keys only — payloads never read.
    pub(crate) fn scope_entry_counts(&self) -> Vec<(String, usize)> {
        let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for key in self.entries.keys() {
            *counts.entry(key.scope()).or_default() += 1;
        }
        let mut scopes: Vec<(String, usize)> = counts
            .into_iter()
            .map(|(scope, n)| (scope.to_string(), n))
            .collect();
        scopes.sort_by(|a, b| a.0.cmp(&b.0));
        scopes
    }

    pub(crate) fn rollback_insertions(&mut self, keys: Vec<WidgetKey>) {
        for key in keys {
            self.entries.remove(&key);
        }
    }

    /// Applies a typed handler. Missing or incompatible state reports no change.
    fn apply(&mut self, key: &WidgetKey, handler: &mut StateHandler) -> bool {
        match self.entries.get_mut(key) {
            Some(state) => handler(&mut **state),
            None => false,
        }
    }
}

/// One observation subscription guard tagged with its owner: the innermost
/// retained boundary active at registration, or `None` for the root build
/// (M04.3, ADR-008). Dropping the guard unsubscribes.
pub(crate) struct OwnedSubscription {
    pub(crate) owner: Option<WidgetKey>,
    /// Held for its `Drop` (unsubscribes); never read directly.
    pub(crate) _guard: Box<dyn Any + Send>,
}

/// One committed gesture detector (M05.2): identity, arena owner and
/// which recognizers it asked for. Callbacks live in `GestureBinding`.
#[derive(Clone)]
pub(crate) struct DetectorRegistration {
    pub(crate) key: WidgetKey,
    pub(crate) owner: Option<WidgetKey>,
    pub(crate) kinds: super::gesture_detector::DetectorKinds,
    /// Mounting incarnation (M05.3 §20): changes only when the
    /// detector disappears and later reappears under this key.
    pub(crate) incarnation: u64,
}

/// One owned gesture callback (M05.2), replaced atomically per build
/// with its detector; regional commits swap only their owner's rows.
pub(crate) struct GestureBinding {
    pub(crate) detector: WidgetKey,
    pub(crate) kind: super::gesture_detector::GestureCallbackKind,
    pub(crate) owner: Option<WidgetKey>,
    handler: Option<super::gesture_detector::GestureCallback>,
}

impl GestureBinding {
    /// Invokes the callback outside any registry lock (the handler is
    /// called in place, never taken out). Panics propagate to the
    /// dispatcher, matching the click-callback policy (M04.2).
    pub(crate) fn invoke(&mut self, event: &super::gesture_detector::GestureEvent) -> bool {
        match &mut self.handler {
            Some(callback) => {
                callback(event);
                true
            }
            None => false,
        }
    }
}

/// Staged pass result: registry replacements and state retention journal.
/// An overlay view registered by a widget during build
/// for root composition (M07.4): the Runtime wraps the
/// built root with `overlay_host` per entry at commit
/// time, so anchored panels float over the whole frame
/// with viewport-correct placement and hit areas.
pub(crate) struct RegisteredOverlay {
    pub(crate) view: super::overlay::OverlayView,
    pub(crate) barrier_id: crate::ButtonId,
}

pub(crate) struct BuildOutcome {
    pub(crate) events: component::EventAllocator,
    pub(crate) retained: HashSet<WidgetKey>,
    /// Scope suffixes whose state survives GC (M08.5).
    pub(crate) retention_scope_suffixes: Vec<String>,
    /// Focus requests queued by this build (M08.5),
    /// applied after the destination registry installs.
    pub(crate) focus_requests: Vec<WidgetKey>,
    /// Inspector enable claim from this build (M09.2).
    pub(crate) inspector_enabled: Option<bool>,
    /// Runtime-inspection enable claim (M09.4).
    pub(crate) runtime_inspection_enabled: Option<bool>,
    pub(crate) inserted: Vec<WidgetKey>,
    pub(crate) bindings: Vec<ButtonBinding>,
    pub(crate) pointer_bindings: Vec<PointerBinding>,
    pub(crate) windows: std::collections::HashMap<crate::ScrollId, super::VirtualWindow>,
    pub(crate) destinations: Vec<crate::runtime::FocusDestination>,
    pub(crate) text_bindings: Vec<TextBinding>,
    pub(crate) back_bindings: Vec<BackBinding>,
    /// Signal/computed identities observed by this build
    /// (RT-22 stage 1 dirty-key capture source).
    pub(crate) observed: Vec<usize>,
    /// Observed identities with their owner at observation time
    /// (M04.3): the planner index source.
    pub(crate) observed_owners: Vec<(usize, Option<WidgetKey>)>,
    /// Subscription guards from this build's observations
    /// (Phase 07E); replaced atomically on each applied
    /// build, releasing the previous build's subscriptions.
    pub(crate) signal_subscriptions: Vec<OwnedSubscription>,
    /// Animation controllers claimed in this build (Phase
    /// 07F) with owners; the Runtime registry retains exactly these.
    pub(crate) animation_handles: Vec<(WidgetKey, AnimationController, Option<WidgetKey>)>,
    /// Direct state claims and retention-only keys per owner (M04.3).
    pub(crate) claimed_by_owner: HashMap<Option<WidgetKey>, HashSet<WidgetKey>>,
    /// Retained boundaries declared in this pass, in declaration order.
    pub(crate) retained_registrations: Vec<component::RetainedRegistration>,
    /// Regional-rebuild feature usage per owner (focus, LayoutBuilder,
    /// virtual windows): owners with any flag fall back to root rebuilds.
    pub(crate) features_by_owner: HashMap<Option<WidgetKey>, component::RetainedFeatures>,
    /// Managed callback sites per owner, pruned to mounted sites.
    pub(crate) callback_sites_by_owner: HashMap<Option<WidgetKey>, HashMap<WidgetKey, ButtonId>>,
    /// Gesture detectors declared in this pass (M05.2).
    pub(crate) detectors: Vec<DetectorRegistration>,
    /// Gesture callbacks registered in this pass (M05.2).
    pub(crate) gesture_bindings: Vec<GestureBinding>,
    /// Scroll controllers linked in this pass: (id, inner, owner).
    pub(crate) scroll_controllers: Vec<(
        crate::ScrollId,
        std::sync::Arc<super::scroll_view::ScrollControllerInner>,
        Option<WidgetKey>,
    )>,
    /// Scroll position adjustments to apply at commit (anchoring).
    pub(crate) scroll_adjustments: Vec<(crate::ScrollId, (f32, f32))>,
    /// Spatial render requests registered by this build
    /// (KGA.4): executed by the Runtime on the backend
    /// after commit, before the frame render.
    pub(crate) spatial_requests: Vec<crate::SpatialRenderRequest>,
    /// Keyboard bindings claimed in this build (Phase
    /// 07G): shortcuts and focused-control key handlers.
    pub(crate) key_bindings: Vec<KeyBinding>,
    /// System cursors by button id claimed in this build
    /// (Phase 07G) with owners; last registration per id wins.
    pub(crate) cursors: Vec<(crate::ButtonId, CursorKind, Option<WidgetKey>)>,
    /// Semantics value-action handlers by widget key
    /// (Phase 07G), used by Runtime::perform_semantics_action.
    pub(crate) value_bindings: Vec<ValueBinding>,
    /// Tooltip anchors claimed in this build (Phase 07G) with owners:
    /// only these hover targets arm the delay reveal.
    pub(crate) tooltip_anchors: Vec<(crate::ButtonId, Option<WidgetKey>)>,
    /// LayoutBuilder keys claimed in this build (Phase
    /// 07H.2): the Runtime measures the applied tree and
    /// rebuilds once with their local constraints.
    pub(crate) layout_builders: Vec<WidgetKey>,
    /// Layout debug configuration claimed in this build
    /// (Phase 07H.2), if any.
    pub(crate) layout_debug: Option<crate::LayoutDebugConfig>,
    /// Root overlays registered during this build, in
    /// registration order (M07.4). Empty for nearly all
    /// apps; regional rebuild outcomes drop theirs (the
    /// root composition from the last full build stands).
    pub(crate) overlays: Vec<RegisteredOverlay>,
    /// Interaction-identity diagnostics raised during this
    /// build (M07.2/API-21): interactive controls built
    /// without the identity they need to receive events.
    pub(crate) interaction_warnings: usize,
}

/// Focus-directed editor binding for `TextInput` and `EditCommand`.
pub(crate) type TextHandler =
    Box<dyn FnMut(&mut dyn Any, &crate::editing::EditEvent) -> bool + Send>;

/// Snapshot of an editor's text/selection/composing range
/// (UTF-16 offsets) for IME queries from the platform glue.
#[derive(Debug, Clone, PartialEq)]
pub struct TextSnapshot {
    pub text: String,
    pub selection_utf16: (usize, usize),
    pub composing_utf16: Option<(usize, usize)>,
    /// Whether the editor accepts line breaks (M07.3):
    /// hosts configure the IME from this (Android
    /// `TYPE_TEXT_FLAG_MULTI_LINE` + enter inserts a
    /// newline instead of the done action).
    pub multiline: bool,
}

pub(crate) type TextSnapshotHandler = Box<dyn FnMut(&dyn Any) -> Option<TextSnapshot> + Send>;

pub(crate) struct TextBinding {
    pub(crate) key: WidgetKey,
    pub(crate) owner: Option<WidgetKey>,
    handler: Option<TextHandler>,
    snapshot: Option<TextSnapshotHandler>,
}

impl TextBinding {
    pub(crate) fn key(&self) -> &WidgetKey {
        &self.key
    }

    pub(crate) fn snapshot(&mut self, state: &(dyn Any + 'static)) -> Option<TextSnapshot> {
        let mut handler = self.snapshot.take()?;
        let result = handler(state);
        self.snapshot = Some(handler);
        result
    }

    pub(crate) fn invoke(
        &mut self,
        store: &mut StateStore,
        event: &crate::editing::EditEvent,
    ) -> bool {
        let Some(mut handler) = self.handler.take() else {
            return false;
        };
        let changed = match store.entries.get_mut(&self.key) {
            Some(state) => handler(&mut **state, event),
            None => false,
        };
        self.handler = Some(handler);
        changed
    }
}

/// Typed handler erased by `BuildContext::bind_button`.
pub(crate) type StateHandler = Box<dyn FnMut(&mut dyn Any) -> bool + Send>;

/// Pointer phase for a control with capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerPhase {
    /// Initial press on the control (tap to position).
    Down,
    /// Movement during capture, including outside the control.
    Move,
    /// Release after capture, including outside the control.
    Up,
    /// Capture lost without release (M05.4): the gesture arena
    /// awarded the interaction elsewhere (scroll claim, wheel
    /// takeover, total rejection, collective formation). The
    /// control should restore any provisional Down/Move state.
    /// Host cancellation does not deliver this phase.
    Cancel,
    /// Pointer entered the control's hit area (Phase 07G,
    /// hover-capable devices only).
    Enter,
    /// Pointer left the control's hit area (or the window).
    Leave,
}

/// Logical pointer position and the control's current hit rectangle in the frame.
#[derive(Debug, Clone, Copy)]
pub struct PointerSample {
    pub phase: PointerPhase,
    pub x: usize,
    pub y: usize,
    /// Captured area in logical units `(x, y, width, height)`.
    pub rect: (usize, usize, usize, usize),
    /// UTF-8 offset from text hit testing in the last rendered field; `None` for
    /// other controls.
    pub text_offset: Option<usize>,
}

/// Pointer handler adapted to `dyn Any`.
pub(crate) type PointerHandler = Box<dyn FnMut(&mut dyn Any, &PointerSample) -> bool + Send>;

/// Click binding registered during composition and owned by the runtime, never a
/// view.
pub(crate) struct ButtonBinding {
    pub(crate) id: ButtonId,
    pub(crate) owner: Option<WidgetKey>,
    handler: ClickHandler,
}

enum ClickHandler {
    State(WidgetKey, StateHandler),
    Callback(Box<dyn FnMut() + Send>),
}

impl ButtonBinding {
    pub(crate) fn id(&self) -> ButtonId {
        self.id
    }

    pub(crate) fn invoke(&mut self, store: &mut StateStore) -> bool {
        match &mut self.handler {
            ClickHandler::State(key, handler) => store.apply(key, handler),
            ClickHandler::Callback(callback) => {
                callback();
                true
            }
        }
    }
}

/// Back/Escape handler registered for a state key
/// (`BuildContext::bind_back`, Phase 07D). The Runtime
/// invokes these in reverse registration order until one
/// consumes the event (returns `true`), before falling
/// back to `Application::on_back`.
pub(crate) struct BackBinding {
    pub(crate) key: WidgetKey,
    pub(crate) owner: Option<WidgetKey>,
    handler: Option<StateHandler>,
}

impl BackBinding {
    pub(crate) fn invoke(&mut self, store: &mut StateStore) -> bool {
        let Some(mut handler) = self.handler.take() else {
            return false;
        };
        let changed = store.apply(&self.key, &mut handler);
        self.handler = Some(handler);
        changed
    }
}

/// Read-only runtime diagnostics captured before building the root. Manual
/// contexts use defaults so applications can preview without a frame.
#[derive(Debug, Clone, Default)]
pub struct DiagnosticsInfo {
    pub logical_width: usize,
    pub logical_height: usize,
    pub physical_width: usize,
    pub physical_height: usize,
    /// Effective density, finite and positive when a frame exists.
    pub density: f32,
    /// Provenance of `density` (KCP.01D): explicit override,
    /// discovered native scale, font-DPI hint, fallback, or
    /// offscreen construction.
    pub density_source: crate::runtime::DensitySource,
    /// Monitor the window currently sits on, when the host
    /// can determine it (Linux XRandR, KCP.01D); diagnostic
    /// only — never a layout constraint.
    pub display_monitor: Option<String>,
    /// Window insets in logical px (Phase 07C): system-bar
    /// areas outside the frame's drawable area, as reported
    /// by the host via `Runtime::set_window_insets`.
    pub inset_top: f32,
    pub inset_left: f32,
    pub inset_bottom: f32,
    pub inset_right: f32,
    /// A virtual keyboard is open (Phase 07C).
    pub keyboard_visible: bool,
    /// Logical height occluded by an overlay keyboard
    /// inside the drawable area (0 on resized hosts).
    pub keyboard_height: f32,
    /// Physical RGB24 framebuffer bytes (`physical_w * physical_h * 3`).
    pub framebuffer_bytes: usize,
    pub glyph_entries: usize,
    pub glyph_used_bytes: usize,
    /// Retained GSUB program bytes (KTE.3B-H accounting).
    pub gsub_program_bytes: usize,
    /// Retained GPOS program bytes (KTE.3C accounting).
    pub gpos_program_bytes: usize,
    /// KGA.2 spatial GPU state (0 when the spatial path is
    /// unused; ordinary 2D frames never allocate these).
    pub spatial_meshes: usize,
    pub spatial_vertex_bytes: usize,
    pub spatial_index_bytes: usize,
    pub spatial_vertex_alloc_bytes: usize,
    pub spatial_index_alloc_bytes: usize,
    pub spatial_retired_bytes: usize,
    pub spatial_uploads: u64,
    /// 3D views drawn so far (unchanged ones do not count).
    pub spatial_views_drawn: u64,
    /// Selected spatial depth format (0 = none allocated).
    pub spatial_depth_format: u32,
    pub spatial_target_width: u32,
    pub spatial_target_height: u32,
    pub spatial_target_bytes: usize,
    pub glyph_hits: u64,
    pub glyph_misses: u64,
    /// Debug representations of pending invalidation and lifecycle.
    pub pending_invalidation: String,
    pub lifecycle: String,
    /// Focus destination at build time (`scope:name`), if any.
    pub focused_widget: Option<String>,
    /// Last applied focus transition (`scope:name`).
    pub last_focus_from: Option<String>,
    pub last_focus_to: Option<String>,
    /// Operating system window focus reported by the host.
    pub window_focused: bool,
    /// Reduced motion is in effect (Phase 07G): from the
    /// theme tokens or the host-reported preference.
    pub reduced_motion: bool,
    /// User text scale in effect; `0.0` in manual contexts
    /// without a frame (`BuildContext::text_scale` reads it
    /// as `1.0`).
    pub text_scale: f32,
    /// Layout debug inspector configuration in effect
    /// (Phase 07H.2): host/Runtime-installed, or claimed
    /// by the previous build. Displayed, never applied
    /// from here (use `set_layout_debug_config`).
    pub layout_debug: crate::LayoutDebugConfig,
    /// Overflow reports collected by the last render
    /// (Phase 07H.2; debug inspector only, else 0).
    pub overflow_reports: usize,
    /// Interactive controls built without required identity
    /// in the last applied build (M07.2/API-21 count).
    pub interaction_warnings: usize,
    /// Commands in the last rendered frame's DisplayList.
    pub draw_commands: usize,
    /// Images drawn upscaled beyond 1.25x their source
    /// pixels in the last frame (CPU backend diagnostic).
    pub image_upscale_warnings: usize,
    /// Bytes retained by the last frame's command Vec.
    pub display_list_bytes: usize,
    /// Layout milliseconds of the last frame.
    pub layout_ms: f64,
    /// Composition milliseconds (DisplayList emission).
    pub composition_ms: f64,
    /// Rasterization milliseconds in the active backend.
    pub raster_ms: f64,
    /// Deepest simultaneous layer nesting in the last frame.
    pub layers_active_max: usize,
    /// Layers completed in the last frame.
    pub layers_completed: usize,
    /// Intermediate surfaces allocated (backend lifetime).
    pub surfaces_allocated: u64,
    /// Intermediate surfaces reused from the pool (lifetime).
    pub surfaces_reused: u64,
    /// Bytes in live layer surfaces plus the retained pool.
    pub intermediate_bytes: usize,
    /// Peak intermediate bytes during the last frame.
    pub peak_intermediate_bytes: usize,
    /// Layer compositing milliseconds of the last frame.
    pub layer_composite_ms: f64,
    /// Filter (blur/shadow/backdrop) milliseconds.
    pub filter_ms: f64,
    /// Pixels touched by layer compositing/filtering.
    pub pixels_processed: u64,
    /// Vulkan backend active? (false on CPU).
    pub gpu_available: bool,
    /// GPU device name from Vulkan properties (empty on CPU).
    pub gpu_device_name: String,
    /// GPU device class ("Integrated GPU", "Software (CPU)"…).
    pub gpu_device_type: String,
    /// Device Vulkan API version, decoded ("1.4.363").
    pub gpu_api_version: String,
    /// Formatted device compute limits (KMF.8A), e.g.
    /// "65535x65535x65535 groups, 1024 invocations".
    pub gpu_compute_limits: String,
    /// GPU draw calls submitted in the last frame.
    pub gpu_draw_calls: usize,
    /// GPU resource bytes held by the backend.
    pub gpu_memory_bytes: usize,
    /// Summary of operations skipped as unsupported.
    pub gpu_unsupported_ops: String,
    /// CPU milliseconds inside vkQueueSubmit (last submit).
    pub gpu_submit_ms: f64,
    /// GPU execution milliseconds: compatibility projection
    /// of `gpu_execution_ms` (0.0 when unavailable); the
    /// Option field is authoritative (M09.1).
    pub gpu_time_ms: f64,
    /// CPU milliseconds preparing GPU submissions.
    pub gpu_prep_ms: f64,
    /// CPU milliseconds recording GPU command buffers.
    pub gpu_record_ms: f64,
    /// CPU milliseconds waiting on GPU fences.
    pub gpu_fence_wait_ms: f64,
    /// CPU milliseconds in explicit GPU readbacks.
    pub gpu_readback_ms: f64,
    /// GPU backend errors (lifetime).
    pub gpu_errors: u64,
    /// Explicit GPU readbacks performed (lifetime).
    pub gpu_readbacks: u64,
    /// Presentation mode ("native" swapchain / "cpu-mirror").
    pub gpu_present_mode: String,
    /// Swapchain images alive (0 in mirror mode).
    pub gpu_swapchain_images: usize,
    /// Frames in flight (2 native, 1 mirror).
    pub gpu_frames_in_flight: usize,
    /// Rect batches submitted in the last frame.
    pub gpu_batches: usize,
    /// Textures held in the GPU cache.
    pub gpu_textures: usize,
    /// Texture cache hits (lifetime).
    pub gpu_texture_hits: u64,
    /// Texture cache misses/uploads (lifetime).
    pub gpu_texture_misses: u64,
    /// Glyph atlas pages alive.
    pub gpu_atlas_pages: usize,
    /// Glyphs in the atlas.
    pub gpu_atlas_glyphs: usize,
    /// Atlas cache hits (lifetime).
    pub gpu_atlas_hits: u64,
    /// Atlas cache misses (lifetime).
    pub gpu_atlas_misses: u64,
    /// Atlas upload batches (lifetime).
    pub gpu_atlas_uploads: u64,
    /// Atlas upload bytes (lifetime).
    pub gpu_atlas_upload_bytes: u64,
    /// Glyphs evicted by atlas flushes (lifetime).
    pub gpu_atlas_evictions: u64,
    /// Text draw calls in the last frame.
    pub gpu_text_draw_calls: usize,
    /// Coverage masks currently in the path-mask cache.
    pub gpu_path_masks: usize,
    /// Path-mask cache hits (lifetime).
    pub gpu_mask_hits: u64,
    /// Path-mask cache misses (lifetime).
    pub gpu_mask_misses: u64,
    /// Vector triangles drawn in the last frame.
    pub gpu_vector_triangles: usize,
    /// CPU mask rasterization time in the last frame.
    pub gpu_tessellation_duration: std::time::Duration,
    /// Text/blend segment snapshot copies (lifetime / last frame).
    pub gpu_text_segment_copies: u64,
    pub gpu_text_segment_copies_frame: u64,
    /// Bytes copied by segment snapshots (lifetime).
    pub gpu_text_segment_bytes: u64,
    /// Layers composited / deepest nesting (last frame).
    pub gpu_layers_completed: usize,
    pub gpu_layer_depth_max: usize,
    /// Effect passes recorded (last frame).
    pub gpu_effect_passes: usize,
    /// GPU timestamps: blur / shadow / mask / backdrop / composite.
    pub gpu_blur_duration: std::time::Duration,
    pub gpu_shadow_duration: std::time::Duration,
    pub gpu_mask_duration: std::time::Duration,
    pub gpu_backdrop_duration: std::time::Duration,
    pub gpu_composite_duration: std::time::Duration,
    /// Pixels touched by layer/effect processing (last frame).
    pub gpu_pixels_processed: u64,
    /// Render targets active / allocated / reused (pooled).
    pub gpu_targets_active: usize,
    pub gpu_targets_allocated: u64,
    pub gpu_targets_reused: u64,
    /// Pooled target bytes: in use / retained / pending / peak.
    pub gpu_target_bytes_in_use: usize,
    pub gpu_target_bytes_retained: usize,
    pub gpu_target_bytes_pending: usize,
    pub gpu_target_bytes_peak: usize,
    /// Live descriptor sets across caches.
    pub gpu_descriptor_sets_live: usize,
    /// Backend requested via AppConfig ("auto"/"cpu"/"gpu").
    pub backend_requested: String,
    /// Swapchain recreations (lifetime; 0 in mirror mode).
    pub gpu_swapchain_recreations: u64,
    /// Swapchain format name (empty in mirror mode).
    pub gpu_surface_format: String,
    /// Surface pre-transform name (empty in mirror mode).
    pub gpu_surface_transform: String,
    /// Active backend name (e.g. `"cpu"`).
    pub backend: String,
    /// Last rendered frame id (0 before any frame).
    pub frame_id: u64,
    /// Whole Frame::render_revealing wall time, last frame.
    pub frame_total_ms: f64,
    /// Last Application build duration (rebuild_root).
    pub build_ms: f64,
    /// Last dispatched-event handling duration.
    pub event_ms: f64,
    /// GPU execution (timestamps); `None` = unavailable.
    /// Canonical GPU execution metric (M09.1).
    pub gpu_execution_ms: Option<f64>,
    /// Submission `gpu_execution_ms` belongs to (M09.3).
    pub gpu_execution_submission: Option<u64>,
    /// Claimed animation controllers (total / active).
    pub animation_registry_total: usize,
    pub animation_registry_active: usize,
    /// Scheduler reports an active animation deadline.
    pub scheduler_animation_active: bool,
    /// Swapchain acquire CPU time; `None` in mirror mode.
    pub gpu_acquire_ms: Option<f64>,
    /// Present CPU time (native mode; 0 in mirror mode).
    pub gpu_present_ms: f64,
    /// Frames skipped at acquire (lifetime).
    pub gpu_frames_skipped: u64,
    /// Bounded history aggregates over retained totals.
    pub history_count: usize,
    pub history_median_ms: f64,
    pub history_p95_ms: f64,
    pub history_p99_ms: f64,
    pub history_min_ms: f64,
    pub history_max_ms: f64,
    pub history_jitter_ms: f64,
    pub history_slow_frames: u64,
    /// Retained render durations exceeding the current target interval.
    /// This is a workload estimate, not a count of display-dropped frames.
    pub history_over_budget_frames: usize,
    /// Current scheduler target interval in milliseconds.
    pub frame_budget_ms: f64,
    /// Mean retained frame total (ms).
    pub history_mean_ms: f64,
    /// Retained samples without GPU timestamps.
    pub history_gpu_missing: usize,
    /// Retained frame totals (oldest -> newest, ms) for
    /// sparkline rendering in diagnostics screens.
    pub history_totals_ms: Vec<f64>,
    /// Runtime frame counters (lifetime).
    pub frames_requested: u64,
    pub frames_executed: u64,
    pub frames_presented: u64,
    /// Memory breakdown (real allocated bytes by category).
    pub gpu_mem_framebuffer_bytes: usize,
    pub gpu_mem_vertex_bytes: usize,
    pub gpu_mem_atlas_bytes: usize,
    pub gpu_mem_texture_bytes: usize,
    pub gpu_mem_mask_bytes: usize,
    pub gpu_mem_pool_bytes: usize,
    pub gpu_memory_peak_bytes: usize,
    pub gpu_targets_destroyed: u64,
    pub gpu_pool_reuse_misses: u64,
    pub gpu_budget_aggregate_bytes: usize,
    pub gpu_budget_exceeded: bool,
    /// Reconciliation counters of the last rebuild (06B).
    pub recon_visited: u64,
    pub recon_unchanged: u64,
    pub recon_updated: u64,
    pub recon_inserted: u64,
    pub recon_removed: u64,
    pub recon_replaced: u64,
    pub recon_reordered: u64,
    pub recon_duplicates: u64,
    /// Layout-cache hits/misses in the last frame.
    pub layout_cache_hits: u64,
    pub layout_cache_misses: u64,
    /// Damage tracking of the last frame (06B): regions,
    /// viewport percent, full escalation, partial raster.
    pub damage_regions: usize,
    pub damage_area_percent: f64,
    pub damage_full: bool,
    pub partial_raster: bool,
    /// True when the last executed frame reused retained
    /// pixels through an integral scroll blit (KPA-II.4B).
    pub scroll_blit: bool,
    /// Last frame reused previous pixels wholesale (06C).
    pub reused_frame: bool,
    pub commands_reused: usize,
    pub commands_executed: usize,
    pub retained_commands: usize,
    pub retained_bytes: usize,
    /// Requested/executed render plans of the last frame
    /// (M06.3): "reuse" / "partial" / "full".
    pub requested_plan: String,
    pub executed_plan: String,
    pub commands_scanned: usize,
    pub commands_skipped: usize,
    pub damage_pixels: usize,
    pub fallback_reason: String,
    pub retained_evictions: u64,
    pub render_target_generation: u64,
    /// GPU submission / SSBO / layer-failure counters (M06.4).
    pub gpu_submissions: u64,
    pub layer_alloc_failures: u64,
    pub coverage_ssbo_bytes: usize,
    pub backdrop_snapshot_bytes: usize,
    /// Retained-layer cache counters (lifetime) + entries.
    pub layer_cache_hits: u64,
    pub layer_cache_misses: u64,
    pub retained_layers: usize,
    /// Backend selection reason (06F adaptive policy).
    pub backend_reason: String,
    /// Vector coverage routing (06D): effective mode,
    /// compute capability and cumulative job counters.
    pub vector_mode: String,
    pub vector_compute_supported: bool,
    pub vector_jobs_gpu: u64,
    pub vector_jobs_hybrid: u64,
    pub vector_fallbacks: u64,
    pub vector_dispatches: u64,
    pub vector_edges: u64,
    /// Banded edge references submitted (KMF.8, cumulative).
    pub vector_edge_refs: u64,
    /// Coverage bands dispatched (KMF.8, cumulative).
    pub vector_bands: u64,
    /// Estimated sample evaluations, last frame (KMF.8).
    pub vector_est_work: u64,
    pub vector_geometry_bytes: u64,
    pub vector_geometry_duration: std::time::Duration,
    pub vector_coverage_duration: std::time::Duration,
    /// Local state entries retained before this build.
    pub retained_states: usize,
    /// Application root build executions before this build (M04.3).
    pub root_build_executions: u64,
    /// Regional factory executions before this build (M04.3).
    pub regional_build_executions: u64,
    /// Boundary rebuild requests accepted by the planner (M04.3).
    pub invalidated_boundaries: u64,
    /// Boundary rebuilds committed regionally (M04.3).
    pub rebuilt_boundaries: u64,
    /// Redundant rebuild requests coalesced by the planner (M04.3).
    pub coalesced_rebuild_requests: u64,
    /// Root rebuilds taken instead of a regional plan (M04.3).
    pub root_fallbacks: u64,
    /// Most recent root fallback reason, when any (M04.3).
    pub last_root_fallback_reason: Option<String>,
    /// Active retained factories (M04.3).
    pub active_retained_factories: usize,
    /// Active subscriptions owned by retained boundaries (M04.3).
    pub active_regional_subscriptions: usize,
    /// Tracked pointer contacts right now (M05.1).
    pub active_pointer_contacts: usize,
    /// Gesture arenas alive right now (M05.1; one per contact).
    pub active_gesture_arenas: usize,
    /// Cumulative accepted recognizer verdicts (M05.1).
    pub accepted_gestures: u64,
    /// Cumulative rejected recognizer verdicts (M05.1).
    pub rejected_gestures: u64,
    /// Cumulative cancelled pointer sequences (M05.1).
    pub cancelled_pointer_sequences: u64,
    /// Scroll containers with an active activity (M05.3).
    pub active_scroll_activities: usize,
    /// Cumulative scroll offset applications (M05.3).
    pub scroll_offset_updates: u64,
    /// Fling executions started (M05.3).
    pub fling_executions: u64,
    /// Ballistic residual transfers to parent containers (M05.3).
    pub nested_residual_transfers: u64,
    /// Window items constructed by the last applied build (M05.3).
    pub virtualized_items_constructed: usize,
}

impl DiagnosticsInfo {
    pub(crate) fn effective_text_scale(&self) -> f32 {
        if self.text_scale > 0.0 {
            self.text_scale
        } else {
            1.0
        }
    }
}

/// Captured pointer binding for controls such as `Slider`. Unlike clicks it
/// receives the phase, position and control bounds.
pub(crate) struct PointerBinding {
    pub(crate) id: ButtonId,
    pub(crate) key: WidgetKey,
    pub(crate) owner: Option<WidgetKey>,
    handler: Option<PointerHandler>,
}

impl PointerBinding {
    pub(crate) fn id(&self) -> ButtonId {
        self.id
    }

    pub(crate) fn key(&self) -> &WidgetKey {
        &self.key
    }

    pub(crate) fn invoke(&mut self, store: &mut StateStore, sample: &PointerSample) -> bool {
        let Some(mut handler) = self.handler.take() else {
            return false;
        };
        let changed = match store.entries.get_mut(&self.key) {
            Some(state) => handler(&mut **state, sample),
            None => false,
        };
        self.handler = Some(handler);
        changed
    }
}

/// A keyboard binding registered during a build (Phase
/// 07G): either an app shortcut (`bind_key`, fires on chord
/// match within its overlay scope) or a focused-control key
/// handler (`bind_focused_key`, fires only while its key
/// owns logical focus, e.g. slider arrows).
pub(crate) struct KeyBinding {
    pub(crate) chord: KeyChord,
    pub(crate) key: WidgetKey,
    pub(crate) owner: Option<WidgetKey>,
    pub(crate) overlay_depth: usize,
    pub(crate) requires_focus: bool,
    handler: Option<StateHandler>,
}

impl KeyBinding {
    pub(crate) fn invoke(&mut self, store: &mut StateStore) -> bool {
        let Some(mut handler) = self.handler.take() else {
            return false;
        };
        let changed = store.apply(&self.key, &mut handler);
        self.handler = Some(handler);
        changed
    }
}

/// Handler for semantics value actions (Phase 07G),
/// adapted to `dyn Any`; receives the requested action so
/// widgets can implement Increment/Decrement/SetValue with
/// their own step/normalization rules.
pub(crate) type ValueActionHandler =
    Box<dyn FnMut(&mut dyn Any, super::semantics::SemanticsActionCall) -> bool + Send>;

/// Value-action registration for a widget key (Phase 07G).
pub(crate) struct ValueBinding {
    pub(crate) key: WidgetKey,
    pub(crate) owner: Option<WidgetKey>,
    handler: Option<ValueActionHandler>,
}

impl ValueBinding {
    pub(crate) fn invoke(
        &mut self,
        store: &mut StateStore,
        call: super::semantics::SemanticsActionCall,
    ) -> bool {
        let Some(mut handler) = self.handler.take() else {
            return false;
        };
        let changed = match store.entries.get_mut(&self.key) {
            Some(state) => handler(&mut **state, call),
            None => false,
        };
        self.handler = Some(handler);
        changed
    }
}

/// Component with persistent local state, such as `CounterWidget`. Applications
/// can implement this trait and claim state through the supplied context.
pub trait StatefulWidget: Sized {
    type State: 'static;

    /// Stable identity of this component instance.
    fn key(&self) -> &WidgetKey;

    /// Initial state created once per mounted key.
    fn initial_state(&self) -> Self::State;

    /// Builds the view and claims state in `ctx`.
    fn build(self, ctx: &mut BuildContext) -> crate::View;
}

/// Temporary context supplied by the runtime to
/// `Application::build_with_context`. Pure widgets do not require it.
pub struct BuildContext<'store> {
    store: &'store mut StateStore,
    component: Option<WidgetKey>,
    components: HashSet<WidgetKey>,
    /// Retained boundary stack (M04.3): the last entry owns every
    /// registration made while it is active.
    retained_stack: Vec<WidgetKey>,
    /// Boundaries declared in this pass, in declaration order.
    staged_retained: Vec<component::RetainedRegistration>,
    retained_present: HashSet<WidgetKey>,
    /// Root boundary of a regional execution (M04.3 planner), when this
    /// context rebuilds one region instead of the application root.
    regional_root: Option<WidgetKey>,
    /// Direct claims per owner in this pass (M04.3).
    claimed_by_owner: HashMap<Option<WidgetKey>, HashSet<WidgetKey>>,
    /// Regional feature usage per owner in this pass (M04.3).
    features_by_owner: HashMap<Option<WidgetKey>, component::RetainedFeatures>,
    /// Managed callback sites per owner in this pass (M04.3).
    callbacks_by_owner: HashMap<Option<WidgetKey>, HashMap<WidgetKey, ButtonId>>,
    /// Gesture detectors declared in this pass (M05.2).
    staged_detectors: Vec<DetectorRegistration>,
    gesture_bindings: Vec<GestureBinding>,
    detector_present: HashSet<WidgetKey>,
    /// Scroll controllers linked in this pass (M05.3).
    staged_scroll_controllers: Vec<(
        crate::ScrollId,
        std::sync::Arc<super::scroll_view::ScrollControllerInner>,
        Option<WidgetKey>,
    )>,
    /// Detector incarnations committed by the previous build (M05.3).
    previous_detectors: std::collections::HashMap<WidgetKey, u64>,
    /// Scroll metrics snapshot installed by the runtime (M05.3).
    scroll_metrics_snapshot:
        std::collections::HashMap<crate::ScrollId, super::scroll_view::ScrollMetrics>,
    /// Anchoring adjustments queued by builders (M05.3).
    scroll_adjustments: Vec<(crate::ScrollId, (f32, f32))>,
    callbacks: HashMap<WidgetKey, ButtonId>,
    issued: u64,
    diagnostics: DiagnosticsInfo,
    /// Previous frame's spatial outcome snapshot (KGA.4).
    spatial_preview: Option<std::sync::Arc<crate::SpatialRenderOutcome>>,
    /// Requests registered this build (KGA.4).
    spatial_requests: Vec<crate::SpatialRenderRequest>,
    /// Scope suffixes registered for retention (M08.5).
    retained_scope_suffixes: Vec<String>,
    /// Focus requests queued for commit application.
    focus_requests: Vec<WidgetKey>,
    /// Inspector enable claim for this build (M09.2).
    inspector_claim: Option<bool>,
    /// Runtime-inspection enable claim (M09.4).
    runtime_inspection_claim: Option<bool>,
    /// Last runtime snapshot installed for this build.
    runtime_snapshot: Option<std::sync::Arc<crate::widgets::RuntimeSnapshot>>,
    /// Last converted inspector snapshot installed for
    /// this build (M09.2).
    inspector_snapshot: Option<std::sync::Arc<crate::widgets::InspectorSnapshot>>,
    /// Previous frame's overflow reports (M09.2).
    overflow_reports: Vec<crate::OverflowReport>,
    /// Root theme of this build (installed by the Runtime
    /// from `AppConfig`, or by `set_theme` in manual
    /// previews). Default for ephemeral contexts: light.
    root_theme: MaterialTheme,
    /// Subtree theme overrides (`with_theme`); the top of the
    /// stack is the theme `theme()` resolves to.
    theme_stack: Vec<MaterialTheme>,
    /// Host-reported system appearance for this build
    /// (M07.1; installed by the Runtime, `None` = unknown).
    system_dark: Option<bool>,
    /// Resolved application locale for this build
    /// (installed by the Runtime from `AppConfig`;
    /// default `en` for ephemeral contexts).
    locale: String,
    /// Interaction-identity diagnostics raised this build
    /// (API-21 counter; interior because widget snapshot
    /// builds receive `&BuildContext`).
    interaction_warnings: std::cell::Cell<usize>,
    /// Root overlays registered this build (M07.4).
    overlays: Vec<RegisteredOverlay>,
    /// Scroll offsets from the frame used to compute virtual row windows.
    scroll_offsets: std::collections::HashMap<crate::ScrollId, usize>,
    /// Painted button rects snapshot from the last render
    /// (M07.5): anchored overlays (Select) place against
    /// the field's actual frame rect instead of a guess.
    painted_rects: std::sync::Arc<std::collections::HashMap<crate::ButtonId, (f32, f32, f32, f32)>>,
    /// New state staged for this pass. Failure drops these entries.
    staged: HashMap<WidgetKey, Box<dyn Any>>,
    present: HashSet<WidgetKey>,
    /// Retain previously visited virtual rows without claiming them. Keeping
    /// these keys separate preserves duplicate detection.
    retained: HashSet<WidgetKey>,
    virtual_windows: std::collections::HashMap<crate::ScrollId, super::VirtualWindow>,
    focus_destinations: Vec<crate::runtime::FocusDestination>,
    text_bindings: Vec<TextBinding>,
    focused_snapshot: Option<WidgetKey>,
    bindings: Vec<ButtonBinding>,
    pointer_bindings: Vec<PointerBinding>,
    back_bindings: Vec<BackBinding>,
    /// Current overlay focus scope depth (Phase 07D):
    /// destinations registered at depth > 0 trap focus
    /// cycling until the overlay closes.
    overlay_depth: usize,
    /// Shared Runtime invalidation slot (Phase 07E) used as
    /// the notifier for claimed/observed signals. Installed
    /// by the Runtime per build; `None` in manual previews.
    pending_arc: Option<Arc<std::sync::Mutex<crate::runtime::PendingSlot>>>,
    /// Task hub for this build (Phase 07E).
    task_hub: Arc<TaskHub>,
    /// App-scoped services snapshot (Phase 07E).
    services: Option<ServiceRegistry>,
    /// Subtree service overrides, innermost last.
    scoped_services: Vec<(TypeId, Arc<dyn Any + Send + Sync>)>,
    /// Subscription guards taken by `observe` in this build.
    signal_subscriptions: Vec<OwnedSubscription>,
    /// Animation controllers claimed in this build.
    animation_handles: Vec<(WidgetKey, AnimationController, Option<WidgetKey>)>,
    /// Signal identities observed in this build, with owners (M04.3).
    observed_owners: Vec<(usize, Option<WidgetKey>)>,
    /// Live dirty-identity set shared with the Runtime
    /// (RT-22 stage 1): signal sets insert their identity.
    dirty_arc: Option<Arc<std::sync::Mutex<std::collections::HashSet<usize>>>>,
    /// Dirty identities snapshot taken at this build's start.
    dirty_snapshot: Arc<std::collections::HashSet<usize>>,
    /// Keyboard bindings registered in this build (07G).
    key_bindings: Vec<KeyBinding>,
    /// System cursors registered in this build (07G).
    cursors: Vec<(crate::ButtonId, CursorKind, Option<WidgetKey>)>,
    /// Semantics value-action handlers (07G).
    value_bindings: Vec<ValueBinding>,
    /// Tooltip anchors claimed in this build (07G).
    tooltip_anchors: Vec<(crate::ButtonId, Option<WidgetKey>)>,
    /// Local constraints per LayoutBuilder key from the
    /// previous measure pass (Phase 07H.2); empty on the
    /// first build and in manual previews.
    builder_constraints: Arc<HashMap<WidgetKey, crate::BoxConstraints>>,
    /// LayoutBuilder keys claimed in this build (07H.2).
    layout_builders: Vec<WidgetKey>,
    /// Layout debug configuration claimed in this build.
    layout_debug: Option<crate::LayoutDebugConfig>,
    /// Pointer snapshot installed by the Runtime (07G):
    /// hovered/pressed button and focused destination's
    /// button, plus how long the current hover has lasted.
    pointer_hovered: Option<crate::ButtonId>,
    pointer_pressed: Option<crate::ButtonId>,
    pointer_focused_button: Option<crate::ButtonId>,
    hover_age: std::time::Duration,
    fallback: HashMap<TypeId, Box<dyn Any>>,
    error: Option<StateError>,
}

impl<'store> BuildContext<'store> {
    /// Creates a build context over a store. Public for manual previews.
    pub fn new(store: &'store mut StateStore) -> Self {
        Self {
            issued: store.events.issued,
            store,
            component: None,
            components: HashSet::new(),
            retained_stack: Vec::new(),
            staged_retained: Vec::new(),
            retained_present: HashSet::new(),
            regional_root: None,
            claimed_by_owner: HashMap::new(),
            features_by_owner: HashMap::new(),
            callbacks_by_owner: HashMap::new(),
            staged_detectors: Vec::new(),
            gesture_bindings: Vec::new(),
            detector_present: HashSet::new(),
            staged_scroll_controllers: Vec::new(),
            previous_detectors: std::collections::HashMap::new(),
            scroll_metrics_snapshot: std::collections::HashMap::new(),
            scroll_adjustments: Vec::new(),
            callbacks: HashMap::new(),
            root_theme: MaterialTheme::light(),
            system_dark: None,
            locale: crate::runtime::DEFAULT_LOCALE.to_string(),
            interaction_warnings: std::cell::Cell::new(0),
            overlays: Vec::new(),
            theme_stack: Vec::new(),
            scroll_offsets: std::collections::HashMap::new(),
            painted_rects: std::sync::Arc::new(std::collections::HashMap::new()),
            diagnostics: DiagnosticsInfo::default(),
            spatial_preview: None,
            spatial_requests: Vec::new(),
            retained_scope_suffixes: Vec::new(),
            focus_requests: Vec::new(),
            inspector_claim: None,
            runtime_inspection_claim: None,
            runtime_snapshot: None,
            inspector_snapshot: None,
            overflow_reports: Vec::new(),
            staged: HashMap::new(),
            present: HashSet::new(),
            retained: HashSet::new(),
            virtual_windows: std::collections::HashMap::new(),
            focus_destinations: Vec::new(),
            text_bindings: Vec::new(),
            focused_snapshot: None,
            bindings: Vec::new(),
            pointer_bindings: Vec::new(),
            back_bindings: Vec::new(),
            overlay_depth: 0,
            pending_arc: None,
            task_hub: Arc::new(TaskHub::new()),
            services: None,
            scoped_services: Vec::new(),
            signal_subscriptions: Vec::new(),
            animation_handles: Vec::new(),
            observed_owners: Vec::new(),
            dirty_arc: None,
            dirty_snapshot: Arc::new(std::collections::HashSet::new()),
            key_bindings: Vec::new(),
            cursors: Vec::new(),
            value_bindings: Vec::new(),
            tooltip_anchors: Vec::new(),
            builder_constraints: Arc::new(HashMap::new()),
            layout_builders: Vec::new(),
            layout_debug: None,
            pointer_hovered: None,
            pointer_pressed: None,
            pointer_focused_button: None,
            hover_age: std::time::Duration::ZERO,
            fallback: HashMap::new(),
            error: None,
        }
    }

    /// Innermost retained boundary active now (M04.3 owner), or `None`
    /// for registrations made by the root build itself.
    pub(crate) fn current_owner(&self) -> Option<WidgetKey> {
        self.retained_stack.last().cloned()
    }

    /// Records a direct claim or retention-only key under the current owner.
    fn record_claim(&mut self, key: &WidgetKey) {
        self.claimed_by_owner
            .entry(self.current_owner())
            .or_default()
            .insert(key.clone());
    }

    /// Flags regional-rebuild-relevant feature use under the current owner.
    fn record_feature(&mut self, feature: component::RetainedFeature) {
        let entry = self
            .features_by_owner
            .entry(self.current_owner())
            .or_default();
        match feature {
            component::RetainedFeature::Focus => entry.focus = true,
            component::RetainedFeature::LayoutBuilder => entry.layout_builder = true,
            component::RetainedFeature::VirtualWindow => entry.virtual_window = true,
        }
    }

    /// Registers editing events for a previously claimed key. Only the logically
    /// focused key in an active window receives edits.
    pub fn bind_text<S: 'static>(
        &mut self,
        key: WidgetKey,
        mut handler: impl FnMut(&mut S, &crate::editing::EditEvent) -> bool + Send + 'static,
    ) {
        let claimed = self.present.contains(&key);
        let expected = std::any::TypeId::of::<S>();
        let existing = self
            .store
            .type_of(&key)
            .or_else(|| self.staged.get(&key).map(|state| (**state).type_id()));
        if !claimed || (existing.is_some() && existing != Some(expected)) {
            self.record(StateError::BindingWithoutState {
                id: crate::ButtonId(0),
                key,
            });
            return;
        }
        let owner = self.current_owner();
        self.text_bindings.push(TextBinding {
            key,
            owner,
            snapshot: None,
            handler: Some(Box::new(move |raw: &mut dyn Any, event| {
                match raw.downcast_mut::<S>() {
                    Some(state) => handler(state, event),
                    None => false,
                }
            })),
        });
    }

    /// Registers a focus destination for atomic replacement on success. Duplicate
    /// keys reject the pass. Pressing an associated button requests focus without
    /// consuming the click binding.
    pub fn register_focus(
        &mut self,
        key: &WidgetKey,
        enabled: bool,
        button_id: Option<crate::ButtonId>,
    ) {
        self.record_feature(component::RetainedFeature::Focus);
        if self.focus_destinations.iter().any(|d| &d.key == key) {
            self.record(StateError::DuplicateFocusDestination(key.clone()));
            return;
        }
        self.focus_destinations
            .push(crate::runtime::FocusDestination {
                key: key.clone(),
                enabled,
                button_id,
                overlay_depth: self.overlay_depth,
            });
    }

    /// Does the build snapshot give `key` focus?
    pub fn is_focused(&self, key: &WidgetKey) -> bool {
        self.focused_snapshot.as_ref() == Some(key)
    }

    /// Focused destination in this snapshot, if any.
    pub fn focused_widget(&self) -> Option<&WidgetKey> {
        self.focused_snapshot.as_ref()
    }

    /// Destinations registered so far in this pass.
    pub fn focus_destination_count(&self) -> usize {
        self.focus_destinations.len()
    }

    pub(crate) fn set_focused_snapshot(&mut self, focused: Option<WidgetKey>) {
        self.focused_snapshot = focused;
    }

    /// Records a virtual list window so scrolling inside it can skip rebuilding.
    pub(crate) fn set_virtual_window(&mut self, id: crate::ScrollId, window: super::VirtualWindow) {
        self.record_feature(component::RetainedFeature::VirtualWindow);
        self.virtual_windows.insert(id, window);
    }

    /// Installs the frame's scroll offsets for this pass.
    pub(crate) fn set_painted_rects(
        &mut self,
        rects: std::sync::Arc<std::collections::HashMap<crate::ButtonId, (f32, f32, f32, f32)>>,
    ) {
        self.painted_rects = rects;
    }

    /// Painted rect (logical px) of a button from the last
    /// completed render, if it was painted (M07.5).
    pub fn painted_rect(&self, id: crate::ButtonId) -> Option<(f32, f32, f32, f32)> {
        self.painted_rects.get(&id).copied()
    }

    pub(crate) fn set_scroll_offsets(
        &mut self,
        offsets: std::collections::HashMap<crate::ScrollId, usize>,
    ) {
        self.scroll_offsets = offsets;
    }

    /// Current raw frame offset, initially zero. The compositor clamps it to the
    /// maximum during painting.
    pub fn scroll_offset(&self, id: crate::ScrollId) -> usize {
        self.scroll_offsets.get(&id).copied().unwrap_or(0)
    }

    /// Retains every key whose scope ends with `suffix`
    /// without claiming them (M08.5 route preservation:
    /// offstage entries keep their scoped state while
    /// only the active route builds).
    pub fn retain_scope_suffix(&mut self, suffix: &str) {
        if !self.retained_scope_suffixes.iter().any(|s| s == suffix) {
            self.retained_scope_suffixes.push(suffix.to_string());
        }
    }

    /// Queues a focus request to apply after this build's
    /// destination registry installs (M08.5 restoration).
    /// Requests for destinations absent from the new
    /// registry are dropped by the usual validation.
    pub fn request_focus(&mut self, key: &WidgetKey) {
        if !self.focus_requests.contains(key) {
            self.focus_requests.push(key.clone());
        }
    }

    /// Claims inspector capture enablement for this build
    /// (M09.2): applied at commit to the frame; capture
    /// itself runs in debug builds only.
    pub fn set_inspector_enabled(&mut self, enabled: bool) {
        self.inspector_claim = Some(enabled);
    }

    /// Last converted inspector snapshot, if capture ran
    /// on a previous frame (M09.2).
    pub fn inspector_snapshot(&self) -> Option<&crate::widgets::InspectorSnapshot> {
        self.inspector_snapshot.as_deref()
    }

    pub(crate) fn set_inspector_snapshot_cache(
        &mut self,
        snapshot: Option<std::sync::Arc<crate::widgets::InspectorSnapshot>>,
    ) {
        self.inspector_snapshot = snapshot;
    }

    /// Previous frame's structured overflow reports.
    pub fn overflow_reports(&self) -> &[crate::OverflowReport] {
        &self.overflow_reports
    }

    pub(crate) fn set_overflow_reports(&mut self, reports: Vec<crate::OverflowReport>) {
        self.overflow_reports = reports;
    }

    /// Claims runtime-inspection refresh for this build
    /// (M09.4): the Runtime converts a fresh snapshot at
    /// commit when enabled and caches it for the next build.
    pub fn set_runtime_inspection_enabled(&mut self, enabled: bool) {
        self.runtime_inspection_claim = Some(enabled);
    }

    /// Last converted runtime snapshot, if inspection ran
    /// on an applied build (M09.4).
    pub fn runtime_snapshot(&self) -> Option<&crate::widgets::RuntimeSnapshot> {
        self.runtime_snapshot.as_deref()
    }

    pub(crate) fn set_runtime_snapshot_cache(
        &mut self,
        snapshot: Option<std::sync::Arc<crate::widgets::RuntimeSnapshot>>,
    ) {
        self.runtime_snapshot = snapshot;
    }

    /// Retains a key without claiming it. Virtual lists use this for visited rows
    /// outside the viewport.
    pub fn retain(&mut self, key: &WidgetKey) {
        self.retained.insert(key.clone());
        self.record_claim(key);
    }

    /// Keys claimed or retained in this pass.
    pub fn claimed_keys(&self) -> Vec<WidgetKey> {
        self.present.iter().cloned().collect()
    }

    /// Installs diagnostics for this pass, including manual previews.
    pub fn set_diagnostics(&mut self, diagnostics: DiagnosticsInfo) {
        self.diagnostics = diagnostics;
    }

    /// Installs the previous frame's spatial preview
    /// (KGA.4 readback bridge snapshot, like diagnostics).
    pub fn set_spatial_preview(
        &mut self,
        preview: Option<std::sync::Arc<crate::SpatialRenderOutcome>>,
    ) {
        self.spatial_preview = preview;
    }

    /// Previous frame's native spatial render outcome, if
    /// any request executed. One-frame lag is inherent to
    /// the build->render order (documented bridge contract).
    pub fn spatial_preview(&self) -> Option<&crate::SpatialRenderOutcome> {
        self.spatial_preview.as_deref()
    }

    /// Registers an explicit spatial render request for
    /// execution after this build commits (KGA.4 §26).
    /// Widget code never touches the backend directly.
    pub fn request_spatial(&mut self, request: crate::SpatialRenderRequest) {
        self.spatial_requests.push(request);
    }

    /// Runtime snapshot for this build.
    /// Unified reduced-motion predicate (M08.2): the
    /// Runtime resolution — explicit host/application
    /// override wins over the theme token. This is the
    /// single entry point builds should consult.
    pub fn reduced_motion(&self) -> bool {
        self.diagnostics.reduced_motion
    }

    /// User text scale in effect. Text views already apply it;
    /// use this to grow fixed boxes that hold text, such as
    /// `VirtualList` rows.
    pub fn text_scale(&self) -> f32 {
        self.diagnostics.effective_text_scale()
    }

    pub fn diagnostics(&self) -> &DiagnosticsInfo {
        &self.diagnostics
    }

    /// Viewport snapshot for this construction (Phase 07C):
    /// frame logical size and density from the diagnostics
    /// snapshot, plus host-reported insets and keyboard
    /// metrics. Apps branch layout on
    /// `viewport().size_class(&Breakpoints::default())`
    /// while keeping the same keys/scroll ids, so state
    /// survives distribution changes.
    pub fn viewport(&self) -> super::responsive::ViewportInfo {
        let mut viewport = super::responsive::ViewportInfo::from_frame(
            self.diagnostics.logical_width as f32,
            self.diagnostics.logical_height as f32,
            self.diagnostics.density,
            super::responsive::WindowInsets {
                top: self.diagnostics.inset_top,
                left: self.diagnostics.inset_left,
                bottom: self.diagnostics.inset_bottom,
                right: self.diagnostics.inset_right,
            },
            self.diagnostics.keyboard_visible,
            self.diagnostics.keyboard_height,
        );
        viewport.reduced_motion = self.diagnostics.reduced_motion;
        viewport.text_scale = self.text_scale();
        viewport
    }

    /// Theme currently in scope for this construction: the
    /// innermost `with_theme` override, or the root theme
    /// installed by the Runtime. This is build-local state,
    /// never a global: sibling subtrees cannot observe each
    /// other's overrides, and the next build starts again
    /// from the root theme.
    pub fn theme(&self) -> &MaterialTheme {
        self.theme_stack.last().unwrap_or(&self.root_theme)
    }

    /// Host-reported system appearance for this build
    /// (M07.1): `Some(true)` dark, `Some(false)` light,
    /// `None` when the host cannot report one. `ThemeMode`
    /// resolution in the Runtime consumes the same value.
    pub fn system_dark(&self) -> Option<bool> {
        self.system_dark
    }

    pub(crate) fn set_system_dark(&mut self, dark: Option<bool>) {
        self.system_dark = dark;
    }

    /// Resolved application locale for this build (BCP 47,
    /// already normalized): explicit `locale:` wins, then
    /// the host system locale, then the framework fallback.
    /// Apps switch their own texts with a plain `match` on
    /// this value; the framework ships no dictionary format.
    pub fn locale(&self) -> &str {
        &self.locale
    }

    /// Installs the resolved locale of this context (the
    /// Runtime does it before every build from `AppConfig`;
    /// manual previews can do it explicitly).
    pub fn set_locale(&mut self, locale: impl Into<String>) {
        let normalized = crate::runtime::normalize_locale(&locale.into());
        self.locale = if normalized.is_empty() {
            crate::runtime::DEFAULT_LOCALE.to_string()
        } else {
            normalized
        };
    }

    /// Records an interaction-identity diagnostic for this
    /// build (API-21): an interactive control that cannot
    /// receive events because its required identity was
    /// never supplied. Surfaced via `BuildOutcome` and the
    /// next `DiagnosticsInfo` snapshot; never fails the build.
    /// Registers a root overlay for composition after
    /// this build (M07.4): the Runtime wraps the finished
    /// root with `overlay_host(one entry, barrier_id)`,
    /// so anchored panels position against the full frame
    /// and their hit areas cover the final layout. Calls
    /// during regional rebuilds are captured in the
    /// outcome but not recomposed there (the last full
    /// build's composition stands until the next one).
    pub fn register_overlay(
        &mut self,
        view: super::overlay::OverlayView,
        barrier_id: crate::ButtonId,
    ) {
        self.overlays.push(RegisteredOverlay { view, barrier_id });
    }

    pub(crate) fn record_interaction_warning(&self) {
        self.interaction_warnings
            .set(self.interaction_warnings.get() + 1);
    }

    /// Installs the root theme of this context (the Runtime
    /// does it before every build from `AppConfig`; manual
    /// previews can do it explicitly). Also clears any
    /// subtree override stack.
    pub fn set_theme(&mut self, theme: MaterialTheme) {
        self.root_theme = theme;
        self.theme_stack.clear();
    }

    /// Builds a subtree under `theme`; the previous theme is
    /// restored when `build` returns, whatever it built.
    pub fn with_theme<R>(&mut self, theme: MaterialTheme, build: impl FnOnce(&mut Self) -> R) -> R {
        self.theme_stack.push(theme);
        let result = build(self);
        self.theme_stack.pop();
        result
    }

    /// Builds a subtree under a clone of the current theme
    /// mutated by `update` (the same derivation rule as
    /// `MaterialTheme::derived`): the enclosing theme is
    /// never modified.
    pub fn with_derived_theme<R>(
        &mut self,
        update: impl FnOnce(&mut MaterialTheme),
        build: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let mut derived = self.theme().clone();
        update(&mut derived);
        self.with_theme(derived, build)
    }

    fn record(&mut self, error: StateError) {
        if self.error.is_none() {
            self.error = Some(error);
        }
    }

    /// Temporary fallback after a duplicate or incompatible claim. The runtime
    /// rejects the pass and keeps the previous root.
    fn fallback_state<S: 'static>(&mut self, initial: S) -> &mut S {
        match self
            .fallback
            .entry(TypeId::of::<S>())
            .or_insert_with(|| Box::new(initial) as Box<dyn Any>)
            .downcast_mut::<S>()
        {
            Some(state) => state,
            // The entry was just created with this type.
            None => unreachable!("fallback inserted with the requested type"),
        }
    }

    /// Lazily claims local state for `key`. A duplicate or incompatible claim
    /// records a `StateError` and returns temporary state so composition can
    /// finish before rejecting the entire pass.
    pub fn state<S: 'static>(&mut self, key: &WidgetKey, initial: impl FnOnce() -> S) -> &mut S {
        if !self.present.insert(key.clone()) {
            self.record(StateError::DuplicateKey(key.clone()));
            return self.fallback_state(initial());
        }
        self.record_claim(key);
        let expected = TypeId::of::<S>();
        let actual = self
            .store
            .type_of(key)
            .or_else(|| self.staged.get(key).map(|state| (**state).type_id()));
        if let Some(actual) = actual
            && actual != expected
        {
            self.record(StateError::TypeMismatch {
                key: key.clone(),
                expected,
                actual,
            });
            return self.fallback_state(initial());
        }
        if self.store.contains(key) {
            let entry = self
                .store
                .entries
                .get_mut(key)
                .expect("presence just checked");
            return match entry.downcast_mut::<S>() {
                Some(state) => state,
                None => unreachable!("type just checked"),
            };
        }
        // New keys start in staging and merge only after pass validation.
        let entry = self
            .staged
            .entry(key.clone())
            .or_insert_with(|| Box::new(initial()) as Box<dyn Any>);
        match entry.downcast_mut::<S>() {
            Some(state) => state,
            None => unreachable!("type just checked"),
        }
    }

    /// Mutably accesses previously claimed state without a duplicate claim, for
    /// example to update a virtual list's retained keys after building children.
    pub(crate) fn state_mut_existing<S: 'static>(&mut self, key: &WidgetKey) -> Option<&mut S> {
        self.store
            .entries
            .get_mut(key)
            .or_else(|| self.staged.get_mut(key))
            .and_then(|entry| entry.downcast_mut::<S>())
    }

    /// Reads existing state without claiming it, for example when previewing a
    /// component just built in the same pass.
    pub fn peek_state<S: 'static>(&self, key: &WidgetKey) -> Option<&S> {
        self.store
            .get_ref(key)
            .or_else(|| self.staged.get(key).and_then(|s| s.downcast_ref::<S>()))
    }

    /// Registers the IME snapshot provider for a binding
    /// previously registered with `bind_text` under the same
    /// key (Phase 06E: custom editors outside `TextField`).
    /// Without one, the Runtime falls back to the legacy
    /// `TextFieldState` snapshot path.
    pub fn bind_text_snapshot<S: 'static>(
        &mut self,
        key: WidgetKey,
        mut handler: impl FnMut(&S) -> Option<TextSnapshot> + Send + 'static,
    ) {
        let Some(binding) = self.text_bindings.iter_mut().find(|b| b.key == key) else {
            self.record(StateError::BindingWithoutState {
                id: crate::ButtonId(0),
                key,
            });
            return;
        };
        binding.snapshot = Some(Box::new(move |raw: &(dyn Any + 'static)| {
            raw.downcast_ref::<S>().and_then(&mut handler)
        }));
    }

    /// Captures pointer input after a state claim. The handler receives `Down`,
    /// `Move` and `Up` samples with bounds and reports effective changes.
    /// Captured releases never route to `on_click`.
    pub fn bind_pointer<S: 'static>(
        &mut self,
        id: ButtonId,
        key: WidgetKey,
        mut handler: impl FnMut(&mut S, &PointerSample) -> bool + Send + 'static,
    ) {
        let claimed = self.present.contains(&key);
        let expected = TypeId::of::<S>();
        let existing = self
            .store
            .type_of(&key)
            .or_else(|| self.staged.get(&key).map(|state| (**state).type_id()));
        if !claimed || (existing.is_some() && existing != Some(expected)) {
            self.record(StateError::BindingWithoutState { id, key });
            return;
        }
        let owner = self.current_owner();
        self.pointer_bindings.push(PointerBinding {
            id,
            key,
            owner,
            handler: Some(Box::new(
                move |raw: &mut dyn Any, sample: &PointerSample| match raw.downcast_mut::<S>() {
                    Some(state) => handler(state, sample),
                    None => false,
                },
            )),
        });
    }

    /// Registers a keyboard shortcut for `chord` (Phase
    /// 07G): fires when the Runtime resolves a key press
    /// with that exact chord, within the overlay scope
    /// active at registration. Plain-character chords are
    /// never intercepted while a text field owns focus
    /// (text keeps precedence); command chords (Ctrl/Alt/
    /// Meta) may still fire. `handler` returns whether the
    /// state changed. Requires `state` claimed for `key`.
    pub fn bind_key<S: 'static>(
        &mut self,
        chord: KeyChord,
        key: WidgetKey,
        handler: impl FnMut(&mut S) -> bool + Send + 'static,
    ) {
        self.bind_key_impl(chord, key, false, handler);
    }

    /// Registers a key handler that fires only while `key`
    /// owns logical focus (Phase 07G; slider arrows use
    /// this). Same handler contract as `bind_key`.
    pub(crate) fn bind_focused_key<S: 'static>(
        &mut self,
        chord: KeyChord,
        key: WidgetKey,
        handler: impl FnMut(&mut S) -> bool + Send + 'static,
    ) {
        self.bind_key_impl(chord, key, true, handler);
    }

    fn bind_key_impl<S: 'static>(
        &mut self,
        chord: KeyChord,
        key: WidgetKey,
        requires_focus: bool,
        mut handler: impl FnMut(&mut S) -> bool + Send + 'static,
    ) {
        let claimed = self.present.contains(&key);
        let expected = TypeId::of::<S>();
        let existing = self
            .store
            .type_of(&key)
            .or_else(|| self.staged.get(&key).map(|state| (**state).type_id()));
        if !claimed || (existing.is_some() && existing != Some(expected)) {
            self.record(StateError::BindingWithoutState {
                id: crate::ButtonId(0),
                key,
            });
            return;
        }
        let boxed: StateHandler =
            Box::new(move |raw: &mut dyn Any| match raw.downcast_mut::<S>() {
                Some(state) => handler(state),
                None => false,
            });
        let owner = self.current_owner();
        self.key_bindings.push(KeyBinding {
            chord,
            key,
            owner,
            overlay_depth: self.overlay_depth,
            requires_focus,
            handler: Some(boxed),
        });
    }

    /// Marks `id` as a tooltip anchor (Phase 07G): the
    /// Runtime arms its delayed reveal only for claimed
    /// anchors, so plain hovers never schedule work.
    pub(crate) fn register_tooltip_anchor(&mut self, id: crate::ButtonId) {
        if !self
            .tooltip_anchors
            .iter()
            .any(|(existing, _)| *existing == id)
        {
            let owner = self.current_owner();
            self.tooltip_anchors.push((id, owner));
        }
    }

    /// Claims a layout debug inspector configuration for
    /// the frame built from this build (Phase 07H.2).
    /// Last call per build wins; the Runtime applies it
    /// to the frame before the next render.
    pub fn set_layout_debug_config(&mut self, config: crate::LayoutDebugConfig) {
        self.layout_debug = Some(config);
    }

    /// Installs LayoutBuilder local constraints from the
    /// previous measure pass (Phase 07H.2). Runtime-only.
    pub(crate) fn set_builder_constraints(
        &mut self,
        constraints: Arc<HashMap<WidgetKey, crate::BoxConstraints>>,
    ) {
        self.builder_constraints = constraints;
    }

    /// Local constraints measured for LayoutBuilder
    /// `key` in the previous pass, if any (07H.2).
    pub fn layout_constraints(&self, key: &WidgetKey) -> Option<crate::BoxConstraints> {
        self.builder_constraints.get(key).copied()
    }

    /// Viewport-derived fallback constraints (Phase
    /// 07H.2): the drawable area as upper bounds. Used by
    /// `LayoutBuilder` on the first build, before any
    /// measure pass has recorded its local allotment;
    /// afterwards the recorded local constraints rule.
    pub fn viewport_constraints(&self) -> crate::BoxConstraints {
        let viewport = self.viewport();
        let width = viewport.available_width();
        let height = viewport.available_height();
        crate::BoxConstraints::new(
            0,
            Some(if width.is_finite() {
                width.ceil().max(0.0) as usize
            } else {
                0
            }),
            0,
            Some(if height.is_finite() {
                height.ceil().max(0.0) as usize
            } else {
                0
            }),
        )
    }

    /// Registers `key` as a LayoutBuilder claimed by
    /// this build (Phase 07H.2): the Runtime measures
    /// the applied tree and rebuilds once with the
    /// recorded local constraints when they changed.
    pub fn register_layout_builder(&mut self, key: WidgetKey) {
        self.record_feature(component::RetainedFeature::LayoutBuilder);
        // RT-13 (Phase M03): duplicate builder keys are a
        // build error, not a silent last-wins — same rule
        // as duplicate state claims.
        if self.layout_builders.contains(&key) {
            self.record(StateError::DuplicateKey(key));
        } else {
            self.layout_builders.push(key);
        }
    }

    /// Registers the system cursor shown while `id` is
    /// hovered (Phase 07G). Last registration per id wins.
    pub fn set_cursor(&mut self, id: crate::ButtonId, kind: CursorKind) {
        self.cursors.retain(|(existing, _, _)| *existing != id);
        let owner = self.current_owner();
        self.cursors.push((id, kind, owner));
    }

    /// Registers the semantics value-action handler for
    /// `key` (Phase 07G): Increment/Decrement/SetValue
    /// calls from `Runtime::perform_semantics_action`,
    /// with the widget's own step/normalization rules.
    pub(crate) fn register_value_action<S: 'static>(
        &mut self,
        key: WidgetKey,
        mut handler: impl FnMut(&mut S, super::semantics::SemanticsActionCall) -> bool + Send + 'static,
    ) {
        let claimed = self.present.contains(&key);
        let expected = TypeId::of::<S>();
        let existing = self
            .store
            .type_of(&key)
            .or_else(|| self.staged.get(&key).map(|state| (**state).type_id()));
        if !claimed || (existing.is_some() && existing != Some(expected)) {
            self.record(StateError::BindingWithoutState {
                id: crate::ButtonId(0),
                key,
            });
            return;
        }
        let owner = self.current_owner();
        self.value_bindings.push(ValueBinding {
            key,
            owner,
            handler: Some(Box::new(move |raw: &mut dyn Any, call| {
                match raw.downcast_mut::<S>() {
                    Some(state) => handler(state, call),
                    None => false,
                }
            })),
        });
    }

    /// Hover snapshot from the Runtime (Phase 07G): is
    /// this button the current hover target (mouse/pen)?
    pub fn is_hovered(&self, id: crate::ButtonId) -> bool {
        self.pointer_hovered == Some(id)
    }

    /// Press snapshot from the Runtime (Phase 07G).
    pub fn is_pressed(&self, id: crate::ButtonId) -> bool {
        self.pointer_pressed == Some(id)
    }

    /// Whether this button belongs to the focused
    /// destination in this build's snapshot (Phase 07G).
    pub fn is_button_focused(&self, id: crate::ButtonId) -> bool {
        self.pointer_focused_button == Some(id)
    }

    /// How long the current hover target has been hovered
    /// (Phase 07G; zero when nothing is hovered). Used by
    /// timed hover affordances such as `Tooltip`.
    pub fn hover_age(&self) -> std::time::Duration {
        self.hover_age
    }

    pub(crate) fn set_pointer_snapshot(
        &mut self,
        hovered: Option<crate::ButtonId>,
        pressed: Option<crate::ButtonId>,
        focused_button: Option<crate::ButtonId>,
        hover_age: std::time::Duration,
    ) {
        self.pointer_hovered = hovered;
        self.pointer_pressed = pressed;
        self.pointer_focused_button = focused_button;
        self.hover_age = hover_age;
    }

    /// Registers one gesture detector declared by
    /// `GestureDetector::build` (M05.2): identity, recognizer kinds
    /// and owned callbacks, tagged with the innermost retained
    /// boundary as owner. Duplicate keys reject the pass.
    pub(crate) fn register_detector(
        &mut self,
        key: WidgetKey,
        kinds: super::gesture_detector::DetectorKinds,
        handlers: Vec<(
            super::gesture_detector::GestureCallbackKind,
            super::gesture_detector::GestureCallback,
        )>,
    ) {
        if !self.detector_present.insert(key.clone()) {
            self.record(StateError::DuplicateKey(key.clone()));
        }
        let owner = self.current_owner();
        let incarnation = match self.previous_detectors.get(&key) {
            Some(&previous) => previous,
            None => self.store.next_detector_incarnation(&key),
        };
        self.staged_detectors.push(DetectorRegistration {
            key: key.clone(),
            owner: owner.clone(),
            kinds,
            incarnation,
        });
        for (kind, handler) in handlers {
            self.gesture_bindings.push(GestureBinding {
                detector: key.clone(),
                kind,
                owner: owner.clone(),
                handler: Some(handler),
            });
        }
    }

    /// Installs the previous build's detector incarnations (M05.3):
    /// keys that survive keep their incarnation; reappearing keys
    /// receive a fresh one from the store counter.
    pub(crate) fn set_previous_detectors(
        &mut self,
        previous: std::collections::HashMap<WidgetKey, u64>,
    ) {
        self.previous_detectors = previous;
    }

    /// Installs the scroll metrics snapshot from the last render.
    pub(crate) fn set_scroll_metrics_snapshot(
        &mut self,
        snapshot: std::collections::HashMap<crate::ScrollId, super::scroll_view::ScrollMetrics>,
    ) {
        self.scroll_metrics_snapshot = snapshot;
    }

    /// Scroll metrics snapshot for `id` from the last render, if any.
    pub fn scroll_metrics(&self, id: crate::ScrollId) -> Option<super::scroll_view::ScrollMetrics> {
        self.scroll_metrics_snapshot.get(&id).copied()
    }

    /// Links a scroll controller to its container for this build.
    /// A second link for the same id in one pass replaces the first.
    pub(crate) fn register_scroll_controller(
        &mut self,
        id: crate::ScrollId,
        inner: std::sync::Arc<super::scroll_view::ScrollControllerInner>,
    ) {
        let owner = self.current_owner();
        self.staged_scroll_controllers
            .retain(|(existing, _, _)| *existing != id);
        self.staged_scroll_controllers.push((id, inner, owner));
    }

    /// Queues a scroll-position adjustment applied at commit
    /// (virtualization anchoring, M05.3 ADR-021).
    pub(crate) fn queue_scroll_adjustment(&mut self, id: crate::ScrollId, delta: (f32, f32)) {
        self.scroll_adjustments.push((id, delta));
    }

    /// Binds accepted clicks to previously claimed state. The handler returns
    /// whether state changed; `false` skips rebuilding. Unbound explicit IDs
    /// route to `Application::on_click`.
    pub fn bind_button<S: 'static>(
        &mut self,
        id: ButtonId,
        key: WidgetKey,
        mut handler: impl FnMut(&mut S) -> bool + Send + 'static,
    ) {
        let claimed = self.present.contains(&key);
        let expected = TypeId::of::<S>();
        let existing = self
            .store
            .type_of(&key)
            .or_else(|| self.staged.get(&key).map(|state| (**state).type_id()));
        let type_ok = existing == Some(expected);
        if !claimed || (existing.is_some() && !type_ok) {
            self.record(StateError::BindingWithoutState { id, key });
            return;
        }
        let owner = self.current_owner();
        self.bindings.push(ButtonBinding {
            id,
            owner,
            handler: ClickHandler::State(
                key,
                Box::new(move |raw: &mut dyn Any| match raw.downcast_mut::<S>() {
                    Some(state) => handler(state),
                    None => false,
                }),
            ),
        });
    }

    /// Registers a Back/Escape handler for `key` (Phase
    /// 07D): invoked by the Runtime on `Event::BackRequested`
    /// in reverse registration order (after the IME check)
    /// until one returns `true`. Typical use: close the top
    /// overlay, else pop the navigator. Requires `state`
    /// to have been claimed for `key` in this build.
    pub fn bind_back<S: 'static>(
        &mut self,
        key: WidgetKey,
        mut handler: impl FnMut(&mut S) -> bool + Send + 'static,
    ) {
        let claimed = self.present.contains(&key);
        let expected = TypeId::of::<S>();
        let existing = self
            .store
            .type_of(&key)
            .or_else(|| self.staged.get(&key).map(|state| (**state).type_id()));
        if !claimed || (existing.is_some() && existing != Some(expected)) {
            self.record(StateError::BindingWithoutState {
                id: crate::ButtonId(0),
                key,
            });
            return;
        }
        let owner = self.current_owner();
        self.back_bindings.push(BackBinding {
            key,
            owner,
            handler: Some(Box::new(move |raw: &mut dyn Any| {
                match raw.downcast_mut::<S>() {
                    Some(state) => handler(state),
                    None => false,
                }
            })),
        });
    }

    /// Current overlay focus scope depth (0 = base content).
    pub fn overlay_depth(&self) -> usize {
        self.overlay_depth
    }

    /// Builds overlay content under a focus-trapped scope:
    /// destinations registered inside get this depth, focus
    /// cycling stays inside while the overlay is present,
    /// and focus returns to the pre-overlay destination on
    /// close (handled by the Runtime's focus manager).
    pub fn with_overlay_scope<R>(&mut self, build: impl FnOnce(&mut Self) -> R) -> R {
        self.overlay_depth += 1;
        let result = build(self);
        self.overlay_depth -= 1;
        result
    }

    // --- Reactive state, async tasks and services (07E) ---

    pub(crate) fn set_pending_arc(
        &mut self,
        pending: Arc<std::sync::Mutex<crate::runtime::PendingSlot>>,
    ) {
        self.pending_arc = Some(pending);
    }

    pub(crate) fn set_dirty_shared(
        &mut self,
        live: Arc<std::sync::Mutex<std::collections::HashSet<usize>>>,
        snapshot: Arc<std::collections::HashSet<usize>>,
    ) {
        self.dirty_arc = Some(live);
        self.dirty_snapshot = snapshot;
    }

    /// Number of distinct signal/computed identities marked
    /// dirty since the previous applied build (RT-22: captured
    /// by `observe`/`signal` notifiers and snapshotted at this
    /// rebuild's start; the regional planner maps them to the
    /// retained boundaries that observed them).
    pub fn dirty_signal_count(&self) -> usize {
        self.dirty_snapshot.len()
    }

    pub(crate) fn set_task_hub(&mut self, hub: Arc<TaskHub>) {
        self.task_hub = hub;
    }

    pub(crate) fn set_services(&mut self, services: ServiceRegistry) {
        self.services = Some(services);
    }

    /// Installs the scoped-service stack captured at a retained boundary's
    /// declaration (M04.3 regional execution).
    pub(crate) fn set_scoped_services(
        &mut self,
        scoped: Vec<(TypeId, Arc<dyn Any + Send + Sync>)>,
    ) {
        self.scoped_services = scoped;
    }

    /// Installs the overlay depth captured at declaration (M04.3).
    pub(crate) fn set_overlay_depth(&mut self, depth: usize) {
        self.overlay_depth = depth;
    }

    fn invalidation_notifier(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        let pending = self.pending_arc.clone()?;
        // RT-02 (Phase M00.1): merging the pending slot is
        // not enough — an idle host blocked in `select` /
        // waiting for a frame request never wakes to drain
        // it. The notifier also wakes the host through the
        // task hub (same callback worker completions use);
        // hosts coalesce redundant wakes.
        let hub = Arc::downgrade(&self.task_hub);
        Some(Arc::new(move || {
            // RT-19: a poisoned pending mutex must not silently
            // drop the invalidation — recover uniformly.
            pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .merge(Invalidation::Rebuild);
            if let Some(hub) = hub.upgrade() {
                hub.wake();
            }
        }))
    }

    /// Claims (creating on first use) the reactive signal
    /// stored under `key`, reusing the widget state store:
    /// the same `Signal` handle persists across builds and
    /// is garbage-collected with the key like any state.
    /// The Runtime invalidation notifier is (re)installed
    /// on every claim, so `set` from any thread (including
    /// binding handlers) schedules exactly one rebuild.
    pub fn signal<T: Clone + PartialEq + Send + Sync + 'static>(
        &mut self,
        key: &WidgetKey,
        initial: impl FnOnce() -> T,
    ) -> Signal<T> {
        let signal = self
            .state::<Signal<T>>(key, || Signal::new(initial()))
            .clone();
        if let Some(notifier) = self.invalidation_notifier() {
            let identity = signal.identity();
            let wrapped = self.dirty_wrapped(identity, notifier);
            let owner = self.current_owner();
            self.signal_subscriptions.push(OwnedSubscription {
                owner,
                _guard: Box::new(signal.install_notifier(wrapped)),
            });
        }
        signal
    }

    /// Reads a signal and subscribes this build to it: the
    /// subscription lives only for bugs applied builds —
    /// replaced on the next applied build, so widgets that
    /// stop reading the signal release it automatically.
    pub fn observe<T: Clone + PartialEq + Send + Sync + 'static>(
        &mut self,
        signal: &Signal<T>,
    ) -> T {
        let notifier = self
            .invalidation_notifier()
            .unwrap_or_else(|| Arc::new(|| {}) as Arc<dyn Fn() + Send + Sync>);
        self.observe_source(signal.identity(), notifier, |callback| {
            signal.subscribe_erased(callback)
        });
        signal.get()
    }

    /// Reads a computed value and subscribes this build to
    /// all of its (transitive) dependencies.
    pub fn observe_computed<T: Clone + Send + Sync + 'static>(
        &mut self,
        computed: &Computed<T>,
    ) -> T {
        let notifier = self
            .invalidation_notifier()
            .unwrap_or_else(|| Arc::new(|| {}) as Arc<dyn Fn() + Send + Sync>);
        let identity = computed.identity();
        self.observe_source(identity, notifier, |callback| {
            computed.subscribe_erased(callback)
        });
        computed.get()
    }

    /// Claims (creating on first use) the animation
    /// controller stored under `key` (Phase 07F). The same
    /// handle persists across builds; `spec` is re-applied
    /// each claim preserving progress. Claimed controllers
    /// are advanced by the Runtime tick and released when
    /// the key disappears from builds.
    pub fn animation(&mut self, key: &WidgetKey, spec: AnimationSpec) -> AnimationController {
        // Claiming twice in one build (e.g. an app pre-claims
        // an overlay controller to prune finished exits, then
        // `overlay_host_animated` claims it again) must return
        // the same handle without a DuplicateKey: the second
        // claim reuses the first instead of re-claiming state.
        if let Some((_, existing, _)) = self
            .animation_handles
            .iter()
            .find(|(existing_key, _, _)| existing_key == key)
        {
            let controller = existing.clone();
            controller.configure(spec);
            return controller;
        }
        let controller = self
            .state::<AnimationController>(key, || AnimationController::new(spec))
            .clone();
        controller.configure(spec);
        let owner = self.current_owner();
        self.animation_handles
            .push((key.clone(), controller.clone(), owner));
        controller
    }

    /// Wraps an invalidation notifier so effective changes
    /// also record their cell identity in the shared dirty
    /// set (RT-22 stage 1). Poison recovery is uniform (RT-19).
    fn dirty_wrapped(
        &self,
        identity: usize,
        notifier: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<dyn Fn() + Send + Sync> {
        let dirty = self.dirty_arc.clone();
        Arc::new(move || {
            if let Some(dirty) = &dirty {
                dirty
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(identity);
            }
            notifier();
        })
    }

    fn observe_source(
        &mut self,
        identity: usize,
        notifier: Arc<dyn Fn() + Send + Sync>,
        subscribe: impl FnOnce(Arc<dyn Fn() + Send + Sync>) -> Box<dyn Any + Send>,
    ) {
        // Deduplication is per (identity, owner): the same cell observed
        // by two boundaries needs one subscription for each (M04.3).
        let owner = self.current_owner();
        if self.observed_owners.contains(&(identity, owner.clone())) {
            return;
        }
        self.observed_owners.push((identity, owner.clone()));
        let wrapped = self.dirty_wrapped(identity, notifier);
        let guard = subscribe(wrapped);
        self.signal_subscriptions.push(OwnedSubscription {
            owner,
            _guard: guard,
        });
    }

    /// Task hub for background work (Phase 07E). Spawn from
    /// handlers/builds; results arrive via `spawn_into`
    /// signals or `TaskHandle` slots after the Runtime
    /// drains completions at frame boundaries.
    pub fn tasks(&self) -> Arc<TaskHub> {
        self.task_hub.clone()
    }

    /// Resolves a shared service by type: innermost subtree
    /// override first, then the app-scoped registry.
    pub fn service<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        let wanted = TypeId::of::<T>();
        for (id, erased) in self.scoped_services.iter().rev() {
            if *id == wanted {
                return erased.clone().downcast::<T>().ok();
            }
        }
        self.services.as_ref().and_then(|registry| registry.get())
    }

    /// Provides a service for the rest of this build
    /// (subtree-scoped; does not persist across builds).
    pub fn provide_service<T: Send + Sync + 'static>(&mut self, service: Arc<T>) {
        self.scoped_services
            .push((TypeId::of::<T>(), service as Arc<dyn Any + Send + Sync>));
    }

    /// Builds a subtree with `service` shadowing any
    /// app-scoped instance of `T` for the duration.
    pub fn with_service<T: Send + Sync + 'static, R>(
        &mut self,
        service: Arc<T>,
        build: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.scoped_services
            .push((TypeId::of::<T>(), service as Arc<dyn Any + Send + Sync>));
        let result = build(self);
        self.scoped_services.pop();
        result
    }

    /// Builds a subtree with every entry of `registry`
    /// installed as scoped services for the duration (the
    /// page-binding role: `GetPage::binding` populates a
    /// fresh registry whose entries shadow app-scoped
    /// services only inside that page's build).
    pub fn with_services<R>(
        &mut self,
        registry: &ServiceRegistry,
        build: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let start = self.scoped_services.len();
        self.scoped_services.extend(registry.snapshot_entries());
        let result = build(self);
        self.scoped_services.truncate(start);
        result
    }

    /// Number of claims so far, excluding retention-only keys.
    pub fn claimed_count(&self) -> usize {
        self.present.len()
    }

    /// First error recorded in this build, if any.
    pub fn error(&self) -> Option<&StateError> {
        self.error.as_ref()
    }

    /// Validates this pass, journals insertions and returns staged registries.
    /// Only the final successful pass determines which keys survive.
    pub(crate) fn finish(mut self, root: &crate::View) -> Result<BuildOutcome, StateError> {
        if let Some(error) = self.error.take() {
            return Err(error);
        }
        let events = self.validate_callbacks(root)?;
        self.validate_retained_mounted(root)?;
        self.validate_detectors_mounted(root)?;
        let all_ids = self
            .bindings
            .iter()
            .map(|b| b.id)
            .chain(self.pointer_bindings.iter().map(|b| b.id));
        let mut unique = HashSet::new();
        for id in all_ids {
            if !unique.insert(id) {
                return Err(StateError::DuplicateBinding(id));
            }
        }
        let inserted = self.staged.keys().cloned().collect();
        self.store.entries.extend(self.staged.drain());
        let retained_all: HashSet<WidgetKey> =
            self.present.union(&self.retained).cloned().collect();
        Ok(BuildOutcome {
            overlays: std::mem::take(&mut self.overlays),
            interaction_warnings: self.interaction_warnings.get(),
            events,
            retained: retained_all,
            retention_scope_suffixes: std::mem::take(&mut self.retained_scope_suffixes),
            focus_requests: std::mem::take(&mut self.focus_requests),
            inspector_enabled: self.inspector_claim,
            runtime_inspection_enabled: self.runtime_inspection_claim,
            inserted,
            bindings: std::mem::take(&mut self.bindings),
            pointer_bindings: std::mem::take(&mut self.pointer_bindings),
            back_bindings: std::mem::take(&mut self.back_bindings),
            signal_subscriptions: std::mem::take(&mut self.signal_subscriptions),
            animation_handles: std::mem::take(&mut self.animation_handles),
            windows: std::mem::take(&mut self.virtual_windows),
            destinations: std::mem::take(&mut self.focus_destinations),
            text_bindings: std::mem::take(&mut self.text_bindings),
            key_bindings: std::mem::take(&mut self.key_bindings),
            cursors: std::mem::take(&mut self.cursors),
            value_bindings: std::mem::take(&mut self.value_bindings),
            tooltip_anchors: std::mem::take(&mut self.tooltip_anchors),
            layout_builders: std::mem::take(&mut self.layout_builders),
            layout_debug: self.layout_debug,
            observed: {
                let mut seen = HashSet::new();
                self.observed_owners
                    .iter()
                    .filter(|(identity, _)| seen.insert(*identity))
                    .map(|(identity, _)| *identity)
                    .collect()
            },
            observed_owners: std::mem::take(&mut self.observed_owners),
            claimed_by_owner: std::mem::take(&mut self.claimed_by_owner),
            retained_registrations: std::mem::take(&mut self.staged_retained),
            features_by_owner: std::mem::take(&mut self.features_by_owner),
            callback_sites_by_owner: std::mem::take(&mut self.callbacks_by_owner),
            detectors: std::mem::take(&mut self.staged_detectors),
            gesture_bindings: std::mem::take(&mut self.gesture_bindings),
            scroll_controllers: std::mem::take(&mut self.staged_scroll_controllers),
            scroll_adjustments: std::mem::take(&mut self.scroll_adjustments),
            spatial_requests: std::mem::take(&mut self.spatial_requests),
        })
    }
}
