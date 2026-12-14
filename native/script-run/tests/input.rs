//! The input script (script-api.md section 16, "Injects every event of
//! section 4.2"): each kind of line reaches a script as the event the
//! specification names, with every field, through the script library's
//! own prelude. The packing of a pointer event's first number, which the
//! runner writes and the prelude reads, is held together by this test.

mod common;

use common::{CLAIMS, Given, log, message, run, status};
use protocol::script::{Event, EventKind};
use script_run::Status;
use script_run::channel_files::Held;
use script_run::files;
use script_run::input::{InputScript, Item, parse};
use script_run::limits::{KEY_HOLD_TICKS, KEY_SPACING_TICKS};
use script_run::worker::run_given;

const WATCHER: &str = r#"
const show = (event) => {
  const fields = ["key", "repeat", "shiftKey", "ctrlKey", "altKey", "metaKey", "lost", "data", "pointerId", "pointerType", "isPrimary", "button", "buttons",
                  "x", "y", "localX", "localY", "deltaX", "deltaY", "cause", "tick", "code", "bound"];
  const said = fields.filter((name) => event[name] !== undefined && event[name] !== null).map((name) => name + "=" + event[name]);
  if (event.destination) said.push("to=" + event.destination.url + "|" + event.destination.number);
  console.log(event.type, said.join(" "));
};
for (const type of ["keydown", "keyup", "text", "pointerdown", "pointerup", "pointermove", "pointercancel", "wheel", "focus", "blur",
                    "visibilitychange", "navigate", "fault", "close"]) nt.addEventListener(type, show);
nt.sound.addEventListener("cue", (event) => console.log("cue", event.channel, event.cue));
nt.sound.addEventListener("ended", (event) => console.log("ended", event.channel));
"#;

const INPUT: &str = "\
# every kind of line
1 keydown Enter shift
1 keydown a ctrl alt meta repeat
2 keyup Enter
2 keyup a lost
3 key Enter
4 text h\u{e9}llo\\tthere\\\\
5 pointer down 12 7 button=1 buttons=2 type=touch id=5 local=3,4
6 pointer move 13 8
6 pointer up 13 8 type=pen secondary
7 pointer cancel 0 0
# a wheel line that names its thing is sent as written; one that names none
# is picked as the decoder picks the viewer's wheel (the test below)
8 wheel 30 -390 thing=0 at=12,7 local=2,3
9 focus
9 blur
10 navigate link https://channel.test/101
10 navigate browser 200
11 cue 2 9
11 ended 3
11 fault 4 MAX_SPRITES
12 hide
14 show
15 close
";

/// Section 4.2's fields, kind by kind.
#[test]
fn every_kind_of_line_is_the_event_the_specification_names() {
    let page = format!("{CLAIMS}{WATCHER}");
    let made = run(&Given { arguments: &["--ticks", "30"], page: Some(&page), input: Some(INPUT), ..Given::default() });
    assert_eq!(status(&made), Status::Matched, "{}", message(&made));
    let said: Vec<String> =
        log(&made).into_iter().filter(|line| line.contains(" page log ") && !line.contains("tick=")).map(|line| line.replacen(" page log", "", 1)).collect();
    let wanted = [
        "000001 keydown key=Enter repeat=false shiftKey=true ctrlKey=false altKey=false metaKey=false",
        "000001 keydown key=a repeat=true shiftKey=false ctrlKey=true altKey=true metaKey=true",
        "000002 keyup key=Enter repeat=false shiftKey=false ctrlKey=false altKey=false metaKey=false lost=false",
        "000002 keyup key=a repeat=false shiftKey=false ctrlKey=false altKey=false metaKey=false lost=true",
        "000003 keydown key=Enter repeat=false shiftKey=false ctrlKey=false altKey=false metaKey=false",
        "000003 keyup key=Enter repeat=false shiftKey=false ctrlKey=false altKey=false metaKey=false lost=false",
        // The log is plain text: it shows the tab the text carried as a space.
        "000004 text data=h\u{e9}llo there\\",
        "000005 pointerdown pointerId=5 pointerType=touch isPrimary=true button=1 buttons=2 x=12 y=7 localX=3 localY=4",
        // With no `local=` and nothing under the pointer, the place within
        // is the page's own cell, as the decoder gives it (section 4.4).
        "000006 pointermove pointerId=1 pointerType=mouse isPrimary=true button=0 buttons=0 x=13 y=8 localX=13 localY=8",
        "000006 pointerup pointerId=1 pointerType=pen isPrimary=false button=0 buttons=0 x=13 y=8 localX=13 localY=8",
        "000007 pointercancel pointerId=1",
        "000008 wheel pointerId=1 pointerType=mouse isPrimary=true button=0 buttons=0 x=12 y=7 localX=2 localY=3 deltaX=0.25 deltaY=-3.25",
        "000009 focus ",
        "000009 blur ",
        "000010 navigate cause=link to=https://channel.test/101|null",
        "000010 navigate cause=browser to=null|200",
        "000011 cue 2 9",
        "000011 ended 3",
        "000011 fault code=4 bound=MAX_SPRITES",
        "000012 visibilitychange ",
        "000014 visibilitychange ",
        "000016 close ",
    ];
    for line in wanted {
        assert!(said.iter().any(|held| held.starts_with(line.trim_end())), "no line `{line}` in {said:#?}");
    }
    // The verdicts: a keydown no handler cancelled was heard and let through.
    assert!(log(&made).iter().any(|line| line == "000001 runner note verdicts hh"), "{:#?}", log(&made));
}

/// Sections 4.2 and 4.3 (TODO-8212): a wheel line that names no thing
/// is sent as the browser's decoder sends the viewer's wheel: to the
/// sprite under the pointer that takes the wheel, which need not be
/// detectable, with the cell within it; and off it, nowhere.
#[test]
fn a_wheel_line_goes_to_the_thing_that_takes_the_wheel_and_nowhere_else() {
    const LIST: &str = r#"
const tt = nt.teletext;
tt.defineObject("nothing", tt.block(1, 1).definition("passive"));
tt.sprite("list", { frames: ["nothing"], row: 5, column: 10, rows: 4, columns: 20, wheel: true });
nt.addEventListener("wheel", (event) => console.log("wheel", event.x, event.y, event.localX, event.localY, event.deltaY));
"#;
    let page = format!("{CLAIMS}{LIST}");
    let made =
        run(&Given { arguments: &["--ticks", "6"], page: Some(&page), input: Some("2 wheel 0 120 at=12,6\n3 wheel 0 240 at=2,2\n"), ..Given::default() });
    assert_eq!(status(&made), Status::Matched, "{}", message(&made));
    let heard: Vec<String> = log(&made).into_iter().filter(|line| line.contains(" page log wheel ")).collect();
    assert_eq!(heard, ["000002 page log wheel 12 6 2 1 1"], "over the sprite, and not off it");
}

/// The reader: what it refuses, each with its line.
#[test]
fn the_reader_refuses_what_is_not_an_input_script() {
    for (bad, why) in [
        ("x keydown a\n", "not a tick"),
        ("5 keydown a\n4 keydown a\n", "never go down"),
        ("1 keydown\n", "names its key"),
        ("1 keydown a hyper\n", "not a modifier"),
        ("1 keyup a repeat\n", "not a modifier"),
        ("1 pointer press 1 2\n", "not a pointer action"),
        ("1 pointer down 1 2 button=16\n", "is not 0 to 15"),
        ("1 pointer down 1 2 type=finger\n", "not a pointer type"),
        ("1 pointer down 1\n", "pointer ACTION X Y"),
        ("1 wheel 1\n", "wheel DX DY"),
        ("1 text a\\q\n", "followed by"),
        ("1 navigate whim 100\n", "not a cause"),
        ("1 fault 1 lower\n", "not a name in capitals"),
        ("1 focus now\n", "takes no fields"),
        ("36000 focus\n", "not a tick"),
        ("1\n", "TICK kind fields"),
    ] {
        let refused = parse(bad.as_bytes()).expect_err(bad);
        assert!(refused.contains(why) && refused.starts_with("line "), "`{}` was refused with `{refused}`, not for `{why}`", bad.trim_end());
    }
    assert!(parse(&[0xFF, b'\n']).is_err(), "bytes that are not UTF-8");
    let read = parse(b"# a comment\n\n3 key a\r\n3 painted 7\n3 bounds 7 1 2 3 4\n3 cycleend 9\n3 ui 4 2 {\"value\":1}\n").unwrap();
    assert_eq!(read.items.len(), 6);
    assert_eq!(read.at(3).count(), 6);
    assert_eq!(read.at(2).count(), 0);
    assert!(matches!(read.items[2], (3, Item::Painted(7))));
}

/// The space bar, whose key value is one space and so no word of a line,
/// is written `\s` (TODO-7415); a key line with no name is still refused.
#[test]
fn a_key_line_can_name_the_space_bar() {
    let read = parse(b"5 key \\s shift\n").unwrap();
    let names: Vec<&[u8]> = read
        .items
        .iter()
        .map(|(_, item)| match item {
            Item::Event(event) => event.payload.as_slice(),
            _ => b"",
        })
        .collect();
    assert_eq!(names, [b" ".as_slice(), b" ".as_slice()]);
    assert!(parse(b"5 key\n").expect_err("no name").contains("names its key"));
}

/// The manifest of the field's page: it names `ArrowLeft` and claims text,
/// and names no letter, as a page with a text field does.
const FIELD_PAGE: &str = r#"/*! nt {"api": 1, "renderer": "teletext", "keys": ["ArrowLeft"], "text": true, "tick": 1} */
// One field, which the focus rests on as the first component that takes keys (section 8).
nt.ui.field({ id: "name", at: { row: 5, column: 0, columns: 20 }, longest: 12 });
nt.addEventListener("change", (e) => console.log("change " + e.component.id + " " + JSON.stringify(e.value)));
nt.addEventListener("keydown", (e) => console.log("keydown " + e.key));
nt.addEventListener("text", (e) => console.log("text " + JSON.stringify(e.data)));
"#;

/// `render --keys` gives each key as the browser gives a viewer's key to
/// the page's scripts (TODO-7967): its keydown and keyup only when a
/// manifest names it, as the decoder does, and what it types as a `text`
/// event after its keydown when a manifest claims text, as the trusted
/// core's gate does. Before, every key was given as a keydown and a keyup
/// and none typed anything.
#[test]
fn keys_are_given_as_the_browser_gives_them_by_the_manifests_claims() {
    let manifest = decoder::scripts::manifest::read(FIELD_PAGE.as_bytes()).unwrap();
    let keys: Vec<String> = ["a", "b", "ArrowLeft", "c", "F2", "Space"].into_iter().map(str::to_owned).collect();
    let read = InputScript::of_keys(&keys, &[&manifest]).unwrap();
    let at = |index: u64| (index + 1) * KEY_SPACING_TICKS;
    let event = |kind: EventKind, payload: &str| Item::Event(Event { kind, numbers: [0; 4], payload: payload.as_bytes().to_vec() });
    let wanted = vec![
        (at(0), event(EventKind::Text, "a")),
        (at(1), event(EventKind::Text, "b")),
        (at(2), event(EventKind::KeyDown, "ArrowLeft")),
        (at(2) + KEY_HOLD_TICKS, event(EventKind::KeyUp, "ArrowLeft")),
        (at(3), event(EventKind::Text, "c")),
        // F2 is named by no manifest and types nothing: nothing is given.
        (at(5), event(EventKind::Text, " ")),
    ];
    assert_eq!(read.items, wanted);
    // With no claim of text, a key that types gives nothing either.
    let silent = decoder::scripts::manifest::read(br#"/*! nt {"api": 1, "renderer": "teletext", "keys": ["a"]} */"#).unwrap();
    let read = InputScript::of_keys(&["a".to_owned(), "b".to_owned()], &[&silent]).unwrap();
    assert_eq!(read.items, vec![(at(0), event(EventKind::KeyDown, "a")), (at(0) + KEY_HOLD_TICKS, event(EventKind::KeyUp, "a"))]);
}

/// A focused field in a page `render --keys` presses keys on (Hackaday
/// page 102's search field, TODO-7967): the letters type into it, and
/// `ArrowLeft`, which the page names, moves its caret, so the next letter
/// goes before the last. Before, the letters reached the page only as
/// keydowns, which a field does not type from, so the field stayed empty
/// and `ArrowLeft` had nothing to move over.
#[test]
fn render_keys_type_into_a_focused_field_and_arrow_left_moves_its_caret() {
    let arguments = ["render", "page.js", "--keys", "a, b, ArrowLeft, c", "--audio", "kept.wav", "--length", "3s"].join("\0");
    let blobs = vec![(files::ARGUMENTS.to_owned(), arguments.into_bytes()), (files::PAGE_SCRIPT.to_owned(), FIELD_PAGE.as_bytes().to_vec())];
    let made = run_given(&blobs, &mut Held::default());
    assert_eq!(status(&made), Status::Matched, "{}", message(&made));
    let said: Vec<String> = log(&made).iter().filter_map(|line| line.split_once(" page log ").map(|(_, said)| said.to_owned())).collect();
    assert_eq!(
        said,
        ["text \"a\"", "change name \"a\"", "text \"b\"", "change name \"ab\"", "keydown ArrowLeft", "text \"c\"", "change name \"acb\"",],
        "{:#?}",
        log(&made)
    );
}
