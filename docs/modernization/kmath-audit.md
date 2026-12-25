# KMF.0 — Mathematical audit and research foundation

KMF (Kairux Mathematical Foundation) is the shared
mathematical correctness program for existing and future
Kairux engines. KMF.0 is research and validation only: no
production code changed, experiments were isolated
throwaway probes (deleted after capture).

Baseline: HEAD `4a7d522` (KTE.1 complete), distribution pin
`31c1440` untouched, Unicode 15.0.0.

## Existing mathematical architecture (inventory)

| Area | Location | Notes |
|---|---|---|
| Vec2/Point/Size/Rect/Path/Transform2D | `lib/src/core/vector.rs` | f32 storage; `length` via sqrt(x²+y²); affine inverse via determinant |
| Color | `lib/src/core/color.rs` | Straight RGBA8 ↔ premultiplied; documented SDR-only, no ICC/gamma/linear-light |
| Curve flattening | `engine/raster/curves.rs` | Adaptive de Casteljau, flatness 0.25 physical px, depth cap 10 |
| Stroke outlines | `engine/raster/stroke.rs` | Device-space uniform width; caller scales by sqrt(\|det\|) |
| Scanline coverage | `engine/raster/scanline.rs` | Horizontal spans merged per vertical sub-row |
| CPU gradients | `core/paint.rs`, `engine/canvas/mod.rs`, raster composite | Sampling via inverse total transform; mask gradients via endpoint mapping |
| GPU coverage | `engine/backend/gpu/vector.rs` `.dispatch` | Compute dispatch, workgroups from extent, no explicit Vulkan limit clamp |
| Visual bounds | `engine/commands.rs` `command_device_bounds` | Conservative expansions for damage filtering |
| Typography metrics | `typography/parser.rs` `scale()`, `typography/layout.rs` | Per-font scale exists; layout computes it once from the primary font |
| Animation timing | `widgets/animation.rs` `advance` | Loop subtracts cycles in a loop; PingPong reflects once |
| Spring curve | `widgets/animation.rs` `Curve::Spring` | Analytic underdamped; zeta≥1 uses critical-damping formula |
| Scroll spring-back | `runtime/scroll.rs` | Exponential decay exp(−dt/τ), snap < 0.5px |
| Gaussian blur | `engine/effects/blur.rs` | Kernel radius ⌈3σ⌉ capped; σ clamped [0, 64] |
| Shadows | `engine/effects/shadow.rs`, GPU planner | σ = 0.6·depth; 3σ fringe accounted in bounds |

Duplicated calculations: determinant/sqrt-det stroke scale
appears in two raster entry points (`raster/mod.rs` CPU and
RGBA paths); gradient stop interpolation exists for CPU
(`paint.rs`) and GPU prepared passes; shadow σ mapping is
shared by comment contract between CPU and GPU planner.

## MAT-01 — Vector stability

**Verdict: CONFIRMED REPRODUCED DEFECT.**
`Vector::length` computes `sqrt(x²+y²)` in f32.
Probe (release): `(1e20, 1e20)` → length `inf`,
`normalized() = None` (true length ≈ 1.414e20, `f64::hypot`
finite); `(1e-30, 1e-30)` → length `0.0`, `normalized() =
None` (squares underflow). Zero/NaN already handled.
Contract: normalization domain is implicitly
`1e-19 ≲ |v| ≲ 1e19` per component in f32.
Corrective direction (KMF.1): `hypot` (std `f32::hypot` is
overflow/underflow-safe) or max-component scaling.

## MAT-02 — Affine matrix inversion

**Verdict: CONFIRMED REPRODUCED DEFECT (representability)
+ contract limitation (cancellation).**
`inverse()` rejects when `det` is non-finite or zero.
Probe: `scale(1e20,1e20)` det=`inf` → `None` although the
inverse `scale(1e-20)` is representable; `scale(1e-25,
1e-25)` det underflows to `0.0` → `None` although the
inverse is representable. Translation cancellation:
`translate(1e8)·scale(1e-8)` round-trips `(1,2) → (0,2)`
(absolute error 1.0, relative 1e-8 — inherent to f32
storage at that magnitude, not fixable by intermediates).
Corrective direction: compute det/inverse translation in
f64 intermediates, keep f32 storage; reject only true
singularity (det == 0 in f64) or non-finite results.
Near-singular conditioning still needs a scale-aware
policy (document max acceptable |det| range).

## MAT-03 — Geometric bounds

**Verdict: CONFIRMED REPRODUCED DEFECT.**
`Path::bounds()` accumulates via `Rect::union` starting at
`Rect::EMPTY == (0,0,0,0)`, and `union` treats any
`(0,0,0,0)` rect as identity. A degenerate point-rect at
the origin is therefore indistinguishable from empty.
Probe: path `(0,0) → (5,5)` reports bounds
`(5,5,0,0)` — the origin extent is lost. Any path whose
first included point is the origin loses it; damage
bounds derived from `path.bounds()` can under-cover.
Corrective direction: `Option<Rect>` accumulation (or a
sentinel outside the value domain), preserving degenerate
point bounds.

## MAT-04 — Stroke transformation

**Verdict: CONFIRMED CONTRACT LIMITATION (documented).**
Stroke width in device space is
`width × density × sqrt(|det|)` (average linear scale) in
both CPU raster paths. Probe: vertical segment, width 2,
under `scale(4,1)` measures 4 device px thick; local-space
stroke semantics (transform the stroked outline) require
8 px horizontally and 2 px vertically. Under anisotropic
scale/skew/reflection the average-scale rule is wrong in
both axes. This is intentional in current code comments
("average linear transform scale") but deviates from
standard local-space stroke semantics. Requires an owner
semantics decision before correction; the correct general
fix strokes in local space and transforms outlines, or
documents an explicit device-space width contract.

## MAT-05 — Adaptive tessellation

**Verdict: CONFIRMED CONTRACT LIMITATION.**
Flattening is adaptive in *device* pixels (0.25 px
flatness, depth cap 10) — good. Remaining error sources:
(1) cubic circle approximation (4 segments, `add_ellipse`)
has scale-relative radial error ≈ 2.7e-4·R intrinsic to
the cubic, subdivided but not eliminated; (2) chords lie
inside the curve by up to the flatness bound.
Probe (R=900, coverage-interpolated edge): radius at 45°
measures 898.68 (−1.32 px; includes sub-row coverage
estimator bias ~0.5–1 px). Relative error shrinks with
size; absolute device-space error is bounded by design
but not certified. Corrective direction: certify an
error budget (flattening + approximation + coverage) per
primitive, e.g. subdivide arcs by angular error at target
radius, and state max device-px deviation as contract.

## MAT-06 — Gradient transformations

**Verdict: fill path CORRECT (verified); mask path
CONFIRMED CONTRACT LIMITATION.**
Probe: radial gradient (r=50) under `scale(4,1)` —
luminance at device x=300 (center 200) is 127 ≈ t=0.5,
exactly local-space sampling via the inverse total
transform. Linear endpoints are mapped through the
transform. However `transform_gradient` (opacity-mask
brushes) maps the radial *center* but not the *radius*:
under scale the mask gradient radius stays in unscaled
units. Corrective direction: scale radius by the
transform's directional scale (or sample masks in local
space like fills). GPU prepared gradients should be
kept semantically identical (planner parity suites exist).

## MAT-07 — Color mathematics

**Verdict: INTENTIONAL BEHAVIOR (documented SDR contract).**
Inventory: straight RGBA8, premultiplied u8 blending with
single rounding per operation, no gamma/linear-light/HDR
path (documented in `color.rs` module docs). No defect
against the current contract. Any linear-light/HDR work
is a separate contract change (storage, blending space,
surface formats end-to-end), not a fix.

## MAT-08 — Typography metrics (highest KTE dependency)

**Verdict: CONFIRMED REPRODUCED DEFECT.**
`layout.rs` computes `scale = parser.scale(font_size)`
once from the **primary** parser and applies it to every
glyph, including fallback glyphs from other fonts (also
in the ligature path). Per-font `scale()` exists and is
correct; layout just doesn't use it per font.
Probe: primary Roboto (UPM 2048), fallback Roboto patched
to UPM 1000, text `A` + U+1F600 (fallback .notdef):
observed fallback advance 8.8671875 px at size 20;
correct advance = units × 20/1000 ≈ 18.16 px — observed
is exactly the 1000/2048 ratio of correct. Consequences:
wrong advances, caret positions, wrapping and
line-break decisions for any mixed-font text whose fonts
disagree on unitsPerEm. Rasterization scales per font,
so drawn glyphs also disagree with layout advances.
**This is KMF.5 and must precede KTE.2 glyph runs.**

## MAT-09 — Temporal animation

**Verdict: CONFIRMED REPRODUCED DEFECT.**
`advance` handles Loop by repeated subtraction (correct
but O(cycles)) and PingPong by a single reflection.
Probe (duration 100 ms): PingPong +350 ms → progress 0.0
(true phase 0.5, direction −1); +210 ms → progress 0.0,
direction −1 (true phase 0.1, direction +1). Any single
advance spanning >2 cycles (short durations at low frame
rates, hitches, background-tab returns) lands wrong for
PingPong. Loop is correct but unbounded-iteration for
huge deltas. Corrective direction: constant-time modular
reduction (`rem_euclid`) computing phase + direction +
completed cycles, preserving callback semantics.

## MAT-10 — Spring mathematics

**Verdict: CONFIRMED REPRODUCED DEFECT (overdamped branch)
+ contract limitation.**
`Curve::Spring` clamps ζ to [0.05, 1.5] but uses the
critically-damped closed form for **all** ζ ≥ 1.
Probe (f=3): code output at ζ=1.5 is bit-identical to
ζ=1.0 (t=0.1: 0.561960); the analytic overdamped
response is 0.431323. Public contract only promises
"underdamped below 1 overshoots", so ζ>1 silently means
ζ=1. Corrective direction: implement the true overdamped
branch (two real poles) or clamp/document ζ ≤ 1 as the
contract. Underdamped formula is the standard correct
step response.

## MAT-11 — Gaussian stability

**Verdict: CONFIRMED REPRODUCED DEFECT.**
`gaussian_kernel`: for σ > 0 but σ² underflowing f32
(σ ≲ 1e-19), the center weight computes
`exp(-0/(2·0)) = exp(NaN) = NaN`, poisoning the whole
kernel. Probe through the public blur path:
σ = 1e-30 turns a white rect fully background-colored
(40 000/40 000 px BG); σ = 0 correctly yields identity.
Corrective direction: treat σ below a small threshold
(e.g. radius == 0 after ceil, or σ² == 0) as identity
kernel `[1.0]`; also compute weights in f64 or with
scaled exponent. Kernel symmetry/normalization are
otherwise correct (mirrored weights, sum-to-1).

## MAT-12 — GPU computational bounds

**Verdict: POTENTIAL DEFECT (unchecked limits).**
Coverage dispatch computes
`groups_x = ceil(ceil(w/4)/8)` cast `as u32` with no clamp
to `maxComputeWorkGroupCount`. Guaranteed Vulkan minimum
for x is 65 535; exceeding it needs width > ≈2.1 Mpx —
not reachable with realistic surfaces today, but the
cast also truncates silently for absurd extents, and
`edge_offset/16 as u32` truncates similarly. No hang was
reproduced at realistic sizes. Corrective direction:
checked casts + clamp/split dispatches at the queried
device limit, fail soft to CPU path beyond budget.
Aggregate-work budgeting already exists on the CPU side
(bounded chunks of 64 jobs); GPU side should mirror it.

## MAT-13 — Coverage quality

**Verdict: INTENTIONAL BEHAVIOR (approximation difference,
not a defect).**
CPU coverage is sub-row analytic; GPU coverage is
discrete-sample compute. Probe (circle R=180, CPU vs
Vulkan): 56 differing pixels of 230 400, max channel
delta 1/255. Differences are at AA-noise level and
converge with sample count. No implementation defect
evidenced; keep parity suites as the gate.

## MAT-14 — Conservative visual bounds

**Verdict: INTENTIONAL BEHAVIOR (conservative by design),
with one inherited risk from MAT-03.**
`command_device_bounds` expands: strokes by
2 + 2·width (+ miter term), shadows by 2·depth+8
(σ=0.6·depth ⇒ 3σ fringe = 1.8·depth < expansion),
text by a generous 2·size/char + letter-spacing term,
AA by 2. Structural/backdrop commands are never skipped.
Existing unit test `command_bounds_cover_rotation_stroke_
and_structure` pins rotation/stroke coverage. Residual
risks: (a) bounds derive from `Path::bounds()` — MAT-03
origin loss propagates; (b) text width heuristic is
generous but not proven for all glyphs (italic overhang,
negative bearings). Incremental-vs-full equivalence is
already gated by the scroll-blit/retained suites.

## MAT-15…MAT-33 — research verdicts

Classification key: §14 of the assignment. All items are
research candidates; none is a confirmed defect.

- **MAT-15 Robust predicates — REQUIRES EXPERIMENTAL
  VALIDATION.** Applications: clipping/intersection
  orientation decisions in flattening and future mesh
  work. Current code uses f32 cross products with
  epsilon guards (`line_intersect` 1e-9). Adaptive
  precision (expansion arithmetic) is heavy; adopt only
  where a wrong sign is observable (degenerate joins).
  Benchmark: adversarial near-collinear fixtures.
- **MAT-16 Tensors — DEFERRED.** No current consumer needs
  rank-2+ tensors beyond what Transform2D/gradient
  Jacobians express. Revisit with K3D/materials.
- **MAT-17 Geometric algebra — DEFERRED (not justified
  now).** Quaternions suffice for future 3D rotation;
  dual quaternions/rotors/CGA add representation size and
  GPU friction without a demonstrated consumer.
- **MAT-18 Differential geometry — APPROVED WITH
  CONDITIONS (foundations only).** Tangent/normal/Jacobian
  concepts are already implicit in stroke joins and
  gradient transforms. Formalize only as needed by
  KMF.9 spatial work; no standalone library.
- **MAT-19 Implicit geometry — REQUIRES EXPERIMENTAL
  VALIDATION.** SDF/MSDF is directly relevant to text AA
  and effects, but the current analytic coverage is
  exact for 2D paths; MSDF would be a *GPU text* strategy
  decision, benchmarked against coverage compute.
- **MAT-20 Advanced curves/surfaces — APPROVED WITH
  CONDITIONS.** Adaptive subdivision exists; arc-length
  parameterization and curvature-based tessellation are
  the valuable next steps for animation/fonts, ahead of
  any NURBS surface work (no consumer).
- **MAT-21 Signal processing — APPROVED WITH CONDITIONS
  (foundations).** Convolution already exists (blur);
  FFT/DCT/resampling belong to future audio/media (KME/
  KAE), sharing the blur/convolution contracts. No
  implementation in KMF.0 scope.
- **MAT-22 Numerical integration — REQUIRES EXPERIMENTAL
  VALIDATION.** Only consumer today is animation/spring
  (analytic) and scroll decay (exact exponential).
  Reference-problem benchmarks (harmonic oscillator energy
  drift) should precede any integrator adoption.
- **MAT-23 Classical mechanics — DEFERRED.** UI physics
  (springs, ballistic scroll) is covered analytically;
  general Newtonian/Lagrangian machinery has no consumer.
- **MAT-24 Physical rendering — APPROVED WITH CONDITIONS
  (staged prerequisites).** Linear-light color (MAT-07
  contract change) is the prerequisite; Fresnel/GGX/
  Cook-Torrance belong to K3D materials. No PBR now.
- **MAT-25 Probability/sampling — REQUIRES EXPERIMENTAL
  VALIDATION.** Low-discrepancy sequences could serve AA
  and future illumination; needs error/variance evidence
  vs current deterministic coverage before adoption.
- **MAT-26 Differential equations — DEFERRED.** Gradient/
  divergence/Laplacian primitives are plausible shared
  kernels for future simulation, but no current consumer;
  wave/diffusion/Poisson solvers are KCompute scope.
- **MAT-27 Numerical solvers — REQUIRES EXPERIMENTAL
  VALIDATION.** LU/QR/Cholesky have no current consumer
  (2D affine inversion is closed-form). SVD/Newton/CG
  only with demonstrated problems (constraints, fitting).
- **MAT-28 Fluid dynamics — DEFERRED (research track).**
  Stable-fluids visual approximation is feasible on
  existing compute, but must not be presented as validated
  simulation; isolated KCompute experiment first.
- **MAT-29 Molecular simulation — DEFERRED.** Minimum
  infrastructure = neighbor lists/spatial partitioning
  (shared with particles generally). Visualization of
  externally computed data needs no MD engine in core.
- **MAT-30 Quantum visualization — DEFERRED (optional
  scientific).** Analytical orbital rendering is a
  data-visualization consumer of fields/grids, not a
  framework capability; numerical propagation is out.
- **MAT-31 Space-time geometry — REJECTED for framework
  execution; DEFERRED as visualization research.**
  Metric tensors/geodesics reuse MAT-18 foundations;
  relativistic calculations must never enter UI paths.
- **MAT-32 Automatic differentiation — REQUIRES
  EXPERIMENTAL VALIDATION.** Forward-mode AD over f32
  transforms/gradients is conceivable for layout
  fitting/optimization; must not become a second reactive
  graph. Prototype isolated; measure against analytic
  derivatives (transform Jacobians are already known).
- **MAT-33 Numerical error control — APPROVED FOR FUTURE
  IMPLEMENTATION (near-term).** Highest-leverage research
  item: scale-aware tolerances, compensated summation for
  long accumulations (bounds, advances), condition-aware
  fallbacks. Directly upgrades MAT-01/02/03/05 fixes.

## Precision strategy (assignment §8/§10)

Tiered by contract, no universal dispatcher: f32 fast
paths stay; f64 intermediates for determinant/inverse
(MAT-02), kernel weights (MAT-11) and long sums;
adaptive escalation only where an error bound is
certified (MAT-05 budgets, MAT-15 predicates). No
fast-math; CPU/GPU FMA and subnormal differences are
accepted as approximation variance (MAT-13 evidence:
Δ≤1), while *decisions* (bounds, advances, damage) must
be conservative across devices. Determinism is required
where layout/damage decisions feed back into pixels.

## Typography dependencies (KMF.5 before KTE.2)

Fix order: (1) MAT-08 per-font scale in layout
(advances, ligatures, wrapping, caret geometry);
(2) MAT-03 bounds (text/path damage completeness);
(3) compensated summation review for long advance runs.
KTE.2 glyph runs then need: script/language/direction
from KTE.1 properties, font identity + per-font scale,
cluster byte ranges, bidi levels (future UAX #9),
logical→visual mapping, caret geometry from corrected
advances. KTE.2 must not start on uncorrected metrics.

## Spatial/3D readiness (KMF.9 requirements, no code)

Future Vec3/Vec4/Mat3/Mat4/quaternion additions must
reuse KMF.1–3 contracts: hypot-safe lengths, f64-aware
inversion, Option bounds, normal matrices (= inverse-
transpose, derivable from corrected 2D inverse policy).
2D storage and costs must not change. Camera/ray/frustum
work is KGA/K3D scope.

## Multimedia/audio and scientific feasibility

Shared foundations worth building once: convolution and
resampling contracts (MAT-21), integration reference
problems (MAT-22), spatial partitioning (MAT-29 minimum).
Scientific *validity* claims require per-domain numerical
verification (convergence, conservation) — KMF supplies
the measurement discipline, not blanket validity.

## Rejected / deferred summary

Rejected for framework core: relativistic execution
(MAT-31), general tensor/GA libraries without consumers
(MAT-16/17), molecular/quantum *engines* (MAT-29/30 as
core capabilities). Everything else is staged behind
demonstrated consumers and benchmarks.

## Widget Gallery plan (future, not implemented)

Add a KMF lab section reusing Engine Labs patterns:
vector normalization (hypot cases), matrix inversion
round-trip error heat display, stroke under anisotropic
scale, radial gradient under scale, mixed-font metrics
(UPM mismatch visual), PingPong phase trace, spring
response curves (ζ regimes), tiny-σ blur, coverage
CPU-vs-GPU edge zoom. Each draws from the same fixtures
as the audit probes.

## Reproduction commands

```
cargo test --test <probe> -- --nocapture   # throwaway probes (deleted)
cargo test --lib -- unicode_props           # KTE.1 preservation
```

Probe outputs (key numbers): MAT-01 length inf/0;
MAT-02 inverse None at 1e20/1e-25 scales; MAT-03 bounds
(5,5,0,0); MAT-04 thickness 4px vs 8px; MAT-05 edge
−1.32px at R=900; MAT-06 lum 127 at t=0.5 (correct);
MAT-08 advance 8.867 vs 18.16 correct; MAT-09 PingPong
progress 0.0 vs 0.5/0.1; MAT-10 ζ1.5 ≡ ζ1.0 (0.562 vs
analytic 0.431 at t=0.1); MAT-11 σ=1e-30 → all-BG;
MAT-12 groups_x 93 750 > 65 535 at w=3 000 000;
MAT-13 CPU/GPU Δ ≤ 1 on 56 px.

## Dependency-oriented roadmap

KMF.0 (this audit) → **KMF.5** (typography metric
corrections: MAT-08, MAT-03-text side, compensated sums)
→ KTE.2 (glyph runs on corrected metrics) → KTE.3…10
independent of KMF.1–4 mechanics. Parallel track:
KMF.1 (vector/inverse/bounds: MAT-01/02/03), KMF.2
(stroke/gradient semantics: MAT-04/06),
KMF.3 (tessellation/coverage budgets: MAT-05/13),
KMF.4 (temporal/spring/gaussian: MAT-09/10/11),
KMF.10A (GPU bounds hardening: MAT-12).
KMF.9 (spatial foundations) gates KGA/K3D; KMF.10B
(learned from 10A) gates KCompute. KSE (shaders),
KME/KAE (media/audio), KPE (physics experiments) depend
on KMF.1–4 primitives only where they consume them.
M10 (distribution/platform acceptance) and M11 (public
API) are independent of the research track. Scientific
computing remains an optional consumer, never a gate.

## Recommended first production correction

**KMF.5 — MAT-08 per-font scale in text layout** (apply
each glyph's owning-font scale for advances and
ligatures; pin with the UPM-1000/2048 mixed-font fixture
from this audit). It is the only confirmed defect that
will be *amplified* by the next typography architecture
(KTE.2 runs), it is small and local to `layout.rs`, and
the probe fixture becomes its regression test. Follow
with the one-line-class fixes: MAT-11 identity guard for
σ²-underflow, MAT-03 Option bounds, MAT-01 hypot,
MAT-10 overdamped branch, MAT-09 modular PingPong.

## KMF.5 correction record (MAT-08 fixed)

Implemented in `typography/layout.rs`: glyph advances and
ligature advances now convert design units with the
**owning font's** `unitsPerEm` (`parser.scale(font_size)`
inside `push_glyph_item` and the ligature branch of
`apply_ligatures`), replacing the single primary-font
scale. Kerning already scaled per defining font
(`Kerning::pixels`) and is now pinned by test. Vertical
metrics (ascender/descender/line gap/line height) remain
primary-font by policy; fallback ink overflow is a
documented KTE.7 topic.

Evidence correction to the KMF.0 fixture: its emoji probe
resolved to the *primary* .notdef in both resolution
paths (identical Roboto cmaps), so the observed
8.867px was primary-correct; the defect itself was
confirmed by code inspection then and is now confirmed
by deterministic fixtures: synthetic primary (UPM 2048,
maps only 'A') + Roboto patched to UPM 1000. Omega from
fallback: 13.301px (old formula) → 27.240px (owner
scale). Fallback 'fi' ligature: 11.084 → 22.700.
Permanent regression tests:
`fallback_advance_uses_owner_units_per_em`,
`fallback_ligature_advance_uses_owner_units_per_em`,
`primary_line_metrics_policy_preserved`,
`kerning_pixels_use_owner_scale` (verified to fail with
the old formula). Primary-only advances are bit-identical
before/after; layout timing unchanged within noise
(2000-layout samples: primary-only 25.6→26.9ms,
mixed 26.0→26.7ms, same workload).

## KMF.1/KMF.2/KMF.8A implemented (Mathematical Consolidation I)

- **MAT-01 (KMF.1)**: `Vector::length`/`Point::distance_to`
  use `hypot` (no spurious overflow/underflow);
  `normalized` uses maximum-component scaling — succeeds
  whenever the direction is representable, e.g.
  (1e20,1e20) → (0.7071, 0.7071) and (1e-30,-1e-30)
  likewise; zero/NaN/Inf still `None`. `length_squared`
  semantics unchanged (may overflow — representability
  limit, documented).
- **MAT-02 (KMF.1)**: `Transform2D::inverse` computes in
  f64 intermediates and narrows with representability
  checks; scale(1e20) and scale(1e-25) invert correctly;
  unrepresentable inverses (≥1e39) return `None`; no
  arbitrary determinant threshold. Roundtrip precision
  limits from f32 input storage documented and tested
  with scale-aware tolerances vs f64 references.
- **MAT-03 (KMF.2)**: `Path::bounds` accumulates min/max
  manually over an `Option` (no `Rect::union` routing, so
  the origin is never lost); `Rect::union` semantics
  unchanged for its other callers (damage/map-rect).
  Non-finite points are skipped (documented change);
  empty/all-non-finite → `Rect::EMPTY`. MAT-14 residual:
  `command_device_bounds` now covers origin-starting
  paths (pinned by test); damage/scroll/incremental
  suites green, no new bounds authority.
- **MAT-12 (KMF.8A)**: coverage dispatch validates
  against *queried* device limits
  (`maxComputeWorkGroupCount` read from
  `VkPhysicalDeviceLimits` offsets 296+224..; verified on
  RADV 610M: [65535, 65535, 1024] groups, 1024
  invocations, size [1024,1024,8]). Zero-work dispatches
  are explicit no-ops; group math is checked ceiling
  division; caller edge/word conversions are fallible
  (`try_from` + `checked_add`) mapping to the existing
  `Unsupported` fallback-eligible class. Aggregate work
  estimate is checked-overflow only — no universal time
  budget is claimed; per-submit work remains bounded by
  the existing 64-job chunking and aggregate admission
  caps (REN-08). Limits surface in `GpuInfo`/
  `DiagnosticsInfo` and the Vulkan Lab.
- **Future KMF.9/KGA implications**: Vec3/Mat4 inversion
  and normalization should reuse the f64-intermediate +
  representability-check pattern and max-component
  scaling; normal matrices derive from the same inverse;
  GPU work limits generalize per-dispatch (groups ×
  local size checked against queried limits). No 3D
  types introduced here; 2D sizes unchanged
  (`PositionedGlyph` still 48 B).
- **GSUB memory/differential debt carried to KTE.3D**
  (from KTE.3B-H): plan accounting now exists
  (`gsub_bytes`); differential shaping validation vs an
  independent reference remains open (no hb-shape in the
  environment).

## KMF Consolidation II implemented (MAT-09/10/11)

- **MAT-09 (KMF.6A)**: `AnimationController::advance`
  folds signed travel modulo the period in O(1)
  (`rem_euclid`): Loop wraps, PingPong triangle-folds over
  the period-2 unfolded coordinate (phase + direction),
  Times counts boundary crossings arithmetically against
  the remaining cycle allowance, Once clamps at the travel
  end. Former iterative seams preserved (forward exact
  boundary restarts at 0, backward exact boundary rests
  at 1; PingPong exact peak faces backward, exact trough
  forward). Permanent tests: audit probe (100 ms:
  +350 ms -> 0.5/dir -1; +210 ms -> 0.1/dir +1, both were
  0.0 before), single-advance == many-small-steps property
  across modes/starts/directions, and ~1e9-cycle exact
  phase (2 ms duration, 2,000,000,001 ms elapsed -> 0.5).
  No wall-clock bound is claimed beyond O(1) arithmetic;
  phase precision for astronomically large f64 travels is
  bounded by the f64 Duration conversion itself.
- **MAT-10 (KMF.6B)**: `Curve::Spring` gains the true
  overdamped branch for damping ratio > 1 (two real poles
  at -omega*(zeta -/+ delta), delta = sqrt((zeta-1)(zeta+1))),
  evaluated in f64 through the pole exponentials (both
  exponents non-positive: huge omega*t settles to 1
  instead of overflowing cosh/sinh; near-critical limit
  accurate). The underdamped (zeta < 1) and critical
  (zeta == 1) formulas are unchanged; the [0.05, 1.5]
  clamp is preserved and now documented. Evidence:
  f=3, zeta=1.5, t=0.1 -> 0.431323 (was the critical value
  0.561960); zeta=1.001 sits within 2e-3 of critical at
  t=0.1; overdamped response is monotonic, lags critical
  everywhere, and never overshoots. Analytic derivation
  cross-checked against the ODE residual numerically.
- **MAT-11 (KMF.7)**: `gaussian_kernel` generates weights
  and normalization in f64, narrowed to f32 once. A sigma
  whose nearest-neighbor weight `exp(-1/(2 sigma^2))`
  underflows f64 to exactly 0 (sigma below about 0.026,
  including the whole f32 sigma^2-underflow region)
  returns the exact identity kernel `[1.0]`, so every
  blur path takes its radius-0 early return; the aarch64
  `blur_radius` mirror shares the same predicate.
  Evidence: sigma in {1e-30, 1e-20, 1e-12, 0.01, 0.025}
  -> `[1.0]` (1e-30 was all-NaN, blanking a white rect
  to background through the public blur path); sigma=0.5
  has real decreasing taps summing to 1; sigma=2 taps
  match an independent f64 reference to <1e-7; dispatched
  vs scalar blur parity (SIMD included) unchanged; golden
  frames unchanged.

## KMF.3 implemented (MAT-04 stroke, MAT-06 gradients)

### MAT-04 — stroke coordinate spaces

Previous semantics (preserved as the default): outlines
are built in device space with scalar width
`w * density * sqrt(|det|)` in all three CPU sites and the
shared GPU preparation (`prepare_contours`), so under
diag(4, 1) with w=2 both orientations measure 4 device px
(pinned by permanent tests).

New `StrokeSpace::Local` mode (`Paint::stroke_space`,
default `Device` for compatibility): device-flattened
contours (existing tolerance preserved) map back through
the inverse total, outline at the authored width in local
space (caps/joins/miters geometrically in local space),
then map forward through the full affine. Reference
widths `w*|det|/|A*t|` verified exactly: vertical 8,
horizontal 2 under diag(4, 1); round caps become ellipses
(extending 4 device px past the endpoint there);
reflections mirror the outline (uniform winding flip,
NonZero-safe); shear shears the outline. Singular or
non-finite totals yield no outline in Local mode; Device
keeps its historical linear-scale fallback of 1.0.
Visual bounds (`command_device_bounds`) already expand in
local space by width/miter terms before transforming, so
both modes are covered (pinned by test); KMF.2 preserved.

### MAT-06 — gradient coordinate contract

Contract: gradients evaluate in their local coordinate
system, `p_local = inverse(T) * p_device`, for fills and
masks on both backends. Findings and fixes:

- CPU fills already sampled through `inverse_total`
  (correct, unchanged).
- GPU fills approximated radial radius as `r*sqrt(|det|)`
  (wrong anisotropically). Fixed without ABI change:
  `pack_gradient` now writes the ellipse axes
  `A*(r,0)` / `A*(0,r)` into the previously unused
  from/to attributes and the four evaluating shaders
  (vector, vector_blend, rect, mask_grad; SPIR-V
  recompiled with glslc) solve `rel = alpha*u + beta*v`,
  `t = |ab|`. Singular axes fall back to t=0 (documented).
- Opacity masks pre-transformed the brush at record time
  (linear endpoints: correct; radial center-only with
  unscaled radius: wrong even under uniform scale).
  `OpacityMask::Gradient` now carries `(Paint, Transform2D)`
  (local paint + forward transform, mirroring the `Path`
  variant); CPU sampling applies the inverse per pixel
  (identity shortcut when the transform is identity),
  GPU packing uses the same forward transform. Singular
  mask transforms sample the local paint at the device
  point (documented fallback). Public API change is
  additive for constructors (identity transform) and
  documented here; direct variant construction gains the
  transform field.

Degenerate gradients keep existing semantics (zero-length
linear / zero-radius radial evaluate at t=0; non-finite
brushes are rejected by `Paint::is_finite` before raster).
Performance (interleaved x5 vs pre-KMF.3): allocations
and bytes identical on axis strokes, uniform/aniso device
strokes, curved strokes, radial fill and radial mask;
medians within a few percent except radial-mask CPU
(+20% with identical allocations, persisting with the
identity shortcut — attributed to binary layout rather
than the inverse mapping, not hidden). Golden frames and
bench checksums unchanged without regeneration; strict
Vulkan suite passes on the recompiled shaders.

Residuals carried forward unchanged: MAT-05 tessellation
error budgets (local flattening inherits device-flatness
via the inverse-mapped contours), MAT-15 robust
predicates, MAT-18 differential geometry, MAT-20 curve
representation, MAT-33 error bounds, KMF.9 spatial types
(not introduced).

## KMF.3-H correction (affine linear gradients)

The KMF.3 assumption "linear t is affine-invariant" was
false: projecting onto device-mapped endpoints is exact
only for similarities. Counterexample (diag(4,1),
a=(0,0), b=(10,10), p=(0,10)): local t = 0.5, device
projection = 100/1700 = 0.0588. Fixed everywhere with
the covector `g = A^-T d / (d.d)`, `t = dot(q - A*a, g)`:
GPU shaders (4 files, SPIR-V recompiled; from/to now
carry point+covector, no ABI change), GPU packing, and
the CPU mask fast path — which now applies only under
identity/similarity transforms (bit-identical legacy
path), with exact per-pixel local sampling otherwise.
Radial axes now use the linear part directly
(`A*(r,0)`, `A*(0,r)` via map_vector; no subtraction
cancellation), with finiteness guards. Singular
transforms: CPU fills sample the local origin (existing
contract, now also used by CPU masks); GPU falls back
to t=0 (documented degenerate divergence).

## KMF.4 implemented (adaptive tessellation, MAT-05)

Circular arcs (stroke caps/joins): step count from the
sagitta budget `theta_max = 4*asin(sqrt(tol/(2r)))`
(tol = 0.25 physical px), replacing fixed PI/8 steps.
Measured: r=1000 semicircle error drops from ~19 px
(fixed steps at clamp) to <= 0.25 px; small caps use
fewer steps than before (bench bytes -21% on the
small-caps workload). Step and total outline point
budgets clamp with bevel/butt deterministic fallback
and explicit reporting.

Affine bound: Local-mode arc tolerance divides by
`sigma_max(T)` (largest singular value of the total
linear part incl. density, f64; never sqrt(det)):
`device_error <= sigma_max * local_error`.

Bezier flattening contract (documented in curves.rs):
stopping on control-to-chord-segment distance <= tol
bounds curve-to-chord deviation at 0.5*tol (quadratic)
and 0.75*tol (cubic) w.r.t. the chord line, since
perpendicular distance <= segment distance. Symmetric
Hausdorff distance is not claimed. `flatten_detailed`
reports depth-limit and segment-budget exhaustion
and no certified bound applies after those stops;
defaults preserve prior behavior within the new total
budget (1M curve segments). Stroke centerline error is
certified as above; thick-stroke outline error is
bounded by centerline error plus outline construction
in the same space (no universal stroke certification
claimed beyond the arc sagitta and centerline bounds).
Centerline flattening for Local strokes happens in
device space first, so its tolerance is already
device-denominated.

Numerical stability: midpoint and squared-length paths
use f64 intermediates where demonstrated (midpoints
always, segment distance above 1e15 magnitudes);
stroke unit/perpendicular/miter lengths use hypot.
Residuals: MAT-15 exact predicates (near-collinear
join threshold remains absolute 1e-9 in local units),
MAT-18/20/33 and KMF.9 unchanged as future work.

Golden/bench: golden frames unchanged. Two bench
checksums regenerated explicitly after quantification:
bezier-1000 (3 channel values differ, max delta 3 —
f64-midpoint ulp differences under the identical
tolerance criterion) and translucent-strokes-1000
(12 130 channel values, 0.44%, max delta 13 — adaptive
join arcs within the certified 0.25 px sagitta vs the
previous fixed-step 0.048 px at that radius).

## KMF.8 implemented (spatial GPU coverage)

Baseline architecture: one compute dispatch per mask job;
every sample point scans every edge (work =
pixels x edges x S^2), with S=8/4 chosen by a size
threshold, Auto-mode rejection above 8M estimated
evaluations, per-job limits (262 144 edges / 16.7M
pixels) and aggregate per-frame SSBO admission caps
(64 MiB edge + 64 MiB output, KMF.8A/REN-08). MAT-12
dispatch-dimension safety was already complete; MAT-13
is a sampling-model difference (CPU 4 analytic sub-rows
vs GPU SxS point grid), now pinned by analytic strip
fixtures (CPU within sub-row quantization, GPU within
one sample step; no parity claimed).

Spatial reduction adopted conditionally: horizontal
32px bands. For the +x ray-cast shader model, edges
whose y-range misses a band cannot cross any ray in it
— for both fill rules, with no winding baseline needed
(each sample is independent). Banding activates only
when the estimated banded work at least halves the
unbanded estimate; otherwise the legacy single dispatch
over distinct edges runs unchanged (measured: tall-edge
scenes would otherwise pay 25x dispatches for no gain).
Horizontal edges are dropped from banded lists (they
never satisfy the half-open crossing test). Reference
counts are checked against the edge budget before
allocation; overflow falls back to the legacy single
band, then to counted Hybrid by the existing limits.
Push constants grew one u32 (`band_y`, 28->32 B);
SPIR-V recompiled; strict Vulkan suite passes.

Measured (RADV, interleaved): explicit-GPU wall times
are at parity with/without banding on the baseline
scenes (brute-force y-rejection is already cheap; the
earlier ~20% radial-mask delta vs pre-KMF.3 is not
reproduced against the immediate baseline and was not
attributable to the inverse mapping — identity-shortcut
experiment). The demonstrated benefit is routing
accuracy: Auto-mode work estimates now reflect per-band
references, and per-dispatch work is bounded by band
height. Diagnostics expose edges, references, bands,
dispatches and last-frame estimated work
(DiagnosticsInfo + Vulkan Lab).

KMF.4 truncation hardening: segment-budget exhaustion
now always preserves each curve's endpoint, so limited
contours stay complete (coarse) instead of silently
open; depth/budget flags remain the uncertified signal.

Residuals: MAT-15 exact predicates (shader crossing
test uses f32 division by (y2-y1); near-horizontal edges
rely on the same half-open convention as the CPU
scanline), singular-gradient CPU/GPU fallback divergence
(KMF.3-H, degenerate only), per-chunk submit latency
with many-band jobs. KMF.10A and KMF.9 can build on the
banded work accounting and certified tessellation
contracts; no 3D types introduced.

## KMF.10A integrated acceptance (MAT-01..14 matrix)

Classification of every original audit item against the
current implementation:

- **MAT-01 — Corrected and verified.** hypot lengths,
  max-component normalization; consumers audited in this
  increment (stroke unit/perpendicular now hypot-based;
  curve distance dual-path f32/f64).
- **MAT-02 — Corrected with residual limitations.**
  Hybrid f32 fast-path (bit-identical in normal ranges)
  + f64 intermediates with representability checks.
  Residual tests added: `I - A*A^-1` bounded scale-aware
  (`tol * |A|_F * |A^-1|_F`) incl. diag(1,1e-12) and
  translation-cancellation cases; exactly-singular
  matrices return None. Conditioning itself is inherent
  (f32 input storage); no determinant-only threshold.
  Benchmark discrepancy resolved with evidence: library
  inverse vs bare f32 formula are bit-identical (same
  accumulator) but the library call measured ~3.8x the
  inlined local formula cross-crate; `#[inline]` narrows
  it to ~3.1x (remaining cost is the finiteness checks).
  At per-path call sites this is nanoseconds.
- **MAT-03 — Corrected and verified.** Option-accumulated
  path bounds; origin preserved.
- **MAT-04 — Corrected (new mode) + intentional legacy.**
  `StrokeSpace::Device` historical scalar semantics are
  the default; `StrokeSpace::Local` is geometrically
  exact (KMF.3). Flatten-then-inverse-map for Local
  inherits device flattening tolerance.
- **MAT-05 — Corrected with residual limitations.**
  Sagitta arcs + sigma_max scaling + documented one-sided
  Bezier bounds (0.5tol/0.75tol); no symmetric Hausdorff
  or universal thick-stroke certification claimed.
  Budget/depth exhaustion is flagged, never certified.
- **MAT-06 — Corrected.** Exact local-space evaluation
  everywhere (covector linears, ellipse radials). The
  KMF.3-H singular CPU/GPU divergence is now aligned:
  CPU fills/masks sample at the gradient origin (t=0)
  when the total transform is singular, matching the
  GPU zero-covector fallback.
- **MAT-07 — Intentional architectural contract.** SDR
  straight RGBA8 with premultiplied blending, single
  rounding per operation, gradient interpolation in
  premultiplied space. No HDR/linear-light (future
  spatial color work must change storage+blending
  end-to-end, not a local fix).
- **MAT-08 — Corrected and verified.** Owner-font
  scaling preserved through GSUB/GPOS/normalization/
  bidi (conformance suites green).
- **MAT-09/10/11 — Corrected and verified.** Permanent
  fixtures retained (modular periodics, analytic spring
  regimes incl. true overdamped, f64 Gaussian identity
  guard).
- **MAT-12 — Corrected and verified.** Queried device
  limits, checked group math, aggregate SSBO admission,
  banded work estimates; no duration claim.
- **MAT-13 — Characterized approximation.** CPU 4
  sub-row analytic coverage vs GPU SxS point sampling;
  analytic strip fixtures pin both within their
  quantization bounds (CPU: one sub-row; GPU: one
  sample step). No exact parity claimed.
- **MAT-14 — Corrected with residual limitations.**
  Conservative expansions everywhere (strokes incl.
  miter terms, shadows, AA); text bounds remain a
  heuristic by design (backend shaping unknown at
  command level) — widened in KMF.10A to 4em/glyph,
  -4em left, -4em..+3em vertical with a permanent
  extreme-placement test. Fonts with placements beyond
  those margins can still exceed the estimate; the
  only fully safe bound is None (never cull), left as
  the documented escape hatch rather than a new
  damage authority.

Confirmed defect found and fixed in this acceptance:
`VkPhysicalDeviceLimits` compute-limit offsets in
`read_properties` were shifted by one u32 (+4 bytes:
read count[1..3], invocations as count[2], size[0] as
invocations), verified with `offsetof` against the
system `vulkan_core.h` (limits@296, count@220,
invocations@232, size@236, timestampPeriod@424).
Overly strict on Y/group counts and mislabeled in
diagnostics; now corrected and pinned by offset tests
for host structs (GpuEdge/CoveragePush repr(C);
GradAttrs is serialized field-by-field, not repr(C)).

MAT-15 foundation implemented narrowly:
`orient2d_sign` (filtered f64 with Shewchuk error bound,
exact expansion fallback) now drives stroke join
classification, replacing an absolute 1e-9 cross
threshold that misjudged tiny turns at huge scales
(permanent test at 1e20). Intersection coordinates and
signed-area sums remain approximate constructions;
exact signs do not imply exact geometry. Full robust
predicates (orient3d, incircle, adaptive precision
tiers) remain future work.

Numerical contracts (MAT-33, concise): absolute error
for tolerances in physical pixels (flattening, sagitta);
relative error for conditioning (inverse residuals vs
Frobenius products); ULP-level differences acceptable
only where a test pins the exact path (inverse fast
path, mask fast path bit-identity claims); conservative
bounds must over-cover (damage, arc budgets via
sigma_max); empirical sampling is evidence, not proof;
exact predicates exist only where stated (orient2d).
Non-finite geometry: rejected at paint level, skipped
per segment in flattening/stroking (contour keeps the
finite remainder), never allocated from unchecked
counts, and never certified.

API compatibility since the SDK pin (31c1440, unchanged
here): `Paint.stroke_space`/`StrokeSpace` additive with
Device default; `OpacityMask::Gradient` gained a
transform field (exhaustive matches must bind both
fields; constructors unchanged); `LayoutConfig.
paragraph_direction` additive field (exhaustive struct
literals need the field or `..Default::default()`);
`TextAlign::Start/End` are logical in RTL paragraphs
(behavioral change confined to RTL text, which
previously rendered in wrong order). No pin change and
no SDK publication in this increment.

KMF.9 readiness: reusable contracts are hypot-safe
lengths, f64-intermediate inversion with
representability checks, sigma_max stretch bounds,
orient2d signs, Option bounds accumulation, per-path
and aggregate budgets, and the covector (inverse-
transpose) pattern for normals. Open decisions for
KMF.9: coordinate handedness vs the y-down 2D frame,
matrix storage/composition convention (current 2D:
`x' = a*x + c*y + e` on column points), quaternion
sign canonicalization, perspective divide guards,
and density handling at the presentation boundary
only. No production 3D types introduced here.

## KMF.9 native spatial mathematics

New module `core::spatial` (zero dependencies, stack-only):
`Vec3`, `Vec4`, `Mat3`, `Mat4`, `Quat`, `Affine3D`, `Ray3D`,
`Plane3D`, `Aabb3d`, `BoundingSphere`, `Frustum`, plus
`perspective_rh`, `orthographic_rh`, `look_at_rh`,
`project_point`/`unproject_point`, ray intersection
functions, and `orient3d_sign`.

Conventions (verified against Vulkan clip rules): right-
handed world, +Y up, camera forward -Z; column vectors;
column-major storage (`cols[c]` = image of basis c),
composition right-to-left; radians; Vulkan clip depth
[0, 1] (z=0 at near). Vulkan mandates no world
handedness — this is a Kairux choice documented here.
The 2D logical screen space and `Transform2D` are
unchanged; spatial types do not appear in view/widget/
command structures.

Numerical contracts extend MAT-33: f64 intermediates for
lengths/determinants/pivoting inversion (Gauss-Jordan
with partial pivoting for Mat4, f64 adjugate for Mat3),
representability-checked narrowing (no result is claimed
representable merely because the input is finite), no
determinant thresholds for singularity (exactly-singular
pivots only), scale-aware Frobenius residuals in both
multiplication orders in tests, and conservative bounds
(one-ULP widening for transformed AABBs, Frobenius
maximum-stretch radius for spheres — never determinant-
average scaling).

`orient3d_sign` is MAT-15's 3D counterpart: f64 filtered
evaluation with a conservative error bound and an exact
Dekker-expansion fallback (two-sum/two-product chains
over exact f32 differences). Verified against an i128
reference on 20 000 deterministic cases plus coplanar
perturbations. Exact for all finite f32 inputs (triple
products stay representable in f64). Non-finite inputs
return 0. Intersections (ray-plane/AABB/sphere/triangle)
are approximate constructions, not watertight predicates.

Sizes (bytes/align): Vec3 12/4, Vec4 16/4, Mat3 36/4,
Mat4 64/4, Quat 16/4, Affine3D 48/4, Ray3D 24/4,
Plane3D 16/4, Aabb3d 24/4, BoundingSphere 16/4,
Frustum 96/4. CPU representations only; no GPU upload
layouts exposed (repr(C) is not std140/std430).

Benchmarks (release, deterministic varying inputs,
black_box, 200 000 ops, 5 samples, medians): vec3
dot+cross 10.3 ns/op, vec3 normalized 25.9, mat3 mul
19.0, mat3 inverse 25.3, mat4 mul 48.4, mat4 inverse
109.2, quat mul+rotate 25.8, quat slerp 102.4, affine
point 3.3, ray-triangle 0.9, aabb transform 37.6,
frustum classify 0.9 ns/op. Scalar stack code with no
allocations; no SIMD introduced (portable scalar
fallback is the reference; optimization evidence did
not justify architecture-specific unsafe code).

Gallery: Graphics Lab gained a `Spatial 3D` demo
projected cube wireframe plus quaternion-rotated axes
via the existing 2D Canvas (CPU mathematics only, not
native GPU 3D rendering) and a live diagnostics row
(MVP inverse residual, ray-AABB hit, orient3d sign).

No renderer, scene graph, camera runtime, mesh/depth
resources, or GPU spatial contracts were introduced.
KGA.1 baseline contracts are documented in roadmap.md.
KMF.10B (spatial acceptance) should add: GPU layout
contracts when a consumer exists, SIMD evaluation with
the scalar reference kept, arch-independent 1.88 checks
for the new module, and watertightness evidence if
ray-triangle ever feeds picking/culling decisions.

## KGA.1 spatial resources and scene data

Architecture audit (KGA.1A): no pre-existing CPU mesh or
generational-handle authority exists (font/render-target
generations are global counters; core IDs are plain u64
newtypes). KGA.1 therefore adds the single authority for
CPU mesh data without duplicating any existing system:
`core::mesh` (validated `MeshData`, `MeshError`, `MeshBounds`,
deterministic `fixtures::{triangle, quad, cube}`) and
`core::scene` (`SpatialResources` with generational
`MeshId { slot, generation }`, flat `SpatialScene` of
`SpatialInstance { InstanceId, MeshId, Affine3D, visible }`,
`PreparedScene` packets with per-kind `SceneGenerations`).
One Runtime/StateStore/compositor and the whole 2D system
are untouched; no spatial fields enter widgets, views, or
2D commands.

Validation rejects (never repairs) non-finite attributes,
attribute-length mismatches, ragged index counts,
out-of-bounds indices, and budget violations. Degenerate
(zero-area) triangles are valid geometry. Empty meshes
are valid with `bounds() == None` — distinct from
degenerate point/line bounds (MAT-03 preserved).

Budgets are checked before retention: 2^20 vertices and
3*2^20 indices per mesh, 64 MiB accounted per mesh, 256 MiB
aggregate, 1024 live meshes, 100 000 instances; accounting
uses actual Vec capacities plus a fixed 64 B metadata
allowance. Handle generations bump on slot reuse; at u32
overflow the slot retires permanently (never reused, so a
stale handle can never alias). Scene/store generation
counters saturate instead of wrapping.

Bounds: local `MeshBounds` from validated positions;
instance world bounds via the KMF.9 conservative
`transform_affine` (one-ULP widening) and Frobenius sphere
growth; unrepresentable transforms yield an unbounded
sphere and are never culled. `prepare()` optionally
classifies against a `Frustum` (Outside never eligible,
Intersecting always eligible) and records stats
(invisible/unresolved/culled); entries carry the mesh
generation they were folded against and never duplicate
vertex data.

Measured (release, 5 samples, medians): cube validate
(10k) 1.20 ms, register (1k) 0.24 ms; scene build
100/1k/10k/100k instances = 0.002/0.011/0.154/1.523 ms;
prepare = 0.009/0.077/0.995/9.635 ms; transform update and
lookup are O(1) (~0.001-0.002 ms per 1000 lookups).
Retained: one shared cube = 784 B accounted regardless of
instance count; instance storage 72 B/instance; prepared
entry 120 B. Sizes: MeshId/InstanceId 8 B, MeshData 96 B,
SpatialInstance 72 B, PreparedInstance 120 B.

Gallery: the Graphics Lab Spatial 3D scene now sources
its wireframe from a validated cube resource placed by a
scene instance through `prepare()` (CPU projection via
the 2D Canvas, unchanged disclaimer: not native GPU 3D),
and the diagnostics row reports live mesh/vertex/index/
instance counts, accounted bytes, resource and scene
generations, eligible count, and world bounds.

CPU/GPU boundary for KGA.2: CPU layouts here do not
define shader ABIs. A future upload must declare vertex
stride and explicit field offsets (note Vec3 is 12 B/4 B
aligned on CPU), column-major Mat4 upload order, u32
indices, std430/uniform alignment rules, bounded staging,
and deferred retirement under the existing Vulkan device/
queue/synchronization authorities with depth-image format
queries and indexed-draw support. No speculative GPU
types were introduced. KGA.3 camera/picking contracts
reuse `look_at_rh`/`perspective_rh`/`project_point`/
`unproject_point`; face winding/culling policy belongs to
the KGA.4 pipeline definition, not to mesh storage.

## KGA.2 native Vulkan spatial infrastructure

Ownership (unchanged authorities): the single
`VulkanContext` (instance/physical/logical device, graphics
queue) in `vulkan/instance.rs`, frame slots and fences, the
reusable synchronous staging buffer (prepare-phase
submit + fence-wait contract), texture-cache deferred
retirement at a 3-frame margin, and `GpuBuffer`/`GpuImage`
RAII creation in `vulkan/memory.rs` (now also retaining
`requirements_size` so requested vs allocated bytes stay
distinct). KGA.2 adds one backend-owned table inside
`GpuBackend`: `gpu::spatial::SpatialGpuState`.

Generations (KGA.2 §6 correction): saturation was NOT a
sound exhaustion policy (distinct states could share the
max value and alias prepared packets). All store/scene
counters now fail closed: at `u64::MAX` the mutation of
that kind is refused (`GenerationExhausted` / `false`)
with permanent regression tests. Mesh slot generations
already retired permanently on u32 overflow (KGA.1).

Identity vs revision (§7): `MeshId` is identity only.
Each entry carries a content `revision` bumped on
`replace` (also fail-closed at exhaustion);
`(MeshId, revision)` identifies content and is the GPU
cache key. `PreparedInstance.mesh_revision` carries it
into packets. Cross-store aliasing cannot produce a cache
hit because the cache stores the revision it uploaded
and revalidates against the live store on every ensure.

GPU mesh resources: position-only vertices (stride 12,
`R32G32B32_SFLOAT` @0), u32 indices, device-local buffers
created through the existing `GpuBuffer::create`; empty
meshes allocate nothing and draw nothing. Uploads are
bounded (64 MiB/staging batch), serialized explicitly
(not aliased), copied in one submit with transfer->shader
barriers, and fenced synchronously under the existing
staging contract — no per-mesh or per-frame device idle.
Cache: backend-owned `HashMap<MeshId, buffers>` keyed by
revision with a device-token guard; replacements retire
old buffers at frame+3 exactly like textures.

Budgets (§15): 384 MiB live vertex / 128 MiB live index
(requested), 256 MiB retirement backlog gate (new uploads
refuse, cache hits still serve), 1024 cached meshes.
Requested, requirement, retained, and retired bytes are
tracked separately in diagnostics.

Depth and target (§16-18): `select_spatial_depth_format`
queries optimal-tiling attachment support for D32_SFLOAT
then D16_UNORM, falling back to the backend's existing
depth+stencil format. On the RADV hardware used here,
D32_SFLOAT (VkFormat 126) was selected. The spatial
target (R8G8B8A8 color + depth, render pass, framebuffer,
pipelines) is created lazily on first spatial use,
reused at matching extent, and retired frame+3 on resize;
ordinary 2D frames allocate nothing. Viewport/scissor are
dynamic; culling is disabled in the probe (winding policy
belongs to KGA.4). Viewport sign: positive height is used
by the probe (flip-invariant test geometry); production
presentation must decide the Y-flip policy in KGA.4.

Shader ABI (§20): push constants = column-major Mat4
(64 B, ColMajor/MatrixStride 16 verified in SPIR-V) +
vec4 color at offset 64, 80 B total (<= the 128 B
guaranteed minimum). FFI structs used were verified
against the system `vulkan_core.h` (enum values
126/124/129/106, access bits 0x2/0x4, stage bits,
struct sizes/offsets); validation layers caught one real
bug during development (invalid stencilStoreOp), fixed.

Execution evidence (§19/21/22, RADV/Linux, strict +
`KAIRUX_VULKAN_VALIDATE=1`, zero validation errors):
indexed draws of a far triangle and a near cube render
into the real color+depth target; the center pixel is
the near geometry's red in BOTH draw orders (depth LESS,
clear 1.0, writes on), read back through a transfer copy.
First upload ~1.23 ms (sample max), replacement re-upload
median 0.218 ms, target resize roundtrip median 0.187 ms
(release, 5 samples; CPU wall of the synchronous paths).

Gallery (owner directive KGA.2): Engine Labs gained a
Spatial Studio diagnostics row fed by real
`DiagnosticsInfo` spatial counters (meshes, vertex/index
bytes, uploads, retired bytes, depth format, target
extent/bytes). Ordinary 2D Gallery frames allocate no
spatial resources, so the row honestly reads idle/zero;
the wireframe demo remains labeled CPU projection.
Native screenshots are unavailable in this environment:
the session is Wayland with rootless Xwayland, and X11
root grabs capture the black Xwayland root (mean 0),
not Wayland surfaces (diagnosed with bounded
`ffmpeg x11grab` attempts; the app itself runs).
Visual acceptance is therefore PENDING while technical
acceptance passes on the strict probe; see the policy in
AGENTS.md. No viewport presentation is claimed before
KGA.4/KGA.5.

KGA.3 readiness: camera VP and viewport data, picking
rays via `unproject_point`, scene/resource generations
and revisions are all available as fail-closed inputs.
KGA.4 still owes: production pipeline (culling/winding
policy, instance transforms from `PreparedScene`,
per-frame submits without synchronous fences), frame
integration, and the Y-flip/viewport decision.

## KGA.3 camera, viewport and picking

Residual audit outcomes (§5-7):
- GPU cache aliasing across independent stores was REAL:
  identical `(slot, generation)` handles from two stores
  hit the same cache entry. Fixed by process-unique store
  identity (`SpatialResources::store_id`, atomic counter
  from 1) included in every GPU cache key and in
  `PreparedScene`. Regression tests at both levels
  (store uniqueness; two-store GPU non-aliasing uploads).
- Retirement frame+3 audited against actual fences: all
  spatial submits are synchronous (fence-waited in the
  staging contract) and the margin mirrors the texture
  cache's frame-slot waits; no lifetime gap demonstrated
  for current paths. Future async KGA.4 draws must retire
  against their frame slots explicitly.
- Budget admission now also checks Vulkan memory
  requirements (`requirements_size` sums) after buffer
  creation, in addition to requested-byte pre-checks;
  requested/allocated/retained/retired stay distinct in
  diagnostics (new `spatial_*_alloc_bytes` fields).

Camera (`core::camera`): validated `Camera` (position,
normalized quaternion orientation, perspective fov or
orthographic half-height, near/far, aspect) with
fail-closed generation-bumping mutators
(pose/projection/viewport). `CameraDerived` caches view,
projection, VP, inverse VP (computed once per derive,
not per pick), frustum, and basis; stale matrices are
never served after mutation (generation-keyed).

Viewport: logical `Rect` + physical extent + density
(applied once). Half-open inside test; NDC y-up vs
logical y-down flip is in the mapping only. Project
rejects perspective points at/behind the camera plane
(clip w <= 0). Picking rays originate on the near plane
with unit direction (perspective rays converge at the
camera; orthographic rays are parallel) — parameter `t`
is world distance from the near-plane point.

Picking (§19-25): broad phase = conservative world AABB
(reject only on justified ray-AABB miss; unbounded bounds
fall through to narrow phase); singular transforms are
counted `Unsupported`, never silently tested; invisible
and deleted-mesh instances never hit. Narrow phase runs
in mesh-local space with the ray parameter preserved
(direction transformed, never renormalized). Nearest hit
by `t`, deterministic tie-break (scene order, then
triangle index). Budgets (`max_candidates`,
`max_triangles`) fail closed to `BudgetExhausted` with
no partial hit claimed. Hit carries instance/mesh/
revision, triangle index, `t`, world+local positions,
barycentric, geometric normal (world winding) and
interpolated vertex normal when supplied.

Watertightness (§22): the f32 Moller-Trumbore path shows
double-hits on 65/65 shared-edge samples of the diagonal
fixture (no cracks there, but ambiguous ownership).
New `ray_triangle_watertight` classifies by edge-function
signs at the f64 plane parameter after dominant-axis
cyclic projection; shared-edge rays count as inside for
both adjacent triangles (num == 0 in exact arithmetic),
so coverage has no cracks on the fixture suite (dyadic
axis-aligned 65/65, slanted interior edge 63/63;
quad-corner endpoints excluded — f32 origin construction
shifts those crossings by ~1e-7). Residual ambiguity is
f64 rounding of degree-3 sign products, documented; no
stronger claim is made. Picking uses the watertight path.

Latent bug found by picking (§22 correction duty):
`Mat3::inverse` returned the cofactor matrix without the
adjugate transpose. Symmetric/diagonal tests hid it;
shear picking exposed a 0.5-unit reconstruction error.
Fixed (transpose applied) with non-symmetric residual
regressions in both multiplication orders. This also
corrects `Affine3D::inverse` and normal transforms for
all non-symmetric linears (behavior change confined to
previously-wrong cases).

Performance (release, 5 samples, medians): camera derive
(cached or after pose change) ~0.0015 ms, project
~0.0014 ms, picking-ray ~0.0014 ms (single ops);
scene picking over 100 cube instances: hit 0.009 ms,
broad-reject miss 0.006 ms. The KGA.2-era 0.93 ns
ray-triangle figure was a constant-input artifact and is
superseded by these varying-input measurements; no
sub-ns claims are made.

Gallery (§28-32): Spatial Studio is now interactive —
orbit/zoom/reset/projection buttons, drag-to-orbit and
tap-to-pick on the scene (GestureDetector -> Signals ->
Camera/Viewport/picking in build), two real mesh
instances (rotated cube, scaled triangle) prepared with
frustum culling and projected through the 2D Canvas
(labeled CPU projection). Diagnostics show camera
yaw/pitch/dist/mode and the live pick report (nearest
hit instance/triangle/t, candidates, tested triangles).
Widget builds have no backend handle, so picking runs
CPU-side in build (the KGA.2 Vulkan probe remains the
native evidence on its test path).

Screenshots (§30-31): the session is Wayland (niri
26.04) with rootless Xwayland. X11 root grabs capture
the black Xwayland root (mean 0, verified — surfaces are
Wayland-native). `niri msg action screenshot-window`
(screencopy protocol) works natively: a real capture of
the running Gallery home page was obtained
(`Screenshot from 2026-12-15 23-48-07.png`, 954x1072,
window 236 focused; copy at
`/tmp/opencode/gallery_native_home.png`). Navigating to
Spatial Studio needs synthetic pointer input: no
wtype/ydotool/grim installed, niri IPC has no injection
action, and XTest/XSendEvent synthetic events do not
reach rootless Xwayland surfaces (demonstrated: three
bounded attempts, screen unchanged). Visual acceptance
of Studio interactions therefore remains PENDING;
technical acceptance passes via the interactive-path
tests and gallery suite. No screenshot was fabricated.

KGA.4 readiness: consume `CameraDerived` (view_proj,
frustum, viewport) per frame; per-instance transforms
from `PreparedScene` (store-scoped, revision-keyed);
depth LESS with the [0,1] convention; viewport Y policy
(positive-height probe used so far — production must
either keep NDC->fb flip in the mapping as in KGA.3 or
adopt negative viewport height under Vulkan 1.1 rules);
front-face/culling policy belongs to the pipeline
definition (picking is winding-agnostic by design);
opaque draw order is free under depth testing; spatial
target reuse/retirement already exists from KGA.2.

## KGA.4 native production spatial rendering

Renderer (`gpu::spatial::spatial_render_production`):
consumes `PreparedScene` + `CameraDerived` + validated
resources; no second scene authority or compositor.
Per-instance MVP is CPU-composed (`view_proj * model`)
into the existing 80 B push block (column-major,
SPIR-V-verified in KGA.2); colors are deterministic
per-instance hashes (no materials). Two production
pipelines share the probe layout: BACK culling with
front-face CW for det>=0 models and CCW for reflections
(positive viewport height flips NDC winding — the flip
lives in exactly one place). Synchronous fence contract
retained from KGA.2 (async frame slots are KGA.5 work);
retirement at frame+3 is therefore backed by completed
fences on every spatial submit path.

Correctness fixtures (strict + validation layers, zero
errors): depth order independence under reversed packet
order; reflected (det<0) single triangle visible
(decisive front-face test); far-plane exclusion;
stale-packet entries skipped by revision (never drawn
with wrong content); cross-store packets rejected;
upload cap defers without drawing; target resize
retires the old bundle. 1000-instance shared-mesh grid:
841 drawn after correct frustum culling of corners,
10 092 triangles, exactly 1 upload (release wall
3.69 ms including first target/pipeline creation).

Residual closures: cross-store GPU aliasing fixed in
KGA.3 (store in key + packet); camera derived cache is
instance-local (generation equality across cameras
cannot alias — regression test); `transform_affine`
now evaluates corners in f64 before narrowing + 1 ULP
widening (cancellation fixture at 1e6 translation);
picking range cap `max_t` (camera callers pass
far-near; far geometry is no longer a visible hit).

Integration (§26-27): widget builds register an explicit
`SpatialRenderRequest` through `BuildContext` (the
diagnostics-snapshot convention); the Runtime executes
it on the backend after commit and installs the outcome
as the next build's preview snapshot, scheduling one
rebuild (parameter-hash guard prevents loops). Gallery
paints the preview through a labeled temporary readback
bridge (run-length rects at 460x240); CPU backend
reports unsupported honestly. Zero-copy composition
remains KGA.5.

Gallery (§28-35): direct startup via
`KAIRUX_GALLERY_LAB=spatial-studio` (env, deterministic;
pure predicate unit-tested) opens Engine Labs at the
Graphics lab on the Spatial 3D scene. Scenarios: Indexed
Mesh, Depth Lab (order reversal + depth offset),
Instance Lab (100/1,000/10,000 shared-cube grid),
Culling Lab (visible/edge/outside + cull toggle);
orbit/zoom/reset/projection controls and tap picking
with far-range cap. Native screenshot captured via niri
screencopy (`Screenshot from 2026-12-16 00-12-19.png`,
954x1072; copy `/tmp/opencode/kga4_spatial_studio_native.png`):
production-rendered cube+triangle visible through the
bridge, diagnostics showing drawn=2 tris=13 depthfmt=126
(D32_SFLOAT). Navigation/interaction beyond startup
still needs real pointer injection (unavailable here);
visual acceptance of interactions remains pending,
technical acceptance is demonstrated.

(KGA.5 removed the request channel and the readback bridge
described above.)

KGA.5 readiness: spatial target sampling as texture,
layout transitions at composition, same-device
compositing into the 2D frame, widget viewport binding,
clipping/opacity/damage for spatial surfaces, target
pooling for multiple viewports, input routing already
exists (GestureDetector), async frame-slot submits for
spatial draws, and retirement of the readback bridge.

## KGA.5 3D scenes inside the interface

`SpatialView` replaces the request channel and the readback
bridge of KGA.4. A view is one display-list command,
`DrawSpatial`, and the frame that contains it also draws its
scene: there is no second submission and no frame of delay.

- **Targets.** The render pass, layout and pipelines are shared;
  they do not depend on the extent. Each view draws into its own
  color and depth target. Targets are reused by extent, retired
  after 120 idle frames, and limited to 512 MiB on desktop and
  128 MiB on phones.
- **Composition.** Before the 2D passes, each view whose picture
  changed is drawn into its target. The image pipeline then
  samples it as premultiplied color, so clips, rounded corners,
  transforms, layers and opacity need no 3D code. The vertex
  shader turns y down, so `det >= 0` instances are CCW.
- **Reuse.** The key of a picture is a fingerprint of its
  content (meshes, instances, colors, camera) and its extent.
  Pictures still valid are claimed before any target is given
  away. `spatial_views_drawn` counts the views drawn.
- **Quality.** Four samples a pixel, resolved at the end of the
  pass. Depth and samples are transient attachments, in lazily
  allocated memory where the device has it. A view whose samples
  do not fit in the budget is drawn with one.
- **Limits.** A view that does not fit is left out and reported
  as an unsupported operation; the rest of the frame is drawn.
  Meshes are freed when their `SpatialResources` is dropped.
- **CPU renderer.** It draws the background of the view and
  prints one notice. There is no CPU rasterizer for 3D.

`tests/spatial_view.rs` covers it, with no errors from the
Vulkan validation layer. Colors are flat: lights, materials,
mesh textures, shadows and model loading are not part of KGA.5.

Physical check (2026-12-24, Android phone with Adreno 619):
the Gallery scene was drawn at 971x660 with four samples
(23.8 MB). A tap picked the face under it, a drag turned the
camera, and the 1,000-instance scene and page scrolling were
right, with no crash. Visual acceptance belongs to the owner.

## KGA.6 lights and materials

- **Geometry.** Vertices are position and normal (24 bytes).
  Instances carry their transform and material (80 bytes) in one
  buffer, so all the instances of a mesh take one draw command;
  mirrored ones take a second. The CPU makes positions relative
  to the camera: a scene 1,000,000 units from the origin gives
  the same pixels as one at the origin.
- **Normals.** They follow the cofactors of the transform, which
  holds for uneven scales and mirrors. A mesh without normals
  uses those of its triangles.
- **Lights.** Ambient light plus up to 8 directional or point
  lights (`MAX_LIGHTS`). With intensity 1, a white matte surface
  that faces the light is white. Point lights fall with the
  square of the distance and end at their range. A scene that
  sets neither lights nor ambient gets a default light.
- **Materials.** `SpatialMaterial` is the metal and roughness
  model of glTF 2.0 (GGX, height-correlated Smith, Schlick),
  with emissive color. `unlit` shows the exact color.
- **Color.** Light adds up in linear values and is converted to
  sRGB in the shader. What exceeds white is cut: there is no
  tone mapping.
- **Ambient reflection.** It uses a fit made for this shader.
  Karis' published fit was off by up to 0.44 from the integral
  of these equations at grazing views, and drew polished metal
  15% too dark seen head-on. This one stays within 0.07.

`tests/spatial_view.rs` holds the equations written apart from
the shader and compares pixels: angle, distance, range, uneven
scale, mirrors, 27 materials and angles (3 levels of 255) and
ambient light against its integral (8 levels of 255). No errors
from the Vulkan validation layer.

Physical check (2026-12-24, Android phone with Adreno 619, view
of 971x660 with four samples). Whole-frame GPU time during a
drag, which includes the 2D page; median of 5 to 7 drags:

| Scene | Before | After |
|---|---|---|
| Colored cube, default light | 29.9 ms | 28.1 ms |
| 1,000 cubes, default light | 26.7 ms | 25.4 ms |
| Spheres filling the view, default light | - | 23.9 ms |
| Spheres filling the view, 8 lamps | - | 25.2 ms |

The phone changes its GPU clock on its own: single readings of
one scene went from 22 to 37 ms, so the first two rows show no
measurable change, not a gain. The last two were steady: seven
more lights cost about 1.3 ms, and the limit of 8 stays.

Limits: metals reflect lights but no surroundings, so they look
dark away from the lights. Shadows, textures, transparency and
model loading are not part of KGA.6. Visual acceptance belongs
to the owner.

## KGA.7 textures

- **Store.** `SpatialResources` owns the textures next to the
  meshes: up to 1,024, of 4,096 pixels a side and 256 MiB in all.
  A `TextureId` is never used again. Pictures are `RgbImage`;
  there is no alpha until transparent materials exist.
- **Maps.** `SpatialMaterial` has a color map, a metal and
  roughness map (blue and green, as in glTF) and a normal map.
  Each multiplies or tilts what the material says. A map is
  ignored when the mesh has no texture coordinates or its texture
  was removed.
- **Coordinates.** `[0, 0]` is the top left corner of the
  picture. Vertices take 32 bytes. The test meshes had them upside
  down or not at all; nothing drew them before.
- **Color.** The map decides how a picture is read: color maps
  use an sRGB format, so filtering and mipmaps average light, and
  the others a linear one. A picture used both ways takes two
  images.
- **Normals.** The directions of the picture on the surface come
  from screen derivatives, so meshes need no tangents. Uneven
  scales, mirrored objects and mirrored pictures are right.
- **Mipmaps.** The GPU halves each picture down to one pixel.
  Sampling is trilinear, without anisotropy: floors seen at a low
  angle lose detail sooner than they could.
- **Binding.** Instances with the same mesh and maps share a draw
  command. The descriptor sets live for one frame. The shader
  reads only the maps that a draw has.
- **Budget.** 512 MiB on desktop and 128 MiB on phones, apart
  from the 2D images. The least recently used textures give way;
  a view whose own textures do not fit is left out and reported.
  `spatial_textures` and `spatial_texture_bytes` are in the
  diagnostics.

`tests/spatial_view.rs` compares pixels with values computed apart
from the shader (3 levels of 255): orientation, tint, wrapping,
the light of an averaged checkerboard, metal and roughness against
the same material without maps, and tilted normals in six cases.
No errors from the Vulkan validation layer. The Gallery scene is
Engine Labs, Graphics, Spatial 3D, Textures.

Pending: the physical Android check, its frame time and its GPU
memory. Visual acceptance belongs to the owner.

## KGA.8 joints and poses

- **Mesh.** `MeshData::joints` has a `VertexJoints` for each vertex:
  up to four joints and their weights, as in glTF. Weights that are
  negative or do not add up to 1 (within 0.001) are refused; what is
  left of the difference is divided away when the mesh bends.
- **Skeleton.** `SpatialSkeleton` holds up to 1,024 joints, parents
  first, with their places at rest. `pose` takes a place for each
  one, relative to its parent, and returns what moves the mesh from
  its rest. It has no names, clips or blending: the app decides.
- **Scene.** `set_pose` belongs to an instance and is shared by the
  clones of a scene. An instance without a pose shows its mesh at
  rest, and so does one whose mesh was replaced by another with more
  joints. A pose with missing or not finite places is refused.
- **GPU.** The joints of the vertices, 24 bytes each, follow the
  vertices in the same buffer. The poses of a frame go to one
  storage buffer, 48 bytes a joint and at most 64 MiB. Instances of
  a mesh that have a pose share a draw command. They have their own
  pipelines, built when the first one is drawn, so scenes without
  joints cost the same as before.
- **Normals** follow the cofactors of the blended transform, which
  is right for uneven scales. A joint that mirrors the mesh shows
  its inside: mirror the instance instead.
- **Bounds.** Each joint has the box of the vertices that follow it.
  A bent vertex lies between the places where its joints take it,
  so those boxes, moved by the pose, hold the bent mesh. Culling
  and picking use them. Picking then bends the mesh on the CPU.
- **Shaders.** `spatial.vert` makes two files: `spatial.vert.spv`
  and, with `glslc -DSKINNED`, `spatial_skinned.vert.spv`.

`tests/spatial_view.rs` compares four instances, bent by the GPU,
with the same shapes computed on the CPU and drawn without joints:
at rest, bent both ways and mirrored, with uneven scales and light.
It also checks culling, picking and what is refused. No errors from
the Vulkan validation layer. The Gallery scene is Engine Labs,
Graphics, Spatial 3D, Poses.

Joints blend linearly: a joint that twists a lot makes the mesh
thinner there. Use more joints for those parts.

Pending: the physical Android check and its frame time. Visual
acceptance belongs to the owner.

## KGA.9 shadows

- **Light.** `SpatialLight::cast_shadows`, for one directional light
  of a scene. A second one, or a point light, is refused with
  `SceneError::UnsupportedShadow`. Unlit objects neither cast nor
  show shadows: one of them may be the sky around the scene.
- **Map.** One depth picture of 2048 texels a side, 1024 on Android,
  for all the views, which are drawn in turn. It takes 16 MiB, 4 MiB
  on Android, only while scenes have shadows: 120 frames after the
  last one it goes back to a texel.
- **Fit** (`core::shadow`). The map covers what is at the same time
  in the picture, on a lit object and under something that casts.
  Objects out of the picture cast too. The size grows in steps of a
  quarter of an octave and the map moves by whole texels, so still
  shadows do not shimmer when the camera moves.
- **Depth pass.** It uses the vertex shaders of the picture, so poses
  bend the shadows too, without a fragment shader. Both sides of a
  mesh cast.
- **Filter.** Nine reads that compare and blend, a tent of five
  texels. The surface is read off its place along its normal, by the
  reach of the filter times the sine of the angle of the light. That
  is what a flat surface needs not to shade itself, and it is zero
  where the light falls straight.
- **Picking.** `ray_triangle_watertight` projected each triangle along
  the main axis of the ray. A triangle that holds that axis has no
  area there and was missed: a floor seen from less than 45 degrees,
  for one. The test now takes the sign of the volume of the ray with
  each side, which has no such case and is exactly opposite for the
  two triangles of a shared side.

`tests/spatial_view.rs` follows a ray to the light for each pixel of a
scene with a cube, a mirrored ball, a bent mesh and a sheet out of the
picture. Away from the edges, pixels in shadow must look as without
the light and the others as without shadows. That test found the error
of the picking. No errors from the Vulkan validation layer. The
Gallery shows it in Engine Labs, Graphics, Spatial 3D, Sun and
shadows.

Limits: one map covers the whole picture, so large scenes get coarse
shadows; there are no cascades. Smooth meshes with few triangles may
show their facets where the light just grazes them.

Pending: point lights, the physical Android check and its frame time.
Visual acceptance belongs to the owner.
