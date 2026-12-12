//! Tests of one view's scheduled messages (script-api.md section 3.5.3,
//! gap M2): their time order, the bound on the bytes they hold, and what a
//! clear, a stop and an end drop.

use protocol::audio::MOST_SCHEDULED_BYTES;

use super::schedule::{DEVICES, Entry, MIX, MOST_ENTRIES, Room, Schedule, Visit, What, due};

/// A controller change, a setting.
const SETTING: [u8; 3] = [0xB0, 7, 100];
/// A note on of middle C.
const NOTE: [u8; 3] = [0x90, 60, 100];

/// A schedule given its whole room, as the reader gives it before it
/// first schedules anything.
fn given_room() -> Schedule {
    let mut schedule = Schedule::default();
    assert!(schedule.give_room(Room::new()).is_none(), "a new schedule takes its room");
    schedule
}

/// What `schedule` gives up to `before` in the devices' domain, each as
/// its sample and message, every one taken.
fn drain(schedule: &mut Schedule, before: u64) -> Vec<(u64, What)> {
    let mut taken = Vec::new();
    schedule.visit(before, DEVICES, |entry, _| {
        taken.push((entry.due, entry.what));
        Visit::Done
    });
    taken
}

/// Section 3.5.3: `at` counts tenths of a millisecond after the step's
/// anchor, to the nearest sample at 48 kHz; with no anchor it counts from
/// now, and nothing is ever due before now.
#[test]
fn a_time_offset_is_placed_after_its_anchor_and_never_in_the_past() {
    assert_eq!(due(Some(1_000), 0, 1_000), 1_000);
    assert_eq!(due(Some(1_000), 10, 1_000), 1_048, "a millisecond is 48 samples");
    assert_eq!(due(Some(1_000), 1, 1_000), 1_005, "a tenth is 4.8 samples, to the nearest");
    assert_eq!(due(Some(0), 10_000, 0), 48_000, "the horizon, a second");
    assert_eq!(due(None, 10, 500), 548, "no anchor: from now");
    assert_eq!(due(Some(0), 10, 500), 500, "an anchor long past: now, not before");
}

/// Section 3.5.3's ordering rule: in time order; at one sample, settings
/// before notes; otherwise the order sent.
#[test]
fn messages_are_given_in_time_order_settings_first_then_as_sent() {
    let mut schedule = given_room();
    let sent = [(200, NOTE), (100, NOTE), (100, SETTING), (100, [0x80, 60, 0]), (100, [0xB0, 1, 2]), (50, NOTE)];
    for (at, message) in sent {
        schedule.insert(Entry::new(at, 0, 1, What::Midi(message)), None).unwrap();
    }
    let given: Vec<(u64, What)> = drain(&mut schedule, 1_000);
    assert_eq!(
        given,
        [
            (50, What::Midi(NOTE)),
            (100, What::Midi(SETTING)),
            (100, What::Midi([0xB0, 1, 2])),
            (100, What::Midi(NOTE)),
            (100, What::Midi([0x80, 60, 0])),
            (200, What::Midi(NOTE)),
        ]
    );
    assert_eq!(schedule.bytes(), 0, "everything given, nothing held");
}

/// Only what is due before the visit's end is given; the rest waits.
#[test]
fn only_what_is_due_is_given() {
    let mut schedule = given_room();
    for at in [10, 127, 128, 300] {
        schedule.insert(Entry::new(at, 0, 1, What::Midi(NOTE)), None).unwrap();
    }
    assert_eq!(drain(&mut schedule, 128).iter().map(|(at, _)| *at).collect::<Vec<_>>(), [10, 127]);
    assert_eq!(drain(&mut schedule, 256).iter().map(|(at, _)| *at).collect::<Vec<_>>(), [128]);
    assert_eq!(drain(&mut schedule, 512).iter().map(|(at, _)| *at).collect::<Vec<_>>(), [300]);
}

/// An entry that acts in both domains is given to each, and leaves the
/// queue, and its bytes the bound, only once both are done with it.
#[test]
fn an_entry_of_both_domains_leaves_once_both_are_done() {
    let mut schedule = given_room();
    schedule.insert(Entry::new(5, 0, 0, What::Stop(10)), None).unwrap();
    schedule.insert(Entry::new(5, 0, 0, What::Gain { gain: 50, fade_ms: 0 }), None).unwrap();
    assert_eq!(drain(&mut schedule, 128), [(5, What::Stop(10))], "a gain is the mix's alone");
    assert!(schedule.bytes() > 0, "the stop waits for the mix");
    let mut mixed = Vec::new();
    schedule.visit(128, MIX, |entry, _| {
        mixed.push(entry.what);
        Visit::Done
    });
    assert_eq!(mixed, [What::Stop(10), What::Gain { gain: 50, fade_ms: 0 }]);
    assert_eq!(schedule.bytes(), 0);
}

/// A device whose request is full holds: its later messages wait behind
/// it, while another device's are given.
#[test]
fn a_held_device_keeps_its_later_messages_in_order() {
    let mut schedule = given_room();
    for (at, device) in [(1, 1), (2, 2), (3, 1), (4, 2)] {
        schedule.insert(Entry::new(at, 0, device, What::Midi(NOTE)), None).unwrap();
    }
    let mut given = Vec::new();
    schedule.visit(128, DEVICES, |entry, _| {
        if entry.device == 1 {
            return Visit::Hold;
        }
        given.push(entry.due);
        Visit::Done
    });
    assert_eq!(given, [2, 4]);
    assert_eq!(drain(&mut schedule, 128).iter().map(|(at, _)| *at).collect::<Vec<_>>(), [1, 3], "then in their own order");
}

/// Section 10.6: the queue holds a whole second of a page's sound commands
/// and is bounded by the bytes it holds; past the bound a message is
/// dropped and counted, and the view is told once each time the queue
/// fills, again only after it has taken one.
#[test]
fn past_its_bytes_a_message_is_dropped_counted_and_told_once_per_overflow() {
    let mut schedule = given_room();
    let mut taken = 0_usize;
    while schedule.insert(Entry::new(7, 0, 1, What::Midi(NOTE)), None).is_ok() {
        taken += 1;
    }
    assert_eq!(taken, MOST_SCHEDULED_BYTES / size_of::<Entry>(), "bounded by bytes, each entry its own size");
    assert_eq!(schedule.insert(Entry::new(7, 0, 1, What::Midi(NOTE)), None), Err(false), "told once already");
    assert_eq!(schedule.dropped, 2);
    // A block takes some: the next refusal is a new overflow.
    schedule.visit(8, DEVICES, |_, _| Visit::Done);
    assert_eq!(schedule.bytes(), 0);
    assert_eq!(schedule.insert(Entry::new(9, 0, 1, What::Midi(NOTE)), None), Ok(()));
    let mut refusals = Vec::new();
    for _ in 0..taken + 2 {
        if let Err(first) = schedule.insert(Entry::new(9, 0, 1, What::Midi(NOTE)), None) {
            refusals.push(first);
        }
    }
    assert_eq!(refusals, [true, false, false]);
}

/// A system exclusive message is charged its bytes, given with them, and
/// its bytes freed by the reader once the audio thread has placed it.
#[test]
fn a_system_exclusive_message_is_charged_its_bytes_and_freed_by_the_reader() {
    let mut schedule = given_room();
    let bytes: Box<[u8]> = vec![0xF0, 0x7D, 1, 2, 0xF7].into_boxed_slice();
    schedule.insert(Entry::new(3, 0, 1, What::Exclusive(0)), Some(bytes.clone())).unwrap();
    assert_eq!(schedule.bytes(), size_of::<Entry>() + bytes.len());
    let mut given = Vec::new();
    schedule.visit(128, DEVICES, |_, exclusive| {
        given.extend_from_slice(exclusive);
        Visit::Done
    });
    assert_eq!(given, *bytes);
    assert_eq!(schedule.bytes(), 0);
    schedule.reclaim();
    // Its slot is used again.
    schedule.insert(Entry::new(200, 0, 1, What::Exclusive(0)), Some(vec![0xF0, 0xF7].into_boxed_slice())).unwrap();
    let mut slots = Vec::new();
    schedule.visit(256, DEVICES, |entry, exclusive| {
        slots.push((entry.what, exclusive.len()));
        Visit::Done
    });
    assert_eq!(slots, [(What::Exclusive(0), 2)]);
}

/// Operation 25: a clear drops one device's messages not yet due, and
/// nothing of another device's or of the channel's own starts and stops;
/// what is dropped frees its bytes.
#[test]
fn a_clear_drops_one_devices_messages_and_frees_their_bytes() {
    let mut schedule = given_room();
    schedule.insert(Entry::new(1, 0, 1, What::Midi(NOTE)), None).unwrap();
    schedule.insert(Entry::new(2, 0, 1, What::Exclusive(0)), Some(vec![0xF0, 0xF7].into_boxed_slice())).unwrap();
    schedule.insert(Entry::new(3, 0, 1, What::End(5)), None).unwrap();
    schedule.insert(Entry::new(4, 0, 2, What::Midi(NOTE)), None).unwrap();
    schedule.remove(|entry| entry.voice == 0 && entry.device == 1 && entry.what.is_message());
    assert_eq!(schedule.bytes(), 2 * size_of::<Entry>());
    assert_eq!(drain(&mut schedule, 128), [(3, What::End(5)), (4, What::Midi(NOTE))]);
}

/// A stop or an end drops what was sent before it but ordered after it in
/// time; what is due before it stays.
#[test]
fn what_is_ordered_after_a_stop_can_be_dropped() {
    let mut schedule = given_room();
    schedule.insert(Entry::new(10, 0, 1, What::Midi(NOTE)), None).unwrap();
    schedule.insert(Entry::new(500, 0, 1, What::Midi(NOTE)), None).unwrap();
    schedule.insert(Entry::new(100, 0, 0, What::Stop(5)), None).unwrap();
    let key = schedule.last_key().unwrap();
    schedule.remove(|entry| entry.what.is_message() && Schedule::after(entry, key));
    assert_eq!(drain(&mut schedule, 1_000), [(10, What::Midi(NOTE)), (100, What::Stop(5))]);
}

/// DEC-7933 item 32: the queue's room was grown by doubling, and each
/// growth moved every entry under the mixers' lock (up to 313
/// microseconds on oldvga, about 11 per cent of a block). The reader now
/// gives the whole room once, before the lock, and filling the queue to its
/// byte bound never grows or moves it; nothing is taken before the room is
/// given, and a second room is given back to be freed off the lock.
#[test]
fn the_whole_room_is_given_once_and_filling_the_queue_never_grows_it() {
    let mut bare = Schedule::default();
    assert!(bare.wants_room());
    assert_eq!(bare.insert(Entry::new(1, 0, 1, What::Midi(NOTE)), None), Err(true), "without its room nothing is taken");
    let mut schedule = given_room();
    assert!(!schedule.wants_room());
    let room = schedule.room();
    assert!(room >= MOST_ENTRIES);
    let mut taken = 0_usize;
    while schedule.insert(Entry::new(u64::try_from(taken).unwrap(), 0, 1, What::Midi(NOTE)), None).is_ok() {
        taken += 1;
    }
    assert_eq!(taken, MOST_ENTRIES, "the byte bound, not the room, refuses");
    assert_eq!(schedule.room(), room, "never grown, so never moved under the lock");
    assert!(schedule.give_room(Room::new()).is_some(), "a second room is given back");
    // Done with and taken again many times over: the room stays.
    for round in 0..4_u64 {
        schedule.visit(u64::MAX, DEVICES, |_, _| Visit::Done);
        for at in 0..MOST_ENTRIES {
            schedule.insert(Entry::new(round + u64::try_from(at).unwrap(), 0, 1, What::Midi(NOTE)), None).unwrap();
        }
        assert_eq!(schedule.room(), room);
    }
}
