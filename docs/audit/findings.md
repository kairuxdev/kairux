# Kairux Framework Audit — Findings Register (Phase M00)

Audit date: HEAD `e9e3f75` (Phase 07H.2) + uncommitted `AGENTS.md` methodology
update. Evidence is by direct source inspection (file:line) across
`lib/src/**`, `platforms/**`, `tests/**`, `benches/**`, plus read-only
inspection of the sibling repositories. No test suites or benchmarks were run
for this audit; compilation was verified (`cargo check --lib`, with and
without `vulkan`). Where a claim could not be settled by inspection alone it
is marked *suspicion* and says what would settle it.

## Severity scale (Phase M00, §16)

- **P0** — critical: corruption, security, crash or grave blocking defect.
- **P1** — major functional defect.
- **P2** — relevant architectural debt or performance problem.
- **P3** — ergonomics, maintenance or consistency problem.
- **P4** — optional improvement.

## Status legend

- **Confirmed** — concrete code path inspected; behaviour follows necessarily.
- **Suspicion** — plausible risk needing a runtime/device reproduction.
- **By-design** — documented intentional limitation or pending-by-design item.

## Summary

| Severity | Count | IDs |
|---|---|---|
| P0 | 1 | SEC-01 |
| P1 | 6 | RT-02, REN-01, REN-02, REN-03, REN-04 (suspicion), TYP-01 |
| P2 | 34 | RT-01, RT-03, RT-04, RT-09, RT-11, LAY-01, LAY-02, LAY-03, LAY-04, LAY-11a, LAY-15, REN-05, REN-06, REN-07, REN-08, REN-09, REN-10, REN-16, TYP-04, TYP-05, TYP-06, TYP-07, TYP-10, TYP-12, TYP-13, SEC-02, SEC-03, SEC-04, SEC-05, API-02, API-09, API-11, API-13, UI-01…05 (grouped), ECO-01, ECO-02, ECO-04, GST-01, GST-02, GST-03, GST-04, TST-08 |
| P3 | ~60 | see register |
| P4 | ~30 | see register |

No P0 was *confirmed by execution*; SEC-01 is confirmed by code path (a
data race whose trigger needs a worker completion during destroy).
REN-04 was a suspicion at audit time; M00.1 confirmed it by construction
(shared upload buffers + single-slot fence wait), elevated it to P0, and
fixed it — see §M00.1 resolutions. The severity counts above describe the
register as audited; resolution status lives in the table's Status column.

## Register (compact)

| ID | Subsystem | Sev | Status | Phase | Title |
|---|---|---|---|---|---|
| ARQ-01 | Architecture | P3 | Confirmed | M06 | `gpu/mod.rs` 8541-line monolith |
| ARQ-02 | Architecture | P3 | **Fixed in M04** (`4b512b3`, 3416→1583 lines) | M04 | `runtime/mod.rs` 3241-line monolith |
| ARQ-03 | Architecture | P3 | **Fixed in M01** (`12b4714`) | M01 | core↔widgets layering inversion |
| RT-01 | Runtime | P2 | **Fixed in M00.1** (`2f0c72c`) | M04 | Pending slot has no epoch; mid-build invalidations erased |
| RT-02 | Runtime | P1 | **Fixed in M00.1** (`2f0c72c`) | M04 | `Signal::set` from worker threads never wakes the host |
| RT-03 | Runtime/Android | P2 | **Fixed in M04.4** (`646d768`, `with_state_mut` epilogue re-requests frames with pending completions; residual destroy-time lifecycle edges remain M10) | M04.4→M10 | Android dropped-wake residual paths |
| RT-04 | Runtime | P2 | **Fixed in M04** (`aff2d15`) | M04 | `TaskHub.controls` entries never removed |
| RT-05 | Runtime | P3 | **Fixed in M04** (`aff2d15`, monotonic ids + eviction) | M04 | `TaskHub.generations` keyed by raw address, never evicted |
| RT-06 | Runtime | P3 | **Fixed in M04** (`aff2d15`) | M04 | Worker/sink panics lose tasks forever |
| RT-07 | Runtime | P3 | **Fixed in M04** (`aff2d15`, bounded pool + shutdown) | M04 | Unbounded thread-per-task, queue and no shutdown |
| RT-08 | Runtime | P3 | **Fixed in M04** (`aff2d15`, delivery coercion) | M04 | Cancel race: last-wins, cancel-after-delivery no-op |
| RT-09 | Runtime | P2 | **Fixed in M00.1** (`38dcf2d`) | M04 | `Repeat::Times(n)` never completes under per-build claim |
| RT-10 | Runtime | P3 | **Fixed in M04** (`1b9ca1e`, coalesced rebuild) | M04 | One PointerDown can rebuild root twice (semantics ×3) |
| RT-11 | Runtime | P2 | **Fixed in M04** (`6c6940e`, per-level hash memoization; paint semantics documented) | M04 | Reconciliation is O(n·m·subtree) and misclassifies paint-only changes |
| RT-12 | Runtime/Layout | P3 | **Fixed in M03** (`dcae87e`) | M03 | LayoutBuilder measures every rebuild; one-shot correction |
| RT-13 | Runtime/Layout | P3 | **Fixed in M03** (`dcae87e`) | M03 | LayoutBuilder measure errors swallowed; dup keys silent |
| RT-14 | Runtime/Gestures | P3 | Risk | M05 | Hover snapshot staleness across suspend/flush |
| RT-15 | Runtime | P3 | **Fixed in M04** (`aff2d15`, monotonic cell id) | M04 | `observe_computed` uses handle address as identity |
| RT-16 | Runtime/Tools | P3 | Confirmed | M09 | Live-patch registries grow unbounded, re-applied O(n·tree) |
| RT-17 | Runtime | P4 | **Fixed in M04** (`1b9ca1e`, staged commits) | M04 | Multi-pass rebuild commits pass 1 on later failure; `retained_states` always 0 |
| RT-18 | Runtime | P4 | **Fixed in M04** (`6c6940e`) | M04 | Resume/coalescing outcome inaccuracies |
| RT-19 | Runtime | P4 | **Fixed in M04** (`aff2d15`) | M04 | Poisoned pending mutex silently drops invalidations |
| RT-20 | Runtime | P4 | **Fixed in M04** (`6c6940e`) | M04 | Focus restore consumed when target absent; dup button destinations |
| RT-21 | Runtime | P4 | **Fixed in M04** (`aff2d15`, documented + debug reentrancy guards) | M04 | User closures run under Signal/Computed locks |
| RT-22 | Runtime | P3 | **Fixed in M04.3** (ADR-008, `40aa23d`; explicit retained boundaries, recorded root fallback for focus/LayoutBuilder/virtual-window boundaries) | M04.3 | No granular rebuild (07E deferred) |
| LAY-01 | Layout | P2 | **Fixed in M03** (`f616144`) | M03 | Minimum constraints never propagated |
| LAY-02 | Layout | P2 | **Fixed in M03** (`f616144`) | M03 | Width-0 sentinel conflates unbounded with zero |
| LAY-03 | Layout | P2 | **Fixed in M03** (`f616144` + `dcae87e` inspector-vs-constraints) | M03 | Height effectively unbounded outside Box/SafeArea |
| LAY-04 | Layout/Debug | P2 | **Fixed in M03** (`dcae87e`) | M09 | Inspector compares allocated (grown) rect, not constraints |
| LAY-05 | Layout/Debug | P3 | Documented limitation in M03 (inspector left/top narrow; M09 may refine) | M09 | Left/Top attribution narrow, mostly dead |
| LAY-06 | Layout | P3 | **Fixed in M03** (`dcae87e`) | M03 | Positioned/overlay exemption inconsistent at Stack level |
| LAY-07 | Layout | P3 | **Fixed in M03** (`dcae87e`) | M09 | Zero-height Scroll renders nothing silently |
| LAY-08 | Layout | P3 | **Fixed in M03** (`f616144`) | M03 | Scroll measure discards `content_max_width` cap |
| LAY-09 | Layout | P2 | **Fixed in M03** (`f616144`: vertical re-measure + min-respecting shares; grow-only documented) | M03 | Flex is grow-only; vertical has no re-measure |
| LAY-10 | Layout | P3 | Documented/pinned in M03 (layout-contract intrinsic matrix) | M03 | Intrinsic probe diverges structurally from bounded measure |
| LAY-11 | Layout | P2 | **Fixed in M03** (`f616144`) | M03 | Layout-cache key defects (safe quantization, mins, font generation) |
| LAY-13 | Layout | P3 | **Fixed in M03** (`dcae87e`) | M09 | Reveal probe bypasses sized measure |
| LAY-14 | Layout | P1 | Confirmed | M06 | = REN-01 (image opacity); duplicate report merged there |
| LAY-15 | Layout | P2 | **Fixed in M03** (`dcae87e`) for text; **CustomPaint rect parameter completed in M06.2** (`PaintSink::local_bounds`, ADR-T7) | M03→M06.2 | Paint re-derives sizes invisible to inspector |
| LAY-16 | Layout | P3 | **Fixed in M03** (`56c2b93`) | M03 | VirtualList height is build-time field, not constraint-driven |
| LAY-17 | Layout | P4 | Confirmed | M03 | Quadratic subtree hashing per measure |
| LAY-18 | Layout | P4 | Confirmed | M03 | Per-node/per-frame layout allocations |
| LAY-19 | Layout/API | P3 | **Fixed in M01** (debug assert, `efb08eb`) | M01 | `content_max_width` no-op off Scroll |
| LAY-20 | Layout | P3 | Partially addressed in M03 (engine contract verified; Scaffold/AppBar options M07) | M03 | SafeArea host-default footguns (Scaffold/AppBar/overlay) |
| LAY-21 | Layout | P3 | Documented in M03 (constrained.rs + layout-contract ADR-L7) | M03 | Box min wins over explicit; explicit size is content-box |
| LAY-22 | Layout | P4 | Decided in M03: Grid not implemented (documented non-goal + sketch) | M03 | No Grid; dead/duplicate constraint helpers and size APIs |
| REN-01 | Rendering | P1 | **Fixed in M00.1** (`a770d23`) | M06 | Image opacity in no fingerprint → stale reused frame |
| REN-02 | Rendering | P1 | **Fixed in M00.1** (`a770d23`) | M06 | `hash_commands` omits Paint fields → retained-layer false hits |
| REN-03 | Rendering | P1 | **Fixed in M00.1** (`1a55cf3`, propagation; recovery partial); recovery classes formalized in M06.1 (ADR-P5: recreate/surface-recreate/deferred-fallback/fatal-explicit) | M06 | GPU execute/finish swallow all errors; no device-lost path |
| REN-04 | Rendering | **P0** | **Confirmed by construction; fixed in M00.1** (`1a55cf3`); discipline preserved and re-verified in M06.1 (ADR-P4) | M06 | Present-mode shared buffers race the other frame slot |
| REN-05 | Rendering | P2 | **Fixed in M06.2** (CPU text/images test rotated clips per pixel via inverse mapping; regression test `cpu_text_respects_rotated_clip_exactly`) | M06.2 | CPU text ignores exact transformed-clip test |
| REN-06 | Rendering | P2 | Partially resolved in M06.3 (bounded retention + composition-free reuse); owned clone removed in KPA-06A (accounting scalars only; segment replay remains future work) | M06 | Retained OwnedDrawCommand is write-only, byte-uncapped |
| REN-07 | Rendering | P2 | Partially resolved in M06.3 (CPU bounds filtering + honest counters; GPU recording still full) | M06 | "Partial" does not skip execution; metric hides it |
| REN-08 | Rendering | P2 | Partially resolved in M06.4 (aggregate admission bound; tiled binning deferred with measurements) | M06 | Vector coverage has no aggregate SSBO bound or binning |
| REN-09 | Rendering | P2 | **Fixed in M06.4** (exhaustion propagates; Auto→CPU, strict→error) | M06 | Pool exhaustion silently drops layers; strict check is estimator |
| REN-10 | Rendering | P2 | Partially resolved in M06.4 (CPU region snapshot; GPU present copy full by design) | M06 | Backdrop/snapshot copies are full-frame, not region-sized |
| REN-11 | Rendering | P3 | Partially resolved in M06.4 (pending/retired bytes reported per subsystem; aggregate remains a documented ceiling, not driver residency) | M06 | Aggregate GPU budget reporting-only; retired bytes uncounted |
| REN-12 | Rendering | P3 | **Fixed in M06.5** (oversize aborts before packing; Auto→CPU, strict→error) | M06 | Oversized glyphs silently dropped; atlas flush thrash |
| REN-13 | Rendering | P3 | Confirmed | M06 | Dead code, duplicated command scans, stale docs, env gate |
| REN-14 | Rendering | P3 | **Fixed in M06.3** (margin cap raised with saturating math; device-space bounds; σ=120 test) | M06 | Damage bounds can under-cover large effects/overflow |
| REN-15 | Rendering | P3 | By-design | M06 | CPU approximations and cross-backend parity tolerances |
| REN-16 | Rendering | P2 | **Fixed in M00.1** (`98377c4`) | M06 | CPU layer nesting has no depth cap (GPU caps at 8) |
| REN-17 | Rendering | P2 | **Fixed in M06.6** (blurred silhouette layer; translation keeps analytic path) | M06 | Transformed elevation shadow renders as a hard-edged halo (blur dropped) |
| REN-18 | Rendering | P2 | **Fixed in M06.6** (frame+3 drain in `prepare_glyphs`) | M06 | Retired glyph-atlas pages never destroyed; atlas memory grows per flush |
| REN-19 | Rendering | P3 | **Fixed in M06.6** (offset change invalidates persistent target) | M06 | `set_present_offset` leaves stale persistent placement |
| RT-23 | Runtime/Android | P2 | **Fixed in M06.6** (bounded vsync re-arm after tick errors) | M06 | `on_frame` tick error permanently stops the vsync chain |
| RT-24 | Runtime/Android | P2 | **Fixed in M06.6** (suspended resize merges Rebuild; resume rebuilds pending root) | M06 | Resize while suspended presents the pre-resize root at the new size |
| RT-25 | Runtime/Linux | P3 | Confirmed logic, documented limitation (M06.7 review; exceptional triggers) | M10 | X11 `select` fd>=1024 spin/missed wake; overdue-grid spin for no-change periodic apps |
| RT-26 | Runtime/Android | P3 | Suspicion (driver/OS-sequence dependent; no reproduction in M06.7) | M10 | `attach_native` ignores a new window while a swapchain exists |
| TYP-21 | Typography | P2 | **Fixed in M06.7** (discovery wired at launch sites); lazy resolution + coverage indexing in KPA-04B | M06 | System font discovery exists but no host/runtime ever called it; fallback chain empty in real apps |
| TYP-01 | Typography | P1 | **Fixed in M06.5** (ordered cross-font fallback chain + `.notdef` endpoint) | M06 | Missing glyph hard-fails whole frame; no `.notdef`/fallback |
| TYP-02 | Typography | P2 | Partially resolved: GSUB, GPOS mark attachment, Arabic and Devanagari work; other Indic scripts only on user request | M06 | No shaping engine (GSUB absent) |
| TYP-03 | Typography | P3 | **Fixed in M06.5** (per-font pair cache in ParsedFont) | M06 | Kerning subset rescanned per pair |
| TYP-04 | Editing | P2 | **Fixed in M06.5** (UAX #29 grapheme movement/deletion, Unicode 15.0) | M07 | Scalar-only cursor movement (no UAX #29) |
| TYP-05 | Typography | P2 | Partially resolved in M06.5 (UAX #14 subset: hyphen/solidus breaks, closing-punctuation guard) | M06 | Line breaking is whitespace-run wrap, not UAX #14 |
| TYP-06 | Typography | P2 | By-design absent | M06 | No bidi/RTL |
| TYP-07 | Controls | P2 | Confirmed limitation | M07 | TextField single-line; 06E line nav unwired |
| TYP-08 | Editing | P3 | Confirmed (latent) | M07 | `MultilineTextGeometry::from_layout_result` offset bug |
| TYP-09 | Controls | P3 | Confirmed | M07 | IME/semantics insertions bypass sanitisation; C1 shift |
| TYP-10 | Platform IME | P2 | Confirmed gap | M10 | Android IME gets no cursor geometry |
| TYP-11 | Platform IME | P3 | Confirmed gap | M10 | Composing text indistinguishable on Android |
| TYP-12 | Platform IME | P2 | Confirmed gap | M10 | Linux XIM commit-only, no spot/preedit |
| TYP-13 | Typography | P2 | Resolved (collections 2026-12-19, CFF, CFF2 and `gvar` 2026-12-24) | M06 | None in the audited formats |
| TYP-14 | Typography | P3 | Confirmed mismatch | M07 | 5 embedded faces vs 9 weights; 54 files unused |
| TYP-15 | Typography | P3 | Confirmed gap | M09 | Parser robust by inspection, zero malformed-input tests |
| TYP-16 | Typography | P3 | By-design divergence | M06 | Hinting off by default; gamma differs in layers |
| TYP-17 | Typography | P3 | Confirmed risks; KPA-00 measured (warm cache-fast, cold duplication remains) | M06 | O(n·scan) layout hot paths; cliff-edged caches |
| TYP-18 | Editing | P4 | Confirmed | M07 | Density footguns in geometry helpers |
| TYP-19 | Controls | P4 | Confirmed | M07 | `Text::align` without wrap is a no-op |
| TYP-20 | Tests | P3 | Confirmed gaps | M09 | Typography test-shape gaps (stub suite, manual visual) |
| SEC-01 | Android FFI | **P0** | **Fixed in M00.1** (`fe4aca5`) | M10 | Destroy races worker wake → use-after-free |
| SEC-02 | Android FFI | P2 | **Fixed in M00.1** (`fe4aca5`) | M10 | Dangling `HOST_STATE` on install-failure path |
| SEC-03 | JNI | P2 | **Fixed in M06.9A** (`722eef2`) | M10 | JNI exceptions never checked |
| SEC-04 | JNI | P2 | **Fixed in M06.9A** (`722eef2`) | M10 | Panics unwind across JNI entries |
| SEC-05 | Engine API | P2 | **Fixed in M06.9A** (`722eef2`) | M10 | Safe `NativeSurface` exposes raw pointers to GPU |
| SEC-06 | Vulkan | P3 | **Fixed in M06.9A** (`722eef2`) | M10 | `GpuBuffer::Drop` frees mapped memory |
| SEC-07 | Vulkan | P3 | **Partially fixed** (detection + Auto CPU fallback; no in-place recreation) | M10 | No device-lost recovery (with REN-03) |
| SEC-08 | Linux/Vulkan | P3 | **Fixed in M06.9A** (`722eef2`) | M10 | X11 display closed before surface detach |
| SEC-09 | X11 | P3 | **Fixed in M06.9A** (`722eef2`) | M10 | No X error handlers / no XInitThreads |
| SEC-10 | Android input | P3 | Potential | M05 | Secondary POINTER_UP can end primary tap early |
| SEC-11 | Vulkan WSI | P4 | Potential | M10 | Unchecked enumeration results (panic-class only) |
| SEC-12 | Runtime | P4 | **Fixed in M04** (`aff2d15`, Weak sink capture) | M04 | `spawn_into` sink forms Arc self-cycle |
| PLA-01 | Platforms | P3 | Confirmed gap | M10 | Windows/macOS: no tick/wake/keyboard/wheel/resize |
| PLA-02 | Windows | P4 | Deferred with justification (no Windows hardware validation available) | M10 | Bitmap-in-window-property lifetime by ordering |
| PLA-03 | macOS | P4 | **Fixed in M06.9A** (`722eef2`) | M10 | `Object::own` leaks alloc ref on init failure |
| API-01 | Public API | P3 | Documented in M01 (builders canonical; functional fns retained compat) | M01 | Functional vs builder duality at root |
| API-02 | Public API | P2 | **Fixed in M01** (`fb485d0`) | M01 | `run_app` name overload, different signatures |
| API-03 | Public API | P4 | **Fixed in M01** (`fb485d0`) | M01 | `pick` renamed `pick_size_class`; name unreachable |
| API-04 | Public API | P4 | Documented in M01 (spec §9) | M01 | Four flex entry names, two semantics |
| API-05 | Public API | P3 | Partially fixed in M01 (`fb485d0`): `Text` root-exported; fn trio retained compat | M01 | Four Text entry points; `Text` builder not at root |
| API-06 | Public API | P4 | **Fixed in M01** (`fb485d0`) | M01 | `spacing()` vs `gap()` naming split |
| API-07 | Public API | P3 | Resolved vocab. in M08.1 | M08.3 (removal) | Four transition concepts at root |
| API-08 | Public API | P4 | Documented in M01 (spec §9) | M01 | Case-only and State-vocabulary collisions |
| API-09 | Public API | P2 | **Fixed in M01** (`fb485d0`) | M01 | `Application`/`AppConfig` (and more) not at root |
| API-10 | Public API | P4 | **Fixed in M01** (doc redistribution) | M01 | Stacked doc blocks misattribute trait hooks |
| API-11 | Public API | P2 | **Fixed in M01** (`fb485d0`) | M01 | No single root launch entry (with API-02) |
| API-12 | Public API | P3 | **Fixed in M01** (`fb485d0`) | M01 | `AppConfig` has no programmatic size/title constructor |
| API-13 | Public API | P2 | **Fixed in M01** (`2c2ddbb`, ADR-001) | M01 | Stateful widgets' `build(ctx)` not composable via `child()` |
| API-14 | Public API | P3 | Resolved by convention in M01 (ADR-001) | M01 | Two different `build_with_context` mutabilities |
| API-15 | Public API | P3 | Documented in M01 (spec §4); semantics unchanged by design | M01 | `child()` append vs replace semantics by widget |
| API-16 | Public API | P3 | **Fixed in M01** (`2c2ddbb`) | M01 | Some children accept `View` only, not `impl Widget` |
| API-17 | Public API | P3 | Documented in M01 (slot glossary, spec §4) | M01 | Slot naming chaos (`label` two types; title/helper/… ) |
| API-18 | Public API | P4 | Documented in M01 (spec §4) | M01 | `From` vs `Widget` paths undocumented |
| API-19 | Controls | P3 | Confirmed | M07 | Animated widgets hand-duplicate a modifier subset |
| API-20 | Controls | P3 | Confirmed | M07 | `themed()` same name, incompatible signatures |
| API-21 | Public API | P3 | Documented in M01 (ADR-002); constructors unchanged by design | M01 | Identity args positional vs optional `.id()` inconsistent |
| API-22 | Types | P3 | **Fixed in M03** (`e034c05` Length + conversions; padding stays whole-px by design ADR-L3) | M03 | Length split: `usize` px vs `f32` metrics |
| API-23 | Design tokens | P4 | Confirmed | M07 | Token structs mix `f32`/`usize` units |
| API-24 | Design system | P3 | Confirmed | M07 | `Color` vs `ColorA` split in widget APIs |
| API-25 | Public API | P3 | `Hash` in M01 (`12b4714`); bounded callback allocator in M04.2 (ADR-007); manual IDs remain explicit | M01→M04.2 | `ButtonId` lacks `Hash`; all ids hand-allocated |
| API-26 | Public API | P4 | Documented intentional in M01 (spec §9) | M01 | Hand-rolled bitflags pattern |
| API-27 | Types | P3 | **Fixed in M03** (`e034c05` Length-based setters; SizedBox exact documented exception) | M03 | "None = intrinsic" expressed three ways |
| API-28 | Public API | P4 | Documented in M01 (spec §9) | M01 | Bool setters vs argless opt-ins mixed |
| API-29 | Public API | P3 | **Fixed in M01** (`fb485d0` root completed + `debug` tier) | M01 | Diagnostics half in/half out of root facade |
| API-30 | Legacy | P3 | Resolved in M08.3 | M08.3 | `motion::Transition` superseded, still exported/used |
| API-31 | Legacy | P3 | Deprecated-by-documentation in M01; attribute/removal M08 | M01 | `state::State<T>` coexists with StateStore system |
| API-32 | Legacy/tools | P3 | Confirmed | M09 | `live_layout` public dev subsystem, no root items |
| API-33 | Public API | P3 | Deferred (documented; removal needs M11 launcher renegotiation) | M01 | Demo/example code (`component_gallery`, Counter) in facade |
| API-34 | Public API | P4 | Documented in M01 (spec §2); unification deferred | M01 | `render_app` third divergent launch path |
| UI-01 | ui! | P2 | **Fixed in M02** (`Button::on_click` const-id routing in `ui!`) | M02 | No `Button::on_click` exists (id routing or bindings) |
| UI-02 | ui! | P2 | **Fixed for contextual button clicks in M04.2** (ADR-007, owned callbacks without synthesized state) | M04.2 | Bindings need pre-claimed state; closures `'static+Send` |
| UI-03 | ui! | P2 | **Fixed in M02** (ID routing); extended to contextual callbacks in M04.2 | M02→M04.2 | Sketch `on_click: CONST` maps only to App-level routing |
| UI-04 | ui! | P2 | **Fixed in M01** (`2c2ddbb`, ADR-001); `ui!(ctx; …)` form in M02 | M01→M02 | `Widget` has no ctx; stateful widgets not composable |
| UI-05 | ui! | P2 | **Enforced** (ADR-002, ADR-006/007); explicit component scopes and bounded event sites in M04.2 | M01→M04.2 | Identity policy forbids auto-derived hierarchy keys |
| UI-06 | ui! | P3 | **Decided in M02**: std-only `proc_macro` parser in `kairux-macros` (zero deps) | M02 | Zero-dep std-only proc-macro limits diagnostics |
| GST-01 | Gestures | P2 | **Fixed** (M05.2 recognizers + M05.3 fling/ballistic physics under ADR-019; device-validated drag/fling on Android) | M05.3 | No recognizers (tap timing/long-press/pinch/multitouch/fling) |
| GST-02 | Gestures | P2 | **Fixed in M05.1** (`3a0547e`, normalized envelope: PointerId/device/time_us/modifiers on every pointer event) | M05.1 | Pointer envelope lacks id/device/time |
| GST-03 | Gestures | P2 | **Fixed in M05.1/M05.3** (runtime arena; Android/Linux translate only; horizontal wheel normalized in M05.3 — Linux buttons 6/7 + Shift swap, Android `ACTION_SCROLL`; per-notch magnitude host-defined, GST-12) | M05.1→M05.3 | Drag-scroll/wheel parity is single-host |
| GST-04 | Gestures | P2 | **Fixed in M00.1** (`6282d01`) | M05 | Nested scroll: remainder discarded; doc contradicted code |
| GST-05 | Gestures | P3 | **Fixed in M05.1** (wheel takeover clears capture session and rejects tap/drag participants) | M05.1 | Scroll/resize clear press bypassing session cleanup |
| GST-06 | Gestures | P3 | **Resolved in M05.4** (ADR-022: one runtime clock advanced by dispatch/tick/flush; hover age, tooltip waits and snapshots read only it; gesture deadlines keep the separate ADR-016 anchor domain; tooltip announces once and rests with `frame_wait == None`, tested) | M05.4 | `hover_age` two-clocks staleness |
| GST-07 | Gestures | P4 | By-design | M05 | Slider press does not focus (opposite of TextField) |
| GST-08 | Gestures | P3 | **Decided in M05.1, strengthened in M05.4**: vertical-dominant drags losable to scroll (ADR-012/014); provisional Down no longer commits in Slider/TextField, arena loss delivers `PointerPhase::Cancel` and restores pre-press state (ADR-023, tested) | M05.1→M05.4 | Capture monopolizes vertical drag; no scroll escape |
| GST-09 | Gestures | P4 | Confirmed | M05 | Hover device fidelity (hard-coded Mouse leave; eraser merged) |
| GST-10 | Gestures | P3 | **Fixed in M05.1** (Linux sends PointerMove while pressed; runtime ignores hover during any active contact) | M05.1 | Linux held-drag emits Hover while pressed |
| GST-11 | Gestures | P3 | **Partially addressed in M06.2** (transformed hit testing via inverse mapping is exact for rotated/scaled subtrees; base shapes remain rectangular — no rounded/shape hits) | M06.2 | Hit shape is rectangle-only |
| GST-12 | Gestures | P3 | **Partially addressed in M05.3** (wheel deltas are logical px in the runtime envelope with `horizontal_delta`; Linux buttons 6/7 and Shift axis-swap, Android `ACTION_SCROLL`; per-notch magnitude remains host-defined) | M05 | Wheel units host-defined; no smooth scrolling |
| GST-13 | Gestures | P3 | Confirmed behaviour — **retained as documented policy in M05.3** (compositor write-back clamp unchanged; logical position never exceeds the current range) | M05 | Scroll offset clamping on shrink is lossy |
| GST-14 | Gestures | P3 | **Policy defined in M05.1** (ADR-013: explicit documented migration, no `non_exhaustive`; editor-codigo migration recorded for M11); applied again in M05.4 for `PointerPhase::Cancel` (ADR-023, `api-migration.md`) | M05.1→M11 | Public event/gesture enums break downstream exhaustive matches when variants are added (registered at M04 baseline) |
| TST-F1 | Tests | P3 | **Fixed in M04** (grid anchored after real render) | M09 | Pacing test anchors synthetic grid to real render |
| TST-F2 | Tests | P3 | Confirmed fragile | M09 | Reactive async tests sleep-poll real threads |
| TST-F3 | Tests | P4 | Confirmed fragility (low) | M09 | Synthetic ticks anchored at real `Instant::now()` |
| TST-F4 | Tests | P4 | Confirmed fragility (low) | M09 | Gallery perf-lab real-clock tick loop |
| TST-01 | Tests | P4 | Confirmed redundancy | M09 | Dispatcher regression asserted twice |
| TST-02 | Tests | P4 | Confirmed redundancy | M09 | Theme-restore trio overlaps |
| TST-03 | Tests | P4 | Confirmed redundancy | M09 | Trivial-defaults cluster (~8 tests) |
| TST-04 | Tests | P3 | Confirmed redundancy | M09 | Typography variant matrices near-duplicated (128 units) |
| TST-05 | Tests | P3 | Confirmed redundancy | M09 | Builder≡functional equivalence repeated in 4 suites |
| TST-06 | Tests | P3 | Confirmed | M09 | `tests/typography/main.rs` empty stub; `visual.rs` assert-free |
| TST-07 | Tests | P3 | Confirmed | M09 | Bench is print-only; no thresholds/checksum gating |
| TST-08 | Tests | P2 | Confirmed gap | M10 | Zero host-loop tests (X11/Win/macOS/Android activity/JNI) |
| TST-09 | Tests | P3 | Confirmed risk | M09 | GPU suite vacuous-passes without Vulkan |
| ECO-01 | Ecosystem | P2 | Confirmed | M11 | Website stale by 07G+07H.2 (roadmap stops at 07F) |
| ECO-02 | Ecosystem | P2 | Confirmed | M11 | Web/examples have no git remote; web worktree 32 entries dirty |
| ECO-03 | Ecosystem | P3 | Confirmed | M11 | Example inventories stale in web + examples README |
| ECO-04 | Ecosystem | P2 | Partially fixed in M01 (compat shims); template migration M11 | M01 | Template shape mirrored ×3 (cli, web JS, examples) |
| ECO-05 | Ecosystem | P3 | Preserved in M01 (contract frozen, see api-migration.md) | M01 | CLI coupled only to `live_layout` — small but load-bearing |
| ECO-06 | Ecosystem | P3 | Confirmed | M11 | `Length` migration touches ~109 example + 200+ Gallery sites |
| ECO-07 | Ecosystem | P3 | **Resolved in M02** (additive-only decision kept; templates untouched) | M02 | `ui!` impact binary: additive = free, replacement = rewrite |
| ECO-08 | Ecosystem | P3 | Confirmed | M11 | No example exercises 07E/07F/07G/07H.2 APIs |
| ECO-09 | Ecosystem | P3 | Confirmed (re-registered at M04 baseline) | M11 | No version pinning anywhere; fictional `0.1.0` in generated metadata |
| ECO-10 | Ecosystem | P4 | Confirmed | M11 | Discord header doc lags its 07D code |
| ECO-11 | Ecosystem | P4 | Confirmed | M11 | Web widget-previews pipeline untracked, goes stale silently |
| ECO-12 | Ecosystem | P4 | Confirmed | M11 | Dirty READMEs are translation-only |
| ECO-13 | Ecosystem | P3 | Confirmed | M11 | Web-generated projects carry a placeholder SDK path and fail `cargo metadata` until edited (registered at M04 baseline) |
| ECO-14 | Ecosystem | P3 | Confirmed | M11 | Generated projects are not validated (`cargo metadata` + `cargo check`) in the generation pipeline (registered at M04 baseline) |
| ECO-15 | Ecosystem | P3 | Confirmed | M11 | Legacy Spanish content in framework source/docs to normalize to English (registered at M04 baseline) |
| A11Y-01 | Accessibility | P3 | Fixed | M10 | TalkBack spoken validation never exercised (service absent on ROM) |
| A11Y-02 | Accessibility | P3 | By-design absent | M10 | No AT-SPI bridge on Linux (internal tree only) |
| A11Y-03 | Accessibility | P3 | Fixed | M10 | Flat hierarchy, no structural-change events, ScrollTo unsupported |

Historical, fixed during 07H.2 (recorded for completeness, not open):
- H-01 Layout-cache Column/Row hash collision → fixed by mixing the flow axis in
  `layout_hash`/`paint_hash` (`core/view.rs`). 
- H-02 Gallery page overflow from unwrapped status text + measure-at-density-1
  → fixed by wrapping, TextField clamp, density-threaded measure (Phase 07G
  redesign commit `e1ac9a9`).
- H-03 07E dispatcher double-rebuild regression → fixed by compare-and-downgrade
  (`runtime/mod.rs:2593-2606`); regression tests in `tests/runtime.rs` and
  `tests/interaction.rs` (see TST-01).

## Detailed entries

### Architecture

**ARQ-01 — `gpu/mod.rs` is an 8541-line monolith (P3, confirmed, M06).**
Location: `lib/src/engine/backend/gpu/mod.rs`. Evidence: `wc -l` = 8541;
`record_into` ≈1400 lines, `prepare_masks` ≈760; planner, caches, present,
vector and effects orchestration in one file, with clip-stack interpretation
duplicated in ≥4 places (REN-13). Impact: review cost, merge friction,
duplicated logic drift. Proposal: split by existing submodules (composition
already separate) without behaviour change. Acceptance: file < ~2500 lines,
no public API change, GPU suite green on a Vulkan host.

**ARQ-02 — `runtime/mod.rs` is a 3241-line monolith (P3, confirmed, M04).**
Location: `lib/src/runtime/mod.rs`. It owns the app cycle, dispatch, rebuild
passes, viewport/insets, diagnostics snapshot (~150 fields inline),
pointer/keyboard/semantics dispatch. Impact: every runtime change touches
one file; diagnostics construction prefers quantity over structure.
Proposal: extract diagnostics snapshot builder and pointer/keyboard dispatch
sections into sibling modules behind the same `Runtime` impl. Acceptance:
`runtime/mod.rs` < ~1800 lines, suites green.

**ARQ-03 — core↔widgets layering inversion (P3, confirmed, M01).**
Evidence: `core/view.rs` stores `crate::widgets::SemanticsDesc` and
`crate::widgets::WidgetKey` (layout-builder marker); `engine/layout.rs` takes
`crate::widgets::WindowInsets`; `engine/compositor.rs` emits
`crate::widgets::SemanticsNode`. Core therefore depends on widgets while
widgets build on core. Impact: any M01 module reshuffle must touch all three;
cycle risk if either side grows. Proposal: move `SemanticsDesc`-level types
and `WindowInsets` to `core` (or a `host` types module) in M01, keep widgets
as the only consumer-facing layer. Acceptance: `grep crate::widgets` in
`core/` returns zero; suites green.

### Runtime

**RT-01 — Pending slot has no epoch (P2, confirmed, M04).**
Location: `runtime/mod.rs:1399-1404` (`flush_inner` unconditional
`clear_pending`), `:2593-2606` downgrade, `:1089-1099` merge/clear.
Cause: single rank slot cannot distinguish invalidation satisfied by this
build from one raised during/after it. Evidence: `Signal::set` mid-build or
a worker completion during render is erased → stale UI until an unrelated
event. Proposal: generation counter snapshot at build start; only clear if
unchanged. Acceptance: mid-build signal-set test renders updated value on
next flush with no external invalidation.

**RT-02 — `Signal::set` from non-UI threads never wakes host (P1, confirmed, M04).**
Location: `widgets/state.rs:1494-1520` (notifier only merges pending),
`widgets/reactive.rs:137-158` (`notify` never touches hub wake),
`platforms/linux/mod.rs:367-368` (blocks in `select` when `frame_wait==None`).
Impact: documented "set from any thread schedules exactly one rebuild"
stalls silently at idle; only unrelated input recovers it. Proposal:
notifier also invokes hub wake (store wake Arc beside pending in
`BuildShared`). Acceptance: idle-runtime worker `signal.set` presents new
value with no other events (Linux loop + Android frame request).

**RT-03 — Android try_lock dropped-wake residual paths (P2, suspicion, M10).**
Location: `platforms/android/host/src/jni_bridge.rs:322-331`,
`:258-265`; mitigations verified (`activity.rs:213-220,323-345`,
`runtime/mod.rs:1452-1454`). Risk: completions landing during a non-frame
JNI entry (poll/IME snapshot/pause) drop the wake with no re-request.
Proposal: epilogue in `with_state_mut` re-requests frame when
`hub.has_pending()`. Acceptance: completion during a held-lock non-frame
entry still produces a frame.
Resolution (M04.4): epilogue implemented in `646d768` with
window/active guards mirroring `HostState::request_frame`; physical
device validation showed worker completions arriving without further
input. Destroy-time lifecycle races beyond the dropped wake remain
assigned to M10.

**RT-04 — `TaskHub.controls` never cleaned (P2, confirmed, M04).**
Location: `runtime/async_task.rs:257-261` insert; only `sinks` removed at
`:227-232`. Impact: unbounded growth per task ever spawned. Proposal:
remove control at delivery/cancel paths. Acceptance: spawn+deliver N tasks
leaves `controls` empty (internal test).

**RT-05 — `generations` keyed by raw Arc address, never evicted (P3, confirmed, M04).**
Location: `async_task.rs:112,191-200`; `widgets/reactive.rs:88-90`.
Impact: entry per signal address ever used; correctness relies on sink
holding the cell alive. Fix: monotonic cell id + eviction on last delivery.

**RT-06 — Worker/sink panics lose tasks (P3, confirmed, M04).**
Location: `async_task.rs:269-295` (uncaught worker), `:226-236` (sink panic
drops remaining completions). Impact: panicking work leaves handle `Loading`
forever. Fix: `catch_unwind` → enqueue `Error`; per-sink isolation in
`deliver_all`. Acceptance: panicking work + following completions both deliver.

**RT-07 — Unbounded threads/queue, no shutdown (P3, by-design risk, M04).**
Location: `async_task.rs:267-269,182-189`; `mod.rs:1063-1075` terminate
never touches hub; no `Runtime` Drop join. Impact: suspended app accumulates
completions; thread exhaustion possible. Fix: bounded pool/caps, terminate
cancels tokens. Acceptance: 10k spawns do not create 10k threads.

**RT-08 — Cancel race semantics (P3, suspicion, M04).**
Location: `async_task.rs:271-293,394-401,427-432,233-239`. Double completion
is last-wins by queue order; cancel-after-delivery leaves `Success` while
`is_cancelled()==true`. Fix: coerce kind via control flag at delivery.
Acceptance: cancel-before-drain always ends `Cancelled`.

**RT-09 — `Repeat::Times(n)` never completes when claimed per build (P2, confirmed, M04).**
Location: `widgets/state.rs:1571,1577` (`configure` per claim),
`widgets/animation.rs:296-302` (unconditional `cycles_left` reset),
`:438-448` wrap check. Impact: `Times(n)` behaves as infinite Loop for
ctx-claimed controllers. Fix: reset cycle count only when repeat spec
actually changes. Acceptance: `Times(2)` reaches `Completed` under per-frame
rebuilds.

**RT-10 — One PointerDown can rebuild twice; semantics activation ×3 (P3, confirmed, M04).**
Location: `runtime/mod.rs:2716-2734`. Fix: coalesce rebuilds within one
dispatch. Acceptance: counting build invocations = 1 per PointerDown.

**RT-11 — Reconciliation costs more than it measures (P2 perf, confirmed, M04).**
Location: `runtime/history.rs:349-458`, called `runtime/mod.rs:1861-1865`
every pass; result never reuses the old subtree. Hashes both trees per node,
quadratic child-pair matching in stacks; paint-only edits count "unchanged"
(layout hash excludes paint/button/id fields; SafeArea children not recursed).
Fix: memoize hashes per pass or gate behind profiling flag. Acceptance:
unchanged 1k-node tree reconcile is ~O(n).

**RT-12 — LayoutBuilder measures every rebuild; one-shot correction (P3, confirmed, M03).**
Location: `runtime/mod.rs:1898-1906`, startup duplicate `:730-745`;
doc claim in `widgets/layout_builder.rs:19-22` ("no extra pass") is true for
builds, false for measures. Oscillation (allotment depends on corrected
layout) renders silently with stale allotment. Fix: iterate to stable or cap
with unconverged diagnostic; skip measure when size+tree unchanged.
Acceptance: oscillating fixture converges or reports unconverged.

**RT-13 — LayoutBuilder errors swallowed, dup keys silent, stale keys kept (P3, confirmed/risk, M03).**
Location: `engine/frame.rs:649-653` (error → empty map), `state.rs:1310-1314`
dedup, `frame.rs:437-438` last-wins. Fix: surface measure error as build
diagnostic; duplicate key = build error; prune map to claimed keys.

**RT-14 — Hover snapshot staleness (P3, risk, M05).**
Location: `runtime/mod.rs:1022-1030` (pause doesn't clear hover),
`:1802-1805` (`now_hint` age), `:2698-2702` direct-API stamp. Impact:
tooltip can fire on resume for a pointer no longer over the window.
Fix: pause clears hover; stamp clock in flush/rebuild. Acceptance:
suspend→resume shows no tooltip until fresh delay elapses.

**RT-15 — `observe_computed` identity is handle address (P3, confirmed narrow, M04).**
Location: `widgets/state.rs:1548` vs correct cell pointer in
`widgets/reactive.rs:88-90`. Temporary computeds at reused stack slots
collide → never subscribed. Fix: `Computed::identity()` from Arc inner.

**RT-16 — Live-patch registries unbounded (P3, confirmed, M09).**
Location: `runtime/mod.rs:313-314,1346-1370,1867-1876`. Fix: prune absent
targets after K builds. Acceptance: removed-region patches dropped.

**RT-17 — Multi-pass partial commit; `retained_states` always 0 (P4, confirmed, M04).**
Location: `runtime/mod.rs:1834-1835` (store taken before snapshot reads its
len), `:1866-1892` apply-per-pass vs `:1860` error return. Fix: snapshot
before take; stage multi-pass apply or document. Acceptance: failing second
pass leaves original root.

**RT-18 — Outcome sampling inaccuracies (P4, risk, M04).**
`Resumed` ignores queued completions (`mod.rs:2898-2900`); `rebuilt` sampled
before final drain (`:1569-1570`); `drain_async` delivers after terminate
(`:1125-1137`). Fix: drain after resume; sample after flush; guard Terminated.

**RT-19 — Poisoned pending mutex drops invalidations silently (P4, risk, M04).**
`pending_now` recovers poison; merge/clear/downgrade/notifier don't
(`mod.rs:1082-1099,2600-2605`, `state.rs:1496-1500`). Fix: uniform
`into_inner` recovery.

**RT-20 — Focus restore/dup polish (P4, risk, M04).**
`return_focus.take()` before presence check (`runtime/focus.rs:213-221`);
duplicate `button_id` destinations first-wins (`focus.rs:299-303`).
Otherwise focus verified correct (trap, stale clearing, per-build registry).

**RT-21 — Closures under Signal/Computed locks (P4, risk, M04).**
`widgets/reactive.rs:107-110,203-210,308-332`: user `with`/`update` closures
run under cell locks → reentrant access deadlocks. Fix: document + debug
assert, or clone-out pattern where `T: Clone`.

**RT-22 — No granular rebuild (P3, by-design pending, M04).**
Every invalidation is a whole-root `build_with_context`
(`widgets/reactive.rs:11-13` documents it). Assets exist (WidgetKey GC,
live-region patching `runtime/mod.rs:1356-1370`, hashes, layout cache) but
`observe()` records no element owner and builders aren't retained. Staged
path in framework-audit §6 / roadmap M04. Acceptance per stage defined there.

M08.2 addendum: animation ticks no longer force whole-root
rebuilds when every changed controller is claimed inside a
retained boundary — the tick queues those regions for the
existing regional planner (same per-target safety checks,
conservative root fallback otherwise). Measured: retained
workloads go from 29 root builds to 0 root + 29 regional
per 30 ticks (release, CPU headless); root-owned animations
keep the root path. Layout measurement for paint/transform
workloads was already cache-served (0 misses).

**RT-23 — Android vsync chain dies on a tick error (P2, confirmed, M06.6).**
Location: `platforms/android/host/src/activity.rs` `on_frame`: the `Err`
arm logged but never re-armed, while the `Ok` arm and `after_outcome`
always do. A one-shot deferred GPU error (consumed by `execute`, would
succeed on retry) froze the last presented frame until unrelated
input/resume. Fix: bounded re-arm (5 consecutive errors, reset on
success), still gated by `request_frame`'s pending-work check and
vsync-paced — never a CPU spin.

**RT-24 — Suspended Android resize leaves a stale root (P2, confirmed, M06.6).**

Update (M06.7): the Android host crate (excluded from the workspace)
is now Clippy-clean under `-D warnings` on the Android target:
dead `TouchTranslator::is_active` removed, test-only
`active_pointer` gated to `#[cfg(test)]`, a late-init restructured
and the test module moved after the entry point. No `allow`
attributes were added; host unit tests compile for the Android
target (`--all-targets`) but cannot run natively (Android FFI).
Location: `lib/src/runtime/viewport.rs` `after_resize` merged only
`Paint` while suspended, and the host resume path rendered without
rebuilding. The root had been built against the old viewport
(`ctx.viewport()`, LayoutBuilder), so the first post-resume frame was
that stale root measured at the new size. Fix: suspended geometry
changes merge `Rebuild` (deferred, applied by the resume flush), and
`render_for_present` rebuilds first when a Rebuild is pending.

**RT-25 — Linux event-loop edge spins (P3, confirmed logic, M06.7).**
Location: `platforms/linux/mod.rs` `wait_for_x_input` returns `Ok(())`
immediately when the X fd is >= FD_SETSIZE (1024) — the caller loops
without blocking (spin) and the wake fd is filtered out of the set
(missed async wakeups). Separately, an overdue periodic grid whose
due tick renders nothing never calls `note_frame`, so `frame_wait`
stays `Some(ZERO)` and the loop ticks at full CPU. Pure static idle
is unaffected (indefinite `select`). Both triggers are exceptional
(fd exhaustion; opt-in periodic ticks with no-change reports);
recorded as documented limitations for the platform phase (M10),
not changed during rendering acceptance.

**RT-26 — `attach_native` stale-surface suspicion (P3, suspicion, M06.7).**
Location: `backend/gpu/mod.rs` returns success immediately when a
swapchain already exists, ignoring a newly supplied window. Harm
requires `windowCreated` to arrive without a preceding
`windowDestroyed` clear, which the observed Android lifecycle did
not produce across M06.1–M06.7 device sessions. Left as a documented
suspicion; no reproduction available.

**TYP-21 — System font discovery unwired (P2, confirmed, fixed M06.7).**
Location: `FontManager::discover_system_fonts` had no production
caller (only its unit test); `Frame`/`Runtime` create the manager
with builtins only, so the M06.5 cross-font fallback chain was empty
in every real app and non-Roboto glyphs rendered `.notdef` despite
system fonts being present (Linux dirs and Android `/system/fonts`).
Fix: hosts call discovery once at real launch sites (desktop
`run_with_config` and `--ppm` export in `lib/src/app.rs`; Android
`install()` in the host), never inside `Runtime::new` (tests stay
filesystem-independent). Verified on device: 16 fonts registered,
combining marks that previously tofu now resolve through fallback.
Remaining bounds at registration time (16 faces, sorted) were
addressed in KPA-04B: coverage-gated lazy resolution with a
generation-keyed resolution cache, path-only registration up
to 256 faces, and selective cmap reads for coverage
extraction. U+2713 now resolves on the test device through
the symbol faces; color emoji remains unsupported (glyf-only
parser, unchanged).

### Layout

**LAY-01 — Minimums never propagated (P2, confirmed, M03).**
Location: `engine/layout.rs:199-200` (only maxes read), all internal
`BoxConstraints::new` pass `min=0` (`:96,121,358,413,439,465,484,587`).
Consequences: flex/stretch can't impose minimums; LayoutBuilder always sees
`min=0`; cache key omits mins (latent collision). Fix: thread mins or delete
engine min contract. Acceptance: min-height child in Column measures ≥ min;
builder sees it.

**LAY-02 — Width-0 sentinel conflation (P2, confirmed, M03).**
Location: `layout.rs:96,209-222,267-271,302,550,164`. Real zeroes (flex pool
exhaustion `:574-592`, padding saturation) are treated as unbounded probes by
Image/Custom/TextField/Typography/Wrap. Repro: Row wider than viewport with
fixed sibling + Expanded wrapped text measures unbounded instead of 0.
Fix: honest `Option<usize>` (`None` vs `Some(0)`) end-to-end + cache key.

**LAY-03 — Height unbounded outside Box/SafeArea (P2, confirmed/by-design, M03).**
Height bound ignored by Box result, Stack sum, Image/Custom/Text heights
(`layout.rs:214,226,278,312,426-432,603`). Column taller than frame keeps
natural height, paints clipped by viewport, inspector silent. Fix: inspector
compares against bound/viewport (with LAY-04) or clamp measured height.

**LAY-04 — Inspector compares allocated, not constraints (P2, confirmed, M09).**
Location: `engine/compositor.rs:717-773` vs adoption rules
`engine/layout.rs:644-669,726`. When a parent "grows", allocated==measured
and overflow reads 0: Row/Column sums exceeding the viewport at root or in a
stretch parent escape detection; single-child leaves double-report the Box.
Fix: also compare extent to `local_constraints` maxes/viewport in debug.
Acceptance: 500px Row content at 393px root reports.
M09.2 note: the inspector snapshot now exposes measured
vs allocated geometry, actual local constraints and
per-node overflow amounts, so this false-negative class
is visible on demand; the engine's detection attribution
itself is unchanged.

**LAY-05 — Left/Top attribution mostly dead (P3, confirmed, M09).**
Location: `compositor.rs:739-771` (first child of aligned Box only; excess
normally 0 because aligned arrange passes measured size). Fix: compute from
measured vs allocated origins or document the limit on `OverflowReport`.

**LAY-06 — Positioned exemption inconsistency (P3, suspicion, M03).**
Layer suppression `compositor.rs:458` vs Stack extent including layers
`:720-731`: a Positioned layer wider than the stack reports against Stack
despite the documented exemption; `stack_position` outside Overlay is
silently ignored (`core/view.rs:171-173`). Fix: exclude layers from extent
or document. Acceptance: wide positioned layer reports (or not) per new doc.

**LAY-07 — Zero-height Scroll renders nothing silently (P3, confirmed, M09).**
`layout.rs:473` measured height 0; without flex it arranges 0, viewport
intersect fails → no paint/area/report. Fix: debug-report zero-height Scroll
with non-empty content. Acceptance: inspector flags the footgun.

**LAY-08 — Scroll discards `content_max_width` cap in measure (P3, confirmed, M03).**
Location: `layout.rs:459,465,471` (`let width = child.width`). Ancestors can
measure wider than cap. Fix: return `min(child.width, cap)`.

**LAY-09 — Flex is grow-only; vertical never re-measures (P2, by-design, M03).**
Location: `layout.rs:565-595` (horizontal re-measure), `:819,841-844`
(arrange extra), `:484` (vertical measured at full bound). Tight flex final
size = measured-at-share + surplus share, not the share; vertical flex child
taller than share never shrinks; unbounded height → flex measures 0.
Documented at `widgets/flex.rs:39-43`. Fix: document the contract precisely
or add vertical re-measure + shrink policy. Acceptance: pinned by tests either way.

**LAY-10 — Intrinsic probe diverges (P3, confirmed, M03).**
`engine/frame.rs:740-743` (width 0, cache off, SafeArea minimums only).
Wrap packs one-per-line, RowOrColumn always Vertical, Scroll intrinsic
height always 0, wrapped text measures one natural line. Fix: expose
`intrinsic_size_at(width)` or pin the matrix in doc+tests.

**LAY-11 — Cache-key defects (P2, confirmed, M03).**
(a) `safe_key` rounds (`v*4`) while padding ceils: insets 10.99/11.01 collide
(→44) yet pad 11 vs 12 — stale skeleton (`layout.rs:148-155,339-340`).
(b) Mins absent (with LAY-01). (c) `FontManager::generation` doesn't bump on
`set_default_family` (`typography/manager.rs:210,223` vs `:251-259`) →
layout cache + paint key can go stale for fallback families. Fix: exact/ceil
safe key; bump generation on default-family change.

**LAY-13 — Reveal probe bypasses sized measure (P3, confirmed, M09).**
`engine/frame.rs:1294-1306` uses compat measure (no height bound, zero safe)
while render/LayoutBuilder use `measure_sized`. SafeArea+scroll+focused
field → probe geometry ≠ rendered geometry. Fix: switch probe to sized measure.

**LAY-15 — Paint re-derives sizes (P2, confirmed, M03).**
(a) Text: compositor passes arranged inner width as `max_width` and painter
re-layouts (`compositor.rs:237-250`, `engine/painter.rs:258-268`);
`wrap=None` paints full natural line regardless of arranged width.
(b) Image fills arranged rect (aspect ignored). (c) `CustomPaint::paint`
receives no rect (`core/paint.rs:491-494`) — paint extent untied to
`measure()`. Fix: clip unwrapped text to measured width, pass measured size
to custom paint, document Image stretch. Acceptance: stretched wrapped text
paints lines identical to measure.

**LAY-16 — VirtualList height is a field, not a constraint (P3, by-design, M03).**
`widgets/virtual_list.rs:335-342` wraps scroll in exact `SizedBox` (.height()
default 320); module doc claims no height propagation (stale since 07H.2).
Fix: consume allotment via LayoutBuilder-style pass or update doc + flex support.

**LAY-17 — Quadratic hashing per measure (P4, confirmed, M03).**

KPA-00 measurement (release, 40-row scene): layout phase is
~0.011 ms even when only one row changes, and the bench scene
shows cached layout at 0.016 ms vs 0.028 ms uncached — hashing
cost exists (whole-tree walk before the reuse decision) but is
not a demonstrated bottleneck at Gallery scale. Revisit only
with larger-tree measurements (KPA-03).

Update (KPA-01B): at depth 1000 the changed-path cost is
hashing-dominated before cache effects (~107 ms alternating
frames), and per-level skeleton capture duplicates descendant
structure (O(depth^2) retained bytes, ~60 MB at depth 1000 for
one variant). The layout cache now bounds entries (16384)
and estimated skeleton bytes (64 MiB) with oldest-batch
eviction, which fixes the wide-tree cliff (10k rows:
52.6 -> 5.3 ms) while bounding deep-tree retention; shared
skeleton arcs + hash memoization are the recorded KPA-03
structural fix, not done here.

Update (KPA-03): both structural fixes landed — skeletons are
`Arc`-shared (capture reuses inserted child skeletons by key;
unique retention is linear) and subtree hashes are memoized
bottom-up per measure. Deep-1000 alternating variants:
139 ms -> 0.51 ms. Remaining: restore still materializes
fresh Layout nodes with cloned text positions per hit
(~4-6 ms at 10k unchanged nodes) — Arc-shared positions /
measure-time skeleton return are the recorded follow-up.

Update (KPA-03B): text positions are `Arc`-shared (no
per-restore deep clone), restore no longer allocates a
child-reference `Vec` per node, the bottom-up hash map is
built lazily on the first miss only (root-hit frames skip
it; capacity retained and reused), hashing traverses
children allocation-free, and SafeArea capture looks
children up by the insets they were actually measured
with. Retention accounting covers evicted-but-referenced
skeletons via a detached registry (counted once until the
last retained parent releases them). Flat-10000 unchanged
layout ~6.3 ms -> ~4 ms; deep-1000 preserved at ~0.5 ms.
Remaining floor: the root streaming hash walks every
node's own fields and restore materializes the `Layout`
tree per hit (arrange included) — direct shared-skeleton
consumption is the recorded follow-up, not done here.

Update (KPA-07B hasher review): the KPA-03B layout hasher
was audited for correctness only. Field coverage, child
ordering and determinism stand (pure function of inputs;
bottom-up combination in child order). One defect found
and fixed: byte-slice hashing zero-padded the final chunk
without mixing the length, so strings differing only by
trailing NUL bytes (e.g. `"a"` vs `"a\0"`) produced the
same layout identity and could have reused each other's
skeletons. A length sentinel in the final partial chunk
separates them; regression test
`trailing_nul_texts_hash_differently` in `core/view.rs`.
Collision handling otherwise follows the existing
process-local cache contract (full-key equality; hasher
choice does not change the contract).
`layout.rs:143` hashes per node; `layout_hash` recurses whole subtrees
(`core/view.rs:350-468`) with fresh hashers per node. Root hit still O(n);
frame adds two more full walks. Fix: hash once at construction/memoize.
Acceptance: deep-chain scaling linear.

**LAY-18 — Per-node allocations (P4, confirmed, M03).**

KPA-00 measurement: the retained owned-command clone runs on
every executed frame with no execution consumer (Performance
Lab scene: 1,073 commands / ~435 KiB retained cloned per
frame) — the largest confirmed allocation hotspot.
Resolution (KPA-06A): clone eliminated; retention keeps
(count, estimated bytes) scalars only. Text is shaped at
measure time and again in the backend, but warm layout-cache
hits bring re-shaping to ~0.001–0.002 ms per string in
release probes.
Fresh children/text-position vecs per node, discarded flex first-pass,
cache capture/restore clones, arrange scratch vecs, compositor string/family
clones per frame, typography cache clones whole results. Fix: Cow text in
display commands, scratch reuse. Acceptance: allocation-count bench.

**LAY-19 — `content_max_width` no-op off Scroll (P3, confirmed, M01).**
Setter on every builder (`widgets/modifiers.rs:463-466,574-577`) but only
Scroll reads it. Fix: restrict setter to VerticalScroll or debug-assert.
Acceptance: misuse caught in debug.

**LAY-20 — SafeArea host footguns remain (P3, suspicion, M03).**
Core contract sound (`runtime/mod.rs:1234-1248`, threaded by value). Risks:
default consumed=all means a full-bleed host forgetting `set_consumed_insets(ZERO)`
gets zero padding (and vice versa double-pads); `Scaffold` has no SafeArea
option (`material/scaffold.rs:53-64`); `AppBar` delegates to host
(`widgets/appbar.rs:9-10`); overlay barrier still builds a viewport-sized
SizedBox (`widgets/overlay.rs:418-434`) and panels size from
`viewport.available_*`, so inside a SafeArea on a full-bleed host panels can
reach into the band. Fix: Scaffold/AppBar options + barrier follows
`full_wrapper` rule (M07 for the widgets, contract in M03).

**LAY-21 — Box precedence/content-box semantics (P3, confirmed, M03).**
`layout.rs:391-425`: min raises above explicit and incoming avail;
explicit size is pre-padding while `View::width()` documents exact *outer*
width (true only via that wrapper). Fix: document or clamp; acceptance test
pins semantics.

**LAY-22 — No Grid; dead constraint helpers (P4, confirmed, M03).**
No Grid widget/Content/Flow exists. `BoxConstraints::clamp_*/is_*_exact/deflate`
used only by tests; engine duplicates the logic. Four overlapping size APIs
wrap the same Box. Fix: consolidation pass; document Grid as non-goal or
schedule it (M03 decision).

### Rendering

**REN-01 — Image opacity invisible to fingerprints (P1, confirmed, M06).**
Location: `core/view.rs:360,1017,1152` (opacity wildcarded in layout_hash,
paint_hash, shallow fingerprint); painted at `engine/compositor.rs:216-227`.
Changing only opacity → zero damage, unchanged paint key → `ReusePrevious`
keeps stale pixels indefinitely (also = LAY-14). Fix: mix opacity in all
three hashes. Acceptance: opacity 255→128 test asserts `!reused_frame` and
pixel change.

**REN-02 — `hash_commands` holes → retained-layer false hits (P1, confirmed, M06).**
Location: `engine/commands.rs:522-567` (brush+style+stroke width only),
`:708-722` (mask path mixes only e/f of transform). Omitted: `Paint.opacity`,
`blend_mode`, `fill_rule`, cap/join/miter, mask linear transform. Planner
uses hash as layer identity (`gpu/composition/planner.rs:452-467`); hits
skip recording. Fix: hash every raster-relevant field (+font generation/
raster config, suspicion P3). Acceptance: per-field inequality unit tests +
retained-layer opacity-change integration test.

**REN-03 — GPU errors swallowed at backend boundary (P1, confirmed, M06).**
Location: `backend/gpu/mod.rs:896-923,1185-1189,1136-1145` — `execute()`,
`finish_frame()`, `readback()`, `execute_partial()` return `Ok` regardless.
Auto transition exists only for pre-check rejection (`engine/frame.rs:963-969`).
Impact: device-lost/OOM → incomplete pixels as success; strict-GPU undermined.
Fix: propagate `GpuError`; Frame transitions Auto→CPU and re-executes on
execution-class errors. Acceptance: fault-injection test (forced submit
failure → `Err` for explicit Gpu; transparent CPU fallback for Auto).

**REN-04 — Present-mode buffer lifetime race (P1, suspicion, M06).**
Location: `backend/gpu/mod.rs:6456-6642` (host writes shared vertex buffers),
`:681-702` (capacity replace drops old buffer), `:2594-2960` (text set free
without idle), 2 frame slots `:6648-6665`. Only current slot's fence waited;
other slot may still reference buffers/sets. Textures/masks/targets retire
frame+3 correctly — vertex/text sets bypass it. Unverifiable without device
stress; could escalate to P0. Fix: per-slot buffers or frame+3 retirement
for replaced buffers/sets. Acceptance: validation-clean sustained
present-mode load with reallocations on physical device.

**REN-05 — CPU text ignores transformed clip exactly (P2, confirmed, M06).**
Location: `backend/cpu.rs:836-884` (axis fold only) vs geometry fast-path
refusal (`engine/canvas/mod.rs:163-173`) and GPU stencil text (correct).
Canvas `rotate(); clip_rect(); draw_text()` paints glyphs outside rotated
rect on CPU. Fix: clipped text path or per-glyph inverse test on CPU.
Acceptance: CPU/GPU parity test with rotated clip + text.

**REN-06 — Retained commands write-only (P2, confirmed, M06).**
Location: `engine/commands.rs:181-472` (`as_borrowed`/`translated` zero
callers), `engine/frame.rs:1093-1103` (clones every executed frame, cap is
command count not bytes). Impact: per-frame clone cost for zero benefit;
single huge DrawPath duplicates unbounded storage. Fix: implement segment
replay into Partial or delete retention + stats. Acceptance: either (a)
Partial executes from retained segments (proven by test) or (b) removal with
no bench regression.

Resolution (M06.3, partial): retention is now bounded by count
(100,000) and bytes (8 MiB, payload-inclusive accounting) with
eviction counting, and whole-frame reuse skips composition
entirely (proven by `composition_duration == 0` and preserved
registrations in `tests/retained.rs`). Segment-level replay of
unchanged regions into Partial remains future work (M06.4);
Partial instead avoids raster work via bounds filtering.

Update (KPA-06A): the retained owned-command clone itself was
removed — it fed only diagnostics accounting (counts/bytes/
evictions), now kept as scalars estimated without cloning.
No execution consumer existed (`as_borrowed`/`translated`
had zero callers), so reuse/damage/interaction behavior is
unchanged and executed frames no longer duplicate text/path
payloads (~435 KiB/frame on the PerformanceLab scene).

Update (KPA-07A): the GPU partial path's kept-subset clone
(`filter_commands_for_damage`) is also gone — partial frames
now pass kept indices and prepare/record skip in place
(0.72-0.77 ms -> ~0.49 ms filtering per 10k-command synthetic
frame; device-bounds computation dominates the remainder).
CPU partial already filtered in-loop and is unchanged.

Update (KPA-07B): kept-set membership in the six
prepare/record phases is an ordered cursor, not a binary
search per command (isolated: 1.60 ms -> 0.11 ms over
6 phases x 30003 commands, sparse kept set). Texture
uploads batch into one staging submit per frame (was:
create+allocate+submit+wait per texture; 50 first uploads
10.1 ms/52 submissions -> 4.0 ms/3 on RADV), and glyph/
mask/texture staging share one reusable backend buffer
refilled only after the previous fence wait (REN-04
serialization preserved; retained staging equals the
largest batch). Texture admission is per batch against the
unchanged caps (`retire_for_batch`).

Update (KPA-05/KPA-08 decision gate): measured stage splits
show DisplayList generation never dominates (unchanged =
reuse with composition skipped; paint-only partial executes
14/40 commands; layers compose 0.04 ms vs raster 5.3-14.1 ms
CPU). Persistent composition segments and a cost-model
planner are therefore not justified: current plans
(reuse/partial/full) escalate only on correctness gates
(scroll, backdrop, custom, full damage), never on a
demonstrated wrong choice. Vector rasterization already
combines CPU row-bucketed scanline evaluated only on rows
with edges, GPU coverage with Auto work-capped routing to
that scanline, and mask caching; GPU spatial binning is
deferred (only large GPU-routed paths would benefit, and
Auto routes those away), tile binning/sparse coverage
rejected at current scales. Follow-up from KPA-07B: the
retained staging buffer was missing from the GPU memory
breakdown (under-reported residency); fixed in `d0faa18`.
A texture batch larger than the residency caps retires all
residents and is admitted whole (see `retire_for_batch`).

Update (KPA-10 final acceptance): consolidated regression at
the accepted HEAD is green in both configurations (876 default
/ 925 Vulkan workspace tests, clippy clean, Rust 1.88 clean,
GPU validation-layer run with 0 errors), native Adreno
presentation and lifecycle (cold launch, navigation,
virtualized scroll, IME text commit, HOME/resume) verified
on device, and no blocking memory or lifetime defect found
(RSS high-water flat under sustained alternating workloads;
Android PSS 42-83 MB across cold/warm accounting). GPUI
upstream @ `65585aa` was built and run as an isolated
reference (hello_world: 20.5 MB stripped, RSS 62.6 MB, idle
0 CPU ticks/8 s); equivalence beyond minimal-window
startup/RSS is NOT COMPARABLE with the fixtures run here,
so competitive conclusions beyond that scope stay pending
rather than claimed. M06.8 closes with KPA-02, KPA-05
(persistent composition), KPA-08 spatial binning and PGO
explicitly deferred as recorded in the roadmap.

**REN-07 — Partial does not skip execution (P2, confirmed/by-design limit, M06).**
CPU re-executes full list per damage rect (≤8×, text re-shaped each time,
`backend/cpu.rs:630-637`); GPU partial repaints bbox and full-copies
(`gpu/mod.rs:1103-1146,6728-6816`); `commands_executed` reports `list.len()`.
Fix: per-command bounds filtering or honest counters. Acceptance: bench shows
partial ≤ full for text-heavy small-damage change, or counters corrected.

Resolution (M06.3, CPU): per-command device-bounds filtering
skips disjoint draws (structural commands always run; layer
interiors never skipped); `commands_executed`/`commands_skipped`
report actual backend work. Harness (120-row scene, one row
changed, release): raster 209.5µs → 75.7µs median, 82/173
commands executed. GPU partial still records all commands under
the bbox scissor and honestly reports zero skipped (M06.4).

**REN-08 — Vector coverage aggregate bounds (P2, confirmed code/suspicion device, M06).**

Update (M06.4): per-frame aggregate admission caps packed
edge/output SSBO totals (64 MiB each, checked arithmetic);
excess jobs demote to Hybrid with counted `aggregate-limit`
fallback. Tiled binning was evaluated (RADV cold/warm
measurements in ADR-R10) and deferred: correct winding
prefixes at tile borders plus a new compute shader exceed this
phase's safe scope while Auto already routes heavy jobs to
the row-bucketed CPU scanline.
Location: `backend/gpu/vector.rs:40-129` (per-job caps only),
`gpu/mod.rs:4044-4080` packs all jobs' edges into shared buffers, never
shrinks; no device storage-range query; no tile binning (CPU scanline has
row buckets). Impact: many medium jobs can exceed SSBO range → failure/UB
(compounds REN-03). Fix: query range, chunk packing, overflow→hybrid counted.
Acceptance: aggregate-over-range scene renders correctly, validation clean.

**REN-09 — Pool exhaustion silently drops layers (P2, confirmed, M06).**

Resolution (M06.4): planner acquisition failures are recorded
and propagated from preparation as `GpuError::Unsupported`
(fallback-eligible), so Auto re-executes on CPU and explicit
GPU fails loudly; `layer_alloc_failures` counts events.
Degenerate oversize/depth layers keep their counted CPU-parity
drop via the pre-execution compatibility check.
Location: `composition/render_target.rs:271-279`, `planner.rs:392-660`,
`gpu/mod.rs:5548-5643,6380-6419`; strict check is an estimator
(`gpu/mod.rs:7826-7984`) that doesn't model retirement timing/depth format.
Explicit-GPU scenes can pass pre-check then lose layers/shadows/backdrops
silently. Fix: exhaustion = propagated error (feeds REN-03) or counted
surfacing in `GpuInfo`. Acceptance: churn-under-pressure asserts correct
pixels or explicit error/transition, never silent omission.

**REN-10 — Backdrop/snapshot copies are full-frame (P2, confirmed, M06).**

Update (M06.4): the CPU backdrop path no longer clones the
full framebuffer — it copies only the region rows and reports
`backdrop_snapshot_bytes`. GPU persistent→swapchain copies
remain full-frame by necessity (rotating swapchain images
carry no retained content to preserve outside a region).
CPU: whole framebuffer `to_vec()` per backdrop command
(`backend/cpu.rs:417-449`). GPU: full-target snapshots per A→B segment
switch (`gpu/mod.rs:3177-3221`) and full persistent→swapchain copy per
native frame. Fix: region-scoped CPU snapshot first (easy), GPU snapshots
long-term. Acceptance: region-sized allocation asserted, pixels identical.

**REN-11 — Aggregate budget reporting-only (P3, confirmed, M06).**
`backend/gpu/budget.rs:32-75`; `budget_exceeded` compares sums only;
retired bytes excluded inconsistently (textures/masks) vs included (atlas).
Fix: count retired; optional dynamic aggregate enforcement.

**REN-12 — Oversized glyphs dropped; atlas thrash (P3, confirmed, M06).**
`gpu/glyph_atlas.rs:250-278` (glyph > page → error counted, quad omitted);
flush-all on overflow with synchronous re-upload. Non-strict mode loses
text silently beyond unsupported counts. Fix: route oversized scenes to
hybrid/CPU; surface missing-glyph count. Acceptance: >1024px glyph asserts
explicit unsupported/transition, not blank.

**REN-13 — Dead code/duplicated scans/stale docs (P3, confirmed, M06).**
Dead code removed on 2026-12-24; the compiler now reports it again,
because the file-wide `allow(dead_code)` are gone. The rest stands.
`layer_compat_error` production-dead (planner.rs:277-354);
`scene_unsupported_op` test-only wrapper; ≥4 full-command scans per GPU
frame (pre-check, prepare counts, prepare masks/textures/glyphs, planner,
record) with clip-stack logic in multiple places; `gpu/mod.rs:1-16` doc
still claims "05A scope"; `KAIRUX_SKIP_COMPOSITE` env gate in production
path (`effects/composite.rs:75`). Fix: delete/wire dead paths, single compat
scan, gate env shortcut to debug, update docs.

**REN-14 — Damage under-coverage suspicion (P3, suspicion, M06).**
`engine/frame.rs:1373-1398` effect margin capped 256 logical px;
`collect_bounds` uses allocated not measured extents (`:1428-1471`).
Blur σ>~85 or Allow-overflow paint outside rects can leave stale fringe in
Partial. Fix: raise margin cap, include measured extents. Acceptance:
σ=120 partial test matches full render everywhere.

Resolution (M06.3): effect margin cap raised to 16,384 logical
px with saturating arithmetic (σ=120 test in `tests/retained.rs`
matches full render exactly), and bounds are now device-space
via accumulated transforms. CustomPaint overflow beyond its
allocated rect remains clipped by the compositor node clip, so
allocated bounds stay authoritative there (ADR-T7).

**REN-15 — CPU approximations (P3, by-design, M06).**
Documented divergences: layer text gamma, layer image bilinear vs cover
nearest, layer rects via gradient paths, hard-coded elevation shadow colour,
√|det| stroke/text scaling under anisotropic transforms, scanline 4 sub-rows,
RGB8 flattening of alpha blend modes, 16.7Mpx layer caps. GPU↔CPU tests use
tolerances (mean<2, <2% samples >8). Fix: document parity contract precisely;
tighten where cheap. Acceptance: tolerance budget documented per path.

**REN-16 — CPU layer depth uncapped (P2, confirmed, M06).**
Location: `backend/cpu.rs:115-163` — Vec grows per BeginLayer with no cap,
unlike GPU `MAX_LAYER_DEPTH=8`. Deeply nested CustomPaint can allocate
unbounded live surfaces (pool bounds retained, not live). Fix: cap parity
with GPU, degrade + count. Acceptance: depth-9+ nested test doesn't allocate
beyond cap.

**REN-17 — Transformed elevation shadow is a hard-edged halo (P2, confirmed, M06.6).**
Location: `engine/compositor.rs` `push_shadow`: any non-identity
accumulated transform (even pure translation) dropped the blur and
emitted a flat-alpha expanded rounded rect; both backends painted the
cliff. Fix: pure translations keep the native analytic `DrawShadow`
(rect moved); rotation/scale/mirror rasterize the silhouette into
its own `BeginLayer`+`GaussianBlur` (sigma 0.6*depth) with the native
shadow colour, and `effect_margin` budgets the fringe extent
(3.3*depth). Regressions in `tests/transforms.rs`/`tests/gpu.rs`
(softness on CPU and Vulkan, no stale fringe after elevation shrink).

**REN-18 — Retired glyph-atlas pages never destroyed (P2, confirmed, M06.6).**
Location: `backend/gpu/glyph_atlas.rs`: `flush_all`/pack-overflow moved
pages into `retired` (frame+3), but `take_retired` had no caller —
unlike textures/masks (`take_ready` per prepare). Each flush retained
up to 8 (mobile 4) 1 MiB pages forever; `total_bytes` counted them, so
the leak was visible as unbounded atlas growth. Fix: `prepare_glyphs`
drains ready pages right after freeing the previous generation's text
descriptor sets (same frame+3 discipline as textures/masks).

**REN-19 — `set_present_offset` does not invalidate the persistent target (P3, latent, M06.6).**
Location: `backend/gpu/mod.rs`: the setter only assigned the offset,
while placement is captured at `rebuild_persistent` time. An
origin-only content-rect change (same size, so resize no-ops) could
present stale pixels at the wrong offset. Fix: an offset change marks
the persistent target invalid and bumps the target generation (next
present rebuilds with a full clear pass).

### Typography & editing

**TYP-01 — Missing glyph hard-fails whole frame (P1, confirmed, M06).**

Resolution (M06.5): shaping resolves each character through
the primary font, then the ordered fallback chain
(`register_fallback`/`discover_system_fonts`), ending at the
primary `.notdef`; positioned glyphs carry their supplying
`font_id` to both rasterizers. See `typography-contract.md`.
Location: `typography/layout.rs:425-427` (`MissingGlyph` propagates),
`typography/parser.rs:348-354` (gid 0 = missing), family-only fallback
(`typography/manager.rs:306-309`), `runtime/mod.rs:901-925` propagates to
app init; test codifies failure (`tests/runtime.rs:231-249`). Typing
emoji/CJK/unmapped char via IME breaks subsequent renders app-wide.
Fix: per-cluster fallback chain ending at gid-0 `.notdef`. Acceptance:
field with 😀 renders tofu and rest of frame presents.

**TYP-02 — No shaping engine (P2, by-design absent, M06).**
`typography/layout.rs:365-443` maps char→glyph 1:1; no GSUB anywhere
(GPOS kern only). No ligatures, Arabic joining, Indic reordering, mark
attachment. Fix: shaping pass producing clusters (byte-range ↔ glyph run)
consumed by layout+geometry. Acceptance: `fi` ligature advance; Arabic word
joined; cursor↔geometry round-trips through clusters.

**TYP-03 — Kerning subset rescanned per pair (P3, confirmed partial, M06).**
`typography/kerning.rs:66-104,240-364`: GPOS kern feature PairPos 1/2 +
extension, XAdvance only; rescanned every `spacing()` call; Word wrap
computes spacing twice per glyph (`layout.rs:611-622,672-679`). Fix:
per-font pair cache + single spacing pass.

**TYP-04 — Scalar-only cursor movement (P2, by-design documented, M07).**

Resolution (M06.5): UAX #29 extended grapheme segmentation
(Unicode 15.0.0 tables, full official conformance fixture)
drives ordinary cursor movement, deletion and selection
extension; code-point and UTF-16 protocol paths keep scalar
semantics where the IME contract requires them.
`editing/mod.rs:8-11`, `controller.rs:764-781`; tests assert orphaned
combining marks / 5-step ZWJ family (`tests/editing.rs:54-90`).
Fix: UAX #29 segmentation for move/delete/extend (byte-offset API kept).

**TYP-05 — Whitespace-run wrapping, not UAX #14 (P2, by-design subset, M06).**
`typography/layout.rs:540-660,684-699`. No hyphenation/soft-hyphen/kinsoku.
Fix: UAX #14 opportunities at minimum (no-break-before closing punctuation,
break after hyphens/slashes).

**TYP-06 — No bidi/RTL (P2, by-design absent, M06).**
No bidi code; logical=visual order; `TextAlign` has no Justified/Right-to-left
semantics beyond Start/Center/End offsets (`layout.rs:14-19,763-767`).
Fix: UAX #9 subset integrated with shaping (TYP-02 dependency).

**TYP-07 — TextField single-line; 06E nav unwired (P2, confirmed limitation, M07).**
`widgets/textfield.rs:79,489-496,570,579-580`; engine forces wrap(None),
first line only (`engine/layout.rs:241-254`); Up/Down act as Home/End.
Fix: multiline variant using wrap + MultilineTextGeometry, or no-op+document.
Resolution (M07.3): `Content::TextField` carries multiline mode
(min/max lines, vertical scroll) measured and painted with one
shared layout at the field width (logical `max_width`
contract), per-visual-line cursor/selection/hit positions,
logical-line Up/Down and Home/End, and grapheme movement from
the existing controller. Single-line behavior is unchanged.
Device validation caught and fixed a density double-scaling
of the measure wrap width (regression test at density 2.75).

**TYP-08 — `MultilineTextGeometry::from_layout_result` offset bug (P3, confirmed latent, M07).**

Resolution (M06.5): per-line positions normalized to
line-local offsets; newline skipping uses `text.get(..)`.
Round-trip test over blank lines and CRLF in `tests/editing.rs`.
`editing/geometry.rs:117-127` stores absolute byte indices;
`:252-285` treats them as local → cursor x wrong on line ≥1, `offset_at`
double-adds line start; `text[cursor..]` panics on mismatched input
(`:203-207`). Exported but unused/untested (only `::new` path tested).
Fix: normalise to local; `text.get(..)`. Acceptance: round-trip on 3-line
layout incl. blank lines/CRLF.

**TYP-09 — Sanitisation bypass + C1 shift (P3, confirmed, M07).**
Keyboard sanitised (`textfield.rs:562-563`); IME commit and semantics
`set_text` raw (`:294-295,606-622`); sanitiser's 1-byte claim false for
2-byte C1 controls (`:489-496`). Impact: IME `\n`/`\t` vs one-line display
disagreement; cursor rects shift. Fix: single sanitisation boundary or
raw↔display offset map; byte-length-preserving replacements.
Resolution (M07.3): one boundary (`sanitize_for_mode`) applied
at every insertion path (keyboard text, IME commit/composing,
semantics set-value) and re-asserted over the stored text at
build with selection remapped by character index, so no path
can leave invalid multiline state in a single-line field.
Multiline policy normalizes CRLF/CR to LF, maps tab to one
space and drops other controls (including C1/DEL).

**ROT-01 — Android rotation presented a stale portrait swapchain (P1, confirmed on device, M07.3.1).**
Rotating portrait -> landscape left a squashed portrait strip
at the top of the landscape window with black below. Two
compounding causes: (1) `Swapchain::recreate` reused the
capabilities captured at attach time (portrait extent and
transform) forever, so every recreated swapchain in landscape
was sized/transformed for portrait and placed presentation
was rejected or stretched by the compositor; (2) host geometry
callbacks could combine a stale portrait content rect with
landscape window dimensions (clamped into a square) and a raw
present offset larger than the new swapchain. Resolution:
recreate re-queries surface capabilities fresh (extent and
transform); if the fresh query itself fails, recreation
propagates the error and retries next present instead of
presenting with stale extent/transform (M07.4 narrow
follow-up, `b1512c3`);
the host trusts a stored content rect only under the window
dimensions it was reported at (full-window fallback while a
fresh rect is pending), installs only clamped present
offsets, resets the offset when discarding stale geometry,
and keeps tracked IME visibility across width changes
instead of forcing the keyboard closed. SafeArea follow-up
from the same report: the perceived double top padding in
landscape was the 48dp window decor strip (content rect top
222px = 90px status bar + 132px decor) on top of the real
status inset; the host manifest now uses
`Theme.NoTitleBar`, measured on device (content rect top
222 -> 90, landscape logical height 312 -> 360). SafeArea
minimums-only behavior on Android (consumed-by-default
contract) was verified correct by direct measurement.
Physical evidence: pre-fix squashed strip captured;
post-fix portrait<->landscape transitions lossless
(errors=0). The CLI template manifest still carries the old
theme (separate repo, pending sync). Return-to-portrait
with the new theme was not directly observed (device did
not apply the last requested rotation); the mechanism is
orientation-independent and landscape was measured.

**TYP-10 — Android IME has no cursor geometry (P2, confirmed gap, M10).**
`ImeConnection.java:169-171` (`requestCursorUpdates`→false), 1×1 alpha-0
editor view (`ImeActivity.java:83-90`), no `updateCursorAnchorInfo`;
`ime_snapshot` returns text/selection/composing only
(`runtime/mod.rs:2492-2535`). Candidate window anchors to invisible view.
Fix: report `CursorAnchorInfo` = logical×density on selection/scroll/density
changes. Acceptance: anchor rect inside each focused field's physical bounds
at density 2 on device/instrumented check.

**TYP-11 — Android composing indistinguishable (P3, confirmed gap, M10).**
`Content::TextField` has no composing range (`core/view.rs:94-110`);
compositor draws one uniform run. Fix: carry range, underline segment.

**TYP-12 — Linux XIM commit-only (P2, confirmed gap, M10).**
`platforms/linux/x11.rs:71-73` (`XIMPreeditNothing`), no spot location
(`keyboard.rs:180-194`). Fix: `XNSpotLocation` from cursor geometry at
minimum; preedit callbacks ideally. Acceptance: candidate window follows
cursor under ibus/fcitx after field scroll.

**TYP-13 — glyf-only font coverage (P2, by-design limitation, M06).**
`parser.rs:122-127,227-236,323-346`: sfnt 0x00010000 only; glyf+cmap(4/12)+
loca+hmtx mandatory; no CFF/OTTO/TTC/variable axes. Blocks CJK fallback
fonts. Fix: TTC face selection + CFF (large) or documented format matrix.
Acceptance: OTTO/TTC fixtures render or typed `UnsupportedFormat` tested.
Collections, CFF and CFF2 with its weight axis are implemented
(`cff.rs`, `variation.rs`, `tests/typography_scripts.rs`), and so are
the weight and width axes of TrueType fonts (`gvar.rs`).

**TYP-14 — Weight/width resolution mismatch (P3, confirmed, M07).**
5 faces registered (`manager.rs:550-588`) vs 9 `FontWeight` values; style >
width > weight priority (`:271-280`); all Normal width; 54 static + 2
variable Roboto files unused. Fix: register present files with widths.
Acceptance: full weight×style×width resolution matrix test.

**TYP-15 — Parser robustness unproven by tests (P3, confirmed gap, M09).**
Parser bounds-checked by inspection (`parser.rs:78-102,141-142,230-236`)
but contains zero tests; no malformed-font suite (one truncated kern test).
Edges: duplicate tags overwrite silently, checksums ignored.
Fix: truncation sweep (every prefix → `Err`, never panic) + dup-tag reject.
Update (M06.9B, `c5c383c`): malformed-input fixtures now cover
the lazy read path (beyond-EOF, overflow, post-registration
truncation), SFNT directory/cmap records (offset out of file,
offset+length overflow, huge declared length), and GSUB
coverage (reversed/overlapping/unsorted ranges, inconsistent
coverage indexes, truncated records, valid expansion). The
truncation sweep and duplicate-tag rejection from the original
fix remain. Checksums are still ignored (accepted: directory
bounds, not integrity, are the safety contract here).

**TYP-16 — Hinting/gamma divergence (P3, by-design, M06).**
Autohinter geometric-only, OFF by default (`manager.rs:179` overrides
`HintingConfig::default` Light); no bytecode; fades >24px. Gamma: main
painter linear tables vs CPU layer text skipping gamma
(`backend/cpu.rs:495-498`). Fix: documented production defaults; unify or
tolerance-test layered text. Acceptance: layered vs flat within tolerance test.

**TYP-17 — Layout hot-path costs (P3, confirmed risks, M06).**

KPA-00 measurement (release): cold paragraph layout (540
chars) 0.53 ms vs warm 0.002 ms; grapheme segmentation
~25 µs per 540-char paragraph; glyph fetch warm ~0.001 ms
(cache-hit median, incl. clone); system discovery parses 16
faces in ~16 ms. Kerning is cached per font (TYP-03 fix).
Remaining cold-path duplication is measure+backend shaping
(same string laid out twice before caches warm) — sized for
KPA-04. Cache memory at Gallery steady state: ~865 text-layout
entries / ~175 KiB, glyph cache entries in the low hundreds.

Update (KPA-04A): cold paragraph layout measured at 0.137 ms
(random-vocabulary cold pairs 0.168 ms), warm unchanged at
~0.0014 ms. Duplicate work eliminated: GSUB ligature sets are
parsed once per font (were re-parsed per layout call),
ligature application is run-based with no per-glyph
allocations and no output allocation when nothing matches,
shaped results are shared via `Arc` (measure and backend hit
the same cache entry without deep clones or a String key
allocation), backend glyph drawing borrows cached coverage
instead of cloning per glyph per frame, and the layout cache
evicts oldest batches instead of clear-all. Kerning was
measured at only ~6–7% of cold layout (warm pair cache), so
the shaping loop itself was the cold cost. Glyph rasterization
itself (~0.033 ms median cold per glyph) was left unchanged:
no SIMD justification at these sizes.
Per-char cmap rescans (`parser.rs:303-355,410-436`), GPOS re-walks (TYP-03),
compositor clones every text string per frame (`compositor.rs:243,385`),
cliff-edged clear-all caches at 2048/1024 entries, O(n) LRU eviction scan,
`FontManager::metrics` reparses (`manager.rs:312-318`). Fix: cmap/pair
caches, incremental relayout, proper LRU, `Arc<str>` display text.

**TYP-18 — Geometry density footguns (P4, confirmed, M07).**
`editing/geometry.rs:100-109` hardcodes density 1.0; `geometry_from_layout`
never divides by `layout.density` (`:117-132`) → density-2 layouts yield
physical-as-logical positions. Fix: explicit density or normalise.

**TYP-19 — `Text::align` without wrap is no-op (P4, confirmed, M07).**
`max_width` only set when `wrap != None` (`engine/layout.rs:302-304`,
`painter.rs:262-267`); alignment offset always 0 for default text. Fix:
pass inner width as alignment reference even for wrap(None), or fix docs.

**TYP-20 — Typography test gaps (P3, confirmed, M09).**
`tests/typography/main.rs` empty stub; `visual.rs` manual PPM, zero asserts;
no malformed-font, combining/ZWJ/emoji/CJK/RTL render, `from_layout_result`,
IME-anchor or density-change e2e tests. Fix per TYP-01/08/10/15 acceptances.

**TYP-18 — Full-font load bypassed the partial-read budget (P3, confirmed, M06.9D).**
`Font::read_range` was capped (M06.9B), but `Data::get()` loaded
whole files with `fs::read` sized by the actual file, and the
cmap fallback to full parse used the same path — a font
grown or replaced after discovery could materialize
unbounded bytes, bypassing the effective size policy.
Resolution (M06.9D, `642d03c`): one uniform budget
(`MAX_FONT_BYTES`, 32 MiB — the same ceiling discovery
already applied) now governs lazy full loads (metadata
precheck + `take(MAX+1)` bounded read, so growth during the
read cannot exceed it), single partial reads, and manager
registration (oversized faces rejected). Aggregate residency
is then bounded by per-font caps × registered count plus the
existing glyph/layout/cache budgets; `unregister` reclaims a
font's bytes and parsed entry. No eviction of in-use fonts
was added (would break lifetime/identity contracts for a
catalog threat that requires privileged font-dir writes).

### Security / FFI / platforms

**SEC-01 — Android destroy races worker wake: UAF (P0, confirmed code path, M10).**
Location: `platforms/android/host/src/activity.rs:611-632` vs
`jni_bridge.rs:321-341,258-266`. `wake_from_worker` dereferences `HOST_STATE`
under `HOST_LOCK` claiming destroy clears it "under the same lock
discipline" (`jni_bridge.rs:336-337`), but `cb_on_destroy` never takes
`HOST_LOCK`: it nulls the pointer, `Box::from_raw`, drops `HostState`
(incl. GPU teardown). Interleaving: worker loads non-null → main frees →
worker derefs freed memory + stale activity to JNI. Verified by auditor
re-read. Fix: take `HOST_LOCK` in destroy (or `Arc<HostState>`). Acceptance:
destroy blocks until in-flight wake finishes; completing-tasks-during-destroy
stress on device clean (incl. ASan/UBSan where available).
Fast-track candidate for M00.1.

**SEC-02 — Dangling HOST_STATE on install-failure (P2, confirmed, M10).**
Location: `activity.rs:789-802` — registered before callbacks-null check;
failure branch frees Box without `clear_host_state()`. Fix: register after
check or clear on path. Acceptance: install-failure leaves HOST_STATE null.

**SEC-03 — JNI exceptions never checked (P2, potential, M10).**
`jni_bridge.rs:46` (`ExceptionOccurred` untyped/unused); unchecked calls at
`:300,308,414-415,426,431,440`. Pending exception + continued JNI = UB/abort.
Fix: type + check after fallible calls, clear+log+default. Acceptance:
throwing Java callback → logged, no VM fatal.
Resolution (M06.9A, `722eef2`): `ExceptionOccurred` is typed;
`clear_pending_exception` (check → clear → release throwable →
log) guards GetObjectClass/GetMethodID/CallVoidMethodA in the
frame-request callback, string reads (length/chars failures),
and string/array allocation helpers (null results and failed
region sets clear, log, and degrade to safe defaults).

**SEC-04 — Panics unwind across JNI (P2, potential, M10).**
All `native*` entries (`jni_bridge.rs:460-723`) lack `catch_unwind` (only
`nativeFrame`/debug poll wrapped). Fix: boundary wrap returning false/null.
Acceptance: panicking app via IME/a11y path aborts call, not process.
Resolution (M06.9A, `722eef2`): every ImeBridge entry is wrapped
in `jni_guard` (`catch_unwind` → logged safe default), including
the release-dead live-text poll (its call was compiled out in
release under a debug cfg; containment is now unconditional and
the cfg moved inside). A panic poisons the host lock, which
suspends state access (entries degrade to defaults) instead of
trusting possibly inconsistent state.

**SEC-05 — Safe `NativeSurface` exposes raw pointers (P2, confirmed design, M10).**
Location: `engine/backend/mod.rs:35-59` (public Copy enum with `*mut c_void`),
`engine/frame.rs:773-775` safe setter, consumed at
`gpu/vulkan/wsi/mod.rs:31-39`. Safe code can fabricate a garbage pointer the
driver dereferences. Fix: unsafe constructors / crate-private mint token /
`unsafe fn set_native_surface`. Acceptance: attaching a surface requires
`unsafe`; host sites updated explicitly. Coordinate with M01 (breaking).
Resolution (M06.9A, `722eef2`): `NativeSurface` is now an opaque
struct with private fields; fabrication requires the documented
`unsafe` constructors `NativeSurface::xlib`/`::android` (validity,
lifetime-until-detach, thread and ownership contracts). Attaching
stays safe. A `compile_fail` doctest pins safe-code rejection;
both host call sites updated with SAFETY contracts.

**SEC-06 — `GpuBuffer::Drop` frees mapped memory (P3, potential latent, M10).**
`gpu/vulkan/memory.rs:44,153-187`: Drop never unmaps; unreachable today
(all callers unmap immediately). Fix: Drop unmaps if mapped.
Resolution (M06.9A, `722eef2`): Drop unmaps when mapped before
destroy/free; unreachable in current call flow, now invariant-safe.

**SEC-07 — No device-lost recovery (P3, potential, M10).**
`VK_ERROR_DEVICE_LOST` (`ffi.rs:60`) referenced nowhere; execution errors
swallowed (REN-03). Fix with REN-03: detect, idle/destroy, recreate CPU.
Acceptance: forced device loss keeps rendering on CPU with reason recorded.

**SEC-08 — Linux surface detach ordering (P3, potential, M10).**
No `clear_native_surface` in `platforms/linux/`; `Connection` drops first
(`mod.rs:19-24` declared `:240`). `vkDestroySurfaceKHR` after
`XCloseDisplay` — currently tolerated by Mesa. Fix: RAII/explicit detach on
all exits. Acceptance: validation-clean close after native present.
Resolution (M06.9A, `722eef2`): `run` shadows the runtime parameter
after opening the connection so the frame (swapchain/surface
destruction) drops before `XCloseDisplay`, and both graceful
exit paths detach explicitly first. Error exits before attach
never created a surface, so they are ordering-safe.

**SEC-09 — X11 error handlers/threading (P3, potential, M10).**
Zero hits for `XSetErrorHandler|XSetIOErrorHandler|XInitThreads`.
Default handler `exit(1)`s on protocol errors; shared Display with Vulkan
threads without `XInitThreads`. Fix: returning handlers + thread init if
sharing intended. Acceptance: induced X error logs instead of exiting.
Resolution (M06.9A, `722eef2`): `XInitThreads` runs before
`XOpenDisplay` and a returning error handler logs protocol
errors instead of exiting (IO errors keep Xlib's fatal contract,
as they cannot return). The same declarations serve the
display used by Vulkan WSI surface creation.

**SEC-10 — Android secondary POINTER_UP ends primary tap (P3, potential, M05).**
`input.rs:434-446` ignores action index; POINTER_UP for finger #2 passes
primary id + POINTER_UP → translator emits PointerUp. Fix: decode action
index. Acceptance: secondary down/up during primary press emits no PointerUp.

**SEC-11 — Enumeration results unchecked (P4, potential, M10).**
`wsi/mod.rs:95-125`, `swapchain.rs:231-233`, `instance.rs:245` ignore second
call results; pre-sized Vecs prevent overflow, worst case panic/stale count.
Fix: `check()` both calls. Acceptance: injected failure → `GpuError`, no panic.

**SEC-12 — TaskHub sink Arc cycle (P4, potential leak, M04).**
`runtime/async_task.rs:110,216-241,356-383`: HubInner→sinks→Sink→TaskHub→
HubInner cycle until delivery; never-finishing worker leaks hub (+ Linux
wake pipe writer). Fix: `Weak` capture. Acceptance: drop runtime with
in-flight task frees hub (weak-pointer test).

**PLA-01 — Windows/macOS missing tick/wake/keyboard/wheel/resize (P3, confirmed gap, M10).**
`platforms/windows/mod.rs:244-289` (animations freeze without clicks; tick
never called; no wake callback installed), macOS equivalent
(`platforms/macos/mod.rs:122-153`). README documents missing
wheel/keyboard/resize but not missing tick/wake. Fix: timer/`frame_wait`
loop + wake + key/wheel/resize translation like Linux. Acceptance: animation
progresses without input; async completion repaints without click.
Resolution note (M10.0 inventory): the Windows half is superseded by
WIN-01 — the Win32 host now pumps messages with tick/wake, full
keyboard translation, wheel/resize/focus handling. Physical and
MSVC validation remain pending (see platform-architecture.md).
The macOS half stands: the AppKit host is still a minimal
window/mouse/bitmap loop without keyboard or resize.

**PLA-02 — Windows bitmap prop lifetime by ordering (P4, potential, M10).**
`platforms/windows/mod.rs:99-108,122-140,201,237-241`: correct only by
declaration/drop order + NCDESTROY removal. Fix: own via GWLP_USERDATA Box
in Window guard, or assert order. Acceptance: lifetime structurally owned.

**PLA-03 — macOS `Object::own` alloc leak (P4, confirmed minor, M10).**
`platforms/macos/mod.rs:18-26`: init-failure path leaks +1 alloc ref per
failed present. Fix: release on error. Acceptance: leak-free forced failures.
Resolution (M06.9A, `722eef2`): all four alloc/init sites now use
`Object::own_init`, which releases the alloc reference when init
returns nil (nil messaging makes the failed-alloc case safe).
Cross-checked with `cargo check --target aarch64-apple-darwin`;
no physical macOS validation is claimed.

**M06.9 audit reconciliation (H-01..H-13 -> existing entries).**
H-01 NativeSurface soundness = SEC-05 (CONFIRMED by code path;
fixed M06.9A). H-02 JNI panic/exception boundaries = SEC-03 +
SEC-04 (CONFIRMED still present at `b6ee249`: entries unwrapped,
pending exceptions unchecked on most paths; fixed M06.9A).
H-07 JavaVM ABI = new verification item: the
`JNINativeInterface` field order matches the installed NDK
`jni.h` for all 213 declared fields (table truncated after
`SetLongArrayRegion`, safe for prefix access) and
`JavaVMInvokeInterface` indices 3-6 match; one hygiene defect
fixed (GetEnv version argument typed as pointer instead of
`jint`). H-09 = SEC-08 + SEC-09 (fixed M06.9A). H-10 = SEC-06
(fixed M06.9A). H-13 = PLA-03 (fixed M06.9A, cross-checked
only). H-03 (font table reads) = CONFIRMED and FIXED in
M06.9B (`c5c383c`): the lazy branch of `Font::read_range`
allocated the declared `len` before any validation. It now
validates checked `offset+len` against the opened file's
metadata length and a 64 MiB single-range budget (legitimate
directory/cmap reads are far below it; larger requests
degrade to `None` and the full-parse fallback), and reserves
the buffer fallibly (`try_reserve_exact`) so allocation
failure is a clean `None`, never an abort. H-04 (GSUB
expansion) = CONFIRMED and FIXED in M06.9B (`c5c383c`):
coverage format 2 now requires ascending non-overlapping
ranges with sequential coverage indexes and caps aggregate
expansion at the u16 glyph space (65536); malformed tables
reject through the existing `Option` contract (empty
ligature set). Representation stays an explicit glyph list
(smallest change; compact ranges were unnecessary once
overlap is rejected, since expansion is then bounded by the
glyph space and by declared ranges present in the table).
H-05 (CLI framework cache) = CONFIRMED and FIXED in M06.9E
(kairux-cli `811a190`, owner-authorized): managed-cache reuse
now additionally requires a clean `git status --porcelain`
(hardened invocation), no custom Git hooks (`core.hooksPath`
unset, no `core.fsmonitor`, `.git/hooks` samples only), a
real `.git` directory, and a regular-file
`platforms/android/build.sh`; the same check gates the
post-clone validation. Mismatch fails closed with an
actionable error (remove the tool-owned cache directory to
re-download, or use explicit `KAIRUX_ROOT`); nothing is
silently deleted or reset, and trusted local checkouts are
unchanged. Regression tests build throwaway Git repos
(clean/modified/untracked/hook/hooksPath) in temp dirs.
Residual, documented: a same-user writer racing verification
is out of scope (already user-level code execution), and
ignored build residue without an execution role is not
flagged. H-06 (signing
credentials) = CONFIRMED and FIXED in M06.9C: the dev keystore
was created 0644 by `keytool` under the default umask (the
password file was already 0600 via `umask 077`). `build.sh`
now creates the config dir/keystore/password under
`umask 077` and tightens pre-existing *default* dev paths to
0700/0600 at signing time (explicitly configured locations
are never touched; failures are fatal). The existing
machine keystore was chmodded in place (same identity, no
regeneration) and verified by a successful signed build.
H-08 (Android app security): launcher `exported=true` +
`singleTask` are required behavior and stay; framework
manifests (host + probe) and the CLI template now share the
canonical secure defaults (`allowBackup="false"` +
`dataExtractionRules` excluding all cloud/device transfer,
`debuggable="false"`, `usesCleartextTraffic="false"`, no
permissions, launcher-only MAIN/LAUNCHER filter), verified
in packaged APK manifests via `aapt2 dump xmltree`.
targetSdk stays 33 for now: upgrading to 35 is deferred
(not a Play-policy question) because Android 15's enforced
edge-to-edge changes `NativeActivity` content-rect semantics
in ways that cannot be physically validated without an
Android 15 device (the authorized device runs Android 13;
emulators are forbidden by project policy), together with
16 KB page-size device validation. `KAIRUX_ANDROID_TARGET_SDK`
already allows developers with such hardware to raise it.
See distribution-contract.md for the canonical contract.
H-11 (CI supply chain) = CONFIRMED and FIXED in M06.9C:
actions/checkout pinned to commit `11d5960a` (v4.4.0) and
dtolnay/rust-toolchain to the `stable`/`1.88` branch-tip
commits at pin time, with readable version comments and a
workflow-level `permissions: contents: read`. H-12 (device identifiers)
= CONFIRMED and FIXED in the current tree (M06.9C): all
occurrences of the unit serial in tracked documentation were
replaced with generic authorized-device wording. Published
history still contains the identifier and was not rewritten,
per instructions.

M06.9D follow-up recorded in M06.9C (parser full-load path):
the 64 MiB `read_range` cap bounds only the lazy partial-read
path. `Data::get()` (full parse and cmap fallback) loads the
entire file with `fs::read`, sized by the actual OS file —
no declared-length trust, so no allocation-before-validation
defect — but a single huge font file is then resident whole,
and aggregate retention is bounded only by the downstream
caches (glyph LRU, atlas, parsed-font entries). Determination
for M06.9D: decide whether registration/discovery needs an
explicit full-font size budget; keep SEC-07 (device-lost) and
PLA-02 (Windows bitmap lifetime) tracked alongside the
Linux graceful-shutdown detach execution check, the JNI
exception-contract review, and the macOS physical-validation
limitation.

**Final classification (M06.9D acceptance; H-05/H-08 completed
in M06.9E, kairux-cli `811a190`).** H-01 FIXED
(opaque NativeSurface, compile-fail pinned). H-02 FIXED
(contained entries, exception clearing, poison circuit-breaker;
device-verified IME). H-03 FIXED (bounded reads). H-04 FIXED
(bounded GSUB expansion). H-05 OPEN (CLI cache integrity;
prepared plan, awaiting owner authorization for kairux-cli).
H-06 FIXED (creation + existing-path tightening, identity
preserved). H-07 VERIFIED WITHOUT DEFECT (ABI layouts match
NDK `jni.h`; GetEnv signature hygiene fixed). H-08 FIXED in
framework manifests (backup off; launcher/singleTask intact;
CLI template pending the H-05 authorization). H-09 FIXED
(detach/drop ordering + graceful-close device-verified with
validation layers clean). H-10 FIXED (Drop unmaps). H-11
FIXED (immutable action pins + read-only permissions).
H-12 FIXED in current tree (history not rewritten). H-13
FIXED (cross-checked for aarch64-apple-darwin only; physical
macOS validation still unavailable). SEC-07 PARTIALLY FIXED
(device-lost/OOM/surface-lost are fallback-eligible and Auto
re-executes on CPU with reason recorded; no in-place device
recreation). PLA-02 DEFERRED WITH JUSTIFICATION (ordering +
NCDESTROY removal mitigate; structural ownership fix needs
Windows hardware validation to land safely). Framework-core
acceptance does not extend to CLI distribution acceptance
while H-05 remains open.

Platform classification (evidence-based): Linux/X11 **interaction** (real
host, resize/DPI-scaled paths, XIM, hover/cursor/wake; visual verification
environment-limited, see framework-audit); Android **native-validated**
(physical Adreno 619 per README + this project's device sessions); Windows
**partial** (renders + primary click; no tick/key/wheel/resize); macOS
**partial** (same); iOS **none** (no directory, Unsupported branch).

### Public API & ui!

**API-01 — Functional/builder duality (P3, confirmed, M01).**
Root exports functional `column()/row()/button()/vertical_scroll()` + builders
`Column/Row/Button/VerticalScroll`; `row_or_column()` has no builder;
`container()/sized_box()/expanded()/center()` exist in `widgets::` but are not
root-exported while their builders are. Location: `core/view.rs:847-894`,
`widgets/mod.rs:182-209`, `lib.rs:38,58-73`. Fix: choose one canonical shape
per concept in M01 (keep other as deprecated alias one cycle).

**API-02 — `run_app` overload (P2, confirmed, M01).**
Root `run_app` = `app::launch(app)` (`lib.rs:31`); `app::run_app(config, app)`
is a different 2-arg function (`app.rs:26,69`). Same name, different
signatures at adjacent paths. Fix: single root entry (`run`/`launch`) and
rename the other. Acceptance: no two public `run_app` shapes.

**API-03 — `pick`→`pick_size_class` (P4, confirmed, M01).**
`widgets/mod.rs:136`; original name unreachable at root; conceptually
collides with `size_class()` methods. Fix: restore `pick` alias or rename
methods. Acceptance: one obvious name.

**API-04 — Four flex names (P4, confirmed, M01).**
`expanded(View)` fn, `Expanded` builder, `Flexible`, `View::flex(u32)`.
Fix: document or unify in M01 (tight-only vs tight/loose explicit).

**API-05 — Four Text entry points (P3, confirmed, M01).**
Root `text()/typography()/text_scaled()` (`lib.rs:89-107`), `widgets::text`,
`widgets::Text` builder **not at root**, `MaterialTheme::text()`.
Fix: root-export `Text`; deprecate fn trio over one cycle.

**API-06 — `spacing()` vs `gap()` (P4, confirmed, M01).**
Same setter in builders (`modifiers.rs:585-593`); `View` has only `gap()`.
Fix: add `View::spacing` alias or document deliberate split.

**API-07 — Four transition concepts (P3, resolved in M08.1+M08.3).**
`motion::Transition`, `SwitchTransition`, `NavTransition`, `transition_pair()`.
M08.1 consolidated the public vocabulary on `SwitchTransition`
(+ derived `SlideBack`): Navigator operations derive it via
`Navigator::transition_token`, the overlay host renders the
same kinds (Scale now scales), and `NavTransition` remains
the passive record. The legacy `motion::Transition` type
itself was removed in M08.3 (API-30; see its entry).

**API-08 — Naming collisions (P4, confirmed, M01).**
`typography()` fn vs `material::Typography` struct (case-only);
`State`/`StateStore`/`*State`/`ControlState` vocabulary overlap.

**API-09 — App skeleton types missing at root (P2, confirmed, M01).**
`AppConfig` and `Application` not root-exported (`runtime/mod.rs:54,195`),
nor `MaterialTheme`/`Scaffold`/`Text`. Minimal app needs `kairux::{app::…,
material::…, widgets::*}` imports. Fix: prelude tier (inventory §5 proposal).
Acceptance: 8-line skeleton compiles with only `kairux::prelude::*` (or root).

**API-10 — Trait doc pile-up (P4, confirmed, M01).**
Three doc blocks stacked above `services()` (`runtime/mod.rs:258-269`)
misattribute `take_focus_command`/`on_back` docs. Fix: redistribute.

**API-11 — No single root launch (P2, confirmed, M01).**
With API-02: `launch` reachable only as alias; no `run(config, app)` at root.
Fix under API-02 rename. (Kept as separate ID because ECO-04 templates use
`kairux::run_app(app)` shape — migration must update cli/web/examples
templates together, see ECO-04.)

**API-12 — `AppConfig` not constructible programmatically (P3, confirmed, M01).**
Private fields, no size/title constructor (`runtime/mod.rs:54-192`); apps must
parse rc text or mutate `Default`. Errors are Spanish `io::Error` strings
(also language-rule debt — AGENTS.md requires English docs; error strings are
user-facing, decide deliberately). `render_app` ignores backend preference
(API-34).

**API-13 — Stateful widgets not composable via `child()` (P2, confirmed, M01).**
Evidence: `Widget::build(self)->View` has no ctx (`widgets/mod.rs:42-44`);
`StatefulWidget` doesn't extend `Widget` (`widgets/state.rs:704-715`);
stateful widgets use inherent `build(ctx)` (Slider, TextField, Animated*
claim ctx.state yet impl neither trait) and must be pre-built manually
(`widgets/gallery.rs:31` pattern). `Focusable`/`Tooltip` impl neither trait.
Impact: mainstream composition fails for exactly the interactive widgets;
also the core blocker for `ui!` (UI-04). Fix: unify traits (e.g. ctx-aware
`Widget` with default delegating to `build`) in M01. Acceptance:
`Column::child(Slider…)` compiles and works; Focusable/Tooltip composable.

**API-14 — `build_with_context` mutability split (P3, confirmed, M01).**
`Button::build_with_context(&BuildContext)` (immutable) vs
`LayoutBuilder::build_with_context(&mut BuildContext)` (`button.rs:156`,
`layout_builder.rs:62`); neither matches stateful `build(&mut)`.
Fix: one convention in M01 trait unification.

**API-15 — `child()` append vs replace (P3, confirmed, M01).**
Append: Column/Row/Stack/Wrap. Replace: Container/SizedBox/Card/
VerticalScroll/SafeArea (second call silently replaces; documented
per-widget, same name). Fix: document prominently or rename single-child
slot (`content()`), keep `child()` for stacks. Acceptance: no silent loss.

**API-16 — `View`-only children (P3, confirmed, M01).**
`Center::new(View)`, `center(View)`, `container(View)`,
`sized_box(…, Option<View>)`, `expanded(View)`, `reveal(u16, View)`,
`Scaffold::new(View)`, `OverlayView::new(kind, View)`,
`MaterialTheme::card(View)` vs `Align::new(impl Widget)`. Fix: accept
`impl Widget` uniformly (source-compatible: `View: Widget`).

**API-17 — Slot naming chaos (P3, confirmed, M01).**
`label()` = String on Checkbox/Switch/Counter, `impl Widget` on
Slider/TextField; `title/subtitle/leading/trailing/helper/prefix/suffix`
elsewhere. Fix: slot glossary in M01 (label = text; `label_view`/content
slots distinct).

**API-18 — `From` vs `Widget` paths (P4, confirmed, M01).**
Only Align/Text/Center had `From<T> for View` in-tree (Text/Center per
audit); convention undocumented. Fix: document one composition path.

**API-19 — Animated widgets duplicate modifier subset (P3, confirmed, M07).**
`animation.rs:702-1053` hand-copies background/padding/rounded/elevation/
width/height/opacity/translation; any new modifier needs 3 edits (box macro,
stack macro, animated copies). Fix: macro-generated animated modifiers or
shared modifier struct in M07.
Resolution (M07.2, `1d842bc`): `animated_setter!`/
`animated_setter_some!`/`animated_common!` macros now generate
every animated setter (spec/child plus per-property targets)
across AnimatedContainer/Opacity/Size/Padding/Translation;
generated code is identical to the hand-written setters and
animation behavior/interpolation is unchanged (existing
animation suites green).

**API-20 — `themed()` split (P3, confirmed, M07).**
`Button/Card/ListTile::themed(&MaterialTheme)` vs
`Checkbox/Switch/TextField::themed()` no-arg (`button.rs:110` vs
`checkbox.rs:77`). Fix: one signature in M07.
Resolution (M07.1): one precedence contract (ADR-010 in
component-contract.md) instead of one signature — explicit
`themed(theme)`/`themed_with(theme)` > subtree theme >
application root > light defaults. Pure widgets now resolve
the context theme in `build_with_context` when variant/
control-styled (previously light defaults); stateful widgets
gained `themed_with` overrides over their context flag.
Unstyled legacy paths are pixel-identical.

**API-21 — Identity construction inconsistency (P3, confirmed, M01).**
`new(key, button_id)` positional for stateful widgets vs Button's optional
`.id(...)` (silently non-clickable without id). Fix: uniform identity rule
(setter with required-key diagnostics, or constructors everywhere).
Resolution (M07.2, `1d842bc`): stateful widgets keep positional
identity constructors. For `Button`, building without id and
without a callback now records an interaction diagnostic
(`BuildContext` counter → `BuildOutcome` → Runtime
`last_interaction_warnings` → `DiagnosticsInfo.interaction_warnings`)
instead of silently rendering a dead control; builds never
fail for this, and intentionally decorative visuals belong in
`Container`/`Text`. New `IconButton` takes identity and an
accessible label at construction (compile-time contract).

**API-22 — Length split `usize` vs `f32` (P3, confirmed, M03).**
Layout lengths `usize` logical px (`core/view.rs:702-751`,
`geometry.rs:70-181`) vs `TextStyle.size`, `WindowInsets`, `ViewportInfo`,
`Point/Vector/Rect`, slider ranges `f32`. Float literal `12.0` invalid for
spacing/padding/size; `size(12)` invalid for Text. Direct ui! blocker
(UI-06) and migration cost ECO-06. Fix: `Length`/`Insets` types in M03 with
`From<usize>`/`From<f32>` policy decided there.

**API-22b — (folded into API-22)** token unit mix is API-23.

**API-23 — Design-token unit mix (P4, confirmed, M07).**
`material.rs:30-36,53-58,136-142`: `SpacingScale` f32 vs Shape/Component
tokens usize. Fix: align in M07 design-system pass.
Resolution (M07.1): `ShapeTokens`/`ComponentTokens` are now
logical-pixel `f32` like `SpacingScale`; conversion to the
layout engine's integer logical pixels happens once at
consumption (`logical_px`, clamped/rounded). Elevation
(depth levels), opacity (alpha bytes) and motion (ms) keep
their domain units by design; raster-engine values were not
mechanically converted.

**API-24 — Color/ColorA split (P3, confirmed, M07).**
Opaque `Color` dominates widget APIs; `ColorA` only in drop_shadow/
gradients/Paint; no `From<Color> for ColorA` in setters. Fix: accept
`ColorA` (or `Into<ColorA>`) in paint setters in M07.
Resolution (M07.1): `From<Color> for ColorA` added;
`ComponentStyle`/`ResolvedStyle` store `ColorA` and their
setters accept `impl Into<ColorA>`; box-modifier `background`/
`outline` setters likewise. Opaque application is bit-identical;
alpha < 255 folds into group opacity (pressed-overlay alpha
into effective coverage) since core `View` surfaces stay
opaque — documented in `style.rs`/`modifiers.rs`. Gradient
stops and `ColorScheme` roles remain opaque `Color`.

**API-25 — Ids: Hash/allocator divergence (P3, confirmed, M01).**
`ButtonId` lacks `Hash` (`core/view.rs:28`) while ScrollId/OverlayId/
SemanticsId have it; all hand-allocated `u64` consts, no allocator type.
Fix: derive Hash on ButtonId; consider id allocator in M01 (also UI-05).

**API-26 — Hand-rolled bitflags (P4, confirmed, M01).**
`SemanticsActions(pub u32)` manual consts/methods (`semantics.rs:82-108`).
Zero-dep constraint makes this necessary; document as intentional.

**API-27 — Option-size duality (P3, confirmed, M03).**
`sized_box(Option,Option,Option<View>)` vs builder `width(usize)` vs
`BoxConstraints` Option maxes vs `AnimatedSize::width(usize)` — "None =
intrinsic" three ways. Fix with Length/Constraints in M03.

**API-28 — Bool vs argless setters (P4, confirmed, M01).**
`enabled(bool)` everywhere vs argless `stretch()/loose()/heading()`.
Fix: document convention (flags with values vs opt-ins) in M01.

**API-29 — Diagnostics half in/half out (P3, confirmed, M01).**
Root exports `GpuInfo` (50+ pub fields) + `LayoutDebugConfig` but not
`FrameStats`/`DiagnosticsInfo` (module-qualified only); `StateStore` root
but opaque (len/contains pub(crate)); `live_layout` root module with zero
root items. Fix: tier diagnostics in `advanced`/debug module in M01.

**API-30 — `motion::Transition` legacy (P3, resolved in M08.3).**
The `motion` module and its smoothstep implementation are deleted.
Internal consumers migrated to the authoritative infrastructure:
keyboard-scroll reveal evaluates `Curve::EaseInOut` directly, and
the Gallery reveal/Performance Lab drive an app-owned
`AnimationController` from `GalleryApp::tick`. A minimal `Copy`
compatibility adapter named `Transition` (easing delegated to
`Curve`, no second timing engine) remains in `widgets::animation`
solely so the published examples that store it by value
(brasa-cine, panel-escolar) keep compiling without unauthorized
changes to their repository; removal is conditioned on their
migration under separate authorization.

**DIAG-01 — Diagnostics propagation gaps (P3, resolved in M09.1).**
`gpu_time_ns` is never reset when a timestamp read is
unavailable, so stale device time can be reported;
the FrameStats reuse/error paths zero lifetime GPU
fields instead of propagating backend values; prep/
record/fence/readback durations, GPU errors and the
animation registry are missing from `DiagnosticsInfo`.

**DIAG-02 — Export redaction gap (P3, resolved in M09.1).**
Profile JSON claims no device identifiers yet emits the
GPU device name in plaintext; there is no redaction
helper or password/obscure concept anywhere, and
semantics/overflow labels carry plaintext text.

**DIAG-03 — Registry overclaim (P4, resolved in M09.1).**
Gallery registry lists a `FrameMetrics` type that does
not exist (percentiles live on `DiagnosticsInfo`);
profiling export exists on `Runtime` only.

**API-31 — `state::State<T>` legacy (P3, confirmed, M01).**
27-line wrapper (`state.rs:2-27`) root-exported; overlaps StateStore
vocabulary. Fix: deprecate/rename in M01 migration (templates use it —
ECO-04 blast radius).

**API-32 — `live_layout` tiering (P3, confirmed, M09).**
Public dev hot-reload subsystem (`.kui` DSL, `patch_live_layout`,
`live_view!` runtime-parsed) with zero root re-exports; purpose is CLI
tooling. Fix: move to `advanced`/tools tier in M01, keep ECO-05 contract.

**API-33 — Demo code in public facade (P3, confirmed, M01).**
`component_gallery` root-exported (`widgets/gallery.rs:21`);
`CounterWidget` "real consumer" example in lib; entire `pub mod gallery`
inside library crate. Fix: move demos out of facade (keep gallery binary
path working via examples launcher).

**API-34 — `render_app` divergence (P4, confirmed, M01).**
`app.rs:53-64` ignores backend preference (Frame::new) vs Runtime path.
Fix: route through same preference or document preview-only semantics.

**UI-01 — No `Button::on_click` (P2, confirmed, M02).**
Location: `widgets/button.rs:50-202`. Routing: `.id(ButtonId)` →
`Application::on_click` fallback (`runtime/mod.rs:233`) or
`ctx.bind_button` state bindings. Fix in M02: macro maps `on_click:` to
either binding (with UI-02 state synthesis) or id+match on app.
Resolution (M02): `ui!` maps `on_click: CONST` to the builder's
`Button::on_click(ButtonId)`; no macro-only routing invented.

**UI-02 — Bindings require pre-claimed state (P2, confirmed, M02).**
`widgets/state.rs:1399-1426`: `bind_button` without prior `ctx.state` claim
records `BindingWithoutState` and drops handler; closures must be
`'static + Send`, cannot capture `&mut App`. Fix in M02: macro must
synthesize key+state claim (needs declared state in sketch) or restrict
`on_click` to const-id routing (UI-03).
Resolution (M02): const-id only; closure forms are a targeted
diagnostic deferred to M04 binding-capture staging (no synthesized
state claims hidden in the macro).

**UI-03 — Sketch `on_click: START` semantics (P2, confirmed, M02).**
Const-id form maps cleanly to Application::on_click path; closure form does
not. M02 grammar must define both explicitly or reject closures with a
diagnostic. Acceptance: sketch compiles to id-routing; closure form either
works via synthesized state or errors clearly.
Resolution (M02): acceptance met — sketch compiles to id-routing
(tests/ui_macro.rs); closures error clearly per UI-02 above.

**UI-04 — `Widget` has no ctx (P2, confirmed blocker, M01→M02).**
`widgets/mod.rs:42-44`; `StatefulWidget` doesn't extend `Widget`;
parents eagerly `child.build()` at insertion, so ctx cannot thread through
nested `child()` chains. Any `ui!` expansion must emit bottom-up statements
with ambient ctx or M01 must introduce a ctx-aware trait convention.
Decision required in M01 before M02 grammar design.
Resolution (M02): explicit `ui!(ctx_expr; …)` form threads the
context with sequential reborrows; claim order equals source order.

**UI-05 — Identity policy vs synthesized keys (P2, confirmed, M01→M02).**
`widgets/key.rs:3-10` explicitly forbids auto-derived hierarchy keys
("would introduce order dependence", translated). Macro path-based keys would break
state on reorder/insert and still can't name ButtonId/ScrollId (no
allocator, API-25). Viable contract: explicit `key:`/`id:` props required
for stateful/interactive nodes; synthesis only for stateless ones.
Resolution (M02): macro requires explicit `key:`/`id:` (or ctor
args) for stateful widgets and `ScrollId` for `VerticalScroll`;
no keys synthesized. Allocator/scope limits deferred to M04.

**UI-06 — Std-only proc-macro constraints (P3, confirmed constraint, M02).**
Zero dependencies today (`Cargo.toml:12-13` empty); no proc-macro crate in
workspace; precedent `live_view!` is `macro_rules!` + runtime parse with
panics (`live_layout/inline.rs:27-32`). A std-only `proc_macro` parser must
hand-walk TokenTrees, type-check literals itself (API-22 split becomes the
parser's problem), and diagnostics degrade to `compile_error!` at coarse
spans. Alternative: `macro_rules! ui!` today (zero deps, runtime errors).
M02 must choose and document compile-time cost budget.
Resolution (M02): chose std-only hand-written `proc_macro` parser
(`kairux-macros`, zero dependencies); macro crate builds in ~0.8 s
cold / ~0.2 s incremental (isolated target dir, this machine).

**UI-02b — (folded)** bind_pointer/bind_text/bind_key/bind_back share UI-02.

### Gestures & scroll

**GST-01 — No gesture recognizers (P2, by-design absent, M05).**
Single tracked pointer everywhere; press duration unlimited (click on
release-hit, `engine/frame.rs:1275-1278`); no tap timing/long-press/
double-tap/pinch/multitouch/fling. Events carry no timestamps so timing
recognizers aren't expressible. Fix: arena per framework-audit §8 (extend
envelope with id/device/time, arbitrate in dispatch, timers via
tick/frame_wait like tooltip). Acceptance: synthetic id+timestamp tests.
*Resolution: recognizers in M05.2; the last missing piece — fling —
landed in M05.3 as elapsed-time ballistic physics (ADR-019) driven
from the arena velocity estimate, interruptible by a new contact and
bounded across nested containers. GST-01 is closed.*

**GST-02 — Pointer envelope lacks id/device/time (P2, confirmed structural, M05).**
`runtime/event.rs:156-177` (Down/Move/Up: no id/device/timestamp);
device only on Hover/Leave (`:189-196`); host-internal id never crosses
(`platforms/android/host/src/input.rs:51,56,107`).
Fix: extend envelope once; hosts translate only.

**GST-03 — Platform parity single-host features (P2, confirmed, M05).**
Android drag-scroll+slop (`input.rs:133-194`), no wheel; Linux wheel ±18
fixed px (`platforms/linux/mod.rs:476-482`), no drag-scroll; Win/macOS
pointer-down/up only. Fix: unify in runtime arena. Acceptance: drag on
button in scroll region cancels+scrolls identically in host-neutral tests.

**GST-04 — Nested scroll remainder discarded; doc contradicted code (P2, confirmed bug, M05).**
Location: `engine/frame.rs:1327-1342` (falls through to outer only when
inner offset unchanged; partial consumption returns, remainder lost);
doc in `widgets/scroll.rs` claimed no chaining (corrected in this audit
commit). No nested-scroll test exists. Fix: consume clamped portion,
recurse with remainder (recommended policy). Acceptance: nested test —
inner at limit → outer full delta; partial → outer remainder.

**GST-05 — Frame-level scroll/resize clears press bypassing Runtime cleanup (P3, confirmed, M05).**
`frame.rs:1336-1339` clears hit_areas/pressed; Runtime keeps stale
`capture_session`/hover (`runtime/mod.rs:3061-3066`, resize `:3231-3240`).
Fix: route through Runtime `pointer_cancel()` semantics. Acceptance:
wheel during slider capture ends session cleanly; subsequent Up inert.

**GST-06 — `hover_age` two clocks (P3, confirmed, M05).**
Clock from `now_hint` (dispatch/tick only) vs tick announcement path
(`runtime/mod.rs:1530-1539,1802-1805`); flush/rebuild at idle freeze age.
Fix: thread explicit now through snapshot or document tick-only semantics.
*Status after M05.3: still open by design. New gesture/scroll
deadlines use the anchored host clock (ADR-016, ADR-019) and do not
depend on `hover_age`; unifying the hover clock remains future work.*
*Resolution (M05.4, ADR-022): one runtime clock — the monotonic
maximum of dispatch/tick/flush observation instants — now backs
hover age, tooltip waits and build snapshots (flush advances it too,
so idle rebuilds no longer freeze the age). Host timestamps stay
exclusively in the ADR-016 deadline domain. Verified: tooltip waits
via `frame_wait`, announces once after the delay, and rests
(`frame_wait == None`) with no polling. GST-06 is closed.*

**GST-07 — Slider press does not focus (P4, by-design, M05).**
Opposite policies slider vs TextField (pinned by test). Arena design
question: capture winner should probably focus. Not a defect today.

**GST-08 — Capture monopolizes vertical drag (P3, confirmed behaviour, M05).**
Android capture branch precedes slop machine (`input.rs:520-536`); Linux
routes captured motion to bindings (`platforms/linux/mod.rs:512-517`);
pinned by `tests/textfield.rs:602-702`. Touch users must start drag
off-field. Fix (arena policy decision): vertical-dominant drag losable to
scroll recognizer, or document as policy. Acceptance: decided + tested.

**GST-09 — Hover device fidelity (P4, confirmed, M05).**
Android HOVER_EXIT hard-codes Mouse (`input.rs:502-505`); eraser→Pen
merged (`:483`); `PointerLeave` ignores device (`runtime/mod.rs:3059`).

**GST-10 — Linux held-drag emits Hover (P3, confirmed, M05).**
No binding → no capture → motion dispatches Hover overwriting hover target
while pressed remains (`platforms/linux/mod.rs:512-524`). Fix via arena:
motion while down is never Hover.

**GST-11 — Rectangle-only hit shapes (P3, confirmed, M05).**
`engine/surface.rs:31-36`; rounded/transparent/effects hit full rects;
Canvas transforms don't affect hit areas. Document as model limit or add
shape hits if design requires.
*Update (M06.2): transformed subtrees now hit-test exactly via
inverse mapping (rotated/scaled/mirrored shapes, nested
composition, transformed clips) — the transform half of this
finding is closed. Base shapes remain rectangular (rounded
corners and transparency still hit the full rect); that model
limit stands and is documented in the transformation contract.*

**GST-12 — Wheel units host-defined (P3, confirmed, M05).**
Linux ±18 logical px fixed (`platforms/linux/mod.rs:15,476-482`); Android
wheel untranslated; no smooth scrolling. Fix with GST-03 unification;
define delta units in envelope contract.

**GST-13 — Scroll offset clamping lossy (P3, confirmed behaviour, M05).**
Compositor writes back `min(offset,max_offset)` (`compositor.rs:259-269`);
shrink content → offset permanently clamped, regrow doesn't restore.
Same in VirtualList (`virtual_list.rs:225-226,431-434`).
Fix: preserve desired offset separately from clamped applied offset, or
document lossy policy. Acceptance: shrink-regrow restores position or docs say so.

**GST-14 — Public event/gesture enum compatibility (P3, confirmed, M05).**
Registered at the M04 baseline update (`ce005c0`). Adding variants to
public enums (`PointerPhase::Enter/Leave` in 07G) silently broke
downstream exhaustive matches: `editor-codigo` stopped compiling
(E0004) until M04-baseline hygiene restored it. M05 must define the
compatibility policy for public event/gesture enums (variant-addition
semantics, `#[non_exhaustive]` trade-offs, downstream example checks)
before the gesture engine grows these enums further.

### Tests

**TST-F1 — Pacing test anchors to real render (P3, confirmed fragile, M09).**
`tests/runtime.rs:1109-1141`: synthetic grid anchored at real render
instant (`scheduler.rs:138-152` notes frames there); assertions hold only
if build+render took ≲12ms. Fails under parallel load (observed repeatedly
this audit cycle; passes standalone). Fix: capture base after real render
(pattern already correct in `tests/textfield.rs:556-565`). Acceptance:
passes under `cargo test` full parallel run repeatedly (×5).

**TST-F2 — Reactive async sleep-polling (P3, confirmed fragile, M09).**
`tests/reactive.rs:367-487`: sleeps 2–140ms + 2s polls against real threads.
Fix: synchronous completion injection (test double for TaskHub) + one
labelled real-thread smoke test. Acceptance: no sleeps in async contract tests.

**TST-F3 — Synthetic ticks anchored at real now (P4, confirmed low fragility, M09).**
`tests/runtime.rs:964-1031,1144-1181`, `tests/accessibility.rs:624-704`,
`tests/animation.rs:440-849`, `tests/gallery.rs:323-332`. Mostly robust
(tooltip has ~200ms slack); fix opportunistically with F1 pattern.

**TST-F4 — Real-clock gallery tick loop (P4, confirmed, M09).**
`tests/gallery.rs:388-395`: elapsed per tick is real loop time.
Fix: accumulate synthetic now.

**TST-01 — Dispatcher regression duplicated (P4, confirmed, M09).**
`tests/runtime.rs:668` and `tests/interaction.rs:629` assert same contract.
Keep canonical named regression; fold unique assertions.

**TST-02 — Theme-restore trio (P4, confirmed, M09).**
`tests/theming.rs:88`, `tests/styles.rs:496,546`. Merge parameterized.

**TST-03 — Trivial-defaults cluster (P4, confirmed, M09).**
`runtime/lifecycle.rs:36`, gamma/hinting/quality defaults, paint defaults
part, scheduler defaults (~8 tests). Merge into per-module tables; keep
invalid-input asserts.

**TST-04 — Typography matrices near-duplicated (P3, confirmed, M09).**
128 typography unit tests; cache/manager variant-isolation repeats.
Table-drive. Acceptance: same contracts, fewer tests, no coverage loss.

**TST-05 — Equivalence harness repeated (P3, confirmed, M09).**
`widgets.rs`, `components.rs`, layout legacy test, styles equivalence.
One shared render-compare harness at densities {1,2,2.75}.

**TST-06 — Typography stub + manual visual (P3, confirmed, M09).**
`tests/typography/main.rs` empty `fn main`; `visual.rs` zero asserts,
writes PPM. Repurpose as harness entry or add checksum assertion.

**TST-07 — Bench has no gates (P3, confirmed, M09).**
`benches/pipeline_bench.rs` prints medians/checksums; no thresholds.
M12 should gate on checksum stability + documented scenario budgets,
not absolute ms.

**TST-08 — Zero host-loop coverage (P2, confirmed gap, M10).**
X11 loop (597+344 lines) 0 tests beyond `classify()` (9); Windows/macOS
0; Android activity/JNI/Java 0 Rust tests. Fix: extract pure translators
(touch translator pattern in android input.rs with 6 tests is the model)
and test those. Acceptance: per-host translator suites exist; loop itself
covered by manual/device checklist in M10/M12.

**TST-09 — GPU suite vacuous pass (P3, confirmed risk, M09).**
`tests/gpu.rs:104` early-returns without Vulkan → green CI that ran
nothing. Fix: report skipped count / fail in strict mode env.
Acceptance: Vulkan-less run prints explicit SKIP summary; strict env fails.

### Accessibility & ecosystem

**A11Y-01 — TalkBack spoken validation pending (P3, fixed, M10).**
Fixed 2026-12-23: with TalkBack 13.0 on Android 13, the Gallery overview
and Interactive screens were explored by touch, traversed by swipes into
scrolled-out content and activated by double tap, with speech synthesized
for each stop. The Accessibility screen was exercised through
`UiAutomation` actions. The engine draws the focus outline, checked on
the same device by touch exploration, swipes and double tap.
Original finding:
Internal tree + Android provider verified via `uiautomator dump` (07G);
TalkBack service absent on test ROM (`MiuiEnhanceTBService is not
installed`), enabling it needs device-settings authorization. Acceptance:
on a TalkBack-capable device, gallery a11y screen traversed/spoken with
actions exercised.

**A11Y-02 — No AT-SPI on Linux (P3, by-design absent, M10).**
Zero AT-SPI references; semantics internal-only by documented contract
(`widgets/semantics.rs:8-9`). Fix: AT-SPI2 bridge (own D-Bus protocol
code, zero deps) consuming the same tree. Acceptance: AT-SPI inspector
(or accerciser-equivalent) lists gallery nodes.

**A11Y-03 — Flat hierarchy, no change events, ScrollTo unsupported (P3, fixed, M10).**
Fixed 2026-12-23: the tree carries parents, focus, ranges, live and modal
state; `ScrollTo` works; the Android bridge sends change events. Evidence:
`tests/semantics_tree.rs` and a `UiAutomation` run on a physical device.
Original finding:
07G design: flat nodes under root; no structural-change events; `ScrollTo`
returns false rather than simulating. Fix: hierarchy + events in M10 if
screen-reader UX requires; acceptance: nested list semantics with events.

**ECO-01 — Website stale by 07G+07H.2 (P2, confirmed, M11).**
`kairux-web/src/data/vision.js:12,31,96` claim 07A–07F only; zero hits for
SafeArea/LayoutBuilder/07H/OverflowPolicy in web src; framework at 07H.2
(170 demos). Untracked worktree guides already cover 07G accurately.
Fix: update vision/content (EN+ES) + commit untracked guides. Acceptance:
web claims match framework HEAD capabilities.

**ECO-02 — No remotes for web/examples; web worktree 32 dirty (P2, confirmed, M11).**
`git remote -v` empty in both; web worktree risks losing untracked 07G
guide + previews. Fix: create remotes/push when authorized; commit worktree
after review. Acceptance: both repos have remotes and clean trees. (Audit
phase must not push — recorded as prerequisite for M11.)

**ECO-03 — Example inventories stale (P3, confirmed, M11).**
Web content lists 4, examples README 5; missing editor-vectorial (06D),
editor-codigo (06E), dashboard (06F), discord-client (07A–07D).

**ECO-04 — Template shape mirrored ×3 (P2, confirmed, M01).**
Identical Application/AppConfig/MaterialApp template in cli
`templates/app.rs`, web `src/lib/project.js` buildAppRs (header warns to
update "a la par"), and 8 example apps. M01 prelude/module moves without
shims break all three; web JS mirror fails silently (no compiler).
Fix: compatibility re-exports at old paths in M01 + update mirror/templates
in same phase. Acceptance: cli `new` project + web generator output +
examples build against new facade.

**ECO-05 — CLI coupled only to `live_layout` (P3, confirmed, M01).**
`kairux-cli/src/main.rs:1383` (3 fns, watch loop) + template hooks
(`live_value`/`save_reload_state`). Fix: freeze this contract through M01
shims. Acceptance: `kairux run android` hot-reload works post-M01.

**ECO-06 — Length migration surface (P3, confirmed, M11).**
Ejemplos `.padding(` 43 + `.spacing(` 50 + `.flex(` 13; Gallery `.spacing(`
156 + `.child(` 684 (transitive). Fix: `From<usize>` ergonomics in M03 types;
codemod budgeted in M11. Acceptance: counts re-grepped to zero legacy sites
or explicitly shimmed.

**ECO-07 — ui! impact binary (P3, confirmed, M02).**
Zero current usage; additive = free, replacement = rewrite of templates/
snippets (69 `.child(` in web snippets). Decision needed in M02 design:
additive-only recommended. Acceptance: decision recorded; templates migrate
only if additive contract keeps them compiling unchanged.
Resolution (M02): additive-only kept — `ui!` is a new macro export;
no template/snippet changed and all existing call sites compile
unchanged (full regression green).

**ECO-08 — Ejemplos don't exercise 07E/07F/07G/07H.2 (P3, confirmed, M11).**
Grep zeros across examples for Signal/Computed/TaskHub/Semantics/KeyChord/
SafeArea/LayoutBuilder. Only framework Gallery covers them (16-line
launcher). Fix: promote patterns into dashboard/discord when M01/M02 land.
Acceptance: at least one example per recent phase builds against new APIs.

**ECO-09 — No version pinning (P3, confirmed, M11).**
CLI git dep `branch="main"`, depth-1 clone, hardcoded `0.1.0` in generated
`kairux.toml`, path deps everywhere, zero tags; framework identity split
Cargo `0.1.0` vs pseudo-version `0.0.0-1w`. Fix: tag releases, pin
`rev=`/version in cli+templates+web. Acceptance: generated project records
real framework version/rev.

Resolution (HOTFIX-001): the framework baseline is `0.0.2` and the
CLI baseline is `0.0.2`; generated projects use the framework revision
recorded in `release.toml` by default. `KAIRUX_ROOT`
is retained as explicit local-development mode, while existing
application manifests and lockfiles are never rewritten by a CLI
update. No tag or release has been created.

Update (M06.2.1): the earlier revision `b752fb2` exists only locally
(the public API reports no such commit), so the earlier projection
referenced an inaccessible revision. `release.toml` is now the
canonical contract and records
`d181655e1df65090bb816bd8904c239fb839eee3`; the CLI and web projections
pin that revision.
Publication remains blocked on explicit owner authorization, and
remote acceptance must not be claimed until a clean resolution of
the recorded revision succeeds. See
`docs/modernization/distribution-contract.md`.

**ECO-10 — Discord header doc lag (P4, confirmed, M11).**
`discord-client/lib/src/app.rs:1` says 07A–07C; code implements 07D.

**ECO-11 — Web previews untracked/stale silently (P4, confirmed, M11).**
`tools/widget-previews.mjs` untracked; 42 webp previews unreviewed.
Fix: track tool; re-render on API changes; gate via web tests.

**ECO-12 — Translation-only dirty READMEs (P4, confirmed, M11).**
cli/examples README diffs are ES→EN only. Bundle with ECO-01/03 content fixes.

**ECO-13 — Placeholder SDK path in web-generated projects (P3, confirmed, M11).**
Registered at the M04 baseline update (`ce005c0`). The web generator
(`kairux-web/src/lib/project.js`, `DEFAULT_SDK_PLACEHOLDER`) emits
`path = "/ruta/a/tu/checkout-kairux"` in generated `Cargo.toml` /
`kairux.toml`; a freshly generated project (observed: `~/Downloads/mi-app`)
fails `cargo metadata` ("no matching package named `kairux`") and every
editor diagnostic until a human edits the path. M11 must eliminate
placeholder dependencies from web generation (real/skipped dependency,
prompted SDK path, or vendored reference) so generated projects load.

**ECO-14 — No generated-project validation (P3, confirmed, M11).**
Registered at the M04 baseline update (`ce005c0`). Neither the web
generator nor the CLI validates its output: neither `cargo metadata`
nor `cargo check` runs over a freshly generated project, so placeholder
deps (ECO-13), template API drift and broken paths ship silently.
M11 acceptance: the generation pipeline (web + CLI) validates each
generated project with `cargo metadata` and `cargo check` before
presenting it as ready.

**ECO-15 — Legacy Spanish in framework artifacts (P3, confirmed, M11).**
Registered at the M04 baseline update (`ce005c0`) together with the
permanent English-first policy (`AGENTS.md`, `32f49a1`+). Audit at
registration: 1828 lines with Spanish diacritics across 120 files
(`lib/src` 1355, android host 99, linux platform 49, tests ~350,
benches 9), plus accent-free Spanish prose in doc comments and
Gallery/Performance Lab UI strings. Normalization proceeds in
dedicated commits by subsystem (runtime/widgets first as they are
touched, then engine/typography/platforms, tests, and finally
Gallery UI strings), preserving meaning, identifiers, finding/ADR
IDs and commit references; public identifiers are never renamed
for language reasons without a compatibility decision. Acceptance:
no Spanish technical content remains in framework source, docs or
Gallery strings (in-app example content stays as-is per language
policy), verified by the same diacritic/keyword audit returning
zero outside historical quotations.

---

## M00.1 resolutions (Critical Stabilization)

Intervened findings only; each closes when its acceptance criteria above are
met by the cited commit. Full suites after M00.1: default features
**697 passed / 0 failed**, `--features vulkan` **740 passed / 0 failed**
(includes the 16-test GPU suite on a Vulkan-capable RADV host), release
`layout_debug` 17/17, Android host unit tests 17/17, clippy at the
9-warning baseline in dev/release/vulkan profiles.

### SEC-01 — **Fixed** (`fe4aca5`)
- Previous: `cb_on_destroy` cleared `HOST_STATE` and freed `HostState`
  without `HOST_LOCK`; `wake_from_worker` dereferences the pointer under
  the lock — destroy could free memory an in-flight wake was using.
- Root cause: missing lock discipline on exactly one lifecycle path; the
  wake side's comment claimed symmetry that did not exist.
- Correction: `detach_host_state_for_destroy` unregisters the global and
  swaps `activity.instance` to null under `HOST_LOCK` (short critical
  section), returns the raw pointer; the `Box` drop (including
  `runtime.terminate()`) happens outside the lock, so app `Drop`
  reentrancy through JNI entries sees null state instead of deadlocking.
  Every accessor loads the pointer only under the lock, so after detach
  no thread can obtain it; in-flight closures finished before detach
  acquired the lock.
- Evidence: cross-compile via `platforms/android/build.sh host`; physical
  Adreno 619: Reactive-screen background tasks completing via worker wake
  (`Estado async: ok: hecho`), three destroy/recreate cycles through
  Recents with tasks in flight, zero crash/Vulkan-error lines in logcat,
  process healthy afterwards.
- Residual risk: ASan/UBSan device run not performed (no sanitizer build
  available here); the argument above is construction-proof plus device
  stress, not a sanitizer report. SEC-03/04 (JNI exceptions, panics across
  JNI) remain open in M10.

### SEC-02 — **Fixed** (`fe4aca5`)
Install-failure branch now calls `clear_host_state()` before freeing the
state. Evidence: code path + device lifecycle above (repeated installs).

### REN-01 — **Fixed** (`a770d23`, test wiring `fb9088f`)
Opacity mixed into `layout_hash`, `paint_hash` and shallow fingerprint.
Test: `image_opacity_change_invalidates_reuse` (opacity-only change →
`!reused_frame` and blended pixels differ). Residual: none known.

### REN-02 — **Fixed** (`a770d23`)
`hash_commands` now mixes `Paint.opacity/blend_mode/fill_rule/cap/join/
miter_limit` and the full mask linear transform. Tests: per-field hash
inequality + mask-transform inequality (`engine/commands.rs`).
Residual: font generation/raster-config absent from retained-layer key
(suspicion noted in finding) remains for M06.

### REN-03 — **Fixed (propagation); recovery partial** (`1a55cf3`)
- Previous: GPU `execute`/`execute_partial`/`finish_frame` swallowed all
  errors and returned `Ok`.
- Correction: explicit error-class contract (documented at
  `gpu_error_fallback_eligible`): scene-unsupported still rejects
  pre-execution; device-lost/OOM/surface-lost/pool-exhaustion are
  fallback-eligible — under `Auto` the Frame transitions permanently to
  CPU and re-executes the same list once; strict `Gpu` propagates the
  error; font/loader/symbol/other codes propagate in all modes.
  Present/readback failures in `finish_frame` defer to the next
  `execute` instead of vanishing; `OUT_OF_DATE`/`SUBOPTIMAL` keep their
  internal recreate path.
- Evidence: classification unit test (all classes); full Vulkan suite
  (740) green on RADV; no device-lost fault injection exists (no harness)
  — the Auto re-execution path is code-reviewed + unit-classification
  tested, not fault-injected.
- Residual (M06/M10): swapchain recreation on surface-lost (currently
  fallback instead if eligible), fault-injection harness, REN-09 pool
  exhaustion surfacing (errors now propagate, planner estimators remain).

### REN-04 — **Confirmed by construction, elevated to P0, fixed** (`1a55cf3`)
- Previous: suspicion. Construction proof: `execute_present` waited only
  the current slot's fence before `prepare_vertices`/`upload_vertices`
  host-wrote shared vertex/text buffers and buffer replacement could
  destroy them, while the other slot's submission could still be in
  flight reading them.
- Correction: all slot fences are waited before prepare in present mode.
  Recording/submit/present still pipeline after upload; the upload phase
  serializes (throughput cost accepted for correctness).
- Evidence: code-path proof (shared buffers + single-slot wait) plus
  sustained present-mode animation on physical Adreno 619 (Performance
  Lab Animation scenario, 1000-count scene, ~35 s across captures, zero
  Vulkan-error/crash log lines). Vulkan validation layers were not run
  (unavailable here); the original corruption was therefore not
  reproduced — closure rests on construction proof + fix + clean stress.
- Residual (M06): per-slot upload buffers to restore pipelining; first
  reproduce-check with validation layers when available.

### RT-01 — **Fixed** (`2f0c72c`)
Pending slot is now `PendingSlot { rank, epoch }`; clears/downgrade are
epoch-guarded at every call site (flush, render, viewport/keyboard
rebuilds, click rebuild). Batching/merge semantics unchanged; the 07G
downgrade contract intact. Test: mid-build signal set survives the
consuming flush and renders on the next one. Residual: none for the
single-slot model; granular rebuild remains RT-22/M04.

### RT-02 — **Fixed** (`2f0c72c`)
The signal invalidation notifier now also calls `TaskHub::wake()` (made
`pub(crate)`) after merging, so idle hosts (Linux `select`, Android frame
requests) wake for worker-thread sets. Test: counting wake callback +
worker-thread `Signal::set` → wake received, pending = Rebuild.
Residual: hosts without an installed wake callback still rely on their
tick cadence (documented host contract).

### TYP-01 — **Partially fixed** (`994bd17`)
- Previous: unmapped char → `MissingGlyph`/`GlyphNotFound` → whole frame
  failed (codified by test).
- Correction: same-font `.notdef` (gid 0) substitution in text layout and
  `glyph_for_char{,_at}`; original scalar retained for byte offsets/
  selection/cursor, so measure/paint stay continuous. No emoji/CJK/
  shaping/bidi support is claimed.
- Evidence: layout unit test (A😀B → middle glyph id 0, char preserved);
  runtime contract test updated (startup+render succeed, commands
  emitted); typography/editing/textfield suites green.
- Residual (M06): per-glyph cross-font fallback chain (needs shaping
  infrastructure, TYP-02); `.notdef` outline quality is font-dependent.

### GST-04 — **Fixed** (`6282d01`)
`scroll_vertical_id` consumes clamped portions innermost-first and chains
the remainder outward; returns innermost moved id. Test: nested regions
(100px delta → inner 70 + outer 30). The inaccurate "do not chain" doc in
`widgets/scroll.rs` was corrected in M00 (code always chained at-limit;
remainder was lost).

### RT-09 — **Fixed** (`38dcf2d`)
`configure()` resets `cycles_left` only when the repeat spec changes.
Test: `Times(2)` completes under per-frame re-configure.

### REN-16 — **Fixed** (`98377c4`)
CPU `begin_layer` degrades to empty layers at depth ≥ 8 (mirrors GPU
planner). Test: depth-12 magenta fill never reaches the framebuffer,
depth-1 fill does.

---

## M01 resolutions (Public API Architecture)

Design contracts live in `docs/modernization/public-api-spec.md`,
`component-contract.md` (ADR-001…005) and `api-migration.md` (compat
matrix). Commits: `12b4714` (ARQ-03 type moves + `ButtonId: Hash`),
`2c2ddbb` (component contract), `fb485d0` (launch/prelude/facades),
`b51e90b` (Gallery accessibility migration to `child_ctx`).

- **ARQ-03 — Fixed.** `WidgetKey`, `WindowInsets`, semantics types and
  `RgbImage` now live in `core`; `grep crate::widgets lib/src/core/`
  returns nothing. Historical paths are re-export shims.
- **API-13/UI-04 — Fixed (ADR-001).** `CtxWidget` + `child_ctx` compose
  stateful widgets inside any container without manual pre-building;
  dual-blanket coherence conflict (E0119) resolved via a defaulted
  `Widget::build_with_context` + explicit delegating impls. Zero added
  allocation/erasure (same builds, same order).
- **API-02/09/11/12 — Fixed.** Root exports `Application`/`AppConfig`;
  `app::run_app` → `run_with_config` canonical + deprecated alias;
  `App` builder adapter + `AppConfig::with_title/with_dimensions`;
  `AppError` alias.
- **API-16 — Fixed.** `Center::new`, `Scaffold::new/app_bar`,
  `OverlayView::new` accept `impl Widget` (source-compatible widening).
- **API-25 — Partially fixed.** `ButtonId: Hash` derived; id allocator
  deferred (ADR-002).
- **API-29 — Fixed.** `FrameStats`/`DiagnosticsInfo` root-exported;
  diagnostics tiered under `kairux::debug` (prelude excludes them).
- **API-01/04/08/15/17/18/21/26/28 — Documented** (spec §§4–5, ADR-002):
  canonical shapes and slot glossary fixed; code semantics intentionally
  unchanged where documented (append vs replace, legacy fn layer).
- **API-14 — Resolved by convention** (ADR-001): one
  `build_with_context` name; `Button`'s immutable-snapshot inherent
  remains as the documented read-only exception behind the trait method.
- **API-31 — Deprecated-by-documentation**; `#[deprecated]` + removal in
  M08 with API-30 (consumers identified in api-migration.md).
- **API-33 — Deferred**: demo code stays in the facade until the
  examples launcher path is renegotiated (M11); documented, not removed.
- **API-34 — Documented** (spec §2 headless semantics); unification deferred.
- **UI-01/02/03 — Contract specified** (ADR-004): const-id routing now
  (`Button::on_click` alias), closure synthesis specified for M02/M04.
- **UI-05 — Decided** (ADR-002): explicit keys required for
  stateful/interactive `ui!` nodes; no synthesized hierarchy keys.
- **UI-06 — Options documented** (spec §7): stdproc-macro vs
  `macro_rules!` decision is M02's, with M03 `Length` as entry criterion.
- **ECO-04 — Partially fixed**: every old path still compiles (shims);
  template/mirror migration is M11 work, inventoried in api-migration.md.
  **ECO-05 — Preserved**: `live_layout` contract untouched by M01.

---

## M03 resolutions (UI Construction & Layout Engine)

Contract home: `docs/modernization/layout-contract.md` (ADR-L1…L7).
Commits: `e034c05` (Length), `f616144` (constraints/cache/flex),
`dcae87e` (coherence/inspector/LayoutBuilder), `56c2b93` (VirtualList).

- **LAY-02 — Fixed.** Bounds are `Option` end-to-end; `Some(0)` is a real
  zero (flex pool exhaustion measures 0 for Image/Custom and wraps
  per-character for Word text); only the compat `measure()` wrapper maps
  its historical `0` to unbounded. Cache key distinguishes the sentinel.
  Note: `RowOrColumn`/`Wrap` intrinsic sizes changed accordingly
  (unbounded probe = row/single-line); composition test updated with
  rationale, not weakened.
- **LAY-01 — Fixed.** Minimums propagate (Box fields, SafeArea deflated
  pads), measured sizes clamp to offered minimums, flex shares respect
  per-child minimums in measure and arrange (total-advance semantics),
  LayoutBuilder receives real local minimums (test captures 33).
- **LAY-03 — Fixed** via offered-maximum non-clamping (documented) +
  inspector-vs-constraints (LAY-04). **LAY-04 — Fixed**: inspector
  compares extents against both allocated rect and offered constraints
  (test: 500px content in 100px frame reports 400px spill).
- **LAY-11 — Fixed**: exact safe-inset bits in cache key (no
  quantization collision), mins in key, `set_default_family` bumps font
  generation. LAY-17/18 (hash/allocation cost) remain open perf items
  for M09-gated measurement; no speculative optimization landed.
- **LAY-09 — Fixed**: bounded Column flex children re-measure at their
  height share (mirroring horizontal); grow-only contract and loose-fit
  semantics documented (ADR-L4). **LAY-10 — Documented/pinned**
  (intrinsic matrix in layout-contract; no `intrinsic_size_at` yet).
- **LAY-15 — Fixed** for text (paint wraps at measured width; test
  proves second-line ink inside the measured column after a wider
  flex allotment). `CustomPaint::paint` still receives no rect — trait
  change deferred to M06 (documented in ADR-L1/L7 notes via contract).
- **LAY-04/05/07/13 — Fixed/documented**: zero-height Scroll reported
  (degenerate subtrees visited in debug); left/top attribution narrowness
  documented (M09 may refine). Reveal probe uses sized measure.
- **LAY-06 — Fixed**: overlay layers excluded from Stack extent;
  `stack_position` outside `Stack` debug-asserts.
- **LAY-08 — Fixed** (in `f616144`): Scroll measure returns capped width.
- **LAY-16 — Fixed**: flex VirtualList sizes its window from the
  measured allotment (LayoutBuilder probe key), explicit height and
  non-flex 320 default preserved; test asserts List bounds height 180
  in a 180px frame with bounded row builds.
- **LAY-20 — Partially addressed**: engine contract verified by existing
  SafeArea suite (nested/density/keyboard/no-double-count); Scaffold/
  AppBar options and overlay-barrier band behavior remain M07.
- **LAY-21 — Documented** (constrained.rs + ADR-L7): min-wins,
  content-box vs outer `View::width`.
- **LAY-22 — Decided**: no Grid in M03 (documented non-goal + contract
  sketch in layout-contract); sizing APIs consolidated via `Length`
  (SizedBox exact documented exception). Dead `BoxConstraints` helpers
  retained as tested public API (removal would be M11-coordinated).
- **API-22/27 — Fixed** by `Length` + `From` conversions (ADR-L1);
  padding/gap stay whole-px by design (ADR-L3).
- **RT-12 — Fixed**: ≤2 correction convergence loop in both startup and
  rebuild paths, warn-once on non-convergence (debug), stable-allotment
  fast path unchanged. **RT-13 — Fixed**: measure errors surface (warn
  once, keep previous constraints — never silent empty), duplicate
  builder keys fail the build, stale constraints pruned.


## M04 resolutions (Reactive Component Runtime)

Contract home: `docs/modernization/public-api-spec.md` §§3–6 and
`docs/architecture/glossary.md` (rebuild vs recalculation,
invalidation vs damage). Baseline at entry: `ce005c0`.
Commits: `aff2d15` (TaskHub + reactive identities), `1b9ca1e`
(staged rebuilds + coalescing), `6c6940e` (outcomes/focus/
reconcile), `4b512b3` (ARQ-02 split), `eea463d` (RT-22 stage 1).
Final verification: `cargo check --workspace --all-targets`,
clippy `-D warnings` all-targets (default and `--features
vulkan`) all clean; full regressions **734 passed** (CPU) /
**777 passed** (Vulkan), zero external crate dependencies.

- **RT-04 — Fixed**: `TaskHub.controls` entries are removed at
  first delivery processing; sinks were already removed.
- **RT-05 — Fixed**: signal/computed identities are monotonic
  cell ids (never addresses), and generation entries are evicted
  when a sink applies its completion (`evict_generation`).
- **RT-06 — Fixed**: worker panics are caught and delivered as
  `Error("task panicked")` completions (generic message by policy;
  the default hook still logs the panic message); a panicking sink is isolated per
  completion so following completions still deliver.
- **RT-07 — Fixed**: bounded pool (4 worker threads, 1024 queued
  jobs) replaces thread-per-task; `Runtime::terminate` and hub
  drop shut the pool down and cancel tokens; spawns after
  shutdown or over the queue cap fail with an Error completion.
- **RT-08 — Fixed**: delivery coerces any outcome to `Cancelled`
  when the control flag is set before drain, regardless of
  queue order; cancel-before-drain always ends `Cancelled`.
- **SEC-12 — Fixed**: pool jobs and `spawn_into` sinks capture
  `Weak<HubInner>`; an in-flight task no longer keeps the hub
  alive (weak-pointer test).
- **RT-10 — Fixed**: `pointer_down_inner` runs the pointer
  binding and focus association, then rebuilds at most once
  (counting-build test).
- **RT-11 — Fixed**: reconcile computes child layout hashes
  once per stack level and reuses paired hashes in recursion;
  `SafeArea` children are recursed and counted. "Unchanged"
  remains layout-hash equality by design (paint-only changes
  count unchanged; counters are statistics only, documented).
- **RT-15 — Fixed**: `Computed::identity()` from the cell's
  monotonic id; `observe_computed` no longer uses the handle
  address, so temporaries at reused stack slots cannot collide.
- **RT-17 — Fixed**: multi-pass rebuilds stage root, registries
  and a focus shadow and commit atomically after the final
  pass; a failing later pass leaves the applied root untouched
  (acceptance test). The diagnostics snapshot now runs before
  the store is taken, so `retained_states` is real.
- **RT-18 — Fixed**: `flush_inner` returns `(rendered, rebuilt)`
  sampled after its drain; `tick` uses it; `Resumed` drains
  queued completions before sampling its outcome;
  `drain_async` is a no-op after termination.
- **RT-19 — Fixed**: the invalidation notifier recovers a
  poisoned pending mutex uniformly (`into_inner`) instead of
  silently dropping merges. Runtime-side sites already used
  uniform recovery.
- **RT-20 — Fixed**: `return_focus` is consumed only when the
  restore actually happens (temporarily absent/disabled saved
  destinations survive to later builds); duplicate `button_id`
  destinations resolve deepest-overlay-first, then registration
  order (unit tests).
- **RT-21 — Fixed**: `Signal::with/update` and `Computed::with`
  closures run under documented lock rules with debug-build
  reentrancy guards (thread-local access tracking); clone-out
  via `get()` is the documented escape hatch.
- **ARQ-02 — Fixed**: `runtime/mod.rs` 3416 → 1583 lines;
  diagnostics snapshot, pointer/keyboard/IME dispatch, focus
  facade, scheduler/tick, resize/viewport and construction
  extracted to sibling modules behind the same `Runtime` impl
  (`diagnostics`, `pointer`, `focus`, `scheduler`, `viewport`,
  `constructor`). No public API change; suites green.
- **RT-22 — Partially implemented (stage 1 only)**: dirty-key
  capture from `observe()`/`signal()` landed (shared dirty set,
  per-rebuild snapshot, `ctx.dirty_signal_count()`, observed
  identities in `BuildOutcome`/`last_observed`). Retained
  subtree factories, per-key registry slices and context
  snapshot/restore at element position are **not** implemented;
  every rebuild still runs the whole application build. The
  M04 exit criterion "subtree rebuilds skip unrelated
  subtrees" is therefore not met and RT-22 remains open for a
  dedicated staging phase. No second runtime was introduced.
- **TST-F1 — Fixed in passing**: the pacing test now anchors
  its synthetic grid after the real render; the runtime suite
  passes repeatedly (3 consecutive runs) and standalone.

## M04.2 evidence — Component Identity & Declarative Events

Baseline `0ca8066`. ADR-006/007 in `docs/modernization/component-contract.md`
and `reactive-runtime-contract.md` supersede the M02 closure deferral.

- **UI-01/03/04** remain compatible: direct `ButtonId` events still
  route through the dispatcher. `Widget`/`CtxWidget` are unchanged.
- **UI-02/05, API-25**: `1302c45`, `cab95b8`, `afec673` implement
  explicit scopes and owned button handlers. No synthesized state.
  Compile-fail cases cover missing context, ambiguous routing and escaped
  borrows. Existing state-bound pointer, keyboard, text and back APIs
  still require typed claims. The managed allocator is for clicks only.
- **RT-05**: `f20809c` fixes generation reuse when an older operation
  outlives delivery, eviction and a new operation on the same signal.
  Verified with two gated workers and a third delivery.
- **RT-17**: insertion rollback and final-pass reclamation now extend
  to the shared store. This does not undo mutations to existing values.
  Dirty identities survive a failed rebuild. Unmounted claims release
  notifier leases; captured user handles can still own their data.
- **Evidence**: `tests/component_events.rs` exercises stale frames,
  replacement, cleanup, budget rejection, disabled/modal behavior,
  panic propagation, failed focus correction and service publication.
  The Gallery scenario (`b8ca9ce`, English normalization `b4c563e`)
  was also exercised on physical Android arm64, Adreno 619: reverse
  retained Blue 2 and Amber 1; removal and restoration produced Blue 0,
  Amber 1 and shared total 3. Gallery identified Vulkan; host resize
  logs reported CPU mirror. No direct presentation claim.
- **RT-22 remains open**: no retained regional factories or verified
  skipping of unrelated builds. M04.3 entry requirements are design only.

Validation at `afec673`: workspace tests **743 default / 786 Vulkan**
(zero failed, three ignored documentation examples per configuration).
Workspace all-targets check and Clippy with `-D warnings` in default and
Vulkan configurations passed. The dependency tree contains only the
framework and its internal macro crate. The scoped counter and contextual
actions examples also compiled against the local library with stable Rust.

## M04.3 resolutions — Granular Component Rebuilding

Baseline `39c2ae1`. ADR-008 in `docs/modernization/component-contract.md`;
contract in `docs/modernization/reactive-runtime-contract.md`.

- **RT-22 — Fixed for explicit retained boundaries.** Owner-tagged
  registries, cell-to-owner planner index, marked subtree replacement in
  the existing tree, per-boundary transactional commit (registries,
  allocator merge, recomputed global retention) and recorded root
  fallback. `tests/regional.rs` proves with execution counters: single
  counter updates skip root and sibling; shared signals rebuild exactly
  their subscribers; nested ancestor/descendant requests deduplicate;
  failed regional builds preserve the applied region and binding;
  invalidation during execution is consumed in bounded rounds; worker
  completion rebuilds only the async region; parent properties, local
  theme and scoped services stay correct across regional rebuilds.
- **Explicit limits, not hidden**: boundaries registering focus
  destinations, LayoutBuilders or virtual windows, targets intersecting
  live-layout/live-text patches, focused keys claimed by a target, any
  root-owned dependency, unowned identities and duplicate explicit
  bindings fall back to the root rebuild with a recorded reason.
  Layout recalculation and rasterization remain whole-tree; no FPS or
  percentage claim is made from build-only timings.
- **Measurements** (build timer only, debug profile, CPU backend
  config, 40 retained counters, 15 samples each after warmup):
  regional median 0.106 ms / p95 0.168 ms versus forced root median
  1.281 ms / p95 1.847 ms; root executions unchanged during the regional
  loop, sibling factory executions unchanged, 0 fallbacks, 40 retained
  factories. Harness: `regional_build_measurements` (ignored test).
- **Physical Android evidence** (the authorized physical POCO device, arm64, Adreno 619;
  Gallery reports Vulkan, host resize logs report CPU mirror — no direct
  presentation claim): tapping Amber advanced only Amber's factory
  counter and the shared-total region while the displayed root-build
  count stayed unchanged; Reverse and Restore took the root path,
  preserving Amber's count, resetting restored Blue to 0 and keeping
  the shared total. Screenshots: `/tmp/opencode/m43-reactive.png`,
  `m43-amber3.png`, `m43-restored2.png`.

Validation at `1708d2b`: workspace tests **754 default / 797 Vulkan**
(zero failed; four ignored — three pre-existing documentation examples
plus the measurement harness). Workspace all-targets check and Clippy
with `-D warnings` in default and Vulkan configurations passed; the
dependency tree still contains only the framework and its internal
macro crate.

## M04.4 resolutions — Runtime Integration & Acceptance

Consolidated report: `docs/modernization/m04-acceptance-report.md`.
Corrections in `646d768`, acceptance coverage in `ed596cd`.

- **Completion delivery bounded (ADR-009).** The delivery queue was
  unbounded while submissions were capped. It is now capped at 1024
  with worker backpressure; UI-thread producers deliver synchronously
  instead of blocking; admission is atomic under the job lock;
  shutdown/drop releases blocked producers cooperatively. Verified at
  100/1,000/10,000 submissions and under occupied-pool overload: every
  submission reaches a terminal state and control/sink/generation
  registries drain to empty.
- **RT-03 — Fixed (epilogue).** `with_state_mut` re-requests a frame
  when completions are pending, guarded by window presence and active
  lifecycle. Physical validation: background-task success and failure
  both arrived with no further input; HOME/relaunch resumed the same
  process with state intact; no logcat panics. Residual destroy-time
  races remain M10.
- **Regional transactions are per boundary** (documented in the
  acceptance report): an earlier region stays applied when a later
  one fails; the fallback root observes that coherent hybrid;
  recovery proceeds regionally. Covered by
  `partial_plan_commits_per_boundary_then_recovers_coherently`.
- **Lifecycle/resource evidence.** Removed retained factories drop
  their captures (nested included, drop-counter proof); 25
  create/remove cycles and 100 task cycles return every structural
  count to its bound; concurrent signal updates are deterministic
  (8 threads × 250); self-advancing regions stop at the round limit
  with `Rebuild` still pending and converge on later flushes; idle
  runtimes report no frame wait and wake immediately on queued work.
- **Interop.** Application-owned loopback service over real TCP
  round-trips through ServiceRegistry → callback → TaskHub → signal →
  regional rebuild with zero added dependencies.
- **Known limitations carried forward** (classified in the acceptance
  report): focus/LayoutBuilder/VirtualList boundaries and
  live-patch intersections keep the root fallback; Android presents
  via CPU mirror (M06); residual Android lifecycle edges (M10).

Validation at `ed596cd`: workspace tests **767 default / 810 Vulkan**
(zero failed; four ignored — three pre-existing documentation examples
plus the measurement harness). `cargo check --workspace --all-targets`
and Clippy `-D warnings` (default and `--features vulkan`) clean; the
dependency tree still contains only the framework and its internal
macro crate.

## M05.1 resolutions — Pointer Input & Gesture Arena

Contracts: `docs/modernization/input-contract.md` (ADR-010…013) and
`docs/modernization/gesture-contract.md` (ADR-014). Implementation:
`3a0547e` (envelope + arena), `30f7523` (hosts), `9a6ed78` (tests +
Gallery), `5b13822` (finger-follow sign + Android action-index bits).

- **GST-02 — Fixed.** Every pointer event now carries stable
  `PointerId`, `PointerDevice`, monotonic `time_us` and modifiers.
  Android supplies its stable per-contact ids (never array indices),
  tool types, event time and meta state; Linux supplies X11 time and
  modifier masks. No platform measurement is fabricated (pressure is
  not represented).
- **Gesture Arena — implemented and arbitrating.** Per-contact
  arenas register tap / axis-drag / vertical-scroll participants
  from the initial hit path; first claim wins deterministically
  (registration order, dominant axis, vertical tie-break), losers are
  rejected permanently, and rejected taps never click.
  `tests/gesture_arena.rs` proves tap preservation, tap cancellation
  by scroll, slider capture continuity/horizontal win, vertical
  takeover revoking capture (GST-08 policy), excursion rejection,
  independent simultaneous sequences, cancel cleanup, hover-under-
  press suppression (GST-10), nested remainder chaining through the
  drag path (GST-04), and configurable slop.
- **GST-03/05/08/10 — Fixed/decided** as recorded in the register.
- **GST-14 — Policy applied (ADR-013).** The envelope extension is a
  documented source break with constructor migration helpers; all
  in-repo sites migrated mechanically. `editor-codigo` migration is
  recorded for M11; secondary repositories untouched.
- **Physical Android evidence** (the authorized physical POCO device, arm64, Adreno
  619; Gallery identifies Vulkan, presentation is CPU mirror per
  M06): cold start renders; finger-follow vertical drags scroll the
  overview and inner regions; the Gallery arena demo counts a tap
  (`Arena clicks: 1`) and scrolls its box on a button-start drag
  without a second count. Simultaneous-contact independence is
  proven at the contract level with synthetic sequences —
  **not** claimed as physical multi-touch validation (ADB `input`
  generates only sequential single-pointer events).
- One real defect was caught by device validation: the first arena
  build inverted the scroll delta sign (dragging up did not scroll);
  fixed finger-follow in `5b13822` and re-verified on device.

Validation at `42e2bcd`: workspace tests **777 default / 820 Vulkan**
(zero failed; four ignored — three pre-existing documentation examples
plus the measurement harness). `cargo check --workspace --all-targets`
and Clippy `-D warnings` (default and `--features vulkan`) clean; the
dependency tree still contains only the framework and its internal
macro crate.

## M05.2 resolutions — Gesture Recognizers & Declarative API

Contracts: `docs/modernization/gesture-contract.md` (ADR-015…018),
`docs/modernization/input-contract.md`. Implementation: `b25fd3e`
(recognizers + detector), `795c5d7` (tests + Gallery), plus the
collective-start accumulation fix found by the pinch test.

- **Double tap (ADR-015).** Configured single taps defer until the
  window (default 300 ms, spatial tolerance 2× slop, same detector)
  resolves; expiry and failed second attempts release the deferred
  tap exactly once. Detectors and buttons without double-tap keep
  zero added latency. Deadline wake via `frame_wait`/`tick` only —
  the runtime returns to idle after expiry (tested).
- **Long press (ADR-016).** Deadline-claimed through the tick path
  (default 500 ms, per-detector override), cancelled by beyond-slop
  travel, early release, cancellation and target removal (binding
  lookup at fire time). No threads or polling introduced.
- **Drag/pan + velocity.** Typed `GestureEvent` (position, delta,
  total displacement, least-squares velocity over a bounded 100 ms
  window, timestamps, scale/rotation fields) for start/update/end;
  axis-locked drag and free pan compete through the same arena.
  Provisional slider/text `Down` delivery is documented, not
  hidden: rejection stops future delivery, never retroactively
  commits.
- **Collective scale/rotation (ADR-017).** Two pending contacts
  sharing a scale/rotation detector form one collective gesture;
  scale and rotation cooperate simultaneously, angle deltas wrap
  without jumps, degenerate spans rebase instead of dividing by
  zero, member leave fires ends once, member cancel fires
  `on_cancel`, and a third contact never merges. Physical
  multi-touch was **not** validated (ADB generates only sequential
  single-pointer events); collective behavior is proven with
  synthetic sequences.
- **GestureDetector + ui!.** Layout-transparent wrapper registered
  through `BuildContext` (owner-tagged bindings replaced per build
  and per regional commit); the canonical `ui!(ctx; GestureDetector
  { key: …, on_tap: …, Container { … } })` form compiles and fires
  through the generic custom-component expansion — no macro changes
  were needed.
- **Device evidence** (the authorized physical POCO device): single tap deferred and
  released at expiry (`Arena clicks: 1`), long press fired during a
  stationary hold (`long 1`, clicks unchanged), pan updates counted
  on a slow swipe (`pans 4`). The two-ADB-tap double tap missed the
  300 ms window (each deferred tap expired into a click) — an ADB
  latency artifact, reported as such; double-tap recognition itself
  is proven deterministically by synthetic timestamps.
- **GST-06 remains open at M05.3 close**: `hover_age` still rides
  `now_hint` (dispatch/tick only). Gesture deadlines use the
  anchored host clock (ADR-016) and do not depend on it.
  (Resolved in M05.4; see the M05.4 resolutions section below.)

Validation at `f56aee4`: workspace tests **789 default / 820 Vulkan**
(zero failed; four ignored — three pre-existing documentation examples
plus the measurement harness). `cargo check --workspace --all-targets`
and Clippy `-D warnings` (default and `--features vulkan`) clean.

## M05.3 resolutions — Scroll Engine, Physics & Virtualization

Contracts: `docs/modernization/scroll-contract.md` (ADR-019/020) and
`docs/modernization/virtualization-contract.md` (ADR-021), committed
in `89e6262`. Implementation: `d60245e` (axis-aware canonical state,
physics activities, `ScrollView`/`ScrollController`/`ScrollBar`,
virtual-list anchoring, detector incarnations), `9e9f03b` (horizontal
wheel in Linux/Android hosts), `e6803ce` (engine tests + Gallery),
plus three device/suite-found fixes: `250b02a` (drag/wheel now
publish metrics to observers), `d75045f` (enqueued controller
commands wake the host through the shared wake callback), and
`39f6545` (compositor intersects the full content extent, so the
horizontal tail past one viewport width paints).

- **One canonical scroll state (ADR-019).** Logical position plus
  visual-only overscroll per container in the frame;
  `Content::Scroll { id, direction, physics, child }` with per-axis
  innermost-first consumption and remainder chaining (vertical,
  horizontal, and cross-axis nesting). Bouncing converts unconsumed
  remainder to overscroll (0.5 resistance, 120 px cap) and springs
  back on elapsed time; `Never` blocks user scroll but not
  programmatic commands. Fractional state with rounded effective
  paint offsets and the GST-13 lossy write-back clamp are retained
  and documented.
- **Physics by elapsed time.** Exponential fling decay (τ=250 ms,
  50 px/s minimum, 8000 px/s maximum, settle below 25 px/s), spring
  and programmatic activities integrated in `tick`/`frame_wait`;
  a new primary contact interrupts activities on the areas it lands
  on. Settlement is sampling-rate independent by construction and
  tested at multiple tick steps; the runtime returns to idle
  (`frame_wait` none) after settling.
- **Controller + metrics (ADR-020).** Clonable `ScrollController`
  queues bounded commands drained at tick/flush; absent or replaced
  containers drop commands by identity. Metrics observers fire only
  on actual change, on every application path (drag, wheel,
  commands, activities). `ScrollBar` is metrics-driven presentation
  whose thumb drags through the controller.
- **Virtualization (ADR-021).** Fixed-extent `VirtualList` keeps
  O(1) window math and window-only construction (proven at 100,000
  items, including at the far end), plus structural anchoring:
  rows inserted/removed above the window shift the effective
  offset and adjust the stored offset at commit. Variable extents
  remain a documented deferred plan (estimated extents, measured
  cache, prefix index, anchoring channel), not implemented.
  Detector incarnations (§20) are enforced at fire time: a
  removed-and-reinserted detector never inherits an in-flight
  gesture by key alone.
- **Device evidence** (the authorized physical POCO device, Gallery Scrolling
  screen): vertical page drags, horizontal drag (boxes advance,
  observer label follows), `Jump to end` (offset 1087 with the tail
  window H13–H16 painted after `39f6545`), and `Animate to start`
  all validated on the physical device across the three host
  builds. Simultaneous multi-touch remains synthetic-sequence
  evidence only (ADB limitation, unchanged).
- **Baseline reconciliation.** A clean-worktree rerun at the M05.2
  close (`855df6f`) measured **789 default / 832 Vulkan** executed,
  superseding the 820 figure recorded above for `f56aee4`; the
  M05.3 delta is therefore exactly the 12 new engine tests.

Validation at `95a2c75`: workspace tests **801 default / 844 Vulkan**
(zero failed; four ignored). `cargo check --workspace --all-targets`
and Clippy `-D warnings` (default and `--features vulkan`) clean;
zero external crate dependencies in the framework core.

## M05.4 resolutions — Interaction Integration & Acceptance

Consolidated report: `docs/modernization/m05-acceptance-report.md`.
Probes: `tests/interaction_acceptance.rs` (16 deterministic
sequence tests). Confirmed defects corrected in this phase (none
existed in the completion claims of M05.1–M05.3 at contract level;
all were below the granularity of the earlier suites):

- **Ballistic flings died after their first step** (`a0e56f1`).
  `Frame::scroll_area_by` returned a float residual of about
  `-3.8e-6` (cancellation noise) for a fully consumed step, and
  `step_ballistic` branches on an exactly-zero remainder to detect
  a bound hit — so every fling applied one step (≈40 px at 60 Hz
  for a 2500 px/s release) and then settled. The M05.3 suite only
  asserted displacement > 20 px, masking it. Residuals below
  0.001 px now snap to zero at the source; the same release now
  travels the analytic 618.75 px (τ=250 ms decay to the 25 px/s
  settle threshold).
- **Provisional `Down` committed control state with no undo path**
  (`f0e0e6e`, ADR-023). `PointerPhase::Cancel` did not exist and
  was never delivered: a press on a slider inside scroll jumped
  the value at `Down`, and a press on a text field moved the
  cursor/selection before the arena awarded the gesture to
  scroll. Arena-loss `Cancel` delivery (scroll claim, total
  rejection, collective formation, wheel takeover; never to a
  replacement binding), Slider/TextField commit deferral with
  pre-press restore, and `Up` delivery on the no-winner release
  path fix this while preserving tap-to-commit and the pinned
  host-cancel semantics (last provisional value stands).
- **Wheel input fought residual momentum** (`e760838`). A wheel
  delta during a fling applied on top of a still-running
  ballistic activity. Direct delta application now interrupts
  activities on exactly the containers it moves.
- **Hover clock staleness (GST-06)** (`e760838`, ADR-022): flush
  now advances the single runtime clock, so idle rebuilds
  snapshot a live hover age; tooltip scheduling verified to
  announce once and rest.
- **`ScrollFirst` fling target matched only vertical areas**
  (`f0e0e6e`): the claimed axis is now carried through, so a
  first-claim horizontal release resolves its fling target
  correctly.

Measurements (details in the acceptance report): plain drag+fling
executes **zero** root builds (paint-only geometry updates);
virtual-list construction is 12 items initially and +14 per jump
at 1,000 / 10,000 / 100,000 items alike (one root build per jump);
ballistic displacement is sampling-rate independent within
tolerances at simulated 60/90/120 Hz; nested fling residual
transfers once to the outer container and settles to idle.

Native validation (the authorized physical POCO device): vertical/horizontal
drag, page fling settling to identical frames, contact
interruption of a fling, deferred tap (`Arena clicks: 1`),
stationary long press (`long 1`), controller Jump (offset 1087,
tail painted) and Animate (back to 0), and virtualized Lists
scrolling all exercised. The removal-during-interaction Gallery
sequence could not be completed inside the 300 ms double-tap
window through sequential ADB taps (round-trip latency exceeds
the window; the deferred tap expired legitimately on the
original incarnation first) — incarnation isolation is proven
deterministically by synthetic timestamps instead. Simultaneous
physical multi-touch remains unverified (ADB limitation,
unchanged).

## M06 handoff findings (recorded, not implemented in M05)

- **Android HOME + hot relaunch leaves a blank surface**
  (reproduced in M05.4). After HOME and `am start` (HOT), the
  presentation queue wedges: logcat shows repeated
  `BufferQueueProducer` dequeue waits with `deqCount=18,
  acqCount=0` at ~78 ms cadence and the surface stays at the
  window background; taps do not restore it. Force-stop + cold
  start works. This is the CPU-mirror presentation path (M06
  territory), not interaction dispatch: runtime
  suspend/resume itself is verified deterministically. M06
  acceptance should include: HOME → hot relaunch repaints the
  current frame without process restart.
  *Correction (M06.1): the quoted BufferQueue lines belong to a
  different process's surface (pid mismatch) and were not the
  cause. Confirmed root cause: same-geometry GPU resizes on
  resume recreated the render target and reset the mirror to
  background while the Frame reused the previous frame without
  re-executing, so the present posted pure background
  indefinitely (pixel census on device: 0 non-background pixels
  after resume vs 64,860 cold). Fixed by making same-geometry
  GPU resizes no-ops (CPU-parity contract); verified over
  repeated HOME/HOT cycles. See presentation-contract ADR-P6.*
- **Scroll clipping/composition**: the M05.3 horizontal-tail
  culling defect (compositor intersecting with the visible width
  instead of the content extent) is fixed with a regression
  test; M06 should keep paint/hit/clip geometry agreement under
  fractional offsets and density changes as a standing check.
- **Subtree transforms**: collective scale/rotation recognizers
  report values, but the compositor does not transform subtree
  rendering (documented since M05.2); visual pinch/rotation
  rendering belongs to M06.
- **Damage**: scroll translation repaints the viewport clip;
  partial-damage limits for scrolled content remain recorded
  under REN-14 and are unchanged by M05.

## M06.1 resolutions — Vulkan Presentation & GPU Lifecycle

Contract: `docs/modernization/presentation-contract.md`
(ADR-P1…P6). Baseline `896dbfe`.

- **Android HOT-resume blank surface — fixed, root cause
  confirmed on device** (`8067831`, ADR-P6). Same-geometry GPU
  resizes replayed by lifecycle callbacks recreated the render
  target and reset the CPU mirror to background while the Frame
  reused the previous frame, so presents posted pure background
  (pixel census on device: 0 non-background pixels after resume
  vs 64,860 cold). GPU backend resizes are now no-ops when
  physical dimensions and density are unchanged — parity with
  the CPU `Surface::resize_checked` contract. Regression test
  `gpu_same_size_resize_keeps_mirror_after_reused_frame` fails
  pre-fix and passes post-fix. Verified over repeated HOME/HOT
  cycles on the authorized physical POCO device under both mirror and native
  presentation. The M05 handoff note blaming BufferQueueProducer
  counters is corrected above: those lines were another
  process's surface.
- **Direct Vulkan presentation on Android under `Auto`**
  (`c633082`). The host previously attempted native attach only
  for explicit `Gpu`; `Auto` with an active GPU backend now
  attempts it too (explicit `Cpu` never attaches). On the POCO
  (Adreno 619) attach succeeds: `mode=native`, 5 swapchain
  images, 0 errors, content and interaction verified across
  HOME/HOT cycles, scrolling, Lists and diagnostics screens.
  Attach failure keeps the mirror path with the backend
  unchanged and is logged. A surface leak on the
  swapchain-create failure branch was fixed in the same commit.
- **Diagnostics (existing infrastructure, no new system):**
  `gpu_info()` already reports backend/device, present mode,
  swapchain images/recreations, acquire/present/readback
  durations and counts, last error; Engine Diagnostics screen
  surfaces them on device (acquire ≈0.10 ms, present call
  ≈0.61 ms API durations on POCO — not display latency).
- **Validation:** desktop RADV + Khronos validation layer
  (`KAIRUX_VULKAN_VALIDATE=1`): GPU suite passes with no
  validation messages. Validation layers were not exercised on
  the Android device; zero device validation errors are not
  claimed.
- **Linux:** compile-checked in the workspace gates; no
  in-repo runnable Linux host binary exists (the host is a
  library for external apps), so graphical Linux validation was
  not exercised in M06.1 and is not claimed.
- **Keyboard/IME resize under native presentation** was not
  exercised on device: this host build has no native keyboard
  input in the Gallery text-field demo (pre-existing), so no
  IME-driven resize occurred; swapchain recreation on
  window-resized callbacks was exercised instead.

## M06.2 resolutions — Subtree Transformations & Geometry

Contract: `docs/modernization/transformation-contract.md`
(ADR-T1…T8). Implementation: `0fa1caf` (core/layout),
`724b0ce` (compositor + executors), `2831a9e` (widget/ui!/tests),
`45b4a0f` (animation), REN-05 clip exactness for CPU text/images.

- **Subtree render transforms are real**: `Transform` widget +
  `ui!` support translation (incl. negative), rotation, uniform
  and non-uniform scale, skew and explicit matrices around a
  configurable origin; layout is transparent and
  transform-only changes reuse cached measurements.
- **Hit testing** uses inverse transforms (exact for rotated,
  scaled, mirrored and nested subtrees; singular transforms
  register nothing). GST-11's transform half is closed; base
  shapes remain rectangular.
- **Clipping**: transformed clips are exact on both backends
  including CPU text/images (REN-05 fixed, regression-tested);
  the Transform passthrough itself pushes no clip, so visual
  overflow beyond the layout rect is not wrongly cropped.
- **CustomPaint (LAY-15 completed)**: `PaintSink::local_bounds`
  delivers the solved local rect; canvas text under transforms
  is now exact instead of the position-map + font-scale
  approximation.
- **Animation**: `AnimatedTranslation` is a real render
  translation (negatives supported, no layout growth);
  `SwitchTransition::Scale` applies a real 0.85→1.0 scale.
- **Damage**: any frame touching a transform takes the
  full-damage fallback (layout rects cannot bound transformed
  pixels); retained-rendering optimization remains M06.3.
- **Native evidence**: Gallery Layout transform section under
  direct Vulkan presentation on the authorized physical POCO device — rotated
  box/button render and tap correctly, gesture-driven scale is
  proven deterministically (synthetic) rather than by ADB drag
  (page-scroll arbitration/sequential input), HOT-resume intact.

## KPA-II.9H — external audit remediation (2026-12-15)

Independent-audit inputs were reproduced against the local
candidate before acting (heuristic counts treated as
investigation inputs, not established vulnerabilities):

- **Test counts**: workspace default run = 1,026 passed /
  0 failed (49 suites); the audit's 1,025/16-ignored matches
  within counting-method differences (ignored measurement
  harnesses vary by target set).
- **Toolchain drift (confirmed)**: CI resolved whatever
  `stable` meant at run time (runner reported 1.100.1;
  audit environment 1.97). Policy now: `rust-toolchain.toml`
  pins 1.100.1 for development/CI, explicit `toolchain:`
  inputs in every job, MSRV job pinned to 1.88 explicitly,
  plus a non-blocking rolling-stable job. Action SHA
  pinning and least-privilege permissions preserved.
- **Clippy `items_after_test_module` (confirmed by
  structure)**: production helpers followed a `#[cfg(test)]`
  module in `engine/frame.rs`; the test module now closes
  the file. The reported Vulkan `Option::zip`-adjacent
  diagnostic was not reproducible locally on the pinned
  toolchain (both feature sets clean) — recorded as
  not reproduced, with the pin preventing recurrence.
- **Unsafe inventory** (blocks / unsafe fn-or-traits /
  transmute): windows 22/0/0, linux 51/2/0, android host
  106/11/8, macos 16/0/1, engine (Vulkan FFI + raster) 156/17/4;
  typography, runtime, widgets, core: **zero unsafe**.
  Total ≈381 sites, matching the audit's site count; its
  "without nearby SAFETY" proximity heuristic was not
  reproduced as a defect list. Priority contracts were
  spot-verified at the sites (JNI GetEnv/attach discipline,
  X11 clipboard Send/Sync bounded to the loop thread,
  Vulkan fence/slot lifetimes, macOS `Object::own_init`).
  No unsafe defects were confirmed; no comment spree was
  applied without a verified contract.
- **Panic surface**: 200 non-test `unwrap`/`expect`/`panic!`
  occurrences (engine 111, live_layout ~46 mostly test-adjacent
  by inline `#[test]` layout, typography 12, runtime 9,
  widgets 9, gallery 9, core 2, editing 2). Sampled classes:
  proven internal invariants and checked-index patterns
  dominate; font parsing returns typed errors throughout.
  No externally reachable uncontrolled panic was confirmed
  in the parser/discovery sample.
- **Font discovery traversal (confirmed defect, fixed)**:
  `discover_system_fonts` followed directory symlinks with
  no visited set — a symlink cycle loops forever. Now a
  canonical visited set plus caps (4,096 dirs / 8,192 files)
  in `collect_font_files`, with a symlink-cycle regression
  test. Composite-glyph recursion was already bounded
  (visited-set cycle check, depth 16, components 256); a
  self-reference fixture test was added. Truncation and
  directory-corruption sweeps over Roboto bytes never panic.
- **Formatting**: tree made rustfmt-clean under the pinned
  toolchain (mechanical commit, generated Unicode tables
  excluded via `#[rustfmt::skip]`); CI rustfmt is now a
  blocking gate.
- **CLI workflow (read-only review, recommendations only)**:
  pin action SHAs (currently `@v4`/`@stable`), add
  `permissions: contents: read`, pin the toolchain
  explicitly, and verify CLI-tree formatting under the pin.
  No CLI changes were made in this increment.
