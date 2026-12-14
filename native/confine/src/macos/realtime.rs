//! The instrument process's render thread on macOS (DEC-8106): a
//! time-constraint thread, as `sandboxing.md` section 18's model makes
//! its real-time audio threads and as Core Audio makes its
//! own input and output thread, so the scheduler runs it within each
//! period ahead of ordinary threads. Apple's "Mach Scheduling and Thread
//! Interfaces" (Kernel Programming Guide) gives the policy's four values.
//! No privilege is needed, and the sandbox allows a process to set its own
//! thread's policy.
#![expect(unsafe_code, reason = "thread_policy_set and thread_policy_get, Mach calls the standard library does not offer")]

use std::time::Duration;

use crate::unix::usage::time_base;

/// The share of each period the thread is said to compute for: half, the
/// model's default, with the constraint the whole period and the thread
/// preemptible (`sandboxing.md` section 18).
const COMPUTATION_PER_PERIOD: (u128, u128) = (1, 2);

/// Nanoseconds to Mach's absolute time units, by the machine's time base
/// (`numer / denom` nanoseconds a unit).
fn to_units(nanoseconds: u128, (numer, denom): (u32, u32)) -> Result<u32, String> {
    nanoseconds
        .checked_mul(u128::from(denom))
        .and_then(|scaled| scaled.checked_div(u128::from(numer)))
        .and_then(|units| u32::try_from(units).ok())
        .ok_or_else(|| format!("{nanoseconds} ns does not fit Mach's 32-bit time"))
}

/// Mach's absolute time units to nanoseconds.
fn to_nanoseconds(units: u32, (numer, denom): (u32, u32)) -> u128 {
    u128::from(units).saturating_mul(u128::from(numer)).checked_div(u128::from(denom)).unwrap_or(0)
}

/// Gives the calling thread the time-constraint policy for a wake every
/// `period`: computation half of it, a constraint of the whole period, and
/// preemptible. What the kernel then holds is read back and described.
///
/// # Errors
/// When the period does not fit Mach's 32-bit absolute time, or the
/// kernel refuses.
pub fn time_constraint(period: Duration) -> Result<String, String> {
    let base = time_base().map_err(|error| error.to_string())?;
    if base.0 == 0 {
        return Err(String::from("a time base of no nanoseconds"));
    }
    let period_ns = period.as_nanos();
    let computation_ns = period_ns.saturating_mul(COMPUTATION_PER_PERIOD.0).checked_div(COMPUTATION_PER_PERIOD.1).unwrap_or(0);
    let mut policy = libc::thread_time_constraint_policy {
        period: to_units(period_ns, base)?,
        computation: to_units(computation_ns, base)?,
        constraint: to_units(period_ns, base)?,
        preemptible: 1,
    };
    let thread = own_thread();
    // SAFETY: the policy is a live thread_time_constraint_policy of the
    // count given, which the call reads.
    let set = unsafe {
        libc::thread_policy_set(
            thread,
            libc::THREAD_TIME_CONSTRAINT_POLICY as libc::thread_policy_flavor_t,
            (&raw mut policy).cast(),
            libc::THREAD_TIME_CONSTRAINT_POLICY_COUNT,
        )
    };
    if set != libc::KERN_SUCCESS {
        return Err(format!("thread_policy_set refused it ({set})"));
    }
    let held = held_policy(thread)?;
    Ok(format!(
        "a time-constraint thread: period {} ns, computation {} ns, constraint {} ns{}",
        to_nanoseconds(held.period, base),
        to_nanoseconds(held.computation, base),
        to_nanoseconds(held.constraint, base),
        if held.preemptible == 0 { "" } else { ", preemptible" }
    ))
}

/// The calling thread's Mach port.
fn own_thread() -> libc::thread_t {
    // SAFETY: pthread_self is the calling thread, whose Mach port lives as
    // long as it does, and pthread_mach_thread_np takes no reference.
    unsafe { libc::pthread_mach_thread_np(libc::pthread_self()) }
}

/// The time-constraint policy `thread` holds, as the kernel says.
fn held_policy(thread: libc::thread_t) -> Result<libc::thread_time_constraint_policy, String> {
    let mut policy = libc::thread_time_constraint_policy { period: 0, computation: 0, constraint: 0, preemptible: 0 };
    let mut count = libc::THREAD_TIME_CONSTRAINT_POLICY_COUNT;
    let mut default: libc::boolean_t = 0;
    // SAFETY: the policy is a live thread_time_constraint_policy of the
    // count given, which the call writes, and the count and the default
    // flag are live.
    let got = unsafe {
        libc::thread_policy_get(
            thread,
            libc::THREAD_TIME_CONSTRAINT_POLICY as libc::thread_policy_flavor_t,
            (&raw mut policy).cast(),
            &raw mut count,
            &raw mut default,
        )
    };
    if got != libc::KERN_SUCCESS {
        return Err(format!("thread_policy_get refused ({got})"));
    }
    if default != 0 {
        return Err(String::from("the thread holds the default policy, not a time constraint"));
    }
    Ok(policy)
}

/// The period, in nanoseconds, of the calling thread's own time-constraint
/// policy; none for a thread that holds the default: for a test of Core
/// Audio's thread and of [`time_constraint`].
#[must_use]
pub fn own_time_constraint() -> Option<u128> {
    let base = time_base().ok()?;
    let held = held_policy(own_thread()).ok()?;
    Some(to_nanoseconds(held.period, base))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test")]
mod tests {
    use super::*;

    /// DEC-8106: a thread is given the time-constraint policy with the
    /// period asked, and an ordinary thread holds none. Fails to compile
    /// on the code before it, which set no policy.
    #[test]
    fn a_thread_is_given_its_time_constraint() {
        std::thread::spawn(|| {
            assert_eq!(own_time_constraint(), None, "an ordinary thread");
            let period = Duration::from_nanos(5_333_333);
            let said = time_constraint(period).unwrap();
            let held = own_time_constraint().unwrap();
            assert!(held.abs_diff(period.as_nanos()) < 1_000, "period {held} ns: {said}");
            assert!(said.contains("preemptible"), "{said}");
        })
        .join()
        .unwrap();
    }
}
