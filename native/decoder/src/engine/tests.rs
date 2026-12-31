//! The engine's tests, a child of `engine` so that they reach its views,
//! its digests and its grid.

use super::feed::MAX_LOGS_HELD;
use super::*;
use crate::{Flashing, sample};
use neoteletext_core::charset::to_unicode;
use neoteletext_core::config::Config;
#[cfg(feature = "links")]
use neoteletext_core::consts::ROWS;
use neoteletext_core::consts::{FLASH_CYCLE_US, FLASH_UNITS};
use neoteletext_core::level1::Glyph;
use neoteletext_core::types::{PageAddress, SubCode};
use neoteletext_formats::Item;
use neoteletext_formats::item::Reader;
use protocol::audio::Sound;
use protocol::subpages::{SubPageRange, SubPageRows, SubPageStep};
use std::fmt::Write as _;

/// Two pages in TTI, the engine's page file format: page 100 with a
/// coloured title, and page 101.
const TTI: &[u8] = b"PN,10000\nSC,0000\nPS,8000\nOL,0,        HEADER\nOL,1,\x1b\x41RED HEADLINES\nOL,3,\x1b\x47News of the day\n\nPN,10100\nSC,0000\nPS,8000\nOL,1,Sport results\n";

fn engine_with(tti: &[u8]) -> Engine {
    let mut engine = Engine::new();
    engine.feed(tti);
    engine.finish();
    engine
}

/// DEC-1762: the only readers built into the decoder are T42's and TTI's,
/// so nothing else that handles untrusted input is there to reach.
#[test]
fn the_decoder_reads_only_t42_and_tti() {
    use neoteletext_formats::sliced::ByteOrder;
    use neoteletext_formats::transport::TsPacketSize;
    assert!(Format::T42(T42Variant::Plain).is_compiled() && Format::Tti.is_compiled());
    let others =
        [Format::TransportStream(TsPacketSize::Standard), Format::Pes, Format::Sliced(ByteOrder::Little), Format::Ep1, Format::EditTf, Format::ScreenDump];
    assert!(others.iter().all(|format| !format.is_compiled()), "{:?}", others.map(Format::is_compiled));
}

/// The engine's REQ-INP-026 and decision 70: a page's `LG` lines reach
/// the trusted core with their level and page, and no more than are
/// held at once.
#[test]
fn a_channels_log_lines_are_taken_with_their_page() {
    let mut engine = Engine::new();
    let mut file = String::from("LG,I,Channel started\nPN,10000\nSC,0000\nPS,8000\nLG,W,Weather feed late\nOL,1,Headlines\n");
    for line in 0..MAX_LOGS_HELD {
        let _ = write!(file, "PN,2{:02}00\nLG,E,Line {line}\nOL,1,Page\n", line % 90);
    }
    engine.feed(file.as_bytes());
    engine.finish();
    let logs = engine.take_logs();
    assert_eq!(logs.len(), MAX_LOGS_HELD, "held to the bound");
    assert_eq!(logs[0], ChannelLog { level: interface_core::console::Level::Info, page: None, text: "Channel started".into() });
    assert_eq!(logs[1], ChannelLog { level: interface_core::console::Level::Warning, page: Some(0x100), text: "Weather feed late".into() });
    assert!(engine.take_logs().is_empty(), "taken once");
}

/// REQ-8058: a log line of a page that is no channel page, as a page
/// file's hexadecimal `PN` can name (page 1FF is reserved in every
/// magazine, Annex A.10), is told with no page: the trusted core's reader
/// refused the page, and the decoder ended. A channel page's keeps it.
#[test]
fn a_log_line_of_a_reserved_page_is_told_without_it() {
    let mut engine = Engine::new();
    engine.feed(b"PN,1FF00\nLG,W,Reserved\nOL,1,Page\nPN,1AF00\nLG,W,Hexadecimal\nOL,1,Page\n");
    engine.finish();
    let pages: Vec<(Option<u16>, String)> = engine.take_logs().into_iter().map(|log| (log.page, log.text)).collect();
    assert_eq!(pages, [(None, "Reserved".to_owned()), (Some(0x1AF), "Hexadecimal".to_owned())]);
}

/// DEC-7716 item 8, DEC-7792 item 8: a pushed record of a picture type
/// retired with the screens before 960 by 540 is refused, and the
/// developer console told once for each type which conversion makes it
/// current, however many such records arrive.
#[test]
fn a_retired_picture_record_is_refused_and_told_once_a_type() {
    use neoteletext_web::records::{RETIRED_TYPE_NAPLPS, RETIRED_TYPE_REGIS, write_packets};
    let mut engine = Engine::new();
    // A ReGIS record's head: page 101, sub-code 1, generation 1, offset 0.
    let body = [0x01, 0x01, 0x00, 0x01, 0x00, 0x01, 0, 0, 0, 0, b'P'];
    let mut bytes = Vec::new();
    for (record, kind) in [(1, RETIRED_TYPE_REGIS), (2, RETIRED_TYPE_NAPLPS), (3, RETIRED_TYPE_REGIS)] {
        write_packets(kind, &body, 0, record, &mut |packet| bytes.extend_from_slice(&packet.bytes)).unwrap();
    }
    engine.feed_whole(true, true, &bytes);
    let logs = engine.take_logs();
    let texts: Vec<&str> = logs.iter().map(|log| log.text.as_str()).collect();
    assert_eq!(texts.len(), 2, "one line a type: {texts:?}");
    assert!(texts[0].starts_with("a picture record of retired type 14 was refused: ") && texts[0].contains("neottx regis-convert"), "{}", texts[0]);
    assert!(texts[1].starts_with("a picture record of retired type 17 was refused: ") && texts[1].contains("neottx naplps-convert"), "{}", texts[1]);
    assert!(logs.iter().all(|log| log.level == interface_core::console::Level::Warning && log.page.is_none()));
    assert!(!engine.regis().has(0x101) && !engine.naplps().has(0x101), "nothing of either is held");
}

/// DEC-6851: a NAPLPS sub-page whose drawing stops at its renderer's
/// pixel work allowance is told to the developer console as a warning of
/// its page, after the channel's own lines.
#[test]
fn a_naplps_picture_stopped_at_its_work_allowance_is_logged() {
    use neoteletext_core::types::{PageAddress, SubCode};
    let mut engine = Engine::new();
    let mut stream = vec![0x0e];
    for _ in 0..200 {
        // POINT SET at the origin, RECTANGLE (FILLED) over the screen
        // (ANSI X3.110-1983 sections 5.3.3.1 and 5.3.3.4).
        stream.extend_from_slice(&[0x24, 0x40, 0x40, 0x40, 0x31, 0x5a, 0x7f, 0x7f]);
    }
    let record = neoteletext_web::records::regis::RegisRecord {
        page: PageAddress::from_mpp(0x100).unwrap(),
        subcode: SubCode::new(1),
        generation: 1,
        offset: 0,
        data: &stream,
    };
    engine.naplps().read(&record);
    let logs = engine.take_logs();
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert_eq!((logs[0].level, logs[0].page), (interface_core::console::Level::Warning, Some(0x100)));
    assert!(logs[0].text.starts_with("100/0001: NAPLPS: the picture stopped drawing at its pixel work allowance"), "{}", logs[0].text);
    assert!(engine.take_logs().is_empty(), "taken once");
}

/// REQ-NAV-011 and the engine's E.108: a page file whose `LN` lines
/// give its keys, and no row 24 of its own, shows the receiver's row 24
/// with each key's label, so its keys act (REQ-SEC-024); a link to
/// another service is null and its key does nothing.
#[cfg(feature = "links")]
#[test]
fn link_lines_draw_the_receivers_row_24() {
    let engine = engine_with(b"PN,10000\nSC,0000\nPS,8000\nOL,1,INDEX\nLN,R,200,Headlines\nLN,G,sport:300,Sport\nLN,I,100,\n");
    let (grid, _) = engine.grid(0x100).unwrap();
    let row: String = grid.cells[ROWS - 1]
        .iter()
        .map(|cell| match cell.glyph {
            Glyph::Char(character) => to_unicode(character).base,
            _ => ' ',
        })
        .collect();
    // The broadcast row, which the page file's encoding carries, shows
    // another service's label in white; the receiver's blanks it.
    assert!(row.contains("Headlines") && !row.contains("Sport"), "the receiver's row 24: {row:?}");
    let rendered = engine.render_at(0x100, 0).unwrap();
    assert!(rendered.links.fastext.row24, "the keys act");
    assert!(rendered.links.fastext.keys[0].is_some() && rendered.links.fastext.keys[1].is_none(), "red leads to 200; green's other service is null");
}

/// A page file's packets, and the LINKS record of `links` when it is
/// given, as one message on a live channel's connection.
#[cfg(feature = "links")]
fn pushed(tti: &[u8], links: Option<&[u8]>) -> Vec<u8> {
    let mut packets = Vec::new();
    let mut record = Vec::new();
    let mut reader = AutoReader::new(AutoConfig { format: Some(Format::Tti), encode_pages: true, ..AutoConfig::default() });
    let mut take = |item: Item<'_>| {
        if let Item::Packet { packet, .. } = item {
            packets.extend_from_slice(&packet.bytes);
        }
    };
    reader.feed(tti, &mut take);
    reader.finish(&mut take);
    let mut reader = AutoReader::new(AutoConfig { format: Some(Format::Tti), encode_pages: true, ..AutoConfig::default() });
    let mut take = |item: Item<'_>| {
        if let Item::Page(page) = item {
            neoteletext_web::records::links::encode_page(page, 0, 0, &mut |packet| record.extend_from_slice(&packet.bytes)).unwrap();
        }
    };
    reader.feed(links.unwrap_or_default(), &mut take);
    reader.finish(&mut take);
    packets.extend_from_slice(&record);
    packets
}

/// A channel's `region` gives the group of a page that names none, here
/// Greek, whose option 7 the page's header holds; a channel with none reads
/// as the receiver does (the engine's REQ-WEB-002).
#[test]
fn a_channels_region_is_the_group_of_its_pages() {
    const GREEK_GROUP: u8 = 6;
    let row = |region: Option<u8>| -> String {
        let mut engine = Engine::new();
        engine.set_region(region);
        engine.feed(b"PN,10000\nSC,0000\nPS,8380\nOL,1,abc\n");
        engine.finish();
        let (grid, _) = engine.grid(0x100).unwrap();
        grid.cells[1].iter().filter_map(|cell| if let Glyph::Char(character) = cell.glyph { Some(to_unicode(character).base) } else { None }).collect()
    };
    assert!(row(Some(GREEK_GROUP)).starts_with("\u{3B1}\u{3B2}\u{3B3}"), "{:?}", row(Some(GREEK_GROUP)));
    assert!(!row(None).contains('\u{3B1}'), "{:?}", row(None));
}

// REQ-1504: a frame whose header does not set the erase bit changes the
// rows it carries and keeps the others.
#[cfg(feature = "links")]
#[test]
fn changed_rows_keep_the_other_rows() {
    let row = |engine: &Engine, number: usize| -> String {
        let (grid, _) = engine.grid(0x100).unwrap();
        grid.cells[number]
            .iter()
            .map(|cell| match cell.glyph {
                Glyph::Char(character) => to_unicode(character).base,
                _ => ' ',
            })
            .collect::<String>()
            .trim()
            .to_owned()
    };
    let mut engine = Engine::new();
    engine.feed_whole(true, true, &pushed(b"PN,10000\nSC,0000\nPS,C000\nOL,1,FIRST\nOL,2,SECOND\n", None));
    engine.feed_whole(true, true, &pushed(b"PN,10000\nSC,0000\nPS,8000\nOL,1,CHANGED\n", None));
    assert_eq!((row(&engine, 1).as_str(), row(&engine, 2).as_str()), ("CHANGED", "SECOND"));
    engine.feed_whole(true, true, &pushed(b"PN,10000\nSC,0000\nPS,C000\nOL,1,WHOLE\n", None));
    assert_eq!((row(&engine, 1).as_str(), row(&engine, 2).as_str()), ("WHOLE", ""), "the erase bit replaces it");
}

// REQ-1558 item 2: a pushed frame stores an entry, and a changed-rows frame
// updates it to the merged page; the source, not an image, is what is kept.
#[cfg(feature = "links")]
#[test]
fn a_pushed_frame_stands_in_the_cache_and_changed_rows_merge() {
    let mut engine = Engine::new();
    assert_eq!(engine.missing(&[0x100], 0), [0x100], "nothing yet");
    engine.feed_whole(true, true, &pushed(b"PN,10000\nSC,0000\nPS,C000\nOL,1,FIRST\nOL,2,SECOND\n", None));
    assert_eq!(engine.missing(&[0x100], engine.now_us()), [] as [u16; 0]);
    engine.feed_whole(true, true, &pushed(b"PN,10000\nSC,0000\nPS,8000\nOL,1,CHANGED\n", None));
    assert_eq!(engine.cache.borrow().len(), 1, "the same entry");
    let rendered = engine.render_at(0x100, engine.now_us()).expect("drawn from it");
    assert!(!rendered.indices.is_empty(), "drawn");
    assert_eq!(engine.export().first().map(|page| page.title.as_str()), Some("CHANGED"));
}

// REQ-1558 item 4, REQ-1559 item 2: past 24 hours a tile is missing, and
// drawing it drops it; pages off screen are not named, nor pages of a
// channel that was never pushed.
#[cfg(feature = "links")]
#[test]
fn a_page_older_than_a_day_is_missing_and_not_drawn() {
    let mut engine = Engine::new();
    engine.feed_whole(true, true, &pushed(b"PN,10000\nSC,0000\nPS,8000\nOL,1,OLD\n", None));
    engine.feed_whole(true, true, &pushed(b"PN,20000\nSC,0000\nPS,8000\nOL,1,OTHER\n", None));
    let later = engine.now_us() + crate::CACHED_PAGE_LIFETIME_US + 1_000;
    assert_eq!(engine.missing(&[0x100], later), [0x100], "the page off screen is not named");
    assert!(engine.render_at(0x100, later).is_none(), "not drawn");
    assert!(!engine.cache.borrow().fresh(0x100, 0, 0), "dropped as it was about to be drawn");
    assert!(engine.cache.borrow().fresh(0x200, 0, 0), "the other, not drawn, is not");
}

// REQ-1559: a file or fetched channel's pages are the store's: never missing.
#[test]
fn a_fetched_page_is_not_missing() {
    let engine = engine_with(b"PN,10000\nSC,0000\nPS,8000\nOL,1,HELLO\n");
    assert_eq!(engine.missing(&[0x100, 0x200], u64::MAX / 2), [0x200], "only the page that never came");
}

// REQ-1558 item 7: without the feature, nothing outlives a change of what
// is on screen, so the wall fills every tile each time it is shown.
#[cfg(all(feature = "links", not(feature = "page-cache")))]
#[test]
fn without_the_feature_nothing_is_kept() {
    let mut engine = Engine::new();
    engine.feed_whole(true, true, &pushed(b"PN,10000\nSC,0000\nPS,8000\nOL,1,GONE\n", None));
    engine.screen_changed();
    assert_eq!(engine.missing(&[0x100], engine.now_us()), [0x100]);
}

// REQ-1494, DEC-1517: a frame followed by no LINKS record means no links,
// and links alone changing redraws the page.
#[cfg(feature = "links")]
#[test]
fn a_pushed_frame_with_no_links_record_drops_the_links() {
    const LINKED: &[u8] = b"PN,10000\nSC,0000\nPS,8000\nOL,1,LINKED HERE\nLT,1,0,6,200\n";
    let mut engine = Engine::new();
    engine.feed_whole(true, true, &pushed(LINKED, Some(LINKED)));
    assert_eq!(engine.render_at(0x100, 0).unwrap().links.candidates.len(), 1, "the record's text link");
    engine.take_updated();
    engine.feed_whole(true, true, &pushed(LINKED, Some(LINKED)));
    assert_eq!(engine.take_updated(), [] as [u16; 0], "the same links redraw nothing");
    engine.feed_whole(true, true, &pushed(LINKED, None));
    assert_eq!(engine.render_at(0x100, 0).unwrap().links.candidates.len(), 0, "dropped");
    assert_eq!(engine.take_updated(), [0x100], "the page draws again without them");
}

// REQ-1494: `LN` keys travel only in the LINKS record, which never
// becomes a packet X/27/0, so the keys and row 24 come from it (the
// engine's REQ-NAV-011). A page file's other service stays null.
#[cfg(feature = "links")]
#[test]
fn a_links_records_keys_act_and_draw_row_24() {
    // The frame has no keys of its own: its packets say nothing of them.
    const FRAME: &[u8] = b"PN,10000\nSC,0000\nPS,8000\nOL,1,INDEX\n";
    const KEYS: &[u8] = b"PN,10000\nSC,0000\nPS,8000\nOL,1,INDEX\nLN,R,200,Headlines\nLN,G,sport:300,Sport\nLN,I,100,\n";
    let mut engine = Engine::new();
    engine.feed_whole(true, true, &pushed(FRAME, Some(KEYS)));
    let fastext = engine.render_at(0x100, 0).unwrap().links.fastext;
    assert!(fastext.row24, "the receiver drew row 24");
    assert_eq!(fastext.keys.map(|key| key.map(|key| key.page)), [Some(0x200), None, None, None, Some(0x100)]);
    assert!(fastext.prompts[0].is_some_and(|(_, length)| length >= u8::try_from("Headlines".len()).unwrap()), "REQ-1660 item 1: where the red key's prompt is");
    assert_eq!(fastext.prompts[3], None, "the cyan key has none");
    engine.feed_whole(true, true, &pushed(FRAME, None));
    let fastext = engine.render_at(0x100, 0).unwrap().links.fastext;
    assert_eq!(fastext.keys, [None; 5], "no record, no keys");
    assert!(!fastext.row24, "and no row of the receiver's");
}

/// The engine's E.107: a page drawn over its last frame, only its
/// changed rows again, is the page drawn whole, through every flash
/// phase and a new version of the page.
#[test]
fn a_frame_drawn_over_the_last_is_the_frame_drawn_whole() {
    let mut engine = engine_with(b"PN,10000\nSC,0000\nPS,8000\nOL,1,HEADLINES\nOL,5,\x1bHFLASHING\nOL,9,\x1bA\x1bHRED FLASH\nOL,12,STEADY\n");
    let mut last = engine.render_at(0x100, 0).unwrap().indices;
    let step = FLASH_CYCLE_US / u64::from(FLASH_UNITS);
    let mut redrawn = 0_usize;
    for unit in 1..=u64::from(FLASH_UNITS) * 2 {
        let now = unit * step;
        let over = engine.render_over(0x100, now, Some(&last), Vec::new()).unwrap();
        let whole = engine.render_into(0x100, now, Vec::new()).unwrap();
        assert!(over.indices == whole.indices, "phase at {now} µs");
        redrawn += usize::from(over.indices != last);
        // `render_into` moved the tracker on to the same frame.
        last = whole.indices;
    }
    assert!(redrawn > 0, "the page flashed");
    engine.feed(b"PN,10000\nSC,0000\nPS,8000\nOL,1,HEADLINES\nOL,5,\x1bHFLASHING\nOL,12,CHANGED\n");
    engine.finish();
    let over = engine.render_over(0x100, 0, Some(&last), Vec::new()).unwrap();
    assert!(over.indices == engine.render_into(0x100, 0, Vec::new()).unwrap().indices, "a new version");
}

/// TODO-6563 item 3: a page whose one character changed is drawn over
/// its last frame as that one cell, and the frame says so: the damage is
/// the cell's dots, nothing outside it differs from the last frame, and
/// the frame is the page drawn whole. Drawn again unchanged, it says no
/// dot may differ.
#[test]
#[allow(clippy::arithmetic_side_effects, reason = "a test places a cell on the page")]
fn a_one_character_change_is_drawn_and_reported_as_its_cell() {
    use interface_core::canvas::{CELL_HEIGHT, CELL_WIDTH};
    use protocol::frame::{Bands, PageArea};
    const PAGE: &[u8] = b"PN,10000\nSC,0000\nPS,8000\nOL,1,HEADLINES\nOL,12,STEADY\n";
    // Column 5 of row 12: the "Y" becomes a "Z".
    const CHANGED: &[u8] = b"PN,10000\nSC,0000\nPS,8000\nOL,1,HEADLINES\nOL,12,STEADZ\n";
    let mut engine = engine_with(PAGE);
    let first = engine.render_at(0x100, 0).unwrap();
    assert_eq!(first.damage, Bands::whole(), "drawn over no frame: the whole page");
    let again = engine.render_over(0x100, 0, Some(&first.indices), Vec::new()).unwrap();
    assert!(again.damage.is_empty(), "nothing changed");
    assert!(again.indices.eq(&first.indices), "the frame drawn again is the same");
    engine.feed(CHANGED);
    engine.finish();
    let over = engine.render_over(0x100, 0, Some(&first.indices), Vec::new()).unwrap();
    let (width, height) = (CELL_WIDTH, CELL_HEIGHT);
    let cell = PageArea { x: 5 * width, y: 12 * height, width, height };
    assert_eq!(over.damage.areas().collect::<Vec<_>>(), [cell]);
    let page_width = usize::from(PAGE_WIDTH);
    let outside = (0..over.indices.len()).filter(|&dot| {
        let (x, y) = (dot % page_width, dot / page_width);
        !(usize::from(cell.x)..usize::from(cell.x + cell.width)).contains(&x) || !(usize::from(cell.y)..usize::from(cell.y + cell.height)).contains(&y)
    });
    assert!(outside.into_iter().all(|dot| over.indices[dot] == first.indices[dot]), "nothing outside the cell differs");
    assert!(over.indices != first.indices, "the cell was drawn again");
    assert!(over.indices == engine.render_into(0x100, 0, Vec::new()).unwrap().indices, "the page drawn whole");
}

/// TODO-8375: two characters changed in distant rows are drawn over the
/// last frame as their two cells, and the frame says those two cells may
/// differ, not the rectangle from one to the other: the rows between
/// them are neither drawn nor compared.
#[test]
#[allow(clippy::arithmetic_side_effects, reason = "a test places cells on the page")]
fn changes_in_distant_rows_are_drawn_and_reported_as_their_cells() {
    use interface_core::canvas::{CELL_HEIGHT, CELL_WIDTH};
    use protocol::frame::PageArea;
    const PAGE: &[u8] = b"PN,10000\nSC,0000\nPS,8000\nOL,2,TOP\nOL,20,FOOT\n";
    // Column 2 of row 2 and column 3 of row 20 change.
    const CHANGED: &[u8] = b"PN,10000\nSC,0000\nPS,8000\nOL,2,TOX\nOL,20,FOOX\n";
    let mut engine = engine_with(PAGE);
    let first = engine.render_at(0x100, 0).unwrap();
    engine.feed(CHANGED);
    engine.finish();
    let over = engine.render_over(0x100, 0, Some(&first.indices), Vec::new()).unwrap();
    let (width, height) = (CELL_WIDTH, CELL_HEIGHT);
    let top = PageArea { x: 2 * width, y: 2 * height, width, height };
    let foot = PageArea { x: 3 * width, y: 20 * height, width, height };
    assert_eq!(over.damage.areas().collect::<Vec<_>>(), [top, foot]);
    assert!(over.indices == engine.render_into(0x100, 0, Vec::new()).unwrap().indices, "the page drawn whole");
}

/// Decision 67, REQ-L1-010: concealed text is drawn only while
/// revealed; mix changes the page's backgrounds.
#[test]
fn reveal_and_mix_change_the_page_drawn() {
    // Row 1: a blue background (alpha blue 0x04, then new background
    // 0x1D, which takes the foreground's colour), white text (0x07),
    // concealed (0x18). Each code is written ESC and the code plus 40 in
    // TTI.
    let mut engine = engine_with(b"PN,10000\nSC,0000\nPS,8000\nOL,1,\x1bD\x1b]\x1bG\x1bXSECRET ANSWER\n");
    let hidden = engine.render_at(0x100, 0).unwrap();
    engine.set_view(View { page: 0x100, reveal: true, ..View::default() });
    let shown = engine.render_at(0x100, 0).unwrap();
    assert_ne!(hidden.indices, shown.indices, "revealed text is drawn");
    engine.set_view(View { page: 0x100, mix: true, ..View::default() });
    assert_ne!(engine.render_at(0x100, 0).unwrap().indices, hidden.indices, "mix clears the blue background");
    engine.set_view(View { page: 0x100, ..View::default() });
    assert_eq!(engine.render_at(0x100, 0).unwrap().indices, hidden.indices, "as before, the view forgotten");
    assert!(engine.views.is_empty());
}

/// REQ-NAV-005: every sub-page is kept and listed; the latest is drawn
/// unless one is chosen.
#[test]
fn sub_pages_are_listed_and_one_can_be_chosen() {
    let mut engine = engine_with(b"PN,10001\nSC,0001\nPS,8000\nOL,1,FIRST\n\nPN,10002\nSC,0002\nPS,8000\nOL,1,SECOND\n");
    let latest = engine.render_at(0x100, 0).unwrap();
    let step = |shown, place, other| SubPageStep { count: 2, shown, place: Some(place), previous: Some(other), next: Some(other) };
    assert_eq!(latest.subpages, step(2, 1, 1), "the latest received is drawn, the first either side of it");
    engine.set_view(View { page: 0x100, subpage: Some(1), ..View::default() });
    let first = engine.render_at(0x100, 0).unwrap();
    assert_eq!(first.subpages, step(1, 0, 2));
    assert_ne!(first.indices, latest.indices);
    engine.set_view(View { page: 0x100, subpage: Some(9), ..View::default() });
    assert_eq!(engine.render_at(0x100, 0).unwrap().subpages.shown, 2, "one not stored: the latest");
}

/// REQ-328 (the engine's REQ-NUM-030): the page open is the decoder's
/// requested page, so a store filled by other pages never evicts it, and
/// closing it lets it go. On the code before, the decoder was never told,
/// and the page open was the first evicted.
#[test]
fn the_page_open_is_never_evicted() {
    /// A store of four pages, filled past by those after the one open.
    const STORE: usize = 4;
    let page = |number: u16| format!("PN,{number:03X}00\nSC,0000\nPS,8000\nOL,1,PAGE {number:03X}\n\n").into_bytes();
    let mut engine = Engine::with_store(STORE);
    engine.feed(&page(0x100));
    engine.open_page(Some(0x100));
    for number in 0x101..0x101 + u16::try_from(STORE * 2).unwrap() {
        engine.feed(&page(number));
    }
    engine.finish();
    assert!(engine.render_at(0x100, 0).is_some(), "the page open is kept");
    assert!(engine.render_at(0x101, 0).is_none(), "another as old is not");
    engine.open_page(None);
    engine.feed(&page(0x200));
    engine.finish();
    assert!(engine.render_at(0x100, 0).is_none(), "closed, it goes as any page");
}

/// Decision 119 (the engine's REQ-NUM-020 and REQ-NUM-030): a page of
/// more sub-pages than the 64 the browser once listed is counted, stepped
/// and listed by range in full, and row 0 shows a place of three digits
/// as the engine's viewer does, "100/201".
/// TODO-8317: row 0 names a chosen sub-page by its place in the channel's
/// list when the trusted core gave it: holding only the second and third
/// of a page's three sub-pages, the third read "P852/02" by the store's
/// count; it reads "P852/03". Without a place it is counted as before.
#[test]
fn row_0_names_the_place_in_the_channels_list_when_given() {
    let tti = "PN,85202\nSC,0002\nPS,8000\nOL,1,Two\n\nPN,85203\nSC,0003\nPS,8000\nOL,1,Three\n\n";
    let mut engine = Engine::with_store(8);
    engine.feed(tti.as_bytes());
    engine.finish();
    let status = |engine: &Engine| -> String {
        let (grid, _) = engine.grid(0x852).unwrap();
        grid.cells[0].iter().take(7).map(|cell| if let Glyph::Char(character) = cell.glyph { to_unicode(character).base } else { ' ' }).collect()
    };
    engine.set_view(View { page: 0x852, subpage: Some(3), ..View::default() });
    assert_eq!(status(&engine), "P852/02", "no list: its place among those held");
    engine.set_view(View { page: 0x852, subpage: Some(3), place: Some(3), ..View::default() });
    assert_eq!(status(&engine), "P852/03", "its place in the channel's list");
}

#[test]
fn every_sub_page_of_a_page_is_counted_stepped_and_listed() {
    use neoteletext_core::limits::sub_code_of;
    const COUNT: u16 = 300;
    let mut tti = String::new();
    for place in 1..=COUNT {
        let subcode = sub_code_of(place, COUNT).unwrap();
        let _ = write!(tti, "PN,100{:02}\nSC,{subcode:04X}\nPS,8000\nOL,1,Story {place}\n\n", place % 100);
    }
    let mut engine = Engine::with_store(usize::from(COUNT) * 2);
    engine.feed(tti.as_bytes());
    engine.finish();
    assert_eq!(engine.subpage_changes(&[0x100]), [(0x100, COUNT)]);
    let chosen = sub_code_of(201, COUNT).unwrap();
    engine.set_view(View { page: 0x100, subpage: Some(chosen), ..View::default() });
    let drawn = engine.render_at(0x100, 0).unwrap().subpages;
    let expected = SubPageStep {
        count: COUNT,
        shown: chosen,
        place: Some(200),
        previous: Some(sub_code_of(200, COUNT).unwrap()),
        next: Some(sub_code_of(202, COUNT).unwrap()),
    };
    assert_eq!(drawn, expected);
    let (grid, _) = engine.grid(0x100).unwrap();
    let status: String =
        grid.cells[0].iter().take(7).map(|cell| if let Glyph::Char(character) = cell.glyph { to_unicode(character).base } else { ' ' }).collect();
    assert_eq!(status, "100/201", "a place of three digits gives up the P");
    let last = sub_code_of(COUNT, COUNT).unwrap();
    engine.set_view(View { page: 0x100, subpage: Some(last), ..View::default() });
    assert_eq!(engine.render_at(0x100, 0).unwrap().subpages.next, Some(sub_code_of(1, COUNT).unwrap()), "round from the last to the first");
    let rows = engine.subpage_rows(0x100, SubPageRange { first: COUNT - 2, count: 64 });
    assert_eq!(rows.first, COUNT - 2);
    assert_eq!(rows.rows, [(sub_code_of(COUNT - 1, COUNT).unwrap(), format!("Story {}", COUNT - 1)), (last, format!("Story {COUNT}"))]);
}

/// REQ-NAV-006: a held page keeps the version it showed until let go.
#[test]
fn a_held_page_keeps_its_version() {
    let mut engine = engine_with(b"PN,10000\nSC,0000\nPS,8000\nOL,1,MORNING\n");
    let morning = engine.render_at(0x100, 0).unwrap();
    engine.set_view(View { page: 0x100, hold: true, ..View::default() });
    engine.feed_whole(false, true, b"PN,10000\nSC,0000\nPS,8000\nOL,1,EVENING\n");
    assert_eq!(engine.render_at(0x100, 0).unwrap().indices, morning.indices, "held");
    engine.set_view(View { page: 0x100, ..View::default() });
    assert_ne!(engine.render_at(0x100, 0).unwrap().indices, morning.indices, "let go, the new version");
}

/// REQ-NAV-003 and REQ-SEC-024: a TTI page's FL line becomes its
/// coloured keys and Index, which act only while row 24 is drawn.
#[cfg(feature = "links")]
#[test]
fn fastext_comes_from_the_link_line_and_needs_row_24() {
    let with_row = engine_with(b"PN,10000\nSC,0000\nPS,8000\nOL,1,INDEX\nOL,24,\x1bAnews \x1bBsport \x1bFtv\nFL,200,300,8ff,400,8ff,101\n");
    let fastext = with_row.render_at(0x100, 0).unwrap().links.fastext;
    let page = |fastext: &protocol::links::Fastext, key: usize| fastext.keys[key].map(|target| target.page);
    assert_eq!([0, 1, 2, 3, 4].map(|key| page(&fastext, key)), [Some(0x200), Some(0x300), None, Some(0x400), Some(0x101)]);
    assert!(fastext.row24);
    let without_row = engine_with(b"PN,10000\nSC,0000\nPS,8000\nOL,1,INDEX\nFL,200,300,8ff,400,8ff,101\n");
    assert!(!without_row.render_at(0x100, 0).unwrap().links.fastext.row24, "no row 24: the keys do nothing");
}

/// REQ-SEC-024, DEC-2115: a coloured key follows its link only while the
/// engine's `Grid::prompts_shown` says row 24 shows its prompt whole; a key
/// whose colour the row does not use has no link, and Index shows no
/// prompt, so it keeps its own. The engine's own tests hold every way a
/// prompt is hidden; these hold that the keys follow its verdict. On the
/// code before, any glyph in row 24 kept every key live.
#[cfg(feature = "links")]
#[test]
fn a_key_needs_its_own_prompt_shown_whole() {
    let keys = |row: &[u8]| {
        let page = [&b"PN,10000\nSC,0000\nPS,8000\nOL,1,INDEX\nOL,24,"[..], row, b"\nFL,200,300,8ff,400,8ff,101\n"].concat();
        let fastext = engine_with(&page).render_at(0x100, 0).unwrap().links.fastext;
        [0, 1, 3, 4].map(|key| fastext.keys[key].is_some())
    };
    assert_eq!(keys(b"\x1bAnews \x1bBsport \x1bFtv"), [true, true, true, true], "each shown");
    assert_eq!(keys(b"\x1bAnews"), [true, false, false, true], "red alone");
    assert_eq!(keys(b"plain text"), [false, false, false, true], "in no key's colour");
    assert_eq!(keys(b"\x1bA\x1bXnews \x1bBsport"), [false, true, false, true], "concealed");
}

/// REQ-SEC-024: a coloured `LN` link with no label shows nothing, so its key
/// has no link. On the code before, it stayed live.
#[cfg(feature = "links")]
#[test]
fn a_link_with_an_empty_label_has_no_key() {
    let fastext = engine_with(b"PN,10000\nSC,0000\nPS,8000\nOL,1,INDEX\nLN,R,200,Shown\nLN,G,300,\n").render_at(0x100, 0).unwrap().links.fastext;
    assert_eq!(fastext.keys[0].map(|target| target.page), Some(0x200));
    assert_eq!(fastext.keys[1], None);
}

#[test]
fn pages_arrive_with_titles_and_render_in_teletext_colours() {
    let mut engine = Engine::new();
    let mut arrived = engine.feed(TTI);
    arrived.extend(engine.finish());
    assert_eq!(arrived, [(0x100, "RED HEADLINES".to_owned()), (0x101, "Sport results".to_owned())]);
    let page = engine.render(0x100).unwrap();
    assert_eq!(page.indices.len(), PAGE_DOTS);
    assert!(page.palette.len() <= protocol::decoder::MAX_COLOURS);
    assert!(page.indices.iter().all(|&index| usize::from(index) < page.palette.len()));
    // Some dot of row 1 is drawn in red: alpha-red is code 0x01 (Table 26).
    let row_one = &page.indices[usize::from(PAGE_WIDTH) * 20..usize::from(PAGE_WIDTH) * 40];
    assert!(row_one.iter().any(|&index| page.palette[usize::from(index)] == [0xFF, 0, 0]), "no red in row 1");
    assert!(engine.render(0x102).is_none(), "a page never received");
}

/// REQ-739, decision 60: the Colour Map of EN 300 706 clause 12.4 reaches the
/// frame. Page 100's X/28/0 (Table 4) redefines CLUTs 2 and 3 and sets
/// Colour Table Re-mapping 5, so the Level 1 foreground colours come
/// from CLUT 2; page 101's X/28/4 (Table 10, Level 3.5) redefines CLUTs
/// 0 and 1, but never CLUT 1 entry 0, which stays transparent.
#[test]
fn a_page_redefines_its_colour_map() {
    use neoteletext_core::ecc::with_odd_parity;
    use neoteletext_core::packet::{PageFormat, encode};
    use neoteletext_core::types::{ControlBits, DefaultColourFields, Designations, PageAddress, PresentationFields, Rgb12, SubCode};

    const ALPHA_RED: u8 = 0x01;
    const REMAPPING_FOREGROUND_CLUT_2: u8 = 5;
    const CLUT_2_RED: usize = 2 * 8 + 1;
    const TRANSPARENT: usize = 8;
    let words = |green: u8| core::array::from_fn(|entry| Rgb12::new(u8::try_from(entry).unwrap(), green, 0xF));
    let fields = |remapping: u8, green: u8| PresentationFields {
        designations: Some(Designations { default: 0, second: 0x7F }),
        colours: Some(DefaultColourFields { screen: 0, row: 0, black_background_substitution: false, remapping }),
        colour_words: Some(words(green)),
        ..PresentationFields::default()
    };
    let page = |mpp: u16, designation: u8, fields: &PresentationFields| {
        let address = PageAddress::from_mpp(mpp).unwrap();
        let mut text = [with_odd_parity(b' '); 40];
        for (slot, &code) in text.iter_mut().zip([ALPHA_RED, b'R', b'E', b'D'].iter()) {
            *slot = with_odd_parity(code);
        }
        [
            encode::header(address.magazine, address.page, SubCode::new(0), ControlBits(0), &[with_odd_parity(b' '); 32]).unwrap(),
            encode::page_enhancement(address.magazine, designation, PageFormat { function: 0, coding: 0 }, fields),
            encode::row(address.magazine, 1, &text),
        ]
    };
    let packets: Vec<u8> =
        page(0x100, 0, &fields(REMAPPING_FOREGROUND_CLUT_2, 3)).into_iter().chain(page(0x101, 4, &fields(0, 9))).flat_map(|packet| packet.bytes).collect();
    let mut engine = Engine::new();
    engine.feed(&packets);
    engine.finish();
    let row_one = |page: &Rendered| page.indices[usize::from(PAGE_WIDTH) * 20..usize::from(PAGE_WIDTH) * 40].to_vec();
    let scaled = |colour: Rgb12| [colour.red() * 17, colour.green() * 17, colour.blue() * 17];

    let remapped = engine.render(0x100).unwrap();
    assert_eq!(remapped.palette.len(), neoteletext_core::consts::RESOLVED_COLOURS);
    assert_eq!(remapped.palette[CLUT_2_RED], scaled(Rgb12::new(1, 3, 0xF)), "CLUT 2 entry 1 as X/28/0 sent it");
    assert!(row_one(&remapped).contains(&u8::try_from(CLUT_2_RED).unwrap()), "red drawn from CLUT 2");
    assert_eq!(remapped.palette[1], [0xFF, 0, 0], "CLUT 0 is fixed below Level 3.5's X/28/4");

    let redefined = engine.render(0x101).unwrap();
    assert_eq!(redefined.palette[1], scaled(Rgb12::new(1, 9, 0xF)), "CLUT 0 entry 1 as X/28/4 sent it");
    assert!(row_one(&redefined).contains(&1), "red is CLUT 0 entry 1, redefined");
    assert_eq!(redefined.palette[TRANSPARENT], [0, 0, 0], "CLUT 1 entry 0 stays transparent, shown as the picture behind");
    // The engine's DEC-2464: after the Colour Map come the receiver's own
    // eight colours, Table 30's CLUT 0, whatever X/28/4 made of the page's,
    // so the status area and a receiver-drawn row 24 keep their colours.
    let receiver = usize::from(neoteletext_core::consts::RECEIVER_COLOUR_BASE);
    for page in [&remapped, &redefined] {
        assert_eq!(page.palette.len(), neoteletext_core::consts::RESOLVED_COLOURS);
        assert_eq!(
            page.palette[receiver..],
            neoteletext_image::palette::CLUT0.map(|colour| [colour.r, colour.g, colour.b]),
            "the receiver's colours are Table 30's CLUT 0"
        );
    }
}

/// A page in TTI whose X/26 is a Full Screen Colour triplet of `colour`, as
/// a channel on the component library writes it: address 41 (EN 300 706
/// Annex A.5 NOTE 1), mode 00000 and the Colour Map entry as data (Table
/// 28), then Termination Markers (Annex A.3). A packed line's characters
/// hold six bits each, low first, after the designation code.
fn screen_colour_page(colour: u32) -> Vec<u8> {
    const PACKED: u32 = 0x40;
    const SIX_BITS: u32 = 0x3F;
    const TRIPLETS: usize = 13;
    const FULL_SCREEN_COLOUR: u32 = 41;
    const TERMINATION: u32 = 63 | (0x1F << 6);
    let character = |bits: u32| char::from_u32(PACKED | (bits & SIX_BITS)).unwrap();
    let mut file = String::from("PN,10000\nSC,0000\nPS,8000\nOL,1,Page\nOL,26,");
    file.push(character(0));
    for at in 0..TRIPLETS {
        let triplet = if at == 0 { FULL_SCREEN_COLOUR | (colour << 11) } else { TERMINATION };
        for shift in [0, 6, 12] {
            file.push(character(triplet >> shift));
        }
    }
    file.push('\n');
    file.into_bytes()
}

/// REQ-740, REQ-276: the colour a page's Full Screen Colour triplet names is
/// the screen colour of its frame, any of the Colour Map's entries; a page
/// with none has the default, Colour Map entry 0 (Annex A.5).
#[test]
fn a_pages_full_screen_colour_is_its_frames_screen_colour() {
    for colour in [1, 4, 13, 31] {
        let engine = engine_with(&screen_colour_page(colour));
        assert_eq!(u32::from(engine.render(0x100).unwrap().screen), colour);
    }
    assert_eq!(engine_with(TTI).render(0x100).unwrap().screen, 0, "no triplet: Colour Map entry 0");
}

/// A later version of the page, without the erase bit, brings a new colour:
/// what a channel's change does on a live connection, where the server
/// sends the header, the changed X/26 and the changed rows (REQ-1504).
#[test]
fn a_later_version_of_a_page_changes_its_screen_colour() {
    let mut engine = Engine::new();
    engine.feed_whole(false, true, &screen_colour_page(4));
    assert_eq!(engine.render(0x100).unwrap().screen, 4);
    engine.feed_whole(false, true, &screen_colour_page(5));
    assert_eq!(engine.render(0x100).unwrap().screen, 5);
}

#[test]
fn mosaics_are_not_taken_for_a_title() {
    // Row 1 is graphics (mosaic green, 0x12): its lower-case letters and
    // punctuation are mosaic blocks, not text. Capitals would still be
    // text there, by the blast-through rule of EN 300 706 Table 26.
    let mut engine = Engine::new();
    engine.feed(b"PN,10000\nSC,0000\nPS,8000\nOL,1,\x1bRppp ppp ,,|,,|\nOL,2,Front page\n");
    assert_eq!(engine.finish(), [(0x100, "Front page".to_owned())]);
}

#[test]
fn a_picture_row_with_capitals_is_not_a_title() {
    // Row 1 is mostly mosaics with a few blast-through capitals.
    let mut engine = Engine::new();
    engine.feed(b"PN,10000\nSC,0000\nPS,8000\nOL,1,\x1bR,,|,,|E,,|C,,|,,|\nOL,2,Front page\n");
    assert_eq!(engine.finish(), [(0x100, "Front page".to_owned())]);
}

#[test]
fn a_new_version_of_a_page_is_reported_as_updated() {
    let mut engine = Engine::new();
    engine.feed(TTI);
    engine.finish();
    assert_eq!(engine.take_updated(), [] as [u16; 0]);
    // The same page again, unchanged: no update.
    engine.feed(b"PN,10100\nSC,0000\nPS,8000\nOL,1,Sport results\n\n");
    engine.finish();
    assert_eq!(engine.take_updated(), [] as [u16; 0]);
    // A changed version: an update, and not a new arrival.
    let arrived = engine.feed(b"PN,10100\nSC,0000\nPS,8000\nOL,1,Sport results: 2-1\n\n");
    assert!(arrived.is_empty() && engine.finish().is_empty());
    assert_eq!(engine.take_updated(), [0x101]);
}

/// A constant-rate 16 kbit/s Opus packet is 40 bytes (decision E.124).
pub(crate) const OPUS_PACKET: u16 = 40;
/// Samples of one 20 ms Opus frame at 48 kHz.
pub(crate) const OPUS_FRAME_SAMPLES: usize = 960;

/// `count` CELT-only full-band 20 ms Opus frames (RFC 6716 configuration
/// 31) from a seed: no recording is kept in the repository.
pub(crate) fn opus_frames(count: usize) -> Vec<u8> {
    const CELT_FULL_BAND_20_MS: u8 = 31 << 3;
    let mut state: u32 = 9;
    (0..count)
        .flat_map(|_| {
            let mut packet = vec![CELT_FULL_BAND_20_MS];
            packet.extend((1..OPUS_PACKET).map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state.to_le_bytes()[0]
            }));
            packet
        })
        .collect()
}

/// The audio packets of a 9 000-sample Opus sound that plays on `page`,
/// channel 1, written by the engine's encoder: the codec the desktop
/// builds decode (the engine's decision E.131).
fn sound_stream(page: u16) -> Vec<u8> {
    use neoteletext_audio::encode::{Command, Sound, packets};
    let sound = Sound::opus(5, 1, OPUS_PACKET, &opus_frames(10), 9_000).unwrap();
    let mut records = vec![sound.object_record().unwrap()];
    records.extend(sound.data_records());
    let play =
        Command { channel: 1, sequence: 1, operation: 1, handle: 5, generation: 1, gain: 70, fade_ms: 20, flags: 0, duck: 0, page: Some(page), music: None };
    records.push(play.record());
    packets(0, 0, &records).0.iter().flat_map(|packet| packet.bytes).collect()
}

#[test]
fn a_page_sound_is_sent_when_its_page_is_opened() {
    let mut engine = Engine::new();
    assert_eq!(engine.feed(&sound_stream(0x100)), [] as [(u16, String); 0], "audio packets are not pages");
    engine.finish();
    assert_eq!(engine.take_sounds(), [] as [Audio; 0], "nothing before the page is open");
    engine.open_page(Some(0x100));
    let sounds = engine.take_sounds();
    let sound = Sound { handle: 5, generation: 1 };
    assert_eq!(sounds.first(), Some(&Audio::Define { sound, rate_hz: 48_000, samples: 9_000 }));
    let samples: usize = sounds.iter().map(|audio| if let Audio::Samples { pcm, .. } = audio { pcm.len() } else { 0 }).sum();
    assert_eq!(samples, 9_000);
    assert!(matches!(sounds.last(), Some(Audio::Start { channel: 1, gain: 70, fade_ms: 20, .. })));
    // Leaving the page fades it out.
    engine.open_page(Some(0x101));
    assert_eq!(engine.take_sounds(), [Audio::Stop { channel: 1, fade_ms: 5, at: 0 }]);
}

#[test]
fn a_live_sound_streams_and_fades_two_seconds_after_its_last_block() {
    use neoteletext_audio::encode::{Command, Sound as Writer, packets};
    let live = Writer::live(6, 1, neoteletext_audio::Codec::Opus, 48_000, OPUS_PACKET).unwrap();
    let play = Command { channel: 0, sequence: 1, operation: 1, handle: 6, generation: 1, gain: 50, fade_ms: 0, flags: 0, duck: 0, page: None, music: None };
    let mut records = vec![live.object_record().unwrap(), play.record()];
    let frames = opus_frames(4);
    for (index, frame) in (0_u16..).zip(frames.chunks(usize::from(OPUS_PACKET))) {
        records.extend(live.packet_records(index, frame).unwrap());
    }
    let bytes: Vec<u8> = packets(0, 0, &records).0.iter().flat_map(|packet| packet.bytes).collect();
    let mut engine = Engine::new();
    engine.tick_audio(1_000);
    engine.feed(&bytes);
    engine.finish();
    let sounds = engine.take_sounds();
    let sound = Sound { handle: 6, generation: 1 };
    assert_eq!(sounds.first(), Some(&Audio::Stream { channel: 0, sound, rate_hz: 48_000 }), "{sounds:?}");
    assert!(sounds.iter().any(|audio| matches!(audio, Audio::Start { channel: 0, .. })));
    assert!(sounds.iter().any(|audio| matches!(audio, Audio::StreamSamples { pcm, .. } if pcm.len() == OPUS_FRAME_SAMPLES)));
    engine.tick_audio(2_999);
    assert_eq!(engine.take_sounds(), [] as [Audio; 0]);
    engine.tick_audio(3_000);
    assert_eq!(engine.take_sounds(), [Audio::Stop { channel: 0, fade_ms: neoteletext_audio::LIVE_STALL_FADE_MS, at: 0 }, Audio::Forget(sound)]);
}

/// The engine's decision E.131 and the owner's instruction of 28 October
/// 2026: PCM16 is compiled out of the desktop builds, so a PCM16 sound is
/// not decoded and nothing of it reaches the sound helper; it is kept in
/// the engine for microcontroller ports. (IMA ADPCM is compiled out too,
/// but these tests write sounds with the engine's encoder, which brings
/// IMA ADPCM's decoder with it; `scripts/check.sh` proves the shipped
/// programs are built without either.)
#[test]
fn a_pcm16_sound_is_not_decoded_in_a_desktop_build() {
    use neoteletext_audio::encode::{Command, Sound as Writer, packets};
    let pcm: Vec<i16> = (0..2000).map(|n| i16::try_from(n % 64).unwrap().saturating_mul(100)).collect();
    let sound = Writer::new(5, 1, neoteletext_audio::Codec::Pcm16, 8_000, 1000, &pcm).unwrap();
    let mut records = vec![sound.object_record().unwrap()];
    records.extend(sound.data_records());
    let play = Command { channel: 1, sequence: 1, operation: 1, handle: 5, generation: 1, gain: 70, fade_ms: 20, flags: 0, duck: 0, page: None, music: None };
    records.push(play.record());
    let mut engine = Engine::new();
    engine.feed(&packets(0, 0, &records).0.iter().flat_map(|packet| packet.bytes).collect::<Vec<u8>>());
    engine.finish();
    let sounds = engine.take_sounds();
    assert!(!sounds.iter().any(|audio| matches!(audio, Audio::Define { .. } | Audio::Samples { .. } | Audio::Start { .. })), "{sounds:?}");
}

/// REQ-6415 and the engine's INT-33 to INT-37: a stored synth6581 sound
/// (the engine's codec 12, MIDI-107), whose blocks are event lists (MIDI-39
/// to MIDI-42), is rendered by the engine's own chip in the decoder process
/// as it plays, and given to the sound helper as a stream on the audio
/// channel that plays it, at 48 kHz: begun, its blocks in order, then
/// ended; never defined whole.
#[test]
fn a_stored_synth6581_sound_streams_in_order_and_ends() {
    use neoteletext_audio::encode::{Command, Sound as Writer, packets};
    use neoteletext_audio_instruments::midi::status;
    use neoteletext_audio_instruments::synth6581::interface::{FULL_UPDATE_IDS, Patch, pack_patch};
    /// The samples of a 20 ms block.
    const BLOCK: usize = 960;
    // A full register update at time 0 (S6581-45): voice 1 a gated
    // sawtooth near 440 Hz on the PAL clock, its sustain at the peak, at
    // full volume.
    let mut values = [0_u8; FULL_UPDATE_IDS];
    values[0] = 0x45;
    values[1] = 0x1D;
    values[5] = 0xF0;
    values[21] = 0x0F;
    values[22] = 0x21;
    let packed = pack_patch(&Patch { values });
    // The event at time 0: a system exclusive message, its length, then its
    // bytes after the status (MIDI-42).
    let mut first = vec![0, status::SYSTEM_EXCLUSIVE, u8::try_from(packed.len() - 1).unwrap()];
    first.extend_from_slice(&packed[1..]);
    let blocks = vec![first, Vec::new(), Vec::new()];
    let stored = Writer::events(9, 1, neoteletext_audio::Codec::synth6581, &blocks).unwrap();
    let play = Command { channel: 0, sequence: 1, operation: 1, handle: 9, generation: 1, gain: 100, fade_ms: 0, flags: 0, duck: 0, page: None, music: None };
    let mut records = vec![stored.object_record().unwrap()];
    records.extend(stored.data_records());
    records.push(play.record());
    let mut engine = Engine::new();
    engine.feed(&packets(0, 0, &records).0.iter().flat_map(|packet| packet.bytes).collect::<Vec<u8>>());
    engine.finish();
    let sounds = engine.take_sounds();
    let sound = Sound { handle: 9, generation: 1 };
    assert_eq!(sounds.first(), Some(&Audio::Stream { channel: 0, sound, rate_hz: 48_000 }), "{sounds:?}");
    assert!(!sounds.iter().any(|audio| matches!(audio, Audio::Define { .. } | Audio::Samples { .. })), "never defined whole");
    let pcm: Vec<i16> = sounds
        .iter()
        .flat_map(|audio| {
            if let Audio::StreamSamples { channel: 0, sound: streamed, pcm } = audio {
                assert_eq!(*streamed, sound);
                pcm.clone()
            } else {
                Vec::new()
            }
        })
        .collect();
    assert_eq!(pcm.len(), 3 * BLOCK, "every block, once");
    assert!(pcm.iter().any(|sample| sample.unsigned_abs() > 500), "the chip sounds");
    assert!(sounds.iter().any(|audio| matches!(audio, Audio::Start { channel: 0, .. })), "{sounds:?}");
    // In order: begun, then started and given its samples, then ended.
    let last_samples = sounds.iter().rposition(|audio| matches!(audio, Audio::StreamSamples { .. })).unwrap();
    assert_eq!(sounds.last(), Some(&Audio::EndStream { channel: 0, sound }), "{:?}", sounds.last());
    assert_eq!(last_samples, sounds.len() - 2, "the stream ends after its last samples");
}

/// REQ-6415 and the engine's DEC-7154: a stored synth303 sound (codec 20)
/// naming a bank for family 20 is rendered by the engine's synth303 in
/// the decoder process as it plays, and given to the sound helper as a
/// stream, as every other family's is; a decoder built without the
/// feature `synth303` ignores the codec and streams nothing.
#[test]
fn a_stored_synth303_sound_streams_from_its_bank() {
    use neoteletext_audio::encode::{Command, Sound as Writer, packets};
    use neoteletext_audio_instruments::midi::status;
    use neoteletext_audio_instruments::synth303::Patch;
    /// The bank's handle, the sound's, and the key: A2, 110 Hz (S303-5), struck accented (S303-3).
    const BANK: u8 = 2;
    const SOUND: u8 = 3;
    const KEY: u8 = 45;
    const ACCENTED: u8 = 127;
    let bank = Writer::bank(BANK, 1, neoteletext_audio::Codec::synth303, &Patch::DEFAULT.to_bytes()).unwrap();
    let blocks = vec![vec![0, status::NOTE_ON, KEY, ACCENTED], Vec::new(), Vec::new()];
    let mut stored = Writer::events(SOUND, 1, neoteletext_audio::Codec::synth303, &blocks).unwrap();
    stored.banks = vec![BANK];
    let play =
        Command { channel: 1, sequence: 1, operation: 1, handle: SOUND, generation: 1, gain: 100, fade_ms: 0, flags: 0, duck: 0, page: None, music: None };
    let mut records = vec![bank.object_record().unwrap()];
    records.extend(bank.data_records());
    records.push(stored.object_record().unwrap());
    records.extend(stored.data_records());
    records.push(play.record());
    let mut engine = Engine::new();
    engine.feed(&packets(0, 0, &records).0.iter().flat_map(|packet| packet.bytes).collect::<Vec<u8>>());
    engine.finish();
    let sounds = engine.take_sounds();
    let sound = Sound { handle: SOUND, generation: 1 };
    assert_eq!(sounds.first(), Some(&Audio::Stream { channel: 1, sound, rate_hz: 48_000 }), "{sounds:?}");
    let pcm: Vec<i16> =
        sounds.iter().flat_map(|audio| if let Audio::StreamSamples { channel: 1, pcm, .. } = audio { pcm.clone() } else { Vec::new() }).collect();
    assert!(pcm.iter().any(|sample| sample.unsigned_abs() > 500), "synth303 sounds");
    assert_eq!(sounds.last(), Some(&Audio::EndStream { channel: 1, sound }), "{:?}", sounds.last());
}

/// REQ-6415 and the engine's DEC-7774: a stored synth808 sound (codec 21)
/// naming a bank for family 21 is rendered by the engine's synth808 in
/// the decoder process as it plays, and given to the sound helper as a
/// stream, as every other family's is; a decoder built without the
/// feature `synth808` ignores the codec and streams nothing.
#[test]
fn a_stored_synth808_sound_streams_from_its_bank() {
    use neoteletext_audio::encode::{Command, Sound as Writer, packets};
    use neoteletext_audio_instruments::midi::status;
    /// The bank's handle, the sound's, and the key: the acoustic snare of
    /// the General MIDI percussion map (the engine's `synth808::patch::drum_of_key`), struck accented.
    const BANK: u8 = 2;
    const SOUND: u8 = 3;
    const SNARE: u8 = 38;
    const ACCENTED: u8 = 127;
    let bank = Writer::bank(BANK, 1, neoteletext_audio::Codec::synth808, &neoteletext_audio_instruments::synth808::patch::DEFAULT_BYTES).unwrap();
    let blocks = vec![vec![0, status::NOTE_ON, SNARE, ACCENTED], Vec::new(), Vec::new()];
    let mut stored = Writer::events(SOUND, 1, neoteletext_audio::Codec::synth808, &blocks).unwrap();
    stored.banks = vec![BANK];
    let play =
        Command { channel: 1, sequence: 1, operation: 1, handle: SOUND, generation: 1, gain: 100, fade_ms: 0, flags: 0, duck: 0, page: None, music: None };
    let mut records = vec![bank.object_record().unwrap()];
    records.extend(bank.data_records());
    records.push(stored.object_record().unwrap());
    records.extend(stored.data_records());
    records.push(play.record());
    let mut engine = Engine::new();
    engine.feed(&packets(0, 0, &records).0.iter().flat_map(|packet| packet.bytes).collect::<Vec<u8>>());
    engine.finish();
    let sounds = engine.take_sounds();
    let sound = Sound { handle: SOUND, generation: 1 };
    assert_eq!(sounds.first(), Some(&Audio::Stream { channel: 1, sound, rate_hz: 48_000 }), "{sounds:?}");
    let pcm: Vec<i16> =
        sounds.iter().flat_map(|audio| if let Audio::StreamSamples { channel: 1, pcm, .. } = audio { pcm.clone() } else { Vec::new() }).collect();
    assert!(pcm.iter().any(|sample| sample.unsigned_abs() > 500), "synth808 sounds");
    assert_eq!(sounds.last(), Some(&Audio::EndStream { channel: 1, sound }), "{:?}", sounds.last());
}

/// Decision 114: an Opus sound (the engine's codec 2, decision E.124) is
/// decoded in the decoder process and given to the sound helper as samples
/// at 48 kHz, stored and live alike.
#[test]
fn opus_sounds_are_decoded_into_samples_for_the_sound_helper() {
    use neoteletext_audio::encode::{Command, Sound as Writer, packets};
    const PACKET: u16 = OPUS_PACKET;
    let made = opus_frames(10);
    let stored = Writer::opus(7, 1, PACKET, &made, 9_000).unwrap();
    let play = Command { channel: 2, sequence: 1, operation: 1, handle: 7, generation: 1, gain: 90, fade_ms: 0, flags: 0, duck: 0, page: None, music: None };
    let mut records = vec![stored.object_record().unwrap()];
    records.extend(stored.data_records());
    records.push(play.record());
    let mut engine = Engine::new();
    engine.feed(&packets(0, 0, &records).0.iter().flat_map(|packet| packet.bytes).collect::<Vec<u8>>());
    engine.finish();
    let sounds = engine.take_sounds();
    let sound = Sound { handle: 7, generation: 1 };
    assert_eq!(sounds.first(), Some(&Audio::Define { sound, rate_hz: 48_000, samples: 9_000 }), "{sounds:?}");
    let samples: usize = sounds.iter().map(|audio| if let Audio::Samples { pcm, .. } = audio { pcm.len() } else { 0 }).sum();
    assert_eq!(samples, 9_000, "every sample, the last frame cut to the sound's end");
    assert!(sounds.iter().any(|audio| matches!(audio, Audio::Samples { pcm, .. } if pcm.iter().any(|&sample| sample != 0))), "decoded, not silence");

    let live = Writer::live(8, 1, neoteletext_audio::Codec::Opus, 48_000, PACKET).unwrap();
    let play = Command { channel: 0, sequence: 1, operation: 1, handle: 8, generation: 1, gain: 90, fade_ms: 0, flags: 0, duck: 0, page: None, music: None };
    let mut records = vec![live.object_record().unwrap(), play.record()];
    for index in 0..4_u16 {
        let at = usize::from(index) * usize::from(PACKET);
        records.extend(live.packet_records(index, &made[at..at + usize::from(PACKET)]).unwrap());
    }
    let mut engine = Engine::new();
    engine.tick_audio(1_000);
    engine.feed(&packets(0, 0, &records).0.iter().flat_map(|packet| packet.bytes).collect::<Vec<u8>>());
    engine.finish();
    let sounds = engine.take_sounds();
    let sound = Sound { handle: 8, generation: 1 };
    assert_eq!(sounds.first(), Some(&Audio::Stream { channel: 0, sound, rate_hz: 48_000 }), "{sounds:?}");
    let streamed: usize = sounds.iter().map(|audio| if let Audio::StreamSamples { pcm, .. } = audio { pcm.len() } else { 0 }).sum();
    assert_eq!(streamed, 4 * OPUS_FRAME_SAMPLES, "four 20 ms frames");
}

/// A stored sound longer than the browser plays (`MAX_SOUND_SAMPLES`, one
/// channel's share of the sound helper, 349 seconds at 48 kHz) is one the
/// receiver holds: its block count allows
/// 65,535 Opus frames, 21.8 minutes. Its definition, its samples and its
/// start are refused here, and nothing else changes: every message the
/// decoder gives the trusted core is one the core's reader takes, since
/// one it refused on writing ended the decoder (`send_sounds`), with the
/// page and every other sound of its channel (design section 1.5 fault 1,
/// TODO-7650 B5). A sound within the bound still plays beside it.
///
/// Each start of it is told, never left silent (DEC-7924): on a channel no
/// script played on, to the developer console as a warning; on one a
/// script played on, to the scripts as a start refused of the channel's
/// own device (script-api.md section 3.5.10, event 25, reason "start").
/// Before, the engine refused such a sound itself (`MOST_EVENT_SOUND_BLOCKS`
/// was 6,000) and the decoder's refusal of a start was silent.
#[test]
fn a_stored_sound_longer_than_the_browser_plays_is_refused_and_the_decoder_goes_on() {
    use neoteletext_audio::encode::{Command, Sound as Writer, packets};
    use protocol::audio::MAX_SOUND_SAMPLES;
    use protocol::decoder::{FromDecoder, write_to_core};
    use protocol::script::batch::SoundOperation;
    use protocol::script::{ContextId, Refusal, SoundReport};
    const LONG: u8 = 7;
    const SHORT: u8 = 8;
    /// The channel a script plays on, and the one no script plays on.
    const SCRIPTED: u8 = 1;
    const UNSCRIPTED: u8 = 2;
    /// synth7's code, the device the script starts.
    #[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
    const synth7: u8 = 13;
    let frames = usize::try_from(MAX_SOUND_SAMPLES).unwrap() / OPUS_FRAME_SAMPLES + 1;
    let samples = u32::try_from(frames * OPUS_FRAME_SAMPLES).unwrap();
    assert!(samples > MAX_SOUND_SAMPLES);
    let long = Writer::opus(LONG, 1, OPUS_PACKET, &opus_frames(frames), samples).unwrap();
    let short = Writer::opus(SHORT, 1, OPUS_PACKET, &opus_frames(10), 9_000).unwrap();
    let play = |channel: u8, handle: u8| {
        let sequence = (u16::from(handle) << 8) | u16::from(channel);
        Command { channel, sequence, operation: 1, handle, generation: 1, gain: 90, fade_ms: 0, flags: 0, duck: 0, page: None, music: None }.record()
    };
    let mut records = vec![long.object_record().unwrap()];
    records.extend(long.data_records());
    records.push(play(UNSCRIPTED, LONG));
    records.push(play(SCRIPTED, LONG));
    records.push(short.object_record().unwrap());
    records.extend(short.data_records());
    records.push(play(3, SHORT));
    let mut engine = Engine::new();
    // A script plays on one channel first: a device of its own there,
    // which belongs to the page open (gap M6).
    engine.open_page(Some(0x100));
    let device = SoundOperation::LocalStart {
        context: ContextId::Page,
        local: 5,
        channel: SCRIPTED,
        code: synth7,
        variant: 0,
        gain: 100,
        fade_ms: neoteletext_audio::MIN_FADE_MS,
        duck: 0,
        option: 0,
        split: 0,
        setup: Vec::new(),
        at: 0,
    };
    engine.script_sound(0x100, &[device], &|_| 0);
    engine.feed(&packets(0, 0, &records).0.iter().flat_map(|packet| packet.bytes).collect::<Vec<u8>>());
    engine.finish();
    let sounds = engine.take_sounds();
    for audio in &sounds {
        let message = FromDecoder::Audio(audio.clone());
        assert!(write_to_core(&mut std::io::sink(), &message).is_ok(), "the trusted core refuses {:?}", Audio::clone(audio));
    }
    let long = Sound { handle: LONG, generation: 1 };
    let of_long = |audio: &Audio| match audio {
        Audio::Define { sound, .. } | Audio::Samples { sound, .. } | Audio::Forget(sound) | Audio::Start { sound, .. } => *sound == long,
        _ => false,
    };
    assert_eq!(sounds.iter().filter(|audio| of_long(audio)).count(), 0, "nothing of the long sound reaches the sound helper");
    let short = Sound { handle: SHORT, generation: 1 };
    assert!(sounds.contains(&Audio::Define { sound: short, rate_hz: 48_000, samples: 9_000 }), "{sounds:?}");
    assert!(sounds.iter().any(|audio| matches!(audio, Audio::Start { channel: 3, sound, .. } if *sound == short)));
    assert!(!engine.heard.state(UNSCRIPTED).playing, "a page's rules do not hear the refused sound play");
    // Each start told once, where it belongs.
    let refused = format!("sound: the start of handle {LONG} generation 1 on channel {UNSCRIPTED} was refused: the sound is longer than MAX_SOUND_SAMPLES");
    let logs = engine.take_logs();
    let told: Vec<&ChannelLog> = logs.iter().filter(|log| log.text.starts_with("sound: the start")).collect();
    assert!(matches!(told.as_slice(), [line] if line.level == interface_core::console::Level::Warning && line.text.starts_with(&refused)), "{logs:?}");
    assert_eq!(engine.script_sound_state().take_refusals(usize::MAX), vec![SoundReport::Refused { channel: SCRIPTED, local: 0, what: Refusal::Start }]);
}

/// Decision 42: in NeoTeletext only links are underlined, so the page's
/// own underline (a Level 2.5 Display Attribute) is not drawn.
#[test]
fn the_pages_own_underline_is_not_drawn() {
    use neoteletext_core::packet::DisplayAttributes;
    use neoteletext_formats::author::DisplayPage;
    let mut page = DisplayPage::new(PageAddress::from_mpp(0x100).unwrap(), SubCode::new(0));
    page.text(3, 4, b"UNDERLINE").unwrap();
    page.local().position(3, 0).unwrap().attributes(4, DisplayAttributes { underline: true, ..DisplayAttributes::default() });
    let mut bytes = Vec::new();
    neoteletext_formats::write::write_tti(&[&page.build().unwrap()], &mut bytes).unwrap();
    let mut engine = Engine::new();
    engine.feed(&bytes);
    engine.finish();
    let rendered = engine.render(0x100).unwrap();
    let (grid, _) = engine.grid(0x100).unwrap();
    assert!(grid.cell(3, 4).is_some_and(|cell| cell.attributes.underline()), "the page does underline the word");
    // The last line of row 3 under the word, which an underline fills.
    let width = usize::from(PAGE_WIDTH);
    let cell = usize::from(interface_core::canvas::CELL_WIDTH);
    let height = usize::from(interface_core::canvas::CELL_HEIGHT);
    let line = 3 * height + height - 1;
    let under = &rendered.indices[line * width + 4 * cell..line * width + 13 * cell];
    // Columns 0 to 3 of the row are not underlined: their last line is
    // the row's background.
    let background = rendered.indices[line * width];
    assert!(under.iter().all(|&index| index == background), "no line under the text");
}

/// `hyperlinks.md` section 6: the page numbers in a page's text and its
/// `LT` and `LK` lines are found, for the trusted core to decide; a page
/// number printed in the text ("Sport 101") is not a link (decision 116).
#[cfg(feature = "links")]
#[test]
fn a_pages_links_are_its_link_lines_never_a_number_in_its_text() {
    use protocol::links::{Candidate, NumberLink};
    let page = b"PN,10000\nSC,0000\nPS,8000\nOL,1,News index\nOL,3,Sport 101\nOL,5,Weather here\n\
LT,5,0,7,web:https://www.example.invalid/\nLK,101,https://sport.invalid/\n";
    let mut engine = Engine::new();
    engine.feed(page);
    engine.finish();
    let links = engine.render(0x100).unwrap().links;
    let at = |candidate: &Candidate| (candidate.row, candidate.column, candidate.length, candidate.target.clone());
    assert_eq!(
        links.candidates.iter().map(at).collect::<Vec<_>>(),
        [(5, 0, 7, String::from("web:https://www.example.invalid/"))],
        "the LT run alone: 101 printed on row 3 is text"
    );
    assert_eq!(links.numbers, [NumberLink { number: 0x101, target: "https://sport.invalid/".into() }]);
    // A run over blank cells is trimmed to the text it covers.
    let mut engine = Engine::new();
    engine.feed(b"PN,10000\nSC,0000\nPS,8000\nOL,5,   Weather\nLT,5,0,20,302\nLT,7,0,10,303\n");
    engine.finish();
    let links = engine.render(0x100).unwrap().links;
    assert_eq!(links.candidates.iter().map(at).collect::<Vec<_>>(), [(5, 3, 7, String::from("302"))], "row 7 is blank");
}

/// `interaction.md` section 10: a pushed page shows when its message
/// arrives, not when the next page of its magazine begins; and a channel
/// may push packets after fetching page files.
#[test]
fn a_pushed_page_shows_as_it_arrives() {
    let text = |engine: &Engine| -> String {
        let (grid, _) = engine.grid(0x100).unwrap();
        (0..11)
            .map(|column| match grid.cell(1, column).unwrap().glyph {
                Glyph::Char(character) => to_unicode(character).base,
                _ => ' ',
            })
            .collect()
    };
    let mut engine = Engine::new();
    engine.feed(TTI);
    engine.finish();
    assert_eq!(engine.feed_whole(false, true, b"PN,10000\nSC,0000\nPS,8000\nOL,1,Version one\n"), [] as [(u16, String); 0], "an update, not an arrival");
    assert_eq!(text(&engine), "Version one");
    assert_eq!(engine.take_updated(), [0x100]);
    engine.feed_whole(false, true, b"PN,10000\nSC,0000\nPS,8000\nOL,1,Version two\n");
    assert_eq!(text(&engine), "Version two");
    // The same page pushed as packets: the TTI page encoded by the engine.
    let mut packets = Vec::new();
    let mut reader = AutoReader::new(AutoConfig { format: Some(Format::Tti), encode_pages: true, ..AutoConfig::default() });
    let mut take = |item: Item<'_>| {
        if let Item::Packet { packet, .. } = item {
            packets.extend_from_slice(&packet.bytes);
        }
    };
    reader.feed(b"PN,10000\nSC,0000\nPS,8000\nOL,1,Packet push\n", &mut take);
    reader.finish(&mut take);
    engine.feed_whole(true, true, &packets);
    assert_eq!(text(&engine), "Packet push");
    // A fetched copy of a pushed page, older, does not replace it,
    // whether it comes whole or in pieces.
    engine.feed_whole(false, false, b"PN,10000\nSC,0000\nPS,8000\nOL,1,Fetched old\n");
    assert_eq!(text(&engine), "Packet push");
    engine.feed(b"PN,10000\nSC,0000\nPS,8000\nOL,1,Fetched old\n");
    engine.finish();
    assert_eq!(text(&engine), "Packet push");
    // A fetched file's last page arrives with the file, though no
    // other page of its magazine follows.
    let arrived = engine.feed_whole(false, false, b"PN,30000\nSC,0000\nPS,8000\nOL,1,Third magazine\n");
    assert_eq!(arrived, [(0x300, "Third magazine".to_owned())]);
}

/// REQ-INT-110 and REQ-INT-111: a page's `CU` line and a pushed cursor or
/// control record reach the trusted core as bodies; a withdrawn `IM` line
/// (decision E.125) and nothing else does.
#[cfg(feature = "interaction")]
#[test]
fn the_channels_input_records_are_passed_on() {
    use neoteletext_input::caps::SELECT_CAP;
    use neoteletext_input::control::{Control, packet_of, read_body};
    let mut engine = Engine::new();
    engine.feed_whole(false, true, b"PN,50000\r\nOL,1,Links\r\nCU,255,0,0,0,7\r\nIM,8\r\n");
    let input = engine.take_input();
    assert_eq!(input.cursors, [[0x05, 0x00, 0, 7, 255, 0, 0, 0]]);
    assert_eq!(input.controls, [] as [Vec<u8>; 0], "the withdrawn IM line is nothing");
    let welcome = packet_of(&Control::Welcome { version: 2, caps: SELECT_CAP, resume: None }, 0, 1).unwrap();
    engine.feed_whole(true, true, &welcome.bytes);
    let input = engine.take_input();
    assert_eq!(
        input.controls.iter().map(|body| read_body(body).unwrap()).collect::<Vec<_>>(),
        [Control::Welcome { version: 2, caps: SELECT_CAP, resume: None }]
    );
    assert_eq!(input.cursors, [] as [[u8; neoteletext_input::cursor::BODY]; 0]);
    assert_eq!(engine.take_input(), InputRecords::default(), "once each");
    engine.feed_whole(false, true, b"PN,50100\r\nOL,1,None\r\n");
    assert_eq!(engine.take_input(), InputRecords::default(), "a page without the lines");
}

#[test]
fn a_message_reports_only_the_pages_it_touched() {
    let mut engine = Engine::new();
    engine.feed_whole(false, false, TTI);
    assert_eq!(engine.take_changed().pages, BTreeSet::from([0x100, 0x101]));
    engine.feed_whole(false, false, b"PN,10100\nSC,0000\nPS,8000\nOL,1,Sport results: 2-1\n\n");
    let changed = engine.take_changed();
    assert_eq!(changed.pages, BTreeSet::from([0x101]), "only the page in the message");
    assert!(!changed.everything);
    assert_eq!(engine.take_changed(), Changed::default(), "once each");
}

#[test]
fn arrivals_compare_only_the_pages_that_completed() {
    // A store of many pages: one page more must not compare them all,
    // as scanning the store on every message did (1.5 ms a message at
    // 4,096 pages, release build, 21 October 2026).
    const PAGES_STORED: u16 = 200;
    let mut engine = Engine::new();
    let numbers: Vec<u16> = (0..PAGES_STORED).map(|offset| 0x100 + offset / 10 * 0x10 + offset % 10).collect();
    engine.feed_whole(false, false, &sample::tti(&numbers, &[]));
    let before = engine.digests;
    engine.feed_whole(false, false, b"PN,10100\nSC,0000\nPS,8000\nOL,1,One page more\n\n");
    assert_eq!(engine.digests - before, 1, "only the page that completed");
    assert_eq!(engine.take_updated(), [0x101]);
}

/// Renderer parity PAR-33 (REQ-754): with reduced motion on, a flashing
/// page shows its characters steadily in the on phase, in the hidden part
/// of the flash's period too, and never wakes the decoder for flash; off,
/// it flashes again.
#[test]
fn reduced_motion_shows_flash_steadily_in_its_on_phase() {
    use neoteletext_core::consts::{FLASH_HIDDEN_TICKS, FLASH_SHOWN_TICKS, presentation_tick_due_us};
    let config = Config::default();
    let mut engine = Engine::new();
    engine.feed_whole(false, false, b"PN,10100\nSC,0000\nPS,8000\nOL,1,\x1b\x48Flashing\n\n");
    let first = 3 * (FLASH_SHOWN_TICKS + FLASH_HIDDEN_TICKS);
    let (shown, hidden) = (presentation_tick_due_us(first), presentation_tick_due_us(first + FLASH_SHOWN_TICKS));
    let on = engine.render_at(0x101, shown).unwrap();
    assert_ne!(engine.render_at(0x101, hidden).unwrap().indices, on.indices, "it flashes");
    engine.set_reduced_motion(true);
    let steady = engine.render_at(0x101, hidden).unwrap();
    assert_eq!(steady.indices, on.indices, "the on phase, while it would be hidden");
    let mut flashing = Flashing::default();
    flashing.drawn(0x101, &steady);
    assert_eq!(flashing.next_us(hidden, &config), None, "no wake for flash");
    engine.set_reduced_motion(false);
    assert_ne!(engine.render_at(0x101, hidden).unwrap().indices, on.indices, "off: it flashes again");
}

/// The engine's decisions E.12 and E.48 on the presentation clock
/// (animation.md ANIM-1): the Level 1 Flash code is shown for 57 ticks and
/// hidden for 19 at every level, the SAA5050's three to one, and the
/// decoder wakes at those changes alone, at the time each tick is due.
#[test]
fn only_a_shown_page_that_flashes_wakes_the_decoder_and_only_when_its_phase_changes() {
    use neoteletext_core::consts::{FLASH_HIDDEN_TICKS, FLASH_SHOWN_TICKS, presentation_tick_due_us};
    let config = Config::default();
    let mut engine = Engine::new();
    engine.feed_whole(false, false, b"PN,10000\nSC,0000\nPS,8000\nOL,1,Steady\n\nPN,10100\nSC,0000\nPS,8000\nOL,1,\x1b\x48Flashing\n\n");
    let mut flashing = Flashing::default();
    // The start of the Level 1 flash's period of 76 ticks.
    let period = FLASH_SHOWN_TICKS + FLASH_HIDDEN_TICKS;
    let first = 3 * period;
    let start = presentation_tick_due_us(first);
    flashing.drawn(0x100, &engine.render_at(0x100, start).unwrap());
    assert_eq!(flashing.next_us(start, &config), None, "a steady page never wakes it");
    flashing.drawn(0x101, &engine.render_at(0x101, start).unwrap());
    let off = presentation_tick_due_us(first + FLASH_SHOWN_TICKS);
    assert_eq!(flashing.next_us(start, &config), Some(off), "hidden after 57 ticks");
    assert_eq!(flashing.due(start + 800_000, &config), [] as [u16; 0], "the units' 750 ms is not this flash's");
    assert_eq!(flashing.due(off - 1, &config), [] as [u16; 0]);
    assert_eq!(flashing.due(off, &config), [0x101]);
    flashing.drawn(0x101, &engine.render_at(0x101, off).unwrap());
    assert_eq!(flashing.next_us(off, &config), Some(presentation_tick_due_us(first + period)), "shown again after 19 ticks");
    flashing.retain(&[0x100]);
    assert_eq!(flashing.next_us(off, &config), None, "no longer shown");
}

#[test]
fn a_store_that_fills_is_reported_once() {
    const ROOM: usize = 4;
    let mut engine = Engine::with_store(ROOM);
    engine.feed_whole(false, false, &sample::tti(&[0x100, 0x101, 0x102], &[]));
    engine.take_changed();
    assert!(!engine.take_store_full(), "room for one more");
    engine.feed_whole(false, false, &sample::tti(&[0x103, 0x104], &[]));
    engine.take_changed();
    assert!(engine.take_store_full(), "as many pages as the store has room for");
    assert!(!engine.take_store_full(), "once");
}

#[test]
fn arrivals_are_reported_once() {
    let mut engine = Engine::new();
    engine.feed(TTI);
    engine.finish();
    assert_eq!(engine.feed(b""), [] as [(u16, String); 0]);
    assert_eq!(engine.finish(), [] as [(u16, String); 0]);
}

/// The engine's decisions E.10 and E.121: row 0 shows, as a set does, "P"
/// and the page's number in the receiver's columns, and the clock of the
/// latest header of any magazine, such as a channel's time-filling header,
/// on a page that has not changed.
#[test]
fn row_0_shows_the_page_number_and_keeps_the_latest_clock() {
    use neoteletext_core::consts::{C11_SERIAL, PAGE_TIME_FILLING};
    use neoteletext_core::ecc::with_odd_parity;
    use neoteletext_core::packet::encode;
    use neoteletext_core::types::{ControlBits, Magazine, PageNumber};
    let row_0 = |engine: &Engine| -> String {
        let (grid, _) = engine.grid(0x100).unwrap();
        grid.cells[0]
            .iter()
            .map(|cell| match cell.glyph {
                Glyph::Char(character) => to_unicode(character).base,
                _ => ' ',
            })
            .collect()
    };
    let mut engine = engine_with(TTI);
    assert!(row_0(&engine).starts_with("P100"), "{:?}", row_0(&engine));
    let mut display = [with_odd_parity(b' '); 32];
    for (slot, &byte) in display.iter_mut().skip(24).zip(b"23:15/42") {
        *slot = with_odd_parity(byte);
    }
    let filling = encode::header(Magazine::from_bits(1), PageNumber(PAGE_TIME_FILLING), SubCode::new(0), ControlBits(C11_SERIAL), &display).unwrap();
    engine.feed_whole(true, true, &filling.bytes);
    let shown = row_0(&engine);
    assert!(shown.ends_with("23:15/42"), "{shown:?}");
    assert!(shown.contains("HEADER"), "the page's own header stays: {shown:?}");
}

/// Decision 111: a page the channel pushes whole with several sub-pages
/// opens at its first; its count is told to the trusted core once, and
/// again only when it changes, and its titles by range when asked
/// (decision 112).
#[test]
fn a_pushed_page_opens_at_its_first_sub_page_and_lists_its_sub_pages() {
    let tti = b"PN,21001\nSC,0001\nPS,8000\nOL,1,Story one\n\nPN,21002\nSC,0002\nPS,8000\nOL,1,Story two\n\nPN,21003\nSC,0003\nPS,8000\nOL,1,The comments\n";
    let mut engine = Engine::new();
    engine.feed_whole(false, true, tti);
    let (_, stored) = engine.grid(0x210).unwrap();
    assert_eq!(stored.key.subcode.value(), 1, "the first sub-page, not the last to arrive");
    assert_eq!(engine.subpage_changes(&[0x210]), [(0x210, 3)], "its count");
    assert_eq!(engine.subpage_changes(&[0x210]), [], "said once");
    let rows = engine.subpage_rows(0x210, SubPageRange { first: 1, count: 64 });
    assert_eq!(rows, SubPageRows { count: 3, first: 1, rows: vec![(2, String::from("Story two")), (3, String::from("The comments"))] }, "titles by range");
    engine.set_view(View { page: 0x210, subpage: Some(3), ..View::default() });
    assert_eq!(engine.grid(0x210).unwrap().1.key.subcode.value(), 3, "one chosen is drawn");
}

/// DOC-1844 and DOC-1947 (the engine's decision E.127): the
/// controls a page declares in its packets X/26 are found, and a look
/// changes the control's cells and no others: hover to the adjacent CLUT,
/// pressed exchanging foreground and background too.
#[cfg(feature = "links")]
#[test]
fn a_pages_controls_are_found_and_their_look_drawn_on_their_cells() {
    use neoteletext_formats::author::DisplayPage;
    use protocol::links::Area;
    // Colour Map indices: CLUT 0's cyan and blue, and the adjacent CLUT's
    // offset (the engine's `ADJACENT_CLUT_FLIP`).
    const CYAN: u8 = 6;
    const BLUE: u8 = 4;
    const FLIP: u8 = neoteletext_core::consts::ADJACENT_CLUT_FLIP;
    let mut page = DisplayPage::new(PageAddress::from_mpp(0x128).unwrap(), SubCode::new(0));
    // A cyan band from column 2: Alpha Cyan, New Background, Alpha Blue.
    page.text(20, 1, b"\x06\x1d\x04 PLAY \x1c").unwrap();
    page.local().position(20, 0).unwrap().control(2, 8, false).unwrap().control(20, 9, false).unwrap();
    let mut bytes = Vec::new();
    neoteletext_formats::write::write_tti(&[&page.build().unwrap()], &mut bytes).unwrap();
    let mut engine = Engine::new();
    engine.feed(&bytes);
    engine.finish();
    let plain = engine.render(0x128).unwrap();
    let button = Area { row: 20, column: 2, width: 8, height: 1 };
    assert_eq!(plain.links.controls, [button, Area { row: 20, column: 20, width: 9, height: 1 }]);
    let width = usize::from(PAGE_WIDTH);
    let (cell_width, cell_height) = (usize::from(interface_core::canvas::CELL_WIDTH), usize::from(interface_core::canvas::CELL_HEIGHT));
    // A dot of the band's background in column 3, and one beside the band.
    let at = |rendered: &Rendered, column: usize| rendered.indices[20 * cell_height * width + column * cell_width];
    assert_eq!(at(&plain, 3), CYAN);
    engine.set_look(0x128, Some((button, false)));
    let hovered = engine.render(0x128).unwrap();
    assert_eq!(at(&hovered, 3), CYAN | FLIP, "the band in CLUT 1");
    assert_eq!(at(&hovered, 12), at(&plain, 12), "past the band");
    assert_eq!(hovered.links, plain.links, "the look changes no link or control");
    engine.set_look(0x128, Some((button, true)));
    let pressed = engine.render(0x128).unwrap();
    // Column 4: Alpha Blue is set-after, so its own cell is still cyan.
    assert_eq!(at(&pressed, 4), BLUE | FLIP, "the band in the label's colour, from CLUT 1");
    assert_eq!(at(&pressed, 3), CYAN | FLIP, "the attribute's cell, whose foreground is cyan");
    engine.set_look(0x128, None);
    assert_eq!(engine.render(0x128).unwrap().indices, plain.indices);
}

/// REQ-300: the decoder draws every page the standard defines, numbers 00
/// to FE of every magazine with the digits A to F among them, but for
/// those Annex A.10 reserves, with the store large enough to hold them. On
/// the code before, only the 800 decimal pages were drawn.
#[test]
fn every_page_the_standard_defines_is_drawn() {
    let pages: Vec<u16> = (neoteletext_core::limits::FIRST_PAGE_ADDRESS..=neoteletext_core::limits::LAST_PAGE_ADDRESS)
        .filter(|&page| interface_core::channel::is_channel_page(page))
        .collect();
    assert_eq!(pages.len(), neoteletext_core::limits::USABLE_PAGE_NUMBERS);
    let mut tti = String::new();
    for page in &pages {
        write!(tti, "PN,{page:03X}00\nSC,0000\nPS,8000\nOL,1,PAGE {page:03X}\n").unwrap();
    }
    let mut engine = Engine::with_store(MAX_STORE_PAGES);
    engine.feed(tti.as_bytes());
    engine.finish();
    let undrawn: Vec<u16> = pages.iter().copied().filter(|&page| engine.render_at(page, 0).is_none()).collect();
    assert_eq!(undrawn, Vec::<u16>::new());
}

/// REQ-300, REQ-286: a coloured key's target with a hexadecimal digit is
/// kept, and a page with no link for any key says so, for Index to request
/// the initial page; a page whose links are hidden is still linked.
#[cfg(feature = "links")]
#[test]
fn a_key_to_a_hexadecimal_page_is_kept_and_a_page_without_links_says_so() {
    let fastext =
        engine_with(b"PN,10000\nSC,0000\nPS,8000\nOL,1,INDEX\nOL,24,\x1bAnews\nFL,1a0,8ff,8ff,8ff,8ff,8ff\n").render_at(0x100, 0).unwrap().links.fastext;
    assert_eq!(fastext.keys[0].map(|target| target.page), Some(0x1A0));
    assert!(fastext.linked);
    let hidden = engine_with(b"PN,10000\nSC,0000\nPS,8000\nOL,1,INDEX\nFL,200,8ff,8ff,8ff,8ff,8ff\n").render_at(0x100, 0).unwrap().links.fastext;
    assert!(hidden.linked && hidden.keys.iter().all(Option::is_none), "linked, with every key set aside");
    let none = engine_with(b"PN,10000\nSC,0000\nPS,8000\nOL,1,INDEX\n").render_at(0x100, 0).unwrap().links.fastext;
    assert!(!none.linked);
}

/// The engine's REQ-AUD-017: the receiver a decoder builds reports, through
/// `Receiver::limits`, exactly the sizes it was built with, and they meet
/// audio Level B's minimum, the least a desktop receiver holds.
#[test]
fn the_audio_receiver_reports_its_sizes_and_meets_level_b() {
    let limits = Engine::new().audio_limits();
    assert_eq!(
        limits,
        ReceiverLimits {
            store_bytes: AUDIO_ARENA,
            objects: AUDIO_OBJECTS,
            records_in_flight: AUDIO_RECORDS,
            local_capacity: None,
            local_devices: AUDIO_DEVICES,
            opus_decoders: MIN_OPUS_DECODERS,
        }
    );
    assert_eq!(limits, AUDIO_LIMITS);
    assert!(limits.meets(&LEVEL_B_MINIMUM), "{limits:?} against {LEVEL_B_MINIMUM:?}");
}

/// TODO-7448: an engine dropped gives its storage to the next engine made
/// in its thread, so a thread that makes engines one after another, as a
/// fuzz target or a test drawing snapshots does, leaks one store, not one
/// an engine; and the next engine starts with nothing of the last.
#[test]
fn engines_made_one_after_another_leak_one_store() {
    let page = PageAddress::from_mpp(0x100).unwrap();
    let first = engine_with(TTI);
    assert!(first.decoder.store().contains(page));
    let slots = first.decoder.store().pages().as_ptr();
    drop(first);
    let second = Engine::new();
    assert_eq!(second.decoder.store().pages().as_ptr(), slots, "the first engine's store, lent again");
    assert!(!second.decoder.store().contains(page), "and emptied");
    assert!(second.render(0x100).is_none());
}
