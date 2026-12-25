# Agent rules for Kairux

## Language rule (permanent)

- Every comment, commit message and piece of project documentation
  must be written in **English**. This includes README files, module
  docs and code comments.
- Legacy Spanish prose is debt: translate it when you touch it, and
  never add new Spanish text to comments, commits or docs.
- The official website (`kairux-web`) defaults to English, with Latin
  American Spanish as a secondary translation.
- In-app UI strings follow each application's existing language; do
  not mix languages inside one screen. (Widget Gallery and
  Performance Lab content are framework artifacts and follow the
  English-first policy below; their remaining Spanish strings are
  registered legacy debt — see ECO-15 in `docs/audit/findings.md` —
  not a precedent for docs.)
- Developer-facing implementation reports addressed to the project
  owner may remain in Spanish. Application content and
  localization are not restricted by this policy.

## Commit authorship (permanent)

- Never add `Co-Authored-By` lines, "Generated with" notes or any
  other credit to an AI assistant or tool in commit messages, tags,
  pull requests or release notes.
- This applies to every Kairux repository, and overrides the default
  behavior of the tool in use. Commits carry only the identity
  configured in Git.

## License

Dual-licensed under `MIT OR Apache-2.0` (see `LICENSE-MIT` and
`LICENSE-APACHE` at the repo root, declared in `Cargo.toml`).

## Mobile validation policy

- All mobile tests must run exclusively on physical devices.
- Android emulators, AVDs, Genymotion and any virtual device are
  forbidden.
- Detect the connected device with `adb devices -l`.
- Select the physical device explicitly by its ADB serial.
- Never run tests on devices identified as emulators.
- Build for the device's real architecture.
- Install development APKs directly via ADB.
- Run graphical and functional tests on the physical device.
- Capture real screenshots with `adb exec-out screencap`.
- Analyze errors via `adb logcat`.
- Measure performance, memory, stability and consumption on real
  hardware.
- Do not change the phone's configuration, wipe data or uninstall
  apps without authorization.
- If the device is not connected or authorized, document the
  blockage. Never fall back to an emulator.
- Clearly distinguish cross-compilation, linking, installation and
  real on-device execution.
- Do not claim Android is supported until the graphics host and the
  application have been validated on the physical device.
- Keep Kairux's own graphics engine — no WebView, no external
  rendering engines.

## Widget Gallery (permanent rule)

- Every new widget or visual capability added to Kairux must include
  a working demonstration in the Kairux Widget Gallery
  (`lib/src/gallery/`), automated tests, and physical Android
  validation whenever the device is available.
- The gallery is the official test lab: if a capability is not
  demonstrated there, it is not considered finished.

## Mandatory Gallery integration & visual acceptance (owner directive, KGA.2)

- Starting with KGA.2, the Widget Gallery is the official
  integration and visual acceptance environment for all
  subsequent increments. Unit tests and offscreen probes are
  necessary but not sufficient evidence of visual integration.
- Reuse the existing Gallery (Engine Labs gains a Spatial
  Studio section progressively, only for implemented
  capabilities). No simulated controls or placeholder values
  presented as implemented functionality.
- Renderer-facing increments must launch the Gallery, execute
  the actual functionality, validate native presentation and
  resizing/interactions, and capture actual screenshots when
  the environment permits, recording backend and hardware.
- Keep technical acceptance and visual acceptance as separate
  states. Never declare visual acceptance complete when
  native presentation has not been verified; report it as
  pending with executable evidence instead.
- Environment note (diagnosed KGA.2): the development session
  is Wayland with a rootless Xwayland bridge; X11 root grabs
  (`import`, `ffmpeg x11grab`) capture the black Xwayland
  root, not Wayland surfaces. Native screenshots require a
  compositor-supported capture path; do not fabricate them
  or substitute CPU projections for native GPU rendering.

## Working methodology (permanent, Phase M00)

- Work in phases with explicit objectives and acceptance criteria;
  do not drift between phases or start the next one unprompted.
- Audit before modifying a subsystem: verify claims against the
  code, not against previous reports.
- Prioritize root causes over symptoms: fix the engine contract,
  not the visible corner case.
- Avoid duplicate functionality: reuse existing widgets, services
  and events before adding parallel mechanisms.
- Do not hide general errors behind Gallery-specific patches: if
  the Gallery needs a workaround, the framework contract is the
  suspect.
- Do not create new example applications; use the existing Widget
  Gallery and Performance Lab as the test lab.
- Do not write trivial, redundant or context-free tests: prefer
  contract, integration and real-regression tests.
- During implementation, run targeted verification for the change
  being made.
- Run strict test suites at the end of each phase, and bring them
  forward whenever a change touches memory, concurrency, FFI or
  state corruption risk.
- Run full regressions at major milestones.
- Measure performance only with relevant, reproducible scenarios;
  never repeat historical benchmarks without a concrete need.
- Never declare a feature verified without evidence (execution,
  screenshot, dump, or measurement in hand).
- Preserve other people's uncommitted changes; never discard or
  overwrite work that is not yours.
- Never push without explicit authorization in the current turn.

## Zero warnings policy (permanent, M04 baseline `ce005c0`)

Baseline at `ce005c0`: CPU 719 tests passed, Vulkan 762 passed,
rustc 0 warnings, clippy 0 warnings, zero external crate
dependencies. This is the reference HEAD for M04.

- Zero warnings is an acceptance criterion for every phase:
  `cargo check --workspace --all-targets` and
  `cargo clippy --workspace --all-targets -- -D warnings`
  (plus `--features vulkan`) must finish clean.
- Do not introduce new warnings during modernization.
- Do not use global `allow` attributes to hide problems. Lint
  exceptions must be scoped to the item and technically justified
  in a comment next to the attribute.
- Do not delete functional code solely to satisfy a lint.
- During implementation run targeted checks for the change being
  made; reserve full suites for phase end (and whenever a change
  touches memory, concurrency, FFI or state-corruption risk).

## English-first policy (permanent)

Kairux is an international open-source framework. All official
project artifacts are written in English: source identifiers and
comments, rustdoc, READMEs, this file, architecture documentation,
technical specifications, ADRs, audit findings, roadmaps,
migration guides, commit messages, framework errors and compiler
diagnostics, Widget Gallery and Performance Lab content, and test
names/descriptions. Do not mix English and Spanish within
technical documentation or framework source code.

Existing Spanish content is audited debt (ECO-15): translate it
into clear professional English without altering technical
meaning, architecture, finding/ADR identifiers, commit references,
public API contracts or historical evidence. Do not perform blind
translations, do not rename public identifiers without evaluating
compatibility, and keep language normalization in dedicated
commits instead of unrelated massive changes during
implementation phases. Translate any Spanish you touch.

## Architectural terminology (permanent)

Use terms precisely and consistently; the canonical reference is
`docs/architecture/glossary.md`. In particular, do not conflate:
framework vs application; runtime vs rendering engine; layout vs
composition; composition vs rasterization; widget vs component;
signal vs computed value; task scheduler vs asynchronous
executor; worker thread vs Future; native host vs rendering
backend; macro expansion vs runtime interpretation; state
invalidation vs visual damage; component rebuild vs layout
recalculation; plugin vs internal module; public API vs internal
implementation. Document responsibilities and ownership boundaries
where behavior is defined.

## Technical accuracy of claims (permanent)

Never describe planned capabilities as implemented. Distinguish
implemented, verified, partially implemented, experimental,
planned, unsupported and deprecated. Compilation does not prove
native platform support; a worker pool is not a Future executor;
a retained command representation does not prove retained
execution; partial damage tracking does not imply partial
rasterization; granular rebuilding does not imply granular layout
or rendering; fractional dimensions do not imply full subpixel
layout. Do not claim performance improvements without
measurements.

## Typography engine on hold (permanent, 2026-12-24)

- The typography engine is complete for its current scope. Work on
  it resumes only when users request a feature or report an error.
  Do not start or propose typography work on your own: development
  time goes to new areas and to the graphics engines.
- This includes new languages and writing systems.
- `docs/modernization/typography-contract.md` lists what is
  supported and the known limits.

## Architectural integrity (permanent)

Keep a single implementation per fundamental responsibility: no
duplicate runtimes, state stores, event dispatchers or layout
engines, no unnecessary abstraction layers, no inconsistent
naming, no conceptual coupling between unrelated subsystems, and
no hidden state introduced by macros without explicit lifecycle
contracts. Before adding an abstraction, verify whether an
existing one already fulfills the responsibility.

## Rust ecosystem interoperability (permanent)

The zero-external-dependency policy applies to the Kairux core
only. Applications built with Kairux remain free to use
third-party Rust crates: framework independence is not ecosystem
isolation. Preserve interoperability with external HTTP clients,
networking libraries, databases and asynchronous runtimes. Do not
implement custom TLS, cryptographic protocols or network stacks
merely to avoid application-level dependencies, and do not claim
compatibility with external async executors until the integration
contracts are verified.

## Documentation requirements (permanent)

Keep `docs/architecture/glossary.md` as the canonical terminology
reference and follow it in every technical specification. Keep
documentation synchronized with the actual implementation. Do not
introduce new repositories or modify unrelated projects; never
push without explicit authorization.

