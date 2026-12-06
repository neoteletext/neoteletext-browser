//! What of each channel's sound reaches the sound helper (`architecture.md`
//! section 6, the engine's area AUD, decisions 38 and 55). Every tab is
//! heard, as in a web browser: a background tab's sound keeps playing until
//! the user mutes it. Every voice operation is checked here again, as
//! frames are, and a ledger bounds the samples the decoders can make the
//! sound helper hold.

use std::collections::BTreeMap;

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
    /// The audio channels a local sound was started on and not stopped or
    /// replaced since (page-rules.md RULE-60).
    local: [bool; neoteletext_audio::CHANNELS as usize],
    /// Which of those local sounds are effects, which are not counted
    /// against `MOST_LOCAL_SOUNDS` (effects.md EFX-9): their memory is
    /// held to the instrument process's `MOST_EFFECT_BYTES` instead.
    effect: [bool; neoteletext_audio::CHANNELS as usize],
    /// The presentation tick the sound commands were last counted in, and
    /// how many passed in it (page-rules.md RULE-52 item 5).
    commands_tick: u32,
    commands: u32,
    /// Sound commands dropped by the budget since last taken (fault 10).
    commands_dropped: u32,
    /// The audio channels those commands were for, bit `n` audio channel
    /// `n`, for a script to be told (script-api.md section 3.5.9).
    dropped_channels: u8,
}

/// The effects' codec codes (effects.md EFX-1, the engine's DEC-7769 item
/// 4).
const EFFECT_CODES: core::ops::RangeInclusive<u8> = 22..=24;

/// The audio channel of a sound command (RULE-52 item 5): every operation
/// that starts, stops, ramps or plays on one, and none other.
fn command_channel(audio: &Audio) -> Option<u8> {
    match audio {
        Audio::Start { channel, .. }
        | Audio::Stop { channel, .. }
        | Audio::Gain { channel, .. }
        | Audio::Local { channel, .. }
        | Audio::LocalMidi { channel, .. }
        | Audio::LocalSystemExclusive { channel, .. } => Some(*channel),
        _ => None,
    }
}

impl Heard {
    /// A local sound of family `family` starts on audio channel `voice`,
    /// unless it would be a third instrument of the view
    /// (`MOST_LOCAL_SOUNDS`, RULE-60); an effect is not counted (EFX-9).
    fn local_started(&mut self, voice: u8, family: u8) -> Option<()> {
        let effect = EFFECT_CODES.contains(&family);
        let others = (0_u8..)
            .zip(self.local.iter().zip(self.effect.iter()))
            .filter(|(other, (local, other_effect))| **local && !**other_effect && *other != voice)
            .count();
        if !effect && others >= neoteletext_audio::MOST_LOCAL_SOUNDS {
            return None;
        }
        *self.local.get_mut(usize::from(voice))? = true;
        *self.effect.get_mut(usize::from(voice))? = effect;
        Some(())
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
        if let Some(audio_channel) = command_channel(&audio) {
            let tick = neoteletext_core::consts::presentation_tick_at_us(now_us);
            if tick != heard.commands_tick {
                heard.commands_tick = tick;
                heard.commands = 0;
            }
            if heard.commands >= protocol::rules::SOUND_COMMAND_BUDGET {
                heard.commands_dropped = heard.commands_dropped.saturating_add(1);
                heard.dropped_channels |= 1_u8.checked_shl(u32::from(audio_channel)).unwrap_or(0);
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
                // It replaces a local sound on that audio channel.
                if let Some(local) = heard.local.get_mut(usize::from(*voice)) {
                    *local = false;
                }
            }
            // A local sound (page-rules.md RULE-63): its fields were
            // bounded as the message was read; the bank image and the
            // setup block are passed on unread, as samples are. At most
            // `MOST_LOCAL_SOUNDS` play at once in a view (RULE-60), and a
            // MIDI message goes only to an audio channel a local sound
            // was started on (RULE-21). An effect is not counted (EFX-9).
            Audio::LocalBank { .. } | Audio::Gain { .. } => {}
            Audio::Local { channel: voice, start } => heard.local_started(*voice, start.family)?,
            Audio::LocalMidi { channel: voice, .. } | Audio::LocalSystemExclusive { channel: voice, .. } => {
                if !heard.local.get(usize::from(*voice)).copied().unwrap_or(false) {
                    return None;
                }
            }
            Audio::Stop { channel: voice, .. } => {
                if let Some(local) = heard.local.get_mut(usize::from(*voice)) {
                    *local = false;
                }
            }
            // Only the trusted core resets, mutes or gives a watch list;
            // the protocol refuses them from a decoder, and they are
            // refused here too.
            Audio::Reset | Audio::Mute(_) | Audio::Watch(_) | Audio::Pause(_) => return None,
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
    /// channels they were for, bit `n` audio channel `n`.
    pub fn take_commands_dropped(&mut self, channel: u32) -> (u32, u8) {
        self.channels.get_mut(&channel).map_or((0, 0), |heard| (core::mem::take(&mut heard.commands_dropped), core::mem::take(&mut heard.dropped_channels)))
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
