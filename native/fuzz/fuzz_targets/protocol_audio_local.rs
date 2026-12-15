//! The voice operations of a local sound and of metering (neoteletext-common's
//! page-rules.md RULE-63, RULE-83): whatever bytes a decoder or the
//! trusted core's pipe to the sound helper carries, an operation that is
//! read holds every bound, a decoder's is never a watch list or a pause,
//! and it writes back to the bytes that read as it; the second form's cue
//! points and the sound helper's cues heard and time spent hold theirs
//! (RULE-109, RULE-111, REQ-6626), and a view's render share is a whole
//! percentage (script-api.md section 3.7, DEC-7888). Every timed operation's offset is
//! within the schedule's horizon (script-api.md section 3.5.3), and a
//! device's refusal is never the budget's, which is a script's own.
#![no_main]

use libfuzzer_sys::fuzz_target;
use protocol::audio::{Audio, MAX_BANK_IMAGE, MAX_LOCAL_SETUP, MAX_LOCAL_SYSTEM_EXCLUSIVE, MAX_WATCH_SLOTS, MIDI_STATUS_KINDS, MOST_AT, REAL_TIME_STATUSES};
use protocol::decoder::{FromDecoder, read_from_decoder, write_to_core};
use protocol::rules::MAX_CUE;
use protocol::script::Refusal;
use protocol::sound::{FromSound, MOST_PERCENT, MOST_THREAD_ID, ToSound, read_from_sound, read_to_sound, write_from_sound, write_to_sound};

/// The audio channels of a view.
const CHANNELS: u8 = 4;
/// The codec codes of the families that have a local sound (RULE-60):
/// the synth6581 family's chip (REQ-7837), the families that play notes,
/// and the effects (effects.md section 4); never synth7's banks, 19.
const FAMILIES: core::ops::RangeInclusive<u8> = 12..=24;
/// synth7's banks' codec, which is no local sound.
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const synth7_BANKS: u8 = 19;
/// The bank indexes of a sound (MIDI-57).
const BANKS: u8 = 10;
/// A fade's range in milliseconds (RULE-63).
const FADES: core::ops::RangeInclusive<u16> = 5..=10_000;
/// Channel pressure's kind, which has one data byte (MIDI 1.0 Detailed
/// Specification, "Channel Voice Messages").
const CHANNEL_PRESSURE: u8 = 0xD0;

/// Holds one operation to the bounds of RULE-63.
fn check(audio: &Audio, from_decoder: bool) {
    match audio {
        Audio::LocalBank { channel, index, image, .. } => {
            assert!(*channel < CHANNELS && *index < BANKS);
            assert!(!image.is_empty() && image.len() <= MAX_BANK_IMAGE);
        }
        Audio::Local { channel, at, start, .. } => {
            assert!(*channel < CHANNELS && *at <= MOST_AT);
            assert!(FAMILIES.contains(&start.family) && start.family != synth7_BANKS);
            assert!(start.variant <= 2 && start.option <= 2 && start.split <= 127);
            assert!(start.gain <= 100 && FADES.contains(&start.fade_ms));
            assert!(start.setup.len() <= MAX_LOCAL_SETUP);
        }
        // Script-api.md section 3.5.4: any channel voice message, each
        // data byte 0 to 127, channel pressure with its one; to a script's
        // device also a real-time message, both data bytes 0.
        Audio::LocalMidi { channel, device, at, status, data1, data2 } => {
            assert!(*channel < CHANNELS && *at <= MOST_AT);
            let real_time = REAL_TIME_STATUSES.contains(status);
            assert!(MIDI_STATUS_KINDS.contains(&(status & 0xF0)) || (real_time && *device != 0 && *data1 == 0 && *data2 == 0));
            assert!(*data1 <= 127 && *data2 <= 127);
            assert!(status & 0xF0 != CHANNEL_PRESSURE || *data2 == 0);
        }
        // RULE-63's `LocalSystemExclusive`: one whole message after its
        // `0xF0`, ending at its `0xF7`, within the bound.
        Audio::LocalSystemExclusive { channel, at, bytes, .. } => {
            assert!(*channel < CHANNELS && *at <= MOST_AT);
            assert!(!bytes.is_empty() && bytes.len() <= MAX_LOCAL_SYSTEM_EXCLUSIVE);
            assert_eq!(bytes.iter().position(|&byte| byte >= 0x80), Some(bytes.len() - 1), "only the end is a status byte");
            assert_eq!(bytes.last(), Some(&0xF7));
        }
        Audio::LocalEnd { channel, fade_ms, at, .. } => assert!(*channel < CHANNELS && FADES.contains(fade_ms) && *at <= MOST_AT),
        Audio::LocalClear { channel, .. } => assert!(*channel < CHANNELS),
        Audio::Start { channel, at, .. } | Audio::Stop { channel, at, .. } | Audio::Gain { channel, at, .. } => assert!(*channel < CHANNELS && *at <= MOST_AT),
        Audio::Watch(slots) => {
            assert!(!from_decoder, "only the trusted core gives a watch list");
            assert!(slots.len() <= MAX_WATCH_SLOTS);
            for slot in slots {
                assert!(slot.channel < CHANNELS && (1..=4).contains(&slot.kind) && slot.part <= 15);
                assert!(slot.kind != 1 || slot.part == 0, "a level has no part");
            }
        }
        Audio::Cue { channel, number, .. } => assert!(*channel < CHANNELS && *number <= MAX_CUE),
        _ => {}
    }
}

fuzz_target!(|data: &[u8]| {
    let mut input = data;
    while let Ok(Some(message)) = read_from_decoder(&mut input) {
        if let FromDecoder::Audio(audio) = &message {
            check(audio, true);
            let mut written = Vec::new();
            assert!(write_to_core(&mut written, &message).is_ok(), "what was read is written");
            assert_eq!(read_from_decoder(&mut written.as_slice()).ok().flatten().as_ref(), Some(&message));
        }
    }
    let mut input = data;
    while let Ok(Some(message)) = read_to_sound(&mut input) {
        if let ToSound::Audio { audio, .. } = &message {
            check(audio, false);
            let mut written = Vec::new();
            assert!(write_to_sound(&mut written, &message).is_ok(), "what was read is written");
            assert_eq!(read_to_sound(&mut written.as_slice()).ok().flatten().as_ref(), Some(&message));
        }
    }
    // The sound helper's own messages: a metered report within the watch
    // list's bound.
    let mut input = data;
    while let Ok(Some(message)) = read_from_sound(&mut input) {
        match &message {
            FromSound::Metered { values, .. } => assert!(values.len() <= MAX_WATCH_SLOTS),
            FromSound::CueHeard { audio_channel, number, .. } => assert!(*audio_channel < CHANNELS && *number <= MAX_CUE),
            FromSound::LocalRefused { audio_channel, what, .. } => assert!(*audio_channel < CHANNELS && *what != Refusal::Budget),
            FromSound::RenderShare { share, .. } => assert!(share.used_percent <= MOST_PERCENT && share.fair_percent <= MOST_PERCENT),
            FromSound::OutputThread { thread } => assert!((1..=MOST_THREAD_ID).contains(thread)),
            _ => {}
        }
        let mut written = Vec::new();
        assert!(write_from_sound(&mut written, &message).is_ok());
        assert_eq!(read_from_sound(&mut written.as_slice()).ok().flatten().as_ref(), Some(&message), "it reads back as itself");
    }
});
