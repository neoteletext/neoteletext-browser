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
use protocol::sound::ToSound;

/// The most samples of sound the sound helper holds for one channel and
/// for every channel together (REQ-5524), which the sound helper also
/// holds itself to.
pub use protocol::audio::{MAX_HELD_SAMPLES, MAX_TOTAL_HELD_SAMPLES};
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
    /// The audio channel and device of each of those commands, for a
    /// script to be told (script-api.md section 3.5.9): device 0 for a
    /// command of the audio channel itself or of its own local sound.
    dropped_devices: BTreeSet<(u8, u16)>,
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

/// The most devices whose dropped commands are held to be told. The
/// trusted core takes them after every operation, so one is held at a
/// time; the bound keeps what a caller that takes them less often holds
/// to what a tick can pass, and a drop past it is counted, untold.
const MOST_DROPPED_DEVICES: u32 = protocol::rules::SOUND_COMMAND_BUDGET;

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

/// The trusted core's record of what is heard.
#[derive(Debug, Default)]
pub struct Hearing {
    channels: BTreeMap<u32, Heard>,
    held: u64,
}

impl Hearing {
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
        // RULE-52 item 5: at most `SOUND_COMMAND_BUDGET` sound commands a
        // tick from one view's decoder, however they arose, the rest
        // dropped and counted. A general protection of this core and the
        // sound helper, not a cap on a group (page-rules.md section 12.4).
        if let Some((audio_channel, device)) = command_device(&audio) {
            let tick = neoteletext_core::consts::presentation_tick_at_us(now_us);
            if tick != heard.commands_tick {
                heard.commands_tick = tick;
                heard.commands = 0;
            }
            if heard.commands >= protocol::rules::SOUND_COMMAND_BUDGET {
                heard.commands_dropped = heard.commands_dropped.saturating_add(1);
                if u32::try_from(heard.dropped_devices.len()).is_ok_and(|held| held < MOST_DROPPED_DEVICES) {
                    heard.dropped_devices.insert((audio_channel, device));
                }
                return None;
            }
            heard.commands = heard.commands.saturating_add(1);
        }
        let charge = |heard: &mut Heard, total: &mut u64, name: Held, samples: u32| -> Option<()> {
            let previous = u64::from(heard.sounds.get(&name).copied().unwrap_or(0));
            let held = heard.held.saturating_sub(previous).saturating_add(u64::from(samples));
            let all = total.saturating_sub(previous).saturating_add(u64::from(samples));
            if held > MAX_HELD_SAMPLES || all > MAX_TOTAL_HELD_SAMPLES {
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

    /// The sound commands of `channel`'s decoder the budget dropped since
    /// this was last asked (fault 10, RULE-52 item 5), and the audio
    /// channel and device of each, in order.
    pub fn take_commands_dropped(&mut self, channel: u32) -> (u32, Vec<(u8, u16)>) {
        self.channels
            .get_mut(&channel)
            .map_or((0, Vec::new()), |heard| (core::mem::take(&mut heard.commands_dropped), core::mem::take(&mut heard.dropped_devices).into_iter().collect()))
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
