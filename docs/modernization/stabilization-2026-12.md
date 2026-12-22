# Stabilization: shared image lifetime and integrated rendering

Baseline: `3098090` (0.0.5). This increment addresses a Vulkan
texture-cache identity defect and records a fresh integrated workload
measurement.

## Image lifetime

The GPU texture cache keys images by source address, length and dimensions.
Shared RGB storage could be freed after a view disappeared while its GPU
texture remained cached. A later allocation at the same address could then
reuse the wrong texture. Each cached texture now retains its source image
until eviction or cache release. Static images remain borrowed. Shared
images retain their existing allocation, so CPU-side image storage may
remain alive longer than the view.

The regression test `gpu_texture_cache_keeps_shared_image_identity_alive`
checks rendering, source retention after the view is removed, and release
after the GPU cache is cleared.

## Verification

- `KAIRUX_STRICT_GPU=1 cargo test --workspace --features vulkan`
  passed 1,478 tests, with 29 ignored.
- Clippy passed for all targets with and without Vulkan, with warnings
  denied. Formatting passed.
- The native Widget Gallery displayed the RGB image on AMD Radeon 610M
  using Mesa RADV on Linux. The window was resized and inspected.
  [Native image](evidence/shared-image-gallery.png) ·
  [Resized](evidence/shared-image-gallery-resized.png)

## Integrated dashboard

A copy of the existing dashboard test was run in release mode with its
path dependency pointing to this checkout. The copy avoided modifying the
examples repository's lockfile. The workload uses the CPU backend,
480 × 800 logical pixels, density 1, and 10,000 projects.

| Metric | First run | Instrumented repeat |
| --- | ---: | ---: |
| Construction and first render | 29.74 ms | 27.55 ms |
| Warm render | 2.11 ms | 1.94 ms |
| Scroll P50 | 11.58 ms | 8.60 ms |
| Scroll P95 | 15.38 ms | 10.43 ms |
| Localized update | 13.16 ms | 8.76 ms |

The repeat inspected the first four scroll frames. All used full
rasterization without scroll blit. This remains a performance target;
the two runs do not establish a speedup or a sustained 100/120 Hz
guarantee. The image lifetime change does not optimize dashboard scroll.
