#![allow(clippy::arithmetic_side_effects, clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, clippy::cast_possible_truncation, reason = "tests")]

//! Version 3's NAPLPS: the stream encoder's round trips (TODO-7734 step
//! 3), each output read back with the renderer's own reader, and the
//! host's operations end to end.

use naplps::Validator;
use naplps::fixed::FRACTION_BITS;
use naplps::operand::Reader;
use protocol::script::{ContextFlags, Level};

use super::stream::{Encoder, Lengths, NoDefinitions, Place, State, truncated};
use super::*;
use crate::host::{EventKind, Input, InputPayload};
use crate::random::SEED_BYTES;

const PAGE: i32 = 2;
const SO: u8 = 0x0E;
const SUB: u8 = 0x1A;

fn opening(context: ContextId, renderer: Renderer) -> ContextOpen {
    ContextOpen {
        context,
        api: 1,
        renderer,
        level: Level::TwoFive,
        page: 0x1A0,
        subcode: 0,
        flags: ContextFlags::default(),
        tick_divisor: 1,
        language: "en".into(),
        channel_url: "https://example.test/chan/".into(),
        page_url: "https://example.test/chan/1A0.js".into(),
        script_url: "https://example.test/chan/1A0.js".into(),
        channel_title: "Example".into(),
        seed: [9; SEED_BYTES],
        epoch_seconds: 1_800_000_000,
        zone_minutes: 0,
        keys: Vec::new(),
        sounds: Vec::new(),
        sound_files: Vec::new(),
        source_bytes: 1,
    }
}

fn host() -> Host {
    let mut host = Host::new();
    host.open(opening(ContextId::Channel, Renderer::Naplps), 100);
    host.open(opening(ContextId::Page, Renderer::Naplps), 200);
    at(&mut host, 0);
    host
}

fn at(host: &mut Host, tick: u64) {
    host.begin_step(tick);
    host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
}

fn call(host: &mut Host, op: Op, document: &str) -> Reply {
    host.call(PAGE, op.number(), &[], Payload::Text(document.as_bytes()))
}

/// Encodes `instructions` from the power-up state, as a page's first
/// paint does after its opening.
fn encode(instructions: &str) -> Result<Vec<u8>, Reply> {
    let value = json::parse("test", instructions.as_bytes())?;
    let mut encoder = Encoder::new(State::power_up(), Place::Stream, &NoDefinitions, "en");
    encoder.instructions(&value, &Path::root("test"))?;
    encoder.end();
    Ok(encoder.finish().out)
}

/// The renderer reads `bytes` whole: nothing passed over, nothing refused.
fn reads_clean(bytes: &[u8]) {
    let mut validator = Validator::new();
    let _ = validator.feed_reading(bytes);
    let diagnostics = validator.diagnostics();
    assert_eq!(diagnostics.first_passed_over, None, "the renderer passed over a byte of {bytes:02X?}");
    for refusal in naplps::Refusal::ALL {
        assert_eq!(diagnostics.count(refusal), 0, "the renderer refused {}", refusal.name());
    }
}

/// A unit-screen fraction of `steps` at `bytes`-byte operands, as the
/// renderer's fixed point holds it.
fn fixed(steps: i64, bytes: u32) -> i32 {
    let shift = FRACTION_BITS - (3 * bytes - 1);
    i32::try_from(steps << shift).unwrap()
}

/// Example 18 (`18-incremental-point.naplps.ts`), its expected bytes
/// worked by hand from clause 5.3.3.6.3: FIELD 0x38 0x51 0x40 0x40 0x47
/// 0x4F 0x44; DOMAIN's pel 0x47 0x47 0x56; INCREMENTAL POINT 0x39 0x44,
/// then 0x44 0x63 0x50 and 0x55 0x67 0x60.
#[test]
fn example_18_incremental_point_is_the_hand_worked_bytes() {
    let bytes = encode(
        r#"[
        { "op": "selectColor", "entry": 7 },
        { "op": "field", "origin": [0.5, 0.25], "size": [0.03125, -0.015625] },
        { "op": "domain", "pel": [0.0078125, -0.0078125] },
        { "op": "incrementalPoint", "packingCounter": 4, "rows": [[1, 2, 3, 4], [5, 6, 7, 8]] },
        { "op": "domain", "pel": [0, 0] },
        { "op": "field" }
    ]"#,
    )
    .unwrap();
    let expected: Vec<u8> = [
        &[SO, 0x3E, 0x5C][..],
        &[0x38, 0x51, 0x40, 0x40, 0x47, 0x4F, 0x44],
        &[0x21, 0x48, 0x47, 0x47, 0x56],
        &[0x39, 0x44, 0x44, 0x63, 0x50, 0x55, 0x67, 0x60],
        &[0x21, 0x48, 0x40, 0x40, 0x40],
        &[0x38, SUB],
    ]
    .concat();
    assert_eq!(bytes, expected);
    reads_clean(&bytes);
    // The renderer's reader gives FIELD's origin and size, and the pel,
    // as the example states them.
    let domain = Lengths::POWER_UP.domain();
    let mut field = Reader::new(&bytes[4..10]);
    let origin = field.point(domain).unwrap();
    let size = field.point(domain).unwrap();
    assert_eq!((origin.x, origin.y, size.x, size.y), (fixed(128, 3), fixed(64, 3), fixed(8, 3), fixed(-4, 3)));
    let pel = Reader::new(&bytes[12..15]).point(domain).unwrap();
    assert_eq!((pel.x, pel.y), (fixed(2, 3), fixed(-2, 3)));
}

/// A row that does not fill the field across from where it starts is
/// refused (section 7.7), naming clause 5.3.3.6.3.
#[test]
fn an_incremental_point_row_of_the_wrong_length_is_refused() {
    let refused = encode(
        r#"[
        { "op": "field", "origin": [0.5, 0.25], "size": [0.03125, -0.015625] },
        { "op": "domain", "pel": [0.0078125, -0.0078125] },
        { "op": "incrementalPoint", "packingCounter": 4, "rows": [[1, 2, 3]] }
    ]"#,
    )
    .unwrap_err();
    let Reply::Type(message) = refused else { panic!("{refused:?}") };
    assert!(message.contains("5.3.3.6.3") && message.contains("rows[0]"), "{message}");
}

/// Example 15's fragment (`15-own-art.naplps.ts`) is the bytes its typed
/// form writes: DOMAIN three-byte operands with a pel of nothing, SELECT
/// COLOR entry 4, SET & RECTANGLE (FILLED) at (1/4, 1/4) sized 1/2 by
/// 1/4, and WAIT half a second; and it passes the raw escape's rules.
#[test]
fn example_15_art_is_its_typed_form_and_passes_as_raw() {
    const ART: [u8; 19] = [SO, 0x21, 0x48, 0x40, 0x40, 0x40, 0x3e, 0x50, 0x33, 0x49, 0x40, 0x40, 0x51, 0x40, 0x40, 0x3d, 0x5c, 0x45, SUB];
    let typed = encode(
        r#"[
        { "op": "domain", "multiValueBytes": 3, "pel": [0, 0] },
        { "op": "selectColor", "entry": 4 },
        { "op": "setRectangle", "filled": true, "pairs": [[[0.25, 0.25], [0.5, 0.25]]] },
        { "op": "wait", "tenths": 5 }
    ]"#,
    )
    .unwrap();
    assert_eq!(typed, ART.to_vec());
    reads_clean(&typed);
    let art = ART.map(i64::from).map(|byte| byte.to_string()).join(",");
    let raw = encode(&format!(r#"[{{ "op": "raw", "bytes": [{art}] }}]"#)).unwrap();
    assert!(raw.windows(ART.len()).any(|window| window == ART), "the fragment is written as it is");
    reads_clean(&raw);
    // Its WAIT is counted; RESET in a fragment is refused (rule 4).
    let refused = encode(r#"[{ "op": "raw", "bytes": [14, 32, 127, 127] }]"#).unwrap_err();
    assert!(matches!(&refused, Reply::Type(message) if message.contains("RESET")), "{refused:?}");
}

/// Clause 5.3.1.1 and Appendix B: a coordinate is written as the two's
/// complement fraction of 3n - 1 bits truncated to the step below, at each
/// multi-value length n from 1 to 8; 0.3 and -0.3, worked by hand
/// (0.3 × 2^(3n - 1), rounded down).
#[test]
fn a_coordinate_is_truncated_to_the_step_below_at_every_length() {
    const WORKED: [(u8, i64, i64); 8] =
        [(1, 1, -2), (2, 9, -10), (3, 76, -77), (4, 614, -615), (5, 4_915, -4_916), (6, 39_321, -39_322), (7, 314_572, -314_573), (8, 2_516_582, -2_516_583)];
    for (bytes, up, down) in WORKED {
        let lengths = Lengths { multi: bytes, single: 1 };
        assert_eq!((truncated(0.3, lengths), truncated(-0.3, lengths)), (up, down), "{bytes} bytes");
        let written = encode(&format!(r#"[{{ "op": "domain", "multiValueBytes": {bytes} }}, {{ "op": "pointSet", "to": [0.3, -0.3] }}]"#)).unwrap();
        reads_clean(&written);
        // SO, DOMAIN and its byte, POINT SET, then the operand.
        let operand = &written[4..4 + usize::from(bytes)];
        let point = Reader::new(operand).point(lengths.domain()).unwrap();
        assert_eq!((point.x, point.y), (fixed(up, u32::from(bytes)), fixed(down, u32::from(bytes))), "{bytes} bytes");
    }
    // A coordinate of 1 or more is outside the range (clause 5.3.1.1).
    let refused = encode(r#"[{ "op": "pointSet", "to": [1, 0] }]"#).unwrap_err();
    assert!(matches!(&refused, Reply::Range(message) if message.contains("5.3.1.1")), "{refused:?}");
}

/// FIELD with an origin alone is not one of its forms (clause 5.3.3.6.2);
/// INCREMENTAL POLYGON refuses `f` (clause 5.3.3.6.5); BLINK's delay may be
/// left out on the last group only (section 7.9).
#[test]
fn the_forms_the_standard_does_not_have_are_refused() {
    for (instructions, clause) in [
        (r#"[{ "op": "field", "origin": [0.1, 0.1] }]"#, "5.3.3.6.2"),
        (r#"[{ "op": "incrementalPolygon", "step": [0.01, 0.01], "moves": "xfy" }]"#, "5.3.3.6.5"),
        (r#"[{ "op": "blink", "groups": [{ "to": 0, "on": 5, "off": 5 }, { "to": 1, "on": 5, "off": 5 }] }]"#, "5.3.2.7.3"),
    ] {
        let refused = encode(instructions).unwrap_err();
        assert!(matches!(&refused, Reply::Type(message) if message.contains(clause)), "{instructions}: {refused:?}");
    }
}

/// The forms TODO-7734 step 3 names, written as the clauses lay them out.
#[test]
fn the_operand_forms_are_the_clauses_layouts() {
    // SET & LINE (RELATIVE) 2/11: start absolute, end displaced (5.3.3.2.5).
    assert_eq!(
        encode(r#"[{ "op": "setLine", "relative": true, "pairs": [[[0.25, 0.25], [0.5, 0]]] }]"#).unwrap(),
        vec![SO, 0x2B, 0x49, 0x40, 0x40, 0x50, 0x40, 0x40, SUB]
    );
    // SELECT COLOR's four forms (5.3.2.6): none; an entry; two; two the same.
    assert_eq!(encode(r#"[{ "op": "selectColor" }]"#).unwrap(), vec![SO, 0x3E, SUB]);
    assert_eq!(encode(r#"[{ "op": "selectColor", "entry": 8 }]"#).unwrap(), vec![SO, 0x3E, 0x60, SUB]);
    assert_eq!(encode(r#"[{ "op": "selectColor", "entry": 8, "background": 1 }]"#).unwrap(), vec![SO, 0x3E, 0x60, 0x44, SUB]);
    assert_eq!(
        encode(r#"[{ "op": "selectColor", "entry": 8 }, { "op": "selectColor", "background": 1 }]"#).unwrap(),
        vec![SO, 0x3E, 0x60, 0x3E, 0x44, 0x44, SUB]
    );
    // WAIT of 70 tenths: the format byte, then 63 and 7 (5.3.2.8).
    assert_eq!(encode(r#"[{ "op": "wait", "tenths": 70 }]"#).unwrap(), vec![SO, 0x3D, 0x5C, 0x7F, 0x47, SUB]);
    // INCREMENTAL LINE: "dd^" is 11 11 00 10, padded with 00 01 (Tables 16, 17).
    assert_eq!(
        encode(r#"[{ "op": "incrementalLine", "step": [0.0078125, -0.0078125], "moves": "dd^" }]"#).unwrap(),
        vec![SO, 0x3A, 0x47, 0x47, 0x56, 0x7C, 0x61, SUB]
    );
    // RESET by Tables 14 and 15: DOMAIN, colour mode 1 white, screen to
    // nominal black; texture and macros.
    assert_eq!(
        encode(r#"[{ "op": "reset", "domain": true, "colorMode": "mode-1-white", "screen": "nominal-black", "texture": true, "macros": true }]"#).unwrap(),
        vec![SO, 0x20, 0x4F, 0x58, SUB]
    );
    // A white colour at three bytes: every bit of each primary (5.3.2.5.1).
    assert_eq!(encode(r#"[{ "op": "setColor", "colors": [{ "green": 1, "red": 1, "blue": 1 }] }]"#).unwrap(), vec![SO, 0x3C, 0x7F, 0x7F, 0x7F, SUB]);
    // NSR takes a row and a column together (6.1.6.5).
    assert_eq!(encode(r#"[{ "op": "nonSelectiveReset", "row": 1, "column": 2 }]"#).unwrap(), vec![0x1F, 0x41, 0x42]);
}

/// Section 7.4: what a TEXT instruction leaves out is unchanged, after a
/// size control too, which sets the character field alone (clauses 6.2.7.6
/// to 6.2.7.10). The code before it forgot TEXT's attributes at a size
/// control and refused the next TEXT that left the rotation out
/// (TODO-8014, the documentation's example 16-text.naplps).
#[test]
fn a_text_after_a_size_control_keeps_what_it_leaves_out() {
    // The byte after TEXT's opcode: DATA_BIT, spacing (b5 b4), path (b3 b2), rotation (b1 b0), clause 5.3.2.3.
    let fixed_byte = |bytes: &[u8]| bytes[bytes.iter().rposition(|&byte| byte == stream::opcode::TEXT).unwrap() + 1];
    let normal = encode(r#"[{ "op": "size", "size": "normal" }, { "op": "text", "spacing": 1.25, "rowSpacing": 1.5 }]"#).unwrap();
    reads_clean(&normal);
    assert_eq!(fixed_byte(&normal), 0x40 | (1 << 4), "spacing 5/4, path right, rotation 0");
    let kept =
        encode(r#"[{ "op": "text", "rotation": 90, "path": "up" }, { "op": "size", "size": "double-size" }, { "op": "text", "spacing": 1.25 }]"#).unwrap();
    reads_clean(&kept);
    assert_eq!(fixed_byte(&kept), 0x40 | (1 << 4) | (2 << 2) | 1, "spacing 5/4 given, path up and rotation 90 kept");
}

/// `gridText` writes six-byte DOMAIN, TEXT with the cell's field, POINT
/// SET at the cell's lower left, the characters, then TEXT, DOMAIN and
/// the drawing point back (DEC-7716 items 4 to 6).
#[test]
fn grid_text_writes_the_cell_then_puts_the_state_back() {
    let bytes = encode(r#"[{ "op": "gridText", "row": 0, "column": 0, "text": "A" }]"#).unwrap();
    reads_clean(&bytes);
    assert_eq!(&bytes[..3], &[SO, 0x21, 0x54], "DOMAIN at six-byte multi-values");
    assert!(bytes.windows(2).any(|window| window == [0x0F, b'A']), "the character in the primary set: {bytes:02X?}");
    // The field: 1,638 by 2,730 steps of 1/131072 (DEC-7716 item 4).
    let text = bytes.iter().position(|byte| *byte == 0x22).unwrap();
    let field = Reader::new(&bytes[text + 3..text + 9]).point(Lengths { multi: 6, single: 1 }.domain()).unwrap();
    assert_eq!((field.x, field.y), (fixed(1_638, 6), fixed(2_730, 6)));
    // DOMAIN back to three bytes before the end.
    assert!(bytes.windows(2).any(|window| window == [0x21, 0x48]), "DOMAIN back: {bytes:02X?}");
}

/// The host end to end: a paint opens the generation (RESET, then NSR)
/// and appends the instructions; `colorMap.define` allocates entry 1 and
/// sets it by SELECT COLOR, SET COLOR and SELECT COLOR back; `repaint`
/// opens a new generation with the entry and the macro defined again.
#[test]
fn the_operations_write_the_stream() {
    let mut host = host();
    assert_eq!(call(&mut host, Op::NP_PAINT, r#"[{ "op": "pointSet", "to": [0.5, 0.25] }]"#), Reply::Undefined);
    let append = host.take_batch(0, &[]).naplps.unwrap();
    assert!(append.new_generation);
    assert_eq!(&append.bytes[..4], &[SO, 0x20, 0x7F, 0x7F], "RESET with both bytes 7/15");
    assert!(append.bytes.ends_with(&[0x1F, SO, 0x24, 0x51, 0x40, 0x40, SUB]), "NSR, then the POINT SET: {:02X?}", append.bytes);
    reads_clean(&append.bytes);
    at(&mut host, 1);
    assert_eq!(call(&mut host, Op::NP_COLOR_DEFINE, r#"{ "name": "sea", "color": { "green": 0, "red": 0, "blue": 1 } }"#), Reply::Int(1));
    let append = host.take_batch(0, &[]).naplps.unwrap();
    // Colour mode 0 is in force and the PDI set still in use: SELECT
    // COLOR 1, SET COLOR blue, SELECT COLOR back.
    assert_eq!(append.bytes, vec![0x3E, 0x44, 0x3C, 0x49, 0x49, 0x49, 0x3E, SUB]);
    at(&mut host, 2);
    assert_eq!(call(&mut host, Op::NP_DEFINE_MACRO, r#"{ "id": "dot", "instructions": [{ "op": "point", "to": [[0, 0]] }] }"#), Reply::Undefined);
    let append = host.take_batch(0, &[]).naplps.unwrap();
    assert_eq!(append.bytes, vec![0x1B, 0x40, 0x20, SO, 0x26, 0x40, 0x40, 0x40, SUB, 0x1B, 0x45]);
    // An unchanged DEF MACRO body sends nothing (section 7.6).
    at(&mut host, 3);
    assert_eq!(call(&mut host, Op::NP_DEFINE_MACRO, r#"{ "id": "dot", "instructions": [{ "op": "point", "to": [[0, 0]] }] }"#), Reply::Undefined);
    assert_eq!(host.take_batch(0, &[]).naplps, None);
    // A repaint goes out in its own step, a few ticks after the first
    // generation (DEC-8338).
    at(&mut host, 4);
    assert_eq!(call(&mut host, Op::NP_REPAINT, r#"[{ "op": "macro", "id": "dot" }]"#), Reply::Undefined);
    let append = host.take_batch(0, &[]).naplps.unwrap();
    assert!(append.new_generation);
    let bytes = &append.bytes;
    assert!(bytes.windows(3).any(|window| window == [0x1B, 0x40, 0x20]), "the macro again: {bytes:02X?}");
    assert!(bytes.windows(8).any(|window| window == [0x3E, 0x44, 0x3C, 0x49, 0x49, 0x49, SUB, 0x1F]), "the entry again, then NSR: {bytes:02X?}");
    assert!(bytes.windows(8).any(|window| window == [0x1B, 0x2B, 0x7A, 0x1D, 0x20, 0x1B, 0x2B, 0x7D]), "the call: {bytes:02X?}");
    reads_clean(bytes);
}

/// TODO-7754 step 5, DEC-8338: a script's repaints are not held to a count
/// of ticks between generations. Two repaints ten ticks apart each go out
/// in their own step as a new generation; the decoder's drawing meter,
/// rebuild meter and repaint meter (REQ-7617) pace what they cost. Before,
/// the second was held until thirty ticks had passed (`NAPLPS_REPAINT_TICKS`).
#[test]
fn repaints_ten_ticks_apart_each_go_out_as_a_generation() {
    let mut host = host();
    assert_eq!(call(&mut host, Op::NP_PAINT, r#"[{ "op": "pointSet", "to": [0.5, 0.25] }]"#), Reply::Undefined);
    assert!(host.take_batch(0, &[]).naplps.unwrap().new_generation);
    for tick in [10, 20] {
        at(&mut host, tick);
        assert_eq!(call(&mut host, Op::NP_REPAINT, r#"[{ "op": "pointSet", "to": [0.25, 0.25] }]"#), Reply::Undefined);
        let append = host.take_batch(0, &[]).naplps.expect("the repaint goes out in its own step");
        assert!(append.new_generation, "tick {tick}");
        assert_eq!(&append.bytes[..4], &[SO, 0x20, 0x7F, 0x7F], "RESET with both bytes 7/15");
        reads_clean(&append.bytes);
    }
}

/// DEC-8338: a colour's name may be as long as an object's label, the
/// one bound on a name a script gives a NAPLPS thing (`MAX_LABEL_BYTES`,
/// 255 bytes); one byte more is a `RangeError` naming
/// `MAX_COLOUR_NAME_BYTES`. Before, a name was at most 32 bytes.
#[test]
fn a_colour_name_may_be_as_long_as_a_label() {
    let mut host = host();
    let named = |length: usize| format!(r#"{{ "name": "{}", "color": {{ "green": 0, "red": 0, "blue": 1 }} }}"#, "n".repeat(length));
    assert_eq!(call(&mut host, Op::NP_COLOR_DEFINE, &named(crate::limits::MAX_LABEL_BYTES)), Reply::Int(1));
    match call(&mut host, Op::NP_COLOR_DEFINE, &named(crate::limits::MAX_LABEL_BYTES + 1)) {
        Reply::Range(message) => assert!(message.starts_with("MAX_COLOUR_NAME_BYTES"), "{message}"),
        other => panic!("{other:?}"),
    }
}

/// The objects record by id (section 7.10): the unit screen as whole
/// dots of 960 by 540, a macro defined at other lengths refused as a
/// frame, and bounds, overlaps and hits.
#[test]
fn objects_are_placed_in_dots_and_found_by_id() {
    let mut host = host();
    call(&mut host, Op::NP_DEFINE_MACRO, r#"{ "id": "dot", "instructions": [{ "op": "point", "to": [[0, 0]] }] }"#);
    call(&mut host, Op::NP_DEFINE_MACRO, r#"{ "id": "long", "instructions": [], "options": { "domain": { "multiValueBytes": 4 } } }"#);
    let object = |id: &str, frame: &str, x: f64| {
        format!(r#"{{ "id": "{id}", "object": {{ "frames": ["{frame}"], "x": {x}, "y": 0.25, "width": 0.125, "height": 0.0625, "class": "rock" }} }}"#)
    };
    let made = host.call(PAGE, Op::NP_OBJECT.number(), &[1], Payload::Text(object("a", "dot", 0.25).as_bytes()));
    assert!(matches!(made, Reply::Int(handle) if handle > 0), "{made:?}");
    let refused = host.call(PAGE, Op::NP_OBJECT.number(), &[1], Payload::Text(object("b", "long", 0.25).as_bytes()));
    assert!(matches!(&refused, Reply::Type(message) if message.contains("6.2.2")), "{refused:?}");
    host.call(PAGE, Op::NP_OBJECT.number(), &[1], Payload::Text(object("c", "dot", 0.3).as_bytes()));
    let record = host.take_batch(0, &[]).naplps_objects.unwrap();
    let first = &record.objects[0];
    // left 240, top round(540 - 0.3125 × 960) = 240, 120 by 60.
    assert_eq!((first.x, first.y, first.width, first.height), (240, 240, 120, 60));
    assert_eq!(call(&mut host, Op::NP_BOUNDS, "a"), Reply::Text(r#"{"x":0.25,"y":0.25,"width":0.125,"height":0.0625}"#.into()));
    assert_eq!(call(&mut host, Op::NP_OVERLAPS, r#"{ "a": "a", "b": "c" }"#), Reply::Int(1));
    assert_eq!(call(&mut host, Op::NP_HITS, r#"{ "id": "a", "target": ".rock" }"#), Reply::Text(r#"["c"]"#.into()));
    assert_eq!(call(&mut host, Op::NP_SET, r#"{ "target": ".rock", "changes": { "shown": false } }"#), Reply::Int(2));
    assert_eq!(call(&mut host, Op::NP_BOUNDS, "a"), Reply::Text("null".into()));
    assert_eq!(call(&mut host, Op::NP_ANIMATE, r#"{ "operation": "move", "id": "c", "x": 0.5, "y": 0.25 }"#), Reply::Undefined);
    assert_eq!(call(&mut host, Op::NP_REMOVE, ".rock"), Reply::Int(2));
}

/// `measure` (operation 312) in the unit screen: three characters of the
/// default field, 3/40 by 5/128.
#[test]
fn measure_gives_the_unit_screen() {
    let mut host = host();
    let Reply::Text(answer) = call(&mut host, Op::NP_MEASURE, r#"{ "text": "abc" }"#) else { panic!("measure gives JSON") };
    let answer = json::parse("test", answer.as_bytes()).unwrap();
    let number = |name: &str| match answer.member(name) {
        Some(Value::Number(number)) => *number,
        other => panic!("{name}: {other:?}"),
    };
    assert!((number("width") - 0.075).abs() < 1e-12 && (number("height") - 0.039_062_5).abs() < 1e-12);
    let (width, height) = measure_text("ab", &Path::root("test"), None, "en").unwrap();
    assert!((width - 0.05).abs() < 1e-12 && (height - 0.039_062_5).abs() < 1e-12);
}

const CHANNEL: i32 = 1;

/// Section 3.1 (TODO-7961): the channel context defines the macros its
/// objects use, from the one macro set it shares with the page (DEC-8009
/// item 4), and draws an object
/// by one; it may not execute a macro into the picture stream (DEFP
/// MACRO), and a macro of the page's is not its to name, nor its the
/// page's. This failed on 50771b6d, which refused every definition from
/// the channel context.
#[test]
fn the_channel_context_defines_its_macros_and_draws_its_objects_by_them() {
    let mut host = host();
    let page_dot = r#"{ "id": "dot", "instructions": [{ "op": "point", "to": [[0, 0]] }] }"#;
    assert_eq!(call(&mut host, Op::NP_DEFINE_MACRO, page_dot), Reply::Undefined);
    let page_bytes = host.take_batch(0, &[]).naplps.unwrap().bytes;
    host.begin_callback(ContextId::Channel, Some(EventKind::TICK), 0);
    let channel = |host: &mut Host, op: Op, ints: &[i32], document: &str| host.call(CHANNEL, op.number(), ints, Payload::Text(document.as_bytes()));
    let beacon = r#"{ "id": "lamp", "instructions": [{ "op": "setRectangle", "pairs": [[[0, 0], [0.0625, 0.0625]]], "filled": true }] }"#;
    assert_eq!(channel(&mut host, Op::NP_DEFINE_MACRO, &[], beacon), Reply::Undefined);
    let bytes = host.take_batch(1, &[]).naplps.unwrap().bytes;
    // DEF MACRO, the next free code of the one pool both contexts share
    // (DEC-8009 item 4), not the page's first.
    let at_definition = bytes.windows(2).position(|window| window == [0x1B, 0x40]).expect("a DEF MACRO");
    let code = bytes[at_definition + 2];
    assert_eq!(code, 0x21, "the channel's macro code {code:#04X}");
    assert!(page_bytes.windows(3).any(|window| window == [0x1B, 0x40, 0x20]), "the page's took the first code");
    reads_clean(&bytes);
    // An object drawn by it, and host-run animation of it.
    let object = r#"{ "id": "beacon", "object": { "frames": ["lamp"], "x": 0.9, "y": 0.5, "width": 0.0625, "height": 0.0625, "layer": 3 } }"#;
    let made = channel(&mut host, Op::NP_OBJECT, &[1], object);
    assert!(matches!(made, Reply::Int(handle) if handle > 0), "{made:?}");
    let record = host.take_batch(2, &[]).naplps_objects.unwrap();
    assert_eq!(record.objects.iter().map(|one| one.frames.clone()).collect::<Vec<_>>(), vec![vec![code]]);
    let animated = channel(
        &mut host,
        Op::NP_ANIMATION_START,
        &[],
        r#"{ "id": "beacon", "keyframes": [{ "shown": true }, { "shown": false }], "timing": { "duration": 1000 } }"#,
    );
    assert!(matches!(animated, Reply::Int(_)), "{animated:?}");
    // What is the page's is not the channel's: DEFP MACRO draws into the
    // picture stream, the page's macro is not its to call, and its own
    // macro is not the page's.
    let executed = channel(&mut host, Op::NP_DEFINE_MACRO, &[], r#"{ "id": "now", "instructions": [], "options": { "execute": true } }"#);
    assert!(matches!(&executed, Reply::Type(message) if message.contains("DEFP MACRO")), "{executed:?}");
    let theirs = channel(&mut host, Op::NP_OBJECT, &[1], r#"{ "id": "other", "object": { "frames": ["dot"], "x": 0, "y": 0, "width": 0.1, "height": 0.1 } }"#);
    assert!(matches!(&theirs, Reply::Type(message) if message.contains("no macro has the id")), "{theirs:?}");
    let painted = channel(&mut host, Op::NP_PAINT, &[], r#"[{ "op": "clearScreen" }]"#);
    assert!(matches!(&painted, Reply::Type(message) if message.contains("page context's")), "{painted:?}");
    at(&mut host, 3);
    let mine = host.call(
        PAGE,
        Op::NP_OBJECT.number(),
        &[1],
        Payload::Text(br#"{ "id": "other", "object": { "frames": ["lamp"], "x": 0, "y": 0, "width": 0.1, "height": 0.1 } }"#),
    );
    assert!(matches!(&mine, Reply::Type(message) if message.contains("no macro has the id")), "{mine:?}");
}

/// A page's script that arrives late opens the page context after the
/// channel context drew its share on the page at `pageshow` (section
/// 3.1; DEC-7965 item 4). The channel's region stays, its handle still
/// names it, and the record is sent again with the page context; at
/// `pagehide` it goes with the page. On the old host the channel context
/// could not draw before the page context opened, and the page context's
/// opening wiped the whole cast, the channel's share with it.
#[test]
fn a_page_context_opened_late_keeps_what_the_channel_context_drew() {
    let mut host = Host::new();
    host.open(opening(ContextId::Channel, Renderer::Naplps), 100);
    host.begin_step(0);
    let page = 0x1A0;
    let shown = Input {
        kind: EventKind::PAGE_SHOW,
        ints: [page, 0, i32::from(Renderer::Naplps.code()), 0],
        payload: InputPayload::Text("https://example.test/chan/1A0".into()),
    };
    assert!(host.take_in(ContextId::Channel, &shown));
    host.begin_callback(ContextId::Channel, Some(EventKind::PAGE_SHOW), page);
    let region = r#"{ "id": "beacon", "region": { "x": 0.875, "y": 0.5, "width": 0.0625, "height": 0.0625, "cover": 0 } }"#;
    let made = host.call(CHANNEL, Op::NP_OBJECT.number(), &[cast::KIND_REGION_OBJECT], Payload::Text(region.as_bytes()));
    let Reply::Int(handle) = made else { panic!("the channel context draws on a NAPLPS page with no script yet: {made:?}") };
    host.end_callback();
    let first = host.take_batch(0, &[]).naplps_objects.expect("the channel's region is sent");
    let numbers = |record: &protocol::script::batch::NaplpsObjects| record.objects.iter().map(|object| object.number).collect::<Vec<_>>();
    let beacon = numbers(&first);
    assert_eq!(beacon.len(), 1);
    // The page's script arrives: its context opens on the page shown.
    host.open(opening(ContextId::Page, Renderer::Naplps), 200);
    at(&mut host, 1);
    assert!(host.naplps.is_thing(ContextId::Channel, handle), "the channel's handle still names its region");
    let again = host.take_batch(1, &[]).naplps_objects.expect("the channel's region is sent again with the page context");
    assert_eq!(numbers(&again), beacon);
    host.end_callback();
    // The page's script replaced on the page shown: closed and opened
    // again with no pagehide, and the channel's region stays.
    host.close(ContextId::Page);
    host.open(opening(ContextId::Page, Renderer::Naplps), 200);
    assert!(host.naplps.is_thing(ContextId::Channel, handle), "the channel's region outlives the page's script");
    // At pagehide it goes with the page.
    host.close(ContextId::Page);
    let hidden = Input { kind: EventKind::PAGE_HIDE, ints: [page, 0, 0, 0], payload: InputPayload::None };
    assert!(host.take_in(ContextId::Channel, &hidden));
    assert!(!host.naplps.is_thing(ContextId::Channel, handle), "the channel's region went with the page");
    assert!(!host.naplps.drawn());
}

/// A channel context's DEF MACRO on a NAPLPS page whose page context has
/// opened no generation (a page with no script of its own, or one whose
/// script has not arrived yet) is appended to the stream as it stands:
/// opening a generation there would RESET the page file's picture
/// (TODO-7961, TODO-7972). A page context that opens late writes the
/// channel's macro again after its own generation's RESET.
#[test]
fn a_channel_macro_on_a_page_with_no_generation_opens_none() {
    let mut host = Host::new();
    host.open(opening(ContextId::Channel, Renderer::Naplps), 100);
    host.begin_step(0);
    let page = 0x1A0;
    let shown = Input {
        kind: EventKind::PAGE_SHOW,
        ints: [page, 0, i32::from(Renderer::Naplps.code()), 0],
        payload: InputPayload::Text("https://example.test/chan/1A0".into()),
    };
    assert!(host.take_in(ContextId::Channel, &shown));
    host.begin_callback(ContextId::Channel, Some(EventKind::PAGE_SHOW), page);
    let lamp = r#"{ "id": "lamp", "instructions": [{ "op": "setRectangle", "pairs": [[[0, 0], [0.0625, 0.0625]]], "filled": true }] }"#;
    assert_eq!(host.call(CHANNEL, Op::NP_DEFINE_MACRO.number(), &[], Payload::Text(lamp.as_bytes())), Reply::Undefined);
    host.end_callback();
    let appended = host.take_batch(0, &[]).naplps.expect("the channel's DEF MACRO is sent");
    assert!(!appended.new_generation, "no generation is opened over the page file's picture");
    assert!(!appended.bytes.windows(2).any(|window| window == [SO, stream::opcode::RESET]), "no RESET: {:02X?}", appended.bytes);
    assert!(
        appended.bytes.starts_with(&[0x1B, stream::c1::DEF_MACRO]) && appended.bytes.ends_with(&[0x1B, stream::c1::END]),
        "the DEF MACRO alone: {:02X?}",
        appended.bytes
    );
    reads_clean(&appended.bytes);
    // The page's script arrives and paints: its generation opens with
    // RESET, which clears every macro, and defines the channel's again.
    host.open(opening(ContextId::Page, Renderer::Naplps), 200);
    at(&mut host, 1);
    assert_eq!(call(&mut host, Op::NP_PAINT, r#"[{ "op": "clearScreen" }]"#), Reply::Undefined);
    let generation = host.take_batch(1, &[]).naplps.expect("the page's paint");
    assert!(generation.new_generation);
    assert!(
        generation.bytes.windows(appended.bytes.len()).any(|window| window == appended.bytes.as_slice()),
        "the channel's macro is defined again in the page's generation: {:02X?}",
        generation.bytes
    );
}

/// The tick the test's cycles start at: their operations are applied at
/// tick 0, and a cycle starts at the tick after (ANIM-14).
const CYCLE_START: u32 = 1;

/// ANIM-14's frame of a cycle of frames 0 and 1, `period` ticks a frame,
/// started at [`CYCLE_START`], with the engine's own reckoning.
fn cycle_frame(period: u16, tick: u32) -> u16 {
    neoteletext_rules::animate::Cycle { first: 0, last: 1, period, once: false, start: CYCLE_START }.frame_at(tick).0
}

/// A record of the objects makes the receiver forget every object's
/// animation state (ANIM-6, ANIM-11), but removing one object leaves the
/// others' cycles running as they were started (script-api.md section
/// 7.10, `remove`; ANIM-14): the channel context's beacon, cycled every 60
/// ticks, and the page's gull, every 15, keep their phase while the page
/// removes two of its moving kites (TODO-7993). The receiver here is the
/// engine's own animation state, given each step's batch at the step's
/// tick as the decoder gives it, and the host is stepped only at the
/// page's ticks, every other one, and the ticks the host asks to be
/// stepped at. On every tick each object shows ANIM-14's frame for the
/// cycle as the script started it, except that on the last tick of a
/// round, where the host may start the receiver's cycle again in phase,
/// the operation shows the first frame a tick early (ANIM-14: the frame
/// is `first` from the operation's own tick). On d5d23b5f the host sent
/// each cycle again from its first frame with the record, so the beacon
/// started again at each removal.
#[test]
fn removing_an_object_leaves_every_other_cycle_in_phase() {
    const BEACON_PERIOD: u16 = 60;
    const GULL_PERIOD: u16 = 15;
    const PAGE_TICKS: u64 = 2;
    const REMOVALS: [(u64, &str); 2] = [(100, "kite-0"), (230, "kite-1")];
    const LAST_TICK: u64 = 400;
    const KITE_DRIFT: f64 = 0.001;
    let mut host = host();
    let made = |reply: Reply| match reply {
        Reply::Int(handle) => cast::Cast::object_number(handle).unwrap(),
        other => panic!("{other:?}"),
    };
    let square = |id: &str, filled: bool| {
        format!(r#"{{ "id": "{id}", "instructions": [{{ "op": "setRectangle", "pairs": [[[0, 0], [0.01, 0.01]]], "filled": {filled} }}] }}"#)
    };
    for (id, filled) in [("up", true), ("down", false), ("kite", true)] {
        assert_eq!(call(&mut host, Op::NP_DEFINE_MACRO, &square(id, filled)), Reply::Undefined);
    }
    let gull = made(host.call(
        PAGE,
        Op::NP_OBJECT.number(),
        &[1],
        Payload::Text(br#"{ "id": "gull", "object": { "frames": ["up", "down"], "x": 0.1, "y": 0.2, "width": 0.05, "height": 0.025, "layer": 2 } }"#),
    ));
    let cycle = |id: &str, period: u16| format!(r#"{{ "operation": "cycle", "id": "{id}", "first": 0, "last": 1, "periodTicks": {period} }}"#);
    assert_eq!(call(&mut host, Op::NP_ANIMATE, &cycle("gull", GULL_PERIOD)), Reply::Undefined);
    let mut kites: Vec<(String, f64)> = Vec::new();
    for index in 0_u8..3 {
        let id = format!("kite-{index}");
        let x = 0.9 - f64::from(index) * 0.1;
        let object = format!(r#"{{ "id": "{id}", "object": {{ "frames": ["kite"], "x": {x}, "y": 0.3, "width": 0.03, "height": 0.05, "layer": 1 }} }}"#);
        made(host.call(PAGE, Op::NP_OBJECT.number(), &[1], Payload::Text(object.as_bytes())));
        kites.push((id, x));
    }
    host.end_callback();
    host.begin_callback(ContextId::Channel, Some(EventKind::TICK), 0);
    let channel = |host: &mut Host, op: Op, ints: &[i32], document: &str| host.call(CHANNEL, op.number(), ints, Payload::Text(document.as_bytes()));
    for (id, filled) in [("lit", true), ("dark", false)] {
        assert_eq!(channel(&mut host, Op::NP_DEFINE_MACRO, &[], &square(id, filled)), Reply::Undefined);
    }
    let beacon = made(channel(
        &mut host,
        Op::NP_OBJECT,
        &[1],
        r#"{ "id": "beacon", "object": { "frames": ["lit", "dark"], "x": 0.95, "y": 0.5, "width": 0.02, "height": 0.02, "layer": 3 } }"#,
    ));
    assert_eq!(channel(&mut host, Op::NP_ANIMATE, &[], &cycle("beacon", BEACON_PERIOD)), Reply::Undefined);
    host.end_callback();

    let mut states: std::collections::BTreeMap<u16, neoteletext_rules::animate::AnimationState> = std::collections::BTreeMap::new();
    let mut whole_at = Vec::new();
    let mut tick = 0_u64;
    let mut batch = host.take_batch(0, &[]);
    for shown in 0..=LAST_TICK {
        let receiver_tick = u32::try_from(shown).unwrap();
        if shown == tick {
            // The decoder's order: the record, then the operations.
            if let Some(record) = &batch.naplps_objects {
                if record.one {
                    states.remove(&record.objects[0].number);
                } else {
                    states.clear();
                    whole_at.push(shown);
                }
            }
            for operation in batch.animate.iter().flatten() {
                states.entry(operation.target.number).or_default().apply(operation.kind, (0, 0), receiver_tick);
            }
        }
        for (number, period, name) in [(beacon, BEACON_PERIOD, "beacon"), (gull, GULL_PERIOD, "gull")] {
            let frame = states.get(&number).map_or(0, |state| state.frame_at(receiver_tick));
            let expected = cycle_frame(period, receiver_tick);
            // Two frames a round.
            let round_ends = (receiver_tick + 1 - CYCLE_START).is_multiple_of(u32::from(period) * 2);
            assert!(
                frame == expected || (round_ends && frame == 0),
                "the {name} shows frame {frame} at tick {shown}, where its cycle shows {expected}; the records of every object went at ticks {whole_at:?}"
            );
        }
        if shown == tick {
            let page_tick = (tick / PAGE_TICKS + 1) * PAGE_TICKS;
            let due = [host.next_due(ContextId::Channel), host.next_due(ContextId::Page)].into_iter().flatten().filter(|due| *due > tick).min();
            tick = due.map_or(page_tick, |due| due.min(page_tick));
            if tick.is_multiple_of(PAGE_TICKS) {
                at(&mut host, tick);
                if let Some(&(_, id)) = REMOVALS.iter().find(|(at, _)| *at == tick) {
                    assert_eq!(call(&mut host, Op::NP_REMOVE, id), Reply::Int(1));
                    kites.retain(|(kite, _)| kite != id);
                }
                for (id, x) in &mut kites {
                    *x -= KITE_DRIFT;
                    let moved = format!(r#"{{ "operation": "move", "id": "{id}", "x": {x}, "y": 0.3 }}"#);
                    assert_eq!(call(&mut host, Op::NP_ANIMATE, &moved), Reply::Undefined);
                }
                host.end_callback();
            } else {
                host.begin_step(tick);
            }
            batch = host.take_batch(u32::try_from(tick).unwrap(), &[]);
        }
    }
    let expected: Vec<u64> = core::iter::once(0).chain(REMOVALS.iter().map(|(at, _)| *at)).collect();
    assert_eq!(whole_at, expected, "a record of every object first, then at each removal and only there");
}

/// A call that throws changes nothing (script-api.md's conventions), and
/// the first one that would open a generation is no exception: its RESET
/// is not left staged, so the page file's picture stays (the fuzz target
/// `script_raw_escape`'s seed `naplps-reset`). A call that succeeds after
/// it opens the generation as before.
#[test]
fn a_refused_first_call_opens_no_generation() {
    let mut host = host();
    let refused = call(&mut host, Op::NP_PAINT, r#"[{ "op": "raw", "bytes": [14, 32, 127, 127] }]"#);
    assert!(matches!(refused, Reply::Type(_)), "{refused:?}");
    let refused_macro = call(&mut host, Op::NP_DEFINE_MACRO, r#"{ "id": "m", "instructions": [{ "op": "raw", "bytes": [14, 32, 127, 127] }] }"#);
    assert!(matches!(refused_macro, Reply::Type(_)), "{refused_macro:?}");
    assert_eq!(host.take_batch(0, &[]).naplps, None, "a refused call staged the generation's opening");
    at(&mut host, 1);
    assert_eq!(call(&mut host, Op::NP_PAINT, r#"[{ "op": "selectColor", "entry": 7 }]"#), Reply::Undefined);
    let opened = host.take_batch(1, &[]).naplps.expect("the accepted paint is staged");
    assert!(opened.new_generation, "the first accepted call opens the generation");
    assert!(opened.bytes.starts_with(&[0x0E, 0x20, 0x7F, 0x7F]), "with its RESET: {:?}", opened.bytes);
}
