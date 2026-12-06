//! `nt.regis.rotated` (script-api.md section 6.13; operation 218; work
//! package P5, TODO-7737): arbitrary contents built from the commands'
//! own shapes, with arbitrary coordinates, turned by arbitrary degrees
//! about arbitrary pivots. Nothing panics; a refusal is a `RangeError` or
//! a `TypeError`; turned commands are contents the host takes for a
//! drawing; and a quarter turn is exact, so turning back gives the
//! contents as a turn of none gives them.
#![no_main]

use libfuzzer_sys::fuzz_target;
use neoteletext_script::host::{Host, Payload, Reply};
use neoteletext_script::ops::Op;
use protocol::script::{ContextFlags, ContextId, ContextOpen, Level, Renderer};

/// The page context's number in a host call.
const PAGE: i32 = 2;
/// The most commands one contents document holds here.
const MAX_ITEMS: usize = 24;
/// Coordinates at the edges: the screen's, ReGIS's, and past them.
const COORDINATES: [i64; 12] = [0, 1, -1, 7, 12, 100, 479, 480, 799, 800, 16_383, -16_384];
/// Turns of every kind: none, eighths, quarters, a step of solution 12,
/// whole turns, and the odd.
const DEGREES: [f64; 12] = [0.0, 45.0, 90.0, 180.0, 270.0, -90.0, 22.5, 30.0, 720.0, 1e9, -1e-9, 359.999];

/// Reads the input a piece at a time; past its end every read is zero.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn byte(&mut self) -> u8 {
        let Some((first, rest)) = self.0.split_first() else { return 0 };
        self.0 = rest;
        *first
    }

    fn coordinate(&mut self) -> i64 {
        COORDINATES[usize::from(self.byte()) % COORDINATES.len()]
    }

    /// A coordinate written as ReGIS writes one: absolute, or relative
    /// with its sign.
    fn written(&mut self) -> String {
        let value = self.coordinate();
        match self.byte() % 3 {
            0 => value.abs().to_string(),
            1 => format!("\"+{}\"", value.abs()),
            _ => format!("\"-{}\"", value.abs()),
        }
    }
}

fn opening() -> ContextOpen {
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
        seed: [9; 32],
        epoch_seconds: 1_800_000_000,
        zone_minutes: 0,
        keys: Vec::new(),
        sounds: Vec::new(),
        sound_files: Vec::new(),
        source_bytes: 1,
    }
}

/// One command of the shapes `rotated` turns or refuses.
fn command(input: &mut Bytes<'_>) -> String {
    let (x, y) = (input.written(), input.written());
    match input.byte() % 10 {
        0 => format!(r#"{{"position":[[{x},{y}]]}}"#),
        1 => format!(r#"{{"vector":[[{x},{y}],[null,null]]}}"#),
        2 => format!(r#"{{"vector":[{{"pixelVectors":"{}"}}]}}"#, input.byte() % 8),
        3 => r#"{"text":"A"}"#.to_owned(),
        4 => format!(r#"{{"textOptions":{{"stringTilt":{}}}}}"#, u16::from(input.byte()) * 45 % 360),
        5 => format!(r#"{{"curve":[{{"circle":{{"through":[{x},{y}]}}}}]}}"#),
        6 => format!(r#"{{"curve":[{{"circle":{{"center":[{x},{y}]}}}}]}}"#),
        7 => format!(r#"{{"curve":[{{"arc":{{"center":[{x},{y}],"degrees":{}}}}}]}}"#, i16::from(input.byte().cast_signed())),
        8 => r#"{"textControls":"save"}"#.to_owned(),
        _ => r#"{"raw":"P[1,1]"}"#.to_owned(),
    }
}

fn rotated(host: &mut Host, contents: &str, degrees: f64, pivot: (i64, i64)) -> Reply {
    let document = format!(r#"{{"contents":{contents},"degrees":{degrees},"pivot":[{},{}]}}"#, pivot.0, pivot.1);
    host.call(PAGE, Op::RG_ROTATED.number(), &[], Payload::Text(document.as_bytes()))
}

fuzz_target!(|data: &[u8]| {
    let mut input = Bytes(data);
    let mut host = Host::new();
    host.open(opening(), 100);
    host.begin_step(0, true);
    let count = usize::from(input.byte()) % MAX_ITEMS;
    let items: Vec<String> = (0..count).map(|_| command(&mut input)).collect();
    let contents = format!("[{}]", items.join(","));
    let degrees = DEGREES[usize::from(input.byte()) % DEGREES.len()];
    let pivot = (input.coordinate(), input.coordinate());
    let reply = rotated(&mut host, &contents, degrees, pivot);
    let turned = match reply {
        Reply::Text(turned) => turned,
        Reply::Range(_) | Reply::Type(_) => return,
        other => panic!("rotated gave {other:?} for {contents}"),
    };
    // What `rotated` gives is contents a drawing takes.
    let drawing = format!(r#"{{"id":"t","drawing":{{"shown":false,"contents":{turned}}}}}"#);
    let made = host.call(PAGE, Op::RG_DRAWING.number(), &[], Payload::Text(drawing.as_bytes()));
    assert!(matches!(made, Reply::Int(_)), "{turned} from {contents}: {made:?}");
    // A quarter turn is exact: turned back, the contents are as a turn of
    // none gives them.
    let quarter = (degrees % 90.0).abs() < f64::EPSILON;
    if quarter && let Reply::Text(back) = rotated(&mut host, &turned, -degrees, pivot) {
        let Reply::Text(none) = rotated(&mut host, &contents, 0.0, pivot) else { panic!("a turn of none refused what a turn took: {contents}") };
        assert_eq!(back, none, "a quarter turn and back is not exact for {contents} by {degrees}");
    }
});
