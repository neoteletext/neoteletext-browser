//! The components' drawings on the page's table (work package U2): a
//! script's own operations do not reach them, and a component the page
//! has no room for leaves the table and the step's operations exactly as
//! they were.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing, reason = "tests")]

use protocol::script::{ContextFlags, ContextId, ContextOpen, Level, Renderer, SEED_BYTES};

use crate::host::{Host, Payload, Reply};
use crate::limits::{MAX_BATCH_BYTES, MAX_HOST_STATE_BYTES};
use crate::ops::Op;
use crate::ui::Kind;
use crate::ui::limits::MAX_UI_OPTION_BYTES;

/// The page context's number in a host call.
const PAGE: i32 = 2;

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
            flags: ContextFlags { pointer_press: true, ..ContextFlags::default() },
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
        200,
    );
    host.begin_step(0);
    host
}

/// The number of `kind` among the kinds, as operation `UI_CREATE` takes it.
fn kind_number(kind: Kind) -> i32 {
    i32::try_from(Kind::ALL.iter().position(|one| *one == kind).unwrap()).unwrap()
}

/// Makes a component of `kind` at row 2, 12 columns by 3 rows, with `options`.
fn create(host: &mut Host, kind: Kind, options: &str) -> Reply {
    host.call(PAGE, Op::UI_CREATE.number(), &[kind_number(kind), 2, 0, 12, 3], Payload::Text(options.as_bytes()))
}

fn call(host: &mut Host, op: Op, document: &str) -> Reply {
    let payload = if document.is_empty() { Payload::None } else { Payload::Text(document.as_bytes()) };
    host.call(PAGE, op.number(), &[], payload)
}

/// A script's drawing `id` with default attributes, below `parent` when given.
fn drawing(host: &mut Host, id: &str, parent: Option<&str>) -> Reply {
    let parent = parent.map_or_else(String::new, |parent| format!(r#", "drawing": {{ "parent": "{parent}" }}"#));
    call(host, Op::RG_DRAWING, &format!(r#"{{ "id": "{id}"{parent} }}"#))
}

#[test]
fn a_scripts_own_operations_do_not_reach_a_components_drawings() {
    let mut host = host();
    assert!(matches!(create(&mut host, Kind::Button, r#"{"text":"Go"}"#), Reply::Int(_)));
    // The button's drawings are the first the page was given: 1 to 5.
    let numbers: Vec<u16> = host.regis.ui.nodes.iter().map(|node| node.number).collect();
    assert_eq!(numbers, vec![1, 2, 3, 4, 5]);
    // A component's drawing is named by the host with a full stop first,
    // which no script's id can be: as a target it is a class no drawing has.
    for number in 1..=5 {
        let target = format!(".{number}");
        assert_eq!(call(&mut host, Op::RG_SET, &format!(r#"{{ "target": "{target}", "attributes": {{ "x": 50 }} }}"#)), Reply::Int(0));
        assert_eq!(call(&mut host, Op::RG_REMOVE, &format!(r#""{target}""#)), Reply::Int(0));
        assert!(matches!(drawing(&mut host, "child", Some(&target)), Reply::Type(_)), "a script's drawing does not hang from a component's");
    }
    // The script's own drawing is the next number, and is its own.
    assert_eq!(drawing(&mut host, "own", None), Reply::Int(6));
    assert_eq!(host.regis.find(ContextId::Page, "own"), Some(6));
    assert_eq!(call(&mut host, Op::RG_SET, r#"{ "target": "own", "attributes": { "x": 50 } }"#), Reply::Int(1));
    // Removing all deletes the script's drawings alone.
    assert_eq!(call(&mut host, Op::RG_REMOVE_ALL, ""), Reply::Undefined);
    assert!(String::from_utf8_lossy(&host.regis.out).ends_with("D(K6)"), "{}", String::from_utf8_lossy(&host.regis.out));
    assert_eq!(host.regis.drawings.len(), 5);
    // What was staged is what the renderer's own terminal takes.
    host.regis_commit();
    assert!(host.regis.failures.iter().all(Option::is_none) && host.regis.ready.is_some());
}

#[test]
fn a_component_the_page_has_no_room_for_changes_nothing() {
    let mut host = host();
    assert!(matches!(create(&mut host, Kind::Button, r#"{"text":"Go"}"#), Reply::Int(_)));
    // The host's bytes are lowered to leave room for four text
    // components, as one costs, beside the room every component call
    // asks for its options (two of `MAX_UI_OPTION_BYTES`), where a menu of
    // forty rows needs about eighty: what bounds the page's drawings is its
    // bytes (TODO-7754 step 3). Since drawings are charged at their real
    // size (TODO-8142) a text costs about 1.4 KB, and sixteen of them were
    // less than the options' room.
    let held = host.state_bytes();
    assert!(matches!(create(&mut host, Kind::Text, r#"{"text":"room"}"#), Reply::Int(_)));
    let each = host.state_bytes() - held;
    host.set_limits_for_test(host.state_bytes() + 2 * MAX_UI_OPTION_BYTES + 4 * each, MAX_BATCH_BYTES);
    let base = host.regis.drawings.len();
    let before = (host.regis.drawings.clone(), host.regis.out.clone(), host.regis.contents, host.regis.ui.nodes.clone(), host.budget(ContextId::Page));
    // A menu of forty rows wants about a hundred drawings: one of them is
    // refused, by the host's bound, and those made are taken back.
    let items = (0..40).map(|n| format!(r#"{{"text":"item {n}"}}"#)).collect::<Vec<_>>().join(",");
    let Reply::Range(message) = create(&mut host, Kind::Menu, &format!(r#"{{"items":[{items}]}}"#)) else { panic!("the menu is refused") };
    assert!(message.starts_with("MAX_HOST_STATE_BYTES: "), "{message}");
    let after = (host.regis.drawings.clone(), host.regis.out.clone(), host.regis.contents, host.regis.ui.nodes.clone(), host.budget(ContextId::Page));
    assert!(before == after, "a refused component changed the page's drawings, its staged operations or its budget");
    // A component that fits is still made.
    let fits = create(&mut host, Kind::Text, r#"{"text":"fits"}"#);
    assert!(matches!(fits, Reply::Int(_)), "{fits:?}");
    assert!(host.regis.drawings.len() > base);
    host.set_limits_for_test(MAX_HOST_STATE_BYTES, MAX_BATCH_BYTES);
    host.regis_commit();
    assert!(host.regis.failures.iter().all(Option::is_none) && host.regis.ready.is_some());
}
