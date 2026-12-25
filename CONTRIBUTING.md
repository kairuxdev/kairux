# Contributing

Kairux is an independent, zero-runtime-dependency Rust
framework. Contributions are accepted as focused,
evidence-backed changes that keep that property intact.

## Non-negotiable rules

- **Zero external crate dependencies** in the framework
  core. Official specifications, Unicode/OpenType data,
  Rust std, architecture intrinsics and native OS APIs are
  permitted; replacement engines (HarfBuzz, FreeType, Skia,
  wgpu, …) are not.
- **One implementation per responsibility**: one Runtime,
  one StateStore, one layout engine, one compositor, one
  authoritative visual tree. Reuse existing subsystems
  before adding abstractions.
- **English First** for all repository artifacts: source
  comments, docs, commit messages, test names. UI strings
  follow each application's existing language. Owner-facing
  implementation reports may be in Spanish.
- **Rust 1.88 MSRV**: code must compile and pass tests on
  1.88 (the `msrv` CI job) and on the pinned primary
  toolchain in `rust-toolchain.toml` (1.100.1). Explicit
  `cargo +1.88 …` commands override the pin locally.
- **Zero warnings**: `cargo clippy --workspace
  --all-targets -- -D warnings` (default and `--features
  vulkan`) and `cargo fmt --all -- --check` must pass.
  Scoped lint exceptions need a justification comment at
  the item; no global allows to hide problems.

## Workflow

Development proceeds in stages with explicit objectives
(see `docs/ROADMAP.md`; finished milestones are recorded in
`docs/modernization/roadmap.md`). Work one
milestone at a time; do not start the next increment
unprompted. Audit before modifying a subsystem, fix root
causes at the contract level, and validate by risk:
focused checks during implementation, full suites at
milestone boundaries, immediately for unsafe/FFI/memory/
synchronization changes.

Every new widget or visual capability needs a Widget
Gallery demonstration (`lib/src/gallery/`), automated
tests, and physical Android validation when the device is
available (emulators are forbidden by project policy — see
`AGENTS.md`).

GPU tests must never be reported as passed when they were
skipped: run with `KAIRUX_STRICT_GPU=1` to require actual
Vulkan execution. Skipped tests are reported as SKIP.

## Before opening a pull request

1. `cargo test --workspace --all-targets`
2. `cargo +1.88 test --lib` (MSRV spot check; CI runs the
   full MSRV suite)
3. `cargo clippy --workspace --all-targets -- -D warnings`
   and with `--features vulkan`
4. `cargo fmt --all -- --check`
5. `python3 scripts/check_bench_checksums.py` when
   rendering output changed (regenerate expectations only
   for intentional, reviewed contract changes)

Never push, tag or publish without explicit maintainer
authorization. Preserve unrelated work in progress.
