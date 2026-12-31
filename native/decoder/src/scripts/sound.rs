//! The scripts' sound keeper (the script API's version 2, section 3.5;
//! neoteletext-common's DEC-7649; TODO-7650): the sound files a script
//! loaded and the one stream it plays, as this decoder holds them.
//!
//! **Loads.** A script names a file its manifest declared. The decoder
//! asks for it through the trusted core, which passes the ask to the
//! channel's fetcher only for a file of the channel's own folder; the
//! file comes back in pieces, unread, and is read here with the engine's
//! own reader before its sounds are written into the receiver under the
//! handles reserved for scripts ([`SCRIPT_SOUND_HANDLES`]) and a
//! generation of this process's choosing (`Engine::script_sound_load`).
//!
//! **The stream.** A stream file is read progressively through ranged
//! requests that the trusted core makes on the channel's web client. The
//! feeder holds at most [`STREAM_BUFFER_BYTES`] of it, checks each record
//! in place with the engine's reader, and gives its blocks to the receiver
//! as a live sound on [`SCRIPT_STREAM_HANDLE`], [`STREAM_PUSH_BLOCKS`] at a
//! time, each push made when the lead ahead of what has played falls to
//! [`STREAM_LEAD_MIN_MS`], so that the lead is [`STREAM_LEAD_MS`] on
//! average, the sound helper's target. A pause stops the voice and keeps the place;
//! a play, a seek and the end of a stall each start a new generation of
//! the live sound from the block wanted, as the podcast does.
//!
//! The keeper is public so that the standalone runner, which stands in for
//! the trusted core and the fetcher, carries out a script's loads and
//! streams with this same code (TODO-7650 step B6).

use std::collections::{BTreeMap, VecDeque};
use std::io::Write;

use neoteletext_audio::record::Operation as ControlOperation;
use neoteletext_audio::sound_file::{Refusal, Stream};
use neoteletext_core::types::SoundName;
use protocol::ProtocolError;
use protocol::decoder::script::ScriptReport;
use protocol::script::batch::SoundOperation;
use protocol::script::sound::{
    BLOCK_MILLISECONDS, FetchFailure, LoadOutcome, MAX_LOADED_SOUND_SECONDS, MAX_SOUND_LOADS_IN_FLIGHT, MAX_STREAM_FILE_BYTES, MAX_STREAM_RATE,
    MILLISECONDS_PER_SECOND, MIN_STREAM_RATE, SCRIPT_SOUND_HANDLES, SCRIPT_STREAM_HANDLE, STREAM_BUFFER_BYTES, STREAM_LEAD_MAX_MS, STREAM_LEAD_MIN_MS,
    STREAM_LEAD_MS, STREAM_PAUSED, STREAM_PEAK_MS, STREAM_PEAK_SPANS, STREAM_PEAKS_PER_REPORT, STREAM_PUSH_BLOCKS, STREAM_RATE_UNIT, STREAM_REPORT_TICKS,
    SoundAnswer, SoundAsk, StreamControl, StreamPeaks, StreamReport, StreamState,
};
use protocol::script::{ContextId, SoundReport};
use protocol::web::FETCH_WINDOW_BYTES;

use crate::Engine;
use crate::engine::script_sound::LoadRefused;

/// Microseconds in a millisecond.
const MICROSECONDS: u64 = 1_000;
/// A block's length in microseconds, the feeder's pace.
const BLOCK_US: u64 = BLOCK_MILLISECONDS as u64 * MICROSECONDS;
/// How often the loop looks again at a stream that waits for its bytes
/// or is ending: the time of one push.
pub(super) const FEED_US: u64 = BLOCK_US * STREAM_PUSH_BLOCKS as u64;
/// The lead at which more blocks are pushed, in microseconds: a playing
/// stream's loop wakes when the lead falls to it.
const LEAD_MIN_US: u64 = STREAM_LEAD_MIN_MS as u64 * MICROSECONDS;
/// The lead a push brings the stream up to, and no further.
const LEAD_MAX_US: u64 = STREAM_LEAD_MAX_MS as u64 * MICROSECONDS;
/// The blocks a stream that waited needs held before it starts.
const LEAD_MIN_BLOCKS: u32 = STREAM_LEAD_MIN_MS / BLOCK_MILLISECONDS;
// A push made at the least lead stays within the most, and the lead is
// held at its average.
const _: () = assert!(LEAD_MIN_US + FEED_US <= LEAD_MAX_US && STREAM_LEAD_MIN_MS.midpoint(STREAM_LEAD_MAX_MS) == STREAM_LEAD_MS);
/// How often a playing stream's place is reported, in microseconds: every
/// [`STREAM_REPORT_TICKS`] of the presentation's 50-millisecond ticks.
const REPORT_US: u64 = STREAM_REPORT_TICKS as u64 * 50 * MICROSECONDS;
/// The most of a stream file held at once. A stream's requests are the
/// web client's, which gives every request [`FETCH_WINDOW_BYTES`] of room
/// before its reader grants any, so the feeder holds what that window
/// sends, and grants more only within it: a departure from the design's
/// [`STREAM_BUFFER_BYTES`], which is the smaller.
const BUFFER: u64 = if (FETCH_WINDOW_BYTES as u64) > STREAM_BUFFER_BYTES as u64 { FETCH_WINDOW_BYTES as u64 } else { STREAM_BUFFER_BYTES as u64 };
/// The most milliseconds of sound the scripts' loads hold at once.
const MAX_LOADED_MILLISECONDS: u64 = MAX_LOADED_SOUND_SECONDS as u64 * MILLISECONDS_PER_SECOND as u64;
/// A live sound's blocks are numbered modulo 2^16 (the audio profile's
/// REQ-AUD-014): the mask that numbers them.
const BLOCK_NUMBER_MASK: u32 = u16::MAX as u32;
/// A generation is never 0: the receiver's sounds number from 1.
const FIRST_GENERATION: u16 = 1;

/// A load in flight.
#[derive(Debug)]
struct Loading {
    context: ContextId,
    bytes: Vec<u8>,
}

/// A load whose sounds the receiver holds.
#[derive(Debug)]
struct Held {
    context: ContextId,
    handles: Vec<u8>,
    milliseconds: u64,
}

/// The stream file's head, once read.
#[derive(Clone, Debug)]
struct Head {
    object: Vec<u8>,
    packet_bytes: u16,
    blocks: u32,
    header_bytes: usize,
    label: String,
    handle: u8,
    generation: u16,
}

impl Head {
    /// The engine's own reckoning of the file's records, from the head.
    fn stream(&self) -> Stream<'_> {
        Stream {
            handle: self.handle,
            generation: self.generation,
            label: &[],
            packet_bytes: self.packet_bytes,
            blocks: self.blocks,
            header_bytes: self.header_bytes,
        }
    }

    fn duration_ms(&self) -> u32 {
        self.blocks.saturating_mul(BLOCK_MILLISECONDS)
    }

    /// The blocks one peak covers (section 3.5.9's `peaks`; DEC-8301 item
    /// 4): [`STREAM_PEAK_MS`] of them, or for a stream of more than
    /// [`STREAM_PEAK_SPANS`] such spans the least whole number of blocks
    /// that keeps it within them.
    fn peak_blocks(&self) -> u32 {
        (STREAM_PEAK_MS / BLOCK_MILLISECONDS).max(self.blocks.div_ceil(STREAM_PEAK_SPANS))
    }
}

/// What the stream is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Doing {
    /// It waits for its head, or for the script to play it.
    Idle,
    /// It should sound.
    Playing,
    /// It sounded until it ran out of blocks, and waits for more.
    Waiting,
    /// Paused by the script.
    Paused,
    /// Every block has been given and the live sound ended.
    Ending,
}

/// Blocks given one after another at one playback rate (DEC-8300 item 5).
#[derive(Clone, Copy, Debug)]
struct Given {
    /// The rate they were stretched at, in hundredths.
    rate: u16,
    blocks: u32,
}

impl Given {
    /// The time they take to play, in microseconds: a block is
    /// [`BLOCK_US`] of the file, heard in that times the unit over the
    /// rate.
    fn played_us(self) -> u64 {
        u64::from(self.blocks).saturating_mul(BLOCK_US).saturating_mul(u64::from(STREAM_RATE_UNIT)).checked_div(u64::from(self.rate)).unwrap_or(u64::MAX)
    }
}

/// The one stream.
#[derive(Debug)]
struct Feeder {
    context: ContextId,
    stream: u8,
    voice: u8,
    gain: u8,
    page: Option<u16>,
    name: SoundName,
    head: Option<Head>,
    /// The request under way, and whether it is open.
    request: u16,
    open: bool,
    /// The file's bytes held, from `start`.
    buffer: Vec<u8>,
    start: u64,
    /// The bytes the request was given room for and has not yet sent.
    room: u64,
    /// The next block of the file to give the receiver.
    next: u32,
    /// The block the generation began at, and how many it was given.
    began: u32,
    pushed: u32,
    /// When the generation began to play, on the engine's clock.
    since_us: Option<u64>,
    /// The playback rate, in hundredths (section 3.5.9; DEC-8300 item 5).
    rate: u16,
    /// The generation's blocks given, by the rate each was stretched at,
    /// after the [`Self::folded`] that have played; the lead is held in
    /// played time, so at a rate r the stream is fed r times as fast.
    given: VecDeque<Given>,
    /// The generation's first blocks, all played, and the time they took.
    folded: u32,
    folded_us: u64,
    /// Spans' peaks decoded and not yet reported, by index: at most
    /// [`STREAM_PEAK_SPANS`].
    peaks: VecDeque<(u32, u8)>,
    generation: u16,
    doing: Doing,
    /// Where to begin once the head is read, in milliseconds.
    from_ms: u32,
    /// It is to play once it can.
    wants_play: bool,
    reported_us: u64,
    /// A seek is to be reported when the new place sounds.
    seeked: bool,
}

/// The scripts' sound files and stream.
#[derive(Debug, Default)]
pub struct Keeper {
    loading: BTreeMap<u16, Loading>,
    held: BTreeMap<u16, Held>,
    generation: u16,
    feeder: Option<Feeder>,
    requests: u16,
    /// The generation of each script handle the receiver holds a loaded
    /// sound under.
    generations: BTreeMap<u8, u16>,
    /// Reports that wait for room in a step.
    reports: VecDeque<SoundReport>,
    reserved: bool,
    /// Contexts that ended, whose stream ends at the next feed.
    ended: Vec<ContextId>,
    /// The scripts stopped for good: at the next feed, what they play is
    /// stopped and their sound state forgotten.
    stopped: bool,
}

/// Writes an ask for the trusted core.
fn ask(out: &mut dyn Write, ask: SoundAsk) -> Result<(), ProtocolError> {
    super::report(out, ScriptReport::Sound(ask))
}

impl Keeper {
    fn next_generation(&mut self) -> u16 {
        self.generation = self.generation.wrapping_add(1).max(FIRST_GENERATION);
        self.generation
    }

    /// The generation the receiver holds the sound of `handle` at: a
    /// script's loaded sound's is this decoder's; a page's own sounds' is
    /// the one the channel sends.
    #[must_use]
    pub fn generation_of(&self, handle: u8) -> u16 {
        self.generations.get(&handle).copied().unwrap_or(FIRST_GENERATION)
    }

    /// Reports that wait, for a step.
    pub fn take_reports(&mut self, room: usize) -> Vec<SoundReport> {
        let count = room.min(self.reports.len());
        self.reports.drain(..count).collect()
    }

    /// Whether reports wait.
    #[must_use]
    pub fn any(&self) -> bool {
        !self.reports.is_empty()
    }

    /// When the loop must wake for the stream, on the engine's clock.
    #[must_use]
    pub fn due_us(&self, now_us: u64) -> Option<u64> {
        if !self.ended.is_empty() || self.stopped {
            return Some(now_us);
        }
        let feeder = self.feeder.as_ref()?;
        match feeder.doing {
            // When the lead falls to the least: the push is made on time,
            // which holds the lead's average (TODO-7928). A push that is
            // due and could not be made waits for its bytes.
            Doing::Playing => Some(feeder.push_due_us().filter(|due| *due > now_us).unwrap_or_else(|| now_us.saturating_add(FEED_US))),
            Doing::Ending | Doing::Waiting => Some(now_us.saturating_add(FEED_US)),
            Doing::Idle | Doing::Paused => None,
        }
    }

    /// Reserves the scripts' handles in the receiver, once.
    pub fn reserve(&mut self, engine: &mut Engine) {
        if !self.reserved {
            engine.script_sound_reserve(true);
            self.reserved = true;
        }
    }

    /// Carries out a batch's loads, releases and stream operations, before
    /// the rest of its sound. `declared` gives whether a context's
    /// manifest declared a file, and whether it may stream.
    ///
    /// # Errors
    /// When an ask for the trusted core cannot be written to `out`.
    pub fn operations(
        &mut self,
        operations: &[SoundOperation],
        declared: &dyn Fn(ContextId, &SoundName) -> bool,
        streams: &dyn Fn(ContextId) -> bool,
        page: u16,
        engine: &mut Engine,
        out: &mut dyn Write,
    ) -> Result<(), ProtocolError> {
        for operation in operations {
            match *operation {
                SoundOperation::Load { context, load, name } => {
                    self.reserve(engine);
                    let outcome = if !declared(context, &name) {
                        Some(LoadOutcome::Refused)
                    } else if self.loading.len() >= MAX_SOUND_LOADS_IN_FLIGHT || self.loading.contains_key(&load) || self.held.contains_key(&load) {
                        Some(LoadOutcome::Bound(String::from("MAX_SOUND_LOADS_IN_FLIGHT")))
                    } else {
                        None
                    };
                    if let Some(outcome) = outcome {
                        self.reports.push_back(SoundReport::Loaded { load, outcome });
                        continue;
                    }
                    self.loading.insert(load, Loading { context, bytes: Vec::new() });
                    ask(out, SoundAsk::Wanted { load, name })?;
                }
                SoundOperation::Release { load } => {
                    if self.loading.remove(&load).is_some() {
                        self.reports.push_back(SoundReport::Loaded { load, outcome: LoadOutcome::Cancelled });
                    }
                    if let Some(held) = self.held.remove(&load) {
                        for handle in held.handles {
                            self.generations.remove(&handle);
                        }
                    }
                }
                SoundOperation::StreamOpen { context, stream, channel: voice, from_ms, gain, flags, rate, name } => {
                    self.reserve(engine);
                    self.stop_stream(engine, out, StreamState::Stopped)?;
                    if !streams(context) {
                        self.reports.push_back(stream_report(stream, StreamState::Failed, 0, None, 0));
                        continue;
                    }
                    self.requests = self.requests.wrapping_add(1);
                    let request = self.requests;
                    self.feeder = Some(Feeder {
                        context,
                        stream,
                        voice,
                        gain,
                        page: (context == ContextId::Page).then_some(page),
                        name,
                        head: None,
                        request,
                        open: true,
                        buffer: Vec::new(),
                        start: 0,
                        room: u64::from(FETCH_WINDOW_BYTES),
                        next: 0,
                        began: 0,
                        pushed: 0,
                        since_us: None,
                        rate,
                        given: VecDeque::new(),
                        folded: 0,
                        folded_us: 0,
                        peaks: VecDeque::new(),
                        generation: 0,
                        doing: Doing::Idle,
                        from_ms,
                        wants_play: flags & STREAM_PAUSED == 0,
                        reported_us: 0,
                        seeked: false,
                    });
                    engine.script_stream_rate(rate);
                    ask(out, SoundAsk::StreamOpen { stream, request, name, from_byte: 0 })?;
                }
                SoundOperation::StreamControl { stream, control, value } => {
                    if self.feeder.as_ref().is_none_or(|feeder| feeder.stream != stream) {
                        continue;
                    }
                    self.control(control, value, engine, out)?;
                }
                SoundOperation::Play { .. }
                | SoundOperation::Stop { .. }
                | SoundOperation::Gain { .. }
                | SoundOperation::LocalStart { .. }
                | SoundOperation::LocalStop { .. }
                | SoundOperation::Clear { .. }
                | SoundOperation::Midi { .. }
                | SoundOperation::SystemExclusive { .. }
                | SoundOperation::Watch { .. } => {}
            }
        }
        Ok(())
    }

    /// Gives the request room for `bytes` more.
    fn grant(&mut self, out: &mut dyn Write, bytes: u64) -> Result<(), ProtocolError> {
        let Some(feeder) = self.feeder.as_mut().filter(|feeder| feeder.open) else { return Ok(()) };
        let held = u64::try_from(feeder.buffer.len()).unwrap_or(u64::MAX);
        let most = BUFFER.saturating_sub(held).saturating_sub(feeder.room);
        let bytes = bytes.min(most);
        if bytes == 0 {
            return Ok(());
        }
        feeder.room = feeder.room.saturating_add(bytes);
        let bytes = u32::try_from(bytes).unwrap_or(u32::MAX);
        ask(out, SoundAsk::StreamMore { stream: feeder.stream, request: feeder.request, bytes })
    }

    /// What a script asked of its stream.
    fn control(&mut self, control: StreamControl, value: u32, engine: &mut Engine, out: &mut dyn Write) -> Result<(), ProtocolError> {
        let now = engine.now_us();
        let Some(feeder) = self.feeder.as_mut() else { return Ok(()) };
        match control {
            StreamControl::Play => {
                feeder.wants_play = true;
                if matches!(feeder.doing, Doing::Paused | Doing::Idle) && feeder.head.is_some() {
                    feeder.doing = Doing::Waiting;
                    if feeder.head.as_ref().is_some_and(|head| feeder.next >= head.blocks) {
                        feeder.next = 0;
                    }
                    self.reposition(out)?;
                }
            }
            StreamControl::Pause => {
                let place = feeder.place(now);
                feeder.wants_play = false;
                if matches!(feeder.doing, Doing::Playing | Doing::Waiting | Doing::Ending) {
                    engine.script_control(feeder.voice, ControlOperation::Stop, 0, 0, 0, 0, None);
                }
                feeder.next = place;
                feeder.since_us = None;
                feeder.doing = if feeder.head.is_some() { Doing::Paused } else { Doing::Idle };
                let report = feeder.report(StreamState::Paused, now);
                self.reports.push_back(report);
            }
            StreamControl::Seek => {
                let Some(head) = &feeder.head else {
                    feeder.from_ms = value;
                    return Ok(());
                };
                let block = (value / BLOCK_MILLISECONDS).min(head.blocks);
                if matches!(feeder.doing, Doing::Playing | Doing::Waiting | Doing::Ending) {
                    engine.script_control(feeder.voice, ControlOperation::Stop, 0, 0, 0, 0, None);
                    feeder.doing = Doing::Waiting;
                }
                feeder.next = block;
                feeder.since_us = None;
                feeder.seeked = true;
                self.reposition(out)?;
                if let Some(feeder) = self.feeder.as_mut().filter(|feeder| !matches!(feeder.doing, Doing::Waiting)) {
                    feeder.seeked = false;
                    let report = feeder.report(StreamState::Seeked, now);
                    self.reports.push_back(report);
                }
            }
            StreamControl::Stop => self.stop_stream(engine, out, StreamState::Stopped)?,
            StreamControl::Rate => {
                // Checked again here: the batch's reader refused one past
                // the bounds already.
                let Some(rate) = u16::try_from(value).ok().filter(|rate| (MIN_STREAM_RATE..=MAX_STREAM_RATE).contains(rate)) else { return Ok(()) };
                feeder.rate = rate;
                engine.script_stream_rate(rate);
                let report = feeder.report(StreamState::RateChanged, now);
                self.reports.push_back(report);
            }
            StreamControl::Gain => {
                feeder.gain = u8::try_from(value).unwrap_or(u8::MAX);
                if matches!(feeder.doing, Doing::Playing | Doing::Ending) {
                    engine.script_control(feeder.voice, ControlOperation::Gain, SCRIPT_STREAM_HANDLE, feeder.generation, feeder.gain, 0, feeder.page);
                }
            }
        }
        Ok(())
    }

    /// Makes the bytes of the record holding the next block come: from
    /// what is held when it holds them, else from a new request.
    fn reposition(&mut self, out: &mut dyn Write) -> Result<(), ProtocolError> {
        let Some(feeder) = self.feeder.as_mut() else { return Ok(()) };
        let Some(head) = &feeder.head else { return Ok(()) };
        let stream = head.stream();
        let at = u64::try_from(stream.record_offset(stream.record_of(feeder.next))).unwrap_or(u64::MAX);
        let end = feeder.start.saturating_add(u64::try_from(feeder.buffer.len()).unwrap_or(u64::MAX));
        if at >= feeder.start && (at < end || (at == end && feeder.open)) {
            return Ok(());
        }
        if feeder.open {
            ask(out, SoundAsk::StreamClose { stream: feeder.stream, request: feeder.request })?;
        }
        self.requests = self.requests.wrapping_add(1);
        feeder.request = self.requests;
        feeder.open = true;
        feeder.buffer.clear();
        feeder.start = at;
        feeder.room = u64::from(FETCH_WINDOW_BYTES);
        ask(out, SoundAsk::StreamOpen { stream: feeder.stream, request: feeder.request, name: feeder.name, from_byte: at.min(MAX_STREAM_FILE_BYTES) })
    }

    /// Ends the stream, telling the script `state`.
    fn stop_stream(&mut self, engine: &mut Engine, out: &mut dyn Write, state: StreamState) -> Result<(), ProtocolError> {
        let Some(feeder) = self.feeder.take() else { return Ok(()) };
        if matches!(feeder.doing, Doing::Playing | Doing::Waiting | Doing::Ending) {
            engine.script_control(feeder.voice, ControlOperation::Stop, 0, 0, 0, 0, None);
        }
        if feeder.open {
            ask(out, SoundAsk::StreamClose { stream: feeder.stream, request: feeder.request })?;
        }
        self.reports.push_back(feeder.report(state, engine.now_us()));
        Ok(())
    }

    /// A context ended: its loads are cancelled and released now, and its
    /// stream ends at the next feed, which has the engine.
    pub fn context_closing(&mut self, context: ContextId) {
        self.loading.retain(|_, loading| loading.context != context);
        let released: Vec<u16> = self.held.iter().filter(|(_, held)| held.context == context).map(|(load, _)| *load).collect();
        for load in released {
            if let Some(held) = self.held.remove(&load) {
                for handle in held.handles {
                    self.generations.remove(&handle);
                }
            }
        }
        self.reports.clear();
        if !self.ended.contains(&context) {
            self.ended.push(context);
        }
    }

    /// The scripts stopped for good (section 3.5.1): the script host,
    /// which stops what a context played when it ends, can no longer, so
    /// the decoder does, at the next feed.
    pub fn scripts_stopped(&mut self) {
        self.context_closing(ContextId::Page);
        self.context_closing(ContextId::Channel);
        self.stopped = true;
    }

    /// A context's stream ends.
    fn context_ended(&mut self, context: ContextId, engine: &mut Engine, out: &mut dyn Write) -> Result<(), ProtocolError> {
        self.loading.retain(|_, loading| loading.context != context);
        let released: Vec<u16> = self.held.iter().filter(|(_, held)| held.context == context).map(|(load, _)| *load).collect();
        for load in released {
            if let Some(held) = self.held.remove(&load) {
                for handle in held.handles {
                    self.generations.remove(&handle);
                }
            }
        }
        if self.feeder.as_ref().is_some_and(|feeder| feeder.context == context) {
            let feeder = self.feeder.take();
            if let Some(feeder) = feeder {
                if matches!(feeder.doing, Doing::Playing | Doing::Waiting | Doing::Ending) {
                    engine.script_control(feeder.voice, ControlOperation::Stop, 0, 0, 0, 0, None);
                }
                if feeder.open {
                    ask(out, SoundAsk::StreamClose { stream: feeder.stream, request: feeder.request })?;
                }
            }
        }
        self.reports.clear();
        Ok(())
    }

    /// The fetcher's answer, through the trusted core.
    ///
    /// # Errors
    /// When an ask for the trusted core cannot be written to `out`.
    pub fn answered(&mut self, answer: SoundAnswer, engine: &mut Engine, out: &mut dyn Write) -> Result<(), ProtocolError> {
        match answer {
            SoundAnswer::Piece(piece) => {
                let Some(loading) = self.loading.get_mut(&piece.load) else { return Ok(()) };
                let at = u32::try_from(loading.bytes.len()).unwrap_or(u32::MAX);
                if piece.offset != at {
                    self.loading.remove(&piece.load);
                    self.reports.push_back(SoundReport::Loaded { load: piece.load, outcome: LoadOutcome::Failed });
                    return Ok(());
                }
                loading.bytes.extend_from_slice(&piece.bytes);
                if u32::try_from(loading.bytes.len()).unwrap_or(u32::MAX) >= piece.total {
                    let Some(loading) = self.loading.remove(&piece.load) else { return Ok(()) };
                    let outcome = self.load(&loading, engine, piece.load);
                    self.reports.push_back(SoundReport::Loaded { load: piece.load, outcome });
                }
            }
            SoundAnswer::Failed { load, reason: _ } => {
                if self.loading.remove(&load).is_some() {
                    self.reports.push_back(SoundReport::Loaded { load, outcome: LoadOutcome::Failed });
                }
            }
            SoundAnswer::StreamHead { stream, request, start_byte, total_bytes: _ } => {
                let Some(feeder) = self.feeder.as_mut().filter(|feeder| feeder.stream == stream && feeder.request == request) else { return Ok(()) };
                if start_byte != feeder.start {
                    return self.stream_failed(FetchFailure::Range, engine, out);
                }
            }
            SoundAnswer::StreamPiece { stream, request, bytes } => {
                let Some(feeder) = self.feeder.as_mut().filter(|feeder| feeder.stream == stream && feeder.request == request) else { return Ok(()) };
                let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                if length > feeder.room {
                    return self.stream_failed(FetchFailure::TooLarge, engine, out);
                }
                feeder.room = feeder.room.saturating_sub(length);
                feeder.buffer.extend_from_slice(&bytes);
                if feeder.head.is_none() && feeder.start == 0 {
                    match Stream::read(&feeder.buffer) {
                        Ok(stream) => {
                            let object = feeder.buffer.get(..stream.header_bytes).unwrap_or_default().to_vec();
                            // A label longer than a script may be told
                            // is a stream the decoder cannot tell of.
                            let Some(label) = crate::engine::script_sound::told_label(stream.label) else {
                                return self.stream_failed(FetchFailure::Status, engine, out);
                            };
                            feeder.head = Some(Head {
                                object,
                                packet_bytes: stream.packet_bytes,
                                blocks: stream.blocks,
                                header_bytes: stream.header_bytes,
                                label,
                                handle: stream.handle,
                                generation: stream.generation,
                            });
                            // The stream stands at the open's `from` before
                            // it reports its metadata, so that a stream
                            // opened paused reads where it will play from
                            // (section 3.5.9), not 0.
                            feeder.next = feeder.head.as_ref().map_or(0, |head| (feeder.from_ms / BLOCK_MILLISECONDS).min(head.blocks));
                            feeder.doing = if feeder.wants_play { Doing::Waiting } else { Doing::Paused };
                            let report = feeder.report(StreamState::Metadata, engine.now_us());
                            self.reports.push_back(report);
                            self.reposition(out)?;
                        }
                        Err(Refusal::Truncated) => {}
                        Err(_) => return self.stream_failed(FetchFailure::Status, engine, out),
                    }
                }
                self.feed(engine, out)?;
            }
            SoundAnswer::StreamEnd { stream, request } => {
                if let Some(feeder) = self.feeder.as_mut().filter(|feeder| feeder.stream == stream && feeder.request == request) {
                    feeder.open = false;
                }
            }
            SoundAnswer::StreamFailed { stream, request, reason } => {
                if self.feeder.as_ref().is_some_and(|feeder| feeder.stream == stream && feeder.request == request) {
                    if let Some(feeder) = self.feeder.as_mut() {
                        feeder.open = false;
                    }
                    return self.stream_failed(reason, engine, out);
                }
            }
        }
        Ok(())
    }

    fn stream_failed(&mut self, _reason: FetchFailure, engine: &mut Engine, out: &mut dyn Write) -> Result<(), ProtocolError> {
        self.stop_stream(engine, out, StreamState::Failed)
    }

    /// Reads a whole sound file into the receiver.
    fn load(&mut self, loading: &Loading, engine: &mut Engine, load: u16) -> LoadOutcome {
        let free: Vec<u8> = SCRIPT_SOUND_HANDLES.filter(|handle| !self.generations.contains_key(handle)).collect();
        let generation = self.next_generation();
        // Checked before anything reaches the receiver.
        let room = MAX_LOADED_MILLISECONDS.saturating_sub(self.held.values().map(|held| held.milliseconds).sum::<u64>());
        match engine.script_sound_load(&loading.bytes, &free, generation, room) {
            Ok(loaded) => {
                for handle in &loaded.handles {
                    self.generations.insert(*handle, generation);
                }
                self.held.insert(load, Held { context: loading.context, handles: loaded.handles, milliseconds: loaded.milliseconds });
                LoadOutcome::Loaded(loaded.sounds)
            }
            Err(LoadRefused::Handles) => LoadOutcome::Bound(String::from("MAX_SOUND_HANDLES")),
            Err(LoadRefused::Bound(bound)) => LoadOutcome::Bound(String::from(bound)),
            Err(LoadRefused::File(_)) => LoadOutcome::Refused,
        }
    }

    /// Gives the receiver the stream's next blocks, keeping its lead, and
    /// reports its place. Called at every wake and every piece.
    ///
    /// # Errors
    /// When an ask for the trusted core cannot be written to `out`.
    pub fn feed(&mut self, engine: &mut Engine, out: &mut dyn Write) -> Result<(), ProtocolError> {
        for context in core::mem::take(&mut self.ended) {
            self.context_ended(context, engine, out)?;
        }
        if core::mem::take(&mut self.stopped) {
            engine.script_sound_stopped();
        }
        let now = engine.now_us();
        let Some(feeder) = self.feeder.as_mut() else { return Ok(()) };
        let Some(head) = feeder.head.clone() else { return Ok(()) };
        let stream = head.stream();
        match feeder.doing {
            Doing::Idle | Doing::Paused => return Ok(()),
            Doing::Ending => {
                self.end_when_played(engine, &head, now);
                return Ok(());
            }
            Doing::Playing | Doing::Waiting => {}
        }
        // Blocks given and not yet played, beyond the place.
        let lead = feeder.pushed.saturating_sub(feeder.played(now));
        if feeder.doing == Doing::Playing && lead == 0 && feeder.next < head.blocks {
            // Ran dry: it waits, and a new generation begins when blocks come.
            feeder.next = feeder.began.saturating_add(feeder.pushed);
            engine.script_control(feeder.voice, ControlOperation::Stop, 0, 0, 0, 0, None);
            feeder.since_us = None;
            feeder.doing = Doing::Waiting;
            let report = feeder.report(StreamState::Waiting, now);
            self.reports.push_back(report);
            return Ok(());
        }
        if feeder.doing == Doing::Waiting {
            let available = feeder.available(&head);
            if available < LEAD_MIN_BLOCKS.min(head.blocks.saturating_sub(feeder.next)) {
                if available == 0 && !feeder.open {
                    self.reposition(out)?;
                }
                return Ok(());
            }
        }
        let mut given = 0_u32;
        // Once the lead has fallen to the least, the blocks that bring it
        // back up to the most; a stream that waited starts with the most.
        let lead_us = if feeder.doing == Doing::Waiting { 0 } else { feeder.lead_us(now) };
        let mut want = if feeder.doing == Doing::Playing && lead_us > LEAD_MIN_US { 0 } else { feeder.blocks_for(LEAD_MAX_US.saturating_sub(lead_us)) };
        let mut freed = 0_u64;
        while want > 0 && feeder.next < head.blocks {
            let index = stream.record_of(feeder.next);
            let offset = u64::try_from(stream.record_offset(index)).unwrap_or(u64::MAX);
            let blocks = stream.blocks_in(index);
            let length = framed_record_bytes(&head, blocks);
            let Some(from) = offset.checked_sub(feeder.start).and_then(|from| usize::try_from(from).ok()) else { break };
            let Some(record) = feeder.buffer.get(from..from.saturating_add(length)) else { break };
            let Ok(packets) = stream.data(index, record) else {
                return self.stream_failed(FetchFailure::Status, engine, out);
            };
            let first_in_record = index.saturating_mul(stream.per_record());
            let skip = feeder.next.saturating_sub(first_in_record);
            // The receiver joins a live sound at its newest block (the
            // engine's `Receiver::try_start`; section 12.8), so a new
            // generation's first block is given alone and played before
            // the rest of the lead is given: played after the whole lead,
            // the stream was joined at the lead's last block and the lead
            // before it was never heard (TODO-7928).
            let starting = feeder.doing == Doing::Waiting && given == 0;
            let most = if starting { 1 } else { u32::from(STREAM_PUSH_BLOCKS) };
            let take = (blocks.saturating_sub(skip)).min(most).min(want);
            let bytes = usize::from(head.packet_bytes);
            let begin = usize::try_from(skip).unwrap_or(usize::MAX).saturating_mul(bytes);
            let end = begin.saturating_add(usize::try_from(take).unwrap_or(0).saturating_mul(bytes));
            let Some(packets) = packets.get(begin..end) else { break };
            if starting {
                engine.script_stream_peaks_from(feeder.next, head.peak_blocks());
                // A new generation of the live sound, from this block.
                self.generation = self.generation.wrapping_add(1).max(FIRST_GENERATION);
                feeder.generation = self.generation;
                if !engine.script_stream_object(&head.object, feeder.generation) {
                    return self.stream_failed(FetchFailure::Status, engine, out);
                }
                feeder.began = feeder.next;
                feeder.pushed = 0;
                feeder.given.clear();
                feeder.folded = 0;
                feeder.folded_us = 0;
            }
            let first = u16::try_from(feeder.pushed & BLOCK_NUMBER_MASK).unwrap_or(0);
            engine.script_stream_blocks(feeder.generation, first, packets);
            if starting {
                engine.script_control(feeder.voice, ControlOperation::Play, SCRIPT_STREAM_HANDLE, feeder.generation, feeder.gain, 0, feeder.page);
            }
            feeder.pushed = feeder.pushed.saturating_add(take);
            feeder.note_given(take, now);
            feeder.next = feeder.next.saturating_add(take);
            given = given.saturating_add(take);
            want = want.saturating_sub(take);
            // A record wholly given is let go, and its room given again.
            if feeder.next >= first_in_record.saturating_add(blocks) {
                let drop = from.saturating_add(length);
                feeder.buffer.drain(..drop.min(feeder.buffer.len()));
                feeder.start = feeder.start.saturating_add(u64::try_from(drop).unwrap_or(u64::MAX));
                freed = freed.saturating_add(u64::try_from(drop).unwrap_or(u64::MAX));
            }
        }
        self.pushed(given, &head, now, engine);
        self.grant(out, freed)
    }

    /// An ending stream whose blocks have all played by `now` has ended:
    /// the last spans' peaks are reported, then its end.
    fn end_when_played(&mut self, engine: &mut Engine, head: &Head, now: u64) {
        let Some(feeder) = self.feeder.as_mut() else { return };
        if feeder.played(now) < feeder.pushed {
            return;
        }
        while let Some(peaks) = feeder.peaks_report(engine, head) {
            self.reports.push_back(peaks);
        }
        let report = feeder.report(StreamState::Ended, now);
        feeder.doing = Doing::Idle;
        feeder.next = head.blocks;
        feeder.wants_play = false;
        self.reports.push_back(report);
    }

    /// After a push of `given` blocks: a stream that waited has started
    /// (its play was given with its first block), one given its last block
    /// ends, and a playing one's place is reported.
    fn pushed(&mut self, given: u32, head: &Head, now: u64, engine: &mut Engine) {
        let Some(feeder) = self.feeder.as_mut() else { return };
        if feeder.doing == Doing::Waiting && given > 0 {
            feeder.since_us = Some(now);
            feeder.doing = Doing::Playing;
            let state = if core::mem::take(&mut feeder.seeked) { StreamState::Seeked } else { StreamState::Playing };
            let report = feeder.report(state, now);
            feeder.reported_us = now;
            self.reports.push_back(report);
        }
        if feeder.doing == Doing::Playing && feeder.next >= head.blocks {
            let last = u16::try_from(feeder.pushed.saturating_sub(1) & BLOCK_NUMBER_MASK).unwrap_or(0);
            engine.script_stream_end(feeder.generation, last);
            feeder.doing = Doing::Ending;
        }
        if feeder.doing == Doing::Playing && now.saturating_sub(feeder.reported_us) >= REPORT_US {
            feeder.reported_us = now;
            // Event 26 rides with the progress report (section 10.3).
            if let Some(peaks) = feeder.peaks_report(engine, head) {
                self.reports.push_back(peaks);
            }
            let report = feeder.report(StreamState::Progress, now);
            self.reports.push_back(report);
        }
    }
}

/// The bytes of a stream file's DATA record of `blocks` blocks.
fn framed_record_bytes(head: &Head, blocks: u32) -> usize {
    let packets = usize::try_from(blocks).unwrap_or(usize::MAX).saturating_mul(usize::from(head.packet_bytes));
    neoteletext_audio::RECORD_HEADER.saturating_add(neoteletext_audio::record::DATA_FIXED).saturating_add(packets).saturating_add(neoteletext_audio::RECORD_CRC)
}

fn stream_report(stream: u8, state: StreamState, position_ms: u32, duration_ms: Option<u32>, buffered_ms: u32) -> SoundReport {
    SoundReport::Stream(StreamReport { stream, state, position_ms, duration_ms, buffered_ms, label: String::new() })
}

impl Feeder {
    /// The next report of the stream's peaks (event 26): the spans the
    /// receiver decoded since, then the first run of them in order, at most
    /// [`STREAM_PEAKS_PER_REPORT`]; `None` when none waits.
    fn peaks_report(&mut self, engine: &mut Engine, head: &Head) -> Option<SoundReport> {
        let room = usize::try_from(STREAM_PEAK_SPANS).unwrap_or(usize::MAX);
        for span in engine.take_script_stream_peaks() {
            if self.peaks.len() < room {
                self.peaks.push_back(span);
            }
        }
        let (first, _) = *self.peaks.front()?;
        let mut peaks = Vec::new();
        while let Some(&(span, peak)) = self.peaks.front() {
            if peaks.len() >= STREAM_PEAKS_PER_REPORT || span != first.saturating_add(u32::try_from(peaks.len()).unwrap_or(u32::MAX)) {
                break;
            }
            peaks.push(peak);
            self.peaks.pop_front();
        }
        let span_ms = head.peak_blocks().saturating_mul(BLOCK_MILLISECONDS);
        Some(SoundReport::StreamPeaks(StreamPeaks { stream: self.stream, first, span_ms, peaks }))
    }

    /// The blocks from the next that the bytes held give whole.
    fn available(&self, head: &Head) -> u32 {
        let stream = head.stream();
        let end = self.start.saturating_add(u64::try_from(self.buffer.len()).unwrap_or(u64::MAX));
        let mut index = stream.record_of(self.next);
        let mut blocks = 0_u32;
        loop {
            let count = stream.blocks_in(index);
            let offset = u64::try_from(stream.record_offset(index)).unwrap_or(u64::MAX);
            let length = u64::try_from(framed_record_bytes(head, count)).unwrap_or(u64::MAX);
            if count == 0 || offset < self.start || offset.saturating_add(length) > end {
                break;
            }
            let first = index.saturating_mul(stream.per_record());
            blocks = blocks.saturating_add(first.saturating_add(count).saturating_sub(self.next.max(first)));
            index = index.saturating_add(1);
        }
        blocks
    }

    /// Notes `blocks` given at the rate now, folding the blocks before
    /// them that have played into [`Self::folded`], so that what is kept
    /// is at most the lead's blocks.
    fn note_given(&mut self, blocks: u32, now: u64) {
        match self.given.back_mut() {
            Some(last) if last.rate == self.rate => last.blocks = last.blocks.saturating_add(blocks),
            _ => self.given.push_back(Given { rate: self.rate, blocks }),
        }
        let elapsed = self.since_us.map_or(0, |since| now.saturating_sub(since));
        while let Some(first) = self.given.front().copied().filter(|first| self.folded_us.saturating_add(first.played_us()) <= elapsed) {
            self.folded = self.folded.saturating_add(first.blocks);
            self.folded_us = self.folded_us.saturating_add(first.played_us());
            self.given.pop_front();
        }
    }

    /// The time the generation's blocks given take to play, in
    /// microseconds.
    fn given_us(&self) -> u64 {
        self.given.iter().fold(self.folded_us, |sum, given| sum.saturating_add(given.played_us()))
    }

    /// The blocks that play in `played_us` at the rate now.
    fn blocks_for(&self, played_us: u64) -> u32 {
        let file_us = played_us.saturating_mul(u64::from(self.rate)).checked_div(u64::from(STREAM_RATE_UNIT)).unwrap_or(0);
        u32::try_from(file_us.checked_div(BLOCK_US).unwrap_or(0)).unwrap_or(u32::MAX)
    }

    /// The time the blocks given are ahead of what has played by `now`, in
    /// microseconds of played time; all of them before the generation
    /// plays.
    fn lead_us(&self, now: u64) -> u64 {
        self.given_us().saturating_sub(self.since_us.map_or(0, |since| now.saturating_sub(since)))
    }

    /// When a playing generation's lead falls to the least, and more
    /// blocks are to be pushed, on the engine's clock.
    fn push_due_us(&self) -> Option<u64> {
        let since = self.since_us?;
        Some(since.saturating_add(self.given_us()).saturating_sub(LEAD_MIN_US))
    }

    /// The blocks of the generation that have played by `now`: those
    /// folded, then each run of blocks given at its own rate.
    fn played(&self, now: u64) -> u32 {
        let Some(since) = self.since_us else { return 0 };
        let mut left = now.saturating_sub(since).saturating_sub(self.folded_us);
        let mut played = self.folded;
        for given in &self.given {
            let whole = given.played_us();
            if left < whole {
                let file_us = left.saturating_mul(u64::from(given.rate)).checked_div(u64::from(STREAM_RATE_UNIT)).unwrap_or(0);
                played = played.saturating_add(u32::try_from(file_us.checked_div(BLOCK_US).unwrap_or(0)).unwrap_or(u32::MAX));
                break;
            }
            left = left.saturating_sub(whole);
            played = played.saturating_add(given.blocks);
        }
        played.min(self.pushed)
    }

    /// The block that sounds at `now`.
    fn place(&self, now: u64) -> u32 {
        match self.doing {
            Doing::Playing | Doing::Ending => self.began.saturating_add(self.played(now)),
            Doing::Idle | Doing::Paused | Doing::Waiting => self.next,
        }
    }

    fn report(&self, state: StreamState, now: u64) -> SoundReport {
        let place = self.place(now);
        let buffered = self.began.saturating_add(self.pushed).saturating_sub(place);
        let label = if state == StreamState::Metadata { self.head.as_ref().map(|head| head.label.clone()).unwrap_or_default() } else { String::new() };
        SoundReport::Stream(StreamReport {
            stream: self.stream,
            state,
            position_ms: place.saturating_mul(BLOCK_MILLISECONDS),
            duration_ms: self.head.as_ref().map(Head::duration_ms),
            buffered_ms: buffered.saturating_mul(BLOCK_MILLISECONDS),
            label,
        })
    }
}

#[cfg(test)]
#[path = "sound_tests.rs"]
mod tests;
