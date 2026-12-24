//! CPU presentation: frames are copied into shared memory
//! that the compositor reads and later releases.

use std::ffi::{c_char, c_int, c_uint, c_void};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::rc::Rc;

use super::protocol::{Kind, req};
use super::sys::{Arg, Connection, Proxy};
use crate::Color;

unsafe extern "C" {
    fn memfd_create(name: *const c_char, flags: c_uint) -> c_int;
    fn mmap(
        address: *mut c_void,
        length: usize,
        protection: c_int,
        flags: c_int,
        fd: c_int,
        offset: i64,
    ) -> *mut c_void;
    fn munmap(address: *mut c_void, length: usize) -> c_int;
}

const MFD_CLOEXEC: c_uint = 1;
const PROT_READ_WRITE: c_int = 1 | 2;
const MAP_SHARED: c_int = 1;
/// `wl_shm.format.xrgb8888`.
const FORMAT_XRGB8888: u32 = 1;

struct Buffer {
    connection: Rc<Connection>,
    proxy: Proxy,
    pixels: *mut u32,
    size: (usize, usize),
    /// The compositor may still read it.
    busy: bool,
}

impl Buffer {
    fn new(connection: &Rc<Connection>, shm: Proxy, size: (usize, usize)) -> io::Result<Self> {
        let too_large = || io::Error::other("the window is too large for Wayland shared memory");
        let count = size.0.checked_mul(size.1).ok_or_else(too_large)?;
        let bytes = count
            .checked_mul(4)
            .and_then(|bytes| i32::try_from(bytes).ok())
            .filter(|&bytes| bytes > 0)
            .ok_or_else(too_large)?;
        // SAFETY: C string; the result is checked, then owned.
        let fd = unsafe { memfd_create(c"kairux-frame".as_ptr(), MFD_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let file = unsafe { File::from_raw_fd(fd) };
        file.set_len(bytes as u64)?;
        // SAFETY: maps the whole file just sized.
        let pixels = unsafe {
            mmap(
                std::ptr::null_mut(),
                bytes as usize,
                PROT_READ_WRITE,
                MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if pixels as isize == -1 {
            return Err(io::Error::last_os_error());
        }
        let pool = connection.create(
            shm,
            req::SHM_CREATE_POOL,
            Kind::ShmPool,
            &[Arg::New, Arg::Fd(file.as_raw_fd()), Arg::Int(bytes)],
        );
        let proxy = connection.create(
            pool,
            req::POOL_CREATE_BUFFER,
            Kind::Buffer,
            &[
                Arg::New,
                Arg::Int(0),
                Arg::Int(size.0 as i32),
                Arg::Int(size.1 as i32),
                Arg::Int(size.0 as i32 * 4),
                Arg::Uint(FORMAT_XRGB8888),
            ],
        );
        // The buffer keeps the memory alive.
        connection.destroy(pool, req::POOL_DESTROY);
        Ok(Self {
            connection: connection.clone(),
            proxy,
            pixels: pixels.cast(),
            size,
            busy: false,
        })
    }

    fn write(&mut self, frame: &[Color]) {
        // SAFETY: the mapping holds width × height pixels, is
        // page-aligned, and is only written while released.
        let target =
            unsafe { std::slice::from_raw_parts_mut(self.pixels, self.size.0 * self.size.1) };
        for (slot, &Color(red, green, blue)) in target.iter_mut().zip(frame) {
            *slot = u32::from_be_bytes([0, red, green, blue]).to_le();
        }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.connection.destroy(self.proxy, req::BUFFER_DESTROY);
        // SAFETY: mapped by `new` with this length.
        unsafe { munmap(self.pixels.cast(), self.size.0 * self.size.1 * 4) };
    }
}

pub(super) struct Swapchain {
    connection: Rc<Connection>,
    shm: Proxy,
    buffers: Vec<Buffer>,
}

impl Swapchain {
    pub(super) fn new(connection: Rc<Connection>, shm: Proxy) -> Self {
        Self {
            connection,
            shm,
            buffers: Vec::new(),
        }
    }

    /// Attaches a copy of the frame; the caller commits.
    pub(super) fn attach(
        &mut self,
        surface: Proxy,
        size: (usize, usize),
        frame: &[Color],
    ) -> io::Result<()> {
        self.buffers
            .retain(|buffer| buffer.busy || buffer.size == size);
        let index = match self
            .buffers
            .iter()
            .position(|buffer| !buffer.busy && buffer.size == size)
        {
            Some(index) => index,
            None => {
                self.buffers
                    .push(Buffer::new(&self.connection, self.shm, size)?);
                self.buffers.len() - 1
            }
        };
        let buffer = &mut self.buffers[index];
        buffer.write(frame);
        buffer.busy = true;
        self.connection.request(
            surface,
            req::SURFACE_ATTACH,
            &[Arg::Object(buffer.proxy), Arg::Int(0), Arg::Int(0)],
        );
        self.connection.request(
            surface,
            req::SURFACE_DAMAGE_BUFFER,
            &[
                Arg::Int(0),
                Arg::Int(0),
                Arg::Int(size.0 as i32),
                Arg::Int(size.1 as i32),
            ],
        );
        Ok(())
    }

    pub(super) fn release(&mut self, proxy: Proxy) {
        if let Some(buffer) = self.buffers.iter_mut().find(|b| b.proxy == proxy) {
            buffer.busy = false;
        }
    }
}
