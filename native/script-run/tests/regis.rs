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
        .args(["--ticks", ticks, "--sound-allowed", "--png-at", pictures, "--input"])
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
/// paint rate, and a button whose release navigates. The pictures are the
/// page as the decoder paints it tick by tick: at tick 39 the caption is
/// part painted, and at tick 179 whole. When it is whole (tick 126, now
/// that the decoder's clock is the runner's tick exactly, TODO-7928; at a
/// whole 16,666 microseconds a tick it was a tick behind and said 127) the
/// decoder reports it painted and the example answers by playing sound 1, which a
/// JavaScript page with no page file has no way yet to bring (the
/// specification's section 18): the call is refused, as it is in the
/// browser, and the kept log holds that error.
#[test]
fn the_regis_page_example_matches_its_kept_run() {
    let output = example("example-page.js", "regis-page", "180", "0,39,179");
    let all = said(&output);
    assert_eq!(output.status.code(), Some(0), "{all}");
    assert!(all.contains("matched the 6 kept files"), "{all}");
    assert!(all.contains("runner note navigate 106"), "the button's release navigates: {all}");
    assert!(all.contains("000126 page error uncaught: TypeError: the channel announced no such sound"), "the decoder's painted report is heard: {all}");
}

/// The game: drawings moved by their properties, one commit a step. At
/// tick 99 the boat has sailed to the right edge and crates are falling.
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
            "made 13 components, 73 drawings, 3860 bytes of contents; focus on story",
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
