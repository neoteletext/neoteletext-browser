//! What the decoder's own handling of NAPLPS terminals costs (security
//! review of 3 December 2026, P11-1 to P11-3; TODO-7599 sections 3 to
//! 5): a stream begun again buys no fresh work allowance, the sub-page on
//! screen is not forgotten for another, and composing the picture is held
//! to a repaint meter over time, as a ReGIS picture's repaints are.

#![allow(
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "a test reports a failure by panicking, and counts what it made"
)]

use naplps::limits::{MAX_COMPOSE_WORK, MAX_OBJECT_STATE_BYTES, RASTER_HEIGHT, RASTER_WIDTH, WORK_CAP, WORK_PER_BYTE, object_state_bytes};
use naplps::{Object, ObjectKind};
use neoteletext_core::types::{PageAddress, SubCode};
use neoteletext_web::records::regis::RegisRecord;

use super::{MAX_NAPLPS_KEPT_BYTES, MOST_NAPLPS_PAGES, MOST_PAGE_BYTES, NaplpsPages, REBUILD_HELD_TERMINALS, Scope};

fn record(page: u16, generation: u16, offset: u32, data: &[u8]) -> RegisRecord<'_> {
    RegisRecord { page: PageAddress::from_mpp(page).unwrap(), subcode: SubCode::new(0), generation, offset, data }
}

/// A NAPLPS coordinate pair of three bytes (ANSI X3.110-1983 section
/// 5.3.2.2.3): three bits of x and three of y in each, from bit 6 down.
fn pair(x: u8, y: u8) -> [u8; 3] {
    let (x, y) = (u16::from(x), u16::from(y));
    let byte = |shift: u16| 0x40 | ((((x >> shift) & 7) as u8) << 3) | (((y >> shift) & 7) as u8);
    [byte(6), byte(3), byte(0)]
}

/// POINT SET at (`x`, `y`) and RECTANGLE (FILLED) of `size` 256ths
/// (sections 5.3.3.1 and 5.3.3.4): eight bytes.
fn rectangle(x: u8, y: u8, size: u8) -> Vec<u8> {
    let mut bytes = vec![0x24];
    bytes.extend(pair(x, y));
    bytes.push(0x31);
    bytes.extend(pair(size, size));
    bytes
}

/// SO, then `fills` rectangles over the whole unit screen: each costs
/// about a whole canvas of pixel work.
fn whole_screen_fills(fills: usize) -> Vec<u8> {
    let mut stream = vec![0x0e];
    for _ in 0..fills {
        stream.extend(rectangle(0, 0, 255));
    }
    stream
}

/// The most work the decoder may let a channel's NAPLPS terminals spend
/// when no time passes, for `bytes` received: the rebuild meter's whole
/// holding (`REBUILD_HELD_TERMINALS` whole `WORK_CAP`s), the one terminal
/// begun last, which may spend a whole `WORK_CAP` past it, and
/// `WORK_PER_BYTE` for each byte. Written from the renderer's figures so
/// that the test reads the same on the code before the fix.
fn bound(bytes: usize) -> u64 {
    let held = REBUILD_HELD_TERMINALS * WORK_CAP;
    held + WORK_CAP + WORK_PER_BYTE * u64::try_from(bytes).unwrap()
}

/// P11-1: a sheet that spends a whole allowance (200 fills, past the 128
/// screens of `WORK_CAP`), then one-byte records at offset 0 to the same
/// sub-page, each of which began a new terminal with a whole new
/// allowance and fed it the sheet again. Before the fix each record cost
/// a whole `WORK_CAP`.
#[test]
fn a_stream_begun_again_buys_no_fresh_allowance() {
    /// The records at offset 0 after the first.
    const RESTARTS: usize = 8;
    let sheet = whole_screen_fills(200);
    let mut pages = NaplpsPages::default();
    pages.read_sheet(0x100, 0, 1, 0, &sheet);
    let mut work = 0;
    for _ in 0..=RESTARTS {
        pages.read(&record(0x100, 1, 0, b"A"));
        let held = pages.pages.get(&(0x100, 0)).unwrap();
        // A record not followed began no terminal; one followed began one.
        if !held.lost {
            work += held.terminal.work_spent();
        }
    }
    let bound = bound(sheet.len() + RESTARTS + 1);
    assert!(work <= bound, "{} records at offset 0 cost {work} units, over the bound of {bound}", RESTARTS + 1);
}

/// P11-2: the sub-page on screen is not forgotten to make room for
/// others while others can be.
#[test]
fn the_sub_page_on_screen_is_not_forgotten_for_another() {
    let mut pages = NaplpsPages::default();
    pages.read(&record(0x100, 1, 0, b"A"));
    assert!(pages.take(0x100, Some(0)).is_some(), "on screen");
    for other in 1..=u16::try_from(MOST_NAPLPS_PAGES).unwrap() {
        pages.read(&record(0x200 + other, 1, 0, b"A"));
    }
    assert!(pages.has(0x100), "the sub-page on screen is kept");
    assert!(!pages.has(0x201), "one fed longest ago, not on screen, was forgotten");
    assert!(pages.kept_bytes() <= MAX_NAPLPS_KEPT_BYTES);
}

/// TODO-7754 step 8, DEC-8338: the sub-pages kept are bounded by the bytes
/// they hold, not by a count of four, so a carousel of five small
/// pictures turns without a picture being forgotten and rebuilt. Before,
/// the fifth made the decoder forget the first.
#[test]
fn a_five_picture_carousel_is_kept_whole() {
    /// The pictures of the carousel: one more than the count of four
    /// that was withdrawn.
    const CAROUSEL: u16 = 5;
    let mut pages = NaplpsPages::default();
    let mut picture = vec![0x0e];
    picture.extend(rectangle(64, 64, 32));
    for page in 0x101..=0x100 + CAROUSEL {
        pages.read(&record(page, 1, 0, &picture));
    }
    for page in 0x101..=0x100 + CAROUSEL {
        assert!(pages.has(page), "{page:03X} is kept");
    }
    // The measurement behind `MAX_NAPLPS_KEPT_BYTES`: what one small
    // picture's sub-page holds.
    println!("one small picture's sub-page holds {} bytes; one at every bound at most {MOST_PAGE_BYTES}", pages.kept_bytes() / usize::from(CAROUSEL));
}

/// The bytes of the macro of Appendix B.2 in TODO-7599: 4,096, what one
/// macro definition could hold when it was written (the renderer's
/// withdrawn `MAX_MACRO_BYTES`).
const DEAR_MACRO_BYTES: usize = 4096;
/// Its objects: 64, the renderer's withdrawn `MAX_OBJECTS`, which its
/// byte bound on objects holds (asserted where they are made).
const DEAR_OBJECTS: u16 = 64;

/// The sub-page of Appendix B.2 in TODO-7599: a macro of whole-screen
/// fills, and [`DEAR_OBJECTS`] objects over the whole raster that each draw
/// it, so that each composing reaches the renderer's `MAX_COMPOSE_WORK`
/// (measured there at 50.5 milliseconds). The offset its stream's next
/// byte has.
fn dear_picture(pages: &mut NaplpsPages) -> u32 {
    let mut stream = vec![0x0e, 0x80, 0x20];
    for _ in 0..DEAR_MACRO_BYTES / 8 {
        stream.extend(rectangle(0, 0, 255));
    }
    stream.push(0x85);
    pages.read(&record(0x100, 1, 0, &stream));
    let objects: Vec<Object> = (1..=DEAR_OBJECTS)
        .map(|number| Object {
            number,
            kind: ObjectKind::Macro,
            shown: true,
            detectable: false,
            layer: 1,
            order: 0,
            x: 0,
            y: 0,
            width: RASTER_WIDTH as u16,
            height: RASTER_HEIGHT as u16,
            origin_x: 0,
            origin_y: 0,
            cover: 0,
            hover: 0,
            pressed: 0,
            alternative: 0,
            frames: vec![0x20],
            label: String::new(),
        })
        .collect();
    assert!(object_state_bytes(objects.iter()) <= MAX_OBJECT_STATE_BYTES, "the renderer holds them");
    pages.set_objects(0x100, 0, 1, Scope::Whole, None, objects);
    let _ = pages.take(0x100, Some(0));
    u32::try_from(stream.len()).unwrap()
}

/// P11-3: small records, each followed by a wish to draw the picture,
/// with no time passing: the composing they buy is the repaint meter's
/// holding (`REPAINT_WORK_HELD`) and the one composing that
/// started last, not one at the bound for every record as before the
/// fix.
#[test]
fn composing_is_held_to_the_repaint_meter() {
    /// The small records sent.
    const ROUNDS: u8 = 40;
    let mut pages = NaplpsPages::default();
    let mut offset = dear_picture(&mut pages);
    let mut work = 0;
    for round in 0..ROUNDS {
        let small = rectangle(round, 100, 2);
        pages.read(&record(0x100, 1, offset, &small));
        offset += u32::try_from(small.len()).unwrap();
        if pages.take(0x100, Some(0)).is_some() {
            work += pages.pages.get(&(0x100, 0)).unwrap().terminal.compose_work().0;
        }
    }
    let bound = super::REPAINT_WORK_HELD + MAX_COMPOSE_WORK;
    assert!(work <= bound, "{ROUNDS} records cost {work} units of composing, over the bound of {bound}");
}

/// P11-3: a repaint the meter held back is owed, made once the time it
/// names has passed, and is of the last scene: nothing more is owed.
#[test]
fn a_repaint_held_back_is_made_when_the_meter_allows() {
    let mut pages = NaplpsPages::default();
    let mut offset = dear_picture(&mut pages);
    let mut held_back = None;
    // Enough small records to spend the meter's whole holding
    // (`REPAINT_WORK_HELD`, four composings at the bound) with no time
    // passing.
    for round in 0..40 {
        let small = rectangle(round, 100, 2);
        pages.read(&record(0x100, 1, offset, &small));
        offset += u32::try_from(small.len()).unwrap();
        if pages.take(0x100, Some(0)).is_none() {
            held_back = Some(round);
            break;
        }
    }
    assert!(held_back.is_some(), "the meter holds a repaint back");
    let owed = pages.owed_us(0x100, Some(0), 0).unwrap();
    assert!(owed > 0, "owed at a later time");
    assert!(pages.owed_us(0x100, Some(0), owed - 1).is_some(), "not a microsecond sooner");
    assert!(pages.take(0x100, Some(0)).is_none(), "nor made sooner");
    pages.tell_time(owed);
    assert!(pages.take(0x100, Some(0)).is_some(), "made at the time owed");
    assert!(!pages.pages.get(&(0x100, 0)).unwrap().changed, "the last scene is shown");
    assert_eq!(pages.owed_us(0x100, Some(0), owed), None, "nothing more is owed");
}

/// DEC-8338, row N-7 of the limits audit: the repaint meter allows the
/// composing Reef Minute (neoteletext-channel-naplpsdemo page 108) asks
/// for in its busiest seconds, measured with the standalone runner over
/// the channel's whole game (`test/runs/108.in`, 4,720 ticks, 16 December
/// 2026): 25,694,284 work units of composing in one second, sustained for
/// six seconds as the dive ends and the initials are entered (at 60
/// composings a second). Before, the meter earned 16,588,800 units a
/// second and held 151 of those composings back, halving the frame rate.
#[test]
fn reef_minutes_busiest_seconds_of_composing_are_never_held_back() {
    /// The measured peak: composing work in one second.
    const PEAK_WORK_A_SECOND: u64 = 25_694_284;
    /// How long the peak lasted, in seconds.
    const PEAK_SECONDS: u64 = 6;
    /// Composings a second: one a tick of the 60-tick clock.
    const COMPOSINGS_A_SECOND: u64 = 60;
    const MICROSECONDS_A_SECOND: u64 = 1_000_000;
    let mut meter = crate::work_meter::Meter::new(super::REPAINT_WORK_HELD, super::REPAINT_WORK_PER_SECOND);
    for composing in 0..PEAK_SECONDS * COMPOSINGS_A_SECOND {
        meter.earn_time(composing * MICROSECONDS_A_SECOND / COMPOSINGS_A_SECOND);
        assert!(meter.may_spend(), "composing {composing} is held back");
        meter.spend(PEAK_WORK_A_SECOND / COMPOSINGS_A_SECOND);
    }
}
