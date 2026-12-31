//! The sound helper's pipes, as their producers make them (REQ-8058 part
//! 4(b)): the trusted core's messages to the sound helper ([`ToSound`]),
//! the sound helper's to the trusted core ([`FromSound`]), and the voice
//! operations ([`Audio`]) a decoder sends the trusted core and the trusted
//! core passes on, beside its own.
//!
//! - A decoder's voice operations are what its voice sink makes
//!   (`decoder/src/voice_sink.rs`): a sound's length at most
//!   [`MAX_SOUND_SAMPLES`] (a longer one it refuses itself), samples cut
//!   into pieces of at most [`MAX_MESSAGE_SAMPLES`] and never empty, a
//!   bank only of a bank index below `MOST_BANKS` and of 1 to
//!   [`MAX_BANK_IMAGE`] bytes, and a local sound only of an instrument the
//!   trusted core takes (`core_takes`, the protocol's own
//!   `check_instrument`). A rule's `midi` action reaches the channel's own
//!   device at once; a script's device, by its local id, may be given the
//!   system real-time messages too (DEC-7960).
//! - The trusted core passes those on and adds its own: the view's watch
//!   list (RULE-33 item 2), a reset when the decoder ended, and the mute.
//! - The sound helper reports which views sound (`sound/src/process.rs`,
//!   a set, so in order and each once), one metered byte for each slot of
//!   the watch list it was given, and the refusals of its mixer, the
//!   instrument process and the render budget's ladder: every refusal but
//!   the trusted core's own [`Refusal::Budget`].

use neoteletext_audio::record::{synth8_KEYS_DUAL, synth8_KEYS_SPLIT, synth8_KEYS_WHOLE};
use neoteletext_audio::{CHANNELS, Codec, DUCK_PERCENT, MAX_FADE_MS, MAX_GAIN, MIN_FADE_MS, MOST_BANKS};
use neoteletext_rules::limits::{MAX_CUE, MAX_MIDI_DATA, MAX_PART, MAX_VARIANT};
use neoteletext_rules::table::{WATCH_ENVELOPE_LEVEL, WATCH_ENVELOPE_STAGE, WATCH_LEVEL, WATCH_VOICES};

use super::Source;
use crate::MAX_TABS;
use crate::audio::{
    Audio, CHANNEL_DEVICE, HIGHEST_RATE_HZ, LEAST_TOTAL_HELD_SAMPLES, LocalStart, MAX_BANK_IMAGE, MAX_LOCAL_SETUP, MAX_MESSAGE_SAMPLES, MAX_SOUND_SAMPLES,
    MAX_WATCH_SLOTS, MIDI_KIND_MASK, MIDI_STATUS_KINDS, MOST_AT, MOST_MESSAGE_BYTES, MOST_TOTAL_HELD_SAMPLES, REAL_TIME_STATUSES, SPECTRUM_BANDS, Sound,
    WATCH_BANDS, WatchSlot,
};
use crate::script::Refusal;
use crate::settings::MAX_VOLUME;
use crate::sound::{FromSound, MOST_PERCENT, MOST_THREAD_ID, RenderShare, ToSound};

/// The kinds of [`ToSound`], numbered as [`make_to_sound`] makes them.
pub(super) const TO_SOUND_KINDS: usize = 6;
/// The kinds of [`FromSound`], numbered as [`make_from_sound`] makes them.
pub(super) const FROM_SOUND_KINDS: usize = 9;

/// The voice operations a decoder makes, which [`audio`] draws among: all
/// but the trusted core's own three.
const DECODER_OPERATIONS: u8 = 17;
/// The trusted core's own: the watch list, the reset and the mute.
const CORE_OPERATIONS: u8 = 3;

/// The device that is the audio channel's own local sound, which a page's
/// rules and the server's records reach (`Audio::Local`'s device 0).
const OWN_DEVICE: u16 = 0;
/// The first of a script's devices: a script's device is its local id,
/// never 0 (script-api.md section 3.5.2).
const FIRST_SCRIPT_DEVICE: u16 = 1;
/// Channel pressure's kind (MIDI 1.0 Detailed Specification, "Channel
/// Voice Messages"): its one data byte is the first, and the second is
/// carried as 0 (script-api.md section 10.2, operation 33).
const CHANNEL_PRESSURE: u8 = 0xD0;
const _: () = assert!(matches!(MIDI_STATUS_KINDS, [_, _, _, _, _, CHANNEL_PRESSURE, _]));
/// The end of a system exclusive message (MIDI 1.0 Detailed
/// Specification, "System Exclusive Messages"), which a script's message
/// ends with (`script::batch::whole_system_exclusive`).
const END_OF_EXCLUSIVE: u8 = 0xF7;

/// A byte from 0 to `most`, biased to the edges.
fn byte_up_to(source: &mut Source<'_>, most: u8) -> u8 {
    u8::try_from(source.up_to(u64::from(most))).unwrap_or(most)
}

/// A 16-bit number from `least` to `most`, biased to the edges.
fn word_within(source: &mut Source<'_>, least: u16, most: u16) -> u16 {
    u16::try_from(source.within(u64::from(least), u64::from(most))).unwrap_or(most)
}

/// An audio channel, 0 to [`CHANNELS`] less one.
fn audio_channel(source: &mut Source<'_>) -> u8 {
    byte_up_to(source, CHANNELS.saturating_sub(1))
}

/// A sound: any handle of an OBJECT record and any generation of it.
fn sound(source: &mut Source<'_>) -> Sound {
    Sound { handle: source.u8(), generation: source.u16() }
}

/// One of the profile's sample rates; [`HIGHEST_RATE_HZ`], itself one, is
/// never taken from a list that is not empty.
fn rate(source: &mut Source<'_>) -> u32 {
    source.pick(&neoteletext_audio::SAMPLE_RATES).unwrap_or(HIGHEST_RATE_HZ)
}

/// A gain, 0 to [`MAX_GAIN`] per cent.
fn gain(source: &mut Source<'_>) -> u8 {
    byte_up_to(source, MAX_GAIN)
}

/// A fade, [`MIN_FADE_MS`] to [`MAX_FADE_MS`].
fn fade(source: &mut Source<'_>) -> u16 {
    word_within(source, MIN_FADE_MS, MAX_FADE_MS)
}

/// The other channels' level while a sound plays: a step of EN 300 708
/// Table 19, as the engine's `DUCK_PERCENT` lists them; the whole level,
/// itself one, is never taken from a list that is not empty.
fn duck(source: &mut Source<'_>) -> u8 {
    source.pick(&DUCK_PERCENT).unwrap_or(MOST_PERCENT)
}

/// A time offset after the step's anchor, 0 to [`MOST_AT`].
fn at(source: &mut Source<'_>) -> u16 {
    word_within(source, 0, MOST_AT)
}

/// A device: the channel's own, or a script's local id.
fn device(source: &mut Source<'_>) -> u16 {
    if source.bool() { OWN_DEVICE } else { script_device(source) }
}

/// A script's device, by its local id.
fn script_device(source: &mut Source<'_>) -> u16 {
    word_within(source, FIRST_SCRIPT_DEVICE, u16::MAX)
}

/// 1 to `most` samples, any values.
fn pcm(source: &mut Source<'_>, most: usize) -> Vec<i16> {
    let count = usize::try_from(source.within(1, u64::try_from(most).unwrap_or(u64::MAX))).unwrap_or(most);
    (0..count).map(|_| source.i16()).collect()
}

/// The instrument codes a local sound may name, as the trusted core takes
/// a decoder's start (`audio::check_instrument`, RULE-60): a family that
/// plays notes, the synth6581 family (REQ-7837) or an effect
/// (effects.md section 4); never a bank.
fn local_families() -> Vec<u8> {
    let effects = [Codec::tapeecho, Codec::hallreverb, Codec::bandvocoder, Codec::graphicequaliser].map(Codec::code);
    (0..=u8::MAX).filter(|code| Codec::is_family_code(*code) || *code == Codec::synth6581.code() || effects.contains(code)).collect()
}

/// A local sound's start (RULE-60, RULE-63) as a decoder's voice sink
/// makes it from the engine's.
fn local_start(source: &mut Source<'_>) -> LocalStart {
    let families = local_families();
    LocalStart {
        sound: sound(source),
        family: source.pick(&families).unwrap_or_else(|| Codec::synth6581.code()),
        variant: byte_up_to(source, MAX_VARIANT),
        option: source.pick(&[synth8_KEYS_WHOLE, synth8_KEYS_DUAL, synth8_KEYS_SPLIT]).unwrap_or(synth8_KEYS_WHOLE),
        split: byte_up_to(source, MAX_MIDI_DATA),
        gain: gain(source),
        fade_ms: fade(source),
        duck_percent: duck(source),
        setup: source.bytes(MAX_LOCAL_SETUP),
    }
}

/// One MIDI message for a device of an audio channel: a rule's `midi`
/// action (RULE-21), to the channel's own device at once, any channel
/// voice message; or a script's, to its device at its time, which may
/// also be a system real-time message with both data bytes 0 (DEC-7960).
fn local_midi(source: &mut Source<'_>) -> Audio {
    let channel = audio_channel(source);
    let scripts = source.bool();
    let (device, at) = if scripts { (script_device(source), at(source)) } else { (OWN_DEVICE, 0) };
    if scripts && source.bool() {
        let status = source.pick(&REAL_TIME_STATUSES).unwrap_or_default();
        return Audio::LocalMidi { channel, device, at, status, data1: 0, data2: 0 };
    }
    let kind = source.pick(&MIDI_STATUS_KINDS).unwrap_or_default();
    let status = kind | (source.u8() & !MIDI_KIND_MASK);
    let data1 = byte_up_to(source, MAX_MIDI_DATA);
    let data2 = if kind == CHANNEL_PRESSURE { 0 } else { byte_up_to(source, MAX_MIDI_DATA) };
    Audio::LocalMidi { channel, device, at, status, data1, data2 }
}

/// One whole system exclusive message after its `0xF0`, from a script:
/// data bytes, then the end, at most [`MOST_MESSAGE_BYTES`] in all
/// (script-api.md section 10.6).
fn system_exclusive(source: &mut Source<'_>) -> Vec<u8> {
    let data = source.count(MOST_MESSAGE_BYTES.saturating_sub(1));
    let mut bytes: Vec<u8> = (0..data).map(|_| byte_up_to(source, MAX_MIDI_DATA)).collect();
    bytes.push(END_OF_EXCLUSIVE);
    bytes
}

/// One voice operation a decoder makes (`decoder/src/voice_sink.rs`), of
/// every kind it sends the trusted core; never the trusted core's own
/// watch list, reset or mute, which a decoder's writer refuses.
pub(super) fn audio(source: &mut Source<'_>) -> Audio {
    decoder_operation(byte_up_to(source, DECODER_OPERATIONS.saturating_sub(1)), source)
}

/// One voice operation the trusted core passes the sound helper: a
/// decoder's, or one of its own three.
fn core_audio(source: &mut Source<'_>) -> Audio {
    let operation = byte_up_to(source, DECODER_OPERATIONS.saturating_add(CORE_OPERATIONS).saturating_sub(1));
    match operation.checked_sub(DECODER_OPERATIONS) {
        None => decoder_operation(operation, source),
        Some(0) => Audio::Watch(source.list(MAX_WATCH_SLOTS, watch_slot)),
        Some(1) => Audio::Reset,
        Some(_) => Audio::Mute(source.bool()),
    }
}

/// The decoder's operation numbered `operation`, 0 to
/// [`DECODER_OPERATIONS`] less one.
fn decoder_operation(operation: u8, source: &mut Source<'_>) -> Audio {
    match operation {
        0 => Audio::Define {
            sound: sound(source),
            rate_hz: rate(source),
            samples: u32::try_from(source.within(1, u64::from(MAX_SOUND_SAMPLES))).unwrap_or(MAX_SOUND_SAMPLES),
        },
        1 => {
            let sound = sound(source);
            let pcm = pcm(source, MAX_MESSAGE_SAMPLES);
            // Samples of a sound end within its length, at most
            // MAX_SOUND_SAMPLES.
            let room = MAX_SOUND_SAMPLES.saturating_sub(u32::try_from(pcm.len()).unwrap_or(MAX_SOUND_SAMPLES));
            Audio::Samples { sound, first: u32::try_from(source.up_to(u64::from(room))).unwrap_or(0), pcm }
        }
        2 => Audio::Forget(sound(source)),
        3 => Audio::Start {
            channel: audio_channel(source),
            sound: sound(source),
            gain: gain(source),
            fade_ms: fade(source),
            looped: source.bool(),
            duck_percent: duck(source),
            after_current: source.bool(),
            at: at(source),
        },
        4 => Audio::Stop { channel: audio_channel(source), fade_ms: fade(source), at: at(source) },
        5 => Audio::Gain { channel: audio_channel(source), gain: gain(source), fade_ms: fade(source), at: at(source) },
        6 => Audio::Stream { channel: audio_channel(source), sound: sound(source), rate_hz: rate(source) },
        7 => Audio::StreamSamples { channel: audio_channel(source), sound: sound(source), pcm: pcm(source, MAX_MESSAGE_SAMPLES) },
        8 => Audio::EndStream { channel: audio_channel(source), sound: sound(source) },
        9 => {
            let (channel, sound) = (audio_channel(source), sound(source));
            let index = u8::try_from(source.up_to(u64::try_from(MOST_BANKS.saturating_sub(1)).unwrap_or(0))).unwrap_or(0);
            let length = usize::try_from(source.within(1, u64::try_from(MAX_BANK_IMAGE).unwrap_or(u64::MAX))).unwrap_or(MAX_BANK_IMAGE);
            Audio::LocalBank { channel, sound, index, image: source.exactly(length) }
        }
        10 => Audio::Local { channel: audio_channel(source), device: device(source), at: at(source), start: local_start(source) },
        11 => local_midi(source),
        12 => Audio::LocalSystemExclusive { channel: audio_channel(source), device: script_device(source), at: at(source), bytes: system_exclusive(source) },
        13 => Audio::LocalEnd { channel: audio_channel(source), device: device(source), fade_ms: fade(source), at: at(source) },
        14 => Audio::LocalClear { channel: audio_channel(source), device: device(source) },
        15 => Audio::Anchor,
        _ => Audio::Cue { channel: audio_channel(source), sound: sound(source), position: source.u64(), number: byte_up_to(source, MAX_CUE) },
    }
}

/// One slot of a watch list, as a decoder makes it from its page's table
/// and its scripts' watches (RULE-33 item 1; script-api.md section 3.5.8):
/// a level is the audio channel's, part 0 and the channel's device; one of
/// its spectrum's bands is the same with the band as the part; an
/// envelope's or the voices' is of a part, of the channel's device or a
/// script's.
pub(super) fn watch_slot(source: &mut Source<'_>) -> WatchSlot {
    let channel = audio_channel(source);
    let kind = source.pick(&[WATCH_LEVEL, WATCH_BANDS, WATCH_ENVELOPE_STAGE, WATCH_ENVELOPE_LEVEL, WATCH_VOICES]).unwrap_or(WATCH_LEVEL);
    if kind == WATCH_LEVEL {
        return WatchSlot { channel, device: CHANNEL_DEVICE, kind, part: 0 };
    }
    if kind == WATCH_BANDS {
        let part = source.below(SPECTRUM_BANDS);
        return WatchSlot { channel, device: CHANNEL_DEVICE, kind, part: u8::try_from(part).unwrap_or(0) };
    }
    let device = if source.bool() { CHANNEL_DEVICE } else { script_device(source) };
    WatchSlot { channel, device, kind, part: byte_up_to(source, MAX_PART) }
}

/// A message of the kind numbered `kind` from the trusted core to the
/// sound helper; none past [`TO_SOUND_KINDS`].
pub(super) fn make_to_sound(kind: usize, source: &mut Source<'_>) -> Option<ToSound> {
    Some(match kind {
        0 => ToSound::Audio { channel: source.u32(), audio: core_audio(source) },
        1 => ToSound::Settings { sound: source.bool(), volume: byte_up_to(source, MAX_VOLUME) },
        2 => ToSound::Close,
        3 => ToSound::Instruments { channel: source.u32(), link: source.u32() },
        4 => ToSound::Unlink { link: source.u32() },
        5 => ToSound::TotalHeld { samples: source.within(LEAST_TOTAL_HELD_SAMPLES, MOST_TOTAL_HELD_SAMPLES) },
        _ => return None,
    })
}

/// A message of the kind numbered `kind` from the sound helper to the
/// trusted core; none past [`FROM_SOUND_KINDS`].
pub(super) fn make_from_sound(kind: usize, source: &mut Source<'_>) -> Option<FromSound> {
    Some(match kind {
        0 => {
            // A set of the views' channels (`sound/src/process.rs`): in
            // order, each once, one for each tab at most.
            let mut channels = source.list(MAX_TABS, Source::u32);
            channels.sort_unstable();
            channels.dedup();
            FromSound::Sounding(channels)
        }
        1 => FromSound::Metered { channel: source.u32(), values: source.bytes(MAX_WATCH_SLOTS) },
        2 => FromSound::LocalOverrun { channel: source.u32(), count: source.u16() },
        3 => FromSound::CueHeard { channel: source.u32(), audio_channel: audio_channel(source), number: byte_up_to(source, MAX_CUE) },
        4 => FromSound::Spent { channel: source.u32(), microseconds: source.u32() },
        5 => {
            let (channel, audio_channel, device) = (source.u32(), audio_channel(source), source.u16());
            let theirs: Vec<Refusal> = Refusal::ALL.iter().copied().filter(|what| *what != Refusal::Budget).collect();
            FromSound::LocalRefused { channel, audio_channel, device, what: source.pick(&theirs).unwrap_or(Refusal::Start) }
        }
        6 => FromSound::RenderShare {
            channel: source.u32(),
            share: RenderShare { used_percent: byte_up_to(source, MOST_PERCENT), fair_percent: byte_up_to(source, MOST_PERCENT) },
        },
        7 => FromSound::OutputThread { thread: u32::try_from(source.within(1, u64::from(MOST_THREAD_ID))).unwrap_or(MOST_THREAD_ID) },
        8 => FromSound::Unlinked { link: source.u32() },
        _ => return None,
    })
}

/// The kind number of `message` as [`make_to_sound`] numbers it.
#[cfg(test)]
pub(super) const fn to_sound_kind(message: &ToSound) -> usize {
    match message {
        ToSound::Audio { .. } => 0,
        ToSound::Settings { .. } => 1,
        ToSound::Close => 2,
        ToSound::Instruments { .. } => 3,
        ToSound::Unlink { .. } => 4,
        ToSound::TotalHeld { .. } => 5,
    }
}

/// The kind number of `message` as [`make_from_sound`] numbers it.
#[cfg(test)]
pub(super) const fn from_sound_kind(message: &FromSound) -> usize {
    match message {
        FromSound::Sounding(_) => 0,
        FromSound::Metered { .. } => 1,
        FromSound::LocalOverrun { .. } => 2,
        FromSound::CueHeard { .. } => 3,
        FromSound::Spent { .. } => 4,
        FromSound::LocalRefused { .. } => 5,
        FromSound::RenderShare { .. } => 6,
        FromSound::OutputThread { .. } => 7,
        FromSound::Unlinked { .. } => 8,
    }
}
