//! Host-run animation on ReGIS pages (script-api.md sections 3.9 and
//! 6.10; operations 219, 220 and 410, event 50): what the host sends each
//! tick, the ends it tells, and the one-writer rule.
#![allow(clippy::arithmetic_side_effects, clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, reason = "tests")]

use neoteletext_rules::animate::{Operation, OperationKind};
use protocol::script::{ContextFlags, ContextOpen, Level, Renderer};

use super::super::super::Payload;
use super::*;
use crate::ops::Op;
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
        flags: ContextFlags::default(),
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

/// A host with both contexts on a ReGIS page, and the page's drawing "a"
/// at (10, 20) committed.
fn page() -> Host {
    let mut host = Host::new();
    host.open(opening(ContextId::Channel), 100);
    host.open(opening(ContextId::Page), 200);
    host.begin_step(0, true);
    assert_eq!(call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "a", "drawing": { "x": 10, "y": 20 } }"#), Reply::Int(1));
    let _ = host.take_batch(0, &[]);
    host
}

fn call(host: &mut Host, op: Op, ints: &[i32], document: &str) -> Reply {
    let payload = if document.is_empty() { Payload::None } else { Payload::Text(document.as_bytes()) };
    host.call(PAGE, op.number(), ints, payload)
}

/// Runs the step at `tick` with nothing from the script: the animations,
/// then the batch's ANIMATE operations and ReGIS.
fn tick(host: &mut Host, tick: u64) -> (Vec<OperationKind>, String) {
    host.begin_step(tick, true);
    host.animations_run();
    let batch = host.take_batch(1, &[]);
    let operations = batch.animate.unwrap_or_default().into_iter().map(|Operation { kind, .. }| kind).collect();
    (operations, String::from_utf8_lossy(&batch.regis.unwrap_or_default()).into_owned())
}

fn moved(x: i16, y: i16) -> OperationKind {
    OperationKind::Move { relative: false, x, y }
}

/// `animate` (operation 219): an ANIMATE move each tick the position
/// changes, from the drawing's own x to the keyframe's over 100 ms (six
/// ticks), the y it does not animate its own; then the end, completed,
/// told once (event 50).
#[test]
fn animate_moves_each_tick_and_ends_completed() {
    let mut host = page();
    host.begin_step(1, true);
    let Reply::Int(id) = call(&mut host, Op::RG_ANIMATION_START, &[], r#"{ "id": "a", "keyframes": [{ "x": 70 }], "timing": { "duration": 100 } }"#) else {
        panic!()
    };
    host.animations_run();
    let first = host.take_batch(1, &[]).animate.unwrap();
    assert_eq!(first.iter().map(|operation| operation.kind).collect::<Vec<_>>(), vec![moved(10, 20)]);
    let mut seen = Vec::new();
    for at in 2..=7 {
        seen.extend(tick(&mut host, at).0);
        assert_eq!(host.take_animation_ends(ContextId::Page).is_empty(), at < 7, "tick {at}");
    }
    assert_eq!(seen, [20, 30, 40, 50, 60, 70].map(|x| moved(x, 20)).to_vec());
    // Ended where it stands: nothing more is sent, and its end was told once.
    assert_eq!(tick(&mut host, 8), (Vec::new(), String::new()));
    assert_eq!(host.take_animation_ends(ContextId::Page), Vec::new());
    let _ = id;
}

/// Shown switches half way through its interval; a frame rounds; a value
/// that did not change is not sent again.
#[test]
fn shown_and_frame() {
    let mut host = page();
    host.begin_step(1, true);
    call(
        &mut host,
        Op::RG_ANIMATION_START,
        &[],
        r#"{ "id": "a", "keyframes": [{ "shown": true, "frame": 0 }, { "shown": false, "frame": 4 }], "timing": { "duration": 66.67 }}"#,
    );
    let mut seen = Vec::new();
    for at in 1..=5 {
        seen.push(tick(&mut host, at).0);
    }
    assert_eq!(
        seen,
        vec![
            vec![OperationKind::Show, OperationKind::Frame(0)],
            vec![OperationKind::Frame(1)],
            vec![OperationKind::Hide, OperationKind::Frame(2)],
            vec![OperationKind::Frame(3)],
            vec![OperationKind::Frame(4)],
        ]
    );
    assert_eq!(host.take_animation_ends(ContextId::Page).len(), 1);
}

/// One writer a property (section 3.9): the script's `set` of x, its
/// ANIMATE move, a later animation of the same property and the
/// drawing's removal each end the animation, not completed; `cancel`
/// (operation 410) ends it where it stands.
#[test]
fn later_writers_end_it() {
    let start = |host: &mut Host| {
        let Reply::Int(id) = call(host, Op::RG_ANIMATION_START, &[], r#"{ "id": "a", "keyframes": [{ "x": 70 }], "timing": { "duration": 1000 } }"#) else {
            panic!()
        };
        id
    };
    let writers: [(&str, Op, &str); 4] = [
        ("set", Op::RG_SET, r#"{ "target": "a", "attributes": { "x": 5 } }"#),
        ("move", Op::RG_ANIMATE, r#"{ "operation": "move", "id": "a", "x": 1, "y": 2 }"#),
        ("animate", Op::RG_ANIMATION_START, r#"{ "id": "a", "keyframes": [{ "x": 1 }], "timing": { "duration": 100 } }"#),
        ("remove", Op::RG_REMOVE, r#""a""#),
    ];
    for (name, op, document) in writers {
        let mut host = page();
        host.begin_step(1, true);
        let id = start(&mut host);
        tick(&mut host, 2);
        host.begin_step(3, true);
        assert!(!matches!(call(&mut host, op, &[], document), Reply::Type(_) | Reply::Range(_)), "{name}");
        host.animations_run();
        assert_eq!(host.take_animation_ends(ContextId::Page)[0], (id, false), "{name}");
    }
    // Another property of the same drawing leaves it running.
    let mut host = page();
    host.begin_step(1, true);
    start(&mut host);
    call(&mut host, Op::RG_SET, &[], r#"{ "target": "a", "attributes": { "y": 5 } }"#);
    call(&mut host, Op::RG_ANIMATE, &[], r#"{ "operation": "order", "id": "a", "layer": 1, "order": 0 }"#);
    host.animations_run();
    assert_eq!(host.take_animation_ends(ContextId::Page), Vec::new());
    // Cancelled: its end is told, and nothing more is sent.
    let mut host = page();
    host.begin_step(1, true);
    let id = start(&mut host);
    tick(&mut host, 2);
    host.begin_step(3, true);
    assert_eq!(call(&mut host, Op::ANIMATION_CANCEL, &[id], ""), Reply::Undefined);
    assert_eq!(tick(&mut host, 3).0, Vec::new());
    assert_eq!(host.take_animation_ends(ContextId::Page), vec![(id, false)]);
}

/// `animateColor` (operation 220): `S(M n(…))` each tick the colour
/// changes, in HLS the shorter way round VT section 2.4.4.2's circle
/// (red 120 to blue 0 passes 60, magenta); the page context's only.
#[test]
fn animate_color_writes_the_output_map() {
    let mut host = page();
    host.begin_step(1, true);
    assert!(matches!(
        call(&mut host, Op::RG_ANIMATE_COLOR, &[2], r#"{ "keyframes": [{ "color": "R" }, { "color": "B" }], "timing": { "duration": 33.4 } }"#),
        Reply::Int(_)
    ));
    for (at, colour) in (1..=3).zip(["S(M2(H120L50S100))", "S(M2(H60L50S100))", "S(M2(H0L50S100))"]) {
        let written = tick(&mut host, at).1;
        assert!(written.contains(colour), "tick {at}: {written}");
    }
    assert_eq!(tick(&mut host, 4).1, "", "a colour that did not change is not written again");
    assert_eq!(host.take_animation_ends(ContextId::Page).len(), 1);
    // outputMap.set of the location is a later writer.
    host.begin_step(5, true);
    let Reply::Int(id) =
        call(&mut host, Op::RG_ANIMATE_COLOR, &[2], r#"{ "keyframes": [{ "color": { "l": 0 } }, { "color": { "l": 100 } }], "timing": { "duration": 1000 } }"#)
    else {
        panic!()
    };
    call(&mut host, Op::RG_OUTPUT_MAP_SET, &[2], r#""W""#);
    assert_eq!(host.take_animation_ends(ContextId::Page), vec![(id, false)]);
    for refused in [
        host.call(CHANNEL, Op::RG_ANIMATE_COLOR.number(), &[2], Payload::Text(br#"{ "keyframes": [{ "color": "R" }], "timing": { "duration": 100 } }"#)),
        call(&mut host, Op::RG_ANIMATE_COLOR, &[16], r#"{ "keyframes": [{ "color": "R" }], "timing": { "duration": 100 } }"#),
        call(&mut host, Op::RG_ANIMATE_COLOR, &[2], r#"{ "keyframes": [{ "color": "R", "easing": "ease" }], "timing": { "duration": 100 } }"#),
        call(&mut host, Op::RG_ANIMATE_COLOR, &[2], r#"{ "keyframes": [{ "color": "Q" }], "timing": { "duration": 100 } }"#),
    ] {
        assert!(matches!(refused, Reply::Type(_) | Reply::Range(_)), "{refused:?}");
    }
}

/// The schema's refusals, and operation 219 with no count of animated
/// drawings: the renderer withdrew `MAX_ANIMATED_DRAWINGS` (TODO-7754),
/// so any drawing may hold the receiver's animation state.
#[test]
fn refusals_and_no_bound_on_animated_drawings() {
    // Twice the renderer's withdrawn bound of 64 animated drawings
    // (TODO-7754): any drawing holds animation state, so past it another
    // is still animated.
    const PAST_THE_WITHDRAWN_BOUND: usize = 2 * 64;
    let mut host = page();
    for refused in [
        r#"{ "id": "nobody", "keyframes": [{ "x": 1 }], "timing": { "duration": 100 } }"#,
        r#"{ "id": "a", "keyframes": [], "timing": { "duration": 100 } }"#,
        r#"{ "id": "a", "keyframes": [{}], "timing": { "duration": 100 } }"#,
        r#"{ "id": "a", "keyframes": [{ "x": 1.5 }], "timing": { "duration": 100 } }"#,
        r#"{ "id": "a", "keyframes": [{ "x": 40000 }], "timing": { "duration": 100 } }"#,
        r#"{ "id": "a", "keyframes": [{ "frame": 256 }], "timing": { "duration": 100 } }"#,
        r#"{ "id": "a", "keyframes": [{ "x": 1, "colour": 2 }], "timing": { "duration": 100 } }"#,
        r#"{ "id": "a", "keyframes": [{ "x": 1, "offset": 2 }], "timing": { "duration": 100 } }"#,
        r#"{ "id": "a", "keyframes": [{ "x": 1 }] }"#,
    ] {
        assert!(matches!(call(&mut host, Op::RG_ANIMATION_START, &[], refused), Reply::Type(_) | Reply::Range(_)), "{refused}");
    }
    for number in 0..PAST_THE_WITHDRAWN_BOUND {
        let id = format!("d{number}");
        call(&mut host, Op::RG_DRAWING, &[], &format!(r#"{{ "id": "{id}" }}"#));
        assert_eq!(call(&mut host, Op::RG_ANIMATE, &[], &format!(r#"{{ "operation": "show", "id": "{id}" }}"#)), Reply::Undefined);
        // A step carries at most MAX_ANIMATE_OPERATIONS: commit as they fill one.
        if (number + 1) % crate::limits::regis::MAX_ANIMATE_OPERATIONS == 0 {
            let _ = host.take_batch(0, &[]);
            host.begin_step(u64::try_from(number).unwrap(), true);
        }
    }
    let reply = call(&mut host, Op::RG_ANIMATION_START, &[], r#"{ "id": "a", "keyframes": [{ "x": 1 }], "timing": { "duration": 100 } }"#);
    assert!(matches!(&reply, Reply::Int(_)), "{reply:?}");
    // One that holds state already may be animated.
    assert!(matches!(
        call(&mut host, Op::RG_ANIMATION_START, &[], r#"{ "id": "d0", "keyframes": [{ "x": 1 }], "timing": { "duration": 100 } }"#),
        Reply::Int(_)
    ));
}

/// A refused commit takes the step's ANIMATE operations with it: the
/// animation sends its value again at the next tick.
#[test]
fn a_refused_commit_sends_again() {
    let mut host = page();
    call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "b" }"#);
    let _ = host.take_batch(0, &[]);
    host.begin_step(1, true);
    call(&mut host, Op::RG_ANIMATION_START, &[], r#"{ "id": "a", "keyframes": [{ "x": 70 }, { "x": 70 }], "timing": { "duration": 1000 } }"#);
    // Sources that name each other: a commit the receiver refuses.
    call(&mut host, Op::RG_SET, &[], r#"{ "target": "a", "attributes": { "source": "b" } }"#);
    call(&mut host, Op::RG_SET, &[], r#"{ "target": "b", "attributes": { "source": "a" } }"#);
    assert_eq!(tick(&mut host, 1), (Vec::new(), String::new()));
    assert!(host.regis_take_failure(ContextId::Page).is_some());
    assert_eq!(tick(&mut host, 2).0, vec![moved(70, 20)]);
}

/// Section 6.13 and TODO-7736: `bounds`, `overlaps` and `hits` follow an
/// ANIMATE move, a script's or a host-run animation's, from the drawing's
/// own place; a `set` of x returns them to the drawing's own.
#[test]
fn the_queries_follow_an_animated_position() {
    let mut host = Host::new();
    host.open(opening(ContextId::Page), 200);
    host.begin_step(0, true);
    call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "a", "drawing": { "contents": { "regisText": "P[10,10]V[50,50]" } } }"#);
    call(&mut host, Op::RG_DRAWING, &[], r#"{ "id": "b", "drawing": { "class": "rock", "contents": { "regisText": "P[200,10]V[240,50]" } } }"#);
    let _ = host.take_batch(0, &[]);
    host.begin_step(1, true);
    let bounds = |host: &mut Host| {
        let Reply::Text(bounds) = call(host, Op::RG_BOUNDS, &[], "a") else { panic!() };
        bounds
    };
    // The query's payload is the id itself, not a document.
    assert!(bounds(&mut host).starts_with("{\"x\":10,\"y\":10,"), "{}", bounds(&mut host));
    assert_eq!(call(&mut host, Op::RG_OVERLAPS, &[], r#"{ "a": "a", "b": "b" }"#), Reply::Int(0));
    assert_eq!(call(&mut host, Op::RG_ANIMATE, &[], r#"{ "operation": "move", "id": "a", "x": 190, "y": 0 }"#), Reply::Undefined);
    assert!(bounds(&mut host).starts_with("{\"x\":200,\"y\":10,"), "{}", bounds(&mut host));
    assert_eq!(call(&mut host, Op::RG_OVERLAPS, &[], r#"{ "a": "a", "b": "b" }"#), Reply::Int(1));
    assert_eq!(call(&mut host, Op::RG_HITS, &[], r#"{ "id": "a", "target": ".rock" }"#), Reply::Text("[\"b\"]".into()));
    // The script's own x is a later writer: once committed, the drawing
    // is where its attributes say (the queries read the committed stream).
    call(&mut host, Op::RG_SET, &[], r#"{ "target": "a", "attributes": { "x": 5 } }"#);
    let _ = host.take_batch(1, &[]);
    host.begin_step(2, true);
    assert!(bounds(&mut host).starts_with("{\"x\":15,\"y\":10,"), "{}", bounds(&mut host));
    // A host-run animation moves it with no script, and the queries
    // follow it.
    assert!(matches!(
        call(&mut host, Op::RG_ANIMATION_START, &[], r#"{ "id": "a", "keyframes": [{ "x": 100 }], "timing": { "duration": 100 } }"#),
        Reply::Int(_)
    ));
    for at in 2..=8 {
        let _ = tick(&mut host, at);
    }
    assert!(bounds(&mut host).starts_with("{\"x\":110,\"y\":10,"), "{}", bounds(&mut host));
}

/// Section 6.4 and TODO-7736: `outputMap.get` answers a location's colour
/// as a running `animateColor` last wrote it, and the script's own value
/// again once `outputMap.set` writes the location.
#[test]
fn the_output_map_follows_a_colour_animation() {
    let mut host = page();
    host.begin_step(1, true);
    assert_eq!(call(&mut host, Op::RG_OUTPUT_MAP_GET, &[2], ""), Reply::Text("null".into()), "no animation has written it");
    assert!(matches!(
        call(&mut host, Op::RG_ANIMATE_COLOR, &[2], r#"{ "keyframes": [{ "color": "R" }, { "color": "B" }], "timing": { "duration": 33.4 } }"#),
        Reply::Int(_)
    ));
    let _ = tick(&mut host, 1);
    let _ = tick(&mut host, 2);
    assert_eq!(call(&mut host, Op::RG_OUTPUT_MAP_GET, &[2], ""), Reply::Text(r#"{"h":60,"l":50,"s":100}"#.into()));
    let _ = tick(&mut host, 3);
    assert_eq!(call(&mut host, Op::RG_OUTPUT_MAP_GET, &[2], ""), Reply::Text(r#"{"h":0,"l":50,"s":100}"#.into()));
    call(&mut host, Op::RG_OUTPUT_MAP_SET, &[2], r#""W""#);
    assert_eq!(call(&mut host, Op::RG_OUTPUT_MAP_GET, &[2], ""), Reply::Text("null".into()), "the script's own value again");
    assert!(matches!(call(&mut host, Op::RG_OUTPUT_MAP_GET, &[16], ""), Reply::Range(_)));
}

/// ANIM-6 and the fuzz target `script_animation`'s first find: a script's
/// `reset` of a drawing leaves as the operations it amounts to, never as
/// the RESET the link keeps for the decoder (a batch holding one is
/// refused whole); it ends a host-run animation of the drawing and puts
/// the queries back at the drawing's own place.
#[test]
fn a_reset_leaves_as_the_operations_it_amounts_to() {
    let mut host = page();
    host.begin_step(1, true);
    assert_eq!(call(&mut host, Op::RG_ANIMATE, &[], r#"{ "operation": "move", "id": "a", "x": 70, "y": 20 }"#), Reply::Undefined);
    assert_eq!(
        call(&mut host, Op::RG_ANIMATE, &[], r#"{ "operation": "cycle", "id": "a", "first": 0, "last": 2, "periodTicks": 4, "once": false }"#),
        Reply::Undefined
    );
    assert!(matches!(
        call(&mut host, Op::RG_ANIMATION_START, &[], r#"{ "id": "a", "keyframes": [{ "x": 90 }], "timing": { "duration": 1000 } }"#),
        Reply::Int(_)
    ));
    let _ = host.take_batch(1, &[]);
    host.begin_step(2, true);
    assert_eq!(call(&mut host, Op::RG_ANIMATE, &[], r#"{ "operation": "reset", "id": "a" }"#), Reply::Undefined);
    let batch = host.take_batch(1, &[]);
    let operations: Vec<OperationKind> = batch.animate.unwrap_or_default().into_iter().map(|Operation { kind, .. }| kind).collect();
    assert_eq!(operations, vec![OperationKind::StopCycle, OperationKind::Frame(0), OperationKind::Look(0), OperationKind::Show, moved(10, 20)]);
    assert_eq!(host.take_animation_ends(ContextId::Page).len(), 1, "the host-run animation of x ends, not completed");
    // Nothing moves it after: the animation is over.
    assert_eq!(tick(&mut host, 3).0, Vec::new());
}
