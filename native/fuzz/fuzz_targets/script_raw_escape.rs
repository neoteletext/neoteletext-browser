//! The raw escape (script-api.md section 11.4, target 28; section 6.3,
//! "Raw ReGIS", and 7.3, "Raw NAPLPS"; REQ-7711): arbitrary fragments
//! through a ReGIS contents document's `raw` command, a selector byte choosing ReGIS, or a NAPLPS
//! `raw` instruction in the picture stream or a macro, with typed instructions before and after. Nothing
//! panics. A refused fragment changes nothing: the step stages nothing. An
//! accepted one leaves the drawing well-framed as the renderer's own
//! reader reads the whole result back: a ReGIS drawing's contents end at
//! rest with no command a drawing's contents never hold, and its commit
//! fails for no reason but its work, when the host holds the step back; a NAPLPS stream holds no definition
//! or RESET but the host's own, and no byte the renderer passes over or
//! refuses but for its pixel work.
#![no_main]

use std::fmt::Write as _;

use libfuzzer_sys::fuzz_target;
use naplps::{Act, Refusal};
use neoteletext_script::host::{Host, Payload, Reply, regis_contents_text};
use neoteletext_script::ops::Op;
use protocol::script::{ContextFlags, ContextId, ContextOpen, Level, Renderer};
use regis::{CommitError, Event as RegisEvent, Part, Reader};

/// The page context's number in a host call.
const PAGE: i32 = 2;
/// The longest fragment one input gives.
const MAX_FRAGMENT: usize = 4_096;
/// A ReGIS drawing at (100, 100) in the scene layer, as the tests make one.
const DRAWING: &[u8] = br#"{ "id": "d", "drawing": { "x": 100, "y": 100 } }"#;
/// What a ReGIS step defining drawing 1 alone is: its contents between these.
const CONTENTS_BEGIN: &[u8] = b"D(B1)";
const CONTENTS_END: &[u8] = b"D(E)D(C)";
/// NAPLPS's DEF MACRO to END, and RESET (ANSI X3.110-1983 sections 6.2
/// and 5.3.2.9).
const DEFINITIONS: core::ops::RangeInclusive<u8> = 0x80..=0x85;
const RESET: u8 = 0x20;

fn opening(renderer: Renderer) -> ContextOpen {
    ContextOpen {
        context: ContextId::Page,
        api: 1,
        renderer,
        level: Level::TwoFive,
        page: 0x100,
        subcode: 0,
        flags: ContextFlags::default(),
        tick_divisor: 1,
        language: "en".into(),
        channel_url: "https://example.test/chan/".into(),
        page_url: "https://example.test/chan/100.tti".into(),
        script_url: "https://example.test/chan/page.js".into(),
        channel_title: "Example".into(),
        seed: [7; 32],
        epoch_seconds: 1_800_000_000,
        zone_minutes: 0,
        keys: Vec::new(),
        sounds: Vec::new(),
        sound_files: Vec::new(),
        source_bytes: 10,
    }
}

/// `text` as a JSON string, each byte the character of its number:
/// bytes past 7/14 are the characters the escape refuses.
fn json_string(text: &[u8]) -> String {
    let mut out = String::from("\"");
    for byte in text {
        match byte {
            b'"' | b'\\' => {
                out.push('\\');
                out.push(char::from(*byte));
            }
            0x20..=0x7E => out.push(char::from(*byte)),
            _ => {
                let _ = write!(out, "\\u{byte:04x}");
            }
        }
    }
    out.push('"');
    out
}

/// The ReGIS half: typed commands, the fragment as a `raw` command,
/// typed commands, as one `RegisContents` document.
fn regis(host: &mut Host, before: u8, fragment: &[u8]) {
    if !matches!(host.call(PAGE, Op::RG_DRAWING.number(), &[], Payload::Text(DRAWING)), Reply::Int(_)) {
        return;
    }
    let mut stream = host.take_batch(0, &[]).regis.unwrap_or_default();
    host.begin_step(1, true);
    let mut commands = Vec::new();
    if before & 1 != 0 {
        commands.push(format!(r#"{{ "write": {{ "foregroundIntensity": {} }} }}, {{ "vector": [["-7", "+9"]] }}"#, before % 16));
    }
    if before & 2 != 0 {
        // Text in another set leaves alphabet 0 selected.
        commands.push(r#"{ "text": "\u00e9l\u03a9", "options": { "language": "el" } }"#.to_owned());
    }
    commands.push(format!(r#"{{ "raw": {} }}"#, json_string(fragment)));
    if before & 4 != 0 {
        commands.push(r#"{ "vector": [["-3", "+4"]] }"#.to_owned());
    }
    let contents = format!("[{}]", commands.join(", "));
    let document = format!(r#"{{ "id": "d", "contents": {contents} }}"#);
    let reply = host.call(PAGE, Op::RG_DEFINE.number(), &[], Payload::Text(document.as_bytes()));
    let sent = host.take_batch(1, &[]).regis;
    if reply != Reply::Undefined {
        assert!(sent.is_none(), "a refused fragment staged {:?}", sent.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()));
        return;
    }
    let Some(sent) = sent else {
        // The host runs every step through the renderer's validator and
        // holds back a step whose commit would fail (section 6.2,
        // "Commit"): for a fragment that passed every rule, only its
        // work may fail it. The contents are the encoder's alone.
        let contents = regis_contents_text(contents.as_bytes(), false).expect("an accepted document encodes");
        let mut step = stream.clone();
        step.extend_from_slice(CONTENTS_BEGIN);
        step.extend_from_slice(&contents);
        step.extend_from_slice(CONTENTS_END);
        let refused =
            regis::Validator::new().feed_regis(&step).into_iter().any(|event| matches!(event, RegisEvent::CommitFailed { error: CommitError::Work, .. }));
        assert!(refused, "an accepted definition was staged nowhere: {}", String::from_utf8_lossy(&step));
        return;
    };
    let contents = sent
        .strip_prefix(CONTENTS_BEGIN)
        .and_then(|rest| rest.strip_suffix(CONTENTS_END))
        .unwrap_or_else(|| panic!("the step is not one definition: {}", String::from_utf8_lossy(&sent)));
    let mut reader = Reader::new();
    let mut found = |part: Part| {
        assert!(
            !matches!(part, Part::Command { letter: b'D' | b'S' | b'L' | b'R', .. } | Part::Definition(_) | Part::ClearMacrographs),
            "{part:?} in {}",
            String::from_utf8_lossy(contents)
        );
    };
    reader.read(contents, &mut found);
    reader.finish(&mut found);
    assert!(reader.at_rest(), "the contents end open: {}", String::from_utf8_lossy(contents));
    stream.extend_from_slice(&sent);
    let mut validator = regis::Validator::new();
    for event in validator.feed_regis(&stream) {
        if let RegisEvent::CommitFailed { error, .. } = event {
            assert!(matches!(error, CommitError::Work), "the commit failed ({error:?}): {}", String::from_utf8_lossy(&stream));
        }
    }
}

/// The NAPLPS half: the picture stream or a macro, typed instructions
/// before and after, the fragment as a `raw` instruction (section 7.12).
fn naplps(host: &mut Host, before: u8, fragment: &[u8]) {
    let symbol = before & 8 != 0;
    let mut instructions = Vec::new();
    if before & 1 != 0 {
        instructions.push(format!(r#"{{ "op": "selectColor", "entry": {} }}"#, before % 16));
        instructions.push(r#"{ "op": "setLine", "relative": true, "pairs": [[[0.25, 0.25], [0.125, -0.0625]]] }"#.to_owned());
    }
    let bytes: Vec<String> = fragment.iter().map(u8::to_string).collect();
    instructions.push(format!(r#"{{ "op": "raw", "bytes": [{}] }}"#, bytes.join(",")));
    if before & 4 != 0 {
        instructions.push(r#"{ "op": "selectColor", "entry": 7 }"#.to_owned());
        instructions.push(r#"{ "op": "setRectangle", "filled": true, "pairs": [[[0.125, 0.125], [0.0625, 0.0625]]] }"#.to_owned());
    }
    let list = format!("[{}]", instructions.join(","));
    let reply = if symbol {
        let document = format!(r#"{{ "id": "m", "instructions": {list} }}"#);
        host.call(PAGE, Op::NP_DEFINE_MACRO.number(), &[], Payload::Text(document.as_bytes()))
    } else {
        host.call(PAGE, Op::NP_PAINT.number(), &[], Payload::Text(list.as_bytes()))
    };
    let sent = host.take_batch(0, &[]).naplps;
    if reply != Reply::Undefined {
        assert!(sent.is_none(), "a refused fragment staged {sent:?}");
        return;
    }
    let sent = sent.expect("an accepted painting is staged");
    let mut validator = naplps::Validator::new();
    let (_, acts) = validator.feed_reading(&sent.bytes);
    validator.finish();
    let definitions = acts.iter().filter(|act| matches!(act, Act::Control1(code) if DEFINITIONS.contains(code))).count();
    let resets = acts.iter().filter(|act| **act == Act::Opcode(RESET)).count();
    // The generation's opening is at most one RESET, the host's; a macro
    // is one DEF MACRO and its END.
    assert!(resets <= 1, "{acts:?}");
    assert_eq!(definitions, if symbol { 2 } else { 0 }, "{acts:?}");
    let diagnostics = validator.diagnostics();
    assert_eq!(diagnostics.passed_over, 0, "the renderer passed bytes over: {diagnostics:?}");
    for kind in Refusal::ALL {
        assert!(kind == Refusal::WorkLimit || diagnostics.count(kind) == 0, "the renderer refused {kind:?}: {diagnostics:?}");
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&selector, rest)) = data.split_first() else { return };
    let Some((&before, fragment)) = rest.split_first() else { return };
    let fragment = &fragment[..fragment.len().min(MAX_FRAGMENT)];
    let renderer = if selector & 1 == 0 { Renderer::Regis } else { Renderer::Naplps };
    let mut host = Host::new();
    host.open(opening(renderer), 10);
    host.begin_step(0, true);
    if renderer == Renderer::Regis {
        regis(&mut host, before, fragment);
    } else {
        naplps(&mut host, before, fragment);
    }
});
