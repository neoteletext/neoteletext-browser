//! The processor time this process has used, from the kernel's own
//! account of it (`clock_gettime(2)`, `CLOCK_PROCESS_CPUTIME_ID`): every
//! thread's time on a processor, and none of the time it was ready to
//! run and had no processor. A script host counts its scripts' time
//! limits against it, so that a busy machine does not stop a script for
//! time it never had (DEC-7357 as revised, TODO-7409).

#![expect(unsafe_code, reason = "clock_gettime for the process's own processor time, which the standard library does not offer")]

use std::time::Duration;

/// The processor time this process has used since it started; none when
/// the kernel does not say.
pub(crate) fn processor_time() -> Option<Duration> {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `clock_gettime` writes the one `timespec` it is given, which
    // lives for the call.
    if unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &raw mut time) } != 0 {
        return None;
    }
    Some(Duration::new(u64::try_from(time.tv_sec).ok()?, u32::try_from(time.tv_nsec).ok()?))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test")]
mod tests {
    use super::*;

    /// What a copy of this test binary does when this names it: measures
    /// its own process's account over a sleep and over a spin, and prints
    /// both.
    const PROBE: &str = "NEOTELETEXT_CONFINE_OWN_TIME_PROBE";
    const SPUN: Duration = Duration::from_millis(60);
    const SLEPT: Duration = Duration::from_millis(200);

    /// The probe: run by `the_process_time_counts_work_and_not_sleep`, in a
    /// process of its own, never on its own.
    #[test]
    fn own_time_probe() {
        if std::env::var_os(PROBE).is_none() {
            return;
        }
        let before = processor_time().unwrap();
        std::thread::sleep(SLEPT);
        let asleep = processor_time().unwrap().saturating_sub(before);
        let began = std::time::Instant::now();
        let before = processor_time().unwrap();
        while processor_time().unwrap().saturating_sub(before) < SPUN {
            std::hint::spin_loop();
        }
        println!("OWN-TIME {} {}", asleep.as_micros(), began.elapsed().as_micros());
    }

    /// The account is of work done and not of time passed: it grows by
    /// about the time a thread spins, and by next to nothing while every
    /// thread sleeps. Measured in a process of its own, where nothing but
    /// the probe runs: in this one the suite's other tests work beside it,
    /// and the process's account rightly counts them, which made the test
    /// fail whenever the whole suite ran (it passed alone).
    #[test]
    fn the_process_time_counts_work_and_not_sleep() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "unix::own_time::tests::own_time_probe", "--nocapture", "--test-threads", "1"])
            .env(PROBE, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        // The harness writes the test's name on the same line first.
        let line = text.split("OWN-TIME ").nth(1).and_then(|rest| rest.lines().next()).unwrap_or_else(|| panic!("no measurement in {text}"));
        let [asleep, elapsed] = [0, 1].map(|index| Duration::from_micros(line.split(' ').nth(index).unwrap().parse().unwrap()));
        // The sleep itself did not count as work, and the work took at
        // least its time on the processor.
        assert!(asleep < SLEPT, "{asleep:?} counted over a sleep of {SLEPT:?}");
        assert!(elapsed >= SPUN, "{SPUN:?} of work in {elapsed:?}");
    }
}
