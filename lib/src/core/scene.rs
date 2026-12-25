//! Spatial resource store and minimal scene (KGA.1).
//!
//! Ownership model: `SpatialResources` alone owns mesh
//! data behind generational `MeshId` handles.
//! `SpatialScene` owns lightweight instances that reference
//! mesh IDs plus an `Affine3D` transform — vertex data is
//! never duplicated per instance. `prepare` folds both
//! into an immutable transient packet for a future
//! renderer; the packet is not a second authority.
//!
//! The scene is flat by design (world transforms only). It
//! is plain data consumed by the application layer and
//! read at frame preparation; it does not introduce a
//! second Runtime, StateStore, widget tree, or event loop.

use crate::core::light::{MAX_LIGHTS, SpatialLight};
use crate::core::material::SpatialMaterial;
use crate::core::mesh::{JointBounds, MAX_MESH_BYTES, MeshBounds, MeshData, MeshError};
use crate::core::skeleton::is_finite;
use crate::core::spatial::{
    Aabb3d, Affine3D, BoundingSphere, Frustum, FrustumClass, Ray3D, Vec3, ray_aabb_t,
    ray_triangle_watertight,
};
use crate::core::texture::{MAX_TEXTURE_SIDE, SpatialTexture, TextureEntry, TextureId};

/// Maximum simultaneously retained meshes.
pub const MAX_MESH_RESOURCES: usize = 1024;
/// Maximum accounted aggregate retained mesh bytes.
pub const MAX_TOTAL_MESH_BYTES: usize = 256 * 1024 * 1024;
/// Maximum live textures in one store.
pub const MAX_TEXTURE_RESOURCES: usize = 1024;
/// Maximum aggregate bytes of the pictures of those textures.
pub const MAX_TOTAL_TEXTURE_BYTES: usize = 256 * 1024 * 1024;
/// Maximum instances in one scene.
pub const MAX_INSTANCES: usize = 100_000;

/// Store/scene failures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneError {
    Mesh(MeshError),
    TooManyResources {
        count: usize,
    },
    TotalBytesExceeded {
        bytes: usize,
    },
    TooManyInstances {
        count: usize,
    },
    /// Generation would overflow u32; the slot is retired
    /// permanently rather than risking handle aliasing.
    GenerationExhausted,
    /// Instance references a mesh that does not resolve.
    UnknownMesh,
    /// A side of the picture is over [`MAX_TEXTURE_SIDE`].
    TextureTooLarge {
        width: usize,
        height: usize,
    },
    TooManyLights,
    /// A direction of no length, a range that is not positive,
    /// or a value that is not finite.
    InvalidLight,
    /// Only one light of a scene casts shadows, and it is
    /// directional.
    UnsupportedShadow,
    /// Too many joints, one before its parent, or one whose place
    /// at rest cannot be undone.
    InvalidSkeleton {
        joint: usize,
    },
    UnknownInstance,
    /// A pose needs a finite place for each joint of the mesh,
    /// which has none when it does not bend.
    InvalidPose {
        joints: usize,
    },
}

impl std::fmt::Display for SceneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mesh(e) => write!(f, "{e}"),
            Self::TooManyResources { count } => {
                write!(
                    f,
                    "{count} meshes or textures still live (limit {MAX_MESH_RESOURCES} of each)"
                )
            }
            Self::TotalBytesExceeded { bytes } => {
                write!(
                    f,
                    "aggregate bytes {bytes} exceed limit {MAX_TOTAL_MESH_BYTES}"
                )
            }
            Self::TooManyInstances { count } => {
                write!(f, "{count} instances (limit {MAX_INSTANCES})")
            }
            Self::GenerationExhausted => write!(f, "mesh handle generation exhausted"),
            Self::UnknownMesh => write!(f, "mesh handle does not resolve to a live resource"),
            Self::TextureTooLarge { width, height } => {
                write!(
                    f,
                    "texture of {width}x{height} (limit {MAX_TEXTURE_SIDE} a side)"
                )
            }
            Self::TooManyLights => write!(f, "more than {MAX_LIGHTS} lights"),
            Self::InvalidLight => write!(f, "light with an invalid direction, range or value"),
            Self::UnsupportedShadow => {
                write!(
                    f,
                    "shadows need one directional light, the only one with them"
                )
            }
            Self::InvalidSkeleton { joint } => write!(f, "joint {joint} is not valid"),
            Self::UnknownInstance => write!(f, "the scene has no such instance"),
            Self::InvalidPose { joints } => {
                write!(f, "pose without a finite place for each of {joints} joints")
            }
        }
    }
}

impl std::error::Error for SceneError {}

impl From<MeshError> for SceneError {
    fn from(e: MeshError) -> Self {
        Self::Mesh(e)
    }
}

/// Generational mesh handle: `(slot, generation)`. A stale
/// handle never resolves after its slot is reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MeshId {
    pub slot: u32,
    pub generation: u32,
}

/// Stable instance identity: monotonic, never reused
/// within a scene's lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InstanceId(pub u64);

struct MeshEntry {
    generation: u32,
    /// Content revision: bumped on every `replace` so a
    /// valid `MeshId` never identifies replaceable content
    /// (KGA.2 §7). `(MeshId, revision)` identifies content.
    revision: u64,
    mesh: MeshData,
    bounds: Option<MeshBounds>,
    joints: Option<JointBounds>,
    bytes: usize,
}

enum Slot {
    Live(Box<MeshEntry>),
    /// Freed slot awaiting reuse; `generation` is the
    /// generation the next occupant will carry.
    Free {
        generation: u32,
    },
    /// Generation overflowed: never reused again.
    Retired,
}

/// Store identity source (KGA.3 §5): every
/// `SpatialResources` instance receives a process-unique
/// id so identical `(slot, generation)` handles from
/// independent stores can never alias — in GPU caches or
/// prepared packets. Id 0 is never assigned.
static NEXT_STORE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Owns the meshes and textures of 3D scenes. The single
/// authority for their CPU data; instances reference them by
/// `MeshId` and `TextureId`.
pub struct SpatialResources {
    /// Process-unique store identity (see `NEXT_STORE_ID`).
    store_id: u64,
    /// Dies with the store: GPU caches watch it to free
    /// the meshes nobody can draw any more.
    alive: std::sync::Arc<()>,
    slots: Vec<Slot>,
    free_slots: Vec<u32>,
    live_count: usize,
    retained_bytes: usize,
    generation: u64,
    textures: std::collections::HashMap<TextureId, TextureEntry>,
    next_texture: std::num::NonZeroU32,
    texture_bytes: usize,
}

impl Default for SpatialResources {
    fn default() -> Self {
        Self {
            store_id: NEXT_STORE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            alive: std::sync::Arc::new(()),
            slots: Vec::new(),
            free_slots: Vec::new(),
            live_count: 0,
            retained_bytes: 0,
            generation: 0,
            textures: std::collections::HashMap::new(),
            next_texture: std::num::NonZeroU32::MIN,
            texture_bytes: 0,
        }
    }
}

impl SpatialResources {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg_attr(not(feature = "vulkan"), allow(dead_code))]
    pub(crate) fn alive(&self) -> std::sync::Weak<()> {
        std::sync::Arc::downgrade(&self.alive)
    }

    /// Process-unique identity of this store. GPU caches
    /// key on `(store_id, MeshId, revision)`.
    pub fn store_id(&self) -> u64 {
        self.store_id
    }

    /// Validates and registers a mesh. Budgets (per-mesh,
    /// aggregate bytes, resource count) are checked before
    /// any allocation beyond the input's own storage.
    pub fn insert(&mut self, mesh: MeshData) -> Result<MeshId, SceneError> {
        // Fail closed on generation exhaustion (KGA.2 §6):
        // saturation would let later mutations alias earlier
        // generations, so an exhausted counter refuses all
        // further mutation instead of wrapping/saturating.
        let next_generation = self
            .generation
            .checked_add(1)
            .ok_or(SceneError::GenerationExhausted)?;
        mesh.validate()?;
        let bytes = mesh.accounted_bytes();
        if bytes > MAX_MESH_BYTES {
            return Err(MeshError::MeshTooLarge { bytes }.into());
        }
        if self.live_count >= MAX_MESH_RESOURCES {
            return Err(SceneError::TooManyResources {
                count: self.live_count,
            });
        }
        let new_total = self
            .retained_bytes
            .checked_add(bytes)
            .ok_or(SceneError::TotalBytesExceeded { bytes: usize::MAX })?;
        if new_total > MAX_TOTAL_MESH_BYTES {
            return Err(SceneError::TotalBytesExceeded { bytes: new_total });
        }
        let bounds = mesh.bounds();
        let joints = JointBounds::of(&mesh);
        let id = if let Some(slot) = self.free_slots.pop() {
            let Slot::Free { generation } = self.slots[slot as usize] else {
                unreachable!("free list only holds Free slots")
            };
            self.slots[slot as usize] = Slot::Live(Box::new(MeshEntry {
                generation,
                revision: 0,
                mesh,
                bounds,
                joints,
                bytes,
            }));
            MeshId { slot, generation }
        } else {
            let slot = self.slots.len() as u32;
            self.slots.push(Slot::Live(Box::new(MeshEntry {
                generation: 0,
                revision: 0,
                mesh,
                bounds,
                joints,
                bytes,
            })));
            MeshId {
                slot,
                generation: 0,
            }
        };
        self.live_count += 1;
        self.retained_bytes = new_total;
        self.generation = next_generation;
        Ok(id)
    }

    fn entry(&self, id: MeshId) -> Option<&MeshEntry> {
        match self.slots.get(id.slot as usize) {
            Some(Slot::Live(entry)) if entry.generation == id.generation => Some(entry),
            _ => None,
        }
    }

    /// Live mesh for a handle; stale or invalid handles
    /// return `None`.
    pub fn get(&self, id: MeshId) -> Option<&MeshData> {
        self.entry(id).map(|e| &e.mesh)
    }

    pub fn bounds(&self, id: MeshId) -> Option<Option<MeshBounds>> {
        self.entry(id).map(|e| e.bounds)
    }

    /// Generation carried by a live handle (for prepared
    /// packets); `None` for stale handles.
    pub fn generation_of(&self, id: MeshId) -> Option<u32> {
        self.entry(id).map(|e| e.generation)
    }

    /// Content revision of a live handle: changes on every
    /// `replace`. GPU caches must key on `(MeshId,
    /// revision)` so replaced content can never reuse stale
    /// uploaded buffers (KGA.2 §7). `None` for stale handles.
    pub fn revision_of(&self, id: MeshId) -> Option<u64> {
        self.entry(id).map(|e| e.revision)
    }

    /// Removes a mesh and frees its slot for reuse with a
    /// bumped generation. Returns `false` for stale
    /// handles. Instances referencing the id stop
    /// resolving (prepared packets mark them ineligible).
    pub fn remove(&mut self, id: MeshId) -> bool {
        // Fail closed on generation exhaustion: refuse the
        // mutation rather than alias generations (KGA.2 §6).
        if self.generation.checked_add(1).is_none() {
            return false;
        }
        let Some(Slot::Live(entry)) = self.slots.get(id.slot as usize) else {
            return false;
        };
        if entry.generation != id.generation {
            return false;
        }
        // Next occupant generation; on u32 overflow the
        // slot retires permanently (never reused, so no
        // stale handle can ever alias a future resource).
        let replacement = match id.generation.checked_add(1) {
            Some(next) => Slot::Free { generation: next },
            None => Slot::Retired,
        };
        let Slot::Live(old) = std::mem::replace(&mut self.slots[id.slot as usize], replacement)
        else {
            unreachable!()
        };
        self.live_count -= 1;
        self.retained_bytes = self.retained_bytes.saturating_sub(old.bytes);
        if matches!(self.slots[id.slot as usize], Slot::Free { .. }) {
            self.free_slots.push(id.slot);
        }
        self.generation += 1;
        true
    }

    /// Replaces the mesh behind a handle, keeping the same
    /// `(slot, generation)` identity. Validates first;
    /// budgets account the size delta.
    pub fn replace(&mut self, id: MeshId, mesh: MeshData) -> Result<(), SceneError> {
        let next_generation = self
            .generation
            .checked_add(1)
            .ok_or(SceneError::GenerationExhausted)?;
        mesh.validate()?;
        let bytes = mesh.accounted_bytes();
        let bounds = mesh.bounds();
        let joints = JointBounds::of(&mesh);
        let Some(Slot::Live(entry)) = self.slots.get_mut(id.slot as usize) else {
            return Err(SceneError::UnknownMesh);
        };
        if entry.generation != id.generation {
            return Err(SceneError::UnknownMesh);
        }
        // Content revision exhaustion also fails closed:
        // (MeshId, revision) must never alias old content.
        let next_revision = entry
            .revision
            .checked_add(1)
            .ok_or(SceneError::GenerationExhausted)?;
        let new_total = self
            .retained_bytes
            .checked_sub(entry.bytes)
            .and_then(|b| b.checked_add(bytes))
            .ok_or(SceneError::TotalBytesExceeded { bytes: usize::MAX })?;
        if new_total > MAX_TOTAL_MESH_BYTES {
            return Err(SceneError::TotalBytesExceeded { bytes: new_total });
        }
        if bytes > MAX_MESH_BYTES {
            return Err(MeshError::MeshTooLarge { bytes }.into());
        }
        entry.mesh = mesh;
        entry.bounds = bounds;
        entry.joints = joints;
        entry.bytes = bytes;
        entry.revision = next_revision;
        self.retained_bytes = new_total;
        self.generation = next_generation;
        Ok(())
    }

    /// Registers a texture for the maps of the materials. The
    /// store may hold 1,024 of them and 256 MiB of pictures.
    pub fn insert_texture(&mut self, texture: SpatialTexture) -> Result<TextureId, SceneError> {
        let (width, height) = (texture.image.width, texture.image.height);
        if width.max(height) > MAX_TEXTURE_SIDE {
            return Err(SceneError::TextureTooLarge { width, height });
        }
        if self.textures.len() >= MAX_TEXTURE_RESOURCES {
            return Err(SceneError::TooManyResources {
                count: self.textures.len(),
            });
        }
        let bytes = self.texture_bytes.saturating_add(texture.bytes());
        if bytes > MAX_TOTAL_TEXTURE_BYTES {
            return Err(SceneError::TotalBytesExceeded { bytes });
        }
        let id = TextureId(self.next_texture);
        self.next_texture = self
            .next_texture
            .checked_add(1)
            .ok_or(SceneError::GenerationExhausted)?;
        self.texture_bytes = bytes;
        self.textures.insert(
            id,
            TextureEntry {
                texture,
                alive: std::sync::Arc::new(()),
            },
        );
        Ok(id)
    }

    /// Removes a texture. Materials that use it are drawn
    /// without it. Returns `false` when it was not here.
    pub fn remove_texture(&mut self, id: TextureId) -> bool {
        let Some(entry) = self.textures.remove(&id) else {
            return false;
        };
        self.texture_bytes -= entry.texture.bytes();
        true
    }

    pub fn texture(&self, id: TextureId) -> Option<&SpatialTexture> {
        self.textures.get(&id).map(|entry| &entry.texture)
    }

    #[cfg_attr(not(feature = "vulkan"), allow(dead_code))]
    pub(crate) fn texture_entry(&self, id: TextureId) -> Option<&TextureEntry> {
        self.textures.get(&id)
    }

    /// Bytes of the pictures of the live textures.
    pub fn texture_bytes(&self) -> usize {
        self.texture_bytes
    }

    pub fn live_count(&self) -> usize {
        self.live_count
    }

    /// Accounted retained bytes across live meshes.
    pub fn retained_bytes(&self) -> usize {
        self.retained_bytes
    }

    /// Bumped on every insert/remove/replace. At
    /// `u64::MAX` all further mutation is refused
    /// (fail-closed exhaustion, KGA.2 §6).
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

/// One spatial instance: mesh reference + world transform
/// + visibility. Data only; no widget involvement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialInstance {
    pub id: InstanceId,
    pub mesh: MeshId,
    pub transform: Affine3D,
    pub visible: bool,
    pub material: SpatialMaterial,
}

/// Change-kind generations of a scene (§16). Exhaustion
/// policy (KGA.2 §6): a counter at `u64::MAX` refuses
/// further mutation of its kind (fail closed) — saturation
/// would let distinct states share a generation value and
/// alias prepared packets, wrapping is worse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SceneGenerations {
    pub structure: u64,
    pub transforms: u64,
    pub visibility: u64,
    pub appearance: u64,
}

/// Flat minimal scene: ordered instances referencing mesh
/// resources owned elsewhere. Membership order is
/// insertion order; preparation preserves it.
#[derive(Clone, Default)]
pub struct SpatialScene {
    instances: Vec<SpatialInstance>,
    next_instance: u64,
    generations: SceneGenerations,
    lights: Vec<SpatialLight>,
    poses: std::collections::HashMap<InstanceId, std::sync::Arc<[Affine3D]>>,
    /// `None` until the application sets it.
    ambient: Option<(crate::Color, f32)>,
}

impl SpatialScene {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an instance; the mesh must currently resolve
    /// in `resources`. Bounded by `MAX_INSTANCES`.
    pub fn add_instance(
        &mut self,
        resources: &SpatialResources,
        mesh: MeshId,
        transform: Affine3D,
        visible: bool,
    ) -> Result<InstanceId, SceneError> {
        if resources.get(mesh).is_none() {
            return Err(SceneError::UnknownMesh);
        }
        if self.instances.len() >= MAX_INSTANCES {
            return Err(SceneError::TooManyInstances {
                count: self.instances.len(),
            });
        }
        if self.generations.structure.checked_add(1).is_none()
            || self.next_instance.checked_add(1).is_none()
        {
            return Err(SceneError::GenerationExhausted);
        }
        let id = InstanceId(self.next_instance);
        self.next_instance += 1;
        self.instances.push(SpatialInstance {
            id,
            mesh,
            transform,
            visible,
            material: SpatialMaterial::default(),
        });
        self.generations.structure += 1;
        Ok(id)
    }

    pub fn remove_instance(&mut self, id: InstanceId) -> bool {
        if self.generations.structure.checked_add(1).is_none() {
            return false;
        }
        let Some(pos) = self.instances.iter().position(|i| i.id == id) else {
            return false;
        };
        self.instances.remove(pos);
        self.poses.remove(&id);
        self.generations.structure += 1;
        true
    }

    pub fn set_transform(&mut self, id: InstanceId, transform: Affine3D) -> bool {
        if self.generations.transforms.checked_add(1).is_none() {
            return false;
        }
        let Some(inst) = self.instances.iter_mut().find(|i| i.id == id) else {
            return false;
        };
        inst.transform = transform;
        self.generations.transforms += 1;
        true
    }

    /// Bends an instance of a mesh with joints: `pose` has a value
    /// for each one, usually from
    /// [`SpatialSkeleton::pose`](crate::SpatialSkeleton::pose). An instance
    /// without a pose shows its mesh at rest.
    pub fn set_pose(
        &mut self,
        resources: &SpatialResources,
        id: InstanceId,
        pose: impl Into<std::sync::Arc<[Affine3D]>>,
    ) -> Result<(), SceneError> {
        let next = self.generations.transforms.checked_add(1);
        let next = next.ok_or(SceneError::GenerationExhausted)?;
        let mesh = self.get(id).ok_or(SceneError::UnknownInstance)?.mesh;
        let entry = resources.entry(mesh).ok_or(SceneError::UnknownMesh)?;
        let joints = entry.joints.as_ref().map_or(0, |joints| joints.count);
        let pose = pose.into();
        if joints == 0 || pose.len() < joints || !pose.iter().all(is_finite) {
            return Err(SceneError::InvalidPose { joints });
        }
        self.poses.insert(id, pose);
        self.generations.transforms = next;
        Ok(())
    }

    /// The pose of an instance, with the joints of its mesh. `None`
    /// when it has none, or not enough for a mesh that was replaced.
    pub(crate) fn posed<'a>(
        &'a self,
        resources: &'a SpatialResources,
        id: InstanceId,
        mesh: MeshId,
    ) -> Option<(&'a [Affine3D], &'a JointBounds)> {
        let pose = self.poses.get(&id)?;
        let joints = resources.entry(mesh)?.joints.as_ref()?;
        Some((pose.get(..joints.count)?, joints))
    }

    /// World bounds of an instance whose mesh has some.
    fn instance_bounds(
        &self,
        resources: &SpatialResources,
        inst: &SpatialInstance,
        local: &MeshBounds,
    ) -> (Option<Aabb3d>, BoundingSphere) {
        let Some((pose, joints)) = self.posed(resources, inst.id, inst.mesh) else {
            return transform_bounds(local, &inst.transform);
        };
        match joints.posed(pose, &inst.transform) {
            Some(aabb) => (Some(aabb), BoundingSphere::from_aabb(&aabb)),
            None => (
                None,
                BoundingSphere {
                    center: inst.transform.apply_point(local.sphere.center),
                    radius: f32::INFINITY,
                },
            ),
        }
    }

    pub fn set_visible(&mut self, id: InstanceId, visible: bool) -> bool {
        if self.generations.visibility.checked_add(1).is_none() {
            return false;
        }
        let Some(inst) = self.instances.iter_mut().find(|i| i.id == id) else {
            return false;
        };
        inst.visible = visible;
        self.generations.visibility += 1;
        true
    }

    /// Changes the color of an instance (light gray at first)
    /// and keeps the rest of its material.
    pub fn set_color(&mut self, id: InstanceId, color: crate::Color) -> bool {
        self.get(id)
            .map(|inst| SpatialMaterial {
                color,
                ..inst.material
            })
            .is_some_and(|material| self.set_material(id, material))
    }

    pub fn set_material(&mut self, id: InstanceId, material: SpatialMaterial) -> bool {
        if self.generations.appearance.checked_add(1).is_none() {
            return false;
        }
        let Some(inst) = self.instances.iter_mut().find(|i| i.id == id) else {
            return false;
        };
        inst.material = material;
        self.generations.appearance += 1;
        true
    }

    /// Adds a light, up to [`MAX_LIGHTS`]. A scene with no light
    /// and no ambient light of its own gets a default one.
    pub fn add_light(&mut self, light: SpatialLight) -> Result<(), SceneError> {
        if self.lights.len() >= MAX_LIGHTS {
            return Err(SceneError::TooManyLights);
        }
        if !light.is_valid() {
            return Err(SceneError::InvalidLight);
        }
        if light.casts_shadows() && (light.direction().is_none() || self.shadow_light().is_some()) {
            return Err(SceneError::UnsupportedShadow);
        }
        self.lights.push(light);
        Ok(())
    }

    /// Light that reaches every surface from all sides. It is
    /// white with intensity 0.2 until it is set.
    pub fn set_ambient(&mut self, color: crate::Color, intensity: f32) -> Result<(), SceneError> {
        if !intensity.is_finite() || intensity < 0.0 {
            return Err(SceneError::InvalidLight);
        }
        self.ambient = Some((color, intensity));
        Ok(())
    }

    /// The light that casts shadows: its place among the others
    /// and where it goes.
    pub(crate) fn shadow_light(&self) -> Option<(usize, Vec3)> {
        let index = self.lights.iter().position(SpatialLight::casts_shadows)?;
        Some((index, self.lights[index].direction()?))
    }

    pub fn lights(&self) -> &[SpatialLight] {
        &self.lights
    }

    /// Lighting for the shader: direction to the camera (used
    /// when `parallel`), ambient light, the lights, and the
    /// shadow map with its texel and the light it belongs to
    /// (-1 without shadows).
    #[cfg_attr(not(feature = "vulkan"), allow(dead_code))]
    pub(crate) fn packed_lighting(
        &self,
        eye: Vec3,
        backward: Vec3,
        parallel: bool,
        shadow: Option<&super::shadow::ShadowView>,
    ) -> Vec<f32> {
        let default = [SpatialLight::default_light()];
        let lights = if self.lights.is_empty() && self.ambient.is_none() {
            &default
        } else {
            self.lights.as_slice()
        };
        let (color, intensity) = self.ambient.unwrap_or((crate::Color(255, 255, 255), 0.2));
        let [r, g, b] = super::light::linear(color, intensity);
        let mut packed = vec![backward.x, backward.y, backward.z, f32::from(parallel)];
        packed.extend([r, g, b, lights.len() as f32]);
        packed.extend(lights.iter().flat_map(|light| light.packed(eye)));
        packed.resize(8 + MAX_LIGHTS * 8, 0.0);
        let map = shadow.zip(self.shadow_light());
        for i in 0..4 {
            let column = map.map_or(Default::default(), |(map, _)| map.view_proj.col(i));
            packed.extend([column.x, column.y, column.z, column.w]);
        }
        packed.extend(map.map_or([0.0, -1.0], |(map, (light, _))| [map.texel, light as f32]));
        packed
    }

    pub fn get(&self, id: InstanceId) -> Option<&SpatialInstance> {
        self.instances.iter().find(|i| i.id == id)
    }

    pub fn instance_count(&self) -> usize {
        self.instances.len()
    }

    pub fn generations(&self) -> SceneGenerations {
        self.generations
    }

    /// Folds instances against current resources into an
    /// immutable prepared packet. Optionally classifies
    /// each instance against a frustum: `Outside` is never
    /// eligible; `Intersecting` always stays eligible
    /// (conservative). Unbounded world bounds (non-finite
    /// transform results) classify as `Intersecting`.
    pub fn prepare(
        &self,
        resources: &SpatialResources,
        frustum: Option<&Frustum>,
    ) -> PreparedScene {
        let mut entries = Vec::with_capacity(self.instances.len());
        let mut invisible = 0usize;
        let mut unresolved = 0usize;
        let mut culled = 0usize;
        for inst in &self.instances {
            let resolved = resources.generation_of(inst.mesh);
            let entry_bounds = resources.bounds(inst.mesh);
            let (world_aabb, world_sphere) = match entry_bounds {
                Some(Some(b)) => self.instance_bounds(resources, inst, &b),
                Some(None) => (
                    None,
                    BoundingSphere {
                        center: inst.transform.apply_point(Vec3::ZERO),
                        radius: 0.0,
                    },
                ),
                None => (
                    None,
                    BoundingSphere {
                        center: Vec3::ZERO,
                        radius: f32::INFINITY,
                    },
                ),
            };
            let empty_mesh = matches!(entry_bounds, Some(None));
            let classification = match frustum {
                None => FrustumClass::Inside,
                Some(f) => classify(f, world_aabb.as_ref(), &world_sphere, empty_mesh),
            };
            let eligible = inst.visible
                && resolved.is_some()
                && !matches!(classification, FrustumClass::Outside);
            if !inst.visible {
                invisible += 1;
            } else if resolved.is_none() {
                unresolved += 1;
            } else if matches!(classification, FrustumClass::Outside) {
                culled += 1;
            }
            entries.push(PreparedInstance {
                instance: inst.id,
                mesh: inst.mesh,
                mesh_generation: resolved,
                mesh_revision: resources.revision_of(inst.mesh),
                transform: inst.transform,
                material: inst.material,
                world_aabb,
                world_sphere,
                classification,
                eligible,
            });
        }
        PreparedScene {
            resources_generation: resources.generation(),
            store_id: resources.store_id(),
            scene_generations: self.generations,
            entries,
            stats: PrepareStats {
                invisible,
                unresolved,
                culled,
            },
        }
    }
}

/// Conservative world bounds of local mesh bounds under an
/// affine transform. Returns `None` bounds when any
/// transformed corner is non-finite (unrepresentable):
/// reported as unbounded sphere instead of a wrong box.
fn transform_bounds(local: &MeshBounds, t: &Affine3D) -> (Option<Aabb3d>, BoundingSphere) {
    let aabb = local.aabb.transform_affine(t);
    if aabb.min.is_finite() && aabb.max.is_finite() {
        (Some(aabb), local.sphere.transform_affine(t))
    } else {
        (
            None,
            BoundingSphere {
                center: t.apply_point(local.sphere.center),
                radius: f32::INFINITY,
            },
        )
    }
}

fn classify(
    frustum: &Frustum,
    world_aabb: Option<&Aabb3d>,
    world_sphere: &BoundingSphere,
    empty_mesh: bool,
) -> FrustumClass {
    if empty_mesh {
        // No geometry: nothing can be outside or inside
        // meaningfully; treat as intersecting (conservative
        // for eligibility of a zero-area draw).
        return FrustumClass::Intersecting;
    }
    match world_aabb {
        Some(aabb) => frustum.classify_aabb(aabb),
        None => {
            let class = frustum.classify_sphere(world_sphere);
            if matches!(class, FrustumClass::Outside) && world_sphere.radius.is_infinite() {
                FrustumClass::Intersecting
            } else {
                class
            }
        }
    }
}

/// One prepared instance row. Vertex data is never
/// duplicated here; `mesh_generation` pins which resource
/// generation the packet was built against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreparedInstance {
    pub instance: InstanceId,
    pub mesh: MeshId,
    pub mesh_generation: Option<u32>,
    /// Content revision at prepare time: GPU resources are
    /// reused only when `(mesh, revision)` still matches
    /// (KGA.2 §7). `None` when the mesh does not resolve.
    pub mesh_revision: Option<u64>,
    pub transform: Affine3D,
    pub material: SpatialMaterial,
    /// `None` = unbounded/unrepresentable (never culled).
    pub world_aabb: Option<Aabb3d>,
    pub world_sphere: BoundingSphere,
    pub classification: FrustumClass,
    pub eligible: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrepareStats {
    pub invisible: usize,
    pub unresolved: usize,
    pub culled: usize,
}

/// Immutable transient packet: `(store_id,
/// resources_generation, scene_generations)` identify
/// exactly which persistent state it was folded from.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedScene {
    /// Store the packet was folded against (KGA.3 §5).
    pub store_id: u64,
    pub resources_generation: u64,
    pub scene_generations: SceneGenerations,
    pub entries: Vec<PreparedInstance>,
    pub stats: PrepareStats,
}

/// Explicit picking work budgets (KGA.3 §25). Exceeding
/// either refuses to claim a nearest hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickBudgets {
    pub max_candidates: usize,
    pub max_triangles: usize,
    /// Optional ray-parameter range cap (KGA.4 §20):
    /// hits with `t > max_t` are not reported. Camera
    /// callers pass `far - near` (ray origin sits on the
    /// near plane) so geometric picking agrees with the
    /// visible frustum range. `None` = unbounded (legacy).
    pub max_t: Option<f32>,
}

impl Default for PickBudgets {
    fn default() -> Self {
        Self {
            max_candidates: MAX_INSTANCES,
            max_triangles: 4_000_000,
            max_t: None,
        }
    }
}

/// One validated picking hit. `t` is the world-ray
/// parameter (unit directions from camera rays make it a
/// distance; the parameter is preserved exactly under the
/// local-space transform used for the narrow phase).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickHit {
    pub instance: InstanceId,
    pub mesh: MeshId,
    pub mesh_revision: u64,
    pub triangle_index: u32,
    pub t: f32,
    pub world_position: Vec3,
    pub local_position: Vec3,
    /// Barycentric weights [A, B, C] (sum ≈ 1).
    pub barycentric: [f32; 3],
    /// Geometric surface normal in world space (from the
    /// transformed winding).
    pub geometric_normal: Vec3,
    /// Barycentric-blended vertex normal in world space
    /// when the mesh supplies normals.
    pub interpolated_normal: Option<Vec3>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickStatus {
    Hit,
    Miss,
    /// No hit, but at least one candidate had a singular
    /// transform whose geometry could not be tested.
    Unsupported,
    /// A budget ran out mid-search: no nearest-hit claim
    /// (any partial hit is discarded).
    BudgetExhausted,
}

/// Full picking outcome with work accounting (§25).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickReport {
    pub status: PickStatus,
    pub hit: Option<PickHit>,
    /// Instances entering broad phase (visible + resolved
    /// + non-empty).
    pub candidates: usize,
    pub tested_triangles: usize,
    pub singular_instances: usize,
    pub unresolved_instances: usize,
}

impl SpatialScene {
    /// Resource-backed picking (§19-25): conservative
    /// world-AABB broad phase, watertight narrow phase in
    /// mesh-local space (ray parameter preserved, direction
    /// never renormalized), nearest hit by `t` with
    /// deterministic tie-break (earlier instance in scene
    /// order, then lower triangle index). Singular
    /// transforms are counted and skipped (never silently
    /// tested against wrong geometry); invisible/deleted
    /// instances never hit.
    pub fn pick(
        &self,
        resources: &SpatialResources,
        ray: &Ray3D,
        budgets: &PickBudgets,
    ) -> PickReport {
        let mut report = PickReport {
            status: PickStatus::Miss,
            hit: None,
            candidates: 0,
            tested_triangles: 0,
            singular_instances: 0,
            unresolved_instances: 0,
        };
        let mut best: Option<PickHit> = None;
        for inst in &self.instances {
            if !inst.visible {
                continue;
            }
            let Some(revision) = resources.revision_of(inst.mesh) else {
                report.unresolved_instances += 1;
                continue;
            };
            let mesh = resources.get(inst.mesh).expect("revision implies live");
            if mesh.indices.is_empty() {
                continue;
            }
            report.candidates += 1;
            if report.candidates > budgets.max_candidates {
                report.status = PickStatus::BudgetExhausted;
                report.hit = None;
                return report;
            }
            let bounds = resources.bounds(inst.mesh).expect("live");
            let world_aabb = match &bounds {
                Some(b) => self.instance_bounds(resources, inst, b).0,
                None => None,
            };
            if let Some(aabb) = &world_aabb
                && ray_aabb_t(ray, aabb).is_none()
            {
                continue; // justified exclusion only
            }
            let Some(inv) = inst.transform.inverse() else {
                report.singular_instances += 1;
                continue;
            };
            let local_ray = Ray3D::new(
                inv.apply_point(ray.origin),
                inv.apply_direction(ray.direction),
            );
            // Bent meshes are tested as they are seen.
            let joints = mesh.joints.as_deref().unwrap_or(&[]);
            let pose = self.posed(resources, inst.id, inst.mesh);
            let bent: Option<Vec<Vec3>> = pose.map(|(pose, _)| {
                let vertices = mesh.positions.iter().zip(joints);
                vertices
                    .map(|(point, joints)| joints.blend(pose).apply_point(*point))
                    .collect()
            });
            let positions = bent.as_ref().unwrap_or(&mesh.positions);
            for (tri_idx, tri) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
                if report.tested_triangles >= budgets.max_triangles {
                    report.status = PickStatus::BudgetExhausted;
                    report.hit = None;
                    return report;
                }
                report.tested_triangles += 1;
                let (a, b, c) = (
                    positions[tri[0] as usize],
                    positions[tri[1] as usize],
                    positions[tri[2] as usize],
                );
                let Some((t, bary)) = ray_triangle_watertight(&local_ray, a, b, c) else {
                    continue;
                };
                if budgets.max_t.is_some_and(|max_t| t > max_t) {
                    continue; // beyond permitted range (KGA.4 §20)
                }
                if best.as_ref().is_some_and(|h| t >= h.t) {
                    continue; // nearer, or exact tie -> earlier wins
                }
                let wa = inst.transform.apply_point(a);
                let wb = inst.transform.apply_point(b);
                let wc = inst.transform.apply_point(c);
                let geometric = (wb - wa).cross(wc - wa).normalized().unwrap_or(Vec3::ZERO);
                let interpolated = mesh.normals.as_ref().and_then(|ns| {
                    let mut local = Vec3::ZERO;
                    for (vertex, part) in tri.iter().zip(bary) {
                        let vertex = *vertex as usize;
                        let normal = match pose {
                            Some((pose, _)) => joints[vertex].blend(pose).apply_normal(ns[vertex]),
                            None => Some(ns[vertex]),
                        };
                        local = local + normal.unwrap_or(Vec3::ZERO) * part;
                    }
                    inst.transform.apply_normal(local)
                });
                best = Some(PickHit {
                    instance: inst.id,
                    mesh: inst.mesh,
                    mesh_revision: revision,
                    triangle_index: tri_idx as u32,
                    t,
                    world_position: ray.point_at(t),
                    local_position: local_ray.point_at(t),
                    barycentric: bary,
                    geometric_normal: geometric,
                    interpolated_normal: interpolated,
                });
            }
        }
        match best {
            Some(hit) => {
                report.status = PickStatus::Hit;
                report.hit = Some(hit);
            }
            None if report.singular_instances > 0 => {
                report.status = PickStatus::Unsupported;
            }
            None => {
                report.status = PickStatus::Miss;
            }
        }
        report
    }
}

/// What a 3D view shows: meshes, scene and camera, shared
/// between the view tree, the display list and the GPU.
// Only the Vulkan renderer reads the scene back.
#[cfg_attr(not(feature = "vulkan"), allow(dead_code))]
pub(crate) struct SpatialContent {
    pub(crate) resources: std::sync::Arc<SpatialResources>,
    pub(crate) scene: std::sync::Arc<SpatialScene>,
    camera: crate::core::camera::Camera,
    fingerprint: u64,
}

impl SpatialContent {
    pub(crate) fn new(
        resources: std::sync::Arc<SpatialResources>,
        scene: std::sync::Arc<SpatialScene>,
        camera: crate::core::camera::Camera,
    ) -> Self {
        use std::hash::{Hash, Hasher};
        // Scenes are often built again with the same content,
        // so what they hold is compared, not their counters.
        let mut hasher = std::hash::DefaultHasher::new();
        resources.store_id().hash(&mut hasher);
        for instance in &scene.instances {
            instance.id.hash(&mut hasher);
            instance.mesh.hash(&mut hasher);
            resources.revision_of(instance.mesh).hash(&mut hasher);
            instance.visible.hash(&mut hasher);
            for value in instance.material.packed() {
                value.to_bits().hash(&mut hasher);
            }
            for map in instance.material.maps() {
                map.filter(|id| resources.texture(*id).is_some())
                    .hash(&mut hasher);
            }
            let pose = scene.posed(&resources, instance.id, instance.mesh);
            let pose = pose.map_or(&[][..], |(pose, _)| pose);
            pose.len().hash(&mut hasher);
            for t in [&instance.transform].into_iter().chain(pose) {
                for column in [
                    t.linear.col(0),
                    t.linear.col(1),
                    t.linear.col(2),
                    t.translation,
                ] {
                    for value in [column.x, column.y, column.z] {
                        value.to_bits().hash(&mut hasher);
                    }
                }
            }
        }
        for value in scene.packed_lighting(Vec3::ZERO, Vec3::ZERO, false, None) {
            value.to_bits().hash(&mut hasher);
        }
        scene
            .shadow_light()
            .map(|(light, _)| light)
            .hash(&mut hasher);
        camera.hash_view(&mut hasher);
        Self {
            resources,
            scene,
            camera,
            fingerprint: hasher.finish(),
        }
    }

    /// Changes whenever the picture may change; the extent
    /// of the view is not part of it.
    pub(crate) fn fingerprint(&self) -> u64 {
        self.fingerprint
    }

    /// Matrices of the camera for a view of this shape.
    #[cfg_attr(not(feature = "vulkan"), allow(dead_code))]
    pub(crate) fn camera_for(&self, aspect: f32) -> Option<crate::core::camera::CameraDerived> {
        let mut camera = self.camera.clone();
        camera.set_aspect(aspect).then(|| camera.derived())?
    }
}

/// Where a [`SpatialView`](crate::SpatialView) was last drawn.
/// Keep one next to the state of the view and give it to the
/// widget; its copies share the same record.
#[derive(Clone, Debug, Default)]
pub struct SpatialPlacement {
    placed: std::sync::Arc<std::sync::Mutex<Option<Placed>>>,
}

#[derive(Clone, Copy, Debug)]
struct Placed {
    /// Extent of the view, at the origin.
    viewport: crate::core::camera::Viewport,
    /// Window to view coordinates.
    to_local: crate::core::Transform2D,
}

impl SpatialPlacement {
    pub fn new() -> Self {
        Self::default()
    }

    fn get(&self) -> Option<Placed> {
        *self.placed.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn set(
        &self,
        rect: crate::core::Rect,
        to_device: crate::core::Transform2D,
        density: f32,
    ) {
        let local = crate::core::Rect::new(0.0, 0.0, rect.width, rect.height);
        let physical = |size: f32| (size * density).round().max(0.0) as u32;
        let placed = crate::core::camera::Viewport::new(
            local,
            physical(rect.width),
            physical(rect.height),
            density,
        )
        .zip(to_device.inverse())
        .map(|(viewport, inverse)| Placed {
            viewport,
            to_local: crate::core::Transform2D::from_translation(-rect.x, -rect.y).concat(inverse),
        });
        *self.placed.lock().unwrap_or_else(|e| e.into_inner()) = placed;
    }

    pub(crate) fn identity(&self) -> usize {
        std::sync::Arc::as_ptr(&self.placed) as usize
    }

    /// Extent of the view with its top left corner at the
    /// origin, or `None` before the first frame.
    pub fn viewport(&self) -> Option<crate::core::camera::Viewport> {
        self.get().map(|placed| placed.viewport)
    }

    /// A window position, such as that of a gesture, in the
    /// coordinates of [`viewport`](Self::viewport).
    pub fn local_point(&self, position: (f32, f32)) -> Option<crate::core::Point> {
        let placed = self.get()?;
        let local = placed
            .to_local
            .map_point(crate::core::Point::new(position.0, position.1));
        placed.viewport.contains_logical(local).then_some(local)
    }

    /// What the view shows at a window position: the nearest
    /// triangle the camera sees there. `None` outside the view.
    pub fn pick(
        &self,
        resources: &SpatialResources,
        scene: &SpatialScene,
        camera: &crate::core::camera::Camera,
        position: (f32, f32),
    ) -> Option<PickReport> {
        let viewport = self.viewport()?;
        let point = self.local_point(position)?;
        let mut camera = camera.clone();
        camera.set_aspect(viewport.aspect()?);
        let (ray, range) = camera.derived()?.picking_ray_range(&viewport, point)?;
        let budgets = PickBudgets {
            max_t: Some(range),
            ..PickBudgets::default()
        };
        Some(scene.pick(resources, &ray, &budgets))
    }
}

impl PreparedScene {
    pub fn eligible_count(&self) -> usize {
        self.entries.iter().filter(|e| e.eligible).count()
    }

    /// Draw-eligible entries in scene order.
    pub fn eligible(&self) -> impl Iterator<Item = &PreparedInstance> {
        self.entries.iter().filter(|e| e.eligible)
    }
}

#[cfg(test)]
mod tests {
    use super::super::mesh::fixtures;
    use super::*;

    fn cube_world() -> (SpatialResources, Vec<MeshId>) {
        let mut res = SpatialResources::new();
        let id = res.insert(fixtures::cube()).unwrap();
        (res, vec![id])
    }

    #[test]
    fn generational_handles_reject_stale_reuse() {
        let (mut res, ids) = cube_world();
        let first = ids[0];
        assert!(res.get(first).is_some());
        assert!(res.remove(first));
        assert!(res.get(first).is_none());
        let second = res.insert(fixtures::cube()).unwrap();
        assert_eq!(second.slot, first.slot, "slot reused after free");
        assert_ne!(second.generation, first.generation);
        assert!(res.get(first).is_none(), "stale handle must not resolve");
        assert!(res.get(second).is_some());
        assert!(!res.remove(first), "stale remove is a no-op");
        let _ = res.bounds(second);
    }

    #[test]
    fn invalid_handles_never_resolve_or_panic() {
        let res = SpatialResources::new();
        assert!(
            res.get(MeshId {
                slot: 99,
                generation: 0
            })
            .is_none()
        );
        assert!(
            res.get(MeshId {
                slot: u32::MAX,
                generation: u32::MAX
            })
            .is_none()
        );
        assert!(
            res.bounds(MeshId {
                slot: 0,
                generation: 7
            })
            .is_none()
        );
    }

    #[test]
    fn textures_are_limited_and_never_come_back() {
        let picture = |width: usize, height: usize| {
            let pixels = std::sync::Arc::from(vec![9u8; width * height * 3]);
            SpatialTexture::new(crate::core::RgbImage::new_shared(pixels, width, height).unwrap())
        };
        let mut res = SpatialResources::new();
        let first = res.insert_texture(picture(4, 2)).unwrap();
        assert_eq!(res.texture_bytes(), 24);
        assert!(res.remove_texture(first) && !res.remove_texture(first));
        assert_eq!(res.texture_bytes(), 0);
        let second = res.insert_texture(picture(4, 2)).unwrap();
        assert_ne!(first, second);
        assert!(res.texture(first).is_none() && res.texture(second).is_some());

        assert!(matches!(
            res.insert_texture(picture(MAX_TEXTURE_SIDE + 1, 1)),
            Err(SceneError::TextureTooLarge { .. })
        ));
        // Six pictures of 48 MiB: the sixth does not fit.
        let large = picture(MAX_TEXTURE_SIDE, MAX_TEXTURE_SIDE);
        for _ in 0..5 {
            res.insert_texture(large.clone()).unwrap();
        }
        assert!(matches!(
            res.insert_texture(large),
            Err(SceneError::TotalBytesExceeded { .. })
        ));
    }

    #[test]
    fn resource_budgets_are_enforced_before_retention() {
        let mut res = SpatialResources::new();
        // Invalid mesh rejected without consuming a slot.
        let mut bad = fixtures::cube();
        bad.positions[0].y = f32::NAN;
        assert!(res.insert(bad).is_err());
        assert_eq!(res.live_count(), 0);
        assert_eq!(res.retained_bytes(), 0);

        let id = res.insert(fixtures::cube()).unwrap();
        let bytes = res.retained_bytes();
        assert!(bytes > 0);
        // Replacement accounting: same-size replace keeps bytes.
        res.replace(id, fixtures::cube()).unwrap();
        assert_eq!(res.retained_bytes(), bytes);
        assert!(
            res.replace(
                MeshId {
                    slot: 42,
                    generation: 0
                },
                fixtures::cube()
            )
            .is_err()
        );
        assert!(res.remove(id));
        assert_eq!(res.retained_bytes(), 0);
        assert_eq!(res.live_count(), 0);
    }

    #[test]
    fn shared_mesh_instances_and_prepared_packet() {
        let (res, ids) = cube_world();
        let cube = ids[0];
        let mut scene = SpatialScene::new();
        let base = scene.generations();
        let a = scene
            .add_instance(
                &res,
                cube,
                Affine3D::from_translation(Vec3::new(5.0, 0.0, 0.0)),
                true,
            )
            .unwrap();
        let b = scene
            .add_instance(
                &res,
                cube,
                Affine3D::from_translation(Vec3::new(-5.0, 0.0, 0.0)),
                false,
            )
            .unwrap();
        assert_eq!(scene.generations().structure, base.structure + 2);

        let packet = scene.prepare(&res, None);
        assert_eq!(packet.entries.len(), 2);
        assert_eq!(packet.eligible_count(), 1);
        assert_eq!(packet.stats.invisible, 1);
        assert_eq!(packet.entries[0].instance, a);
        assert_eq!(packet.entries[1].instance, b);
        // World bounds: cube [-1,1]^3 translated by +5x.
        let w = packet.entries[0].world_aabb.unwrap();
        assert!(
            w.min.x >= 3.9 && w.min.x <= 4.1 && w.max.x >= 5.9 && w.max.x <= 6.1,
            "translated bounds {w:?}"
        );

        // Transform mutation bumps only the transform counter.
        let g = scene.generations();
        assert!(scene.set_transform(b, Affine3D::IDENTITY));
        assert_eq!(scene.generations().transforms, g.transforms + 1);
        assert_eq!(scene.generations().structure, g.structure);
        assert!(scene.set_visible(b, true));
        assert_eq!(scene.generations().visibility, g.visibility + 1);
        assert_eq!(scene.prepare(&res, None).eligible_count(), 2);

        // Removal keeps order of the survivors.
        assert!(scene.remove_instance(a));
        assert!(!scene.remove_instance(a));
        let packet = scene.prepare(&res, None);
        assert_eq!(packet.entries[0].instance, b);
    }

    #[test]
    fn unknown_mesh_and_deleted_mesh_become_ineligible() {
        let (mut res, ids) = cube_world();
        let cube = ids[0];
        let mut scene = SpatialScene::new();
        assert_eq!(
            scene.add_instance(
                &res,
                MeshId {
                    slot: 9,
                    generation: 0
                },
                Affine3D::IDENTITY,
                true
            ),
            Err(SceneError::UnknownMesh)
        );
        scene
            .add_instance(&res, cube, Affine3D::IDENTITY, true)
            .unwrap();
        assert!(res.remove(cube));
        let packet = scene.prepare(&res, None);
        assert_eq!(packet.eligible_count(), 0);
        assert_eq!(packet.stats.unresolved, 1);
        assert!(packet.entries[0].mesh_generation.is_none());
    }

    #[test]
    fn instance_bounds_are_conservative_under_general_affines() {
        let (res, ids) = cube_world();
        let cube = ids[0];
        let transforms = [
            Affine3D::from_translation(Vec3::new(3.0, -2.0, 7.0)),
            Affine3D::from_scale(Vec3::new(4.0, 0.25, -2.0)),
            Affine3D {
                linear: crate::core::spatial::Mat3::from_rows([
                    Vec3::new(0.0, -2.0, 0.5),
                    Vec3::new(2.0, 0.0, 0.0),
                    Vec3::new(0.0, 0.0, 3.0),
                ]),
                translation: Vec3::new(10.0, 0.0, -4.0),
            },
        ];
        let mesh = res.get(cube).unwrap();
        let mut scene = SpatialScene::new();
        for t in &transforms {
            scene.add_instance(&res, cube, *t, true).unwrap();
        }
        let packet = scene.prepare(&res, None);
        for (entry, t) in packet.entries.iter().zip(&transforms) {
            let aabb = entry.world_aabb.unwrap();
            for p in &mesh.positions {
                assert!(
                    aabb.contains_point(t.apply_point(*p)),
                    "vertex outside world bounds"
                );
            }
        }
    }

    #[test]
    fn frustum_culling_is_conservative() {
        use crate::core::spatial::{look_at_rh, perspective_rh};
        let (res, ids) = cube_world();
        let cube = ids[0];
        let view = look_at_rh(Vec3::new(0.0, 0.0, 6.0), Vec3::ZERO, Vec3::UNIT_Y).unwrap();
        let proj = perspective_rh(1.2, 1.5, 0.1, 100.0).unwrap();
        let frustum = Frustum::from_view_projection(&(proj * view));
        let mut scene = SpatialScene::new();
        scene
            .add_instance(&res, cube, Affine3D::IDENTITY, true)
            .unwrap();
        scene
            .add_instance(
                &res,
                cube,
                Affine3D::from_translation(Vec3::new(0.0, 0.0, 40.0)),
                true,
            )
            .unwrap();
        let packet = scene.prepare(&res, Some(&frustum));
        assert!(packet.entries[0].eligible, "center cube visible");
        assert!(!packet.entries[1].eligible, "behind-camera cube culled");
        assert_eq!(packet.stats.culled, 1);
        // Without a frustum both are eligible (no culling).
        assert_eq!(scene.prepare(&res, None).eligible_count(), 2);
    }

    #[test]
    fn unrepresentable_transform_bounds_stay_eligible() {
        let (res, ids) = cube_world();
        let cube = ids[0];
        let mut scene = SpatialScene::new();
        let huge = Affine3D::from_scale(Vec3::new(3e38, 3e38, 3e38));
        scene.add_instance(&res, cube, huge, true).unwrap();
        let packet = scene.prepare(&res, None);
        assert!(packet.entries[0].eligible);
        assert!(
            packet.entries[0].world_sphere.radius.is_infinite()
                || packet.entries[0].world_aabb.is_none()
                || packet.entries[0].world_aabb.unwrap().max.x.is_infinite()
        );
    }

    #[test]
    fn scene_scales_to_budget_with_shared_mesh() {
        let (res, ids) = cube_world();
        let cube = ids[0];
        let mut scene = SpatialScene::new();
        for i in 0..10_000u32 {
            scene
                .add_instance(
                    &res,
                    cube,
                    Affine3D::from_translation(Vec3::new(i as f32, 0.0, 0.0)),
                    true,
                )
                .unwrap();
        }
        let packet = scene.prepare(&res, None);
        assert_eq!(packet.entries.len(), 10_000);
        assert_eq!(packet.eligible_count(), 10_000);
        assert_eq!(res.live_count(), 1, "one shared mesh for all instances");
    }

    #[test]
    fn generation_overflow_retires_the_slot_permanently() {
        let mut res = SpatialResources::new();
        let id = res.insert(fixtures::cube()).unwrap();
        // Simulate a slot that has cycled to the last
        // generation value (in-module test access).
        if let Slot::Live(entry) = &mut res.slots[id.slot as usize] {
            entry.generation = u32::MAX;
        }
        let last = MeshId {
            slot: id.slot,
            generation: u32::MAX,
        };
        assert!(res.remove(last));
        assert!(matches!(res.slots[id.slot as usize], Slot::Retired));
        assert!(res.free_slots.is_empty(), "overflowed slot never reused");
        let next = res.insert(fixtures::cube()).unwrap();
        assert_ne!(next.slot, id.slot, "new resource takes a fresh slot");
        assert!(res.get(last).is_none());
    }

    #[test]
    fn generation_exhaustion_fails_closed_everywhere() {
        let (mut res, ids) = cube_world();
        let cube = ids[0];
        // Store generation at MAX: no insert/remove/replace
        // may proceed (saturation would alias generations).
        res.generation = u64::MAX;
        assert_eq!(
            res.insert(fixtures::cube()),
            Err(SceneError::GenerationExhausted)
        );
        assert!(!res.remove(cube));
        assert_eq!(
            res.replace(cube, fixtures::cube()),
            Err(SceneError::GenerationExhausted)
        );
        assert!(res.get(cube).is_some(), "state untouched by refusals");
        assert_eq!(res.live_count(), 1);

        // Content revision exhaustion refuses replace only.
        res.generation = 7;
        if let Slot::Live(entry) = &mut res.slots[cube.slot as usize] {
            entry.revision = u64::MAX;
        }
        assert_eq!(
            res.replace(cube, fixtures::cube()),
            Err(SceneError::GenerationExhausted)
        );
        if let Slot::Live(entry) = &mut res.slots[cube.slot as usize] {
            entry.revision = 0;
        }

        // Scene counters: structure exhaustion refuses
        // add/remove; transform/visibility refuse their own.
        let mut scene = SpatialScene::new();
        let inst = scene
            .add_instance(&res, cube, Affine3D::IDENTITY, true)
            .unwrap();
        scene.generations.structure = u64::MAX;
        assert_eq!(
            scene.add_instance(&res, cube, Affine3D::IDENTITY, true),
            Err(SceneError::GenerationExhausted)
        );
        assert!(!scene.remove_instance(inst));
        scene.generations.structure = 0;
        scene.generations.transforms = u64::MAX;
        assert!(!scene.set_transform(inst, Affine3D::IDENTITY));
        scene.generations.transforms = 0;
        scene.generations.visibility = u64::MAX;
        assert!(!scene.set_visible(inst, false));
        assert_eq!(
            scene.instance_count(),
            1,
            "nothing mutated under exhaustion"
        );
    }

    #[test]
    fn content_revision_bumps_on_replace_and_reaches_packets() {
        let (mut res, ids) = cube_world();
        let cube = ids[0];
        assert_eq!(res.revision_of(cube), Some(0));
        res.replace(cube, fixtures::quad()).unwrap();
        assert_eq!(res.revision_of(cube), Some(1));
        res.replace(cube, fixtures::cube()).unwrap();
        assert_eq!(res.revision_of(cube), Some(2));
        assert_eq!(
            res.revision_of(MeshId {
                slot: 99,
                generation: 0
            }),
            None
        );

        let mut scene = SpatialScene::new();
        scene
            .add_instance(&res, cube, Affine3D::IDENTITY, true)
            .unwrap();
        let packet = scene.prepare(&res, None);
        assert_eq!(packet.entries[0].mesh_revision, Some(2));
    }

    #[test]
    fn store_identities_are_process_unique() {
        let a = SpatialResources::new();
        let b = SpatialResources::new();
        assert_ne!(a.store_id(), 0);
        assert_ne!(a.store_id(), b.store_id());
        // Identical (slot, generation) handles from both
        // stores are distinguished by store identity.
        let mut a = a;
        let mut b = b;
        let ida = a.insert(fixtures::cube()).unwrap();
        let idb = b.insert(fixtures::cube()).unwrap();
        assert_eq!(ida, idb, "same slot/generation by construction");
        assert_ne!(a.store_id(), b.store_id());
        // Prepared packets carry their store identity.
        let mut scene_a = SpatialScene::new();
        scene_a
            .add_instance(&a, ida, Affine3D::IDENTITY, true)
            .unwrap();
        assert_eq!(scene_a.prepare(&a, None).store_id, a.store_id());
    }

    #[test]
    fn pick_finds_nearest_with_reconstruction() {
        let mut res = SpatialResources::new();
        let cube = res.insert(fixtures::cube()).unwrap();
        let mut scene = SpatialScene::new();
        let near = scene
            .add_instance(
                &res,
                cube,
                Affine3D::from_translation(Vec3::new(0.0, 0.0, 0.0)),
                true,
            )
            .unwrap();
        let far = scene
            .add_instance(
                &res,
                cube,
                Affine3D::from_translation(Vec3::new(0.0, 0.0, -6.0)),
                true,
            )
            .unwrap();
        let ray = Ray3D::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        let report = scene.pick(&res, &ray, &PickBudgets::default());
        assert_eq!(report.status, PickStatus::Hit);
        let hit = report.hit.unwrap();
        assert_eq!(hit.instance, near);
        assert_ne!(hit.instance, far);
        assert!(approx(hit.t, 4.0, 1e-3), "front face at z=1, t={}", hit.t);
        assert!(approx(hit.world_position.z, 1.0, 1e-3));
        // Local->world reconstruction of the hit position.
        let expect_world = scene
            .get(near)
            .unwrap()
            .transform
            .apply_point(hit.local_position);
        assert!(hit.world_position.distance_to(expect_world) < 1e-3);
        // Barycentric contract.
        let sum: f32 = hit.barycentric.iter().sum();
        assert!((sum - 1.0).abs() < 1e-3, "barycentric sum {sum}");
        assert!(
            hit.geometric_normal.z > 0.9,
            "front face normal {:?}",
            hit.geometric_normal
        );
        assert!(hit.interpolated_normal.is_some());
        assert_eq!(hit.mesh_revision, 0);
        assert_eq!(report.candidates, 2);
    }

    #[test]
    fn pick_miss_behind_invisible_and_unresolved() {
        let (mut res, ids) = cube_world();
        let cube = ids[0];
        let mut scene = SpatialScene::new();
        scene
            .add_instance(&res, cube, Affine3D::IDENTITY, true)
            .unwrap();
        // Ray pointing away: confirmed miss.
        let away = Ray3D::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, 1.0));
        assert_eq!(
            scene.pick(&res, &away, &PickBudgets::default()).status,
            PickStatus::Miss
        );
        // Ray missing the cube sideways.
        let side = Ray3D::new(Vec3::new(9.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        let r = scene.pick(&res, &side, &PickBudgets::default());
        assert_eq!(r.status, PickStatus::Miss);
        assert_eq!(r.tested_triangles, 0, "broad phase rejected");
        // Deleted mesh: unresolved, never a hit.
        assert!(res.remove(cube));
        let ray = Ray3D::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        let r = scene.pick(&res, &ray, &PickBudgets::default());
        assert_eq!(r.status, PickStatus::Miss);
        assert_eq!(r.unresolved_instances, 1);
    }

    #[test]
    fn pick_singular_transform_is_unsupported_not_silent() {
        let (res, ids) = cube_world();
        let cube = ids[0];
        let mut scene = SpatialScene::new();
        scene
            .add_instance(
                &res,
                cube,
                Affine3D::from_scale(Vec3::new(0.0, 1.0, 1.0)),
                true,
            )
            .unwrap();
        let ray = Ray3D::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        let r = scene.pick(&res, &ray, &PickBudgets::default());
        assert_eq!(r.status, PickStatus::Unsupported);
        assert_eq!(r.singular_instances, 1);
        assert!(r.hit.is_none());
    }

    #[test]
    fn pick_budget_exhaustion_never_claims_nearest() {
        let (res, ids) = cube_world();
        let cube = ids[0];
        let mut scene = SpatialScene::new();
        scene
            .add_instance(&res, cube, Affine3D::IDENTITY, true)
            .unwrap();
        let ray = Ray3D::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        let tight = PickBudgets {
            max_candidates: 100,
            max_triangles: 1,
            ..Default::default()
        };
        let r = scene.pick(&res, &ray, &tight);
        assert_eq!(r.status, PickStatus::BudgetExhausted);
        assert!(r.hit.is_none(), "partial hit must not be claimed");
        assert_eq!(r.tested_triangles, 1);
        let tight_c = PickBudgets {
            max_candidates: 0,
            max_triangles: 100,
            ..Default::default()
        };
        assert_eq!(
            scene.pick(&res, &ray, &tight_c).status,
            PickStatus::BudgetExhausted
        );
    }

    #[test]
    fn pick_tie_break_is_deterministic() {
        let (res, ids) = cube_world();
        let cube = ids[0];
        let mut scene = SpatialScene::new();
        let first = scene
            .add_instance(&res, cube, Affine3D::IDENTITY, true)
            .unwrap();
        let _second = scene
            .add_instance(&res, cube, Affine3D::IDENTITY, true)
            .unwrap();
        let ray = Ray3D::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        let r1 = scene.pick(&res, &ray, &PickBudgets::default());
        let r2 = scene.pick(&res, &ray, &PickBudgets::default());
        assert_eq!(r1.hit.unwrap().instance, first);
        assert_eq!(r1.hit, r2.hit, "same input, same hit");
    }

    #[test]
    fn pick_survives_anisotropic_shear_and_reflection() {
        let (res, ids) = cube_world();
        let cube = ids[0];
        let transforms = [
            Affine3D::from_scale(Vec3::new(4.0, 0.25, -2.0)),
            Affine3D {
                linear: crate::core::spatial::Mat3::from_rows([
                    Vec3::new(0.0, -2.0, 0.5),
                    Vec3::new(2.0, 0.0, 0.0),
                    Vec3::new(0.0, 0.0, 3.0),
                ]),
                translation: Vec3::new(10.0, 0.0, -4.0),
            },
        ];
        for t in &transforms {
            let mut scene = SpatialScene::new();
            scene.add_instance(&res, cube, *t, true).unwrap();
            // Aim at the transformed center from outside.
            let center = t.apply_point(Vec3::ZERO);
            let from = center + Vec3::new(0.0, 0.0, 30.0);
            let ray = Ray3D::new(from, (center - from).normalized().unwrap());
            let r = scene.pick(&res, &ray, &PickBudgets::default());
            assert_eq!(r.status, PickStatus::Hit, "transform {t:?}");
            let hit = r.hit.unwrap();
            let expect = t.apply_point(hit.local_position);
            assert!(
                hit.world_position.distance_to(expect) <= 1e-3 * (1.0 + expect.length()),
                "parameter-preserving reconstruction err={} world={:?} expect={:?} t={}",
                hit.world_position.distance_to(expect),
                hit.world_position,
                expect,
                hit.t
            );
        }
    }

    #[test]
    fn pick_inside_origin_hits_exit_face() {
        let (res, ids) = cube_world();
        let cube = ids[0];
        let mut scene = SpatialScene::new();
        scene
            .add_instance(&res, cube, Affine3D::IDENTITY, true)
            .unwrap();
        let ray = Ray3D::new(Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0));
        let r = scene.pick(&res, &ray, &PickBudgets::default());
        assert_eq!(r.status, PickStatus::Hit);
        let hit = r.hit.unwrap();
        assert!(approx(hit.t, 1.0, 1e-3), "exit face t={}", hit.t);
        assert!(hit.geometric_normal.z < -0.9);
    }

    #[test]
    fn pick_oblique_far_geometry_within_range() {
        // KRA.2 §7 regression (KRA.1 reproduction): geometry
        // at NDC depth 0.999 on an oblique corner pixel is
        // INSIDE the far plane and must hit with the correct
        // ray range (far-near)/cos, while the legacy
        // far-near cap misses it. Beyond-far geometry must
        // still miss with the correct range.
        use crate::core::camera::{Camera, CameraProjection, Viewport};
        use crate::core::vector::{Point, Rect};
        let near = 0.1f32;
        let far = 10.0f32;
        let mut camera = Camera::look_at(
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::ZERO,
            CameraProjection::Perspective { fov_y_radians: 1.0 },
            near,
            far,
        )
        .unwrap();
        let vp = Viewport::new(Rect::new(0.0, 0.0, 200.0, 200.0), 200, 200, 1.0).unwrap();
        camera.set_aspect(vp.aspect().unwrap());
        let derived = camera.derived().unwrap();
        let pixel = Point::new(12.0, 12.0);
        let (ray, range) = derived.picking_ray_range(&vp, pixel).unwrap();
        let (nx, ny) = vp.ndc_from_logical(pixel).unwrap();
        let target = derived.unproject_point(Vec3::new(nx, ny, 0.999)).unwrap();

        let mut res = SpatialResources::new();
        let cube = res.insert(fixtures::cube()).unwrap();
        let scaled = |center: Vec3| {
            Affine3D::from_linear_translation(
                crate::core::spatial::Mat3::from_diagonal(Vec3::new(0.4, 0.4, 0.4)),
                center,
            )
        };
        let mut scene = SpatialScene::new();
        scene
            .add_instance(&res, cube, scaled(target), true)
            .unwrap();

        let legacy = PickBudgets {
            max_t: Some(far - near),
            ..Default::default()
        };
        assert_eq!(
            scene.pick(&res, &ray, &legacy).status,
            PickStatus::Miss,
            "legacy far-near cap misses oblique far geometry (documented defect)"
        );
        let correct = PickBudgets {
            max_t: Some(range),
            ..Default::default()
        };
        let r = scene.pick(&res, &ray, &correct);
        assert_eq!(r.status, PickStatus::Hit, "correct range must hit");
        assert!(r.hit.unwrap().t <= range);

        // Beyond the far plane along the same ray: rejected
        // even with the correct range.
        let beyond = target + ray.direction * 3.0;
        let mut scene2 = SpatialScene::new();
        scene2
            .add_instance(&res, cube, scaled(beyond), true)
            .unwrap();
        assert_eq!(
            scene2.pick(&res, &ray, &correct).status,
            PickStatus::Miss,
            "beyond-far geometry must not hit"
        );
    }

    #[test]
    fn pick_max_t_range_excludes_far_geometry() {
        let (res, ids) = cube_world();
        let cube = ids[0];
        let mut scene = SpatialScene::new();
        scene
            .add_instance(
                &res,
                cube,
                Affine3D::from_translation(Vec3::new(0.0, 0.0, -50.0)),
                true,
            )
            .unwrap();
        let ray = Ray3D::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        // Geometry front face at t=54: unbounded finds it,
        // a camera-like range (far-near = 10) must not
        // report it as a visible hit.
        assert_eq!(
            scene.pick(&res, &ray, &PickBudgets::default()).status,
            PickStatus::Hit
        );
        let ranged = PickBudgets {
            max_t: Some(10.0),
            ..Default::default()
        };
        let r = scene.pick(&res, &ray, &ranged);
        assert_eq!(r.status, PickStatus::Miss);
        assert!(r.hit.is_none());
    }

    #[test]
    fn pick_perf_samples() {
        use std::time::Instant;
        let (res, ids) = cube_world();
        let cube = ids[0];
        let mut scene = SpatialScene::new();
        for i in 0..100 {
            scene
                .add_instance(
                    &res,
                    cube,
                    Affine3D::from_translation(Vec3::new(i as f32 * 3.0, 0.0, -i as f32)),
                    true,
                )
                .unwrap();
        }
        let budgets = PickBudgets::default();
        let run = |label: &str, ray: &Ray3D| {
            let mut times = Vec::new();
            for k in 0..5 {
                let shifted = Ray3D::new(
                    ray.origin + Vec3::new(k as f32 * 0.001, 0.0, 0.0),
                    ray.direction,
                );
                let t = Instant::now();
                let r = scene.pick(&res, &shifted, &budgets);
                let _ = std::hint::black_box(r.status);
                times.push(t.elapsed().as_secs_f64() * 1e3);
            }
            times.sort_by(|a, b| a.partial_cmp(b).unwrap());
            eprintln!(
                "PERF pick_{label}: median={:.3}ms samples={times:?}",
                times[2]
            );
        };
        run(
            "hit_100_instances",
            &Ray3D::new(Vec3::new(0.0, 0.0, 20.0), Vec3::new(0.0, 0.0, -1.0)),
        );
        run(
            "miss_100_instances",
            &Ray3D::new(Vec3::new(0.0, 50.0, 20.0), Vec3::new(0.0, 0.0, -1.0)),
        );
    }

    fn approx(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn type_sizes_are_compact() {
        assert_eq!(size_of::<MeshId>(), 8);
        assert_eq!(size_of::<InstanceId>(), 8);
        // The maps of the material take twelve bytes.
        assert_eq!(size_of::<SpatialInstance>(), 96);
        // Packet budget: <= 168 B per prepared instance, 12 of
        // them for the maps of the material.
        assert!(size_of::<PreparedInstance>() <= 168);
        assert_eq!(size_of::<SceneGenerations>(), 32);
    }
}
