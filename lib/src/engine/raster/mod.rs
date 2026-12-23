//! CPU vector rasterizer: executes `DrawPath` commands.
//!
//! A path is transformed to physical pixels, flattened, then
//! either filled through a union coverage mask or stroked
//! (converted to outlines, then the same mask). Compositing
//! happens once per pixel from the mask: coverage × paint
//! opacity × sampled brush alpha are folded together exactly
//! once per factor. The existing fast primitives (rects,
//! images, shadows, text) do not come through here; they keep
//! their optimized paths in `Painter`.
//!
//! The effective clip is an `EffectiveClip`: axis bounds for
//! row skipping plus any rotated regions, tested per pixel
//! center in local space during compositing.

pub(crate) mod curves;
mod mask_cache;
mod scanline;
mod stroke;

pub(in crate::engine) use mask_cache::PathMaskCache;

use crate::core::{FillRule, Paint, PaintStyle, Point, StrokeSpace};
use crate::core::{Path, Transform2D};

#[cfg(test)]
use super::surface::Surface;
use super::surface::{Clip, EffectiveClip, RgbaSurface};

/// Total (transform × density) mapping and its inverse, for
/// evaluating gradients in the path's local logical space.
fn total_mapping(transform: Transform2D, density: f32) -> (Transform2D, Option<Transform2D>) {
    let total = Transform2D::from_scale(density, density).concat(transform);
    (total, total.inverse())
}

/// Largest singular value of the 2x2 linear part (KMF.4
/// affine error bound): `sigma_max^2` is the larger
/// eigenvalue of `A^T A`, computed in f64. Conservative
/// directional stretch bound: `device_error <= sigma_max
/// * local_error` for any local deviation vector.
fn sigma_max(t: Transform2D) -> f64 {
    let (a, b, c, d) = (
        f64::from(t.a),
        f64::from(t.b),
        f64::from(t.c),
        f64::from(t.d),
    );
    let n1 = a * a + b * b;
    let n2 = c * c + d * d;
    let dot = a * c + b * d;
    let disc = ((n1 - n2) * (n1 - n2) + 4.0 * dot * dot).sqrt();
    ((n1 + n2 + disc) * 0.5).sqrt()
}

/// Stroke outlines in device physical pixels for one
/// `StrokeSpace` (KMF.3, MAT-04) — the single stroke
/// geometry authority shared by the CPU rasterizer and
/// the GPU coverage path.
///
/// `Device` (historical): outlines are built in device
/// space at `width * density * sqrt(|det|)` (fallback 1.0
/// for degenerate determinants). `Local`: the device-
/// flattened contours are mapped back to local space
/// (preserving the existing device-space flattening
/// tolerance), outlined at the authored width, then
/// mapped forward through the full affine — caps and
/// joins transform geometrically. Singular or non-finite
/// totals yield no outline in `Local` mode.
fn stroke_outlines_mode(
    contours_device: &[curves::FlatContour],
    total: Transform2D,
    inverse_total: Option<Transform2D>,
    transform: Transform2D,
    paint: &Paint,
    density: f32,
) -> Vec<curves::FlatContour> {
    match paint.stroke_space {
        StrokeSpace::Device => {
            let det = transform.determinant().abs();
            let linear_scale = det.sqrt();
            let linear_scale = if linear_scale.is_finite() && linear_scale > 0.0 {
                linear_scale
            } else {
                1.0
            };
            stroke::stroke_outlines_detailed(
                contours_device,
                paint.stroke_width * density * linear_scale,
                paint.cap,
                paint.join,
                paint.miter_limit,
                curves::FLATNESS_TOLERANCE,
            )
            .0
        }
        StrokeSpace::Local => {
            let Some(inverse) = inverse_total else {
                return Vec::new();
            };
            if !total.is_finite() {
                return Vec::new();
            }
            let local: Vec<curves::FlatContour> = contours_device
                .iter()
                .map(|c| curves::FlatContour {
                    points: c
                        .points
                        .iter()
                        .map(|&(x, y)| {
                            let p = inverse.map_point(Point::new(x, y));
                            (p.x, p.y)
                        })
                        .collect(),
                    closed: c.closed,
                })
                .collect();
            // KMF.4 affine arc bound: local sagitta budget
            // shrinks by the largest singular value of the
            // total linear part (density included once).
            let arc_tolerance = (f64::from(curves::FLATNESS_TOLERANCE) / sigma_max(total)) as f32;
            let outlines = stroke::stroke_outlines_detailed(
                &local,
                paint.stroke_width,
                paint.cap,
                paint.join,
                paint.miter_limit,
                arc_tolerance,
            )
            .0;
            outlines
                .into_iter()
                .map(|c| curves::FlatContour {
                    points: c
                        .points
                        .iter()
                        .map(|&(x, y)| {
                            let p = total.map_point(Point::new(x, y));
                            (p.x, p.y)
                        })
                        .collect(),
                    closed: c.closed,
                })
                .collect()
        }
    }
}

/// Rasterizes one vector path with `paint` under `transform`,
/// clipped by `clip` (physical axis bounds + rotated regions).
/// Kept for rasterizer tests; runtime CPU draws go through
/// [`PathMaskCache`].
#[cfg(test)]
pub(super) fn draw_path(
    surface: &mut Surface,
    path: &Path,
    transform: Transform2D,
    paint: &Paint,
    clip: &EffectiveClip,
) {
    if paint.opacity == 0 || !paint.is_finite() {
        return;
    }
    let density = surface.density();
    let (width, height) = surface.pixel_dimensions();
    let physical_clip = clip.axis.scaled_f32(density).clamped(width, height);
    if physical_clip.right <= physical_clip.left || physical_clip.bottom <= physical_clip.top {
        return;
    }
    let (total, inverse_total) = total_mapping(transform, density);
    let contours = curves::flatten(path, total, 1.0);

    match paint.style {
        PaintStyle::Fill => {
            let mask = scanline::rasterize_union(&contours, physical_clip, paint.fill_rule);
            scanline::composite_mask(surface, &mask, paint, inverse_total, &clip.rotated);
        }
        PaintStyle::Stroke => {
            let outlines =
                stroke_outlines_mode(&contours, total, inverse_total, transform, paint, density);
            if outlines.is_empty() {
                return;
            }
            let fill_paint = Paint {
                style: PaintStyle::Fill,
                ..paint.clone()
            };
            let mask = scanline::rasterize_union(&outlines, physical_clip, FillRule::NonZero);
            scanline::composite_mask(surface, &mask, &fill_paint, inverse_total, &clip.rotated);
        }
    }
}

/// Shared geometry preparation for one path draw: flattened
/// contours (stroke expanded to outlines) plus the fill rule
/// the coverage must use. `None` means nothing is drawable
/// (transparent paint, empty stroke outlines). This is the
/// single source of geometry for both the CPU scanline
/// rasterizer and the GPU compute coverage path (06D), so
/// curve subdivision tolerance and stroke semantics cannot
/// drift between backends.
fn prepare_contours(
    path: &Path,
    transform: Transform2D,
    paint: &Paint,
    density: f32,
) -> Option<(Vec<curves::FlatContour>, FillRule)> {
    if paint.opacity == 0 || !paint.is_finite() {
        return None;
    }
    let (total, inverse_total) = total_mapping(transform, density);
    let contours = curves::flatten(path, total, 1.0);
    match paint.style {
        PaintStyle::Fill => Some((contours, paint.fill_rule)),
        PaintStyle::Stroke => {
            let outlines =
                stroke_outlines_mode(&contours, total, inverse_total, transform, paint, density);
            if outlines.is_empty() {
                None
            } else {
                Some((outlines, FillRule::NonZero))
            }
        }
    }
}

/// Geometry prepared for GPU coverage generation (06D):
/// mask-local edge segments plus the fill rule. Bounds are
/// computed exactly like the scanline mask (finite contour
/// extent intersected with `clip`, floor/ceil outward), and
/// segments follow scanline semantics: every contour is
/// implicitly closed (last point wraps to first), non-finite
/// endpoints and zero-length segments are dropped.
#[allow(dead_code)] // GPU backend only (feature `vulkan`).
pub(super) struct PathGeometry {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    /// (x0, y0, x1, y1) in mask-local physical pixels.
    pub segments: Vec<(f32, f32, f32, f32)>,
    pub rule: FillRule,
}

/// Prepared contours for one path draw (shared geometry
/// preparation, 06D): the GPU backend consumes these for
/// both coverage routes so flattening/stroke outlining runs
/// exactly once per mask job.
#[allow(dead_code)] // GPU backend only (feature `vulkan`).
pub(super) fn prepare_path_contours(
    path: &Path,
    transform: Transform2D,
    paint: &Paint,
    density: f32,
) -> Option<(Vec<curves::FlatContour>, FillRule)> {
    prepare_contours(path, transform, paint, density)
}

#[allow(dead_code)] // GPU backend only (feature `vulkan`).
pub(super) fn prepare_path_geometry(
    path: &Path,
    transform: Transform2D,
    paint: &Paint,
    density: f32,
    physical: (usize, usize),
    clip: Clip,
) -> Option<PathGeometry> {
    if physical.0 == 0 || physical.1 == 0 {
        return None;
    }
    let (contours, rule) = prepare_contours(path, transform, paint, density)?;
    path_geometry_from_contours(&contours, rule, clip)
}

/// Builds mask-local segments + bounds from prepared
/// contours (bounds semantics identical to the scanline).
#[allow(dead_code)] // GPU backend only (feature `vulkan`).
pub(super) fn path_geometry_from_contours(
    contours: &[curves::FlatContour],
    rule: FillRule,
    clip: Clip,
) -> Option<PathGeometry> {
    let mut bounds: Option<(f32, f32, f32, f32)> = None;
    for contour in contours {
        for &(x, y) in &contour.points {
            if !x.is_finite() || !y.is_finite() {
                continue;
            }
            bounds = Some(match bounds {
                None => (x, y, x, y),
                Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
            });
        }
    }
    let (bx0, by0, bx1, by1) = bounds?;
    let mask_x = (bx0.floor() as i64).max(clip.left as i64).max(0) as usize;
    let mask_y = (by0.floor() as i64).max(clip.top as i64).max(0) as usize;
    let mask_right = (bx1.ceil() as i64).min(clip.right as i64);
    let mask_bottom = (by1.ceil() as i64).min(clip.bottom as i64);
    if mask_right <= mask_x as i64 || mask_bottom <= mask_y as i64 {
        return None;
    }
    let (ox, oy) = (mask_x as f32, mask_y as f32);
    let mut segments = Vec::new();
    for contour in contours {
        let points = &contour.points;
        if points.len() < 2 {
            continue;
        }
        for i in 0..points.len() {
            let (x1, y1) = points[i % points.len()];
            let (x2, y2) = points[(i + 1) % points.len()];
            if !x1.is_finite() || !y1.is_finite() || !x2.is_finite() || !y2.is_finite() {
                continue;
            }
            if x1 == x2 && y1 == y2 {
                continue;
            }
            segments.push((x1 - ox, y1 - oy, x2 - ox, y2 - oy));
        }
    }
    if segments.is_empty() {
        return None;
    }
    Some(PathGeometry {
        x: mask_x,
        y: mask_y,
        width: (mask_right - mask_x as i64) as usize,
        height: (mask_bottom - mask_y as i64) as usize,
        segments,
        rule,
    })
}

/// Rasterizes a path's coverage mask in device physical
/// pixels (fill: the paint's fill rule; stroke: outlines
/// filled NonZero) bounded to `clip` (physical pixels,
/// already clamped to the surface by the caller).
/// Returns (x, y, width, height, coverage 0.0..=1.0
/// row-major). Used by the GPU backend to upload the exact
/// CPU coverage as a texture and composite it on device.
#[allow(dead_code)] // GPU backend only (feature `vulkan`).
pub(super) fn rasterize_path_mask(
    path: &Path,
    transform: Transform2D,
    paint: &Paint,
    density: f32,
    physical: (usize, usize),
    clip: Clip,
) -> (usize, usize, usize, usize, Vec<f32>) {
    let (width, height) = physical;
    if width == 0 || height == 0 {
        return (0, 0, 0, 0, Vec::new());
    }
    let Some((contours, rule)) = prepare_contours(path, transform, paint, density) else {
        return (0, 0, 0, 0, Vec::new());
    };
    rasterize_contours_mask(&contours, rule, clip)
}

/// CPU scanline coverage for prepared contours (the hybrid
/// route's rasterizer; identical semantics to before 06D).
#[allow(dead_code)] // GPU backend only (feature `vulkan`).
pub(super) fn rasterize_contours_mask(
    contours: &[curves::FlatContour],
    rule: FillRule,
    clip: Clip,
) -> (usize, usize, usize, usize, Vec<f32>) {
    let mask = scanline::rasterize_union(contours, clip, rule);
    (mask.x, mask.y, mask.width, mask.height, mask.values)
}

fn translate_contours(
    contours: &[curves::FlatContour],
    dx: f32,
    dy: f32,
) -> Vec<curves::FlatContour> {
    contours
        .iter()
        .map(|contour| curves::FlatContour {
            points: contour
                .points
                .iter()
                .map(|&(x, y)| (x + dx, y + dy))
                .collect(),
            closed: contour.closed,
        })
        .collect()
}

/// Same rasterization as `draw_path`, but onto an RGBA layer
/// surface whose pixel (0, 0) sits at device-physical
/// (`origin_x`, `origin_y`). Geometry is flattened in device
/// space, translated to layer-local pixels, and composited
/// premultiplied with the paint's blend mode.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_path_rgba(
    surface: &mut RgbaSurface,
    origin_x: i64,
    origin_y: i64,
    path: &Path,
    transform: Transform2D,
    paint: &Paint,
    clip: &EffectiveClip,
    density: f32,
) {
    if paint.opacity == 0 || !paint.is_finite() {
        return;
    }
    let (width, height) = surface.pixel_dimensions();
    let device_clip = clip.axis.scaled_f32(density);
    let clamp_coord = |v: i64, max: usize| v.clamp(0, max as i64) as usize;
    let left = clamp_coord(device_clip.left as i64 - origin_x, width);
    let top = clamp_coord(device_clip.top as i64 - origin_y, height);
    let right = clamp_coord(device_clip.right as i64 - origin_x, width).max(left);
    let bottom = clamp_coord(device_clip.bottom as i64 - origin_y, height).max(top);
    let local_clip = Clip {
        left,
        top,
        right,
        bottom,
    };
    if right <= left || bottom <= top {
        return;
    }
    let (total, inverse_total) = total_mapping(transform, density);
    let device_contours = curves::flatten(path, total, 1.0);
    let contours = translate_contours(&device_contours, -(origin_x as f32), -(origin_y as f32));

    match paint.style {
        PaintStyle::Fill => {
            let mask = scanline::rasterize_union(&contours, local_clip, paint.fill_rule);
            scanline::composite_mask_rgba(
                surface,
                &mask,
                paint,
                inverse_total,
                &clip.rotated,
                origin_x,
                origin_y,
                density,
            );
        }
        PaintStyle::Stroke => {
            let outlines = stroke_outlines_mode(
                &device_contours,
                total,
                inverse_total,
                transform,
                paint,
                density,
            );
            let outlines = translate_contours(&outlines, -(origin_x as f32), -(origin_y as f32));
            if outlines.is_empty() {
                return;
            }
            let fill_paint = Paint {
                style: PaintStyle::Fill,
                ..paint.clone()
            };
            let mask = scanline::rasterize_union(&outlines, local_clip, FillRule::NonZero);
            scanline::composite_mask_rgba(
                surface,
                &mask,
                &fill_paint,
                inverse_total,
                &clip.rotated,
                origin_x,
                origin_y,
                density,
            );
        }
    }
}

/// Rasterizes a path's coverage in device physical pixels
/// (for opacity path masks): returns the mask's device origin,
/// size and coverage values (0.0..=1.0, row-major).
pub(super) fn rasterize_path_coverage(
    path: &Path,
    transform: Transform2D,
    density: f32,
    clip: Clip,
) -> (usize, usize, usize, usize, Vec<f32>) {
    let (total, _) = total_mapping(transform, density);
    let contours = curves::flatten(path, total, 1.0);
    let mask = scanline::rasterize_union(&contours, clip, FillRule::NonZero);
    (mask.x, mask.y, mask.width, mask.height, mask.values)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Color;
    use crate::core::{Brush, FillRule, StrokeCap};
    use crate::core::{Point, Rect};
    use crate::engine::surface::Clip;

    fn render(path: &Path, paint: &Paint) -> Vec<Color> {
        let mut surface = Surface::new(40, 30, Color(0, 0, 0)).unwrap();
        let clip = EffectiveClip::axis_only(Clip {
            left: 0,
            top: 0,
            right: 40,
            bottom: 30,
        });
        draw_path(&mut surface, path, Transform2D::IDENTITY, paint, &clip);
        surface.pixels().to_vec()
    }

    fn outlines_bounds(outlines: &[curves::FlatContour]) -> (f32, f32, f32, f32) {
        let mut b = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for outline in outlines {
            for &(x, y) in &outline.points {
                b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
            }
        }
        b
    }

    fn mode_outlines(
        device_points: &[(f32, f32)],
        transform: Transform2D,
        space: crate::core::StrokeSpace,
        cap: StrokeCap,
    ) -> Vec<curves::FlatContour> {
        let paint = Paint::stroke(Color(255, 255, 255), 2.0)
            .with_stroke_space(space)
            .with_cap(cap);
        stroke_outlines_mode(
            &[curves::FlatContour {
                points: device_points.to_vec(),
                closed: false,
            }],
            transform,
            transform.inverse(),
            transform,
            &paint,
            1.0,
        )
    }

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn device_mode_keeps_historical_scalar_width() {
        // MAT-04 historical semantics under diag(4, 1), width
        // 2: scalar width is 2*sqrt(4) = 4 in every direction.
        let t = Transform2D::from_scale(4.0, 1.0);
        let vertical = mode_outlines(
            &[(40.0, 0.0), (40.0, 20.0)],
            t,
            crate::core::StrokeSpace::Device,
            StrokeCap::Butt,
        );
        let (x0, _, x1, _) = outlines_bounds(&vertical);
        assert!(approx(x1 - x0, 4.0), "vertical device thickness {x0}..{x1}");
        let horizontal = mode_outlines(
            &[(0.0, 10.0), (80.0, 10.0)],
            t,
            crate::core::StrokeSpace::Device,
            StrokeCap::Butt,
        );
        let (_, y0, _, y1) = outlines_bounds(&horizontal);
        assert!(
            approx(y1 - y0, 4.0),
            "horizontal device thickness {y0}..{y1}"
        );
    }

    #[test]
    fn local_mode_transforms_outline_geometrically() {
        // MAT-04 local-space expectations under diag(4, 1):
        // vertical segment is 8 device px thick, horizontal
        // stays 2 (w_perp = w*|det|/|A*t|).
        let t = Transform2D::from_scale(4.0, 1.0);
        let vertical = mode_outlines(
            &[(40.0, 0.0), (40.0, 20.0)],
            t,
            crate::core::StrokeSpace::Local,
            StrokeCap::Butt,
        );
        let (x0, _, x1, _) = outlines_bounds(&vertical);
        assert!(approx(x1 - x0, 8.0), "vertical local thickness {x0}..{x1}");
        let horizontal = mode_outlines(
            &[(0.0, 10.0), (80.0, 10.0)],
            t,
            crate::core::StrokeSpace::Local,
            StrokeCap::Butt,
        );
        let (_, y0, _, y1) = outlines_bounds(&horizontal);
        assert!(
            approx(y1 - y0, 2.0),
            "horizontal local thickness {y0}..{y1}"
        );

        // Round cap: local half-width 1 extends the endpoint
        // by 1 local px -> 4 device px past x=80 (not 2).
        let capped = mode_outlines(
            &[(0.0, 10.0), (80.0, 10.0)],
            t,
            crate::core::StrokeSpace::Local,
            StrokeCap::Round,
        );
        let (_, _, cx1, _) = outlines_bounds(&capped);
        // Adaptive sagitta: the extreme point itself need
        // not be sampled; the shortfall is within the
        // certified device tolerance (0.25 px).
        assert!(
            cx1 <= 84.0 && 84.0 - cx1 <= 0.25 + 1e-3,
            "round cap transformed: max_x {cx1}"
        );

        // Shear x += y: the horizontal outline rect shears
        // to x 9..31, y 9..11 in device space.
        let shear = Transform2D::from_skew(1.0, 0.0);
        let sheared = mode_outlines(
            &[(10.0, 10.0), (30.0, 10.0)],
            shear,
            crate::core::StrokeSpace::Local,
            StrokeCap::Butt,
        );
        let (sx0, sy0, sx1, sy1) = outlines_bounds(&sheared);
        assert!(
            approx(sx0, 9.0) && approx(sx1, 31.0) && approx(sy0, 9.0) && approx(sy1, 11.0),
            "sheared bounds {sx0},{sy0}..{sx1},{sy1}"
        );

        // Reflection: thickness preserved, geometry mirrored.
        let reflect = Transform2D::from_scale(-4.0, 1.0);
        let mirrored = mode_outlines(
            &[(-40.0, 0.0), (-40.0, 20.0)],
            reflect,
            crate::core::StrokeSpace::Local,
            StrokeCap::Butt,
        );
        let (rx0, _, rx1, _) = outlines_bounds(&mirrored);
        assert!(approx(rx1 - rx0, 8.0), "reflected thickness {rx0}..{rx1}");
        assert!(rx1 < -30.0, "reflected to negative x: {rx0}..{rx1}");
    }

    #[test]
    fn sigma_max_matches_singular_values() {
        assert!(approx(
            sigma_max(Transform2D::from_scale(4.0, 1.0)) as f32,
            4.0
        ));
        assert!(approx(
            sigma_max(Transform2D::from_rotation(0.7)) as f32,
            1.0
        ));
        // Shear [[1,1],[0,1]]: sigma_max is the golden ratio.
        let shear = sigma_max(Transform2D::from_skew(1.0, 0.0));
        assert!((shear - 1.618_033_988_749_895).abs() < 1e-9, "{shear}");
        // Reflection preserves the bound.
        assert!(approx(
            sigma_max(Transform2D::from_scale(-4.0, 1.0)) as f32,
            4.0
        ));
    }

    #[test]
    fn local_mode_singular_transform_draws_nothing() {
        let t = Transform2D::from_scale(0.0, 1.0);
        let local = mode_outlines(
            &[(0.0, 0.0), (0.0, 20.0)],
            t,
            crate::core::StrokeSpace::Local,
            StrokeCap::Butt,
        );
        assert!(local.is_empty(), "singular local transform: no outline");
        // Historical device fallback (scale 1.0) is preserved.
        let device = mode_outlines(
            &[(0.0, 0.0), (0.0, 20.0)],
            t,
            crate::core::StrokeSpace::Device,
            StrokeCap::Butt,
        );
        assert!(!device.is_empty(), "device fallback still outlines");
    }

    #[test]
    fn circle_fill_paints_inside_and_antialiases_edges() {
        let mut path = Path::new();
        path.add_circle(Point::new(20.0, 15.0), 10.0);
        let pixels = render(&path, &Paint::solid(Color(255, 255, 255)));
        let at = |x: usize, y: usize| pixels[y * 40 + x];
        assert_eq!(at(20, 15), Color(255, 255, 255)); // center: full coverage
        assert_eq!(at(0, 0), Color(0, 0, 0)); // far outside
        // On the rim there must be partial-coverage pixels
        // (geometric antialiasing, not a hard 1-bit edge).
        let rim_partial = (0..30)
            .flat_map(|y| (0..40).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let c = at(x, y);
                c != Color(0, 0, 0) && c != Color(255, 255, 255)
            })
            .count();
        assert!(rim_partial > 0, "expected partial coverage on the rim");
    }

    #[test]
    fn even_odd_punches_overlapping_contours() {
        // Two overlapping squares: the overlap region is filled
        // under NonZero (winding 2) but empty under EvenOdd.
        let build = |rule: FillRule| {
            let mut path = Path::new();
            path.add_rect(Rect::new(5.0, 5.0, 20.0, 20.0));
            path.add_rect(Rect::new(15.0, 5.0, 20.0, 20.0));
            let paint = Paint::solid(Color(255, 255, 255)).with_fill_rule(rule);
            render(&path, &paint)
        };
        let nonzero = build(FillRule::NonZero);
        let evenodd = build(FillRule::EvenOdd);
        // Overlap center (20, 15): inside both squares.
        assert_eq!(nonzero[15 * 40 + 20], Color(255, 255, 255));
        assert_eq!(evenodd[15 * 40 + 20], Color(0, 0, 0));
        // Non-overlapped parts stay filled under both rules.
        assert_eq!(evenodd[15 * 40 + 8], Color(255, 255, 255));
    }

    #[test]
    fn stroke_draws_centerline_and_corners() {
        let mut path = Path::new();
        path.move_to(Point::new(5.0, 15.0));
        path.line_to(Point::new(35.0, 15.0));
        let pixels = render(&path, &Paint::stroke(Color(255, 255, 255), 3.0));
        let at = |x: usize, y: usize| pixels[y * 40 + x];
        assert_eq!(at(20, 15), Color(255, 255, 255));
        assert_eq!(at(20, 10), Color(0, 0, 0));
    }

    #[test]
    fn circle_stroke_is_continuous_all_around() {
        // Regression: join octagons with opposite winding to the
        // segment quads cancel under NonZero in overlaps and
        // punch dotted gaps along curves.
        let mut path = Path::new();
        path.add_circle(Point::new(20.0, 15.0), 10.0);
        let pixels = render(&path, &Paint::stroke(Color(255, 255, 255), 3.0));
        for step in 0..72 {
            let angle = (step as f32) * core::f32::consts::TAU / 72.0;
            let x = (20.0 + 10.0 * angle.cos()).round() as usize;
            let y = (15.0 + 10.0 * angle.sin()).round() as usize;
            assert_ne!(
                pixels[y * 40 + x],
                Color(0, 0, 0),
                "gap in the circular stroke at step {step}"
            );
        }
    }

    #[test]
    fn translucent_stroke_join_blends_once() {
        // L-shaped translucent stroke: at the join center the
        // stroke must blend exactly once (opacity 128 over
        // black = 128 gray), never twice (~192).
        let mut path = Path::new();
        path.move_to(Point::new(5.0, 20.0));
        path.line_to(Point::new(20.0, 20.0));
        path.line_to(Point::new(20.0, 5.0));
        let paint = Paint::stroke(Color(255, 255, 255), 6.0).with_opacity(128);
        let pixels = render(&path, &paint);
        assert_eq!(pixels[20 * 40 + 20], Color(128, 128, 128));
        // And a point only covered by the vertical segment agrees.
        assert_eq!(pixels[12 * 40 + 20], Color(128, 128, 128));
    }

    #[test]
    fn stroke_caps_extend_differently() {
        let mut path = Path::new();
        path.move_to(Point::new(10.0, 15.0));
        path.line_to(Point::new(30.0, 15.0));
        let at = |pixels: &[Color], x: usize, y: usize| pixels[y * 40 + x];

        let butt = render(
            &path,
            &Paint::stroke(Color(255, 255, 255), 6.0).with_cap(StrokeCap::Butt),
        );
        assert_eq!(at(&butt, 9, 15), Color(0, 0, 0)); // just before start

        let round = render(
            &path,
            &Paint::stroke(Color(255, 255, 255), 6.0).with_cap(StrokeCap::Round),
        );
        assert_ne!(at(&round, 8, 15), Color(0, 0, 0)); // cap reaches past

        let square = render(
            &path,
            &Paint::stroke(Color(255, 255, 255), 6.0).with_cap(StrokeCap::Square),
        );
        assert_ne!(at(&square, 8, 13), Color(0, 0, 0)); // square corner past start
    }

    #[test]
    fn gradient_fill_varies_along_axis() {
        let mut path = Path::new();
        path.add_rect(Rect::new(0.0, 0.0, 40.0, 30.0));
        let paint = Paint {
            brush: Brush::LinearGradient {
                from: Point::new(0.0, 0.0),
                to: Point::new(40.0, 0.0),
                top: Color(0, 0, 0),
                bottom: Color(255, 255, 255),
            },
            ..Paint::default()
        };
        let pixels = render(&path, &paint);
        let left = pixels[15 * 40 + 2].0;
        let right = pixels[15 * 40 + 37].0;
        assert!(right > left + 100, "left={left} right={right}");
    }

    #[test]
    fn radial_gradient_fill_varies_from_center() {
        let mut path = Path::new();
        path.add_circle(Point::new(20.0, 15.0), 12.0);
        let paint = Paint {
            brush: Brush::radial(
                Point::new(20.0, 15.0),
                12.0,
                vec![
                    crate::core::GradientStop::new(0.0, Color(255, 255, 255)),
                    crate::core::GradientStop::new(1.0, Color(0, 0, 0)),
                ],
            ),
            ..Paint::default()
        };
        let pixels = render(&path, &paint);
        // The pixel is sampled at its center (20.5, 15.5), ~0.7 px
        // from the gradient center: near the white stop, not exact.
        let center = pixels[15 * 40 + 20].0;
        assert!(
            center > 200,
            "center should be near the white stop, got {center}"
        );
        let edge = pixels[15 * 40 + 30].0;
        assert!(edge < 60, "edge should be near the dark stop, got {edge}");
    }
}
