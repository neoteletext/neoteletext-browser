//! Where a context's start goes (rdm TODO-7386): a measurement, which
//! prints its numbers and asserts nothing. Run by hand, in a release
//! build and in a debug build, on a machine with processors to spare:
//!   cargo test --release -p neoteletext-script --test start -- --ignored --nocapture
mod common;

use std::time::Duration;

use common::{container, opening, timed};
use neoteletext_script::limits::RUNAWAY_TIME_LIMIT;
use neoteletext_script::ops::{Parts, prelude_of};
use protocol::script::ContextId;

/// The parts of the prelude as the crate's sources hold them.
const PARTS: &[(&str, &str)] = &[
    ("core", include_str!("../src/prelude.js")),
    ("NAPLPS", include_str!("../src/host/naplps/prelude.js")),
    ("bitmap", include_str!("../src/teletext/bitmap.js")),
    ("teletext", include_str!("../src/teletext.js")),
    ("sprites", include_str!("../src/teletext_sprites.js")),
    ("ReGIS", include_str!("../src/regis.js")),
    ("components", include_str!("../src/ui.js")),
    ("streams polyfill", include_str!("../src/web/streams/ponyfill.js")),
    ("web: encoding, URL", include_str!("../src/web/encoding_url.js")),
    ("web: streams", include_str!("../src/web/streams.js")),
    ("web: fetch", include_str!("../src/web/fetch.js")),
    ("web: sockets", include_str!("../src/web/sockets.js")),
];
/// The runs each figure is the least of.
const RUNS: usize = 7;

/// The least time, of several runs, that opening a page context with
/// `source` and the parts named takes, less the thread's waits for a
/// processor.
fn opening_takes(source: &str, parts: Parts) -> Duration {
    (0..RUNS)
        .map(|_| {
            let mut container = container();
            let mut open = opening(ContextId::Page);
            open.source_bytes = u32::try_from(source.len()).unwrap();
            // Its bytecode first, as the engine keeps it.
            common::engine().prelude(parts).unwrap();
            timed(|| container.open_with_parts(open, source.as_bytes(), parts).unwrap()).1.running
        })
        .min()
        .unwrap()
}

/// The least time, of several runs, that opening a page context with an
/// empty script and the parts named takes beside an open channel context,
/// which took the container's snapshot: the prelude's bytecode is run.
fn beside_a_channel_takes(parts: Parts) -> Duration {
    (0..RUNS)
        .map(|_| {
            let mut container = container();
            container.open(opening(ContextId::Channel), b";").unwrap();
            let mut open = opening(ContextId::Page);
            open.source_bytes = 1;
            common::engine().prelude(parts).unwrap();
            timed(|| container.open_with_parts(open, b";", parts).unwrap()).1.running
        })
        .min()
        .unwrap()
}

/// TODO-7704 steps 2 and 3: a container's first context from the snapshot
/// against one that runs the prelude, and what leaving the web's parts out
/// of a context without `network: true` would save the contexts that run
/// it, the page contexts opened beside a channel context.
#[test]
#[ignore = "a measurement that prints its numbers and asserts nothing; run by hand on a quiet machine"]
fn what_the_snapshot_and_the_web_parts_cost_a_start() {
    let (made, opened): (Vec<Duration>, Vec<Duration>) = (0..RUNS)
        .map(|_| {
            let (mut container, made) = timed(container);
            let mut open = opening(ContextId::Page);
            open.source_bytes = 1;
            (made.running, timed(|| container.open(open, b";").unwrap()).1.running)
        })
        .unzip();
    println!(
        "a container is made in {:?} with the snapshot restored, and its first context opens from it in {:?}",
        made.iter().min().unwrap(),
        opened.iter().min().unwrap()
    );
    let all = beside_a_channel_takes(Parts::ALL);
    let without_web = beside_a_channel_takes(Parts::LOCAL);
    println!(
        "a page context beside a channel context runs the prelude: {all:?} with every part, {without_web:?} without the network's: {:?} saved",
        all.saturating_sub(without_web)
    );
}

#[test]
#[ignore = "a measurement that prints its numbers and asserts nothing; run by hand on a quiet machine"]
fn where_a_contexts_start_goes() {
    // An engine of its own: the tests' shared one holds the bytecode already.
    let (engine, took) = timed(|| neoteletext_script::Engine::new().unwrap());
    println!("the engine compiled in {:?}", took.running);
    // Once for the engine, and no part of any context's start.
    let (bytecode, took) = timed(|| engine.prelude(Parts::ALL).unwrap());
    println!("compiling the prelude once takes {:?} ({} bytes of source, {} of bytecode)", took.running, prelude_of(Parts::ALL).len(), bytecode.len());
    println!("a container starts in {:?}", container().costs().container);
    let core = opening_takes(";", Parts::CORE);
    println!("a context with an empty script and the shared core alone opens in {core:?} ({} bytes of prelude)", prelude_of(Parts::CORE).len());
    for (name, parts) in [
        ("teletext, bitmap, sprites", Parts { teletext: true, ..Parts::CORE }),
        ("ReGIS", Parts { regis: true, ..Parts::CORE }),
        ("NAPLPS", Parts { naplps: true, ..Parts::CORE }),
        ("web without the network", Parts { web: true, ..Parts::CORE }),
        ("web with the network", Parts { web: true, network: true, ..Parts::CORE }),
    ] {
        let with = opening_takes(";", parts);
        println!("  {name:28} adds {:>12.3?} ({} bytes)", with.saturating_sub(core), prelude_of(parts).len() - prelude_of(Parts::CORE).len());
    }
    let all = opening_takes(";", Parts::ALL);
    println!(
        "with every part, as the browser opens it, it opens in {all:?}: {:.1}% of the runaway bound",
        all.as_secs_f64() * 100.0 / RUNAWAY_TIME_LIMIT.as_secs_f64()
    );
    // What compiling alone costs: each source held in a function that is
    // never called, as the script of a context with the core alone.
    for (name, part) in PARTS {
        let took = opening_takes(&format!("function never() {{\n{part}\n}}"), Parts::CORE).saturating_sub(core);
        println!("  compiling {name:20} {:>7} bytes {took:>12.3?}", part.len());
    }
}
