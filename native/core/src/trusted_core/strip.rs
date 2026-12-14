//! The trusted strip's notice (`settings-home-console-proxy-security.md`
//! section 3, requirements 19.3 and 19.10).

use std::time::Duration;

use interface_core::browser::{Denied, Failed};
#[cfg(feature = "interaction")]
use interface_core::canvas::PageKey;
#[cfg(feature = "interaction")]
use neoteletext_core::limits::SUBCODE_ANY;
use protocol::console::Level;
use protocol::fetcher::RefusedFile;
use protocol::{ToInterface, clean};

use super::Core;

/// How long the strip says a notice (`settings-home-console-proxy-security.md`
/// section 3).
const NOTICE_TIME: Duration = Duration::from_secs(10);
/// What the strip says while a live channel opens its connection.
const CONNECTING: &str = "Connecting to the channel";
/// What the strip says when a page's own sounds were stopped because they
/// could not be rendered in time (TODO-8086 step 4).
pub(super) const LOCAL_SOUNDS_STOPPED: &str = "This page's sound was stopped: it could not be played in time";

impl Core {
    /// The strip as the session has it, with the notice while it lasts.
    pub(super) fn strip(&self) -> interface_core::browser::StripState {
        let mut strip = self.session.strip();
        if let Some((text, until)) = &self.notice
            && std::time::Instant::now() < *until
        {
            strip.notice = clean(text, protocol::MAX_STRIP_NOTICE);
        } else if self.session.active_tab().is_some_and(|tab| tab.channel.connecting) {
            // A live channel opening its connection is connecting, never a
            // page not found (DEC-1467).
            strip.notice = String::from(CONNECTING);
        } else if let Some((key, subpage)) = self.awaiting()
            && self.active_channel() == Some(key.channel)
        {
            strip.notice = format!("Loading page {:03X}, sub-page {subpage:04X}", key.page);
        } else if let Some(text) = self.session.active_tab().and_then(|tab| tab.channel.helper_broke) {
            strip.notice = String::from(text);
        }
        strip.denied = self.denial_shown();
        strip.failed = self.failure_shown();
        // Why the tab shows nothing of the channel replaces the words that
        // it is on its way there (REQ-7164 item 3).
        strip.navigating = strip.navigating && strip.refused.is_none() && strip.denied.is_none() && strip.failed.is_none();
        self.viewer_strip(&mut strip);
        strip
    }

    /// Why the active tab shows nothing: of the channel, or of the page open.
    fn failure_shown(&self) -> Option<Failed> {
        let (failed, page) = self.session.active_tab()?.channel.failed?;
        (page.is_none() || page == self.controls.open_page(self.active_channel()?)).then_some(failed)
    }

    /// A file of a static channel was refused, in a message its fetcher
    /// sent, untrusted: said in the channel's Log in the trusted core's own
    /// words, and in the tab when it leaves the tab with nothing: the
    /// channel's own file, or the page open when none of it was drawn. A
    /// bundle or a contents file is missed, not needed (REQ-708).
    pub(super) fn refused(&mut self, channel: u32, file: RefusedFile, status: Option<u16>) -> Result<(), String> {
        let answer = status.map_or_else(|| String::from("nothing answered"), |status| format!("status {status}"));
        let (level, name) = match file {
            RefusedFile::Channel => (Level::Error, String::from("its channel file")),
            RefusedFile::Bundle => (Level::Warning, String::from("its bundle")),
            RefusedFile::Contents => (Level::Warning, String::from("its contents file")),
            RefusedFile::Page(page) => (Level::Warning, format!("page {page:03X}")),
        };
        let line = format!("channel {channel}: {name} was refused: {answer}");
        // A page file that is not found may be a JavaScript page's, which
        // has none (script-api.md section 12.3): its script comes next
        // from the same fetcher, and the warning is held until it does or
        // does not (TODO-7419).
        match (file, status) {
            (RefusedFile::Page(page), Some(super::scripts::NOT_FOUND)) => self.refusal_held(channel, page, line),
            _ => self.log(level, Some(channel), &line),
        }
        let failed = match file {
            RefusedFile::Channel => Some((Failed::Channel(status), None)),
            RefusedFile::Page(page) => Some((Failed::Page(status), Some(page))),
            RefusedFile::Bundle | RefusedFile::Contents => None,
        };
        let Some(failed) = failed else { return Ok(()) };
        let exemption = self.loopback_exemption.clone();
        let home = self.settings.home.clone();
        let Some(tab) = self.session.all_tabs_mut().find(|tab| tab.channel.id == channel) else { return Ok(()) };
        if failed.1.is_some_and(|page| tab.channel.is_loaded(page)) {
            return Ok(());
        }
        // The home address, when nothing answered for it, as with no
        // network: the built-in start page, which needs none, opens in its
        // place, and Back tries the home channel again (DEC-2364, REQ-847).
        let unreached_home = file == RefusedFile::Channel && status.is_none() && tab.address().is_some_and(|address| address.text == home);
        tab.channel.failed = Some(failed);
        // Nothing answered a channel on this computer: on Windows, its
        // fetcher's container is the likely reason (TODO-1251).
        let blocked = (file == RefusedFile::Channel && status.is_none())
            .then(|| tab.address().and_then(|address| super::loopback::refused_text(address, exemption.as_deref())))
            .flatten();
        if unreached_home && self.active_channel() == Some(channel) {
            self.log(Level::Info, Some(channel), &format!("{home} was not reached: the start page opens instead"));
            self.session.navigate(neoteletext::address::START_PAGE, false)?;
            self.send_all()?;
            return blocked.map_or(Ok(()), |text| self.say(text));
        }
        if self.active_channel() == Some(channel) {
            match blocked {
                Some(text) => self.say(text)?,
                None => self.send(&ToInterface::Strip(self.strip()))?,
            }
        }
        Ok(())
    }

    /// The refusal the active tab shows: one of what it still selects.
    #[cfg(feature = "interaction")]
    fn denial_shown(&self) -> Option<Denied> {
        let (denied, selection) = self.session.active_tab()?.channel.denied?;
        (self.typing.selection(self.active_channel()?) == selection).then_some(denied)
    }

    #[cfg(not(feature = "interaction"))]
    #[expect(clippy::unused_self, reason = "a selection is input, compiled out")]
    fn denial_shown(&self) -> Option<Denied> {
        None
    }

    /// The channel refused a selection, in a record its fetcher passed on,
    /// untrusted: a status a DENIED record does not carry, or a place that is
    /// not the page the tab has open, shows nothing, as a refusal of a page
    /// the wall asked for by itself should not. The console says each.
    pub(super) fn denied(&mut self, channel: u32, status: u16, place: &str) -> Result<(), String> {
        let place = clean(place, protocol::fetcher::MAX_DENIED_PLACE);
        let shown = if place.is_empty() { "the channel" } else { place.as_str() };
        self.log(Level::Warning, Some(channel), &format!("channel {channel}: {shown} was refused: status {status}"));
        let Some(denied) = Denied::of_status(status) else { return Ok(()) };
        let selection = self.selected_place(channel, &place);
        if !place.is_empty() && selection.is_none() {
            return Ok(());
        }
        if let Some(tab) = self.session.all_tabs_mut().find(|tab| tab.channel.id == channel) {
            tab.channel.denied = Some((denied, selection));
        }
        self.send(&ToInterface::Strip(self.strip()))
    }

    /// What the tab of `channel` selects, when it is the page open there and
    /// `place` names it, or `place` names nothing.
    #[cfg(feature = "interaction")]
    fn selected_place(&self, channel: u32, place: &str) -> Option<(u16, u16)> {
        let (page, sub) = self.typing.selection(channel)?;
        let target = if sub == SUBCODE_ANY { format!("{page:03X}") } else { format!("{page:03X}/{sub:04X}") };
        (place.is_empty() || (place == target && self.controls.is_open(PageKey { channel, page }))).then_some((page, sub))
    }

    #[cfg(not(feature = "interaction"))]
    #[expect(clippy::unused_self, reason = "a selection is input, compiled out")]
    fn selected_place(&self, _channel: u32, _place: &str) -> Option<(u16, u16)> {
        None
    }

    /// A helper that served every tab broke its protocol and was closed:
    /// the strip says `text` as a notice, and every tab open goes on saying
    /// it after the notice's time, until it is reloaded, not only the tab
    /// in front for that time (REQ-683, requirement 4.3).
    pub(super) fn shared_helper_broke(&mut self, text: &'static str) -> Result<(), String> {
        for tab in self.session.all_tabs_mut() {
            tab.channel.helper_broke = Some(text);
        }
        self.say(String::from(text))
    }

    /// A view's local sounds were stopped (RULE-62's stop, or its
    /// instrument process given up, DEC-7614 as TODO-8086 revises it): the
    /// viewer is told in the strip when the view's tab is in front, rather
    /// than left with a page gone silent with no word why, and in the
    /// channel's Log in any case. A count of 0 is the small device buffer
    /// given up, the sounds playing on (RULE-97), and says nothing here.
    pub(super) fn local_sounds_stopped(&mut self, channel: u32, count: u16) -> Result<(), String> {
        if count == 0 {
            return Ok(());
        }
        if self.active_channel() == Some(channel) {
            self.say_in(Some(channel), String::from(LOCAL_SOUNDS_STOPPED))
        } else {
            self.log(Level::Warning, Some(channel), LOCAL_SOUNDS_STOPPED);
            Ok(())
        }
    }

    /// Says `text` in the strip for a while, and in the log.
    pub(super) fn say(&mut self, text: String) -> Result<(), String> {
        self.say_in(None, text)
    }

    /// [`Core::say`], its log line in `place`'s Log: a private tab's stays
    /// in its own window.
    pub(super) fn say_in(&mut self, place: Option<u32>, text: String) -> Result<(), String> {
        self.log(Level::Warning, place, &text);
        let now = std::time::Instant::now();
        self.notice = Some((text, now.checked_add(NOTICE_TIME).unwrap_or(now)));
        self.send(&ToInterface::Strip(self.strip()))
    }

    /// The notice's time is up: the strip shows the address again.
    pub(super) fn notice_tick(&mut self) -> Result<(), String> {
        if self.notice.as_ref().is_some_and(|(_, until)| std::time::Instant::now() >= *until) {
            self.notice = None;
            self.send(&ToInterface::Strip(self.strip()))?;
        }
        Ok(())
    }
}
