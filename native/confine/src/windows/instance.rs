//! The single-instance channel on Windows (DEC-1551 item 7): a named pipe
//! whose access list grants this user and SYSTEM alone, so no sandboxed
//! process and no other account opens it, and whose server a second start
//! believes only when it runs as this user (security review of 3 December
//! 2026, finding P05-1; TODO-7600 section 3). The pipe's name is known
//! from the user's name, so another account could make it first; the
//! check keeps a second start from handing that account what it opens.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: the single-instance channel's named pipe (DEC-7471 item 1)")]
#![expect(unsafe_code, reason = "the named pipe's calls, which the standard library does not offer (DEC-1551 item 7)")]

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _};
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
    PIPE_WAIT,
};

use super::descriptor::{User, UserAndSystem};
use super::handles::{Owned, last_error, wide};

/// The buffers the system gives one hand-over: what it carries is bounded
/// by `MAX_OPENING`, and a write beyond them waits for the reader.
const PIPE_BUFFER: u32 = 64 * 1024;

/// One end of a hand-over.
pub type Stream = File;

/// The running browser's end of the channel.
pub struct Instance {
    name: Vec<u16>,
    next: std::sync::Mutex<Option<Owned>>,
}

// SAFETY: the handle it holds is a kernel object's, which any thread may use, and the
// mutex gives it to one at a time.
unsafe impl Send for Instance {}
// SAFETY: as above.
unsafe impl Sync for Instance {}

fn create(name: &[u16], first: bool) -> io::Result<Owned> {
    let access = PIPE_ACCESS_DUPLEX | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
    // This user and SYSTEM, never the default list, which grants Everyone
    // and anonymous logons read (Microsoft, `CreateNamedPipeW`: "If
    // lpSecurityAttributes is NULL, the named pipe gets a default security
    // descriptor").
    let descriptor = UserAndSystem::new(None)?;
    let attributes = descriptor.attributes();
    // SAFETY: the name is a live, NUL-terminated wide string, and the security attributes
    // a live local naming the descriptor, alive for the call.
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            access,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            PIPE_BUFFER,
            PIPE_BUFFER,
            0,
            &raw const attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE { Err(last_error()) } else { Ok(Owned::new(handle)) }
}

/// Reaches the browser already running at the pipe `place`, believed only
/// when the process serving the pipe runs as this user.
///
/// # Errors
/// When none answers there, or the pipe is another account's
/// (`io::ErrorKind::PermissionDenied`).
pub fn connect(place: &Path) -> io::Result<Stream> {
    // The server may learn who connects, never act as this user
    // (Microsoft, `CreateFileW`, "Named pipes": a client that names no
    // quality of service lets the server impersonate it).
    let stream = OpenOptions::new().read(true).write(true).security_qos_flags(SECURITY_IDENTIFICATION).open(place)?;
    let server = server_of(stream.as_raw_handle() as HANDLE)?;
    // A server of another account refuses its process or its token to this
    // one, which is a refusal here too.
    let theirs = User::of_process(server).map_err(|error| io::Error::new(io::ErrorKind::PermissionDenied, format!("{SQUATTED}: {error}")))?;
    if !theirs.is(&User::own()?) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, SQUATTED));
    }
    Ok(stream)
}

/// What a refused pipe is said to be.
const SQUATTED: &str = "the single-instance pipe is served by another account, so nothing is handed to it";

/// The number of the process serving the pipe `pipe` (Microsoft,
/// `GetNamedPipeServerProcessId`).
fn server_of(pipe: HANDLE) -> io::Result<u32> {
    let mut server = 0_u32;
    // SAFETY: the handle is the client end the caller owns, alive for the call; the
    // number is written to a live local.
    if unsafe { GetNamedPipeServerProcessId(pipe, &raw mut server) } == 0 {
        return Err(last_error());
    }
    Ok(server)
}

impl Instance {
    /// Takes the pipe `place`, which only one browser holds.
    ///
    /// # Errors
    /// When it cannot be taken.
    pub fn bind(place: &Path) -> io::Result<Self> {
        let name = wide(place);
        // Taken already, which `FILE_FLAG_FIRST_PIPE_INSTANCE` reports as
        // access denied: said plainly, since another account may have made
        // it first (finding P05-1). It is not opened to find out whose it
        // is: that would be a hand-over of nothing to a browser of this
        // user's, which would log it as refused.
        let first = create(&name, true).map_err(|error| {
            if error.raw_os_error().and_then(|code| u32::try_from(code).ok()) == Some(ERROR_ACCESS_DENIED) {
                io::Error::new(
                    error.kind(),
                    format!("the pipe is taken, by this user's browser already running or by another account that made it first: {error}"),
                )
            } else {
                error
            }
        })?;
        Ok(Self { name, next: std::sync::Mutex::new(Some(first)) })
    }

    /// The next hand-over.
    ///
    /// # Errors
    /// When the channel fails.
    pub fn next(&self) -> io::Result<Stream> {
        let waiting = self.next.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        let pipe = match waiting {
            Some(pipe) => pipe,
            None => create(&self.name, false)?,
        };
        // SAFETY: the handle is the pipe made above, owned here, and a null overlapped
        // structure is a synchronous wait.
        if unsafe { ConnectNamedPipe(pipe.raw(), ptr::null_mut()) } == 0 {
            // SAFETY: reads this thread's last error, and touches no memory.
            let error = unsafe { GetLastError() };
            if error != ERROR_PIPE_CONNECTED {
                return Err(io::Error::from_raw_os_error(error.cast_signed()));
            }
        }
        // SAFETY: the handle is owned only by `pipe`, forgotten below so the file becomes
        // its one owner.
        let file = unsafe { File::from_raw_handle(pipe.raw() as _) };
        std::mem::forget(pipe);
        Ok(file)
    }
}
