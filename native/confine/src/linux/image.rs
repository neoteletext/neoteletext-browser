//! A sealed memory file: the image the broker makes once and gives every
//! script host, which maps it copy-on-write (TODO-7704's copy-on-write
//! image; `sandboxing.md` section 17.5). Sealed before any helper holds
//! it, so that no helper can change what the others map, nor its size,
//! nor its seals.

#![expect(unsafe_code, reason = "memfd_create, fcntl's seals, sysconf and mmap, which the standard library does not offer (requirement 10.12; TODO-7704)")]

use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd, RawFd};
use std::os::unix::fs::FileExt as _;

/// The seals every image carries (`memfd_create(2)`, `fcntl(2)` "File
/// Sealing"): no write by any means, no shrinking and no growing, and no
/// change to the seals themselves.
const SEALS: libc::c_int = libc::F_SEAL_SEAL | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_WRITE;

/// The image's name, which `/proc/<pid>/maps` shows as `memfd:` and this.
const NAME: &std::ffi::CStr = c"neoteletext-shared-image";

/// An image: a memory file with every seal in [`SEALS`].
#[derive(Debug)]
pub(crate) struct Image {
    file: File,
    length: usize,
}

impl Image {
    /// A new image of `length` bytes, zeros but for `runs` (each an offset
    /// and its bytes), sealed.
    pub(crate) fn make<'a>(length: usize, runs: impl IntoIterator<Item = (usize, &'a [u8])>) -> io::Result<Self> {
        let flags = libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING;
        // Never executable (Linux 6.3, `MFD_NOEXEC_SEAL`); a kernel before
        // it refuses the flag, and no helper can run a file in any case
        // (`execve` and `execveat` are refused in every role).
        // SAFETY: `memfd_create` reads the name, a C string that lives
        // through the call, and makes a descriptor; it touches no other memory.
        let mut descriptor = unsafe { libc::memfd_create(NAME.as_ptr(), flags | libc::MFD_NOEXEC_SEAL) };
        if descriptor == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::EINVAL) {
            // SAFETY: as above.
            descriptor = unsafe { libc::memfd_create(NAME.as_ptr(), flags) };
        }
        if descriptor == -1 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: it was just made, and nothing else owns it.
        let file = File::from(unsafe { OwnedFd::from_raw_fd(descriptor) });
        file.set_len(u64::try_from(length).map_err(|_| io::ErrorKind::InvalidInput)?)?;
        for (offset, bytes) in runs {
            if offset.checked_add(bytes.len()).is_none_or(|end| end > length) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "a run lies outside the image"));
            }
            file.write_all_at(bytes, u64::try_from(offset).map_err(|_| io::ErrorKind::InvalidInput)?)?;
        }
        // SAFETY: `fcntl` with F_ADD_SEALS takes integers and touches no memory.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, SEALS) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Self::sealed(file)
    }

    /// The image `descriptor` holds, refused unless it is a memory file
    /// with every seal in [`SEALS`]: what a helper was given.
    pub(crate) fn inherited(descriptor: OwnedFd) -> io::Result<Self> {
        Self::sealed(File::from(descriptor))
    }

    /// `file` as an image, if every seal is on it.
    fn sealed(file: File) -> io::Result<Self> {
        // SAFETY: `fcntl` with F_GET_SEALS takes integers and touches no
        // memory; a descriptor that is not a memory file answers EINVAL.
        let seals = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GET_SEALS) };
        if seals == -1 {
            return Err(io::Error::last_os_error());
        }
        if seals & SEALS != SEALS {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "the image is not sealed against change"));
        }
        let length = usize::try_from(file.metadata()?.len()).map_err(|_| io::ErrorKind::InvalidData)?;
        Ok(Self { file, length })
    }

    /// Its length in bytes.
    pub(crate) const fn length(&self) -> usize {
        self.length
    }

    /// Its descriptor's number, for a helper's start.
    pub(crate) fn raw(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    /// Maps the image privately over `region`, which must start on a page
    /// and be exactly as long as the image, a whole number of pages: its
    /// pages then read the image, shared with every other process that
    /// mapped it, until this process writes one, which then becomes this
    /// process's own copy. The image itself never changes.
    ///
    /// Afterwards `region` holds the image's bytes, as if they had been
    /// copied in. On an error it holds either what it held or zeros.
    pub(crate) fn overlay(&self, region: &mut [u8]) -> io::Result<()> {
        // SAFETY: `sysconf` reads a system value and touches no memory.
        let page = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).map_err(|_| io::Error::last_os_error())?;
        let length = region.len();
        if page == 0 || length != self.length || length == 0 || !length.is_multiple_of(page) || !region.as_ptr().addr().is_multiple_of(page) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "the region is not the image's whole pages"));
        }
        let at = region.as_mut_ptr().cast::<libc::c_void>();
        let protection = libc::PROT_READ | libc::PROT_WRITE;
        // SAFETY: `region` is a unique borrow of `length` bytes starting on
        // a page, and `length` is whole pages, so the pages replaced hold
        // nothing but `region`'s bytes and nothing else refers to them while
        // the borrow lasts. The new mapping is private, readable and
        // writable, as memory a `&mut [u8]` names must be, and backed by a
        // file of exactly `length` bytes, so no access through it can fall
        // past the file's end. Replacing the pages is to the program what
        // writing the image's bytes into `region` would be.
        let mapped = unsafe { libc::mmap(at, length, protection, libc::MAP_PRIVATE | libc::MAP_FIXED, self.file.as_raw_fd(), 0) };
        if mapped == at {
            return Ok(());
        }
        let error = if mapped == libc::MAP_FAILED { io::Error::last_os_error() } else { io::Error::other("the image was mapped elsewhere") };
        // A failed fixed mapping may already have taken the old pages
        // away: fresh zeroed ones are put back, so that `region` is memory
        // again. If even that fails, the process cannot go on safely.
        // SAFETY: as above, with anonymous memory in place of the file.
        let restored = unsafe { libc::mmap(at, length, protection, libc::MAP_PRIVATE | libc::MAP_FIXED | libc::MAP_ANONYMOUS, -1, 0) };
        if restored != at {
            std::process::abort();
        }
        Err(error)
    }
}
