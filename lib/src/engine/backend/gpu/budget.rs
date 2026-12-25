//! Aggregate GPU memory budget (Phase 05E.0).
//!
//! Every pool/cache is individually bounded by real
//! `VkMemoryRequirements` bytes (see `vulkan::memory`), but
//! independent caps can add up: desktop caps alone sum to
//! ~776 MiB if textures, masks and layer targets all fill
//! simultaneously. The budget centralizes the caps so the
//! aggregate is explicit, and shrinks them on Android
//! where graphics memory shares the phone's RAM. The
//! budget is a ceiling per subsystem plus a documented
//! aggregate upper bound (`aggregate_bytes`); eviction
//! under pressure is LRU retirement inside each cache
//! (never destroy-in-use: retirements are frame+3 deferred).

pub(crate) const MIB: usize = 1024 * 1024;

/// Per-subsystem ceilings for one backend instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MemoryBudget {
    /// DrawImage texture cache bytes.
    pub texture_bytes: usize,
    /// Vector/path mask cache bytes.
    pub mask_bytes: usize,
    /// Layer render-target pool bytes.
    pub pool_bytes: usize,
    /// Glyph atlas pages (1024x1024 R8 each), and half as many
    /// RGBA8 ones for color glyphs.
    pub atlas_pages: usize,
    /// Render-target pool entries.
    pub pool_entries: usize,
    /// Color and depth of the 3D views.
    pub spatial_target_bytes: usize,
    /// Textures of the 3D views.
    pub spatial_texture_bytes: usize,
    /// Texels of a side of the shadow map of the 3D views.
    pub spatial_shadow_side: u32,
}

impl MemoryBudget {
    /// Desktop profile (the 05A-05D caps, unchanged).
    #[cfg(any(test, not(target_os = "android")))]
    pub(crate) fn desktop() -> Self {
        Self {
            texture_bytes: 256 * MIB,
            mask_bytes: 256 * MIB,
            pool_bytes: 256 * MIB,
            atlas_pages: 8,
            pool_entries: 4096,
            spatial_target_bytes: 512 * MIB,
            spatial_texture_bytes: 512 * MIB,
            spatial_shadow_side: 2048,
        }
    }

    /// Mobile profile: roughly a quarter of the desktop
    /// texture/mask caps and a smaller pool, because the
    /// GPU shares system memory on phones.
    #[cfg(any(test, target_os = "android"))]
    pub(crate) fn mobile() -> Self {
        Self {
            texture_bytes: 64 * MIB,
            mask_bytes: 64 * MIB,
            pool_bytes: 96 * MIB,
            atlas_pages: 4,
            pool_entries: 1024,
            spatial_target_bytes: 128 * MIB,
            // Two objects with three maps of 2048x2048 each.
            spatial_texture_bytes: 128 * MIB,
            spatial_shadow_side: 1024,
        }
    }

    /// Budget for the current target OS.
    pub(crate) fn for_target_os() -> Self {
        #[cfg(target_os = "android")]
        {
            Self::mobile()
        }
        #[cfg(not(target_os = "android"))]
        {
            Self::desktop()
        }
    }

    /// Documented worst-case aggregate of the bounded
    /// caches (atlas pages are 1 MiB R8 or 4 MiB RGBA8). Main/screen
    /// targets and staging buffers are on top of this and
    /// sized by the framebuffer extent, not by the budget.
    pub(crate) fn aggregate_bytes(&self) -> usize {
        let atlas = (self.atlas_pages + self.color_atlas_pages() * 4) * MIB;
        self.texture_bytes
            + self.mask_bytes
            + self.pool_bytes
            + self.spatial_target_bytes
            + self.spatial_texture_bytes
            + self.spatial_shadow_bytes()
            + atlas
    }

    /// Four bytes a texel at most.
    fn spatial_shadow_bytes(&self) -> usize {
        (self.spatial_shadow_side as usize).pow(2) * 4
    }

    pub(crate) fn color_atlas_pages(&self) -> usize {
        self.atlas_pages.div_ceil(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_budget_is_smaller_than_desktop() {
        let d = MemoryBudget::desktop();
        let m = MemoryBudget::mobile();
        assert!(m.texture_bytes < d.texture_bytes);
        assert!(m.mask_bytes < d.mask_bytes);
        assert!(m.pool_bytes < d.pool_bytes);
        assert!(m.atlas_pages <= d.atlas_pages);
        assert!(m.spatial_target_bytes < d.spatial_target_bytes);
        assert!(m.spatial_texture_bytes < d.spatial_texture_bytes);
        assert!(m.aggregate_bytes() < d.aggregate_bytes());
    }

    #[test]
    fn aggregate_is_sum_of_subsystems() {
        let b = MemoryBudget::desktop();
        assert_eq!(
            b.aggregate_bytes(),
            b.texture_bytes
                + b.mask_bytes
                + b.pool_bytes
                + b.spatial_target_bytes
                + b.spatial_texture_bytes
                + 16 * MIB
                + (8 + 4 * 4) * MIB
        );
    }
}
