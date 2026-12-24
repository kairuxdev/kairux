//! Color and typography roles inspired by Material 3.
use crate::{
    Badge, ButtonId, Card, Color, FontFamily, FontWeight, LinearProgressIndicator, TextStyle, View,
    button, widgets::Text,
};
mod scaffold;
pub(crate) use scaffold::SCAFFOLD_BODY_REGION;

pub use scaffold::{MaterialApp, Scaffold};

#[derive(Clone, Copy)]
pub struct ColorScheme {
    pub surface: Color,
    pub on_surface: Color,
    pub on_surface_variant: Color,
    pub elevated: Color,
    pub primary: Color,
    pub on_primary: Color,
    pub primary_container: Color,
    pub on_primary_container: Color,
    pub secondary_container: Color,
    pub on_secondary_container: Color,
    pub tertiary_container: Color,
    pub on_tertiary_container: Color,
    /// Text that reports a problem, over `surface` or `elevated`.
    pub error: Color,
}

/// Spacing scale (logical pixels). Defaults match the
/// paddings the Material helpers historically hardcoded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpacingScale {
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
}

impl Default for SpacingScale {
    fn default() -> Self {
        Self {
            xs: 4.0,
            sm: 8.0,
            md: 16.0,
            lg: 24.0,
            xl: 32.0,
        }
    }
}

/// Corner-radius tokens (logical pixels as `f32`, API-23:
/// layout-affecting tokens converge on logical units;
/// widgets convert once at application with rounding,
/// never twice, and density scaling stays in the layout
/// engine). `full` is the pill/circle sentinel used by
/// radius clamping.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeTokens {
    pub small: f32,
    pub medium: f32,
    pub large: f32,
    pub full: f32,
}

impl Default for ShapeTokens {
    fn default() -> Self {
        Self {
            small: 8.0,
            medium: 12.0,
            large: 16.0,
            full: 999.0,
        }
    }
}

/// Elevation (shadow depth) tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ElevationTokens {
    pub card: u8,
    pub raised: u8,
    pub dialog: u8,
    pub overlay: u8,
}

impl Default for ElevationTokens {
    fn default() -> Self {
        Self {
            card: 2,
            raised: 3,
            dialog: 6,
            overlay: 12,
        }
    }
}

/// Opacity/coverage tokens (0..=255 alphas).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpacityTokens {
    /// Pressed-state overlay coverage (legacy value 46).
    pub pressed_overlay: u8,
    pub hover_overlay: u8,
    pub disabled: u8,
}

impl Default for OpacityTokens {
    fn default() -> Self {
        Self {
            pressed_overlay: 46,
            hover_overlay: 20,
            disabled: 97,
        }
    }
}

/// Motion duration tokens (milliseconds).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionTokens {
    pub instant: u32,
    pub fast: u32,
    pub medium: u32,
    pub slow: u32,
    /// Reduced motion (Phase 07G): decorative transitions
    /// complete instantly to their final state.
    pub reduced_motion: bool,
}

impl Default for MotionTokens {
    fn default() -> Self {
        Self {
            instant: 0,
            fast: 120,
            medium: 200,
            slow: 350,
            reduced_motion: false,
        }
    }
}

/// Per-component metric tokens (logical pixels as `f32`,
/// API-23 — same convergence rule as `ShapeTokens`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComponentTokens {
    pub button_padding: f32,
    pub card_padding: f32,
    pub input_padding: f32,
    pub touch_target: f32,
    pub avatar_size: f32,
}

impl Default for ComponentTokens {
    fn default() -> Self {
        Self {
            button_padding: 14.0,
            card_padding: 16.0,
            input_padding: 8.0,
            touch_target: 44.0,
            avatar_size: 40.0,
        }
    }
}

/// Which appearance a theme resolves to (M07.1): explicit
/// `Light`/`Dark` are never overridden by the OS; `System`
/// follows host-reported appearance with a deterministic
/// light fallback when the host cannot report one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeMode {
    #[default]
    Light,
    Dark,
    System,
}

impl ThemeMode {
    /// Whether this mode resolves dark given an optional
    /// host-reported system appearance (`None` = unknown,
    /// falls back to light deterministically).
    pub fn resolves_dark(self, system_dark: Option<bool>) -> bool {
        match self {
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
            ThemeMode::System => system_dark.unwrap_or(false),
        }
    }

    /// The stock theme this mode resolves to.
    pub fn resolve(self, system_dark: Option<bool>) -> MaterialTheme {
        if self.resolves_dark(system_dark) {
            MaterialTheme::dark()
        } else {
            MaterialTheme::light()
        }
    }
}

/// Design tokens (Phase 07A): the non-color/non-typography
/// visual scales of a theme. `MaterialTheme` carries one
/// alongside its `ColorScheme` and `Typography`; defaults
/// reproduce the historical Material helper values exactly,
/// so existing themes render unchanged.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DesignTokens {
    pub spacing: SpacingScale,
    pub shape: ShapeTokens,
    pub elevation: ElevationTokens,
    pub opacity: OpacityTokens,
    pub motion: MotionTokens,
    pub component: ComponentTokens,
}

#[derive(Clone)]
pub struct MaterialTheme {
    pub colors: ColorScheme,
    pub typography: Typography,
    pub tokens: DesignTokens,
}

#[derive(Clone)]
pub struct Typography {
    pub family: FontFamily,
    pub display: TextStyle,
    pub headline: TextStyle,
    pub title: TextStyle,
    pub body: TextStyle,
    pub label: TextStyle,
    pub supporting: TextStyle,
}

impl Default for Typography {
    fn default() -> Self {
        // Roles inherited from the former atlases, expressed with
        // the current engine. Sizes and line multipliers keep the
        // historical Roboto heights (display 58, headline 43,
        // title 26, body 18, label/supporting 17 logical px).
        Self {
            family: FontFamily::default(),
            display: TextStyle::new(44.0)
                .weight(FontWeight::Bold)
                .line_height(1.32),
            headline: TextStyle::new(32.0)
                .weight(FontWeight::Bold)
                .line_height(1.34),
            title: TextStyle::new(20.0)
                .weight(FontWeight::Medium)
                .line_height(1.3),
            body: TextStyle::new(14.0).line_height(1.29),
            label: TextStyle::new(12.0)
                .weight(FontWeight::Medium)
                .line_height(1.42),
            supporting: TextStyle::new(12.0).line_height(1.42),
        }
    }
}

impl MaterialTheme {
    pub fn light() -> Self {
        Self {
            tokens: DesignTokens::default(),
            typography: Typography::default(),
            colors: ColorScheme {
                surface: Color(241, 244, 240),
                on_surface: Color(22, 47, 43),
                on_surface_variant: Color(76, 101, 94),
                elevated: Color(255, 255, 255),
                primary: Color(24, 70, 58),
                on_primary: Color(255, 255, 255),
                primary_container: Color(223, 237, 228),
                on_primary_container: Color(24, 70, 58),
                secondary_container: Color(38, 86, 73),
                on_secondary_container: Color(219, 241, 227),
                tertiary_container: Color(248, 235, 208),
                on_tertiary_container: Color(125, 79, 27),
                error: Color(198, 40, 40),
            },
        }
    }

    pub fn dark() -> Self {
        Self {
            tokens: DesignTokens::default(),
            typography: Typography::default(),
            colors: ColorScheme {
                surface: Color(17, 27, 24),
                on_surface: Color(230, 240, 232),
                on_surface_variant: Color(169, 195, 182),
                elevated: Color(31, 47, 42),
                primary: Color(169, 219, 196),
                on_primary: Color(19, 48, 36),
                primary_container: Color(43, 76, 61),
                on_primary_container: Color(216, 245, 226),
                secondary_container: Color(51, 88, 72),
                on_secondary_container: Color(224, 244, 230),
                tertiary_container: Color(81, 61, 33),
                on_tertiary_container: Color(255, 222, 173),
                error: Color(255, 180, 171),
            },
        }
    }

    /// Builds a theme from explicit schemes with default
    /// tokens (Phase 07A additive constructor).
    pub fn new(colors: ColorScheme, typography: Typography) -> Self {
        Self {
            colors,
            typography,
            tokens: DesignTokens::default(),
        }
    }

    /// Replaces the design-token scales (spacing, shape,
    /// elevation, opacity, motion, component metrics).
    pub fn with_tokens(mut self, tokens: DesignTokens) -> Self {
        self.tokens = tokens;
        self
    }

    /// Derives a subtree theme: clones this theme and lets
    /// `update` mutate the clone (accent, scale, tokens...).
    /// The parent theme is never modified, so subtrees can
    /// carry their own identity without ambient globals.
    pub fn derived(&self, update: impl FnOnce(&mut MaterialTheme)) -> MaterialTheme {
        let mut derived = self.clone();
        update(&mut derived);
        derived
    }

    /// Sets the accent color: primary becomes `accent`,
    /// on-primary picks black/white by perceived luminance,
    /// and the primary container is the accent mixed 82%
    /// toward the surface.
    pub fn with_accent(mut self, accent: Color) -> Self {
        self.colors.primary = accent;
        self.colors.on_primary = contrast_on(accent);
        let container = mix(self.colors.surface, accent, 0.18);
        self.colors.primary_container = container;
        self.colors.on_primary_container = contrast_on(container);
        self
    }

    /// Scales every typography role size by `scale`
    /// (finite, positive; otherwise a no-op).
    pub fn with_font_scale(mut self, scale: f32) -> Self {
        if scale.is_finite() && scale > 0.0 {
            for style in [
                &mut self.typography.display,
                &mut self.typography.headline,
                &mut self.typography.title,
                &mut self.typography.body,
                &mut self.typography.label,
                &mut self.typography.supporting,
            ] {
                style.size *= scale;
            }
        }
        self
    }

    pub fn with_font_family(mut self, family: FontFamily) -> Self {
        self.typography.family = family;
        self
    }

    pub fn styled_text(&self, value: impl Into<String>, style: TextStyle, color: Color) -> View {
        Text::new(value)
            .font_family(self.typography.family.clone())
            .style(style)
            .color(color)
            .build()
    }

    pub fn text(&self, value: impl Into<String>) -> View {
        self.styled_text(value, self.typography.body, self.colors.on_surface)
    }

    /// Material card: elevated surface with role radius and
    /// padding. The scheme sets the background, not the caller.
    /// Stock light/dark theme for a `ThemeMode` given the
    /// host-reported system appearance, if any (M07.1).
    pub fn for_mode(mode: ThemeMode, system_dark: Option<bool>) -> Self {
        mode.resolve(system_dark)
    }

    pub fn card(&self, child: View) -> View {
        Card::new()
            .child(child)
            .background(self.colors.elevated)
            .rounded(crate::widgets::logical_px(self.tokens.shape.large))
            .padding(crate::widgets::logical_px(
                self.tokens.component.card_padding,
            ))
            .elevation(self.tokens.elevation.card)
            .build()
    }

    /// Linear progress with the scheme's primary colors.
    pub fn primary_progress(&self, value: f32) -> View {
        LinearProgressIndicator::new(value)
            .progress_color(self.colors.primary)
            .track_color(self.colors.primary_container)
            .build()
    }

    /// Badge with the scheme's secondary role.
    pub fn badge(&self, label: impl Into<String>) -> View {
        Badge::new(label)
            .background(self.colors.secondary_container)
            .text_color(self.colors.on_secondary_container)
            .build()
    }

    pub fn filled_tonal_button(&self, id: ButtonId, label: impl Into<String>) -> View {
        self.tonal_button(
            id,
            self.styled_text(
                label,
                self.typography.label,
                self.colors.on_primary_container,
            ),
        )
    }

    pub fn tonal_button(&self, id: ButtonId, child: View) -> View {
        button(id, child)
            .background(self.colors.primary_container)
            .pressed_overlay(
                self.colors.on_primary_container,
                self.tokens.opacity.pressed_overlay,
            )
            .rounded(crate::widgets::logical_px(self.tokens.shape.medium))
            .padding(crate::widgets::logical_px(
                self.tokens.component.button_padding,
            ))
            .stretch()
    }
}

/// Perceived-luminance contrast text color for `bg`.
fn contrast_on(bg: Color) -> Color {
    let lum = (0.299 * bg.0 as f32 + 0.587 * bg.1 as f32 + 0.114 * bg.2 as f32) / 255.0;
    if lum > 0.65 {
        Color(18, 20, 24)
    } else {
        Color(255, 255, 255)
    }
}

/// Linear mix: `amount` of `b` over `a` (0..=1), per channel.
fn mix(a: Color, b: Color, amount: f32) -> Color {
    let amount = amount.clamp(0.0, 1.0);
    let channel = |x: u8, y: u8| -> u8 {
        (x as f32 + (y as f32 - x as f32) * amount)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color(channel(a.0, b.0), channel(a.1, b.1), channel(a.2, b.2))
}

#[cfg(test)]
mod theme_mode_tests {
    use super::*;
    use crate::ColorA;
    use crate::runtime::AppConfig;
    use crate::widgets::{BuildContext, ComponentStyle, StateStore};
    use std::str::FromStr;

    #[test]
    fn theme_mode_resolution_matrix() {
        // Explicit modes never follow the system.
        assert!(!ThemeMode::Light.resolves_dark(Some(true)));
        assert!(ThemeMode::Dark.resolves_dark(Some(false)));
        // System follows the host report; unknown falls
        // back to light deterministically.
        assert!(ThemeMode::System.resolves_dark(Some(true)));
        assert!(!ThemeMode::System.resolves_dark(Some(false)));
        assert!(!ThemeMode::System.resolves_dark(None));
        assert_eq!(
            MaterialTheme::for_mode(ThemeMode::Dark, Some(false))
                .colors
                .surface,
            MaterialTheme::dark().colors.surface
        );
        assert_eq!(
            MaterialTheme::for_mode(ThemeMode::System, None)
                .colors
                .surface,
            MaterialTheme::light().colors.surface
        );
    }

    #[test]
    fn scoped_theme_override_does_not_leak_to_siblings() {
        let mut store = StateStore::default();
        let mut ctx = BuildContext::new(&mut store);
        ctx.set_theme(MaterialTheme::dark());
        let inside = ctx.with_theme(MaterialTheme::light(), |c| c.theme().colors.surface);
        assert_eq!(inside, MaterialTheme::light().colors.surface);
        // Sibling scope keeps the root theme.
        assert_eq!(
            ctx.theme().colors.surface,
            MaterialTheme::dark().colors.surface
        );
        // Derived themes mutate only the clone.
        let derived = ctx.with_derived_theme(
            |t| {
                *t = t.clone().with_accent(Color(9, 9, 9));
            },
            |c| c.theme().colors.primary,
        );
        assert_eq!(derived, Color(9, 9, 9));
        assert_eq!(
            ctx.theme().colors.primary,
            MaterialTheme::dark().colors.primary
        );
    }

    #[test]
    fn app_config_theme_mode_parsing_and_explicit_precedence() {
        let system = AppConfig::from_str("theme = system\n").unwrap();
        assert_eq!(system.theme_mode(), ThemeMode::System);
        // effective_theme is crate-private: exercise via the
        // public resolution rule it wraps.
        assert_eq!(
            system.theme_mode().resolve(None).colors.surface,
            MaterialTheme::light().colors.surface
        );
        let dark = AppConfig::from_str("theme = dark\n").unwrap();
        assert_eq!(dark.theme_mode(), ThemeMode::Dark);
        assert_eq!(
            dark.theme().colors.surface,
            MaterialTheme::dark().colors.surface
        );
        // Explicit instances are accepted verbatim.
        let custom = AppConfig::default().with_theme_mode(ThemeMode::Dark);
        assert_eq!(custom.theme_mode(), ThemeMode::Dark);
    }

    #[test]
    fn color_a_setters_accept_opaque_color() {
        let style = ComponentStyle::new().background(Color(10, 20, 30));
        assert_eq!(
            style.background_color(),
            Some(ColorA {
                r: 10,
                g: 20,
                b: 30,
                a: 255
            })
        );
        let translucent = ComponentStyle::new().outline(ColorA::new(1, 2, 3, 128));
        assert_eq!(translucent.outline_color().map(|c| c.a), Some(128));
    }

    #[test]
    fn token_defaults_are_logical_pixels() {
        let tokens = DesignTokens::default();
        assert_eq!(tokens.shape.medium, 12.0);
        assert_eq!(tokens.component.touch_target, 44.0);
        assert_eq!(crate::widgets::logical_px(f32::NAN), 0);
        assert_eq!(crate::widgets::logical_px(-3.0), 0);
        assert_eq!(crate::widgets::logical_px(12.6), 13);
    }
}
