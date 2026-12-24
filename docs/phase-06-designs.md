# Phase 06 technical designs (06B–06F)

Status: 06B–06F implemented (see the "Implemented"
notes in their sections). Phase 07A tokens live in
`material.rs`; Phase 07B declarative styles, control
templates and the build-time theme context are implemented
(see the closing note). Each
design is grounded in 06A measurements (bench `pipeline_bench`
at commit `8f70c0e`/06E baseline and 06A re-runs, plus
on-device Diagnostics on a physical Adreno 619).

## Measured bottlenecks (06A evidence, ordered by impact)

1. **Full rebuild + layout + composition every frame.**
   Every interaction rebuilds the whole View tree, then
   measures/arranges everything and re-emits the full
   DisplayList. On the phone the overview screen measures
   Layout ≈ 5–6 ms per rebuild even for a static list of
   68 commands, before any rasterization. This is the
   largest fixed cost on the CPU path and the main CPU cost
   on the GPU path.
2. **CPU rasterization incl. per-frame ras­terizer work.**
   CPU backend overview raster ≈ 39 ms (1080×2156 phone)
   vs ≈ 10 ms GPU raster+record. Vector scenes: CPU
   blur-regions-100 ≈ 188–284 ms (load-dependent) vs GPU
   ≈ 32–50 ms. Text on CPU re-rasterizes glyphs through
   the shared mask path every frame (no retained glyph
   layer); GPU text is atlas-cached.
3. **Cold resource creation.** First-frame costs dominate
   unique content: GPU shadow-100 cold ≈ 0.2–1.8 s (load
   dependent) vs warm ≈ 43–75 ms — pipeline creation,
   texture/mask uploads and render-target creation. The
   pool now counts allocations, destructions and
   reuse-misses (`targets_destroyed`, `pool_reuse_misses`)
   so churn is measurable per scene.
4. **Exact-size render-target reuse.** The pool reuses
   only exact-size Free entries. Audit (06A): reusing a
   larger target is *not* semantics-preserving today —
   layer compositing samples FULL_UV and blur/mask passes
   process the whole entry image, so edge texels outside
   the layer bounds would leak into filters. Buckets
   therefore require the sub-rect work in 06C first.
5. **Backdrop blur nondeterminism (GPU).** The backdrop
   GPU checksum varies run-to-run (…206/…300/…471) while
   CPU checksums are exact. The region snapshot copies
   only region+margin; blurred edges sample stale target
   contents outside the copied region. Experimental path;
   06C should clear or fully cover the snapshot target.

## 06B — Incremental Layout & Rendering

**Implemented in 06B (`0.0.0-1l`):** content-addressed
layout skeleton cache (subtree hash over layout-relevant
fields only; paint-only changes hit; Custom subtrees never
cached), parsed-font + shaped-layout caches in the
typography manager (the per-measure `FontParser::parse`
was a dominant repeated cost), structural reconciliation
counters (unchanged/updated/inserted/removed/replaced/
reordered/duplicates), and damage tracking (previous vs
current bounds with effect margins, escalating to full).
Rasterization stays complete (partial raster needs
retained pixels — 06C), reported honestly as
`partial_raster: false`. Measured on the bench scene:
layout phase 0.021 ms → 0.017 ms with root-hit reuse;
on-device Lab overlay shows layout ≈ 0.11 ms for its
27-node tree after warm-up vs ≈ 5–6 ms full layout in 06A.

Original design notes:

- Dirty flags on View nodes: rebuild only collects changed
  subtrees (State writes already know the mutated key).
- Layout invalidation keyed by (subtree identity,
  constraints, density, scroll window): cache measured
  sizes for clean subtrees; VirtualList already windows
  rows — extend the same idea to static lists.
- Paint invalidation: DisplayList segments per subtree
  with stable WidgetKey identity; compositor emits only
  dirty segments plus damage rects (clip/scroll aware).
- Reconciliation: today the tree is rebuilt by value and
  matched by position/bindings on each frame. 06B keeps
  by-value building but diffs against the previous tree
  by WidgetKey to decide layout/paint dirtiness.
- Success metrics: static-screen rebuild drops from
  full layout+composition to near-zero; measured via
  FrameHistory (build/layout/composition stages).

## 06C — Retained Resources & Layer Cache

**Implemented in 06C (`0.0.0-1m`):** identity separation
(structural `NodeId`, layout/paint hashes, shallow paint
fingerprints, font generation as resource revision in the
frame plan key); owned retained DisplayList copies with
byte accounting (execution still replays the freshly
composed list — per-segment translated replay is future
work); frame plans Full/ReusePrevious/Partial (Custom
scenes never reuse or partially repaint); CPU partial
rendering (per-rectangle clear + clip, pixel-exact vs full
render in tests); GPU present-mode persistent target with
copy-to-swapchain enabling partial replay (offscreen GPU
reuses whole frames but falls back to full for changes);
64px size-bucketed pool targets with sub-rect UV sampling
in composite/blend/mask/shadow/backdrop passes; a 32-entry
content-addressed retained-layer cache for filterless,
backdrop-free GPU layers (pinned pool entries, protected
from same-frame eviction/recycling, deterministic LRU
tie-break); backdrop snapshot clearing (bench backdrop
checksum stable across runs, where 06A varied); and an
identity-preference fix for the swapchain pre-transform
(Android presented frames rotated 90° before this — found
on physical Adreno 619 during 06C validation, where the
Gallery, Layers screen, Performance Lab overlay (new
reused/retained/layer-cache rows) and relaunch cycle were
verified on Vulkan).

Original design notes:

- DisplayList with ownership: retained command buffers
  per subtree (invalidated with 06B dirty flags), uploaded
  once (vertex/texture/mask resources keyed by content,
  not by frame).
- Persistent resources: glyph atlas pages, texture and
  mask caches already persist; extend lifetime policy to
  the render-target pool (size-bucket reuse becomes safe
  once layer compositing samples explicit sub-rects and
  filter passes are region-aware — measure with
  `pool_reuse_misses`/`targets_destroyed`).
- Layer cache: cache composited offscreen layer results
  keyed by (content hash of layer DisplayList, bounds,
  opacity, blend, filter, mask); invalidate on any input
  change. Backdrop blur must snapshot-then-clear the
  full snapshot target to remove edge nondeterminism.
- Success metrics: churn counters near zero for static
  scenes; cold/warm gap in bench scenarios collapses.

## 06D — Native GPU Vector Rasterization

**Implemented in 06D (`0.0.0-1m+06D.1` + closing commit):**
strategy B (compute coverage) chosen over stencil-and-cover
and CPU tessellation — geometry preparation stays shared
with the CPU rasterizer (one flatten/stroke pass feeds both
routes), packed `GpuEdge` SSBOs feed a compute shader
(`vector_coverage.comp`: 8×8 workgroups, 4 pixels per
invocation, S×S winding samples with the CPU scanline's
half-open crossing convention, NonZero + EvenOdd in one
pass; S=8 for tiny jobs, S=4 otherwise). Jobs are batched
per submission: edges/outputs packed at cumulative offsets
selected by push constants, one descriptor set, chunked
submits of 64 jobs with barriers host→compute and
compute→transfer per chunk; results land directly in the
same R8 mask images the hybrid route uploads (no readback),
so gradients, blends, clips, layers and masks compose
unchanged and coverage textures live in the existing bounded
mask cache. Routing (`VectorRasterMode::{Hybrid,Gpu,Auto}`,
default Auto, unrelated to `BackendPreference::Auto`) is
explicit with counted fallbacks and hard limits
(262144 edges / 16.7M pixels per job; Auto work cap
calibrated on RADV: GPU cold ≈ hybrid for circles-1000
(109 vs 92 ms) but ~5× slower for beziers-1000 (701 vs
147 ms), where Auto falls back). Diagnostics/Lab report
mode, compute capability, jobs/dispatches/edges/bytes and
geometry + coverage-submit times. Verified: differential
tests CPU vs hybrid vs GPU coverage within existing
tolerances, Vulkan validation clean on RADV and llvmpipe,
and on physical Adreno 619 (compute supported; Lab Text &
paths in GPU mode). Tile binning deferred by evidence:
batching already removed per-job submit/descriptor overhead
(877 ms → 109 ms cold circles), and remaining cost is the
S² sample×edge product, which tiles would only partially
address — revisit if profiles demand it.

Original design notes:

- Replace CPU coverage masks with GPU tessellation:
  stencil-and-cover for fills (exact fill rules via
  stencil parity), analytic coverage for strokes.
- Keep the CPU rasterizer as the semantic reference:
  golden-image tests compare GPU vs CPU coverage within
  the existing tolerance (max channel error 1 interior).
- Compute coverage is the fallback for tile-based GPUs
  (Adreno) if stencil-and-cover proves slow there;
  decide with Performance Lab path scenarios on device.
- Success metrics: paths-beziers-1000 cold no longer pays
  CPU tessellation + mask upload (~48–118 ms); warm path
  cost approaches rect batching.

## 06E — Typography & CPU Optimization

**Implemented in 06E (`0.0.0-1n`, `0.0.0-1n+06E.2`):** scope
narrowed to what a real code editor needs. Glyph runs
already existed (`TextLine`/`PositionedGlyph` plus the 06B
shaped-layout cache keyed by content/font/size/density);
06E adds line-aware controller navigation (up/down with
scalar-column preservation over LF/CRLF and multibyte text,
shift-extend variants, `InsertNewline`), `MultilineTextGeometry`
(cursor XY per byte offset, hit testing, per-line selection
rects), `PaintSink::draw_text` (custom paints can draw
shaped text; `DrawCommand::DrawText` became owned), and
generalized IME routing through the focused text binding
(`EditEvent::Ime*` + optional `bind_text_snapshot`) — before
this, IME commits only reached `TextField` states, which
the `editor-codigo` real app exposed on device. SIMD was
not pursued: no CPU text hot spot profiled as dominant
(per-line shaping hits the cache; a 10001-line document
opens and first-frames in ~0.2 s on desktop). The CPU
rasterizer SIMD item below remains future work.

Original design notes:

- Glyph runs: shape once per text run (keyed by content,
  font, size, density), reuse layout + atlas rects;
  today text layout is re-measured in every layout pass.
- CPU rasterizer: SIMD-friendly row blending and blur
  (the horizontal/vertical passes in `effects/blur.rs`
  dominate CPU effect scenes), premultiplied framebuffer
  avoided intentionally (RGB main buffer is a contract —
  optimize within it: span caching, hoisted bounds).
- Success metrics: CPU overview raster (39 ms phone)
  and CPU blur-regions bench drop measurably with
  checksums unchanged.

## 06F — Adaptive Backend & Frame Scheduling

**Implemented in 06F (`0.0.0-1o`):** `Auto` probes once at
frame creation — Vulkan on eligible hardware (integrated/
discrete/virtual GPU types; never software/CPU Vulkan
implementations such as llvmpipe), CPU otherwise — and an
Auto-selected GPU backend that rejects a scene transitions
permanently to CPU (state preserved, retained pixels
invalidated, reason recorded; never alternating). Explicit
`Gpu` keeps strict errors. Selection reason is reported in
`FrameStats`/`DiagnosticsInfo`. Scheduling: hosts already
block on `Runtime::frame_wait` (no idle wakeups; invalidation
coalescing was already in place); 06F adds
`Runtime::set_frame_interval` for host refresh-rate pacing,
an opt-in `Application::wants_periodic_ticks` for polling
apps (dashboard-class), and GPU-cache release on pause for
background memory relief (lazily recreated on resume).
Verified with the `dashboard` real app on a physical
Adreno 619 (Auto→`gpu-vulkan` with reason recorded,
periodic sampling, pause/resume, background/resume cycle)
and on desktop. Deferred by evidence: blur-sigma quality
scaling and energy/thermal adaptation (no reliable
cross-platform signal; quality degradation stays opt-in).

Original design notes:

- Capability profiles from real device facts (already in
  GpuInfo: device class, API version, timestamp support,
  memory budget tier): pick backend per profile, never
  per frame; explicit user preference always wins.
- Safe fallback: strict GPU scene rejection stays an
  error in tests/tools; product apps may opt into a
  documented one-time startup fallback (host-probed, as
  Android does today) — never silent per-frame switching.
- Scheduling: use 06A counters (requested/executed/
  presented/skipped + history slow frames) to drive
  frame-rate adaptation for animations (e.g. degrade
  blur sigma before dropping frames), and to keep the
  device asleep when nothing is dirty (already the
  on-demand model — verify with presented/history).
- Energy: sustained-animation scenarios in the
  Performance Lab measure frame times over minutes;
  thermal state from the OS is reported when exposed,
  never inferred as exact power.

## Phase 07B implemented note

Declarative styles resolve field by field in this order:
widget defaults, theme tokens (`DesignTokens` + color
roles of the same `MaterialTheme`, no second theme
system), component style, variant (Primary/Secondary/
Ghost/Danger), visual state (selected, focused, hovered,
pressed, disabled — in that order), and explicit builder
modifiers. `Button`, `Card`, `Checkbox`, `Switch`,
`ListTile` and `TextField` accept the layers through
typed builders (`themed`, `variant_with_theme`,
`control_style`, `state`, `enabled`); unstyled controls
keep their legacy rendering exactly. Control templates
are slot-based traits (button/card/list-tile/toggle/text
field parts plus the resolved style) that only compose
visual structure: identity, hit-testing, focus, bindings
and IME remain in the owning widget, and templates hold
no callbacks. The theme context is build-local state on
`BuildContext` (root installed by the Runtime,
`with_theme`/`with_derived_theme` subtree overrides,
restored on return) — no globals; `Runtime::set_theme`
replaces the root theme and schedules a rebuild.
Related fixes: flex row children are measured with their
remaining width so wrapped text no longer overflows next
to fixed siblings, and styled composite controls no
longer leak the functional-button mint default. Deferred
to independent phases: runtime hover tracking (hover is a
caller-supplied snapshot; pressed feedback already comes
from the compositor), long-word breaking beyond
`TextWrap::Word`/`Character` semantics, and any official
Discord network integration (the reference app stays
behind its local gateway trait).

## Phase 07C implemented note

Responsive layout is build-local state, not globals:
`Breakpoints` (configurable compact/medium bounds,
Material-3 defaults 600/840, sanitized) map the available
width to a size class, and `ViewportInfo` (window logical
size = frame + insets, density, orientation, insets,
keyboard visibility/occlusion) is installed into every
build's diagnostics snapshot by the Runtime and read via
`BuildContext::viewport()`. Semantics: `available_*`
subtracts insets (the drawable area); on `adjustResize`
hosts the frame already shrinks for the keyboard, so
`keyboard_visible` signals adaptation while
`keyboard_height` (overlay occlusion) stays 0; overlay
hosts report occlusion via `Runtime::set_keyboard_occlusion`.
The Android host reports content-rect insets before each
resize rebuild (status bar ≈ 89 logical px on the
validation POCO). Distribution changes preserve state
because apps keep the same widget keys and scroll ids in
every branch (verified by test: text field draft,
checkbox and scroll offset survive a compact→expanded
resize). Long words already break by character under
`TextWrap::Word` in the typography engine (now covered by
tests, including inside a flex row); the Discord composer
scrolls horizontally following the cursor. Deferred: a
runtime hover/orientation-change event stream (apps poll
the viewport snapshot per build, which is sufficient for
resize/keyboard rebuilds), tablet-physical validation
(no tablet device available; medium distribution verified
on phone via forced Gallery mode and in-process tests),
and physical rotation handling (pre-existing pending item
from 06C).

## Phase 07D implemented note

Navigation is an owned typed value (`Navigator<S, R>`):
screens are Rust values (no string routes), the root
cannot be popped, results are delivered once through an
interior lock so builds can consume them, and independent
section navigators are just more instances. Apps keep
widget state keyed by `WidgetKey` and scroll by `ScrollId`
across pushes/pops, which is what preserves screens.
Overlays compose into the same view tree through a new
engine overlap flow (`Flow::Overlay`): the base child
sizes the node, later layers arrange over the full rect
(root-aware, so sub-rect hosts like a Scaffold body work),
paint in stack order and hit-test topmost-first. Modal
entries add a full-area barrier button under their panel,
so base controls never receive presses behind a modal
(verified on device: tapping Send behind an edit dialog
dismissed it via the barrier without sending). Focus
destinations carry an overlay depth: cycling and requests
are trapped at the deepest scope, and the pre-overlay
destination is restored on close. Back/Escape
(`Event::BackRequested`) resolve IME → `bind_back`
bindings (reverse registration) → `Application::on_back`
→ legacy focus clear; Android forwards system Back via
`ImeActivity.onBackPressed` → JNI only when unconsumed
does the activity finish, and desktop Escape maps to the
same event. Placement reuses 07C viewport metrics:
centered dialogs, bottom sheets/snackbars above keyboard
occlusion, anchored menus clamped/flipped inside the
viewport (anchor rects come from pointer samples). Known
limits: there is no automatic focus into the first dialog
field on open (apps/pointer taps drive it), anchored
menus estimate panel size for flipping, and animations/
transitions between overlays remain future work.

## Phase 07E implemented note

Reactive state reuses the widget store: `Signal<T>` is a
cloneable handle claimed by key (`BuildContext::signal`
installs the Runtime pending-invalidation notifier), so
persistence and GC follow the existing key lifecycle.
`observe` subscriptions are rebuilt every applied build
(the previous build's guards drop atomically), and
explicit `Subscription` guards unsubscribe on drop —
including when widget state holding them is collected.
Effective-change-only notification (`set` with equality)
plus pending-slot consolidation means N updates before a
flush cost one root rebuild (incremental layout cache
still applies); there is deliberately no granular
per-widget rebuild while the Runtime rebuilds the root.
`Computed<T>` is pull-based memoization keyed by
dependency versions (graphs are acyclic by construction:
deps are fixed at creation). Async work runs on plain
std threads behind `TaskHub`: completions queue in a
mutex-guarded channel-like deque, wake the host through a
callback (Linux wake pipe in `select`; Android guarded
JNI attach + post-to-handler frame request — workers
never touch graphics resources), and are applied on the
UI thread by `Runtime::drain_async` at tick/flush/
dispatch. `spawn_into` bumps a per-signal generation so
superseded completions are dropped; cancellation delivers
`Cancelled` immediately and the worker's late result is
discarded. Services are plain typed `Arc<T>` instances in
a registry (app-scoped via `Application::services`, plus
`with_service` subtree shadowing) — no DI container.
Deferred: a bounded thread pool (thread-per-task is
enough for widget-scale work), async/await syntax, and
streaming/backpressure primitives.

## Phase 07F implemented note

Animations reuse the Runtime scheduler and the widget
store: `AnimationController` handles are claimed by key
(`BuildContext::animation`, deduplicated within a build)
and stored like any widget state, so identity persists
across rebuilds and controllers are released when their
key leaves the build. The Runtime advances claimed
controllers by the scheduler's monotonic elapsed time on
every tick — never by frame count — and requests frames
only while at least one is playing (`frame_wait` and
`FrameOutcome::needs_next_frame` include claimed
animations); suspension discards the elapsed gap via the
scheduler's stale reference, so resume does not jump.
Declarative widgets snapshot from/to values in state and
retarget from the current interpolated value (progress
restarts at the current value, no jump to the old
origin); opacity/color changes are paint-only and reuse
the incremental layout cache, while size/padding/
translation go through layout. There is still no
view-level render transform: scale/rotation interpolate
as `Tween` values for custom-paint users (component-wise
transform lerp documented; angles should be lerped and
rebuilt). `Navigator` records the last
push/pop/replace/pop_to as a `NavTransition`; apps render
it with `AnimatedSwitcher`/`transition_pair`, where the
incoming screen is current, painted and hit-tested on
top, and the outgoing snapshot is released when its
controller completes (consecutive operations overwrite
the record and retarget). `overlay_host_animated` plays
entries forward on open and in reverse on `closing`
(idempotent per build), keeps the modal barrier *above*
a closing panel so neither base nor dying-panel buttons
receive presses, skips completed exits (apps prune them
from their stack), and renders unanimated entries exactly
like `overlay_host`. Deferred: render-transform views
(true scale/rotation of arbitrary subtrees), a physical
spring simulation (the curve is an analytic normalized-
time oscillator), and per-widget granular rebuilds
(invalidation remains the Runtime root rebuild with the
incremental layout cache).

## Phase 07G implemented note

Dispatcher regression root cause: the 07E shared pending
slot refactor converted `rebuild_after_click`'s direct
`pending = Paint` downgrade into `merge_pending(Paint)`,
but `Invalidation::merge` keeps the higher rank, so a
pending `Rebuild` survived the immediate rebuild and
`flush` rebuilt twice. Fixed with an explicit
compare-and-downgrade under the slot lock; merge
consolidation elsewhere is unchanged (the pre-existing
test now passes unmodified).

Pointer interaction reuses the existing hit areas and
capture bindings: hosts dispatch free hover-capable
motion as `Event::Hover` (mouse/stylus only — touch
never hovers), the Runtime fires Enter/Leave pointer
phases to registered pointer bindings and rebuilds only
when the target actually changes (steady movement is
free), presses track hover silently, and cancellation
clears press, capture and hover together. Widgets built
with a context merge automatic hovered/pressed/focused
into their control state (`Button::build_with_context`;
Checkbox/Switch/TextField always), and the Runtime
resolves the system cursor from per-build registrations
(`ctx.set_cursor`) applied natively by hosts (X11 font
cursors via `XDefineCursor`; never drawn into the
framebuffer).

Keyboard resolution moved into the Runtime behind
`Event::Key { chord }`: focused-control keys first
(slider arrows/Home/End), then shortcuts restricted to
the deepest overlay scope (plain characters never
preempt a focused text field; Ctrl/Alt/Meta chords may),
then structural keys (Tab traversal through the modal-
aware FocusManager, Escape through the 07D Back chain),
then text editing for the focused editor, then
Enter/Space activation of the focused destination's
button through the normal click path. Semantics
descriptors attach to views (widgets set role/label/
value from their builders; functional `button()` derives
the label from a direct text child; custom paint joins
only when labelled), the compositor collects nodes with
logical bounds in paint order with deterministic
FNV-based ids, and `perform_semantics_action` executes
activate/toggle as a real press at the node center
(barriers/clipping apply), focus through the modal-
aware manager, and value actions through per-widget
registered setters — refusing disabled nodes, undeclared
actions and stale ids. Android exposes the tree through
a framework `AccessibilityNodeProvider` (virtual nodes,
snapshot over JNI; actions map back onto the same
Runtime entry points) — verified end-to-end with
`uiautomator dump` on a physical Adreno 619 (clickable
labelled Button nodes), while TalkBack speech/actions
were not exercised (no TalkBack service on the test
ROM) and AT-SPI remains deferred (the platform-neutral
tree is the contract a future bridge consumes).
Reduced motion (`MotionTokens.reduced_motion` or the
host-reported preference — Android reads
`ANIMATOR_DURATION_SCALE` read-only) makes theme-token
animation specs zero-duration and finishes claimed
controllers instantly at tick boundaries, always
reaching the final state. Deferred: nested semantics
hierarchy (the Android provider flattens under the
root), semantics `ScrollTo`, structure-change
accessibility events, spatial (arrow-key) navigation
beyond focused-control keys, and AT-SPI. (Hierarchy,
`ScrollTo`, change events and TalkBack validation landed
later; see `modernization/platform-architecture.md`.)
