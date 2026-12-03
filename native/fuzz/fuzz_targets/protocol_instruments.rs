//! The link between the sound helper and its instrument process (DEC-7605,
//! TODO-7590): whatever bytes either pipe carries, a message that is read
//! holds every bound and writes back to bytes that read as it; and the
//! instrument process's own work, given them as requests, never fails
//! but by refusing a message, and answers only with blocks of the length
//! asked for, holding their bounds. That work reads a page's bank images,
//! setup blocks and MIDI messages, which is why it is confined.
#![no_main]

use libfuzzer_sys::fuzz_target;
use protocol::instruments::{
    FromInstruments, MAX_BLOCK_SAMPLES, MAX_ENVELOPE_STAGE, MAX_QUEUED_MIDI, ToInstruments, read_from_instruments, read_to_instruments, write_from_instruments,
    write_to_instruments,
};

fuzz_target!(|data: &[u8]| {
    let mut input = data;
    while let Ok(Some(message)) = read_to_instruments(&mut input) {
        if let ToInstruments::Render(render) = &message {
            assert!((1..=MAX_BLOCK_SAMPLES).contains(&render.samples) && render.midi.len() <= MAX_QUEUED_MIDI);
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
