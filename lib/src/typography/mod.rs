mod arabic;
pub(crate) mod bidi;
mod bitmap;
mod cache;
mod cff;
mod color;
mod devanagari;
mod family;
mod font;
mod gamma;
mod glyph;
pub(crate) mod gpos;
pub(crate) mod gsub;
mod gvar;
mod hinting;
pub(crate) mod indic_conjunct;
mod itemize;
mod kerning;
mod layout;
mod line_break;
mod manager;
pub(crate) mod normalize;
pub(crate) mod opentype;
mod parser;
mod png;
mod quality;
mod rasterizer;
mod style;
mod unicode;
mod variation;
#[rustfmt::skip] // generated tables (Unicode 15.0.0): keep generator output stable
mod unicode_tables;
pub(crate) mod unicode_props;
#[rustfmt::skip] // generated tables (Unicode 15.0.0, KTE.1): keep generator output stable
mod unicode_props_tables;
#[rustfmt::skip] // generated tables (Unicode 15.0.0, KTE.1B): keep generator output stable
mod unicode_norm_tables;
mod subpixel;

pub use hinting::{AlignmentZone, HintAxis, HintMetrics, Hinting, HintingConfig, HintingMode};

pub use bidi::ParagraphDirection;
pub use layout::{
    LayoutConfig, LayoutError, LayoutResult, PositionedGlyph, TextAlign, TextLayout, TextLine,
    TextWrap,
};

pub use kerning::Kerning;

pub use gamma::{Gamma, GammaMode};

pub use subpixel::{SUBPIXEL_STEPS, SubpixelOffset, SubpixelPosition};

pub use quality::{RasterConfig, RasterQuality};

pub use style::{FontStyle, FontWeight, FontWidth, TextStyle};

pub use unicode::{
    clamp_to_boundary, grapheme_boundaries, next_grapheme_boundary, prev_grapheme_boundary,
};

pub use family::FontFamily;

pub use font::Font;

pub use glyph::{Glyph, GlyphId, GlyphMetrics};

pub use parser::{FontMetrics, FontParseError, FontParser, HorizontalMetrics, ParsedFont};

pub use rasterizer::{RasterError, Rasterizer};

pub use cache::{CacheStats, FontId, GlyphCache, GlyphKey, HintingKey};

pub use manager::{FontManager, FontManagerError, ManagedLayout};
