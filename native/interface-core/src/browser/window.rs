//! The window's frame: where the banks, the list, the page area and the
//! overview lie below the strip, and the one `draw` that draws every part
//! in its order, the panels and drop-downs over the rest.

use alloc::vec::Vec;

use crate::browser::bookmarks_bar::BAR_HEIGHT;
use crate::browser::list_focus::ListFocus;
use crate::browser::toolbar::{TOOLBAR_HEIGHT, TOOLBAR_TOP};
use crate::browser::{Browser, Output};
use crate::canvas::{Canvas, PageKey, Unpainted};
use crate::channel::{bank_indices, page_number};
use crate::geometry::Rect;
use crate::surface::Surface;
use crate::text::outline;
use crate::theme::{Colour, WINDOW};
use crate::wall::WallPage;

pub(super) const BODY_TOP: f64 = TOOLBAR_TOP + TOOLBAR_HEIGHT + MARGIN;
pub(super) const MARGIN: f64 = 8.0;
const BANKS_WIDTH: f64 = 212.0;
pub(super) const OVERVIEW_HEIGHT: f64 = 176.0;
pub(super) const HEADING_HEIGHT: f64 = 40.0;
pub(super) const PADDING: f64 = 12.0;

impl Browser {
    /// Where the trusted strip ends: below it everything may be a
    /// channel's, above it nothing is. In full screen with the strip up
    /// there is no strip, so nothing is above it.
    #[must_use]
    pub fn strip_end(&self, now: u64) -> f64 {
        if self.full_screen() && !self.full_screen_strip(now) {
            return 0.0;
        }
        BODY_TOP - MARGIN + if self.bar_shown() { BAR_HEIGHT } else { 0.0 }
    }

    /// Draws the whole window; `width` and `height` are logical pixels.
    pub fn draw<C: Canvas + ?Sized>(&mut self, canvas: &mut C, width: f64, height: f64, now: u64) {
        self.drawn_at = now;
        let awaited = self.awaited_page();
        self.wall.await_listing(awaited);
        self.follow_field_drag(canvas);
        self.regions.clear();
        // The page alone (decision 85), unless something needs the window.
        if self.draw_full_screen(canvas, width, height, now) {
            return;
        }
        canvas.fill(Rect::new(0.0, 0.0, width, height), 0.0, WINDOW);
        // The bookmarks bar, when shown, is a row of the strip above the body.
        let body_top = BODY_TOP + if self.bar_shown() { BAR_HEIGHT } else { 0.0 };
        // The docked remote narrows the content (decision 68).
        let right = width - MARGIN - self.remote_docked_width(now);
        self.body = Rect::new(MARGIN, body_top, right, height - MARGIN);
        // The open page's colour is the background of all the window below
        // the strip, and stops where the strip ends: a channel never paints
        // what the browser alone says (REQ-740 items 2 and 3).
        let screen = self.screen_alone(canvas);
        if let Some(screen) = screen {
            canvas.fill(Rect::new(0.0, body_top - MARGIN, width, height), 0.0, screen);
        }
        let surface = screen.map_or(Surface::BROWSER, Surface::on);
        self.ground_ink = surface.ink;
        // The console docks where the overview is, minimised to its tab
        // bar or maximised to all the pages can spare (decision 120); the
        // overview hidden from the View menu gives its room to the pages.
        let overview_height = if self.console.open() {
            self.console_height(body_top, height - MARGIN)
        } else if self.overview.hidden {
            0.0
        } else if self.overview.folded {
            HEADING_HEIGHT
        } else {
            OVERVIEW_HEIGHT
        };
        let overview = Rect::new(MARGIN, height - MARGIN - overview_height, right, height - MARGIN);
        let body_bottom = if overview_height > 0.0 { overview.y0 - MARGIN } else { overview.y0 };
        let banks = Rect::new(MARGIN, body_top, MARGIN + BANKS_WIDTH, body_bottom);
        let list_width = self.list_width(banks.x1 + MARGIN, right);
        let list = Rect::new(banks.x1 + MARGIN, body_top, banks.x1 + MARGIN + list_width, body_bottom);
        let zoom = Rect::new(list.x1 + MARGIN, body_top, right, body_bottom);
        self.redirecting_area = Rect::ZERO;
        self.navigating_area = Rect::ZERO;
        if self.strip.navigating {
            // The whole body is cleared, down to the console when it is
            // open, which is the browser's and shows the navigation's log;
            // nothing of the channel being left is drawn or can be reached
            // (REQ-7164 item 1).
            let cleared = Rect::new(MARGIN, body_top, right, if self.console.open() { body_bottom } else { overview.y1 });
            self.draw_cleared_body(canvas, zoom, cleared, now);
        } else {
            self.place_divider(list);
            self.draw_pages(canvas, zoom, surface, now);
            self.draw_banks(canvas, banks, surface);
            self.draw_list_focus(canvas, banks, ListFocus::Magazines, surface);
            self.draw_list(canvas, list, surface, now);
            self.draw_list_focus(canvas, list, ListFocus::Pages, surface);
            let subpages = self.regions.subpage_list;
            self.draw_list_focus(canvas, subpages, ListFocus::SubPages, surface);
        }
        if self.console.open() {
            self.draw_console(canvas, overview);
            self.draw_console_grabber(canvas, overview, surface);
        } else if !self.overview.hidden && !self.strip.navigating {
            self.draw_overview(canvas, overview, surface, now);
        }
        self.draw_toolbar(canvas, width);
        self.draw_bar(canvas, TOOLBAR_TOP + TOOLBAR_HEIGHT, width);
        self.draw_tab_strip(canvas, width, now);
        self.draw_preview(canvas, width);
        self.draw_remote(canvas, width, height, body_top, now);
        #[cfg(feature = "phone-keyboard")]
        self.draw_phone_panel(canvas);
        self.draw_picture_panel(canvas);
        self.draw_settings_panel(canvas);
        self.draw_history_panel(canvas);
        self.draw_bookmarks_panel(canvas, now);
        self.draw_star_popover(canvas);
        self.draw_filmstrip(canvas, width, now);
        self.draw_tab_drag(canvas);
        self.draw_popups(canvas);
        self.draw_tips(canvas, width, height, now);
        self.draw_drop_arrow(canvas);
        // Pages may have moved under a still pointer: by scrolling, a new
        // size or a zoom.
        self.wall.hover(self.pointer, now);
    }

    /// The screen colour of the one page the page area shows this frame:
    /// none on the wall, before the page has arrived, and while something of
    /// the browser's stands in place of the page, so that nothing of a
    /// channel being left stays on screen (REQ-740 items 5 and 6).
    fn screen_alone<C: Canvas + ?Sized>(&self, canvas: &mut C) -> Option<Colour> {
        if !self.wall.single()
            || !self.strip.redirecting.is_empty()
            || self.strip.navigating
            || self.strip.refused.is_some()
            || self.strip.denied.is_some()
            || self.strip.failed.is_some()
        {
            return None;
        }
        let keys: Vec<PageKey> = self.bank_pages().into_iter().filter_map(|index| self.page_key(index)).collect();
        let selected = self.selected.and_then(|index| self.page_key(index));
        canvas.screen(self.wall.alone_page(&keys, selected)?)
    }

    /// The chosen bank's pages on the wall in `zoom`, with what is drawn
    /// over them; and the pages on screen, told to the trusted core when
    /// they changed.
    fn draw_pages<C: Canvas + ?Sized>(&mut self, canvas: &mut C, zoom: Rect, surface: Surface, now: u64) {
        // A redirect's notice clears the page area: nothing of the channel
        // being left is drawn (REQ-1686 item 5).
        if self.draw_redirecting(canvas, zoom) {
            return;
        }
        self.draw_wall(canvas, zoom, now);
        if self.wall.single() {
            outline(canvas, zoom, surface.rule);
        }
        #[cfg(feature = "links")]
        self.draw_links(canvas);
        #[cfg(feature = "interaction")]
        self.draw_terminal(canvas, now);
        self.draw_held_label(canvas, now);
        #[cfg(feature = "interaction")]
        self.draw_input_trace(canvas);
        // A selection the channel refused: why, in place of the pages.
        self.draw_denied(canvas, zoom);
        // A tab that failed: why, in place of the pages.
        self.draw_failed(canvas, zoom);
        // A refused certificate: its screen in place of the pages.
        self.draw_refusal(canvas, zoom);
        self.report_visible();
    }

    /// The body of a tab going to another channel: `cleared`, all of it
    /// above the console, says so, or a redirect's notice that comes first
    /// does (DEC-7166 item 2).
    fn draw_cleared_body<C: Canvas + ?Sized>(&mut self, canvas: &mut C, zoom: Rect, cleared: Rect, now: u64) {
        if self.draw_redirecting(canvas, cleared) {
            return;
        }
        // The pages are laid out in the page area and not painted: the
        // trusted core hears which of the new channel's are on screen, and
        // so makes ready the page these words wait for (REQ-7164 item 3).
        self.draw_wall(&mut Unpainted::over(canvas), zoom, now);
        self.report_visible();
        self.draw_navigating(canvas, cleared);
    }

    /// The chosen bank's pages on the wall in `zoom`.
    fn draw_wall<C: Canvas + ?Sized>(&mut self, canvas: &mut C, zoom: Rect, now: u64) {
        // The titles are borrowed from the channel while the wall draws:
        // the fields are borrowed apart.
        let (channel, updates) = (&self.channel, &self.updates);
        let pages: Vec<WallPage<'_>> = bank_indices(self.bank)
            .filter_map(|index| {
                let info = channel.pages.get(index)?.as_ref()?;
                let key = PageKey { channel: channel.channel, page: page_number(index)? };
                let updated_at = updates.iter().find(|&&(which, _)| which == index).map(|&(_, at)| at);
                Some(WallPage { key, title: &info.title, updated: updated_at })
            })
            .collect();
        let selected = self.selected.and_then(|index| self.page_key(index));
        self.wall.draw(canvas, zoom, &pages, selected, now);
    }

    /// The pages on screen, told to the trusted core when they changed.
    pub(super) fn report_visible(&mut self) {
        let mut visible = self.wall.visible();
        // The overview's previewed page is on screen too, so the trusted
        // core has it rendered, whichever bank it is in.
        if let Some(key) = self.previewed.and_then(|index| self.page_key(index))
            && !visible.contains(&key)
        {
            visible.push(key);
        }
        if visible != self.visible {
            self.visible.clone_from(&visible);
            self.outputs.push(Output::Visible(visible));
        }
    }
}

#[cfg(test)]
mod tests;
