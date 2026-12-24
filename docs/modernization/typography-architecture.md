# Typography Architecture & International Capability Program (KPA-II.3)

Architecture and design increment: no production typography
implementation changes. Classifications: **Implemented +
validated**, **Partial**, **Implemented, insufficiently
validated**, **Missing**, **Deferred**. Partial support never
implies specification conformance.

## 1. Capability inventory

| Capability | Class | Evidence |
|---|---|---|
| SFNT parsing (TrueType `glyf`) | Implemented + validated | `parser.rs` supports standalone faces and collections |
| cmap (formats used by embedded/system faces) | Implemented + validated | `parser.rs` cmap subtables |
| Glyph outlines (quadratic `glyf`) | Implemented + validated | rasterizer + golden/visual suites |
| Font discovery (system dirs) | Implemented + validated | `manager.rs`, 512-face cap, per-face byte budget |
| Embedded faces | Implemented | Roboto family under `lib/assets/fonts/` |
| Cross-font fallback + `.notdef` | Implemented + validated | ordered chain in `layout.rs` (`FontLookup`) |
| Grapheme segmentation (UAX #29) | Implemented + validated | Unicode 15.0.0 tables (`unicode_tables.rs`), grapheme tests |
| Line breaking | Implemented + validated | Unicode 15 UAX #14 with numeric tailoring, verified against LineBreakTest; layout also uses grapheme-safe emergency wrapping |
| Kerning | Partial | GPOS `kern` PairPos (types 2 + extension 9) formats 1–2 with value-format filtering; legacy `kern` format 0 fallback (`kerning.rs`) |
| GSUB shaping | Implemented + validated | `gsub.rs`: types 1–8, nested lookups, joiners |
| GPOS positioning beyond kern | Implemented + validated | `gpos.rs`: mark, cursive and contextual positioning |
| Bidi / RTL | Partial | Unicode bidi resolution and line reordering; caret validation remains open |
| Arabic joining/shaping | Partial | Unicode 16 joining types, contextual GSUB and GPOS; script tests |
| Indic shaping | Partial | `devanagari.rs` shapes Devanagari syllables; other Indic scripts remain open |
| Script itemization | Missing | fallback resolves per codepoint, not per script run |
| Combining-mark positioning | Implemented + validated | GPOS anchors; fonts without them keep the glyph's own position |
| Color glyphs (COLR/CBDT/SVG) | Partial | `color.rs`, `bitmap.rs`: COLR v0/v1 and CBDT; `sbix` and SVG are not read |
| CFF outlines | Implemented + validated | `cff.rs`: name-keyed and CID-keyed; hints ignored |
| CFF2 outlines | Implemented + validated | `cff.rs`, `variation.rs`: weight axis from `Font::with_weight` |
| Font collections (TTC/OTC) | Implemented | Faces can be selected with `Font::with_face_index`; discovery registers collection faces within its existing size and count budgets |
| Variable TrueType fonts | Implemented + validated | `gvar.rs`: `wght` and `wdth` axes from `Font` |
| Glyph cache | Implemented + validated | slab LRU, `(font, glyph, size, quality, subpixel, hinting)` key |
| CPU/GPU glyph rendering | Implemented + validated | GPU atlas + CPU rasterizer; strict GPU suite green |
| Text editing/caret (LTR) | Implemented + validated | `editing/geometry.rs` from `LayoutResult` glyph byte indices |
| Malformed-font robustness | Partial | bounds-checked `Reader` everywhere; dedicated malformed corpus pending (TYP-15) |

## 2. Ownership and data flow

```
Font bytes ──► FontManager (discovery, budgets)
             └─► ParsedFont (Arc<[u8]> + Arc<tables> + metrics
                  + kern cache + ligature OnceLock)
Text (&str, logical, authoritative in editing controller)
  └─► TextLayout::layout_resolved
        grapheme segmentation (unicode.rs)
        per-codepoint fallback resolution (FontLookup chain)
        glyph run assembly (PositionedGlyph per glyph)
        ligature collapse (GSUB liga, longest match)
        kern adjustment (GPOS pair / kern table, cached per font)
        line breaking + alignment
      └─► LayoutResult { lines: [TextLine { glyphs, width, ... }] }
            ├─► DisplayList (CPU rasterizer consumes glyph ids)
            ├─► Vulkan atlas upload (same glyph cache key)
            └─► editing/geometry (caret/hit-test from byte_index + x)
```

Findings:

- `ParsedFont` sharing is sound: one `Arc<[u8]>` per face,
  tables map shared, per-font caches (`kern_cache`,
  ligature `OnceLock`) avoid rescans (TYP-03 fix preserved).
- `PositionedGlyph` carries `character: char` (single scalar)
  plus `byte_index`. A ligature glyph therefore reports only
  its first scalar — adequate for LTR caret math today,
  insufficient for cluster-accurate shaping output (§6).
- Layout-cache `text_positions` are `Arc<[(usize, f32, f32)]>`
  shared between cache and result (no copy on restore) ✓.
- Fallback resolution is per codepoint with a resolution
  cache keyed by char; shaping-relevant neighbors (marks,
  joining letters) can land in different fonts — the main
  structural blocker for complex shaping (§4).
- No second pipeline exists; both backends consume the same
  `LayoutResult` glyphs. Any shaping evolution must keep
  that single output contract.

## 3. Unicode version and data provenance

Current data: **Unicode 15.0.0**, generated tables for
GraphemeBreakProperty + emoji-data merged into sorted
non-overlapping ranges (`unicode_tables.rs` header records
provenance, regeneration rule, and license). No bidi,
script, joining, or line-break property tables exist.

Required additional official data (same generation
discipline: pinned version, recorded source files, sorted
range tables, tests regenerated together):

- `DerivedBidiClass.txt`, `UnicodeData.txt` (bidi types,
  mirrored glyphs), `DerivedJoiningType.txt` +
  `ArabicShaping.txt` (joining types/groups),
  `Scripts.txt` + `ScriptExtensions.txt` (itemization),
  `LineBreak.txt` (UAX #14), `EastAsianWidth.txt` (display
  widths), `IndicSyllabicCategory.txt` +
  `IndicPositionalCategory.txt` + `IndicConjunctBreak.txt`
  (later, Indic increment).

Version policy: one pinned Unicode version across all tables
per release; upgrades are atomic (data + segmentation/
conformance tests together), never mixed silently. Current
target for the KTE program: stay on 15.0.0 until the bidi
increment lands, then evaluate a single jump.

## 4. Itemization + glyph-run evolution (prerequisite design)

New pipeline stages inserted between segmentation and glyph
assembly, reusing existing structures:

1. **Paragraph split** (bidi base direction per paragraph).
2. **Script/directional itemization**: maximal runs of
   constant script (Scripts.txt; Common resolved via
   ScriptExtensions/context, Inherited attached to the
   preceding run) *and* constant bidi level after UBA
   resolution. Runs never split grapheme clusters; a
   shaping cluster (base + marks) stays in one run.
3. **Font resolution per run** against the existing
   fallback chain (replacing per-codepoint resolution
   inside a run; per-codepoint fallback remains only as
   intra-run rescue for missing glyphs, preserving today's
   `.notdef` policy).
4. **Shaping per run** (§5–§6), producing glyphs with
   cluster mapping.
5. **Line breaking on logical order**, then **visual
   reordering per line** (UBA L2) for display; logical
   storage/order is never mutated.

`PositionedGlyph` evolution (smallest coherent change):
replace the single-`char` projection with an explicit
cluster range `(byte_start, byte_end)` into the logical
text (ligatures and reordered clusters map many-to-one
cleanly), and add `x_offset/y_offset` (GPOS positioning is
not always representable as advance/x alone) plus the
resolved bidi `level` for caret affinity. `font_id`,
advances and subpixel position stay. Both backends already
consume `id + font_id + position`, so CPU/GPU rendering
needs no new shaping output path.

## 5. Bidi and RTL design (UBA)

Implement UAX #9 in stages over the logical string:
P1–P3 paragraph direction (first strong character or
explicit embedding), X1–X10 explicit levels/isolates
(incl. LRE/RLE/LRO/RLO/LRI/RLI/FSI/PDI handling),
W1–W7 weak types, N1–N2 neutrals, I1–I2 implicit levels,
L1 line resets, L2 visual reordering, L3/L4 mirroring.
Resolved levels annotate runs (§4); line breaking operates
on logical text with level-aware break opportunities
(no break inside isolates/level runs beyond UAX #14 rules);
visual order is computed per line at composition.
Caret affinity: at a level boundary the same logical
offset has two visual positions (upstream/downstream
affinity) — the editing geometry must carry affinity, and
hit-testing must invert visual→logical through the same
level runs. Reversing strings is explicitly rejected;
the editing controller keeps logical `String` storage.
Conformance: `BidiTest.txt` / `BidiCharacterTest.txt`
(§11).

## 6. OpenType shaping engine design

Current state, precisely: GSUB lookups of type 4
(ligature substitution) format 1 under feature `liga`;
GPOS PairPos (type 2, formats 1–2; extension type 9
unwrapped) under feature `kern`, plus legacy `kern` table
format 0. Everything else is absent.

Extension design (one lookup-application engine behind the
existing checked `Reader`, reusing coverage/classdef
parsing shared with kerning):

| Lookup | Current | Required work |
|---|---|---|
| GSUB 1 Single | absent | format 1/2 mapping |
| GSUB 2 Multiple | absent | 1→n expansion with cluster propagation + output caps |
| GSUB 4 Ligature | fmt 1 only | formats via selected features beyond `liga` (locl, rlig, calt ordering per script) |
| GSUB 5 Contextual | absent | rule application with backtrack/input/lookahead |
| GSUB 6 Chained | absent | as 5 + nested lookup application, cycle/depth caps |
| GPOS 1 SinglePos | absent | format 1/2 value application |
| GPOS 2 PairPos | implemented | keep; add contextual application in engine |
| GPOS 4 MarkBase | absent | mark attachment classes from GDEF |
| GPOS 5 MarkLig | absent | ligature component attachment |
| GPOS 6 MarkMark | absent | as 4/5 |
| GPOS 8 ChainCtx | absent | as GSUB 5/6 |
| GDEF | absent | glyph class defs (marks, ligatures, bases, components) required by 4–8 |

Feature/script/language selection: script system
(`DFLT`/real scripts) → language system → feature list per
run, driven by itemization (§4), with required features
(`locl`, `rlig`, `ccmp`, script-mandated sets) always on.
Lookup flags (ignoreMarks/base/ligatures, mark-attachment
type) must be honored exactly; the current kern code
already demonstrates the flag-checking pattern.

Arabic (own increment): joining-type-driven contextual
substitution (`init/medi/fina/isol` via `ccmp`/`locl`
lookups in practice), transparent marks (joining-transparent
skip rules), mandatory ligatures (`liga` on by default for
Arabic), mark positioning over shaped clusters, RTL runs
feeding §5 levels. Indic (own increment): syllable
analysis (orthographic syllables), pre-base reordering
(`rphf`), conjunct formation (`blwf`/`half`/`pstf`/`abvf`
family), split matras (`split`), reordering (`pref`
positioning) — GSUB support alone is explicitly not
sufficient for either script.

## 7. Paragraph layout and editing contracts

- **Logical indices authoritative**: editing controller
  already stores logical `String` + grapheme-aware movement
  (UAX #29); selection/caret stay logical byte offsets.
- **Caret affinity** (§5) is the one new concept editing
  geometry must learn: `cursor_x`/`hit_test` in
  `editing/geometry.rs` currently map byte offset ↔ x
  monotonically; with levels they must consult the line's
  level runs and affinity.
- **Hit testing** inverts visual order through the same
  runs; **selection rectangles** may be discontiguous in
  bidi text (visual rects per level run, unioned by the
  painter as multiple rects).
- **IME composing ranges** are logical byte ranges in the
  controller — compatible unchanged; preedit *display*
  follows the same shaping/levels path.
- **UTF-16 conversion** for platform APIs already exists
  (`editing/unicode.rs`); bidi must not change its contract.
- Alignment: `TextAlign` gains logical Start/End semantics
  under RTL once levels exist (Start = right in RTL
  paragraphs); currently LTR-only.

## 8. Font format expansion requirements

Parser today accepts only version `0x00010000` with
`glyf` outlines. Separate, individually testable additions:

- **Collections (TTC/OTC)**: index selection at parse
  (`FontParser::parse` takes a face index; collection
  header validation, per-face table bounds). Discovery
  must enumerate faces inside collections (several system
  CJK fonts ship as `.ttc`).
- **CFF/CFF2**: CharStrings interpreter behind the existing
  glyph-outline API (same `GlyphId → outline` boundary),
  charset/fdselect parsing, bounds-checked anywhere the
  interpreter reads. This also unlocks `OTTO` sfnt version.
- **Variable fonts**: `fvar` axes + `gvar` deltas +
  variation metrics (`HVAR`/`MVAR`); glyph-cache identity
  must include normalized axis coordinates
  (`GlyphKey` extension), and layout cache keys inherit
  the variation state through font generation.

## 9. Color glyph architecture

Formats in preference order: COLR v0 (+CPAL) layered
outlines first (rendered through existing path fills into
the glyph cache as layered coverage, cache key gains a
color-format discriminator), then CBDT/CBLC bitmap strikes
(cached as image glyphs through the existing image path),
SVG (`SVG` table) deferred — not required for initial
emoji. Monochrome outline remains the fallback when a face
offers both. Memory: color entries count against the same
glyph-cache byte budget; CPU and Vulkan consume the same
layered coverage (GPU uploads the composited bitmap).

## 10. Baseline measurements (this increment)

Fixture `measure_typography_baseline` (release, Ryzen
5 7520U, 480×800 CPU Frame, embedded Roboto):

| Workload | Cold total | Cold layout | Warm layout med | Glyph hits/misses |
|---|---|---|---|---|
| Latin ASCII ×50 lines | 4.25 ms | 99.5 µs | 9.1 µs | 6507 / 48 |
| Latin accents ×50 | 4.13 ms | 99.2 µs | 9.4 µs | 7818 / 46 |
| Combining marks ×50 | 2.76 ms | 68.2 µs | 9.0 µs | 4973 / 35 |
| Multiline paragraph | 4.87 ms | 339 µs | 2.4 µs | 17981 / 149 |
| CJK (system font absent in Frame) | 0.90 ms | 37.2 µs | 4.8 µs | 1733 / 5 — `.notdef` rendering, **unsupported** |
| Arabic (same) | 1.01 ms | 50.4 µs | 4.7 µs | 2308 / 6 — **unsupported, not a shaping result** |

Font discovery: 256 faces in 5.83 ms on this machine
(budget-capped). Warm layout medians are tiny because the
layout cache hits after first measure; cold layout is
dominated by first-time shaping/measurement, glyph raster
by cache misses on first frame only.

## 11. Security requirements (present + future)

Present: checked `Reader` on every table read (no unchecked
indexing in parser/shaping/kerning), `MAX_FONT_BYTES`
per-face budget, discovery caps (512 faces), CFF charstring
limits (stack, subroutine depth, operations, points), glyph-cache byte budget with eviction, layout-cache
entry cap. Required before enabling new shaping surface:
per-font lookup expansion caps (total substituted glyphs
per run, nested-lookup depth, ligature lengths), collection face-count and
total-size limits, variation-coordinate count limits, and
the malformed-font corpus (TYP-15) extended per new parser
(`GSUB`/`GPOS`/`CFF`/`COLR` fuzz fixtures kept in-tree as
synthetic byte fixtures, following the existing parser
probe pattern).

## 12. Conformance strategy

Dependency-free, in-tree only: official Unicode test files
(bidi, grapheme, line-break) parsed by test code at
runtime from committed fixtures with recorded version;
synthetic minimal fonts (builder pattern already in
`parser.rs` tests) for GSUB/GPOS lookup fixtures and
malformed inputs — no reliance on system-installed fonts
for correctness gates. Script shaping samples use fonts
with verifiable redistribution terms, pinned by hash.
Golden PPM frames cover representative script samples once
shaping exists; CPU/GPU consistency via the existing
strict-GPU suite; caret/selection via `editing` geometry
tests. Goldens are never auto-regenerated to hide diffs.

## 13. Proposed KTE sequence (dependencies reconciled)

1. **KTE.1 Unicode data foundation**: pinned-version
   bidi/script/joining/line-break tables + generation
   discipline (no behavior change).
2. **KTE.2 Itemization + glyph-run evolution**: script/
   directional runs, cluster ranges, offsets (§4).
3. **KTE.3 GSUB/GPOS engine**: single/multiple/contextual/
   chained + mark/cursive positioning (§6), fixture fonts.
4. **KTE.4 Bidi algorithm + visual ordering** (§5) with
   `BidiTest` conformance.
5. **KTE.5 Arabic shaping + marks** (needs 2–4).
6. **KTE.6 Indic shaping** (needs 2–3; syllable analysis).
7. **KTE.7 UAX #14 line breaking + international editing**
   (affinity, hit-test inversion, alignment semantics).
8. **KTE.8 Font collections + CFF/CFF2 + variable fonts**
   (§8), independent of shaping order after parser work.
9. **KTE.9 Color glyphs** (§9) (COLR first).
10. **KTE.10 Performance/cache integration + conformance
    acceptance**: budgets, benchmarks per workload §10,
    full official test pass.

Reordering vs the provisional list: itemization/data move
before bidi (bidi levels need runs), GSUB/GPOS engine
before Arabic/Indic (both consume it), collections/CFF
floats independent of script work.

## 14. Capability acceptance criteria (measurable)

| Capability | Acceptance |
|---|---|
| Parsing | Malformed corpus: zero panics, all errors typed; format gates explicit |
| Grapheme/UAX#29 | Official `GraphemeBreakTest` 100 % at pinned version |
| Line breaking | Official `LineBreakTest` pass rate reported; target 100 % for classes in scope |
| Bidi | `BidiTest`/`BidiCharacterTest` 100 % at pinned version; visual-order golden frames |
| Shaping (per script) | Fixture-font golden frames pixel-stable; cluster mapping unit-tested (marks never split) |
| Rendering | CPU golden + GPU strict consistency for script samples |
| Editing | Caret/selection/hit-test tests across levels and affinities; grapheme deletion in RTL contexts |
| Performance | §10 workloads re-measured per increment; warm layout budgets held; glyph-cache hit rates reported |
| Security | Fuzz/malformed corpus green; expansion caps proven by fixture |
| IME/native | Preedit display through same shaping path (platform work stays M10) |

## 15. Preservation

KPA-II.1 fingerprints, KPA-II.2 layout retention decision,
R06.2 fast path, glyph-cache budgets, inspectors/profiler,
golden/checksum gates and strict-GPU mode are unchanged by
this design increment. No production typography code was
modified.

## KTE.1 readiness (data foundation, next increment)

Scope prepared for a separately authorized KTE.1 (no
implementation in II.9H):

- **Pinned Unicode version**: remain on **15.0.0** for the
  data foundation (existing grapheme tables already at
  15.0.0; upgrading every table atomically is a separate
  decision, not bundled here).
- **New official data files** (same generation discipline
  as `unicode_tables.rs`: pinned source files, sorted
  non-overlapping ranges, license header, tests regenerated
  together): `DerivedBidiClass.txt`,
  `UnicodeData.txt` (mirrored property for paired
  brackets), `BidiPairedBracket.txt` + `BidiPairedBracketType.txt`,
  `Scripts.txt`, `ScriptExtensions.txt`,
  `DerivedJoiningType.txt` + `ArabicShaping.txt` (joining
  groups, consumed by KTE.5 later), `DerivedLineBreak.txt`
  (consumed by KTE.7; generating now keeps one data
  generation step), `EastAsianWidth.txt`.
- **Generation**: a new deterministic script under
  `scripts/` (Python stdlib only, like the bench gate)
  emitting the table modules with provenance headers;
  re-running it on the pinned inputs must produce
  byte-identical output (verified in CI by regeneration
  diff in the KTE.1 increment itself — not done here).
- **Runtime shape**: compact sorted-range tables +
  binary search, mirroring `unicode_tables.rs` patterns;
  zero behavior change to existing layout in KTE.1
  (lookup APIs + conformance fixtures only).
- **Conformance fixtures**: official `BidiTest.txt`
  (subset vectors parsed by test code), script-property
  spot checks from `Scripts.txt` samples, joining-type
  boundary samples. No bidi algorithm or shaping code in
  KTE.1.
- **Acceptance**: deterministic regeneration, pinned
  version consistency across all tables, lookup unit
  tests green, existing typography suites unchanged.

## KTE.1 implemented — Unicode data foundation (15.0.0)

Scope delivered: property *data and lookup only*. No bidi
algorithm, itemization, joining/shaping, or UAX #14 line
breaking was implemented; existing rendering/editing
behavior is unchanged (grapheme segmentation, simple
space/hyphen wrapping, GSUB liga + kern).

- **Version**: Unicode **15.0.0** everywhere (existing
  grapheme tables verified at 15.0.0; no mixed versions).
- **Vendored sources** (`scripts/ucd/15.0.0/`, SHA-256 in
  `SHA256SUMS`, license in `UNICODE-LICENSE.txt`):
  `DerivedBidiClass.txt` and `DerivedJoiningType.txt` come
  from `ucd/extracted/` in the official 15.0.0 tree; the
  rest from `ucd/` root. Generated-table header records
  every source checksum.
- **Generator** (`scripts/gen_unicode_props.py`, removed on
  2026-12-24; in the git history): verified checksums, validates
  ranges/values/duplicates, cross-checks Bidi_Class against
  `UnicodeData.txt` field 5 for assigned records, joining
  types against `ArabicShaping.txt`, bracket-pair symmetry,
  and mirroring-set membership. Re-running produces
  byte-identical output (verified).
- **Precedence/defaults**: full-partition tables fold
  `@missing` directives in file order (later wins), then
  explicit records (DerivedBidiClass has 24 `@missing`
  lines; unassigned code points in RTL blocks default to
  R/AL, currency to ET — not a universal default).
  Script_Extensions falls back to Script. Joining_Type
  defaults U, Joining_Group `No_Joining_Group`,
  Line_Break XX, East_Asian_Width N, script Unknown.
- **Representation**: sorted non-overlapping inclusive
  ranges + binary search over static tables; zero startup
  allocation. Sizes: Bidi_Class 1,199 ranges, Script 1,657,
  Script_Extensions 154 records + 707-entry pool,
  Joining_Type 506, Joining_Group 211, paired brackets
  128, mirrored 114 ranges / 553 code points, mirroring
  glyph 428, Line_Break 3,490, East_Asian_Width 597.
  Logical rodata ≈ 101 KB ranges/pool + ≈ 7 KB names;
  generated source 230,021 bytes. Widget Gallery binary
  (release, vulkan): 6,061,368 → 6,181,808 B (+120,440 B
  incl. demo code). Lookup latency (release): sequential
  sweep 4 properties × 1,114,112 code points ≈ 13–15 ns
  per lookup; mixed-script sample ≈ 27 ns/lookup.
- **API**: crate-internal only (`pub(crate)` in
  `typography::unicode_props`): `bidi_class`, `script`,
  `script_extensions`, `joining_type`, `joining_group`,
  `bidi_paired_bracket`, `bidi_mirrored`,
  `bidi_mirroring_glyph`, `line_break_class`,
  `east_asian_width`. No public API change before M11.
- **Gallery**: Typography Lab gained a Unicode Properties
  demonstration (Prev/Next sample over Latin, Greek,
  Cyrillic, Hebrew, Arabic, Devanagari, Han, combining,
  emoji, mirrored bracket) driven by the real lookups,
  with an explicit "property lookup only" disclaimer.
- **Security**: generator rejects malformed ranges,
  reversed/out-of-range code points, unknown property
  values, overlapping/conflicting records and checksum
  mismatches (tamper-verified). Lookups are total over u32
  (surrogates/out-of-range fall back to defaults) and use
  no unsafe code.
- **Limitations**: properties ≠ algorithms. BidiTest /
  BidiCharacterTest are *not* claimed (no UAX #9 yet);
  property correctness is pinned by spot checks derived
  from the official files plus structural invariants
  (full 0..=10FFFF coverage) and generator cross-checks.

## KTE.2 readiness (design proposal, not implemented)

Prerequisite KMF.5 is complete: every glyph advance now
scales with its owning font, so runs can be formed
without inheriting metric errors.

Proposed KTE.2 scope (script itemization + font runs):

- **Itemization input**: grapheme clusters (existing)
  classified with KTE.1 data: `Script` first, then
  `Script_Extensions` resolution for Common/Inherited
  (contextual: inherit surrounding script, Common stays
  neutral), producing monotonic script runs in logical
  order. Script is *not* direction: Hebrew/Arabic
  scripts are RTL-leaning, but direction/levels are
  UAX #9 output (later increment), never derived from
  script alone.
- **Run identity**: (font resolution per run via the
  existing FontManager fallback chain, language tag when
  the platform provides one — currently best-effort
  empty, cluster byte-range span, script). Runs are
  formed *before* shaping; glyph items keep today's
  `GlyphItem`/cluster mapping.
- **Shaping input per run**: same-font GSUB/GPOS only
  (existing contract), per-font scale (KMF.5), logical
  order preserved; glyph offsets remain zero until
  GPOS positioning is wired per run.
- **Editing/caret**: caret positions derive from run
  glyph x/advances (logical order mapping stays
  byte-based; visual reordering arrives with bidi).
- **Fallback policy**: unresolved/Common runs use the
  primary font chain exactly as today; no new shaping
  features (no joining, no Indic reordering, no bidi
  levels) in KTE.2 — those are KTE.4/KTE.5/KTE.6.

Acceptance sketch: itemization unit tests over mixed
samples (Latin+Common digits, Inherited combining
marks, Hebrew/Arabic/Devanagari spans), run-boundary
stability under cache reuse, existing layout suites
unchanged for single-script text.

## KTE.2 implemented — script itemization & glyph runs

Delivered (logical order only; no direction, bidi,
joining, or new shaping):

- **`typography/itemize.rs`**: `itemize_scripts_with_bounds`
  splits text into resolved-script runs aligned to
  grapheme clusters (never splits a cluster). Policy:
  cluster script = first scalar's Script; Inherited/
  Unknown adopt nearest strong neighbour (Script_Extensions
  disambiguates differing neighbours); Common adopts on
  neighbour agreement, single SCX match, or text edge,
  both-in-SCX ties go to the preceding script, otherwise
  Common is preserved unresolved. ASCII fast path (single
  Latin/Common run) and OnceLock-cached special ids keep
  Latin workloads at parity. Script is never read as
  direction.
- **`GlyphRun`** (crate-internal, 48 B): per-line maximal
  spans of equal (font, resolved script) with source byte
  range (ligature spans cover all consumed chars via
  item `byte_end`), glyph range, font id, script, and
  owner scale. Lives on `TextLine.runs`; `PositionedGlyph`
  (48 B) and `LayoutResult` shapes unchanged. Font
  selection unchanged (script never selects fonts);
  ligature sweep additionally breaks at script
  boundaries; scale computed once per font per layout
  (KMF.5 values bit-identical: A 13.047, Omega fallback
  27.240, fi fallback 22.700, line height 23.438).
- **Performance** (release, 2000 iters, identical outputs):
  ASCII short 8.43→8.38ms, ASCII long 34.2→35.3ms,
  ligature-heavy 22.2→23.1ms, mixed-font 12.0→14.1ms,
  cached-warm 228→228µs (base = pre-KTE.2 tree,
  candidate = KTE.2; single samples, mixed-script cold
  layout pays itemization). Gallery binary (vulkan):
  6,184,808 (KTE.1 era) → 6,423,496 B.
- **Gallery**: Typography Lab gained "Script & glyph
  runs" rows from the real layout (5 runs / 9 glyphs on
  the fixture), alongside KTE.1 properties and KMF.5
  metrics demos.

## KTE.3 readiness (next increment, not implemented)

Requirements before advanced OpenType processing:

- **ScriptList/LangSys**: parse `script` table; select
  default LangSys + requested language (language source
  still best-effort in KTE.2 runs).
- **FeatureList/LookupList/GDEF**: indexed access with
  the existing bounded Reader discipline; malformed
  offsets must fail soft per font (never panic).
- **GSUB execution**: beyond current `liga` single-
  substitution matching — lookup flags (ignore marks/
  ligatures), contextual/chaining rules, feature
  scheduling per script run (scriptsNow from KTE.2 runs,
  not from glyphs).
- **GPOS execution**: pair positioning generalization
  from today's kern path, mark attachment later;
  cluster propagation must preserve byte ranges
  (ligature byte_end contract from KTE.2).
- **Bounded execution**: per-font lookup/coverage caps
  and time-bounded sweeps consistent with parser
  hardening (MAX_* budgets); no unbounded recursion.
- **Feature scheduling**: `locl`, `rlig`, `ccmp` etc.
  only where script runs justify them; Latin `liga`
  behavior must not regress (golden/checksum gates).

## KTE.3A implemented — OpenType Layout foundation

Specification authority: Microsoft OpenType Specification
1.9.1 (Common Table Formats, GSUB, GPOS, GDEF chapters).
No complete-conformance claim is made.

- **New module `typography/opentype.rs`** (borrowed access
  over the existing checked `Reader`; no lookup-table
  copies): `LayoutTable` (GSUB/GPOS v1.x headers),
  ScriptList/Script/LangSys selection (exact tag → DFLT;
  language exact → default; LangSys layout incl.
  lookupOrderOffset), FeatureList parsing and both
  selection modes (script-aware and legacy union),
  LookupList/Lookup headers with validated subtable
  counts and mark-filtering-set presence, extension
  subtable resolution, binary-search Coverage index,
  ClassDef formats 1/2, GDEF 1.0/1.2/1.3 (glyph class,
  mark attach class, mark glyph sets), `LookupFlags`
  (incl. mark attachment type; RIGHT_TO_LEFT is *not*
  bidi), and `script_tag_for` (sc-code derivation with
  documented overrides: Han→hani, Yiii→yi, Nkoo→nko,
  Zyyy→DFLT, Zinh/Zzzz→none).
- **KTE.1 generator** now also emits `SCRIPT_CODES`
  (PropertyValueAliases `sc` aligned with names);
  regeneration byte-identical otherwise.
- **Migration**: `shaping.rs` (liga) and `kerning.rs`
  (GPOS kern) now parse through `LayoutTable`;
  `coverage_glyphs` moved into `opentype` (wrapper kept).
  Selection remains the legacy all-features union until
  KTE.3B threads run script context — behavior verified
  unchanged (full typography suites green; allocation
  count/bytes for mixed layout identical before/after:
  3500 allocs / 827600 B per 100 layouts).
- **Pre-shaping vs final runs**: transient shaping
  ranges are the existing `GlyphItem` paragraph sweeps
  (same storage, font+script segmented); final
  `GlyphRun`s are derived at line finish. KTE.3B will
  execute lookups over transient ranges referencing the
  same items — no second glyph stream.
- **Budgets** (§15 contracts, parser-bounded now):
  counts are u16 + table-length checked before any
  allocation; coverage expansion capped (65536);
  `ExecutionBudget` (4M ops, depth 8, 1M output glyphs)
  + `LookupGuard` (cycle/depth/ops) established and
  unit-tested for KTE.3B/3C consumption.
- **Performance** (release, 3 samples, median;
  candidate vs pre-KTE.3A tree): ASCII short
  7.81=7.81ms, ASCII long 35.93=35.93ms, ligature-heavy
  22.08 vs 21.87ms, mixed-fonts 13.48 vs 13.18ms,
  font-parse 1.93 vs 1.99ms (2000/200/2000/2000/500
  iterations). Outputs bit-identical (accumulators equal).
  This supersedes single-sample KTE.2 numbers: the
  mixed-font delta is within sample spread.
- **Gallery**: OpenType Diagnostics section (Roboto
  GSUB scripts latn/DFLT/cyrl/grek, LangSys sizes,
  feature/lookup counts, GDEF class of 'A', executed vs
  parsed-only lookup types).

## KTE.3B plan (GSUB execution, next increment)

Stage by lookup type with cluster propagation defined
*before* contextual types: Type 1 (Single) and Type 3
(Alternate) first (1:1 glyph replacement, cluster spans
unchanged), Type 2 (Multiple) next (one-to-many:
cluster byte_end shared by produced glyphs), Type 4
(Ligature) generalized from today's subset with
script-aware selection via `select_script`,
Type 7 (Extension) as a transparent wrapper, then
Type 5 (Contextual) and Type 6 (Chained) only with
`LookupGuard` budgets enforced, Type 8 (Reverse chained)
last. Prerequisites: Arabic shaping needs contextual +
ligature + mark positioning (GPOS KTE.3C) and joining
(KTE.5); Indic needs reordering (KTE.6) beyond lookups.
GPOS execution (KTE.3C) staging: Type 2 pair (exists),
Type 1 single, Type 8 chained pair, Type 7 contextual,
then mark attachment using GDEF classes from KTE.3A.

## KTE.3B implemented — generalized GSUB execution

- **`typography/gsub.rs`**: validated owned plans for GSUB
  types 1 (Single fmt1 delta wrapping / fmt2 map),
  2 (Multiple, shared cluster span), 3 (Alternate,
  deterministic index 0), 4 (Ligature with flag-filtered
  component matching; skipped marks preserved in stream;
  `components` count recorded on the item for future
  mark-to-ligature), 5 (Contextual fmt 1/2/3), 6 (Chained
  fmt 1/2/3 with backtrack/lookahead), 7 (Extension
  dispatching through the same handlers, incl. contextual
  inners), 8 (Reverse Chained fmt1, reverse scan).
  Plans are validated before any mutation; malformed or
  unsupported lookups are dropped whole (stream intact).
- **Execution**: in-place over the authoritative
  `GlyphItem` paragraph stream (no copies per lookup);
  LookupList order across selected features; nested
  contextual applications remap positions by delta;
  advances recomputed with owner-font scale (KMF.5
  fixtures bit-identical). One paragraph-scoped
  `ExecState` (KTE.3A guard/budget never reset per
  lookup; output-growth checked pre-mutation).
- **Feature policy**: script-aware selection (exact →
  DFLT, LangSys default + required feature) over the
  default-on set {abvm, blwm, calt, ccmp, clig, dist,
  liga, locl, rclt, rlig}; legacy union only when a font has no
  ScriptList. Stylistic features (salt/aalt/…) never run
  implicitly. Intentional output change vs pre-KTE.3B:
  longest ligatures now form correctly (Roboto `ffi` →
  single glyph 473, `ffl` → 474; legacy produced f+fi /
  f+fl). No golden/bench checksum changes resulted.
- **Flags/GDEF**: ignore base/ligatures/marks, mark
  attachment class filter, and mark filtering sets are
  honored during sequence matching (current glyph never
  filtered per spec); missing GDEF conservatively
  filters nothing.
- **Performance** (release, 5 samples, median; candidate
  vs pre-KTE.3B tree, identical outputs except the
  ligature correction above): ASCII short 7.81→10.39ms,
  ASCII long 35.93→42.45ms, ligature-heavy 22.08→27.72ms,
  combining 27.0→29.1ms, mixed-fonts 13.18→16.75ms,
  cached-warm 0.23→0.22ms (2000-layout batches).
  Generalized scanning costs ~1µs/layout on short text;
  allocation counts unchanged where measured in KTE.3A.
- **Gallery**: GSUB execution trace in OpenType
  Diagnostics (`fi` → [471], ops spent vs budget).

## KTE.3C readiness (GPOS execution, next increment)

Requirements carried from KTE.3B contracts:

- **GSUB survivors**: glyph IDs after substitution,
  cluster byte spans (shared ranges from Multiple),
  ligature `components` counts for mark-to-ligature
  attachment points, and per-glyph owner font/scale.
- **GPOS types staged**: Type 2 Pair (exists today as
  kern-only path — migrate onto shared `LayoutTable`
  selection), Type 1 Single adjustment, Type 8 Chained
  pair, Type 7 Contextual, Type 3 Cursive, Type 4
  Mark-to-Base, Type 5 Mark-to-Ligature (needs the
  component associations above), Type 6 Mark-to-Mark,
  Type 9 Extension dispatch.
- **Anchors/units**: anchor coordinates are font units
  converted with the owner scale (KMF.5 contract);
  x/y advances and offsets must not double-scale.
- **Filtering**: reuse KTE.3B flag semantics (GDEF
  classes, mark sets, attachment classes) for nested
  and chained matching; RIGHT_TO_LEFT remains cursive-
  only, never bidi.
- **Budgets**: same paragraph-scoped `ExecutionBudget`/
  `LookupGuard` shared across GSUB+GPOS stages.

## KTE.3B-H hardening (post-acceptance)

- **Multiple validation (normative)**: empty sequences are
  rejected at parse (spec prohibits deletion via Multiple);
  output glyph IDs validated `< numGlyphs` at parse for
  Multiple/Alternate/Ligature/Single-map, and delta/map
  results re-checked at execution against the run font's
  glyph count.
- **Exact contextual remapping**: `GlyphItem` carries a
  stable `uid` (layout-assigned, executor-fresh for
  inserted glyphs); nested records relocate targets by
  uid after every mutation, and records whose target was
  consumed are skipped (pinned: Multiple-then-Single and
  Ligature-then-Single fixtures).
- **Ligature associations**: per-component source byte
  spans are recorded in `ExecState.ligature_parts` keyed
  by uid (skipped marks excluded, preserved in stream);
  contract documented for KTE.3C mark-to-ligature.
- **Accounting**: `GsubProgram::retained_bytes()` rolls
  into `CacheStats.gsub_bytes` via `FontManager` and
  `DiagnosticsInfo.gsub_program_bytes` (Gallery row).
- **Budgets**: input-relative output cap
  `min(ceiling, max(4*input, 65536))` per paragraph;
  matching steps now spend operations (not only scans).
- **Performance**: breakdown probe (GSUB-disabled font):
  executor overhead ≈1.1µs/short-layout, ≈87ns/glyph
  long text. Attempted optimizations measured and
  rejected: disjoint-plan precheck and Single/Alternate
  memoization (no gain beyond noise); retained: per-
  paragraph program cache, binary-searched glyph-class
  cache. Repeated medians vs pre-3B tree are reported
  in the KTE.3B-H final report.

## KTE.3C implemented — generalized GPOS execution

- **`typography/gpos.rs`**: validated owned plans for
  GPOS types 1 (Single fmt1 shared / fmt2 per-glyph),
  2 (Pair fmt1 specific / fmt2 class-based, both records),
  3 (Cursive entry/exit anchors, RIGHT_TO_LEFT flag
  semantics — never bidi), 4 (Mark-to-Base), 5
  (Mark-to-Ligature using KTE.3B-H component associations),
  6 (Mark-to-Mark chains), 7 (Contextual fmt1/2/3 reusing
  GSUB matchers), 8 (Chained fmt1/2/3), 9 (Extension
  dispatch to the same handlers). ValueRecord device/
  variation offsets are parsed and skipped (adjustments
  not applied; variable fonts out of scope). Anchor
  formats 1/2/3 use their explicit x/y coordinates
  (contour-point index and device offsets documented as
  not applied).
- **Offsets model**: `GlyphItem` gains `x_offset`,
  `y_offset`, `y_advance` (px, owner scale applied exactly
  once by the executor). Composition folds them into
  `PositionedGlyph` origins; `PositionedGlyph` size is
  unchanged (48 B). Advances mutated by GPOS are the
  effective advances (KMF.5 raw-advance fixtures verified
  unchanged where no GPOS adjustment applies).
- **Kern migration**: layout `spacing()` no longer applies
  kerning; the GPOS executor applies kern-feature PairPos
  in LookupList order, with the legacy kern table only
  when the font has no kern lookups (never both).
  `config.kerning=false` skips kern plans and the legacy
  fallback. `Kerning::pixels` remains as a public utility.
- **Budgets/accounting**: same paragraph `ExecState`
  (GSUB+GPOS aggregate, input-relative output cap —
  GPOS never grows the stream); matching steps charge
  operations. `GposProgram::retained_bytes()` rolls into
  `CacheStats.gpos_bytes` and `DiagnosticsInfo`.
- **Performance** (interleaved 5 samples vs pre-3C tree,
  release medians): ASCII short −0.6%, ASCII long −1.2%,
  kerning-heavy +0.5%, ligature-heavy −3.4%, combining
  +1.4%, mixed-fonts +7.8%, cached-warm −4.9%; width
  accumulators bit-identical on every workload.

## KTE.3D readiness (integrated OpenType acceptance)

Remaining before claiming integrated GSUB+GPOS shaping:
differential validation against an independent reference
(hb-shape unavailable in the current environment —
install or CI job needed), shaping-plan memory ceilings
(accounting exists; hard caps not yet enforced),
contextual mutation exactness beyond tested fixtures
(nested ligature collapse remapping), device/variation
anchor adjustments, feature scheduling beyond the
current default-on sets, and directional (bidi/RTL)
architecture. GPOS execution itself is complete for
types 1–9 within the documented limitations.

## KTE.3D integrated acceptance

### GSUB support matrix (types: parsed = executed = tested)

| Type | Formats parsed | Executed | Permanent tests |
|---|---|---|---|
| 1 Single | 1 delta, 2 map | yes | delta/map/distinct, overflow-skip |
| 2 Multiple | 1 | yes (seq>0 enforced) | expansion, budget abort, empty-seq rejection |
| 3 Alternate | 1 | yes (index 0 policy) | first-alternate |
| 4 Ligature | 1 | yes (flag-filtered, skipped marks kept) | Roboto ffi/ffl, synthetic + nested parts |
| 5 Contextual | 1/2/3 | yes (nested records) | fmt3 nested, self-cycle guard |
| 6 Chained | 1/2/3 | yes | backtrack/lookahead fixtures |
| 7 Extension | 1 | via inner handlers | single + contextual dispatch |
| 8 Reverse | 1 | yes (reverse scan) | context fixture |

### GPOS support matrix

| Type | Formats parsed | Executed | Permanent tests |
|---|---|---|---|
| 1 Single | 1 shared, 2 per-glyph | yes | placement+advance, device-skip |
| 2 Pair | 1 specific, 2 class | yes (both records) | fmt1/fmt2 fixtures |
| 3 Cursive | 1 | yes (LTR/RTL flag) | both directions |
| 4 Mark-to-Base | 1 | yes | anchor alignment fixture |
| 5 Mark-to-Ligature | 1 | yes (recorded parts) | component selection fixture |
| 6 Mark-to-Mark | 1 | yes | chain fixture |
| 7 Contextual | 1/2/3 (shared matchers) | yes | nested single fixture |
| 8 Chained | 1/2/3 | yes | backtrack/lookahead fixture |
| 9 Extension | 1 | via inner handlers | pair + contextual dispatch |

ValueRecord device/variation offsets are parsed and
skipped (adjustments not applied); Anchor fmt2 contour
index and fmt3 device offset likewise not applied —
parsing support is not execution support for those.

### Differential validation (HarfBuzz)

Historical record; the harness was removed on 2026-12-24 and
is in the git history. It was: `tests/differential.rs` (ignored dump) +
`scripts/differential_hb.py` (finds hb-shape via PATH,
$HB_SHAPE, or flatpak runtime; libharfbuzz 15.2.0 in this
environment). Corpus: ligatures/kern/combining/Greek/
Cyrillic/ASCII on Roboto (SHA-256 in the GSUB program
accounting tests' font). Results: ids, clusters and
advances **identical** on 6 of 7 texts; the sole
difference is `o + U+0308`: HarfBuzz's Unicode
normalization composes it to ö (gid 715) while Roboto's
cmap lacks U+0308 and we have no composition stage, so
ours yields `o` + .notdef. Closing that gap requires a
Unicode decomposition/composition data foundation
(KTE.1 extension) — recorded as the known normalization
difference, not hidden.

### Failure semantics (both engines)

- No match: glyphs unchanged.
- Unsupported format/type or malformed subtable: the
  whole lookup is dropped at program build (validated
  before mutation); stream untouched by that lookup.
- Invalid glyph IDs in output positions: rejected at
  parse (`< numGlyphs`); delta results out of range are
  skipped at execution.
- Cycle/depth/budget: nested application skipped or
  scanning stops; stream remains structurally valid.
  No transactional rollback is claimed — completed
  valid applications stand (each application is atomic).
- Oversized plans (>8 MiB retained): program discarded
  (empty), layout proceeds unshaped for that script.

### KTE.4 readiness (bidi architecture)

Directional processing must be inserted at the correct
stages: paragraph direction + explicit controls resolved
(UAX #9) → per-line level runs → visual reordering of
*line* glyph runs (never source-string reversal) →
mirroring substitution for paired brackets in RTL runs
(KTE.1 data ready) → caret affinity across embedding
boundaries. Script itemization (KTE.2) provides the
logical runs; levels are computed from Bidi_Class
(KTE.1), never from Script. Directional shaping ranges
must respect font/run boundaries established here.

## KTE.1B implemented — Unicode normalization foundation

Closes the KTE.3D differential gap (`o + U+0308` shaped to
`.notdef` because Roboto's cmap lacks the mark while
HarfBuzz composed it). Two distinct contracts:

**Canonical normalization (UAX #15, Unicode 15.0.0)** —
`typography/normalize.rs` over generated tables
(`unicode_norm_tables.rs`;
vendored `DerivedNormalizationProps.txt`,
`CompositionExclusions.txt`, `NormalizationTest.txt` added
with SHA-256 provenance): 388 CCC ranges, 2061 canonical
decompositions (3087 targets; compatibility mappings never
emitted), 941 composition pairs (Full_Composition_
Exclusion filtered at generation; cross-checked against
the derived exclusion set), NFC/NFD Quick_Check=N ranges.
Recursive decomposition (measured DAG depth 3, runtime
bound 8), stable canonical ordering (stable sort per
combining run, no quadratic path), composition with
blocking rules and correct starter tracking, algorithmic
Hangul (no syllable tables). Full conformance:
NormalizationTest.txt 19 074 records × 6 NFC/NFD
assertions, 0 failures (NFKC/NFKD out of scope, not
claimed). Internal `pub(crate)` only; no new public API.

**Font-aware shaping policy** — normalization is a
transient, per-grapheme-cluster shaping decision in
`layout.rs`, never a rewrite of user text. Original
scalars win whenever the font chain covers them (existing
behavior, golden and bench checksums unchanged); only
when they do not does the cluster fall back to NFC, then
NFD, each requiring full coverage (real glyph gid != 0
somewhere in the ordered `FontLookup` chain). Annotated
scalars carry original UTF-8 byte ranges through
decomposition (inherited), ordering (travel with scalar)
and composition (union span), so `GlyphItem` byte ranges,
ligature spans, caret and editing contracts are preserved
on the original text. Small clusters (<=16 scalars) are
evaluated on stack buffers with zero allocation unless a
non-original representation wins; the heap path is bounded
by `expansion_cap` (8x input + 16; generated max expansion
is 4) with deterministic fallback to the original form.
ASCII and never-decomposing text skip the gate entirely.

Differential vs HarfBuzz (15-text corpus, Roboto):
11 MATCH including the full original 7-text KTE.3D corpus
(now 7/7) and the o+diaeresis regression (gid 715).
Three classified differences, none a normalization defect:
Greek alpha+acute and a+acute+dotbelow (HarfBuzz always
decomposes then recomposes; we preserve the covered
original order/form — canonically equivalent renderings),
and Hangul jamo (ids/advances identical .notdef; only
cluster merging differs — no Korean face in Roboto).

Performance (interleaved x5, baseline pre-KTE.1B vs
candidate): allocation counts and bytes identical on
ASCII, precomposed Latin, combining marks, mixed scripts,
Hangul and warm cache; decomposed Latin allocates fewer
(some clusters compose to single glyphs). Residual CPU
cost is coverage probing on normalization-gated clusters
(combining-heavy +21%, Hangul syllables whose forms are
all uncovered +44% wall in the probe) — no acceleration
is claimed; correctness takes precedence, and the warm
FontManager cache path is unaffected.

### KTE.4 readiness update (normalization boundaries)

Normalization (KTE.1B) runs at shaping time over original
logical order with per-scalar source ranges; it is not a
bidi stage. UAX #9 must still resolve paragraph direction
from Bidi_Class (never Script) over the *original* text,
then level runs feed directional shaping ranges whose
glyphs keep these source associations through mirroring
substitution and line-level visual reordering. Caret
affinity across embedding boundaries remains KTE.7 work.
Canonical reordering is normalization-internal only and
must not be conflated with visual reordering.

## KTE.4 implemented — Unicode Bidirectional Algorithm

UAX #9 rev. 46 (Unicode 15.0.0) in `typography/bidi.rs`,
crate-internal, over the KTE.1 Bidi_Class/bracket/mirror
authority (no duplicate tables). Rule matrix: P1-P3
(paragraph split at B, first-strong with isolate skipping
via linear BD9 stack matching); X1-X8 explicit levels
(status stack capped at max_depth 125, overflow isolate/
embedding counters, valid isolate count, FSI via P2/P3 on
its contents); X9 removal (embeddings/overrides/PDF/BN
reported as `Removed`); X10 isolating run sequences (BD13
level-run linking, sos/eos from explicit levels snapshotted
before implicit mutation); W1-W7 (forward-scan equivalents
of the backward searches — no quadratic rescanning); BD16
bracket pairing (63-slot stack, canonical-equivalent
comparison on both sides, pairs processed in opening order
per N0, EN/AN treated as R within N0 scope including the
preceding-strong search); N1/N2; I1/I2 (checked, max
reached level 126); L1 (X9-transparent scans) and L2.

Conformance (vendored 15.0.0 `BidiTest.txt` +
`BidiCharacterTest.txt`, SHA-256 in `SHA256SUMS`):
BidiCharacterTest 91 707 records (paragraph level +
levels + visual order), BidiTest 490 846 records /
770 241 configurations (every bitset direction), 0
failures in both corpora. Debug runtime ~8 s for both.

Layout integration (`LayoutConfig::paragraph_direction`,
additive, default `Auto` = P2/P3 so ordinary LTR text is
unchanged):
- Fast-path gate: when no odd level can arise (no R/AL/
  RLE/RLO/RLI/FSI and non-RTL paragraph), resolution is
  skipped entirely — allocations and output identical to
  pre-KTE.4 (measured).
- GSUB/GPOS shaping runs additionally split at resolved
  level changes (directional ranges); lookup traversal
  order inside a range is unchanged (no global reversal).
- Explicit formatting scalars (embeddings, overrides,
  PDF, isolate initiators, PDI) produce no glyph item.
- L4 mirroring at glyph selection: odd level +
  Bidi_Mirrored -> mirroring glyph from the glyph's own
  font when present, else the original glyph (documented
  fallback; no double mirroring from the bidi layer).
- L1/L2 in `finish_line` after wrapping: glyphs reorder
  visually, pen positions recompute with the same letter
  spacing, GPOS offsets stay attached; glyph runs derive
  over visual order with union byte ranges.
- Alignment is logical: `Start`/`End` follow paragraph
  direction (RTL `Start` packs right); widgets are never
  mirrored as a tree.

Normalization (KTE.1B) is preserved: levels resolve on
original scalars; normalized shaping scalars inherit the
level of their source byte range. Residual §19 items
resolved: differential recount is 12 MATCH + 3 DIFF over
the original 15 texts (the KTE.1B report's "11" miscounted
the precomposed-e MATCH); the normalization corpus now
asserts all 10 canonical relations per record over the
five columns (190 740 assertions, including NFC/NFD of
the NFKC/NFKD columns without implementing them); a
deterministic scalar-space sweep (11 486 scalars incl.
unassigned/noncharacter/private-use edges) verifies the
relations off-corpus. The two canonical-equivalence diffs
preserve total advance/geometry exactly (1158 and 1114
units on both sides).

Differential vs HarfBuzz: 17-text corpus now 12 MATCH /
5 classified DIFF. The two KTE.4 RTL cases differ by
output-order convention — hb-shape orders by whole-buffer
direction (whole-buffer reversal under `--direction rtl`,
logical order under `ltr`), not per-paragraph UBA visual
order; the official conformance corpora above are the
normative authority and pass fully. Roboto has no
Hebrew/Arabic coverage (all such glyphs are .notdef on
both sides); Gallery additionally demonstrates real
Hebrew glyphs via a system Noto Sans Hebrew fallback
when the host provides one.

Editing subset (explicit): stored text, grapheme
deletion, selection ranges and logical caret movement
are unchanged and authoritative. Static layout glyphs
are in visual order, so pointer selection over rendered
glyphs follows visual positions; logical arrow keys do
not yet swap direction in RTL paragraphs and caret
affinity (leading/trailing at embedding boundaries) is
KTE.7 work. No bidi editing claim beyond this subset.

Performance (interleaved x5 vs pre-KTE.4 baseline):
allocations/bytes identical on ASCII, Greek/Cyrillic and
warm cache after the allocation-free gate; RTL-bearing
workloads pay resolution allocations (mixed numeric
+58% time, allocs 25k->83.5k per 500 layouts) — the cost
of correct ordering on text that previously rendered in
wrong order; nested-isolate and long-control workloads
change output (formatting glyphs now invisible) and are
not comparable as equivalent outputs. Structure sizes
unchanged (`PositionedGlyph`/`GlyphRun` untouched);
per-layout directional context is O(scalars) transient.

### KTE.5 Arabic shaping

Arabic runs use Unicode 16.0 joining types and contextual OpenType
features (isol/init/medi/fina/rlig). The engine also executes GPOS
mark and cursive positioning. Reproducible tests use DejaVu Sans and
Noto Sans Arabic, including Persian letters, lam-alef, marks and ZWNJ.
The Linux gallery includes Arabic, Persian and Urdu samples for CPU
and Vulkan inspection.

### Indic editing and remaining work

GSUB and GPOS select dev2 consistently when available. Grapheme
segmentation includes Unicode 16.0 GB9c for Indic conjuncts, so
ordinary deletion preserves clusters such as क्ष.

`devanagari.rs` splits a run into syllables, finds the base letter,
reorders the signs, applies the basic features one by one to the
glyphs they are meant for, reorders again and applies the
presentation features. Reordered glyphs keep their source range, so
the caret and line breaks follow the text.

Glyphs and positions were compared with HarfBuzz 15 on 2026-12-24.
All of 10,000 Hindi, Marathi, Nepali and Sanskrit words matched in
each of four fonts (Noto Sans static and variable, Noto Serif
variable, MiSans). Of 10,000 random syllable sequences, at most 7
differed per font. Strings with misplaced signs differ in about 1.5 %
of cases, because marks keep their canonical order. Arabic, Urdu and
Thai words matched too; Persian digits are kept left to right by the
bidi algorithm, which that comparison does not run.

Short Latin, Greek, Cyrillic and CJK samples were also compared in
the 148 installed faces that cover some of them, and Thai, Hebrew,
Arabic and Urdu words in 20 Noto, MiSans and DejaVu faces, Nastaliq
included. The only difference left was in lines that mix Chinese with
Korean letters typed apart, where HarfBuzz was given one script for
the whole line.

Bengali, Tamil, Gujarati and the other Indic scripts have no syllable
shaping yet.

## Line breaking, editing and collections

The line-break engine implements Unicode 15 UAX #14 opportunities with
the numeric tailoring used by the official LineBreakTest corpus. Layout
intersects opportunities with grapheme boundaries and permits emergency
breaks for oversized segments. Dictionary segmentation and discretionary
hyphen display are not implemented.

The editing geometry derives visual grapheme extents from shaped source
spans and resolved bidi levels. Selection can cover multiple visual
ranges. Arrow movement uses paragraph-level visual order with a
deterministic downstream caret policy. Soft-wrap-aware keyboard movement
and persistent dual caret affinity remain open. Ligature caret positions
are interpolated across graphemes.

Font collections support explicit face selection and bounded system
discovery. Each discovered face is registered independently, and coverage
probing reads only its cmap.

## CFF outlines

`cff.rs` reads CFF version 1 tables, name-keyed or CID-keyed, and
interprets Type 2 charstrings into cubic contours. The rasterizer flattens
them with the same tolerance as quadratic outlines. Stem hints are
skipped. The arithmetic operators and the accented-character form of
`endchar` return an error; none of the fonts below use them in the
sampled glyphs.

On 2026-12-24 a sample of glyphs from 91 faces was rasterized at 40 px and
compared with FreeType 2.13.2 without hinting: 90 CFF faces (Linux and
Android 13 system fonts, including Noto Sans and Serif CJK) and Roboto as
the TrueType control. No glyph failed. Differences stayed at glyph edges,
except in one font whose contours overlap, where FreeType adds up the
coverage of both shapes.

## CFF2 and the weight axis

Common CFF2 fonts are variable, and their default design is often the
thinnest one: Noto Sans KR starts at weight 100. The parser therefore fixes
one design position per `Font`: `wght` follows `Font::weight`, normalized
through `fvar` and `avar`, and the other axes keep their default. Region
scalars are computed once at parse time, so interpreting a glyph only
multiplies them by the `blend` deltas. `HVAR` adjusts advances. Two weights
of one file are two registered fonts, so glyph cache keys need no axis
coordinates. `MVAR`, GPOS variations and optical size selection are not
implemented.

On 2026-12-24 samples of Noto Sans KR and Source Serif 4 were compared with
FreeType 2.13.2 at weights 100, 300, 400, 700 and 900 (clamped to each
font's range). Advances were identical. With FreeType's overlap mode on,
coverage differed by at most 48 of 255, at glyph edges.

## Variable TrueType outlines

`gvar.rs` adds the deltas of the design position to the points of a
glyph, and infers those of the points that a tuple leaves out. The
position follows `Font::weight` and `Font::width`. Advances come from
`HVAR`, or from the phantom points when a font has none. Outlines start
at the left side bearing of `hmtx`, as in FreeType and HarfBuzz.

On 2026-12-24 samples of more than 45 variable fonts (Roboto, Adwaita and
the Noto and MiSans faces of an Android 13 phone) were compared with
FreeType at weights 100, 700 and 900. Advances were identical, and
coverage differed only at glyph edges and overlapping contours.

## Color glyphs and emoji

`color.rs` paints the `COLR` graph into a premultiplied RGBA image, with
limits on depth, paints and size. `bitmap.rs` takes the nearest `CBDT`
strike, decodes it with `png.rs` and resamples it. A `Glyph` then holds
both its colors and its alpha as coverage. `layout.rs` picks the color
font per grapheme cluster and shapes the whole cluster with it.

The glyph atlas keeps color pages apart from coverage pages, within the
same budget. The text shader blends over the pixels from before the run,
so glyphs that share ink are merged into one image first.

On 2026-12-24 color glyphs were compared with Skia: the mean error was
below 1 of 255 for `COLR` fonts and about 2 for reduced `CBDT` bitmaps,
which use another filter. The 3,655 fully-qualified sequences of the Noto
Color Emoji font of Linux gave the same glyph and advance as HarfBuzz.
