//! The raw escape (script-api.md section 11.4, target 28; section 6.3,
//! "Raw ReGIS", and 7.3, "Raw NAPLPS"; REQ-7711): arbitrary fragments
//! through a painter's `raw`, a selector byte choosing ReGIS, or NAPLPS's
//! backdrop or a symbol, with typed calls before and after. Nothing
//! panics. A refused fragment changes nothing: the step stages nothing. An
//! accepted one leaves the drawing well-framed as the renderer's own
//! reader reads the whole result back: a ReGIS drawing's contents end at
//! rest with no command a drawing's contents never hold, and its commit
//! fails for no reason but its work, when the host holds the step back; a NAPLPS stream holds no definition
//! or RESET but the host's own, and no byte the renderer passes over or
//! refuses but for its pixel work.
#![no_main]

use libfuzzer_sys::fuzz_target;
use naplps::{Act, Refusal};
use neoteletext_script::host::naplps::program::Paint as NaplpsPaint;
use neoteletext_script::host::{Host, Payload, Reply, regis_painter_contents};
use neoteletext_script::ops::{Op, RegisPaint};
use protocol::script::{ContextFlags, ContextId, ContextOpen, Level, Renderer};
use regis::{CommitError, Event as RegisEvent, Part, Reader};

/// The page context's number in a host call.
const PAGE: i32 = 2;
/// The longest fragment one input gives.
const MAX_FRAGMENT: usize = 4_096;
/// A ReGIS drawing at (100, 100) in the scene layer, as the tests make one.
const DRAWING: [i32; 8] = [0, 0, 1, 100, 100, 0, -1, 1];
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

fn words(program: &[i32]) -> Vec<u8> {
    program.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// The ReGIS half: typed calls, the fragment as text, typed calls.
fn regis(host: &mut Host, before: u8, fragment: &[u8]) {
    let Reply::Int(drawing) = host.call(PAGE, Op::RG_DRAWING.number(), &DRAWING, Payload::None) else { return };
    let mut stream = host.take_batch(0, &[]).regis.unwrap_or_default();
    host.begin_step(1, true);
    let mut program = Vec::new();
    if before & 1 != 0 {
        program.extend_from_slice(&[RegisPaint::INK.number(), i32::from(before % 16), RegisPaint::LINE_TO.number(), -7, 9]);
    }
    if before & 2 != 0 {
        // Text in another set leaves alphabet 0 selected.
        program.extend_from_slice(&[RegisPaint::TEXT.number()]);
        program.extend_from_slice(&[i32::MIN; 10]);
        program.extend_from_slice(&[2, i32::from(b'e'), i32::from(b'l'), 1, 0x3A9]);
    }
    program.push(RegisPaint::RAW.number());
    program.push(i32::try_from(fragment.len()).unwrap_or(0));
    // Each byte as the character of its number: bytes past 7/14 are the
    // characters the escape refuses.
    program.extend(fragment.iter().map(|byte| i32::from(*byte)));
    if before & 4 != 0 {
        program.extend_from_slice(&[RegisPaint::LINE_TO.number(), -3, 4]);
    }
    let reply = host.call(PAGE, Op::RG_DEFINE.number(), &[drawing], Payload::Ints(&words(&program)));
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
        let contents = regis_painter_contents(&program, "en", false).expect("an accepted program encodes");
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

/// The NAPLPS half: the backdrop or a symbol, typed calls, the fragment.
fn naplps(host: &mut Host, before: u8, fragment: &[u8]) {
    let symbol = before & 8 != 0;
    let mut program = Vec::new();
    if before & 1 != 0 {
        program.extend_from_slice(&[NaplpsPaint::INK.number(), i32::from(before % 16), NaplpsPaint::LINE_BY.number(), 7, 9]);
    }
    program.push(NaplpsPaint::RAW.number());
    program.push(i32::try_from(fragment.len()).unwrap_or(0));
    program.extend(fragment.iter().map(|byte| i32::from(*byte)));
    if before & 4 != 0 {
        program.extend_from_slice(&[NaplpsPaint::INK.number(), 7, NaplpsPaint::FILL_RECT.number(), 10, 10, 20, 20]);
    }
    let reply = if symbol {
        host.call(PAGE, Op::NP_SYMBOL.number(), &[0, 30, 30], Payload::Ints(&words(&program)))
    } else {
        host.call(PAGE, Op::NP_PAINT.number(), &[], Payload::Ints(&words(&program)))
    };
    let sent = host.take_batch(0, &[]).naplps;
    let accepted = if symbol { matches!(reply, Reply::Int(_)) } else { reply == Reply::Undefined };
    if !accepted {
        assert!(sent.is_none(), "a refused fragment staged {sent:?}");
        return;
    }
    let sent = sent.expect("an accepted painting is staged");
    let mut validator = naplps::Validator::new();
    let (_, acts) = validator.feed_reading(&sent.bytes);
    validator.finish();
    let definitions = acts.iter().filter(|act| matches!(act, Act::Control1(code) if DEFINITIONS.contains(code))).count();
    let resets = acts.iter().filter(|act| **act == Act::Opcode(RESET)).count();
    // The generation's opening is one RESET; a symbol is one DEF MACRO
    // and its END.
    assert_eq!((resets, definitions), (1, if symbol { 2 } else { 0 }), "{acts:?}");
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
