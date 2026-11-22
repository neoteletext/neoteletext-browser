//! Frame timing: whether anything moves at `now`, how often the host
//! should draw while it does, and what waits on time between frames.

use crate::browser::Browser;
use crate::channel::{PAGES, PAGES_PER_BANK};
use crate::wall::{UPDATE_GLOW_MILLISECONDS, UPDATE_MARK_MILLISECONDS};

use crate::browser::overview::UPDATE_RING_MILLISECONDS;

/// How long the dot marking a newly received page lasts.
pub(super) const PULSE_MILLISECONDS: u64 = 900;
/// The dot starts this many times a cell's size and shrinks to nothing.
pub(super) const PULSE_SCALE: f64 = 2.2;
pub(super) const PULSE_LIMIT: usize = PAGES;
/// One refresh of a 60 hertz display.
pub(super) const SMOOTH_FRAME_MILLISECONDS: u64 = 16;
/// Once a second, for the age marks of recent updates.
pub(super) const MARK_FRAME_MILLISECONDS: u64 = 1_000;
/// Ten frames a second: each dot shrinks away in nine steps.
pub(super) const PULSE_FRAME_MILLISECONDS: u64 = 100;

impl Browser {
    /// Whether anything is moving at `now`, so the host should keep drawing.
    #[must_use]
    pub fn animating(&self, now: u64) -> bool {
        self.frame_interval(now).is_some()
    }

    /// How often to draw while something moves, in milliseconds: every
    /// display refresh for the page area's transitions, and ten times a
    /// second for the overview's dots, which need no more.
    #[must_use]
    pub fn frame_interval(&self, now: u64) -> Option<u64> {
        // A held Back or Forward opens its list at its time; Undo ends.
        let deadline = self
            .hold_deadline(now)
            .into_iter()
            .chain(self.bookmarks_deadline(now))
            .chain(self.tips_deadline(now))
            .chain(self.filmstrip_deadline(now))
            .chain(self.full_screen_deadline(now))
            .chain(self.wheel_blink_deadline(now))
            .chain(self.subpages_deadline(now))
            .chain(self.held_label_deadline(now))
            .chain(self.digits_deadline(now))
            .chain(self.sound_hold_deadline(now))
            .min();
        // A move still under way when the last frame was drawn wants one
        // more frame, drawn at its end: the host asks after drawing, and
        // a move that ended in between would otherwise be left short of
        // its end until something else is drawn (DEC-6920 item 6: the
        // filmstrip's picture alone, left a fraction of a pixel short of
        // its slide out, moved when the row appeared).
        let moving = |at: u64| self.wall.animating(at) || self.remote_animating(at) || self.filmstrip_animating(at);
        if moving(now) || moving(self.drawn_at) {
            Some(SMOOTH_FRAME_MILLISECONDS)
        } else {
            // A deadline far off, as a speaker held for half a minute,
            // must not hold back the frames of what moves meanwhile.
            deadline.into_iter().chain(self.idle_frame_interval(now)).min()
        }
    }

    /// How often to draw for what moves slowly while nothing on the page
    /// area does: the dots, the glows and the age marks.
    fn idle_frame_interval(&self, now: u64) -> Option<u64> {
        // An update glows and is marked with its age where its page is
        // drawn: on the wall and in the list, which show the bank. The
        // overview's ring bursts for every page, while the overview shows.
        let in_bank = |index: usize| index / PAGES_PER_BANK == self.bank;
        let since_update =
            |limit: u64, everywhere: bool| self.updates.iter().any(|&(index, at)| (everywhere || in_bank(index)) && now.saturating_sub(at) < limit);
        let rings = self.overview_open() && !self.console.open();
        if self.pulses.iter().any(|&(_, start)| now.saturating_sub(start) < PULSE_MILLISECONDS)
            || since_update(UPDATE_GLOW_MILLISECONDS, false)
            || (rings && since_update(UPDATE_RING_MILLISECONDS, true))
        {
            Some(PULSE_FRAME_MILLISECONDS)
        } else if since_update(UPDATE_MARK_MILLISECONDS, false) {
            // The "Updated 12s" marks count whole seconds.
            Some(MARK_FRAME_MILLISECONDS)
        } else {
            #[cfg(feature = "interaction")]
            return self.terminal_frame_interval();
            #[cfg(not(feature = "interaction"))]
            None
        }
    }

    /// Advances what waits on time; returns whether anything changed.
    pub fn settle(&mut self, now: u64) -> bool {
        let before = self.pulses.len();
        self.pulses.retain(|&(_, start)| now.saturating_sub(start) < PULSE_MILLISECONDS);
        let updates = self.updates.len();
        self.updates.retain(|&(_, at)| now.saturating_sub(at) < UPDATE_MARK_MILLISECONDS);
        self.rings.retain(|&(_, at)| now.saturating_sub(at) < UPDATE_RING_MILLISECONDS);
        let held = self.settle_hold(now);
        let tipped = self.tips_settle(now);
        let paneled = self.filmstrip_settle(now);
        let full_screen = self.full_screen_settle(now);
        let blinked = self.wheel_blink_settle(now);
        let forgotten = self.digits_settle(now);
        self.pulses.len() != before || self.updates.len() != updates || held || tipped || paneled || full_screen || blinked || forgotten
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::fixture::{HEIGHT, WIDTH, browser};
    use crate::wall::ZOOM_MILLISECONDS;

    /// An update glows and is marked with its age where its page is drawn,
    /// the wall and the list, which show one bank: a page of another bank
    /// asks for frames only while its ring bursts in the overview. Before
    /// this, any update anywhere drew the whole window ten times a second
    /// for three seconds and once a second for a minute.
    #[test]
    fn an_update_in_another_bank_asks_for_frames_only_while_its_ring_bursts() {
        let (mut browser, _) = browser();
        assert_eq!(browser.bank, 0);
        browser.page_updated(7, 0x401, 100);
        assert_eq!(browser.frame_interval(200), Some(PULSE_FRAME_MILLISECONDS), "the ring in the overview");
        assert_eq!(browser.frame_interval(100 + UPDATE_RING_MILLISECONDS), None, "nothing of it is on screen");
        browser.page_updated(7, 0x101, 100);
        assert_eq!(browser.frame_interval(100 + UPDATE_RING_MILLISECONDS), Some(PULSE_FRAME_MILLISECONDS), "the glow on the wall");
        assert_eq!(browser.frame_interval(100 + UPDATE_GLOW_MILLISECONDS), Some(MARK_FRAME_MILLISECONDS), "the age mark on the wall");
        assert_eq!(browser.frame_interval(100 + UPDATE_MARK_MILLISECONDS), None, "the mark has gone");
    }

    /// A speaker held for 30 seconds after its sound (REQ-7515) waits
    /// for its end without holding back the frames of an update's glow
    /// meanwhile: the nearer of the two is asked for. Before, any wait
    /// came first, and the glow would have stood still for half a minute.
    #[test]
    fn a_held_speaker_s_wait_does_not_hold_back_an_update_s_glow() {
        let (mut browser, _) = browser();
        browser.set_sounding(alloc::collections::BTreeSet::from([8]), 0);
        browser.set_sounding(alloc::collections::BTreeSet::new(), 0);
        browser.page_updated(7, 0x101, 100);
        assert_eq!(browser.frame_interval(200), Some(PULSE_FRAME_MILLISECONDS), "the glow on the wall");
    }

    /// The frame that ends a zoom is drawn even when the zoom's time ran
    /// out between two frames. Before, the host was asked for frames only
    /// while the zoom moved at the moment it asked, so a frame drawn just
    /// short of the end was the last: the page stayed a step short of
    /// open over the dimmed wall, its links neither shown nor followed,
    /// until something else drew the window (seen in the Windows virtual
    /// machine, where a click on a page's link was refused as unshown).
    #[test]
    fn a_zoom_drawn_short_of_its_end_asks_for_the_frame_that_ends_it() {
        let (mut browser, mut canvas) = browser();
        let (key, _) = browser.wall().shown().next().unwrap();
        browser.wall_mut().zoom(key, 0);
        let short = ZOOM_MILLISECONDS - SMOOTH_FRAME_MILLISECONDS / 2;
        browser.draw(&mut canvas, WIDTH, HEIGHT, short);
        assert_eq!(browser.wall().open(), None, "short of the end, the page is not open");
        let next = short + SMOOTH_FRAME_MILLISECONDS;
        assert_eq!(browser.frame_interval(next), Some(SMOOTH_FRAME_MILLISECONDS), "the zoom's last frame is still to be drawn");
        browser.draw(&mut canvas, WIDTH, HEIGHT, next);
        assert_eq!(browser.wall().open().map(|(open, _)| open), Some(key), "the page is open");
        assert_eq!(browser.frame_interval(next), None, "at rest");
    }
}
