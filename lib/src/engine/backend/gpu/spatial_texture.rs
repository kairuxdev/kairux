//! Textures of the 3D views: mipmapped images cached by store,
//! `TextureId` and color space, and the descriptor sets that
//! bind the maps of a material.
//!
//! The sets live for one frame. Every frame slot has been waited
//! when views are prepared, so the pool is reset there and no
//! set outlives the images it points to. The images themselves
//! retire at the margin of the spatial meshes.

use std::collections::HashMap;
use std::ptr;

use crate::core::{SpatialResources, SpatialTexture, TextureId, TextureWrap};

use super::GpuBackend;
use super::spatial::SPATIAL_RETIRE_MARGIN;
use super::vulkan::ffi::*;
use super::vulkan::instance::VulkanContext;
use super::vulkan::loader::{
    GpuError, GpuResult, PFN_vkDestroyDescriptorPool, PFN_vkDestroyDescriptorSetLayout,
    PFN_vkDestroySampler, check,
};
use super::vulkan::memory::GpuImage;

/// Maps of a material: color, metal and roughness, normal.
const MAPS: usize = 3;
/// Staging memory that is kept for the next upload. Large
/// pictures give theirs back.
const KEPT_STAGING_BYTES: usize = 8 * 1024 * 1024;

/// The same picture may be a color map and a data map, which the
/// GPU reads in different ways: only colors are sRGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct TextureKey {
    store: u64,
    texture: TextureId,
    srgb: bool,
}

struct SpatialTextureGpu {
    image: GpuImage,
    wrap: TextureWrap,
    /// The texture in its store.
    source: std::sync::Weak<()>,
    last_used: u64,
}

/// An image with its sampler, as the descriptors take it.
type BoundMap = (VkImageView, VkSampler);

/// The maps of a draw: the set of this frame, and a bit for each
/// map that the shader has to read.
#[derive(Clone, Copy, Default)]
pub(super) struct SpatialMaps {
    set: usize,
    pub(super) used: u32,
}

/// What binds and samples the maps. Destroys it all on drop.
pub(super) struct SpatialTextures {
    pub(super) set_layout: VkDescriptorSetLayout,
    pool: VkDescriptorPool,
    /// Sets the pool can give.
    pool_sets: usize,
    /// One for each `TextureWrap`.
    samplers: [VkSampler; 3],
    /// Bound where a material has no map; the shader does not
    /// read it.
    blank: Option<GpuImage>,
    textures: HashMap<TextureKey, SpatialTextureGpu>,
    retired: Vec<(u64, GpuImage)>,
    /// Different maps of this frame, and the set of each.
    wanted: Vec<[BoundMap; MAPS]>,
    found: HashMap<[BoundMap; MAPS], usize>,
    sets: Vec<VkDescriptorSet>,
    device: VkDevice,
    destroy_set_layout: Option<PFN_vkDestroyDescriptorSetLayout>,
    destroy_pool: Option<PFN_vkDestroyDescriptorPool>,
    destroy_sampler: Option<PFN_vkDestroySampler>,
}

impl SpatialTextures {
    fn create(ctx: &VulkanContext) -> GpuResult<Self> {
        let lib = &ctx.lib;
        // Dropping it on an error destroys what exists.
        let mut built = Self {
            set_layout: VK_NULL_HANDLE,
            pool: VK_NULL_HANDLE,
            pool_sets: 0,
            samplers: [VK_NULL_HANDLE; 3],
            blank: None,
            textures: HashMap::new(),
            retired: Vec::new(),
            wanted: Vec::new(),
            found: HashMap::new(),
            sets: Vec::new(),
            device: ctx.device,
            destroy_set_layout: lib.destroy_descriptor_set_layout,
            destroy_pool: lib.destroy_descriptor_pool,
            destroy_sampler: lib.destroy_sampler,
        };
        let bindings = [0, 1, 2].map(|binding| VkDescriptorSetLayoutBinding {
            binding,
            descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
            descriptor_count: 1,
            stage_flags: VK_SHADER_STAGE_FRAGMENT_BIT,
            p_immutable_samplers: ptr::null(),
        });
        let layout_info = VkDescriptorSetLayoutCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            binding_count: bindings.len() as u32,
            p_bindings: bindings.as_ptr(),
        };
        // SAFETY: stack create-infos; checked results.
        unsafe {
            check(
                lib.dev(
                    &lib.create_descriptor_set_layout,
                    "vkCreateDescriptorSetLayout",
                )?(ctx.device, &layout_info, ptr::null(), &mut built.set_layout),
                "vkCreateDescriptorSetLayout(spatial maps)",
            )?;
            for wrap in [TextureWrap::Repeat, TextureWrap::Mirror, TextureWrap::Clamp] {
                let mode = match wrap {
                    TextureWrap::Repeat => VK_SAMPLER_ADDRESS_MODE_REPEAT,
                    TextureWrap::Mirror => VK_SAMPLER_ADDRESS_MODE_MIRRORED_REPEAT,
                    TextureWrap::Clamp => VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
                };
                let info = VkSamplerCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    mag_filter: VK_FILTER_LINEAR,
                    min_filter: VK_FILTER_LINEAR,
                    mipmap_mode: VK_SAMPLER_MIPMAP_MODE_LINEAR,
                    address_mode_u: mode,
                    address_mode_v: mode,
                    address_mode_w: mode,
                    mip_lod_bias: 0.0,
                    anisotropy_enable: VK_FALSE,
                    max_anisotropy: 1.0,
                    compare_enable: VK_FALSE,
                    compare_op: VK_COMPARE_OP_ALWAYS,
                    min_lod: 0.0,
                    max_lod: VK_LOD_CLAMP_NONE,
                    border_color: 0,
                    unnormalized_coordinates: VK_FALSE,
                };
                check(
                    lib.dev(&lib.create_sampler, "vkCreateSampler")?(
                        ctx.device,
                        &info,
                        ptr::null(),
                        &mut built.samplers[wrap as usize],
                    ),
                    "vkCreateSampler(spatial)",
                )?;
            }
        }
        Ok(built)
    }

    /// Descriptor set of these maps, once `write_sets` ran.
    pub(super) fn set(&self, maps: SpatialMaps) -> VkDescriptorSet {
        self.sets[maps.set]
    }

    pub(super) fn count(&self) -> usize {
        self.textures.len()
    }

    pub(super) fn bytes(&self) -> usize {
        self.textures.values().map(|t| t.image.bytes).sum()
    }

    /// Forgets the maps of the previous frame.
    pub(super) fn start_frame(&mut self) {
        self.wanted.clear();
        self.found.clear();
    }

    /// Writes one set for each different group of maps that the
    /// draws of this frame asked for.
    pub(super) fn write_sets(&mut self, ctx: &VulkanContext) -> GpuResult<()> {
        self.sets.clear();
        if self.wanted.is_empty() {
            return Ok(());
        }
        let lib = &ctx.lib;
        // SAFETY: the pool and its sets belong to this struct,
        // and no frame in flight uses them (module comment). The
        // views and samplers outlive the frame.
        unsafe {
            if self.pool_sets < self.wanted.len() {
                if !self.pool.is_null() {
                    lib.dev(&lib.destroy_descriptor_pool, "vkDestroyDescriptorPool")?(
                        ctx.device,
                        self.pool,
                        ptr::null(),
                    );
                    self.pool = VK_NULL_HANDLE;
                    self.pool_sets = 0;
                }
                let sets = self.wanted.len().next_power_of_two();
                let size = VkDescriptorPoolSize {
                    ty: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                    descriptor_count: (sets * MAPS) as u32,
                };
                let pool_info = VkDescriptorPoolCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    max_sets: sets as u32,
                    pool_size_count: 1,
                    p_pool_sizes: &size,
                };
                check(
                    lib.dev(&lib.create_descriptor_pool, "vkCreateDescriptorPool")?(
                        ctx.device,
                        &pool_info,
                        ptr::null(),
                        &mut self.pool,
                    ),
                    "vkCreateDescriptorPool(spatial maps)",
                )?;
                self.pool_sets = sets;
            } else {
                check(
                    lib.dev(&lib.reset_descriptor_pool, "vkResetDescriptorPool")?(
                        ctx.device, self.pool, 0,
                    ),
                    "vkResetDescriptorPool(spatial maps)",
                )?;
            }
            let layouts = vec![self.set_layout; self.wanted.len()];
            let set_info = VkDescriptorSetAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
                p_next: ptr::null(),
                descriptor_pool: self.pool,
                descriptor_set_count: layouts.len() as u32,
                p_set_layouts: layouts.as_ptr(),
            };
            let mut sets = vec![VK_NULL_HANDLE; layouts.len()];
            check(
                lib.dev(&lib.allocate_descriptor_sets, "vkAllocateDescriptorSets")?(
                    ctx.device,
                    &set_info,
                    sets.as_mut_ptr(),
                ),
                "vkAllocateDescriptorSets(spatial maps)",
            )?;
            let update = lib.dev(&lib.update_descriptor_sets, "vkUpdateDescriptorSets")?;
            for (set, maps) in sets.iter().zip(&self.wanted) {
                let images = maps.map(|(image_view, sampler)| VkDescriptorImageInfo {
                    sampler,
                    image_view,
                    image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                });
                // Consecutive bindings of one type take one write.
                let write = VkWriteDescriptorSet {
                    s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                    p_next: ptr::null(),
                    dst_set: *set,
                    dst_binding: 0,
                    dst_array_element: 0,
                    descriptor_count: images.len() as u32,
                    descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                    p_image_info: images.as_ptr(),
                    p_buffer_info: ptr::null(),
                    p_texel_buffer_view: ptr::null(),
                };
                update(ctx.device, 1, &write, 0, ptr::null());
            }
            self.sets = sets;
        }
        Ok(())
    }

    /// Retires the textures that left their store and, from the
    /// least recently used on, those in the way of `incoming`
    /// bytes. The ones of this frame stay.
    fn trim(&mut self, incoming: usize, budget: usize, frame: u64) {
        let mut out: Vec<TextureKey> = Vec::new();
        let mut live = incoming;
        let mut idle: Vec<(u64, TextureKey, usize)> = Vec::new();
        for (key, texture) in &self.textures {
            if texture.source.strong_count() == 0 {
                out.push(*key);
                continue;
            }
            live += texture.image.bytes;
            if texture.last_used < frame {
                idle.push((texture.last_used, *key, texture.image.bytes));
            }
        }
        if live > budget {
            idle.sort_unstable_by_key(|(last_used, ..)| *last_used);
            for (_, key, bytes) in idle {
                if live <= budget {
                    break;
                }
                live -= bytes;
                out.push(key);
            }
        }
        for key in out {
            if let Some(texture) = self.textures.remove(&key) {
                self.retired
                    .push((frame + SPATIAL_RETIRE_MARGIN, texture.image));
            }
        }
    }

    /// Per-frame upkeep.
    pub(super) fn age(&mut self, budget: usize, frame: u64) {
        self.trim(0, budget, frame);
        self.retired.retain(|(ready, _)| *ready > frame);
    }

    /// Only with the device idle.
    pub(super) fn drop_retired(&mut self) {
        self.retired.clear();
    }
}

impl Drop for SpatialTextures {
    fn drop(&mut self) {
        // SAFETY: same contract as the spatial pipelines: the
        // device is idle here; null handles were never created.
        unsafe {
            if let Some(destroy) = self.destroy_pool
                && !self.pool.is_null()
            {
                destroy(self.device, self.pool, ptr::null());
            }
            if let Some(destroy) = self.destroy_set_layout
                && !self.set_layout.is_null()
            {
                destroy(self.device, self.set_layout, ptr::null());
            }
            if let Some(destroy) = self.destroy_sampler {
                for sampler in self.samplers {
                    if !sampler.is_null() {
                        destroy(self.device, sampler, ptr::null());
                    }
                }
            }
        }
    }
}

/// Sizes of a picture down to one pixel, each half the one before.
fn mip_levels(width: u32, height: u32) -> u32 {
    width.max(height).max(1).ilog2() + 1
}

impl GpuBackend {
    /// Builds what binds the maps on first spatial use.
    pub(super) fn spatial_ensure_textures(&mut self) -> GpuResult<VkDescriptorSetLayout> {
        if self.spatial.textures.is_none() {
            let mut built = SpatialTextures::create(&self.ctx)?;
            let white = crate::core::RgbImage::new(&[255; 3], 1, 1).expect("one pixel");
            built.blank = Some(self.spatial_upload_texture(&SpatialTexture::new(white), false)?);
            self.spatial.textures = Some(built);
        }
        Ok(self
            .spatial
            .textures
            .as_ref()
            .expect("just ensured")
            .set_layout)
    }

    /// Uploads the maps that the cache lacks and reserves a set
    /// for them. Handles that do not resolve count as no map.
    pub(super) fn spatial_maps(
        &mut self,
        resources: &SpatialResources,
        maps: [Option<TextureId>; MAPS],
    ) -> GpuResult<SpatialMaps> {
        self.spatial_ensure_textures()?;
        let mut used = 0;
        let mut bound = [None; MAPS];
        for (i, texture) in maps.into_iter().enumerate() {
            // The first one holds colors.
            if let Some(texture) = texture
                && let Some(map) = self.spatial_ensure_texture(resources, texture, i == 0)?
            {
                bound[i] = Some(map);
                used |= 1 << i;
            }
        }
        let textures = self.spatial.textures.as_mut().expect("ensured above");
        let blank = textures.blank.as_ref().expect("built with the rest").view;
        let bound = bound.map(|map| map.unwrap_or((blank, textures.samplers[0])));
        let wanted = &mut textures.wanted;
        let set = *textures.found.entry(bound).or_insert_with(|| {
            wanted.push(bound);
            wanted.len() - 1
        });
        Ok(SpatialMaps { set, used })
    }

    fn spatial_ensure_texture(
        &mut self,
        resources: &SpatialResources,
        id: TextureId,
        srgb: bool,
    ) -> GpuResult<Option<BoundMap>> {
        let Some(entry) = resources.texture_entry(id) else {
            return Ok(None);
        };
        let key = TextureKey {
            store: resources.store_id(),
            texture: id,
            srgb,
        };
        let frame = self.frame_no;
        let budget = self.budget.spatial_texture_bytes;
        let textures = self.spatial.textures.as_mut().expect("ensured by caller");
        if !textures.textures.contains_key(&key) {
            // The smaller sizes add a third.
            let image = &entry.texture.image;
            let incoming = image.width * image.height * 4 / 3 * 4;
            textures.trim(incoming, budget, frame);
            if textures.bytes() + incoming > budget {
                return Err(GpuError::Unsupported(
                    "textures of the 3D views do not fit in their budget".to_string(),
                ));
            }
            let image = self.spatial_upload_texture(&entry.texture, srgb)?;
            self.spatial.uploads += 1;
            let textures = self.spatial.textures.as_mut().expect("ensured by caller");
            textures.textures.insert(
                key,
                SpatialTextureGpu {
                    image,
                    wrap: entry.texture.wrap,
                    source: std::sync::Arc::downgrade(&entry.alive),
                    last_used: frame,
                },
            );
        }
        let textures = self.spatial.textures.as_mut().expect("ensured by caller");
        let texture = textures.textures.get_mut(&key).expect("just ensured");
        texture.last_used = frame;
        Ok(Some((
            texture.image.view,
            textures.samplers[texture.wrap as usize],
        )))
    }

    /// Copies a picture to the GPU, which then halves it down to
    /// one pixel. Colors are averaged as light, since the format
    /// says that they are sRGB. Waits for the result, like the
    /// upload of the meshes.
    fn spatial_upload_texture(
        &mut self,
        texture: &SpatialTexture,
        srgb: bool,
    ) -> GpuResult<GpuImage> {
        let picture = &texture.image;
        let (width, height) = (picture.width as u32, picture.height as u32);
        let levels = mip_levels(width, height);
        // Vulkan guarantees linear blits for both formats.
        let format = if srgb {
            VK_FORMAT_R8G8B8A8_SRGB
        } else {
            VK_FORMAT_R8G8B8A8_UNORM
        };
        let image = GpuImage::create_mipmapped_texture(&self.ctx, width, height, format, levels)?;
        self.staging_scratch.clear();
        self.staging_scratch
            .reserve(picture.width * picture.height * 4);
        for px in picture.pixels.as_chunks::<3>().0 {
            self.staging_scratch
                .extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
        let staging = self.refill_staging()?;
        // SAFETY: the staging buffer holds the whole picture; the
        // image was created with these sizes and levels, and the
        // barriers order every use of a level.
        unsafe {
            self.commands.wait_previous(&self.ctx)?;
            self.commands.begin(&self.ctx)?;
            let cmd = self.commands.buffer;
            let lib = &self.ctx.lib;
            let barrier = lib.dev(&lib.cmd_pipeline_barrier, "vkCmdPipelineBarrier")?;
            let blit = lib.dev(&lib.cmd_blit_image, "vkCmdBlitImage")?;
            // Moves levels between layouts, each with its access
            // and stage.
            let turn = |level: u32, count: u32, from: (u32, u32, u32), to: (u32, u32, u32)| {
                let info = VkImageMemoryBarrier {
                    s_type: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
                    p_next: ptr::null(),
                    src_access_mask: from.1,
                    dst_access_mask: to.1,
                    old_layout: from.0,
                    new_layout: to.0,
                    src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                    dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
                    image: image.image,
                    subresource_range: VkImageSubresourceRange {
                        aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                        base_mip_level: level,
                        level_count: count,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                };
                barrier(
                    cmd,
                    from.2,
                    to.2,
                    0,
                    0,
                    ptr::null(),
                    0,
                    ptr::null(),
                    1,
                    &info,
                );
            };
            let new = (
                VK_IMAGE_LAYOUT_UNDEFINED,
                0,
                VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT,
            );
            let written = (
                VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                VK_ACCESS_TRANSFER_WRITE_BIT,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
            );
            let copied = (
                VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                VK_ACCESS_TRANSFER_READ_BIT,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
            );
            let sampled = (
                VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                VK_ACCESS_SHADER_READ_BIT,
                VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
            );
            let layer = |mip_level| VkImageSubresourceLayers {
                aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                mip_level,
                base_array_layer: 0,
                layer_count: 1,
            };
            turn(0, levels, new, written);
            let copy = VkBufferImageCopy {
                buffer_offset: 0,
                buffer_row_length: 0,
                buffer_image_height: 0,
                image_subresource: layer(0),
                image_offset: VkOffset3D { x: 0, y: 0, z: 0 },
                image_extent: VkExtent3D {
                    width,
                    height,
                    depth: 1,
                },
            };
            lib.dev(&lib.cmd_copy_buffer_to_image, "vkCmdCopyBufferToImage")?(
                cmd,
                staging,
                image.image,
                VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                1,
                &copy,
            );
            let corners = |level: u32| {
                [
                    VkOffset3D { x: 0, y: 0, z: 0 },
                    VkOffset3D {
                        x: (width >> level).max(1) as i32,
                        y: (height >> level).max(1) as i32,
                        z: 1,
                    },
                ]
            };
            for level in 1..levels {
                turn(level - 1, 1, written, copied);
                let halve = VkImageBlit {
                    src_subresource: layer(level - 1),
                    src_offsets: corners(level - 1),
                    dst_subresource: layer(level),
                    dst_offsets: corners(level),
                };
                blit(
                    cmd,
                    image.image,
                    VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                    image.image,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    1,
                    &halve,
                    VK_FILTER_LINEAR,
                );
            }
            if levels > 1 {
                turn(0, levels - 1, copied, sampled);
            }
            turn(levels - 1, 1, written, sampled);
            self.commands.submit(&self.ctx)?;
            self.commands.wait_previous(&self.ctx)?;
        }
        if self.staging_scratch.len() > KEPT_STAGING_BYTES {
            self.staging_scratch = Vec::new();
            self.staging_buffer = None;
        }
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::super::spatial::tests::backend_or_skip;
    use super::*;
    use crate::core::RgbImage;

    fn picture(side: usize) -> SpatialTexture {
        let pixels = std::sync::Arc::from(vec![128u8; side * side * 3]);
        SpatialTexture::new(RgbImage::new_shared(pixels, side, side).unwrap())
    }

    #[test]
    fn mips_reach_one_pixel() {
        for (size, levels) in [((1, 1), 1), ((2, 1), 2), ((5, 3), 3), ((4096, 1), 13)] {
            assert_eq!(mip_levels(size.0, size.1), levels, "{size:?}");
        }
    }

    #[test]
    fn textures_are_shared_evicted_and_freed() {
        let Some(mut backend) = backend_or_skip() else {
            return;
        };
        let mut store = SpatialResources::new();
        let ids = [0; 3].map(|_| store.insert_texture(picture(64)).unwrap());
        let count = |b: &GpuBackend| b.spatial.textures.as_ref().unwrap().count();
        let start = |b: &mut GpuBackend, frame| {
            b.frame_no = frame;
            b.spatial.textures.as_mut().unwrap().start_frame();
        };
        backend.spatial_ensure_textures().unwrap();

        // Equal maps share a set; color and data are two images.
        start(&mut backend, 10);
        let one = backend
            .spatial_maps(&store, [Some(ids[0]), None, None])
            .unwrap();
        let same = backend
            .spatial_maps(&store, [Some(ids[0]), None, None])
            .unwrap();
        assert_eq!((one.set, one.used), (same.set, same.used));
        let data = backend
            .spatial_maps(&store, [None, Some(ids[0]), None])
            .unwrap();
        assert_ne!(one.set, data.set);
        assert_eq!((one.used, data.used, count(&backend)), (1, 2, 2));
        let textures = backend.spatial.textures.as_mut().unwrap();
        textures.write_sets(&backend.ctx).unwrap();
        assert_ne!(textures.set(one), textures.set(data));

        // Room for two: older frames give way, this one does not.
        let each = textures.bytes() / 2;
        backend.budget.spatial_texture_bytes = each * 5 / 2;
        start(&mut backend, 11);
        for id in [ids[1], ids[2]] {
            backend
                .spatial_maps(&store, [Some(id), None, None])
                .unwrap();
        }
        assert_eq!(count(&backend), 2);
        let third = backend.spatial_maps(&store, [Some(ids[0]), None, None]);
        assert!(matches!(third, Err(GpuError::Unsupported(_))));

        // A removed texture counts as no map and leaves the GPU.
        store.remove_texture(ids[1]);
        let none = backend
            .spatial_maps(&store, [Some(ids[1]), None, None])
            .unwrap();
        assert_eq!(none.used, 0);
        let textures = backend.spatial.textures.as_mut().unwrap();
        textures.age(usize::MAX, 12);
        assert_eq!(textures.count(), 1);
        drop(store);
        textures.age(usize::MAX, 13);
        assert_eq!(textures.count(), 0);
        assert!(!textures.retired.is_empty());
        textures.age(usize::MAX, 13 + SPATIAL_RETIRE_MARGIN);
        assert!(textures.retired.is_empty());
    }
}
