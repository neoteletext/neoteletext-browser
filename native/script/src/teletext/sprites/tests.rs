//! Teletext sprites by id at the host call (script-api.md sections 5.7,
//! 3.1, 3.9 and 10.1): what each call puts in the step's batch, where a
//! Local Object frame lies, the queries, host-run animation, and for each
//! bound that the refusal names it and nothing changed.
#![allow(clippy::arithmetic_side_effects, clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, reason = "tests")]

use neoteletext_core::packet::{ObjectKind, ObjectNumber, ObjectSource};
use neoteletext_rules::animate::{Operation, OperationKind};
use neoteletext_rules::table::Target;
use protocol::script::batch::FrameRef;
use protocol::script::{Batch, ContextFlags, ContextId, ContextOpen, Level, Renderer};

use super::limits::{DEFAULT_SPRITE_LAYER, KEEP_LAYER, MAX_OBJECT_FRAMES};
use crate::host::{Host, Input, InputPayload, Payload, Reply};
use crate::ops::{EventKind, Op};
use crate::random::SEED_BYTES;
use crate::teletext::limits::MAX_ID_BYTES;

const PAGE: i32 = 2;
/// A Passive Local Object of one character, as the page defines it.
const MARK: &str = r#"{"id":"mark","definition":{"type":"passive","triplets":[{"function":"g0Character","column":0,"code":42}]}}"#;

fn opening(context: ContextId) -> ContextOpen {
    ContextOpen {
        context,
        api: 1,
        renderer: Renderer::Teletext,
        level: Level::TwoFive,
        page: 0x101,
        subcode: 0,
        flags: ContextFlags::default(),
        tick_divisor: 1,
        language: "en".into(),
        channel_url: "https://example.test/chan/".into(),
        page_url: "https://example.test/chan/101.js".into(),
        script_url: "https://example.test/chan/101.js".into(),
        channel_title: "Example".into(),
        seed: [7; SEED_BYTES],
        epoch_seconds: 1_800_000_000,
        zone_minutes: 0,
        keys: Vec::new(),
        sounds: Vec::new(),
        sound_files: Vec::new(),
        source_bytes: 1,
    }
}

/// A host with the page context open on a teletext page, in a callback
/// at tick 0.
fn host() -> Host {
    let mut host = Host::new();
    host.open(opening(ContextId::Page), 1);
    host.begin_step(0);
    host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
    host
}

/// The step's batch, and the next step begun at `tick`.
fn step(host: &mut Host, tick: u64) -> Batch {
    host.end_callback();
    let batch = host.take_batch(1, &[]);
    host.begin_step(tick);
    host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
    batch
}

fn call(host: &mut Host, op: Op, ints: &[i32], document: &str) -> Reply {
    host.call(PAGE, op.number(), ints, Payload::Text(document.as_bytes()))
}

/// `sprite(id, sprite)`.
fn sprite(host: &mut Host, id: &str, sprite: &str) -> Reply {
    call(host, Op::TT_SPRITE, &[], &format!(r#"{{"id":"{id}","sprite":{sprite}}}"#))
}

/// One `nt.teletext.animation` operation.
fn animate(host: &mut Host, document: &str) -> Reply {
    call(host, Op::TT_ANIMATE, &[], document)
}

/// `bounds`, `overlaps` or `hits` as the host answers it.
fn query(host: &mut Host, kind: i32, document: &str) -> Reply {
    call(host, Op::TT_QUERY, &[kind], document)
}

fn object(number: u16, kind: OperationKind) -> Operation {
    Operation { target: Target::object(number), kind }
}

/// A public object as a sprite's frame: invoked as a Passive object.
fn public(number: u16) -> FrameRef {
    FrameRef { source: ObjectSource::Public, kind: ObjectKind::Passive, number: ObjectNumber(number) }
}

/// A sprite of `frames` public objects 0 to `frames` − 1 at `row` and
/// `column`, one cell, and `more` members.
fn of_public(frames: u16, row: i32, column: i32, more: &str) -> String {
    let list: Vec<String> = (0..frames).map(|number| format!(r#"{{"source":"public","objectNumber":{number}}}"#)).collect();
    format!(r#"{{"frames":[{}],"row":{row},"column":{column},"rows":1,"columns":1{more}}}"#, list.join(","))
}

#[track_caller]
fn refused(reply: &Reply, bound: &str) {
    assert!(matches!(reply, Reply::Range(text) if text.starts_with(&format!("{bound}: "))), "{bound}: {reply:?}");
}

#[track_caller]
fn type_refused(reply: &Reply) {
    assert!(matches!(reply, Reply::Type(_)), "{reply:?}");
}

/// Sections 5.4 and 5.7 and ANIM-7: a sprite's Local Object frame is
/// declared where the page's packets X/26 define it, and declared again
/// when the definition moves; a sprite made is the page's sprites whole;
/// a move, a hide and an order are one animation operation each, with
/// the sprites not declared again; a step that changes nothing carries
/// nothing; and an id given again replaces the sprite under its number.
#[test]
fn a_sprites_frames_and_changes_leave_as_the_receivers_record_and_operations() {
    let mut host = host();
    assert_eq!(call(&mut host, Op::TT_OBJECT_DEFINE, &[], MARK), Reply::Int(2));
    let made = sprite(&mut host, "ship", r#"{"frames":["mark",{"source":"public","objectNumber":3}],"row":5,"column":5,"rows":2,"columns":3}"#);
    assert_eq!(made, Reply::Int(1));
    let first = step(&mut host, 1);
    // No program: the Termination Marker is triplet 0 and the definition
    // triplet 1, which is its number (Table 28).
    let local = |number| FrameRef { source: ObjectSource::Local, kind: ObjectKind::Passive, number: ObjectNumber(number) };
    let declared = first.sprites.unwrap();
    assert_eq!(declared.len(), 1);
    let ship = &declared[0];
    assert_eq!(
        (ship.number, ship.row, ship.column, ship.height, ship.width, i32::from(ship.layer), ship.shown, ship.detectable),
        (1, 5, 5, 2, 3, DEFAULT_SPRITE_LAYER, true, false)
    );
    assert_eq!(ship.frames, vec![local(1), public(3)]);
    assert_eq!(first.animate, None);

    for operation in [
        r#"{"operation":"move","id":"ship","row":7,"column":8}"#,
        r#"{"operation":"move","id":"ship","row":6,"column":8}"#,
        r#"{"operation":"hide","id":"ship"}"#,
        r#"{"operation":"order","id":"ship","layer":2,"order":-3}"#,
    ] {
        assert_eq!(animate(&mut host, operation), Reply::Undefined, "{operation}");
    }
    let moved = step(&mut host, 2);
    assert_eq!(
        moved.animate,
        Some(vec![
            object(1, OperationKind::Hide),
            object(1, OperationKind::Move { relative: false, x: 8, y: 6 }),
            object(1, OperationKind::Order { layer: KEEP_LAYER, order: -3 }),
        ])
    );
    assert_eq!(moved.sprites, None);
    let still = step(&mut host, 3);
    assert_eq!((still.animate, still.sprites), (None, None), "a step that changes nothing carries nothing");
    assert_eq!(animate(&mut host, r#"{"operation":"order","id":"ship","layer":3,"order":-3}"#), Reply::Undefined);
    assert_eq!(animate(&mut host, r#"{"operation":"move","id":"ship","row":-24,"column":-39}"#), Reply::Undefined);
    assert_eq!(
        step(&mut host, 4).animate,
        Some(vec![object(1, OperationKind::Move { relative: false, x: -39, y: -24 }), object(1, OperationKind::Order { layer: 3, order: -3 })])
    );

    // A program before the Local Objects moves the definition to triplet
    // 2: the record is declared again with the frame where it now lies.
    let program = r#"[{"function":"setActivePosition","row":3,"column":4}]"#;
    assert_eq!(call(&mut host, Op::TT_ENHANCEMENT_PROGRAM, &[], program), Reply::Int(1));
    let renumbered = step(&mut host, 5);
    assert_eq!(renumbered.sprites.unwrap()[0].frames, vec![local(2), public(3)]);

    // The id given again replaces the sprite, under its number, as its
    // own attributes give it.
    assert_eq!(sprite(&mut host, "ship", &of_public(1, 1, 1, "")), Reply::Int(1));
    let replaced = step(&mut host, 6).sprites.unwrap();
    assert_eq!(
        replaced.iter().map(|one| (one.number, one.row, one.column, one.shown, one.frames.clone())).collect::<Vec<_>>(),
        vec![(1, 1, 1, true, vec![public(0)])]
    );
    // `set` changes what it names and declares the record again; a class
    // none has changes nothing.
    assert_eq!(call(&mut host, Op::TT_SET, &[], r#"{"target":"ship","changes":{"row":2,"class":"boat"}}"#), Reply::Int(1));
    assert_eq!(call(&mut host, Op::TT_SET, &[], r#"{"target":".none","changes":{"row":3}}"#), Reply::Int(0));
    assert_eq!(call(&mut host, Op::TT_SET, &[], r#"{"target":".boat","changes":{"column":4}}"#), Reply::Int(1));
    let set = step(&mut host, 7).sprites.unwrap();
    assert_eq!((set[0].row, set[0].column), (2, 4));
}

/// Section 5.7 and ANIM-6, ANIM-14: a frame, a cycle and its stop are the
/// operations 17, 18 and 19. A `SPRITES` record forgets every sprite's
/// animation state, so when a sprite is made or removed the page's
/// sprites are declared as they stand and each sprite's frame is sent
/// after, a cycle's the frame it has reached, which the host then runs
/// until it can start the receiver's cycle again in phase; stopped
/// meanwhile, the receiver has no cycle to stop and is given the frame.
#[test]
fn a_frame_and_a_cycle_are_the_receivers_and_are_sent_again_after_a_declaration() {
    let mut host = host();
    for id in ["a", "b", "c"] {
        assert!(matches!(sprite(&mut host, id, &of_public(4, 5, 5, "")), Reply::Int(_)));
    }
    let _ = step(&mut host, 1);
    assert_eq!(animate(&mut host, r#"{"operation":"frame","id":"a","frame":2}"#), Reply::Undefined);
    assert_eq!(animate(&mut host, r#"{"operation":"cycle","id":"b","first":0,"last":3,"periodTicks":10,"once":true}"#), Reply::Undefined);
    assert_eq!(animate(&mut host, r#"{"operation":"cycle","id":"c","first":1,"last":3,"periodTicks":5}"#), Reply::Undefined);
    assert_eq!(animate(&mut host, r#"{"operation":"move","id":"a","row":9,"column":9}"#), Reply::Undefined);
    let once = OperationKind::Cycle { first: 0, last: 3, period: 10, once: true };
    let repeating = OperationKind::Cycle { first: 1, last: 3, period: 5, once: false };
    assert_eq!(
        step(&mut host, 2).animate,
        Some(vec![object(1, OperationKind::Move { relative: false, x: 9, y: 9 }), object(1, OperationKind::Frame(2)), object(2, once), object(3, repeating)])
    );
    // The cycles began at tick 2. At tick 25 the once cycle shows frame
    // 2, and so does the repeating one. A fourth sprite is made: all are
    // declared, sprite 1 where it now is, and each frame follows.
    let _ = step(&mut host, 25);
    assert_eq!(sprite(&mut host, "d", &of_public(4, 5, 5, "")), Reply::Int(4));
    let declared = step(&mut host, 26);
    let sprites = declared.sprites.unwrap();
    assert_eq!(sprites.iter().map(|one| (one.number, one.row, one.column)).collect::<Vec<_>>(), vec![(1, 9, 9), (2, 5, 5), (3, 5, 5), (4, 5, 5)]);
    assert_eq!(declared.animate, Some(vec![object(1, OperationKind::Frame(2)), object(2, OperationKind::Frame(2)), object(3, OperationKind::Frame(2))]));
    // The host runs the repeating cycle, so a stop is its frame at the
    // tick; a frame of 0 needs no state.
    assert_eq!(animate(&mut host, r#"{"operation":"stopCycle","id":"c"}"#), Reply::Undefined);
    assert_eq!(animate(&mut host, r#"{"operation":"frame","id":"a","frame":0}"#), Reply::Undefined);
    assert_eq!(step(&mut host, 27).animate, Some(vec![object(1, OperationKind::Frame(0)), object(3, OperationKind::Frame(2))]));
    // The once cycle, begun at tick 2, has ended by tick 40: a removal
    // then declares sprite 2 at its last frame.
    let _ = step(&mut host, 40);
    assert_eq!(call(&mut host, Op::TT_REMOVE, &[], "d"), Reply::Int(1));
    let after = step(&mut host, 41);
    assert_eq!(after.sprites.map(|sprites| sprites.len()), Some(3));
    assert_eq!(after.animate.unwrap().first(), Some(&object(2, OperationKind::Frame(3))));
    // `reset` returns a sprite to its own attributes, and the record says
    // so.
    assert_eq!(animate(&mut host, r#"{"operation":"reset","id":"a"}"#), Reply::Undefined);
    let reset = step(&mut host, 42).sprites.unwrap();
    assert_eq!((reset[0].row, reset[0].column), (5, 5));
}

/// Section 10.1 rules 3 and 4: an operation on an id no sprite of the
/// context has is a `TypeError`; so is an operation a sprite does not
/// take, a member the schema does not have and a frame no Local Object
/// is; each bound is refused by name with the sprites as they were; and a
/// sprite and a control are named apart.
#[test]
fn an_unknown_id_and_a_value_out_of_range_change_nothing() {
    let mut host = host();
    assert_eq!(sprite(&mut host, "s", &of_public(2, 5, 5, "")), Reply::Int(1));
    let _ = step(&mut host, 1);
    for document in [
        r#"{"operation":"show","id":"nothing"}"#,
        r#"{"operation":"look","id":"s","look":"hover"}"#,
        r#"{"operation":"spin","id":"s"}"#,
        r#"{"operation":"show","id":"s","row":1}"#,
        r#"{"operation":"move","id":"s","row":1}"#,
    ] {
        type_refused(&animate(&mut host, document));
    }
    for (document, bound) in [
        (r#"{"operation":"move","id":"s","row":0,"column":40}"#, "MAX_SPRITE_COLUMN"),
        (r#"{"operation":"move","id":"s","row":2147483647,"column":0}"#, "MAX_SPRITE_ROW"),
        (r#"{"operation":"order","id":"s","layer":0,"order":0}"#, "LAST_LAYER"),
        (r#"{"operation":"order","id":"s","layer":2,"order":128}"#, "SPRITE_ORDER"),
        (r#"{"operation":"frame","id":"s","frame":2}"#, "MAX_OBJECT_FRAMES"),
        (r#"{"operation":"cycle","id":"s","first":0,"last":1,"periodTicks":0}"#, "MAX_CYCLE_PERIOD"),
        (
            &*format!(r#"{{"operation":"cycle","id":"s","first":0,"last":1,"periodTicks":{}}}"#, u32::from(super::limits::MAX_CYCLE_PERIOD) + 1),
            "MAX_CYCLE_PERIOD",
        ),
        (r#"{"operation":"cycle","id":"s","first":1,"last":0,"periodTicks":5}"#, "MAX_OBJECT_FRAMES"),
    ] {
        refused(&animate(&mut host, document), bound);
    }
    for (made, bound) in [
        (r#"{"frames":[],"row":1,"column":1,"rows":1,"columns":1}"#, "MAX_OBJECT_FRAMES"),
        (&*of_public(u16::try_from(MAX_OBJECT_FRAMES + 1).unwrap(), 1, 1, ""), "MAX_OBJECT_FRAMES"),
        (&*of_public(1, 25, 1, ""), "MAX_SPRITE_ROW"),
        (&*of_public(1, 1, -40, ""), "MAX_SPRITE_COLUMN"),
        (&*of_public(1, 1, 1, r#","layer":4"#), "LAST_LAYER"),
        (&*of_public(1, 1, 1, r#","order":-129"#), "SPRITE_ORDER"),
        (r#"{"frames":[{"source":"global","objectNumber":512}],"row":1,"column":1,"rows":1,"columns":1}"#, "OBJECT_NUMBER_BITS"),
        (r#"{"frames":[{"source":"public","objectNumber":0}],"row":1,"column":1,"rows":24,"columns":1}"#, "TELETEXT_ROWS"),
        (r#"{"frames":[{"source":"public","objectNumber":0}],"row":1,"column":1,"rows":1,"columns":41}"#, "COLUMNS"),
    ] {
        refused(&sprite(&mut host, "t", made), bound);
    }
    let long_class = format!(r#","class":"{}""#, "c".repeat(MAX_ID_BYTES + 1));
    refused(&sprite(&mut host, "t", &of_public(1, 1, 1, &long_class)), "MAX_ID_BYTES");
    for made in [
        r#"{"frames":["nothing"],"row":1,"column":1,"rows":1,"columns":1}"#,
        r#"{"frames":[{"source":"illegal","objectNumber":0}],"row":1,"column":1,"rows":1,"columns":1}"#,
        r#"{"frames":[{"source":"public","objectNumber":0}],"column":1,"rows":1,"columns":1}"#,
        r#"{"frames":[{"source":"public","objectNumber":0}],"row":1,"column":1,"rows":1,"columns":1,"kind":"passive"}"#,
        r#"{"frames":[{"source":"public","objectNumber":0}],"row":1,"column":1,"rows":1,"columns":1,"shown":1}"#,
    ] {
        type_refused(&sprite(&mut host, "t", made));
    }
    type_refused(&call(&mut host, Op::TT_SET, &[], r#"{"target":"nothing","changes":{"row":1}}"#));
    refused(&call(&mut host, Op::TT_SET, &[], r#"{"target":"s","changes":{"rows":0}}"#), "TELETEXT_ROWS");
    // A sprite and a control are named apart (section 3.9).
    assert!(matches!(call(&mut host, Op::TT_CONTROL, &[3, 0, 4, 0], r#"{"id":"door"}"#), Reply::Int(_)));
    type_refused(&sprite(&mut host, "door", &of_public(1, 1, 1, "")));
    type_refused(&call(&mut host, Op::TT_CONTROL, &[9, 0, 4, 0], r#"{"id":"s"}"#));
    let batch = step(&mut host, 2);
    assert_eq!((batch.animate, batch.sprites), (None, None), "nothing of the sprites changed");
}

/// Section 5.7: `bounds`, `overlaps` and `hits` in cells at this tick,
/// cut to rows 1 to 23 and columns 0 to 39, null while hidden; `hits`
/// topmost first by clause 13.2's order of object types, then layer,
/// order and number, sprites before controls, never the thing itself.
#[test]
fn the_queries_answer_in_cells_topmost_first() {
    let mut host = host();
    assert_eq!(call(&mut host, Op::TT_OBJECT_DEFINE, &[], MARK), Reply::Int(2));
    let adaptive = r#"{"id":"rock","definition":{"type":"adaptive","triplets":[{"function":"g0Character","column":0,"code":43}]}}"#;
    assert!(matches!(call(&mut host, Op::TT_OBJECT_DEFINE, &[], adaptive), Reply::Int(_)));
    let at = |frame: &str, row: i32, column: i32, rows: i32, columns: i32, more: &str| {
        format!(r#"{{"frames":["{frame}"],"row":{row},"column":{column},"rows":{rows},"columns":{columns}{more}}}"#)
    };
    assert_eq!(sprite(&mut host, "boat", &at("mark", 3, 2, 2, 3, "")), Reply::Int(1));
    // A Passive frame lies over an Adaptive one whatever the layers.
    assert_eq!(sprite(&mut host, "low", &at("mark", 4, 3, 2, 2, r#","layer":1,"class":"enemy""#)), Reply::Int(2));
    assert_eq!(sprite(&mut host, "high", &at("rock", 4, 3, 1, 1, r#","layer":3,"order":5,"class":"enemy""#)), Reply::Int(3));
    assert_eq!(sprite(&mut host, "far", &at("rock", 10, 10, 1, 1, r#","class":"enemy""#)), Reply::Int(4));
    assert!(matches!(call(&mut host, Op::TT_CONTROL, &[4, 0, 4, 0], r#"{"id":"door","class":"enemy"}"#), Reply::Int(_)));
    assert_eq!(query(&mut host, 0, r#"{"id":"boat"}"#), Reply::Text(r#"{"x":2,"y":3,"width":3,"height":2}"#.into()));
    assert_eq!(query(&mut host, 0, r#"{"id":"door"}"#), Reply::Text(r#"{"x":0,"y":4,"width":4,"height":1}"#.into()));
    assert_eq!(query(&mut host, 1, r#"{"id":"boat","other":"low"}"#), Reply::Text("true".into()));
    assert_eq!(query(&mut host, 1, r#"{"id":"boat","other":"far"}"#), Reply::Text("false".into()));
    assert_eq!(query(&mut host, 2, r#"{"id":"boat","target":".enemy"}"#), Reply::Text(r#"["low","high","door"]"#.into()));
    assert_eq!(query(&mut host, 2, r#"{"id":"low","target":".enemy"}"#), Reply::Text(r#"["high","door"]"#.into()));
    assert_eq!(query(&mut host, 2, r#"{"id":"boat","target":"far"}"#), Reply::Text("[]".into()));
    // Hidden, a sprite has no bounds and meets nothing.
    assert_eq!(animate(&mut host, r#"{"operation":"hide","id":"low"}"#), Reply::Undefined);
    assert_eq!(query(&mut host, 0, r#"{"id":"low"}"#), Reply::Text("null".into()));
    assert_eq!(query(&mut host, 2, r#"{"id":"boat","target":".enemy"}"#), Reply::Text(r#"["high","door"]"#.into()));
    // Cut to the cells a sprite may write.
    assert_eq!(animate(&mut host, r#"{"operation":"move","id":"boat","row":0,"column":38}"#), Reply::Undefined);
    assert_eq!(query(&mut host, 0, r#"{"id":"boat"}"#), Reply::Text(r#"{"x":38,"y":1,"width":2,"height":1}"#.into()));
    assert_eq!(animate(&mut host, r#"{"operation":"move","id":"boat","row":-24,"column":0}"#), Reply::Undefined);
    assert_eq!(query(&mut host, 0, r#"{"id":"boat"}"#), Reply::Text("null".into()));
    type_refused(&query(&mut host, 0, r#"{"id":"nothing"}"#));
    type_refused(&query(&mut host, 1, r#"{"id":"boat","other":"nothing"}"#));
    type_refused(&query(&mut host, 3, r#"{"id":"boat"}"#));
}

/// Sections 3.9 and 5.7: `animate` sends the receiver a sprite's moves
/// and frames each tick with no script running, from its own row,
/// column and frame to the keyframe's; `bounds` follows it; the end is
/// told once; and a script that writes a property the animation runs
/// ends the animation, not completed (one writer a property).
#[test]
fn a_host_run_animation_moves_a_sprite_each_tick_with_no_script() {
    let mut host = host();
    assert_eq!(sprite(&mut host, "s", &of_public(4, 1, 0, "")), Reply::Int(1));
    let _ = step(&mut host, 1);
    let started = call(&mut host, Op::TT_ANIMATION_START, &[], r#"{"id":"s","keyframes":[{"column":6,"frame":3}],"timing":{"duration":100}}"#);
    assert!(matches!(started, Reply::Int(_)), "{started:?}");
    host.end_callback();
    let first = host.take_batch(1, &[]);
    assert_eq!(first.sprites, None);
    // Each tick after, with no callback: the step's animations, then its
    // batch.
    let mut seen = Vec::new();
    for at in 2..=7 {
        host.begin_step(at);
        host.animations_run();
        let batch = host.take_batch(1, &[]);
        seen.push(batch.animate.unwrap_or_default().into_iter().map(|Operation { kind, .. }| kind).collect::<Vec<_>>());
        assert_eq!(host.take_animation_ends(ContextId::Page).is_empty(), at < 7, "tick {at}");
        if at == 4 {
            host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
            assert_eq!(query(&mut host, 0, r#"{"id":"s"}"#), Reply::Text(r#"{"x":3,"y":1,"width":1,"height":1}"#.into()), "bounds follow the animation");
            host.end_callback();
        }
    }
    let moved = |column| OperationKind::Move { relative: false, x: column, y: 1 };
    assert_eq!(
        seen.iter().flatten().filter(|kind| matches!(kind, OperationKind::Move { .. })).copied().collect::<Vec<_>>(),
        [1, 2, 3, 4, 5, 6].map(moved).to_vec()
    );
    // The frame steps as the column does, each rounded to the nearest,
    // and ends at the keyframe's.
    assert_eq!(
        seen.iter().flatten().filter(|kind| matches!(kind, OperationKind::Frame(_))).copied().collect::<Vec<_>>(),
        [1, 2, 3].map(OperationKind::Frame).to_vec(),
        "{seen:?}"
    );

    // A script's own write of the row ends an animation of the row.
    host.begin_step(8);
    host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
    let started = call(&mut host, Op::TT_ANIMATION_START, &[], r#"{"id":"s","keyframes":[{"row":20}],"timing":{"duration":1000}}"#);
    assert!(matches!(started, Reply::Int(_)), "{started:?}");
    assert_eq!(call(&mut host, Op::TT_SET, &[], r#"{"target":"s","changes":{"row":5}}"#), Reply::Int(1));
    host.end_callback();
    host.animations_run();
    let _ = host.take_batch(1, &[]);
    let ends = host.take_animation_ends(ContextId::Page);
    assert_eq!(ends.len(), 1, "{ends:?}");
    // An animation of a sprite of no such id is a TypeError; a frame past
    // the sprite's last is a RangeError.
    host.begin_step(9);
    host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
    type_refused(&call(&mut host, Op::TT_ANIMATION_START, &[], r#"{"id":"nothing","keyframes":[{"row":2}],"timing":{"duration":100}}"#));
    refused(&call(&mut host, Op::TT_ANIMATION_START, &[], r#"{"id":"s","keyframes":[{"frame":4}],"timing":{"duration":100}}"#), "MAX_OBJECT_FRAMES");
}

/// The channel context's number at the host call.
const CHANNEL: i32 = 1;

/// The tick the test's cycles start at: their operations are applied at
/// tick 0, and a cycle starts at the tick after (ANIM-14).
const CYCLE_START: u32 = 1;

/// ANIM-14's frame of a cycle of frames 0 and 1, `period` ticks a frame,
/// started at [`CYCLE_START`], with the engine's own reckoning.
fn cycle_frame(period: u16, tick: u32) -> u16 {
    neoteletext_rules::animate::Cycle { first: 0, last: 1, period, once: false, start: CYCLE_START }.frame_at(tick).0
}

/// A `SPRITES` record makes the receiver forget every sprite's animation
/// state (ANIM-6), but removing one sprite leaves the others' cycles
/// running as they were started (section 5.7; ANIM-14; the decision
/// amending DEC-7380 item 8, TODO-8001): the channel context's beacon,
/// cycled every 60 ticks, and the page's gull, every 15, keep their phase
/// while the page removes two of its moving kites. The receiver here is
/// the engine's own animation state, given each step's batch at the
/// step's tick as the decoder gives it, and the host is stepped only at
/// the page's ticks, every other one, and the ticks the host asks to be
/// stepped at. On every tick each sprite shows ANIM-14's frame for the
/// cycle as the script started it, except that on the last tick of a
/// round, where the host may start the receiver's cycle again in phase,
/// the operation shows the first frame a tick early (ANIM-14: the frame
/// is `first` from the operation's own tick). On fd58d3c7 the host sent
/// each repeating cycle again from its first frame after the record, so
/// the beacon started again at each removal.
#[test]
fn removing_a_sprite_leaves_every_other_cycle_in_phase() {
    const BEACON_PERIOD: u16 = 60;
    const GULL_PERIOD: u16 = 15;
    const PAGE_TICKS: u64 = 2;
    const REMOVALS: [(u64, &str); 2] = [(100, "kite-0"), (230, "kite-1")];
    const LAST_TICK: u64 = 400;
    const KITE_ROW: i32 = 10;
    let mut host = Host::new();
    host.open(opening(ContextId::Channel), 1);
    host.open(opening(ContextId::Page), 1);
    host.begin_step(0);
    let page = 0x101;
    let shown = Input {
        kind: EventKind::PAGE_SHOW,
        ints: [page, 0, i32::from(Renderer::Teletext.code()), 0],
        payload: InputPayload::Text("https://example.test/chan/101".into()),
    };
    assert!(host.take_in(ContextId::Channel, &shown));
    host.begin_callback(ContextId::Channel, Some(EventKind::PAGE_SHOW), page);
    let channel = |host: &mut Host, op: Op, document: &str| host.call(CHANNEL, op.number(), &[], Payload::Text(document.as_bytes()));
    let cycle = |id: &str, period: u16| format!(r#"{{"operation":"cycle","id":"{id}","first":0,"last":1,"periodTicks":{period}}}"#);
    let made = |reply: Reply| match reply {
        Reply::Int(handle) => u16::try_from(handle).unwrap(),
        other => panic!("{other:?}"),
    };
    let beacon = made(channel(&mut host, Op::TT_SPRITE, &format!(r#"{{"id":"beacon","sprite":{}}}"#, of_public(2, 12, 39, r#","layer":3"#))));
    assert_eq!(channel(&mut host, Op::TT_ANIMATE, &cycle("beacon", BEACON_PERIOD)), Reply::Undefined);
    host.end_callback();
    host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
    let gull = made(sprite(&mut host, "gull", &of_public(2, 5, 5, "")));
    assert_eq!(animate(&mut host, &cycle("gull", GULL_PERIOD)), Reply::Undefined);
    let mut kites: Vec<String> = Vec::new();
    for index in 0..3 {
        let id = format!("kite-{index}");
        made(sprite(&mut host, &id, &of_public(1, KITE_ROW, 30 - index * 5, "")));
        kites.push(id);
    }
    host.end_callback();

    let mut states: std::collections::BTreeMap<u16, neoteletext_rules::animate::AnimationState> = std::collections::BTreeMap::new();
    let mut declared_at = Vec::new();
    let mut tick = 0_u64;
    let mut batch = host.take_batch(0, &[]);
    for shown in 0..=LAST_TICK {
        let receiver_tick = u32::try_from(shown).unwrap();
        if shown == tick {
            // The decoder's order: the record, then the operations.
            if batch.sprites.is_some() {
                states.clear();
                declared_at.push(shown);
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
                "the {name} shows frame {frame} at tick {shown}, where its cycle shows {expected}; the sprites were declared at ticks {declared_at:?}"
            );
        }
        if shown == tick {
            let page_tick = (tick / PAGE_TICKS + 1) * PAGE_TICKS;
            let due = [host.next_due(ContextId::Channel), host.next_due(ContextId::Page)].into_iter().flatten().filter(|due| *due > tick).min();
            tick = due.map_or(page_tick, |due| due.min(page_tick));
            host.begin_step(tick);
            if tick.is_multiple_of(PAGE_TICKS) {
                host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
                if let Some(&(_, id)) = REMOVALS.iter().find(|(at, _)| *at == tick) {
                    assert_eq!(call(&mut host, Op::TT_REMOVE, &[], id), Reply::Int(1));
                    kites.retain(|kite| kite != id);
                }
                // Each kite bobs a column each way, an operation a step.
                let sway = i32::from(tick.is_multiple_of(PAGE_TICKS * 2));
                for (index, id) in (0_i32..).zip(&kites) {
                    let moved = format!(r#"{{"operation":"move","id":"{id}","row":{KITE_ROW},"column":{}}}"#, 30 - index * 5 + sway);
                    assert_eq!(animate(&mut host, &moved), Reply::Undefined);
                }
                host.end_callback();
            }
            batch = host.take_batch(u32::try_from(tick).unwrap(), &[]);
        }
    }
    let expected: Vec<u64> = core::iter::once(0).chain(REMOVALS.iter().map(|(at, _)| *at)).collect();
    assert_eq!(declared_at, expected, "the sprites declared first, then at each removal and only there");
}
