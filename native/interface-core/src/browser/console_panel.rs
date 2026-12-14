//! The developer console (`settings-home-console-proxy.md` section 3,
//! requirement 19.8): a panel docked at the bottom of the window, in place
//! of the overview, opened by Command-Option-I on macOS and Control-Shift-I
//! elsewhere, with a tab each for the active channel's network exchanges,
//! packets, pages and notices, and a Stats tab of what the active channel
//! has sent and received, and a Source tab of the open page's source
//! (section 3.3, REQ-8161). What it shows is the trusted core's cleaned text, drawn
//! as text and never interpreted. It can pause, which stops it scrolling,
//! and clear; its grabber makes it taller or shorter, and its minimise and
//! maximise buttons fold it to its tab bar or give it all the room the
//! pages can spare (`resize.rs`, decision 120, browser issue #3).

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use crate::browser::{Browser, Output};
use crate::canvas::Style;
use crate::console::{ConsoleEntry, ConsoleTab, ConsoleUpdate, KEPT, Level, MAX_SOURCE_BYTES, MAX_SOURCE_LINES, SourceLine, SourceUpdate, Stat};
use crate::editor::Editor;
use crate::geometry::Rect;
use crate::theme::{RED, WHITE, YELLOW};

mod draw;
mod input;
mod recording;
mod resize;

/// The Log tab's level buttons and its search, as a web browser's console
/// has them (decision 70).
const LEVEL_WIDTH: f64 = 86.0;
const SEARCH_WIDTH: f64 = 220.0;
/// The longest search: a log line's length.
const MAX_SEARCH: usize = crate::console::MAX_ENTRY;
/// The entries held while the console is paused: at most a tab's worth of
/// each tab.
const HELD: usize = KEPT * ConsoleTab::ALL.len();

/// The console's height, in place of the overview, until its grabber is pulled.
const CONSOLE_HEIGHT: f64 = 260.0;
const BAR_HEIGHT: f64 = 34.0;
const TAB_WIDTH: f64 = 120.0;
const BUTTON_WIDTH: f64 = 84.0;
/// Minimise, maximise and close: squares as tall as the bar.
const WINDOW_BUTTON_WIDTH: f64 = BAR_HEIGHT;
const GAP: f64 = 6.0;
const PADDING: f64 = 10.0;
const LINE: f64 = 17.0;
const TIME_WIDTH: f64 = 92.0;
const RADIUS: f64 = 4.0;
const MILLISECONDS_PER_SECOND: u64 = 1000;
/// Entries in a fixed-width face, so packets' bytes line up.
const ENTRY: Style = Style { size: 12.0, monospace: true, bold: false, caps: false };

/// The console's state in the browser.
pub(super) struct ConsoleUi {
    open: bool,
    /// The channel the entries are of.
    channel: Option<u32>,
    entries: [VecDeque<ConsoleEntry>; ConsoleTab::ALL.len()],
    /// While paused, what arrives waits here, so nothing scrolls.
    held: Vec<ConsoleEntry>,
    paused: bool,
    tab: Tab,
    /// Lines scrolled back from the newest.
    back: usize,
    /// The first of the Stats tab's figures in view: how far it is
    /// scrolled down.
    stats_first: usize,
    /// The figures the Stats tab had room for when it was last drawn.
    stats_rows: usize,
    /// The Source tab's lines, as the trusted core sent them, of the page
    /// `source_of` names (channel and page), and their bytes.
    source: Vec<SourceLine>,
    source_of: Option<(u32, u16)>,
    source_bytes: usize,
    /// The first of its lines in view, and the lines it had room for.
    source_first: usize,
    source_rows: usize,
    area: Rect,
    tabs: Vec<(Tab, Rect)>,
    pause: Rect,
    clear: Rect,
    minimise: Rect,
    maximise: Rect,
    close: Rect,
    /// The Log tab's levels not shown, in [`Level::ALL`]'s order.
    hidden: [bool; 3],
    /// Its search, and whether it takes the keys.
    search: Editor,
    searching: bool,
    levels: Vec<(Level, Rect)>,
    search_field: Rect,
    /// The Stats tab's figures, as the trusted core last sent them.
    stats: Vec<Stat>,
    /// Its height as the grabber left it (`resize.rs`).
    height: f64,
    /// Minimised or maximised by its buttons, or at that height.
    sizing: Sizing,
    /// Where the grabber is held, from the console's top edge, while it is pulled.
    grip: Option<f64>,
    /// The recording of the open tab's traffic, as the trusted core last
    /// said (REQ-6406), and its two buttons as last drawn.
    recording: crate::console::RecordingView,
    record_toggle: Rect,
    record_stop: Rect,
}

impl Default for ConsoleUi {
    fn default() -> Self {
        Self {
            open: false,
            channel: None,
            entries: Default::default(),
            held: Vec::new(),
            paused: false,
            tab: Tab::default(),
            back: 0,
            stats_first: 0,
            stats_rows: 0,
            source: Vec::new(),
            source_of: None,
            source_bytes: 0,
            source_first: 0,
            source_rows: 0,
            area: Rect::ZERO,
            tabs: Vec::new(),
            pause: Rect::ZERO,
            clear: Rect::ZERO,
            minimise: Rect::ZERO,
            maximise: Rect::ZERO,
            close: Rect::ZERO,
            hidden: [false; 3],
            search: Editor::new(MAX_SEARCH),
            searching: false,
            levels: Vec::new(),
            search_field: Rect::ZERO,
            stats: Vec::new(),
            height: CONSOLE_HEIGHT,
            sizing: Sizing::Pulled,
            grip: None,
            recording: crate::console::RecordingView::default(),
            record_toggle: Rect::ZERO,
            record_stop: Rect::ZERO,
        }
    }
}

/// The console's height: as the grabber left it, folded to its tab bar by
/// its minimise button, or as tall as the pages allow by its maximise
/// button. Pressed again, either button restores the grabber's height,
/// which neither changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sizing {
    Pulled,
    Minimised,
    Maximised,
}

/// A level's place in [`Level::ALL`].
fn level_index(level: Level) -> usize {
    Level::ALL.iter().position(|each| *each == level).unwrap_or(0)
}

/// A log line's colour: errors red, warnings yellow, as a web browser's.
const fn level_colour(level: Level) -> crate::theme::Colour {
    match level {
        Level::Error => RED,
        Level::Warning => YELLOW,
        Level::Info => WHITE,
    }
}

/// The tab shown: one of the trusted core's entries, the figures, or the
/// open page's source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    Entries(ConsoleTab),
    Stats,
    Source,
}

impl Default for Tab {
    fn default() -> Self {
        Self::Entries(ConsoleTab::Network)
    }
}

/// Every tab, in the order the console shows them.
const TABS: [Tab; ConsoleTab::ALL.len() + 2] = [
    Tab::Entries(ConsoleTab::ALL[0]),
    Tab::Entries(ConsoleTab::ALL[1]),
    Tab::Entries(ConsoleTab::ALL[2]),
    Tab::Entries(ConsoleTab::ALL[3]),
    Tab::Stats,
    Tab::Source,
];

impl ConsoleUi {
    pub(in crate::browser) const fn open(&self) -> bool {
        self.open
    }

    /// Where the console was last drawn.
    #[cfg(test)]
    pub(in crate::browser) const fn area(&self) -> Rect {
        self.area
    }

    /// Where its minimise, maximise and close buttons were last drawn.
    #[cfg(test)]
    pub(in crate::browser) const fn window_buttons(&self) -> [Rect; 3] {
        [self.minimise, self.maximise, self.close]
    }

    fn keep(&mut self, entry: ConsoleEntry) {
        let Some(entries) = self.entries.get_mut(entry.tab.index()) else { return };
        if entries.len() >= KEPT {
            entries.pop_front();
        }
        entries.push_back(entry);
    }

    /// The entries of the tab shown, those the Log tab's levels and search
    /// let through; none on the Stats and Source tabs.
    fn shown(&self) -> Option<Vec<&ConsoleEntry>> {
        let Tab::Entries(tab) = self.tab else { return None };
        let entries = self.entries.get(tab.index())?;
        if tab != ConsoleTab::Log {
            return Some(entries.iter().collect());
        }
        let search = self.search.text().to_lowercase();
        Some(
            entries
                .iter()
                .filter(|entry| !self.hidden.get(level_index(entry.level)).copied().unwrap_or(false))
                .filter(|entry| search.is_empty() || entry.text.to_lowercase().contains(&search))
                .collect(),
        )
    }
}

impl Browser {
    /// What the recording of the open tab's traffic is doing, as the
    /// trusted core says (REQ-6406).
    pub fn set_recording(&mut self, view: crate::console::RecordingView) {
        self.console.recording = view;
    }

    /// Entries the trusted core sent for the console.
    pub fn console_update(&mut self, update: ConsoleUpdate) {
        let console = &mut self.console;
        if update.replace || console.channel != Some(update.channel) {
            console.channel = Some(update.channel);
            console.entries.iter_mut().for_each(VecDeque::clear);
            console.held.clear();
            console.stats.clear();
            console.back = 0;
        }
        // Another channel's source is not this one's.
        if console.source_of.is_some_and(|(channel, _)| Some(channel) != console.channel) {
            console.source_of = None;
            console.source.clear();
            console.source_bytes = 0;
            console.source_first = 0;
        }
        if let Some(stats) = update.stats {
            console.stats = stats;
        }
        for entry in update.entries {
            if console.paused {
                if console.held.len() < HELD {
                    console.held.push(entry);
                }
            } else {
                console.keep(entry);
            }
        }
    }

    /// The open page's source, as the trusted core sent it for the
    /// Source tab (REQ-8161): another page's, or `replace`, starts it
    /// afresh; otherwise the lines are added, within the tab's bounds.
    pub fn source_update(&mut self, update: SourceUpdate) {
        let console = &mut self.console;
        let of = Some((update.channel, update.page));
        if update.replace || console.source_of != of {
            console.source_of = of;
            console.source.clear();
            console.source_bytes = 0;
            console.source_first = 0;
        }
        for line in update.lines {
            let bytes = console.source_bytes.saturating_add(line.text.len());
            if console.source.len() >= MAX_SOURCE_LINES || bytes > MAX_SOURCE_BYTES {
                break;
            }
            console.source_bytes = bytes;
            console.source.push(line);
        }
    }

    /// Whether the console is open.
    #[must_use]
    pub fn console_open(&self) -> bool {
        self.console.open
    }

    /// Its shortcut: the console opens, or closes, and the trusted core
    /// starts or stops sending it.
    pub(in crate::browser) fn toggle_console(&mut self) {
        self.console.open = !self.console.open;
        self.outputs.push(Output::Console(self.console.open));
        // The source is asked only while its tab is shown (REQ-8167).
        if self.console.tab == Tab::Source {
            self.outputs.push(Output::ViewSource(self.console.open));
        }
    }

    /// View Page Source (REQ-8162): the console opens, if it is closed, on
    /// its Source tab.
    pub(in crate::browser) fn view_page_source(&mut self) {
        if !self.console.open {
            self.console.open = true;
            self.outputs.push(Output::Console(true));
            if self.console.tab == Tab::Source {
                self.outputs.push(Output::ViewSource(true));
            }
        }
        self.choose_console_tab(Tab::Source);
    }

    fn choose_console_tab(&mut self, tab: Tab) {
        let before = self.console.tab;
        self.console.tab = tab;
        self.console.back = 0;
        if (before == Tab::Source) != (tab == Tab::Source) {
            self.outputs.push(Output::ViewSource(tab == Tab::Source));
        }
    }

    fn set_paused(&mut self, paused: bool) {
        self.console.paused = paused;
        if !paused {
            for entry in core::mem::take(&mut self.console.held) {
                self.console.keep(entry);
            }
            self.console.back = 0;
        }
    }
}

#[cfg(test)]
mod tests;
