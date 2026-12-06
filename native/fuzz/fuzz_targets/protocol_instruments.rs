//! The link between the sound helper and its instrument process (DEC-7605,
//! TODO-7590): whatever bytes either pipe carries, a message that is read
//! holds every bound and writes back to bytes that read as it; and the
//! instrument process's own work, given them as requests, never fails
//! but by refusing a message, and answers only with blocks of the length
//! asked for, holding their bounds. That work reads a page's bank images,
//! setup blocks and MIDI messages, which is why it is confined. A render
//! request carries an effect's taps of the channels below its own, and a
//! block the effect's channel masks (TODO-7796 step 8): a mask read is
//! within its channels, and an effect the bytes start renders from them.
//! Its messages are placed at their samples in the block (gap M2): each
//! offset within the block and none before the one placed before it, the
//! release within the block, and the placed bytes within their bound.
#![no_main]

use libfuzzer_sys::fuzz_target;
use protocol::instruments::{
    CHANNEL_MASK_ALL, FromInstruments, MAX_BLOCK_SAMPLES, MAX_ENVELOPE_STAGE, MAX_PLACED_BYTES, Message, TAP_MASK_ALL, ToInstruments, read_from_instruments,
    read_to_instruments, write_from_instruments, write_to_instruments,
};

fuzz_target!(|data: &[u8]| {
    let mut input = data;
    while let Ok(Some(message)) = read_to_instruments(&mut input) {
        if let ToInstruments::Render(render) = &message {
            assert!((1..=MAX_BLOCK_SAMPLES).contains(&render.samples));
            assert!(render.release.is_none_or(|release| usize::from(release) < render.samples));
            assert!(render.placed.windows(2).all(|pair| pair[0].offset <= pair[1].offset), "in order");
            assert!(render.placed.iter().all(|placed| usize::from(placed.offset) < render.samples), "within the block");
            // Four bytes a channel message; a system exclusive message its
            // offset, status, length and bytes.
            let bytes: usize = render
                .placed
                .iter()
                .map(|placed| match &placed.message {
                    Message::Channel(_) => 4,
                    Message::SystemExclusive(bytes) => 4 + bytes.len(),
                })
                .sum();
            assert!(bytes <= MAX_PLACED_BYTES);
            assert_eq!(render.taps.mask & !TAP_MASK_ALL, 0, "taps only of the channels an effect can hear");
        }
        let mut written = Vec::new();
        assert!(write_to_instruments(&mut written, &message).is_ok(), "what was read is written");
        assert_eq!(read_to_instruments(&mut written.as_slice()).ok().flatten().as_ref(), Some(&message));
    }
    let mut input = data;
    while let Ok(Some(message)) = read_from_instruments(&mut input) {
        if let FromInstruments::Block(block) = &message {
            assert!((1..=MAX_BLOCK_SAMPLES).contains(&block.count));
            assert!(block.meters.iter().all(|meter| meter.stage <= MAX_ENVELOPE_STAGE));
            assert_eq!((block.masks.reads | block.masks.take) & !CHANNEL_MASK_ALL, 0, "masks only of the channels");
        }
        let mut written = Vec::new();
        assert!(write_from_instruments(&mut written, &message).is_ok(), "what was read is written");
        assert_eq!(read_from_instruments(&mut written.as_slice()).ok().flatten().as_ref(), Some(&message));
    }
    // The instrument process's work on the same bytes: every answer it
    // writes reads back within its bounds, a block as long as asked.
    let mut answers = Vec::new();
    let _ = instruments::serve(data, &mut answers);
    let mut requests = data;
    let mut answers = answers.as_slice();
    while let Ok(Some(answer)) = read_from_instruments(&mut answers) {
        loop {
            match read_to_instruments(&mut requests) {
                Ok(Some(ToInstruments::End { .. })) => continue,
                Ok(Some(ToInstruments::Render(render))) => {
                    let FromInstruments::Block(block) = &answer else { panic!("a start's answer to a render") };
                    assert_eq!((block.sequence, block.count), (render.sequence, render.samples));
                    assert_eq!((block.masks.reads | block.masks.take) & !CHANNEL_MASK_ALL, 0, "the instrument process answers masks of the channels");
                }
                Ok(Some(ToInstruments::Start(start))) => {
                    assert!(matches!(answer, FromInstruments::Started { local, .. } if local == start.local), "a start answered as itself");
                }
                other => panic!("an answer with no request: {other:?}"),
            }
            break;
        }
    }
});
