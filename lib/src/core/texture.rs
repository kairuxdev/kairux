//! Pictures on the surface of 3D objects.

use std::sync::Arc;

use super::RgbImage;

/// Longest side of a texture, in pixels. Every Vulkan device
/// accepts it.
pub const MAX_TEXTURE_SIDE: usize = 4096;

/// A texture of a [`SpatialResources`](crate::SpatialResources),
/// never used again for another one. Small, since every instance
/// of a scene has room for three.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextureId(pub(crate) std::num::NonZeroU32);

/// What a texture shows beyond its edges, where texture
/// coordinates are below 0 or above 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextureWrap {
    /// The picture again, as tiles.
    #[default]
    Repeat,
    /// The picture again, mirrored in every other tile.
    Mirror,
    /// The color of the edge.
    Clamp,
}

/// A picture for the maps of a
/// [`SpatialMaterial`](crate::SpatialMaterial). Smaller versions
/// of it are made for objects seen from far away.
///
/// Texture coordinates start at the top left corner of the
/// picture, with `[1.0, 1.0]` at the bottom right one.
#[derive(Clone, Debug)]
pub struct SpatialTexture {
    pub(crate) image: RgbImage,
    pub(crate) wrap: TextureWrap,
}

impl SpatialTexture {
    pub fn new(image: RgbImage) -> Self {
        Self {
            image,
            wrap: TextureWrap::default(),
        }
    }

    pub fn wrap(mut self, wrap: TextureWrap) -> Self {
        self.wrap = wrap;
        self
    }

    pub(crate) fn bytes(&self) -> usize {
        self.image.pixels.len()
    }
}

/// A texture in its store.
pub(crate) struct TextureEntry {
    pub(crate) texture: SpatialTexture,
    /// Dies when the texture is removed or its store dropped:
    /// GPU caches watch it to free their copy.
    #[cfg_attr(not(feature = "vulkan"), allow(dead_code))]
    pub(crate) alive: Arc<()>,
}
