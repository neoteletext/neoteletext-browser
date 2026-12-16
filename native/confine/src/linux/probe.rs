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

/// `READ_IMPLIES_EXEC` (`include/uapi/linux/personality.h`): the persona
/// under which every readable mapping is executable. The `libc` crate does
/// not define it.
const READ_IMPLIES_EXEC: libc::c_ulong = 0x0040_0000;
/// `SHM_EXEC` (`include/uapi/linux/shm.h`, `shmat(2)`): attach the segment
/// executable. The `libc` crate defines it only for uClibc.
const SHM_EXEC: libc::c_int = 0o100_000;
/// The permissions of the shared memory the probe makes: its owner's
/// alone, execute included, which `shmat(2)` with `SHM_EXEC` asks for.
const OWNER_ONLY: libc::c_int = 0o700;

/// One page of this machine (`sysconf(_SC_PAGESIZE)`), the unit every
/// mapping below is made in.
fn page_bytes() -> io::Result<usize> {
    // SAFETY: sysconf takes an integer.
    let bytes = checked(unsafe { libc::sysconf(libc::_SC_PAGESIZE) })?;
    usize::try_from(bytes).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
}

/// A mapping made here and unmapped when dropped.
struct Mapping {
    address: *mut libc::c_void,
    bytes: usize,
}

impl Mapping {
    /// One page with `protection`, of `descriptor` when one is given
    /// (shared), else anonymous (private).
    fn new(protection: libc::c_int, descriptor: Option<RawFd>) -> io::Result<Self> {
        let bytes = page_bytes()?;
        let (flags, descriptor) = descriptor.map_or((libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1), |descriptor| (libc::MAP_SHARED, descriptor));
        // SAFETY: a new mapping at an address the kernel chooses, over
        // nothing that exists; it is unmapped when dropped.
        let address = unsafe { libc::mmap(std::ptr::null_mut(), bytes, protection, flags, descriptor, 0) };
        if address == libc::MAP_FAILED { Err(io::Error::last_os_error()) } else { Ok(Self { address, bytes }) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the mapping was made by `new` with these bounds, and
        // nothing refers to it any longer.
        unsafe { libc::munmap(self.address, self.bytes) };
    }
}

/// Maps an anonymous page executable, readable and, when `writable`,
/// writable (`mmap(2)` with `PROT_EXEC`), as code that writes code and
/// runs it would, and unmaps it again.
///
/// # Errors
/// As `mmap(2)`.
pub fn map_executable(writable: bool) -> io::Result<()> {
    let write = if writable { libc::PROT_WRITE } else { 0 };
    Mapping::new(libc::PROT_READ | write | libc::PROT_EXEC, None).map(drop)
}

/// Makes a page that was written executable instead (`mprotect(2)`, or
/// `pkey_mprotect(2)` with no key when `with_key` says so).
///
/// # Errors
/// As `mmap(2)` and `mprotect(2)` or `pkey_mprotect(2)`.
pub fn make_executable(with_key: bool) -> io::Result<()> {
    /// `pkey_mprotect(2)`'s key that means none: it is then `mprotect`.
    const NO_KEY: libc::c_int = -1;
    let page = Mapping::new(libc::PROT_READ | libc::PROT_WRITE, None)?;
    let protection = libc::PROT_READ | libc::PROT_EXEC;
    let result = if with_key {
        // SAFETY: the page is this mapping's own, alive for the call.
        unsafe { libc::syscall(libc::SYS_pkey_mprotect, page.address, page.bytes, protection, NO_KEY) }
    } else {
        // SAFETY: as above.
        libc::c_long::from(unsafe { libc::mprotect(page.address, page.bytes, protection) })
    };
    checked(result).map(drop)
}

/// Makes a memory file a page long (`memfd_create(2)`), as wasmtime makes
/// the copy-on-write image of a module's memory.
///
/// # Errors
/// As `memfd_create(2)` and `ftruncate(2)`.
fn memory_file() -> io::Result<OwnedFd> {
    use std::os::fd::AsRawFd as _;
    // SAFETY: memfd_create reads the NUL-terminated name, a constant.
    let file = owned(libc::c_long::from(unsafe { libc::memfd_create(c"confine-probe".as_ptr(), libc::MFD_CLOEXEC) }))?;
    let bytes = libc::off_t::try_from(page_bytes()?).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    // SAFETY: ftruncate takes the descriptor just made and a length.
    checked(libc::c_long::from(unsafe { libc::ftruncate(file.as_raw_fd(), bytes) }))?;
    Ok(file)
}

/// Makes a memory file and closes it again: what the script host must
/// still be able to do.
///
/// # Errors
/// As `memfd_create(2)`.
pub fn make_memory_file() -> io::Result<()> {
    memory_file().map(drop)
}

/// Maps a memory file executable (`mmap(2)` of a `memfd_create(2)` file
/// with `PROT_EXEC`): code written through one mapping of it and run
/// through another.
///
/// # Errors
/// As `memfd_create(2)` and `mmap(2)`.
pub fn map_memory_file_executable() -> io::Result<()> {
    use std::os::fd::AsRawFd as _;
    let file = memory_file()?;
    Mapping::new(libc::PROT_READ | libc::PROT_EXEC, Some(file.as_raw_fd())).map(drop)
}

/// Asks for the process's persona (`personality(0xffffffff)`), which
/// changes nothing.
///
/// # Errors
/// As `personality(2)`.
pub fn query_persona() -> io::Result<libc::c_ulong> {
    #[allow(clippy::cast_possible_truncation, reason = "the query persona is 32 bits, which the kernel takes as an unsigned int")]
    let query = super::seccomp::PERSONALITY_QUERY as libc::c_ulong;
    // SAFETY: personality takes an integer; the query changes nothing.
    let persona = checked(libc::c_long::from(unsafe { libc::personality(query) }))?;
    libc::c_ulong::try_from(persona).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
}

/// Sets `READ_IMPLIES_EXEC` in the process's persona (`personality(2)`),
/// under which every readable mapping made from then on is executable,
/// and puts the persona back.
///
/// # Errors
/// As `personality(2)`.
pub fn read_implies_exec() -> io::Result<()> {
    let persona = query_persona()?;
    // SAFETY: personality takes an integer.
    checked(libc::c_long::from(unsafe { libc::personality(persona | READ_IMPLIES_EXEC) }))?;
    // SAFETY: as above, the persona it had.
    checked(libc::c_long::from(unsafe { libc::personality(persona) })).map(drop)
}

/// Makes a System V shared memory segment, attaches it executable
/// (`shmat(2)` with `SHM_EXEC`), and removes it again.
///
/// # Errors
/// As `shmget(2)` and `shmat(2)`.
pub fn attach_shared_memory_executable() -> io::Result<()> {
    // SAFETY: shmget takes integers only.
    let segment = checked(libc::c_long::from(unsafe { libc::shmget(libc::IPC_PRIVATE, page_bytes()?, libc::IPC_CREAT | OWNER_ONLY) }))?;
    let segment = libc::c_int::try_from(segment).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    // SAFETY: shmat attaches the segment just made at an address the
    // kernel chooses, over nothing that exists.
    let address = unsafe { libc::shmat(segment, std::ptr::null(), SHM_EXEC | libc::SHM_RDONLY) };
    let attached = if address as isize == -1 { Err(io::Error::last_os_error()) } else { Ok(address) };
    if let Ok(address) = attached {
        // SAFETY: the address is the attachment just made, which nothing
        // refers to.
        unsafe { libc::shmdt(address) };
    }
    // SAFETY: IPC_RMID removes the segment just made; it reads no buffer.
    unsafe { libc::shmctl(segment, libc::IPC_RMID, std::ptr::null_mut()) };
    attached.map(drop)
}

/// Makes the page of this program's own code holding this function
/// writable as well as executable (`mprotect(2)`), as code rewriting the
/// program in place would, and makes it read and execute again.
///
/// # Errors
/// As `mprotect(2)`.
pub fn make_own_code_writable() -> io::Result<()> {
    let bytes = page_bytes()?;
    let own = make_own_code_writable as fn() -> io::Result<()> as usize;
    let page = own.checked_rem(bytes).and_then(|into| own.checked_sub(into)).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))? as *mut libc::c_void;
    // SAFETY: the page is this program's own code, mapped for its whole
    // life; it stays executable throughout, and readable and executable
    // again after.
    checked(libc::c_long::from(unsafe { libc::mprotect(page, bytes, libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC) }))?;
    // SAFETY: as above.
    checked(libc::c_long::from(unsafe { libc::mprotect(page, bytes, libc::PROT_READ | libc::PROT_EXEC) })).map(drop)
}

/// The ways a helper could try to change a shared image it was given
/// (TODO-7704; `sandboxing.md` section 17.5), each tried once on the
/// image's descriptor `image`, by name: writing at its start, shrinking
/// and growing it, punching a hole in it, mapping it shared and writable,
/// and opening it again for writing through `/proc/self/fd`. Every one
/// must be refused.
#[must_use]
pub fn change_shared_image(image: RawFd) -> Vec<(&'static str, io::Result<()>)> {
    let done = |result: libc::c_long| checked(result).map(drop);
    let page = page_bytes().unwrap_or(1);
    let page_offset = libc::off_t::try_from(page).unwrap_or(1);
    vec![
        // SAFETY: pwrite reads one byte of a constant.
        ("write", done(unsafe { libc::pwrite(image, b"x".as_ptr().cast(), 1, 0) } as libc::c_long)),
        // SAFETY: ftruncate takes integers.
        ("shrink", done(libc::c_long::from(unsafe { libc::ftruncate(image, 0) }))),
        // SAFETY: as above.
        ("grow", done(libc::c_long::from(unsafe { libc::ftruncate(image, page_offset.saturating_mul(1024)) }))),
        // SAFETY: fallocate takes integers.
        ("punch-hole", done(libc::c_long::from(unsafe { libc::fallocate(image, libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE, 0, page_offset) }))),
        ("map-shared-writable", Mapping::new(libc::PROT_READ | libc::PROT_WRITE, Some(image)).map(drop)),
        (
            "reopen-writable",
            std::fs::OpenOptions::new().write(true).open(format!("/proc/self/fd/{image}")).and_then(|mut file| {
                use std::io::Write as _;
                file.write_all(b"x")
            }),
        ),
    ]
}

/// The new mount interface's first steps, which no helper needs once its
/// own root is entered (TODO-7633): `fsopen(2)` of a tmpfs and
/// `open_tree(2)` cloning `/`, each descriptor closed again.
///
/// # Errors
/// As `fsopen(2)` and `open_tree(2)`, each in its own result.
pub fn new_mount_calls() -> (io::Result<()>, io::Result<()>) {
    let tmpfs = c"tmpfs";
    // SAFETY: fsopen takes a zero-terminated name that outlives the call
    // and flags; FSOPEN_CLOEXEC asks for nothing but a close-on-exec
    // descriptor.
    let fsopen = owned(unsafe { libc::syscall(libc::SYS_fsopen, tmpfs.as_ptr(), libc::FSOPEN_CLOEXEC) }).map(drop);
    let root = c"/";
    let flags = libc::OPEN_TREE_CLONE | libc::OPEN_TREE_CLOEXEC;
    // SAFETY: open_tree takes a directory descriptor, a zero-terminated
    // path that outlives the call, and flags.
    let open_tree = owned(unsafe { libc::syscall(libc::SYS_open_tree, libc::AT_FDCWD, root.as_ptr(), flags) }).map(drop);
    (fsopen, open_tree)
}

/// The calls that change a file's attributes rather than its contents,
/// which Landlock does not cover (TODO-8324): its mode (`fchmodat(2)`), its
/// owner (`fchownat(2)`, to the owner it has, which changes nothing but
/// still needs the call to be allowed), its times (`utimensat(2)`, to the
/// epoch) and an extended attribute (`setxattr(2)` in the `user`
/// namespace), each by path, as a helper would reach a file of the user's
/// it may not open.
#[must_use]
pub fn change_attributes(path: &std::path::Path) -> Vec<(&'static str, io::Result<()>)> {
    /// A mode other than the file's own 0644: readable by all, writable by none.
    const PROBE_MODE: libc::mode_t = 0o444;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return vec![("path", Err(io::Error::from(io::ErrorKind::InvalidInput)))];
    };
    let unchanged = |result: libc::c_int| checked(libc::c_long::from(result)).map(drop);
    // SAFETY: each call takes the zero-terminated path, alive for the
    // call, and integers, or for utimensat two timespecs and for setxattr
    // a zero-terminated name and a value with its length, all alive for
    // the call.
    unsafe {
        let mode = unchanged(libc::fchmodat(libc::AT_FDCWD, path.as_ptr(), PROBE_MODE, 0));
        let owner = unchanged(libc::fchownat(libc::AT_FDCWD, path.as_ptr(), libc::getuid(), libc::getgid(), 0));
        let epoch = [libc::timespec { tv_sec: 0, tv_nsec: 0 }, libc::timespec { tv_sec: 0, tv_nsec: 0 }];
        let times = unchanged(libc::utimensat(libc::AT_FDCWD, path.as_ptr(), epoch.as_ptr(), 0));
        let value = b"x";
        let attribute = unchanged(libc::setxattr(path.as_ptr(), c"user.neoteletext-probe".as_ptr(), value.as_ptr().cast(), value.len(), 0));
        vec![("mode", mode), ("owner", owner), ("times", times), ("attribute", attribute)]
    }
}

/// A call no helper makes and the allow-list does not name (TODO-8323):
/// `syslog(2)` asked only the size of the kernel's log buffer
/// (`SYSLOG_ACTION_SIZE_BUFFER`), which reads nothing. Under the allow-list
/// the process ends with `SIGSYS` before this returns.
///
/// # Errors
/// As `syslog(2)`.
pub fn unlisted_call() -> io::Result<()> {
    /// `SYSLOG_ACTION_SIZE_BUFFER` (`syslog(2)`).
    const SIZE_BUFFER: libc::c_long = 10;
    // SAFETY: syslog with this action takes no buffer.
    checked(unsafe { libc::syscall(libc::SYS_syslog, SIZE_BUFFER, std::ptr::null_mut::<libc::c_char>(), 0) }).map(drop)
}

/// Takes and gives back a priority-inheriting lock (`FUTEX_LOCK_PI`,
/// `FUTEX_UNLOCK_PI`, `futex(2)`) on a word of its own, which only the
/// sound helper's filter allows (TODO-8323).
///
/// # Errors
/// As `futex(2)`.
pub fn priority_inheriting_lock() -> io::Result<()> {
    let word = std::sync::atomic::AtomicU32::new(0);
    // SAFETY: futex takes the address of the word, alive for both calls,
    // an operation and no timeout.
    unsafe {
        checked(libc::syscall(libc::SYS_futex, word.as_ptr(), libc::FUTEX_LOCK_PI | libc::FUTEX_PRIVATE_FLAG, 0, std::ptr::null::<libc::timespec>()))?;
        checked(libc::syscall(libc::SYS_futex, word.as_ptr(), libc::FUTEX_UNLOCK_PI | libc::FUTEX_PRIVATE_FLAG, 0, std::ptr::null::<libc::timespec>()))?;
    }
    Ok(())
}

/// Asks the range of `SCHED_RR`'s priorities
/// (`sched_get_priority_min(2)`, `sched_get_priority_max(2)`), as
/// `PipeWire`'s client library does before it raises its data thread,
/// which only the sound helper's filter allows (TODO-8323).
///
/// # Errors
/// As `sched_get_priority_min(2)` and `sched_get_priority_max(2)`.
pub fn priority_range() -> io::Result<()> {
    // SAFETY: both take an integer only.
    unsafe {
        checked(libc::c_long::from(libc::sched_get_priority_min(libc::SCHED_RR)))?;
        checked(libc::c_long::from(libc::sched_get_priority_max(libc::SCHED_RR)))?;
    }
    Ok(())
}

/// Makes a System V semaphore set of one (`semget(2)`) and takes it away
/// again (`semctl(2)`, `IPC_RMID`): the IPC namespace is the host's, which
/// no helper may use (TODO-8323).
///
/// # Errors
/// As `semget(2)`.
pub fn system_v_semaphore() -> io::Result<()> {
    /// Read and written by the owner alone.
    const MODE: libc::c_int = 0o600;
    // SAFETY: semget and semctl take integers only.
    unsafe {
        let set = checked(libc::c_long::from(libc::semget(libc::IPC_PRIVATE, 1, libc::IPC_CREAT | MODE)))?;
        let set = libc::c_int::try_from(set).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        libc::semctl(set, 0, libc::IPC_RMID);
    }
    Ok(())
}

/// Asks a terminal's window size (`TIOCGWINSZ`, `ioctl(2)`) of standard
/// input: a request beyond the few every role may make (TODO-8323).
///
/// # Errors
/// As `ioctl(2)`: not a terminal, where it is a pipe.
pub fn window_size_request() -> io::Result<()> {
    let mut size = libc::winsize { ws_row: 0, ws_col: 0, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: ioctl with TIOCGWINSZ writes the one winsize it is given,
    // alive for the call.
    checked(libc::c_long::from(unsafe { libc::ioctl(libc::STDIN_FILENO, libc::TIOCGWINSZ, &raw mut size) })).map(drop)
}

/// What the caller holds of its capabilities and dumpability (TODO-8325):
/// the effective and permitted sets as `capget(2)` gives them (both words
/// of version 3), how many capabilities its bounding set still has
/// (`PR_CAPBSET_READ`), and `PR_GET_DUMPABLE`.
///
/// # Errors
/// As `capget(2)` and `prctl(2)`.
pub fn capabilities() -> io::Result<(u64, u64, usize, libc::c_int)> {
    /// `_LINUX_CAPABILITY_VERSION_3` (`include/uapi/linux/capability.h`).
    const VERSION_3: u32 = 0x2008_0522;
    let mut header = [VERSION_3, 0_u32];
    let mut data = [0_u32; 6];
    // SAFETY: capget reads the header, its version and process 0, and
    // writes two data records of three words, all alive for the call.
    checked(unsafe { libc::syscall(libc::SYS_capget, header.as_mut_ptr(), data.as_mut_ptr()) })?;
    let [effective_low, permitted_low, _, effective_high, permitted_high, _] = data;
    let effective = u64::from(effective_high) << 32 | u64::from(effective_low);
    let permitted = u64::from(permitted_high) << 32 | u64::from(permitted_low);
    let mut bounding = 0_usize;
    let mut capability: libc::c_ulong = 0;
    // SAFETY: prctl with PR_CAPBSET_READ takes integers only.
    while let present @ 0.. = unsafe { libc::prctl(libc::PR_CAPBSET_READ, capability, 0, 0, 0) } {
        bounding = bounding.saturating_add(usize::from(present == 1));
        capability = capability.saturating_add(1);
    }
    // SAFETY: prctl with PR_GET_DUMPABLE takes integers only.
    let dumpable = checked(libc::c_long::from(unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) }))?;
    Ok((effective, permitted, bounding, libc::c_int::try_from(dumpable).unwrap_or(-1)))
}

/// The child of [`thread_in_a_new_network`]: it ends at once, touching
/// nothing, its thread storage being its parent's.
extern "C" fn ends_at_once(_argument: *mut libc::c_void) -> libc::c_int {
    0
}

/// Starts a thread, by the C library's `clone(2)` on a stack of its own,
/// that would also be in a network namespace of its own (`CLONE_NEWNET`):
/// the clone of a thread that carries a namespace flag, which a helper
/// must not make (TODO-8325). The thread, if made, ends at once.
///
/// # Errors
/// As `clone(2)`.
pub fn thread_in_a_new_network() -> io::Result<()> {
    /// The thread's stack, which it barely uses.
    const STACK_BYTES: usize = 64 * 1024;
    let mut stack = vec![0_u8; STACK_BYTES];
    let flags = libc::CLONE_VM | libc::CLONE_FS | libc::CLONE_FILES | libc::CLONE_SIGHAND | libc::CLONE_THREAD | libc::CLONE_SYSVSEM | libc::CLONE_NEWNET;
    // SAFETY: the stack's top is the end of the buffer, which outlives
    // the thread: the probe sleeps before it returns, and the thread ends
    // as it starts; the function takes and touches nothing.
    let result = unsafe { libc::clone(ends_at_once, stack.as_mut_ptr().add(STACK_BYTES).cast(), flags, std::ptr::null_mut()) };
    checked(libc::c_long::from(result))?;
    std::thread::sleep(std::time::Duration::from_millis(50));
    drop(stack);
    Ok(())
}

/// This process's indirect-branch speculation control
/// (`PR_GET_SPECULATION_CTRL`, `PR_SPEC_INDIRECT_BRANCH`) and its data
/// limit (`RLIMIT_DATA`, `None` when unlimited), as TODO-8326 sets them.
///
/// # Errors
/// As `prctl(2)` and `getrlimit(2)`.
pub fn speculation_and_data_limit() -> io::Result<(libc::c_int, Option<u64>)> {
    /// `PR_GET_SPECULATION_CTRL` (`include/uapi/linux/prctl.h`).
    const GET_SPECULATION: libc::c_int = 52;
    /// `PR_SPEC_INDIRECT_BRANCH`.
    const INDIRECT_BRANCH: libc::c_ulong = 1;
    // SAFETY: prctl with PR_GET_SPECULATION_CTRL takes integers only.
    let control = unsafe { libc::prctl(GET_SPECULATION, INDIRECT_BRANCH, 0, 0, 0) };
    let control = if control < 0 { io::Error::last_os_error().raw_os_error().unwrap_or(0).saturating_neg() } else { control };
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: getrlimit writes the one rlimit it is given, alive for the call.
    checked(libc::c_long::from(unsafe { libc::getrlimit(libc::RLIMIT_DATA, &raw mut limit) }))?;
    Ok((control, (limit.rlim_cur != libc::RLIM_INFINITY).then_some(limit.rlim_cur)))
}
