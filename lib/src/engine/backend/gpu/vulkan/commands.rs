//! Command pool/buffer and fence plumbing for the offscreen
//! pipeline: one primary buffer, one fence, one frame in
//! flight. Submission waits on the previous fence at execute
//! time (never `vkDeviceWaitIdle` per frame in the render
//! path; the readback copy in `finish_frame` is the explicit
//! CPU-sync exception documented in the backend).

use std::ptr;

use super::ffi::*;
use super::instance::VulkanContext;
use super::loader::{GpuResult, check};

pub(crate) struct CommandResources {
    pub(crate) pool: VkCommandPool,
    pub(crate) buffer: VkCommandBuffer,
    pub(crate) fence: VkFence,
    pub(crate) submitted: bool,
    /// Successful `vkQueueSubmit` calls (diagnostics).
    submissions: u64,
    device: VkDevice,
    fns: CmdFns,
}

#[derive(Clone, Copy)]
struct CmdFns {
    destroy_pool: Option<super::loader::PFN_vkDestroyCommandPool>,
    free_buffers: Option<super::loader::PFN_vkFreeCommandBuffers>,
    destroy_fence: Option<super::loader::PFN_vkDestroyFence>,
}

impl CommandResources {
    pub(crate) fn create(ctx: &VulkanContext) -> GpuResult<Self> {
        // SAFETY: stack create-infos; checked results;
        // reverse cleanup on failure.
        unsafe {
            let lib = &ctx.lib;
            let pool_info = VkCommandPoolCreateInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
                p_next: ptr::null(),
                flags: VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
                queue_family_index: ctx.info.queue_family,
            };
            let mut pool: VkCommandPool = VK_NULL_HANDLE;
            let create_pool = lib.dev(&lib.create_command_pool, "vkCreateCommandPool")?;
            check(
                create_pool(ctx.device, &pool_info, ptr::null(), &mut pool),
                "vkCreateCommandPool",
            )?;
            let alloc_info = VkCommandBufferAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
                p_next: ptr::null(),
                command_pool: pool,
                level: VK_COMMAND_BUFFER_LEVEL_PRIMARY,
                command_buffer_count: 1,
            };
            let mut buffer: VkCommandBuffer = VK_NULL_HANDLE;
            let allocate = lib.dev(&lib.allocate_command_buffers, "vkAllocateCommandBuffers")?;
            let allocated = allocate(ctx.device, &alloc_info, &mut buffer);
            if allocated != VK_SUCCESS {
                if let Some(destroy) = lib.destroy_command_pool {
                    destroy(ctx.device, pool, ptr::null());
                }
                return Err(super::loader::GpuError::Vk(
                    allocated,
                    "vkAllocateCommandBuffers",
                ));
            }
            let fence_info = VkFenceCreateInfo {
                s_type: VK_STRUCTURE_TYPE_FENCE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
            };
            let mut fence: VkFence = VK_NULL_HANDLE;
            let create_fence = lib.dev(&lib.create_fence, "vkCreateFence")?;
            let fenced = create_fence(ctx.device, &fence_info, ptr::null(), &mut fence);
            if fenced != VK_SUCCESS {
                if let Some(free) = lib.free_command_buffers {
                    free(ctx.device, pool, 1, &buffer);
                }
                if let Some(destroy) = lib.destroy_command_pool {
                    destroy(ctx.device, pool, ptr::null());
                }
                return Err(super::loader::GpuError::Vk(fenced, "vkCreateFence"));
            }
            Ok(Self {
                pool,
                buffer,
                fence,
                submitted: false,
                submissions: 0,
                device: ctx.device,
                fns: CmdFns {
                    destroy_pool: lib.destroy_command_pool,
                    free_buffers: lib.free_command_buffers,
                    destroy_fence: lib.destroy_fence,
                },
            })
        }
    }

    /// Waits for the previous submission (if any) and resets
    /// the fence so the buffer can be re-recorded.
    pub(crate) fn wait_previous(&mut self, ctx: &VulkanContext) -> GpuResult<()> {
        if !self.submitted {
            return Ok(());
        }
        // SAFETY: fence was signaled by our last submit.
        unsafe {
            let wait = ctx.lib.dev(&ctx.lib.wait_for_fences, "vkWaitForFences")?;
            check(
                wait(ctx.device, 1, &self.fence, VK_TRUE, VK_TIMEOUT),
                "vkWaitForFences",
            )?;
            let reset = ctx.lib.dev(&ctx.lib.reset_fences, "vkResetFences")?;
            check(reset(ctx.device, 1, &self.fence), "vkResetFences")?;
        }
        self.submitted = false;
        Ok(())
    }

    /// Resets and begins the command buffer for recording.
    pub(crate) fn begin(&mut self, ctx: &VulkanContext) -> GpuResult<()> {
        // SAFETY: buffer is idle (previous fence waited).
        unsafe {
            let reset = ctx
                .lib
                .dev(&ctx.lib.reset_command_buffer, "vkResetCommandBuffer")?;
            check(reset(self.buffer, 0), "vkResetCommandBuffer")?;
            let begin = ctx
                .lib
                .dev(&ctx.lib.begin_command_buffer, "vkBeginCommandBuffer")?;
            let info = VkCommandBufferBeginInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
                p_next: ptr::null(),
                flags: VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
                p_inheritance_info: ptr::null(),
            };
            check(begin(self.buffer, &info), "vkBeginCommandBuffer")?;
            Ok(())
        }
    }

    pub(crate) fn submit(&mut self, ctx: &VulkanContext) -> GpuResult<()> {
        self.submit_with(ctx, None, 0, None)
    }

    /// Ends and submits with optional binary semaphores
    /// (swapchain acquire/render signaling). The fence still
    /// tracks completion for this slot.
    pub(crate) fn submit_with(
        &mut self,
        ctx: &VulkanContext,
        wait_semaphore: Option<VkSemaphore>,
        wait_stage: VkFlags,
        signal_semaphore: Option<VkSemaphore>,
    ) -> GpuResult<()> {
        // SAFETY: recording is balanced by the caller.
        unsafe {
            let end = ctx
                .lib
                .dev(&ctx.lib.end_command_buffer, "vkEndCommandBuffer")?;
            check(end(self.buffer), "vkEndCommandBuffer")?;
            let submit_info = VkSubmitInfo {
                s_type: VK_STRUCTURE_TYPE_SUBMIT_INFO,
                p_next: ptr::null(),
                wait_semaphore_count: wait_semaphore.is_some() as u32,
                p_wait_semaphores: wait_semaphore.as_ref().map_or(ptr::null(), |sem| sem),
                p_wait_dst_stage_mask: &wait_stage,
                command_buffer_count: 1,
                p_command_buffers: &self.buffer,
                signal_semaphore_count: signal_semaphore.is_some() as u32,
                p_signal_semaphores: signal_semaphore.as_ref().map_or(ptr::null(), |sem| sem),
            };
            let submit = ctx.lib.dev(&ctx.lib.queue_submit, "vkQueueSubmit")?;
            check(
                submit(ctx.queue, 1, &submit_info, self.fence),
                "vkQueueSubmit",
            )?;
        }
        self.submitted = true;
        self.submissions += 1;
        Ok(())
    }

    pub(crate) fn submissions(&self) -> u64 {
        self.submissions
    }
}

impl Drop for CommandResources {
    fn drop(&mut self) {
        // SAFETY: device idled before drop (backend contract).
        unsafe {
            if !self.fence.is_null() {
                if let Some(destroy) = self.fns.destroy_fence {
                    destroy(self.device, self.fence, ptr::null());
                }
                self.fence = VK_NULL_HANDLE;
            }
            if !self.buffer.is_null() {
                if let Some(free) = self.fns.free_buffers {
                    free(self.device, self.pool, 1, &self.buffer);
                }
                self.buffer = VK_NULL_HANDLE;
            }
            if !self.pool.is_null() {
                if let Some(destroy) = self.fns.destroy_pool {
                    destroy(self.device, self.pool, ptr::null());
                }
                self.pool = VK_NULL_HANDLE;
            }
        }
    }
}
