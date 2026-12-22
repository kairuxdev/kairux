use crate::{Content, View};

use super::Widget;

pub use crate::core::RgbImage;

impl RgbImage {
    /// Fills a region by cropping the excess from the center.
    pub fn cover(self, width: usize, height: usize) -> Image {
        Image {
            image: self,
            width,
            height,
            opacity: 255,
            semantics_label: None,
        }
    }
}

pub struct Image {
    image: RgbImage,
    width: usize,
    height: usize,
    opacity: u8,
    semantics_label: Option<String>,
}

impl Image {
    /// Accessible label for this image (Phase 07G). With
    /// a label the image joins the semantics tree as
    /// role `Image`; without one it stays decorative and
    /// is not collected.
    pub fn semantics_label(mut self, label: impl Into<String>) -> Self {
        self.semantics_label = Some(label.into());
        self
    }

    pub fn opacity(mut self, opacity: u8) -> Self {
        self.opacity = opacity;
        self
    }

    pub fn build(self) -> View {
        let view = View::new(Content::Image(
            self.image,
            self.width,
            self.height,
            self.opacity,
        ));
        match self.semantics_label {
            Some(label) => view.semantics(
                crate::widgets::SemanticsDesc::new(crate::widgets::AccessibilityRole::Image)
                    .label(label),
            ),
            None => view,
        }
    }
}

impl Widget for Image {
    fn build(self) -> View {
        Image::build(self)
    }
}

#[cfg(test)]
mod tests {
    use super::RgbImage;
    use crate::{Color, Frame};

    #[test]
    fn image_covers_and_respects_rounded_clip_at_fractional_density() {
        let rgb = &[240, 48, 32, 40, 180, 210];
        assert!(RgbImage::new(rgb, 2, 2).is_none());
        let image = RgbImage::new(rgb, 2, 1).unwrap();
        let mut frame = Frame::new(12, 12, Color(0, 0, 0)).unwrap();
        frame.resize_with_density_f32(12, 12, 2.75).unwrap();
        frame
            .render(&image.clone().cover(12, 12).build().rounded(4))
            .unwrap();
        assert_eq!(frame.pixels()[0], Color(0, 0, 0));
        assert_eq!(frame.pixels()[16 * 33 + 9], Color(240, 48, 32));
        assert_eq!(frame.pixels()[16 * 33 + 24], Color(40, 180, 210));
        // A 2px source stretched to 33 physical px must be
        // counted by the upscale diagnostic.
        assert_eq!(frame.frame_stats().image_upscale_warnings, 1);
        frame
            .render(&image.cover(12, 12).opacity(128).build())
            .unwrap();
        assert_eq!(
            frame.pixels()[16 * 33 + 9],
            Color(0, 0, 0).mix(Color(240, 48, 32), 128)
        );
    }
}
