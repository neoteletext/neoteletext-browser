//! The developer console's Source tab as a decoder builds it (REQ-8161,
//! `view-source-security.md` finding V1): a channel's bytes fed to an
//! engine, then the source of every page they gave, with the viewer's
//! reveal off and on, each within its bounds.
#![no_main]

use std::cell::RefCell;

use decoder::Engine;
use decoder::view_source::SourceWriter;
use libfuzzer_sys::fuzz_target;
use protocol::decoder::View;
use protocol::source::{MAX_SOURCE_BYTES, MAX_SOURCE_LINE, MAX_SOURCE_LINES, MAX_SOURCE_LINES_PER_MESSAGE};

thread_local! {
    // One engine for the whole run, never dropped, as the `engine` target
    // keeps one: the store and sound arena it leaks are one per process by
    // design, and stay reachable for the leak detector.
    static ENGINE: &'static RefCell<Engine> = Box::leak(Box::new(RefCell::new(Engine::new())));
}

fuzz_target!(init: { ENGINE.with(|_| ()); }, |data: &[u8]| {
    ENGINE.with(|engine| check(&mut engine.borrow_mut(), data));
});

fn check(engine: &mut Engine, data: &[u8]) {
    let mut arrived = engine.feed(data);
    arrived.extend(engine.finish());
    for (page, _) in arrived {
        for reveal in [false, true] {
            engine.set_view(View { page, reveal, ..View::default() });
            let mut source = SourceWriter::new();
            core::hint::black_box(engine.page_source(page, &mut source));
            let parts = source.into_parts(1);
            let lines: Vec<_> = parts.iter().flat_map(|part| &part.lines).collect();
            assert!(lines.len() <= MAX_SOURCE_LINES);
            assert!(lines.iter().all(|line| line.text.len() <= MAX_SOURCE_LINE));
            assert!(lines.iter().map(|line| line.text.len()).sum::<usize>() <= MAX_SOURCE_BYTES);
            assert!(parts.iter().all(|part| part.lines.len() <= MAX_SOURCE_LINES_PER_MESSAGE));
            assert_eq!(parts.iter().filter(|part| part.last).count(), 1);
        }
    }
}
