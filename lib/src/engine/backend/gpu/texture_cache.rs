//! Bounded GPU texture cache for `DrawImage`.
//!
//! Identity is the `RgbImage` storage (pointer,
//! length, dimensions): unchanged content is uploaded once
//! and reused. Each entry keeps its source alive so a shared
//! allocation cannot be reused for a different image at the same address.
//! Capacity is explicit — at most
//! `MAX_TEXTURES` entries and `MAX_CACHE_BYTES` — with LRU
//! eviction into a retirement list whose destruction is
//! deferred by two frames (the frames-in-flight window), so
//! a texture is never destroyed while a submitted command
//! buffer can still reference it. Hit/miss counters are real
//! (diagnostics).

use std::collections::HashMap;

use super::vulkan::ffi::*;
use super::vulkan::memory::GpuImage;

pub(crate) const MAX_TEXTURES: usize = 64;
pub(crate) const MAX_CACHE_BYTES: usize = 256 * 1024 * 1024;

/// Texture identity: (data pointer, byte length, width, height).
pub(crate) type TextureKey = (usize, usize, u32, u32);

pub(crate) struct GpuTexture {
    pub(crate) image: GpuImage,
    /// Keeps pointer-based texture identity valid until eviction.
    pub(crate) _source: crate::widgets::RgbImage,
    pub(crate) set: VkDescriptorSet,
    /// Same texture bound through the stencil-test image
    /// pipeline's layout (transformed-clip draws).
    pub(crate) set_stencil: VkDescriptorSet,
    pub(crate) bytes: usize,
    pub(crate) last_used: u64,
}

pub(crate) struct TextureCache {
    entries: HashMap<TextureKey, GpuTexture>,
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
    retired: Vec<(u64, GpuTexture)>,
    hits: u64,
    misses: u64,
}

impl TextureCache {
    pub(crate) fn new() -> Self {
        Self::with_limits(MAX_TEXTURES, MAX_CACHE_BYTES)
    }

    /// Cache with explicit caps (Phase 05E.0 budget).
    pub(crate) fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            max_entries,
            max_bytes,
            retired: Vec::new(),
            hits: 0,
            misses: 0,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    pub(crate) fn hits(&self) -> u64 {
        self.hits
    }

    pub(crate) fn misses(&self) -> u64 {
        self.misses
    }

    /// Looks up a texture, refreshing its LRU position and
    /// counting the hit; a miss is counted on return None.
    pub(crate) fn get_mut(&mut self, key: &TextureKey, frame: u64) -> Option<&mut GpuTexture> {
        match self.entries.get_mut(key) {
            Some(texture) => {
                texture.last_used = frame;
                self.hits += 1;
                Some(texture)
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    pub(crate) fn peek_set(&self, key: &TextureKey) -> Option<VkDescriptorSet> {
        self.entries.get(key).map(|texture| texture.set)
    }

    /// (plain set, stencil-variant set) for one texture.
    pub(crate) fn peek_sets(&self, key: &TextureKey) -> Option<(VkDescriptorSet, VkDescriptorSet)> {
        self.entries
            .get(key)
            .map(|texture| (texture.set, texture.set_stencil))
    }

    /// Drains every entry and retirement, returning all
    /// descriptor sets (caller frees them; images drop).
    /// Used when the image pipeline layouts are replaced.
    pub(crate) fn drain_sets(&mut self) -> Vec<VkDescriptorSet> {
        let mut sets: Vec<VkDescriptorSet> = Vec::new();
        for (_, texture) in self.entries.drain() {
            sets.push(texture.set);
            sets.push(texture.set_stencil);
        }
        for (_, texture) in self.retired.drain(..) {
            sets.push(texture.set);
            sets.push(texture.set_stencil);
        }
        self.bytes = 0;
        sets
    }

    pub(crate) fn peek(&self, key: &TextureKey) -> bool {
        self.entries.contains_key(key)
    }

    /// Live descriptor sets (plain + stencil, entries +
    /// retired) for diagnostics utilization.
    pub(crate) fn set_count(&self) -> usize {
        let count_one =
            |t: &GpuTexture| usize::from(!t.set.is_null()) + usize::from(!t.set_stencil.is_null());
        self.entries.values().map(count_one).sum::<usize>()
            + self
                .retired
                .iter()
                .map(|(_, t)| count_one(t))
                .sum::<usize>()
    }

    pub(crate) fn insert(&mut self, key: TextureKey, texture: GpuTexture) {
        self.bytes += texture.bytes;
        self.entries.insert(key, texture);
    }

    /// Retires least-recently-used entries (never `keep`)
    /// until inserting `incoming_bytes` respects both caps.
    /// Retired textures become destroyable at `frame + 3`:
    /// two frames in flight means a texture last used by
    /// either slot is only guaranteed idle once both slots
    /// have been fence-waited at slots' next starts.
    pub(crate) fn retire_to_fit(&mut self, incoming_bytes: usize, keep: &TextureKey, frame: u64) {
        loop {
            let over_count = self.entries.len() >= self.max_entries;
            let over_bytes = self.bytes + incoming_bytes > self.max_bytes;
            if !over_count && !over_bytes {
                break;
            }
            let victim = self
                .entries
                .iter()
                .filter(|(key, _)| *key != keep)
                .min_by_key(|(_, texture)| texture.last_used)
                .map(|(key, _)| *key);
            let Some(victim) = victim else { break };
            let texture = self.entries.remove(&victim).expect("victim present");
            self.bytes -= texture.bytes;
            self.retired.push((frame + 3, texture));
        }
    }

    /// Retires least-recently-used entries until admitting a
    /// whole batch (`incoming_count` textures,
    /// `incoming_bytes` total) respects both caps
    /// (KPA-07B batched uploads): the batch is admitted
    /// against the caps as a unit, so a frame uploading many
    /// textures neither exceeds the byte bound nor finds its
    /// just-uploaded textures evicted by later batch items.
    /// If the batch alone exceeds a cap, everything else is
    /// retired and the batch is admitted anyway (its working
    /// set cannot be represented under the caps); the next
    /// uploads trim back down.
    pub(crate) fn retire_for_batch(
        &mut self,
        incoming_count: usize,
        incoming_bytes: usize,
        frame: u64,
    ) {
        loop {
            let over_count = self.entries.len() + incoming_count > self.max_entries;
            let over_bytes = self.bytes + incoming_bytes > self.max_bytes;
            if !over_count && !over_bytes {
                break;
            }
            let victim = self
                .entries
                .iter()
                .min_by_key(|(_, texture)| texture.last_used)
                .map(|(key, _)| *key);
            let Some(victim) = victim else { break };
            let texture = self.entries.remove(&victim).expect("victim present");
            self.bytes -= texture.bytes;
            self.retired.push((frame + 3, texture));
        }
    }

    /// Takes every retired texture regardless of frame
    /// (caller idles the device first, then frees sets).
    pub(crate) fn take_all_retired(&mut self) -> Vec<GpuTexture> {
        std::mem::take(&mut self.retired)
            .into_iter()
            .map(|(_, texture)| texture)
            .collect()
    }

    /// Takes textures whose deferred-destruction frame has
    /// arrived (caller frees their descriptor sets, then drops).
    pub(crate) fn take_ready(&mut self, frame: u64) -> Vec<GpuTexture> {
        let mut ready = Vec::new();
        let mut still = Vec::new();
        for (ready_at, texture) in self.retired.drain(..) {
            if frame >= ready_at {
                ready.push(texture);
            } else {
                still.push((ready_at, texture));
            }
        }
        self.retired = still;
        ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_texture(bytes: usize, last_used: u64) -> GpuTexture {
        // SAFETY in tests is not needed: handles are never
        // dereferenced (only bookkeeping is exercised). The
        // image is built without Vulkan calls.
        GpuTexture {
            image: GpuImage::null_for_test(),
            _source: crate::widgets::RgbImage::new(&[0, 0, 0], 1, 1).unwrap(),
            set: VK_NULL_HANDLE,
            set_stencil: VK_NULL_HANDLE,
            bytes,
            last_used,
        }
    }

    #[test]
    fn lru_retires_least_recently_used_first() {
        let mut cache = TextureCache::new();
        let k1 = (1usize, 12usize, 2u32, 2u32);
        let k2 = (2usize, 12usize, 2u32, 2u32);
        let k3 = (3usize, 12usize, 2u32, 2u32);
        cache.insert(k1, fake_texture(100, 1));
        cache.insert(k2, fake_texture(100, 5));
        cache.insert(k3, fake_texture(100, 3));
        assert_eq!(cache.len(), 3);
        // Force evictions by shrinking headroom via a huge
        // incoming size: k1 (oldest) retires first, then k3.
        cache.retire_to_fit(MAX_CACHE_BYTES, &k2, 10);
        assert!(cache.peek(&k2));
        assert!(!cache.peek(&k1));
        assert!(!cache.peek(&k3) || cache.bytes() <= MAX_CACHE_BYTES);
        assert!(cache.take_ready(12).is_empty(), "not yet safe at frame+2");
        let ready = cache.take_ready(13);
        assert_eq!(ready.len(), 2, "both retired at frame+3 = 13");
        assert!(cache.take_ready(99).is_empty());
    }

    #[test]
    fn retire_for_batch_admits_the_batch_as_a_unit() {
        let mut cache = TextureCache::with_limits(4, 1000);
        let k1 = (1usize, 12usize, 2u32, 2u32);
        let k2 = (2usize, 12usize, 2u32, 2u32);
        cache.insert(k1, fake_texture(400, 1));
        cache.insert(k2, fake_texture(400, 2));
        // Batch of 3 textures / 600 B: over count (2+3 > 4)
        // and bytes (800+600 > 1000) — retire the LRU
        // resident (k1); the batch then fits exactly
        // alongside k2 (1+3 = 4 entries, 400+600 = 1000 B).
        cache.retire_for_batch(3, 600, 10);
        assert!(!cache.peek(&k1), "LRU resident retired for the batch");
        assert!(cache.peek(&k2));
        assert_eq!(cache.bytes(), 400);
        assert_eq!(cache.retired.len(), 1);
        // A batch that fits retires nothing.
        cache.retire_for_batch(2, 100, 11);
        assert_eq!(cache.retired.len(), 1);
        // A batch larger than the caps retires everything
        // resident and is still admitted whole.
        cache.insert(k1, fake_texture(10, 12));
        cache.retire_for_batch(9, 5000, 12);
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn hits_and_misses_are_counted() {
        let mut cache = TextureCache::new();
        let key = (7usize, 12usize, 2u32, 2u32);
        assert!(cache.get_mut(&key, 1).is_none());
        cache.insert(key, fake_texture(16, 1));
        assert!(cache.get_mut(&key, 2).is_some());
        assert_eq!(cache.hits(), 1);
        assert_eq!(cache.misses(), 1);
        assert_eq!(cache.bytes(), 16);
    }
}
