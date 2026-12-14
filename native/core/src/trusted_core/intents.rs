//! The interface's intents (requirements 4.5 and 12.3): each acted on by
//! the trusted core's own rules, and what the interface is sent afresh
//! after a change of tab or channel.

use std::io::Write as _;

use interface_core::canvas::PageKey;
use neoteletext::frames;
#[cfg(not(feature = "links"))]
use protocol::console::Level;
use protocol::decoder::ToDecoder;
#[cfg(feature = "links")]
use protocol::links::Spot;
use protocol::{ToCore, ToInterface};

use super::startup::open_home;
use super::{Core, WINDOW_STILL};
use crate::session::Went;

/// The tabs, the active tab and the strip, as the interface is sent them.
type Shown = (Vec<interface_core::browser::TabInfo>, usize, interface_core::browser::StripState);

impl Core {
    /// Sends everything the interface shows: tabs, strip and channel. The
    /// interface then reports what is visible afresh.
    pub(super) fn send_all(&mut self) -> Result<(), String> {
        let cleared = self.clear_before_helpers()?;
        self.match_decoders()?;
        // Another tab or channel: the keys leave the page they were going
        // to; the interface reports what it opens next.
        #[cfg(feature = "interaction")]
        {
            self.opened = None;
            self.fill_ends();
            let sends = self.typing.opened(self.active_channel(), None, self.now_us());
            self.deliver_typing(sends)?;
        }
        self.frames = frames::Frames::default();
        if let Some(previous) = self.showing.take() {
            self.tell(previous, ToDecoder::Showing(Vec::new()));
        }
        // Sent before the helpers, they are sent again only if matching the
        // helpers or the keys leaving their page changed what they say.
        let shown = (self.tab_infos(), self.session.active, self.strip());
        if cleared.as_ref() != Some(&shown) {
            let (tabs, active, strip) = shown;
            self.send(&ToInterface::Tabs { tabs, active })?;
            self.send(&ToInterface::Strip(strip))?;
        }
        if let Some(tab) = self.session.active_tab() {
            let channel = tab.channel.view();
            self.send(&ToInterface::Channel(channel))?;
        }
        self.send_console()?;
        #[cfg(feature = "links")]
        self.send_links_afresh()?;
        self.send_mutes();
        // The tab now in front wants its listing, and its page on screen is
        // asked for again from now on (REQ-703, REQ-704).
        if let Some(channel) = self.active_channel() {
            self.ask_wanted(channel);
        }
        self.arm_refreshes();
        self.show_address()
    }

    /// REQ-7164 item 1: a tab going to another channel clears its page area
    /// at once. The tabs and the strip that says so are sent, and put on
    /// their way to the interface, before anything that can be slow:
    /// ending the helpers of the channel left and starting the new
    /// channel's, each asked of the broker and waited for, and, once the
    /// intent is carried out, writing the session file, which waits for
    /// the disk. What an event produces otherwise leaves only when the
    /// event has been handled whole (TODO-7206). Only a strip that says so
    /// goes early: the page area then shows nothing of any channel, where
    /// any other strip would name the new address over the page left until
    /// the channel followed it. Returns what was sent.
    fn clear_before_helpers(&mut self) -> Result<Option<Shown>, String> {
        let strip = self.strip();
        if !strip.navigating {
            return Ok(None);
        }
        let (tabs, active) = (self.tab_infos(), self.session.active);
        self.send(&ToInterface::Tabs { tabs: tabs.clone(), active })?;
        self.send(&ToInterface::Strip(strip.clone()))?;
        self.to_interface.flush().map_err(|error| format!("cannot write to the interface: {error}"))?;
        Ok(Some((tabs, active, strip)))
    }

    /// The page area follows the active tab's address: its wall, its
    /// contents, or the page it names or else the channel's first, at the sub-page it names
    /// (decision 67, REQ-1693).
    pub(super) fn show_address(&mut self) -> Result<(), String> {
        let Some(tab) = self.session.active_tab() else { return Ok(()) };
        let channel = tab.channel.id;
        let Some(address) = tab.address() else { return Ok(()) };
        if address.wall {
            return self.send(&ToInterface::ShowWall(channel));
        }
        if address.contents {
            return self.send(&ToInterface::ShowContents(channel));
        }
        let subpage = address.subpage;
        match address.page.or(tab.channel.initial_page) {
            Some(page) => self.open_page(PageKey { channel, page }, subpage),
            None => Ok(()),
        }
    }

    /// Tells the interface each tab's channel's mute, where it changed: a
    /// muted tab's new channel starts muted.
    fn send_mutes(&mut self) {
        let tabs: Vec<(u32, bool)> = self.session.all_tabs().map(|tab| (tab.channel.id, tab.muted)).collect();
        let mut changed = Vec::new();
        let sends = tabs.into_iter().filter_map(|(channel, muted)| self.hearing.mute(channel, muted).inspect(|_| changed.push(channel))).collect();
        self.deliver(sends);
        // A muted tab's page is played nothing, so its rules read no
        // sound as playing (page-rules.md RULE-27).
        for channel in changed {
            self.tell_sound_heard(channel);
        }
    }

    /// The tabs again, after a change of mute, and the mutes themselves.
    pub(super) fn send_tabs(&mut self) -> Result<(), String> {
        let tabs = self.tab_infos();
        let active = self.session.active;
        self.send(&ToInterface::Tabs { tabs, active })?;
        self.send_mutes();
        Ok(())
    }

    /// Returns false when the browser should end.
    pub(super) fn intent(&mut self, intent: ToCore) -> Result<bool, String> {
        if matches!(intent, ToCore::From(_) | ToCore::NewWindow { .. } | ToCore::TabToWindow { .. } | ToCore::CloseWindow) {
            return self.window_intent(&intent);
        }
        if self.from_closed {
            return Ok(true);
        }
        match intent {
            ToCore::From(_) | ToCore::NewWindow { .. } | ToCore::TabToWindow { .. } | ToCore::CloseWindow => {}
            ToCore::Visible(visible) => {
                let Some(channel) = self.active_channel() else { return Ok(true) };
                self.visible(channel, visible);
            }
            ToCore::Cell { key, version, column, row } => self.cell(key, version, column, row)?,
            ToCore::SelectTab(index) => self.select_tab(usize::from(index))?,
            ToCore::CloseTab(index) => {
                self.session.close(usize::from(index));
                // A window's last tab closes the window; the last window's,
                // the browser.
                if self.session.tabs.is_empty() {
                    return self.close_window();
                }
                self.send_all()?;
                self.send_history()?;
            }
            ToCore::NewTab => self.new_tab()?,
            ToCore::OpenFile { kind, parent } => self.choose(kind, &parent)?,
            ToCore::Picture(choice) => self.picture_choice(choice)?,
            ToCore::Dropped { files, place, left_out } => self.dropped(&files, place, left_out)?,
            ToCore::FromSystem(opened) => self.opened_by_system(&opened)?,
            // The start page's bookmark pages open their bookmarks, as the
            // user's own navigation (requirement 19.7).
            ToCore::Opened(Some(key)) if self.session.start_page_bookmark(key.channel, key.page).is_some() => self.open_start_page_bookmark(key)?,
            ToCore::Opened(key) => self.opened(key)?,
            ToCore::MuteTab(_) | ToCore::MuteAll(_) | ToCore::MoveTab { .. } => self.tab_intent(&intent)?,
            ToCore::Navigate(typed) => self.navigate(&typed)?,
            ToCore::Back | ToCore::Forward => {
                let went = self.session.go(matches!(intent, ToCore::Forward));
                self.went(went)?;
            }
            ToCore::Reload | ToCore::PageControl(_) => self.page_intent(&intent)?,
            ToCore::SubPageRows { channel, page, range, request } => self.subpage_rows(channel, page, range, request)?,
            ToCore::Bookmark => self.star()?,
            ToCore::ViewSource(shown) => self.view_source(shown),
            ToCore::Home | ToCore::ChangeSetting(_) | ToCore::Console(_) | ToCore::Recording(_) | ToCore::Drawn | ToCore::InstallUpdate => {
                self.settings_intent(intent)?;
            }
            ToCore::History(_)
            | ToCore::Bookmarks(_)
            | ToCore::Star(_)
            | ToCore::Bar(_)
            | ToCore::Suggest(_)
            | ToCore::Suggestion { .. }
            | ToCore::TabList(_)
            | ToCore::GoTo { .. }
            | ToCore::NewPrivateTab => self.library_intent(intent)?,
            ToCore::Window(window) => self.window_reported(window),
            ToCore::FramePhase(phase) => self.frame_phase(phase, std::time::Instant::now()),
            ToCore::ReducedMotion(reduced) => self.reduced_motion(reduced),
            ToCore::Known(request) => self.known_request(request)?,
            #[cfg(feature = "links")]
            ToCore::Point(_) | ToCore::Lit(_) | ToCore::Typed { .. } | ToCore::Confirm(_) | ToCore::Cancel(_) => self.link_intent(&intent)?,
            ToCore::RegisPointer(pointer) => self.regis_pointer(pointer)?,
            ToCore::PictureFocus { key, target } => self.picture_focus(key, target)?,
            ToCore::PictureFollow { key, target } => self.picture_follow(key, target)?,
            // REQ-6883: the filmstrip's tabs in view without stills.
            ToCore::Thumbnails(channels) => self.thumbnails_wanted(&channels),
            #[cfg(any(feature = "links", feature = "interaction"))]
            ToCore::Focused(focused) => self.focused(focused)?,
            #[cfg(feature = "interaction")]
            ToCore::Input(_) | ToCore::Editing(_) | ToCore::WallWithoutPage | ToCore::StopScripts => self.input_intent(intent)?,
            #[cfg(feature = "phone-keyboard")]
            ToCore::PhonePanel(_) | ToCore::PhonePin | ToCore::PhoneFinish => self.input_intent(intent)?,
        }
        // Another page of a channel already drawing is a visit at once.
        self.record_drawn()?;
        self.private_keys_closed();
        self.keep_session();
        Ok(true)
    }

    /// The pages the interface shows of `channel`, the active one: only
    /// the active channel's pages can be asked for.
    fn visible(&mut self, channel: u32, visible: Vec<PageKey>) {
        let visible: Vec<PageKey> = visible.into_iter().filter(|key| key.channel == channel).collect();
        let pages = visible.iter().map(|key| key.page).collect();
        #[cfg(feature = "links")]
        self.links.retain(&visible);
        self.keep_subpages(&visible);
        self.frames.set_visible(visible);
        self.shown_pages.clone_from(&pages);
        self.tell(channel, ToDecoder::Showing(pages));
        self.showing = Some(channel);
        // The pages shown are wanted, the wall's thumbnails among them
        // (REQ-703, DEC-997).
        let shown = self.shown_pages.clone();
        self.ask_shown(channel, &shown);
    }

    /// A click means only "this cell"; the trusted core decides whether a
    /// link is there (requirement 12.3).
    #[cfg_attr(not(feature = "links"), allow(clippy::unnecessary_wraps, reason = "only following a link can fail here"))]
    fn cell(&mut self, key: PageKey, version: u32, column: u8, row: u8) -> Result<(), String> {
        #[cfg(feature = "links")]
        {
            let (now, active) = (self.now(), self.active_channel());
            let followed = self.links.click(Spot { key, version, column, row }, active, now);
            self.follow(followed, "a click")?;
        }
        #[cfg(not(feature = "links"))]
        self.log(Level::Warning, None, &format!("cell {column},{row} of image {version} of page {:03X} on channel {}", key.page, key.channel));
        Ok(())
    }

    /// Tab `index` becomes the active one, if there is such a tab.
    fn select_tab(&mut self, index: usize) -> Result<(), String> {
        // The tab already in front chosen again changes nothing: sending
        // everything afresh would take the keys from its open page and
        // stop its picture being drawn, and the interface, for which
        // nothing changed, would say neither again (TODO-7423).
        if index < self.session.tabs.len() && index != self.session.active {
            self.session.active = index;
            self.send_all()?;
        }
        Ok(())
    }

    /// A new tab at the home page, if there is room for one.
    fn new_tab(&mut self) -> Result<(), String> {
        if let Err(reason) = self.session.room_for_a_tab() {
            self.say(reason)?;
        } else {
            let home = self.settings.home.clone();
            open_home(&mut self.session, &home)?;
            self.send_all()?;
        }
        Ok(())
    }

    /// An address typed in the address field opened in the active tab.
    fn navigate(&mut self, typed: &str) -> Result<(), String> {
        match self.session.navigate(typed, true) {
            // REQ-749: the trusted core opens it or says why it cannot, in
            // the strip where the viewer pressed Enter, and in the Log.
            Err(reason) => return self.say_in(self.log_place(), reason),
            // A reason left from an earlier refusal is not this address's.
            Ok(()) => self.notice = None,
        }
        self.send_all()
    }

    /// The window's place and size, kept once it has stayed still.
    fn window_reported(&mut self, window: protocol::library::WindowGeometry) {
        let at_hand = self.session.window;
        self.window_moved = std::time::Instant::now().checked_add(WINDOW_STILL).map(|still| (at_hand, window, still));
    }

    /// A tab's sound, every tab's, and a tab moved along the strip
    /// (decision 69): the tabs are sent again when they changed.
    fn tab_intent(&mut self, intent: &ToCore) -> Result<(), String> {
        let changed = match *intent {
            ToCore::MuteTab(index) => self.session.toggle_mute(usize::from(index)),
            ToCore::MuteAll(muted) => {
                self.session.mute_all(muted);
                true
            }
            ToCore::MoveTab { from, to } => self.session.move_tab(usize::from(from), usize::from(to)),
            _ => false,
        };
        if changed { self.send_tabs() } else { Ok(()) }
    }

    /// Reload, and the open page's controls (decision 67).
    fn page_intent(&mut self, intent: &ToCore) -> Result<(), String> {
        match intent {
            ToCore::Reload => self.reload(),
            ToCore::PageControl(control) => self.page_control(*control),
            _ => Ok(()),
        }
    }

    /// The page open in the active tab changed: its keys, its links, its
    /// sounds and its controls follow it.
    fn opened(&mut self, key: Option<PageKey>) -> Result<(), String> {
        // Only a page of the active tab's channel opens: a key of another
        // tab's would let the page controls and typing reach its decoder
        // (finding F-66).
        let active = self.active_channel();
        let key = key.filter(|key| Some(key.channel) == active);
        // The address follows what the viewer did (REQ-1690): a page open
        // going away with its channel still here is the wall, and a new
        // channel's page comes from its address.
        let moved = match key {
            Some(key) => self.session.page_chosen(key.page),
            None => self.page_open().is_some_and(|open| Some(open.channel) == active) && self.session.wall_chosen(),
        };
        if moved {
            self.send(&ToInterface::Strip(self.strip()))?;
        }
        #[cfg(feature = "interaction")]
        {
            self.opened = key;
            self.fill_ends();
            // A page that opens at a sub-page named for it is selected at
            // that sub-page, in the one selection: without this its channel
            // was told the page with no sub-page and then the sub-page
            // (DEC-6358, fault 10).
            if let Some((key, subpage)) = key.and_then(|key| Some((key, self.pending_subpage(key)?))) {
                self.typing.preselect(key, subpage);
            }
            let sends = self.typing.opened(self.active_channel(), key, self.now_us());
            self.deliver_typing(sends)?;
        }
        #[cfg(feature = "links")]
        {
            self.links.opened(key);
            // A look on a page no longer open is put out.
            self.light(None);
        }
        // Just after a tab is chosen, the interface says no page is open until
        // the tab's own page is drawn, while the page open is still the last
        // tab's. That is not the viewer leaving the page: told it, the tab's
        // page sounds stopped and started again from the beginning.
        let switching = key.is_none() && self.page_open().is_none_or(|open| Some(open.channel) != active);
        if !switching {
            let sends = self.hearing.open(active, key);
            self.deliver(sends);
        }
        self.page_opened(key)
    }

    /// Reload: the active tab's channel opens afresh (requirement 11.2).
    pub(super) fn reload(&mut self) -> Result<(), String> {
        if self.session.reload() { self.send_all() } else { Ok(()) }
    }

    /// After Back, Forward or a step from their lists: another channel is
    /// sent afresh; another page of the same channel stays open.
    pub(super) fn went(&mut self, went: Went) -> Result<(), String> {
        match went {
            Went::Nowhere => Ok(()),
            Went::Channel => self.send_all(),
            Went::Page(_) => {
                self.send(&ToInterface::Strip(self.strip()))?;
                self.show_address()
            }
        }
    }

    /// A start-page bookmark's page opened in the page area: shown, and its
    /// bookmark, an address from the core's own list and never the intent's,
    /// opens at once, as a link to another channel does (REQ-1670).
    fn open_start_page_bookmark(&mut self, key: PageKey) -> Result<(), String> {
        let bookmark = self.session.start_page_bookmark(key.channel, key.page);
        self.opened(Some(key))?;
        #[cfg(feature = "links")]
        if let Some(address) = bookmark.and_then(|bookmark| neoteletext::address::parse(&bookmark).ok()) {
            self.follow(Ok(neoteletext::links::Follow::Channel(address)), "a start-page bookmark")?;
        }
        #[cfg(not(feature = "links"))]
        let _ = bookmark;
        Ok(())
    }

    /// The window gained or lost the keyboard focus: links hand off only
    /// with it, and the channel being typed into is told.
    #[cfg(any(feature = "links", feature = "interaction"))]
    #[cfg_attr(not(feature = "interaction"), allow(clippy::unnecessary_wraps, reason = "only typing can fail here"))]
    fn focused(&mut self, focused: bool) -> Result<(), String> {
        #[cfg(feature = "links")]
        self.links.focused(focused);
        #[cfg(feature = "interaction")]
        {
            let sends = self.typing.focused(focused, self.now_us());
            self.deliver_typing(sends)?;
        }
        Ok(())
    }
}
