# Vulkan resource lifecycle report

## Scope

The Vulkan backend defers offscreen color attachments, readback storage,
vertex/index buffers and selected pipelines until they are needed. Native
presentation can release offscreen color resources after attachment. Readback
remains available for an offscreen frame and reconstructs the required
resources on demand.

## Measurements

Device: AMD Radeon 610M, Mesa RADV, Linux. Baseline: `cde843d`.
The same release-mode lifecycle probe ran three times per size on both
trees. The figures below are backend-reported live GPU resource bytes at
frame construction, expressed in MiB. They do not measure total driver
or system memory.

| Surface | Baseline | Deferred | Reduction |
| --- | ---: | ---: | ---: |
| 954 × 1072 | 15.94 | 5.83 | 10.11 |
| 1920 × 1080 | 29.13 | 11.09 | 18.03 |
| 2560 × 1440 | 50.16 | 18.98 | 31.18 |

At 1920 × 1080 the sample median construction time was 60.11 ms before
and 54.17 ms after. The first render can cost more because creation is
deferred. At 2560 × 1440 its sample median was 3.53 ms before and
7.88 ms after. These three-sample timings are indicative and exclude
native presentation. No general frame-rate improvement is claimed.

After drawing and requesting readback at 1920 × 1080, the backend
reported 39,889,386 bytes before and 38,776,266 bytes after. Readback
and active rendering still require resources.

## Verification

- Full workspace test run with `KAIRUX_STRICT_GPU=1` and
  `--features vulkan` passed 1,469 tests, with 26 ignored.
  This run included other local work in progress.
- The GPU-only changes were also tested in isolation against the baseline.
  All 23 GPU integration tests passed with strict Vulkan enabled.
- Vulkan all-target Clippy with `-D warnings` and formatting checks passed.
- The native Widget Gallery reported `gpu-vulkan` on the Radeon 610M.
  Engine Diagnostics was opened and the window resized from 954 × 1072
  to 914 × 1072. Compositor screenshots show the actual native window.
  [Initial](evidence/gpu-lifecycle-gallery.png) ·
  [Resized](evidence/gpu-lifecycle-resized.png)

Reproduce the lifecycle probe on a Vulkan device with

```sh
KAIRUX_STRICT_GPU=1 cargo test --release --features vulkan --test gpu gpu_resource_lifecycle_report -- --ignored --nocapture
```

The probe is offscreen. Native swapchain allocation and driver-wide
VRAM consumption require separate platform measurements.
