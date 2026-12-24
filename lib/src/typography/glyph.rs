use std::sync::Arc;

/// Identifier of a glyph within a font.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlyphId(pub u16);

/// Positioning metrics and dimensions of a glyph.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GlyphMetrics {
    pub width: usize,
    pub height: usize,

    pub bearing_x: i32,
    pub bearing_y: i32,

    pub advance_x: f32,
    pub advance_y: f32,
}

/// Representation of a rasterized glyph.
#[derive(Debug, Clone)]
pub struct Glyph {
    id: GlyphId,
    metrics: GlyphMetrics,
    coverage: Arc<[u8]>,
    color: Option<Arc<[u8]>>,
}

impl Glyph {
    pub fn new(id: GlyphId, metrics: GlyphMetrics, coverage: impl Into<Arc<[u8]>>) -> Option<Self> {
        let coverage = coverage.into();

        let expected = metrics.width.checked_mul(metrics.height)?;

        if coverage.len() != expected {
            return None;
        }

        Some(Self {
            id,
            metrics,
            coverage,
            color: None,
        })
    }

    /// Color glyph from premultiplied RGBA pixels, whose alpha is
    /// the coverage.
    pub(crate) fn with_color(id: GlyphId, metrics: GlyphMetrics, rgba: Vec<u8>) -> Option<Self> {
        let coverage: Vec<u8> = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel[3])
            .collect();
        let glyph = Self::new(id, metrics, coverage)?;
        Some(Self {
            color: Some(rgba.into()),
            ..glyph
        })
    }

    pub fn id(&self) -> GlyphId {
        self.id
    }

    pub fn metrics(&self) -> &GlyphMetrics {
        &self.metrics
    }

    pub fn coverage(&self) -> &[u8] {
        self.coverage.as_ref()
    }

    /// Premultiplied RGBA pixels of a glyph with colors of its
    /// own, such as an emoji. The text color does not apply to it.
    pub fn color(&self) -> Option<&[u8]> {
        self.color.as_deref()
    }

    pub fn width(&self) -> usize {
        self.metrics.width
    }

    pub fn height(&self) -> usize {
        self.metrics.height
    }

    pub fn advance_x(&self) -> f32 {
        self.metrics.advance_x
    }

    pub fn is_empty(&self) -> bool {
        self.coverage.is_empty()
    }

    /// Returns the coverage of a glyph pixel.
    pub fn pixel(&self, x: usize, y: usize) -> Option<u8> {
        if x >= self.width() || y >= self.height() {
            return None;
        }

        self.coverage.get(y * self.width() + x).copied()
    }
}
