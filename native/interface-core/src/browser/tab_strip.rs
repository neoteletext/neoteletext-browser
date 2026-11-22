//! The tab strip (`tab-strip.md`, decisions 69 and 102): tabs of one
//! width in a row that slides, with easing, to show the active one; when
//! they overflow, a count of those not shown, which opens the tab
//! filmstrip (`filmstrip.rs`, REQ-6640); a tab dragged along to a new
//! place, which the trusted core decides; and at its right end the
//! browser's version and release stage (decision 123).

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::time::Duration;

use crate::browser::toolbar::{TOOLBAR_HEIGHT, TOOLBAR_TOP};
use crate::browser::{Browser, DropPlace, TabInfo};
use crate::geometry::{Point, Rect};

mod drag;
mod draw;

/// How long a tab's speaker stays shown after its channel last sounded,
/// restarted by each new sound (REQ-7515, the owner, 23 November 2026:
/// "the audio icon must display for 30 seconds after the last time a sound
/// played"): a key click or a chime was gone before the viewer could see
/// which tab made it or reach its speaker to mute it.
pub const SOUND_ICON_HOLD: Duration = Duration::from_secs(30);

/// [`SOUND_ICON_HOLD`] in the interface's milliseconds.
fn sound_icon_hold_milliseconds() -> u64 {
    u64::try_from(SOUND_ICON_HOLD.as_millis()).unwrap_or(u64::MAX)
}

/// What a tab shows of its sound, from [`Browser::tab_sound`]: every place
/// that marks a tab's sound reads it here, so none can say one thing while
/// another says something else (DEC-7516).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabSound {
    /// Unmuted, and its channel has not sounded within the hold: no mark.
    Silent,
    /// Unmuted, and its channel sounds or sounded within [`SOUND_ICON_HOLD`]:
    /// the speaker with waves.
    Sounding,
    /// Muted by the viewer, whether or not it sounds: the crossed speaker.
    Muted,
}

impl TabSound {
    /// Every value, for the tests that hold the places that show it
    /// together.
    pub const ALL: [Self; 3] = [Self::Silent, Self::Sounding, Self::Muted];

    /// Whether the tab shows its speaker without the pointer on it.
    #[must_use]
    pub fn speaker_shown(self) -> bool {
        self != Self::Silent
    }

    /// Whether its speaker is drawn crossed out, and a click on it unmutes.
    #[must_use]
    pub fn muted(self) -> bool {
        self == Self::Muted
    }

    /// The tip of its speaker: what a click on it does.
    #[must_use]
    pub fn speaker_tip(self) -> &'static str {
        if self.muted() { "Unmute this tab" } else { "Mute this tab" }
    }

    /// The words the window title adds after the tab's title, as a web
    /// browser marks it; none for a silent tab.
    #[must_use]
    pub fn title_words(self) -> Option<&'static str> {
        match self {
            Self::Silent => None,
            Self::Sounding => Some("Audio playing"),
            Self::Muted => Some("Muted"),
        }
    }

    /// The mark a menu puts before the tab's title, the speaker as the
    /// strip draws it: empty for a silent tab.
    #[must_use]
    pub fn menu_mark(self) -> &'static str {
        match self {
            Self::Silent => "",
            Self::Sounding => "\u{1F50A} ",
            Self::Muted => "\u{1F507} ",
        }
    }
}

pub(in crate::browser) const STRIP_HEIGHT: f64 = 44.0;
const TAB_TOP: f64 = 6.0;
const TAB_TOP_INACTIVE: f64 = 9.0;
/// Every tab's width, however many there are (decision 102): a tab that
/// shrank as tabs were added moved every other under the pointer.
pub(in crate::browser) const TAB_WIDTH: f64 = 230.0;
const TAB_GAP: f64 = 4.0;
const TAB_TEXT_INSET: f64 = 14.0;
const TAB_CLOSE: f64 = 22.0;
/// A private tab's mark, before its title.
const PRIVATE_MARK: f64 = 10.0;
/// The mark of a tab whose page costs the machine (REQ-6626), before its
/// sound and close buttons.
const COSTLY_MARK: f64 = 8.0;
/// A tab's sound button, before its close button (`tab-strip.md` section 9).
const TAB_SPEAKER: f64 = 24.0;
const NEW_TAB: f64 = 38.0;
const STRIP_MARGIN: f64 = 8.0;
const WINDOW_BUTTON_WIDTH: f64 = 44.0;
const WINDOW_BUTTON_HEIGHT: f64 = 32.0;
const WINDOW_BUTTON_GAP: f64 = 6.0;
/// How far a tab must move with the button held before it is dragged, not
/// chosen: about a finger's tremble.
const DRAG_THRESHOLD: f64 = 4.0;
/// How far below the strip a dragged tab is let go before it leaves the
/// window rather than staying on the strip: a little slack for a hand that
/// drifts while dragging along it.
const TEAR_DISTANCE: f64 = 24.0;
/// The count of tabs that do not fit: "+12".
const COUNT_WIDTH: f64 = 40.0;
/// The line that shows where a dragged tab will go.
const MARKER_WIDTH: f64 = 3.0;
/// The release stage shown after the browser's version (decision 123):
/// the owner's "ensure it says BETA".
const RELEASE_STAGE: &str = "BETA";
/// The room on each side of the version label, which keeps it apart from
/// the new-tab button and the window's own buttons, so that it reads as a
/// label of the strip and not as one of them.
const VERSION_GAP: f64 = 16.0;
/// The least room the tabs keep beside the version label: one tab, the
/// count of the rest and the new-tab button, as `draw_tabs` lays them out
/// when they overflow. With less, the label is left out (decision 123):
/// every tab stays reachable on the strip or through the count.
const LEAST_TABS_ROOM: f64 = TAB_WIDTH + TAB_GAP + COUNT_WIDTH + TAB_GAP * 2.0 + NEW_TAB;

/// A tab being pressed or dragged.
#[derive(Clone, Copy, Debug)]
struct Drag {
    /// The tab's place.
    index: usize,
    /// Where the press was.
    start: Point,
    /// Moved past the threshold: dragged, not chosen.
    moving: bool,
    /// Where it would go if released now.
    target: usize,
}

/// The strip's state in the browser; its slide is the filmstrip's state
/// (REQ-6640 item 11).
#[derive(Debug, Default)]
pub(super) struct TabsUi {
    drag: Option<Drag>,
    /// Where the count was last drawn, and the strip's tabs with the
    /// count, on which the pointer rests to open the filmstrip.
    pub(super) count: Rect,
    pub(super) tabs_area: Rect,
}

/// A coordinate in whole pixels, held within `i32`.
fn whole(value: f64) -> i32 {
    let rounded = libm::round(value).clamp(f64::from(i32::MIN), f64::from(i32::MAX));
    #[expect(clippy::cast_possible_truncation, reason = "rounded and held within i32 above")]
    let whole = rounded as i32;
    whole
}

/// How far the strip's row of tabs is slid to show the active tab whole
/// (REQ-6640 item 8): the least move from `slid` that brings it into a
/// view `view` wide, within the row of `count` tabs, each `step` with its
/// gap.
fn strip_slide(slid: f64, active: usize, count: usize, view: f64, step: f64) -> f64 {
    #[allow(clippy::cast_precision_loss, reason = "a tab's place, below a hundred")]
    let (left, row) = (active as f64 * step, count as f64 * step - TAB_GAP);
    let right = left + TAB_WIDTH;
    let slid = if left < slid {
        left
    } else if right > slid + view {
        right - view
    } else {
        slid
    };
    slid.clamp(0.0, (row - view).max(0.0))
}

/// What lies under a drop (REQ-1700 items 1 to 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropTarget {
    /// The address field, which takes the first file's address.
    Address,
    /// Anywhere else: tabs by this place.
    Tabs(DropPlace),
}

impl Browser {
    /// What lies at `point`, for files dropped there.
    pub fn drop_target(&self, point: Point) -> DropTarget {
        const QUARTERS: f64 = 4.0;
        if self.regions.field_text.contains(point) {
            return DropTarget::Address;
        }
        let tab = self.regions.tabs.iter().find(|tab| tab.tab.contains(point));
        let place = tab.and_then(|tab| {
            let index = u8::try_from(tab.index).ok()?;
            let quarter = tab.tab.width() / QUARTERS;
            Some(if point.x < tab.tab.x0 + quarter {
                DropPlace::Before(index)
            } else if point.x > tab.tab.x1 - quarter {
                DropPlace::After(index)
            } else {
                DropPlace::Replace(index)
            })
        });
        // Over the toolbar they replace the active tab, as a drop on it does.
        let on_toolbar = (TOOLBAR_TOP..TOOLBAR_TOP + TOOLBAR_HEIGHT).contains(&point.y);
        let active = u8::try_from(self.active).ok().filter(|_| on_toolbar).map(DropPlace::Replace);
        DropTarget::Tabs(place.or(active).unwrap_or(DropPlace::NewTabs))
    }
}

impl Browser {
    /// The tabs as the trusted core reports them, and which is active.
    pub fn set_tabs(&mut self, tabs: Vec<TabInfo>, active: usize) {
        let shown = self.tabs.get(self.active).map(|tab| tab.channel);
        self.active = active.min(tabs.len().saturating_sub(1));
        self.tabs = tabs;
        // The field edits the active tab's address, so a change of tab, by
        // any route, ends it; otherwise it goes on showing the other tab's.
        let left = shown.filter(|&shown| self.tabs.get(self.active).map(|tab| tab.channel) != Some(shown));
        if left.is_some() {
            self.stop_editing();
        }
        // The tab left keeps a still of its page (REQ-6640 item 3).
        self.filmstrip_tabs_changed(left);
    }

    /// The channels playing sound, muted or not, as the host's mixers
    /// report at `now`. A channel that stops keeps its tab's speaker for
    /// [`SOUND_ICON_HOLD`] (REQ-7515). Returns whether that changed what
    /// the tabs show.
    pub fn set_sounding(&mut self, sounding: BTreeSet<u32>, now: u64) -> bool {
        let before = self.sound_shown();
        for &stopped in self.sounding.difference(&sounding) {
            self.sound_heard.insert(stopped, now);
        }
        for started in &sounding {
            self.sound_heard.remove(started);
        }
        self.sounding = sounding;
        self.sound_shown() != before
    }

    /// Ends the speaker's hold of each channel that last sounded
    /// [`SOUND_ICON_HOLD`] or longer before `now` (REQ-7515); returns
    /// whether that changed what the tabs show, so the host draws the
    /// window and retitles it without any input.
    pub fn settle_sound(&mut self, now: u64) -> bool {
        let hold = sound_icon_hold_milliseconds();
        let before = self.sound_heard.len();
        self.sound_heard.retain(|_, &mut at| now.saturating_sub(at) < hold);
        self.sound_heard.len() != before
    }

    /// When the first speaker held after its sound ends goes: a frame is
    /// drawn then, without it.
    pub(super) fn sound_hold_deadline(&self, now: u64) -> Option<u64> {
        let hold = sound_icon_hold_milliseconds();
        self.sound_heard.values().map(|&at| at.saturating_add(hold).saturating_sub(now).max(1)).min()
    }

    /// The channels whose tabs show the speaker: sounding, or held.
    fn sound_shown(&self) -> BTreeSet<u32> {
        self.sounding.iter().chain(self.sound_heard.keys()).copied().collect()
    }

    /// What the tab shows of its sound, the one answer the tab strip, the
    /// filmstrip, their tips, the window title and the Dock menu all
    /// follow (REQ-7515, DEC-7516; the owner, 23 November 2026: "all of
    /// that should have the SAME shared logic not be 3 implementations").
    /// A muted tab is muted whether or not it sounds; an unmuted one
    /// sounds while its channel sounds and for [`SOUND_ICON_HOLD`] after.
    #[must_use]
    pub fn tab_sound(&self, tab: &TabInfo) -> TabSound {
        if tab.muted {
            TabSound::Muted
        } else if self.sounding.contains(&tab.channel) || self.sound_heard.contains_key(&tab.channel) {
            TabSound::Sounding
        } else {
            TabSound::Silent
        }
    }

    /// Whether every tab is muted: the mute-all button then unmutes them.
    #[must_use]
    pub fn all_muted(&self) -> bool {
        !self.tabs.is_empty() && self.tabs.iter().all(|tab| tab.muted)
    }

    /// The strip is not on the screen, as in full screen with the strip up:
    /// nothing of it takes the pointer, and with `shut` the filmstrip shuts.
    pub(super) fn tab_strip_forget(&mut self, shut: bool) {
        self.tab_strip.count = Rect::ZERO;
        self.tab_strip.tabs_area = Rect::ZERO;
        if shut {
            self.filmstrip_forget();
        }
    }

    /// Whether a tab is pressed or dragged: the filmstrip then does not
    /// open.
    pub(super) const fn tab_strip_pressed(&self) -> bool {
        self.tab_strip.drag.is_some()
    }

    /// The version label's text (decision 123): the version the trusted
    /// core reports running, which the settings panel and the About panel
    /// show, and the release stage; the stage alone until the trusted core
    /// has reported, which it does as the window opens.
    pub(super) fn version_label(&self) -> String {
        self.running_version().map_or_else(|| String::from(RELEASE_STAGE), |version| format!("{version} {RELEASE_STAGE}"))
    }

    /// The count's tip.
    pub(super) fn tabs_tips(&self, tips: &mut Vec<(Rect, String)>) {
        if self.tab_strip.count != Rect::ZERO {
            tips.push((self.tab_strip.count, String::from("More tabs: rest the pointer on the tabs, or click here, to see them all as pictures")));
        }
    }
}

#[cfg(test)]
mod tests;
