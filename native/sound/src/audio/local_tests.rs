//! Tests of local sounds and metering in the sound helper, with a scripted
//! device: the test renders the buffers the output device would ask for
//! (neoteletext-common's `docs/page-rules.md` RULE-32, RULE-33, RULE-60,
//! RULE-62; REQ-6535). The instruments are the instrument process's work
//! (DEC-7605) on a thread of the test's, over the link the helper uses.

use std::io::{PipeReader, PipeWriter, Write as _};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Duration;

use neoteletext_audio_mix::LOCAL_BLOCK_SAMPLES;
use protocol::audio::{Audio, LocalStart, Sound, WatchSlot};
use protocol::instruments::{Block, ChannelMasks, FromInstruments, TAP_CHANNELS, ToInstruments, read_to_instruments, write_from_instruments};

use super::local::{LOCAL_MIDI_QUEUE, LOCAL_OVERRUN_BUFFERS, Locals};
use super::{Deadlines, Link, Mixers, TOLD_QUEUE, Told, apply, render};

/// The output device's rate, the instruments' own.
const RATE: u32 = 48_000;
/// The usual device buffer: 10 milliseconds of frames (RULE-64).
const BUFFER: usize = 480;
/// The view the tests play in.
const VIEW: u32 = 7;
/// The audio channel the local sound plays on.
const VOICE: u8 = 0;
const SOUND: Sound = Sound { handle: 1, generation: 1 };
/// The tape echo's codec code, an effect (effects.md section 4).
const TAPE_ECHO: u8 = 22;

/// The families that have a local sound, by codec code and variant.
const FAMILIES: [(&str, u8, u8); 11] = [
    ("synth7", 13, 0),
    ("synth106", 14, 0),
    ("synth60", 14, 1),
    ("synthD", 15, 0),
    ("synth53", 16, 0),
    ("synth52", 16, 1),
    ("synth51", 16, 2),
    ("synth8", 17, 0),
    ("synth80", 18, 0),
    ("synth303", 20, 0),
    ("synth808", 21, 0),
];

/// The key a test strikes on `family`: middle C, or on synth808, whose
/// keys are drums by the General MIDI percussion map and whose middle C
/// is none, the acoustic snare (the engine's `synth808::patch::drum_of_key`).
fn test_key(family: u8) -> u8 {
    /// synth808's family code, and its acoustic snare.
    const SYNTH808: u8 = 21;
    const SNARE: u8 = 38;
    const MIDDLE_C: u8 = 60;
    if family == SYNTH808 { SNARE } else { MIDDLE_C }
}

/// Mixers with no instrument process.
fn unlinked() -> (Mixers, Receiver<Told>) {
    let (tell, told) = sync_channel(TOLD_QUEUE);
    let mut mixers = Mixers::new(RATE);
    mixers.tell(tell);
    (mixers, told)
}

/// Mixers whose local sounds the instruments render on a thread, over the
/// link: patient, so that an unoptimised build on a loaded machine never
/// turns a block into silence.
fn mixers() -> (Mutex<Mixers>, Receiver<Told>) {
    let (mut mixers, told) = unlinked();
    let (requests, replies) = instruments::in_thread().unwrap();
    mixers.attach(VIEW, Link::new(requests, replies, Deadlines::PATIENT));
    (Mutex::new(mixers), told)
}

/// Starts a local sound of `family` on [`VOICE`], with no bank: the
/// family's own default patch.
fn start(mixers: &Mutex<Mixers>, family: u8, variant: u8) {
    let start = LocalStart { sound: SOUND, family, variant, option: 0, split: 0, gain: 100, fade_ms: 5, duck_percent: 100, setup: Vec::new() };
    apply(mixers, VIEW, Audio::Local { channel: VOICE, start });
}

fn midi(mixers: &Mutex<Mixers>, status: u8, data1: u8, data2: u8) {
    apply(mixers, VIEW, Audio::LocalMidi { channel: VOICE, status, data1, data2 });
}

/// One device buffer of `frames` mono frames.
fn buffer(mixers: &Mutex<Mixers>, frames: usize) -> Vec<i16> {
    let mut data = vec![0_i16; frames];
    render(mixers, &mut data, 1, &mut vec![0; frames.saturating_mul(2)]);
    data
}

/// The metered reports told since the last look, newest last.
fn metered(told: &Receiver<Told>) -> Vec<Vec<u8>> {
    told.try_iter().filter_map(|told| if let Told::Metered { channel: VIEW, values, count } = told { Some(values[..count].to_vec()) } else { None }).collect()
}

/// RULE-62, RULE-64 (REQ-6535): a note on queued before a buffer is given
/// to the instrument before that buffer's first block, for every family:
/// no buffer is held ahead, and a message waits at most one block. The
/// note's first sample is then the instrument's own to make: within the
/// first block for the families that sound at once, and in the second for
/// those whose voice begins at its next block (the positions are printed).
/// A position is counted from where the buffer's first frame comes out of
/// the limiter, its look-ahead after the buffer's start (REQ-6933 item 3,
/// DEC-6950 item 4): that delay is the limiter's, 1.5 milliseconds for
/// every sound, and no buffer held ahead of the instrument.
#[test]
fn a_note_queued_before_a_buffer_sounds_within_its_first_blocks() {
    let mut late = Vec::new();
    for (name, family, variant) in FAMILIES {
        let (mixers, _told) = mixers();
        let delay = mixers.lock().unwrap().delay_frames();
        start(&mixers, family, variant);
        // The sound plays, silent: several buffers with no note.
        for _ in 0..4 {
            assert!(buffer(&mixers, BUFFER).iter().all(|&sample| sample == 0), "{name}: silent with no note");
        }
        midi(&mixers, 0x90, test_key(family), 127);
        let sounded = buffer(&mixers, BUFFER);
        let first = sounded.iter().position(|&sample| sample != 0).map(|first| first.saturating_sub(delay));
        assert!(sounded[..delay].iter().all(|&sample| sample == 0), "{name}: nothing of the note is out before the limiter's delay");
        println!("local sound, {name}: the note's first sample is sample {first:?} of the buffer it was queued before, {delay} frames later at the device");
        assert!(first.is_some_and(|first| first < 2 * LOCAL_BLOCK_SAMPLES), "{name}: the first sample of the note is at {first:?} of the buffer");
        if first.is_some_and(|first| first >= LOCAL_BLOCK_SAMPLES) {
            late.push(name);
        }
    }
    // Every family sounds within the first block: synth106 takes a struck
    // key at its next tick since the engine's commit 69fe8abc (its first
    // sample is now 57), where before it waited for its frame's turn and
    // began at sample 128.
    assert_eq!(late, [] as [&str; 0], "the families whose first sample is in the second block");
}

/// RULE-60, RULE-62 (REQ-6535): while a local sound plays the output
/// device is kept running, heard or not, and the view's speaker mark
/// follows what is heard; a stop releases every note and the device may
/// stop again.
#[test]
fn a_local_sound_keeps_the_device_running_and_shows_only_when_heard() {
    let (mixers, _told) = mixers();
    start(&mixers, 14, 0);
    buffer(&mixers, BUFFER);
    {
        let mixers = mixers.lock().unwrap();
        assert!(mixers.device_wanted(), "the device runs, so a note never waits for it to start");
        assert!(mixers.sounding().is_empty(), "nothing is heard yet: no speaker mark");
    }
    midi(&mixers, 0x90, 60, 100);
    buffer(&mixers, BUFFER);
    assert_eq!(mixers.lock().unwrap().sounding().into_iter().collect::<Vec<_>>(), [VIEW]);
    apply(&mixers, VIEW, Audio::Stop { channel: VOICE, fade_ms: 5 });
    // The ramp out, then silence: the voice has ended.
    for _ in 0..4 {
        buffer(&mixers, BUFFER);
    }
    assert!(buffer(&mixers, BUFFER).iter().all(|&sample| sample == 0));
    let mixers = mixers.lock().unwrap();
    assert!(!mixers.device_wanted(), "stopped: the device may stop");
    assert!(mixers.sounding().is_empty());
}

/// RULE-32, RULE-33 item 3, RULE-65 (REQ-6535, DEC-6573): what a view's
/// watch list reads is reported once half a tick of frames was rendered,
/// so that a device buffer of 10 milliseconds is reported at its end, in the
/// list's order: the audio channel's level, and the local sound's
/// envelope stage, envelope level and voice count; nothing is reported
/// with no list, and nothing is metered for an audio channel no slot
/// watches.
#[test]
fn a_watch_list_is_metered_each_half_tick_and_only_what_it_names() {
    let (mixers, told) = mixers();
    start(&mixers, 14, 0);
    buffer(&mixers, 2 * BUFFER);
    assert_eq!(metered(&told), [] as [Vec<u8>; 0], "no list is in force: no report");
    let watch = vec![
        WatchSlot { channel: VOICE, kind: 1, part: 0 },
        WatchSlot { channel: VOICE, kind: 2, part: 0 },
        WatchSlot { channel: VOICE, kind: 3, part: 0 },
        WatchSlot { channel: VOICE, kind: 4, part: 0 },
        WatchSlot { channel: 1, kind: 4, part: 0 },
    ];
    apply(&mixers, VIEW, Audio::Watch(watch));
    {
        let mixers = mixers.lock().unwrap();
        let mixer = &mixers.channels.get(&VIEW).unwrap().mixer;
        assert!(mixer.is_metered(0), "the watched audio channel's peak is kept");
        assert!((1..4).all(|voice| !mixer.is_metered(voice)), "an unwatched channel costs no meter (RULE-32)");
    }
    // 400 frames are half a tick at 48,000: one report.
    buffer(&mixers, 200);
    assert_eq!(metered(&told), [] as [Vec<u8>; 0], "less than half a tick of frames");
    buffer(&mixers, 200);
    assert_eq!(metered(&told), [vec![0, 0, 0, 0, 0]], "nothing sounds: zeros, in the list's order");
    midi(&mixers, 0x90, 60, 127);
    // A device buffer of 10 milliseconds is reported at its own end.
    buffer(&mixers, BUFFER);
    let reports = metered(&told);
    let [report] = reports.as_slice() else { panic!("{reports:?}") };
    assert!(report[0] > 0, "the level of the buffer in which the note began: {report:?}");
    assert!((1..=3).contains(&report[1]), "attack, decay or sustain: {report:?}");
    assert!(report[2] > 0 && report[3] == 1, "the envelope's level, and one voice: {report:?}");
    assert_eq!(report[4], 0, "no local sound on audio channel 1");
    // The list ends: nothing more is reported.
    apply(&mixers, VIEW, Audio::Watch(Vec::new()));
    buffer(&mixers, 1_600);
    assert_eq!(metered(&told), [] as [Vec<u8>; 0]);
    assert!(!mixers.lock().unwrap().channels.get(&VIEW).unwrap().mixer.is_metered(0));
}

/// RULE-33 item 3 (REQ-6535): when the output device stops, one report of
/// zeros goes for each view with a list, and then none.
#[test]
fn a_stopped_device_reports_zeros_once() {
    let (mixers, told) = mixers();
    apply(&mixers, VIEW, Audio::Watch(vec![WatchSlot { channel: VOICE, kind: 1, part: 0 }, WatchSlot { channel: 2, kind: 1, part: 0 }]));
    mixers.lock().unwrap().report_silence();
    assert_eq!(metered(&told), [vec![0, 0]]);
    assert_eq!(metered(&told), [] as [Vec<u8>; 0]);
}

/// RULE-62 (REQ-6535): the queue holds `LOCAL_MIDI_QUEUE` messages; one
/// arriving at a full queue is dropped and counted, and the rest are
/// applied in arrival order before the next block.
#[test]
fn a_full_queue_drops_and_counts() {
    let (mixers, _told) = mixers();
    start(&mixers, 14, 0);
    // Note on and note off of one key, in turn: the queue ends on a note
    // off, so in arrival order nothing is left sounding.
    // script-api.md section 3.5.9: the view is told of the first message
    // a full queue drops, once, until the queue goes with a block.
    let mut refusals = Vec::new();
    for index in 0..LOCAL_MIDI_QUEUE + 3 {
        let status = if index % 2 == 0 { 0x90 } else { 0x80 };
        refusals.extend(apply(&mixers, VIEW, Audio::LocalMidi { channel: VOICE, status, data1: 60, data2: 100 }));
    }
    assert_eq!(refusals, vec![(VOICE, protocol::script::Refusal::Queue)]);
    assert_eq!(mixers.lock().unwrap().channels.get(&VIEW).unwrap().locals.voices[0].as_ref().unwrap().dropped, 3);
    buffer(&mixers, BUFFER);
    for _ in 0..200 {
        buffer(&mixers, BUFFER);
    }
    assert!(buffer(&mixers, BUFFER).iter().all(|&sample| sample == 0), "the last message kept was a note off");
}

/// RULE-62 (REQ-6535): a view whose local sounds take longer to render
/// than the buffers they fill, for `LOCAL_OVERRUN_BUFFERS` buffers
/// running, is stopped; one buffer in time starts the count again, and a
/// view with no local sound is never counted.
#[test]
fn local_sounds_that_overrun_their_time_are_stopped() {
    let mut none = Locals::default();
    assert!((0..100).all(|_| !none.overran(20_000, 10_000)), "no local sound: nothing to stop");
    let (mixers, told) = mixers();
    start(&mixers, 14, 0);
    midi(&mixers, 0x90, 60, 100);
    buffer(&mixers, BUFFER);
    {
        let mut mixers = mixers.lock().unwrap();
        let locals = &mut mixers.channels.get_mut(&VIEW).unwrap().locals;
        for _ in 1..LOCAL_OVERRUN_BUFFERS {
            assert!(!locals.overran(10_001, 10_000));
        }
        assert!(!locals.overran(10_000, 10_000), "a buffer rendered in its time");
        for _ in 1..LOCAL_OVERRUN_BUFFERS {
            assert!(!locals.overran(10_001, 10_000), "the count began again");
        }
        assert!(locals.overran(10_001, 10_000), "the eighth buffer running");
    }
    assert!(told.try_iter().all(|told| !matches!(told, Told::Overrun { .. })), "rendered in time here: no overrun was told");
}

/// RULE-62 (REQ-6535): the measured cost of rendering one device buffer
/// of 480 frames with eight notes held, for each family, printed with the
/// time the buffer fills: the figure the requirement records with its
/// date. It fails only where a family cannot render a buffer in the time
/// it fills, in a build with optimisation.
#[test]
fn the_cost_of_a_buffer_of_eight_held_notes_is_measured() {
    const BUFFERS: u32 = 200;
    let fills_us = u128::try_from(BUFFER).unwrap() * 1_000_000 / u128::from(RATE);
    for (name, family, variant) in FAMILIES {
        let (mixers, _told) = mixers();
        start(&mixers, family, variant);
        for key in [48, 52, 55, 60, 64, 67, 72, 76] {
            midi(&mixers, 0x90, key, 100);
        }
        buffer(&mixers, BUFFER);
        let mut worst = 0;
        let started = std::time::Instant::now();
        for _ in 0..BUFFERS {
            let one = std::time::Instant::now();
            buffer(&mixers, BUFFER);
            worst = worst.max(one.elapsed().as_micros());
        }
        let mean = started.elapsed().as_micros() / u128::from(BUFFERS);
        println!("local sound cost, {name}: mean {mean} us, worst {worst} us, for a buffer of {BUFFER} frames that fills {fills_us} us");
        if !cfg!(debug_assertions) {
            assert!(mean < fills_us, "{name} renders a buffer in {mean} us, more than the {fills_us} us it fills");
        }
    }
}

/// RULE-97 item 2 (REQ-6535): when the device's buffer changes from 480
/// frames to 256 and back while a note sounds, the note's samples are
/// unbroken: the scripted device's buffers of each size, laid end to end,
/// are sample for sample what one device of a single size gives, since the
/// mixers and every voice in them are kept across the change.
#[test]
fn a_notes_samples_are_unbroken_across_a_change_of_buffer() {
    const SMALL: usize = 256;
    let played = |sizes: &[usize]| {
        let (mixers, _told) = mixers();
        start(&mixers, FAMILIES[1].1, FAMILIES[1].2);
        midi(&mixers, 0x90, 60, 100);
        sizes.iter().flat_map(|&frames| buffer(&mixers, frames)).collect::<Vec<i16>>()
    };
    // 480, 480, then nine of 256 after the change to the small buffer, then
    // 480 again after the fallback: 3,744 frames.
    let mut changing = vec![BUFFER, BUFFER];
    changing.extend([SMALL; 9]);
    changing.push(BUFFER);
    let total: usize = changing.iter().sum();
    // The same frames in buffers of one size, a quarter of a block, which
    // neither 480 nor 256 is.
    let steady_frames = LOCAL_BLOCK_SAMPLES / 4;
    let steady = vec![steady_frames; total / steady_frames];
    assert_eq!(total % steady_frames, 0);
    let (changed, unchanged) = (played(&changing), played(&steady));
    assert!(changed.iter().any(|&sample| sample != 0), "the note sounds");
    assert_eq!(changed, unchanged, "not a sample lost, repeated or moved across the changes");
}

/// An instrument process on a thread that answers each block `delay` after
/// its request, as a loaded machine's might: the sound helper's ends of its
/// two pipes, the requests' and the replies'.
fn slow_instruments(delay: Duration) -> (PipeWriter, PipeReader) {
    let (requests_read, requests) = std::io::pipe().unwrap();
    let (replies, mut replies_written) = std::io::pipe().unwrap();
    std::thread::spawn(move || {
        let mut requests_read = std::io::BufReader::new(requests_read);
        let mut held = instruments::Instruments::default();
        while let Ok(Some(request)) = read_to_instruments(&mut requests_read) {
            let answer = match request {
                ToInstruments::Start(start) => {
                    let local = start.local;
                    FromInstruments::Started { local, made: held.start(start) }
                }
                ToInstruments::Render(render) => {
                    std::thread::sleep(delay);
                    FromInstruments::Block(held.render(&render))
                }
                ToInstruments::End { local } => {
                    held.end(local);
                    continue;
                }
                ToInstruments::SystemExclusive { local, bytes } => {
                    let _ = held.system_exclusive(local, &bytes);
                    continue;
                }
            };
            if write_from_instruments(&mut replies_written, &answer).is_err() || replies_written.flush().is_err() {
                return;
            }
        }
    });
    (requests, replies)
}

/// RULE-62 (REQ-6535), DEC-7681: a view whose local sounds take longer to
/// render than the buffers they fill, for `LOCAL_OVERRUN_BUFFERS` buffers
/// running, is stopped and told once where a device waits for each buffer
/// (`Deadlines::SHIPPED`), and never where none does
/// (`Deadlines::PATIENT`: the script runner's file, and these tests on a
/// loaded machine), whose note sounds on however slowly it is rendered.
/// Fails on the code before DEC-7681, which stopped the patient link's
/// note too, so that `a_notes_samples_are_unbroken_across_a_change_of_buffer`
/// failed under load.
#[test]
fn only_a_waiting_device_stops_local_sounds_that_overrun() {
    // A buffer of one block, so that every buffer waits for one, and each
    // block twice that buffer's time in coming: within the shipped
    // deadline of a usual device buffer, so no block is missed.
    let frames = LOCAL_BLOCK_SAMPLES;
    let fills = Duration::from_micros(u64::try_from(frames).unwrap() * 1_000_000 / u64::from(RATE));
    let delay = 2 * fills;
    assert!(delay < Deadlines::SHIPPED.block);
    let overrun_buffers = usize::try_from(LOCAL_OVERRUN_BUFFERS).unwrap();
    let buffers = 4 * overrun_buffers;
    let played = |deadlines: Deadlines| {
        let (mut mixers, told) = unlinked();
        let (requests, replies) = slow_instruments(delay);
        mixers.attach(VIEW, Link::new(requests, replies, deadlines));
        let mixers = Mutex::new(mixers);
        start(&mixers, FAMILIES[1].1, FAMILIES[1].2);
        midi(&mixers, 0x90, 60, 100);
        let played: Vec<Vec<i16>> = (0..buffers).map(|_| buffer(&mixers, frames)).collect();
        let overruns: Vec<Told> = told.try_iter().filter(|told| matches!(told, Told::Overrun { .. })).collect();
        (played, overruns)
    };
    let (shipped, overruns) = played(Deadlines::SHIPPED);
    assert_eq!(overruns, [Told::Overrun { channel: VIEW }], "a device waits: the view is stopped and told once");
    assert!(shipped.last().unwrap().iter().all(|&sample| sample == 0), "a device waits: the stopped note is silent");
    let (patient, overruns) = played(Deadlines::PATIENT);
    assert_eq!(overruns, [] as [Told; 0], "no device waits: nothing is stopped");
    assert!(patient.iter().rev().take(overrun_buffers).all(|samples| samples.iter().any(|&sample| sample != 0)), "no device waits: the note sounds on");
}

/// DEC-7605 (TODO-7590): the sound helper renders no instrument itself. A
/// local sound with no instrument process to render it is refused, as one
/// of a family with no instrument is: it never opens, and nothing sounds,
/// while the helper's other sounds play on. Fails on the code before
/// DEC-7605, whose helper made and rendered the instrument in-process.
#[test]
fn a_local_sound_without_its_instrument_process_is_refused() {
    let (mixers, _told) = unlinked();
    let mixers = Mutex::new(mixers);
    let (_, family, variant) = FAMILIES[0];
    let refused = LocalStart { sound: SOUND, family, variant, option: 0, split: 0, gain: 100, fade_ms: 5, duck_percent: 100, setup: Vec::new() };
    assert_eq!(apply(&mixers, VIEW, Audio::Local { channel: VOICE, start: refused }), Some((VOICE, protocol::script::Refusal::Start)), "the view is told");
    midi(&mixers, 0x90, 60, 127);
    for _ in 0..4 {
        assert!(buffer(&mixers, BUFFER).iter().all(|&sample| sample == 0), "no instrument here renders the note");
    }
    let mixers = mixers.lock().unwrap();
    assert_eq!(mixers.locals_open(), 0, "the local sound was refused");
    assert_eq!(mixers.views_with_locals(), Vec::<u32>::new(), "no view holds a local sound");
}

/// DEC-7605: an instrument process that ends (or breaks a bound, or stops
/// answering) fails the link for good. The view's local sounds are
/// stopped and it is told once, as for an overrun (RULE-62); no request
/// is written again, and every later buffer is silence at once.
#[test]
fn a_lost_instrument_process_stops_the_views_local_sounds_once() {
    let (requests_read, requests) = std::io::pipe().unwrap();
    let (replies, mut replies_written) = std::io::pipe().unwrap();
    // An instrument process that makes the instrument, then ends at the
    // first block asked of it.
    let instruments = std::thread::spawn(move || {
        let mut requests_read = std::io::BufReader::new(requests_read);
        while let Ok(Some(request)) = read_to_instruments(&mut requests_read) {
            match request {
                ToInstruments::Start(start) => {
                    write_from_instruments(&mut replies_written, &FromInstruments::Started { local: start.local, made: true }).unwrap();
                    replies_written.flush().unwrap();
                }
                ToInstruments::Render(_) => return,
                ToInstruments::End { .. } | ToInstruments::SystemExclusive { .. } => {}
            }
        }
    });
    let (mut mixers, told) = unlinked();
    mixers.attach(VIEW, Link::new(requests, replies, Deadlines::PATIENT));
    let mixers = Mutex::new(mixers);
    start(&mixers, FAMILIES[0].1, FAMILIES[0].2);
    assert_eq!(mixers.lock().unwrap().locals_open(), 1, "the instrument was made");
    midi(&mixers, 0x90, 60, 127);
    let started = std::time::Instant::now();
    for _ in 0..8 {
        assert!(buffer(&mixers, BUFFER).iter().all(|&sample| sample == 0));
    }
    instruments.join().unwrap();
    assert!(started.elapsed() < Deadlines::PATIENT.block, "no buffer waited for a block from a process that is gone");
    let overruns: Vec<Told> = told.try_iter().filter(|told| matches!(told, Told::Overrun { .. })).collect();
    assert_eq!(overruns, [Told::Overrun { channel: VIEW }], "the view is told once");
    let mixers = mixers.lock().unwrap();
    assert_eq!(mixers.locals_open(), 0, "its local sound ended");
}

/// What a scripted instrument process saw of one render request: its tap
/// mask, and the newest tap sample of each channel it carried.
type Seen = (u8, [Option<i16>; TAP_CHANNELS]);

/// An instrument process that makes every start and answers every block
/// with silence and the masks `masks`, telling `seen` what each render
/// request carried: the sound helper's ends of its two pipes.
fn scripted_effect(masks: ChannelMasks, seen: SyncSender<Seen>) -> (PipeWriter, PipeReader) {
    let (requests_read, requests) = std::io::pipe().unwrap();
    let (replies, mut replies_written) = std::io::pipe().unwrap();
    std::thread::spawn(move || {
        let mut requests_read = std::io::BufReader::new(requests_read);
        while let Ok(Some(request)) = read_to_instruments(&mut requests_read) {
            let answer = match request {
                ToInstruments::Start(start) => FromInstruments::Started { local: start.local, made: true },
                ToInstruments::Render(render) => {
                    let newest = core::array::from_fn(|channel| render.taps.channel(channel, render.samples).last().copied());
                    let _ = seen.try_send((render.taps.mask, newest));
                    let mut block = Block::silent(render.sequence, render.samples);
                    block.masks = masks;
                    FromInstruments::Block(block)
                }
                ToInstruments::End { .. } | ToInstruments::SystemExclusive { .. } => continue,
            };
            if write_from_instruments(&mut replies_written, &answer).is_err() || replies_written.flush().is_err() {
                return;
            }
        }
    });
    (requests, replies)
}

/// Plays a steady level on audio channel 0 and, on channel 2, an effect
/// whose every block asks for the taps of channels 0, 1 and 3 and takes
/// `take`, with mixers at `rate_hz`: what each request carried, and the
/// last buffer heard.
fn play_under_an_effect(rate_hz: u32, take: u8) -> (Vec<Seen>, Vec<i16>) {
    /// The steady level of channel 0, and how long its sound lasts.
    const LEVEL: i16 = 8_000;
    const SOURCE_SAMPLES: u32 = 48_000;
    /// The effect's audio channel, and the channels it asks for: one
    /// below it, and the highest, above it.
    const EFFECT_VOICE: u8 = 2;
    const READS: u8 = 0b1011;
    let (seen_sender, seen) = sync_channel(1_024);
    let (tell, _told) = sync_channel(TOLD_QUEUE);
    let mut mixers = Mixers::new(rate_hz);
    mixers.tell(tell);
    let (requests, replies) = scripted_effect(ChannelMasks { reads: READS, take }, seen_sender);
    mixers.attach(VIEW, Link::new(requests, replies, Deadlines::PATIENT));
    let mixers = Mutex::new(mixers);
    let source = Sound { handle: 2, generation: 1 };
    apply(&mixers, VIEW, Audio::Define { sound: source, rate_hz: RATE, samples: SOURCE_SAMPLES });
    apply(&mixers, VIEW, Audio::Samples { sound: source, first: 0, pcm: vec![LEVEL; usize::try_from(SOURCE_SAMPLES).unwrap()] });
    apply(&mixers, VIEW, Audio::Start { channel: 0, sound: source, gain: 100, fade_ms: 5, looped: true, duck_percent: 100, after_current: false });
    let start = LocalStart { sound: SOUND, family: TAPE_ECHO, variant: 0, option: 0, split: 0, gain: 100, fade_ms: 5, duck_percent: 100, setup: Vec::new() };
    apply(&mixers, VIEW, Audio::Local { channel: EFFECT_VOICE, start });
    let mut last = Vec::new();
    for _ in 0..8 {
        last = buffer(&mixers, BUFFER);
    }
    (seen.try_iter().collect(), last)
}

/// TODO-7796 step 3 (effects.md section 2, the engine's DEC-7022 item 1):
/// an effect's first request carries no taps; every later one carries
/// exactly the channels its last block asked for that lie below its own
/// (channel 0 with its level, channel 1 silent), never its own or a higher
/// one; and the channels it takes are left out of the mix, so that with
/// its own block silent the steady source on channel 0 is no longer
/// heard, and heard again when it takes nothing. Fails on the code before
/// it, which carried no taps and took nothing.
#[test]
fn an_effect_is_given_the_taps_below_it_that_it_asked_for_and_takes_what_it_says() {
    let (seen, kept) = play_under_an_effect(RATE, 0);
    assert_eq!(seen.first(), Some(&(0, [None; TAP_CHANNELS])), "the first block carries no taps");
    assert!(seen.len() > 1, "{seen:?}");
    for &(mask, newest) in &seen[1..] {
        assert_eq!(mask, 0b0011, "channels 0 and 1, below the effect's 2; never 3");
        assert!(newest[0].is_some_and(|sample| sample > 0), "channel 0's level: {newest:?}");
        assert_eq!(newest[1], Some(0), "channel 1 is silent");
        assert_eq!(newest[2], None, "the effect's own channel is not carried");
    }
    assert!(kept.iter().any(|&sample| sample > 0), "taking nothing, the source is heard");
    let (_, taken) = play_under_an_effect(RATE, 0b0001);
    assert!(taken.iter().all(|&sample| sample == 0), "channel 0 taken by a silent effect is not heard");
}

/// The engine's DEC-7022 item 5: an effect's taps are at the pulled rate,
/// so the sound helper mixes at that rate whatever the device's and
/// resamples after the mix. At 44.1 kHz an effect is given the taps below
/// it that it asked for, and what it takes is left out of the mix. Fails
/// on the code before it, which mixed at the device's rate and there
/// carried no taps and took nothing.
#[test]
fn at_another_device_rate_an_effect_is_given_its_taps_and_takes_what_it_says() {
    /// A device rate other than the pulled rate.
    const OTHER_RATE: u32 = 44_100;
    let (seen, kept) = play_under_an_effect(OTHER_RATE, 0);
    assert!(seen.len() > 1, "{seen:?}");
    for &(mask, newest) in &seen[1..] {
        assert_eq!(mask, 0b0011, "channels 0 and 1, below the effect's 2; never 3");
        assert!(newest[0].is_some_and(|sample| sample > 0), "channel 0's level: {newest:?}");
    }
    assert!(kept.iter().any(|&sample| sample > 0), "taking nothing, the source is heard");
    let (_, taken) = play_under_an_effect(OTHER_RATE, 0b0001);
    assert!(taken.iter().all(|&sample| sample == 0), "channel 0 taken by a silent effect is not heard");
}

/// The device rates the effect tests play at: the pulled rate, the rate
/// of many Macs' outputs, and a high one.
const DEVICE_RATES: [u32; 3] = [48_000, 44_100, 96_000];

/// Mixers at a device of `rate_hz` whose local sounds the instruments
/// render on a thread, as [`mixers`] makes them.
fn mixers_at(rate_hz: u32) -> Mutex<Mixers> {
    let (tell, _told) = sync_channel(TOLD_QUEUE);
    let mut mixers = Mixers::new(rate_hz);
    mixers.tell(tell);
    let (requests, replies) = instruments::in_thread().unwrap();
    mixers.attach(VIEW, Link::new(requests, replies, Deadlines::PATIENT));
    Mutex::new(mixers)
}

/// Plays `source`, a sound at the pulled rate, looped on audio channel 0
/// and, on channel 1, the engine's tape echo taking channel 0 as an
/// insert with the mix at its middle, where the dry share is whole, and
/// its input from channel 0 open (127) or shut (0) by `input`; at a
/// device of `rate_hz` that asks for its frames in pieces of the sizes
/// `pulls`, in turn, until `frames` frames are heard. What is heard.
fn through_a_tape_echo(rate_hz: u32, input: u8, source: &[i16], pulls: &[usize], frames: usize) -> Vec<i16> {
    /// The effect's channel.
    const EFFECT_VOICE: u8 = 1;
    /// Controllers of effects.md section 3: input from channel 0, the take
    /// mask, the mix; and the mix's middle.
    const INPUT_FROM_0: u8 = 20;
    const TAKE: u8 = 24;
    const MIX: u8 = 25;
    const MIDDLE: u8 = 64;
    let mixers = mixers_at(rate_hz);
    let sound = Sound { handle: 2, generation: 1 };
    apply(&mixers, VIEW, Audio::Define { sound, rate_hz: RATE, samples: u32::try_from(source.len()).unwrap() });
    apply(&mixers, VIEW, Audio::Samples { sound, first: 0, pcm: source.to_vec() });
    apply(&mixers, VIEW, Audio::Start { channel: 0, sound, gain: 100, fade_ms: 5, looped: true, duck_percent: 100, after_current: false });
    let setup = vec![0, 0xB0, INPUT_FROM_0, input, 0, 0xB0, TAKE, 1, 0, 0xB0, MIX, MIDDLE];
    let start = LocalStart { sound: SOUND, family: TAPE_ECHO, variant: 0, option: 0, split: 0, gain: 100, fade_ms: 5, duck_percent: 100, setup };
    apply(&mixers, VIEW, Audio::Local { channel: EFFECT_VOICE, start });
    assert_eq!(mixers.lock().unwrap().locals_open(), 1, "the tape echo was made");
    let mut heard = Vec::with_capacity(frames);
    for &pull in pulls.iter().cycle() {
        if heard.len() >= frames {
            break;
        }
        heard.extend(buffer(&mixers, pull.min(frames.saturating_sub(heard.len()))));
    }
    heard
}

/// TODO-7796, end to end through the instrument process's real work, at
/// every device rate: a tape echo on channel 1, taking channel 0 as an
/// insert with the mix at its middle, makes the steady source on channel
/// 0 heard through it when its input from channel 0 is open, and leaves it
/// unheard when that input is shut, since the take still leaves channel
/// 0's direct sound out. Fails on the code before it at 44.1 kHz and
/// 96 kHz, where the mixers ran at the device's rate, no effect was fed or
/// took anything, and the source was heard dry with the input shut.
#[test]
fn a_tape_echo_plays_the_channel_below_it_at_every_device_rate() {
    /// The source's steady level and length.
    const LEVEL: i16 = 8_000;
    const SOURCE_SAMPLES: usize = 48_000;
    let steady = vec![LEVEL; SOURCE_SAMPLES];
    for rate_hz in DEVICE_RATES {
        let peak = |input: u8| {
            let heard = through_a_tape_echo(rate_hz, input, &steady, &[BUFFER], 8 * BUFFER);
            heard[7 * BUFFER..].iter().map(|sample| sample.unsigned_abs()).max().unwrap()
        };
        let through = peak(127);
        let shut = peak(0);
        println!("at {rate_hz} Hz, channel 0's steady level {LEVEL}: through the tape echo, peak {through}; with its input shut, peak {shut}");
        assert!(through > 1_000, "at {rate_hz} Hz, heard through the effect: {through}");
        assert_eq!(shut, 0, "at {rate_hz} Hz, taken and not heard by the effect, the source is silent");
    }
}

/// The engine's TODO-7816 for the browser (effects.md section 8 item 3):
/// the sound helper renders in fixed blocks of 128 samples at the pulled
/// rate whatever the device asks for, so a tape echo over a source that
/// changes with every sample sounds the same, sample for sample, when the
/// device asks for its frames 480 at a time and when it asks in pieces
/// of 1 to 1,000 frames. Fails on the code before it, which pulled each
/// block cut to the device's buffer.
#[test]
fn an_effect_sounds_the_same_however_the_device_cuts_its_pulls() {
    /// The pieces the device asks for, in turn.
    const CUTS: [usize; 7] = [1, 37, 127, 128, 129, 300, 1_000];
    /// A sawtooth of this many samples a period, over a second.
    const PERIOD: usize = 120;
    const STEP: i16 = 100;
    const SOURCE_SAMPLES: usize = 48_000;
    /// Half a second heard.
    const FRAMES: usize = 24_000;
    let saw: Vec<i16> = (0..SOURCE_SAMPLES).map(|index| (i16::try_from(index % PERIOD).unwrap() - 60) * STEP).collect();
    for rate_hz in DEVICE_RATES {
        let whole = through_a_tape_echo(rate_hz, 127, &saw, &[BUFFER], FRAMES);
        let cut = through_a_tape_echo(rate_hz, 127, &saw, &CUTS, FRAMES);
        assert!(whole.iter().any(|&sample| sample != 0), "at {rate_hz} Hz the source is heard");
        let differs = whole.iter().zip(&cut).position(|(one, other)| one != other);
        assert_eq!(differs, None, "at {rate_hz} Hz, the first sample that differs with the device's pulls cut otherwise");
    }
}

/// One device buffer of `frames` mono frames as the mixers render it,
/// and whether the timed test's mark of a note's first sample is to be
/// written with it (RULE-66), which the device's `render` would take
/// and write.
#[cfg(feature = "timed-test")]
fn buffer_and_mark(mixers: &Mutex<Mixers>, frames: usize) -> (Vec<i32>, bool) {
    let mut data = vec![0_i32; frames];
    let mut mixers = mixers.lock().unwrap();
    mixers.render(&mut data);
    (data, mixers.take_note_handed())
}

/// RULE-66 (REQ-6535 item 7): the timed test marks a note's first sample
/// as the device buffer that holds it is handed over, not earlier. The
/// sound helper renders blocks of 128 samples ahead of the device and the
/// limiter delays what it passes, so the block that holds the note's
/// first sample may be rendered one or more buffers before that sample
/// goes out; for buffers of several sizes, after several numbers of
/// buffers before the note, the mark comes with the first buffer that is
/// not silence. Fails on the code before it, which marked the buffer in
/// which the instrument's block was rendered.
#[cfg(feature = "timed-test")]
#[test]
fn the_timed_tests_mark_comes_with_the_buffer_that_hands_the_notes_first_sample() {
    /// Device buffers, in frames at 48 kHz, none a multiple of a block.
    const PIECES: [usize; 3] = [64, 100, 200];
    /// Buffers rendered before the note, so that what a block leaves over
    /// differs.
    const BEFORE: [usize; 4] = [1, 2, 3, 5];
    /// Buffers looked at after the note.
    const AFTER: usize = 64;
    for frames in PIECES {
        for before in BEFORE {
            let (mixers, _told) = mixers();
            start(&mixers, FAMILIES[0].1, FAMILIES[0].2);
            for _ in 0..before {
                buffer_and_mark(&mixers, frames);
            }
            midi(&mixers, 0x90, test_key(FAMILIES[0].1), 127);
            let (mut marked, mut sounded) = (None, None);
            for index in 0..AFTER {
                let (data, mark) = buffer_and_mark(&mixers, frames);
                if marked.is_none() && mark {
                    marked = Some(index);
                }
                if sounded.is_none() && data.iter().any(|&sample| sample != 0) {
                    sounded = Some(index);
                }
            }
            assert!(sounded.is_some(), "{frames} frames, {before} before: the note is heard");
            assert_eq!(marked, sounded, "{frames} frames, {before} before: the buffer marked, and the first not silent");
        }
    }
}

/// What one scripted instrument process heard of a render request: the
/// MIDI messages it carried and every tap sample.
type Heard = (Vec<[u8; 3]>, Vec<i16>);

/// An instrument process that makes every start and answers every block
/// with silence and an effect's masks asking for channel 0's taps, telling
/// `heard` the MIDI messages and the tap samples of every render request:
/// the sound helper's ends of its two pipes.
fn listening_instruments(heard: SyncSender<Heard>) -> (PipeWriter, PipeReader) {
    let (requests_read, requests) = std::io::pipe().unwrap();
    let (replies, mut replies_written) = std::io::pipe().unwrap();
    std::thread::spawn(move || {
        let mut requests_read = std::io::BufReader::new(requests_read);
        while let Ok(Some(request)) = read_to_instruments(&mut requests_read) {
            let answer = match request {
                ToInstruments::Start(start) => FromInstruments::Started { local: start.local, made: true },
                ToInstruments::Render(render) => {
                    let taps = (0..TAP_CHANNELS).flat_map(|channel| render.taps.channel(channel, render.samples).to_vec()).collect();
                    let _ = heard.try_send((render.midi.clone(), taps));
                    let mut block = Block::silent(render.sequence, render.samples);
                    block.masks = ChannelMasks { reads: 0b0001, take: 0 };
                    FromInstruments::Block(block)
                }
                ToInstruments::End { .. } | ToInstruments::SystemExclusive { .. } => continue,
            };
            if write_from_instruments(&mut replies_written, &answer).is_err() || replies_written.flush().is_err() {
                return;
            }
        }
    });
    (requests, replies)
}

/// DEC-7773 item 2: two channels' views have two instrument processes, and
/// neither channel's sound reaches the other's. Each view plays a steady
/// level of its own sign on audio channel 0, under a tape echo on channel
/// 1 that asks for channel 0's taps, and sends its echo a note of its own;
/// each instrument process hears its own view's note and level and nothing
/// of the other's. With one instrument process for every view, as before,
/// one process heard both.
#[test]
fn two_channels_views_have_their_own_instrument_processes_and_hear_nothing_of_each_other() {
    /// The second channel's view, beside [`VIEW`].
    const OTHER_VIEW: u32 = VIEW + 1;
    const LEVEL: i16 = 8_000;
    const SOURCE_SAMPLES: u32 = 48_000;
    const EFFECT_VOICE: u8 = 1;
    let (tell, _told) = sync_channel(TOLD_QUEUE);
    let mut mixers = Mixers::new(RATE);
    mixers.tell(tell);
    let (heard_by_one, one_heard) = sync_channel(1_024);
    let (heard_by_other, other_heard) = sync_channel(1_024);
    let (requests, replies) = listening_instruments(heard_by_one);
    mixers.attach(VIEW, Link::new(requests, replies, Deadlines::PATIENT));
    let (requests, replies) = listening_instruments(heard_by_other);
    mixers.attach(OTHER_VIEW, Link::new(requests, replies, Deadlines::PATIENT));
    let mixers = Mutex::new(mixers);
    // The first view's level is positive and its note 60; the other's
    // negative and 72.
    for (view, level, note) in [(VIEW, LEVEL, 60), (OTHER_VIEW, -LEVEL, 72)] {
        let source = Sound { handle: 2, generation: 1 };
        apply(&mixers, view, Audio::Define { sound: source, rate_hz: RATE, samples: SOURCE_SAMPLES });
        apply(&mixers, view, Audio::Samples { sound: source, first: 0, pcm: vec![level; usize::try_from(SOURCE_SAMPLES).unwrap()] });
        apply(&mixers, view, Audio::Start { channel: 0, sound: source, gain: 100, fade_ms: 5, looped: true, duck_percent: 100, after_current: false });
        let start =
            LocalStart { sound: SOUND, family: TAPE_ECHO, variant: 0, option: 0, split: 0, gain: 100, fade_ms: 5, duck_percent: 100, setup: Vec::new() };
        apply(&mixers, view, Audio::Local { channel: EFFECT_VOICE, start });
        apply(&mixers, view, Audio::LocalMidi { channel: EFFECT_VOICE, status: 0x90, data1: note, data2: 100 });
    }
    for _ in 0..8 {
        buffer(&mixers, BUFFER);
    }
    let gather = |heard: &Receiver<Heard>| {
        let (mut notes, mut taps) = (Vec::new(), Vec::new());
        for (midi, samples) in heard.try_iter() {
            notes.extend(midi.iter().map(|message| message[1]));
            taps.extend(samples);
        }
        (notes, taps)
    };
    let (one_notes, one_taps) = gather(&one_heard);
    let (other_notes, other_taps) = gather(&other_heard);
    assert_eq!(one_notes, [60], "the first channel's process hears its own note alone");
    assert_eq!(other_notes, [72], "the other channel's process hears its own note alone");
    assert!(one_taps.iter().any(|&sample| sample > 0), "the first channel's process hears its own level");
    assert!(one_taps.iter().all(|&sample| sample >= 0), "and nothing of the other channel's");
    assert!(other_taps.iter().any(|&sample| sample < 0), "the other channel's process hears its own level");
    assert!(other_taps.iter().all(|&sample| sample <= 0), "and nothing of the first channel's");
}

/// script-api.md section 3.5.5 (RULE-63's `LocalSystemExclusive`, N1 and
/// N2): a script's chip, a local sound of the synth6581 family, sounds
/// from an ASID register data message, which goes to the instrument
/// process outside a block's request.
#[test]
fn a_chip_sounds_from_a_register_data_message() {
    /// The synth6581 family's code, and the synth8580's variant.
    const SYNTH6581: u8 = 12;
    const SYNTH8580: u8 = 1;
    // ASID register data (S6581-10 to S6581-13), the bytes after its
    // 0xF0: the identifier and command; the mask of IDs 1, 4 and 5 (voice
    // 1's frequency high byte, attack and decay, sustain and release),
    // none, none, IDs 21 and 22 (the volume and voice 1's control); the
    // high bit of ID 5; the data in ID order, a sawtooth with its gate on.
    let register_data = vec![0x2D, 0x4E, 0x32, 0, 0, 0x03, 0x20, 0, 0, 0, 0x20, 0x00, 0x70, 0x0F, 0x21, 0xF7];
    let (mixers, _told) = mixers();
    start(&mixers, SYNTH6581, SYNTH8580);
    for _ in 0..4 {
        assert!(buffer(&mixers, BUFFER).iter().all(|&sample| sample == 0), "silent before its writes");
    }
    assert_eq!(apply(&mixers, VIEW, Audio::LocalSystemExclusive { channel: VOICE, bytes: register_data }), None);
    let sounded = (0..20).any(|_| buffer(&mixers, BUFFER).iter().any(|&sample| sample != 0));
    assert!(sounded, "the gated voice sounds");
}
