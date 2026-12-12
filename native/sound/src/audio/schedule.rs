//! One view's scheduled messages (script-api.md section 3.5.3, gap M2): a
//! message a step sends with `at` takes effect at its own sample of the
//! mix, `at` after the step's anchor, and waits here until then, in time
//! order. At the same sample, settings take effect before notes, and
//! otherwise messages keep the order they were sent in (the section's
//! second ordering rule).
//!
//! The queue is memory, and is bounded by the bytes it holds,
//! [`MOST_SCHEDULED_BYTES`], never by a count: each entry is charged its
//! own size and a system exclusive message its bytes besides. Past the
//! bound a message is dropped and counted, and the view is told once for
//! each time the queue fills.
//!
//! The reader of the trusted core inserts and removes, with the mixers'
//! lock held; the audio thread takes what falls due, and neither allocates
//! nor frees: a system exclusive message it has placed is freed by the
//! reader on its next turn ([`Schedule::reclaim`]). The queue's whole room,
//! as many entries as [`MOST_SCHEDULED_BYTES`] can pay for, is allocated by
//! the reader before it takes the lock, once, the first time the view
//! schedules anything ([`Schedule::wants_room`], [`Room`],
//! [`Schedule::give_room`]), so nothing of the queue ever grows or moves
//! under the lock. Growing it by doubling moved every entry under the lock
//! at each doubling: up to 313 microseconds on oldvga, about 11 per cent of
//! a block (DEC-7933 item 32). The room is address space more than memory:
//! pages of it never written are never made resident.

use std::collections::VecDeque;

use neoteletext_audio_mix::Start;
use protocol::audio::{AT_UNITS_PER_MS, MOST_SCHEDULED_BYTES};

use super::resample::MIX_RATE_HZ;

/// Milliseconds in a second.
const MILLISECONDS_PER_SECOND: u64 = 1_000;
/// A note on's and a note off's kinds, the high four bits of their status
/// (MIDI 1.0 Detailed Specification, "Channel Voice Messages"): the notes
/// that the second ordering rule puts after the settings.
const NOTE_OFF: u8 = 0x80;
const NOTE_ON: u8 = 0x90;
/// The bits of a status byte that name its kind.
const STATUS_KIND: u8 = 0xF0;

/// The domains an entry acts in: the devices' requests, which are made
/// ahead of the mix, and the mix itself.
pub(super) const DEVICES: u8 = 1;
/// See [`DEVICES`].
pub(super) const MIX: u8 = 2;

/// What an entry does when it falls due.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum What {
    /// A channel voice message for a device.
    Midi([u8; 3]),
    /// A system exclusive message for a device: its slot among the held
    /// messages' bytes.
    Exclusive(u32),
    /// A device starts: its instance, made by the reader when the start
    /// arrived.
    Begin(u32),
    /// A device ends, its notes released and faded out over this many
    /// milliseconds; the channel's other devices play on.
    End(u16),
    /// A sound starts on the audio channel, ending its devices.
    Start(Start),
    /// The audio channel stops, its devices with it.
    Stop(u16),
    /// The audio channel's gain ramps.
    Gain {
        /// 0 to 100 per cent.
        gain: u8,
        /// Milliseconds.
        fade_ms: u16,
    },
    /// Done with in every domain: dropped once it is the oldest.
    Spent,
}

impl What {
    /// The domains it acts in.
    const fn domains(&self) -> u8 {
        match self {
            Self::Midi(_) | Self::Exclusive(_) => DEVICES,
            // An end's mix part stops the channel's voice once its last
            // device has ended.
            Self::Begin(_) | Self::End(_) | Self::Start(_) | Self::Stop(_) => DEVICES | MIX,
            Self::Gain { .. } => MIX,
            Self::Spent => 0,
        }
    }

    /// Whether it is a note, which takes effect after the settings due at
    /// the same sample.
    const fn is_note(&self) -> bool {
        match self {
            Self::Midi([status, ..]) => matches!(*status & STATUS_KIND, NOTE_OFF | NOTE_ON),
            _ => false,
        }
    }

    /// Whether it is a message for one device, which a clear drops.
    pub(super) const fn is_message(&self) -> bool {
        matches!(self, Self::Midi(_) | Self::Exclusive(_))
    }
}

/// One scheduled message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    /// The sample of the mix it takes effect at.
    pub(super) due: u64,
    /// Its place in the order sent.
    order: u32,
    /// Its device: 0 the channel's own, or a script's local id.
    pub(super) device: u16,
    /// Its audio channel.
    pub(super) voice: u8,
    /// The domains it has still to act in.
    domains: u8,
    pub(super) what: What,
}

impl Entry {
    /// A new entry, its domains those `what` acts in.
    pub(super) const fn new(due: u64, voice: u8, device: u16, what: What) -> Self {
        Self { due, order: 0, device, voice, domains: what.domains(), what }
    }

    /// Its place in time order: its sample, then settings before notes,
    /// then the order sent.
    const fn key(&self) -> (u64, bool, u32) {
        (self.due, self.what.is_note(), self.order)
    }

    /// What one costs the queue's bound: itself.
    const CHARGE: usize = size_of::<Self>();
}

/// The most entries the queue can hold, and so the room it is given: each
/// is charged at least its own size against [`MOST_SCHEDULED_BYTES`], so
/// no more than this can be waiting at once.
pub(super) const MOST_ENTRIES: usize = MOST_SCHEDULED_BYTES / Entry::CHARGE;
const _: () = assert!(MOST_ENTRIES > 0 && MOST_ENTRIES <= u32::MAX as usize, "every system exclusive slot has a u32 number");

/// A schedule's whole room: its queue and the tables of its system
/// exclusive messages, each with room for [`MOST_ENTRIES`]. Made by the
/// reader before it takes the mixers' lock, and given whole.
pub(super) struct Room {
    entries: VecDeque<Entry>,
    exclusives: Vec<Option<Box<[u8]>>>,
    free: Vec<u32>,
    spent: Vec<u32>,
}

impl Room {
    /// Allocates it: off the lock, on the reader's thread.
    pub(super) fn new() -> Self {
        Self {
            entries: VecDeque::with_capacity(MOST_ENTRIES),
            exclusives: Vec::with_capacity(MOST_ENTRIES),
            free: Vec::with_capacity(MOST_ENTRIES),
            spent: Vec::with_capacity(MOST_ENTRIES),
        }
    }
}

// script-api.md section 10.6: the bound holds a whole horizon of a page's
// sound commands, each its own entry, so a page within its rate never
// fills it.
const _: () =
    assert!(MOST_SCHEDULED_BYTES >= protocol::rules::SOUND_COMMAND_BUDGET as usize * neoteletext_rules::limits::TICKS_PER_SECOND as usize * size_of::<Entry>());

/// The sample of the mix a message with time offset `at`, in tenths of a
/// millisecond, takes effect at: `at` after `anchor`, and never before
/// `now`, the next sample to be mixed (script-api.md section 3.5.3).
pub(super) fn due(anchor: Option<u64>, at: u16, now: u64) -> u64 {
    let units_per_second = MILLISECONDS_PER_SECOND * u64::from(AT_UNITS_PER_MS);
    // To the nearest sample: 4.8 samples a tenth at 48 kHz.
    let samples = u64::from(at).saturating_mul(u64::from(MIX_RATE_HZ)).saturating_add(units_per_second / 2).checked_div(units_per_second).unwrap_or(0);
    anchor.unwrap_or(now).saturating_add(samples).max(now)
}

/// What a visit does with an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Visit {
    /// Done with in this domain.
    Done,
    /// Left for a later visit.
    Keep,
    /// Left, and so is every later entry of the same audio channel and
    /// device in this visit: what it is placed in is full, and a later
    /// message must not overtake it.
    Hold,
}

/// One view's scheduled messages, in time order.
#[derive(Default)]
pub(super) struct Schedule {
    entries: VecDeque<Entry>,
    /// The bytes of the system exclusive messages held, by slot.
    exclusives: Vec<Option<Box<[u8]>>>,
    /// Slots free for another message.
    free: Vec<u32>,
    /// Slots whose messages the audio thread has placed, for the reader to
    /// free.
    spent: Vec<u32>,
    /// Whether the whole [`Room`] was given: until it is, nothing is taken,
    /// since taking anything would allocate under the lock.
    roomy: bool,
    /// What the entries and messages held cost, against
    /// [`MOST_SCHEDULED_BYTES`].
    bytes: usize,
    /// The order the next entry is given.
    next_order: u32,
    /// A message was dropped since the queue last took one: the view was
    /// told, once for this time the queue filled.
    overflowing: bool,
    /// Messages dropped at the bound.
    pub(super) dropped: u64,
    /// The sounds waiting to start on the channel's voices: while one
    /// does, the channel's tab shows it sounds, as it did when a start took
    /// effect as it arrived.
    starting: usize,
}

impl Schedule {
    /// The bytes held, against [`MOST_SCHEDULED_BYTES`].
    pub(super) const fn bytes(&self) -> usize {
        self.bytes
    }

    /// Whether anything of audio channel `voice` waits to take effect at
    /// or before mix sample `due`. The reader's.
    pub(super) fn holds_for(&self, voice: u8, due: u64) -> bool {
        self.entries.iter().take_while(|entry| entry.due <= due).any(|entry| entry.voice == voice && entry.what != What::Spent)
    }

    /// Whether a sound waits to start on one of the channel's voices.
    pub(super) const fn starting(&self) -> bool {
        self.starting != 0
    }

    /// Whether the schedule has yet to be given its [`Room`]: for the reader
    /// to allocate one before it takes the lock.
    pub(super) const fn wants_room(&self) -> bool {
        !self.roomy
    }

    /// Takes `room` as the schedule's whole room, if it has none yet; gives
    /// it back otherwise, for the reader to free once the lock is let go. A
    /// schedule without room has taken nothing, so nothing is moved.
    pub(super) fn give_room(&mut self, room: Room) -> Option<Room> {
        if self.roomy {
            return Some(room);
        }
        let Room { entries, exclusives, free, spent } = room;
        self.entries = entries;
        self.exclusives = exclusives;
        self.free = free;
        self.spent = spent;
        self.roomy = true;
        None
    }

    /// The entries the queue has room for.
    #[cfg(test)]
    pub(super) fn room(&self) -> usize {
        self.entries.capacity()
    }

    /// Schedules `entry`, with `exclusive`'s bytes for a system exclusive
    /// message: whether it was taken, and when not, whether this is the
    /// first message dropped since the queue last took one, for the view
    /// to be told once (script-api.md section 3.5.10, reason `"queue"`).
    pub(super) fn insert(&mut self, mut entry: Entry, exclusive: Option<Box<[u8]>>) -> Result<(), bool> {
        let charge = Entry::CHARGE.saturating_add(exclusive.as_ref().map_or(0, |bytes| bytes.len()));
        if self.bytes.saturating_add(charge) > MOST_SCHEDULED_BYTES || !self.has_place(exclusive.is_some()) {
            self.dropped = self.dropped.saturating_add(1);
            return Err(!core::mem::replace(&mut self.overflowing, true));
        }
        self.overflowing = false;
        if let Some(bytes) = exclusive {
            let slot = if let Some(slot) = self.free.pop() {
                if let Some(place) = self.exclusives.get_mut(usize::try_from(slot).unwrap_or(usize::MAX)) {
                    *place = Some(bytes);
                }
                slot
            } else {
                // Within the room, checked above: it never grows.
                self.exclusives.push(Some(bytes));
                u32::try_from(self.exclusives.len().saturating_sub(1)).unwrap_or(u32::MAX)
            };
            entry.what = What::Exclusive(slot);
        }
        // The order sent starts again whenever nothing waits, so it wraps
        // only after four billion messages with the queue never empty;
        // it is then held at its last value and the order of the
        // messages sent at one sample afterwards is the queue's own.
        if self.entries.iter().all(|waiting| waiting.what == What::Spent) {
            self.next_order = 0;
        }
        entry.order = self.next_order;
        self.next_order = self.next_order.saturating_add(1);
        if matches!(entry.what, What::Start(_)) {
            self.starting = self.starting.saturating_add(1);
        }
        let key = entry.key();
        let place = self.entries.partition_point(|waiting| waiting.key() <= key);
        self.entries.insert(place, entry);
        self.bytes = self.bytes.saturating_add(charge);
        Ok(())
    }

    /// Whether one more entry, with a system exclusive slot if `exclusive`,
    /// fits in the room without growing it. Entries done with in every
    /// domain but not yet at the front hold places the byte bound no longer
    /// counts; when they fill the room they are dropped in place, which
    /// moves no allocation (only a block's worth are ever left behind
    /// an entry still waiting for the mix, so this is rare).
    fn has_place(&mut self, exclusive: bool) -> bool {
        if !self.roomy {
            return false;
        }
        if self.entries.len() == self.entries.capacity() {
            self.entries.retain(|entry| entry.what != What::Spent);
        }
        let slot = !exclusive || !self.free.is_empty() || self.exclusives.len() < self.exclusives.capacity();
        self.entries.len() < self.entries.capacity() && slot
    }

    /// Removes every waiting entry `drop` names, at once: a device's clear
    /// (operation 25), or what a stop or an end drops. Called by the
    /// reader, which frees what it removes.
    pub(super) fn remove(&mut self, mut drop: impl FnMut(&Entry) -> bool) {
        let Self { entries, exclusives, free, bytes, starting, .. } = self;
        entries.retain(|entry| {
            if entry.what == What::Spent || !drop(entry) {
                return true;
            }
            if matches!(entry.what, What::Start(_)) {
                *starting = starting.saturating_sub(1);
            }
            let mut charge = Entry::CHARGE;
            if let What::Exclusive(slot) = entry.what
                && let Some(place) = exclusives.get_mut(usize::try_from(slot).unwrap_or(usize::MAX))
            {
                charge = charge.saturating_add(place.take().map_or(0, |held| held.len()));
                free.push(slot);
            }
            *bytes = bytes.saturating_sub(charge);
            false
        });
    }

    /// The key of the entry last inserted, for dropping what is ordered
    /// after it.
    pub(super) fn last_key(&self) -> Option<(u64, bool, u32)> {
        let order = self.next_order.checked_sub(1)?;
        self.entries.iter().find(|entry| entry.order == order).map(Entry::key)
    }

    /// Whether `entry` is ordered after the entry of `key`.
    pub(super) fn after(entry: &Entry, key: (u64, bool, u32)) -> bool {
        entry.key() > key
    }

    /// Frees the system exclusive messages the audio thread has placed.
    /// The reader's, with the lock held: each is at most
    /// `MOST_MESSAGE_BYTES`, a small free.
    pub(super) fn reclaim(&mut self) {
        let Self { exclusives, free, spent, .. } = self;
        for slot in spent.drain(..) {
            if let Some(place) = exclusives.get_mut(usize::try_from(slot).unwrap_or(usize::MAX)) {
                *place = None;
                free.push(slot);
            }
        }
    }

    /// Visits, in time order, every entry still to act in `domain` that is
    /// due before `before`, with its system exclusive message's bytes if it
    /// is one. An entry `visit` is done with acts there no more, and leaves
    /// the queue once it has acted everywhere. On the audio thread: it
    /// neither allocates nor frees.
    pub(super) fn visit(&mut self, before: u64, domain: u8, mut visit: impl FnMut(&Entry, &[u8]) -> Visit) {
        let Self { entries, exclusives, spent, bytes, starting, .. } = self;
        // A held device's later messages wait behind it: few devices hold
        // in one visit, so a short list kept on the stack.
        let mut held = [(u8::MAX, 0_u16); HELD_DEVICES];
        let mut holding = 0_usize;
        for entry in entries.iter_mut() {
            if entry.due >= before {
                break;
            }
            if entry.domains & domain == 0 {
                continue;
            }
            if held.get(..holding).unwrap_or_default().contains(&(entry.voice, entry.device)) {
                continue;
            }
            let exclusive = match entry.what {
                What::Exclusive(slot) => exclusives.get(usize::try_from(slot).unwrap_or(usize::MAX)).and_then(Option::as_deref).unwrap_or_default(),
                _ => &[],
            };
            match visit(entry, exclusive) {
                Visit::Done => {}
                Visit::Keep => continue,
                Visit::Hold => {
                    if let Some(place) = held.get_mut(holding) {
                        *place = (entry.voice, entry.device);
                        holding = holding.saturating_add(1);
                    }
                    continue;
                }
            }
            entry.domains &= !domain;
            if entry.domains == 0 {
                let mut charge = Entry::CHARGE;
                if let What::Exclusive(slot) = entry.what {
                    charge = charge.saturating_add(exclusive.len());
                    // The room holds a place for every slot.
                    if spent.len() < spent.capacity() {
                        spent.push(slot);
                    }
                }
                *bytes = bytes.saturating_sub(charge);
                if matches!(entry.what, What::Start(_)) {
                    *starting = starting.saturating_sub(1);
                }
                entry.what = What::Spent;
            }
        }
        while entries.front().is_some_and(|entry| entry.what == What::Spent) {
            entries.pop_front();
        }
    }
}

/// The devices one visit holds back behind a full request, beyond which a
/// held device's later messages may overtake a held one by a block. A
/// request holds a whole tick's commands, so this many devices filling
/// theirs in one block is far past any page's rate.
const HELD_DEVICES: usize = 16;
