//! What the decoder's own handling of ReGIS terminals costs (security
//! review of 3 December 2026, P11-1 and P11-2; TODO-7599 sections 3 and
//! 4): a stream begun again from its first byte, and a sub-page drawn
//! again from its kept source, buy no fresh work allowance beyond what
//! the channel's bytes and the time passed earn.

#![allow(clippy::unwrap_used, clippy::arithmetic_side_effects, reason = "a test reports a failure by panicking, and counts what it made")]

use core::fmt::Write as _;

use neoteletext_core::types::{PageAddress, SubCode};
use neoteletext_web::records::regis::RegisRecord;
use regis::limits::{WORK_CAP, WORK_PER_BYTE};

use super::{MAX_REGIS_KEPT_BYTES, MOST_PAGE_BYTES, MOST_REGIS_PAGES, REBUILD_HELD_TERMINALS, RegisPages};

/// The stream that spends a whole `WORK_CAP` in 233 bytes: doubling
/// macrographs of shaded vectors, the ReGIS input of Appendix B.1 in
/// TODO-7599, measured there at 15,999,950 units and 94 milliseconds. At
/// the renderer's 49a3de0, whose units are weighed in time (DEC-8220),
/// it spends 49,999,980 of the 50,000,000 units in 19.9 milliseconds
/// (release build on foundintelquiet4060, 15 December 2026).
fn dear_stream() -> String {
    let mut stream = String::from("W(S1[,479])@:AP[0,0]V[799,0]V[0,0]@;");
    for (outer, inner) in ('B'..='P').zip('A'..='O') {
        let _ = write!(stream, "@:{outer}@{inner}@{inner}@{inner}@{inner}@;");
    }
    stream.push_str("@P");
    stream
}

fn record(page: u16, sub: u16, generation: u16, offset: u32, data: &[u8]) -> RegisRecord<'_> {
    RegisRecord { page: PageAddress::from_mpp(page).unwrap(), subcode: SubCode::new(sub), generation, offset, data }
}

/// The most work the decoder may let a channel's ReGIS terminals spend
/// when no time passes, for `bytes` received: the rebuild meter's whole
/// holding (one `WORK_CAP` for each sub-page kept), the one terminal
/// begun last, which may spend a whole `WORK_CAP` past it, and
/// `WORK_PER_BYTE` for each byte. Written from the renderer's figures so
/// that the test reads the same on the code before the fix.
fn bound(bytes: usize) -> u64 {
    let held = REBUILD_HELD_TERMINALS * WORK_CAP;
    held + WORK_CAP + WORK_PER_BYTE * u64::try_from(bytes).unwrap()
}

/// P11-1: a sheet that spends a whole allowance, then one-byte records
/// at offset 0 to the same sub-page, each of which began a new terminal
/// with a whole new allowance and fed it the sheet again. The work of
/// every terminal begun is bounded by what the bytes earn and the meter
/// holds, not by the number of records; before the fix it was one
/// `WORK_CAP` a record.
#[test]
fn a_stream_begun_again_buys_no_fresh_allowance() {
    /// The records at offset 0 after the first.
    const RESTARTS: usize = 8;
    let sheet = dear_stream();
    let mut pages = RegisPages::default();
    pages.read_sheet(0x100, 0, 1, 0, sheet.as_bytes());
    let mut work = 0;
    for _ in 0..=RESTARTS {
        pages.read(&record(0x100, 0, 1, 0, b";"));
        let held = pages.pages.get(&(0x100, 0)).unwrap();
        // A record not followed began no terminal; one followed began one.
        if !held.lost {
            work += held.terminal.base_work();
        }
    }
    let bound = bound(sheet.len() + RESTARTS + 1);
    assert!(work <= bound, "{} records at offset 0 cost {work} units, over the bound of {bound}", RESTARTS + 1);
}

/// P11-2: the sub-page on screen is not forgotten to make room for
/// others while others can be, so a few bytes to other sub-pages do not
/// make it drawn again from its kept source.
#[test]
fn the_sub_page_on_screen_is_not_forgotten_for_another() {
    let mut pages = RegisPages::default();
    pages.read(&record(0x100, 0, 1, 0, b"P[1,1]V[5,5]"));
    assert!(pages.take(0x100, Some(0), 0).is_some(), "on screen");
    for other in 1..=u16::try_from(MOST_REGIS_PAGES).unwrap() {
        pages.read(&record(0x200 + other, 0, 1, 0, b"P[1,1]"));
    }
    assert!(pages.has(0x100), "the sub-page on screen is kept");
    assert!(!pages.has(0x201), "one fed longest ago, not on screen, was forgotten");
    assert!(pages.kept_bytes() <= MAX_REGIS_KEPT_BYTES);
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
    let mut pages = RegisPages::default();
    for page in 0x101..=0x100 + CAROUSEL {
        pages.read(&record(page, 0, 1, 0, b"P[1,1]V[5,5]"));
    }
    for page in 0x101..=0x100 + CAROUSEL {
        assert!(pages.has(page), "{page:03X} is kept");
    }
    // The measurement behind `MAX_REGIS_KEPT_BYTES`: what one small
    // picture's sub-page holds.
    println!("one small picture's sub-page holds {} bytes; one at every bound at most {MOST_PAGE_BYTES}", pages.kept_bytes() / usize::from(CAROUSEL));
}

/// A REGIS record as the packets of a pushed message.
#[cfg(feature = "page-cache")]
fn packets(page: u16, sub: u16, data: &[u8]) -> Vec<u8> {
    let mut packets = Vec::new();
    neoteletext_web::records::regis::encode(record(page, sub, 1, 0, data), 0, 0, &mut |packet| packets.extend_from_slice(&packet.bytes)).unwrap();
    packets
}

/// P11-2, through the engine: a sub-page on screen with a dear kept
/// stream, then cycles of four one-byte-ish records to four other new
/// sub-pages, each cycle followed by a paint point. Before the fix each
/// cycle forgot the sub-page on screen and drew its whole kept stream
/// again, a whole `WORK_CAP` for a few bytes; the work is bounded by the
/// bytes received.
#[cfg(feature = "page-cache")]
#[test]
fn cycles_of_records_to_other_sub_pages_do_not_replay_the_one_on_screen() {
    /// The cycles of four records and a paint point.
    const CYCLES: u16 = 8;
    /// A paint point's period, at 60 a second, in microseconds.
    const PAINT_POINT_US: u64 = 16_667;
    let mut engine = crate::Engine::new();
    let stream = dear_stream();
    let _ = engine.feed_whole(true, true, &packets(0x100, 1, stream.as_bytes()));
    assert!(engine.take_pictures(0x100, Some(1), 0).0.is_some(), "on screen");
    let mut work = engine.regis().pages.get(&(0x100, 1)).unwrap().terminal.base_work();
    let mut received = stream.len();
    for cycle in 0..CYCLES {
        for other in 1..=4 {
            let _ = engine.feed_whole(true, true, &packets(0x200 + other, cycle, b"P[1,1]"));
            received += b"P[1,1]".len();
        }
        let held_before = engine.regis().pages.contains_key(&(0x100, 1));
        let _ = engine.take_pictures(0x100, Some(1), u64::from(cycle + 1) * PAINT_POINT_US);
        if !held_before && let Some(held) = engine.regis().pages.get(&(0x100, 1)) {
            work += held.terminal.base_work();
        }
    }
    // The time passed earns the rebuild meter at most its rate: half a
    // `WORK_CAP` a second, which the bound's spare `WORK_CAP` covers.
    let bound = bound(received);
    assert!(work <= bound, "{CYCLES} cycles cost {work} units, over the bound of {bound}");
}

/// The limits audit's R-1 (DEC-8351): the terminal that draws a script's
/// page's base is granted the renderer's `GRANTED_WORK_PER_SECOND` for
/// the ticks that pass, so a page that scrolls at every tick draws every
/// scroll for ten seconds. On its bytes alone it stopped after about 33
/// scrolls, half a second: a scroll moves every pixel of the page and its
/// eight bytes earn a few thousand units.
#[test]
fn a_script_pages_base_scrolling_every_tick_is_granted_work_by_time() {
    use regis::limits::{SCROLL_PIXEL_COST, TICKS_PER_SECOND};
    const SCROLL: &[u8] = b"S[+1,+0]";
    let ticks = u32::try_from(10 * TICKS_PER_SECOND).unwrap();
    let mut pages = RegisPages::default();
    pages.read(&record(0x100, 0, 1, 0, b";"));
    let mut offset = 1;
    let before = pages.pages.get(&(0x100, 0)).unwrap().terminal.base_work();
    for tick in 1..=ticks {
        pages.tell_time(crate::animation::due_at(tick));
        pages.grant_script(0x100, 0);
        pages.read_kept(&record(0x100, 0, 1, offset, SCROLL));
        offset += u32::try_from(SCROLL.len()).unwrap();
    }
    let held = pages.pages.get(&(0x100, 0)).unwrap();
    assert!(!held.lost, "the stream was followed");
    let scroll = u64::from(regis::SCREEN_WIDTH) * u64::from(regis::SCREEN_HEIGHT) * SCROLL_PIXEL_COST;
    let spent = held.terminal.base_work() - before;
    assert!(spent >= u64::from(ticks) * scroll, "the base drew {spent} units of {ticks} scrolls of {scroll} each");
}
