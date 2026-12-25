//! Where the shadow map of a light looks: the part of the scene
//! that the camera sees and that something may shade.
//!
//! Only the Vulkan renderer draws it, but choosing it is plain
//! math that runs everywhere.

use super::camera::CameraDerived;
use super::scene::{PreparedInstance, PreparedScene, SpatialResources, SpatialScene};
use super::spatial::{Mat4, Vec3, Vec4};

/// Texels around what matters, for the filter of the shader.
const MARGIN: f32 = 3.0;

/// A shadow map of one light for one camera.
pub(crate) struct ShadowView {
    /// From places relative to the camera to the map: x and y
    /// from -1 to 1, and depth from 0 at the side of the light.
    pub(crate) view_proj: Mat4,
    /// Width of a texel in units of the scene.
    pub(crate) texel: f32,
    /// What is drawn in the map. It may be out of the picture.
    pub(crate) casters: PreparedScene,
}

/// From where to where something goes along an axis.
#[derive(Clone, Copy)]
struct Span {
    min: f32,
    max: f32,
}

impl Span {
    const NONE: Self = Self {
        min: f32::INFINITY,
        max: f32::NEG_INFINITY,
    };
    const ALL: Self = Self {
        min: f32::NEG_INFINITY,
        max: f32::INFINITY,
    };

    fn with(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    fn within(self, other: Self) -> Self {
        Self {
            min: self.min.max(other.min),
            max: self.max.min(other.max),
        }
    }

    fn grown(self, by: f32) -> Self {
        Self {
            min: self.min - by,
            max: self.max + by,
        }
    }

    fn is_empty(self) -> bool {
        self.min > self.max
    }
}

type Box3 = [Span; 3];

/// Box of an instance along the axes, relative to the camera.
/// `None` when it has no finite one.
fn box_of(entry: &PreparedInstance, axes: &[Vec3; 3], eye: Vec3) -> Option<Box3> {
    let aabb = entry.world_aabb?;
    let center = aabb.center() - eye;
    let half = aabb.extents();
    Some(axes.map(|a| {
        let middle = a.dot(center);
        let reach = a.x.abs() * half.x + a.y.abs() * half.y + a.z.abs() * half.z;
        Span {
            min: middle - reach,
            max: middle + reach,
        }
    }))
}

impl ShadowView {
    /// `seen` is the scene as prepared for `camera`, and `side`
    /// the texels of a side of the map. `None` when no light
    /// casts shadows or none would be seen.
    pub(crate) fn fit(
        scene: &SpatialScene,
        resources: &SpatialResources,
        camera: &CameraDerived,
        seen: &PreparedScene,
        side: u32,
    ) -> Option<Self> {
        let (_, direction) = scene.shadow_light()?;
        let back = -direction.normalized()?;
        // Any two axes across the light, the same in every frame.
        let aside = if back.y.abs() < 0.9 {
            Vec3::UNIT_Y
        } else {
            Vec3::UNIT_X
        };
        let right = aside.cross(back).normalized()?;
        let axes = [right, back.cross(right), back];
        let eye = camera.position;

        // Unlit objects are out of this: they may be the sky.
        let lit = |entry: &&PreparedInstance| !entry.material.unlit;
        let mut surfaces = [Span::NONE; 3];
        for entry in seen.eligible().filter(lit) {
            let place = box_of(entry, &axes, eye).unwrap_or([Span::ALL; 3]);
            surfaces = std::array::from_fn(|i| surfaces[i].with(place[i]));
        }
        let mut picture = [Span::NONE; 3];
        for corner in 0..8 {
            let at = |bit: u32| f32::from(u8::from(corner & bit != 0));
            let ndc = Vec3::new(at(1) * 2.0 - 1.0, at(2) * 2.0 - 1.0, at(4));
            let place = camera.unproject_point(ndc)? - eye;
            picture = std::array::from_fn(|i| {
                let along = axes[i].dot(place);
                picture[i].with(Span {
                    min: along,
                    max: along,
                })
            });
        }
        let mut casters = scene.prepare(resources, None);
        let mut blocking = [Span::NONE; 3];
        for entry in casters.eligible().filter(lit) {
            if let Some(place) = box_of(entry, &axes, eye) {
                blocking = std::array::from_fn(|i| blocking[i].with(place[i]));
            }
        }
        let area = [0, 1].map(|i| surfaces[i].within(picture[i]).within(blocking[i]));
        if area.iter().any(|span| span.is_empty()) {
            return None;
        }

        // The size changes in steps and the map moves by whole
        // texels, so that still shadows do not shimmer when the
        // camera or something else moves.
        let size = (area[0].max - area[0].min).max(area[1].max - area[1].min);
        let texel = size / (side as f32 - 2.0 * MARGIN - 1.0);
        let texel = ((texel.log2() * 4.0).ceil() / 4.0).exp2();
        if !texel.is_normal() {
            return None;
        }
        let middle: [f32; 2] = std::array::from_fn(|i| {
            let (axis, step) = (axes[i], f64::from(texel));
            let eye = f64::from(axis.x) * f64::from(eye.x)
                + f64::from(axis.y) * f64::from(eye.y)
                + f64::from(axis.z) * f64::from(eye.z);
            let middle = (f64::from(area[i].min) + f64::from(area[i].max)) / 2.0;
            (((middle + eye) / step).round() * step - eye) as f32
        });

        // Only what is over the area takes part in the depth.
        let reach = area.map(|span| span.grown(MARGIN * texel));
        let mut depth = Span::NONE;
        for entry in &mut casters.entries {
            let place = box_of(entry, &axes, eye).filter(|place| {
                entry.eligible
                    && !entry.material.unlit
                    && [0, 1]
                        .iter()
                        .all(|i| !place[*i].within(reach[*i]).is_empty())
            });
            entry.eligible = place.is_some();
            if let Some(place) = place {
                depth = depth.with(place[2]);
            }
        }
        if depth.is_empty() {
            return None;
        }
        let depth = depth.grown(texel);
        let range = depth.max - depth.min;
        let scale = 2.0 / (texel * side as f32);
        let row =
            |axis: Vec3, by: f32, add: f32| Vec4::new(axis.x * by, axis.y * by, axis.z * by, add);
        let view_proj = Mat4::from_rows([
            row(axes[0], scale, -middle[0] * scale),
            row(axes[1], scale, -middle[1] * scale),
            row(axes[2], -1.0 / range, depth.max / range),
            Vec4::new(0.0, 0.0, 0.0, 1.0),
        ]);
        view_proj.is_finite().then_some(Self {
            view_proj,
            texel,
            casters,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::camera::{Camera, CameraProjection};
    use crate::core::light::SpatialLight;
    use crate::core::material::SpatialMaterial;
    use crate::core::mesh::fixtures;
    use crate::core::spatial::Affine3D;

    const SIDE: u32 = 512;

    fn scene_at(places: &[Vec3]) -> (SpatialResources, SpatialScene) {
        let mut meshes = SpatialResources::new();
        let cube = meshes.insert(fixtures::cube()).unwrap();
        let mut scene = SpatialScene::new();
        for place in places {
            let place = Affine3D::from_translation(*place);
            scene.add_instance(&meshes, cube, place, true).unwrap();
        }
        let sun = SpatialLight::directional(Vec3::new(1.0, -2.0, -0.5));
        scene.add_light(sun.cast_shadows()).unwrap();
        (meshes, scene)
    }

    fn fit(meshes: &SpatialResources, scene: &SpatialScene, eye: Vec3) -> Option<ShadowView> {
        let lens = CameraProjection::Perspective { fov_y_radians: 0.8 };
        let target = eye - Vec3::new(0.0, 0.0, 8.0);
        let mut camera = Camera::look_at(eye, target, lens, 0.1, 100.0).unwrap();
        let camera = camera.derived().unwrap();
        let seen = scene.prepare(meshes, Some(&camera.frustum));
        ShadowView::fit(scene, meshes, &camera, &seen, SIDE)
    }

    #[test]
    fn the_map_covers_the_objects_and_what_shades_them() {
        // The second cube is over the picture, towards the light.
        let away = Vec3::new(-6.0, 12.0, 3.0);
        let (meshes, scene) = scene_at(&[Vec3::ZERO, away, Vec3::new(40.0, 0.0, 0.0)]);
        let eye = Vec3::new(0.0, 0.0, 8.0);
        let view = fit(&meshes, &scene, eye).unwrap();
        let drawn: Vec<u64> = view.casters.eligible().map(|e| e.instance.0).collect();
        assert_eq!(drawn, [0, 1], "the last one shades nothing seen");
        for corner in 0..8 {
            let side = |bit: u32| if corner & bit != 0 { 1.0 } else { -1.0 };
            let corner = Vec3::new(side(1), side(2), side(4));
            let place = view.view_proj.transform_point(corner - eye).unwrap();
            assert!(place.x.abs() < 1.0 && place.y.abs() < 1.0, "{place:?}");
            assert!((0.0..=1.0).contains(&place.z), "{place:?}");
            let nearer = view.view_proj.transform_point(corner + away - eye).unwrap();
            assert!((0.0..place.z).contains(&nearer.z), "{nearer:?}");
        }
        // The map is not spent on what is far from the picture.
        assert!(view.texel < 12.0 / SIDE as f32);
    }

    #[test]
    fn the_map_moves_by_whole_texels() {
        let (meshes, scene) = scene_at(&[Vec3::new(5_000.0, 0.0, 0.0)]);
        let texel_of = |eye: Vec3| {
            let view = fit(&meshes, &scene, eye).unwrap();
            let place = view
                .view_proj
                .transform_point(Vec3::new(5_000.0, 0.0, 0.0) - eye);
            let place = place.unwrap() * (SIDE as f32 / 2.0);
            (view.texel, place.x.rem_euclid(1.0), place.y.rem_euclid(1.0))
        };
        let (texel, x, y) = texel_of(Vec3::new(5_000.0, 0.0, 8.0));
        for step in 1..20 {
            let step = step as f32 * 0.03125;
            let moved = texel_of(Vec3::new(5_000.0 + step, step * 0.5, 8.0));
            assert_eq!(moved.0, texel);
            let apart = |a: f32, b: f32| ((a - b + 0.5).rem_euclid(1.0) - 0.5).abs();
            assert!(apart(moved.1, x) < 0.02 && apart(moved.2, y) < 0.02);
        }
    }

    #[test]
    fn no_map_without_lit_objects_or_a_light_that_asks_for_it() {
        let eye = Vec3::new(0.0, 0.0, 8.0);
        let (meshes, mut scene) = scene_at(&[Vec3::ZERO]);
        assert!(fit(&meshes, &scene, eye).is_some());
        assert!(fit(&meshes, &scene, Vec3::new(500.0, 0.0, 8.0)).is_none());
        let id = scene.prepare(&meshes, None).entries[0].instance;
        scene.set_material(id, SpatialMaterial::unlit(crate::Color(9, 9, 9)));
        assert!(fit(&meshes, &scene, eye).is_none());
        let mut plain = SpatialScene::new();
        let cube = scene.get(id).unwrap().mesh;
        let place = Affine3D::IDENTITY;
        plain.add_instance(&meshes, cube, place, true).unwrap();
        assert!(fit(&meshes, &plain, eye).is_none());
    }
}
