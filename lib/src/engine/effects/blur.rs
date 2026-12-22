//! Separable Gaussian blur over premultiplied surfaces.
//!
//! Two 1-D passes (horizontal, then vertical) with a normalized
//! kernel of radius `ceil(3σ)` — O(w·h·r) instead of the naive
//! O(w·h·r²) 2-D convolution, with clamped-edge sampling.
//! Working in f32 premultiplied space and rounding once at the
//! end avoids the dark halos that blurring straight-alpha RGB
//! produces around translucent pixels.
//!
//! Limits (deliberate): sigma is clamped to
//! `0..=MAX_SIGMA_PHYSICAL` physical pixels and the kernel
//! radius to `MAX_RADIUS`, so a hostile sigma cannot turn a
//! frame into an unbounded CPU/memory sink. Sigma 0 (or
//! non-finite) is the identity, as is any sigma whose
//! nearest-neighbor weight underflows f64 to exactly zero
//! (`kernel_is_identity`); kernel weights are generated in
//! f64 and narrowed once, so no sigma can produce NaN
//! weights (MAT-11). The single-channel alpha path switches
//! above radius 32 to three sliding box passes whose
//! combined variance matches sigma (closely tracking the
//! Gaussian; exact paths serve ordinary shadow sigmas).
//!
//! KPA-06A: interior pixels take a clamp-free fast path with
//! the exact accumulation order of the clamped reference
//! loops, the horizontal pass reads the surface directly (no
//! full-surface clone), and callers reuse the scratch buffer
//! across calls (`CpuBackend` does).

use crate::core::Premultiplied;

use super::super::surface::RgbaSurface;

/// Maximum physical-pixel sigma honored by the filter.
pub(crate) const MAX_SIGMA_PHYSICAL: f32 = 64.0;
/// Maximum kernel radius (half-width) in pixels.
pub(crate) const MAX_RADIUS: usize = 192;

/// Whether a (clamped) `sigma` yields the identity kernel.
///
/// For tiny sigma the nearest-neighbor weight
/// `exp(-1/(2σ²))` underflows to exactly 0 in f64
/// (exponent below about -745, i.e. σ ≲ 0.026), so every
/// non-center tap is exactly zero and the kernel is the
/// identity. Returning the length-1 identity kernel also
/// avoids the historical σ²-underflow defect (MAT-11),
/// where the f32 denominator rounded to 0 and the center
/// weight became `exp(NaN) = NaN`, poisoning the kernel.
fn kernel_is_identity(sigma: f32) -> bool {
    if sigma <= 0.0 {
        return true;
    }
    let sigma = f64::from(sigma);
    (-1.0 / (2.0 * sigma * sigma)).exp() == 0.0
}

/// Kernel radius for `sigma` (mirrors `gaussian_kernel`).
#[cfg(target_arch = "aarch64")]
fn blur_radius(sigma: f32) -> usize {
    let sigma = clamp_sigma(sigma);
    if kernel_is_identity(sigma) {
        0
    } else {
        ((sigma * 3.0).ceil() as usize).min(MAX_RADIUS)
    }
}

fn clamp_sigma(sigma: f32) -> f32 {
    if sigma.is_finite() {
        sigma.clamp(0.0, MAX_SIGMA_PHYSICAL)
    } else {
        0.0
    }
}

/// Normalized Gaussian kernel for `sigma` (already clamped by
/// the caller or not — this helper clamps again defensively).
pub(crate) fn gaussian_kernel(sigma: f32) -> Vec<f32> {
    let sigma = clamp_sigma(sigma);
    if kernel_is_identity(sigma) {
        return vec![1.0];
    }
    let radius = ((sigma * 3.0).ceil() as usize).min(MAX_RADIUS);
    // Weights and normalization are computed in f64 and
    // narrowed once (MAT-11): the exponent stays accurate
    // across the full clamped sigma range and the center
    // weight is exactly exp(0) = 1 by construction.
    let sigma = f64::from(sigma);
    let weights: Vec<f64> = (0..=radius)
        .map(|i| {
            let x = i as f64;
            (-x * x / (2.0 * sigma * sigma)).exp()
        })
        .collect();
    let total: f64 = weights.iter().sum::<f64>() * 2.0 - weights[0];
    weights
        .iter()
        .map(|weight| (weight / total) as f32)
        .collect()
}

/// Resizes `v` to `n` elements without zeroing when capacity
/// suffices. Callers must write every element before reading
/// any (true for all blur scratch uses: pad fills and pass
/// outputs cover the whole buffer). `f32` has no drop glue, so
/// exposing the uninitialized span pre-write is sound here.
pub(crate) fn ensure_len_f32(v: &mut Vec<f32>, n: usize) {
    if v.capacity() < n {
        v.resize(n, 0.0);
    } else {
        v.clear();
        // SAFETY: capacity >= n; every element is written by
        // the caller before any read (pad fills / pass outputs
        // cover the whole buffer).
        unsafe {
            v.set_len(n);
        }
    }
}

fn clamp_index(index: i64, max: usize) -> usize {
    index.clamp(0, max.saturating_sub(1) as i64) as usize
}

/// Reusable blur scratch owned by the CPU backend: the AoS
/// f32 buffer for the scalar path and two planar f32 buffers
/// (deinterleaved source + horizontal-pass result) for the
/// AVX2 path. Contents are overwritten on every call.
#[derive(Default)]
pub(crate) struct BlurScratch {
    aos: Vec<[f32; 4]>,
    /// Planar buffers for the SIMD paths (x86_64 AVX2 and
    /// aarch64 NEON; other targets run the AoS scalar path
    /// and never touch these).
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    planes_a: Vec<f32>,
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    planes_b: Vec<f32>,
    /// Edge-replicated padded planes for the AVX2 paths
    /// (sized for the largest radius seen; contents per call).
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    planes_pad: Vec<f32>,
}

impl BlurScratch {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Lifecycle trim (KPA-09A): release excess capacity when
    /// the retained scratch is large relative to its last use.
    /// Called only at lifecycle points (pause / cache
    /// invalidation), never per frame, so no oscillation.
    pub(crate) fn trim(&mut self) {
        // Mutated only on x86_64 (planar fields are cfg-gated).
        #[allow(unused_mut)]
        let mut total: usize = self.aos.capacity() * size_of::<[f32; 4]>();
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        {
            total += self.planes_a.capacity() * size_of::<f32>()
                + self.planes_b.capacity() * size_of::<f32>()
                + self.planes_pad.capacity() * size_of::<f32>();
        }
        if total <= SCRATCH_TRIM_THRESHOLD_BYTES {
            return;
        }
        trim_scratch_vec(&mut self.aos);
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        {
            trim_scratch_vec(&mut self.planes_a);
            trim_scratch_vec(&mut self.planes_b);
            trim_scratch_vec(&mut self.planes_pad);
        }
    }
}

/// Retained-scratch budget above which lifecycle trims engage.
const SCRATCH_TRIM_THRESHOLD_BYTES: usize = 16 * 1024 * 1024;

/// Shrinks `v` when its capacity is more than twice its
/// length (with a small floor for tiny buffers).
pub(crate) fn trim_scratch_vec<T>(v: &mut Vec<T>) {
    if v.capacity() > 2 * v.len().max(1024) {
        v.shrink_to_fit();
    }
}

/// Runtime AVX2 detection (x86_64 only; every other target
/// uses the portable scalar paths, including ARM64 where a
/// NEON kernel is future work — the scalar planar/AoS loops
/// are correct there).
#[cfg(target_arch = "x86_64")]
fn avx2_available() -> bool {
    std::arch::is_x86_feature_detected!("avx2")
}

/// NEON is part of the aarch64 baseline on Linux/Android, but
/// detection is kept explicit and uniform with the AVX2 path
/// (std caches the result; cost is one cached load).
#[cfg(target_arch = "aarch64")]
fn neon_available() -> bool {
    std::arch::is_aarch64_feature_detected!("neon")
}

/// Blurs a single-channel coverage buffer in place (separable,
/// clamped edges) with a caller-owned scratch buffer (reused
/// across calls by the CPU backend; contents are overwritten).
/// Used for shadow silhouettes.
pub(crate) fn blur_alpha_scratch(
    values: &mut [f32],
    width: usize,
    height: usize,
    sigma: f32,
    tmp: &mut Vec<f32>,
) {
    // Large sigmas: three sliding box passes (O(1) per
    // pixel regardless of sigma) approximate the Gaussian
    // closely; the exact kernel would need >32 taps/pixel.
    let sigma = clamp_sigma(sigma);
    if (sigma * 3.0).ceil() as usize > MAX_RADIUS_THRESHOLD {
        blur_alpha_box(values, width, height, sigma, tmp);
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        // SAFETY: AVX2 presence just detected; the kernel
        // only reads/writes the slices it is handed, with all
        // indices derived from width/height bounds above.
        unsafe {
            blur_alpha_avx2(values, width, height, sigma, tmp);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if neon_available() {
        // SAFETY: NEON presence just detected; same index
        // invariants as the AVX2 kernel.
        unsafe {
            blur_alpha_neon(values, width, height, sigma, tmp);
        }
        return;
    }
    blur_alpha_scalar(values, width, height, sigma, tmp);
}

/// Radius above which the alpha path switches to the
/// three-box approximation (exact Gaussian taps dominate
/// the frame budget beyond this point).
const MAX_RADIUS_THRESHOLD: usize = 32;

/// Box widths (odd, three passes) whose combined variance
/// matches `sigma` (Karras-style distribution: `m` boxes
/// of width `wl`, the rest `wl + 2`).
fn box_widths(sigma: f32) -> [usize; 3] {
    let sigma2 = sigma * sigma;
    let w_ideal = (12.0 * sigma2 / 3.0 + 1.0).sqrt();
    // Search nearby odd base widths and splits for the
    // exact total variance sum((w^2 - 1) / 12) == sigma^2.
    let mut best = [1usize; 3];
    let mut best_err = f32::INFINITY;
    let base_start = (w_ideal.floor() as i64 - 6).max(1);
    for step in 0..8 {
        let mut wl = base_start + 2 * step;
        if wl % 2 == 0 {
            wl += 1;
        }
        if wl < 1 {
            continue;
        }
        for m in 0..=3usize {
            let var: f32 = (0..3)
                .map(|i| {
                    let w = if i < m { wl } else { wl + 2 } as f32;
                    (w * w - 1.0) / 12.0
                })
                .sum();
            let err = (var - sigma2).abs();
            if err < best_err {
                best_err = err;
                best = [
                    if 0 < m {
                        wl as usize
                    } else {
                        (wl + 2) as usize
                    },
                    if 1 < m {
                        wl as usize
                    } else {
                        (wl + 2) as usize
                    },
                    if 2 < m {
                        wl as usize
                    } else {
                        (wl + 2) as usize
                    },
                ];
            }
        }
    }
    best
}

/// Three sliding box passes (horizontal+vertical per pass)
/// with clamped edges. O(1) per pixel per pass regardless
/// of sigma; approximates the Gaussian closely enough for
/// soft shadow silhouettes.
fn blur_alpha_box(values: &mut [f32], width: usize, height: usize, sigma: f32, tmp: &mut Vec<f32>) {
    if width == 0 || height == 0 || values.len() < width * height {
        return;
    }
    ensure_len_f32(tmp, width * height);
    for box_width in box_widths(sigma) {
        let r = (box_width / 2) as i64;
        let norm = 1.0 / box_width as f32;
        // Horizontal: values -> tmp (sliding clamped window).
        for y in 0..height {
            let row = y * width;
            let mut sum = 0.0f32;
            for k in -r..=r {
                sum += values[row + clamp_index(k, width)];
            }
            for x in 0..width {
                tmp[row + x] = sum * norm;
                sum -= values[row + clamp_index(x as i64 - r, width)];
                sum += values[row + clamp_index(x as i64 + r + 1, width)];
            }
        }
        // Vertical: tmp -> values via a sliding row
        // accumulator (sequential access, unlike the
        // strided per-column slide).
        let mut acc = vec![0.0f32; width];
        for k in -r..=r {
            let src_row = clamp_index(k, height) * width;
            for x in 0..width {
                acc[x] += tmp[src_row + x];
            }
        }
        for y in 0..height {
            let row = y * width;
            for x in 0..width {
                values[row + x] = acc[x] * norm;
            }
            let add_row = clamp_index(y as i64 + r + 1, height) * width;
            let sub_row = clamp_index(y as i64 - r, height) * width;
            for x in 0..width {
                acc[x] += tmp[add_row + x] - tmp[sub_row + x];
            }
        }
    }
}

fn blur_alpha_scalar(
    values: &mut [f32],
    width: usize,
    height: usize,
    sigma: f32,
    tmp: &mut Vec<f32>,
) {
    if width == 0 || height == 0 || values.len() < width * height {
        return;
    }
    let kernel = gaussian_kernel(sigma);
    let radius = kernel.len() - 1;
    if radius == 0 {
        return;
    }
    ensure_len_f32(tmp, width * height);
    // Horizontal pass (interior fast path, clamped edges).
    let x_interior = radius..width.saturating_sub(radius);
    for y in 0..height {
        let row = y * width;
        for x in 0..width {
            let acc = if x_interior.contains(&x) {
                let mut acc = values[row + x] * kernel[0];
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    acc += weight * (values[row + x - i] + values[row + x + i]);
                }
                acc
            } else {
                let mut acc = values[row + x] * kernel[0];
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let offset = i as i64;
                    acc += weight
                        * (values[row + clamp_index(x as i64 - offset, width)]
                            + values[row + clamp_index(x as i64 + offset, width)]);
                }
                acc
            };
            tmp[row + x] = acc;
        }
    }
    // Vertical pass back into `values`.
    let y_interior = radius..height.saturating_sub(radius);
    for y in 0..height {
        let row = y * width;
        for x in 0..width {
            let acc = if y_interior.contains(&y) {
                let mut acc = tmp[row + x] * kernel[0];
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    acc += weight * (tmp[row - i * width + x] + tmp[row + i * width + x]);
                }
                acc
            } else {
                let mut acc = tmp[row + x] * kernel[0];
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let offset = i as i64;
                    acc += weight
                        * (tmp[clamp_index(y as i64 - offset, height) * width + x]
                            + tmp[clamp_index(y as i64 + offset, height) * width + x]);
                }
                acc
            };
            values[row + x] = acc;
        }
    }
}

/// Gaussian-blurs a premultiplied surface in place (`sigma`
/// in physical pixels; 0/non-finite leaves it untouched) with
/// caller-owned scratch buffers (contents overwritten on
/// every call). The horizontal pass reads the surface
/// directly (no full-surface clone); on AVX2-capable x86_64 a
/// planar SIMD path runs instead (bit-identical results: same
/// accumulation order, separate mul+add, no FMA).
pub(crate) fn gaussian_blur_scratch(
    surface: &mut RgbaSurface,
    sigma: f32,
    scratch: &mut BlurScratch,
) {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        // SAFETY: AVX2 presence just detected; see the planar
        // kernel's index invariants.
        unsafe {
            gaussian_blur_planar_avx2(surface, sigma, scratch);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if neon_available() && blur_radius(sigma) >= 9 {
        // SAFETY: NEON presence just detected; same index
        // invariants as the AVX2 planar kernel. The radius
        // threshold is measured on device (Snapdragon 695):
        // NEON planar wins from sigma>=3 (radius 9) and loses
        // at sigma=1 (deinterleave/pad overhead dominates),
        // so small radii stay on the scalar AoS path.
        unsafe {
            gaussian_blur_planar_neon(surface, sigma, scratch);
        }
        return;
    }
    gaussian_blur_scalar_aos(surface, sigma, &mut scratch.aos);
}

fn gaussian_blur_scalar_aos(surface: &mut RgbaSurface, sigma: f32, tmp: &mut Vec<[f32; 4]>) {
    let (width, height) = surface.pixel_dimensions();
    if width == 0 || height == 0 {
        return;
    }
    let kernel = gaussian_kernel(sigma);
    let radius = kernel.len() - 1;
    if radius == 0 {
        return;
    }
    tmp.clear();
    tmp.resize(width * height, [0.0; 4]);
    // Horizontal pass: surface (read-only) -> AoS scratch.
    // Accumulation order per pixel matches the reference loop
    // exactly (center, then left_tap, right_tap per radius);
    // interior columns skip the clamp (identical indices).
    let x_interior = radius..width.saturating_sub(radius);
    let source = surface.pixels();
    for y in 0..height {
        let row = y * width;
        for x in 0..width {
            let idx = row + x;
            let mut acc = [0.0f32; 4];
            if x_interior.contains(&x) {
                let c = source[idx];
                acc[0] = f32::from(c.r) * kernel[0];
                acc[1] = f32::from(c.g) * kernel[0];
                acc[2] = f32::from(c.b) * kernel[0];
                acc[3] = f32::from(c.a) * kernel[0];
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let l = source[idx - i];
                    let r = source[idx + i];
                    acc[0] += f32::from(l.r) * weight;
                    acc[1] += f32::from(l.g) * weight;
                    acc[2] += f32::from(l.b) * weight;
                    acc[3] += f32::from(l.a) * weight;
                    acc[0] += f32::from(r.r) * weight;
                    acc[1] += f32::from(r.g) * weight;
                    acc[2] += f32::from(r.b) * weight;
                    acc[3] += f32::from(r.a) * weight;
                }
            } else {
                let c = source[idx];
                acc[0] = f32::from(c.r) * kernel[0];
                acc[1] = f32::from(c.g) * kernel[0];
                acc[2] = f32::from(c.b) * kernel[0];
                acc[3] = f32::from(c.a) * kernel[0];
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let offset = i as i64;
                    let l = source[row + clamp_index(x as i64 - offset, width)];
                    let r = source[row + clamp_index(x as i64 + offset, width)];
                    acc[0] += f32::from(l.r) * weight;
                    acc[1] += f32::from(l.g) * weight;
                    acc[2] += f32::from(l.b) * weight;
                    acc[3] += f32::from(l.a) * weight;
                    acc[0] += f32::from(r.r) * weight;
                    acc[1] += f32::from(r.g) * weight;
                    acc[2] += f32::from(r.b) * weight;
                    acc[3] += f32::from(r.a) * weight;
                }
            }
            tmp[idx] = acc;
        }
    }
    // Vertical pass: AoS scratch -> surface (single rounding,
    // channels clamped to alpha by `Premultiplied::new`).
    let clamp255 = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    let y_interior = radius..height.saturating_sub(radius);
    let pixels = surface.pixels_mut();
    for y in 0..height {
        let row = y * width;
        for x in 0..width {
            let idx = row + x;
            let mut acc = tmp[idx].map(|v| v * kernel[0]);
            if y_interior.contains(&y) {
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let up = tmp[idx - i * width];
                    let down = tmp[idx + i * width];
                    for channel in 0..4 {
                        acc[channel] += (up[channel] + down[channel]) * weight;
                    }
                }
            } else {
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let offset = i as i64;
                    let up = tmp[clamp_index(y as i64 - offset, height) * width + x];
                    let down = tmp[clamp_index(y as i64 + offset, height) * width + x];
                    for channel in 0..4 {
                        acc[channel] += (up[channel] + down[channel]) * weight;
                    }
                }
            }
            pixels[idx] = Premultiplied::new(
                clamp255(acc[0]),
                clamp255(acc[1]),
                clamp255(acc[2]),
                clamp255(acc[3]),
            );
        }
    }
}

// ---------------------------------------------------------------------
// AVX2 kernels (x86_64, runtime-detected). Every kernel preserves
// the scalar accumulation order and grouping exactly (separate
// mul+add, no FMA), so results are bit-identical to the scalar
// reference paths. Interior blocks are 8 pixels wide; edges and
// tails fall back to the same scalar formulas inline.
// ---------------------------------------------------------------------

/// Horizontal convolution over an edge-replicated padded
/// source (`pw = width + 2*radius`): every output pixel is a
/// full interior tap set, so no clamping is needed. Exact
/// same values/order as the clamped reference.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn hconv_padded_avx2<const GROUPED: bool>(
    src: &[f32],
    dst: &mut [f32],
    pw: usize,
    width: usize,
    height: usize,
    kernel: &[f32],
    radius: usize,
) {
    use std::arch::x86_64::*;
    unsafe {
        for y in 0..height {
            let prow = y * pw;
            let row = y * width;
            let mut x = 0usize;
            while x + 8 <= width {
                let cx = prow + x + radius;
                let mut acc = _mm256_mul_ps(
                    _mm256_loadu_ps(src.as_ptr().add(cx)),
                    _mm256_set1_ps(kernel[0]),
                );
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let wl = _mm256_set1_ps(weight);
                    let l = _mm256_loadu_ps(src.as_ptr().add(cx - i));
                    let r = _mm256_loadu_ps(src.as_ptr().add(cx + i));
                    acc = if GROUPED {
                        _mm256_add_ps(acc, _mm256_mul_ps(wl, _mm256_add_ps(l, r)))
                    } else {
                        _mm256_add_ps(
                            _mm256_add_ps(acc, _mm256_mul_ps(wl, l)),
                            _mm256_mul_ps(wl, r),
                        )
                    };
                }
                _mm256_storeu_ps(dst.as_mut_ptr().add(row + x), acc);
                x += 8;
            }
            while x < width {
                let cx = prow + x + radius;
                let mut acc = src[cx] * kernel[0];
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let l = src[cx - i];
                    let r = src[cx + i];
                    if GROUPED {
                        acc += weight * (l + r);
                    } else {
                        acc += l * weight;
                        acc += r * weight;
                    }
                }
                dst[row + x] = acc;
                x += 1;
            }
        }
    }
}

/// Vertical convolution over an edge-replicated padded source
/// (`ph = height + 2*radius` rows of `width`): see
/// `hconv_padded_avx2`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn vconv_padded_avx2<const GROUPED: bool>(
    src: &[f32],
    dst: &mut [f32],
    width: usize,
    height: usize,
    kernel: &[f32],
    radius: usize,
) {
    use std::arch::x86_64::*;
    unsafe {
        for y in 0..height {
            let prow = (y + radius) * width;
            let row = y * width;
            let mut x = 0usize;
            while x + 8 <= width {
                let cx = prow + x;
                let mut acc = _mm256_mul_ps(
                    _mm256_loadu_ps(src.as_ptr().add(cx)),
                    _mm256_set1_ps(kernel[0]),
                );
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let wl = _mm256_set1_ps(weight);
                    let up = _mm256_loadu_ps(src.as_ptr().add(cx - i * width));
                    let down = _mm256_loadu_ps(src.as_ptr().add(cx + i * width));
                    acc = if GROUPED {
                        _mm256_add_ps(acc, _mm256_mul_ps(wl, _mm256_add_ps(up, down)))
                    } else {
                        _mm256_add_ps(
                            _mm256_add_ps(acc, _mm256_mul_ps(wl, up)),
                            _mm256_mul_ps(wl, down),
                        )
                    };
                }
                _mm256_storeu_ps(dst.as_mut_ptr().add(row + x), acc);
                x += 8;
            }
            while x < width {
                let cx = prow + x;
                let mut acc = src[cx] * kernel[0];
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let up = src[cx - i * width];
                    let down = src[cx + i * width];
                    if GROUPED {
                        acc += weight * (up + down);
                    } else {
                        acc += up * weight;
                        acc += down * weight;
                    }
                }
                dst[row + x] = acc;
                x += 1;
            }
        }
    }
}

/// Builds an edge-replicated horizontally padded copy of one
/// plane into `pad` (row stride `width + 2*radius`).
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
fn pad_h(src: &[f32], pad: &mut [f32], width: usize, height: usize, radius: usize) {
    let pw = width + 2 * radius;
    for y in 0..height {
        let srow = y * width;
        let prow = y * pw;
        pad[prow + radius..prow + radius + width].copy_from_slice(&src[srow..srow + width]);
        pad[prow..prow + radius].fill(src[srow]);
        pad[prow + radius + width..prow + pw].fill(src[srow + width - 1]);
    }
}

/// Builds an edge-replicated vertically padded copy of one
/// plane into `pad` (row stride `width`, `height + 2*radius`
/// rows).
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
fn pad_v(src: &[f32], pad: &mut [f32], width: usize, height: usize, radius: usize) {
    for yy in 0..height + 2 * radius {
        let sy = yy.saturating_sub(radius).min(height - 1);
        pad[yy * width..(yy + 1) * width].copy_from_slice(&src[sy * width..(sy + 1) * width]);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn blur_alpha_avx2(
    values: &mut [f32],
    width: usize,
    height: usize,
    sigma: f32,
    tmp: &mut Vec<f32>,
) {
    if width == 0 || height == 0 || values.len() < width * height {
        return;
    }
    let kernel = gaussian_kernel(sigma);
    let radius = kernel.len() - 1;
    if radius == 0 {
        return;
    }
    // SAFETY: AVX2 detected by the dispatcher; padded buffers
    // are sized exactly and indices stay within them.
    unsafe {
        ensure_len_f32(tmp, (width + 2 * radius) * height);
        pad_h(values, tmp, width, height, radius);
        hconv_padded_avx2::<true>(
            tmp,
            values,
            width + 2 * radius,
            width,
            height,
            &kernel,
            radius,
        );
        ensure_len_f32(tmp, width * (height + 2 * radius));
        pad_v(values, tmp, width, height, radius);
        vconv_padded_avx2::<true>(tmp, values, width, height, &kernel, radius);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn gaussian_blur_planar_avx2(
    surface: &mut RgbaSurface,
    sigma: f32,
    scratch: &mut BlurScratch,
) {
    use std::arch::x86_64::*;
    unsafe {
        let (width, height) = surface.pixel_dimensions();
        if width == 0 || height == 0 {
            return;
        }
        let kernel = gaussian_kernel(sigma);
        let radius = kernel.len() - 1;
        if radius == 0 {
            return;
        }
        let plane = width * height;
        ensure_len_f32(&mut scratch.planes_a, plane * 4);
        ensure_len_f32(&mut scratch.planes_b, plane * 4);
        deinterleave_planes(surface.pixels(), &mut scratch.planes_a, plane);
        // Horizontal pass per channel over edge-replicated
        // padded planes (separate left/right taps: GROUPED=false
        // matches the scalar surface reference order).
        let pw = width + 2 * radius;
        ensure_len_f32(&mut scratch.planes_pad, 4 * pw * height);
        for (src_c, pad_c) in scratch
            .planes_a
            .chunks(plane)
            .zip(scratch.planes_pad.chunks_mut(pw * height))
        {
            pad_h(src_c, pad_c, width, height, radius);
        }
        for (pad_c, dst_c) in scratch
            .planes_pad
            .chunks(pw * height)
            .zip(scratch.planes_b.chunks_mut(plane))
        {
            hconv_padded_avx2::<false>(pad_c, dst_c, pw, width, height, &kernel, radius);
        }
        // Vertical pass: pad all four planes, then convolute with
        // scalar finalize (identical rounding via clamp255 and
        // the Premultiplied::new alpha clamp, vectorized in the
        // tap loop and the pack).
        let ph = height + 2 * radius;
        let plane_p = width * ph;
        ensure_len_f32(&mut scratch.planes_pad, 4 * plane_p);
        for (src_c, pad_c) in scratch
            .planes_b
            .chunks(plane)
            .zip(scratch.planes_pad.chunks_mut(plane_p))
        {
            pad_v(src_c, pad_c, width, height, radius);
        }
        let (b_rgb, b_alpha) = scratch.planes_pad.split_at_mut(plane_p * 3);
        let (b_rg, b_b) = b_rgb.split_at_mut(plane_p * 2);
        let (b_r, b_g) = b_rg.split_at_mut(plane_p);
        let planes: [&[f32]; 4] = [b_r, b_g, b_b, b_alpha];
        let clamp255 = |v: f32| v.round().clamp(0.0, 255.0) as u8;
        let pixels = surface.pixels_mut();
        for y in 0..height {
            let prow = (y + radius) * width;
            let row = y * width;
            let mut x = 0usize;
            while x + 8 <= width {
                let mut accs = [_mm256_setzero_ps(); 4];
                for c in 0..4 {
                    accs[c] = _mm256_mul_ps(
                        _mm256_loadu_ps(planes[c].as_ptr().add(prow + x)),
                        _mm256_set1_ps(kernel[0]),
                    );
                }
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let wl = _mm256_set1_ps(weight);
                    for c in 0..4 {
                        let up = _mm256_loadu_ps(planes[c].as_ptr().add(prow + x - i * width));
                        let down = _mm256_loadu_ps(planes[c].as_ptr().add(prow + x + i * width));
                        accs[c] =
                            _mm256_add_ps(accs[c], _mm256_mul_ps(wl, _mm256_add_ps(up, down)));
                    }
                }
                // Round half-away (acc >= 0: positive weights over
                // u8-sourced values) via +0.5 and truncation, clamp
                // rgb to alpha in the i32 domain (mirrors
                // `Premultiplied::new`), saturating-pack to RGBA
                // bytes and interleave into pixel order with one
                // per-lane shuffle. Bit-identical to the scalar
                // finalize (verified by the equivalence tests).
                let half = _mm256_set1_ps(0.5);
                let mut ir = [_mm256_setzero_si256(); 4];
                for c in 0..4 {
                    ir[c] = _mm256_cvttps_epi32(_mm256_add_ps(accs[c], half));
                }
                ir[0] = _mm256_min_epi32(ir[0], ir[3]);
                ir[1] = _mm256_min_epi32(ir[1], ir[3]);
                ir[2] = _mm256_min_epi32(ir[2], ir[3]);
                let packed_x = _mm256_packus_epi32(ir[0], ir[1]);
                let packed_y = _mm256_packus_epi32(ir[2], ir[3]);
                let channels = _mm256_packus_epi16(packed_x, packed_y);
                let interleave = _mm256_setr_epi8(
                    0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15, 0, 4, 8, 12, 1, 5, 9, 13,
                    2, 6, 10, 14, 3, 7, 11, 15,
                );
                let px = _mm256_shuffle_epi8(channels, interleave);
                _mm256_storeu_si256(pixels.as_mut_ptr().add(row + x) as *mut __m256i, px);
                x += 8;
            }
            while x < width {
                let idx = prow + x;
                let mut acc = [
                    planes[0][idx] * kernel[0],
                    planes[1][idx] * kernel[0],
                    planes[2][idx] * kernel[0],
                    planes[3][idx] * kernel[0],
                ];
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let up = idx - i * width;
                    let down = idx + i * width;
                    for c in 0..4 {
                        acc[c] += (planes[c][up] + planes[c][down]) * weight;
                    }
                }
                pixels[row + x] = Premultiplied::new(
                    clamp255(acc[0]),
                    clamp255(acc[1]),
                    clamp255(acc[2]),
                    clamp255(acc[3]),
                );
                x += 1;
            }
        }
    }
}

// ---------------------------------------------------------------------
// NEON kernels (aarch64, runtime-detected; NEON is baseline on
// aarch64 Linux/Android). Mirrors of the AVX2 padded kernels at
// 128-bit width: same accumulation order and grouping with
// separate mul+add (never FMA), so results are bit-identical to
// the scalar reference. Interior blocks are 4 pixels wide;
// tails use the same scalar formulas.
// ---------------------------------------------------------------------

/// Deinterleaves premultiplied pixels into four f32 planes
/// (shared by the AVX2 and NEON planar paths).
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
fn deinterleave_planes(pixels: &[Premultiplied], out: &mut [f32], plane: usize) {
    for (i, p) in pixels.iter().enumerate() {
        out[i] = f32::from(p.r);
        out[plane + i] = f32::from(p.g);
        out[2 * plane + i] = f32::from(p.b);
        out[3 * plane + i] = f32::from(p.a);
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn hconv_padded_neon<const GROUPED: bool>(
    src: &[f32],
    dst: &mut [f32],
    pw: usize,
    width: usize,
    height: usize,
    kernel: &[f32],
    radius: usize,
) {
    use std::arch::aarch64::*;
    // SAFETY: padded source layout (pw = width + 2*radius);
    // block/tap indices stay inside the padded rows by
    // construction (cx +/- i within [0, pw) for x < width).
    unsafe {
        for y in 0..height {
            let prow = y * pw;
            let row = y * width;
            let mut x = 0usize;
            while x + 4 <= width {
                let cx = prow + x + radius;
                let mut acc = vmulq_f32(vld1q_f32(src.as_ptr().add(cx)), vdupq_n_f32(kernel[0]));
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let wl = vdupq_n_f32(weight);
                    let l = vld1q_f32(src.as_ptr().add(cx - i));
                    let r = vld1q_f32(src.as_ptr().add(cx + i));
                    acc = if GROUPED {
                        vaddq_f32(acc, vmulq_f32(wl, vaddq_f32(l, r)))
                    } else {
                        vaddq_f32(vaddq_f32(acc, vmulq_f32(wl, l)), vmulq_f32(wl, r))
                    };
                }
                vst1q_f32(dst.as_mut_ptr().add(row + x), acc);
                x += 4;
            }
            while x < width {
                let cx = prow + x + radius;
                let mut acc = src[cx] * kernel[0];
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let l = src[cx - i];
                    let r = src[cx + i];
                    if GROUPED {
                        acc += weight * (l + r);
                    } else {
                        acc += l * weight;
                        acc += r * weight;
                    }
                }
                dst[row + x] = acc;
                x += 1;
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn vconv_padded_neon<const GROUPED: bool>(
    src: &[f32],
    dst: &mut [f32],
    width: usize,
    height: usize,
    kernel: &[f32],
    radius: usize,
) {
    use std::arch::aarch64::*;
    // SAFETY: padded source has height + 2*radius rows; tap
    // row offsets stay inside it for every output row.
    unsafe {
        for y in 0..height {
            let prow = (y + radius) * width;
            let row = y * width;
            let mut x = 0usize;
            while x + 4 <= width {
                let cx = prow + x;
                let mut acc = vmulq_f32(vld1q_f32(src.as_ptr().add(cx)), vdupq_n_f32(kernel[0]));
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let wl = vdupq_n_f32(weight);
                    let up = vld1q_f32(src.as_ptr().add(cx - i * width));
                    let down = vld1q_f32(src.as_ptr().add(cx + i * width));
                    acc = if GROUPED {
                        vaddq_f32(acc, vmulq_f32(wl, vaddq_f32(up, down)))
                    } else {
                        vaddq_f32(vaddq_f32(acc, vmulq_f32(wl, up)), vmulq_f32(wl, down))
                    };
                }
                vst1q_f32(dst.as_mut_ptr().add(row + x), acc);
                x += 4;
            }
            while x < width {
                let cx = prow + x;
                let mut acc = src[cx] * kernel[0];
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let up = src[cx - i * width];
                    let down = src[cx + i * width];
                    if GROUPED {
                        acc += weight * (up + down);
                    } else {
                        acc += up * weight;
                        acc += down * weight;
                    }
                }
                dst[row + x] = acc;
                x += 1;
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn blur_alpha_neon(
    values: &mut [f32],
    width: usize,
    height: usize,
    sigma: f32,
    tmp: &mut Vec<f32>,
) {
    if width == 0 || height == 0 || values.len() < width * height {
        return;
    }
    let kernel = gaussian_kernel(sigma);
    let radius = kernel.len() - 1;
    if radius == 0 {
        return;
    }
    // SAFETY: NEON detected by dispatcher; padded buffers are
    // sized exactly and indices stay within them.
    unsafe {
        ensure_len_f32(tmp, (width + 2 * radius) * height);
        pad_h(values, tmp, width, height, radius);
        hconv_padded_neon::<true>(
            tmp,
            values,
            width + 2 * radius,
            width,
            height,
            &kernel,
            radius,
        );
        ensure_len_f32(tmp, width * (height + 2 * radius));
        pad_v(values, tmp, width, height, radius);
        vconv_padded_neon::<true>(tmp, values, width, height, &kernel, radius);
    }
}

/// NEON rounding+clamp for one V-pass block (KPA-01B
/// verification): `acc + 0.5` then FCVTZU truncation equals
/// scalar round-half-away for acc >= 0 (blur accumulators are
/// sums of positive weights over u8-sourced values, so this
/// holds; values >255 clamp identically in both). RGB lanes
/// are then min-clamped to the alpha lane and to 255,
/// mirroring `clamp255` + `Premultiplied::new`.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn neon_round_clamp(
    accs: [std::arch::aarch64::float32x4_t; 4],
    half: std::arch::aarch64::float32x4_t,
    max255: std::arch::aarch64::uint32x4_t,
) -> [std::arch::aarch64::uint32x4_t; 4] {
    use std::arch::aarch64::*;
    // Pure register arithmetic; NEON is baseline on the
    // targeted aarch64 platforms (the dispatcher additionally
    // detects it), so no unsafe block is needed here.
    let mut ir = [vdupq_n_u32(0); 4];
    for c in 0..4 {
        ir[c] = vcvtq_u32_f32(vaddq_f32(accs[c], half));
    }
    ir[0] = vminq_u32(ir[0], ir[3]);
    ir[1] = vminq_u32(ir[1], ir[3]);
    ir[2] = vminq_u32(ir[2], ir[3]);
    for c in 0..4 {
        ir[c] = vminq_u32(ir[c], max255);
    }
    ir
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn gaussian_blur_planar_neon(
    surface: &mut RgbaSurface,
    sigma: f32,
    scratch: &mut BlurScratch,
) {
    use std::arch::aarch64::*;
    // SAFETY: NEON detected by dispatcher; all loads/stores
    // are in-bounds by the padded-layout invariants (see the
    // AVX2 twin), and finalize reads only values it stored.
    unsafe {
        let (width, height) = surface.pixel_dimensions();
        if width == 0 || height == 0 {
            return;
        }
        let kernel = gaussian_kernel(sigma);
        let radius = kernel.len() - 1;
        if radius == 0 {
            return;
        }
        let plane = width * height;
        ensure_len_f32(&mut scratch.planes_a, plane * 4);
        ensure_len_f32(&mut scratch.planes_b, plane * 4);
        deinterleave_planes(surface.pixels(), &mut scratch.planes_a, plane);
        // Horizontal pass per channel over edge-replicated
        // padded planes (GROUPED=false matches the scalar
        // surface reference order).
        let pw = width + 2 * radius;
        ensure_len_f32(&mut scratch.planes_pad, 4 * pw * height);
        for (src_c, pad_c) in scratch
            .planes_a
            .chunks(plane)
            .zip(scratch.planes_pad.chunks_mut(pw * height))
        {
            pad_h(src_c, pad_c, width, height, radius);
        }
        for (pad_c, dst_c) in scratch
            .planes_pad
            .chunks(pw * height)
            .zip(scratch.planes_b.chunks_mut(plane))
        {
            hconv_padded_neon::<false>(pad_c, dst_c, pw, width, height, &kernel, radius);
        }
        // Vertical pass over padded planes with NEON finalize:
        // round-half-away via +0.5 and FCVTZU truncation
        // (acc >= 0: positive weights over u8-sourced values),
        // rgb clamped to alpha and to 255 in the u32 domain
        // (mirrors clamp255 + Premultiplied::new exactly).
        let ph = height + 2 * radius;
        let plane_p = width * ph;
        ensure_len_f32(&mut scratch.planes_pad, 4 * plane_p);
        for (src_c, pad_c) in scratch
            .planes_b
            .chunks(plane)
            .zip(scratch.planes_pad.chunks_mut(plane_p))
        {
            pad_v(src_c, pad_c, width, height, radius);
        }
        let (b_rgb, b_alpha) = scratch.planes_pad.split_at_mut(plane_p * 3);
        let (b_rg, b_b) = b_rgb.split_at_mut(plane_p * 2);
        let (b_r, b_g) = b_rg.split_at_mut(plane_p);
        let planes: [&[f32]; 4] = [b_r, b_g, b_b, b_alpha];
        let clamp255 = |v: f32| v.round().clamp(0.0, 255.0) as u8;
        let pixels = surface.pixels_mut();
        let half = vdupq_n_f32(0.5);
        let max255 = vdupq_n_u32(255);
        for y in 0..height {
            let prow = (y + radius) * width;
            let row = y * width;
            let mut x = 0usize;
            while x + 4 <= width {
                let mut accs = [vdupq_n_f32(0.0); 4];
                for c in 0..4 {
                    accs[c] = vmulq_f32(
                        vld1q_f32(planes[c].as_ptr().add(prow + x)),
                        vdupq_n_f32(kernel[0]),
                    );
                }
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let wl = vdupq_n_f32(weight);
                    for c in 0..4 {
                        let up = vld1q_f32(planes[c].as_ptr().add(prow + x - i * width));
                        let down = vld1q_f32(planes[c].as_ptr().add(prow + x + i * width));
                        accs[c] = vaddq_f32(accs[c], vmulq_f32(wl, vaddq_f32(up, down)));
                    }
                }
                // SAFETY: NEON detected by the dispatcher;
                // pure register arithmetic (see helper docs).
                let ir = neon_round_clamp(accs, half, max255);
                let mut stacks = [[0u32; 4]; 4];
                for c in 0..4 {
                    vst1q_u32(stacks[c].as_mut_ptr(), ir[c]);
                }
                for lane in 0..4 {
                    pixels[row + x + lane] = Premultiplied::new(
                        stacks[0][lane] as u8,
                        stacks[1][lane] as u8,
                        stacks[2][lane] as u8,
                        stacks[3][lane] as u8,
                    );
                }
                x += 4;
            }
            while x < width {
                let idx = prow + x;
                let mut acc = [
                    planes[0][idx] * kernel[0],
                    planes[1][idx] * kernel[0],
                    planes[2][idx] * kernel[0],
                    planes[3][idx] * kernel[0],
                ];
                for (i, &weight) in kernel.iter().enumerate().skip(1) {
                    let up = idx - i * width;
                    let down = idx + i * width;
                    for c in 0..4 {
                        acc[c] += (planes[c][up] + planes[c][down]) * weight;
                    }
                }
                pixels[row + x] = Premultiplied::new(
                    clamp255(acc[0]),
                    clamp255(acc[1]),
                    clamp255(acc[2]),
                    clamp255(acc[3]),
                );
                x += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ColorA;

    fn solid(width: usize, height: usize, color: ColorA) -> RgbaSurface {
        let mut surface = RgbaSurface::new_transparent_physical(width, height).unwrap();
        let premult = color.premultiplied();
        for pixel in surface.pixels_mut() {
            *pixel = premult;
        }
        surface
    }

    #[test]
    fn kernel_is_normalized_and_symmetric() {
        let kernel = gaussian_kernel(2.0);
        let total: f32 = kernel.iter().sum::<f32>() * 2.0 - kernel[0];
        assert!((total - 1.0).abs() < 1e-6, "kernel energy = {total}");
        assert_eq!(kernel.len(), 7); // radius ceil(3*2) = 6
        assert!(kernel.windows(2).all(|w| w[0] > w[1]), "center-heavy");
    }

    #[test]
    fn tiny_sigma_is_identity_not_nan() {
        // MAT-11 regression: sigma^2 underflowed f32 to 0,
        // making the center weight exp(0/0) = NaN and
        // poisoning the whole kernel (a white rect blurred
        // to solid background at sigma = 1e-30).
        for sigma in [1e-30f32, 1e-20, 1e-12, 0.01, 0.025] {
            let kernel = gaussian_kernel(sigma);
            assert_eq!(kernel, vec![1.0], "sigma={sigma}");
        }
        // Just above the underflow threshold the neighbor
        // tap is real again (exp(-1/(2*0.5^2)) = e^-2).
        let kernel = gaussian_kernel(0.5);
        assert_eq!(kernel.len(), 3, "radius ceil(3*0.5) = 2");
        assert!(kernel.iter().all(|w| w.is_finite() && *w > 0.0));
        assert!(kernel.windows(2).all(|w| w[0] > w[1]));
        let total: f32 = kernel.iter().sum::<f32>() * 2.0 - kernel[0];
        assert!((total - 1.0).abs() < 1e-6, "energy = {total}");
    }

    #[test]
    fn kernel_weights_match_f64_reference() {
        // Weights are generated in f64 and narrowed once:
        // each tap must match the independently computed
        // normalized f64 Gaussian to f32 rounding.
        let sigma = 2.0f64;
        let radius = 6usize;
        let raw: Vec<f64> = (0..=radius)
            .map(|i| (-(i as f64) * (i as f64) / (2.0 * sigma * sigma)).exp())
            .collect();
        let total: f64 = raw.iter().sum::<f64>() * 2.0 - raw[0];
        let kernel = gaussian_kernel(2.0);
        assert_eq!(kernel.len(), radius + 1);
        for (got, want) in kernel.iter().zip(raw.iter().map(|w| w / total)) {
            assert!((*got as f64 - want).abs() < 1e-7, "got {got} want {want}");
        }
    }

    #[test]
    fn tiny_sigma_blur_leaves_surface_unchanged() {
        // End-to-end MAT-11 fixture through the public blur
        // path: previously every pixel became background.
        let mut surface = solid(8, 8, ColorA::new(255, 255, 255, 255));
        let before = surface.pixels().to_vec();
        gaussian_blur_scratch(&mut surface, 1e-30, &mut BlurScratch::new());
        assert_eq!(surface.pixels(), before.as_slice());
        gaussian_blur_scratch(&mut surface, 0.01, &mut BlurScratch::new());
        assert_eq!(surface.pixels(), before.as_slice());
    }

    #[test]
    fn sigma_zero_and_non_finite_are_identity() {
        let mut surface = solid(5, 5, ColorA::new(200, 100, 50, 128));
        let before = surface.pixels().to_vec();
        gaussian_blur_scratch(&mut surface, 0.0, &mut BlurScratch::new());
        gaussian_blur_scratch(&mut surface, f32::NAN, &mut BlurScratch::new());
        gaussian_blur_scratch(&mut surface, f32::INFINITY, &mut BlurScratch::new());
        assert_eq!(surface.pixels(), before.as_slice());
    }

    #[test]
    fn uniform_image_is_unchanged_by_blur() {
        // Energy conservation: a flat field blurs to itself.
        let mut surface = solid(16, 16, ColorA::new(90, 160, 220, 200));
        gaussian_blur_scratch(&mut surface, 3.0, &mut BlurScratch::new());
        for pixel in surface.pixels() {
            let straight = pixel.to_color_a();
            assert!((i32::from(straight.r) - 90).abs() <= 1, "{pixel:?}");
            assert!((i32::from(straight.a) - 200).abs() <= 1, "{pixel:?}");
        }
    }

    #[test]
    fn impulse_spreads_symmetrically_without_halo() {
        // Single white pixel on transparent black: after blur the
        // center keeps the most alpha, the field stays symmetric,
        // and no channel exceeds its alpha (premultiplied sanity).
        let mut surface = RgbaSurface::new_transparent_physical(9, 9).unwrap();
        surface.set_premult(4, 4, Premultiplied::from_rgb(crate::Color(255, 255, 255)));
        gaussian_blur_scratch(&mut surface, 1.5, &mut BlurScratch::new());
        let center = surface.premult_at(4, 4);
        // 2-D center weight is kernel[0]^2 (~0.27^2 for sigma
        // 1.5), so alpha lands near 18: spread, but not flat.
        assert!(
            center.a >= 10 && center.a <= 40,
            "center alpha = {}",
            center.a
        );
        assert!(
            center.a > surface.premult_at(3, 4).a,
            "center dominates neighbors"
        );
        assert_eq!(surface.premult_at(3, 4), surface.premult_at(5, 4));
        assert_eq!(surface.premult_at(4, 3), surface.premult_at(4, 5));
        assert_eq!(surface.premult_at(3, 3), surface.premult_at(5, 5));
        for pixel in surface.pixels() {
            assert!(pixel.r <= pixel.a && pixel.g <= pixel.a && pixel.b <= pixel.a);
        }
        // Far corner: untouched transparent.
        assert_eq!(surface.premult_at(0, 0), Premultiplied::TRANSPARENT);
    }

    /// Deterministic pseudo-random surface (LCG) in valid
    /// premultiplied form (channels clamped to alpha).
    fn noisy(width: usize, height: usize, seed: u32) -> RgbaSurface {
        let mut surface = RgbaSurface::new_transparent_physical(width, height).unwrap();
        let mut state = seed;
        let mut next = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        for pixel in surface.pixels_mut() {
            let a = next();
            *pixel = Premultiplied::new(next(), next(), next(), a);
        }
        surface
    }

    #[test]
    fn dispatched_blur_matches_scalar_reference_exactly() {
        // On AVX2 machines this compares SIMD vs scalar output
        // byte-for-byte; elsewhere it compares the scalar path
        // against itself (still a regression pin).
        for (w, h) in [
            (1usize, 1usize),
            (3, 2),
            (7, 5),
            (16, 16),
            (31, 17),
            (64, 48),
        ] {
            for sigma in [0.5f32, 1.5, 3.0, 10.0] {
                let mut via_dispatch = noisy(w, h, 0xC0FFEE);
                let mut via_scalar = noisy(w, h, 0xC0FFEE);
                gaussian_blur_scratch(&mut via_dispatch, sigma, &mut BlurScratch::new());
                gaussian_blur_scalar_aos(&mut via_scalar, sigma, &mut Vec::new());
                assert_eq!(
                    via_dispatch.pixels(),
                    via_scalar.pixels(),
                    "gaussian {w}x{h} sigma={sigma}"
                );
            }
        }
    }

    #[test]
    fn dispatched_blur_alpha_matches_scalar_reference_exactly() {
        for (w, h) in [(1usize, 1usize), (5, 3), (16, 16), (33, 19)] {
            for sigma in [0.7f32, 2.5, 10.0] {
                let mut state = 0xBEE5u32;
                let base: Vec<f32> = (0..w * h)
                    .map(|_| {
                        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        (state >> 24) as f32 / 255.0
                    })
                    .collect();
                let mut via_dispatch = base.clone();
                let mut via_scalar = base;
                blur_alpha_scratch(&mut via_dispatch, w, h, sigma, &mut Vec::new());
                blur_alpha_scalar(&mut via_scalar, w, h, sigma, &mut Vec::new());
                let db: Vec<u32> = via_dispatch.iter().map(|v| v.to_bits()).collect();
                let sb: Vec<u32> = via_scalar.iter().map(|v| v.to_bits()).collect();
                assert_eq!(db, sb, "blur_alpha {w}x{h} sigma={sigma}");
            }
        }
    }

    #[test]
    #[ignore = "performance probe: run in release with --ignored"]
    fn blur_alpha_perf_probe() {
        let (w, h) = (512usize, 512usize);
        let mut state = 0xBEE5u32;
        let base: Vec<f32> = (0..w * h)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as f32 / 255.0
            })
            .collect();
        for sigma in [2.0f32, 8.0, 20.0] {
            let mut values = base.clone();
            let mut tmp = Vec::new();
            // Warmup + best-of-5 timing.
            blur_alpha_scratch(&mut values, w, h, sigma, &mut tmp);
            let mut best = std::time::Duration::MAX;
            for _ in 0..5 {
                let mut values = base.clone();
                let start = std::time::Instant::now();
                blur_alpha_scratch(&mut values, w, h, sigma, &mut tmp);
                best = best.min(start.elapsed());
                std::hint::black_box(&values);
            }
            println!(
                "blur_alpha {w}x{h} sigma={sigma}: {:.3} ms",
                best.as_secs_f64() * 1e3
            );
        }
    }

    #[test]
    fn large_sigma_box_approximation_tracks_gaussian() {
        // Above the radius threshold the alpha path uses
        // three sliding box passes; the result must track
        // the exact Gaussian closely (soft-edge use).
        for (w, h, seed) in [(64usize, 48usize, 0xBEE5u32), (33, 19, 0xC0FFEE)] {
            let mut state = seed;
            let base: Vec<f32> = (0..w * h)
                .map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state >> 24) as f32 / 255.0
                })
                .collect();
            let mut via_dispatch = base.clone();
            let mut via_scalar = base;
            blur_alpha_scratch(&mut via_dispatch, w, h, 20.0, &mut Vec::new());
            blur_alpha_scalar(&mut via_scalar, w, h, 20.0, &mut Vec::new());
            let max_diff = via_dispatch
                .iter()
                .zip(via_scalar.iter())
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            // Worst case is white noise (maximal high
            // frequency); smooth silhouettes track far
            // closer (asserted below).
            assert!(
                max_diff <= 0.075,
                "box approximation at {w}x{h} sigma=20: max_diff={max_diff}"
            );
        }
        // Smooth field (a soft step edge): the case shadows
        // actually present. Must track the Gaussian tightly.
        let (w, h) = (128usize, 64usize);
        let smooth: Vec<f32> = (0..w * h)
            .map(|i| {
                let x = (i % w) as f32 / w as f32;
                let t = x.clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            })
            .collect();
        let mut via_dispatch = smooth.clone();
        let mut via_scalar = smooth;
        blur_alpha_scratch(&mut via_dispatch, w, h, 20.0, &mut Vec::new());
        blur_alpha_scalar(&mut via_scalar, w, h, 20.0, &mut Vec::new());
        let max_diff = via_dispatch
            .iter()
            .zip(via_scalar.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_diff <= 0.015,
            "box approximation on smooth field: max_diff={max_diff}"
        );
    }

    #[test]
    fn scratch_trim_releases_excess_capacity() {
        // KPA-09A: after a large request, a small one leaves
        // mostly-unused capacity; trim (lifecycle points only)
        // releases it down to the used length.
        let mut v: Vec<f32> = Vec::new();
        ensure_len_f32(&mut v, 5_000_000);
        assert!(v.capacity() >= 5_000_000);
        ensure_len_f32(&mut v, 16);
        assert!(v.capacity() >= 5_000_000, "capacity retained before trim");
        trim_scratch_vec(&mut v);
        assert!(
            v.capacity() <= 2 * 1024,
            "capacity after trim = {}",
            v.capacity()
        );

        #[cfg(target_arch = "x86_64")]
        {
            let mut scratch = BlurScratch::new();
            ensure_len_f32(&mut scratch.planes_a, 5_000_000);
            ensure_len_f32(&mut scratch.planes_a, 16);
            scratch.trim();
            assert!(
                scratch.planes_a.capacity() <= 2 * 1024,
                "planes_a capacity after trim = {}",
                scratch.planes_a.capacity()
            );
        }
    }

    /// KPA-01B: NEON finalize rounding must match scalar
    /// round-half-away at, below and above every .5 boundary
    /// (runs on aarch64 targets; compiled out elsewhere).
    #[cfg(target_arch = "aarch64")]
    #[test]
    fn neon_rounding_matches_scalar_at_boundaries() {
        use std::arch::aarch64::*;
        let mut values: Vec<f32> = Vec::new();
        for k in 0..=255u32 {
            let base = k as f32;
            values.push(base.next_down());
            values.push(base + 0.5);
            values.push((base + 0.5).next_up());
            values.push(base);
        }
        values.push(255.6);
        values.push(300.0);
        values.push(1.0e30);
        // SAFETY: NEON is baseline on aarch64; pure register
        // arithmetic on local stack arrays.
        unsafe {
            let half = vdupq_n_f32(0.5);
            let max255 = vdupq_n_u32(255);
            for chunk in values.chunks(4) {
                let mut accs = [vdupq_n_f32(0.0); 4];
                let mut expected = [0u32; 4];
                let mut lanes = [0.0f32; 4];
                for (i, &v) in chunk.iter().enumerate() {
                    expected[i] = v.round().clamp(0.0, 255.0) as u32;
                    lanes[i] = v;
                }
                accs[0] = vld1q_f32(lanes.as_ptr());
                // Same value in every channel: alpha-min is identity.
                accs[1] = accs[0];
                accs[2] = accs[0];
                accs[3] = accs[0];
                // SAFETY: NEON is baseline on aarch64; pure
                // register arithmetic in the helper.
                let ir = unsafe { neon_round_clamp(accs, half, max255) };
                let mut got = [0u32; 4];
                vst1q_u32(got.as_mut_ptr(), ir[0]);
                for i in 0..chunk.len() {
                    assert_eq!(got[i], expected[i], "value {} lane {}", chunk[i], i);
                }
            }
        }
    }

    #[test]
    fn blur_alpha_preserves_flat_field() {
        let mut values = vec![0.5f32; 8 * 8];
        blur_alpha_scratch(&mut values, 8, 8, 2.0, &mut Vec::new());
        assert!(values.iter().all(|v| (v - 0.5).abs() < 1e-5));
    }
}
