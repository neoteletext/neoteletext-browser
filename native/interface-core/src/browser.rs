//! The browser window, after the owner's mockups: the tab strip and
//! window buttons along the top (`tab-strip.md` section 10), the toolbar with the
//! trusted strip's address field, and below it the page banks on the left,
//! the chosen bank's page list in the middle, the zoomable page area on the
//! right, and the overview of all 800 pages along the bottom.
//!
//! The browser holds only what it is shown. What it shows comes from the
//! trusted core; what the user does leaves as [`Output`]s, which the host
//! turns into messages (design section 5.2).

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

use crate::browser::regions::Regions;
use crate::canvas::PageKey;
use crate::channel::Channel;
use crate::editor::Editor;
use crate::geometry::{Point, Rect};
use crate::wall::Wall;

mod address;
mod banks;
mod bookmarks;
mod bookmarks_bar;
mod certificate_refused;
mod console_panel;
mod denied;
mod divider;
mod field_mouse;
mod file_drag;
mod filmstrip;
#[cfg(test)]
mod fixture;
mod focus;
mod frames;
mod full_screen;
mod glyphs;
mod history;
#[cfg(feature = "links")]
mod hyperlinks;
#[cfg(feature = "interaction")]
mod input_trace;
mod keys;
mod known_channels;
mod list_focus;
mod local_access;
mod menu;
mod remember;
pub use remember::REMEMBERED_DAYS;
mod navigating;
mod output;
mod overview;
mod page_controls;
mod page_digits;
mod page_list;
mod pages;
#[cfg(feature = "phone-keyboard")]
mod phone;
#[cfg(feature = "phone-keyboard")]
mod phone_keys;
mod picture_panel;
mod pointer;
mod popups;
mod redirecting;
mod regions;
mod regis_pointer;
mod regis_status;
mod remote;
#[cfg(feature = "interaction")]
pub mod scripts;
mod settings_panel;
mod shown;
mod star;
mod subpage_list;
mod subpage_machines;
mod suggestions;
mod tab_lists;
mod tab_strip;
mod tips;
mod toolbar;
#[cfg(feature = "interaction")]
mod typing;
mod widgets;
mod window;
mod window_border;

pub use address::names_a_file;
pub use keys::{Key, Modifiers};
pub use output::{DropPlace, OpenKind, Output, WindowAction};
#[cfg(feature = "phone-keyboard")]
pub use phone::{PhoneStatus, PhoneUiView};
#[cfg(feature = "phone-keyboard")]
pub use phone_keys::{PhonePageKey, phone_page_key};
pub use pointer::Cursor;
pub use shown::{CertificateProblem, Denied, Failed, Frame, StripState, TabInfo};
pub use tab_strip::{DropTarget, TabSound};
#[cfg(feature = "interaction")]
pub use typing::{AskedKey, AskedKeys, CursorView, KeyNamed, TypingView, notched};

/// The address field's limit, as the trusted core's address rules: the
/// engine's one bound on an address (neoteletext-common's REQ-1661).
pub const MAX_ADDRESS: usize = neoteletext_core::limits::MAX_URL_LENGTH;

/// Scrolling by one wheel line.
pub const LINE_HEIGHT: f64 = 21.0;

/// The overview of every page as the viewer has it.
#[derive(Clone, Copy, Debug)]
struct OverviewState {
    /// Folded to its heading.
    folded: bool,
    /// Taken off the window from the View menu (decision 109), which is how
    /// a window starts (REQ-769).
    hidden: bool,
}

impl Default for OverviewState {
    fn default() -> Self {
        Self { folded: false, hidden: true }
    }
}

/// The whole browser window: tabs, trusted strip, banks, page list, page
/// area and overview. It draws through a [`crate::canvas::Canvas`] and reports what the
/// user did as [`Output`]s; it holds no state the trusted core owns.
pub struct Browser {
    frame: Frame,
    /// Whether the host says the window is maximised.
    window_maximised: bool,
    tabs: Vec<TabInfo>,
    active: usize,
    /// The channels playing sound, muted or not.
    sounding: BTreeSet<u32>,
    /// The channels that have stopped sounding within the last
    /// [`SOUND_ICON_HOLD`](crate::browser::tab_strip::SOUND_ICON_HOLD),
    /// each with when it last sounded: their tabs still show the speaker
    /// (REQ-7515).
    sound_heard: BTreeMap<u32, u64>,
    strip: StripState,
    /// Where a redirect's notice was last drawn; empty while none shows.
    redirecting_area: Rect,
    /// Where the words of a tab going to another channel were last drawn;
    /// empty while none show.
    navigating_area: Rect,
    channel: Channel,
    /// A page the trusted core opened that the window does not list yet.
    show_when_listed: Option<PageKey>,
    /// Files dragged over the window.
    file_drag: file_drag::FileDrag,
    bank: usize,
    selected: Option<usize>,
    list_scroll: f64,
    wall: Wall,
    editor: Editor,
    editing: bool,
    field_scroll: f64,
    /// The main button in whichever text field it was pressed.
    field_mouse: field_mouse::FieldMouse,
    /// The digits of a page number typed so far, fewer than three.
    digits: String,
    /// When and where the last of them was typed.
    digits_typed: page_digits::DigitsTyped,
    pulses: Vec<(usize, u64)>,
    /// When each recently updated page had its new version.
    updates: Vec<(usize, u64)>,
    /// When each page's overview ring began. A page updated again while
    /// its ring grows keeps that ring: a channel can update a page several
    /// times a second, and a ring begun again at each would strobe.
    rings: Vec<(usize, u64)>,
    /// The overview folded into the footer: it then draws nothing but its
    /// heading and keeps no animation.
    overview: OverviewState,
    /// The page row the pointer is over, by page index, if any.
    hovered_row: Option<usize>,
    /// The magazine the pointer is over, if any.
    hovered_bank: Option<usize>,
    /// The sub-pages under the page list (decision 111).
    subpages: subpage_list::SubPages,
    /// The page row the viewer last clicked, by page index, which the list
    /// does not scroll to (REQ-6364); none once the choice moved another way.
    clicked_row: Option<usize>,
    /// The page row last brought into view, by page index, put in view
    /// again in the list as the next frame lays it out (TODO-6757).
    list_reveal: Option<usize>,
    /// The list at the left that has the keys, if one has.
    list_focus: Option<list_focus::ListFocus>,
    /// A trackpad's movement outside the page area not yet spent on a step.
    wheel_step_carry: f64,
    /// When the wheel last stepped a sub-page by a notch.
    wheel_step_at: Option<u64>,
    /// Whether the wheel pointer's wheel was lit when last asked; none
    /// while that pointer does not show (REQ-6356).
    wheel_lit: Option<bool>,
    /// Since when the pointer has had the wheel's shape: its flashes start
    /// then.
    wheel_since: Option<u64>,
    /// The ink of what the window below the strip stands on, as last
    /// drawn: white on a dark ground, which chooses the wheel pointer's
    /// variant.
    ground_ink: crate::theme::Colour,
    /// The page list's width, as the divider was pulled.
    list_width: f64,
    /// Where the divider was gripped, from its left edge, while it is pulled.
    divider_grip: Option<f64>,
    /// The overview's page under the pointer, shown at its native size.
    previewed: Option<usize>,
    pointer: Point,
    visible: Vec<PageKey>,
    /// The version of each page's latest image, as the trusted core sent
    /// it: a click names the image it was made on.
    versions: BTreeMap<PageKey, u32>,
    regions: Regions,
    outputs: Vec<Output>,
    /// The window below the strip, where the settings panel is centred.
    body: Rect,
    /// The settings panel (requirement 19.3).
    settings: settings_panel::SettingsUi,
    /// The local access the browser was started with, as the trusted core
    /// said it once at the start; none without `--allow-local-ips`
    /// (DEC-7466 item 3).
    local_access: Option<String>,
    /// The Tools menu's picture panel (`docs/picture-tools.md`).
    picture: picture_panel::PictureUi,
    /// The developer console (requirement 19.8).
    console: console_panel::ConsoleUi,
    /// The history panel (requirement 20.4).
    history: history::HistoryUi,
    /// The list "Channels that know you" (VS-112).
    known: known_channels::KnownUi,
    /// What each control is, shown when the pointer rests on it.
    tips: tips::TipsUi,
    /// The open page's controls (decision 67).
    page_controls: page_controls::ControlsUi,
    /// The remote control (decision 68).
    remote: remote::RemoteUi,
    /// The certificate-error screen's buttons (decision 83).
    refused: certificate_refused::RefusedUi,
    /// The tab strip's count and dragging (decision 69).
    tab_strip: tab_strip::TabsUi,
    /// The tab filmstrip, and the strip's slide (REQ-6640).
    filmstrip: filmstrip::Filmstrip,
    /// When the last frame was drawn: a move still under way then wants
    /// one more frame, at its end, however late the host asks.
    drawn_at: u64,
    /// The time between frames at the display's rate, in milliseconds
    /// (DEC-7696): what moves is drawn every display frame. The host tells
    /// it ([`Browser::set_display_frame`]).
    display_frame: u64,
    /// Full screen, the page only (decision 85).
    full_screen: full_screen::FullScreenUi,
    /// The bookmarks manager (requirement 20.17).
    bookmarks: bookmarks::BookmarksUi,
    /// The star's popover (requirement 20.16).
    star: star::StarUi,
    /// The bookmarks bar (requirement 20.18).
    bar: bookmarks_bar::BarUi,
    /// The menu button's menu.
    menu: menu::MenuUi,
    /// The strip's part of viewer state: its mark and its question
    /// (VS-109, VS-114).
    remember: remember::RememberUi,
    /// Back's and Forward's lists.
    tab_lists: tab_lists::TabListUi,
    /// The address field's suggestions.
    suggestions: suggestions::SuggestionsUi,
    /// The last press asked for a new tab: Shift was held.
    press_new_tab: bool,
    /// Hyperlinks (`hyperlinks.md`).
    #[cfg(feature = "links")]
    links: hyperlinks::LinkUi,
    /// Typing into a page (`interaction.md`).
    #[cfg(feature = "interaction")]
    typing: typing::TerminalUi,
    /// The open page's program (`scripts.rs`).
    #[cfg(feature = "interaction")]
    scripts: scripts::ScriptUi,
    /// The last input event sent, with `--input-trace` (`input_trace.rs`).
    #[cfg(feature = "interaction")]
    input_trace: Option<crate::trace::TraceLine>,
    /// For each page drawn in ReGIS, the commits applied to its picture
    /// and the work units its last repaint cost (`regis_status.rs`).
    regis: BTreeMap<PageKey, (u32, u64)>,
    /// The pages whose picture is drawn in NAPLPS, not ReGIS (DEC-6407):
    /// what is said above the picture names the language.
    naplps: BTreeSet<PageKey>,
    /// The pointer on the open page's ReGIS picture (`regis_pointer.rs`).
    regis_pointer: regis_pointer::RegisPointing,
    /// The phone keyboard (DOC-2029).
    #[cfg(feature = "phone-keyboard")]
    phone: phone::PhoneUi,
}

impl Browser {
    /// A browser with no tabs and an empty channel, drawn in `frame`.
    #[must_use]
    pub fn new(frame: Frame) -> Self {
        Self {
            frame,
            tabs: Vec::new(),
            active: 0,
            sounding: BTreeSet::new(),
            sound_heard: BTreeMap::new(),
            strip: StripState::default(),
            redirecting_area: Rect::ZERO,
            navigating_area: Rect::ZERO,
            channel: Channel::empty(),
            show_when_listed: None,
            file_drag: file_drag::FileDrag::default(),
            bank: 0,
            selected: None,
            list_scroll: 0.0,
            wall: Wall::new(),
            editor: Editor::new(MAX_ADDRESS),
            editing: false,
            field_scroll: 0.0,
            field_mouse: field_mouse::FieldMouse::default(),
            digits: String::new(),
            digits_typed: page_digits::DigitsTyped::default(),
            pulses: Vec::new(),
            updates: Vec::new(),
            rings: Vec::new(),
            overview: OverviewState::default(),
            hovered_row: None,
            hovered_bank: None,
            subpages: subpage_list::SubPages::default(),
            clicked_row: None,
            list_reveal: None,
            window_maximised: false,
            list_focus: None,
            wheel_step_carry: 0.0,
            wheel_step_at: None,
            wheel_lit: None,
            wheel_since: None,
            ground_ink: crate::theme::WHITE,
            list_width: divider::LIST_WIDTH,
            divider_grip: None,
            previewed: None,
            pointer: Point::ORIGIN,
            visible: Vec::new(),
            versions: BTreeMap::new(),
            regions: Regions::default(),
            outputs: Vec::new(),
            body: Rect::ZERO,
            settings: settings_panel::SettingsUi::default(),
            local_access: None,
            picture: picture_panel::PictureUi::default(),
            console: console_panel::ConsoleUi::default(),
            history: history::HistoryUi::default(),
            known: known_channels::KnownUi::default(),
            tips: tips::TipsUi::default(),
            page_controls: page_controls::ControlsUi::default(),
            remote: remote::RemoteUi::default(),
            refused: certificate_refused::RefusedUi::default(),
            tab_strip: tab_strip::TabsUi::default(),
            filmstrip: filmstrip::Filmstrip::default(),
            drawn_at: 0,
            display_frame: crate::canvas::display_frame_milliseconds(None),
            full_screen: full_screen::FullScreenUi::default(),
            bookmarks: bookmarks::BookmarksUi::default(),
            star: star::StarUi::default(),
            bar: bookmarks_bar::BarUi::default(),
            menu: menu::MenuUi::default(),
            remember: remember::RememberUi::default(),
            tab_lists: tab_lists::TabListUi::default(),
            suggestions: suggestions::SuggestionsUi::default(),
            press_new_tab: false,
            #[cfg(feature = "links")]
            links: hyperlinks::LinkUi::default(),
            #[cfg(feature = "interaction")]
            typing: typing::TerminalUi::default(),
            #[cfg(feature = "interaction")]
            scripts: scripts::ScriptUi::default(),
            #[cfg(feature = "interaction")]
            input_trace: None,
            regis: BTreeMap::new(),
            naplps: BTreeSet::new(),
            regis_pointer: regis_pointer::RegisPointing::default(),
            #[cfg(feature = "phone-keyboard")]
            phone: phone::PhoneUi::default(),
        }
    }

    /// A new image of a page arrived, of this version.
    pub fn frame_version(&mut self, key: PageKey, version: u32) {
        self.versions.insert(key, version);
        // The links under the pointer are now those of the new image.
        #[cfg(feature = "links")]
        self.repoint();
    }

    /// What the trusted strip shows, as the trusted core decides it.
    pub fn set_strip(&mut self, strip: StripState) {
        if strip.address != self.strip.address || strip.private != self.strip.private {
            self.remember_tab_changed();
        }
        self.strip = strip;
    }

    /// The page area.
    #[must_use]
    pub fn wall(&self) -> &Wall {
        &self.wall
    }

    /// The page area, to change.
    pub fn wall_mut(&mut self) -> &mut Wall {
        &mut self.wall
    }

    /// Everything the user did since the last call.
    pub fn take_outputs(&mut self) -> Vec<Output> {
        core::mem::take(&mut self.outputs)
    }

    // ---- Input ----

    // ---- Drawing ----
}
