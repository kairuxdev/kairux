//! Validated CPU-side mesh representation (KGA.1).
//!
//! A `MeshData` is plain owned vertex/index storage in
//! triangle topology, checked before registration
//! (`validate`). This module is asset data only: no GPU
//! buffers, no scene graph, no importers. CPU layout here
//! does not define any future shader upload ABI (see the
//! KGA.1 record in `kmath-audit.md`).

use crate::core::skeleton::VertexJoints;
use crate::core::spatial::{Aabb3d, Affine3D, BoundingSphere, Vec3};

/// Maximum vertices in one mesh (checked before allocation
/// by callers that build untrusted data; `validate`
/// re-checks lengths).
pub const MAX_MESH_VERTICES: usize = 1 << 20;
/// Maximum indices in one mesh (must be a multiple of 3).
pub const MAX_MESH_INDICES: usize = 3 << 20;
/// Maximum accounted bytes of one mesh including a fixed
/// metadata allowance.
pub const MAX_MESH_BYTES: usize = 64 * 1024 * 1024;
/// Fixed per-mesh metadata allowance in byte accounting.
pub const MESH_METADATA_BYTES: usize = 64;

/// Explicit validation failures. Bad geometry is reported,
/// never silently repaired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshError {
    TooManyVertices {
        count: usize,
    },
    TooManyIndices {
        count: usize,
    },
    IndexCountNotMultipleOfThree {
        count: usize,
    },
    IndexOutOfBounds {
        index: u32,
        vertex_count: usize,
    },
    NonFinitePosition {
        vertex: usize,
    },
    NonFiniteNormal {
        vertex: usize,
    },
    NonFiniteTexCoord {
        vertex: usize,
    },
    NormalLengthMismatch {
        normals: usize,
        positions: usize,
    },
    TexCoordLengthMismatch {
        tex_coords: usize,
        positions: usize,
    },
    JointLengthMismatch {
        joints: usize,
        positions: usize,
    },
    /// A joint over the limit, or weights that are negative or do
    /// not add up to 1.
    InvalidJoints {
        vertex: usize,
    },
    MeshTooLarge {
        bytes: usize,
    },
}

impl std::fmt::Display for MeshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyVertices { count } => {
                write!(f, "mesh has {count} vertices (limit {MAX_MESH_VERTICES})")
            }
            Self::TooManyIndices { count } => {
                write!(f, "mesh has {count} indices (limit {MAX_MESH_INDICES})")
            }
            Self::IndexCountNotMultipleOfThree { count } => {
                write!(
                    f,
                    "index count {count} is not a multiple of 3 (triangle topology)"
                )
            }
            Self::IndexOutOfBounds {
                index,
                vertex_count,
            } => {
                write!(f, "index {index} out of bounds for {vertex_count} vertices")
            }
            Self::NonFinitePosition { vertex } => {
                write!(f, "position of vertex {vertex} is not finite")
            }
            Self::NonFiniteNormal { vertex } => {
                write!(f, "normal of vertex {vertex} is not finite")
            }
            Self::NonFiniteTexCoord { vertex } => {
                write!(f, "tex coord of vertex {vertex} is not finite")
            }
            Self::NormalLengthMismatch { normals, positions } => {
                write!(f, "{normals} normals for {positions} positions")
            }
            Self::TexCoordLengthMismatch {
                tex_coords,
                positions,
            } => {
                write!(f, "{tex_coords} tex coords for {positions} positions")
            }
            Self::JointLengthMismatch { joints, positions } => {
                write!(f, "joints of {joints} vertices for {positions} positions")
            }
            Self::InvalidJoints { vertex } => {
                write!(f, "joints or weights of vertex {vertex} are not valid")
            }
            Self::MeshTooLarge { bytes } => {
                write!(f, "mesh accounts {bytes} bytes (limit {MAX_MESH_BYTES})")
            }
        }
    }
}

impl std::error::Error for MeshError {}

/// CPU mesh: positions always; normals and tex coords only
/// when supplied (lengths must then match positions);
/// 32-bit indices, triangle topology.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshData {
    pub positions: Vec<Vec3>,
    pub normals: Option<Vec<Vec3>>,
    /// Place of each vertex in the textures of the material,
    /// from `[0.0, 0.0]` at the top left corner of the picture.
    pub tex_coords: Option<Vec<[f32; 2]>>,
    pub indices: Vec<u32>,
    /// Joints that each vertex follows, in meshes that bend (see
    /// [`SpatialSkeleton`](crate::SpatialSkeleton)).
    pub joints: Option<Vec<VertexJoints>>,
}

/// Local-space bounds of a validated mesh. `None` only for
/// an empty mesh (no positions); degenerate point/line/
/// plane meshes still produce proper degenerate bounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshBounds {
    pub aabb: Aabb3d,
    pub sphere: BoundingSphere,
}

impl MeshData {
    pub fn new(
        positions: Vec<Vec3>,
        normals: Option<Vec<Vec3>>,
        tex_coords: Option<Vec<[f32; 2]>>,
        indices: Vec<u32>,
    ) -> Self {
        Self {
            positions,
            normals,
            tex_coords,
            indices,
            joints: None,
        }
    }

    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    pub fn index_count(&self) -> usize {
        self.indices.len()
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    /// Accounted retained bytes from actual storage
    /// capacities plus the fixed metadata allowance.
    /// Checked: saturates to `usize::MAX` on overflow so
    /// budget comparisons fail closed.
    pub fn accounted_bytes(&self) -> usize {
        let mut total = MESH_METADATA_BYTES;
        let add = |total: &mut usize, capacity: usize, elem: usize| {
            *total = total.saturating_add(capacity.saturating_mul(elem));
        };
        add(&mut total, self.positions.capacity(), size_of::<Vec3>());
        if let Some(n) = &self.normals {
            add(&mut total, n.capacity(), size_of::<Vec3>());
        }
        if let Some(t) = &self.tex_coords {
            add(&mut total, t.capacity(), size_of::<[f32; 2]>());
        }
        if let Some(joints) = &self.joints {
            add(&mut total, joints.capacity(), size_of::<VertexJoints>());
        }
        add(&mut total, self.indices.capacity(), size_of::<u32>());
        total
    }

    /// Full validation per the KGA.1 contract. Degenerate
    /// triangles (zero-area positions) are valid geometry
    /// and pass; only structural/finiteness/budget
    /// violations fail.
    pub fn validate(&self) -> Result<(), MeshError> {
        if self.positions.len() > MAX_MESH_VERTICES {
            return Err(MeshError::TooManyVertices {
                count: self.positions.len(),
            });
        }
        if self.indices.len() > MAX_MESH_INDICES {
            return Err(MeshError::TooManyIndices {
                count: self.indices.len(),
            });
        }
        if !self.indices.len().is_multiple_of(3) {
            return Err(MeshError::IndexCountNotMultipleOfThree {
                count: self.indices.len(),
            });
        }
        if self
            .normals
            .as_ref()
            .is_some_and(|n| n.len() != self.positions.len())
        {
            return Err(MeshError::NormalLengthMismatch {
                normals: self.normals.as_ref().unwrap().len(),
                positions: self.positions.len(),
            });
        }
        if self
            .tex_coords
            .as_ref()
            .is_some_and(|t| t.len() != self.positions.len())
        {
            return Err(MeshError::TexCoordLengthMismatch {
                tex_coords: self.tex_coords.as_ref().unwrap().len(),
                positions: self.positions.len(),
            });
        }
        if let Some(joints) = &self.joints {
            if joints.len() != self.positions.len() {
                return Err(MeshError::JointLengthMismatch {
                    joints: joints.len(),
                    positions: self.positions.len(),
                });
            }
            if let Some(vertex) = joints.iter().position(|joints| !joints.is_valid()) {
                return Err(MeshError::InvalidJoints { vertex });
            }
        }
        for (vertex, p) in self.positions.iter().enumerate() {
            if !p.is_finite() {
                return Err(MeshError::NonFinitePosition { vertex });
            }
        }
        if let Some(normals) = &self.normals {
            for (vertex, n) in normals.iter().enumerate() {
                if !n.is_finite() {
                    return Err(MeshError::NonFiniteNormal { vertex });
                }
            }
        }
        if let Some(tex) = &self.tex_coords {
            for (vertex, t) in tex.iter().enumerate() {
                if !t[0].is_finite() || !t[1].is_finite() {
                    return Err(MeshError::NonFiniteTexCoord { vertex });
                }
            }
        }
        let vertex_count = self.positions.len() as u32;
        for &index in &self.indices {
            if index >= vertex_count {
                return Err(MeshError::IndexOutOfBounds {
                    index,
                    vertex_count: self.positions.len(),
                });
            }
        }
        let bytes = self.accounted_bytes();
        if bytes > MAX_MESH_BYTES {
            return Err(MeshError::MeshTooLarge { bytes });
        }
        Ok(())
    }

    /// Local bounds from validated positions. Returns
    /// `None` for an empty mesh. Assumes `validate()`
    /// passed (finite positions); tests assert containment
    /// of every vertex.
    pub fn bounds(&self) -> Option<MeshBounds> {
        let first = *self.positions.first()?;
        let mut lo = first;
        let mut hi = first;
        for p in &self.positions[1..] {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
        let aabb = Aabb3d { min: lo, max: hi };
        Some(MeshBounds {
            sphere: BoundingSphere::from_aabb(&aabb),
            aabb,
        })
    }
}

/// Where the vertices of each joint are when nothing is bent. A
/// bent vertex is between the places its joints take it to, so the
/// boxes, moved by a pose, hold the bent mesh.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct JointBounds {
    /// Joints that a pose needs.
    pub(crate) count: usize,
    boxes: Vec<(usize, Aabb3d)>,
}

impl JointBounds {
    /// `None` for a mesh that does not bend.
    pub(crate) fn of(mesh: &MeshData) -> Option<Self> {
        let joints = mesh.joints.as_ref()?;
        let named = joints.iter().flat_map(|vertex| vertex.joints);
        let count = named.map(|joint| usize::from(joint) + 1).max()?;
        let mut boxes: Vec<Option<Aabb3d>> = vec![None; count];
        for (point, vertex) in mesh.positions.iter().zip(joints) {
            for (joint, weight) in vertex.joints.iter().zip(vertex.weights) {
                if weight > 0.0 {
                    let held = &mut boxes[usize::from(*joint)];
                    let (min, max) = held.map_or((*point, *point), |b| (b.min, b.max));
                    *held = Some(Aabb3d {
                        min: min.min(*point),
                        max: max.max(*point),
                    });
                }
            }
        }
        let boxes = boxes.into_iter().enumerate();
        Some(Self {
            count,
            boxes: boxes.filter_map(|(i, b)| Some((i, b?))).collect(),
        })
    }

    /// Box of the mesh in a pose, moved by `place`. `None` when it
    /// is not finite.
    pub(crate) fn posed(&self, pose: &[Affine3D], place: &Affine3D) -> Option<Aabb3d> {
        self.boxes
            .iter()
            .map(|(joint, held)| held.transform_affine(&place.compose(pose[*joint])))
            .reduce(|a, b| Aabb3d {
                min: a.min.min(b.min),
                max: a.max.max(b.max),
            })
            .filter(|held| held.min.is_finite() && held.max.is_finite())
    }
}

/// Minimal deterministic geometry fixtures (tests and
/// Gallery). Independently defined coordinates/indices; no
/// procedural modeling engine.
pub mod fixtures {
    use super::{MeshData, Vec3};

    /// Single triangle in the XY plane, normal +Z,
    /// counter-clockwise seen from +Z.
    pub fn triangle() -> MeshData {
        MeshData::new(
            vec![
                Vec3::new(-0.5, -0.5, 0.0),
                Vec3::new(0.5, -0.5, 0.0),
                Vec3::new(0.0, 0.5, 0.0),
            ],
            Some(vec![Vec3::UNIT_Z, Vec3::UNIT_Z, Vec3::UNIT_Z]),
            Some(vec![[0.0, 1.0], [1.0, 1.0], [0.5, 0.0]]),
            vec![0, 1, 2],
        )
    }

    /// Unit quad (2x2) in the XY plane, normal +Z, CCW
    /// seen from +Z.
    pub fn quad() -> MeshData {
        MeshData::new(
            vec![
                Vec3::new(-1.0, -1.0, 0.0),
                Vec3::new(1.0, -1.0, 0.0),
                Vec3::new(1.0, 1.0, 0.0),
                Vec3::new(-1.0, 1.0, 0.0),
            ],
            Some(vec![Vec3::UNIT_Z; 4]),
            Some(vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]]),
            vec![0, 1, 2, 0, 2, 3],
        )
    }

    /// Sphere of radius 1 with smooth normals, of `rings` bands
    /// from pole to pole (2 or more) and `segments` around (3 or
    /// more).
    pub fn sphere(rings: u32, segments: u32) -> MeshData {
        use std::f32::consts::{PI, TAU};
        let (rings, segments) = (rings.max(2), segments.max(3));
        let mut positions = Vec::new();
        let mut tex_coords = Vec::new();
        for ring in 0..=rings {
            let (radius, y) = (PI * ring as f32 / rings as f32).sin_cos();
            for segment in 0..=segments {
                let (x, z) = (TAU * segment as f32 / segments as f32).sin_cos();
                positions.push(Vec3::new(radius * x, y, radius * z));
                tex_coords.push([segment as f32 / segments as f32, ring as f32 / rings as f32]);
            }
        }
        let row = segments + 1;
        let mut indices = Vec::new();
        for ring in 0..rings {
            for a in (0..segments).map(|segment| ring * row + segment) {
                // The poles have one triangle, not two.
                if ring > 0 {
                    indices.extend([a, a + row, a + 1]);
                }
                if ring + 1 < rings {
                    indices.extend([a + 1, a + row, a + row + 1]);
                }
            }
        }
        MeshData {
            normals: Some(positions.clone()),
            positions,
            tex_coords: Some(tex_coords),
            indices,
            joints: None,
        }
    }

    /// Indexed unit cube (side 2, centered at origin) with
    /// per-face normals (24 vertices) and a whole picture on
    /// each face. Faces wound CCW
    /// seen from outside.
    pub fn cube() -> MeshData {
        // (face normal, four corners CCW from outside)
        let faces: [(Vec3, [Vec3; 4]); 6] = [
            (
                Vec3::new(0.0, 0.0, 1.0),
                [
                    Vec3::new(-1.0, -1.0, 1.0),
                    Vec3::new(1.0, -1.0, 1.0),
                    Vec3::new(1.0, 1.0, 1.0),
                    Vec3::new(-1.0, 1.0, 1.0),
                ],
            ),
            (
                Vec3::new(0.0, 0.0, -1.0),
                [
                    Vec3::new(1.0, -1.0, -1.0),
                    Vec3::new(-1.0, -1.0, -1.0),
                    Vec3::new(-1.0, 1.0, -1.0),
                    Vec3::new(1.0, 1.0, -1.0),
                ],
            ),
            (
                Vec3::new(1.0, 0.0, 0.0),
                [
                    Vec3::new(1.0, -1.0, 1.0),
                    Vec3::new(1.0, -1.0, -1.0),
                    Vec3::new(1.0, 1.0, -1.0),
                    Vec3::new(1.0, 1.0, 1.0),
                ],
            ),
            (
                Vec3::new(-1.0, 0.0, 0.0),
                [
                    Vec3::new(-1.0, -1.0, -1.0),
                    Vec3::new(-1.0, -1.0, 1.0),
                    Vec3::new(-1.0, 1.0, 1.0),
                    Vec3::new(-1.0, 1.0, -1.0),
                ],
            ),
            (
                Vec3::new(0.0, 1.0, 0.0),
                [
                    Vec3::new(-1.0, 1.0, 1.0),
                    Vec3::new(1.0, 1.0, 1.0),
                    Vec3::new(1.0, 1.0, -1.0),
                    Vec3::new(-1.0, 1.0, -1.0),
                ],
            ),
            (
                Vec3::new(0.0, -1.0, 0.0),
                [
                    Vec3::new(-1.0, -1.0, -1.0),
                    Vec3::new(1.0, -1.0, -1.0),
                    Vec3::new(1.0, -1.0, 1.0),
                    Vec3::new(-1.0, -1.0, 1.0),
                ],
            ),
        ];
        let mut positions = Vec::with_capacity(24);
        let mut normals = Vec::with_capacity(24);
        let mut tex_coords = Vec::with_capacity(24);
        let mut indices = Vec::with_capacity(36);
        for (normal, corners) in &faces {
            let base = positions.len() as u32;
            positions.extend_from_slice(corners);
            normals.extend(std::iter::repeat_n(*normal, 4));
            tex_coords.extend([[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]]);
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        MeshData::new(positions, Some(normals), Some(tex_coords), indices)
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures;
    use super::*;

    #[test]
    fn fixtures_validate_and_have_expected_geometry() {
        for mesh in [
            fixtures::triangle(),
            fixtures::quad(),
            fixtures::cube(),
            fixtures::sphere(6, 9),
        ] {
            mesh.validate().unwrap();
            let bounds = mesh.bounds().unwrap();
            for p in &mesh.positions {
                assert!(
                    bounds.aabb.contains_point(*p),
                    "vertex {p:?} outside bounds"
                );
                assert!(bounds.sphere.contains_point(*p));
            }
            // Winding: geometric normal agrees with the
            // supplied vertex normal on every triangle.
            let normals = mesh.normals.as_ref().unwrap();
            for tri in mesh.indices.as_chunks::<3>().0 {
                let (a, b, c) = (
                    mesh.positions[tri[0] as usize],
                    mesh.positions[tri[1] as usize],
                    mesh.positions[tri[2] as usize],
                );
                let geo = (b - a).cross(c - a);
                assert!(geo.dot(normals[tri[0] as usize]) > 0.0, "winding vs normal");
            }
        }
        let cube = fixtures::cube();
        let b = cube.bounds().unwrap();
        assert_eq!(b.aabb.min, Vec3::new(-1.0, -1.0, -1.0));
        assert_eq!(b.aabb.max, Vec3::new(1.0, 1.0, 1.0));
        assert_eq!(cube.vertex_count(), 24);
        assert_eq!(cube.triangle_count(), 12);
    }

    #[test]
    fn validation_rejects_each_structural_defect() {
        let mut non_finite = fixtures::triangle();
        non_finite.positions[1].x = f32::INFINITY;
        assert!(matches!(
            non_finite.validate(),
            Err(MeshError::NonFinitePosition { vertex: 1 })
        ));

        let mut bad_normal = fixtures::triangle();
        bad_normal.normals = Some(vec![Vec3::UNIT_Z; 2]);
        assert!(matches!(
            bad_normal.validate(),
            Err(MeshError::NormalLengthMismatch {
                normals: 2,
                positions: 3
            })
        ));

        let mut bad_index = fixtures::triangle();
        bad_index.indices = vec![0, 1, 3];
        assert!(matches!(
            bad_index.validate(),
            Err(MeshError::IndexOutOfBounds {
                index: 3,
                vertex_count: 3
            })
        ));

        let mut ragged = fixtures::triangle();
        ragged.indices = vec![0, 1];
        assert!(matches!(
            ragged.validate(),
            Err(MeshError::IndexCountNotMultipleOfThree { count: 2 })
        ));

        let mut bad_uv = fixtures::triangle();
        bad_uv.tex_coords = Some(vec![[0.0, f32::NAN], [0.0, 0.0], [0.0, 0.0]]);
        assert!(matches!(
            bad_uv.validate(),
            Err(MeshError::NonFiniteTexCoord { vertex: 0 })
        ));
    }

    #[test]
    fn empty_and_degenerate_meshes_have_distinct_semantics() {
        let empty = MeshData::default();
        empty.validate().unwrap();
        assert!(empty.bounds().is_none());

        // Degenerate (zero-area) triangle is valid geometry.
        let mut degenerate = fixtures::triangle();
        degenerate.positions[2] = degenerate.positions[0];
        degenerate.validate().unwrap();
        assert!(degenerate.bounds().is_some());

        // Single point mesh: degenerate point bounds, not empty.
        let point = MeshData::new(vec![Vec3::new(2.0, 3.0, 4.0)], None, None, vec![]);
        point.validate().unwrap();
        let b = point.bounds().unwrap();
        assert_eq!(b.aabb.min, b.aabb.max);
        assert_eq!(b.sphere.radius, 0.0);
    }

    #[test]
    fn accounted_bytes_track_capacity() {
        let mesh = fixtures::cube();
        let bytes = mesh.accounted_bytes();
        let expected = MESH_METADATA_BYTES
            + mesh.positions.capacity() * size_of::<Vec3>()
            + mesh.normals.as_ref().unwrap().capacity() * size_of::<Vec3>()
            + mesh.tex_coords.as_ref().unwrap().capacity() * size_of::<[f32; 2]>()
            + mesh.indices.capacity() * size_of::<u32>();
        assert_eq!(bytes, expected);
        assert!(bytes >= fixtures::cube().positions.len() * size_of::<Vec3>());
    }
}
