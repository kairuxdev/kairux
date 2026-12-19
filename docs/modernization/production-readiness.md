# Production Readiness — Assessment & Hardening Plan

Status: assessment (2026-12-19). Baseline: `c5cf6b5` plus
the IMP-0 distribution commits. Classification tags:
READY, PARTIAL, GAP, BLOCKED.

## 1. What already meets a production bar

- **Verified green baseline:** 1379 workspace tests pass
  (1376 + 3 new hardening tests), clippy `-D warnings`
  (default + Vulkan), rustfmt, rustdoc, MSRV 1.88
  (host + windows-gnu + both Apple arches), Android
  host crate. CI runs all of it on every push, plus
  bench checksum gates and a headless X11 clipboard
  gate.
- **Zero external production dependencies** in the
  core (only the owned `kairux-macros`). The supply
  chain attack surface is essentially the toolchain
  and system libraries (X11, Vulkan loader, libc).
- **Security posture documented** (`SECURITY.md`):
  private reporting channel, hardening inventory
  (bounds-checked own font parser with byte/count
  budgets, adversarial mutation tests, clipboard size
  bounds, diagnostics redaction, SHA-pinned CI actions,
  least-privilege workflow permissions).
- **Panic containment at FFI boundaries:** Android JNI
  entry points and input callbacks are `catch_unwind`-
  guarded; headless/deterministic rendering has
  reproducible checksum gates in CI.
- **Diagnostics exist for production support:** runtime
  snapshots, frame history, perf counters, GPU info —
  enough to triage field reports without a debugger.

## 2. Gaps to close, ordered by risk

### P0 — Distribution integrity (IMP-0 follow-through)

- The CLI **0.0.4 GitHub Release workflow succeeded**
  (precompiled binaries for 6 targets published under
  the v0.0.4 tag), but the CLI **CI was red** until the
  framework-contract checkout ref was advanced to the
  0.0.4 metadata commit; now green on Linux/macOS/
  Windows. Lesson: release metadata moves must update
  every pin site atomically.
- crates.io publication is **not yet possible end to
  end**: `cargo package` needs `kairux-macros` with a
  version requirement (declared) and resolution
  against the live index (unavailable offline here;
  macros must publish first). Publish order when
  authorized: `kairux-macros 0.0.4`, then `kairux 0.0.4`.

### P0 — Untrusted-input hardening beyond fonts

- The own TTF/OpenType parser now has a deterministic
  mutation smoke in CI (4000 mutated seeds, never
  panics). Next highest-value targets by surface:
  live-layout text patches, Grammar/layout inputs from
  files, and clipboard contents at the host boundary
  (already size-bounded; add mutation coverage).
- Continuous fuzzing beyond CI smoke (libFuzzer/
  cargo-fuzz when network/toolchain policy allows a
  dev-only dependency; never in the production graph).

### P1 — Observability for shipped apps

- No structured logging facade: hosts use ad hoc
  `log_info`/`eprintln!`. Production apps need an
  opt-in, level-filtered diagnostics sink that never
  leaks user text (extend the existing snapshot
  redaction rules to every emission site).
- No crash-report helper: document (or provide a
  minimal `std::panic::set_hook` recipe) so embedders
  can capture panics with the diagnostics snapshot
  attached.

### P1 — Platform verification debt

- Windows and macOS: implemented and cross-compiled,
  **never executed natively in this environment**.
  Production claims must stay scoped to Linux +
  Android until IMP-6 hardware runs exist. The
  confirmed macOS pointer double-conversion (KCP.01D
  §6) must be fixed in IMP-6 before any macOS claim.
- Android multi-window/split-screen unvalidated.
- Physical pointer (finger) acceptance on landscape
  drag-down remains PARTIAL (ADB anomaly).

### P2 — Release engineering

- Signed artifacts: CLI binaries ship with sha256
  sidecars; framework has no signed release artifacts
  (git tags are the anchor). Consider cosign/minisign
  for the CLI archives when the next release is cut.
- SBOM: trivial today (two crates, both owned) —
  generate from `cargo metadata` at release time so
  the record exists if dependencies ever change.
- Reproducibility: bench checksums already gate pixel
  determinism; add a documented `SOURCE_DATE_EPOCH`
  build check for the release profile.

### P2 — API stability & support policy

- Pre-1.0 semver is declared, but there is no written
  support window (which 0.0.x lines receive fixes) and
  no deprecation policy for the `window.rc` preference
  surface. Write both before 0.1.
- MSRV cadence: 1.88 is pinned and CI-verified; decide
  the bump policy (annual? tied to distro LTS?) in the
  same document.

## 3. Recommended sequence

1. **Close IMP-0:** confirm the CLI 0.0.4 release
   assets are the ones users should install; repin web
   docs to 0.0.4 (done in the contract commit).
2. **P0 hardening tranche:** mutation coverage for
   live-layout/clipboard inputs; publish macros+kairux
   to crates.io when authorized.
3. **P1 observability tranche:** structured diagnostics
   sink + panic-hook recipe, with redaction tests.
4. **IMP-1/IMP-2** per the improvement roadmap.
5. Reassess before any 0.1.0 claim: Windows/macOS
   native runs (IMP-6) are prerequisites, not options.
