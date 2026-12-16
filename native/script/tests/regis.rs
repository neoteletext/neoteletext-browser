//! The ReGIS API as a script sees it (script-api.md section 6, version 3;
//! rdm TODO-7734): drawings by id whose contents the host encodes from
//! typed commands or ReGIS text, each step one commit that a receiver
//! built on the renderer itself takes and paints; a commit the renderer
//! would refuse caught at the host, the base still sent; the channel
//! context in the overlay layer; and the security review's scripts that
//! attack this API held to their bounds (TODO-7272).
//!
//! The receiver here is the renderer's own `Terminal`, fed exactly the
//! bytes and animation operations each batch carries, as the decoder
//! feeds them. Its pictures are compared with the kept ones in
//! `tests/golden/regis.txt` and written as PNG files to the test's
//! temporary folder for a person to look at.
mod common;
#[path = "regis_page/fonts.rs"]
mod fonts;
#[path = "regis_page/receiver.rs"]
mod receiver;

use std::time::Duration;

use common::{
    Opens as _, all_lines, assert_checks, claim, container, ints_event, limited, lines, opening, script, tick, timed, view, waited_for_a_processor, with_events,
};
use neoteletext_script::Container;
use neoteletext_script::limits::regis::{MAX_DRAWING_CONTENT_BYTES, MOST_DRAWINGS};
use neoteletext_script::limits::{MAX_BATCH_BYTES, MAX_HOST_STATE_BYTES, MEASURED_FULL_REGIS_PAGE_BYTES, WASM_MEMORY_BYTES};
use neoteletext_script::ops::PointerAction;
use protocol::script::{Bounds, ContextId, ContextOpen, EventKind, Renderer};
use receiver::{GOLDEN_FORMAT, Receiver, keep};
use regis::ViewerState;

const GOLDEN: &str = include_str!("golden/regis.txt");

/// How long the decoder waits for a step's answer before it ends the
/// script (script-api.md section 10.6, `STEP_DEADLINE`; the decoder's to
/// hold, work package F4).
const STEP_DEADLINE: Duration = Duration::from_millis(250);

/// A page context's opening on a ReGIS page, everything claimed.
fn regis_opening(context: ContextId) -> ContextOpen {
    let mut open = opening(context);
    open.renderer = Renderer::Regis;
    claim(&mut open, &["Enter", "ArrowLeft", "ArrowRight"]);
    open
}

/// A container with a page context on a ReGIS page running `source`.
fn regis_page(source: &str) -> Container {
    let mut container = container();
    container.open_with(regis_opening(ContextId::Page), source.as_bytes()).expect("the page opens");
    container
}

/// Example 01 of neoteletext-common `api/examples`, "Hello, picture", as
/// JavaScript: its typed form, or with `text` its ReGIS-text twin
/// through the `regis` template.
fn hello_picture(text: bool) -> String {
    let contents = if text {
        "regis`P[0,0]V(W(I${sky},S1[,289]))[959]P[,290]V(W(I${sea},S1[,539]))[959]W(I(Y))P[720,145]F(C[+50])W(I(W))P[40,40]T(S3)${\"Harbour\"}`"
    } else {
        r#"[
    { position: [[0, 0]] }, { vector: [[959, null]], write: { foregroundIntensity: sky, shading: { toY: 289 } } },
    { position: [[null, 290]] }, { vector: [[959, null]], write: { foregroundIntensity: sea, shading: { toY: 539 } } },
    { write: { foregroundIntensity: "Y" } }, { position: [[720, 145]] }, { fill: [{ curve: { circle: { through: ["+50", null] } } }] },
    { write: { foregroundIntensity: "W" } }, { position: [[40, 40]] }, { text: "Harbour", options: { size: 3 } },
  ]"#
    };
    format!(
        r#"
const g = nt.regis;
const sky = g.outputMap.define("sky", {{ h: 315, l: 50, s: 100 }});
const sea = g.outputMap.define("sea", {{ h: 0, l: 27, s: 100 }});
g.outputMap.set(15, {{ h: 0, l: 100, s: 0 }});
g.drawing("picture", {{ layer: 0, contents: {contents} }});
"#
    )
}

/// Example 01's expected contents (its own comment), and the step that
/// carries it: the drawing in layer 0, then the three colours.
const HELLO_CONTENTS: &str = "P[0,0]V(W(I8,S1[,289]))[959]P[,290]V(W(I9,S1[,539]))[959]W(I(Y))P[720,145]F(C[+50])W(I(W))P[40,40]T(S3)'Harbour'";

/// Example 01 through the whole script host, both forms: the commit is
/// the example's expected contents in one drawing, with the output map,
/// and the receiver paints it.
#[test]
fn example_01_runs_in_both_forms_and_matches_its_kept_picture() {
    let want = format!("D(S1(G0))D(B1){HELLO_CONTENTS}D(E)S(M8(H315L50S100))S(M9(H0L27S100))S(M15(H0L100S0))D(C)");
    let mut wrong = Vec::new();
    for text in [false, true] {
        let mut container = regis_page(&hello_picture(text));
        let first = container.step(&tick(0, 0)).unwrap();
        assert_eq!(lines(&first), Vec::<String>::new());
        assert_eq!(String::from_utf8_lossy(first.regis.as_deref().unwrap_or_default()), want, "text form: {text}");
        let mut receiver = Receiver::new();
        receiver.take(&first);
        assert_eq!(receiver.commits, 1, "one step is one commit");
        // The kept picture has no sea: the example's `P[,290]` keeps the
        // x of 959 the sky's vector ended at (VT 4.1.3, an omitted
        // coordinate is unchanged), so its shaded vector `[959]` is a
        // point, shaded down the screen's last column only.
        keep(GOLDEN, "example-01-hello-picture", &mut receiver, &mut wrong);
    }
    assert!(wrong.is_empty(), "pictures differ from tests/golden/regis.txt (format {GOLDEN_FORMAT}):\n{}", wrong.join("\n"));
}

/// Section 6 as JavaScript: the template and its refusals, the output
/// map, ids and classes, macrographs, measuring, the queries from the
/// last commit, and the kinds of error section 3.8 gives.
#[test]
fn the_regis_api_as_a_script_sees_it() {
    let body = r#"
const g = nt.regis;
equal("width", g.width, 960);
equal("height", g.height, 540);
check("the limits are frozen", Object.isFrozen(g.limits) && g.limits.outputMapLocations === 16);
equal("the template", regis`P[${10},${20}]V${[[30, null], ["+5", "-5"]]}T${"it's"}`.regisText, "P[10,20]V[30][+5,-5]T'it''s'");
check("a template's result is frozen", Object.isFrozen(regis`P[0,0]`));
throws("a fraction", RangeError, "WHOLE_NUMBERS: ", () => regis`P[${1.5},0]`);
throws("a negative absolute coordinate", RangeError, "ABSOLUTE_COORDINATE: ", () => regis`P${[[-1, 0]]}`);
throws("text that is not ASCII", TypeError, "regis: value 0 is not printable ASCII", () => regis`T${"café"}`);
throws("a template's own text", TypeError, "regis: the template's text", () => regis`T'é'`);
equal("the default map", JSON.stringify(g.outputMap.get(1)), '{"h":0,"l":50,"s":60}');
equal("define gives 8 first", g.outputMap.define("sky", { h: 315, l: 50, s: 100 }), 8);
equal("get gives what was defined", JSON.stringify(g.outputMap.get(8)), '{"h":315,"l":50,"s":100}');
throws("a location past 15", RangeError, "REGIS_COLOURS: ", () => g.outputMap.get(16));
const dot = g.macrograph("dot", [{ curve: { circle: { through: ["+5", null] } } }]);
equal("a macrograph's call", dot.regisText + " " + dot.letter, "@A A");
g.drawing("a", { contents: [{ position: [[10, 10]] }, { call: "dot" }] });
g.drawing("b", { class: "rock" });
g.drawing("c", { class: "rock", contents: regis`P[12,12]${dot}` });
throws("an id given twice", TypeError, "", () => g.drawing("a"));
throws("an id that is a class", TypeError, "", () => g.drawing(".a"));
throws("a parent that is no drawing", TypeError, "", () => g.drawing("d", { parent: "none" }));
equal("set gives the count", g.set(".rock", { x: 5 }), 2);
equal("nothing is committed yet", g.bounds("a"), null);
equal("measure", JSON.stringify(g.measure("HELLO")), '{"width":45,"height":20}');
equal("measure at a size", JSON.stringify(g.measure("HELLO", { size: 3 })), '{"width":135,"height":45}');
nt.addEventListener("tick", (e) => {
  if (e.tick !== 1) return;
  const box = g.bounds("a");
  check("bounds after the commit", box !== null && box.width > 0 && box.height > 0);
  check("a drawing overlaps itself", g.overlaps("a", "a"));
  equal("hits, topmost first", JSON.stringify(g.hits("a", ".rock")), '["c"]');
  equal("remove gives the count", g.remove(".rock"), 2);
  done();
});
"#;
    let mut container = regis_page(&script(body));
    let batches = common::run(&mut container, 0, 2);
    let mut receiver = Receiver::new();
    receiver.take(batches[0].as_ref().unwrap());
    assert_eq!(receiver.commits, 1);
    assert_checks(&all_lines(&batches), 25);
}

/// Section 6.4, "Commit": a commit the renderer would refuse is caught at
/// the host. The step's base commands are still sent, its drawing
/// changes are not; at the next step an `error` event carries a
/// `RangeError` naming the commit error and the drawing; the drawings
/// made in the step are gone, those removed in it are back.
#[test]
fn a_refused_commit_discards_the_steps_drawings_and_raises_an_error() {
    let body = r#"
const g = nt.regis;
g.drawing("a", { x: 1 });
g.drawing("b", { parent: "a", x: 2 });
g.drawing("kept", { x: 3, detectable: true });
let errors = 0;
addEventListener("error", (e) => {
  errors++;
  e.preventDefault();
  check("a RangeError naming the commit error", e.error instanceof RangeError && e.error.message.startsWith("REGIS_COMMIT_CYCLE: "));
  check("and the drawing", /at drawing "(a|b)"/.test(e.error.message));
  throws("a drawing made in the step is gone", TypeError, "", () => g.set("made", { x: 1 }));
  equal("a drawing removed in the step is back", g.set("kept", { x: 3 }), 1);
});
nt.addEventListener("tick", (e) => {
  if (e.tick === 1) {
    g.screen([{ screen: [{ erase: true }] }]);
    g.drawing("made", { x: 9 });
    g.set("a", { x: 100 });
    g.remove("kept");
    // Sources that name each other: the renderer's cycle, code 4.
    g.set("a", { source: "b" });
    g.set("b", { source: "a" });
  }
  if (e.tick === 2) { equal("the error was raised before the tick", errors, 1); g.set("a", { x: 50 }); }
  if (e.tick === 3) { equal("raised once", errors, 1); done(); }
});
"#;
    let mut container = regis_page(&script(body));
    let mut receiver = Receiver::new();
    let batches = common::run(&mut container, 0, 2);
    let refused = batches[1].as_ref().unwrap();
    assert_eq!(refused.regis.as_deref(), Some(b"S(E);".as_slice()), "the base is sent, ended, and the drawings' changes are not");
    let said = lines(refused);
    assert!(said.len() == 1 && said[0].starts_with("REGIS_COMMIT_CYCLE: the step's ReGIS commit would fail (cycle, code 4) at drawing "), "{said:?}");
    receiver.take(batches[0].as_ref().unwrap());
    receiver.take(refused);
    let told = container.step(&tick(2, 2)).unwrap();
    assert_eq!(view(&told).states[0].failures, 0, "a tick that succeeds follows");
    assert_eq!(told.regis.as_deref(), Some(b"D(S1(X50))D(C)".as_slice()));
    receiver.take(&told);
    assert_eq!(receiver.terminal.drawing_position(1), Some((50, 0)));
    assert!(receiver.terminal.committed_drawing(3).is_some(), "the drawing whose removal was discarded");
    let last = container.step(&tick(3, 3)).unwrap();
    assert_checks(&[all_lines(&batches), lines(&told), lines(&last)].concat(), 6);
}

/// A step that writes base commands alone and ends with a quoted string
/// draws that string in its own step. The renderer holds a string after
/// its closing quote until the next byte, the receiver never ends a
/// script's appends (DEC-7952), and no `D(C)` follows a step that staged
/// no drawing operation, so the host ends such a step with `;`
/// (TODO-7945). On the old host the text waited for the next step that
/// wrote ReGIS.
#[test]
fn a_step_of_base_commands_alone_draws_its_closing_text_in_that_step() {
    // Colour 3, which nothing else on a fresh screen is drawn in.
    const TEXT_COLOUR: u8 = 3;
    let body = r#"
nt.regis.screen([{ write: { foregroundIntensity: 3 } }, { position: [[100, 100]] }, { text: "MMMM", options: { size: 4 } }]);
done();
"#;
    let mut container = regis_page(&script(body));
    let batch = container.step(&tick(0, 0)).unwrap();
    assert_checks(&lines(&batch), 0);
    let bytes = batch.regis.as_deref().unwrap_or_default();
    assert_eq!(bytes, b"W(I3)P[100,100]T(S4)'MMMM';".as_slice(), "{}", String::from_utf8_lossy(bytes));
    let mut receiver = Receiver::new();
    receiver.take(&batch);
    let picture = receiver.picture();
    let drawn = (0..regis::SCREEN_HEIGHT)
        .flat_map(|y| (0..regis::SCREEN_WIDTH).map(move |x| (x, y)))
        .filter(|&(x, y)| picture.canvas().pixel(x, y) == Some(TEXT_COLOUR))
        .count();
    assert!(drawn > 0, "the text is drawn in the step that wrote it");
}

/// Section 3.1: the channel context is given the ReGIS API of the page
/// shown, for the overlay layer; its drawings are its own, the page's are
/// the page's, and both leave in one commit.
#[test]
fn the_channel_context_draws_over_the_page_in_layer_3() {
    let square = |colour: u8, side: u16| {
        format!(
            "[{{ write: {{ foregroundIntensity: {colour} }} }}, {{ position: [[0, 0]] }}, {{ vector: [[{side}, null]], write: {{ shading: {{ toY: {side} }} }} }}]"
        )
    };
    let channel = format!(
        r#"
nt.regis.drawing("mark", {{ x: 700, y: 10, contents: {} }});
throws("no other layer", TypeError, "the channel context draws only in the overlay layer", () => nt.regis.drawing("low", {{ layer: 1 }}));
throws("no colours", TypeError, "only the page context sets the output map", () => nt.regis.outputMap.set(1, {{ h: 0, l: 100, s: 0 }}));
throws("the page's drawings are not the channel's", TypeError, "", () => nt.regis.set("under", {{ x: 0 }}));
done();
"#,
        square(2, 49)
    );
    let page = format!(r#"nt.regis.drawing("under", {{ x: 690, y: 0, contents: {} }}); done();"#, square(3, 99));
    let mut container = container();
    container.open_with(regis_opening(ContextId::Channel), script(&channel).as_bytes()).unwrap();
    container.open_with(regis_opening(ContextId::Page), script(&page).as_bytes()).unwrap();
    let batch = container.step(&tick(0, 0)).unwrap();
    assert_checks(&lines(&batch), 3);
    let mut receiver = Receiver::new();
    receiver.take(&batch);
    assert_eq!(receiver.commits, 1);
    let picture = receiver.picture();
    assert_eq!(picture.canvas().pixel(720, 30), Some(2), "the channel's mark lies over the page's drawing");
    assert_eq!(picture.canvas().pixel(695, 80), Some(3));
}

macro_rules! hostile {
    ($name:literal) => {
        include_str!(concat!("hostile/", $name, ".js"))
    };
}

/// What a hostile script's run cost the host.
#[derive(Debug, Default)]
struct Cost {
    /// The most bytes the host held for the container outside its
    /// WebAssembly memory.
    host_bytes: usize,
    /// The most bytes of the WebAssembly memory.
    wasm_bytes: usize,
    /// The largest batch, as the message that leaves.
    batch_bytes: usize,
    /// Every byte of ReGIS sent.
    regis_bytes: usize,
    /// The longest step, on the wall clock.
    longest_step: Duration,
    steps: u32,
    refused_commits: u32,
}

/// Runs a hostile script as a ReGIS page's for `ticks`, feeding a
/// receiver, and gives what it cost: under the limits the browser's
/// script host runs with, or `unhurried`, with no clock to stop it
/// first, so that the bounds on what the host holds are what holds it.
fn run_hostile(source: &str, ticks: u32, unhurried: bool) -> (Cost, Vec<String>) {
    // The start limit is on the wall clock: on a machine with no
    // processor free the prelude alone can wait past it, so an opening
    // stopped for time is tried again, as tests/hostile.rs does.
    let mut opened = None;
    for _ in 0..STARVED_TRIES {
        let mut container = if unhurried { container() } else { limited() };
        if container.open_with(regis_opening(ContextId::Page), source.as_bytes()).is_ok() {
            opened = Some(container);
            break;
        }
    }
    let mut container = opened.expect("the script opens");
    let mut receiver = Receiver::new();
    let mut cost = Cost::default();
    let mut log = Vec::new();
    for at in 0..ticks {
        let (stepped, took) = timed(|| container.step(&tick(at, u64::from(at))));
        let Ok(batch) = stepped else { break };
        cost.longest_step = cost.longest_step.max(took.wall);
        cost.steps += 1;
        let mut written = Vec::new();
        protocol::script::write_to_decoder(&mut written, &protocol::script::FromScriptHost::Batch(Box::new(batch.clone()))).expect("a batch is one frame");
        cost.batch_bytes = cost.batch_bytes.max(written.len());
        cost.regis_bytes += batch.regis.as_ref().map_or(0, Vec::len);
        cost.host_bytes = cost.host_bytes.max(container.host_bytes());
        cost.wasm_bytes = cost.wasm_bytes.max(container.memory().0);
        let lines = lines(&batch);
        cost.refused_commits += u32::try_from(lines.iter().filter(|line| line.contains("ReGIS commit would fail")).count()).unwrap();
        log.extend(lines);
        receiver.take(&batch);
        // Section 10.1 rule 7, at every step: the host's bytes, and one
        // step's output as one frame (its five bytes of framing beside).
        assert!(container.host_bytes() <= MAX_HOST_STATE_BYTES, "the host holds {} bytes at step {at}", container.host_bytes());
        assert!(written.len() <= MAX_BATCH_BYTES + FRAME_HEADER_BYTES, "a batch of {} bytes at step {at}", written.len());
    }
    assert!(receiver.terminal.held_bytes() <= regis::limits::MAX_HELD_BYTES);
    assert!(cost.wasm_bytes <= WASM_MEMORY_BYTES);
    (cost, log)
}

/// How often a script that should open is tried again when this machine
/// had no processor for it.
const STARVED_TRIES: usize = 5;
/// A frame's kind byte and length (`native/protocol/src/framing.rs`).
const FRAME_HEADER_BYTES: usize = 5;
/// The review measured the spike's host at 130 MB and one frame at 160 MB
/// under `regismem.js`; everything a run sends, in all its steps
/// together, is held under this.
const MOST_SENT_BY_A_RUN: usize = 4 * 1024 * 1024;

/// The security review's `regismem.js` and `regisstage.js` (finding
/// S-06, TODO-7272; section 10.1 rule 7). `regismem.js`: 2,048 drawings
/// of 1,000 rectangles each made the spike's host hold 130 MB and emit
/// one frame of 160 MB. `regisstage.js`: one drawing redefined by 31
/// timers every tick, each definition staged again. Under the browser's
/// limits and with no clock at all, the host holds no more than
/// `MAX_HOST_STATE_BYTES` at any step and no batch is more than
/// `MAX_BATCH_BYTES`. With no clock to stop them first, what stops them
/// is the host's own bounds: a definition that does not fit the step's
/// output is a `RangeError` naming `MAX_BATCH_BYTES`, and the failures in
/// a row stop the context, whose staged step is then never committed.
/// Under the browser's limits time holds them: a step whose drawings
/// would cost more than one repaint may is refused whole by the
/// renderer's validator and never sent, and the validator's time is the
/// script's, so that they are slowed to their share of the processor, or
/// stopped for good when one entry passes the runaway bound (REQ-7744).
#[test]
fn the_reviews_regis_scripts_are_held_to_the_hosts_bounds() {
    for (name, source) in [("regismem.js", hostile!("regismem")), ("regisstage.js", hostile!("regisstage"))] {
        let (cost_limited, log) = run_hostile(source, 120, false);
        println!("{name} under the browser's limits: {cost_limited:?}");
        assert!(cost_limited.regis_bytes <= MOST_SENT_BY_A_RUN, "{name}: {cost_limited:?}");
        let (cost, log_unhurried) = run_hostile(source, 120, true);
        println!("{name} with no clock: {cost:?}");
        assert!(cost.regis_bytes <= MOST_SENT_BY_A_RUN, "{name}: {cost:?}");
        assert!(log_unhurried.iter().any(|line| line.starts_with("uncaught: RangeError: MAX_BATCH_BYTES: ")), "{name}: {log_unhurried:?}");
        assert!(log_unhurried.iter().any(|line| line.starts_with("MAX_CONSECUTIVE_FAILURES: ")), "{name}: {log_unhurried:?}");
        // Under the limits time holds it: the second's budget slows it
        // once the validator's time to refuse its commits has been charged
        // to it (section 3.2: host time is the script's time), or an entry
        // past the runaway bound stops it for good.
        let slowed = log.iter().any(|line| line.starts_with("SECOND_TIME_BUDGET: "));
        assert!(slowed || cost_limited.steps < 120, "{name} was neither slowed nor stopped: {log:?}");
    }
}

/// Work package R1's own script beside the review's (`regisfill.js`): it
/// catches what is thrown and hides its drawings, so that neither its
/// failures nor the renderer's cap on painting work stop it, and goes on
/// until the page's tables are full. Every bound refuses it by name, the
/// host's bytes stay within `MAX_HOST_STATE_BYTES` with the tables full
/// (the figure is printed), and the receiver takes every commit.
#[test]
fn a_script_that_fills_every_regis_table_is_held_to_the_hosts_bound() {
    let (cost, log) = run_hostile(hostile!("regisfill"), 60, true);
    println!("regisfill.js with no clock: {cost:?}");
    assert_eq!(log.len(), 1, "{log:?}");
    let said = log[0].strip_prefix("made ").expect("the drawings were made until refused");
    let (made, said) = said.split_once(" defined ").unwrap();
    let (defined, refused) = said.split_once(" refused by ").unwrap();
    let (made, defined) = (made.parse::<usize>().unwrap(), defined.parse::<usize>().unwrap());
    println!("{made} made, {defined} defined");
    // Each drawing's contents are about 54,000 bytes: past the withdrawn
    // 1 MiB of the page (18 of them). The host holds contents once, so
    // the renderer's MAX_DRAWING_CONTENT_BYTES refuses them before the
    // host's bound (TODO-8235). Each drawing has a label of 64 bytes, so
    // its record costs the renderer more than the 345 bytes MOST_DRAWINGS
    // is derived from: the renderer's MAX_DRAWING_RECORD_BYTES refuses the
    // drawings, by name, when the call is made and not at the commit
    // (TODO-8142: before, the host's bound refused them at about 2,300,
    // charging each drawing a label and frame list at their longest).
    assert!(defined > 18 && made > defined && made < MOST_DRAWINGS, "{made} made, {defined} defined");
    assert_eq!(refused, "MAX_BATCH_BYTES,MAX_DRAWING_CONTENT_BYTES,MAX_DRAWING_RECORD_BYTES");
    assert_eq!(cost.refused_commits, 0);
    // What the host holds with the tables full is within its bound.
    assert!(cost.host_bytes <= MAX_HOST_STATE_BYTES, "{cost:?}");
}

/// A `drawing` call whose contents are refused changes nothing (section
/// 3.8: a call that would pass a bound throws a `RangeError` naming it
/// and changes nothing): no drawing is left behind under the id, which a
/// second call may then take. Before, the drawing was made and its
/// contents refused after it, so the second call was a `TypeError`
/// ("names a drawing already"), as conformance page 208's last drawing
/// met at the contents' bound (rdm TODO-8235).
#[test]
fn a_drawing_whose_contents_are_refused_is_not_made() {
    let body = r#"
const g = nt.regis;
// Two drawings of about 197 KB and 82 KB: more than one step's output
// holds (MAX_BATCH_BYTES, 262,144 bytes), each within one host call.
const fragments = (count) => Array.from({ length: count }, () => ({ raw: "P[+1][-1]".padEnd(16385, " ") }));
g.drawing("fill", { contents: fragments(12) });
throws("contents past the step's output", RangeError, "MAX_BATCH_BYTES: ", () => g.drawing("a", { contents: fragments(5) }));
g.drawing("a", { contents: [{ raw: "P[1,1]" }] });
check("the id is free for a drawing that fits", true);
done();
"#;
    let mut container = regis_page(&script(body));
    let batches = common::run(&mut container, 0, 1);
    assert_checks(&all_lines(&batches), 2);
}

/// A page fills its drawings with contents a step at a time, as
/// neoteletext-common's conformance page 208 does, to exactly
/// `MAX_DRAWING_CONTENT_BYTES` (4,194,304), and one byte more is refused
/// naming that bound. The host holds a drawing's contents once, so the
/// published bound is reached inside `MAX_HOST_STATE_BYTES` (8,388,608 then,
/// section 10.1 rule 7, the security review's finding S-06): rdm
/// TODO-8235, DEC-8300 item 1. With the host's own copy beside its
/// terminal's, the host refused the fill at about 3.4 MB of contents.
/// The host's bytes with the drawings full are printed.
#[test]
fn the_drawings_hold_max_drawing_content_bytes_inside_the_hosts_bound() {
    const FILL: &str = r#"/*! nt {"api":3,"renderer":"regis"} */
const g = nt.regis;
const contents = () => nt.budget().renderer.contentsBytes;
// A raw fragment of exactly `bytes` bytes: moves there and back, which
// draw nothing, then spaces (VT 4.1.2, 1.3.1).
const sized = (bytes) => {
  const extents = Math.min(g.limits.maxPoints, 2 * Math.floor((bytes - 1) / 8));
  const text = "P" + "[+1][-1]".repeat(extents / 2);
  return [{ raw: text + " ".repeat(bytes - text.length) }];
};
const PROBE = 9;
g.drawing("probe", { contents: sized(PROBE) });
const overhead = contents().used - PROBE;
// Twelve fragments of 16,385 bytes a step: well under MAX_BATCH_BYTES.
const fragment = "P[+1][-1]".padEnd(1 + 8 * (g.limits.maxPoints / 2), " ");
const step = Array.from({ length: 12 }, () => ({ raw: fragment }));
const stepBytes = step.length * (fragment.length + overhead);
let made = 0, done = false;
setInterval(() => {
  if (done) return;
  const { used, limit } = contents();
  if (limit - used > stepBytes + 2 * PROBE) {
    try { g.drawing("big-" + made++, { contents: step }); }
    catch (error) { done = true; nt.log("refused at " + used + ": " + error.name + ": " + error.message); }
    return;
  }
  done = true;
  const room = limit - used;
  let past = "none";
  try { g.drawing("last", { contents: sized(room - overhead + 1) }); }
  catch (error) { past = error.name + ": " + error.message.split(":")[0]; }
  g.drawing("last", { contents: sized(room - overhead) });
  const host = nt.budget().hostBytes;
  nt.log("full " + contents().used + " of " + contents().limit + "; past it " + past + "; host " + host.used + " of " + host.limit);
}, 0);
"#;
    let (cost, log) = run_hostile(FILL, 40, true);
    println!("filled to MAX_DRAWING_CONTENT_BYTES: {cost:?}, {log:?}");
    assert_eq!(log.len(), 1, "{log:?}");
    let full = format!("full {MAX_DRAWING_CONTENT_BYTES} of {MAX_DRAWING_CONTENT_BYTES}; past it RangeError: MAX_DRAWING_CONTENT_BYTES; host ");
    let host = log[0].strip_prefix(&full).unwrap_or_else(|| panic!("the drawings did not fill: {log:?}"));
    let (used, limit) = host.split_once(" of ").unwrap();
    assert_eq!(limit.parse::<usize>().unwrap(), MAX_HOST_STATE_BYTES);
    assert!(used.parse::<usize>().unwrap() <= MAX_HOST_STATE_BYTES, "{log:?}");
    assert_eq!(cost.refused_commits, 0, "the receiver takes every commit: {log:?}");
}

/// A page makes `MOST_DRAWINGS` drawings (12,157), each with the
/// longest id a script may give (`MAX_ID_BYTES`, 64 bytes), 500 a step
/// as neoteletext-common's conformance pages 207 and 2F2 make them; one
/// more is refused naming `MOST_DRAWINGS`; it then moves every one of
/// them in one step, and fills them with contents to exactly
/// `MAX_DRAWING_CONTENT_BYTES`, one byte more refused naming that bound.
/// Both published bounds are reached together inside
/// `MAX_HOST_STATE_BYTES` (rdm TODO-8142, DEC-8338). Before, the host
/// charged every drawing a label and a frame list at their longest,
/// twice, against 8 MiB, and refused the 2,233rd drawing naming
/// `MAX_HOST_STATE_BYTES`. The host's most bytes after each part are
/// printed, and held to `MEASURED_FULL_REGIS_PAGE_BYTES`, the measurement
/// that sets `MAX_HOST_STATE_BYTES`: a change that makes the host hold
/// more fails here, and the bound is measured again.
#[test]
fn the_most_drawings_and_their_most_contents_are_reached_together() {
    const FILL: &str = r#"/*! nt {"api":3,"renderer":"regis"} */
const g = nt.regis;
const drawings = () => nt.budget().renderer.drawings;
const contents = () => nt.budget().renderer.contentsBytes;
const hostBytes = () => nt.budget().hostBytes;
// The longest id a script may give (MAX_ID_BYTES, section 3.9).
const id = (n) => ("d" + n).padEnd(64, "-");
const sized = (bytes) => {
  const extents = Math.min(g.limits.maxPoints, 2 * Math.floor((bytes - 1) / 8));
  const text = "P" + "[+1][-1]".repeat(extents / 2);
  return [{ raw: text + " ".repeat(bytes - text.length) }];
};
const PROBE = 9;
const fragment = "P[+1][-1]".padEnd(1 + 8 * (g.limits.maxPoints / 2), " ");
const step = Array.from({ length: 12 }, () => ({ raw: fragment }));
let made = 0, filled = 1, overhead = 0, phase = "make", said = "", peak = 0;
const peaks = [];
const end = (part) => { peaks.push(part + " " + peak); };
setInterval(() => {
  peak = Math.max(peak, hostBytes().used);
  try {
    if (phase === "make") {
      const limit = drawings().limit;
      for (let index = 0; index < 500 && made < limit; index++) { g.drawing(id(made)); made += 1; }
      if (made >= limit) { phase = "past"; end("made"); }
    } else if (phase === "past") {
      let past = "none";
      try { g.drawing("one-more"); } catch (error) { past = error.name + ": " + error.message.split(":")[0]; }
      said = "made " + made + "; past it " + past;
      phase = "move";
    } else if (phase === "move") {
      for (let index = 0; index < made; index++) g.set(id(index), { x: 1 });
      said += "; moved all";
      phase = "probe";
      end("moved");
    } else if (phase === "probe") {
      g.define(id(0), sized(PROBE));
      overhead = contents().used - PROBE;
      phase = "fill";
    } else if (phase === "fill") {
      const { used, limit } = contents();
      const stepBytes = step.length * (fragment.length + overhead);
      if (limit - used > stepBytes + 2 * PROBE) { g.define(id(filled++), step); return; }
      const room = limit - used;
      let past = "none";
      try { g.define(id(filled), sized(room - overhead + 1)); } catch (error) { past = error.name + ": " + error.message.split(":")[0]; }
      g.define(id(filled), sized(room - overhead));
      said += "; full " + contents().used + " of " + contents().limit + "; past it " + past;
      phase = "told";
    } else if (phase === "told") {
      end("filled");
      nt.log(said + "; host most " + peaks.join(", ") + " of " + hostBytes().limit);
      phase = "done";
    }
  } catch (error) {
    if (phase !== "done") { nt.log("refused in " + phase + " at " + made + ": " + error.name + ": " + error.message); phase = "done"; }
  }
}, 0);
"#;
    let (cost, log) = run_hostile(FILL, 80, true);
    println!("the most drawings and contents: {cost:?}, {log:?}");
    assert_eq!(log.len(), 1, "{log:?}");
    let expected = format!(
        "made {MOST_DRAWINGS}; past it RangeError: MOST_DRAWINGS; moved all; full {MAX_DRAWING_CONTENT_BYTES} of {MAX_DRAWING_CONTENT_BYTES}; past it RangeError: MAX_DRAWING_CONTENT_BYTES; host most "
    );
    let host = log[0].strip_prefix(&expected).unwrap_or_else(|| panic!("the bounds were not reached: {log:?}"));
    let (_, limit) = host.rsplit_once(" of ").unwrap();
    assert_eq!(limit.parse::<usize>().unwrap(), MAX_HOST_STATE_BYTES);
    assert!(cost.host_bytes <= MEASURED_FULL_REGIS_PAGE_BYTES, "{cost:?}");
    assert_eq!(cost.refused_commits, 0, "the receiver takes every commit: {log:?}");
}

/// What one way of moving the page's drawings each tick costs. The times
/// are those the test's thread was running, the wall clock less its waits
/// for a processor (`common::timed`), as the library's own budget tests
/// take them and as the script host counts its limits on its own
/// processor time (DEC-7450).
struct Moved {
    /// A step's time on average and at most.
    average: Duration,
    longest: Duration,
    /// A step's time on the wall clock on average, the waits included.
    wall: Duration,
    /// The bytes of a step's commit.
    bytes: usize,
    /// The receiver's time to take and compose a step, on average.
    receiver: Duration,
}

/// Runs a page of 2,048 drawings (the page's 1,984, one of them a hidden
/// master, and the channel context's 64) for a second of ticks, with
/// `each_tick` as what the page's script does each tick once its
/// drawings are made: `all` holds the drawings' ids, `xs` and `ys` their
/// x and y as the script last set them, and `plain` as many plain
/// objects with an `x`.
fn moved(each_tick: &str) -> Moved {
    /// The page's drawings measured: 2,048 with the hidden master and the
    /// channel context's 64, the page's former share (TODO-7373's
    /// measurement), well within what the host's bytes now hold.
    const MEASURED_DRAWINGS: usize = 2_048 - 64 - 1;
    /// The ticks measured: a second.
    const TICKS: u32 = 60;
    let page = format!(
        r#"
const g = nt.regis;
g.drawing("shape", {{ shown: false, contents: [{{ write: {{ foregroundIntensity: 3 }} }}, {{ position: [[0, 0]] }}, {{ vector: [[6, null]], write: {{ shading: {{ toY: 6 }} }} }}] }});
const all = [], xs = [], ys = [], plain = [];
let building = true;
nt.addEventListener("tick", (e) => {{
  // 128 drawings a tick, until the measured number is made.
  if (building) {{
    try {{
      for (let n = 0; n < 128 && all.length < {MEASURED_DRAWINGS}; n++) {{
        const x = (all.length * 13) % 790, y = (all.length * 7) % 470, id = "d" + all.length;
        g.drawing(id, {{ source: "shape", layer: 2, x, y, class: "all" }});
        all.push(id);
        xs.push(x);
        ys.push(y);
        plain.push({{ x }});
      }}
    }} catch (error) {{ building = false; console.log("refused at " + all.length + ": " + error.message.split(":")[0]); }}
    if (building && all.length === {MEASURED_DRAWINGS}) {{ building = false; console.log("made " + all.length); }}
    return;
  }}
  {each_tick}
}});
"#
    );
    let channel = "for (let n = 0; n < 64; n++) nt.regis.drawing('m' + n, { x: n * 12, y: 470, contents: \
                   [{ write: { foregroundIntensity: 2 } }, { position: [[0, 0]] }, { vector: [[8, 0], [8, 8], [0, 8], [0, 0]] }] });";
    let mut container = container();
    container.open_with(regis_opening(ContextId::Channel), channel.as_bytes()).unwrap();
    container.open_with(regis_opening(ContextId::Page), page.as_bytes()).unwrap();
    let mut receiver = Receiver::new();
    let mut at = 0_u32;
    let mut log = Vec::new();
    while !log.iter().any(|line: &String| line.starts_with("made ")) {
        let batch = container.step(&tick(at, u64::from(at))).unwrap();
        log.extend(lines(&batch));
        receiver.take(&batch);
        at += 1;
        assert!(at < 40, "{log:?}");
    }
    assert_eq!(log, vec![format!("made {MEASURED_DRAWINGS}")]);
    let (mut total, mut longest, mut wall, mut bytes, mut compose) = (Duration::ZERO, Duration::ZERO, Duration::ZERO, 0_usize, Duration::ZERO);
    for _ in 0..TICKS {
        let (batch, took) = timed(|| container.step(&tick(at, u64::from(at))).unwrap());
        total += took.running;
        wall += took.wall;
        longest = longest.max(took.running);
        bytes = bytes.max(batch.regis.as_ref().map_or(0, Vec::len));
        assert_eq!(lines(&batch), Vec::<String>::new());
        let ((), took) = timed(|| {
            receiver.take(&batch);
            let _ = receiver.picture();
        });
        compose += took.running;
        at += 1;
    }
    Moved { average: total / TICKS, longest, wall: wall / TICKS, bytes, receiver: compose / TICKS }
}

/// Measures `each_tick` (see [`moved`]) and holds its average step to
/// `limit`. A measurement over the limit that was made while this thread
/// waited for a processor is made again, as `common::unless_starved`
/// tries a test again: the time a thread is counted as running still
/// grows a little on a machine with no processor free (two threads on one
/// core, a cache shared with strangers), and that is the machine's and
/// not the step's. A measurement over the limit with no such wait fails
/// at once, and one over it at every try fails: what a quiet machine is
/// held to is unchanged.
#[track_caller]
fn moved_within(name: &str, each_tick: &str, limit: Duration) -> Moved {
    for attempt in 1..=STARVED_TRIES {
        let waited_before = waited_for_a_processor();
        let cost = moved(each_tick);
        let waited = waited_for_a_processor().saturating_sub(waited_before);
        if cost.average < limit {
            return cost;
        }
        assert!(
            waited > neoteletext_script::limits::TIME_CHECK_MARGIN && attempt < STARVED_TRIES,
            "2,048 drawings, each tick {name}: a step takes {:?} on average, over {limit:?} (try {attempt}; the thread waited {waited:?} for a processor)",
            cost.average
        );
        eprintln!("{name}: try {attempt} took {:?} a step after its thread waited {waited:?} for a processor: measuring again", cost.average);
    }
    unreachable!("the last try returns or fails")
}

/// The ways a page of 2,048 drawings moves them each tick, as [`moved`]
/// runs them: what each does once the drawings are made.
const WAYS: [(&str, &str); 6] = [
    ("nothing", ""),
    ("the script's loop alone, over plain objects", "for (const o of plain) o.x = (o.x + 1) % 790;"),
    ("one set a drawing of the x it has", "for (let i = 0; i < all.length; i++) g.set(all[i], { x: xs[i] });"),
    ("one set a drawing of a new x", "for (let i = 0; i < all.length; i++) { xs[i] = (xs[i] + 1) % 790; g.set(all[i], { x: xs[i] }); }"),
    (
        "one set a drawing of a new x and y",
        "for (let i = 0; i < all.length; i++) { xs[i] = (xs[i] + 1) % 790; ys[i] = (ys[i] + 1) % 470; g.set(all[i], { x: xs[i], y: ys[i] }); }",
    ),
    ("one set of the class of them all", "g.set('.all', { x: e.tick % 790 });"),
];

/// TODO-7298's and TODO-7373's measurement: a commit a tick on a scene of
/// 2,048 drawings, every one of the page's 1,983 shown drawings moved
/// each tick, with where a step's time goes: the script's own loop over
/// as many plain objects, `set` by id of what each has, of a new x, of a
/// new x and y, and one `set` of a class.
///
/// The times are printed and none is held here (rdm TODO-7451): this
/// test runs beside the rest of the workspace's, and a step's time is
/// the machine's as much as the step's. Measured with every processor
/// taken twice over, the time a thread is counted as running was itself
/// twice a quiet machine's. What is held is what no load changes: each
/// way sends what it should. The budget is held by the timed test below.
#[test]
fn a_commit_a_tick_on_2048_drawings_is_measured() {
    let mut bytes = Vec::new();
    for (name, each_tick) in WAYS {
        let cost = moved(each_tick);
        println!(
            "2,048 drawings, each tick {name}: a step takes {:?} on average and {:?} at most ({:?} on the wall clock); its commit is {} bytes; the receiver takes and composes it in {:?}",
            cost.average, cost.longest, cost.wall, cost.bytes, cost.receiver
        );
        bytes.push(cost.bytes);
    }
    let [nothing, plain, same, new, both, class] = bytes[..] else { panic!("six ways") };
    assert_eq!([nothing, plain, same], [0; 3], "a tick that changes no drawing commits nothing");
    assert!(new > 0 && class > 0, "one x of every drawing is a commit: {bytes:?}");
    assert!(both > new, "x and y of every drawing is a longer commit: {bytes:?}");
}

/// Section 3.2's budget for a step (`STEP_TIME_BUDGET`, 12 ms) held for
/// the way to move very many drawings each tick, one `set` of a class, on the
/// page of 2,048 drawings; and every other way held to the decoder's
/// deadline for a step's answer (TODO-7373 records what the assignments
/// one by one cost and why).
///
/// A timed test (DEVELOPMENT.md section 8; rdm TODO-7451): the figure is
/// of an optimised build on a machine with processors free, and holds on
/// no other. The times are those the thread was running, and a
/// measurement made while the thread waited for a processor is made
/// again, which is enough for the passing load of a gate's own steps and
/// not for a machine with every processor taken.
#[test]
#[ignore = "a timed test: a step's time on a page of 2,048 drawings against STEP_TIME_BUDGET, which needs a release build and a quiet machine; run it there with --release -- --ignored"]
fn a_lists_set_of_2048_drawings_keeps_to_the_steps_budget() {
    // Asked for in a build it cannot hold in, it fails and says so.
    let optimised = !cfg!(debug_assertions);
    assert!(optimised, "the budget is for an optimised build: run with --release");
    for (place, (name, each_tick)) in WAYS.iter().enumerate() {
        let limit = if place + 1 == WAYS.len() { neoteletext_script::limits::STEP_TIME_BUDGET } else { STEP_DEADLINE };
        let cost = moved_within(name, each_tick, limit);
        println!("2,048 drawings, each tick {name}: a step takes {:?} on average and {:?} at most, within {limit:?}", cost.average, cost.longest);
    }
}

/// The specification's first worked page, in version 3: a background
/// with a title, a caption painted gradually, and a button whose looks
/// are drawings the receiver shows by itself.
#[test]
fn the_page_example_runs_and_matches_its_kept_pictures() {
    // The receiver paints the caption at its rate, 2,000 work units a
    // second: twenty-six character cells of 9 by 20 are whole within
    // this many ticks, and the script stages nothing meanwhile.
    const PAINTED_BY: u32 = 300;
    let mut open = regis_opening(ContextId::Page);
    open.keys = vec!["Enter".to_owned()];
    open.flags.pointer_move = false;
    let mut container = container();
    container.open_with(open, include_bytes!("regis_page/example-page.js")).expect("the page opens");
    let mut receiver = Receiver::new();
    let mut wrong = Vec::new();
    let first = container.step(&tick(0, 0)).unwrap();
    assert_eq!(lines(&first), Vec::<String>::new());
    receiver.take(&first);
    assert_eq!(receiver.commits, 1);
    // The caption is drawing 2; the button is drawing 6, after its three
    // faces. Nothing listens for `painted`, so nothing is watched.
    assert_eq!(first.watch.as_ref().and_then(|watch| watch.painted.clone()), None);
    assert_eq!(receiver.terminal.label(6).as_deref(), Some("Start"));
    keep(GOLDEN, "example-page-at-first", &mut receiver, &mut wrong);
    for at in 1..PAINTED_BY {
        let _ = receiver.terminal.advance_ticks(1);
        let batch = container.step(&tick(at, u64::from(at))).unwrap();
        assert_eq!(batch.regis, None, "a step that staged nothing sends nothing");
        receiver.take(&batch);
    }
    let painted_at = PAINTED_BY;
    keep(GOLDEN, "example-page-painted", &mut receiver, &mut wrong);
    // The pointer over the button: the receiver shows its hover look.
    let picture = receiver.picture();
    let pick = picture.pick(464, 358);
    assert_eq!(pick.drawing, 6);
    assert!(receiver.terminal.set_viewer_state(ViewerState { hovered: 6, ..ViewerState::default() }));
    keep(GOLDEN, "example-page-hovered", &mut receiver, &mut wrong);
    let at = painted_at + 1;
    let batch = container.step(&with_events(at, u64::from(at), vec![common::key(EventKind::KeyDown, "Enter", 0)])).unwrap();
    assert_eq!(batch.navigate.as_deref(), Some("106"), "Enter starts");
    assert!(wrong.is_empty(), "pictures differ from tests/golden/regis.txt (format {GOLDEN_FORMAT}):\n{}", wrong.join("\n"));
}

/// The specification's game, in version 3: drawings moved by `set`, one
/// commit a step, its score defined again whenever it changes.
#[test]
fn the_game_example_runs_and_matches_its_kept_picture() {
    let mut open = regis_opening(ContextId::Page);
    open.keys = vec!["ArrowLeft".to_owned(), "ArrowRight".to_owned()];
    open.tick_divisor = 2;
    let mut container = container();
    container.open_with(open, include_bytes!("regis_page/example-game.js")).expect("the game opens");
    let mut receiver = Receiver::new();
    let mut wrong = Vec::new();
    let mut log = Vec::new();
    let mut notes = 0;
    for at in 0..400_u32 {
        // The right arrow is held from the second step: the boat sails
        // right to its stop, under the crates that fall there.
        let events = if at == 1 { vec![common::key(EventKind::KeyDown, "ArrowRight", 0)] } else { Vec::new() };
        let batch = container.step(&with_events(at, u64::from(at), events)).unwrap();
        log.extend(lines(&batch));
        notes += view(&batch).sound.iter().filter(|operation| matches!(operation, protocol::script::batch::SoundOperation::Midi { status: 0x90, .. })).count();
        if at > 0 && at % 2 == 0 {
            assert!(batch.regis.as_ref().is_some_and(|bytes| bytes.ends_with(b"D(C)")), "a tick's moves are one commit (step {at})");
        }
        receiver.take(&batch);
    }
    assert_eq!(log, Vec::<String>::new());
    // The boat is drawing 4, at its stop.
    assert_eq!(receiver.terminal.drawing_position(4), Some((880, 428)));
    assert_eq!(receiver.bounds(&[4]), vec![Bounds { handle: 4, x: 880, y: 428, width: 80, height: 21 }]);
    println!("the game: {} commits, {} bytes of ReGIS, {notes} crates caught in 400 steps", receiver.commits, receiver.bytes);
    keep(GOLDEN, "example-game-after-400-steps", &mut receiver, &mut wrong);
    assert!(wrong.is_empty(), "pictures differ from tests/golden/regis.txt (format {GOLDEN_FORMAT}):\n{}", wrong.join("\n"));
}

/// Host-run animation through the prelude (script-api.md sections 3.9,
/// 6.10 and 6.13): `animate` returns an `NtAnimation` running, whose
/// `finished` resolves with `completed` true when it has run its course;
/// `cancel` ends one where it stands, `cancelled` at once and `finished`
/// with `completed` false (event 50); a later animation of the same
/// property replaces one; and no listener is needed for any of it.
#[test]
fn host_run_animation_through_the_prelude() {
    let source = script(
        r#"
const g = nt.regis;
g.drawing("a", { x: 10, y: 20 });
const moving = g.animate("a", [{ x: 70 }], { duration: 100 });
equal("running", moving.playState, "running");
moving.finished.then((result) => { equal("completed", result.completed, true); equal("finished", moving.playState, "finished"); done(); });
const colour = g.animateColor(2, [{ color: "R" }, { color: "B" }], { duration: 1000, iterations: Infinity, direction: "alternate", easing: "ease-in-out" });
colour.cancel();
equal("cancelled", colour.playState, "cancelled");
colour.finished.then((result) => equal("not completed", result.completed, false));
const first = g.animate("a", [{ shown: false }], { duration: 1000, delay: 500 });
const second = g.animate("a", [{ shown: true, offset: 1 }], { duration: 1000 });
first.finished.then((result) => { equal("replaced", result.completed, false); equal("replaced state", first.playState, "cancelled"); });
throws("an easing", TypeError, "RG_ANIMATION_START", () => g.animate("a", [{ x: 1 }], { duration: 100, easing: "bounce" }));
"#,
    );
    let mut container = regis_page(&source);
    let mut log = Vec::new();
    for at in 0..12 {
        log.extend(lines(&container.step(&tick(at, u64::from(at))).unwrap()));
    }
    assert_checks(&log, 8);
}

/// `rotated` through the prelude (script-api.md section 6.13): commands
/// in, commands out, and section 6.13's refusal a `RangeError`.
#[test]
fn rotated_through_the_prelude() {
    let source = script(
        r#"
const g = nt.regis;
equal("rotated", JSON.stringify(g.rotated([{ vector: [["+10", "+0"]] }], 90)), '[{"vector":[["+0","-10"]]}]');
equal("about a pivot", JSON.stringify(g.rotated([{ position: [[200, 100]] }], 22.5, [100, 100])), '[{"position":[[192,62]]}]');
throws("text by 30", RangeError, "ROTATED", () => g.rotated([{ text: "A" }], 30));
done();
"#,
    );
    let mut container = regis_page(&source);
    assert_checks(&lines(&container.step(&tick(0, 0)).unwrap()), 3);
}

/// Section 6.11: "The event bubbles from the drawing hit up its parent
/// chain, then to `nt`; `stopPropagation()` ends it." A move and a
/// release on a child drawing are heard by its own listener, then its
/// parent's, then nt's, each naming the drawing hit and its path; a
/// press its parent stops goes no further. Before the fix the prelude
/// never linked a drawing to its parent or to nt, so the event ended at
/// the child, and a drag over a detectable drawing never heard its
/// release (the ReGIS demonstration channel's page 443).
#[test]
fn a_pointer_event_on_a_child_drawing_bubbles_to_its_parent_then_nt() {
    // The host numbers the page's drawings from 1 in the order made
    // (section 6.4), so the knob is drawing 2.
    const KNOB: i32 = 2;
    // Bit 10 of the pointer event's first number: the primary pointer
    // (`PointerAction` in src/ops.rs).
    const PRIMARY: i32 = 1024;
    let body = r#"
const g = nt.regis;
g.drawing("panel", { detectable: true, contents: [{ position: [[100, 100]] }, { vector: [["+200", "+0"]] }] });
g.drawing("knob", { parent: "panel", detectable: true, x: 10, y: 0, contents: [{ position: [[100, 100]] }, { vector: [["+20", "+0"]] }] });
const heard = (where) => (e) => console.log(where + " " + e.type + " " + e.id + " " + e.path.join(">"));
for (const type of ["pointermove", "pointerup"]) {
  g.on(type, "knob", heard("knob"));
  g.on(type, "panel", heard("panel"));
}
g.on("pointerdown", "panel", (e) => { console.log("panel stops pointerdown"); e.stopPropagation(); });
for (const type of ["pointermove", "pointerup", "pointerdown"]) {
  nt.addEventListener(type, (e) => console.log("nt " + e.type + " " + (e.target === nt ? "nt" : "the knob")));
}
"#;
    let mut container = regis_page(&script(body));
    assert_eq!(lines(&container.step(&tick(0, 0)).unwrap()), Vec::<String>::new());
    let pointer = |action: PointerAction| ints_event(EventKind::Pointer, [action.number() | PRIMARY, 115, 100, KNOB], &[1, 0, 5, 0]);
    let events = vec![pointer(PointerAction::MOVE), pointer(PointerAction::UP), pointer(PointerAction::DOWN)];
    let batch = container.step(&with_events(1, 1, events)).unwrap();
    assert_eq!(
        lines(&batch),
        [
            "knob pointermove knob knob>panel",
            "panel pointermove knob knob>panel",
            "nt pointermove the knob",
            "knob pointerup knob knob>panel",
            "panel pointerup knob knob>panel",
            "nt pointerup the knob",
            "panel stops pointerdown",
        ]
    );
}
