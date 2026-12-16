//! Teletext sprites and controls by id as a script sees them and as a
//! receiver draws them (script-api.md sections 5.7, 3.1, 3.7, 3.9, 5.13
//! and 10.1): JavaScript run in the container, its batches given to the
//! engine as a decoder would give them, the sprites' frames the page's
//! own Local Objects, and what a Level 2.5 receiver then shows compared
//! with a kept picture.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]
mod common;
#[allow(dead_code, reason = "the page's own receiver, of which the sprites' uses the packets and the picture's form")]
#[path = "teletext/receiver.rs"]
mod receiver;
#[path = "teletext/sprite_receiver.rs"]
mod sprite_receiver;

use std::fmt::Write as _;

use common::{Opens as _, all_lines, assert_checks, container, ints_event, key, lines, opening, plain_event, run, script, text_event, tick, view, with_events};
use neoteletext_core::consts::{COLUMNS, MODE_CONTROL};
use neoteletext_core::limits::MAX_POOLED_FRAMES;
use neoteletext_core::packet::{ObjectKind, ObjectNumber, ObjectSource};
use neoteletext_rules::animate::{Operation, OperationKind};
use neoteletext_rules::table::Target;
use neoteletext_script::limits::MAX_HOST_STATE_BYTES;
use neoteletext_script::ops::PointerAction;
use neoteletext_script::teletext::limits::MAX_CONTROLS;
use neoteletext_script::teletext::sprites::limits::{MAX_OBJECT_FRAMES, MAX_SPRITES};
use protocol::script::batch::{FrameRef, Label};
use protocol::script::{Batch, ContextFlags, ContextId, EventKind, Renderer};
use sprite_receiver::SpriteReceiver;

/// The kept pictures' format: raised, with the pictures made again, by
/// any change to what a receiver shows for the same script.
const PICTURE_FORMAT: u32 = 1;

/// Compares `pictures` with the kept file `name` beside this test, or
/// writes the file when `NT_BLESS` is set.
#[track_caller]
fn expect_pictures(name: &str, pictures: &[(String, String)]) {
    let mut text = format!("format {PICTURE_FORMAT}\n");
    for (title, picture) in pictures {
        let _ = write!(text, "\n== {title}\n{picture}");
    }
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/teletext").join(name);
    if std::env::var_os("NT_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let kept = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("no kept pictures at {}: {error}", path.display()));
    assert!(kept == text, "what the receiver shows is not the kept picture {}:\n{text}", path.display());
}

/// The `pageshow` the decoder gives the channel context for the teletext
/// page 100, which has no sub-page.
fn page_shown() -> protocol::script::Event {
    text_event(EventKind::PageShow, [0x100, 0, i32::from(Renderer::Teletext.code()), 0], "https://example.test/chan/100.tti")
}

/// Section 5.13, the worked game example (`t02-boat.teletext.ts`), as
/// the specification gives it with its one type annotation taken out,
/// run for 600 ticks with scripted keys: a boat steered between rocks. The sprites are the receiver's:
/// what the engine draws for the batches is the kept picture at three
/// moments; a boat's or a rock's move leaves as one animation operation
/// and never as rows or enhancement data; and the receiver had room for
/// every operation it was sent.
#[test]
fn the_worked_game_example_is_what_a_receiver_shows() {
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.tick_divisor = 6;
    open.keys = vec!["ArrowLeft".into(), "ArrowRight".into(), " ".into()];
    container.open_with(open, include_bytes!("teletext/110.js")).expect("the example opens");
    let mut receiver = SpriteReceiver::new("en");
    let mut pictures = Vec::new();
    let mut said = Vec::new();
    let mut moves = 0_usize;
    let mut navigated = None;
    for at in 0..600_u32 {
        // The scripted keys: right for a second, left for three, right
        // again, and the space bar now and then, which the example (the
        // specification's t02-boat) does not listen for.
        let events = match at {
            30 | 300 => vec![key(EventKind::KeyDown, "ArrowRight", 0)],
            90 | 420 => vec![key(EventKind::KeyUp, "ArrowRight", 0)],
            120 => vec![key(EventKind::KeyDown, "ArrowLeft", 0)],
            299 => vec![key(EventKind::KeyUp, "ArrowLeft", 0)],
            200 | 400 | 599 => vec![key(EventKind::KeyDown, " ", 0)],
            _ => Vec::new(),
        };
        let batch = container.step(&with_events(at, u64::from(at), events)).unwrap();
        said.extend(lines(&batch));
        if at > 0 {
            assert_eq!(batch.teletext_enhancement, None, "tick {at}: a sprite's move takes none of the page's local triplets");
            assert!(batch.teletext_rows.iter().flatten().all(|row| row.row == 1), "tick {at}: only the score's row is written");
        }
        moves += batch.animate.iter().flatten().filter(|operation| matches!(operation.kind, OperationKind::Move { .. })).count();
        navigated = navigated.or(batch.navigate.clone().map(|target| (at, target)));
        receiver.take(&batch, at);
        if matches!(at, 0 | 149 | 299 | 449 | 599) {
            pictures.push((format!("tick {at}"), receiver.picture(at)));
        }
    }
    assert_eq!(said, Vec::<String>::new());
    assert_eq!(receiver.refused, Vec::<String>::new());
    assert!(moves > 100, "{moves} moves were the receiver's to make");
    println!("the game: {moves} moves, navigated {navigated:?}, the receiver's states and cycles {:?}", receiver.states());
    expect_pictures("110.expect.txt", &pictures);
}

/// Section 5.7 through `nt.teletext`: each call's result and each
/// refusal's kind and bound, as JavaScript is given them; then what the
/// batch carries for it, and a sprite's events (sections 4.2, 4.4 and
/// 3.9).
#[test]
fn the_sprite_api_as_a_script_sees_it() {
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.flags = ContextFlags { pointer_press: true, wheel: true, ..open.flags };
    let source = script(include_str!("teletext/sprites_api.js"));
    container.open_with(open, source.as_bytes()).expect("the page opens");
    let first = container.step(&tick(0, 0)).unwrap();
    assert_checks(&lines(&first), 69);
    let _ = view(&first);
    // Two sprites are left, declared as they stand: the boat (1) moved,
    // in the overlay's layer at the lowest order, and the flagship (3,
    // since the removed "far" had 2) shown, with its cycle sent after the declaration. Their labels and
    // the wheel's list name them by their numbers; their frames are the
    // page's Local Objects, of the types their definitions give.
    let declared = first.sprites.clone().unwrap();
    let seen: Vec<_> =
        declared.iter().map(|one| (one.number, one.row, one.column, one.layer, one.order, one.shown, one.detectable, one.width, one.height)).collect();
    assert_eq!(seen, vec![(1, 6, 6, 3, -128, true, false, 3, 2), (3, 5, 5, 2, 3, true, true, 2, 2)]);
    let kinds: Vec<(ObjectSource, ObjectKind)> = declared[1].frames.iter().map(|frame| (frame.source, frame.kind)).collect();
    assert_eq!(
        kinds,
        vec![(ObjectSource::Local, ObjectKind::Passive), (ObjectSource::Local, ObjectKind::Adaptive), (ObjectSource::Local, ObjectKind::Adaptive)]
    );
    let cycle = Operation { target: Target::object(3), kind: OperationKind::Cycle { first: 1, last: 2, period: 4, once: true } };
    assert_eq!(first.animate, Some(vec![cycle]));
    assert_eq!(first.labels, Some(vec![Label { handle: 1, label: "Boat".into() }]));
    assert_eq!(first.watch.as_ref().and_then(|watch| watch.wheel.clone()), Some(vec![3]));
    assert_eq!(first.teletext_rows, None);

    // What a receiver shows: the flagship's second frame.
    let mut receiver = SpriteReceiver::new("en");
    receiver.take(&first, 0);
    let picture = receiver.picture(0);
    assert_eq!(receiver.refused, Vec::<String>::new());
    assert!(picture.contains("05 text |     #  "), "{picture}");

    // A release on the flagship is heard by it, then by nt, which is told
    // every thing under the pointer.
    let release = ints_event(EventKind::Pointer, [PointerAction::UP.number(), 5, 5, 3], &[1, 0, 0, 0, 1]);
    let pressed = container.step(&with_events(1, 1, vec![release])).unwrap();
    assert_eq!(lines(&pressed), vec!["sprite nt 2"]);
    // The once cycle ends at its last frame: the decoder says so, and the
    // class's listener hears it by the sprite's id.
    let mut ended = tick(2, 9);
    ended.cycle_ended = vec![3];
    let after = container.step(&ended).unwrap();
    assert_eq!(lines(&after), vec!["cycle ended: flagship"]);
    assert_eq!(receiver.frame(3, 9), 2);
    assert_eq!(after.sprites, None);
}

/// Section 3.1: a page with no script of its own still has the channel
/// context's sprites. The channel context draws them when it is shown
/// the page, in the overlay's layer alone, and has the whole of the
/// page's `MAX_SPRITES` when the page draws none (DEC-8009 item 4: no
/// share is kept); they are dropped when the page is hidden; the page's
/// plane is not its to draw.
#[test]
fn the_channel_context_draws_its_sprites_on_a_page_with_no_script() {
    let mut container = container();
    let channel = script(
        r#"
        const tt = nt.teletext;
        const star = { source: "public", objectNumber: 1 };
        const one = (more) => Object.assign({ frames: [star], row: 1, column: 1, rows: 1, columns: 1 }, more);
        throws("nothing to draw on before pageshow", TypeError, "the page shown is not a teletext page", () => tt.sprite("badge", one()));
        nt.addEventListener("pageshow", () => {
          tt.sprite("badge", one({ column: 39, label: "Channel" }));
          throws("the overlay's layer alone", TypeError, "the channel context draws in the overlay's layer, 3, alone", () => tt.sprite("other", one({ layer: 2 })));
          throws("and stays there", TypeError, "the channel context draws in the overlay's layer", () => tt.animation.order("badge", 1, 0));
          throws("the plane is the page's", TypeError, "only the page context draws", () => tt.page.put(1, 0, "x"));
          let made = 0;
          try { for (;;) { tt.sprite("more-" + made, one({ class: "more", row: 2, column: made % 40 })); made++; } } catch (error) { equal("refused by name", error.message.split(":")[0], "MAX_SPRITES"); }
          equal("the page's whole budget, with the badge", made + 1, tt.limits.maxSprites);
          equal("removed by class", tt.remove(".more"), made);
          tt.animation.move("badge", 2, 38);
          equal("its bounds", JSON.stringify(tt.bounds("badge")), '{"x":38,"y":2,"width":1,"height":1}');
          done();
        });
        nt.addEventListener("pagehide", () => {
          throws("dropped with the page", TypeError, "", () => tt.animation.move("badge", 1, 1));
          throws("nothing to draw on", TypeError, "the page shown is not a teletext page", () => tt.sprite("badge", one()));
          done();
        });
        done();
        "#,
    );
    container.open_with(opening(ContextId::Channel), channel.as_bytes()).unwrap();
    let opened = container.step(&tick(0, 0)).unwrap();
    assert_checks(&lines(&opened), 1);
    let shown = container.step(&with_events(1, 1, vec![page_shown()])).unwrap();
    assert_checks(&lines(&shown), 8);
    let declared = shown.sprites.clone().unwrap();
    assert_eq!(declared.iter().map(|one| (one.number, one.row, one.column, one.layer)).collect::<Vec<_>>(), vec![(1, 2, 38, 3)]);
    let star = FrameRef { source: ObjectSource::Public, kind: ObjectKind::Passive, number: ObjectNumber(1) };
    assert_eq!(declared[0].frames, vec![star], "a public object is invoked as a Passive object");
    assert_eq!(shown.labels, Some(vec![Label { handle: 1, label: "Channel".into() }]));

    let hidden = container.step(&with_events(2, 2, vec![plain_event(EventKind::PageHide, [0x100, 0, 0, 0])])).unwrap();
    assert_checks(&lines(&hidden), 10);
    // Shown the page again, it draws again, on a state of its own.
    let again = container.step(&with_events(3, 3, vec![page_shown()])).unwrap();
    assert_checks(&lines(&again), 17);
    assert_eq!(again.sprites.as_ref().map(Vec::len), Some(1));
}

/// Section 3.1: the two levels on one page. They share one budget of the
/// page's sprites, with no share kept for either (DEC-8009 item 4),
/// neither can name the other's sprite, and the page's frames are its
/// Local Objects while the channel's are public.
#[test]
fn the_two_levels_share_a_pages_sprites_without_reaching_each_others() {
    let mut container = container();
    let channel = script(
        r#"
        nt.addEventListener("pageshow", () => {
          nt.teletext.sprite("c", { frames: [{ source: "public", objectNumber: 2 }], row: 3, column: 3, rows: 1, columns: 1 });
          equal("the page's sprites are counted with its own", nt.budget().renderer.sprites.used, 3);
          throws("the page's sprite is not the channel's to change", TypeError, "", () => nt.teletext.animation.move("one", 1, 1));
          done();
        });
        "#,
    );
    let page = script(
        r#"
        const tt = nt.teletext;
        tt.defineObject("p", tt.block(1, 1).cell(0, 0, { char: "p" }).definition());
        const one = (more) => Object.assign({ frames: ["p"], row: 2, column: 2, rows: 1, columns: 1 }, more);
        tt.sprite("one", one());
        tt.sprite("two", one({ column: 4, layer: 3 }));
        equal("numbers rise", JSON.stringify(nt.budget().renderer.sprites), '{"used":2,"limit":' + tt.limits.maxSprites + ',"unit":"sprites","source":{"kind":"record","reference":"ANIM-7"}}');
        nt.addEventListener("tick", () => {
          let made = 0;
          try { for (;;) { tt.sprite("more-" + made, one({ row: 5, column: 5 })); made++; } } catch (error) { equal("refused by name", error.message.split(":")[0], "MAX_SPRITES"); }
          equal("the whole budget, the channel's one beside it", made + 3, tt.limits.maxSprites);
          equal("all of them", nt.budget().renderer.sprites.used, tt.limits.maxSprites);
          throws("the channel's sprite is not the page's to change", TypeError, "", () => tt.animation.move("c", 1, 1));
          done();
        });
        done();
        "#,
    );
    container.open_with(opening(ContextId::Channel), channel.as_bytes()).unwrap();
    let mut open = opening(ContextId::Page);
    open.tick_divisor = 1;
    container.open_with(open, page.as_bytes()).unwrap();
    let first = container.step(&with_events(0, 0, vec![page_shown()])).unwrap();
    assert_checks(&lines(&first), 8);
    let declared = first.sprites.clone().unwrap();
    assert_eq!(declared.len(), MAX_SPRITES);
    let public = declared.iter().filter(|one| one.frames[0].source == ObjectSource::Public).count();
    assert_eq!(public, 1, "the channel context's frame is public, the page context's Local");
    let mut receiver = SpriteReceiver::new("en");
    receiver.take(&first, 0);
    let picture = receiver.picture(0);
    assert!(picture.contains("02 text |  p p"), "{picture}");
}

/// The column triplets of controls (column mode 00101) in `triplets`:
/// one where each control starts on a row.
fn control_triplets(triplets: &[protocol::script::batch::Triplet]) -> usize {
    triplets.iter().filter(|triplet| usize::from(triplet.address) < COLUMNS && triplet.mode == MODE_CONTROL).count()
}

/// Section 3.1 and DEC-7766 (TODO-7961): on a teletext page the channel
/// context declares controls, and defines Local Objects of its own that
/// its sprites show, within the page's `MAX_CONTROLS` and `MAX_SPRITES`,
/// which it shares with the page with no share of its own (DEC-8009
/// item 4, which withdrew `CHANNEL_SHARE_SPRITES`), on a page
/// with no script of its own; the page's X/26 carries them, a receiver
/// draws the sprite's Local Object, and they go with the page. This failed
/// on 50771b6d, which refused both from the channel context.
#[test]
fn the_channel_context_declares_controls_and_shows_its_own_local_objects() {
    let mut container = container();
    let channel = script(
        r#"
        const tt = nt.teletext;
        nt.addEventListener("pageshow", () => {
          tt.defineObject("time", tt.block(5, 1).text(0, 0, "12:34").definition());
          tt.sprite("clock", { frames: ["time"], row: 1, column: 35, rows: 1, columns: 5, label: "Clock" });
          equal("a control gives nothing", tt.control("home", 2, 0, 4, { label: "Home" }), undefined);
          equal("its bounds", JSON.stringify(tt.bounds("home")), '{"x":0,"y":2,"width":4,"height":1}');
          tt.sprite("spare", { frames: ["time"], row: 3, column: 0, rows: 1, columns: 5 });
          tt.control("more", 4, 0, 4);
          equal("no share holds it back", tt.control("past", 5, 0, 4), undefined);
          tt.control("more", 6, 0, 4);
          equal("a control replaced", JSON.stringify(tt.bounds("more")), '{"x":0,"y":6,"width":4,"height":1}');
          equal("removed", tt.remove("spare"), 1);
          done();
        });
        nt.addEventListener("pagehide", () => {
          throws("its controls go with the page", TypeError, "", () => tt.animation.hide("home"));
          done();
        });
        "#,
    );
    container.open_with(opening(ContextId::Channel), channel.as_bytes()).unwrap();
    let shown = container.step(&with_events(0, 0, vec![page_shown()])).unwrap();
    assert_checks(&lines(&shown), 5);
    let triplets = shown.teletext_enhancement.clone().expect("the channel's controls and object are the page's X/26");
    assert_eq!(control_triplets(&triplets), 3, "three controls of the channel's: {triplets:?}");
    let declared = shown.sprites.clone().unwrap();
    assert_eq!(declared.iter().map(|one| (one.number, one.row, one.column, one.layer)).collect::<Vec<_>>(), vec![(1, 1, 35, 3)]);
    assert_eq!(declared[0].frames.iter().map(|frame| (frame.source, frame.kind)).collect::<Vec<_>>(), vec![(ObjectSource::Local, ObjectKind::Passive)]);
    let mut receiver = SpriteReceiver::new("en");
    receiver.take(&shown, 0);
    let picture = receiver.picture(0);
    assert_eq!(receiver.refused, Vec::<String>::new());
    assert!(picture.contains("12:34"), "the channel's Local Object drawn by its sprite:\n{picture}");
    let hidden = container.step(&with_events(1, 1, vec![plain_event(EventKind::PageHide, [0x100, 0, 0, 0])])).unwrap();
    assert_checks(&lines(&hidden), 6);
}

/// Section 3.1 (TODO-7961): the two levels' Local Objects are apart. Each
/// names its own, an id the same in both names two objects, each
/// context's sprite shows its own, and the channel's objects and controls
/// are laid out after the page's in the X/26 the page's script sends.
#[test]
fn the_two_levels_local_objects_and_controls_are_apart() {
    let mut container = container();
    let channel = script(
        r#"
        const tt = nt.teletext;
        nt.addEventListener("pageshow", () => {
          tt.defineObject("mark", tt.block(1, 1).text(0, 0, "c").definition());
          tt.sprite("theirs", { frames: ["mark"], row: 3, column: 3, rows: 1, columns: 1 });
          tt.control("home", 20, 0, 4);
          throws("the page's control is not the channel's", TypeError, "", () => tt.animation.hide("door"));
          done();
        });
        "#,
    );
    let page = script(
        r#"
        const tt = nt.teletext;
        tt.defineObject("mark", tt.block(1, 1).text(0, 0, "p").definition());
        tt.sprite("mine", { frames: ["mark"], row: 2, column: 2, rows: 1, columns: 1 });
        tt.control("door", 10, 0, 4);
        let ticks = 0;
        nt.addEventListener("tick", () => {
          if (++ticks < 2) return;
          throws("the channel's control is not the page's", TypeError, "", () => tt.animation.hide("home"));
          tt.removeObject("mark");
          done();
        });
        done();
        "#,
    );
    container.open_with(opening(ContextId::Channel), channel.as_bytes()).unwrap();
    let mut open = opening(ContextId::Page);
    open.tick_divisor = 1;
    container.open_with(open, page.as_bytes()).unwrap();
    let first = container.step(&with_events(0, 0, vec![page_shown()])).unwrap();
    assert_checks(&lines(&first), 1);
    let triplets = first.teletext_enhancement.clone().unwrap();
    assert_eq!(control_triplets(&triplets), 2, "the page's control and the channel's: {triplets:?}");
    let declared = first.sprites.clone().unwrap();
    assert_eq!(declared.len(), 2);
    let numbers: Vec<_> = declared.iter().map(|one| (one.frames[0].source, one.frames[0].number)).collect();
    assert!(numbers.iter().all(|(source, _)| *source == ObjectSource::Local), "{numbers:?}");
    assert_ne!(numbers[0].1, numbers[1].1, "one id, two objects");
    let mut receiver = SpriteReceiver::new("en");
    receiver.take(&first, 0);
    let picture = receiver.picture(0);
    assert!(picture.contains("02 text |  p") && picture.contains("03 text |   c"), "{picture}");
    // The page's object removed, the channel's of the same id is kept.
    let after = container.step(&tick(1, 1)).unwrap();
    assert_checks(&lines(&after), 1);
    receiver.take(&after, 1);
    let picture = receiver.picture(1);
    assert!(!picture.contains("02 text |  p") && picture.contains("03 text |   c"), "{picture}");
}

/// The engine pools a sub-page's sprites' frames, `MAX_POOLED_FRAMES`
/// (4,009) of them (ANIM-7, DEC-8017), and the decoder refuses a batch
/// whose sprites would pass it, which ends the script host. So the host
/// refuses the call that would pass the pool, naming it, and every
/// declaration it sends is one the engine takes: fifteen sprites of 255
/// frames and a sixteenth of the 184 left fill the pool exactly; a frame
/// more, by `sprite` or by `set`, is a `RangeError MAX_POOLED_FRAMES`; a
/// sprite replaced by its id is counted once (DEC-8338; the limits
/// audit's T-1).
#[test]
fn the_sprites_frames_are_refused_past_the_engines_pool_at_the_call() {
    let full = MAX_POOLED_FRAMES / MAX_OBJECT_FRAMES;
    let left = MAX_POOLED_FRAMES - full * MAX_OBJECT_FRAMES;
    let mut container = container();
    let page = script(&format!(
        r#"
        const tt = nt.teletext;
        const star = {{ source: "public", objectNumber: 1 }};
        const frames = (count) => Array.from({{ length: count }}, () => star);
        const one = (count, column) => ({{ frames: frames(count), row: 2, column, rows: 1, columns: 1 }});
        equal("published", tt.limits.maxPooledFrames, {MAX_POOLED_FRAMES});
        for (let made = 0; made < {full}; made++) tt.sprite("full-" + made, one({MAX_OBJECT_FRAMES}, made));
        throws("a frame past the pool", RangeError, "MAX_POOLED_FRAMES", () => tt.sprite("last", one({left} + 1, 20)));
        tt.sprite("last", one({left}, 20));
        throws("set past the pool", RangeError, "MAX_POOLED_FRAMES", () => tt.set("last", {{ frames: frames({left} + 1) }}));
        tt.sprite("full-0", one({MAX_OBJECT_FRAMES}, 30));
        tt.set("full-1", {{ frames: frames({MAX_OBJECT_FRAMES}) }});
        throws("one sprite more, of one frame", RangeError, "MAX_POOLED_FRAMES", () => tt.sprite("more", one(1, 31)));
        done();
        "#
    ));
    container.open_with(opening(ContextId::Page), page.as_bytes()).unwrap();
    let batch = container.step(&tick(0, 0)).unwrap();
    assert_checks(&lines(&batch), 4);
    let declared = batch.sprites.clone().unwrap();
    assert_eq!(declared.iter().map(|sprite| sprite.frames.len()).sum::<usize>(), MAX_POOLED_FRAMES);
    let mut receiver = SpriteReceiver::new("en");
    receiver.take(&batch, 0);
    assert_eq!(receiver.refused, Vec::<String>::new());
    assert!(container.stopped().is_none());
}

/// What the hostile sprite page's host may hold beside what it held
/// before, a sprite: the page's sprites are all `MAX_SPRITES` of them by the
/// flood's end (127 since the engine's DEC-8009 item 3), each at most its
/// entry, the flood's sixteen frames and their names, under 512 bytes
/// (about 300 measured on 13 December 2026). A leak of what the refused
/// calls asked for would pass it with the 4,096 bytes left for the rest.
const HELD_SPRITE_BYTES: usize = 512;

/// The security review's leads on host memory and on bounds (TODO-7272,
/// as TODO-7336 gives them to this work package; section 10.1 rules 3, 4
/// and 7): a page that asks on every tick for far more sprites and frames
/// than a page has, names objects it never defined, and works ids that
/// are gone and values past every range, is refused each by name; the
/// host holds no more for it than a page's sprites; every batch is a
/// message the link takes; and the receiver has room for every operation
/// it is sent.
#[test]
fn a_hostile_page_cannot_pass_the_sprites_or_grow_the_host() {
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.tick_divisor = 1;
    container.open_with(open, include_bytes!("teletext/hostile_sprites.js")).unwrap();
    let before = container.host_bytes();
    let mut receiver = SpriteReceiver::new("en");
    let mut said = Vec::new();
    for at in 0..12_u32 {
        let batch = container.step(&tick(at, u64::from(at))).unwrap();
        let _ = view(&batch);
        assert!(batch.sprites.as_ref().is_none_or(|sprites| sprites.len() <= MAX_SPRITES));
        receiver.take(&batch, at);
        let _ = receiver.grid(at);
        let (states, cycling) = receiver.states();
        assert!(states <= MAX_SPRITES + MAX_CONTROLS && cycling <= MAX_SPRITES, "tick {at}: {states} states, {cycling} cycling");
        said.extend(lines(&batch));
    }
    assert_eq!(receiver.refused, Vec::<String>::new());
    assert_eq!(said.len(), 12, "{said:#?}");
    // MAX_WHEEL_THINGS, the rule table's MAX_POINTER_OBJECTS, is past the
    // sprites a page may hold, so the wheel refuses none of them.
    const { assert!(MAX_SPRITES < protocol::script::batch::MAX_WHEEL_THINGS) };
    let last = said.last().unwrap();
    for bound in ["MAX_SPRITES", "MAX_OBJECT_FRAMES", "OBJECT_NUMBER_BITS", "TELETEXT_ROWS", "MAX_SPRITE_ROW", "LAST_LAYER", "SPRITE_ORDER", "TypeError"] {
        assert!(last.contains(&format!("\"{bound}\":")), "nothing was refused by {bound}: {last}");
    }
    println!("{last}");
    assert!(
        container.host_bytes() <= before + MAX_SPRITES * HELD_SPRITE_BYTES + 4096 && container.host_bytes() <= MAX_HOST_STATE_BYTES,
        "{} bytes held, {before} before",
        container.host_bytes()
    );
    assert!(container.stopped().is_none());
}

/// ANIM-6 as section 5.7 surfaces it after DEC-8009 item 3: the receiver
/// holds an animation state for every sprite and every control, and any
/// of them may cycle, so a page that gives every control a look and every
/// sprite a frame and a cycle on every tick is refused nothing, more of
/// its sprites cycle at once than the 16 the engine allowed before, and
/// the engine, given the batches, never meets an operation it has no
/// state or no cycle for, though sprites are made and removed throughout.
/// It needs the engine's DEC-8009 change (its states sized as
/// `MAX_SPRITES + MAX_CONTROLS`, its count of cycling objects withdrawn).
#[test]
fn a_hostile_page_cannot_ask_the_receiver_for_more_animation_state_than_it_has() {
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.tick_divisor = 1;
    container.open_with(open, include_bytes!("teletext/hostile_states.js")).unwrap();
    let mut receiver = SpriteReceiver::new("en");
    let batches: Vec<Batch> = run(&mut container, 0, 40).into_iter().map(Result::unwrap).collect();
    let mut most = (0, 0);
    for (at, batch) in (0_u32..).zip(&batches) {
        let _ = view(batch);
        receiver.take(batch, at);
        let (states, cycling) = receiver.states();
        most = (most.0.max(states), most.1.max(cycling));
    }
    assert_eq!(receiver.refused, Vec::<String>::new());
    let said = all_lines(&batches.into_iter().map(Ok).collect::<Vec<_>>());
    let last = said.last().unwrap();
    assert_eq!(last, "{}", "nothing is refused");
    // 17 sprites ask to cycle at once, one more than the engine's
    // withdrawn `MAX_CYCLING_OBJECTS`.
    let cycling_asked = 17;
    assert!(most.0 <= MAX_SPRITES + MAX_CONTROLS && most.1 >= cycling_asked, "the receiver held {most:?} states and cycles at most");
    println!("{last}; the receiver held {most:?} states and cycles at most");
}

/// Sections 3.9 and 5.7 (TODO-7736): a host-run animation runs with no
/// script. On a page that asks for no tick, each tick's step moves the
/// sprite while no callback of the script is entered; the end is told
/// once, and `finished` resolves completed with the sprite where the
/// animation left it.
#[test]
fn an_animation_only_tick_enters_no_script() {
    let source = script(
        r#"
const tt = nt.teletext;
tt.sprite("s", { frames: [{ source: "public", objectNumber: 0 }], row: 1, column: 0, rows: 1, columns: 1 });
tt.animate("s", [{ column: 6 }], { duration: 100 }).finished.then((result) => { equal("completed", result.completed, true); equal("arrived", tt.bounds("s").x, 6); done(); });
"#,
    );
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.tick_divisor = 0;
    container.open_with(open, source.as_bytes()).expect("the page opens");
    let mut log = lines(&container.step(&tick(0, 0)).unwrap());
    let mut quiet_moves = Vec::new();
    for at in 1..12_u32 {
        let entered = container.costs().callbacks;
        let batch = container.step(&tick(at, u64::from(at))).unwrap();
        let said = lines(&batch);
        let moves: Vec<i16> =
            batch.animate.iter().flatten().filter_map(|operation| if let OperationKind::Move { x, .. } = operation.kind { Some(x) } else { None }).collect();
        if said.is_empty() {
            assert_eq!(container.costs().callbacks, entered, "tick {at}: a tick of animation alone entered the script");
            quiet_moves.extend(moves);
        }
        log.extend(said);
    }
    assert_eq!(quiet_moves, vec![1, 2, 3, 4, 5, 6], "every move was sent with no script running");
    assert_checks(&log, 2);
}
