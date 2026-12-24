//! GPU glyph atlas: shelf-packed `R8_UNORM` pages holding
//! CPU-rasterized glyph coverage masks, and `RGBA8_UNORM` pages
//! with the premultiplied pixels of color glyphs (own
//! typography engine; glyphs are uploaded once and reused).
//!
//! Packing is deliberately simple: horizontal shelves per
//! page, 1px padding around every glyph (no bleeding from
//! neighbours under any filtering). When no page fits a
//! glyph and the page cap is reached, the whole atlas
//! flushes: pages retire to a deferred-destruction list
//! (destroyed ≥3 frames later, after both frames-in-flight
//! slots have been waited) and packing restarts — bounded,
//! measurable, and thrash only when the working set exceeds
//! 8 MiB of masks (documented in the phase report) or 16 MiB
//! of color glyphs.

#![allow(dead_code)]

use std::collections::HashMap;

use super::vulkan::instance::VulkanContext;
use super::vulkan::loader::GpuResult;
use super::vulkan::memory::GpuImage;

pub(crate) const ATLAS_PAGE_DIM: u32 = 1024;
pub(crate) const MAX_ATLAS_PAGES: usize = 8;
pub(crate) const MAX_COLOR_PAGES: usize = 4;

/// (font_id, glyph_id, physical size bits, subpixel x, subpixel y,
/// fingerprint of the overlapped glyphs merged into the mask or 0).
/// Raster config/hinting changes flush via generation checks
/// in the backend prepare phase (see GlyphAtlas::generation).
pub(crate) type GlyphKey = (u64, u16, u32, u8, u8, u64);

/// Allocated atlas rect (inner, unpadded) + page index.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AtlasRect {
    pub(crate) page: usize,
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) w: u32,
    pub(crate) h: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PageLayout {
    Undefined,
    ShaderReadOnly,
}

pub(crate) struct AtlasPage {
    pub(crate) image: GpuImage,
    color: bool,
    shelves: Vec<Shelf>,
    next_y: u32,
    pub(crate) layout: PageLayout,
}

/// Bytes per pixel of a page.
fn pixel_bytes(color: bool) -> usize {
    if color { 4 } else { 1 }
}

#[derive(Clone, Copy)]
struct Shelf {
    y: u32,
    height: u32,
    x: u32,
}

pub(crate) struct GlyphAtlas {
    pages: Vec<AtlasPage>,
    map: HashMap<GlyphKey, AtlasRect>,
    retired: Vec<(u64, AtlasPage)>,
    generation: u64,
    hits: u64,
    misses: u64,
    uploads: u64,
    upload_bytes: u64,
    evictions: u64,
    page_dim: u32,
    max_pages: usize,
    max_color_pages: usize,
}

impl GlyphAtlas {
    pub(crate) fn new(page_dim: u32) -> Self {
        Self::with_pages(page_dim, MAX_ATLAS_PAGES, MAX_COLOR_PAGES)
    }

    /// Atlas with explicit page caps (05E.0 budget).
    pub(crate) fn with_pages(page_dim: u32, max_pages: usize, max_color_pages: usize) -> Self {
        Self {
            pages: Vec::new(),
            map: HashMap::new(),
            retired: Vec::new(),
            generation: 0,
            hits: 0,
            misses: 0,
            uploads: 0,
            upload_bytes: 0,
            evictions: 0,
            page_dim,
            max_pages,
            max_color_pages,
        }
    }

    pub(crate) fn page_dim(&self) -> u32 {
        self.page_dim
    }

    /// Retires every page (destroyed at frame+3 by the
    /// backend after freeing descriptor sets) and clears
    /// the map. Used on global flush and raster-config
    /// changes. Returns the retired count.
    pub(crate) fn flush_all(&mut self, frame: u64) -> usize {
        let count = self.map.len();
        self.evictions += count as u64;
        self.map.clear();
        let old_pages = std::mem::take(&mut self.pages);
        for page in old_pages {
            self.retired.push((frame + 3, page));
        }
        self.generation += 1;
        count
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Real allocated bytes (live + retired pages).
    pub(crate) fn total_bytes(&self) -> usize {
        self.pages
            .iter()
            .chain(self.retired.iter().map(|(_, page)| page))
            .map(|page| page.image.bytes)
            .sum()
    }

    pub(crate) fn glyph_count(&self) -> usize {
        self.map.len()
    }

    pub(crate) fn page_bytes(&self) -> usize {
        self.pages
            .iter()
            .map(|page| (self.page_dim as usize).pow(2) * pixel_bytes(page.color))
            .sum()
    }

    pub(crate) fn used_bytes(&self) -> usize {
        self.map
            .values()
            .map(|rect| {
                let color = self.pages.get(rect.page).is_some_and(|page| page.color);
                (rect.w as usize) * (rect.h as usize) * pixel_bytes(color)
            })
            .sum()
    }

    pub(crate) fn hits(&self) -> u64 {
        self.hits
    }

    pub(crate) fn misses(&self) -> u64 {
        self.misses
    }

    pub(crate) fn uploads(&self) -> u64 {
        self.uploads
    }

    pub(crate) fn upload_bytes(&self) -> u64 {
        self.upload_bytes
    }

    pub(crate) fn evictions(&self) -> u64 {
        self.evictions
    }

    pub(crate) fn note_upload(&mut self, bytes: u64) {
        self.uploads += 1;
        self.upload_bytes += bytes;
    }

    /// Looks up a glyph (refreshing hit/miss counters).
    pub(crate) fn lookup(&mut self, key: &GlyphKey) -> Option<AtlasRect> {
        match self.map.get(key) {
            Some(rect) => {
                self.hits += 1;
                Some(*rect)
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    pub(crate) fn peek(&self, key: &GlyphKey) -> Option<AtlasRect> {
        self.map.get(key).copied()
    }

    pub(crate) fn page_image(&self, page: usize) -> Option<&GpuImage> {
        self.pages.get(page).map(|page| &page.image)
    }

    pub(crate) fn page_layout(&self, page: usize) -> PageLayout {
        self.pages
            .get(page)
            .map_or(PageLayout::Undefined, |page| page.layout)
    }

    pub(crate) fn mark_uploaded(&mut self, page: usize) {
        if let Some(page) = self.pages.get_mut(page) {
            page.layout = PageLayout::ShaderReadOnly;
        }
    }

    /// Takes retired pages whose deferred frame has arrived
    /// (caller frees descriptor sets first, then drops).
    pub(crate) fn take_retired(&mut self, frame: u64) -> Vec<AtlasPage> {
        let mut ready = Vec::new();
        let mut still = Vec::new();
        for (ready_at, page) in self.retired.drain(..) {
            if frame >= ready_at {
                ready.push(page);
            } else {
                still.push((ready_at, page));
            }
        }
        self.retired = still;
        ready
    }

    /// Allocates (or finds) space for a glyph of `w`×`h`
    /// (unpadded). Returns Err(Unsupported) when the glyph
    /// cannot fit a page even empty (verifiable behavior:
    /// the caller counts it and skips the glyph).
    pub(crate) fn pack(
        &mut self,
        ctx: &VulkanContext,
        key: GlyphKey,
        color: bool,
        w: u32,
        h: u32,
        frame: u64,
    ) -> GpuResult<AtlasRect> {
        if let Some(rect) = self.map.get(&key) {
            return Ok(*rect);
        }
        let padded_w = w + 2;
        let padded_h = h + 2;
        if w == 0 || h == 0 {
            return Ok(AtlasRect {
                page: usize::MAX,
                x: 0,
                y: 0,
                w,
                h,
            });
        }
        if !Self::glyph_fits_page(w, h, self.page_dim) {
            return Err(super::vulkan::loader::GpuError::Unsupported(
                "glyph larger than atlas page".into(),
            ));
        }
        if let Some(rect) = self.try_place(&key, color, padded_w, padded_h, w, h) {
            return Ok(rect);
        }
        let cap = if color {
            self.max_color_pages
        } else {
            self.max_pages
        };
        if self.pages.iter().filter(|page| page.color == color).count() < cap {
            self.new_page(ctx, color)?;
            let rect = self
                .try_place(&key, color, padded_w, padded_h, w, h)
                .expect("fresh page fits (size pre-checked)");
            return Ok(rect);
        }
        // Flush: retire everything (destroyed at frame+3 by
        // the backend after freeing descriptor sets), restart.
        self.evictions += self.map.len() as u64;
        self.map.clear();
        let old_pages = std::mem::take(&mut self.pages);
        for page in old_pages {
            self.retired.push((frame + 3, page));
        }
        self.generation += 1;
        self.new_page(ctx, color)?;
        let rect = self
            .try_place(&key, color, padded_w, padded_h, w, h)
            .expect("fresh page fits (size pre-checked)");
        Ok(rect)
    }

    pub(crate) fn glyph_fits_page(w: u32, h: u32, page_dim: u32) -> bool {
        w + 2 <= page_dim && h + 2 <= page_dim
    }

    fn new_page(&mut self, ctx: &VulkanContext, color: bool) -> GpuResult<()> {
        let image = if color {
            GpuImage::create_texture(ctx, self.page_dim, self.page_dim)?
        } else {
            GpuImage::create_atlas_page(ctx, self.page_dim, self.page_dim)?
        };
        self.pages.push(AtlasPage {
            image,
            color,
            shelves: Vec::new(),
            next_y: 0,
            layout: PageLayout::Undefined,
        });
        Ok(())
    }

    fn try_place(
        &mut self,
        key: &GlyphKey,
        color: bool,
        padded_w: u32,
        padded_h: u32,
        w: u32,
        h: u32,
    ) -> Option<AtlasRect> {
        for (page_idx, page) in self.pages.iter_mut().enumerate() {
            if page.color != color {
                continue;
            }
            // Existing shelf first-fit.
            for shelf in &mut page.shelves {
                if shelf.height >= padded_h && shelf.x + padded_w <= self.page_dim {
                    let rect = AtlasRect {
                        page: page_idx,
                        x: shelf.x + 1,
                        y: shelf.y + 1,
                        w,
                        h,
                    };
                    shelf.x += padded_w;
                    self.map.insert(*key, rect);
                    return Some(rect);
                }
            }
            // New shelf.
            if page.next_y + padded_h <= self.page_dim {
                let shelf = Shelf {
                    y: page.next_y,
                    height: padded_h,
                    x: padded_w,
                };
                page.shelves.push(shelf);
                page.next_y += padded_h;
                let rect = AtlasRect {
                    page: page_idx,
                    x: 1,
                    y: shelf.y + 1,
                    w,
                    h,
                };
                self.map.insert(*key, rect);
                return Some(rect);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atlas_with_page(page_dim: u32) -> GlyphAtlas {
        let mut atlas = GlyphAtlas::new(page_dim);
        atlas.pages.push(AtlasPage {
            image: GpuImage::null_for_test(),
            color: false,
            shelves: Vec::new(),
            next_y: 0,
            layout: PageLayout::Undefined,
        });
        atlas
    }

    #[test]
    fn shelf_packing_places_without_overlap() {
        let mut atlas = atlas_with_page(64);
        let r1 = atlas
            .try_place(&(1, 1, 0, 0, 0, 0), false, 12, 10, 10, 8)
            .unwrap();
        let r2 = atlas
            .try_place(&(1, 2, 0, 0, 0, 0), false, 12, 10, 10, 8)
            .unwrap();
        let r3 = atlas
            .try_place(&(1, 3, 0, 0, 0, 0), false, 20, 30, 18, 28)
            .unwrap();
        // First two share shelf 0 side by side (x+1 padding).
        assert_eq!((r1.x, r1.y), (1, 1));
        assert_eq!((r2.x, r2.y), (13, 1));
        // Taller glyph opens shelf 1.
        assert_eq!((r3.x, r3.y), (1, 11));
        // All rects inside the page and pairwise disjoint
        // (with their padding bands).
        let rects = [r1, r2, r3];
        for rect in rects {
            assert!(rect.x + rect.w < 64 && rect.y + rect.h < 64);
        }
        for i in 0..3 {
            for j in i + 1..3 {
                let (a, b) = (rects[i], rects[j]);
                let overlap = a.x < b.x + b.w + 2
                    && b.x < a.x + a.w + 2
                    && a.y < b.y + b.h + 2
                    && b.y < a.y + a.h + 2;
                assert!(!overlap, "{a:?} overlaps {b:?}");
            }
        }
        // Color glyphs never go on a page of masks.
        assert!(
            atlas
                .try_place(&(1, 4, 0, 0, 0, 0), true, 4, 4, 2, 2)
                .is_none()
        );
        assert_eq!(atlas.glyph_count(), 3);
        assert!(atlas.peek(&(1, 2, 0, 0, 0, 0)).is_some());
    }

    #[test]
    fn oversized_glyph_never_fits() {
        assert!(!GlyphAtlas::glyph_fits_page(63, 10, 64));
        assert!(GlyphAtlas::glyph_fits_page(62, 62, 64));
        assert!(!GlyphAtlas::glyph_fits_page(10, 63, 64));
    }
}
