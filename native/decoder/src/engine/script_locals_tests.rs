//! A script's devices and watch lists as the decoder carries them out
//! (script-api.md version 3, sections 3.5.2 to 3.5.10; TODO-7831,
//! DEC-7904): a child of `engine` so that the tests reach its receiver's
//! state.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, reason = "tests")]

use super::*;
use neoteletext_rules::table::{CLASS_NOTE, SOUND_LEVEL, SOUND_LOCAL, SOUND_PLAYING, SPACE_SOUND, SPACE_SYNTH};
use protocol::audio::Audio;
use protocol::decoder::{FromDecoder, ToDecoder};
use protocol::rules::PageSub;
use protocol::script::batch::{SoundOperation, WatchItem, WatchTarget};
use protocol::script::{ContextId, Refusal, SoundReport};

/// The open page the operations are for.
const PAGE: u16 = 0x100;
/// synth7's code, synthd's, synth53's, and the hall reverb's.
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const synth7: u8 = 13;
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const synthd: u8 = 15;
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const synth53: u8 = 16;
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const hallreverb: u8 = 23;
/// A note on, on MIDI channel 1, and the key it presses.
const NOTE_ON: u8 = 0x90;
const KEY: u8 = 60;
/// A ramp the operations take.
const FADE: u16 = neoteletext_audio::MIN_FADE_MS;
/// Half a second, in the time offsets' tenths of a millisecond.
const HALF_SECOND_AT: u16 = 5_000;
/// The same in milliseconds, on the decoder's clock.
const HALF_SECOND_MS: u64 = 500;

fn start(local: u16, channel: u8, code: u8) -> SoundOperation {
    SoundOperation::LocalStart {
        context: ContextId::Page,
        local,
        channel,
        code,
        variant: 0,
        gain: 100,
        fade_ms: FADE,
        duck: 0,
        option: 0,
        split: 0,
        setup: Vec::new(),
        at: 0,
    }
}

fn note(local: u16, at: u16) -> SoundOperation {
    SoundOperation::Midi { local, status: NOTE_ON, data1: KEY, data2: 100, at }
}

/// An engine with [`PAGE`] open: a device belongs to the page open when it
/// starts, and the receiver refuses one with none (the engine's
/// `DeviceRefusal::NoPage`, gap M6).
fn engine() -> Engine {
    let mut engine = Engine::new();
    engine.open_page(Some(PAGE));
    let _ = engine.take_sounds();
    engine
}

fn apply(engine: &mut Engine, operations: &[SoundOperation]) -> Vec<Audio> {
    engine.script_sound(PAGE, operations, &|_| 0);
    engine.take_sounds()
}

/// The watch item of whether `KEY` sounds on the device `local`.
fn key_of(local: u16) -> WatchItem {
    WatchItem { target: WatchTarget::Local(local), space: SPACE_SYNTH, b: 0, c: CLASS_NOTE.into(), d: KEY.into() }
}

/// A start reaches the sound helper as a device keyed by its local id,
/// and its messages as that device's; a message to a local id no script
/// holds, or one the family does not take, sends nothing.
#[test]
fn a_device_starts_and_takes_only_its_familys_messages() {
    let mut engine = engine();
    let started = apply(&mut engine, &[start(7, 1, synth7)]);
    assert!(matches!(started.as_slice(), [Audio::Local { channel: 1, device: 7, at: 0, start }] if start.family == synth7), "{started:?}");
    let sent = apply(&mut engine, &[note(7, 0)]);
    assert_eq!(sent, vec![Audio::LocalMidi { channel: 1, device: 7, at: 0, status: NOTE_ON, data1: KEY, data2: 100 }]);
    assert_eq!(apply(&mut engine, &[note(8, 0)]), Vec::new(), "a foreign local id");
    // synth7 takes no ASID register data.
    let register_data = SoundOperation::SystemExclusive { local: 7, bytes: vec![0x2D, 0x4E, 0, 0, 0, 0, 0xF7], at: 0 };
    assert_eq!(apply(&mut engine, &[register_data]), Vec::new(), "a message the family refuses");
    // A stop of the channel ends it: its id is no longer live.
    assert_ne!(apply(&mut engine, &[SoundOperation::Stop { channel: 1, fade_ms: FADE, at: 0 }]), Vec::new());
    assert_eq!(apply(&mut engine, &[note(7, 0)]), Vec::new());
}

/// Gap M6: a script's device is the receiver's, held in the table the
/// decoder lends it beside the channel's own local sound, and it belongs
/// to the page open when it started: leaving the page ends it, at the
/// sound helper too, and a start with no page open is refused. Before, the
/// decoder placed devices itself and the receiver knew none of them.
#[test]
fn a_device_is_the_receivers_and_ends_when_its_page_is_left() {
    let mut engine = engine();
    assert!(engine.audio_limits().local_devices > 0, "the decoder lends a table");
    let _ = apply(&mut engine, &[start(7, 1, synth7)]);
    assert_eq!(engine.audio.devices(1).collect::<Vec<u16>>(), vec![7]);
    engine.open_page(Some(PAGE + 1));
    let ended = engine.take_sounds();
    assert!(ended.contains(&Audio::LocalEnd { channel: 1, device: 7, fade_ms: FADE, at: 0 }), "{ended:?}");
    assert_eq!(engine.audio.devices(1).count(), 0);
    let mut closed = Engine::new();
    assert_eq!(apply(&mut closed, &[start(7, 1, synth7)]), Vec::new(), "no page is open");
    assert_eq!(closed.script_sound_state().take_refusals(usize::MAX), vec![SoundReport::Refused { channel: 1, local: 7, what: Refusal::Start }]);
}

/// DEC-7904 item 14: there is no count of devices. A third instrument
/// starts (`MOST_LOCAL_SOUNDS`, 2, refused it before), and nothing is
/// refused.
#[test]
fn a_third_instrument_starts_for_there_is_no_count_of_devices() {
    let mut engine = engine();
    let _ = apply(&mut engine, &[start(1, 0, synth7), start(2, 1, synthd)]);
    let third = apply(&mut engine, &[start(3, 2, synth53)]);
    assert!(matches!(third.as_slice(), [Audio::Local { channel: 2, device: 3, start, .. }] if start.family == synth53), "{third:?}");
    let effect = apply(&mut engine, &[start(4, 3, hallreverb)]);
    assert!(matches!(effect.as_slice(), [Audio::Local { channel: 3, device: 4, start, .. }] if start.family == hallreverb), "{effect:?}");
    assert_eq!(engine.script_sound_state().take_refusals(usize::MAX), Vec::new());
}

/// DEC-7904 item 6: two devices on one channel both play, each reached by
/// its own device number, and the first is the one a rule reaches
/// (section 3.5.2). Before, the second start replaced the first.
#[test]
fn two_devices_on_one_channel_both_reach_the_sound_helper() {
    let mut engine = engine();
    let _ = apply(&mut engine, &[start(7, 1, synth7), start(8, 1, synthd)]);
    let sent = apply(&mut engine, &[note(7, 0), note(8, 0)]);
    assert_eq!(
        sent,
        vec![
            Audio::LocalMidi { channel: 1, device: 7, at: 0, status: NOTE_ON, data1: KEY, data2: 100 },
            Audio::LocalMidi { channel: 1, device: 8, at: 0, status: NOTE_ON, data1: KEY, data2: 100 },
        ]
    );
    assert_eq!(engine.heard.first_device(1), Some(7), "a rule reaches the first device started");
    // Ending one leaves the other, and the channel, playing.
    let ended = apply(&mut engine, &[SoundOperation::LocalStop { local: 7, fade_ms: FADE, at: 0 }]);
    assert_eq!(ended, vec![Audio::LocalEnd { channel: 1, device: 7, fade_ms: FADE, at: 0 }]);
    assert_eq!(apply(&mut engine, &[note(7, 0)]), Vec::new(), "the ended device is no longer live");
    assert_eq!(apply(&mut engine, &[note(8, 0)]).len(), 1, "the other plays on");
    assert_eq!(engine.heard.first_device(1), Some(8));
}

/// Section 3.5.3: a step whose operations carry a time sends the anchor
/// first, and each operation carries its offset; a step with none sends
/// no anchor.
#[test]
fn time_offsets_are_carried_after_one_anchor() {
    let mut engine = engine();
    let _ = apply(&mut engine, &[start(7, 1, synth7)]);
    let gain = SoundOperation::Gain { channel: 1, gain: 50, fade_ms: FADE, at: HALF_SECOND_AT };
    let sent = apply(&mut engine, &[note(7, HALF_SECOND_AT), gain]);
    assert_eq!(
        sent,
        vec![
            Audio::Anchor,
            Audio::LocalMidi { channel: 1, device: 7, at: HALF_SECOND_AT, status: NOTE_ON, data1: KEY, data2: 100 },
            Audio::Gain { channel: 1, gain: 50, fade_ms: FADE, at: HALF_SECOND_AT },
        ]
    );
    assert!(!apply(&mut engine, &[note(7, 0)]).contains(&Audio::Anchor));
}

/// Section 3.5.8: a tracked value reads what the device has at that
/// moment, so a note sent half a second ahead is read at its time and not
/// before; a clear drops what is scheduled, and is sent as `LocalClear`.
#[test]
fn a_tracked_value_follows_its_message_at_its_time_and_a_clear_drops_it() {
    let mut engine = engine();
    let _ = apply(&mut engine, &[start(7, 1, synth7), SoundOperation::Watch { context: ContextId::Page, items: vec![key_of(7)] }]);
    let _ = apply(&mut engine, &[note(7, HALF_SECOND_AT)]);
    let read = |engine: &Engine| engine.script_audio_values(ContextId::Page).unwrap().values;
    engine.tick_audio(HALF_SECOND_MS - 1);
    assert_eq!(read(&engine), vec![0], "not before its time");
    engine.tick_audio(HALF_SECOND_MS);
    assert_eq!(read(&engine), vec![1], "at its time");
    // Another half second on, a note scheduled and then cleared never
    // reaches the tracker.
    let off = SoundOperation::Midi { local: 7, status: 0x80, data1: KEY, data2: 0, at: HALF_SECOND_AT };
    let _ = apply(&mut engine, &[off]);
    let cleared = apply(&mut engine, &[SoundOperation::Clear { local: 7 }]);
    assert_eq!(cleared, vec![Audio::LocalClear { channel: 1, device: 7 }]);
    engine.tick_audio(2 * HALF_SECOND_MS);
    assert_eq!(read(&engine), vec![1], "the cleared note off never took effect");
}

/// Section 3.5.10: a refusal or a step of the render budget's ladder is
/// told with the device's local id; a start refused and a device stopped
/// by the ladder end it, the other steps leave it playing.
#[test]
fn a_refusal_is_told_with_its_device() {
    let mut engine = engine();
    let _ = apply(&mut engine, &[start(7, 1, synth7), start(8, 1, synthd)]);
    engine.script_device_refused(1, 8, Refusal::Voices);
    engine.script_device_refused(1, 7, Refusal::Stopped);
    assert_eq!(
        engine.script_sound_state().take_refusals(usize::MAX),
        vec![SoundReport::Refused { channel: 1, local: 8, what: Refusal::Voices }, SoundReport::Refused { channel: 1, local: 7, what: Refusal::Stopped }]
    );
    assert_eq!(apply(&mut engine, &[note(7, 0)]), Vec::new(), "stopped by the ladder");
    assert_eq!(apply(&mut engine, &[note(8, 0)]).len(), 1, "fewer voices, still playing");
    // A channel no script played on is not a script's to hear of.
    engine.script_device_refused(2, 0, Refusal::Queue);
    assert_eq!(engine.script_sound_state().take_refusals(usize::MAX), Vec::new());
}

/// Section 3.5.8: a watch list's values are read as RULE-27 and RULE-28
/// read them, of a channel or of a device by its id; when the scripts
/// stop for good, what they played is stopped and nothing of theirs is
/// watched.
#[test]
fn watched_values_are_read_as_the_rules_read_them_until_the_scripts_stop() {
    let mut engine = engine();
    let items = vec![
        WatchItem { target: WatchTarget::Channel(1), space: SPACE_SOUND, b: SOUND_PLAYING, c: 0, d: 0 },
        WatchItem { target: WatchTarget::Channel(1), space: SPACE_SOUND, b: SOUND_LOCAL, c: 0, d: 0 },
        key_of(7),
        key_of(9),
    ];
    let _ = apply(&mut engine, &[SoundOperation::Watch { context: ContextId::Page, items }]);
    assert_eq!(engine.script_audio_values(ContextId::Page).unwrap().values, vec![0, 0, 0, 0]);
    assert_eq!(engine.script_audio_values(ContextId::Channel), None, "the channel context watches nothing");
    let _ = apply(&mut engine, &[start(7, 1, synth7), note(7, 0)]);
    assert_eq!(engine.script_audio_values(ContextId::Page).unwrap().values, vec![1, 1, 1, 0], "a local id no script holds reads nothing");
    engine.script_sound_stopped();
    let stopped = engine.take_sounds();
    assert!(stopped.iter().any(|audio| matches!(audio, Audio::Stop { channel: 1, .. })), "{stopped:?}");
    assert_eq!(engine.script_audio_values(ContextId::Page), None);
}

/// DEC-8300 item 6 (section 3.5.7): a script reads a device's setting in
/// the device's own scale, so the graphic equaliser's band set by its
/// controller 102 to 70 reads 6 decibels where a rule reads 70. Before it
/// the script read the rule's controller value.
#[test]
fn a_script_reads_an_equalisers_band_in_decibels() {
    use neoteletext_rules::table::CLASS_FIELD;
    /// `band_31_5`, the eighth setting, after the seven common ones.
    const FIRST_BAND: u16 = 7;
    let mut engine = engine();
    let band = WatchItem { target: WatchTarget::Local(7), space: SPACE_SYNTH, b: 0, c: CLASS_FIELD.into(), d: FIRST_BAND };
    let control = SoundOperation::Midi { local: 7, status: 0xB0, data1: 102, data2: 70, at: 0 };
    let _ = apply(&mut engine, &[start(7, 1, 25), control, SoundOperation::Watch { context: ContextId::Page, items: vec![band] }]);
    assert_eq!(engine.script_audio_values(ContextId::Page).unwrap().values, vec![6], "+6 decibels, controller 70");
}

/// DEC-8300 item 7 (section 3.5.8, `"bands"`): a channel's bands item
/// is told to the sound helper as that channel's ten band slots, once
/// however many items read them and beside the room of the other metered
/// slots, and reads back as ten values, lowest band first.
#[test]
fn a_channels_bands_are_ten_slots_and_ten_values() {
    use protocol::audio::{SPECTRUM_BANDS, WATCH_BANDS};
    use protocol::script::batch::SPACE_BANDS;
    let mut engine = engine();
    let bands = WatchItem { target: WatchTarget::Channel(2), space: SPACE_BANDS, b: 0, c: 0, d: 0 };
    let level = WatchItem { target: WatchTarget::Channel(1), space: SPACE_SOUND, b: SOUND_LEVEL, c: 0, d: 0 };
    let _ = apply(&mut engine, &[SoundOperation::Watch { context: ContextId::Page, items: vec![level, bands, bands] }]);
    let page = PageSub::new(PAGE, 0);
    let Some(FromDecoder::RulesOpen(open)) = engine.script_watch_told(page) else { panic!("the list changed") };
    let slots = open.watch;
    let kinds: Vec<(u8, u8, u8)> = slots.iter().map(|slot| (slot.channel, slot.kind, slot.part)).collect();
    let mut expected = vec![(1, neoteletext_rules::table::WATCH_LEVEL, 0)];
    expected.extend((0..SPECTRUM_BANDS).map(|band| (2, WATCH_BANDS, u8::try_from(band).unwrap())));
    assert_eq!(kinds, expected, "the level, then channel 2's ten bands once");
    let metered: Vec<u8> = (0..=10).map(|value| value * 10).collect();
    let _ = engine.rule_message(ToDecoder::Metered { page, values: metered });
    let mut values = vec![0];
    values.extend((1..=10).map(|value| value * 10));
    values.extend((1..=10).map(|value| value * 10));
    assert_eq!(engine.script_audio_values(ContextId::Page).unwrap().values, values, "the level, then each bands item's ten");
}

/// The fuzz target `batch_sound_section`'s first finding: a local start
/// whose split is no MIDI key (252) was sent, and the trusted core's
/// reader refuses it. Now the decoder sends nothing and tells the script
/// its start was refused; the batch's own reader refuses such a start
/// too, by the core's check.
#[test]
fn a_start_the_trusted_core_would_refuse_is_not_sent() {
    let mut engine = engine();
    let SoundOperation::LocalStart { context, local, channel, code, variant, gain, fade_ms, duck, option, setup, at, .. } = start(5, 1, synth53) else {
        panic!("a start is a start")
    };
    let past = SoundOperation::LocalStart { context, local, channel, code, variant, gain, fade_ms, duck, option, split: 252, setup, at };
    assert_eq!(apply(&mut engine, core::slice::from_ref(&past)), Vec::new());
    assert_eq!(engine.script_sound_state().take_refusals(usize::MAX), vec![SoundReport::Refused { channel: 1, local: 5, what: Refusal::Start }]);
    let batch = protocol::script::Batch { sound: Some(vec![past]), ..protocol::script::Batch::default() };
    let mut written = Vec::new();
    assert!(protocol::script::write_to_decoder(&mut written, &protocol::script::FromScriptHost::Batch(Box::new(batch))).is_err());
}
