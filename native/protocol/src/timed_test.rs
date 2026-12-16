//! The timed test's own instruments and settings (neoteletext-common's
//! `docs/page-rules.md` RULE-66), compiled only into the build the test
//! makes (`scripts/timed-test.sh`, the feature `timed-test`): no shipped
//! build and no page can reach them.
//!
//! Each process of the browser marks the moments the test times on the
//! machine's monotonic clock, which is the clock the standard library's
//! `Instant` reads on Linux (`CLOCK_MONOTONIC`) and the one the test's own
//! script reads (Python's `time.monotonic`). The standard library gives no
//! number for an `Instant`; its debugging form, `Instant { tv_sec: S,
//! tv_nsec: N }` on Linux, carries the clock's reading, and the test reads
//! that rather than take a system call library for an instrument
//! (DEC-6659 item 12). A form it cannot read is said, not guessed.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: the timed test's reading of its scheduling in /proc (DEC-7471 item 1)")]

use std::time::Instant;

/// The environment variable holding the test's settings, a list of names
/// separated by commas.
pub const SETTINGS_VARIABLE: &str = "NEOTELETEXT_TIMED_TEST";
/// "Events held for the tick": the decoder's host gives each event to the
/// evaluator only after the next tick step, as before DEC-6580.
pub const EVENTS_AT_THE_TICK: &str = "events-at-the-tick";
/// "The device buffer left at 480 frames": the sound helper never asks
/// for the small buffer of RULE-97.
pub const USUAL_DEVICE_BUFFER: &str = "usual-device-buffer";
/// "The device slow to open again": the sound helper's opening of the
/// output device at another buffer for RULE-97 takes
/// [`SLOW_DEVICE_REOPEN_MS`] more, as a busy build host's took when a
/// page's first notes went unheard (TODO-8275).
pub const SLOW_DEVICE_REOPEN: &str = "slow-device-reopen";
/// How much longer "the device slow to open again" takes: from the local
/// sound's start to the device opened again at its small buffer in the
/// failing run of 15 December 2026 on foundintelquiet4060 (2.8 seconds,
/// TODO-8275).
pub const SLOW_DEVICE_REOPEN_MS: u64 = 2_800;
/// "The device slow to start": the sound helper's output stream fills its
/// first buffer after a start [`SLOW_DEVICE_START_MS`] late, as the sound
/// server made it wait on a quiet build host, the stream started at the
/// local sound's start playing nothing until then (TODO-8275).
pub const SLOW_DEVICE_START: &str = "slow-device-start";
/// How late "the device slow to start" plays: from the device started to
/// its first sample in the failing run of 17 December 2026 on
/// foundintelquiet4060 (3.53 seconds, browser 589dfd55).
pub const SLOW_DEVICE_START_MS: u64 = 3_530;
/// "The tick left unlocked, with paint points at the ticks" (RULE-98).
pub const UNLOCKED: &str = "unlocked";

/// "The paced display": the test's display draws a frame asked for at its
/// next composition, as Wayland's frame callback paces winit's redraws,
/// and the interface tells the phase its own redraws give (DEC-6659 item
/// 25), so that the phase error of the shipped interface's derivation is
/// measured against the display's true compositions.
pub const PACED_DISPLAY: &str = "paced-display";

/// Microseconds in a second, and nanoseconds in a microsecond.
const MICROSECONDS_PER_SECOND: u64 = 1_000_000;
const NANOSECONDS_PER_MICROSECOND: u64 = 1_000;

/// Whether the test's setting `name` is on.
#[must_use]
pub fn setting(name: &str) -> bool {
    std::env::var(SETTINGS_VARIABLE).is_ok_and(|settings| settings.split(',').any(|setting| setting == name))
}

/// The monotonic clock's reading at `at`, in microseconds, or `None` when
/// the standard library's form is not the one read here.
#[must_use]
pub fn monotonic_us(at: Instant) -> Option<u64> {
    let form = format!("{at:?}");
    let field = |name: &str| -> Option<u64> {
        let after = form.split_once(name)?.1;
        let digits: String = after.chars().skip_while(|character| !character.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    };
    let seconds = field("tv_sec")?;
    let nanoseconds = field("tv_nsec")?;
    seconds.checked_mul(MICROSECONDS_PER_SECOND)?.checked_add(nanoseconds.checked_div(NANOSECONDS_PER_MICROSECOND)?)
}

/// Writes one of the test's marks on standard error: the process, what
/// happened, the monotonic clock's reading at `at` in microseconds, and
/// what more the test matches it by.
pub fn mark(process: &str, what: &str, at: Instant, detail: core::fmt::Arguments<'_>) {
    use std::io::Write as _;
    let scheduled = scheduled();
    let line = match monotonic_us(at) {
        Some(us) => format!("neoteletext-timed {process} {what} {us} {detail} |{scheduled}\n"),
        None => format!("neoteletext-timed {process} {what} unreadable-clock {detail} |{scheduled}\n"),
    };
    // One write for the whole line: the processes share one log, and a
    // line written in pieces is interleaved with another's.
    let _ = std::io::stderr().lock().write_all(line.as_bytes());
}

/// What reads the marking thread's number, processor time in
/// microseconds and voluntary and involuntary context switches, given by
/// each process at its start ([`read_threads_with`]).
static THREAD_USAGE: std::sync::OnceLock<fn() -> Option<[u64; 4]>> = std::sync::OnceLock::new();

/// Gives the marks the process's reader of its threads' use
/// (`confine::scheduling::thread_usage`), which this crate cannot call.
pub fn read_threads_with(reader: fn() -> Option<[u64; 4]>) {
    let _ = THREAD_USAGE.set(reader);
}

/// The marking thread's scheduling so far, after a mark's `|`: its
/// number, the microseconds it has run, its voluntary and involuntary
/// context switches, and, where its confinement shows `/proc`, the
/// microseconds it has waited runnable for a processor (the second field
/// of Linux's `/proc/thread-self/schedstat`, in nanoseconds), so that a
/// hop's time can be told apart as work, a wait to be scheduled or a wait
/// for its input.
fn scheduled() -> String {
    let Some([thread, ran, voluntary, involuntary]) = THREAD_USAGE.get().and_then(|reader| reader()) else { return String::from("-") };
    let waited = std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()
        .and_then(|times| times.split_whitespace().nth(1).and_then(|field| field.parse::<u64>().ok()))
        .map_or_else(String::new, |ns| format!(" waited={}", ns / NANOSECONDS_PER_MICROSECOND));
    format!("tid={thread} ran={ran} vcs={voluntary} ics={involuntary}{waited}")
}

/// A message the test times was written and waits for its flush.
static FLUSH_OWED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Says a message the test times was written: the next [`flushed`] marks
/// when it left the process.
pub fn owe_flush() {
    FLUSH_OWED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Marks `process`'s flush, when a message the test times was written
/// since the last.
pub fn flushed(process: &str) {
    if FLUSH_OWED.swap(false, std::sync::atomic::Ordering::Relaxed) {
        mark(process, "flushed", Instant::now(), format_args!(""));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test")]
mod tests {
    use super::*;

    /// RULE-66: the clock's reading is read from the standard library's
    /// own form, and two readings a millisecond apart differ by about that.
    #[test]
    fn the_monotonic_clock_is_read() {
        let first = Instant::now();
        let second = first + std::time::Duration::from_millis(1);
        let (first_us, second_us) = (monotonic_us(first).unwrap(), monotonic_us(second).unwrap());
        assert_eq!(second_us - first_us, 1_000);
    }
}
