use super::*;
use alloc::vec::Vec;

use neoteletext_input::event::{Action, CONTROL, KeyCode, MouseAction, Point};

use crate::browser::{Browser, Frame, Output};
use crate::canvas::PageKey;
use crate::channel::{Channel, PageInfo, Status};
use crate::geometry::Rect;
use crate::input::Intent;
use crate::test_canvas::Recorder;

mod keyboard;

const KEY: PageKey = PageKey { channel: 4, page: 0x100 };

fn browser() -> Browser {
    let mut browser = Browser::new(Frame { left_inset: 0.0, window_buttons: false });
    let mut channel = Channel::empty();
    channel.channel = KEY.channel;
    channel.pages[0] = Some(PageInfo { title: "Terminal".into(), status: Status::Loaded, subpages: 0 });
    browser.set_channel(channel);
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 0);
    browser.wall.zoom(KEY, 0);
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 10_000);
    browser.take_outputs();
    // REQ-7037: the page's table, once the core says keys go ([`typing`]),
    // asks for every key and for text.
    browser.set_asked_keys(AskedKeys::everything());
    browser
}

fn typing(cursor: Option<CursorView>) -> TypingView {
    TypingView { channel: KEY.channel, page: KEY.page, on: true, secure: false, refused: false, cursor, round_trip_us: None, wheel: false, keys: true }
}

fn intents(outputs: &[Output]) -> Vec<Intent> {
    outputs.iter().filter_map(|output| if let Output::Terminal { intent, .. } = output { Some(intent.clone()) } else { None }).collect()
}

fn press(browser: &mut Browser, character: char, mods: u8) {
    let mut text = [0_u8; 4];
    let text = character.encode_utf8(&mut text);
    browser.terminal_key(Action::Press, KeyCode::Character(character), mods, Some(text), None);
}

fn pointer_at(browser: &mut Browser, column: f64, row: f64) {
    let (_, page) = browser.wall.open().unwrap();
    let x = page.x0 + page.width() * (column / 40.0);
    let y = page.y0 + page.height() * (row / 25.0);
    browser.pointer_moved(x, y, 10_000);
}

/// REQ-INT-130, REQ-INT-132: intents only while the core says so.
/// REQ-3937 item 1 (DEC-6389): a row clicked chooses its page and leaves
/// the keys with a channel that takes them: no list has them, none shows
/// its ring, and the page needs no click before it is typed into.
#[test]
fn a_row_clicked_leaves_the_keys_with_a_channel_that_takes_them() {
    let mut browser = browser();
    browser.set_typing(typing(None), 0);
    assert_eq!(browser.typing_target(), Some(KEY));
    let row = browser.regions.rows[0].0;
    crate::browser::fixture::press_at(&mut browser, &mut Recorder::new(), row);
    assert_eq!(browser.typing_target(), Some(KEY), "the page shown has the keys");
    assert_eq!(browser.list_with_keys(), None, "and no list does");
    assert!(!browser.keys_elsewhere());
    let list = browser.regions.list;
    crate::browser::fixture::press_at(&mut browser, &mut Recorder::new(), Rect::new(list.x0, list.y1 - 2.0, list.x1, list.y1));
    assert_eq!(browser.typing_target(), Some(KEY), "nor after a click on the list's empty part");
}

/// REQ-3937 items 2 and 3: on a channel that takes no input a clicked
/// list has the keys; when the trusted core then says the channel takes
/// input, the page has them from then, with no click.
#[test]
fn a_channel_that_starts_taking_input_takes_the_keys_from_a_list() {
    use crate::browser::list_focus::ListFocus;
    let mut browser = browser();
    let row = browser.regions.rows[0].0;
    crate::browser::fixture::press_at(&mut browser, &mut Recorder::new(), row);
    assert_eq!(browser.list_with_keys(), Some(ListFocus::Pages), "no input: the list has the keys");
    assert!(browser.keys_elsewhere());
    browser.set_typing(TypingView { on: false, ..typing(None) }, 0);
    assert_eq!(browser.list_with_keys(), Some(ListFocus::Pages), "and keeps them while typing is off");
    browser.set_typing(typing(None), 0);
    assert_eq!(browser.list_with_keys(), None);
    assert_eq!(browser.typing_target(), Some(KEY), "the page has the keys without a click");
    assert!(!browser.keys_elsewhere());
}

/// DEC-8059: over the picture of a page with sub-pages whose channel takes
/// input the wheel is not the browser's to step them; it is the page's
/// where the page claims it, and nobody's otherwise. On the code before
/// DEC-8059 the browser stepped the sub-pages there (DEC-6447).
#[test]
fn the_wheel_over_a_page_with_sub_pages_is_the_pages_only_where_it_claims_it() {
    let mut browser = browser();
    browser.set_typing(typing(None), 0);
    let row = browser.regions.rows[0].0;
    crate::browser::fixture::press_at(&mut browser, &mut Recorder::new(), row);
    browser.set_subpage_count(KEY.channel, KEY.page, 3);
    let (_, page) = browser.wall.open().expect("the page is open");
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 10_000);
    browser.pointer_moved(f64::midpoint(page.x0, page.x1), f64::midpoint(page.y0, page.y1), 10_000);
    // The move itself goes to the page, which takes the mouse.
    browser.take_outputs();
    assert_eq!(browser.terminal_wheel(0.0, 1.0), Some(false), "nobody's: not the browser's to step");
    assert!(intents(&browser.take_outputs()).is_empty(), "and not sent");
    browser.set_typing(TypingView { wheel: true, ..typing(None) }, 10_000);
    browser.take_outputs();
    assert_eq!(browser.terminal_wheel(0.0, 1.0), Some(false), "the channel's: it claims the wheel");
    assert!(matches!(intents(&browser.take_outputs()).as_slice(), [Intent::Wheel { .. }]));
}

/// REQ-6640 items 6 and 9: while the filmstrip is open over a page whose
/// channel takes the mouse, the wheel, the keys and Escape are the
/// strip's, so the wheel slides the filmstrip and Escape closes it. Before,
/// the wheel went to the channel beneath and the filmstrip did not move.
#[test]
fn the_open_filmstrip_takes_the_wheel_and_keys_from_the_page() {
    let mut browser = browser();
    browser.set_typing(typing(None), 0);
    let row = browser.regions.rows[0].0;
    crate::browser::fixture::press_at(&mut browser, &mut Recorder::new(), row);
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 10_000);
    browser.take_outputs();
    let tabs = browser.tab_strip.tabs_area;
    browser.pointer_moved(tabs.x0 + 5.0, 20.0, 10_000);
    assert!(browser.settle(10_300) && browser.filmstrip_open());
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 11_000);
    browser.pointer_moved(400.0, 200.0, 11_000);
    assert_eq!(browser.typing_target(), None, "the keys are the strip's");
    assert_eq!(browser.terminal_wheel(0.0, 1.0), None, "the wheel is the browser's");
}

/// REQ-3937 item 4: a click on a list changes nothing for the mouse: the
/// wheel where a rule claims it, a move and another button over the page
/// still go to its channel, or the wheel would turn the page.
#[test]
fn a_clicked_list_leaves_the_mouse_with_the_page() {
    let mut browser = browser();
    browser.set_typing(TypingView { wheel: true, ..typing(None) }, 0);
    let row = browser.regions.rows[0].0;
    crate::browser::fixture::press_at(&mut browser, &mut Recorder::new(), row);
    let (_, page) = browser.wall.open().expect("the page is open");
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 10_000);
    browser.take_outputs();
    browser.pointer_moved(f64::midpoint(page.x0, page.x1), f64::midpoint(page.y0, page.y1), 10_000);
    assert_eq!(browser.terminal_wheel(0.0, 1.0), Some(false), "the wheel is the channel's");
    let sent = intents(&browser.take_outputs());
    assert!(sent.iter().any(|intent| matches!(intent, Intent::Wheel { .. })), "{sent:?}");
    assert!(sent.iter().any(|intent| matches!(intent, Intent::Mouse { .. })), "the move too: {sent:?}");
}

#[test]
fn keys_go_only_while_the_core_says_so() {
    let mut browser = browser();
    press(&mut browser, 'a', 0);
    assert_eq!(intents(&browser.take_outputs()), [] as [Intent; 0], "the core has not said");
    browser.set_typing(typing(None), 0);
    assert_eq!(browser.typing_target(), Some(KEY));
    press(&mut browser, 'a', 0);
    browser.terminal_key(Action::Release, KeyCode::Character('a'), 0, None, None);
    let sent = intents(&browser.take_outputs());
    assert_eq!(sent.len(), 2);
    assert!(matches!(&sent[0], Intent::Key { action: Action::Press, key: KeyCode::Character('a'), text: Some(text), .. } if text == "a"));
    assert!(matches!(&sent[1], Intent::Key { action: Action::Release, .. }));
    browser.set_typing(TypingView { on: false, ..typing(None) }, 0);
    press(&mut browser, 'b', 0);
    assert_eq!(intents(&browser.take_outputs()), [] as [Intent; 0], "typing is off");
}

/// A panel, popover or list of the strip, while open, takes the keys:
/// none go to the page's channel. Before, Return in the star's popover
/// went to a channel that takes keys, and the popover never closed.
#[test]
fn the_strips_panels_take_the_keys_from_the_channel() {
    let mut browser = browser();
    browser.set_typing(typing(None), 0);
    assert_eq!(browser.typing_target(), Some(KEY));
    browser.set_star(crate::library::StarView { open: true, ..crate::library::StarView::default() });
    assert_eq!(browser.typing_target(), None, "the star's popover");
    browser.set_star(crate::library::StarView::default());
    browser.toggle_history();
    assert_eq!(browser.typing_target(), None, "the history panel");
    browser.toggle_history();
    browser.toggle_menu();
    assert_eq!(browser.typing_target(), None, "the menu");
    browser.toggle_menu();
    assert_eq!(browser.typing_target(), Some(KEY));
}

/// REQ-INT-115, REQ-INT-136 (decision E.125): a plain click on a page
/// that takes input, off its links, is the host's, with no request; with
/// the browser's modifier it is the browser's.
#[test]
fn a_click_is_the_hosts_unless_the_modifier_is_held() {
    let mut browser = browser();
    let mut canvas = Recorder::new();
    browser.set_typing(typing(None), 0);
    pointer_at(&mut browser, 10.5, 5.5);
    assert!(matches!(intents(&browser.take_outputs()).as_slice(), [Intent::Mouse { action: MouseAction::Move, button: 0, .. }]), "a move, no button held");
    browser.pointer_pressed(&mut canvas, false, 10_000);
    browser.pointer_released();
    let outputs = browser.take_outputs();
    let sent = intents(&outputs);
    assert!(
        matches!(
            sent.as_slice(),
            [
                Intent::Mouse { action: MouseAction::Press, button: 0, at: Point { column: 10, row: 5, pixels: Some(_), .. } },
                Intent::Mouse { action: MouseAction::Release, button: 0, .. },
            ]
        ),
        "{sent:?}"
    );
    assert!(!outputs.iter().any(|output| matches!(output, Output::Cell(_))));
    browser.set_browser_modifier(true);
    browser.pointer_pressed(&mut canvas, false, 11_000);
    let outputs = browser.take_outputs();
    assert!(outputs.iter().any(|output| matches!(output, Output::Cell(_))), "the modifier keeps a link's click");
    assert_eq!(intents(&outputs), [] as [Intent; 0]);
}

/// REQ-RCH-005: the middle, right, back and forward buttons go over the
/// page, pressed and released, as the main button does, and every one of
/// the mouse's events carries the modifiers held; a release whose press
/// did not go does not go, and with the browser's modifier no button goes.
/// Before, only the main button went, and the modifiers were always 0.
#[test]
fn every_button_and_modifier_goes_over_the_page() {
    use crate::input::mouse_button::{BACK, FORWARD, LEFT, MIDDLE, RIGHT};
    use neoteletext_input::event::{ALT, SHIFT};
    let mut browser = browser();
    let mut canvas = Recorder::new();
    // A `wheel` rule claims the wheel here (RULE-51 item 4, DEC-8059).
    browser.set_typing(TypingView { wheel: true, ..typing(None) }, 0);
    pointer_at(&mut browser, 10.5, 5.5);
    browser.take_outputs();
    browser.set_mouse_modifiers(SHIFT | CONTROL);
    browser.pointer_pressed(&mut canvas, false, 10_000);
    browser.pointer_released();
    assert!(browser.middle_pressed(), "the middle button");
    assert!(browser.other_button_released(MIDDLE));
    assert!(browser.secondary_pressed(), "the right button");
    assert!(browser.other_button_released(RIGHT));
    for button in [BACK, FORWARD] {
        assert!(browser.other_button_pressed(button), "button {button}");
        assert!(browser.other_button_released(button), "button {button}");
    }
    let sent = intents(&browser.take_outputs());
    let mut buttons = Vec::new();
    for intent in &sent {
        let Intent::Mouse { action, button, at } = intent else { panic!("only the buttons: {sent:?}") };
        assert_eq!(at.mods, SHIFT | CONTROL, "the modifiers held: {intent:?}");
        assert_eq!((at.column, at.row), (10, 5));
        buttons.push((*action, *button));
    }
    let expected: Vec<(MouseAction, u8)> =
        [LEFT, MIDDLE, RIGHT, BACK, FORWARD].into_iter().flat_map(|button| [(MouseAction::Press, button), (MouseAction::Release, button)]).collect();
    assert_eq!(buttons, expected);
    assert!(!browser.other_button_released(BACK), "no press went");
    browser.set_mouse_modifiers(ALT);
    browser.terminal_wheel(0.0, 1.0);
    assert!(matches!(intents(&browser.take_outputs()).as_slice(), [Intent::Wheel { at: Point { mods: ALT, .. }, .. }]), "the wheel's modifiers");
    browser.set_browser_modifier(true);
    assert!(!browser.other_button_pressed(BACK));
    assert!(!browser.middle_pressed());
    assert!(!browser.secondary_pressed());
    assert_eq!(intents(&browser.take_outputs()), [] as [Intent; 0], "the browser's modifier keeps every button the browser's");
}

/// Decision 122, the owner's revision of decision 118 on 28 October 2026
/// ("links must be acted upon by the client browser"): on a page that
/// takes input a link the page declares is the browser's. A plain click on
/// it follows it and a middle click is the browser's, as on any page, and
/// neither sends the channel a press or a release; a click on a control,
/// or on a cell beside the link, still goes to the channel. Before, the
/// plain click and the middle click on the link went to the channel.
#[cfg(feature = "links")]
#[test]
fn a_link_on_a_page_that_takes_input_is_the_browsers() {
    use crate::input::mouse_button::{LEFT, MIDDLE};
    use crate::links::{Area, LinkKind, LinkRun, PageLinks};
    let mut browser = browser();
    let mut canvas = Recorder::new();
    browser.set_typing(typing(None), 0);
    let link = LinkRun { row: 5, column: 10, length: 3, double: false, light: false, kind: LinkKind::Page };
    let control = Area { row: 20, column: 1, width: 9, height: 1 };
    browser.set_links(KEY, PageLinks { runs: alloc::vec![link], controls: alloc::vec![control], ..PageLinks::default() });
    pointer_at(&mut browser, 11.5, 5.5);
    browser.take_outputs();
    browser.pointer_pressed(&mut canvas, false, 10_000);
    browser.pointer_released();
    let outputs = browser.take_outputs();
    assert!(outputs.iter().any(|output| matches!(output, Output::Cell(click) if (click.column, click.row) == (11, 5))), "a plain click follows the link");
    assert_eq!(intents(&outputs), [] as [Intent; 0], "no press or release of the click reaches the channel");
    browser.middle_pressed();
    browser.other_button_released(MIDDLE);
    assert_eq!(intents(&browser.take_outputs()), [] as [Intent; 0], "nor of the middle button");
    for (column, row, what) in [(13.5, 5.5, "beside the link"), (4.5, 20.5, "on a control")] {
        pointer_at(&mut browser, column, row);
        browser.take_outputs();
        browser.pointer_pressed(&mut canvas, false, 20_000);
        browser.pointer_released();
        let sent = intents(&browser.take_outputs());
        assert!(
            matches!(
                sent.as_slice(),
                [Intent::Mouse { action: MouseAction::Press, button: LEFT, .. }, Intent::Mouse { action: MouseAction::Release, button: LEFT, .. }]
            ),
            "a click {what} is the channel's: {sent:?}"
        );
        assert!(browser.middle_pressed(), "a middle click {what} is the channel's");
        assert!(browser.other_button_released(MIDDLE));
        browser.take_outputs();
    }
}

/// REQ-RCH-001: the interface knows the page under the pointer, whose
/// frames it draws as they arrive.
#[test]
fn the_page_under_the_pointer_is_known() {
    let mut browser = browser();
    pointer_at(&mut browser, 3.0, 3.0);
    assert_eq!(browser.pointed_page(), Some(KEY));
    pointer_at(&mut browser, -2.0, 3.0);
    assert_eq!(browser.pointed_page(), None, "beside the page");
}

// REQ-1645: the last dot of the page is in column 39, and no dot past it
// is on the page at all.
#[test]
fn no_position_is_past_column_39() {
    let mut browser = browser();
    browser.set_typing(typing(None), 0);
    let (_, page) = browser.wall.open().unwrap();
    assert_eq!(browser.page_point(crate::geometry::Point { x: page.x1 - 0.001, y: page.y0 }).map(|at| at.column), Some(39));
    assert_eq!(browser.page_point(crate::geometry::Point { x: page.x1 + 1.0, y: page.y0 }), None);
}

// REQ-1554 item 3: keys in the address field or the strip leave the page
// without the keyboard focus, and it stays open and selected.
#[test]
fn the_keys_going_elsewhere_leave_the_page_open() {
    let mut browser = browser();
    browser.set_typing(typing(None), 0);
    assert!(!browser.keys_elsewhere());
    let opened = browser.opened();
    browser.editing = true;
    assert!(browser.keys_elsewhere());
    assert_eq!(browser.opened(), opened);
    assert_eq!(browser.typing_target(), None);
}

/// Decision 107 and DOC-1938: the pointer's moves over the page are the
/// channel's, and the wheel is where the page claims it (RULE-51 item 4),
/// with the browser's modifier held or not (DEC-8059); beside the page the
/// wheel is the browser's.
#[test]
fn the_wheel_and_moves_go_over_the_page() {
    let mut browser = browser();
    browser.set_typing(TypingView { wheel: true, ..typing(None) }, 0);
    pointer_at(&mut browser, 3.0, 3.0);
    browser.take_outputs();
    assert_eq!(browser.terminal_wheel(0.0, 1.0), Some(false), "no mode needed");
    assert!(matches!(intents(&browser.take_outputs()).as_slice(), [Intent::Wheel { dx: 0, dy: 120, .. }]));
    browser.set_browser_modifier(true);
    assert_eq!(browser.terminal_wheel(0.0, 1.0), Some(false), "the modifier does not make it the browser's over the picture");
    assert!(matches!(intents(&browser.take_outputs()).as_slice(), [Intent::Wheel { dx: 0, dy: 120, .. }]));
    browser.set_browser_modifier(false);
    pointer_at(&mut browser, -2.0, 3.0);
    browser.take_outputs();
    assert_eq!(browser.terminal_wheel(0.0, 1.0), None, "beside the page the browser scrolls");
    assert!(intents(&browser.take_outputs()).is_empty(), "REQ-1554: no WHEEL goes while the pointer is outside the page");
    pointer_at(&mut browser, 3.0, 3.0);
    browser.take_outputs();
    pointer_at(&mut browser, 5.0, 3.0);
    assert!(matches!(intents(&browser.take_outputs()).as_slice(), [Intent::Mouse { action: MouseAction::Move, button: 0, .. }]), "every move");
}

/// REQ-RCH-030, REQ-RCH-034 (`interaction.md` section 6): every change of
/// the dot over the open page goes as a move, buttons held or not, with
/// the dot inside its cell; the same dot does not go again; leaving the
/// page, onto its border or out of the window, is gone, once; a drag let
/// go off the page ends with gone, and its release does not go. On the
/// code before, a move with no button outside a pointer area did not go,
/// and nothing told the channel the pointer had left.
#[test]
fn every_move_goes_and_leaving_the_page_is_gone() {
    let mut browser = browser();
    browser.set_typing(typing(None), 0);
    pointer_at(&mut browser, 5.5, 10.5);
    let sent = intents(&browser.take_outputs());
    let [Intent::Mouse { action: MouseAction::Move, button: 0, at }] = sent.as_slice() else { panic!("{sent:?}") };
    let (x, y) = at.pixels.unwrap();
    assert_eq!((x.checked_div(12), y.checked_div(20), at.column, at.row), (Some(5), Some(10), 5, 10), "the dot inside its cell");
    pointer_at(&mut browser, 5.5, 10.5);
    assert_eq!(intents(&browser.take_outputs()), [] as [Intent; 0], "the same dot");
    pointer_at(&mut browser, 25.5, 10.5);
    assert!(matches!(intents(&browser.take_outputs()).as_slice(), [Intent::Mouse { action: MouseAction::Move, button: 0, .. }]), "anywhere");
    let mut canvas = Recorder::new();
    browser.pointer_pressed(&mut canvas, false, 10_000);
    browser.take_outputs();
    pointer_at(&mut browser, 30.5, 3.5);
    assert!(matches!(intents(&browser.take_outputs()).as_slice(), [Intent::Mouse { action: MouseAction::Move, button: 1, .. }]), "a drag");
    pointer_at(&mut browser, -2.0, 3.5);
    assert_eq!(intents(&browser.take_outputs()), [Intent::Gone], "off the page: gone");
    pointer_at(&mut browser, -3.0, 3.5);
    assert_eq!(intents(&browser.take_outputs()), [] as [Intent; 0], "gone once");
    browser.pointer_released();
    assert_eq!(intents(&browser.take_outputs()), [] as [Intent; 0], "the drag let go off the page: gone released it");
    // Out of the window, as the interface reports winit's `CursorLeft`.
    pointer_at(&mut browser, 3.5, 3.5);
    browser.take_outputs();
    browser.pointer_moved(-1.0, -1.0, 20_000);
    assert_eq!(intents(&browser.take_outputs()), [Intent::Gone]);
}

/// The page's middle, at `column`, `row`, in logical pixels.
fn spot(browser: &Browser, column: f64, row: f64) -> (f64, f64) {
    let (_, page) = browser.wall.open().unwrap();
    (page.x0 + page.width() * (column / 40.0), page.y0 + page.height() * (row / 25.0))
}

/// REQ-RCH-041 to REQ-RCH-046: while keys go to the page's channel a
/// contact on the page goes as an intent for the trusted core to number,
/// each change of its dot a move; one that leaves the page is cancelled;
/// a lift is a lift; while keys do not go, no contact is taken. On the
/// code before, the browser took no contact at all.
#[test]
fn a_contact_on_the_page_goes_to_the_channel() {
    use crate::input::TouchPhase;
    let mut browser = browser();
    let (x, y) = spot(&browser, 4.5, 4.5);
    assert!(!browser.touch(TouchPhase::Began, 7, x, y), "keys do not go: not taken");
    browser.set_typing(typing(None), 0);
    assert!(browser.touch(TouchPhase::Began, 7, x, y));
    assert!(browser.touch(TouchPhase::Moved, 7, x, y));
    let (x2, y2) = spot(&browser, 6.5, 4.5);
    assert!(browser.touch(TouchPhase::Moved, 7, x2, y2));
    assert!(browser.touch(TouchPhase::Ended, 7, x2, y2));
    let sent = intents(&browser.take_outputs());
    let phases: Vec<_> =
        sent.iter().map(|intent| if let Intent::Touch { phase, contact: 7, at } = intent { (*phase, at.column) } else { panic!("{sent:?}") }).collect();
    assert_eq!(phases, [(TouchPhase::Began, 4), (TouchPhase::Moved, 6), (TouchPhase::Ended, 6)], "the same dot not again");
    assert!(browser.touch(TouchPhase::Began, 8, x, y));
    assert!(browser.touch(TouchPhase::Moved, 8, -5.0, y), "off the page");
    assert!(!browser.touch(TouchPhase::Moved, 8, x, y), "no longer the channel's");
    let sent = intents(&browser.take_outputs());
    assert!(
        matches!(sent.as_slice(), [Intent::Touch { phase: TouchPhase::Began, .. }, Intent::Touch { phase: TouchPhase::Cancelled, contact: 8, .. }]),
        "{sent:?}"
    );
}

/// REQ-RCH-048 (decision 122): a contact that begins on a link the page
/// declares is the browser's: nothing goes to the channel, and lifting it
/// on the link follows the link; lifting it elsewhere follows nothing.
#[cfg(feature = "links")]
#[test]
fn a_contact_on_a_link_follows_it_and_never_reaches_the_channel() {
    use crate::input::TouchPhase;
    use crate::links::{LinkKind, LinkRun, PageLinks};
    let mut browser = browser();
    browser.set_typing(typing(None), 0);
    let link = LinkRun { row: 5, column: 10, length: 3, double: false, light: false, kind: LinkKind::Page };
    browser.set_links(KEY, PageLinks { runs: alloc::vec![link], ..PageLinks::default() });
    browser.take_outputs();
    let (x, y) = spot(&browser, 11.5, 5.5);
    assert!(browser.touch(TouchPhase::Began, 3, x, y));
    assert!(browser.touch(TouchPhase::Moved, 3, x + 1.0, y));
    assert!(browser.touch(TouchPhase::Ended, 3, x, y));
    let outputs = browser.take_outputs();
    assert_eq!(intents(&outputs), [] as [Intent; 0], "the channel is never told");
    assert!(outputs.iter().any(|output| matches!(output, Output::Cell(click) if (click.column, click.row) == (11, 5))), "followed on the lift");
    let (away_x, away_y) = spot(&browser, 30.5, 15.5);
    browser.touch(TouchPhase::Began, 4, x, y);
    browser.touch(TouchPhase::Ended, 4, away_x, away_y);
    let outputs = browser.take_outputs();
    assert!(!outputs.iter().any(|output| matches!(output, Output::Cell(_))), "lifted off the link: nothing followed");
    assert_eq!(intents(&outputs), [] as [Intent; 0]);
}

#[test]
fn paste_and_composition_each_go_as_one_intent() {
    let mut browser = browser();
    browser.set_typing(typing(None), 0);
    assert!(browser.terminal_paste("line\nline"));
    assert!(browser.terminal_compose(9, "に"), "composition goes whenever keys go");
    let sent = intents(&browser.take_outputs());
    assert_eq!(sent, [Intent::Paste("line\nline".into()), Intent::Compose { cursor: 1, text: "に".into() }], "the offset kept within the text");
}

#[test]
fn long_text_goes_as_one_intent_within_the_paste_bound() {
    let mut browser = browser();
    browser.set_typing(typing(None), 0);
    browser.terminal_text(&"é".repeat(2_100));
    let sent = intents(&browser.take_outputs());
    assert!(matches!(sent.as_slice(), [Intent::Text(text)] if text.len() == 4_000), "cut at a character within 4 000 bytes");
}

/// REQ-INT-131: the strip says where keys go, "Not secure" on plain
/// `ws://`, and the round trip; or that the channel did not answer.
#[test]
fn the_strip_says_where_keys_go() {
    let area = Rect::new(0.0, 0.0, 900.0, 40.0);
    let badge = |browser: &Browser| {
        let mut canvas = Recorder::new();
        browser.draw_typing_badge(&mut canvas, area);
        canvas.texts.iter().map(|(_, text)| text.as_str()).collect::<String>()
    };
    let mut browser = browser();
    assert_eq!(badge(&browser), "", "nothing while keys do not go");
    browser.set_typing(TypingView { round_trip_us: Some(3_250), ..typing(None) }, 0);
    let said = badge(&browser);
    assert!(said.contains("Keys go to") && said.contains("3.2 ms") && said.contains("Not secure"), "{said}");
    // REQ-RCH-016: a ping over a near path, a fraction of a millisecond.
    browser.set_typing(TypingView { round_trip_us: Some(190), ..typing(None) }, 0);
    assert!(badge(&browser).contains("0.1 ms"), "{}", badge(&browser));
    browser.set_typing(TypingView { secure: true, ..typing(None) }, 0);
    assert!(!badge(&browser).contains("Not secure"));
    browser.set_typing(TypingView { on: false, refused: true, ..typing(None) }, 0);
    assert!(badge(&browser).contains("did not answer"), "{}", badge(&browser));
}

/// REQ-INT-134 (the engine's REQ-1382): the cursor a channel sends is drawn
/// by the interface as an overlay, and only while keys go to the channel.
#[test]
fn the_cursor_is_drawn_only_while_typing() {
    let mut browser = browser();
    let mut canvas = Recorder::new();
    browser.draw_terminal(&mut canvas, 0);
    let before = canvas.fills.len();
    browser.set_typing(typing(Some(CursorView { row: 3, column: 0, flags: 0 })), 0);
    browser.draw_terminal(&mut canvas, 0);
    assert!(canvas.fills.len() > before, "a bar is drawn");
}

/// REQ-737 items 3 and 4: the same cell of the page, pressed and moved over
/// where it is drawn, sends the channel the same events either way, though
/// the pointer is somewhere else on the screen.
#[test]
fn what_the_channel_is_sent_does_not_change_with_the_aspect_correction() {
    let sent = |on: bool| {
        let mut browser = browser();
        crate::browser::fixture::set_aspect(&mut browser, on);
        browser.draw(&mut Recorder::new(), 1440.0, 900.0, 10_000);
        browser.set_typing(typing(None), 0);
        browser.take_outputs();
        let mut pointer = Vec::new();
        for (column, row) in [(0.5, 0.5), (10.25, 5.75), (39.5, 24.5)] {
            pointer_at(&mut browser, column, row);
            pointer.push(browser.pointer);
            browser.pointer_pressed(&mut Recorder::new(), false, 10_000);
            browser.pointer_released();
        }
        (intents(&browser.take_outputs()), pointer)
    };
    let ((off, off_pointer), (on, on_pointer)) = (sent(false), sent(true));
    assert!(off.iter().filter(|intent| matches!(intent, Intent::Mouse { action: MouseAction::Press, .. })).count() == 3, "{off:?}");
    assert_eq!(on, off);
    assert_ne!(on_pointer, off_pointer, "the page is drawn elsewhere");
}

/// REQ-737 item 2, REQ-INT-134 (the engine's REQ-1382): the channel's
/// cursor covers its cell of the page as drawn, column 39 included.
#[test]
fn the_cursor_covers_its_cell_of_the_corrected_page() {
    let mut browser = browser();
    crate::browser::fixture::set_aspect(&mut browser, true);
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 10_000);
    browser.set_typing(typing(Some(CursorView { row: 3, column: 39, flags: 0 })), 0);
    let (_, page) = browser.wall.open().unwrap();
    let mut canvas = Recorder::new();
    browser.draw_terminal(&mut canvas, 0);
    let &(bar, _) = canvas.fills.last().unwrap();
    assert!((bar.x0 - (page.x1 - page.width() / 40.0)).abs() < 1e-6, "{bar:?} on {page:?}");
    assert!((bar.y0 - (page.y0 + 3.0 * page.height() / 25.0)).abs() < 1e-6, "{bar:?} on {page:?}");
}

/// DOC-1938: a wheel's notch is at least a whole line, in
/// either direction, so one slow notch moves a list a line; a faster
/// notch keeps its acceleration, and no turn stays no turn.
#[test]
fn a_wheel_notch_is_at_least_a_line() {
    use crate::browser::notched;
    assert!((notched(0.1) - 1.0).abs() < f64::EPSILON, "a slow notch on macOS");
    assert!((notched(-0.1) + 1.0).abs() < f64::EPSILON);
    assert!((notched(2.5) - 2.5).abs() < f64::EPSILON, "a fast one keeps its acceleration");
    assert!(notched(0.0).abs() < f64::EPSILON);
}

/// The page of `KEY` chosen with `count` sub-pages, the first shown and
/// its rows held, and the trusted core saying keys go to its channel.
fn with_subpages(count: u16) -> Browser {
    let mut browser = browser();
    browser.set_typing(typing(None), 0);
    browser.set_subpage_count(KEY.channel, KEY.page, count);
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 10_000);
    let row = browser.regions.rows[0].0;
    crate::browser::fixture::press_at(&mut browser, &mut Recorder::new(), row);
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 10_000);
    browser.rows_arrive(KEY.page, 0, (0..count).map(|place| (place.saturating_add(1), alloc::format!("Story {place}"))).collect());
    browser.set_page_controls(crate::controls::PageControls {
        channel: KEY.channel,
        page: Some(KEY.page),
        subpages: count,
        chosen: Some(0),
        ..Default::default()
    });
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 10_000);
    browser.take_outputs();
    browser
}

/// The ways the wheel indicator shows, if the pointer shows it.
fn indicator(browser: &Browser) -> Option<(bool, bool)> {
    match browser.cursor() {
        crate::browser::Cursor::Wheel(wheel) => Some((wheel.up, wheel.down)),
        _ => None,
    }
}

/// The sub-page the browser asked to be shown.
fn asked_subpage(browser: &mut Browser) -> Option<u16> {
    browser.take_outputs().iter().find_map(|output| match output {
        Output::PageControl(crate::controls::PageControl::SubPageOf { channel, page, subcode }) if (*channel, *page) == (KEY.channel, KEY.page) => {
            Some(*subcode)
        }
        _ => None,
    })
}

/// The ways a page can come to the wheel, as the trusted core tells the
/// interface of each (DEC-8059's test matrix). The core's own part, a
/// script's claims becoming this word, is tested in the core
/// (`a_script_claiming_only_the_wheel_is_sent_it`).
#[derive(Clone, Copy, Debug)]
enum PageInput {
    /// A page that takes no input at all.
    Nothing,
    /// A static page whose only use of the mouse is its links, the
    /// browser's own.
    Links,
    /// A script page whose manifest claims the pointer, and the keys.
    ScriptPointer,
    /// A script page whose manifest claims the wheel and nothing else.
    ScriptWheelOnly,
    /// A rule-table page asking for input, with no `wheel` rule.
    Table,
    /// A rule-table page with a `wheel` rule whose rectangle is under the
    /// pointer.
    TableWheelRule,
}

impl PageInput {
    const ALL: [Self; 6] = [Self::Nothing, Self::Links, Self::ScriptPointer, Self::ScriptWheelOnly, Self::Table, Self::TableWheelRule];

    /// Every way, checked by a match the compiler holds whole: a new way
    /// that is not added to `ALL`, and so to the matrix, fails to build
    /// here or fails `the_matrix_has_every_way_a_page_comes_to_the_wheel`.
    const fn index(self) -> usize {
        match self {
            Self::Nothing => 0,
            Self::Links => 1,
            Self::ScriptPointer => 2,
            Self::ScriptWheelOnly => 3,
            Self::Table => 4,
            Self::TableWheelRule => 5,
        }
    }

    /// The trusted core's word on typing for the page: keys go to it for
    /// every page that takes input, and `wheel` where it claims the wheel.
    fn told(self) -> TypingView {
        let takes = |keys: bool, wheel: bool| TypingView { wheel, keys, ..typing(None) };
        match self {
            Self::Nothing | Self::Links => TypingView { on: false, ..takes(false, false) },
            Self::ScriptPointer | Self::Table => takes(true, false),
            Self::ScriptWheelOnly => takes(false, true),
            Self::TableWheelRule => takes(true, true),
        }
    }

    /// Whether the page claims the wheel over its picture.
    const fn claims_wheel(self) -> bool {
        match self {
            Self::ScriptWheelOnly | Self::TableWheelRule => true,
            Self::Nothing | Self::Links | Self::ScriptPointer | Self::Table => false,
        }
    }
}

/// The page of `KEY` with three sub-pages, the first shown, so that the
/// wheel has somewhere to step, as `page` comes to the wheel.
fn opened_as(page: PageInput) -> Browser {
    let mut browser = with_subpages(3);
    browser.set_typing(page.told(), 20_000);
    #[cfg(feature = "links")]
    if matches!(page, PageInput::Links) {
        use crate::links::{LinkKind, LinkRun, PageLinks};
        let link = LinkRun { row: 5, column: 10, length: 3, double: false, light: false, kind: LinkKind::Page };
        browser.set_links(KEY, PageLinks { runs: alloc::vec![link], ..PageLinks::default() });
    }
    browser.take_outputs();
    browser
}

/// The owner's rule (DEC-8059): over the open page's picture the browser
/// never steps pages or sub-pages and never shows the wheel indicator,
/// whatever the page, with the browser's modifier held or not; the wheel
/// goes to the page only where it claims it, and otherwise nothing is
/// sent. Off the link, and on it, where the hand comes first.
fn over_the_picture(page: PageInput, modifier: bool) {
    let mut browser = opened_as(page);
    browser.set_browser_modifier(modifier);
    let what = alloc::format!("{page:?}, modifier held {modifier}");
    for (column, row) in [(20.0, 12.0), (11.5, 5.5)] {
        pointer_at(&mut browser, column, row);
        browser.take_outputs();
        assert_eq!(indicator(&browser), None, "{what}: no indicator at {column},{row}: {:?}", browser.cursor());
        assert_eq!(browser.terminal_wheel(0.0, 1.0), Some(false), "{what}: not the browser's at {column},{row}");
        let sent = intents(&browser.take_outputs());
        if page.claims_wheel() {
            assert!(matches!(sent.as_slice(), [Intent::Wheel { dx: 0, dy: 120, .. }]), "{what}: the page claims it: {sent:?}");
        } else {
            assert!(sent.is_empty(), "{what}: nothing is sent: {sent:?}");
        }
        assert!(!browser.wheel_lines(1.0, 30_000), "{what}: a notch does not step");
        assert!(!browser.scroll_by(3.0 * crate::wall::WHEEL_PER_PAGE, 31_000), "{what}: nor a trackpad's pixels");
        assert_eq!(asked_subpage(&mut browser), None, "{what}: no sub-page asked for");
    }
}

/// REQ-6349 and REQ-6356 (DEC-8059 item 3): beside the open page the wheel
/// steps the sub-pages and the pointer is the indicator, whatever the
/// page, the browser's modifier held or not.
fn beside_the_picture(page: PageInput, modifier: bool) {
    let mut browser = opened_as(page);
    browser.set_browser_modifier(modifier);
    let what = alloc::format!("{page:?}, modifier held {modifier}");
    pointer_at(&mut browser, -2.0, 12.0);
    browser.take_outputs();
    assert_eq!(indicator(&browser), Some((false, true)), "{what}: the first of three: only down");
    assert_eq!(browser.terminal_wheel(0.0, 1.0), None, "{what}: the browser's");
    assert!(intents(&browser.take_outputs()).is_empty(), "{what}: nothing goes to the page");
    assert!(browser.wheel_lines(1.0, 30_000), "{what}");
    assert_eq!(asked_subpage(&mut browser), Some(2), "{what}: the next sub-page");
}

/// DEC-8059's test matrix: one test for each way a page can come to the
/// wheel, with the browser's modifier held and not, over the picture and
/// beside it. On c32f6774 the indicator showed and the wheel stepped over
/// the picture of a page with no input, a page of links, a script page
/// claiming the pointer and one claiming only the wheel, and with the
/// modifier held over every page.
macro_rules! matrix {
    ($($over:ident, $beside:ident: $page:ident, $modifier:literal;)*) => {
        $(
            #[test]
            fn $over() {
                over_the_picture(PageInput::$page, $modifier);
            }

            #[test]
            fn $beside() {
                beside_the_picture(PageInput::$page, $modifier);
            }
        )*

        /// Every way is in the matrix, unheld and held.
        #[test]
        fn the_matrix_has_every_way_a_page_comes_to_the_wheel() {
            let mut cases = alloc::vec::Vec::new();
            $( cases.push((PageInput::$page.index(), $modifier)); )*
            for (place, page) in PageInput::ALL.into_iter().enumerate() {
                assert_eq!(page.index(), place, "ALL in order, once each: {page:?}");
                for modifier in [false, true] {
                    assert!(cases.contains(&(page.index(), modifier)), "{page:?}, modifier held {modifier}");
                }
            }
            assert_eq!(cases.len(), 2 * PageInput::ALL.len(), "no case twice");
        }
    };
}

matrix! {
    wheel_over_a_page_with_no_input, wheel_beside_a_page_with_no_input: Nothing, false;
    wheel_over_a_page_with_no_input_modifier_held, wheel_beside_a_page_with_no_input_modifier_held: Nothing, true;
    wheel_over_a_page_of_links, wheel_beside_a_page_of_links: Links, false;
    wheel_over_a_page_of_links_modifier_held, wheel_beside_a_page_of_links_modifier_held: Links, true;
    wheel_over_a_script_claiming_the_pointer, wheel_beside_a_script_claiming_the_pointer: ScriptPointer, false;
    wheel_over_a_script_claiming_the_pointer_modifier_held, wheel_beside_a_script_claiming_the_pointer_modifier_held: ScriptPointer, true;
    wheel_over_a_script_claiming_only_the_wheel, wheel_beside_a_script_claiming_only_the_wheel: ScriptWheelOnly, false;
    wheel_over_a_script_claiming_only_the_wheel_modifier_held, wheel_beside_a_script_claiming_only_the_wheel_modifier_held: ScriptWheelOnly, true;
    wheel_over_a_table_without_a_wheel_rule, wheel_beside_a_table_without_a_wheel_rule: Table, false;
    wheel_over_a_table_without_a_wheel_rule_modifier_held, wheel_beside_a_table_without_a_wheel_rule_modifier_held: Table, true;
    wheel_over_a_table_with_a_wheel_rule, wheel_beside_a_table_with_a_wheel_rule: TableWheelRule, false;
    wheel_over_a_table_with_a_wheel_rule_modifier_held, wheel_beside_a_table_with_a_wheel_rule_modifier_held: TableWheelRule, true;
}

/// DEC-8059 item 4, REQ-6356 item 4: the shape follows the trusted core's
/// word without the pointer moving, and a claim arriving or going changes
/// only whether the wheel is sent, never the indicator over the picture.
#[test]
fn a_claim_coming_and_going_never_brings_the_indicator_over_the_picture() {
    let mut browser = opened_as(PageInput::Nothing);
    pointer_at(&mut browser, 20.0, 12.0);
    browser.take_outputs();
    for page in PageInput::ALL {
        browser.set_typing(page.told(), 40_000);
        assert_eq!(indicator(&browser), None, "{page:?}, the pointer still");
    }
    // The page comes to have sub-pages, the pointer still on the picture:
    // still none; beside it, the arrows for them.
    browser.set_subpage_count(KEY.channel, KEY.page, 5);
    browser.set_page_controls(crate::controls::PageControls { channel: KEY.channel, page: Some(KEY.page), subpages: 5, chosen: Some(2), ..Default::default() });
    assert_eq!(indicator(&browser), None);
    pointer_at(&mut browser, -2.0, 12.0);
    assert_eq!(indicator(&browser), Some((true, true)), "both ways beside it");
}

/// REQ-6356 item 1: where there is nothing to step to, the pointer is the
/// arrow beside the page as over it; a page of no sub-pages, the only one
/// of its channel, steps nothing either way.
#[test]
fn with_nothing_to_step_the_margin_is_the_arrow() {
    let mut browser = with_subpages(1);
    pointer_at(&mut browser, 20.0, 12.0);
    browser.take_outputs();
    assert_eq!(browser.cursor(), crate::browser::Cursor::Arrow, "over the picture");
    pointer_at(&mut browser, -2.0, 12.0);
    assert_eq!(browser.cursor(), crate::browser::Cursor::Arrow, "one sub-page: nothing to step to");
    let mut plain = browser_with_typing();
    pointer_at(&mut plain, 20.0, 12.0);
    plain.take_outputs();
    assert_eq!(plain.terminal_wheel(0.0, 1.0), Some(false), "over the picture, nobody's");
    assert!(intents(&plain.take_outputs()).is_empty(), "nothing goes to the page");
    assert_eq!(plain.cursor(), crate::browser::Cursor::Arrow);
}

fn browser_with_typing() -> Browser {
    let mut browser = browser();
    browser.set_typing(typing(None), 0);
    browser
}
