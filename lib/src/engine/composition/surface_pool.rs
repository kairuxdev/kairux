//! Bounded reuse pool for intermediate layer surfaces.
//!
//! Policy (explicit, finite): at most `MAX_RETAINED_SURFACES`
//! buffers and `MAX_RETAINED_BYTES` of retained memory.
//! Checkout prefers an exact-size buffer, then reuses the
//! largest retained buffer (resized + cleared), then allocates.
//! Release drops the buffer when either cap would be exceeded.
//! Every checkout reports whether it was a reuse, so the
//! diagnostics count real reuse instead of estimating it.

use std::io;

use super::super::surface::RgbaSurface;

pub(crate) const MAX_RETAINED_SURFACES: usize = 4;
pub(crate) const MAX_RETAINED_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct SurfacePool {
    retained: Vec<RgbaSurface>,
    retained_bytes: usize,
    allocated: u64,
    reused: u64,
}

impl SurfacePool {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Takes a transparent-cleared surface of the exact
    /// physical size. Returns whether a retained buffer was
    /// reused.
    pub(crate) fn acquire(
        &mut self,
        width: usize,
        height: usize,
    ) -> io::Result<(RgbaSurface, bool)> {
        if let Some(index) = self
            .retained
            .iter()
            .position(|s| s.pixel_dimensions() == (width, height))
        {
            let mut surface = self.retained.swap_remove(index);
            self.retained_bytes -= surface.byte_len();
            surface.clear_transparent();
            self.reused += 1;
            return Ok((surface, true));
        }
        if let Some(index) = self
            .retained
            .iter()
            .enumerate()
            .max_by_key(|(_, s)| s.byte_len())
            .map(|(index, _)| index)
        {
            let mut surface = self.retained.swap_remove(index);
            self.retained_bytes -= surface.byte_len();
            surface.resize_physical(width, height)?;
            self.reused += 1;
            return Ok((surface, true));
        }
        self.allocated += 1;
        Ok((RgbaSurface::new_transparent_physical(width, height)?, false))
    }

    /// Returns a surface to the pool if both caps allow it;
    /// otherwise the buffer is dropped (memory freed).
    pub(crate) fn release(&mut self, surface: RgbaSurface) {
        let bytes = surface.byte_len();
        if self.retained.len() < MAX_RETAINED_SURFACES
            && self.retained_bytes + bytes <= MAX_RETAINED_BYTES
        {
            self.retained_bytes += bytes;
            self.retained.push(surface);
        }
    }

    pub(crate) fn allocated(&self) -> u64 {
        self.allocated
    }

    pub(crate) fn reused(&self) -> u64 {
        self.reused
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.retained_bytes
    }

    #[cfg(test)]
    pub(crate) fn retained_count(&self) -> usize {
        self.retained.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acquire_reuses_exact_then_resizes_largest() {
        let mut pool = SurfacePool::new();
        let (a, reused) = pool.acquire(10, 10).unwrap();
        assert!(!reused);
        pool.release(a);
        let (b, reused) = pool.acquire(10, 10).unwrap();
        assert!(reused, "exact-size hit must reuse");
        pool.release(b);
        let (c, reused) = pool.acquire(20, 5).unwrap();
        assert!(reused, "largest retained buffer is resized");
        assert_eq!(c.pixel_dimensions(), (20, 5));
        assert_eq!(pool.reused(), 2);
        assert_eq!(pool.allocated(), 1);
        pool.release(c);
    }

    #[test]
    fn retained_caps_are_enforced() {
        let mut pool = SurfacePool::new();
        for _ in 0..(MAX_RETAINED_SURFACES + 2) {
            let (surface, _) = pool.acquire(4, 4).unwrap();
            pool.release(surface);
        }
        assert!(pool.retained_count() <= MAX_RETAINED_SURFACES);
        assert!(pool.retained_bytes() <= MAX_RETAINED_BYTES);
    }

    #[test]
    fn reused_surface_is_transparent_cleared() {
        let mut pool = SurfacePool::new();
        let (mut surface, _) = pool.acquire(3, 3).unwrap();
        surface.set_premult(
            1,
            1,
            crate::core::Premultiplied::from_rgb(crate::Color(255, 0, 0)),
        );
        pool.release(surface);
        let (again, reused) = pool.acquire(3, 3).unwrap();
        assert!(reused);
        assert!(
            again
                .pixels()
                .iter()
                .all(|p| *p == crate::core::Premultiplied::TRANSPARENT),
            "reused buffers must start cleared"
        );
    }
}
