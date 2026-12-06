//! The Colour Map's entries a script sets (script-api.md section 5.6;
//! EN 300 706 clause 12.4 and Table 30): CLUTs 2 and 3, entries 16 to 31,
//! written in X/28/0 Format 1 and shown at Level 2.5; CLUTs 0 and 1,
//! entries 0 to 15, written in X/28/4 and shown at Level 3.5 only; never
//! entry 8, CLUT 1 entry 0, which is "Transparent ... (fixed)" (Table 30;
//! Table 10: "CLUT 1, entry 0 is always transparent").
//!
//! The specification lifts the colour-change cap (DEC-7724), but the
//! decoder still holds its own copy of it and ends a script that passes
//! it, until TODO-7721 removes both. So each entry still keeps to
//! [`MAX_COLOUR_SETS_PER_SECOND`] changes a second here: a change past the
//! rate waits, the latest value winning, and is applied at the first step
//! the rate allows. Nothing throws for it.

use neoteletext_core::consts::COLOUR_TRANSPARENT;
use protocol::script::batch::FIRST_DEFINABLE_ENTRY;

use super::limits::{LAST_ENTRY, LAST_RGB12, MAX_COLOUR_SETS_PER_SECOND, TELETEXT_DEFINABLE_COLOURS};
use crate::host::Reply;
use crate::limits::TICKS_PER_SECOND;

/// The Colour Map's entries (Table 30).
const ENTRIES: usize = neoteletext_core::consts::COLOUR_MAP_ENTRIES;
/// The order `define` allocates in: CLUTs 2 and 3 (X/28/0 Format 1,
/// Level 2.5) first; with `level35`, then CLUT 1 but its transparent
/// entry 0, then CLUT 0, whose Level 1 colours are taken last.
fn allocation_order(level35: bool) -> impl Iterator<Item = u8> {
    let first = FIRST_DEFINABLE_ENTRY;
    let x28_0 = first..=LAST_COLOUR;
    let x28_4 = (COLOUR_TRANSPARENT.saturating_add(1)..first).chain(0..COLOUR_TRANSPARENT);
    x28_0.chain(x28_4.filter(move |_| level35))
}
/// The greatest entry, as a byte.
const LAST_COLOUR: u8 = protocol::script::batch::LAST_COLOUR_ENTRY;

/// One defined entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    /// The colour it shows.
    shown: u16,
    /// A colour asked for past the rate, waiting.
    waiting: Option<u16>,
    /// The ticks of its last changes, the oldest overwritten first; none
    /// for a change not yet made.
    changes: [Option<u64>; MAX_COLOUR_SETS_PER_SECOND],
    /// Where the next change's tick goes.
    next: usize,
}

impl Entry {
    /// The first tick at or after `tick` at which the entry may change.
    fn allowed_at(&self, tick: u64) -> u64 {
        // The slot the next change overwrites holds the oldest of the last
        // `MAX_COLOUR_SETS_PER_SECOND` changes: a second after it, one
        // more is within the rate.
        match self.changes.get(self.next).copied().flatten() {
            Some(oldest) => tick.max(oldest.saturating_add(TICKS_PER_SECOND)),
            None => tick,
        }
    }

    /// Shows `colour` from `tick`.
    fn change(&mut self, colour: u16, tick: u64) {
        self.shown = colour;
        self.waiting = None;
        if let Some(slot) = self.changes.get_mut(self.next) {
            *slot = Some(tick);
        }
        self.next = self.next.saturating_add(1).checked_rem(MAX_COLOUR_SETS_PER_SECOND).unwrap_or(0);
    }
}

/// The entries a script has set, by entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColourMap {
    entries: [Option<Entry>; ENTRIES],
}

/// A 12-bit colour, or the `RangeError`.
fn rgb12(colour: i32) -> Result<u16, Reply> {
    u16::try_from(colour)
        .ok()
        .filter(|_| colour <= LAST_RGB12)
        .ok_or_else(|| Reply::Range(format!("MAX_RGB12: a colour is twelve bits, 0 to {LAST_RGB12}, not {colour}")))
}

impl ColourMap {
    /// `colourMap.define`: the next free entry in [`allocation_order`],
    /// showing `colour` at once.
    ///
    /// # Errors
    /// A `RangeError` for a colour past twelve bits, or when no entry is
    /// free: `TELETEXT_DEFINABLE_COLOURS` for a seventeenth colour at
    /// Level 2.5, `COLOUR_MAP_ENTRIES` with `level35`.
    pub fn define(&mut self, colour: i32, level35: bool, tick: u64) -> Result<i32, Reply> {
        let colour = rgb12(colour)?;
        let free = allocation_order(level35).find(|entry| self.entries.get(usize::from(*entry)).is_some_and(Option::is_none));
        let Some((entry, slot)) = free.and_then(|entry| self.entries.get_mut(usize::from(entry)).map(|slot| (entry, slot))) else {
            return Err(if level35 {
                Reply::Range(
                    "COLOUR_MAP_ENTRIES: every Colour Map entry but entry 8, which is fixed transparent, is defined already (Table 30; clause 12.4)".to_owned(),
                )
            } else {
                Reply::Range(format!(
                    "TELETEXT_DEFINABLE_COLOURS: a page defines at most {TELETEXT_DEFINABLE_COLOURS} colours in CLUTs 2 and 3 at Level 2.5; {{ level35: true }} also allocates CLUTs 0 and 1, shown at Level 3.5 only (clause 12.4)"
                ))
            });
        };
        let mut held = Entry { shown: colour, waiting: None, changes: [None; MAX_COLOUR_SETS_PER_SECOND], next: 0 };
        held.change(colour, tick);
        *slot = Some(held);
        Ok(i32::from(entry))
    }

    /// `colourMap.set`: redefines an entry, now or when its rate allows.
    ///
    /// # Errors
    /// A `RangeError` for an entry outside 0 to 31, for entry 8, or for a
    /// colour past twelve bits.
    pub fn set(&mut self, entry: i32, colour: i32, tick: u64) -> Result<(), Reply> {
        if !(0..=LAST_ENTRY).contains(&entry) {
            return Err(Reply::Range(format!("COLOUR_MAP_ENTRIES: a Colour Map entry is 0 to {LAST_ENTRY}, not {entry} (Table 30)")));
        }
        if entry == i32::from(COLOUR_TRANSPARENT) {
            return Err(Reply::Range(
                "COLOUR_TRANSPARENT: entry 8, CLUT 1 entry 0, is \"Transparent ... (fixed)\" and is never redefined (EN 300 706 Table 30; Table 10)".to_owned(),
            ));
        }
        let colour = rgb12(colour)?;
        let Some(slot) = usize::try_from(entry).ok().and_then(|at| self.entries.get_mut(at)) else {
            return Err(Reply::Range(format!("COLOUR_MAP_ENTRIES: a Colour Map entry is 0 to {LAST_ENTRY}, not {entry} (Table 30)")));
        };
        match slot {
            Some(held) if held.allowed_at(tick) > tick => held.waiting = Some(colour),
            Some(held) => held.change(colour, tick),
            None => {
                let mut held = Entry { shown: colour, waiting: None, changes: [None; MAX_COLOUR_SETS_PER_SECOND], next: 0 };
                held.change(colour, tick);
                *slot = Some(held);
            }
        }
        Ok(())
    }

    /// Applies each waiting colour whose entry may change at `tick`.
    pub fn begin_step(&mut self, tick: u64) {
        for held in self.entries.iter_mut().flatten() {
            if let Some(colour) = held.waiting
                && held.allowed_at(tick) <= tick
            {
                held.change(colour, tick);
            }
        }
    }

    /// The tick the earliest waiting colour can be applied at, so that
    /// the decoder wakes the script host for it.
    #[must_use]
    pub fn next_due(&self, tick: u64) -> Option<u64> {
        self.entries.iter().flatten().filter(|held| held.waiting.is_some()).map(|held| held.allowed_at(tick)).min()
    }

    /// How many entries are defined.
    #[must_use]
    pub fn defined(&self) -> usize {
        self.entries.iter().flatten().count()
    }

    /// Whether `entry` is one a cell may be drawn in: every entry of the
    /// Colour Map is, defined by the script or not.
    #[must_use]
    pub fn drawable(entry: i32) -> Option<u8> {
        u8::try_from(entry).ok().filter(|_| entry <= LAST_ENTRY)
    }

    /// The entries set, in rising order, each with the colour it shows.
    #[must_use]
    pub fn shown(&self) -> Vec<(u8, u16)> {
        (0_u8..).zip(&self.entries).filter_map(|(entry, held)| held.as_ref().map(|held| (entry, held.shown))).collect()
    }
}
