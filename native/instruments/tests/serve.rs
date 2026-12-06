//! The instrument process's work (DEC-7605, TODO-7590), through its pipes
//! as the sound helper drives it: a note sounds within the block it was
//! sent with (RULE-62), a local sound it holds no instrument for is
//! silence, its table of instruments is bounded, and a malformed request
//! ends it.

use std::io::{BufReader, Write as _};

use instruments::{Instruments, MAX_INSTRUMENTS, in_thread, serve};
use protocol::instruments::{FromInstruments, MAX_BLOCK_SAMPLES, Render, Start, ToInstruments, read_from_instruments, write_to_instruments};

/// synth7's codec code, whose start needs no bank: its default patch.
const SYNTH7: u8 = 13;
/// The bank codec's code, 19, between synth80's 18 and synth303's 20: no
/// family's, so no build of the process makes an instrument for it.
const NO_FAMILY: u8 = 19;
/// A note on of MIDI channel 1, middle C, at full velocity.
const NOTE_ON: [u8; 3] = [0x90, 60, 127];

fn start(local: u32) -> Start {
    Start { local, family: SYNTH7, variant: 0, option: 0, split: 0, banks: Vec::new(), setup: Vec::new() }
}

fn render(local: u32, sequence: u32, midi: Vec<[u8; 3]>) -> Render {
    Render { local, sequence, release: false, samples: MAX_BLOCK_SAMPLES, midi }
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
