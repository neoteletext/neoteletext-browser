//! The pipe between the trusted core and the interface
//! (`architecture.md` section 6.4): what the trusted core tells the
//! interface, and the interface's intents. Each side accepts only the
//! kinds meant for it, so the interface can never send what only the
//! trusted core may say.

mod kinds;
mod pages;
mod strip;
mod tabs;
#[cfg(test)]
mod tests;
mod to_core;
mod to_interface;
mod windows;

use interface_core::browser::{DropPlace, OpenKind, StripState, TabInfo};
use interface_core::canvas::PageKey;
use interface_core::channel::Channel;

#[cfg(feature = "interaction")]
use crate::interaction;
#[cfg(feature = "phone-keyboard")]
use crate::keyboard;
#[cfg(feature = "links")]
use crate::links;
use crate::{console, library, settings, viewer_state};

pub use strip::{problem_code, problem_of};
pub(crate) use tabs::{push_channels, read_channels};
pub use to_core::{read_from_interface, write_to_core};
pub use to_interface::{read_from_core, write_to_interface};

/// A thumbnail's image (REQ-6883): a teletext page image in
/// [`frame`](crate::frame)'s form, as [`ToInterface::Frame`] carries one,
/// or a whole ReGIS picture, as [`ToInterface::Regis`] does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThumbnailImage {
    /// A teletext page, NAPLPS on the raster among them.
    Frame(Vec<u8>),
    /// A ReGIS picture, whole.
    Regis(crate::regis::RegisPicture),
}

/// From the trusted core to the interface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToInterface {
    /// The window's tabs and which is active.
    Tabs {
        /// Every tab, left to right.
        tabs: Vec<TabInfo>,
        /// The index of the active tab.
        active: usize,
    },
    /// What the trusted strip shows, as the trusted core formatted it.
    Strip(StripState),
    /// The active tab's channel: its banks and every page's status.
    Channel(Channel),
    /// One page's new status.
    Page {
        /// The channel.
        channel: u32,
        /// The page number.
        page: u16,
        /// Its title, cleaned.
        title: String,
    },
    /// How many sub-pages a page has, 0 when it has one again: the page
    /// list marks it, and lists its sub-pages by range (decisions 111 and
    /// 112).
    SubPageCount {
        /// The channel.
        channel: u32,
        /// The page number.
        page: u16,
        /// How many, at most the standard's 8,190.
        count: u16,
    },
    /// The rows of a page's sub-pages the interface asked for
    /// ([`ToCore::SubPageRows`]), in the page's order, each title cleaned.
    SubPageRows {
        /// The channel.
        channel: u32,
        /// The page number.
        page: u16,
        /// The number of the request this answers (DEC-6358 item 3).
        request: u16,
        /// The page's count, the first row's place and the rows, at most
        /// [`interface_core::controls::SUBPAGE_ROWS`].
        rows: crate::subpages::SubPageRows,
    },
    /// A page has a new version: the interface shows that it changed.
    Updated {
        /// The channel.
        channel: u32,
        /// The page number.
        page: u16,
    },
    /// One page image, checked and encoded by the trusted core.
    Frame {
        /// Which page.
        key: PageKey,
        /// Counts up with each new image of the page, so an older one never replaces a newer.
        version: u32,
        /// The image, in [`frame`](crate::frame)'s form.
        image: Vec<u8>,
    },
    /// A sub-page drawn by the ReGIS renderer (DEC-6335): its picture,
    /// shown in the page's place until the page's channel closes.
    Regis {
        /// Which page.
        key: PageKey,
        /// The picture.
        picture: crate::regis::RegisPicture,
    },
    /// Whether a numbered drawing a click would act on lies under the
    /// pointer on a page drawn in ReGIS: the pointer is then the hand
    /// (REQ-6374). The interface never sees the pick record.
    RegisOver {
        /// Which page.
        key: PageKey,
        /// A detectable drawing is under the pointer.
        over: bool,
    },
    /// The drawings or objects of a page's picture the keyboard can reach,
    /// in reading order, with their rectangles and whether each is a link
    /// (renderer parity PAR-30), from the pick record the trusted core
    /// alone holds. Sent when they change.
    PictureTargets {
        /// Which page.
        key: PageKey,
        /// The targets, at most [`crate::regis::MAX_PICK_ORIGINS`].
        targets: Vec<crate::regis::PictureTarget>,
    },
    /// A picture of a tab that has no still, for the filmstrip (REQ-6883):
    /// a snapshot of the place the tab shows, drawn by a snapshot decoder
    /// and checked by the trusted core. The interface makes a still of it
    /// and drops the image, and drops it whole for a tab gone or moved.
    Thumbnail {
        /// The tab's channel.
        channel: u32,
        /// The page drawn.
        page: u16,
        /// The sub-page drawn.
        sub: u16,
        /// The image.
        image: ThumbnailImage,
    },
    /// The channels sounding now, muted or not, for the tabs' speakers;
    /// the sound helper says it and the trusted core passes it on
    /// (decision 55).
    Sounding(Vec<u32>),
    /// Open this page of the active channel: a link was followed, an
    /// address named it, or the channel redirected the tab.
    Show(PageKey),
    /// Bring the window to the front: something outside the browser opened
    /// in it (REQ-1703).
    Raise,
    /// Show this channel's wall of pages with no page open: the tab's address
    /// names the wall (REQ-1690 item 5).
    ShowWall(u32),
    /// Show this channel's contents: its wall with no page open and the
    /// overview of its pages open. The tab's address names them (REQ-1693
    /// item 1).
    ShowContents(u32),
    /// About hyperlinks (`hyperlinks.md` section 8.1).
    #[cfg(feature = "links")]
    Link(links::Message),
    /// Whether keys go to the open page's channel, and its cursor
    /// (`interaction.md` section 11).
    #[cfg(feature = "interaction")]
    Typing(interaction::Typing),
    /// The trusted core's word on the open page's program: whether it
    /// runs, holds the keys or has stopped (script-api.md sections 3.1 and
    /// 4.6), for the trusted indications.
    #[cfg(feature = "interaction")]
    Script(interface_core::browser::scripts::ScriptView),
    /// A key the open page's program let through, or did not answer for
    /// in time: its default action is taken (script-api.md section 4.1).
    #[cfg(feature = "interaction")]
    KeyDefault(interaction::script::KeyDefault),
    /// The last input event sent to a channel, with the trusted core's
    /// `--input-trace`, for the open page's row 0.
    #[cfg(feature = "interaction")]
    InputTrace(interaction::TraceLine),
    /// The phone keyboard's panel and state (DOC-2029).
    #[cfg(feature = "phone-keyboard")]
    Phone(keyboard::PhoneView),
    /// A key of the paired phone, which the interface takes as its own.
    #[cfg(feature = "phone-keyboard")]
    PhoneKey(keyboard::PhoneKey),
    /// The settings, for the panel of the trusted strip (requirement
    /// 19.3) and the mixer's sound and volume (requirement 19.4).
    Settings(settings::SettingsView),
    /// Updates, for the settings panel (`installation-and-updates.md`
    /// section 3.4).
    Update(settings::UpdateView),
    /// The browser was started with `--allow-local-ips`: said once, at
    /// the start, the strip's indication in the trusted core's words, at
    /// most [`settings::MAX_LOCAL_ACCESS_TEXT`] bytes (the browser's
    /// DEC-7466 item 3, REQ-7476).
    LocalAccess(String),
    /// New entries for the developer console (requirement 19.9).
    Console(console::ConsoleUpdate),
    /// Lines of the open page's source for the console's Source tab
    /// (REQ-8161, REQ-8167 item 4), cleaned by the trusted core.
    Source(crate::source::SourceUpdate),
    /// What the recording of the open tab's traffic is doing (REQ-6406).
    Recording(console::RecordingView),
    /// The history panel's rows (requirement 20.4).
    History(library::HistoryView),
    /// Suggestions for what is typed in the address field (requirement 20.11).
    Suggestions(library::Suggestions),
    /// The active tab's Back or Forward list (requirement 20.10).
    TabList(library::TabList),
    /// The bookmarks manager's folders and items (requirement 20.17).
    Bookmarks(library::BookmarksView),
    /// The star's popover (requirement 20.16).
    Star(library::StarView),
    /// The bookmarks bar (requirement 20.18).
    Bar(library::BarView),
    /// The window's place and size, restored from the last session
    /// (requirement 20.22).
    Window(library::WindowGeometry),
    /// The list "Channels that know you" (VS-112).
    Known(viewer_state::KnownView),
    /// The open page's controls (`page-controls.md`, decision 67).
    PageControls(interface_core::controls::PageControls),
    /// Where the remote control is, as kept (`remote-control.md`, decision
    /// 68).
    Remote(settings::RemotePlace),
    /// The messages that follow are for this window, until the next
    /// (`multiple-windows.md`); before the first, for the first window.
    Target(u32),
    /// Open a window of this number, at this place if kept.
    OpenWindow {
        /// Its number, never [`NEW_WINDOW`](crate::NEW_WINDOW).
        window: u32,
        /// Its place and size, when kept.
        geometry: Option<library::WindowGeometry>,
    },
    /// Close the window of this number: its tabs are gone.
    CloseWindow(u32),
    /// What the trusted core says of the Tools menu's picture converter
    /// (`docs/picture-tools.md`), for its panel.
    PictureStatus(interface_core::picture::PictureStatus),
    /// The browser is closing: the interface ends.
    Close,
}

/// From the interface to the trusted core. Intents cannot name another
/// channel's address or change what is fetched (requirements 4.5 and 4.7);
/// only strip input, a separate set of message kinds, can navigate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToCore {
    /// The pages now on screen (requirement 9.5).
    Visible(Vec<PageKey>),
    /// A click on one character cell of a page (requirement 12.3).
    Cell {
        /// Which page.
        key: PageKey,
        /// The image of the page that was on screen.
        version: u32,
        /// The cell's column, 0 to 39.
        column: u8,
        /// The cell's row, 0 to 24.
        row: u8,
    },
    /// Switch to the tab at this index.
    SelectTab(u8),
    /// Close the tab at this index.
    CloseTab(u8),
    /// Strip input: move the tab at the first place to the second, as a
    /// drag along the strip asks (`tab-strip.md`, decision 69).
    MoveTab {
        /// Its place now.
        from: u8,
        /// Its place after.
        to: u8,
    },
    /// Open a new tab.
    NewTab,
    /// Strip input: show the file dialog (REQ-1699).
    OpenFile {
        /// What it chooses.
        kind: OpenKind,
        /// The window to place it over, as the chooser reads it, or
        /// nothing. The interface's word: a false one only misplaces it.
        parent: String,
    },
    /// Strip input: the picture panel's choices; the trusted core converts
    /// the chosen picture again with them (`docs/picture-tools.md`).
    Picture(interface_core::picture::PictureChoice),
    /// Strip input: files dropped on a window, each already declared to the
    /// broker (REQ-1700).
    Dropped {
        /// Their paths, at most [`crate::MAX_FILES_AT_ONCE`].
        files: Vec<String>,
        /// Where.
        place: DropPlace,
        /// How many more were dropped than a drop may open, or cannot be
        /// named: the trusted core says so.
        left_out: u16,
    },
    /// Strip input: what macOS asked the application to open, each file
    /// already declared to the broker (REQ-1703 item 3).
    FromSystem(Vec<String>),
    /// The page the user opened, zoomed on the wall, or none: its sounds
    /// play while it is open (the engine's REQ-AUD-012).
    Opened(Option<PageKey>),
    /// Mute the tab at this index, or unmute it.
    MuteTab(u8),
    /// Mute every tab, or unmute every tab.
    MuteAll(bool),
    /// The cell under the pointer or the keyboard's focus, when it is on a
    /// link, or none: the trusted strip shows where it leads.
    #[cfg(feature = "links")]
    Point(Option<links::Spot>),
    /// The control or link under the pointer and whether a button is held
    /// on it, or none: its look (DOC-1947). Nothing goes to the
    /// channel for it.
    #[cfg(feature = "links")]
    Lit(Option<links::Lit>),
    /// Where the pointer is on the open page's ReGIS picture, and whether
    /// it is pressed (REQ-6377).
    RegisPointer(crate::regis::RegisPointer),
    /// The drawing or object of the open page's picture the keyboard's
    /// focus is on, or 0 for none (renderer parity PAR-30): the strip shows
    /// where it leads if it is a link, as for the pointer.
    PictureFocus {
        /// The open page.
        key: PageKey,
        /// The target's number, or 0.
        target: u16,
    },
    /// Enter on the focused picture link (PAR-30): followed under the
    /// rules of a click on it, the dwell time included.
    PictureFollow {
        /// The open page.
        key: PageKey,
        /// The link's drawing or object.
        target: u16,
    },
    /// The tabs of the window whose pictures are at least partly in view
    /// in the open filmstrip and have no still, left to right, at most
    /// [`MAX_TABS`](crate::MAX_TABS); empty when it closes (REQ-6883,
    /// REQ-687's fifth exception). Untrusted: the trusted core drops any
    /// number that is not a tab of the window, keeps only the latest, and
    /// decides alone what is fetched.
    Thumbnails(Vec<u32>),
    /// A page number typed that the open page or the channel links
    /// elsewhere.
    #[cfg(feature = "links")]
    Typed {
        /// The number.
        number: u16,
        /// The open page and its image's version, if a page is open.
        opened: Option<(PageKey, u32)>,
    },
    /// The window gained or lost the keyboard focus.
    #[cfg(any(feature = "links", feature = "interaction"))]
    Focused(bool),
    /// Another part of the browser took the keys or gave them back, the
    /// address field, a panel or a list: while it has them they are not the
    /// open page's, and the channel has `FOCUS_OUT` (REQ-1554).
    #[cfg(feature = "interaction")]
    Editing(bool),
    #[cfg(feature = "interaction")]
    /// The wall of pages shows with no page zoomed: the tab has no page
    /// selected (neoteletext-common's DEC-1538 item 9).
    WallWithoutPage,
    /// The viewer pressed the browser's own key that stops the program of
    /// the active tab's page, which no page can claim (script-api.md
    /// section 4.6; DEC-7282 item 6).
    #[cfg(feature = "interaction")]
    StopScripts,
    /// A key, text, the mouse, a paste or a composition on the open page,
    /// for its channel if it takes input (REQ-INT-130, REQ-INT-132).
    #[cfg(feature = "interaction")]
    Input(interaction::InputIntent),
    /// Strip input: open the phone keyboard's panel, or close it.
    #[cfg(feature = "phone-keyboard")]
    PhonePanel(bool),
    /// Strip input: end the phone keyboard's session.
    #[cfg(feature = "phone-keyboard")]
    PhoneFinish,
    /// Strip input: pair the phone with a PIN rather than by the QR alone
    /// (REQ-1386): sent as the phone panel's kind with its own value.
    #[cfg(feature = "phone-keyboard")]
    PhonePin,
    /// Strip input: an address typed into the trusted strip.
    Navigate(String),
    /// Strip input: go back in the tab's history.
    Back,
    /// Strip input: go forward in the tab's history.
    Forward,
    /// Strip input: bookmark the channel, or remove its bookmark.
    Bookmark,
    /// Strip input: open the home address in the active tab (requirement
    /// 19.6).
    Home,
    /// Strip input: open the active tab's channel afresh, where it is in its
    /// history (requirement 11.2).
    Reload,
    /// Strip input: a change the settings panel asks for (requirement
    /// 19.3).
    ChangeSetting(settings::SettingChange),
    /// The window drew its first frame: a part of the version's health
    /// (`installation-and-updates.md` section 3.2).
    Drawn,
    /// The display's refresh period and the time to the interface's next
    /// composition (page-rules.md RULE-98 item 1): the trusted core passes
    /// it to each decoder, which paints and ticks just before it.
    FramePhase(crate::rules::FramePhase),
    /// The platform's preference for reduced motion (REQ-754), as the
    /// interface reads it when a window opens or gains the focus: the
    /// trusted core tells every decoder, which then moves nothing only the
    /// receiver moves (renderer parity PAR-33).
    ReducedMotion(bool),
    /// Strip input: install the version the settings panel offers
    /// (section 3.4).
    InstallUpdate,
    /// The developer console opened or closed (requirement 19.8).
    Console(bool),
    /// The console's Source tab is shown, or no longer is (REQ-8167 item
    /// 1): the trusted core then asks the active channel's decoder for the
    /// open page's source, or stops.
    ViewSource(bool),
    /// A request of the recording of the open tab's traffic (REQ-6406).
    Recording(console::RecordingRequest),
    /// Strip input: yes to the strip's question of this number.
    #[cfg(feature = "links")]
    Confirm(u32),
    /// Strip input: no to the strip's question of this number.
    #[cfg(feature = "links")]
    Cancel(u32),
    /// Strip input: what the history panel asks for (requirements 20.4 to
    /// 20.9).
    History(library::HistoryRequest),
    /// Strip input: what the bookmarks manager asks for (requirement 20.17).
    Bookmarks(library::BookmarkRequest),
    /// Strip input: what the star's popover asks for (requirement 20.16).
    Star(library::StarRequest),
    /// Strip input: what the bookmarks bar asks for (requirement 20.18).
    Bar(library::BarRequest),
    /// The address field's text, for suggestions (requirement 20.11).
    Suggest(String),
    /// Strip input: open a suggestion, by its number.
    Suggestion {
        /// The suggestion's number.
        number: u32,
        /// In a new tab.
        new_tab: bool,
    },
    /// The active tab's Back or Forward list, asked for (requirement 20.10).
    TabList(bool),
    /// Strip input: move the active tab this many steps back or forward.
    GoTo {
        /// Forward, or back.
        forward: bool,
        /// How many steps, 1 to `library::MAX_STEPS`.
        steps: u8,
    },
    /// Strip input: open a private tab (requirement 20.8).
    NewPrivateTab,
    /// The window moved, was resized, or was maximised or restored, for
    /// the session (requirement 20.21).
    Window(library::WindowGeometry),
    /// Strip input from the viewer's controls of viewer state (VS-109,
    /// VS-112).
    Known(viewer_state::KnownRequest),
    /// Strip input: a key of the open page's controls (decision 67).
    PageControl(interface_core::controls::PageControl),
    /// The sub-page list asks for the rows of a page of the active
    /// channel it scrolled into view (decision 112 item 3): answered by
    /// [`ToInterface::SubPageRows`].
    SubPageRows {
        /// The channel the page is of: a request made of one channel is
        /// never answered from another (DEC-6358 item 3).
        channel: u32,
        /// The page number.
        page: u16,
        /// The rows, at most [`interface_core::controls::SUBPAGE_ROWS`].
        range: crate::subpages::SubPageRange,
        /// The request's number, which the answer carries back.
        request: u16,
    },
    /// The intents that follow are from this window, until the next
    /// (`multiple-windows.md`).
    From(u32),
    /// Strip input: open a new window, private or not.
    NewWindow {
        /// A private window.
        private: bool,
    },
    /// Strip input: move the tab at this place of the window the intent is
    /// from into another window, before the tab at `index` there; to a new
    /// window when `window` is [`NEW_WINDOW`](crate::NEW_WINDOW).
    TabToWindow {
        /// Its place now.
        tab: u8,
        /// The window it moves to.
        window: u32,
        /// Its place there.
        index: u8,
    },
    /// Strip input: close the window the intent is from, and its tabs.
    CloseWindow,
}
