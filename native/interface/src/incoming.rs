//! What reaches the window's thread: the trusted core's messages as the
//! reader thread hands them over, and the user's choices from the Dock
//! menu and the menu bar.

use std::collections::BTreeSet;

use dock_menu::{Choice, MenuItem};
use interface_core::browser::{StripState, TabInfo};
use interface_core::canvas::PageKey;
use interface_core::channel::Channel;
use interface_core::library::WindowGeometry;

/// The trusted core's views of history and bookmarks.
pub enum Library {
    /// The history panel's rows.
    History(interface_core::library::HistoryView),
    /// The list "Channels that know you" (VS-112).
    Known(interface_core::viewer_state::KnownView),
    /// Suggestions for the address field.
    Suggestions(interface_core::library::Suggestions),
    /// The active tab's Back or Forward list.
    TabList(interface_core::library::TabList),
    /// The bookmarks manager.
    Bookmarks(interface_core::library::BookmarksView),
    /// The star's popover.
    Star(interface_core::library::StarView),
    /// The bookmarks bar.
    Bar(interface_core::library::BarView),
    /// The open page's controls.
    PageControls(interface_core::controls::PageControls),
    /// Where the remote control is.
    Remote(interface_core::settings::RemotePlace),
}

/// What the reader thread hands to the window's thread.
pub enum Incoming {
    /// The window's tabs, and the index of the active one.
    Tabs(Vec<TabInfo>, usize),
    /// What the trusted strip shows.
    Strip(StripState),
    /// The active tab's channel.
    Channel(Channel),
    /// How many sub-pages a page has, 0 when it has one again.
    SubPageCount {
        /// The channel.
        channel: u32,
        /// The page.
        page: u16,
        /// How many.
        count: u16,
    },
    /// Rows of a page's sub-pages the sub-page list asked for.
    SubPageRows {
        /// The channel.
        channel: u32,
        /// The page.
        page: u16,
        /// The number of the request this answers.
        request: u16,
        /// The page's count, the first row's place and the rows.
        rows: protocol::subpages::SubPageRows,
    },
    /// A page arrived, or its status changed.
    Arrived {
        /// The channel.
        channel: u32,
        /// The page number.
        page: u16,
        /// Its title, cleaned.
        title: String,
    },
    /// A page has a new version.
    Updated {
        /// The channel.
        channel: u32,
        /// The page number.
        page: u16,
    },
    /// The picture of a page drawn in ReGIS (DEC-6335).
    Regis {
        /// Which page.
        key: PageKey,
        /// The picture.
        picture: protocol::regis::RegisPicture,
    },
    /// Whether a drawing a click would act on is under the pointer on a
    /// page's ReGIS picture (REQ-6374).
    RegisOver {
        /// Which page.
        key: PageKey,
        /// One is.
        over: bool,
    },
    /// A page's picture targets, for the keyboard (renderer parity
    /// PAR-30).
    PictureTargets {
        /// Which page.
        key: PageKey,
        /// The targets, in reading order.
        targets: Vec<protocol::regis::PictureTarget>,
    },
    /// A tab's picture for the filmstrip (REQ-6883), from a snapshot.
    Thumbnail {
        /// The tab's channel.
        channel: u32,
        /// The page drawn.
        page: u16,
        /// The sub-page drawn.
        sub: u16,
        /// The image.
        image: protocol::ThumbnailImage,
    },
    /// A page image.
    Page {
        /// Which page.
        key: PageKey,
        /// Counts up with each new image of the page.
        version: u32,
        /// In `protocol::frame`'s form, read on the window's thread against
        /// the frame of the page it holds.
        image: Vec<u8>,
    },
    /// Open this page of the active channel.
    Show(PageKey),
    /// Show this channel's wall of pages with no page open.
    ShowWall(u32),
    /// Show this channel's contents.
    ShowContents(u32),
    /// Bring the window to the front.
    Raise,
    /// About hyperlinks.
    #[cfg(feature = "links")]
    Link(protocol::links::Message),
    /// Whether keys go to the open page's channel.
    #[cfg(feature = "interaction")]
    Typing(protocol::interaction::Typing),
    /// Of the open page's program (script-api.md sections 4.1 and 4.6).
    #[cfg(feature = "interaction")]
    Program(Program),
    /// The last input event sent, with the trusted core's `--input-trace`.
    #[cfg(feature = "interaction")]
    InputTrace(protocol::interaction::TraceLine),
    /// The phone keyboard's panel and state.
    #[cfg(feature = "phone-keyboard")]
    Phone(protocol::keyboard::PhoneView),
    /// A key of the paired phone.
    #[cfg(feature = "phone-keyboard")]
    PhoneKey(protocol::keyboard::PhoneKey),
    /// The channels now playing sound, muted or not.
    Sounding(BTreeSet<u32>),
    /// The settings, for the panel of the trusted strip.
    Settings(interface_core::settings::SettingsView),
    /// What the trusted core says of the picture converter.
    PictureStatus(interface_core::picture::PictureStatus),
    /// Updates, for the settings panel.
    Update(interface_core::settings::UpdateView),
    /// The browser was started with `--allow-local-ips` (DEC-7466 item 3).
    LocalAccess(String),
    /// New entries for the developer console.
    Console(interface_core::console::ConsoleUpdate),
    /// The open page's source, for the console's Source tab (REQ-8161).
    Source(interface_core::console::SourceUpdate),
    /// What the recording of the open tab's traffic is doing (REQ-6406).
    Recording(interface_core::console::RecordingView),
    /// History, bookmarks and their panels (`history-and-bookmarks.md`).
    Library(Library),
    /// Where the window was when the session was kept.
    Window(WindowGeometry),
    /// The user chose an item of the Dock menu.
    Dock(Choice),
    /// The user chose an item of the menu bar (decision 84).
    Menu(&'static MenuItem),
    /// What macOS asked the application to open: `file://` addresses and
    /// links, which no one has checked.
    OpenedBySystem(Vec<String>),
    /// The messages that follow are for this window (`multiple-windows.md`).
    Target(u32),
    /// Open a window of this number.
    OpenWindow {
        /// Its number.
        window: u32,
        /// Its place and size, when kept.
        geometry: Option<WindowGeometry>,
    },
    /// Close the window of this number.
    CloseWindow(u32),
    /// The trusted core closed the pipe, asked to close, or broke the protocol.
    End(Option<String>),
}

/// What the trusted core says of the open page's program.
#[cfg(feature = "interaction")]
pub enum Program {
    /// Whether it runs, holds the keys or has stopped, for the trusted
    /// indications.
    View(interface_core::browser::scripts::ScriptView),
    /// A key it let through: the key's default action is taken.
    KeyDefault(protocol::interaction::script::KeyDefault),
}
