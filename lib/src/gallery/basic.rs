use super::GalleryApp;
use super::section;
use crate::material::MaterialTheme;
use crate::widgets::{
    Avatar, Badge, BuildContext, Card, Chip, Column, Divider, Row, Text, component_gallery,
};
use crate::{Button, ButtonId, Color, View};

pub(super) fn build(app: &GalleryApp, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let _ = app;
    let sample = crate::widgets::RgbImage::new(
        &[218, 92, 67, 239, 171, 103, 68, 79, 153, 50, 149, 153],
        2,
        2,
    )
    .expect("2 × 2 RGB sample");
    Column::new()
        .spacing(16)
        .stretch()
        .child(section(
            theme,
            "RGB image",
            "Rounded crop at full opacity and at 50%.",
            Row::new().spacing(8)
                .child(sample.clone().cover(118, 48).build().rounded(10))
                .child(sample.clone().cover(118, 48).opacity(128).build().rounded(10)),
        ))
        .child(section(
            theme,
            "Full gallery (8.4)",
            "The same composition as on Android: AppBar, Card, ListTile, Divider, Chip, Badge, Avatar, and progress.",
            component_gallery(theme, ctx),
        ))
        .child(section(
            theme,
            "AppBar with actions",
            "Real leading and trailing: identified button in trailing. Declared with ui!.",
            crate::ui!(ctx;
                AppBar {
                    leading: Some(Button::new("Menu").id(ButtonId(65)).build()),
                    title: Some(Text::new("App bar").color(theme.colors.on_surface).build()),
                    trailing: Some(Badge::count(5).build()),
                    height: 44,
                    background: theme.colors.elevated,
                }
            ),
        ))
        .child(section(
            theme,
            "Initials avatar",
            "Sizes 24, 40, and 56; no images.",
            Row::new()
                .spacing(10)
                .cross_alignment(crate::CrossAxisAlignment::Center)
                .child(Avatar::new("A").size(24).background(Color(30, 100, 220)))
                .child(Avatar::new("AB").size(40).background(Color(110, 110, 140)))
                .child(Avatar::new("XYZ").size(56).background(Color(200, 30, 30))),
        ))
        .child(section(
            theme,
            "Vertical divider and bordered Card",
            "Divider in a stretched row and outlined card.",
            Row::new()
                .spacing(10)
                .stretch()
                .child(Text::new("left").color(theme.colors.on_surface))
                .child(Divider::vertical().color(Color(200, 30, 30)).thickness(2))
                .child(Text::new("right").color(theme.colors.on_surface)),
        ))
        .child(section(
            theme,
            "Constrained Card",
            "Maximum width 180 and visible border.",
            Card::new()
                .child(Text::new("Bounded card").color(theme.colors.on_surface))
                .background(theme.colors.elevated)
                .outline(theme.colors.primary)
                .rounded(10)
                .padding(10)
                .elevation(1)
                .constraints(crate::BoxConstraints::max(180, 80)),
        ))
        .child(section(
            theme,
            "Chip with content",
            "Chip with text and chip with arbitrary content.",
            Row::new()
                .spacing(8)
                .child(Chip::new("Label"))
                .child(Chip::new("").child(Badge::new("with badge"))),
        ))
        .build()
}
