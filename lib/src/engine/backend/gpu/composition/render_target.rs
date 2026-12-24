//! GPU render targets and their bounded reuse pool
//! (Phase 05D).
//!
//! A pooled target owns a color image, a depth/stencil
//! image (own stencil state per target: clips inside a
//! layer never disturb the parent's stencil), and a
//! scratch color image used for text/blend segment
//! snapshots. Lifetimes are submission-based: releasing
//! a target marks it retired until `frame + 3`, by when
//! both frames-in-flight slots have been fence-waited
//! (the same proof the texture/mask caches rely on); only
//! then may it be reused or destroyed. The pool keeps
//! in-use / retained / pending bytes separate for
//! diagnostics and never exceeds explicit caps.

use super::super::vulkan::ffi::*;
use super::super::vulkan::instance::VulkanContext;
use super::super::vulkan::loader::{GpuError, GpuResult, PFN_vkDestroyFramebuffer};
use super::super::vulkan::memory::GpuImage;
use super::super::vulkan::pipeline::create_framebuffer;

#[cfg(test)]
pub(crate) const MAX_POOL_ENTRIES: usize = 4096;
#[cfg(test)]
pub(crate) const MAX_POOL_BYTES: usize = 256 * 1024 * 1024;
/// Frames a retired target stays untouched (both
/// frames-in-flight slots fence-waited by then).
///
/// Formal basis (Phase 05E.0 audit): every submission goes
/// to the single graphics queue, which executes in
/// submission order, so a fence signaled by submission N
/// implies all submissions < N completed. Offscreen mode
/// has one slot (waited before prepare); present mode has
/// two slots rotated per frame (slot fence waited before
/// prepare). A resource retired at frame K was last used
/// by a submission <= K-1; retirements are only processed
/// during prepare, after the current slot's fence wait, so
/// at frame K+3 the waited submission is >= K+1 (present)
/// or K+2 (offscreen) — strictly after the last use. Edge
/// cases: skipped frames (acquire timeout) submit nothing
/// and only make the wait older (conservative); swapchain
/// recreation idles the device first; forced flushes run
/// only after `vkDeviceWaitIdle`. Device loss poisons the
/// queue: fence waits then fail with
/// `VK_ERROR_DEVICE_LOST` and the backend must be dropped
/// rather than reused (no silent recovery is attempted).
pub(crate) const RETIRE_FRAMES: u64 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TargetState {
    /// Available for reuse (past its retirement frame).
    Free,
    /// Checked out by the current frame's planner.
    InUse,
    /// Released; reusable/destroyable at the given frame.
    Retired(u64),
}

/// One pooled render target (color + depth/stencil +
/// scratch, with its three framebuffer variants).
pub(crate) struct PoolTarget {
    pub(crate) color: GpuImage,
    // Never read: it owns the memory until it is dropped.
    #[allow(dead_code)]
    pub(crate) depth: GpuImage,
    pub(crate) scratch: GpuImage,
    pub(crate) fb_clear: VkFramebuffer,
    pub(crate) fb_load: VkFramebuffer,
    pub(crate) fb_text: VkFramebuffer,
    pub(crate) rp_clear: VkRenderPass,
    pub(crate) rp_load: VkRenderPass,
    pub(crate) rp_text: VkRenderPass,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) format: u32,
    /// Renderpass final layout for this entry's targets.
    pub(crate) final_layout: u32,
    pub(crate) bytes: usize,
    /// Tracked layout of the scratch (+snapshot) image.
    pub(crate) scratch_layout: u32,
    /// Tracked layout of the color image outside render
    /// passes (Undefined / TransferSrc / ShaderReadOnly /
    /// TransferDst as last left by the backend).
    pub(crate) color_layout: u32,
    pub(crate) state: TargetState,
    pub(crate) last_used: u64,
    device: VkDevice,
    destroy_fb: Option<PFN_vkDestroyFramebuffer>,
}

impl Drop for PoolTarget {
    fn drop(&mut self) {
        // SAFETY: destruction only happens after the
        // retirement frame passed (both slots waited), on
        // forced flush after device idle, or at backend
        // drop (idle first) — the pool contract guarantees
        // no submitted work can still reference these
        // framebuffers.
        unsafe {
            if let Some(destroy) = self.destroy_fb {
                for fb in [self.fb_clear, self.fb_load, self.fb_text] {
                    if !fb.is_null() {
                        destroy(self.device, fb, std::ptr::null());
                    }
                }
            }
        }
    }
}

/// Creation parameters for a new pool entry.
pub(crate) struct TargetCreateParams<'a> {
    pub(crate) ctx: &'a VulkanContext,
    pub(crate) rp_clear: VkRenderPass,
    pub(crate) rp_load: VkRenderPass,
    pub(crate) rp_text: VkRenderPass,
    pub(crate) format: u32,
    pub(crate) destroy_fb: Option<PFN_vkDestroyFramebuffer>,
    pub(crate) final_layout: u32,
}

pub(crate) struct TargetPool {
    /// Slots addressed by index. An evicted entry leaves an
    /// empty slot instead of shifting the rest: plans, open
    /// layers and the retained-layer map hold these indices
    /// across evictions.
    slots: Vec<Option<PoolTarget>>,
    allocated: u64,
    reused: u64,
    destroyed: u64,
    reuse_misses: u64,
    max_entries: usize,
    max_bytes: usize,
}

impl TargetPool {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::with_limits(MAX_POOL_ENTRIES, MAX_POOL_BYTES)
    }

    /// Pool with explicit caps (Phase 05E.0 budget).
    pub(crate) fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            slots: Vec::new(),
            allocated: 0,
            reused: 0,
            destroyed: 0,
            reuse_misses: 0,
            max_entries,
            max_bytes,
        }
    }

    pub(crate) fn allocated(&self) -> u64 {
        self.allocated
    }

    pub(crate) fn reused(&self) -> u64 {
        self.reused
    }

    fn entries(&self) -> impl Iterator<Item = &PoolTarget> {
        self.slots.iter().flatten()
    }

    fn entries_mut(&mut self) -> impl Iterator<Item = &mut PoolTarget> {
        self.slots.iter_mut().flatten()
    }

    pub(crate) fn active_count(&self) -> usize {
        self.entries()
            .filter(|e| e.state == TargetState::InUse)
            .count()
    }

    fn entry_count(&self) -> usize {
        self.entries().count()
    }

    fn bytes_where(&self, keep: impl Fn(TargetState) -> bool) -> usize {
        self.entries()
            .filter(|e| keep(e.state))
            .map(|e| e.bytes)
            .sum()
    }

    pub(crate) fn bytes_in_use(&self) -> usize {
        self.bytes_where(|s| s == TargetState::InUse)
    }

    pub(crate) fn bytes_retained(&self) -> usize {
        self.bytes_where(|s| s == TargetState::Free)
    }

    pub(crate) fn bytes_pending(&self) -> usize {
        self.bytes_where(|s| matches!(s, TargetState::Retired(_)))
    }

    pub(crate) fn total_bytes(&self) -> usize {
        self.entries().map(|e| e.bytes).sum()
    }

    /// Entry at a slot, or `None` once it was evicted.
    pub(crate) fn try_get(&self, idx: usize) -> Option<&PoolTarget> {
        self.slots.get(idx)?.as_ref()
    }

    pub(crate) fn get(&self, idx: usize) -> &PoolTarget {
        self.try_get(idx).expect("checked-out target slot")
    }

    pub(crate) fn get_mut(&mut self, idx: usize) -> &mut PoolTarget {
        self.slots[idx].as_mut().expect("checked-out target slot")
    }

    pub(crate) fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Makes every entry Free, checked out ones included. Only
    /// safe with the device idle and no plan or retained layer
    /// holding an index.
    pub(crate) fn reclaim_all(&mut self) {
        for entry in self.entries_mut() {
            entry.state = TargetState::Free;
        }
    }

    /// Moves every retirement back to Free. Only safe
    /// when the device is known idle for all prior work
    /// (offscreen prepare runs after the fence wait).
    pub(crate) fn sweep_all_retired(&mut self) {
        for entry in self.entries_mut() {
            if matches!(entry.state, TargetState::Retired(_)) {
                entry.state = TargetState::Free;
            }
        }
    }

    /// Moves due retirements back to Free. Called once per
    /// prepare phase with the current frame number.
    pub(crate) fn sweep(&mut self, frame: u64) {
        for entry in self.entries_mut() {
            if let TargetState::Retired(ready) = entry.state
                && frame >= ready
            {
                entry.state = TargetState::Free;
            }
        }
    }

    /// Checks out a target of the exact size/format:
    /// reuses a matching Free entry, else creates one
    /// (evicting a Free entry when caps require it).
    /// Errors when only still-retired memory could fit —
    /// the caller pre-checks compatibility so this stays
    /// a loud failure, never a silent approximation.
    pub(crate) fn acquire(
        &mut self,
        params: &TargetCreateParams<'_>,
        width: u32,
        height: u32,
        frame: u64,
    ) -> GpuResult<usize> {
        self.sweep(frame);
        let (width, height) = (bucket_dim(width), bucket_dim(height));
        let want_bytes = entry_bytes(width, height);
        if let Some((idx, entry)) = self.slots.iter_mut().enumerate().find_map(|(idx, slot)| {
            let entry = slot.as_mut()?;
            (entry.state == TargetState::Free
                && entry.width == width
                && entry.height == height
                && entry.format == params.format)
                .then_some((idx, entry))
        }) {
            entry.state = TargetState::InUse;
            entry.last_used = frame;
            self.reused += 1;
            return Ok(idx);
        }
        self.reuse_misses += 1;
        if !self.make_room(want_bytes) {
            return Err(GpuError::Unsupported(format!(
                "render target pool exhausted ({width}x{height}, {} entries, {} bytes)",
                self.entry_count(),
                self.total_bytes()
            )));
        }
        let entry = create_entry(params, width, height, frame)?;
        self.allocated += 1;
        Ok(self.insert(entry))
    }

    /// Evicts Free entries (largest first) until a new entry
    /// of `want_bytes` fits both caps. Returns whether it fits.
    fn make_room(&mut self, want_bytes: usize) -> bool {
        while self.entry_count() >= self.max_entries
            || self.total_bytes() + want_bytes > self.max_bytes
        {
            let victim = self
                .slots
                .iter_mut()
                .filter(|slot| slot.as_ref().is_some_and(|e| e.state == TargetState::Free))
                .max_by_key(|slot| slot.as_ref().map(|e| e.bytes));
            let Some(victim) = victim else {
                return false;
            };
            *victim = None;
            self.destroyed += 1;
        }
        true
    }

    /// Stores an entry in the first empty slot, or a new one.
    fn insert(&mut self, entry: PoolTarget) -> usize {
        match self.slots.iter().position(Option::is_none) {
            Some(idx) => {
                self.slots[idx] = Some(entry);
                idx
            }
            None => {
                self.slots.push(Some(entry));
                self.slots.len() - 1
            }
        }
    }

    /// Releases a checked-out target; it becomes reusable
    /// at `frame + RETIRE_FRAMES`.
    pub(crate) fn release(&mut self, idx: usize, frame: u64) {
        let entry = self.get_mut(idx);
        if entry.state == TargetState::InUse {
            entry.state = TargetState::Retired(frame + RETIRE_FRAMES);
            entry.last_used = frame;
        }
    }

    /// Drops every entry. Caller must have idled the
    /// device (attach / swapchain recreation / drop).
    pub(crate) fn clear_all(&mut self) {
        self.destroyed += self.entry_count() as u64;
        self.slots.clear();
    }

    pub(crate) fn destroyed(&self) -> u64 {
        self.destroyed
    }

    pub(crate) fn reuse_misses(&self) -> u64 {
        self.reuse_misses
    }
}

/// Size bucket for pool reuse (06C.3 sub-rect): requests
/// round up to 64px multiples (min 64) so near-equal layer
/// sizes share entries. Content occupies the top-left
/// `valid_rect`; composite/mask/backdrop passes sample
/// with scaled UVs and margins are cleared transparent,
/// matching CPU layer-bounds semantics.
pub(crate) fn bucket_dim(v: u32) -> u32 {
    v.div_ceil(64) * 64
}

fn entry_bytes(width: u32, height: u32) -> usize {
    // color RGBA8 + scratch RGBA8 + depth D24S8 (4 bytes/px each).
    (width as usize) * (height as usize) * 12
}

fn create_entry(
    params: &TargetCreateParams<'_>,
    width: u32,
    height: u32,
    frame: u64,
) -> GpuResult<PoolTarget> {
    let ctx = params.ctx;
    let color = GpuImage::create_color_scratch(ctx, width, height, params.format)?;
    let depth = GpuImage::create_depth_target(ctx, width, height)?;
    let scratch = GpuImage::create_color_scratch(ctx, width, height, params.format)?;
    let bytes = color.bytes + depth.bytes + scratch.bytes;
    let mut fbs = [VK_NULL_HANDLE; 3];
    let mut made: Vec<VkFramebuffer> = Vec::new();
    let mut build = |which: usize, rp: VkRenderPass, attachments: &[VkImageView]| {
        create_framebuffer(ctx, rp, attachments, width, height).map(|fb| {
            made.push(fb);
            fbs[which] = fb;
        })
    };
    let result = (|| {
        build(0, params.rp_clear, &[color.view, depth.view])?;
        build(1, params.rp_load, &[color.view, depth.view])?;
        build(2, params.rp_text, &[scratch.view, depth.view, color.view])?;
        Ok(())
    })();
    if let Err(error) = result {
        if let Some(destroy) = params.destroy_fb {
            // SAFETY: framebuffers created above; no
            // submission ever referenced them.
            unsafe {
                for fb in made {
                    destroy(ctx.device, fb, std::ptr::null());
                }
            }
        }
        return Err(error);
    }
    Ok(PoolTarget {
        color,
        depth,
        scratch,
        fb_clear: fbs[0],
        fb_load: fbs[1],
        fb_text: fbs[2],
        rp_clear: params.rp_clear,
        rp_load: params.rp_load,
        rp_text: params.rp_text,
        final_layout: params.final_layout,
        width,
        height,
        format: params.format,
        bytes,
        scratch_layout: VK_IMAGE_LAYOUT_UNDEFINED,
        color_layout: VK_IMAGE_LAYOUT_UNDEFINED,
        state: TargetState::InUse,
        last_used: frame,
        device: ctx.device,
        destroy_fb: params.destroy_fb,
    })
}

/// Resolved per-target recording parameters (main target
/// or one pooled layer target). Pipeline handles are
/// resolved by the caller from the backend's current
/// format variants (same format for every target in a
/// frame: offscreen RGBA or the swapchain format).
pub(crate) struct RecordTarget {
    pub(crate) rp_clear: VkRenderPass,
    pub(crate) rp_load: VkRenderPass,
    pub(crate) rp_text: VkRenderPass,
    pub(crate) fb_clear: VkFramebuffer,
    pub(crate) fb_load: VkFramebuffer,
    pub(crate) fb_text: VkFramebuffer,
    pub(crate) color_image: VkImage,
    pub(crate) scratch_image: VkImage,
    /// View bound as the input attachment (the scratch).
    pub(crate) input_view: VkImageView,
    /// Where the tracked scratch layout lives.
    pub(crate) scratch_owner: ScratchOwner,
    /// Layout the color attachment ends a pass instance in
    /// (TransferSrc offscreen/pool, PresentSrc swapchain).
    pub(crate) final_layout: u32,
    /// Device-physical origin of pixel (0, 0) of this target.
    pub(crate) origin_x: i32,
    pub(crate) origin_y: i32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Layer targets clear transparent and blend text in
    /// premultiplied (encoded) space, like the CPU layer
    /// path; the main target clears to the frame background.
    pub(crate) is_layer: bool,
    /// Rect pipeline handle for this target's format.
    pub(crate) rect_pipeline: VkPipeline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScratchOwner {
    OffscreenMain,
    PresentMain,
    Pool(usize),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_entry(bytes: usize, state: TargetState) -> PoolTarget {
        PoolTarget {
            color: GpuImage::null_for_test(),
            depth: GpuImage::null_for_test(),
            scratch: GpuImage::null_for_test(),
            fb_clear: VK_NULL_HANDLE,
            fb_load: VK_NULL_HANDLE,
            fb_text: VK_NULL_HANDLE,
            rp_clear: VK_NULL_HANDLE,
            final_layout: 0,
            rp_load: VK_NULL_HANDLE,
            rp_text: VK_NULL_HANDLE,
            width: 4,
            height: 4,
            format: 44,
            bytes,
            scratch_layout: VK_IMAGE_LAYOUT_UNDEFINED,
            color_layout: VK_IMAGE_LAYOUT_UNDEFINED,
            state,
            last_used: 0,
            device: VK_NULL_HANDLE,
            destroy_fb: None,
        }
    }

    #[test]
    fn retirement_sweep_respects_frame_plus_three() {
        let mut pool = TargetPool::new();
        pool.insert(fake_entry(100, TargetState::InUse));
        pool.release(0, 10);
        assert_eq!(pool.bytes_pending(), 100);
        pool.sweep(12);
        assert_eq!(pool.bytes_retained(), 0, "not ready at frame+2");
        pool.sweep(13);
        assert_eq!(pool.bytes_retained(), 100, "free at frame+3");
        assert_eq!(pool.bytes_pending(), 0);
    }

    /// Retained layers and open plans keep slot indices, so an
    /// eviction must not move any other entry.
    #[test]
    fn eviction_keeps_the_index_of_other_targets() {
        let mut pool = TargetPool::with_limits(3, 1000);
        let small = pool.insert(fake_entry(100, TargetState::Free));
        let large = pool.insert(fake_entry(300, TargetState::Free));
        let pinned = pool.insert(fake_entry(200, TargetState::InUse));

        assert!(pool.make_room(500));
        assert!(pool.try_get(large).is_none(), "largest free one goes");
        assert_eq!(pool.get(small).bytes, 100);
        assert_eq!(pool.get(pinned).bytes, 200);
        assert_eq!(pool.entry_count(), 2);
        assert_eq!(pool.destroyed(), 1);

        assert_eq!(pool.insert(fake_entry(400, TargetState::InUse)), large);
        assert_eq!(pool.get(pinned).bytes, 200);
        pool.release(pinned, 5);
        assert_eq!(pool.bytes_pending(), 200);
        assert!(!pool.make_room(900), "used targets are never evicted");
        assert_eq!(pool.get(large).bytes, 400);
    }
}
