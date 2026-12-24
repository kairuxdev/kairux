/// Typographic weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u16)]
pub enum FontWeight {
    Thin = 100,
    ExtraLight = 200,
    Light = 300,

    #[default]
    Regular = 400,

    Medium = 500,
    SemiBold = 600,
    Bold = 700,
    ExtraBold = 800,
    Black = 900,
}

impl FontWeight {
    pub const fn value(self) -> u16 {
        self as u16
    }
}

/// Typographic style (slant).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FontStyle {
    #[default]
    Normal,
    Italic,
    Oblique,
}

/// Relative typographic width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FontWidth {
    Condensed,
    SemiCondensed,

    #[default]
    Normal,
}

impl FontWidth {
    /// Percentage of the normal width, as in the `wdth` axis.
    pub const fn percentage(self) -> f32 {
        match self {
            Self::Condensed => 75.0,
            Self::SemiCondensed => 87.5,
            Self::Normal => 100.0,
        }
    }
}

/// Visual text configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    /// Four-byte OpenType language-system tag, or the font default.
    pub language: Option<[u8; 4]>,
    pub size: f32,
    pub weight: FontWeight,
    pub style: FontStyle,
    pub width: FontWidth,
    pub letter_spacing: f32,
    pub line_height: Option<f32>,
    /// Whether the user's system text scale applies (default
    /// `true`). Disable it only for glyphs that must fit a
    /// fixed-size box, such as avatar initials.
    pub scales_with_system: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            language: None,
            size: 14.0,
            weight: FontWeight::Regular,
            style: FontStyle::Normal,
            width: FontWidth::Normal,
            letter_spacing: 0.0,
            line_height: None,
            scales_with_system: true,
        }
    }
}

impl TextStyle {
    pub fn new(size: f32) -> Self {
        Self {
            size,
            ..Self::default()
        }
    }

    pub fn weight(mut self, weight: FontWeight) -> Self {
        self.weight = weight;
        self
    }

    pub fn style(mut self, style: FontStyle) -> Self {
        self.style = style;
        self
    }

    pub fn width(mut self, width: FontWidth) -> Self {
        self.width = width;
        self
    }

    pub fn letter_spacing(mut self, spacing: f32) -> Self {
        self.letter_spacing = spacing;
        self
    }

    pub fn line_height(mut self, height: f32) -> Self {
        self.line_height = Some(height);
        self
    }

    /// Opts in or out of the system text scale.
    pub fn scales_with_system(mut self, scales: bool) -> Self {
        self.scales_with_system = scales;
        self
    }

    /// Style with the system text scale applied. `line_height`
    /// is a multiplier over the size, so it scales by itself.
    // The typography test binary includes this module without the engine.
    #[allow(dead_code)]
    pub(crate) fn scaled(mut self, scale: f32) -> Self {
        if self.scales_with_system {
            self.size *= scale;
            self.letter_spacing *= scale;
        }
        self
    }
}
