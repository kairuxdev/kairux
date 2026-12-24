use std::collections::HashMap;

use super::{
    Glyph, GlyphId, HintingConfig, HintingMode, RasterConfig, RasterQuality, SubpixelOffset,
};

/// Unique identifier of a registered font.
///
/// Must be assigned by the FontManager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FontId(pub u64);

/// Identifies a hinting configuration.
///
/// f32 values are stored as bits to
/// allow exact comparisons and Hash operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HintingKey {
    mode: HintingMode,
    max_size: u32,
    strength: u32,
    alignment_threshold: u32,
}

impl HintingKey {
    pub const NONE: Self = Self {
        mode: HintingMode::None,
        max_size: 0,
        strength: 0,
        alignment_threshold: 0,
    };

    pub fn new(config: &HintingConfig, size: f32) -> Option<Self> {
        if !config.is_valid() || !size.is_finite() || size <= 0.0 || size > 4096.0 {
            return None;
        }

        // Normalize configurations with no effect.
        if !config.is_enabled(size) || size >= config.max_size {
            return Some(Self::NONE);
        }

        Some(Self {
            mode: config.mode,
            max_size: Self::float_bits(config.max_size),
            strength: Self::float_bits(config.strength),
            alignment_threshold: Self::float_bits(config.alignment_threshold),
        })
    }

    /// Normalizes -0.0 and 0.0.
    fn float_bits(value: f32) -> u32 {
        if value == 0.0 { 0 } else { value.to_bits() }
    }

    pub const fn mode(&self) -> HintingMode {
        self.mode
    }

    pub fn is_disabled(&self) -> bool {
        self.mode == HintingMode::None
    }

    /// Reconstructs the original configuration.
    pub fn config(&self) -> HintingConfig {
        if self.is_disabled() {
            return HintingConfig::new(HintingMode::None);
        }

        HintingConfig {
            mode: self.mode,

            max_size: f32::from_bits(self.max_size),

            strength: f32::from_bits(self.strength),

            alignment_threshold: f32::from_bits(self.alignment_threshold),
        }
    }
}

impl Default for HintingKey {
    fn default() -> Self {
        Self::NONE
    }
}

/// Identifies a rasterized glyph within the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    pub font_id: FontId,
    pub glyph_id: GlyphId,

    size: u32,

    quality: RasterQuality,
    subpixel: SubpixelOffset,
    hinting: HintingKey,
}

impl GlyphKey {
    /// Creates a key compatible with the previous API.
    ///
    /// Uses High quality, zero phase and hinting
    /// disabled.
    pub fn new(font_id: FontId, glyph_id: GlyphId, size: f32) -> Option<Self> {
        Self::with_config(
            font_id,
            glyph_id,
            size,
            &RasterConfig::default(),
            SubpixelOffset::ZERO,
            &HintingConfig::new(HintingMode::None),
        )
    }

    /// Creates a key with full configuration.
    pub fn with_config(
        font_id: FontId,
        glyph_id: GlyphId,
        size: f32,
        config: &RasterConfig,
        subpixel: SubpixelOffset,
        hinting: &HintingConfig,
    ) -> Option<Self> {
        if !size.is_finite() || size <= 0.0 || size > 4096.0 {
            return None;
        }

        let hinting = HintingKey::new(hinting, size)?;

        Some(Self {
            font_id,
            glyph_id,

            size: size.to_bits(),

            quality: config.quality(),
            subpixel,
            hinting,
        })
    }

    pub fn size(&self) -> f32 {
        f32::from_bits(self.size)
    }

    pub const fn quality(&self) -> RasterQuality {
        self.quality
    }

    pub const fn subpixel(&self) -> SubpixelOffset {
        self.subpixel
    }

    pub const fn hinting(&self) -> HintingKey {
        self.hinting
    }

    pub const fn raster_config(&self) -> RasterConfig {
        RasterConfig::new(self.quality)
    }

    pub fn hinting_config(&self) -> HintingConfig {
        self.hinting.config()
    }
}

/// One slab slot: payload plus LRU links (slot indices;
/// `EMPTY_SLOT` terminates the list). KPA-01B: storage moved
/// from `HashMap<GlyphKey, CacheEntry>` values to a slab
/// (`Vec<Option<CacheEntry>>`) indexed by slot id, so the
/// eviction victim (LRU tail) is O(1) instead of an O(n)
/// scan per eviction under churn. Victim choice is identical
/// to the former tick-min scan: every get/insert touch moves
/// the slot to the MRU head, preserving exact LRU order.
struct CacheEntry {
    key: GlyphKey,
    glyph: Glyph,
    bytes: usize,
    prev: u32,
    next: u32,
}

const EMPTY_SLOT: u32 = u32::MAX;

/// Typographic cache statistics.
#[derive(Debug, Clone, Copy, Default)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub entries: usize,
    pub used_bytes: usize,
    pub max_bytes: usize,
    /// Retained GSUB program bytes across registered fonts
    /// (KTE.3B-H accounting; separate from the glyph budget).
    pub gsub_bytes: usize,
    /// Retained GPOS program bytes (KTE.3C accounting).
    pub gpos_bytes: usize,
}

impl CacheStats {
    /// Hit rate (hits / total lookups).
    pub fn hit_rate(&self) -> f64 {
        let total = self.hits.saturating_add(self.misses);
        if total == 0 {
            return 0.0;
        }
        self.hits as f64 / total as f64
    }

    /// Miss rate (misses / total lookups).
    pub fn miss_rate(&self) -> f64 {
        let total = self.hits.saturating_add(self.misses);
        if total == 0 {
            return 0.0;
        }
        self.misses as f64 / total as f64
    }

    /// Proportion of the memory budget used.
    pub fn memory_usage(&self) -> f64 {
        if self.max_bytes == 0 {
            return 0.0;
        }
        self.used_bytes as f64 / self.max_bytes as f64
    }

    pub fn available_bytes(&self) -> usize {
        self.max_bytes.saturating_sub(self.used_bytes)
    }
}

/// Rasterized-glyph cache with byte budget and LRU eviction
/// over reusable slots (KPA-01B indexed LRU; see `CacheEntry`).
pub struct GlyphCache {
    map: HashMap<GlyphKey, u32>,
    slots: Vec<Option<CacheEntry>>,
    free_slots: Vec<u32>,
    head: u32,
    tail: u32,
    max_bytes: usize,
    used_bytes: usize,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl GlyphCache {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            map: HashMap::new(),
            slots: Vec::new(),
            free_slots: Vec::new(),
            head: EMPTY_SLOT,
            tail: EMPTY_SLOT,
            max_bytes,
            used_bytes: 0,
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    fn entry_bytes(glyph: &Glyph) -> usize {
        glyph
            .coverage()
            .len()
            .saturating_add(glyph.color().map_or(0, <[u8]>::len))
            .saturating_add(size_of::<CacheEntry>())
    }

    fn unlink(&mut self, idx: u32) {
        let (prev, next) = {
            let entry = self.slots[idx as usize].as_ref().expect("live slot");
            (entry.prev, entry.next)
        };
        if prev != EMPTY_SLOT {
            self.slots[prev as usize].as_mut().expect("live slot").next = next;
        } else {
            self.head = next;
        }
        if next != EMPTY_SLOT {
            self.slots[next as usize].as_mut().expect("live slot").prev = prev;
        } else {
            self.tail = prev;
        }
    }

    fn push_front(&mut self, idx: u32) {
        let head = self.head;
        {
            let entry = self.slots[idx as usize].as_mut().expect("live slot");
            entry.prev = EMPTY_SLOT;
            entry.next = head;
        }
        if head != EMPTY_SLOT {
            self.slots[head as usize].as_mut().expect("live slot").prev = idx;
        }
        self.head = idx;
        if self.tail == EMPTY_SLOT {
            self.tail = idx;
        }
    }

    fn touch(&mut self, idx: u32) {
        if idx != self.head {
            self.unlink(idx);
            self.push_front(idx);
        }
    }

    /// Unlinks and frees a live slot (map entry removed,
    /// bytes returned). Returns the freed byte count.
    fn release_slot(&mut self, idx: u32) -> usize {
        self.unlink(idx);
        let entry = self.slots[idx as usize].take().expect("live slot");
        self.map.remove(&entry.key);
        self.used_bytes -= entry.bytes;
        let bytes = entry.bytes;
        self.free_slots.push(idx);
        bytes
    }

    /// Finds a glyph and updates its last access.
    pub fn get(&mut self, key: &GlyphKey) -> Option<Glyph> {
        match self.map.get(key) {
            Some(&idx) => {
                self.hits = self.hits.saturating_add(1);
                self.touch(idx);
                Some(
                    self.slots[idx as usize]
                        .as_ref()
                        .expect("live slot")
                        .glyph
                        .clone(),
                )
            }
            None => {
                self.misses = self.misses.saturating_add(1);
                None
            }
        }
    }

    /// Like `get` (hit/miss statistics + LRU touch) but
    /// returns a borrowed reference instead of cloning the
    /// payload (KPA-04A backend hot path: drawing reads the
    /// coverage in place; the clone is only paid when a caller
    /// genuinely needs ownership).
    pub fn get_ref(&mut self, key: &GlyphKey) -> Option<&Glyph> {
        match self.map.get(key) {
            Some(&idx) => {
                self.hits = self.hits.saturating_add(1);
                self.touch(idx);
                Some(&self.slots[idx as usize].as_ref().expect("live slot").glyph)
            }
            None => {
                self.misses = self.misses.saturating_add(1);
                None
            }
        }
    }

    /// Counts one lookup miss (used by the peek-first
    /// borrowed path in the manager, where `get_ref` is only
    /// called on the hit branch).
    pub fn note_miss(&mut self) {
        self.misses = self.misses.saturating_add(1);
    }

    /// Looks up a glyph without modifying the LRU
    /// policy or the statistics.
    pub fn peek(&self, key: &GlyphKey) -> Option<&Glyph> {
        self.map
            .get(key)
            .and_then(|&idx| self.slots[idx as usize].as_ref())
            .map(|entry| &entry.glyph)
    }

    /// Inserts a rasterized glyph into the cache.
    pub fn insert(&mut self, key: GlyphKey, glyph: Glyph) -> bool {
        self.insert_ref(key, glyph).is_ok()
    }

    /// `insert` returning a borrowed reference to the stored
    /// glyph on success, or the glyph itself back on failure
    /// (id mismatch / oversize / eviction exhaustion), so
    /// callers can hand the payload to the user without a
    /// clone (KPA-04A).
    pub fn insert_ref(&mut self, key: GlyphKey, glyph: Glyph) -> Result<&Glyph, Glyph> {
        if key.glyph_id != glyph.id() {
            return Err(glyph);
        }

        let bytes = Self::entry_bytes(&glyph);

        if bytes > self.max_bytes {
            return Err(glyph);
        }

        if let Some(&previous) = self.map.get(&key) {
            self.release_slot(previous);
        }

        while bytes > self.max_bytes - self.used_bytes {
            if !self.evict_oldest() {
                return Err(glyph);
            }
        }

        if self.free_slots.is_empty() && self.slots.len() >= u32::MAX as usize {
            return Err(glyph);
        }
        let entry = CacheEntry {
            key,
            glyph,
            bytes,
            prev: EMPTY_SLOT,
            next: EMPTY_SLOT,
        };
        let idx = match self.free_slots.pop() {
            Some(idx) => {
                self.slots[idx as usize] = Some(entry);
                idx
            }
            None => {
                self.slots.push(Some(entry));
                (self.slots.len() - 1) as u32
            }
        };
        self.map.insert(key, idx);
        self.used_bytes += bytes;
        self.push_front(idx);
        Ok(&self.slots[idx as usize]
            .as_ref()
            .expect("just inserted")
            .glyph)
    }

    /// Removes the least recently used glyph.
    fn evict_oldest(&mut self) -> bool {
        if self.tail == EMPTY_SLOT {
            return false;
        }
        let idx = self.tail;
        self.release_slot(idx);
        self.evictions = self.evictions.saturating_add(1);
        true
    }

    pub fn remove(&mut self, key: &GlyphKey) -> bool {
        match self.map.get(key) {
            Some(&idx) => {
                self.release_slot(idx);
                true
            }
            None => false,
        }
    }

    /// Removes all glyphs of a font,
    /// including their rasterization variants.
    pub fn remove_font(&mut self, font_id: FontId) {
        let keys: Vec<GlyphKey> = self
            .map
            .keys()
            .filter(|key| key.font_id == font_id)
            .copied()
            .collect();
        for key in keys {
            if let Some(&idx) = self.map.get(&key) {
                self.release_slot(idx);
            }
        }
    }

    /// Removes all variants of a glyph.
    pub fn remove_glyph(&mut self, font_id: FontId, glyph_id: GlyphId) {
        let keys: Vec<GlyphKey> = self
            .map
            .keys()
            .filter(|key| key.font_id == font_id && key.glyph_id == glyph_id)
            .copied()
            .collect();
        for key in keys {
            if let Some(&idx) = self.map.get(&key) {
                self.release_slot(idx);
            }
        }
    }

    /// Removes the entries of a quality level.
    pub fn remove_quality(&mut self, quality: RasterQuality) {
        let keys: Vec<GlyphKey> = self
            .map
            .keys()
            .filter(|key| key.quality() == quality)
            .copied()
            .collect();
        for key in keys {
            if let Some(&idx) = self.map.get(&key) {
                self.release_slot(idx);
            }
        }
    }

    /// Counts the stored variants of a glyph.
    pub fn variant_count(&self, font_id: FontId, glyph_id: GlyphId) -> usize {
        self.map
            .keys()
            .filter(|key| key.font_id == font_id && key.glyph_id == glyph_id)
            .count()
    }

    pub fn contains(&self, key: &GlyphKey) -> bool {
        self.map.contains_key(key)
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.slots.clear();
        self.free_slots.clear();
        self.head = EMPTY_SLOT;
        self.tail = EMPTY_SLOT;
        self.used_bytes = 0;
    }

    /// Releases unused HashMap capacity.
    pub fn shrink_to_fit(&mut self) {
        self.map.shrink_to_fit();
        self.slots.shrink_to_fit();
        self.free_slots.shrink_to_fit();
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub fn available_bytes(&self) -> usize {
        self.max_bytes.saturating_sub(self.used_bytes)
    }

    pub fn set_max_bytes(&mut self, max_bytes: usize) {
        self.max_bytes = max_bytes;

        while self.used_bytes > self.max_bytes {
            if !self.evict_oldest() {
                break;
            }
        }
    }

    pub fn stats(&self) -> CacheStats {
        CacheStats {
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
            entries: self.map.len(),
            used_bytes: self.used_bytes,
            max_bytes: self.max_bytes,
            gsub_bytes: 0,
            gpos_bytes: 0,
        }
    }

    pub fn reset_stats(&mut self) {
        self.hits = 0;
        self.misses = 0;
        self.evictions = 0;
    }
}

impl Default for GlyphCache {
    fn default() -> Self {
        // Default budget of 8 MiB.
        Self::new(8 * 1024 * 1024)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::typography::GlyphMetrics;

    fn create_glyph(id: u16) -> Glyph {
        Glyph::new(
            GlyphId(id),
            GlyphMetrics {
                width: 10,
                height: 10,
                advance_x: 10.0,

                ..GlyphMetrics::default()
            },
            vec![255_u8; 100],
        )
        .unwrap()
    }

    fn create_key(id: u16) -> GlyphKey {
        GlyphKey::new(FontId(1), GlyphId(id), 16.0).unwrap()
    }

    fn configured_key(
        id: u16,
        quality: RasterQuality,
        subpixel: SubpixelOffset,
        hinting: HintingMode,
    ) -> GlyphKey {
        GlyphKey::with_config(
            FontId(1),
            GlyphId(id),
            16.0,
            &RasterConfig::new(quality),
            subpixel,
            &HintingConfig::new(hinting),
        )
        .unwrap()
    }

    // -------------------------------------------------
    // ORIGINAL TESTS
    // -------------------------------------------------

    #[test]
    fn insert_and_retrieve_glyph() {
        let mut cache = GlyphCache::default();

        let key = create_key(1);

        assert!(cache.insert(key, create_glyph(1)));
        assert!(cache.get(&key).is_some());

        assert_eq!(cache.stats().hits, 1);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn cache_miss() {
        let mut cache = GlyphCache::default();

        assert!(cache.get(&create_key(1)).is_none());

        assert_eq!(cache.stats().misses, 1);
    }

    #[test]
    fn clear_cache() {
        let mut cache = GlyphCache::default();

        cache.insert(create_key(1), create_glyph(1));

        cache.clear();

        assert!(cache.is_empty());
        assert_eq!(cache.used_bytes(), 0);
    }

    #[test]
    fn evict_least_recently_used() {
        let entry_bytes = 100 + std::mem::size_of::<CacheEntry>() + std::mem::size_of::<GlyphKey>();

        let mut cache = GlyphCache::new(entry_bytes * 2);

        let first = create_key(1);
        let second = create_key(2);
        let third = create_key(3);

        assert!(cache.insert(first, create_glyph(1)));

        assert!(cache.insert(second, create_glyph(2)));

        // Update the last access of the first glyph.
        cache.get(&first);

        assert!(cache.insert(third, create_glyph(3)));

        assert!(cache.contains(&first));
        assert!(!cache.contains(&second));
        assert!(cache.contains(&third));

        assert_eq!(cache.stats().evictions, 1);
    }

    #[test]
    fn reject_oversized_glyph() {
        let mut cache = GlyphCache::new(10);

        assert!(!cache.insert(create_key(1), create_glyph(1),));

        assert!(cache.is_empty());
    }

    // -------------------------------------------------
    // KEY CONFIGURATION
    // -------------------------------------------------

    #[test]
    fn default_key_is_compatible() {
        let original = create_key(1);

        let configured = configured_key(
            1,
            RasterQuality::High,
            SubpixelOffset::ZERO,
            HintingMode::None,
        );

        assert_eq!(original, configured);

        assert_eq!(original.quality(), RasterQuality::High,);

        assert!(original.subpixel().is_zero());
        assert!(original.hinting().is_disabled());
    }

    #[test]
    fn reject_invalid_sizes() {
        for size in [0.0, -1.0, 4097.0, f32::NAN, f32::INFINITY] {
            assert!(GlyphKey::new(FontId(1), GlyphId(1), size,).is_none());
        }
    }

    #[test]
    fn quality_creates_distinct_keys() {
        let low = configured_key(
            1,
            RasterQuality::Low,
            SubpixelOffset::ZERO,
            HintingMode::None,
        );

        let ultra = configured_key(
            1,
            RasterQuality::Ultra,
            SubpixelOffset::ZERO,
            HintingMode::None,
        );

        assert_ne!(low, ultra);
    }

    #[test]
    fn subpixel_creates_distinct_keys() {
        let zero = configured_key(
            1,
            RasterQuality::High,
            SubpixelOffset::ZERO,
            HintingMode::None,
        );

        let shifted = configured_key(
            1,
            RasterQuality::High,
            SubpixelOffset::new(1, 0).unwrap(),
            HintingMode::None,
        );

        assert_ne!(zero, shifted);
    }

    #[test]
    fn hinting_creates_distinct_keys() {
        let none = configured_key(
            1,
            RasterQuality::High,
            SubpixelOffset::ZERO,
            HintingMode::None,
        );

        let light = configured_key(
            1,
            RasterQuality::High,
            SubpixelOffset::ZERO,
            HintingMode::Light,
        );

        let strong = configured_key(
            1,
            RasterQuality::High,
            SubpixelOffset::ZERO,
            HintingMode::Strong,
        );

        assert_ne!(none, light);
        assert_ne!(light, strong);
        assert_ne!(none, strong);
    }

    #[test]
    fn hinting_strength_creates_distinct_keys() {
        let first = HintingConfig::new(HintingMode::Light).with_strength(0.25);

        let second = HintingConfig::new(HintingMode::Light).with_strength(0.75);

        assert_ne!(
            HintingKey::new(&first, 16.0),
            HintingKey::new(&second, 16.0),
        );
    }

    #[test]
    fn disabled_hinting_is_normalized() {
        let none = HintingConfig::new(HintingMode::None);

        let zero_strength = HintingConfig::new(HintingMode::Strong).with_strength(0.0);

        assert_eq!(
            HintingKey::new(&none, 16.0),
            HintingKey::new(&zero_strength, 16.0),
        );
    }

    #[test]
    fn large_font_hinting_is_normalized() {
        let config = HintingConfig::new(HintingMode::Strong);

        assert_eq!(HintingKey::new(&config, 64.0), Some(HintingKey::NONE),);
    }

    #[test]
    fn reject_invalid_hinting() {
        let config = HintingConfig::new(HintingMode::Light).with_strength(f32::NAN);

        assert!(HintingKey::new(&config, 16.0).is_none());
    }

    #[test]
    fn reconstruct_hinting_configuration() {
        let original = HintingConfig::new(HintingMode::Strong)
            .with_strength(0.8)
            .with_max_size(32.0)
            .with_alignment_threshold(0.4);

        let key = HintingKey::new(&original, 16.0).unwrap();

        assert_eq!(key.config(), original);
    }

    // -------------------------------------------------
    // RASTERIZATION VARIANTS
    // -------------------------------------------------

    #[test]
    fn cache_quality_variants_independently() {
        let mut cache = GlyphCache::default();

        for quality in [
            RasterQuality::Low,
            RasterQuality::Balanced,
            RasterQuality::High,
            RasterQuality::Ultra,
        ] {
            let key = configured_key(1, quality, SubpixelOffset::ZERO, HintingMode::None);

            assert!(cache.insert(key, create_glyph(1)));
        }

        assert_eq!(cache.len(), 4);

        assert_eq!(cache.variant_count(FontId(1), GlyphId(1),), 4,);
    }

    #[test]
    fn cache_subpixel_variants_independently() {
        let mut cache = GlyphCache::default();

        for x in 0..4 {
            for y in 0..4 {
                let key = configured_key(
                    1,
                    RasterQuality::High,
                    SubpixelOffset::new(x, y).unwrap(),
                    HintingMode::None,
                );

                assert!(cache.insert(key, create_glyph(1),));
            }
        }

        assert_eq!(cache.len(), 16);
    }

    #[test]
    fn remove_all_glyph_variants() {
        let mut cache = GlyphCache::default();

        for quality in [RasterQuality::High, RasterQuality::Ultra] {
            let key = configured_key(1, quality, SubpixelOffset::ZERO, HintingMode::None);

            cache.insert(key, create_glyph(1));
        }

        cache.insert(create_key(2), create_glyph(2));

        cache.remove_glyph(FontId(1), GlyphId(1));

        assert_eq!(cache.len(), 1);

        assert!(cache.contains(&create_key(2)));
    }

    #[test]
    fn remove_quality_variants() {
        let mut cache = GlyphCache::default();

        let high = configured_key(
            1,
            RasterQuality::High,
            SubpixelOffset::ZERO,
            HintingMode::None,
        );

        let ultra = configured_key(
            1,
            RasterQuality::Ultra,
            SubpixelOffset::ZERO,
            HintingMode::None,
        );

        cache.insert(high, create_glyph(1));
        cache.insert(ultra, create_glyph(1));

        cache.remove_quality(RasterQuality::Ultra);

        assert!(cache.contains(&high));
        assert!(!cache.contains(&ultra));

        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn remove_font_with_variants() {
        let mut cache = GlyphCache::default();

        for phase in 0..4 {
            let key = configured_key(
                1,
                RasterQuality::High,
                SubpixelOffset::new(phase, 0).unwrap(),
                HintingMode::None,
            );

            cache.insert(key, create_glyph(1));
        }

        let other_font = GlyphKey::new(FontId(2), GlyphId(1), 16.0).unwrap();

        cache.insert(other_font, create_glyph(1));

        cache.remove_font(FontId(1));

        assert_eq!(cache.len(), 1);
        assert!(cache.contains(&other_font));
    }

    // -------------------------------------------------
    // MEMORY AND STATISTICS
    // -------------------------------------------------

    #[test]
    fn replacing_entry_preserves_memory_usage() {
        let mut cache = GlyphCache::default();

        let key = create_key(1);

        cache.insert(key, create_glyph(1));

        let before = cache.used_bytes();

        cache.insert(key, create_glyph(1));

        assert_eq!(cache.used_bytes(), before);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn reject_mismatched_glyph_id() {
        let mut cache = GlyphCache::default();

        assert!(!cache.insert(create_key(1), create_glyph(2),));

        assert!(cache.is_empty());
    }

    #[test]
    fn reduce_cache_memory_limit() {
        let mut cache = GlyphCache::default();

        cache.insert(create_key(1), create_glyph(1));

        cache.insert(create_key(2), create_glyph(2));

        cache.set_max_bytes(0);

        assert!(cache.is_empty());
        assert_eq!(cache.used_bytes(), 0);
        assert_eq!(cache.stats().evictions, 2);
    }

    #[test]
    fn peek_does_not_modify_statistics() {
        let mut cache = GlyphCache::default();

        let key = create_key(1);

        cache.insert(key, create_glyph(1));

        assert!(cache.peek(&key).is_some());
        assert_eq!(cache.stats().hits, 0);
        assert_eq!(cache.stats().misses, 0);
    }

    #[test]
    fn cache_statistics_rates() {
        let mut cache = GlyphCache::default();

        cache.insert(create_key(1), create_glyph(1));

        cache.get(&create_key(1));
        cache.get(&create_key(2));

        let stats = cache.stats();

        assert_eq!(stats.hit_rate(), 0.5);
        assert_eq!(stats.miss_rate(), 0.5);
        assert!(stats.memory_usage() > 0.0);
    }

    #[test]
    fn lru_touch_protects_from_eviction() {
        // KPA-01B indexed LRU: touching `first` makes it MRU,
        // so inserting a third glyph evicts `second` (the LRU
        // tail) — same victim the former tick-scan chose.
        let bytes = GlyphCache::entry_bytes(&create_glyph(1));

        let mut cache = GlyphCache::new(bytes * 2);

        let first = create_key(1);
        let second = create_key(2);
        let third = create_key(3);

        cache.insert(first, create_glyph(1));
        cache.insert(second, create_glyph(2));

        cache.get(&first);

        cache.insert(third, create_glyph(3));

        assert!(cache.contains(&first));
        assert!(!cache.contains(&second));
        assert!(cache.contains(&third));
    }
}
