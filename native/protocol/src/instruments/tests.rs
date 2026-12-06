//! The instrument link's tests (DEC-7605, TODO-7590): every message round
//! trips, a render request encoded on the audio thread is the one written
//! otherwise, and every bound is kept, above all on what the instrument
//! process sends back.
#![allow(clippy::arithmetic_side_effects, reason = "a test's offsets into a payload")]

use super::*;

/// A synth7 local sound (codec code 13), whose start needs nothing else.
const SYNTH7: u8 = 13;
/// The tape echo (codec code 22), an effect: no banks.
const TAPE_ECHO: u8 = 22;
/// A note on of MIDI channel 1, middle C, at full velocity.
const NOTE_ON: [u8; 3] = [0x90, 60, 127];

fn round_trip_to(message: &ToInstruments) -> ToInstruments {
    let mut bytes = Vec::new();
    write_to_instruments(&mut bytes, message).unwrap();
    read_to_instruments(&mut bytes.as_slice()).unwrap().unwrap()
}

fn round_trip_from(message: &FromInstruments) -> FromInstruments {
    let mut bytes = Vec::new();
    write_from_instruments(&mut bytes, message).unwrap();
    read_from_instruments(&mut bytes.as_slice()).unwrap().unwrap()
}

#[test]
fn every_message_round_trips() {
    let start = ToInstruments::Start(Start {
        local: 7,
        family: SYNTH7,
        variant: 0,
        option: 0,
        split: 0,
        banks: vec![vec![1; MAX_BANK_IMAGE]; MOST_BANKS],
        setup: vec![2; MAX_LOCAL_SETUP],
    });
    let mut taps = TapBlock { mask: TAP_MASK_ALL, ..TapBlock::NONE };
    for (channel, samples) in taps.samples.iter_mut().enumerate() {
        samples.fill(i16::try_from(channel).unwrap() - 1);
        samples[MAX_BLOCK_SAMPLES - 1] = i16::MIN;
    }
    let render = ToInstruments::Render(Render {
        local: 7,
        sequence: 9,
        release: true,
        samples: MAX_BLOCK_SAMPLES,
        midi: vec![NOTE_ON; MAX_QUEUED_MIDI],
        taps: Box::new(taps),
    });
    let effect = ToInstruments::Start(Start { local: 8, family: TAPE_ECHO, variant: 0, option: 0, split: 0, banks: Vec::new(), setup: Vec::new() });
    let system_exclusive = ToInstruments::SystemExclusive { local: 7, bytes: [vec![0x7F; crate::audio::MAX_LOCAL_SYSTEM_EXCLUSIVE - 1], vec![0xF7]].concat() };
    for message in [start, render, effect, ToInstruments::End { local: 7 }, system_exclusive] {
        assert_eq!(round_trip_to(&message), message);
    }
    let mut block = Block::silent(9, 3);
    block.samples[..3].copy_from_slice(&[i16::MIN, 0, i16::MAX]);
    block.meters[METER_PARTS - 1] = PartMeter { stage: MAX_ENVELOPE_STAGE, level: 255, voices: 8 };
    block.masks = ChannelMasks { reads: CHANNEL_MASK_ALL, take: 0b0101 };
    for message in [FromInstruments::Started { local: 7, made: true }, FromInstruments::Block(block)] {
        assert_eq!(round_trip_from(&message), message);
    }
}

/// The audio thread's encoding is byte for byte the writer's, so the two
/// cannot drift apart.
#[test]
fn a_render_encoded_without_allocating_is_the_one_written() {
    let midi = [NOTE_ON, [0x80, 60, 0]];
    let mut fixed = [0_u8; MAX_RENDER_BYTES];
    let mut taps = TapBlock { mask: 0b101, ..TapBlock::NONE };
    taps.samples[0][..100].fill(1000);
    taps.samples[2][..100].fill(-1000);
    let written = encode_render(&mut fixed, 3, 4, false, 100, &midi, &taps).unwrap();
    let mut grown = Vec::new();
    write_to_instruments(
        &mut grown,
        &ToInstruments::Render(Render { local: 3, sequence: 4, release: false, samples: 100, midi: midi.to_vec(), taps: Box::new(taps) }),
    )
    .unwrap();
    assert_eq!(&fixed[..written], grown.as_slice());
}

/// TODO-7796 step 2: a request carries the taps of exactly the channels
/// its mask names, as many samples of each as the block asks for, and
/// nothing of the others: they read back as silence.
#[test]
fn a_render_carries_only_the_taps_its_mask_names() {
    const SAMPLES: usize = 64;
    let mut taps = TapBlock { mask: 0b010, ..TapBlock::NONE };
    for channel in &mut taps.samples {
        channel.fill(7);
    }
    let mut fixed = [0_u8; MAX_RENDER_BYTES];
    let written = encode_render(&mut fixed, 1, 1, false, SAMPLES, &[], &taps).unwrap();
    assert_eq!(written, HEADER_BYTES + RENDER_FIXED_PAYLOAD + SAMPLES * SAMPLE_BYTES, "one channel's samples");
    let Some(ToInstruments::Render(read)) = read_to_instruments(&mut &fixed[..written]).unwrap() else { panic!("a render") };
    assert_eq!(read.taps.mask, 0b010);
    assert_eq!(read.taps.channel(1, SAMPLES), &[7; SAMPLES]);
    assert_eq!(read.taps.channel(0, SAMPLES), &[] as &[i16], "a channel the mask does not name");
    assert!(read.taps.samples[0].iter().chain(&read.taps.samples[2]).all(|&sample| sample == 0), "nothing else carried");
    assert!(read.taps.samples[1][SAMPLES..].iter().all(|&sample| sample == 0), "nothing past the block");
}

#[test]
fn a_render_out_of_its_bounds_is_refused() {
    let mut fixed = [0_u8; MAX_RENDER_BYTES];
    assert!(encode_render(&mut fixed, 1, 1, false, 0, &[], &TapBlock::NONE).is_err(), "no samples");
    assert!(encode_render(&mut fixed, 1, 1, false, MAX_BLOCK_SAMPLES + 1, &[], &TapBlock::NONE).is_err(), "more than a block");
    assert!(encode_render(&mut fixed, 1, 1, false, 1, &vec![NOTE_ON; MAX_QUEUED_MIDI + 1], &TapBlock::NONE).is_err(), "more than the queue");
    assert!(encode_render(&mut fixed, 1, 1, false, 1, &[[0xF0, 0, 0]], &TapBlock::NONE).is_err(), "a system message RULE-21 does not allow");
    assert!(encode_render(&mut fixed, 1, 1, false, 1, &[[0x90, 128, 0]], &TapBlock::NONE).is_err(), "a data byte above 127");
    let past = TapBlock { mask: TAP_MASK_ALL + 1, ..TapBlock::NONE };
    assert!(encode_render(&mut fixed, 1, 1, false, 1, &[], &past).is_err(), "the highest channel, which no effect hears");
    // Read: a mask naming the highest channel, written by hand after the
    // fixed fields before it.
    let written = encode_render(&mut fixed, 1, 1, false, 1, &[], &TapBlock::NONE).unwrap();
    let mask_at = HEADER_BYTES + RENDER_FIXED_PAYLOAD - 1;
    fixed[mask_at] = TAP_MASK_ALL + 1;
    assert!(read_to_instruments(&mut &fixed[..written]).is_err(), "a mask past the tap channels");
}

#[test]
fn a_start_out_of_its_bounds_is_refused() {
    let good = Start { local: 1, family: SYNTH7, variant: 0, option: 0, split: 0, banks: Vec::new(), setup: Vec::new() };
    for bad in [
        Start { family: 11, ..good.clone() },
        Start { family: 25, ..good.clone() },
        Start { banks: vec![vec![1]; MOST_BANKS + 1], ..good.clone() },
        Start { banks: vec![Vec::new()], ..good.clone() },
        Start { banks: vec![vec![1; MAX_BANK_IMAGE + 1]], ..good.clone() },
        Start { setup: vec![0; MAX_LOCAL_SETUP + 1], ..good.clone() },
    ] {
        assert!(write_to_instruments(&mut Vec::new(), &ToInstruments::Start(bad.clone())).is_err(), "{bad:?}");
    }
}

/// What the instrument process sends is held to the block's shape: a
/// count of 1 to 128, exactly that many samples, a meter for every part
/// with its stage in range, and nothing longer than a block.
#[test]
fn a_block_out_of_its_bounds_is_refused() {
    let mut bytes = Vec::new();
    write_from_instruments(&mut bytes, &FromInstruments::Block(Block::silent(1, 1))).unwrap();
    // The count, after the header and the sequence: 0 and 129 are refused.
    let count_at = HEADER_BYTES + 4;
    for count in [0_u16, 129] {
        let mut bad = bytes.clone();
        bad[count_at..count_at + 2].copy_from_slice(&count.to_be_bytes());
        assert!(read_from_instruments(&mut bad.as_slice()).is_err(), "count {count}");
    }
    // The first part's stage, after the one sample: 5 is no stage.
    let mut bad = bytes.clone();
    bad[count_at + 2 + SAMPLE_BYTES] = MAX_ENVELOPE_STAGE + 1;
    assert!(read_from_instruments(&mut bad.as_slice()).is_err(), "a stage out of range");
    // The masks, the block's last two bytes: a fifth channel is none.
    for at in [bytes.len() - 2, bytes.len() - 1] {
        let mut bad = bytes.clone();
        bad[at] = CHANNEL_MASK_ALL + 1;
        assert!(read_from_instruments(&mut bad.as_slice()).is_err(), "a mask past the channels at {at}");
    }
    // A frame longer than any block is refused before it is read.
    let mut long = vec![KIND_BLOCK];
    long.extend_from_slice(&u32::try_from(MAX_FROM_INSTRUMENTS + 1).unwrap().to_be_bytes());
    assert!(matches!(read_from_instruments(&mut long.as_slice()), Err(ProtocolError::TooLong(_))));
    // A kind the sound helper never takes from it.
    let mut other = bytes;
    other[0] = KIND_START;
    assert!(read_from_instruments(&mut other.as_slice()).is_err(), "a start from the instrument process");
}

/// RULE-63's `LocalSystemExclusive` (N2): only one whole message, at most
/// the engine's bound after its 0xF0, crosses to the instrument process.
#[test]
fn only_a_whole_system_exclusive_message_is_sent() {
    let refused = |bytes: Vec<u8>| write_to_instruments(&mut Vec::new(), &ToInstruments::SystemExclusive { local: 1, bytes }).is_err();
    assert!(!refused(vec![0x2D, 0x4E, 0xF7]));
    assert!(refused(Vec::new()), "no message");
    assert!(refused(vec![0x43]), "no end");
    assert!(refused(vec![0x43, 0xF0, 0xF7]), "a status inside");
    assert!(refused([vec![0; crate::audio::MAX_LOCAL_SYSTEM_EXCLUSIVE], vec![0xF7]].concat()), "one past the bound");
}
