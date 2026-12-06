//! Host-run animation on NAPLPS pages (script-api.md sections 3.9 and
//! 7.11; operations 314, 315 and 410): ANIMATE operations in whole dots
//! each tick, `bounds` as the animation has placed the object, SET COLOR
//! each tick the entry changes, and the one-writer rule.
#![allow(clippy::unwrap_used, clippy::panic, reason = "tests")]

use protocol::script::{ContextFlags, ContextOpen, Level, Renderer};

use super::*;
use crate::host::{EventKind, Payload};
use crate::ops::Op;
use crate::random::SEED_BYTES;

const PAGE: i32 = 2;

fn host() -> Host {
    let mut host = Host::new();
    for (context, bytes) in [(ContextId::Channel, 100), (ContextId::Page, 200)] {
        host.open(
            ContextOpen {
                context,
                api: 1,
                renderer: Renderer::Naplps,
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
            },
            bytes,
        );
    }
    at(&mut host, 0);
    call(&mut host, Op::NP_DEFINE_MACRO, r#"{ "id": "dot", "instructions": [{ "op": "point", "to": [[0, 0]] }] }"#);
    let object = r#"{ "id": "a", "object": { "frames": ["dot", "dot", "dot"], "x": 0.25, "y": 0.25, "width": 0.125, "height": 0.0625 } }"#;
    assert!(matches!(host.call(PAGE, Op::NP_OBJECT.number(), &[1], Payload::Text(object.as_bytes())), Reply::Int(_)));
    let _ = host.take_batch(0, &[]);
    host
}

fn at(host: &mut Host, tick: u64) {
    host.begin_step(tick, true);
    host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
}

fn call(host: &mut Host, op: Op, document: &str) -> Reply {
    host.call(PAGE, op.number(), &[], Payload::Text(document.as_bytes()))
}

/// The step at `tick` with nothing from the script: its ANIMATE
/// operations, and whether it appended NAPLPS.
fn tick(host: &mut Host, tick: u64) -> (Vec<OperationKind>, bool) {
    host.end_callback();
    host.begin_step(tick, true);
    host.animations_run();
    let batch = host.take_batch(0, &[]);
    (batch.animate.unwrap_or_default().into_iter().map(|operation| operation.kind).collect(), batch.naplps.is_some())
}

/// `animate` (operation 314): the rectangle's lower-left corner from its
/// own 0.25 to 0.5 over six ticks, as whole dots (left round(x × 960),
/// top round(540 − (y + height) × 960), section 7.10), and `bounds` at
/// each tick as the animation has placed it (section 7.11).
#[test]
fn animate_moves_in_whole_dots() {
    let mut host = host();
    at(&mut host, 1);
    assert!(matches!(call(&mut host, Op::NP_ANIMATION_START, r#"{ "id": "a", "keyframes": [{ "x": 0.5 }], "timing": { "duration": 100 } }"#), Reply::Int(_)));
    let mut moves = Vec::new();
    for at in 1..=7 {
        moves.extend(tick(&mut host, at).0);
    }
    assert_eq!(moves, [240, 280, 320, 360, 400, 440, 480].map(|x| OperationKind::Move { relative: false, x, y: 240 }).to_vec());
    assert_eq!(call(&mut host, Op::NP_BOUNDS, "a"), Reply::Text(r#"{"x":0.5,"y":0.25,"width":0.125,"height":0.0625}"#.into()));
    assert_eq!(host.take_animation_ends(ContextId::Page).len(), 1);
}

/// Shown and frames, the frame within the object's own list.
#[test]
fn shown_and_frame() {
    let mut host = host();
    at(&mut host, 1);
    call(&mut host, Op::NP_ANIMATION_START, r#"{ "id": "a", "keyframes": [{ "shown": false, "frame": 2 }], "timing": { "duration": 33.4 } }"#);
    let seen: Vec<Vec<OperationKind>> = (1..=3).map(|at| tick(&mut host, at).0).collect();
    assert_eq!(
        seen,
        vec![vec![OperationKind::Show, OperationKind::Frame(0)], vec![OperationKind::Hide, OperationKind::Frame(1)], vec![OperationKind::Frame(2)]]
    );
    let past = call(&mut host, Op::NP_ANIMATION_START, r#"{ "id": "a", "keyframes": [{ "frame": 3 }], "timing": { "duration": 100 } }"#);
    assert!(matches!(&past, Reply::Range(text) if text.contains("MAX_OBJECT_FRAMES")), "{past:?}");
}

/// One writer a property: `set` of x and the script's own move end the
/// animation, not completed; `set` of the class leaves it; `cancel`
/// (operation 410) ends it.
#[test]
fn later_writers_end_it() {
    let start = r#"{ "id": "a", "keyframes": [{ "x": 0.5 }], "timing": { "duration": 1000 } }"#;
    for (op, document) in
        [(Op::NP_SET, r#"{ "target": "a", "changes": { "x": 0.1 } }"#), (Op::NP_ANIMATE, r#"{ "operation": "move", "id": "a", "x": 0.1, "y": 0.1 }"#)]
    {
        let mut host = host();
        at(&mut host, 1);
        let Reply::Int(id) = call(&mut host, Op::NP_ANIMATION_START, start) else { panic!() };
        call(&mut host, Op::NP_SET, r#"{ "target": "a", "changes": { "class": "rock" } }"#);
        assert_eq!(host.take_animation_ends(ContextId::Page), Vec::new());
        call(&mut host, op, document);
        assert_eq!(host.take_animation_ends(ContextId::Page), vec![(id, false)]);
    }
    let mut host = host();
    at(&mut host, 1);
    let Reply::Int(id) = call(&mut host, Op::NP_ANIMATION_START, start) else { panic!() };
    assert_eq!(host.call(PAGE, Op::ANIMATION_CANCEL.number(), &[id], Payload::None), Reply::Undefined);
    assert_eq!(tick(&mut host, 2).0, Vec::new());
    assert_eq!(host.take_animation_ends(ContextId::Page), vec![(id, false)]);
}

/// `animateColor` (operation 315): SELECT COLOR and SET COLOR appended
/// each tick the colour the receiver reads changes, none once it holds;
/// `colorMap.set` of the entry ends it.
#[test]
fn animate_color_appends_set_color() {
    let mut host = host();
    at(&mut host, 1);
    let black = r#"{ "green": 0, "red": 0, "blue": 0 }"#;
    let white = r#"{ "green": 1, "red": 1, "blue": 1 }"#;
    let document = format!(r#"{{ "entry": 3, "keyframes": [{{ "color": {black} }}, {{ "color": {white} }}], "timing": {{ "duration": 33.4 }} }}"#);
    assert!(matches!(call(&mut host, Op::NP_ANIMATE_COLOR, &document), Reply::Int(_)));
    assert_eq!((1..=4).map(|at| tick(&mut host, at).1).collect::<Vec<_>>(), vec![true, true, true, false]);
    assert_eq!(host.take_animation_ends(ContextId::Page).len(), 1);
    at(&mut host, 5);
    let held = format!(r#"{{ "entry": 3, "keyframes": [{{ "color": {black} }}, {{ "color": {black} }}], "timing": {{ "duration": 1000 }} }}"#);
    let Reply::Int(id) = call(&mut host, Op::NP_ANIMATE_COLOR, &held) else { panic!() };
    assert_eq!((6..=7).map(|at| tick(&mut host, at).1).collect::<Vec<_>>(), vec![true, false], "sent once, then held");
    at(&mut host, 8);
    call(&mut host, Op::NP_COLOR_SET, &format!(r#"{{ "entry": 3, "color": {white} }}"#));
    assert_eq!(host.take_animation_ends(ContextId::Page), vec![(id, false)]);
    let channel = host.call(1, Op::NP_ANIMATE_COLOR.number(), &[], Payload::Text(document.as_bytes()));
    assert!(matches!(channel, Reply::Type(_)), "the colour map is the page context's: {channel:?}");
}
