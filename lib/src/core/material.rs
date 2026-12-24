//! Surface of a 3D object.

use super::Color;

/// How the surface of an instance answers to light: the metal
/// and roughness model that glTF files use. A smooth plastic,
/// matte or metal surface differs only in two numbers.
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

    /// What the shader reads: color and metallic, then emissive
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
