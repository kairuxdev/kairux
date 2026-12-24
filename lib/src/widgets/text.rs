use super::Widget;
use crate::{
    Color, Content, FontFamily, FontStyle, FontWeight, FontWidth, TextAlign, TextStyle, TextWrap,
    View,
};

/// Color of a `Text` that sets none.
pub(crate) const DEFAULT_TEXT_COLOR: Color = Color(22, 47, 43);

/// Proportional text. Starts with Roboto and the default
/// body style of the typographic engine (14 px, regular).
pub struct Text {
    value: String,
    style: TextStyle,
    color: Color,
    family: FontFamily,
    wrap: TextWrap,
    align: TextAlign,
    heading: bool,
}

impl Text {
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            style: TextStyle::default(),
            color: DEFAULT_TEXT_COLOR,
            family: FontFamily::default(),
            wrap: TextWrap::None,
            align: TextAlign::Start,
            heading: false,
        }
    }

    /// Marks this text as a heading for accessibility
    /// semantics (Phase 07G role `Heading` instead of
    /// plain `Text`); visual styling is unchanged.
    pub fn heading(mut self) -> Self {
        self.heading = true;
        self
    }

    pub fn style(mut self, style: TextStyle) -> Self {
        self.style = style;
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// Size in logical pixels (independent of physical density).
    pub fn size(mut self, size: f32) -> Self {
        self.style.size = size;
        self
    }

    pub fn weight(mut self, weight: FontWeight) -> Self {
        self.style = self.style.weight(weight);
        self
    }

    pub fn font_style(mut self, style: FontStyle) -> Self {
        self.style = self.style.style(style);
        self
    }

    pub fn font_width(mut self, width: FontWidth) -> Self {
        self.style = self.style.width(width);
        self
    }

    /// Select localized OpenType forms, for example `*b"SRB "` for Serbian.
    pub fn language_tag(mut self, tag: [u8; 4]) -> Self {
        self.style.language = Some(tag);
        self
    }

    pub fn letter_spacing(mut self, spacing: f32) -> Self {
        self.style = self.style.letter_spacing(spacing);
        self
    }

    /// Line-height multiplier over the size.
    pub fn line_height(mut self, height: f32) -> Self {
        self.style = self.style.line_height(height);
        self
    }

    /// Line wrapping to the available width (`Word`/`Character`);
    /// if not called, `None` (historical behavior: one line).
    pub fn wrap(mut self, wrap: TextWrap) -> Self {
        self.wrap = wrap;
        self
    }

    /// Alignment of each line within the assigned width
    /// (only observable with wrapping or a wider assigned width).
    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    pub fn font_family(mut self, family: FontFamily) -> Self {
        self.family = family;
        self
    }

    pub fn build(self) -> View {
        let desc = crate::widgets::SemanticsDesc::new(if self.heading {
            crate::widgets::AccessibilityRole::Heading
        } else {
            crate::widgets::AccessibilityRole::Text
        })
        .label(self.value.clone());
        View::new(Content::Typography {
            value: self.value,
            color: self.color,
            style: self.style,
            family: self.family,
            wrap: self.wrap,
            align: self.align,
        })
        .semantics(desc)
    }
}

impl From<Text> for View {
    fn from(widget: Text) -> Self {
        widget.build()
    }
}

impl Widget for Text {
    fn build(self) -> View {
        // Inherent `Text::build` via explicit qualification.
        Text::build(self)
    }
}

/// Plain strings are the smallest reusable widget: a
/// `Text` with default styling. This lets title/slot
/// props accept `title: "Home"` directly instead of
/// requiring an explicit `Text::new("Home")` wrapper.
impl Widget for &str {
    fn build(self) -> View {
        Text::new(self).build()
    }
}

impl Widget for String {
    fn build(self) -> View {
        Text::new(self).build()
    }
}
