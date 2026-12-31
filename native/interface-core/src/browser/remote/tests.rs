use super::*;
use crate::browser::fixture::middle;

use crate::browser::{Browser, Frame, Key, Modifiers, Output};
use crate::controls::{FastextKey, PageControl};
use crate::geometry::{Point, Rect};
use crate::settings::{RemoteMode, RemotePlace, SettingChange};
use crate::test_canvas::Recorder;

const WIDTH: f64 = 1440.0;
const HEIGHT: f64 = 900.0;

fn rect_of(browser: &Browser, wanted: Button) -> Rect {
    browser.remote.buttons.iter().find(|(button, _)| *button == wanted).unwrap().1
}

/// Decision 68: hidden at first, its shortcut docks it and the trusted
/// core is told; docked it narrows the body, sliding in; its handle
/// puts it away again.
#[test]
fn the_remote_docks_slides_and_goes_away() {
    let mut browser = Browser::new(Frame { left_inset: 0.0, window_buttons: false });
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 0);
    let full = browser.body;
    assert!(!browser.remote_shown() && browser.remote.panel == Rect::ZERO);
    browser.key(Key::Text("r"), Modifiers { command: true, shift: true, ..Modifiers::default() }, 0);
    let docked = RemotePlace { mode: RemoteMode::Docked, x: 0, y: 0 };
    assert_eq!(browser.take_outputs(), [Output::Setting(SettingChange::Remote(docked))]);
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, SLIDE_MILLISECONDS / 2);
    assert!(browser.remote_animating(SLIDE_MILLISECONDS / 2), "sliding in");
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, SLIDE_MILLISECONDS);
    assert!((full.x1 - browser.body.x1 - (REMOTE_WIDTH + crate::browser::window::MARGIN)).abs() < 0.5, "the body narrows by the remote");
    let handle = browser.remote.handle;
    assert!(browser.remote_press(middle(handle), SLIDE_MILLISECONDS));
    assert_eq!(browser.take_outputs(), [Output::Setting(SettingChange::Remote(RemotePlace { mode: RemoteMode::Hidden, x: 0, y: 0 }))]);
}

/// The frame that ends the remote's slide is drawn even when the slide's
/// time ran out between two frames: one drawn part of the way owes the
/// next. Before, a frame drawn just short of the end was the last, and the
/// body stayed a little short of narrowed until something else drew it.
#[test]
fn a_slide_drawn_short_of_its_end_asks_for_the_frame_that_ends_it() {
    let mut browser = Browser::new(Frame { left_inset: 0.0, window_buttons: false });
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 0);
    browser.key(Key::Text("r"), Modifiers { command: true, shift: true, ..Modifiers::default() }, 0);
    let short = SLIDE_MILLISECONDS - 1;
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, short);
    let after = SLIDE_MILLISECONDS + 1;
    assert!(browser.remote_animating(after), "the slide's last frame is still to be drawn");
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, after);
    assert!(!browser.remote_animating(after), "at rest");
}

/// Its keys are the inputs that already exist: digits choose a page,
/// the page keys step, the controls go to the trusted core.
#[test]
fn the_remotes_keys_are_the_existing_inputs() {
    let mut browser = Browser::new(Frame { left_inset: 0.0, window_buttons: false });
    browser.set_remote(RemotePlace { mode: RemoteMode::Docked, x: 0, y: 0 });
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, SLIDE_MILLISECONDS);
    for digit in ['3', '0'] {
        let key = rect_of(&browser, Button::Digit(digit));
        browser.remote_press(middle(key), SLIDE_MILLISECONDS);
    }
    assert_eq!(browser.digits, "30", "two digits of three entered");
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, WIDTH, HEIGHT, SLIDE_MILLISECONDS);
    assert!(canvas.texts.iter().any(|(_, text)| text == "P30-"), "the readout shows the entry");
    for control in [PageControl::Reveal, PageControl::Fastext(FastextKey::Yellow), PageControl::SubPage(true)] {
        let key = rect_of(&browser, Button::Control(control));
        browser.remote_press(middle(key), SLIDE_MILLISECONDS);
        assert_eq!(browser.take_outputs(), [Output::PageControl(control)]);
    }
}

/// Floating, it moves by its title row, stays below the strip and in
/// the window, and the trusted core keeps where it was put.
#[test]
fn a_floating_remote_moves_and_stays_below_the_strip() {
    let mut browser = Browser::new(Frame { left_inset: 0.0, window_buttons: false });
    browser.set_remote(RemotePlace { mode: RemoteMode::Floating, x: 600, y: 300 });
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 0);
    let top = browser.body.y0;
    let title = browser.remote.title;
    let grip = Point::new(title.x0 + 20.0, f64::midpoint(title.y0, title.y1));
    assert!(browser.remote_press(grip, 0));
    browser.pointer_moved(grip.x - 200.0, -500.0, 0);
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 0);
    assert!((browser.remote.panel.y0 - top).abs() < 0.5, "held below the strip");
    browser.pointer_released();
    let outputs = browser.take_outputs();
    let Some(Output::Setting(SettingChange::Remote(place))) = outputs.last() else { panic!("{outputs:?}") };
    assert_eq!((place.mode, f64::from(place.y)), (RemoteMode::Floating, top.floor()));
    let dock = rect_of(&browser, Button::Dock);
    browser.remote_press(middle(dock), 0);
    assert!(matches!(browser.take_outputs().as_slice(), [Output::Setting(SettingChange::Remote(RemotePlace { mode: RemoteMode::Docked, .. }))]));
}

/// DEC-1542, DEC-1526, TODO-1531 item 2: the remote offers the return to the
/// sub-pages as they arrive only where they rotate, a broadcast's or a
/// recording's; on a live channel's page nothing rotates, and it has none.
#[test]
fn only_a_page_that_rotates_offers_the_return_to_the_latest() {
    use crate::controls::{PageControls, Rotation};
    let offered = |rotation: Rotation| {
        let mut browser = Browser::new(Frame { left_inset: 0.0, window_buttons: false });
        browser.set_remote(RemotePlace { mode: RemoteMode::Docked, x: 0, y: 0 });
        browser.set_page_controls(PageControls {
            channel: 7,
            page: Some(0x210),
            subpages: 12,
            chosen: Some(2),
            subcode: 3,
            rotation,
            ..PageControls::default()
        });
        browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, SLIDE_MILLISECONDS);
        browser.remote.buttons.iter().any(|(button, _)| *button == Button::Latest)
    };
    assert!(offered(Rotation::AsBroadcast), "a broadcast's page");
    assert!(!offered(Rotation::Never), "a live channel's page");
}

/// When the stray digit of the test below is pressed.
const DIGITS_START: u64 = 10_000;

/// DEC-7225 items 3 and 4 (TODO-7219): the remote's digit is forgotten
/// after the time, its readout stops showing it then, and the host is told
/// when to wake for that. Before, the digit stayed on the readout for ever
/// and 5 then 401 read as 540.
#[test]
fn the_remotes_stray_digit_leaves_its_readout_after_the_time() {
    let (mut browser, _) = crate::browser::fixture::browser();
    browser.set_remote(RemotePlace { mode: RemoteMode::Docked, x: 0, y: 0 });
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, DIGITS_START);
    let press = |browser: &mut Browser, digit: char, now: u64| {
        let key = rect_of(browser, Button::Digit(digit));
        assert!(browser.remote_press(middle(key), now));
    };
    let readout = |browser: &mut Browser, now: u64| {
        let mut canvas = Recorder::new();
        browser.draw(&mut canvas, WIDTH, HEIGHT, now);
        canvas.texts.iter().any(|(_, text)| text == "P5--")
    };
    press(&mut browser, '5', DIGITS_START);
    assert!(readout(&mut browser, DIGITS_START + 1), "the readout shows the entry");
    assert_eq!(
        browser.digits_deadline(DIGITS_START + 1),
        Some(crate::browser::page_digits::DIGITS_TIMEOUT_MILLISECONDS - 1),
        "the host wakes when the digit is forgotten"
    );
    let after = DIGITS_START + crate::browser::page_digits::DIGITS_TIMEOUT_MILLISECONDS;
    assert!(browser.settle(after), "the window is drawn again without the digit");
    assert_eq!(browser.digits_deadline(after), None, "nothing waits");
    assert!(!readout(&mut browser, after), "the readout no longer shows it");
    for (digit, at) in [('4', 0), ('0', 1), ('1', 2)] {
        press(&mut browser, digit, after + at);
    }
    assert_eq!(browser.selected, crate::channel::page_index(0x401), "the three digits typed afterwards select page 401");
}

/// REQ-1373: while keys go to a channel, each of the remote's digits,
/// Fastext colours, arrows, OK and page keys goes to the channel as KEY, a
/// press then a release, with the keyboard's same key: a digit its
/// character and text, the rest their functional codes from the input
/// protocol's table of names (DOC-1936), the names the interface gives the
/// keyboard's own keys. The browser's own buttons still act. On the code
/// before, every remote key did the browser's action and none reached the
/// channel.
#[cfg(feature = "interaction")]
#[test]
fn the_remotes_keys_go_to_the_channel_as_the_keyboards() {
    use crate::browser::typing::TypingView;
    use crate::canvas::PageKey;
    use crate::channel::{Channel, PageInfo, Status};
    use crate::input::Intent;
    use neoteletext_input::event::{Action, KeyCode};
    use neoteletext_input::keys::code;
    const KEY: PageKey = PageKey { channel: 4, page: 0x100 };
    let mut browser = Browser::new(Frame { left_inset: 0.0, window_buttons: false });
    let mut channel = Channel::empty();
    channel.channel = KEY.channel;
    channel.pages[0] = Some(PageInfo { title: "Terminal".into(), status: Status::Loaded, subpages: 0 });
    browser.set_channel(channel);
    browser.set_remote(RemotePlace { mode: RemoteMode::Docked, x: 0, y: 0 });
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 0);
    browser.wall.zoom(KEY, 0);
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 10_000);
    browser.set_typing(
        TypingView {
            channel: KEY.channel,
            page: KEY.page,
            on: true,
            secure: false,
            refused: false,
            cursor: None,
            round_trip_us: None,
            wheel: false,
            keys: true,
        },
        10_000,
    );
    // REQ-7037: its table asks for every key.
    browser.set_asked_keys(crate::browser::AskedKeys::everything());
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 10_000);
    browser.take_outputs();
    let functional = |name: &str| KeyCode::Functional(code(name).unwrap());
    let expected = [
        (Button::Digit('7'), KeyCode::Character('7'), Some("7")),
        (Button::Digit('0'), KeyCode::Character('0'), Some("0")),
        (Button::Control(PageControl::Fastext(FastextKey::Red)), functional("ColorF0Red"), None),
        (Button::Control(PageControl::Fastext(FastextKey::Green)), functional("ColorF1Green"), None),
        (Button::Control(PageControl::Fastext(FastextKey::Yellow)), functional("ColorF2Yellow"), None),
        (Button::Control(PageControl::Fastext(FastextKey::Cyan)), functional("ColorF3Blue"), None),
        (Button::Arrow(true), functional("ArrowUp"), None),
        (Button::Arrow(false), functional("ArrowDown"), None),
        (Button::Control(PageControl::SubPage(false)), functional("ArrowLeft"), None),
        (Button::Control(PageControl::SubPage(true)), functional("ArrowRight"), None),
        (Button::Ok, functional("Enter"), None),
        (Button::PageUp, functional("PageUp"), None),
        (Button::PageDown, functional("PageDown"), None),
    ];
    for (button, key, text) in expected {
        assert!(browser.remote_press(middle(rect_of(&browser, button)), 10_000));
        let sent: Vec<Intent> =
            browser.take_outputs().into_iter().filter_map(|output| if let Output::Terminal { intent, .. } = output { Some(intent) } else { None }).collect();
        assert_eq!(
            sent,
            [
                Intent::Key { action: Action::Press, key, mods: 0, text: text.map(alloc::string::String::from), base: None },
                Intent::Key { action: Action::Release, key, mods: 0, text: None, base: None }
            ],
            "{button:?}"
        );
    }
    assert!(browser.digits.is_empty(), "no digit was the browser's");
    // Reveal is the browser's own, keys going or not.
    browser.remote_press(middle(rect_of(&browser, Button::Control(PageControl::Reveal))), 10_000);
    assert_eq!(browser.take_outputs(), [Output::PageControl(PageControl::Reveal)]);
}

/// REQ-7037: while the open page's rule table asks for no keys and no
/// text, the remote's keys are the browser's viewer's, as on a channel that
/// takes no input: a digit is typed into the page number and a coloured
/// key asks for its link, and nothing goes to the channel, though keys
/// still go to it for the mouse. On the code before, the remote's keys went
/// to the channel, which dropped them.
#[cfg(feature = "interaction")]
#[test]
fn the_remotes_keys_are_the_viewers_while_the_page_asks_for_no_keyboard() {
    use crate::browser::typing::TypingView;
    use crate::canvas::PageKey;
    use crate::channel::{Channel, PageInfo, Status};
    const KEY: PageKey = PageKey { channel: 4, page: 0x100 };
    let mut browser = Browser::new(Frame { left_inset: 0.0, window_buttons: false });
    let mut channel = Channel::empty();
    channel.channel = KEY.channel;
    channel.pages[0] = Some(PageInfo { title: "Terminal".into(), status: Status::Loaded, subpages: 0 });
    browser.set_channel(channel);
    browser.set_remote(RemotePlace { mode: RemoteMode::Docked, x: 0, y: 0 });
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 0);
    browser.wall.zoom(KEY, 0);
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 10_000);
    let typing = TypingView {
        channel: KEY.channel,
        page: KEY.page,
        on: true,
        secure: false,
        refused: false,
        cursor: None,
        round_trip_us: None,
        wheel: false,
        keys: false,
    };
    browser.set_typing(typing, 10_000);
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 10_000);
    browser.take_outputs();
    assert_eq!(browser.typing_target(), Some(KEY), "keys go to the channel");
    let terminal = |outputs: &[Output]| outputs.iter().filter(|output| matches!(output, Output::Terminal { .. })).count();
    assert!(browser.remote_press(middle(rect_of(&browser, Button::Digit('7'))), 10_000));
    assert_eq!(terminal(&browser.take_outputs()), 0, "no digit goes to the channel");
    assert_eq!(browser.digits, "7", "the digit is the page number's");
    for colour in [FastextKey::Red, FastextKey::Green, FastextKey::Yellow, FastextKey::Cyan] {
        assert!(browser.remote_press(middle(rect_of(&browser, Button::Control(PageControl::Fastext(colour)))), 10_000));
        assert_eq!(browser.take_outputs(), [Output::PageControl(PageControl::Fastext(colour))], "{colour:?} asks for its link");
    }
    browser.set_typing(TypingView { keys: true, ..typing }, 10_000);
    browser.set_asked_keys(crate::browser::AskedKeys::everything());
    browser.take_outputs();
    assert!(browser.remote_press(middle(rect_of(&browser, Button::Control(PageControl::Fastext(FastextKey::Red)))), 10_000));
    assert_eq!(terminal(&browser.take_outputs()), 2, "with the keyboard the page's, pressed and released for the channel");
}

/// REQ-894 (decision 112 item 4): the remote's sub-page control, the
/// control the page area's had before decision 126, shows how many
/// sub-pages there are and which is shown, to the standard's 8,190; steps
/// with its arrows; and on a broadcast, whose sub-pages rotate, returns to
/// the latest when its count is pressed. A live channel's has no return
/// (DEC-1542).
#[test]
fn the_remotes_sub_page_control_counts_to_the_standards_maximum_and_returns_to_the_latest() {
    use crate::canvas::PageKey;
    use crate::channel::{Channel, PageInfo, Status};
    use crate::controls::{PageControls, Rotation};
    const KEY: PageKey = PageKey { channel: 4, page: 0x100 };
    let mut browser = Browser::new(Frame { left_inset: 0.0, window_buttons: false });
    let mut channel = Channel::empty();
    channel.channel = KEY.channel;
    channel.pages[0] = Some(PageInfo { title: "Rotating".into(), status: Status::Loaded, subpages: 0 });
    browser.set_channel(channel);
    browser.set_remote(RemotePlace { mode: RemoteMode::Docked, x: 0, y: 0 });
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 0);
    browser.wall.zoom(KEY, 0);
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 10_000);
    let last = u16::try_from(neoteletext_core::limits::MAX_SUBPAGES).unwrap();
    let controls = PageControls {
        channel: KEY.channel,
        page: Some(0x100),
        subpages: last,
        chosen: Some(last - 1),
        rotation: Rotation::AsBroadcast,
        ..PageControls::default()
    };
    browser.set_page_controls(controls);
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, WIDTH, HEIGHT, 10_000);
    let place = alloc::format!("{last}/{last}");
    assert!(canvas.texts.iter().any(|(_, text)| *text == place), "the last of {last}: {:?}", canvas.texts);
    browser.take_outputs();
    browser.remote_press(middle(rect_of(&browser, Button::Control(PageControl::SubPage(false)))), 10_000);
    assert_eq!(browser.take_outputs(), [Output::PageControl(PageControl::SubPage(false))]);
    browser.remote_press(middle(rect_of(&browser, Button::Latest)), 10_000);
    assert_eq!(browser.take_outputs(), [Output::PageControl(PageControl::Latest)], "back to the latest");
    browser.set_page_controls(PageControls { rotation: Rotation::Never, ..controls });
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 10_000);
    assert!(!browser.remote.buttons.iter().any(|(button, _)| *button == Button::Latest), "a live channel's has no return");
}

/// REQ-7037 item 6 (TODO-7158): the remote's buttons that stand for keys
/// are decided by the page's table as the keyboard's are. With a table
/// naming only the digit 7 and the red key, those go to the channel; the
/// digit 0 is the remote's own page entry and the green button follows the
/// page's green link, and nothing of either goes to the channel.
#[cfg(feature = "interaction")]
#[test]
fn the_remotes_keys_go_to_the_page_only_when_its_table_names_them() {
    use crate::browser::typing::TypingView;
    use crate::browser::{AskedKey, AskedKeys, KeyNamed};
    use crate::canvas::PageKey;
    use crate::channel::{Channel, PageInfo, Status};
    use neoteletext_input::keys::code;
    const KEY: PageKey = PageKey { channel: 4, page: 0x100 };
    let mut browser = Browser::new(Frame { left_inset: 0.0, window_buttons: false });
    let mut channel = Channel::empty();
    channel.channel = KEY.channel;
    channel.pages[0] = Some(PageInfo { title: "Terminal".into(), status: Status::Loaded, subpages: 0 });
    browser.set_channel(channel);
    browser.set_remote(RemotePlace { mode: RemoteMode::Docked, x: 0, y: 0 });
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 0);
    browser.wall.zoom(KEY, 0);
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 10_000);
    let typing = TypingView {
        channel: KEY.channel,
        page: KEY.page,
        on: true,
        secure: false,
        refused: false,
        cursor: None,
        round_trip_us: None,
        wheel: false,
        keys: true,
    };
    browser.set_typing(typing, 10_000);
    let named = |key: KeyNamed| AskedKey { key, ..AskedKey::EVERY_KEY };
    browser.set_asked_keys(AskedKeys { text: false, keys: alloc::vec![named(KeyNamed::Character('7')), named(KeyNamed::Named(code("ColorF0Red").unwrap()))] });
    browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 10_000);
    browser.take_outputs();
    let terminal = |outputs: &[Output]| outputs.iter().filter(|output| matches!(output, Output::Terminal { .. })).count();
    for button in [Button::Digit('7'), Button::Control(PageControl::Fastext(FastextKey::Red))] {
        assert!(browser.remote_press(middle(rect_of(&browser, button)), 10_000));
        let outputs = browser.take_outputs();
        assert_eq!(terminal(&outputs), 2, "{button:?} is pressed and released on the page: {outputs:?}");
        assert!(!outputs.iter().any(|output| matches!(output, Output::PageControl(_))), "{button:?}: the remote does not act");
    }
    assert!(browser.digits.is_empty(), "the 7 was the page's");
    assert!(browser.remote_press(middle(rect_of(&browser, Button::Digit('0'))), 10_000));
    assert_eq!(terminal(&browser.take_outputs()), 0, "0 is not named");
    assert_eq!(browser.digits, "0", "the remote's own page entry");
    let green = PageControl::Fastext(FastextKey::Green);
    assert!(browser.remote_press(middle(rect_of(&browser, Button::Control(green))), 10_000));
    assert_eq!(browser.take_outputs(), [Output::PageControl(green)], "the green link, and nothing to the channel");
}

/// DEC-8267 items 1 to 3 and renderer parity PAR-32 (TODO-8268): on a
/// page drawn as a picture, Reveal and mix do nothing, from the keyboard
/// or the remote, and the remote draws them so; once the page's program
/// claims Reveal, the keyboard's "?" and the remote's button ask for it,
/// and the remote draws Reveal as a plain button, never lit, since what
/// the program revealed is the program's. Mix still does nothing. Before,
/// Reveal asked for nothing on a picture page whatever its program
/// claimed, and the remote drew it as on a teletext page.
#[cfg(feature = "interaction")]
#[test]
fn reveal_on_a_picture_page_is_the_programs_when_it_claims_it() {
    use crate::browser::scripts::{ScriptRun, ScriptView};
    use crate::canvas::{PageKey, PictureLanguage};
    use crate::channel::{Channel, PageInfo, Status};
    use crate::controls::PageControls;
    use crate::theme::{DIM, WHITE};
    const KEY: PageKey = PageKey { channel: 4, page: 0x100 };
    const NOW: u64 = 10_000;
    for language in [PictureLanguage::Regis, PictureLanguage::Naplps] {
        let mut browser = Browser::new(Frame { left_inset: 0.0, window_buttons: false });
        let mut channel = Channel::empty();
        channel.channel = KEY.channel;
        channel.pages[0] = Some(PageInfo { title: "Quiz".into(), status: Status::Loaded, subpages: 0 });
        browser.set_channel(channel);
        browser.set_remote(RemotePlace { mode: RemoteMode::Docked, x: 0, y: 0 });
        browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 0);
        browser.wall.zoom(KEY, 0);
        // The trusted core says Reveal is on, as it may have been left by
        // the page's teletext before: a picture page never shows it lit.
        browser.set_page_controls(PageControls { channel: KEY.channel, page: Some(KEY.page), subpages: 1, reveal: true, ..PageControls::default() });
        browser.set_regis(KEY, 0, 1, language);
        browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, NOW);
        browser.take_outputs();
        let asked = |browser: &mut Browser| -> Vec<Output> {
            browser.key(Key::Text("?"), Modifiers::default(), NOW);
            browser.key(Key::Text("m"), Modifiers::default(), NOW);
            for control in [PageControl::Reveal, PageControl::Mix] {
                browser.remote_press(middle(rect_of(browser, Button::Control(control))), NOW);
            }
            browser.take_outputs().into_iter().filter(|output| matches!(output, Output::PageControl(_))).collect()
        };
        let drawn = |browser: &mut Browser| {
            let mut canvas = Recorder::new();
            browser.draw(&mut canvas, WIDTH, HEIGHT, NOW);
            let reveal = rect_of(browser, Button::Control(PageControl::Reveal));
            let lit = canvas.fills.iter().any(|(rect, colour)| *rect == reveal && *colour == crate::theme::SELECTED);
            (canvas.coloured_text("Reveal"), canvas.coloured_text("Mix"), lit)
        };
        assert_eq!(asked(&mut browser), [], "{language:?}: no program claims Reveal");
        assert_eq!(drawn(&mut browser), (Some(DIM), Some(DIM), false), "{language:?}");

        let view =
            ScriptView { channel: KEY.channel, page: KEY.page, run: ScriptRun::Running, keys: true, text: false, reveal: true, network: false, late: false };
        browser.set_script_view(view, NOW);
        assert_eq!(asked(&mut browser), [Output::PageControl(PageControl::Reveal), Output::PageControl(PageControl::Reveal)], "{language:?}");
        assert_eq!(drawn(&mut browser), (Some(WHITE), Some(DIM), false), "{language:?}: live, never lit");
    }
}
