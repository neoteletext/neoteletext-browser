//! The interface's and the sound helper's own process namespace (DEC-7471
//! item 6, REQ-7508): in it they are alone, and the `/proc` mounted for
//! them shows no other process. Without it either could read every
//! process's command line under `/proc/<pid>/cmdline`, which the kernel
//! gives any reader (`proc_pid_cmdline(5)`), and list every process the
//! user runs. A process namespace takes effect only for the children of the
//! process that made it (`pid_namespaces(7)`), so the helper forks once:
//! the child, process 1 of the new namespace, goes on to be the helper;
//! the parent, the process the broker started and knows, waits for it,
//! holding nothing, and ends as it ends.
#![expect(unsafe_code, reason = "fork, waitpid, mount and close_range, which the standard library does not offer (requirement 10.12)")]

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd, RawFd};

use crate::Role;

/// Where the new namespace's process file system is mounted, over the
/// system's (`proc(5)`).
const PROC: &str = "/proc";
/// The exit code of a waiter whose child ended by a signal it could not
/// pass on, as a shell reports one (128 and the signal's number).
const SIGNALLED_BASE: i32 = 128;
/// The exit code of a waiter that could not confine itself or wait.
const WAITER_FAILED: i32 = 1;

/// The result of a system call that returns -1 and sets `errno`.
fn checked(result: libc::c_long) -> io::Result<libc::c_long> {
    if result < 0 { Err(io::Error::last_os_error()) } else { Ok(result) }
}

/// A descriptor that refers to this process (`pidfd_open(2)`): the child
/// polls it to see whether its parent ended before the child asked to end
/// with it.
fn own_process() -> io::Result<OwnedFd> {
    let pid = libc::c_long::from(std::process::id());
    #[expect(clippy::disallowed_methods, reason = "system call: pidfd_open of this process, which opens no file (DEC-7471 item 6)")]
    // SAFETY: pidfd_open takes a process number and flags, integers only.
    let result = checked(unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) })?;
    let descriptor = RawFd::try_from(result).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    // SAFETY: the kernel just returned this descriptor, which nothing else
    // holds.
    Ok(unsafe { OwnedFd::from_raw_fd(descriptor) })
}

/// Whether the process `process` refers to has ended: its descriptor is
/// readable then (`pidfd_open(2)`). Asked without waiting.
fn ended(process: &OwnedFd) -> bool {
    let mut watched = libc::pollfd { fd: process.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: poll reads and writes the one pollfd it is given, alive for
    // the call; a zero timeout returns at once.
    let ready = unsafe { libc::poll(&raw mut watched, 1, 0) };
    ready != 0
}

/// Mounts the process file system of the namespace the caller is in over
/// `/proc` (`proc(5)`): no set-user-ID programs, devices or programs run
/// from it, as the system mounts its own.
fn mount_proc() -> io::Result<()> {
    let source = CString::new("proc").map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let target = CString::new(PROC).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let flags = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
    // SAFETY: every pointer is to a NUL-terminated string alive for the
    // call; the data may be null (mount(2)).
    let result = unsafe { libc::mount(source.as_ptr(), target.as_ptr(), source.as_ptr(), flags, std::ptr::null()) };
    checked(libc::c_long::from(result)).map(drop)
}

/// Goes on as process 1 of the namespace the caller made with
/// `CLONE_NEWPID`, with a `/proc` that shows only it. The caller, the
/// process the broker started, never returns from here: it waits for its
/// child and ends as the child ends. Called with one thread, before any
/// other is started, as `fork` in a process of several would leave the
/// child with locks held by threads that are not there.
pub(super) fn own_processes() -> Result<(), String> {
    let parent = own_process().map_err(|error| format!("cannot refer to itself: {error}"))?;
    // SAFETY: the process has one thread here (the helpers confine
    // themselves first thing in `main`), so the child is a whole copy.
    let child = unsafe { libc::fork() };
    if child < 0 {
        return Err(format!("cannot start its child: {}", io::Error::last_os_error()));
    }
    if child > 0 {
        drop(parent);
        wait_for(child);
    }
    // The child: ended with its parent, as the parent is with the broker
    // (finding F-34); `fork` clears the signal in the child. A parent that
    // ended before the signal was set would leave the child running with
    // no one to end it, so the parent is looked at after.
    // SAFETY: prctl with PR_SET_PDEATHSIG takes integer arguments only.
    if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) } != 0 {
        return Err(format!("cannot end with its waiter: {}", io::Error::last_os_error()));
    }
    if ended(&parent) {
        return Err(String::from("its waiter ended before it was confined"));
    }
    drop(parent);
    mount_proc().map_err(|error| format!("cannot mount its own {PROC}: {error}"))
}

/// The waiter: it closes every descriptor it holds, so that it holds
/// nothing the helper was given, confines itself as a decoder, and waits
/// for its child, then ends as the child ended. It never returns.
fn wait_for(child: libc::pid_t) -> ! {
    #[expect(clippy::disallowed_methods, reason = "system call: close_range, which closes the waiter's descriptors and opens no file (DEC-7471 item 6)")]
    // SAFETY: close_range takes integers only; it closes this process's
    // descriptors, none of which is used from here on.
    let _ = unsafe { libc::syscall(libc::SYS_close_range, 0, libc::c_uint::MAX, 0) };
    if super::confine_waiter().is_err() {
        // SAFETY: kill takes integers only; the child is this process's own.
        unsafe { libc::kill(child, libc::SIGKILL) };
    }
    let mut status: libc::c_int = 0;
    loop {
        // SAFETY: waitpid writes the status to the local, alive for the
        // call.
        let result = unsafe { libc::waitpid(child, &raw mut status, 0) };
        if result == child {
            break;
        }
        if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            // SAFETY: _exit takes an integer and ends the process.
            unsafe { libc::_exit(WAITER_FAILED) };
        }
    }
    if libc::WIFSIGNALED(status) {
        let signal = libc::WTERMSIG(status);
        // The same signal, so the broker sees the helper ended as it did.
        // SAFETY: signal and raise take integers; the default action of a
        // signal that ends a process ends this one.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
            libc::_exit(SIGNALLED_BASE.saturating_add(signal));
        }
    }
    // SAFETY: _exit takes an integer and ends the process.
    unsafe { libc::_exit(libc::WEXITSTATUS(status)) }
}

/// Whether `role` runs in a process namespace of its own: the two helpers
/// that read the system's folders and `/proc` at all (REQ-7508). The other
/// roles may read nothing under `/proc` (`paths`).
pub(super) fn has_own_processes(role: Role) -> bool {
    matches!(role, Role::Interface | Role::Sound)
}
