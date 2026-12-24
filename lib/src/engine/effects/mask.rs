//! Opacity masks at layer composite time.
//!
//! A mask entry is resolved once, when pushed: gradient masks
//! stay analytic (sampled per pixel in device logical space),
//! path masks are rasterized into a bounded alpha surface in
//! device physical pixels. Applying a mask multiplies each
//! finished layer pixel's premultiplied channels by the mask
//! factor exactly once — no repeated coverage multiplication
//! at shared edges, and the regular clip semantics of earlier
//! phases are untouched (masks compose with clips, they do
//! not replace them).

use crate::core::{Brush, GradientStop, Paint, Point, Transform2D};

use super::super::surface::RgbaSurface;

/// How a gradient mask paint maps between device logical
/// space and its local gradient space (KMF.3-H).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum GradientInverse {
    /// Paint already in device logical space (identity
    /// transform or direct test constructions).
    Identity,
    /// Device-to-local inverse of the paint's transform.
    Inverse(Transform2D),
    /// Singular transform: sampling falls back to the
    /// local origin point (matching the CPU fill path).
    Singular,
}

/// True when the linear part is a similarity (uniform
/// scale with optional rotation/reflection): only then is
/// device-endpoint projection equal to local `t`.
fn is_similarity(m: &Transform2D) -> bool {
    let n1 = m.a * m.a + m.b * m.b;
    let n2 = m.c * m.c + m.d * m.d;
    let dot = m.a * m.c + m.b * m.d;
    let scale = n1.max(n2);
    scale > 0.0 && scale.is_finite() && (n1 - n2).abs() <= 1e-6 * scale && dot.abs() <= 1e-6 * scale
}

/// Device-space endpoints for the linear fast path, where
/// mathematically valid (identity or similarity inverse);
/// `None` forces exact per-pixel local sampling.
fn fast_path_endpoints(paint: &Paint, state: &GradientInverse) -> Option<(Point, Point)> {
    let Brush::LinearGradientMulti { from, to, .. } = &paint.brush else {
        return None;
    };
    match state {
        GradientInverse::Identity => Some((*from, *to)),
        GradientInverse::Inverse(inv) if is_similarity(inv) => inv
            .inverse()
            .map(|fwd| (fwd.map_point(*from), fwd.map_point(*to))),
        _ => None,
    }
}

#[derive(Clone)]
pub(crate) enum MaskEntry {
    /// Analytic gradient alpha. `paint` is in local space;
    /// `GradientInverse` maps device logical points back to
    /// local space for sampling (KMF.3/KMF.3-H).
    Gradient(Paint, GradientInverse),
    /// Rasterized path coverage (device physical space).
    Raster {
        origin_x: i64,
        origin_y: i64,
        width: usize,
        height: usize,
        alphas: Vec<u8>,
    },
}

/// Alpha channel of `interpolate_stops` for a multi-stop
/// linear gradient, with identical per-pixel arithmetic
/// (premultiplied alpha is the stop alpha identity).
fn gradient_alpha_at(stops: &[GradientStop], t: f32) -> u8 {
    if stops.is_empty() {
        return 0;
    }
    let t = t.clamp(0.0, 1.0);
    if t <= stops[0].position || stops.len() == 1 {
        return stops[0].alpha;
    }
    if t >= stops[stops.len() - 1].position {
        return stops[stops.len() - 1].alpha;
    }
    for window in stops.windows(2) {
        let (a, b) = (&window[0], &window[1]);
        if t >= a.position && t <= b.position {
            let span = b.position - a.position;
            let local = if span > 0.0 {
                (t - a.position) / span
            } else {
                0.0
            };
            return (f32::from(a.alpha) + (f32::from(b.alpha) - f32::from(a.alpha)) * local)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
    stops[stops.len() - 1].alpha
}

/// Precomputed two-stop gradient constants for the AVX2 row
/// kernel (axis/denominator/stop endpoints hoisted out of
/// the per-pixel loop; values identical to the scalar path).
#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
struct Gradient2Stop {
    from_x: f32,
    axis_x: f32,
    row_term: f32,
    len2: f32,
    p0: f32,
    p1: f32,
    a0: u8,
    a1: u8,
}

/// AVX2 evaluation of a two-stop linear gradient alpha over
/// one row segment: `logical_xs[x0..x0+8]` against the axis
/// constants, returning alpha factors. Division and lerp use
/// IEEE-exact vector ops in the same order as the scalar path
/// (bit-identical); stop-edge selections use blends mirroring
/// `interpolate_stops` branch order.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn gradient_alpha_2stop_avx2(
    logical_xs: &[f32],
    x0: usize,
    params: &Gradient2Stop,
    out: &mut [i32; 8],
) {
    let Gradient2Stop {
        from_x,
        axis_x,
        row_term,
        len2,
        p0,
        p1,
        a0,
        a1,
    } = *params;
    use std::arch::x86_64::*;
    unsafe {
        let lx = _mm256_loadu_ps(logical_xs.as_ptr().add(x0));
        let rel = _mm256_sub_ps(lx, _mm256_set1_ps(from_x));
        let dot = _mm256_add_ps(
            _mm256_mul_ps(rel, _mm256_set1_ps(axis_x)),
            _mm256_set1_ps(row_term),
        );
        let t = _mm256_div_ps(dot, _mm256_set1_ps(len2));
        let tc = _mm256_min_ps(_mm256_max_ps(t, _mm256_setzero_ps()), _mm256_set1_ps(1.0));
        let span = p1 - p0;
        let local = _mm256_div_ps(_mm256_sub_ps(tc, _mm256_set1_ps(p0)), _mm256_set1_ps(span));
        let a0f = f32::from(a0);
        let a1f = f32::from(a1);
        let lerp = _mm256_add_ps(
            _mm256_set1_ps(a0f),
            _mm256_mul_ps(local, _mm256_set1_ps(a1f - a0f)),
        );
        let mut alpha = _mm256_cvttps_epi32(_mm256_add_ps(lerp, _mm256_set1_ps(0.5)));
        let ge_last = _mm256_cmp_ps(tc, _mm256_set1_ps(p1), _CMP_GE_OQ);
        alpha = _mm256_blendv_epi8(
            alpha,
            _mm256_set1_epi32(i32::from(a1)),
            _mm256_castps_si256(ge_last),
        );
        let le_first = _mm256_cmp_ps(tc, _mm256_set1_ps(p0), _CMP_LE_OQ);
        alpha = _mm256_blendv_epi8(
            alpha,
            _mm256_set1_epi32(i32::from(a0)),
            _mm256_castps_si256(le_first),
        );
        _mm256_storeu_si256(out.as_mut_ptr() as *mut __m256i, alpha);
    }
}

/// Fills `out` with per-column alpha factors for one row of
/// a two-stop linear gradient (AVX2 blocks + scalar tail with
/// the identical scalar formula).
#[cfg(target_arch = "x86_64")]
fn gradient_factors_2stop_avx2(
    logical_xs: &[f32],
    from_x: f32,
    axis_x: f32,
    row_term: f32,
    len2: f32,
    stops: &[GradientStop],
    out: &mut Vec<u8>,
) {
    out.clear();
    out.resize(logical_xs.len(), 0);
    let (p0, p1) = (stops[0].position, stops[1].position);
    let (a0, a1) = (stops[0].alpha, stops[1].alpha);
    let mut x = 0usize;
    while x + 8 <= logical_xs.len() {
        let mut tmp = [0i32; 8];
        // SAFETY: AVX2 detected by the caller; x+8 <= len and
        // the kernel only reads logical_xs[x..x+8].
        unsafe {
            gradient_alpha_2stop_avx2(
                logical_xs,
                x,
                &Gradient2Stop {
                    from_x,
                    axis_x,
                    row_term,
                    len2,
                    p0,
                    p1,
                    a0,
                    a1,
                },
                &mut tmp,
            );
        }
        for lane in 0..8 {
            out[x + lane] = tmp[lane] as u8;
        }
        x += 8;
    }
    while x < logical_xs.len() {
        let t = ((logical_xs[x] - from_x) * axis_x + row_term) / len2;
        out[x] = gradient_alpha_at(stops, t);
        x += 1;
    }
}

impl MaskEntry {
    /// Mask factor at a device pixel given in both physical
    /// (raster masks) and logical (gradient masks) coordinates.
    pub(crate) fn factor_at(&self, device_physical: (i64, i64), device_logical: Point) -> u8 {
        match self {
            MaskEntry::Gradient(paint, inverse) => match inverse {
                GradientInverse::Identity => paint.sample_alpha(device_logical),
                GradientInverse::Inverse(inv) => paint.sample_alpha(inv.map_point(device_logical)),
                GradientInverse::Singular => paint.sample_alpha(paint.gradient_origin()),
            },
            MaskEntry::Raster {
                origin_x,
                origin_y,
                width,
                height,
                alphas,
            } => {
                let x = device_physical.0 - *origin_x;
                let y = device_physical.1 - *origin_y;
                if x < 0 || y < 0 || x as usize >= *width || y as usize >= *height {
                    0
                } else {
                    alphas[y as usize * width + x as usize]
                }
            }
        }
    }

    /// Multiplies the surface (whose pixel (0,0) sits at device
    /// physical `origin`) by this mask, once per pixel.
    /// Returns the number of pixels processed.
    pub(crate) fn apply_to(
        &self,
        surface: &mut RgbaSurface,
        origin_x: i64,
        origin_y: i64,
        density: f32,
    ) -> u64 {
        let (width, height) = surface.pixel_dimensions();
        let pixels = surface.pixels_mut();
        match self {
            // Raster masks: row-span iteration over slices (no
            // per-pixel bounds-checked accessors). Semantics
            // match `factor_at` exactly: outside the raster
            // rect the factor is 0 (transparent), inside it
            // scales by the stored alpha.
            MaskEntry::Raster {
                origin_x: mask_x,
                origin_y: mask_y,
                width: mask_w,
                height: mask_h,
                alphas,
            } => {
                for y in 0..height {
                    let row = &mut pixels[y * width..(y + 1) * width];
                    let src_y = origin_y + y as i64 - *mask_y;
                    if src_y < 0 || src_y as usize >= *mask_h {
                        row.fill(crate::core::Premultiplied::TRANSPARENT);
                        continue;
                    }
                    let src_row = src_y as usize * *mask_w;
                    // Surface columns whose device x lands inside
                    // the mask rect: [mask_x-origin_x, +mask_w).
                    let lo = (*mask_x - origin_x).max(0) as usize;
                    let hi = (*mask_x - origin_x + *mask_w as i64)
                        .min(width as i64)
                        .max(0) as usize;
                    if lo > 0 {
                        row[..lo.min(width)].fill(crate::core::Premultiplied::TRANSPARENT);
                    }
                    if hi > lo && lo < width {
                        let src_lo = (origin_x + lo as i64 - *mask_x) as usize;
                        let span = &mut row[lo..hi.min(width)];
                        let factors = &alphas[src_row + src_lo..src_row + src_lo + span.len()];
                        for (pixel, &factor) in span.iter_mut().zip(factors.iter()) {
                            if factor == 0 {
                                *pixel = crate::core::Premultiplied::TRANSPARENT;
                            } else if factor < 255 {
                                *pixel = pixel.scaled(factor);
                            }
                        }
                    }
                    if hi < width {
                        row[hi..].fill(crate::core::Premultiplied::TRANSPARENT);
                    }
                }
            }
            MaskEntry::Gradient(paint, inverse_state) => {
                // KPA-06A fast path for multi-stop linear
                // gradients: hoist axis/length and interpolate
                // only the alpha channel (premultiplied alpha is
                // the stop alpha identity). Per-pixel arithmetic
                // (logical point, dot, division, lerp rounding)
                // is identical to `Paint::sample_alpha`, so
                // factors are bit-identical. KMF.3-H: device
                // endpoint projection equals local t ONLY for
                // identity/similarity transforms; general
                // affine transforms take the exact generic
                // per-pixel local-sampling path below.
                let fast_endpoints = fast_path_endpoints(paint, inverse_state);
                if let (Brush::LinearGradientMulti { stops, .. }, Some((from, to))) =
                    (&paint.brush, fast_endpoints)
                {
                    let axis_x = to.x - from.x;
                    let axis_y = to.y - from.y;
                    let len2 = axis_x * axis_x + axis_y * axis_y;
                    let len2_ok = len2 > 0.0 && len2.is_finite();
                    // Logical x per column, computed once with
                    // the exact same division (values reused
                    // across rows are bit-identical).
                    let logical_xs: Vec<f32> = (0..width)
                        .map(|x| ((origin_x + x as i64) as f32 + 0.5) / density)
                        .collect();
                    #[cfg(target_arch = "x86_64")]
                    let avx2_fast = len2_ok
                        && stops.len() == 2
                        && stops[1].position > stops[0].position
                        && std::arch::is_x86_feature_detected!("avx2");
                    #[cfg(not(target_arch = "x86_64"))]
                    let avx2_fast = false;
                    #[cfg(target_arch = "x86_64")]
                    let mut factors: Vec<u8> = Vec::new();
                    for y in 0..height {
                        let row = &mut pixels[y * width..(y + 1) * width];
                        let logical_y = (origin_y + y as i64) as f32 + 0.5;
                        let logical_y = logical_y / density;
                        if avx2_fast {
                            #[cfg(target_arch = "x86_64")]
                            {
                                let row_term = (logical_y - from.y) * axis_y;
                                gradient_factors_2stop_avx2(
                                    &logical_xs,
                                    from.x,
                                    axis_x,
                                    row_term,
                                    len2,
                                    stops,
                                    &mut factors,
                                );
                                for (pixel, &factor) in row.iter_mut().zip(factors.iter()) {
                                    if factor == 0 {
                                        *pixel = crate::core::Premultiplied::TRANSPARENT;
                                    } else if factor < 255 {
                                        *pixel = pixel.scaled(factor);
                                    }
                                }
                                continue;
                            }
                        }
                        for (x, pixel) in row.iter_mut().enumerate() {
                            let logical_x = logical_xs[x];
                            let t = if len2_ok {
                                ((logical_x - from.x) * axis_x + (logical_y - from.y) * axis_y)
                                    / len2
                            } else {
                                0.0
                            };
                            let factor = gradient_alpha_at(stops, t);
                            if factor == 0 {
                                *pixel = crate::core::Premultiplied::TRANSPARENT;
                            } else if factor < 255 {
                                *pixel = pixel.scaled(factor);
                            }
                        }
                    }
                } else {
                    for y in 0..height {
                        let row = &mut pixels[y * width..(y + 1) * width];
                        for (x, pixel) in row.iter_mut().enumerate() {
                            let device = (origin_x + x as i64, origin_y + y as i64);
                            let logical = Point::new(
                                (device.0 as f32 + 0.5) / density,
                                (device.1 as f32 + 0.5) / density,
                            );
                            let factor = self.factor_at(device, logical);
                            if factor == 0 {
                                *pixel = crate::core::Premultiplied::TRANSPARENT;
                            } else if factor < 255 {
                                *pixel = pixel.scaled(factor);
                            }
                        }
                    }
                }
            }
        }
        (width * height) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Color, GradientStop, Premultiplied};

    #[test]
    fn radial_mask_samples_in_local_space_under_anisotropy() {
        // KMF.3/MAT-06: forward diag(4, 1) (inverse 0.25, 1).
        // Device x=20 is local x=5 (t=0.5, mid alpha); the
        // historical center-only mapping kept radius 10 in
        // device space and would already be at t=2 (clamped 0).
        let paint = Paint {
            brush: crate::core::Brush::radial(
                Point::new(0.0, 0.0),
                10.0,
                vec![
                    GradientStop::new(0.0, Color(255, 255, 255)),
                    GradientStop::with_alpha(1.0, Color(255, 255, 255), 0),
                ],
            ),
            ..Paint::default()
        };
        let mask = MaskEntry::Gradient(
            paint,
            GradientInverse::Inverse(Transform2D::from_scale(0.25, 1.0)),
        );
        assert_eq!(mask.factor_at((0, 0), Point::new(0.0, 0.0)), 255);
        let mid = mask.factor_at((20, 0), Point::new(20.0, 0.0));
        assert!(
            (120..=135).contains(&mid),
            "local t=0.5 midpoint alpha: {mid}"
        );
        assert_eq!(mask.factor_at((40, 0), Point::new(40.0, 0.0)), 0);
        // y is unscaled: device y=10 is local t=1.
        assert_eq!(mask.factor_at((0, 10), Point::new(0.0, 10.0)), 0);
    }

    #[test]
    fn linear_mask_under_anisotropy_uses_local_t() {
        // KMF.3-H regression: A = diag(4, 1), a = (0, 0),
        // b = (10, 10), p = (0, 10) -> local t = 0.5.
        // Device-endpoint projection would give 100/1700 =
        // 0.0588 (alpha ~240); exact local sampling gives
        // the midpoint alpha.
        let paint = Paint {
            brush: crate::core::Brush::linear_multi(
                Point::new(0.0, 0.0),
                Point::new(10.0, 10.0),
                vec![
                    GradientStop::new(0.0, Color(255, 255, 255)),
                    GradientStop::with_alpha(1.0, Color(255, 255, 255), 0),
                ],
            ),
            ..Paint::default()
        };
        let mask = MaskEntry::Gradient(
            paint.clone(),
            GradientInverse::Inverse(Transform2D::from_scale(0.25, 1.0)),
        );
        let mid = mask.factor_at((0, 10), Point::new(0.0, 10.0));
        assert!(
            (120..=135).contains(&mid),
            "local t=0.5 midpoint alpha: {mid}"
        );
        // apply_to must match factor_at per pixel (generic
        // exact path under anisotropy).
        let mut surface = RgbaSurface::new_transparent_physical(48, 24).unwrap();
        for px in surface.pixels_mut() {
            *px = Premultiplied::new(200, 100, 50, 200);
        }
        mask.apply_to(&mut surface, 0, 0, 1.0);
        for y in 0..24usize {
            for x in 0..48usize {
                let logical = Point::new(x as f32 + 0.5, y as f32 + 0.5);
                let factor = mask.factor_at((x as i64, y as i64), logical);
                let px = surface.premult_at(x, y);
                let expected = if factor == 0 {
                    Premultiplied::TRANSPARENT
                } else if factor < 255 {
                    Premultiplied::new(200, 100, 50, 200).scaled(factor)
                } else {
                    Premultiplied::new(200, 100, 50, 200)
                };
                assert_eq!(px, expected, "pixel ({x},{y}) factor {factor}");
            }
        }
        let _ = paint;
    }

    #[test]
    fn singular_mask_samples_gradient_origin() {
        // KMF.10A §12: singular transforms sample at the
        // gradient origin (t = 0), matching the GPU
        // zero-covector fallback.
        let linear = MaskEntry::Gradient(
            Paint {
                brush: crate::core::Brush::linear_multi(
                    Point::new(3.0, 4.0),
                    Point::new(13.0, 4.0),
                    vec![
                        GradientStop::new(0.0, Color(255, 255, 255)),
                        GradientStop::with_alpha(1.0, Color(255, 255, 255), 0),
                    ],
                ),
                ..Paint::default()
            },
            GradientInverse::Singular,
        );
        assert_eq!(linear.factor_at((50, 50), Point::new(50.0, 50.0)), 255);
        let radial = MaskEntry::Gradient(
            Paint {
                brush: crate::core::Brush::radial(
                    Point::new(7.0, 9.0),
                    10.0,
                    vec![
                        GradientStop::new(0.0, Color(255, 255, 255)),
                        GradientStop::with_alpha(1.0, Color(255, 255, 255), 0),
                    ],
                ),
                ..Paint::default()
            },
            GradientInverse::Singular,
        );
        assert_eq!(radial.factor_at((50, 50), Point::new(50.0, 50.0)), 255);
    }

    #[test]
    fn gradient_mask_fades_across_the_layer() {
        let mask = MaskEntry::Gradient(
            Paint {
                brush: crate::core::Brush::linear_multi(
                    Point::new(0.0, 0.0),
                    Point::new(10.0, 0.0),
                    vec![
                        GradientStop::new(0.0, Color(255, 255, 255)),
                        GradientStop::with_alpha(1.0, Color(255, 255, 255), 0),
                    ],
                ),
                ..Paint::default()
            },
            GradientInverse::Identity,
        );
        let factor_left = mask.factor_at((0, 0), Point::new(0.0, 5.0));
        let factor_right = mask.factor_at((9, 0), Point::new(9.5, 5.0));
        assert_eq!(factor_left, 255);
        assert!(
            factor_right < 40,
            "right edge should fade out: {factor_right}"
        );
    }

    #[test]
    fn gradient_apply_matches_factor_at_reference() {
        // KPA-06A: the dispatched (AVX2 fast path on capable
        // hosts, scalar fast path otherwise) gradient apply
        // must match the per-pixel `factor_at` reference exactly.
        let paint = Paint {
            brush: crate::core::Brush::LinearGradientMulti {
                from: Point::new(3.0, 5.0),
                to: Point::new(61.0, 37.0),
                stops: vec![
                    GradientStop::new(0.1, Color(255, 255, 255)),
                    GradientStop::with_alpha(0.85, Color(255, 255, 255), 40),
                ],
            },
            ..Paint::default()
        };
        let mask = MaskEntry::Gradient(paint.clone(), GradientInverse::Identity);
        let make = || {
            let mut surface = RgbaSurface::new_transparent_physical(37, 23).unwrap();
            for (i, p) in surface.pixels_mut().iter_mut().enumerate() {
                let a = 40 + (i % 200) as u8;
                *p = Premultiplied::new((i % 251) as u8, (i % 241) as u8, (i % 231) as u8, a);
            }
            surface
        };
        let mut got = make();
        mask.apply_to(&mut got, 4, -3, 2.75);
        let mut expected = make();
        for y in 0..23 {
            for x in 0..37 {
                let device = (4 + x as i64, -3 + y as i64);
                let logical = Point::new(
                    (device.0 as f32 + 0.5) / 2.75,
                    (device.1 as f32 + 0.5) / 2.75,
                );
                let factor = paint.sample_alpha(logical);
                let px = expected.premult_at(x, y);
                let scaled = if factor == 0 {
                    Premultiplied::TRANSPARENT
                } else if factor < 255 {
                    px.scaled(factor)
                } else {
                    px
                };
                expected.set_premult(x, y, scaled);
            }
        }
        assert_eq!(got.pixels(), expected.pixels());
    }

    #[test]
    fn raster_mask_zeroes_outside_and_scales_inside() {
        let mask = MaskEntry::Raster {
            origin_x: 2,
            origin_y: 2,
            width: 2,
            height: 1,
            alphas: vec![255, 128],
        };
        let mut surface = RgbaSurface::new_transparent_physical(6, 3).unwrap();
        for pixel in surface.pixels_mut() {
            *pixel = Premultiplied::from_rgb(Color(255, 255, 255));
        }
        let processed = mask.apply_to(&mut surface, 0, 0, 1.0);
        assert_eq!(processed, 18);
        assert_eq!(surface.premult_at(2, 2).a, 255);
        assert_eq!(surface.premult_at(3, 2).a, 128);
        // Outside the raster bounds the mask is zero.
        assert_eq!(surface.premult_at(0, 0), Premultiplied::TRANSPARENT);
        assert_eq!(surface.premult_at(5, 2), Premultiplied::TRANSPARENT);
    }
}
