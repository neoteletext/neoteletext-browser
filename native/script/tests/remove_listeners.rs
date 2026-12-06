//! Removing a renderer's thing that still has listeners (script-api.md
//! sections 3.3, 3.9 and 4.1; rdm TODO-7955 and TODO-7956): a teletext
//! control, a ReGIS drawing with its children, and a NAPLPS object, each
//! removed by `remove`, by `removeAll` or by its scope's end, throw
//! nothing; their listeners go with them, the host told of each, so that
//! an `NtListener`'s `remove()` afterwards is harmless and the host holds
//! no listener for what is gone. And the ReGIS faults found porting the
//! ReGIS demonstration channel: a scope's end removes its drawings, and a
//! class target matches one class among several.
mod common;

use common::{Opens as _, assert_checks, claim, container, lines, opening, script, tick};
use protocol::script::{ContextId, Renderer};

/// Runs `body` as a page context's script on a page of `renderer`,
/// everything claimed, and holds its first step to `passed` checks with
/// no failure and nothing uncaught.
#[track_caller]
fn page_passes(renderer: Renderer, body: &str, passed: u32) {
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.renderer = renderer;
    claim(&mut open, &[]);
    container.open_with(open, script(body).as_bytes()).expect("the page opens");
    let first = container.step(&tick(0, 0)).expect("the step is answered");
    assert_checks(&lines(&first), passed);
}

/// What each script below starts with: `quietly(name, fn)` checks that
/// `fn` throws nothing, and `listening()` is how many listeners the host
/// holds for the context (`nt.budget()`, section 3.7).
const QUIETLY: &str = r#"
function quietly(name, fn) {
  try { fn(); __passed++; }
  catch (error) { console.error("FAIL " + name + ": threw " + (error && error.name) + ": " + (error && error.message)); }
}
const listening = () => nt.budget().listeners.used;
"#;

/// TODO-7955: the component library's case. A control with `pointerenter`
/// and `pointerleave` listeners removed by its id threw "`TypeError`: no
/// such thing" for each listener, since the prelude told the host of
/// each after the host had let the control go. So did a control declared
/// again in another place, whose old handle the host had let go, and a
/// listener's `remove()` after its control's removal.
#[test]
fn removing_a_teletext_control_with_listeners_throws_nothing() {
    page_passes(
        Renderer::Teletext,
        &format!(
            r#"{QUIETLY}
        const tt = nt.teletext;
        const before = listening();
        tt.control("play", 5, 2, 10);
        const enter = tt.on("pointerenter", "play", () => {{}});
        tt.on("pointerleave", "play", () => {{}});
        equal("the host holds the one kind, the pointer's", listening(), before + 1);
        quietly("remove", () => equal("one control removed", tt.remove("play"), 1));
        equal("the host holds none of its listeners", listening(), before);
        quietly("a listener's remove() afterwards", () => enter.remove());
        throws("its id names nothing now", TypeError, "nt.teletext.on: no sprite or control", () => tt.on("pointerenter", "play", () => {{}}));

        tt.control("next", 7, 2, 10, {{ class: "button wide" }});
        tt.on("pointerenter", ".wide", () => {{}});
        quietly("declared again elsewhere", () => tt.control("next", 9, 2, 10, {{ class: "button wide" }}));
        quietly("removed by one of its classes", () => equal("one control removed", tt.remove(".button"), 1));
        equal("nothing is held", listening(), before);

        const scope = nt.scope(() => tt.control("lamp", 11, 2, 4));
        tt.on("pointerleave", "lamp", () => {{}});
        quietly("its scope's end", () => scope.end());
        equal("nothing is held after the scope", listening(), before);
        done();
    "#
        ),
        12,
    );
}

/// TODO-7955 for ReGIS: a drawing and its child, each with a listener,
/// removed with the parent; then made again under the same ids, which
/// the host may give the same numbers, and listened to afresh, the host
/// told of the new listeners. Then `removeAll`.
#[test]
fn removing_a_regis_drawing_and_its_children_with_listeners_throws_nothing() {
    page_passes(
        Renderer::Regis,
        &format!(
            r#"{QUIETLY}
        const g = nt.regis;
        const before = listening();
        const make = () => {{
          g.drawing("panel", {{ detectable: true }});
          g.drawing("knob", {{ parent: "panel", detectable: true }});
          g.drawing("dial", {{ detectable: true }});
          g.set("dial", {{ parent: "knob" }});
        }};
        make();
        g.on("pointerdown", "panel", () => {{}});
        const knob = g.on("pointermove", "knob", () => {{}});
        g.on("pointerup", "dial", () => {{}});
        equal("the host holds three", listening(), before + 3);
        quietly("remove", () => equal("the parent and its two below", g.remove("panel"), 3));
        equal("the host holds none of theirs", listening(), before);
        quietly("the child's listener's remove() afterwards", () => knob.remove());
        throws("the child's id names nothing now", TypeError, "nt.regis.on: no drawing matches", () => g.on("pointerdown", "knob", () => {{}}));
        quietly("made again", make);
        quietly("listened to again", () => g.on("pointerdown", "knob", () => {{}}));
        equal("the host is told of the new listener", listening(), before + 1);
        quietly("removeAll", () => g.removeAll());
        equal("nothing is held after removeAll", listening(), before);
        done();
    "#
        ),
        11,
    );
}

/// TODO-7956 item 1: a scope's end left its ReGIS drawings, so making
/// one again under its id was refused as "names a drawing already"; the
/// ReGIS demonstration channel's page 731 removed each row's lamps by
/// class after ending its scope. A listener added outside the scope goes
/// with the drawing, and so does a child made outside it.
#[test]
fn a_scopes_end_removes_its_regis_drawings_and_their_listeners() {
    page_passes(
        Renderer::Regis,
        &format!(
            r#"{QUIETLY}
        const g = nt.regis;
        const before = listening();
        const row = () => nt.scope(() => g.drawing("row-0-0", {{ detectable: true }}));
        const scope = row();
        g.drawing("row-0-0-shine", {{ parent: "row-0-0", detectable: true }});
        g.on("pointerdown", "row-0-0", () => {{}});
        g.on("pointerdown", "row-0-0-shine", () => {{}});
        quietly("the scope's end", () => scope.end());
        equal("the host holds none of their listeners", listening(), before);
        throws("the drawing is gone", TypeError, "nt.regis.on: no drawing matches", () => g.on("pointerdown", "row-0-0", () => {{}}));
        quietly("made again under its id", row);
        quietly("its child made again under its id", () => g.drawing("row-0-0-shine", {{ parent: "row-0-0" }}));
        done();
    "#
        ),
        5,
    );
}

/// TODO-7956 item 2: a class target matched only a drawing whose whole
/// class string was that one name, so `".tile"` missed a drawing of
/// class `"tile lit"` (section 3.9: space-separated class names).
#[test]
fn a_regis_class_target_matches_one_class_among_several() {
    page_passes(
        Renderer::Regis,
        &format!(
            r#"{QUIETLY}
        const g = nt.regis;
        const before = listening();
        g.drawing("a", {{ detectable: true, class: "tile lit" }});
        g.drawing("b", {{ detectable: true, class: "tile" }});
        g.drawing("c", {{ detectable: true, class: "tiles" }});
        quietly("listened to by its second class", () => g.on("pointerdown", ".lit", () => {{}}));
        quietly("listened to by its first class", () => g.on("pointerup", ".tile", () => {{}}));
        equal("the pointer's kind on each of two drawings", listening(), before + 2);
        equal("set by a class among several", g.set(".tile", {{ shown: false }}), 2);
        quietly("removed by a class among several", () => equal("two removed", g.remove(".tile"), 2));
        equal("none held", listening(), before);
        quietly("the other is still there", () => g.set("c", {{ shown: true }}));
        done();
    "#
        ),
        8,
    );
}

/// TODO-7955 for NAPLPS: an object with a listener removed by its id,
/// one removed by one of its classes, and one removed by its scope's
/// end, which the prelude never forgot at all.
#[test]
fn removing_a_naplps_object_with_listeners_throws_nothing() {
    page_passes(
        Renderer::Naplps,
        &format!(
            r#"{QUIETLY}
        const n = nt.naplps;
        const before = listening();
        n.defineMacro("dot", [{{ op: "point", to: [[0, 0]] }}]);
        const place = {{ frames: ["dot"], width: 0.125, height: 0.0625, detectable: true }};
        n.object("boat", {{ ...place, x: 0.25, y: 0.25 }});
        const pressed = n.on("pointerdown", "boat", () => {{}});
        quietly("remove", () => equal("one object removed", n.remove("boat"), 1));
        equal("the host holds none of its listeners", listening(), before);
        quietly("a listener's remove() afterwards", () => pressed.remove());

        n.object("buoy", {{ ...place, x: 0.5, y: 0.25, class: "afloat red" }});
        quietly("listened to by its second class", () => n.on("pointerdown", ".red", () => {{}}));
        quietly("removed by its first class", () => equal("one object removed", n.remove(".afloat"), 1));
        equal("nothing is held", listening(), before);

        const scope = nt.scope(() => n.object("gull", {{ ...place, x: 0.1, y: 0.1 }}));
        const gull = n.on("pointerdown", "gull", () => {{}});
        quietly("its scope's end", () => scope.end());
        equal("nothing is held after the scope", listening(), before);
        quietly("the listener's remove() after the scope", () => gull.remove());
        throws("its id names nothing now", TypeError, "no object or region matches", () => n.on("pointerdown", "gull", () => {{}}));
        done();
    "#
        ),
        12,
    );
}
