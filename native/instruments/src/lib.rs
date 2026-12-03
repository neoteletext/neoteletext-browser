//! The sound helper's instrument process (DEC-7605, TODO-7590): a page's
//! local sounds (neoteletext-common's page-rules.md RULE-60, RULE-62) are
//! parsed and rendered here, in a process confined exactly as a decoder is
//! (`confine::Role::Instruments`): no network, no files, no sound socket,
//! no device. Their bank images, setup blocks and MIDI messages come from a
//! page's channel, so a fault in an instrument's reading of them gains a
//! process that can reach nothing; the sound helper, which holds the sound
//! server's socket, takes back only fixed-format blocks of samples and
//! meters (`protocol::instruments`).
//!
//! The sound helper drives it a block at a time, just in time (RULE-62):
//! each request carries the MIDI messages queued for that block, so a
//! message waits at most one block, as it did when the instruments were
//! rendered in the sound helper's own audio thread (REQ-6535 item 2). It
//! answers every request in order, so the sound helper reads each answer
//! as it comes.

// No panicking constructs: this crate reads input from outside the
// process. The same list is in each such crate; scripts/check.sh checks
// that they agree.
#![deny(
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]

use std::collections::BTreeMap;
use std::io::{self, BufReader, BufWriter, Read, Write};

use neoteletext_audio::{CHANNELS, MOST_BANKS};
use neoteletext_audio_instruments::local::Local;
use neoteletext_audio_instruments::midi::{Banks, Instrument, MeterStage};
use protocol::instruments::{Block, FromInstruments, MAX_ENVELOPE_STAGE, PartMeter, Render, Start, ToInstruments, read_to_instruments, write_from_instruments};

/// The most instruments held at once: every audio channel of the most tabs
/// a browser has (`protocol::MAX_TABS`, `neoteletext_audio::CHANNELS`), the
/// most local sounds the sound helper can hold open. A start beyond it is
/// refused, so the sound helper cannot be made to grow this process
/// without bound.
pub const MAX_INSTRUMENTS: usize = protocol::MAX_TABS * CHANNELS as usize;

// The link's highest stage is the instruments' release (RULE-28).
const _: () = assert!(MeterStage::Release.code() == MAX_ENVELOPE_STAGE);

/// One local sound's instrument, with the banks it reads its patches from
/// on every program change (MIDI-57, MIDI-66).
struct Held {
    instrument: Local,
    banks: Vec<Vec<u8>>,
}

/// The sound's banks, as its instrument reads them.
fn banks_of(banks: &[Vec<u8>]) -> Banks<'_> {
    let mut held = Banks::none();
    for image in banks.iter().take(MOST_BANKS) {
        held.push(image);
    }
    held
}

/// The instruments of the local sounds open, by the sound helper's number.
#[derive(Default)]
pub struct Instruments {
    held: BTreeMap<u32, Box<Held>>,
}

impl Instruments {
    /// Makes the instrument a start names, gives it its banks and applies
    /// its setup block (RULE-60): whether it was made. A family, variant or
    /// option the instruments do not have, or a table already holding
    /// [`MAX_INSTRUMENTS`], makes none. A start under a number already held
    /// replaces it.
    pub fn start(&mut self, start: Start) -> bool {
        if self.held.len() >= MAX_INSTRUMENTS && !self.held.contains_key(&start.local) {
            return false;
        }
        let Some(instrument) = Local::new(start.family, start.variant, start.option, start.split) else {
            self.held.remove(&start.local);
            return false;
        };
        let mut held = Box::new(Held { instrument, banks: start.banks });
        let Held { instrument, banks } = &mut *held;
        instrument.start_with(&banks_of(banks), &start.setup);
        self.held.insert(start.local, held);
        true
    }

    /// Renders the next block of a local sound (RULE-62): every MIDI message
    /// queued for it, in arrival order, then every note released if asked,
    /// then the block, and each part's meter after it. A number not held
    /// renders silence.
    #[must_use]
    pub fn render(&mut self, render: &Render) -> Block {
        let mut block = Block::silent(render.sequence, render.samples);
        let Some(held) = self.held.get_mut(&render.local) else { return block };
        let Held { instrument, banks } = &mut **held;
        let banks = banks_of(banks);
        for &[status, data1, data2] in &render.midi {
            let _ = instrument.channel_message(status, data1, data2, &banks);
        }
        if render.release {
            instrument.release_all();
        }
        if let Some(samples) = block.samples.get_mut(..block.count) {
            instrument.render(samples);
        }
        for (meter, part) in block.meters.iter_mut().zip(0_u8..) {
            let read = instrument.meter(part);
            *meter = PartMeter { stage: read.stage.code(), level: read.level, voices: read.voices };
        }
        block
    }

    /// Forgets a local sound's instrument.
    pub fn end(&mut self, local: u32) {
        self.held.remove(&local);
    }

    /// How many instruments are held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.held.len()
    }

    /// Whether none is.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}

/// Serves the sound helper's requests from `input`, answering on `output`
/// each start and each block as soon as it is made, until the sound helper
/// closes its end.
///
/// # Errors
/// A malformed request, or a pipe that fails.
pub fn serve(input: impl Read, output: impl Write) -> Result<(), String> {
    let mut input = BufReader::new(input);
    let mut output = BufWriter::new(output);
    let mut instruments = Instruments::default();
    loop {
        let request = match read_to_instruments(&mut input) {
            Ok(Some(request)) => request,
            Ok(None) => return Ok(()),
            Err(error) => return Err(format!("bad message from the sound helper: {error}")),
        };
        let answer = match request {
            ToInstruments::Start(start) => {
                let local = start.local;
                FromInstruments::Started { local, made: instruments.start(start) }
            }
            ToInstruments::Render(render) => FromInstruments::Block(instruments.render(&render)),
            ToInstruments::End { local } => {
                instruments.end(local);
                continue;
            }
        };
        // Each answer at once: the sound helper's audio thread waits for it.
        write_from_instruments(&mut output, &answer)
            .and_then(|()| output.flush().map_err(Into::into))
            .map_err(|error| format!("cannot write to the sound helper: {error}"))?;
    }
}

/// The instrument process's work on a thread of this process, for the
/// tests and the standalone runner, which have no broker to start it:
/// the sound helper's ends of the two pipes, the requests' and the
/// replies'. The browser never uses it: its instruments run only in their
/// confined process.
///
/// # Errors
/// When the pipes cannot be made.
pub fn in_thread() -> io::Result<(io::PipeWriter, io::PipeReader)> {
    let (requests_read, requests) = io::pipe()?;
    let (replies, replies_written) = io::pipe()?;
    std::thread::spawn(move || {
        if let Err(error) = serve(requests_read, replies_written) {
            eprintln!("neoteletext-instruments: {error}");
        }
    });
    Ok((requests, replies))
}
