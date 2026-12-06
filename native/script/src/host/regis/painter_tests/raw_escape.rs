//! `RegisPainter.raw(text)` (script-api.md section 6.3, "Raw ReGIS";
//! REQ-7711, DEC-7713): a fragment is read by the renderer's own reader,
//! written after a `;`, and drawn by the receiver exactly as the same
//! ReGIS written by hand; typed calls after it are written from where it
//! left the position; and every rule refuses the whole program with a
//! `TypeError` naming the command, or a `RangeError` naming the bound.
//! Each of these tests fails on the code before the escape, where the
//! call's number was no call of the painter.

use super::*;
use regis::limits::MAX_STRING_BYTES;

/// A `raw` call of `text`.
fn raw(text: &str) -> Vec<i32> {
    let mut words = vec![P::RAW.number(), i32::try_from(text.chars().count()).unwrap()];
    words.extend(text.chars().map(|character| i32::try_from(u32::from(character)).unwrap()));
    words
}

/// Asserts that `program` is refused with a `TypeError` whose message
/// names `command`.
#[track_caller]
fn refused_naming(program: &[i32], command: &str) {
    match refused(program) {
        Reply::Type(message) => assert!(message.contains(command), "the TypeError does not name {command}: {message}"),
        other => panic!("expected a TypeError naming {command}, got {other:?}"),
    }
}

#[test]
fn a_fragment_is_written_after_a_resynchronisation_and_draws_as_written_by_hand() {
    let mut program = vec![P::INK.number(), 3];
    program.extend(raw("W(S1)P[10,10]V[60,10][60,40]W(S0)"));
    assert_eq!(contents(&program), "W(I3);W(S1)P[10,10]V[60,10][60,40]W(S0)");
    draws_as(&program, "W(I3)W(S1)P[10,10]V[60,10][60,40]W(S0)");
}

#[test]
fn typed_calls_after_a_fragment_draw_as_the_same_picture_written_whole() {
    // A typed line to a place with a negative coordinate after a raw move
    // is written from where the renderer says the fragment left the
    // position: the same picture as typed calls alone.
    let mut mixed = raw("P[30,30]V[+10,+0]");
    mixed.extend_from_slice(&[P::LINE_TO.number(), -10, 5, P::LINE_TO.number(), 20, -8]);
    let typed = [P::MOVE_TO.number(), 30, 30, P::LINE_BY.number(), 10, 0, P::LINE_TO.number(), -10, 5, P::LINE_TO.number(), 20, -8];
    let (mixed_written, typed_written) = (contents(&mixed), contents(&typed));
    assert_eq!(painted("", mixed_written.as_bytes()), painted("", typed_written.as_bytes()), "{mixed_written} against {typed_written}");
    // A typed line after a fragment's text, drawn at a text size the
    // fragment set, is written from where the renderer's own advance left
    // the position: as after the same text typed.
    let mut mixed = raw("P[0,40]T(S2)'ab'");
    mixed.extend_from_slice(&[P::LINE_TO.number(), -3, 0]);
    let mut typed = vec![P::MOVE_TO.number(), 0, 40];
    typed.extend(text([2, NONE, NONE, NONE, NONE, NONE, NONE, NONE, NONE, NONE], "", "ab"));
    typed.extend_from_slice(&[P::LINE_TO.number(), -3, 0]);
    let (mixed_written, typed_written) = (contents(&mixed), contents(&typed));
    assert_eq!(mixed_written.rsplit('V').next(), typed_written.rsplit('V').next(), "{mixed_written} against {typed_written}");
}

#[test]
fn the_commands_never_written_inside_contents_are_refused_by_name() {
    for (fragment, command) in [
        ("S(E)", "command S"),
        ("L'a'FF", "command L"),
        ("R(P)", "command R"),
        ("D(E)", "command D"),
        ("D(B2)V[]D(E)", "command D"),
        ("X", "X is not a ReGIS command"),
        ("F(T'a')", "command T is not written inside a fill"),
        ("F(V[1,1]D(E))", "command D"),
    ] {
        refused_naming(&raw(fragment), command);
    }
}

#[test]
fn macrograph_definitions_clears_and_unknown_calls_are_refused() {
    refused_naming(&raw("@:AV[]@;"), "@:A");
    refused_naming(&raw("@."), "@.");
    refused_naming(&raw("@1"), "@1");
    // `painter_contents` gives the program a table of one macrograph, A.
    refused_naming(&raw("@B"), "@B");
    assert_eq!(contents(&raw("P[5,5]@a")), ";P[5,5]@a");
}

#[test]
fn a_fragment_that_leaves_anything_open_is_refused() {
    for fragment in ["T'open", "V[1,", "W(I1", "@", "F(V[1,1]", "T(S1"] {
        refused_naming(&raw(fragment), "open");
    }
}

#[test]
fn raw_text_is_printable_ascii_in_alphabet_zero() {
    refused_naming(&raw("T'caf\u{e9}'"), "U+00E9");
    refused_naming(&raw("T'a\u{1b}\\'"), "U+001B");
    refused_naming(&raw("T(A1)'x'"), "T(A");
    refused_naming(&raw("T(S1,A105)'x'"), "T(A");
    // Typed text in another set leaves alphabet 0 selected, so raw text
    // after it is ASCII.
    let mut program = text([NONE; 10], "el", "\u{3a9}");
    program.extend(raw("T'ab'"));
    let written = contents(&program);
    assert!(written.ends_with("T(A0);T'ab'"), "{written}");
}

#[test]
fn raw_is_written_neither_inside_a_fill_nor_in_a_macrograph() {
    let mut fill = vec![P::FILL.number()];
    let body = raw("V[1,1]");
    fill.push(i32::try_from(body.len()).unwrap());
    fill.extend(body);
    refused_naming(&fill, "outside a fill");
    match painter_contents(&raw("V[]"), "en", true) {
        Err(Reply::Type(message)) => assert!(message.contains("macrograph"), "{message}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_fragment_counts_against_the_bounds_by_name() {
    // Extents and pixel-vector digits together.
    let at_most = "V".to_owned() + &"[+1,+0]".repeat(MAX_POINTS);
    assert!(written(&raw(&at_most), "en").is_ok());
    assert_range(&refused(&raw(&(at_most.clone() + "0"))), "MAX_POINTS");
    const { assert!(MAX_POINTS <= MAX_FILL_VERTICES) };
    // A quoted string.
    let long = format!("T'{}'", "x".repeat(MAX_STRING_BYTES + 1));
    assert_range(&refused(&raw(&long)), "MAX_STRING_BYTES");
    assert!(written(&raw(&format!("T'{}'", "x".repeat(MAX_STRING_BYTES))), "en").is_ok());
    // The drawing's contents, one fragment or several.
    assert_range(&refused(&raw(&" ".repeat(REGIS_MAX_CONTENTS_BYTES + 1))), "REGIS_MAX_CONTENTS_BYTES");
    let mut two = raw(&" ".repeat(REGIS_MAX_CONTENTS_BYTES / 2));
    two.extend(raw(&" ".repeat(REGIS_MAX_CONTENTS_BYTES / 2)));
    assert_range(&refused(&two), "REGIS_MAX_CONTENTS_BYTES");
}

#[test]
fn a_raw_call_of_the_context_s_own_macrograph_commits_and_another_context_s_is_refused() {
    let mut host = host();
    let page = handle(call_ints(&mut host, PAGE, Op::RG_MACROGRAPH, &[0], &[P::INK.number(), 2, P::LINE_BY.number(), 10, 0]));
    let channel = handle(call_ints(&mut host, CHANNEL, Op::RG_MACROGRAPH, &[0], &[P::LINE_BY.number(), 5, 0]));
    assert_eq!((page, channel), (MACROGRAPH_HANDLE_BASE, MACROGRAPH_HANDLE_BASE - 1));
    let drawing = handle(host.call(PAGE, Op::RG_DRAWING.number(), &[0, 0, 1, 100, 100, 0, -1, 1], Payload::None));
    match call_ints(&mut host, PAGE, Op::RG_DEFINE, &[drawing], &raw("P[0,0]@B")) {
        Reply::Type(message) => assert!(message.contains("@B"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(call_ints(&mut host, PAGE, Op::RG_DEFINE, &[drawing], &raw("P[0,0]@A")), Reply::Undefined);
    let batch = host.take_batch(1, &[]);
    let sent = String::from_utf8_lossy(batch.regis.as_ref().unwrap()).into_owned();
    assert!(sent.contains("D(B1);P[0,0]@AD(E)"), "{sent}");
    let mut receiver = Receiver::new();
    assert!(receiver.take(&batch));
    assert_eq!([receiver.pixel(105, 100), receiver.pixel(115, 100)], [2, 0]);
    // A macrograph a drawing calls raw keeps where it leaves the position.
    host.begin_step(1, true);
    match call_ints(&mut host, PAGE, Op::RG_MACROGRAPH, &[page], &[P::LINE_BY.number(), 30, 0]) {
        Reply::Type(message) => assert!(message.starts_with("drawing 1 calls this macrograph"), "{message}"),
        other => panic!("{other:?}"),
    }
}

/// The worked example of section 6.4: accepted whole.
#[test]
fn the_specification_s_worked_example_is_accepted() {
    let mut program = vec![P::INK.number(), 1, P::MOVE_TO.number(), 100, 100, P::CIRCLE.number(), 90];
    program.extend(raw("W(S1)P[100,100]C(A120)[+90]W(S0)"));
    program.extend(raw("P[100,100]V(W(M4))0000T(S1)'N'"));
    program.extend_from_slice(&[P::MOVE_TO.number(), 0, 210]);
    program.extend(plain("Pressure"));
    let written = contents(&program);
    assert!(painted("", written.as_bytes()).iter().any(|pixel| *pixel != 0));
    for refused_fragment in ["S(E)", "@:AV[]@;", "T'open"] {
        assert!(matches!(refused(&raw(refused_fragment)), Reply::Type(_)));
    }
}
