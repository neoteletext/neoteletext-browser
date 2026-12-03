//! Linux: memory the interface shares with its Wayland compositor, mapped
//! into the interface: a sealed memory file (`memfd_create(2)`), whose
//! descriptor the compositor is handed (`wl_shm.create_pool`). No POSIX
//! shared-memory object is made: that was the X server's, and X11 is not
//! supported (DEC-7604).
#![allow(unsafe_code, reason = "mapping shared memory, and reading it as pixels, has no safe interface: each block has its reason")]

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::ptr::NonNull;

use rustix::fs::{MemfdFlags, SealFlags};
use rustix::mm::{MapFlags, ProtFlags};

use crate::{BYTES_PER_PIXEL, Error};

/// A file of shared memory and its mapping, unmapped when dropped.
#[derive(Debug)]
pub struct Mapping {
    file: OwnedFd,
    pointer: NonNull<u32>,
    bytes: usize,
}

// SAFETY: the mapping is owned by this value alone, which is used from one
// thread at a time through `&mut self` or `&self`; the pointer is not
// shared otherwise.
unsafe impl Send for Mapping {}

/// A sealed memory file, for the Wayland compositor.
fn file() -> Result<OwnedFd, Error> {
    let file = rustix::fs::memfd_create(c"neoteletext", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)
        .map_err(|error| Error::new(format!("shared memory: {error}")))?;
    // The compositor may count on the memory never shrinking under it
    // (`wl_shm`'s description of the pool).
    rustix::fs::fcntl_add_seals(&file, SealFlags::SHRINK | SealFlags::SEAL).map_err(|error| Error::new(format!("sealing shared memory: {error}")))?;
    Ok(file)
}

impl Mapping {
    /// Shared memory of `pixels` pixels.
    pub fn new(pixels: usize) -> Result<Self, Error> {
        let bytes = pixels.checked_mul(BYTES_PER_PIXEL).filter(|&bytes| bytes > 0).ok_or_else(|| Error::new("shared memory of no pixels"))?;
        let file = file()?;
        rustix::fs::ftruncate(&file, u64::try_from(bytes).unwrap_or(u64::MAX)).map_err(|error| Error::new(format!("sizing shared memory: {error}")))?;
        let pointer = map(&file, bytes)?;
        Ok(Self { file, pointer, bytes })
    }

    /// Its size in bytes.
    pub const fn bytes(&self) -> usize {
        self.bytes
    }

    /// Grows it to hold `pixels` pixels, mapped again; the file is the same,
    /// so what the display server holds of it stays valid.
    pub fn grow(&mut self, pixels: usize) -> Result<(), Error> {
        let bytes = pixels.checked_mul(BYTES_PER_PIXEL).ok_or_else(|| Error::new("shared memory too large"))?;
        if bytes <= self.bytes {
            return Ok(());
        }
        rustix::fs::ftruncate(&self.file, u64::try_from(bytes).unwrap_or(u64::MAX)).map_err(|error| Error::new(format!("sizing shared memory: {error}")))?;
        let pointer = map(&self.file, bytes)?;
        // SAFETY: the old mapping was made by `map` with this length, and
        // nothing refers to it once this returns.
        unsafe { unmap(self.pointer, self.bytes) };
        self.pointer = pointer;
        self.bytes = bytes;
        Ok(())
    }

    /// The first `pixels` pixels.
    pub fn pixels(&self, pixels: usize) -> &[u32] {
        let pixels = pixels.min(self.bytes / BYTES_PER_PIXEL);
        // SAFETY: the mapping is `self.bytes` long, readable and aligned
        // for `u32` (a page), and lives as long as `self`; the display
        // server writes nothing into it.
        unsafe { std::slice::from_raw_parts(self.pointer.as_ptr(), pixels) }
    }

    /// The first `pixels` pixels, to draw into.
    pub fn pixels_mut(&mut self, pixels: usize) -> &mut [u32] {
        let pixels = pixels.min(self.bytes / BYTES_PER_PIXEL);
        // SAFETY: as above, and writable; `&mut self` makes this the only
        // reference into the mapping in this process. The display server
        // reads it only between a present and the wait the next frame
        // makes before drawing (`crate::wayland`).
        unsafe { std::slice::from_raw_parts_mut(self.pointer.as_ptr(), pixels) }
    }
}

impl AsFd for Mapping {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}

fn map(file: &OwnedFd, bytes: usize) -> Result<NonNull<u32>, Error> {
    // SAFETY: a new shared mapping of a file at least `bytes` long, at an
    // address the kernel chooses, so nothing already mapped is replaced.
    let pointer = unsafe { rustix::mm::mmap(std::ptr::null_mut(), bytes, ProtFlags::READ | ProtFlags::WRITE, MapFlags::SHARED, file, 0) }
        .map_err(|error| Error::new(format!("mapping shared memory: {error}")))?;
    NonNull::new(pointer.cast::<u32>()).ok_or_else(|| Error::new("mapping shared memory gave nothing"))
}

/// # Safety
/// `pointer` and `bytes` are a mapping `map` made, referred to by nothing.
unsafe fn unmap(pointer: NonNull<u32>, bytes: usize) {
    // SAFETY: the caller's.
    let _ = unsafe { rustix::mm::munmap(pointer.as_ptr().cast(), bytes) };
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the mapping is this value's, and ends with it.
        unsafe { unmap(self.pointer, self.bytes) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared memory holds the pixels written, grows without losing
    /// them, and is refused at no size.
    #[test]
    fn shared_memory_holds_what_is_drawn_and_grows() {
        let mut mapping = Mapping::new(16).unwrap();
        mapping.pixels_mut(16).iter_mut().enumerate().for_each(|(at, pixel)| *pixel = u32::try_from(at).unwrap());
        mapping.grow(1 << 20).unwrap();
        assert_eq!(mapping.bytes(), 4 << 20);
        assert!(mapping.pixels(16).iter().enumerate().all(|(at, &pixel)| pixel == u32::try_from(at).unwrap()), "kept across the growth");
        assert_eq!(mapping.pixels(usize::MAX).len(), 1 << 20, "never more than it holds");
        assert!(Mapping::new(0).is_err());
    }
}
