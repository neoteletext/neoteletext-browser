//! The Source tab's page source (REQ-8161, REQ-8163, REQ-8164), a child of
//! `engine` so that it feeds pages as a channel sends them.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::arithmetic_side_effects,
    clippy::panic,
    reason = "a test"
)]

use std::collections::BTreeSet;

use neoteletext_core::consts::{ALPHA_RED, ALPHA_WHITE, ATTRIBUTE_LAST, COLUMNS, CONCEAL, DOUBLE_HEIGHT, MOSAIC_RED};
use neoteletext_core::packet::Packet;
use neoteletext_core::types::{PageAddress, SubCode};
use neoteletext_formats::page::PageFile;
use protocol::decoder::View;
use protocol::source::SourceKind;

use super::Engine;
use super::source::{NOT_REVEALED, REVEALED, attribute_marker};
use crate::view_source::SourceWriter;

const PAGE: u16 = 0x100;

/// A row's 40 codes from `text`, spaces after it.
fn row(text: &[u8]) -> [u8; COLUMNS] {
    let mut codes = [b' '; COLUMNS];
    codes[..text.len()].copy_from_slice(text);
    codes
}

/// Page 100 with `rows`, as T42 packets.
fn packets(rows: &[(usize, [u8; COLUMNS])]) -> Vec<u8> {
    let mut file = PageFile { address: PageAddress::from_mpp(PAGE).unwrap(), subcode: SubCode::new(0), ..PageFile::default() };
    for (number, codes) in rows {
        file.set_row(*number, codes);
        file.rows_present |= 1 << number;
    }
    let mut bytes = Vec::new();
    neoteletext_formats::encode::encode_page(&file, &mut |packet: Packet| bytes.extend_from_slice(&packet.bytes));
    bytes
}

/// The source of page 100 as `engine` gives it, as its lines' texts.
fn source(engine: &Engine) -> Vec<String> {
    let mut out = SourceWriter::new();
    assert_eq!(engine.page_source(PAGE, &mut out), Some(0));
    out.lines().iter().map(|line| line.text.clone()).collect()
}

/// The rows' lines alone.
fn rows(lines: &[String]) -> Vec<String> {
    lines.iter().filter(|line| line.len() > 3 && line.as_bytes()[2] == b' ' && line[..2].bytes().all(|byte| byte.is_ascii_digit())).cloned().collect()
}

/// A concealed word whose letters all appear in text the page shows:
/// "PUB" after a Conceal attribute, beside "PUBLIC" shown.
fn page_with_concealed_letters_shown_elsewhere() -> Vec<u8> {
    packets(&[(1, row(b"PUBLIC")), (3, row(&[ALPHA_WHITE, b'O', b'K', CONCEAL, b'P', b'U', b'B']))])
}

/// REQ-8164 items 1 and 2, finding V2: without reveal, no concealed
/// character reaches the source in any form, not the rows, not the packets,
/// even a letter the page shows elsewhere, which the snapshot's rule keeps.
/// With the snapshot's rule (`blank_concealed` not strict) this fails: the
/// packets' text of row 3 holds "PUB".
#[test]
fn concealed_text_is_not_shown_without_reveal() {
    let mut engine = Engine::new();
    engine.feed_whole(true, false, &page_with_concealed_letters_shown_elsewhere());
    let lines = source(&engine);
    assert!(lines.iter().any(|line| line == NOT_REVEALED), "{lines:#?}");
    let row3 = rows(&lines).into_iter().find(|line| line.starts_with("03 ")).unwrap();
    assert!(row3.starts_with("03 [WHITE]OK[CONCEAL]   "), "{row3}");
    assert!(!lines.iter().any(|line| line.contains("PUB") && !line.contains("PUBLIC")), "a concealed word is in the source: {lines:#?}");
    assert!(lines.iter().filter(|line| line.contains("PUB")).all(|line| line.contains("PUBLIC")));
}

/// REQ-8164 item 1: with the viewer's reveal on, the concealed text is
/// shown, in the rows and in the packets.
#[test]
fn concealed_text_is_shown_when_the_page_is_revealed() {
    let mut engine = Engine::new();
    engine.feed_whole(true, false, &page_with_concealed_letters_shown_elsewhere());
    engine.set_view(View { page: PAGE, reveal: true, ..View::default() });
    let lines = source(&engine);
    assert!(lines.iter().any(|line| line == REVEALED), "{lines:#?}");
    let row3 = rows(&lines).into_iter().find(|line| line.starts_with("03 ")).unwrap();
    assert!(row3.starts_with("03 [WHITE]OK[CONCEAL]PUB"), "{row3}");
    assert!(lines.iter().any(|line| line.contains("R03") && line.contains("PUB")), "{lines:#?}");
}

/// REQ-8164 item 2: a row the page area does not show, under a row of
/// double height, is shown emptied without reveal: its text could be
/// hidden there on purpose.
#[test]
fn a_row_under_double_height_is_emptied_without_reveal() {
    let mut engine = Engine::new();
    engine.feed_whole(true, false, &packets(&[(2, row(&[DOUBLE_HEIGHT, b'B', b'I', b'G'])), (3, row(b"UNDERNEATH"))]));
    let lines = source(&engine);
    let row3 = rows(&lines).into_iter().find(|line| line.starts_with("03 ")).unwrap();
    assert!(row3.ends_with("(not displayed)") && !row3.contains("UNDERNEATH"), "{row3}");
    assert!(!lines.iter().any(|line| line.contains("UNDERNEATH")), "{lines:#?}");
    engine.set_view(View { page: PAGE, reveal: true, ..View::default() });
    assert!(source(&engine).iter().any(|line| line.starts_with("03 UNDERNEATH")));
}

/// REQ-8163: every spacing attribute has a marker of its own, each a name
/// and none a code in hexadecimal; colours are named from their bits.
#[test]
fn every_spacing_attribute_has_its_own_named_marker() {
    let markers: Vec<String> = (0..=ATTRIBUTE_LAST).map(attribute_marker).collect();
    assert_eq!(markers.iter().collect::<BTreeSet<_>>().len(), markers.len(), "{markers:?}");
    assert!(markers.iter().all(|marker| marker.starts_with('[') && marker.ends_with(']') && marker[1..].chars().next().unwrap().is_ascii_alphabetic()));
    assert_eq!(attribute_marker(ALPHA_RED), "[RED]");
    assert_eq!(attribute_marker(MOSAIC_RED), "[MOSAIC RED]");
    assert_eq!(attribute_marker(CONCEAL), "[CONCEAL]");
    assert_eq!(attribute_marker(DOUBLE_HEIGHT), "[DOUBLE HEIGHT]");
}

/// REQ-8161 item 3: a page that came in a TTI page file has a TTI
/// section written by the engine's writer; one that came as packets has
/// none; both have their packets.
#[test]
fn a_page_file_page_is_shown_as_tti_too() {
    let mut engine = Engine::new();
    engine.feed_whole(false, false, b"PN,10000\nSC,0000\nPS,8000\nOL,1,\x1b\x41Headlines\n");
    let lines = source(&engine);
    assert!(lines.iter().any(|line| line == "Arrived as a TTI page file"), "{lines:#?}");
    assert!(lines.iter().any(|line| line.starts_with("PN,100")), "{lines:#?}");
    assert!(lines.iter().any(|line| line.starts_with("OL,1,")), "{lines:#?}");
    assert!(rows(&lines).iter().any(|line| line.starts_with("01 [RED]Headlines")), "{lines:#?}");
    let mut engine = Engine::new();
    engine.feed_whole(true, false, &packets(&[(1, row(b"Headlines"))]));
    let lines = source(&engine);
    assert!(lines.iter().any(|line| line == "Arrived as packets"));
    assert!(!lines.iter().any(|line| line.starts_with("PN,")), "{lines:#?}");
    assert!(lines.iter().any(|line| line.contains("R01") && line.contains("Headlines")), "{lines:#?}");
}

/// REQ-8161: a page the decoder does not hold gives a note, not a source,
/// and the lines' kinds are set where they are made.
#[test]
fn a_page_not_held_says_so() {
    let engine = Engine::new();
    let mut out = SourceWriter::new();
    assert_eq!(engine.page_source(PAGE, &mut out), None);
    assert!(out.lines().iter().any(|line| line.kind == SourceKind::Note));
    assert_eq!(out.lines().first().map(|line| line.kind), Some(SourceKind::Heading));
}
