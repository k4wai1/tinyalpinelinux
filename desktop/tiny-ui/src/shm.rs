// SPDX-License-Identifier: GPL-3.0-or-later
//! `wl_shm` buffer allocation.
//!
//! Buffers live in an anonymous `memfd` (falling back to an unlinked file in
//! `$XDG_RUNTIME_DIR` on old kernels) and are memory-mapped read/write. The
//! compositor receives a duplicate of the fd through `wl_shm.create_pool`, so
//! the mapping only has to stay alive until the buffer is committed.

use std::ffi::CString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsFd, FromRawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use memmap2::{MmapMut, MmapOptions};
use wayland_client::protocol::{
    wl_buffer::WlBuffer,
    wl_shm::{Format, WlShm},
    wl_shm_pool::WlShmPool,
};
use wayland_client::{Dispatch, QueueHandle};

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct ShmBuffer {
    pub buffer: WlBuffer,
    pub width: u32,
    pub height: u32,
    map: MmapMut,
}

impl ShmBuffer {
    pub fn pixels_mut(&mut self) -> &mut [u8] {
        &mut self.map[..]
    }

    pub fn pixels(&self) -> &[u8] {
        &self.map[..]
    }
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

/// Allocate `width`×`height` ARGB8888 shared memory and expose it as a
/// `wl_buffer`.
pub fn create<D>(
    shm: &WlShm,
    qh: &QueueHandle<D>,
    width: u32,
    height: u32,
) -> io::Result<ShmBuffer>
where
    D: Dispatch<WlShm, ()> + Dispatch<WlShmPool, ()> + Dispatch<WlBuffer, ()> + 'static,
{
    if width == 0 || height == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "zero-sized shared buffer",
        ));
    }
    let stride = width.checked_mul(4).ok_or_else(zero_sized)?;
    let size = stride
        .checked_mul(height)
        .ok_or_else(zero_sized)? as usize;
    let file = create_anon_file(size)?;
    // SAFETY: the fd is private to this process, the length is fixed and the
    // mapping is only mutated through `&mut self`.
    let map = unsafe { MmapOptions::new().len(size).map_mut(&file)? };

    let pool = shm.create_pool(file.as_fd(), size as i32, qh, ());
    let buffer = pool.create_buffer(
        0,
        width as i32,
        height as i32,
        stride as i32,
        Format::Argb8888,
        qh,
        (),
    );
    pool.destroy();

    Ok(ShmBuffer {
        buffer,
        width,
        height,
        map,
    })
}

fn zero_sized() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "shared buffer too large")
}

fn create_anon_file(size: usize) -> io::Result<File> {
    let name = CString::new("tinyalpine-shm").expect("static string has no NUL");
    // SAFETY: the name is a valid NUL-terminated string and no flags are
    // invalid for memfd_create(2).
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if fd >= 0 {
        // SAFETY: `fd` was just returned by memfd_create and is owned here.
        let file = unsafe { File::from_raw_fd(fd) };
        file.set_len(size as u64)?;
        return Ok(file);
    }
    create_temp_file(size)
}

fn create_temp_file(size: usize) -> io::Result<File> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    for _ in 0..16 {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = base.join(format!(
            "tinyalpine-shm-{}-{}",
            std::process::id(),
            seq
        ));
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => {
                let _ = std::fs::remove_file(&path);
                file.set_len(size as u64)?;
                return Ok(file);
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a unique shm file",
    ))
}
