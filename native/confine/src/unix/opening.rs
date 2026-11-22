//! Opening a file the broker reads for the trusted core so that no symbolic
//! link anywhere in its path is followed, and saying where the file opened
//! actually lies, so that the broker judges the file it opened and not the
//! path it looked at a moment before (DEC-7471 item 2, decision 88).
//!
//! Linux: `openat2(2)` with `RESOLVE_NO_SYMLINKS`, which refuses a link at
//! any step of the path in the one call that opens it, and the opened
//! file's path from `/proc/self/fd` (`proc_pid_fd(5)`). macOS: `open(2)`
//! with `O_NOFOLLOW_ANY`, the same refusal, and the path from
//! `fcntl(F_GETPATH)`.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "file access: the broker's opener of files without links, the one way it opens a file for the core (DEC-7471 item 1)"
)]
#![expect(unsafe_code, reason = "openat2 on Linux and fcntl(F_GETPATH) on macOS, which the standard library does not offer")]

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

/// What is being opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening {
    /// An ordinary file, opened to read; without blocking, so that a pipe
    /// put in its place cannot hold the broker at its open.
    File,
    /// A folder, opened for its identity and its list of names.
    Folder,
}

/// `struct open_how` of `linux/openat2.h`, written here because the C
/// library's is marked non-exhaustive and cannot be built in safe code;
/// its size is held to the C library's below.
#[cfg(target_os = "linux")]
#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

#[cfg(target_os = "linux")]
const _: () = assert!(size_of::<OpenHow>() == size_of::<libc::open_how>(), "openat2's argument as the kernel reads it");

/// The mode a created file asks for, before the process's mask: what the
/// standard library's `File::create` asks for.
const CREATED_MODE: libc::mode_t = 0o666;

/// Opens `path`, which must be absolute, without following a symbolic link
/// at any step of it: a link anywhere refuses the open.
///
/// # Errors
/// When the path holds a link, is not of the kind asked for, or cannot be
/// opened.
pub fn open_without_links(path: &Path, opening: Opening) -> io::Result<File> {
    if !path.is_absolute() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a path opened without links is absolute"));
    }
    let kind = match opening {
        Opening::File => libc::O_NONBLOCK,
        Opening::Folder => libc::O_DIRECTORY,
    };
    open_at(None, path, libc::O_RDONLY | kind, 0)
}

/// Creates the file `name` in the open folder `folder`, or opens it to write
/// if it is there, without following a link and without leaving the folder:
/// `name` is one step, and a link in its place refuses the open (REQ-7503).
/// Nothing is truncated: the caller judges what opened first.
///
/// # Errors
/// When `name` is not one step, is a link, or cannot be opened.
pub fn create_in(folder: &File, name: &std::ffi::OsStr) -> io::Result<File> {
    let step = Path::new(name);
    let mut steps = step.components();
    if !matches!((steps.next(), steps.next()), (Some(std::path::Component::Normal(_)), None)) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a file created in a folder is named by one step"));
    }
    open_at(Some(folder), step, libc::O_WRONLY | libc::O_CREAT | libc::O_NONBLOCK, CREATED_MODE)
}

/// Opens `path`, relative to `folder` when there is one, with `flags` and no
/// link followed at any step: on Linux by `openat2` with
/// `RESOLVE_NO_SYMLINKS`, `RESOLVE_NO_MAGICLINKS` and, within a folder,
/// `RESOLVE_BENEATH`, and by `O_NOFOLLOW` alone on a kernel without
/// `openat2` (before 5.6), where the caller's check of the opened path is
/// what refuses a link at an earlier step (REQ-3286 item 1); on macOS by
/// `O_NOFOLLOW_ANY`.
fn open_at(folder: Option<&File>, path: &Path, flags: libc::c_int, mode: libc::mode_t) -> io::Result<File> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _};
    use std::os::unix::ffi::OsStrExt as _;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a path holding a zero byte"))?;
    let at = folder.map_or(libc::AT_FDCWD, File::as_raw_fd);
    // `O_NOFOLLOW` on Linux, where `openat2` may be missing and it is the
    // fallback's refusal of a link at the last step. Not on macOS: there
    // `O_NOFOLLOW_ANY` covers every step, the last among them, and the two
    // together are refused with `EINVAL` (measured on macOS 15.6, 23
    // November 2026), which failed every open.
    #[cfg(target_os = "linux")]
    let flags = flags | libc::O_CLOEXEC | libc::O_NOFOLLOW;
    #[cfg(not(target_os = "linux"))]
    let flags = flags | libc::O_CLOEXEC;
    #[cfg(target_os = "linux")]
    let descriptor = {
        let beneath = if folder.is_some() { libc::RESOLVE_BENEATH } else { 0 };
        let how = OpenHow {
            flags: u64::try_from(flags).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?,
            mode: u64::from(mode),
            resolve: libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS | beneath,
        };
        // SAFETY: `name` is a string ended by zero and `how` an `open_how` of
        // the size passed, both alive for the call, which reads them only;
        // `at` is the folder's open descriptor or the current folder's mark.
        let result = unsafe { libc::syscall(libc::SYS_openat2, at, name.as_ptr(), &raw const how, size_of::<OpenHow>()) };
        let mut descriptor = i32::try_from(result).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        if descriptor < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ENOSYS) {
            // SAFETY: as above; the mode is read only with `O_CREAT`.
            descriptor = unsafe { libc::openat(at, name.as_ptr(), flags, libc::c_uint::from(mode)) };
        }
        descriptor
    };
    #[cfg(target_os = "macos")]
    // SAFETY: `name` is a string ended by zero, alive for the call, `at` the
    // folder's open descriptor or the current folder's mark; the mode is
    // read only with `O_CREAT`.
    let descriptor = unsafe { libc::openat(at, name.as_ptr(), flags | libc::O_NOFOLLOW_ANY, libc::c_uint::from(mode)) };
    if descriptor < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call above returned this descriptor, open and owned by
    // nothing else.
    Ok(unsafe { File::from_raw_fd(descriptor) })
}

/// The path of the open file `file` as the system resolved it: where the
/// file opened lies, whatever path was looked at before.
///
/// # Errors
/// When the system will not say, or the file was removed since.
#[cfg(target_os = "linux")]
pub fn opened_path(file: &File) -> io::Result<PathBuf> {
    use std::os::fd::AsRawFd as _;
    // The broker is not confined, so `/proc` is there.
    let path = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
    // A removed file's link reads as its old path with this mark, which is
    // no path to judge.
    if !path.is_absolute() || path.as_os_str().as_encoded_bytes().ends_with(REMOVED_MARK) {
        return Err(io::Error::new(io::ErrorKind::NotFound, "the file opened has no path"));
    }
    Ok(path)
}

/// What `proc_pid_fd(5)` appends to the link of a file removed since it
/// was opened.
#[cfg(target_os = "linux")]
const REMOVED_MARK: &[u8] = b" (deleted)";

/// The path of the open file `file` as the system resolved it, by
/// `fcntl(F_GETPATH)`, which writes at most `MAXPATHLEN` bytes.
///
/// # Errors
/// When the system will not say.
#[cfg(target_os = "macos")]
pub fn opened_path(file: &File) -> io::Result<PathBuf> {
    use std::os::fd::AsRawFd as _;
    use std::os::unix::ffi::OsStrExt as _;
    /// `MAXPATHLEN` of `sys/param.h`, which `F_GETPATH` writes within.
    const MAXPATHLEN: usize = libc::PATH_MAX as usize;
    let mut buffer = vec![0_u8; MAXPATHLEN];
    // SAFETY: the descriptor is the one `file` owns, alive for the call, and
    // the buffer a live vector of `MAXPATHLEN` bytes, the most it writes.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let length = buffer.iter().position(|&byte| byte == 0).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
    buffer.truncate(length);
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(&buffer));
    if path.is_absolute() { Ok(path) } else { Err(io::Error::from(io::ErrorKind::InvalidData)) }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test")]
mod tests {
    use super::*;

    /// DEC-7471 item 2: a link at the last step or an earlier one refuses
    /// the open, and what opened says where it is.
    #[test]
    fn a_link_anywhere_refuses_the_open_and_the_opened_file_says_where_it_is() {
        let folder = std::env::current_exe().unwrap().parent().unwrap().join(format!("opening-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("real")).unwrap();
        let folder = folder.canonicalize().unwrap();
        std::fs::write(folder.join("real/file"), b"x").unwrap();
        std::os::unix::fs::symlink(folder.join("real"), folder.join("linked")).unwrap();
        std::os::unix::fs::symlink(folder.join("real/file"), folder.join("real/link")).unwrap();
        let opened = open_without_links(&folder.join("real/file"), Opening::File).unwrap();
        assert_eq!(opened_path(&opened).unwrap(), folder.join("real/file"));
        let opened = open_without_links(&folder.join("real"), Opening::Folder).unwrap();
        assert_eq!(opened_path(&opened).unwrap(), folder.join("real"));
        assert!(open_without_links(&folder.join("linked/file"), Opening::File).is_err(), "a link at an earlier step");
        assert!(open_without_links(&folder.join("real/link"), Opening::File).is_err(), "a link at the last step");
        assert!(open_without_links(&folder.join("linked"), Opening::Folder).is_err(), "a folder that is a link");
        assert!(open_without_links(&folder.join("real"), Opening::File).is_ok(), "a folder opens to read on Unix; its reader refuses it by its type");
        assert!(open_without_links(&folder.join("real/file"), Opening::Folder).is_err(), "a file is no folder");
        assert!(open_without_links(Path::new("relative"), Opening::File).is_err());
        let real = open_without_links(&folder.join("real"), Opening::Folder).unwrap();
        let made = create_in(&real, "made".as_ref()).unwrap();
        assert_eq!(opened_path(&made).unwrap(), folder.join("real/made"));
        assert!(create_in(&real, "link".as_ref()).is_err(), "a link in the name's place");
        for name in ["../escape", "a/b", "..", ".", "", "/abs"] {
            assert!(create_in(&real, name.as_ref()).is_err(), "{name}");
        }
        assert!(!folder.join("escape").exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
