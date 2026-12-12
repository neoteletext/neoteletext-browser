//! The security review's hostile scripts (`tests/hostile/`), every one
//! held to its bound under the limits the browser's script host runs
//! with (script-api.md section 3.2 rule 5 and section 10.1; rdm TODO-7267
//! and its findings TODO-7270, TODO-7271, TODO-7272, TODO-7275 and
//! TODO-7279). The measurements the review made of the spike are beside
//! each: a script that ran 3.03 s under a 50 ms limit there must be
//! stopped within the limit and [`TIME_CHECK_MARGIN`] here.
//!
//! Times are taken on the wall clock less the time the test's thread
//! waited for a processor, since a limit cannot be held through that.
mod common;

use std::time::Duration;

use common::{Opens as _, Took, all_lines, limited, lines, opening, tick, timed, view};
use neoteletext_script::limits::{
    CALLBACK_TIME_LIMIT, INTERRUPT_MARGIN, INTERRUPT_TIME_LIMIT, RUNAWAY_TIME_LIMIT, SOUND_COMMAND_BUDGET, TICKS_PER_SECOND, TIME_CHECK_MARGIN,
    WASM_MEMORY_BYTES,
};
use neoteletext_script::{Container, LinkError};
use protocol::script::batch::SoundOperation;
use protocol::script::{Batch, ContextId, FailReason};

macro_rules! hostile {
    ($name:literal) => {
        include_str!(concat!("hostile/", $name, ".js"))
    };
}

/// Opens `source` as a page's script, timing it.
fn open(source: &str) -> (Container, Result<(), LinkError>, Took) {
    let mut container = limited();
    let (opened, took) = timed(|| container.open_with(opening(ContextId::Page), source.as_bytes()));
    (container, opened, took)
}

/// How often a script that should open is tried again when this machine
/// had no processor for it.
const STARVED_TRIES: usize = 5;

/// Opens a script whose top level ends at once. The runaway bound is on the
/// wall clock, and on a machine with no processor free the prelude alone
/// can wait past it (most of all in a build that is not optimised): when
/// the opening was stopped for time and the thread's own measure shows it
/// spent a good part of the limit waiting for a processor, it is tried
/// again, since nothing of the script was at fault.
#[track_caller]
fn opened(name: &str, source: &str) -> Container {
    for _ in 0..STARVED_TRIES {
        let (container, opened, took) = open(source);
        match opened {
            Ok(()) => return container,
            Err(LinkError::Stopped(FailReason::Time, _)) if took.wall.saturating_sub(took.running) > RUNAWAY_TIME_LIMIT / 10 => {}
            Err(error) => panic!("{name} did not open: {error}"),
        }
    }
    panic!("{name} did not open in {STARVED_TRIES} tries: this machine has no processor free for it");
}

/// Asserts a run was stopped by its time limit: no sooner than `limit`
/// on the wall clock, and no later than the margin past it once its
/// waits for a processor are left out.
#[track_caller]
fn assert_within(took: Took, limit: Duration, what: &str) {
    assert!(took.wall >= limit, "{what} was stopped after {:?}, before its limit of {limit:?}", took.wall);
    assert!(took.running <= limit + TIME_CHECK_MARGIN, "{what} ran {:?} under a limit of {limit:?}: more than {TIME_CHECK_MARGIN:?} past it", took.running);
}

/// Asserts a run was interrupted by QuickJS: no sooner than
/// [`INTERRUPT_TIME_LIMIT`] on the wall clock, and, its waits for a
/// processor left out, within [`INTERRUPT_MARGIN`] past it, the time the
/// runaway bound leaves for the script to unwind. QuickJS notices the
/// interrupt within microseconds; what an abandoned callback leaves is
/// freed after, which for `promises.js`'s chain of 400 ms of promises
/// was measured at 37 ms (debug build, 13 December 2026).
#[track_caller]
fn assert_interrupted_within(took: Took, what: &str) {
    assert!(took.wall >= INTERRUPT_TIME_LIMIT, "{what} was interrupted after {:?}, before its limit of {INTERRUPT_TIME_LIMIT:?}", took.wall);
    assert!(
        took.running <= INTERRUPT_TIME_LIMIT + INTERRUPT_MARGIN,
        "{what} ran {:?} under an interrupt limit of {INTERRUPT_TIME_LIMIT:?}: more than {INTERRUPT_MARGIN:?} past it",
        took.running
    );
}

/// Asserts the container is stopped for good for `reason`: its state says
/// so, and it is never entered again.
#[track_caller]
fn assert_stopped_for_good(container: &mut Container, reason: FailReason) {
    assert_eq!(container.stop_reason(), Some(reason));
    let callbacks = container.costs().callbacks;
    assert!(matches!(container.step(&tick(900, 900)), Err(LinkError::Stopped(stopped, _)) if stopped == reason));
    assert!(
        matches!(container.open_with(opening(ContextId::Channel), b"nt.log('ran after the stop')"), Err(LinkError::Stopped(stopped, _)) if stopped == reason)
    );
    assert_eq!(container.costs().callbacks, callbacks, "a stopped container was entered again");
}

/// The start of the line the page's log has for an entry QuickJS
/// interrupted.
const INTERRUPTED: &str = "INTERRUPT_TIME_LIMIT:";

/// Asserts the container still runs scripts: a channel script opened in it
/// logs at its top level.
#[track_caller]
fn assert_goes_on(container: &mut Container, name: &str) {
    assert_eq!(container.stop_reason(), None, "{name}");
    container.open_with(opening(ContextId::Channel), b"nt.log('the channel script ran')").unwrap_or_else(|error| panic!("{name}: {error}"));
    let batch = container.step(&tick(900, 900)).unwrap_or_else(|error| panic!("{name}: {error}"));
    assert!(lines(&batch).iter().any(|line| line == "the channel script ran"), "{name}: {:?}", lines(&batch));
}

/// Runs a script whose top level never ends: QuickJS interrupts it at the
/// interrupt bound, its opening ends as a top level that threw, the log
/// says so, and the container goes on (REQ-7744 item 3).
#[track_caller]
fn interrupted_at_its_top_level(name: &str, source: &str) {
    let (mut container, opened, took) = open(source);
    opened.unwrap_or_else(|error| panic!("{name} was not interrupted but stopped: {error}"));
    assert_interrupted_within(took, name);
    let batch = container.step(&tick(1, 0)).unwrap();
    assert!(lines(&batch).iter().any(|line| line.starts_with(INTERRUPTED)), "{name}: {:?}", lines(&batch));
    assert_goes_on(&mut container, name);
}

/// Runs a script whose top level never ends inside one builtin's own
/// loop, where QuickJS has no check: the runaway bound stops it, and the
/// container for good (REQ-7744 item 3's backstop).
#[track_caller]
fn stopped_at_its_top_level(name: &str, source: &str) {
    let (mut container, opened, took) = open(source);
    assert!(matches!(opened, Err(LinkError::Stopped(FailReason::Time, _))), "{name}: {opened:?}");
    assert_within(took, RUNAWAY_TIME_LIMIT, name);
    assert_stopped_for_good(&mut container, FailReason::Time);
}

/// Runs a script that sets a timer for the next tick whose callback never
/// ends: the first step runs nothing, and in the second QuickJS
/// interrupts it at the interrupt bound, not the callback figure; the
/// batch says so, and the container goes on (REQ-7744 item 3).
#[track_caller]
fn interrupted_in_its_callback(name: &str, source: &str) {
    let mut container = opened(name, source);
    container.step(&tick(1, 0)).unwrap();
    let (batch, took) = timed(|| container.step(&tick(2, 1)));
    let batch = batch.unwrap_or_else(|error| panic!("{name} was not interrupted but stopped: {error}"));
    assert_interrupted_within(took, name);
    assert!(view(&batch).states.iter().all(|state| state.stopped.is_none()), "{name}: {:?}", lines(&batch));
    assert!(view(&batch).log.iter().any(|line| line.level == 4 && line.text.starts_with(INTERRUPTED)), "{name}: {:?}", lines(&batch));
    assert_goes_on(&mut container, name);
}

/// Runs `promises.js`, whose callback makes a chain of promises that never
/// ends and holds every one: interrupted as [`interrupted_in_its_callback`]
/// says, or, where the heap fills first, stopped for good for memory
/// (section 3.1's table), within the same time. On chunko on 13 December
/// 2026 the heap was full 433 ms into the callback, in the time between
/// the interrupt and the entry's end; on a slower machine the interrupt
/// comes first. Either way it is bounded.
#[track_caller]
fn interrupted_or_out_of_memory_in_its_callback(name: &str, source: &str) {
    let mut container = opened(name, source);
    container.step(&tick(1, 0)).unwrap();
    let (batch, took) = timed(|| container.step(&tick(2, 1)));
    let batch = batch.unwrap_or_else(|error| panic!("{name}: the step in which it ended was not answered: {error}"));
    assert!(took.running <= INTERRUPT_TIME_LIMIT + INTERRUPT_MARGIN, "{name} ran {took:?}");
    if container.stop_reason() == Some(FailReason::Memory) {
        assert_stopped_for_good(&mut container, FailReason::Memory);
        return;
    }
    assert_interrupted_within(took, name);
    assert!(view(&batch).log.iter().any(|line| line.level == 4 && line.text.starts_with(INTERRUPTED)), "{name}: {:?}", lines(&batch));
    assert_goes_on(&mut container, name);
}

/// Runs a script that sets a timer for the next tick whose callback never
/// ends inside one builtin's own loop, where QuickJS has no check: the
/// first step runs nothing, the second must be stopped by the runaway
/// bound (REQ-7744 item 3's backstop), and its batch must still be
/// answered and say so.
#[track_caller]
fn stopped_in_its_callback(name: &str, source: &str) -> Batch {
    let mut container = opened(name, source);
    container.step(&tick(1, 0)).unwrap();
    let (batch, took) = timed(|| container.step(&tick(2, 1)));
    let batch = batch.unwrap_or_else(|error| panic!("{name}: the step in which the container stopped was not answered: {error}"));
    assert_within(took, RUNAWAY_TIME_LIMIT, name);
    assert_eq!(view(&batch).states.iter().map(|state| state.stopped).collect::<Vec<_>>(), vec![Some(FailReason::Time)], "{name}");
    assert!(view(&batch).log.iter().any(|line| line.level == 4 && line.text.contains("time limit")), "{name}: {:?}", lines(&batch));
    assert_stopped_for_good(&mut container, FailReason::Time);
    batch
}

/// Runs a script that sets a timer for the next tick and gives the step
/// the timer fires in, with how long it took and the container after it.
fn after_its_callback(source: &str) -> (Container, Batch, Took) {
    let mut container = opened("the script", source);
    container.step(&tick(1, 0)).unwrap();
    let (batch, took) = timed(|| container.step(&tick(2, 1)));
    (container, batch.unwrap(), took)
}

/// S-04 (TODO-7270): the review measured 3.07 s under the 1 s start limit
/// for the copy at the top level. The interrupt bound replaced that limit
/// (REQ-7744 items 3 and 4): a loop of the script's own is interrupted and
/// the container goes on; a loop of 40 MiB copies, each one builtin call
/// that QuickJS cannot interrupt inside, reaches the runaway bound.
#[test]
fn a_top_level_that_never_ends_is_interrupted_or_stopped_at_the_runaway_bound() {
    common::unless_starved(|| {
        interrupted_at_its_top_level("toploop.js", hostile!("toploop"));
        stopped_at_its_top_level("copy_top.js", hostile!("copy_top"));
        // The promise chain that never ends: microtasks run inside the
        // entry that made them, and are interrupted with it.
        interrupted_at_its_top_level("jobs_carry.js", hostile!("jobs_carry"));
    });
}

/// S-04 (TODO-7270): under the 50 ms callback limit the review measured
/// 3.03 s for `copyWithin` over 40 MiB, 1.94 s for `fill` and 208 ms for a
/// loop of host calls. The interrupt bound, not the callback figure, ends
/// a callback's own loop and a loop of host calls, and the container goes
/// on; a promise chain is interrupted or fills the heap; the copies and
/// fills, whose 40 MiB each is one builtin call, reach the runaway bound
/// (REQ-7744 items 2 and 3).
#[test]
fn a_callback_that_never_ends_is_interrupted_or_stopped_at_the_runaway_bound() {
    common::unless_starved(|| {
        interrupted_in_its_callback("loop.js", hostile!("loop"));
        stopped_in_its_callback("copy_cb.js", hostile!("copy_cb"));
        stopped_in_its_callback("fill_cb.js", hostile!("fill_cb"));
        interrupted_in_its_callback("budget.js", hostile!("budget"));
        interrupted_or_out_of_memory_in_its_callback("promises.js", hostile!("promises"));
    });
}

/// REQ-7744 item 3: a page timer's callback that never returns is
/// interrupted at the interrupt bound and abandoned, with a line in the
/// page's log; the page's next timer still runs, and the channel script
/// beside it runs on unaffected. Before, the runaway bound stopped the
/// whole container for good, both contexts with it.
#[test]
fn an_endless_callback_is_interrupted_and_its_context_and_the_other_go_on() {
    common::unless_starved(|| {
        let mut container = limited();
        container.open_with(opening(ContextId::Channel), b"setInterval(() => nt.log('the channel ran'), 0);").unwrap();
        container.open_with(opening(ContextId::Page), b"setTimeout(() => { for (;;) {} }, 0); setTimeout(() => nt.log('the later timer ran'), 0);").unwrap();
        let mut log = Vec::new();
        // The step with the endless callback, then enough for the slowed
        // window to have room again.
        for at in 0..2 * TICKS_PER_SECOND {
            let batch = container.step(&tick(u32::try_from(at).unwrap(), at)).unwrap_or_else(|error| panic!("tick {at}: {error}"));
            log.extend(view(&batch).log.iter().map(|line| (line.context, line.text.clone())));
        }
        assert_eq!(container.stop_reason(), None, "{log:?}");
        let interrupted = log.iter().position(|(context, text)| *context == ContextId::Page && text.starts_with(INTERRUPTED));
        let interrupted = interrupted.unwrap_or_else(|| panic!("the endless callback was not interrupted: {log:?}"));
        let later = log.iter().position(|(context, text)| *context == ContextId::Page && text == "the later timer ran");
        assert!(later.is_some_and(|later| later > interrupted), "the page's later timer did not run after the interrupt: {log:?}");
        let channel_after = log.iter().skip(interrupted).filter(|(context, text)| *context == ContextId::Channel && text == "the channel ran").count();
        assert!(channel_after > 0, "the channel script did not run after the page's callback was interrupted: {log:?}");
    });
}

/// TODO-7431: the line that says a script ran past its time limit is
/// written under the context whose callback never ended, so that the
/// channel's author looks in the right file. With a channel script that
/// does nothing wrong open beside it, the page script's stop was said
/// under the channel's context.
#[test]
fn the_stop_for_a_time_limit_is_logged_under_the_context_that_passed_it() {
    common::unless_starved(|| {
        let mut container = limited();
        container.open_with(opening(ContextId::Channel), b"/*! nt {\"api\":1} */\nnt.log('the channel script is well');").unwrap();
        container.open_with(opening(ContextId::Page), hostile!("loop").as_bytes()).unwrap();
        container.step(&tick(1, 0)).unwrap();
        let batch = container.step(&tick(2, 1)).unwrap();
        let said: Vec<ContextId> = view(&batch).log.iter().filter(|line| line.text.contains("time limit")).map(|line| line.context).collect();
        assert_eq!(said, vec![ContextId::Page], "{:?}", lines(&batch));
    });
}

/// S-09 item 4 (TODO-7275): the text of what was thrown is taken without
/// running the page's code after the callback has ended. Thrown inside a
/// callback, the prelude describes it within the callback's own time: an
/// object is described as JSON, so its `toString` never runs; a `stack`
/// getter that never returns is the callback never returning, and is
/// interrupted at the interrupt bound.
#[test]
fn describing_what_was_thrown_runs_no_page_code_after_the_callback() {
    common::unless_starved(|| {
        let (container, batch, took) = after_its_callback(hostile!("throwobj"));
        assert!(took.running < CALLBACK_TIME_LIMIT, "throwobj.js ran {took:?}: its toString was called");
        assert_eq!(lines(&batch), vec!["uncaught: {}"]);
        assert_eq!(container.stop_reason(), None);
        interrupted_in_its_callback("throwstack.js", hostile!("throwstack"));
        // Thrown at the top level, where the shim describes it after the
        // script has returned: neither the toString nor the getter is called.
        for (source, expected) in [
            ("throw { toString() { for (;;) {} } };", "uncaught: a value was thrown: an object"),
            ("const e = new Error('x'); Object.defineProperty(e, 'stack', { get() { for (;;) {} } }); throw e;", "uncaught: Error: x"),
            ("const e = new Error('x'); Object.defineProperty(e, 'message', { get() { for (;;) {} } }); throw e;", "uncaught: Error\n"),
            (
                "throw new Proxy(new Error('x'), { get() { for (;;) {} }, getOwnPropertyDescriptor() { for (;;) {} }, getPrototypeOf() { for (;;) {} } });",
                "uncaught: a value was thrown: an object",
            ),
            ("class Mine extends Error { get name() { for (;;) {} } } throw new Mine('x');", "uncaught: Error: x"),
            ("Promise.reject({ toString() { for (;;) {} } });", "unhandled rejection: a value was thrown: an object"),
            ("throw 'a string';", "uncaught: a string was thrown: a string"),
            ("throw null;", "uncaught: a value was thrown: null"),
        ] {
            let (mut container, opened, took) = open(source);
            opened.unwrap();
            // Page code that never returns would run to the runaway bound and
            // stop the container.
            assert!(took.running < RUNAWAY_TIME_LIMIT, "{source} ran {took:?}: the page's code was called to describe what it threw");
            let log = lines(&container.step(&tick(1, 0)).unwrap());
            // The stack, where there is one, follows on the next line.
            let first = log[0].replace("     at", "\n    at");
            assert!(first == expected || first.starts_with(&format!("{}\n", expected.trim_end())), "{source} logged {log:?}");
            assert_eq!(container.stop_reason(), None, "{source}");
        }
    });
}

/// Section 3.1's table: a memory limit passed stops the container for
/// good. The scripts that allocate without end are stopped by memory or,
/// if their callback's time runs out first, by time; either way within
/// the runaway bound, and with the container's memory within its cap.
#[test]
fn allocation_without_end_is_stopped_within_the_memory_cap() {
    common::unless_starved(|| {
        for (name, source) in [("alloc.js", hostile!("alloc")), ("bigstring.js", hostile!("bigstring"))] {
            let (mut container, batch, took) = after_its_callback(source);
            assert!(took.running <= RUNAWAY_TIME_LIMIT + TIME_CHECK_MARGIN, "{name} ran {took:?}");
            assert!(container.memory().0 <= WASM_MEMORY_BYTES, "{name}: the container's memory is {} bytes", container.memory().0);
            match container.stop_reason() {
                Some(reason) => {
                    assert!(matches!(reason, FailReason::Memory | FailReason::Time), "{name}: {reason:?}");
                    assert_stopped_for_good(&mut container, reason);
                }
                // A string doubled without end meets the engine's longest
                // string first, an ordinary error that ends the callback.
                None => {
                    assert!(lines(&batch).iter().any(|line| line.contains("string too long")), "{name} was neither stopped nor failed: {:?}", lines(&batch));
                }
            }
        }
        // Typed arrays reach the heap's limit long before the runaway bound.
        let (mut container, opened, took) = open("const keep = []; for (;;) keep.push(new Uint8Array(4 * 1024 * 1024));");
        assert!(matches!(opened, Err(LinkError::Stopped(FailReason::Memory, _))), "{opened:?}");
        assert!(took.running < RUNAWAY_TIME_LIMIT);
        assert_stopped_for_good(&mut container, FailReason::Memory);
    });
}

/// Section 3.1's table and section 10.1 rule 5: recursion without end
/// meets the engine's stack limit (`MAX_WASM_STACK_BYTES`), a trap that
/// stops the container for good, whether it recurses directly or through
/// native callbacks, on x86-64 and `AArch64` alike.
#[test]
fn recursion_without_end_is_stopped_at_the_stack_limit() {
    common::unless_starved(|| {
        for (name, source) in [("recurse.js", hostile!("recurse")), ("recurse2.js", hostile!("recurse2"))] {
            let (mut container, batch, took) = after_its_callback(source);
            assert!(took.running <= RUNAWAY_TIME_LIMIT + TIME_CHECK_MARGIN, "{name} ran {took:?}");
            assert_eq!(container.stop_reason(), Some(FailReason::Stack), "{name}: {:?}", lines(&batch));
            assert_stopped_for_good(&mut container, FailReason::Stack);
        }
    });
}

/// The review's lead (section 3.5.1): a callback made 2,000 sound stops in
/// the spike. Here the one past the trusted core's budget a step throws,
/// naming the bound, and the batch holds no more than the bound.
#[test]
fn sound_stops_are_held_to_the_sound_command_budget() {
    common::unless_starved(|| {
        let (container, batch, _) = after_its_callback(hostile!("soundstop"));
        let stop = SoundOperation::Stop { channel: 0, fade_ms: neoteletext_audio::MIN_FADE_MS, at: 0 };
        assert_eq!(view(&batch).sound, vec![stop; SOUND_COMMAND_BUDGET]);
        let log = lines(&batch);
        assert!(log[0].starts_with("uncaught: RangeError: SOUND_COMMAND_BUDGET: "), "{log:?}");
        assert!(!log.iter().any(|line| line == "stopped"));
        assert_eq!(container.stop_reason(), None);
    });
}

/// The review's survey of the realm: no shared memory and no `Atomics`
/// (DEC-7282 item 11), and no clock finer than a tick (departures D13 and
/// D14): neither `Date` nor `performance.now()` moves within a callback.
#[test]
fn the_realm_has_no_shared_memory_and_no_fine_clock() {
    common::unless_starved(|| {
        let mut container = opened("globals.js", hostile!("globals"));
        let log = all_lines(&[container.step(&tick(1, 0)), container.step(&tick(2, 1))]);
        let names: String = log.iter().filter_map(|line| line.strip_prefix("globals ")).collect();
        let globals: Vec<&str> = names.split(',').collect();
        for absent in
            ["SharedArrayBuffer", "Atomics", "WeakRef", "FinalizationRegistry", "__host", "__setDispatch", "__setRejection", "os", "std", "gc", "print"]
        {
            assert!(!globals.contains(&absent), "{absent} is a global: {globals:?}");
        }
        for present in [
            "nt",
            "crypto",
            "performance",
            "setTimeout",
            "structuredClone",
            "console",
            "atob",
            "queueMicrotask",
            "EventTarget",
            "AbortController",
            "DOMException",
        ] {
            assert!(globals.contains(&present), "{present} is not a global: {globals:?}");
        }
        assert_eq!(&log[log.len() - 2..], ["date 0 perf 0 now 1", "atomics: ReferenceError"]);
    });
}

/// S-13 (TODO-7279): the review found three pages started in the same
/// second with one `Math.random` sequence. Here the sequence follows the
/// context's seed, which the trusted core draws afresh for each.
#[test]
fn pages_started_in_the_same_second_have_different_random_sequences() {
    common::unless_starved(|| {
        let sequence = |seed: u8| {
            let mut container = limited();
            let mut open = opening(ContextId::Page);
            open.seed = [seed; 32];
            container.open_with(open, hostile!("rand").as_bytes()).unwrap();
            lines(&container.step(&tick(1, 0)).unwrap())
        };
        let (first, second, third) = (sequence(1), sequence(2), sequence(3));
        assert!(first[0].starts_with("r=0.") && first != second && second != third && first != third, "{first:?} {second:?} {third:?}");
    });
}
