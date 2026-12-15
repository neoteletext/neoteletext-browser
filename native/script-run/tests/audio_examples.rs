//! Script API version 3's audio examples as the central model revises them
//! (neoteletext-common's `api/examples/a01` to `a19` at the branch
//! `audio-model`, DEC-7904, TODO-7831), each run in the standalone runner
//! as JavaScript, and its sound checked in the WAV the runner rendered
//! with the sound helper's own mixer and instrument process: a sound where
//! the example makes one, silence where it does not, and the example's own
//! control making the difference. No example needs a press of the
//! viewer's before it sounds (DEC-7746 item 1).
//!
//! The examples that load a sound file or play a stream (a02, a05, a11,
//! a12 and a14) are given the files beside them in `pages/audio-examples/`,
//! which the runner serves as the trusted core and the fetcher would
//! (TODO-7650 step B6). The runner's mixer meters what it renders, as
//! the sound helper does, so a watched level, envelope or voice count
//! follows the sound tick by tick (TODO-7991).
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
//!
//! a07 and a17 start synth80 from its preset tones (gap M4), a17 moves
//! its ribbon (gap M5), and a19 gives synth7 a whole bank (gap M7).
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::arithmetic_side_effects, reason = "tests")]

mod common;

use std::fmt::Write as _;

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

    /// The values the page logged after `label` each tick, by tick.
    fn logged(&self, label: &str) -> Vec<(usize, i32)> {
        let marker = format!(" page log {label}");
        self.log
            .iter()
            .filter_map(|line| {
                let (tick, rest) = line.split_once(' ')?;
                let value = rest.strip_prefix(marker.trim_start())?.trim();
                Some((tick.parse().ok()?, value.parse().ok()?))
            })
            .collect()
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

/// Runs `source` for [`TICKS`] ticks with `input`, and holds that it ran
/// to its end with nothing uncaught.
fn heard(source: &str, input: Option<&str>) -> Heard {
    let heard = heard_with(source, input, FILES);
    assert!(!heard.log.iter().any(|line| line.contains("uncaught") || line.contains("Error")), "{:#?}", heard.log);
    heard
}

/// [`heard`], with the channel's files `files`, and whatever the script
/// logs.
fn heard_with(source: &str, input: Option<&str>, files: &[(&str, &[u8])]) -> Heard {
    let arguments: &[&str] = &["--ticks", TICKS];
    let made = run(&Given { arguments, page: Some(source), input, files, ..Given::default() });
    let log = log(&made);
    assert_eq!(status(&made), Status::Matched, "{log:#?}");
    let wav = find(&made, SOUND_FILE).unwrap();
    let samples = wav[WAV_HEADER_BYTES..].as_chunks::<2>().0.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
    Heard { samples, log }
}

/// a01: the chip sounds once Space opens the gate of voice 1, written by
/// synth6581's own words (S6581-52 as DEC-7904 item 9 amends it); the
/// volume register's write alone moves the output's level, as the chip's
/// own volume register does, so without the gate there is that step and
/// no tone.
#[test]
fn a01_the_chip_sounds_from_its_own_words() {
    let source = include_str!("pages/audio-examples/a01.js");
    let ungated = heard(source, None);
    let gated = heard(source, Some("10 keydown \\s\n120 keyup \\s\n"));
    let (tone, step) = (gated.energy(12, 120), ungated.energy(12, 120));
    assert!(tone > step.saturating_mul(10), "the gated voice holds {tone}, the chip ungated {step}");
    // The envelope's level, as the mixer meters it (TODO-7991): above 0
    // while the gate is open, and 0 with the gate never opened.
    let (open, shut) = (gated.logged(""), ungated.logged(""));
    assert!(open.iter().any(|&(tick, value)| (12..120).contains(&tick) && value > 0), "the gated envelope is metered: {open:?}");
    assert!(!shut.is_empty() && shut.iter().all(|&(_, value)| value == 0), "the closed envelope reads 0: {shut:?}");
}

/// a03: synth106's held note and synth60's timed one sound at once, their
/// settings given by position name.
#[test]
fn a03_synth106_and_synth60_sound() {
    assert!(heard(include_str!("pages/audio-examples/a03.js"), None).energy(1, 60) > 0);
}

/// a04: synthd sounds while a key of the row is held, and not before.
#[test]
fn a04_synthd_sounds_from_the_keys() {
    let source = include_str!("pages/audio-examples/a04.js");
    assert!(heard(source, None).silent(), "no key, no note");
    let played = heard(source, Some("30 keydown z\n31 keydown x\n90 keyup z\n91 keyup x\n"));
    assert_eq!(played.energy(0, 30), 0);
    assert!(played.energy(31, 90) > 0);
}

/// a06: synth8 split, each half addressed by its name, a note on each side.
#[test]
fn a06_synth8_split_sounds() {
    assert!(heard(include_str!("pages/audio-examples/a06.js"), None).energy(1, 60) > 0);
}

/// a08: synth303's line, played step by step from the clock, sounds from
/// the first step.
#[test]
fn a08_synth303_sounds_from_the_clock() {
    assert!(heard(include_str!("pages/audio-examples/a08.js"), None).energy(1, 60) > 0);
}

/// a09: synth808's drums, struck by name on the clock's steps, sound.
#[test]
fn a09_synth808_sounds_from_the_clock() {
    assert!(heard(include_str!("pages/audio-examples/a09.js"), None).energy(1, 60) > 0);
}

/// a10: the tape echo repeats synth7's note after it has ended: with the
/// echo, the second after the note holds more sound than without it.
#[test]
fn a10_the_tape_echo_repeats_the_note() {
    let source = include_str!("pages/audio-examples/a10.js");
    // The same page with no echo started: a stand-in takes its calls.
    let echo_start = source.find("const echo").unwrap();
    let echo_end = echo_start + source[echo_start..].find("});\n").unwrap() + 4;
    let dry_source = format!("{}const echo = {{ set() {{}}, heads() {{}}, silence() {{}} }};\n{}", &source[..echo_start], &source[echo_end..]);
    let wet = heard(source, None);
    let dry = heard(&dry_source, None);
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
    );
    assert!(played.log.iter().any(|line| line.ends_with("runner note stream talk.ttau opened at byte 0")), "{:#?}", played.log);
    assert!(played.energy(40, 190) > 0, "the carrier through the vocoder");
}

/// a13: synth303 and synth808 share channel 0 and sound from the first
/// tick, with no press before them (DEC-7904 item 6, DEC-7746 item 1);
/// Escape stops every channel, and the last second is silent.
#[test]
fn a13_two_devices_share_a_channel_and_escape_stops_them() {
    let played = heard(include_str!("pages/audio-examples/a13.js"), Some("150 key Escape\n"));
    assert!(played.energy(1, 60) > 0, "the chain sounds before any input");
    assert_eq!(played.energy(180, 240), 0, "every channel stopped");
    // The hall's level, as the mixer meters it (TODO-7991): 0 once it is
    // silent. While it sounds its peak, about 52 of 32,768, is under one
    // step of the level (`PEAK_PER_LEVEL`, 128), so it reads 0 then too.
    let hall = played.logged("hall ");
    assert!(hall.iter().filter(|&&(tick, _)| tick >= 181).all(|&(_, value)| value == 0), "the hall reads 0 when silent: {hall:?}");
    assert!(hall.iter().any(|&(tick, _)| tick >= 181), "{hall:?}");
    // Channel 0's level, the synth303 and synth808, watched in the hall's
    // place and logged under the same label: above 0 while they sound.
    let a13 = include_str!("pages/audio-examples/a13.js");
    let chain_watched = a13.replace(r#"nt.sound.channels[2].watch("level")"#, r#"nt.sound.channels[0].watch("level")"#);
    assert_ne!(chain_watched, a13, "the page watches channel 0");
    let chain = heard(&chain_watched, Some("150 key Escape\n")).logged("hall ");
    assert!(chain.iter().any(|&(tick, value)| tick < 150 && value > 0), "channel 0's level is metered while it sounds: {chain:?}");
    assert!(chain.iter().filter(|&&(tick, _)| tick >= 181).all(|&(_, value)| value == 0), "and reads 0 when silent: {chain:?}");
}

/// a15: synth303's own pattern, with its fill, sounds; Escape stops the
/// sequence and clears what it scheduled, so the last second is all but
/// silent beside the first.
#[test]
fn a15_the_synth303_pattern_sounds_and_escape_clears_it() {
    let played = heard(include_str!("pages/audio-examples/a15.js"), Some("120 key Escape\n"));
    let (before, after) = (played.energy(1, 120), played.energy(180, 240));
    assert!(before > 0 && after.saturating_mul(100) < before, "the pattern holds {before}, the last second {after}");
}

/// a16: synth808's pattern with its accent row and swing sounds.
#[test]
fn a16_the_synth808_pattern_sounds() {
    assert!(heard(include_str!("pages/audio-examples/a16.js"), None).energy(1, 60) > 0);
}

/// a18: synth6581 at 50 frames a second, gated and swept by the page's own
/// player, sounds.
#[test]
fn a18_the_synth6581_player_sounds() {
    assert!(heard(include_str!("pages/audio-examples/a18.js"), None).energy(1, 60) > 0);
}

/// a07 and a17: synth80 started from two of its preset tones (S80-42,
/// gap M4) sounds; a17's key pressure (gap M1) and ribbon (S80-48, gap
/// M5) are taken, and S swaps a07's second tone for another preset.
#[test]
fn a07_and_a17_synth80_from_its_preset_tones() {
    let unswapped = heard(include_str!("pages/audio-examples/a07.js"), None);
    let swapped = heard(include_str!("pages/audio-examples/a07.js"), Some("60 key s\n"));
    assert!(unswapped.energy(1, 180) > 0);
    assert!(swapped.energy(61, 180) > 0, "the preset tone swapped");
    // Tone II is heard only once MIX I-II leaves channel I alone, so the
    // swap must change the samples after it (TODO-7989).
    let after = 61 * SAMPLES_PER_TICK..180 * SAMPLES_PER_TICK;
    assert!(unswapped.samples.get(after.clone()) != swapped.samples.get(after), "S's swap of tone II is heard");
    assert!(heard(include_str!("pages/audio-examples/a17.js"), None).energy(1, 60) > 0);
}

/// a19: a synth7 32-voice bank fetched and given whole to the device (gap
/// M7) is the bank its programs choose among: voice 1 sounds. The bank
/// served is 32 voices named VOICE 1 to VOICE 32, in S7-41's form, each
/// six carriers at full level; a device with no bank plays the default
/// voice, so the first program of a bank of silent voices is silent.
#[test]
fn a19_synth7_plays_from_its_bank() {
    assert!(a19_with(PACKED_SINE).energy(30, 120) > 0, "voice 1 of the bank sounds");
    assert!(a19_with(PACKED_SILENT).silent(), "voice 1 of a bank of silent voices");
}

/// S7-41's packed voice (the table of the instrument synth7 models, 128 bytes): each operator's
/// 17 bytes, operator 6 first (four rates, four levels, break point, two
/// depths, the curves, rate scaling and detune, the two sensitivities,
/// output level, mode and coarse frequency, fine frequency), then the
/// pitch envelope's four rates and four levels, algorithm, feedback and
/// sync, the LFO's five bytes, transpose and the name. Here every operator
/// at rate 99, levels 99, 99, 99 and 0, output level 99 and ratio 1, under
/// algorithm 32 (stored 31: all six carriers), transpose 24 (none).
const PACKED_SINE: [u8; 118] = {
    const OPERATOR: [u8; 17] = [99, 99, 99, 99, 99, 99, 99, 0, 0, 0, 0, 0, 7 << 3, 0, 99, 1 << 1, 0];
    let mut voice = [0_u8; 118];
    let mut place = 0;
    while place < 102 {
        voice[place] = OPERATOR[place % 17];
        place += 1;
    }
    // Pitch envelope: rates 99, levels 50 (no movement); algorithm 32;
    // LFO speed 35, its wave a triangle; transpose 24.
    let tail = [99, 99, 99, 99, 50, 50, 50, 50, 31, 1 << 3, 35, 0, 0, 0, 0, 24];
    let mut at = 0;
    while at < tail.len() {
        voice[102 + at] = tail[at];
        at += 1;
    }
    voice
};
/// The same voice with every operator's output level 0.
const PACKED_SILENT: [u8; 118] = {
    let mut voice = PACKED_SINE;
    let mut operator = 0;
    while operator < 6 {
        voice[operator * 17 + 14] = 0;
        operator += 1;
    }
    voice
};

/// a19 run with a bank of 32 voices `voice`, named VOICE 1 to VOICE 32.
fn a19_with(voice: [u8; 118]) -> Heard {
    // S7-41: F0 43 0n 09 20 00, 32 packed voices of 128 bytes, the
    // checksum, F7; a voice's name is its last ten bytes.
    const VOICES: usize = 32;
    const PACKED_VOICE_BYTES: usize = 128;
    const NAME_BYTES: usize = 10;
    let mut data = vec![0_u8; VOICES * PACKED_VOICE_BYTES];
    for one in 0..VOICES {
        let name = format!("{:<10}", format!("VOICE {}", one + 1));
        let end = (one + 1) * PACKED_VOICE_BYTES;
        data[end - PACKED_VOICE_BYTES..end - NAME_BYTES].copy_from_slice(&voice);
        data[end - NAME_BYTES..end].copy_from_slice(name.as_bytes());
    }
    let sum = data.iter().fold(0_u8, |sum, byte| sum.wrapping_add(*byte));
    let mut bank = vec![0xF0, 0x43, 0x00, 0x09, 0x20, 0x00];
    bank.extend(&data);
    bank.extend([sum.wrapping_neg() & 0x7F, 0xF7]);
    let body = bank.iter().fold(String::new(), |mut body, byte| {
        write!(body, "\\x{byte:02X}").expect("a String takes any text");
        body
    });
    let network = format!("request fetch GET https://channel.test/banks/brass.syx\n+1 head 200\n+1 body {body}\n+1 end\n");
    let made = run(&Given {
        arguments: &["--ticks", TICKS, "--network", "mock", "table"],
        page: Some(include_str!("pages/audio-examples/a19.js")),
        network: Some(&network),
        ..Given::default()
    });
    let log = log(&made);
    assert_eq!(status(&made), Status::Matched, "{log:#?}");
    assert!(!log.iter().any(|line| line.contains("uncaught") || line.contains("Error")), "{log:#?}");
    assert!(log.iter().any(|line| line.ends_with("1 VOICE 1   ")), "the names are listed from the dump: {log:#?}");
    let wav = find(&made, SOUND_FILE).unwrap();
    let samples = wav[WAV_HEADER_BYTES..].as_chunks::<2>().0.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
    Heard { samples, log }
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
        let played = heard(source, None);
        assert!(played.log.iter().any(|line| line.ends_with(&format!("runner note sound file {file} loaded"))), "{file}: {:#?}", played.log);
        assert!(played.energy(0, 240) > 0, "{file}: no sound");
        let missing = heard_with(source, None, &[]);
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
    let played = heard(include_str!("pages/audio-examples/a14.js"), None);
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
    let made = run(&Given { arguments: &["--ticks", "600"], page: Some(source), files: FILES, ..Given::default() });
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
