use super::*;
use crate::browser::{Frame, StripState, TabInfo};
use crate::channel::{Channel, PAGES, PageInfo, Status};
use crate::geometry::Point;
use crate::links::LinkRun;
use crate::test_canvas::Recorder;
use crate::theme::{Colour, DIM, FIELD_INK, POINTED_INK, SECURE};
use alloc::string::String;
use alloc::vec;

const WIDTH: f64 = 1440.0;
const HEIGHT: f64 = 900.0;
/// After the zoom's 300 milliseconds: the page is open.
const OPEN: u64 = 1_000;
const VERSION: u32 = 5;

fn channel() -> Channel {
    let mut channel = Channel::empty();
    channel.channel = 7;
    for index in (0..PAGES).filter(|index| index % 3 != 2) {
        channel.pages[index] = Some(PageInfo { title: format!("Page {index}"), status: Status::Loaded, subpages: 0 });
    }
    channel
}

fn run(row: u8, column: u8, length: u8, kind: LinkKind) -> LinkRun {
    LinkRun { row, column, length, double: false, light: false, kind }
}

fn page_links(version: u32) -> PageLinks {
    PageLinks { version, runs: vec![run(5, 10, 3, LinkKind::Page), run(7, 0, 12, LinkKind::Web)], controls: Vec::new(), remapped: vec![0x302] }
}

/// A browser with its first page zoomed and open, its image at `VERSION`.
fn opened() -> (Browser, Recorder, PageKey, Rect) {
    let mut browser = Browser::new(Frame { left_inset: 0.0, window_buttons: true });
    browser.set_tabs(
        vec![TabInfo {
            title: "one".into(),
            colour: 0,
            channel: 7,
            muted: false,
            private: false,
            costly: false,
            address: "https://example.invalid/".into(),
            page: None,
            subpage: None,
            page_title: String::new(),
        }],
        0,
    );
    browser.set_strip(StripState { address: "https://news.invalid/".into(), identity: "news.invalid".into(), encrypted: true, ..StripState::default() });
    browser.set_channel(channel());
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, WIDTH, HEIGHT, 0);
    let (key, _) = browser.wall().shown().next().unwrap();
    browser.wall_mut().zoom(key, 0);
    browser.draw(&mut canvas, WIDTH, HEIGHT, OPEN);
    browser.frame_version(key, VERSION);
    let (open, rect) = browser.wall().open().expect("the page is open");
    assert_eq!(open, key);
    browser.take_outputs();
    (browser, canvas, key, rect)
}

fn centre(rect: Rect, column: u8, row: u8) -> Point {
    let (width, height) = (rect.width() / 40.0, rect.height() / 25.0);
    Point::new(rect.x0 + (f64::from(column) + 0.5) * width, rect.y0 + (f64::from(row) + 0.5) * height)
}

fn move_to(browser: &mut Browser, point: Point) {
    browser.pointer_moved(point.x, point.y, OPEN);
}

fn points(browser: &mut Browser) -> Vec<Option<LinkCell>> {
    browser.take_outputs().into_iter().filter_map(|output| if let Output::Point(cell) = output { Some(cell) } else { None }).collect()
}

#[test]
fn the_pointer_on_a_link_is_reported_once_per_link_with_its_shape() {
    let (mut browser, _, key, rect) = opened();
    browser.set_links(key, page_links(VERSION));
    browser.take_outputs();
    move_to(&mut browser, centre(rect, 11, 5));
    assert_eq!(points(&mut browser), [Some(LinkCell { key, version: VERSION, column: 11, row: 5 })]);
    assert_eq!(browser.cursor(), Cursor::Hand);
    // The wheel steps here too, and the link's hand comes before its
    // indicator (REQ-6632 item 3).
    assert!(browser.wheel_owner().indicator().is_some(), "{:?}", browser.wheel_owner());
    move_to(&mut browser, centre(rect, 12, 5));
    assert_eq!(points(&mut browser), [], "the same link");
    move_to(&mut browser, centre(rect, 3, 7));
    assert_eq!(points(&mut browser).len(), 1);
    assert_eq!(browser.cursor(), Cursor::External, "a link that leaves");
    move_to(&mut browser, centre(rect, 30, 12));
    assert_eq!(points(&mut browser), [None]);
    // Off the links, the wheel there steps the pages (REQ-6632).
    assert!(matches!(browser.cursor(), Cursor::Wheel(_)), "{:?}", browser.cursor());
}

/// REQ-737 item 3: on the corrected page a link is found where it is drawn,
/// and the press names the same cell, its line along the cells as drawn.
#[test]
fn a_link_is_the_same_on_the_corrected_page() {
    let (mut browser, mut canvas, key, off) = opened();
    browser.set_links(key, page_links(VERSION));
    crate::browser::fixture::set_aspect(&mut browser, true);
    browser.draw(&mut canvas, WIDTH, HEIGHT, OPEN);
    let (_, on) = browser.wall().open().expect("the page is open");
    assert!(on.width() > off.width(), "{on:?} {off:?}");
    browser.take_outputs();
    move_to(&mut browser, centre(on, 11, 5));
    assert_eq!(points(&mut browser), [Some(LinkCell { key, version: VERSION, column: 11, row: 5 })]);
    assert_eq!(browser.cursor(), Cursor::Hand);
    canvas.fills.clear();
    browser.draw(&mut canvas, WIDTH, HEIGHT, OPEN);
    let run = page_links(VERSION).runs[0];
    let expected = links::underline(on, &run, 1.0, 1.0);
    let line = canvas.fills.iter().find(|(rect, colour)| *colour == LINK && (rect.x0 - expected.x0).abs() < 1e-6 && (rect.x1 - expected.x1).abs() < 1e-6);
    assert!(line.is_some(), "under the cells as drawn: {expected:?}");
    browser.pointer_pressed(&mut canvas, false, OPEN);
    assert!(browser.take_outputs().contains(&Output::Cell(CellClick { key, version: VERSION, column: 11, row: 5 })));
}

#[test]
fn a_new_image_under_the_pointer_is_reported_again() {
    // The trusted core keeps a few images' links; the strip must follow
    // the image on screen, which a flashing page renews many times a
    // second.
    let (mut browser, _, key, rect) = opened();
    browser.set_links(key, page_links(VERSION));
    move_to(&mut browser, centre(rect, 11, 5));
    browser.take_outputs();
    browser.frame_version(key, VERSION + 1);
    assert_eq!(points(&mut browser), [None], "the links of the new image have not come yet");
    browser.set_links(key, page_links(VERSION + 1));
    assert_eq!(points(&mut browser), [Some(LinkCell { key, version: VERSION + 1, column: 11, row: 5 })]);
}

#[test]
fn links_are_drawn_only_over_their_own_image() {
    let (mut browser, mut canvas, key, _) = opened();
    let blue = |canvas: &Recorder| canvas.fills.iter().filter(|(_, colour)| *colour == LINK).count();
    browser.set_links(key, page_links(VERSION - 1));
    canvas.fills.clear();
    browser.draw(&mut canvas, WIDTH, HEIGHT, OPEN);
    assert_eq!(blue(&canvas), 0, "links of an older image are not drawn");
    browser.set_links(key, page_links(VERSION));
    canvas.fills.clear();
    browser.draw(&mut canvas, WIDTH, HEIGHT, OPEN);
    assert_eq!(blue(&canvas), 2);
}

#[test]
fn a_click_names_the_image_it_was_made_on() {
    let (mut browser, mut canvas, key, rect) = opened();
    browser.set_links(key, page_links(VERSION));
    move_to(&mut browser, centre(rect, 11, 5));
    browser.pointer_pressed(&mut canvas, false, OPEN);
    let clicks: Vec<CellClick> =
        browser.take_outputs().into_iter().filter_map(|output| if let Output::Cell(click) = output { Some(click) } else { None }).collect();
    assert_eq!(clicks, [CellClick { key, version: VERSION, column: 11, row: 5 }]);
}

#[test]
fn tab_moves_between_links_and_enter_follows_the_focused_one() {
    let (mut browser, _, key, _) = opened();
    browser.set_links(key, page_links(VERSION));
    browser.take_outputs();
    let plain = Modifiers::default();
    let first = Some(LinkCell { key, version: VERSION, column: 10, row: 5 });
    let second = Some(LinkCell { key, version: VERSION, column: 0, row: 7 });
    assert!(browser.key(Key::Tab, plain, OPEN));
    assert_eq!(points(&mut browser), [first]);
    browser.key(Key::Tab, plain, OPEN);
    assert_eq!(points(&mut browser), [second]);
    browser.key(Key::Tab, Modifiers { shift: true, ..plain }, OPEN);
    assert_eq!(points(&mut browser), [first]);
    browser.key(Key::Enter, Modifiers { repeat: true, ..plain }, OPEN);
    assert!(browser.take_outputs().is_empty(), "a key held from before follows nothing");
    browser.key(Key::Enter, plain, OPEN);
    assert_eq!(browser.take_outputs(), [Output::Cell(CellClick { key, version: VERSION, column: 10, row: 5 })]);
    assert!(browser.key(Key::Escape, plain, OPEN));
    assert_eq!(points(&mut browser), [None]);
    assert!(browser.wall().zoomed().is_some(), "Escape left the links, not the page");
}

fn prompt(id: u32) -> Prompt {
    Prompt { id, destination: "https://www.example.invalid/".into(), secure: true }
}

#[test]
fn the_question_waits_half_a_second_and_never_takes_the_focus() {
    let (mut browser, mut canvas, _, _) = opened();
    browser.set_prompt(Some(prompt(3)), OPEN);
    browser.draw(&mut canvas, WIDTH, HEIGHT, OPEN);
    assert!(canvas.texts.iter().any(|(_, text)| text.starts_with("Open https://www.example.invalid/")));
    let go = browser.links.go;
    browser.pointer_moved(f64::midpoint(go.x0, go.x1), f64::midpoint(go.y0, go.y1), OPEN);
    browser.pointer_pressed(&mut canvas, false, OPEN + PROMPT_DELAY_MILLISECONDS - 1);
    assert!(browser.take_outputs().iter().all(|output| !matches!(output, Output::Confirm(_))), "too soon");
    browser.pointer_pressed(&mut canvas, false, OPEN + PROMPT_DELAY_MILLISECONDS);
    assert!(browser.take_outputs().contains(&Output::Confirm(3)));
    // Enter answers only once the focus was moved to a button.
    let later = OPEN + PROMPT_DELAY_MILLISECONDS;
    browser.key(Key::Enter, Modifiers::default(), later);
    assert!(browser.take_outputs().is_empty(), "the question does not take the focus by itself");
    browser.key(Key::Tab, Modifiers::default(), later);
    browser.key(Key::Enter, Modifiers { repeat: true, ..Modifiers::default() }, later);
    assert!(browser.take_outputs().is_empty(), "a key held from before");
    browser.key(Key::Enter, Modifiers::default(), later);
    assert_eq!(browser.take_outputs(), [Output::Confirm(3)]);
    browser.key(Key::Escape, Modifiers::default(), later);
    assert_eq!(browser.take_outputs(), [Output::Cancel(3)]);
}

#[test]
fn the_strip_shows_where_a_link_leads_in_place_of_the_address() {
    let (mut browser, mut canvas, _, _) = opened();
    browser.set_pointing(Some(Pointing { kind: LinkKind::Page, text: "Page 302".into(), complete: "Page 302".into() }));
    canvas.texts.clear();
    browser.draw(&mut canvas, WIDTH, HEIGHT, OPEN);
    let texts: Vec<&String> = canvas.texts.iter().map(|(_, text)| text).collect();
    assert!(texts.iter().any(|text| text.as_str() == "\u{2192} Page 302"));
    assert!(!texts.iter().any(|text| text.contains("news.invalid")), "the address gives way");
}

/// Whether `inner` lies within `outer`.
fn within(inner: Rect, outer: Rect) -> bool {
    inner.x0 >= outer.x0 && inner.x1 <= outer.x1 && inner.y0 >= outer.y0 && inner.y1 <= outer.y1
}

// Requirement 17.6 (REQ-806) as DEC-2496 has it, for requirement 14.5
// (REQ-785): while a link is pointed at, its destination is drawn in the
// pointed ink, never in an ink of the real address, and the channel's
// identity is greyed, so the field cannot be read as being at the link's
// address with the channel's padlock vouching for it.
#[test]
fn a_pointed_destination_is_never_drawn_as_the_channels_own_address() {
    for (encrypted, identity_ink) in [(true, SECURE), (false, INSECURE)] {
        for kind in [LinkKind::Page, LinkKind::Channel, LinkKind::Web] {
            let (mut browser, _, _, _) = opened();
            browser.set_strip(StripState { address: "https://news.invalid/".into(), identity: "news.invalid".into(), encrypted, ..StripState::default() });
            let shown = drawn_at(&mut browser, WIDTH, HEIGHT, OPEN);
            let field = browser.regions.field;
            let in_field = |canvas: &Recorder, colour: Colour| {
                canvas.fills.iter().any(|(rect, ink)| *ink == colour && within(*rect, field))
                    || canvas.texts.iter().zip(&canvas.inks).any(|((rect, _), (_, ink))| *ink == colour && within(*rect, field))
            };
            assert!(in_field(&shown, identity_ink), "the identity is drawn as the channel's while nothing is pointed at");
            browser.set_pointing(Some(Pointing { kind, text: "https://weather.invalid/".into(), complete: ADDRESS.into() }));
            let pointed = drawn_at(&mut browser, WIDTH, HEIGHT, OPEN);
            let destination = pointed.inks.iter().find(|(text, _)| text.ends_with("https://weather.invalid/"));
            assert_eq!(destination.map(|(_, ink)| *ink), Some(POINTED_INK), "{kind:?}");
            for ink in [FIELD_INK, DIM] {
                let texts = pointed.texts.iter().zip(&pointed.inks).filter(|((rect, _), (_, colour))| *colour == ink && within(*rect, field));
                assert!(texts.clone().all(|((_, text), _)| !text.contains("weather.invalid")), "{kind:?}: the destination takes the real address's ink");
            }
            assert!(!in_field(&pointed, FIELD_INK), "{kind:?}: nothing in the field is in the address's ink");
            assert!(!in_field(&pointed, identity_ink), "{kind:?}, encrypted {encrypted}: the identity does not vouch for the destination");
            assert!(in_field(&pointed, DIM), "{kind:?}: the identity is greyed, not hidden");
        }
    }
}

#[test]
fn a_number_the_page_or_channel_links_goes_to_the_trusted_core() {
    let (mut browser, _, key, _) = opened();
    browser.set_links(key, page_links(VERSION));
    browser.set_aliases(7, vec![0x500]);
    browser.take_outputs();
    browser.key(Key::Text("302"), Modifiers::default(), OPEN);
    assert_eq!(browser.take_outputs(), [Output::Typed { number: 0x302, opened: Some((key, VERSION)) }]);
    browser.key(Key::Text("500"), Modifiers::default(), OPEN);
    assert_eq!(browser.take_outputs(), [Output::Typed { number: 0x500, opened: Some((key, VERSION)) }]);
    browser.key(Key::Text("401"), Modifiers::default(), OPEN);
    assert!(!browser.take_outputs().iter().any(|output| matches!(output, Output::Typed { .. })), "an ordinary number chooses its page");
}

#[test]
fn a_page_the_trusted_core_opens_is_zoomed_now_or_when_it_arrives() {
    let (mut browser, _, _, _) = opened();
    let listed = PageKey { channel: 7, page: 0x301 };
    browser.show(listed, OPEN);
    assert_eq!(browser.wall().zoomed(), Some(listed));
    // Page 303 is not listed yet (every third page is missing).
    let missing = PageKey { channel: 7, page: 0x303 };
    browser.show(missing, OPEN);
    assert_eq!(browser.wall().zoomed(), Some(listed));
    browser.add_page(7, 0x303, "Arrived".into(), OPEN);
    assert_eq!(browser.wall().zoomed(), Some(missing));
}

// REQ-300, REQ-313: a page with a hexadecimal digit, which no list holds,
// opens at once when the trusted core shows it, with no row of the list
// chosen; a page of the list chosen afterwards replaces it.
#[test]
fn a_hexadecimal_page_the_trusted_core_opens_is_zoomed_at_once() {
    let (mut browser, _, _, _) = opened();
    let listed = PageKey { channel: 7, page: 0x301 };
    browser.show(listed, OPEN);
    let hexadecimal = PageKey { channel: 7, page: 0x1A0 };
    browser.show(hexadecimal, OPEN);
    assert_eq!(browser.wall().zoomed(), Some(hexadecimal));
    assert_eq!(browser.opened(), Some(hexadecimal));
    assert_eq!(browser.selected, None, "no row of the list stands for it");
    browser.show(listed, OPEN);
    assert_eq!(browser.wall().zoomed(), Some(listed), "Back to a listed page");
    browser.show(PageKey { channel: 7, page: 0x1FF }, OPEN);
    assert_eq!(browser.wall().zoomed(), Some(listed), "a reserved number is no page");
}

fn lits(browser: &mut Browser) -> Vec<Option<Lit>> {
    browser.take_outputs().into_iter().filter_map(|output| if let Output::Lit(lit) = output { Some(lit) } else { None }).collect()
}

/// DOC-1947: while keys do not go to the channel, a link under the pointer takes
/// the hover look and a press its pressed look; a control takes neither,
/// nor the hand, since a click on it would not reach the channel.
#[test]
fn a_link_lights_under_the_pointer_and_a_control_only_while_keys_go() {
    let (mut browser, mut canvas, key, rect) = opened();
    let control = Area { row: 20, column: 1, width: 9, height: 1 };
    browser.set_links(key, PageLinks { controls: vec![control], ..page_links(VERSION) });
    browser.take_outputs();
    move_to(&mut browser, centre(rect, 11, 5));
    let link = Area { row: 5, column: 10, width: 3, height: 1 };
    assert_eq!(lits(&mut browser), [Some(Lit { key, area: link, pressed: false })]);
    browser.pointer_pressed(&mut canvas, false, OPEN);
    assert!(lits(&mut browser).contains(&Some(Lit { key, area: link, pressed: true })));
    browser.pointer_released();
    assert_eq!(lits(&mut browser), [Some(Lit { key, area: link, pressed: false })]);
    move_to(&mut browser, centre(rect, 4, 20));
    assert_eq!(lits(&mut browser), [None], "a control while keys do not go");
    // No hand: the wheel's shape, as it steps the pages there (REQ-6632).
    assert!(matches!(browser.cursor(), Cursor::Wheel(_)), "{:?}", browser.cursor());
}

/// DOC-1947: while keys go to the channel, a control shows the hand and
/// lights, hovered and then pressed while the button is held on it, and
/// a new image with the same links keeps the look rather than putting it
/// out while its links follow.
#[cfg(feature = "interaction")]
#[test]
fn a_control_lights_and_shows_the_hand_while_keys_go() {
    use crate::browser::typing::TypingView;
    let (mut browser, mut canvas, key, rect) = opened();
    let control = Area { row: 20, column: 1, width: 9, height: 2 };
    browser.set_links(key, PageLinks { controls: vec![control], ..page_links(VERSION) });
    let typing = TypingView {
        channel: key.channel,
        page: key.page,
        on: true,
        secure: false,
        refused: false,
        cursor: None,
        round_trip_us: None,
        wheel: false,
        asks: false,
        keys: true,
    };
    browser.set_typing(typing, OPEN);
    browser.take_outputs();
    move_to(&mut browser, centre(rect, 9, 21));
    assert_eq!(lits(&mut browser), [Some(Lit { key, area: control, pressed: false })], "the second row of the rectangle");
    assert_eq!(browser.cursor(), Cursor::Hand);
    browser.pointer_pressed(&mut canvas, false, OPEN);
    assert!(lits(&mut browser).contains(&Some(Lit { key, area: control, pressed: true })));
    // The look's own image arrives, its links after it.
    browser.frame_version(key, VERSION + 1);
    move_to(&mut browser, centre(rect, 2, 20));
    assert_eq!(lits(&mut browser), [], "still pressed, on the same control");
    browser.pointer_released();
    assert_eq!(lits(&mut browser), [Some(Lit { key, area: control, pressed: false })]);
    browser.set_links(key, PageLinks { controls: vec![control], ..page_links(VERSION + 1) });
    move_to(&mut browser, centre(rect, 11, 5));
    let link = Area { row: 5, column: 10, width: 3, height: 1 };
    assert_eq!(lits(&mut browser), [Some(Lit { key, area: link, pressed: false })], "a link is the browser's while keys go (decision 122)");
    assert_eq!(browser.cursor(), Cursor::Hand);
}

/// REQ-1370, DEC-2385: while keys go to the channel, a contact on a control
/// gives it the pressed look, never a hover look, and the look ends as the
/// contact lifts, is cancelled or leaves the control; a second contact on
/// another control waits for the first, a page having one look at a time.
/// On the code before, a finger on a control asked for no look at all.
#[cfg(feature = "interaction")]
#[test]
fn a_contact_on_a_control_gives_it_the_pressed_look() {
    use crate::browser::typing::TypingView;
    use crate::input::TouchPhase;
    let (mut browser, _, key, rect) = opened();
    let first = Area { row: 20, column: 1, width: 9, height: 1 };
    let second = Area { row: 22, column: 1, width: 9, height: 1 };
    browser.set_links(key, PageLinks { controls: vec![first, second], ..page_links(VERSION) });
    let typing = TypingView {
        channel: key.channel,
        page: key.page,
        on: true,
        secure: false,
        refused: false,
        cursor: None,
        round_trip_us: None,
        wheel: false,
        asks: false,
        keys: true,
    };
    browser.set_typing(typing, OPEN);
    browser.take_outputs();
    let on_first = centre(rect, 3, 20);
    let on_second = centre(rect, 3, 22);
    assert!(browser.touch(TouchPhase::Began, 1, on_first.x, on_first.y));
    assert_eq!(lits(&mut browser), [Some(Lit { key, area: first, pressed: true })], "pressed, with no hover look first");
    assert!(browser.touch(TouchPhase::Began, 2, on_second.x, on_second.y));
    assert_eq!(lits(&mut browser), [], "the first contact keeps the look");
    let off = centre(rect, 20, 10);
    assert!(browser.touch(TouchPhase::Moved, 1, off.x, off.y));
    assert_eq!(lits(&mut browser), [None], "leaving the control ends it");
    assert!(browser.touch(TouchPhase::Ended, 1, off.x, off.y));
    assert!(browser.touch(TouchPhase::Moved, 2, on_second.x + 1.0, on_second.y));
    assert_eq!(lits(&mut browser), [Some(Lit { key, area: second, pressed: true })], "then the other contact's control");
    assert!(browser.touch(TouchPhase::Cancelled, 2, on_second.x, on_second.y));
    assert_eq!(lits(&mut browser), [None], "a cancelled contact ends it");
}

/// DOC-1940 (decision E.129): while keys go to the channel it is
/// told as the pointer enters and leaves each control, the leave before the
/// enter from one to the next, with the control's first cell.
#[cfg(feature = "interaction")]
#[test]
fn the_channel_is_told_as_the_pointer_enters_and_leaves_controls() {
    use crate::browser::typing::TypingView;
    use crate::input::Intent;
    let (mut browser, _, key, rect) = opened();
    let first = Area { row: 20, column: 1, width: 9, height: 1 };
    let second = Area { row: 20, column: 10, width: 9, height: 1 };
    browser.set_links(key, PageLinks { controls: vec![first, second], ..page_links(VERSION) });
    let typing = TypingView {
        channel: key.channel,
        page: key.page,
        on: true,
        secure: false,
        refused: false,
        cursor: None,
        round_trip_us: None,
        wheel: false,
        asks: false,
        keys: true,
    };
    browser.set_typing(typing, OPEN);
    browser.take_outputs();
    let hovers = |browser: &mut Browser| -> Vec<Intent> {
        browser
            .take_outputs()
            .into_iter()
            .filter_map(|output| match output {
                Output::Terminal { intent: intent @ Intent::Hover { .. }, .. } => Some(intent),
                _ => None,
            })
            .collect()
    };
    move_to(&mut browser, centre(rect, 3, 20));
    assert_eq!(hovers(&mut browser), [Intent::Hover { leave: false, column: 1, row: 20 }]);
    move_to(&mut browser, centre(rect, 5, 20));
    assert_eq!(hovers(&mut browser), [], "within the same control");
    move_to(&mut browser, centre(rect, 12, 20));
    assert_eq!(hovers(&mut browser), [Intent::Hover { leave: true, column: 1, row: 20 }, Intent::Hover { leave: false, column: 10, row: 20 }]);
    move_to(&mut browser, centre(rect, 30, 12));
    assert_eq!(hovers(&mut browser), [Intent::Hover { leave: true, column: 10, row: 20 }]);
}

/// A page's link under a still pointer, with what the trusted core said of
/// it: `complete` is its popover's text.
fn resting_on_a_link(complete: &str) -> (Browser, Recorder, Rect) {
    let (mut browser, canvas, key, rect) = opened();
    browser.set_links(key, page_links(VERSION));
    browser.pointer_moved(centre(rect, 11, 5).x, centre(rect, 11, 5).y, OPEN);
    browser.set_pointing(Some(Pointing { kind: LinkKind::Channel, text: "the strip's words".into(), complete: complete.into() }));
    (browser, canvas, rect)
}

fn drawn_at(browser: &mut Browser, width: f64, height: f64, now: u64) -> Recorder {
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, width, height, now);
    canvas
}

/// The lines of a popover, last on the canvas, from the one beginning
/// `first_line_begins`.
fn popover_lines(canvas: &Recorder, first_line_begins: &str) -> Vec<String> {
    let at = canvas.texts.iter().rposition(|(_, text)| text.starts_with(first_line_begins));
    at.map(|at| canvas.texts[at..].iter().map(|(_, text)| text.clone()).collect()).unwrap_or_default()
}

const ADDRESS: &str = "https://weather.invalid/teletext/#302";

/// The page is drawn elsewhere: the pointer goes back to its link, at rest.
fn point_again(browser: &mut Browser, width: f64, height: f64) {
    drawn_at(browser, width, height, OPEN);
    let (_, rect) = browser.wall().open().expect("the page is open");
    let on_link = centre(rect, 11, 5);
    browser.pointer_moved(on_link.x, on_link.y, OPEN);
    drawn_at(browser, width, height, OPEN);
}

// REQ-1660 items 1 and 2: after the half second, over everything, in the
// interface's own text.
#[test]
fn resting_on_a_link_shows_its_complete_address_after_half_a_second() {
    let (mut browser, _, _) = resting_on_a_link(ADDRESS);
    assert!(drawn_at(&mut browser, WIDTH, HEIGHT, OPEN).texts.iter().all(|(_, text)| text != ADDRESS), "not at once");
    let rest = OPEN + 500;
    assert!(!browser.settle(rest - 1), "not before the rest");
    assert!(browser.settle(rest), "at the half second");
    let canvas = drawn_at(&mut browser, WIDTH, HEIGHT, rest);
    assert_eq!(canvas.texts.last().map(|(_, text)| text.as_str()), Some(ADDRESS), "drawn last, over everything");
}

// REQ-1660 item 5: a press puts it away until the pointer leaves the link.
#[test]
fn a_press_puts_the_popover_away() {
    let (mut browser, mut canvas, rect) = resting_on_a_link(ADDRESS);
    drawn_at(&mut browser, WIDTH, HEIGHT, OPEN);
    browser.settle(OPEN + 500);
    browser.pointer_pressed(&mut canvas, false, OPEN + 600);
    browser.settle(OPEN + 2_000);
    assert!(drawn_at(&mut browser, WIDTH, HEIGHT, OPEN + 2_000).texts.iter().all(|(_, text)| text != ADDRESS));
    let away = centre(rect, 30, 12);
    browser.pointer_moved(away.x, away.y, OPEN + 2_100);
    browser.set_pointing(None);
    drawn_at(&mut browser, WIDTH, HEIGHT, OPEN + 2_100);
    let back = centre(rect, 11, 5);
    browser.pointer_moved(back.x, back.y, OPEN + 2_200);
    browser.set_pointing(Some(Pointing { kind: LinkKind::Channel, text: String::new(), complete: ADDRESS.into() }));
    drawn_at(&mut browser, WIDTH, HEIGHT, OPEN + 2_200);
    browser.settle(OPEN + 2_700);
    assert!(drawn_at(&mut browser, WIDTH, HEIGHT, OPEN + 2_700).texts.iter().any(|(_, text)| text == ADDRESS), "again, on coming back");
}

// REQ-1660 item 5: leaving the link puts it away.
#[test]
fn leaving_the_link_puts_the_popover_away() {
    let (mut browser, _, rect) = resting_on_a_link(ADDRESS);
    drawn_at(&mut browser, WIDTH, HEIGHT, OPEN);
    browser.settle(OPEN + 500);
    assert!(drawn_at(&mut browser, WIDTH, HEIGHT, OPEN + 500).texts.iter().any(|(_, text)| text == ADDRESS));
    let away = centre(rect, 30, 12);
    browser.pointer_moved(away.x, away.y, OPEN + 600);
    browser.set_pointing(None);
    assert!(drawn_at(&mut browser, WIDTH, HEIGHT, OPEN + 600).texts.iter().all(|(_, text)| text != ADDRESS));
}

// REQ-1660 item 5: a link that changes under the pointer takes it away.
#[test]
fn a_link_that_changes_takes_the_popover_away() {
    let (mut browser, _, _) = resting_on_a_link(ADDRESS);
    drawn_at(&mut browser, WIDTH, HEIGHT, OPEN);
    browser.settle(OPEN + 500);
    assert!(drawn_at(&mut browser, WIDTH, HEIGHT, OPEN + 500).texts.iter().any(|(_, text)| text == ADDRESS));
    browser.set_pointing(Some(Pointing { kind: LinkKind::Channel, text: String::new(), complete: "https://other.invalid/".into() }));
    let canvas = drawn_at(&mut browser, WIDTH, HEIGHT, OPEN + 600);
    assert!(canvas.texts.iter().all(|(_, text)| text != ADDRESS && text != "https://other.invalid/"), "the old one gone, the new one after its own rest");
}

// REQ-1660 items 3 and 6: the longest address is whole, wrapped, inside the
// window, at a desktop window's size.
#[test]
fn the_longest_address_is_shown_whole() {
    // A window tall enough for all of it below the strip, which the
    // popover never covers (REQ-785); in a shorter one the wheel brings the
    // rest, as the next test shows.
    const TALL_ENOUGH: f64 = 1200.0;
    let start = "https://weather.invalid/";
    let address = format!("{start}{}", "a".repeat(crate::browser::MAX_ADDRESS - start.len()));
    let (mut browser, _, _) = resting_on_a_link(&address);
    point_again(&mut browser, WIDTH, TALL_ENOUGH);
    browser.settle(OPEN + 500);
    let canvas = drawn_at(&mut browser, WIDTH, TALL_ENOUGH, OPEN + 500);
    let lines = popover_lines(&canvas, start);
    assert!(lines.len() > 1, "wrapped");
    assert_eq!(lines.concat(), address, "every character");
}

// REQ-1660 item 6: in a window too small for it, it shows from the start
// and the wheel brings the rest, to its last character.
#[test]
fn the_wheel_scrolls_a_popover_taller_than_the_window() {
    const TOO_SMALL: f64 = 200.0;
    let start = "https://weather.invalid/";
    let address = format!("{start}{}z", "a".repeat(crate::browser::MAX_ADDRESS - start.len() - 1));
    let (mut browser, _, _) = resting_on_a_link(&address);
    browser.overview.hidden = true;
    point_again(&mut browser, WIDTH, TOO_SMALL);
    browser.settle(OPEN + 500);
    let canvas = drawn_at(&mut browser, WIDTH, TOO_SMALL, OPEN + 500);
    assert!(canvas.texts.iter().any(|(_, text)| text.starts_with(start)), "from the start");
    assert!(canvas.texts.iter().all(|(_, text)| !text.ends_with('z')), "the rest is not drawn yet");
    assert!(browser.scroll_by(100_000.0, OPEN + 600), "the wheel takes it");
    let canvas = drawn_at(&mut browser, WIDTH, TOO_SMALL, OPEN + 600);
    assert!(canvas.texts.iter().any(|(_, text)| text.ends_with('z')), "to its last character");
    assert!(browser.wall().zoomed().is_some(), "the page stayed");
}

// REQ-1660 item 2: in full screen, the only place left that says where a
// link leads.
#[test]
fn the_popover_shows_in_full_screen() {
    let (mut browser, _, _) = resting_on_a_link(ADDRESS);
    assert!(browser.toggle_full_screen(OPEN));
    point_again(&mut browser, WIDTH, HEIGHT);
    browser.settle(OPEN + 500);
    assert!(drawn_at(&mut browser, WIDTH, HEIGHT, OPEN + 500).texts.iter().any(|(_, text)| text == ADDRESS));
}

// REQ-785, the spoofing review of 3 November 2026: a link's popover holds
// an address the channel chose, so however long, it never covers the
// trusted strip, at the smallest window the interface allows
// (`MINIMUM_WIDTH` and `MINIMUM_HEIGHT` in `native/interface/src/window.rs`)
// with the bookmarks bar hidden and shown. On the code before, an address
// of `MAX_ADDRESS` octets put the box above the pointer, clamped only to
// the window's top, over the address field and the padlock.
#[test]
fn a_links_popover_never_covers_the_strip() {
    const SMALLEST_WIDTH: f64 = 1000.0;
    const SMALLEST_HEIGHT: f64 = 640.0;
    let start = "https://weather.invalid/";
    let address = format!("{start}{}", "a".repeat(crate::browser::MAX_ADDRESS - start.len()));
    for bar in [false, true] {
        let (mut browser, _, _) = resting_on_a_link(&address);
        browser.set_bar(crate::library::BarView { shown: bar, ..crate::library::BarView::default() });
        point_again(&mut browser, SMALLEST_WIDTH, SMALLEST_HEIGHT);
        browser.settle(OPEN + 500);
        let canvas = drawn_at(&mut browser, SMALLEST_WIDTH, SMALLEST_HEIGHT, OPEN + 500);
        let strip_end = browser.strip_end(OPEN + 500);
        assert_eq!(
            strip_end,
            crate::browser::window::BODY_TOP - crate::browser::window::MARGIN + if bar { crate::browser::bookmarks_bar::BAR_HEIGHT } else { 0.0 }
        );
        let lines = popover_lines(&canvas, start);
        assert!(!lines.is_empty(), "the popover is drawn");
        let first = canvas.texts.iter().rposition(|(_, text)| text.starts_with(start)).expect("its first line");
        for (rect, text) in &canvas.texts[first..] {
            assert!(rect.y0 >= strip_end, "bar {bar}: the line {text:.20} at {} is above the strip's end {strip_end}", rect.y0);
        }
        // The box and its four edges are the last five fills.
        for (rect, _) in canvas.fills.iter().rev().take(5) {
            assert!(rect.y0 >= strip_end, "bar {bar}: the box reaches {} above the strip's end {strip_end}", rect.y0);
        }
    }
}

/// A coloured key's prompt on row 24 is given no look under the pointer:
/// it is known by its key's colour, and drawn in a look's colours the
/// decoder no longer finds it shown (the engine's `Grid::prompts_shown`),
/// so its link went as its look came and came back as it went. The strip
/// still shows where it leads, and the pointer is the hand.
#[test]
fn a_prompt_takes_no_look_and_keeps_its_link() {
    let (mut browser, _canvas, key, rect) = opened();
    let prompt = LinkRun { row: 24, column: 11, length: 4, double: false, light: false, kind: LinkKind::Page };
    let mut links = page_links(VERSION);
    links.runs.push(prompt);
    browser.set_links(key, links);
    browser.take_outputs();
    move_to(&mut browser, centre(rect, 12, 24));
    let outputs = browser.take_outputs();
    assert!(outputs.iter().all(|output| !matches!(output, Output::Lit(Some(_)))), "no look is asked for: {outputs:?}");
    assert!(outputs.iter().any(|output| matches!(output, Output::Point(Some(cell)) if (cell.column, cell.row) == (12, 24))), "its destination is: {outputs:?}");
    assert_eq!(browser.cursor(), Cursor::Hand);
}

/// The first page open and drawn as a ReGIS picture with five targets,
/// three links and two plain drawings, as the trusted core sends them in
/// reading order; the picture's rectangle.
fn picture_with_targets() -> (Browser, PageKey, Rect, Vec<PictureTarget>) {
    let (mut browser, mut canvas, key, _) = opened();
    browser.set_regis(key, 0, 1, crate::canvas::PictureLanguage::Regis);
    browser.draw(&mut canvas, WIDTH, HEIGHT, OPEN);
    let target = |number: u16, x: u16, y: u16, link: bool| PictureTarget { number, x, y, width: 40, height: 20, link };
    let targets = vec![target(4, 100, 10, true), target(2, 500, 10, false), target(9, 20, 200, true), target(1, 300, 200, false), target(3, 700, 400, true)];
    browser.set_picture_targets(key, targets.clone());
    let (_, language, picture) = browser.open_picture().unwrap();
    assert_eq!(language, crate::canvas::PictureLanguage::Regis);
    browser.take_outputs();
    (browser, key, picture, targets)
}

fn picture_focus(outputs: &[Output]) -> Vec<u16> {
    outputs.iter().filter_map(|output| if let Output::PictureFocus { target, .. } = output { Some(*target) } else { None }).collect()
}

/// Renderer parity PAR-30: Tab steps through a picture's links and
/// detectable drawings in the order the trusted core gave, each once, then
/// round again; Shift-Tab goes back; the trusted core is told each.
#[test]
fn tab_steps_through_a_pictures_targets_in_reading_order() {
    let (mut browser, _, _, targets) = picture_with_targets();
    let mut told = Vec::new();
    for _ in 0..=targets.len() {
        browser.key(Key::Tab, Modifiers::default(), OPEN);
        told.extend(picture_focus(&browser.take_outputs()));
    }
    assert_eq!(told, [4, 2, 9, 1, 3, 4]);
    browser.key(Key::Tab, Modifiers { shift: true, ..Modifiers::default() }, OPEN);
    assert_eq!(picture_focus(&browser.take_outputs()), [3]);
    browser.key(Key::Escape, Modifiers::default(), OPEN);
    assert_eq!(picture_focus(&browser.take_outputs()), [0], "the focus left the picture");
}

/// PAR-30: Enter on a focused link asks the trusted core to follow it,
/// which holds the dwell time; Space on a link does nothing.
#[test]
fn enter_follows_a_focused_picture_link() {
    let (mut browser, key, _, _) = picture_with_targets();
    browser.key(Key::Tab, Modifiers::default(), OPEN);
    browser.take_outputs();
    browser.key(Key::Text(" "), Modifiers::default(), OPEN);
    assert!(!browser.take_outputs().iter().any(|output| matches!(output, Output::PictureFollow { .. } | Output::RegisPointer(_))), "Space on a link");
    browser.key(Key::Enter, Modifiers::default(), OPEN);
    assert_eq!(browser.take_outputs(), [Output::PictureFollow { key, target: 4 }]);
}

/// PAR-30, RULE-12: Space on a focused drawing that is not a link is a
/// press and a release of the main button at the centre of its rectangle,
/// as a pointer's there: the trusted core told that pixel first, then the
/// page's channel the press, for its rule table, with no modifier.
#[cfg(feature = "interaction")]
#[test]
fn space_on_a_plain_drawing_presses_its_centre_for_the_rule_table() {
    use crate::browser::typing::TypingView;
    use neoteletext_input::event::MouseAction;
    let (mut browser, key, _, _) = picture_with_targets();
    browser.set_typing(
        TypingView {
            channel: key.channel,
            page: key.page,
            on: true,
            secure: false,
            refused: false,
            cursor: None,
            round_trip_us: None,
            wheel: false,
            asks: false,
            keys: true,
        },
        0,
    );
    browser.key(Key::Tab, Modifiers::default(), OPEN);
    browser.key(Key::Tab, Modifiers::default(), OPEN);
    browser.take_outputs();
    browser.key(Key::Text(" "), Modifiers::default(), OPEN);
    let outputs = browser.take_outputs();
    let said: Vec<String> = outputs
        .iter()
        .filter_map(|output| match output {
            Output::RegisPointer(pointer) => Some(format!("pointer {:?} {}", pointer.at, pointer.pressed)),
            Output::Terminal { intent: crate::input::Intent::Mouse { action, button: 0, .. }, .. } if *action != MouseAction::Move => {
                Some(format!("{action:?}"))
            }
            _ => None,
        })
        .collect();
    // Drawing 2: 40 by 20 at (500, 10), its centre (520, 20).
    assert_eq!(said[..4], ["pointer Some((520, 20)) true", "Press", "pointer Some((520, 20)) false", "Release"], "{said:?}");
}

/// PAR-30: a line two picture pixels high, in the link colour, beneath
/// each linked target's rectangle and no other; the ring around the
/// focused target.
#[test]
fn a_line_is_drawn_beneath_linked_targets_only() {
    let (mut browser, _, picture, targets) = picture_with_targets();
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, WIDTH, HEIGHT, OPEN);
    let (across, down) = (picture.width() / f64::from(crate::canvas::PICTURE_WIDTH), picture.height() / f64::from(crate::canvas::PICTURE_HEIGHT));
    let beneath = |target: &PictureTarget| {
        let bottom = picture.y0 + f64::from(target.y + target.height) * down;
        let left = picture.x0 + f64::from(target.x) * across;
        Rect::new(left, bottom, left + f64::from(target.width) * across, bottom + 2.0 * down)
    };
    let drawn = |rect: Rect| {
        canvas
            .fills
            .iter()
            .any(|(fill, colour)| *colour == LINK && (fill.x0 - rect.x0).abs() < 1e-6 && (fill.y0 - rect.y0).abs() < 1e-6 && (fill.y1 - rect.y1).abs() < 1e-6)
    };
    for target in &targets {
        assert_eq!(drawn(beneath(target)), target.link, "{target:?}");
    }
    browser.key(Key::Tab, Modifiers::default(), OPEN);
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, WIDTH, HEIGHT, OPEN);
    let top = picture.y0 + 10.0 * down - FOCUS_RING;
    assert!(canvas.fills.iter().any(|(fill, colour)| *colour == LINK && (fill.y0 - top).abs() < 1e-6), "the ring above the focused target");
}
