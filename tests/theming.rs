//! Phase 07A: design-token resolution, subtree derivation,
//! dynamic theme changes (paint invalidation) and Material
//! compatibility (defaults render exactly like legacy).

use kairux::material::MaterialTheme;
use kairux::{Color, Frame};

#[test]
fn default_tokens_match_legacy_helper_values() {
    let theme = MaterialTheme::light();
    assert_eq!(theme.tokens.shape.large, 16.0, "card radius");
    assert_eq!(theme.tokens.shape.medium, 12.0, "button radius");
    assert_eq!(theme.tokens.elevation.card, 2);
    assert_eq!(theme.tokens.opacity.pressed_overlay, 46);
    assert_eq!(theme.tokens.component.button_padding, 14.0);
    assert_eq!(theme.tokens.component.card_padding, 16.0);
    assert_eq!(theme.tokens.component.avatar_size, 40.0);
    assert_eq!(theme.tokens.spacing.md, 16.0);
    assert_eq!(theme.tokens.motion.medium, 200);
    // Dark shares the same token scales.
    assert_eq!(
        MaterialTheme::dark().tokens,
        MaterialTheme::light().tokens,
        "token scales are theme-independent by default"
    );
}

#[test]
fn accent_derivation_picks_contrast_and_mixes_container() {
    let dark_accent = MaterialTheme::light().with_accent(Color(88, 101, 242));
    assert_eq!(dark_accent.colors.primary, Color(88, 101, 242));
    assert_eq!(dark_accent.colors.on_primary, Color(255, 255, 255));
    // Container is accent mixed 18% over the surface.
    let c = dark_accent.colors.primary_container;
    assert!(c.2 > c.0 && c.2 > 150, "container stays blurple: {c:?}");

    let light_accent = MaterialTheme::light().with_accent(Color(250, 240, 200));
    assert_eq!(
        light_accent.colors.on_primary,
        Color(18, 20, 24),
        "light accent gets dark text"
    );
}

#[test]
fn font_scale_multiplies_all_roles() {
    let base = MaterialTheme::light().typography.body.size;
    let scaled = MaterialTheme::light().with_font_scale(1.5);
    assert_eq!(scaled.typography.body.size, base * 1.5);
    assert_eq!(scaled.typography.label.size, 12.0 * 1.5);
    // Invalid scales are a no-op.
    let unchanged = MaterialTheme::light().with_font_scale(0.0);
    assert_eq!(unchanged.typography.body.size, base);
    let unchanged = MaterialTheme::light().with_font_scale(f32::NAN);
    assert_eq!(unchanged.typography.body.size, base);
}

#[test]
fn derived_subtree_theme_does_not_mutate_parent() {
    let parent = MaterialTheme::dark();
    let parent_primary = parent.colors.primary;
    let child = parent.derived(|theme| {
        theme.colors.primary = Color(255, 0, 0);
        theme.tokens.spacing.md = 4.0;
        theme.tokens.shape.large = 2.0;
    });
    assert_eq!(parent.colors.primary, parent_primary, "parent untouched");
    assert_eq!(parent.tokens.spacing.md, 16.0);
    assert_eq!(child.colors.primary, Color(255, 0, 0));
    assert_eq!(child.tokens.spacing.md, 4.0);
    assert_eq!(child.tokens.shape.large, 2.0);
}

fn render_card(theme: &MaterialTheme) -> Vec<Color> {
    let view = theme.card(
        kairux::widgets::Column::new()
            .spacing(8)
            .child(theme.text("Hola tokens"))
            .child(theme.filled_tonal_button(kairux::ButtonId(77), "Acción"))
            .build(),
    );
    let mut frame = Frame::new(240, 120, Color(240, 240, 240)).unwrap();
    frame.render(&view).unwrap();
    frame.pixels().to_vec()
}

#[test]
fn theme_change_repaints_and_back_restores_exactly() {
    let light = MaterialTheme::light();
    let first = render_card(&light);
    let accent = light.clone().with_accent(Color(200, 30, 30));
    let second = render_card(&accent);
    assert_ne!(first, second, "accent change must repaint");
    // Compact spacing derivation also repaints (layout+paint).
    let compact = light.derived(|theme| {
        theme.tokens.component.card_padding = 4.0;
        theme.tokens.shape.large = 2.0;
    });
    assert_ne!(render_card(&compact), first);
    // Back to the original theme: pixel-exact restoration
    // (no stale retained pixels from the other theme).
    let restored = render_card(&light);
    assert_eq!(restored, first);
}

fn dark_frame(build: impl FnOnce(&mut kairux::widgets::BuildContext) -> kairux::View) -> Frame {
    let mut store = kairux::widgets::StateStore::default();
    let mut ctx = kairux::widgets::BuildContext::new(&mut store);
    ctx.set_theme(MaterialTheme::dark());
    let view = build(&mut ctx);
    let mut frame = Frame::new(300, 200, Color(0, 0, 0)).unwrap();
    frame.render(&view).unwrap();
    frame
}

fn count(frame: &Frame, color: Color) -> usize {
    frame
        .pixels()
        .iter()
        .filter(|pixel| **pixel == color)
        .count()
}

#[test]
fn slider_takes_its_colors_from_the_theme_when_asked() {
    use kairux::ButtonId;
    use kairux::widgets::{Slider, WidgetKey};

    let slider = || {
        Slider::new(WidgetKey::new("theming", "slider"), ButtonId(1))
            .range(0.0, 10.0)
            .initial(5.0)
    };
    let colors = MaterialTheme::dark().colors;
    let legacy_track = Color(200, 200, 205);

    let themed = dark_frame(|ctx| slider().themed().build(ctx));
    assert!(count(&themed, colors.primary) > 100, "filled part");
    assert!(count(&themed, colors.primary_container) > 100, "track");
    assert!(count(&themed, colors.on_surface) > 0, "value text");
    assert_eq!(count(&themed, legacy_track), 0);

    let disabled = dark_frame(|ctx| slider().enabled(false).themed().build(ctx));
    assert_eq!(count(&disabled, colors.primary), 0);
    assert!(count(&disabled, colors.on_surface_variant) > 100);

    // The explicit theme wins over the one in scope.
    let custom = MaterialTheme::dark().with_accent(Color(250, 10, 90));
    let overridden = dark_frame(|ctx| slider().themed().themed_with(&custom).build(ctx));
    assert!(count(&overridden, Color(250, 10, 90)) > 100);

    // Without asking, the fixed palette stays.
    let legacy = dark_frame(|ctx| slider().build(ctx));
    assert!(count(&legacy, legacy_track) > 100);
    assert_eq!(count(&legacy, colors.primary), 0);
}

#[test]
fn dialog_panel_paints_the_elevated_color_of_its_theme() {
    use kairux::widgets::{Dialog, Text};

    let dialog = || Dialog::new().title("Title").content(Text::new("Body"));
    let in_scope = dark_frame(|ctx| dialog().build(ctx));
    assert!(count(&in_scope, MaterialTheme::dark().colors.elevated) > 1000);

    let mut custom = MaterialTheme::dark();
    custom.colors.elevated = Color(70, 20, 90);
    let overridden = dark_frame(|ctx| dialog().themed_with(&custom).build(ctx));
    assert!(count(&overridden, Color(70, 20, 90)) > 1000);
}

fn contrast(a: Color, b: Color) -> f32 {
    let luminance = |color: Color| {
        let linear = |channel: u8| {
            let value = f32::from(channel) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.0) + 0.7152 * linear(color.1) + 0.0722 * linear(color.2)
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn error_color_is_readable_in_both_themes() {
    for theme in [MaterialTheme::light(), MaterialTheme::dark()] {
        let colors = theme.colors;
        for background in [colors.surface, colors.elevated] {
            // WCAG AA for normal text.
            assert!(contrast(colors.error, background) >= 4.5, "{background:?}");
        }
    }
}

#[test]
fn field_errors_use_the_error_color_of_the_theme() {
    use kairux::widgets::{SegmentedControl, Select, TextField, WidgetKey};
    use kairux::{ButtonId, DANGER_BACKGROUND, ScrollId};

    let error = MaterialTheme::dark().colors.error;
    let message = || Some("Wrong value".to_string());
    let field = || TextField::new(WidgetKey::new("theming", "field"), ButtonId(1)).error(message());
    let themed = [
        dark_frame(|ctx| field().themed().build(ctx)),
        dark_frame(|ctx| {
            Select::<u8>::new(
                WidgetKey::new("theming", "select"),
                ButtonId(1),
                ButtonId(2),
                ButtonId(3),
                ScrollId(1),
            )
            .option(1, "One")
            .error(message())
            .build(ctx)
        }),
        dark_frame(|ctx| {
            SegmentedControl::new(WidgetKey::new("theming", "segmented"), ButtonId(1))
                .option(1_u8, "One")
                .error(message())
                .build(ctx)
        }),
    ];
    for frame in &themed {
        assert!(count(frame, error) > 0);
        assert_eq!(count(frame, DANGER_BACKGROUND), 0);
    }

    // A field without a theme keeps its fixed palette.
    let legacy = dark_frame(|ctx| field().build(ctx));
    assert!(count(&legacy, DANGER_BACKGROUND) > 0);
}
