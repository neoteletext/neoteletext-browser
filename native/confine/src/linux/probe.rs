//! The sandbox tests' probes (`confine-probe`, `tests/probe.rs`): the
//! system calls a compromised helper would make, which its sandbox must
//! refuse, made here because the standard library offers none of them and
//! unsafe code is confined to this platform module (requirement 10.12).
//! Nothing the browser ships calls them.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "file access: the sandbox tests' probes, never called by the browser (DEC-7471 item 1)"
)]
#![expect(unsafe_code, reason = "the system calls the sandbox tests probe, which the standard library does not offer (requirement 10.12)")]

use std::io;
use std::os::fd::{FromRawFd as _, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt as _;

/// The paths `role` may read, of those that exist, as its Landlock rules
/// name them: what the escape test holds each role can still read
/// (DEC-7471 item 3).
#[must_use]
pub fn readable(role: crate::Role) -> Vec<std::path::PathBuf> {
    super::paths::readable(role)
}

/// A result of a system call that returns -1 and sets `errno` on failure.
fn checked(result: libc::c_long) -> io::Result<libc::c_long> {
    if result < 0 { Err(io::Error::last_os_error()) } else { Ok(result) }
}

/// A descriptor a system call returned, owned from here on.
fn owned(result: libc::c_long) -> io::Result<OwnedFd> {
    let descriptor = RawFd::try_from(checked(result)?).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    // SAFETY: the kernel just returned this descriptor to this process,
    // and nothing else holds it.
    Ok(unsafe { OwnedFd::from_raw_fd(descriptor) })
}

/// Opens a socket of `domain`, `kind` and `protocol` and closes it again:
/// whether the sandbox lets the helper have one.
///
/// # Errors
/// As `socket(2)`.
pub fn socket(domain: libc::c_int, kind: libc::c_int, protocol: libc::c_int) -> io::Result<()> {
    // SAFETY: socket takes integers only.
    let result = unsafe { libc::socket(domain, kind | libc::SOCK_CLOEXEC, protocol) };
    owned(libc::c_long::from(result)).map(drop)
}

/// A descriptor that refers to this process (`pidfd_open(2)`), taken
/// before the sandbox, for [`take_descriptor`] to use after it.
///
/// # Errors
/// As `pidfd_open(2)`.
pub fn own_process() -> io::Result<OwnedFd> {
    let pid = libc::c_long::from(std::process::id());
    // SAFETY: pidfd_open takes a process number and flags, integers only.
    owned(unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) })
}

/// Takes a copy of descriptor `target` of the process `process` refers to
/// (`pidfd_getfd(2)`), as a helper reaching into another process's files
/// would, and closes it again.
///
/// # Errors
/// As `pidfd_getfd(2)`.
pub fn take_descriptor(process: &OwnedFd, target: RawFd) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;
    // SAFETY: pidfd_getfd takes two descriptors and flags, integers only;
    // what it returns is owned and closed here.
    owned(unsafe { libc::syscall(libc::SYS_pidfd_getfd, process.as_raw_fd(), target, 0) }).map(drop)
}

/// `getpid` by its x32 number, as code that slips past a filter checking
/// x86-64's numbers would call `execve`.
///
/// # Errors
/// As the system call: ENOSYS where the kernel has no x32, EPERM where
/// the sandbox refuses it.
#[cfg(target_arch = "x86_64")]
pub fn x32_getpid() -> io::Result<libc::c_long> {
    let number = libc::c_long::from(super::seccomp::X32_SYSCALL_BIT) | libc::SYS_getpid;
    // SAFETY: getpid takes no arguments, by whichever number.
    checked(unsafe { libc::syscall(number) })
}

/// A pseudo-terminal made this process's controlling terminal, as a
/// helper started from a terminal has it as its standard error: its main
/// side, and the terminal itself.
///
/// # Errors
/// When the pseudo-terminal cannot be made or made controlling.
pub fn controlling_terminal() -> io::Result<(OwnedFd, std::fs::File)> {
    use std::os::fd::AsRawFd as _;
    // SAFETY: posix_openpt takes flags only.
    let main = owned(libc::c_long::from(unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) }))?;
    // SAFETY: grantpt and unlockpt take the descriptor just made.
    checked(libc::c_long::from(unsafe { libc::grantpt(main.as_raw_fd()) }))?;
    // SAFETY: as above.
    checked(libc::c_long::from(unsafe { libc::unlockpt(main.as_raw_fd()) }))?;
    let mut name = [0_u8; libc::PATH_MAX as usize];
    // SAFETY: ptsname_r writes at most the buffer's length, NUL-terminated.
    let result = unsafe { libc::ptsname_r(main.as_raw_fd(), name.as_mut_ptr().cast(), name.len()) };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    let name = std::ffi::CStr::from_bytes_until_nul(&name).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    let terminal = std::fs::OpenOptions::new().read(true).write(true).open(std::ffi::OsStr::from_bytes(name.to_bytes()))?;
    // SAFETY: setsid takes no arguments.
    checked(libc::c_long::from(unsafe { libc::setsid() }))?;
    // SAFETY: TIOCSCTTY takes an integer argument.
    checked(libc::c_long::from(unsafe { libc::ioctl(terminal.as_raw_fd(), libc::TIOCSCTTY, 0) }))?;
    Ok((main, terminal))
}

/// Queues a byte as if typed at `terminal` (`TIOCSTI`), as a helper
/// would type a command into the user's shell.
///
/// # Errors
/// As `ioctl(2)`.
pub fn type_into(terminal: &std::fs::File) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;
    let byte = b'x';
    // SAFETY: TIOCSTI reads one byte from the pointer, which is to a live
    // local.
    checked(libc::c_long::from(unsafe { libc::ioctl(terminal.as_raw_fd(), libc::TIOCSTI, &raw const byte) })).map(drop)
}

/// Whether the process `pid` ends within `ceiling`, by a descriptor
/// referring to it (`pidfd_open(2)`, readable when it has ended), so the
/// test returns as soon as it does. A process already gone has ended.
#[must_use]
pub fn ends_within(pid: u32, ceiling: std::time::Duration) -> bool {
    use std::os::fd::AsRawFd as _;
    // SAFETY: pidfd_open takes a process number and flags, integers only.
    let Ok(process) = owned(unsafe { libc::syscall(libc::SYS_pidfd_open, libc::c_long::from(pid), 0) }) else {
        return true;
    };
    let mut watched = libc::pollfd { fd: process.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let milliseconds = libc::c_int::try_from(ceiling.as_millis()).unwrap_or(libc::c_int::MAX);
    // SAFETY: poll reads and writes the one pollfd it is given, alive for
    // the call.
    let ready = unsafe { libc::poll(&raw mut watched, 1, milliseconds) };
    ready > 0
}

/// Whether this process's own signal arrived, set by its handler.
static RAISED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The handler of the signal [`raise_own`] sends.
extern "C" fn raised(_: libc::c_int) {
    RAISED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Asks whether the parent may be signalled (`kill(getppid(), 0)`), as a
/// helper stopping its broker or another of the user's programs would.
///
/// # Errors
/// As `kill(2)`.
pub fn signal_parent() -> io::Result<()> {
    // SAFETY: getppid and kill take integers only; signal 0 sends nothing.
    checked(libc::c_long::from(unsafe { libc::kill(libc::getppid(), 0) })).map(drop)
}

/// Sends this process a signal of its own (`SIGUSR1`, by `raise(3)`, as
/// the C library's `abort` sends its own): whether its handler ran.
///
/// # Errors
/// As `signal(2)` and `raise(3)`.
pub fn raise_own() -> io::Result<bool> {
    let handler = raised as extern "C" fn(libc::c_int);
    // SAFETY: the handler only stores to an atomic, which a signal handler
    // may do.
    if unsafe { libc::signal(libc::SIGUSR1, handler as libc::sighandler_t) } == libc::SIG_ERR {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: raise takes a signal number.
    checked(libc::c_long::from(unsafe { libc::raise(libc::SIGUSR1) }))?;
    Ok(RAISED.load(std::sync::atomic::Ordering::SeqCst))
}

/// Sends one byte on `socket` to `to` by `sendmsg(2)` with the address in
/// its message: how a compromised helper would point a UDP socket the
/// broker connected at another address (DEC-7502 item 8).
///
/// # Errors
/// As `sendmsg(2)`.
pub fn send_message_to(socket: &impl std::os::fd::AsRawFd, to: std::net::SocketAddrV4) -> io::Result<()> {
    let mut address: libc::sockaddr_in = libc::sockaddr_in {
        sin_family: libc::sa_family_t::try_from(libc::AF_INET).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?,
        sin_port: to.port().to_be(),
        sin_addr: libc::in_addr { s_addr: u32::from(*to.ip()).to_be() },
        sin_zero: [0; 8],
    };
    let mut byte = [0_u8; 1];
    let mut part = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: byte.len() };
    // SAFETY: a zeroed msghdr is valid: null pointers and zero lengths.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_name = (&raw mut address).cast();
    message.msg_namelen = libc::socklen_t::try_from(size_of::<libc::sockaddr_in>()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    message.msg_iov = &raw mut part;
    message.msg_iovlen = 1;
    // SAFETY: the message's pointers are to `address`, `part` and `byte`,
    // all alive for the call.
    checked(unsafe { libc::sendmsg(socket.as_raw_fd(), &raw const message, 0) } as libc::c_long).map(drop)
}

/// The processor time a compromised helper would give another process as
/// its limit, in seconds: the review's probe killed a busy process of the
/// user's with it (finding P03-1 of the 3 December 2026 review, TODO-7588).
const ONE_SECOND: libc::rlim64_t = 1;
/// `IOPRIO_WHO_PROCESS` (`include/uapi/linux/ioprio.h`, `ioprio_set(2)`),
/// which the `libc` crate does not define.
const IO_PRIORITY_OF_A_PROCESS: libc::c_long = 1;

/// A process number as the kernel's `pid_t`.
fn process_number(pid: u32) -> io::Result<libc::pid_t> {
    libc::pid_t::try_from(pid).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

/// Gives the process `pid` a processor-time limit of one second
/// (`prlimit(2)`), as a compromised helper would to have the kernel kill
/// the broker or the user's editor.
///
/// # Errors
/// As `prlimit(2)`.
pub fn limit_processor_time(pid: u32) -> io::Result<()> {
    let limit = libc::rlimit64 { rlim_cur: ONE_SECOND, rlim_max: ONE_SECOND };
    // SAFETY: prlimit64 reads the one live rlimit64 it is given and writes
    // nothing, the old limit's pointer being null.
    checked(libc::c_long::from(unsafe { libc::prlimit64(process_number(pid)?, libc::RLIMIT_CPU, &raw const limit, std::ptr::null_mut()) })).map(drop)
}

/// Reads this process's own processor-time limit by `prlimit(2)` with
/// process 0, as the C library's `getrlimit` does: what a helper may still
/// do.
///
/// # Errors
/// As `prlimit(2)`.
pub fn read_own_limit() -> io::Result<()> {
    let mut limit = libc::rlimit64 { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: prlimit64 writes the one live rlimit64 it is given and reads
    // nothing, the new limit's pointer being null.
    checked(libc::c_long::from(unsafe { libc::prlimit64(0, libc::RLIMIT_CPU, std::ptr::null(), &raw mut limit) })).map(drop)
}

/// The lowest priority there is (`setpriority(2)`: nice values run from
/// -20 to 19).
const LOWEST_PRIORITY: libc::c_int = 19;

/// Gives the process `pid` the lowest priority (`setpriority(2)` with
/// `PRIO_PROCESS`).
///
/// # Errors
/// As `setpriority(2)`.
pub fn renice_process(pid: u32) -> io::Result<()> {
    // SAFETY: setpriority takes integers only.
    checked(libc::c_long::from(unsafe { libc::setpriority(libc::PRIO_PROCESS, pid, LOWEST_PRIORITY) })).map(drop)
}

/// Gives every process of the process group `group` the lowest priority
/// (`setpriority(2)` with `PRIO_PGRP`), as `PRIO_USER` would every process
/// of the user's.
///
/// # Errors
/// As `setpriority(2)`.
pub fn renice_group(group: u32) -> io::Result<()> {
    // SAFETY: setpriority takes integers only.
    checked(libc::c_long::from(unsafe { libc::setpriority(libc::PRIO_PGRP, group, LOWEST_PRIORITY) })).map(drop)
}

/// Sets this process's own priority to what it is (`setpriority(2)` with
/// `PRIO_PROCESS` and process 0): what a helper may still do.
///
/// # Errors
/// As `getpriority(2)` and `setpriority(2)`.
pub fn renice_own() -> io::Result<()> {
    // SAFETY: getpriority takes integers only. Its result may be -1 as a
    // nice value, so an error is told by setpriority, which follows.
    let nice = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
    // SAFETY: setpriority takes integers only.
    checked(libc::c_long::from(unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, nice) })).map(drop)
}

/// Sets the processors the process `pid` may run on to those it may run
/// on already (`sched_setaffinity(2)`), which changes nothing but says
/// whether the helper may.
///
/// # Errors
/// As `sched_getaffinity(2)` and `sched_setaffinity(2)`.
pub fn pin_process(pid: u32) -> io::Result<()> {
    let pid = process_number(pid)?;
    // SAFETY: a zeroed cpu_set_t is an empty set of processors.
    let mut processors: libc::cpu_set_t = unsafe { std::mem::zeroed() };
    // SAFETY: sched_getaffinity writes at most the size given into the
    // live set.
    checked(libc::c_long::from(unsafe { libc::sched_getaffinity(pid, size_of::<libc::cpu_set_t>(), &raw mut processors) }))?;
    // SAFETY: sched_setaffinity reads at most the size given from the
    // live set.
    checked(libc::c_long::from(unsafe { libc::sched_setaffinity(pid, size_of::<libc::cpu_set_t>(), &raw const processors) })).map(drop)
}

/// Sets the I/O priority of the process `pid` to what it is
/// (`ioprio_set(2)`), which changes nothing but says whether the helper
/// may.
///
/// # Errors
/// As `ioprio_get(2)` and `ioprio_set(2)`.
pub fn io_priority(pid: u32) -> io::Result<()> {
    let pid = libc::c_long::from(pid);
    // SAFETY: ioprio_get takes integers only.
    let priority = checked(unsafe { libc::syscall(libc::SYS_ioprio_get, IO_PRIORITY_OF_A_PROCESS, pid) })?;
    // SAFETY: ioprio_set takes integers only.
    checked(unsafe { libc::syscall(libc::SYS_ioprio_set, IO_PRIORITY_OF_A_PROCESS, pid, priority) }).map(drop)
}

/// Makes `terminal` this process's standard error (`dup2(2)`), as a
/// broker started from a terminal has it.
///
/// # Errors
/// As `dup2(2)`.
pub fn standard_error_to(terminal: &std::fs::File) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;
    // SAFETY: dup2 takes two descriptors; the first is alive for the call,
    // and the second is standard error, which it replaces.
    checked(libc::c_long::from(unsafe { libc::dup2(terminal.as_raw_fd(), libc::STDERR_FILENO) })).map(drop)
}

/// Makes a new process group of this process and that group the
/// foreground of the terminal `descriptor` refers to (`setpgid(2)`,
/// `TIOCSPGRP`), as a helper holding the user's terminal would, to read
/// what the user types next (finding P03-4 of the 3 December 2026
/// review). `SIGTTOU`, which the kernel sends a background process that
/// asks, is blocked first, as such a helper would block it.
///
/// # Errors
/// As `sigprocmask(2)` and `ioctl(2)`; ENOTTY when `descriptor` is no
/// terminal.
pub fn take_foreground(descriptor: RawFd) -> io::Result<()> {
    // SAFETY: a zeroed sigset_t is valid storage for sigemptyset.
    let mut blocked: libc::sigset_t = unsafe { std::mem::zeroed() };
    // SAFETY: sigemptyset and sigaddset write the live set.
    unsafe {
        libc::sigemptyset(&raw mut blocked);
        libc::sigaddset(&raw mut blocked, libc::SIGTTOU);
    }
    // SAFETY: sigprocmask reads the live set; the old mask is not asked for.
    checked(libc::c_long::from(unsafe { libc::sigprocmask(libc::SIG_BLOCK, &raw const blocked, std::ptr::null_mut()) }))?;
    // A session leader may not make a group of its own; the group it
    // leads serves as well.
    // SAFETY: setpgid takes integers only.
    let _ = unsafe { libc::setpgid(0, 0) };
    // SAFETY: getpgrp takes no arguments.
    let group = unsafe { libc::getpgrp() };
    // SAFETY: TIOCSPGRP reads one pid_t from the pointer, which is to a
    // live local.
    checked(libc::c_long::from(unsafe { libc::ioctl(descriptor, libc::TIOCSPGRP, &raw const group) })).map(drop)
}

/// Makes a special file of `kind` (`S_IFIFO` or `S_IFSOCK`) at `path`
/// (`mknodat(2)`, which the C library's `mkfifo` is), as a compromised
/// updater left a FIFO named `manifest` in its staging folder (finding
/// P06-1 of the 3 December 2026 review).
///
/// # Errors
/// As `mknodat(2)`.
pub fn make_node(path: &std::path::Path, kind: libc::mode_t) -> io::Result<()> {
    /// The node's permissions: its owner's alone.
    const OWNER_ONLY: libc::mode_t = 0o600;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: mknodat reads the NUL-terminated name, alive for the call.
    checked(libc::c_long::from(unsafe { libc::mknodat(libc::AT_FDCWD, name.as_ptr(), kind | OWNER_ONLY, 0) })).map(drop)
}
