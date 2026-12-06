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

use std::collections::BTreeSet;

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
}

impl InstrumentProcesses {
    /// The sound helper ended, and the broker ended its instrument
    /// processes with it.
    pub(super) fn forget(&mut self) {
        self.processes.clear();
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
    /// which is ended when it was the identity's last view.
    pub(super) fn instruments_view_gone(&mut self, channel: u32) {
        let Some(at) = self.instruments.processes.iter_mut().position(|process| process.views.remove(&channel)) else { return };
        if self.instruments.processes.get(at).is_some_and(|process| process.views.is_empty()) {
            let process = self.instruments.processes.remove(at);
            self.tell_sound(&ToSound::Unlink { link: process.link });
            end_aside(process.helper);
        }
    }
}
