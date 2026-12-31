//! The allow-list (TODO-8323, DEC-8322): the second half of the
//! system-call filter, which lets a helper make only the calls a helper is
//! measured to make, with the reference model's restrictions on their
//! arguments (DEC-8322; the model and each rule's source are in
//! `sandboxing.md` section 9.12), and ends the process with a report for
//! any other; the deny-list before it (`seccomp`) failed open, allowing
//! any call it did not name, a call the kernel adds later included.
//!
//! The deny-list stays as it was, ahead of this filter: every call it
//! refuses is let through here, so that it still answers "operation not
//! permitted" as it did, and its tests (`confine/tests/probe.rs`) keep
//! showing each refusal. The kernel runs every filter of a process and
//! takes the most restrictive answer (`seccomp(2)`), so a call this list
//! lets through but the deny-list refuses is refused, and a call this list
//! does not name ends the process whatever the deny-list says.
//!
//! The list was measured on 16 December 2026 by tracing every system call
//! of every process of the browser (`strace -ff`) across a teletext page, a
//! ReGIS page, a NAPLPS page, a script page with sound and a live channel,
//! and by running the confine library's tests, then by running the same
//! with this filter answering every call it did not name with a log entry
//! instead of the end of the process (`SECCOMP_RET_LOG`), until none was
//! logged.
#![expect(unsafe_code, reason = "sigaction for the report of a refused call, which the standard library does not offer (requirement 10.12)")]

use seccompiler::{BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter, SeccompRule, TargetArch};
use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::Role;

/// The calls every role makes, each allowed whatever its arguments; the
/// files they name are Landlock's and the role's own root's to allow
/// (`landlock`, `runtime`), the sockets they use the deny-list's.
const EVERY_ROLE: &[libc::c_long] = &[
    // Memory and threads.
    libc::SYS_brk,
    libc::SYS_munmap,
    libc::SYS_mincore,
    libc::SYS_msync,
    libc::SYS_set_robust_list,
    libc::SYS_set_tid_address,
    libc::SYS_rseq,
    libc::SYS_exit,
    libc::SYS_exit_group,
    libc::SYS_gettid,
    libc::SYS_getpid,
    libc::SYS_getppid,
    libc::SYS_getpgid,
    libc::SYS_getsid,
    libc::SYS_sched_yield,
    libc::SYS_sched_getaffinity,
    libc::SYS_sched_getparam,
    libc::SYS_sched_getscheduler,
    libc::SYS_getcpu,
    libc::SYS_getpriority,
    libc::SYS_getrusage,
    libc::SYS_times,
    libc::SYS_wait4,
    libc::SYS_waitid,
    // Signals.
    libc::SYS_rt_sigaction,
    libc::SYS_rt_sigprocmask,
    libc::SYS_rt_sigreturn,
    libc::SYS_rt_sigsuspend,
    libc::SYS_rt_sigtimedwait,
    libc::SYS_rt_sigpending,
    libc::SYS_sigaltstack,
    libc::SYS_restart_syscall,
    // Time.
    libc::SYS_nanosleep,
    libc::SYS_gettimeofday,
    libc::SYS_timerfd_create,
    libc::SYS_timerfd_settime,
    libc::SYS_timerfd_gettime,
    // Descriptors.
    libc::SYS_read,
    libc::SYS_write,
    libc::SYS_readv,
    libc::SYS_writev,
    libc::SYS_pread64,
    libc::SYS_pwrite64,
    libc::SYS_close,
    libc::SYS_close_range,
    libc::SYS_dup,
    libc::SYS_dup3,
    libc::SYS_lseek,
    libc::SYS_fstat,
    libc::SYS_newfstatat,
    libc::SYS_statx,
    libc::SYS_fstatfs,
    libc::SYS_statfs,
    libc::SYS_fsync,
    libc::SYS_fdatasync,
    libc::SYS_ftruncate,
    libc::SYS_fallocate,
    libc::SYS_fadvise64,
    libc::SYS_flock,
    libc::SYS_pipe2,
    libc::SYS_ppoll,
    libc::SYS_pselect6,
    libc::SYS_epoll_create1,
    libc::SYS_epoll_ctl,
    libc::SYS_epoll_pwait,
    libc::SYS_epoll_pwait2,
    libc::SYS_eventfd2,
    libc::SYS_memfd_create,
    // Files, as Landlock and the role's own root allow.
    libc::SYS_openat,
    libc::SYS_faccessat,
    libc::SYS_faccessat2,
    libc::SYS_readlinkat,
    libc::SYS_getdents64,
    libc::SYS_getcwd,
    libc::SYS_mkdirat,
    libc::SYS_unlinkat,
    libc::SYS_renameat2,
    libc::SYS_copy_file_range,
    libc::SYS_umask,
    // Sockets the role holds, as the deny-list allows them.
    libc::SYS_socket,
    libc::SYS_socketpair,
    libc::SYS_connect,
    libc::SYS_sendto,
    libc::SYS_recvfrom,
    libc::SYS_sendmsg,
    libc::SYS_recvmsg,
    libc::SYS_sendmmsg,
    libc::SYS_recvmmsg,
    libc::SYS_shutdown,
    libc::SYS_getsockname,
    libc::SYS_getpeername,
    libc::SYS_getsockopt,
    // Who it runs as, and the machine.
    libc::SYS_getuid,
    libc::SYS_geteuid,
    libc::SYS_getgid,
    libc::SYS_getegid,
    libc::SYS_getresuid,
    libc::SYS_getresgid,
    // Reading its own capabilities, which every role has dropped
    // (TODO-8325): nothing to learn but that they are gone.
    libc::SYS_capget,
    libc::SYS_uname,
    libc::SYS_sysinfo,
];

/// The x86-64 names of the same calls that the C library or a library it
/// loads may still use; the other architectures have only the newer ones.
#[cfg(target_arch = "x86_64")]
const EVERY_ROLE_X86_64: &[libc::c_long] = &[
    libc::SYS_open,
    libc::SYS_stat,
    libc::SYS_lstat,
    libc::SYS_access,
    libc::SYS_readlink,
    libc::SYS_mkdir,
    libc::SYS_rmdir,
    libc::SYS_unlink,
    libc::SYS_rename,
    libc::SYS_renameat,
    libc::SYS_pipe,
    libc::SYS_dup2,
    libc::SYS_poll,
    libc::SYS_select,
    libc::SYS_epoll_wait,
    libc::SYS_epoll_create,
    libc::SYS_time,
    libc::SYS_getpgrp,
];

/// What the sound helper alone adds: `PipeWire`'s and `PulseAudio`'s
/// client libraries lock memory and take a signal descriptor, and ALSA's
/// direct output writes the sound devices by `ioctl` ([`sound_devices`]).
/// `PipeWire`'s client library (`libpipewire-0.3`, and its `module-rt`)
/// also asks the range of a scheduling policy's priorities
/// (`sched_get_priority_min(2)`, `sched_get_priority_max(2)`) before it
/// raises its data thread; the calls name no process and return the
/// kernel's constants. The 16 December 2026 measurement missed them, and
/// the filter ended the sound helper as it started on a `PipeWire` server
/// in the timed processes test.
const SOUND_ONLY: &[libc::c_long] =
    &[libc::SYS_mlock, libc::SYS_munlock, libc::SYS_signalfd4, libc::SYS_sched_get_priority_min, libc::SYS_sched_get_priority_max];

/// What the script host alone adds: wasmtime keeps the processors'
/// instruction caches in step after it maps the compiled module.
const SCRIPT_ONLY: &[libc::c_long] = &[libc::SYS_membarrier];

/// `FUTEX_PRIVATE_FLAG | FUTEX_CLOCK_REALTIME` (`futex(2)`): the flags an
/// operation may carry; the rest of the word is the operation.
const FUTEX_FLAGS: u64 = 0x80 | 0x100;
/// The futex operations every role uses, as the reference model
/// allows them: wait, wake, requeue, compare and requeue, wake-op, and the
/// bitset wait and wake (`include/uapi/linux/futex.h`).
const FUTEX_OPERATIONS: [u64; 7] = [0, 1, 3, 4, 5, 9, 10];
/// The priority-inheritance operations: lock, unlock, try-lock, the two
/// requeues and lock2 (`include/uapi/linux/futex.h`), whose kernel code has
/// had more than one privilege-escalation fault (CVE-2014-3153). The reference
/// model refuses them on Linux; the sound helper's sound-server clients take
/// priority-inheriting locks, so it alone has them.
const FUTEX_PRIORITY_INHERITANCE: [u64; 6] = [6, 7, 8, 11, 12, 13];

/// The `prctl(2)` options allowed: a thread's name (`PR_SET_NAME`,
/// `PR_GET_NAME`), whether the process may be dumped (`PR_GET_DUMPABLE`),
/// no new privileges, which only narrows (`PR_SET_NO_NEW_PRIVS`,
/// `PR_GET_NO_NEW_PRIVS`), as the reference model and the C
/// library use them; whether a capability is in its bounding set
/// (`PR_CAPBSET_READ`), which every role has emptied (TODO-8325); its own
/// speculation control (`PR_GET_SPECULATION_CTRL`, TODO-8326);
/// `PR_SET_VMA` only to name an anonymous mapping, below.
const PRCTL_OPTIONS: [u64; 7] = [15, 16, 3, 38, 39, 23, 52];

/// The `madvise(2)` advice allowed: normal, random, sequential, will
/// need, do not need, free, remove (the reference model's list); huge pages or not,
/// whether a mapping is dumped and wiped on fork, which the C library's
/// random-number cache sets; and the guard pages the C library puts below
/// a thread's stack (`MADV_GUARD_INSTALL`, `MADV_GUARD_REMOVE`, Linux 6.13).
const MADVISE_ADVICE: [u64; 14] = [0, 1, 2, 3, 4, 8, 9, 14, 15, 16, 17, 18, 102, 103];

/// The `fcntl(2)` commands allowed whatever their argument (the
/// reference model's): duplicate, read and set the descriptor's
/// flags, read the file's flags, the record locks, and read the seals.
const FCNTL_COMMANDS: [u64; 10] = [
    libc::F_DUPFD as u64,
    libc::F_GETFD as u64,
    libc::F_SETFD as u64,
    libc::F_GETFL as u64,
    libc::F_GETLK as u64,
    libc::F_SETLK as u64,
    libc::F_SETLKW as u64,
    libc::F_DUPFD_CLOEXEC as u64,
    libc::F_GET_SEALS as u64,
    libc::F_ADD_SEALS as u64,
];

/// `GRND_NONBLOCK | GRND_INSECURE` (`getrandom(2)`): the flags allowed;
/// `GRND_RANDOM`, which drains the blocking pool, is not.
const GETRANDOM_FLAGS: u64 = 0x1 | 0x4;

/// The clocks a helper reads, sleeps on or asks the resolution of: every
/// fixed clock up to `CLOCK_BOOTTIME` (7, `include/uapi/linux/time.h`), its
/// own process's and thread's processor time among them. Another process's
/// processor-time clock is named by a negative number
/// (`clock_getcpuclockid(3)`), which, compared unsigned, is above it, and
/// so refused, as the reference model refuses it.
const LAST_CLOCK: u64 = 7;

/// The `mmap(2)` flags allowed (the reference model's): shared,
/// private, fixed, anonymous, no reserve, deny-write, stack, locked,
/// droppable (the C library's random-number cache), and fixed without
/// replacing; never huge pages from a pool, `MAP_GROWSDOWN`, `MAP_POPULATE`,
/// `MAP_SYNC` or `MAP_32BIT`.
const MMAP_FLAGS: u64 = 0x01 | 0x02 | 0x10 | 0x20 | 0x4000 | 0x0800 | 0x2_0000 | 0x2000 | 0x08 | 0x10_0000;

/// The protections `mprotect(2)` and `pkey_mprotect(2)` may give (the
/// reference model's): read, write and execute (which the script
/// host's deny-list refuses it), and on 64-bit Arm the branch-target and
/// memory-tagging bits; never `PROT_GROWSDOWN` or `PROT_GROWSUP`.
#[cfg(target_arch = "aarch64")]
const PROTECTIONS: u64 = 0x1 | 0x2 | 0x4 | 0x10 | 0x20;
#[cfg(not(target_arch = "aarch64"))]
const PROTECTIONS: u64 = 0x1 | 0x2 | 0x4;

/// `mremap(2)`'s flags allowed: may move and fixed; not `MREMAP_DONTUNMAP`.
const MREMAP_FLAGS: u64 = 0x1 | 0x2;

/// `SOL_SOCKET` (`include/uapi/asm-generic/socket.h`).
const SOL_SOCKET: u64 = 1;
/// The socket options of `SOL_SOCKET` no helper may set: a BPF program on
/// the socket, classic or extended, or on its reuse-port group (kernel code
/// a helper would choose), locking a filter, binding to a device, and the
/// firewall mark (`include/uapi/asm-generic/socket.h`). A network helper's
/// sockets are the broker's, in the host's network namespace (DEC-7502).
const REFUSED_SOCKET_OPTIONS: [u64; 9] = [26, 27, 50, 51, 52, 44, 25, 62, 36];
/// The other levels a helper sets options at: IP, IPv6, TCP and UDP
/// (`include/uapi/linux/in.h`), for the broker's TCP and QUIC sockets.
const IP: u64 = 0;
/// See [`IP`].
const IPV6: u64 = 41;
/// See [`IP`].
const TCP: u64 = 6;
/// See [`IP`].
const UDP: u64 = 17;
/// `TCP_ULP` (`include/uapi/linux/tcp.h`): attaching an upper-layer protocol
/// such as the kernel's TLS to a TCP socket, kernel code no helper uses.
const TCP_ULP: u64 = 31;

/// The ioctl requests every role may make (the reference model's and
/// the standard library's): whether a descriptor is a terminal (`TCGETS`,
/// and `TCGETS2`, which the C library's `tcgetattr` asks since glibc 2.42),
/// how much is waiting (`FIONREAD`), non-blocking and close-on-exec
/// (`FIONBIO`, `FIOCLEX`, `FIONCLEX`); and the three the deny-list
/// refuses, `TIOCSTI`, `TIOCLINUX` and `TIOCSPGRP`, so that they are still
/// refused, not ended
/// (`include/uapi/asm-generic/ioctls.h`).
const IOCTL_REQUESTS: [u64; 9] = [0x5401, 0x802C_542A, 0x541B, 0x5421, 0x5451, 0x5450, 0x5412, 0x541C, 0x5410];
/// The ioctl types of the sound devices the sound helper writes through
/// ALSA's direct output (`include/uapi/sound/asound.h`): PCM (`'A'`),
/// control (`'U'`) and timer (`'T'`), the type being a request's second
/// byte.
const SOUND_IOCTL_TYPES: [u64; 3] = [0x41, 0x55, 0x54];
/// The byte of an ioctl request that holds its type (`ioctl(2)`,
/// `_IOC_TYPEMASK << _IOC_TYPESHIFT`).
const IOCTL_TYPE: u64 = 0xff00;

/// `ARCH_GET_UNTAG_MASK` (`arch/x86/include/uapi/asm/prctl.h`), the one
/// `arch_prctl(2)` the reference model allows.
#[cfg(target_arch = "x86_64")]
const ARCH_GET_UNTAG_MASK: u64 = 0x4001;

/// The message's start, the program's name, made before the filter so
/// the handler allocates nothing.
static REPORT: OnceLock<Vec<u8>> = OnceLock::new();

/// Where the number of the refused call lies in the `siginfo_t` of a
/// `SIGSYS` on a 64-bit Linux (`include/uapi/asm-generic/siginfo.h`:
/// `si_signo`, `si_errno` and `si_code`, then the union, aligned to 8,
/// whose `_sigsys` holds `_call_addr`, then `_syscall`).
const SIGSYS_SYSCALL_OFFSET: usize = 24;

/// Reports the refused call on standard error, which the broker relays
/// to the browser's log, then ends the process with [`REFUSED_EXIT`]. Not
/// by raising `SIGSYS` again: a helper that is the first process of its
/// own process namespace is that namespace's init, which the kernel never
/// lets a signal it does not handle end, from itself included, and the
/// call would then return as if made. Only async-signal-safe calls:
/// `write` and `_exit`.
extern "C" fn refused(_signal: libc::c_int, info: *mut libc::siginfo_t, _context: *mut libc::c_void) {
    // SAFETY: the kernel passes a valid siginfo_t for a SIGSYS, whose
    // `_syscall` is at this offset.
    let number = unsafe { info.cast::<u8>().add(SIGSYS_SYSCALL_OFFSET).cast::<libc::c_int>().read_unaligned() };
    let mut digits = [0_u8; 12];
    let mut at = digits.len();
    let mut rest = number.unsigned_abs();
    loop {
        at = at.saturating_sub(1);
        if let Some(digit) = digits.get_mut(at) {
            *digit = b'0'.saturating_add(u8::try_from(rest % 10).unwrap_or(0));
        }
        rest /= 10;
        if rest == 0 || at == 0 {
            break;
        }
    }
    let start = REPORT.get().map_or(&[][..], Vec::as_slice);
    let end = b" and ended this process (TODO-8323)\n";
    for part in [start, digits.get(at..).unwrap_or(&[]), end] {
        // SAFETY: write takes a pointer and length of a slice alive for the
        // call.
        let _ = unsafe { libc::write(libc::STDERR_FILENO, part.as_ptr().cast(), part.len()) };
    }
    // SAFETY: _exit takes an integer and ends the process.
    unsafe { libc::_exit(REFUSED_EXIT) }
}

/// The exit status of a process the allow-list ended: 128 and `SIGSYS`'s
/// number, as a shell reports a process that signal ended, so that a death
/// by the filter reads the same from every role, the first process of a
/// namespace included (its waiter passes the status on, `processes`).
pub const REFUSED_EXIT: libc::c_int = 128 + libc::SIGSYS;

/// Installs the handler of [`refused`].
fn report_refusals() -> Result<(), String> {
    let program = std::env::args_os().next().map(std::path::PathBuf::from);
    let name = program.as_deref().and_then(std::path::Path::file_name).map_or_else(|| String::from("a helper"), |name| name.to_string_lossy().into_owned());
    let _ = REPORT.set(format!("{name}: the system-call filter refused system call ").into_bytes());
    // SAFETY: sigaction reads the zeroed sigaction it is given, filled
    // with the handler and its flags, alive for the call.
    let result = unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = refused as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_SIGINFO;
        libc::sigemptyset(&raw mut action.sa_mask);
        libc::sigaction(libc::SIGSYS, &raw const action, std::ptr::null_mut())
    };
    if result == 0 { Ok(()) } else { Err(format!("cannot report refused calls: {}", std::io::Error::last_os_error())) }
}

/// A system call number as a rule's key.
#[allow(clippy::useless_conversion, reason = "c_long is 64 bits here and 32 bits on 32-bit targets")]
fn number(syscall: libc::c_long) -> i64 {
    i64::from(syscall)
}

/// One condition on a 32-bit argument.
fn condition(argument: u8, operation: SeccompCmpOp, value: u64) -> Result<SeccompCondition, String> {
    SeccompCondition::new(argument, SeccompCmpArgLen::Dword, operation, value).map_err(|error| error.to_string())
}

/// Rules allowing a call whose `argument` is one of `values`.
fn one_of(argument: u8, values: &[u64]) -> Result<Vec<SeccompRule>, String> {
    values.iter().map(|&value| SeccompRule::new(vec![condition(argument, SeccompCmpOp::Eq, value)?]).map_err(|error| error.to_string())).collect()
}

/// A rule allowing a call whose `argument` has no bit outside `allowed`.
fn only_bits(argument: u8, allowed: u64) -> Result<Vec<SeccompRule>, String> {
    Ok(vec![SeccompRule::new(vec![condition(argument, SeccompCmpOp::MaskedEq(!allowed & u64::from(u32::MAX)), 0)?]).map_err(|error| error.to_string())?])
}

/// A file flag as the C library defines it, as a mask.
fn flag(value: libc::c_int) -> Result<u64, String> {
    u64::try_from(value).map_err(|_| String::from("a negative file flag"))
}

/// The calls whose arguments are restricted, for `role`.
fn restricted(role: Role, rules: &mut BTreeMap<i64, Vec<SeccompRule>>) -> Result<(), String> {
    // ioctl: the requests every role makes; for the sound helper also any
    // request of the sound devices' types.
    let mut ioctl = one_of(1, &IOCTL_REQUESTS)?;
    if role == Role::Sound {
        for kind in SOUND_IOCTL_TYPES {
            ioctl.push(SeccompRule::new(vec![condition(1, SeccompCmpOp::MaskedEq(IOCTL_TYPE), kind << 8)?]).map_err(|error| error.to_string())?);
        }
    }
    rules.insert(number(libc::SYS_ioctl), ioctl);
    // futex: the operation, whatever its flags.
    let operation_mask = !FUTEX_FLAGS & u64::from(u32::MAX);
    let operations: Vec<u64> =
        if role == Role::Sound { FUTEX_OPERATIONS.iter().chain(&FUTEX_PRIORITY_INHERITANCE).copied().collect() } else { FUTEX_OPERATIONS.to_vec() };
    let futex = operations
        .iter()
        .map(|&operation| SeccompRule::new(vec![condition(1, SeccompCmpOp::MaskedEq(operation_mask), operation)?]).map_err(|error| error.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    rules.insert(number(libc::SYS_futex), futex);
    // prctl: the options above, and PR_SET_VMA only to name a mapping.
    let set_vma = u64::try_from(libc::PR_SET_VMA).map_err(|_| "PR_SET_VMA")?;
    let anonymous_name = u64::try_from(libc::PR_SET_VMA_ANON_NAME).map_err(|_| "PR_SET_VMA_ANON_NAME")?;
    let mut prctl = one_of(0, &PRCTL_OPTIONS)?;
    prctl.push(
        SeccompRule::new(vec![condition(0, SeccompCmpOp::Eq, set_vma)?, condition(1, SeccompCmpOp::Eq, anonymous_name)?]).map_err(|error| error.to_string())?,
    );
    rules.insert(number(libc::SYS_prctl), prctl);
    rules.insert(number(libc::SYS_madvise), one_of(2, &MADVISE_ADVICE)?);
    // mmap's flags; its protection is the deny-list's for the script host.
    // The deny-list's rule for the script host's PROT_EXEC is kept by
    // letting every protection through here.
    rules.insert(number(libc::SYS_mmap), only_bits(3, MMAP_FLAGS)?);
    for syscall in [libc::SYS_mprotect, libc::SYS_pkey_mprotect] {
        rules.insert(number(syscall), only_bits(2, PROTECTIONS)?);
    }
    rules.insert(number(libc::SYS_mremap), only_bits(3, MREMAP_FLAGS)?);
    // fcntl: the commands above whatever their argument, and F_SETFL with
    // the file flags above only.
    let setfl_flags = libc::O_ACCMODE | libc::O_APPEND | libc::O_NONBLOCK | libc::O_SYNC | libc::O_LARGEFILE | libc::O_CLOEXEC | libc::O_NOATIME;
    let mut fcntl = one_of(1, &FCNTL_COMMANDS)?;
    fcntl.push(
        SeccompRule::new(vec![
            condition(1, SeccompCmpOp::Eq, flag(libc::F_SETFL)?)?,
            condition(2, SeccompCmpOp::MaskedEq(!flag(setfl_flags)? & u64::from(u32::MAX)), 0)?,
        ])
        .map_err(|error| error.to_string())?,
    );
    rules.insert(number(libc::SYS_fcntl), fcntl);
    rules.insert(number(libc::SYS_getrandom), only_bits(2, GETRANDOM_FLAGS)?);
    for syscall in [libc::SYS_clock_gettime, libc::SYS_clock_getres, libc::SYS_clock_nanosleep] {
        rules.insert(number(syscall), vec![SeccompRule::new(vec![condition(0, SeccompCmpOp::Le, LAST_CLOCK)?]).map_err(|error| error.to_string())?]);
    }
    // setsockopt: no filter program, device binding or mark at the socket
    // level, no upper-layer protocol at TCP's, nothing at any other level.
    let mut socket_level = vec![condition(1, SeccompCmpOp::Eq, SOL_SOCKET)?];
    for option in REFUSED_SOCKET_OPTIONS {
        socket_level.push(condition(2, SeccompCmpOp::Ne, option)?);
    }
    let setsockopt = vec![
        SeccompRule::new(socket_level).map_err(|error| error.to_string())?,
        SeccompRule::new(vec![condition(1, SeccompCmpOp::Eq, IP)?]).map_err(|error| error.to_string())?,
        SeccompRule::new(vec![condition(1, SeccompCmpOp::Eq, IPV6)?]).map_err(|error| error.to_string())?,
        SeccompRule::new(vec![condition(1, SeccompCmpOp::Eq, TCP)?, condition(2, SeccompCmpOp::Ne, TCP_ULP)?]).map_err(|error| error.to_string())?,
        SeccompRule::new(vec![condition(1, SeccompCmpOp::Eq, UDP)?]).map_err(|error| error.to_string())?,
    ];
    rules.insert(number(libc::SYS_setsockopt), setsockopt);
    #[cfg(target_arch = "x86_64")]
    rules.insert(number(libc::SYS_arch_prctl), one_of(0, &[ARCH_GET_UNTAG_MASK])?);
    Ok(())
}

/// The two roles' that write files: the mode of a file they have open, by
/// which the trusted core keeps its files the user's alone and the updater
/// gives a program its mode; the deny-list refuses it to every other role
/// (`seccomp`'s `file_attributes`, TODO-8324). Missing here, it ended the
/// trusted core, and the browser with it, at the second page of a history
/// already begun.
const FILE_WRITERS_ONLY: &[libc::c_long] = &[libc::SYS_fchmod];

/// The allow-list for `role` (TODO-8323): every call of [`EVERY_ROLE`] and
/// the role's own, the restricted calls with their arguments, and every
/// call of `refused`, the deny-list's, so that it answers as before; any
/// other call ends the process with a report (`SIGSYS`, [`refused`]).
pub(super) fn allow_list(role: Role, arch: TargetArch, refused_by_the_deny_list: impl Iterator<Item = i64>) -> Result<(), String> {
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
    restricted(role, &mut rules)?;
    let own: &[libc::c_long] = match role {
        Role::Sound => SOUND_ONLY,
        Role::Script => SCRIPT_ONLY,
        Role::Core | Role::Updater => FILE_WRITERS_ONLY,
        Role::Decoder | Role::Instruments | Role::Network | Role::Interface => &[],
    };
    let mut always: Vec<i64> = EVERY_ROLE.iter().chain(own).map(|&syscall| number(syscall)).collect();
    #[cfg(target_arch = "x86_64")]
    always.extend(EVERY_ROLE_X86_64.iter().map(|&syscall| number(syscall)));
    always.extend(refused_by_the_deny_list);
    for syscall in always {
        rules.entry(syscall).or_default();
    }
    report_refusals()?;
    let filter = SeccompFilter::new(rules, SeccompAction::Trap, SeccompAction::Allow, arch).map_err(|error| error.to_string())?;
    let program: BpfProgram = filter.try_into().map_err(|error: seccompiler::BackendError| error.to_string())?;
    #[cfg(target_arch = "x86_64")]
    let program: BpfProgram = x32_to_the_deny_list()?.into_iter().chain(program).collect();
    seccompiler::apply_filter(&program).map_err(|error| error.to_string())
}

/// The instructions put before the allow-list on x86-64: a call by an x32
/// number (`seccomp::X32_SYSCALL_BIT`) is let through here, so that the
/// filter written for them (`seccomp::no_x32`) answers it "operation not
/// permitted", as it did; the allow-list, whose rules match no x32 number,
/// would otherwise end the process for it. Every other call goes on to the
/// allow-list's own first instruction, which loads the architecture again.
#[cfg(target_arch = "x86_64")]
fn x32_to_the_deny_list() -> Result<BpfProgram, String> {
    use super::seccomp::{AUDIT_ARCH_X86_64, X32_SYSCALL_BIT, field, instruction};
    use libc::{BPF_ABS, BPF_JEQ, BPF_JGE, BPF_JMP, BPF_K, BPF_LD, BPF_RET, BPF_W, SECCOMP_RET_ALLOW, seccomp_data};
    let arch = field(std::mem::offset_of!(seccomp_data, arch))?;
    let nr = field(std::mem::offset_of!(seccomp_data, nr))?;
    Ok(vec![
        // 0: another architecture goes on to the allow-list (to 5).
        instruction(BPF_LD | BPF_W | BPF_ABS, 0, 0, arch)?,
        instruction(BPF_JMP | BPF_JEQ | BPF_K, 0, 3, AUDIT_ARCH_X86_64)?,
        // 2: an x32 number is the x32 filter's to refuse.
        instruction(BPF_LD | BPF_W | BPF_ABS, 0, 0, nr)?,
        instruction(BPF_JMP | BPF_JGE | BPF_K, 0, 1, X32_SYSCALL_BIT)?,
        instruction(BPF_RET | BPF_K, 0, 0, SECCOMP_RET_ALLOW)?,
        // 5: the allow-list follows.
    ])
}
