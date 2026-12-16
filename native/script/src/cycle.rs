//! A frame cycle as a script started it (ANIM-14), kept in its phase
//! across a record that makes the receiver forget it (DEC-8000 for
//! NAPLPS objects; the teletext sprites' decision that amends DEC-7380
//! item 8).
//!
//! A record of objects or sprites makes the receiver forget their
//! animation state (ANIM-6: "a `SPRITES` or `NAPLPS_OBJECTS` record ...
//! forget[s] the state of what [it] remove[s] or replace[s]"), so it shows
//! each one's frame 0 and runs no cycle, and a `cycle` operation can only
//! start a cycle again from its first frame at the tick after it
//! (ANIM-14). So that a removal does not disturb any other object's
//! animation, the host keeps each cycle's start tick and, after such a
//! record, runs the cycle itself: it gives the receiver each frame by a
//! `frame` operation at the tick the cycle shows it, until the last tick
//! of a round, where it sends the `cycle` operation, which the receiver
//! then runs in phase by itself. On that one tick the receiver shows the
//! first frame a tick early (ANIM-14: a cycle shows `first` from its
//! operation's own tick); sent a tick later, every later change of frame
//! would be a tick late for good. A cycle that runs once is run by frames
//! to its last, never started again from its first.

use neoteletext_rules::animate::OperationKind;

/// A frame cycle as it was last started, with what the host knows of the
/// receiver's: when it started, and whether the receiver still runs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cycle {
    /// The first frame of the cycle.
    pub first: u16,
    /// The last frame of the cycle.
    pub last: u16,
    /// The ticks each frame stands.
    pub period: u16,
    /// Whether it runs once and stops on its last frame.
    pub once: bool,
    /// The receiver's tick the cycle started at (ANIM-14's `s`: the tick
    /// after the step whose batch carried the operation); none until its
    /// operation is sent.
    start: Option<u64>,
    /// The frame the receiver shows while the host, not the receiver,
    /// runs the cycle: none while the receiver runs it.
    driven: Option<u16>,
}

/// What a step sends for a cycle the host runs ([`Cycle::drive`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Driven {
    /// The operation to send: the cycle's own, or the frame it now shows.
    pub send: Option<OperationKind>,
    /// For a cycle that ran once to its end, the last frame, which is now
    /// the object's own: the cycle is over.
    pub ended: Option<u16>,
}

impl Cycle {
    /// A cycle the script starts, not yet sent.
    #[must_use]
    pub const fn new(first: u16, last: u16, period: u16, once: bool) -> Self {
        Self { first, last, period, once, start: None, driven: None }
    }

    /// The cycle as its operation, sent with the batch of step `tick`,
    /// starts it in the receiver: at the tick after (ANIM-14).
    #[must_use]
    pub const fn sent_in(self, tick: u64) -> Self {
        Self { start: Some(tick.saturating_add(1)), driven: None, ..self }
    }

    /// The operation that starts it.
    #[must_use]
    pub const fn operation(&self) -> OperationKind {
        OperationKind::Cycle { first: self.first, last: self.last, period: self.period, once: self.once }
    }

    /// Whether the host, not the receiver, runs it now.
    #[must_use]
    pub const fn driven(&self) -> bool {
        self.driven.is_some()
    }

    /// Its period in ticks; the operation's bound keeps it at least 1.
    fn period_ticks(&self) -> u64 {
        u64::from(self.period.max(1))
    }

    /// The ticks a whole round of its frames takes: ANIM-14's `p` times `c`.
    fn round_ticks(&self) -> u64 {
        self.period_ticks().saturating_mul(u64::from(self.last.saturating_sub(self.first)).saturating_add(1))
    }

    /// The frame it shows at tick `tick`, and whether a cycle that runs
    /// once has ended (ANIM-14: with `p` the period and
    /// `c = last - first + 1`, `first + ((t - s) / p) mod c`; with `once`,
    /// `min(first + (t - s) / p, last)`, ending when `last` is reached;
    /// before the start, `first`); none for a cycle not yet sent.
    #[must_use]
    pub fn frame_at(&self, tick: u64) -> Option<(u16, bool)> {
        let start = self.start?;
        let steps = tick.saturating_sub(start).checked_div(self.period_ticks()).unwrap_or(0);
        let span = u64::from(self.last.saturating_sub(self.first));
        let (offset, ended) = if self.once { (steps.min(span), steps >= span) } else { (steps.checked_rem(span.saturating_add(1)).unwrap_or(0), false) };
        Some((self.first.saturating_add(u16::try_from(offset).unwrap_or(u16::MAX)).min(self.last), ended))
    }

    /// Whether a `cycle` operation applied at tick `tick` starts the
    /// receiver's cycle in phase with one started at `start`: its start,
    /// `tick + 1`, is `start`, or for a cycle that repeats a whole number
    /// of rounds after it.
    fn in_phase_at(&self, start: u64, tick: u64) -> bool {
        let after = tick.saturating_add(1).saturating_sub(start);
        if self.once { after == 0 } else { after.checked_rem(self.round_ticks()) == Some(0) }
    }

    /// A record sent with the batch of step `tick` made the receiver
    /// forget the cycle, leaving frame 0 shown (ANIM-6). A cycle not yet
    /// sent is started, and its operation given; one already started is
    /// left to [`Self::drive`] from frame 0, so that it keeps its phase.
    pub fn forgotten(&mut self, tick: u64) -> Option<OperationKind> {
        if self.start.is_none() {
            *self = self.sent_in(tick);
            return Some(self.operation());
        }
        self.driven = Some(0);
        None
    }

    /// What step `tick` sends for the cycle while the host runs it: the
    /// cycle's own operation on the tick that starts the receiver's in
    /// phase, else its frame when it changed; nothing while the receiver
    /// runs it.
    pub fn drive(&mut self, tick: u64) -> Driven {
        let (Some(start), Some(shown)) = (self.start, self.driven) else { return Driven::default() };
        if self.in_phase_at(start, tick) {
            *self = self.sent_in(tick);
            return Driven { send: Some(self.operation()), ended: None };
        }
        let (frame, ended) = self.frame_at(tick).unwrap_or((shown, false));
        self.driven = Some(frame);
        Driven { send: (frame != shown).then_some(OperationKind::Frame(frame)), ended: ended.then_some(frame) }
    }

    /// The next tick after `tick` at which the host, running the cycle,
    /// has something to send: the next change of frame, or the tick it
    /// may start the receiver's cycle in phase; none while the receiver
    /// runs it.
    #[must_use]
    pub fn next_drive(&self, tick: u64) -> Option<u64> {
        let (Some(start), Some(_)) = (self.start, self.driven) else { return None };
        let period = self.period_ticks();
        let changes = if tick < start { 1 } else { tick.saturating_sub(start).checked_div(period).unwrap_or(0).saturating_add(1) };
        let change = start.saturating_add(changes.saturating_mul(period));
        if self.once {
            return Some(change);
        }
        let round = self.round_ticks();
        let rounds = tick.saturating_add(1).saturating_sub(start).checked_div(round).unwrap_or(0).saturating_add(1);
        Some(change.min(start.saturating_add(rounds.saturating_mul(round)).saturating_sub(1)))
    }
}
