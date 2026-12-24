use std::fmt;

use std::sync::Arc;

use super::itemize::{ScriptRun, itemize_scripts_with_bounds, script_at};
use super::{
    FontId, FontParseError, FontParser, GlyphId, Kerning, ParsedFont, SubpixelPosition, TextStyle,
    unicode_props::ScriptId,
};

/// Byte offset, character and glyph of a cluster's characters.
type ClusterGlyphs = Vec<(usize, char, GlyphId)>;

/// Horizontal alignment of the text. `Start`/`End` are
/// logical (paragraph-direction relative, KTE.4): in an
/// RTL paragraph `Start` packs to the physical right.
/// `Center` is physical either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextAlign {
    #[default]
    Start,
    Center,
    End,
}

/// Line-wrapping behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextWrap {
    None,

    #[default]
    Word,

    Character,
}

/// Composition constraints.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutConfig {
    pub max_width: Option<f32>,
    pub align: TextAlign,
    pub wrap: TextWrap,
    pub density: f32,
    pub kerning: bool,
    /// Paragraph direction policy (KTE.4, UAX #9 P1-P3).
    /// `Auto` preserves ordinary LTR text exactly; RTL
    /// paragraphs get visual reordering and logical
    /// start/end alignment.
    pub paragraph_direction: super::bidi::ParagraphDirection,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            max_width: None,
            align: TextAlign::Start,
            wrap: TextWrap::Word,
            density: 1.0,
            kerning: true,
            paragraph_direction: super::bidi::ParagraphDirection::Auto,
        }
    }
}

impl LayoutConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn max_width(mut self, width: f32) -> Self {
        self.max_width = Some(width);
        self
    }

    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    pub fn wrap(mut self, wrap: TextWrap) -> Self {
        self.wrap = wrap;
        self
    }

    pub fn density(mut self, density: f32) -> Self {
        self.density = density;
        self
    }

    pub fn kerning(mut self, enabled: bool) -> Self {
        self.kerning = enabled;
        self
    }

    pub fn paragraph_direction(mut self, direction: super::bidi::ParagraphDirection) -> Self {
        self.paragraph_direction = direction;
        self
    }
}

/// Errors of the composition system.
#[derive(Debug)]
pub enum LayoutError {
    Parse(FontParseError),
    InvalidSize,
    InvalidDensity,
    InvalidWidth,
    InvalidLineHeight,
    InvalidSpacing,
    InvalidPosition,
    InvalidMetrics,
    MissingGlyph(char),
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(error) => write!(f, "{error}"),

            Self::InvalidSize => {
                write!(f, "Invalid font size")
            }

            Self::InvalidDensity => {
                write!(f, "Invalid display density")
            }

            Self::InvalidWidth => {
                write!(f, "Invalid layout width")
            }

            Self::InvalidLineHeight => {
                write!(f, "Invalid line height")
            }

            Self::InvalidSpacing => {
                write!(f, "Invalid letter spacing")
            }

            Self::InvalidPosition => {
                write!(f, "Invalid glyph position")
            }

            Self::InvalidMetrics => {
                write!(f, "Invalid font metrics")
            }

            Self::MissingGlyph(character) => {
                write!(f, "Missing glyph: {character}")
            }
        }
    }
}

impl std::error::Error for LayoutError {}

impl From<FontParseError> for LayoutError {
    fn from(error: FontParseError) -> Self {
        Self::Parse(error)
    }
}

/// Glyph positioned within a line.
///
/// All coordinates and advances are expressed
/// in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PositionedGlyph {
    pub id: GlyphId,
    /// Font that supplied this glyph (fallback resolution,
    /// M06.5); `FontId(0)` when produced through the direct
    /// single-parser `TextLayout::layout` entry point.
    pub font_id: FontId,
    pub character: char,

    /// Horizontal position of the glyph origin.
    pub x: f32,

    /// Vertical position of the baseline.
    pub y: f32,

    /// Original horizontal advance.
    pub advance_x: f32,
    /// Pen position before glyph placement offsets are applied.
    pub pen_x: f32,

    /// UTF-8 index within the original text.
    pub byte_index: usize,
    /// Exclusive end of the source span, including ligature components.
    pub byte_end: usize,
    /// Resolved bidi embedding level of the source glyph.
    pub bidi_level: u8,

    /// Quantized physical position.
    pub position: SubpixelPosition,
}

/// Crate-internal glyph run (KTE.2): a maximal span of
/// consecutive glyphs sharing font and resolved script.
/// Ranges index the line's glyph vec and the source text
/// (logical order; no direction/bidi claim yet).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GlyphRun {
    pub byte_range: std::ops::Range<usize>,
    pub glyph_range: std::ops::Range<usize>,
    pub font_id: FontId,
    pub script: ScriptId,
    pub scale: f32,
}

/// Composed text line.
#[derive(Debug, Clone, PartialEq)]
pub struct TextLine {
    pub glyphs: Vec<PositionedGlyph>,
    /// KTE.2 runs over `glyphs` (crate-internal contract).
    pub(crate) runs: Vec<GlyphRun>,
    pub width: f32,
    pub height: f32,
    pub baseline: f32,
    pub offset_x: f32,
}

impl TextLine {
    pub fn is_empty(&self) -> bool {
        self.glyphs.is_empty()
    }

    pub fn glyph_count(&self) -> usize {
        self.glyphs.len()
    }
}

/// Result of typographic composition.
///
/// The stored dimensions are physical.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutResult {
    pub lines: Vec<TextLine>,
    pub width: f32,
    pub height: f32,
    pub ascender: f32,
    pub descender: f32,
    pub line_height: f32,
    pub font_size: f32,
    pub density: f32,
}

impl LayoutResult {
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn glyph_count(&self) -> usize {
        self.lines.iter().map(TextLine::glyph_count).sum()
    }

    pub fn logical_width(&self) -> f32 {
        self.width / self.density
    }

    pub fn logical_height(&self) -> f32 {
        self.height / self.density
    }

    pub fn is_empty(&self) -> bool {
        self.glyph_count() == 0
    }
}

/// GlyphItem lives in `gsub` (KTE.3B single shaping stream).
use super::gpos::{apply_gpos_program, finish_positions};
use super::gsub::{ExecState, GlyphItem, apply_program};
use super::opentype::{ExecutionBudget, GdefTable, script_tag_for};

/// Temporary state of a line.
#[derive(Debug, Default)]
struct LineBuilder {
    items: Vec<GlyphItem>,
    positions: Vec<f32>,
    width: f32,
}

impl LineBuilder {
    fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn last_item(&self) -> Option<GlyphItem> {
        self.items.last().copied()
    }

    fn append(&mut self, item: GlyphItem, spacing: f32) {
        let x = self.width + spacing;

        self.items.push(item);
        self.positions.push(x);

        self.width = x + item.advance;
    }
}

/// Directional resolution for one layout call (KTE.4):
/// per-scalar resolved levels and original Bidi_Class
/// values keyed by UTF-8 byte offset in the source text.
/// Built only when `needs_directional` passes; ordinary
/// LTR text keeps the exact pre-KTE.4 path.
struct BidiContext {
    starts: Vec<usize>,
    levels: Vec<super::bidi::ResolvedLevel>,
    classes: Vec<super::unicode_props::BidiClass>,
}

/// Paragraph level for a layout segment (text between
/// newline clusters) under the configured direction.
fn para_level_for_segment(
    text: &str,
    seg_start: usize,
    seg_end: usize,
    direction: super::bidi::ParagraphDirection,
) -> u8 {
    if seg_end <= seg_start {
        return 0;
    }
    let chars: Vec<char> = text[seg_start..seg_end].chars().collect();
    super::bidi::paragraph_level_chars(&chars, direction)
}

impl BidiContext {
    fn level_at(&self, byte_index: usize) -> super::bidi::ResolvedLevel {
        match self.starts.binary_search(&byte_index) {
            Ok(i) => self.levels[i],
            Err(_) => super::bidi::ResolvedLevel::Removed,
        }
    }
    fn class_at(&self, byte_index: usize) -> super::unicode_props::BidiClass {
        match self.starts.binary_search(&byte_index) {
            Ok(i) => self.classes[i],
            Err(_) => super::unicode_props::BidiClass::L,
        }
    }
}

/// Directional compose parameters threaded through the
/// line builders (context plus the current paragraph's
/// resolved level for L1 resets and logical alignment).
#[derive(Clone, Copy)]
struct BidiCompose<'a> {
    ctx: Option<&'a BidiContext>,
    para_level: u8,
}

/// Lazy font resolution for one layout call (KPA-04B):
/// primary first, then pre-parsed fallbacks (compat slice
/// path), then the lazy chain — fallback faces parse only
/// when a character actually needs them, gated by the
/// manager's cmap coverage check. Resolved parses are cached
/// in `parsed` for the call's duration.
pub(crate) struct FontLookup<'a> {
    primary_id: FontId,
    primary: FontParser<'a>,
    pre_parsed: &'a [(FontId, &'a FontParser<'a>)],
    chain: &'a [FontId],
    covers: &'a mut dyn FnMut(FontId, char) -> bool,
    parse: &'a mut dyn FnMut(FontId) -> Option<Arc<ParsedFont>>,
    cached_resolution: &'a mut dyn FnMut(char) -> Option<Option<FontId>>,
    store_resolution: &'a mut dyn FnMut(char, Option<FontId>),
    /// First color font of the chain with all the characters.
    color_font: &'a mut dyn FnMut(&str) -> Option<FontId>,
    parsed: Vec<(FontId, Arc<ParsedFont>)>,
}

impl FontLookup<'_> {
    fn parser_for(&mut self, font_id: FontId) -> Option<FontParser<'_>> {
        if font_id == self.primary_id {
            return Some(self.primary.clone());
        }
        if let Some((_, parser)) = self.pre_parsed.iter().find(|(id, _)| *id == font_id) {
            return Some((*parser).clone());
        }
        if let Some(idx) = self.parsed.iter().position(|(id, _)| *id == font_id) {
            return Some(FontParser::from_parsed(&self.parsed[idx].1));
        }
        let arc = (self.parse)(font_id)?;
        self.parsed.push((font_id, arc));
        Some(FontParser::from_parsed(
            &self.parsed.last().expect("just pushed").1,
        ))
    }

    /// Resolves one character: primary first (errors
    /// propagate exactly as before), then the manager
    /// resolution cache, then ordered lazy probing
    /// (pre-parsed slice, then coverage-gated chain).
    /// Unmapped characters end at the primary `.notdef`.
    fn resolve_char(&mut self, character: char) -> Result<(FontId, GlyphId), LayoutError> {
        match self.primary.glyph_id(character) {
            Ok(Some(gid)) => return Ok((self.primary_id, gid)),
            Ok(None) => {}
            Err(error) => return Err(error.into()),
        }
        if let Some(cached) = (self.cached_resolution)(character) {
            match cached {
                None => return Ok((self.primary_id, GlyphId(0))),
                Some(fid) => {
                    if let Some(parser) = self.parser_for(fid)
                        && let Ok(Some(gid)) = parser.glyph_id(character)
                    {
                        return Ok((fid, gid));
                    }
                    // Stale entry (font changed under us): fall
                    // through to a full probe and re-store.
                }
            }
        }
        self.resolve_probe(character)
    }

    /// Glyphs of a cluster shown as an emoji, all of one color
    /// font, with the byte where each character starts. `None`
    /// when no color font has the whole sequence.
    fn resolve_emoji(&mut self, cluster: &str) -> Option<(FontId, ClusterGlyphs)> {
        let glyphs = |parser: &FontParser<'_>| -> Option<ClusterGlyphs> {
            let mut glyphs = Vec::new();
            for (at, character) in cluster.char_indices() {
                match parser.glyph_id(character) {
                    Ok(Some(id)) => glyphs.push((at, character, id)),
                    // The choice of font already honors the
                    // selector, and rules do not expect it.
                    _ if character == '\u{FE0F}' => {}
                    _ => return None,
                }
            }
            Some(glyphs)
        };
        let registered = std::iter::once((self.primary_id, &self.primary))
            .chain(self.pre_parsed.iter().copied());
        for (id, parser) in registered {
            if parser.has_color()
                && let Some(glyphs) = glyphs(parser)
            {
                return Some((id, glyphs));
            }
        }
        let id = (self.color_font)(cluster)?;
        let glyphs = glyphs(&self.parser_for(id)?)?;
        Some((id, glyphs))
    }

    fn resolve_probe(&mut self, character: char) -> Result<(FontId, GlyphId), LayoutError> {
        for &(fid, parser) in self.pre_parsed {
            if let Ok(Some(gid)) = parser.glyph_id(character) {
                (self.store_resolution)(character, Some(fid));
                return Ok((fid, gid));
            }
        }
        for &fid in self.chain {
            if fid == self.primary_id {
                continue;
            }
            if !(self.covers)(fid, character) {
                continue;
            }
            let Some(parser) = self.parser_for(fid) else {
                continue;
            };
            if let Ok(Some(gid)) = parser.glyph_id(character) {
                (self.store_resolution)(character, Some(fid));
                return Ok((fid, gid));
            }
        }
        (self.store_resolution)(character, None);
        Ok((self.primary_id, GlyphId(0)))
    }
}

/// Typographic composition engine.
pub struct TextLayout;

impl TextLayout {
    /// Composes a text using a font.
    ///
    /// The style size and constraints
    /// are received in logical pixels.
    pub fn layout(
        parser: &FontParser<'_>,
        text: &str,
        style: &TextStyle,
        config: &LayoutConfig,
    ) -> Result<LayoutResult, LayoutError> {
        // Direct single-font entry point: positioned glyphs
        // carry the sentinel FontId(0) (no manager registry).
        Self::layout_with_fonts(&[(FontId(0), parser)], text, style, config)
    }

    /// Layout with ordered cross-font fallback (M06.5):
    /// `fonts[0]` is the primary font supplying line metrics;
    /// each character resolves to the first font in the list
    /// that maps it, ending at the primary font's `.notdef`
    /// (gid 0) — never a layout failure for a missing glyph.
    pub fn layout_with_fonts(
        fonts: &[(FontId, &FontParser<'_>)],
        text: &str,
        style: &TextStyle,
        config: &LayoutConfig,
    ) -> Result<LayoutResult, LayoutError> {
        let Some(&(primary_id, parser)) = fonts.first() else {
            return Err(LayoutError::InvalidMetrics);
        };
        let mut lookup = FontLookup {
            primary_id,
            primary: parser.clone(),
            pre_parsed: &fonts[1..],
            chain: &[],
            covers: &mut |_, _| false,
            parse: &mut |_| None,
            cached_resolution: &mut |_| None,
            store_resolution: &mut |_, _| {},
            color_font: &mut |_| None,
            parsed: Vec::new(),
        };
        Self::layout_inner(&mut lookup, text, style, config)
    }

    /// Lazy-resolution layout (KPA-04B, manager entry point):
    /// fallback faces parse on first actual need, gated by
    /// the coverage callback; resolution results are cached
    /// by the manager across layouts.
    #[allow(clippy::too_many_arguments)] // internal entry; grouping is churn
    pub(crate) fn layout_resolved(
        primary_id: FontId,
        primary: &FontParser<'_>,
        chain: &[FontId],
        covers: &mut dyn FnMut(FontId, char) -> bool,
        parse: &mut dyn FnMut(FontId) -> Option<Arc<ParsedFont>>,
        cached_resolution: &mut dyn FnMut(char) -> Option<Option<FontId>>,
        store_resolution: &mut dyn FnMut(char, Option<FontId>),
        color_font: &mut dyn FnMut(&str) -> Option<FontId>,
        text: &str,
        style: &TextStyle,
        config: &LayoutConfig,
    ) -> Result<LayoutResult, LayoutError> {
        let mut lookup = FontLookup {
            primary_id,
            primary: primary.clone(),
            pre_parsed: &[],
            chain,
            covers,
            parse,
            cached_resolution,
            store_resolution,
            color_font,
            parsed: Vec::new(),
        };
        Self::layout_inner(&mut lookup, text, style, config)
    }

    fn layout_inner(
        lookup: &mut FontLookup<'_>,
        text: &str,
        style: &TextStyle,
        config: &LayoutConfig,
    ) -> Result<LayoutResult, LayoutError> {
        let parser = &lookup.primary;
        Self::validate(style, config)?;

        let font_size = style.size * config.density;

        if !font_size.is_finite() || font_size <= 0.0 {
            return Err(LayoutError::InvalidSize);
        }

        let scale = parser.scale(font_size);
        let metrics = parser.metrics();

        let ascender = f32::from(metrics.ascender) * scale;

        let descender = -f32::from(metrics.descender) * scale;

        let line_gap = f32::from(metrics.line_gap) * scale;

        let natural_height = ascender + descender + line_gap;

        let line_height = match style.line_height {
            Some(multiplier) => font_size * multiplier,

            None => natural_height,
        };

        if !line_height.is_finite()
            || line_height <= 0.0
            || !ascender.is_finite()
            || !descender.is_finite()
        {
            return Err(LayoutError::InvalidMetrics);
        }

        let max_width = config.max_width.map(|width| width * config.density);

        if max_width.is_some_and(|width| !width.is_finite() || width <= 0.0) {
            return Err(LayoutError::InvalidWidth);
        }

        let letter_spacing = style.letter_spacing * config.density;

        if !letter_spacing.is_finite() {
            return Err(LayoutError::InvalidSpacing);
        }

        let leading = line_height - ascender - descender;

        let first_baseline = ascender + leading * 0.5;

        let mut result = LayoutResult {
            lines: Vec::new(),
            width: 0.0,
            height: 0.0,
            ascender,
            descender,
            line_height,
            font_size,
            density: config.density,
        };

        let mut current = LineBuilder::default();

        let mut paragraph = Vec::new();
        // Word wrapping uses UAX #14 opportunities, restricted to
        // grapheme boundaries. The sorted boundaries are reused below.
        // GSUB ligature sets are cached per font in the parser
        // (KPA-04A), not re-parsed per layout call.
        let grapheme_bounds = super::unicode::grapheme_boundaries(text);
        let line_breaks = if config.wrap == TextWrap::Word && max_width.is_some() {
            super::line_break::opportunities(text)
        } else {
            Vec::new()
        };
        // KTE.2: logical-order script itemization (grapheme
        // aligned) + per-font scale cache for this call.
        let script_runs = itemize_scripts_with_bounds(text, &grapheme_bounds);
        let mut scale_cache: Vec<(FontId, f32)> = Vec::new();
        // KTE.3B: paragraph-scoped GSUB execution budget.
        let mut exec_state = ExecState::new(ExecutionBudget::default(), 0);
        let mut next_uid: u32 = 0;

        // Shaping sweep by grapheme cluster (KPA-04B): the
        // first character resolves through the full ordered
        // chain (primary, then lazy fallbacks); remaining
        // characters of the cluster prefer that font when it
        // covers them (no cluster splitting when avoidable),
        // otherwise resolve individually as before. Clusters
        // longer than the stack buffer fall back to plain
        // per-character resolution.
        // KTE.4: directional resolution over the original
        // scalars (UAX #9). Built only when odd levels can
        // arise; ordinary LTR text keeps the exact
        // pre-KTE.4 path below.
        let bidi_ctx: Option<BidiContext> = {
            let dir = config.paragraph_direction;
            if super::bidi::needs_directional(text, dir) {
                let chars: Vec<char> = text.chars().collect();
                let starts: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
                let classes: Vec<super::unicode_props::BidiClass> = chars
                    .iter()
                    .map(|&c| super::unicode_props::bidi_class(c))
                    .collect();
                let levels = super::bidi::resolve_with_classes(&chars, &classes, dir);
                Some(BidiContext {
                    starts,
                    levels,
                    classes,
                })
            } else {
                None
            }
        };
        let mut para_start = 0usize;
        let level_of_byte = |ctx: &Option<BidiContext>, byte: usize| -> u8 {
            match ctx {
                Some(ctx) => match ctx.level_at(byte) {
                    super::bidi::ResolvedLevel::Level(l) => l,
                    super::bidi::ResolvedLevel::Removed => 0,
                },
                None => 0,
            }
        };
        let mut cluster_index = 0;
        while cluster_index + 1 < grapheme_bounds.len() {
            let start = grapheme_bounds[cluster_index];
            let end = grapheme_bounds[cluster_index + 1];
            cluster_index += 1;
            let cluster = &text[start..end];
            if matches!(
                cluster,
                "\n" | "\r"
                    | "\r\n"
                    | "\u{000B}"
                    | "\u{000C}"
                    | "\u{0085}"
                    | "\u{2028}"
                    | "\u{2029}"
            ) {
                let bidi_compose = BidiCompose {
                    ctx: bidi_ctx.as_ref(),
                    para_level: if bidi_ctx.is_some() {
                        para_level_for_segment(text, para_start, start, config.paragraph_direction)
                    } else {
                        0
                    },
                };
                Self::apply_gsub(
                    lookup,
                    style.language,
                    &mut paragraph,
                    &script_runs,
                    font_size,
                    &mut scale_cache,
                    &mut exec_state,
                    bidi_ctx.as_ref(),
                );
                Self::apply_gpos(
                    lookup,
                    style.language,
                    &mut paragraph,
                    &script_runs,
                    font_size,
                    &mut scale_cache,
                    &mut exec_state,
                    config.kerning,
                    bidi_ctx.as_ref(),
                );
                Self::compose_paragraph(
                    lookup,
                    &grapheme_bounds,
                    &line_breaks,
                    &mut paragraph,
                    &mut current,
                    &mut result,
                    config,
                    max_width,
                    letter_spacing,
                    first_baseline,
                    &script_runs,
                    &scale_cache,
                    bidi_compose,
                )?;
                paragraph.clear();
                Self::finish_line(
                    &mut current,
                    &mut result,
                    config,
                    max_width,
                    first_baseline,
                    &script_runs,
                    &scale_cache,
                    bidi_compose,
                    letter_spacing,
                )?;
                para_start = end;
                continue;
            }
            // KTE.4: explicit directional formatting scalars
            // are invisible (X9/X5 state already consumed by
            // resolution); they produce no glyph item.
            if bidi_ctx.is_some() {
                use super::unicode_props::BidiClass as BC;
                let mut scalars = cluster.chars();
                if let (Some(single), None) = (scalars.next(), scalars.next())
                    && matches!(
                        super::unicode_props::bidi_class(single),
                        BC::LRE
                            | BC::RLE
                            | BC::LRO
                            | BC::RLO
                            | BC::PDF
                            | BC::LRI
                            | BC::RLI
                            | BC::FSI
                            | BC::PDI
                    )
                {
                    continue;
                }
            }
            if super::unicode::is_emoji(cluster)
                && let Some((font, glyphs)) = lookup.resolve_emoji(cluster)
            {
                let mut following = glyphs.iter().skip(1).map(|glyph| start + glyph.0);
                for &(at, character, glyph) in &glyphs {
                    Self::push_glyph_item(
                        lookup,
                        &mut paragraph,
                        &mut scale_cache,
                        &mut next_uid,
                        font,
                        glyph,
                        character,
                        start + at,
                        following.next().unwrap_or(end),
                        character,
                        font_size,
                        level_of_byte(&bidi_ctx, start + at),
                    )?;
                }
                continue;
            }
            // KTE.1B font-aware canonical normalization: only
            // clusters whose scalars can decompose or carry a
            // combining class are candidates (ASCII and plain
            // text keep the existing path untouched). Letters
            // and marks join into the composed characters the
            // font has; other representations are used only
            // when the font chain lacks the original. Source
            // byte ranges travel with every scalar, so the
            // stored text and editing state never change.
            let needs_norm =
                !cluster.is_ascii() && cluster.chars().any(super::normalize::may_normalize);
            if needs_norm
                && let Some(chosen) = Self::normalized_representation(lookup, cluster, start)
            {
                let mut first = true;
                let mut cluster_font = FontId(0);
                for item in &chosen {
                    let mapped = if item.ch == '\t' { ' ' } else { item.ch };
                    let (fid, gid) = if first {
                        let resolved = lookup.resolve_char(mapped)?;
                        cluster_font = resolved.0;
                        first = false;
                        resolved
                    } else {
                        match lookup.parser_for(cluster_font).and_then(|parser| {
                            match parser.glyph_id(mapped) {
                                Ok(Some(gid)) => Some(gid),
                                _ => None,
                            }
                        }) {
                            Some(gid) => (cluster_font, gid),
                            None => lookup.resolve_char(mapped)?,
                        }
                    };
                    Self::push_glyph_item(
                        lookup,
                        &mut paragraph,
                        &mut scale_cache,
                        &mut next_uid,
                        fid,
                        gid,
                        mapped,
                        item.start as usize,
                        item.end as usize,
                        item.ch,
                        font_size,
                        level_of_byte(&bidi_ctx, item.start as usize),
                    )?;
                }
                continue;
            }
            let mut buf = [('\0', 0usize); 16];
            let mut n = 0usize;
            let mut overflow = false;
            for (rel, ch) in cluster.char_indices() {
                if n < buf.len() {
                    buf[n] = (ch, start + rel);
                    n += 1;
                } else {
                    overflow = true;
                    break;
                }
            }
            if overflow {
                for (rel, ch) in cluster.char_indices() {
                    let mapped = if ch == '\t' { ' ' } else { ch };
                    let (fid, gid) = lookup.resolve_char(mapped)?;
                    Self::push_glyph_item(
                        lookup,
                        &mut paragraph,
                        &mut scale_cache,
                        &mut next_uid,
                        fid,
                        gid,
                        mapped,
                        start + rel,
                        start + rel + ch.len_utf8(),
                        ch,
                        font_size,
                        level_of_byte(&bidi_ctx, start + rel),
                    )?;
                }
                continue;
            }
            let (first_ch, first_byte) = buf[0];
            let first_mapped = if first_ch == '\t' { ' ' } else { first_ch };
            let (cluster_font, first_gid) = lookup.resolve_char(first_mapped)?;
            Self::push_glyph_item(
                lookup,
                &mut paragraph,
                &mut scale_cache,
                &mut next_uid,
                cluster_font,
                first_gid,
                first_mapped,
                first_byte,
                first_byte + first_ch.len_utf8(),
                first_ch,
                font_size,
                level_of_byte(&bidi_ctx, first_byte),
            )?;
            for &(ch, byte_index) in &buf[1..n] {
                let mapped = if ch == '\t' { ' ' } else { ch };
                let same_font = lookup.parser_for(cluster_font).and_then(|parser| {
                    match parser.glyph_id(mapped) {
                        Ok(Some(gid)) => Some(gid),
                        _ => None,
                    }
                });
                let (fid, gid) = match same_font {
                    Some(gid) => (cluster_font, gid),
                    None => lookup.resolve_char(mapped)?,
                };
                Self::push_glyph_item(
                    lookup,
                    &mut paragraph,
                    &mut scale_cache,
                    &mut next_uid,
                    fid,
                    gid,
                    mapped,
                    byte_index,
                    byte_index + ch.len_utf8(),
                    ch,
                    font_size,
                    level_of_byte(&bidi_ctx, byte_index),
                )?;
            }
        }

        let bidi_compose = BidiCompose {
            ctx: bidi_ctx.as_ref(),
            para_level: if bidi_ctx.is_some() {
                para_level_for_segment(text, para_start, text.len(), config.paragraph_direction)
            } else {
                0
            },
        };
        Self::apply_gsub(
            lookup,
            style.language,
            &mut paragraph,
            &script_runs,
            font_size,
            &mut scale_cache,
            &mut exec_state,
            bidi_ctx.as_ref(),
        );
        Self::apply_gpos(
            lookup,
            style.language,
            &mut paragraph,
            &script_runs,
            font_size,
            &mut scale_cache,
            &mut exec_state,
            config.kerning,
            bidi_ctx.as_ref(),
        );
        Self::compose_paragraph(
            lookup,
            &grapheme_bounds,
            &line_breaks,
            &mut paragraph,
            &mut current,
            &mut result,
            config,
            max_width,
            letter_spacing,
            first_baseline,
            &script_runs,
            &scale_cache,
            bidi_compose,
        )?;

        Self::finish_line(
            &mut current,
            &mut result,
            config,
            max_width,
            first_baseline,
            &script_runs,
            &scale_cache,
            bidi_compose,
            letter_spacing,
        )?;

        result.height = result.lines.len() as f32 * line_height;

        if !result.height.is_finite() {
            return Err(LayoutError::InvalidPosition);
        }

        Ok(result)
    }

    /// Owner-font scale, computed once per font per layout
    /// call (KTE.2 §11; KMF.5 correctness preserved).
    fn scale_for(
        cache: &mut Vec<(FontId, f32)>,
        parser: &FontParser<'_>,
        font_id: FontId,
        font_size: f32,
    ) -> f32 {
        if let Some(&(_, scale)) = cache.iter().find(|(id, _)| *id == font_id) {
            return scale;
        }
        let scale = parser.scale(font_size);
        cache.push((font_id, scale));
        scale
    }

    /// Pushes one shaped character (tab expands to four
    /// spaces, as before) with metrics from its owning font.
    #[allow(clippy::too_many_arguments)] // internal helper; grouping is churn
    fn push_glyph_item(
        lookup: &mut FontLookup<'_>,
        paragraph: &mut Vec<GlyphItem>,
        scale_cache: &mut Vec<(FontId, f32)>,
        next_uid: &mut u32,
        font_id: FontId,
        id: GlyphId,
        mapped: char,
        byte_index: usize,
        byte_end: usize,
        original: char,
        font_size: f32,
        level: u8,
    ) -> Result<(), LayoutError> {
        let repetitions = if original == '\t' { 4 } else { 1 };
        let parser = lookup
            .parser_for(font_id)
            .expect("resolved font has a parser");
        // KTE.4/L4 mirroring: at odd resolved level a
        // Bidi_Mirrored scalar takes its mirroring glyph
        // when the glyph's own font provides one; otherwise
        // the original glyph is kept (documented fallback).
        // Applied once, at glyph selection; GSUB afterwards
        // sees only the mirrored glyph id (no double mirror
        // from the bidi layer itself).
        let (id, mapped) = if level % 2 == 1
            && super::unicode_props::bidi_mirrored(mapped)
            && let Some(mirror) = super::unicode_props::bidi_mirroring_glyph(mapped)
            && let Ok(Some(mgid)) = parser.glyph_id(mirror)
        {
            (mgid, mirror)
        } else {
            (id, mapped)
        };
        let horizontal = parser.horizontal_metrics(id)?;
        // KMF.5/MAT-08: design-unit metrics convert with the
        // unitsPerEm of the font that owns the glyph, never
        // with the primary font's scale.
        let scale = Self::scale_for(scale_cache, &parser, font_id, font_size);
        let advance = f32::from(horizontal.advance_width) * scale;
        for _ in 0..repetitions {
            let uid = *next_uid;
            *next_uid = next_uid.saturating_add(1);
            paragraph.push(GlyphItem {
                id,
                font_id,
                character: mapped,
                byte_index,
                byte_end,
                advance,
                components: 0,
                x_offset: 0.0,
                y_offset: 0.0,
                y_advance: 0.0,
                joined: false,
                uid,
                indic: Default::default(),
            });
        }
        Ok(())
    }

    /// Font-aware canonical representation for one grapheme
    /// cluster (KTE.1B): the letter and its marks composed as
    /// far as their font allows, or, when the font chain does
    /// not cover the original, the NFC or the NFD form. `None`
    /// keeps the existing shaping path untouched, including
    /// its per-character fallback resolution. Coverage is
    /// existence of a real glyph (gid != 0) somewhere in the
    /// ordered lookup chain, mirroring `resolve_char`.
    fn normalized_representation(
        lookup: &mut FontLookup<'_>,
        cluster: &str,
        start: usize,
    ) -> Option<Vec<super::normalize::NormScalar>> {
        use super::normalize::{
            NormScalar, compose_annotated, compose_in_place, decompose_annotated, decompose_stack,
            expansion_cap,
        };
        let covered = |lookup: &mut FontLookup<'_>, items: &[NormScalar]| -> bool {
            items.iter().all(|item| {
                let mapped = if item.ch == '\t' { ' ' } else { item.ch };
                matches!(lookup.resolve_char(mapped), Ok((_, gid)) if gid.0 != 0)
            })
        };
        if let Some(split) = super::normalize::split_am(cluster, start)
            && covered(lookup, &split)
        {
            return Some(split);
        }
        if let Some(composed) = Self::composed_for_font(lookup, cluster, start) {
            return Some(composed);
        }
        // Covered originals keep the existing path at zero
        // extra allocation (the common case).
        let original_covered = cluster.chars().all(|ch| {
            let mapped = if ch == '\t' { ' ' } else { ch };
            matches!(lookup.resolve_char(mapped), Ok((_, gid)) if gid.0 != 0)
        });
        if original_covered {
            return None;
        }
        let scalar_count = cluster.chars().count();
        if scalar_count <= 16 {
            // Stack evaluation: no allocation unless a
            // non-original representation actually wins.
            let mut annotated = [NormScalar::new('\0', 0, 0); 16];
            for (slot, (rel, ch)) in annotated.iter_mut().zip(cluster.char_indices()) {
                *slot = NormScalar::new(
                    ch,
                    (start + rel) as u32,
                    (start + rel + ch.len_utf8()) as u32,
                );
            }
            let mut buf = [NormScalar::new('\0', 0, 0); 64];
            if let Some(n) = decompose_stack(&annotated[..scalar_count], &mut buf) {
                let nfd_covered = covered(lookup, &buf[..n]);
                let m = compose_in_place(&mut buf[..n], |_| true);
                let differs =
                    m != scalar_count || buf[..m].iter().map(|i| i.ch).ne(cluster.chars());
                if differs && covered(lookup, &buf[..m]) {
                    return Some(buf[..m].to_vec());
                }
                if nfd_covered {
                    // Composition overwrote the decomposed
                    // prefix; recompute it on the stack.
                    let mut again = [NormScalar::new('\0', 0, 0); 64];
                    let n2 = decompose_stack(&annotated[..scalar_count], &mut again)?;
                    return Some(again[..n2].to_vec());
                }
                return None;
            }
            // Stack buffer overflow: fall through to the
            // heap path below.
        }
        let original: Vec<NormScalar> = cluster
            .char_indices()
            .map(|(rel, ch)| {
                NormScalar::new(
                    ch,
                    (start + rel) as u32,
                    (start + rel + ch.len_utf8()) as u32,
                )
            })
            .collect();
        let decomposed = decompose_annotated(&original, expansion_cap(original.len()))?;
        let composed = compose_annotated(&decomposed);
        let differs = composed.len() != original.len()
            || composed.iter().zip(&original).any(|(a, b)| a.ch != b.ch);
        if differs && covered(lookup, &composed) {
            return Some(composed);
        }
        if covered(lookup, &decomposed) {
            return Some(decomposed);
        }
        None
    }

    /// Composes several scalars with the glyphs of the font that
    /// draws the first one. Designers draw composed letters with
    /// more care than anchors give, and many fonts have no
    /// anchors, nor the features to assemble Korean syllables.
    fn composed_for_font(
        lookup: &mut FontLookup<'_>,
        cluster: &str,
        start: usize,
    ) -> Option<Vec<super::normalize::NormScalar>> {
        use super::normalize::{NormScalar, compose_in_place, decompose_stack};
        let mut input = [NormScalar::new('\0', 0, 0); 16];
        let count = cluster.chars().count();
        // Devanagari composes in its own shaper, and a variation
        // selector applies to the exact character before it.
        if !(2..=input.len()).contains(&count)
            || cluster.chars().any(|ch| {
                matches!(ch, '\u{0900}'..='\u{097F}' | '\u{FE00}'..='\u{FE0F}'
                    | '\u{E0100}'..='\u{E01EF}')
            })
        {
            return None;
        }
        for (slot, (rel, ch)) in input.iter_mut().zip(cluster.char_indices()) {
            let from = start + rel;
            *slot = NormScalar::new(ch, from as u32, (from + ch.len_utf8()) as u32);
        }
        let mut buf = [NormScalar::new('\0', 0, 0); 64];
        let len = decompose_stack(&input[..count], &mut buf)?;
        let (font, _) = lookup.resolve_char(input[0].ch).ok()?;
        let parser = lookup.parser_for(font)?;
        let has = |ch: char| matches!(parser.glyph_id(ch), Ok(Some(gid)) if gid.0 != 0);
        let len = compose_in_place(&mut buf[..len], has);
        let composed = &buf[..len];
        // An old Korean syllable has no composed form: a composed
        // half would stand beside its last letter.
        let jamo = matches!(input[0].ch, '\u{1100}'..='\u{11FF}');
        let same = composed.iter().map(|item| item.ch).eq(cluster.chars());
        if same || (jamo && len > 1) || !composed.iter().all(|item| has(item.ch)) {
            return None;
        }
        Some(composed.to_vec())
    }

    fn validate(style: &TextStyle, config: &LayoutConfig) -> Result<(), LayoutError> {
        if !style.size.is_finite() || style.size <= 0.0 {
            return Err(LayoutError::InvalidSize);
        }

        if !config.density.is_finite() || config.density <= 0.0 {
            return Err(LayoutError::InvalidDensity);
        }

        if let Some(width) = config.max_width
            && (!width.is_finite() || width <= 0.0)
        {
            return Err(LayoutError::InvalidWidth);
        }

        if !style.letter_spacing.is_finite() {
            return Err(LayoutError::InvalidSpacing);
        }

        if let Some(height) = style.line_height
            && (!height.is_finite() || height <= 0.0)
        {
            return Err(LayoutError::InvalidLineHeight);
        }

        Ok(())
    }

    /// Greedy longest-match GSUB ligature substitution within
    /// same-font runs (M06.5 subset: `liga` lookups only). The
    /// collapsed item keeps the first character's byte index
    /// and character, so cursor/selection geometry stays exact;
    /// the following item starts after the consumed chars.
    /// Generalized GPOS execution over the paragraph's
    /// (font, script) shaping ranges (KTE.3C), sharing the
    /// paragraph ExecState with GSUB. Legacy kern-table
    /// fallback applies only when the font has no kern
    /// feature lookups (pre-KTE.3C contract).
    /// Resolved level of the item at `byte_index` for run
    /// segmentation (KTE.4): `u8::MAX` when directional
    /// processing is inactive (single implicit group);
    /// X9-removed items inherit the previous item's level
    /// so they stay attached to their base's run.
    fn item_level(ctx: Option<&BidiContext>, byte_index: usize, prev: &mut u8) -> u8 {
        match ctx {
            None => u8::MAX,
            Some(ctx) => match ctx.level_at(byte_index) {
                super::bidi::ResolvedLevel::Level(l) => {
                    *prev = l;
                    l
                }
                super::bidi::ResolvedLevel::Removed => *prev,
            },
        }
    }

    #[allow(clippy::too_many_arguments)] // internal helper; grouping is churn
    fn apply_gpos(
        lookup: &mut FontLookup<'_>,
        language: Option<[u8; 4]>,
        paragraph: &mut [GlyphItem],
        script_runs: &[ScriptRun],
        font_size: f32,
        scale_cache: &mut Vec<(FontId, f32)>,
        state: &mut ExecState,
        kerning_enabled: bool,
        bidi_ctx: Option<&BidiContext>,
    ) {
        // (lo, hi, font, script, level): KTE.4 splits runs
        // at resolved-level changes so shaping never crosses
        // a directional boundary; `u8::MAX` when inactive.
        let mut runs: Vec<(usize, usize, FontId, super::unicode_props::ScriptId, u8)> = Vec::new();
        let mut prev_level = 0u8;
        for (idx, item) in paragraph.iter().enumerate() {
            let script = script_at(script_runs, item.byte_index)
                .unwrap_or_else(|| super::unicode_props::script(item.character));
            let level = Self::item_level(bidi_ctx, item.byte_index, &mut prev_level);
            match runs.last_mut() {
                Some(last) if last.2 == item.font_id && last.3 == script && last.4 == level => {
                    last.1 = idx + 1;
                }
                _ => runs.push((idx, idx + 1, item.font_id, script, level)),
            }
        }
        for (lo, hi, font_id, script, level) in runs {
            state.rtl = bidi_ctx.is_some() && level % 2 == 1;
            let Some(parser) = lookup.parser_for(font_id) else {
                continue;
            };
            let scale = Self::scale_for(scale_cache, &parser, font_id, font_size);
            let tag = Self::run_tag(script, &parser);
            let program = parser.gpos_program(tag, language);
            let gdef = parser.table(*b"GDEF").ok().and_then(GdefTable::parse);
            for item in &mut paragraph[lo..hi] {
                if super::gsub::is_invisible(item.character) {
                    item.advance = 0.0;
                }
            }
            if !program.is_empty() {
                apply_gpos_program(
                    paragraph,
                    lo,
                    hi,
                    &program,
                    state,
                    scale,
                    gdef.as_ref(),
                    kerning_enabled,
                );
            }
            if kerning_enabled && !program.has_kern {
                // Legacy kern-table fallback (same-font pairs
                // only, as the segment is one run).
                for i in lo..hi.saturating_sub(1) {
                    if state.guard.spend(1).is_err() {
                        break;
                    }
                    let (left, right) = (paragraph[i].id, paragraph[i + 1].id);
                    let delta = Kerning::kern_table_adjustment(&parser, left, right) as f32 * scale;
                    if delta.is_finite() && delta != 0.0 {
                        paragraph[i].advance += delta;
                    }
                }
            }
            finish_positions(paragraph, lo, hi, state, gdef.as_ref(), tag != *b"deva");
            let space = parser.glyph_id(' ').ok().flatten();
            for item in &mut paragraph[lo..hi] {
                if !super::gsub::is_invisible(item.character) {
                    continue;
                }
                let mapped = parser.glyph_id(item.character).ok().flatten();
                if item.id == mapped.unwrap_or(GlyphId(0)) {
                    item.id = space.unwrap_or(item.id);
                    item.advance = 0.0;
                    item.x_offset = 0.0;
                    item.y_offset = 0.0;
                }
            }
        }
    }

    /// Script tag that selects the rules of a run. Emoji take the
    /// script of the text around them, which says nothing about
    /// their font.
    fn run_tag(script: super::unicode_props::ScriptId, parser: &FontParser<'_>) -> [u8; 4] {
        script_tag_for(script)
            .filter(|_| !parser.has_color())
            .unwrap_or(*b"DFLT")
    }

    /// Generalized GSUB execution over the paragraph's
    /// (font, script) shaping ranges (KTE.3B). Legacy
    /// ligature sweep runs after this until 3B.3 folds it in.
    #[allow(clippy::too_many_arguments)] // internal helper; grouping is churn
    fn apply_gsub(
        lookup: &mut FontLookup<'_>,
        language: Option<[u8; 4]>,
        paragraph: &mut Vec<GlyphItem>,
        script_runs: &[ScriptRun],
        font_size: f32,
        scale_cache: &mut Vec<(FontId, f32)>,
        state: &mut ExecState,
        bidi_ctx: Option<&BidiContext>,
    ) {
        state.reset_paragraph(paragraph);
        // Snapshot (font, script, level) runs over the
        // paragraph (level split only when directional).
        let mut runs: Vec<(usize, usize, FontId, super::unicode_props::ScriptId, u8)> = Vec::new();
        let mut prev_level = 0u8;
        for (idx, item) in paragraph.iter().enumerate() {
            let script = script_at(script_runs, item.byte_index)
                .unwrap_or_else(|| super::unicode_props::script(item.character));
            let level = Self::item_level(bidi_ctx, item.byte_index, &mut prev_level);
            match runs.last_mut() {
                Some(last) if last.2 == item.font_id && last.3 == script && last.4 == level => {
                    last.1 = idx + 1;
                }
                _ => runs.push((idx, idx + 1, item.font_id, script, level)),
            }
        }
        let mut shift: i64 = 0;
        // Per-paragraph program cache (avoids repeated
        // parser-cache locks per run).
        let mut program_cache: Vec<(FontId, [u8; 4], std::sync::Arc<super::gsub::GsubProgram>)> =
            Vec::new();
        for (start, end, font_id, script, _level) in runs {
            let lo = (start as i64 + shift).max(0) as usize;
            let hi = (end as i64 + shift).max(0) as usize;
            let Some(parser) = lookup.parser_for(font_id) else {
                continue;
            };
            state.glyph_count = parser.metrics().glyph_count;
            let tag = Self::run_tag(script, &parser);
            let program = match program_cache
                .iter()
                .find(|(f, t, _)| *f == font_id && *t == tag)
            {
                Some((_, _, program)) => program.clone(),
                None => {
                    let program = parser.gsub_program(tag, language);
                    program_cache.push((font_id, tag, program.clone()));
                    program
                }
            };
            let gdef = parser.table(*b"GDEF").ok().and_then(GdefTable::parse);
            let devanagari = tag == *b"deva";
            if program.is_empty() && !matches!(&tag, b"deva" | b"arab" | b"hebr") {
                continue;
            }
            let before = paragraph.len();
            {
                let parser_ref = &parser;
                let mut adv = |fid: FontId, gid: GlyphId| -> f32 {
                    let scale = Self::scale_for(scale_cache, parser_ref, fid, font_size);
                    parser_ref
                        .horizontal_metrics(gid)
                        .map(|h| f32::from(h.advance_width) * scale)
                        .unwrap_or(0.0)
                };
                if devanagari {
                    let virama = parser_ref.glyph_id('\u{094D}').ok().flatten();
                    super::devanagari::shape(
                        paragraph,
                        lo,
                        hi,
                        &program,
                        virama,
                        state,
                        &mut adv,
                        gdef.as_ref(),
                    );
                } else {
                    if matches!(&tag, b"arab" | b"hebr") {
                        super::normalize::order_marks(&mut paragraph[lo..hi]);
                    }
                    state.joiners = super::gsub::Joiners::Automatic;
                    apply_program(paragraph, lo, hi, &program, state, &mut adv, gdef.as_ref());
                }
            }
            shift += paragraph.len() as i64 - before as i64;
        }
    }

    /// Calculates the spacing between two glyphs.
    fn spacing(previous: Option<GlyphItem>, next: GlyphItem, letter_spacing: f32) -> f32 {
        // KTE.3C: GPOS execution (including kern) runs in the
        // shaping phase; compose only adds letter spacing
        // between glyphs (never before the first glyph).
        if previous.is_some() && !next.joined {
            letter_spacing
        } else {
            0.0
        }
    }

    /// Source offset at which a line could start with each
    /// glyph; `None` inside a grapheme. Shaping can reorder
    /// glyphs, so a line may only start where everything drawn
    /// before also comes before in the text.
    fn line_starts(items: &[GlyphItem], grapheme_bounds: &[usize]) -> Vec<Option<usize>> {
        let mut starts = vec![None; items.len()];
        let mut first = usize::MAX;
        for (item, start) in items.iter().zip(&mut starts).rev() {
            first = first.min(item.byte_index);
            *start = Some(first);
        }
        let mut last = 0;
        for (item, start) in items.iter().zip(&mut starts) {
            *start =
                start.filter(|byte| last <= *byte && grapheme_bounds.binary_search(byte).is_ok());
            last = last.max(item.byte_index);
        }
        starts
    }

    /// Letter spacing goes between letters: never between a
    /// letter and its marks, nor in scripts whose letters touch.
    fn mark_joined(items: &mut [GlyphItem], starts: &[Option<usize>], script_runs: &[ScriptRun]) {
        for (item, start) in items.iter_mut().zip(starts) {
            item.joined = start.is_none()
                || super::gsub::is_invisible(item.character)
                || script_at(script_runs, item.byte_index)
                    .and_then(script_tag_for)
                    .is_some_and(|tag| {
                        matches!(&tag, b"arab" | b"syrc" | b"mong" | b"mand" | b"deva")
                    });
        }
    }

    /// Shows the hyphen of a soft hyphen that ends a wrapped
    /// line, where there is room for it.
    fn show_soft_hyphen(
        lookup: &mut FontLookup<'_>,
        line: &mut LineBuilder,
        font_size: f32,
        max_width: Option<f32>,
    ) {
        let Some((id, font_id, advance)) = Self::soft_hyphen(lookup, &line.items, font_size) else {
            return;
        };
        if max_width.is_some_and(|max| line.width + advance > max) {
            return;
        }
        let last = line.items.last_mut().expect("a soft hyphen ends the line");
        (last.id, last.font_id, last.advance) = (id, font_id, advance);
        line.width += advance;
    }

    /// Glyph, font and width of the hyphen to draw when a line
    /// ends after `items`; `None` without a soft hyphen there.
    fn soft_hyphen(
        lookup: &mut FontLookup<'_>,
        items: &[GlyphItem],
        font_size: f32,
    ) -> Option<(GlyphId, FontId, f32)> {
        let last = items.last().filter(|item| item.character == '\u{00AD}')?;
        // The hyphen belongs with the letter before it.
        let font = items.iter().rev().nth(1).unwrap_or(last).font_id;
        let parser = lookup.parser_for(font)?;
        let id = ['\u{2010}', '-']
            .into_iter()
            .find_map(|ch| parser.glyph_id(ch).ok().flatten())?;
        let width = parser.horizontal_metrics(id).ok()?.advance_width;
        Some((id, font, f32::from(width) * parser.scale(font_size)))
    }

    /// Composes a paragraph applying its wrapping mode.
    #[allow(clippy::too_many_arguments)] // internal helper; grouping is churn
    fn compose_paragraph(
        lookup: &mut FontLookup<'_>,
        grapheme_bounds: &[usize],
        line_breaks: &[usize],
        items: &mut [GlyphItem],
        current: &mut LineBuilder,
        result: &mut LayoutResult,
        config: &LayoutConfig,
        max_width: Option<f32>,
        letter_spacing: f32,
        first_baseline: f32,
        script_runs: &[ScriptRun],
        scale_cache: &[(FontId, f32)],
        bidi: BidiCompose,
    ) -> Result<(), LayoutError> {
        let starts = Self::line_starts(items, grapheme_bounds);
        if letter_spacing != 0.0 {
            Self::mark_joined(items, &starts, script_runs);
        }
        let items = &*items;
        if config.wrap != TextWrap::Word {
            for (&item, start) in items.iter().zip(&starts) {
                Self::append_item(
                    start.is_some(),
                    item,
                    current,
                    result,
                    config,
                    max_width,
                    letter_spacing,
                    first_baseline,
                    script_runs,
                    scale_cache,
                    bidi,
                )?;
            }

            return Ok(());
        }

        // Segment at legal opportunities in the original text. Shaping
        // may merge scalars, so never split a glyph or a grapheme.
        let mut ends: Vec<usize> = (1..items.len())
            .filter(|&index| {
                starts[index].is_some_and(|byte| line_breaks.binary_search(&byte).is_ok())
            })
            .collect();
        ends.push(items.len());
        let mut start = 0;
        for (index, &end) in ends.iter().enumerate() {
            Self::compose_segment(
                lookup,
                &starts[start..end],
                &items[start..],
                &ends[index..],
                current,
                result,
                config,
                max_width,
                letter_spacing,
                first_baseline,
                script_runs,
                scale_cache,
                bidi,
            )?;
            start = end;
        }

        Ok(())
    }

    /// Composes one word segment: wraps it whole when it fits,
    /// otherwise falls back to per-item appends (character
    /// wrap inside `append_item`, grapheme/closing-aware).
    #[allow(clippy::too_many_arguments)] // internal helper; grouping is churn
    fn compose_segment(
        lookup: &mut FontLookup<'_>,
        starts: &[Option<usize>],
        rest: &[GlyphItem],
        ends: &[usize],
        current: &mut LineBuilder,
        result: &mut LayoutResult,
        config: &LayoutConfig,
        max_width: Option<f32>,
        letter_spacing: f32,
        first_baseline: f32,
        script_runs: &[ScriptRun],
        scale_cache: &[(FontId, f32)],
        bidi: BidiCompose,
    ) -> Result<(), LayoutError> {
        let wraps = !current.is_empty()
            && max_width.is_some_and(|max| {
                !Self::segment_fits(lookup, rest, ends, current, result, max, letter_spacing)
            });
        if wraps {
            Self::show_soft_hyphen(lookup, current, result.font_size, max_width);
            Self::finish_line(
                current,
                result,
                config,
                max_width,
                first_baseline,
                script_runs,
                scale_cache,
                bidi,
                letter_spacing,
            )?;
        }

        for (&item, start) in rest.iter().zip(starts) {
            Self::append_item(
                start.is_some(),
                item,
                current,
                result,
                config,
                max_width,
                letter_spacing,
                first_baseline,
                script_runs,
                scale_cache,
                bidi,
            )?;
        }
        Ok(())
    }

    /// Whether the first segment of `rest` still fits in the
    /// current line. `ends` are the legal breaks of `rest`,
    /// counted from the start of the paragraph.
    fn segment_fits(
        lookup: &mut FontLookup<'_>,
        rest: &[GlyphItem],
        ends: &[usize],
        current: &LineBuilder,
        result: &LayoutResult,
        max: f32,
        letter_spacing: f32,
    ) -> bool {
        // Line width up to the segment's last visible item. Trailing
        // spaces hang: `finish_line` drops them, so letting them force
        // a break would make re-wrapping at the measured width (what
        // painting does) produce more lines than were measured.
        let mut width = current.width;
        let mut visible_width = current.width;
        let mut previous = current.last_item();
        let offset = ends.last().map_or(0, |end| end - rest.len());
        let mut start = 0;
        for end in ends.iter().map(|end| end - offset) {
            for &item in &rest[start..end] {
                width += Self::spacing(previous, item, letter_spacing) + item.advance;
                if !Self::breakable_space(item.character) {
                    visible_width = width;
                }
                previous = Some(item);
            }
            if visible_width > max {
                return false;
            }
            // Ending the line at a soft hyphen needs room for the
            // hyphen, unless the text after it fits as well.
            let hyphen = match Self::soft_hyphen(lookup, &rest[..end], result.font_size) {
                Some((_, _, width)) if end < rest.len() => width,
                _ => return true,
            };
            if width + hyphen <= max {
                return true;
            }
            start = end;
        }
        true
    }

    /// Closing punctuation that must not start a wrapped line
    /// (UAX #14 CL/CP subset): a break before these is denied
    /// even when the item overflows the available width.
    fn is_closing_punctuation(character: char) -> bool {
        matches!(
            character,
            '.' | ','
                | ';'
                | ':'
                | '!'
                | '?'
                | '%'
                | ')'
                | ']'
                | '}'
                | '\u{00BB}'
                | '\u{201D}'
                | '\u{2019}'
                | '\u{00B7}'
        )
    }

    fn breakable_space(character: char) -> bool {
        character.is_whitespace()
            && character != '\u{00A0}'
            && character != '\u{202F}'
            && character != '\u{2007}'
    }

    #[allow(clippy::too_many_arguments)] // internal helper; grouping is churn
    fn append_item(
        can_start_line: bool,
        item: GlyphItem,
        current: &mut LineBuilder,
        result: &mut LayoutResult,
        config: &LayoutConfig,
        max_width: Option<f32>,
        letter_spacing: f32,
        first_baseline: f32,
        script_runs: &[ScriptRun],
        scale_cache: &[(FontId, f32)],
        bidi: BidiCompose,
    ) -> Result<(), LayoutError> {
        let mut spacing = Self::spacing(current.last_item(), item, letter_spacing);

        let projected_width = current.width + spacing + item.advance;

        if config.wrap != TextWrap::None
            && !current.is_empty()
            && can_start_line
            && !Self::is_closing_punctuation(item.character)
            && !(config.wrap == TextWrap::Word && Self::breakable_space(item.character))
            && max_width.is_some_and(|max| projected_width > max)
        {
            Self::finish_line(
                current,
                result,
                config,
                max_width,
                first_baseline,
                script_runs,
                scale_cache,
                bidi,
                letter_spacing,
            )?;

            spacing = 0.0;
        }

        // Avoid leading spaces produced
        // by automatic word wrapping.
        if config.wrap == TextWrap::Word
            && max_width.is_some()
            && current.is_empty()
            && Self::breakable_space(item.character)
        {
            return Ok(());
        }

        current.append(item, spacing);

        if !current.width.is_finite() {
            return Err(LayoutError::InvalidPosition);
        }

        Ok(())
    }

    /// Finishes a line and computes its positions.
    #[allow(clippy::too_many_arguments)] // internal helper; grouping is churn
    fn finish_line(
        current: &mut LineBuilder,
        result: &mut LayoutResult,
        config: &LayoutConfig,
        max_width: Option<f32>,
        first_baseline: f32,
        script_runs: &[ScriptRun],
        scale_cache: &[(FontId, f32)],
        bidi: BidiCompose,
        letter_spacing: f32,
    ) -> Result<(), LayoutError> {
        let mut builder = std::mem::take(current);

        // Remove trailing spaces on lines
        // wrapped by words.
        if config.wrap == TextWrap::Word && max_width.is_some() {
            while builder
                .items
                .last()
                .is_some_and(|item| Self::breakable_space(item.character))
            {
                builder.items.pop();
                builder.positions.pop();
            }

            builder.width = match (builder.items.last(), builder.positions.last()) {
                (Some(item), Some(position)) => position + item.advance,

                _ => 0.0,
            };
        }

        // KTE.4: L1/L2 visual reordering of the finished
        // line (logical items -> visual order) before run
        // derivation and positioning. Positions recompute
        // from the line start with the same letter spacing;
        // GPOS x_offsets stay attached to their glyphs.
        // X9-removed glyphs (BN) inherit the previous
        // glyph's level so joiners travel with their base.
        if let Some(ctx) = bidi.ctx {
            let mut eff_levels: Vec<super::bidi::ResolvedLevel> =
                Vec::with_capacity(builder.items.len());
            let mut glyph_classes: Vec<super::unicode_props::BidiClass> =
                Vec::with_capacity(builder.items.len());
            let mut prev = bidi.para_level;
            for item in &builder.items {
                let lvl = match ctx.level_at(item.byte_index) {
                    super::bidi::ResolvedLevel::Level(l) => {
                        prev = l;
                        super::bidi::ResolvedLevel::Level(l)
                    }
                    super::bidi::ResolvedLevel::Removed => super::bidi::ResolvedLevel::Level(prev),
                };
                eff_levels.push(lvl);
                glyph_classes.push(ctx.class_at(item.byte_index));
            }
            let order = super::bidi::visual_order(
                &(0..builder.items.len()).collect::<Vec<_>>(),
                &eff_levels,
                &glyph_classes,
                bidi.para_level,
            );
            let identity = order.iter().enumerate().all(|(i, &o)| i == o);
            if !identity {
                let start = builder.positions.first().copied().unwrap_or(0.0);
                let mut reordered: Vec<GlyphItem> = Vec::with_capacity(builder.items.len());
                for &i in &order {
                    reordered.push(builder.items[i]);
                }
                let mut positions: Vec<f32> = Vec::with_capacity(reordered.len());
                let mut pen = start;
                for (n, item) in reordered.iter().enumerate() {
                    // The later glyph in the text holds the gap.
                    if n > 0 && !builder.items[order[n - 1].max(order[n])].joined {
                        pen += letter_spacing;
                    }
                    positions.push(pen);
                    pen += item.advance;
                }
                builder.items = reordered;
                builder.positions = positions;
            }
        }

        let width = builder.width.max(0.0);

        let available = max_width.unwrap_or(width);

        let remaining = (available - width).max(0.0);

        // Logical alignment (KTE.4 §23): Start/End follow
        // the paragraph direction; Center is unaffected.
        let effective_align = if bidi.ctx.is_some() && bidi.para_level % 2 == 1 {
            match config.align {
                TextAlign::Start => TextAlign::End,
                TextAlign::End => TextAlign::Start,
                TextAlign::Center => TextAlign::Center,
            }
        } else {
            config.align
        };
        let offset_x = match effective_align {
            TextAlign::Start => 0.0,
            TextAlign::Center => remaining * 0.5,
            TextAlign::End => remaining,
        };

        let baseline = first_baseline + result.lines.len() as f32 * result.line_height;

        // KTE.2: derive glyph runs over the final (trimmed,
        // KTE.4-visually-ordered) line items: consecutive
        // glyphs sharing font and resolved script. Byte
        // ranges are unions of item spans, so ligatures
        // cover their full consumed source span and visual
        // (non-monotonic) order stays correct.
        let mut runs: Vec<GlyphRun> = Vec::new();
        for (idx, item) in builder.items.iter().enumerate() {
            let script = script_at(script_runs, item.byte_index)
                .unwrap_or_else(|| super::unicode_props::script(item.character));
            let extend = match runs.last() {
                Some(last) => last.font_id == item.font_id && last.script == script,
                None => false,
            };
            if extend {
                let last = runs.last_mut().expect("run exists");
                last.glyph_range.end = idx + 1;
                last.byte_range.start = last.byte_range.start.min(item.byte_index);
                last.byte_range.end = last.byte_range.end.max(item.byte_end);
            } else {
                let scale = scale_cache
                    .iter()
                    .find(|(id, _)| *id == item.font_id)
                    .map(|&(_, scale)| scale)
                    .unwrap_or(0.0);
                runs.push(GlyphRun {
                    byte_range: item.byte_index..item.byte_end,
                    glyph_range: idx..idx + 1,
                    font_id: item.font_id,
                    script,
                    scale,
                });
            }
        }

        let mut glyphs = Vec::with_capacity(builder.items.len());

        // KTE.3C: GPOS placement offsets fold in here
        // (x right, y up-positive against the baseline);
        // yAdvance accumulates down the pen for later glyphs.
        let mut pen_y = 0.0f32;
        for (item, x) in builder.items.into_iter().zip(builder.positions) {
            let x = x + offset_x + item.x_offset;
            let y = baseline - item.y_offset - pen_y;
            pen_y += item.y_advance;

            let position = SubpixelPosition::new(x, y).ok_or(LayoutError::InvalidPosition)?;

            glyphs.push(PositionedGlyph {
                id: item.id,
                font_id: item.font_id,
                character: item.character,
                x,
                y,
                advance_x: item.advance,
                pen_x: x - item.x_offset,
                byte_index: item.byte_index,
                byte_end: item.byte_end,
                bidi_level: bidi
                    .ctx
                    .map_or(0, |ctx| match ctx.level_at(item.byte_index) {
                        super::bidi::ResolvedLevel::Level(level) => level,
                        super::bidi::ResolvedLevel::Removed => bidi.para_level,
                    }),
                position,
            });
        }

        result.width = result.width.max(width);

        result.lines.push(TextLine {
            glyphs,
            runs,
            width,
            height: result.line_height,
            baseline,
            offset_x,
        });

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::typography::{Font, FontFamily};

    fn roboto() -> Font {
        Font::new(
            FontFamily::Roboto,
            include_bytes!("../../assets/fonts/Roboto/static/Roboto-Regular.ttf").as_slice(),
        )
    }

    /// Minimal synthetic primary font (KMF.5/MAT-08 fixture):
    /// UPM 2048, cmap maps only 'A' (gid 1, advance 1000), .notdef
    /// advance 500. All other characters resolve to fallbacks.
    fn synthetic_primary() -> Vec<u8> {
        let mut head = vec![0u8; 54];
        head[18..20].copy_from_slice(&2048u16.to_be_bytes());
        let mut hhea = vec![0u8; 36];
        hhea[4..6].copy_from_slice(&1900i16.to_be_bytes());
        hhea[6..8].copy_from_slice(&(-500i16).to_be_bytes());
        hhea[34..36].copy_from_slice(&2u16.to_be_bytes());
        let mut maxp = vec![0u8; 32];
        maxp[4..6].copy_from_slice(&2u16.to_be_bytes());
        let hmtx: Vec<u8> = [500u16, 0, 1000, 0]
            .iter()
            .flat_map(|v| v.to_be_bytes())
            .collect();
        let mut cmap: Vec<u8> = Vec::new();
        cmap.extend([0u16, 1, 3, 1].iter().flat_map(|v| v.to_be_bytes()));
        cmap.extend(12u32.to_be_bytes()); // subtable offset (u32)
        cmap.extend(4u16.to_be_bytes());
        cmap.extend(32u16.to_be_bytes()); // format4 subtable length
        cmap.extend(0u16.to_be_bytes()); // language
        cmap.extend(4u16.to_be_bytes()); // segCountX2 = 2 segments
        cmap.extend(4u16.to_be_bytes()); // searchRange
        cmap.extend(1u16.to_be_bytes()); // entrySelector
        cmap.extend(0u16.to_be_bytes()); // rangeShift
        for v in [0x41u16, 0xFFFF, 0, 0x41, 0xFFFF, 0xFFC0, 1, 0, 0] {
            cmap.extend(v.to_be_bytes());
        }
        let tables: [(&[u8; 4], Vec<u8>); 7] = [
            (b"cmap", cmap),
            (b"glyf", vec![0, 0, 0, 0]),
            (b"head", head),
            (b"hhea", hhea),
            (b"hmtx", hmtx),
            (b"loca", vec![0u8; 6]),
            (b"maxp", maxp),
        ];
        let mut out: Vec<u8> = Vec::new();
        out.extend(0x00010000u32.to_be_bytes());
        out.extend(7u16.to_be_bytes());
        out.extend([0u16; 3].iter().flat_map(|v| v.to_be_bytes()));
        let mut offset = out.len() + 7 * 16;
        let mut records: Vec<u8> = Vec::new();
        let mut body: Vec<u8> = Vec::new();
        for (tag, data) in &tables {
            records.extend_from_slice(*tag);
            records.extend_from_slice(&0u32.to_be_bytes());
            records.extend_from_slice(&(offset as u32).to_be_bytes());
            records.extend_from_slice(&(data.len() as u32).to_be_bytes());
            body.extend_from_slice(data);
            while !body.len().is_multiple_of(4) {
                body.push(0);
            }
            offset += data.len() + (4 - data.len() % 4) % 4;
        }
        out.extend_from_slice(&records);
        out.extend_from_slice(&body);
        out
    }

    /// Roboto bytes with `head.unitsPerEm` patched (KMF.5
    /// fixture): same outlines/metrics, different UPM.
    fn roboto_with_upm(upm: u16) -> Vec<u8> {
        let mut data =
            include_bytes!("../../assets/fonts/Roboto/static/Roboto-Regular.ttf").to_vec();
        let n = u16::from_be_bytes([data[4], data[5]]) as usize;
        for i in 0..n {
            let e = 12 + i * 16;
            if &data[e..e + 4] == b"head" {
                let off = u32::from_be_bytes([data[e + 8], data[e + 9], data[e + 10], data[e + 11]])
                    as usize;
                data[off + 18..off + 20].copy_from_slice(&upm.to_be_bytes());
            }
        }
        data
    }

    fn close(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() <= f32::EPSILON.max(expected.abs() * 1e-6)
    }

    #[test]
    fn fallback_advance_uses_owner_units_per_em() {
        // MAT-08 regression: primary UPM 2048 (synthetic, maps
        // 'A' only), fallback Roboto patched to UPM 1000.
        let primary_bytes = synthetic_primary();
        let primary_font = Font::new(FontFamily::Roboto, primary_bytes.as_slice());
        let primary = FontParser::parse(&primary_font).unwrap();
        assert_eq!(primary.metrics().units_per_em, 2048);
        let fb_bytes = roboto_with_upm(1000);
        let fb_font = Font::new(FontFamily::Roboto, fb_bytes.as_slice());
        let fallback = FontParser::parse(&fb_font).unwrap();
        assert_eq!(fallback.metrics().units_per_em, 1000);

        let result = TextLayout::layout_with_fonts(
            &[(FontId(1), &primary), (FontId(2), &fallback)],
            "A\u{3A9}",
            &TextStyle::new(20.0),
            &LayoutConfig::default(),
        )
        .unwrap();
        let glyphs = &result.lines[0].glyphs;
        assert_eq!(glyphs.len(), 2);
        assert_eq!(glyphs[0].font_id, FontId(1));
        assert!(close(glyphs[0].advance_x, 1000.0 * 20.0 / 2048.0));
        assert_eq!(glyphs[1].font_id, FontId(2));
        let omega_gid = fallback.glyph_id('\u{3A9}').unwrap().unwrap();
        let expected = f32::from(
            fallback
                .horizontal_metrics(omega_gid)
                .unwrap()
                .advance_width,
        ) * (20.0 / 1000.0);
        assert!(
            close(glyphs[1].advance_x, expected),
            "fallback advance {} != owner-scaled {expected}",
            glyphs[1].advance_x
        );
        // Position of the fallback glyph follows the primary advance.
        assert!(close(glyphs[1].x, glyphs[0].advance_x));
    }

    #[test]
    fn fallback_ligature_advance_uses_owner_units_per_em() {
        // MAT-08: ligature glyphs belong to the run's font
        // (here the UPM-1000 fallback).
        let primary_bytes = synthetic_primary();
        let primary_font = Font::new(FontFamily::Roboto, primary_bytes.as_slice());
        let primary = FontParser::parse(&primary_font).unwrap();
        let fb_bytes = roboto_with_upm(1000);
        let fb_font = Font::new(FontFamily::Roboto, fb_bytes.as_slice());
        let fallback = FontParser::parse(&fb_font).unwrap();

        let result = TextLayout::layout_with_fonts(
            &[(FontId(1), &primary), (FontId(2), &fallback)],
            "Afi",
            &TextStyle::new(20.0),
            &LayoutConfig::default(),
        )
        .unwrap();
        let glyphs = &result.lines[0].glyphs;
        assert_eq!(glyphs.len(), 2, "fi must ligate in the fallback font");
        assert_eq!(glyphs[1].font_id, FontId(2));
        let expected = f32::from(
            fallback
                .horizontal_metrics(glyphs[1].id)
                .unwrap()
                .advance_width,
        ) * (20.0 / 1000.0);
        assert!(
            close(glyphs[1].advance_x, expected),
            "ligature advance {} != owner-scaled {expected}",
            glyphs[1].advance_x
        );
    }

    #[test]
    fn primary_line_metrics_policy_preserved() {
        // KMF.5 §10: line height/baseline policy stays with the
        // primary font; only glyph advances are owner-scaled.
        let primary_bytes = synthetic_primary();
        let primary_font = Font::new(FontFamily::Roboto, primary_bytes.as_slice());
        let primary = FontParser::parse(&primary_font).unwrap();
        let fb_bytes = roboto_with_upm(1000);
        let fb_font = Font::new(FontFamily::Roboto, fb_bytes.as_slice());
        let fallback = FontParser::parse(&fb_font).unwrap();
        let result = TextLayout::layout_with_fonts(
            &[(FontId(1), &primary), (FontId(2), &fallback)],
            "A\u{3A9}",
            &TextStyle::new(20.0),
            &LayoutConfig::default(),
        )
        .unwrap();
        // (ascender 1900 + descender 500 + line_gap 0) at UPM 2048.
        assert!(close(result.height, 2400.0 * 20.0 / 2048.0));
        assert!(close(result.lines[0].baseline, 1900.0 * 20.0 / 2048.0));
    }

    #[test]
    fn kerning_pixels_use_owner_scale() {
        // Kerning contract pin: adjustments convert with the
        // defining font's unitsPerEm (already correct pre-fix;
        // pinned so KTE.2 cannot regress it).
        let fb_bytes = roboto_with_upm(1000);
        let fb_font = Font::new(FontFamily::Roboto, fb_bytes.as_slice());
        let fallback = FontParser::parse(&fb_font).unwrap();
        let a = fallback.glyph_id('A').unwrap().unwrap();
        let v = fallback.glyph_id('V').unwrap().unwrap();
        let adjustment = crate::typography::Kerning::adjustment(&fallback, a, v).unwrap();
        assert_ne!(adjustment, 0, "fixture needs a nonzero Roboto kern pair");
        let pixels = crate::typography::Kerning::pixels(&fallback, a, v, 20.0).unwrap();
        assert!(close(pixels, adjustment as f32 * (20.0 / 1000.0)));
    }

    #[test]
    fn glyph_runs_partition_mixed_font_line() {
        // KTE.2: runs split by (font, resolved script) and
        // cover every glyph exactly once, in logical order.
        let primary_bytes = synthetic_primary();
        let primary_font = Font::new(FontFamily::Roboto, primary_bytes.as_slice());
        let primary = FontParser::parse(&primary_font).unwrap();
        let fb_bytes = roboto_with_upm(1000);
        let fb_font = Font::new(FontFamily::Roboto, fb_bytes.as_slice());
        let fallback = FontParser::parse(&fb_font).unwrap();
        let result = TextLayout::layout_with_fonts(
            &[(FontId(1), &primary), (FontId(2), &fallback)],
            "A\u{3A9}fi",
            &TextStyle::new(20.0),
            &LayoutConfig::default(),
        )
        .unwrap();
        let line = &result.lines[0];
        assert_eq!(line.runs.len(), 3);
        let (r0, r1, r2) = (&line.runs[0], &line.runs[1], &line.runs[2]);
        assert_eq!(r0.font_id, FontId(1));
        assert_eq!(r0.script.name(), "Latin");
        assert_eq!(r0.byte_range, 0..1);
        assert_eq!(r0.glyph_range, 0..1);
        assert!(close(r0.scale, 20.0 / 2048.0));
        assert_eq!(r1.font_id, FontId(2));
        assert_eq!(r1.script.name(), "Greek");
        assert_eq!(r1.byte_range, 1..3);
        assert_eq!(r1.glyph_range, 1..2);
        assert!(close(r1.scale, 20.0 / 1000.0));
        // 'fi' ligature lives in the fallback font (Latin script).
        assert_eq!(r2.font_id, FontId(2));
        assert_eq!(r2.script.name(), "Latin");
        assert_eq!(r2.byte_range, 3..5);
        assert_eq!(r2.glyph_range, 2..3);
        // Coverage: glyph ranges tile the line exactly.
        let covered: Vec<usize> = line
            .runs
            .iter()
            .flat_map(|r| r.glyph_range.clone())
            .collect();
        assert_eq!(covered, (0..line.glyphs.len()).collect::<Vec<_>>());
    }

    #[test]
    fn glyph_runs_cover_wrapped_lines() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let config = LayoutConfig {
            max_width: Some(60.0),
            ..LayoutConfig::default()
        };
        let result =
            TextLayout::layout(&parser, "hello world again", &TextStyle::new(16.0), &config)
                .unwrap();
        assert!(result.lines.len() > 1);
        for line in &result.lines {
            let covered: Vec<usize> = line
                .runs
                .iter()
                .flat_map(|r| r.glyph_range.clone())
                .collect();
            assert_eq!(covered, (0..line.glyphs.len()).collect::<Vec<_>>());
            for run in &line.runs {
                assert!(run.byte_range.start < run.byte_range.end || line.glyphs.is_empty());
            }
        }
    }

    #[test]
    fn combining_cluster_forms_one_run() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let result = TextLayout::layout(
            &parser,
            "e\u{301}",
            &TextStyle::new(20.0),
            &LayoutConfig::default(),
        )
        .unwrap();
        let line = &result.lines[0];
        assert_eq!(line.runs.len(), 1);
        assert_eq!(line.runs[0].byte_range, 0..3);
        assert_eq!(line.runs[0].glyph_range, 0..line.glyphs.len());
    }

    #[test]
    fn decomposed_diaeresis_uses_composed_glyph_when_mark_missing() {
        // KTE.1B regression (KTE.3D differential gap): Roboto's
        // cmap has no U+0308, so the decomposed form shaped
        // to .notdef. The font-aware policy composes to
        // U+00F6 (gid 715) while keeping the source span.
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let result = TextLayout::layout(
            &parser,
            "o\u{0308}",
            &TextStyle::new(20.0),
            &LayoutConfig::default(),
        )
        .unwrap();
        let line = &result.lines[0];
        assert_eq!(line.glyphs.len(), 1, "composed to a single glyph");
        assert_eq!(line.glyphs[0].id.0, 715);
        assert_eq!(line.glyphs[0].byte_index, 0);
        assert_eq!(line.runs[0].byte_range, 0..3);
    }

    #[test]
    fn precomposed_missing_falls_back_to_decomposed_glyphs() {
        // Roboto lacks U+01F4 in cmap but has G + U+0301:
        // the policy shapes the NFD form and GSUB ccmp then
        // composes it to the glyph the font does contain
        // (gid 1201) — a real glyph, never .notdef, spanning
        // the original scalar.
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let result = TextLayout::layout(
            &parser,
            "\u{01F4}",
            &TextStyle::new(20.0),
            &LayoutConfig::default(),
        )
        .unwrap();
        let glyphs = &result.lines[0].glyphs;
        assert!(
            glyphs.iter().all(|g| g.id.0 != 0),
            "no .notdef glyphs: {glyphs:?}"
        );
        assert_eq!(glyphs[0].byte_index, 0);
        assert_eq!(result.lines[0].runs[0].byte_range, 0..2);
        let ids: Vec<u16> = glyphs.iter().map(|g| g.id.0).collect();
        assert_eq!(ids, vec![1201], "ccmp-composed G + combining acute");
    }

    #[test]
    fn covered_decomposed_input_keeps_existing_shaping() {
        // When the font chain covers the original scalars,
        // shaping is unchanged: e + U+0301 still goes through
        // the existing path (GSUB ccmp composes to gid 703).
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let result = TextLayout::layout(
            &parser,
            "e\u{0301}",
            &TextStyle::new(20.0),
            &LayoutConfig::default(),
        )
        .unwrap();
        let glyphs = &result.lines[0].glyphs;
        assert_eq!(glyphs.len(), 1);
        assert_eq!(glyphs[0].id.0, 703);
        assert_eq!(glyphs[0].byte_index, 0);
        assert_eq!(result.lines[0].runs[0].byte_range, 0..3);
    }

    #[test]
    fn hebrew_run_reverses_visually_in_ltr_paragraph() {
        // KTE.4: logical abc + Hebrew + def renders with the
        // Hebrew run reversed; x stays monotonic visually.
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let result = TextLayout::layout(
            &parser,
            "abc\u{5D0}\u{5D1}def",
            &TextStyle::new(20.0),
            &LayoutConfig::default(),
        )
        .unwrap();
        let glyphs = &result.lines[0].glyphs;
        let bytes: Vec<usize> = glyphs.iter().map(|g| g.byte_index).collect();
        assert_eq!(bytes, vec![0, 1, 2, 5, 3, 7, 8, 9]);
        assert!(glyphs.windows(2).all(|w| w[0].x <= w[1].x));
    }

    #[test]
    fn rtl_paragraph_auto_first_strong() {
        // First strong is Hebrew -> paragraph level 1: Latin
        // reads after (visually left of) the Hebrew letter.
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let result = TextLayout::layout(
            &parser,
            "\u{5D0}abc",
            &TextStyle::new(20.0),
            &LayoutConfig::default(),
        )
        .unwrap();
        let glyphs = &result.lines[0].glyphs;
        let bytes: Vec<usize> = glyphs.iter().map(|g| g.byte_index).collect();
        assert_eq!(bytes, vec![2, 3, 4, 0]);
        assert!(glyphs.windows(2).all(|w| w[0].x <= w[1].x));
    }

    #[test]
    fn digits_keep_ltr_order_in_rtl_paragraph() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let result = TextLayout::layout(
            &parser,
            "\u{5D0}12",
            &TextStyle::new(20.0),
            &LayoutConfig::default(),
        )
        .unwrap();
        let bytes: Vec<usize> = result.lines[0]
            .glyphs
            .iter()
            .map(|g| g.byte_index)
            .collect();
        assert_eq!(bytes, vec![2, 3, 0]);
    }

    #[test]
    fn brackets_mirror_at_odd_level() {
        // L4: under an RLO override the parentheses resolve
        // to R at an odd level and take mirrored glyphs;
        // without the override they keep their own glyphs.
        // (Roboto has no Hebrew/Arabic coverage, so the
        // override carries the RTL context on Latin glyphs.)
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let open = parser.glyph_id('(').unwrap().unwrap().0;
        let close = parser.glyph_id(')').unwrap().unwrap().0;
        let ga = parser.glyph_id('a').unwrap().unwrap().0;
        let gb = parser.glyph_id('b').unwrap().unwrap().0;
        let config = LayoutConfig {
            paragraph_direction: crate::typography::ParagraphDirection::Ltr,
            ..LayoutConfig::default()
        };
        let plain = TextLayout::layout(&parser, "(ab)", &TextStyle::new(20.0), &config).unwrap();
        let ids: Vec<u16> = plain.lines[0].glyphs.iter().map(|g| g.id.0).collect();
        assert_eq!(ids, vec![open, ga, gb, close], "unmirrored at level 0");

        let rtl = TextLayout::layout(
            &parser,
            "\u{202E}(ab)\u{202C}",
            &TextStyle::new(20.0),
            &config,
        )
        .unwrap();
        let glyphs = &rtl.lines[0].glyphs;
        let ids: Vec<u16> = glyphs.iter().map(|g| g.id.0).collect();
        assert_eq!(ids, vec![open, gb, ga, close], "mirrored under RLO");
        let bytes: Vec<usize> = glyphs.iter().map(|g| g.byte_index).collect();
        assert_eq!(bytes, vec![6, 5, 4, 3], "visual order reversed");
    }

    #[test]
    fn explicit_formatting_produces_no_glyphs() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let config = LayoutConfig {
            paragraph_direction: crate::typography::ParagraphDirection::Ltr,
            ..LayoutConfig::default()
        };
        let result = TextLayout::layout(
            &parser,
            "a\u{202B}\u{5D0}\u{202C}b",
            &TextStyle::new(20.0),
            &config,
        )
        .unwrap();
        let glyphs = &result.lines[0].glyphs;
        assert_eq!(glyphs.len(), 3, "a, Hebrew, b only");
        assert_eq!(glyphs[2].byte_index, 9);
        assert!(
            glyphs
                .iter()
                .all(|g| !matches!(g.character, '\u{202B}' | '\u{202C}'))
        );
    }

    #[test]
    fn rtl_paragraph_wraps_and_reorders_each_line() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let config = LayoutConfig {
            max_width: Some(70.0),
            ..LayoutConfig::default()
        };
        let result = TextLayout::layout(
            &parser,
            "\u{5D0}\u{5D1} abc def \u{5D2}\u{5D3} ghi jkl",
            &TextStyle::new(16.0),
            &config,
        )
        .unwrap();
        assert!(result.lines.len() > 1, "wrapped: {}", result.lines.len());
        for line in &result.lines {
            assert!(line.glyphs.windows(2).all(|w| w[0].x <= w[1].x));
        }
    }

    #[test]
    fn start_alignment_is_logical_in_rtl() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let config = LayoutConfig {
            max_width: Some(300.0),
            wrap: TextWrap::None,
            ..LayoutConfig::default()
        };
        let ltr = TextLayout::layout(&parser, "abc", &TextStyle::new(20.0), &config).unwrap();
        assert!(ltr.lines[0].glyphs[0].x < 1.0, "LTR start packs left");
        let rtl =
            TextLayout::layout(&parser, "\u{5D0}abc", &TextStyle::new(20.0), &config).unwrap();
        assert!(
            rtl.lines[0].glyphs[0].x > 100.0,
            "RTL start packs right: {}",
            rtl.lines[0].glyphs[0].x
        );
    }

    #[test]
    #[ignore = "measurement harness: run --release --ignored --nocapture"]
    fn run_struct_sizes() {
        eprintln!(
            "SIZES GlyphRun={} align={} PositionedGlyph={} align={} TextLine={} LayoutResult={}",
            std::mem::size_of::<GlyphRun>(),
            std::mem::align_of::<GlyphRun>(),
            std::mem::size_of::<PositionedGlyph>(),
            std::mem::align_of::<PositionedGlyph>(),
            std::mem::size_of::<TextLine>(),
            std::mem::size_of::<LayoutResult>(),
        );
    }

    #[test]
    fn layout_single_line() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let result = TextLayout::layout(
            &parser,
            "Kairux",
            &TextStyle::new(32.0),
            &LayoutConfig::default(),
        )
        .unwrap();

        assert_eq!(result.line_count(), 1);
        assert_eq!(result.glyph_count(), 6);
        assert!(result.width > 0.0);
        assert!(result.height > 0.0);
    }

    #[test]
    fn missing_glyph_falls_back_to_notdef() {
        // TYP-01 (M00.1): an unmapped scalar (emoji not in
        // Roboto) lays out as glyph 0 (.notdef) instead of
        // erroring the whole layout/frame.
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let result = TextLayout::layout(
            &parser,
            "A\u{1F600}B",
            &TextStyle::new(16.0),
            &LayoutConfig::default(),
        )
        .unwrap();

        assert_eq!(result.glyph_count(), 3);
        let middle = &result.lines[0].glyphs[1];
        assert_eq!(middle.id, GlyphId(0));
        assert_eq!(middle.character, '\u{1F600}');
        assert!(result.width > 0.0);
    }

    #[test]
    fn layout_empty_text() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let result =
            TextLayout::layout(&parser, "", &TextStyle::new(16.0), &LayoutConfig::default())
                .unwrap();

        assert_eq!(result.line_count(), 1);
        assert_eq!(result.glyph_count(), 0);
        assert_eq!(result.width, 0.0);
        assert!(result.is_empty());
    }

    #[test]
    fn explicit_line_breaks() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let result = TextLayout::layout(
            &parser,
            "Kairux\nTypography\nEngine",
            &TextStyle::new(24.0),
            &LayoutConfig::default(),
        )
        .unwrap();

        assert_eq!(result.line_count(), 3);

        assert!(result.lines[1].baseline > result.lines[0].baseline);
    }

    #[test]
    fn windows_line_breaks() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let result = TextLayout::layout(
            &parser,
            "Kairux\r\nEngine",
            &TextStyle::new(24.0),
            &LayoutConfig::default(),
        )
        .unwrap();

        assert_eq!(result.line_count(), 2);
    }

    #[test]
    fn trailing_line_break() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let result = TextLayout::layout(
            &parser,
            "Kairux\n",
            &TextStyle::new(24.0),
            &LayoutConfig::default(),
        )
        .unwrap();

        assert_eq!(result.line_count(), 2);
        assert!(result.lines[1].is_empty());
    }

    #[test]
    fn word_wrapping() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let config = LayoutConfig::new().max_width(150.0).wrap(TextWrap::Word);

        let result = TextLayout::layout(
            &parser,
            "Kairux Native Typography Engine",
            &TextStyle::new(24.0),
            &config,
        )
        .unwrap();

        assert!(result.line_count() > 1);

        for line in &result.lines {
            assert!(line.width <= 150.01);
        }
    }

    #[test]
    fn character_wrapping() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let config = LayoutConfig::new()
            .max_width(50.0)
            .wrap(TextWrap::Character);

        let result = TextLayout::layout(
            &parser,
            "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
            &TextStyle::new(24.0),
            &config,
        )
        .unwrap();

        assert!(result.line_count() > 1);
        assert_eq!(result.glyph_count(), 26);
    }

    #[test]
    fn gsub_ligature_collapses_fi_in_roboto() {
        // M06.5 (TYP-02 subset): Roboto's GSUB `liga` tables
        // contain an fi ligature; shaping must collapse the two
        // code points into one glyph whose advance differs from
        // the f+i sum, keeping the first char's byte index.
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let f_id = parser.glyph_id('f').unwrap().unwrap();
        let result = TextLayout::layout(
            &parser,
            "fi",
            &TextStyle::new(20.0),
            &LayoutConfig::default(),
        )
        .unwrap();
        let glyphs: Vec<_> = result.lines.iter().flat_map(|l| &l.glyphs).collect();
        assert_eq!(
            glyphs.len(),
            1,
            "fi must collapse to one ligature glyph: {glyphs:?}"
        );
        assert_ne!(glyphs[0].id, f_id);
        assert_eq!(glyphs[0].character, 'f');
        assert_eq!(glyphs[0].byte_index, 0);
    }

    #[test]
    fn wrap_breaks_after_hyphen_at_grapheme_boundary() {
        // UAX #14 subset: "well-known" may break after the
        // hyphen when the whole word does not fit.
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let style = TextStyle::new(20.0);
        let hyphen_width = TextLayout::layout(&parser, "well-", &style, &LayoutConfig::default())
            .unwrap()
            .width;
        let config = LayoutConfig::new()
            .max_width(hyphen_width + 0.5)
            .wrap(TextWrap::Word);
        let result = TextLayout::layout(&parser, "well-known fact", &style, &config).unwrap();
        let first_line: String = result.lines[0].glyphs.iter().map(|g| g.character).collect();
        assert_eq!(
            first_line, "well-",
            "first line must end at the hyphen break"
        );
    }

    #[test]
    fn wrap_never_breaks_before_closing_punctuation() {
        // UAX #14 subset: "." stays with its word even when it
        // overflows the nominal width.
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let style = TextStyle::new(20.0);
        let hello_width = TextLayout::layout(&parser, "hello", &style, &LayoutConfig::default())
            .unwrap()
            .width;
        let config = LayoutConfig::new()
            .max_width(hello_width)
            .wrap(TextWrap::Word);
        let result = TextLayout::layout(&parser, "hello.", &style, &config).unwrap();
        assert_eq!(result.lines.len(), 1, "period must not orphan onto line 2");
        let all: String = result
            .lines
            .iter()
            .flat_map(|line| &line.glyphs)
            .map(|g| g.character)
            .collect();
        assert_eq!(all, "hello.");
    }

    #[test]
    fn disable_wrapping() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let config = LayoutConfig::new().max_width(50.0).wrap(TextWrap::None);

        let result = TextLayout::layout(
            &parser,
            "Kairux Typography Engine",
            &TextStyle::new(24.0),
            &config,
        )
        .unwrap();

        assert_eq!(result.line_count(), 1);
        assert!(result.width > 50.0);
    }

    #[test]
    fn center_alignment() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let config = LayoutConfig::new()
            .max_width(500.0)
            .align(TextAlign::Center);

        let result = TextLayout::layout(&parser, "Kairux", &TextStyle::new(32.0), &config).unwrap();

        let line = &result.lines[0];

        let expected = (500.0 - line.width) * 0.5;

        assert!((line.offset_x - expected).abs() < 0.001);
    }

    #[test]
    fn end_alignment() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let config = LayoutConfig::new().max_width(500.0).align(TextAlign::End);

        let result = TextLayout::layout(&parser, "Kairux", &TextStyle::new(32.0), &config).unwrap();

        let line = &result.lines[0];

        assert!((line.offset_x + line.width - 500.0).abs() < 0.001);
    }

    #[test]
    fn kerning_changes_width() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let style = TextStyle::new(48.0);

        let enabled =
            TextLayout::layout(&parser, "AVAV", &style, &LayoutConfig::new().kerning(true))
                .unwrap();

        let disabled =
            TextLayout::layout(&parser, "AVAV", &style, &LayoutConfig::new().kerning(false))
                .unwrap();

        assert!(enabled.width < disabled.width);
    }

    #[test]
    fn letter_spacing_changes_width() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let config = LayoutConfig::new().kerning(false);

        let normal = TextLayout::layout(&parser, "Kairux", &TextStyle::new(24.0), &config).unwrap();

        let spaced = TextLayout::layout(
            &parser,
            "Kairux",
            &TextStyle::new(24.0).letter_spacing(2.0),
            &config,
        )
        .unwrap();

        // Six glyphs produce five spaces.
        assert!((spaced.width - normal.width - 10.0).abs() < 0.001);
    }

    #[test]
    fn density_scaling() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let style = TextStyle::new(24.0);

        let normal =
            TextLayout::layout(&parser, "Kairux", &style, &LayoutConfig::new().density(1.0))
                .unwrap();

        let hidpi =
            TextLayout::layout(&parser, "Kairux", &style, &LayoutConfig::new().density(2.0))
                .unwrap();

        assert!((hidpi.width - normal.width * 2.0).abs() < 0.001);

        assert!((hidpi.logical_width() - normal.logical_width()).abs() < 0.001);
    }

    #[test]
    fn rewrapping_at_the_measured_width_never_adds_lines() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();
        let texts = [
            "Test lab · v0.0.5 · 180 registered demos",
            "several words, and a well-known hyphen, to wrap",
        ];
        for text in texts {
            for size in [10.0, 14.0, 28.0, 41.0] {
                for available in (80..400).step_by(7) {
                    let style = TextStyle::new(size);
                    let config = LayoutConfig::new().max_width(available as f32);
                    let measured = TextLayout::layout(&parser, text, &style, &config).unwrap();
                    let painted = TextLayout::layout(
                        &parser,
                        text,
                        &style,
                        &config.max_width(measured.logical_width().ceil()),
                    )
                    .unwrap();
                    // Overflowing closing punctuation may re-wrap
                    // into fewer lines, which cannot overlap.
                    assert!(
                        painted.line_count() <= measured.line_count(),
                        "{text:?} at {size}px in {available}px"
                    );
                }
            }
        }
    }

    #[test]
    fn custom_line_height() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let result = TextLayout::layout(
            &parser,
            "Kairux\nEngine",
            &TextStyle::new(20.0).line_height(1.5),
            &LayoutConfig::default(),
        )
        .unwrap();

        assert_eq!(result.line_height, 30.0);
        assert_eq!(result.height, 60.0);
    }

    #[test]
    fn layout_accented_characters() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let text = "Diseño y precisión";

        let result = TextLayout::layout(
            &parser,
            text,
            &TextStyle::new(32.0),
            &LayoutConfig::default(),
        )
        .unwrap();

        assert_eq!(result.glyph_count(), text.chars().count(),);
    }

    #[test]
    fn utf8_byte_indices() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let result = TextLayout::layout(
            &parser,
            "año",
            &TextStyle::new(24.0),
            &LayoutConfig::default(),
        )
        .unwrap();

        let glyphs = &result.lines[0].glyphs;

        assert_eq!(glyphs[0].byte_index, 0);
        assert_eq!(glyphs[1].byte_index, 1);
        assert_eq!(glyphs[2].byte_index, 3);
    }

    #[test]
    fn subpixel_positions_are_valid() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let result = TextLayout::layout(
            &parser,
            "Kairux Typography",
            &TextStyle::new(17.0),
            &LayoutConfig::default(),
        )
        .unwrap();

        for line in &result.lines {
            for glyph in &line.glyphs {
                let error_x = (glyph.position.physical_x() - f64::from(glyph.x)).abs();

                let error_y = (glyph.position.physical_y() - f64::from(glyph.y)).abs();

                assert!(error_x <= 0.1251);
                assert!(error_y <= 0.1251);
            }
        }
    }

    #[test]
    fn reject_invalid_configuration() {
        let font = roboto();
        let parser = FontParser::parse(&font).unwrap();

        let style = TextStyle::new(24.0);

        for config in [
            LayoutConfig::new().density(0.0),
            LayoutConfig::new().density(f32::NAN),
            LayoutConfig::new().max_width(-10.0),
            LayoutConfig::new().max_width(f32::INFINITY),
        ] {
            assert!(TextLayout::layout(&parser, "Kairux", &style, &config,).is_err());
        }
    }
}
