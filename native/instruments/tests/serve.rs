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
    ChannelMasks, FromInstruments, MAX_BLOCK_SAMPLES, Render, Start, TapBlock, ToInstruments, read_from_instruments, write_to_instruments,
};

/// synth7's codec code, whose start needs no bank: its default patch.
const SYNTH7: u8 = 13;
/// The bank codec's code, 19, between synth80's 18 and synth303's 20: no
/// family's, so no build of the process makes an instrument for it.
const NO_FAMILY: u8 = 19;
/// The effects' codec codes (effects.md section 4): the tape echo, the
/// hall reverb and the channel vocoder.
const EFFECTS: [u8; 3] = [22, 23, 24];
/// The tape echo's.
const TAPE_ECHO: u8 = 22;
/// The channel vocoder's.
const VOCODER: u8 = 24;
/// A control change on MIDI channel 1.
const CONTROL_CHANGE: u8 = 0xB0;
/// A controller's top value.
const TOP: u8 = 127;
/// A note on of MIDI channel 1, middle C, at full velocity.
const NOTE_ON: [u8; 3] = [0x90, 60, 127];

fn start(local: u32) -> Start {
    Start { local, family: SYNTH7, variant: 0, option: 0, split: 0, banks: Vec::new(), setup: Vec::new() }
}

fn render(local: u32, sequence: u32, midi: Vec<[u8; 3]>) -> Render {
    Render { local, sequence, release: false, samples: MAX_BLOCK_SAMPLES, midi, taps: Box::new(TapBlock::NONE) }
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
    while instruments.start(effect(made, TAPE_ECHO, longest.clone())) {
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
    assert!(instruments.start(effect(made, TAPE_ECHO, longest)), "an effect's end makes room");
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
    use neoteletext_audio_instruments::synth6581::interface::{CLOCK_NTSC, CLOCK_PAL, MOST_MESSAGE_BYTES, RegisterData, VARIANT_SYNTH8580};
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
    let chip = Start { family: 12, variant: VARIANT_SYNTH8580, option: CLOCK_NTSC, ..start(1) };
    assert!(instruments.start(chip.clone()));
    assert!(!instruments.start(Start { local: 3, option: CLOCK_PAL + 2, ..chip.clone() }), "no third clock");
    let mut data = RegisterData::empty();
    for (id, value) in [(FREQUENCY_HIGH, 0x20), (ATTACK_DECAY, 0), (SUSTAIN_RELEASE, SUSTAIN_TOP), (VOLUME, LOUDEST), (CONTROL_1, SAWTOOTH_GATE)] {
        data.set(id, value);
    }
    let mut message = [0; MOST_MESSAGE_BYTES];
    let length = data.write_midi(&mut message);
    let after_start = &message[1..length];
    assert!(!instruments.system_exclusive(2, after_start), "a number not held");
    assert!(!instruments.system_exclusive(1, &[0x43, 0x10, 0xF7]), "a message the chip does not take");
    assert!(instruments.render(&render(1, 1, Vec::new())).samples().iter().all(|&sample| sample == 0), "silent before its writes");
    assert!(instruments.system_exclusive(1, after_start));
    let sounded = (2..10).any(|sequence| instruments.render(&render(1, sequence, Vec::new())).samples().iter().any(|&sample| sample != 0));
    assert!(sounded, "the gated voice sounds");
}
