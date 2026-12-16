//! Tests of local sounds and metering in the sound helper, with a scripted
//! device: the test renders the buffers the output device would ask for
//! (neoteletext-common's `docs/page-rules.md` RULE-32, RULE-33, RULE-60,
//! RULE-62; REQ-6535; script-api.md section 3.5). The instruments are the
//! instrument process's work (DEC-7605) on a thread of the test's, over the
//! link the helper uses, or a scripted process whose blocks the tests can
//! read sample for sample.

use std::collections::BTreeMap;
use std::io::{PipeReader, PipeWriter, Write};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neoteletext_audio_mix::LOCAL_BLOCK_SAMPLES;
use protocol::audio::{Audio, CHANNEL_DEVICE, LocalStart, MOST_SCHEDULED_BYTES, Sound, WatchSlot};
use protocol::instruments::{
    Block, ChannelMasks, FromInstruments, Message, PlacedBytes, Render, TAP_CHANNELS, TapBlock, ToInstruments, read_to_instruments, write_from_instruments,
};
use protocol::script::Refusal;
use protocol::sound::{FromSound, RenderShare};

use super::link::{Asked, Gathered};
use super::schedule::Entry;
use super::{Deadlines, LOCAL_OVERRUN_BUFFERS, LOCAL_RENDER_SHARE_PERCENT, Link, Mixers, TOLD_QUEUE, Told, apply, render};

/// The output device's rate, the instruments' own.
const RATE: u32 = 48_000;
/// The usual device buffer: 10 milliseconds of frames (RULE-64).
const BUFFER: usize = 480;
/// The view the tests play in, and a second.
const VIEW: u32 = 7;
const OTHER_VIEW: u32 = VIEW + 1;
/// The audio channel the local sound plays on.
const VOICE: u8 = 0;
const SOUND: Sound = Sound { handle: 1, generation: 1 };
/// The tape echo's codec code, an effect (effects.md section 4).
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const tapeecho: u8 = 22;
/// A note on and a note off of middle C, the scripted instruments' key.
const NOTE_ON: u8 = 0x90;
const NOTE_OFF: u8 = 0x80;
const MIDDLE_C: u8 = 60;
/// The level a scripted device sounds at while its note is held: well
/// under the limiter's ceiling, so two summed pass unchanged.
const LEVEL: i16 = 4_000;
/// The samples of the mix in a tenth of a millisecond's `at`, times ten:
/// 4.8 (script-api.md section 3.5.3).
const SAMPLES_PER_TEN_AT: usize = 48;

/// The families that have a local sound, by codec code and variant.
const FAMILIES: [(&str, u8, u8); 11] = [
    ("synth7", 13, 0),
    ("synth106", 14, 0),
    ("synth60", 14, 1),
    ("synthd", 15, 0),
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
    #[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
    const synth808: u8 = 21;
    const SNARE: u8 = 38;
    if family == synth808 { SNARE } else { MIDDLE_C }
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

/// A start of a local sound of `family`, with no bank: the family's own
/// default patch.
fn local_start(family: u8, variant: u8) -> LocalStart {
    LocalStart { sound: SOUND, family, variant, option: 0, split: 0, gain: 100, fade_ms: 5, duck_percent: 100, setup: Vec::new() }
}

/// Starts device 0, the channel's own local sound, of `family` on
/// [`VOICE`].
fn start(mixers: &Mutex<Mixers>, family: u8, variant: u8) {
    apply(mixers, VIEW, Audio::Local { channel: VOICE, device: 0, at: 0, start: local_start(family, variant) });
}

/// A message for device 0 of [`VOICE`], at once.
fn midi(mixers: &Mutex<Mixers>, status: u8, data1: u8, data2: u8) {
    apply(mixers, VIEW, Audio::LocalMidi { channel: VOICE, device: 0, at: 0, status, data1, data2 });
}

/// One device buffer of `frames` mono frames.
fn buffer(mixers: &Mutex<Mixers>, frames: usize) -> Vec<i16> {
    let mut data = vec![0_i16; frames];
    render(mixers, &mut data, 1, &mut vec![0; frames.saturating_mul(2)]);
    data
}

/// `count` device buffers of `frames`, end to end.
fn buffers(mixers: &Mutex<Mixers>, count: usize, frames: usize) -> Vec<i16> {
    (0..count).flat_map(|_| buffer(mixers, frames)).collect()
}

/// What the helper's loop tells the trusted core since the last look: the
/// render budget's steps the queue carried, then every report waiting in
/// the mixers, taken whether or not the queue said so, since the tests
/// drive the budget's parts without a buffer that would say it.
fn reports(mixers: &mut Mixers, told: &Receiver<Told>) -> Vec<FromSound> {
    let mut reports: Vec<FromSound> = told
        .try_iter()
        .filter_map(|told| match told {
            Told::Degraded { channel, voice, device, what } => Some(FromSound::LocalRefused { channel, audio_channel: voice, device, what }),
            Told::Waiting | Told::DeviceTrouble | Told::Playing => None,
        })
        .collect();
    reports.extend(mixers.take_reports());
    reports
}

/// The metered reports of [`VIEW`] told since the last look.
fn metered(mixers: &Mutex<Mixers>, told: &Receiver<Told>) -> Vec<Vec<u8>> {
    reports(&mut mixers.lock().unwrap(), told)
        .into_iter()
        .filter_map(|report| if let FromSound::Metered { channel: VIEW, values } = report { Some(values) } else { None })
        .collect()
}

/// The stops and steps told since the last look, in order.
fn stops_and_steps(mixers: &mut Mixers, told: &Receiver<Told>) -> Vec<FromSound> {
    reports(mixers, told).into_iter().filter(|report| matches!(report, FromSound::LocalOverrun { .. } | FromSound::LocalRefused { .. })).collect()
}

/// The stops told since the last look.
fn overruns(mixers: &mut Mixers, told: &Receiver<Told>) -> Vec<FromSound> {
    reports(mixers, told).into_iter().filter(|report| matches!(report, FromSound::LocalOverrun { .. })).collect()
}

/// The shares of the thread's time told since the last look.
fn shares(mixers: &mut Mixers, told: &Receiver<Told>) -> Vec<FromSound> {
    reports(mixers, told).into_iter().filter(|report| matches!(report, FromSound::RenderShare { .. })).collect()
}

/// An instrument process on a thread that makes every start and answers
/// each block as `answer` says, after `delay(n)` for the `n`th block it is
/// asked for; it ends where `answer` gives nothing. The sound helper's
/// ends of its two pipes.
fn scripted(
    mut delay: impl FnMut(usize) -> Duration + Send + 'static,
    mut answer: impl FnMut(&Render) -> Option<Block> + Send + 'static,
) -> (PipeWriter, PipeReader) {
    let (requests_read, requests) = std::io::pipe().unwrap();
    let (replies, mut replies_written) = std::io::pipe().unwrap();
    std::thread::spawn(move || {
        let mut requests_read = std::io::BufReader::new(requests_read);
        let mut asked = 0;
        while let Ok(Some(request)) = read_to_instruments(&mut requests_read) {
            let reply = match request {
                ToInstruments::Start(start) => FromInstruments::Started { local: start.local, made: true },
                ToInstruments::Render(render) => {
                    std::thread::sleep(delay(asked));
                    asked = asked.saturating_add(1);
                    match answer(&render) {
                        Some(block) => FromInstruments::Block(block),
                        None => return,
                    }
                }
                ToInstruments::End { .. } => continue,
            };
            // In one write, as the instrument process answers.
            let mut frame = Vec::new();
            write_from_instruments(&mut frame, &reply).unwrap();
            if replies_written.write_all(&frame).is_err() {
                return;
            }
        }
    });
    (requests, replies)
}

/// A scripted device that sounds [`LEVEL`] from the sample of a note on
/// placed in its block to the sample of a note off or of its release, and
/// silence otherwise: what it was asked, sample for sample, for each
/// instrument it holds.
fn level_answer() -> impl FnMut(&Render) -> Option<Block> + Send + 'static {
    let mut held: BTreeMap<u32, bool> = BTreeMap::new();
    move |render: &Render| {
        let on = held.entry(render.local).or_default();
        let mut block = Block::silent(render.sequence, render.samples);
        for (index, sample) in block.samples.iter_mut().take(render.samples).enumerate() {
            for placed in render.placed.iter().filter(|placed| usize::from(placed.offset) == index) {
                if let Message::Channel([status, _, velocity]) = placed.message {
                    match status & 0xF0 {
                        NOTE_ON => *on = velocity != 0,
                        NOTE_OFF => *on = false,
                        _ => {}
                    }
                }
            }
            if render.release.is_some_and(|release| usize::from(release) == index) {
                *on = false;
            }
            *sample = if *on { LEVEL } else { 0 };
        }
        Some(block)
    }
}

/// Mixers whose view [`VIEW`] has scripted devices of [`level_answer`],
/// answered at once, with `deadlines`.
fn level_mixers(deadlines: Deadlines) -> (Mutex<Mixers>, Receiver<Told>) {
    let (mut mixers, told) = unlinked();
    let (requests, replies) = scripted(|_| Duration::ZERO, level_answer());
    mixers.attach(VIEW, Link::new(requests, replies, deadlines));
    (Mutex::new(mixers), told)
}

/// Starts scripted device `device` on [`VOICE`] of `view`.
fn start_device(mixers: &Mutex<Mixers>, view: u32, device: u16) {
    assert_eq!(apply(mixers, view, Audio::Local { channel: VOICE, device, at: 0, start: local_start(FAMILIES[0].1, 0) }), None);
}

/// A note on of device `device` of [`VOICE`], `at` after the anchor.
fn note_at(mixers: &Mutex<Mixers>, device: u16, at: u16) -> Option<(u8, u16, Refusal)> {
    apply(mixers, VIEW, Audio::LocalMidi { channel: VOICE, device, at, status: NOTE_ON, data1: MIDDLE_C, data2: 100 })
}

/// The position of the first sample not silence.
fn first_heard(samples: &[i16]) -> Option<usize> {
    samples.iter().position(|&sample| sample != 0)
}

/// The scheduled bytes of [`VIEW`].
fn scheduled_bytes(mixers: &Mutex<Mixers>) -> usize {
    mixers.lock().unwrap().channels.get(&VIEW).map_or(0, |channel| channel.schedule.bytes())
}

/// RULE-62, RULE-64 (REQ-6535): a note on queued before a buffer is given
/// to the instrument with that buffer's second block, for every family:
/// the first was asked a block ahead, at the buffer before (TODO-8086), no
/// buffer is held ahead, and a message waits at most two blocks. The
/// note's first sample is then the instrument's own to make: within the
/// second block for every family (the positions are printed).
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
        assert!(first.is_some_and(|first| first >= LOCAL_BLOCK_SAMPLES), "{name}: nothing of the note in the block asked before it, at {first:?}");
        if first.is_none_or(|first| first >= 2 * LOCAL_BLOCK_SAMPLES) {
            late.push(name);
        }
    }
    // Every family sounds within the second block, the first after the
    // block asked ahead: synth106 takes a struck key at its next tick
    // since the engine's commit 69fe8abc.
    assert_eq!(late, [] as [&str; 0], "the families whose first sample is past the second block");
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
    apply(&mixers, VIEW, Audio::Stop { channel: VOICE, fade_ms: 5, at: 0 });
    // The ramp out, then silence: the voice has ended.
    for _ in 0..4 {
        buffer(&mixers, BUFFER);
    }
    assert!(buffer(&mixers, BUFFER).iter().all(|&sample| sample == 0));
    let mixers = mixers.lock().unwrap();
    assert!(!mixers.device_wanted(), "stopped: the device may stop");
    assert!(mixers.sounding().is_empty());
}

/// RULE-60, RULE-62: a local sound started on an audio channel whose last
/// local sound was stopped sounds, however far the mix ran on after the
/// stop, and so does every one after it. As the musicplayer channel's
/// pages 101 (synth106), 102 (synth7) and 101 again do in one tab: each
/// page's sound is stopped as the page is left, the output device plays
/// out the stop and runs on a little before it stops, and starts again
/// for the next page's sound, first at the small buffer of 256 frames,
/// then at 480. Fails on the code
/// before it, where the second start's begin waited behind the samples the
/// strip had rendered for the first, which no longer advance, so it never
/// began, every later note was dropped and the device never stopped.
#[test]
fn a_local_sound_started_after_a_stopped_one_sounds() {
    /// The small device buffer (RULE-97), the first page's.
    const SMALL: usize = 256;
    /// Buffers the device plays at most after a stop before nothing
    /// sounds: the fade, the resampler's and the limiter's tails.
    const MOST_TAIL_BUFFERS: usize = 100;
    /// Buffers rendered while the note is held: 80 milliseconds at 480.
    const HELD_BUFFERS: usize = 8;
    /// Buffers the mix runs on after the view's sound has stopped.
    const RUN_ON_BUFFERS: usize = 4;
    let (mixers, _told) = mixers();
    let pages = [("page 101, synth106", 14, SMALL), ("page 102, synth7", 13, BUFFER), ("page 101 again, synth106", 14, BUFFER)];
    for (generation, (page, family, frames)) in (1..).zip(pages) {
        // Each page's local sound is a sound of its own, as the trusted
        // core numbers them.
        let start = LocalStart { sound: Sound { handle: SOUND.handle, generation }, ..local_start(family, 0) };
        assert_eq!(apply(&mixers, VIEW, Audio::Local { channel: VOICE, device: 0, at: 0, start }), None, "{page}: started");
        midi(&mixers, NOTE_ON, MIDDLE_C, 100);
        let held = buffers(&mixers, HELD_BUFFERS, frames);
        assert!(held.iter().any(|&sample| sample != 0), "{page}: the note sounds");
        midi(&mixers, NOTE_OFF, MIDDLE_C, 64);
        apply(&mixers, VIEW, Audio::Stop { channel: VOICE, fade_ms: 5, at: 0 });
        let mut tail = 0;
        while mixers.lock().unwrap().device_wanted() && tail < MOST_TAIL_BUFFERS {
            buffer(&mixers, frames);
            tail += 1;
        }
        assert!(!mixers.lock().unwrap().device_wanted(), "{page}: stopped, the device may stop");
        // The mix runs on a little with nothing of the view in it: the
        // device's callbacks already under way when the helper pauses it,
        // or another tab's sound keeping it running.
        buffers(&mixers, RUN_ON_BUFFERS, frames);
    }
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
    assert_eq!(metered(&mixers, &told), [] as [Vec<u8>; 0], "no list is in force: no report");
    let watch = vec![
        WatchSlot { channel: VOICE, device: CHANNEL_DEVICE, kind: 1, part: 0 },
        WatchSlot { channel: VOICE, device: CHANNEL_DEVICE, kind: 2, part: 0 },
        WatchSlot { channel: VOICE, device: CHANNEL_DEVICE, kind: 3, part: 0 },
        WatchSlot { channel: VOICE, device: CHANNEL_DEVICE, kind: 4, part: 0 },
        WatchSlot { channel: 1, device: CHANNEL_DEVICE, kind: 4, part: 0 },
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
    assert_eq!(metered(&mixers, &told), [] as [Vec<u8>; 0], "less than half a tick of frames");
    buffer(&mixers, 200);
    assert_eq!(metered(&mixers, &told), [vec![0, 0, 0, 0, 0]], "nothing sounds: zeros, in the list's order");
    midi(&mixers, 0x90, 60, 127);
    // A device buffer of 10 milliseconds is reported at its own end.
    buffer(&mixers, BUFFER);
    let reports = metered(&mixers, &told);
    let [report] = reports.as_slice() else { panic!("{reports:?}") };
    assert!(report[0] > 0, "the level of the buffer in which the note began: {report:?}");
    assert!((1..=3).contains(&report[1]), "attack, decay or sustain: {report:?}");
    assert!(report[2] > 0 && report[3] == 1, "the envelope's level, and one voice: {report:?}");
    assert_eq!(report[4], 0, "no local sound on audio channel 1");
    // The list ends: nothing more is reported.
    apply(&mixers, VIEW, Audio::Watch(Vec::new()));
    buffer(&mixers, 1_600);
    assert_eq!(metered(&mixers, &told), [] as [Vec<u8>; 0]);
    assert!(!mixers.lock().unwrap().channels.get(&VIEW).unwrap().mixer.is_metered(0));
}

/// Script-api.md section 3.5.8 (gap M3; DEC-7933 item 12 withdrawn): a
/// watch slot names its device, so two devices of one family and part on
/// one audio channel are metered apart: a script's device holding a note
/// reads one voice, and the channel's own device beside it, silent, reads
/// none; a slot of a device not open reads 0. Does not compile on the code
/// before it, whose slot had no device and whose meters read the
/// channel's own device for every slot.
#[test]
fn each_device_sharing_a_channel_is_metered_apart() {
    const SCRIPT_DEVICE: u16 = 3;
    const NOT_OPEN: u16 = 4;
    #[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
    const synth106: u8 = 14;
    const VOICES_KIND: u8 = 4;
    let (mixers, told) = mixers();
    start(&mixers, synth106, 0);
    apply(&mixers, VIEW, Audio::Local { channel: VOICE, device: SCRIPT_DEVICE, at: 0, start: local_start(synth106, 0) });
    apply(&mixers, VIEW, Audio::LocalMidi { channel: VOICE, device: SCRIPT_DEVICE, at: 0, status: NOTE_ON, data1: MIDDLE_C, data2: 127 });
    let watch = [CHANNEL_DEVICE, SCRIPT_DEVICE, NOT_OPEN].map(|device| WatchSlot { channel: VOICE, device, kind: VOICES_KIND, part: 0 });
    apply(&mixers, VIEW, Audio::Watch(watch.to_vec()));
    buffers(&mixers, 4, BUFFER);
    let reports = metered(&mixers, &told);
    assert_eq!(reports.last(), Some(&vec![0, 1, 0]), "the channel's own device silent, the script's device one voice: {reports:?}");
}

/// RULE-33 item 3 (REQ-6535): when the output device stops, one report of
/// zeros goes for each view with a list, and then none.
#[test]
fn a_stopped_device_reports_zeros_once() {
    let (mixers, told) = mixers();
    apply(
        &mixers,
        VIEW,
        Audio::Watch(vec![
            WatchSlot { channel: VOICE, device: CHANNEL_DEVICE, kind: 1, part: 0 },
            WatchSlot { channel: 2, device: CHANNEL_DEVICE, kind: 1, part: 0 },
        ]),
    );
    mixers.lock().unwrap().report_silence();
    assert_eq!(metered(&mixers, &told), [vec![0, 0]]);
    assert_eq!(metered(&mixers, &told), [] as [Vec<u8>; 0]);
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
        let started = Instant::now();
        for _ in 0..BUFFERS {
            let one = Instant::now();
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
    assert_eq!(apply(&mixers, VIEW, Audio::Local { channel: VOICE, device: 0, at: 0, start: refused }), Some((VOICE, 0, Refusal::Start)), "the view is told");
    midi(&mixers, 0x90, 60, 127);
    for _ in 0..4 {
        assert!(buffer(&mixers, BUFFER).iter().all(|&sample| sample == 0), "no instrument here renders the note");
    }
    let mixers = mixers.lock().unwrap();
    assert_eq!(mixers.locals_open(), 0, "the local sound was refused");
    assert_eq!(mixers.views_with_locals(), Vec::<u32>::new(), "no view holds a local sound");
}

/// Script-api.md section 3.5.3 (gap M2): a device's message sent with
/// `at` takes effect at its own sample of the mix, `at` after the step's
/// anchor, wherever that falls in a block: notes 10 milliseconds apart
/// begin 480 samples apart, 13.7 milliseconds 658, and a tenth of a
/// millisecond 5 (4.8, to the nearest sample). Fails on the code before
/// it, which had no time offset and applied every message at the start of
/// its device's next block.
#[test]
fn a_device_message_takes_effect_at_its_own_sample() {
    let heard_at = |at: u16| {
        let (mixers, _told) = level_mixers(Deadlines::PATIENT);
        start_device(&mixers, VIEW, 0);
        buffers(&mixers, 4, BUFFER);
        apply(&mixers, VIEW, Audio::Anchor);
        assert_eq!(note_at(&mixers, 0, at), None);
        first_heard(&buffers(&mixers, 20, BUFFER)).unwrap()
    };
    let base = heard_at(100);
    assert_eq!(heard_at(200) - base, 100 * SAMPLES_PER_TEN_AT / 10);
    assert_eq!(heard_at(137) - base, 178);
    assert_eq!(heard_at(101) - base, 5);
}

/// A sound of [`LEVEL`] throughout, looped, defined as `sound` on [`VIEW`].
fn define_level(mixers: &Mutex<Mixers>, sound: Sound) {
    const SAMPLES: u32 = 48_000;
    apply(mixers, VIEW, Audio::Define { sound, rate_hz: RATE, samples: SAMPLES });
    apply(mixers, VIEW, Audio::Samples { sound, first: 0, pcm: vec![LEVEL; usize::try_from(SAMPLES).unwrap()] });
}

/// The position of the first sample that differs from the first.
fn first_change(samples: &[i16]) -> Option<usize> {
    samples.iter().position(|&sample| sample != samples[0])
}

/// Script-api.md section 3.5.3 (gap M2): a channel's start, stop and gain
/// sent with `at` each take effect at their own sample of the mix: 10
/// milliseconds apart, 480 samples apart, and 13.7 milliseconds 658. A
/// device's note and a channel's start sent with the same `at` begin
/// within a block of each other (the strip's samples are pulled through
/// the mixer's look-ahead), printed. Fails on the code before it, where
/// none had a time.
#[test]
fn a_channels_start_stop_and_gain_take_effect_at_their_own_samples() {
    const STEADY: Sound = Sound { handle: 3, generation: 1 };
    let start = |at| Audio::Start { channel: 1, sound: STEADY, gain: 100, fade_ms: 5, looped: true, duck_percent: 100, after_current: false, at };
    let after = |operation: &dyn Fn(u16) -> Audio, at: u16, measure: fn(&[i16]) -> Option<usize>, playing: bool| {
        let (mixers, _told) = level_mixers(Deadlines::PATIENT);
        define_level(&mixers, STEADY);
        if playing {
            apply(&mixers, VIEW, start(0));
        }
        buffers(&mixers, 4, BUFFER);
        apply(&mixers, VIEW, Audio::Anchor);
        apply(&mixers, VIEW, operation(at));
        measure(&buffers(&mixers, 20, BUFFER)).unwrap()
    };
    let stop = |at| Audio::Stop { channel: 1, fade_ms: 5, at };
    let gain = |at| Audio::Gain { channel: 1, gain: 50, fade_ms: 5, at };
    for (name, operation, measure, playing) in [
        ("start", &start as &dyn Fn(u16) -> Audio, first_heard as fn(&[i16]) -> Option<usize>, false),
        ("stop", &stop, first_change, true),
        ("gain", &gain, first_change, true),
    ] {
        let base = after(operation, 100, measure, playing);
        assert_eq!(after(operation, 200, measure, playing) - base, 480, "{name}");
        assert_eq!(after(operation, 137, measure, playing) - base, 178, "{name}");
    }
    // A device's note and a channel's start at the same time.
    let (mixers, _told) = level_mixers(Deadlines::PATIENT);
    start_device(&mixers, VIEW, 0);
    buffers(&mixers, 4, BUFFER);
    apply(&mixers, VIEW, Audio::Anchor);
    note_at(&mixers, 0, 100);
    let note = first_heard(&buffers(&mixers, 20, BUFFER)).unwrap();
    let started = after(&start, 100, first_heard, false);
    let apart = note.abs_diff(started);
    println!("a device's note and a channel's start, both at 10 ms: heard {apart} samples apart (note at {note}, start at {started})");
    assert!(apart <= LOCAL_BLOCK_SAMPLES, "within a block: {apart}");
}

/// Script-api.md section 3.5.2 (DEC-7904 item 6): the devices on one
/// audio channel are summed into its voice; one device's end leaves the
/// others playing; a clear drops one device's messages not yet due; the
/// end of the last device stops the channel's voice. Fails on the code
/// before it, which held one device for each audio channel.
#[test]
fn the_devices_of_a_channel_are_summed_and_end_apart() {
    let (mixers, _told) = level_mixers(Deadlines::PATIENT);
    let last = |mixers: &Mutex<Mixers>| *buffers(mixers, 10, BUFFER).last().unwrap();
    start_device(&mixers, VIEW, 1);
    start_device(&mixers, VIEW, 2);
    buffers(&mixers, 2, BUFFER);
    assert_eq!(mixers.lock().unwrap().locals_open(), 2);
    note_at(&mixers, 1, 0);
    let one = last(&mixers);
    assert!(one > 0, "one device sounds");
    note_at(&mixers, 2, 0);
    let two = last(&mixers);
    assert!((i32::from(two) - 2 * i32::from(one)).abs() <= 1, "two devices are summed: {two} against {one}");
    apply(&mixers, VIEW, Audio::LocalEnd { channel: VOICE, device: 1, fade_ms: 5, at: 0 });
    assert_eq!(last(&mixers), one, "device 2 plays on alone");
    assert_eq!(mixers.lock().unwrap().locals_open(), 1);
    // Device 2's note off half a second on, cleared: it plays on.
    apply(&mixers, VIEW, Audio::Anchor);
    apply(&mixers, VIEW, Audio::LocalMidi { channel: VOICE, device: 2, at: 5_000, status: NOTE_OFF, data1: MIDDLE_C, data2: 0 });
    apply(&mixers, VIEW, Audio::LocalClear { channel: VOICE, device: 2 });
    assert_eq!(scheduled_bytes(&mixers), 0, "the clear dropped it");
    assert_eq!(*buffers(&mixers, 80, BUFFER).last().unwrap(), one, "the note off never came");
    apply(&mixers, VIEW, Audio::LocalEnd { channel: VOICE, device: 2, fade_ms: 5, at: 0 });
    assert!(buffers(&mixers, 10, BUFFER)[BUFFER..].iter().all(|&sample| sample == 0), "its last device ended: silence");
    let mixers = mixers.lock().unwrap();
    assert_eq!(mixers.locals_open(), 0);
    assert!(!mixers.device_wanted(), "the channel's voice stopped with its last device");
}

/// Script-api.md section 3.5.2: a start of a device already open on the
/// channel replaces it; the new one is silent until its own notes.
#[test]
fn a_start_of_an_open_device_replaces_it() {
    let (mixers, _told) = level_mixers(Deadlines::PATIENT);
    start_device(&mixers, VIEW, 0);
    buffers(&mixers, 2, BUFFER);
    note_at(&mixers, 0, 0);
    assert!(*buffers(&mixers, 4, BUFFER).last().unwrap() > 0);
    start_device(&mixers, VIEW, 0);
    assert!(*buffers(&mixers, 10, BUFFER).last().unwrap() == 0, "the old one ended, the new one has no note");
    assert_eq!(mixers.lock().unwrap().locals_open(), 1);
}

/// Script-api.md section 3.5.2: a channel's stop with `at` ends every
/// device on it at that sample and drops what they had scheduled after
/// it, while what falls before it plays. Fails on the code before it,
/// where a stop had no time and nothing was scheduled.
#[test]
fn a_stop_with_at_ends_the_devices_and_drops_what_they_scheduled_after_it() {
    let (mixers, _told) = level_mixers(Deadlines::PATIENT);
    start_device(&mixers, VIEW, 1);
    start_device(&mixers, VIEW, 2);
    buffers(&mixers, 2, BUFFER);
    apply(&mixers, VIEW, Audio::Anchor);
    note_at(&mixers, 1, 0);
    note_at(&mixers, 2, 4_000);
    let before = scheduled_bytes(&mixers);
    assert_eq!(before, 2 * size_of::<Entry>());
    assert_eq!(apply(&mixers, VIEW, Audio::Stop { channel: VOICE, fade_ms: 5, at: 1_000 }), None);
    assert_eq!(scheduled_bytes(&mixers), before, "the stop scheduled, the later note dropped");
    let heard = buffers(&mixers, 60, BUFFER);
    // Device 1 sounds from the anchor until the stop at 100 milliseconds;
    // nothing after its 5 milliseconds of fade.
    assert!(heard[..2 * BUFFER].iter().any(|&sample| sample > 0), "the note before the stop sounds");
    assert!(heard[15 * BUFFER..].iter().all(|&sample| sample == 0), "nothing after the stop, nor the dropped note at 400 milliseconds");
    assert_eq!(mixers.lock().unwrap().locals_open(), 0);
}

/// Script-api.md sections 3.5.9 and 10.6: the view's schedule is bounded
/// by the bytes it holds; a message past the bound is dropped and counted,
/// and the view told once for each time the schedule fills, so once more
/// after it has given what it held. Fails on the code before it, whose
/// bound was a count of 512 messages for each audio channel.
#[test]
fn a_full_schedule_drops_counts_and_tells_once_for_each_time_it_fills() {
    let (mixers, _told) = level_mixers(Deadlines::PATIENT);
    start_device(&mixers, VIEW, 1);
    buffers(&mixers, 2, BUFFER);
    let room = MOST_SCHEDULED_BYTES / size_of::<Entry>();
    let fill = |mixers: &Mutex<Mixers>| {
        apply(mixers, VIEW, Audio::Anchor);
        (0..room + 3).filter_map(|_| note_at(mixers, 1, 10_000)).collect::<Vec<_>>()
    };
    assert_eq!(fill(&mixers), [(VOICE, 1, Refusal::Queue)]);
    assert_eq!(mixers.lock().unwrap().channels.get(&VIEW).unwrap().schedule.dropped, 3);
    // A second on, every message has been given.
    buffers(&mixers, 110, BUFFER);
    assert_eq!(scheduled_bytes(&mixers), 0);
    assert_eq!(fill(&mixers), [(VOICE, 1, Refusal::Queue)], "told again for the second time it filled");
}

/// DEC-7888 item 3: at each step the audio thread asks every instrument
/// process for its blocks before it waits for any, so two processes
/// render at once and the thread waits for the slower, not their sum:
/// the second view's request is written within the first's render time.
/// Fails on the code before it, which asked each view's block and waited
/// for it before asking the next's.
///
/// Each request is timed when the audio thread flushes it into the pipe,
/// not when the process's thread reads it (TODO-8314): the block asked
/// ahead at the last step is never waited for, so under load one process's
/// thread could still be on its way to reading it when the test counted,
/// which failed a full gate with "6 and 5 blocks", and its late reading
/// also counted as a late asking.
#[test]
fn every_process_is_asked_before_any_block_is_waited_for() {
    /// What each block takes to render: long against any build's jitter.
    const RENDERS_FOR: Duration = Duration::from_millis(20);
    let (mut mixers, _told) = unlinked();
    let mut asked = Vec::new();
    for view in [VIEW, OTHER_VIEW] {
        let (sender, times) = sync_channel(1_024);
        let (requests, replies) = scripted(move |_| RENDERS_FOR, level_answer());
        mixers.attach(view, Link::new(Timed { pipe: requests, flushed: sender }, replies, Deadlines::PATIENT));
        asked.push(times);
    }
    let mixers = Mutex::new(mixers);
    for view in [VIEW, OTHER_VIEW] {
        start_device(&mixers, view, 0);
    }
    // The starts' own flushes are not asks for blocks.
    for times in &asked {
        times.try_iter().for_each(drop);
    }
    buffers(&mixers, 4, LOCAL_BLOCK_SAMPLES);
    let one: Vec<Instant> = asked[0].try_iter().collect();
    let other: Vec<Instant> = asked[1].try_iter().collect();
    assert!(one.len() >= 4 && one.len() == other.len(), "{} and {} blocks", one.len(), other.len());
    // Asked one after the other, the second is written only after the
    // first's answer, so at least `RENDERS_FOR` apart.
    for (first, second) in one.iter().zip(&other) {
        let apart = first.max(second).duration_since(*first.min(second));
        assert!(apart < RENDERS_FOR / 2, "asked {apart:?} apart");
    }
}

/// A request pipe that notes the moment each message is flushed into it,
/// on the thread that writes it.
struct Timed {
    /// The pipe to the scripted process.
    pipe: PipeWriter,
    /// Where each flush's moment is sent.
    flushed: SyncSender<Instant>,
}

impl Write for Timed {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.pipe.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.pipe.flush()?;
        let _ = self.flushed.try_send(Instant::now());
        Ok(())
    }
}

/// `count` buffers of `frames`, each when the output device would ask for
/// it, one buffer's time after the last, so that a block's deadline is the
/// device's own.
fn paced(mixers: &Mutex<Mixers>, count: usize, frames: usize) -> Vec<i16> {
    let period = Duration::from_micros(u64::try_from(frames).unwrap().saturating_mul(1_000_000).checked_div(u64::from(RATE)).unwrap());
    let began = Instant::now();
    let mut heard = Vec::new();
    for index in 1..=count {
        heard.extend(buffer(mixers, frames));
        let due = began.checked_add(period.saturating_mul(u32::try_from(index).unwrap())).unwrap();
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    heard
}

/// The blocks a scripted process answers at once before it is late: a
/// strip's first steps, so that the lateness falls in its steady playing.
const ANSWERED_FIRST: usize = 12;

/// Mixers with one scripted device on [`VIEW`] answered after `delay(n)`,
/// as [`level_answer`] says, its note held from the start; with
/// `deadlines`. Its link, to look at.
fn held_note(delay: impl FnMut(usize) -> Duration + Send + 'static, deadlines: Deadlines) -> (Mutex<Mixers>, Receiver<Told>, Arc<Link>) {
    let (mut mixers, told) = unlinked();
    let (requests, replies) = scripted(delay, level_answer());
    let link = Link::new(requests, replies, deadlines);
    mixers.attach(VIEW, Arc::clone(&link));
    let mixers = Mutex::new(mixers);
    start_device(&mixers, VIEW, 0);
    note_at(&mixers, 0, 0);
    (mixers, told, link)
}

/// The device's deadlines with no render budget: what is tested is the
/// link's own lateness, not the budget's steps (DEC-7888 item 4), which a
/// long stall also sets off.
const NO_BUDGET: Deadlines = Deadlines { overrun_stops: false, ..Deadlines::SHIPPED };

/// Whether the last sample of `samples` sounds, and some sample after the
/// first heard was silent: the sound played on after a gap. The runs of
/// sound and silence are printed, in buffers of [`BUFFER`].
fn played_on_after_a_gap(samples: &[i16]) -> (bool, bool) {
    let runs = samples
        .chunk_by(|one, other| (*one == 0) == (*other == 0))
        .map(|run| format!("{}{}", if run[0] == 0 { "-" } else { "+" }, run.len()))
        .collect::<Vec<_>>();
    println!("sound (+) and silence (-), in samples: {}", runs.join(" "));
    let first = first_heard(samples).unwrap_or(samples.len());
    (samples.last().is_some_and(|&sample| sample != 0), samples[first..].contains(&0))
}

/// TODO-8086: one block that comes far past its deadline (the instrument
/// process held off its processor for 30 milliseconds, three device
/// buffers) is silence with the blocks behind it, and the sound plays on
/// once the process has caught up: the link holds and the view is told no
/// stop. Fails on c32f6774, which gave the process up after eight blocks
/// running did not come in their step's time, and the stall's eleven
/// steps silenced the page for good.
#[test]
fn one_late_block_is_silence_and_the_sound_plays_on() {
    const STALL: Duration = Duration::from_millis(30);
    let (mixers, told, link) = held_note(|asked| if asked == ANSWERED_FIRST { STALL } else { Duration::ZERO }, Deadlines::SHIPPED);
    let heard = paced(&mixers, 12, BUFFER);
    let (plays, gap) = played_on_after_a_gap(&heard);
    println!("a block {STALL:?} late: {:?}", link.silences());
    assert!(!link.failed(), "the link holds");
    assert_eq!(overruns(&mut mixers.lock().unwrap(), &told), [], "no stop told");
    assert_eq!(mixers.lock().unwrap().locals_open(), 1, "the local sound is open");
    assert!(gap, "the late blocks were silence");
    assert!(plays, "and the note plays on");
}

/// TODO-8086: a burst of late blocks, thirty running, each 12 milliseconds
/// in coming, longer than a device buffer's deadline (a processor hog
/// taking the instrument process's turns), never fails the link: each late
/// block is silence and counted, a device whose request before last is
/// unanswered is not asked again until it is, and once the burst is over
/// the sound plays on. Fails on c32f6774, which gave the process up at the
/// eighth late block running.
#[test]
fn a_burst_of_late_blocks_under_a_processor_hog_never_latches() {
    const BURST: usize = 30;
    const LATE_BY: Duration = Duration::from_millis(12);
    let (mixers, told, link) = held_note(|asked| if (ANSWERED_FIRST..ANSWERED_FIRST + BURST).contains(&asked) { LATE_BY } else { Duration::ZERO }, NO_BUDGET);
    let heard = paced(&mixers, 60, BUFFER);
    let (plays, gap) = played_on_after_a_gap(&heard);
    assert!(!link.failed(), "the link holds");
    assert_eq!(overruns(&mut mixers.lock().unwrap(), &told), [], "no stop told");
    assert!(gap && plays, "silence in the burst, and the note plays on after it");
    let silences = link.silences();
    println!("a burst of {BURST} blocks each {LATE_BY:?} late: {silences:?}");
    assert!(silences.late > 0 && silences.held_back > 0, "late blocks counted, and a device owing two held back: {silences:?}");
}

/// TODO-8086: a block that comes after its deadline is passed over when it
/// comes, stale, and the next block asked for is the one used, its own
/// samples: the process catches up. The late one is counted once. Passes
/// on c32f6774 too, whose reader thread held a block in its sequence's
/// place, save for the count, which it did not keep.
#[test]
fn a_stale_block_is_passed_over_and_the_next_one_used() {
    const STALE_BY: Duration = Duration::from_millis(50);
    // Each block's samples are its sequence.
    let numbered = |render: &Render| {
        let mut block = Block::silent(render.sequence, render.samples);
        block.samples.fill(i16::try_from(render.sequence).unwrap());
        Some(block)
    };
    let (requests, replies) = scripted(|asked| if asked == 0 { STALE_BY } else { Duration::ZERO }, numbered);
    let link = Link::new(requests, replies, Deadlines::SHIPPED);
    let local = link.start(&local_start(FAMILIES[0].1, 0), Vec::new()).unwrap();
    let mut out = [0_i16; LOCAL_BLOCK_SAMPLES];
    let (mut meters, mut masks) = Default::default();
    let ask = || match link.ask(local, None, false, LOCAL_BLOCK_SAMPLES, &PlacedBytes::new(), &TapBlock::NONE) {
        Asked::Sent(sequence) => sequence,
        other => panic!("{other:?}"),
    };
    let stale = ask();
    let soon = Instant::now() + Duration::from_millis(5);
    assert_eq!(link.gather(stale, soon, &mut out, &mut meters, &mut masks), Gathered::Late);
    assert!(out.iter().all(|&sample| sample == 0), "a late block is silence");
    let next = ask();
    let patient = Instant::now() + Duration::from_secs(5);
    assert_eq!(link.gather(next, patient, &mut out, &mut meters, &mut masks), Gathered::Came);
    assert_eq!(out, [i16::try_from(next).unwrap(); LOCAL_BLOCK_SAMPLES], "the next block's own samples, not the stale one's");
    assert!(!link.failed());
    assert_eq!(link.silences().late, 1, "the late block counted once");
}

/// TODO-8086: what a working instrument process never sends still fails
/// the link for good, at once: here, after its first blocks, each block
/// answered as asked and followed by one of a sequence never asked for.
/// The view is told its local sounds were stopped, once. Fails on
/// c32f6774, whose reader held such a block in a place no gather took and
/// played on.
#[test]
fn a_protocol_violation_still_fails_the_link() {
    let (requests_read, requests) = std::io::pipe().unwrap();
    let (replies, mut replies_written) = std::io::pipe().unwrap();
    std::thread::spawn(move || {
        let mut requests_read = std::io::BufReader::new(requests_read);
        let mut level = level_answer();
        let mut answered = 0_usize;
        while let Ok(Some(request)) = read_to_instruments(&mut requests_read) {
            let mut frame = Vec::new();
            match request {
                ToInstruments::Start(start) => write_from_instruments(&mut frame, &FromInstruments::Started { local: start.local, made: true }).unwrap(),
                ToInstruments::Render(render) => {
                    let block = level(&render).unwrap();
                    write_from_instruments(&mut frame, &FromInstruments::Block(block)).unwrap();
                    answered = answered.saturating_add(1);
                    if answered > ANSWERED_FIRST {
                        let unasked = Block::silent(render.sequence.wrapping_add(1_000), render.samples);
                        write_from_instruments(&mut frame, &FromInstruments::Block(unasked)).unwrap();
                    }
                }
                ToInstruments::End { .. } => continue,
            }
            if replies_written.write_all(&frame).is_err() {
                return;
            }
        }
    });
    let (mut mixers, told) = unlinked();
    let link = Link::new(requests, replies, NO_BUDGET);
    mixers.attach(VIEW, Arc::clone(&link));
    let mixers = Mutex::new(mixers);
    start_device(&mixers, VIEW, 0);
    note_at(&mixers, 0, 0);
    paced(&mixers, 12, BUFFER);
    assert!(link.failed(), "failed at the first block never asked for");
    assert_eq!(overruns(&mut mixers.lock().unwrap(), &told), [FromSound::LocalOverrun { channel: VIEW, count: 1 }], "told once");
}

/// TODO-8086: a process that answers nothing more is stuck: its link fails
/// once it has owed an answer for `Deadlines::answer`, a second, and not
/// before; meanwhile its device's blocks are silence and the thread waits
/// for it no longer than each buffer's deadline. Fails on c32f6774, which
/// failed the link eight blocks after the process stopped, 30
/// milliseconds, taking a passing stall for a stuck process.
#[test]
fn a_stuck_process_fails_within_its_ceiling_and_not_before() {
    /// Well within the ceiling of a second.
    const BEFORE: usize = 50;
    /// Past the ceiling, with a buffer's time to spare for a loaded
    /// machine's late wake.
    const AFTER: usize = 70;
    let (_never_opened, waits) = sync_channel::<()>(1);
    let (mixers, told, link) = held_note(
        move |asked| {
            if asked == ANSWERED_FIRST {
                let _ = waits.recv();
            }
            Duration::ZERO
        },
        NO_BUDGET,
    );
    let began = Instant::now();
    paced(&mixers, BEFORE, BUFFER);
    assert!(!link.failed(), "not given up within {:?} of its stall", began.elapsed());
    assert_eq!(overruns(&mut mixers.lock().unwrap(), &told), []);
    paced(&mixers, AFTER, BUFFER);
    assert!(link.failed(), "given up past its ceiling, {:?} after its stall", began.elapsed());
    assert_eq!(overruns(&mut mixers.lock().unwrap(), &told), [FromSound::LocalOverrun { channel: VIEW, count: 1 }], "told once");
}

/// A scripted device as [`level_answer`] that also tells `seen` every
/// message placed in each request: its local sound, where its block begins
/// among that sound's samples, and the message's offset in the block and
/// key, in the order placed.
fn placed_seen(seen: SyncSender<(u32, usize, u8, u8)>) -> impl FnMut(&Render) -> Option<Block> + Send + 'static {
    let mut level = level_answer();
    let mut begins: BTreeMap<u32, usize> = BTreeMap::new();
    move |render: &Render| {
        let begin = begins.entry(render.local).or_default();
        for placed in &render.placed {
            if let Message::Channel([_, key, _]) = placed.message {
                let _ = seen.try_send((render.local, *begin, placed.offset, key));
            }
        }
        *begin = begin.saturating_add(render.samples);
        level(render)
    }
}

/// TODO-8086 (REQ-6535, gap M2): asking a block ahead moves no message
/// against the blocks. A message sent with `at` goes in the request of the
/// block that holds its sample, at its own offset: 10.1 and 13.7
/// milliseconds after one at 10 are 5 and 178 samples after it among the
/// sound's samples; two sent for "now" go together, in the order sent, at
/// the first sample of the next block asked, before every later one.
/// Passes on c32f6774 too: what it guards is unchanged.
#[test]
fn midi_timing_relative_to_blocks_is_unchanged() {
    let (seen, placed) = sync_channel(64);
    let (mut mixers, _told) = unlinked();
    let (requests, replies) = scripted(|_| Duration::ZERO, placed_seen(seen));
    mixers.attach(VIEW, Link::new(requests, replies, Deadlines::PATIENT));
    let mixers = Mutex::new(mixers);
    start_device(&mixers, VIEW, 0);
    buffers(&mixers, 4, BUFFER);
    apply(&mixers, VIEW, Audio::Anchor);
    let key_at = |key: u8, at: u16| apply(&mixers, VIEW, Audio::LocalMidi { channel: VOICE, device: 0, at, status: NOTE_ON, data1: key, data2: 100 });
    for (key, at) in [(1, 0), (2, 0), (10, 100), (11, 101), (12, 137)] {
        assert_eq!(key_at(key, at), None);
    }
    buffers(&mixers, 10, BUFFER);
    let placed: Vec<(u32, usize, u8, u8)> = placed.try_iter().collect();
    let keys: Vec<u8> = placed.iter().map(|&(_, _, _, key)| key).collect();
    assert_eq!(keys, [1, 2, 10, 11, 12], "in the order of their samples, the two for now first in the order sent");
    let at = |key: u8| placed.iter().find(|placed| placed.3 == key).map(|&(_, begin, offset, _)| begin + usize::from(offset)).unwrap();
    assert_eq!((placed[0].1, placed[0].2), (placed[1].1, placed[1].2), "the two for now in one block, at one offset");
    assert_eq!(placed[0].2, 0, "at the block's first sample");
    assert_eq!(at(11) - at(10), 5, "a tenth of a millisecond, 4.8 samples");
    assert_eq!(at(12) - at(10), 178, "3.7 milliseconds");
}

/// The fill of a device buffer of [`BUFFER`] frames, in microseconds.
const FILLS_US: u64 = 10_000;
const _: () = assert!(FILLS_US == BUFFER as u64 * 1_000_000 / RATE as u64);

/// Gives [`VIEW`]'s device 1 the wait `waited_us` in this buffer, its
/// device 2 a quarter of it, and the view their sum less a quarter.
fn waited(mixers: &mut Mixers, view: u32, waited_us: u64) {
    let channel = mixers.channels.get_mut(&view).unwrap();
    channel.locals.waited_us = waited_us;
    for device in channel.locals.strips.iter_mut().flat_map(|strip| strip.devices.iter_mut()) {
        device.waited_us = if device.id == 1 { waited_us } else { waited_us / 4 };
    }
}

/// DEC-7888 item 4: when the thread's waits on local sounds pass
/// `LOCAL_RENDER_SHARE` of the buffers for 2 buffers running, the view
/// furthest over its fair share steps down, each step told with its
/// device: (a) its costliest device's voices halved, its requests carrying
/// the instrument's "most voices" halved (gap M6); (b) its newest device
/// stopped, then the next newest. Every view's devices are asked a step
/// ahead already (TODO-8086), so the step between that once did so is
/// gone. After a second under budget
/// it returns to full, every device's voices given back, and is told.
/// Fails on the code before it, which had no budget.
#[test]
fn over_the_render_budget_a_view_steps_down_and_after_a_second_returns() {
    let (mixers, told) = level_mixers(Deadlines::SHIPPED);
    start_device(&mixers, VIEW, 1);
    start_device(&mixers, VIEW, 2);
    buffers(&mixers, 2, BUFFER);
    stops_and_steps(&mut mixers.lock().unwrap(), &told);
    let mut mixers = mixers.lock().unwrap();
    let over = FILLS_US;
    let mut steps = Vec::new();
    for _ in 0..8 {
        waited(&mut mixers, VIEW, over);
        mixers.budget(FILLS_US);
        steps.push(stops_and_steps(&mut mixers, &told));
        let fewer: Vec<(u16, bool)> =
            mixers.channels.get(&VIEW).unwrap().locals.strips[usize::from(VOICE)].devices.iter().map(|device| (device.id, device.fewer_voices)).collect();
        if steps.len() == 2 {
            assert_eq!(fewer, [(1, true), (2, false)], "the costliest device alone holds half its voices");
        }
    }
    let degraded = |device, what| vec![FromSound::LocalRefused { channel: VIEW, audio_channel: VOICE, device, what }];
    assert_eq!(steps, [vec![], degraded(1, Refusal::Voices), vec![], degraded(2, Refusal::Stopped), vec![], degraded(1, Refusal::Stopped), vec![], vec![],]);
    // A second under budget, less a buffer: not yet.
    let second = 1_000_000 / FILLS_US;
    for _ in 1..second {
        waited(&mut mixers, VIEW, 0);
        mixers.budget(FILLS_US);
    }
    assert_eq!(stops_and_steps(&mut mixers, &told), []);
    mixers.budget(FILLS_US);
    assert_eq!(stops_and_steps(&mut mixers, &told), degraded(1, Refusal::Restored));
    let locals = &mixers.channels.get(&VIEW).unwrap().locals;
    assert_eq!(locals.step, 0);
    assert!(locals.strips.iter().flat_map(|strip| strip.devices.iter()).all(|device| !device.fewer_voices), "every device's voices given back");
}

/// DEC-7888 item 4: of two views, the one furthest over its fair share of
/// the budget steps down, not the other.
#[test]
fn the_view_furthest_over_its_fair_share_steps_down() {
    let (mut mixers, told) = unlinked();
    for view in [VIEW, OTHER_VIEW] {
        let (requests, replies) = scripted(|_| Duration::ZERO, level_answer());
        mixers.attach(view, Link::new(requests, replies, Deadlines::SHIPPED));
    }
    let mixers = Mutex::new(mixers);
    for view in [VIEW, OTHER_VIEW] {
        start_device(&mixers, view, 1);
    }
    buffers(&mixers, 2, BUFFER);
    stops_and_steps(&mut mixers.lock().unwrap(), &told);
    let mut mixers = mixers.lock().unwrap();
    // A budget of 7,000 microseconds, a fair share of 3,500 each.
    for (one, other, stepped) in [(5_000, 3_000, VIEW), (1_000, 6_500, OTHER_VIEW)] {
        for _ in 0..2 {
            waited(&mut mixers, VIEW, one);
            waited(&mut mixers, OTHER_VIEW, other);
            mixers.budget(FILLS_US);
        }
        assert_eq!(stops_and_steps(&mut mixers, &told), [FromSound::LocalRefused { channel: stepped, audio_channel: VOICE, device: 1, what: Refusal::Voices }]);
    }
}

/// Script-api.md section 3.7's `renderShare` (DEC-7888 item 1): once a
/// second of device buffers was rendered, each view held to its time is
/// told the per cent of the second the thread waited on its local sounds
/// and its fair share, `LOCAL_RENDER_SHARE` divided among the views waited
/// on in that second; nothing is told before the second is whole; and a
/// view told more than nothing that has no local sound any more is told
/// nothing used, once. Does not compile on the code before it, which
/// measured no share.
#[test]
fn each_view_is_told_its_share_of_the_thread_once_a_second() {
    /// The waits of each buffer: 30 and 10 per cent of its 10,000
    /// microseconds.
    const VIEW_WAITS_US: u64 = 3_000;
    const OTHER_WAITS_US: u64 = 1_000;
    let (mut mixers, told) = unlinked();
    for view in [VIEW, OTHER_VIEW] {
        let (requests, replies) = scripted(|_| Duration::ZERO, level_answer());
        mixers.attach(view, Link::new(requests, replies, Deadlines::SHIPPED));
    }
    let mixers = Mutex::new(mixers);
    for view in [VIEW, OTHER_VIEW] {
        start_device(&mixers, view, 1);
    }
    buffers(&mixers, 2, BUFFER);
    let mut mixers = mixers.lock().unwrap();
    // The device stops and starts again: a second begins.
    mixers.report_silence();
    assert_eq!(shares(&mut mixers, &told), []);
    let second = 1_000_000 / FILLS_US;
    let share = |channel, used_percent, fair_percent| FromSound::RenderShare { channel, share: RenderShare { used_percent, fair_percent } };
    for _ in 1..second {
        waited(&mut mixers, VIEW, VIEW_WAITS_US);
        waited(&mut mixers, OTHER_VIEW, OTHER_WAITS_US);
        mixers.budget(FILLS_US);
    }
    assert_eq!(shares(&mut mixers, &told), [], "not before the second is whole");
    waited(&mut mixers, VIEW, VIEW_WAITS_US);
    waited(&mut mixers, OTHER_VIEW, OTHER_WAITS_US);
    mixers.budget(FILLS_US);
    let half = u8::try_from(LOCAL_RENDER_SHARE_PERCENT / 2).unwrap();
    assert_eq!(shares(&mut mixers, &told), [share(VIEW, 30, half), share(OTHER_VIEW, 10, half)], "two views share the budget");
    // The other view's local sound goes: it is told nothing used, once,
    // and the view alone has the whole budget.
    for strip in &mut mixers.channels.get_mut(&OTHER_VIEW).unwrap().locals.strips {
        strip.devices.clear();
    }
    let whole = u8::try_from(LOCAL_RENDER_SHARE_PERCENT).unwrap();
    for told_now in [vec![share(VIEW, 30, whole), share(OTHER_VIEW, 0, whole)], vec![share(VIEW, 30, whole)]] {
        for _ in 0..second {
            waited(&mut mixers, VIEW, VIEW_WAITS_US);
            mixers.budget(FILLS_US);
        }
        assert_eq!(shares(&mut mixers, &told), told_now);
    }
}

/// DEC-7681, DEC-7888: a view whose link no device waits for (the page
/// runner's, `Deadlines::PATIENT`) never steps down and is never stopped,
/// however long its blocks take.
#[test]
fn a_patient_view_never_steps_down_nor_stops() {
    let (mixers, told) = level_mixers(Deadlines::PATIENT);
    start_device(&mixers, VIEW, 1);
    buffers(&mixers, 2, BUFFER);
    let mut mixers = mixers.lock().unwrap();
    mixers.underruns().fetch_add(1, Ordering::Relaxed);
    for _ in 0..4 * LOCAL_OVERRUN_BUFFERS {
        waited(&mut mixers, VIEW, 10 * FILLS_US);
        mixers.channels.get_mut(&VIEW).unwrap().buffer_us = 10 * FILLS_US;
        mixers.budget(FILLS_US);
        mixers.backstop(FILLS_US);
    }
    assert_eq!(stops_and_steps(&mut mixers, &told), []);
    assert_eq!(mixers.locals_open(), 1);
}

/// RULE-62's stop as DEC-7888 item 5 and TODO-7757 step 3 put it: when the
/// thread's whole render takes longer than its buffers for
/// `LOCAL_OVERRUN_BUFFERS` running and the device reported an underrun
/// among them, the view most over its share has its local sounds stopped
/// and is told once; a loaded machine whose device never underran stops
/// nothing, and a buffer in time starts the count again. Fails on the code
/// before it, which counted each view's own buffers and stopped without an
/// underrun.
#[test]
fn only_with_an_underrun_does_the_backstop_stop_the_view_most_over_its_share() {
    let (mut mixers, told) = unlinked();
    for view in [VIEW, OTHER_VIEW] {
        let (requests, replies) = scripted(|_| Duration::ZERO, level_answer());
        mixers.attach(view, Link::new(requests, replies, Deadlines::SHIPPED));
    }
    let mixers = Mutex::new(mixers);
    for view in [VIEW, OTHER_VIEW] {
        start_device(&mixers, view, 0);
        apply(&mixers, view, Audio::LocalMidi { channel: VOICE, device: 0, at: 0, status: NOTE_ON, data1: MIDDLE_C, data2: 100 });
    }
    buffers(&mixers, 2, BUFFER);
    stops_and_steps(&mut mixers.lock().unwrap(), &told);
    let mut mixers = mixers.lock().unwrap();
    // The thread's total over the buffer; the other view over its half.
    let render = |mixers: &mut Mixers, total: bool| {
        let (one, other) = if total { (3_000, 9_000) } else { (1_000, 2_000) };
        mixers.channels.get_mut(&VIEW).unwrap().buffer_us = one;
        mixers.channels.get_mut(&OTHER_VIEW).unwrap().buffer_us = other;
        mixers.backstop(FILLS_US);
    };
    for _ in 0..4 * LOCAL_OVERRUN_BUFFERS {
        render(&mut mixers, true);
    }
    assert_eq!(stops_and_steps(&mut mixers, &told), [], "no underrun: nothing stopped");
    render(&mut mixers, false);
    mixers.underruns().fetch_add(1, Ordering::Relaxed);
    for _ in 1..LOCAL_OVERRUN_BUFFERS {
        render(&mut mixers, true);
    }
    assert_eq!(stops_and_steps(&mut mixers, &told), [], "seven buffers over");
    render(&mut mixers, true);
    assert_eq!(stops_and_steps(&mut mixers, &told), [FromSound::LocalOverrun { channel: OTHER_VIEW, count: 1 }], "the eighth, with an underrun among them");
    assert_eq!(mixers.channels.get(&OTHER_VIEW).unwrap().locals.open(), 0);
    assert_eq!(mixers.channels.get(&VIEW).unwrap().locals.open(), 1, "the view within its share plays on");
}

/// DEC-7605: an instrument process that ends (or breaks a bound, or stops
/// answering) fails the link for good. The view's local sounds are
/// stopped and it is told once, as for an overrun (RULE-62); no request
/// is written again, and every later buffer is silence at once.
#[test]
fn a_lost_instrument_process_stops_the_views_local_sounds_once() {
    let (mut mixers, told) = unlinked();
    // An instrument process that makes the instrument, then ends at the
    // first block asked of it.
    let (requests, replies) = scripted(|_| Duration::ZERO, |_| None);
    mixers.attach(VIEW, Link::new(requests, replies, Deadlines::PATIENT));
    let mixers = Mutex::new(mixers);
    start(&mixers, FAMILIES[0].1, FAMILIES[0].2);
    buffer(&mixers, BUFFER);
    midi(&mixers, NOTE_ON, MIDDLE_C, 127);
    let started = Instant::now();
    for _ in 0..8 {
        assert!(buffer(&mixers, BUFFER).iter().all(|&sample| sample == 0));
    }
    assert!(started.elapsed() < Deadlines::PATIENT.block.unwrap(), "no buffer waited for a block from a process that is gone");
    let stopped = overruns(&mut mixers.lock().unwrap(), &told);
    assert_eq!(stopped, [FromSound::LocalOverrun { channel: VIEW, count: 1 }], "the view is told once");
    assert_eq!(mixers.lock().unwrap().locals_open(), 0, "its local sound ended");
}

/// What a scripted instrument process saw of one render request: its tap
/// mask, and the newest tap sample of each channel it carried.
type Seen = (u8, [Option<i16>; TAP_CHANNELS]);

/// An instrument process that makes every start and answers every block
/// with silence and the masks `masks`, telling `seen` what each render
/// request carried: the sound helper's ends of its two pipes.
fn scripted_effect(masks: ChannelMasks, seen: SyncSender<Seen>) -> (PipeWriter, PipeReader) {
    scripted(
        |_| Duration::ZERO,
        move |render| {
            let newest = core::array::from_fn(|channel| render.taps.channel(channel, render.samples).last().copied());
            let _ = seen.try_send((render.taps.mask, newest));
            let mut block = Block::silent(render.sequence, render.samples);
            block.masks = masks;
            Some(block)
        },
    )
}

/// What one scripted instrument process heard of a render request: the
/// MIDI messages it carried and every tap sample.
type Heard = (Vec<[u8; 3]>, Vec<i16>);

/// An instrument process that makes every start and answers every block
/// with silence and an effect's masks asking for channel 0's taps, telling
/// `heard` the MIDI messages and the tap samples of every render request:
/// the sound helper's ends of its two pipes.
fn listening_instruments(heard: SyncSender<Heard>) -> (PipeWriter, PipeReader) {
    scripted(
        |_| Duration::ZERO,
        move |render| {
            let messages = render
                .placed
                .iter()
                .filter_map(|placed| match &placed.message {
                    Message::Channel(message) => Some(*message),
                    Message::SystemExclusive(_) => None,
                })
                .collect();
            let taps = (0..TAP_CHANNELS).flat_map(|channel| render.taps.channel(channel, render.samples).to_vec()).collect();
            let _ = heard.try_send((messages, taps));
            let mut block = Block::silent(render.sequence, render.samples);
            block.masks = ChannelMasks { reads: 0b0001, take: 0 };
            Some(block)
        },
    )
}

/// The requests of a strip's first step: a block, the mixer's look-ahead
/// past it, and the block asked ahead (TODO-8086), all before the mixer's
/// first pull.
const FIRST_STEP_REQUESTS: usize = 3;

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
    apply(&mixers, VIEW, Audio::Start { channel: 0, sound: source, gain: 100, fade_ms: 5, looped: true, duck_percent: 100, after_current: false, at: 0 });
    let start = LocalStart { sound: SOUND, family: tapeecho, variant: 0, option: 0, split: 0, gain: 100, fade_ms: 5, duck_percent: 100, setup: Vec::new() };
    apply(&mixers, VIEW, Audio::Local { channel: EFFECT_VOICE, device: 0, at: 0, start });
    let mut last = Vec::new();
    for _ in 0..8 {
        last = buffer(&mixers, BUFFER);
    }
    (seen.try_iter().collect(), last)
}

/// TODO-7796 step 3 (effects.md section 2, the engine's DEC-7022 item 1):
/// an effect's first step's requests carry no taps, the mixer having
/// pulled nothing yet (its first request, the look-ahead's and the block
/// ahead's); every
/// later one carries
/// exactly the channels its last block asked for that lie below its own
/// (channel 0 with its level, channel 1 silent), never its own or a higher
/// one; and the channels it takes are left out of the mix, so that with
/// its own block silent the steady source on channel 0 is no longer
/// heard, and heard again when it takes nothing. Fails on the code before
/// it, which carried no taps and took nothing.
#[test]
fn an_effect_is_given_the_taps_below_it_that_it_asked_for_and_takes_what_it_says() {
    let (seen, kept) = play_under_an_effect(RATE, 0);
    assert_eq!(seen[..FIRST_STEP_REQUESTS], [(0, [None; TAP_CHANNELS]); FIRST_STEP_REQUESTS], "the first step's blocks carry no taps");
    assert!(seen.len() > FIRST_STEP_REQUESTS, "{seen:?}");
    for &(mask, newest) in &seen[FIRST_STEP_REQUESTS..] {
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
    assert!(seen.len() > FIRST_STEP_REQUESTS, "{seen:?}");
    for &(mask, newest) in &seen[FIRST_STEP_REQUESTS..] {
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
    apply(&mixers, VIEW, Audio::Start { channel: 0, sound, gain: 100, fade_ms: 5, looped: true, duck_percent: 100, after_current: false, at: 0 });
    let setup = vec![0, 0xB0, INPUT_FROM_0, input, 0, 0xB0, TAKE, 1, 0, 0xB0, MIX, MIDDLE];
    let start = LocalStart { sound: SOUND, family: tapeecho, variant: 0, option: 0, split: 0, gain: 100, fade_ms: 5, duck_percent: 100, setup };
    apply(&mixers, VIEW, Audio::Local { channel: EFFECT_VOICE, device: 0, at: 0, start });
    let mut heard = Vec::with_capacity(frames);
    for &pull in pulls.iter().cycle() {
        if heard.len() >= frames {
            break;
        }
        heard.extend(buffer(&mixers, pull.min(frames.saturating_sub(heard.len()))));
    }
    assert_eq!(mixers.lock().unwrap().locals_open(), 1, "the tape echo was made");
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

/// DEC-7773 item 2: two channels' views have two instrument processes, and
/// neither channel's sound reaches the other's. Each view plays a steady
/// level of its own sign on audio channel 0, under a tape echo on channel
/// 1 that asks for channel 0's taps, and sends its echo a note of its own;
/// each instrument process hears its own view's note and level and nothing
/// of the other's. With one instrument process for every view, as before,
/// one process heard both.
#[test]
fn two_channels_views_have_their_own_instrument_processes_and_hear_nothing_of_each_other() {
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
        apply(&mixers, view, Audio::Start { channel: 0, sound: source, gain: 100, fade_ms: 5, looped: true, duck_percent: 100, after_current: false, at: 0 });
        let start = LocalStart { sound: SOUND, family: tapeecho, variant: 0, option: 0, split: 0, gain: 100, fade_ms: 5, duck_percent: 100, setup: Vec::new() };
        apply(&mixers, view, Audio::Local { channel: EFFECT_VOICE, device: 0, at: 0, start });
        apply(&mixers, view, Audio::LocalMidi { channel: EFFECT_VOICE, device: 0, at: 0, status: NOTE_ON, data1: note, data2: 100 });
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
    #[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
    const synth6581: u8 = 12;
    #[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
    const synth8580: u8 = 1;
    // ASID register data (S6581-10 to S6581-13), the bytes after its
    // 0xF0: the identifier and command; the mask of IDs 1, 4 and 5 (voice
    // 1's frequency high byte, attack and decay, sustain and release),
    // none, none, IDs 21 and 22 (the volume and voice 1's control); the
    // high bit of ID 5; the data in ID order, a sawtooth with its gate on.
    let register_data = vec![0x2D, 0x4E, 0x32, 0, 0, 0x03, 0x20, 0, 0, 0, 0x20, 0x00, 0x70, 0x0F, 0x21, 0xF7];
    let (mixers, _told) = mixers();
    start(&mixers, synth6581, synth8580);
    for _ in 0..4 {
        assert!(buffer(&mixers, BUFFER).iter().all(|&sample| sample == 0), "silent before its writes");
    }
    assert_eq!(apply(&mixers, VIEW, Audio::LocalSystemExclusive { channel: VOICE, device: 0, at: 0, bytes: register_data }), None);
    let sounded = (0..20).any(|_| buffer(&mixers, BUFFER).iter().any(|&sample| sample != 0));
    assert!(sounded, "the gated voice sounds");
}

/// TODO-6446: a device the instrument process made but the helper had no
/// room to sound (its pulled ring past what the view may hold, REQ-5524)
/// was dropped with nothing told. It is now told as a start refused, on its
/// audio channel and with its own device number.
#[test]
fn a_device_with_no_room_to_sound_is_told_as_a_start_refused() {
    let (mixers, _told) = mixers();
    let filling = Sound { handle: 9, generation: 1 };
    let share = u32::try_from(protocol::audio::MAX_HELD_SAMPLES).unwrap();
    assert_eq!(apply(&mixers, VIEW, Audio::Define { sound: filling, rate_hz: RATE, samples: share }), None, "the view's whole share");
    let device = 5;
    let voice = VOICE + 1;
    let start = Audio::Local { channel: voice, device, at: 0, start: local_start(FAMILIES[0].1, 0) };
    assert_eq!(apply(&mixers, VIEW, start), Some((voice, device, Refusal::Start)), "the view is told");
}
