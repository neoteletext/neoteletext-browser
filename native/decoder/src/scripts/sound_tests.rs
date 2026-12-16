//! The scripts' sound keeper's tests: loads through the keeper as the
//! script host's batch and the fetcher's answers drive it.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::arithmetic_side_effects, clippy::panic, reason = "tests")]

use neoteletext_audio::encode::{Sound as Writer, sound_file};
use protocol::audio::{Audio, MAX_SOUND_SAMPLES, Sound};
use protocol::script::sound::{MAX_SOUND_PIECE_BYTES, SoundPiece};

use super::*;
use crate::engine::tests::{OPUS_FRAME_SAMPLES, OPUS_PACKET, opus_frames};

/// The page the loads are made for.
const PAGE: u16 = 0x100;
/// Opus frames a second: 20 ms each (decision E.124).
const FRAMES_PER_SECOND: usize = 50;

/// A sound file of one stored Opus sound labelled `label`, of `frames`
/// 20 ms frames.
fn file_of(label: &str, frames: usize) -> Vec<u8> {
    let samples = u32::try_from(frames * OPUS_FRAME_SAMPLES).unwrap();
    let mut sound = Writer::opus(1, 1, OPUS_PACKET, &opus_frames(frames), samples).unwrap();
    sound.label = Some(label.as_bytes().to_vec());
    sound_file(&[sound]).unwrap()
}

/// Loads `file` as load `load` of the page context, as the batch asks and
/// the fetcher answers in pieces: what the load came to. The voice
/// operations the ask itself made are taken first, so that what the
/// engine holds after is the load's own.
fn load(keeper: &mut Keeper, engine: &mut Engine, load: u16, file: &[u8]) -> LoadOutcome {
    let name = SoundName::parse(b"tune.ttau").unwrap();
    let mut out = Vec::new();
    keeper.operations(&[SoundOperation::Load { context: ContextId::Page, load, name }], &|_, _| true, &|_| false, PAGE, engine, &mut out).unwrap();
    engine.take_sounds();
    let total = u32::try_from(file.len()).unwrap();
    for (index, piece) in file.chunks(MAX_SOUND_PIECE_BYTES).enumerate() {
        let offset = u32::try_from(index * MAX_SOUND_PIECE_BYTES).unwrap();
        keeper.answered(SoundAnswer::Piece(SoundPiece { load, total, offset, bytes: piece.to_vec() }), engine, &mut out).unwrap();
    }
    let reports = keeper.take_reports(usize::MAX);
    match reports.as_slice() {
        [SoundReport::Loaded { load: reported, outcome }] if *reported == load => outcome.clone(),
        other => panic!("one report of the load, not {other:?}"),
    }
}

/// Whether the receiver holds a sound under the handle and generation the
/// keeper's last load was given, had it held one: a play of it is tried,
/// as a rule's command, and the voice operations it makes are looked at.
/// A stored sound reaches the sound helper only when it is to play, so
/// the receiver is asked this way.
fn last_load_held(keeper: &Keeper, engine: &mut Engine) -> bool {
    const VOICE: u8 = 0;
    let handle = SCRIPT_SOUND_HANDLES.clone().find(|handle| !keeper.generations.contains_key(handle)).unwrap();
    engine.take_sounds();
    engine.script_control(VOICE, ControlOperation::Play, handle, keeper.generation, 100, 0, Some(PAGE));
    let held = engine.take_sounds().iter().any(|audio| matches!(audio, Audio::Start { sound, .. } if sound.handle == handle));
    engine.script_control(VOICE, ControlOperation::Stop, 0, 0, 0, 0, None);
    engine.take_sounds();
    held
}

/// A script's sound file is refused whole, by the bound's name, before
/// any of it reaches the receiver: one sound longer than the browser
/// plays (`MAX_SOUND_SAMPLES`), and a file that would take the scripts'
/// loads past `MAX_LOADED_SOUND_SECONDS`. Before, the first loaded,
/// though the sound helper is never given a sound so long; and the second
/// was pushed into the receiver first and refused after, so the receiver
/// held sounds under handles the keeper counted free (TODO-7650 B5).
#[test]
fn a_load_past_a_bound_is_refused_before_the_receiver_holds_any_of_it() {
    /// The length of each of two files, in seconds.
    const FIRST_SECONDS: usize = 200;
    let mut engine = Engine::new();
    engine.open_page(Some(PAGE));
    let mut keeper = Keeper::default();

    let frames = usize::try_from(MAX_SOUND_SAMPLES).unwrap() / OPUS_FRAME_SAMPLES + 1;
    assert_eq!(load(&mut keeper, &mut engine, 1, &file_of("long", frames)), LoadOutcome::Bound(String::from("MAX_SOUND_SAMPLES")));
    assert!(!last_load_held(&keeper, &mut engine), "nothing of the refused file reached the receiver");

    // Two files of 200 seconds: the second would hold 400 of the 349.
    let first_seconds = u32::try_from(FIRST_SECONDS).unwrap();
    assert!(MAX_LOADED_SOUND_SECONDS > first_seconds && MAX_LOADED_SOUND_SECONDS < 2 * first_seconds);
    assert!(matches!(load(&mut keeper, &mut engine, 2, &file_of("first", FIRST_SECONDS * FRAMES_PER_SECOND)), LoadOutcome::Loaded(_)));
    assert_eq!(
        load(&mut keeper, &mut engine, 3, &file_of("second", FIRST_SECONDS * FRAMES_PER_SECOND)),
        LoadOutcome::Bound(String::from("MAX_LOADED_SOUND_SECONDS"))
    );
    assert!(!last_load_held(&keeper, &mut engine), "nothing of the second file reached the receiver");
}

/// `MAX_LOADED_SOUND_SECONDS` is what one channel's share of the sound
/// helper (`MAX_HELD_SAMPLES`) holds at the highest rate, 349 seconds,
/// not a round number (DEC-7904 item 14, gap M8): a file of 200 seconds
/// loads, and then one that fills the share to its last whole second, and
/// not a second more. Fails on the code before it, whose bound of 180
/// seconds refused the first file.
#[test]
fn the_loaded_seconds_follow_a_channels_held_share() {
    use protocol::audio::{HIGHEST_RATE_HZ, MAX_HELD_SAMPLES};
    const FIRST_SECONDS: usize = 200;
    assert_eq!(u64::from(MAX_LOADED_SOUND_SECONDS), MAX_HELD_SAMPLES / u64::from(HIGHEST_RATE_HZ));
    let rest = usize::try_from(MAX_LOADED_SOUND_SECONDS).unwrap() - FIRST_SECONDS;
    let mut engine = Engine::new();
    engine.open_page(Some(PAGE));
    let mut keeper = Keeper::default();
    assert!(matches!(load(&mut keeper, &mut engine, 1, &file_of("first", FIRST_SECONDS * FRAMES_PER_SECOND)), LoadOutcome::Loaded(_)));
    assert_eq!(
        load(&mut keeper, &mut engine, 2, &file_of("past", (rest + 1) * FRAMES_PER_SECOND)),
        LoadOutcome::Bound(String::from("MAX_LOADED_SOUND_SECONDS")),
        "a second past the share"
    );
    assert!(matches!(load(&mut keeper, &mut engine, 3, &file_of("rest", rest * FRAMES_PER_SECOND)), LoadOutcome::Loaded(_)), "the share's last second");
}

/// A script's play uses the generation its handle was loaded with (design
/// section 1.5 fault 3, DEC-7872 item 6). The first load is generation 1,
/// as every play once was, so the second load's sound, generation 2, is
/// the one a play of generation 1 never started.
#[test]
fn a_script_plays_a_loaded_sound_at_the_generation_it_was_loaded_with() {
    const VOICE: u8 = 1;
    let mut engine = Engine::new();
    engine.open_page(Some(PAGE));
    let mut keeper = Keeper::default();
    let LoadOutcome::Loaded(first) = load(&mut keeper, &mut engine, 1, &file_of("first", 10)) else { panic!("the first file loads") };
    let LoadOutcome::Loaded(second) = load(&mut keeper, &mut engine, 2, &file_of("second", 10)) else { panic!("the second file loads") };
    engine.take_sounds();
    let (first, second) = (first[0].handle, second[0].handle);
    assert_ne!(first, second);
    assert_eq!((keeper.generation_of(first), keeper.generation_of(second)), (1, 2));

    engine.script_sound(
        PAGE,
        &[SoundOperation::Play {
            context: ContextId::Page,
            channel: VOICE,
            sound: second,
            gain: 100,
            flags: 0,
            fade_ms: neoteletext_audio::MIN_FADE_MS,
            duck: 0,
            local: 0,
            at: 0,
        }],
        &|handle| keeper.generation_of(handle),
    );
    let sound = Sound { handle: second, generation: 2 };
    let sounds = engine.take_sounds();
    assert!(sounds.iter().any(|audio| matches!(audio, Audio::Start { channel: VOICE, sound: started, .. } if *started == sound)), "{sounds:?}");
}

/// A stream is given to the sound helper whole, from its first block,
/// and fed so that what the sound helper holds ahead of what it has
/// played is, on average, the lead the mixer trims a live sound's rate to
/// keep (`STREAM_LEAD_MS`, its `STREAM_TARGET_MS`). The keeper is woken
/// as the decoder's loop wakes it, when `due_us` says.
///
/// Before (TODO-7928), the keeper pushed its whole lead of 600
/// milliseconds and then played, and the receiver, which joins a live
/// sound at its newest block, began at the lead's last block: the first
/// 29 blocks never reached the sound helper. And it let the lead fall to
/// 400 milliseconds before filling it to 600 again, about 500 on average,
/// so the mixer played the stream fast until it held 400, and the stream
/// was heard early by the difference.
#[test]
fn a_stream_is_given_whole_from_its_first_block_with_its_lead_held_at_the_mixers_target() {
    let played = played_at(STREAM_RATE_UNIT, None);
    assert_eq!(played.started_ms, Some(0), "the stream started when its bytes came");
    let block_samples = i64::try_from(OPUS_FRAME_SAMPLES).unwrap();
    assert_eq!(played.given, i64::try_from(PLAYED_BLOCKS).unwrap() * block_samples, "every block reached the sound helper, from the first");
    let target_ms = i64::from(STREAM_LEAD_MS);
    let half_block_ms = i64::from(BLOCK_MILLISECONDS) / 2;
    assert!((played.average_lead_ms - target_ms).abs() <= half_block_ms, "the lead averaged {} ms, not the mixer's {target_ms} ms", played.average_lead_ms);
}

/// DEC-8300 item 5 (script-api.md section 3.5.9, REQ-8306): a stream
/// opened at twice its speed is stretched to half its length with its
/// pitch kept, and its lead is held in played time at the mixer's target,
/// so the file is fed twice as fast; a change of rate is reported as
/// `RateChanged` at once, for the script's `ratechange` at its next step.
/// Before it, the feeder fed the file at its own speed whatever the rate,
/// and the sound helper was given every sample as decoded.
#[test]
fn a_stream_at_twice_its_speed_is_given_in_half_the_samples_with_its_lead_held_in_played_time() {
    let played = played_at(MAX_STREAM_RATE, None);
    assert_eq!(played.started_ms, Some(0), "the stream started when its bytes came");
    let block_samples = i64::try_from(OPUS_FRAME_SAMPLES).unwrap();
    let whole = i64::try_from(PLAYED_BLOCKS).unwrap() * block_samples;
    // The stretcher holds back at most a frame of 25 milliseconds while it
    // works, and plays it out at the end.
    let frame = 25 * SAMPLES_PER_MS;
    assert!((played.given - whole / 2).abs() <= frame, "{} samples given for {whole} at twice the speed", played.given);
    let target_ms = i64::from(STREAM_LEAD_MS);
    assert!(
        (played.average_lead_ms - target_ms).abs() <= i64::from(BLOCK_MILLISECONDS),
        "the lead averaged {} ms, not the mixer's {target_ms} ms",
        played.average_lead_ms
    );
    let ended = played.ended_ms.expect("the stream ended");
    let half_ms = i64::try_from(PLAYED_BLOCKS).unwrap() * i64::from(BLOCK_MILLISECONDS) / 2;
    assert!((ended - half_ms).abs() <= i64::from(STREAM_LEAD_MS), "ended at {ended} ms, not about {half_ms}");

    let changed = played_at(STREAM_RATE_UNIT, Some((2_000, MIN_STREAM_RATE)));
    assert_eq!(changed.rate_changes, [2_000], "one RateChanged, reported at the change");
    // Two seconds at the stream's speed, then eight at half: 2 + 16 seconds,
    // past the run's end, so the stream has not ended within it.
    assert_eq!(changed.ended_ms, None, "at half speed the rest takes sixteen seconds");
}

/// DEC-8300 item 7 (script-api.md section 3.5.9, `peaks`; REQ-8309): the
/// decoder reports a stream's peaks as it decodes them, every span of
/// `STREAM_PEAK_MS` from the first, in reports of at most
/// `STREAM_PEAKS_PER_REPORT` that follow one another, each the largest
/// magnitude of the span's samples on RULE-32's scale, the last span's
/// before the end is reported. Before it the decoder reported no peaks.
#[test]
fn a_streams_peaks_are_its_decoded_spans_largest_magnitudes() {
    let played = played_at(STREAM_RATE_UNIT, None);
    assert!(played.ended_ms.is_some(), "the stream ended");
    let span_samples = usize::try_from(STREAM_PEAK_MS / BLOCK_MILLISECONDS).unwrap() * OPUS_FRAME_SAMPLES;
    let expected: Vec<u8> = played
        .samples
        .chunks(span_samples)
        .map(|span| neoteletext_audio_mix::meter_level(span.iter().map(|sample| sample.unsigned_abs()).max().unwrap()))
        .collect();
    assert_eq!(expected.len(), PLAYED_BLOCKS * usize::try_from(BLOCK_MILLISECONDS).unwrap() / usize::try_from(STREAM_PEAK_MS).unwrap());
    let mut next = 0_u32;
    let mut reported = Vec::new();
    for (first, span_ms, peaks) in &played.peaks {
        assert_eq!((*first, *span_ms), (next, STREAM_PEAK_MS), "the reports follow one another, at the span of {STREAM_PEAK_MS} ms");
        assert!(peaks.len() <= STREAM_PEAKS_PER_REPORT);
        next += u32::try_from(peaks.len()).unwrap();
        reported.extend_from_slice(peaks);
    }
    assert_eq!(reported, expected, "each span's peak is its samples' largest magnitude");
    assert!(expected.iter().any(|peak| *peak > 0), "the stream is not silent");
}

/// Ten seconds of blocks, the stream the tests of its lead play.
const PLAYED_BLOCKS: usize = 10 * FRAMES_PER_SECOND;
/// Samples a millisecond at the Opus rate, 48 kHz.
const SAMPLES_PER_MS: i64 = 48;

/// What [`played_at`] saw.
struct Played {
    /// When the voice started, in milliseconds of the run.
    started_ms: Option<i64>,
    /// The samples the sound helper was given.
    given: i64,
    /// The lead the sound helper held, averaged from a second after the
    /// start to a second before the end, in milliseconds.
    average_lead_ms: i64,
    /// When the stream's end was reported.
    ended_ms: Option<i64>,
    /// When each `RateChanged` was reported.
    rate_changes: Vec<i64>,
    /// The samples given, in order.
    samples: Vec<i16>,
    /// Each report of peaks: its first span, its span's milliseconds and
    /// its peaks.
    peaks: Vec<(u32, u32, Vec<u8>)>,
}

/// Plays [`PLAYED_BLOCKS`] of a stream opened at `rate` hundredths, for
/// twelve seconds of the decoder's loop stepped a millisecond at a time,
/// the keeper woken as the loop wakes it (when `due_us` says), with the
/// rate changed to the second of `change` at its first, in milliseconds.
fn played_at(rate: u16, change: Option<(u64, u16)>) -> Played {
    const VOICE: u8 = 2;
    const STREAM: u8 = 1;
    const STEP_US: u64 = 1_000;
    const RUN_MS: u64 = 12_000;
    let mut engine = Engine::new();
    engine.open_page(Some(PAGE));
    engine.set_now_us(0);
    let mut keeper = Keeper::default();
    let file = neoteletext_audio::encode::stream_file(1, 1, b"talk", OPUS_PACKET, &opus_frames(PLAYED_BLOCKS)).unwrap();
    let name = SoundName::parse(b"talk.ttau").unwrap();
    let mut out = Vec::new();
    let open = SoundOperation::StreamOpen { context: ContextId::Page, stream: STREAM, channel: VOICE, from_ms: 0, gain: 100, flags: 0, rate, name };
    keeper.operations(&[open], &|_, _| true, &|_| true, PAGE, &mut engine, &mut out).unwrap();
    let request = keeper.feeder.as_ref().unwrap().request;
    let total_bytes = Some(u64::try_from(file.len()).unwrap());
    keeper.answered(SoundAnswer::StreamHead { stream: STREAM, request, start_byte: 0, total_bytes }, &mut engine, &mut out).unwrap();
    keeper.answered(SoundAnswer::StreamPiece { stream: STREAM, request, bytes: file }, &mut engine, &mut out).unwrap();

    let (mut given, mut started_ms, mut leads, mut ended_ms, mut rate_changes) = (0_i64, None, Vec::new(), None, Vec::new());
    let (mut samples, mut peaks) = (Vec::new(), Vec::new());
    let mut due = 0_u64;
    let mut played_ms = None;
    for now_ms in 0..RUN_MS {
        let now = now_ms * STEP_US;
        engine.set_now_us(now);
        engine.tick_audio(now_ms);
        if let Some((at, to)) = change
            && at == now_ms
        {
            let control = SoundOperation::StreamControl { stream: STREAM, control: StreamControl::Rate, value: u32::from(to) };
            keeper.operations(&[control], &|_, _| true, &|_| true, PAGE, &mut engine, &mut out).unwrap();
            due = now;
        }
        if now >= due {
            keeper.feed(&mut engine, &mut out).unwrap();
            due = keeper.due_us(now).unwrap_or(u64::MAX);
        }
        for audio in engine.take_sounds() {
            match audio {
                Audio::StreamSamples { channel: VOICE, pcm, .. } => {
                    given += i64::try_from(pcm.len()).unwrap();
                    samples.extend_from_slice(&pcm);
                }
                Audio::Start { channel: VOICE, .. } if started_ms.is_none() => started_ms = Some(i64::try_from(now_ms).unwrap()),
                _ => {}
            }
        }
        for report in keeper.take_reports(usize::MAX) {
            match report {
                SoundReport::Stream(state) if state.state == StreamState::Ended => ended_ms = Some(i64::try_from(now_ms).unwrap()),
                SoundReport::Stream(state) if state.state == StreamState::RateChanged => rate_changes.push(i64::try_from(now_ms).unwrap()),
                SoundReport::StreamPeaks(report) => peaks.push((report.first, report.span_ms, report.peaks)),
                _ => {}
            }
        }
        if let Some(started) = started_ms
            && ended_ms.is_none()
        {
            let elapsed = i64::try_from(now_ms).unwrap() - started;
            leads.push((elapsed, given - elapsed * SAMPLES_PER_MS));
            played_ms = Some(elapsed);
        }
    }
    let last_ms = played_ms.unwrap_or(0);
    let held: Vec<i64> = leads.iter().filter(|(ms, _)| *ms >= 1_000 && *ms < last_ms - 1_000).map(|(_, lead)| *lead).collect();
    let average_lead_ms = held.iter().sum::<i64>() / i64::try_from(held.len().max(1)).unwrap() / SAMPLES_PER_MS;
    Played { started_ms, given, average_lead_ms, ended_ms, rate_changes, samples, peaks }
}

/// TODO-6446 and TODO-7650 item 6: a script's play that starts nothing is
/// not silent. One armed for a page the audio receiver does not have open
/// (the fault TODO-7903 found) is told to the page as a start refused
/// (event 25, `refused` with the reason "start", section 3.5.10) and to
/// the developer's log with why; the same play once the page is open
/// starts, and nothing is told.
#[test]
fn a_play_that_starts_nothing_is_told_to_the_page_and_the_developer() {
    const VOICE: u8 = 3;
    const OTHER_PAGE: u16 = 0x101;
    let mut engine = Engine::new();
    engine.open_page(Some(PAGE));
    let mut keeper = Keeper::default();
    let LoadOutcome::Loaded(sounds) = load(&mut keeper, &mut engine, 1, &file_of("greeting", 10)) else { panic!("the file loads") };
    let handle = sounds[0].handle;
    let play = [SoundOperation::Play {
        context: ContextId::Page,
        channel: VOICE,
        sound: handle,
        gain: 100,
        flags: 0,
        fade_ms: neoteletext_audio::MIN_FADE_MS,
        duck: 0,
        local: 0,
        at: 0,
    }];
    // The receiver has another page open: the play is armed, not started.
    engine.open_page(Some(OTHER_PAGE));
    engine.take_sounds();
    engine.script_sound(PAGE, &play, &|handle| keeper.generation_of(handle));
    let sounds = engine.take_sounds();
    assert!(!sounds.iter().any(|audio| matches!(audio, Audio::Start { .. })), "{sounds:?}");
    let refusals = engine.script_sound_state().take_refusals(usize::MAX);
    assert_eq!(refusals, [SoundReport::Refused { channel: VOICE, local: 0, what: protocol::script::Refusal::Start }]);
    let lines = engine.script_sound_state().take_unstarted();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains(&format!("handle {handle} generation 1 on channel {VOICE}")) && lines[0].contains("not the page"), "{lines:?}");
    // With its page open, it starts, and nothing is told.
    engine.open_page(Some(PAGE));
    engine.take_sounds();
    engine.script_sound(PAGE, &play, &|handle| keeper.generation_of(handle));
    assert!(engine.take_sounds().iter().any(|audio| matches!(audio, Audio::Start { channel: VOICE, .. })));
    assert_eq!(engine.script_sound_state().take_refusals(usize::MAX), []);
    assert_eq!(engine.script_sound_state().take_unstarted(), Vec::<String>::new());
}

/// Section 3.5.9: a stream opened paused from `from` milliseconds stands
/// there, so its metadata report gives that place, not 0 (TODO-8348; the
/// conformance check `sound.limit.from` read 0 before).
#[test]
fn a_stream_opened_paused_from_a_place_reports_that_place() {
    const VOICE: u8 = 2;
    const STREAM: u8 = 1;
    const FROM_MS: u32 = 500;
    const _: () = assert!(FROM_MS.is_multiple_of(BLOCK_MILLISECONDS), "a whole block, so the place reads back exactly");
    let mut engine = Engine::new();
    engine.open_page(Some(PAGE));
    engine.set_now_us(0);
    let mut keeper = Keeper::default();
    let file = neoteletext_audio::encode::stream_file(1, 1, b"talk", OPUS_PACKET, &opus_frames(PLAYED_BLOCKS)).unwrap();
    let name = SoundName::parse(b"talk.ttau").unwrap();
    let mut out = Vec::new();
    let open = SoundOperation::StreamOpen {
        context: ContextId::Page,
        stream: STREAM,
        channel: VOICE,
        from_ms: FROM_MS,
        gain: 100,
        flags: STREAM_PAUSED,
        rate: STREAM_RATE_UNIT,
        name,
    };
    keeper.operations(&[open], &|_, _| true, &|_| true, PAGE, &mut engine, &mut out).unwrap();
    let request = keeper.feeder.as_ref().unwrap().request;
    let total_bytes = Some(u64::try_from(file.len()).unwrap());
    keeper.answered(SoundAnswer::StreamHead { stream: STREAM, request, start_byte: 0, total_bytes }, &mut engine, &mut out).unwrap();
    keeper.answered(SoundAnswer::StreamPiece { stream: STREAM, request, bytes: file }, &mut engine, &mut out).unwrap();
    let places: Vec<u32> = keeper
        .take_reports(usize::MAX)
        .into_iter()
        .filter_map(|report| match report {
            SoundReport::Stream(state) if state.state == StreamState::Metadata => Some(state.position_ms),
            _ => None,
        })
        .collect();
    assert_eq!(places, [FROM_MS]);
}
