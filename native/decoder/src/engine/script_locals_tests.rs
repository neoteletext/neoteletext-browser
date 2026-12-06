//! A script's local sounds and watch lists as the decoder carries them
//! out (script-api.md version 3, sections 3.5.2 to 3.5.9; TODO-7831): a
//! child of `engine` so that the tests reach its receiver's state.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, reason = "tests")]

use super::*;
use neoteletext_rules::table::{CLASS_NOTE, SOUND_LOCAL, SOUND_PLAYING, SPACE_SOUND, SPACE_SYNTH};
use protocol::audio::Audio;
use protocol::script::batch::{SoundOperation, WatchItem, WatchTarget};
use protocol::script::{ContextId, Refusal, SoundReport};

/// The open page the operations are for.
const PAGE: u16 = 0x100;
/// synth7's code, synthD's, synth53's, and the hall reverb's.
const SYNTH7: u8 = 13;
const SYNTHD: u8 = 15;
const SYNTH53: u8 = 16;
const HALL_REVERB: u8 = 23;
/// A note on, on MIDI channel 1, and the key it presses.
const NOTE_ON: u8 = 0x90;
const KEY: u8 = 60;

fn start(local: u16, channel: u8, code: u8) -> SoundOperation {
    SoundOperation::LocalStart {
        context: ContextId::Page,
        local,
        channel,
        code,
        variant: 0,
        gain: 100,
        fade_ms: neoteletext_audio::MIN_FADE_MS,
        duck: 0,
        option: 0,
        split: 0,
        setup: Vec::new(),
    }
}

fn apply(engine: &mut Engine, operations: &[SoundOperation]) -> Vec<Audio> {
    engine.script_sound(PAGE, operations, &|_| 0);
    engine.take_sounds()
}

/// A start reaches the sound helper as a page's local sound, and its
/// messages as that sound's; a message to a local id no script holds, or
/// one the family does not take, sends nothing.
#[test]
fn a_local_sound_starts_and_takes_only_its_familys_messages() {
    let mut engine = Engine::new();
    let started = apply(&mut engine, &[start(7, 1, SYNTH7)]);
    assert!(matches!(started.as_slice(), [Audio::Local { channel: 1, start }] if start.family == SYNTH7), "{started:?}");
    let note = apply(&mut engine, &[SoundOperation::Midi { local: 7, status: NOTE_ON, data1: KEY, data2: 100 }]);
    assert_eq!(note, vec![Audio::LocalMidi { channel: 1, status: NOTE_ON, data1: KEY, data2: 100 }]);
    assert_eq!(apply(&mut engine, &[SoundOperation::Midi { local: 8, status: NOTE_ON, data1: KEY, data2: 100 }]), Vec::new(), "a foreign local id");
    // synth7 takes no ASID register data.
    let register_data = SoundOperation::SystemExclusive { local: 7, bytes: vec![0x2D, 0x4E, 0, 0, 0, 0, 0xF7] };
    assert_eq!(apply(&mut engine, &[register_data]), Vec::new(), "a message the family refuses");
    // A stop of the channel ends it: its id is no longer live.
    assert_ne!(apply(&mut engine, &[SoundOperation::Stop { channel: 1, fade_ms: neoteletext_audio::MIN_FADE_MS }]), Vec::new());
    assert_eq!(apply(&mut engine, &[SoundOperation::Midi { local: 7, status: NOTE_ON, data1: KEY, data2: 100 }]), Vec::new());
}

/// Section 3.5.2 and EFX-9: a third instrument at once is refused, and
/// told as a refused start (event 25); an effect is not counted.
#[test]
fn a_start_past_the_instruments_at_once_is_refused_and_an_effect_is_not_counted() {
    let mut engine = Engine::new();
    let _ = apply(&mut engine, &[start(1, 0, SYNTH7), start(2, 1, SYNTHD)]);
    assert_eq!(apply(&mut engine, &[start(3, 2, SYNTH53)]), Vec::new());
    assert_eq!(engine.script_sound_state().take_refusals(usize::MAX), vec![SoundReport::Refused { channel: 2, local: 3, what: Refusal::Start }]);
    let effect = apply(&mut engine, &[start(4, 2, HALL_REVERB)]);
    assert!(matches!(effect.as_slice(), [Audio::Local { channel: 2, start }] if start.family == HALL_REVERB), "{effect:?}");
}

/// Section 3.5.7: a watch list's values are read as RULE-27 and RULE-28
/// read them, of a channel or of a local sound by its id; when the
/// scripts stop for good, what they played is stopped and nothing of
/// theirs is watched.
#[test]
fn watched_values_are_read_as_the_rules_read_them_until_the_scripts_stop() {
    let mut engine = Engine::new();
    let items = vec![
        WatchItem { target: WatchTarget::Channel(1), space: SPACE_SOUND, b: SOUND_PLAYING, c: 0, d: 0 },
        WatchItem { target: WatchTarget::Channel(1), space: SPACE_SOUND, b: SOUND_LOCAL, c: 0, d: 0 },
        WatchItem { target: WatchTarget::Local(7), space: SPACE_SYNTH, b: 0, c: CLASS_NOTE.into(), d: KEY.into() },
        WatchItem { target: WatchTarget::Local(9), space: SPACE_SYNTH, b: 0, c: CLASS_NOTE.into(), d: KEY.into() },
    ];
    let _ = apply(&mut engine, &[SoundOperation::Watch { context: ContextId::Page, items }]);
    assert_eq!(engine.script_audio_values(ContextId::Page).unwrap().values, vec![0, 0, 0, 0]);
    assert_eq!(engine.script_audio_values(ContextId::Channel), None, "the channel context watches nothing");
    let _ = apply(&mut engine, &[start(7, 1, SYNTH7), SoundOperation::Midi { local: 7, status: NOTE_ON, data1: KEY, data2: 100 }]);
    assert_eq!(engine.script_audio_values(ContextId::Page).unwrap().values, vec![1, 1, 1, 0], "a local id no script holds reads nothing");
    engine.script_sound_stopped();
    let stopped = engine.take_sounds();
    assert!(stopped.iter().any(|audio| matches!(audio, Audio::Stop { channel: 1, .. })), "{stopped:?}");
    assert_eq!(engine.script_audio_values(ContextId::Page), None);
}

/// The fuzz target `batch_sound_section`'s first finding: a local start
/// whose split is no MIDI key (252) was sent, and the trusted core's
/// reader refuses it. Now the decoder sends nothing and tells the script
/// its start was refused; the batch's own reader refuses such a start
/// too, by the core's check.
#[test]
fn a_start_the_trusted_core_would_refuse_is_not_sent() {
    let mut engine = Engine::new();
    let SoundOperation::LocalStart { context, local, channel, code, variant, gain, fade_ms, duck, option, setup, .. } = start(5, 1, SYNTH53) else {
        panic!("a start is a start")
    };
    let past = SoundOperation::LocalStart { context, local, channel, code, variant, gain, fade_ms, duck, option, split: 252, setup };
    assert_eq!(apply(&mut engine, core::slice::from_ref(&past)), Vec::new());
    assert_eq!(engine.script_sound_state().take_refusals(usize::MAX), vec![SoundReport::Refused { channel: 1, local: 5, what: Refusal::Start }]);
    let batch = protocol::script::Batch { sound: Some(vec![past]), ..protocol::script::Batch::default() };
    let mut written = Vec::new();
    assert!(protocol::script::write_to_decoder(&mut written, &protocol::script::FromScriptHost::Batch(Box::new(batch))).is_err());
}
