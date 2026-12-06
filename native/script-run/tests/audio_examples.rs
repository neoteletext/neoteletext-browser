//! Script API version 3's audio examples as the central model revises them
//! (neoteletext-common's `api/examples/a01` to `a19` at the branch
//! `audio-model`, DEC-7904, TODO-7831), each run in the standalone runner
//! as JavaScript, and its sound checked in the WAV the runner rendered
//! with the sound helper's own mixer and instrument process: a sound where
//! the example makes one, silence where it does not, and the example's own
//! control making the difference. No example needs a press of the
//! viewer's before it sounds (DEC-7746 item 1).
//!
//! The runner serves no sound file and no stream (TODO-7650 item B6), so
//! the examples that load one (a02, a05, a11 and a14) wait for ever for
//! their load and sound nothing; they are run to show that nothing
//! faults. The runner has no sound helper to meter, so a watched level,
//! envelope or voice count reads 0. a07 and a17 start the CS-80 from its
//! preset tones and a19 gives the DX7 a whole bank: they wait for the
//! engine's gaps M4 and M7 (script-api.md section 3.5.13), and are
//! ignored tests naming them.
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
}

/// Runs `source` for [`TICKS`] ticks with `input`, and holds that it ran
/// to its end with nothing uncaught.
fn heard(source: &str, input: Option<&str>) -> Heard {
    let arguments: &[&str] = &["--ticks", TICKS];
    let made = run(&Given { arguments, page: Some(source), input, ..Given::default() });
    let log = log(&made);
    assert_eq!(status(&made), Status::Matched, "{log:#?}");
    assert!(!log.iter().any(|line| line.contains("uncaught") || line.contains("Error")), "{log:#?}");
    let wav = find(&made, SOUND_FILE).unwrap();
    let samples = wav[WAV_HEADER_BYTES..].as_chunks::<2>().0.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
    Heard { samples, log }
}

/// a01: the chip sounds once Space opens the gate of voice 1, written by
/// the SID's own words (S6581-52 as DEC-7904 item 9 amends it); the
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
    let logged: Vec<&String> = gated.log.iter().filter(|line| line.contains(" page log ")).collect();
    assert!(!logged.is_empty() && logged.iter().all(|line| line.ends_with(" 0")), "the runner meters nothing: {logged:?}");
}

/// a03: synth106's held note and synth60's timed one sound at once, their
/// settings given by position name.
#[test]
fn a03_synth106_and_synth60_sound() {
    assert!(heard(include_str!("pages/audio-examples/a03.js"), None).energy(1, 60) > 0);
}

/// a04: synthD sounds while a key of the row is held, and not before.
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

/// a12: the vocoder starts and takes its modulator; with no stream (the
/// runner serves none), its carrier alone is heard as the vocoder passes
/// it, or not at all; either way nothing faults.
#[test]
fn a12_the_vocoder_starts_with_no_stream() {
    let _ = heard(include_str!("pages/audio-examples/a12.js"), Some("30 key a\n"));
}

/// a13: synth303 and synth808 share channel 0 and sound from the first
/// tick, with no press before them (DEC-7904 item 6, DEC-7746 item 1);
/// Escape stops every channel, and the last second is silent.
#[test]
fn a13_two_devices_share_a_channel_and_escape_stops_them() {
    let played = heard(include_str!("pages/audio-examples/a13.js"), Some("150 key Escape\n"));
    assert!(played.energy(1, 60) > 0, "the chain sounds before any input");
    assert_eq!(played.energy(180, 240), 0, "every channel stopped");
}

/// a15: the TB-303's own pattern, with its fill, sounds; Escape stops the
/// sequence and clears what it scheduled, so the last second is all but
/// silent beside the first.
#[test]
fn a15_the_tb303_pattern_sounds_and_escape_clears_it() {
    let played = heard(include_str!("pages/audio-examples/a15.js"), Some("120 key Escape\n"));
    let (before, after) = (played.energy(1, 120), played.energy(180, 240));
    assert!(before > 0 && after.saturating_mul(100) < before, "the pattern holds {before}, the last second {after}");
}

/// a16: the TR-808's pattern with its accent row and swing sounds.
#[test]
fn a16_the_tr808_pattern_sounds() {
    assert!(heard(include_str!("pages/audio-examples/a16.js"), None).energy(1, 60) > 0);
}

/// a18: the SID at 50 frames a second, gated and swept by the page's own
/// player, sounds.
#[test]
fn a18_the_sid_player_sounds() {
    assert!(heard(include_str!("pages/audio-examples/a18.js"), None).energy(1, 60) > 0);
}

/// a07 and a17: the CS-80 started from two of its preset tones, which
/// wait for the families' packers and the preset tones' table (gap M4);
/// a17's ribbon waits for its controller (gap M5) and its key pressure
/// for RULE-21's reader (gap M1). Asked for, they fail at the start.
#[test]
#[ignore = "waits for the engine's gap M4 (the CS-80's preset tones), and a17 for M1 and M5, of script-api.md section 3.5.13"]
fn a07_and_a17_the_cs80_from_its_preset_tones() {
    assert!(heard(include_str!("pages/audio-examples/a07.js"), None).energy(1, 180) > 0);
    assert!(heard(include_str!("pages/audio-examples/a17.js"), None).energy(1, 60) > 0);
}

/// a19: a DX7 32-voice bank fetched and given whole to the device, which
/// waits for messages up to the family's largest (gap M7). The bank
/// served is 32 voices of zeros named VOICE 1 to VOICE 32, in S7-41's
/// form. Asked for, it fails.
#[test]
#[ignore = "waits for the engine's gap M7 (a synth7 bank given to a device) of script-api.md section 3.5.13"]
fn a19_the_dx7_plays_from_its_bank() {
    // S7-41: F0 43 0n 09 20 00, 32 packed voices of 128 bytes, the
    // checksum, F7; a voice's name is its last ten bytes.
    const VOICES: usize = 32;
    const PACKED_VOICE_BYTES: usize = 128;
    const NAME_BYTES: usize = 10;
    let mut data = vec![0_u8; VOICES * PACKED_VOICE_BYTES];
    for voice in 0..VOICES {
        let name = format!("{:<10}", format!("VOICE {}", voice + 1));
        let end = (voice + 1) * PACKED_VOICE_BYTES;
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
}

/// a02, a05, a11 and a14 load a sound file, which the runner does not
/// serve (TODO-7650 item B6): they run with nothing uncaught, and sound
/// nothing.
#[test]
fn the_examples_that_load_a_file_wait_for_it_and_fault_nothing() {
    for source in [
        include_str!("pages/audio-examples/a02.js"),
        include_str!("pages/audio-examples/a05.js"),
        include_str!("pages/audio-examples/a11.js"),
        include_str!("pages/audio-examples/a14.js"),
    ] {
        assert!(heard(source, None).silent());
    }
}
