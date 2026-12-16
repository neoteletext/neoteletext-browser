//! How Linux schedules the browser's threads: a short slice, so that a
//! thread woken by a key, a sound message or a frame runs at once rather
//! than after whatever else holds its processor (neoteletext-common's
//! `docs/page-rules.md` RULE-64 and RULE-65; DEC-6753).
//!
//! Linux's fair scheduler (EEVDF, since Linux 6.6) gives each thread a
//! slice, 2.8 milliseconds on the timed test's machine (`se.slice` in
//! `/proc/PID/sched`), and lets the thread on a processor run to the end
//! of it before a thread just woken there may run. The timed test measured
//! that as the browser's hand-offs under load: each wake of the thread a
//! key or a sound message was written to waited up to 2 to 4 milliseconds,
//! runnable and not running. Since Linux 6.12 a thread may ask for a
//! shorter slice of its own (`sched_setattr(2)`, `sched_runtime` with
//! `SCHED_OTHER`, kept between 0.1 and 100 milliseconds by the kernel),
//! and one woken with a shorter slice than the running thread's displaces
//! it (the scheduler's `PREEMPT_SHORT`) at the next scheduling point, at
//! most a timer tick away. It needs no privilege and changes no share of
//! the processor: the slice says how soon a thread runs, not how much.
//!
//! The broker, which alone is unconfined, gives the sound path's two
//! threads real-time precedence (DEC-8106): the calls it makes on another
//! process's thread, and the reading of `/proc` that makes sure the
//! thread is that process's own, are here.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "file access: the confinement's own reading of this process's scheduling in /proc (DEC-7471 item 1)"
)]
#![expect(
    unsafe_code,
    reason = "sched_setattr, sched_setscheduler, getpriority, setpriority, prlimit64 and getrusage, which neither the standard library nor libc's safe items offer"
)]

use std::io;

/// The slice asked for, in nanoseconds: shorter than any one wake's work
/// on the way of a key (at most 0.3 milliseconds of processor time per hop
/// in the timed test of 19 November 2026), so a woken thread's deadline
/// comes before a busy one's, and above the kernel's least, 0.1
/// milliseconds (`kernel/sched/syscalls.c`).
pub const SLICE_NANOSECONDS: u64 = 200_000;

/// The structure's size as the kernel's first version of it has it
/// (`SCHED_ATTR_SIZE_VER0`), which is libc's `sched_attr`.
const SCHED_ATTR_SIZE: u32 = 48;
const _: () = assert!(size_of::<libc::sched_attr>() == SCHED_ATTR_SIZE as usize, "libc's sched_attr is the kernel's first version");

/// Asks for [`SLICE_NANOSECONDS`] for the calling thread, keeping its
/// policy, `SCHED_OTHER`, and its nice value, so that the threads and
/// processes it starts afterwards inherit both (`sched(7)`: a child
/// inherits its parent's scheduling attributes through `fork` and
/// `execve`).
///
/// # Errors
/// When the kernel refuses: one older than 6.12 ignores the slice and
/// says nothing, and one that refuses `sched_setattr` gives its error.
pub fn ask_for_short_slices() -> io::Result<()> {
    // getpriority returns the nice value, which may be -1, so the error is
    // told apart by errno (getpriority(2)).
    clear_errno();
    // SAFETY: no pointer is passed; PRIO_PROCESS with 0 is the caller.
    let nice = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
    if nice == -1 && io::Error::last_os_error().raw_os_error().is_some_and(|code| code != 0) {
        return Err(io::Error::last_os_error());
    }
    let policy = u32::try_from(libc::SCHED_OTHER).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let attributes = libc::sched_attr {
        size: SCHED_ATTR_SIZE,
        sched_policy: policy,
        sched_flags: 0,
        sched_nice: nice,
        sched_priority: 0,
        sched_runtime: SLICE_NANOSECONDS,
        sched_deadline: 0,
        sched_period: 0,
    };
    // SAFETY: the attributes are a live sched_attr of the size given in
    // it; pid 0 is the calling thread, and the flags argument is 0.
    let result = unsafe { libc::syscall(libc::SYS_sched_setattr, 0, &raw const attributes, 0) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Sets errno to 0, for a call whose result cannot tell an error.
fn clear_errno() {
    // SAFETY: __errno_location gives the calling thread's own errno.
    unsafe { *libc::__errno_location() = 0 };
}

/// Microseconds in a second, for a `timeval`.
#[cfg(feature = "timed-test")]
const MICROSECONDS_PER_SECOND: u64 = 1_000_000;

/// The calling thread's number, its processor time in microseconds, and
/// its voluntary and involuntary context switches (`gettid(2)`,
/// `getrusage(2)` with `RUSAGE_THREAD`): for the timed test's marks
/// (RULE-66), which tell a hop's time apart as work, a wait to run or a
/// wait for input, in every process, confined or not.
#[cfg(feature = "timed-test")]
#[must_use]
pub fn thread_usage() -> Option<[u64; 4]> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: the buffer is a live rusage, which the call writes whole.
    if unsafe { libc::getrusage(libc::RUSAGE_THREAD, usage.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: the kernel wrote it, and it was zeroed before.
    let usage = unsafe { usage.assume_init() };
    // SAFETY: gettid takes nothing and cannot fail.
    let thread = u64::try_from(unsafe { libc::gettid() }).ok()?;
    let microseconds =
        |time: libc::timeval| u64::try_from(time.tv_sec).ok()?.checked_mul(MICROSECONDS_PER_SECOND)?.checked_add(u64::try_from(time.tv_usec).ok()?);
    let ran = microseconds(usage.ru_utime)?.checked_add(microseconds(usage.ru_stime)?)?;
    Some([thread, ran, u64::try_from(usage.ru_nvcsw).ok()?, u64::try_from(usage.ru_nivcsw).ok()?])
}

/// The most threads of one helper the broker reads before it refuses to
/// look further for a thread it was told of: the sound helper runs about
/// a dozen (its loop, the core's reader, the device's thread, one reader
/// per link), and a helper that made thousands to slow the broker down is
/// refused rather than read (DEC-8106).
pub const MOST_THREADS_READ: usize = 1_024;

/// The one process `parent` started, as `/proc` lists each of its threads'
/// children (`proc(5)`, `/proc/PID/task/TID/children`): the sound helper
/// itself, of the waiter the broker started, which forks it into its own
/// process namespace (`processes::own_processes`). Read while the broker
/// holds `parent` unreaped, so `parent`'s number is its own; and the
/// waiter reaps its child only to end itself, so a child it lists is
/// still its own.
///
/// # Errors
/// When `parent` has no child or more than one, or `/proc` cannot be read.
pub(crate) fn only_child(parent: u32) -> io::Result<u32> {
    let mut children = Vec::new();
    for task in std::fs::read_dir(format!("/proc/{parent}/task"))?.take(MOST_THREADS_READ) {
        let listed = std::fs::read_to_string(task?.path().join("children"))?;
        for child in listed.split_whitespace() {
            children.push(child.parse::<u32>().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "a child's number"))?);
        }
    }
    match children.as_slice() {
        [child] => Ok(*child),
        [] => Err(io::Error::new(io::ErrorKind::NotFound, format!("process {parent} has no child"))),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, format!("process {parent} has {} children, not one", children.len()))),
    }
}

/// The number, in the broker's own process namespace, of the thread of
/// `process` that is `reported` in its own (the last number of its
/// `NSpid` line in `/proc/PID/task/TID/status`, `proc(5)`), as the model
/// of `sandboxing.md` section 18 finds it; none when no thread of `process`
/// is so numbered, which is a thread of another process or none at all.
/// A thread of a process with no process namespace of its own has one
/// number in its `NSpid` line, the same in both.
///
/// # Errors
/// When `process` has more than [`MOST_THREADS_READ`] threads, or `/proc`
/// cannot be read.
pub(crate) fn thread_of(process: u32, reported: u32) -> io::Result<Option<u32>> {
    let mut read = 0_usize;
    for task in std::fs::read_dir(format!("/proc/{process}/task"))? {
        read = read.saturating_add(1);
        if read > MOST_THREADS_READ {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("process {process} has more than {MOST_THREADS_READ} threads")));
        }
        let status = match std::fs::read_to_string(task?.path().join("status")) {
            Ok(status) => status,
            // A thread that ended while the folder was read.
            Err(error) if error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH) => continue,
            Err(error) => return Err(error),
        };
        let Some(numbers) = status.lines().find_map(|line| line.strip_prefix("NSpid:")) else {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "a thread's status without its NSpid line"));
        };
        let numbers: Vec<u32> = numbers
            .split_whitespace()
            .map(str::parse)
            .collect::<Result<_, _>>()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "a thread's NSpid line"))?;
        if let (Some(global), Some(own)) = (numbers.first(), numbers.last())
            && *own == reported
        {
            return Ok(Some(*global));
        }
    }
    Ok(None)
}

/// Bounds the time each real-time thread of `process` may run without
/// blocking to `microseconds`, soft and hard alike (`RLIMIT_RTTIME`,
/// `getrlimit(2)`): a thread past it is killed by the kernel. The broker
/// sets it before any thread of `process` is given a real-time policy, and
/// the helper, unprivileged, can lower it but never raise it.
///
/// # Errors
/// When the kernel refuses.
pub(crate) fn limit_realtime(process: u32, microseconds: u64) -> io::Result<()> {
    let pid = libc::pid_t::try_from(process).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let limit = libc::rlimit64 { rlim_cur: microseconds, rlim_max: microseconds };
    // SAFETY: the new limit is a live rlimit64, and no old one is asked
    // for.
    if unsafe { libc::prlimit64(pid, libc::RLIMIT_RTTIME, &raw const limit, std::ptr::null_mut()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Lowers the calling process's own limits on precedence, soft and hard,
/// to at most `priority` for a real-time policy (`RLIMIT_RTPRIO`), at most
/// `nice_limit` for its nice value (`RLIMIT_NICE`, whose ceiling on the nice
/// value is 20 minus the limit, `getrlimit(2)`) and at most `microseconds`
/// of real-time running without blocking (`RLIMIT_RTTIME`): a desktop that
/// grants its user real-time priority, as an `audio` group's
/// `limits.conf` does, then grants a confined helper no more than its role
/// needs (DEC-8106). A process may always lower its own limits; it may raise
/// a hard one again only with `CAP_SYS_RESOURCE`.
///
/// # Errors
/// When the kernel refuses.
pub(crate) fn cap_own_precedence(priority: u64, nice_limit: u64, microseconds: u64) -> io::Result<()> {
    cap_precedence(0, priority, nice_limit, microseconds)
}

/// [`cap_own_precedence`] for `process`, 0 being the caller.
fn cap_precedence(process: libc::pid_t, priority: u64, nice_limit: u64, microseconds: u64) -> io::Result<()> {
    for (resource, ceiling) in [(libc::RLIMIT_RTPRIO, priority), (libc::RLIMIT_NICE, nice_limit), (libc::RLIMIT_RTTIME, microseconds)] {
        let mut limit = libc::rlimit64 { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: no new limit is given, and the old one is written to a
        // live rlimit64.
        if unsafe { libc::prlimit64(process, resource, std::ptr::null(), &raw mut limit) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let capped = libc::rlimit64 { rlim_cur: limit.rlim_cur.min(ceiling), rlim_max: limit.rlim_max.min(ceiling) };
        // SAFETY: the new limit is a live rlimit64, and no old one is asked
        // for.
        if unsafe { libc::prlimit64(process, resource, &raw const capped, std::ptr::null_mut()) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// The hard bound on the real-time running of `process`'s threads, in
/// microseconds (`RLIMIT_RTTIME`); `RLIM_INFINITY` for none.
///
/// # Errors
/// When the kernel refuses.
#[cfg(test)]
pub(crate) fn realtime_limit(process: u32) -> io::Result<u64> {
    let pid = libc::pid_t::try_from(process).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut limit = libc::rlimit64 { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: no new limit is given, and the old one is written to a live
    // rlimit64.
    if unsafe { libc::prlimit64(pid, libc::RLIMIT_RTTIME, std::ptr::null(), &raw mut limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(limit.rlim_max)
}

/// Gives `thread` the round-robin real-time policy at `priority`, which
/// its children do not inherit (`SCHED_RESET_ON_FORK`, `sched(7)`): a
/// thread the raised one starts runs as any other, and the flag, once set,
/// cannot be taken off without `CAP_SYS_NICE`.
///
/// # Errors
/// When the kernel refuses: the broker's `RLIMIT_RTPRIO` is below
/// `priority` and it has no `CAP_SYS_NICE`.
pub(crate) fn round_robin(thread: u32, priority: i32) -> io::Result<()> {
    let tid = libc::pid_t::try_from(thread).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let parameter = libc::sched_param { sched_priority: priority };
    // SAFETY: the parameter is a live sched_param.
    if unsafe { libc::sched_setscheduler(tid, libc::SCHED_RR | libc::SCHED_RESET_ON_FORK, &raw const parameter) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Gives `thread` the nice value `nice` (`setpriority(2)` with
/// `PRIO_PROCESS` and a thread's number, which Linux applies to that
/// thread alone).
///
/// # Errors
/// When the kernel refuses: a nice value below the broker's own needs
/// `RLIMIT_NICE` or `CAP_SYS_NICE`.
pub(crate) fn renice(thread: u32, nice: i32) -> io::Result<()> {
    let who = libc::id_t::from(thread);
    // SAFETY: no pointer is passed.
    if unsafe { libc::setpriority(libc::PRIO_PROCESS, who, nice) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Makes `thread` ordinary again: the fair scheduler's policy and nice 0,
/// which a thread's owner may always set for it, as each lowers it.
///
/// # Errors
/// When the kernel refuses.
pub(crate) fn ordinary(thread: u32) -> io::Result<()> {
    let tid = libc::pid_t::try_from(thread).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let parameter = libc::sched_param { sched_priority: 0 };
    // SAFETY: the parameter is a live sched_param.
    if unsafe { libc::sched_setscheduler(tid, libc::SCHED_OTHER, &raw const parameter) } != 0 {
        return Err(io::Error::last_os_error());
    }
    renice(thread, 0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test")]
mod tests {
    use super::*;

    /// The calling thread's number.
    fn own_thread() -> u32 {
        // SAFETY: gettid takes nothing and cannot fail.
        u32::try_from(unsafe { libc::gettid() }).unwrap()
    }

    /// DEC-8106: a thread is found among its own process's threads, and a
    /// number that is a thread of another process is not, though that
    /// thread exists. Fails to compile on the code before it, which had
    /// no such check.
    #[test]
    fn a_thread_is_found_only_in_its_own_process() {
        let own = std::process::id();
        let (tell, told) = std::sync::mpsc::channel();
        let (end, ended) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            tell.send(own_thread()).unwrap();
            let _ = ended.recv();
        });
        let thread = told.recv().unwrap();
        assert_eq!(thread_of(own, thread).unwrap(), Some(thread), "a thread of this process, by its number");
        let mut other = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        assert_eq!(thread_of(own, other.id()).unwrap(), None, "another process's main thread is refused");
        assert_eq!(thread_of(other.id(), thread).unwrap(), None, "and this process's thread is no thread of that one");
        assert_eq!(thread_of(other.id(), other.id()).unwrap(), Some(other.id()), "a process's main thread is its own");
        other.kill().unwrap();
        other.wait().unwrap();
        end.send(()).unwrap();
        worker.join().unwrap();
    }

    /// A shell running `script`, once it says it started its children: a
    /// child is in its parent's list from the moment it is made, so after
    /// the line every child the script starts before it is listed.
    fn shell_once_started(script: &str) -> std::process::Child {
        use std::io::BufRead as _;
        let mut shell =
            std::process::Command::new("sh").args(["-c", &format!("{script} echo started; wait")]).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let mut line = String::new();
        io::BufReader::new(shell.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line, "started\n");
        shell
    }

    /// DEC-8106: the one child of a process is found, and a process with
    /// none or two is refused. Each shell is waited for until it says its
    /// children started. Before, the test looked again every 10
    /// milliseconds for a second, and stopped as soon as the second shell
    /// had any number of children but one: a shell slow to start its
    /// children, as on a loaded machine, was caught with one of its two
    /// ("two children" failed), or had none within the second. Measured on
    /// 16 December 2026 with each shell's start delayed 1.2 seconds: it
    /// failed so before, and passes now.
    #[test]
    fn only_a_single_child_is_taken() {
        let mut one = shell_once_started("sleep 30 &");
        let mut two = shell_once_started("sleep 30 & sleep 30 &");
        let mut none = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let child = only_child(one.id()).unwrap();
        assert_ne!(child, one.id());
        let twins = std::fs::read_to_string(format!("/proc/{0}/task/{0}/children", two.id())).unwrap();
        assert_eq!(twins.split_whitespace().count(), 2, "the second shell's children: {twins}");
        assert!(only_child(two.id()).is_err(), "two children");
        assert!(only_child(none.id()).is_err(), "none");
        let sleeps = format!("{twins} {child}");
        for process in [&mut one, &mut two, &mut none] {
            process.kill().unwrap();
            process.wait().unwrap();
        }
        for sleep in sleeps.split_whitespace() {
            let _ = std::process::Command::new("kill").arg(sleep).status();
        }
    }

    /// DEC-8106: a process's limits on precedence are lowered to the
    /// ceilings given and never raised, and a thread of it is then refused
    /// a real-time policy above them: on a child process, as a helper
    /// lowers its own (the test's own process keeps its limits).
    #[test]
    fn a_process_s_precedence_is_capped() {
        let mut other = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = libc::pid_t::try_from(other.id()).unwrap();
        cap_precedence(pid, 8, 30, 200_000).unwrap();
        for (resource, ceiling) in [(libc::RLIMIT_RTPRIO, 8), (libc::RLIMIT_NICE, 30), (libc::RLIMIT_RTTIME, 200_000)] {
            let mut read = libc::rlimit64 { rlim_cur: 0, rlim_max: 0 };
            // SAFETY: no new limit; the old one is written to a live
            // rlimit64.
            assert_eq!(unsafe { libc::prlimit64(pid, resource, std::ptr::null(), &raw mut read) }, 0);
            assert!(read.rlim_max <= ceiling && read.rlim_cur <= ceiling, "resource {resource}: {} / {}", read.rlim_cur, read.rlim_max);
        }
        cap_precedence(pid, 0, 0, 0).unwrap();
        assert!(cap_precedence(pid, 8, 30, 200_000).is_ok(), "a higher ceiling raises nothing");
        assert!(round_robin(other.id(), 1).is_err(), "no real-time policy at all with a limit of 0");
        other.kill().unwrap();
        other.wait().unwrap();
    }

    /// DEC-8106: the bound on a process's real-time running is set on
    /// another process of the user's, soft and hard, as the kernel
    /// reports it (`/proc/PID/limits`, "Max realtime timeout").
    ///
    /// The child starts with the bound this process has, which is not
    /// always none: a GNOME session's shell is given 200,000 microseconds
    /// by RealtimeKit, soft and hard, and every program started from the
    /// desktop inherits it. The bound set is below that, as lowering a
    /// hard limit needs no privilege.
    #[test]
    fn the_real_time_bound_is_set_on_another_process() {
        const BOUND_US: u64 = 100_000;
        let inherited = realtime_limit(std::process::id()).unwrap();
        assert!(BOUND_US < inherited, "the bound set must differ from the {inherited} inherited");
        let mut other = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        assert_eq!(realtime_limit(other.id()).unwrap(), inherited, "only what it inherited before");
        limit_realtime(other.id(), BOUND_US).unwrap();
        assert_eq!(realtime_limit(other.id()).unwrap(), BOUND_US);
        let limits = std::fs::read_to_string(format!("/proc/{}/limits", other.id())).unwrap();
        let line = limits.lines().find(|line| line.starts_with("Max realtime timeout")).unwrap();
        assert_eq!(line.split_whitespace().skip(3).take(2).collect::<Vec<_>>(), [BOUND_US.to_string(), BOUND_US.to_string()], "{line}");
        other.kill().unwrap();
        other.wait().unwrap();
    }

    /// DEC-6753: an unprivileged thread is given the short slice, and a
    /// thread it starts inherits it (the kernel's `se.slice`, in
    /// nanoseconds, in `/proc/thread-self/sched`).
    #[test]
    fn the_short_slice_is_given_and_inherited() {
        let slice = || {
            let sched = std::fs::read_to_string("/proc/thread-self/sched").unwrap();
            sched.lines().find(|line| line.starts_with("se.slice")).and_then(|line| line.split(':').nth(1)).unwrap().trim().parse::<u64>().unwrap()
        };
        std::thread::spawn(move || {
            ask_for_short_slices().unwrap();
            assert_eq!(slice(), SLICE_NANOSECONDS);
            assert_eq!(std::thread::spawn(slice).join().unwrap(), SLICE_NANOSECONDS, "inherited");
        })
        .join()
        .unwrap();
    }
}
