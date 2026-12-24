# Typography Contract (Phase M06.5)

Status: **implemented subset** — the capabilities below are what
the engine actually does today. Anything not listed here is not
claimed.

## Status

The typography engine is on hold since 2026-12-24 (owner
decision). It is complete for the scope described here, and
work resumes only when users request a feature, such as a new
writing system, or report an error.

## Unicode segmentation

- Extended grapheme clusters follow UAX #29 against pinned
  **Unicode 15.0.0** property data (`GraphemeBreakProperty.txt`,
  `emoji-data.txt`), including Hangul syllable sequences,
  regional-indicator pairs and emoji ZWJ sequences (GB11).
  GB9c Indic conjuncts arrived in Unicode 15.1 and are a
  documented limitation at this pinned version.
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
- System-font discovery (`discover_system_fonts`, up to 512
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
  ~0.02 ms. Grapheme clusters prefer a single covering font
  when one exists (remaining characters still fall back
  per-character otherwise). On Android all 188 system faces
  are in the chain and U+2713 now resolves (verified on
  device).
- Kerning is never applied across a font switch.
- Among system fonts, one with fewer than 2,000 Han
  ideographs yields to a more complete font for ideographs
  both cover. Phones ship decorative subsets that would
  otherwise replace single characters inside a word. Fonts
  registered by the app keep their order.
- Font formats: TrueType (`glyf`), CFF and CFF2 (`OTTO`)
  outlines, standalone or in collections, with cmap formats
  4/12. System discovery reads `.ttf`, `.ttc`, `.otf` and
  `.otc` files, up to 512 faces. CFF stem hints are ignored.
- A variable CFF2 font is drawn at the weight set with
  `Font::with_weight`, clamped to its `wght` range; other axes
  keep their default. Discovered system fonts use Regular.
  Outlines and horizontal advances vary; kerning, mark
  positions and vertical metrics keep the default design.
- A variable TrueType font (`gvar`) follows `Font::with_weight`
  and `Font::with_width` (`wght` and `wdth`) in the same way.
  Damaged variation data leaves the default design.

## Color glyphs and emoji

- `COLR` versions 0 and 1 with `CPAL` (first palette), and
  `CBDT`/`CBLC` bitmaps with PNG images, up to 2,048 pixels
  per side. `sbix` and `SVG` fonts are not supported.
- A character that Unicode presents as emoji, or one followed
  by U+FE0F, uses a color font of the fallback chain. With
  U+FE0E, or when it is text by default (digits, ©, ❤), it uses
  a text font first.
- Skin tones, flags, keycaps and joined sequences are one
  glyph when the font has it.
- Color glyphs ignore the text color, but not opacity. Layers
  that ask for the text color are black. Variable paints use
  their default values.
- Gradients blend the stored sRGB values, not premultiplied,
  as Skia does; the specification asks for linear light.
- On Vulkan, a letter that overlaps an emoji, as with negative
  letter spacing, has slightly thinner edges than on the CPU
  renderer.

## Shaping

- GSUB lookup types 1–8 and GPOS types 1–9, with GDEF classes,
  mark filtering sets and nested contextual lookups. The
  legacy `kern` table is used when GPOS has no kerning.
- Arabic joining, Hebrew and Arabic mark order, and Thai and
  Lao AM, with marks attached to letters, ligatures and other
  marks.
- Contextual alternates (`calt`) are on, as OpenType asks.
- A letter and its accents typed apart, and Korean letters
  typed apart, use the composed glyph when the font has it.
- Marks and cursive joins are resolved after every other
  positioning rule and kerning, so they follow their letter.
- Letter spacing never separates a letter from its marks, and
  is not applied in Arabic, Syriac, Mongolian, Mandaic or
  Devanagari, whose letters touch.
- Devanagari syllables: base letter, reph, half, below-base
  and conjunct forms, short i, nukta, ZWJ and ZWNJ, with both
  `dev2` and `deva` fonts.
- Explicitly **not** implemented: syllable shaping for other
  Indic scripts (Bengali, Tamil, Gujarati, Telugu and others
  render with letters out of order), the dotted circle for
  signs without a letter, and justification.

## Line breaking

UAX #14 subset: breaks at spaces, after hyphens, soft hyphens
and solidus, only at grapheme boundaries, and never before
closing punctuation (which may overflow instead). A soft
hyphen is invisible unless the line breaks at it. No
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

## System text scale

- One factor, owned by `FontManager` and set through
  `Runtime::set_text_scale`, multiplies size and letter spacing in
  both layout and composition. Changing it bumps the font
  generation, so no cache keeps text at the previous scale.
- It multiplies any `MaterialTheme::with_font_scale` value.
- `TextStyle::scales_with_system(false)` opts out. Custom painters
  receive no automatic scaling.
- Fixed-height containers do not grow: size them with
  `BuildContext::text_scale` (for example `VirtualList` rows).
- Hosts: Android reports `Configuration.fontScale`; Linux reads
  `KAIRUX_TEXT_SCALE`. Windows and macOS do not report it yet.

## Limits

Glyph rasterization accepts sizes up to 4096px (bounded
allocation per glyph, cache-evicted by bytes). Oversized GPU
atlas glyphs surface as errors/fallbacks instead of blank
quads (REN-12). Duplicate sfnt table tags are rejected.
