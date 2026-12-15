//! The instrument process's work (DEC-7605, TODO-7590), through its pipes
//! as the sound helper drives it: a note sounds within the block it was
//! sent with (RULE-62), a local sound it holds no instrument for is
//! silence, its table of instruments is bounded, and a malformed request
//! ends it.

use std::io::{BufReader, Write as _};

use instruments::{Instruments, MAX_INSTRUMENTS, in_thread, serve};
use neoteletext_audio_instruments::effects::MOST_EFFECT_BYTES;
use neoteletext_audio_instruments::effects::bandvocoder::MODULATOR;
use neoteletext_audio_instruments::effects::common::{INPUT_LEVEL_FIRST, MIX, TAKE_MASK};
use neoteletext_audio_instruments::effects::tapeecho::{TAPE_LENGTH, TAPE_LENGTH_MOST};
use protocol::instruments::{
    ChannelMasks, FromInstruments, MAX_BLOCK_SAMPLES, Message, Placed, Render, Start, TapBlock, ToInstruments, read_from_instruments, write_to_instruments,
};

/// synth7's codec code, whose start needs no bank: its default patch.
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const synth7: u8 = 13;
/// The bank codec's code, 19, between synth80's 18 and synth303's 20: no
/// family's, so no build of the process makes an instrument for it.
const NO_FAMILY: u8 = 19;
/// The effects' codec codes (effects.md section 4): the tape echo, the
/// hall reverb and the channel vocoder.
const EFFECTS: [u8; 3] = [22, 23, 24];
/// The tape echo's.
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const tapeecho: u8 = 22;
/// The channel vocoder's.
const VOCODER: u8 = 24;
/// A control change on MIDI channel 1.
const CONTROL_CHANGE: u8 = 0xB0;
/// A controller's top value.
const TOP: u8 = 127;
/// A note on of MIDI channel 1, middle C, at full velocity.
const NOTE_ON: [u8; 3] = [0x90, 60, 127];

fn start(local: u32) -> Start {
    Start { local, family: synth7, variant: 0, option: 0, split: 0, banks: Vec::new(), setup: Vec::new() }
}

/// A whole block's request, its channel messages at its first sample.
fn render(local: u32, sequence: u32, midi: Vec<[u8; 3]>) -> Render {
    placed(local, sequence, midi.into_iter().map(|message| Placed { offset: 0, message: Message::Channel(message) }).collect())
}

/// A whole block's request with `placed` messages.
fn placed(local: u32, sequence: u32, placed: Vec<Placed>) -> Render {
    Render { local, sequence, release: None, fewer_voices: false, samples: MAX_BLOCK_SAMPLES, placed, taps: Box::new(TapBlock::NONE) }
}

/// An effect's start: no banks, and `setup` as its setup block.
fn effect(local: u32, family: u8, setup: Vec<u8>) -> Start {
    Start { local, family, variant: 0, option: 0, split: 0, banks: Vec::new(), setup }
}

/// TODO-7796 step 4: each effect the engine builds is made as a local
/// sound, hears the channel its input level opens (the vocoder as its
/// modulator), from the taps its request brings, and answers which
/// channels it reads and takes. With
/// the mix at its middle the source passes through dry at once, so the
/// first block carries it; a channel whose taps the request does not
/// bring is silence to it.
#[test]
fn an_effect_hears_the_taps_it_is_given_and_answers_its_masks() {
    // Channel 1 heard at full level, taken, and the mix at its middle,
    // where the dry share is whole (effects.md section 3).
    const MIDDLE: u8 = 64;
    const CHANNEL: usize = 1;
    let setup = [[CONTROL_CHANGE, INPUT_LEVEL_FIRST + 1, TOP], [CONTROL_CHANGE, TAKE_MASK, 1 << CHANNEL], [CONTROL_CHANGE, MIX, MIDDLE]];
    let setup: Vec<u8> = setup.iter().flat_map(|message| [0].into_iter().chain(*message)).collect();
    for family in EFFECTS {
        let mut setup = setup.clone();
        if family == VOCODER {
            setup.extend([0, CONTROL_CHANGE, MODULATOR, u8::try_from(CHANNEL).unwrap()]);
        }
        let mut instruments = Instruments::default();
        assert!(instruments.start(effect(1, family, setup)), "effect {family} is made");
        let mut taps = TapBlock { mask: 1 << CHANNEL, ..TapBlock::NONE };
        for (index, sample) in taps.samples[CHANNEL].iter_mut().enumerate() {
            *sample = if index % 2 == 0 { 8_000 } else { -8_000 };
        }
        let block = instruments.render(&Render { taps: Box::new(taps), ..render(1, 1, Vec::new()) });
        assert_eq!(block.masks, ChannelMasks { reads: 1 << CHANNEL, take: 1 << CHANNEL }, "effect {family}'s masks");
        assert!(block.samples().iter().any(|&sample| sample.unsigned_abs() > 1_000), "effect {family} passes its source on dry");
        // The same channel's taps, not brought: nothing to hear.
        let unheard = instruments.render(&render(1, 2, Vec::new()));
        assert!(
            unheard.samples().iter().map(|sample| sample.unsigned_abs()).max() < block.samples().iter().map(|sample| sample.unsigned_abs()).max(),
            "effect {family} hears nothing it is not given"
        );
        instruments.end(1);
        assert_eq!(instruments.effect_bytes(), 0, "effect {family}'s memory is freed at its end");
    }
}

/// TODO-7796 step 4, effects.md section 10: the effects held together take
/// at most `MOST_EFFECT_BYTES`; a start past it is refused, so its sources
/// play dry, and the memory of an effect that ends counts no more.
#[test]
fn effect_memory_is_held_to_its_bound() {
    let longest = vec![0, CONTROL_CHANGE, TAPE_LENGTH, TAPE_LENGTH_MOST];
    let mut instruments = Instruments::default();
    let mut made = 0_u32;
    while instruments.start(effect(made, tapeecho, longest.clone())) {
        made += 1;
        assert!(instruments.effect_bytes() <= MOST_EFFECT_BYTES, "{} bytes past the bound", instruments.effect_bytes());
        assert!(usize::try_from(made).unwrap() < MAX_INSTRUMENTS, "refused by the memory bound, not the count");
    }
    assert!(made > 0, "no tape echo was made");
    let each = instruments.effect_bytes() / usize::try_from(made).unwrap();
    println!("{made} tape echoes of the longest tape, {each} bytes each, hold {} of {MOST_EFFECT_BYTES} bytes", instruments.effect_bytes());
    assert!(instruments.effect_bytes() + each > MOST_EFFECT_BYTES, "refused only when one more would pass the bound");
    assert_eq!(instruments.len(), usize::try_from(made).unwrap(), "the refused start holds nothing");
    instruments.end(0);
    assert!(instruments.start(effect(made, tapeecho, longest)), "an effect's end makes room");
    // An instrument holds no effect memory, and is made at the bound.
    assert!(instruments.start(start(u32::MAX)));
}

/// RULE-62 (REQ-6535) over the pipes: the instrument is made, and a note
/// on sent with a block's request sounds within that block; the block
/// carries its request's number and the meter shows the voice.
#[test]
fn a_note_sounds_within_the_block_it_was_sent_with() {
    let (mut requests, replies) = in_thread().unwrap();
    let mut replies = BufReader::new(replies);
    write_to_instruments(&mut requests, &ToInstruments::Start(start(5))).unwrap();
    requests.flush().unwrap();
    assert_eq!(read_from_instruments(&mut replies).unwrap(), Some(FromInstruments::Started { local: 5, made: true }));
    write_to_instruments(&mut requests, &ToInstruments::Render(render(5, 1, vec![NOTE_ON]))).unwrap();
    requests.flush().unwrap();
    let Some(FromInstruments::Block(block)) = read_from_instruments(&mut replies).unwrap() else { panic!("no block") };
    assert_eq!((block.sequence, block.count), (1, MAX_BLOCK_SAMPLES));
    assert!(block.samples().iter().any(|&sample| sample != 0), "the note sounds in its first block");
    assert_eq!(block.meters[0].voices, 1, "one voice sounds");
    // The sound helper closes its end: the work ends, and so does its pipe.
    drop(requests);
    assert_eq!(read_from_instruments(&mut replies).unwrap(), None);
}

/// A code that is no family's makes no instrument, and a local sound it
/// holds no instrument for, never started or ended, renders silence.
/// Not a family the process leaves out: which families a build has
/// depends on the features Cargo unifies (a test build of the workspace
/// gets synth6581 from the decoder's tests), and the engine gives every
/// family a local sound.
#[test]
fn an_unknown_local_sound_is_silence() {
    let mut instruments = Instruments::default();
    assert!(!instruments.start(Start { family: NO_FAMILY, ..start(1) }), "code {NO_FAMILY} is no local sound's family (RULE-60)");
    let block = instruments.render(&render(1, 7, vec![NOTE_ON]));
    assert_eq!(block.sequence, 7);
    assert!(block.samples().iter().all(|&sample| sample == 0));
    assert!(instruments.start(start(2)));
    instruments.end(2);
    assert!(instruments.render(&render(2, 8, vec![NOTE_ON])).samples().iter().all(|&sample| sample == 0), "ended");
    assert!(instruments.is_empty());
}

/// The sound helper cannot grow the process without bound: past
/// `MAX_INSTRUMENTS` held, a new start is refused, while a start under a
/// number already held replaces its instrument.
#[test]
fn the_instruments_held_are_bounded() {
    let mut instruments = Instruments::default();
    for local in 0..u32::try_from(MAX_INSTRUMENTS).unwrap() {
        assert!(instruments.start(start(local)), "{local}");
    }
    assert_eq!(instruments.len(), MAX_INSTRUMENTS);
    assert!(!instruments.start(start(u32::MAX)), "one more than the bound");
    assert!(instruments.start(start(0)), "a replacement");
    assert_eq!(instruments.len(), MAX_INSTRUMENTS);
}

/// A request out of its bounds ends the work with the reason, as a
/// malformed message ends every helper.
#[test]
fn a_malformed_request_ends_it() {
    // A render request of no samples: kind 2, then its fields.
    let mut bytes = vec![2, 0, 0, 0, 13];
    bytes.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0]);
    let mut answered = Vec::new();
    let ended = serve(bytes.as_slice(), &mut answered);
    assert!(ended.is_err_and(|reason| reason.contains("block samples")), "refused");
    assert!(answered.is_empty(), "nothing was answered");
}

/// script-api.md section 3.5.5 (REQ-7837, RULE-63's
/// `LocalSystemExclusive`): the synth6581 family's chip is a local sound,
/// made for its chip and clock, and sounds from ASID register writes; a
/// system exclusive message its interface does not take, and one for a
/// number not held, change nothing.
#[test]
fn a_chip_sounds_from_its_register_writes() {
    use neoteletext_audio_instruments::synth6581::interface::{CLOCK_NTSC, CLOCK_PAL, MOST_MESSAGE_BYTES, RegisterData, VARIANT_synth8580};
    /// ASID register IDs (S6581-11): voice 1's frequency high byte, its
    /// attack and decay, its sustain and release, the volume, and voice
    /// 1's control register.
    const FREQUENCY_HIGH: u8 = 1;
    const ATTACK_DECAY: u8 = 4;
    const SUSTAIN_RELEASE: u8 = 5;
    const VOLUME: u8 = 21;
    const CONTROL_1: u8 = 22;
    /// A sawtooth with its gate on (control register bits 5 and 0).
    const SAWTOOTH_GATE: u8 = 0x21;
    /// The loudest volume, the low four bits of the volume register.
    const LOUDEST: u8 = 0x0F;
    /// The sustain at its top, the high four bits.
    const SUSTAIN_TOP: u8 = 0xF0;
    let mut instruments = Instruments::default();
    let chip = Start { family: 12, variant: VARIANT_synth8580, option: CLOCK_NTSC, ..start(1) };
    assert!(instruments.start(chip.clone()));
    assert!(!instruments.start(Start { local: 3, option: CLOCK_PAL + 2, ..chip.clone() }), "no third clock");
    let mut data = RegisterData::empty();
    for (id, value) in [(FREQUENCY_HIGH, 0x20), (ATTACK_DECAY, 0), (SUSTAIN_RELEASE, SUSTAIN_TOP), (VOLUME, LOUDEST), (CONTROL_1, SAWTOOTH_GATE)] {
        data.set(id, value);
    }
    let mut message = [0; MOST_MESSAGE_BYTES];
    let length = data.write_midi(&mut message);
    let after_start = message[1..length].to_vec();
    let exclusive = |bytes: Vec<u8>| vec![Placed { offset: 0, message: Message::SystemExclusive(bytes) }];
    let silent = |block: &protocol::instruments::Block| block.samples().iter().all(|&sample| sample == 0);
    assert!(silent(&instruments.render(&placed(2, 1, exclusive(after_start.clone())))), "a number not held");
    assert!(silent(&instruments.render(&placed(1, 2, exclusive(vec![0x43, 0x10, 0xF7])))), "a message the chip does not take");
    let sounded = (3..10).any(|sequence| !silent(&instruments.render(&render(1, sequence, Vec::new()))));
    assert!(!sounded, "silent before its writes");
    let first = instruments.render(&placed(1, 10, exclusive(after_start)));
    let sounded = !silent(&first) || (11..20).any(|sequence| !silent(&instruments.render(&render(1, sequence, Vec::new()))));
    assert!(sounded, "the gated voice sounds");
}

/// A messages's first sample (script-api.md section 3.5.3, gap M2): a note
/// placed at an offset is silence before it, and the block is the same
/// one rendered whole when it is split at offsets by messages that change
/// nothing, so a split costs no click.
#[test]
fn a_placed_note_sounds_from_its_own_sample_and_splits_are_seamless() {
    /// The sample of the block the note is placed at.
    const AT: u8 = 64;
    /// A control change of a controller no family reads (MIDI 1.0's
    /// undefined controller 3), at 0: it changes nothing.
    const NOTHING: [u8; 3] = [CONTROL_CHANGE, 3, 0];
    let note = |offset| Placed { offset, message: Message::Channel(NOTE_ON) };
    let mut whole = Instruments::default();
    assert!(whole.start(start(1)));
    let mut later = Instruments::default();
    assert!(later.start(start(1)));
    let at_start: Vec<i16> =
        (1..4).flat_map(|sequence| whole.render(&placed(1, sequence, if sequence == 1 { vec![note(0)] } else { Vec::new() })).samples().to_vec()).collect();
    let at_offset: Vec<i16> =
        (1..4).flat_map(|sequence| later.render(&placed(1, sequence, if sequence == 1 { vec![note(AT)] } else { Vec::new() })).samples().to_vec()).collect();
    let first = |samples: &[i16]| samples.iter().position(|&sample| sample != 0);
    let (Some(from_start), Some(from_offset)) = (first(&at_start), first(&at_offset)) else { panic!("the note sounds") };
    assert_eq!(from_offset, from_start + usize::from(AT), "the same sound, begun {AT} samples later");
    assert_eq!(&at_offset[usize::from(AT)..], &at_start[..at_start.len() - usize::from(AT)], "nothing else differs");
    // Split at every eighth sample by messages that change nothing.
    let mut split = Instruments::default();
    assert!(split.start(start(1)));
    let nothings = |from: u8| (from..u8::try_from(MAX_BLOCK_SAMPLES).unwrap()).step_by(8).map(|offset| Placed { offset, message: Message::Channel(NOTHING) });
    let mut first_block = vec![note(0)];
    first_block.extend(nothings(1));
    let pieces: Vec<i16> = (1..4)
        .flat_map(|sequence| split.render(&placed(1, sequence, if sequence == 1 { first_block.clone() } else { nothings(0).collect() })).samples().to_vec())
        .collect();
    assert_eq!(pieces, at_start, "a block split at offsets is the block rendered whole");
}

/// A release at an offset (a device's end, script-api.md section 3.5.2):
/// the notes sound unchanged up to it and are released from it, after
/// the messages placed at or before it.
#[test]
fn a_release_takes_effect_at_its_own_sample() {
    /// The sample of the block the release is placed at.
    const AT: u8 = 32;
    let mut held = Instruments::default();
    assert!(held.start(start(1)));
    let mut released = Instruments::default();
    assert!(released.start(start(1)));
    let _ = held.render(&render(1, 1, vec![NOTE_ON]));
    let _ = released.render(&render(1, 1, vec![NOTE_ON]));
    let on = held.render(&render(1, 2, Vec::new()));
    let off = released.render(&Render { release: Some(AT), ..render(1, 2, Vec::new()) });
    assert_eq!(&on.samples()[..usize::from(AT)], &off.samples()[..usize::from(AT)], "unchanged before the release");
    let later_on: Vec<i16> = (3..40).flat_map(|sequence| held.render(&render(1, sequence, Vec::new())).samples().to_vec()).collect();
    let later_off: Vec<i16> = (3..40).flat_map(|sequence| released.render(&render(1, sequence, Vec::new())).samples().to_vec()).collect();
    assert_ne!(later_on, later_off, "released from its sample");
    // A note placed after the release's sample is not released by it: it
    // sounds as one placed at that sample of a block with no release.
    let mut after = Instruments::default();
    assert!(after.start(start(1)));
    let mut plain = Instruments::default();
    assert!(plain.start(start(1)));
    let note = vec![Placed { offset: AT + 1, message: Message::Channel(NOTE_ON) }];
    let with_release = after.render(&Render { release: Some(AT), ..placed(1, 1, note.clone()) });
    let without = plain.render(&placed(1, 1, note));
    assert_eq!(with_release.samples(), without.samples(), "the note after the release sounds on");
    assert!(without.samples().iter().any(|&sample| sample != 0) || plain.render(&render(1, 2, Vec::new())).samples().iter().any(|&sample| sample != 0));
}

/// The envelope stage the meter carries is the engine's own stage code,
/// Release its greatest (`protocol::instruments::MAX_ENVELOPE_STAGE`,
/// RULE-27): what the
/// instrument process writes is what a page's rules read.
#[test]
fn the_meter_stage_codes_are_the_rules_own() {
    use neoteletext_audio_instruments::midi::{MeterStage, StageCode as _};
    assert_eq!(MeterStage::Release.code(), protocol::instruments::MAX_ENVELOPE_STAGE);
}

/// DEC-7888 step (a), gap M6: a request with `fewer_voices` holds the
/// family to half its voices through its own "most voices", which
/// releases the oldest held notes as the instrument steals them, and one
/// without it gives them back. synth7's default voice releases at rate
/// 99, so a released note is silent and its voice free within the blocks
/// let pass here.
#[test]
fn fewer_voices_halves_the_voices_and_restores_them() {
    const KEYS: u8 = 16;
    // Blocks enough for a released note of the default voice to end.
    const SETTLE_BLOCKS: u32 = 100;
    let mut instruments = Instruments::default();
    assert!(instruments.start(start(1)));
    let mut sequence = 0;
    let mut settled = |instruments: &mut Instruments, fewer_voices: bool, notes: Vec<[u8; 3]>| {
        sequence += 1;
        let mut block = instruments.render(&Render { fewer_voices, ..render(1, sequence, notes) });
        for _ in 0..SETTLE_BLOCKS {
            sequence += 1;
            block = instruments.render(&Render { fewer_voices, ..render(1, sequence, Vec::new()) });
        }
        block.meters[0].voices
    };
    let notes = |from: u8| (from..from + KEYS).map(|key| [0x90, key, 100]).collect::<Vec<_>>();
    assert_eq!(settled(&mut instruments, false, notes(40)), KEYS, "synth7's 16 voices, every key held");
    assert_eq!(settled(&mut instruments, true, Vec::new()), KEYS / 2, "half the voices while the ladder holds it");
    assert_eq!(settled(&mut instruments, false, notes(60)), KEYS, "all 16 again once restored");
}

/// S106-42, gap M5: synth60's arpeggio on the timing clock plays nothing
/// while no clock comes, and steps once MIDI's start and timing clocks
/// arrive as real-time messages placed in the request.
#[test]
fn synth60s_arpeggio_follows_the_timing_clock() {
    use neoteletext_audio_instruments::midi::Message as Midi;
    use neoteletext_audio_instruments::synth106::interface::{Model, setting_messages};
    use neoteletext_audio_instruments::watch;
    #[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
    const synth106: u8 = 14;
    #[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
    const synth60: u8 = 1;
    let number = |name: &str| {
        let fields = watch::settings(synth106, synth60).unwrap();
        u16::try_from(fields.iter().position(|field| field.name == name).unwrap()).unwrap()
    };
    // The arpeggio on, stepped every sixteenth of the timing clock, as
    // its setting messages give it.
    let mut setup = Vec::new();
    for (name, value) in [("arpeggio", 1), ("arpeggio_clock", 3)] {
        for message in setting_messages(Model::synth60, 0, number(name), value).unwrap().iter() {
            let Midi::Channel(channel) = message else { panic!("synth60's settings are control changes") };
            setup.extend([0, channel.status, channel.data1, channel.data2]);
        }
    }
    let mut instruments = Instruments::default();
    assert!(instruments.start(Start { local: 1, family: synth106, variant: synth60, option: 0, split: 0, banks: Vec::new(), setup }));
    let held = instruments.render(&render(1, 1, vec![[0x90, 60, 100], [0x90, 64, 100]]));
    let waiting = instruments.render(&render(1, 2, Vec::new()));
    assert!(held.samples().iter().chain(waiting.samples()).all(|&sample| sample == 0), "no clock, no step");
    // Start, then a timing clock a block: the step's key goes down at the
    // first clock and up half a step (three clocks) later. Twelve blocks
    // are two steps at six clocks a step.
    let clocked_blocks = 12;
    let real_time = |status: u8| Placed { offset: 0, message: Message::Channel([status, 0, 0]) };
    let mut heard = false;
    for block in 0..clocked_blocks {
        let clocks = if block == 0 { vec![real_time(0xFA), real_time(0xF8)] } else { vec![real_time(0xF8)] };
        heard |= instruments.render(&placed(1, 3 + block, clocks)).samples().iter().any(|&sample| sample != 0);
    }
    assert!(heard, "the first step sounds");
}

/// S7-41, gap M7: a 32-voice dump placed as a system exclusive message is
/// held as the bank synth7's programs choose among: a program then plays
/// its voice, here one silenced, where the default voice sounds without it.
#[test]
fn a_synth7_bank_sent_is_the_bank_its_programs_choose_among() {
    use neoteletext_audio_instruments::synth7::sysex::{bank_dump, read_voice_dump};
    use neoteletext_audio_instruments::{packing, watch};
    let fields = watch::settings(synth7, 0).unwrap();
    let level = u16::try_from(fields.iter().position(|field| field.name == "op1_output_level").unwrap()).unwrap();
    let mut voice = [0_u8; packing::MOST_PATCH_FORM_BYTES];
    let length = packing::pack(synth7, 0, &[(level, 0)], &mut voice).unwrap();
    let (_, silent) = read_voice_dump(&voice[..length]).unwrap();
    let dump = bank_dump(&[silent; 32]);
    let program_and_note = |instruments: &mut Instruments, sequence: u32| instruments.render(&render(1, sequence, vec![[0xC0, 0, 0], NOTE_ON]));
    let mut bare = Instruments::default();
    assert!(bare.start(start(1)));
    assert!(program_and_note(&mut bare, 1).samples().iter().any(|&sample| sample != 0), "no bank: the default voice sounds");
    let mut banked = Instruments::default();
    assert!(banked.start(start(1)));
    let _ = banked.render(&placed(1, 1, vec![Placed { offset: 0, message: Message::SystemExclusive(dump[1..].to_vec()) }]));
    assert!(program_and_note(&mut banked, 2).samples().iter().all(|&sample| sample == 0), "voice 1 of the bank sent, silenced");
}
