//! The sound helper (decision 55, requirement 16.6): started, told each
//! checked operation and the settings, and which channels it says sound.

use confine::broker::Program;
use neoteletext::outbox::Outbox;
use protocol::ToInterface;
use protocol::audio::Audio;
use protocol::console::Level;
use protocol::decoder::ToDecoder;
use protocol::sound::{ToSound, read_from_sound, write_to_sound};

use super::processes::{relay, spawn};
use super::{Core, Event};

impl Core {
    /// Passes a checked voice operation or the settings to the sound
    /// helper; with none, the browser is silent and they go nowhere. A
    /// view's local sound goes to its channel identity's instrument
    /// process, routed first, and a view whose sound is gone leaves it
    /// (DEC-7773 item 2).
    pub(super) fn tell_sound(&mut self, message: &ToSound) {
        if self.sound.is_none() {
            return;
        }
        if let ToSound::Audio { channel, audio: Audio::Local { .. } } = message {
            self.route_instruments(*channel);
        }
        if let Some((_, input)) = self.sound.as_mut() {
            let _ = write_to_sound(input, message);
        }
        if let ToSound::Audio { channel, audio: Audio::Reset } = message {
            self.instruments_view_gone(*channel);
        }
    }

    /// The sound helper started its output device's thread, `thread` in
    /// its own process namespace (DEC-8106): the broker is asked to give it
    /// real-time precedence, on a thread of its own (`sandboxing.md`
    /// section 18), so that this loop never waits on the
    /// desktop's RealtimeKit. While one request is out, another is
    /// dropped: a sound helper that named threads without end could
    /// otherwise start a thread here for each.
    pub(super) fn raise_output_thread(&self, thread: u32) {
        let (Ok(broker), Some(helper)) = (self.broker(), self.sound.as_ref().and_then(|(helper, _)| helper.number())) else { return };
        if self.raising.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return;
        }
        let broker = std::sync::Arc::clone(broker);
        let raising = std::sync::Arc::clone(&self.raising);
        std::thread::spawn(move || {
            if let Err(error) = broker.raise_thread(helper, thread) {
                eprintln!("neoteletext: the sound output's thread was not raised: {error}");
            }
            raising.store(false, std::sync::atomic::Ordering::Release);
        });
    }

    /// Whether any view's sound reaches the viewer (page-rules.md RULE-27,
    /// DEC-7143): the sound helper runs, which it does only while it has
    /// an output device, and the setting Sound is on with a volume above 0.
    pub(super) fn sound_plays(&self) -> bool {
        self.sound.is_some() && self.settings.sound && self.settings.volume != 0
    }

    /// Whether `channel`'s sound reaches the viewer: sound plays and the
    /// channel's tab is not muted.
    pub(super) fn sound_heard(&self, channel: u32) -> bool {
        self.sound_plays() && !self.hearing.muted(channel)
    }

    /// Tells `channel`'s decoder whether its sound reaches the viewer, for
    /// what its open page's rules read as playing (RULE-27).
    pub(super) fn tell_sound_heard(&mut self, channel: u32) {
        let heard = self.sound_heard(channel);
        self.tell(channel, ToDecoder::SoundHeard(heard));
    }

    /// Tells every decoder whether its sound reaches the viewer: the sound
    /// helper started or ended, or the settings' sound or volume changed.
    pub(super) fn tell_sound_heard_all(&mut self) {
        let channels: Vec<u32> = self.decoders.keys().copied().collect();
        for channel in channels {
            self.tell_sound_heard(channel);
        }
    }

    /// Which channels sound, as the sound helper said: a sounding tab stays
    /// awake (decision 47) and shows its speaker.
    pub(super) fn sounding(&mut self, channels: &[u32]) -> Result<(), String> {
        self.sleep.set_sounding(channels);
        // Every window marks its own tabs among them.
        let here = self.session.window;
        for window in self.session.window_ids() {
            self.switch_window(window);
            self.send(&ToInterface::Sounding(channels.to_vec()))?;
        }
        self.switch_window(here);
        Ok(())
    }

    /// Starts the sound helper, whose messages arrive as events; when it
    /// cannot start, as on a Linux without the system's sound library, the
    /// browser runs silent (requirement 16.6).
    pub(super) fn start_sound(&mut self) {
        let Ok(broker) = self.broker().cloned() else { return };
        let mut child = match spawn(&broker, Program::Sound, &[], false) {
            Ok(child) => child,
            Err(error) => {
                self.log(Level::Error, None, &format!("no sound: {error}"));
                return;
            }
        };
        let (Some(output), Some(input)) = (child.stdout.take(), child.stdin.take()) else { return };
        let events = self.events.clone();
        relay(output, read_from_sound, events, Event::Sound, Event::SoundEnded);
        self.note(Level::Info, None, &format!("sound helper: confined: {}", child.report));
        self.sound = Some((child, Outbox::new(input)));
        // Before any sound: the helper holds every tab's sound to the
        // total this core's ledger holds them to (REQ-5524, DEC-7904
        // item 14), so the two refuse at the same figure.
        self.tell_sound(&ToSound::TotalHeld { samples: self.hearing.total_held() });
        let message = ToSound::Settings { sound: self.settings.sound, volume: self.settings.volume };
        self.tell_sound(&message);
        self.tell_sound_heard_all();
    }
}
