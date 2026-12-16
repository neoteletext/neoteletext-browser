//! The ReGIS API by id (script-api.md section 6; TODO-7734 step 2): the
//! contents encoder against the worked examples' expected text (section
//! 6.15; neoteletext-common `api/examples/` 01, 16, 17 and 18, each typed
//! form and its ReGIS-text twin), every encoding read back whole by the
//! renderer's own reader, the refusals of sections 6.6 and 6.12, and the
//! operations by id through the host.
#![allow(clippy::arithmetic_side_effects, clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, clippy::expect_used, reason = "tests")]

use core::fmt::Write as _;

use protocol::script::{ContextFlags, ContextOpen, Level};
use regis::{Part, Reader};

use super::*;
use crate::random::SEED_BYTES;

const PAGE: i32 = 2;
const CHANNEL: i32 = 1;

fn opening(context: ContextId) -> ContextOpen {
    ContextOpen {
        context,
        api: 1,
        renderer: Renderer::Regis,
        level: Level::TwoFive,
        page: 0x1A0,
        subcode: 0,
        flags: ContextFlags { pointer_press: true, ..ContextFlags::default() },
        tick_divisor: 1,
        language: "en".into(),
        channel_url: "https://example.test/chan/".into(),
        page_url: "https://example.test/chan/1A0.tti".into(),
        script_url: "https://example.test/chan/page.js".into(),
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

/// A host with both contexts open on a ReGIS page, in a step.
fn host() -> Host {
    let mut host = Host::new();
    host.open(opening(ContextId::Channel), 100);
    host.open(opening(ContextId::Page), 200);
    host.begin_step(0);
    host
}

fn call(host: &mut Host, op: Op, ints: &[i32], document: &str) -> Reply {
    let payload = if document.is_empty() { Payload::None } else { Payload::Text(document.as_bytes()) };
    host.call(PAGE, op.number(), ints, payload)
}

/// What the step sends, as text.
fn sent(host: &mut Host) -> String {
    let batch = host.take_batch(1, &[]);
    String::from_utf8_lossy(&batch.regis.unwrap_or_default()).into_owned()
}

/// The contents a document encodes to, read back.
fn encoded(document: &str, base: bool) -> Result<String, Reply> {
    contents_text(document.as_bytes(), base).map(|bytes| String::from_utf8(bytes).unwrap())
}

/// Reads `text` whole with the renderer's reader, as the receiver will,
/// and says it ends at rest with nothing the reader cannot place.
fn read_back(text: &str) {
    let mut reader = Reader::new();
    let mut parts = Vec::new();
    reader.read(text.as_bytes(), &mut |part| parts.push(part));
    reader.finish(&mut |part| parts.push(part));
    assert!(reader.at_rest(), "{text} does not end at rest");
    assert!(!parts.iter().any(|part| matches!(part, Part::StrayAt(_) | Part::Definition(_) | Part::ClearMacrographs)), "{text}: {parts:?}");
}

/// The expected text of a worked example, and its encoding from both
/// forms.
fn round_trip(typed: &str, text: &str, base: bool, expected: &str) {
    assert_eq!(encoded(typed, base).unwrap(), expected, "the typed form");
    assert_eq!(encoded(text, base).unwrap(), expected, "the ReGIS-text twin");
    read_back(expected);
}

/// Example 01, "Hello, picture": sky and sea are the first two locations
/// `define` gives, 8 and 9 (section 6.3).
#[test]
fn example_01_hello_picture() {
    let typed = r#"[
        { "position": [[0, 0]] }, { "vector": [[959, null]], "write": { "foregroundIntensity": 8, "shading": { "toY": 289 } } },
        { "position": [[null, 290]] }, { "vector": [[959, null]], "write": { "foregroundIntensity": 9, "shading": { "toY": 539 } } },
        { "write": { "foregroundIntensity": "Y" } }, { "position": [[720, 145]] }, { "fill": [{ "curve": { "circle": { "through": ["+50", null] } } }] },
        { "write": { "foregroundIntensity": "W" } }, { "position": [[40, 40]] }, { "text": "Harbour", "options": { "size": 3 } }
    ]"#;
    let expected = "P[0,0]V(W(I8,S1[,289]))[959]P[,290]V(W(I9,S1[,539]))[959]W(I(Y))P[720,145]F(C[+50])W(I(W))P[40,40]T(S3)'Harbour'";
    let text = format!(r#"{{ "regisText": "{expected}" }}"#);
    round_trip(typed, &text, false, expected);
}

/// Example 01 through the host: `define` gives 8 then 9, `set(15)` any
/// location, and the drawing's contents are the example's.
#[test]
fn example_01_through_the_host() {
    let mut host = host();
    assert_eq!(call(&mut host, Op::RG_OUTPUT_MAP_DEFINE, &[], r#"{ "name": "sky", "color": { "h": 315, "l": 50, "s": 100 } }"#), Reply::Int(8));
    assert_eq!(call(&mut host, Op::RG_OUTPUT_MAP_DEFINE, &[], r#"{ "name": "sea", "color": { "h": 0, "l": 27, "s": 100 } }"#), Reply::Int(9));
    assert_eq!(call(&mut host, Op::RG_OUTPUT_MAP_SET, &[15], r#"{ "h": 0, "l": 100, "s": 0 }"#), Reply::Undefined);
    let expected = "P[0,0]V(W(I8,S1[,289]))[959]P[,290]V(W(I9,S1[,539]))[959]W(I(Y))P[720,145]F(C[+50])W(I(W))P[40,40]T(S3)'Harbour'";
    let drawing = format!(r#"{{ "id": "picture", "drawing": {{ "layer": 0, "contents": {{ "regisText": "{expected}" }} }} }}"#);
    // The drawing's number, the handle the prelude's events name.
    assert_eq!(call(&mut host, Op::RG_DRAWING, &[], &drawing), Reply::Int(1));
    assert_eq!(sent(&mut host), format!("D(S1(G0))D(B1){expected}D(E)S(M8(H315L50S100))S(M9(H0L27S100))S(M15(H0L100S0))D(C)"));
}

/// Example 16, "Patterns and complement": the base's nine standard
/// patterns, with multiplication 4, a binary pattern and its negative.
#[test]
fn example_16_patterns_on_the_base() {
    let mut typed = String::from(r#"[{ "write": { "foregroundIntensity": "W" } }"#);
    let mut expected = String::from("W(I(W))");
    let line = |typed: &mut String, x: i32, y: i32, write: &str| {
        write!(typed, r#", {{ "position": [[{x}, {y}]] }}, {{ "vector": [["+400", null]], "write": {write} }}"#).unwrap();
    };
    for (index, pattern) in (1..=9).enumerate() {
        let y = 50 + 30 * i32::try_from(index).unwrap();
        line(&mut typed, 40, y, &format!(r#"{{ "pattern": {pattern} }}"#));
        line(&mut typed, 480, y, &format!(r#"{{ "pattern": {pattern}, "patternMultiplication": 4 }}"#));
        write!(expected, "P[40,{y}]V(W(P{pattern}))[+400]P[480,{y}]V(W(P{pattern}(M4)))[+400]").unwrap();
    }
    line(&mut typed, 40, 350, r#"{ "pattern": "11100100" }"#);
    line(&mut typed, 480, 350, r#"{ "pattern": "11100100", "negativePattern": true }"#);
    typed.push(']');
    expected.push_str("P[40,350]V(W(P11100100))[+400]P[480,350]V(W(P11100100,N1))[+400]");
    let text = format!(r#"{{ "regisText": "{expected}" }}"#);
    round_trip(&typed, &text, true, &expected);
}

/// Example 16's band from [100,100] to [300,200]: complement writing, a
/// bounded position stack balanced in the same contents.
#[test]
fn example_16_band() {
    let typed = r#"[
        { "write": { "writingStyle": "complement", "pattern": 4 } },
        { "position": [[100, 100]] },
        { "vector": [{ "begin": "bounded" }, [300, null], [null, 200], [100, null], { "end": true }] }
    ]"#;
    let expected = "W(C,P4)P[100,100]V(B)[300][,200][100](E)";
    round_trip(typed, &format!(r#"{{ "regisText": "{expected}" }}"#), false, expected);
}

/// Example 17, "Plane select": two pictures in one bitmap.
#[test]
fn example_17_plane_select() {
    let typed = r#"[
        { "screen": [{ "erase": true }] },
        { "write": { "planeSelect": 3, "foregroundIntensity": 1 } }, { "position": [[240, 270]] }, { "fill": [{ "curve": { "circle": { "through": ["+150", null] } } }] },
        { "write": { "foregroundIntensity": 2 } }, { "position": [[240, 270]] }, { "curve": { "circle": { "through": ["+100", null] } } },
        { "write": { "planeSelect": 12, "foregroundIntensity": 4 } }, { "position": [[560, 170]] }, { "vector": [["+300", null]], "write": { "shading": { "toY": 370 } } },
        { "write": { "foregroundIntensity": 8 } }, { "position": [[600, 320]] }, { "text": "B", "options": { "size": 4 } }
    ]"#;
    let expected = "S(E)W(F3,I1)P[240,270]F(C[+150])W(I2)P[240,270]C[+100]W(F12,I4)P[560,170]V(W(S1[,370]))[+300]W(I8)P[600,320]T(S4)'B'";
    round_trip(typed, &format!(r#"{{ "regisText": "{expected}" }}"#), true, expected);
}

/// Example 18, "The base screen": a chart recorder, its start and one
/// step, one S for each option (DEC-7834 item 40).
#[test]
fn example_18_base_screen() {
    let start = r#"[{ "screen": [{ "addressing": [[0, 900], [1599, 0]] }, { "backgroundIntensity": 0 }, { "erase": true }] }, { "write": { "foregroundIntensity": "G" } }]"#;
    let expected = "S(A[0,900][1599,0])S(I0)S(E)W(I(G))";
    round_trip(start, &format!(r#"{{ "regisText": "{expected}" }}"#), true, expected);
    let step = r#"[{ "screen": [{ "scroll": ["+8", null] }] }, { "position": [[1591, 450]] }, { "vector": [[1599, 463]] }]"#;
    let expected = "S[+8]P[1591,450]V[1599,463]";
    round_trip(step, &format!(r#"{{ "regisText": "{expected}" }}"#), true, expected);
}

/// Several curves in one call, each its own C (VT 6.3.1: the arc option
/// stays in force to the next command), with the temporary write
/// controls on each; the temporary PV multiplication of a position.
#[test]
fn curves_text_and_temporary_controls() {
    let typed = r#"[
        { "position": [[10, 10]], "write": { "pvMultiplication": 4 } },
        { "curve": [{ "arc": 90, "start": ["+20", null] }, { "circle": { "center": [100, 100] } }, { "open": [[1, 2], [3, 4]] }], "write": { "foregroundIntensity": 3 } },
        { "textOptions": { "size": 2, "italic": -22 } },
        { "text": "It's", "options": { "displayCell": [12, 20], "unitCell": [10, 18], "height": 2, "sizeMultiplier": [2, 2], "stringTilt": 45, "characterPositioning": [12, 0], "pvSpacing": "0" }, "write": { "writingStyle": "replace" } },
        { "textControls": "save" }, { "textControls": "restore" },
        { "text": "Z", "options": { "characterSet": { "gl": "(B", "gr": ")%5" } } }
    ]"#;
    assert_eq!(
        encoded(typed, false).unwrap(),
        "P(W(M4))[10,10]C(W(I3))(A90)[+20]C(W(I3))(C)[100,100]C(W(I3))(S)[1,2][3,4](E)T(S2,I-22)\
         T(W(R),S[12,20],U[10,18],H2,M[2,2],D45)[+12,+0]0'It''s'T(B)T(E)T(A0(L\"(B\"),A0(R\")%5\"))'Z'"
    );
}

/// Text with no option is still a T command: a quoted string outside one
/// is not text (VT section 7.1). Text the engine writes in another set
/// brings its own T.
#[test]
fn text_with_no_options_is_a_t_command() {
    assert_eq!(encoded(r#"[{ "text": "START" }]"#, false).unwrap(), "T'START'");
    let other = encoded(r#"[{ "text": "Gr\u00fc\u00dfe", "options": { "language": "de" } }]"#, false).unwrap();
    assert!(other.starts_with("T(") && !other.starts_with("TT"), "{other}");
    read_back(&other);
}

/// Section 6.5, text (TODO-7833): the printable ASCII a language's
/// provided sets do not hold, such as the eight English's national option
/// gives to its own letters, is drawn in alphabet 0 rather than refused.
#[test]
fn ascii_the_sets_lack_is_written_in_alphabet_zero() {
    let text = |string: &str, language: &str| {
        let document = format!(r#"[{{ "text": {string:?}, "options": {{ "language": "{language}" }} }}]"#);
        encoded(&document, false)
    };
    let eight = "{}[]\\|~^";
    assert_eq!(text(eight, "en").unwrap(), format!("T'{eight}'T(A0)"));
    let mixed = text("a{b}", "en").unwrap();
    assert_eq!(mixed, "T(A101)\"a\"T(A0)T'{'T(A0)T(A101)\"b\"T(A0)T'}'T(A0)");
    read_back(&mixed);
    // In every language, not only English: German's set lacks them too.
    assert!(text("x[1]", "de").unwrap().contains("T'['T(A0)"));
    // The sets keep what they hold, an apostrophe among it.
    assert_eq!(text("~'", "en").unwrap(), "T'~'T(A0)T(A101)\"'\"T(A0)");
    // The longest string in the sets' path is one string within the
    // renderer's string bound (plain text past it is split: R-8's test).
    let long = text(&"|".repeat(crate::limits::MAX_TEXT_CHARS), "en").unwrap();
    assert_eq!(long, format!("T'{}'T(A0)", "|".repeat(crate::limits::MAX_TEXT_CHARS)));
    read_back(&long);
    // Measured as drawn: a{b} is four cells of nine pixels (VT table 7-3),
    // every stretch in alphabet 0 counted.
    assert_eq!(measure_width("a{b}", None, "en"), Ok(36));
    assert_eq!(measure_width("{a}", None, "en"), Ok(27));
    // What alphabet 0 has not either is still a TypeError naming it.
    match text("{\u{2603}}", "en") {
        Err(Reply::Type(message)) => assert!(message.contains("U+2603") && message.contains("at 1"), "{message}"),
        other => panic!("{other:?}"),
    }
}

/// TODO-7956 item 3: a text command's own write controls last to its end
/// (VT section 7.12; script-api.md section 6.5), and text outside
/// printable ASCII is written as one text command for each alphabet, so
/// each carries them. They were written in a first text command with no
/// string, and "Café" in black on the ReGIS demonstration channel's page
/// 432 came out in the drawing's earlier ink. A mark written over its
/// letter keeps its overlay style, written last, which wins.
#[test]
fn a_text_commands_write_controls_reach_every_alphabet_it_is_written_in() {
    let coloured =
        encoded(r#"[{ "text": "Caf\u00e9 x{", "options": { "language": "en", "size": 2 }, "write": { "foregroundIntensity": 2 } }]"#, false).unwrap();
    // The letters in alphabet 101, the acute accent over the e from 120 in
    // the overlay style, the brace in alphabet 0.
    assert_eq!(coloured, "T(S2)T(W(I2),A101)\"Cafe\"T(W(I2),A120)T(W(I2,V))\"\u{8}B\"T(W(I2),A101)\" x\"T(W(I2),A0)T(W(I2))'{'T(W(I2),A0)");
    read_back(&coloured);
    let replacing = encoded(r#"[{ "text": "Caf\u00e9", "options": { "language": "en" }, "write": { "writingStyle": "replace" } }]"#, false).unwrap();
    assert!(replacing.contains("T(W(R,V))") && !replacing.contains("T(A"), "{replacing}");
    // Text in alphabet 0 alone is one command, as before.
    assert_eq!(encoded(r#"[{ "text": "Cafe", "write": { "foregroundIntensity": 2 } }]"#, false).unwrap(), "T(W(I2))'Cafe'");
}

/// A fill holds P, V, C, W and calls only; `F(@A)` calls a macrograph.
#[test]
fn fill_with_a_macrograph() {
    let mut host = host();
    assert_eq!(
        call(&mut host, Op::RG_MACROGRAPH, &[], r#"{ "id": "dot", "contents": [{ "curve": { "circle": { "through": ["+5", null] } } }] }"#),
        Reply::Int(i32::from(b'A'))
    );
    assert_eq!(
        call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "d", "drawing": { "contents": [{ "position": [[50, 50]] }, { "fill": [{ "call": "dot" }] }] } }"#),
        Reply::Int(1)
    );
    assert_eq!(sent(&mut host), "@:AC[+5]@;D(S1(X0))D(B1)P[50,50]F(@A)D(E)D(C)");
    // Text inside a fill is refused (VT chapter 11).
    let refused = call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "e", "drawing": { "contents": [{ "fill": [{ "text": "x" }] }] } }"#);
    assert!(matches!(refused, Reply::Type(_)), "{refused:?}");
}

/// `define` sends nothing when the encoding is the one last sent
/// (section 6.4; TODO-7734 step 5).
#[test]
fn define_sends_nothing_when_unchanged() {
    let mut host = host();
    call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "a", "drawing": { "contents": { "regisText": "P[1,1]V[2,2]" } } }"#);
    let _ = sent(&mut host);
    host.begin_step(1);
    assert_eq!(call(&mut host, Op::RG_DEFINE, &[], r#"{ "id": "a", "contents": [{ "position": [[1, 1]] }, { "vector": [[2, 2]] }] }"#), Reply::Undefined);
    assert_eq!(sent(&mut host), "");
    host.begin_step(2);
    call(&mut host, Op::RG_DEFINE, &[], r#"{ "id": "a", "contents": { "regisText": "P[1,1]V[3,3]" } }"#);
    assert_eq!(sent(&mut host), "D(B1)P[1,1]V[3,3]D(E)D(C)");
}

/// The refusals the brief and sections 6.6 and 6.12 name.
#[test]
fn refusals() {
    let refused = |document: &str, base: bool, starts: &str| {
        let reply = encoded(document, base).unwrap_err();
        let text = match &reply {
            Reply::Type(text) | Reply::Range(text) => text.clone(),
            other => panic!("{other:?}"),
        };
        assert!(text.contains(starts), "{document}: {text}");
        reply
    };
    // An unbalanced position stack (DEC-7834 item 41).
    assert!(matches!(refused(r#"{ "regisText": "P(B)[1,1]" }"#, false, "UNBALANCED_STACK"), Reply::Type(_)));
    assert!(matches!(refused(r#"[{ "vector": [{ "end": true }] }]"#, false, "UNBALANCED_STACK"), Reply::Type(_)));
    // A negative absolute coordinate (VT 2.1.2).
    assert!(matches!(refused(r#"[{ "position": [[-1, 0]] }]"#, false, "ABSOLUTE_COORDINATE"), Reply::Range(_)));
    // A fraction (DEC-7834 item 28).
    assert!(matches!(refused(r#"[{ "position": [[1.5, 0]] }]"#, false, "position"), Reply::Type(_) | Reply::Range(_)));
    // L, and a loadable alphabet (DEC-7800).
    refused(r#"{ "regisText": "L(A1)" }"#, false, "DEC-7800");
    refused(r#"{ "regisText": "T(A1)'x'" }"#, false, "DEC-7800");
    refused(r#"[{ "raw": "T(A0)" }]"#, false, "T(A");
    // A designator other than ASCII into GL or DEC Supplemental into GR.
    refused(r#"[{ "text": "x", "options": { "characterSet": { "gl": "0" } } }]"#, false, "gl");
    refused(r#"[{ "text": "x", "options": { "characterSet": { "gr": "(A" } } }]"#, false, "gr");
    // S outside the base, and S options the base does not offer.
    refused(r#"{ "regisText": "S(E)" }"#, false, "S");
    refused(r#"{ "regisText": "S(H)" }"#, true, "S(H");
    // Macrograph operations in text, and a call of no macrograph.
    refused(r#"{ "regisText": "@:Ax@;" }"#, false, "@:A");
    refused(r#"{ "regisText": "@A" }"#, false, "@A");
    // Text that is not printable ASCII (section 6.12 rule 2).
    refused("{ \"regisText\": \"P[1,1]\\u0007\" }", false, "printable");
    // An open string at the end (section 6.12 rule 6).
    refused(r#"{ "regisText": "T'open" }"#, false, "open");
}

/// Drawings by id and classes: a second drawing of one id is refused,
/// `set` and `remove` take a class and give the count.
#[test]
fn ids_and_classes() {
    let mut host = host();
    for (number, id) in (1..).zip(["a", "b", "c"]) {
        let class = if id == "c" { "" } else { "rock" };
        assert_eq!(call(&mut host, Op::RG_DRAWING, &[], &format!(r#"{{ "id": "{id}", "drawing": {{ "class": "{class}" }} }}"#)), Reply::Int(number));
    }
    assert!(matches!(call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "a" }"#), Reply::Type(_)));
    assert!(matches!(call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": ".a" }"#), Reply::Type(_)));
    assert_eq!(call(&mut host, Op::RG_SET, &[], r#"{ "target": ".rock", "attributes": { "x": 5, "shown": false } }"#), Reply::Int(2));
    assert_eq!(call(&mut host, Op::RG_SET, &[], r#"{ "target": "c", "attributes": { "parent": "a" } }"#), Reply::Int(1));
    assert_eq!(sent(&mut host), "D(S1(X0))D(S2(X0))D(S3(X0))D(S1(X5,V0))D(S2(X5,V0))D(S3(P1))D(C)");
    host.begin_step(1);
    // Removing a removes c, its child.
    assert_eq!(call(&mut host, Op::RG_REMOVE, &[], r#"".rock""#), Reply::Int(3));
    assert_eq!(sent(&mut host), "D(K1)D(K2)D(C)");
    // The channel context's drawings are not the page's to name.
    assert!(matches!(host.call(CHANNEL, Op::RG_SET.number(), &[], Payload::Text(br#"{ "target": "a", "attributes": {} }"#)), Reply::Type(_)));
}

/// The counts of what the drawings hold and of what the renderer charges
/// their records, kept as they change, are what counting them all again
/// gives, through every change that alters it:
/// made, a class, a label and a frame list given, changed and taken away,
/// removed, and a refused commit's tables put back (rdm TODO-8142).
#[test]
fn the_drawings_held_bytes_are_kept_as_they_change() {
    let counted_again = |host: &Host| {
        assert_eq!(host.regis.records, host.regis.drawings.iter().map(Drawing::record_bytes).sum::<usize>());
        host.regis.drawings.iter().map(Drawing::heap_bytes).sum::<usize>()
    };
    let mut host = host();
    assert_eq!(call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "b" }"#), Reply::Int(1));
    assert_eq!(call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "c" }"#), Reply::Int(2));
    let made = call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "a", "drawing": { "class": "rock", "label": "A rock", "frames": ["b", "c", "b"] } }"#);
    assert_eq!(made, Reply::Int(3));
    assert_eq!(call(&mut host, Op::RG_SET, &[], r#"{ "target": "b", "attributes": { "parent": "a" } }"#), Reply::Int(1));
    assert_eq!(host.regis.heap, counted_again(&host));
    assert!(host.regis.heap > 0);
    call(&mut host, Op::RG_SET, &[], r#"{ "target": "a", "attributes": { "class": "rock stone", "label": "", "frames": ["c"] } }"#);
    call(&mut host, Op::RG_SET, &[], r#"{ "target": "c", "attributes": { "label": "A longer label than any before" } }"#);
    assert_eq!(host.regis.heap, counted_again(&host));
    let _ = sent(&mut host);
    host.begin_step(1);
    assert_eq!(call(&mut host, Op::RG_REMOVE, &[], r#""c""#), Reply::Int(1));
    assert_eq!(host.regis.heap, counted_again(&host));
    let _ = sent(&mut host);
    host.begin_step(2);
    // Sources that name each other: the commit is refused and the tables
    // are put back as the step began.
    call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "d", "drawing": { "label": "Gone again" } }"#);
    call(&mut host, Op::RG_SET, &[], r#"{ "target": "a", "attributes": { "source": "b" } }"#);
    call(&mut host, Op::RG_SET, &[], r#"{ "target": "b", "attributes": { "source": "a" } }"#);
    let after = sent(&mut host);
    assert!(host.regis_take_failure(ContextId::Page).is_some(), "{after}");
    assert_eq!(host.regis.drawings.len(), 2);
    assert_eq!(host.regis.heap, counted_again(&host));
}

/// The base's commands are sent even when the step's commit is refused,
/// and the context is told of the refusal (section 6.2; section 6.4,
/// "Commit").
#[test]
fn a_refused_commit_still_sends_the_base() {
    let mut host = host();
    call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "a" }"#);
    call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "b", "drawing": { "parent": "a" } }"#);
    let _ = sent(&mut host);
    host.begin_step(1);
    // Sources that name each other: a cycle the host leaves to the
    // commit (regis-v2.md, "Failed commits", code 4).
    call(&mut host, Op::RG_SCREEN, &[], r#"[{ "screen": [{ "erase": true }] }]"#);
    call(&mut host, Op::RG_SET, &[], r#"{ "target": "a", "attributes": { "source": "b" } }"#);
    call(&mut host, Op::RG_SET, &[], r#"{ "target": "b", "attributes": { "source": "a" } }"#);
    assert_eq!(sent(&mut host), "S(E);");
    let message = host.regis_take_failure(ContextId::Page).unwrap();
    assert!(message.starts_with("REGIS_COMMIT_CYCLE: "), "{message}");
}

/// Bounds, overlaps and hits from the host's own terminal (section 6.13).
#[test]
fn bounds_overlaps_and_hits() {
    let mut host = host();
    call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "a", "drawing": { "contents": { "regisText": "P[10,10]V[50,50]" } } }"#);
    call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "b", "drawing": { "class": "rock", "contents": { "regisText": "P[40,40]V[90,90]" } } }"#);
    call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "c", "drawing": { "class": "rock", "contents": { "regisText": "P[300,300]V[310,310]" } } }"#);
    assert_eq!(host.call(PAGE, Op::RG_BOUNDS.number(), &[], Payload::Text(b"a")), Reply::Text("null".into()), "nothing is committed yet");
    let _ = sent(&mut host);
    host.begin_step(1);
    let Reply::Text(bounds) = host.call(PAGE, Op::RG_BOUNDS.number(), &[], Payload::Text(b"a")) else { panic!() };
    assert!(bounds.starts_with("{\"x\":10,\"y\":10,"), "{bounds}");
    assert_eq!(call(&mut host, Op::RG_OVERLAPS, &[], r#"{ "a": "a", "b": "b" }"#), Reply::Int(1));
    assert_eq!(call(&mut host, Op::RG_OVERLAPS, &[], r#"{ "a": "a", "b": "c" }"#), Reply::Int(0));
    assert_eq!(call(&mut host, Op::RG_HITS, &[], r#"{ "id": "a", "target": ".rock" }"#), Reply::Text("[\"b\"]".into()));
}

/// Measuring: size 1 is 9 by 20 a character (VT table 7-3), and the
/// packing is the width plus 65,536 times the height (section 10.2).
#[test]
fn measure() {
    let mut host = host();
    assert_eq!(call(&mut host, Op::RG_MEASURE, &[], r#"{ "text": "Harbour" }"#), Reply::Int(63 + 65_536 * 20));
    assert_eq!(call(&mut host, Op::RG_MEASURE, &[], r#"{ "text": "ab", "options": { "size": 3 } }"#), Reply::Int(54 + 65_536 * 45));
    assert_eq!(measure_width("Harbour", None, "en"), Ok(63));
    let options = json::parse("TEXT_MEASURE", br#"{ "size": 0 }"#).unwrap();
    assert_eq!(measure_width("ab", Some((&options, Path::root("TEXT_MEASURE"))), "en"), Ok(18));
}

/// `clearMacrograph` with an id defines it empty; with none clears the
/// context's with `@.` when it holds them all.
#[test]
fn clear_macrographs() {
    let mut host = host();
    call(&mut host, Op::RG_MACROGRAPH, &[], r#"{ "id": "m", "contents": { "regisText": "V[+1]" } }"#);
    call(&mut host, Op::RG_MACROGRAPH, &[], r#"{ "id": "n", "contents": { "regisText": "V[+2]" } }"#);
    assert_eq!(host.call(PAGE, Op::RG_CLEAR_MACROGRAPH.number(), &[], Payload::Text(b"m")), Reply::Undefined);
    assert_eq!(host.call(PAGE, Op::RG_CLEAR_MACROGRAPH.number(), &[], Payload::None), Reply::Undefined);
    assert_eq!(sent(&mut host), "@:AV[+1]@;@:BV[+2]@;@:A@;@.;");
}

/// Every step's ReGIS ends complete (TODO-7945, DEC-7952): one with a
/// drawing operation ends with its `D(C)`, and one with base commands
/// alone with `;`, so that a closing string or number is drawn in its own
/// step. A step with nothing sends nothing.
#[test]
fn a_step_of_base_commands_alone_ends_with_a_semicolon() {
    let mut host = host();
    call(&mut host, Op::RG_SCREEN, &[], r#"{ "regisText": "P[100,100]T(S4)'MMMM'" }"#);
    assert_eq!(sent(&mut host), "P[100,100]T(S4)'MMMM';");
    host.begin_step(1);
    call(&mut host, Op::RG_SCREEN, &[], r#"{ "regisText": "P[100,100]T(S4)'MMMM'" }"#);
    call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "a" }"#);
    assert_eq!(sent(&mut host), "P[100,100]T(S4)'MMMM'D(S1(X0))D(C)", "the commit ends the step");
    host.begin_step(2);
    assert_eq!(sent(&mut host), "");
}

/// The message of a refusal, with whether it was a `RangeError`.
fn refusal(reply: &Reply) -> (bool, &str) {
    match reply {
        Reply::Range(text) => (true, text),
        Reply::Type(text) => (false, text),
        other => panic!("not refused: {other:?}"),
    }
}

/// TODO-8129: a fault found inside an expanded macrograph call is kept,
/// so a call seventeen deep is a `RangeError` naming
/// `MAX_MACROGRAPH_DEPTH` (sixteen deep is taken), and a macrograph that
/// calls itself is refused where it is defined (section 6.8; VT section
/// 9.1). Before, the inner reading's fault was overwritten by the call's
/// own verdict and both were accepted.
#[test]
fn a_macrograph_past_its_depth_or_calling_itself_is_refused() {
    let mut host = host();
    let define = |host: &mut Host, id: &str, body: &str| call(host, Op::RG_MACROGRAPH, &[], &format!(r#"{{ "id": "{id}", "contents": {body} }}"#));
    assert!(matches!(define(&mut host, "depth-0", r#"[{ "position": [[1, 1]] }]"#), Reply::Int(_)));
    for level in 1..=regis::limits::MAX_MACROGRAPH_DEPTH {
        let made = define(&mut host, &format!("depth-{level}"), &format!(r#"[{{ "call": "depth-{}" }}]"#, level - 1));
        assert!(matches!(made, Reply::Int(_)), "{level}: {made:?}");
    }
    let calling = |host: &mut Host, id: &str, deepest: usize| {
        call(host, Op::RG_DRAWING, &[], &format!(r#"{{ "id": "{id}", "drawing": {{ "contents": [{{ "call": "depth-{deepest}" }}] }} }}"#))
    };
    let deepest = regis::limits::MAX_MACROGRAPH_DEPTH - 1;
    assert!(matches!(calling(&mut host, "at", deepest), Reply::Int(_)), "{} levels are taken", deepest + 1);
    let past = calling(&mut host, "past", deepest + 1);
    let (range, message) = refusal(&past);
    assert!(range && message.starts_with("MAX_MACROGRAPH_DEPTH"), "{past:?}");
    // A body that calls its own macrograph, once it is defined.
    assert!(matches!(define(&mut host, "loop", r#"[{ "position": [[1, 1]] }]"#), Reply::Int(_)));
    let itself = define(&mut host, "loop", r#"[{ "call": "loop" }]"#);
    let (range, message) = refusal(&itself);
    assert!(!range && message.contains("never calls the macrograph itself"), "{itself:?}");
    // A body whose expansion breaks a rule where it is called: an open
    // position stack inside it is still counted there.
    assert!(matches!(define(&mut host, "push", r#"{ "regisText": "P(B)" }"#), Reply::Int(_)));
    let opened = call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "open", "drawing": { "contents": [{ "call": "push" }] } }"#);
    let (_, message) = refusal(&opened);
    assert!(message.contains("UNBALANCED_STACK"), "{opened:?}");
}

/// TODO-8123, limits audit R-9: the text controls saved by T(B) are
/// counted against the renderer's `MAX_TEXT_STACK`, so the save past it
/// is a `RangeError` naming it, at the call, through typed commands and
/// ReGIS text alike. Before, seventeen saves were accepted and the
/// receiver dropped the seventeenth.
#[test]
fn the_text_controls_are_saved_at_most_max_text_stack_deep() {
    let mut host = host();
    let most = regis::limits::MAX_TEXT_STACK;
    let typed = |saves: usize| {
        let mut contents: Vec<&str> = vec![r#"{ "textControls": "save" }"#; saves];
        contents.extend(vec![r#"{ "textControls": "restore" }"#; saves]);
        format!("[{}]", contents.join(", "))
    };
    let at = call(&mut host, Op::RG_DRAWING, &[], &format!(r#"{{ "id": "at", "drawing": {{ "contents": {} }} }}"#, typed(most)));
    assert!(matches!(at, Reply::Int(_)), "{at:?}");
    let past = call(&mut host, Op::RG_DRAWING, &[], &format!(r#"{{ "id": "past", "drawing": {{ "contents": {} }} }}"#, typed(most + 1)));
    let (range, message) = refusal(&past);
    assert!(range && message.starts_with("MAX_TEXT_STACK"), "{past:?}");
    let text = format!(r#"{{ "id": "text", "drawing": {{ "contents": {{ "regisText": "{}{}" }} }} }}"#, "T(B)".repeat(most + 1), "T(E)".repeat(most + 1));
    let refused = call(&mut host, Op::RG_DRAWING, &[], &text);
    let (range, message) = refusal(&refused);
    assert!(range && message.starts_with("MAX_TEXT_STACK"), "{message}");
    // Saves restored as they go never pass it.
    let paired = format!(r#"{{ "id": "paired", "drawing": {{ "contents": {{ "regisText": "{}" }} }} }}"#, "T(B)T(E)".repeat(most + 1));
    assert!(matches!(call(&mut host, Op::RG_DRAWING, &[], &paired), Reply::Int(_)));
}

/// TODO-8127: a frame list past its bound is a `RangeError` naming the
/// renderer's `MAX_FRAME_ENTRIES`, the name the specification and the
/// limits card give it, not the teletext and NAPLPS `MAX_OBJECT_FRAMES`.
#[test]
fn a_frame_list_past_its_bound_names_max_frame_entries() {
    let mut host = host();
    call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "f" }"#);
    let list = |entries: usize| vec![r#""f""#; entries].join(",");
    let most = regis::limits::MAX_FRAME_ENTRIES;
    let at = call(&mut host, Op::RG_DRAWING, &[], &format!(r#"{{ "id": "at", "drawing": {{ "frames": [{}] }} }}"#, list(most)));
    assert!(matches!(at, Reply::Int(_)), "{at:?}");
    let past = call(&mut host, Op::RG_DRAWING, &[], &format!(r#"{{ "id": "past", "drawing": {{ "frames": [{}] }} }}"#, list(most + 1)));
    let (range, message) = refusal(&past);
    assert!(range && message.starts_with("MAX_FRAME_ENTRIES"), "{past:?}");
}

/// Limits audit R-6: a colour's name is held to `MAX_LABEL_BYTES` (255),
/// by name; it was 32, unpublished.
#[test]
fn a_colour_name_is_held_to_the_label_bound() {
    let mut host = host();
    let most = MAX_LABEL_BYTES;
    let define = |host: &mut Host, name: &str| call(host, Op::RG_OUTPUT_MAP_DEFINE, &[], &format!(r#"{{ "name": "{name}", "color": {{ "l": 50 }} }}"#));
    assert_eq!(define(&mut host, &"n".repeat(most)), Reply::Int(8));
    let past = define(&mut host, &"m".repeat(most + 1));
    let (range, message) = refusal(&past);
    assert!(range && message.starts_with("MAX_COLOUR_NAME_BYTES"), "{past:?}");
}

/// Limits audit R-7: a drawing's class names are bounded by the call and
/// the host's state alone, charged their bytes; 1,024 bytes of them were
/// refused naming `MAX_STRING_BYTES`, a bound of a string they never
/// become.
#[test]
fn a_drawings_class_names_are_bounded_by_memory_alone() {
    let mut host = host();
    let names: Vec<String> = (0..400).map(|index| format!("class-{index:04}")).collect();
    let class = names.join(" ");
    assert!(class.len() > regis::limits::MAX_STRING_BYTES);
    let made = call(&mut host, Op::RG_DRAWING, &[], &format!(r#"{{ "id": "many", "drawing": {{ "class": "{class}" }} }}"#));
    assert!(matches!(made, Reply::Int(_)), "{made:?}");
    assert_eq!(call(&mut host, Op::RG_SET, &[], r#"{ "target": ".class-0399", "attributes": { "x": 5 } }"#), Reply::Int(1));
}

/// TODO-8119 option 2, limits audit R-8: plain printable ASCII, written
/// in alphabet 0, never becomes the engine's picture text, so it is not
/// held to `MAX_TEXT_CHARS`: a long text is written as strings each
/// within `MAX_STRING_BYTES`, quotes doubled, in one text command, and
/// read back whole. Before, 1,001 characters were refused naming
/// `MAX_TEXT_CHARS`.
#[test]
fn plain_text_past_max_text_chars_is_written_as_strings_within_the_string_bound() {
    let mut host = host();
    let text = format!("{}{}", "a".repeat(3_000), "'".repeat(700));
    let made = call(&mut host, Op::RG_DRAWING, &[], &format!(r#"{{ "id": "long", "drawing": {{ "contents": [{{ "text": "{text}" }}] }} }}"#));
    assert!(matches!(made, Reply::Int(_)), "{made:?}");
    let written = encoded(&format!(r#"[{{ "text": "{text}" }}]"#), false).unwrap();
    read_back(&written);
    let mut reader = Reader::new();
    let mut strings = Vec::new();
    let mut text_of = |part: Part| {
        if let Part::Text { bytes } = part {
            strings.push(bytes);
        }
    };
    reader.read(written.as_bytes(), &mut text_of);
    // The last string's closing quote is told at the end, when no quote
    // can follow it.
    reader.finish(&mut text_of);
    assert!(strings.len() > 1 && strings.iter().all(|bytes| *bytes <= regis::limits::MAX_STRING_BYTES), "{strings:?}");
    // The reader counts a doubled quote once, as the receiver keeps it.
    assert_eq!(strings.iter().sum::<usize>(), 3_000 + 700, "nothing lost");
    assert_eq!(written.matches('T').count(), 1, "one text command: {written:.40}");
}

/// Limits audit R-10 (DEC-8338): an id is 1 to `MAX_LABEL_BYTES` (255)
/// bytes in every renderer and the components, one grammar (section
/// 3.9); the id past it is a `RangeError` naming `MAX_ID_BYTES`. It was
/// 64 bytes, a starting value.
#[test]
fn an_id_is_as_long_as_a_label_in_every_renderer() {
    let mut host = host();
    let id = "i".repeat(MAX_LABEL_BYTES);
    let made = call(&mut host, Op::RG_DRAWING, &[], &format!(r#"{{ "id": "{id}" }}"#));
    assert!(matches!(made, Reply::Int(_)), "{made:?}");
    let past = call(&mut host, Op::RG_DRAWING, &[], &format!(r#"{{ "id": "{id}i" }}"#));
    let (range, message) = refusal(&past);
    assert!(range && message.starts_with("MAX_ID_BYTES"), "{past:?}");
    assert_eq!(
        [crate::teletext::limits::MAX_ID_BYTES, crate::ui::limits::MAX_UI_ID_BYTES, MAX_ID_BYTES],
        [MAX_LABEL_BYTES; 3],
        "teletext's ids, the components' and ReGIS's are one bound"
    );
}

/// The limits audit's R-1 (DEC-8351): the host's own terminal, which
/// tells a script of a commit that fails, is granted the renderer's
/// `GRANTED_WORK_PER_SECOND` by the ticks that pass, as the decoder
/// grants the receiver's, so a page that scrolls its base at every tick
/// keeps drawing for as long as it scrolls. On its bytes alone the
/// terminal's allowance ran out after about 33 scrolls, half a second.
#[test]
fn a_base_scrolling_every_tick_keeps_its_work_for_ten_seconds() {
    const TICKS: u64 = 10 * regis::limits::TICKS_PER_SECOND;
    let mut host = host();
    for tick in 1..=TICKS {
        host.begin_step(tick);
        call(&mut host, Op::RG_SCREEN, &[], r#"{ "regisText": "S[+1,+0]" }"#);
        let _ = host.take_batch(u32::try_from(tick).unwrap(), &[]);
    }
    let receiver = host.regis.receiver.as_mut().expect("the steps fed the host's terminal");
    let events = receiver.terminal.feed_regis(&mut receiver.screen, b"S[+1,+0]");
    assert!(!events.contains(&regis::Event::LimitReached), "the base's allowance ran out: {events:?}");
}
