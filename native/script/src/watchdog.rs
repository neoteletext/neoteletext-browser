//! The watchdog (script-api.md section 3.2 rule 5(b); the security
//! review's findings S-04, TODO-7270, and S-18 item 1, TODO-7285;
//! DEC-7699 item 6): a thread told the deadline of every entry into the
//! module and told again when the entry returns. It holds no lock the
//! module's thread can hold: that thread takes the watchdog's one lock
//! only to write a deadline, before it enters the module and after it has
//! left, never while it is inside.
//!
//! It does two things, each once for an entry:
//! - **At the deadline** it advances the engine's epoch
//!   ([`neoteletext_script_code::advance_epoch`]). The compiled code checks
//!   the epoch at every loop head and function entry, so a script running
//!   in the module stops within an epoch check of the advance, as time.
//!   This is how every limit on a script's work is held.
//! - **[`WATCHDOG_GRACE`] after the deadline**, if the entry is still
//!   running, it acts: the entry is then in the host's own code, which no
//!   epoch reaches. What it does is the program's choice. The script-host
//!   program ends its process ([`Watchdog::ending_the_process`]); the
//!   library's tests count instead, and a container made without a
//!   watchdog has one of its own that does nothing here.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Instant;

use crate::limits::WATCHDOG_GRACE;

/// The exit status of a script-host process its watchdog ended.
pub const WATCHDOG_EXIT_STATUS: i32 = 70;

/// What the two threads share.
struct Watched {
    /// The deadline of the entry running now; none between entries.
    deadline: Option<Instant>,
    /// Counts entries, so that the watchdog acts once for each.
    entry: u64,
    /// The watchdog's owner is gone: the thread ends.
    closed: bool,
}

struct Shared {
    watched: Mutex<Watched>,
    changed: Condvar,
}

impl Shared {
    /// The lock, whatever became of a thread that held it: the state is
    /// three plain values, valid at every moment.
    fn lock(&self) -> MutexGuard<'_, Watched> {
        self.watched.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A handle to a watchdog thread. Dropping the last one ends the thread.
#[derive(Clone)]
pub struct Watchdog {
    shared: Arc<Shared>,
    _owner: Arc<Owner>,
}

/// Ends the thread when the last handle is dropped.
struct Owner(Arc<Shared>);

impl Drop for Owner {
    fn drop(&mut self) {
        self.0.lock().closed = true;
        self.0.changed.notify_all();
    }
}

impl Watchdog {
    /// Starts a watchdog thread that advances the engine's epoch at each
    /// entry's deadline, and calls `late` when an entry is still running
    /// [`WATCHDOG_GRACE`] after it, each once for that entry.
    ///
    /// # Errors
    /// When the thread cannot be started.
    pub fn start(late: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        let shared = Arc::new(Shared { watched: Mutex::new(Watched { deadline: None, entry: 0, closed: false }), changed: Condvar::new() });
        let watching = Arc::clone(&shared);
        thread::Builder::new().name("script-watchdog".into()).spawn(move || watch(&watching, &late))?;
        Ok(Self { _owner: Arc::new(Owner(Arc::clone(&shared))), shared })
    }

    /// A watchdog that ends the process with [`WATCHDOG_EXIT_STATUS`]: the
    /// script-host program's. Nothing is unwound and nothing flushed: the
    /// scripts' thread is stuck where no epoch reaches it, and the
    /// process's state is not trusted.
    ///
    /// # Errors
    /// When the thread cannot be started.
    pub fn ending_the_process() -> std::io::Result<Self> {
        Self::start(|| std::process::exit(WATCHDOG_EXIT_STATUS))
    }

    /// An entry begins: it must have returned by `deadline`, an instant
    /// of the scripts' clock ([`crate::clock`]).
    pub fn arm(&self, deadline: Instant) {
        let mut watched = self.shared.lock();
        watched.deadline = Some(deadline);
        watched.entry = watched.entry.wrapping_add(1);
        drop(watched);
        self.shared.changed.notify_all();
    }

    /// The entry returned.
    pub fn disarm(&self) {
        self.shared.lock().deadline = None;
        self.shared.changed.notify_all();
    }
}

/// The watchdog thread: waits on the deadline, never polls.
fn watch(shared: &Shared, late: &dyn Fn()) {
    // The last entry the epoch was advanced for, and the last acted on.
    let mut advanced_for = 0_u64;
    let mut acted_for = 0_u64;
    let mut watched = shared.lock();
    loop {
        if watched.closed {
            return;
        }
        let Some(deadline) = watched.deadline else {
            watched = shared.changed.wait(watched).unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        let entry = watched.entry;
        let (next, then_late) = if advanced_for == entry {
            match deadline.checked_add(WATCHDOG_GRACE) {
                Some(limit) if acted_for != entry => (limit, true),
                // Acted on already, or a deadline past the clock's range:
                // nothing more is due for this entry.
                _ => {
                    watched = shared.changed.wait(watched).unwrap_or_else(PoisonError::into_inner);
                    continue;
                }
            }
        } else {
            (deadline, false)
        };
        // On the scripts' clock (`crate::clock`): where that counts the
        // process's work, an entry that was merely given no processor is
        // not late, and the wait below, which is of the wall clock, ends
        // no later than the clock can reach the instant and is then made
        // again for what is left.
        let now = crate::clock::now();
        if now < next {
            watched = shared.changed.wait_timeout(watched, next.saturating_duration_since(now)).unwrap_or_else(PoisonError::into_inner).0;
            continue;
        }
        if then_late {
            acted_for = entry;
            drop(watched);
            late();
        } else {
            advanced_for = entry;
            drop(watched);
            neoteletext_script_code::advance_epoch();
        }
        watched = shared.lock();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    use super::*;

    /// Section 3.2 rule 5(b): an entry still running past its deadline and
    /// the grace is acted on, once; one that returns in time is not.
    #[test]
    fn it_acts_once_on_a_late_entry_and_not_on_a_timely_one() {
        let late = Arc::new(AtomicU32::new(0));
        let counted = Arc::clone(&late);
        let watchdog = Watchdog::start(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        // In time: armed for 50 ms ahead and disarmed at once.
        watchdog.arm(Instant::now() + Duration::from_millis(50));
        watchdog.disarm();
        thread::sleep(Duration::from_millis(50) + WATCHDOG_GRACE * 3);
        assert_eq!(late.load(Ordering::SeqCst), 0);
        // Late: armed for 5 ms ahead and left running.
        let began = Instant::now();
        watchdog.arm(began + Duration::from_millis(5));
        while late.load(Ordering::SeqCst) == 0 && began.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(1));
        }
        let waited = began.elapsed();
        assert_eq!(late.load(Ordering::SeqCst), 1);
        assert!(waited >= Duration::from_millis(5) + WATCHDOG_GRACE, "acted after {waited:?}, before the grace had passed");
        // Once only, however long the entry stays.
        thread::sleep(WATCHDOG_GRACE * 3);
        assert_eq!(late.load(Ordering::SeqCst), 1);
        watchdog.disarm();
    }
}
