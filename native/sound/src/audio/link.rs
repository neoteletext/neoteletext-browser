//! The sound helper's link to its instrument process (DEC-7605, TODO-7590).
//! A page's local sounds (page-rules.md RULE-60, RULE-62) are parsed and
//! rendered there, in a process confined as a decoder is, so that this
//! helper, which holds the sound server's socket, never reads a bank
//! image, a setup block or a MIDI message itself: it hands them on,
//! bounded and unread, and takes back only fixed-format blocks of samples
//! and meters (`protocol::instruments`), each checked as it is read.
//!
//! RULE-62's latency is kept (REQ-6535): no block is rendered ahead. As
//! the mixer pulls a local sound's next block on the audio thread, that
//! block's request goes with every MIDI message queued for it, and the
//! audio thread waits for the answer, as it waited for the instrument
//! when it ran on that thread. The request is encoded into a buffer on the
//! stack and the answer comes through a bounded channel from the link's
//! reader thread, so the audio thread neither allocates nor frees.
//!
//! The instrument process is untrusted: a block that does not come in its
//! time is silence, and after [`MISSES_BEFORE_GIVING_UP`] running, or any
//! message out of its bounds, or the end of its pipe, the link has failed
//! for good. Every local sound is then silent, its views are told their
//! local sounds were stopped (RULE-62's overrun report), and no request is
//! written again, so a stalled or hostile instrument process costs the
//! audio thread at most [`Deadlines::block`] a block for a few blocks.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError, TryLockError, Weak};
use std::time::{Duration, Instant};

use protocol::audio::LocalStart;
use protocol::instruments::{
    Block, ChannelMasks, FromInstruments, MAX_BLOCK_SAMPLES, MAX_RENDER_BYTES, METER_PARTS, PartMeter, Start, TAP_CHANNELS, TapBlock, ToInstruments,
    encode_render, read_from_instruments, write_to_instruments,
};

use super::buffer::{REFERENCE_RATE_HZ, USUAL_DEVICE_FRAMES};
use super::local::LOCAL_OVERRUN_BUFFERS;

// The link's block is the mixer's pulled block (RULE-62), and a whole
// block of taps, which the mixer keeps (the engine's DEC-7022 item 1);
// the link's channels are the mixer's voices, of which the highest is
// never heard by an effect. The instrument process asserts the link's
// against the effects' own (TODO-7796 step 2).
const _: () = assert!(MAX_BLOCK_SAMPLES == neoteletext_audio_mix::LOCAL_BLOCK_SAMPLES);
const _: () = assert!(MAX_BLOCK_SAMPLES == neoteletext_audio_mix::TAP_SAMPLES);
const _: () = assert!(TAP_CHANNELS + 1 == neoteletext_audio_mix::VOICES);

/// Microseconds in a second.
const MICROSECONDS_PER_SECOND: u64 = 1_000_000;
/// How long the audio thread waits for one block: one usual device buffer
/// (RULE-97: 480 frames at 48 kHz, 10 milliseconds). A block later than
/// that has cost the device its buffer whatever is done, so it is
/// silence; the instruments render a buffer of eight held notes in a
/// small part of it (RULE-62's measured figures, REQ-6535).
const BLOCK_DEADLINE: Duration = Duration::from_micros(USUAL_DEVICE_FRAMES as u64 * MICROSECONDS_PER_SECOND / REFERENCE_RATE_HZ as u64);
/// How long the reader of the trusted core waits for an instrument to be
/// made: on that thread alone, never the audio thread's. Making one and
/// reading its banks and setup block takes well under a millisecond; a
/// second covers a loaded machine, while an instrument process that
/// takes longer holds up the trusted core's next operations by no more.
const START_DEADLINE: Duration = Duration::from_secs(1);
/// Blocks running that did not come in their time, after which the link
/// has failed: as many as the buffers running after which RULE-62 stops a
/// view's local sounds for overrunning.
pub const MISSES_BEFORE_GIVING_UP: u32 = LOCAL_OVERRUN_BUFFERS;
/// Blocks the reader thread may hold for the audio thread: the one awaited
/// and every one that came too late before the link fails.
const BLOCKS_WAITING: usize = MISSES_BEFORE_GIVING_UP as usize + 1;
/// Answers to a start the reader thread may hold: starts are made one at a
/// time, and a start that is not answered in its time fails the link.
const STARTS_WAITING: usize = 1;

/// How long the link waits for its answers, and whether a buffer's own
/// time is a deadline too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deadlines {
    /// For one block, on the audio thread.
    pub block: Duration,
    /// For an instrument to be made.
    pub start: Duration,
    /// Whether a view whose local sounds take longer to render than the
    /// buffers they fill, for [`LOCAL_OVERRUN_BUFFERS`] running, is
    /// stopped (RULE-62): only where a device waits for each buffer
    /// (DEC-7681). Where none does, rendering slowly costs no one a
    /// buffer, and stopping the sounds would make what is rendered depend
    /// on the machine's load.
    pub overrun_stops: bool,
}

impl Deadlines {
    /// The browser's: a device buffer for a block, a second for a start,
    /// and a view that overruns its buffers stopped.
    pub const SHIPPED: Self = Self { block: BLOCK_DEADLINE, start: START_DEADLINE, overrun_stops: true };
    /// For rendering that no device waits for (`neoteletext-script-run`'s
    /// file) and for tests on a loaded machine: a block may take as long
    /// as a start, and a view is never stopped for overrunning, so a slow
    /// build never turns a note into silence.
    pub const PATIENT: Self = Self { block: START_DEADLINE, start: START_DEADLINE, overrun_stops: false };
    /// For sound rendered offline (`neoteletext-script-run render`,
    /// script-api.md section 3.5.11): no device waits, so a block is
    /// waited for as long as it takes to render, whatever the machine's
    /// load, and a view is never stopped. The wait is a ceiling against an
    /// instrument that has hung, not a budget.
    pub const OFFLINE: Self = Self { block: OFFLINE_CEILING, start: OFFLINE_CEILING, overrun_stops: false };
}

/// How long [`Deadlines::OFFLINE`] waits for a block or a start before
/// taking the instrument for hung: far past the slowest block measured,
/// 3.5 million instructions (DEC-7888), on any machine that runs the
/// browser.
const OFFLINE_CEILING: Duration = Duration::from_secs(60);

/// The sound helper's end of the link.
pub struct Link {
    /// The requests' pipe: the reader of the trusted core writes starts
    /// and ends with it held, the audio thread a block's request, without
    /// ever waiting for it (`try_lock`).
    requests: Mutex<Box<dyn Write + Send>>,
    /// The answers to starts, held by a start while it waits, so starts
    /// are made one at a time.
    started: Mutex<Receiver<(u32, bool)>>,
    /// The blocks, taken on the audio thread alone.
    blocks: Mutex<Receiver<Block>>,
    /// The link failed for good.
    failed: AtomicBool,
    /// The number the next local sound is given.
    next_local: AtomicU32,
    /// The number the next block's request is given.
    next_sequence: AtomicU32,
    /// Blocks running that did not come in their time.
    misses: AtomicU32,
    deadlines: Deadlines,
}

/// What became of a block's request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rendered {
    /// The request was written, with the messages queued for it; the
    /// block holds what came back, or silence if nothing came in time.
    Sent,
    /// The pipe was in use for a start: the block is silent and the
    /// messages wait for the next one.
    Busy,
    /// The link has failed: the block is silent and always will be.
    Lost,
}

impl Link {
    /// The link over the instrument process's two pipes: `requests` its
    /// standard input, `replies` its standard output, read on a thread of
    /// the link's own.
    #[must_use]
    pub fn new(requests: impl Write + Send + 'static, replies: impl Read + Send + 'static, deadlines: Deadlines) -> Arc<Self> {
        let (started_sender, started) = sync_channel(STARTS_WAITING);
        let (blocks_sender, blocks) = sync_channel(BLOCKS_WAITING);
        let link = Arc::new(Self {
            requests: Mutex::new(Box::new(requests)),
            started: Mutex::new(started),
            blocks: Mutex::new(blocks),
            failed: AtomicBool::new(false),
            next_local: AtomicU32::new(1),
            next_sequence: AtomicU32::new(1),
            misses: AtomicU32::new(0),
            deadlines,
        });
        let watched = Arc::downgrade(&link);
        std::thread::spawn(move || read_replies(replies, &started_sender, &blocks_sender, &watched));
        link
    }

    /// Whether a view whose local sounds overrun their buffers is stopped
    /// ([`Deadlines::overrun_stops`]).
    #[must_use]
    pub(super) fn overrun_stops(&self) -> bool {
        self.deadlines.overrun_stops
    }

    /// Whether the link has failed for good.
    #[must_use]
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    fn fail(&self, why: &str) {
        if !self.failed.swap(true, Ordering::Relaxed) {
            eprintln!("neoteletext-sound: the instrument process failed ({why}): local sounds are silent");
        }
    }

    /// Makes a local sound's instrument in the instrument process (RULE-60),
    /// with its banks and setup block, unread here: the local sound's
    /// number, or `None` when the instrument process made none (a family,
    /// variant or option it has no instrument for) or did not answer in
    /// time. Not on the audio thread: it waits.
    #[must_use]
    pub fn start(&self, start: &LocalStart, banks: Vec<Vec<u8>>) -> Option<u32> {
        if self.failed() {
            return None;
        }
        let started = self.started.lock().unwrap_or_else(PoisonError::into_inner);
        let local = self.next_local.fetch_add(1, Ordering::Relaxed);
        let message = ToInstruments::Start(Start {
            local,
            family: start.family,
            variant: start.variant,
            option: start.option,
            split: start.split,
            banks,
            setup: start.setup.clone(),
        });
        {
            let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
            if let Err(error) = write_to_instruments(&mut *requests, &message).and_then(|()| requests.flush().map_err(Into::into)) {
                drop(requests);
                self.fail(&error.to_string());
                return None;
            }
        }
        let deadline = Instant::now().checked_add(self.deadlines.start)?;
        loop {
            match started.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok((answered, made)) if answered == local => return made.then_some(local),
                // An answer to an earlier start: none is awaited but this.
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {
                    self.fail("no instrument made in time");
                    return None;
                }
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    /// Renders the next block of local sound `local` into `out`, which is
    /// at most [`MAX_BLOCK_SAMPLES`] long, after `midi` and, if `release`,
    /// every note released (RULE-62), an effect from `taps`; and keeps
    /// each part's meter after it in `meters` and the sound's channel
    /// masks in `masks`. On the audio thread: no allocation, and a wait of
    /// at most [`Deadlines::block`].
    #[allow(
        clippy::too_many_arguments,
        reason = "each is one field of the request or one place its answer goes, on the audio thread, which builds no struct to hold them"
    )]
    pub(super) fn render(
        &self,
        local: u32,
        release: bool,
        midi: &[[u8; 3]],
        taps: &TapBlock,
        out: &mut [i16],
        meters: &mut [PartMeter; METER_PARTS],
        masks: &mut ChannelMasks,
    ) -> Rendered {
        out.fill(0);
        if self.failed() {
            return Rendered::Lost;
        }
        let sequence = self.next_sequence.fetch_add(1, Ordering::Relaxed);
        let mut request = [0_u8; MAX_RENDER_BYTES];
        let Ok(length) = encode_render(&mut request, local, sequence, release, out.len(), midi, taps) else {
            // Only a block out of the mixer's bounds: the trusted core
            // checked every message, and the queue holds no more than a
            // request carries.
            return Rendered::Sent;
        };
        let mut requests = match self.requests.try_lock() {
            Ok(requests) => requests,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return Rendered::Busy,
        };
        let written = requests.write_all(request.get(..length).unwrap_or_default()).and_then(|()| requests.flush());
        drop(requests);
        if written.is_err() {
            self.fail("its pipe closed");
            return Rendered::Lost;
        }
        let blocks = self.blocks.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(deadline) = Instant::now().checked_add(self.deadlines.block) else { return Rendered::Sent };
        loop {
            match blocks.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(block) if block.sequence == sequence => {
                    if block.count != out.len() {
                        drop(blocks);
                        self.fail("a block of the wrong length");
                        return Rendered::Lost;
                    }
                    out.copy_from_slice(block.samples());
                    *meters = block.meters;
                    *masks = block.masks;
                    self.misses.store(0, Ordering::Relaxed);
                    return Rendered::Sent;
                }
                // A block that came after its time: dropped.
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {
                    drop(blocks);
                    if self.misses.fetch_add(1, Ordering::Relaxed) >= MISSES_BEFORE_GIVING_UP.saturating_sub(1) {
                        self.fail("its blocks stopped coming in time");
                    }
                    return Rendered::Sent;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    drop(blocks);
                    self.fail("its pipe closed");
                    return Rendered::Lost;
                }
            }
        }
    }

    /// One system exclusive message for a local sound, from a script
    /// (RULE-63's `LocalSystemExclusive`), unread here: the instrument
    /// process checks it against the family's interface. Never on the
    /// audio thread: it may wait for the pipe while a block's request is
    /// written.
    pub(super) fn system_exclusive(&self, local: u32, bytes: Vec<u8>) {
        if self.failed() {
            return;
        }
        let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let message = ToInstruments::SystemExclusive { local, bytes };
        if let Err(error) = write_to_instruments(&mut *requests, &message).and_then(|()| requests.flush().map_err(Into::into)) {
            drop(requests);
            self.fail(&error.to_string());
        }
    }

    /// The local sound ended: its instrument is forgotten. Never on the
    /// audio thread.
    pub(super) fn end(&self, local: u32) {
        if self.failed() {
            return;
        }
        let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = write_to_instruments(&mut *requests, &ToInstruments::End { local }).and_then(|()| requests.flush().map_err(Into::into)) {
            drop(requests);
            self.fail(&error.to_string());
        }
    }
}

/// The link's reader: every answer of the instrument process, read and
/// checked (`read_from_instruments`), handed to whoever waits for it,
/// until its pipe ends or it breaks a bound, when the link has failed.
fn read_replies(replies: impl Read, started: &SyncSender<(u32, bool)>, blocks: &SyncSender<Block>, link: &Weak<Link>) {
    let mut replies = std::io::BufReader::new(replies);
    let why = loop {
        match read_from_instruments(&mut replies) {
            // A full channel holds answers no one waits for: this one is
            // dropped, and its waiter, if any, times out.
            Ok(Some(FromInstruments::Started { local, made })) => {
                let _ = started.try_send((local, made));
            }
            Ok(Some(FromInstruments::Block(block))) => {
                let _ = blocks.try_send(block);
            }
            Ok(None) => break String::from("its pipe closed"),
            Err(error) => break format!("a bad message: {error}"),
        }
    };
    if let Some(link) = link.upgrade() {
        link.fail(&why);
    }
}
