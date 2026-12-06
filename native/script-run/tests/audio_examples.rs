//! Script API version 3's audio examples (neoteletext-common's
//! `api/examples/a01` to `a14`, TODO-7831), each run in the standalone
//! runner as JavaScript, and its sound checked in the WAV the runner
//! rendered with the sound helper's own mixer and instrument process: a
//! sound where the example makes one, silence where it does not, and the
//! example's own control making the difference.
//!
//! The runner serves no sound file and no stream (TODO-7650 item B6), so
//! the examples that load one (a02, a05, a11 and a14) wait for ever for
//! their load and sound nothing; they are run to show that nothing
//! faults. The runner has no sound helper to meter, so a watched level,
//! envelope or voice count reads 0.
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

/// Runs `source` for [`TICKS`] ticks with `input`, sound allowed from the
/// start or not, and holds that it ran to its end with nothing uncaught.
fn heard(source: &str, input: Option<&str>, allowed: bool) -> Heard {
    let arguments: &[&str] = if allowed { &["--ticks", TICKS, "--sound-allowed"] } else { &["--ticks", TICKS] };
    let made = run(&Given { arguments, page: Some(source), input, ..Given::default() });
    let log = log(&made);
    assert_eq!(status(&made), Status::Matched, "{log:#?}");
    assert!(!log.iter().any(|line| line.contains("uncaught") || line.contains("Error")), "{log:#?}");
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

/// a12: the vocoder starts; with no stream as its modulator (the runner
/// serves none), its carrier alone is heard as the vocoder passes it, or
/// not at all; either way nothing faults.
#[test]
fn a12_the_vocoder_starts_with_no_stream() {
    let _ = heard(include_str!("pages/audio-examples/a12.js"), Some("30 key a\n"), true);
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
        assert!(heard(source, None, true).silent());
    }
}
