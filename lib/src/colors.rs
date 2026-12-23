//! Fixed design-system color palette.
//!
//! Usage: `Colors::PRIMARY`, `Colors::SURFACE`, etc.
//! All colors are opaque `Color` values (RGB8) and can be
//! assigned directly to any property accepting `Color`
//! (for example `Scaffold::background`, `View::background`,
//! `Text::color`, etc.).

use crate::Color;

/// Fixed application color palette.
///
/// Values follow the Material Design palette as a reference,
/// but are static constants independent of the active theme.
pub struct Colors;

impl Colors {
    /// Brand colors (primary).
    pub const PRIMARY: Color = Color(63, 81, 181);
    pub const PRIMARY_DARK: Color = Color(48, 63, 159);
    pub const PRIMARY_LIGHT: Color = Color(79, 95, 199);

    /// Secondary colors.
    pub const SECONDARY: Color = Color(233, 30, 99);
    pub const SECONDARY_DARK: Color = Color(190, 20, 75);

    /// Surface and background colors.
    pub const SURFACE: Color = Color(255, 255, 255);
    pub const SURFACE_DARK: Color = Color(17, 27, 24);
    pub const BACKGROUND: Color = Color(241, 244, 240);

    /// Status colors.
    pub const ERROR: Color = Color(211, 47, 47);
    pub const SUCCESS: Color = Color(56, 142, 60);
    pub const WARNING: Color = Color(251, 140, 0);
    pub const INFO: Color = Color(3, 169, 244);

    /// Text colors.
    pub const TEXT_PRIMARY: Color = Color(22, 47, 43);
    pub const TEXT_SECONDARY: Color = Color(118, 150, 142);
    pub const TEXT_DISABLED: Color = Color(176, 200, 192);

    /// Neutral colors.
    pub const WHITE: Color = Color(255, 255, 255);
    pub const BLACK: Color = Color(0, 0, 0);

    /// Named basic colors (HTML/CSS standard).
    pub const RED: Color = Color(255, 0, 0);
    pub const GREEN: Color = Color(0, 128, 0);
    pub const BLUE: Color = Color(0, 0, 255);
    pub const YELLOW: Color = Color(255, 255, 0);
    pub const ORANGE: Color = Color(255, 165, 0);
    pub const PURPLE: Color = Color(128, 0, 128);
    pub const PINK: Color = Color(255, 192, 203);
    pub const CYAN: Color = Color(0, 255, 255);
    pub const MAGENTA: Color = Color(255, 0, 255);
    pub const LIME: Color = Color(0, 255, 0);
    pub const MAROON: Color = Color(128, 0, 0);
    pub const NAVY: Color = Color(0, 0, 128);
    pub const OLIVE: Color = Color(128, 128, 0);
    pub const TEAL: Color = Color(0, 128, 128);
    pub const GRAY: Color = Color(128, 128, 128);
    pub const SILVER: Color = Color(192, 192, 192);
    pub const INDIGO: Color = Color(75, 0, 130);
    pub const VIOLET: Color = Color(238, 130, 238);
    pub const GOLD: Color = Color(255, 215, 0);
    pub const CORAL: Color = Color(255, 127, 80);
    pub const TURQUOISE: Color = Color(64, 224, 208);
    pub const SALMON: Color = Color(250, 128, 114);
    pub const TOMATO: Color = Color(255, 99, 71);
    pub const ORCHID: Color = Color(218, 112, 214);
    pub const PLUM: Color = Color(221, 160, 221);
    pub const KHAKI: Color = Color(240, 230, 140);
    pub const BEIGE: Color = Color(245, 245, 220);
    pub const IVORY: Color = Color(255, 255, 240);
    pub const AZURE: Color = Color(240, 255, 255);
    pub const AQUA: Color = Color(0, 255, 255);
    pub const CHARTREUSE: Color = Color(127, 255, 0);
    pub const CRIMSON: Color = Color(220, 20, 60);
    pub const DARK_GREEN: Color = Color(0, 100, 0);
    pub const DARK_BLUE: Color = Color(0, 0, 139);
    pub const LIGHT_BLUE: Color = Color(173, 216, 230);
    pub const LIGHT_GREEN: Color = Color(144, 238, 144);
    pub const LIGHT_GRAY: Color = Color(211, 211, 211);
    pub const DARK_GRAY: Color = Color(169, 169, 169);
}
