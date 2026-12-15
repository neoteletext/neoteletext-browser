//! The instrument link's tests (DEC-7605, TODO-7590): every message round
//! trips, a render request encoded on the audio thread is the one written
//! otherwise, and every bound is kept, above all on what the instrument
//! process sends back.
#![allow(clippy::arithmetic_side_effects, reason = "a test's offsets into a payload")]

use super::*;

/// A synth7 local sound (codec code 13), whose start needs nothing else.
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const synth7: u8 = 13;
/// The tape echo (codec code 22), an effect: no banks.
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const tapeecho: u8 = 22;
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
        family: synth7,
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
    // As much as a request carries: a tick's budget of channel messages
    // across the block, then the largest system exclusive message.
    let budget = usize::try_from(crate::rules::SOUND_COMMAND_BUDGET).unwrap();
    let mut placed: Vec<Placed> = (0..budget)
        .map(|index| Placed { offset: u8::try_from(index * (MAX_BLOCK_SAMPLES - 1) / budget).unwrap(), message: Message::Channel(NOTE_ON) })
        .collect();
    placed.push(Placed {
        offset: u8::try_from(MAX_BLOCK_SAMPLES - 1).unwrap(),
        message: Message::SystemExclusive([vec![0x7F; MAX_LOCAL_SYSTEM_EXCLUSIVE - 1], vec![0xF7]].concat()),
    });
    let render =
        ToInstruments::Render(Render { local: 7, sequence: 9, release: Some(5), fewer_voices: true, samples: MAX_BLOCK_SAMPLES, placed, taps: Box::new(taps) });
    let effect = ToInstruments::Start(Start { local: 8, family: tapeecho, variant: 0, option: 0, split: 0, banks: Vec::new(), setup: Vec::new() });
    for message in [start, render, effect, ToInstruments::End { local: 7 }] {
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
    let placed = vec![
        Placed { offset: 0, message: Message::Channel(NOTE_ON) },
        Placed { offset: 10, message: Message::SystemExclusive(vec![0x43, 0x10, 0xF7]) },
        Placed { offset: 99, message: Message::Channel([0x80, 60, 0]) },
    ];
    let mut bytes = Box::new(PlacedBytes::new());
    for message in &placed {
        bytes.push(message.offset, &message.message).unwrap();
    }
    let mut fixed = [0_u8; MAX_RENDER_BYTES];
    let mut taps = TapBlock { mask: 0b101, ..TapBlock::NONE };
    taps.samples[0][..100].fill(1000);
    taps.samples[2][..100].fill(-1000);
    let written = encode_render(&mut fixed, RenderHead { local: 3, sequence: 4, release: Some(50), fewer_voices: false, samples: 100 }, &bytes, &taps).unwrap();
    let mut grown = Vec::new();
    write_to_instruments(
        &mut grown,
        &ToInstruments::Render(Render { local: 3, sequence: 4, release: Some(50), fewer_voices: false, samples: 100, placed, taps: Box::new(taps) }),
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
    let written =
        encode_render(&mut fixed, RenderHead { local: 1, sequence: 1, release: None, fewer_voices: false, samples: SAMPLES }, &PlacedBytes::new(), &taps)
            .unwrap();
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
    let none = PlacedBytes::new();
    assert!(
        encode_render(&mut fixed, RenderHead { local: 1, sequence: 1, release: None, fewer_voices: false, samples: 0 }, &none, &TapBlock::NONE).is_err(),
        "no samples"
    );
    assert!(
        encode_render(
            &mut fixed,
            RenderHead { local: 1, sequence: 1, release: None, fewer_voices: false, samples: MAX_BLOCK_SAMPLES + 1 },
            &none,
            &TapBlock::NONE
        )
        .is_err(),
        "more than a block"
    );
    assert!(
        encode_render(&mut fixed, RenderHead { local: 1, sequence: 1, release: Some(1), fewer_voices: false, samples: 1 }, &none, &TapBlock::NONE).is_err(),
        "a release past the samples asked for"
    );
    let mut late = PlacedBytes::new();
    late.push_channel(1, NOTE_ON).unwrap();
    assert!(
        encode_render(&mut fixed, RenderHead { local: 1, sequence: 1, release: None, fewer_voices: false, samples: 1 }, &late, &TapBlock::NONE).is_err(),
        "a message past the samples asked for"
    );
    let past = TapBlock { mask: TAP_MASK_ALL + 1, ..TapBlock::NONE };
    assert!(
        encode_render(&mut fixed, RenderHead { local: 1, sequence: 1, release: None, fewer_voices: false, samples: 1 }, &none, &past).is_err(),
        "the highest channel, which no effect hears"
    );
    // Read: a mask naming the highest channel, written by hand after the
    // fixed fields before it.
    let written =
        encode_render(&mut fixed, RenderHead { local: 1, sequence: 1, release: None, fewer_voices: false, samples: 1 }, &none, &TapBlock::NONE).unwrap();
    let mask_at = HEADER_BYTES + RENDER_FIXED_PAYLOAD - 1;
    fixed[mask_at] = TAP_MASK_ALL + 1;
    assert!(read_to_instruments(&mut &fixed[..written]).is_err(), "a mask past the tap channels");
}

#[test]
fn a_start_out_of_its_bounds_is_refused() {
    let good = Start { local: 1, family: synth7, variant: 0, option: 0, split: 0, banks: Vec::new(), setup: Vec::new() };
    for bad in [
        Start { family: 11, ..good.clone() },
        // Past the last family, the graphic equaliser's 25.
        Start { family: 26, ..good.clone() },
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

/// TODO-8086: the audio thread decodes the instrument process's answers in
/// place, as they come. A frame not yet whole is awaited, not refused, at
/// every length short of whole; two frames read together decode one after
/// the other; and every bound the reader keeps, the decoder keeps, a frame
/// too long refused from its header alone. A block's frame fits in the
/// bytes a pipe writes whole. Fails on the code before it, which had no
/// decoder in place (it does not compile there).
#[test]
fn an_answer_is_decoded_in_place_once_whole_and_held_to_its_bounds() {
    let mut block = Block::silent(9, MAX_BLOCK_SAMPLES);
    block.samples[0] = -3;
    let started = FromInstruments::Started { local: 4, made: true };
    let mut bytes = Vec::new();
    write_from_instruments(&mut bytes, &FromInstruments::Block(block)).unwrap();
    assert_eq!(bytes.len(), MAX_FROM_INSTRUMENTS_FRAME, "a whole block is the longest answer");
    for short in 0..bytes.len() {
        assert_eq!(decode_from_instruments(&bytes[..short]).unwrap(), None, "{short} bytes of a block's frame");
    }
    let block_length = bytes.len();
    write_from_instruments(&mut bytes, &started).unwrap();
    let (first, used) = decode_from_instruments(&bytes).unwrap().unwrap();
    assert_eq!((first, used), (FromInstruments::Block(block), block_length));
    let (second, rest) = decode_from_instruments(&bytes[used..]).unwrap().unwrap();
    assert_eq!((second, used + rest), (started, bytes.len()));

    let mut long = vec![KIND_BLOCK];
    long.extend_from_slice(&u32::try_from(MAX_FROM_INSTRUMENTS + 1).unwrap().to_be_bytes());
    assert!(matches!(decode_from_instruments(&long), Err(ProtocolError::TooLong(_))), "refused from its header");
    let mut bad = Vec::new();
    write_from_instruments(&mut bad, &FromInstruments::Block(Block::silent(1, 1))).unwrap();
    let count_at = HEADER_BYTES + 4;
    bad[count_at..count_at + 2].copy_from_slice(&0_u16.to_be_bytes());
    assert!(decode_from_instruments(&bad).is_err(), "a block of no samples");
    bad[0] = KIND_START;
    assert!(decode_from_instruments(&bad).is_err(), "a start from the instrument process");
}

/// RULE-63's `LocalSystemExclusive` (N2): only one whole message, at most
/// the largest family's bound after its 0xF0 (`MOST_MESSAGE_BYTES`, gap
/// M7), crosses to the instrument process.
#[test]
fn only_a_whole_system_exclusive_message_is_placed() {
    let refused = |bytes: &[u8]| PlacedBytes::new().push_system_exclusive(0, bytes).is_err();
    assert!(!refused(&[0x2D, 0x4E, 0xF7]));
    assert!(!refused(&[vec![0; MAX_LOCAL_SYSTEM_EXCLUSIVE - 1], vec![0xF7]].concat()), "synth7's 32-voice dump");
    assert!(refused(&[]), "no message");
    assert!(refused(&[0x43]), "no end");
    assert!(refused(&[0x43, 0xF0, 0xF7]), "a status inside");
    assert!(refused(&[vec![0; MAX_LOCAL_SYSTEM_EXCLUSIVE], vec![0xF7]].concat()), "one past the bound");
}

/// Placed messages keep their time order (script-api.md section 3.5.3):
/// an offset before the last, or past a block, is refused when gathered
/// and when read; a channel message RULE-21 does not allow is refused;
/// and a message that does not fit leaves what was gathered as it was.
#[test]
fn placed_messages_hold_their_order_and_bounds() {
    let mut placed = Box::new(PlacedBytes::new());
    placed.push_channel(10, NOTE_ON).unwrap();
    assert!(placed.push_channel(9, NOTE_ON).is_err(), "before the last");
    assert!(placed.push_channel(u8::try_from(MAX_BLOCK_SAMPLES).unwrap(), NOTE_ON).is_err(), "past a block");
    assert!(placed.push_channel(10, [0xF8, 1, 0]).is_err(), "a real-time message with a data byte");
    assert!(placed.push_channel(10, [0xFE, 0, 0]).is_err(), "active sensing, which no device takes");
    assert!(placed.push_channel(10, [0x90, 128, 0]).is_err(), "a data byte above 127");
    assert!(placed.push_channel(10, [0xD0, 1, 2]).is_err(), "channel pressure with a second byte");
    placed.push_channel(10, [0xA0, 60, 1]).unwrap();
    placed.push_channel(10, [0xD0, 1, 0]).unwrap();
    // The arpeggiators' clock (gap M5): start and a timing clock.
    placed.push_channel(10, [0xFA, 0, 0]).unwrap();
    placed.push_channel(10, [0xF8, 0, 0]).unwrap();
    // Read: the second message's offset written below the first's.
    let mut fixed = [0_u8; MAX_RENDER_BYTES];
    let written = encode_render(
        &mut fixed,
        RenderHead { local: 1, sequence: 1, release: None, fewer_voices: false, samples: MAX_BLOCK_SAMPLES },
        &placed,
        &TapBlock::NONE,
    )
    .unwrap();
    let Some(ToInstruments::Render(read)) = read_to_instruments(&mut &fixed[..written]).unwrap() else { panic!("a render") };
    assert_eq!(read.placed.len(), 5);
    assert_eq!(read.placed[4].message, Message::Channel([0xF8, 0, 0]), "a real-time message carried as it was placed");
    // The fewer-voices byte is 0 or 1 (gap M6).
    let fewer_at = HEADER_BYTES + 4 + 4 + 1;
    fixed[fewer_at] = 2;
    assert!(read_to_instruments(&mut &fixed[..written]).is_err(), "a fewer-voices byte past 1");
    fixed[fewer_at] = 1;
    let Some(ToInstruments::Render(fewer)) = read_to_instruments(&mut &fixed[..written]).unwrap() else { panic!("a render") };
    assert!(fewer.fewer_voices);
    fixed[fewer_at] = 0;
    let second_at = HEADER_BYTES + RENDER_FIXED_PAYLOAD + PLACED_CHANNEL_BYTES;
    fixed[second_at] = 9;
    assert!(read_to_instruments(&mut &fixed[..written]).is_err(), "an offset before the last");
    fixed[second_at] = u8::try_from(MAX_BLOCK_SAMPLES).unwrap();
    assert!(read_to_instruments(&mut &fixed[..written]).is_err(), "an offset past the block");
    // Full: the message that does not fit is refused whole.
    let mut full = Box::new(PlacedBytes::new());
    while full.push_channel(0, NOTE_ON).is_ok() {}
    let before = full.as_bytes().len();
    assert!(before > MAX_PLACED_BYTES - PLACED_CHANNEL_BYTES);
    assert!(full.push_system_exclusive(0, &[0x43, 0xF7]).is_err());
    assert_eq!(full.as_bytes().len(), before, "nothing of it kept");
}
