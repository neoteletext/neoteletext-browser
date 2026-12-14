use super::*;
use crate::browser::fixture::{HEIGHT, WIDTH, browser, middle, set_aspect};
use crate::browser::{Key, Modifiers, Output};
use crate::channel::Channel;
use crate::geometry::Point;
use crate::library::BarView;
use crate::test_canvas::{Painted, Recorder};
use alloc::format;

fn draw(browser: &mut Browser, now: u64) -> Recorder {
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, WIDTH, HEIGHT, now);
    canvas
}

/// A browser in full screen since time 0, with the first page open.
fn in_full_screen() -> Browser {
    let (mut browser, _) = browser();
    assert!(browser.toggle_full_screen(0), "the first page on the wall opens");
    assert!(browser.full_screen());
    browser
}

/// Requirement 12.16: the open page alone, the largest it fits at its
/// proportions, centred, with no strip, tabs or panels; how to leave said
/// for three seconds in the margin, never over the page.
#[test]
fn full_screen_shows_the_open_page_alone() {
    let mut browser = in_full_screen();
    let canvas = draw(&mut browser, 1_000);
    assert_eq!(canvas.pages.len(), 1, "one page: {:?}", canvas.pages);
    let (_, image) = canvas.pages[0];
    let centre = middle(image);
    assert!((centre.x - WIDTH / 2.0).abs() < 1.0 && (centre.y - HEIGHT / 2.0).abs() < 1.0, "centred: {image:?}");
    assert!(image.height() > HEIGHT * 0.8 && image.y0 > 0.0, "as tall as the window holds, its screen around it: {image:?}");
    assert_eq!(browser.regions.field, Rect::ZERO, "no toolbar");
    assert!(browser.regions.tabs.is_empty(), "no tabs");
    let notice = canvas.texts.iter().find(|(_, text)| text == NOTICE).map(|(rect, _)| *rect);
    assert!(notice.is_some_and(|rect| rect.x1 <= image.x0), "the notice in the margin beside the page: {notice:?}");
    let later = draw(&mut browser, NOTICE_MILLISECONDS);
    assert!(!later.texts.iter().any(|(_, text)| text == NOTICE), "gone after three seconds");
}

/// REQ-737 item 2: in full screen the page is stretched in width and
/// centred, and a press finds the same cell.
#[test]
fn full_screen_stretches_the_page_in_width() {
    let drawn = |on: bool| {
        let mut browser = in_full_screen();
        set_aspect(&mut browser, on);
        let canvas = draw(&mut browser, 1_000);
        (browser, canvas)
    };
    let ((_, off), (on_browser, on)) = (drawn(false), drawn(true));
    let (off_image, on_image) = (off.pages[0].1, on.pages[0].1);
    assert!((on_image.width() - off_image.width() * 16.0 / 13.0).abs() < 1e-6, "{off_image:?} {on_image:?}");
    assert!((on_image.height() - off_image.height()).abs() < 1e-6, "{off_image:?} {on_image:?}");
    assert!((middle(on_image).x - WIDTH / 2.0).abs() < 1.0, "centred: {on_image:?}");
    let last = Point::new(on_image.x1 - 1.0, on_image.y0 + 1.0);
    assert!(last.x > off_image.x1, "beyond where the raster's proportions end");
    let click = on_browser.wall().cell_at(last).expect("a cell");
    assert_eq!((click.column, click.row), (39, 0));
}

/// Section 2 with REQ-737 item 2: the wider page leaves a window of 1.6 to
/// 1 too little margin for the whole notice, so the way to leave is said in
/// fewer words, still beside the page and never over it.
#[test]
fn the_notice_stays_off_the_corrected_page() {
    /// A window of 2 to 1, whose side margins hold the whole notice.
    const WIDE: f64 = HEIGHT * 2.0;
    let mut browser = in_full_screen();
    set_aspect(&mut browser, true);
    let said = |canvas: &Recorder, words: &str| canvas.texts.iter().find(|(_, text)| text == words).map(|(rect, _)| *rect);
    let narrow = draw(&mut browser, 1_000);
    let (_, image) = narrow.pages[0];
    assert_eq!(said(&narrow, NOTICE), None, "no room beside it: {image:?}");
    assert!(said(&narrow, SHORT_NOTICE).is_some_and(|rect| rect.x1 <= image.x0), "{:?}", said(&narrow, SHORT_NOTICE));
    let mut wide = Recorder::new();
    browser.draw(&mut wide, WIDE, HEIGHT, 1_000);
    let (_, image) = wide.pages[0];
    assert!(said(&wide, NOTICE).is_some_and(|rect| rect.x1 <= image.x0), "beside the page: {:?}", said(&wide, NOTICE));
}

/// Escape leaves, and the page stays open (section 5).
#[test]
fn escape_leaves_full_screen_with_the_page_open() {
    let mut browser = in_full_screen();
    draw(&mut browser, 100);
    let open = browser.wall().zoomed();
    assert!(browser.key(Key::Escape, Modifiers::default(), 200));
    assert!(!browser.full_screen());
    assert_eq!(browser.wall().zoomed(), open, "the same page, open in the window");
    draw(&mut browser, 300);
    assert_ne!(browser.regions.field, Rect::ZERO, "the strip is back");
}

/// Anything that needs the window ends full screen (section 5): a panel
/// of the strip, another tab.
#[test]
fn what_needs_the_window_ends_full_screen() {
    let mut browser = in_full_screen();
    let command = Modifiers { command: true, ..Modifiers::default() };
    browser.key(Key::Text(","), command, 100);
    draw(&mut browser, 100);
    assert!(!browser.full_screen(), "the settings panel");
    let mut browser = in_full_screen();
    let tabs = browser.tabs.clone();
    browser.set_tabs(tabs, 1);
    draw(&mut browser, 100);
    assert!(!browser.full_screen(), "another tab chosen");
    // REQ-1670: a link goes at once, and the window's strip is back for it.
    let mut browser = in_full_screen();
    browser.set_channel(Channel { channel: browser.channel.channel + 1, ..browser.channel.clone() });
    draw(&mut browser, 100);
    assert!(!browser.full_screen(), "another channel in the tab");
    let mut browser = in_full_screen();
    browser.key(Key::Escape, command, 100);
    draw(&mut browser, 100);
    assert!(!browser.full_screen(), "the page closed");
}

/// The strip comes down after the pointer rests half a second at the top
/// edge, and goes when the pointer leaves it; a key the browser keeps
/// shows it for three seconds (section 4).
#[test]
fn the_strip_comes_down_from_the_top_edge() {
    let mut browser = in_full_screen();
    draw(&mut browser, 0);
    browser.pointer_moved(400.0, 1.0, 1_000);
    assert!(!browser.settle(1_000 + EDGE_WAIT_MILLISECONDS - 1) || browser.regions.field == Rect::ZERO);
    draw(&mut browser, 1_000 + EDGE_WAIT_MILLISECONDS - 1);
    assert_eq!(browser.regions.field, Rect::ZERO, "not yet");
    assert!(browser.settle(1_000 + EDGE_WAIT_MILLISECONDS));
    draw(&mut browser, 1_000 + EDGE_WAIT_MILLISECONDS);
    assert_ne!(browser.regions.field, Rect::ZERO, "the strip is down");
    assert!(!browser.tabs_strip_hit_is_page(), "a press there is the strip's");
    browser.pointer_moved(400.0, 600.0, 2_000);
    draw(&mut browser, 2_000);
    assert_eq!(browser.regions.field, Rect::ZERO, "gone when the pointer leaves it");
    browser.key(Key::Text("d"), Modifiers { command: true, ..Modifiers::default() }, 3_000);
    draw(&mut browser, 3_000);
    assert_ne!(browser.regions.field, Rect::ZERO, "a browser key shows it");
    assert!(browser.settle(3_000 + KEY_STRIP_MILLISECONDS));
    draw(&mut browser, 3_000 + KEY_STRIP_MILLISECONDS);
    assert_eq!(browser.regions.field, Rect::ZERO, "for three seconds");
}

/// REQ-785 (requirement 14.5), the spoofing review of 3 November 2026:
/// when the strip comes down in full screen it is drawn over the page, so
/// nothing of the channel's shows through it. Every page image and the
/// page's screen colour come before the strip's fills, and those fills,
/// opaque and across the whole window, cover every row from the top to
/// the strip's end; in the tests' window and in the smallest the
/// interface allows (`MINIMUM_WIDTH` and `MINIMUM_HEIGHT` in
/// `native/interface/src/window.rs`), with the bookmarks bar hidden and
/// shown. On code that drew the strip before the page, the page's screen
/// colour, filling the whole window, would cover the strip.
#[test]
fn the_strip_in_full_screen_is_drawn_over_the_page() {
    const SMALLEST_WIDTH: f64 = 1000.0;
    const SMALLEST_HEIGHT: f64 = 640.0;
    /// While a browser key holds the strip down.
    const DOWN: u64 = 1_000;
    for (width, height) in [(WIDTH, HEIGHT), (SMALLEST_WIDTH, SMALLEST_HEIGHT)] {
        for bar in [false, true] {
            let case = format!("{width} by {height}, bar {bar}");
            let mut browser = in_full_screen();
            browser.set_bar(BarView { shown: bar, ..BarView::default() });
            browser.key(Key::Text("d"), Modifiers { command: true, ..Modifiers::default() }, DOWN);
            let mut canvas = Recorder::new();
            browser.draw(&mut canvas, width, height, DOWN);
            assert!(browser.full_screen(), "{case}: still in full screen");
            assert_ne!(browser.regions.field, Rect::ZERO, "{case}: the strip is down");
            let strip_end = browser.strip_end(DOWN);
            assert!(strip_end > 0.0, "{case}");
            let (last_page, image) = canvas
                .painted
                .iter()
                .enumerate()
                .rev()
                .find_map(|(index, painted)| match *painted {
                    Painted::Page(_, image) => Some((index, image)),
                    Painted::Fill(..) | Painted::Still(..) => None,
                })
                .expect("the page is drawn");
            // The page's screen colour fills the window around it.
            let screen = canvas.painted.iter().position(|painted| matches!(painted, Painted::Fill(rect, _) if rect.y0 <= 0.0 && rect.y1 >= height));
            assert!(screen.is_some_and(|screen| screen < last_page), "{case}: the screen colour before the page: {screen:?}");
            // The rows the fills after the page cover across the whole
            // window, joined.
            let mut rows: Vec<(f64, f64)> = canvas.painted[last_page + 1..]
                .iter()
                .filter_map(|painted| match *painted {
                    Painted::Fill(rect, _) if rect.x0 <= 0.0 && rect.x1 >= width => Some((rect.y0, rect.y1)),
                    _ => None,
                })
                .collect();
            rows.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut covered = 0.0_f64;
            for (top, bottom) in rows {
                if top <= covered {
                    covered = covered.max(bottom);
                }
            }
            assert!(covered >= strip_end, "{case}: the strip's fills after the page {image:?} cover to {covered}, short of the strip's end {strip_end}");
        }
    }
}

/// REQ-764, TODO-2082: with the strip down in full screen its controls have
/// their tips, as they do in the window. On the code before, `draw_tips`
/// listed only the page's links in full screen.
#[test]
fn the_strip_has_its_tips_while_it_is_down() {
    /// Half a second's rest and a little: the tip's delay.
    const REST_MILLISECONDS: u64 = 600;
    let mut browser = in_full_screen();
    draw(&mut browser, 0);
    browser.pointer_moved(400.0, 1.0, 1_000);
    let down = 1_000 + EDGE_WAIT_MILLISECONDS;
    assert!(browser.settle(down));
    draw(&mut browser, down);
    let reload = middle(browser.regions.reload);
    browser.pointer_moved(reload.x, reload.y, down);
    draw(&mut browser, down);
    assert!(browser.tips_settle(down + REST_MILLISECONDS), "a tip waited for");
    assert!(browser.tip_shown().is_some_and(|tip| tip.starts_with("Reload: ")), "{:?}", browser.tip_shown());
    browser.pointer_moved(400.0, 600.0, down + 2 * REST_MILLISECONDS);
    draw(&mut browser, down + 2 * REST_MILLISECONDS);
    assert_eq!(browser.tip_shown(), None, "gone with the strip");
}

impl Browser {
    /// Whether a press at the pointer now would be the page's.
    fn tabs_strip_hit_is_page(&self) -> bool {
        !self.full_screen_press_is_strip(u64::MAX / 2)
    }
}

/// With the strip up, a press where the window's address field was is
/// the page's: nothing unseen takes it.
#[test]
fn a_press_in_full_screen_is_the_page_s() {
    let (mut window, _) = browser();
    let field = window.regions.field;
    let mut browser = in_full_screen();
    draw(&mut browser, 100);
    browser.take_outputs();
    browser.pointer_moved(middle(field).x, middle(field).y, 200);
    browser.pointer_pressed(&mut Recorder::new(), false, 200);
    assert!(!browser.editing, "not the address field");
    assert!(browser.take_outputs().iter().all(|output| matches!(output, Output::Cell(_))), "only the page's cell");
    window.take_outputs();
}

/// A double click on the open page enters full screen; a single click is
/// the page's cell (section 2).
#[test]
fn a_double_click_on_the_open_page_enters_full_screen() {
    let (mut browser, _) = browser();
    let key = browser.wall().visible().first().copied().unwrap();
    browser.wall_mut().zoom(key, 0);
    draw(&mut browser, 1_000);
    let (_, image) = browser.wall().open().expect("the page is open");
    let point = middle(image);
    browser.take_outputs();
    browser.pointer_moved(point.x, point.y, 2_000);
    browser.pointer_pressed(&mut Recorder::new(), false, 2_000);
    browser.pointer_released();
    assert!(!browser.full_screen(), "one click");
    assert!(matches!(browser.take_outputs().as_slice(), [Output::Cell(_)]));
    browser.pointer_pressed(&mut Recorder::new(), false, 2_000 + DOUBLE_CLICK_MILLISECONDS);
    assert!(browser.full_screen(), "a double click");
    browser.leave_full_screen();
    browser.pointer_pressed(&mut Recorder::new(), false, 10_000);
    browser.pointer_pressed(&mut Recorder::new(), false, 10_000 + DOUBLE_CLICK_MILLISECONDS + 1);
    assert!(!browser.full_screen(), "too slow for a double click");
}

/// The pointer hides two seconds after it last moved (section 1).
#[test]
fn the_pointer_hides_when_still() {
    let mut browser = in_full_screen();
    assert!(!browser.pointer_hidden(POINTER_HIDE_MILLISECONDS - 1));
    assert!(browser.pointer_hidden(POINTER_HIDE_MILLISECONDS));
    assert_eq!(browser.frame_interval(0).map(|wait| wait <= POINTER_HIDE_MILLISECONDS), Some(true), "a frame is asked for then");
    browser.pointer_moved(10.0, 500.0, 5_000);
    assert!(!browser.pointer_hidden(5_000), "moving shows it");
    assert!(!(Browser::new(crate::browser::Frame { left_inset: 0.0, window_buttons: false })).pointer_hidden(10_000), "never in the window");
}

/// Section 3 of the design: while keys go to a channel, the trusted badge
/// is drawn whole in the margin, on the display and never over the page,
/// at the sizes full screen takes: a 16 by 10 laptop, a 16 by 9 desktop
/// display, a 16 by 10 high-density laptop and a window taller than it is
/// wide, with the aspect correction off and on (REQ-737). On the code
/// before, a page as tall as the display put the badge in a row below it,
/// past the display's bottom edge.
#[cfg(feature = "interaction")]
#[test]
fn the_keys_badge_is_drawn_whole_beside_the_page_at_full_screen_sizes() {
    use crate::browser::typing::TypingView;
    use crate::theme::ROW_STATUS;
    use alloc::format;
    use alloc::string::String;
    /// A host as long as the channels of the demonstration server's.
    const HOST: &str = "uicomponentsdemo.neoteletext.com";
    let sizes = [(1440.0, 900.0), (1920.0, 1080.0), (2560.0, 1600.0), (700.0, 1000.0)];
    for (width, height) in sizes {
        for corrected in [false, true] {
            let mut browser = in_full_screen();
            set_aspect(&mut browser, corrected);
            browser.strip.identity = HOST.into();
            let key = browser.wall().zoomed().expect("a page open");
            let typing = TypingView {
                channel: key.channel,
                page: key.page,
                on: true,
                secure: false,
                refused: false,
                cursor: None,
                round_trip_us: Some(3_250),
                wheel: false,
                keys: true,
            };
            browser.set_typing(typing, 0);
            // After the notice, and after the label of a page that came to
            // be held at a whole multiple of its actual size at its first
            // drawing (REQ-6387), so that every text drawn is the badge's.
            browser.draw(&mut Recorder::new(), width, height, 0);
            let mut canvas = Recorder::new();
            browser.draw(&mut canvas, width, height, NOTICE_MILLISECONDS);
            let area = Rect::new(0.0, 0.0, width, height);
            let (_, image) = *canvas.pages.last().expect("the page");
            let at = format!("at {width} by {height}, corrected {corrected}");
            let badge = canvas.texts.clone();
            let said: String = badge.iter().map(|(_, text)| text.as_str()).collect();
            if (width, corrected) == (1440.0, true) {
                assert!(badge.len() > 3, "on lines of its own in a margin of 164 points {at}: {badge:?}");
            }
            for part in ["Keys go to", HOST, "3.2 ms", "Not secure"] {
                assert!(said.contains(part), "{part} said {at}: {said:?}");
            }
            for (rect, text) in &badge {
                let drawn = Rect::new(rect.x0, rect.y0, rect.x0 + canvas.text_width(text, ROW_STATUS), rect.y0 + canvas.line_height(ROW_STATUS));
                let on_display = drawn.x0 >= area.x0 && drawn.x1 <= area.x1 && drawn.y0 >= area.y0 && drawn.y1 <= area.y1;
                assert!(on_display, "{text:?} at {drawn:?} is off the display {at}");
                let over_page = drawn.x0 < image.x1 && drawn.x1 > image.x0 && drawn.y0 < image.y1 && drawn.y1 > image.y0;
                assert!(!over_page, "{text:?} at {drawn:?} is over the page {image:?} {at}");
            }
        }
    }
}

/// REQ-7037, REQ-6362: in full screen the notice says to hold Escape only
/// while the keyboard is the page's; while its table asks for no keys and
/// no text, plain Escape is the browser's and the notice says so, and the
/// key leaves full screen. On the code before, the notice said to hold
/// Escape whenever keys went to the channel.
#[cfg(feature = "interaction")]
#[test]
fn the_notice_says_hold_escape_only_while_the_keyboard_is_the_pages() {
    use crate::browser::typing::TypingView;
    for keys in [false, true] {
        let mut browser = in_full_screen();
        let key = browser.wall().zoomed().expect("a page open");
        let typing =
            TypingView { channel: key.channel, page: key.page, on: true, secure: false, refused: false, cursor: None, round_trip_us: None, wheel: false, keys };
        browser.set_typing(typing, 0);
        // REQ-7037: a table that asks for the keyboard here asks for every
        // key, Escape among them.
        browser.set_asked_keys(if keys { crate::browser::AskedKeys::everything() } else { crate::browser::AskedKeys::default() });
        assert_eq!(browser.typing_target(), Some(key), "keys {keys}: keys go to the channel");
        let texts = draw(&mut browser, 1_000).texts;
        let said = |wanted: [&str; 2]| texts.iter().any(|(_, text)| wanted.contains(&text.as_str()));
        if keys {
            assert!(said([TYPING_NOTICE, SHORT_TYPING_NOTICE]), "hold Escape: {texts:?}");
        } else {
            assert!(said([NOTICE, SHORT_NOTICE]) && !said([TYPING_NOTICE, SHORT_TYPING_NOTICE]), "plain Escape: {texts:?}");
            assert_eq!(browser.keyboard_target(), None, "so the interface gives Escape to the browser");
            assert!(browser.key(Key::Escape, Modifiers::default(), 2_000));
            assert!(!browser.full_screen(), "which leaves full screen");
        }
    }
}

/// REQ-6362 item 1: Escape held a second and a half leaves full screen,
/// as it must while keys go to a channel, whose key Escape otherwise is; a
/// shorter press does not, and the notice shows again while it is held.
#[test]
fn escape_held_leaves_full_screen() {
    let mut browser = in_full_screen();
    draw(&mut browser, NOTICE_MILLISECONDS);
    assert!(browser.full_screen_escape(true, 10_000), "the notice comes back");
    assert!(!browser.full_screen_escape(true, 10_030), "a repeat of the held key changes nothing");
    assert_eq!(browser.full_screen_deadline(10_100), Some(ESCAPE_HOLD_MILLISECONDS - 100), "woken when it has been held long enough");
    let held = draw(&mut browser, 10_100);
    assert!(held.texts.iter().any(|(_, text)| text == NOTICE || text == SHORT_NOTICE), "how to leave, said while it is held");
    assert!(!browser.settle(10_000 + ESCAPE_HOLD_MILLISECONDS - 1) || browser.full_screen(), "not yet");
    assert!(browser.full_screen_escape(false, 10_500), "let go early");
    assert!(!browser.settle(10_000 + ESCAPE_HOLD_MILLISECONDS) || browser.full_screen());
    assert!(browser.full_screen(), "a short press leaves nothing");
    browser.full_screen_escape(true, 20_000);
    assert!(browser.settle(20_000 + ESCAPE_HOLD_MILLISECONDS));
    assert!(!browser.full_screen(), "held long enough, it leaves");
    assert!(!browser.full_screen_escape(true, 30_000), "nothing to leave in the window");
}

/// REQ-6362 item 2: where the browser draws its own window buttons, the
/// pointer at the top edge brings an exit button at once, a press on it
/// leaves, and it goes when the pointer leaves its band; where the system
/// draws the window's buttons there is none.
#[test]
fn the_exit_button_comes_at_the_top_edge_where_the_browser_draws_its_buttons() {
    let cross = |canvas: &Recorder| canvas.texts.iter().any(|(_, text)| text == "\u{00D7}");
    let mut browser = in_full_screen();
    browser.frame.window_buttons = true;
    assert!(!cross(&draw(&mut browser, 100)), "none until the pointer is at the top");
    browser.pointer_moved(WIDTH / 2.0, 1.0, 200);
    assert!(cross(&draw(&mut browser, 200)), "at once, before the strip's wait");
    assert!(!browser.pointer_hidden(200 + POINTER_HIDE_MILLISECONDS), "the pointer is not hidden while it shows");
    let button = browser.full_screen.exit;
    assert!((middle(button).x - WIDTH / 2.0).abs() < 1.0 && button.y0 > 0.0, "at the top centre: {button:?}");
    browser.pointer_moved(middle(button).x, EXIT_BAND + 40.0, 300);
    assert!(!cross(&draw(&mut browser, 300)), "gone when the pointer leaves its band");
    browser.pointer_moved(WIDTH / 2.0, 1.0, 400);
    draw(&mut browser, 400);
    let button = middle(browser.full_screen.exit);
    browser.pointer_moved(button.x, button.y, 450);
    browser.pointer_pressed(&mut Recorder::new(), false, 460);
    assert!(!browser.full_screen(), "a press on it leaves full screen");
    // Where the system draws the window's buttons, as macOS does, there is none.
    let mut mac = in_full_screen();
    mac.frame.window_buttons = false;
    mac.pointer_moved(WIDTH / 2.0, 1.0, 200);
    assert!(!cross(&draw(&mut mac, 200)));
}

/// REQ-7037 item 7 (TODO-7158): the notice says to hold Escape exactly when
/// Escape pressed alone is a key the page is given: its table names
/// Escape, or any key; not when it names other keys, Escape only under a
/// modifier, or asks only for text (Escape types nothing).
#[cfg(feature = "interaction")]
#[test]
fn the_notice_says_hold_escape_exactly_when_the_table_names_escape() {
    use crate::browser::typing::TypingView;
    use crate::browser::{AskedKey, AskedKeys, KeyNamed};
    use neoteletext_input::event::CONTROL;
    use neoteletext_input::keys::code;
    let escape = KeyNamed::Named(code("Escape").unwrap());
    let alone = |key: KeyNamed| AskedKey { key, ..AskedKey::EVERY_KEY };
    let cases = [
        ("Escape", AskedKeys { text: false, keys: alloc::vec![alone(escape)] }, true),
        ("any key", AskedKeys { text: false, keys: alloc::vec![AskedKey::EVERY_KEY] }, true),
        ("other keys", AskedKeys { text: false, keys: alloc::vec![alone(KeyNamed::Character('a')), alone(KeyNamed::Named(code("F1").unwrap()))] }, false),
        ("Control-Escape", AskedKeys { text: false, keys: alloc::vec![AskedKey { key: escape, mods_mask: CONTROL, mods_value: CONTROL }] }, false),
        ("text only", AskedKeys { text: true, keys: alloc::vec![] }, false),
    ];
    for (what, asked, hold) in cases {
        let mut browser = in_full_screen();
        let key = browser.wall().zoomed().expect("a page open");
        let typing = TypingView {
            channel: key.channel,
            page: key.page,
            on: true,
            secure: false,
            refused: false,
            cursor: None,
            round_trip_us: None,
            wheel: false,
            keys: true,
        };
        browser.set_typing(typing, 0);
        browser.set_asked_keys(asked);
        let texts = draw(&mut browser, 1_000).texts;
        let said = |wanted: [&str; 2]| texts.iter().any(|(_, text)| wanted.contains(&text.as_str()));
        assert_eq!(said([TYPING_NOTICE, SHORT_TYPING_NOTICE]), hold, "{what}: hold Escape: {texts:?}");
        assert_eq!(said([NOTICE, SHORT_NOTICE]), !hold, "{what}: plain Escape: {texts:?}");
    }
}

/// DEC-8059 item 1 and 3 in full screen: the margin left beside the page
/// is where the wheel steps and the indicator shows; over the page it never
/// does, with the browser's modifier held or not. At the fixture's 1440 by
/// 900 the page leaves a margin either side, with the aspect correction
/// off and on. On c32f6774 the wheel stepped over the page too.
#[test]
fn in_full_screen_the_wheel_steps_only_in_the_margin_beside_the_page() {
    use crate::browser::pointer::wheel_owner::WheelOwner;
    for corrected in [false, true] {
        let mut browser = in_full_screen();
        set_aspect(&mut browser, corrected);
        let image = draw(&mut browser, 1_000).pages[0].1;
        assert!(image.x0 > 0.0 && image.x1 < WIDTH, "corrected {corrected}: a margin each side: {image:?}");
        // The browser's own modifier exists only with typing compiled in
        // (`interaction`); without it there is nothing to hold.
        let modifiers: &[bool] = if cfg!(feature = "interaction") { &[false, true] } else { &[false] };
        for &modifier in modifiers {
            #[cfg(feature = "interaction")]
            browser.set_browser_modifier(modifier);
            let what = format!("corrected {corrected}, modifier held {modifier}");
            browser.pointer_moved(middle(image).x, middle(image).y, 1_000);
            assert!(!matches!(browser.wheel_owner(), WheelOwner::Steps(_)), "{what}: over the page: {:?}", browser.wheel_owner());
            assert!(!matches!(browser.cursor(), crate::browser::Cursor::Wheel(_)), "{what}: no indicator over the page");
            for x in [image.x0 / 2.0, f64::midpoint(image.x1, WIDTH)] {
                browser.pointer_moved(x, middle(image).y, 1_000);
                assert!(matches!(browser.wheel_owner(), WheelOwner::Steps(_)), "{what}: the margin at {x} steps: {:?}", browser.wheel_owner());
            }
        }
    }
}
