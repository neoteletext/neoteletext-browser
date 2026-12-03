//! The rates the web client holds requests to, each a token bucket: a
//! tab's request starts, and a whole partition's request starts, new
//! connections, event streams and WebSocket connections opened, and bytes sent, every
//! tab of its channel together (DEC-7282 item 8, "budgets across tabs";
//! TODO-7273, finding P02-3 of the security review of 3 December 2026).
//! What is taken is counted when a request starts and never given back
//! when it is aborted (DEC-7369 item 8).
//!
//! The browser-wide rates are held as shares: each web client holds its
//! partition's, and the trusted core runs at most
//! `protocol::web::MAX_WEB_CLIENTS` web clients at once, so all of them
//! together never pass `protocol::web::MAX_BROWSER_REQUESTS_PER_SECOND`.

use std::cell::Cell;
use std::time::{Duration, Instant};

use protocol::web::{MAX_PARTITION_BYTES_SENT_PER_SECOND, MAX_PARTITION_REQUESTS_PER_SECOND, MAX_PARTITION_STREAM_OPENS_PER_MINUTE};

/// The parts of one that a bucket keeps what it holds in, so that a refill
/// too small for a whole start is kept, not lost to rounding.
const PARTS: u64 = 1000;
/// The period of a rate a second.
pub(crate) const SECOND: Duration = Duration::from_secs(1);
/// The period of a rate a minute.
pub(crate) const MINUTE: Duration = Duration::from_secs(60);
/// The shortest wait for a bucket to refill: a wait never spins.
const SHORTEST_WAIT: Duration = Duration::from_millis(1);

/// A token bucket: at most `most` saved up, and `per_period` added each
/// `period`, in [`PARTS`].
pub(crate) struct Bucket {
    /// What may still be taken, in parts.
    held: Cell<u64>,
    /// When the last part was added.
    refilled: Cell<Instant>,
    /// The most it holds, in parts.
    most: u64,
    /// What a period adds, in parts.
    per_period: u64,
    /// The period.
    period: Duration,
}

impl Bucket {
    /// A full bucket of `burst` saved up and `per_period` added each
    /// `period`, as of `now`.
    pub(crate) fn new(burst: u64, per_period: u64, period: Duration, now: Instant) -> Self {
        let most = burst.saturating_mul(PARTS);
        Self { held: Cell::new(most), refilled: Cell::new(now), most, per_period: per_period.saturating_mul(PARTS), period }
    }

    /// A full bucket of a period's worth of `per_period`, added each
    /// `period`, as of `now`.
    pub(crate) fn rate(per_period: u64, period: Duration, now: Instant) -> Self {
        Self::new(per_period, per_period, period, now)
    }

    /// What it holds at `now`, in parts, refilled for the time since the
    /// last part was added. No time is lost to rounding: the clock is
    /// moved on by the time the parts added stand for, and the rest of the
    /// time waits for the next part; only a full bucket starts its clock
    /// again at `now`, since it saves up no more.
    fn refill(&self, now: Instant) -> u64 {
        let since = now.saturating_duration_since(self.refilled.get()).as_nanos();
        let added = since.saturating_mul(u128::from(self.per_period)).checked_div(self.period.as_nanos()).unwrap_or(u128::MAX);
        let added = u64::try_from(added).unwrap_or(u64::MAX);
        if added > 0 {
            let held = self.held.get().saturating_add(added);
            let used = u128::from(added).saturating_mul(self.period.as_nanos()).checked_div(u128::from(self.per_period)).unwrap_or(u128::MAX);
            let used = Duration::from_nanos(u64::try_from(used).unwrap_or(u64::MAX));
            let moved = if held >= self.most { now } else { self.refilled.get().checked_add(used).map_or(now, |moved| moved.min(now)) };
            self.refilled.set(moved);
            self.held.set(held.min(self.most));
        }
        self.held.get()
    }

    /// Takes `amount` at `now` if the bucket holds that much, and says
    /// whether it did; nothing is taken when it does not.
    pub(crate) fn try_take(&self, amount: u64, now: Instant) -> bool {
        let wanted = amount.saturating_mul(PARTS);
        match self.refill(now).checked_sub(wanted) {
            Some(left) => {
                self.held.set(left);
                true
            }
            None => false,
        }
    }

    /// Takes `amount`, waiting until the bucket holds that much. More than
    /// it can ever hold is taken as all it can hold, so the wait ends.
    pub(crate) async fn take(&self, amount: u64) {
        let wanted = amount.min(self.most.checked_div(PARTS).unwrap_or(0));
        loop {
            let now = Instant::now();
            if self.try_take(wanted, now) {
                return;
            }
            let missing = wanted.saturating_mul(PARTS).saturating_sub(self.held.get());
            let nanos = u128::from(missing).saturating_mul(self.period.as_nanos()).checked_div(u128::from(self.per_period)).unwrap_or(u128::MAX);
            let wait = Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX)).max(SHORTEST_WAIT);
            tokio::time::sleep(wait).await;
        }
    }
}

/// A partition's rates, all its tabs' together (the protocol crate's
/// `MAX_PARTITION_*` constants, where each is derived). New connections
/// are counted by the pool, which opens them.
pub(crate) struct PartitionRates {
    /// The requests started: fetches, event streams and WebSocket connections.
    pub(crate) starts: Bucket,
    /// The event streams and WebSocket connections opened.
    pub(crate) stream_opens: Bucket,
    /// The bytes of request bodies and WebSocket messages sent.
    pub(crate) bytes_sent: Bucket,
}

impl PartitionRates {
    /// Each rate full, as of `now`.
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            starts: Bucket::rate(u64::from(MAX_PARTITION_REQUESTS_PER_SECOND), SECOND, now),
            stream_opens: Bucket::rate(u64::from(MAX_PARTITION_STREAM_OPENS_PER_MINUTE), MINUTE, now),
            bytes_sent: Bucket::rate(u64::try_from(MAX_PARTITION_BYTES_SENT_PER_SECOND).unwrap_or(u64::MAX), SECOND, now),
        }
    }
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, reason = "a test, adding to times and counts it chose, where an overflow would fail it too")]
mod tests {
    use super::*;

    /// A bucket gives its burst at once, then its rate, keeps no more than
    /// its burst however long it waits, and loses no refill to calls made
    /// faster than a part comes: before TODO-7273 a tab's count moved its
    /// clock on at every call, whole milliseconds or not, so starts asked
    /// for every half millisecond were never refilled.
    #[test]
    fn a_bucket_gives_its_burst_then_its_rate() {
        let now = Instant::now();
        let bucket = Bucket::new(4, 2, SECOND, now);
        assert_eq!((0..8).filter(|_| bucket.try_take(1, now)).count(), 4, "the burst");
        assert_eq!((0..8).filter(|_| bucket.try_take(1, now + SECOND)).count(), 2, "a second's rate");
        assert_eq!((0..8).filter(|_| bucket.try_take(1, now + Duration::from_secs(3600))).count(), 4, "never more than the burst");
        let slow = Bucket::rate(64, MINUTE, now);
        assert!((0..64).all(|_| slow.try_take(1, now)));
        // Asked every half millisecond for a little over a start's time.
        let mut taken = 0;
        for step in 1..=2000_u64 {
            taken += u64::from(slow.try_take(1, now + Duration::from_micros(step * 500)));
        }
        assert_eq!(taken, 1, "one start comes each 0.9375 seconds, however often it is asked for");
        assert!(!slow.try_take(2, now + Duration::from_secs(1)), "nothing is taken when not all of it is held");
    }
}
