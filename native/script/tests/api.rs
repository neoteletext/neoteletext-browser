//! The shared core of the API `nt` as a script sees it (script-api.md
//! sections 3 and 4): each test runs JavaScript in the container and
//! reads what it logged and what its batches hold.
mod common;

use common::{
    Opens as _, all_lines, assert_checks, claim, container, ints_event, key, lines, opening, page, plain_event, run, script, text_event, tick, view,
    with_events,
};
use neoteletext_script::ops::{KeyBit, NavigateCause, PointerAction};
use protocol::script::batch::SoundOperation;
use protocol::script::{ContextId, EventKind, FailReason, FaultReport, Refusal, SoundReport, Step, StepFlags};

/// Section 10.1: the prelude takes the host's functions and leaves no
/// name of its own in the script's realm; section 3.3: `nt` is frozen and
/// says what it is; departures D13 and D14 and DEC-7282 item 11: no
/// shared memory, no threads; DEC-7287 (this session): no `WeakRef`.
#[test]
fn the_realm_holds_nt_and_none_of_the_hosts_own_names() {
    let mut container = page(&script(
        r#"
        for (const name of ["__host", "__setDispatch", "__setRejection", "SharedArrayBuffer", "Atomics", "WeakRef", "FinalizationRegistry",
                            "OP", "EV", "INFO", "BOUND", "host", "core", "dispatch", "things"]) {
          equal("no " + name, typeof globalThis[name], "undefined");
          let reached = true;
          try { eval(name); } catch (error) { reached = false; }
          check("no binding " + name, !reached);
        }
        check("nt is frozen", Object.isFrozen(nt) && Object.isFrozen(Object.getPrototypeOf(nt)));
        equal("version", nt.version, 3);
        equal("level", nt.level, "page");
        equal("channel", nt.channel.url, "https://example.test/chan/");
        equal("channel title", nt.channel.title, "Example");
        check("channel is frozen", Object.isFrozen(nt.channel));
        equal("page number", nt.page.number, "100");
        equal("page subpage", nt.page.subpage, null);
        equal("page renderer", nt.page.renderer, "teletext");
        equal("page url", nt.page.url, "https://example.test/chan/100.tti");
        nt.page.title = "Scores";
        equal("page title", nt.page.title, "Scores");
        throws("title bound", RangeError, "MAX_TITLE_BYTES: ", () => { nt.page.title = "t".repeat(256); });
        equal("hidden", nt.hidden, false);
        equal("now", nt.now(), 0);
        check("nt is an EventTarget", nt instanceof EventTarget);
        equal("strict", (function () { return this; })(), undefined);
        throws("strict assignment", ReferenceError, "", () => { undeclared = 1; });
        throws("nt cannot be replaced", TypeError, "", () => { globalThis.nt = {}; });
        equal("atob", atob(btoa("teletext")), "teletext");
        check("queueMicrotask", typeof queueMicrotask === "function");
        done();
        "#,
    ));
    let batch = container.step(&tick(1, 0)).unwrap();
    assert_checks(&lines(&batch), 50);
    assert_eq!(batch.title.as_deref(), Some("Scores"));
}

/// Section 3.3 and DOM: listeners in order, once, removal, duplicates,
/// `stopImmediatePropagation`, `handleEvent`, `signal`; a script's own
/// events dispatch, the host's cannot be forged.
#[test]
fn event_targets_follow_dom() {
    let mut container = page(&script(
        r#"
        const target = new EventTarget();
        const seen = [];
        const first = (event) => seen.push("first:" + event.type);
        target.addEventListener("go", first);
        target.addEventListener("go", first);
        target.addEventListener("go", { handleEvent(event) { seen.push("object"); } });
        target.addEventListener("go", () => seen.push("once"), { once: true });
        const event = new CustomEvent("go", { detail: 7, cancelable: true });
        equal("not cancelled", target.dispatchEvent(event), true);
        target.dispatchEvent(new Event("go"));
        equal("order", seen.join(","), "first:go,object,once,first:go,object");
        equal("detail", event.detail, 7);
        equal("isTrusted", event.isTrusted, false);
        equal("target", event.target, target);
        target.removeEventListener("go", first);
        seen.length = 0;
        target.addEventListener("go", (e) => { seen.push("stop"); e.stopImmediatePropagation(); e.preventDefault(); });
        target.addEventListener("go", () => seen.push("never"));
        equal("cancelled", target.dispatchEvent(new Event("go", { cancelable: true })), false);
        equal("not cancelable", target.dispatchEvent(new Event("go")), true);
        equal("stopped", seen.join(","), "object,stop,object,stop");
        const controller = new AbortController();
        let heard = 0;
        target.addEventListener("abortable", () => heard++, { signal: controller.signal });
        target.dispatchEvent(new Event("abortable"));
        controller.abort();
        target.dispatchEvent(new Event("abortable"));
        equal("signal removes", heard, 1);
        equal("aborted", controller.signal.aborted, true);
        check("abort reason", controller.signal.reason instanceof DOMException && controller.signal.reason.name === "AbortError");
        throws("throwIfAborted", DOMException, "", () => controller.signal.throwIfAborted());
        equal("AbortSignal.abort", AbortSignal.abort("why").reason, "why");
        equal("any", AbortSignal.any([new AbortController().signal, AbortSignal.abort(3)]).reason, 3);
        throws("no signal by hand", TypeError, "", () => new AbortSignal());
        // A script cannot forge the host's events (section 3.3).
        for (const type of ["keydown", "pointerdown", "tick", "navigate", "close", "error"]) {
          throws("forged " + type, TypeError, "'" + type + "' is an event only the host raises", () => nt.dispatchEvent(new Event(type)));
        }
        let own = 0;
        nt.addEventListener("score", (e) => own += e.detail);
        nt.dispatchEvent(new CustomEvent("score", { detail: 5 }));
        equal("own event on nt", own, 5);
        throws("not an event", TypeError, "", () => target.dispatchEvent({ type: "go" }));
        done();
        "#,
    ));
    assert_checks(&lines(&container.step(&tick(1, 0)).unwrap()), 23);
}

/// Section 3.3 and departures D12 to D14: timers are rounded up to ticks,
/// the least is one tick; all time is given to the tick.
#[test]
fn timers_and_clocks_keep_to_the_tick() {
    let mut container = page(&script(
        r#"
        const fired = [];
        const at = (name) => () => fired.push(name + "@" + nt.now());
        setTimeout(at("zero"), 0);
        setTimeout(at("sixteen"), 16);
        setTimeout(at("seventeen"), 17);
        setTimeout(at("fifty"), 50);
        setTimeout((a, b) => fired.push("args:" + a + b), 1, "x", "y");
        const cancelled = setTimeout(at("cancelled"), 1);
        clearTimeout(cancelled);
        clearTimeout(cancelled);
        clearTimeout(123456);
        clearTimeout("not a timer");
        let count = 0;
        const every = setInterval(() => { fired.push("every@" + nt.now()); if (++count === 3) clearInterval(every); }, 20);
        throws("string handler", TypeError, "a timer's handler is a function", () => setTimeout("fired.push('evaluated')", 1));
        // HTML's timeout is a WebIDL long: ToInt32 wraps a longer delay,
        // and a negative one is 0, so no delay is refused.
        const longest = setTimeout(() => {}, 2147483647);
        clearTimeout(longest);
        clearTimeout(setTimeout(() => {}, 2147483648));
        const before = [Date.now(), performance.now()];
        let spin = 0; for (let i = 0; i < 20000; i++) spin += i;
        equal("Date does not move in a callback", Date.now(), before[0]);
        equal("performance.now does not move in a callback", performance.now(), before[1]);
        equal("performance.now starts at 0", before[1], 0);
        equal("the epoch", before[0], 1800000000000);
        equal("timeOrigin", performance.timeOrigin, 1800000000000);
        equal("the zone", new Date().getTimezoneOffset(), -600);
        equal("local hours", new Date(0).getHours(), 10);
        setTimeout(() => {
          equal("fired", fired.join(" "), "zero@1 sixteen@1 args:xy seventeen@2 every@2 fifty@3 every@4 every@6");
          equal("Date at tick 9", Date.now(), 1800000000150);
          equal("performance at tick 9", performance.now(), 150);
          // Past the withdrawn count of 32: timers are held by their bytes.
          const held = [];
          for (let i = 0; i < 1000; i++) held.push(setTimeout(() => {}, 1000));
          equal("a thousand timers", nt.budget().timers.used, 1000);
          equal("timers have no count of their own", nt.budget().timers.limit, null);
          held.forEach(clearTimeout);
          done();
        }, 150);
        "#,
    ));
    let batches = run(&mut container, 0, 11);
    assert_checks(&all_lines(&batches), 13);
    // The state says when the decoder must wake: the earliest timer.
    let first = batches[0].as_ref().unwrap();
    assert_eq!(view(first).states[0].next_due, Some(1));
}

/// Sections 4.1 to 4.3: host events arrive as DOM events with their
/// fields; the verdict says whether the default was cancelled and whether
/// a listener heard it; only what the manifest claimed is ever given.
#[test]
fn input_events_reach_their_listeners_and_answer_with_verdicts() {
    let mut container = page(&script(
        r#"
        const seen = [];
        nt.addEventListener("keydown", (e) => {
          seen.push(["keydown", e.key, e.repeat, e.shiftKey, e.ctrlKey, e.altKey, e.metaKey, e.isTrusted, e.cancelable, nt.keys.down(e.key), nt.keys.pressed(e.key), e instanceof KeyboardEvent, "code" in e].join());
          if (e.key === "Enter") e.preventDefault();
        });
        nt.addEventListener("keyup", (e) => { seen.push(["keyup", e.key, e.lost, e.cancelable, nt.keys.down(e.key)].join()); e.preventDefault(); });
        nt.addEventListener("text", (e) => seen.push(["text", e.data, e instanceof NtTextEvent].join()));
        nt.addEventListener("pointerdown", (e) => {
          const p = nt.pointer;
          seen.push(["pointerdown", e.x, e.y, e.button, e.buttons, e.pointerId, e.pointerType, e.isPrimary, e.localX, e.localY, e.things.length, e.target === nt, p.x, p.y, p.buttons, p.inside, p.target, "pressure" in e].join());
        });
        nt.addEventListener("pointermove", (e) => seen.push(["pointermove", e.x, e.y].join()));
        nt.addEventListener("wheel", (e) => seen.push(["wheel", e.deltaX, e.deltaY, e.x, e.y, e.localX, e.localY, e.pointerId, e.pointerType, e.row, e.column].join()));
        nt.addEventListener("focus", () => seen.push("focus"));
        nt.addEventListener("blur", () => seen.push("blur"));
        let ticks = 0;
        nt.addEventListener("tick", (e) => { if (ticks++ === 0) seen.push(["tick", e.tick, e.missed, e instanceof NtTickEvent].join()); });
        setTimeout(() => {
          equal("events", seen.join(" | "), [
            "tick,0,0,true",
            "keydown,Enter,false,true,false,false,false,true,true,true,true,true,false",
            "keydown,a,true,false,true,false,false,true,true,true,false,true,false",
            "keyup,Enter,false,false,false",
            "text,héllo,true",
            "pointerdown,12,7,1,2,5,touch,true,3,4,0,true,12,7,2,true,,false",
            "pointermove,13,8",
            "wheel,0.25,-3.25,12,7,2,3,1,mouse,7,12",
            "focus", "blur",
          ].join(" | "));
          done();
        }, 30);
        "#,
    ));
    assert_eq!(container.step(&tick(1, 0)).unwrap().verdicts, None);
    let pointer = |action: PointerAction, extra: i32, x, y| ints_event(EventKind::Pointer, [action.number() | extra, x, y, 0], &[5, 2, 3, 4]);
    let events = vec![
        key(EventKind::KeyDown, "Enter", KeyBit::SHIFT.number()),
        key(EventKind::KeyDown, "a", KeyBit::CTRL.number() | KeyBit::REPEAT_OR_LOST.number()),
        // A key the manifest did not claim is never given to the script.
        key(EventKind::KeyDown, "q", 0),
        key(EventKind::KeyUp, "Enter", 0),
        text_event(EventKind::Text, [0; 4], "héllo"),
        // Button 1, a touch (type 1 in bits 8 and 9), the primary pointer (bit 10).
        pointer(PointerAction::DOWN, (1 << 4) | (1 << 8) | (1 << 10), 12, 7),
        pointer(PointerAction::MOVE, 0, 13, 8),
        // Section 4.2 (TODO-7978 item 2): in 1/120ths of a step, a quarter
        // across and three and a quarter up, with the pointer's number, its
        // cell and its place within the thing hit.
        ints_event(EventKind::Wheel, [30, -390, 0, 0], &[1, 12, 7, 2, 3]),
        plain_event(EventKind::Focus, [0; 4]),
        plain_event(EventKind::Blur, [0; 4]),
    ];
    let batch = container.step(&with_events(2, 1, events)).unwrap();
    // Bit 0: the default was cancelled; bit 1: a listener heard it. A
    // keyup's default cannot be cancelled whatever its listener calls.
    assert_eq!(view(&batch).verdicts, vec![3, 2, 0, 2, 2, 2, 2, 2, 2, 2]);
    let batches = run(&mut container, 2, 40);
    assert_checks(&all_lines(&batches), 1);
}

/// Section 4.5: an input event goes to the page context and then the
/// channel context; neither can blind the other; either can cancel.
/// Section 3.1: two realms that share nothing a script can reach.
/// Section 3.6: the shared store, and `sharedchange` in the same step.
#[test]
fn two_contexts_share_only_the_store() {
    let mut container = container();
    let mut channel = opening(ContextId::Channel);
    claim(&mut channel, &["Enter", "a"]);
    container
        .open_with(
            channel,
            script(
                r#"
                globalThis.channelOnly = 1;
                Array.prototype.poisoned = "by the channel";
                equal("level", nt.level, "channel");
                equal("no page before pageshow", nt.page, null);
                nt.addEventListener("pageshow", (e) => {
                  console.log("channel pageshow " + e.page.number + " " + e.page.subpage + " " + e.page.renderer + " " + nt.page.number);
                  try { nt.page.title = "x"; console.error("FAIL the channel set the title"); } catch (error) { check("title refused", error instanceof TypeError); }
                });
                nt.addEventListener("keydown", (e) => { console.log("channel keydown " + e.key + " " + e.target); if (e.key === "a") e.preventDefault(); });
                nt.addEventListener("sharedchange", (e) => console.log("channel sharedchange " + e.key + "=" + JSON.stringify(nt.shared.get(e.key))));
                nt.addEventListener("pagehide", (e) => { console.log("channel pagehide " + e.page.number + " " + e.page.url + " " + e.page.renderer); done(); });
                "#,
            )
            .as_bytes(),
        )
        .unwrap();
    let mut page = opening(ContextId::Page);
    claim(&mut page, &["Enter"]);
    container
        .open_with(
            page,
            script(
                r#"
                equal("the channel's globals are not here", typeof channelOnly, "undefined");
                equal("the channel's prototypes are not here", [].poisoned, undefined);
                nt.addEventListener("keydown", (e) => {
                  console.log("page keydown " + e.key);
                  e.stopPropagation(); e.stopImmediatePropagation();
                  nt.shared.set("score", { n: 3, list: [1, "two"] });
                  equal("read back", JSON.stringify(nt.shared.get("score")), '{"n":3,"list":[1,"two"]}');
                  check("a fresh copy each time", nt.shared.get("score") !== nt.shared.get("score"));
                  equal("keys", nt.shared.keys().join(), "score");
                  throws("not JSON", TypeError, "a shared value", () => nt.shared.set("f", () => 1));
                  // Past the withdrawn 64-byte key and 16,384-byte value.
                  nt.shared.set("long".repeat(17), "x".repeat(16384));
                  equal("a long value", nt.shared.get("long".repeat(17)).length, 16384);
                  nt.shared.delete("long".repeat(17));
                  equal("missing", nt.shared.get("missing"), undefined);
                  done();
                });
                nt.addEventListener("sharedchange", () => console.error("FAIL the writer was told of its own change"));
                "#,
            )
            .as_bytes(),
        )
        .unwrap();
    let show = text_event(EventKind::PageShow, [0x100, 0, 1, 0], "https://example.test/chan/100.tti");
    let hide = plain_event(EventKind::PageHide, [0x100, 0, 0, 0]);
    let batch = container.step(&with_events(1, 0, vec![show, key(EventKind::KeyDown, "Enter", 0), key(EventKind::KeyDown, "a", 0), hide])).unwrap();
    let log = lines(&batch);
    let order: Vec<&str> = log.iter().map(String::as_str).filter(|line| line.starts_with("page ") || line.starts_with("channel ")).collect();
    let long_key = format!("channel sharedchange {}=undefined", "long".repeat(17));
    assert_eq!(
        order,
        vec![
            "channel pageshow 100 null teletext 100",
            "page keydown Enter",
            // In the same step, after the callback that made the change.
            "channel sharedchange score={\"n\":3,\"list\":[1,\"two\"]}",
            // A key set and deleted in the callback: told once, as it is now.
            long_key.as_str(),
            // The page stopped propagation; the channel context still hears it, with no target.
            "channel keydown Enter null",
            // The page did not claim "a"; the channel did, and cancels it.
            "channel keydown a null",
            // Section 4.2: the same fields as pageshow's (the audit of 13
            // December 2026: it had no url or renderer).
            "channel pagehide 100 https://example.test/chan/100.tti teletext",
        ]
    );
    // Enter: heard, not cancelled. "a": cancelled by the channel context.
    assert_eq!(view(&batch).verdicts, vec![2, 2, 3, 2]);
    assert_checks(&log, 11);
}

/// Section 3.1's table: a page context ends with one handling of `close`,
/// its timers and listeners go with it, its realm is freed, and the next
/// page starts with nothing carried across; the channel context lives on.
#[test]
fn a_page_context_ends_and_another_begins_with_nothing_carried() {
    let mut container = container();
    let mut channel = opening(ContextId::Channel);
    claim(&mut channel, &[]);
    container.open_with(channel, b"let ticks = 0; nt.addEventListener('tick', () => { if (++ticks === 5) console.log('channel still ticking'); });").unwrap();
    let mut first = opening(ContextId::Page);
    claim(&mut first, &[]);
    container
        .open_with(
            first,
            br#"globalThis.big = new Uint8Array(8 * 1024 * 1024).fill(1);
            globalThis.carried = "from the first page";
            setInterval(() => console.error("FAIL a closed page's timer fired"), 2);
            nt.addEventListener("tick", () => console.error("FAIL a closed page's listener ran"));
            let closes = 0;
            nt.addEventListener("close", (e) => { console.log("closing " + (++closes) + " " + e.cancelable); nt.shared.set("left", nt.page.number); });"#,
        )
        .unwrap();
    assert!(matches!(container.open_with(opening(ContextId::Page), b";"), Err(neoteletext_script::LinkError::Context(_))), "a context opened twice");
    let (_, heap_with_page) = container.memory();
    assert!(heap_with_page > 8 * 1024 * 1024, "the page's 8 MiB are not in the heap: {heap_with_page}");
    container.close(ContextId::Page);
    assert!(!container.is_open(ContextId::Page) && container.is_open(ContextId::Channel));
    let (_, heap_after) = container.memory();
    assert!(heap_after < heap_with_page - 8 * 1024 * 1024 + 64 * 1024, "the realm was not freed: {heap_with_page} then {heap_after}");
    let mut second = opening(ContextId::Page);
    second.page = 0x200;
    second.seed = [7; 32];
    container
        .open_with(
            second,
            b"console.log('second page sees ' + typeof carried + ' ' + typeof big + ' ' + nt.page.number + ' ' + nt.now() + ' ' + nt.shared.get('left'));",
        )
        .unwrap();
    let log = all_lines(&run(&mut container, 0, 8));
    assert_eq!(log.iter().filter(|line| line.contains("FAIL")).count(), 0, "{log:#?}");
    assert_eq!(log.iter().filter(|line| line.starts_with("closing")).collect::<Vec<_>>(), vec!["closing 1 false"]);
    assert!(log.contains(&"second page sees undefined undefined 200 0 100".to_owned()), "{log:#?}");
    assert!(log.contains(&"channel still ticking".to_owned()), "{log:#?}");
}

/// Sections 3.1, 3.8 and 4.2, and departure D26: what is thrown and not
/// caught is logged with its stack and counted; `error` and
/// `unhandledrejection` are raised on `globalThis`; changes made before a
/// throw stand; sixteen failures in a row stop the context alone.
#[test]
fn failures_are_logged_counted_and_stop_a_context_after_sixteen() {
    let mut container = container();
    let mut channel = opening(ContextId::Channel);
    claim(&mut channel, &[]);
    container.open_with(channel, b"let n = 0; nt.addEventListener('tick', () => { n++; if (n === 30) console.log('channel alive'); });").unwrap();
    let mut page = opening(ContextId::Page);
    claim(&mut page, &[]);
    container
        .open_with(
            page,
            br#"let n = 0;
            addEventListener("error", (e) => { if (n === 2) { console.log("error event: " + e.message.split("\n")[0] + " " + (e.error instanceof RangeError)); e.preventDefault(); } });
            addEventListener("unhandledrejection", (e) => { console.log("rejection event: " + e.reason.message + " " + (e.promise instanceof Promise)); });
            nt.addEventListener("tick", () => {
              n++;
              if (n === 1) { nt.page.title = "set before the throw"; null.property; }
              if (n === 2) throw new RangeError("quiet");
              if (n === 3) Promise.reject(new Error("nobody caught this"));
              if (n === 4) { const p = Promise.reject(new Error("caught later")); p.catch(() => console.log("caught")); }
              if (n === 5) reportError(new Error("reported"));
              if (n >= 7) throw new Error("again " + n);
            });
            throw new Error("at the top level");"#,
        )
        .unwrap();
    let batches = run(&mut container, 0, 40);
    let log = all_lines(&batches);
    let has = |needle: &str| log.iter().any(|line| line.contains(needle));
    assert!(has("uncaught: Error: at the top level"), "{log:#?}");
    assert!(log.iter().any(|line| line.contains("at the top level") && line.contains("page.js")), "the stack names the script: {log:#?}");
    assert!(has("uncaught: TypeError: cannot read property 'property' of null"), "{log:#?}");
    // Changes made before the throw stand, as on the web.
    assert_eq!(batches[0].as_ref().unwrap().title.as_deref(), Some("set before the throw"));
    assert!(has("error event: RangeError: quiet true") && !has("uncaught: RangeError: quiet"), "{log:#?}");
    assert!(has("rejection event: nobody caught this true") && has("unhandled rejection: Error: nobody caught this"), "{log:#?}");
    assert!(has("caught") && !has("caught later"), "{log:#?}");
    assert!(has("uncaught: Error: reported"), "{log:#?}");
    // Tick 6 succeeded, so the count began again at tick 7: sixteen
    // failures later, at tick 22, the page context is stopped.
    assert!(has("uncaught: Error: again 22") && !has("again 23"), "{log:#?}");
    assert!(has("MAX_CONSECUTIVE_FAILURES"), "{log:#?}");
    let last = batches.last().unwrap().as_ref().unwrap();
    let states = view(last).states;
    let state = |context| states.iter().find(|state| state.context == context).unwrap();
    assert_eq!((state(ContextId::Page).stopped, state(ContextId::Page).failures), (Some(FailReason::Failures), 16));
    assert_eq!(state(ContextId::Channel).stopped, None);
    assert!(has("channel alive"), "{log:#?}");
    assert!(container.stopped().is_none(), "a context's failures stopped the whole container");
}

/// Section 3.3: everything made in a scope goes when the scope ends.
#[test]
fn a_scope_ends_with_its_listeners_and_timers() {
    let mut container = page(&script(
        r#"
        let heard = 0, fired = 0, outer = 0;
        nt.addEventListener("tick", () => outer++);
        const scope = nt.scope(() => {
          nt.addEventListener("tick", () => heard++);
          setInterval(() => fired++, 1);
          nt.scope(() => { nt.addEventListener("tick", () => heard += 100); }).end();
        });
        throws("a function", TypeError, "scope takes a function", () => nt.scope(1));
        setTimeout(() => { scope.end(); scope.end(); }, 50);
        setTimeout(() => {
          equal("the scope's listener stopped", heard, 3);
          equal("the scope's timer stopped", fired, 3);
          equal("what was outside it did not", outer, 9);
          equal("timers left", nt.budget().timers.used, 0);
          let depth = 0;
          // Past the withdrawn depth of 8: scopes nest as deep as the
          // script's own stack and the host's bytes allow.
          const nest = () => { if (++depth < 50) nt.scope(nest); };
          nt.scope(nest);
          equal("depth reached", depth, 50);
          done();
        }, 150);
        "#,
    ));
    assert_checks(&all_lines(&run(&mut container, 0, 12)), 6);
}

/// Section 3.3 (TODO-7851): a page is given the query of the address it
/// was opened at, which the decoder puts on its address, as
/// `nt.page.query`; with none it is empty.
#[test]
fn a_page_is_given_the_query_it_was_opened_at() {
    let source = script(
        r#"
        equal("query", nt.page.query, globalThis.WANT);
        equal("the address carries it", nt.page.url, "https://example.test/chan/899" + (WANT ? "?" + WANT : ""));
        equal("read as the URL standard reads one", new URLSearchParams(nt.page.query).get("language"), WANT ? "ru" : null);
        check("frozen", Object.isFrozen(nt.page));
        done();
        "#,
    );
    for want in ["language=ru&x=%41", ""] {
        let mut container = container();
        let mut open = opening(ContextId::Page);
        open.page = 0x899;
        open.page_url = format!("https://example.test/chan/899{}", if want.is_empty() { String::new() } else { format!("?{want}") });
        container.open_with(open, format!("globalThis.WANT = {want:?};\n{source}").as_bytes()).expect("the page opens");
        assert_checks(&all_lines(&run(&mut container, 0, 1)), 4);
    }
}

/// Section 3.3 (TODO-7833): a scope made inside another is a thing made
/// during it, so ending the outer one ends every scope inside it, the
/// deepest first, with their timers and listeners.
#[test]
fn ending_a_scope_ends_the_scopes_made_inside_it() {
    let mut container = page(&script(
        r#"
        const fired = [0, 0, 0], heard = [0, 0, 0], order = [];
        const nest = (depth) => {
          setInterval(() => fired[depth]++, 1);
          nt.addEventListener("tick", () => heard[depth]++);
          if (depth < 2) nt.scope(() => nest(depth + 1));
        };
        const outermost = nt.scope(() => nest(0));
        let early;
        const other = nt.scope(() => { early = nt.scope(() => setInterval(() => order.push("early"), 1)); });
        setTimeout(() => { early.end(); outermost.end(); other.end(); }, 30);
        setTimeout(() => {
          const [a, b, c] = fired;
          check("the timers ran before " + fired, a > 0 && a === b && b === c);
          check("the listeners heard before " + heard, heard[0] > 0 && heard[0] === heard[1] && heard[1] === heard[2]);
          const ended = { fired: fired.join(), heard: heard.join(), early: order.length };
          setTimeout(() => {
            equal("no timer of any depth fired after", fired.join(), ended.fired);
            equal("no listener of any depth heard after", heard.join(), ended.heard);
            equal("an inner scope ended first stays ended", order.length, ended.early);
            equal("timers left", nt.budget().timers.used, 0);
            done();
          }, 40);
        }, 40);
        "#,
    ));
    assert_checks(&all_lines(&run(&mut container, 0, 12)), 6);
}

/// Section 3.3's standard globals: `crypto`, `structuredClone` (departure
/// D17), `console`, and the budget report (section 3.7).
#[test]
fn the_standard_globals_work_within_their_bounds() {
    let mut container = page(&script(
        r#"
        const bytes = new Uint8Array(64);
        equal("returns its array", crypto.getRandomValues(bytes), bytes);
        check("filled", bytes.some((byte) => byte !== 0));
        const words = new Uint32Array(4);
        crypto.getRandomValues(words);
        check("words filled", words.some((word) => word > 0xffff));
        const view = new Uint8Array(new ArrayBuffer(16), 4, 4);
        crypto.getRandomValues(view);
        check("only the view is written", new Uint8Array(view.buffer).every((byte, index) => (index >= 4 && index < 8) || byte === 0));
        try { crypto.getRandomValues(new Float32Array(4)); check("float refused", false); } catch (error) { equal("float refused", error.name, "TypeMismatchError"); }
        try { crypto.getRandomValues(new Uint8Array(65537)); check("quota", false); } catch (error) { equal("quota", error.name, "QuotaExceededError"); }
        equal("the quota itself is allowed", crypto.getRandomValues(new Uint8Array(65536)).length, 65536);
        const uuid = crypto.randomUUID();
        check("uuid " + uuid, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(uuid));
        check("uuids differ", uuid !== crypto.randomUUID());
        const original = { list: [1, { deep: true }], when: new Date(5), map: new Map([["k", new Set([1])]]), bytes: new Uint8Array([1, 2, 3]) };
        original.self = original;
        const copy = structuredClone(original);
        check("a copy", copy !== original && copy.list !== original.list && copy.list[1] !== original.list[1]);
        check("cycles kept", copy.self === copy);
        check("values kept", copy.list[1].deep === true && copy.when.getTime() === 5 && copy.map.get("k").has(1) && copy.bytes[2] === 3 && copy.bytes.buffer !== original.bytes.buffer);
        for (const bad of [() => 1, Symbol("s"), new (class Thing {})(), /x/]) {
          try { structuredClone(bad); check("refused", false); } catch (error) { equal("refused", error.name, "DataCloneError"); }
        }
        try { structuredClone(1, { transfer: [new ArrayBuffer(1)] }); check("transfer", false); } catch (error) { equal("transfer", error.name, "DataCloneError"); }
        console.debug("d", 1); console.info("i", { a: 1 }); console.warn("w", [1, 2]); console.error("e", null, undefined); nt.log("l", new Error("in a log").message);
        console.log("x".repeat(1000));
        const budget = nt.budget();
        equal("budget entries", Object.keys(budget).join(), "scriptBytes,heapBytes,timers,listeners,requests,sockets,callbackPercent,callbackPercentMax,stepPercentMax,secondPercent,slowedSteps,batchBytes,hostBytes,failures,sound,renderer,components");
        equal("the sound's", Object.keys(budget.sound).join(), "soundCommands,meteredValues,scheduledBytes,renderShare");
        equal("teletext's, by the standard's names", Object.keys(budget.renderer).join(), "localEnhancementTriplets,colourMapEntries,controls,sprites,bitmapCellsLossy");
        equal("the components'", Object.keys(budget.components).join(), "components,uiNodes");
        equal("an entry's unit and source", JSON.stringify(budget.renderer.localEnhancementTriplets), '{"used":0,"limit":208,"unit":"triplets","source":{"kind":"standard","reference":"EN 300 706 clause 12.3"}}');
        equal("a host bound's", JSON.stringify([budget.failures.unit, budget.failures.source]), '["failures",{"kind":"host","reference":"MAX_CONSECUTIVE_FAILURES"}]');
        check("heap is counted", budget.heapBytes.used > 100000 && budget.heapBytes.limit === 48 * 1024 * 1024);
        check("script bytes", budget.scriptBytes.used > 1000 && budget.scriptBytes.limit === 1048576);
        check("host bytes", budget.hostBytes.used > 0 && budget.hostBytes.limit === 24 * 1024 * 1024);
        check("a fresh object each call", nt.budget() !== nt.budget());
        done();
        "#,
    ));
    let batch = container.step(&tick(1, 0)).unwrap();
    assert_checks(&lines(&batch), 27);
    let log = view(&batch).log;
    let logged: Vec<(u8, &str)> = log.iter().map(|line| (line.level, line.text.as_str())).collect();
    assert_eq!(&logged[..5], &[(0, "d 1"), (2, "i {\"a\":1}"), (3, "w [1,2]"), (4, "e null undefined"), (1, "l in a log")]);
    assert_eq!(logged[5].1.len(), 400, "a log line is cut to MAX_LOG_CHARS");
}

/// Section 3.7's `renderShare` (DEC-7888): before the sound helper has
/// told the view's share of the audio thread's time, the entry's limit is
/// null, as in the page runner (3.5.11); a step carrying one gives the
/// share used and the fair share as its limit, which hold until another
/// is told. Does not compile on the code before it, whose steps carried
/// no share and whose budget had no such entry.
#[test]
fn the_render_share_a_step_carries_is_the_budgets() {
    let mut container = page(&script(
        r#"nt.addEventListener("tick", () => { const share = nt.budget().sound.renderShare; console.log(JSON.stringify([share.used, share.limit, share.unit, share.source.kind])); });"#,
    ));
    let share = protocol::sound::RenderShare { used_percent: 23, fair_percent: 35 };
    let before = container.step(&tick(1, 0)).unwrap();
    let told = container.step(&Step { render_share: Some(share), ..tick(2, 1) }).unwrap();
    let kept = container.step(&tick(3, 2)).unwrap();
    assert_eq!(lines(&before), ["[0,null,\"per cent\",\"host\"]"]);
    assert_eq!(lines(&told), ["[23,35,\"per cent\",\"host\"]"]);
    assert_eq!(lines(&kept), ["[23,35,\"per cent\",\"host\"]"], "kept until another is told");
}

/// Departure D15 and the security review's finding S-13 (TODO-7279): two
/// contexts started in the same second have different `Math.random`
/// sequences, because each is seeded from its own seed and not from the
/// time; the same seed gives the same sequence (the runner's repeatable
/// runs); and `crypto` is not `Math.random`.
#[test]
fn math_random_follows_the_seed_and_not_the_second() {
    let sequence = |seed: [u8; 32]| {
        let mut container = container();
        let mut open = opening(ContextId::Page);
        open.seed = seed;
        container.open_with(open, b"console.log([Math.random(), Math.random(), Math.random()].join()); console.log(Array.from(crypto.getRandomValues(new Uint8Array(8))).join());").unwrap();
        lines(&container.step(&tick(1, 0)).unwrap())
    };
    let (first, same_second, same_seed) = (sequence([1; 32]), sequence([2; 32]), sequence([1; 32]));
    assert_ne!(first[0], same_second[0], "two contexts started in the same second share Math.random");
    assert_ne!(first[1], same_second[1]);
    assert_eq!(first, same_seed);
    let numbers: Vec<f64> = first[0].split(',').map(|number| number.parse().unwrap()).collect();
    assert!(numbers.iter().all(|number| (0.0..1.0).contains(number)) && (numbers[0] - numbers[1]).abs() > f64::EPSILON);
    // The two contexts of one container have different seeds too.
    let mut container = container();
    let mut channel = opening(ContextId::Channel);
    channel.seed = [3; 32];
    container.open_with(channel, b"console.log(Math.random())").unwrap();
    let mut page = opening(ContextId::Page);
    page.seed = [4; 32];
    container.open_with(page, b"console.log(Math.random())").unwrap();
    let both = lines(&container.step(&tick(1, 0)).unwrap());
    assert_ne!(both[0], both[1]);
}

/// Sections 3.3 and 4.2: `nt.navigate` raises `navigate` in its own
/// context first, which may cancel it; a navigation the browser's own
/// controls caused cannot be cancelled by any script.
#[test]
fn navigation_is_heard_first_and_the_browsers_own_cannot_be_cancelled() {
    let mut container = page(&script(
        r#"
        const heard = [];
        nt.addEventListener("navigate", (e) => {
          heard.push([e.cause, e.cancelable, e.destination.number, e.destination.subpage, e.destination.url].join());
          if (e.destination.number === "300" || e.cause === "browser" || e.cause === "link") e.preventDefault();
        });
        nt.navigate("300");
        throws("a string", TypeError, "a navigation's target is a string", () => nt.navigate(100));
        throws("scheme", TypeError, "a navigation's target is a page number", () => nt.navigate("javascript:alert(1)"));
        nt.navigate("1a0/00ff");
        // The refused one was counted: this is the third in a second.
        throws("rate", RangeError, "MAX_NAVIGATIONS_PER_SECOND: ", () => nt.navigate("200"));
        setTimeout(() => {
          equal("heard", heard.join(" | "), "script,true,300,, | script,true,,,javascript:alert(1) | script,true,1A0,00FF, | script,true,200,, | browser,false,100,, | link,true,,,https://example.test/chan/x");
          done();
        }, 30);
        "#,
    ));
    // The cancelled navigation to 300 left nothing; the last allowed one is staged.
    let first = container.step(&tick(1, 0)).unwrap();
    assert_eq!(first.navigate.as_deref(), Some("1a0/00ff"));
    let navigate = |cause: NavigateCause, to: &str| text_event(EventKind::Navigate, [cause.number(), 0, 0, 0], to);
    let batch = container
        .step(&with_events(2, 1, vec![navigate(NavigateCause::BROWSER, "100"), navigate(NavigateCause::LINK, "https://example.test/chan/x")]))
        .unwrap();
    // The script called preventDefault on both; only the link's counts.
    assert_eq!(view(&batch).verdicts, vec![2, 3]);
    let mut log = lines(&first);
    log.extend(all_lines(&run(&mut container, 2, 5)));
    assert_checks(&log, 4);
}

/// The page of `sound_leaves_as_typed_operations_and_keeps_sounding_when_hidden`.
const SOUND_PAGE: &str = r#"
equal("a sampled sound is no device", nt.sound.channels[3].play(2, { gain: 40 }), null);
const keys = nt.sound.channels[1].start("synth7");
keys.note(60, { velocity: 90, length: 20 });
keys.note(62, { velocity: 90, length: 2500 });
keys.noteOn(64, { velocity: 80, at: 12.5 });
keys.noteOff(64, { at: 50 });
keys.raw.control(7, 100);
keys.program({ memory: "internal", number: 6 });
keys.bend(-1);
keys.afterTouch(70);
const drums = nt.sound.channels[1].start("synth808");
drums.hit("bass_drum", { accent: true });
drums.hit(["closed_hi_hat", "snare_drum"], { at: 100 });
equal("two devices share a channel", keys.live && drums.live, true);
throws("kind", TypeError, "kind is one of synth6581, synth8580, synth7", () => nt.sound.channels[0].start("theremin"));
throws("gain", RangeError, "MAX_GAIN: ", () => nt.sound.channels[0].gain(101));
throws("horizon", RangeError, "SCHEDULE_HORIZON_MS: ", () => keys.noteOn(60, { at: 1000.5 }));
throws("unannounced", TypeError, "the channel announced no such sound", () => nt.sound.channels[0].play(9));
throws("bend", RangeError, "MAX_MIDI_BEND: ", () => keys.bend(1.5));
throws("whole", TypeError, "a fade is a whole number", () => nt.sound.channels[0].stop({ fade: 1.5 }));
throws("a message the family does not take", TypeError, "the family does not take", () => keys.raw.systemExclusive(new Uint8Array([0x41, 0x10, 0xf7])));
equal("a patch packed and read back", nt.sound.patch.unpack("synth106", nt.sound.patch.pack("synth106", { attack: 90, chorus: "two" })).chorus, "two");
throws("a packed value out of range", RangeError, "FIELD_RANGE: ", () => nt.sound.patch.pack("synth106", { attack: 128 }));
throws("a patch the family's check refuses", TypeError, "the family's patch check refused", () => nt.sound.patch.unpack("synth106", new Uint8Array(3)));
equal("a setting described", keys.describe("algorithm").greatest, 31);
equal("its group, priority and unit", [keys.describe("algorithm").group, keys.describe("algorithm").priority, keys.describe("algorithm").unit].join(), "ALGORITHM,1,panel number");
equal("a law both ways", [keys.describe("transpose").toUnit(36), keys.describe("transpose").fromUnit(-5), typeof keys.describe("algorithm").toUnit].join(), "12,19,undefined");
equal("the drums by name", nt.sound.kinds.synth808.drums.slice(0, 3).join(), "bass_drum,rim_shot,snare_drum");
equal("an inert setting says why, in its family's words", nt.sound.kinds.hallreverb.settings.find((setting) => setting.name === "size").inert, "accepted and changes nothing: the size is fixed at 0.80");
equal("a setting that changes the sound is not inert", keys.describe("algorithm").inert, null);
equal("the budget used and left", nt.sound.budget.used > 0 && nt.sound.budget.left >= 0, true);
nt.sound.addEventListener("refused", (e) => console.log("refused " + e.reason + " " + (e.device === drums) + " " + drums.live));
nt.sound.addEventListener("degraded", (e) => console.log("degraded " + e.step + " " + (e.device === keys) + " " + keys.live));
nt.sound.addEventListener("cue", (e) => console.log("cue " + e.channel + " " + e.cue));
nt.sound.addEventListener("ended", (e) => console.log("ended " + e.channel));
nt.addEventListener("visibilitychange", () => { console.log("hidden " + nt.hidden); if (!nt.hidden) done(); });
nt.addEventListener("fault", (e) => console.log("fault " + e.code + " " + e.bound));
"#;

/// Section 3.5 (version 3 as DEC-7904 revises it): the mixer's channels
/// and the devices' own words leave as the batch's typed operations, each
/// at its time; two devices share a channel; a note's off within the
/// horizon leaves with it and a longer one's is held; event 25 is
/// `refused` or `degraded` with its device; and a hidden tab's contexts
/// are told while their devices keep sounding, their held offs sent
/// (DEC-7746 items 1 and 2: no press is needed, and nothing is stopped).
#[test]
fn sound_leaves_as_typed_operations_and_keeps_sounding_when_hidden() {
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.flags = protocol::script::ContextFlags::default();
    container.open_with(open, script(SOUND_PAGE).as_bytes()).unwrap();
    let batch = container.step(&tick(1, 0)).unwrap();
    let start = |local: u16, code: u8| SoundOperation::LocalStart {
        context: ContextId::Page,
        local,
        channel: 1,
        code,
        variant: 0,
        gain: 100,
        fade_ms: 5,
        duck: 0,
        option: 0,
        split: 0,
        setup: Vec::new(),
        at: 0,
    };
    let midi = |local: u16, status: u8, data1: u8, data2: u8, at: u16| SoundOperation::Midi { local, status, data1, data2, at };
    assert_eq!(
        view(&batch).sound,
        vec![
            SoundOperation::Play { context: ContextId::Page, channel: 3, sound: 2, gain: 40, flags: 0, fade_ms: 5, duck: 0, local: 0, at: 0 },
            start(1, 13),
            // 20 ms: the off leaves with the note, 200 tenths after it.
            midi(1, 0x90, 60, 90, 0),
            midi(1, 0x80, 60, 64, 200),
            // 2.5 seconds: the off is held.
            midi(1, 0x90, 62, 90, 0),
            midi(1, 0x90, 64, 80, 125),
            midi(1, 0x80, 64, 64, 500),
            midi(1, 0xB0, 7, 100, 0),
            midi(1, 0xC0, 5, 0, 0),
            midi(1, 0xE0, 0, 0, 0),
            midi(1, 0xD0, 70, 0, 0),
            // synth808 on the same channel: an accent is velocity 127, a plain hit 64.
            start(2, 21),
            midi(2, 0x90, 36, 127, 0),
            midi(2, 0x90, 42, 64, 1000),
            midi(2, 0x90, 38, 64, 1000),
        ],
        "{:#?}",
        lines(&batch)
    );
    // The held off is released by the host in the first step whose
    // horizon reaches it: 2.5 seconds less one, at 60 ticks a second.
    assert_eq!(view(&batch).states[0].next_due, Some(90));
    let reports = Step {
        sound: vec![
            SoundReport::Cue { voice: 3, cue: 9 },
            SoundReport::Ended { voice: 3 },
            SoundReport::Refused { channel: 1, local: 2, what: Refusal::Start },
            SoundReport::Refused { channel: 1, local: 1, what: Refusal::Voices },
        ],
        faults: vec![FaultReport { code: 4, bound: "MAX_OBJECT_STATE_BYTES".into() }],
        ..tick(2, 1)
    };
    let told = container.step(&reports).unwrap();
    assert_eq!(lines(&told), vec!["cue 3 9", "ended 3", "refused start true false", "degraded voices true true", "fault 4 MAX_OBJECT_STATE_BYTES"]);
    // Hidden: told, and nothing is stopped; the held off leaves at once, at the horizon.
    let hidden = container.step(&Step { flags: StepFlags { pausing: true, ..tick(3, 2).flags }, ..tick(3, 2) }).unwrap();
    assert_eq!(lines(&hidden), vec!["hidden true"]);
    assert_eq!(view(&hidden).sound, vec![midi(1, 0x80, 62, 64, protocol::script::batch::MOST_AT)]);
    let shown = container.step(&Step { flags: StepFlags { resumed: true, ..tick(4, 3).flags }, ..tick(4, 3) }).unwrap();
    assert_checks(&lines(&batch), 0);
    assert_checks(&lines(&shown), 19);
    assert!(lines(&shown).contains(&"hidden false".to_owned()));
}

const CONTROLS_PAGE: &str = r#"
const synth106 = nt.sound.channels[0].start("synth106");
synth106.portamento(90);
const synth8 = nt.sound.channels[1].start("synth8");
synth8.keyMode("split", { split: "C4" });
const clock = nt.sound.clock({ tempo: 120 });
synth8.arpeggio({ mode: "up_and_down", range: 2, clock });
clock.start();
const synth80 = nt.sound.channels[2].start("synth80", { tones: ["BRASS 1", "STRING 2"] });
synth80.ribbon(-0.5);
throws("a mode synth60 lacks", TypeError, "an arpeggio's mode is up, up_and_down, down", () => nt.sound.channels[3].start("synth60").arpeggio({ mode: "random" }));
throws("a ribbon past its length", RangeError, "FIELD_RANGE: ", () => synth80.ribbon(1.5));
throws("no such preset", TypeError, "no preset tone named", () => synth80.tones[0].preset("BRASS 9"));
equal("the presets in S80-42's order", nt.sound.kinds.synth80.presets.slice(0, 3).join(), "STRING 1,STRING 3,BRASS 1");
synth80.sustain("II");
synth80.glide("glissando", 30);
done();
"#;

/// Gaps M4 and M5 in the devices' own words (script-api.md section
/// 3.5.7): synth106's portamento, synth8's key mode and arpeggio, the
/// arpeggio stepped by MIDI's start and timing clocks on the page's clock,
/// synth80 started from two preset tones and its ribbon, each the
/// messages the family's own settings give. Fails on the code before it,
/// where each threw as waiting for its gap.
#[test]
fn the_devices_missing_controls_send_their_messages() {
    use neoteletext_audio_instruments::synth8::interface::canonical;
    let mut container = container();
    container.open_with(opening(ContextId::Page), script(CONTROLS_PAGE).as_bytes()).unwrap();
    let batch = container.step(&tick(1, 0)).unwrap();
    assert_checks(&lines(&batch), 4);
    let sound = view(&batch).sound;
    let of = |local: u16| -> Vec<(u8, u8, u8, u16)> {
        sound
            .iter()
            .filter_map(|operation| match *operation {
                SoundOperation::Midi { local: to, status, data1, data2, at } if to == local => Some((status, data1, data2, at)),
                _ => None,
            })
            .collect()
    };
    let synth8 = of(2);
    // S8-18, S8-33: key mode split (the third of three bands), the split
    // at C4, the arpeggio on, up and down (the third of four), two
    // octaves (the second of four), on sixteenths (the fourth of four).
    for (controller, value) in [(111, canonical(2, 3)), (112, 60), (113, 127), (114, canonical(2, 4)), (115, canonical(1, 4)), (117, canonical(3, 4))] {
        assert!(
            synth8.iter().any(|&(status, data1, data2, _)| status == 0xB0 && data1 == controller && data2 == value),
            "controller {controller} at {value}: {synth8:?}"
        );
    }
    // The page's clock carried: a start, then six timing clocks a
    // sixteenth (MIDI's 24 a quarter), the first at the start.
    let real_time: Vec<(u8, u16)> = synth8.iter().filter(|(status, ..)| *status >= 0xF8).map(|&(status, _, _, at)| (status, at)).collect();
    assert_eq!(real_time.first(), Some(&(0xFA, 0)), "{real_time:?}");
    let clocks: Vec<u16> = real_time.iter().filter(|(status, _)| *status == 0xF8).map(|&(_, at)| at).collect();
    assert!(clocks.len() >= 6 && clocks.windows(2).all(|pair| pair[1] > pair[0]), "{clocks:?}");
    // S80-48: half the ribbon leftwards, 4,096 of its 16,384 positions.
    let synth80 = of(3);
    assert!(synth80.windows(2).any(|pair| pair == [(0xB0, 14, 32, 0), (0xB0, 15, 0, 0)]), "{synth80:?}");
    // S106-41: the portamento switch and its time, both control changes.
    assert!(of(1).len() >= 2 && of(1).iter().all(|&(status, ..)| status == 0xB0), "{:?}", of(1));
    // S80-32 and S80-27: SUSTAIN II is the switch on (byte 76, controller
    // of `sustain_mode`), GLISSANDO the third of GLIDE MODE's bands.
    assert!(synth80.iter().any(|&(status, _, data2, _)| status == 0xB0 && data2 == 127), "SUSTAIN II: {synth80:?}");
    assert!(
        synth80.iter().any(|&(status, _, data2, _)| status == 0xB0 && data2 == neoteletext_audio_instruments::synth80::patch::GLIDE_BANDS[2]),
        "GLISSANDO: {synth80:?}"
    );
    // synth80's setup holds its two tones' settings.
    let Some(SoundOperation::LocalStart { setup, .. }) = sound.iter().find(|operation| matches!(operation, SoundOperation::LocalStart { local: 3, .. })) else {
        panic!("no synth80 start: {sound:?}")
    };
    assert!(!setup.is_empty(), "the preset tones in the setup");
}

const AUDIT_SOUND_PAGE: &str = r#"
const synth106 = nt.sound.channels[0].start("synth106");
synth106.portamento(300);
throws("past the knob's top", RangeError, "FIELD_RANGE: synth106's portamento is 0 to 3000 milliseconds an octave", () => synth106.portamento(3001));
synth106.noteOn(60);
const synth8 = nt.sound.channels[1].start("synth8");
synth8.portamento({ mode: "on" });
synth8.portamento({ mode: "off" });
throws("no message for upper only", TypeError, "the portamento mode is off or on", () => synth8.portamento({ mode: "upper" }));
const synth60 = nt.sound.channels[2].start("synth60");
synth60.arpeggio({ mode: "up_and_down" });
const vocoder = nt.sound.channels[3].start("bandvocoder");
vocoder.carrier("own");
vocoder.carrier(1);
done();
"#;

/// The defects the documentation audit of 13 December 2026 found in the
/// devices' own words, each fixed to the specification or the engine:
/// synth106's portamento takes milliseconds an octave and sends the
/// knob's value by S106-41's law, 3 s × (v ÷ 127)², so 300 ms is 40
/// (127 × √0.1), where it sent the milliseconds as the value and threw
/// past 127; a note with no velocity is struck at MIDI 1.0's 64 for a
/// sender without velocity sensitivity (printed page 10), not 100; the
/// synth8's portamento switch is sent 127 for on and 0 for off, where
/// it sent 2 and 1, which the engine's switch read as off (it is on from
/// 64); synth60's arpeggio takes its setting's name `up_and_down`;
/// and the vocoder's carrier is sent as the engine reads it, an audio
/// channel as itself and its own carrier as 127, where "own" was 0, the
/// engine's channel 0, and channel n was n + 1. Fails on the code before.
#[test]
fn the_audits_sound_defects_send_what_the_engine_reads() {
    let mut container = container();
    container.open_with(opening(ContextId::Page), script(AUDIT_SOUND_PAGE).as_bytes()).unwrap();
    let batch = container.step(&tick(1, 0)).unwrap();
    assert_checks(&lines(&batch), 2);
    let sound = view(&batch).sound;
    let of = |local: u16| -> Vec<(u8, u8, u8)> {
        sound
            .iter()
            .filter_map(|operation| match *operation {
                SoundOperation::Midi { local: to, status, data1, data2, .. } if to == local => Some((status, data1, data2)),
                _ => None,
            })
            .collect()
    };
    let synth106 = of(1);
    assert!(synth106.contains(&(0xB0, 5, 40)), "the knob at 40 for 300 ms an octave: {synth106:?}");
    assert!(synth106.contains(&(0x90, 60, 64)), "MIDI 1.0's velocity 64: {synth106:?}");
    let synth8 = of(2);
    assert_eq!(synth8.iter().filter(|(_, controller, _)| *controller == 118).copied().collect::<Vec<_>>(), [(0xB0, 118, 127), (0xB0, 118, 0)]);
    let vocoder = of(4);
    assert_eq!(vocoder.iter().filter(|(_, controller, _)| *controller == 103).copied().collect::<Vec<_>>(), [(0xB0, 103, 127), (0xB0, 103, 1)], "{vocoder:?}");
}

const SELECTORS_PAGE: &str = r#"
const vocoder = nt.sound.channels[0].start("bandvocoder");
vocoder.set("bands", 20);
vocoder.set("bands", "24");
vocoder.set("waveform", "pulse");
throws("a place is no count", RangeError, "FIELD_RANGE: bands is one of 8, 12, 16, 20, 24, 32, not 5", () => vocoder.set("bands", 5));
throws("a number that is no count", RangeError, "FIELD_RANGE: bands is one of 8, 12, 16, 20, 24, 32, not 10", () => vocoder.set("bands", 10));
const synth8 = nt.sound.channels[1].start("synth8");
synth8.upper.set("arpeggio_range", 2);
throws("a range's place is no range", RangeError, "FIELD_RANGE: arpeggio_range is one of 1, 2, 3, 4, not 0", () => synth8.upper.set("arpeggio_range", 0));
synth8.upper.set("vco2_waveform", 3);
equal("a selector named by words takes a place", synth8.upper.describe("vco2_waveform").positions[3], "noise");
done();
"#;

/// Section 3.5.4 (TODO-8006, decided under DEC-7854): a selector whose
/// positions are named by numbers takes only those numbers, so that
/// `set("bands", 5)` is refused rather than read as the sixth count, 32
/// bands, as it was; a selector named by words still takes a place. Each
/// position leaves at its band's canonical value: the vocoder's 20 and 24
/// bands and its pulse at the first values of their ranges (BV-3), the
/// synth8's two octaves at the second of four bands (S8-21 item 4,
/// S8-32) and its VCO-2's noise at its own value. Fails on the code before
/// it, where the number 5 set 32 bands and the engine's selectors were
/// positions of 0 to 127.
#[test]
fn a_selector_named_by_numbers_takes_no_other_number() {
    use neoteletext_audio_instruments::synth8::interface::canonical;
    let mut container = container();
    container.open_with(opening(ContextId::Page), script(SELECTORS_PAGE).as_bytes()).unwrap();
    let batch = container.step(&tick(1, 0)).unwrap();
    assert_checks(&lines(&batch), 4);
    let sound = view(&batch).sound;
    let of = |local: u16| -> Vec<(u8, u8, u8)> {
        sound
            .iter()
            .filter_map(|operation| match *operation {
                SoundOperation::Midi { local: to, status, data1, data2, .. } if to == local && status == 0xB0 => Some((status, data1, data2)),
                _ => None,
            })
            .collect()
    };
    assert_eq!(of(1), vec![(0xB0, 104, 64), (0xB0, 104, 85), (0xB0, 112, 64)]);
    let synth8 = of(2);
    assert!(synth8.contains(&(0xB0, 115, canonical(1, 4))), "{synth8:?}");
    assert!(synth8.iter().any(|&(_, _, data2)| data2 == 107), "VCO-2's noise: {synth8:?}");
    assert_eq!(synth8.len(), 2, "{synth8:?}");
}

/// Section 9.1: `DOMException` is a global of every context, the second
/// opened in a container too, and `atob` throws one. QuickJS adds it
/// with `atob` only while its class is not yet registered in the
/// runtime, which left every context after the first without it.
#[test]
fn every_context_has_dom_exception() {
    let mut container = container();
    container.open_with(opening(ContextId::Channel), b";").unwrap();
    container
        .open_with(
            opening(ContextId::Page),
            br#"let thrown = "nothing";
            try { atob("!"); } catch (error) { thrown = error instanceof DOMException ? error.name : String(error); }
            console.log(typeof DOMException + " " + new DOMException("m", "AbortError").code + " " + thrown);"#,
        )
        .unwrap();
    let log = all_lines(&run(&mut container, 0, 1));
    assert!(log.contains(&"function 20 InvalidCharacterError".to_owned()), "{log:#?}");
}

/// Version 2's sections 3.5 and 10.3: a load's and a stream's events
/// answer the prelude's own objects, so they reach the context that holds
/// the load or the stream with no listener on `nt` for them, and only it.
#[test]
fn a_load_and_a_stream_are_told_to_the_context_that_holds_them() {
    use neoteletext_core::types::SoundName;
    use protocol::script::sound::{LoadOutcome, LoadedSound, StreamReport, StreamState};
    let mut container = container();
    let mut channel = opening(ContextId::Channel);
    channel.api = 2;
    channel.flags.stream = true;
    container
        .open_with(
            channel,
            br#"const s = nt.sound.stream(3, "story.ttau");
                for (const type of ["loadedmetadata", "playing", "timeupdate"])
                  s.addEventListener(type, () => console.log("channel " + type + " " + s.label + " " + s.currentTime + "/" + s.duration));"#,
        )
        .unwrap();
    let mut page = opening(ContextId::Page);
    page.api = 2;
    page.sound_files = vec![SoundName::parse(b"tune.ttau").unwrap()];
    container
        .open_with(
            page,
            br#"nt.sound.load("tune.ttau").then((file) => console.log("page loaded " + file.sounds.map((sound) => sound.label + " " + sound.duration + " " + sound.kind + " " + sound.local)));"#,
        )
        .unwrap();
    container.step(&tick(1, 0)).unwrap();
    let report = |state, position_ms, label: &str| {
        SoundReport::Stream(StreamReport { stream: 1, state, position_ms, duration_ms: Some(329_220), buffered_ms: 600, label: label.into() })
    };
    let reports = Step {
        sound: vec![
            report(StreamState::Metadata, 0, "story"),
            report(StreamState::Playing, 0, ""),
            report(StreamState::Progress, 300, ""),
            SoundReport::Loaded {
                load: 1,
                outcome: LoadOutcome::Loaded(vec![LoadedSound {
                    handle: 192,
                    duration_ms: 1500,
                    codec: neoteletext_audio::Codec::Opus.code(),
                    variant: 0,
                    local: false,
                    label: "tune".into(),
                }]),
            },
        ],
        ..tick(2, 1)
    };
    let told = container.step(&reports).unwrap();
    let mut heard = lines(&told);
    heard.extend(all_lines(&run(&mut container, 2, 4)));
    assert_eq!(
        heard,
        vec![
            "channel loadedmetadata story 0/329220",
            "channel playing story 0/329220",
            "channel timeupdate story 300/329220",
            "page loaded tune 1500 opus false"
        ]
    );
}

/// DEC-8300 item 5 (script-api.md section 3.5.9, REQ-8306): a stream's
/// playback rate is held in whole hundredths, rounded, taken at the open
/// and set after it, refused past `MIN_STREAM_RATE` and `MAX_STREAM_RATE`
/// by their names, a `TypeError` when not a finite number and an
/// `InvalidStateError` after `stop()`; it leaves as operation 39's rate
/// (38's for the open), and the decoder's report of the change is the
/// stream's `ratechange`.
#[test]
fn a_streams_playback_rate_is_carried_in_hundredths_within_its_bounds() {
    use protocol::script::sound::{MAX_STREAM_RATE, MIN_STREAM_RATE, StreamControl, StreamReport, StreamState};
    let mut container = container();
    let mut channel = opening(ContextId::Channel);
    channel.api = 2;
    channel.flags.stream = true;
    container
        .open_with(
            channel,
            br#"const said = (what, call) => { try { call(); console.log(what + " taken"); } catch (error) { console.log(what + " " + error.name + " " + error.message.split(":")[0]); } };
                said("an open past the most", () => nt.sound.stream(3, "story.ttau", { playbackRate: 2.01 }));
                const s = nt.sound.stream(3, "story.ttau", { playbackRate: 1.5 });
                console.log("opened at " + s.playbackRate);
                s.addEventListener("ratechange", () => console.log("ratechange " + s.playbackRate));
                s.playbackRate = 1.234;
                console.log("rounded " + s.playbackRate);
                said("below the least", () => { s.playbackRate = 0.494; });
                said("past the most", () => { s.playbackRate = 2.006; });
                said("not finite", () => { s.playbackRate = NaN; });
                said("not a number", () => { s.playbackRate = "1"; });
                console.log("still " + s.playbackRate);
                said("the least", () => { s.playbackRate = 0.5; });"#,
        )
        .unwrap();
    let batch = container.step(&tick(1, 0)).unwrap();
    let rates: Vec<(Option<StreamControl>, u32)> = view(&batch)
        .sound
        .iter()
        .filter_map(|operation| match operation {
            SoundOperation::StreamOpen { rate, .. } => Some((None, u32::from(*rate))),
            SoundOperation::StreamControl { control, value, .. } => Some((Some(*control), *value)),
            _ => None,
        })
        .collect();
    assert_eq!(rates, [(None, 150), (Some(StreamControl::Rate), 123), (Some(StreamControl::Rate), u32::from(MIN_STREAM_RATE))]);
    let report = SoundReport::Stream(StreamReport {
        stream: 1,
        state: StreamState::RateChanged,
        position_ms: 0,
        duration_ms: None,
        buffered_ms: 0,
        label: String::new(),
    });
    let mut heard = lines(&batch);
    heard.extend(lines(&container.step(&Step { sound: vec![report], ..tick(2, 1) }).unwrap()));
    assert_eq!(
        heard,
        vec![
            "an open past the most RangeError MAX_STREAM_RATE".to_owned(),
            "opened at 1.5".to_owned(),
            "rounded 1.23".to_owned(),
            "below the least RangeError MIN_STREAM_RATE".to_owned(),
            "past the most RangeError MAX_STREAM_RATE".to_owned(),
            "not finite TypeError a playback rate is a finite number".to_owned(),
            "not a number TypeError a playback rate is a finite number".to_owned(),
            "still 1.23".to_owned(),
            "the least taken".to_owned(),
            "ratechange 0.5".to_owned(),
        ]
    );
    const { assert!(MAX_STREAM_RATE == 200 && MIN_STREAM_RATE == 50, "the bounds the script's figures are written against") };
}

/// DEC-8300 item 7 (script-api.md section 3.5.9, `peaks`; REQ-8309): a
/// stream's peaks come in event 26, are kept by the stream, fire its
/// `progress`, and `peaks(from, to, count)` answers an `Int16Array` of
/// each share's highest decoded peak, -1 where none was decoded, a share
/// narrower than a span reading its span's; before `loadedmetadata` it is
/// an `InvalidStateError`, and a count or span out of bounds a
/// `RangeError`. Before it the stream had no `peaks`.
#[test]
fn a_streams_peaks_are_kept_and_answered_by_share() {
    use protocol::script::sound::{StreamPeaks, StreamReport, StreamState};
    let mut container = container();
    let mut channel = opening(ContextId::Channel);
    channel.api = 2;
    channel.flags.stream = true;
    container
        .open_with(
            channel,
            br#"const s = nt.sound.stream(3, "story.ttau");
                const said = (what, call) => { try { console.log(what + " " + call()); } catch (error) { console.log(what + " " + error.name + " " + error.message.split(":")[0]); } };
                said("before metadata", () => s.peaks(0, 1, 1));
                s.addEventListener("progress", () => {
                  said("by fifths", () => Array.from(s.peaks(0, 1000, 5)).join() + " " + (s.peaks(0, 1000, 5) instanceof Int16Array));
                  said("narrower than a span", () => Array.from(s.peaks(0, 40, 2)).join());
                  said("no count", () => s.peaks(0, 1000, 0));
                  said("too many", () => s.peaks(0, 1000, 4097));
                  said("backwards", () => s.peaks(1000, 0, 1));
                  said("past the end", () => s.peaks(0, 1001, 1));
                });"#,
        )
        .unwrap();
    let mut heard = lines(&container.step(&tick(1, 0)).unwrap());
    let metadata = SoundReport::Stream(StreamReport {
        stream: 1,
        state: StreamState::Metadata,
        position_ms: 0,
        duration_ms: Some(1000),
        buffered_ms: 0,
        label: "story".into(),
    });
    let peaks = SoundReport::StreamPeaks(StreamPeaks { stream: 1, first: 0, span_ms: 40, peaks: vec![10, 20, 30] });
    heard.extend(lines(&container.step(&Step { sound: vec![metadata, peaks], ..tick(2, 1) }).unwrap()));
    assert_eq!(
        heard,
        vec![
            "before metadata InvalidStateError the stream's duration is not known until loadedmetadata",
            "by fifths 30,-1,-1,-1,-1 true",
            "narrower than a span 10,10",
            "no count RangeError MAX_STREAM_PEAKS",
            "too many RangeError MAX_STREAM_PEAKS",
            "backwards RangeError a span of peaks is from 0 to before its end, which is at most the duration 1000, not 1000 to 0",
            "past the end RangeError a span of peaks is from 0 to before its end, which is at most the duration 1000, not 0 to 1001",
        ]
    );
}

/// DEC-8300 item 6 (script-api.md sections 3.5.6 and 3.5.7, REQ-8307):
/// the graphic equaliser starts as an effect, code 25, its bands are
/// whole decibels from -12 to +12 described as such, and `bands()` takes
/// ten gains or a record of bands, refusing another count by
/// `EQUALISER_BANDS`, a gain past a band's range by `FIELD_RANGE` and a
/// name it does not have; `flat()` sets every band to 0. Before it the
/// browser had no such kind, and `start("graphicequaliser")` was a
/// `TypeError`.
#[test]
fn the_graphic_equaliser_starts_and_takes_its_bands_in_decibels() {
    let mut container = page(&script(
        r#"
        const equaliser = nt.sound.channels[1].start("graphicequaliser", { inputs: { 0: 127 }, take: [0] });
        const band = equaliser.describe("band_1000");
        equal("a band in decibels", [band.least, band.greatest, band.start, band.unit].join(), "-12,12,0,decibels");
        throws("three gains", RangeError, "EQUALISER_BANDS", () => equaliser.bands([0, 0, 0]));
        throws("a gain past +12", RangeError, "FIELD_RANGE", () => equaliser.bands([0, 0, 0, 0, 0, 0, 0, 0, 0, 13]));
        throws("a band it has not", TypeError, "graphicequaliser has no band", () => equaliser.bands({ band_20000: 1 }));
        throws("a gain that is a number", TypeError, "bands() takes", () => equaliser.bands(3));
        equal("ten gains", equaliser.bands([-12, -9, -6, -3, 0, 1, 3, 6, 9, 12]), undefined);
        equal("a record", equaliser.bands({ band_250: -4 }), undefined);
        equal("flat", equaliser.flat(), undefined);
        done();
        "#,
    ));
    let batch = container.step(&tick(1, 0)).unwrap();
    assert_checks(&lines(&batch), 8);
    let started: Vec<u8> = view(&batch)
        .sound
        .iter()
        .filter_map(|operation| match operation {
            SoundOperation::LocalStart { code, .. } => Some(*code),
            _ => None,
        })
        .collect();
    assert_eq!(started, [25], "one local start of the equaliser's code");
}

/// DEC-8300 item 7 (script-api.md section 3.5.8, REQ-8308): a channel's
/// `watch("bands")` is one item of the watch list, of its own space,
/// counted as one against `MAX_WATCHED` though it reads ten values; its
/// value is a frozen array of ten zeros until a step carries its ten band
/// levels, and then those, lowest band first. Before it `"bands"` was a
/// `TypeError`.
#[test]
fn a_channels_bands_are_one_watch_of_ten_values() {
    use protocol::script::AudioValues;
    use protocol::script::batch::{SPACE_BANDS, WatchTarget};
    let mut container = page(&script(
        r#"
        const bands = nt.sound.channels[2].watch("bands");
        equal("ten zeros at first", JSON.stringify(bands.value), "[0,0,0,0,0,0,0,0,0,0]");
        equal("frozen", Object.isFrozen(bands.value), true);
        const levels = [];
        for (let index = 1; index < __MAX_WATCHED__; index += 1) levels.push(nt.sound.channels[index % 4].watch("level"));
        throws("one past MAX_WATCHED", RangeError, "MAX_WATCHED", () => nt.sound.channels[0].watch("level"));
        nt.addEventListener("tick", () => console.log("bands " + bands.value.join() + " level " + levels[0].value));
        done();
        "#
        .replace("__MAX_WATCHED__", &neoteletext_script::limits::MAX_WATCHED.to_string())
        .as_str(),
    ));
    let batch = container.step(&tick(1, 0)).unwrap();
    assert_checks(&lines(&batch), 3);
    let watched: Vec<(u8, WatchTarget)> = view(&batch)
        .sound
        .iter()
        .flat_map(|operation| match operation {
            SoundOperation::Watch { items, .. } => items.iter().map(|item| (item.space, item.target)).collect(),
            _ => Vec::new(),
        })
        .take(1)
        .collect();
    assert_eq!(watched, [(SPACE_BANDS, WatchTarget::Channel(2))], "the bands are the list's first item, of their own space");
    let mut values: Vec<i32> = (1..=10).map(|band| band * 20).collect();
    values.extend(std::iter::repeat_n(77, neoteletext_script::limits::MAX_WATCHED - 1));
    let step = Step { audio_values: vec![AudioValues { context: ContextId::Page, values }], ..tick(2, 1) };
    let told = lines(&container.step(&step).unwrap());
    assert!(told.contains(&"bands 20,40,60,80,100,120,140,160,180,200 level 77".to_owned()), "{told:#?}");
}

/// The text tools (script-api.md section 3.10; operations 401 and 402):
/// `nt.text.measure` gives teletext widths in cells from the engine's
/// encoder, and `nt.text.wrap` breaks after spaces and hyphens, at line
/// feeds, and inside a word wider than the line, in UTF-16 offsets
/// (TODO-7734).
#[test]
fn the_text_tools_measure_and_wrap_in_the_renderers_unit() {
    let mut container = page(&script(
        r#"
        const widths = nt.text.measure(["", "HELLO", "café"], { renderer: "teletext" });
        check("a Float64Array", widths instanceof Float64Array);
        equal("widths", Array.from(widths).join(), "0,5,4");
        equal("lines", Array.from(nt.text.wrap("the quick brown fox", 10, { renderer: "teletext" })).join(), "0,9,10,19");
        equal("a long word cut", Array.from(nt.text.wrap("abcdefghij", 4)).join(), "0,4,4,8,8,10");
        equal("UTF-16 offsets", Array.from(nt.text.wrap("café au", 4)).join(), "0,4,5,7");
        throws("an unknown option named", TypeError, "nt.text.measure: $.options: no member \"langauge\" here; did you mean \"language\"?", () => nt.text.measure(["x"], { langauge: "en" }));
        throws("a width of 0", RangeError, "TEXT_WRAP_WIDTH", () => nt.text.wrap("x", 0));
        // 1 to 80 cells, NAPLPS's grid, since the text tools serve every
        // renderer (script-api.md section 3.10).
        equal("the widest grid", Array.from(nt.text.wrap("x", 80)).join(), "0,1");
        throws("a width past the widest grid", RangeError, "TEXT_WRAP_WIDTH", () => nt.text.wrap("x", 81));
        // NAPLPS measures in the unit screen: the default character field
        // is 1/40 wide (ANSI X3.110 clause 5.3.2.3).
        equal("NAPLPS widths", Array.from(nt.text.measure(["ab"], { renderer: "naplps" })).join(), "0.05");
        equal("NAPLPS lines", Array.from(nt.text.wrap("ab cd", 0.1, { renderer: "naplps" })).join(), "0,2,3,5");
        // ReGIS measures in pixels: size 1 is 9 pixels a character (VT
        // table 7-3).
        equal("ReGIS widths", Array.from(nt.text.measure(["Harbour"], { renderer: "regis" })).join(), "63");
        done();
        "#,
    ));
    let batch = container.step(&tick(1, 0)).unwrap();
    assert_checks(&lines(&batch), 12);
}

/// The limits audit's T-7 (DEC-8338): `nt.text.measure` takes
/// `MAX_MEASURE_STRINGS` strings and `nt.text.wrap` gives `MAX_WRAP_LINES`
/// lines (16,384 each, set by the time one call takes; they were 1,024 and
/// 8,192): a text of that many characters at a width of one cell; one
/// more of either is refused by name.
#[test]
fn the_text_tools_reach_their_bounds() {
    use neoteletext_script::host::{MAX_MEASURE_STRINGS, MAX_WRAP_LINES};
    let mut container = page(&script(&format!(
        r#"
        const widths = nt.text.measure(Array.from({{ length: {MAX_MEASURE_STRINGS} }}, () => "HELLO"), {{ renderer: "teletext" }});
        equal("a width a string", widths.length, {MAX_MEASURE_STRINGS});
        throws("a string more", RangeError, "MAX_MEASURE_STRINGS", () => nt.text.measure(Array.from({{ length: {MAX_MEASURE_STRINGS} + 1 }}, () => ""), {{ renderer: "teletext" }}));
        const lines = nt.text.wrap("a".repeat({MAX_WRAP_LINES}), 1);
        equal("a line a character", lines.length, 2 * {MAX_WRAP_LINES});
        throws("a line more", RangeError, "MAX_WRAP_LINES", () => nt.text.wrap("a".repeat({MAX_WRAP_LINES} + 1), 1));
        done();
        "#
    )));
    let batch = container.step(&tick(1, 0)).unwrap();
    assert_checks(&lines(&batch), 4);
}
