//! Requirement 11.6 (REQ-752), REQ-5668 and REQ-1690, TODO-8303: Reload,
//! by Control-R or by entering the address shown again, opens the active
//! tab's channel afresh and lands on the address the address field showed,
//! its page and its sub-page, with the tab's history as it was. The owner,
//! 15 December 2026: "if i hit reloaed it musgt reload the current url".
//!
//! The real window's logic, interface-core's `Browser`, runs beside the
//! trusted core: what the core sends is given to it, it draws a frame, and
//! the page it then has open is reported to the core as the interface
//! reports it. A reloaded channel lists its pages as they come, here page
//! 100 before the page the address names, as the ReGIS demonstration
//! channel's do. On 8d100a3c the window's page alone opened page 100 by
//! itself, the core took it as the viewer's choice, and the tab ended on
//! the page without its sub-page, two history entries later.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::arithmetic_side_effects, clippy::panic, reason = "a test")]

use interface_core::browser::{Browser, Frame, Key, Modifiers, Output};
use interface_core::canvas::{Canvas, PageKey, Style};
use interface_core::controls::PageControl;
use interface_core::geometry::{Point, Rect};
use interface_core::theme::Colour;
use protocol::fetcher::{Entry, FromFetcher};
use protocol::{ToCore, ToInterface};

use super::Core;
use super::test_support::{core_watched, sent_to_interface};

const CHANNEL: &str = "https://reload.invalid/teletext/";
/// The page every channel here lists first.
const FIRST: u16 = 0x100;
/// The page the address names, listed after [`FIRST`].
const NAMED: u16 = 0x302;
/// The sub-page of it some addresses name.
const SUBPAGE: u16 = 2;
/// The window's size, a desktop window's.
const WIDTH: f64 = 1440.0;
const HEIGHT: f64 = 900.0;
/// Rounds of messages and frames before the window and the core must have
/// settled: each round that changes nothing ends it sooner.
const ROUNDS: usize = 8;
/// A character's width and a line's height on the canvas, which paints
/// nothing: the layout needs measures, not these ones.
const CHARACTER_WIDTH: f64 = 8.0;
const LINE_HEIGHT: f64 = 16.0;

/// A canvas that paints nothing and holds no page image.
struct Blank;

impl Canvas for Blank {
    fn fill(&mut self, _: Rect, _: f64, _: Colour) {}
    fn dim(&mut self, _: Rect, _: f32) {}
    fn polygon(&mut self, _: &[Point], _: Colour) {}
    fn push_clip(&mut self, _: Rect) {}
    fn pop_clip(&mut self) {}
    fn gradient(&mut self, _: Rect, _: f64, _: &[(f32, Colour)]) {}
    fn page(&mut self, _: PageKey, _: Rect) -> bool {
        false
    }
    fn screen(&mut self, _: PageKey) -> Option<Colour> {
        None
    }
    fn text(&mut self, _: Rect, _: &str, _: Style, _: Colour) {}
    #[allow(clippy::cast_precision_loss, reason = "a short text's length")]
    fn text_width(&mut self, text: &str, _: Style) -> f64 {
        text.chars().count() as f64 * CHARACTER_WIDTH
    }
    fn line_height(&mut self, _: Style) -> f64 {
        LINE_HEIGHT
    }
}

/// The window: interface-core's browser, the page it last reported open,
/// and its clock.
struct Window {
    browser: Browser,
    opened: Option<PageKey>,
    now: u64,
}

impl Window {
    fn new() -> Self {
        Self { browser: Browser::new(Frame { left_inset: 0.0, window_buttons: false }), opened: None, now: 0 }
    }

    /// Gives the browser what the core sent, as the interface's reader does.
    fn take(&mut self, messages: Vec<ToInterface>) {
        let now = self.now;
        for message in messages {
            match message {
                ToInterface::Tabs { tabs, active } => self.browser.set_tabs(tabs, active),
                ToInterface::Strip(strip) => self.browser.set_strip(strip),
                ToInterface::Channel(channel) => {
                    self.browser.set_channel(channel);
                    self.browser.show_listed(now);
                }
                ToInterface::Page { channel, page, title } => self.browser.add_page(channel, page, title, now),
                ToInterface::Show(key) => self.browser.show(key, now),
                ToInterface::ShowWall(channel) => self.browser.show_wall(channel, now),
                ToInterface::ShowContents(channel) => self.browser.show_contents(channel, now),
                _ => {}
            }
        }
    }

    /// Exchanges messages and frames with the core until neither has
    /// anything more to say.
    fn settle(&mut self, core: &mut Core, written: &std::sync::mpsc::Receiver<Vec<u8>>) {
        for _ in 0..ROUNDS {
            let messages = sent_to_interface(core, written);
            let quiet = messages.is_empty();
            self.take(messages);
            self.now += 20;
            self.browser.draw(&mut Blank, WIDTH, HEIGHT, self.now);
            // The pages on screen, as the interface tells the core of them.
            for output in self.browser.take_outputs() {
                if let Output::Visible(visible) = output {
                    core.intent(ToCore::Visible(visible)).unwrap();
                }
            }
            let opened = self.browser.opened();
            if opened != self.opened {
                self.opened = opened;
                core.intent(ToCore::Opened(opened)).unwrap();
            } else if quiet {
                return;
            }
        }
        panic!("the window and the core did not settle in {ROUNDS} rounds");
    }

    /// Control-R, as the viewer presses it: what the browser makes of it
    /// goes to the core.
    fn control_r(&mut self, core: &mut Core) {
        self.browser.key(Key::Text("r"), Modifiers { command: true, ..Modifiers::default() }, self.now);
        let outputs = self.browser.take_outputs();
        assert_eq!(outputs, [Output::Reload], "Control-R is Reload");
        assert!(core.intent(ToCore::Reload).unwrap());
    }
}

/// How the address was reached.
#[derive(Clone, Copy, Debug)]
enum Reached {
    /// Opened as an address, naming the page and the sub-page.
    AddressWithSubPage,
    /// Opened as an address naming the page alone.
    AddressOfPage,
    /// The page opened as an address, then its sub-page chosen in the
    /// sub-page list.
    SubPageChosen,
}

/// How the viewer reloads.
#[derive(Clone, Copy, Debug)]
enum Reload {
    ControlR,
    /// The address shown entered again (REQ-5668).
    AddressAgain,
}

fn address(core: &Core) -> String {
    core.session.active_tab().unwrap().address().unwrap().text.clone()
}

fn history(core: &Core) -> Vec<String> {
    core.session.active_tab().unwrap().history.iter().map(|visit| visit.address.text.clone()).collect()
}

fn channel(core: &Core) -> u32 {
    core.active_channel().unwrap()
}

/// The channel lists `rounds` of pages, one contents file each, the window
/// and the core settling after each, and the address shown never changes
/// meanwhile.
fn list(window: &mut Window, core: &mut Core, written: &std::sync::mpsc::Receiver<Vec<u8>>, rounds: &[&[u16]], expected: &str, case: &str) {
    for pages in rounds {
        let id = channel(core);
        let entries = pages.iter().map(|&page| Entry::Page { page, title: format!("Page {page:03X}"), subpages: 0 }).collect();
        core.fetched(id, FromFetcher::Contents(entries)).unwrap();
        window.settle(core, written);
        assert_eq!(address(core), expected, "{case}: the address once {pages:03X?} are listed");
        assert_eq!(core.strip().address, expected, "{case}: the strip says it");
    }
}

/// [`FIRST`] listed before [`NAMED`], as the ReGIS demonstration channel
/// lists its pages.
const FIRST_THEN_NAMED: [&[u16]; 2] = [&[FIRST], &[NAMED]];
/// Both listed at once, as a channel whose contents file names them all.
const TOGETHER: [&[u16]; 1] = [&[FIRST, NAMED]];

/// What the tab shows: the page the window has open and the sub-page the
/// core has the decoder show of it.
fn drawn(window: &Window, core: &Core) -> (Option<u16>, Option<u16>) {
    let page = window.opened.map(|key| key.page);
    let subpage = window.opened.and_then(|key| core.controls.view_of(key).subpage);
    (page, subpage)
}

/// A tab opened at `start`, its channel listing its pages as `rounds`
/// says, with the window beside its core.
fn opened_at(start: &str, rounds: &[&[u16]], case: &str) -> (Core, confine::broker::stand_in::StandIn, std::sync::mpsc::Receiver<Vec<u8>>, Window) {
    let (mut core, stand_in, written) = core_watched(start);
    core.send_all().unwrap();
    let mut window = Window::new();
    window.settle(&mut core, &written);
    list(&mut window, &mut core, &written, rounds, start, &format!("{case}, opening"));
    (core, stand_in, written, window)
}

// REQ-1690, TODO-8303: a channel opened at an address, as at the browser's
// start, a typed address or a link from another channel, arrives at the
// page and sub-page it names, whatever page its channel lists first. On
// 8d100a3c `regisdemo/852/0003` became `regisdemo/100`, then
// `regisdemo/852`, three history entries.
#[test]
fn an_address_opened_lands_on_its_page_and_sub_page() {
    for (start, subpage) in [(format!("{CHANNEL}{NAMED:03X}/{SUBPAGE:04}"), Some(SUBPAGE)), (format!("{CHANNEL}{NAMED:03X}"), None)] {
        let (core, _stand_in, _written, window) = opened_at(&start, &FIRST_THEN_NAMED, &start);
        assert_eq!(history(&core), std::slice::from_ref(&start), "{start}: one history entry");
        assert_eq!(drawn(&window, &core), (Some(NAMED), subpage), "{start}: the page and sub-page the address names are drawn");
    }
}

// Requirement 11.6, REQ-5668, TODO-8303: Reload by Control-R or by the
// address shown entered again, at an address naming a sub-page or not,
// reached as an address or by choosing the sub-page, lands where the
// address field said, with the history as it was. On 8d100a3c each case
// with a sub-page ended at the page alone, and every case moved through
// page 100 and added two history entries.
#[test]
fn reload_lands_on_the_address_shown_with_its_page_and_sub_page() {
    for reached in [Reached::AddressWithSubPage, Reached::AddressOfPage, Reached::SubPageChosen] {
        for reload in [Reload::ControlR, Reload::AddressAgain] {
            let case = format!("{reached:?}, {reload:?}");
            let start = match reached {
                Reached::AddressWithSubPage => format!("{CHANNEL}{NAMED:03X}/{SUBPAGE:04}"),
                Reached::AddressOfPage | Reached::SubPageChosen => format!("{CHANNEL}{NAMED:03X}"),
            };
            let (mut core, _stand_in, written, mut window) = opened_at(&start, &TOGETHER, &case);
            let shown = match reached {
                Reached::SubPageChosen => {
                    let id = channel(&core);
                    core.intent(ToCore::PageControl(PageControl::SubPageOf { channel: id, page: NAMED, subcode: SUBPAGE })).unwrap();
                    window.settle(&mut core, &written);
                    format!("{CHANNEL}{NAMED:03X}/{SUBPAGE:04}")
                }
                Reached::AddressWithSubPage | Reached::AddressOfPage => start.clone(),
            };
            let subpage = match reached {
                Reached::AddressWithSubPage | Reached::SubPageChosen => Some(SUBPAGE),
                Reached::AddressOfPage => None,
            };
            assert_eq!(address(&core), shown, "{case}: the address before Reload");
            assert_eq!(drawn(&window, &core), (Some(NAMED), subpage), "{case}: what is drawn before Reload");
            let before = history(&core);
            let channel_before = channel(&core);

            match reload {
                Reload::ControlR => window.control_r(&mut core),
                Reload::AddressAgain => assert!(core.intent(ToCore::Navigate(shown.clone())).unwrap()),
            }
            assert_ne!(channel(&core), channel_before, "{case}: the channel is opened afresh");
            window.settle(&mut core, &written);
            list(&mut window, &mut core, &written, &FIRST_THEN_NAMED, &shown, &format!("{case}, reloading"));
            assert_eq!(address(&core), shown, "{case}: the address after Reload is the one shown before");
            assert_eq!(history(&core), before, "{case}: the history is as it was");
            assert_eq!(drawn(&window, &core), (Some(NAMED), subpage), "{case}: the page and sub-page the address names are drawn");
        }
    }
}
