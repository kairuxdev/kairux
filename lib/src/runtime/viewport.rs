//! Viewport entry points (ARQ-02 extraction): resize
//! events, physical-size changes and scroll requests
//! routed through the Runtime.

use super::*;

impl<A: Application> Runtime<A> {
    pub(super) fn resize_event(
        &mut self,
        width: usize,
        height: usize,
        density: f32,
    ) -> io::Result<EventOutcome> {
        let before = self.surface_snapshot();
        self.resize_with_density_f32(width, height, density)?;
        self.finish_surface_resize(before)
    }

    /// Applies authoritative native surface metrics
    /// (KCP.01B): the exact physical size and effective
    /// density reported by a native host, retaining the
    /// original physical dimensions instead of reconstructing
    /// them from rounded logical dimensions (the
    /// `Event::Resize` path's documented limitation at
    /// density > 1 with odd physical sizes).
    ///
    /// This is the single canonical path for native surface
    /// changes: CPU and GPU hosts derive the same
    /// [`SurfaceMetrics`] and neither interprets the resize
    /// separately. Unchanged metrics (duplicate native
    /// notifications) skip all rebuild work; changed metrics
    /// rebuild the root exactly once (KDX-R0.6 semantics,
    /// shared with the `Event::Resize` handler). While
    /// suspended, the change merges a rebuild invalidation
    /// for resume instead of building (existing M06.6
    /// contract via `resize_physical_with_density`).
    pub fn resize_surface(&mut self, surface: SurfaceMetrics) -> io::Result<EventOutcome> {
        surface.validate()?;
        let before = self.surface_snapshot();
        self.resize_physical_with_density(
            surface.physical_width(),
            surface.physical_height(),
            surface.density(),
        )?;
        self.finish_surface_resize(before)
    }

    /// Installs density provenance for diagnostics
    /// (KCP.01D, Linux host use). Diagnostic metadata
    /// only: the frame's applied metrics remain
    /// authoritative.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn set_density_source(&mut self, source: DensitySource) {
        self.density_source = source;
    }

    /// Installs the current monitor identity for
    /// diagnostics (KCP.01D, Linux host use), or `None`
    /// when the host cannot determine it.
    #[cfg(target_os = "linux")]
    pub(crate) fn set_display_monitor(&mut self, monitor: Option<String>) {
        self.display_monitor = monitor;
    }

    /// Keyboard-aware variant of [`Runtime::resize_surface`]
    /// (KCP.01G, Android host): applies exact surface metrics
    /// and, when they changed, rebuilds exactly once with
    /// the keyboard visibility already installed in the
    /// build snapshot, then runs the editor-reveal tail
    /// (same semantics as `rebuild_for_keyboard`). The
    /// caller renders after a reported-change outcome,
    /// matching the Linux resize flow. While suspended it
    /// merges a rebuild for resume without revealing, like
    /// the pre-existing suspended resize path.
    pub fn resize_surface_for_keyboard(
        &mut self,
        surface: SurfaceMetrics,
        keyboard_open: bool,
        now: Instant,
    ) -> io::Result<EventOutcome> {
        surface.validate()?;
        let before = self.surface_snapshot();
        self.resize_physical_with_density(
            surface.physical_width(),
            surface.physical_height(),
            surface.density(),
        )?;
        let after = self.surface_snapshot();
        let changed = before != after && self.is_active();
        if changed {
            self.keyboard_visible = keyboard_open;
            if !keyboard_open {
                self.keyboard_height = 0.0;
            }
            self.rebuild_root_forced().map_err(state_io)?;
            self.finish_keyboard_reveal(keyboard_open, now)?;
            return Ok(EventOutcome::new(true, true));
        }
        Ok(EventOutcome::new(changed, false))
    }

    fn surface_snapshot(&self) -> ((usize, usize), (usize, usize), f32) {
        (
            self.frame.dimensions(),
            self.frame.pixel_dimensions(),
            self.frame.density(),
        )
    }

    fn finish_surface_resize(
        &mut self,
        before: ((usize, usize), (usize, usize), f32),
    ) -> io::Result<EventOutcome> {
        let after = self.surface_snapshot();
        let changed = before != after && self.is_active();
        if changed {
            // Resize-only path: do NOT rebuild the root view immediately.
            // Interactive window drags emit many resize notifications; only
            // the next render() rebuilds the root once against the final
            // viewport (via `resize_pending`). The previous frame's pixels
            // stay in the surface buffer (resize_checked no longer clears
            // the whole surface), so there is no blank/background flash
            // between frames.
            self.resize_pending = true;
            return Ok(EventOutcome::new(true, false));
        }
        Ok(EventOutcome::new(changed, false))
    }

    /// Cancels the current press. Returns whether one was active.
    pub fn pointer_cancel(&mut self) -> bool {
        if !self.is_active() {
            return false;
        }
        // M05.1: cancelling the primary contact resolves its arena
        // (participants Cancelled, capture released) before hover.
        let cancelled = self.pointer_cancel_envelope(PointerId::PRIMARY);
        let had_hover = self.hovered_button.take().is_some();
        self.hover_since = None;
        self.hover_tooltip_announced = None;
        cancelled || had_hover
    }

    pub fn pressed_button(&self) -> Option<ButtonId> {
        self.frame.pressed_button()
    }

    /// Scrolls the container under the pointer. A positive delta moves down.
    pub fn scroll_vertical(&mut self, x: usize, y: usize, delta: isize) -> bool {
        if !self.is_active() {
            return false;
        }
        let Some(id) = self.frame.scroll_vertical_id(x, y, delta) else {
            return false;
        };
        self.keyboard_scroll.cancel_motion(id);
        true
    }

    pub fn resize(&mut self, width: usize, height: usize) -> io::Result<()> {
        self.ensure_not_terminated("resize")?;
        let before = (
            self.frame.dimensions(),
            self.frame.pixel_dimensions(),
            self.frame.density(),
        );
        self.frame.resize(width, height)?;
        self.after_resize(before);
        Ok(())
    }

    /// Legacy integer density (1× or 2×).
    pub fn resize_with_density(
        &mut self,
        width: usize,
        height: usize,
        density: usize,
    ) -> io::Result<()> {
        self.ensure_not_terminated("resize")?;
        let before = (
            self.frame.dimensions(),
            self.frame.pixel_dimensions(),
            self.frame.density(),
        );
        self.frame.resize_with_density(width, height, density)?;
        self.after_resize(before);
        Ok(())
    }

    /// Fractional density (`0 < density ≤ 8`, finite).
    pub fn resize_with_density_f32(
        &mut self,
        width: usize,
        height: usize,
        density: f32,
    ) -> io::Result<()> {
        self.ensure_not_terminated("resize")?;
        let before = (
            self.frame.dimensions(),
            self.frame.pixel_dimensions(),
            self.frame.density(),
        );
        self.frame.resize_with_density_f32(width, height, density)?;
        self.after_resize(before);
        Ok(())
    }

    /// Exact physical dimensions + fractional density
    /// (e.g. 1080×2400 at 2.75× without requiring integer logical sizes).
    pub fn resize_physical_with_density(
        &mut self,
        physical_width: usize,
        physical_height: usize,
        density: f32,
    ) -> io::Result<()> {
        self.ensure_not_terminated("resize")?;
        let before = (
            self.frame.dimensions(),
            self.frame.pixel_dimensions(),
            self.frame.density(),
        );
        self.frame
            .resize_physical_with_density(physical_width, physical_height, density)?;
        self.after_resize(before);
        Ok(())
    }

    fn after_resize(&mut self, before: ((usize, usize), (usize, usize), f32)) {
        let after = (
            self.frame.dimensions(),
            self.frame.pixel_dimensions(),
            self.frame.density(),
        );
        if before != after && self.lifecycle == LifecycleState::Suspended {
            // M06.6: a geometry change while suspended must
            // rebuild on resume, not merely repaint — the
            // root was built against the old viewport
            // (ctx.viewport(), LayoutBuilder allotments), so
            // a Paint-only flush would present that stale
            // root measured at the new size. Merging Rebuild
            // defers the work (nothing builds while suspended)
            // and the resume flush applies it once.
            self.merge_pending(Invalidation::Rebuild);
        }
    }
}
