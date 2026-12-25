# Kairux Modernization Roadmap (from Phase M00 Audit)

This is the record of finished work. What comes next is in
[the development route](../ROADMAP.md).

Baseline: HEAD `e9e3f75` (07H.2). This roadmap is a plan, not a commitment
to dates; each phase keeps the acceptance discipline in `AGENTS.md`
(targeted checks during work, strict suites at phase end, full regressions
at milestones, evidence before claims). Finding IDs refer to
`../audit/findings.md`.

## Execution order and dependencies

Spec order M01→M12 is retained, with two audit-driven adjustments:

1. **M00.1 Critical Stabilization (mandatory, completed).** The fast-track
   patch became a required phase before modernizing the public API.
   Completed in commits `a770d23` (REN-01/02), `994bd17` (TYP-01),
   `6282d01` (GST-04), `38dcf2d` (RT-09), `98377c4` (REN-16),
   `2f0c72c` (RT-01/02), `1a55cf3` (REN-03, REN-04 elevated to P0 and
   fixed), `fe4aca5` (SEC-01/02), `fb9088f` (test wiring). Per-finding
   resolutions, evidence and residuals: `../audit/findings.md` §M00.1.
   Validation: full suites green (697 default / 740 Vulkan / 17 release
   layout_debug / 17 Android host), clippy at the 9-warning baseline in
   all profiles, physical Adreno 619 lifecycle + present-mode stress.
2. **M03 before M02.** The `ui!` grammar's literal policy (API-22) cannot
   finalize before `Length`/`Insets` exist, so M03's type decisions are a
   hard entry criterion for M02 implementation (M02 design research may
   start earlier; code lands after). **M01 is the next phase after M00.1.**

Dependency graph (edges = "must precede"):

```
M00.1 (done) ──► M01 ──► M03 ──► M02
                      │       │       │
                      ├────► M07      ├────► M11
                      │       │       │
                      └────► M11 ◄────┘
M04 ──► M08        M06 ──► M10 (SEC-07 recovery builds on REN-03)
M04 ──► M05        M09 (parallelizable from M01; gates M12)
M03 ──► M05 (scroll/layout contracts)   M12 depends on all
```

## M00.1 — Critical Stabilization (mandatory — completed)

Goal: land confirmed correctness fixes with small blast radius before any
public-API modernization.
Findings closed: REN-01, REN-02, SEC-01, SEC-02, GST-04, RT-09, REN-16,
RT-01, RT-02, REN-03 (propagation; recovery residuals in M06/M10),
REN-04 (confirmed by construction, elevated to P0, fixed), TYP-01
(partial: same-font `.notdef`; cross-font fallback pending M06).
Exit evidence (all met): each finding's acceptance test green; SEC-01
device lifecycle stress clean; full suites CPU+Vulkan green; clippy at
baseline. Details in `../audit/findings.md` §M00.1 resolutions.

## M01 — Public API Architecture (completed)

Goal: one coherent facade. **Done** in `12b4714` (ARQ-03 type moves),
`2c2ddbb` (component contract), `fb485d0` (launch/prelude/namespaces),
`b51e90b` (Gallery migration proof). Contracts:
`public-api-spec.md`, `component-contract.md` (ADR-001…005),
`api-migration.md`. Next phase is **M03** (type decisions gate M02). Root-export the app skeleton
(`Application`, `AppConfig`, `MaterialTheme`, `Scaffold`, `Text`), define
`prelude` + `advanced` tiers (inventory §5), unify the trait convention so
stateful widgets compose through `child()` (API-13/UI-04 — the single most
load-bearing decision), one launch entry name (API-02/11), identity rules
(API-21/25, UI-05 decision: explicit keys for stateful nodes), diagnostics
tiering (API-29), deprecate legacy surface (API-31, API-33), restrict
`content_max_width` (LAY-19). Compatibility shims at old paths for one
cycle; cli/web/examples templates migrate in the same phase (ECO-04/05).
Findings: API-01…06, API-08…18, API-21, API-25, API-26, API-28, API-29,
API-31, API-33, API-34, ARQ-03, ECO-04, ECO-05.
Exit: minimal app compiles with prelude only; examples + cli template +
web mirror build against the new facade; `cargo test` full green.

## M02 — Declarative UI Compiler (`ui!`) (completed)

Goal: std-only proc-macro expanding to existing builders/`View` — no
interpreted runtime language. **Done**: internal `kairux-macros` crate
(std-only `proc_macro`, hand-written parser/registry/expansion),
`kairux::ui` + prelude. Contract: `declarative-ui-spec.md`.
Explicit ctx form `ui!(ctx; …)` (no assumed ambient name);
M02 supported const-id `on_click`; **M04.2** adds contextual callbacks
and bounded event allocation. Gallery: Wrap/Flexible demos migrated to
`ui!` plus a dedicated declarative M02 Layout section
(Length, SafeArea, if/for, Scroll, Slider state). Macro-crate
compile cost measured (~0.8 s cold / ~0.2 s incremental, isolated
target dir).
Findings: UI-01…06, ECO-07 (additive-only, as recommended).

## M03 — UI Construction & Layout Engine (completed)

Goal: one length/constraint model. **Done** in `e034c05` (Length),
`f616144` (constraints/cache/flex), `dcae87e` (coherence/inspector/
LayoutBuilder), `56c2b93` (VirtualList). Contract:
`layout-contract.md` (ADR-L1…L7). Next phase is **M02** (its `Length`
entry criterion is now met). `Length`/`Insets`/`Constraints` types
with decided `From` ergonomics (API-22/27, ECO-06 budget), minimums
propagated or removed (LAY-01), honest `Option` bounds eliminating the
width-0 sentinel (LAY-02), height-bound policy (LAY-03), flex contract
documented/pinned (LAY-09), intrinsic matrix pinned (LAY-10), cache-key
completeness (LAY-11), paint-vs-measure size contract (LAY-15), scroll
cap fix (LAY-08), VirtualList allotment height (LAY-16), Box precedence
pinned (LAY-21), SafeArea host contract completed with Scaffold/AppBar
options (LAY-20, widgets in M07), Grid decision (LAY-22: build or
document non-goal), hash/alloc perf (LAY-17/18), LayoutBuilder convergence
(RT-12/13).
Exit: layout contract tests for every row of the audit matrix; Gallery
Layout screen re-validated at 320/393/600/840/1280 × densities 1.0/2.75.

## M04 — Reactive Component Runtime

Baseline (M04 entry): HEAD `ce005c0` — CPU 719 passed, Vulkan 762
passed, rustc/clippy zero warnings in `--workspace --all-targets`
(default and `--features vulkan`, `-D warnings`), zero external
crate dependencies. The zero-warnings policy is permanent
(`AGENTS.md`). RT-01/RT-02/RT-09 were already fixed in M00.1;
remaining M04 acceptance requires verified localized reconstruction.
Secondary repositories are out of scope for M04; BrasaCine is
explicitly out of scope.
Goal: correct wake/invalidation semantics, then staged granular rebuilds.
Step 1 (correctness): pending epoch (RT-01), wake-on-signal (RT-02),
TaskHub leaks/panics/cancel/shutdown (RT-04…08, SEC-12), `Times` reset
(RT-09), double-rebuild coalescing (RT-10), reconcile cost/gating
(RT-11), `observe_computed` identity (RT-15), outcome accuracies
(RT-17…21), monolith split (ARQ-02).
Step 2 (granular staging, RT-22): dirty-key capture from `observe()` →
retained subtree factories + per-key registry slices → context
snapshot/restore at element position → live-region replacement with
root-rebuild fallback. One runtime, one store throughout.
Exit: RT acceptance tests; build-count benchmarks on Gallery screens
show subtree rebuilds skip unrelated subtrees; no second runtime exists.
Status: **Step 1 completed** (RT-01/02/09 in M00.1; RT-04…08/10/11/
15/17…21 + SEC-12 + ARQ-02 in M04, commits `aff2d15`…`eea463d`;
final verification CPU 734 / Vulkan 777, zero warnings).
**RT-22 completed for explicit retained boundaries in M04.3**:
dirty-key capture (stage 1) plus retained factories, owner-tagged
registries and the regional planner now skip unrelated subtrees with
measured execution counts. One runtime, one store throughout; no
second runtime was introduced. Boundaries using focus, LayoutBuilder
or virtual windows keep the recorded root fallback.

### M04.2 — Component Identity & Declarative Events

Baseline `0ca8066` (734 default / 777 Vulkan). Explicit component scopes,
mounted callback sites, typed functions and multi-pass retention rollback
are implemented. See ADR-006/007, `reactive-runtime-contract.md` and the
Reactive State & Services Gallery counters.

### M04.3 — Granular Component Rebuilding (completed)

Baseline `39c2ae1` (743 default / 786 Vulkan). ADR-008 retained
boundaries, owner-tagged registries, the regional planner with recorded
root fallback, and execution-count diagnostics are implemented and
verified in `tests/regional.rs` and the Gallery keyed counters
(converted to retained boundaries). Build-only measurement (40-counter
app, debug, CPU config): regional median 0.106 ms vs root 1.281 ms;
no FPS or rasterization claim follows. Layout and rasterization remain
whole-tree operations.

### M04.4 — Runtime Integration & Acceptance (completed)

Baseline `57e3560` (754 default / 797 Vulkan). Final acceptance of the
whole M04 runtime: bounded completion delivery with worker
backpressure (ADR-009), atomic admission, prompt cooperative shutdown,
the RT-03 dropped-wake epilogue on Android, and acceptance suites
covering stress workloads, concurrent invalidation, partial-plan
coherence, factory resource release and loopback service integration.
Consolidated evidence: `docs/modernization/m04-acceptance-report.md`.
**M04 is complete.** Remaining regional limitations (focus,
LayoutBuilder and virtual-window boundaries stay on the root path) are
recorded with their phases in that report.

### M05 — Gesture & Scroll Engine

Goal: unified pointer envelope + arena on the existing dispatch (no
parallel event system). Envelope gains id/device/time (GST-02); arena
owns sessions/competing recognizers/capture arbitration; timers ride
tick/`frame_wait` (tooltip pattern). Fixes: nested-scroll remainder
(GST-04), session cleanup routing (GST-05), hover clocks (GST-06/RT-14),
capture-vs-scroll policy decided and tested (GST-08), Linux held-drag
hover (GST-10), Android secondary-pointer (SEC-10), wheel units defined
(GST-12), horizontal scroll container decision, offset preservation
policy (GST-13), hit-shape limits documented (GST-11), slider-focus
policy revisited with arena data (GST-07).
Exit: synthetic pointer-sequence tests (ids+timestamps) for
tap/long-press/double-tap/pinch/drag-scroll; parity across
host-neutral tests; device spot-check on Android.

#### M05.4 — Interaction Integration & Acceptance (completed)

Consolidated audit of M05.1–M05.3 against the actual code.
Corrected: ballistic flings dying after one step on a float
residual; provisional `Down` commits leaking from Slider/TextField
(no `Cancel` delivery existed — now ADR-023 with commit deferral
and pre-press restore); wheel input fighting residual momentum;
hover-clock staleness (GST-06 closed by ADR-022's single runtime
clock). Measured: zero root builds for plain drag+fling;
virtual-list construction bounded by the window at 1k/10k/100k
items; ballistic displacement sampling-rate independent.
Consolidated evidence: `docs/modernization/m05-acceptance-report.md`.
**M05 is complete.** Remaining by design: GST-07 (slider focus
policy), GST-09 (hover device fidelity), GST-11 (rectangular hit
shapes), GST-12 per-notch wheel magnitude (host-defined), GST-13
lossy shrink clamp (documented policy); variable-extent
virtualization deferred. M06 handoff findings (Android hot-resume
blank surface in the presentation path, subtree transforms,
scroll damage limits) are recorded in `docs/audit/findings.md`.

#### M05.3 — Scroll Engine, Physics & Virtualization (completed)

Axis-aware canonical scroll state with per-axis remainder chaining,
elapsed-time physics (ballistic fling, bouncing overscroll/spring,
programmatic animation) owned by the runtime scheduler, a queued
`ScrollController` with change-only metrics observers, a
metrics-driven `ScrollBar`, fixed-extent virtualization with
structural anchoring, and detector incarnation enforcement.
Contracts: `docs/modernization/scroll-contract.md` (ADR-019/020) and
`docs/modernization/virtualization-contract.md` (ADR-021).
Validation: 801 default / 844 Vulkan executed (baseline at
`855df6f` reconciled by clean-worktree rerun to 789/832); horizontal
drag, observer labels and controller Jump/Animate verified on the
physical Android device, including a compositor culling fix for
content past one viewport width. Still open by design: GST-06
(`hover_age` two clocks), GST-12 per-notch wheel magnitude
(host-defined), and variable-extent virtualization (deferred plan,
not implemented). Physical simultaneous multi-touch remains
synthetic-sequence evidence only (ADB limitation).

#### M05.2 — Gesture Recognizers & Declarative API (completed)

Public recognizers through the existing arena: double tap with
documented single-tap deferral, long press via scheduler deadlines,
axis drag and pan with typed events and bounded velocity estimation,
and cooperative pinch/rotation over two-contact collectives.
`GestureDetector` composes through builders and `ui!` with
owner-tagged callbacks. Physical multi-touch remains synthetic-
sequence evidence only (no ADB simultaneous contacts); fling and
scroll physics belong to M05.3.

#### M05.1 — Pointer Input & Gesture Arena (completed)

Baseline `6b9e400` (767 default / 810 Vulkan). Normalized envelope
(`PointerId`/device/`time_us`/modifiers on every pointer event),
per-contact arena arbitrating tap vs axis-drag vs vertical scroll
with deterministic rules, host translation-only Android/Linux paths,
GST-08 capture policy decided, GST-10 fixed, GST-14 compatibility
policy applied (ADR-013). Contracts:
`docs/modernization/input-contract.md` and `gesture-contract.md`.
Physical multi-touch remains synthetic-sequence evidence only;
pinch/rotation/long-press/double-tap recognizers and public gesture
APIs belong to M05.2, scroll physics to M05.3.

## M06 — Rendering & Composition

Goal: honest error/lifetime semantics in the GPU backend.
Findings: REN-01…16 (hash fixes, error propagation + Auto recovery,
present-mode buffer lifetimes REN-04 with device validation, retained
replay-or-delete decision REN-06, partial-execution honesty REN-07,
aggregate vector bounds REN-08, pool-exhaustion surfacing REN-09,
region-scoped snapshots REN-10, budget accounting REN-11, glyph limits
REN-12, dead-code/scan dedup REN-13, damage coverage REN-14, parity
contract REN-15, CPU layer cap REN-16), ARQ-01 split, TYP-01/02/03/05/06/
13/16/17 (fallback, shaping, kerning cache, UAX #14/bidi subsets,
format matrix, hinting/gamma defaults, hot paths).
Exit: fault-injection tests for device-lost; validation-layer-clean
present-mode run on hardware; CPU↔GPU parity within documented budget.

#### M06.8 — Kairux Performance Architecture (KPA)

Performance work follows the technological-independence
rules: zero external crates in the core, own engines
throughout, standard library / intrinsics / OS APIs / direct
Vulkan only, portable scalar references for any acceleration,
and measurements before architectural change. The block
order below is provisional and re-ranked by measured cost:

- KPA-00 Core Performance Baseline (completed, see below).
- KPA-01 Memory & Data-Oriented Architecture.
- KPA-02 Reactive Runtime Optimization.
- KPA-03 Incremental Layout Engine.
- KPA-04 High-Performance Typography.
- KPA-05 Persistent Compositor.
- KPA-06 Own CPU Acceleration.
- KPA-07 Vulkan & Memory Transfers.
- KPA-08 Adaptive Vector Rasterization.
- KPA-09 Compiler & Startup Optimization.
- KPA-10 Performance Acceptance.

##### KPA-00 — Core Performance Baseline (completed)

Release-build measurements on Linux (RADV) and physical
Android (Adreno 619), reusing FrameStats/DiagnosticsInfo and
`pipeline_bench`. Headline findings: unchanged frames reuse
at ~0.05 ms (layout hashing still walks the tree, ~0.011 ms
for 40 rows); localized updates are genuinely proportional
(partial damage, 8–27 of ~44 commands executed, totals
0.07–0.26 ms; transforms cost ~0.66 ms by repainting their
region); CPU rasterization dominates complex scenes
(blur regions 100 @ 190 ms, mask layers 1000 @ 193 ms,
backdrop 100 @ 105 ms on CPU vs GPU warm totals an order of
magnitude lower for the same classes); GPU timestamp queries
report real execution (e.g. LayersEffects mirror frame
~1.7–2.0 ms execution vs ~3.5 ms readback CPU time); warm
typography is cache-fast (paragraph layout ~0.002 ms warm vs
0.53 ms cold; glyph fetch ~0.001 ms warm) while system-font
discovery parses 16 faces in ~16 ms at startup; Android
Gallery cold start ~1.27 s to first frame with ~111 MiB PSS
(~51 MiB GPU-tracked swapchain/targets at 1080x2310, ~24 MiB
native heap including parsed fonts and caches), dropping to
~64 MiB PSS while suspended (GPU released, fonts/caches
retained). Largest confirmed unnecessary work: the per-frame
owned-command clone for retained accounting (no execution
consumer; ~435 KiB cloned per PerformanceLab frame) and
repeated typography work on cold paths (measure + backend
shaping). Cold/warm and driver-overhead caveats are recorded
in the M06.8 baseline notes in `docs/audit/findings.md`
(LAY-17/LAY-18/TYP-17 updates). Recommended order by
demonstrated cost: KPA-06 (CPU blur/effects acceleration)
first, then KPA-04 (cold typography), KPA-01 (retained-clone
and cache-memory bounds), KPA-09 (startup/discovery cost),
KPA-03/KPA-02 (layout hashing at larger tree sizes), with
KPA-05/KPA-08 deferred until measurements demand them.
No speculative optimizations were implemented in KPA-00.

##### KPA-06A — Own CPU Rasterization Acceleration (completed)

First KPA implementation block, scoped to the two largest
measured costs. (1) Retained owned-command cloning removed:
retention now keeps only (count, estimated bytes) accounting
scalars — the owned clone had no execution consumer (reuse
keeps backend pixels; partial executes from the fresh list),
so every executed frame stopped duplicating text/path
payloads (~435 KiB/frame on the PerformanceLab scene).
Reuse/damage/interaction semantics and eviction accounting
are unchanged; segment replay remains deferred. (2) CPU
rasterization: Gaussian blur keeps its exact separable
semantics and rounding, with the full-surface clone removed,
clamp-free interior fast paths, reusable backend scratch,
edge-replicated padded SIMD passes (AVX2 on x86_64,
runtime-detected, separate mul+add with no FMA so results
are bit-identical to the scalar reference), an O(n)
sliding-window dilate for drop shadows, slice-based layer
composition and mask application, and an exact two-stop
gradient-mask fast path (scalar + AVX2). Release medians vs
KPA-00 baselines (checksums unchanged): blur-regions-100
190.8 -> ~69-76 ms, shadow-layers-100 73.0 -> 45.9,
mask-layers-1000 193.1 -> 98.9, backdrop-100 104.8 -> 59.1,
combined-layers-100 162.6 -> 86.9. The aspirational 40 ms
blur target was not reached (the no-filter layer floor is
~24 ms of the scene); correctness was not traded for speed.
NEON kernels are deferred: ARM64 runs the portable scalar
paths (correct, unaccelerated) because a CPU-backend device
validation path is unavailable while the GPU override is
forced. Parallel rasterization was evaluated and deferred
(scheduling/synchronization risk without a demonstrated
need at current surface sizes).

##### KPA-04A — Own Typography Engine Optimization (completed)

Duplicate typography work eliminated without changing
correctness or warm-path speed: shaped layouts are shared
through the layout cache as `Arc<LayoutResult>` keyed by
text hash + exact-text verification (no per-hit String
allocation, no deep clone on hits or misses; overflow evicts
the oldest 256 entries instead of clearing all 2048);
backend glyph drawing borrows cached rasterizations
(`glyph_ref_at`/`Cow`, owned only for GPU atlas uploads or
oversized glyphs) instead of cloning coverage per glyph per
frame; GSUB `liga` sets parse once per font via a shared
`OnceLock` in the parsed-font cache (was per layout call);
ligature application scans same-font runs with one reused
id buffer and allocates no output when nothing matches;
the shaping loop reuses the resolved parser per character
(single scan) and line composition binary-searches the
grapheme-boundary list instead of a per-layout `HashSet`.
Release measurements (equivalent workloads): cold paragraph
540 chars 0.53 ms -> 0.137 ms (target 0.25 ms met),
random-vocabulary cold pairs 0.56 -> 0.168 ms, warm layout
unchanged ~0.0014 ms, bench checksums identical throughout.
Kerning measured at only ~6–7% of cold layout, so the GPOS
walk was left as-is; glyph rasterization (~0.033 ms cold
median) showed no SIMD justification at current sizes.
Incremental text shaping, cluster-aware fallback beyond the
existing chain, full bidi/complex shaping and multiline
editing remain future work.

##### KPA-09A — Startup, Lazy Initialization & Adaptive Resource Management (completed)

Startup critical path measured on Linux (release probe) and
Android (cold `am start -W`, meminfo): process/runtime and
frame creation are ~1 ms, builtin font registration ~0.03 ms
(table-directory validation only — no change warranted),
system-font discovery was ~13–17 ms (directory walk of 662
files ~3 ms + reading ~14 MiB of font bytes ~12 ms; parse
validation itself was negligible, which a lazy-parse ablation
proved), Vulkan context/device creation ~125 ms on RADV
(measured once per process; retained because explicit-GPU
creation must fail loudly at startup), and Android cold
launch ~1250 ms median end-to-end (process + runtime +
first frame, dominated by platform/driver work). Changes:
system-font discovery now registers paths only
(`Font::from_path`, bytes load via `OnceLock` on first use)
— discovery measures ~2.1 ms, with a documented one-time
~13 ms parse spike on the first missing-glyph layout
(cap stays 16 because that spike scales with chain length;
symbol fonts at sorted positions ~131/188 on Android remain
out of reach). CPU blur/shadow scratch buffers (KPA-06A)
gain a lifecycle trim: capacity above 16 MiB retained is
shrunk toward last-used length at pause
(`release_gpu_caches`) and at cache-invalidation points
only — never per frame, so no oscillation; a 1080p-class
blur scratch (~100 MiB of planes for sigma-10-class radii)
is the motivating retention. Android cold PSS measured
~107 MiB after (vs ~111 MiB before, within variance; font
bytes no longer resident at startup), suspended ~61 MiB.
Builtin registration, Vulkan pipeline laziness (already
lazy except the two always-required pipelines), and AVX2
detection (std-cached) were audited and left unchanged with
measurements recorded. First-frame correctness verified on
device (lazy fallback resolves combining marks identically).

##### KPA-07A — Own Vulkan Performance Architecture (completed)

Measured first, then the one demonstrated transfer/copy
waste removed: GPU partial frames no longer clone the kept
command subset. `Frame` now computes kept indices
(`filter_command_indices`) and the GPU backend prepare/record
phases skip non-kept commands in place; the clone-based
`filter_commands_for_damage` is gone. Probe on a synthetic
10k-command list: filtering drops from 0.72-0.77 ms to
~0.49 ms per partial frame (device-bounds computation now
dominates the remainder; caching `Path::bounds` was evaluated
and deferred — invalidation across path mutation sites makes
it riskier than the ~0.3 ms it could save at this scale).
All-slot fence waits before prepare (REN-04 serialization),
mirror readback (~3.5 ms/full frame at 1080p class sizes,
only paid by mirror consumers; native presentation never
reads back), and the two eager pipelines in backend
creation (~125 ms context creation on RADV, dominated by
driver instance/device setup) were measured and left
unchanged: per-slot upload buffers and lazy readback both
touch synchronization/API contracts whose risk exceeds the
measured benefit at current scene scales (per-slot uploads
remain the documented future optimization; lazy readback
would require `Frame::pixels` to take `&mut self`). GPU
memory residency was audited unchanged from M06.4 budgets:
atlas pages drain at frame+3 (KPA-00 fix), pool/texture/mask
caches are byte-capped, and the Android Gallery cold PSS
remains ~107 MiB (swapchain + persistent target at physical
resolution). Validation: GPU suite 19/19 including a
Khronos-validation-layer run (0 validation errors), retained/
transforms/composition suites green, Clippy and Rust 1.88
checks clean, aarch64 target clean. No allocator rewrite,
no new backend selection, native presentation untouched.

##### KPA-07B — Own Vulkan Command Execution & Texture Residency (completed)

Two measured overheads removed. (1) Partial membership: the
six prepare/record phases answered `partial_keeps` with a
binary search per command; all phases traverse indices in
ascending order, so membership is now an ordered cursor over
the kept indices (reset when a new traversal starts).
Isolated membership over 6 phases x 30003 commands with a
sparse kept set: 1.60 ms -> 0.11 ms. Phases still walk the
full command slice to skip non-kept entries (direct
kept-index iteration interacts with recursive layer
recording; the cursor is the smallest compatible change).
(2) Uploads: texture, glyph and mask staging buffers were
created and destroyed per upload (per texture:
create+allocate+submit+fence-wait), and each new texture
cost its own transfer submit. There is now one reusable
staging buffer per backend, grown to the largest batch and
refilled only after the previous submit's fence wait (the
existing synchronous prepare contract, REN-04 intact), and
`prepare_textures` batches all misses of a frame into a
single staging submit, admitting the batch against the
texture-cache caps as a unit (`retire_for_batch`; caps and
frame+3 deferred destruction unchanged). Probe (RADV 610M,
first-render frames, median): 50 new 64x64 textures
10.1 ms / 52 submissions -> 4.0 ms / 3; 10 textures
3.3 ms / 12 -> 2.3 ms / 3; 1 texture unchanged. Retained
staging after warmup equals the largest batch seen (CPU
scratch + one GPU buffer), bounded and reported here
instead of hidden. Validation: GPU suite 19/19 including a
Khronos validation-layer run (0 errors), lib 293 (325 with
vulkan) green, Clippy/Rust 1.88/aarch64 clean; physical
Adreno 619 session over the existing `com.example.androidapp`
package (native present, errors=0, navigation screenshots)
exercised the reused glyph staging and present path with
the new backend. Deferred: direct kept-index iteration,
per-slot staging (the fencing contract was not weakened to
buy it), persistent mapping (host-visible coherent memory
is kept on both desktop RADV and mobile Adreno, per
measured transfer behavior). KPA-03B hasher follow-up:
reviewed for correctness and one real defect fixed — the
byte-slice hashing zero-padded the final chunk, so texts
differing only by trailing NULs collided into one layout
identity; a length sentinel now separates them (regression
test in `core/view.rs`). Coverage, child order and
determinism of the layout hasher otherwise stand.

##### KPA-05/KPA-08 — Final Graphics Optimization Decision Gate (completed, no implementation)

Measured decision gate over persistent composition, adaptive
planning and spatial vector rasterization; no candidate met
the IMPLEMENT bar, so M06.8 closes these lines and proceeds
to KPA-09B. Stage-split probes (Gallery-like scene, release,
CPU and RADV offscreen): unchanged frames reuse wholesale
(composition skipped, ~0.03 ms total); localized paint
updates plan partial on CPU (14/40 commands executed) with
composition at 0.009 ms against 0.071 ms raster; geometry
changes that shift siblings correctly escalate to full via
damage, not planner error; scroll escalates by contract
(`scroll-offset` fallback, virtualized window raster
0.26 ms); backdrop/custom scenes stay full by gate. Across
every workload DisplayList generation is 1-2 orders of
magnitude below raster (layers CPU: compose 0.04 ms vs
raster 5.3-14.1 ms), so persistent segments/DisplayList
reuse would optimize a non-dominant stage: KPA-05 is
ALREADY SOLVED by paint-key reuse + partial skipping, and
a cost-model planner is REJECTED (no incorrect decision
demonstrated; the remaining full-plan cases are correctness
gates, not heuristics). Vector: the CPU scanline already
buckets edges by pixel row and never visits empty rows; the
GPU coverage shader is brute-force per sample but Auto
routing caps estimated work (8M samples) and falls back to
the CPU scanline counted, with mask-cache hits serving
Gallery-class icons warm. GPU y-binning/strips are DEFERRED
(benefit only for large GPU-routed paths that Auto already
avoids; revisit if a profile shows them dominating), tile
binning/prefix-winding/sparse coverage are REJECTED at this
scale (rewrite complexity and bin memory against dense-mask
downstream needs). KPA-07B follow-ups closed: a texture
batch exceeding the residency caps retires every resident
and is admitted whole (documented on `retire_for_batch`);
ordered-cursor assumptions hold at all six call sites
(ascending traversals; reset on reversal); staging is only
refilled after its submit's fence wait at every call site;
frame+3 deferred destruction still rides the REN-04 slot
fence waits; retained staging capacity is now included in
the GPU memory breakdown (`d0faa18`). Validation: GPU
suite 19/19 with validation layers (0 errors) after the
reporting fix; no production feature code changed by the
gate itself.

##### KPA-09B — Compiler, Binary & Release Optimization (completed)

Compiler configuration measured and adopted where justified.
Baseline had no release profile anywhere (Cargo defaults:
opt-level 3, debuginfo stripped, symbols kept, no LTO,
16 codegen units, unwind). Interleaved release runs of
`pipeline_bench` (CPU vector scenes, GPU paths, glyphs,
incremental layout; checksums identical in every
configuration) showed no runtime difference beyond noise
for thin LTO, fat LTO or `codegen-units = 1`, so selection
rested on size and compile cost: thin LTO -6% bench binary
at ~equal build time (23 s vs 25 s forced rebuild), fat LTO
-13% at +20-30% build time, codegen-units=1 -7% at +60%
build time. Adopted: `lto = "thin"` in the workspace root
profile and in the Android host profile, plus symbol
stripping of the *packaged* Android library copy in
`build.sh` (host `.so` 4,816,912 -> 3,816,384 B, -21%;
dynamic exports intact, unstripped cargo output retained
for crash symbolication). PGO was exercised end-to-end
(system `llvm-profdata` 23.1.7 merges rustc 23.1.5
profiles): instrumented build + training run + merge +
profile-use built fine and changed size +0.5% with runtime
inside the noise band, so PGO is deferred — no universal
profile is published, and the procedure is recorded in the
distribution contract. Opt-level stays 3 (size-oriented
levels were not competitive for these CPU raster kernels),
panic strategy stays unwind, and no `target-cpu=native`
anywhere: AVX2/NEON runtime dispatch with exact scalar
fallback is untouched. Validation: lib 293 + vulkan 325
release tests green under the adopted profile (SIMD
parity included), Clippy clean in both feature sets,
Rust 1.88 check clean, Android host build + on-device
Gallery session (Adreno 619, native present, errors=0)
over the stripped packaged library.

##### KPA-10 — Final Performance Acceptance & Competitive Benchmarking (completed)

M06.8 accepted at HEAD `4e7db0b` plus this record. Consolidated
regression (one pass, final configuration): workspace tests
876 passed / 1 ignored (default) and 925 / 1 (Vulkan), release
lib 293 (325 with Vulkan), Clippy clean in both feature sets,
Rust 1.88 check and lib tests clean, GPU suite 19/19 under
Khronos validation layers with 0 errors. No blocking defect
was found; the only code change in this phase is documentation.
Final performance baseline (`pipeline_bench`, release, this
machine): Gallery-class scene cold 8.5 ms at 1280x720 with
unchanged frames reusing at 0.04 ms median; incremental layout
0.008 ms cached vs 0.022 ms uncached; CPU vector stress
circles-1000 7.4 ms and beziers-1000 49.6 ms (raster-dominated,
composition <=0.12 ms); GPU paths warm circles-1000 8.0 ms and
beziers-1000 6.8 ms in offscreen mirror mode (readback
included, not native-present numbers); glyphs cold 8.3 ms,
warm 0.02 ms. Memory: Linux process RSS stable under sustained
alternating 10k-row frames (35.8 MB high-water, flat after
variant fill; no leak growth observed), GPU-owned bytes
reported separately from driver RSS (11.4 MB owned after the
50-image workload, texture logical bytes 819200); Android
PSS 83 MB cold / 42 MB warm (page-sharing variance), idle CPU
~0.4% over 5 s. Texture residency contract verified: an
oversized batch retires all residents and admits whole
(soft budgets, not process limits); retained staging now
reported. Native validation on Adreno 619 (the authorized physical device,
package `com.example.androidapp`, pre-existing GPU override
untouched): cold launch Displayed in 1.09 s, native Vulkan
present with errors=0, navigation, VirtualList scrolling,
TextField editing with IME commit, and HOME/resume restoring
the screen. Compiler acceptance: thin LTO adopted (bench
2.68 MB), Android `.so` 4.79 MB unstripped / 3.82 MB packaged
stripped with dynamic exports intact, portable baseline with
runtime AVX2/NEON dispatch only. Competitive reference
(MEASURED, this machine): GPUI upstream `zed-industries/gpui`
@ `65585aa` built `hello_world` (370 s build; 158.5 MB with
debuginfo, 20.5 MB stripped) and reached its event loop
(RSS 62.6 MB, high-water 99.8 MB, 0 idle CPU ticks over 8 s);
GPUI Fast @ `c606fa6` revision-verified, not built. Beyond
minimal-window startup/RSS orders of magnitude the workloads
are NOT COMPARABLE (different platform stacks, mirror vs
native presentation, no equivalent virtualized-list/text/image
fixtures were run on GPUI), so no superiority claim is made;
the comparison remains pending for those workloads. Deferred
as recorded: KPA-02 (no demonstrated runtime bottleneck),
KPA-05 persistent composition (already solved by reuse +
partial), KPA-08 spatial vector binning (Auto routing +
CPU buckets suffice at current scales), PGO (no measurable
gain). Recommendation: close M06.8 and transition to M07;
M07 is not started by this entry.

##### M06.9A — Native Safety & FFI Hardening (completed)

Security increment reconciling H-01..H-13 against SEC-03/04/05/
06/08/09 and PLA-02/03 in `docs/audit/findings.md`, then fixing
the M06.9A block (H-01, H-02, H-07, H-09, H-10, H-13) in
`722eef2`. `NativeSurface` is now opaque: safe code cannot
fabricate one (compile-fail doctest), and the documented
`unsafe` constructors carry validity/lifetime/thread
contracts; both host sites updated. Every JNI entry is
panic-contained with safe defaults (a contained panic poisons
the host lock, suspending state access instead of trusting
inconsistent state), pending exceptions are checked and
cleared at the fallible boundaries, and the JavaVM/JNIEnv ABI
was verified field-by-field against the installed NDK `jni.h`
(one hygiene fix: GetEnv's version argument is now `jint`).
Linux/X11 lifetime: the runtime is shadowed so GPU teardown
drops before `XCloseDisplay`, graceful exits detach
explicitly, `XInitThreads` runs before opening the display,
and protocol errors log instead of exiting. `GpuBuffer::Drop`
unmaps mapped memory; macOS alloc/init pairs release on init
failure (cross-checked for aarch64-apple-darwin, no physical
macOS claim). Validation: lib 293 + Vulkan 325 tests and
doctests green, host/Android clippy clean, and a physical
Adreno 619 session over the rebuilt package (native present,
IME text commit through the hardened bridge, no panics).
H-03/H-04 (typography parser bounds), H-05/H-06/H-08/H-11/H-12
(distribution/supply chain) are reconciled with prepared
scopes in findings and belong to M06.9B/M06.9C; the CLI cache
fix requires owner coordination (secondary repository) and
was not modified here.

##### M06.9B — Own Typography Parser Security Hardening (completed)

H-03/H-04 fixed in `c5c383c` with bounded malformed-font
fixtures (no uncontrolled exhaustion inputs). Lazy font reads
now validate checked range arithmetic against the opened
file's metadata before allocating, cap a single range at
64 MiB (directory/cmap consumers are far below it; oversized
requests degrade to the existing full-parse fallback), and
reserve fallibly so OOM is `None`, not an abort — file
truncation or modification after registration is handled by
the opened handle's metadata. GSUB coverage format 2 now
requires ascending, non-overlapping ranges whose coverage
indexes match the running glyph count, with aggregate
expansion capped at the u16 glyph space; rejected tables
degrade to an empty ligature set through the existing
contract, and valid coverage semantics (including the
coverage-index mapping GSUB consumers rely on) are unchanged
(the explicit glyph-list representation was kept: with
overlap rejected, expansion is bounded by construction).
Adjacent review of the shared parser helpers (`Reader` in
parser/kerning, directory validation, cmap extraction)
found the remaining allocations proportional to bytes
actually present in the table. Validation: 13 new focused
tests (lazy range bounds/overflow/truncation, directory and
cmap record rejection, GSUB range/index/truncation cases,
valid expansion), full lib suites green (306 default / 338
Vulkan, ligature behavior unchanged on bundled fonts),
Clippy clean, Rust 1.88 tests clean, and no measurable
change to cold glyph shaping (bench cold glyphs within
noise). M06.9A follow-ups for M06.9D are recorded in the
task: Linux graceful-shutdown detach execution, JNI
exception-contract review, macOS physical-validation
limitation, SEC-07 and PLA-02 stay tracked. M06.9C
(distribution/supply chain) is next and not started here.

##### M06.9C — Distribution & Supply Chain Security (completed except H-05 authorization)

Framework-owned findings fixed: signing credentials are
created at 0700/0600 from creation (`umask 077` around
keytool and password generation) and pre-existing default
dev paths are tightened at signing time with fatal-on-failure
handling, never touching explicitly configured locations or
regenerating identities (existing machine keystore chmodded
in place and re-verified by signed builds). Framework
Android manifests (host + probe) set
`android:allowBackup="false"` explicitly (verified in the
packaged APK; launcher `exported=true` and `singleTask`
unchanged, targetSdk stays 33). CI actions are pinned to
immutable commits (checkout v4.4.0 `11d5960a`, rust-toolchain
stable/1.88 branch tips) with workflow-level
`permissions: contents: read`. The physical test-device
serial was removed from all tracked documentation (generic
authorized-device wording; published history not rewritten).
H-05 (CLI framework cache integrity) is CONFIRMED still open:
cache reuse checks only `rev-parse HEAD`, so modified tracked
or untracked executable inputs (e.g. a tampered cached
`build.sh`) would execute. The exact CLI implementation plan
(clean `git status --porcelain`, hook/symlink checks,
actionable recovery error, trusted `KAIRUX_ROOT` unchanged)
is recorded in findings and awaits explicit owner
authorization for the secondary repository; the CLI template
manifest `allowBackup` change rides the same authorization.
M06.9D follow-up recorded: the 64 MiB lazy-range cap does not
bound the full-load path (`Data::get()` reads the whole file,
sized by the OS file — no declared-length trust — and cmap
extraction falls back to full parse); whether an explicit
full-font budget at registration is warranted is a 9D
determination, with SEC-07/PLA-02 still tracked.

##### M06.9D — Final Security Acceptance & Resource Boundaries (completed)

Final acceptance of M06.9 at `642d03c` plus this record. The
one remaining framework-owned resource defect (the 64 MiB
partial-read cap could be bypassed by unrestricted full-file
loading through `Data::get()` and the cmap full-parse
fallback) is fixed with a uniform 32 MiB per-font budget
(`MAX_FONT_BYTES`, the same ceiling discovery already
applied): lazy full loads precheck opened-file metadata and
read through a `take(MAX+1)` bound so growth during the read
cannot exceed it, partial reads share the cap, and manager
registration rejects oversized faces; aggregate residency is
per-font caps plus the existing glyph/layout cache budgets,
with `unregister` reclaiming bytes and parsed entries (no
in-use eviction was added). Regression fixtures cover
oversized sparse files, post-registration growth, and
registration rejection (TYP-18 in findings). NativeSurface
(final review of the M06.9A API) and the JNI panic/exception
contract were re-verified on device (IME commit through the
hardened bridge, no panics). Linux graceful shutdown is now
exercised for real: `WM_DELETE_WINDOW` to the Gallery window
under validation layers exited 0 with an empty log (detach
and surface destruction complete before display close).
Integrated acceptance: workspace 908 tests default / 957
Vulkan (0 failures), lib release 309 (incl. malformed-font
and budget fixtures), Clippy clean both feature sets,
Rust 1.88 tests clean, GPU validation-layer run 0 errors,
Android native session on the final build errors=0.
Final classification: H-01..H-04, H-06..H-13 fixed or
verified (H-13 cross-checked only), SEC-07 partially fixed,
PLA-02 deferred with justification, H-05 open pending owner
authorization for kairux-cli. Framework-level M06.9 acceptance
is granted; complete framework+CLI distribution acceptance
awaits the authorized CLI corrections. M07 not started.

##### M06.9E — Android Manifest Consolidation & Security (completed)

Owner-authorized cross-repository increment closing H-05 and
consolidating the Android manifest contract (framework
`24b8685` + docs here; kairux-cli `811a190`). All manifests
(framework host/probe and the CLI template) now share secure
defaults: backup and device transfer fully disabled
(`allowBackup=false` + `dataExtractionRules` excluding
`root`), `debuggable=false` (debug builds stay debuggable
via build.sh `--debug-mode`), `usesCleartextTraffic=false`,
no permissions, launcher-only exported `singleTask`
activity, identical `data_extraction_rules.xml` shipped by
both repos (build.sh compiles standalone crate `res/` for
host/probe; projects use their own `android/res/`). The CLI
managed framework cache now verifies working-tree integrity
(clean git status, no custom hooks/fsmonitor, real `.git`,
regular-file `build.sh`) on every reuse and after clone,
failing closed with an actionable error; explicit
`KAIRUX_ROOT` remains the trusted local mode, and the
residual same-user verification-to-execution race is
documented rather than claimed away. SDK decision: targetSdk
stays 33 (compileSdk 35 default unchanged) — the 35 upgrade
is deferred with exact blockers in the distribution
contract (Android 15 edge-to-edge content-rect semantics and
16 KB page execution need physical-device validation that
the authorized Android 13 device cannot provide; the
`KAIRUX_ANDROID_TARGET_SDK` override already exists for
developers who can validate). Validation: packaged host and
probe APK manifests dumped with aapt2 (all defaults present,
singleTask intact), CLI suite 27/27 including cache-tamper
fixtures built on throwaway Git repos and generated-manifest
assertions, physical Adreno 619 session over the rebuilt
package (native present, errors=0), IME re-verified through
the hardened JNI bridge in M06.9D's build lineage (unchanged
host code paths here). M06.9 is now fully closed at
framework level and, with the CLI commit, at distribution
level except the documented H-05 same-user race residual.
M07 not started.

##### KPA-04B — Own Font Resolution & Coverage Optimization (completed)

Fallback resolution is now truly lazy (KPA-09A left one
measured wart: the first layout of any kind pre-parsed the
whole fallback chain, ~13-15 ms even for pure-ASCII text).
Shaping resolves per character through a `FontLookup`:
primary first (errors propagate as before), then a
manager resolution cache (keyed by char + primary +
fallbacks hash, invalidated by font generation), then
ordered probing gated by a compact cmap coverage index —
ranges extracted by selective reads of only the sfnt
directory and cmap table (`Font::read_range`), cached per
font, binary-searched per probe; faces parse only when a
character actually needs them. Grapheme clusters prefer a
single covering font for the whole cluster when one exists
(per-character fallback otherwise, byte geometry unchanged).
Discovery registers up to 256 path-only faces (Android's
full 188-face set included) instead of 16, with deterministic
sorted ordering preserved — no global symbol prioritization.
Measured (release, Linux probe): first ASCII layout
14.7 ms -> 0.12 ms, first missing-glyph layout 2.8 ms
one-time (coverage extraction + one parse), repeat
missing-glyph ~0.02 ms, warm layout unchanged ~0.0014 ms,
cold paragraph ~0.14-0.19 ms. On device, U+2713 now resolves
through NotoSansSymbols (was tofu at cap 16) while combining
marks resolve exactly as before. Regression pins: lazy
parsing count, coverage-vs-glyph_id agreement, resolution
invalidation on generation change.

##### KPA-06B — Own ARM64 NEON Acceleration (completed)

Padded alpha blur and planar Gaussian blur gain NEON kernels
on aarch64 (runtime-detected, scalar fallback preserved),
mirroring the AVX2 structure at 128-bit width with separate
mul+add (no FMA), IEEE-exact vector division where used, and
the same +0.5/truncate rounding and alpha clamping as the
scalar reference. Physical validation was established before
implementation: release test binaries for aarch64-linux-android
execute on the authorized device via ADB push to
/data/local/tmp (no APK install, no settings or property
changes; temporary artifacts removed afterwards). On-device
results (Snapdragon 695, Kryo 670): byte-exact parity vs the
scalar reference across the equivalence suite shapes/sigmas;
blur_alpha 200x160 sigma=8 dispatched 0.60 ms vs scalar
2.38 ms (4.0x), sigma=1.2 0.135 vs 0.462 ms (3.4x); Gaussian
180x150 sigma=10 3.54 vs 4.59 ms (1.3x), sigma=4 1.26x,
sigma=3 1.11x, sigma=2 tie, sigma=1 slower (0.86x) — hence a
measured dispatch threshold: NEON Gaussian only for kernel
radius >= 9 (sigma >= 3), scalar AoS below. Sustained-run
drift over 200 iterations was ~0% (no throttling observed in
this burst). Mask-gradient NEON was evaluated and deferred:
the scalar hoisted fast path already handles the common
two-stop case on ARM, and blur kernels carry the measured
win. AVX2 ratios do not transfer to NEON (128-bit lanes,
mobile bandwidth); all figures above are physical-device
medians with the scalar reference on the same hardware.

##### KPA-01B — Memory & Scalability Architecture (completed)

Measurement-first increment (two implemented improvements,
both demonstrated cliffs, no broad restructures):

1. **Glyph cache indexed LRU.** Storage moved from
   `HashMap<GlyphKey, CacheEntry>` (eviction via full O(n)
   min-scan per victim) to a slab (`Vec<Option<CacheEntry>>`
   + index map + free list + doubly-linked LRU list): victim
   selection is O(1) tail-pop with identical LRU victims to
   the tick scan. Churn probe (256 KiB cap, ~512 entries):
   median insert-at-full 0.0024 -> 0.0014 ms; the scan cost
   grows linearly with entry count in the old design, the
   slab's does not. Borrowed access (`get_ref`/`peek`,
   KPA-04A) and public owned semantics preserved.
2. **Engine layout cache byte+count bounds.** The former
   1024-entry clear-all thrashed above the cap: a 10,000-row
   tree re-measured everything every frame (52.6 ms layout).
   Now: <=16384 entries and <=64 MiB estimated skeleton
   bytes, oldest-batch eviction. Same probe: 10k-row text
   change 52.6 -> 5.3 ms; 1k rows ~0.3 ms; deep-100 ~0.02 ms.

Also closed: the KPA-06B NEON rounding follow-up — the
+0.5/FCVTZU finalize sequence verified byte-exact vs scalar
round-half-away at every .5 boundary on device (dedicated
aarch64 test enumerating below/at/above each boundary).

Measured and deliberately not changed: resolution-cache
clear-all at 8192 (no cliff under diverse-Unicode pressure —
coverage hits dominate; after-cap layouts matched early
ones); deep-chain (1000) alternating-variant layout remains
~139 ms under the byte bound because per-level skeletons
duplicate descendant structure (O(depth^2) capture memory,
~60 MB at depth 1000 for one variant) — the structural fix
(shared skeleton arcs / hash memoization) is recorded for
KPA-03 with this evidence, as is LAY-17's quadratic hashing
on deep chains (0.57 ms at depth 100 before bounds; hashing
itself is linear along the changed path once entries hit).
Struct sizes measured (View 640 B dominates per-node cost;
no representation change justified by current evidence).

##### KPA-03 — Own Persistent Incremental Layout Architecture (completed)

Structural duplication eliminated in the layout cache:
skeletons are now shared (`Arc<CachedLayout>` children)
and capture reuses already-inserted child skeletons by key
instead of re-cloning whole subtrees per entry — unique
retained skeleton memory is linear in tree size, and parent
capture is O(own node) amortized. Subtree layout hashes are
memoized bottom-up (`View::subtree_layout_hashes`, one O(n)
pass per top-level measure with the identical own-field
coverage as the streaming `layout_hash`, whose values are
unchanged) instead of re-hashing every subtree at every
ancestor. Retention bounds from KPA-01B are retained
(<=16384 entries, <=64 MiB estimated; accounting now counts
uniquely-owned bytes — shared descendants are not counted
per parent). Measured on the KPA-01B workloads (release):
flat 10000 localized layout 52.6 ms (pre-KPA-01B) -> 5.3 ms
(post-bounds) -> ~5.8-6.3 ms with sharing+hash memoization
(restore clones and the hash pass now dominate; unchanged
10000-node walk ~4-6 ms lies in skeleton restore, tracked
as future work below); deep-1000 alternating variants
139 ms -> **0.51 ms**; deep-1000 unchanged ~0.42 ms.
Remaining structural costs recorded for follow-ups: skeleton
restore still materializes a fresh Layout tree per hit
(text-position clones included), and deep-chain capture
still walks subtrees on misses — Arc-shared positions and
measure-time skeleton return are the natural KPA-03b steps
if profiles demand them. KPA-02 (reactive runtime) evidence
from KPA-01B stands: damage-proportional repaint already,
hashing walk is the flat-tree floor.

##### KPA-03B — Own Zero-Copy Layout Restoration & Persistent Geometry (completed)

Zero-copy restoration within the KPA-03 architecture:
`text_positions` became shared immutable storage
(`Arc<[(usize, f32)]>` in both `Layout` and `CachedLayout`,
with a shared empty singleton for non-text nodes), so
capture and restore clone a pointer instead of allocating
and copying the position list of every text field.
Restoration walks the live `View` children in place — the
per-node `Vec<&View>` collection is gone (80 KiB of child
references at a 10000-row root, one small allocation per
wrapper on deep chains). Hash preparation is lazy: the
pointer-keyed subtree map is cleared at the top-level
measure (allocation retained) and rebuilt bottom-up only on
the first cache miss of the pass, reusing its capacity via
`fill_subtree_layout_hashes`; a root-hit frame never builds
it. Child traversal for hashing is allocation-free
(`ChildViews` iterator), and layout-identity hashing uses a
small rotate-xor-multiply hasher instead of SipHash —
identical field coverage, process-local values. SafeArea
sharing is closed: every measured node records the key of
the insets it was measured with, and capture looks each
child up by that real identity (hash, constraints,
generation, density, insets) instead of the parent's.
Memory accounting now covers reachable allocations, not
just direct entries: a skeleton whose direct entry was
evicted but which a retained parent still references moves
to a `detached` registry and stays counted exactly once
until its last retained reference is released (bounds
unchanged: <=16384 direct entries, <=64 MiB estimated
including detached bytes). Measured (release, interleaved
against the KPA-03 baseline on the same machine): flat
10000 unchanged layout ~6.3 ms -> ~4 ms, localized change
~6 ms -> ~4 ms; 1000 text fields unchanged/change within
noise-to-better (~0.3-0.6 ms); deep-1000 alternating
preserved at ~0.5 ms. The aspirational <2 ms / <1.5 ms
flat targets are not met: the remaining floor is the
root streaming hash over every node's own fields plus
materializing the `Layout` tree (and arranging it) per hit.
Direct skeleton consumption (measure returning shared
geometry instead of a fresh `Layout`) remains the recorded
next step if profiles demand it; it needs a compositor /
arrange contract change, not another cache layer. KPA-02
evidence stands: layout is not the dominant frame cost in
these workloads (raster and damage-proportional repaint
are), so no reactive-runtime work is justified yet.

#### M06.7 — Rendering Integration & Final Acceptance (completed)

Integration review of the M06.1–M06.6 contracts (CPU/Vulkan
parity, native presentation, transforms/clipping, retained
rendering and damage, GPU ownership, vector coverage,
typography/glyph caching, layers/effects, Android lifecycle)
with no new architecture. Confirmed integration defects
corrected: system font discovery existed but no launch site
ever called it, leaving the cross-font fallback chain empty
in real apps (TYP-21; now wired at desktop and Android launch
sites, verified on device); the Android host crate is
Clippy-clean under `-D warnings` without suppressions
(dead-code and late-init fixes, test module reordered); the
glyph-atlas retirement safety comment now states the actual
fence-wait guarantee (all frame slots waited before prepare)
behind text-set freeing. Documented without code change in
this acceptance phase: Linux event-loop edge spins at
fd>=1024 / overdue periodic grids (RT-25), the
`attach_native` stale-surface suspicion (RT-26), and the
16-face sorted discovery cap that can still miss symbol
fonts. Functional acceptance: Gallery screens rendered
headlessly on CPU and Vulkan (Linux), and one representative
on-device session with the existing validation package
(native Vulkan presentation, reactive updates, navigation,
IME commit, system Back, HOME/HOT-resume, scrolling,
transforms/shadows/clipping and effects on the Gallery,
idle at ~0% CPU, APK update + fingerprint reuse without
duplicate installs; the pre-existing
`debug.kairux.backend=gpu` override was recorded, so Auto
selection is not claimed from this session). Final regression
(one comprehensive pass): default workspace 862 passed /
0 failed, Vulkan-feature workspace 910 passed / 0 failed,
all-targets checks and strict Clippy clean in both profiles,
release build clean in both profiles, Khronos validation
layer run on RADV hardware with zero validation errors
(19/19 GPU tests), and Rust 1.88 checks plus library tests
clean. Deferred capabilities (tiled vector rasterization,
segment replay, full shaping/bidi, variable fonts,
predictive Back, multiline TextField, full APK fingerprint)
remain future work, not acceptance blockers. Distribution
unchanged (`0.0.2`, pinned revision).

#### M06.6 — Practical Rendering Optimization (completed)

Confirmed rendering defects fixed with the existing architecture:
transformed elevation shadows now blur through a silhouette
layer (pure translations keep the analytic path; damage budgets
the fringe — REN-17), retired glyph-atlas pages are drained
every frame instead of growing unboundedly (REN-18),
`set_present_offset` invalidates the persistent target
(REN-19), the Android vsync chain re-arms after transient tick
errors instead of freezing (RT-23), and a resize during
suspension merges Rebuild so resume never presents a stale
root (RT-24). The one demonstrated composition hotspot
(per-node rescan for semantics ordinals, O(S^2)) is now an
incremental counter. Idle behaviour was verified rather than
assumed changed: Linux blocks in `select`, Android posts no
vsync callbacks at idle (0% CPU measured on device), and the
Gallery's full-render paths (Custom paint, retained-clone
accounting) remain documented by-design costs — no speculative
optimization, tiled rasterization or segment replay was added.
Deferred items (multiline TextField, advanced shaping/bidi,
cursor-anchor, predictive Back, full APK fingerprint, vector
tiling, segment replay) remain documented limitations.
Distribution unchanged.

#### M06.5 — Typography Engine & Unicode (completed)

UAX #29 grapheme segmentation (pinned Unicode 15.0.0 tables,
full official conformance fixture) now drives editing cursor
movement/deletion and line-break opportunities. Font fallback
resolves per character through an ordered chain (including
system discovery) ending at `.notdef` with per-glyph font
identity in both rasterizers; GSUB `liga` substitutions and a
per-font kerning cache land in shaping. Line breaking is a
documented UAX #14 subset (hyphen/solidus breaks, closing-
punctuation guard). Oversized glyphs surface as errors or
Auto→CPU transitions instead of blank quads (REN-12), and the
font parser rejects duplicate table tags with a truncation
sweep test. Android IME commit/selection/Back-dismissal
verified on device; cursor-anchor reporting and Linux XIM
spot tracking remain blocked on unavailable public APIs
(documented in `typography-contract.md`). Multiline TextField
remains future work (TYP-07). Distribution unchanged.

#### M06.4 — GPU Resources & Vector Rasterization (completed)

Layer-pool exhaustion now propagates as an error (Auto → CPU
fallback, strict GPU → explicit failure) instead of silently
omitting layers/backdrops/shadows (REN-09). Vector coverage
gains per-frame aggregate SSBO admission (64 MiB edges/output,
counted hybrid demotion — REN-08 budget portion); tiled
coverage was evaluated with cold/warm RADV measurements and
deferred with documented rationale (ADR-R10). CPU backdrop
snapshots are region-only (REN-10 CPU part). ReusePrevious now
also keys structural bindings (semantics, gesture detectors,
callback ids) so visually identical rebuilds cannot retain
stale registrations, and never hides a deferred GPU error.
Submissions, SSBO capacity, alloc failures and snapshot bytes
are reported in FrameStats/Gallery diagnostics. Verified on
RADV + validation layers and physical Android (native Vulkan,
HOT-resume, region hot-reload). Distribution unchanged.

#### M06.3 — Retained Rendering & Damage Tracking (completed)

Whole-frame reuse now skips composition and execution (zero
damage + matching paint key; registrations retained). CPU
partial execution filters draws by conservative device bounds
(structural commands always run; layer interiors never skipped)
and matches fresh full renders pixel-for-pixel in tests. Damage
is computed in device space with accumulated transforms and
uncapped effect margins; empty off-screen damage reuses instead
of silently degrading. Retention is byte/count bounded with
eviction accounting, and diagnostics distinguish requested vs
executed plans with skipped-command and fallback counters
(`presentation-contract.md`, ADR-R1…R7). GPU partial remains
bbox-scissored recording on the persistent target (no skipped
commands claimed); GPU allocator work remains M06.4. Verified
on CPU/Vulkan desktop and physical Android (native Vulkan
presentation, HOT-resume, region hot-reload). Distribution
contract and pinned public revision are unchanged.

#### M06.2 — Subtree Transformations & Geometry (completed)

Layout-transparent render transforms (`Transform` widget + `ui!`)
apply accumulated affine geometry to painting, exact transformed
clipping, and inverse-transform hit testing across nested
transforms and scroll containers, identically on CPU and Vulkan
(`docs/modernization/transformation-contract.md`, ADR-T1…T8).
CustomPaint receives authoritative local bounds (LAY-15
completed); CPU text/images respect rotated clips exactly
(REN-05 fixed); `AnimatedTranslation` and `Scale` transitions use
real transforms. Damage falls back to full redraw for transformed
frames (retained optimization remains M06.3). Verified on CPU,
Vulkan (desktop validation clean) and Android native presentation
(Gallery Layout demo, rotated-button taps, HOT-resume).
Gesture-pan-driven scaling is proven deterministically; proving
it by sequential ADB drags inside the scrollable Gallery page was
not observed (reported, not claimed).

#### M06.1 — Vulkan Presentation & GPU Lifecycle (completed)

Rendering backend and presentation path are now independent,
diagnosable axes (`docs/modernization/presentation-contract.md`,
ADR-P1…P6). The Android HOME → HOT-resume blank surface is fixed
at its confirmed root cause (same-geometry GPU resize destroying
the retained frame while the Frame reused it; correction to the
M05 handoff note recorded in findings). Direct Vulkan
presentation now attaches on Android under `Auto` with an active
GPU backend (verified on POCO/Adreno 619: `mode=native`, 5
swapchain images, repeated HOME/HOT cycles, scroll/navigation/
virtualized screens); CPU-mirror remains the fallback on attach
failure. Validation layers are clean on desktop (RADV); device
validation was not available and is not claimed. Remaining M06
work: M06.2 transforms, M06.3 retained/damage, M06.4 GPU
resources, M06.5 typography, M06.6 performance, M06.7 acceptance.

## M07 — Design System & Controls

Goal: controls that compose the M01 API consistently.
Findings: API-19 (animated modifiers), API-20 (`themed()`), API-23
(token units), API-24 (ColorA acceptance), TYP-07 (multiline field or
explicit no-op), TYP-08 (geometry fix), TYP-09 (sanitisation boundary),
TYP-14 (register present font faces), TYP-18/19 (density helpers, align
semantics), LAY-20 widget half (Scaffold/AppBar inset options).
Exit: control matrix tests (enabled/disabled/focused/selected × themes)
on the new facade; Gallery demos per permanent rule.

### M07.0 — Architecture record (completed, planning only)

Inventory (verified against the tree at `6111297`): the
component foundation is substantially complete — value-builder
widgets over one `View` tree (`Widget`/`CtxWidget`, ADR-001),
`MaterialTheme` with 12-role `ColorScheme`, 6-role `Typography`
and `DesignTokens` (spacing/shape/elevation/opacity/motion/
component metrics) in light and dark defaults, layered
`ComponentStyle` resolution (`variant_style`/`state_style`/
`token_style`/`resolve_control_style`) over `ControlState`,
scoped theme overrides in `BuildContext`
(`with_theme`/`with_derived_theme`), signals/computed with
regional invalidation, explicit focus destinations, pointer/
gesture arena, semantics tree + Android accessibility bridge,
`VirtualList`, `Navigator` stack semantics, overlay
primitives (`OverlayStack`/`OverlayView` with Dialog,
AlertDialog, ContextMenu, PopupMenu, BottomSheet, Snackbar
kinds), responsive `Breakpoints`/`ViewportInfo` +
`LayoutBuilder`, and a 20-screen Gallery. Classification:
COMPLETE — Container, Text, Divider, layout primitives,
Button (templates), Checkbox, RadioGroup, Switch, Slider,
Card, Badge, ListTile, VirtualList, Tooltip,
LinearProgressIndicator, Avatar, Image. FUNCTIONAL BUT
INCOMPLETE — TextField (single-line; validation/error slots
missing), overlays (primitives complete, dedicated
Dialog/Toast/Select packaging missing), Surface (covered by
Container/Card, no named primitive), plain List (composition
over ScrollView). MISSING — Icon/IconButton, SegmentedControl,
ToggleButton, Select, SearchField, multiline input widget,
form validation states, DataTable, TreeView, EmptyState,
circular spinner, Skeleton, Alert/ErrorState. DEFERRED by
prior decision — Grid (LAY-22 non-goal, M03) and bidi/complex-
script shaping + color emoji + non-glyf font formats
(TYP-02/06 scope; parser accepts TrueType `glyf` only).
Design-system contract proposed for M07.1+: one theme source
(`BuildContext` theme; explicit `themed(theme)` overrides
unified — API-20), token units converged to logical pixels
with density-aware resolution (API-23), paint setters accept
`ColorA` (API-24), and platform appearance
(`ThemeMode::{Light, Dark, System}` resolved by hosts; today
only manual light/dark exists). No CSS engine, no global
rebuild on theme/state changes (scoped overrides and signal
regions already provide locality). Component conventions to
freeze in M07.2: explicit `WidgetKey`+`ButtonId` identity for
stateful widgets (with diagnostics instead of Button's
silent non-clickable path, API-21 residual), uncontrolled
state by default via `BuildContext` state claims, controlled
values via existing `bind_*` APIs, const-id-first callbacks
(ADR-004) with closures over declared state, every interactive
widget emitting semantics (label required for icon-only
controls), hover/pressed/disabled/selected exclusively via
`ControlState`, and validation expressed as TextField slots
rather than ad-hoc children. Increments (each with Gallery
demos per the permanent rule and control-matrix tests):
M07.1 theme/token consolidation (API-20/23/24 + ThemeMode);
M07.2 API consolidation (API-19 animated modifiers,
API-21 identity diagnostics, Icon + IconButton + Surface);
M07.3 inputs completion (multiline TextField on the existing
editing geometry — TYP-07/09 — validation slots, Select and
SearchField on existing primitives, SegmentedControl);
M07.4 overlay/data packaging (dedicated Dialog/Toast over
OverlayView kinds, DataTable over VirtualList,
EmptyState/Alert/Skeleton/circular spinner; Grid stays
deferred unless the pilot proves need); M07.5 pilot +
adaptive patterns: evolve the existing sibling `dashboard`
example (MaterialApp/Scaffold, manual theme toggle, custom
sparkline paint — no new application or package identity)
into the professional pilot (sidebar navigation, toolbar
with search/filter, data table, form dialog with validation,
system theme mode, responsive collapse), then run the
enabled/disabled/focused/selected × light/dark matrix on
Linux and physical Android. Dependencies: M07.1 before
M07.2 (themed icons); M07.3 validation slots before M07.5
forms; M07.4 table/dialog packaging before the pilot's
table/dialog screens; M08 animation/navigation vocabulary
stays separate (API-07/30) and must not be reopened here.
Typography blockers recorded for their own increments (not
M07.0): multiline editing widget (geometry exists),
sanitisation boundary (TYP-09), bidi and complex-script
shaping (TYP-02/06), color emoji, OTF/CFF/TTC formats.
Accessibility blockers: AT-SPI Linux bridge and richer
hierarchy/events (A11Y-02/03, M10); TalkBack validation
was device-gated (A11Y-01, closed on 2026-12-23).

### M07.1 — Unified Theme & Design Tokens (completed)

API-20/23/24 resolved and `ThemeMode` introduced (see
ADR-010 in component-contract.md for the precedence
contract): the `BuildContext` is the authoritative theme
source with explicit widget overrides on top; pure widgets
resolve the context theme when variant/control-styled
instead of light defaults, and stateful widgets gained
`themed_with` on top of their context flag — legacy unstyled
rendering is unchanged. `ShapeTokens`/`ComponentTokens`
converged to logical-pixel `f32` with a single
`logical_px` conversion boundary. Style colors are `ColorA`
end to end at the style layer with documented alpha folding
at application; gradients and scheme roles stay opaque.
`ThemeMode::{Light, Dark, System}` lives on `AppConfig`
(`theme = system` in app.rc, `with_theme_mode` builders);
explicit themes always win; `System` resolves from host
appearance (Android `uiMode` through the existing JNI
bridge, verified on the physical device in night mode;
Linux via the documented `KAIRUX_SYSTEM_THEME` env contract
with deterministic light fallback) and never overrides
explicit modes. Gallery Material page gained mode buttons,
token readouts, a scoped derived-accent override and a
control-state matrix (narrow-viewport fit re-verified).
Validation: lib 314 + integration theming/styles suites,
Clippy clean both feature sets, Rust 1.88 tests clean,
Android build + on-device mode switching
(light→dark→system-night) with errors=0.

### M07.2 — Professional Component API & Foundation (completed)

API-19/API-21 resolved and the first new primitives landed
(`1d842bc` + lib re-exports): animated modifier declarations
are macro-generated (`animated_setter!` variants plus a shared
spec/child macro) with identical behavior; a `Button` built
without id/callback now records an interaction diagnostic
surfaced in `DiagnosticsInfo` instead of silently rendering a
dead control (identity construction stays positional for
stateful widgets, optional-but-diagnosed for `Button`).
`Icon` paints original 24-unit-grid vector geometry through
the existing path pipeline (19-glyph catalog: add, remove,
close, check, search, menu, settings, back, forward, expand,
collapse, edit, delete, save, info, warning, visibility, sun,
moon; stroke+fill, theme-tinted with explicit override,
optional semantics label; no rasterized assets, no icon
fonts, no dedicated cache — GPU mask cache and CPU scanline
serve them). `IconButton` reuses `Button` interaction/state/
focus wholesale, requires stable id + accessible label at
construction, attaches Button-role semantics itself, and
forwards tooltips through the existing anchor mechanism.
`Surface` is a semantic tonal plane over `Container`
(theme tone roles, explicit color/radius/elevation/outline/
padding, nested surfaces compose; `Card` remains the titled
card structure and `Container` the bespoke stack). ColorA
semantics verified: background/outline alpha folds into
group opacity at the style layer (core `View` fills are
opaque — no per-fill alpha exists in the View model, so
translucent surfaces fade the whole layer; documented, not
promised otherwise), pressed-overlay alpha folds into
effective coverage exactly. Theme/density: all new widgets
resolve through ADR-010 precedence with logical-pixel sizes
converted once. Gallery Material page demonstrates the
catalog (all 19 glyphs render on device), IconButton state
matrix (normal/disabled/selected) and Surface tones
(including nesting) at narrow width; physical Adreno session
errors=0. Validation: lib 319 (icon/diagnostic/surface/theme
tests), workspace suites green, Clippy clean both feature
sets, Rust 1.88 clean.

### M07.3 — Professional Forms & Advanced Inputs (completed)

Multiline TextField on the existing editing geometry
(TYP-07/TYP-09): explicit breaks, wrapping at the measured
field width (one shared layout for measure and paint),
per-visual-line cursor/selection/hit-testing, logical-line
Up/Down and Home/End, internal vertical viewport with
min/max lines, and one sanitization boundary for every
insertion path (keyboard, IME commit/composing, semantics
set-value, initial/programmatic text) with selection
remapped by character index. Android IME configures
`TYPE_TEXT_FLAG_MULTI_LINE` from the editor snapshot so
Enter inserts breaks in multiline fields and keeps the
done action in single-line ones (verified on device).
TextField gained professional slots (label text/widget,
supporting text, controlled error, required marker,
leading/trailing catalog icons) and a minimal composable
validation contract (pure-function validators, required/
min/max-length helpers, Immediate/OnBlur/OnSubmit timing
with touched/submit state in `TextFieldState`, errors
recomputed per build so fixes clear themselves).
`SearchField` composes TextField with search/clear icons
(filtering stays application-owned). `Select` composes a
field button with the existing overlay host (PopupMenu
placement, modal barrier, Back/Escape dismissal, keyboard
open/move/confirm, internal scroll past six options,
reserved panel height inside the host node). `SegmentedControl`
is a single-selection group over Button semantics with
group Tab stop and arrow-key selection. No ToggleButton
widget: Button selected state already expresses it.
Theme follows ADR-010 (above/below-field texts resolve
from the context page theme even under a widget override).
A semantics-identity fix keeps variant buttons activatable
through their outer semantics node. Gallery Forms screen
demonstrates every control plus an integrated submit form;
physical-device session covered multiline IME typing,
search clearing, select pick, segmented tap and submit
validation. Known limits: panel flip above the field is
not computed for internal hosts near the screen bottom,
outside-node taps do not dismiss Select (barrier covers
the select rect), segmented arrow selection does not move
focus, and no CursorAnchorInfo (TYP-10 unchanged).

### M07.3.1 — Android Rotation & SafeArea Fix (completed)

Physical rotation reproduced the defect (squashed portrait
strip + black remainder in landscape). Root causes were in
geometry synchronization, not the layout engine:
swapchain recreation reused attach-time surface
capabilities (portrait extent/transform) forever, and host
callbacks could combine a stale portrait content rect with
landscape window dimensions. Fixed by re-querying surface
capabilities on every swapchain recreation, trusting a
stored content rect only under its reported window size
(full-window fallback while a fresh rect is pending),
clamping the GPU present offset to the effective rect,
and preserving tracked IME visibility across width
changes. The follow-up SafeArea report (double top
padding in landscape) traced to the 48dp window decor
strip included in the content rect (top 222px = 90px
status bar + 132px decor); the host manifest now uses
`Theme.NoTitleBar` (measured on device: top 222 -> 90,
landscape logical height 312 -> 360). Runtime-level
rotation regression test covers viewport swap, state and
focus preservation, and post-resize hit-testing. CLI
template manifest theme sync remains pending in its repo.

### M07.4 — Professional Overlays & Data Components (completed, Linux-validated)

`Dialog` (title/icon/content/actions panel over
`OverlayKind::Dialog`/`AlertDialog`, optional internal
content scroll, barrier dismissal, action routing by id)
and `Toast` (inverse-surface snackbar panel with optional
icon/action) compose through the existing `overlay_host`;
placement and barrier behavior come from the host, so both
reposition under any viewport size and rotation.
`DataTable` virtualizes over `VirtualList` (the only row
engine): column widths resolve once per build from the
available constraints (header and rows share them, so
alignment cannot drift), flex columns fill the remainder,
visible row count follows the flexed height, selection
survives resizes, and horizontal scrolling engages only
when fixed-plus-minimum widths cannot fit and a scroll id
is supplied. `EmptyState`, `Alert` (four severities),
`Skeleton` (PingPong pulse through the animation
infrastructure, static under reduced motion) and
`CircularProgress` (determinate arc; indeterminate
rotation through a claimed controller) complete the
feedback set. Narrow Vulkan follow-up: swapchain
recreation no longer falls back to stale capabilities
when the fresh query fails — it propagates and retries
next present, never presenting incompatible geometry.
Responsive evidence on Linux: overlays/data integration
tests cover dialog repositioning and fresh hit areas
after a portrait->landscape resize with the dialog open,
barrier dismissal, toast action, table virtualization
window bounds, scroll advancement, selection survival and
header alignment. Physical-device validation of M07.4 was
deferred this increment (owner unavailable for install
confirmations); the installed build on the authorized
device remains M07.3.1. CLI template synchronization
recorded as deferred distribution work: `Theme.NoTitleBar`
and `uiMode` handling in M07.3.1's manifest must be
mirrored in `kairux-cli` templates under separate
authorization (no CLI changes in M07.4).

### M07.4 completion addendum — floating Select, lifecycles, stable identity

Select panels now register as root overlays composed by
the Runtime after each full build: they float over the
full frame (no reserved-height displacement), placement
flips above the anchor when space below is insufficient,
panel height is capped by the available space with
internal scrolling, and the modal barrier dismisses
across the whole frame. The field captures its frame
rect on pointer down/enter; if the viewport changes
since capture, the panel dismisses safely at the next
build instead of keeping stale coordinates, and resizes
rebuild immediately while registered overlays exist.
Select inside a Dialog stacks above it (later
registration), its barrier dismisses only the select,
and Dialog focus containment/restoration works through
the existing overlay scopes (dialog content now builds
deferred inside the scope). Toast gained app-owned
expiration through a claimed one-shot animation
controller (no frames scheduled after expiry; durations
are functional and unaffected by reduced motion) and a
bounded demo stack. DataTable selection moved to stable
application row ids (survives sorting/filtering/restack;
stale ids clear at build), with controlled sort state
and header-button callbacks; sorting stays
application-owned. A 10,000-row workload measures 15
materialized rows and ~14 ms initial build+render
(release, Linux). Animation lifecycle verified:
removing Skeleton/CircularProgress releases claims and
stops scheduling; reduced motion claims none. Physical
Android validation of the new overlays remains pending
(owner unavailable for install confirmations during this
increment; device still carries the M07.3.1 build).

### M07.5 — Pilot application on the existing dashboard (completed, Linux-validated)

The `dashboard` example in `kairux-ejemplos` evolved from the
/activities monitor into a professional project-management
pilot (Overview / Projects / Clients / Tasks / Settings):
validated create/edit forms with a nested floating Select,
search + status filter, application-owned sorting over
`DataTable`, selection by stable row id across narrow card
and wide table layouts, confirmation dialogs, toasts, a
reference-blocked client delete, per-project tasks with
synced checkboxes, theme/accent/density settings, atomic
text persistence, and a deterministic 10,000-record
workload (window-only materialization verified). Only
demonstrated integration defects touched the framework:

- Keyboard-opened Select panels anchor at the field's
  painted rect (frame snapshot installed per build,
  auto-refreshed, discarded if the viewport changed),
  matching the pointer-open path.
- `DataTable` flex column widths now resolve from a
  LayoutBuilder width probe of the table's own slot
  (the M03 LAY-16 pattern), falling back to the viewport
  constraints on the first build, instead of always
  resolving against the whole window width.
- Per-build snapshots (scroll offsets, painted rects,
  focus) are bundled into `BuildShared` (Clippy).

Pilot composition constraints recorded for future work:
under a `Scaffold` body, flex list allotments measure
differently from final layout, so the pilot derives
explicit list heights from the viewport (the Gallery
pattern) and uses fixed table column widths; a
`Dialog` with `scroll_id` measures its Expanded scroll
content at zero inside the intrinsically sized panel,
so the pilot sizes the panel to its content. Physical
Android acceptance of the pilot (rotation with Dialog /
Select / IME open) remains pending owner assistance; no
APK was installed this increment, and M08 was not started.
CLI template synchronization remains deferred
distribution work under separate authorization.

### M07.5 acceptance addendum — visual refinement & integrated metrics

The pilot received a final visual refinement on Linux:
metric summaries became themed `Card`s in a fixed-width
Wrap grid with headline figures and thousands formatting;
recent projects became themed cards with a percentage
readout beside each bar; the sidebar gained a headline
and divider; selected navigation entries take their
variant content color in all three modes (expanded,
rail, bottom) instead of a forced tone that vanished on
the filled container; page content scrolls as a whole so
short viewports and long sections stay reachable; and
the project form's field area scrolls inside a
viewport-derived bounded region (the Gallery
`SizedBox`+`VerticalScroll` composition), keeping dialog
actions inside even a 360-high landscape viewport.
Synthetic Runtime fixtures at 1440x900, 960x1080,
800x600, 840x360 and 393x840 verify navigation-mode
transitions, control containment, selection preservation
across layouts, dialog reachability and page scrolling;
all pre-existing pilot workflows (CRUD, search/filter/
sort, tasks, clients, settings, persistence) pass
unchanged. No framework code changed in this addendum:
the selected-icon contrast was an application-level
color override, and the dialog containment uses existing
scroll primitives. Integrated release metrics for the
dashboard itself (10,000 logical projects, CPU Runtime,
480x800 logical): construction + first render 28.3 ms,
warm render 2.2 ms, scroll frame P50 10.0 ms / P95
12.0 ms over 60 frames, localized update 9.0 ms,
search/filter 7.3 ms, wide sorting 19.2 ms, idle render
1.6 ms, 5 materialized cards in the window, process RSS
~31 MB (headless test process; GPU resources not
applicable on the CPU backend). Physical Android
acceptance remains pending explicit owner authorization.

## M08 — Animation & Navigation

WIN-01 (platform correction, coordinated with M08.0 and
not deferred to M10): the Windows host now translates
native keyboard input — WM_KEYDOWN/UP, WM_SYSKEYDOWN/UP,
WM_CHAR (UTF-16, surrogate pairs, dead keys via the OS,
AltGr), WM_SETFOCUS/KILLFOCUS, narrow IME result commits
(GCS_RESULTSTR; composition display deferred) — into the
shared Runtime contract, with a single host-provided
clipboard (`CF_UNICODETEXT`) behind the Runtime's
Ctrl+C/X/V resolution. Physical Windows acceptance is
pending the owner procedure in `platforms/windows/README.md`;
cross-compilation alone is not acceptance. The
distribution pin (`d181655` in release.toml) is unchanged:
applications on the pinned revision do not contain this
correction and need a post-WIN-01 revision after
publication (separate owner-approved update).

M08.0 (architecture planning, completed): inventories
and the unified navigation/motion contract live in
`docs/modernization/navigation-motion-contract.md`. The
Navigator stack, Back chain, overlay host and animation
scheduler are complete cores; screen-switching
consolidation, reduced-motion unification,
paint-only invalidation, `motion::Transition` removal
(API-30) and gesture-driven transitions are sequenced
as M08.1-M08.5. No M08.1 implementation was started.

Goal: one transition vocabulary on the M04 runtime.
Findings: API-07 (four transition concepts), API-30 (`motion::Transition`
deprecation/removal coordinated with keyboard_scroll + gallery),
animation rebuild cost reduction measured against RT-22 staging.
Exit: no public `Transition` from `motion`; animation frame counts from
benchmarks before/after; navigation/overlay suites green.

M08.1 (completed, Linux-validated): unified on
`SwitchTransition` (+ derived `SlideBack`), fixed the
overlay host `Scale` to scale about the panel center with
fade, added `Navigator::transition_token`/`switcher` and
`bind_navigator_back`, migrated the Gallery animation demo
to the composition helper (derived navigation transitions,
cycled overlay kinds, formal Back precedence), and added
focused tests (direction mapping, overlay Scale geometry,
Back precedence, interruption + resize settling). No
scheduler/StateStore/layout changes; `motion::Transition`
removal remains M08.3 (API-07 vocabulary resolved, API-30
pending). WIN-01 follow-up review corrected one clipboard
truncation defect (surrogate-safe bounding); physical
Windows validation remains pending. Distribution pin
unchanged this increment.

M08.2 (completed, Linux-validated): one reduced-motion
authority (Runtime predicate: host override > theme token,
applied at advance time; functional timers exempt via
`AnimationSpec::functional`; theme-token durations no
longer collapse independently) and selective animation
invalidation (ticks whose changed controllers are all
claimed inside retained boundaries rebuild those regions
via the existing planner instead of the root; measured
29 root -> 0 root + 29 regional per 30 ticks for retained
workloads, root path preserved for root-owned claims).
No scheduler rewrite, no new invalidation system.
API-30 removal remains M08.3.

M08.3 (completed, Linux-validated): `motion::Transition`
legacy implementation deleted (API-30). Internal consumers
migrated to the authoritative infrastructure (keyboard-scroll
reveal evaluates `Curve::EaseInOut`; Gallery reveal and
Performance Lab drive an app-owned `AnimationController`).
A minimal `Copy` compatibility adapter (`widgets::Transition`,
easing delegated to `Curve`) remains only for the two
published examples that store it by value and could not be
modified without separate authorization; all nine examples
compile unchanged against the consolidated framework.
Reduced-motion unity and regional animation invalidation
(M08.2) verified preserved.

M08.4 (completed, Linux-validated): gesture-driven
navigation via `swipe_back_detector` — axis-locked drag
scrubs a claimed `AnimationController` (seek + progress
Signal), release settles by progress/velocity policy
(>= 0.5, or >= 0.15 at >= 500 px/s), previewing the
previous route with `transition_pair` without touching
history until the exactly-once commit pop. Gallery demo
extended; arbitration (inner controls and modal barriers
keep priority), resize/reduced-motion/interruption
covered by focused tests. Manual composition proved
sufficient — no `AnimatedBuilder` or new animated widgets.

M08.5 (completed, Linux-validated): opt-in route-state
preservation — stable per-entry identity in `Navigator`,
entry-scoped `route_key` claims, bounded scope-suffix
retention in the StateStore GC, and scroll/focus snapshot
restore/clamp in `RoutePreservation`; offstage routes
build nothing and removed entries reclaim. Gallery demo
extended (field/check/scroll/focus across push, pop,
swipe-cancel). M08 is complete: M08.0 planning, M08.1
vocabulary + Navigator composition, M08.2 reduced-motion
unity + regional invalidation, M08.3 legacy removal
(API-30 adapter pending examples migration), M08.4
gesture-driven navigation, M08.5 preservation. Physical
Windows/Android acceptance remains pending.

## M09 — Debug & Developer Tools

M09.0 (completed, architecture): full diagnostic/tooling
inventory and contracts in
`docs/modernization/developer-tools-contract.md` —
existing counters/history/layout-inspector are largely
complete; accuracy gaps (stale GPU timestamps, reuse-path
propagation, missing fields), a missing widget-tree
inspector, duplicated Perf Lab presentation, fragmented
`KAIRUX_*` knobs, duplicated test helpers, vacuous GPU
skips (TST-09) and absent diagnostics redaction are
sequenced as M09.1 (accuracy fixes) -> M09.2 (inspector)
-> M09.3 (profiler consolidation) -> M09.4 (runtime/memory
inspector) -> M09.5 (testing ergonomics + acceptance).

M09.1 (completed, Linux-validated): diagnostic precision
fixes — GPU timestamp reset per frame (unavailable is
`None`, never stale), FrameStats reuse/strict propagation
of lifetime counters and gauges with execution fields
reset, new `DiagnosticsInfo` fields (GPU prep/record/
fence/readback, errors, animation registry, scheduler
activity), canonical `gpu_execution_ms`, export device
redaction, Gallery registry wording correction, and
`rust-version = "1.88"` in both manifests. No new tools
surfaces; inspector work remains M09.2.

M09.2 (completed, Linux-validated): read-only Widget &
Layout Inspector — on-demand bounded snapshot captured
during the debug composition walk (hierarchy, measured
vs allocated, actual LayoutBuilder constraints,
transforms, effective clip, overflow amounts, hit rects
joined at the Runtime boundary, focus/overlay depth,
retained ownership by local index), text/identity
redaction at capture, Gallery live tree with
selection-by-path and per-family overlay toggles plus
structured overflow reports. Release builds compile
capture out (explicit enable inert there); disabled
frames are pixel-identical.

M09.3 (completed, Linux-validated): profiler
consolidation — frame samples extended with build/event
durations, generation-cached summaries (mean and
GPU-missing added, nearest-rank documented), GPU
execution attributed by submission with explicit
unavailability, export safe-label redaction policy,
shared Diagnostics/Performance Lab formatting with
regional/animation/scheduler/GPU-phase rows, and cached
totals. Proposed layout sub-counters were evaluated and
not committed (existing cache/damage counters attribute
the cost). No new surfaces or schedulers.

M09.4 (completed, Linux-validated): Runtime & Memory
Inspector — on-demand `RuntimeSnapshot` (state entries by
local scope id, root/retained claims, subscriptions,
animation/scheduler state, scroll/gesture/focus counts,
task hub counters, preserved-route count, GC reclamation
counter) plus classified memory accounting (exact
recorded vs labeled estimates, no misleading totals);
Gallery Diagnostics gains a Runtime/Memory section.
R04 findings: conversion is linear in entries
(2.3us/25us/574us at 100/1k/10k in the harness), no new
allocator or registry was justified.

M09.5 (completed, Linux-validated): testing
infrastructure + integrated research — shared test
harness (3 pilot suites), byte-exact PPM golden frames
(4 fixtures, explicit regeneration), GPU PASS/FAIL/SKIP
contract with `KAIRUX_STRICT_GPU`, deterministic bench
checksum gate in CI (timings never asserted), release +
rustdoc warning gates, and `docs/testing.md`. Controlled
dashboard A/B (M07.5 `0fd3ff1` vs current, isolated
copies, examples untouched): medians within variance,
no regression claimed; CPU raster dominates warm frames
(1.62 ms of ~2.2 ms), GPU headless wall-clock is dominated
by mirror readback (5.70 ms), not device execution.
Aspirational performance targets remain unmet (not gates).

Goal: trustworthy diagnostics and test infrastructure.
Findings: LAY-04/05/07/13 (inspector vs constraints, zero-height scroll
report, reveal probe), RT-16 (live-patch pruning), API-32 (`live_layout`
tier), TST-F1…F4 (deterministic conversions), TST-01…07 (consolidations,
bench gating), TST-09 (GPU skip reporting), TYP-15 (malformed-font sweep),
TYP-20 (test-shape gaps).
Exit: testing-strategy §7 matrix adopted; bench checksum comparison in
CI-style gate locally; inspector reports the audit's own false-negative
cases (LAY-04 acceptance).

## M10 — Platform & Accessibility Reliability

M10.0 (completed, planning + research increment; see
`platform-architecture.md` for the full inventory, shared
contracts and physical acceptance matrix): Windows WIN-01 is
code-complete but only cross-compiled (GNU), macOS is a minimal
compile-checked host, Android is partially validated with
predictive-Back/clipboard-provider gaps, Linux/X11 is the most
complete host (Clipboard provider and IME preedit still missing),
Wayland was deferred at this point (it now has a host). Smallest coherent order: M10.1 Windows
physical acceptance → M10.2 Android completion + clipboard
providers → M10.3 macOS completion-or-declaration → M10.4
accessibility bridges (A11Y-03 decision first) → M10.5 IME
preedit/candidate feeds. No new platform contract is needed;
the gaps are host providers/feeders.

R06 integrated raster research (evidence only, no optimization
campaign): temp-harness card ablations at 480x800 on CPU show
scroll-shift frames are raster-dominated (full card wall
3.28 ms, raster 3.06 ms) while localized-change frames stay
cheap through damage tracking (raster 45 us). Costs are
non-additive: removing the card surface drops raster to
0.35 ms, removing text to 0.57 ms, removing the progress bar
changes nothing (≈full), and a raw custom rounded-fill scene
costs more (5.62 ms) than the widget card path. Dominant
measured cost = full repaint of card surface+text under
scroll damage; retained-layer reuse under translation and
custom-paint rounded-fill parity are the proposed targeted
investigations (benefits simulated/proposed, not measured).
Vulkan: with readback 4.58 ms vs 1.04 ms without at 1280x720
(1000 rects) — mirror readback, not device execution, is the
headless cost; native presentation avoids it where accepted.

R06.1 retained-surface findings (evidence only): baseline
reproduced (integer shift raster 3.18 ms vs R06 3.06 ms).
Invalidation mechanism on CPU: any transform/geometry change
alters the paint key (layout+paint+scroll hashes), so frame
reuse is rejected (`binding-changed`), transformed content
forces conservative damage, and the executed plan is full —
the CPU backend has no retained-layer *content* cache (only
pooled surface buffers). Identical frames reuse fully
(30/30, raster 0); integer and fractional translation cost
the same (3.18 vs 3.17 ms); opacity changes go partial with
real layers; clip/elevation/density/viewport changes execute
full. The GPU backend does retain layers keyed by
(content hash, width, height, format), bounded to 32 entries
in a 256 MB target pool, filterless/backdrop-free only.
Rounded-fill discrepancy resolved: `fill_fast_path` requires
an identity canvas transform, so custom paint under
`canvas.translate` falls back to path tessellation
(5.07 ms raster, edge AA differing on 3,032 px at identical
coverage); the same commands with offsets baked into rect
geometry measure 0.39 ms in the fixture (prototype). Proposed
minimal production step for a future increment: admit
integral axis translations in the fill fast path by
transforming the rect (fractional/rotated transforms stay on
the path route). CPU retained-layer reuse is not proposed.
M10.1 Windows acceptance: pending physical hardware/MSVC;
procedure updated in `platforms/windows/README.md`.

M10.2 (completed, Linux-validated; Android physical pending):
native clipboard providers behind the single
`ClipboardService` — X11 CLIPBOARD selection owner in the
Linux host loop (TARGETS/UTF8_STRING/STRING, bounded
conversion, no PRIMARY, no INCR, oversized refused) with a
live X-server round-trip test, and an Android provider via
`ImeActivity` ClipboardManager JNI (cross-compiled +
javac-clean; device validation pending owner assistance).
R06.2: `fill_fast_path` now admits pure integral
translations by baking them into the emitted rect —
pixel-identical to identity rendering by construction
(8 equivalence tests incl. negative/nested/gradient/clip/
fractional-density; fractional/scale/opacity keep the
general path). Fixture: translated-canvas raster
5.16 ms -> 0.40 ms median (≈ baked-identity control);
one bench checksum changed (rotados-1000 AA unification,
regenerated explicitly). Integrated dashboard A/B
(baseline vs candidate, isolated copies): parity within
variance — no integrated improvement demonstrated (the
dashboard does not exercise translated custom-paint fills).

Goal: every declared platform honest about its state.
Findings: SEC-01…11 (SEC-07 after REN-03), PLA-01…03 (tick/wake/keyboard/
wheel/resize completion or explicit partial declaration), TYP-10/11/12
(IME anchors/preedit), A11Y-01 (TalkBack validation on capable device),
A11Y-02 (AT-SPI bridge), A11Y-03 (hierarchy/events if required),
TST-08 (host translator tests), RT-03 (Android wake epilogue).
Exit: per-platform checklist (DPI/resize/orientation/IME/keyboard/cursor/
lifecycle/a11y/presentation) executed with evidence; no platform claimed
beyond its checklist.

## KPA-II — Integrated Engine Refactoring & Performance Architecture

KTE.3B-H (completed): normative Multiple validation
(empty sequences rejected), glyph-ID bounds at parse and
execution, exact uid-based contextual remapping, ligature
component spans for KTE.3C, GSUB plan memory accounting in
CacheStats/DiagnosticsInfo, input-relative output budgets
with matching-step operation charging, and profiling-led
performance assessment (precheck/memo rejected on
evidence; sorted class cache retained).

KTE.4 (completed): Unicode Bidirectional Algorithm
(UAX #9 rev. 46) — P/X/W/N/I/L rules with BD16 bracket
pairing over the KTE.1 property authority; full
conformance green (BidiCharacterTest 91 707 records,
BidiTest 490 846 records / 770 241 configurations).
Layout integration: gated fast path (ordinary LTR
byte-identical), directional GSUB/GPOS segmentation,
invisible explicit formatting, L4 mirroring with
documented fallback, L1/L2 visual ordering in
finish_line, logical Start/End alignment. KTE.1B
residuals resolved (12+3 recount, 10-relation corpus,
scalar sweep). Editing subset is logical-only;
caret affinity deferred to KTE.7. Arabic joining not
started (KTE.5 readiness recorded).

KTE.1B (completed): Unicode 15.0.0 canonical
normalization foundation (UAX #15) — vendored
DerivedNormalizationProps/CompositionExclusions/
NormalizationTest with SHA-256 provenance, generated
CCC/decomposition/composition/Quick_Check tables,
recursive decomposition + stable canonical ordering +
blocking-correct composition + algorithmic Hangul,
full conformance corpus green (19 074 records x 6
assertions NFC/NFD). Shaping integration is font-aware
and source-preserving (per-grapheme choice original >
NFC > NFD by font-chain coverage), closing the KTE.3D
Roboto o+U+0308 differential gap (original 7-text corpus
now 7/7 vs HarfBuzz). Typography Lab normalization
diagnostics added. No NFKC/NFKD, no bidi started.

Owner directive (KGA.2, recorded in AGENTS.md): the Widget
Gallery is the official integration and visual acceptance
environment for all subsequent increments. Technical and
visual acceptance are separate states; native screenshots
are diagnosed unavailable under this Wayland session
(Xwayland root grabs are black), so visual acceptance is
pending until a compositor-supported capture exists.
Engine Labs carries a Spatial Studio diagnostics section.

KGA.9 (completed on Linux; physical Android check pending):
shadows of one directional light — a shadow map fitted to what the
camera sees and something may shade, with soft edges and poses. It
also fixed the ray-triangle test of picking, which missed triangles
seen edge-on along the main axis of the ray. See the KGA.9 record in
kmath-audit.md.

KGA.8 (completed on Linux; physical Android check pending):
meshes with joints for 3D scenes — up to four joints for each
vertex, a skeleton that computes poses, a pose for each instance,
bending in the vertex shader, and culling and touch that follow
the pose. The first user is the `ajolote` example. See the KGA.8
record in kmath-audit.md.

KGA.7 (completed on Linux; physical Android check pending):
textures for 3D scenes — a texture store with limits, color,
metal and roughness, and normal maps, three ways to wrap,
mipmaps made by the GPU, a GPU budget with eviction, and a
Gallery scene. Loading glTF models is next and is not started.
See the KGA.7 record in kmath-audit.md.

KGA.6 (completed): lights and materials for 3D scenes —
normals on the GPU, one draw command per mesh, ambient light
plus up to 8 directional and point lights, metal and roughness
materials with emissive and unlit colors, and a Gallery scene
with light controls. Textures with glTF loading, then shadows,
are the recommended next 3D stages and are not started. See the
KGA.6 record in kmath-audit.md.

KGA.5 (completed): 3D scenes inside the interface —
`SpatialView` widget drawn by the GPU in the same frame as
the 2D content, with layout size, window density, clipping,
layers and transforms, picking through `SpatialPlacement`,
instance colors, 4x multisampling, and no 3D work for still
scenes. The KGA.4 request channel and readback bridge are
removed (breaking). See the KGA.5 record in kmath-audit.md.

KGA.4 (completed): native production indexed 3D rendering —
production spatial pipeline (per-instance MVP push
constants, deterministic colors, BACK culling with CW/CCW
front-face pair for reflections), PreparedScene+camera
consumption with revision-freshness checks and capped
uploads, explicit build->backend request channel with
preview snapshots, Gallery Spatial Studio scenarios
(Indexed/Depth/Instance/Culling labs, orbit/zoom/reset/
projection, tap picking with far-range cap) presented
through a labeled temporary readback bridge, and direct
startup via KAIRUX_GALLERY_LAB=spatial-studio. Native
screenshot captured (niri screencopy); Studio interaction
navigation still pending (no pointer injection in this
environment). Residuals closed: f64 conservative bounds,
picking max_t range, camera cache scoping. No pin change.
See the KGA.4 record in kmath-audit.md.

KDX-R0 (completed): runtime efficiency, native display
metrics and multidimensional responsive layout — root-cause
corrections from the NIVORA reference app: idle frame-grid
advance in the scheduler (frame_wait no longer busy-loops),
conditional gesture-detector discard (declared-but-unmounted
detectors no longer abort responsive branches; duplicates
still error), Resize events rebuild the root on actual
dimension/density changes, and two-axis responsive
classification (`HeightClass`, `HeightBreakpoints`,
`AspectClass`, `classify_container`) with LayoutBuilder-based
`AdaptiveGrid`/`AspectRatio`/`Responsive` primitives.
`window.rc` width/height remain initial-size preferences
only; layout follows the actual viewport. Measured on
Linux: static idle release 0.00% of one core; NIVORA
release 8.6% (CPU) / 1.4% (Vulkan) at 954x1072 vs ~99%
debug CPU-backend at fullscreen. Windows/macOS resize
propagation and retained-boundary conditional pruning are
deferred follow-ups. See kdx-r0-responsive-runtime.md.

KCP.01A (completed): native surface initialization
contract — application configuration no longer participates
as authoritative dimensions/density during Runtime
initialization. New validated `SurfaceMetrics` (actual
physical size + effective density) is the single metrics
contract: Linux startup is host-first (window created at
the requested size, window-manager assignment awaited,
Runtime constructed against the actual surface, first
build already at real dimensions — measured 2 builds →
1 build under niri tiling); Windows/macOS take the same
contract through explicit metrics at density 1.0 with
behavior unchanged (real resize propagation is KCP.01B);
explicit offscreen construction (`Runtime::new`, `--ppm`,
tests) keeps exact-size semantics. `window.rc` fields and
`App::size()` remain as documented preferences (no removal
in this milestone). The Linux CPU/GPU density inconsistency
(CPU resize emitted 1.0, GPU emitted `scale`) is fixed by
a single metrics conversion. See
kcp01a-native-surface-initialization.md.

KCP.01B (completed within demonstrated scope): native
surface lifecycle and resize propagation through the
single `Runtime::resize_surface` path (exact physical
metrics; duplicates discarded; changed metrics rebuild
once). Windows is now resizable (WS_THICKFRAME |
WS_MAXIMIZEBOX) with WM_SIZE applied from GetClientRect,
minimize/zero-client presentation suspension, in-place
bitmap recreation, post-creation reconciliation, and
WM_DPICHANGED geometry plumbing at unchanged density.
macOS gains the resizable style mask plus event-loop
content/backing-scale reconciliation (actual
backingScaleFactor reported; pointer conversion by
effective density). Both are cross-compiled and
clippy-clean (incl. Rust 1.88 and both Apple arches) but
NOT EXECUTED on native hardware in this environment —
native runtime/visual acceptance remains pending there.
Linux verified natively (resize builds exact, duplicates
discarded, Gallery reflow); Android unchanged
(host-first migration is KCP.01G). See
kcp01b-native-surface-lifecycle.md.

KCP.01C (completed within demonstrated scope): physical
coordinate and density contract — integer logical
representation preserved with exact physical dimensions
stored independently (Option A; logical representation
error ≤0.5px, native physical error zero by
construction). `Event::Resize` is documented as the
legacy logical compatibility path; all native hosts
apply exact `SurfaceMetrics` via `resize_surface`
(physical-only changes with identical rounded logical
size rebuild correctly). Confirmed clip defect fixed:
endpoint rounding scaled a 1px logical clip at density
0.75 to empty; clips now carry a non-empty coverage
guarantee (full floor/ceil expansion was evaluated and
rejected — it breaks scroll-blit pixel identity).
Pointer conversion is unified per host (floor divide by
the surface density, exactly once) with unit tests;
layout/glyph cache coherence verified. See
kcp01c-physical-coordinate-density-contract.md.

KCP.01D (completed within demonstrated scope): Linux
native display discovery — libXrandr is loaded
dynamically (no link-time dependency; missing
library/extension/version falls back safely), active
monitors are snapshotted into owned data, selection is
deterministic largest-intersection with primary
tie-breaking, and effective density resolves by an
explicit precedence (explicit AppConfig override via new
explicitness tracking → XSettings scaling factor →
Xft.dpi hint → 1.0 fallback) with `DensitySource`
provenance in diagnostics. Physical panel DPI is never
used as UI density. Verified natively under
Wayland/XWayland with two real outputs (startup
discovery, monitor move eDP-1 → HDMI-A-1, explicit
override). Also records a CONFIRMED macOS pointer
double-conversion defect (AppKit points divided by
backing scale) for correction in KCP.01F. See
kcp01d-linux-display-discovery.md.

KCP.01H (framework-level accepted; template migration
proposed): configuration independence — conventional
Linux applications run with no `desktop/window.rc`, no
width/height/scale keys, and no manual density handling:
native hosts resolve actual surface size and effective
density (KCP.01A–D), and one build at the real surface
is the norm for rc-less, legacy-explicit, and discovered
configurations alike. The framework needed **no code
changes** (regression tests only): minimal config parses
to implicit defaults, legacy window.rc content still
parses as explicit preferences, offscreen rendering
keeps explicit dimensions. CLI/web template migration
is specified and validated in isolated temporary copies
(CLI 18/18 integration tests, web 29/29 incl. generator
parity, generated app runs on Linux, Android compile
check clean) but **not applied** to the secondary
repositories and must ship only with a repinned,
published framework revision. Physical Android
acceptance is BLOCKED (no device attached); KCP.01G
(Android host-first) is not present in this repository
and remains deferred without blocking independence.
See kcp01h-configuration-independence.md.

KCP.01G (completed, physically validated): Android
native surface lifecycle and host-first initialization —
the Runtime is now constructed at the first valid native
surface (content-rect physical size, activity density,
insets installed pre-build), eliminating the provisional
build and correction rebuilds (measured baseline: 1
provisional + 3 correction builds at startup; corrected:
exactly one construction). All later changes flow
through `resize_surface` / the new keyboard-aware
variant with dedup on the full metrics triple. Verified
on the owner's physical device (Xiaomi 2201116PG,
Adreno 619): Gallery portrait/landscape, Responsive Lab
metrics at 2.75 density, IME open/type/close cycle,
rotation with state preserved, CPU and Vulkan
presentations, NIVORA (temp copy) portrait/landscape,
and a 15-minute stability session with no crashes,
process restarts, or thermal issues. See
kcp01g-android-native-surface.md.

Improvement route (proposed, owner review pending):
phased post-KCP.01 sequence — IMP-0 distribution and
template migration (KCP.01I), IMP-1 mathematical
foundations (transform decomposition, arcs), IMP-2
typography quick wins (justify, OS/2 metrics, feature
toggles), IMP-3 typography capability (color fonts
after a shaping-coverage audit), IMP-4 layout contract
(KCP.02), IMP-5 performance engineering (KCP.03), and
IMP-6 deferred platforms (01E/01F) and large
capabilities gated on hardware. See
improvement-roadmap.md.

KGA.3 (completed): spatial camera, viewport mathematics
and interactive picking — validated `Camera` with
generation-keyed derived data (VP/inverse/frustum),
`Viewport` logical/physical/density mapping with explicit
NDC/front-buffer conventions, near-plane picking rays
(perspective convergence vs orthographic parallelism),
resource-backed picking (conservative broad phase,
watertight narrow phase in local space with preserved
parameter, deterministic nearest-hit, fail-closed budgets,
singular/invisible/deleted handling). KGA.2 residuals
closed: store-scoped GPU cache identity (cross-store
aliasing fixed), requirements-based admission, retirement
fence audit. Latent `Mat3::inverse` adjugate-transpose
bug found by shear picking and fixed with regressions.
Interactive Gallery Spatial Studio (orbit/zoom/reset/
projection buttons, drag-orbit, tap-to-pick, live camera
+ pick diagnostics). Native Gallery screenshot captured
via niri screencopy; Studio navigation needs real pointer
injection (unavailable: XTest does not reach rootless
Xwayland) — visual acceptance remains PENDING. No pin
change. See the KGA.3 record in kmath-audit.md.

KGA.2 (completed): native Vulkan spatial infrastructure —
backend-owned GPU mesh cache keyed by `(MeshId, content
revision)` on the existing device/staging/retirement
authorities; fail-closed generation exhaustion (saturation
correction) with regression tests; bounded synchronous
uploads; capability-selected depth (D32_SFLOAT on RADV
here) and a lazily created spatial color+depth target;
owned probe shaders (80 B push constants, SPIR-V layout
verified); strict indexed-draw + depth-order probe with
zero validation errors; spatial counters plumbed to
DiagnosticsInfo and the Gallery Spatial Studio row. No
production 3D renderer, camera, or viewport presentation
yet (KGA.3/KGA.4). No pin change. See the KGA.2 record in
kmath-audit.md. Visual acceptance: PENDING (Wayland
session; X11 grabs capture the black Xwayland root).

KGA.1 (completed): native spatial resource foundation —
validated CPU `MeshData` (triangle topology, finite/
structural/budget checks, degenerate-vs-invalid split,
deterministic triangle/quad/cube fixtures), generational
`MeshId` store `SpatialResources` (checked budgets:
2^20 verts, 64 MiB/mesh, 256 MiB aggregate, 1024 meshes;
slot retirement on generation overflow), flat
`SpatialScene` (100k instances max, per-kind saturating
generation counters) and immutable `PreparedScene`
packets with conservative world bounds and optional
frustum classification. Gallery Spatial 3D scene now runs
on these resources; CPU projection unchanged, no Vulkan
3D resources yet. KGA.2 readiness recorded in
kmath-audit.md. No pin change.

KMF.9 (completed): native spatial mathematics — `core::spatial`
(Vec3/Vec4/Mat3/Mat4/Quat/Affine3D, RH/Y-up/column-major
conventions, Vulkan [0,1] clip depth, f64-intermediate
inversion with pivoting and checked narrowing, inverse-
transpose normals, perspective/orthographic/look-at,
project/unproject, Ray3D/Plane3D/Aabb3d/BoundingSphere/
Frustum, ray-plane/AABB/sphere/triangle intersections,
filtered+exact `orient3d_sign`). 13 property/edge-case
test groups with i128 reference verification; 5-sample
release benchmarks recorded; Graphics Lab cube/axes
demonstration through the existing 2D Canvas. CPU math
only: no scene graph, camera runtime, GPU 3D, or mesh/
depth resources (KGA.1+). No pin change. See the KMF.9
record in kmath-audit.md.

KMF.10A (completed): integrated 2D mathematical
acceptance — MAT-01..14 classified against current code
(corrected/contract/approximation/residual per item in
kmath-audit.md); narrow corrections only: compute-limit
ABI offset fix (+4-byte shift found via offsetof),
singular-gradient CPU/GPU alignment at t=0, text damage
bounds widened for extreme placements, subdivision
endpoint-reserve accounting, exact orient2d predicate
for stroke joins (replacing scale-blind epsilon), and
scale-aware inverse-residual tests. KMF.9 readiness
recorded (conventions and reusable contracts); no 3D
types introduced, no pin change.

KMF.8 (completed): spatial GPU coverage — conditional
32px horizontal banding for the ray-cast coverage shader
(activates only at >=2x estimated work reduction; legacy
single dispatch otherwise), per-band work estimates in
Auto routing, checked reference budgets with Hybrid
fallback, band diagnostics in DiagnosticsInfo/Vulkan Lab,
endpoint-preserving budget truncation, and analytic
MAT-13 strip fixtures pinning CPU/GPU sampling contracts.
Measured wall parity on RADV (brute-force y-rejection
already cheap); benefit is routing accuracy and bounded
per-dispatch work.

KMF.4 (completed): adaptive tessellation and certified
geometric error — sagitta-budgeted arc steps
(`4*asin(sqrt(tol/2r))`), sigma_max affine arc bound for
Local strokes, documented Bezier stopping contract
(quadratic <= 0.5 tol, cubic <= 0.75 tol one-sided),
bounded subdivision with depth/budget diagnostics,
f64-stable midpoint/distance helpers. Two bench
checksums regenerated after pixel quantification;
golden frames unchanged. KMF.3-H (below in history)
corrected affine linear-gradient evaluation to the
covector form on CPU and GPU.

KMF.3 (completed): affine stroke geometry and gradient
transformation mathematics — `StrokeSpace::Local`
geometric outlines beside the historical Device scalar
mode (default, unchanged), exact local-space gradient
evaluation on CPU and GPU (elliptical radial via shader
axes, recompiled SPIR-V), and a corrected opacity-mask
gradient contract carrying its transform. MAT-04/06
fixtures permanent; golden/bench unchanged. Details in
kmath-audit.md KMF.3 record.

KMF.6A/KMF.6B/KMF.7 (completed, Mathematical
Consolidation II): constant-time periodic animation
advance (MAT-09: modular Loop/PingPong/Times folding,
~1e9-cycle exact phase, coarse==fine property),
true overdamped spring branch (MAT-10: two-real-pole
analytic response in f64, underdamped/critical
formulas unchanged), and stable f64 Gaussian kernel
generation with exact identity guard for underflowing
sigma (MAT-11). Focused regression tests per item;
consolidated acceptance at the increment close.
Details in kmath-audit.md Consolidation II record.
No normalization, bidi or 3D work started.

KTE.3D (completed): integrated OpenType acceptance —
exact contextual remapping by splice edits, nested
ligature part flattening, normative Multiple validation,
plan memory ceilings (8 MiB/program, enforced) and
accounting, input-relative budgets with matching-step
charging, widened text damage bounds for GPOS offsets,
and a reproducible HarfBuzz differential harness
(6/7 corpus texts identical; sole diff is o+U+0308
normalization composition, documented). Support
matrices and KTE.4 bidi readiness recorded.

KTE.3C (completed): generalized GPOS execution (types
1-9 incl. marks, cursive and contextual), kern migrated
onto the shared executor with legacy fallback only when
no kern feature exists, offsets folded at composition
without growing PositionedGlyph, GPOS plan accounting.
KTE.3D requirements recorded; not started.

KTE.3B (completed): generalized bounded GSUB execution
(types 1-8 incl. contextual/chained/reverse and extension
dispatch), script-aware feature selection with LookupList
ordering, GDEF flag filtering, paragraph-scoped budgets;
legacy ligature path removed (single authority). Roboto
ffi/ffl now form single ligature glyphs (documented
intentional correction). KTE.3C GPOS requirements recorded.

KTE.3A (completed): OpenType Layout foundation —
borrowed ScriptList/LangSys/FeatureList/LookupList
parsing with documented selection policy, binary
Coverage/ClassDef, GDEF 1.0-1.3, lookup flags, execution
budget/guard contracts; liga/kern migrated onto shared
parsers with identical output and allocation counts.
KTE.3B GSUB staging recorded; not implemented.

KTE.2 (completed): script itemization (grapheme-aligned,
Common/Inherited/Unknown resolution with Script_Extensions
tie-breaks, ASCII fast path) and crate-internal GlyphRun
representation per line (font+script spans, owner scale
once per font, ligature byte spans). KMF.5 metrics
preserved bit-identically; logical order only (no bidi/
joining/shaping). Typography Lab shows live runs.
KTE.3 requirements recorded in typography-architecture.md.

KMF.1/KMF.2/KMF.8A (completed, Mathematical Consolidation
I): hypot + max-component normalization, f64-intermediate
affine inversion with representability checks, origin-
preserving path bounds (MAT-14 residual pinned), and
Vulkan coverage dispatch validated against queried
device compute limits with checked conversions.

KMF.5 (completed): MAT-08 mixed-font metric defect fixed
— advances and ligatures now scale with the owning
font's unitsPerEm; deterministic UPM fixtures (2048
synthetic primary + 1000 Roboto fallback) pin fallback
and ligature advances; primary line-metric policy kept;
Typography Lab gained a Font Metrics demonstration.
KMF.0's emoji fixture premise corrected in the audit
record (emoji resolved to primary .notdef; defect
confirmed by the synthetic fixture). KTE.2 design
proposal recorded; not implemented.

KMF.0 (completed, research only): mathematical audit
MAT-01..14 reproduced through real code paths (confirmed
defects: vector overflow/underflow, affine inverse
representability, path-bounds origin loss, mixed-font
unitsPerEm scale, PingPong multi-cycle phase, overdamped
spring branch, tiny-sigma Gaussian NaN) and MAT-15..33
classified with a dependency roadmap. Full verdicts and
measurements: docs/modernization/kmath-audit.md. Next
production correction recommended: KMF.5 (per-font metric
scale) before KTE.2. No production code changed, no push.

KTE.1 (completed): Unicode 15.0.0 property data foundation
— vendored checked UCD sources, deterministic generator,
generated tables for Bidi_Class/Script/Script_Extensions/
Joining_Type+Group/paired brackets/mirroring/Line_Break/
East_Asian_Width with @missing defaults folded in,
crate-internal lookups (no public API change), Typography
Lab Unicode Properties demo. No algorithm changes; existing
text behavior preserved. Details and measurements in
typography-architecture.md (KTE.1 section).

KPA-II.9 (completed, final acceptance): consolidated gate
green on the candidate (workspace 1,035 tests, clippy
default+Vulkan, rustdoc, fmt blocking, bench checksum gate,
strict GPU 20/20+19/19 executed on RADV 610M, windows-gnu
check, 1.88 workspace green except two known parallel-load
flakes that pass isolated). Dashboard A/B (bf9524e vs final,
2 runs each) within variance on every metric — no integrated
claim. Capability assessment, limitations register and
distribution-readiness notes recorded in the audit's final
section. Pin still `ea7d4db` pending owner decision.

KPA-II.9H (completed, hardening): external-audit remediation
— pinned toolchain (rust-toolchain.toml 1.100.1 + explicit
CI inputs + non-blocking rolling-stable job; MSRV pinned
1.88), frame test-module layout fixed for clippy, unsafe
inventory recorded in audit findings (zero unsafe in
typography/runtime/widgets/core), font-discovery symlink
traversal bounded with adversarial parser/rasterizer tests,
tree rustfmt-clean with a blocking CI gate, README
reconciled, SECURITY/CONTRIBUTING/CHANGELOG added. Final
gate green except the known X11 clipboard live-test flake
under parallel load (passes isolated on both toolchains).

KPA-II.8 (completed): localized-update churn root-caused to
layout-cache entry thrash above 16,384 entries (297k allocs
on a one-leaf change @30k nodes); cap raised to 262,144 with
the 64 MB byte bound binding (30,502 allocs, 4 misses after).
Scroll profitability now uses exact union area instead of
summed rect areas. Matcher generalized to effective
positions (layout+transform) and group layers; dashboard
virtualized streams remain ineligible (misalignment damage
>viewport, correctly rejected). Gallery labs extended
(paint/layout toggles, virtualized mode, structural rows).

KPA-II.7 (completed): compact `Content` representation —
boxed `TextField` payload and u32-packed `Box` lengths take
`View` from 672 B to 576 B (−14 %) at identical build
allocation counts (live bytes −14 % on wide-tree probes);
semantics boxing rejected on allocation evidence. Gallery
Memory Lab updated (structural size, inspector node count,
retained-region claims). Native Linux Gallery acceptance:
launched with CPU and with Vulkan (RADV 610M) presentation,
navigation exercised natively; Engine Labs screens captured
from the real Runtime. Dashboard A/B within variance.

KPA-II.6 (completed, structural): Vulkan backend audited
(device AMD Radeon 610M/RADV for measurements) and decomposed
mechanically — `creation.rs` (frame slots + object factories)
and `prepared.rs` (prepared scene records, gradient packing,
scene classifier) extracted from the 8,972-line `mod.rs`
(now 8,186 lines) with identical bench checksums and strict
GPU suites green (20/20 + transforms 19/19 + incremental 9/9
executed). No synchronization or staging changes: audit found
per-slot fences only and the shared KPA-07B staging buffer.

KPA-II.5 (completed): CPU primitive fast paths — axis-aligned
straight strokes (butt/square) route through filled rects
(pixel-identical across integral/fractional/translucent/
clipped/translated cases; linesH raster 2.90 -> 1.92 ms,
linesV 4.52 -> 4.02 ms @1000). Circles/ellipses retained on
the general path: analytic span coverage would deliberately
change antialiasing vs tessellation (owner decision needed,
not integrated). Strict GPU validation re-run green (20/20
executed). Dashboard small-displacement protocol: 0 blits —
matcher profitability rejects (virtualized command streams
misalign into >viewport damage); reported as actual cause.

KPA-II.4B (completed): exact integer scroll reuse in
production — compositor rounded fills now take the span path
under pure integral translations (root-caused the 7,761 px /
Δ40 shadow discrepancy: transformed fills used DrawPath AA),
and Frame reuses the retained CPU framebuffer via memmove +
exposed-strip partial replay when command sequences match
under a pure integral vertical delta (entering/leaving
repaired through damage, <50 % viewport profitability gate,
custom/layer/backdrop content excluded). Card fixture:
raster 2,487 → 20 µs median on blit frames, total
2,638 → 275 µs, pixel-exact vs fresh full renders over
repeated/reversing scrolls. Dashboard harness deltas
(1040 px) exceed the viewport and stay ineligible: no
integrated gain claimed.

KPA-II.4 (completed, research + isolated prototype): content
vs position identity mapped (paint-key binding + scroll
full-damage are the conservative mechanisms; GPU retained
layers don't cover non-layer cards). Integer scroll-blit
prototype: 0.20 ms vs 2.49 ms full raster, but not
pixel-exact on shadow/layer scenes (7,761 px, Δ≤40) while
plain text is exact; fractional ineligible. Production
integration deferred to a proposed KPA-II.4B (command-class
eligibility or accepted contract change). No production
rendering change in KPA-II.4.

KPA-II.3 (completed, architecture/design): typography
inventory classified per capability, Unicode 15.0.0 data
provenance, bidi/itemization/glyph-run designs, GSUB/GPOS
extension table by lookup type, separate Arabic and Indic
requirements, font-format (TTC/CFF/variable) and color-glyph
architectures, security + conformance strategies, baseline
measurements, and a dependency-ordered KTE.1–KTE.10
sequence (data → itemization → shaping engine → bidi →
Arabic → Indic → line-breaking/editing → formats → color →
acceptance). See `typography-architecture.md`. No production
typography implementation in this increment.

KPA-II.2 (completed, evidence-only — no production change
justified): layout-cache restoration measured (hit layout
@10k wide 3.12 ms: streamed hash ≈12 %, rest necessary
rebind+arrange; miss-pass streamed+fill redundancy ≤3 % by
fused-walk prototype with exact equivalence). Existing
implementation retained; fixture `measure_layout_cache`
permanent in `m082_measure`.

KPA-II.1 (completed): unified frame fingerprint — one
pre-order walk computes layout+paint identities with
independent hashers, preserving legacy hash values exactly
(golden-value tests). Frame reuse overhead: wide-100
83→62 µs, wide-1000 1045→646 µs, wide-10000 12.31→11.70 ms,
deep-1000 1.92→1.89 ms (layout-dominated). Dashboard A/B
parity within variance; no integrated claim.
`layout_hash` remains for layout-only subtree callers.

KPA-II.0 (completed, audit + baseline; see
`kpa2-architecture-audit.md`): architecture map from source,
confirmed problems P1–P8 with evidence, workload matrix
W01–W13 mapped to existing fixtures, reproducible baseline
(pipeline_bench + dashboard at HEAD), capability criteria
for the 9.0–9.5 planning objective, and ranked candidates.
Headline findings: two unconditional full-tree hash walks
per frame before reuse can succeed; `View` is 672 B/node;
paint-key binding forces full execution on any geometry
change with no CPU layer-content cache; fast paths stop at
rects/rounded-rects; the GPU backend is a 9k-line monolith.
Recommended sequence: II.1 runtime/invalidation (single-pass
fingerprint first) → II.2 layout restore measurement →
II.3 typography architecture → II.4 DisplayList/compositor
execution-planning spike → II.5 CPU graphics per-primitive
fast paths → II.6 Vulkan split + sync audit → II.7 memory/
`View` size → II.8 integrated execution → II.9 acceptance.
Typography capabilities and multimedia stay separate tracks;
M10 platform work continues independently. No production
refactoring in KPA-II.0.

## M11 — API Migration & Ecosystem

Goal: consumers migrate without breakage surprises.
Findings: ECO-01 (website truthfulness), ECO-02 (remotes/clean trees —
requires user authorization to create/push), ECO-03 (inventories),
ECO-06 (Length codemod ~109 example sites + Gallery), ECO-08 (examples
coverage for 07E–07H.2 patterns), ECO-09 (version pinning/tags),
ECO-10/11/12 (doc hygiene, preview pipeline tracked + re-rendered).
Entry: M01 shims policy; M03 Length ergonomics.
Exit: cli `new` project, web generator output, all examples, and web
content build/render against the release facade; recorded framework
version/rev in generated metadata.

## M12 — Framework Release Audit

Goal: Developer Preview gate. Full debug + release + Vulkan suites
(non-vacuous per TST-09), bench checksum comparison, device matrix
(physical Android: gallery + one real app per recent phase), platform
checklists from M10 re-run, docs/website truthfulness re-audit
(ECO-01/03 closed), findings register re-scored (any remaining P0/P1
blocks the preview; P2s carry explicit waivers).

## Finding assignment summary

| Phase | Findings |
|---|---|
| M00.1 (done) | REN-01, REN-02, REN-03, REN-04, SEC-01, SEC-02, GST-04, RT-01, RT-02, RT-09, REN-16, TYP-01 (partial) |
| M01 (done) | API-01…06, API-08…18, API-21, API-25, API-26, API-28, API-29, API-31, API-33, API-34, ARQ-03, ECO-04, ECO-05, LAY-19; UI-04/UI-05 decisions (macro in M02) |
| M02 (done) | UI-01…06, ECO-07 (callback and allocator extension in M04.2) |
| M03 (done) | LAY-01, LAY-02, LAY-03, LAY-06, LAY-08, LAY-09, LAY-10, LAY-11, LAY-15, LAY-16, LAY-20 (partial), LAY-21, LAY-22 (decision), API-22, API-27, RT-12, RT-13. LAY-17/18 remain open (perf, M09-gated) |
| M04 | RT-01, RT-02, RT-04…11, RT-15, RT-17…22, ARQ-02, SEC-12 |
| M05 | GST-01…13, RT-14, SEC-10 |
| M06 | REN-01…16, ARQ-01, TYP-01, TYP-02, TYP-03, TYP-05, TYP-06, TYP-13, TYP-16, TYP-17 |
| M07 | API-19, API-20, API-23, API-24, TYP-04, TYP-07, TYP-08, TYP-09, TYP-14, TYP-18, TYP-19, LAY-20 (widget half) |
| M08 | API-07, API-30 |
| M09 | LAY-04, LAY-05, LAY-07, LAY-13, RT-16, API-32, TST-F1…F4, TST-01…07, TST-09, TYP-15, TYP-20 |
| M10 | SEC-01…11, PLA-01…03, TYP-10, TYP-11, TYP-12, A11Y-01…03, TST-08, RT-03 |
| M11 | ECO-01, ECO-02, ECO-03, ECO-06, ECO-08, ECO-09, ECO-10, ECO-11, ECO-12 |
| M12 | Re-audit of all open findings; release gate |

## Risks and unknowns carried into modernization

- REN-04 (present-mode race) and SEC-01 (destroy race) both need device
  stress/ASan-class evidence; budgets should assume they may force
  structural fixes (per-slot buffers; `Arc<HostState>`).
- RT-22 granular rebuild is the largest unknown: the staging path is
  credible, but context capture semantics (blocker 3 in the runtime
  audit) may force `BuildContext` changes that interact with M01.
- ECO-02: two repos have no remote; until that is resolved (requires
  user action), M11 coordination relies on local state only.
- A11Y-01 was closed on 2026-12-23 with TalkBack on a physical Android
  13 device. The engine draws its focus outline.
