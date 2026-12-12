//! What every graphics function of API version 3 shares (REQ-7695's
//! conditions; DEC-7699 item 10; script-api.md section 3.10's list and
//! section 3.2 rule 6): the clock read inside long loops, so that the
//! host's own time in a cell program, a surface's drawing, its present or
//! a text tool is the script's time and is stopped at the entry's deadline
//! as the compiled code is.
//!
//! The host call reads the clock before and after every call and for every
//! [`HOST_COPY_CHECK_BYTES`] of payload ([`crate::machine`]). A graphics
//! function's work is linear in its input but may touch more cells or
//! pixels than it was given bytes (a FILL of 920 cells is five words), so
//! it also reads the clock every [`GRAPHICS_CHECK_UNITS`] cells, pixels or
//! characters of work. Past the deadline the function stops at once and
//! the call ends as time: the machine traps the entry with the same stop
//! as an epoch interruption ([`crate::machine`]'s `TimeUp`), and the
//! container is not entered again, so a half-applied change is never seen.
//!
//! [`HOST_COPY_CHECK_BYTES`]: crate::limits::HOST_COPY_CHECK_BYTES

use std::time::Instant;

use crate::host::Reply;

/// `GRAPHICS_CHECK_UNITS`: the cells, pixels or characters of work between
/// two reads of the clock inside one graphics call, a starting value
/// (DEC-7699 item 10; script-api.md sections 3.2 and 10.6). 4,096 cells is
/// four and a half whole planes of 920; at the measured tens of
/// nanoseconds a cell it is far below [`crate::limits::TIME_CHECK_MARGIN`].
pub const GRAPHICS_CHECK_UNITS: usize = 4096;

/// The error text of a call stopped by its deadline; the script never sees
/// it, since the machine stops the entry.
const TIME_UP: &str = "the entry's time limit passed inside a graphics call";

/// The clock of one graphics call: the entry's deadline, and the work done
/// since the clock was last read.
#[derive(Debug)]
pub struct Clock {
    deadline: Option<Instant>,
    /// Units of work since the last read.
    units: usize,
    /// Whether a read found the deadline passed.
    expired: bool,
}

impl Clock {
    /// The clock of a call whose entry must end by `deadline`; none for a
    /// call made outside an entry (the host's own tests).
    #[must_use]
    pub const fn new(deadline: Option<Instant>) -> Self {
        Self { deadline, units: 0, expired: false }
    }

    /// Counts `units` of work about to be done, reading the clock when
    /// [`GRAPHICS_CHECK_UNITS`] or more have been done since the last read.
    ///
    /// # Errors
    /// An error the machine turns into a stop for time when the deadline
    /// has passed; the caller stops its work and returns it.
    pub fn spend(&mut self, units: usize) -> Result<(), Reply> {
        if self.expired {
            return Err(Reply::Error(TIME_UP.to_owned()));
        }
        self.units = self.units.saturating_add(units);
        if self.units >= GRAPHICS_CHECK_UNITS {
            self.units = 0;
            if self.deadline.is_some_and(crate::clock::passed) {
                self.expired = true;
                return Err(Reply::Error(TIME_UP.to_owned()));
            }
        }
        Ok(())
    }

    /// Whether the call was stopped by its deadline.
    #[must_use]
    pub const fn expired(&self) -> bool {
        self.expired
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "tests")]

    use super::*;
    use std::time::Duration;

    #[test]
    fn a_passed_deadline_stops_the_work_at_the_next_read() {
        let past = crate::clock::now().checked_sub(Duration::from_secs(1)).unwrap();
        let mut clock = Clock::new(Some(past));
        // Below the read interval nothing reads the clock.
        assert!(clock.spend(GRAPHICS_CHECK_UNITS - 1).is_ok());
        assert!(clock.spend(1).is_err());
        assert!(clock.expired());
        // Once stopped, every further unit is refused.
        assert!(clock.spend(0).is_err());
    }

    #[test]
    fn no_deadline_never_stops() {
        let mut clock = Clock::new(None);
        for _ in 0..16 {
            assert!(clock.spend(GRAPHICS_CHECK_UNITS).is_ok());
        }
        assert!(!clock.expired());
    }
}
