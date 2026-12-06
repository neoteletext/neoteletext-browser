//! A helper's memory bound on macOS, held from outside by the process
//! that started it (DEC-7828, TODO-7827): the broker, unconfined and the
//! parent of every helper, reads each bounded helper's physical footprint
//! (`proc_pid_rusage(3)`, `ri_phys_footprint`, the figure Activity Monitor
//! shows as Memory) every [`POLL`] and ends the helper with `SIGKILL` once
//! it holds more than its role's bound (`Role::memory_limit`).
//!
//! A limit the helper sets on itself cannot do it. macOS 15.6 refuses
//! `setrlimit` of `RLIMIT_DATA` or `RLIMIT_AS` with `EINVAL` for any figure
//! below the process's virtual size, about 392 GiB for a small program on
//! Apple silicon, so a helper with a limit of 128 MiB or 512 MiB did not
//! start at all; and a limit of the virtual size and the bound, which is
//! accepted, counts address space merely reserved, so it refuses
//! wasmtime's guard pages, 4 GiB and 32 MiB with no access, outright
//! (measured on the Mac, macOS 15.6, Apple M1, 6 December 2026;
//! `docs/sandboxing.md` section 17.3). The footprint counts what the
//! process has written and holds (its dirty and compressed pages), not
//! what it reserved, which is the bound wanted.
//!
//! The trusted core cannot hold it: its profile refuses `process-info*`
//! for any process but itself (DEC-7471 item 6).
//!
//! A process is never signalled after it was reaped, so a number the
//! system gave a new process is never the one ended: its entry is taken
//! out only once it has ended and before it is reaped
//! ([`Bounded::wait_until_ended`], `waitid` with `WNOWAIT`), and an entry
//! is read and acted on only under the lock that taking it out holds.

#![expect(unsafe_code, reason = "proc_pid_rusage, kill and waitid, which the standard library does not offer (requirement 10.12)")]

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

/// How often each bounded helper's footprint is read. Measured on the Mac
/// (macOS 15.6, Apple M1, 6 December 2026): a sandboxed child writing
/// fresh memory as fast as it could, about 128 MiB in 20 ms, was ended by
/// a parent reading every millisecond at 128 to 136 MiB against a bound
/// of 128 MiB; every 5 ms at 133 to 179 MiB; every 20 ms at 144 to
/// 214 MiB (`docs/sandboxing.md` section 17.3).
pub(crate) const POLL: Duration = Duration::from_millis(1);

/// Bytes in a mebibyte, for what is reported.
const MEBIBYTE: u64 = 1024 * 1024;

/// One bounded helper.
struct Entry {
    pid: libc::pid_t,
    bound: u64,
    /// The helper's name, for the broker's log.
    name: &'static str,
    /// The footprint it was ended at; 0 while it has not been.
    stopped_at: Arc<AtomicU64>,
}

impl Entry {
    /// Reads the helper's footprint and ends it if it holds more than
    /// its bound. Called with the entries' lock held, so the helper has
    /// not been reaped.
    fn hold(&self) {
        if self.stopped_at.load(Ordering::Relaxed) != 0 {
            return;
        }
        // A helper that has ended, waiting to be reaped, has no footprint
        // to read, and nothing to bound.
        let Ok(held) = footprint(self.pid) else { return };
        if held <= self.bound {
            return;
        }
        self.stopped_at.store(held, Ordering::Relaxed);
        // SAFETY: `kill` sends a signal and touches no memory. The process
        // is this one's child, and not yet reaped: its entry is taken out
        // before it is (module documentation).
        unsafe { libc::kill(self.pid, libc::SIGKILL) };
        eprintln!("neoteletext: the {} held {} MiB, past its memory bound of {} MiB, and was ended", self.name, held.div_ceil(MEBIBYTE), self.bound / MEBIBYTE);
    }
}

/// The bounded helpers, by a number of the watch's own, and what wakes
/// the watch when there were none.
struct Watch {
    entries: Mutex<BTreeMap<u64, Entry>>,
    added: Condvar,
}

static WATCH: Watch = Watch { entries: Mutex::new(BTreeMap::new()), added: Condvar::new() };

/// The watch's thread, started once, with the first bounded helper; or
/// why it could not be.
static THREAD: OnceLock<Result<(), String>> = OnceLock::new();

/// The next entry's number.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// The entries, locked. A panic while they were held leaves them whole:
/// each change is one insertion or removal.
fn entries() -> MutexGuard<'static, BTreeMap<u64, Entry>> {
    WATCH.entries.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The watch: every [`POLL`], each bounded helper's footprint, and
/// nothing while there is none.
fn watch() {
    let mut entries = entries();
    loop {
        while entries.is_empty() {
            entries = WATCH.added.wait(entries).unwrap_or_else(PoisonError::into_inner);
        }
        for entry in entries.values() {
            entry.hold();
        }
        drop(entries);
        std::thread::sleep(POLL);
        entries = self::entries();
    }
}

/// The physical footprint of the process `pid`, in bytes.
///
/// # Errors
/// When the kernel refuses: the process has ended, or is not this user's.
pub(crate) fn footprint(pid: libc::pid_t) -> io::Result<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    // SAFETY: the buffer is a live rusage_info_v2, the structure the
    // flavour RUSAGE_INFO_V2 asks the kernel to write.
    let result = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, usage.as_mut_ptr().cast()) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the kernel wrote the whole structure, and it was zeroed before.
    Ok(unsafe { usage.assume_init() }.ri_phys_footprint)
}

/// A helper held to its bound from now until it has ended.
#[derive(Debug)]
pub(crate) struct Bounded {
    number: u64,
    pid: libc::pid_t,
    bound: u64,
    stopped_at: Arc<AtomicU64>,
}

impl Bounded {
    /// Holds the child `pid`, the helper `name`, to `bound` bytes.
    ///
    /// # Errors
    /// When the watch cannot be started or the child's footprint cannot
    /// be read: it is then not held, and must be ended (decision 58).
    pub(crate) fn start(pid: u32, bound: usize, name: &'static str) -> io::Result<Self> {
        let pid = libc::pid_t::try_from(pid).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let bound = u64::try_from(bound).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        THREAD
            .get_or_init(|| std::thread::Builder::new().name(String::from("memory bound")).spawn(watch).map(drop).map_err(|error| error.to_string()))
            .clone()
            .map_err(|error| io::Error::other(format!("cannot start the memory bound's watch: {error}")))?;
        // The bound is read as the watch reads it, once, before it is
        // relied on.
        footprint(pid).map_err(|error| io::Error::other(format!("cannot read its memory footprint: {error}")))?;
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let stopped_at = Arc::new(AtomicU64::new(0));
        let entry = Entry { pid, bound, name, stopped_at: Arc::clone(&stopped_at) };
        entries().insert(number, entry);
        WATCH.added.notify_one();
        Ok(Self { number, pid, bound, stopped_at })
    }

    /// The bound, in bytes.
    pub(crate) fn bound(&self) -> u64 {
        self.bound
    }

    /// The footprint the helper was ended at for passing its bound, if it
    /// was.
    pub(crate) fn stopped_at(&self) -> Option<u64> {
        Some(self.stopped_at.load(Ordering::Relaxed)).filter(|&held| held != 0)
    }

    /// Waits until the helper has ended, without reaping it, so that its
    /// number is still its own when its entry is taken out.
    pub(crate) fn wait_until_ended(&self) {
        loop {
            let mut information = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
            let id = libc::id_t::try_from(self.pid).unwrap_or_default();
            // SAFETY: `waitid` writes one siginfo_t into the live buffer;
            // `WNOWAIT` leaves the child to be reaped by `Child::wait`.
            let result = unsafe { libc::waitid(libc::P_PID, id, information.as_mut_ptr(), libc::WEXITED | libc::WNOWAIT) };
            if result == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return;
            }
        }
    }
}

impl Drop for Bounded {
    fn drop(&mut self) {
        entries().remove(&self.number);
    }
}
