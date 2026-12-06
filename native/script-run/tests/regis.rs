//! The ReGIS API's two worked examples (script-api.md section 6.4; work
//! packages R1 and R2, rdm TODO-7298 and TODO-7300) run by the standalone
//! runner against their kept results: the scripts as the specification
//! has them (`native/script/tests/regis_page/`), their ReGIS drawn by the
//! decoder's own engine with the decoder's own fonts.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]

use std::path::Path;
use std::process::{Command, Output, Stdio};

const PROGRAM: &str = env!("CARGO_BIN_EXE_neoteletext-script-run");

/// Runs one of the examples for `ticks` against the kept results of
/// `page`, with pictures at `pictures`.
fn example(script: &str, page: &str, ticks: &str, pictures: &str) -> Output {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let kept = manifest.join("tests/pages").join(page);
    Command::new(PROGRAM)
        .arg("run")
        .arg(manifest.join("../script/tests/regis_page").join(script))
        .args(["--ticks", ticks, "--png-at", pictures, "--input"])
        .arg(kept.join("input.txt"))
        .arg("--expect")
        .arg(kept.join("expect"))
        .arg("--unconfined")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn said(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

/// The page: a background with its title, a caption painted at its
/// paint rate, and a button whose looks the decoder shows by itself;
/// Enter navigates. The pictures are the page as the decoder paints it
/// tick by tick: at tick 39 the caption is part painted, and at tick 179
/// whole.
#[test]
fn the_regis_page_example_matches_its_kept_run() {
    let output = example("example-page.js", "regis-page", "180", "0,39,179");
    let all = said(&output);
    assert_eq!(output.status.code(), Some(0), "{all}");
    assert!(all.contains("matched the 6 kept files"), "{all}");
    assert!(all.contains("runner note navigate 106"), "Enter navigates: {all}");
}

/// The game: drawings moved by `set`, one commit a step. At tick 99 the
/// boat has sailed to the right edge and crates are falling.
#[test]
fn the_regis_game_example_matches_its_kept_run() {
    let output = example("example-game.js", "regis-game", "100", "0,99");
    let all = said(&output);
    assert_eq!(output.status.code(), Some(0), "{all}");
    assert!(all.contains("matched the 5 kept files"), "{all}");
}

/// Section 8 on ReGIS (work package U2, rdm TODO-7306): the page of all
/// thirteen kinds of component (`native/script/tests/ui/thirteen-regis.js`,
/// the page of the teletext run with its renderer changed) run against
/// its kept results, with scripted keys, typed text and a press of the
/// pointer on a row of the menu. Each component's event is in the kept
/// log, line by line the events of the teletext run, and the components'
/// drawings are painted by the decoder's own engine with the decoder's
/// fonts: the highlight moved, the toggle's knob, the slider's thumb, the
/// field's text and its caret are in the kept pictures.
#[test]
fn the_page_of_all_thirteen_kinds_on_regis_matches_its_kept_run() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let kept = manifest.join("tests/pages/thirteen-regis");
    let output = Command::new(PROGRAM)
        .arg("run")
        .arg(manifest.join("../script/tests/ui/thirteen-regis.js"))
        .args(["--page", "100", "--ticks", "70", "--png-at", "0,45,69", "--input"])
        .arg(kept.join("input.txt"))
        .arg("--expect")
        .arg(kept.join("expect"))
        .arg("--unconfined")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let all = said(&output);
    assert_eq!(output.status.code(), Some(0), "{all}");
    assert!(all.contains("matched the 6 kept files"), "{all}");
    let log = std::fs::read_to_string(kept.join("expect/log.txt")).unwrap();
    let events: Vec<&str> = log.lines().filter(|line| line.contains(" page log ")).map(|line| line.split(" page log ").nth(1).unwrap()).collect();
    assert_eq!(
        events,
        vec![
            "made 13 components, 73 drawings, 3881 bytes of contents; focus on story",
            "move menu 1",
            "move menu 3",
            "move tides 1",
            "change sound true",
            "change volume 5",
            "change name \"Mary Rose\"",
            "change name \"Mary Ros\"",
            "activate menu 3",
        ]
    );
    // Every section of every batch was drawn: ReGIS and its animation
    // operations are all a page of components sends.
    assert!(!all.contains("NOT DRAWN"), "{all}");
}

/// TODO-7956 item 4: the runner gave `localX` and `localY` as 0, 0 for a
/// pointer line, both when the line named the drawing (`thing=`) and when
/// the runner picked it. It now gives the place within the drawing hit
/// as the browser's decoder does (`Engine::script_hit`, from the pick
/// record: the renderer's "Picking", section 4.4), unless the line gives
/// it with `local=`. A box at (100, 200), and in it a child box at (20,
/// 10) from its parent's origin: a press at (130, 215) is at (10, 5) in
/// the child, which is hit, and a press at (105, 205) at (5, 5) in the
/// parent. A press on the child bubbles to the parent's listener too
/// (section 6.11, TODO-7951), naming the child hit and its place in it.
#[test]
fn a_pointer_line_is_given_its_place_within_the_drawing_hit() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("script-run-local-place");
    std::fs::create_dir_all(&folder).unwrap();
    let script = folder.join("page.js");
    std::fs::write(
        &script,
        r#"/*! nt
{ "api": 3, "renderer": "regis", "pointer": "press" }
*/
const g = nt.regis;
const box = (width, height) => [{ write: { foregroundIntensity: 7 } }, { position: [[0, 0]] }, { vector: [[width, null]], write: { shading: { toY: height } } }];
g.drawing("parent", { x: 100, y: 200, detectable: true, contents: box(60, 30) });
g.drawing("child", { parent: "parent", x: 20, y: 10, detectable: true, contents: box(20, 10) });
for (const id of ["parent", "child"]) g.on("pointerdown", id, (event) => console.log("down " + event.id + " " + event.localX + "," + event.localY));
"#,
    )
    .unwrap();
    let input = folder.join("input.txt");
    std::fs::write(&input, "2 pointer down 130 215\n3 pointer down 105 205\n4 pointer down 130 215 thing=2\n5 pointer down 130 215 local=1,2\n").unwrap();
    let output =
        Command::new(PROGRAM).arg("run").arg(&script).args(["--ticks", "8", "--input"]).arg(&input).arg("--unconfined").stdin(Stdio::null()).output().unwrap();
    let all = said(&output);
    let heard: Vec<&str> = all.lines().filter(|line| line.contains(" page log down ")).map(|line| line.split(" page log ").nth(1).unwrap()).collect();
    assert_eq!(
        heard,
        ["down child 10,5", "down child 10,5", "down parent 5,5", "down child 10,5", "down child 10,5", "down child 1,2", "down child 1,2"],
        "{all}"
    );
}
