//! The mixers' tests: every operation applied to its channel's mixer, the
//! settings and the tabs' mutes, the watcher's wakes, and the rendering.

use super::*;

const SOUND: Sound = Sound { handle: 2, generation: 1 };

/// Channel `channel` playing a constant `value`.
fn play(mixers: &Mutex<Mixers>, channel: u32, value: i16) {
    apply(mixers, channel, Audio::Define { sound: SOUND, rate_hz: 8_000, samples: 4000 });
    apply(mixers, channel, Audio::Samples { sound: SOUND, first: 0, pcm: vec![value; 4000] });
    apply(mixers, channel, Audio::Start { channel: 0, sound: SOUND, gain: 100, fade_ms: 5, looped: false, duck_percent: 100, after_current: false, at: 0 });
}

fn playing(value: i16) -> Mutex<Mixers> {
    let mixers = Mutex::new(Mixers::new(8_000));
    play(&mixers, 1, value);
    mixers
}

#[test]
fn the_cores_operations_play_through_the_mixer_in_every_channel() {
    let mixer = playing(8_000);
    let mut data = vec![0_i16; 2 * 400];
    let mut scratch = vec![0_i32; 128];
    render(&mixer, &mut data, 2, &mut scratch);
    // Settled after the 5 ms ramp: both channels at 8 000, within the
    // hundredth of full scale the limiter may take.
    assert!((data[700] - 8_000).abs() < 328, "{} against 8000", data[700]);
    assert_eq!(data[700], data[701], "both channels alike");
}

#[test]
fn silent_channels_cost_the_audio_thread_nothing() {
    // Tabs that once had a sound and now play none: each mixer rendered
    // anyway cost 2 ms of processor time a second of audio (release
    // build, 21 October 2026), so these 500 took a whole core, and many
    // times that in a debug build.
    const TABS: u32 = 500;
    const RATE: u32 = 48_000;
    const PIECE: usize = 512;
    const BUDGET: std::time::Duration = std::time::Duration::from_millis(100);
    let mixers = Mutex::new(Mixers::new(RATE));
    for channel in 0..TABS {
        apply(&mixers, channel, Audio::Define { sound: SOUND, rate_hz: RATE, samples: 1 });
    }
    let mut data = vec![0_i16; PIECE];
    let mut scratch = vec![0_i32; 2 * PIECE];
    let started = Instant::now();
    for _ in 0..usize::try_from(RATE).unwrap() / PIECE {
        render(&mixers, &mut data, 1, &mut scratch);
    }
    let spent = started.elapsed();
    assert!(spent < BUDGET, "a second of audio took {spent:?} for {TABS} silent channels");
    assert!(data.iter().all(|&sample| sample == 0));
}

#[test]
fn a_reset_silences_its_channel_at_once() {
    let mixer = playing(8_000);
    apply(&mixer, 1, Audio::Reset);
    let mut data = vec![1_i16; 100];
    assert_eq!(render(&mixer, &mut data, 1, &mut [0; 64]), 0);
    assert!(data.iter().all(|&sample| sample == 0));
    assert_eq!(mixer.lock().unwrap().sounding(), BTreeSet::new());
}

#[test]
fn a_stop_fades_the_channel_out() {
    let mixer = playing(8_000);
    render(&mixer, &mut vec![0_i16; 200], 1, &mut [0; 512]);
    apply(&mixer, 1, Audio::Stop { channel: 0, fade_ms: 10, at: 0 });
    let mut data = vec![0_i16; 200];
    render(&mixer, &mut data, 1, &mut [0; 512]);
    assert!(data[0] > 7_000 && data[150] == 0, "{} then {}", data[0], data[150]);
}

#[test]
fn every_channel_is_heard_and_a_muted_one_is_silent_but_still_sounding() {
    let mixers = playing(8_000);
    play(&mixers, 2, 4_000);
    let mut data = vec![0_i16; 400];
    render(&mixers, &mut data, 1, &mut [0; 512]);
    assert!((11_800..=12_200).contains(&data[300]), "both tabs: {}", data[300]);
    apply(&mixers, 1, Audio::Mute(true));
    render(&mixers, &mut data, 1, &mut [0; 512]);
    assert!((3_900..=4_100).contains(&data[300]), "tab 1 muted: {}", data[300]);
    assert_eq!(mixers.lock().unwrap().sounding(), BTreeSet::from([1, 2]), "a muted tab still shows it is playing");
    apply(&mixers, 1, Audio::Mute(false));
    render(&mixers, &mut data, 1, &mut [0; 512]);
    assert!((11_800..=12_200).contains(&data[300]), "unmuted: {}", data[300]);
}

/// Requirement 19.4: sound off silences every channel, a muted tab
/// stays muted, and the volume scales them.
#[test]
fn the_settings_silence_and_scale_every_channel() {
    // Five seconds each, longer than every render below together.
    const SAMPLES: u32 = 40_000;
    let play = |mixers: &Mutex<Mixers>, channel: u32, value: i16| {
        apply(mixers, channel, Audio::Define { sound: SOUND, rate_hz: 8_000, samples: SAMPLES });
        apply(mixers, channel, Audio::Samples { sound: SOUND, first: 0, pcm: vec![value; usize::try_from(SAMPLES).unwrap()] });
        apply(mixers, channel, Audio::Start { channel: 0, sound: SOUND, gain: 100, fade_ms: 5, looped: false, duck_percent: 100, after_current: false, at: 0 });
    };
    let mixers = Mutex::new(Mixers::new(8_000));
    play(&mixers, 1, 8_000);
    play(&mixers, 2, 4_000);
    let mut data = vec![0_i16; 400];
    let mut heard = |sound: bool, volume: u8| {
        set_sound(&mixers, sound, volume);
        render(&mixers, &mut data, 1, &mut [0; 512]);
        data[300]
    };
    assert_eq!(heard(false, 100), 0, "sound off");
    for volume in [0_u8, 10, 25, 50, 80, 100] {
        let expected = 12_000 * i32::from(volume) / 100;
        let sample = i32::from(heard(true, volume));
        assert!((sample - expected).abs() <= 120, "volume {volume}: {sample} against {expected}");
    }
    apply(&mixers, 1, Audio::Mute(true));
    assert!((3_900..=4_100).contains(&heard(true, 100)), "tab 1 still muted");
    assert!((1_900..=2_100).contains(&heard(true, 50)));
    assert_eq!(heard(false, 50), 0);
    play(&mixers, 3, 4_000);
    assert_eq!(heard(false, 50), 0, "a channel that starts later is silent too");
    assert!((3_900..=4_100).contains(&heard(true, 50)), "and scaled: {}", data[300]);
}

#[test]
fn a_live_sound_plays_once_its_buffer_fills() {
    let mixers = Mutex::new(Mixers::new(8_000));
    apply(&mixers, 3, Audio::Stream { channel: 0, sound: SOUND, rate_hz: 8_000 });
    apply(&mixers, 3, Audio::Start { channel: 0, sound: SOUND, gain: 100, fade_ms: 5, looped: false, duck_percent: 100, after_current: false, at: 0 });
    apply(&mixers, 3, Audio::StreamSamples { channel: 0, sound: SOUND, pcm: vec![6_000; 4_000] });
    let mut data = vec![0_i16; 400];
    render(&mixers, &mut data, 1, &mut [0; 512]);
    assert!((5_800..=6_200).contains(&data[300]), "{}", data[300]);
}

/// A tab that starts sounding while another plays on is reported, so
/// its speaker shows: the owner's "audio is playing on
/// <https://app.neottx.com/audio/113> but there is no speaker icon on the
/// tab", with another tab already playing. The device was already
/// running, and the watcher was woken only when it was to start or stop.
#[test]
fn a_second_tab_sounding_is_reported_while_the_first_plays_on() {
    let (wake, wakes) = std::sync::mpsc::sync_channel(1);
    let mut mixers = Mixers::new(8_000);
    mixers.wake = Some(wake.clone());
    let mixers = Mutex::new(mixers);
    play(&mixers, 1, 8_000);
    assert!(wakes.try_recv().is_ok(), "the first tab's sound wakes the watcher");
    play(&mixers, 2, 8_000);
    assert!(wakes.try_recv().is_ok(), "the second tab's sound wakes the watcher too, though the device already runs");
    // The watcher, so woken, reports both tabs.
    wake.send(()).unwrap();
    let mut reported = Vec::new();
    watch(&mixers, &wakes, |sounding| {
        reported.push(sounding);
        false
    });
    assert_eq!(reported, [BTreeSet::from([1, 2])], "both tabs show their speakers");
}

/// The watcher is woken when a sound starts, when the last ends and
/// when the set of sounding tabs changes, never while the same tabs go
/// on sounding, and it reports the sounding channels each time they
/// change.
#[test]
fn the_watcher_is_woken_only_when_the_sounding_tabs_change() {
    let (wake, wakes) = std::sync::mpsc::sync_channel(1);
    let mut mixers = Mixers::new(8_000);
    mixers.wake = Some(wake);
    let mixers = Mutex::new(mixers);
    apply(&mixers, 1, Audio::Define { sound: SOUND, rate_hz: 8_000, samples: 4000 });
    assert!(wakes.try_recv().is_err(), "a defined sound does not sound");
    play(&mixers, 1, 8_000);
    assert!(wakes.try_recv().is_ok(), "the first sound wakes the watcher");
    play(&mixers, 2, 4_000);
    assert!(wakes.try_recv().is_ok(), "a second channel sounding changes what the tabs show");
    // The sounds last half a second: a quarter rendered, then another.
    let mut data = vec![0_i16; 2_000];
    render(&mixers, &mut data, 1, &mut [0; 512]);
    assert!(wakes.try_recv().is_err(), "still sounding after a quarter of a second");
    render(&mixers, &mut data, 1, &mut [0; 512]);
    render(&mixers, &mut data, 1, &mut [0; 512]);
    assert!(wakes.try_recv().is_ok(), "the audio thread wakes the watcher as the last sound ends");
    assert_eq!(mixers.lock().unwrap().sounding(), BTreeSet::new());
    // The watcher reports each change of the set, and stops when told.
    play(&mixers, 3, 1_000);
    let reported = Mutex::new(Vec::new());
    watch(&mixers, &wakes, |sounding| {
        reported.lock().unwrap().push(sounding);
        false
    });
    assert_eq!(reported.into_inner().unwrap(), [BTreeSet::from([3])]);
}

/// Plays a second of a tone through the real default output device,
/// which runs only while the tone plays. It needs a device, so it runs
/// only when asked: `cargo test -- --ignored`.
#[test]
#[ignore = "needs an audio output device"]
fn a_tone_plays_through_the_default_output_device() {
    let mut speaker = Speaker::open().expect("an output device");
    let wakes = speaker.wakes.take().unwrap();
    let rate: i32 = 16_000;
    // A triangle wave of about 889 Hz: 18 samples a period.
    let tone: Vec<i16> = (0..rate)
        .map(|n| {
            let phase = i16::try_from(n % 18).unwrap();
            (if phase < 9 { phase } else { 18 - phase }) * 1_300 - 5_850
        })
        .collect();
    apply(&speaker.mixers, 1, Audio::Define { sound: SOUND, rate_hz: 16_000, samples: 16_000 });
    apply(&speaker.mixers, 1, Audio::Samples { sound: SOUND, first: 0, pcm: tone });
    apply(&speaker.mixers, 1, Audio::Start { channel: 0, sound: SOUND, gain: 50, fade_ms: 20, looped: false, duck_percent: 100, after_current: false, at: 0 });
    assert!(wakes.recv_timeout(std::time::Duration::from_millis(100)).is_ok(), "the start wakes the watcher");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(speaker.mixers.lock().unwrap().sounding(), BTreeSet::from([1]), "the device is stopped: nothing was consumed");
    assert!(speaker.set_playing(true), "the device starts");
    assert!(!speaker.set_playing(true), "once");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(speaker.mixers.lock().unwrap().sounding(), BTreeSet::from([1]), "still playing after 300 ms: the device is pulling samples");
    assert!(wakes.recv_timeout(std::time::Duration::from_millis(1500)).is_ok(), "the end wakes the watcher");
    assert_eq!(speaker.mixers.lock().unwrap().sounding(), BTreeSet::new(), "finished: the device consumed the whole second");
    assert!(speaker.set_playing(false), "the device stops");
}

/// Finding F-55: only a definition or a live sound makes a channel's
/// mixer; any other operation on a channel without one changes nothing,
/// and a mute given first still holds when the mixer is made.
#[test]
fn an_operation_on_an_unknown_channel_makes_no_mixer() {
    let mixers = Mutex::new(Mixers::new(8_000));
    for (channel, operation) in [
        Audio::Samples { sound: SOUND, first: 0, pcm: vec![1; 8] },
        Audio::Forget(SOUND),
        Audio::Start { channel: 0, sound: SOUND, gain: 100, fade_ms: 0, looped: true, duck_percent: 100, after_current: false, at: 0 },
        Audio::Stop { channel: 0, fade_ms: 0, at: 0 },
        Audio::Gain { channel: 0, gain: 50, fade_ms: 0, at: 0 },
        Audio::StreamSamples { channel: 0, sound: SOUND, pcm: vec![1; 8] },
        Audio::Mute(true),
    ]
    .into_iter()
    .enumerate()
    {
        apply(&mixers, u32::try_from(channel).unwrap(), operation);
    }
    assert_eq!(mixers.lock().unwrap().channels.keys().collect::<Vec<_>>(), Vec::<&u32>::new(), "no mixer made");
    // Channel 6 was muted before it had a mixer: it is silent once it plays.
    play(&mixers, 6, 8_000);
    apply(&mixers, 7, Audio::Stream { channel: 0, sound: SOUND, rate_hz: 8_000 });
    assert_eq!(mixers.lock().unwrap().channels.keys().copied().collect::<Vec<_>>(), [6, 7]);
    let mut data = vec![0_i16; 400];
    let mut scratch = vec![0_i32; 400];
    render(&mixers, &mut data, 1, &mut scratch);
    // After the master's ramp, as in the test of muted tabs above.
    assert!(data[300..].iter().all(|&sample| sample == 0), "the mute held: {:?}", &data[300..310]);
}

/// Finding F-55: a sound's buffer is allocated before the lock is taken
/// and the mixer keeps the one it is given. Given a buffer already
/// holding a level and no samples, the sound plays that level, which it
/// could not if the mixer had allocated a silent buffer of its own.
#[test]
fn a_sound_plays_the_buffer_allocated_before_the_lock() {
    let mut mixers = Mixers::new(8_000);
    let leftover = mixers.apply(1, Operation::Define { sound: SOUND, rate_hz: 8_000, samples: vec![8_000; 4_000] }, None);
    assert!(leftover.mixer.is_none() && leftover.buffer.is_none(), "the buffer was taken");
    let start = Audio::Start { channel: 0, sound: SOUND, gain: 100, fade_ms: 5, looped: false, duck_percent: 100, after_current: false, at: 0 };
    let _ = mixers.apply(1, Operation::Other(start), None);
    let mut data = vec![0_i32; 400];
    mixers.render(&mut data);
    // After the 5 ms ramp, 40 samples at 8 kHz.
    assert!((7_900..=8_100).contains(&data[300]), "{}", data[300]);
}

/// The buffers prepared outside the lock: a definition's of its length,
/// a live sound's of the ring the mixer takes, and none for the others.
#[test]
fn a_definition_and_a_live_sound_are_given_their_buffers_before_the_lock() {
    let Operation::Define { samples, .. } = Operation::prepare(Audio::Define { sound: SOUND, rate_hz: 8_000, samples: 4_000 }) else {
        panic!("a definition is prepared as one")
    };
    assert_eq!(samples.len(), 4_000);
    // The rate the tests above play at, and the device's usual one.
    for rate_hz in [8_000, 48_000] {
        let Operation::Stream { ring, .. } = Operation::prepare(Audio::Stream { channel: 0, sound: SOUND, rate_hz }) else {
            panic!("a live sound is prepared as one")
        };
        assert_eq!(ring.len(), Mixer::stream_ring(rate_hz), "at {rate_hz} Hz");
    }
    assert!(matches!(Operation::prepare(Audio::Forget(SOUND)), Operation::Other(Audio::Forget(_))));
}

/// A ring the mixer refuses is handed back, to be freed after the lock
/// is let go, and no live sound is made.
#[test]
fn a_refused_ring_is_handed_back_to_be_freed_outside_the_lock() {
    let mut mixers = Mixers::new(8_000);
    let wrong = Mixer::stream_ring(8_000) + 1;
    let leftover = mixers.apply(3, Operation::Stream { channel: 0, sound: SOUND, rate_hz: 8_000, ring: vec![0; wrong] }, None);
    assert_eq!(leftover.buffer.map(|ring| ring.len()), Some(wrong));
    let start = Audio::Start { channel: 0, sound: SOUND, gain: 100, fade_ms: 5, looped: false, duck_percent: 100, after_current: false, at: 0 };
    let _ = mixers.apply(3, Operation::Other(start), None);
    let _ = mixers.apply(3, Operation::Other(Audio::StreamSamples { channel: 0, sound: SOUND, pcm: vec![6_000; 4_000] }), None);
    assert_eq!(mixers.sounding(), BTreeSet::new(), "no live sound to play");
}

/// Whether `handle` of channel 1, given a level and started on `voice`,
/// sounds: a sound refused was never defined, so it plays nothing.
fn sounds(mixers: &Mutex<Mixers>, handle: u8, voice: u8) -> bool {
    const FRAMES: usize = 800;
    const SETTLED: usize = 600;
    let sound = Sound { handle, generation: 1 };
    apply(mixers, 1, Audio::Samples { sound, first: 0, pcm: vec![8_000; FRAMES] });
    apply(mixers, 1, Audio::Start { channel: voice, sound, gain: 100, fade_ms: 5, looped: false, duck_percent: 100, after_current: false, at: 0 });
    let mut data = vec![0_i16; FRAMES];
    render(mixers, &mut data, 1, &mut [0; FRAMES]);
    data[SETTLED..].iter().any(|&sample| sample != 0)
}

/// The sound helper holds no more than REQ-5524 lets it, counting what its
/// mixer holds (design section 1.5 fault 2, TODO-7650 B5): the trusted
/// core's ledger releases a sound as soon as it is forgotten, but a voice
/// may still be playing it out, and a decoder that forgot what it looped
/// or queued, then defined more, held beyond the ledger. A definition
/// beyond `MAX_HELD_SAMPLES` for a channel, or for all beyond the total the
/// trusted core sized from the machine's memory and told it
/// (`ToSound::TotalHeld`, DEC-7904 item 14), is refused and plays nothing,
/// while what is held plays on. A sound let go of that a voice still plays
/// stays counted until the voices are done with it, and one never played
/// is let go of at once. The total given here is two and a half channels'
/// worth, past the least of two that held before it was told, and the
/// helper refuses at exactly that figure, as the core's ledger does
/// (`hearing::tests::the_shared_total_is_the_figure_sized_from_the_machines_memory`).
#[test]
fn the_sound_helper_holds_no_more_than_its_bound_counting_what_voices_play_out() {
    use protocol::audio::{HELD_MEMORY_SHARE_DIVISOR, LEAST_TOTAL_HELD_SAMPLES, MAX_HELD_SAMPLES, total_held_samples};
    const RATE: u32 = 48_000;
    /// Half a channel's share: two fit in a channel.
    const PIECE: u64 = MAX_HELD_SAMPLES / 2;
    /// Bytes of 16-bit samples in one.
    const PIECE_BYTES: u64 = PIECE * 2;
    /// A machine whose share of memory holds five pieces.
    const MEMORY_BYTES: u64 = 5 * PIECE_BYTES * HELD_MEMORY_SHARE_DIVISOR;
    let total = total_held_samples(Some(MEMORY_BYTES));
    assert_eq!(total, 5 * PIECE);
    assert_eq!(LEAST_TOTAL_HELD_SAMPLES, 4 * PIECE, "the fifth piece is past the least total");
    let piece = u32::try_from(PIECE).unwrap();
    let mixers = Mutex::new(Mixers::new(RATE));
    set_total_held(&mixers, total);
    let define = |channel: u32, handle: u8| apply(&mixers, channel, Audio::Define { sound: Sound { handle, generation: 1 }, rate_hz: RATE, samples: piece });
    for handle in 0..3 {
        define(1, handle);
    }
    assert!(!sounds(&mixers, 2, 0), "the third piece of channel 1 was refused");
    assert!(sounds(&mixers, 0, 1), "what the channel holds plays on");

    // Handle 0 plays on: let go of, it is still held.
    apply(&mixers, 1, Audio::Forget(Sound { handle: 0, generation: 1 }));
    define(1, 3);
    assert!(!sounds(&mixers, 3, 2), "no room while a voice plays the sound let go of");
    // Handle 1 never played: let go of, its room is free at once.
    apply(&mixers, 1, Audio::Forget(Sound { handle: 1, generation: 1 }));
    define(1, 4);
    assert!(sounds(&mixers, 4, 2));
    // Every voice stopped and done: handle 0's room is free too.
    for voice in [1, 2] {
        apply(&mixers, 1, Audio::Stop { channel: voice, fade_ms: 5, at: 0 });
    }
    render(&mixers, &mut [0_i16; 800], 1, &mut [0; 800]);
    define(1, 5);
    assert!(sounds(&mixers, 5, 3));

    // Channel 1 holds two; channels 2 and 3 hold three more between them,
    // the fifth piece within the total told, and the sixth is refused
    // though its channel holds only one.
    for (channel, handle) in [(2, 0), (2, 1), (3, 0), (3, 1)] {
        define(channel, handle);
    }
    let held = |channel: u32| mixers.lock().unwrap().channels.get(&channel).map_or(0, |held| held.held.samples());
    let piece = usize::try_from(piece).unwrap();
    assert_eq!([held(1), held(2), held(3)], [2 * piece, 2 * piece, piece]);
}

/// TODO-6446: a definition the helper refuses past what it may hold left
/// its start silent, with nothing told. The start of a sound the helper
/// does not hold is now told as a start refused (script-api.md section
/// 3.5.10, reason `"start"`) on its audio channel, device 0, while a start
/// of a sound held tells nothing.
#[test]
fn a_start_of_a_sound_refused_for_room_is_told_as_a_start_refused() {
    use protocol::audio::MAX_HELD_SAMPLES;
    const RATE: u32 = 48_000;
    let mixers = Mutex::new(Mixers::new(RATE));
    let held = Sound { handle: 1, generation: 1 };
    let refused = Sound { handle: 2, generation: 1 };
    let channel_share = u32::try_from(MAX_HELD_SAMPLES).unwrap();
    assert_eq!(apply(&mixers, 1, Audio::Define { sound: held, rate_hz: RATE, samples: channel_share }), None);
    assert_eq!(apply(&mixers, 1, Audio::Define { sound: refused, rate_hz: RATE, samples: 1 }), None, "past the channel's share");
    let start =
        |sound: Sound, voice: u8| Audio::Start { channel: voice, sound, gain: 100, fade_ms: 5, looped: false, duck_percent: 100, after_current: false, at: 0 };
    assert_eq!(apply(&mixers, 1, start(held, 0)), None, "a sound held starts and tells nothing");
    assert_eq!(apply(&mixers, 1, start(refused, 3)), Some((3, CHANNEL_ITSELF, Refusal::Start)), "the refused sound's start is told");
}

/// A start of `SOUND` on audio channel `voice` at full gain.
fn start_on(voice: u8, after_current: bool) -> Audio {
    Audio::Start { channel: voice, sound: SOUND, gain: 100, fade_ms: 5, looped: false, duck_percent: 100, after_current, at: 0 }
}

/// The engine's INT-37: a stream is named by its audio channel and its
/// sound, so one sound streaming on two audio channels is two voices, each
/// with its own samples, and ending one leaves the other playing.
#[test]
fn one_sound_on_two_audio_channels_plays_as_two_independent_voices() {
    let mixers = Mutex::new(Mixers::new(8_000));
    // Channel 0 holds the mixer's buffering target, 400 ms; channel 2
    // more than a second, short of what would make the mixer skip ahead.
    for (voice, level, samples) in [(0_u8, 6_000_i16, 3_200), (2, 2_000, 9_000)] {
        apply(&mixers, 3, Audio::Stream { channel: voice, sound: SOUND, rate_hz: 8_000 });
        apply(&mixers, 3, start_on(voice, false));
        apply(&mixers, 3, Audio::StreamSamples { channel: voice, sound: SOUND, pcm: vec![level; samples] });
    }
    let mut data = vec![0_i16; 400];
    render(&mixers, &mut data, 1, &mut [0; 512]);
    assert!((7_800..=8_200).contains(&data[300]), "both voices, each its own samples: {}", data[300]);
    // The stream on channel 0 ends; what it holds plays out, then only
    // channel 2's is heard.
    apply(&mixers, 3, Audio::EndStream { channel: 0, sound: SOUND });
    let mut data = vec![0_i16; 4_000];
    render(&mixers, &mut data, 1, &mut [0; 512]);
    assert!((7_800..=8_200).contains(&data[2_000]), "both, while channel 0's plays out: {}", data[2_000]);
    assert!((1_900..=2_100).contains(&data[3_500]), "channel 2's alone: {}", data[3_500]);
}

/// The engine's INT-36: a stream's end plays out what its voice holds, then
/// ends it, and the sound queued after it on that audio channel starts.
#[test]
fn a_stream_end_starts_the_queued_sound() {
    let mixers = Mutex::new(Mixers::new(8_000));
    let queued = Sound { handle: 5, generation: 1 };
    apply(&mixers, 1, Audio::Stream { channel: 0, sound: SOUND, rate_hz: 8_000 });
    apply(&mixers, 1, start_on(0, false));
    // Half a second of the stream: above the mixer's buffering target.
    apply(&mixers, 1, Audio::StreamSamples { channel: 0, sound: SOUND, pcm: vec![6_000; 4_000] });
    apply(&mixers, 1, Audio::Define { sound: queued, rate_hz: 8_000, samples: 8_000 });
    apply(&mixers, 1, Audio::Samples { sound: queued, first: 0, pcm: vec![2_000; 8_000] });
    apply(&mixers, 1, Audio::Start { channel: 0, sound: queued, gain: 100, fade_ms: 5, looped: false, duck_percent: 100, after_current: true, at: 0 });
    let mut data = vec![0_i16; 4_800];
    render(&mixers, &mut data, 1, &mut [0; 512]);
    assert!((5_800..=6_200).contains(&data[300]), "the stream: {}", data[300]);
    // Its 4 000 samples end a little after 4 000 out, past the ramp in.
    assert!(data[4_200..].iter().all(|&sample| sample == 0), "without its end, the starved stream waits and nothing follows");
    apply(&mixers, 1, Audio::EndStream { channel: 0, sound: SOUND });
    let mut data = vec![0_i16; 800];
    render(&mixers, &mut data, 1, &mut [0; 512]);
    assert!((1_900..=2_100).contains(&data[600]), "the queued sound: {}", data[600]);
}

/// A stream begun again under a name still held replaces it, and a forget
/// of a sound ends every stream of it, on every audio channel.
#[test]
fn a_stream_under_a_held_name_replaces_it_and_a_forget_ends_every_stream() {
    let mixers = Mutex::new(Mixers::new(8_000));
    apply(&mixers, 1, Audio::Stream { channel: 0, sound: SOUND, rate_hz: 8_000 });
    apply(&mixers, 1, Audio::StreamSamples { channel: 0, sound: SOUND, pcm: vec![6_000; 4_000] });
    apply(&mixers, 1, Audio::Stream { channel: 0, sound: SOUND, rate_hz: 8_000 });
    apply(&mixers, 1, start_on(0, false));
    apply(&mixers, 1, Audio::StreamSamples { channel: 0, sound: SOUND, pcm: vec![3_000; 4_000] });
    let mut data = vec![0_i16; 400];
    render(&mixers, &mut data, 1, &mut [0; 512]);
    assert!((2_900..=3_100).contains(&data[300]), "the new stream's samples: {}", data[300]);
    apply(&mixers, 1, Audio::Stream { channel: 1, sound: SOUND, rate_hz: 8_000 });
    apply(&mixers, 1, start_on(1, false));
    apply(&mixers, 1, Audio::StreamSamples { channel: 1, sound: SOUND, pcm: vec![1_000; 4_000] });
    apply(&mixers, 1, Audio::Forget(SOUND));
    let mut data = vec![0_i16; 8_000];
    render(&mixers, &mut data, 1, &mut [0; 512]);
    assert!(data[7_000..].iter().all(|&sample| sample == 0), "both streams played out and ended");
    assert_eq!(mixers.lock().unwrap().sounding(), BTreeSet::new());
}

/// A tenth of a second of a 440 Hz sine of `peak` at 48 kHz, which loops
/// without a step: 44 whole cycles.
fn sine(peak: f64) -> Vec<i16> {
    #[expect(clippy::cast_possible_truncation, reason = "a sine of at most a 16-bit peak, rounded, is a 16-bit sample")]
    (0..4_800_u32).map(|at| (peak * (f64::from(at) * 440.0 * std::f64::consts::TAU / 48_000.0).sin()).round() as i16).collect()
}

/// `tabs` channels at 48 kHz, each with all four voices looping a sine of
/// `peak` at full gain.
fn loud_tabs(tabs: u32, peak: f64) -> Mutex<Mixers> {
    let mixers = Mutex::new(Mixers::new(48_000));
    for tab in 1..=tabs {
        for voice in 0..4_u8 {
            let sound = Sound { handle: voice.wrapping_add(1), generation: 1 };
            apply(&mixers, tab, Audio::Define { sound, rate_hz: 48_000, samples: 4_800 });
            apply(&mixers, tab, Audio::Samples { sound, first: 0, pcm: sine(peak) });
            apply(&mixers, tab, Audio::Start { channel: voice, sound, gain: 100, fade_ms: 5, looped: true, duck_percent: 100, after_current: false, at: 0 });
        }
    }
    mixers
}

/// The longest run of samples next to each other that are equal and at
/// the loudest magnitude of `data`: a clamp leaves the wave's tops flat,
/// many samples long.
fn longest_flat_top(data: &[i16]) -> usize {
    let top = data.iter().map(|sample| sample.unsigned_abs()).max().unwrap_or(0);
    let (mut longest, mut run) = (0_usize, 0_usize);
    for sample in data {
        run = if sample.unsigned_abs() == top { run.wrapping_add(1) } else { 0 };
        longest = longest.max(run);
    }
    longest
}

/// REQ-6933 items 1 and 2 (TODO-6940, DEC-6950): four voices at full gain
/// in each of three tabs, a sum twelve times over full scale that the
/// clamp cut flat, come out at or under the ceiling of -1 dBFS, with no
/// sample at full scale and the wave's tops still round. One tab's four
/// voices alone are limited as well, which the engine mixer's clamp hid
/// from the helper before.
#[test]
fn a_sum_that_clipped_comes_out_under_the_ceiling_and_is_not_cut_flat() {
    for tabs in [3, 1] {
        let mixers = loud_tabs(tabs, 32_767.0);
        let mut data = vec![0_i16; 48_000];
        render(&mixers, &mut data, 1, &mut vec![0; 2 * 48_000]);
        let loudest = data.iter().map(|sample| sample.unsigned_abs()).max().unwrap();
        assert!(i32::from(loudest) <= 29_203, "{tabs} tabs: the loudest sample, {loudest}, is over the ceiling of -1 dBFS, 29 203");
        assert!(data.iter().all(|&sample| sample != i16::MAX && sample != i16::MIN), "{tabs} tabs: a sample is at full scale");
        // Settled, the tops are a sine's: a 440 Hz wave at 48 kHz holds its
        // top for at most two samples.
        let flat = longest_flat_top(&data[24_000..]);
        assert!(flat <= 2, "{tabs} tabs: the wave's top is flat for {flat} samples");
        // And it is loud: turned down to the ceiling, not below it.
        assert!(loudest >= 29_000, "{tabs} tabs: the loudest sample is only {loudest}");
    }
}

/// REQ-6933 item 4 (TODO-6940): what a device buffer of 10 milliseconds
/// costs to fill, printed, with three tabs of four voices each over the
/// ceiling and under it.
#[test]
fn the_cost_of_filling_a_device_buffer_is_printed() {
    const BLOCK: usize = 480;
    const BLOCKS: usize = 2_000;
    for (name, peak) in [("over the ceiling", 30_000.0), ("under the ceiling", 2_000.0)] {
        let mixers = loud_tabs(3, peak);
        let mut data = vec![0_i16; 2 * BLOCK];
        let mut scratch = [0; 2 * BLOCK];
        let mut costs = Vec::with_capacity(BLOCKS);
        for _ in 0..BLOCKS {
            let started = Instant::now();
            render(&mixers, &mut data, 2, &mut scratch);
            costs.push(started.elapsed());
        }
        costs.sort();
        println!("a 10 ms device buffer, 3 tabs of 4 voices {name}: median {:?}, slowest {:?}", costs[BLOCKS / 2], costs[BLOCKS - 1]);
    }
}

/// REQ-6933 item 3: the end of a sound is still in the limiter, and what
/// the resampler holds of the mix rendered ahead (TODO-7796), when its
/// mixer falls silent, so the device is wanted until it has gone out, and
/// nothing of one sound waits there to be heard at the start of the next.
#[test]
fn the_device_runs_on_until_the_resampler_and_the_limiter_have_let_the_last_sound_out() {
    let mixers = playing(8_000);
    let delay = mixers.lock().unwrap().delay_frames();
    apply(&mixers, 1, Audio::Reset);
    // The reset took the mixer; the limiter holds nothing yet heard.
    let mut data = vec![0_i16; 400];
    render(&mixers, &mut data, 1, &mut [0; 800]);
    assert!(data.iter().all(|&sample| sample == 0));
    assert!(!mixers.lock().unwrap().device_wanted());
    // A sound cut off after a buffer: its last frames are in the limiter.
    play(&mixers, 1, 8_000);
    render(&mixers, &mut data, 1, &mut [0; 800]);
    apply(&mixers, 1, Audio::Reset);
    assert!(mixers.lock().unwrap().device_wanted(), "the limiter holds the end of the sound");
    // At most the limiter's delay and the mix the resampler holds, frame
    // by frame until the device is no longer wanted.
    let most = delay.saturating_add(resample::MOST_DELAY_SAMPLES);
    let mut tail = Vec::new();
    while mixers.lock().unwrap().device_wanted() && tail.len() < most {
        let mut frame = [0_i16; 1];
        render(&mixers, &mut frame, 1, &mut [0; 2]);
        tail.extend(frame);
    }
    assert!(!mixers.lock().unwrap().device_wanted(), "and then the device may stop, after {} frames", tail.len());
    assert!(tail.len() >= delay && tail[..delay].iter().all(|&sample| sample == 8_000), "the frames held back go out: {tail:?}");
}

/// The frames of the usual device buffer and of the small one at 48 kHz.
const USUAL: usize = buffer::USUAL_DEVICE_FRAMES as usize;
const SMALL: usize = buffer::LOCAL_DEVICE_FRAMES as usize;
/// More usual buffers than leave each remainder of a block once.
const USUAL_BUFFERS: usize = BLOCK_SAMPLES / 32 + 1;

/// One device buffer of `frames` at 48 kHz.
fn buffer_of(mixers: &Mutex<Mixers>, frames: usize) -> Vec<i16> {
    let mut data = vec![0_i16; frames];
    render(mixers, &mut data, 1, &mut vec![0; frames]);
    data
}

/// TODO-8451 (REQ-6535): a sound begun after the device was opened again
/// with the small buffer is heard at the same place in that buffer however
/// many usual buffers were filled before. On the code before, it came up
/// to 96 samples later, by their number, which put a key's note in the
/// buffer after.
#[test]
fn a_sound_begins_at_the_same_place_in_the_small_buffer_whatever_was_filled_before_it() {
    let places: Vec<Option<usize>> = (0..USUAL_BUFFERS)
        .map(|filled| {
            let mixers = Mutex::new(Mixers::new(MIX_RATE_HZ));
            for _ in 0..filled {
                buffer_of(&mixers, USUAL);
            }
            mixers.lock().unwrap().line_up();
            play(&mixers, 1, 8_000);
            buffer_of(&mixers, SMALL).iter().position(|&sample| sample != 0)
        })
        .collect();
    assert!(places[0].is_some(), "the sound is in its first buffer");
    assert!(places.iter().all(|place| *place == places[0]), "where the sound begins, by the usual buffers before it: {places:?}");
}

/// The other half of it: nothing heard is passed over. A sound playing
/// when the device is opened again goes on sample for sample.
#[test]
fn a_sound_playing_when_the_device_is_opened_again_loses_nothing() {
    let [kept, lined_up] = [false, true].map(|line_up| {
        let mixers = Mutex::new(Mixers::new(MIX_RATE_HZ));
        play(&mixers, 1, 8_000);
        let mut heard = buffer_of(&mixers, USUAL);
        if line_up {
            mixers.lock().unwrap().line_up();
        }
        for _ in 0..USUAL_BUFFERS {
            heard.extend(buffer_of(&mixers, SMALL));
        }
        heard
    });
    assert!(kept.iter().any(|&sample| sample != 0));
    assert_eq!(kept, lined_up);
}

/// TODO-7757 step 5 (RULE-109, RULE-33 item 3): what the audio thread
/// reports waits in the mixers and the queue carries only the word that it
/// waits, so with more reports made than the queue has room for before the
/// loop takes any, a cue heard still reaches the loop, and a view's
/// metered values reach it once, the latest. On the code before it each
/// report took a place of its own in a queue of 64, so a cue heard after
/// the metered values filled it was dropped, and a page waiting for it
/// waited for ever; this test does not compile there, `Told::Waiting` and
/// `Mixers::take_reports` being new.
#[test]
fn a_cue_heard_reaches_the_loop_past_the_queues_room_and_metered_values_coalesce() {
    /// The device's rate, and the stream's, a sixth of it: a second and a
    /// half of the stream fits its ring (`STREAM_RING_MS`, 1.6 seconds).
    const RATE: u32 = 48_000;
    const STREAM_RATE: u32 = 8_000;
    const STREAM_SAMPLES: usize = 12_000;
    /// The cue, three quarters of a second into the stream: heard after
    /// more buffers than the queue of the code before had room for
    /// reports, and before the buffers of the first look have all played.
    const CUE: u8 = 9;
    const CUE_AT: u64 = 6_000;
    const VIEW: u32 = 5;
    const LEVEL: i16 = 6_000;
    // Half a tick of frames: one metered report for each buffer.
    let half_tick = usize::try_from(RATE / REPORTS_PER_SECOND).unwrap();
    let (tell, told) = std::sync::mpsc::sync_channel(TOLD_QUEUE);
    let mut mixers = Mixers::new(RATE);
    mixers.tell(tell);
    let mixers = Mutex::new(mixers);
    apply(&mixers, VIEW, Audio::Stream { channel: 0, sound: SOUND, rate_hz: STREAM_RATE });
    apply(&mixers, VIEW, Audio::Start { channel: 0, sound: SOUND, gain: 100, fade_ms: 5, looped: false, duck_percent: 100, after_current: false, at: 0 });
    apply(&mixers, VIEW, Audio::StreamSamples { channel: 0, sound: SOUND, pcm: vec![LEVEL; STREAM_SAMPLES] });
    apply(&mixers, VIEW, Audio::Cue { channel: 0, sound: SOUND, position: CUE_AT, number: CUE });
    apply(&mixers, VIEW, Audio::Watch(vec![WatchSlot { channel: 0, device: protocol::audio::CHANNEL_DEVICE, kind: WATCH_LEVEL, part: 0 }]));
    let mut data = vec![0_i16; half_tick];
    let mut scratch = vec![0_i32; half_tick];
    let mut look = || {
        // More buffers than the queue has room: past the stream's end by
        // the second look.
        for _ in 0..=TOLD_QUEUE {
            render(&mixers, &mut data, 1, &mut scratch);
        }
        let queued: Vec<Told> = told.try_iter().collect();
        assert_eq!(queued, [Told::Waiting], "one word that reports wait");
        let reports = mixers.lock().unwrap().take_reports();
        let cues: Vec<FromSound> = reports.iter().filter(|report| matches!(report, FromSound::CueHeard { .. })).cloned().collect();
        let metered: Vec<FromSound> = reports.into_iter().filter(|report| matches!(report, FromSound::Metered { .. })).collect();
        (cues, metered)
    };
    let (cues, metered) = look();
    assert_eq!(cues, [FromSound::CueHeard { channel: VIEW, audio_channel: 0, number: CUE }], "the cue reaches the loop");
    assert_eq!(metered.len(), 1, "the view's values once: {metered:?}");
    // The stream has ended: the one report is the latest buffer's, silent,
    // and the word is sent again once the loop took the last.
    let (cues, metered) = look();
    assert_eq!(cues, []);
    assert_eq!(metered, [FromSound::Metered { channel: VIEW, values: vec![0] }], "the latest");
}

/// A channel's ten octave bands watched as ten slots of [`WATCH_BANDS`]
/// (script-api.md section 3.5.8, `"bands"`; DEC-8300 item 7, REQ-8308,
/// REQ-8320): a sine at 1 kHz on the channel lights its own band, the
/// sixth, leaves each neighbour at most a quarter of it, and the bands far
/// from it near 0; the mixer meters the channel's bands only while a slot
/// reads them. On the code before it a slot of kind 5 was refused by the
/// protocol's reader and the sound helper metered no band.
#[test]
fn a_channels_bands_are_metered_while_watched_and_a_sine_lights_its_own() {
    const RATE: u32 = 48_000;
    const VIEW: u32 = 6;
    /// The sine's frequency, the centre of the sixth band (x = 0).
    const HERTZ: f64 = 1_000.0;
    /// Two seconds of a half-scale sine, more than the metering needs.
    const SECONDS: usize = 2;
    let half_tick = usize::try_from(RATE / REPORTS_PER_SECOND).unwrap();
    let mut mixers = Mixers::new(RATE);
    let (tell, _told) = std::sync::mpsc::sync_channel(TOLD_QUEUE);
    mixers.tell(tell);
    let mixers = Mutex::new(mixers);
    let samples = SECONDS * usize::try_from(RATE).unwrap();
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss, reason = "a test tone of half scale")]
    let sine: Vec<i16> = (0..samples).map(|index| (16_384.0 * (2.0 * std::f64::consts::PI * HERTZ * index as f64 / f64::from(RATE)).sin()) as i16).collect();
    apply(&mixers, VIEW, Audio::Stream { channel: 0, sound: SOUND, rate_hz: RATE });
    apply(&mixers, VIEW, Audio::Start { channel: 0, sound: SOUND, gain: 100, fade_ms: 5, looped: false, duck_percent: 100, after_current: false, at: 0 });
    apply(&mixers, VIEW, Audio::StreamSamples { channel: 0, sound: SOUND, pcm: sine });
    let band = |part: usize| WatchSlot { channel: 0, device: protocol::audio::CHANNEL_DEVICE, kind: WATCH_BANDS, part: u8::try_from(part).unwrap() };
    apply(&mixers, VIEW, Audio::Watch((0..SPECTRUM_BANDS).map(band).collect()));
    let bands_metered = || mixers.lock().unwrap().channels.get(&VIEW).is_some_and(|channel| channel.mixer.is_bands_metered(0));
    assert!(bands_metered(), "watched, the channel's bands are metered");
    let mut data = vec![0_i16; half_tick];
    let mut scratch = vec![0_i32; half_tick];
    // Half a second, then the latest report.
    for _ in 0..10 {
        render(&mixers, &mut data, 1, &mut scratch);
    }
    let reports = mixers.lock().unwrap().take_reports();
    let Some(FromSound::Metered { values, .. }) = reports.into_iter().rev().find(|report| matches!(report, FromSound::Metered { .. })) else {
        panic!("no metered report")
    };
    assert_eq!(values.len(), SPECTRUM_BANDS);
    let own = values[5];
    assert!(own >= 100, "the 1 kHz band reads a half-scale sine: {values:?}");
    assert!(values[4] <= own / 4 + 1 && values[6] <= own / 4 + 1, "each neighbour at most a quarter: {values:?}");
    assert!(values[..3].iter().chain(&values[8..]).all(|far| *far <= 2), "far bands near 0: {values:?}");
    apply(&mixers, VIEW, Audio::Watch(vec![]));
    assert!(!bands_metered(), "unwatched, they are not");
}

/// The cost of a channel's bands to the sound helper (TODO-8294, DEC-8301
/// item 3.4): four audio channels each playing, rendered for ten seconds
/// with each channel's level watched, then with its level and its ten
/// bands; the time of a tick, 50 milliseconds of sound, is printed for
/// each. A measurement, run by hand in a release build.
#[test]
#[ignore = "a measurement: cargo test --release -p neoteletext-sound -- --ignored --nocapture the_bands_cost"]
fn the_bands_cost_per_tick_with_four_channels_watched() {
    const RATE: u32 = 48_000;
    const VIEW: u32 = 7;
    const SECONDS: usize = 10;
    const TICKS_PER_SECOND: usize = 20;
    let half_tick = usize::try_from(RATE / REPORTS_PER_SECOND).unwrap();
    let cost = |bands: bool| {
        let mut mixers = Mixers::new(RATE);
        let (tell, _told) = std::sync::mpsc::sync_channel(TOLD_QUEUE);
        mixers.tell(tell);
        let mixers = Mutex::new(mixers);
        let samples = (SECONDS + 1) * usize::try_from(RATE).unwrap();
        let mut slots = Vec::new();
        for channel in 0..4_u8 {
            let sound = Sound { handle: 2 + channel, generation: 1 };
            // A different tone a channel, so that every band has work.
            #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss, reason = "a test tone")]
            let tone: Vec<i16> = (0..samples)
                .map(|index| (8_000.0 * (2.0 * std::f64::consts::PI * 110.0 * f64::from(channel + 1) * index as f64 / f64::from(RATE)).sin()) as i16)
                .collect();
            apply(&mixers, VIEW, Audio::Stream { channel, sound, rate_hz: RATE });
            apply(&mixers, VIEW, Audio::Start { channel, sound, gain: 100, fade_ms: 5, looped: false, duck_percent: 100, after_current: false, at: 0 });
            apply(&mixers, VIEW, Audio::StreamSamples { channel, sound, pcm: tone });
            slots.push(WatchSlot { channel, device: protocol::audio::CHANNEL_DEVICE, kind: WATCH_LEVEL, part: 0 });
            if bands {
                slots.extend((0..SPECTRUM_BANDS).map(|part| WatchSlot {
                    channel,
                    device: protocol::audio::CHANNEL_DEVICE,
                    kind: WATCH_BANDS,
                    part: u8::try_from(part).unwrap(),
                }));
            }
        }
        apply(&mixers, VIEW, Audio::Watch(slots));
        let mut data = vec![0_i16; half_tick];
        let mut scratch = vec![0_i32; half_tick];
        let started = Instant::now();
        for _ in 0..SECONDS * TICKS_PER_SECOND * 2 {
            render(&mixers, &mut data, 1, &mut scratch);
            drop(mixers.lock().unwrap().take_reports());
        }
        started.elapsed() / u32::try_from(SECONDS * TICKS_PER_SECOND).unwrap()
    };
    let level = cost(false);
    let bands = cost(true);
    println!("a tick of four channels: {level:?} with their levels watched, {bands:?} with their levels and bands");
}
