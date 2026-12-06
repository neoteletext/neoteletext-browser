//! Script API version 3's audio examples (neoteletext-common's
//! `api/examples/a01` to `a14`, TODO-7831), each run in the standalone
//! runner as JavaScript, and its sound checked in the WAV the runner
//! rendered with the sound helper's own mixer and instrument process: a
//! sound where the example makes one, silence where it does not, and the
//! example's own control making the difference.
//!
//! The examples that load a sound file or play a stream (a02, a05, a11,
//! a12 and a14) are given the files beside them in `pages/audio-examples/`,
//! which the runner serves as the trusted core and the fetcher would
//! (TODO-7650 step B6). The runner has no sound helper to meter, so a
//! watched level, envelope or voice count reads 0.
//!
//! # The sound files
//!
//! Each is small, made for these tests with the engine's `neottx sound`
//! (with its variants) and ffmpeg's Opus encoder, at 48 kHz mono, 16
//! kbit/s at a constant rate, in 20-millisecond frames (`ffmpeg -f lavfi -i
//! sine=frequency=F:duration=D -ac 1 -ar 48000 -c:a libopus -b:a 16k -vbr off
//! -frame_duration 20`):
//!
//! | File | Holds | Made by |
//! |---|---|---|
//! | `synth7-bank.ttau` | the bank `synth7 patches` and the local `synth7` | the audio demonstration channel's `synth7-keyboard.ttau` |
//! | `synth53-banks.ttau` | the bank `synth52 bank` and the local `synth52` | `neottx sound pack --bank "synth52 bank=synth52,IMAGE" --local "synth52=synth52,synth52 bank,EMPTY"`, the image the audio demonstration's `synth53-patches.ttau` holds for synth52 |
//! | `voice.ttau` | the Opus sound `hello`: 440 Hz for one second | `neottx sound pack` |
//! | `jingles.ttau` | the Opus sound `start`: 660 Hz for half a second | `neottx sound pack` |
//! | `radio.ttau` | a stream: 330 Hz for eight seconds | `neottx sound stream --label Radio` |
//! | `talk.ttau` | a stream: 220 Hz for four seconds | `neottx sound stream --label Talk` |
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::arithmetic_side_effects, reason = "tests")]

mod common;

use common::{Given, log, run, status};
use script_run::Status;
use script_run::blobs::find;
use script_run::run::SOUND_FILE;

/// The bytes of the WAV file's header before its samples.
const WAV_HEADER_BYTES: usize = 44;
/// Samples a tick at 48 kHz and 60 ticks a second.
const SAMPLES_PER_TICK: usize = 800;
/// A run's ticks: four seconds.
const TICKS: &str = "240";

/// One run of an example: its samples and its log.
struct Heard {
    samples: Vec<i16>,
    log: Vec<String>,
}

impl Heard {
    /// The energy of the samples of ticks `from` to `to`.
    fn energy(&self, from: usize, to: usize) -> u64 {
        let samples = self.samples.get(from * SAMPLES_PER_TICK..(to * SAMPLES_PER_TICK).min(self.samples.len())).unwrap_or_default();
        samples.iter().map(|&sample| u64::from(sample.unsigned_abs()).pow(2)).sum()
    }

    fn silent(&self) -> bool {
        self.samples.iter().all(|&sample| sample == 0)
    }
}

/// The channel's sound files and streams the examples load and play.
const FILES: &[(&str, &[u8])] = &[
    ("synth7-bank.ttau", include_bytes!("pages/audio-examples/synth7-bank.ttau")),
    ("synth53-banks.ttau", include_bytes!("pages/audio-examples/synth53-banks.ttau")),
    ("voice.ttau", include_bytes!("pages/audio-examples/voice.ttau")),
    ("jingles.ttau", include_bytes!("pages/audio-examples/jingles.ttau")),
    ("radio.ttau", include_bytes!("pages/audio-examples/radio.ttau")),
    ("talk.ttau", include_bytes!("pages/audio-examples/talk.ttau")),
];

/// Runs `source` for [`TICKS`] ticks with `input`, sound allowed from the
/// start or not, and holds that it ran to its end with nothing uncaught.
fn heard(source: &str, input: Option<&str>, allowed: bool) -> Heard {
    let heard = heard_with(source, input, allowed, FILES);
    assert!(!heard.log.iter().any(|line| line.contains("uncaught") || line.contains("Error")), "{:#?}", heard.log);
    heard
}

/// [`heard`], with the channel's files `files`, and whatever the script
/// logs.
fn heard_with(source: &str, input: Option<&str>, allowed: bool, files: &[(&str, &[u8])]) -> Heard {
    let arguments: &[&str] = if allowed { &["--ticks", TICKS, "--sound-allowed"] } else { &["--ticks", TICKS] };
    let made = run(&Given { arguments, page: Some(source), input, files, ..Given::default() });
    let log = log(&made);
    assert_eq!(status(&made), Status::Matched, "{log:#?}");
    let wav = find(&made, SOUND_FILE).unwrap();
    let samples = wav[WAV_HEADER_BYTES..].as_chunks::<2>().0.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
    Heard { samples, log }
}

/// a01: the chip sounds once Space writes the gate of voice 1; the
/// register writes before it set the pitch and the envelope, and the
/// volume register's write alone moves the output's level, as the
/// chip's own volume register does (the step a sample player uses), so
/// without the gate there is that step and no tone.
#[test]
fn a01_the_chip_sounds_from_its_register_writes() {
    let source = include_str!("pages/audio-examples/a01.js");
    let ungated = heard(source, None, true);
    let gated = heard(source, Some("10 keydown \\s\n120 keyup \\s\n"), true);
    let (tone, step) = (gated.energy(12, 120), ungated.energy(12, 120));
    assert!(tone > step.saturating_mul(10), "the gated voice holds {tone}, the chip ungated {step}");
    let logged: Vec<&String> = gated.log.iter().filter(|line| line.contains(" page log ")).collect();
    assert!(!logged.is_empty() && logged.iter().all(|line| line.ends_with(" 0")), "the runner meters nothing: {logged:?}");
}

/// a03: synth106's held note and synth60's timed one sound at once.
#[test]
fn a03_synth106_and_synth60_sound() {
    let played = heard(include_str!("pages/audio-examples/a03.js"), None, true);
    assert!(played.energy(1, 60) > 0);
}

/// a04: synthD sounds while a key of the row is held, and not before.
#[test]
fn a04_synthd_sounds_from_the_keys() {
    let source = include_str!("pages/audio-examples/a04.js");
    assert!(heard(source, None, true).silent(), "no key, no note");
    let played = heard(source, Some("30 keydown z\n31 keydown x\n90 keyup z\n91 keyup x\n"), true);
    assert_eq!(played.energy(0, 30), 0);
    assert!(played.energy(31, 90) > 0);
}

/// a06: synth8 split, a note on each side of the split.
#[test]
fn a06_synth8_split_sounds() {
    assert!(heard(include_str!("pages/audio-examples/a06.js"), None, true).energy(1, 60) > 0);
}

/// a07: synth80's inline patch is taken and its chord sounds; the field
/// it watches is named from `nt.sound.kinds`.
#[test]
fn a07_synth80_sounds_with_its_inline_patch() {
    let played = heard(include_str!("pages/audio-examples/a07.js"), None, true);
    assert!(played.energy(1, 180) > 0);
    assert!(!played.log.is_empty(), "the field is watched and logged");
}

/// a08: synth303's line sounds from the first step.
#[test]
fn a08_synth303_sounds() {
    assert!(heard(include_str!("pages/audio-examples/a08.js"), None, true).energy(1, 60) > 0);
}

/// a09: synth808's pattern sounds.
#[test]
fn a09_synth808_sounds() {
    assert!(heard(include_str!("pages/audio-examples/a09.js"), None, true).energy(1, 60) > 0);
}

/// a10: the tape echo repeats synth7's note after it has ended: with the
/// echo, the second after the note holds more sound than without it.
#[test]
fn a10_the_tape_echo_repeats_the_note() {
    let source = include_str!("pages/audio-examples/a10.js");
    // The same page with no echo started: a stand-in takes its calls.
    let echo_start = source.find("const echo").unwrap();
    let echo_end = echo_start + source[echo_start..].find("});\n").unwrap() + 4;
    let dry_source = format!("{}const echo = {{ set() {{}}, clear() {{}} }};\n{}", &source[..echo_start], &source[echo_end..]);
    let wet = heard(source, None, true);
    let dry = heard(&dry_source, None, true);
    assert!(wet.energy(1, 20) > 0 && dry.energy(1, 20) > 0, "the note sounds in both");
    let (wet_after, dry_after) = (wet.energy(60, 120), dry.energy(60, 120));
    assert!(wet_after > dry_after * 2, "after the note, the echo holds {wet_after}, the dry sound {dry_after}");
}

/// a12: the vocoder takes the stream `talk.ttau` on channel 0 as its
/// modulator; a key plays its carrier through it, so it sounds once the
/// key is down, and the stream is opened from its start.
#[test]
fn a12_the_vocoder_sounds_with_its_stream() {
    let played = heard(
        include_str!("pages/audio-examples/a12.js"),
        Some(
            "30 keydown a
200 keyup a
",
        ),
        true,
    );
    assert!(played.log.iter().any(|line| line.ends_with("runner note stream talk.ttau opened at byte 0")), "{:#?}", played.log);
    assert!(played.energy(40, 190) > 0, "the carrier through the vocoder");
}

/// a13: the chain sounds, and Escape stops every channel: the last
/// second is silent. Before the viewer has acted, the starts wait and
/// the bass's note, asked at once, does nothing (section 3.5.1), so the
/// chain, started when the viewer acts, has nothing to sound.
#[test]
fn a13_the_chain_sounds_and_escape_stops_it() {
    let source = include_str!("pages/audio-examples/a13.js");
    let played = heard(source, Some("150 key Escape\n"), true);
    assert!(played.energy(1, 60) > 0);
    assert_eq!(played.energy(180, 240), 0, "every channel stopped");
    assert!(heard(source, Some("10 key Enter\n"), false).silent(), "the note asked before the press did nothing");
}

/// a02, a05, a11 and a14 load a sound file, which the runner serves from
/// the channel's files as the browser's fetcher does (TODO-7650 step
/// B6): each is loaded, and each sounds. Without the file, the load fails
/// and the example is silent.
#[test]
fn the_examples_that_load_a_file_sound() {
    for (source, file) in [
        (include_str!("pages/audio-examples/a02.js"), "synth7-bank.ttau"),
        (include_str!("pages/audio-examples/a05.js"), "synth53-banks.ttau"),
        (include_str!("pages/audio-examples/a11.js"), "voice.ttau"),
        (include_str!("pages/audio-examples/a14.js"), "jingles.ttau"),
    ] {
        let played = heard(source, None, true);
        assert!(played.log.iter().any(|line| line.ends_with(&format!("runner note sound file {file} loaded"))), "{file}: {:#?}", played.log);
        assert!(played.energy(0, 240) > 0, "{file}: no sound");
        let missing = heard_with(source, None, true, &[]);
        assert!(missing.silent(), "{file}: sound with no file");
        assert!(missing.log.iter().any(|line| line.ends_with(&format!("runner note sound file {file} not given: Status"))), "{file}: {:#?}", missing.log);
    }
}

/// a14 plays its jingle from the loaded file, and the stream `radio.ttau`
/// from the clock's place: the run's fixed clock puts it 6.26 seconds into
/// the 8.02-second stream, so it sounds for 1.76 seconds, past the end of
/// the half-second jingle (30 ticks), and is silent once it has ended.
#[test]
fn a14_plays_the_stream_beside_the_jingle() {
    let played = heard(include_str!("pages/audio-examples/a14.js"), None, true);
    assert!(played.log.iter().any(|line| line.ends_with("runner note stream radio.ttau opened at byte 0")), "{:#?}", played.log);
    assert!(played.energy(45, 100) > 0, "the stream, after the jingle");
    assert_eq!(played.energy(130, 240), 0, "the stream has ended");
}

/// A stream opened from its start is heard from its first block, when it
/// is opened, and for its whole length: `radio.ttau` is 401 blocks of 20
/// milliseconds, 8.02 seconds, of a 330 Hz tone. The page opens it at its
/// first step, and its bytes are served within that step.
///
/// Before (TODO-7928), the decoder pushed the stream's first 600
/// milliseconds and only then played it, and the receiver, which joins a
/// live sound at its newest block, began at the last of them: the tone
/// was heard about 0.45 seconds late and 0.6 seconds short.
#[test]
fn a_stream_is_heard_from_its_first_block_for_its_whole_length() {
    /// The stream's length: 401 blocks of 960 samples.
    const STREAM_SAMPLES: usize = 401 * 960;
    /// One block, the tolerance: an Opus frame of 20 milliseconds.
    const BLOCK_SAMPLES: usize = 960;
    /// A sample louder than -60 dBFS is heard (the runner's own rule for
    /// silence, `SILENCE_PEAK`).
    const HEARD: u16 = 32;
    let source = r#"/*! nt {"api": 3, "stream": true} */
nt.sound.stream(1, "radio.ttau");
"#;
    let made = run(&Given { arguments: &["--ticks", "600", "--sound-allowed"], page: Some(source), files: FILES, ..Given::default() });
    let log = log(&made);
    assert_eq!(status(&made), Status::Matched, "{log:#?}");
    let wav = find(&made, SOUND_FILE).unwrap();
    let samples: Vec<i16> = wav[WAV_HEADER_BYTES..].as_chunks::<2>().0.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
    let first = samples.iter().position(|sample| sample.unsigned_abs() > HEARD).unwrap();
    let last = samples.iter().rposition(|sample| sample.unsigned_abs() > HEARD).unwrap();
    assert!(first < SAMPLES_PER_TICK + BLOCK_SAMPLES, "the tone began at sample {first}, not at the first step");
    let heard = last + 1 - first;
    assert!(heard.abs_diff(STREAM_SAMPLES) <= BLOCK_SAMPLES, "the tone was heard for {heard} samples, not the stream's {STREAM_SAMPLES}");
}
