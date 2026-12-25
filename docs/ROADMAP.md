# Kairux development route

Status: proposed on 2026-12-24, owner review pending. This is the one
document that says what comes next. `modernization/roadmap.md` keeps
the record of finished work, and `audit/findings.md` the state of each
finding.

## Rules of the route

- One stage at a time, in order. A stage ends when its exit criteria
  are met with evidence, not on a date.
- A release is cut when it is stable and works; numbers after 0.0.6
  are not promised here.
- Performance work starts from a measurement on the target hardware
  and ends with the same measurement.
- Only what ran on a physical device counts as verified. Windows and
  macOS stay "implemented in source" until then.
- Every visual capability needs a Gallery demo, tests and physical
  Android validation.
- The typography engine is on hold until users ask for something.

## Stage 0: release 0.0.6

What it brings is in the [changelog](../CHANGELOG.md), and how to
update an app in the
[migration guide](modernization/api-migration.md#migrating-from-005).

| Gate | State on 2026-12-24 |
|---|---|
| Engine, macros and example lockfiles at 0.0.6 | Pending; they stay at 0.0.5 until step 1 of the release sequence |
| Changelog and migration guide | Done |
| Default and Vulkan suites, clippy, formatting | See "Evidence" |
| A project created by the CLI builds, starts and counts clicks on this engine | Done with a local checkout |
| Gallery tour on the physical phone, on the GPU, without panics | Done |
| Nivora frame times on the phone, battery charged | **Pending** |
| Owner's visual approval on the desktop: Gallery, Nivora, 3D scene | **Pending** |
| Release contract, CLI and website on the 0.0.6 revision | Pending; needs the engine commit on GitHub |
| Tags and CLI binaries | Pending; needs the owner's permission |

Nivora measured about 83 ms per frame on its home and 33 to 50 ms on
its map, with the phone at 6 % of battery. Repeat it charged. Proposed
limit for the release: 33 ms at P95 while scrolling the home and moving
the map. If it is not met, find the cause first; stage 1 then starts
before the release.

### Release sequence

The CLI and the website pin an engine commit, so it must be public
before they can change. The order follows
[the distribution contract](modernization/distribution-contract.md).

1. Engine: commit the version change. In a second commit, set
   `framework_version`, `framework_revision` (the first commit) and
   `compatible_cli_version` in `release.toml`, and date the changelog.
   Push both together: CI fails if the manifests and `release.toml`
   disagree.
2. Resolve that revision with Cargo from an empty cache.
3. CLI: version and `kairux` pin in `Cargo.toml` and `Cargo.lock`,
   `SDK_VERSION` and `SDK_REV` in `src/main.rs`, the expected values in
   `tests/cli.rs`, the contract `ref` in `ci.yml`, and the title and
   notes in `release.yml`. Run its suite, which creates and runs a
   project on the public revision.
4. Website: `RELEASE_CONTRACT` in `src/lib/project.js`, the contract
   `ref` in `ci.yml`, the CLI version in `content.js`, and the texts
   that say "after 0.0.5". Run `npm test` and `npm run build`, then
   deploy kairux.dev and packages.kairux.dev.
5. Tag `v0.0.6` in the engine, then in the CLI. The CLI tag builds and
   publishes the binaries. Check the installers with them.

## Stage 1: smooth real apps

Isolated tests improved during KPA-II; real apps did not reach their
targets. This stage works on two apps, not on synthetic scenes.

- Profile Nivora on the phone by phase (build, layout, record, GPU),
  and fix the largest cost first.
- Dashboard scroll with 10,000 records: 8.6 to 11.6 ms at P50 on the
  CPU, always repainted in full. Make it qualify for scroll reuse.
- Replay unchanged retained segments instead of recording them again
  (the open part of REN-06).

**Exit:** on the reference phone, home scroll and map of Nivora at or
under 16.7 ms at P95; dashboard scroll reuses pixels; before and after
tables published; no pixel changes without a reviewed golden image.

## Stage 2: 3D engine

Started on 2026-12-25 ahead of stages 0 and 1, by decision of the
owner, while the phone could not be used for measurements.
`SpatialView`, lights and materials are done (KGA.5 and KGA.6). In
order, except for the shadows and the joints of points 3 and 5:

1. **Textures:** done on Linux (KGA.7): color, metal-roughness and
   normal maps, with mipmaps and a GPU budget. The check on the
   phone is **pending**.
2. **Model loading:** an own glTF 2.0 reader (`.glb` first) with size
   limits and malformed-input tests, like the font parser.
3. **Shadows:** those of one directional light are done on Linux
   (KGA.9). The check on the phone is **pending**, and point lights
   come next.
4. **Transparent materials**, sorted by depth.
5. **Animation:** meshes that bend with joints are done on Linux
   (KGA.8), because the axolotl example needed them. The check on
   the phone is **pending**. Clips that move the joints come with
   the glTF reader; until then the app computes each pose.

**Exit:** the Gallery shows a textured `.glb` model with shadows on
Linux and on the phone, with its frame time and GPU memory recorded.

## Stage 3: platforms

Ordered by what can be verified with the hardware at hand.

- **Android:** cursor position for the keyboard (TYP-10), composing
  text (TYP-11), clipboard and split screen checked on the phone.
- **Linux:** screen readers through AT-SPI (A11Y-02); own title bar so
  GNOME can use Wayland; touch, several monitors and KDE; composition
  on X11 (TYP-12).
- **Windows:** run the acceptance checklist on a real machine, then
  per-monitor density and UI Automation. Needs the hardware.
- **macOS:** keyboard, wheel, resizing and the double conversion of
  pointer coordinates (PLA-01). Needs a Mac.
- **iOS:** no work until macOS is verified.

**Exit:** each platform row of the
[acceptance matrix](modernization/platform-architecture.md) shows
evidence or names the missing hardware.

## Stage 4: ready for other people's apps

- Diagnostics log that apps can turn on, filtered by level and without
  user text, and a documented way to report panics.
- Mutation tests for live-layout and clipboard input.
- Remove what is deprecated (API-31, API-33) and unify `Color` and
  `ColorA` (API-24), `themed()` (API-20) and the units of the design
  tokens (API-23).
- Written policy for supported versions, deprecations and the minimum
  Rust version.
- Publish on crates.io, `kairux-macros` first, with the owner's
  permission. Sign the CLI archives.

**Exit:** the M12 audit finds no open P0 or P1, and an app outside
these repositories is built with published packages only.

## Evidence

Run at version 0.0.6 on 2026-12-24, on Linux:

- `cargo test --workspace --all-targets`: 1,550 passed, 0 failed,
  22 ignored.
- The same with `--features vulkan` and `KAIRUX_STRICT_GPU=1`: 1,629
  passed, 0 failed, 23 ignored; 5 documentation tests passed.
- `cargo clippy --workspace --all-targets -- -D warnings`, with and
  without Vulkan, and `cargo fmt --all -- --check`: clean.
- A project from `kairux new`, pointed at this checkout, compiled and
  passed the start and click test of the CLI suite.
- With the textures of KGA.7, on 2026-12-25: 1,556 passed on the CPU
  and 1,637 with Vulkan, 0 failed. Lints, Rust 1.88 and the checks for
  Windows, macOS and Android (compiled, not run) are clean.
- With the joints of KGA.8 and the shadows of KGA.9, on 2026-12-25:
  1,571 passed on the CPU and 1,653 with Vulkan, 0 failed. The same
  lints and checks are clean.
- The Gallery tour on the phone ran on commit `4cdf97c`, before the
  version number changed.
