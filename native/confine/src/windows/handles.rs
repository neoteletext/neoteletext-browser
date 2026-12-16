//! The Win32 handles and SIDs the sandbox makes, each freed when dropped,
//! and the handles passed to the trusted core (decision 56).

#![expect(unsafe_code, reason = "the Win32 calls that create a confined process (requirement 10.12, decision 52)")]

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::FromRawHandle as _;
use std::ptr;
use std::sync::{Mutex, MutexGuard, PoisonError};

use windows_sys::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, GetLastError, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, LocalFree, PSID, SetHandleInformation,
};
#[cfg(test)]
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows_sys::Win32::Security::{FreeSid, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_NAME_NORMALIZED, GetFileInformationByHandle, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// A handle closed when dropped.
pub(super) struct Owned(HANDLE);

impl Owned {
    /// Owns `handle`, to close it when dropped.
    pub(super) fn new(handle: HANDLE) -> Self {
        Self(handle)
    }

    /// The handle, still owned by this value.
    pub(super) fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        if self.0 != 0 && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: a handle this value owns, valid and closed once, here.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// A SID from its text, freed when dropped.
pub(super) struct Sid(PSID);

impl Sid {
    /// The SID, still owned by this value.
    pub(super) fn raw(&self) -> PSID {
        self.0
    }

    pub(super) fn parse(text: &str) -> io::Result<Self> {
        let mut sid: PSID = ptr::null_mut();
        // SAFETY: the text is NUL-terminated and alive for the call; the SID is written to a
        // live local and owned by the `Sid` returned.
        if unsafe { ConvertStringSidToSidW(wide(text).as_ptr(), &raw mut sid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(sid))
    }
}

impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: ConvertStringSidToSidW allocated this SID; it is freed once, here.
        unsafe { LocalFree(self.0.cast()) };
    }
}

/// A SID of an `AppContainer`, freed with `FreeSid`.
pub(super) struct ContainerSid(PSID);

impl ContainerSid {
    /// Owns `sid`, which the container calls allocated.
    pub(super) fn new(sid: PSID) -> Self {
        Self(sid)
    }

    /// The SID, still owned by this value.
    pub(super) fn raw(&self) -> PSID {
        self.0
    }
}

impl Drop for ContainerSid {
    fn drop(&mut self) {
        // SAFETY: the container calls allocated this SID, to be freed with FreeSid; once, here.
        unsafe { FreeSid(self.0) };
    }
}

/// The longest SID as text, with its terminating NUL: the SDK's
/// `SECURITY_MAX_SID_STRING_CHARACTERS` (`winnt.h`), `2 + 4 + 15 +
/// (11 * SID_MAX_SUB_AUTHORITIES) + 1`, 187.
#[cfg(test)]
const MAX_SID_TEXT: usize = 2 + 4 + 15 + 11 * SID_MAX_SUB_AUTHORITIES + 1;
/// The most sub-authorities a SID has (`SID_MAX_SUB_AUTHORITIES`, `winnt.h`).
pub(super) const SID_MAX_SUB_AUTHORITIES: usize = 15;

/// `sid` in its text form, `S-1-...`, which the tests read access lists
/// by.
#[cfg(test)]
pub(super) fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text: *mut u16 = ptr::null_mut();
    // SAFETY: `sid` is a valid SID its owner keeps alive for the call; the text is
    // allocated by the call into a live local and freed below.
    if unsafe { ConvertSidToStringSidW(sid, &raw mut text) } == 0 {
        return Err(last_error());
    }
    let mut units = Vec::new();
    for index in 0..MAX_SID_TEXT {
        // SAFETY: the call wrote a NUL-terminated string of at most MAX_SID_TEXT units,
        // and reading stops at its NUL.
        let unit = unsafe { *text.add(index) };
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    // SAFETY: ConvertSidToStringSidW allocated the text with LocalAlloc; it is freed once, here.
    unsafe { LocalFree(text.cast()) };
    String::from_utf16(&units).map_err(|_| io::ErrorKind::InvalidData.into())
}

/// `text` as a zero-terminated UTF-16 string.
pub(super) fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

/// The last error, as an `io::Error`.
pub(super) fn last_error() -> io::Error {
    // SAFETY: GetLastError takes nothing and reads this thread's last error.
    io::Error::from_raw_os_error(i32::try_from(unsafe { GetLastError() }).unwrap_or(0))
}

/// A pipe, neither end inherited (security review of 3 December 2026,
/// finding P07-2; TODO-7600 section 4). Both ends used to be made
/// inheritable, and stayed so until the broker cleared its own and closed
/// the helper's, so a program the broker started meanwhile on another
/// thread through the standard library, the file chooser, which inherits
/// every inheritable handle (`CreateProcessW` with `bInheritHandles` and no
/// handle list), held copies of a helper's pipes for as long as its dialog
/// was open. The helper's ends are made inheritable only by `Inheritable`,
/// for the one call that starts it.
pub(super) fn pipe() -> io::Result<(Owned, Owned)> {
    let mut read: HANDLE = 0;
    let mut write: HANDLE = 0;
    let attributes =
        SECURITY_ATTRIBUTES { nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(0), lpSecurityDescriptor: ptr::null_mut(), bInheritHandle: 0 };
    // SAFETY: both handles are written to live locals and owned by `Owned`; the security
    // attributes are a live local.
    if unsafe { CreatePipe(&raw mut read, &raw mut write, &raw const attributes, 0) } == 0 {
        return Err(last_error());
    }
    Ok((Owned(read), Owned(write)))
}

/// Held while any handle of the broker is inheritable: by a confined start
/// from the moment it makes the helper's handles inheritable until it has
/// cleared them again, and by every other start the broker makes
/// (`start_beside_helpers`), so that no program started through the
/// standard library inherits a helper's pipes. Nothing it guards is left
/// half done by a panic: `Inheritable` clears the flags as it unwinds.
static STARTING: Mutex<()> = Mutex::new(());

/// Waits for the turn to start a process, and holds it.
pub(super) fn starting() -> MutexGuard<'static, ()> {
    STARTING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The helper's handles, inheritable while this value lives: the handle
/// list of a confined start (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`) takes
/// only inheritable handles (Microsoft, `UpdateProcThreadAttribute`: "These
/// handles must be created as inheritable handles"). Made and dropped
/// under `starting`.
pub(super) struct Inheritable<'handles>(&'handles [HANDLE]);

impl<'handles> Inheritable<'handles> {
    /// Makes each of `handles` inheritable until the value is dropped.
    pub(super) fn make(handles: &'handles [HANDLE]) -> io::Result<Self> {
        // Made first, so that a failure part of the way clears those done.
        let made = Self(handles);
        for handle in handles {
            // SAFETY: each handle is a pipe end the caller made and owns for this
            // value's life.
            if unsafe { SetHandleInformation(*handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
                return Err(last_error());
            }
        }
        Ok(made)
    }
}

impl Drop for Inheritable<'_> {
    fn drop(&mut self) {
        for handle in self.0 {
            // SAFETY: as in `make`; a handle that cannot be cleared is closed by its owner
            // a few statements on, before the turn is given up for long.
            unsafe { SetHandleInformation(*handle, HANDLE_FLAG_INHERIT, 0) };
        }
    }
}

/// Duplicates `file`'s handle into the process `into` and returns its
/// value there, for the broker to send the core (decision 56).
pub(crate) fn duplicate_into(file: &File, into: HANDLE) -> io::Result<u64> {
    use std::os::windows::io::AsRawHandle as _;
    let mut theirs: HANDLE = 0;
    // SAFETY: the source is the handle `file` owns, alive for the call; `into` is the
    // core's process handle, owned by the caller's `Process`; the copy's value is
    // written to a live local and belongs to that process.
    if unsafe { DuplicateHandle(GetCurrentProcess(), file.as_raw_handle() as HANDLE, into, &raw mut theirs, 0, 0, DUPLICATE_SAME_ACCESS) } == 0 {
        return Err(last_error());
    }
    u64::try_from(theirs).map_err(|_| io::ErrorKind::InvalidData.into())
}

/// The file of a handle value the broker duplicated into this process.
pub(crate) fn file_from_handle_value(value: u64) -> io::Result<File> {
    let handle = HANDLE::try_from(value).map_err(|_| io::ErrorKind::InvalidData)?;
    if handle == 0 || handle == INVALID_HANDLE_VALUE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // The broker made this handle for this process and sent its value
    // once; it is ours alone to own.
    // SAFETY: the broker made this handle for this process with DuplicateHandle and sent
    // its value once over the channel, so nothing else here owns it; 0 and
    // INVALID_HANDLE_VALUE are refused above. The broker is the trusted side (decision 56).
    Ok(unsafe { File::from_raw_handle(handle as _) })
}

/// The longest path Windows gives a file, in UTF-16 units: the extended
/// path's limit (Microsoft's "Maximum Path Length Limitation": about 32,767
/// characters), with room for the zero that ends it.
const MOST_PATH_UNITS: usize = 32_768;
/// The first buffer tried, which holds every ordinary path at once.
const FIRST_PATH_UNITS: usize = 512;

/// The path of the open file `file` as the system resolved it, every link
/// and junction on the way followed: `\\?\C:\...`, the form
/// `std::fs::canonicalize` gives, which is built on the same call. A path
/// that differs from the one opened means a reparse point stood somewhere
/// in it when it was opened (TODO-1278 item 1).
pub(crate) fn final_path_of(file: &File) -> io::Result<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt as _;
    use std::os::windows::io::AsRawHandle as _;
    let mut buffer = vec![0_u16; FIRST_PATH_UNITS];
    loop {
        let room = u32::try_from(buffer.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: the handle is the one `file` owns, alive for the call, and the buffer a
        // live vector of `room` units, which the call writes within.
        let written = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle() as HANDLE, buffer.as_mut_ptr(), room, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS) };
        let written = usize::try_from(written).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        if written == 0 {
            return Err(last_error());
        }
        // Too small: `written` is the room needed, with the ending zero.
        if written >= buffer.len() {
            if written > MOST_PATH_UNITS {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "a path longer than Windows gives"));
            }
            buffer.resize(written, 0);
            continue;
        }
        buffer.truncate(written);
        return Ok(std::path::PathBuf::from(std::ffi::OsString::from_wide(&buffer)));
    }
}

/// The volume and file index of the open file `file`, what names it whatever
/// its path (DEC-1551 item 1).
pub(crate) fn identity_of(file: &File) -> io::Result<(u64, u64)> {
    let information = information_of(file)?;
    Ok((u64::from(information.dwVolumeSerialNumber), (u64::from(information.nFileIndexHigh) << 32) | u64::from(information.nFileIndexLow)))
}

/// How many names the open file `file` has: more than one is a hard link
/// (REQ-3286 item 4).
pub(crate) fn links_of(file: &File) -> io::Result<u64> {
    information_of(file).map(|information| u64::from(information.nNumberOfLinks))
}

/// What `GetFileInformationByHandle` says of the open file `file`.
fn information_of(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    use std::os::windows::io::AsRawHandle as _;
    // SAFETY: every field is an integer, for which zero is a value.
    let mut information: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is the one `file` owns, alive for the call, and the structure a
    // live local the call only writes.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &raw mut information) } == 0 {
        return Err(last_error());
    }
    Ok(information)
}
