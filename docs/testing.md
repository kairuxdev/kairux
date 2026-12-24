# Testing guide

Kairux integration tests share a small harness in
`tests/common/mod.rs`, golden-frame references in
`tests/fixtures/golden/`, an explicit GPU PASS/FAIL/SKIP
contract, and a deterministic benchmark checksum gate.
Everything here uses only the public Runtime/Event APIs
and the Rust standard library — zero external crates.

## Shared test harness

Adopt the harness per test binary (it is compiled into
each adopting suite; helpers a suite does not call are
dead code there by design):

```rust
#[path = "common/mod.rs"]
mod common;

use common::{activate, config, runtime, tap_label};
```

Available helpers:

- `config(width, height)` — CPU-default `AppConfig`
  (light theme, Roboto).
- `runtime(app, width, height)` — builds a `Runtime`.
- `resize(runtime, width, height, density)` — fractional
  density resize followed by a render.
- `VirtualClock` — deterministic synthetic timestamps:
  `tick(step_us)` returns monotonic microseconds for
  pointer events; `instant()` returns the matching
  `Instant` for `Runtime::tick`. Never sleep-poll.
- `pointer_down` / `pointer_up` / `pointer_move` —
  dispatch pointer events with explicit timestamps.
  `pointer_down` reports whether a button is pressed.
- `press_key`, `type_text`, `edit_command` — dispatch
  one key chord, confirmed text, or edit command.
- `nodes_with_label`, `has_label` — semantics queries.
- `activate(runtime, label)` — activates the first
  consumable semantics node with a label, retrying past
  duplicate nodes and modal-blocked buttons.
- `tap_label(runtime, label, t_us)` — taps the center of
  the first node with a label.
- `find_button_point(runtime, id)` — legacy brute-force
  scan; prefer semantics bounds (`tap_label`).

Pilot adopters: `tests/inspector.rs`,
`tests/runtime_snapshot.rs`, `tests/keyboard.rs`.
Older suites keep local helpers until migrated; the
harness does not change the public programming model.

Widget interaction example:

```rust
let mut runtime = runtime(MyApp, 480, 800);
runtime.render().unwrap();
tap_label(&mut runtime, "Save", 1_000_000);
assert!(common::has_label(&runtime, "Saved"));
```

## Golden-frame testing (TST-06)

`tests/golden.rs` renders four deterministic CPU scenes
(layout+text, vector primitives, transform+clip, and a
Dialog overlay through the Runtime) and compares them
byte-exactly (per-channel tolerance 0, differing-pixel
budget 0) against committed PPM references.

Helpers in the harness:

- `assert_golden(frame, path, tolerance, max_differing)`
  — panics with differing-pixel count, maximum channel
  delta, budget, and the first differing pixel.
- `compare_frame(frame, &reference, tolerance)` —
  returns a `GoldenReport` (dimension mismatches are
  errors, never resized away).
- `read_ppm` / `parse_ppm`, `frame_rgb`, `write_frame_ppm`,
  `golden_path(name)`.

References regenerate only through the ignored test —
never automatically on failure:

```bash
cargo test --test golden generate_golden_fixtures -- --ignored
git diff --stat tests/fixtures/golden   # review before committing
cargo test --test golden                # confirm exact matches
```

Text scenes pin `FontFamily::Roboto` (the embedded
default) so shaping is controlled input, not a variable.

## GPU-required testing (TST-09)

GPU-preference creation goes through
`common::gpu_frame(width, height, background, name)`:

- `Some(frame)` — the GPU workload runs (PASS path).
- Creation failure with `KAIRUX_STRICT_GPU=1` — panic
  (FAIL). Use this in dedicated GPU validation runs:

```bash
KAIRUX_STRICT_GPU=1 cargo test --features vulkan --test gpu
```

  With `KAIRUX_VULKAN_VALIDATE=1` as well, and the Khronos
  validation layer installed, a test whose Vulkan calls are
  invalid also fails.

- Creation failure without the variable — prints
  `SKIP <name>: Vulkan unavailable (...)` and the caller
  returns. The skip is explicit in the output; a skipped
  test is never reported as executed.

Ordinary CPU-only development keeps working: without the
`vulkan` feature or a device, GPU tests skip loudly
instead of passing vacuously.

## Benchmark checksum gate

`benches/pipeline_bench.rs` prints a deterministic pixel
checksum per workload. `scripts/check_bench_checksums.py`
(stdlib only) validates them against
`benches/checksums.txt` — timings are never asserted, so
the gate is not flaky on shared hardware:

```bash
python3 scripts/check_bench_checksums.py                  # run CPU bench + validate
python3 scripts/check_bench_checksums.py --input out.txt  # validate captured output
python3 scripts/check_bench_checksums.py --vulkan --require-gpu
```

`--require-gpu` fails unless at least one GPU checksum
line executed. GPU readback checksums are not committed
as expectations because edge coverage can vary by
device/driver; their presence proves execution.

Regenerating expectations is explicit and reviewable:

```bash
cargo bench --bench pipeline_bench > bench.txt 2>/dev/null
python3 scripts/check_bench_checksums.py --input bench.txt --write-expected
git diff benches/checksums.txt
```

CI runs this gate in the `bench-checksums` job; timing
regressions remain a controlled-hardware activity, not
an absolute-threshold CI assertion.
