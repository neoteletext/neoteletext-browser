//! One instrument process for each channel identity (DEC-7773 item 2): a
//! view's local sounds, its MIDI messages and, for an effect, the taps of
//! its own lower audio channels go to the instrument process of its
//! channel's identity and to no other, so a compromised instrument process
//! sees only its own channel's sound, and can signal nothing of another
//! channel's out through a page's meters. Under the shared process of
//! DEC-7605 alone it saw every view's.
//!
//! The trusted core asks the broker for a process the first time a view of
//! an identity starts a local sound; the broker hands its pipes to the
//! sound helper alone and tells the core its number, which the core names
//! to the sound helper with each view routed to it. When the identity's
//! last view goes, its process is ended. An identity is what decides a
//! partition's web client, less its reach: the channel's address, or for a
//! page opened from disk the view itself, and whether its tab is private,
//! so a private tab's sound is never heard beside an ordinary tab's of the
//! same channel.

use std::collections::{BTreeSet, VecDeque};

use confine::broker::Helper;
use protocol::console::Level;
use protocol::sound::ToSound;

use super::Core;
use super::processes::end_aside;

/// The most instrument processes alive at once: one for each channel
/// identity, and every identity has a view, each in a tab of its own.
pub(super) const MAX_INSTRUMENT_PROCESSES: usize = protocol::MAX_TABS;

/// Which instrument process serves a view.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    /// The channel's address, or none for a page opened from disk.
    address: Option<String>,
    /// For a page opened from disk, the view: no two such pages share a
    /// process, as no two are of one origin (DEC-7315).
    file: Option<u32>,
    /// Its tab is private.
    private: bool,
}

/// One identity's instrument process.
struct InstrumentProcess {
    identity: Identity,
    helper: Helper,
    /// The broker's number for it, which its link carries to the sound
    /// helper.
    link: u32,
    /// The views routed to it.
    views: BTreeSet<u32>,
}

/// Every identity's instrument process.
#[derive(Default)]
pub(super) struct InstrumentProcesses {
    processes: Vec<InstrumentProcess>,
    /// Those the sound helper was asked to let go, by the broker's number,
    /// ended once it says it has.
    leaving: VecDeque<(u32, Helper)>,
}

impl InstrumentProcesses {
    /// The sound helper ended, and the broker ended its instrument
    /// processes with it.
    pub(super) fn forget(&mut self) {
        self.processes.clear();
        self.leaving.clear();
    }

    /// `helper` serves no view any more: it is ended once the sound helper
    /// has let its pipes go, which would otherwise read their end as a
    /// failure and say the page's sound was stopped. A sound helper that
    /// never answers keeps [`MAX_INSTRUMENT_PROCESSES`] of them at most.
    fn leave(&mut self, link: u32, helper: Helper) {
        self.leaving.push_back((link, helper));
        if self.leaving.len() > MAX_INSTRUMENT_PROCESSES
            && let Some((_, oldest)) = self.leaving.pop_front()
        {
            end_aside(oldest);
        }
    }

    /// The sound helper let instrument process `link` go: it is ended. A
    /// number not asked for is passed over, as the sound helper is not
    /// trusted.
    pub(super) fn unlinked(&mut self, link: u32) {
        if let Some(at) = self.leaving.iter().position(|(leaving, _)| *leaving == link)
            && let Some((_, helper)) = self.leaving.remove(at)
        {
            end_aside(helper);
        }
    }
}

impl Core {
    /// The identity of view `channel`, from its tab.
    fn identity(&self, channel: u32) -> Option<Identity> {
        let tab = self.session.all_tabs().find(|tab| tab.channel.id == channel)?;
        let address = tab.channel.web.clone();
        let file = address.is_none().then_some(channel);
        Some(Identity { address, file, private: tab.private })
    }

    /// View `channel` is about to start a local sound: it is routed to its
    /// identity's instrument process, which is started if there is none.
    /// When none can be, its local sounds are refused by the sound helper,
    /// and the rest of its sound plays.
    pub(super) fn route_instruments(&mut self, channel: u32) {
        if self.instruments.processes.iter().any(|process| process.views.contains(&channel)) {
            return;
        }
        let Some(identity) = self.identity(channel) else { return };
        let at = match self.instruments.processes.iter().position(|process| process.identity == identity) {
            Some(at) => at,
            None => match self.start_instruments(identity) {
                Ok(at) => at,
                Err(reason) => {
                    self.log(Level::Warning, Some(channel), &format!("no instrument process, so no local sounds: {reason}"));
                    return;
                }
            },
        };
        let Some(process) = self.instruments.processes.get_mut(at) else { return };
        process.views.insert(channel);
        let link = process.link;
        self.tell_sound(&ToSound::Instruments { channel, link });
    }

    /// Starts `identity`'s instrument process for the sound helper: its
    /// place among them.
    fn start_instruments(&mut self, identity: Identity) -> Result<usize, String> {
        if self.instruments.processes.len() >= MAX_INSTRUMENT_PROCESSES {
            return Err(String::from("MAX_INSTRUMENT_PROCESSES: as many instrument processes run as the browser allows"));
        }
        let broker = self.broker()?.clone();
        let (sound, _) = self.sound.as_ref().ok_or("no sound helper")?;
        let helper = broker.start_instruments(sound).map_err(|error| error.to_string())?;
        let link = helper.number().ok_or("an instrument process without its number")?;
        // Said as the broker's other helpers are (`processes::spawn`).
        eprintln!("neoteletext: the instrument process started confined: {}", helper.report);
        self.note(Level::Info, None, &format!("instrument process: confined: {}", helper.report));
        self.instruments.processes.push(InstrumentProcess { identity, helper, link, views: BTreeSet::new() });
        Ok(self.instruments.processes.len().saturating_sub(1))
    }

    /// View `channel`'s sound is gone: it leaves its instrument process,
    /// which is let go and ended when it was the identity's last view.
    pub(super) fn instruments_view_gone(&mut self, channel: u32) {
        let Some(at) = self.instruments.processes.iter_mut().position(|process| process.views.remove(&channel)) else { return };
        if self.instruments.processes.get(at).is_some_and(|process| process.views.is_empty()) {
            let process = self.instruments.processes.remove(at);
            self.tell_sound(&ToSound::Unlink { link: process.link });
            self.instruments.leave(process.link, process.helper);
        }
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, reason = "a test")]
mod tests {
    use super::super::test_support::{ended_soon, sleeping_helper, test_core};
    use super::*;

    /// The output of instrument process `link`, whose one view is gone.
    fn left(core: &mut Core, link: u32) -> std::fs::File {
        const VIEW: u32 = 7;
        let (helper, output) = sleeping_helper(confine::Role::Instruments);
        let identity = Identity { address: None, file: Some(VIEW), private: false };
        core.instruments.processes.push(InstrumentProcess { identity, helper, link, views: BTreeSet::from([VIEW]) });
        core.instruments_view_gone(VIEW);
        assert!(core.instruments.processes.is_empty(), "no new view is routed to it");
        output
    }

    /// The process was ended as soon as the sound helper had been written
    /// to, so the helper could read its end before the message, and said
    /// that the page's sound had failed and was stopped.
    #[test]
    fn a_process_is_ended_once_the_sound_helper_has_let_it_go() {
        let mut core = test_core();
        let kept = left(&mut core, 1);
        assert!(!ended_soon(kept.try_clone().unwrap()), "it runs until the sound helper answers");
        core.instruments.unlinked(2);
        assert_eq!(core.instruments.leaving.len(), 1, "a number not asked for ends nothing");
        let output = left(&mut core, 2);
        core.instruments.unlinked(2);
        assert!(ended_soon(output), "it is ended at the answer");
    }

    /// A sound helper that never answers holds no more of them than the
    /// browser allows to serve.
    #[test]
    fn processes_never_let_go_are_bounded() {
        let mut core = test_core();
        let first = left(&mut core, 0);
        for link in 1..=u32::try_from(MAX_INSTRUMENT_PROCESSES).unwrap() {
            let (helper, _) = sleeping_helper(confine::Role::Instruments);
            core.instruments.leave(link, helper);
        }
        assert_eq!(core.instruments.leaving.len(), MAX_INSTRUMENT_PROCESSES);
        assert!(ended_soon(first), "the oldest is ended");
    }
}
