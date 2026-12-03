//! A meter of work that the decoder holds a channel's pictures to, over
//! time (security review of 3 December 2026, findings P11-1, P11-2 and
//! P11-3; TODO-7599): units in hand, earned back as time passes and, for
//! a stream, as its bytes arrive, and spent by drawing.
//!
//! The renderers bound what one terminal may cost: its stream's drawing
//! to `WORK_CAP` and `WORK_PER_BYTE` a byte, one composing to its bound.
//! What the decoder does with terminals is its own to bound: how often it
//! begins one afresh (a stream sent again from its first byte, a new
//! generation, a sub-page drawn again from its kept source), which buys a
//! whole new `WORK_CAP` each time, and how often it composes a NAPLPS
//! picture. A meter is the receiver's side of the ReGIS renderer's
//! `RepaintBudget` (its REQ-6368), written here for any units, so that
//! one shape serves the NAPLPS renderer's units as well (the decision of
//! TODO-7599 section 5 step 1: the meter is the decoder's, and the
//! renderers do not change).
//!
//! A spend that may start is paid in full, so the units in hand go below
//! zero and are earned back; nothing more may start until they are above
//! zero again. Over any `t` seconds a meter's spending is then at most
//! its held units, `t` times its rate, what was earned otherwise, and the
//! one spend that started last.

/// Microseconds in a millisecond: the decoder's clock counts the first,
/// a meter's rate the second's thousandths.
const MICROSECONDS_PER_MILLISECOND: u64 = 1000;
/// Milliseconds in a second: a meter's rate is units a second.
const MILLISECONDS_PER_SECOND: u64 = 1000;

/// Units of work in hand, earned back over time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Meter {
    /// The most units it holds.
    held: i64,
    /// The units it earns a second.
    per_second: u64,
    /// Units in hand: below zero after a spend that cost more than there was.
    allowance: i64,
    /// Thousandths of a unit earned and not yet counted, so that time
    /// given in small pieces earns what it would in one.
    thousandths: u64,
    /// The decoder's clock, in milliseconds, when time was last earned;
    /// `None` before the first, when the meter is full.
    earned_ms: Option<u64>,
}

impl Meter {
    /// A full meter of `held` units, earning `per_second` a second.
    pub(crate) fn new(held: u64, per_second: u64) -> Self {
        let held = i64::try_from(held).unwrap_or(i64::MAX);
        Self { held, per_second, allowance: held, thousandths: 0, earned_ms: None }
    }

    /// Earns what the time from the last call to `now_us`, on the
    /// decoder's monotonic clock, is worth. A clock that went back earns
    /// nothing.
    pub(crate) fn earn_time(&mut self, now_us: u64) {
        let milliseconds = now_us.checked_div(MICROSECONDS_PER_MILLISECOND).unwrap_or(0);
        let passed = self.earned_ms.map_or(0, |earned| milliseconds.saturating_sub(earned));
        if self.earned_ms.is_none_or(|earned| milliseconds > earned) {
            self.earned_ms = Some(milliseconds);
        }
        let thousandths = passed.saturating_mul(self.per_second).saturating_add(self.thousandths);
        self.thousandths = thousandths.checked_rem(MILLISECONDS_PER_SECOND).unwrap_or(0);
        self.earn(thousandths.checked_div(MILLISECONDS_PER_SECOND).unwrap_or(0));
    }

    /// Earns `units`, up to the units it holds at most.
    pub(crate) fn earn(&mut self, units: u64) {
        self.allowance = self.allowance.saturating_add(i64::try_from(units).unwrap_or(i64::MAX));
        if self.allowance >= self.held {
            self.allowance = self.held;
            self.thousandths = 0;
        }
    }

    /// Whether something may start now: it has units in hand.
    pub(crate) const fn may_spend(&self) -> bool {
        self.allowance > 0
    }

    /// Pays for `units` of work done, in full.
    pub(crate) fn spend(&mut self, units: u64) {
        self.allowance = self.allowance.saturating_sub(i64::try_from(units).unwrap_or(i64::MAX));
    }

    /// The least time, in microseconds, after which [`Self::may_spend`]
    /// is true: 0 when it is now; `u64::MAX` for a meter that earns
    /// nothing by time.
    pub(crate) fn microseconds_until_ready(&self) -> u64 {
        if self.may_spend() {
            return 0;
        }
        if self.per_second == 0 {
            return u64::MAX;
        }
        // One unit above zero, less what is already part-earned.
        let units = self.allowance.unsigned_abs().saturating_add(1);
        let thousandths = units.saturating_mul(MILLISECONDS_PER_SECOND).saturating_sub(self.thousandths);
        thousandths.div_ceil(self.per_second).saturating_mul(MICROSECONDS_PER_MILLISECOND)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::arithmetic_side_effects, reason = "a test counts what it made")]

    use super::*;

    /// A meter is full at first, a spend past it is paid in full, and it
    /// is ready again exactly when time has earned one unit above zero.
    #[test]
    fn a_meter_is_spent_in_full_and_earned_back_by_time() {
        let mut meter = Meter::new(1000, 1000);
        meter.earn_time(0);
        assert!(meter.may_spend());
        meter.spend(1500);
        assert!(!meter.may_spend(), "500 below zero");
        let wait = meter.microseconds_until_ready();
        assert_eq!(wait, 501 * MICROSECONDS_PER_MILLISECOND, "a unit a millisecond: 501 to be above zero");
        meter.earn_time(wait.saturating_sub(MICROSECONDS_PER_MILLISECOND));
        assert!(!meter.may_spend(), "not a millisecond sooner");
        meter.earn_time(wait);
        assert!(meter.may_spend());
        meter.earn_time(1_000_000_000);
        meter.spend(1000);
        assert!(!meter.may_spend(), "never more than it holds is saved up");
    }

    /// Bytes earn as time does, up to what it holds.
    #[test]
    fn units_earned_are_held_to_its_bound() {
        let mut meter = Meter::new(100, 0);
        meter.spend(150);
        meter.earn(40);
        assert!(!meter.may_spend());
        meter.earn(11);
        assert!(meter.may_spend());
        assert_eq!(meter.microseconds_until_ready(), 0);
        meter.earn(u64::MAX);
        meter.spend(100);
        assert!(!meter.may_spend(), "held to 100");
        assert_eq!(meter.microseconds_until_ready(), u64::MAX, "it earns nothing by time");
    }
}
