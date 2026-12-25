# API Migration Matrix (Phase M01)

Classification per public path after M01. **Conserved** = unchanged path and
semantics. **Re-exported** = same type/function reachable at an additional
path. **Deprecated** = still works, removal scheduled with a named phase.
**Replaced** = old path kept as shim/alias, new canonical path preferred.

## 1. Matrix

| Path / item | Class | Notes |
|---|---|---|
| `kairux::run_app` (= `app::launch`) | Conserved (canonical) | 1-arg launch; `--ppm` support unchanged |
| `app::run_app(config, app)` | **Deprecated alias** → `app::run_with_config` | `#[deprecated]`; delete in M11 after consumers migrate (API-02) |
| `app::run_with_config` | New canonical (2-arg) | Same body as old `run_app` |
| `App`, `AppError` (app module + root + prelude) | New | Thin adapter; `AppError = io::Error` |
| `AppConfig::with_title/with_dimensions` | New | Sanitized like rc parser; invalid values ignored at resolution |
| `Application`, `AppConfig` at root | Re-exported (new root path) | Previously `kairux::runtime::` / `kairux::app::` only (API-09) |
| `MaterialTheme`, `Theme` at root | Re-exported / new alias | `Theme` aliases `MaterialTheme` until M07 (API-09) |
| `Text` builder at root | Re-exported | Was `kairux::widgets::Text` only (API-05) |
| `Center` at root; `DiagnosticsInfo`, `FrameStats` at root | Re-exported | Completes the diagnostics set (API-29) for nameability; prelude excludes them |
| `kairux::prelude::*`, `ui/layout/theme/reactive/text/animation/navigation/accessibility/debug` | New facades | Thin re-exports over existing modules; no logic |
| `Widget::build_with_context` (default method) | New (additive) | Overrides: `Button`, `LayoutBuilder` |
| `CtxWidget` trait + `child_ctx/children_ctx` on containers | New | ADR-001; pure `child()` unchanged |
| `Button::on_click(id)` | New alias of `.id()` | Event-syntax name (§8 contract) |
| `Scaffold::new_ctx`, `Positioned::new_ctx`, `Center::child_ctx` | New | Context-built variants of existing constructors |
| `Center::new(View)` → `new(impl Widget)` | Replaced (compatible) | `View: Widget`, existing callers compile unchanged (API-16) |
| `Scaffold::new/app_bar(View)` → `impl Widget` | Replaced (compatible) | Same reasoning (API-16) |
| `OverlayView::new(kind, View)` → `impl Widget` | Replaced (compatible) | Same (API-16) |
| `ButtonId: Hash` | New derive (additive) | API-25 |
| `View::spacing` | New alias of `gap` | API-06 |
| `pick` at root (alias of `pick_size_class`) | Re-exported | API-03 |
| `WidgetKey` at `core::WidgetKey` | Replaced location, shim kept | `kairux::widgets::WidgetKey` still resolves (ARQ-03) |
| `WindowInsets` at `core::WindowInsets` | Replaced location, shim kept | `widgets::responsive::WindowInsets` + `kairux::WindowInsets` resolve to the same type |
| Semantics types at `core::*` | Replaced location, shim kept | `kairux::widgets::{SemanticsDesc,…}` resolve to the same types |
| `RgbImage` at `core::RgbImage` | Replaced location, shim kept | `kairux::widgets::RgbImage` resolves; `cover()` unchanged |
| `motion::Transition` (root) | Deprecated-by-documentation | Superseded by 07F animation system; internal users (gallery, keyboard_scroll) remain; attribute + removal in **M08** (API-30) |
| `state::State<T>` (root) | Deprecated-by-documentation | Superseded by `StateStore`/`BuildContext::state`; used by templates/tests/gallery; attribute + removal in **M08** (API-31) |
| `live_layout` + `live_view!` | Conserved (tools tier) | CLI hot-reload contract (ECO-05) untouched; distinct from future `ui!` |
| `component_gallery`, `CounterWidget`, `pub mod gallery` | Conserved (deferred) | Removal from facade needs the ejemplos launcher path renegotiated (M11); see §3 (API-33) |
|Everything else at root (188 bindings at M00) | Conserved | No removals in M01 |

## 2. Deprecation policy going forward

- One-cycle minimum: deprecated items keep compiling (attribute warnings
  only at downstream use sites) until the migration phase named for them.
- Internal uses of deprecated items get `#[allow(deprecated)]` at the use
  site or migrate in the same phase that adds the attribute — never silent.
- No item is deleted until every in-repo consumer (framework, gallery,
  tests, benches, hosts) and every identified external consumer (cli
  templates, web mirror, ejemplos — §3) has a named replacement.

## 3. Required consumer migrations (M11, per ECO audit)

No secondary repo is modified in M01. The following are **recorded
obligations** for M11 (and the reason M01 kept every old path working):

| Consumer | Touchpoint | Action in M11 |
|---|---|---|
| `kairux-cli` binary | Only `kairux::live_layout::{inline,rust_widget,scaffold}_changes` (`src/main.rs:1383`) | None required by M01 (conserved); keep frozen through facade changes (ECO-05) |
| `kairux-cli` templates | `templates/app.rs` uses `kairux::run_app(App::new())`, `app::{AppConfig,Application}`, `State<u32>`, `MaterialApp/Scaffold` | Optionally regenerate with `prelude` + `App` builder; `State` replacement decided with API-31 removal (M08) |
| `kairux-web` generator | `src/lib/project.js` mirrors the CLI template verbatim (warning header) | Mirror whatever cli templates become; no compiler will flag JS strings (ECO-04) |
| `kairux-web` content | Roadmap stops at 07F (ECO-01); widget catalog missing 07G/07H.2 | Content update + commit untracked guides (ECO-01/02) |
| `kairux-web` previews | `tools/widget-previews.mjs` temp crate (path dep) | Track the tool; re-render after M01/M03 signature changes (ECO-11) |
| `kairux-ejemplos` (8 template apps) | `app::{AppConfig,Application}`, `material::{…}`, `State`, builder chains (~109 `.padding/.spacing` sites for a future `Length` codemod, ECO-06) | Build-verified migration when `Length` lands (M03→M11); `State` migration with API-31 |
| `kairux-ejemplos/widget-gallery` | `kairux::run_app(kairux::gallery::GalleryApp::new())` | Must keep compiling while `gallery` stays in-lib (API-33 decision in M11) |
| `kairux-ejemplos/discord-client` | 07A–07D APIs (tokens/templates/responsive/navigation) | No M01 breakage (all conserved); header-doc lag is ECO-10 |

## 3b. M03 changes (2026, layout contract)

| Path / item | Class | Notes |
|---|---|---|
| `Length`, `Insets` types | New | `kairux::Length`, `kairux::layout::*`, prelude (API-22) |
| `View::{width,height,size,min_width,max_width,min_height,max_height}` | **Signature widened** `usize` → `impl Into<Length>` | Source-compatible for integer literals and `usize` variables; `f32` variables now also compile. Mechanism changed from `constrained()` wrapper to engine-resolved fields (same outer-size semantics) |
| `Container::{width,height,size}` | Signature widened likewise | Stores `Length`, applies as `View` lengths |
| `SizedBox::{width,height,size}` | Conserved (`usize`) | Exact pixel box; documented exception |
| `Frame::intrinsic_size` for `RowOrColumn`/`Wrap` | Semantics changed (documented) | Unbounded probe now yields the row/single-line size instead of the sentinel-stacked size (LAY-02/10); composition test updated with rationale |
| `content_max_width` on non-Scroll nodes | Debug-asserted misuse | Runtime behavior unchanged (LAY-19) |
| `VirtualList` without explicit height | Semantics extended | Flex-weighted lists take their allotment; non-flex keep the 320 default; explicit `.height()` unchanged (LAY-16) |
| Minimum clamping at measure | Behavior change (fix) | Measured sizes now respect offered minimums (LAY-01); layouts relying on sub-minimum shrinkage will measure larger — intended contract fix |
| ECO-06 codemod | **Not required by M03 signatures** | `From<usize>` keeps all existing call sites compiling; a future strict-`Length` tightening would be the codemod (M11 budgets it) |

## 3c. M02 changes (2026, `ui!` declarative compiler)

| Path / item | Class | Notes |
|---|---|---|
| `kairux::ui` macro + prelude | New | Std-only proc-macro in internal workspace crate `kairux-macros`; additive only, no existing signature changed |
| `ui! { … }` / `ui!(ctx; …)` | New syntax | Expands to existing builders/`Widget`/`CtxWidget`; see `declarative-ui-spec.md`. M04.2 adds contextual callbacks |
| Gallery Layout Wrap/Flexible demos | Migrated in-tree | Same setters/values via `ui!`; new declarative M02 section. No consumer migration required |

## 3d. M04.2 changes

- Keep existing `Widget`, `CtxWidget`, absolute keys, `bind_button` and
  `on_click: SAVE`. Use just one route per button. To migrate a repeated
  component, enter `with_component(domain_id, …)` and pass `local_key`
  results to stateful constructors. Manual IDs are still global.
- For contextual `Button` callbacks use an owned zero-argument closure or
  `callback: function_name`. Keep explicit IDs outside `0xfffe_…` when
  adopting callbacks. The allocator is bounded; exhaustive matches on
  `StateError` must handle `EventCapacity`. See ADR-007.
- Diagnostics are English. Match structured errors instead of strings.
  No application dependency or external executor is required.

## 3e. M04.3 changes

- Additive only: `BuildContext::retained(name, factory)` plus runtime
  metric getters and `DiagnosticsInfo` counter fields. Existing
  components, `ui!` declarations, keys and bindings need no migration;
  applications without `retained` keep exact root-rebuild behavior.
- To opt in, wrap one component instance per boundary in a repeatable
  factory capturing owned/shared inputs (`Signal`, `Arc` services,
  copied properties). Parent property changes flow by re-registering
  the factory during the parent's own rebuild; never capture borrowed
  build inputs. Focus destinations, LayoutBuilders and virtual windows
  inside a boundary keep that boundary on the root path (recorded
  fallback), so no behavior changes silently.
- Exhaustive matches on `StateError` must handle the additive
  `RetainedNotMounted` variant.
| `extern crate self as kairux;` (lib.rs) | Internal | Lets generated `::kairux::…` paths resolve inside the crate; renamed-dependency use is a documented limitation |

## 4. Compatibility verification performed in M01

- Full framework suites green after each commit (targeted during work;
  full CPU+Vulkan at phase end — see final report).
- Gallery accessibility section migrated to `child_ctx` as the in-tree
  migration proof; behavior unchanged (gallery suite + device run).
- No public path was removed; the only signature changes are
  `View` → `impl Widget` widenings (source-compatible) and additive items.

## 3f. M05.1 changes (GST-14 policy applied)

- `Event::PointerDown/Move/Up` gain `pointer: PointerId`,
  `device: PointerDevice`, `time_us: u64` and
  `modifiers: KeyModifiers`; `Hover`/`PointerLeave` gain `pointer`
  and `time_us`; `PointerCancel` is now struct-carried. This is a
  documented source break (ADR-013 in `input-contract.md`): literal
  constructions need the new fields or the `Event::pointer_down(...)`
  / `pointer_up(...)` / `pointer_move(...)` / `pointer_cancel()` /
  `hover(...)` constructor helpers (legacy defaults: primary pointer,
  Mouse, `0`, no modifiers); exhaustive patterns need the fields or
  `..`. `#[non_exhaustive]` was deliberately not added: it would
  break the same matches while hiding variants.
- Downstream migration recorded for M11: `editor-codigo` (broken once
  by the 07G `PointerPhase` addition) must migrate its event
  construction/matching when it next builds against this API. Not
  modified in M05.1 (secondary repository).
- Behavior: drags are arbitrated in the runtime (tap vs scroll/drag);
  Android and Linux hosts now translate raw contacts and no longer
  synthesize slop/cancel/scroll decisions. Applications observe no
  API change beyond the envelope fields.

## 0.0.3 candidate (since distributed 31c1440, SDK 0.0.2)

Mechanical diff basis: `git diff 31c1440..HEAD` over the public
facade (`lib/src/lib.rs`, `core/mod.rs`, `widgets/`). Pre-1.0:
no source/binary stability promise; this section is the
migration contract.

Additive (no migration):

- `core::spatial`, `core::mesh`, `core::scene`,
  `core::camera` modules and their facade re-exports
  (`Vec3/Vec4/Mat3/Mat4/Quat/Affine3D/Ray3D/Plane3D/
  Aabb3d/BoundingSphere/Frustum`, `MeshData/MeshError/
  MeshBounds`, `SpatialResources/SpatialScene/
  PreparedScene/PreparedInstance`, `Camera/
  CameraDerived/CameraProjection/CameraGenerations/
  Viewport`, `Pick*`, `SpatialRender*`).
- `Paint::stroke_space` + `StrokeSpace` (Device default
  preserves 0.0.2 semantics) + `with_stroke_space`;
  `Paint::gradient_origin`.
- `BuildContext::request_spatial` / `spatial_preview`;
  `DiagnosticsInfo`/`GpuInfo` spatial counters;
  `PreparedScene.store_id`; `PreparedInstance.mesh_revision`;
  `PickBudgets.max_t`.

Source-breaking (migration required):

- `OpacityMask::Gradient(Paint)` →
  `OpacityMask::Gradient(Paint, Transform2D)`. Constructors
  (`linear_gradient`, `radial_gradient`) unchanged;
  exhaustive matches must bind both fields. The transform
  is the mask's local space (identity for legacy callers).
- `LayoutConfig` gained `paragraph_direction`
  (`ParagraphDirection`, default `Auto`). Exhaustive struct
  literals must add the field or use
  `..Default::default()` / the builder setter.
- `PointerPhase::Cancel` (see M05.4 above; included since
  the 0.0.2 pin predates it in this diff window).

Behavioral (no source change, output changes):

- `TextAlign::Start/End` are logical in RTL paragraphs
  (KTE.4 UAX #9); previously RTL text rendered in the
  wrong order. LTR output unchanged.
- `Mat3::inverse` adjugate transpose corrected: inverses
  of non-symmetric/shear matrices change (were wrong).
- `Aabb3d::transform_affine` evaluates corners in f64
  (more conservative; may widen by more than 1 ULP under
  cancellation — intended).
- Gradient evaluation is covector-correct under
  non-uniform transforms (KMF.3-H); singular transforms
  sample at the gradient origin (CPU/GPU aligned).
- Stroke joining uses an exact orientation predicate
  (robust at extreme scales; no epsilon heuristics).

Removed internal (no public surface): `typography/
shaping.rs` replaced by `itemize/normalize/bidi/gsub/
gpos` modules (crate-private); `ParagraphDirection`
re-exported from the typography facade.

Versioning note: 0.0.3 remains pre-1.0. Downstream apps
pin by git rev in Cargo.toml; advancing the distribution
pin is a deliberate, separately authorized step — this
candidate is not distributed until then.

## M05.4: `PointerPhase::Cancel` (additive variant)

`PointerPhase` gains a `Cancel` variant (ADR-023 in
`gesture-contract.md`), delivered to captured `bind_pointer`
controls when the gesture arena awards the interaction elsewhere.
This follows the ADR-013/GST-14 policy: a documented source break
recorded here, no `#[non_exhaustive]` (it would break the same
matches while hiding the variant). Exhaustive matches on
`PointerPhase` must add a `Cancel` arm. In-repository matches
(Gallery accessibility demo, interaction test app, slider,
text field) were migrated in the same phase; downstream
`editor-codigo` migration remains recorded for M11.

## Migrating from 0.0.5

For apps on 0.0.5 that move to the current development version. What
does not compile comes first, then what looks or behaves differently.

### App bar

| 0.0.5 | Now |
|---|---|
| `.app_bar(theme.text("Title"))` | `.appbar(theme.text("Title"))` |
| `.app_bar(AppBar::new().title(t).build())` | `.appbar(AppBar::new().title(t))` |
| `AppBar::new().height(29)` (57 px on screen) | `AppBar::new().height(57)` |
| `Scaffold::new_ctx(body, ctx)` | `Scaffold::empty().child_ctx(ctx, body)` |

`height` is now the total height of the bar inside a `Scaffold`; add 28
to a previous value to keep the same size, or omit it for the default 56.
Pass the `AppBar` without `.build()`: a built view is custom content, so
its title color and background no longer follow the theme.

### Theme

`ColorScheme` has the new field `error`, for texts that report a
problem. A scheme written field by field must add it; one derived from
a stock theme already has it:

```rust
let theme = MaterialTheme::dark().derived(|theme| {
    theme.colors.primary = Color(125, 211, 252);
    theme.colors.error = Color(255, 180, 171); // optional
});
```

### Images

`RgbImage` is no longer `Copy`. Where a value is used more than once,
clone it; no pixels are copied:

```rust
let small = image.clone().cover(40, 40);
let large = image.cover(200, 200);
```

### Literals and matches

- `SemanticsDesc`, `TextStyle`, `ViewportInfo` and `DiagnosticsInfo`
  have new fields: add `..Default::default()` to literals that list
  every field. `SemanticsNode` has no default, so its literals must
  list the new ones.
- `AccessibilityRole` gained `RadioGroup`, `Radio`, `ProgressBar` and
  `ScrollArea`, and `SemanticsAction` gained `ScrollForward` and
  `ScrollBackward`: exhaustive matches must handle them.

### 3D scenes

- `BuildContext::request_spatial`, `spatial_preview` and
  `set_spatial_preview`, `Frame::execute_spatial_request` and
  the `SpatialRender*` types are removed. Build a `SpatialView`
  from the same `SpatialResources`, `SpatialScene` and `Camera`;
  it draws in the same frame and needs no pixels copied back.
- `SpatialInstance`, `PreparedInstance` and `SceneGenerations`
  gained a field (`material`, `material` and `appearance`):
  exhaustive literals and patterns must add it.
- `SceneError` gained `TextureTooLarge`, `TooManyLights` and
  `InvalidLight`:
  exhaustive matches must handle them.
- 3D scenes are lit. A scene with no light of its own gets a
  default one, so instance colors change with the orientation of
  each face. For the exact color, use
  `scene.set_material(id, SpatialMaterial::unlit(color))`.

### Android projects

Add `fontScale` to `android:configChanges` in the
`android/AndroidManifest.xml` of the project. Without it, Android
restarts the activity when the person changes the size of the text:

```xml
android:configChanges="orientation|screenSize|density|keyboardHidden|screenLayout|smallestScreenSize|uiMode|fontScale"
```

### What looks different

These need no change to compile. Check the screens that use them.

- The panels of `Dialog` and `Select` have the `elevated` color of
  their theme as background. If the app painted one by hand, remove it.
  To choose another, pass a theme with that color to `themed_with`.
- Error texts of `Select`, `SegmentedControl` and themed `TextField`s
  use the `error` color of the theme: the same red as before on light
  themes, a light one on dark themes.
- `TextField` is at least 200 logical pixels wide where there is room.
  `ComponentStyle::min_width` changes it.
- Text follows the text size of the system on Android. Check that no
  text is cut off at large sizes, or opt out in a style with
  `scales_with_system(false)`.
- On Linux the app opens a native Wayland window where the desktop
  allows it. `KAIRUX_LINUX_BACKEND=x11` keeps the previous one.

`Slider` keeps its fixed colors. Add `.themed()`, or `themed: true` in
`ui!`, to make it follow the theme; dark apps need it for its value to
be readable.
