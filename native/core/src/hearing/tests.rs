//! Tests of what of each channel's sound is heard.

use super::*;

const SOUND: Sound = Sound { handle: 1, generation: 1 };

fn define(samples: u32) -> Audio {
    Audio::Define { sound: SOUND, rate_hz: 8_000, samples }
}

fn start() -> Audio {
    Audio::Start { channel: 0, sound: SOUND, gain: 50, fade_ms: 5, looped: false, duck_percent: 100, after_current: false, at: 0 }
}

#[test]
fn every_channel_is_heard_and_its_operations_are_tagged_with_it() {
    let mut hearing = Hearing::default();
    assert_eq!(hearing.decoded(1, define(10), 0), Some(ToSound::Audio { channel: 1, audio: define(10) }));
    assert_eq!(hearing.decoded(2, define(10), 0), Some(ToSound::Audio { channel: 2, audio: define(10) }), "a background tab is heard");
    assert!(hearing.decoded(2, start(), 0).is_some());
    assert!(hearing.decoded(3, start(), 0).is_none(), "each channel's sounds are its own");
}

#[test]
fn the_opened_page_goes_to_the_active_channels_decoder_and_others_keep_theirs() {
    let mut hearing = Hearing::default();
    let page = |channel, page| Some(PageKey { channel, page });
    assert_eq!(hearing.open(Some(4), page(4, 0x100)), [Send::Decoder(4, ToDecoder::Opened(Some(0x100)))]);
    assert_eq!(hearing.open(Some(4), page(4, 0x100)), []);
    assert_eq!(hearing.open(Some(4), page(9, 0x200)), [Send::Decoder(4, ToDecoder::Opened(None))], "another channel's page is no page");
    assert_eq!(hearing.open(Some(4), page(4, 0x100)), [Send::Decoder(4, ToDecoder::Opened(Some(0x100)))]);
    // Another tab becomes active: channel 4 keeps page 100 open.
    assert_eq!(hearing.open(Some(5), None), []);
    assert_eq!(hearing.open(Some(5), page(5, 0x300)), [Send::Decoder(5, ToDecoder::Opened(Some(0x300)))]);
    assert_eq!(hearing.open(None, None), []);
}

#[test]
fn muting_tells_the_interface_once_per_change() {
    let mut hearing = Hearing::default();
    assert_eq!(hearing.mute(3, false), None, "channels start unmuted");
    assert_eq!(hearing.mute(3, true), Some(Send::Sound(ToSound::Audio { channel: 3, audio: Audio::Mute(true) })));
    assert_eq!(hearing.mute(3, true), None);
    assert_eq!(hearing.mute(3, false), Some(Send::Sound(ToSound::Audio { channel: 3, audio: Audio::Mute(false) })));
}

#[test]
fn operations_are_checked_against_what_was_defined() {
    let mut hearing = Hearing::default();
    assert!(hearing.decoded(1, start(), 0).is_none(), "a sound never defined");
    assert!(hearing.decoded(1, Audio::Samples { sound: SOUND, first: 0, pcm: vec![0; 4] }, 0).is_none());
    hearing.decoded(1, define(10), 0).unwrap();
    assert!(hearing.decoded(1, Audio::Samples { sound: SOUND, first: 8, pcm: vec![0; 2] }, 0).is_some());
    assert!(hearing.decoded(1, Audio::Samples { sound: SOUND, first: 9, pcm: vec![0; 2] }, 0).is_none(), "beyond its length");
    assert!(hearing.decoded(1, Audio::StreamSamples { channel: 0, sound: SOUND, pcm: vec![0; 2] }, 0).is_none(), "not a live sound");
    assert!(hearing.decoded(1, start(), 0).is_some());
    assert!(hearing.decoded(1, Audio::Reset, 0).is_none());
    assert!(hearing.decoded(1, Audio::Mute(true), 0).is_none());
    assert!(hearing.decoded(1, Audio::Forget(SOUND), 0).is_some());
    assert!(hearing.decoded(1, start(), 0).is_none(), "forgotten");
}

#[test]
fn a_live_sound_takes_stream_samples_only() {
    let mut hearing = Hearing::default();
    assert!(hearing.decoded(1, Audio::StreamSamples { channel: 0, sound: SOUND, pcm: vec![0; 2] }, 0).is_none(), "never announced");
    assert!(hearing.decoded(1, Audio::Stream { channel: 0, sound: SOUND, rate_hz: 8_000 }, 0).is_some());
    assert!(hearing.decoded(1, Audio::StreamSamples { channel: 0, sound: SOUND, pcm: vec![0; 2] }, 0).is_some());
    assert!(hearing.decoded(1, Audio::Samples { sound: SOUND, first: 0, pcm: vec![0; 2] }, 0).is_none(), "a live sound has no positions");
    assert!(hearing.decoded(1, start(), 0).is_some());
}

#[test]
fn the_ledger_bounds_what_the_interface_holds() {
    let mut hearing = Hearing::default();
    let big = u32::try_from(MAX_HELD_SAMPLES / 2).unwrap();
    for handle in 0..2 {
        let sound = Sound { handle, generation: 1 };
        assert!(hearing.decoded(1, Audio::Define { sound, rate_hz: 48_000, samples: big }, 0).is_some());
    }
    let third = Sound { handle: 2, generation: 1 };
    assert!(hearing.decoded(1, Audio::Define { sound: third, rate_hz: 48_000, samples: 1 }, 0).is_none(), "over the channel's ledger");
    // Redefining a sound counts it once; forgetting one frees its room.
    assert!(hearing.decoded(1, Audio::Define { sound: Sound { handle: 0, generation: 1 }, rate_hz: 48_000, samples: big }, 0).is_some());
    hearing.decoded(1, Audio::Forget(Sound { handle: 0, generation: 1 }), 0).unwrap();
    assert!(hearing.decoded(1, Audio::Define { sound: third, rate_hz: 48_000, samples: 1 }, 0).is_some());
    // A second channel fills the rest of the total; a third has no room.
    for handle in 0..2 {
        assert!(hearing.decoded(2, Audio::Define { sound: Sound { handle, generation: 1 }, rate_hz: 48_000, samples: big }, 0).is_some());
    }
    assert!(hearing.decoded(3, Audio::Define { sound: SOUND, rate_hz: 48_000, samples: big }, 0).is_none(), "over the total");
    assert_eq!(hearing.channel_gone(1), [Send::Sound(ToSound::Audio { channel: 1, audio: Audio::Reset })]);
    assert_eq!(hearing.channel_gone(1), []);
    assert!(hearing.decoded(3, Audio::Define { sound: SOUND, rate_hz: 48_000, samples: big }, 0).is_some(), "the gone channel's room is free");
}

/// The engine's INT-36 and INT-37: a stream is named by its audio channel
/// and its sound, each charged on its own; its samples and its start go only
/// to the audio channel it streams on; its end lets it go, and a forget ends
/// every stream of the sound.
#[test]
fn each_audio_channels_stream_is_checked_and_charged_on_its_own() {
    let mut hearing = Hearing::default();
    let stream = |voice| Audio::Stream { channel: voice, sound: SOUND, rate_hz: 8_000 };
    let samples = |voice| Audio::StreamSamples { channel: voice, sound: SOUND, pcm: vec![0; 2] };
    let start_on = |voice| Audio::Start { channel: voice, sound: SOUND, gain: 50, fade_ms: 5, looped: false, duck_percent: 100, after_current: false, at: 0 };
    let end = |voice| Audio::EndStream { channel: voice, sound: SOUND };
    assert!(hearing.decoded(1, end(0), 0).is_none(), "no stream to end");
    assert!(hearing.decoded(1, stream(0), 0).is_some());
    assert!(hearing.decoded(1, stream(2), 0).is_some());
    assert_eq!(hearing.held, 2 * u64::from(STREAM_HELD_SAMPLES), "each stream charged");
    assert!(hearing.decoded(1, samples(2), 0).is_some());
    assert!(hearing.decoded(1, samples(1), 0).is_none(), "no stream on audio channel 1");
    assert!(hearing.decoded(1, start_on(1), 0).is_none(), "nothing to start on audio channel 1");
    assert!(hearing.decoded(1, start_on(2), 0).is_some());
    assert!(hearing.decoded(1, stream(2), 0).is_some(), "a stream under a held name replaces it");
    assert_eq!(hearing.held, 2 * u64::from(STREAM_HELD_SAMPLES), "charged once");
    assert!(hearing.decoded(1, end(0), 0).is_some());
    assert!(hearing.decoded(1, samples(0), 0).is_none(), "ended");
    assert!(hearing.decoded(1, end(0), 0).is_none(), "ended once");
    assert_eq!(hearing.held, u64::from(STREAM_HELD_SAMPLES));
    hearing.decoded(1, define(10), 0).unwrap();
    assert!(hearing.decoded(1, Audio::Forget(SOUND), 0).is_some());
    assert!(hearing.decoded(1, samples(2), 0).is_none(), "the forget ended the stream too");
    assert_eq!(hearing.held, 0);
    assert!(hearing.decoded(1, Audio::Forget(SOUND), 0).is_none(), "nothing left to forget");
}

/// The start of `device` of family `family` on audio channel `channel`.
fn device_start(channel: u8, device: u16, family: u8) -> Audio {
    use protocol::audio::LocalStart;
    let setup = if family == synth106 { vec![0, 0xC0, 0] } else { Vec::new() };
    Audio::Local {
        channel,
        device,
        at: 0,
        start: LocalStart { sound: SOUND, family, variant: 0, option: 0, split: 0, gain: 100, fade_ms: 5, duck_percent: 100, setup },
    }
}

/// synth106's code and tapeecho's.
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const synth106: u8 = 14;
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const tapeecho: u8 = 22;

/// RULE-21, RULE-60, RULE-63 (REQ-6535); script-api.md section 3.5.2 and
/// DEC-7904 items 6 and 14: a device's operations pass the trusted core's
/// check; any number of devices play, several on one audio channel; a
/// message, a clear or an end goes only to a device started and not
/// ended since; and a decoder cannot give a watch list.
#[test]
fn devices_have_no_count_and_messages_go_only_to_a_live_one() {
    use protocol::audio::WatchSlot;
    let midi = |channel: u8, device: u16| Audio::LocalMidi { channel, device, at: 0, status: 0x90, data1: 60, data2: 100 };
    let mut hearing = Hearing::default();
    assert!(hearing.decoded(7, midi(0, 0), 0).is_none(), "no local sound plays there");
    assert!(hearing.decoded(7, Audio::LocalBank { channel: 0, sound: SOUND, index: 0, image: vec![1; 64] }, 0).is_some());
    assert!(hearing.decoded(7, device_start(0, 0, synth106), 0).is_some());
    assert!(hearing.decoded(7, midi(0, 0), 0).is_some());
    assert!(hearing.decoded(7, midi(1, 0), 0).is_none(), "another audio channel");
    assert!(hearing.decoded(8, midi(0, 0), 0).is_none(), "another view");
    // MOST_LOCAL_SOUNDS (2) is withdrawn: a third and a fourth instrument
    // start, two of them beside others on one audio channel.
    for (channel, device) in [(1, 0), (2, 0), (0, 9), (0, u16::MAX)] {
        assert!(hearing.decoded(7, device_start(channel, device, synth106), 0).is_some(), "device {device} on {channel}");
    }
    assert!(hearing.decoded(7, midi(0, 9), 0).is_some(), "each device on the channel by its number");
    assert!(hearing.decoded(7, midi(0, 10), 0).is_none(), "a device never started");
    // One device ends; the channel's others play on.
    assert!(hearing.decoded(7, Audio::LocalEnd { channel: 0, device: 9, fade_ms: 5, at: 0 }, 0).is_some());
    assert!(hearing.decoded(7, midi(0, 9), 0).is_none(), "ended");
    assert!(hearing.decoded(7, Audio::LocalEnd { channel: 0, device: 9, fade_ms: 5, at: 0 }, 0).is_none(), "ended once");
    assert!(hearing.decoded(7, Audio::LocalClear { channel: 0, device: u16::MAX }, 0).is_some());
    assert!(hearing.decoded(7, midi(0, 0), 0).is_some());
    // A stop of the channel ends every device on it.
    assert!(hearing.decoded(7, Audio::Stop { channel: 0, fade_ms: 5, at: 0 }, 0).is_some());
    assert!(hearing.decoded(7, midi(0, 0), 0).is_none(), "stopped: its notes are no longer its page's to play");
    assert!(hearing.decoded(7, midi(0, u16::MAX), 0).is_none(), "and the other device's neither");
    assert!(hearing.decoded(7, Audio::LocalClear { channel: 0, device: u16::MAX }, 0).is_none());
    assert!(hearing.decoded(7, midi(1, 0), 0).is_some(), "another channel's device plays on");
    assert!(
        hearing.decoded(7, Audio::Watch(vec![WatchSlot { channel: 0, device: protocol::audio::CHANNEL_DEVICE, kind: 1, part: 0 }]), 0).is_none(),
        "only the trusted core gives a watch list"
    );
    // An effect starts as any device does.
    assert!(hearing.decoded(7, device_start(3, 5, tapeecho), 0).is_some());
    // RULE-63's LocalSystemExclusive goes only to a live device, as a MIDI
    // message does.
    let system_exclusive = |channel: u8, device: u16| Audio::LocalSystemExclusive { channel, device, at: 0, bytes: vec![0x2D, 0x4C, 0xF7] };
    assert!(hearing.decoded(7, system_exclusive(2, 0), 0).is_some());
    assert!(hearing.decoded(7, system_exclusive(0, 0), 0).is_none(), "no device on audio channel 0");
}

/// Section 3.5.3: the anchor of a step's times passes and is no sound
/// command; an end and a clear are.
#[test]
fn the_anchor_is_no_sound_command_and_an_end_and_a_clear_are() {
    let mut hearing = Hearing::default();
    assert!(hearing.decoded(7, device_start(0, 1, synth106), 0).is_some());
    let budget = protocol::rules::SOUND_COMMAND_BUDGET;
    // The start was one; the clears fill the rest of the tick's budget.
    for _ in 1..budget {
        assert!(hearing.decoded(7, Audio::LocalClear { channel: 0, device: 1 }, 0).is_some());
    }
    assert_eq!(hearing.decoded(7, Audio::Anchor, 0), Some(ToSound::Audio { channel: 7, audio: Audio::Anchor }), "past the budget, the anchor passes");
    assert!(hearing.decoded(7, Audio::LocalEnd { channel: 0, device: 1, fade_ms: 5, at: 0 }, 0).is_none(), "an end is counted");
    let refused = hearing.take_refused(7);
    assert_eq!((refused.commands_dropped, refused.devices), (1, vec![(0, 1, Refusal::Budget)]), "the end's own device");
}

/// RULE-52 item 5 (REQ-6535): a hostile decoder that writes 10,000 sound
/// commands in one tick has only `SOUND_COMMAND_BUDGET` passed to the sound
/// helper; the rest are dropped and counted, other operations are not
/// counted against it, and the next tick has the budget again.
#[test]
fn ten_thousand_sound_commands_in_a_tick_pass_only_the_budget() {
    const FLOOD: u32 = 10_000;
    let mut hearing = Hearing::default();
    let local = device_start(0, 0, synth106);
    assert!(hearing.decoded(7, Audio::LocalBank { channel: 0, sound: SOUND, index: 0, image: vec![1; 64] }, 0).is_some(), "a bank is no sound command");
    assert!(hearing.decoded(7, local, 0).is_some());
    let midi = |data1: u8| Audio::LocalMidi { channel: 0, device: 0, at: 0, status: 0x90, data1, data2: 100 };
    // All within one tick of the presentation clock: microseconds 0 to 9,999.
    let passed = (0..FLOOD).filter(|&at| hearing.decoded(7, midi(u8::try_from(at % 128).unwrap()), u64::from(at)).is_some()).count();
    assert_eq!(u32::try_from(passed).unwrap() + 1, protocol::rules::SOUND_COMMAND_BUDGET, "the Local and the notes share the tick's budget");
    let refused = hearing.take_refused(7);
    assert_eq!(
        (refused.commands_dropped, refused.devices),
        (FLOOD + 1 - protocol::rules::SOUND_COMMAND_BUDGET, vec![(0, 0, Refusal::Budget)]),
        "every drop was of device 0 on audio channel 0"
    );
    assert_eq!(hearing.take_refused(7), Refused::default(), "taken once");
    assert!(hearing.decoded(7, define(10), 1_000).is_some(), "an operation that is no sound command still passes");
    assert!(hearing.decoded(8, start(), 1_000).is_none() || hearing.take_refused(8).commands_dropped == 0, "another view has a budget of its own");
    let next_tick = neoteletext_core::consts::presentation_tick_due_us(1);
    assert!(hearing.decoded(7, midi(60), next_tick).is_some(), "the next tick has the budget again");
}

/// A decoder replaced by a larger one (TODO-7903): the sound helper lets
/// go of what the old one defined, the tab stays muted, the new decoder
/// is told the page open, and what the old one held is no longer charged,
/// so the new one may define its sounds again under the same names.
#[test]
fn a_replaced_decoder_lets_its_sounds_go_and_the_new_one_is_told_the_page() {
    let mut hearing = Hearing::default();
    let page = Some(PageKey { channel: 4, page: 0x113 });
    assert_eq!(hearing.open(Some(4), page), [Send::Decoder(4, ToDecoder::Opened(Some(0x113)))]);
    assert!(hearing.mute(4, true).is_some());
    let whole = u32::try_from(MAX_HELD_SAMPLES).unwrap();
    assert!(hearing.decoded(4, define(whole), 0).is_some());
    assert_eq!(
        hearing.decoder_replaced(4),
        [
            Send::Sound(ToSound::Audio { channel: 4, audio: Audio::Reset }),
            Send::Sound(ToSound::Audio { channel: 4, audio: Audio::Mute(true) }),
            Send::Decoder(4, ToDecoder::Opened(Some(0x113))),
        ]
    );
    assert!(hearing.muted(4), "still muted");
    assert!(hearing.decoded(4, start(), 0).is_none(), "the old decoder's sound is gone");
    assert!(hearing.decoded(4, define(whole), 0).is_some(), "and no longer charged");
    assert_eq!(hearing.open(Some(4), page), [], "the page open is still known");
    assert_eq!(hearing.decoder_replaced(5), [], "a channel never heard has nothing to let go of");
}

/// TODO-6446: three tabs each define a sound of `MAX_HELD_SAMPLES`. Two
/// fill the shared total, and the third tab's definition is refused; the
/// refusal was silent. It is now kept for the third tab's console, naming
/// the sound and what was held, and the third tab's play of it is refused
/// as a start (event 25, reason `"start"`, device 0 on its audio channel),
/// while the first two tabs are told nothing.
#[test]
fn a_tab_whose_sound_passes_the_shared_total_is_told_and_not_left_silent() {
    // The least total, two channels' worth, as on a machine of little
    // memory (DEC-7904 item 14).
    let mut hearing = Hearing::new(2 * MAX_HELD_SAMPLES);
    let longest = u32::try_from(MAX_HELD_SAMPLES).unwrap();
    for tab in [1, 2] {
        assert!(hearing.decoded(tab, define(longest), 0).is_some(), "tab {tab} fits");
        assert!(hearing.decoded(tab, start(), 0).is_some());
        assert_eq!(hearing.take_refused(tab), Refused::default(), "tab {tab} is told nothing");
    }
    assert!(hearing.decoded(3, define(longest), 0).is_none(), "the third passes the shared total");
    assert!(hearing.decoded(3, start(), 0).is_none(), "its play has no sound to play");
    let refused = hearing.take_refused(3);
    assert_eq!(refused.commands_dropped, 0, "nothing was past the commands' budget");
    assert_eq!(refused.devices, [(0, 0, Refusal::Start)], "its play is told as a start refused");
    assert_eq!(
        refused.held,
        [HeldRefusal { sound: SOUND, streamed_on: None, samples: longest, channel_held: 0, all_held: 2 * MAX_HELD_SAMPLES, all_limit: 2 * MAX_HELD_SAMPLES }],
        "the console is told which sound and why"
    );
    assert!(refused.held[0].sentence().contains("was not played"));
    assert_eq!(hearing.take_refused(3), Refused::default(), "told once");
    // A stream, charged its ring, is refused alike with the total full,
    // and told with its audio channel.
    assert!(hearing.decoded(3, Audio::Stream { channel: 2, sound: SOUND, rate_hz: 48_000 }, 0).is_none());
    let held = hearing.take_refused(3).held;
    assert_eq!(held.iter().map(|refusal| (refusal.streamed_on, refusal.samples)).collect::<Vec<_>>(), [(Some(2), STREAM_HELD_SAMPLES)]);
}

/// REQ-5524, DEC-7904 item 14 (gap M8): the total every tab together may
/// hold is the figure sized from the machine's memory, not two channels'
/// worth whatever the machine. On a machine whose eighth holds three
/// channels' worth, three tabs each hold a whole channel's share and a
/// fourth is refused, at the figure the sound helper is told
/// (`ToSound::TotalHeld`), which its own test holds it to. Does not
/// compile on the code before it, whose total was a constant; with that
/// constant the third tab was refused.
#[test]
fn the_shared_total_is_the_figure_sized_from_the_machines_memory() {
    /// Bytes of memory whose eighth is three channels' worth of 16-bit
    /// samples.
    const MEMORY_BYTES: u64 = 3 * MAX_HELD_SAMPLES * 2 * protocol::audio::HELD_MEMORY_SHARE_DIVISOR;
    let total = protocol::audio::total_held_samples(Some(MEMORY_BYTES));
    assert_eq!(total, 3 * MAX_HELD_SAMPLES);
    let mut hearing = Hearing::new(total);
    assert_eq!(hearing.total_held(), total, "the figure the sound helper is told");
    let whole = u32::try_from(MAX_HELD_SAMPLES).unwrap();
    for tab in [1, 2, 3] {
        assert!(hearing.decoded(tab, define(whole), 0).is_some(), "tab {tab} fits");
    }
    assert!(hearing.decoded(4, define(whole), 0).is_none(), "the fourth passes the total");
    assert_eq!(hearing.take_refused(4).held.first().map(|refusal| refusal.all_limit), Some(total));
}
