//! What the user did, for the host to send on or act on: the browser's
//! outputs (design section 5.2), and the actions the window itself asks
//! its host for.

use alloc::string::String;
use alloc::vec::Vec;

use crate::canvas::PageKey;
use crate::wall::CellClick;

/// Something the window itself should do, for the host to carry out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowAction {
    /// Move the window: a press on the empty tab strip.
    Drag,
    /// Minimise the window.
    Minimise,
    /// Maximise the window, or restore it.
    Maximise,
    /// Close the window.
    Close,
}

/// What the file dialog is asked to choose (REQ-1699).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenKind {
    /// A file to open as a channel.
    File,
    /// A folder of page files to open as a channel.
    Folder,
    /// A bookmarks file to import.
    Bookmarks,
    /// A picture to convert to a teletext page (the Tools menu,
    /// `docs/picture-tools.md`).
    Picture,
    /// Where to save the converted page as a TTI page file.
    SavePictureTti,
    /// Where to save the converted page as T42 packets.
    SavePictureT42,
    /// Where to save the converted picture written in ReGIS (renderer
    /// parity PAR-36 item 2).
    SavePictureRegis,
    /// Where to save the converted picture written in NAPLPS.
    SavePictureNaplps,
    /// A ReGIS font for alphabet 0 of every picture (renderer parity
    /// PAR-35).
    RegisFont,
    /// A NAPLPS stroke font for every picture.
    NaplpsFont,
}

/// Where dropped files go (REQ-1700).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropPlace {
    /// On the page: new tabs after the last, the current tab left alone.
    NewTabs,
    /// Over the left quarter of the tab at this index.
    Before(u8),
    /// Over the middle half of the tab at this index, which they replace.
    Replace(u8),
    /// Over the right quarter of the tab at this index.
    After(u8),
}

/// What the user did, for the host to send on or act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// The pages now on screen (requirement 9.5).
    Visible(Vec<PageKey>),
    /// A click on a cell of the zoomed page.
    Cell(CellClick),
    /// Switch to the tab at this index.
    SelectTab(usize),
    /// Close the tab at this index.
    CloseTab(usize),
    /// Open a new tab.
    NewTab,
    /// Strip input: show the file dialog.
    OpenFile(OpenKind),
    /// Strip input: the picture panel's choices changed; the trusted core
    /// converts the chosen picture again with them.
    Picture(crate::picture::PictureChoice),
    /// Strip input: an address typed into the trusted strip.
    Navigate(String),
    /// Go back in the tab's history.
    Back,
    /// Go forward in the tab's history.
    Forward,
    /// Bookmark the channel, or remove its bookmark.
    Bookmark,
    /// Strip input: open the home address (requirement 19.6).
    Home,
    /// Strip input: open the tab's channel afresh (requirement 11.2).
    Reload,
    /// Stop the program of the active tab's page: the browser's own key
    /// for it was pressed (script-api.md section 4.6).
    #[cfg(feature = "interaction")]
    StopScripts,
    /// Strip input: a key of the open page's controls (decision 67).
    PageControl(crate::controls::PageControl),
    /// The sub-page list asks for the rows of `page` from place `first`,
    /// `count` of them, at most [`crate::controls::SUBPAGE_ROWS`]: those
    /// it scrolled into view (decision 112 item 3).
    SubPageRows {
        /// The channel the page is of (DEC-6358 item 3).
        channel: u32,
        /// The page.
        page: u16,
        /// The first row's place, from 0.
        first: u16,
        /// How many.
        count: u16,
        /// The request's number, which its answer carries back.
        request: u16,
    },
    /// Strip input: move a tab from one place to another (decision 69).
    MoveTab {
        /// Its place now.
        from: usize,
        /// Its place after.
        to: usize,
    },
    /// Strip input: what the history panel asks for (requirement 20.4).
    History(crate::library::HistoryRequest),
    /// Strip input: what the viewer's controls of viewer state ask for
    /// (VS-109, VS-112).
    Known(crate::viewer_state::KnownRequest),
    /// Strip input: what the bookmarks manager asks for (requirement 20.17).
    Bookmarks(crate::library::BookmarkRequest),
    /// Strip input: what the star's popover asks for (requirement 20.16).
    Star(crate::library::StarRequest),
    /// Strip input: what the bookmarks bar asks for (requirement 20.18).
    Bar(crate::library::BarRequest),
    /// The address field's text, for suggestions (requirement 20.11).
    Suggest(String),
    /// Strip input: open a suggestion, by its number.
    Suggestion {
        /// The suggestion's number.
        number: u32,
        /// In a new tab.
        new_tab: bool,
    },
    /// Back's or Forward's list, asked for (requirement 20.10).
    TabList(bool),
    /// Strip input: go this many steps back or forward.
    GoTo {
        /// Forward, or back.
        forward: bool,
        /// How many steps.
        steps: u8,
    },
    /// Put this text on the system's clipboard: the loopback exemption's
    /// command, from the settings panel's Copy (TODO-1251).
    Copy(String),
    /// Strip input: open a private tab (requirement 20.8).
    NewPrivateTab,
    /// Strip input: open a new window, private or not
    /// (`multiple-windows.md`).
    NewWindow {
        /// A private window.
        private: bool,
    },
    /// Strip input: a tab dragged off the strip and let go at this point
    /// of the window, in whole logical pixels, which may be outside it:
    /// into the window there, or a new one.
    TabOut {
        /// The tab's place.
        index: usize,
        /// Where it was let go, right of the window's left edge.
        x: i32,
        /// And below its top.
        y: i32,
    },
    /// Strip input: move the active tab into a new window.
    TabToNewWindow,
    /// Strip input: a change the settings panel asks for (requirement 19.3).
    Setting(crate::settings::SettingChange),
    /// Strip input: install the version the settings panel offers
    /// (`installation-and-updates.md` section 3.4).
    InstallUpdate,
    /// The developer console opened or closed (requirement 19.8).
    Console(bool),
    /// The console's Source tab shown or not: the trusted core asks the
    /// open page's source only while it is (REQ-8161, REQ-8167).
    ViewSource(bool),
    /// A request of the recording of the open tab's traffic (REQ-6406).
    Recording(crate::console::RecordingRequest),
    /// Mute the tab at this index, or unmute it.
    MuteTab(usize),
    /// The channels of the tabs whose pictures are in view in the open
    /// filmstrip and have no still, left to right; empty when it closes
    /// (REQ-6883).
    Thumbnails(Vec<u32>),
    /// Mute every tab, or unmute every tab.
    MuteAll(bool),
    /// Something the window should do.
    Window(WindowAction),
    /// Whether text input, including input methods, goes to the address field.
    TextInput(bool),
    /// The keyboard's focus is on this drawing or object of the open page's
    /// picture, or on none (0): the trusted strip shows where it leads if
    /// it is a link (renderer parity PAR-30).
    PictureFocus {
        /// The open page.
        key: PageKey,
        /// The target's number, or 0.
        target: u16,
    },
    /// Enter on the focused picture link (PAR-30).
    PictureFollow {
        /// The open page.
        key: PageKey,
        /// The link's number.
        target: u16,
    },
    /// The pointer or the keyboard's focus is on this cell of a link, or on
    /// no link: the trusted strip shows where it leads.
    #[cfg(feature = "links")]
    Point(Option<crate::links::LinkCell>),
    /// The control or link under the pointer, and whether a button is
    /// held on it, or none: its look, which the trusted core has the
    /// decoder draw (DOC-1947).
    #[cfg(feature = "links")]
    Lit(Option<crate::links::Lit>),
    /// Where the pointer is on the open page's ReGIS picture, and whether
    /// it is pressed (REQ-6377), for the trusted core, which alone knows
    /// what is drawn there.
    RegisPointer(crate::regis::RegisPointer),
    /// A page number typed that the open page or the channel links
    /// elsewhere.
    #[cfg(feature = "links")]
    Typed {
        /// The number.
        number: u16,
        /// The open page and its image's version, if a page is open.
        opened: Option<(PageKey, u32)>,
    },
    /// Strip input: yes to the strip's question of this number.
    #[cfg(feature = "links")]
    Confirm(u32),
    /// Strip input: no to the strip's question of this number.
    #[cfg(feature = "links")]
    Cancel(u32),
    /// Input on the open page, whose channel takes it (REQ-INT-132): an
    /// intent, which the trusted core encodes.
    #[cfg(feature = "interaction")]
    Terminal {
        /// The open page.
        key: PageKey,
        /// What the viewer did.
        intent: crate::input::Intent,
    },
    /// Strip input: the phone keyboard's panel opened, or closed.
    #[cfg(feature = "phone-keyboard")]
    PhonePanel(bool),
    /// Strip input: end the phone keyboard's session.
    #[cfg(feature = "phone-keyboard")]
    PhoneFinish,
    /// Pair the phone with a PIN (REQ-1386).
    #[cfg(feature = "phone-keyboard")]
    PhonePin,
}
