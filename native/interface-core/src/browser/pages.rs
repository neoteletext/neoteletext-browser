//! The channel's pages in the window: the banks, the page chosen by
//! number or in the list, what a page's arrival and update start, and the
//! page the user has opened.

use alloc::string::String;
use alloc::vec::Vec;

use crate::browser::Browser;
use crate::browser::frames::PULSE_LIMIT;
use crate::browser::overview::UPDATE_RING_MILLISECONDS;
use crate::canvas::PageKey;
use crate::channel::{Channel, PAGES_PER_BANK, PageInfo, Status, bank_indices, is_channel_page, page_index, page_number};

use crate::browser::page_list::{ROW_HEIGHT, rows_per_key};

impl Browser {
    /// A channel's banks and pages. A different channel starts at its
    /// first bank; the same channel again keeps the choice.
    pub fn set_channel(&mut self, channel: Channel) {
        if channel.channel != self.channel.channel {
            self.versions.clear();
            self.bank = 0;
            self.selected = None;
            self.list_scroll = 0.0;
            self.wall.to_top();
            self.pulses.clear();
            self.updates.clear();
            self.rings.clear();
            // The lists' rows and the open page's controls were the other
            // channel's (DEC-6358, fault 5).
            self.subpages.another_channel();
            self.page_controls.controls = crate::controls::PageControls::default();
        }
        self.channel = channel;
    }

    /// A page that has just arrived, with its title: it appears in the
    /// banks, the list, the page area and the overview, with the
    /// overview's dot.
    pub fn add_page(&mut self, channel: u32, page: u16, title: String, now: u64) {
        if channel != self.channel.channel {
            return;
        }
        let Some(index) = page_index(page) else { return };
        let overview_open = self.overview_open();
        let Some(slot) = self.channel.pages.get_mut(index) else { return };
        let new = !matches!(slot, Some(info) if info.status == Status::Loaded);
        // A folded or hidden overview keeps no animation; opened, it draws
        // the page as it is.
        if new && overview_open && self.pulses.len() < PULSE_LIMIT {
            self.pulses.push((index, now));
        }
        // The page's count of sub-pages is the directory's, and stays.
        let subpages = slot.as_ref().map_or(0, |info| info.subpages);
        *slot = Some(PageInfo { title, status: Status::Loaded, subpages });
        self.show_pending(channel, page, now);
    }

    /// A page has a new version: it glows, and is marked with its age.
    pub fn page_updated(&mut self, channel: u32, page: u16, now: u64) {
        if channel != self.channel.channel {
            return;
        }
        let Some(index) = page_index(page) else { return };
        self.updates.retain(|&(updated, _)| updated != index);
        self.updates.push((index, now));
        if !self.rings.iter().any(|&(ringed, at)| ringed == index && now.saturating_sub(at) < UPDATE_RING_MILLISECONDS) {
            self.rings.retain(|&(ringed, _)| ringed != index);
            self.rings.push((index, now));
        }
    }

    pub(super) fn updated_at(&self, index: usize) -> Option<u64> {
        self.updates.iter().find(|&&(updated, _)| updated == index).map(|&(_, at)| at)
    }

    pub(super) fn page_key(&self, index: usize) -> Option<PageKey> {
        page_number(index).map(|page| PageKey { channel: self.channel.channel, page })
    }

    /// The trusted core opened `key`: a link was followed, an address named
    /// it, or the channel redirected the tab. The page opens, zoomed. A page
    /// not listed yet opens when it is. A page with a hexadecimal digit,
    /// which only a link reaches and no list holds (REQ-300, REQ-313),
    /// opens at once, with no row of the list chosen: the list holds the
    /// keyable pages alone, and the strip's address names the page.
    pub fn show(&mut self, key: PageKey, now: u64) {
        if key.channel != self.channel.channel {
            return;
        }
        if page_index(key.page).is_none() && is_channel_page(key.page) {
            self.show_when_listed = None;
            self.selected = None;
            if self.wall.zoomed().is_some() {
                self.wall.switch_zoom(key);
            } else {
                self.wall.zoom(key, now);
            }
            return;
        }
        let listed = page_index(key.page).filter(|&index| matches!(self.channel.pages.get(index), Some(Some(_))));
        let Some(index) = listed else {
            self.show_when_listed = Some(key);
            return;
        };
        self.show_when_listed = None;
        self.select_page(index, true);
        if self.wall.zoomed().is_none() {
            self.wall.zoom(key, now);
        }
    }

    /// The page of the channel shown that the trusted core opened and that
    /// is not listed yet, which the page alone waits for.
    pub(super) fn awaited_page(&self) -> Option<PageKey> {
        self.show_when_listed.filter(|key| key.channel == self.channel.channel)
    }

    /// The trusted core's address names the wall of `channel`: no page open.
    pub fn show_wall(&mut self, channel: u32, now: u64) {
        if channel != self.channel.channel {
            return;
        }
        self.show_when_listed = None;
        if self.wall.single() {
            self.toggle_wall(now);
        }
        self.wall.unzoom(now);
    }

    /// The trusted core's address names the contents of `channel`: the
    /// channel's pages laid out, which here are the wall with no page open
    /// and the overview of every page, unfolded.
    pub fn show_contents(&mut self, channel: u32, now: u64) {
        if channel == self.channel.channel {
            self.overview.folded = false;
            self.overview.hidden = false;
        }
        self.show_wall(channel, now);
    }

    /// The channel's list changed: the page the trusted core opened, if it
    /// waited for this.
    pub fn show_listed(&mut self, now: u64) {
        if let Some(key) = self.show_when_listed {
            self.show(key, now);
        }
    }

    /// A page arrived: the page the trusted core opened, if it waited for it.
    fn show_pending(&mut self, channel: u32, page: u16, now: u64) {
        if let Some(key) = self.show_when_listed.filter(|key| key.channel == channel && key.page == page) {
            self.show(key, now);
        }
    }

    pub(super) fn select_page(&mut self, index: usize, reveal: bool) {
        let bank = index / PAGES_PER_BANK;
        if bank != self.bank {
            self.choose_bank(bank);
        }
        self.selected = Some(index);
        if reveal && let Some(key) = self.page_key(index) {
            self.wall.reveal(key);
            // A zoomed area shows the newly chosen page instead.
            if self.wall.zoomed().is_some() {
                self.wall.switch_zoom(key);
            }
        }
        self.reveal_row(index);
    }

    pub(super) fn choose_bank(&mut self, bank: usize) {
        self.bank = bank;
        self.selected = None;
        self.clicked_row = None;
        self.list_reveal = None;
        self.list_scroll = 0.0;
        self.wall.to_top();
    }

    /// Scrolls the list so that page `index`'s row is in view.
    pub(super) fn reveal_row(&mut self, index: usize) {
        // A row the viewer clicked stays where it was clicked: the list
        // does not move under the pointer, then or when its page is shown
        // (REQ-6364). Any other row moved to is brought into view, and the
        // clicked one is then no longer held still.
        if self.clicked_row == Some(index) {
            return;
        }
        self.clicked_row = None;
        // The list as last laid out may be another height than the next
        // frame's, or none before the first: its row is put in view again
        // there (`draw_list`), once the list's height is known (TODO-6757).
        self.list_reveal = Some(index);
        self.scroll_to_row(index);
    }

    /// Scrolls the list as last laid out so that page `index`'s row is in
    /// view; nothing while it has no height, since every row would then
    /// be out of view and the row would be put a row above the list's top.
    pub(super) fn scroll_to_row(&mut self, index: usize) {
        let view = self.regions.list.height();
        if view <= 0.0 {
            return;
        }
        let position = self.bank_pages().iter().position(|&candidate| candidate == index);
        let Some(position) = position else { return };
        #[allow(clippy::cast_precision_loss, reason = "at most 100 rows")]
        let top = position as f64 * ROW_HEIGHT;
        if top < self.list_scroll {
            self.list_scroll = top;
        } else if top + ROW_HEIGHT > self.list_scroll + view {
            self.list_scroll = top + ROW_HEIGHT - view;
        }
    }

    /// The indices of the chosen bank's pages.
    pub(super) fn bank_pages(&self) -> Vec<usize> {
        bank_indices(self.bank).filter(|&index| matches!(self.channel.pages.get(index), Some(Some(_)))).collect()
    }

    /// The page the user has opened, whose sounds play (the engine's
    /// REQ-AUD-012): the zoomed page, or else the page chosen by number or
    /// in the list, as a television goes to the page whose number is typed.
    /// The wall of pages with none zoomed opens none: the tab has no page
    /// selected (neoteletext-common's DEC-1538 item 9).
    #[must_use]
    pub fn opened(&self) -> Option<PageKey> {
        if self.wall_without_page() {
            return None;
        }
        self.wall.zoomed().or_else(|| self.selected.and_then(|index| self.page_key(index)))
    }

    /// Whether the wall of pages shows with no page zoomed in.
    #[must_use]
    pub fn wall_without_page(&self) -> bool {
        !self.wall.single() && self.wall.zoomed().is_none()
    }

    /// The list and the overview follow the zoomed page.
    pub(super) fn follow_zoom(&mut self) {
        if let Some(index) = self.wall.zoomed().and_then(|key| page_index(key.page)) {
            self.selected = Some(index);
            self.reveal_row(index);
        }
    }

    /// The wall of pages, or the open page alone (decision 126); the list
    /// and the overview follow the page shown.
    pub(super) fn toggle_wall(&mut self, now: u64) {
        self.wall.toggle_single(now);
        self.follow_zoom();
    }

    /// With the page alone, the page the wall opened by itself, the first
    /// when none was chosen, becomes the chosen one.
    pub(super) fn follow_single(&mut self) {
        let shown = self.wall.zoomed().and_then(|key| page_index(key.page));
        if self.wall.single() && shown.is_some() && shown != self.selected {
            self.follow_zoom();
        }
    }

    pub(super) fn step_page(&mut self, forward: bool, now: u64) {
        if self.wall.zoomed().is_some() {
            if self.wall.step_zoom(if forward { 1 } else { -1 }, now).is_some() {
                self.follow_zoom();
            }
            return;
        }
        self.step_list(forward);
    }

    /// Chooses the page before or after the chosen one in the list, or the
    /// first when none is chosen; a zoomed area shows it instead.
    pub(super) fn step_list(&mut self, forward: bool) {
        let pages = self.bank_pages();
        let position = self.selected.and_then(|selected| pages.iter().position(|&index| index == selected));
        let next = match (position, forward) {
            (None, _) => pages.first(),
            (Some(position), true) => position.checked_add(1).and_then(|following| pages.get(following)),
            (Some(position), false) => position.checked_sub(1).and_then(|previous| pages.get(previous)),
        };
        if let Some(&index) = next {
            self.select_page(index, true);
        }
    }

    /// Page Up or Page Down: chooses the page one list-height less one row
    /// before or after the chosen one, as [`Browser::step_list`] chooses the
    /// next, staying on the first and the last row (REQ-1758 items 1 to 3).
    pub(super) fn page_through_list(&mut self, forward: bool) {
        let pages = self.bank_pages();
        let rows = rows_per_key(self.regions.list.height());
        let position = self.selected.and_then(|selected| pages.iter().position(|&index| index == selected));
        let next = match (position, forward) {
            (None, _) => pages.first(),
            (Some(position), true) => pages.get(position.saturating_add(rows)).or(pages.last()),
            (Some(position), false) => pages.get(position.saturating_sub(rows)),
        };
        if let Some(&index) = next {
            self.select_page(index, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::fixture::{browser, browser as fixture_browser, press_at};
    use crate::browser::frames::PULSE_MILLISECONDS;
    use crate::browser::{Key, Modifiers};

    /// REQ-1693 item 1: the channel's contents are its wall with no page
    /// open and the overview of its pages open, however the viewer left it.
    #[test]
    fn the_contents_are_the_wall_and_the_overview() {
        let (mut browser, _) = browser();
        browser.overview.folded = true;
        browser.overview.hidden = true;
        browser.show_contents(browser.channel.channel + 1, 0);
        assert!(browser.overview.hidden, "another channel's address changes nothing here");
        browser.show_contents(browser.channel.channel, 0);
        assert!(!browser.overview.folded && !browser.overview.hidden && browser.wall_without_page());
    }

    #[test]
    fn three_digits_choose_a_page_and_a_received_page_pulses() {
        let (mut browser, _) = browser();
        browser.key(Key::Text("4"), Modifiers::default(), 0);
        browser.key(Key::Text("01"), Modifiers::default(), 0);
        assert_eq!(browser.bank, 3);
        assert_eq!(browser.selected, page_index(0x401));
        // Page 402 is not in the test channel: it arrives now.
        browser.add_page(7, 0x402, "New".into(), 100);
        assert!(browser.animating(500));
        assert!(!browser.animating(100 + PULSE_MILLISECONDS));
        assert_eq!(browser.channel.counts().1, 1);
    }

    #[test]
    fn the_opened_page_is_the_zoomed_one_or_else_the_one_chosen() {
        let (mut browser, mut canvas) = browser();
        assert_eq!(browser.opened(), None);
        browser.key(Key::Text("401"), Modifiers::default(), 0);
        // REQ-1554: DEC-1538 item 9, the wall selects nothing, whatever is
        // marked on it.
        assert!(browser.wall_without_page());
        assert_eq!(browser.opened(), None, "the wall opens no page");
        let (key, rect) = browser.wall().shown().next().unwrap();
        press_at(&mut browser, &mut canvas, rect);
        assert!(!browser.wall_without_page());
        assert_eq!(browser.opened(), Some(key), "a zoomed page wins");

        let (mut alone, _) = fixture_browser();
        alone.key(Key::Text("401"), Modifiers::default(), 0);
        alone.toggle_wall(0);
        assert!(!alone.wall_without_page());
        assert_eq!(alone.opened(), Some(PageKey { channel: 7, page: 0x401 }), "with no page zoomed, the chosen one");
    }

    // Requirement 11.6, REQ-1690, TODO-8303: a reloaded channel, like any
    // channel newly opened at an address, lists its pages as they come. The
    // page alone waits for the page the trusted core opened and opens no
    // other by itself: on 8d100a3c it opened the first listed page, which
    // the trusted core took as the viewer's choice, so Reload landed on
    // page 100 and then on the page without its sub-page.
    #[test]
    fn the_page_alone_waits_for_the_page_the_core_opened() {
        use crate::browser::fixture::{HEIGHT, WIDTH};
        use crate::test_canvas::Recorder;
        const RELOADED: u32 = 9;
        let first = PageKey { channel: RELOADED, page: 0x100 };
        let named = PageKey { channel: RELOADED, page: 0x302 };
        let (mut browser, _) = browser();
        browser.toggle_wall(0);
        assert!(browser.wall.single(), "the page alone, as every window starts");
        let mut empty = Channel::empty();
        empty.channel = RELOADED;
        browser.set_channel(empty);
        browser.show(named, 1);
        browser.add_page(RELOADED, first.page, "First".into(), 2);
        browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 3);
        assert_eq!(browser.opened(), None, "the first page listed does not open in the named page's place");
        browser.add_page(RELOADED, named.page, "Named".into(), 4);
        browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 5);
        assert_eq!(browser.opened(), Some(named), "the named page opens when it is listed");

        // With nothing named, the page alone still opens the first page.
        let (mut browser, _) = fixture_browser();
        browser.toggle_wall(0);
        let mut empty = Channel::empty();
        empty.channel = RELOADED;
        browser.set_channel(empty);
        browser.add_page(RELOADED, first.page, "First".into(), 2);
        browser.draw(&mut Recorder::new(), WIDTH, HEIGHT, 3);
        assert_eq!(browser.opened(), Some(first));
    }
}
