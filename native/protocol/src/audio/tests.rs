//! The voice operations' tests: every operation round trips on both pipes,
//! a decoder cannot reset or mute, and every bound is kept.

use super::*;
use crate::decoder::{FromDecoder, ToDecoder, read_from_core as decoder_reads, read_from_decoder, write_to_core as decoder_writes, write_to_decoder};
use crate::sound::{ToSound, read_to_sound, write_to_sound};
use crate::{ToCore, read_from_interface, write_to_core};
use interface_core::canvas::PageKey;

const SOUND: Sound = Sound { handle: 3, generation: 9 };

fn every_operation() -> Vec<Audio> {
    vec![
        Audio::Define { sound: SOUND, rate_hz: 22_050, samples: 44_100 },
        Audio::Samples { sound: SOUND, first: 1000, pcm: vec![-32_768, 0, 32_767] },
        Audio::Forget(SOUND),
        Audio::Start { channel: 3, sound: SOUND, gain: 80, fade_ms: 5, looped: true, duck_percent: 25, after_current: true, at: MOST_AT },
        Audio::Stop { channel: 0, fade_ms: 10_000, at: 0 },
        Audio::Gain { channel: 1, gain: 0, fade_ms: 50, at: 1 },
        Audio::Anchor,
        Audio::Stream { channel: 2, sound: SOUND, rate_hz: 8_000 },
        Audio::StreamSamples { channel: 2, sound: SOUND, pcm: vec![1, -1] },
        Audio::EndStream { channel: 3, sound: SOUND },
    ]
}

#[test]
fn every_operation_round_trips_on_both_pipes() {
    for audio in every_operation() {
        let mut bytes = Vec::new();
        decoder_writes(&mut bytes, &FromDecoder::Audio(audio.clone())).unwrap();
        assert_eq!(read_from_decoder(&mut bytes.as_slice()).unwrap(), Some(FromDecoder::Audio(audio.clone())));
        let mut bytes = Vec::new();
        write_to_sound(&mut bytes, &ToSound::Audio { channel: 7, audio: audio.clone() }).unwrap();
        assert_eq!(read_to_sound(&mut bytes.as_slice()).unwrap(), Some(ToSound::Audio { channel: 7, audio }));
    }
    for audio in [Audio::Reset, Audio::Mute(true), Audio::Mute(false)] {
        let mut bytes = Vec::new();
        write_to_sound(&mut bytes, &ToSound::Audio { channel: 1, audio: audio.clone() }).unwrap();
        assert_eq!(read_to_sound(&mut bytes.as_slice()).unwrap(), Some(ToSound::Audio { channel: 1, audio }));
    }
    for message in [ToDecoder::Opened(Some(0x123)), ToDecoder::Opened(None)] {
        let mut bytes = Vec::new();
        write_to_decoder(&mut bytes, &message).unwrap();
        assert_eq!(decoder_reads(&mut bytes.as_slice()).unwrap(), Some(message));
    }
    for message in
        [ToCore::Opened(Some(PageKey { channel: 4, page: 0x100 })), ToCore::Opened(None), ToCore::MuteTab(2), ToCore::MuteAll(true), ToCore::MuteAll(false)]
    {
        let mut bytes = Vec::new();
        write_to_core(&mut bytes, &message).unwrap();
        assert_eq!(read_from_interface(&mut bytes.as_slice()).unwrap(), Some(message));
    }
}

#[test]
fn a_decoder_cannot_reset_or_mute_the_interface() {
    assert!(matches!(decoder_writes(&mut Vec::new(), &FromDecoder::Audio(Audio::Reset)), Err(ProtocolError::BadValue("audio operation"))));
    assert!(matches!(decoder_writes(&mut Vec::new(), &FromDecoder::Audio(Audio::Mute(false))), Err(ProtocolError::BadValue("audio operation"))));
    // Written by hand, as a hostile decoder would, it is refused too.
    let bytes = [67, 0, 0, 0, 1, OP_RESET];
    assert!(matches!(read_from_decoder(&mut bytes.as_slice()), Err(ProtocolError::BadValue("audio operation"))));
}

#[test]
fn every_bound_is_kept() {
    let refused = |audio: Audio, why: &str| {
        let result = decoder_writes(&mut Vec::new(), &FromDecoder::Audio(audio.clone()));
        assert!(matches!(result, Err(ProtocolError::BadValue(reason)) if reason == why), "{audio:?}: {result:?}");
    };
    refused(Audio::Define { sound: SOUND, rate_hz: 12_345, samples: 10 }, "sample rate");
    refused(Audio::Define { sound: SOUND, rate_hz: 8_000, samples: 0 }, "sound length");
    refused(Audio::Define { sound: SOUND, rate_hz: 8_000, samples: MAX_SOUND_SAMPLES + 1 }, "sound length");
    refused(Audio::Samples { sound: SOUND, first: 0, pcm: vec![] }, "samples");
    refused(Audio::Samples { sound: SOUND, first: 0, pcm: vec![0; MAX_MESSAGE_SAMPLES + 1] }, "samples");
    refused(Audio::Samples { sound: SOUND, first: MAX_SOUND_SAMPLES, pcm: vec![0] }, "samples beyond the sound");
    refused(Audio::Samples { sound: SOUND, first: u32::MAX, pcm: vec![0] }, "samples beyond the sound");
    refused(Audio::Stream { channel: 0, sound: SOUND, rate_hz: 12_345 }, "sample rate");
    refused(Audio::StreamSamples { channel: 0, sound: SOUND, pcm: vec![] }, "samples");
    refused(Audio::StreamSamples { channel: 0, sound: SOUND, pcm: vec![0; MAX_MESSAGE_SAMPLES + 1] }, "samples");
    // A stream names one of the profile's audio channels.
    refused(Audio::Stream { channel: CHANNELS, sound: SOUND, rate_hz: 8_000 }, "audio channel");
    refused(Audio::StreamSamples { channel: CHANNELS, sound: SOUND, pcm: vec![0] }, "audio channel");
    refused(Audio::EndStream { channel: CHANNELS, sound: SOUND }, "audio channel");
    let start =
        |channel, gain, fade_ms, duck_percent| Audio::Start { channel, sound: SOUND, gain, fade_ms, looped: false, duck_percent, after_current: false, at: 0 };
    refused(start(4, 100, 5, 100), "audio channel");
    refused(start(0, 101, 5, 100), "gain");
    refused(start(0, 100, 4, 100), "fade");
    refused(start(0, 100, 10_001, 100), "fade");
    refused(start(0, 100, 5, 50), "duck");
    refused(
        Audio::Start { channel: 0, sound: SOUND, gain: 1, fade_ms: 5, looped: false, duck_percent: 100, after_current: false, at: MOST_AT + 1 },
        "time offset",
    );
    refused(Audio::Stop { channel: 0, fade_ms: 5, at: MOST_AT + 1 }, "time offset");
    refused(Audio::Gain { channel: 0, gain: 1, fade_ms: 5, at: MOST_AT + 1 }, "time offset");
    // An odd byte of samples, unknown flags and an unknown operation.
    for (bytes, why) in [
        (vec![67, 0, 0, 0, 9, OP_SAMPLES, 0, 0, 0, 0, 0, 0, 0, 1], "samples"),
        (vec![67, 0, 0, 0, 10, OP_START, 0, 0, 0, 0, 100, 0, 5, 100, 4], "audio flags"),
        (vec![67, 0, 0, 0, 1, 99], "audio operation"),
    ] {
        let result = read_from_decoder(&mut bytes.as_slice()).map(|_| ());
        assert!(matches!(result, Err(ProtocolError::BadValue(reason)) if reason == why), "{bytes:?}: {result:?}");
    }
}

fn local_start() -> LocalStart {
    LocalStart { sound: SOUND, family: 14, variant: 1, option: 0, split: 0, gain: 100, fade_ms: 5, duck_percent: 100, setup: vec![0, 3, 0, 0xC0, 0] }
}

fn local_operations() -> Vec<Audio> {
    vec![
        Audio::LocalBank { channel: 0, sound: SOUND, index: 9, image: vec![7; MAX_BANK_IMAGE] },
        Audio::LocalBank { channel: 3, sound: SOUND, index: 0, image: vec![1] },
        Audio::Local { channel: 1, device: 0, at: 0, start: local_start() },
        Audio::Local { channel: 1, device: 0, at: 0, start: LocalStart { family: 17, option: 2, split: 60, setup: vec![0; MAX_LOCAL_SETUP], ..local_start() } },
        Audio::Local { channel: 1, device: 0, at: 0, start: LocalStart { setup: vec![], ..local_start() } },
        Audio::LocalMidi { channel: 2, device: 0, at: 0, status: 0x90, data1: 60, data2: 127 },
        Audio::LocalMidi { channel: 2, device: 0, at: 0, status: 0x8F, data1: 0, data2: 0 },
        Audio::LocalMidi { channel: 2, device: 0, at: 0, status: 0xB3, data1: 7, data2: 100 },
        Audio::LocalMidi { channel: 2, device: 0, at: 0, status: 0xC0, data1: 5, data2: 0 },
        Audio::LocalMidi { channel: 2, device: 0, at: 0, status: 0xE1, data1: 0, data2: 64 },
        Audio::LocalMidi { channel: 2, device: u16::MAX, at: MOST_AT, status: 0xA1, data1: 60, data2: 127 },
        Audio::LocalMidi { channel: 2, device: 7, at: 1, status: 0xDF, data1: 127, data2: 0 },
        Audio::LocalMidi { channel: 2, device: 7, at: 1, status: 0xF8, data1: 0, data2: 0 },
        Audio::Local { channel: 2, device: 7, at: MOST_AT, start: local_start() },
        Audio::LocalEnd { channel: 2, device: 7, fade_ms: 5, at: MOST_AT },
        Audio::LocalClear { channel: 3, device: 0 },
        Audio::Local { channel: 0, device: 0, at: 0, start: LocalStart { family: 12, variant: 1, option: 1, ..local_start() } },
        Audio::LocalSystemExclusive { channel: 3, device: 0, at: 0, bytes: vec![0x2D, 0x4E, 0, 0, 0, 1, 0, 0, 0, 0, 0x44, 0xF7] },
        Audio::LocalSystemExclusive { channel: 0, device: 0, at: 0, bytes: [vec![0x7F; MAX_LOCAL_SYSTEM_EXCLUSIVE - 1], vec![0xF7]].concat() },
    ]
}

/// RULE-63 (REQ-6535): the local sound's operations round trip on both
/// pipes at their bounds, and the watch list on the trusted core's alone.
#[test]
fn the_local_operations_round_trip_on_both_pipes() {
    for audio in local_operations() {
        let mut bytes = Vec::new();
        decoder_writes(&mut bytes, &FromDecoder::Audio(audio.clone())).unwrap();
        assert_eq!(read_from_decoder(&mut bytes.as_slice()).unwrap(), Some(FromDecoder::Audio(audio.clone())));
        let mut bytes = Vec::new();
        write_to_sound(&mut bytes, &ToSound::Audio { channel: 7, audio: audio.clone() }).unwrap();
        assert_eq!(read_to_sound(&mut bytes.as_slice()).unwrap(), Some(ToSound::Audio { channel: 7, audio }));
    }
    let slots = |count: usize| {
        (0..count).map(|slot| WatchSlot { channel: 3, device: CHANNEL_DEVICE, kind: 4, part: u8::try_from(slot % 16).unwrap() }).collect::<Vec<_>>()
    };
    for watch in
        [Audio::Watch(vec![]), Audio::Watch(vec![WatchSlot { channel: 0, device: CHANNEL_DEVICE, kind: 1, part: 0 }]), Audio::Watch(slots(MAX_WATCH_SLOTS))]
    {
        let mut bytes = Vec::new();
        write_to_sound(&mut bytes, &ToSound::Audio { channel: 1, audio: watch.clone() }).unwrap();
        assert_eq!(read_to_sound(&mut bytes.as_slice()).unwrap(), Some(ToSound::Audio { channel: 1, audio: watch }));
    }
    assert!(write_to_sound(&mut Vec::new(), &ToSound::Audio { channel: 1, audio: Audio::Watch(slots(MAX_WATCH_SLOTS + 1)) }).is_err());
}

/// DEC-7904 item 14 (gap M8): a sound has no two-minute cap; its length is
/// bounded by one channel's share of what the sound helper holds. Five
/// minutes at the highest rate is carried, and one sample past the share
/// is not. Fails on the code before it, which refused anything past two
/// minutes.
#[test]
fn a_sound_longer_than_two_minutes_is_carried_within_a_channels_share() {
    const FIVE_MINUTES_SECONDS: u32 = 300;
    const FIVE_MINUTES: u32 = HIGHEST_RATE_HZ * FIVE_MINUTES_SECONDS;
    const LAST_OF_FIVE_MINUTES: u32 = FIVE_MINUTES - 1;
    assert_eq!(u64::from(MAX_SOUND_SAMPLES), MAX_HELD_SAMPLES);
    for samples in [FIVE_MINUTES, MAX_SOUND_SAMPLES] {
        let define = Audio::Define { sound: SOUND, rate_hz: HIGHEST_RATE_HZ, samples };
        let mut bytes = Vec::new();
        decoder_writes(&mut bytes, &FromDecoder::Audio(define.clone())).unwrap();
        assert_eq!(read_from_decoder(&mut bytes.as_slice()).unwrap(), Some(FromDecoder::Audio(define)));
    }
    let last = Audio::Samples { sound: SOUND, first: LAST_OF_FIVE_MINUTES, pcm: vec![0] };
    assert!(decoder_writes(&mut Vec::new(), &FromDecoder::Audio(last)).is_ok(), "the last sample of five minutes");
    assert!(
        decoder_writes(&mut Vec::new(), &FromDecoder::Audio(Audio::Define { sound: SOUND, rate_hz: HIGHEST_RATE_HZ, samples: MAX_SOUND_SAMPLES + 1 })).is_err()
    );
}

/// DEC-7904 item 14 (gap M8): the total every tab's sound may hold is an
/// eighth of the machine's memory, never below two channels' worth (the
/// figure before) nor above every tab's whole share, and the least when
/// the machine does not say. Does not compile on the code before it,
/// whose total was a constant.
#[test]
fn the_total_held_follows_the_machines_memory_within_its_bounds() {
    const GIB: u64 = 1 << 30;
    assert_eq!(total_held_samples(None), LEAST_TOTAL_HELD_SAMPLES);
    assert_eq!(LEAST_TOTAL_HELD_SAMPLES, 2 * MAX_HELD_SAMPLES, "never below the figure before");
    assert_eq!(total_held_samples(Some(GIB / 4)), LEAST_TOTAL_HELD_SAMPLES, "a small machine has the least");
    // An eighth of 8 GiB is 1 GiB: 512 Mi samples, 32 channels' worth.
    assert_eq!(total_held_samples(Some(8 * GIB)), GIB / 2);
    assert_eq!(total_held_samples(Some(8 * GIB)), 32 * MAX_HELD_SAMPLES);
    assert_eq!(total_held_samples(Some(u64::MAX)), MOST_TOTAL_HELD_SAMPLES, "never past every tab's share");
}

/// Script-api.md section 3.5.8 (gap M3): a watch slot names the device it
/// meters, so a script's device is metered apart from the others on its
/// channel; a level is the audio channel's, and a level slot naming a
/// device is refused. Does not compile on the code before it, whose slot
/// had no device.
#[test]
fn a_watch_slot_carries_its_device_and_a_level_names_none() {
    const SCRIPT_DEVICE: u16 = 0x1234;
    let watch = Audio::Watch(vec![
        WatchSlot { channel: 2, device: SCRIPT_DEVICE, kind: WATCH_VOICES, part: 1 },
        WatchSlot { channel: 2, device: CHANNEL_DEVICE, kind: WATCH_VOICES, part: 1 },
    ]);
    let mut bytes = Vec::new();
    write_to_sound(&mut bytes, &ToSound::Audio { channel: 1, audio: watch.clone() }).unwrap();
    assert_eq!(read_to_sound(&mut bytes.as_slice()).unwrap(), Some(ToSound::Audio { channel: 1, audio: watch }));
    let level = Audio::Watch(vec![WatchSlot { channel: 2, device: SCRIPT_DEVICE, kind: WATCH_LEVEL, part: 0 }]);
    assert!(write_to_sound(&mut Vec::new(), &ToSound::Audio { channel: 1, audio: level }).is_err());
}

/// RULE-63 (REQ-6535): the decoder may not send `Watch`, which is the
/// trusted core's alone.
#[test]
fn a_decoder_cannot_send_a_watch_list() {
    assert!(decoder_writes(&mut Vec::new(), &FromDecoder::Audio(Audio::Watch(vec![]))).is_err());
    let mut payload = Vec::new();
    push(&mut payload, &Audio::Watch(vec![WatchSlot { channel: 0, device: CHANNEL_DEVICE, kind: 1, part: 0 }]), Sender::Core).unwrap();
    assert!(read(&mut Fields::new(&payload), Sender::Decoder).is_err());
}

/// RULE-63, RULE-21 (REQ-6535): each field of the local operations is
/// held to its bound.
#[test]
fn local_operations_out_of_bounds_are_refused() {
    let refused = |audio: Audio| decoder_writes(&mut Vec::new(), &FromDecoder::Audio(audio)).is_err();
    assert!(refused(Audio::LocalBank { channel: 4, sound: SOUND, index: 0, image: vec![1] }));
    assert!(refused(Audio::LocalBank { channel: 0, sound: SOUND, index: 10, image: vec![1] }), "ten banks, 0 to 9");
    assert!(refused(Audio::LocalBank { channel: 0, sound: SOUND, index: 0, image: vec![] }));
    assert!(refused(Audio::LocalBank { channel: 0, sound: SOUND, index: 0, image: vec![0; MAX_BANK_IMAGE + 1] }));
    let local = |change: &dyn Fn(&mut LocalStart)| {
        let mut start = local_start();
        change(&mut start);
        refused(Audio::Local { channel: 0, device: 0, at: 0, start })
    };
    assert!(!local(&|_| {}));
    assert!(!local(&|start| start.family = 12), "the synth6581 family has a local sound since REQ-7837 (RULE-60)");
    assert!(local(&|start| start.family = 11), "a codec of samples is no instrument");
    assert!(local(&|start| start.family = 19), "a bank is no instrument");
    assert!(local(&|start| start.variant = 3));
    assert!(local(&|start| start.option = 3));
    assert!(local(&|start| start.split = 128));
    assert!(local(&|start| start.gain = 101));
    assert!(local(&|start| start.fade_ms = 4));
    assert!(local(&|start| start.duck_percent = 33));
    assert!(local(&|start| start.setup = vec![0; MAX_LOCAL_SETUP + 1]));
    assert!(refused(Audio::LocalMidi { channel: 4, device: 0, at: 0, status: 0x90, data1: 0, data2: 0 }));
    for status in [0x00, 0x7F, 0xF0, 0xF8] {
        assert!(refused(Audio::LocalMidi { channel: 0, device: 0, at: 0, status, data1: 0, data2: 0 }), "status {status:#x} is no channel voice message");
    }
    // Pressure is carried (DEC-7904 item 12): key pressure with its two
    // data bytes, channel pressure with one, so its second is 0.
    // A script's device (never device 0, the rules') also takes the
    // arpeggiators' clock: timing clock, start, continue and stop, both
    // data bytes 0 (gap M5).
    for status in REAL_TIME_STATUSES {
        assert!(!refused(Audio::LocalMidi { channel: 0, device: 1, at: 0, status, data1: 0, data2: 0 }), "status {status:#x} to a script's device");
        assert!(refused(Audio::LocalMidi { channel: 0, device: 1, at: 0, status, data1: 1, data2: 0 }), "status {status:#x} with a data byte");
    }
    for status in [0xF0, 0xF9, 0xFE, 0xFF] {
        assert!(refused(Audio::LocalMidi { channel: 0, device: 1, at: 0, status, data1: 0, data2: 0 }), "status {status:#x} to a script's device");
    }
    assert!(!refused(Audio::LocalMidi { channel: 0, device: 0, at: 0, status: 0xA0, data1: 60, data2: 127 }));
    assert!(!refused(Audio::LocalMidi { channel: 0, device: 0, at: 0, status: 0xD0, data1: 127, data2: 0 }));
    assert!(refused(Audio::LocalMidi { channel: 0, device: 0, at: 0, status: 0xD0, data1: 127, data2: 1 }), "channel pressure has one data byte");
    assert!(refused(Audio::LocalMidi { channel: 0, device: 0, at: MOST_AT + 1, status: 0x90, data1: 0, data2: 0 }), "at past its bound");
    assert!(refused(Audio::LocalEnd { channel: 0, device: 1, fade_ms: 4, at: 0 }), "fade under its bound");
    assert!(refused(Audio::LocalEnd { channel: 4, device: 1, fade_ms: 5, at: 0 }), "audio channel");
    assert!(refused(Audio::LocalClear { channel: 4, device: 1 }), "audio channel");
    assert!(refused(Audio::LocalMidi { channel: 0, device: 0, at: 0, status: 0x90, data1: 128, data2: 0 }));
    assert!(refused(Audio::LocalMidi { channel: 0, device: 0, at: 0, status: 0x90, data1: 0, data2: 128 }));
    // RULE-63's LocalSystemExclusive (N2): one whole message after its
    // 0xF0, as the engine's block reader takes one.
    assert!(refused(Audio::LocalSystemExclusive { channel: 4, device: 0, at: 0, bytes: vec![0xF7] }));
    assert!(refused(Audio::LocalSystemExclusive { channel: 0, device: 0, at: 0, bytes: vec![] }), "no message");
    assert!(refused(Audio::LocalSystemExclusive { channel: 0, device: 0, at: 0, bytes: vec![0x43, 0x10] }), "no end");
    assert!(refused(Audio::LocalSystemExclusive { channel: 0, device: 0, at: 0, bytes: vec![0x43, 0x90, 0xF7] }), "a status inside");
    assert!(
        refused(Audio::LocalSystemExclusive { channel: 0, device: 0, at: 0, bytes: [vec![0; MAX_LOCAL_SYSTEM_EXCLUSIVE], vec![0xF7]].concat() }),
        "one past the bound"
    );
}

/// RULE-63, RULE-109, RULE-111 (REQ-6535): a cue mark round trips from a
/// decoder at its bounds; the pause is the trusted core's alone.
#[test]
fn a_cue_round_trips_and_nothing_pauses() {
    for (position, number) in [(0, 0), (u64::MAX, neoteletext_rules::limits::MAX_CUE)] {
        let cue = Audio::Cue { channel: 3, sound: SOUND, position, number };
        let mut payload = Vec::new();
        push(&mut payload, &cue, Sender::Decoder).unwrap();
        assert_eq!(read(&mut Fields::new(&payload), Sender::Decoder).unwrap(), cue);
    }
    assert!(decoder_writes(&mut Vec::new(), &FromDecoder::Audio(Audio::Cue { channel: 0, sound: SOUND, position: 0, number: 128 })).is_err());
    assert!(decoder_writes(&mut Vec::new(), &FromDecoder::Audio(Audio::Cue { channel: 4, sound: SOUND, position: 0, number: 0 })).is_err());
    // Operation 17, the withdrawn pause, is read from no one.
    for sender in [Sender::Core, Sender::Decoder] {
        assert!(read(&mut Fields::new(&[17, 1]), sender).is_err());
    }
}
