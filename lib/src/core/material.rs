//! Surface of a 3D object.

use super::{Color, TextureId};

/// How the surface of an instance answers to light: the metal
/// and roughness model that glTF files use. A smooth plastic,
/// matte or metal surface differs only in two numbers.
///
/// The maps need a mesh with texture coordinates. Without them,
/// or when the texture is no longer in the
/// [`SpatialResources`](crate::SpatialResources) of the view, the
/// surface is drawn as if it had no map.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialMaterial {
    pub color: Color,
    /// 0 for plastic, wood or skin; 1 for metals, which tint
    /// what they reflect. Values between are for transitions.
    pub metallic: f32,
    /// 0 is polished, 1 is matte.
    pub roughness: f32,
    /// Light that the surface gives off by itself.
    pub emissive: Color,
    /// Shows `color` as it is, with no light at all.
    pub unlit: bool,
    /// Picture that multiplies `color`.
    pub color_map: Option<TextureId>,
    /// Picture whose green multiplies `roughness` and whose blue
    /// multiplies `metallic`, as in glTF files.
    pub metal_rough_map: Option<TextureId>,
    /// Picture of the small bumps of the surface: red, green and
    /// blue are how much it faces the right, the top and the
    /// front of the picture. (128, 128, 255) is flat.
    pub normal_map: Option<TextureId>,
}

impl SpatialMaterial {
    /// Surface that is neither metallic nor polished.
    pub fn new(color: Color) -> Self {
        Self {
            color,
            metallic: 0.0,
            roughness: 0.6,
            emissive: Color(0, 0, 0),
            unlit: false,
            color_map: None,
            metal_rough_map: None,
            normal_map: None,
        }
    }

    /// Exact color whatever the light.
    pub fn unlit(color: Color) -> Self {
        Self {
            unlit: true,
            ..Self::new(color)
        }
    }

    pub fn metallic(mut self, metallic: f32) -> Self {
        self.metallic = metallic;
        self
    }

    pub fn roughness(mut self, roughness: f32) -> Self {
        self.roughness = roughness;
        self
    }

    pub fn emissive(mut self, emissive: Color) -> Self {
        self.emissive = emissive;
        self
    }

    pub fn color_map(mut self, texture: TextureId) -> Self {
        self.color_map = Some(texture);
        self
    }

    pub fn metal_rough_map(mut self, texture: TextureId) -> Self {
        self.metal_rough_map = Some(texture);
        self
    }

    pub fn normal_map(mut self, texture: TextureId) -> Self {
        self.normal_map = Some(texture);
        self
    }

    /// Color, metal and roughness, and normal maps.
    pub(crate) fn maps(&self) -> [Option<TextureId>; 3] {
        [self.color_map, self.metal_rough_map, self.normal_map]
    }

    /// What the shader reads for each instance: color and metallic, then emissive
    /// and roughness, which is negative when unlit.
    pub(crate) fn packed(&self) -> [f32; 8] {
        let part = |value: f32| {
            if value.is_nan() {
                0.0
            } else {
                value.clamp(0.0, 1.0)
            }
        };
        let unit = |c: u8| f32::from(c) / 255.0;
        let (color, glow) = (self.color, self.emissive);
        let roughness = if self.unlit {
            -1.0
        } else {
            part(self.roughness)
        };
        [
            unit(color.0),
            unit(color.1),
            unit(color.2),
            part(self.metallic),
            unit(glow.0),
            unit(glow.1),
            unit(glow.2),
            roughness,
        ]
    }
}

impl Default for SpatialMaterial {
    fn default() -> Self {
        Self::new(Color(200, 200, 204))
    }
}
