//! `NaplpsPainter.raw(bytes)` (script-api.md section 7.3, "Raw NAPLPS";
//! REQ-7711, DEC-7713), drawn by the NAPLPS renderer at the pinned commit:
//! a fragment draws as the same codes written by hand; typed calls after
//! a fragment that changed every piece of presentation state draw as
//! they do on their own; and every rule refuses the fragment whole with a
//! `TypeError` naming the command, or a `RangeError` naming the bound.
//! Each test fails on the code before the escape, where the call's number
//! was no call of the painter.
#![allow(clippy::arithmetic_side_effects, clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, reason = "tests")]

mod naplps_drawn;

use naplps::limits::{MAX_PDI_BYTES, MAX_VERTICES};
use naplps_drawn::{Program, draw, lit, opening, paint, paint_as};
use neoteletext_script::host::naplps::Fault;
use neoteletext_script::host::naplps::limits::NAPLPS_MAX_BYTES_PER_CALLBACK;
use neoteletext_script::host::naplps::program::Paint;
use neoteletext_script::host::naplps::raw::{ENTRY, EXIT};
use neoteletext_script::host::naplps::writer::Target;

const ESC: u8 = 0x1B;
const SO: u8 = 0x0E;
const SUB: u8 = 0x1A;
const WHITE: i32 = 7;

/// A `raw` call of `bytes`.
fn raw(program: Program, bytes: &[u8]) -> Program {
    program.call(Paint::RAW, &[]).list(&bytes.iter().map(|byte| i32::from(*byte)).collect::<Vec<_>>())
}

/// A filled rectangle at (`x`, `y`) of `side` dots, written by hand with
/// three-byte operands (DOMAIN's default, section 5.3.2.2): SET & RECT
/// FILLED in entry `entry`, colour mode 1.
fn hand_rectangle(entry: u8) -> Vec<u8> {
    // DOMAIN: three-byte multi-value operands, a logical pel of nothing.
    let mut bytes = vec![SO, 0x21, 0x48, 0x40, 0x40, 0x40];
    // SELECT COLOR: the entry in the top four of six bits.
    bytes.extend_from_slice(&[0x3E, 0x40 | (entry << 2)]);
    // SET & RECT FILLED at (1/4, 1/4), 1/2 by 1/4 of the unit screen.
    bytes.extend_from_slice(&[0x33, 0x49, 0x40, 0x40, 0x51, 0x40, 0x40]);
    bytes
}

#[track_caller]
fn refused_naming(target: Target, bytes: &[u8], command: &str) {
    match paint_as(target, &raw(Program::new(), bytes)) {
        Err(Fault::Type(message)) => assert!(message.contains(command), "the TypeError does not name {command}: {message}"),
        other => panic!("expected a TypeError naming {command}, got {other:?}"),
    }
}

#[track_caller]
fn refused_bound(target: Target, bytes: &[u8], bound: &str) {
    match paint_as(target, &raw(Program::new(), bytes)) {
        Err(Fault::Range(message)) => assert!(message.starts_with(&format!("{bound}: ")), "{message}"),
        other => panic!("expected a RangeError naming {bound}, got {other:?}"),
    }
}

#[test]
fn a_backdrop_fragment_is_framed_and_draws_as_written_by_hand() {
    let fragment = hand_rectangle(4);
    let written = paint_as(Target::Backdrop, &raw(Program::new(), &fragment)).unwrap();
    let mut framed = ENTRY.to_vec();
    framed.extend_from_slice(&fragment);
    framed.extend_from_slice(&EXIT);
    assert_eq!(written, framed);
    let mut by_hand = opening();
    by_hand.extend_from_slice(&fragment);
    by_hand.push(SUB);
    let (ours, theirs) = (draw(&paint(&raw(Program::new(), &fragment))), draw(&by_hand));
    assert!(lit(&ours) > 0);
    assert_eq!(ours.pixels(), theirs.pixels());
}

#[test]
fn typed_calls_after_a_fragment_that_changed_every_state_draw_as_they_do_alone() {
    // A fragment that leaves three-byte operands, colour mode 2, a dashed
    // line texture, a larger text size, underline and reverse on, word
    // wrap on, G1 designated as the mosaic set, the PDI set shifted in,
    // and a single shift pending.
    let mut fragment = hand_rectangle(4);
    fragment.extend_from_slice(&[0x3E, 0x40 | (2 << 2), 0x40 | (5 << 2)]); // SELECT COLOR mode 2
    fragment.extend_from_slice(&[0x23, 0x42]); // TEXTURE: dashed lines
    fragment.extend_from_slice(&[ESC, 0x4D, ESC, 0x59, ESC, 0x48, ESC, 0x55]); // double height, underline, reverse, word wrap
    fragment.extend_from_slice(&[ESC, 0x29, 0x7D, SO, 0x19]); // G1 the mosaic set, shifted in, SS2 pending
    let typed = Program::new()
        .call(Paint::INK, &[WHITE])
        .call(Paint::FILL_RECT, &[300, 300, 40, 30])
        .call(Paint::MOVE_TO, &[10, 400])
        .call(Paint::LINE_TO, &[200, 420])
        .call(Paint::TEXT, &[20, 2, 0])
        .text("")
        .text("Hi");
    let mut mixed = raw(Program::new(), &fragment);
    mixed = Program::words(&[mixed.as_slice(), typed.as_slice()].concat());
    let drawn = draw(&paint(&mixed));
    // The reference: the fragment drawn on its own, then the typed calls
    // drawn on their own over it.
    let mut alone = opening();
    alone.extend_from_slice(&fragment);
    alone.push(SUB);
    let under = draw(&alone);
    let over = draw(&paint(&typed));
    let expected: Vec<u8> = under.pixels().iter().zip(over.pixels()).map(|(under, over)| if *over != 0 { *over } else { *under }).collect();
    assert!(lit(&over) > 0);
    assert_eq!(drawn.pixels(), expected.as_slice());
}

#[test]
fn definitions_reset_and_clearing_are_refused_by_name() {
    for (bytes, command) in [
        (&[ESC, 0x40, 0x21][..], "DEF MACRO"),
        (&[ESC, 0x41, 0x21], "DEFP MACRO"),
        (&[ESC, 0x42, 0x21], "DEFT MACRO"),
        (&[ESC, 0x43, 0x21], "DEF DRCS"),
        (&[ESC, 0x44, 0x41], "DEF TEXTURE"),
        (&[ESC, 0x45], "END"),
        (&[SO, 0x20, 0x7F, 0x7F], "RESET"),
        (&[0x0C], "clear screen"),
        (&[0x18], "CAN"),
        (&[0x07], "BEL"),
        (&[0x00], "another layer"),
        (&[0x10], "another layer"),
    ] {
        refused_naming(Target::Backdrop, bytes, command);
    }
}

#[test]
fn the_colour_map_and_wait_are_the_backdrop_s_alone() {
    let set_colour = [SO, 0x3E, 0x60, 0x3C, 0x7F, 0x7F, 0x7F, 0x7F, 0x7F, 0x7F];
    let wait = [SO, 0x3D, 0x5C, 0x45];
    for target in [Target::Symbol, Target::Pattern] {
        refused_naming(target, &set_colour, "SET COLOR");
        refused_naming(target, &wait, "WAIT");
    }
    assert!(paint_as(Target::Backdrop, &raw(Program::new(), &set_colour)).is_ok());
    assert!(paint_as(Target::Backdrop, &raw(Program::new(), &wait)).is_ok());
}

/// DEC-7729 and DEC-8338: a blink is written raw in the picture stream,
/// by the BLINK PDI or by BLINK START and STOP, at any speed the format
/// holds (one tenth on and one off here), as SET COLOR is; in a macro, a
/// DRCS character or a texture, where BLINK does nothing (ANIM-11), it is
/// refused by name. Before, every raw blink was refused.
#[test]
fn blinks_are_written_raw_in_the_picture_stream_only() {
    let blink = [SO, 0x3E, 0x50, 0x3F, 0x40, 0x41, 0x41, 0x40];
    let start = [ESC, 0x4E];
    let stop = [ESC, 0x5E];
    for bytes in [&blink[..], &start, &stop] {
        assert!(paint_as(Target::Backdrop, &raw(Program::new(), bytes)).is_ok(), "{bytes:02X?}");
    }
    for target in [Target::Symbol, Target::Pattern] {
        refused_naming(target, &blink, "BLINK");
        refused_naming(target, &start, "BLINK START");
        refused_naming(target, &stop, "BLINK STOP");
    }
}

#[test]
fn eight_bit_codes_unknown_sets_and_other_escapes_are_refused() {
    refused_naming(Target::Backdrop, &[0x80, 0x21], "seven-bit");
    refused_naming(Target::Backdrop, &[b'A', 0xC1], "seven-bit");
    // ESC 2/8 4/1 designates nothing the standard defines: a null set.
    refused_naming(Target::Backdrop, &[ESC, 0x28, 0x41], "G0");
    refused_naming(Target::Backdrop, &[ESC, 0x60], "ESC");
    // The standard's sets are accepted, and text in them drawn.
    let supplementary = [ESC, 0x2A, 0x7C, 0x19, 0x41, b'x'];
    assert!(paint_as(Target::Backdrop, &raw(Program::new(), &supplementary)).is_ok());
}

#[test]
fn a_macro_call_names_one_of_the_context_s_symbols() {
    // The macro set into G3 and a call by single shift; a painter with no
    // definitions has no symbol to call.
    refused_naming(Target::Backdrop, &[ESC, 0x2B, 0x7A, 0x1D, 0x21], "macro 0x21");
}

#[test]
fn what_the_renderer_passes_over_or_refuses_is_refused() {
    // An operand byte with no PDI before it is passed over.
    refused_naming(Target::Backdrop, &[SO, 0x45], "passes it over");
    // A PDI's operands past the renderer's bound.
    let mut long = vec![SO, 0x29];
    long.extend(std::iter::repeat_n(0x40, MAX_PDI_BYTES + 1));
    refused_bound(Target::Backdrop, &long, "MAX_PDI_BYTES");
    // A polygon of more vertices than the renderer keeps, in the one-byte
    // operands a DOMAIN of format 4/0 gives.
    let mut polygon = vec![SO, 0x21, 0x40, 0x40, 0x35];
    polygon.extend(std::iter::repeat_n(0x41, MAX_VERTICES + 2));
    refused_bound(Target::Backdrop, &polygon, "MAX_VERTICES");
    // A fragment longer than one callback may append.
    match paint_as(Target::Backdrop, &raw(Program::new(), &vec![b' '; NAPLPS_MAX_BYTES_PER_CALLBACK + 1])) {
        Err(Fault::Range(message)) => assert!(message.starts_with("NAPLPS_MAX_BYTES_PER_CALLBACK: "), "{message}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn in_a_symbol_a_typed_call_after_a_fragment_needs_the_drawing_point() {
    let program = raw(Program::new(), &[SO, 0x29, 0x41, 0x40, 0x40]).call(Paint::LINE_BY, &[5, 0]);
    match paint_as(Target::Symbol, &program) {
        Err(Fault::Type(message)) => assert!(message.contains("raw fragment"), "{message}"),
        other => panic!("{other:?}"),
    }
    // Typed calls first, then the fragment.
    let program = raw(Program::new().call(Paint::LINE_BY, &[5, 0]), &[SO, 0x29, 0x41, 0x40, 0x40]);
    assert!(paint_as(Target::Symbol, &program).is_ok());
}

/// The worked example of section 7.6: accepted, and the rectangle and the
/// text are drawn.
#[test]
fn the_specification_s_worked_example_is_accepted() {
    let fragment = [SO, 0x21, 0x48, 0x40, 0x40, 0x40, 0x3e, 0x50, 0x33, 0x49, 0x40, 0x40, 0x51, 0x40, 0x40, 0x3d, 0x5c, 0x45, SUB];
    let program = raw(Program::new().call(Paint::INK, &[4]).call(Paint::FILL_RECT, &[0, 0, 480, 460]), &fragment)
        .call(Paint::INK, &[WHITE])
        .call(Paint::TEXT, &[2, 4, 1])
        .text("")
        .text("WRITTEN BY HAND");
    let canvas = draw(&paint(&program));
    assert!(lit(&canvas) > 0);
    for refused in [&[SO, 0x20, 0x7f, 0x7f][..], &[ESC, 0x40, 0x21], &[0x0C]] {
        assert!(matches!(paint_as(Target::Backdrop, &raw(Program::new(), refused)), Err(Fault::Type(_))));
    }
}
