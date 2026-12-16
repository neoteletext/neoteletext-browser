//! The seccomp system-call filter: a denylist, with sockets only of the
//! families a role needs, and on x86-64 nothing by the x32 ABI's numbers.

use seccompiler::{BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter, SeccompRule, TargetArch};
use std::collections::BTreeMap;

use super::paths::families;
use crate::Role;

/// The architectures a filter can be written for.
pub(super) fn architecture() -> Option<TargetArch> {
    if cfg!(target_arch = "x86_64") {
        Some(TargetArch::x86_64)
    } else if cfg!(target_arch = "aarch64") {
        Some(TargetArch::aarch64)
    } else if cfg!(target_arch = "riscv64") {
        Some(TargetArch::riscv64)
    } else {
        None
    }
}

/// A system call number as a rule's key.
#[allow(clippy::useless_conversion, reason = "c_long is 64 bits here and 32 bits on 32-bit targets")]
fn number(syscall: libc::c_long) -> i64 {
    i64::from(syscall)
}

/// A rule that matches always.
fn always() -> Vec<SeccompRule> {
    Vec::new()
}

/// What every role is refused, with EPERM, whatever its arguments:
/// starting programs, tracing and reaching into other processes, and
/// the rest each group says.
const DENIED: &[libc::c_long] = &[
    libc::SYS_execve,
    libc::SYS_execveat,
    libc::SYS_ptrace,
    libc::SYS_process_vm_readv,
    libc::SYS_process_vm_writev,
    libc::SYS_kcmp,
    // A copy of another process's descriptor, which reaches whatever
    // that process holds open (decision 86).
    libc::SYS_pidfd_getfd,
    // Mounting and namespaces, after our own.
    libc::SYS_mount,
    libc::SYS_umount2,
    libc::SYS_pivot_root,
    libc::SYS_chroot,
    libc::SYS_unshare,
    libc::SYS_setns,
    // The new mount interface (TODO-7633), which builds a role's own
    // root before this filter is installed and is no helper's to use
    // afterwards: refused as defence in depth against a later mistake
    // in the root's making or a flaw in the kernel's code for it.
    libc::SYS_open_tree,
    libc::SYS_move_mount,
    libc::SYS_mount_setattr,
    libc::SYS_fsopen,
    libc::SYS_fsconfig,
    libc::SYS_fsmount,
    libc::SYS_fspick,
    // A change of identity or of capabilities (TODO-8325): every
    // capability is dropped before this filter (`namespace`), and
    // none of these is any helper's to use.
    libc::SYS_setuid,
    libc::SYS_setgid,
    libc::SYS_setreuid,
    libc::SYS_setregid,
    libc::SYS_setresuid,
    libc::SYS_setresgid,
    libc::SYS_setfsuid,
    libc::SYS_setfsgid,
    libc::SYS_setgroups,
    libc::SYS_capset,
    // Kernel interfaces a helper has no use for.
    libc::SYS_io_uring_setup,
    libc::SYS_io_uring_enter,
    libc::SYS_io_uring_register,
    libc::SYS_bpf,
    libc::SYS_keyctl,
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_userfaultfd,
    libc::SYS_perf_event_open,
    libc::SYS_kexec_load,
    libc::SYS_kexec_file_load,
    libc::SYS_reboot,
    libc::SYS_swapon,
    libc::SYS_swapoff,
    libc::SYS_init_module,
    libc::SYS_finit_module,
    libc::SYS_delete_module,
    libc::SYS_acct,
    libc::SYS_settimeofday,
    libc::SYS_clock_settime,
    libc::SYS_adjtimex,
    libc::SYS_sethostname,
    libc::SYS_setdomainname,
    libc::SYS_open_by_handle_at,
    libc::SYS_fanotify_init,
    // Special files (finding P06-1, TODO-7592 step 3): no role makes a
    // FIFO, a socket node or a device, and a FIFO left where the
    // launcher reads blocked its every start. The C library's `mkfifo`
    // and `mkfifoat` are `mknodat`.
    libc::SYS_mknodat,
    // System V's shared memory, semaphores and message queues, and
    // POSIX message queues (TODO-8323): kept by the kernel for the
    // whole IPC namespace, which is the host's, and used by no helper.
    libc::SYS_shmget,
    libc::SYS_shmat,
    libc::SYS_shmctl,
    libc::SYS_shmdt,
    libc::SYS_semget,
    libc::SYS_semop,
    libc::SYS_semtimedop,
    libc::SYS_semctl,
    libc::SYS_msgget,
    libc::SYS_msgsnd,
    libc::SYS_msgrcv,
    libc::SYS_msgctl,
    libc::SYS_mq_open,
    libc::SYS_mq_unlink,
    libc::SYS_mq_timedsend,
    libc::SYS_mq_timedreceive,
    libc::SYS_mq_notify,
    libc::SYS_mq_getsetattr,
    // Moving data between descriptors in the kernel (TODO-8323): the
    // standard library's copies try these first and, refused, copy
    // through memory instead; no helper needs them, and refused here
    // rather than ended by the allow-list for that reason.
    libc::SYS_splice,
    libc::SYS_tee,
    libc::SYS_vmsplice,
    libc::SYS_sendfile,
    // Advice on another process's memory, named by a descriptor a
    // filter cannot follow to its process (finding P03-1): no helper
    // has a use for it, so it is refused whole, as the other calls by
    // such a descriptor are (`signals`).
    libc::SYS_process_madvise,
    // A process group or session of its own (TODO-8323): a helper stays
    // in the group and session the broker started it in.
    libc::SYS_setpgid,
    libc::SYS_setsid,
];

/// The seccomp filter for `role`: what is denied, with EPERM.
pub(super) fn seccomp(role: Role, arch: TargetArch) -> Result<(), String> {
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
    for &syscall in DENIED {
        rules.insert(number(syscall), always());
    }
    #[cfg(target_arch = "x86_64")]
    for syscall in [libc::SYS_fork, libc::SYS_vfork, libc::SYS_iopl, libc::SYS_ioperm, libc::SYS_mknod] {
        rules.insert(number(syscall), always());
    }
    file_attributes(role, &mut rules);
    rules.insert(number(libc::SYS_ioctl), terminal()?);
    signals(&mut rules)?;
    other_processes(&mut rules)?;
    // A new thread only, with exactly the flags the C library's
    // `pthread_create` gives it (TODO-8325): any other `clone` is a new
    // process, or a thread that would carry a namespace flag such as
    // `CLONE_NEWNET` into a namespace of its own.
    let not_a_plain_thread =
        SeccompRule::new(vec![SeccompCondition::new(0, SeccompCmpArgLen::Qword, SeccompCmpOp::Ne, thread_flags()?).map_err(|error| error.to_string())?])
            .map_err(|error| error.to_string())?;
    rules.insert(number(libc::SYS_clone), vec![not_a_plain_thread]);
    sockets(role, &mut rules)?;
    // No persona but the one it has, in any role (TODO-8323): only the
    // query, so `READ_IMPLIES_EXEC`, under which every readable mapping is
    // executable, is never set, nor any other persona.
    rules.insert(number(libc::SYS_personality), vec![rule(&[(PERSONA_ARGUMENT, SeccompCmpOp::Ne, PERSONALITY_QUERY)])?]);
    if role == Role::Script {
        no_executable_memory(&mut rules)?;
    }
    let refused = u32::try_from(libc::EPERM).map_err(|_| "EPERM")?;
    // What the deny-list names, and `clone3` below, the allow-list lets
    // through to them, so that each is still answered as it was.
    let named: Vec<i64> = rules.keys().copied().chain([number(libc::SYS_clone3)]).collect();
    let filter = SeccompFilter::new(rules, SeccompAction::Allow, SeccompAction::Errno(refused), arch).map_err(|error| error.to_string())?;
    let program: BpfProgram = filter.try_into().map_err(|error: seccompiler::BackendError| error.to_string())?;
    seccompiler::apply_filter(&program).map_err(|error| error.to_string())?;
    // clone3's flags are in memory the filter cannot read; "not
    // implemented" makes the C library fall back to clone, which the rule
    // above inspects.
    let not_implemented = u32::try_from(libc::ENOSYS).map_err(|_| "ENOSYS")?;
    let mut clone3 = BTreeMap::new();
    clone3.insert(number(libc::SYS_clone3), always());
    let filter = SeccompFilter::new(clone3, SeccompAction::Allow, SeccompAction::Errno(not_implemented), arch).map_err(|error| error.to_string())?;
    let program: BpfProgram = filter.try_into().map_err(|error: seccompiler::BackendError| error.to_string())?;
    seccompiler::apply_filter(&program).map_err(|error| error.to_string())?;
    #[cfg(target_arch = "x86_64")]
    seccompiler::apply_filter(&no_x32(refused)?).map_err(|error| error.to_string())?;
    // Last, as it lets no further filter be installed (TODO-8323).
    super::allowed::allow_list(role, arch, named.into_iter())
}

/// `fchmodat2(2)`, `setxattrat(2)`, `removexattrat(2)` and
/// `file_setattr(2)`: calls newer than the `libc` crate's tables, numbered
/// alike on every architecture since Linux 5.1 unified the numbers from 424
/// on (`include/uapi/asm-generic/unistd.h`, `scripts/syscall.tbl`).
const SYS_FCHMODAT2: libc::c_long = 452;
/// See [`SYS_FCHMODAT2`].
const SYS_SETXATTRAT: libc::c_long = 463;
/// See [`SYS_FCHMODAT2`].
const SYS_REMOVEXATTRAT: libc::c_long = 466;
/// See [`SYS_FCHMODAT2`].
const SYS_FILE_SETATTR: libc::c_long = 469;

/// No change to a file's attributes rather than its contents (TODO-8324,
/// DEC-8322): its mode, owner, times and extended attributes. Landlock
/// covers reading, writing, making, removing and renaming, but none of
/// these, so without this rule a helper could make a file of the user's it
/// may not open readable by all, or change its times or attributes,
/// anywhere it can name (`sandboxing.md` section 9.11). No role changes an owner, a time or an extended attribute.
/// A mode is set only on a file a role has open, by `fchmod`, and only by
/// the two roles that write files: the trusted core keeps its files the
/// user's alone, and the updater gives a program its mode.
fn file_attributes(role: Role, rules: &mut BTreeMap<i64, Vec<SeccompRule>>) {
    let refused: &[libc::c_long] = &[
        libc::SYS_fchmodat,
        SYS_FCHMODAT2,
        libc::SYS_fchownat,
        libc::SYS_fchown,
        libc::SYS_utimensat,
        libc::SYS_setxattr,
        libc::SYS_lsetxattr,
        libc::SYS_fsetxattr,
        libc::SYS_removexattr,
        libc::SYS_lremovexattr,
        libc::SYS_fremovexattr,
        SYS_SETXATTRAT,
        SYS_REMOVEXATTRAT,
        SYS_FILE_SETATTR,
    ];
    for &syscall in refused {
        rules.insert(number(syscall), always());
    }
    #[cfg(target_arch = "x86_64")]
    for syscall in [libc::SYS_chmod, libc::SYS_chown, libc::SYS_lchown, libc::SYS_utime, libc::SYS_utimes, libc::SYS_futimesat] {
        rules.insert(number(syscall), always());
    }
    if !matches!(role, Role::Core | Role::Updater) {
        rules.insert(number(libc::SYS_fchmod), always());
    }
}

/// The flags of a thread as the C library's `pthread_create` makes one on
/// Linux (glibc's `sysdeps/unix/sysv/linux/createthread.c`, `clone_flags`),
/// the one `clone` a helper may make (TODO-8325): the same memory, file
/// system information, descriptors, signal handlers and System V semaphore
/// undo, as a thread of this process, with its thread storage and the
/// thread number written for the parent and cleared for the child.
pub(super) fn thread_flags() -> Result<u64, String> {
    let flags = libc::CLONE_VM
        | libc::CLONE_FS
        | libc::CLONE_FILES
        | libc::CLONE_SIGHAND
        | libc::CLONE_THREAD
        | libc::CLONE_SYSVSEM
        | libc::CLONE_SETTLS
        | libc::CLONE_PARENT_SETTID
        | libc::CLONE_CHILD_CLEARTID;
    u64::try_from(flags).map_err(|_| String::from("a thread's flags"))
}

/// Sockets: none for a decoder or the trusted core; for the others, a
/// socket of a family the role has no use for is refused.
fn sockets(role: Role, rules: &mut BTreeMap<i64, Vec<SeccompRule>>) -> Result<(), String> {
    let allowed = families(role);
    if allowed.is_empty() {
        for syscall in [libc::SYS_socket, libc::SYS_socketpair, libc::SYS_connect, libc::SYS_bind, libc::SYS_listen, libc::SYS_accept4] {
            rules.insert(number(syscall), always());
        }
        if role.is_connected_by_the_broker() {
            handed_sockets_stay_put(rules)?;
        }
        return Ok(());
    }
    // Every condition of one rule must hold, so one rule says "none of
    // these families".
    let other_family: Vec<(u8, SeccompCmpOp, u64)> = allowed.iter().map(|&family| (0, SeccompCmpOp::Ne, family)).collect();
    let mut socket = vec![rule(&other_family)?];
    // Of netlink, routing alone, which the resolver asks for the host's
    // address families (decision 86); the rules of one call are
    // alternatives, so this refuses every other netlink protocol.
    let netlink = libc::AF_NETLINK as u64;
    if allowed.contains(&netlink) {
        let route = u64::try_from(libc::NETLINK_ROUTE).map_err(|_| "NETLINK_ROUTE")?;
        socket.push(rule(&[(0, SeccompCmpOp::Eq, netlink), (2, SeccompCmpOp::Ne, route)])?);
    }
    rules.insert(number(libc::SYS_socket), socket);
    rules.insert(number(libc::SYS_listen), always());
    rules.insert(number(libc::SYS_accept4), always());
    Ok(())
}

/// A socket the broker handed over stays connected where the broker
/// connected it (DEC-7502 item 8): it lives in the broker's network
/// namespace, and Linux lets a connected UDP socket send to another
/// address given with `sendto`, so `sendto` is refused with any
/// destination (its fifth argument, the address, not null), and `sendmsg`
/// and `sendmmsg`, whose destination lies in memory a filter cannot read,
/// whole. `connect` is refused with every other socket call above. The
/// C library's `send` is `sendto` with no address, which stays.
fn handed_sockets_stay_put(rules: &mut BTreeMap<i64, Vec<SeccompRule>>) -> Result<(), String> {
    /// `sendto`'s destination address is its fifth argument.
    const SENDTO_ADDRESS: u8 = 4;
    let with_address =
        SeccompRule::new(vec![SeccompCondition::new(SENDTO_ADDRESS, SeccompCmpArgLen::Qword, SeccompCmpOp::Ne, 0).map_err(|error| error.to_string())?])
            .map_err(|error| error.to_string())?;
    rules.insert(number(libc::SYS_sendto), vec![with_address]);
    for syscall in [libc::SYS_sendmsg, libc::SYS_sendmmsg] {
        rules.insert(number(syscall), always());
    }
    Ok(())
}

/// Signals only to the helper itself (decision 94, finding F-60): the
/// user's other processes, the broker among them, run as the same user, so
/// without this a compromised helper could stop the broker or kill the
/// user's editor. The calls that name a process by its number may name
/// only this one, read now, before the filter, since no process can be
/// started after it; `tkill` names a thread of any process and the pidfd
/// calls a process by a descriptor, so they are refused whole. Landlock
/// 6's signal scoping would do it, but needs Linux 6.12 (decision 94).
fn signals(rules: &mut BTreeMap<i64, Vec<SeccompRule>>) -> Result<(), String> {
    let own = u64::from(std::process::id());
    for syscall in [libc::SYS_kill, libc::SYS_tgkill, libc::SYS_rt_sigqueueinfo, libc::SYS_rt_tgsigqueueinfo] {
        rules.insert(number(syscall), vec![rule(&[(0, SeccompCmpOp::Ne, own)])?]);
    }
    for syscall in [libc::SYS_tkill, libc::SYS_pidfd_open, libc::SYS_pidfd_send_signal] {
        rules.insert(number(syscall), always());
    }
    Ok(())
}

/// `PRIO_PROCESS` (`getpriority(2)`): the `which` of `setpriority` that
/// names one process, the only one a helper may use.
#[allow(clippy::cast_lossless, reason = "PRIO_PROCESS is a c_uint with glibc and a c_int with musl, and `u64::from` is no constant function")]
const WHICH_PRIORITY_OF_A_PROCESS: u64 = libc::PRIO_PROCESS as u64;
/// `IOPRIO_WHO_PROCESS` (`include/uapi/linux/ioprio.h`, `ioprio_set(2)`):
/// the `which` of `ioprio_set` that names one process or thread. The `libc`
/// crate does not define it.
const WHICH_IO_PRIORITY_OF_A_PROCESS: u64 = 1;
/// The argument that names the process in the calls [`other_processes`]
/// restricts by one argument: the first of each (`prlimit(2)`,
/// `sched_setaffinity(2)`, `sched_setparam(2)`, `sched_setscheduler(2)`,
/// `sched_setattr(2)`, `migrate_pages(2)`, `move_pages(2)`,
/// `get_robust_list(2)`).
const PROCESS_ARGUMENT: u8 = 0;
/// The argument of `setpriority(2)` and `ioprio_set(2)` that says what
/// kind of thing is named: a process, a process group or a user.
const WHICH_ARGUMENT: u8 = 0;
/// The argument of the same two calls that says which one.
const WHO_ARGUMENT: u8 = 1;
/// The process number that means "the caller" in every call
/// [`other_processes`] restricts.
const THE_CALLER: u64 = 0;

/// Limits, scheduling and memory placement only of the helper itself
/// (finding P03-1 of the 3 December 2026 review, TODO-7588; decision 94's
/// purpose): the kernel lets a process set the resource limits, the
/// priority, the scheduling and the memory placement of any process of the
/// same user, so without this a compromised helper had the broker or the
/// user's editor killed by giving it a processor-time limit of one second
/// (`prlimit64`), or slowed everything the user runs (`setpriority` with
/// `PRIO_USER`). Each call that names a process by its number may name only
/// the caller (0) or this process, its number read now, before the filter,
/// as [`signals`] reads it. `setpriority` and `ioprio_set` name a kind
/// first, a process, a process group or a user, so they are refused for
/// every kind but a process. A thread of the helper named by its own
/// number, which is not the process's, is refused too: every caller in the
/// browser names the calling thread as 0 (`scheduling`).
fn other_processes(rules: &mut BTreeMap<i64, Vec<SeccompRule>>) -> Result<(), String> {
    let own = u64::from(std::process::id());
    let another = |argument: u8| rule(&[(argument, SeccompCmpOp::Ne, THE_CALLER), (argument, SeccompCmpOp::Ne, own)]);
    for syscall in [
        libc::SYS_prlimit64,
        libc::SYS_sched_setaffinity,
        libc::SYS_sched_setparam,
        libc::SYS_sched_setscheduler,
        libc::SYS_sched_setattr,
        libc::SYS_migrate_pages,
        libc::SYS_move_pages,
        libc::SYS_get_robust_list,
    ] {
        rules.insert(number(syscall), vec![another(PROCESS_ARGUMENT)?]);
    }
    // The rules of one call are alternatives: another kind than a process,
    // or another process.
    // Their readings too (TODO-8323): another process's priority is not a
    // helper's to know.
    for (syscall, a_process) in [
        (libc::SYS_setpriority, WHICH_PRIORITY_OF_A_PROCESS),
        (libc::SYS_ioprio_set, WHICH_IO_PRIORITY_OF_A_PROCESS),
        (libc::SYS_getpriority, WHICH_PRIORITY_OF_A_PROCESS),
        (libc::SYS_ioprio_get, WHICH_IO_PRIORITY_OF_A_PROCESS),
    ] {
        rules.insert(number(syscall), vec![rule(&[(WHICH_ARGUMENT, SeccompCmpOp::Ne, a_process)])?, another(WHO_ARGUMENT)?]);
    }
    Ok(())
}

/// The protection argument of `mmap(2)`, `mprotect(2)` and
/// `pkey_mprotect(2)`: the third of each.
const PROTECTION_ARGUMENT: u8 = 2;
/// The one argument of `personality(2)`, the persona.
const PERSONA_ARGUMENT: u8 = 0;
/// The persona `personality(2)` takes as a query: it returns the current
/// persona and changes nothing. The kernel takes the argument as an
/// `unsigned int`, so its low 32 bits, which the rule compares, are all of
/// it.
pub(super) const PERSONALITY_QUERY: u64 = 0xffff_ffff;

/// The script host may make no memory executable, from its first
/// instruction on (DEC-7699 item 1; TODO-7703): the code it runs, the
/// script engine's compiled module, lies in the program's own signed
/// image (`neoteletext-script-code`), so a script host never needs a page
/// made executable, and one compromised through the engine can neither
/// write code and run it nor make the process able to.
///
/// - `mmap`, `mprotect` and `pkey_mprotect` are refused when their
///   protection has `PROT_EXEC`. That refuses a page made executable in
///   place, one mapped executable fresh, and a second, executable mapping
///   of a memory file (`memfd_create`), which the copy-on-write images of
///   the module's memory need and so stays allowed.
/// - `personality` is refused but for its query, in every role
///   (`seccomp`).
/// - System V shared memory, whose `shmat` with `SHM_EXEC` maps it
///   executable, is refused to every role with the rest of System V's
///   calls (`seccomp`).
fn no_executable_memory(rules: &mut BTreeMap<i64, Vec<SeccompRule>>) -> Result<(), String> {
    let executable = u64::try_from(libc::PROT_EXEC).map_err(|_| "PROT_EXEC")?;
    for syscall in [libc::SYS_mmap, libc::SYS_mprotect, libc::SYS_pkey_mprotect] {
        rules.insert(number(syscall), vec![rule(&[(PROTECTION_ARGUMENT, SeccompCmpOp::MaskedEq(executable), executable)])?]);
    }
    Ok(())
}

/// One rule: every condition, each on a 32-bit argument, must hold.
fn rule(conditions: &[(u8, SeccompCmpOp, u64)]) -> Result<SeccompRule, String> {
    let conditions = conditions
        .iter()
        .map(|(argument, operation, value)| SeccompCondition::new(*argument, SeccompCmpArgLen::Dword, operation.clone(), *value))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    SeccompRule::new(conditions).map_err(|error| error.to_string())
}

/// No typing into a terminal (finding F-22): `TIOCSTI` queues input for
/// the user's shell, as `TIOCLINUX` does on a virtual console. A helper the
/// broker starts holds no terminal at all, its standard error being a pipe
/// the broker relays (finding P03-4, TODO-7597 section 1), which is what
/// keeps it from the terminal's other requests; this stays for a process
/// that was handed a terminal all the same, since Landlock's device rule
/// does not cover a descriptor opened before it. Nor taking a terminal's
/// foreground (`TIOCSPGRP`, TODO-8323), which the allow-list lets through
/// to be refused here rather than ended.
fn terminal() -> Result<Vec<SeccompRule>, String> {
    [libc::TIOCSTI, libc::TIOCLINUX, libc::TIOCSPGRP]
        .into_iter()
        .map(|request| {
            #[allow(clippy::useless_conversion, reason = "an ioctl request is a c_ulong with glibc and a c_int with musl")]
            let request = u64::try_from(request).map_err(|_| "a terminal request")?;
            rule(&[(1, SeccompCmpOp::Eq, request)])
        })
        .collect()
}

/// `AUDIT_ARCH_X86_64` (`include/uapi/linux/audit.h`: `EM_X86_64 |
/// __AUDIT_ARCH_64BIT | __AUDIT_ARCH_LE`), the architecture the x32 ABI
/// shares with x86-64.
#[cfg(target_arch = "x86_64")]
pub(super) const AUDIT_ARCH_X86_64: u32 = libc::EM_X86_64 as u32 | AUDIT_ARCH_64BIT | AUDIT_ARCH_LE;
/// `__AUDIT_ARCH_64BIT` and `__AUDIT_ARCH_LE` (`include/uapi/linux/audit.h`).
#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH_64BIT: u32 = 0x8000_0000;
#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH_LE: u32 = 0x4000_0000;
/// `__X32_SYSCALL_BIT` (`arch/x86/include/uapi/asm/unistd.h`): a system
/// call number with it set is the x32 ABI's.
#[cfg(target_arch = "x86_64")]
pub(super) const X32_SYSCALL_BIT: u32 = 0x4000_0000;

/// One BPF instruction (`include/uapi/linux/filter.h`).
#[cfg(target_arch = "x86_64")]
pub(super) fn instruction(code: u32, jump_true: u8, jump_false: u8, value: u32) -> Result<seccompiler::sock_filter, String> {
    let code = u16::try_from(code).map_err(|_| "a BPF code beyond 16 bits")?;
    Ok(seccompiler::sock_filter { code, jt: jump_true, jf: jump_false, k: value })
}

/// The offset of a field of `seccomp_data`, as a BPF load takes it.
#[cfg(target_arch = "x86_64")]
pub(super) fn field(offset: usize) -> Result<u32, String> {
    u32::try_from(offset).map_err(|_| String::from("a seccomp_data offset beyond 32 bits"))
}

/// A filter refusing, with `refused`, every system call by an x32 number
/// (finding F-21): x32 shares x86-64's architecture value, which is all
/// seccompiler checks, so a call by its x32 number matches none of the
/// filter's rules, and with "allow" for what matches none, `execve`,
/// `bpf` or `io_uring_setup` would run where the kernel has x32. Written
/// by hand: seccompiler has no such check.
#[cfg(target_arch = "x86_64")]
fn no_x32(refused: u32) -> Result<BpfProgram, String> {
    use libc::{BPF_ABS, BPF_JEQ, BPF_JGE, BPF_JMP, BPF_K, BPF_LD, BPF_RET, BPF_W, SECCOMP_RET_ALLOW, SECCOMP_RET_DATA, SECCOMP_RET_ERRNO, seccomp_data};
    let arch = field(std::mem::offset_of!(seccomp_data, arch))?;
    let nr = field(std::mem::offset_of!(seccomp_data, nr))?;
    let errno = SECCOMP_RET_ERRNO | (refused & SECCOMP_RET_DATA);
    Ok(vec![
        // 0: another architecture is the first filter's to refuse; allow.
        instruction(BPF_LD | BPF_W | BPF_ABS, 0, 0, arch)?,
        instruction(BPF_JMP | BPF_JEQ | BPF_K, 0, 3, AUDIT_ARCH_X86_64)?,
        // 2: an x32 number is refused.
        instruction(BPF_LD | BPF_W | BPF_ABS, 0, 0, nr)?,
        instruction(BPF_JMP | BPF_JGE | BPF_K, 0, 1, X32_SYSCALL_BIT)?,
        instruction(BPF_RET | BPF_K, 0, 0, errno)?,
        // 5: anything else is the first filter's to decide.
        instruction(BPF_RET | BPF_K, 0, 0, SECCOMP_RET_ALLOW)?,
    ])
}
