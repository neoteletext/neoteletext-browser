//! `nt.naplps` version 3 as a script sees it (script-api.md section 7;
//! TODO-7734 step 3): JavaScript run in the container through the
//! prelude, each call's document sent as JSON, and the batches' NAPLPS
//! played by the NAPLPS renderer at the pinned commit as the browser's
//! decoder plays it, read whole.
#![allow(clippy::unwrap_used, clippy::arithmetic_side_effects, clippy::indexing_slicing, clippy::panic, reason = "tests")]

mod common;
mod naplps_drawn;

use common::{Opens as _, assert_checks, container, ints_event, lines, opening, script, tick, view, with_events};
use naplps_drawn::{Receiver, renderer_object_bytes};
use neoteletext_script::Container;
use neoteletext_script::host::naplps::BACKDROP_HANDLE;
use neoteletext_script::host::naplps::limits::MAX_OBJECT_STATE_BYTES;
use neoteletext_script::limits::{MAX_BATCH_BYTES, MAX_HOST_STATE_BYTES};
use neoteletext_script::ops::PointerAction;
use protocol::script::{Batch, ContextId, EventKind, Renderer, Step};

/// A container with a page context on a NAPLPS page running `source`.
fn naplps_page(source: &str) -> Container {
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.renderer = Renderer::Naplps;
    container.open_with(open, source.as_bytes()).expect("the page opens");
    container
}

/// Steps the container and gives the receiver what the batch appends.
fn step(container: &mut Container, receiver: &mut Receiver, step: &Step) -> Batch {
    let batch = container.step(step).expect("the step is answered");
    view(&batch);
    receiver.take_batch(&batch);
    batch
}

/// The receiver read every byte it was given: nothing passed over or refused.
fn read_whole(receiver: &Receiver) {
    let diagnostics = receiver.terminal.diagnostics();
    assert_eq!((diagnostics.passed_over, diagnostics.refusals), (0, [0; naplps::REFUSAL_KINDS]), "{diagnostics:?}");
}

/// Sections 7.1 to 7.7 and 7.11 through the prelude: what the namespace
/// holds, the grid's arithmetic, the colour map, a paint and its refusals
/// by name, measure, and the painted event on the picture stream.
#[test]
fn a_script_paints_through_nt_naplps() {
    let mut container = naplps_page(&script(
        r##"
        const n = nt.naplps;
        check("frozen", Object.isFrozen(n) && Object.isFrozen(n.colorMap) && Object.isFrozen(n.animation) && Object.isFrozen(n.limits));
        equal("renderer", nt.page.renderer, "naplps");
        equal("the raster", n.limits.rasterWidth + " by " + n.limits.rasterHeight, "960 by 540");
        equal("the grid", n.limits.textColumns + " by " + n.limits.textRows, "80 by 27");
        equal("the display area", n.displayArea.height, 0.5625);
        equal("the top left cell", JSON.stringify(n.cell(0, 0)), JSON.stringify({ x: 0, y: 520 / 960, width: 12 / 960, height: 20 / 960 }));
        equal("the bottom right cell", JSON.stringify(n.cell(26, 79)), JSON.stringify({ x: 948 / 960, y: 0, width: 12 / 960, height: 20 / 960 }));
        throws("a row past the grid", RangeError, "GRID_ROWS", () => n.cell(27, 0));
        const sky = n.colorMap.define("sky", { green: 0.2, red: 0.0667, blue: 0.4 });
        check("an entry of the map", Number.isInteger(sky) && sky >= 0 && sky < 16);
        throws("a colour's form", TypeError, "", () => n.colorMap.define("sea", "#024"));
        throws("an entry past the map", RangeError, "", () => n.colorMap.set(16, { green: 0, red: 0, blue: 0 }));
        equal("a paint", n.paint([
          { op: "selectColor", entry: sky },
          { op: "setRectangle", filled: true, pairs: [[[0.1, 0.1], [0.2, 0.1]]] },
          { op: "line", to: [[0.1, 0.4], [0.3, 0.45]] },
          { op: "gridText", row: 1, column: 2, text: "Text on the grid" },
          { op: "raw", bytes: new Uint8Array([0x0e, 0x24, 0x50, 0x48, 0x40, 0x1a]) },
          { op: "wait", tenths: 2 },
        ]), undefined);
        throws("an op the standard has not", TypeError, "", () => n.paint([{ op: "circle" }]));
        throws("a coordinate past the unit screen", RangeError, "", () => n.paint([{ op: "pointSet", to: [1, 0] }]));
        throws("RESET in a fragment", TypeError, "", () => n.paint([{ op: "raw", bytes: [0x0e, 0x20, 0x7f, 0x7f] }]));
        throws("a blink too fast", RangeError, "MIN_BLINK_CYCLE_TENTHS", () => n.paint([{ op: "blink", groups: [{ to: 0, on: 1, off: 1 }] }]));
        const size = n.measure("abc");
        check("measure", Math.abs(size.width - 0.075) < 1e-9 && Math.abs(size.height - 0.0390625) < 1e-9);
        throws("not built yet", TypeError, "nt.naplps.animate", () => n.animate("x", [], {}));
        n.onPainted(() => console.log("painted heard"));
        done();
    "##,
    ));
    let mut receiver = Receiver::new();
    let first = step(&mut container, &mut receiver, &tick(0, 0));
    assert_checks(&lines(&first), 18);
    assert_eq!(first.watch.as_ref().and_then(|watch| watch.painted.clone()), Some(vec![BACKDROP_HANDLE]), "the decoder is asked to watch the stream");
    let append = first.naplps.as_ref().expect("the paint");
    assert!(append.new_generation && append.bytes.starts_with(&[0x0E, 0x20, 0x7F, 0x7F]), "a generation opens with RESET 7/15 7/15");
    receiver.advance(6);
    read_whole(&receiver);
    let painted = step(&mut container, &mut receiver, &Step { painted: vec![BACKDROP_HANDLE], ..tick(1, 1) });
    assert_eq!(lines(&painted), ["painted heard"]);
}

/// Section 7.10 through the prelude: objects and regions by id, their
/// bounds, overlaps and hits; pointer events heard by id with the unit
/// screen's point, then by nt with the same point (section 4.4); a
/// listener refused on what picking never reports.
#[test]
fn a_script_places_objects_and_hears_the_pointer_on_them() {
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.renderer = Renderer::Naplps;
    open.flags.pointer_press = true;
    container
        .open_with(
            open,
            script(
                r#"
        const n = nt.naplps;
        n.defineMacro("dot", [{ op: "point", to: [[0, 0]] }]);
        n.object("boat", { frames: ["dot"], x: 0.25, y: 0.25, width: 0.125, height: 0.0625, detectable: true, class: "afloat", label: "Boat" });
        n.region("buoy", { cover: 0, x: 0.3, y: 0.25, width: 0.05, height: 0.05, class: "afloat" });
        equal("bounds", JSON.stringify(n.bounds("boat")), JSON.stringify({ x: 0.25, y: 0.25, width: 0.125, height: 0.0625 }));
        equal("overlaps", n.overlaps("boat", "buoy"), true);
        equal("hits", JSON.stringify(n.hits("boat", ".afloat")), '["buoy"]');
        throws("a listener on what is not detectable", TypeError, "a pointer listener", () => n.on("pointerdown", "buoy", () => {}));
        n.on("pointerdown", "boat", (e) => console.log("pressed " + e.id + " " + e.path.join(">") + " " + e.x + " " + e.y + " " + e.localX + " " + e.localY));
        nt.addEventListener("pointerdown", (e) => console.log("nt heard " + e.type + " " + e.x + " " + e.y + " " + e.localX + " " + e.localY));
        n.animation.move("boat", 0.5, 0.25);
        equal("moved", n.bounds("boat").x, 0.5);
        equal("set by class", n.set(".afloat", { shown: false }), 2);
        equal("hidden has no bounds", n.bounds("boat"), null);
        n.set("boat", { shown: true });
        done();
    "#,
            )
            .as_bytes(),
        )
        .expect("the page opens");
    let mut receiver = Receiver::new();
    let first = step(&mut container, &mut receiver, &tick(0, 0));
    assert_checks(&lines(&first), 7);
    let record = first.naplps_objects.as_ref().expect("the objects record");
    assert_eq!(
        record.objects.iter().map(|object| (object.x, object.y, object.width, object.height)).collect::<Vec<_>>(),
        [(480, 240, 120, 60), (288, 252, 48, 48)]
    );
    assert_eq!(record.objects[0].label, "Boat");
    // A press on the boat at dot (482, 279): x 482 / 960, y (539 - 279) / 960.
    let handle = (5 << 24) | i32::from(record.objects[0].number);
    let press = ints_event(EventKind::Pointer, [PointerAction::DOWN.number() | 1024, 482, 279, handle], &[1, 1, 2, 59]);
    let pressed = container.step(&with_events(1, 1, vec![press])).expect("the step is answered");
    let (x, y) = (482.0_f64 / 960.0, 260.0_f64 / 960.0);
    // Section 4.4's propagation row: the object, then nt, each with the
    // unit screen's point and the point from the boat's lower-left corner
    // (TODO-7969: nt heard the host's dot, 482 279 2 59, before).
    assert_eq!(
        lines(&pressed),
        [format!("pressed boat boat {x} {y} {} {}", x - 0.5, y - 0.25), format!("nt heard pointerdown {x} {y} {} {}", x - 0.5, y - 0.25)]
    );
}

/// Sections 4.2 and 7.10 (TODO-7978 item 3): `nt.naplps.on("click")` is
/// heard as the release over the object pressed, as on ReGIS and
/// teletext, where it was registered as a type nothing raises; a type no
/// object or region has is refused. Section 3.4: `nt.pointer` is in the
/// unit screen, y up, as the events are (TODO-7969), not the host's dot.
#[test]
fn a_naplps_click_is_heard_and_the_pointer_state_is_the_unit_screen() {
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.renderer = Renderer::Naplps;
    open.flags.pointer_press = true;
    container
        .open_with(
            open,
            script(
                r#"
        const n = nt.naplps;
        n.defineMacro("dot", [{ op: "point", to: [[0, 0]] }]);
        n.object("boat", { frames: ["dot"], x: 0.5, y: 0.25, width: 0.125, height: 0.0625, detectable: true });
        throws("a type no object has", TypeError, 'nt.naplps.on: "press" is not an event of an object or region', () => n.on("press", "boat", () => {}));
        n.on("click", "boat", (e) => console.log("clicked " + e.type + " " + e.id + " " + e.x + " " + e.y));
        nt.addEventListener("pointerdown", () => { const p = nt.pointer; console.log("state " + p.x + " " + p.y + " " + p.inside); });
        done();
    "#,
            )
            .as_bytes(),
        )
        .expect("the page opens");
    let mut receiver = Receiver::new();
    let first = step(&mut container, &mut receiver, &tick(0, 0));
    assert_checks(&lines(&first), 1);
    let record = first.naplps_objects.as_ref().expect("the objects record");
    let handle = (5 << 24) | i32::from(record.objects[0].number);
    let at = |action: PointerAction| ints_event(EventKind::Pointer, [action.number() | 1024, 482, 279, handle], &[1, 1, 2, 59]);
    let pressed = container.step(&with_events(1, 1, vec![at(PointerAction::DOWN), at(PointerAction::UP)])).expect("the step is answered");
    let (x, y) = (482.0_f64 / 960.0, 260.0_f64 / 960.0);
    assert_eq!(lines(&pressed), [format!("state {x} {y} true"), format!("clicked click boat {x} {y}")]);
}

/// Section 7 and section 3.1: `nt.naplps` is not on a page drawn by
/// another renderer.
#[test]
fn nt_naplps_is_only_on_a_naplps_page() {
    let source = script(r#"equal("naplps", typeof nt.naplps, "undefined"); done();"#);
    let mut teletext = container();
    teletext.open_with(opening(ContextId::Page), source.as_bytes()).unwrap();
    assert_checks(&lines(&teletext.step(&tick(0, 0)).unwrap()), 1);
}

/// The worked harbour page, version 3 (also run by the script host's
/// decoder test and the trusted core's loading test): it paints, is read
/// whole, and its keys light the lamp by the colour map alone and blink it.
#[test]
fn the_harbour_page_paints_and_its_keys_change_the_colour_map() {
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.renderer = Renderer::Naplps;
    open.keys = vec!["l".into(), "b".into()];
    container.open_with(open, include_bytes!("naplps_page/harbour-hatched.js")).expect("the page opens");
    let mut receiver = Receiver::new();
    let first = step(&mut container, &mut receiver, &tick(0, 0));
    assert_eq!(lines(&first), Vec::<String>::new());
    assert!(first.naplps.as_ref().is_some_and(|append| append.new_generation));
    receiver.advance(20);
    read_whole(&receiver);
    for (at, name) in [(1, "l"), (2, "b")] {
        let batch = step(&mut container, &mut receiver, &with_events(at, u64::from(at), vec![common::key(EventKind::KeyDown, name, 0)]));
        assert_eq!(lines(&batch), Vec::<String>::new());
        let bytes = &batch.naplps.as_ref().expect("the change").bytes;
        assert!(bytes.contains(&if name == "l" { 0x3C } else { 0x3F }), "SET COLOR or BLINK: {bytes:02X?}");
        receiver.advance(1);
        read_whole(&receiver);
    }
}

/// Section 10.1 rule 7 and the security review's finding S-06
/// (TODO-7272, TODO-7336 item 1), for definitions and the objects record:
/// a script that defines, redefines, places, animates, removes and
/// repaints as much as it can on every tick makes the host hold and send
/// no more than the named bounds, every batch is a message the link takes
/// whole, and the page is not stopped for it.
#[test]
fn a_script_that_defines_and_places_without_end_stays_inside_the_bounds() {
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.renderer = Renderer::Naplps;
    open.tick_divisor = 1;
    container.open_with(open, include_bytes!("naplps_page/hostile-cast.js")).expect("the page opens");
    let (mut floods, mut objects, mut held) = (0, 0, 0);
    for at in 0..8_u32 {
        let batch = container.step(&tick(at, u64::from(at))).expect("the step is answered");
        let lines = lines(&batch);
        assert!(lines.iter().all(|line| line.starts_with("flood ")), "{lines:?}");
        floods += lines.len();
        view(&batch);
        objects = objects.max(batch.naplps_objects.as_ref().map_or(0, |record| record.objects.len()));
        held = held.max(renderer_object_bytes(&batch));
        assert!(container.host_bytes() <= MAX_HOST_STATE_BYTES, "tick {at}: the host holds {}", container.host_bytes());
        assert_eq!(container.stop_reason(), None, "tick {at}");
    }
    // The receiver's memory for objects was filled and not passed: the
    // page has the whole of it, with no share kept for the channel, and
    // no count of objects or operations holds it to less (DEC-8009 items
    // 1 and 4; DEC-7745). The objects' bytes a step sends are held to its output by
    // `view`, which writes every batch as the link does.
    assert!(floods >= 8, "{floods} floods");
    assert!(held <= MAX_OBJECT_STATE_BYTES, "{held} bytes of {objects} objects");
    assert!(objects > 56, "{objects} objects: more than the page's old share");
}

/// Section 10.1 rule 7 and the security review's finding S-06
/// (TODO-7272, TODO-7336 item 1), for NAPLPS: a script that paints as
/// much as it can, every way it can, on every tick, makes the host hold
/// and send no more than the named bounds, and is not stopped for it:
/// each call past a bound throws and the page goes on.
#[test]
fn a_script_that_paints_without_end_stays_inside_the_bounds() {
    /// The withdrawn bound on one callback's NAPLPS bytes.
    const WITHDRAWN_CALLBACK_BYTES: usize = 65_536;
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.renderer = Renderer::Naplps;
    open.tick_divisor = 1;
    container.open_with(open, include_bytes!("naplps_page/hostile-paint.js")).expect("the page opens");
    let (mut most, mut floods) = (0, 0);
    for at in 0..8_u32 {
        let batch = container.step(&tick(at, u64::from(at))).expect("the step is answered");
        let lines = lines(&batch);
        assert!(lines.iter().all(|line| line.starts_with("flood ")), "{lines:?}");
        floods += lines.len();
        let bytes = batch.naplps.as_ref().map_or(0, |append| append.bytes.len());
        assert!(bytes <= MAX_BATCH_BYTES, "tick {at}: {bytes} bytes in one batch");
        most = most.max(bytes);
        assert!(container.host_bytes() <= MAX_HOST_STATE_BYTES, "tick {at}: the host holds {}", container.host_bytes());
        assert_eq!(container.stop_reason(), None, "tick {at}");
    }
    // The floods ran, at the top level and on the ticks, and the script
    // appended more in a step than the withdrawn bound on one callback's
    // bytes (`NAPLPS_MAX_BYTES_PER_CALLBACK`, 65,536; DEC-8338), within the
    // step's output; each flood's repaint replaces what the step held
    // before it. A second's drawing is the decoder's to hold, by the
    // renderer's work (DEC-8009 item 2).
    assert!(floods >= 8, "{floods} floods");
    assert!(most > WITHDRAWN_CALLBACK_BYTES, "{most}");
}

/// Host-run animation through the prelude (script-api.md sections 3.9 and
/// 7.11): `animate` moves an object with no script running, `bounds`
/// follows it, `finished` resolves completed; `animateColor` of an entry
/// ends when `colorMap.set` writes the same entry, completed false.
#[test]
fn host_run_animation_through_the_prelude() {
    let source = script(
        r#"
const n = nt.naplps;
n.defineMacro("dot", [{ op: "point", to: [[0, 0]] }]);
n.object("boat", { frames: ["dot"], x: 0.25, y: 0.25, width: 0.125, height: 0.0625 });
const sailing = n.animate("boat", [{ x: 0.5 }], { duration: 100, easing: "linear" });
equal("running", sailing.playState, "running");
const glow = n.animateColor(3, [{ color: { green: 0, red: 0, blue: 0 } }, { color: { green: 1, red: 1, blue: 1 } }], { duration: 1000, iterations: Infinity });
glow.finished.then((result) => equal("replaced by colorMap.set", result.completed, false));
sailing.finished.then((result) => { equal("completed", result.completed, true); equal("arrived", n.bounds("boat").x, 0.5); done(); });
let ticks = 0;
nt.addEventListener("tick", () => { ticks++; if (ticks === 3) { check("part way", n.bounds("boat").x > 0.25 && n.bounds("boat").x < 0.5); n.colorMap.set(3, { green: 1, red: 0, blue: 0 }); } });
"#,
    );
    // The page hears every tick (its tick divisor 1), as the script's
    // part-way check needs.
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.renderer = Renderer::Naplps;
    open.tick_divisor = 1;
    container.open_with(open, source.as_bytes()).expect("the page opens");
    let mut log = Vec::new();
    for at in 0..12 {
        log.extend(lines(&container.step(&tick(at, u64::from(at))).unwrap()));
    }
    assert_checks(&log, 5);
}

/// DEC-8338, withdrawing `NAPLPS_MAX_BYTES_PER_CALLBACK` (65,536 bytes): one
/// callback appends as much NAPLPS as the step's output holds
/// (`MAX_BATCH_BYTES`), and its drawing is the decoder's drawing meter's to
/// pace. Here 200 paints of 500 characters, about 100,000 bytes, in one
/// callback. Before, the paints past 65,536 bytes were a `RangeError`
/// naming `NAPLPS_MAX_BYTES_PER_CALLBACK`.
#[test]
fn one_callback_appends_past_sixty_four_kibibytes_within_the_steps_output() {
    let source = script(
        r#"
        const n = nt.naplps;
        let thrown = "";
        try {
            for (let i = 0; i < 200; i++) n.paint([{ op: "characters", text: "x".repeat(500) }]);
        } catch (error) {
            thrown = String(error);
        }
        equal("every paint is taken", thrown, "");
        done();
    "#,
    );
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.renderer = Renderer::Naplps;
    container.open_with(open, source.as_bytes()).expect("the page opens");
    let batch = container.step(&tick(0, 0)).unwrap();
    assert_checks(&lines(&batch), 1);
    let bytes = batch.naplps.as_ref().map_or(0, |append| append.bytes.len());
    assert!(bytes > 200 * 500 && bytes <= MAX_BATCH_BYTES, "{bytes} bytes in the step");
}

/// TODO-8070 and TODO-8174: `nt.naplps.limits` is the limits card
/// `NaplpsLimits` (neoteletext-common `api/limits/nt-naplps.limits.json`),
/// by its names, in its order, each value the receiver's or the host's
/// constant by name. Before, it had five of the card's entries, four
/// names the card does not have, and `maxFrames` was 256 on the card.
#[test]
fn the_naplps_limits_object_is_the_limits_card() {
    use neoteletext_script::host::naplps::{limits, stream};
    let card: [(&str, u64); 22] = [
        ("rasterWidth", u64::from(naplps::limits::RASTER_WIDTH)),
        ("rasterHeight", u64::from(naplps::limits::RASTER_HEIGHT)),
        ("textColumns", u64::from(naplps::limits::TEXT_COLUMNS)),
        ("textRows", u64::from(naplps::limits::TEXT_ROWS)),
        ("colorMapEntries", u64::try_from(limits::NAPLPS_COLOURS).unwrap()),
        ("maxMultiValueBytes", u64::from(stream::MAX_MULTI_BYTES)),
        ("maxSingleValueBytes", u64::from(stream::MAX_SINGLE_BYTES)),
        ("macroCodes", naplps::limits::DEFINABLE_CODES as u64),
        ("drcsCodes", naplps::limits::DEFINABLE_CODES as u64),
        ("textures", naplps::limits::TEXTURE_MASKS as u64),
        ("maxAllMacroBytes", naplps::limits::MAX_ALL_MACRO_BYTES as u64),
        ("maxRepaintDefinitionBytes", limits::MAX_REPAINT_DEFINITION_BYTES as u64),
        ("maxMacroDepth", naplps::limits::MAX_MACRO_DEPTH as u64),
        ("maxPdiBytes", naplps::limits::MAX_PDI_BYTES as u64),
        ("maxVertices", naplps::limits::MAX_VERTICES as u64),
        ("maskSide", u64::from(naplps::limits::MASK_SIDE)),
        ("maxFrames", naplps::limits::OBJECTS_RECORD_MOST_FRAMES as u64),
        ("maxObjectStateBytes", naplps::limits::MAX_OBJECT_STATE_BYTES as u64),
        ("maxLabelBytes", naplps::limits::MAX_LABEL_BYTES as u64),
        ("maxBlinkTenths", u64::from(stream::MAX_TENTHS_A_BYTE)),
        ("maxPackingCounter", u64::from(stream::MAX_PACKING_COUNTER)),
        ("maxColorNameBytes", limits::MAX_COLOUR_NAME_BYTES as u64),
    ];
    let expected: Vec<String> = card.iter().map(|(name, value)| format!("{name} {value}")).collect();
    // One line an entry, in the object's order: a log line is shorter than the whole object.
    let source = script(
        r#"
        for (const [name, value] of Object.entries(nt.naplps.limits)) console.log("limit " + name + " " + value);
        equal("frozen", Object.isFrozen(nt.naplps.limits), true);
        done();
    "#,
    );
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.renderer = Renderer::Naplps;
    container.open_with(open, source.as_bytes()).expect("the page opens");
    let lines = lines(&container.step(&tick(0, 0)).unwrap());
    assert_checks(&lines, 1);
    let got: Vec<&str> = lines.iter().filter_map(|line| line.strip_prefix("limit ")).collect();
    assert_eq!(got, expected);
    assert_eq!(naplps::limits::MAX_LABEL_BYTES, limits::MAX_COLOUR_NAME_BYTES, "a colour's name is as long as a label (DEC-8338)");
}
