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
//!
//! An effect (neoteletext-common `docs/audio/effects.md`, the engine's
//! DEC-7769) is a local sound here too: the tape echo, the hall reverb and
//! the channel vocoder, made over memory allocated at its start, sized by
//! its family and setup block and held, with every other effect's, to the
//! engine's `effects::MOST_EFFECT_BYTES`. Each request brings the taps of
//! the channels below its own that it asked for, and each block answers
//! which it wants next and which channels' direct sound it replaces.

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
use neoteletext_audio_instruments::effects::{self, MOST_EFFECT_BYTES};
use neoteletext_audio_instruments::local::Local;
use neoteletext_audio_instruments::midi::{Banks, Instrument, Message, MeterStage};
use neoteletext_audio_instruments::watch;
use protocol::instruments::{
    Block, ChannelMasks, FromInstruments, MAX_BLOCK_SAMPLES, MAX_ENVELOPE_STAGE, PartMeter, Render, Start, TAP_CHANNELS, ToInstruments, read_to_instruments,
    write_from_instruments,
};

/// The most instruments held at once. A process serves the views of one
/// channel identity (DEC-7773 item 2), and every tab a browser has
/// (`protocol::MAX_TABS`) may show the same channel, so it is every audio
/// channel (`neoteletext_audio::CHANNELS`) of every tab: the most local
/// sounds the sound helper can hold open for one identity. A start beyond
/// it is refused, so the sound helper cannot be made to grow this process
/// without bound.
pub const MAX_INSTRUMENTS: usize = protocol::MAX_TABS * CHANNELS as usize;
/// The most one held instrument costs: itself, made in place over no
/// memory of its own (19,984 bytes on x86-64 Linux, 6 December 2026), and
/// its banks at their bound, which it keeps for its program changes. Its
/// setup block is read at its start and not kept.
const MOST_HELD_BYTES: usize = size_of::<Held>() + MOST_BANKS * protocol::audio::MAX_BANK_IMAGE;
// Every instrument held and every effect's memory fit in half the role's
// memory bound (`confine::DECODER_MEMORY_BYTES`, 512 MiB, held by the
// operating system on Linux and by the broker on macOS): about 77 MiB of
// 256. The other half is the process's code, stacks, pipe buffers and the
// allocator's own room.
const _: () = assert!(MAX_INSTRUMENTS * MOST_HELD_BYTES + MOST_EFFECT_BYTES <= confine::DECODER_MEMORY_BYTES / 2);

// The link's highest stage is the instruments' release (RULE-28).
const _: () = assert!(MeterStage::Release.code() == MAX_ENVELOPE_STAGE);
// The link's block is the block an effect processes (RULE-62), and its
// channels are the effects' (effects.md section 2): the engine's
// instruments crate links no other, so the equalities are asserted here,
// where both are linked (TODO-7796 step 2). The sound helper asserts the
// link's against the mixer's.
const _: () = assert!(MAX_BLOCK_SAMPLES == effects::PULLED_BLOCK_SAMPLES);
const _: () = assert!(CHANNELS as usize == effects::CHANNELS && TAP_CHANNELS < effects::CHANNELS);

/// A local sound's instrument, or an effect over the memory allocated for
/// it at its start.
type Sound = Local<Box<[i16]>, Box<[i32]>>;

/// One local sound's instrument, with the banks it reads its patches from
/// on every program change (MIDI-57, MIDI-66), and the bytes of effect
/// memory it holds, counted against [`MOST_EFFECT_BYTES`].
struct Held {
    instrument: Sound,
    banks: Vec<Vec<u8>>,
    effect_bytes: usize,
    /// Its family's code and variant, by which a script's system
    /// exclusive message is checked against the family's interface.
    family: u8,
    variant: u8,
}

/// The sound's banks, as its instrument reads them.
fn banks_of(banks: &[Vec<u8>]) -> Banks<'_> {
    let mut held = Banks::none();
    for image in banks.iter().take(MOST_BANKS) {
        held.push(image);
    }
    held
}

/// The effect of `family` for setup block `setup`, over memory of the
/// size its family gives for that setup, and that size in bytes: `None`
/// when the memory would take the effects held past [`MOST_EFFECT_BYTES`]
/// (effects.md section 10), which is checked before anything is
/// allocated, since the setup block comes from a page's channel.
fn effect(family: effects::Family, setup: &[u8], other_effect_bytes: usize) -> Option<(Sound, usize)> {
    let storage = family.storage(setup);
    let bytes = storage.bytes().filter(|&bytes| other_effect_bytes.checked_add(bytes).is_some_and(|total| total <= MOST_EFFECT_BYTES))?;
    let cells = vec![0_i16; storage.cells].into_boxed_slice();
    let words = vec![0_i32; storage.words].into_boxed_slice();
    Local::effect(family, setup, cells, words).map(|effect| (effect, bytes))
}

/// The instruments of the local sounds open, by the sound helper's number,
/// and the bytes of memory their effects hold.
#[derive(Default)]
pub struct Instruments {
    held: BTreeMap<u32, Box<Held>>,
    effect_bytes: usize,
}

impl Instruments {
    /// Makes the instrument or effect a start names, gives it its banks
    /// and applies its setup block (RULE-60): whether it was made. A
    /// family, variant or option the instruments do not have, a table
    /// already holding [`MAX_INSTRUMENTS`], or an effect whose memory would
    /// take the effects past [`MOST_EFFECT_BYTES`] makes none, and the
    /// sources an effect would have taken play dry (effects.md section
    /// 10). A start under a number already held replaces it.
    pub fn start(&mut self, start: Start) -> bool {
        if self.held.len() >= MAX_INSTRUMENTS && !self.held.contains_key(&start.local) {
            return false;
        }
        // What it replaces is let go first, so its memory counts no more.
        self.end(start.local);
        let made = match effects::Family::from_code(start.family) {
            Some(family) => effect(family, &start.setup, self.effect_bytes),
            None => Local::instrument(start.family, start.variant, start.option, start.split).map(|instrument| (instrument, 0)),
        };
        let Some((instrument, effect_bytes)) = made else { return false };
        let mut held = Box::new(Held { instrument, banks: start.banks, effect_bytes, family: start.family, variant: start.variant });
        let Held { instrument, banks, .. } = &mut *held;
        instrument.start_with(&banks_of(banks), &start.setup);
        self.effect_bytes = self.effect_bytes.saturating_add(effect_bytes);
        self.held.insert(start.local, held);
        true
    }

    /// Renders the next block of a local sound (RULE-62): every MIDI message
    /// queued for it, in arrival order, then every note released if asked
    /// (an effect's memory emptied behind its fade besides), then the
    /// block, an effect's from the taps the request brought, and each
    /// part's meter and the sound's channel masks after it. A number not
    /// held renders silence.
    #[must_use]
    pub fn render(&mut self, render: &Render) -> Block {
        let mut block = Block::silent(render.sequence, render.samples);
        let Some(held) = self.held.get_mut(&render.local) else { return block };
        let Held { instrument, banks, .. } = &mut **held;
        let banks = banks_of(banks);
        for &[status, data1, data2] in &render.midi {
            let _ = instrument.channel_message(status, data1, data2, &banks);
        }
        if render.release {
            instrument.release_all();
        }
        if let Some(samples) = block.samples.get_mut(..block.count) {
            let taps: [&[i16]; effects::CHANNELS] = core::array::from_fn(|channel| render.taps.channel(channel, block.count));
            instrument.render_effect(&taps, samples);
        }
        block.masks = ChannelMasks { reads: instrument.reads(), take: instrument.take() };
        for (meter, part) in block.meters.iter_mut().zip(0_u8..) {
            let read = instrument.meter(part);
            *meter = PartMeter { stage: read.stage.code(), level: read.level, voices: read.voices };
        }
        block
    }

    /// Gives a local sound one system exclusive message from a script
    /// (RULE-63's `LocalSystemExclusive`, script-api.md section 2.3 item
    /// 2): checked here a third time against the family's own interface
    /// (`watch::accepts`), and passed over unless it takes it. Whether it
    /// was given. A number not held gives nothing.
    pub fn system_exclusive(&mut self, local: u32, bytes: &[u8]) -> bool {
        let Some(held) = self.held.get_mut(&local) else { return false };
        let Held { instrument, banks, family, variant, .. } = &mut **held;
        if !watch::accepts(*family, *variant, &Message::SystemExclusive(bytes)) {
            return false;
        }
        let _ = instrument.system_exclusive(bytes, &banks_of(banks));
        true
    }

    /// Forgets a local sound's instrument, and frees an effect's memory.
    pub fn end(&mut self, local: u32) {
        if let Some(held) = self.held.remove(&local) {
            self.effect_bytes = self.effect_bytes.saturating_sub(held.effect_bytes);
        }
    }

    /// The bytes of memory the effects held take, at most
    /// [`MOST_EFFECT_BYTES`].
    #[must_use]
    pub fn effect_bytes(&self) -> usize {
        self.effect_bytes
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
            // No answer: the sound helper's reader thread does not wait.
            ToInstruments::SystemExclusive { local, bytes } => {
                let _ = instruments.system_exclusive(local, &bytes);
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
