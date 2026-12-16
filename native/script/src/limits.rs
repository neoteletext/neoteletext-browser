//! Every bound of the script library's core (script-api.md section 10.6),
//! each defined once, here. A script is untrusted input: each length,
//! count and number it passes is held to one of these, or to the engine's
//! own constant named here, before it is used. A call that would pass one
//! throws a `RangeError` whose message begins with the bound's name, and
//! changes nothing.

use core::time::Duration;

pub mod regis;

/// A byte as the whole number a host call's argument is compared with.
const fn wide(byte: u8) -> i32 {
    byte as i32
}

/// The largest script taken, in bytes.
/// The protocol crate's constant of the same name is the one definition (`protocol::script`).
pub const MAX_SCRIPT_BYTES: usize = protocol::script::MAX_SCRIPT_BYTES;

/// The WebAssembly linear memory one container's QuickJS may grow to: the
/// container's memory cap, enforced by the engine's store limits
/// (DEC-7256; one container holds both contexts).
pub const WASM_MEMORY_BYTES: usize = 64 * 1024 * 1024;
/// QuickJS's own heap limit inside that memory, below it so that a script
/// that allocates without end meets QuickJS's out-of-memory error before
/// the container refuses to grow.
pub const QUICKJS_HEAP_BYTES: i32 = 48 * 1024 * 1024;
/// QuickJS's stack limit, below the 1 MiB stack the module is linked with
/// (`qjs/build.sh`, `STACK_BYTES`), so that recursion QuickJS sees never
/// runs out of the module's own stack. The engine's native bound,
/// [`MAX_WASM_STACK_BYTES`], is reached first on every processor, so
/// recursion without end stops the container (DEC-7699 item 7).
pub const QUICKJS_STACK_BYTES: i32 = 768 * 1024;
/// The most native stack the module's compiled code may use under one
/// entry, past which it traps and the container stops (`Stop::Stack`):
/// the engine's own bound, set where the engine is configured (DEC-7699
/// item 7).
pub use neoteletext_script_code::MAX_WASM_STACK_BYTES;

/// One tick of the presentation clock: a sixtieth of a second, 16.7 ms.
pub const TICK_TIME: Duration = Duration::from_nanos(1_000_000_000 / TICKS_PER_SECOND);
/// The window [`SECOND_TIME_BUDGET`] is counted over: [`TICKS_PER_SECOND`]
/// consecutive ticks, one second.
pub const SECOND_WINDOW: Duration = Duration::from_secs(1);
const _: () = assert!(TICK_TIME.as_nanos() * (TICKS_PER_SECOND as u128) <= SECOND_WINDOW.as_nanos());
/// The figure a callback's time is reported against (`callbackPercent`,
/// section 3.7). It stops nothing (REQ-7744 item 2, DEC-7745 item 2): a
/// callback that runs longer is charged in full to the step and to the
/// second's window, so the step starts nothing more and, once the window
/// holds the share, the scripts are slowed. Only [`RUNAWAY_TIME_LIMIT`]
/// interrupts an entry.
pub const CALLBACK_TIME_LIMIT: Duration = Duration::from_millis(50);
/// The time everything one step runs may use, in both contexts: past it no
/// further callback of the step starts and the rest waits for the next
/// step (script-api.md section 3.2 rule 2; TODO-7271). It stops nothing.
///
/// Derivation: a tick, [`TICK_TIME`] (16.7 ms), less the decoder's share
/// of a tick, [`DECODER_TICK_ALLOWANCE`] (4.7 ms), so that a step at its
/// budget and the decoder's work on its batch fit one tick together.
pub const STEP_TIME_BUDGET: Duration = Duration::from_millis(12);
/// What a tick leaves the decoder beside a step at its budget: applying
/// the step's batch and drawing the page. Not yet measured: it is the
/// remainder of the tick the step budget was set to, and the decoder's
/// share of a tick at the output rate's ceiling is to be measured on
/// oldvga in the final pass of DEC-8009 and the step budget fixed from it.
pub const DECODER_TICK_ALLOWANCE: Duration = TICK_TIME.saturating_sub(STEP_TIME_BUDGET);
const _: () = assert!(STEP_TIME_BUDGET.as_nanos() < TICK_TIME.as_nanos() && DECODER_TICK_ALLOWANCE.as_nanos() > 0);
/// The script time a container may use in any [`TICKS_PER_SECOND`]
/// consecutive ticks: its share of the processor, half of it (rule 3;
/// TODO-7271). Passing it stops nothing (REQ-7744 item 1, DEC-7745 item
/// 2): the scripts are slowed, and no callback, top level or step of
/// theirs starts until their use over the window is back under it.
pub const SECOND_TIME_BUDGET: Duration = Duration::from_millis(500);
/// The runaway bound: the longest any one entry into the scripts (a
/// context's top level, a callback with its microtasks, the handling of
/// `close`) may run without returning. QuickJS interrupts an entry at
/// [`INTERRUPT_TIME_LIMIT`], before it, and the context goes on; this is
/// the backstop for a script QuickJS failed to stop, where the epoch trap
/// ends the entry and the container is stopped for good, and the watchdog
/// ends the process [`WATCHDOG_GRACE`] after it (REQ-7744 item 3). Every
/// other time limit slows.
///
/// Derivation: the largest entry for which slowing still holds the
/// scripts to their share, B / W, of the processor, where B is
/// [`SECOND_TIME_BUDGET`] and W [`SECOND_WINDOW`]. The scripts start
/// nothing once their window holds B, and an entry is counted in the
/// window until a window has passed after its end. The most they can use
/// is B in short callbacks, then one entry of R that starts with the
/// window just under B, then nothing until that entry leaves the window:
/// B + R of processor time in at least B + R + W of time. That is within
/// the share when (B + R) / (B + R + W) <= B / W, that is when
/// R <= B * B / (W - B): 500 ms with today's figures, ten times the
/// callback figure and enough for a first render of 300 ms (REQ-7744's
/// measured Hackaday pages). It replaces `START_TIME_LIMIT` (1 s) and
/// `CLOSE_TIME_LIMIT` (50 ms) as stopping rules; to be measured on oldvga
/// with B in the final pass (DEC-7693, DEC-7699).
pub const RUNAWAY_TIME_LIMIT: Duration = runaway_limit();
const _: () = assert!(RUNAWAY_TIME_LIMIT.as_nanos() >= 10 * CALLBACK_TIME_LIMIT.as_nanos(), "the runaway bound is far past the callback figure");
const _: () = assert!(SECOND_TIME_BUDGET.as_nanos() < SECOND_WINDOW.as_nanos(), "the share is less than the whole processor");

/// The time QuickJS is given, once asked to interrupt an entry, to reach
/// its next check, stop it and free what the abandoned callback left,
/// before [`RUNAWAY_TIME_LIMIT`] ends the container instead. QuickJS
/// checks once in `JS_INTERRUPT_COUNTER_INIT` (10,000) function calls and
/// backward jumps of a script and inside a regular expression's search
/// (quickjs-ng 0.18.0 quickjs.c, `__js_poll_interrupts`,
/// `lre_check_timeout`), and the shim after each host call. Ten thousand
/// plain operations take well under a millisecond; what can take longer
/// between two checks is one builtin's own loop (a sort, a join, a copy),
/// whose work the heap bounds ([`QUICKJS_HEAP_BYTES`]). Freeing what is
/// left takes time too: after `promises.js` (tests/hostile) had made
/// promises for 400 ms, 37 ms passed between the interrupt and the
/// entry's end (debug build, 13 December 2026). A fifth of the runaway
/// bound, ten times [`TIME_CHECK_MARGIN`]: chosen, not measured. The
/// longest a script can make the time between two checks or the freeing
/// under the heap limit is to be measured on oldvga (TODO-8024); one
/// longer than this still ends only its own container, at the runaway
/// bound.
pub const INTERRUPT_MARGIN: Duration = Duration::from_millis(100);
/// The interrupt bound: an entry into the scripts that has run this long
/// without returning is interrupted inside QuickJS (REQ-7744 item 3). The
/// script gets an uncatchable error that unwinds it past every `catch` and
/// `finally`, the callback is abandoned with an error in the page's log,
/// and the context goes on with its next callback: the module never
/// trapped, so its state is whole. [`RUNAWAY_TIME_LIMIT`] stands behind
/// it, [`INTERRUPT_MARGIN`] later, for a script QuickJS does not stop.
pub const INTERRUPT_TIME_LIMIT: Duration = RUNAWAY_TIME_LIMIT.saturating_sub(INTERRUPT_MARGIN);
/// The longest first render REQ-7744's verification asks to complete: a
/// page whose top level takes 300 ms of processor time is not interrupted.
const LONGEST_FIRST_RENDER: Duration = Duration::from_millis(300);
const _: () = assert!(INTERRUPT_TIME_LIMIT.as_nanos() >= LONGEST_FIRST_RENDER.as_nanos(), "a first render of 300 ms completes");
const _: () = assert!(INTERRUPT_MARGIN.as_nanos() >= 10 * TIME_CHECK_MARGIN.as_nanos(), "QuickJS has many checks' time to stop");
const _: () = assert!(INTERRUPT_TIME_LIMIT.as_nanos() < RUNAWAY_TIME_LIMIT.as_nanos(), "the backstop comes after the interrupt");

/// [`RUNAWAY_TIME_LIMIT`]'s derivation, B * B / (W - B), in nanoseconds.
#[allow(clippy::cast_possible_truncation, reason = "half a second squared over half a second is far below u64's range; the assertion above checks the result")]
const fn runaway_limit() -> Duration {
    let share = SECOND_TIME_BUDGET.as_nanos();
    let window = SECOND_WINDOW.as_nanos();
    let nanos = match share.saturating_mul(share).checked_div(window.saturating_sub(share)) {
        Some(nanos) => nanos,
        None => 0,
    };
    Duration::from_nanos(nanos as u64)
}

/// How far past its limit a callback or a top level may be before the
/// watchdog thread ends the process (rule 5(b)).
pub const WATCHDOG_GRACE: Duration = Duration::from_millis(10);
/// The most an entry may run past its limit before it is stopped, on a
/// machine with a processor free for it: the longest piece of work
/// between two checks (the watchdog waking at the deadline and the
/// compiled code reaching its next epoch check, [`HOST_COPY_CHECK_BYTES`]
/// copied by a host call, a mebibyte of memory added) with room over. The
/// stated worst case the security review asked for (finding S-04,
/// TODO-7270 item 4): the crate's tests hold every limit to it, and the
/// watchdog's grace is no shorter.
pub const TIME_CHECK_MARGIN: Duration = Duration::from_millis(10);
const _: () = assert!(TIME_CHECK_MARGIN.as_nanos() <= WATCHDOG_GRACE.as_nanos());
/// The longest a container may take to be made: the module instantiated,
/// the C library and QuickJS started. Nothing of a script runs in it: a
/// second, the start limit it was made equal to before the runaway bound
/// replaced that limit (REQ-7744), a ceiling far above the work.
pub const CONTAINER_START_LIMIT: Duration = Duration::from_secs(1);
/// The longest compiling the prelude to bytecode may take, once for an
/// engine (rdm TODO-7386). It is the browser's own source and a fixed
/// amount of work, measured at 0.15 s optimised and 0.6 s unoptimised on
/// an idle processor, and no script's time: the limit is a ceiling for a
/// machine with no processor free, far above the work, so that a busy
/// machine fails no context for it.
pub const PRELUDE_COMPILE_LIMIT: Duration = Duration::from_secs(60);
/// The bytes a host call or the module's own memory functions copy or
/// process between two reads of the clock (rule 6). The module's
/// `COPY_CHECK_BYTES` (`qjs/mem.c`) is the same number, compared at each
/// container's start.
pub const HOST_COPY_CHECK_BYTES: usize = 65_536;
/// The handler failures in a row after which a context is stopped.
pub const MAX_CONSECUTIVE_FAILURES: u32 = 16;

/// The most whole numbers one host call takes after its operation: the
/// shim's `MAX_INTS` less the operation itself.
pub const MAX_HOST_INTS: usize = 23;
/// The most bytes of one host call's payload.
pub const MAX_HOST_BYTES: usize = 256 * 1024;
/// The longest result a host call returns: the shim's `OUT_CAPACITY`.
pub const MAX_RESULT_BYTES: usize = 1024 * 1024;
/// The longest error text taken back from the shim: its `ERROR_CAPACITY`.
pub const MAX_ERROR_BYTES: usize = 2048;
/// The contexts of a container: the channel's and the page's.
/// The protocol crate's constant of the same name is the one definition (`protocol::script`).
pub const CONTEXTS: usize = protocol::script::CONTEXTS;

/// The presentation clock (neoteletext-common's ANIM-1): 60 ticks a
/// second, the rule table's constant by name.
pub const TICKS_PER_SECOND: u64 = neoteletext_rules::limits::TICKS_PER_SECOND as u64;

/// The most points of one list of points a painter draws (a polyline, a
/// polygon, a ReGIS pixel vector or raw fragment), in every renderer: the
/// most vertices either picture renderer traces in one fill, so that any
/// list of points may be filled (TODO-7754 step 4; it replaced 1,024).
pub const MAX_POINTS: usize = ::regis::limits::MAX_FILL_VERTICES;
const _: () = assert!(MAX_POINTS == ::naplps::limits::MAX_VERTICES);
/// The most characters of one text a script gives, in every renderer: the
/// engine's bound on a run of picture text (renderer parity PAR-3), by
/// name, defined once (TODO-7754 step 4; teletext's was 1,024).
pub const MAX_TEXT_CHARS: usize = neoteletext_formats::picture_text::MAX_PART_CHARACTERS;
/// The largest tick divisor a manifest may ask for.
/// The protocol crate's constant of the same name is the one definition (`protocol::script`).
pub const MAX_TICK_DIVISOR: u8 = protocol::script::MAX_TICK_DIVISOR;
/// The longest a timer may be set to, in ticks: the longest delay HTML
/// gives `setTimeout`, whose timeout is a Web IDL `long` of milliseconds
/// converted by `ToInt32` (HTML, "timer initialization steps", step 4;
/// Web IDL section 3.2.4.6), `2^31 - 1` ms, taken up to whole ticks
/// (REQ-7743 item 4). It replaced one hour, a departure from HTML. How
/// many timers a context holds is bounded by `MAX_HOST_STATE_BYTES`, each
/// charged its size (REQ-7743 item 2), not by a count.
pub const MAX_TIMER_TICKS: i32 = 128_849_019;
/// Web IDL `long`'s greatest value, the longest timeout in milliseconds.
const LONGEST_TIMEOUT_MS: u64 = i32::MAX as u64;
const _: () = assert!(MAX_TIMER_TICKS as u64 == (LONGEST_TIMEOUT_MS * TICKS_PER_SECOND).div_ceil(1000));

/// The most events waiting for a context (the rule table's bound).
pub const MAX_QUEUED_EVENTS: usize = neoteletext_rules::limits::MAX_QUEUED_EVENTS;
/// The most events handled in one step (the rule table's bound).
pub const MAX_EVENTS_PER_TICK: usize = neoteletext_rules::limits::MAX_EVENTS_PER_TICK;
/// The most keys followed as held (the rule table's bound).
pub const MAX_KEYS_DOWN: usize = neoteletext_rules::limits::MAX_KEYS_DOWN;
/// The most things named under the pointer (the rule table's bound).
pub const MAX_POINTER_OBJECTS: usize = neoteletext_rules::limits::MAX_POINTER_OBJECTS;
/// The most keys a manifest may claim (the browser's protocol's bound).
pub const MAX_KEY_ASKS: usize = protocol::script::MAX_KEY_ASKS;
/// The longest key name, in bytes: the protocol crate's constant of the
/// same name is the one definition (`protocol::script`).
pub const MAX_KEY_NAME_BYTES: usize = protocol::script::MAX_KEY_NAME_BYTES;
/// The most events one step may carry to the host: a step's input and the
/// lost releases of every key that can be held.
pub const MAX_STEP_EVENTS: usize = protocol::script::MAX_STEP_EVENTS;
const _: () = assert!(MAX_STEP_EVENTS == MAX_EVENTS_PER_TICK + MAX_KEYS_DOWN);
/// The longest payload of one event of a step.
/// The protocol crate's constant of the same name is the one definition (`protocol::script`).
pub const MAX_EVENT_PAYLOAD_BYTES: usize = protocol::script::MAX_EVENT_PAYLOAD_BYTES;
/// The longest committed text one `text` event carries.
pub const MAX_TEXT_EVENT_BYTES: usize = 4096;
const _: () = assert!(MAX_TEXT_EVENT_BYTES <= MAX_EVENT_PAYLOAD_BYTES);

/// The most log lines kept between two steps, and the longest of each in
/// characters; more are counted and dropped.
/// The protocol crate's constant of the same name is the one definition (`protocol::script`).
pub const MAX_LOG_LINES: usize = protocol::script::MAX_LOG_LINES;
/// See [`MAX_LOG_LINES`].
/// The protocol crate's constant of the same name is the one definition (`protocol::script`).
pub const MAX_LOG_CHARS: usize = protocol::script::MAX_LOG_CHARS;
/// The most buffer descriptors one `fd_write` reads (the security
/// review's finding S-09, TODO-7275): QuickJS's and the C library's own
/// writes use one or two.
pub const MAX_WRITE_VECTORS: usize = 16;
/// The most bytes one `fd_write` reads: no more than the log could keep,
/// at UTF-8's four bytes a character.
pub const MAX_WRITE_BYTES: usize = MAX_LOG_LINES * MAX_LOG_CHARS * 4;
/// The highest log level: 0 debug, 1 log, 2 info, 3 warn, 4 error.
pub const MAX_LOG_LEVEL: i32 = wide(protocol::script::batch::MAX_LOG_LEVEL);

/// The longest page title, in bytes of UTF-8.
/// The protocol crate's constant of the same name is the one definition (`protocol::script`).
pub const MAX_TITLE_BYTES: usize = protocol::script::MAX_TITLE_BYTES;
/// The longest label of a thing, in bytes.
/// The protocol crate's constant of the same name is the one definition (`protocol::script`).
pub const MAX_LABEL_BYTES: usize = protocol::script::MAX_LABEL_BYTES;
/// The longest address, in bytes (the web client's bound).
/// The web client's constant of the same name is the one definition (`protocol::web`).
pub const MAX_URL_BYTES: usize = protocol::web::MAX_URL_BYTES;
/// The most navigations a context may ask for in a second.
pub const MAX_NAVIGATIONS_PER_SECOND: u32 = 2;
/// The longest language tag of a context, in bytes.
/// The protocol crate's constant of the same name is the one definition (`protocol::script`).
pub const MAX_LANGUAGE_BYTES: usize = protocol::script::MAX_LANGUAGE_BYTES;

/// The audio channels of a view (the engine's audio profile, by name).
#[expect(clippy::cast_possible_truncation, clippy::cast_possible_wrap, reason = "the profile's four channels, far inside an i32, as the assertion below holds")]
pub const AUDIO_CHANNELS: i32 = neoteletext_rules::limits::AUDIO_CHANNELS as i32;
const _: () = assert!(neoteletext_rules::limits::AUDIO_CHANNELS <= 8);
/// The highest handle of a channel's sound.
pub const MAX_SOUND_NUMBER: i32 = 255;
const _: () = assert!(MAX_SOUND_NUMBER as usize == protocol::script::MAX_SOUND_HANDLES);
/// The loudest gain.
pub const MAX_GAIN: i32 = wide(neoteletext_rules::limits::MAX_GAIN);
/// The most sound commands of one step from both contexts together
/// (script-api.md section 3.5.1, version 3): the trusted core's own bound
/// on a view's sound commands a tick (RULE-52 item 5), which drops what
/// passes it. It replaces version 1's three counts of sound operations a
/// callback, a step and a second (REQ-7743).
pub const SOUND_COMMAND_BUDGET: usize = protocol::script::batch::SOUND_COMMANDS;
/// The shortest ramp of a play, a stop or a gain, in milliseconds: the
/// audio profile's (the engine's `MIN_FADE_MS`, EN 300 708 Table 19).
pub const MIN_FADE_MS: i32 = neoteletext_audio::MIN_FADE_MS as i32;
/// The longest ramp, in milliseconds: the audio profile's `MAX_FADE_MS`.
pub const MAX_FADE_MS: i32 = neoteletext_audio::MAX_FADE_MS as i32;
/// The largest ducking step: the last of EN 300 708 Table 19's, as the
/// engine's `DUCK_PERCENT` lists them.
pub const MAX_DUCK: i32 = wide(protocol::script::batch::MAX_DUCK);
/// The most bytes of a system exclusive message after its `0xF0`: the
/// largest any family's interface defines, synth7's 32-voice dump (script-api.md
/// section 10.6's `MOST_MESSAGE_BYTES`, DEC-7904 item 13). Each family's
/// own bound is its interface's `accepts`.
pub const MOST_MESSAGE_BYTES: usize = protocol::script::batch::MOST_MESSAGE_BYTES;
/// How far ahead a message may be scheduled, in milliseconds (section
/// 10.6's `SCHEDULE_HORIZON_MS`, DEC-7904 item 14).
pub const SCHEDULE_HORIZON_MS: u16 = protocol::script::batch::SCHEDULE_HORIZON_MS;
/// The wire's time offsets are tenths of a millisecond (MIDI-5, MIDI-17).
pub const AT_UNITS_PER_MS: u16 = protocol::script::batch::AT_UNITS_PER_MS;
/// The latest time offset, the horizon in the wire's tenths.
pub const MOST_AT: u16 = protocol::script::batch::MOST_AT;
/// The longest note `note` holds, in milliseconds: an hour (section
/// 10.6's `MOST_NOTE_LENGTH_MS`), a bound on a time and not a count.
pub const MOST_NOTE_LENGTH_MS: u64 = 3_600_000;
/// The most bytes a view's scheduled messages hold in the sound helper
/// (section 10.6's `MOST_SCHEDULED_BYTES`), reported in the budget.
pub const MOST_SCHEDULED_BYTES: usize = protocol::audio::MOST_SCHEDULED_BYTES;
/// The most values a context watches, metered and tracked together: as
/// many as a step's message has room for (the protocol's
/// `MAX_WATCH_ITEMS`); the metered alone are held to [`MAX_WATCHED`].
pub const MAX_WATCH_ITEMS: usize = protocol::script::MAX_WATCH_ITEMS;
/// The most bytes of a local start's setup block: one event block
/// (MIDI-23's `MOST_BLOCK_BYTES`), as RULE-60 carries it.
pub const MOST_BLOCK_BYTES: usize = neoteletext_audio_instruments::midi::MOST_BLOCK_BYTES;
const _: () = assert!(MOST_BLOCK_BYTES <= protocol::script::batch::MOST_SETUP_BYTES);
/// The most metered values a context watches at once: the rule table's
/// bound on the page's one watch list (RULE-33's `MAX_WATCHED`); tracked
/// values are not counted (DEC-7904 item 14).
pub const MAX_WATCHED: usize = protocol::script::MAX_WATCHED;
/// MIDI's channels, numbered 1 to 16 by MIDI 1.0 and the program protocol
/// (`server.md` SRV-7); the status byte's low four bits carry n − 1.
pub const MIDI_CHANNELS: i32 = 16;
/// MIDI's largest data byte (MIDI 1.0 detailed specification, section
/// "Data bytes": seven bits).
pub const MAX_MIDI_DATA: i32 = wide(neoteletext_rules::limits::MAX_MIDI_DATA);
/// The largest value of a pitch bend, 14 bits (MIDI 1.0, pitch bend change).
pub const MAX_MIDI_BEND: i32 = 16_383;

/// The most bytes one step's output may be: the engine's largest frame,
/// by name, so that a batch is always one frame.
pub const MAX_BATCH_BYTES: usize = protocol::script::batch::MAX_BATCH_BYTES;
const _: () = assert!(MAX_BATCH_BYTES == neoteletext_web::consts::MAX_FRAME_BYTES);
/// What the host holds at its most for a ReGIS page that reaches both of
/// the ReGIS API's published bounds together: `MOST_DRAWINGS` drawings,
/// each with the longest id (`MAX_ID_BYTES`), every one of them moved in
/// one step, and `MAX_DRAWING_CONTENT_BYTES` of contents among them.
/// Measured on 16 December 2026 by the test
/// `the_most_drawings_and_their_most_contents_are_reached_together`
/// (`tests/regis.rs`), which holds the host to it, with ids of 255 bytes
/// (`MAX_ID_BYTES` since limits audit R-10): 14,376,245 bytes with the
/// drawings made, 14,512,050 while they all moved, 18,706,354 with the
/// contents. With ids of 64 bytes it was 12,084,245, 12,190,063 and
/// 16,384,367, and the process's resident anonymous memory less its
/// WebAssembly memory's growth was then 16.26 MB, so the host's count is
/// its real memory (rdm TODO-8142, DEC-8338). The
/// heaviest page of any renderer: a NAPLPS page's tables are at most
/// 65,536 and 65,360 bytes, and a teletext page's are fixed (script-api.md
/// section 10.6, "Host state by table").
pub const MEASURED_FULL_REGIS_PAGE_BYTES: usize = 18_706_354;
/// The most bytes the host holds for one container outside the
/// WebAssembly memory: tables, staged output, the log, the shared store
/// (script-api.md section 10.1 rule 7; the security review's finding
/// S-06, TODO-7272). Derivation (rdm TODO-8142, DEC-8338 items 2 and 4:
/// every published bound reachable, and memory bounds sized for machines
/// with gigabytes, with generous headroom over the largest measured
/// legitimate use, never trimmed to it): the heaviest page measured, a
/// ReGIS page with its drawings and their contents full
/// ([`MEASURED_FULL_REGIS_PAGE_BYTES`], 18.7 MB), about 3.6 times over,
/// so that a page may hold its renderer's tables full and as much again
/// in timers, listeners, scopes, the shared store, the log and running
/// animations (asserted below with the network buffers and the
/// components full beside it). It was 8 MiB, which refused a page at
/// about 2,300 of the 12,157 drawings published to it, then 24 MiB, the
/// measured need with 4 MiB of room. It stays a bound: what a hostile
/// page can make the host hold for its tab is 64 MiB, beside the
/// WebAssembly memory's 64 MiB. Memory per tab: one container a script
/// host process (the script-host program holds one), whose
/// operating-system limit [`SCRIPT_PROCESS_MEMORY_BYTES`] holds it with
/// the WebAssembly memory and the scripts' stack (asserted below).
pub const MAX_HOST_STATE_BYTES: usize = 64 * 1024 * 1024;
/// The room [`MAX_HOST_STATE_BYTES`] keeps, beside the tables' own
/// bounds at their fullest, for what is charged its bytes with no table
/// bound of its own: timers, listeners, scopes, the shared store, the log
/// and running animations (REQ-7743 item 2): at least as much as the
/// heaviest page's tables (DEC-8338 item 4, headroom for applications).
const UNTABLED_ROOM_BYTES: usize = MEASURED_FULL_REGIS_PAGE_BYTES;
const _: () = assert!(
    MEASURED_FULL_REGIS_PAGE_BYTES + crate::host::web::limits::MAX_NETWORK_BUFFER_BYTES + crate::ui::limits::MAX_UI_STATE_BYTES + UNTABLED_ROOM_BYTES
        <= MAX_HOST_STATE_BYTES
);
/// The operating system's limit on a script-host process's memory, set by
/// the program that runs the library (work package F3). A backstop: the
/// container's memory and the host's state are bounded first, so that a
/// counting fault ends the process rather than reaching the machine.
/// Derivation (DEC-8338 item 4, rdm TODO-8341): the scripts' stack, the
/// WebAssembly memory and [`MAX_HOST_STATE_BYTES`] at their most (136
/// MiB), with the process's own room beside them: the compiled module,
/// the runtime and the snapshot's pages (the benchmark set's whole
/// processes measured 4.7 to 46.8 MiB, `docs/sandboxing.md` section 15),
/// taken up to 256 MiB. It was 128 MiB, which held the stack, a full
/// WebAssembly memory and the 24 MiB host state with 32 MiB beside.
pub const SCRIPT_PROCESS_MEMORY_BYTES: usize = 256 * 1024 * 1024;
// The process's own room beside the three bounded parts is at least the
// largest whole script-host process measured (46.8 MiB, rounded up).
const _: () = assert!(SCRIPT_STACK_BYTES + WASM_MEMORY_BYTES + MAX_HOST_STATE_BYTES + 47 * 1024 * 1024 <= SCRIPT_PROCESS_MEMORY_BYTES);
/// The stack of the thread a program that runs the library runs the
/// scripts on. The module's compiled code runs on it, bounded by
/// [`MAX_WASM_STACK_BYTES`], with the host's own frames beside (DEC-7699
/// item 7). 8 MiB is the main thread's usual size on Linux and macOS,
/// given here by name so that the scripts' thread has it on every
/// platform, Windows' 1 MiB main thread included, and so that it is
/// counted once in the process's memory limit.
pub const SCRIPT_STACK_BYTES: usize = 8 * 1024 * 1024;
// The engine's bound on the compiled code's stack is reached before the
// thread's own end, so deep recursion is a trap and never a fault.
const _: () = assert!(MAX_WASM_STACK_BYTES < SCRIPT_STACK_BYTES);
// The stack is part of what the process may hold beside a container's
// memory at its largest.
const _: () = assert!(SCRIPT_STACK_BYTES + WASM_MEMORY_BYTES + MAX_HOST_STATE_BYTES < SCRIPT_PROCESS_MEMORY_BYTES);

/// The most redefinitions of one colour entry in a second: three flashes
/// (section 10.5; the security review's finding S-10, TODO-7276: more
/// than three flashes a second is unsafe for viewers).
pub const MAX_COLOUR_SETS_PER_SECOND: usize = 6;
/// The most flashes in any second (WCAG 2.2 success criterion 2.3.1), the
/// protocol's one definition, which the trusted core also holds every
/// page's frames to.
pub use protocol::frame::MAX_FLASHES_PER_SECOND;
// A flash is two opposing changes (WCAG 2.2, definition "flash"): the
// colour rule's six changes are its three flashes.
const _: () = assert!(MAX_COLOUR_SETS_PER_SECOND == 2 * MAX_FLASHES_PER_SECOND as usize);
/// Tenths of a second in a second, the unit of a NAPLPS blink's times
/// (ANSI X3.110-1983 section 5.3.2.7).
const TENTHS_PER_SECOND: u32 = 10;
/// The shortest whole cycle of a NAPLPS blink that flashes, its on time
/// and off time together, in tenths of a second: a cycle is one flash, at
/// most [`MAX_FLASHES_PER_SECOND`] a second, so a cycle lasts at least a
/// third of a second, 3.33 tenths, taken up to the next whole tenth, 4.
/// A blink of one tenth on and one off flashed five times a second before
/// (the security review of 3 December 2026, finding P02-1, TODO-7276
/// step 1).
pub const MIN_BLINK_CYCLE_TENTHS: u32 = TENTHS_PER_SECOND.div_ceil(MAX_FLASHES_PER_SECOND);

/// The most random bytes one call gives: the Web Cryptography standard's
/// quota for `getRandomValues`.
pub const MAX_RANDOM_BYTES: usize = 65_536;
/// The most kinds of event a thing may be listened to for.
pub const MAX_LISTEN_KINDS: i32 = 64;

/// The network events a step may give a context.
pub const MAX_NETWORK_EVENTS_PER_STEP: usize = 32;
/// The most things a step may report as painted, as ending a cycle, as
/// sound cues or ends, and as faults (the STEP message's bounds).
/// The protocol crate's `MAX_WATCHED_PAINTINGS` is the one definition.
pub const MAX_STEP_PAINTED: usize = protocol::script::MAX_WATCHED_PAINTINGS;
/// See [`MAX_STEP_PAINTED`].
/// The protocol crate's `MAX_CYCLE_ENDS` is the one definition.
pub const MAX_STEP_CYCLE_ENDS: usize = protocol::script::MAX_CYCLE_ENDS;
// Every thing that can run a cycle on one page can have its end told in
// one step (DEC-8009; the count of cycling objects it was equal to is
// withdrawn): a teletext page's sprites and controls, a ReGIS page's
// drawings, and a NAPLPS page's objects, of which there are at most the
// renderer's `MOST_HELD_OBJECTS`, the objects of fewest bytes its memory
// for objects holds (DEC-8363; its `MAX_OBJECT_STATE_BYTES` counts each
// object's list entries and state as well as the object, so the object's
// own size no longer measures the count).
const _: () = assert!(crate::teletext::sprites::limits::MAX_SPRITES + crate::teletext::limits::MAX_CONTROLS <= MAX_STEP_CYCLE_ENDS);
const _: () = assert!(regis::MOST_DRAWINGS <= MAX_STEP_CYCLE_ENDS);
const _: () = assert!(naplps::limits::MOST_HELD_OBJECTS <= MAX_STEP_CYCLE_ENDS);
/// See [`MAX_STEP_PAINTED`].
/// The protocol crate's constant of the same name is the one definition (`protocol::script`).
pub const MAX_SOUND_REPORTS: usize = protocol::script::MAX_SOUND_REPORTS;
/// See [`MAX_STEP_PAINTED`].
/// The protocol crate's constant of the same name is the one definition (`protocol::script`).
pub const MAX_STEP_FAULTS: usize = protocol::script::MAX_STEP_FAULTS;

// The step and second budgets are budgets of whole callbacks, so each is
// at least nothing and the second's holds several steps'.
const _: () = assert!(STEP_TIME_BUDGET.as_nanos() < SECOND_TIME_BUDGET.as_nanos() && SECOND_TIME_BUDGET.as_nanos() < 1_000_000_000);
// A result always fits the shim's buffer, and a payload a result.
const _: () = assert!(MAX_HOST_BYTES <= MAX_RESULT_BYTES && MAX_ERROR_BYTES <= MAX_RESULT_BYTES && MAX_RANDOM_BYTES <= MAX_RESULT_BYTES);
// QuickJS's heap fits the container's memory with room for the module's
// own data, stack and result buffer.
const _: () = assert!((QUICKJS_HEAP_BYTES as usize) + 8 * 1024 * 1024 <= WASM_MEMORY_BYTES);

// What the two halves of the link must agree on beside the bounds taken
// by name above: a seed and an event's payload are the message's.
const _: () = assert!(crate::random::SEED_BYTES == protocol::script::SEED_BYTES);
const _: () = assert!(MAX_TEXT_EVENT_BYTES <= protocol::script::MAX_EVENT_PAYLOAD_BYTES);
