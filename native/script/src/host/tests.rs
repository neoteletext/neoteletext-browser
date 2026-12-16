//! Every operation of the shared core at its bounds (script-api.md
//! sections 10.1, 10.2, 10.5 and 10.6): each refusal is a `RangeError`
//! whose message begins with the bound's name, or a `TypeError`, and
//! leaves the host exactly as it was.
#![allow(clippy::arithmetic_side_effects, clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, reason = "tests")]

use super::*;
use crate::limits::{AT_UNITS_PER_MS, AUDIO_CHANNELS, MAX_DUCK, MAX_FADE_MS, MAX_WATCH_ITEMS, MAX_WATCHED, MIN_FADE_MS, MOST_AT, MOST_NOTE_LENGTH_MS};
use crate::random::SEED_BYTES;
use protocol::script::batch::{WatchItem, WatchTarget};
use protocol::script::sound::PLAY_LOOP;
use protocol::script::{ContextFlags, Level};
use protocol::script::{Refusal, SoundReport};

const CHANNEL: &str = "https://example.test/chan/";
const PAGE: i32 = 2;
const CHANNEL_CONTEXT: i32 = 1;

fn opening(context: ContextId) -> ContextOpen {
    ContextOpen {
        context,
        api: 1,
        renderer: Renderer::Regis,
        level: Level::TwoFive,
        page: 0x1A0,
        subcode: 2,
        flags: ContextFlags { pointer_press: true, text: true, ..ContextFlags::default() },
        tick_divisor: 1,
        language: "en".into(),
        channel_url: CHANNEL.into(),
        page_url: format!("{CHANNEL}1A0.tti"),
        script_url: format!("{CHANNEL}page.js"),
        channel_title: "Example".into(),
        seed: [9; SEED_BYTES],
        epoch_seconds: 1_800_000_000,
        zone_minutes: 600,
        keys: vec!["Enter".into()],
        sounds: vec![1, 7],
        sound_files: Vec::new(),
        source_bytes: 1,
    }
}

/// A batch's sound operations, none when it has no such section.
fn sound(batch: &Batch) -> Vec<SoundOperation> {
    batch.sound.clone().unwrap_or_default()
}

/// A batch's log lines.
fn log(batch: &Batch) -> Vec<LogLine> {
    batch.log.clone().unwrap_or_default()
}

/// A host with both contexts open, at tick 0 of a step, in a callback of the page context.
fn host() -> Host {
    let mut host = Host::new();
    host.open(opening(ContextId::Channel), 100);
    host.open(opening(ContextId::Page), 200);
    host.begin_step(0);
    host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
    host
}

fn call(host: &mut Host, op: Op, ints: &[i32]) -> Reply {
    host.call(PAGE, op.number(), ints, Payload::None)
}

fn call_text(host: &mut Host, op: Op, ints: &[i32], text: &str) -> Reply {
    host.call(PAGE, op.number(), ints, Payload::Text(text.as_bytes()))
}

/// Everything a script could tell of the host's state, and the bytes it holds.
fn fingerprint(host: &mut Host) -> String {
    let page = host.budget(ContextId::Page);
    let channel = host.budget(ContextId::Channel);
    let keys = host.call(PAGE, Op::SHARED_KEYS.number(), &[], Payload::None);
    format!("{page}{channel}{keys:?}{}:{}:{:?}:{:?}", host.state_bytes(), host.batch_bytes(), host.title, host.navigate)
}

/// Asserts `reply` is a `RangeError` naming `bound`.
#[track_caller]
fn assert_range(reply: &Reply, bound: &str) {
    match reply {
        Reply::Range(message) => assert!(message.starts_with(&format!("{bound}: ")), "the RangeError does not begin with {bound}: {message}"),
        other => panic!("expected a RangeError naming {bound}, got {other:?}"),
    }
}

/// Asserts that `refused`, called on a host, answers a `RangeError`
/// naming `bound` and changes nothing.
#[track_caller]
fn refuses(host: &mut Host, bound: &str, refused: impl FnOnce(&mut Host) -> Reply) {
    let before = fingerprint(host);
    let reply = refused(host);
    assert_range(&reply, bound);
    assert_eq!(fingerprint(host), before, "a refused call changed the host");
}

/// Asserts that `refused` answers a `TypeError` and changes nothing.
#[track_caller]
fn mistypes(host: &mut Host, refused: impl FnOnce(&mut Host) -> Reply) {
    let before = fingerprint(host);
    let reply = refused(host);
    assert!(matches!(reply, Reply::Type(_)), "expected a TypeError, got {reply:?}");
    assert_eq!(fingerprint(host), before, "a refused call changed the host");
}

#[test]
fn a_call_is_refused_for_an_unknown_operation_context_or_shape() {
    let mut host = host();
    mistypes(&mut host, |host| host.call(PAGE, 9999, &[], Payload::None));
    assert!(matches!(host.call(3, Op::NOW.number(), &[], Payload::None), Reply::Type(_)));
    assert!(matches!(host.call(0, Op::NOW.number(), &[], Payload::None), Reply::Type(_)));
    // Each operation takes exactly its whole numbers and its payload.
    mistypes(&mut host, |host| call(host, Op::TIMER, &[1]));
    mistypes(&mut host, |host| call(host, Op::TIMER, &[1, 0, 0]));
    mistypes(&mut host, |host| call_text(host, Op::TIMER, &[1, 0], "x"));
    mistypes(&mut host, |host| call(host, Op::LOG, &[1]));
    mistypes(&mut host, |host| host.call(PAGE, Op::LOG.number(), &[1], Payload::Bytes(b"x")));
    // A string that is not well-formed Unicode is not taken.
    mistypes(&mut host, |host| host.call(PAGE, Op::LOG.number(), &[1], Payload::Text(&[0xFF, 0xFE])));
    // A context that is not open has no host.
    host.close(ContextId::Page);
    assert!(matches!(call(&mut host, Op::NOW, &[]), Reply::Type(_)));
}

#[test]
fn log_keeps_bounded_lines_and_counts_the_rest() {
    let mut host = host();
    refuses(&mut host, "MAX_LOG_LEVEL", |host| call_text(host, Op::LOG, &[5], "x"));
    refuses(&mut host, "MAX_LOG_LEVEL", |host| call_text(host, Op::LOG, &[-1], "x"));
    let long = "é".repeat(MAX_LOG_CHARS + 50);
    assert_eq!(call_text(&mut host, Op::LOG, &[3], &format!("\u{7}\n{long}")), Reply::Undefined);
    for _ in 0..MAX_LOG_LINES + 9 {
        assert_eq!(call_text(&mut host, Op::LOG, &[1], "more"), Reply::Undefined);
    }
    let batch = host.take_batch(1, &[]);
    let lines = log(&batch);
    // One line fewer than the bound is kept, and the last says how many
    // were dropped: 74 were written.
    assert_eq!(lines.len(), MAX_LOG_LINES);
    assert_eq!(lines[MAX_LOG_LINES - 1].text, "MAX_LOG_LINES: 11 more log lines were dropped");
    assert_eq!(lines[0].text.chars().count(), MAX_LOG_CHARS);
    assert_eq!((lines[0].level, lines[0].context), (3, ContextId::Page));
    assert!(lines.iter().all(|line| !line.text.chars().any(char::is_control)));
    assert_eq!(host.take_batch(2, &[]).log, None);
}

/// Timers one context makes in the test of their bound: far past the
/// withdrawn count of 32.
const TIMERS: usize = 1_000;
/// Scopes the test nests, and then leaves open: past the withdrawn depth
/// of 8 and count of 64.
const NESTED: usize = 100;
/// Keys the shared store's test makes room for: past the withdrawn 64.
const KEYS: usize = 1_000;

#[test]
fn timers_are_bounded_in_delay_and_by_the_bytes_they_hold() {
    let mut host = host();
    refuses(&mut host, "MAX_TIMER_TICKS", |host| call(host, Op::TIMER, &[0, 0]));
    refuses(&mut host, "MAX_TIMER_TICKS", |host| call(host, Op::TIMER, &[-5, 0]));
    refuses(&mut host, "MAX_TIMER_TICKS", |host| call(host, Op::TIMER, &[MAX_TIMER_TICKS + 1, 0]));
    mistypes(&mut host, |host| call(host, Op::TIMER, &[1, 2]));
    // Past the withdrawn count of 32: a context makes timers until the
    // bytes the host holds reach MAX_HOST_STATE_BYTES, here lowered so
    // that a thousand fit, and is refused there by that name.
    let held = host.state_bytes();
    host.set_limits_for_test(held + TIMERS * size_of::<Timer>(), MAX_BATCH_BYTES);
    let mut ids = Vec::new();
    while let Reply::Int(id) = call(&mut host, Op::TIMER, &[MAX_TIMER_TICKS, 1]) {
        ids.push(id);
    }
    assert_eq!(ids.len(), TIMERS);
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), TIMERS, "every timer has its own number");
    refuses(&mut host, "MAX_HOST_STATE_BYTES", |host| call(host, Op::TIMER, &[1, 0]));
    host.set_limits_for_test(MAX_HOST_STATE_BYTES, MAX_BATCH_BYTES);
    // The channel context's table is its own.
    assert!(matches!(host.call(CHANNEL_CONTEXT, Op::TIMER.number(), &[1, 0], Payload::None), Reply::Int(_)));
    // Cancelling makes room; cancelling a number that names nothing is nothing.
    assert_eq!(call(&mut host, Op::CANCEL, &[ids[0]]), Reply::Undefined);
    assert_eq!(call(&mut host, Op::CANCEL, &[123_456]), Reply::Undefined);
    assert!(matches!(call(&mut host, Op::TIMER, &[1, 0]), Reply::Int(_)));
}

#[test]
fn timers_fire_in_order_of_due_tick_then_creation_and_repeat_once() {
    let mut host = host();
    let id = |reply: Reply| match reply {
        Reply::Int(id) => id,
        other => panic!("{other:?}"),
    };
    let late = id(call(&mut host, Op::TIMER, &[3, 0]));
    let first = id(call(&mut host, Op::TIMER, &[2, 0]));
    let second = id(call(&mut host, Op::TIMER, &[2, 0]));
    let every = id(call(&mut host, Op::TIMER, &[1, 1]));
    assert_eq!(host.next_due(ContextId::Page), Some(1));
    host.begin_step(1);
    assert_eq!(host.due_timers(ContextId::Page), vec![every]);
    assert!(host.fire_timer(ContextId::Page, every));
    // Five ticks later the repeating timer is due once, not five times,
    // and the others in order of due tick and then of making.
    host.begin_step(6);
    assert_eq!(host.due_timers(ContextId::Page), vec![first, second, every, late]);
    for timer in [first, second, every, late] {
        assert!(host.fire_timer(ContextId::Page, timer));
    }
    assert_eq!(host.due_timers(ContextId::Page), Vec::<i32>::new());
    assert!(!host.fire_timer(ContextId::Page, first), "a one-shot timer fired twice");
    assert_eq!(host.next_due(ContextId::Page), Some(7));
}

#[test]
fn key_and_pointer_state_follow_the_claimed_events_only() {
    let mut host = host();
    refuses(&mut host, "MAX_KEY_NAME_BYTES", |host| call_text(host, Op::KEY_STATE, &[0], &"k".repeat(MAX_KEY_NAME_BYTES + 1)));
    mistypes(&mut host, |host| call_text(host, Op::KEY_STATE, &[2], "Enter"));
    let key = |kind, name: &str, bits| Input { kind, ints: [bits, 0, 0, 0], payload: InputPayload::Text(name.into()) };
    assert!(host.take_in(ContextId::Page, &key(EventKind::KEY_DOWN, "Enter", 0)));
    // A key the manifest did not claim is never given, and is never down.
    assert!(!host.take_in(ContextId::Page, &key(EventKind::KEY_DOWN, "q", 0)));
    assert_eq!(call_text(&mut host, Op::KEY_STATE, &[0], "Enter"), Reply::Int(1));
    assert_eq!(call_text(&mut host, Op::KEY_STATE, &[1], "Enter"), Reply::Int(1));
    assert_eq!(call_text(&mut host, Op::KEY_STATE, &[0], "q"), Reply::Int(0));
    // Pressed is of this step alone; down lasts until the release.
    host.begin_step(1);
    assert_eq!(call_text(&mut host, Op::KEY_STATE, &[1], "Enter"), Reply::Int(0));
    assert_eq!(call_text(&mut host, Op::KEY_STATE, &[0], "Enter"), Reply::Int(1));
    assert!(host.take_in(ContextId::Page, &key(EventKind::KEY_UP, "Enter", 0)));
    assert_eq!(call_text(&mut host, Op::KEY_STATE, &[0], "Enter"), Reply::Int(0));
    // The pointer: a press is claimed, a move is not (the manifest says "press").
    let pointer = |action: PointerAction, x, y, handle| Input {
        kind: EventKind::POINTER,
        ints: [action.number(), x, y, handle],
        payload: InputPayload::Ints(vec![0, 1, 0, 0]),
    };
    assert!(host.take_in(ContextId::Page, &pointer(PointerAction::DOWN, 30, 40, 0)));
    assert!(!host.take_in(ContextId::Page, &pointer(PointerAction::MOVE, 31, 41, 0)));
    assert_eq!(call(&mut host, Op::POINTER_STATE, &[]), Reply::Text("30,40,1,1,0".into()));
    // Text was claimed; the wheel was not.
    assert!(host.take_in(ContextId::Page, &Input { kind: EventKind::TEXT, ints: [0; 4], payload: InputPayload::Text("hi".into()) }));
    assert!(!host.take_in(ContextId::Page, &Input { kind: EventKind::WHEEL, ints: [0; 4], payload: InputPayload::None }));
}

#[test]
fn the_title_is_the_page_contexts_and_bounded() {
    let mut host = host();
    refuses(&mut host, "MAX_TITLE_BYTES", |host| call_text(host, Op::TITLE, &[], &"t".repeat(MAX_TITLE_BYTES + 1)));
    mistypes(&mut host, |host| call_text(host, Op::TITLE, &[], "two\nlines"));
    mistypes(&mut host, |host| host.call(CHANNEL_CONTEXT, Op::TITLE.number(), &[], Payload::Text(b"mine")));
    assert_eq!(call_text(&mut host, Op::TITLE, &[], "First"), Reply::Undefined);
    assert_eq!(call_text(&mut host, Op::TITLE, &[], "Scores"), Reply::Undefined);
    assert_eq!(call(&mut host, Op::INFO, &[Info::PAGE_TITLE.number()]), Reply::Text("Scores".into()));
    assert_eq!(host.take_batch(1, &[]).title.as_deref(), Some("Scores"));
}

/// A navigation refused for want of activation: a `TypeError` that stages nothing.
#[track_caller]
fn refused_without_activation(host: &mut Host, target: &str) {
    assert!(matches!(call_text(host, Op::NAVIGATE, &[], target), Reply::Type(_)));
    assert_eq!(host.navigate, None);
}

#[test]
fn navigation_is_rate_limited_and_leaving_the_channel_needs_activation() {
    let mut host = host();
    refuses(&mut host, "MAX_URL_BYTES", |host| call_text(host, Op::NAVIGATE, &[], &format!("https://example.test/{}", "a".repeat(MAX_URL_BYTES))));
    // Not an address and not a page: a TypeError; the try is still
    // counted (rule 6), so the third in a second is refused by the rate.
    assert!(matches!(call_text(&mut host, Op::NAVIGATE, &[], "ftp://example.test/x"), Reply::Type(_)));
    assert!(matches!(call_text(&mut host, Op::NAVIGATE, &[], "9FF"), Reply::Type(_)));
    refuses(&mut host, "MAX_NAVIGATIONS_PER_SECOND", |host| call_text(host, Op::NAVIGATE, &[], "100"));
    // A second later, inside the channel: by page and sub-page, by address.
    host.begin_step(60);
    assert_eq!(call_text(&mut host, Op::NAVIGATE, &[], "1A0/0002"), Reply::Undefined);
    assert_eq!(host.take_batch(1, &[]).navigate.as_deref(), Some("1A0/0002"));
    assert_eq!(call_text(&mut host, Op::NAVIGATE, &[], &format!("{CHANNEL}200.tti")), Reply::Undefined);
    let _ = host.take_batch(2, &[]);
    // Another channel: only while a key press, a pointer release or a
    // component's activation is being handled.
    host.begin_step(120);
    host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
    refused_without_activation(&mut host, "https://elsewhere.test/");
    host.begin_callback(ContextId::Page, Some(EventKind::KEY_DOWN), 0);
    assert_eq!(call_text(&mut host, Op::NAVIGATE, &[], "https://elsewhere.test/"), Reply::Undefined);
    assert_eq!(host.take_batch(3, &[]).navigate.as_deref(), Some("https://elsewhere.test/"));
    host.begin_step(180);
    host.begin_callback(ContextId::Page, Some(EventKind::POINTER), PointerAction::DOWN.number());
    refused_without_activation(&mut host, "https://elsewhere.test/");
    host.begin_callback(ContextId::Page, Some(EventKind::POINTER), PointerAction::UP.number());
    assert_eq!(call_text(&mut host, Op::NAVIGATE, &[], "https://elsewhere.test/"), Reply::Undefined);
}

#[test]
fn scopes_nest_to_a_bound_and_end_with_their_timers() {
    let mut host = host();
    let begin = |host: &mut Host| match call(host, Op::SCOPE_BEGIN, &[]) {
        Reply::Int(id) => id,
        other => panic!("{other:?}"),
    };
    // Scopes nest past the withdrawn depth of 8, held by their bytes.
    let mut open = Vec::new();
    for _ in 0..NESTED {
        open.push(begin(&mut host));
    }
    // A timer made now belongs to the innermost scope.
    let Reply::Int(timer) = call(&mut host, Op::TIMER, &[1, 1]) else { panic!("no timer") };
    let innermost = *open.last().unwrap();
    mistypes(&mut host, |host| call(host, Op::SCOPE_LEAVE, &[open[0]]));
    mistypes(&mut host, |host| call(host, Op::SCOPE_LEAVE, &[9999]));
    mistypes(&mut host, |host| call(host, Op::SCOPE_END, &[9999]));
    for scope in open.iter().rev() {
        assert_eq!(call(&mut host, Op::SCOPE_LEAVE, &[*scope]), Reply::Undefined);
    }
    // Left scopes still exist until they are ended, past the withdrawn
    // count of 64.
    for _ in 0..NESTED {
        let scope = begin(&mut host);
        assert_eq!(call(&mut host, Op::SCOPE_LEAVE, &[scope]), Reply::Undefined);
    }
    host.begin_step(1);
    assert_eq!(host.due_timers(ContextId::Page), vec![timer]);
    assert_eq!(call(&mut host, Op::SCOPE_END, &[innermost]), Reply::Undefined);
    assert_eq!(host.due_timers(ContextId::Page), Vec::<i32>::new(), "ending the scope left its timer");
    mistypes(&mut host, |host| call(host, Op::SCOPE_END, &[innermost]));
    assert!(matches!(call(&mut host, Op::SCOPE_BEGIN, &[]), Reply::Int(_)));
}

#[test]
fn the_shared_store_is_bounded_and_tells_the_other_context() {
    let mut host = host();
    let set = |host: &mut Host, key: &str, value: &str| call_text(host, Op::SHARED_SET, &[i32::try_from(key.len()).unwrap()], &format!("{key}{value}"));
    // A key and a value longer than the withdrawn 64 and 16,384 bytes.
    let (long_key, long_value) = ("k".repeat(1_000), "1".repeat(100_000));
    assert_eq!(set(&mut host, &long_key, &long_value), Reply::Undefined);
    assert_eq!(call_text(&mut host, Op::SHARED_GET, &[], &long_key), Reply::Text(long_value));
    assert_eq!(call_text(&mut host, Op::SHARED_DELETE, &[], &long_key), Reply::Undefined);
    host.take_shared_notice();
    // The key's length must fall between two characters of the payload.
    mistypes(&mut host, |host| call_text(host, Op::SHARED_SET, &[1], "é1"));
    mistypes(&mut host, |host| call_text(host, Op::SHARED_SET, &[9], "k1"));
    assert_eq!(set(&mut host, "score", "{\"n\":1}"), Reply::Undefined);
    assert_eq!(set(&mut host, "score", "{\"n\":2}"), Reply::Undefined);
    assert_eq!(call_text(&mut host, Op::SHARED_GET, &[], "score"), Reply::Text("{\"n\":2}".into()));
    assert_eq!(call_text(&mut host, Op::SHARED_GET, &[], "none"), Reply::Undefined);
    assert_eq!(host.call(CHANNEL_CONTEXT, Op::SHARED_GET.number(), &[], Payload::Text(b"score")), Reply::Text("{\"n\":2}".into()));
    // The other context is told once of the key, however often it changed.
    assert_eq!(host.take_shared_notice(), Some((ContextId::Channel, "score".into())));
    assert_eq!(host.take_shared_notice(), None);
    // As many keys and bytes as the host's bytes hold, then no more: past
    // the withdrawn 64 keys and 65,536 bytes, the store is bounded by
    // MAX_HOST_STATE_BYTES alone, here lowered for a quick test.
    let held = host.state_bytes();
    host.set_limits_for_test(held + 200 * KEYS, MAX_BATCH_BYTES);
    let mut made = 1;
    while matches!(set(&mut host, &format!("k{made}"), "0"), Reply::Undefined) {
        made += 1;
    }
    assert!(made > KEYS / 2, "{made} keys");
    refuses(&mut host, "MAX_HOST_STATE_BYTES", |host| set(host, "one-more", "0"));
    host.set_limits_for_test(MAX_HOST_STATE_BYTES, MAX_BATCH_BYTES);
    let Reply::Text(keys) = call(&mut host, Op::SHARED_KEYS, &[]) else { panic!("no keys") };
    assert_eq!(keys.matches("\",\"").count() + 1, made);
    assert!(keys.starts_with("[\"score\","));
    // The store goes with the channel context.
    host.close(ContextId::Channel);
    assert_eq!(call(&mut host, Op::SHARED_KEYS, &[]), Reply::Text("[]".into()));
}

#[test]
fn random_bytes_are_bounded_and_differ() {
    let mut host = host();
    refuses(&mut host, "MAX_RANDOM_BYTES", |host| call(host, Op::RANDOM, &[i32::try_from(MAX_RANDOM_BYTES).unwrap() + 1]));
    refuses(&mut host, "MAX_RANDOM_BYTES", |host| call(host, Op::RANDOM, &[-1]));
    let Reply::Bytes(first) = call(&mut host, Op::RANDOM, &[32]) else { panic!("no bytes") };
    let Reply::Bytes(second) = call(&mut host, Op::RANDOM, &[32]) else { panic!("no bytes") };
    assert_eq!((first.len(), second.len()), (32, 32));
    assert_ne!(first, second);
    assert!(matches!(call(&mut host, Op::RANDOM, &[i32::try_from(MAX_RANDOM_BYTES).unwrap()]), Reply::Bytes(bytes) if bytes.len() == MAX_RANDOM_BYTES));
    assert_eq!(call(&mut host, Op::RANDOM, &[0]), Reply::Bytes(Vec::new()));
}

#[test]
fn the_clock_moves_only_with_the_tick() {
    let mut host = host();
    assert_eq!(call(&mut host, Op::CLOCK, &[]), Reply::Text("1800000000000".into()));
    assert_eq!(call(&mut host, Op::ZONE, &[]), Reply::Int(600));
    assert_eq!(call(&mut host, Op::NOW, &[]), Reply::Int(0));
    host.begin_step(90);
    // Ninety ticks are a second and a half, to the tick and no finer.
    assert_eq!(call(&mut host, Op::CLOCK, &[]), Reply::Text("1800000001500".into()));
    assert_eq!(call(&mut host, Op::NOW, &[]), Reply::Int(90));
    assert_eq!(call(&mut host, Op::NOW, &[1]), Reply::Int(0));
    assert_eq!(call(&mut host, Op::INFO, &[Info::ORIGIN.number()]), Reply::Text("1800000000000".into()));
    mistypes(&mut host, |host| call(host, Op::NOW, &[2]));
}

#[test]
fn info_gives_each_context_its_own_page() {
    let mut host = host();
    let info = |host: &mut Host, context: i32, field: Info| host.call(context, Op::INFO.number(), &[field.number()], Payload::None);
    assert_eq!(info(&mut host, PAGE, Info::VERSION), Reply::Int(i32::from(crate::API_VERSION)));
    assert_eq!(info(&mut host, PAGE, Info::LEVEL), Reply::Int(2));
    assert_eq!(info(&mut host, CHANNEL_CONTEXT, Info::LEVEL), Reply::Int(1));
    assert_eq!(info(&mut host, PAGE, Info::PAGE_NUMBER), Reply::Text("1A0".into()));
    assert_eq!(info(&mut host, PAGE, Info::PAGE_SUBPAGE), Reply::Text("0002".into()));
    assert_eq!(info(&mut host, PAGE, Info::PAGE_RENDERER), Reply::Text("regis".into()));
    assert_eq!(info(&mut host, PAGE, Info::CHANNEL_URL), Reply::Text(CHANNEL.into()));
    // The channel context has no page until it is shown one.
    assert_eq!(info(&mut host, CHANNEL_CONTEXT, Info::PAGE_NUMBER), Reply::Undefined);
    assert_eq!(info(&mut host, CHANNEL_CONTEXT, Info::PAGE_URL), Reply::Undefined);
    let shown = Input { kind: EventKind::PAGE_SHOW, ints: [0x2B0, 0, 3, 0], payload: InputPayload::Text(format!("{CHANNEL}2B0.nap")) };
    assert!(host.take_in(ContextId::Channel, &shown));
    assert!(!host.take_in(ContextId::Page, &shown), "a page context was told of a page shown");
    assert_eq!(info(&mut host, CHANNEL_CONTEXT, Info::PAGE_NUMBER), Reply::Text("2B0".into()));
    assert_eq!(info(&mut host, CHANNEL_CONTEXT, Info::PAGE_SUBPAGE), Reply::Undefined);
    assert_eq!(info(&mut host, CHANNEL_CONTEXT, Info::PAGE_RENDERER), Reply::Text("naplps".into()));
    mistypes(&mut host, |host| call(host, Op::INFO, &[999]));
}

#[test]
fn listening_names_a_real_thing_and_kind() {
    let mut host = host();
    mistypes(&mut host, |host| call(host, Op::LISTEN, &[7, EventKind::TICK.number(), 1]));
    mistypes(&mut host, |host| call(host, Op::LISTEN, &[0, 0, 1]));
    mistypes(&mut host, |host| call(host, Op::LISTEN, &[0, 9999, 1]));
    mistypes(&mut host, |host| call(host, Op::LISTEN, &[0, EventKind::TICK.number(), 2]));
    assert!(!host.listens(ContextId::Page, EventKind::TICK));
    assert_eq!(call(&mut host, Op::LISTEN, &[0, EventKind::TICK.number(), 1]), Reply::Undefined);
    assert_eq!(call(&mut host, Op::LISTEN, &[0, EventKind::TICK.number(), 1]), Reply::Undefined);
    assert_eq!(call(&mut host, Op::LISTEN, &[Handle::SOUND.number(), EventKind::SOUND_ENDED.number(), 1]), Reply::Undefined);
    assert!(host.listens(ContextId::Page, EventKind::TICK) && !host.listens(ContextId::Channel, EventKind::TICK));
    assert!(host.listens_to(ContextId::Page, Handle::SOUND.number(), EventKind::SOUND_ENDED));
    // The decoder is asked to watch paintings alone, and the shared core
    // has no thing that is painted: no listener here changes the list.
    assert_eq!(host.take_batch(1, &[]).watch, None);
    assert_eq!(call(&mut host, Op::LISTEN, &[0, EventKind::TICK.number(), 0]), Reply::Undefined);
    assert!(!host.listens(ContextId::Page, EventKind::TICK));
    assert_eq!(host.take_batch(2, &[]).watch, None);
}

/// The fade every test asks for: the profile's shortest.
const FADE: i32 = MIN_FADE_MS;

/// A call with a payload of bytes.
fn call_bytes(host: &mut Host, op: Op, ints: &[i32], bytes: &[u8]) -> Reply {
    host.call(PAGE, op.number(), ints, Payload::Bytes(bytes))
}

/// A call with a payload of whole numbers.
fn call_ints(host: &mut Host, op: Op, ints: &[i32], list: &[i32]) -> Reply {
    let bytes: Vec<u8> = list.iter().flat_map(|value| value.to_le_bytes()).collect();
    host.call(PAGE, op.number(), ints, Payload::Ints(&bytes))
}

/// Starts a local sound of `code` and `variant` on `channel` with no
/// setup, now, and gives its local id.
fn start(host: &mut Host, channel: i32, code: i32, variant: i32) -> i32 {
    match call(host, Op::SYNTH_START, &[channel, code, variant, 100, FADE, 0, 0, 0, 0]) {
        Reply::Int(local) => local,
        other => panic!("the start was refused: {other:?}"),
    }
}

/// Settings as operation 23's form 3 carries them: each field number and
/// value two bytes, big-endian.
fn settings_bytes(pairs: &[(u16, u16)]) -> Vec<u8> {
    pairs.iter().flat_map(|(number, value)| [number.to_be_bytes(), value.to_be_bytes()].concat()).collect()
}

/// Section 3.5 and section 10.2's operations 22 to 28 and 30 to 35
/// (version 3 as DEC-7904 revises it): each value is held to its bound
/// before anything changes, every timed operation carries its `at`, and
/// what passes leaves as the batch's typed operations.
#[test]
fn sound_operations_are_checked() {
    let mut host = host();
    let channels = AUDIO_CHANNELS;
    let at = i32::from(MOST_AT);
    refuses(&mut host, "MAX_SOUND_NUMBER", |host| call(host, Op::SOUND_PLAY, &[0, 0, 100, 0, FADE, 0, 0]));
    refuses(&mut host, "MAX_SOUND_NUMBER", |host| call(host, Op::SOUND_PLAY, &[0, 256, 100, 0, FADE, 0, 0]));
    refuses(&mut host, "AUDIO_CHANNELS", |host| call(host, Op::SOUND_PLAY, &[channels, 1, 100, 0, FADE, 0, 0]));
    refuses(&mut host, "MAX_GAIN", |host| call(host, Op::SOUND_PLAY, &[0, 1, 101, 0, FADE, 0, 0]));
    refuses(&mut host, "MAX_FADE_MS", |host| call(host, Op::SOUND_PLAY, &[0, 1, 100, 0, MAX_FADE_MS + 1, 0, 0]));
    refuses(&mut host, "MAX_FADE_MS", |host| call(host, Op::SOUND_STOP, &[0, FADE - 1, 0]));
    refuses(&mut host, "MAX_DUCK", |host| call(host, Op::SOUND_PLAY, &[0, 1, 100, 0, FADE, MAX_DUCK + 1, 0]));
    // Section 3.5.3: at most the horizon ahead, never behind.
    refuses(&mut host, "SCHEDULE_HORIZON_MS", |host| call(host, Op::SOUND_PLAY, &[0, 1, 100, 0, FADE, 0, at + 1]));
    refuses(&mut host, "SCHEDULE_HORIZON_MS", |host| call(host, Op::SOUND_STOP, &[0, FADE, -1]));
    // A sound the channel did not announce is a forged handle.
    mistypes(&mut host, |host| call(host, Op::SOUND_PLAY, &[0, 2, 100, 0, FADE, 0, 0]));
    refuses(&mut host, "AUDIO_CHANNELS", |host| call(host, Op::SOUND_GAIN, &[-1, 100, FADE, 0]));
    refuses(&mut host, "AUDIO_CHANNELS", |host| call(host, Op::SYNTH_START, &[channels, 13, 0, 100, FADE, 0, 0, 0, 0]));
    // No kind of code 2, and none of synth7's variant 1 (section 3.5.6).
    mistypes(&mut host, |host| call(host, Op::SYNTH_START, &[0, 2, 0, 100, FADE, 0, 0, 0, 0]));
    mistypes(&mut host, |host| call(host, Op::SYNTH_START, &[0, 13, 1, 100, FADE, 0, 0, 0, 0]));
    // The option is synth8's key mode and the chip's clock, nothing else's.
    refuses(&mut host, "KEY_MODE_SPLIT", |host| call(host, Op::SYNTH_START, &[0, 17, 0, 100, FADE, 0, 3, 60, 0]));
    refuses(&mut host, "CLOCK_NTSC", |host| call(host, Op::SYNTH_START, &[0, 12, 0, 100, FADE, 0, 2, 0, 0]));
    refuses(&mut host, "OPTION", |host| call(host, Op::SYNTH_START, &[0, 13, 0, 100, FADE, 0, 1, 0, 0]));
    // A message to a local sound this context does not hold.
    mistypes(&mut host, |host| call(host, Op::SYNTH_MIDI, &[1, 0x90, 60, 100, 0]));
    assert_eq!(call(&mut host, Op::SOUND_PLAY, &[3, 7, 50, PLAY_LOOP.into(), 200, 2, 0]), Reply::Int(0), "a stored sound gives no local id");
    assert_eq!(call(&mut host, Op::SOUND_GAIN, &[3, 20, 1000, at]), Reply::Undefined);
    let synth = start(&mut host, 1, 14, 1);
    mistypes(&mut host, |host| call(host, Op::SYNTH_MIDI, &[synth, 0xF0, 0, 0, 0]));
    refuses(&mut host, "MAX_MIDI_DATA", |host| call(host, Op::SYNTH_MIDI, &[synth, 0x90, 128, 0, 0]));
    refuses(&mut host, "MAX_MIDI_DATA", |host| call(host, Op::SYNTH_MIDI, &[synth, 0x90, 60, -1, 0]));
    refuses(&mut host, "MOST_NOTE_LENGTH_MS", |host| call(host, Op::SYNTH_NOTE, &[synth, 1, 60, 100, 0, 0]));
    let longest = i32::try_from(MOST_NOTE_LENGTH_MS * u64::from(AT_UNITS_PER_MS)).unwrap();
    refuses(&mut host, "MOST_NOTE_LENGTH_MS", |host| call(host, Op::SYNTH_NOTE, &[synth, 1, 60, 100, longest + 1, 0]));
    refuses(&mut host, "MIDI_CHANNELS", |host| call(host, Op::SYNTH_NOTE, &[synth, 17, 60, 100, 5, 0]));
    // A program change after its bank select, all or nothing: the second
    // message's data byte is no data byte, so neither leaves.
    refuses(&mut host, "MAX_MIDI_DATA", |host| call_bytes(host, Op::SYNTH_MIDI, &[synth, 0xB0, 0, 1, 0], &[0xC0, 200, 0]));
    assert_eq!(call(&mut host, Op::SYNTH_MIDI, &[synth, 0xE1, 0x7F, 0x7F, 25]), Reply::Undefined, "any MIDI channel (version 3)");
    assert_eq!(call(&mut host, Op::SOUND_CLEAR, &[synth]), Reply::Undefined);
    assert_eq!(call(&mut host, Op::SYNTH_STOP, &[synth, 300, 0]), Reply::Undefined);
    mistypes(&mut host, |host| call(host, Op::SYNTH_MIDI, &[synth, 0x90, 60, 100, 0]));
    let batch = host.take_batch(1, &[]);
    assert_eq!(
        sound(&batch),
        vec![
            SoundOperation::Play { context: ContextId::Page, channel: 3, sound: 7, gain: 50, flags: PLAY_LOOP, fade_ms: 200, duck: 2, local: 0, at: 0 },
            SoundOperation::Gain { channel: 3, gain: 20, fade_ms: 1000, at: MOST_AT },
            SoundOperation::LocalStart {
                context: ContextId::Page,
                local: 1,
                channel: 1,
                code: 14,
                variant: 1,
                gain: 100,
                fade_ms: 5,
                duck: 0,
                option: 0,
                split: 0,
                setup: Vec::new(),
                at: 0,
            },
            SoundOperation::Midi { local: 1, status: 0xE1, data1: 0x7F, data2: 0x7F, at: 25 },
            SoundOperation::Clear { local: 1 },
            SoundOperation::LocalStop { local: 1, fade_ms: 300, at: 0 },
        ]
    );
}

/// RULE-21 as amended on 6 December 2026 (gap M1): key pressure and
/// channel pressure leave for a family that acts on them, synth80's
/// (S80-5, S80-6), and a family that does not, synth303, is told so.
#[test]
fn pressure_reaches_a_family_that_acts_on_it() {
    let mut host = host();
    let synth80 = start(&mut host, 0, 18, 0);
    assert_eq!(call(&mut host, Op::SYNTH_MIDI, &[synth80, 0xA0, 60, 90, 0]), Reply::Undefined);
    assert_eq!(call(&mut host, Op::SYNTH_MIDI, &[synth80, 0xD0, 70, 0, 0]), Reply::Undefined);
    let bass = start(&mut host, 1, 20, 0);
    mistypes(&mut host, |host| call(host, Op::SYNTH_MIDI, &[bass, 0xD0, 70, 0, 0]));
    let sent = sound(&host.take_batch(1, &[]));
    assert!(sent.contains(&SoundOperation::Midi { local: 1, status: 0xA0, data1: 60, data2: 90, at: 0 }), "{sent:?}");
    assert!(sent.contains(&SoundOperation::Midi { local: 1, status: 0xD0, data1: 70, data2: 0, at: 0 }), "{sent:?}");
}

/// Section 3.5.4 to 3.5.6 (N1 to N4): a start's setup list becomes one
/// setup block of the family's own messages; a patch is checked by the
/// family's patch check and sent as what it stands for; a chip's register
/// writes are ASID's register data; a setting by number is its family's
/// own message, and the tape length is set only at the start.
#[test]
fn starts_patches_registers_and_settings_are_the_engines_own_messages() {
    use neoteletext_audio_instruments::effects::interface::{ECHO_TIME_COARSE, ECHO_TIME_FINE, setting_of_code as setting};
    use neoteletext_audio_instruments::synth80::PATCH_BYTES;
    let mut host = host();
    // synth80 with its 85 control values as a patch on MIDI channel 1 and
    // a control change on channel 2 (section 3.5.4's start options).
    let mut list = vec![1, 0, 0, u8::try_from(PATCH_BYTES).unwrap()];
    list.extend(vec![64; PATCH_BYTES]);
    list.extend([2, 1, 7, 100]);
    let Reply::Int(synth) = call_bytes(&mut host, Op::SYNTH_START, &[0, 18, 0, 100, FADE, 0, 0, 0, 0], &list) else { panic!("the start was refused") };
    let batch = host.take_batch(1, &[]);
    let Some(SoundOperation::LocalStart { setup, .. }) = sound(&batch).first().cloned() else { panic!("no start: {batch:?}") };
    assert_eq!(neoteletext_audio_instruments::midi::block::check(&setup), Ok(PATCH_BYTES + 1), "one event for each control value, then the control change");
    // A patch of the wrong length fails the family's own check.
    mistypes(&mut host, |host| call_bytes(host, Op::SYNTH_SYSEX, &[synth, 1, 1, 0], &[64; 3]));
    assert_eq!(call_bytes(&mut host, Op::SYNTH_SYSEX, &[synth, 1, 1, 0], &[64; PATCH_BYTES]), Reply::Undefined);
    assert_eq!(sound(&host.take_batch(2, &[])).len(), PATCH_BYTES, "a patch of control values is that many control changes");
    // synth80 has no system exclusive interface. A preset tone (form 4,
    // S80-42) is its tone's 26 settings, each its control change; a third
    // tone or a 23rd preset is out of range.
    mistypes(&mut host, |host| call_bytes(host, Op::SYNTH_SYSEX, &[synth, 0, 1, 0], &[0x43, 0x10, 0xF7]));
    assert_eq!(call_bytes(&mut host, Op::SYNTH_SYSEX, &[synth, 4, 1, 0], &[1, 4]), Reply::Undefined);
    let tone = sound(&host.take_batch(3, &[]));
    assert_eq!(tone.len(), neoteletext_audio_instruments::synth80::patch::TONE_BYTES, "a tone's 26 settings");
    assert!(tone.iter().all(|operation| matches!(operation, SoundOperation::Midi { status: 0xB0, .. })), "each a control change on channel 1: {tone:?}");
    refuses(&mut host, "FIELD_RANGE", |host| call_bytes(host, Op::SYNTH_SYSEX, &[synth, 4, 1, 0], &[2, 0]));
    refuses(&mut host, "FIELD_RANGE", |host| call_bytes(host, Op::SYNTH_SYSEX, &[synth, 4, 1, 0], &[0, 22]));
    // synth8580 on the NTSC clock: register writes as ASID register data.
    let Reply::Int(chip) = call(&mut host, Op::SYNTH_START, &[1, 12, 1, 100, FADE, 0, 1, 0, 0]) else { panic!("the chip was refused") };
    refuses(&mut host, "REGISTER_IDS", |host| call_bytes(host, Op::SYNTH_SYSEX, &[chip, 2, 1, 0], &[28, 1]));
    mistypes(&mut host, |host| call_bytes(host, Op::SYNTH_SYSEX, &[chip, 2, 1, 0], &[0, 1, 0, 2]));
    mistypes(&mut host, |host| call(host, Op::SYNTH_NOTE, &[chip, 1, 60, 100, 5, 0]));
    assert_eq!(call_bytes(&mut host, Op::SYNTH_SYSEX, &[chip, 2, 1, 0], &[22, 0x21, 0, 0x44]), Reply::Undefined);
    let batch = host.take_batch(4, &[]);
    let Some(SoundOperation::SystemExclusive { local, bytes, .. }) = sound(&batch).get(1).cloned() else { panic!("no register data: {batch:?}") };
    assert_eq!(local, u16::try_from(chip).unwrap());
    assert_eq!(bytes.get(..2), Some(&[0x2D, 0x4E][..]), "ASID's register data command (S6581-10)");
    assert_eq!(bytes.last(), Some(&0xF7));
    // The tape echo: its time in milliseconds as the pair 27 and 59, its
    // tape length at the start alone (TE-3).
    let (time, _) = setting(22, "time").unwrap();
    let (tape, _) = setting(22, "tape_length").unwrap();
    let tape_entry = [3, 0, u8::try_from(tape).unwrap(), 0, 32];
    let Reply::Int(echo) = call_bytes(&mut host, Op::SYNTH_START, &[2, 22, 0, 100, FADE, 0, 0, 0, 0], &tape_entry) else { panic!("the echo was refused") };
    assert_eq!(call_bytes(&mut host, Op::SYNTH_SYSEX, &[echo, 3, 1, 40], &settings_bytes(&[(time, 500)])), Reply::Undefined);
    mistypes(&mut host, |host| call_bytes(host, Op::SYNTH_SYSEX, &[echo, 3, 1, 0], &settings_bytes(&[(tape, 16)])));
    let after = sound(&host.take_batch(5, &[]));
    assert_eq!(
        after.get(1..),
        Some(
            &[
                SoundOperation::Midi { local: 3, status: 0xB0, data1: ECHO_TIME_COARSE, data2: 3, at: 40 },
                SoundOperation::Midi { local: 3, status: 0xB0, data1: ECHO_TIME_FINE, data2: 116, at: 40 }
            ][..]
        ),
        "500 ms is 3 times 128 and 116, both at the call's time"
    );
}

/// What a sound operation sends, without the device and time it is for.
fn message_of(operation: &SoundOperation) -> Option<(u8, u8, u8, Vec<u8>)> {
    match operation {
        SoundOperation::Midi { status, data1, data2, .. } => Some((*status, *data1, *data2, Vec::new())),
        SoundOperation::SystemExclusive { bytes, .. } => Some((0xF0, 0, 0, bytes.clone())),
        _ => None,
    }
}

/// Section 3.5.5's `start` and section 16's `MOST_BLOCK_BYTES` (TODO-7995):
/// a setup larger than one block fills the setup block and sends the rest
/// after the start as ordinary messages at the start's time, so that a
/// whole synth53 panel, as page 124 of the audio demonstration channel
/// starts its device with, makes the device with every setting; a setting
/// only a start sets that falls beyond the block refuses the start.
#[test]
fn a_setup_beyond_one_block_follows_the_start_as_ordinary_messages() {
    use crate::limits::MOST_BLOCK_BYTES;
    use neoteletext_audio_instruments::effects::interface::{ECHO_TIME_COARSE, setting_of_code as setting};
    use neoteletext_audio_instruments::midi::block::check;
    #[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
    const synth53: i32 = 16;
    const SETUP_SETTING: u8 = 3;
    const SETUP_CONTROL: u8 = 2;
    const AT: u16 = 40;
    let fields = neoteletext_audio_instruments::watch::settings(16, 0).unwrap();
    let pairs: Vec<(u16, u16)> = (0..fields.len())
        .map(|index| {
            let number = u16::try_from(index).unwrap();
            let value = sound::default_value(16, 0, number).unwrap_or(fields[index].least);
            (number, u16::try_from(value).unwrap())
        })
        .collect();
    let list: Vec<u8> = pairs.iter().flat_map(|(number, value)| [[SETUP_SETTING].as_slice(), &number.to_be_bytes(), &value.to_be_bytes()].concat()).collect();
    let mut host = host();
    let Reply::Int(device) = call_bytes(&mut host, Op::SYNTH_START, &[0, synth53, 0, 100, FADE, 0, 0, 0, i32::from(AT)], &list) else {
        panic!("the start was refused")
    };
    let sent = sound(&host.take_batch(1, &[]));
    let Some(SoundOperation::LocalStart { setup, at: AT, .. }) = sent.first() else { panic!("no start: {sent:?}") };
    assert!(setup.len() <= MOST_BLOCK_BYTES, "the setup block is within its bound");
    let in_block = check(setup).unwrap();
    let local = u16::try_from(device).unwrap();
    let beyond = &sent[1..];
    assert!(!beyond.is_empty(), "a whole synth53 panel is more than one block");
    assert!(
        beyond.iter().all(|operation| matches!(operation, SoundOperation::Midi { local: to, at: AT, .. } | SoundOperation::SystemExclusive { local: to, at: AT, .. } if *to == local)),
        "the rest follows the start, to its device, at its time: {beyond:?}"
    );
    // The same settings set on a device already started are the messages
    // the block and what follows it hold together, the last ones those
    // that follow the start, in order.
    let other = start(&mut host, 1, synth53, 0);
    assert_eq!(call_bytes(&mut host, Op::SYNTH_SYSEX, &[other, 3, 1, 0], &settings_bytes(&pairs)), Reply::Undefined);
    let settings_sent: Vec<_> = sound(&host.take_batch(2, &[])).iter().filter_map(message_of).collect();
    assert_eq!(in_block + beyond.len(), settings_sent.len(), "every setting is sent, in the block or after it");
    let followed: Vec<_> = beyond.iter().filter_map(message_of).collect();
    assert_eq!(settings_sent[settings_sent.len() - followed.len()..], followed[..]);
    // The tape echo's tape length is read only at the start (TE-3): after
    // more controls than one block holds, it would come too late.
    let (tape, _) = setting(22, "tape_length").unwrap();
    let controls: Vec<u8> = (0..MOST_BLOCK_BYTES / 3).flat_map(|_| [SETUP_CONTROL, 0, ECHO_TIME_COARSE, 3]).collect();
    let mut late = controls.clone();
    late.extend([SETUP_SETTING, 0, u8::try_from(tape).unwrap(), 0, 32]);
    refuses(&mut host, "MOST_BLOCK_BYTES", |host| call_bytes(host, Op::SYNTH_START, &[2, 22, 0, 100, FADE, 0, 0, 0, 0], &late));
    let mut early = vec![SETUP_SETTING, 0, u8::try_from(tape).unwrap(), 0, 32];
    early.extend(controls);
    assert!(matches!(call_bytes(&mut host, Op::SYNTH_START, &[2, 22, 0, 100, FADE, 0, 0, 0, 0], &early), Reply::Int(_)), "in the block, it starts");
}

/// DEC-7904 items 6, 7 and 14 (DEC-7888): any number of devices share a
/// channel, instruments and effects alike, with no count of them; a
/// start the instrument process refused, and a device the render
/// budget's ladder stopped, end their device (event 25, reasons 1 and
/// 6), while the ladder's other steps leave it live.
#[test]
fn devices_share_a_channel_and_only_a_refusal_or_a_stop_ends_one() {
    let mut host = host();
    let devices: Vec<i32> = [13, 15, 20, 16, 23].iter().map(|code| start(&mut host, 0, *code, 0)).collect();
    let local = |index: usize| u16::try_from(devices[index]).unwrap();
    let report = |host: &mut Host, local: u16, what: Refusal| host.sound_reported(&SoundReport::Refused { channel: 0, local, what });
    assert_eq!(report(&mut host, local(0), Refusal::Start), Some(ContextId::Page));
    assert_eq!(report(&mut host, local(1), Refusal::Voices), Some(ContextId::Page));
    assert_eq!(report(&mut host, local(2), Refusal::Stopped), Some(ContextId::Page));
    mistypes(&mut host, |host| call(host, Op::SYNTH_MIDI, &[devices[0], 0x90, 60, 100, 0]));
    mistypes(&mut host, |host| call(host, Op::SYNTH_MIDI, &[devices[2], 0x90, 60, 100, 0]));
    for live in [devices[1], devices[3]] {
        assert_eq!(call(&mut host, Op::SYNTH_MIDI, &[live, 0x90, 60, 100, 0]), Reply::Undefined);
    }
    // A sampled sound replaces the channel's devices (section 3.5.5).
    assert_eq!(call(&mut host, Op::SOUND_PLAY, &[0, 1, 100, 0, FADE, 0, 0]), Reply::Int(0));
    mistypes(&mut host, |host| call(host, Op::SYNTH_MIDI, &[devices[1], 0x90, 60, 100, 0]));
}

/// Section 3.5.8 (DEC-7904 item 14): a context's watch list leaves whole
/// when it changes; only metered values count against `MAX_WATCHED`, and
/// tracked values are bounded by the room a step has for them; the
/// values a step carries are read back by index, 0 past them.
#[test]
fn a_watch_list_leaves_whole_and_its_values_are_read_back() {
    let mut host = host();
    let synth = start(&mut host, 1, 15, 0);
    let _ = host.take_batch(1, &[]);
    let level = [0, 2, 5, 0, 1, 0, 0];
    let stage = [1, synth, 6, 0, 0, 5, 0];
    let field = [1, synth, 6, 0, 0, 4, 3];
    assert_eq!(call_ints(&mut host, Op::SOUND_WATCH, &[], &[level, stage].concat()), Reply::Undefined);
    mistypes(&mut host, |host| call_ints(host, Op::SOUND_WATCH, &[], &[0, 2, 7, 0, 0, 0, 0]));
    refuses(&mut host, "MAX_WATCHED", |host| call_ints(host, Op::SOUND_WATCH, &[], &level.repeat(MAX_WATCHED + 1)));
    refuses(&mut host, "MAX_WATCH_ITEMS", |host| call_ints(host, Op::SOUND_WATCH, &[], &field.repeat(MAX_WATCH_ITEMS + 1)));
    let batch = host.take_batch(2, &[]);
    let items = vec![
        WatchItem { target: WatchTarget::Channel(2), space: 5, b: 1, c: 0, d: 0 },
        WatchItem { target: WatchTarget::Local(u16::try_from(synth).unwrap()), space: 6, b: 0, c: 5, d: 0 },
    ];
    assert_eq!(sound(&batch), vec![SoundOperation::Watch { context: ContextId::Page, items }]);
    assert_eq!(host.take_batch(3, &[]).sound, None, "an unchanged list is not sent again");
    host.audio_values(ContextId::Page, &[200, 3]);
    assert_eq!(call(&mut host, Op::SOUND_WATCH, &[1]), Reply::Int(3));
    assert_eq!(call(&mut host, Op::SOUND_WATCH, &[2]), Reply::Int(0));
    // Tracked values past MAX_WATCHED are taken: they cost no metering.
    assert_eq!(call_ints(&mut host, Op::SOUND_WATCH, &[], &field.repeat(MAX_WATCHED + 1)), Reply::Undefined);
    // A context's end empties its list.
    host.close(ContextId::Page);
    let ended = sound(&host.take_batch(4, &[]));
    assert!(ended.contains(&SoundOperation::Watch { context: ContextId::Page, items: Vec::new() }), "{ended:?}");
}

/// The security review's lead (section 3.5.1): stops count as sound
/// commands, from both contexts together, against the trusted core's
/// budget a step; the spike let one callback make 2,000 stops. Operation
/// 28 reads the count used (`nt.sound.budget`, section 3.7).
#[test]
fn sound_commands_are_counted_against_the_budget_a_step() {
    let mut host = host();
    for _ in 0..SOUND_COMMAND_BUDGET {
        assert_eq!(call(&mut host, Op::SOUND_STOP, &[0, FADE, 0]), Reply::Undefined);
    }
    assert_eq!(call(&mut host, Op::SOUND_BUDGET, &[]), Reply::Int(i32::try_from(SOUND_COMMAND_BUDGET).unwrap()));
    refuses(&mut host, "SOUND_COMMAND_BUDGET", |host| call(host, Op::SOUND_STOP, &[0, FADE, 0]));
    host.begin_callback(ContextId::Channel, Some(EventKind::TIMER), 0);
    assert_range(&host.call(CHANNEL_CONTEXT, Op::SOUND_STOP.number(), &[0, FADE, 0], Payload::None), "SOUND_COMMAND_BUDGET");
    assert_eq!(sound(&host.take_batch(1, &[])).len(), SOUND_COMMAND_BUDGET);
    // The next step has the whole budget again.
    host.begin_step(1);
    host.begin_callback(ContextId::Page, Some(EventKind::TIMER), 0);
    assert_eq!(call(&mut host, Op::SOUND_BUDGET, &[]), Reply::Int(0));
    assert_eq!(call(&mut host, Op::SOUND_STOP, &[0, FADE, 0]), Reply::Undefined);
}

/// Section 3.5.3: a note whose off falls within the horizon leaves whole,
/// its off at its own `at`; a longer one's off is held and sent, at its
/// own offset, in the first step whose horizon reaches it; a new note on
/// the same key replaces the held off; everything held goes with its
/// context, and every channel it played on stops.
#[test]
fn a_notes_off_leaves_within_the_horizon_and_sound_with_its_context() {
    let mut host = host();
    let synth = start(&mut host, 2, 13, 0);
    let _ = host.take_batch(1, &[]);
    assert_eq!(call(&mut host, Op::SYNTH_NOTE, &[synth, 2, 60, 90, 50, 30]), Reply::Undefined);
    assert_eq!(
        sound(&host.take_batch(2, &[])),
        vec![
            SoundOperation::Midi { local: 1, status: 0x91, data1: 60, data2: 90, at: 30 },
            SoundOperation::Midi { local: 1, status: 0x81, data1: 60, data2: 64, at: 80 },
        ]
    );
    // Two seconds: the off is held, due at 20,000 tenths after the step's time.
    let length = 2 * i32::from(MOST_AT);
    assert_eq!(call(&mut host, Op::SYNTH_NOTE, &[synth, 1, 62, 90, length, 0]), Reply::Undefined);
    assert_eq!(sound(&host.take_batch(3, &[])), vec![SoundOperation::Midi { local: 1, status: 0x90, data1: 62, data2: 90, at: 0 }]);
    let due = u64::try_from(length).unwrap();
    let released = due - u64::from(MOST_AT);
    let tick = released * TICKS_PER_SECOND / (1000 * u64::from(AT_UNITS_PER_MS));
    assert_eq!(host.next_due(ContextId::Page), Some(tick));
    host.begin_step(tick - 1);
    assert_eq!(sound(&host.take_batch(4, &[])), Vec::new());
    host.begin_step(tick);
    let ahead = u16::try_from(due - tick * 1000 * u64::from(AT_UNITS_PER_MS) / TICKS_PER_SECOND).unwrap();
    assert_eq!(sound(&host.take_batch(5, &[])), vec![SoundOperation::Midi { local: 1, status: 0x80, data1: 62, data2: 64, at: ahead }]);
    // The same key struck again while its off is held: one off, the new note's.
    host.begin_callback(ContextId::Page, Some(EventKind::TIMER), 0);
    assert_eq!(call(&mut host, Op::SYNTH_NOTE, &[synth, 1, 64, 90, length, 0]), Reply::Undefined);
    assert_eq!(call(&mut host, Op::SYNTH_NOTE, &[synth, 1, 64, 90, length, 0]), Reply::Undefined);
    assert_eq!(host.audio.pending_notes.len(), 1);
    // A note still held when its context ends is forgotten with the
    // device, and every channel the context played on stopped.
    assert_eq!(call(&mut host, Op::SOUND_PLAY, &[0, 1, 100, 0, FADE, 0, 0]), Reply::Int(0));
    let _ = host.take_batch(6, &[]);
    host.close(ContextId::Page);
    let stop = |channel: u8| SoundOperation::Stop { channel, fade_ms: neoteletext_audio::MIN_FADE_MS, at: 0 };
    assert_eq!(sound(&host.take_batch(7, &[])), vec![stop(0), stop(2)]);
    host.begin_step(tick * 4);
    assert_eq!(sound(&host.take_batch(8, &[])), Vec::new());
}

/// DEC-7746 items 1 and 2 (TODO-7757 steps 1 and 2): sound needs no
/// press of the viewer's, and a context's held note offs leave, at most
/// the horizon ahead, when its scripts pause for a hidden tab, so the
/// devices that keep sounding leave no note hanging. On the old code a
/// context opened without the press flag sent nothing.
#[test]
fn sound_needs_no_press_and_a_pause_sends_the_held_offs() {
    let mut host = Host::new();
    let mut open = opening(ContextId::Page);
    open.flags = ContextFlags::default();
    host.open(open, 10);
    host.begin_step(0);
    host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
    let synth = start(&mut host, 1, 15, 0);
    assert_eq!(call(&mut host, Op::SYNTH_NOTE, &[synth, 1, 60, 100, 3 * i32::from(MOST_AT), 0]), Reply::Undefined);
    let sent = sound(&host.take_batch(1, &[]));
    assert!(matches!(sent.as_slice(), [SoundOperation::LocalStart { local: 1, code: 15, .. }, SoundOperation::Midi { status: 0x90, .. }]), "{sent:?}");
    host.sound_pausing();
    assert_eq!(sound(&host.take_batch(2, &[])), vec![SoundOperation::Midi { local: 1, status: 0x80, data1: 60, data2: 64, at: MOST_AT }]);
    assert!(host.audio.pending_notes.is_empty());
}

/// Section 10.1 rule 7 (the security review's finding S-06, TODO-7272):
/// with the shared core's tables filled as far as the host's bytes allow
/// (they have no count of their own, REQ-7743), the bytes the host holds
/// for the container and one step's output are within their named
/// bounds.
#[test]
fn with_every_table_full_the_host_holds_no_more_than_its_bounds() {
    let mut host = host();
    for context in [PAGE, CHANNEL_CONTEXT] {
        while matches!(host.call(context, Op::TIMER.number(), &[1, 1], Payload::None), Reply::Int(_)) {
            if host.state_bytes() > MAX_HOST_STATE_BYTES / 4 {
                break;
            }
        }
        for kind in EventKind::ALL {
            host.call(context, Op::LISTEN.number(), &[0, kind.1.number(), 1], Payload::None);
            host.call(context, Op::LISTEN.number(), &[-1, kind.1.number(), 1], Payload::None);
        }
        for _ in 0..1_000 {
            if let Reply::Int(scope) = host.call(context, Op::SCOPE_BEGIN.number(), &[], Payload::None) {
                host.call(context, Op::SCOPE_LEAVE.number(), &[scope], Payload::None);
            }
        }
    }
    let value = "1".repeat(16_384);
    for index in 0.. {
        let key = format!("{index:064}");
        let set = host.call(PAGE, Op::SHARED_SET.number(), &[64], Payload::Text(format!("{key}{value}").as_bytes()));
        if set != Reply::Undefined || host.state_bytes() > MAX_HOST_STATE_BYTES / 2 {
            break;
        }
    }
    let line = "\u{10FFFF}".repeat(MAX_LOG_CHARS);
    for _ in 0..MAX_LOG_LINES * 2 {
        call_text(&mut host, Op::LOG, &[1], &line);
    }
    call_text(&mut host, Op::TITLE, &[], &"t".repeat(MAX_TITLE_BYTES));
    host.begin_callback(ContextId::Page, Some(EventKind::KEY_DOWN), 0);
    call_text(&mut host, Op::NAVIGATE, &[], &format!("https://e.test/{}", "a".repeat(MAX_URL_BYTES - 15)));
    assert!(host.navigate.is_some() && host.title.is_some() && host.log.len() == MAX_LOG_LINES - 1);
    let synth = start(&mut host, 0, 13, 0);
    for tick in 0..TICKS_PER_SECOND {
        host.begin_callback(ContextId::Page, Some(EventKind::TIMER), 0);
        for _ in 0..SOUND_COMMAND_BUDGET {
            call(&mut host, Op::SYNTH_NOTE, &[synth, 1, 60, 100, i32::try_from(MOST_NOTE_LENGTH_MS).unwrap(), 0]);
        }
        assert!(host.batch_bytes() <= MAX_BATCH_BYTES, "one step's output is {} bytes", host.batch_bytes());
        assert!(host.state_bytes() <= MAX_HOST_STATE_BYTES, "the host holds {} bytes", host.state_bytes());
        if tick + 1 < TICKS_PER_SECOND {
            // The log, title and navigation stay staged; the sound leaves.
            host.sound.clear();
            host.sound_step = 0;
            host.begin_step(tick + 1);
        }
    }
    assert!(!host.audio.pending_notes.is_empty(), "the held note offs were not filled");
    assert!(host.state_bytes() > MAX_HOST_STATE_BYTES / 2, "the tables were not filled");
}

/// The same rule, at the bounds themselves: lowered so that the shared
/// core's small tables can reach them, a call that would pass
/// `MAX_HOST_STATE_BYTES` or `MAX_BATCH_BYTES` throws naming it and
/// changes nothing.
#[test]
fn a_call_past_the_host_state_or_batch_bound_is_refused_by_name() {
    let mut host = host();
    let held = host.state_bytes();
    host.set_limits_for_test(held + 600, 300);
    let set = |host: &mut Host, key: &str, value: &str| call_text(host, Op::SHARED_SET, &[i32::try_from(key.len()).unwrap()], &format!("{key}{value}"));
    assert_eq!(set(&mut host, "a", &"1".repeat(100)), Reply::Undefined);
    refuses(&mut host, "MAX_HOST_STATE_BYTES", |host| set(host, "b", &"1".repeat(500)));
    refuses(&mut host, "MAX_BATCH_BYTES", |host| call_text(host, Op::NAVIGATE, &[], &format!("{CHANNEL}{}", "a".repeat(300))));
    let mut host = self::host();
    let held = host.state_bytes();
    host.set_limits_for_test(held + 100, MAX_BATCH_BYTES);
    refuses(&mut host, "MAX_HOST_STATE_BYTES", |host| call_text(host, Op::TITLE, &[], &"t".repeat(MAX_TITLE_BYTES)));
    let mut made = 0;
    while matches!(call(&mut host, Op::TIMER, &[1, 0]), Reply::Int(_)) {
        made += 1;
    }
    assert!(made * size_of::<Timer>() <= 100);
    // With not a byte of room left, nothing that holds anything is taken.
    let held = host.state_bytes();
    host.set_limits_for_test(held, MAX_BATCH_BYTES);
    refuses(&mut host, "MAX_HOST_STATE_BYTES", |host| call(host, Op::TIMER, &[1, 0]));
    refuses(&mut host, "MAX_HOST_STATE_BYTES", |host| call(host, Op::LISTEN, &[0, EventKind::TICK.number(), 1]));
    refuses(&mut host, "MAX_HOST_STATE_BYTES", |host| call(host, Op::SCOPE_BEGIN, &[]));
    refuses(&mut host, "MAX_HOST_STATE_BYTES", |host| call(host, Op::SOUND_STOP, &[0, MIN_FADE_MS, 0]));
}

#[test]
fn the_budget_report_names_every_entry_with_its_limit() {
    let mut host = host();
    call(&mut host, Op::TIMER, &[5, 0]);
    let Reply::Text(json) = call(&mut host, Op::BUDGET, &[]) else { panic!("no budget") };
    // Each figure is its bound by name; timers and listeners have none of
    // their own (REQ-7743), so their limit is null.
    let requests = web::limits::MAX_REQUESTS_IN_FLIGHT + web::limits::MAX_REQUESTS_QUEUED;
    let sockets = web::limits::MAX_SOCKETS + web::limits::MAX_EVENT_STREAMS;
    let heap = QUICKJS_HEAP_BYTES.unsigned_abs();
    for entry in [
        format!("\"scriptBytes\":{{\"used\":200,\"limit\":{MAX_SCRIPT_BYTES},"),
        format!("\"heapBytes\":{{\"used\":0,\"limit\":{heap},"),
        "\"timers\":{\"used\":1,\"limit\":null,".to_owned(),
        "\"listeners\":{\"used\":0,\"limit\":null,".to_owned(),
        format!("\"requests\":{{\"used\":0,\"limit\":{requests},"),
        format!("\"sockets\":{{\"used\":0,\"limit\":{sockets},"),
        format!("\"soundCommands\":{{\"used\":0,\"limit\":{SOUND_COMMAND_BUDGET},"),
        format!("\"meteredValues\":{{\"used\":0,\"limit\":{MAX_WATCHED},"),
        format!("\"scheduledBytes\":{{\"used\":0,\"limit\":{MOST_SCHEDULED_BYTES},"),
        // No share told yet: the page runner's, whose limit is null (section
        // 3.7, 3.5.11).
        "\"renderShare\":{\"used\":0,\"limit\":null,".to_owned(),
        format!("\"callbackPercent\":{{\"used\":0,\"limit\":{PERCENT},"),
        format!("\"callbackPercentMax\":{{\"used\":0,\"limit\":{PERCENT},"),
        format!("\"stepPercentMax\":{{\"used\":0,\"limit\":{PERCENT},"),
        format!("\"secondPercent\":{{\"used\":0,\"limit\":{PERCENT},"),
        "\"slowedSteps\":{\"used\":0,\"limit\":null,".to_owned(),
        format!("\"batchBytes\":{{\"used\":0,\"limit\":{MAX_BATCH_BYTES},"),
        format!("\"failures\":{{\"used\":0,\"limit\":{MAX_CONSECUTIVE_FAILURES},"),
    ] {
        assert!(json.contains(&entry), "{entry} is not in {json}");
    }
    assert!(json.contains(&format!("\"hostBytes\":{{\"used\":{},\"limit\":{MAX_HOST_STATE_BYTES},", host.state_bytes())));
}

/// Section 3.7 (DEC-7732 version 5 item 2): every entry carries its unit
/// and where its limit comes from, and the sound's, the renderer's and the
/// components' entries are in groups of those names. The code before it
/// gave a flat object of `{used, limit}` alone.
#[test]
fn the_budget_report_gives_each_entry_its_unit_and_source_in_its_group() {
    let mut host = host();
    let Reply::Text(json) = call(&mut host, Op::BUDGET, &[]) else { panic!("no budget") };
    let script = format!(
        "{{\"scriptBytes\":{{\"used\":200,\"limit\":{MAX_SCRIPT_BYTES},\"unit\":\"bytes\",\"source\":{{\"kind\":\"host\",\"reference\":\"MAX_SCRIPT_BYTES\"}}}},"
    );
    assert!(json.starts_with(&script), "{json}");
    let sound = format!("\"sound\":{{\"soundCommands\":{{\"used\":0,\"limit\":{SOUND_COMMAND_BUDGET},\"unit\":\"operations\",\"source\":{{\"kind\":\"host\",");
    assert!(json.contains(&sound), "{json}");
    assert!(json.contains("\"renderer\":{") && json.contains("\"components\":{\"components\":{\"used\":0,"), "{json}");
    assert!(!json.contains("\"soundCommands\":{\"used\":0,\"limit\":512}"), "a flat entry with neither unit nor source: {json}");
}

/// Section 3.7's `renderShare` (DEC-7888): the share a step carried is
/// the entry's, its fair share the limit.
#[test]
fn the_render_share_told_is_the_budgets_entry() {
    let mut host = host();
    host.render_share(protocol::sound::RenderShare { used_percent: 81, fair_percent: 70 });
    let Reply::Text(json) = call(&mut host, Op::BUDGET, &[]) else { panic!("no budget") };
    assert!(json.contains("\"renderShare\":{\"used\":81,\"limit\":70,"), "{json}");
}

#[test]
fn failures_in_a_row_stop_the_context_and_a_success_starts_the_count_again() {
    let mut host = host();
    for _ in 0..MAX_CONSECUTIVE_FAILURES - 1 {
        assert!(!host.count_failure(ContextId::Page, true));
    }
    assert!(!host.count_failure(ContextId::Page, false));
    for _ in 0..MAX_CONSECUTIVE_FAILURES - 1 {
        assert!(!host.count_failure(ContextId::Page, true));
    }
    assert!(host.runs(ContextId::Page));
    assert!(host.count_failure(ContextId::Page, true));
    assert!(!host.runs(ContextId::Page) && host.runs(ContextId::Channel));
    let states = host.take_batch(1, &[]).state.unwrap();
    assert_eq!(
        states.iter().map(|state| (state.context, state.stopped, state.failures)).collect::<Vec<_>>(),
        vec![(ContextId::Channel, None, 0), (ContextId::Page, Some(FailReason::Failures), 16)]
    );
}

/// Gap M5: a script's device is given MIDI's timing clock, start,
/// continue and stop, both data bytes 0, where its family takes them
/// (synth60's arpeggio, S106-42), and refused them where it does not
/// (synth106, S106-30) or with a data byte. Gap M7: a synth7 32-voice dump
/// is taken whole as the device's bank (S7-41), and a message past the
/// family's largest is refused.
#[test]
fn the_arpeggios_clock_and_a_synth7_bank_reach_their_devices() {
    use neoteletext_audio_instruments::synth7::interface::Patch;
    use neoteletext_audio_instruments::synth7::sysex::bank_dump;
    let mut host = host();
    let synth60 = start(&mut host, 0, 14, 1);
    let synth106 = start(&mut host, 1, 14, 0);
    let synth7 = start(&mut host, 2, 13, 0);
    assert_eq!(call(&mut host, Op::SYNTH_MIDI, &[synth60, 0xFA, 0, 0, 0]), Reply::Undefined);
    assert_eq!(call(&mut host, Op::SYNTH_MIDI, &[synth60, 0xF8, 0, 0, 10]), Reply::Undefined);
    mistypes(&mut host, |host| call(host, Op::SYNTH_MIDI, &[synth106, 0xF8, 0, 0, 0]));
    mistypes(&mut host, |host| call(host, Op::SYNTH_MIDI, &[synth60, 0xF8, 1, 0, 0]));
    mistypes(&mut host, |host| call(host, Op::SYNTH_MIDI, &[synth60, 0xFE, 0, 0, 0]));
    let bank = bank_dump(&[Patch::DEFAULT; 32]);
    assert_eq!(call_bytes(&mut host, Op::SYNTH_SYSEX, &[synth7, 0, 1, 0], &bank[1..]), Reply::Undefined);
    let sent = sound(&host.take_batch(1, &[]));
    let local = |id: i32| u16::try_from(id).unwrap();
    assert!(sent.contains(&SoundOperation::Midi { local: local(synth60), status: 0xFA, data1: 0, data2: 0, at: 0 }), "{sent:?}");
    assert!(sent.contains(&SoundOperation::Midi { local: local(synth60), status: 0xF8, data1: 0, data2: 0, at: 10 }), "{sent:?}");
    assert!(sent.contains(&SoundOperation::SystemExclusive { local: local(synth7), bytes: bank[1..].to_vec(), at: 0 }), "the whole dump");
    // One byte past synth7's largest message, and past synth8's 256.
    let mut longer = bank[1..bank.len() - 1].to_vec();
    longer.extend([0, 0xF7]);
    refuses(&mut host, "MOST_MESSAGE_BYTES", |host| call_bytes(host, Op::SYNTH_SYSEX, &[synth7, 0, 1, 0], &longer));
    let synth8 = start(&mut host, 3, 17, 0);
    let mut past = vec![0x41; 255];
    past.push(0xF7);
    refuses(&mut host, "MOST_MESSAGE_BYTES", |host| call_bytes(host, Op::SYNTH_SYSEX, &[synth8, 0, 1, 0], &past));
}

/// A page may hold tens of mebibytes in the host (DEC-8338 item 4: memory
/// bounds sized for machines with gigabytes): 48 MiB of shared values,
/// twice the 24 MiB the bound was, are taken, and the store is still held
/// to `MAX_HOST_STATE_BYTES` past them.
#[test]
fn a_page_holds_tens_of_mebibytes_in_the_host() {
    /// One value, a little under one host call's payload.
    const VALUE_BYTES: usize = 200_000;
    /// The values set: 48 MiB of them.
    const VALUES: usize = 48 * 1024 * 1024 / VALUE_BYTES;
    let mut host = host();
    let value = "1".repeat(VALUE_BYTES);
    let set = |host: &mut Host, key: &str| call_text(host, Op::SHARED_SET, &[i32::try_from(key.len()).unwrap()], &format!("{key}{value}"));
    for index in 0..VALUES {
        assert_eq!(set(&mut host, &format!("k{index}")), Reply::Undefined, "value {index} of {VALUES} refused at {} bytes", host.state_bytes());
    }
    let mut more = VALUES;
    while matches!(set(&mut host, &format!("k{more}")), Reply::Undefined) {
        more += 1;
    }
    assert!(host.state_bytes() <= MAX_HOST_STATE_BYTES);
    refuses(&mut host, "MAX_HOST_STATE_BYTES", |host| set(host, "one-more"));
}
