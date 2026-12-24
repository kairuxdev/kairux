//! Spatial camera, viewport coordinate mapping, and
//! picking-ray construction (KGA.3).
//!
//! Conventions (explicit, KGA.3 §10 — world handedness is
//! NOT viewport orientation):
//! - World: right-handed, +Y up, camera forward -Z,
//!   column vectors, column-major storage, radians.
//! - UI logical coordinates: Kairux 2D space, origin at
//!   the viewport rect's top-left, +Y DOWN (unchanged).
//! - Physical pixels = logical coordinates x density
//!   (density applied exactly once, in `Viewport`).
//! - NDC: x [-1, 1] left-to-right, y [-1, 1]
//!   bottom-to-top (so logical top edge maps to y=+1),
//!   z [0, 1] near-to-far (Vulkan clip convention).
//! - Framebuffer/render-target origin is top-left, like
//!   logical space; the NDC y-flip lives in the mapping
//!   above, not in any stored matrix.
//!
//! `Camera` is plain validated data plus a lazily derived
//! cache (view/projection/VP/inverse/frustum). It is not a
//! controller or runtime: interaction state lives in the
//! application (Gallery Spatial Studio), which writes
//! through the fail-closed mutators below.

use crate::core::spatial::{Frustum, Mat4, Quat, Ray3D, Vec3, orthographic_rh, perspective_rh};
use crate::core::vector::{Point, Rect};

/// Camera projection selection. Perspective stores the
/// vertical field of view (radians, open interval
/// (0, pi)); orthographic stores the half-height of the
/// view volume (half-width derives from aspect).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CameraProjection {
    Perspective { fov_y_radians: f32 },
    Orthographic { half_height: f32 },
}

impl CameraProjection {
    fn validated(self) -> Option<Self> {
        match self {
            Self::Perspective { fov_y_radians } => (fov_y_radians.is_finite()
                && fov_y_radians > 0.0
                && fov_y_radians < std::f32::consts::PI)
                .then_some(self),
            Self::Orthographic { half_height } => {
                (half_height.is_finite() && half_height > 0.0).then_some(self)
            }
        }
    }

    pub fn is_perspective(self) -> bool {
        matches!(self, Self::Perspective { .. })
    }
}

/// Mutation-kind generations (fail-closed at `u64::MAX`:
/// the mutation is refused, never saturated into aliasing,
/// matching the KGA.2 §6 policy).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CameraGenerations {
    pub pose: u64,
    pub projection: u64,
    pub viewport: u64,
}

/// Validated camera data. All mutators validate and bump
/// exactly one generation counter; derived data is keyed
/// to the counter triple, so a stale matrix can never be
/// served after mutation.
#[derive(Clone)]
pub struct Camera {
    position: Vec3,
    orientation: Quat,
    projection: CameraProjection,
    near: f32,
    far: f32,
    aspect: f32,
    generations: CameraGenerations,
    derived: Option<(CameraDerived, CameraGenerations)>,
}

impl Camera {
    /// `None` for invalid parameters: non-finite position,
    /// zero/non-finite orientation, invalid projection, or
    /// near/far violations (perspective needs 0 < near <
    /// far; orthographic needs near < far, near may be
    /// negative). Orientation is normalized internally.
    pub fn new(
        position: Vec3,
        orientation: Quat,
        projection: CameraProjection,
        near: f32,
        far: f32,
    ) -> Option<Self> {
        if !position.is_finite() {
            return None;
        }
        let orientation = orientation.normalized()?;
        let projection = projection.validated()?;
        if !near.is_finite() || !far.is_finite() || far <= near {
            return None;
        }
        if projection.is_perspective() && near <= 0.0 {
            return None;
        }
        Some(Self {
            position,
            orientation,
            projection,
            near,
            far,
            aspect: 1.0,
            generations: CameraGenerations::default(),
            derived: None,
        })
    }

    /// Camera looking from `position` toward `target` with
    /// roll-free RH orientation (world +Y up reference;
    /// see `look_at_rh` for the parallel-up fallback).
    pub fn look_at(
        position: Vec3,
        target: Vec3,
        projection: CameraProjection,
        near: f32,
        far: f32,
    ) -> Option<Self> {
        let forward = (target - position).normalized()?;
        let backward = -forward;
        let mut right = Vec3::UNIT_Y.cross(backward);
        if right.length_squared() < 1e-12 {
            right = Vec3::UNIT_X.cross(backward);
        }
        let right = right.normalized()?;
        let up = backward.cross(right);
        // Rotation columns are the basis images.
        let rot = crate::core::spatial::Mat3::from_cols([right, up, backward]);
        let orientation = Quat::from_mat3(&rot)?;
        Self::new(position, orientation, projection, near, far)
    }

    pub fn position(&self) -> Vec3 {
        self.position
    }

    pub fn orientation(&self) -> Quat {
        self.orientation
    }

    pub fn projection(&self) -> CameraProjection {
        self.projection
    }

    pub fn near(&self) -> f32 {
        self.near
    }

    pub fn far(&self) -> f32 {
        self.far
    }

    pub fn aspect(&self) -> f32 {
        self.aspect
    }

    pub fn generations(&self) -> CameraGenerations {
        self.generations
    }

    /// Camera basis from orientation: right +X, up +Y,
    /// backward +Z (forward is -backward = -Z by default).
    pub fn right(&self) -> Vec3 {
        self.orientation.rotate_vector(Vec3::UNIT_X)
    }

    pub fn up(&self) -> Vec3 {
        self.orientation.rotate_vector(Vec3::UNIT_Y)
    }

    /// Opposite of the view direction.
    pub fn backward(&self) -> Vec3 {
        self.orientation.rotate_vector(Vec3::UNIT_Z)
    }

    pub fn forward(&self) -> Vec3 {
        -self.backward()
    }

    pub fn set_position(&mut self, position: Vec3) -> bool {
        if !position.is_finite() || self.generations.pose.checked_add(1).is_none() {
            return false;
        }
        self.position = position;
        self.generations.pose += 1;
        true
    }

    pub fn set_orientation(&mut self, orientation: Quat) -> bool {
        if self.generations.pose.checked_add(1).is_none() {
            return false;
        }
        let Some(normalized) = orientation.normalized() else {
            return false;
        };
        self.orientation = normalized;
        self.generations.pose += 1;
        true
    }

    pub fn set_projection(&mut self, projection: CameraProjection, near: f32, far: f32) -> bool {
        if self.generations.projection.checked_add(1).is_none() {
            return false;
        }
        let Some(projection) = projection.validated() else {
            return false;
        };
        if !near.is_finite() || !far.is_finite() || far <= near {
            return false;
        }
        if projection.is_perspective() && near <= 0.0 {
            return false;
        }
        self.projection = projection;
        self.near = near;
        self.far = far;
        self.generations.projection += 1;
        true
    }

    /// Everything that shapes the picture except the aspect,
    /// which belongs to the view that shows it.
    pub(crate) fn hash_view(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        let (kind, extent) = match self.projection {
            CameraProjection::Perspective { fov_y_radians } => (0u8, fov_y_radians),
            CameraProjection::Orthographic { half_height } => (1u8, half_height),
        };
        kind.hash(hasher);
        for value in [
            extent,
            self.near,
            self.far,
            self.position.x,
            self.position.y,
            self.position.z,
            self.orientation.x,
            self.orientation.y,
            self.orientation.z,
            self.orientation.w,
        ] {
            value.to_bits().hash(hasher);
        }
    }

    /// Viewport aspect (width/height) used by projection
    /// derivation. Bumps the viewport generation.
    pub fn set_aspect(&mut self, aspect: f32) -> bool {
        if !aspect.is_finite() || aspect <= 0.0 {
            return false;
        }
        if self.generations.viewport.checked_add(1).is_none() {
            return false;
        }
        self.aspect = aspect;
        self.generations.viewport += 1;
        true
    }

    /// Derived matrices for the current state (recomputed
    /// only when a generation moved). `None` only if a
    /// matrix became unrepresentable.
    pub fn derived(&mut self) -> Option<CameraDerived> {
        if let Some((cached, gens)) = &self.derived
            && *gens == self.generations
        {
            return Some(*cached);
        }
        let derived = CameraDerived::build(
            self.position,
            self.orientation,
            self.projection,
            self.near,
            self.far,
            self.aspect,
        )?;
        self.derived = Some((derived, self.generations));
        Some(derived)
    }
}

/// Immutable derived camera data for one generation triple.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraDerived {
    pub view: Mat4,
    pub projection: Mat4,
    pub view_proj: Mat4,
    pub inv_view_proj: Mat4,
    pub frustum: Frustum,
    pub position: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub backward: Vec3,
    pub near: f32,
    pub far: f32,
    pub aspect: f32,
    pub is_perspective: bool,
}

impl CameraDerived {
    fn build(
        position: Vec3,
        orientation: Quat,
        projection: CameraProjection,
        near: f32,
        far: f32,
        aspect: f32,
    ) -> Option<Self> {
        let right = orientation.rotate_vector(Vec3::UNIT_X);
        let up = orientation.rotate_vector(Vec3::UNIT_Y);
        let backward = orientation.rotate_vector(Vec3::UNIT_Z);
        let view = Mat4::from_rows([
            crate::core::spatial::Vec4::new(right.x, right.y, right.z, -right.dot(position)),
            crate::core::spatial::Vec4::new(up.x, up.y, up.z, -up.dot(position)),
            crate::core::spatial::Vec4::new(
                backward.x,
                backward.y,
                backward.z,
                -backward.dot(position),
            ),
            crate::core::spatial::Vec4::new(0.0, 0.0, 0.0, 1.0),
        ]);
        let is_perspective = projection.is_perspective();
        let projection = match projection {
            CameraProjection::Perspective { fov_y_radians } => {
                perspective_rh(fov_y_radians, aspect, near, far)?
            }
            CameraProjection::Orthographic { half_height } => {
                let half_width = half_height * aspect;
                orthographic_rh(
                    -half_width,
                    half_width,
                    -half_height,
                    half_height,
                    near,
                    far,
                )?
            }
        };
        let view_proj = projection * view;
        let inv_view_proj = view_proj.inverse()?;
        let frustum = Frustum::from_view_projection(&view_proj);
        Some(Self {
            view,
            projection,
            view_proj,
            inv_view_proj,
            frustum,
            position,
            right,
            up,
            backward,
            near,
            far,
            aspect,
            is_perspective,
        })
    }

    /// World → NDC. Perspective points at/behind the
    /// camera plane (clip w <= 0) return `None` — a
    /// mirrored division is never reported as a hit.
    pub fn project_point(&self, world: Vec3) -> Option<Vec3> {
        let clip = self.view_proj * crate::core::spatial::Vec4::from_point(world);
        if self.is_perspective && clip.w <= 0.0 {
            return None;
        }
        clip.perspective_divide()
    }

    /// NDC → world through the cached inverse.
    pub fn unproject_point(&self, ndc: Vec3) -> Option<Vec3> {
        self.inv_view_proj.transform_point(ndc)
    }

    /// `view_proj` for positions already relative to the
    /// camera, which keeps scenes far from the origin exact.
    #[cfg_attr(not(feature = "vulkan"), allow(dead_code))]
    pub(crate) fn view_proj_from_eye(&self) -> Mat4 {
        let [x, y, z] = [0, 1, 2].map(|i| self.view.col(i));
        self.projection
            * Mat4::from_cols([x, y, z, crate::core::spatial::Vec4::new(0.0, 0.0, 0.0, 1.0)])
    }

    /// World → (logical point, NDC depth) for a viewport.
    pub fn project_to_viewport(&self, viewport: &Viewport, world: Vec3) -> Option<(Point, f32)> {
        let ndc = self.project_point(world)?;
        let logical = viewport.logical_from_ndc(ndc.x, ndc.y)?;
        Some((logical, ndc.z))
    }

    /// World-space picking ray through a logical viewport
    /// point. Origin is the point where the ray crosses
    /// the near plane (NDC depth 0) — for orthographic
    /// cameras every ray starts on that plane with the
    /// shared forward direction; for perspective cameras
    /// rays converge at the camera position. Direction is
    /// unit length, so `t` is world distance from the
    /// origin. `None` outside the viewport (half-open).
    pub fn picking_ray(&self, viewport: &Viewport, logical: Point) -> Option<Ray3D> {
        self.picking_ray_range(viewport, logical)
            .map(|(ray, _)| ray)
    }

    /// Picking ray plus its permitted parameter range:
    /// `max_t` is the distance from the near-plane origin
    /// to the far plane along THIS ray (KRA.2 §7). For
    /// perspective rays this equals
    /// `(far - near) / dot(dir, forward)` in exact
    /// arithmetic — larger than `far - near` off-axis.
    /// Using plain `far - near` as a cap wrongly rejects
    /// visible geometry near the far plane at oblique
    /// pixels (reproduced in KRA.1). For orthographic
    /// rays (direction == forward) the range is `far-near`.
    pub fn picking_ray_range(&self, viewport: &Viewport, logical: Point) -> Option<(Ray3D, f32)> {
        let (nx, ny) = viewport.ndc_from_logical(logical)?;
        let near_pt = self.unproject_point(Vec3::new(nx, ny, 0.0))?;
        if self.is_perspective {
            let far_pt = self.unproject_point(Vec3::new(nx, ny, 1.0))?;
            let delta = far_pt - near_pt;
            let max_t = delta.length();
            let dir = delta.normalized()?;
            Some((Ray3D::new(near_pt, dir), max_t))
        } else {
            Some((Ray3D::new(near_pt, -self.backward), self.far - self.near))
        }
    }
}

/// Viewport descriptor: logical rect (UI space), physical
/// pixel extent, and density. Physical dimensions need not
/// equal `logical * density` exactly (rounding at the host
/// boundary is documented, not hidden); conversion uses
/// density exactly once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub rect: Rect,
    pub physical_width: u32,
    pub physical_height: u32,
    pub density: f32,
}

impl Viewport {
    /// `None` for non-finite rect/density or density <= 0.
    /// Zero-sized logical rects are allowed (degenerate:
    /// every mapping returns `None`).
    pub fn new(
        rect: Rect,
        physical_width: u32,
        physical_height: u32,
        density: f32,
    ) -> Option<Self> {
        if !(rect.x.is_finite()
            && rect.y.is_finite()
            && rect.width.is_finite()
            && rect.height.is_finite()
            && rect.width >= 0.0
            && rect.height >= 0.0
            && density.is_finite()
            && density > 0.0)
        {
            return None;
        }
        Some(Self {
            rect,
            physical_width,
            physical_height,
            density,
        })
    }

    pub fn aspect(&self) -> Option<f32> {
        if self.rect.width <= 0.0 || self.rect.height <= 0.0 {
            return None;
        }
        let aspect = self.rect.width / self.rect.height;
        aspect.is_finite().then_some(aspect)
    }

    pub fn is_degenerate(&self) -> bool {
        self.rect.width <= 0.0 || self.rect.height <= 0.0
    }

    /// Half-open inside test: `[x, x+w) x [y, y+h)`. The
    /// right/bottom edges are outside (matching the
    /// point-in-rect convention of the 2D layout).
    pub fn contains_logical(&self, p: Point) -> bool {
        !self.is_degenerate()
            && p.x >= self.rect.x
            && p.x < self.rect.x + self.rect.width
            && p.y >= self.rect.y
            && p.y < self.rect.y + self.rect.height
    }

    /// Logical → NDC xy. `None` outside the viewport.
    /// Top-left corner (-1, +1); center (0, 0).
    pub fn ndc_from_logical(&self, p: Point) -> Option<(f32, f32)> {
        if !self.contains_logical(p) {
            return None;
        }
        let nx = 2.0 * (p.x - self.rect.x) / self.rect.width - 1.0;
        let ny = 1.0 - 2.0 * (p.y - self.rect.y) / self.rect.height;
        (nx.is_finite() && ny.is_finite()).then_some((nx, ny))
    }

    /// Physical pixels → NDC xy (density applied once).
    pub fn ndc_from_physical(&self, px: f32, py: f32) -> Option<(f32, f32)> {
        if !px.is_finite() || !py.is_finite() {
            return None;
        }
        self.ndc_from_logical(Point::new(px / self.density, py / self.density))
    }

    /// NDC xy → logical point (pure mapping; results may
    /// fall outside the rect for NDC outside [-1, 1]).
    pub fn logical_from_ndc(&self, nx: f32, ny: f32) -> Option<Point> {
        if self.is_degenerate() || !nx.is_finite() || !ny.is_finite() {
            return None;
        }
        let lx = self.rect.x + (nx + 1.0) * 0.5 * self.rect.width;
        let ly = self.rect.y + (1.0 - ny) * 0.5 * self.rect.height;
        (lx.is_finite() && ly.is_finite()).then_some(Point::new(lx, ly))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    fn approx3(a: Vec3, b: Vec3, tol: f32) -> bool {
        approx(a.x, b.x, tol) && approx(a.y, b.y, tol) && approx(a.z, b.z, tol)
    }

    fn persp_camera() -> Camera {
        Camera::look_at(
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::ZERO,
            CameraProjection::Perspective { fov_y_radians: 1.0 },
            0.1,
            100.0,
        )
        .unwrap()
    }

    #[test]
    fn camera_validation_rejects_invalid_parameters() {
        let q = Quat::IDENTITY;
        assert!(
            Camera::new(
                Vec3::ZERO,
                q,
                CameraProjection::Perspective { fov_y_radians: 0.0 },
                0.1,
                10.0
            )
            .is_none()
        );
        assert!(
            Camera::new(
                Vec3::ZERO,
                q,
                CameraProjection::Perspective { fov_y_radians: 3.2 },
                0.1,
                10.0
            )
            .is_none()
        );
        assert!(
            Camera::new(
                Vec3::ZERO,
                q,
                CameraProjection::Orthographic { half_height: 0.0 },
                -1.0,
                10.0
            )
            .is_none()
        );
        assert!(
            Camera::new(
                Vec3::ZERO,
                Quat::new(0.0, 0.0, 0.0, 0.0),
                CameraProjection::Perspective { fov_y_radians: 1.0 },
                0.1,
                10.0
            )
            .is_none()
        );
        assert!(
            Camera::new(
                Vec3::new(f32::NAN, 0.0, 0.0),
                q,
                CameraProjection::Perspective { fov_y_radians: 1.0 },
                0.1,
                10.0
            )
            .is_none()
        );
        assert!(
            Camera::new(
                Vec3::ZERO,
                q,
                CameraProjection::Perspective { fov_y_radians: 1.0 },
                10.0,
                0.1
            )
            .is_none()
        );
        assert!(
            Camera::new(
                Vec3::ZERO,
                q,
                CameraProjection::Perspective { fov_y_radians: 1.0 },
                -0.1,
                10.0
            )
            .is_none()
        );
        assert!(
            Camera::new(
                Vec3::ZERO,
                q,
                CameraProjection::Orthographic { half_height: 1.0 },
                -5.0,
                5.0
            )
            .is_some()
        );
    }

    #[test]
    fn derived_view_and_projection_contracts() {
        let mut cam = persp_camera();
        let d = cam.derived().unwrap();
        assert!(approx3(
            d.view.transform_point(Vec3::ZERO).unwrap(),
            Vec3::new(0.0, 0.0, -5.0),
            1e-5
        ));
        assert!(approx(d.right.length(), 1.0, 1e-6));
        assert!(approx(d.up.length(), 1.0, 1e-6));
        assert!(approx(d.backward.length(), 1.0, 1e-6));
        assert!(approx(d.right.dot(d.up), 0.0, 1e-6));
        // Near/far depth mapping through project_point.
        let near_pt = Vec3::new(0.0, 0.0, 5.0 - 0.1);
        let far_pt = Vec3::new(0.0, 0.0, 5.0 - 100.0);
        assert!(approx(d.project_point(near_pt).unwrap().z, 0.0, 1e-5));
        assert!(approx(d.project_point(far_pt).unwrap().z, 1.0, 1e-4));
        // Behind the camera: None, never mirrored.
        assert!(d.project_point(Vec3::new(0.0, 0.0, 10.0)).is_none());
    }

    #[test]
    fn derived_cache_is_scoped_per_camera_instance() {
        // KGA.4 §7: generation equality across independent
        // cameras must not alias derived data (the cache
        // lives inside each Camera instance).
        let mut a = persp_camera();
        let mut b = Camera::look_at(
            Vec3::new(3.0, 2.0, 4.0),
            Vec3::new(0.0, 1.0, 0.0),
            CameraProjection::Perspective { fov_y_radians: 0.5 },
            0.5,
            10.0,
        )
        .unwrap();
        assert_eq!(a.generations(), b.generations());
        let da = a.derived().unwrap();
        let db = b.derived().unwrap();
        assert_ne!(da.view_proj, db.view_proj);
        assert_ne!(da.projection, db.projection);
    }

    #[test]
    fn generation_invalidation_and_exhaustion() {
        let mut cam = persp_camera();
        let before = cam.derived().unwrap();
        assert!(cam.set_position(Vec3::new(1.0, 0.0, 5.0)));
        let after = cam.derived().unwrap();
        assert_ne!(before.view, after.view, "stale matrices never served");
        assert_eq!(cam.generations().pose, 1);
        // Exhaustion fails closed.
        cam.generations.pose = u64::MAX;
        assert!(!cam.set_position(Vec3::ZERO));
        assert_eq!(cam.position(), Vec3::new(1.0, 0.0, 5.0));
    }

    #[test]
    fn viewport_mapping_boundaries_and_density() {
        let vp = Viewport::new(Rect::new(10.0, 20.0, 100.0, 50.0), 200, 100, 2.0).unwrap();
        // Center and corners (half-open).
        assert_eq!(
            vp.ndc_from_logical(Point::new(60.0, 45.0)),
            Some((0.0, 0.0))
        );
        assert_eq!(
            vp.ndc_from_logical(Point::new(10.0, 20.0)),
            Some((-1.0, 1.0))
        );
        assert!(
            vp.ndc_from_logical(Point::new(110.0, 45.0)).is_none(),
            "right edge outside"
        );
        assert!(
            vp.ndc_from_logical(Point::new(60.0, 70.0)).is_none(),
            "bottom edge outside"
        );
        assert!(vp.ndc_from_logical(Point::new(9.9, 45.0)).is_none());
        // Fractional logical coordinates.
        let (nx, ny) = vp.ndc_from_logical(Point::new(35.5, 32.25)).unwrap();
        assert!(approx(nx, -0.49, 1e-6) && approx(ny, 0.51, 1e-6));
        // Physical: density applied once. Physical (220, 90)
        // at density 2 = logical (110, 45) -> right edge is
        // outside; physical center (120, 90) -> logical
        // center (60, 45) -> NDC (0,0).
        assert_eq!(vp.ndc_from_physical(120.0, 90.0), Some((0.0, 0.0)));
        assert!(vp.ndc_from_physical(220.0, 90.0).is_none());
        // Density 1: physical == logical.
        let vp1 = Viewport::new(Rect::new(0.0, 0.0, 100.0, 100.0), 100, 100, 1.0).unwrap();
        assert_eq!(vp1.ndc_from_physical(50.0, 50.0), Some((0.0, 0.0)));
        // Non-integer density.
        let vp15 = Viewport::new(Rect::new(0.0, 0.0, 100.0, 100.0), 150, 150, 1.5).unwrap();
        assert_eq!(vp15.ndc_from_physical(75.0, 75.0), Some((0.0, 0.0)));
        // Zero-sized viewport: everything None.
        let zero = Viewport::new(Rect::new(0.0, 0.0, 0.0, 10.0), 0, 10, 1.0).unwrap();
        assert!(zero.ndc_from_logical(Point::new(0.0, 5.0)).is_none());
        assert!(zero.aspect().is_none());
        // Inverse mapping roundtrip.
        let p = vp.logical_from_ndc(-0.49, 0.51).unwrap();
        assert!(approx(p.x, 35.5, 1e-4) && approx(p.y, 32.25, 1e-4));
        // Invalid constructions.
        assert!(Viewport::new(Rect::new(0.0, 0.0, -1.0, 10.0), 10, 10, 1.0).is_none());
        assert!(Viewport::new(Rect::new(0.0, 0.0, 10.0, 10.0), 10, 10, 0.0).is_none());
    }

    #[test]
    fn project_pick_roundtrips_perspective_and_orthographic() {
        for (cam, near_hint) in [
            (
                Camera::look_at(
                    Vec3::new(2.0, 1.5, 6.0),
                    Vec3::new(0.5, -0.5, 0.0),
                    CameraProjection::Perspective { fov_y_radians: 1.1 },
                    0.25,
                    50.0,
                )
                .unwrap(),
                0.25,
            ),
            (
                Camera::look_at(
                    Vec3::new(-3.0, 2.0, 4.0),
                    Vec3::ZERO,
                    CameraProjection::Orthographic { half_height: 2.0 },
                    -1.0,
                    20.0,
                )
                .unwrap(),
                -1.0,
            ),
        ] {
            let _ = near_hint;
            let mut cam = cam;
            let vp = Viewport::new(Rect::new(0.0, 0.0, 320.0, 240.0), 320, 240, 1.0).unwrap();
            cam.set_aspect(vp.aspect().unwrap());
            let d = cam.derived().unwrap();
            let mut successes = 0;
            for world in [
                Vec3::new(0.5, -0.5, 0.0),
                Vec3::new(-1.0, 0.5, -2.0),
                Vec3::new(1.5, 1.0, -4.0),
                Vec3::new(0.0, 0.0, -1.0),
            ] {
                let (logical, depth) = d.project_to_viewport(&vp, world).unwrap();
                assert!((-1e-4..=(1.0 + 1e-4)).contains(&depth), "depth {depth}");
                // Points landing exactly on the half-open
                // right/bottom edge have no picking ray.
                if !vp.contains_logical(logical) {
                    continue;
                }
                successes += 1;
                let ray = d.picking_ray(&vp, logical).unwrap();
                // Distance from world point to the ray ~ 0.
                let rel = world - ray.origin;
                let t = rel.dot(ray.direction);
                assert!(t >= 0.0, "hit parameter forward");
                let closest = ray.point_at(t);
                assert!(
                    closest.distance_to(world) <= 1e-3 * (1.0 + world.length()),
                    "roundtrip {world:?} -> {logical:?} -> ray miss {}",
                    closest.distance_to(world)
                );
            }
            assert!(successes >= 2, "roundtrips exercised: {successes}");
        }
    }

    #[test]
    fn camera_perf_samples() {
        use std::time::Instant;
        let mut cam = persp_camera();
        let vp = Viewport::new(Rect::new(0.0, 0.0, 640.0, 480.0), 640, 480, 1.0).unwrap();
        cam.set_aspect(vp.aspect().unwrap());
        let mut run = |label: &str, mut f: Box<dyn FnMut(&mut Camera)>| {
            let mut times = Vec::new();
            for k in 0..5 {
                let t = Instant::now();
                f(&mut cam);
                let _ = std::hint::black_box(k);
                times.push(t.elapsed().as_secs_f64() * 1e3);
            }
            times.sort_by(|a, b| a.partial_cmp(b).unwrap());
            eprintln!(
                "PERF camera_{label}: median={:.4}ms samples={times:?}",
                times[2]
            );
        };
        run(
            "derive_cached",
            Box::new(|c| {
                let _ = c.derived().unwrap();
            }),
        );
        run(
            "derive_after_pose_change",
            Box::new(|c| {
                c.set_position(Vec3::new(
                    0.01 * (c.generations().pose as f32 % 7.0),
                    0.0,
                    5.0,
                ));
                let _ = c.derived().unwrap();
            }),
        );
        let d = cam.derived().unwrap();
        let mut times = Vec::new();
        for k in 0..5 {
            let p = Vec3::new(k as f32 * 0.1, 0.2, -1.0);
            let t = Instant::now();
            let _ = std::hint::black_box(d.project_to_viewport(&vp, p));
            times.push(t.elapsed().as_secs_f64() * 1e3);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        eprintln!(
            "PERF camera_project: median={:.4}ms samples={times:?}",
            times[2]
        );
        let mut times = Vec::new();
        for k in 0..5 {
            let t = Instant::now();
            let _ = std::hint::black_box(d.picking_ray(&vp, Point::new(100.0 + k as f32, 200.0)));
            times.push(t.elapsed().as_secs_f64() * 1e3);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        eprintln!(
            "PERF camera_picking_ray: median={:.4}ms samples={times:?}",
            times[2]
        );
    }

    #[test]
    fn picking_range_oblique_corners_and_center() {
        // KRA.2 §7 regression (KRA.1 reproduction): range
        // from helper exceeds far-near off-axis and equals
        // it on-axis; ortho range is exactly far-near.
        let mut cam = persp_camera();
        let vp = Viewport::new(Rect::new(0.0, 0.0, 200.0, 200.0), 200, 200, 1.0).unwrap();
        let d = cam.derived().unwrap();
        let (center_ray, center_max) = d.picking_ray_range(&vp, Point::new(100.0, 100.0)).unwrap();
        assert!(
            approx(center_max, d.far - d.near, 1e-3 * (d.far - d.near)),
            "on-axis range {center_max}"
        );
        assert!(approx(center_ray.direction.dot(-d.backward), 1.0, 1e-5));
        let (corner_ray, corner_max) = d.picking_ray_range(&vp, Point::new(12.0, 12.0)).unwrap();
        let cos = corner_ray.direction.dot(-d.backward);
        assert!(cos < 0.9, "oblique cos={cos}");
        let expected = (d.far - d.near) / cos;
        assert!(
            approx(corner_max, expected, 1e-3 * expected),
            "corner range {corner_max} vs {expected}"
        );
        assert!(corner_max > d.far - d.near);

        // Orthographic: range is exactly far-near for any pixel.
        let mut ocam = Camera::look_at(
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::ZERO,
            CameraProjection::Orthographic { half_height: 1.5 },
            -2.0,
            30.0,
        )
        .unwrap();
        let od = ocam.derived().unwrap();
        let (_, omax) = od.picking_ray_range(&vp, Point::new(12.0, 12.0)).unwrap();
        assert!(approx(omax, 32.0, 1e-4), "ortho range {omax}");

        // Nonzero origin + density don't change the range
        // contract (same NDC): shifted viewport, same pixel
        // fraction.
        let vp2 = Viewport::new(Rect::new(50.0, 60.0, 200.0, 200.0), 400, 400, 2.0).unwrap();
        let (_, shifted_max) = d.picking_ray_range(&vp2, Point::new(62.0, 72.0)).unwrap();
        assert!(
            approx(shifted_max, corner_max, 1e-3),
            "density/origin invariant"
        );
    }

    #[test]
    fn picking_ray_semantics_perspective_vs_orthographic() {
        // Perspective: rays from different pixels pass
        // through the camera position (collinear).
        let mut cam = persp_camera();
        let vp = Viewport::new(Rect::new(0.0, 0.0, 200.0, 200.0), 200, 200, 1.0).unwrap();
        let d = cam.derived().unwrap();
        for px in [Point::new(50.0, 100.0), Point::new(150.0, 60.0)] {
            let ray = d.picking_ray(&vp, px).unwrap();
            let to_cam = d.position - ray.origin;
            let cross = to_cam.cross(ray.direction);
            assert!(
                cross.length() <= 1e-4 * (1.0 + to_cam.length()),
                "persp ray through camera"
            );
            assert!(approx(ray.direction.length(), 1.0, 1e-5));
        }
        // Orthographic: parallel rays, shared direction,
        // distinct origins.
        let mut ocam = Camera::look_at(
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::ZERO,
            CameraProjection::Orthographic { half_height: 1.5 },
            -2.0,
            30.0,
        )
        .unwrap();
        let od = ocam.derived().unwrap();
        let r1 = od.picking_ray(&vp, Point::new(50.0, 100.0)).unwrap();
        let r2 = od.picking_ray(&vp, Point::new(150.0, 100.0)).unwrap();
        assert!(
            approx3(r1.direction, r2.direction, 1e-6),
            "ortho rays parallel"
        );
        assert!(
            approx3(r1.direction, -od.backward, 1e-6),
            "ortho dir = forward"
        );
        assert!(
            r1.origin.distance_to(r2.origin) > 0.1,
            "ortho origins differ"
        );
        // Outside viewport: no ray.
        assert!(od.picking_ray(&vp, Point::new(-1.0, 100.0)).is_none());
    }
}
