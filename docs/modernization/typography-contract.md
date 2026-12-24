# Typography Contract (Phase M06.5)

Status: **implemented subset** — the capabilities below are what
the engine actually does today. Anything not listed here is not
claimed.

## Unicode segmentation

- Extended grapheme clusters follow UAX #29 against pinned
  **Unicode 15.0.0** property data (`GraphemeBreakProperty.txt`,
  `emoji-data.txt`), including Hangul syllable sequences,
  regional-indicator pairs and emoji ZWJ sequences (GB11). GB9c
  conjunct breaking uses the separately pinned Unicode 16.0.0
  `Indic_Conjunct_Break` data. The mixed data versions are an
  explicit upgrade debt.
- Conformance: the full official `GraphemeBreakTest-15.0.0`
  suite (602 cases, retained in `tests/fixtures/`) passes.
- One segmentation implementation (`typography::unicode`)
  feeds editing (cursor move/delete/extend), line breaking,
  and shaping, so offsets can never disagree between them.
  Editing keeps three distinct offset spaces by design:
  UTF-8 bytes (storage), Unicode scalars (code-point IME
  protocol paths only), and grapheme clusters (ordinary
  cursor/deletion/selection movement).

## Font resolution and fallback

- Styles resolve by (style, width, weight) closeness inside a
  family, with the built-in Roboto faces (5) plus registered
  and system-discovered faces.
- When the primary font cannot map a character, shaping walks
  the ordered fallback chain per character and stamps each
  positioned glyph with its supplying `font_id`; CPU and GPU
  rasterize per-glyph fonts through the same glyph cache
  (keyed by font, glyph, size, quality, subpixel, hinting).
  Characters mapped by no font render the primary `.notdef`
  (gid 0) — layout never fails for a missing glyph.
- System-font discovery (`discover_system_fonts`, up to 256
  faces in sorted path order) is wired at the real launch
  sites since M06.7: desktop `run_with_config` and the
  `--ppm` export, and the Android host `install()`. It is
  deliberately not called from `Runtime::new`, so unit tests
  stay filesystem-independent. Registration is path-only
  (KPA-09A): bytes load lazily on first use
  (`Font::from_path`). Since KPA-04B, fallback resolution is
  truly lazy per character: the primary font is tried first,
  candidates are rejected by a compact cmap coverage index
  (selective directory+cmap reads, cached per font) without
  parsing, faces parse only when a character needs them,
  and resolutions memoize per font generation. Measured:
  first ASCII layout ~0.12 ms (was ~14.7 ms of eager chain
  parsing), first missing-glyph layout ~2.8 ms one-time
  (coverage extractions until the covering face), repeats
  ~0.02 ms. Fallback first selects one face that covers every
  scalar in a grapheme cluster, preserving base/mark font
  consistency when such a face exists. If no face covers the
  whole cluster, missing scalars still use the established
  per-character fallback and `.notdef` behavior. Canonical
  normalization may select an equivalent representation only
  when one face covers that complete representation. On Android
  all 188 system faces
  are in the chain and U+2713 now resolves (verified on
  device); color emoji remains unsupported (glyf-only).
- Kerning is never applied across a font switch.
- Font formats: glyf-outline TrueType (`0x00010000`) with cmap
  formats 4/12; indexed TrueType Collection faces are supported.
  CFF/OTTO outlines and variable-font axes are unsupported and
  return typed parse errors (TYP-13 remains open).

## Shaping

- Character-to-glyph mapping and script-run itemization feed a
  checked OpenType GSUB/GPOS subset. GSUB supports selected single,
  multiple, alternate, ligature, contextual, chained and reverse
  lookup plans; GPOS supports selected single, pair, cursive and mark
  attachment plans. Unsupported lookup formats are skipped. Unicode
  bidi resolution and per-line visual reordering are implemented;
  Arabic joining is partial and uses script-selected contextual
  features.
- Indic support is **partial and limited to Devanagari**: `dev2`
  selection, ordered GSUB and GPOS feature stages, selected font
  features, and a specific U+093F pre-base placement rule. Tests cover `क्ष`, `कि`,
  `क्षि` and repeated `कि` syllables with preserved source offsets.
  General syllable analysis, reph, intermediate reordering, split matras,
  other pre-base signs and the other Indic scripts are not implemented.
  Do not claim full Indic shaping. Justification remains unsupported.

## Line breaking

UAX #14 subset: breaks at spaces, after hyphens, soft hyphens
and solidus, only at grapheme boundaries, and never before
closing punctuation (which may overflow instead). No
hyphenation dictionary, kinsoku compaction, or script-aware
break classes beyond the above (TYP-05 partial).

## Editing and IME

- Cursor movement, deletion and selection extension operate
  on grapheme clusters; code-point deletion
  (`deleteSurroundingTextInCodePoints`) deliberately stays
  scalar-accurate for the Android IME protocol, and UTF-16
  offset conversion remains scalar-safe (surrogate splits are
  explicit errors, never silent adjustments).
- TextField supports multiline editing (TYP-07, M07.3):
  the same controller and geometry with a multiline mode
  (wrap at the field width, min/max visual lines with an
  internal viewport, logical-line navigation); single-line
  remains the default with unchanged behavior.
- Android: committed text, selection sync and keyboard
  dismissal through system Back are verified on device.
  Cursor-anchor reporting (TYP-10) is blocked on public API:
  the framework cursor-anchor classes are absent from the
  SDK stub jars (same limitation class as predictive Back in
  ADR-P7). Linux XIM remains commit-only without spot
  tracking (TYP-12).

## Caching and ownership (KPA-04A)

- Shaped layouts are shared, not copied: the layout cache
  stores `Arc<LayoutResult>` entries keyed by
  (font, text hash, style, config) with exact-text
  verification on hit, so measure and backend rendering
  consume the same shaped result without re-shaping or
  deep-cloning it. Cache overflow evicts the oldest batch
  incrementally (no clear-all cliff).
- Backend glyph drawing reads cached rasterizations by
  reference (`glyph_ref_at`, `Cow` only when ownership is
  genuinely needed, e.g. a GPU atlas upload); the public
  `glyph_at` keeps owned semantics for API compatibility.
- GSUB `liga` sets parse once per font (shared with the
  parsed-font cache), and ligature application scans
  same-font runs without per-glyph allocations.

## Limits

Glyph rasterization accepts sizes up to 4096px (bounded
allocation per glyph, cache-evicted by bytes). Oversized GPU
atlas glyphs surface as errors/fallbacks instead of blank
quads (REN-12). Duplicate sfnt table tags are rejected.
