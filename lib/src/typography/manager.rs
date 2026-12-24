use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use super::{
    CacheStats, Font, FontFamily, FontId, FontMetrics, FontParseError, FontParser, FontStyle,
    FontWeight, FontWidth, GammaMode, Glyph, GlyphCache, GlyphId, GlyphKey, HintingConfig,
    HintingMode, LayoutConfig, LayoutError, LayoutResult, ParsedFont, RasterConfig, RasterError,
    RasterQuality, Rasterizer, SubpixelOffset, TextLayout, TextStyle,
};

/// Errors of the typographic manager.
#[derive(Debug)]
pub enum FontManagerError {
    Parse(FontParseError),
    Raster(RasterError),
    Layout(LayoutError),
    InvalidConfig,
    FontNotFound,
    FamilyNotFound,
    GlyphNotFound(char),
    InvalidSize,
    IdExhausted,
    /// An operation the active backend cannot execute
    /// (e.g. strict GPU preference with an unsupported
    /// scene). Carries a human-readable reason.
    Unsupported(String),
}

impl fmt::Display for FontManagerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(error) => write!(f, "{error}"),
            Self::Raster(error) => write!(f, "{error}"),
            Self::Layout(error) => write!(f, "{error}"),
            Self::InvalidConfig => write!(f, "Invalid raster configuration"),
            Self::FontNotFound => write!(f, "Font not found"),
            Self::FamilyNotFound => write!(f, "Font family not found"),
            Self::GlyphNotFound(character) => {
                write!(f, "Glyph not found: {character}")
            }
            Self::InvalidSize => write!(f, "Invalid font size"),
            Self::IdExhausted => write!(f, "Font identifiers exhausted"),
            Self::Unsupported(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for FontManagerError {}

impl From<FontParseError> for FontManagerError {
    fn from(error: FontParseError) -> Self {
        Self::Parse(error)
    }
}

impl From<RasterError> for FontManagerError {
    fn from(error: RasterError) -> Self {
        Self::Raster(error)
    }
}

impl From<LayoutError> for FontManagerError {
    fn from(error: LayoutError) -> Self {
        Self::Layout(error)
    }
}

/// Composition result associated with a registered font.
#[derive(Debug, Clone, PartialEq)]
pub struct ManagedLayout {
    pub font_id: FontId,
    /// Shared shaped result (KPA-04A): cache hits hand out an
    /// `Arc` clone instead of deep-cloning every line/glyph,
    /// so measure+backend duplication costs one refcount.
    pub layout: Arc<LayoutResult>,
}

/// Layout-cache value: the exact text is kept only for
/// collision verification (keys carry a hash, KPA-04A).
struct LayoutCacheEntry {
    text: String,
    result: Arc<LayoutResult>,
}

/// Kairux central font manager.
pub struct FontManager {
    fonts: HashMap<FontId, Font>,

    cache: GlyphCache,

    default_family: FontFamily,

    next_id: u64,

    raster_config: RasterConfig,
    hinting_config: HintingConfig,
    gamma_mode: GammaMode,

    /// Parsed-font cache (06B): table directories parsed
    /// once per registered font instead of per glyph/layout.
    parsed_fonts: RefCell<HashMap<FontId, Arc<ParsedFont>>>,

    /// Shaped-layout result cache (06B, KPA-04A): keyed by
    /// (font, text hash, style, config) with text verification
    /// on hit; bounded with incremental oldest-batch eviction.
    layout_cache: RefCell<HashMap<LayoutCacheKey, LayoutCacheEntry>>,
    layout_cache_order: RefCell<VecDeque<LayoutCacheKey>>,

    /// Per-font cmap coverage ranges (KPA-04B), extracted
    /// lazily by selective reads; `None` = extraction failed
    /// (probe via parse+glyph_id instead).
    coverage_cache: RefCell<CoverageCache>,
    /// Whether each font looked at so far has color glyphs.
    color_cache: RefCell<HashMap<FontId, bool>>,

    /// Fallback resolution memo (KPA-04B): (generation,
    /// char+primary+fallbacks -> chosen font). Cleared when
    /// the font generation moves.
    resolution_cache: RefCell<(u64, ResolutionCache)>,
    layout_cache_hits: Cell<u64>,
    layout_cache_misses: Cell<u64>,

    /// Bumped on register/unregister (cache keys elsewhere
    /// include it, e.g. the engine layout cache).
    generation: Cell<u64>,

    /// Ordered cross-font fallback chain (M06.5): fonts tried
    /// per character when the primary font has no glyph.
    fallback_fonts: Vec<FontId>,

    /// Fonts registered by `discover_system_fonts`.
    discovered_fonts: HashSet<FontId>,

    /// User text scale applied by view layout and composition.
    /// `layout` itself takes final styles and never applies it.
    text_scale: f32,
}

/// Exact key for shaped-layout results.
#[derive(Clone, PartialEq, Eq, Hash)]
struct LayoutCacheKey {
    font_id: FontId,
    /// Hash of the exact text (verified against the stored
    /// entry text on hit; avoids a String alloc per lookup).
    text_hash: u64,
    text_len: u32,
    language: Option<[u8; 4]>,
    size_bits: u32,
    weight: u16,
    style: u8,
    width: u8,
    letter_spacing_bits: u32,
    line_height_bits: u64,
    max_width_bits: u64,
    align: u8,
    wrap: u8,
    density_bits: u32,
    kerning: bool,
    fallbacks_hash: u64,
}

/// Per-font cmap coverage cache value (KPA-04B).
type CoverageCache = HashMap<FontId, Option<Arc<Vec<(u32, u32)>>>>;

/// Fallback resolution memo entries (KPA-04B):
/// (char codepoint, primary font, fallbacks hash) -> chosen
/// font (`None` = no font covers the char).
type ResolutionCache = HashMap<(u32, FontId, u64), Option<FontId>>;

/// Layout-cache capacity; overflow evicts the oldest batch
/// (KPA-04A, replacing the former clear-all cliff).
const MAX_LAYOUT_CACHE_ENTRIES: usize = 2048;

fn layout_cache_key(
    font_id: FontId,
    text: &str,
    style: &TextStyle,
    config: &LayoutConfig,
    fallbacks_hash: u64,
) -> LayoutCacheKey {
    use super::{FontStyle as FS, FontWidth as FWi, TextAlign, TextWrap};
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    LayoutCacheKey {
        font_id,
        text_hash: hasher.finish(),
        text_len: u32::try_from(text.len()).unwrap_or(u32::MAX),
        language: style.language,
        size_bits: style.size.to_bits(),
        weight: style.weight.value(),
        style: match style.style {
            FS::Normal => 0,
            FS::Italic => 1,
            FS::Oblique => 2,
        },
        width: match style.width {
            FWi::Condensed => 0,
            FWi::SemiCondensed => 1,
            FWi::Normal => 2,
        },
        letter_spacing_bits: style.letter_spacing.to_bits(),
        line_height_bits: style
            .line_height
            .map(|v| v.to_bits() as u64)
            .unwrap_or(u64::MAX),
        max_width_bits: config
            .max_width
            .map(|v| v.to_bits() as u64)
            .unwrap_or(u64::MAX),
        align: match config.align {
            TextAlign::Start => 0,
            TextAlign::Center => 1,
            TextAlign::End => 2,
        },
        wrap: match config.wrap {
            TextWrap::None => 0,
            TextWrap::Word => 1,
            TextWrap::Character => 2,
        },
        density_bits: config.density.to_bits(),
        kerning: config.kerning,
        fallbacks_hash,
    }
}

/// Bounded font-file collection for discovery (II.9H): follows
/// directory symlinks but never revisits a canonical directory
/// (symlink cycles terminate), and caps both visited dirs and
/// collected files so hostile trees cannot force unbounded
/// traversal work or allocation.
fn collect_font_files(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    use std::collections::HashSet;
    const MAX_VISITED_DIRS: usize = 4096;
    const MAX_FILES: usize = 8192;
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut files: Vec<PathBuf> = Vec::new();
    let mut stack = dirs;
    while let Some(dir) = stack.pop() {
        let canonical = dir.canonicalize().unwrap_or_else(|_| dir.clone());
        if !visited.insert(canonical) {
            continue;
        }
        if visited.len() > MAX_VISITED_DIRS {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if files.len() < MAX_FILES
                && path.extension().is_some_and(|ext| {
                    let ext = ext.to_string_lossy();
                    ["ttf", "ttc", "otf", "otc"]
                        .iter()
                        .any(|known| ext.eq_ignore_ascii_case(known))
                })
            {
                files.push(path);
            }
        }
    }
    files
}

impl FontManager {
    /// Creates a manager with no registered fonts.
    pub fn new() -> Self {
        Self {
            fonts: HashMap::new(),
            cache: GlyphCache::default(),
            default_family: FontFamily::Roboto,
            next_id: 1,
            raster_config: RasterConfig::default(),
            hinting_config: HintingConfig::new(HintingMode::None),
            gamma_mode: GammaMode::default(),
            parsed_fonts: RefCell::new(HashMap::new()),
            layout_cache: RefCell::new(HashMap::new()),
            layout_cache_order: RefCell::new(VecDeque::new()),
            coverage_cache: RefCell::new(HashMap::new()),
            color_cache: RefCell::new(HashMap::new()),
            resolution_cache: RefCell::new((0, HashMap::new())),
            layout_cache_hits: Cell::new(0),
            layout_cache_misses: Cell::new(0),
            generation: Cell::new(0),
            fallback_fonts: Vec::new(),
            discovered_fonts: HashSet::new(),
            text_scale: 1.0,
        }
    }

    /// Creates a manager with the built-in fonts.
    pub fn with_builtin_fonts() -> Result<Self, FontManagerError> {
        let mut manager = Self::new();

        manager.load_builtin_fonts()?;

        Ok(manager)
    }

    /// Registers a font after validating its format.
    pub fn register(&mut self, font: Font) -> Result<FontId, FontManagerError> {
        FontParser::parse(&font)?;
        self.register_unvalidated(font)
    }

    /// Registers without parsing (KPA-09A lazy discovery):
    /// the font is parsed on first actual use via
    /// `parsed_font`, so discovery pays only file I/O. A
    /// malformed face registered this way errors at use time
    /// (fallback resolution skips it; see layout paths).
    pub(crate) fn register_unvalidated(&mut self, font: Font) -> Result<FontId, FontManagerError> {
        // Uniform per-font budget (M06.9D: MAX_FONT_BYTES,
        // the same ceiling discovery applies): oversized
        // faces are rejected here so no registration path
        // (explicit or discovered) can retain unbounded
        // per-font bytes. Already-mapped owned bytes were
        // allocated by the caller; this bounds retention.
        if font.size_bytes() > crate::typography::font::MAX_FONT_BYTES {
            return Err(FontManagerError::Unsupported(
                "font exceeds the maximum font size budget".to_string(),
            ));
        }
        let id = FontId(self.next_id);

        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or(FontManagerError::IdExhausted)?;

        self.fonts.insert(id, font);
        self.generation.set(self.generation.get() + 1);

        Ok(id)
    }

    /// Removes a font and its stored glyphs.
    pub fn unregister(&mut self, id: FontId) -> bool {
        self.fallback_fonts.retain(|candidate| *candidate != id);
        self.discovered_fonts.remove(&id);
        if self.fonts.remove(&id).is_some() {
            self.cache.remove_font(id);
            self.parsed_fonts.borrow_mut().remove(&id);
            self.layout_cache
                .borrow_mut()
                .retain(|key, _| key.font_id != id);
            self.layout_cache_order
                .borrow_mut()
                .retain(|key| key.font_id != id);
            self.coverage_cache.borrow_mut().remove(&id);
            self.color_cache.borrow_mut().remove(&id);
            self.generation.set(self.generation.get() + 1);

            true
        } else {
            false
        }
    }

    /// Returns a registered font.
    pub fn font(&self, id: FontId) -> Option<&Font> {
        self.fonts.get(&id)
    }

    /// Number of registered fonts.
    pub fn len(&self) -> usize {
        self.fonts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.fonts.is_empty()
    }

    /// Returns the default family.
    pub fn default_family(&self) -> &FontFamily {
        &self.default_family
    }

    /// Changes the default family.
    pub fn set_default_family(&mut self, family: FontFamily) -> Result<(), FontManagerError> {
        if !self.has_family(&family) {
            return Err(FontManagerError::FamilyNotFound);
        }

        self.default_family = family;
        // LAY-11c (Phase M03): switching the default family
        // changes fallback resolution, so cached layouts
        // keyed by generation must not be reused.
        self.generation.set(self.generation.get() + 1);

        Ok(())
    }

    /// Checks whether a family is registered.
    pub fn has_family(&self, family: &FontFamily) -> bool {
        self.fonts.values().any(|font| font.family() == family)
    }

    /// Selects the variant closest to the requested style.
    pub fn resolve(&self, family: &FontFamily, style: &TextStyle) -> Option<FontId> {
        self.fonts
            .iter()
            .filter(|(_, font)| font.family() == family)
            .min_by_key(|(id, font)| {
                (
                    Self::style_distance(font.style(), style.style),
                    Self::width_distance(font.width(), style.width),
                    font.weight().value().abs_diff(style.weight.value()),
                    id.0,
                )
            })
            .map(|(id, _)| *id)
    }

    fn style_distance(current: FontStyle, requested: FontStyle) -> u8 {
        match (current, requested) {
            (a, b) if a == b => 0,

            (FontStyle::Italic, FontStyle::Oblique) | (FontStyle::Oblique, FontStyle::Italic) => 1,

            _ => 2,
        }
    }

    fn width_distance(current: FontWidth, requested: FontWidth) -> u8 {
        fn value(width: FontWidth) -> u8 {
            match width {
                FontWidth::Condensed => 0,
                FontWidth::SemiCondensed => 1,
                FontWidth::Normal => 2,
            }
        }

        value(current).abs_diff(value(requested))
    }

    /// Selects a font falling back to the default
    /// family.
    pub fn resolve_with_fallback(&self, family: &FontFamily, style: &TextStyle) -> Option<FontId> {
        self.resolve(family, style)
            .or_else(|| self.resolve(&self.default_family, style))
    }

    /// Adds a registered font to the ordered fallback chain
    /// consulted per character when the primary font has no
    /// glyph (M06.5). Layouts are re-keyed immediately.
    pub fn register_fallback(&mut self, font_id: FontId) -> Result<(), FontManagerError> {
        if !self.fonts.contains_key(&font_id) {
            return Err(FontManagerError::FontNotFound);
        }
        if !self.fallback_fonts.contains(&font_id) {
            self.fallback_fonts.push(font_id);
            self.layout_cache.borrow_mut().clear();
            self.layout_cache_order.borrow_mut().clear();
            self.generation.set(self.generation.get() + 1);
        }
        Ok(())
    }

    /// The ordered fallback chain (primary fonts are not
    /// included; resolution decides those per layout).
    pub fn fallback_fonts(&self) -> &[FontId] {
        &self.fallback_fonts
    }

    fn fallbacks_hash(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for id in &self.fallback_fonts {
            hash ^= id.0.wrapping_mul(0x100_0000_01b3);
            hash = hash.wrapping_mul(0x100_0000_01b3);
        }
        hash
    }

    /// Discovers system TrueType and OpenType fonts in the platform font
    /// directories and registers up to 512 of them (sorted by
    /// path) as the fallback chain. Registration is
    /// path-only (KPA-09A/KPA-04B): bytes load, coverage is
    /// extracted and faces parse lazily on first fallback
    /// use; unparseable faces are skipped at probe time.
    /// Only `glyf` and CFF fonts the builtin parser accepts
    /// are usable; nothing is redistributed — fonts stay on the
    /// user's system. Returns how many were registered.
    pub fn discover_system_fonts(&mut self) -> Result<usize, FontManagerError> {
        use std::path::PathBuf;
        let mut dirs: Vec<PathBuf> = Vec::new();
        #[cfg(target_os = "android")]
        dirs.push(PathBuf::from("/system/fonts"));
        #[cfg(target_os = "linux")]
        {
            dirs.push(PathBuf::from("/usr/share/fonts"));
            if let Some(home) = std::env::var_os("HOME") {
                let home = PathBuf::from(home);
                dirs.push(home.join(".fonts"));
                dirs.push(home.join(".local/share/fonts"));
            }
        }
        #[cfg(target_os = "macos")]
        {
            dirs.push(PathBuf::from("/System/Library/Fonts"));
            if let Some(home) = std::env::var_os("HOME") {
                dirs.push(PathBuf::from(home).join("Library/Fonts"));
            }
        }
        #[cfg(windows)]
        if let Some(root) = std::env::var_os("SystemRoot") {
            dirs.push(PathBuf::from(root).join("Fonts"));
        }
        let mut files = collect_font_files(dirs);
        // Prefer regular faces before the registration cap is reached:
        // large system families can have dozens of weights per script.
        files.sort_by_cached_key(|path| {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            let regular = name.ends_with("-Regular") || !name.contains('-');
            (!regular, path.clone())
        });
        // Filesystem sizes bound registration memory: skip
        // oversized files, including collections above the byte budget.
        const MAX_DISCOVERED_BYTES: u64 = crate::typography::font::MAX_FONT_BYTES as u64;
        // KPA-09A/KPA-04B: registration is path-only (no
        // reads, no parsing). The cap counts registered
        // paths; with coverage-gated lazy resolution the
        // first missing-glyph layout only reads cmaps of
        // probed faces (cached afterwards), so a generous
        // cap no longer implies eager loads. 512 leaves room
        // for desktops with large font collections and for the
        // full Android /system/fonts set (about 260 faces).
        const MAX_DISCOVERED_FONTS: usize = 512;
        let mut registered = 0usize;
        for path in files {
            if registered >= MAX_DISCOVERED_FONTS {
                break;
            }
            let Ok(metadata) = std::fs::metadata(&path) else {
                continue;
            };
            if metadata.len() > MAX_DISCOVERED_BYTES {
                continue;
            }
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            let collection = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("ttc") || e.eq_ignore_ascii_case("otc"));
            let base = Font::from_path(
                FontFamily::custom(stem.clone()),
                path.clone(),
                metadata.len() as usize,
            );
            let count = if collection {
                base.face_count().min(MAX_DISCOVERED_FONTS as u32)
            } else {
                1
            };
            for index in 0..count {
                if registered >= MAX_DISCOVERED_FONTS {
                    break;
                }
                let font = if index == 0 {
                    base.clone()
                } else {
                    base.clone()
                        .with_family(FontFamily::custom(format!("{stem}#{index}")))
                        .with_face_index(index)
                };
                if let Ok(id) = self.register_unvalidated(font) {
                    self.discovered_fonts.insert(id);
                    let _ = self.register_fallback(id);
                    registered += 1;
                }
            }
        }
        Ok(registered)
    }

    /// Returns the general metrics of a font.
    pub fn metrics(&self, id: FontId) -> Result<FontMetrics, FontManagerError> {
        let font = self.font(id).ok_or(FontManagerError::FontNotFound)?;

        let parser = FontParser::parse(font)?;

        Ok(*parser.metrics())
    }

    /// Returns the identifier of a Unicode character.
    pub fn glyph_id(
        &self,
        font_id: FontId,
        character: char,
    ) -> Result<Option<GlyphId>, FontManagerError> {
        let parsed = self.parsed_font(font_id)?;
        let parser = FontParser::from_parsed(&parsed);

        Ok(parser.glyph_id(character)?)
    }

    /// Returns a glyph from the cache or rasterizes it.
    ///
    /// `size` corresponds to the physical size in pixels.
    pub fn glyph(
        &mut self,
        font_id: FontId,
        glyph_id: GlyphId,
        size: f32,
    ) -> Result<Glyph, FontManagerError> {
        self.glyph_at(font_id, glyph_id, size, SubpixelOffset::ZERO)
    }

    /// Returns a glyph with the current configuration and screen phase.
    pub fn glyph_at(
        &mut self,
        font_id: FontId,
        glyph_id: GlyphId,
        size: f32,
        offset: SubpixelOffset,
    ) -> Result<Glyph, FontManagerError> {
        let config = self.raster_config;
        let hinting = self.hinting_config;
        Ok(self
            .glyph_ref_with_config(font_id, glyph_id, size, &config, offset, &hinting)?
            .into_owned())
    }

    /// Rasterizes and stores an independent variant of the glyph.
    pub fn glyph_with_config(
        &mut self,
        font_id: FontId,
        glyph_id: GlyphId,
        size: f32,
        config: &RasterConfig,
        offset: SubpixelOffset,
        hinting: &HintingConfig,
    ) -> Result<Glyph, FontManagerError> {
        Ok(self
            .glyph_ref_with_config(font_id, glyph_id, size, config, offset, hinting)?
            .into_owned())
    }

    /// Borrowed glyph access for backend hot paths
    /// (KPA-04A): cache hits return the cached payload by
    /// reference (no coverage clone); misses rasterize once
    /// and insert by move. Glyphs too large for the cache come
    /// back owned. The raster is identical to `glyph_at`.
    // Used by the engine backends; the isolated typography
    // test crate compiles this module without them.
    #[allow(dead_code)]
    pub(crate) fn glyph_ref_at(
        &mut self,
        font_id: FontId,
        glyph_id: GlyphId,
        size: f32,
        offset: SubpixelOffset,
    ) -> Result<std::borrow::Cow<'_, Glyph>, FontManagerError> {
        let config = self.raster_config;
        let hinting = self.hinting_config;
        self.glyph_ref_with_config(font_id, glyph_id, size, &config, offset, &hinting)
    }

    fn glyph_ref_with_config(
        &mut self,
        font_id: FontId,
        glyph_id: GlyphId,
        size: f32,
        config: &RasterConfig,
        offset: SubpixelOffset,
        hinting: &HintingConfig,
    ) -> Result<std::borrow::Cow<'_, Glyph>, FontManagerError> {
        if !size.is_finite() || size <= 0.0 || size > 4096.0 {
            return Err(FontManagerError::InvalidSize);
        }
        if !hinting.is_valid() {
            return Err(FontManagerError::InvalidConfig);
        }
        if !self.fonts.contains_key(&font_id) {
            return Err(FontManagerError::FontNotFound);
        }
        let key = GlyphKey::with_config(font_id, glyph_id, size, config, offset, hinting)
            .ok_or(FontManagerError::InvalidConfig)?;

        if self.cache.peek(&key).is_some() {
            // Hit path (peek proved presence; nothing mutates
            // the cache between the check and this borrow).
            return Ok(self.glyph_hit_ref(&key));
        }
        self.cache.note_miss();

        let parsed = self.parsed_font(font_id)?;
        let parser = FontParser::from_parsed(&parsed);
        let glyph =
            Rasterizer::rasterize_with_config(&parser, glyph_id, size, config, offset, hinting)?;
        match self.cache.insert_ref(key, glyph) {
            Ok(stored) => Ok(std::borrow::Cow::Borrowed(stored)),
            Err(glyph) => Ok(std::borrow::Cow::Owned(glyph)),
        }
    }

    /// Borrowed cache-hit glyph (split out so the returned
    /// reference is the helper's final expression; see the
    /// peek-then-borrow pattern in `glyph_ref_with_config`).
    fn glyph_hit_ref(&mut self, key: &GlyphKey) -> std::borrow::Cow<'_, Glyph> {
        match self.cache.get_ref(key) {
            Some(glyph) => std::borrow::Cow::Borrowed(glyph),
            None => unreachable!("peeked present in glyph_ref_with_config"),
        }
    }

    /// Returns a glyph from a Unicode character.
    pub fn glyph_for_char(
        &mut self,
        font_id: FontId,
        character: char,
        size: f32,
    ) -> Result<Glyph, FontManagerError> {
        // Same .notdef policy as text layout (TYP-01):
        // unmapped characters render glyph 0 instead of
        // failing the caller.
        let id = self
            .glyph_id(font_id, character)?
            .unwrap_or(crate::typography::GlyphId(0));

        self.glyph(font_id, id, size)
    }

    /// Returns a character with subpixel phase.
    pub fn glyph_for_char_at(
        &mut self,
        font_id: FontId,
        character: char,
        size: f32,
        offset: SubpixelOffset,
    ) -> Result<Glyph, FontManagerError> {
        let id = self
            .glyph_id(font_id, character)?
            .unwrap_or(crate::typography::GlyphId(0));
        self.glyph_at(font_id, id, size, offset)
    }

    /// Default configuration for new glyph requests.
    pub fn raster_config(&self) -> RasterConfig {
        self.raster_config
    }

    pub fn set_raster_config(&mut self, config: RasterConfig) {
        self.raster_config = config;
    }

    pub fn set_quality(&mut self, quality: RasterQuality) {
        self.raster_config.set_quality(quality);
    }

    pub fn hinting_config(&self) -> HintingConfig {
        self.hinting_config
    }

    pub fn set_hinting_config(&mut self, config: HintingConfig) -> Result<(), FontManagerError> {
        if !config.is_valid() {
            return Err(FontManagerError::InvalidConfig);
        }
        self.hinting_config = config;
        Ok(())
    }

    /// Gamma belongs to the compositor, not to the glyph key.
    pub fn gamma_mode(&self) -> GammaMode {
        self.gamma_mode
    }

    pub fn set_gamma_mode(&mut self, mode: GammaMode) {
        self.gamma_mode = mode;
    }

    /// Composes text without rasterizing or modifying the cache.
    /// Cached parsed font for `font_id` (06B): parses the
    /// table directory once per registered font.
    fn parsed_font(&self, font_id: FontId) -> Result<Arc<ParsedFont>, FontManagerError> {
        if let Some(parsed) = self.parsed_fonts.borrow().get(&font_id) {
            return Ok(parsed.clone());
        }
        let font = self.font(font_id).ok_or(FontManagerError::FontNotFound)?;
        let parsed = ParsedFont::parse(font)?;
        self.parsed_fonts
            .borrow_mut()
            .insert(font_id, parsed.clone());
        Ok(parsed)
    }

    /// Registration generation (bumps on register/unregister);
    /// external caches key on it.
    pub fn generation(&self) -> u64 {
        self.generation.get()
    }

    // The typography test binary includes this module without the engine.
    #[allow(dead_code)]
    pub(crate) fn text_scale(&self) -> f32 {
        self.text_scale
    }

    /// Bumps the generation: engine caches hold results measured
    /// at the previous scale.
    // The typography test binary includes this module without the engine.
    #[allow(dead_code)]
    pub(crate) fn set_text_scale(&mut self, scale: f32) {
        self.text_scale = scale;
        self.generation.set(self.generation.get() + 1);
    }

    /// Layout-result cache counters (hits, misses, entries).
    pub fn layout_cache_stats(&self) -> (u64, u64, usize) {
        (
            self.layout_cache_hits.get(),
            self.layout_cache_misses.get(),
            self.layout_cache.borrow().len(),
        )
    }

    pub fn layout(
        &self,
        family: &FontFamily,
        text: &str,
        style: &TextStyle,
        config: &LayoutConfig,
    ) -> Result<ManagedLayout, FontManagerError> {
        let font_id = self
            .resolve_with_fallback(family, style)
            .ok_or(FontManagerError::FamilyNotFound)?;
        self.layout_with_font(font_id, text, style, config)
    }

    pub fn layout_with_font(
        &self,
        font_id: FontId,
        text: &str,
        style: &TextStyle,
        config: &LayoutConfig,
    ) -> Result<ManagedLayout, FontManagerError> {
        if !self.fonts.contains_key(&font_id) {
            return Err(FontManagerError::FontNotFound);
        }
        let key = layout_cache_key(font_id, text, style, config, self.fallbacks_hash());
        if let Some(cached) = self.layout_cache.borrow().get(&key)
            && cached.text == text
        {
            self.layout_cache_hits.set(self.layout_cache_hits.get() + 1);
            return Ok(ManagedLayout {
                font_id,
                layout: cached.result.clone(),
            });
        }
        // Hash collision with a different text falls through
        // to miss handling (the entry is replaced below).
        self.layout_cache_misses
            .set(self.layout_cache_misses.get() + 1);
        let parsed = self.parsed_font(font_id)?;
        let parser = FontParser::from_parsed(&parsed);
        // Truly lazy fallback resolution (KPA-04B): fallback
        // faces parse only when a character actually misses
        // the primary font (and passes the cmap coverage
        // gate); resolution results memoize per generation.
        let chain: Vec<FontId> = self
            .fallback_fonts
            .iter()
            .copied()
            .filter(|candidate| *candidate != font_id)
            .collect();
        let fallbacks_hash = self.fallbacks_hash();
        // Characters outside emoji leave color fonts for last.
        let secondary = |candidate: FontId, ch: char| {
            self.is_partial_han_font(candidate, ch) || self.is_color_font(candidate)
        };
        let mut covers = |candidate: FontId, ch: char| {
            self.coverage_contains(candidate, ch)
                && !(secondary(candidate, ch)
                    && chain
                        .iter()
                        .any(|&other| self.coverage_contains(other, ch) && !secondary(other, ch)))
        };
        let mut color_font = |cluster: &str| {
            chain.iter().copied().find(|&candidate| {
                self.is_color_font(candidate)
                    && cluster
                        .chars()
                        .all(|ch| ch == '\u{FE0F}' || self.coverage_contains(candidate, ch))
            })
        };
        let mut parse = |candidate: FontId| self.parsed_font(candidate).ok();
        let mut cached_resolution = |ch: char| self.cached_resolution(font_id, fallbacks_hash, ch);
        let mut store_resolution = |ch: char, choice: Option<FontId>| {
            self.store_resolution(font_id, fallbacks_hash, ch, choice);
        };
        let layout = TextLayout::layout_resolved(
            font_id,
            &parser,
            &chain,
            &mut covers,
            &mut parse,
            &mut cached_resolution,
            &mut store_resolution,
            &mut color_font,
            text,
            style,
            config,
        )?;
        let shared = Arc::new(layout);
        {
            let mut cache = self.layout_cache.borrow_mut();
            let mut order = self.layout_cache_order.borrow_mut();
            // Incremental eviction (KPA-04A): drop the oldest
            // batch instead of clearing everything at the cap.
            if cache.len() >= MAX_LAYOUT_CACHE_ENTRIES {
                let mut evicted = 0usize;
                while evicted < 256 {
                    match order.pop_front() {
                        Some(oldest) => {
                            cache.remove(&oldest);
                            evicted += 1;
                        }
                        None => break,
                    }
                }
            }
            let is_new = !cache.contains_key(&key);
            cache.insert(
                key.clone(),
                LayoutCacheEntry {
                    text: text.to_string(),
                    result: shared.clone(),
                },
            );
            if is_new {
                order.push_back(key);
            }
        }
        Ok(ManagedLayout {
            font_id,
            layout: shared,
        })
    }

    /// Whether `font_id`'s cmap may cover `character`
    /// (KPA-04B coverage gate): ranges are extracted lazily
    /// via selective reads and cached; extraction failure
    /// answers conservatively `true` (probe via parse).
    fn coverage_contains(&self, font_id: FontId, character: char) -> bool {
        match self.coverage_ranges(font_id) {
            None => true,
            Some(ranges) => {
                let code = character as u32;
                let idx = ranges.partition_point(|&(start, _)| start <= code);
                idx > 0 && ranges[idx - 1].1 >= code
            }
        }
    }

    /// Whether a font has color glyphs, from its table directory.
    fn is_color_font(&self, font_id: FontId) -> bool {
        if let Some(&color) = self.color_cache.borrow().get(&font_id) {
            return color;
        }
        let color = self
            .fonts
            .get(&font_id)
            .is_some_and(crate::typography::parser::is_color_font);
        self.color_cache.borrow_mut().insert(font_id, color);
        color
    }

    /// Whether `character` is a Han ideograph and `font_id` a
    /// system font with only a handful of them. Phones ship
    /// decorative subsets (clock faces, weekday names); using
    /// one for a single character mixes designs inside a
    /// word. Fonts registered by the app are never demoted.
    fn is_partial_han_font(&self, font_id: FontId, character: char) -> bool {
        const HAN: std::ops::RangeInclusive<u32> = 0x4E00..=0x9FFF;
        /// Below the smallest set used for running text
        /// (2,136 Japanese jōyō kanji).
        const MIN_IDEOGRAPHS: u32 = 2000;
        if !HAN.contains(&(character as u32)) || !self.discovered_fonts.contains(&font_id) {
            return false;
        }
        self.coverage_ranges(font_id).is_some_and(|ranges| {
            let ideographs: u32 = ranges
                .iter()
                .map(|&(start, end)| {
                    let (start, end) = (start.max(*HAN.start()), end.min(*HAN.end()));
                    (end + 1).saturating_sub(start)
                })
                .sum();
            ideographs < MIN_IDEOGRAPHS
        })
    }

    /// Cached cmap ranges of a font; `None` if unreadable.
    fn coverage_ranges(&self, font_id: FontId) -> Option<Arc<Vec<(u32, u32)>>> {
        let cached = self.coverage_cache.borrow().get(&font_id).cloned();
        match cached {
            Some(ranges) => ranges,
            None => {
                let extracted = self
                    .fonts
                    .get(&font_id)
                    .and_then(crate::typography::parser::cmap_coverage_ranges);
                self.coverage_cache
                    .borrow_mut()
                    .insert(font_id, extracted.clone());
                extracted
            }
        }
    }

    fn cached_resolution(
        &self,
        primary: FontId,
        fallbacks_hash: u64,
        character: char,
    ) -> Option<Option<FontId>> {
        let generation = self.generation.get();
        let mut slot = self.resolution_cache.borrow_mut();
        if slot.0 != generation {
            slot.0 = generation;
            slot.1.clear();
        }
        slot.1
            .get(&(character as u32, primary, fallbacks_hash))
            .copied()
    }

    fn store_resolution(
        &self,
        primary: FontId,
        fallbacks_hash: u64,
        character: char,
        choice: Option<FontId>,
    ) {
        let generation = self.generation.get();
        let mut slot = self.resolution_cache.borrow_mut();
        if slot.0 != generation {
            slot.0 = generation;
            slot.1.clear();
        }
        if slot.1.len() >= 8192 {
            slot.1.clear();
        }
        slot.1
            .insert((character as u32, primary, fallbacks_hash), choice);
    }

    /// Cache statistics (glyph cache + GSUB program
    /// retained bytes accounted separately, KTE.3B-H).
    pub fn cache_stats(&self) -> CacheStats {
        let mut stats = self.cache.stats();
        stats.gsub_bytes = self
            .parsed_fonts
            .borrow()
            .values()
            .map(|p| p.gsub_retained_bytes())
            .sum();
        stats.gpos_bytes = self
            .parsed_fonts
            .borrow()
            .values()
            .map(|p| p.gpos_retained_bytes())
            .sum();
        stats
    }

    /// Modifies the cache budget.
    pub fn set_cache_limit(&mut self, bytes: usize) {
        self.cache.set_max_bytes(bytes);
    }

    /// Releases the rasterized glyphs.
    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }

    /// Resets the cache statistics.
    pub fn reset_cache_stats(&mut self) {
        self.cache.reset_stats();
    }

    /// Registers the initial Roboto variants.
    fn load_builtin_fonts(&mut self) -> Result<(), FontManagerError> {
        let regular = Font::new(
            FontFamily::Roboto,
            include_bytes!("../../assets/fonts/Roboto/static/Roboto-Regular.ttf").as_slice(),
        );

        let medium = Font::new(
            FontFamily::Roboto,
            include_bytes!("../../assets/fonts/Roboto/static/Roboto-Medium.ttf").as_slice(),
        )
        .with_weight(FontWeight::Medium);

        let bold = Font::new(
            FontFamily::Roboto,
            include_bytes!("../../assets/fonts/Roboto/static/Roboto-Bold.ttf").as_slice(),
        )
        .with_weight(FontWeight::Bold);

        let italic = Font::new(
            FontFamily::Roboto,
            include_bytes!("../../assets/fonts/Roboto/static/Roboto-Italic.ttf").as_slice(),
        )
        .with_style(FontStyle::Italic);

        let bold_italic = Font::new(
            FontFamily::Roboto,
            include_bytes!("../../assets/fonts/Roboto/static/Roboto-BoldItalic.ttf").as_slice(),
        )
        .with_weight(FontWeight::Bold)
        .with_style(FontStyle::Italic);

        self.register(regular)?;
        self.register(medium)?;
        self.register(bold)?;
        self.register(italic)?;
        self.register(bold_italic)?;

        Ok(())
    }
}

impl Default for FontManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_rejects_oversized_font() {
        // M06.9D: the uniform per-font budget applies at
        // registration (sparse path-backed face, no bytes
        // read): registration fails cleanly.
        use std::io::{Seek, SeekFrom, Write};
        let path = std::env::temp_dir().join(format!(
            "kairux-manager-oversized-{}-{}.ttf",
            std::process::id(),
            "budget"
        ));
        {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&path)
                .expect("create sparse font");
            file.seek(SeekFrom::Start(
                crate::typography::font::MAX_FONT_BYTES as u64,
            ))
            .expect("seek sparse end");
            file.write_all(&[1]).expect("write sparse end");
        }
        let mut manager = FontManager::with_builtin_fonts().unwrap();
        let font = Font::from_path(
            FontFamily::Roboto,
            path.clone(),
            crate::typography::font::MAX_FONT_BYTES + 1,
        );
        assert!(manager.register_unvalidated(font).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn localized_romanian_uses_distinct_programs_and_layouts() {
        let manager = FontManager::with_builtin_fonts().unwrap();
        let shape = |language| {
            let style = TextStyle {
                language,
                style: super::super::FontStyle::Italic,
                ..TextStyle::default()
            };
            manager
                .layout(
                    &FontFamily::Roboto,
                    "ŞşŢţ",
                    &style,
                    &LayoutConfig::default(),
                )
                .unwrap()
                .layout
        };
        let default = shape(None);
        let romanian = shape(Some(*b"ROM "));
        let ids = |layout: &LayoutResult| {
            layout.lines[0]
                .glyphs
                .iter()
                .map(|g| g.id)
                .collect::<Vec<_>>()
        };
        assert_ne!(ids(&default), ids(&romanian));
        assert!(Arc::ptr_eq(&default, &shape(None)));
        assert_eq!(ids(&default), ids(&shape(Some(*b"ZZZ "))));
    }

    #[test]
    fn load_builtin_fonts() {
        let manager = FontManager::with_builtin_fonts().unwrap();

        assert_eq!(manager.len(), 5);

        assert!(manager.has_family(&FontFamily::Roboto));
    }

    #[test]
    fn resolve_bold_font() {
        let manager = FontManager::with_builtin_fonts().unwrap();

        let style = TextStyle::new(24.0).weight(FontWeight::Bold);

        let id = manager.resolve(&FontFamily::Roboto, &style).unwrap();

        let font = manager.font(id).unwrap();

        assert_eq!(font.weight(), FontWeight::Bold);
    }

    #[test]
    fn fallback_font_supplies_missing_glyphs() {
        // TYP-01 completion (M06.5): a character the primary
        // font cannot map resolves through the fallback chain
        // instead of rendering .notdef. Skips gracefully on
        // machines without discoverable system fonts (or where
        // the primary already covers the probe character).
        let mut manager = FontManager::with_builtin_fonts().unwrap();
        let style = TextStyle::new(20.0);
        let primary = manager.resolve(&FontFamily::Roboto, &style).unwrap();
        if manager.glyph_id(primary, '\u{2713}').unwrap().is_some() {
            return;
        }
        let discovered = manager.discover_system_fonts().unwrap();
        if discovered == 0 {
            return;
        }
        let managed = manager
            .layout(
                &FontFamily::Roboto,
                "OK \u{2713}",
                &style,
                &LayoutConfig::default(),
            )
            .unwrap();
        let check = managed
            .layout
            .lines
            .iter()
            .flat_map(|line| &line.glyphs)
            .find(|glyph| glyph.character == '\u{2713}')
            .expect("check mark glyph must be laid out");
        assert_ne!(
            check.id.0, 0,
            "fallback must supply a real glyph, not .notdef"
        );
        assert_ne!(
            check.font_id, primary,
            "glyph must come from a fallback font"
        );
        assert_ne!(check.font_id, FontId(0));
    }

    #[test]
    fn rasterize_and_cache_glyph() {
        let mut manager = FontManager::with_builtin_fonts().unwrap();

        let style = TextStyle::new(24.0);

        let id = manager.resolve(&FontFamily::Roboto, &style).unwrap();

        let first = manager.glyph_for_char(id, 'A', 24.0).unwrap();

        let second = manager.glyph_for_char(id, 'A', 24.0).unwrap();

        assert_eq!(first.coverage(), second.coverage(),);

        assert_eq!(manager.cache_stats().hits, 1);
        assert_eq!(manager.cache_stats().misses, 1);
    }

    #[test]
    fn unregister_font() {
        let mut manager = FontManager::with_builtin_fonts().unwrap();

        let id = manager
            .resolve(&FontFamily::Roboto, &TextStyle::default())
            .unwrap();

        manager.glyph_for_char(id, 'A', 24.0).unwrap();

        assert!(manager.unregister(id));

        assert!(manager.font(id).is_none());
        assert_eq!(manager.cache_stats().entries, 0);
    }

    #[test]
    fn resolve_fallback_family() {
        let manager = FontManager::with_builtin_fonts().unwrap();

        let family = FontFamily::custom("Unknown");

        let id = manager
            .resolve_with_fallback(&family, &TextStyle::default())
            .unwrap();

        let font = manager.font(id).unwrap();

        assert_eq!(font.family(), &FontFamily::Roboto,);
    }

    #[test]
    fn fallback_faces_parse_lazily_on_demand() {
        // KPA-04B: text fully covered by the primary font must
        // not parse any fallback face (the pre-KPA-04B code
        // pre-parsed the whole chain on every first layout).
        let mut manager = FontManager::with_builtin_fonts().unwrap();
        let style = TextStyle::new(16.0);
        let primary = regular_id(&manager);
        let bold = manager
            .resolve_with_fallback(
                &FontFamily::Roboto,
                &TextStyle::new(16.0).weight(FontWeight::Bold),
            )
            .unwrap();
        if bold != primary {
            manager.register_fallback(bold).unwrap();
        }
        let parsed_before = manager.parsed_fonts.borrow().len();
        let _ = manager
            .layout(
                &FontFamily::Roboto,
                "covered entirely by the primary font",
                &style,
                &LayoutConfig::default(),
            )
            .unwrap();
        let parsed_after = manager.parsed_fonts.borrow().len();
        assert_eq!(
            parsed_after,
            parsed_before + 1,
            "ASCII layout parses only the primary face, no fallbacks"
        );
    }

    /// Replaces the font's cmap with one format-12 group that
    /// maps `start..=end` to glyphs from 1.
    fn with_han_range(font: &[u8], start: u32, end: u32) -> Vec<u8> {
        let mut data = font.to_vec();
        let offset = data.len() as u32;
        data.extend([0, 0, 0, 1, 0, 3, 0, 10, 0, 0, 0, 12]);
        data.extend([0, 12, 0, 0]);
        for value in [28, 0, 1, start, end, 1] {
            data.extend(value.to_be_bytes());
        }
        let length = data.len() as u32 - offset;
        let record = (0..)
            .map(|table| 12 + table * 16)
            .find(|&at| &data[at..at + 4] == b"cmap")
            .unwrap();
        data[record + 8..record + 12].copy_from_slice(&offset.to_be_bytes());
        data[record + 12..record + 16].copy_from_slice(&length.to_be_bytes());
        data
    }

    #[test]
    fn system_fonts_with_few_ideographs_yield_to_complete_ones() {
        let seed = include_bytes!("../../../tests/fixtures/fonts/NotoSansCJKkr-Subset.otf");
        let mut manager = FontManager::with_builtin_fonts().unwrap();
        let add = |manager: &mut FontManager, start, end| {
            let data = with_han_range(seed, start, end);
            let font = Font::new(FontFamily::custom("Han"), data.as_slice());
            let id = manager.register(font).unwrap();
            manager.register_fallback(id).unwrap();
            id
        };
        let decorative = add(&mut manager, 0x4DFF, 0x4E08);
        let complete = add(&mut manager, 0x4E00, 0x9FFF);
        manager.discovered_fonts.extend([decorative, complete]);
        let chosen = |manager: &FontManager, character: char| {
            let style = TextStyle::default();
            let text = character.to_string();
            manager
                .layout(&FontFamily::Roboto, &text, &style, &LayoutConfig::new())
                .unwrap()
                .layout
                .lines[0]
                .glyphs[0]
                .font_id
        };
        assert_eq!(chosen(&manager, '\u{4E00}'), complete);
        // Outside the ideograph block the order is unchanged.
        assert_eq!(chosen(&manager, '\u{4DFF}'), decorative);
        // Without a complete font the subset is still used.
        manager.unregister(complete);
        assert_eq!(chosen(&manager, '\u{4E00}'), decorative);
        // A subset registered by the app keeps its priority.
        let complete = add(&mut manager, 0x4E00, 0x9FFF);
        manager.discovered_fonts.clear();
        manager.discovered_fonts.insert(complete);
        assert_eq!(chosen(&manager, '\u{4E00}'), decorative);
    }

    #[test]
    fn resolution_cache_invalidated_by_generation_change() {
        // KPA-04B: negative/positive resolutions memoize per
        // font generation; registering a fallback bumps the
        // generation and must drop stale entries.
        let mut manager = FontManager::with_builtin_fonts().unwrap();
        let primary = regular_id(&manager);
        let hash = manager.fallbacks_hash();
        manager.store_resolution(primary, hash, '\u{10FFFF}', None);
        assert_eq!(
            manager.cached_resolution(primary, hash, '\u{10FFFF}'),
            Some(None)
        );
        let other = manager
            .resolve_with_fallback(
                &FontFamily::Roboto,
                &TextStyle::new(16.0).weight(FontWeight::Bold),
            )
            .unwrap();
        manager.register_fallback(other).unwrap();
        assert_eq!(
            manager.cached_resolution(primary, manager.fallbacks_hash(), '\u{10FFFF}'),
            None,
            "generation bump must clear memoized resolutions"
        );
    }

    fn regular_id(manager: &FontManager) -> FontId {
        manager
            .resolve(&FontFamily::Roboto, &TextStyle::default())
            .unwrap()
    }

    #[test]
    fn default_raster_configuration() {
        let manager = FontManager::new();
        assert_eq!(manager.raster_config().quality(), RasterQuality::High);
        assert_eq!(manager.hinting_config().mode, HintingMode::None);
    }

    #[test]
    fn quality_variants_are_cached() {
        let mut manager = FontManager::with_builtin_fonts().unwrap();
        let id = regular_id(&manager);
        manager.glyph_for_char(id, 'A', 16.0).unwrap();
        manager.set_quality(RasterQuality::Ultra);
        manager.glyph_for_char(id, 'A', 16.0).unwrap();
        manager.set_quality(RasterQuality::High);
        manager.glyph_for_char(id, 'A', 16.0).unwrap();
        assert_eq!(manager.cache_stats().entries, 2);
        assert_eq!(manager.cache_stats().hits, 1);
        assert_eq!(manager.cache_stats().misses, 2);
    }

    #[test]
    fn subpixel_variants_are_cached() {
        let mut manager = FontManager::with_builtin_fonts().unwrap();
        let id = regular_id(&manager);
        let offset = SubpixelOffset::new(1, 2).unwrap();
        manager.glyph_for_char(id, 'A', 16.0).unwrap();
        let first = manager.glyph_for_char_at(id, 'A', 16.0, offset).unwrap();
        let second = manager.glyph_for_char_at(id, 'A', 16.0, offset).unwrap();
        assert_eq!(first.coverage(), second.coverage());
        assert_eq!(manager.cache_stats().entries, 2);
        assert_eq!(manager.cache_stats().hits, 1);
    }

    #[test]
    fn hinting_variants_are_cached() {
        let mut manager = FontManager::with_builtin_fonts().unwrap();
        let id = regular_id(&manager);
        let first = manager.glyph_for_char(id, 'A', 12.0).unwrap();
        manager
            .set_hinting_config(HintingConfig::new(HintingMode::Light))
            .unwrap();
        let second = manager.glyph_for_char(id, 'A', 12.0).unwrap();
        assert_eq!(first.advance_x(), second.advance_x());
        assert_eq!(manager.cache_stats().entries, 2);
    }

    #[test]
    fn gamma_does_not_duplicate_cache() {
        let mut manager = FontManager::with_builtin_fonts().unwrap();
        let id = regular_id(&manager);
        manager.glyph_for_char(id, 'A', 16.0).unwrap();
        manager.set_gamma_mode(GammaMode::Srgb);
        manager.glyph_for_char(id, 'A', 16.0).unwrap();
        assert_eq!(manager.cache_stats().entries, 1);
        assert_eq!(manager.cache_stats().hits, 1);
    }

    #[test]
    fn reject_invalid_hinting_configuration() {
        let mut manager = FontManager::new();
        let before = manager.hinting_config();
        assert!(
            manager
                .set_hinting_config(before.with_strength(f32::NAN))
                .is_err()
        );
        assert_eq!(manager.hinting_config(), before);
    }

    #[test]
    fn layout_and_rasterize_positioned_glyphs() {
        let mut manager = FontManager::with_builtin_fonts().unwrap();
        let managed = manager
            .layout(
                &FontFamily::Roboto,
                "AV año",
                &TextStyle::new(16.0),
                &LayoutConfig::new().density(2.0),
            )
            .unwrap();
        assert_eq!(managed.layout.glyph_count(), 6);
        assert_eq!(managed.layout.font_size, 32.0);
        assert_eq!(manager.cache_stats().entries, 0);
        let font = manager.font(managed.font_id).unwrap().clone();
        let parser = FontParser::parse(&font).unwrap();
        for line in &managed.layout.lines {
            for (i, positioned) in line.glyphs.iter().enumerate() {
                let glyph = manager
                    .glyph_at(
                        managed.font_id,
                        positioned.id,
                        managed.layout.font_size,
                        positioned.position.offset,
                    )
                    .unwrap();
                assert_eq!(glyph.id(), positioned.id);
                assert_eq!(glyph.coverage().len(), glyph.width() * glyph.height());
                // KTE.3C: positioned advance is effective
                // (GPOS-adjusted); raster advance is raw font
                // advance. They differ exactly by the kern
                // adjustment to the following glyph.
                let kern_delta = match line.glyphs.get(i + 1) {
                    Some(next) => crate::typography::Kerning::pixels(
                        &parser,
                        positioned.id,
                        next.id,
                        managed.layout.font_size,
                    )
                    .unwrap_or(0.0),
                    None => 0.0,
                };
                assert!(
                    ((glyph.advance_x() + kern_delta) - positioned.advance_x).abs() < 0.001,
                    "advance mismatch for {:?}: raster {} + kern {kern_delta} != positioned {}",
                    positioned.character,
                    glyph.advance_x(),
                    positioned.advance_x
                );
            }
        }
        assert!(manager.cache_stats().entries > 0);
    }

    #[test]
    fn layout_uses_family_fallback() {
        let manager = FontManager::with_builtin_fonts().unwrap();
        let managed = manager
            .layout(
                &FontFamily::custom("Unknown"),
                "Kairux",
                &TextStyle::default(),
                &LayoutConfig::default(),
            )
            .unwrap();
        assert_eq!(managed.font_id, regular_id(&manager));
    }

    #[test]
    fn explicit_configuration_preserves_defaults() {
        let mut manager = FontManager::with_builtin_fonts().unwrap();
        let id = regular_id(&manager);
        let glyph_id = manager.glyph_id(id, 'A').unwrap().unwrap();
        manager
            .glyph_with_config(
                id,
                glyph_id,
                16.0,
                &RasterConfig::new(RasterQuality::Low),
                SubpixelOffset::ZERO,
                &HintingConfig::new(HintingMode::None),
            )
            .unwrap();
        assert_eq!(manager.raster_config().quality(), RasterQuality::High);
    }
    #[cfg(unix)]
    #[test]
    fn discovery_traversal_terminates_on_symlink_cycle() {
        // II.9H: a directory symlink cycle must not loop the
        // bounded collection forever (visited-canonical set).
        let base = std::env::temp_dir().join(format!(
            "kairux-font-cycle-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let sub = base.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("Fake.ttf"), b"not a real font").unwrap();
        std::os::unix::fs::symlink(&sub, sub.join("loop")).unwrap();
        let files = collect_font_files(vec![base.clone()]);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(files.len(), 1, "cycle must terminate with the one font");
    }
}
