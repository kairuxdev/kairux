# Changelog

All notable changes to the framework are recorded here.
The format follows Keep a Changelog; versions are
pre-1.0 (`0.0.x`) and the distributed revision is pinned
in `release.toml`.

## [0.0.6] — not released yet

Changes since 0.0.5. The steps to update an app are in
[Migrating from 0.0.5](docs/modernization/api-migration.md#migrating-from-005).

### Breaking changes
- `Scaffold::app_bar` is now `Scaffold::appbar`, and the height of
  a bar is its total height. See "App bar" below.
- `Scaffold::new_ctx` is gone. Use
  `Scaffold::empty().child_ctx(ctx, body)`.
- `ColorScheme` has the new field `error`.
- `RgbImage` is `Clone` and no longer `Copy`. Cloning one copies no
  pixels.
- `BuildContext::request_spatial`, `spatial_preview`
  and `set_spatial_preview`, `Frame::execute_spatial_request`
  and the `SpatialRenderRequest`, `SpatialRenderOutcome` and
  `SpatialRenderStats` types are gone. Use `SpatialView`.
  `SpatialInstance`, `PreparedInstance` and `SceneGenerations`
  have a new field, and `SceneError` three new variants.
- `SemanticsDesc`, `SemanticsNode`, `TextStyle`, `ViewportInfo` and
  `DiagnosticsInfo` have new public fields, and `AccessibilityRole`
  and `SemanticsAction` new variants.

### 3D scenes
- `SpatialView` draws a 3D scene as a widget of the interface.
  It takes its size from the layout, is drawn at the density of
  the window with smooth edges, and clips, scrolls, fades and
  turns like any other widget. A camera change shows in the
  same frame, and a still scene is not drawn again. It needs
  the Vulkan renderer; the CPU one shows only the background.
- `SpatialPlacement` finds what a gesture touches in the view,
  and `SpatialScene::set_color` colors an instance.
- 3D scenes have light: ambient, and up to eight directional and
  point lights (`SpatialLight`). A scene that sets none gets a
  default light.
- `SpatialMaterial` makes an instance look like plastic, metal
  or a matte surface, give off light, or show its exact color
  (`unlit`). It follows the metal and roughness model of glTF.
- 3D objects have textures. `SpatialResources::insert_texture`
  keeps a `SpatialTexture`, and `SpatialMaterial` uses it as
  `color_map`, `metal_rough_map` or `normal_map`. Pictures repeat,
  mirror or stop at their edges (`TextureWrap`) and stay smooth
  from far away.
- Meshes bend with joints. `MeshData::joints` says which joints
  each vertex follows, `SpatialSkeleton` turns the places of the
  joints into a pose, and `SpatialScene::set_pose` gives it to an
  instance. The GPU bends the mesh, so only the pose is sent when
  something moves, and instances of one mesh may each have their
  own. `SpatialPlacement::pick` touches the bent mesh.
- Shadows of the sun. `SpatialLight::cast_shadows` lets objects stop
  one directional light of a scene. They have soft edges, follow
  poses, and come from objects out of the picture too. Unlit objects
  take no part.
- Fixed: `SpatialPlacement::pick` and `SpatialScene::pick` missed
  floors, walls and faces along the axes when the ray came at a low
  angle.
- The meshes of `core::mesh::fixtures` all have texture
  coordinates, from the top left corner of the picture. Those of
  the square and the triangle were upside down.
- The instances of a mesh are drawn by one command, and 3D
  scenes far from the origin are drawn without shaking.
- The GPU frees the meshes and textures of a dropped `SpatialResources`.

### Theme and widgets
- `Slider` can follow the theme with `themed()` or
  `themed_with(..)`, and `themed: true` in `ui!`. Without them it
  keeps its fixed colors, made for light backgrounds.
- The panels of `Dialog` and `Select` paint the `elevated` color
  of their theme. They had no background, so what was under them
  showed through.
- Error texts of `TextField`, `Select` and `SegmentedControl` use
  the new `error` color of the theme, light on dark themes. It
  was one dark red for all.
- `TextField` is at least 200 logical pixels wide unless the
  available space is narrower. `ComponentStyle::min_width`
  changes the minimum. Fields that relied on shrinking to
  their content are now wider.

### App bar
- `Scaffold::app_bar(widget)` is now `Scaffold::appbar(bar)`, which
  accepts an `AppBar` or any built view.
- Slots in `ui!`/`app!` take components as written in a children
  block, with only the wanted properties: `appbar: AppBar {
  background: Colors::RED, title: Text("hi") }`,
  `body: Center(Text("hi"))`.
- Inside a `Scaffold` the bar is 56 px tall in total, or exactly its
  optional `height`; the 14 px side margins (or `padding`) do not add
  to it. Before, `height` excluded 28 px of padding.
- The bar background covers the whole strip and defaults to the
  theme's, and a plain title follows the theme's text color.
- `AppBar::simple` and `AppBar::custom` constructors.

### Apps and `ui!`
- `Application::on_init` prepares an app before its first build,
  with `run_async`, `launch_async` or `App::run_async`.
- `AppConfig::initial_route` and the `initial_route` setting.
- `Colors` has named colors.
- `RgbImage::new_shared` makes an image from pixels owned by the
  app.
- `CustomPaint::fingerprint` lets frames with a custom painter be
  reused while its values do not change.
- `ui!` no longer causes `clippy::unnecessary_cast` warnings in
  apps when a size is already a `usize` or an `f32`.
- An `app.rs` that declares only `fn app() -> impl Application`
  builds for Android. It needed a type named `App` before.
- A finger that starts to scroll over a text field no longer
  focuses it, so the keyboard stays closed and the Back key goes
  back. A tap or a selection drag still focuses.

### Wayland on Linux
- Native Wayland windows, chosen automatically: Vulkan or
  shared-memory presentation, fractional scaling, keyboard layouts
  with accents and key repeat, wheel and touchpad scrolling, touch,
  cursors, clipboard and input-method composition. Drawing follows
  the compositor, so hidden windows stop drawing.
- `libwayland-client` and `libxkbcommon` load at run time; nothing new
  is needed to build. Without them, or where the desktop draws no
  title bar for the window (GNOME), the X11 host is used.
  `KAIRUX_LINUX_BACKEND=wayland|x11` forces one.
- `NativeSurface::wayland` for custom hosts.

### Text and fonts
- CFF (`OTTO`) fonts and collections: Korean now renders
  with the Noto CJK fonts that Android and Linux ship.
  System discovery also reads `.otf` and `.otc` files.
- CFF2 variable fonts, drawn at the weight set with
  `Font::with_weight`.
- Variable TrueType fonts follow `Font::with_weight` and
  `Font::with_width`. They were drawn at their default design.
- Color emoji on the CPU and Vulkan renderers, with skin
  tones, flags, keycaps and joined families, from `COLR` and
  `CBDT` fonts such as those of Android and Linux.
  `Glyph::color` returns the pixels of a color glyph.
- Devanagari (Hindi, Marathi, Nepali, Sanskrit) is shaped by
  syllable: conjuncts, reph, half forms, the short i and
  joiners now follow the font's rules.
- Marks attach where the font places them in every script,
  including stacked Arabic vowels and Thai tone marks. They
  were drawn unattached before.
- Contextual rules of fonts that call other lookups now
  apply; many were skipped.
- Marks stay on their letter when the font also moves the
  letter, as many Thai and Hebrew fonts do, and Nastaliq
  fonts for Urdu descend along the word as designed.
- Contextual alternates (`calt`) are applied, such as the
  arrows of fonts that draw `->` as one sign.
- Accents and Korean letters typed apart use the composed
  glyph of the font.
- Soft hyphens are invisible inside a line and show a hyphen
  where the line breaks. They were always drawn before.
- Letter spacing no longer separates marks from their letter,
  nor letters that touch in Arabic and Devanagari.
- Glyphs start at the side bearing that the font states.
- Text with fallback fonts inside a layer uses the right font
  on the CPU renderer.
- System fonts with only a few Han ideographs no longer
  replace single characters inside Chinese or Japanese text.
- Drawing a glyph for the first time is several times faster.

### System text scale
- `Runtime::set_text_scale` / `Frame::set_text_scale` scale all
  view text, including explicit sizes, consistently in measurement
  and painting (`0.5..=4.0`). Builders read it through
  `BuildContext::text_scale` and `ViewportInfo::text_scale`.
- `TextStyle::scales_with_system(false)` opts out; avatar initials
  do. The new public field requires `..Default::default()` in
  exhaustive `TextStyle`, `ViewportInfo` and `DiagnosticsInfo`
  literals.
- Android reports `Configuration.fontScale` at startup and on
  change (the manifest now declares `fontScale`). Linux reads
  `KAIRUX_TEXT_SCALE` once at startup.
- Fixed: Android dropped the dark appearance and reduced-motion
  preferences reported before the first surface existed, and did not
  repaint when a preference changed while the app was idle.
- Fixed: trailing spaces counted when choosing a word break but
  not in the measured width, so painting could wrap into more lines
  than were measured and overlap the next view. Some lines now hold
  one more word.

### Accessibility tree and Android bridge
- The node TalkBack is reading is outlined on Android, where the system
  cannot draw over the window. Other hosts can request it with
  `Runtime::set_accessibility_focus`.
- `SemanticsNode` gained `parent`, `visible_bounds`, `range`, `live`,
  `modal`, `focused`, `blocked`, `merged` and `scroll`;
  `SemanticsDesc` gained `range`, `live` and `modal`. Exhaustive
  `SemanticsDesc` literals need `..Default::default()`;
  `SemanticsNode` literals must list the new fields.
- New roles `RadioGroup`, `Radio`, `ProgressBar` and `ScrollArea`.
  Radio options and progress indicators, previously silent, are now
  described; both accept `semantics_label`.
- Pressable views without a label take their name from their text,
  and that text is flagged `merged` so it is not read twice.
- `SemanticsAction::ScrollTo` works, including nested containers;
  `ScrollForward`/`ScrollBackward` page a `ScrollArea`.
  `Runtime::set_accessibility_active` also collects content scrolled
  out of view.
- Virtual list rows keep their semantics identity while scrolling.
- Android: rewritten TalkBack bridge with real hierarchy, stable
  virtual ids, accessibility focus, explore-by-touch, change events,
  real slider ranges and working `ACTION_SET_PROGRESS`. Bounds now
  include the status-bar offset.
- Fixed: on Android the first frames were drawn under the status bar
  until the next resize.
- Gallery: system Back returns to the overview, and button rows wrap
  instead of being cut off at large text scales.

### Rendering
- Fixed: `outline` without a background was never drawn, so unchecked
  checkboxes and radio buttons had no visible box.
- Fixed: a change inside scrolled content repainted the wrong area,
  and pressing a button or removing a background could leave old
  pixels behind.
- Fixed: stretched buttons showed the border and shadow of a smaller
  box inside them, and their shadow was cut at the corners.
- Fixed: labels of disabled filled buttons, and the text of a
  `Select`, were unreadable over their fill.
- Fixed (GPU, since 0.0.3): when two separate areas changed in one
  frame, content between them was erased until the next full repaint.
- Fixed (CPU): scrolling at densities other than 1 could leave stale
  rows, because the repainted area mixed physical and logical pixels.
- The CPU path-mask cache evicts in constant time and never evicts
  masks used in the current frame.
- Text over other text no longer issues invalid Vulkan calls,
  which some drivers may draw wrong.
- The Vulkan renderer no longer erases part of a letter where
  the next one, or another text, overlaps it.
- The Vulkan renderer draws every image of a frame; only the
  first one appeared in the right place before.
- Fixed (GPU): a new image could show the pixels of one that was
  already gone.
- Fixed: X11 windows flashed while they were resized.
- Fixed: X11 mouse cursors had wrong shapes.
- `DiagnosticsInfo::image_upscale_warnings` counts the images drawn
  larger than their pixels allow (CPU).
- Fixed a panic, and possible wrong pixels, when the Vulkan pool of
  layer textures evicted one: the others changed their index. On
  Android the app went on drawing without its accessibility tree
  and Back key.
- Fixed: cached layers could fill the Vulkan pool of layer textures,
  and `Auto` then stayed on the CPU renderer until the app closed.
  The cache now uses half of that memory at most.
- On Android a panic writes its message to logcat.

## [0.0.5] — 2026-12-21

Pre-alpha functional cut: the declarative motor becomes
the primary app-authoring surface. Highlights since 0.0.4:

- Flutter-style application declaration (`app!`): one
  block declares `title`, `theme`, `locale`,
  `initial_binding`, routing (`initial_route` + `pages`
  + `unknown_route`, mutually exclusive with `home:`)
  and build locals (`let`), expanding to the `Home`
  adapter over `Application` — no second runtime.
- GetX-shaped routing layer: `GetPage` route table,
  `RouterHost`, `Get` handle (`to_named`/`back`),
  page-scoped bindings executed once per stack entry.
- Declarative widgets: `Scaffold`/`AppBar` reusable in
  `ui!` (`title:` shorthand or custom `app_bar:`),
  `Button::cursor` setter, `AppBar` in the prelude.
- Mathematical foundations (IMP-1): `Transform2D`
  decomposition (`T·R·SkewX·S`) with rigid,
  shortest-arc interpolation (replacing component-wise
  lerp in the animation engine), TRS decomposition and
  slerp lerp for `Affine3D`/`Mat4`, `Path::arc_to` /
  `arc_to_point`, and missing vector/matrix lerp.
- Live-layout reload understands the declarative
  `Scaffold { … }` form in addition to the builder form.
- Unicode typography advances since 0.0.4 (Arabic
  shaping, Indic graphemes, UAX #14 line breaking, bidi
  editing, TrueType collections) and deferred Vulkan
  GPU resources with lifecycle reporting.
- Gallery resource probe and blur performance probe as
  ignored release tests for regression measurement.

## [0.0.4] — 2026-12-17

Coordinated distribution superseding 0.0.3 (identical
version number/tree already tagged; 0.0.4 is the first
version carrying the KCP.01 native-surface program).
Highlights since 0.0.3:

- Native surface contract (KCP.01A): `SurfaceMetrics`
  authority, host-first Runtime construction on Linux
  and Android (first build at actual dimensions),
  `Runtime::resize_surface` exact physical path.
- Resize propagation and lifecycle (KCP.01B): Windows
  resizable window with WM_SIZE client metrics, macOS
  content/backing-scale reconciliation, minimize
  suspension semantics on all hosts.
- Coordinate/density contract (KCP.01C): exact physical
  dimensions preserved independently of integer logical
  geometry; conservative clip coverage fix; unified
  pointer conversion (floor divide by effective density).
- Linux display discovery (KCP.01D): dynamic XRandR
  monitor enumeration, deterministic selection, density
  resolution with provenance (explicit override,
  XSettings, Xft.dpi hint, fallback).
- Android host-first integration (KCP.01G): deferred
  Runtime construction at the first valid surface,
  keyboard-aware resize, physically validated
  (Gallery + NIVORA, CPU and Vulkan).
- Configuration independence (KCP.01H): applications no
  longer require `desktop/window.rc`; size/scale are
  optional preferences and native hosts resolve actual
  surface metrics and density (generated templates no
  longer emit the file).
- Scroll fixes: arena claim applies accumulated drag
  travel (fast/short drags no longer lose their first
  chunk); Windows mouse wheel parity with Linux.

Compatibility: `window.rc` and all existing
`AppConfig` fields/APIs keep working as explicit
preferences; no breaking API changes in this range
beyond the 0.0.3 notes below.

## [0.0.3] — released via the KRA.3 coordinated distribution

Prepared for the coordinated 0.0.3 milestone and
distributed under the `c9de31d` pin; superseded by
0.0.4 above. The paragraph below is the original
candidate note, kept for history.

Highlights since 0.0.2:

- Spatial foundations: `core::spatial` vectors/matrices/
  quaternions, `Affine3D`, projection/view, robust
  orientation predicates (KMF.9/KMF.10A).
- Mesh resources, flat `SpatialScene`, prepared packets
  with conservative bounds and frustum classification
  (KGA.1); generational handles with content revisions
  and fail-closed exhaustion (KGA.2).
- Camera + viewport mapping, picking rays, resource-
  backed picking with watertight narrow phase and
  budgets (KGA.3); production indexed Vulkan rendering
  with depth, face policy, and a Gallery readback
  bridge (KGA.4, experimental).
- Adaptive tessellation (sagitta arcs), covector-correct
  affine gradients, spatial GPU coverage banding.
- Typography: canonical normalization, itemization,
  GSUB/GPOS, full UAX #9 bidi (conformance suites).

Source-breaking changes requiring migration:

- `OpacityMask::Gradient` gained a `Transform2D` field
  (bind both fields in exhaustive matches).
- `LayoutConfig` gained `paragraph_direction`
  (use `..Default::default()` in literals).
- `TextAlign::Start/End` are logical in RTL paragraphs
  (previously rendered in the wrong order).
- `Mat3::inverse` corrected for non-symmetric matrices
  (adjugate transpose); results for shear/sheared
  linears change (now correct).
- `PreparedInstance` gained `mesh_revision`;
  `PreparedScene` gained `store_id`.
- `PickBudgets` gained `max_t`; use the camera-derived
  per-ray range for far-plane consistency.

## Development notes distributed with 0.0.3

Work after 0.0.2 (`31c1440c10a6d43626f122920443e26a5c7390d2`), kept
as it was written.

### KPA-II.9H — external audit remediation
- Toolchain pinning (`rust-toolchain.toml`, CI explicit
  versions, non-blocking rolling-stable job).
- Frame test-module layout fixed for clippy; font
  discovery traversal bounded against symlink cycles.
- Adversarial font-parser tests (truncation/mutation
  sweeps, composite-glyph self-reference).
- Rustfmt gate is now blocking (tree formatted with the
  pinned toolchain; generated Unicode tables excluded).
- README capability statements reconciled; new SECURITY,
  CONTRIBUTING and CHANGELOG documents.

### KPA-II.8 — integrated execution
- Layout-cache entry limit raised (16,384 → 262,144;
  64 MB byte budget unchanged): localized-update
  allocations at ~30k nodes drop ~297k → ~30k per render.
- Scroll-blit profitability now uses exact union area;
  matcher generalized to effective (layout+transform)
  positions and group layers.

### KPA-II.7 — compact View representation
- `View` 672 → 576 bytes: boxed `TextField` payload and
  u32-packed `Content::Box` lengths (−14 % live bytes on
  wide-tree builds at identical allocation counts).

### KPA-II.6 — Vulkan decomposition
- `creation.rs` / `prepared.rs` extracted from the Vulkan
  backend monolith (behavior unchanged, checksums identical).

### KPA-II.5 — CPU primitive fast paths
- Axis-aligned straight strokes (butt/square caps) route
  through filled rectangles, pixel-identical (horizontal
  raster 2.90 → 1.92 ms @1000 in fixture).

### KPA-II.4B — exact scroll reuse
- Compositor rounded fills take the span path under pure
  integral translations (root-caused a 7,761 px / Δ40
  discrepancy); CPU scroll-blit with command-equivalence
  verification and damage repair (fixture total
  2,451 → 275 µs, pixel-exact).

### KPA-II.4 — content/position research
- Prototype evidence and eligibility analysis for scroll
  reuse (see `docs/modernization/kpa2-architecture-audit.md`).

### KPA-II.3 — typography architecture
- Capability inventory, bidi/itemization/shaping designs
  and the KTE.1–KTE.10 sequence
  (`docs/modernization/typography-architecture.md`).

### KPA-II.2 — layout restoration measurement
- Existing restoration retained on evidence; permanent
  measurement fixture added.

### KPA-II.1 — unified fingerprint
- Single-pass layout+paint fingerprint traversal with
  independent identities and exact legacy hash values.

### KPA-II.0 — architecture audit
- Engine map, confirmed problems P1–P8 with evidence,
  workload matrix and reproduced baseline
  (`docs/modernization/kpa2-architecture-audit.md`).

### Widget Gallery Engine Labs
- Eight interactive diagnostics laboratories over live
  FrameStats/DiagnosticsInfo/RuntimeSnapshot data
  (performance, scroll reuse, CPU graphics, Vulkan,
  runtime, layout, typography, memory).

### M10.2 — native clipboard providers
- Android ClipboardManager provider and X11 CLIPBOARD
  selection provider behind the existing
  `ClipboardService` (bounded, no polling, no logging).

### M10.1 — Windows acceptance preparation
- Validation procedure and blockers recorded; GNU/gnullvm
  compile checks and pure translation tests green
  (physical Windows/MSVC acceptance still pending).

### R06.2 — integer translation fast path
- Canvas fills under pure integral translations take the
  span path (translated-canvas raster 5.16 → 0.40 ms in
  fixture), pixel-identical to identity rendering.
