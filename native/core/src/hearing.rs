//! What of each channel's sound reaches the sound helper (`architecture.md`
//! section 6, the engine's area AUD, decisions 38 and 55). Every tab is
//! heard, as in a web browser: a background tab's sound keeps playing until
//! the user mutes it. Every voice operation is checked here again, as
//! frames are, and a ledger bounds the samples the decoders can make the
//! sound helper hold.

use std::collections::{BTreeMap, BTreeSet};

use interface_core::canvas::PageKey;
use protocol::audio::{Audio, Sound};
use protocol::decoder::ToDecoder;
use protocol::script::Refusal;
use protocol::sound::ToSound;

/// The most samples of sound the sound helper holds for one channel
/// (REQ-5524), which the sound helper also holds itself to; the total for
/// every channel together is sized from the machine's memory
/// ([`Hearing::new`]).
pub use protocol::audio::MAX_HELD_SAMPLES;
/// What a stream is charged in the ledger: two seconds at the highest
/// rate, above the 1.6-second ring the interface's mixer keeps of one, and
/// what the engine says a sink holds of a stream (its `STREAM_HELD_MS`).
pub const STREAM_HELD_SAMPLES: u32 = 48_000 * 2;
const _: () = assert!(STREAM_HELD_SAMPLES as u64 == 48_000 * neoteletext_audio::STREAM_HELD_MS / 1_000);

/// What the sound helper holds under one name: a stored sound, or a stream
/// of a sound on one audio channel (the engine's INT-37), so one sound may
/// stream on two audio channels at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Held {
    /// A sound defined whole.
    Stored(Sound),
    /// The stream of a sound on an audio channel.
    Stream(u8, Sound),
}

/// A message for a process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Send {
    /// To the decoder of a channel.
    Decoder(u32, ToDecoder),
    /// To the sound helper.
    Sound(ToSound),
}

/// What of one channel's sound reached the sound helper.
#[derive(Debug, Default)]
struct Heard {
    /// The page the user last opened in the channel's tab.
    opened: Option<u16>,
    /// Each defined sound and each stream, and what it is charged.
    sounds: BTreeMap<Held, u32>,
    held: u64,
    muted: bool,
    /// The devices started on each audio channel and not ended since
    /// (page-rules.md RULE-60; script-api.md section 3.5.2, several on a
    /// channel): the channel's own local sound, device 0, and a script's
    /// by its local id. There is no count of them (DEC-7904 item 14).
    devices: Devices,
    /// The presentation tick the sound commands were last counted in, and
    /// how many passed in it (page-rules.md RULE-52 item 5).
    commands_tick: u32,
    commands: u32,
    /// Sound commands dropped by the budget since last taken (fault 10).
    commands_dropped: u32,
    /// What was refused since last taken, for a script to be told as
    /// event 25 (script-api.md section 3.5.10): the audio channel, the
    /// device (0 for the audio channel itself or its own local sound) and
    /// why: a command past the budget, or a start of a sound the ledger
    /// refused to hold (TODO-6446).
    refused: BTreeSet<(u8, u16, Refusal)>,
    /// The sounds the ledger refused to hold since last taken, for the
    /// tab's console (TODO-6446): a refusal is never silent.
    held_refusals: Vec<HeldRefusal>,
}

/// A sound the ledger refused to hold, past what the sound helper may hold
/// for one channel or for every channel together (REQ-5524), told in the
/// tab's console as a page refused is (TODO-6446).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldRefusal {
    /// The sound.
    pub sound: Sound,
    /// The audio channel it was to stream on, or none for a sound stored
    /// whole.
    pub streamed_on: Option<u8>,
    /// The samples it would have held.
    pub samples: u32,
    /// What the tab's channel held then, against [`MAX_HELD_SAMPLES`].
    pub channel_held: u64,
    /// What every channel held then, against the shared total.
    pub all_held: u64,
    /// The shared total, what the machine's memory gives
    /// ([`Hearing::new`]), at least
    /// [`protocol::audio::LEAST_TOTAL_HELD_SAMPLES`];
    /// memory gives.
    pub all_limit: u64,
}

impl HeldRefusal {
    /// The console's line.
    #[must_use]
    pub fn sentence(&self) -> String {
        let Sound { handle, generation } = self.sound;
        let what = match self.streamed_on {
            Some(voice) => format!("the stream of handle {handle} generation {generation} on audio channel {voice}"),
            None => format!("the sound of handle {handle} generation {generation}"),
        };
        format!(
            "sound: {what} ({} samples) was not played: the sound helper would hold too much sound (this tab {} of {MAX_HELD_SAMPLES} samples, every tab {} of {})",
            self.samples, self.channel_held, self.all_held, self.all_limit
        )
    }
}

/// The device of a command of an audio channel itself (a start, a stop or
/// a ramp), which no device sends.
const CHANNEL_ITSELF: u16 = 0;

/// The audio channel and device of a sound command (RULE-52 item 5): every
/// operation that starts, stops, ramps, plays, clears or ends on one, and
/// none other. The anchor of a step's times is none.
fn command_device(audio: &Audio) -> Option<(u8, u16)> {
    match audio {
        Audio::Start { channel, .. } | Audio::Stop { channel, .. } | Audio::Gain { channel, .. } => Some((*channel, CHANNEL_ITSELF)),
        Audio::Local { channel, device, .. }
        | Audio::LocalMidi { channel, device, .. }
        | Audio::LocalSystemExclusive { channel, device, .. }
        | Audio::LocalEnd { channel, device, .. }
        | Audio::LocalClear { channel, device } => Some((*channel, *device)),
        _ => None,
    }
}

/// The most refusals held to be told, of devices and of sounds. The
/// trusted core takes them after every operation, so one is held at a
/// time; the bound keeps what a caller that takes them less often holds
/// to what a tick can pass, and a refusal past it is counted, untold.
const MOST_REFUSALS: u32 = protocol::rules::SOUND_COMMAND_BUDGET;

/// The device numbers an audio channel has: every `u16`.
const DEVICE_NUMBERS: usize = 1 << u16::BITS;
/// The bits of one word of [`Devices`].
const WORD_BITS: usize = u64::BITS as usize;
/// The words of [`Devices`]: a bit for every device of every audio channel,
/// 32 KiB a view, so that what a decoder can make this core hold is fixed
/// however many devices its scripts start.
const DEVICE_WORDS: usize = neoteletext_audio::CHANNELS as usize * DEVICE_NUMBERS / WORD_BITS;

/// The live devices of a view's audio channels, a bit each, made on the
/// first start.
#[derive(Debug, Default)]
struct Devices(Option<Box<[u64]>>);

impl Devices {
    /// The word and bit of `device` on `voice`.
    fn place(voice: u8, device: u16) -> (usize, u64) {
        let bit = usize::from(voice).saturating_mul(DEVICE_NUMBERS).saturating_add(usize::from(device));
        (bit / WORD_BITS, 1_u64 << (bit % WORD_BITS))
    }

    fn live(&self, voice: u8, device: u16) -> bool {
        let (word, bit) = Self::place(voice, device);
        self.0.as_ref().and_then(|words| words.get(word)).is_some_and(|held| held & bit != 0)
    }

    /// `device` starts on `voice`, or replaces the one of its number.
    fn start(&mut self, voice: u8, device: u16) -> Option<()> {
        let (word, bit) = Self::place(voice, device);
        let held = self.0.get_or_insert_with(|| vec![0; DEVICE_WORDS].into_boxed_slice()).get_mut(word)?;
        *held |= bit;
        Some(())
    }

    fn end(&mut self, voice: u8, device: u16) {
        let (word, bit) = Self::place(voice, device);
        if let Some(held) = self.0.as_mut().and_then(|words| words.get_mut(word)) {
            *held &= !bit;
        }
    }

    /// Every device on `voice` ends: a stop of the channel, or a sound
    /// started on it.
    fn end_all(&mut self, voice: u8) {
        let first = usize::from(voice).saturating_mul(DEVICE_NUMBERS) / WORD_BITS;
        if let Some(words) = self.0.as_mut().and_then(|words| words.get_mut(first..first.saturating_add(DEVICE_NUMBERS / WORD_BITS))) {
            words.fill(0);
        }
    }
}

impl Heard {
    /// RULE-52 item 5: at most `SOUND_COMMAND_BUDGET` sound commands a
    /// tick from one view's decoder, however they arose, the rest dropped,
    /// counted and refused to the script. A general protection of this
    /// core and the sound helper, not a cap on a group (page-rules.md
    /// section 12.4). Whether `audio` is within it, counted if so.
    fn within_command_budget(&mut self, audio: &Audio, now_us: u64) -> bool {
        let Some((audio_channel, device)) = command_device(audio) else { return true };
        let tick = neoteletext_core::consts::presentation_tick_at_us(now_us);
        if tick != self.commands_tick {
            self.commands_tick = tick;
            self.commands = 0;
        }
        if self.commands >= protocol::rules::SOUND_COMMAND_BUDGET {
            self.commands_dropped = self.commands_dropped.saturating_add(1);
            self.refuse(audio_channel, device, Refusal::Budget);
            return false;
        }
        self.commands = self.commands.saturating_add(1);
        true
    }

    /// Keeps a refusal for a script to be told, within [`MOST_REFUSALS`].
    fn refuse(&mut self, voice: u8, device: u16, what: Refusal) {
        if u32::try_from(self.refused.len()).is_ok_and(|held| held < MOST_REFUSALS) {
            self.refused.insert((voice, device, what));
        }
    }
}

/// What [`Hearing::take_refused`] gives.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Refused {
    /// Sound commands the budget dropped (fault 10).
    pub commands_dropped: u32,
    /// Each refusal's audio channel, device and reason, for event 25.
    pub devices: Vec<(u8, u16, Refusal)>,
    /// The sounds the ledger refused to hold.
    pub held: Vec<HeldRefusal>,
}

/// The trusted core's record of what is heard.
#[derive(Debug)]
pub struct Hearing {
    channels: BTreeMap<u32, Heard>,
    held: u64,
    /// The most samples every channel together may make the sound helper
    /// hold: sized once from the machine's memory, and the figure the sound
    /// helper is told and holds itself to (REQ-5524, DEC-7904 item 14).
    total_held: u64,
}

impl Default for Hearing {
    /// The ledger of a machine whose memory is not known: the least total.
    fn default() -> Self {
        Self::new(protocol::audio::LEAST_TOTAL_HELD_SAMPLES)
    }
}

impl Hearing {
    /// A ledger whose channels together hold at most `total_held` samples:
    /// what `protocol::audio::total_held_samples` gives for the machine,
    /// told to the sound helper too ([`Hearing::total_held`]).
    #[must_use]
    pub fn new(total_held: u64) -> Self {
        Self { channels: BTreeMap::new(), held: 0, total_held }
    }

    /// The most samples every channel together may hold, which the sound
    /// helper is told before any sound (`ToSound::TotalHeld`), so that it
    /// refuses at the same figure as this ledger.
    #[must_use]
    pub fn total_held(&self) -> u64 {
        self.total_held
    }

    /// The interface reports the page the user opened in the active tab,
    /// whose channel is `active`. Only a page of that channel counts. Other
    /// tabs keep the page they had open, and its sound.
    pub fn open(&mut self, active: Option<u32>, key: Option<PageKey>) -> Vec<Send> {
        let Some(active) = active else { return Vec::new() };
        let page = key.filter(|key| key.channel == active).map(|key| key.page);
        let heard = self.channels.entry(active).or_default();
        if page == heard.opened {
            return Vec::new();
        }
        heard.opened = page;
        vec![Send::Decoder(active, ToDecoder::Opened(page))]
    }

    /// The user muted or unmuted `channel`'s tab: what to tell the sound
    /// helper, if it changed.
    pub fn mute(&mut self, channel: u32, muted: bool) -> Option<Send> {
        let heard = self.channels.entry(channel).or_default();
        if heard.muted == muted {
            return None;
        }
        heard.muted = muted;
        Some(Send::Sound(ToSound::Audio { channel, audio: Audio::Mute(muted) }))
    }

    /// Whether the user muted `channel`'s tab.
    #[must_use]
    pub fn muted(&self, channel: u32) -> bool {
        self.channels.get(&channel).is_some_and(|heard| heard.muted)
    }

    /// A voice operation from the decoder of `channel`: what to pass on, if
    /// anything. An operation on a sound never defined, beyond its length,
    /// or beyond the ledger is dropped.
    pub fn decoded(&mut self, channel: u32, audio: Audio, now_us: u64) -> Option<ToSound> {
        let heard = self.channels.entry(channel).or_default();
        if !heard.within_command_budget(&audio, now_us) {
            return None;
        }
        // A sound past the ledger is refused, and the refusal kept for the
        // tab's console (TODO-6446); its start is then refused too, below.
        let all_limit = self.total_held;
        let charge = |heard: &mut Heard, total: &mut u64, name: Held, samples: u32| -> Option<()> {
            let previous = u64::from(heard.sounds.get(&name).copied().unwrap_or(0));
            let held = heard.held.saturating_sub(previous).saturating_add(u64::from(samples));
            let all = total.saturating_sub(previous).saturating_add(u64::from(samples));
            if held > MAX_HELD_SAMPLES || all > all_limit {
                let (sound, streamed_on) = match name {
                    Held::Stored(sound) => (sound, None),
                    Held::Stream(voice, sound) => (sound, Some(voice)),
                };
                if u32::try_from(heard.held_refusals.len()).is_ok_and(|told| told < MOST_REFUSALS) {
                    heard.held_refusals.push(HeldRefusal { sound, streamed_on, samples, channel_held: heard.held, all_held: *total, all_limit });
                }
                return None;
            }
            heard.held = held;
            *total = all;
            heard.sounds.insert(name, samples);
            Some(())
        };
        let release = |heard: &mut Heard, total: &mut u64, name: Held| -> Option<()> {
            let length = u64::from(heard.sounds.remove(&name)?);
            heard.held = heard.held.saturating_sub(length);
            *total = total.saturating_sub(length);
            Some(())
        };
        match &audio {
            Audio::Define { sound, samples, .. } => charge(heard, &mut self.held, Held::Stored(*sound), *samples)?,
            Audio::Stream { channel: voice, sound, .. } => charge(heard, &mut self.held, Held::Stream(*voice, *sound), STREAM_HELD_SAMPLES)?,
            Audio::Samples { sound, first, pcm } => {
                let length = heard.sounds.get(&Held::Stored(*sound))?;
                let end = u64::from(*first).saturating_add(u64::try_from(pcm.len()).unwrap_or(u64::MAX));
                if end > u64::from(*length) {
                    return None;
                }
            }
            Audio::StreamSamples { channel: voice, sound, .. } => {
                heard.sounds.get(&Held::Stream(*voice, *sound))?;
            }
            Audio::EndStream { channel: voice, sound } => release(heard, &mut self.held, Held::Stream(*voice, *sound))?,
            // The sound and every stream of it, on any audio channel.
            Audio::Forget(sound) => {
                let names: Vec<Held> = heard
                    .sounds
                    .keys()
                    .copied()
                    .filter(|name| match name {
                        Held::Stored(held) | Held::Stream(_, held) => held == sound,
                    })
                    .collect();
                if names.is_empty() {
                    return None;
                }
                for name in names {
                    release(heard, &mut self.held, name)?;
                }
            }
            // A start plays the stream of its sound on its audio channel, or
            // the sound stored whole.
            Audio::Start { channel: voice, sound, .. } => {
                if !heard.sounds.contains_key(&Held::Stream(*voice, *sound)) && !heard.sounds.contains_key(&Held::Stored(*sound)) {
                    // Its sound was refused past the ledger, or never
                    // defined: the play is told as a start refused
                    // (script-api.md section 3.5.10, TODO-6446).
                    heard.refuse(*voice, CHANNEL_ITSELF, Refusal::Start);
                    return None;
                }
                // It ends every device on that audio channel.
                heard.devices.end_all(*voice);
            }
            // A device (page-rules.md RULE-63; script-api.md section
            // 3.5.2): its fields were bounded as the message was read; the
            // bank image and the setup block are passed on unread, as
            // samples are. Any number play at once (DEC-7904 item 14: the
            // sound helper bounds their time instead), and a message, a
            // clear or an end goes only to a device started and not ended
            // (RULE-21).
            Audio::LocalBank { .. } | Audio::Gain { .. } | Audio::Anchor => {}
            Audio::Local { channel: voice, device, .. } => heard.devices.start(*voice, *device)?,
            Audio::LocalMidi { channel: voice, device, .. }
            | Audio::LocalSystemExclusive { channel: voice, device, .. }
            | Audio::LocalClear { channel: voice, device } => {
                if !heard.devices.live(*voice, *device) {
                    return None;
                }
            }
            Audio::LocalEnd { channel: voice, device, .. } => {
                if !heard.devices.live(*voice, *device) {
                    return None;
                }
                heard.devices.end(*voice, *device);
            }
            Audio::Stop { channel: voice, .. } => heard.devices.end_all(*voice),
            // Only the trusted core resets, mutes or gives a watch list;
            // the protocol refuses them from a decoder, and they are
            // refused here too.
            Audio::Reset | Audio::Mute(_) | Audio::Watch(_) => return None,
            // A cue mark of a sound the view has (RULE-109): of a stream
            // on its audio channel or a sound stored whole.
            Audio::Cue { channel: voice, sound, .. } => {
                if !heard.sounds.contains_key(&Held::Stream(*voice, *sound)) && !heard.sounds.contains_key(&Held::Stored(*sound)) {
                    return None;
                }
            }
        }
        Some(ToSound::Audio { channel, audio })
    }

    /// What was refused of `channel`'s decoder since this was last asked:
    /// the sound commands the budget dropped (fault 10, RULE-52 item 5);
    /// the audio channel, device and reason of each refusal for a script
    /// to be told (event 25), in order; and the sounds the ledger refused
    /// to hold, for the tab's console (TODO-6446).
    pub fn take_refused(&mut self, channel: u32) -> Refused {
        self.channels.get_mut(&channel).map_or_else(Refused::default, |heard| Refused {
            commands_dropped: core::mem::take(&mut heard.commands_dropped),
            devices: core::mem::take(&mut heard.refused).into_iter().collect(),
            held: core::mem::take(&mut heard.held_refusals),
        })
    }

    /// `channel`'s decoder was replaced by a new one, which holds no sound
    /// and was told no page (the trusted core's `grow_decoder`): what the
    /// old one had the sound helper hold is let go of, as for a channel
    /// gone, and the new one is told the page open, without which its
    /// audio receiver starts no page's sound (the engine's REQ-AUD-012,
    /// TODO-7903). The tab stays muted if it was.
    pub fn decoder_replaced(&mut self, channel: u32) -> Vec<Send> {
        let Some(heard) = self.channels.remove(&channel) else { return Vec::new() };
        self.held = self.held.saturating_sub(heard.held);
        self.channels.insert(channel, Heard { opened: heard.opened, muted: heard.muted, ..Heard::default() });
        let mut sends = vec![Send::Sound(ToSound::Audio { channel, audio: Audio::Reset })];
        // The sound helper's reset forgets the mute with the rest.
        if heard.muted {
            sends.push(Send::Sound(ToSound::Audio { channel, audio: Audio::Mute(true) }));
        }
        if heard.opened.is_some() {
            sends.push(Send::Decoder(channel, ToDecoder::Opened(heard.opened)));
        }
        sends
    }

    /// `channel` has no decoder any more (its tab closed or moved on, or
    /// the decoder ended): its sounds go.
    pub fn channel_gone(&mut self, channel: u32) -> Vec<Send> {
        let Some(heard) = self.channels.remove(&channel) else { return Vec::new() };
        self.held = self.held.saturating_sub(heard.held);
        vec![Send::Sound(ToSound::Audio { channel, audio: Audio::Reset })]
    }
}

#[cfg(test)]
mod tests;
