//! The teletext worked examples t03 to t07 of script-api.md section 5.13
//! (`api/examples/`, TODO-7734 step 4), run as a page's script: the
//! triplets the host writes are compared with the (address, mode, data)
//! each example's comment works out by hand from EN 300 706 Tables 28
//! and 29, and the packets X/26 the decoder would build from the batch
//! are read back by the engine's own decoder, which must give the same
//! triplets and, for objects, find each invoked definition where the
//! invocation's address says.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]
mod common;
#[path = "teletext/receiver.rs"]
#[allow(dead_code, reason = "the kept pictures are other test files' part of the receiver")]
mod receiver;

use common::{Opens as _, container, lines, opening, tick};
use neoteletext_core::config::PresentationLevel;
use neoteletext_core::packet::{ObjectKind, ObjectNumber, ObjectSource, ObjectUsage, Triplet, TripletFunction};
use neoteletext_core::types::SidePanelFields;
use protocol::script::batch::TeletextSidePanels;
use protocol::script::{Batch, ContextId};
use receiver::Receiver;

/// Row mode 11111, the Termination Marker (Table 28).
const TERMINATION: u8 = 0b1_1111;
/// The Termination Marker's data: local enhancement data ends and no
/// Local Object definitions follow (Table 28, 0x07), objects follow
/// (0x06), the last Local Object ends (0x05).
const NO_OBJECTS_FOLLOW: u8 = 0b111;
const OBJECTS_FOLLOW: u8 = 0b110;
const LAST_OBJECT_ENDS: u8 = 0b101;

/// A triplet as an example's comment writes it.
const fn triplet(address: u8, mode: u8, data: u8) -> Triplet {
    Triplet { address, mode, data }
}

/// The example `source` run for its first step: the batch, its log
/// lines, and the receiver that took it.
fn run_example(source: &[u8]) -> (Batch, Vec<String>, Receiver) {
    let mut container = container();
    container.open_with(opening(ContextId::Page), source).expect("the example opens");
    let batch = container.step(&tick(0, 0)).unwrap();
    let log = lines(&batch);
    let mut receiver = Receiver::new("en");
    receiver.take(&batch);
    (batch, log, receiver)
}

/// The triplets the host wrote, in the engine's form.
fn written(batch: &Batch) -> Vec<Triplet> {
    batch
        .teletext_enhancement
        .as_ref()
        .expect("the step writes local enhancement data")
        .iter()
        .map(|held| triplet(held.address, held.mode, held.data))
        .collect()
}

/// The engine's decoder reads the packets X/26 back into the same
/// triplets, designation code `n` holding triplets `13 n` to `13 n + 12`
/// (clause 9.4.1), and the packet's unused places repeat its last.
#[track_caller]
fn assert_read_back(receiver: &Receiver, written: &[Triplet]) {
    let stored = receiver.stored();
    let read: Vec<Triplet> =
        stored.enhancements.iter().flatten().map(|held| held.expect("every triplet of a packet sent is read")).take(written.len()).collect();
    assert_eq!(read, written, "the engine's decoder reads back what the host wrote");
}

/// The Local Object definition an invocation's address names (Table 28,
/// Object Invocation; clause 13.6): its triplet number N3 to N0 within
/// the packet of designation code N7 to N4.
fn defined_at(written: &[Triplet], number: ObjectNumber) -> Option<TripletFunction> {
    let designation = usize::from(number.0 >> 4);
    let place = usize::from(number.0 & 0x0F);
    written.get(designation * 13 + place).map(|held| held.function())
}

/// Example t03: three Full Row Colour triplets and the Termination
/// Marker, four of 208, with Black Background Colour Substitution and two
/// colours defined in CLUT 2.
#[test]
fn example_t03_writes_three_full_row_colours() {
    let (batch, log, receiver) = run_example(include_bytes!("teletext/examples/t03.js"));
    assert_eq!(log, vec!["TRIPLETS 4 of 208"]);
    let expected = vec![triplet(41, 0b00001, 0x04), triplet(43, 0b00001, 0x70), triplet(45, 0b00001, 0x71), triplet(63, TERMINATION, NO_OBJECTS_FOLLOW)];
    let written = written(&batch);
    assert_eq!(written, expected);
    assert_read_back(&receiver, &written);
    let settings = batch.teletext_settings.as_ref().unwrap();
    assert_eq!((settings.substitution, settings.colours.as_slice()), (true, &[(16, 0x124), (17, 0x235)][..]));
    let page_data = receiver.stored().page_data.expect("X/28/0 is read");
    assert!(page_data.fields.colours.unwrap().black_background_substitution);
    // Row 6's background is black by the start-of-row default, so under
    // substitution it shows row 5's colour carried down, entry 17.
    let grid = receiver.grid();
    assert_eq!((grid.cells[1][20].background, grid.cells[3][20].background, grid.cells[6][20].background), (4, 16, 17));
}

/// Example t04: the box in G3 characters at Level 1.5, 28 triplets, the
/// sloped edge in three, and the Termination Marker: 32.
#[test]
fn example_t04_writes_g3_line_drawing() {
    let (batch, log, receiver) = run_example(include_bytes!("teletext/examples/t04.js"));
    assert_eq!(log, vec!["TRIPLETS 32"]);
    let written = written(&batch);
    let mut first_row = vec![triplet(45, 0b00100, 10), triplet(10, 0b00010, 0x52)];
    first_row.extend((11..=18).map(|column| triplet(column, 0b00010, 0x51)));
    first_row.push(triplet(19, 0b00010, 0x53));
    assert_eq!(written[..first_row.len()], first_row[..]);
    assert_eq!(written.len(), 32);
    assert_eq!(written[28..], [triplet(50, 0b00100, 4), triplet(4, 0b00000, 2), triplet(4, 0b01011, 0x20), triplet(63, TERMINATION, NO_OBJECTS_FOLLOW)]);
    assert_read_back(&receiver, &written);
}

/// Example t05: an Active Object defined once (its definition, Background
/// Colour blue and Foreground Colour yellow) and invoked at row 4 column
/// 2, the invocation addressing the definition's own place.
#[test]
fn example_t05_invokes_an_active_local_object() {
    let (batch, log, receiver) = run_example(include_bytes!("teletext/examples/t05.js"));
    assert_eq!(log, vec!["SELECTED Tides TRIPLETS 7"]);
    let written = written(&batch);
    // The definition is triplet 3 of the packet of designation code 0:
    // after the program's two triplets and the Termination Marker.
    let number = ObjectNumber(3);
    let usage = ObjectUsage(0b11);
    let expected = vec![
        triplet(44, 0b00100, 2),
        TripletFunction::ObjectInvocation { source: ObjectSource::Local, kind: ObjectKind::Active, number }.to_triplet(),
        triplet(63, TERMINATION, OBJECTS_FOLLOW),
        TripletFunction::ObjectDefinition { usage, kind: ObjectKind::Active, number }.to_triplet(),
        triplet(0, 0b00011, 0x04),
        triplet(0, 0b00000, 0x03),
        triplet(63, TERMINATION, LAST_OBJECT_ENDS),
    ];
    assert_eq!(written, expected);
    assert_eq!(written[1].mode, 0b10001, "Active Object Invocation, row mode 10001");
    let TripletFunction::ObjectInvocation { source: ObjectSource::Local, number: invoked, .. } = written[1].function() else { panic!("an invocation") };
    assert_eq!(defined_at(&written, invoked), Some(TripletFunction::ObjectDefinition { usage, kind: ObjectKind::Active, number }));
    assert_read_back(&receiver, &written);
    // The engine draws the object from column 2 of row 4 to the end of
    // the row: its blue background holds over the Level 1 text "Tides",
    // but its yellow foreground does not, because the line's own Alpha
    // White in column 2 is Set-After and acts from column 3, after the
    // object's Foreground Colour there (Table 26; Annex A.7).
    let grid = receiver.grid();
    assert_eq!((grid.cells[4][3].foreground, grid.cells[4][3].background), (7, 4));
    assert_eq!((grid.cells[4][39].foreground, grid.cells[4][39].background), (7, 4));
    assert_eq!((grid.cells[6][3].foreground, grid.cells[6][3].background), (7, 0));
}

/// Example t06: a right side panel declared in X/28/0, and a Passive
/// Object invoked after an Origin Modifier whose column offset of 40
/// reaches it.
#[test]
fn example_t06_reaches_the_side_panel_through_an_origin_modifier() {
    let (batch, log, receiver) = run_example(include_bytes!("teletext/examples/t06.js"));
    // The example's double-height title needs two attribute cells before
    // column 1, where there is one (section 5.1 rule 3).
    assert_eq!(log, vec!["REFUSED RangeError TELETEXT_ATTRIBUTE_CELL", "TRIPLETS 51 of 208"]);
    let written = written(&batch);
    let number = ObjectNumber(4);
    assert_eq!(
        written[..5],
        [
            triplet(41, 0b00100, 0),
            triplet(40, 0b10000, 40),
            TripletFunction::ObjectInvocation { source: ObjectSource::Local, kind: ObjectKind::Passive, number }.to_triplet(),
            triplet(63, TERMINATION, OBJECTS_FOLLOW),
            TripletFunction::ObjectDefinition { usage: ObjectUsage(0b11), kind: ObjectKind::Passive, number }.to_triplet(),
        ]
    );
    assert_eq!(written[2].mode, 0b10011, "Passive Object Invocation, row mode 10011");
    // The first line of the object: row 1 below its origin, "TIDES" in
    // G0 characters (column mode 01001).
    assert_eq!(
        written[5..11],
        [
            triplet(41, 0b00100, 0),
            triplet(0, 0b01001, b'T'),
            triplet(1, 0b01001, b'I'),
            triplet(2, 0b01001, b'D'),
            triplet(3, 0b01001, b'E'),
            triplet(4, 0b01001, b'S')
        ]
    );
    assert_read_back(&receiver, &written);
    let panels = TeletextSidePanels { left: false, right: true, status_flag: true, left_columns: 0 };
    assert_eq!(batch.teletext_settings.as_ref().unwrap().side_panels, Some(panels));
    let page_data = receiver.stored().page_data.expect("X/28/0 is read");
    assert_eq!(page_data.fields.side_panels, Some(SidePanelFields { left: false, right: true, status_flag: true, left_columns: 0 }));
}

/// Example t07: Colour Table Re-mapping 2/3 (code 111) in X/28/0, CLUT 2
/// entries 1 and 6 and CLUT 3 entry 4 redefined, and "Café" written by
/// X/26 over its Level 1 fallback "Cafe": Set Active Position and one G0
/// character with its diacritical mark, the acute (mark 2).
#[test]
fn example_t07_remaps_and_writes_an_accent_over_its_fallback() {
    let (batch, log, receiver) = run_example(include_bytes!("teletext/examples/t07.js"));
    // The example's title with a background needs three attribute cells
    // before column 1, where there is one (section 5.1 rule 3).
    assert_eq!(log, vec!["REFUSED RangeError TELETEXT_ATTRIBUTE_CELL", "LEVEL 2.5"]);
    let written = written(&batch);
    assert_eq!(written, vec![triplet(43, 0b00100, 1), triplet(4, 0b10010, 0x65), triplet(63, TERMINATION, NO_OBJECTS_FOLLOW)]);
    assert_read_back(&receiver, &written);
    let settings = batch.teletext_settings.as_ref().unwrap();
    assert_eq!((settings.remapping, settings.colours.as_slice()), (0b111, &[(17, 0xF60), (22, 0x6CF), (28, 0x013)][..]));
    let page_data = receiver.stored().page_data.expect("X/28/0 is read");
    assert_eq!(page_data.fields.colours.unwrap().remapping, 0b111);
    let words = page_data.fields.colour_words.unwrap();
    assert_eq!((words[1].0, words[6].0, words[12].0), (0xF60, 0x6CF, 0x013));
    // At Level 2.5 the cyan line's spacing colour 6 draws entry 16 + 6;
    // at Level 1 it is CLUT 0's cyan, entry 6.
    assert_eq!(receiver.grid().cells[3][2].foreground, 22);
    assert_eq!(receiver.grid_at(PresentationLevel::Level1).cells[3][2].foreground, 6);
    // The Level 1 page keeps "Cafe".
    let row: Vec<u8> = batch.teletext_rows.iter().flatten().find(|row| row.row == 3).unwrap().codes[1..5].to_vec();
    assert_eq!(row, b"Cafe");
}
