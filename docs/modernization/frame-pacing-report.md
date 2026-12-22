# High-refresh frame pacing

## Scope

The scheduler now skips elapsed slots in constant time while retaining its
original time grid. A zero interval falls back to 60 Hz. An application can
still set an explicit target, which takes precedence over host updates.

On Linux, XRandR active output modes supply the estimated target interval.
The host updates it when the window changes monitors or the display topology
changes. Missing mode information falls back to 60 Hz. Mirrored outputs use
the slowest known mode. XRandR under Xwayland describes the modes exposed by
the compositor, which may differ from the physical refresh rate. This timer
does not guarantee vertical synchronization or actual presentation timing.

## Diagnostics

Engine Diagnostics displays the current target budget and the number of
retained render durations above that budget. The existing history also
reports median, p95 and p99 render duration. The over-budget count is an
estimate of workload pressure against the **current** target, including
older samples collected at another target. It is not a count of dropped
display frames or a measurement of input-to-photon latency. Native
presentation feedback is still needed for those measurements.

## Validation

Scheduler tests cover long idle intervals, explicit overrides and cadence
changes. XRandR mode tests cover 60, 100, 120, 144, 165 and 240 Hz, invalid
mode data and interlaced/double-scan flags. These are deterministic tests,
not physical high-refresh acceptance tests.

The native Widget Gallery was opened with Vulkan on AMD Radeon 610M
(Mesa RADV) and resized. The compositor reported 60.038 Hz on eDP and
100 Hz on HDMI. No display above 100 Hz was available.
[Native gallery](evidence/frame-pacing-gallery.png) ·
[Resized gallery](evidence/frame-pacing-gallery-resized.png)

Strict Vulkan workspace tests passed 1,482 tests, with 29 ignored.
Clippy passed with warnings denied both with and without Vulkan.

### Integrated scroll measurement

The existing dashboard workload was copied to a temporary directory to
avoid modifying the examples repository. Its release-mode CPU runtime
alternated 1,040-pixel scrolls over 10,000 projects at 480 × 800, density 1.
The measured interval includes event dispatch and rendering. The temporary
harness added p99 and counts above each target budget to the existing
60-sample measurement.

| Metric | Result |
| --- | ---: |
| Scroll p50 | 9.38 ms |
| Scroll p95 | 10.92 ms |
| Scroll p99 | 21.04 ms |
| Over 100 Hz budget (10 ms) | 18 / 60 |
| Over 120 Hz budget (8.33 ms) | 56 / 60 |
| Over 144 / 165 / 240 Hz budgets | 60 / 60 each |

The first four inspected scroll frames used full rasterization without
scroll blitting. This workload moves farther than the viewport, so it does
not establish that blitting would help. No scroll speedup is claimed.
Investigate smaller incremental scrolls separately before changing the
blit eligibility rules. These are headless CPU timings, not display drops.
The small sample makes p99 especially sensitive to outliers.

Physical 120/144/240 Hz validation remains open. Capture native presentation
timestamps and input timestamps on those displays before claiming sustained
refresh or end-to-end input latency.
