# Platform & Accessibility Architecture (M10.0)

Status classifications: **Implemented** (code complete on the
declared contract), **Incomplete** (partial/stub), **Cross-compiled**
(compiles for the target, never executed there), **Physically
validated** (executed on real hardware with evidence),
**Deferred** (decidedly not started). Compilation never implies
physical validation.

## 1. Platform inventory

### Linux (X11 host, `platforms/linux/`)

| Capability | Status | Evidence |
|---|---|---|
| Window + event loop (X11) | Implemented; exercised on the dev machine | `platforms/linux/mod.rs` `run()` |
| Native Vulkan presentation | Implemented (swapchain path, CPU-copy fallback) | `presents_natively()` branches in the host loop |
| Input (pointer/keyboard/wheel/resize/focus) | Implemented | `x11.rs`, `keyboard.rs` |
| Keyboard translation | Implemented (pure, unit-tested) | `keyboard.rs` |
| Committed text via XIM | Implemented, commit-only (`XIMPreeditNothing`) | `keyboard.rs` module doc; TYP-12 |
| IME preedit / candidate spot | **Incomplete** (no spot geometry/preedit) | TYP-12 |
| Clipboard provider | Implemented (M10.2): X11 CLIPBOARD owner serving TARGETS/UTF8_STRING/STRING in the event loop; bounded conversion with stashed-event replay | `platforms/linux/clipboard.rs` (live round-trip test on a real X server) |
| System appearance | Incomplete (no host reporting found) | — |
| Accessibility bridge (AT-SPI) | Deferred by design (A11Y-02) | internal semantics only |
| Wayland native host | Implemented; exercised in isolated niri (scale 1.5 and 2) and GNOME 51 (scale 1) sessions: CPU and Vulkan presentation, resize, wheel, keyboard and repeat, clipboard both ways, composition, compositor loss. Touch, touchpads, several monitors and other compositors are not validated; no client-side title bar, so GNOME falls back to X11; no drag and drop | `platforms/linux/wayland/` |
| Fractional density | Implemented via host scale parameter | `run(runtime, scale)` |

### Windows (Win32 host, `platforms/windows/`)

M10.1 status: physical acceptance remains **pending** (no Windows
hardware or MSVC toolchain in the validation environment; see the
M10.1 note in `platforms/windows/README.md`). GNU/gnullvm
compile-checks and the pure `windows_input` unit tests pass;
the GDI mirror presentation (`StretchDIBits` from the CPU-readable
buffer) is the existing path and is distinct from the Linux
Vulkan/Xlib native swapchain path — offscreen no-readback bench
timings are not native-presentation measurements. A Windows
swapchain is future source-level work, not part of M10.1.

| Capability | Status | Evidence |
|---|---|---|
| Window + message loop, GDI `StretchDIBits` presentation | Implemented; **cross-compiled (GNU), not physically validated** | `mod.rs`; no MSVC target installed locally |
| Keyboard (incl. AltGr, dead keys, repeat) | Implemented (WIN-01), pure translation tested on Linux | `input.rs`, `mod.rs` WM_KEYDOWN/WM_CHAR |
| Committed text | Implemented via `WM_CHAR` only; `WM_UNICHAR`/`WM_DEADCHAR` absorbed by design | `mod.rs:154-158` |
| IME committed text | Implemented narrowly (`GCS_RESULTSTR` only) | `ime_result_text` |
| IME preedit / candidate positioning | **Incomplete** — do not claim full IME support | no composition-event dispatch |
| Clipboard (`CF_UNICODETEXT`) | Implemented (`WinClipboard` + `ClipboardService`), surrogate-safe truncation | `mod.rs:266+` |
| Unicode handling | Implemented (UTF-16 decode, surrogate pair state across `WM_CHAR`) | `input.rs` |
| DPI / resize / focus | Implemented in code | `scaled_extent`, `WM_SETFOCUS`/`WM_KILLFOCUS` |
| Native swapchain presentation | Incomplete: host presents the RGB mirror via GDI | `mod.rs` doc header |
| Window-property bitmap lifetime (PLA-02) | Deferred with justification (ordering) | findings PLA-02 |

Minimum for reliable native Windows acceptance: physical run of
the Gallery/dashboard on Windows (MSVC or GNU), keyboard/IME/clipboard
checklist (emoji via `WM_UNICHAR` absorption is the known-unknown),
DPI/resize/focus pass, then defect-only fixes. No new host code is
expected before that evidence.

### Android (JNI host, `platforms/android/host/`)

| Capability | Status | Evidence |
|---|---|---|
| Activity + native surface, CPU/Vulkan selectable | Implemented; partially physically validated in earlier increments | `activity.rs`, backend override |
| Rotation / WSI recreation / SafeArea insets | Implemented (M07.3.1); rotation with Dialog/Select/IME reopening still pending physical acceptance | `activity.rs` insets reporting |
| IME bridge (commit/composing/selection) | Implemented; cursor geometry gap remains (TYP-10), composing visibility gap (TYP-11) | `ImeBridge.java`, `ImeConnection.java` |
| Native Back | Implemented legacy path (`onBackPressed` → single `nativeBackPressed`) | `ImeActivity.java:135-151` |
| Predictive Back | **Deferred** (no `OnBackPressedCallback` progress) | comment at `ImeActivity.java:135` |
| System appearance (dark uiMode) | Implemented (host-reported) | `nativeReportSystemDark` |
| Clipboard provider | Implemented (M10.2): `ClipboardService` over the activity ClipboardManager via `ImeActivity` JNI methods (main-thread hop, bounded); **physical device validation pending** | `jni_bridge.rs` AndroidClipboard; cross-compiled `aarch64-linux-android` + javac clean |
| Accessibility (TalkBack) | Bridge implemented (`AccessibilityNodeProvider`); validated with TalkBack on a device (A11Y-01) | `SemanticsBridge.java`, `src/semantics.rs` |
| Manifest security contracts | Implemented in host manifest (no-title-bar theme, extraction rules) | `platforms/android/` |

No APK was installed or replaced for M10.0, and the CLI repository
was not modified. Physical Android acceptance requires the owner's
device and assistance; emulators remain forbidden.

### macOS (AppKit host, `platforms/macos/`)

| Capability | Status | Evidence |
|---|---|---|
| Window + `NSImageView` bitmap presentation | Implemented minimally (CPU mirror copy) | `mod.rs` `present()` |
| Pointer (mouse down/up only) | Incomplete | event loop kind filter |
| Keyboard / text input | **Absent** | no key handling in `mod.rs` |
| Resize / Retina density negotiation | Incomplete (fixed initial size) | `run()` size from construction |
| Clipboard | Absent | no pasteboard code |
| Accessibility | Absent | no AX code |
| Objective-C FFI ownership | Implemented with PLA-03 alloc-leak fix (M06.9A) | `Object::own_init` |
| Compilation | Cross-compiled by CI (`cargo check` on macos-latest) | `.github/workflows/ci.yml` |
| Physical validation | **None possible** (no hardware available) | — |

macOS is source-available and compile-checked only. It must not be
described as production-ready.

## 2. Shared platform contracts (existing, reused)

One Runtime `Event` contract serves every host; hosts only
translate. No duplicate input systems exist or are needed:

- Pointer/gesture: `PointerDown/Up/Move/Cancel`, `Hover`, `PointerLeave`, `Scroll`, `Resize`, `FocusRequested`.
- Keyboard/text: `Key { chord }`, `TextInput` (via hosts' committed-text paths), `EditCommand`.
- IME: `ImeCommitText`, `ImeSetComposing`, `ImeSetComposingRegion`, `ImeFinishComposing`, `ImeCancelComposing`, `ImeSetSelection`, `ImeDeleteSurrounding(+CodePoints)`, `ImeEditorAction`. The contract is richer than the hosts: Windows feeds commit only, Linux commit only, Android feeds composing/selection with the TYP-10/11 gaps.
- Clipboard: core `ClipboardService`/`Clipboard` trait used centrally (Ctrl+C/X/V); providers now exist on Windows, Linux (X11) and Android (physical validation pending on Android/Windows).
- Lifecycle: `Suspended`/`Resumed`/`CloseRequested` events; window insets (`WindowInsets` → SafeArea) reported by Android.
- Preferences: system appearance (`set_system_appearance`) and reduced motion (single Runtime predicate: explicit override > theme token, M08.2).
- Back: Runtime precedence IME → overlay → Navigator → `on_back` (M08); Android legacy Back enters the same path.
- Accessibility actions: `SemanticsAction` (Activate/Focus/Toggle/SetValue/Increment/Decrement/ScrollTo/ScrollForward/ScrollBackward).

Minimum new contract work identified: **none functional**.
Missing pieces are host *providers/feeders* (Linux/Android
clipboard, Windows/Linux IME preedit+spot, macOS keyboard),
not new events.

## 3. Accessibility architecture

Authoritative source: the applied semantics tree
(`lib/src/core/semantics.rs`, `lib/src/widgets/semantics.rs`) —
16 roles, values and ranges, action bitsets, focus/overlay/transform joins
(M09.2 inspector proves the joins). There is no second semantic
tree and none should be introduced; native bridges consume this
one.

| Area | Status |
|---|---|
| Hierarchy | Implemented: `parent` links each node to its closest collected ancestor; scroll containers with overflow add a `ScrollArea` node |
| Names | Declared label, else read from content for controls, dialogs and live nodes; absorbed text is flagged `merged` |
| Identity | Keyed by widget key or parent + role + label; virtual rows are keyed by item, so ids survive scrolling |
| Roles/actions | Implemented; `ScrollTo` moves every ancestor container |
| Off-screen content | Collected only while `Runtime::set_accessibility_active(true)` (hosts call it), with `visible_bounds: None` |
| Focus | Implemented (destinations, focus actions, inspector joins) |
| Text editing/selection | Implemented in core; bridge-dependent on host (Android provider exists) |
| Disabled state | Implemented in semantics/widgets |
| Live nodes | Implemented (`SemanticsDesc::live`); snackbars are polite by default |
| Modal ownership | Implemented: nodes outside the top modal are flagged `blocked` and refuse actions |
| Transformed bounds | Implemented (presented AABB; inspector-verified) |
| Offstage route exclusion | Implemented via Navigator wiring (M08) |

Bridges: Android TalkBack bridge implemented (hierarchy, stable ids,
accessibility focus, change events, explore-by-touch), validated with
TalkBack on a device (A11Y-01). Android cannot draw its
focus rectangle because `NativeActivity` owns the window surface, so the
engine draws it (`Runtime::set_accessibility_focus`). Linux AT-SPI absent by design (A11Y-02).
Windows UI Automation absent. macOS AX absent. Any bridge must
project the existing tree (the Android provider is the reference
shape) and must skip `blocked` and `merged` nodes.

## 4. International text: input vs typography

Input integration (hosts): committed text reaches the Runtime on
all desktop/Android hosts; composing/preedit exists in the Event
contract and partially in Android, absent in Windows/Linux feeds;
candidate-window positioning exists nowhere (TYP-10/11/12).

Typography engine (`lib/src/typography/`): GSUB ligature subset
and pair kerning (partial shaping, TYP-02), UAX #29 graphemes
(TYP-04 fixed), UAX #14 line-break subset (TYP-05 partial),
ordered cross-font fallback + `.notdef` (TYP-01/21 fixed),
Unicode 15 tables. By-design limits: no bidi/RTL (TYP-06),
glyf-only fonts — no CFF/TTC/variable (TYP-13), hinting off by
default (TYP-16). Color emoji, Arabic joining forms and Indic
reordering are **not** implemented typography features; they must
not be claimed from input-side work. M10 must sequence these as
separate increments driven by real application requirements, not
one bundle.

## 5. Physical acceptance matrix

Legend: ✅ validated with evidence · 🟡 implemented, pending
physical pass · ⛔ blocked (hardware/authorization) · — deferred.
Hardware today: Linux dev machine available (Ryzen 5 7520U);
Android: owner device only, with assistance, never emulator;
Windows: no hardware/MSVC absent; macOS: no hardware.

| Check | Linux X11 | Windows | Android | macOS |
|---|---|---|---|---|
| Launch + native render | ✅ dev machine | 🟡 cross-compiled | 🟡 partial (earlier increments) | ⛔ compile-only |
| Input (pointer/keyboard) | ✅ | 🟡 WIN-01 code-complete | 🟡 (touch paths exercised historically) | ⛔ mouse-only stub |
| Text editing (incl. multiline) | 🟡 commit-only IME | 🟡 commit-only IME | 🟡 TYP-10/11 gaps | ⛔ absent |
| Clipboard | 🟡 implemented (M10.2), live round-trip on dev X server | 🟡 implemented, pending physical | 🟡 implemented (M10.2), pending physical device | ⛔ absent |
| Focus traversal | ✅ | 🟡 | 🟡 | ⛔ |
| Navigation + Back | ✅ | 🟡 | 🟡 predictive Back deferred | ⛔ |
| Overlays (Dialog/Select/Toast) | ✅ | 🟡 | 🟡 rotation reopening pending | ⛔ |
| Scrolling / gestures | ✅ | 🟡 | 🟡 swipe-back touch pending | ⛔ |
| Resize / orientation / density | 🟡 fractional via scale | 🟡 DPI code-only | 🟡 M07.3.1 done, combos pending | ⛔ fixed size |
| System preferences (dark/reduced motion) | 🟡 reduced-motion core | 🟡 core | 🟡 dark reported | ⛔ |
| Accessibility | — AT-SPI deferred | — UIA absent | ✅ TalkBack bridge | — AX absent |
| Closure/lifecycle | ✅ | 🟡 | 🟡 | 🟡 stub loop exit |

Owner-assisted procedures (existing apps only, no new apps):
Linux — run Gallery/dashboard desktop builds, type incl. dead
keys/emoji, Tab traversal, resize across the responsive fixtures.
Windows — build with MSVC toolchain on the owner's machine, run
the same checklist plus clipboard round-trip and IME commit with a
CJK IME, AltGr-under-layouts, and emoji entry (`WM_UNICHAR` check).
Android — install via the documented scaffold with assistance,
rotate with Dialog/Select/IME open, pull the IME up, swipe-back
the gallery routes, TalkBack traversal if the service can be
enabled with authorization. macOS — needs hardware first; until
then compile-only status stands.

## 6. Canonical M10 increments (smallest coherent order)

1. **M10.1 — Windows physical acceptance** (owner-assisted):
   execute the matrix on Windows, fix only demonstrated defects,
   verify the MSVC target. No new feature code beforehand.
2. **M10.2 — Android acceptance completion + clipboard providers**:
   rotation/IME/swipe physical passes, predictive-Back decision,
   and `ClipboardService` providers for Android/Linux hosts
   (provider/feeders only, contract already exists).
3. **M10.3 — macOS host completion or explicit minimal declaration**:
   keyboard/resize/clipboard, or document the minimal supported
   subset honestly. Requires hardware for acceptance.
4. **M10.4 — Accessibility bridges**: A11Y-03 hierarchy/events
   decision first, then AT-SPI (Linux) and UIA (Windows) projectors
   of the existing tree. A11Y-03 and TalkBack validation (A11Y-01)
   are done; the AT-SPI and UIA projectors remain.
5. **M10.5 — International input completion**: IME preedit +
   candidate positioning feeds (Windows/Linux), Android cursor
   geometry (TYP-10). Typography bidi/shaping (TYP-06/TYP-02)
   remains a separate, requirement-led research line.

The Wayland native host exists (see the Linux table); a client-side
title bar for GNOME and physical touch validation remain.
API-30 adapter retirement stays gated on examples-migration
authorization.
