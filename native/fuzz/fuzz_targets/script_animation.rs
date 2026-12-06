//! Host-run animation and the ANIMATE record for each renderer
//! (script-api.md section 11.4, target 34; sections 3.9, 5.7, 6.10 and
//! 7.11; AN ANIM-6 and ANIM-14): arbitrary ANIMATE operations, teletext
//! `move`s and host-run animations (keyframes, timings, cancels) on
//! things made, changed, removed and made again, interleaved with steps
//! that run the animations with no script. Nothing panics; every batch is
//! a message the link takes; every operation sent is within the record's
//! ranges; each animation's end is told once at most; and on a teletext
//! page no operation is sent for a sprite the record no longer declares.
#![no_main]

use std::collections::BTreeSet;

use libfuzzer_sys::fuzz_target;
use neoteletext_rules::table::TargetKind;
use neoteletext_script::host::{Host, Payload, Reply};
use neoteletext_script::ops::{EventKind, Op};
use protocol::script::{ContextFlags, ContextId, ContextOpen, FromScriptHost, Level, Renderer, write_to_decoder};

/// The page context's number in a host call.
const PAGE: i32 = 2;
/// The most commands one input gives.
const MAX_COMMANDS: usize = 256;
/// The ids the things are given: few, so that the same thing is met
/// again, removed and made again.
const IDS: [&str; 4] = ["a", "b", "c", "d"];
/// Whole numbers at the edges of the record's ranges: rows, columns,
/// layers, orders, frames, periods and coordinates.
const EDGES: [i64; 16] = [0, 1, -1, 2, 3, 15, 16, 23, 24, -24, 39, 40, 127, 128, 3600, 3601];
/// Durations in milliseconds: none, a tick, a second, past every bound.
const DURATIONS: [&str; 6] = ["0", "16.7", "100", "1000", "-1", "1e300"];

/// Reads the input a piece at a time; past its end every read is zero.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn byte(&mut self) -> u8 {
        let Some((first, rest)) = self.0.split_first() else { return 0 };
        self.0 = rest;
        *first
    }

    fn edge(&mut self) -> i64 {
        EDGES[usize::from(self.byte()) % EDGES.len()]
    }

    fn id(&mut self) -> &'static str {
        IDS[usize::from(self.byte()) % IDS.len()]
    }
}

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
        source_bytes: 10,
    }
}

/// A thing of `renderer` named `id`, as the operation that makes it and
/// its document.
fn making(renderer: Renderer, id: &str, input: &mut Bytes<'_>) -> (Op, Vec<i32>, String) {
    match renderer {
        Renderer::Teletext => {
            let frames = 1 + usize::from(input.byte() % 4);
            let list: Vec<String> = (0..frames).map(|number| format!(r#"{{"source":"public","objectNumber":{number}}}"#)).collect();
            let document = format!(
                r#"{{"id":"{id}","sprite":{{"frames":[{}],"row":{},"column":{},"rows":1,"columns":2}}}}"#,
                list.join(","),
                input.edge(),
                input.edge()
            );
            (Op::TT_SPRITE, Vec::new(), document)
        }
        Renderer::Regis => {
            let document = format!(r#"{{"id":"{id}","drawing":{{"x":{},"y":{},"contents":{{"regisText":"P[10,10]V[50,50]"}}}}}}"#, input.edge(), input.edge());
            (Op::RG_DRAWING, Vec::new(), document)
        }
        Renderer::Naplps => {
            let document = format!(r#"{{"id":"{id}","object":{{"frames":["dot","dot"],"x":0.25,"y":0.25,"width":0.125,"height":0.0625}}}}"#);
            (Op::NP_OBJECT, vec![1], document)
        }
    }
}

/// An ANIMATE operation of `renderer` on `id`, of the record's kinds
/// with values at the ranges' edges.
fn operating(renderer: Renderer, id: &str, input: &mut Bytes<'_>) -> (Op, String) {
    let op = match renderer {
        Renderer::Teletext => Op::TT_ANIMATE,
        Renderer::Regis => Op::RG_ANIMATE,
        Renderer::Naplps => Op::NP_ANIMATE,
    };
    let (row, column) = (input.edge(), input.edge());
    let document = match input.byte() % 9 {
        0 => format!(r#"{{"operation":"show","id":"{id}"}}"#),
        1 => format!(r#"{{"operation":"hide","id":"{id}"}}"#),
        2 if renderer == Renderer::Teletext => format!(r#"{{"operation":"move","id":"{id}","row":{row},"column":{column}}}"#),
        2 => format!(r#"{{"operation":"move","id":"{id}","x":{row},"y":{column}}}"#),
        3 => format!(r#"{{"operation":"order","id":"{id}","layer":{row},"order":{column}}}"#),
        4 => format!(r#"{{"operation":"frame","id":"{id}","frame":{row}}}"#),
        5 => format!(r#"{{"operation":"cycle","id":"{id}","first":0,"last":{row},"periodTicks":{column},"once":{}}}"#, input.byte() & 1 == 0),
        6 => format!(r#"{{"operation":"stopCycle","id":"{id}"}}"#),
        7 => format!(r#"{{"operation":"look","id":"{id}","look":"hover"}}"#),
        _ => format!(r#"{{"operation":"reset","id":"{id}"}}"#),
    };
    (op, document)
}

/// A host-run animation of `renderer` on `id`.
fn animation(renderer: Renderer, id: &str, input: &mut Bytes<'_>) -> (Op, String) {
    let (a, b) = (input.edge(), input.edge());
    let keyframes = match (renderer, input.byte() % 3) {
        (Renderer::Teletext, 0) => format!(r#"[{{"row":{a}}},{{"column":{b}}}]"#),
        (Renderer::Teletext, 1) => format!(r#"[{{"shown":false,"frame":{a}}}]"#),
        (Renderer::Naplps, 0) => r#"[{"x":0.5}]"#.to_owned(),
        (_, 0 | 1) => format!(r#"[{{"x":{a},"y":{b}}}]"#),
        (_, _) => format!(r#"[{{"shown":true}},{{"frame":{a},"easing":"steps(2)"}}]"#),
    };
    let duration = DURATIONS[usize::from(input.byte()) % DURATIONS.len()];
    let iterations = if input.byte() & 1 == 0 { "1" } else { "3" };
    let op = match renderer {
        Renderer::Teletext => Op::TT_ANIMATION_START,
        Renderer::Regis => Op::RG_ANIMATION_START,
        Renderer::Naplps => Op::NP_ANIMATION_START,
    };
    (op, format!(r#"{{"id":"{id}","keyframes":{keyframes},"timing":{{"duration":{duration},"iterations":{iterations}}}}}"#))
}

/// The operation that removes `id`.
const fn removing(renderer: Renderer) -> Op {
    match renderer {
        Renderer::Teletext => Op::TT_REMOVE,
        Renderer::Regis => Op::RG_REMOVE,
        Renderer::Naplps => Op::NP_REMOVE,
    }
}

fn call(host: &mut Host, op: Op, ints: &[i32], document: &str) -> Reply {
    host.call(PAGE, op.number(), ints, Payload::Text(document.as_bytes()))
}

fuzz_target!(|data: &[u8]| {
    let mut input = Bytes(data);
    let renderer = match input.byte() % 3 {
        0 => Renderer::Teletext,
        1 => Renderer::Regis,
        _ => Renderer::Naplps,
    };
    let mut host = Host::new();
    host.open(opening(renderer), 100);
    let mut tick = 0_u64;
    host.begin_step(tick, true);
    host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
    if renderer == Renderer::Naplps {
        let _ = call(&mut host, Op::NP_DEFINE_MACRO, &[], r#"{"id":"dot","instructions":[{"op":"point","to":[[0,0]]}]}"#);
    }
    let mut started: Vec<i32> = Vec::new();
    let mut ended: BTreeSet<i32> = BTreeSet::new();
    let mut declared: BTreeSet<u16> = BTreeSet::new();
    for _ in 0..MAX_COMMANDS {
        if input.0.is_empty() {
            break;
        }
        match input.byte() % 8 {
            0 => {
                let id = input.id();
                let (op, ints, document) = making(renderer, id, &mut input);
                let _ = call(&mut host, op, &ints, &document);
            }
            1 | 2 => {
                let id = input.id();
                let (op, document) = operating(renderer, id, &mut input);
                let _ = call(&mut host, op, &[], &document);
            }
            3 => {
                let id = input.id();
                let (op, document) = animation(renderer, id, &mut input);
                if let Reply::Int(animation) = call(&mut host, op, &[], &document) {
                    started.push(animation);
                }
            }
            4 => {
                let id = input.id();
                let _ = call(&mut host, removing(renderer), &[], id);
            }
            5 => {
                if let Some(animation) = started.get(usize::from(input.byte()) % started.len().max(1)) {
                    let _ = host.call(PAGE, Op::ANIMATION_CANCEL.number(), &[*animation], Payload::None);
                }
            }
            _ => {
                // A step: the script's callback ends, the batch goes, and
                // ticks with no script run the animations alone.
                host.end_callback();
                for _ in 0..=input.byte() % 4 {
                    let batch = host.take_batch(1, &[]);
                    if let Some(sprites) = &batch.sprites {
                        declared = sprites.iter().map(|sprite| sprite.number).collect();
                    }
                    for operation in batch.animate.iter().flatten() {
                        assert!(operation.check().is_ok(), "an operation outside the record's ranges: {operation:?}");
                        if renderer == Renderer::Teletext && operation.target.kind == TargetKind::Object {
                            assert!(declared.contains(&operation.target.number), "an operation for a sprite not declared: {operation:?}");
                        }
                    }
                    let mut written = Vec::new();
                    if let Err(error) = write_to_decoder(&mut written, &FromScriptHost::Batch(Box::new(batch.clone()))) {
                        panic!("the batch is not a message the link takes: {error:?}\n{batch:#?}");
                    }
                    for (animation, _) in host.take_animation_ends(ContextId::Page) {
                        assert!(ended.insert(animation), "the end of animation {animation} was told twice");
                    }
                    tick += 1 + u64::from(input.byte() % 8);
                    host.begin_step(tick, true);
                    host.animations_run();
                }
                host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
            }
        }
    }
});
