//! `rotated` (script-api.md section 6.13; operation 218): the rounding
//! rule, exact quarter turns, text and pixel vectors by eighths, and the
//! refusals.
#![allow(clippy::unwrap_used, clippy::panic, reason = "tests")]

use protocol::script::{ContextFlags, ContextOpen, Level, Renderer};

use super::super::super::Payload;
use super::*;
use crate::ops::Op;
use crate::random::SEED_BYTES;

fn host() -> Host {
    let mut host = Host::new();
    host.open(
        ContextOpen {
            context: ContextId::Page,
            api: 1,
            renderer: Renderer::Regis,
            level: Level::TwoFive,
            page: 0x1A0,
            subcode: 0,
            flags: ContextFlags::default(),
            tick_divisor: 1,
            language: "en".into(),
            channel_url: "https://example.test/chan/".into(),
            page_url: "https://example.test/chan/1A0.tti".into(),
            script_url: "https://example.test/chan/page.js".into(),
            channel_title: "Example".into(),
            seed: [9; SEED_BYTES],
            epoch_seconds: 1_800_000_000,
            zone_minutes: 0,
            keys: Vec::new(),
            sounds: Vec::new(),
            sound_files: Vec::new(),
            source_bytes: 1,
        },
        100,
    );
    host.begin_step(0, true);
    host
}

/// The turned commands, or the refusal.
fn rotated(contents: &str, degrees: f64, pivot: Option<[i32; 2]>) -> Reply {
    let pivot = pivot.map_or(String::new(), |[x, y]| format!(r#", "pivot": [{x}, {y}]"#));
    let document = format!(r#"{{ "contents": {contents}, "degrees": {degrees}{pivot} }}"#);
    host().call(2, Op::RG_ROTATED.number(), &[], Payload::Text(document.as_bytes()))
}

fn turned(contents: &str, degrees: f64, pivot: Option<[i32; 2]>) -> String {
    match rotated(contents, degrees, pivot) {
        Reply::Text(text) => text,
        other => panic!("{contents} by {degrees}: {other:?}"),
    }
}

fn refused(contents: &str, degrees: f64, bound: &str) {
    match rotated(contents, degrees, None) {
        Reply::Range(text) => assert!(text.contains(bound), "{contents}: {text}"),
        other => panic!("{contents} by {degrees}: {other:?}"),
    }
}

/// A quarter turn is exact: counterclockwise on a screen whose y grows
/// down, a point right of the pivot goes above it, and a relative move
/// right becomes a move up.
#[test]
fn a_quarter_turn_is_exact() {
    assert_eq!(
        turned(r#"[{ "position": [[200, 100]] }, { "vector": [["+10", "+0"], ["+0", "+5"], [null, null]] }]"#, 90.0, Some([100, 100])),
        r#"[{"position":[[100,0]]},{"vector":[["+0","-10"],["+5","+0"],[null,null]]}]"#
    );
    assert_eq!(turned(r#"[{ "vector": [["+10", "-3"]] }]"#, -90.0, None), r#"[{"vector":[["+3","+10"]]}]"#);
    assert_eq!(turned(r#"[{ "vector": [["+10", "-3"]] }]"#, 720.0, None), r#"[{"vector":[["+10","-3"]]}]"#);
}

/// Section 6.13's rounding: each relative coordinate turned as a
/// displacement and rounded half away from zero, so a path's rounding
/// does not accumulate.
#[test]
fn rounding_halves_away_from_zero() {
    // 45 degrees: [+1, +0] is (0.707, -0.707); [+10, +0] is (7.07, -7.07).
    assert_eq!(turned(r#"[{ "vector": [["+1", "+0"], ["+10", "+0"]] }]"#, 45.0, None), r#"[{"vector":[["+1","-1"],["+7","-7"]]}]"#);
    // 30 degrees of [+2, +0]: (1.732, -1.0).
    assert_eq!(turned(r#"[{ "vector": [["+2", "+0"]] }]"#, 30.0, None), r#"[{"vector":[["+2","-1"]]}]"#);
    // 22.5 degrees, solution 12's step: (+0, -12) turned is (-4.59, -11.09).
    assert_eq!(turned(r#"[{ "position": [["+0", "-12"]] }]"#, 22.5, None), r#"[{"position":[["-5","-11"]]}]"#);
}

/// Pixel vectors and text turn by eighths (VT sections 1.11 and 7.8.3):
/// a digit d becomes d plus the eighths, and text takes a string tilt,
/// added to the one given, or given when none was in force; a saved and
/// restored text state restores whether one was in force.
#[test]
fn pixel_vectors_and_text_by_eighths() {
    assert_eq!(turned(r#"[{ "vector": [{ "pixelVectors": "0267" }] }]"#, 90.0, None), r#"[{"vector":[{"pixelVectors":"2401"}]}]"#);
    assert_eq!(
        turned(r#"[{ "text": "A" }, { "text": "B" }]"#, 45.0, None),
        r#"[{"text":"A","options":{"stringTilt":45}},{"text":"B"}]"#,
        "the tilt given holds for the next string"
    );
    assert_eq!(turned(r#"[{ "textOptions": { "stringTilt": 315 } }, { "text": "A" }]"#, 90.0, None), r#"[{"textOptions":{"stringTilt":45}},{"text":"A"}]"#);
    assert_eq!(
        turned(r#"[{ "textControls": "save" }, { "text": "A" }, { "textControls": "restore" }, { "text": "B" }]"#, 180.0, None),
        r#"[{"textControls":"save"},{"text":"A","options":{"stringTilt":180}},{"textControls":"restore"},{"text":"B","options":{"stringTilt":180}}]"#
    );
    assert_eq!(
        turned(r#"[{ "text": "A", "options": { "stringTilt": 90, "size": 2, "characterTilt": 0 } }]"#, 45.0, None),
        r#"[{"text":"A","options":{"stringTilt":135,"size":2,"characterTilt":45}}]"#
    );
}

/// Circles keep their radius: a point on the circle given relative to
/// its centre is left as it is; a centre is turned. An arc keeps its
/// angle.
#[test]
fn circles_and_arcs() {
    assert_eq!(
        turned(r#"[{ "curve": [{ "circle": { "through": ["+7", "+0"] } }, { "circle": { "center": ["+7", "+0"] } }] }]"#, 90.0, None),
        r#"[{"curve":[{"circle":{"through":["+7","+0"]}},{"circle":{"center":["+0","-7"]}}]}]"#
    );
    assert_eq!(turned(r#"[{ "curve": { "arc": 90, "start": ["+5", "+0"] } }]"#, 180.0, None), r#"[{"curve":{"arc":90,"start":["-5","+0"]}}]"#);
}

/// Section 6.13's refusals, each a `RangeError` naming what is refused.
#[test]
fn refusals() {
    refused(r#"[{ "text": "A" }]"#, 30.0, "ROTATED");
    refused(r#"[{ "vector": [{ "pixelVectors": "0" }] }]"#, 10.0, "ROTATED");
    refused(r#"[{ "curve": { "open": [[1, 1], [2, 2]] } }]"#, 90.0, "ROTATED");
    refused(r#"[{ "raw": "P[1,1]" }]"#, 90.0, "ROTATED");
    refused(r#"[{ "regisText": "P[1,1]" }]"#, 90.0, "ROTATED");
    refused(r#"{ "regisText": "P[1,1]" }"#, 90.0, "ROTATED");
    refused(r#"[{ "position": [[5, "+1"]] }]"#, 90.0, "ROTATED");
    refused(r#"[{ "position": [[5, null]] }]"#, 90.0, "ROTATED");
    // About [0, 0], a point right of the pivot goes above the screen.
    refused(r#"[{ "position": [[10, 0]] }]"#, 90.0, "ABSOLUTE_COORDINATE");
    // What the encoder refuses is refused with its own error.
    assert!(matches!(rotated(r#"[{ "position": [[-1, 0]] }]"#, 90.0, None), Reply::Range(text) if text.contains("ABSOLUTE_COORDINATE")));
    assert!(matches!(rotated(r#"[{ "call": "nothing" }]"#, 90.0, None), Reply::Type(_)));
    assert!(matches!(rotated("[]", 90.0, Some([0, 40000])), Reply::Range(_)));
}
