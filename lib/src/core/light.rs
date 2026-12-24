//! Lights of a 3D scene.

use super::Color;
use super::spatial::Vec3;

/// Lights a scene may have. Each one is computed for every
/// pixel that shows an object.
pub const MAX_LIGHTS: usize = 8;

/// A light of a [`SpatialScene`](crate::SpatialScene). White
/// with intensity 1 at first.
///
/// With intensity 1, a white matte surface that faces the light
/// is drawn white. What exceeds white is cut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialLight {
    kind: LightKind,
    color: Color,
    intensity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum LightKind {
    Directional { direction: Vec3 },
    Point { position: Vec3, range: f32 },
}

impl SpatialLight {
    /// Parallel light such as that of the sun. `direction` is
    /// where it goes, of any length.
    pub fn directional(direction: Vec3) -> Self {
        Self::new(LightKind::Directional { direction })
    }

    /// Light from a point, such as that of a bulb. Its intensity
    /// is the one at a distance of 1; it falls with the square
    /// of the distance and ends at `range`.
    pub fn point(position: Vec3, range: f32) -> Self {
        Self::new(LightKind::Point { position, range })
    }

    fn new(kind: LightKind) -> Self {
        Self {
            kind,
            color: Color(255, 255, 255),
            intensity: 1.0,
        }
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    pub fn intensity(mut self, intensity: f32) -> Self {
        self.intensity = intensity;
        self
    }

    pub(crate) fn is_valid(&self) -> bool {
        let place = match self.kind {
            LightKind::Directional { direction } => direction.normalized().is_some(),
            LightKind::Point { position, range } => {
                position.is_finite() && range.is_finite() && range > 0.0
            }
        };
        place && self.intensity.is_finite() && self.intensity >= 0.0
    }

    /// The light of a scene that sets none: from above, to the
    /// left of a camera that looks along -z.
    pub(crate) fn default_light() -> Self {
        Self::directional(Vec3::new(0.4, -1.0, -0.7)).intensity(0.8)
    }

    /// What the shader reads, relative to the camera: direction
    /// to the light and 0, or place and range; then the color.
    pub(crate) fn packed(&self, eye: Vec3) -> [f32; 8] {
        let (place, range) = match self.kind {
            LightKind::Directional { direction } => {
                (-direction.normalized().unwrap_or(Vec3::UNIT_Y), 0.0)
            }
            LightKind::Point { position, range } => (position - eye, range),
        };
        let [r, g, b] = linear(self.color, self.intensity);
        [place.x, place.y, place.z, range, r, g, b, 0.0]
    }
}

/// The color as light: stored colors are not proportional to it.
pub(crate) fn linear(color: Color, intensity: f32) -> [f32; 3] {
    [color.0, color.1, color.2].map(|c| {
        let c = f32::from(c) / 255.0;
        let light = if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        };
        light * intensity
    })
}
