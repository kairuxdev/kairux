# K A I R U X

An interface framework in Rust, with its own graphics and
typography engines. No external crates: the library and the CLI
use only the Rust standard library plus hand-written FFI against
the OS APIs (Wayland, X11, AppKit, Win32, Android NDK/JNI). There is no
WebView and no external rendering engine; everything is drawn by
a CPU rasterizer onto its own RGB buffer.

The view tree (`View`) and buffer are output-independent: the
same `Application` runs in a desktop window, in a PPM image
(`--ppm`) and in the Android host. Kairux is an active prototype:
it has a project CLI, a widget catalog with state, focus and
text editing with IME, and an automated test suite (`cargo test`).
It still has no iOS host and uneven desktop hosts (see
[Platforms](#platforms)).

## Quick start

Requirements: a Rust toolchain able to build the target in use
(the library declares `edition = "2024"`). On Linux you need the
X11 development package to build, and a Wayland or X11 session to
run; on macOS, the Xcode command-line tools; on Windows, a
Rust toolchain for Windows with its linker. For Android, see the
[Android guide](platforms/android/README.md) (SDK, NDK and JDK).

Kairux is split into sibling repositories (see
[Repository architecture](#repository-architecture)): this repo
is the library; the CLI lives in `../kairux-cli`, the examples in
`../kairux-ejemplos` and the official website (Vue,
[kairux.dev](https://kairux.dev)) in `../kairux-web`.

To use Kairux you don't need to clone any repo: install the CLI
and it takes care of the library (downloading it the first time).
The full sequence, in order:

```bash
# 1. Install the CLI — the same command on Linux, macOS and Windows
#    (terminal on Linux/macOS, PowerShell on Windows)
cargo install --git https://github.com/kairuxdev/kairux-cli.git

# 2. Create your first app (the first time, the CLI downloads the library on its own)
kairux new my-app --id com.example.my_app --platforms android,linux
cd my-app

# 3. Run it
kairux run linux       # desktop (hot reload on save)
kairux run android     # physical phone (live hot reload)
kairux build android   # signed release APK, phone untouched
```

The per-platform and per-command detail lives in the CLI README
(`../kairux-cli/README.md`) and in
[Creating an app with the CLI](#creating-an-app-with-the-cli)
below. The sibling repos in this folder are Kairux's
**development** layout, not a requirement for using it.

Every desktop application shares `kairux::run_app` (alias of
`app::launch`): with no arguments it opens its window; with
`--ppm file.ppm` it renders the first frame and exports it
(binary PPM), which serves for visual tests without a graphics
session.

## Examples

The examples live in the sibling `../kairux-ejemplos` repo (each
one is a crate depending on this library by path,
`../../kairux`). On the [official website](https://kairux.dev)
they are shown rendered exactly as they are — no downloads to
look at them, and the counter also works there as an interactive
demo; the code lives in that repo for anyone who wants to hack
on it:

| Example | What it shows |
|---|---|
| `../kairux-ejemplos/proyecto-ejemplo/` | Minimal counter: `MaterialApp`, `Scaffold`, `AppBar`, `Center`, card with `State<u32>` state, add/subtract/reset buttons. The historical project (no `kairux.toml`), so the CLI does not restrict it by platforms. |
| `../kairux-ejemplos/widget-gallery/` → `kairux::gallery::GalleryApp` | The **Widget Gallery**, official lab: 180 registered demos in 22 navigable categories (plus the cover), including an **Engine Labs** section with live performance, scroll-reuse, graphics, Vulkan, runtime, layout, typography and memory diagnostics. The app lives in this library (`lib/src/gallery/`); that crate is only the desktop launcher. It is also the app the Android host packages by default, so one implementation is tested on desktop and on the phone. |
| `../kairux-ejemplos/brasa-cine/` | Fictional movie catalog: scrolling list, `AppBar`, its own RGB images (`RgbImage`/`Image` cover), list↔detail navigation and tick animations. A project generated with `kairux new` (`android` + `linux` in its `kairux.toml`). |
| `../kairux-ejemplos/panel-escolar/` | Attendance panel: expandable cards with `Transition`+`reveal` per row. Also generated with `kairux new` (`android` + `linux`). |

In that same repo also lives `pruebas/`, a project generated
with `kairux new` (minimal counter) used as the CLI's local test
bench; it is not part of the maintained examples.

With the repos cloned in development layout, the examples open
like this (from this repo's root):

```bash
# Example counter (native window on Linux, macOS or Windows)
cargo run --manifest-path ../kairux-ejemplos/proyecto-ejemplo/Cargo.toml

# The same example, exported to a PPM image with no window
cargo run --manifest-path ../kairux-ejemplos/proyecto-ejemplo/Cargo.toml -- --ppm ejemplo.ppm

# Widget Gallery: interactive lab of every widget
cargo run --release --manifest-path ../kairux-ejemplos/widget-gallery/Cargo.toml
cargo run --release --manifest-path ../kairux-ejemplos/widget-gallery/Cargo.toml -- --ppm target/gallery-overview.ppm
```

```text
my-app/                   # generated by kairux new
├── Cargo.toml            # framework dependency pinned by the CLI
├── lib/
│   ├── main.rs           # #[path = "src/app.rs"]; kairux::App::new(app::App::new()).run()
│   └── src/app.rs        # the application (state, tree, config)
├── android/
│   ├── AndroidManifest.xml
│   └── res/drawable/ic_launcher.xml
└── desktop/
    └── window.rc         # initial window width/height/scale
```

`lib/main.rs` only declares the `app` module and calls
`kairux::App::new(app::App::new()).run()`. In `app.rs`, the app defines its
state, its tree and its configuration with
`Application::config()` (which in the template concatenates its
title with `desktop/window.rc` when a desktop platform is
enabled). Kairux prepares the host, creates the `Runtime` and
composes the first frame.

## Creating an app with the CLI

The CLI is its own repository (`../kairux-cli`, package
`kairux-cli`; this `kairux` repo is only the library) and its
`kairux` binary creates and builds projects:

```bash
# Install the CLI (Linux/macOS/Windows, once)
cargo install --git https://github.com/kairuxdev/kairux-cli.git
# In development (sibling repos), instead:
# cargo run --manifest-path ../kairux-cli/Cargo.toml -- --help
kairux new my-app --id com.example.my_app --platforms android,linux
cd my-app
kairux run android        # development on a physical phone (see below)
kairux build android      # signed release APK, phone untouched
kairux run linux          # development on this host
```

The CLI locates the library in this order: `$KAIRUX_ROOT` if
set; the checkout baked in at compile time (development layout
with sibling repos); and its data cache. If none is in sight,
it downloads it on first use (a shallow `git clone` of the
`kairux` repo), so installing the binary is all it takes. Set
`KAIRUX_ROOT` only to use your own checkout instead of the
downloaded one — and then also update the `kairux` dependency
path in already-generated projects (they store that absolute
path in `[packages]` of `kairux.toml`). The full detail is in
the CLI README (`../kairux-cli/README.md`, "`KAIRUX_ROOT`"
section).

### What `kairux new` generates

- **Options:** `--id` (identifier, default
  `org.kairux.<name>`), `--platforms` (default: Android + this
  host's desktop platform), `--description` and `--app-version`
  (`X.Y.Z` format, starting at `0.0.0`). With no arguments,
  `kairux new` in a terminal opens a wizard asking for name,
  identifier, description, version and platforms (numbered list;
  Enter accepts the defaults).
- **`kairux.toml`** (schema 2): the project's editable card.
  `[app]` (name, title, package, version, description),
  `platforms = [...]`, `[android] version_code`, `[packages]`
  (the Kairux dependency in use) and `[assets]` (`assets/fonts`,
  `assets/images`, `assets/icons` and logo, with directories
  already created). On every `build`/`run`, the CLI derives
  `Cargo.toml` (name, version, binary and `kairux` path) and the
  Android packaging (package, `versionName`, label,
  `version_code`) from it: the user edits only `kairux.toml` and
  never touches those derived files. Invalid values block the
  build with a clear message.
- **Only the requested platforms' resources.** Android:
  `android/AndroidManifest.xml` (activity
  `org.kairux.host.ImeActivity`, library `kairux_android_host`)
  + `android/res/drawable/ic_launcher.xml`. Desktop:
  `desktop/window.rc` (only if a desktop platform is enabled).
  Drawing, logic and the initial title live in the app's code
  (`lib/src/app.rs`).
- **Platform restriction:** `build`/`run` only accept the
  platforms listed in `kairux.toml`; on a non-enabled one they
  fail explaining how to edit the file. Legacy projects without
  `kairux.toml` (e.g. `proyecto-ejemplo`) are not restricted.

### `build`/`run` commands per platform

Platforms: `android`, `linux`, `ios`, `windows`, `macos`
(alias `mac`).

- **`kairux run android` (development).** With a single
  authorized physical phone, it builds in **debug** profile
  (incremental, debuggable APK), signs with the local
  development key, installs and opens the app. It then watches
  the sources and updates reloadable changes saved in `app.rs`
  in the **running process** (see
  [Hot reload on Android](#hot-reload-on-android)). `--once`
  ends after the initial install; with several phones,
  `--serial SERIAL` or `ANDROID_SERIAL`.
- **`kairux build android` (release).** Leaves the signed APK
  at `target/android/app.apk` without touching the phone.
- **`kairux run/build linux|windows|macos`.** `build` leaves
  the release binary at `target/release/<app>`; `run` builds in
  debug and opens the window. Only on a host of that same
  platform (no cross-compilation yet); on another host the
  error explains so.
- **`ios`.** Recognized as a platform, but pending: there is
  no iOS host yet and the command fails explaining so.

The Android development signature manages itself: key and
password live outside the repo in `~/.config/kairux/`
(`android-dev.keystore` / `android-dev.password`, the latter
with 0600 permissions) and are created automatically on first
use. You don't need to define
`KAIRUX_ANDROID_KEYSTORE_PASSWORD`; if you do, it takes
priority. Never install the unsigned `app-aligned.apk`. SDK/NDK/JDK
requirements and signing variables are in the
[Android guide](platforms/android/README.md).

## Hot reload on Android

With `kairux run android` running, saving changes in the
declared body of `Scaffold::new(...)` in `app.rs` makes the CLI
update that area in the running process, **without
recompiling**: it also admits a single visible
`theme.text("…")` literal, `live_region(...)` regions, the
`live_view!(...)` macro and `.kui` files next to `app.rs`.
`ButtonId`s are preserved and `Application::live_value` hands
out current values; save with Ctrl+S to apply. Rust logic or
configuration changes require restarting the command.

```rust,ignore
let content = Center::new(
    Container::new()
        .background(Color(229, 238, 255))
        .padding(24)
        .rounded(20)
        .child(Row::new().spacing(12)
            .child(theme.text(self.live_value("count").unwrap_or_default()))
            .child(theme.filled_tonal_button(ButtonId(1), "Add"))
            .build())
        .build(),
).build();
Scaffold::new(content)
```

Live reload admits `Center`, `Column`, `Row`, `Container`,
`Text`, `theme.text` and `theme.filled_tonal_button` with their
compatible parameters. During the update the app state stays in
memory. On manual restart of the command, the template keeps
its counter with `Application::save_reload_state` and
`Application::restore_reload_state`: the development Android
host stores what the app chooses after an interaction that
rebuilds the view, restores it before composing again, and
keeps it in the app's private storage between development
installs. Release builds skip this.

On **desktop**, instead, `kairux run <platform>` does not patch
the view live: on save it **rebuilds in debug and reopens** the
window (in-memory state is lost). `--once` runs a single pass
with no watching.

## Platforms

Every host shares the `Runtime`: they translate OS events to
the `runtime::Event` contract and present the `Frame`'s RGB
buffer. Current scope differs per host:

| Platform | Host | Status |
|---|---|---|
| **Linux** | Wayland and X11 (`platforms/linux/`) | Window with **real resizing** (layout and click areas recompute), primary mouse + wheel, **full physical keyboard** (text, editing commands, focus), clipboard, native Vulkan presentation with CPU fallback. Wayland is used when the session offers it, with fractional scaling, touch and input-method composition; X11 otherwise, and also on GNOME, which draws no title bar for Wayland windows. `KAIRUX_LINUX_BACKEND=wayland\|x11` forces one. Without a session it opens no window (but `--ppm` works). |
| **macOS** | AppKit (`platforms/macos/`) | **Fixed-size** window (its configuration × scale), primary pointer. The current host does not yet translate wheel, keyboard or resizing. |
| **Windows** | Win32/GDI (`platforms/windows/`) | GDI mirror presentation with resizable window and DPI-aware sizing; full keyboard translation (including AltGr and dead keys), committed IME text and a `CF_UNICODETEXT` clipboard provider. Physical Windows/MSVC acceptance is still pending — treat Windows as implemented-in-source, not yet physically validated. |
| **Android** | `NativeActivity` + Java IME glue (`platforms/android/host/`) | Signed ARM64 APK; RGBA presentation honoring stride and safe rect; primary touch with drag vertical scroll and `Slider` capture; full IME (commit, composition, selection, surrounding deletion) over `TextField`; lifecycle, suspend and `Choreographer` frames. Validation on a **physical device only** (see the policy in `AGENTS.md`). |
| **iOS** | — | **Pending.** No host or packaging exists; the CLI recognizes it and fails explaining so. |

## Composing views

Import `kairux::prelude::*` for common application types. Specialized
APIs are available in `layout`, `theme`, `reactive`, `text`,
`animation`, `navigation`, `accessibility` and `debug`.

The `ui!` macro compiles to ordinary Rust builder calls and returns
a `View`. Use the same builders directly when defining reusable
components or calculating properties in Rust.

```rust
use kairux::prelude::*;

fn welcome() -> View {
    ui! {
        Container {
            width: Percent(80.0),
            padding: 16,
            Column {
                spacing: 12,
                Text("Welcome") { heading: true }
                Text("Choose a profile to continue.") {}
            }
        }
    }
}
```

Use `ui!(ctx; …)` from `Application::build_with_context` for
stateful widgets and contextual event handlers. With Rust builders,
use `child_ctx(ctx, child)` on containers that accept context-built
children. Here the callback owns the signal handle and the view
observes the value during the build.

```rust
use kairux::prelude::*;

fn counter(ctx: &mut BuildContext) -> View {
    let count = ctx.signal(&WidgetKey::root("counter"), || 0u32);
    let value = ctx.observe(&count);
    ui!(ctx; Button(format!("Clicks: {value}")) {
        on_click: move || count.update(|n| *n = n.saturating_add(1))
    })
}
```

The macro uses whole percentages (`Percent(80.0)` is 80%).
Builder calls use fractional values (`Length::percent(0.8)`).
The [declarative UI specification](docs/modernization/declarative-ui-spec.md)
and [migration matrix](docs/modernization/api-migration.md) describe
supported properties, scoped keys, events and compatibility.

Layout measures children by their content and applies padding
and spacing in pixels; the surface clips drawing (pixels and
clicks) to its edges. `flex(weight)` first reserves each
child's intrinsic size and distributes the remaining pixels by
weight (in `row`, width; in `column`, height); `stretch()`
stretches children on the cross axis; if the row or column is
the root, it may take the buffer's available space.
`row_or_column` places children side by side when they fit and
stacks them in order when width shrinks.

`View` modifiers (and builders') are `background`, `gradient`,
`outline`, `elevation`, `pressed_overlay`, `rounded`,
`content_max_width`, `padding`, `flex`, `stretch`, `overflow`
(per-node overflow policy) and the dimension modifiers
`width`/`height`/`size`/`min_width`/`max_width`/`min_height`/
`max_height`/`constrained`, and, in row/column, `gap`/`spacing`,
`main_alignment` and `cross_alignment`. Shadows are clipped by
the scroll area and relief is not part of the click area.

## Widget catalog

The living reference is the **Widget Gallery**
(`lib/src/gallery/`): 170 demos inventoried in
`lib/src/gallery/registry.rs` (`GALLERY_REGISTRY`), grouped as:

- **Typography:** `Text`, `widgets::text`, `typography`,
  `FontFamily`.
- **Layout:** `Column`, `Row`, `Container`, `Center`, `Align`,
  `Padding`, `SizedBox`, `ConstrainedBox`, `Spacer`, `Expanded`,
  `Flexible`, `BoxConstraints`, `MainAxisAlignment`,
  `CrossAxisAlignment`, `SafeArea`, `LayoutBuilder`, `Wrap`,
  `Stack`, `Positioned`, `EdgePadding`, `OverflowPolicy`,
  `LayoutDebugConfig`, `OverflowReport` and the `column`/`row`,
  `sized_box`/`container`/`expanded`, `center` functions.
- **Basic Components:** `Image` (over `RgbImage`), `Card`,
  `AppBar`, `ListTile`, `Divider`, `Chip`, `Badge`, `Avatar`,
  `LinearProgressIndicator`.
- **Interactive Widgets:** `Button` (+ `button` function),
  `State` (app), `Checkbox`, `Switch`, `RadioGroup`,
  `SelectableChip`, `ExpandableTile`, `Slider`.
- **Scrolling:** `VerticalScroll` (+ `vertical_scroll`
  function).
- **Lists & Virtualization:** `VirtualList`.
- **Focus & Input:** `Focusable`, `TextEditingController`,
  `TextSelection`, `TextField`, the `Runtime` FocusManager and
  Android's IME `InputConnection`.
- **State & Identity:** `CounterWidget`, `StatefulWidget`,
  `WidgetKey`, `BuildContext`.
- **Animation:** `Transition`, `Reveal` (+ `reveal` function).
- **Vector Graphics:** `Path`, `Transform2D`, `Paint`/`Brush`,
  gradients, stroke caps/joins/miter limit, transformed
  clipping, translucent strokes and alpha composition.
- **Layers & Effects:** offscreen layers (group opacity,
  nesting), blend modes, Gaussian blur, drop shadows,
  gradient/path opacity masks, backdrop blur and
  translucent cards, via `PaintSink::save_layer*` and the
  widget modifiers `opacity`, `blur`, `backdrop_blur`,
  `blend_mode` and `drop_shadow` (visual only: layout and
  hit-testing are unchanged).
- **Material:** `MaterialApp`, `Scaffold`,
  `MaterialTheme.typography`, `MaterialTheme::card`, `::badge`,
  `::primary_progress`, `::filled_tonal_button` and `surface`.

Stateless widgets build with `.build()`; local-state ones
(`Checkbox`, `Switch`, `RadioGroup`, `SelectableChip`,
`Slider`, `ExpandableTile`, `Focusable`, `TextField`,
`VirtualList`, `CounterWidget`) build with `.build(ctx)`inside
`Application::build_with_context` and need a stable `WidgetKey`
and their own `ButtonId`. The early `component_gallery(theme,
ctx)` demo is also kept.

> Permanent rule (`AGENTS.md`): every new widget or visual
> capability must include its demo in the Widget Gallery, its
> `GALLERY_REGISTRY` entry and automated tests. The gallery is
> the official lab: if a capability is not demonstrated there,
> it is not considered finished.

### Buttons

`button(ButtonId(1), text("Add", INK))` (or the builder
`Button::new("Add").id(ButtonId(1))`) creates a button with a
reusable child. Each button must have a unique identifier in
the tree. The engine activates the control on press-and-release
of the primary button over it; in the simple case,
`Application::on_click` updates state and the `Runtime`
rebuilds the view. Local-state controls receive their gestures
through bindings registered in the `BuildContext` (for
example, a `Slider` drag uses pointer capture).

### Virtual lists

`VirtualList` builds only the visible window (plus *overscan*)
of a potentially huge list, with configurable per-row state
retention (`StateRetention`: visible-only, visited, or
bounded). Scrolling inside the already-built window does not
rebuild the view; changing window does.

## State

- **Application state.** Use ordinary Rust fields on the struct
  implementing `Application` and update them from app events.
- **Reactive state.** Use `ctx.signal` with a stable `WidgetKey` and
  `ctx.observe` during the build. Signal writes schedule invalidation,
  and `Computed` caches values derived from signals.
- **Local component state.** Lives in the `Runtime`'s
  `StateStore`, identified by `WidgetKey`, and is only accessed
  during construction through `BuildContext` (see
  `StatefulWidget`). It survives rebuilds and suspension; it is
  freed by GC when an applied construction stops claiming the
  key, and on `Runtime` drop. A construction with error keeps
  the previous root and neither retains nor frees keys.

The `Application` contract (`lib/src/runtime/mod.rs`) is:

- `config()` — initial `AppConfig` (by default, title
  "K A I R U X", 640×420, scale 1, light theme). The text format
  admits `title`, `width`, `height`, `scale`, `theme =
  light|dark` and `font = roboto` (the only family startup
  accepts; see [Typography](#typography)).
- `build(theme)` / `build_with_context(theme, ctx)` — the tree.
  The second delegates to the first by default; override it
  only if you use local-state components.
- `on_click(id)` — reaction to a click with no local binding.
- `tick(elapsed)` — timed work (animations); returns
  `TickOutcome` (whether the view changed and whether it needs
  more ticks).
- `take_focus_command()` — pending focus command after a click
  (`FocusCommand::Next`, `::Previous`, `::Clear`,
  `::Request(key)`).
- `save_reload_state()` / `restore_reload_state(bytes)` — state
  the development Android host keeps between reinstalls.
- `live_value(name)` — current value of a link declared for
  hot reload.
- `on_pause()` / `on_resume()` / `on_terminate()` — `Runtime`
  lifecycle.

The `Runtime` (see `lib/src/runtime/mod.rs`) owns the
application, the persistent `Frame` (and with it the typography
cache) and the current root. Hosts only translate events and
present `runtime.frame()`. Its public API includes `render`,
`rebuild`, `flush`, `invalidate`, `dispatch(Event)`, the
lifecycle (`pause`/`resume`/`terminate`, `lifecycle_state`),
the scheduler (`tick`, `frame_wait`,
`set_target_frame_rate`), focus (`request_focus`,
`focus_next`, `focus_previous`, `clear_focus`,
`focused_widget`) and local-state queries (`widget_state`,
`local_state_len`, `take_build_error`).

## Material theme

`MaterialTheme` gathers color roles and typography style
families in light and dark palettes inspired by Material 3
(`MaterialTheme::light()` / `::dark()`).
`MaterialApp::new(theme).build(...)` hands the theme to the
root view, which returns a `Scaffold`: it paints the
background, reserves the top bar if provided and clips the
body to its area (a scroll inside the body leaves the bar
fixed).

```rust
use kairux::{material::{MaterialApp, MaterialTheme, Scaffold}, widgets::center};

let theme = MaterialTheme::light();
let view = MaterialApp::new(&theme).build(|theme| {
    Scaffold::new(center(theme.text("Welcome")))
        .appbar(theme.text("My application"))
});
```

In `ui!`/`app!` the bar is declared with only the properties it needs:

```rust
Scaffold {
    background: Colors::BLACK,
    appbar: AppBar {
        background: Colors::RED,
        title: Text("My application") { color: Colors::WHITE },
        height: 72,
    },
    body: Center(Text("Welcome") { color: Colors::WHITE }),
}
```

`height` is optional and sets the total height; without it the bar is
56 logical px tall. `leading` and `trailing` are optional too, and
nothing is drawn for a slot that is not declared. `title: "My
application"` on the `Scaffold` is the shorthand for a plain bar, and
without either one no bar is shown.

Version 0.0.5 uses `app_bar(...)` instead of `appbar(...)` and does not
accept components as property values.

Theme helpers: `text` (body style), `styled_text`, `surface`
(elevated background for cards), `card`, `badge`,
`primary_progress`, `filled_tonal_button` and `tonal_button`.
The theme's typographic roles (`display`, `headline`, `title`,
`body`, `label`, `supporting`) are `TextStyle`s with their own
size, weight and line height. Full example: `proyecto-ejemplo`
in the sibling `kairux-ejemplos` repo
(`../kairux-ejemplos/proyecto-ejemplo/lib/src/app.rs`), also
shown on the [official website](https://kairux.dev).

## Focus, editing and IME

- **Logical focus.** The `Runtime` keeps a FocusManager over
  the destinations registered in the last applied construction
  (`Focusable`, `TextField` and controls exposing an associated
  button). Requesting focus for a nonexistent or disabled
  destination is a typed error; pressing a potentially
  focusable control focuses it without consuming its click.
- **Editing.** `TextEditingController` (in `lib/src/editing/`)
  is the platform-independent model: the buffer is a UTF-8
  `String` and cursor/selection are **byte** offsets, always
  on char boundaries; movement and deletion operate over
  **grapheme clusters** (UAX #29 segmentation, Unicode
  15.0.0 tables), so combining sequences and ZWJ emoji move
  as single units.
  It includes the IME composition range. `TextField` exposes
  it as local state and accepts focus, visible cursor,
  selection, composition, read-only and disabled; the field's
  scroll follows the cursor.
- **IME bridge.** On Android, the Java glue
  (`ImeActivity`/`ImeConnection`/`ImeBridge`/`ImeEditorView`)
  feeds `Ime*` events to the `Runtime`, guarded by session and
  focused-editor generation to discard stale events. On Linux,
  the hosts translate the physical keyboard to text,
  editing commands and focus. When the keyboard opens with a
  focused editor, the engine reveals the field in its
  enclosing scrolls and restores previous offsets when it
  closes.

Android exposes the semantics tree through its accessibility provider.
It was validated with TalkBack on a physical Android 13 device:
explore by touch, swipe navigation (which scrolls to off-screen
content), double-tap activation and speech. Kairux outlines the item
being read. Linux, Windows and macOS have no screen-reader bridge. Text follows the system text size on Android; on Linux set
`KAIRUX_TEXT_SCALE` (for example `1.5`). Applications provide their own form validation, spell
checking and persistent storage. Use `Navigator` for an in-memory
screen stack and `Scaffold` to lay out each screen.

## Typography

Use an OpenType language-system tag to select localized glyph forms and
positioning when the font provides them. For example,
`Text::new("ŞşŢţ").language_tag(*b"ROM ")` selects Romanian forms.
Omitting the tag uses the default language system of each script.
The tag is independent of text direction, font coverage, and translation.


The typography engine is its own (`lib/src/typography/`): it
parses TrueType/OpenType (including composite glyphs), applies
GPOS `kern` kerning (with fallback to the `kern` table),
composes lines (breaks, word-or-character wrap, alignment,
fractional advances) and rasterizes with subpixel phases,
hinting modes and gamma-corrected coverage blending. The glyph
cache persists in the `Frame` between renders, and layout
measures with the same metrics as painting.

- **Built-in family:** Roboto, with **5 embedded static
  variants** — Regular, Medium, Bold, Italic and Bold Italic
  (`lib/assets/fonts/Roboto/static/`, [OFL](lib/assets/fonts/Roboto/OFL.txt)
  license). The repository also ships the full Roboto set
  (Thin…Black weights, Condensed and SemiCondensed, and
  variable fonts), but those files are **not** embedded
  automatically: requesting another weight
  (`FontWeight::Thin`…`::Black`) or width
  (`FontWidth::Condensed`/`SemiCondensed`) resolves to the
  nearest embedded variant.
- **Custom fonts:** the module exposes `FontManager` and
  `Font`; `register` validates the format on registration.
  Through a `Frame`/`Runtime` you can register a custom family
  (`FontFamily::custom(name)`) and use it in `Text`. The
  declarative startup, instead, only admits `font = roboto`
  in `AppConfig` (the theme does accept any `FontFamily` with
  `with_font_family`).

For quick text: `text(value, color)` uses the default style
(14 logical px, regular Roboto); `typography(value, style,
color)` or `text_scaled(value, color, scale)` (14 × scale px)
choose size and style. Physical size is applied once in layout,
according to frame density. On Linux, resizing the window
recomputes layout and click areas keeping state and glyph
size; the window manager receives the initial content's
minimum size, and a surface smaller than the content clips at
its edges.

## Animation and density

`Transition` interpolates a normalized value that can change
direction from the point already displayed. `widgets::reveal`
uses that value to vertically clip a record and reposition the
cards following it. Timed work advances only when there is
something pending: the app declares it from
`Application::tick` and the host polls `Runtime::frame_wait` to
know how long it may block (on Linux, with a timeout on the X11
descriptor; on Android, with `Choreographer` callbacks); there
are no automatic animations without work.

`Frame::resize_with_density` (1× or 2×, legacy contract) and
`resize_with_density_f32` keep the logical layout at any
fractional density (0 < density ≤ 8);
`resize_physical_with_density` accepts exact physical window
dimensions and `Frame::pixel_dimensions` describes the exact
physical buffer. Glyphs rasterize at physical size (logical ×
density) with subpixel phase.

## Performance & profiling (Phase 06A)

Every frame is measured by stages — application build,
event handling, layout, composition, backend raster/
record, submission, fence waits, swapchain acquire and
present — in `FrameStats` (with `frame_id` and a whole-call
total; stages may overlap, so they do not sum to the
total). GPU execution time comes from Vulkan timestamp
queries and is `Option`al: `None` means unavailable
(CPU backend, mirror mode, no written queries), never a
fake zero. Submission time is CPU time inside
`vkQueueSubmit`, not GPU execution.

The Runtime keeps a bounded ring (`FrameHistory`, 240
frames, no allocation once warm) and derives median,
p95/p99, min/max, jitter and slow-frame counts from it on
demand. `Runtime::export_profile_json(scenario)` /
`export_profile_csv()` serialize the retained samples plus
backend/resolution/density context with a hand-written
emitter (zero dependencies, no device identifiers).

Memory diagnostics report real allocated bytes by
category (framebuffer, geometry/staging buffers, glyph
atlas, texture and mask caches, render-target pool — all
from `VkMemoryRequirements` where applicable), session
peaks, and the aggregate GPU budget: desktop caps
(256 MiB textures + 256 MiB masks + 256 MiB pool) shrink
to a mobile profile on Android (64/64/96 MiB). Under
memory pressure, `Frame::release_gpu_caches` (wired to
Android low-memory) idles the device and drops evictable
caches safely; resources rebuild lazily.

The Widget Gallery's **Performance Lab** (96 registered
demos) runs reproducible scenarios — static primitives,
animation, text & paths, layers & effects, virtual list —
with capped element counts (100/1000/10000) and an
optional overlay showing backend, stage times, history
percentiles, memory/budget and a frame-time sparkline
with 60 Hz (16.7 ms) and 120 Hz (8.3 ms) budget lines.
Phase 06B makes layout incremental: a content-addressed
cache of measured layout skeletons (keyed by subtree
hash, available width and font generation; paint-only
changes reuse the measure, Custom-paint subtrees are
never cached), parsed-font and shaped-text caches in the
typography manager, structural reconciliation counters
(reused/updated/inserted/removed/replaced/reordered +
duplicate-key detection), and damage tracking against
the previous frame's bounds with effect margins.
Phase 06C makes rasterization retained: every frame is
planned Full, ReusePrevious or Partial. An identical frame
(same layout/paint hashes, font generation, pressed and
scroll state — Custom-paint scenes are excluded because
closures cannot be fingerprinted) reuses retained pixels
with zero executed commands on CPU and GPU. Changed frames
repaint only the damaged rectangles on CPU, and on GPU
present (which renders into a persistent target and copies
to the swapchain; swapchain contents are never assumed).
Backdrop-blur and transformed-clip scenes stay on the full
path. Filterless GPU layers are cached in a 32-entry
content-addressed retained-layer cache over pinned,
64px-bucketed pool targets sampled as sub-rectangles, and
backdrop snapshots are cleared before use so pooled texels
cannot leak between frames (GPU backdrop checksums are now
stable across runs). Diagnostics and the Performance Lab
report reused/executed commands, retained commands/bytes
and layer-cache hits/misses. Android Vulkan presentation
also now requests an identity pre-transform when offered:
the previous `ROTATE_90` current transform presented
frames sideways on physical Adreno hardware (found and
fixed during 06C device validation).
Phase 06D adds native GPU vector coverage: shared CPU
geometry preparation (flattening, stroke outlines as
packed edge buffers) feeds a compute shader that evaluates
winding coverage (NonZero/EvenOdd, sub-sampled AA) directly
into GPU mask images — no CPU mask rasterization or
readback on that route. `Frame::set_vector_raster_mode`
selects Hybrid (pre-06D behavior), Gpu (compute whenever
supported and within complexity limits) or Auto (default;
per-job choice calibrated on the bench — CPU scanline wins
for edge-heavy paths, GPU wins overhead for small ones);
fallbacks are counted, never silent. Diagnostics and the
Performance Lab (new Vector toggle) report mode, compute
capability, GPU/hybrid jobs, dispatches, edges and
geometry/coverage times. Verified on RADV and llvmpipe
(differential tests vs CPU within the existing tolerance)
and on physical Adreno 619 (compute jobs in the Lab's
Text & paths scenario). Tile binning was evaluated and
deferred: batched packed dispatches already bound overhead,
and the CPU edge-bucket scanline remains the economical
route for large edge counts.
Phase 06E completes the text-editing stack for real
multi-line editors: line-aware controller navigation
(up/down preserving scalar column, shift-extend variants,
`InsertNewline`), `MultilineTextGeometry` (cursor
positions, hit testing and per-line selection rects derived
from composed lines), canvas `draw_text` on `PaintSink`
(custom paints can now draw shaped text), and generalized
IME dispatch — commit/composing/selection/delete events
route through the focused text binding (`EditEvent::Ime*`,
optional `bind_text_snapshot`) instead of only reaching
`TextField`. The `editor-codigo` example app in
`kairux-ejemplos` is a working code editor on this stack
(windowed per-line shaping through the typography cache,
syntax highlighting, search, file open/save; validated on
desktop and on a physical Adreno 619 including IME typing).
`Frame::set_layout_cache_enabled(false)` restores the
full reference measure path for differential testing;
incremental and full renders are pixel- and hit-area-
identical across mutation sequences (tested).
Phase 06F makes backend selection adaptive: `Auto` (the
default) probes the device once at frame creation —
Vulkan on eligible hardware, never on software (llvmpipe),
CPU otherwise — records the reason in diagnostics, and
transitions permanently to CPU if a scene is GPU-rejected
(explicit `Gpu` stays strict). The scheduler gained a
public frame-interval setter for host refresh-rate pacing
and an opt-in periodic-tick mode for polling apps; pausing
releases GPU caches for background memory relief. The
`dashboard` example in `kairux-ejemplos` validates this
end-to-end (real /proc telemetry, pause/resume, Auto
selection recorded on a physical Adreno 619).
Phase 07A generalizes theming into design tokens:
`MaterialTheme` now carries a `DesignTokens` bundle
(spacing scale, shape radii, elevations, opacities,
motion durations, component metrics) with defaults that
reproduce the previous Material helper values exactly,
plus additive builders (`new`, `with_tokens`, `derived`
subtree themes, `with_accent` with luminance contrast,
`with_font_scale`). The `discord-client` example in
`kairux-ejemplos` is the permanent reference app for this
phase: server rail, channel sidebar, message history with
highlighted authors, member list, composer and appearance
settings (Discord dark/light and Kairux presets, accent,
font scale, spacing and radius) over the same widgets —
validated on desktop and on a physical Adreno 619.
Phase 07B adds a typed declarative style system on top of
the same tokens (no second theme system): `ComponentStyle`
partial values resolved field by field (defaults, theme
tokens, component style, variant — Primary/Secondary/
Ghost/Danger — visual state, explicit modifiers) for
`Button`, `Card`, `Checkbox`, `Switch`, `ListTile` and
`TextField`, plus control templates (slot-based visual
structures that never own identity, focus or bindings) and
an inheritable build-time theme context
(`BuildContext::theme/with_theme/with_derived_theme`,
`Runtime::set_theme`) with no global state. The
`discord-client` reference app was refactored onto these
primitives (ServerItem, ChannelItem, MessageItem,
MemberItem, MessageComposer, appearance settings with a
fourth minimalist preset, Canvas-drawn icons) and
re-validated on desktop and on a physical Adreno 619,
including local message sending and theme switching with
draft/channel state preservation. A layout fix measures
flex row children with their remaining width, so wrapped
text next to fixed siblings no longer overflows.
Phase 07C adds responsive layout on the same build
context: configurable `Breakpoints` (Material-3 window
size classes by default) and a `ViewportInfo` snapshot
(window size, density, orientation, system-bar insets,
virtual-keyboard state) available as
`BuildContext::viewport()`, with host plumbing
(`Runtime::set_window_insets`, keyboard rebuilds). The
`discord-client` reference app now builds once for
compact/medium/expanded distributions (channel chips,
sidebar, members panel) with channel, draft and scroll
state preserved across resizes and keyboard changes, a
composer that scrolls horizontally following the cursor
and stays pinned above the virtual keyboard, and
long-word wrapping verified end to end — validated on
desktop (PPM) and on a physical Adreno 619, including
the new Gallery *Responsive & Adaptive* screen.
Phase 07D adds typed navigation and overlays:
`Navigator<S, R>` (push/pop/replace/pop_to, typed results,
independent per-section stacks, no string routes, no
globals) and an `OverlayStack` composed through
`overlay_host` (Dialog, AlertDialog, ContextMenu,
PopupMenu, BottomSheet, Snackbar) over the existing view
tree — modal barriers block base hit-testing, focus is
trapped inside modal scopes and restored on close, and
placements adapt to the 07C viewport (centered dialogs,
bottom sheets, clamped anchored popups, keyboard-aware
bottom anchoring). Back/Escape resolve in order: IME,
registered back bindings (`BuildContext::bind_back`),
`Application::on_back`, then legacy focus clearing; the
Android host forwards system Back through the same path.
The `discord-client` reference app migrated its manual
screen flag onto the navigator (Appearance is a pushed
screen) and gained real local overlays: message context
menu, edit dialog, delete confirmation, member profiles,
channel actions (bottom sheet on compact, popup on
larger), and snackbars after send/edit/delete — validated
on desktop and on a physical Adreno 619, including modal
blocking of the send button behind a dialog and Back
priority (IME → snackbar → screen → exit).
Phase 07E adds reactive state and async services on the
existing state store (no second system): cloneable
`Signal<T>` handles claimed per widget key with
`BuildContext::signal`, `observe` subscriptions that live
exactly one applied build, `Subscription` RAII guards,
memoized `Computed<T>` derived values, and a thread-based
`TaskHub` (std workers only) delivering typed
`AsyncValue<T>` states (Idle/Loading/Success/Error/
Cancelled) into signals with stale-generation dropping
and cooperative cancellation. Results wake the host
without polling — Linux through a wake pipe selected
alongside X11, Android through a guarded JNI frame
request from the worker — and are applied on the UI
thread at tick/flush/dispatch boundaries; `frame_wait`
reports an immediate tick while completions are queued.
Typed app-scoped services resolve through
`BuildContext::service` (registered via
`Application::services`) with subtree shadowing via
`with_service`. Invalidation stays root-rebuild based
(the Runtime model), consolidated through the shared
pending slot. The Gallery gained a *Reactive State &
Services* screen, validated on a physical Adreno 619
(counter/derived, loading→ok delivery, cancellation,
error, shared service and navigation persistence).
Phase 07F adds declarative animations on the existing
scheduler: cloneable `AnimationController`s claimed per
widget key (`BuildContext::animation`) with
play/pause/resume/stop/reverse/reset/repeat/seek/cancel
over monotonic elapsed time (frame-rate independent;
suspension consumes no animation time), typed `Tween<T>`
interpolation (`Interpolate` for scalars, colors,
geometry and transforms), `Curve`s (Linear, EaseIn/Out/
InOut, CubicBezier, underdamped Spring) with `AnimationSpec`
presets from the motion tokens, and animated widgets
(`AnimatedContainer/Opacity/Size/Padding/Translation`)
that keep identity across rebuilds and retarget from the
current interpolated value without jumps. Navigation
transitions compose with `Navigator` records
(`take_transition`) through `AnimatedSwitcher`/
`transition_pair` (the incoming screen is live and on
top; the outgoing is a snapshot released on completion),
and `overlay_host_animated` animates dialog/sheet entry
and exit with the modal barrier kept above a closing
panel. While animations run the Runtime requests frames
through the scheduler and rests afterwards; paint-only
properties reuse the incremental layout cache. Validated
on desktop and on a physical Adreno 619 (property toggles,
manual play/reverse, scale+rotation custom paint,
navigation push/Back, animated dialog/bottom-sheet).
Phase 07G completes interaction and lays accessibility
foundations: real pointer tracking (hover enter/leave,
capture, cancellation; touch never invents hover) drives
automatic control states and typed native cursors
(X11 font cursors; Android pointer icons via hover
events), keyboard resolution is centralized in the
Runtime (Tab/Shift+Tab traversal, Enter/Space activation,
slider arrows, scoped typed shortcuts that never steal
characters from a focused text field, modal-depth
respect), and an accessibility semantics tree is
collected from the view tree at render (roles, labels,
values, bounds, checked/selected/expanded, actions)
with `Runtime::perform_semantics_action` executing
activate/toggle/focus/set-value/increment/decrement
through the same click, focus and setter paths as
pointer input. On Android the tree backs a framework
`AccessibilityNodeProvider` (virtual nodes over JNI,
validated with `uiautomator dump` on a physical device;
TalkBack was validated later, see the changelog) and
reduced motion is honored from theme tokens or the
host-reported preference (animations land on their final
state instantly). It also fixes the 07E dispatcher
regression. The Gallery gained an *Accessibility &
Interaction* screen (160 demos total).
Phase 07H.2 hardens UI construction and layout debugging:
`SafeArea` pads by the unconsumed window insets per side
(nested safe areas consume once; overlay-keyboard occlusion
adds at the bottom while resized hosts never shrink twice),
`LayoutBuilder` builds from measured local constraints in a
bounded two-pass build (about 2% steady-state overhead on a
minimal screen), `Wrap` packs greedy lines, `Stack` stack with
`Positioned` edge anchoring, `Flexible` adds loose/tight fit,
and `Container` gains exact dimensions. Per-node
`OverflowPolicy` (Visible/Clip/Allow) defines overflow
behavior, and a debug-only layout inspector
(`LayoutDebugConfig`, compiled out in release) paints hazard
stripes and collects `OverflowReport`s without touching
hit-testing or semantics; the phase also fixed a latent
layout-cache collision between `Column` and `Row`. The Gallery
Layout screen gained a diagnostics section (170 demos total);
validated on desktop (renders with the inspector on/off in
debug and release) and on a physical Adreno 619 (the demos and
the release toggle: the Android host ships in release, so
stripes themselves were verified on desktop renders).

Designs for incremental layout (06B), retained resources
(06C), native GPU vector rasterization (06D), typography/
CPU optimization (06E) and adaptive scheduling (06F) —
grounded in these measurements — live in
`docs/phase-06-designs.md`.

## Repository architecture

```text
lib/src/
├── lib.rs            # public facade (widgets, theme, text, …)
├── app.rs            # launch/run_app (--ppm + desktop host)
├── core/             # Color, View/Content, geometry, IDs
├── engine/           # Frame: Layout → DisplayList → CPU backend (painter/surface)
├── runtime/          # Application, AppConfig, Runtime, focus, scheduler
├── typography/       # parser, rasterizer, cache, FontManager
├── widgets/          # declarative builders + local state
├── material.rs       # MaterialTheme; scaffold in material/
├── editing/          # TextEditingController (platform-independent)
├── gallery/          # Widget Gallery (GalleryApp + registry)
├── live_layout.rs    # live-reloadable declarative layouts (+ inline/)
├── motion.rs, state.rs
└── assets/fonts/Roboto/   # shipped fonts (5 embedded)

platforms/
├── linux/            # X11 host (mod.rs, x11.rs, keyboard.rs) and wayland/
├── macos/            # AppKit host (mod.rs, objc.rs)
├── windows/          # Win32 host (mod.rs, win32.rs)
└── android/          # APK pipeline + IME host (probe/ diagnostics, host/)

tests/                # library integration: components, editing, focus, gallery, …
```

Outside this repo, as sibling repositories:

```text
../kairux-cli/        # CLI (kairux binary: new/build/run), templates/ and tests/
../kairux-ejemplos/   # proyecto-ejemplo, brasa-cine, panel-escolar, widget-gallery, pruebas/
../kairux-web/        # official website (Vue 3 + Vite): documentation and project generator
```

Dependency direction (declared in the modules): `core`
depends only on `typography` for style types; `engine`
consumes `core` and `typography`; `runtime` consumes
`engine`, `core`, `material` and `widgets`; platform hosts
enter via `#[path]` from `lib.rs` per `target_os` and only
translate events and present the `Frame`. The paint pipeline
is `Layout → Compositor → DisplayList → RenderBackend`: the
compositor emits backend-agnostic `DrawCommand`s (fills,
shadow, image, text, clips) without touching pixels —
hit-testing is registered separately in `Frame` — and the CPU
backend executes them with the existing algorithms;
`Frame::frame_stats()` measures the three phases. An
experimental Vulkan GPU backend (Cargo feature `vulkan`,
off by default, zero external crates — hand-written FFI
loaded at runtime) renders on real hardware: clears,
batched solid/gradient (linear, multi-stop premultiplied
and radial) rounded rects with hardware blending and
analytic (SDF) antialiasing, images through a bounded
GPU texture cache, text through a shelf-packed R8 glyph
atlas (CPU-rasterized masks uploaded once; gamma-correct
blending via a per-segment destination snapshot read as
an input attachment), vector paths through bounded cached
coverage masks (the shared CPU rasterizer's exact
semantics — fill rules, stroke outlines, one blend per
pixel) with per-fragment brush evaluation, and
transformed clips through the stencil attachment
(increment/decrement writers plus stencil-tested reader
variants of every pipeline), and — since Phase 05D —
offscreen layers on a bounded pool of GPU render
targets (nested layers, group opacity applied once,
all seven blend modes including snapshot-read advanced
blends for layer composites and path paints, separable
GPU Gaussian blur, drop shadows both as a layer filter
and as the legacy elevation `DrawShadow`, gradient and
path opacity masks, and region-scoped backdrop blur —
experimental, like the CPU path). Layer contents render
entirely on GPU (text and images included) with no
per-frame readback; layer/clip/blend semantics and
fractional densities match the CPU backend (verified
max channel error 1 on the evaluated scenes). On Linux
it can present natively via an Xlib swapchain (2 frames
in flight, no per-frame readback; readback stays
available on demand for `pixels()`/PPM). Since Phase
05E it also presents natively on Android through
`VK_KHR_android_surface` (the same backend, pipelines
and swapchain code as Linux Xlib — surface creation is
the only platform step), verified on a physical
Adreno 619 device (Android 13, 1080x2400): the Widget
Gallery runs on Vulkan including text, vector paths,
layers/blends/blur/shadows/masks, scrolling, Focus &
Input with IME text entry, and Home/relaunch surface
recreation. Select it on Android with
`kairux run android --backend gpu` (the CLI sets the
`debug.kairux.backend` system property; the host also
accepts `KAIRUX_BACKEND`) or programmatically with
`BackendPreference::Gpu`; the Android host compiles
the `vulkan` feature in but stays on CPU by default.
Vulkan validation layers (`VK_LAYER_KHRONOS_validation`
1.4.363, object/sync/descriptor/layout checks via a
`VK_EXT_debug_utils` messenger) run clean over the
05A-05D scenes on RADV and llvmpipe — fixing, among
others, a wrong vertex-format constant, missing
`INPUT_ATTACHMENT`/`SAMPLED` image usage (this also
fixed the llvmpipe input-attachment crash), an
unsupported depth format assumption (RADV reports no
D24S8 features; the backend now probes D24S8/D32F-S8/
D16S8 per device), a missing
TRANSFER_DST->SHADER_READ_ONLY barrier after backdrop
snapshots, leaked offscreen framebuffers, and a
`WAIT_BIT` timestamp read that blocked forever on
Adreno. GPU memory is budget-bounded with real
`VkMemoryRequirements` bytes: desktop caps
(256 MiB textures + 256 MiB masks + 256 MiB layer
pool) shrink to a mobile profile on Android
(64/64/96 MiB, 4 atlas pages).
`Frame::with_backend_preference(..., BackendPreference::Gpu)`
selects it strictly — scenes with unsupported operations
(more than 8 gradient stops, non-finite geometry,
layers deeper than 8 or beyond the CPU pixel cap, more
than 200 nested transformed clips) are rejected with an
explicit error. `Auto` can choose hardware Vulkan when enabled and eligible, with a CPU fallback.
Known limitations: backdrop blur under a transformed
clip is stencil-restricted on GPU where the CPU path
only honors the axis clip; physical rotation was not
exercised (device settings changes require explicit
authorization), so Android orientation handling is
verified at the current portrait orientation only;
Windows/macOS GPU execution remains unverified
(cross-compilation only).
Unsupported operations are always counted in the
diagnostics, never silently approximated. The CLI is
a separate repo (`../kairux-cli`, package `kairux-cli`) that
depends on `kairux` by git — so `cargo install --git` works
with no clones; in local development it is overridden with
`paths` in `~/.cargo/config.toml` — only for `live_layout`
(live patching in `run android`); the library does not depend
on the CLI. The examples (`../kairux-ejemplos`) and the
Android host/probe (`platforms/android/host|probe`) are loose
crates with their own `Cargo.lock`, built with
`--manifest-path`. The Android host is a separate crate
(`platforms/android/host`, cdylib `kairux_android_host`) whose
`build.rs` selects the application: the Widget Gallery by
default, or the project's `app.rs` when the pipeline defines
`KAIRUX_ANDROID_APP_RS`. The official website
(`../kairux-web`, Vue 3 + Vite, English by default with Latin
American Spanish secondary) is one more sibling repo: it
mirrors this documentation and its interactive generator
mirrors the `kairux new` rules (validations and
`kairux-cli/templates/` templates); it does not take part in
any other repo's build.

## Tests

```bash
cargo test            # this repo: library unit tests + integration (tests/)
cargo bench --bench pipeline_bench   # pipeline timings per resolution (median/p95)
cargo test --manifest-path ../kairux-cli/Cargo.toml   # the CLI, in its repo
# Examples (sibling repo) have no tests of their own: they must build
for app in proyecto-ejemplo brasa-cine panel-escolar pruebas widget-gallery; do
  cargo check --manifest-path "../kairux-ejemplos/$app/Cargo.toml" || exit 1
done
```

- `tests/gallery.rs` compares the expected inventory with
  `GALLERY_REGISTRY` and navigates/renders every category: it
  is the net that stops a new widget shipping without a demo.
- `tests/typography/` exercises the typography engine
  (including a visual test) and can also run on the physical
  phone following
  [the Android guide](platforms/android/README.md#testing-on-the-physical-phone).
- By policy (`AGENTS.md`), mobile tests run **only on physical
  devices** (never emulators): `adb devices -l`, explicit
  serial, APK installed via ADB and real captures/logcat. With
  no connected or authorized device, the blockage is documented;
  an emulator is never an alternative.

## Current limitations

- **iOS:** no host; only the platform name in the CLI.
- **Desktop:** only the current platform's host (no
  cross-compilation from the CLI). Windows translates
  keyboard/clipboard/resize in source but physical acceptance
  is pending; macOS remains a fixed-size pointer-only host.
- **Android:** the host passes pointer IDs to the runtime. Insets
  still come from the `NativeActivity` content rectangle. The
  packaging pipeline uses Cargo, aapt2, zipalign, d8 and apksigner.
- **Accessibility and editing:** screen-reader exposure
  exists on Android (validated with TalkBack on a physical
  device) but not yet on
  Linux (AT-SPI deferred), Windows or macOS; editing is grapheme-cluster aware (UAX #29);
  form validation is the app's job.
- **Fonts:** only Roboto with 5 embedded variants by default;
  the repo's other `.ttf` files are not auto-embedded.
- **Navigation and persistence:** navigation, overlays and
  Back handling are built in (Phase 07D); persistence is the
  app's job.
- **Scrolling and layout debugging:** `ScrollView` supports both
  axes, nested scroll chaining and configurable physics. The
  layout inspector is available in debug builds.

## License

Kairux is dual-licensed under the **MIT License** or the
**Apache License 2.0**, at your option (`MIT OR Apache-2.0` in
`Cargo.toml`): see [`LICENSE-MIT`](LICENSE-MIT) and
[`LICENSE-APACHE`](LICENSE-APACHE) at the repo root.
