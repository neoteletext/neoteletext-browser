//! The sound helper's link to its instrument process (DEC-7605, TODO-7590).
//! A page's local sounds (page-rules.md RULE-60, RULE-62) are parsed and
//! rendered there, in a process confined as a decoder is, so that this
//! helper, which holds the sound server's socket, never reads a bank
//! image, a setup block or a MIDI message itself: it hands them on,
//! bounded and unread, and takes back only fixed-format blocks of samples
//! and meters (`protocol::instruments`), each checked as it is decoded.
//!
//! **Asked a block ahead, read when played** (TODO-8086, the pattern of a
//! web browser's audio output: its audio thread takes the buffer asked for
//! at its last callback and at once asks for the next). At each 128-sample
//! step the audio thread gathers the block of each device it asked for at
//! the step before, then asks for the next, with the messages due in it
//! (`local.rs`): the instrument process renders a block while the mix
//! plays the one before, rather than while the audio thread waits. A
//! message is placed in the block that holds its sample at its own offset,
//! so the lead delays every message by the same block, 2.67 milliseconds
//! (REQ-6535), and never reorders two. A strip's first blocks, which no
//! step before asked for, are asked and gathered in their own step. Every
//! device of every instrument process is asked before any block is waited
//! for (DEC-7888 item 3), so the processes, one per channel identity,
//! render on their own cores at once.
//!
//! **Waiting on the pipe itself.** No thread stands between the audio
//! thread and the instrument process: the audio thread waits until the
//! reply pipe is readable (`confine::wait_readable`, to the microsecond),
//! reads what has come without blocking and decodes it in place
//! (`protocol::instruments::decode_from_instruments`), so it neither
//! allocates nor frees, and no other thread's turn on a processor comes
//! between a block's arrival and its use. The instrument process writes
//! each answer in one write, within the bytes a pipe writes whole, so one
//! wake is one whole answer. A block's request is written to a pipe as
//! before: one request is a few dozen bytes. The reader of the trusted
//! core reads the same pipe for a start's answer, under the same lock,
//! which either thread holds only to read what is there, never to wait.
//! On Windows an anonymous pipe cannot be waited on with a time limit, so
//! a thread copies its bytes as they come and the audio thread waits on
//! those (`replies.rs`); everything after the bytes is the same.
//!
//! **Until the device needs the samples, and no longer.** Every wait of a
//! device buffer ends at one deadline, [`buffer_deadline`]: the buffer's
//! start, plus [`LOCAL_RENDER_SHARE_PERCENT`] of the buffer's own time, the
//! time left before the device needs the samples with the rest kept for
//! mixing and the limiter (DEC-7888 items 1 and 3). The samples stay in a
//! pipe: shared memory would need a mapping made and handed over by the
//! broker on three systems, and a block is 317 bytes, one copy.
//!
//! **A late block is silence, never a stop.** A block that has not come by
//! its deadline is silence, and counted ([`Link::silences`], in the audio
//! trace); when it comes it is passed over by its sequence, stale, and the
//! process catches up with the next. A device whose request before last is
//! still unanswered is not asked again until it is, its block silence too,
//! so a process that falls behind holds at most two requests of each
//! device and the pipe never fills with requests it will never answer in
//! time. The link fails for good only on what a working process never
//! does: a message out of its bounds, a block it was not asked for or out
//! of order, an answer to no start, the end of its pipe, or no answer at
//! all for [`Deadlines::answer`], a process stuck. Every local sound is
//! then silent, its views are told their local sounds were stopped
//! (RULE-62's overrun report, which the trusted strip shows), and no
//! request is written again.

use std::fs::File;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use protocol::audio::LocalStart;
use protocol::instruments::{
    Block, ChannelMasks, FromInstruments, MAX_BLOCK_SAMPLES, MAX_FROM_INSTRUMENTS_FRAME, MAX_INSTRUMENTS, MAX_RENDER_BYTES, METER_PARTS, PartMeter,
    PlacedBytes, RenderHead, Start, TAP_CHANNELS, TapBlock, ToInstruments, decode_from_instruments, encode_render, write_to_instruments,
};

use replies::Replies;
pub use replies::ReplyEnd;

mod replies;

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
/// The share of each device buffer's time the audio thread may spend
/// waiting on local sounds, in per cent (DEC-7888 item 1,
/// `LOCAL_RENDER_SHARE`, script-api.md section 3.5.2): the rest is left for
/// mixing, the limiter and scheduling jitter. Starred in the specification
/// until the mixer's own cost per view is measured.
pub const LOCAL_RENDER_SHARE_PERCENT: u64 = 70;
/// Per cent of a whole.
const PERCENT: u64 = 100;
/// How long the reader of the trusted core waits for an instrument to be
/// made: on that thread alone, never the audio thread's. Making one and
/// reading its banks and setup block takes well under a millisecond; a
/// second covers a loaded machine, while an instrument process that
/// takes longer holds up the trusted core's next operations by no more.
const START_DEADLINE: Duration = Duration::from_secs(1);
/// How long a process may owe an answer before it is taken for stuck and
/// its link fails (TODO-8086). A working process answers a block in about
/// a millisecond on oldvga, the slowest machine measured (synth303's
/// greatest, 1,017 microseconds, December 2026), and a fair scheduler
/// gives a runnable process its turn within a few of its slices however
/// loaded the machine (oldvga's 4-thread hog delayed the instrument
/// process by single milliseconds): a second owed is hundreds of times
/// either, the same second the trusted core gives an instrument to be
/// made, while a page silent for a second has already been heard to stop.
const ANSWER_CEILING: Duration = START_DEADLINE;
/// How long [`Deadlines::OFFLINE`] waits for a block or a start before
/// taking the instrument for hung: far past the slowest block measured,
/// 3.5 million instructions (DEC-7888), on any machine that runs the
/// browser.
const OFFLINE_CEILING: Duration = Duration::from_secs(60);
/// The requests of one device the process may owe at once: the block asked
/// a step ahead, and the one before it, if it came late. A device whose
/// request before last is unanswered is not asked again (`local.rs`).
pub(super) const REQUESTS_IN_FLIGHT: usize = 2;
/// The blocks held for their gathers, each in the place its sequence
/// gives it: every request the process may owe, so no two owed share a
/// place.
const HELD_BLOCKS: usize = REQUESTS_IN_FLIGHT * MAX_INSTRUMENTS;
/// The answers read at once: one step's of the page with the most devices
/// measured, orbital defence's nine (regisdemo page 541), with room.
const READ_FRAMES: usize = 16;
/// The bytes read at once.
const READ_BYTES: usize = READ_FRAMES * MAX_FROM_INSTRUMENTS_FRAME;

/// How long the link waits for its answers, and whether a buffer's own
/// time is a deadline too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deadlines {
    /// For one block, on the audio thread. `None` where a device waits
    /// for each buffer: the wait ends at the buffer's deadline
    /// ([`buffer_deadline`]), the time left before the device needs the
    /// samples. `Some` where no device waits: as long as this from the
    /// request, a ceiling against an instrument that has hung, not a
    /// budget.
    pub block: Option<Duration>,
    /// For an instrument to be made.
    pub start: Duration,
    /// For any answer owed, after which the process is stuck and its link
    /// fails.
    pub answer: Duration,
    /// Whether a view whose local sounds take longer to render than the
    /// buffers they fill, for [`LOCAL_OVERRUN_BUFFERS`] running, is
    /// stopped (RULE-62): only where a device waits for each buffer
    /// (DEC-7681). Where none does, rendering slowly costs no one a
    /// buffer, and stopping the sounds would make what is rendered depend
    /// on the machine's load.
    ///
    /// [`LOCAL_OVERRUN_BUFFERS`]: super::LOCAL_OVERRUN_BUFFERS
    pub overrun_stops: bool,
}

impl Deadlines {
    /// The browser's: a block waited for until the buffer's deadline, a
    /// second for a start or any answer, and a view that overruns its
    /// buffers stopped.
    pub const SHIPPED: Self = Self { block: None, start: START_DEADLINE, answer: ANSWER_CEILING, overrun_stops: true };
    /// For rendering that no device waits for (`neoteletext-script-run`'s
    /// file) and for tests on a loaded machine: a block may take as long
    /// as a start, and a view is never stopped for overrunning, so a slow
    /// build never turns a note into silence.
    pub const PATIENT: Self = Self { block: Some(START_DEADLINE), start: START_DEADLINE, answer: ANSWER_CEILING, overrun_stops: false };
    /// For sound rendered offline (`neoteletext-script-run render`,
    /// script-api.md section 3.5.11): no device waits, so a block is
    /// waited for as long as it takes to render, whatever the machine's
    /// load, and a view is never stopped. The wait is a ceiling against an
    /// instrument that has hung, not a budget.
    pub const OFFLINE: Self = Self { block: Some(OFFLINE_CEILING), start: OFFLINE_CEILING, answer: OFFLINE_CEILING, overrun_stops: false };
}

/// When the waits on local sounds of a device buffer of `frames` at
/// `rate_hz`, begun at `began`, end (DEC-7888 item 3, TODO-8086): when
/// [`LOCAL_RENDER_SHARE_PERCENT`] of the buffer's own time has passed. The
/// device asks for a buffer while the one before plays, so the samples
/// are needed within one buffer's time of the ask; the share left after
/// the deadline is for mixing and the limiter. It follows the buffer
/// RULE-97's policy has the device open with: 3,733 microseconds for the
/// small buffer of 256 frames at 48 kHz, 14,933 for 1,024. A buffer
/// rendered in pieces (`SCRATCH_FRAMES`) has a deadline for each, which
/// together are the buffer's.
#[must_use]
pub(super) fn buffer_deadline(began: Instant, frames: usize, rate_hz: u32) -> Instant {
    let frames = u64::try_from(frames).unwrap_or(u64::MAX);
    let rate_hz = u64::from(rate_hz.max(1));
    let share_us =
        frames.saturating_mul(MICROSECONDS_PER_SECOND).saturating_mul(LOCAL_RENDER_SHARE_PERCENT).checked_div(rate_hz.saturating_mul(PERCENT)).unwrap_or(0);
    began.checked_add(Duration::from_micros(share_us)).unwrap_or(began)
}

/// The blocks a link played as silence (TODO-8086), each counted once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Silences {
    /// Blocks that had not come by their deadline.
    pub late: u64,
    /// Blocks not asked for, while the device's request before last was
    /// unanswered or a start held the pipe.
    pub held_back: u64,
}

/// The sound helper's end of the link.
pub struct Link {
    /// The requests' pipe: the reader of the trusted core writes starts
    /// and ends with it held, the audio thread a block's request, without
    /// ever waiting for it (`try_lock`).
    requests: Mutex<Box<dyn Write + Send>>,
    /// The answers' pipe, waited on without a lock.
    replies: Replies,
    /// What was read of it: held by either reader only while it reads
    /// what has come, never while it waits.
    reading: Mutex<Reading>,
    /// Starts are made one at a time.
    starting: Mutex<()>,
    /// The link failed for good.
    failed: AtomicBool,
    /// The number the next local sound is given.
    next_local: AtomicU32,
    /// The sequence of the last block asked for, 0 before any.
    asked: AtomicU32,
    /// The sequence of the last block that came, 0 before any: the process
    /// answers in the order asked.
    answered: AtomicU32,
    /// Microseconds from `epoch` to when the process last answered, or
    /// was asked with nothing owed: it is stuck once it owes an answer
    /// longer than [`Deadlines::answer`] after it.
    progress_us: AtomicU64,
    epoch: Instant,
    /// Blocks played as silence, as [`Silences`] counts them.
    late: AtomicU64,
    held_back: AtomicU64,
    deadlines: Deadlines,
}

/// The bytes read from the answers' pipe and not yet decoded, the blocks
/// decoded and not yet gathered, and the answer to the start awaited.
struct Reading {
    bytes: Box<[u8; READ_BYTES]>,
    length: usize,
    held: Box<[Option<Block>]>,
    /// The local sound whose start awaits its answer.
    starting: Option<u32>,
    /// That answer, once read: whether its instrument was made.
    started: Option<bool>,
}

impl Reading {
    /// The place of the block of `sequence` among the held.
    fn place(&mut self, sequence: u32) -> Option<&mut Option<Block>> {
        let length = u32::try_from(self.held.len()).ok()?;
        self.held.get_mut(usize::try_from(sequence.checked_rem(length)?).ok()?)
    }
}

/// Whether sequence `later` comes after `earlier`: sequences count up and
/// wrap, so the one ahead is the one less than half the sequences ahead.
const fn after(later: u32, earlier: u32) -> bool {
    /// Half the sequences.
    const HALF: u32 = u32::MAX / 2;
    let ahead = later.wrapping_sub(earlier);
    ahead != 0 && ahead <= HALF
}

/// What became of a block's request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asked {
    /// The request was written, with the messages placed in it: its block
    /// is to be gathered by this sequence.
    Sent(u32),
    /// The pipe was in use for a start: the block is silent and the
    /// messages wait for the next one.
    Busy,
    /// The link has failed: the block is silent and always will be.
    Lost,
}

/// What became of a gather.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Gathered {
    /// The block came.
    Came,
    /// It did not come by its deadline: silence.
    Late,
    /// The link has failed.
    Lost,
}

impl Link {
    /// The link over the instrument process's two pipes: `requests` its
    /// standard input, `replies` its standard output.
    #[must_use]
    pub fn new(requests: impl Write + Send + 'static, replies: impl Into<ReplyEnd>, deadlines: Deadlines) -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Box::new(requests)),
            replies: Replies::new(File::from(replies.into())),
            reading: Mutex::new(Reading {
                bytes: Box::new([0; READ_BYTES]),
                length: 0,
                held: vec![None; HELD_BLOCKS].into_boxed_slice(),
                starting: None,
                started: None,
            }),
            starting: Mutex::new(()),
            failed: AtomicBool::new(false),
            next_local: AtomicU32::new(1),
            asked: AtomicU32::new(0),
            answered: AtomicU32::new(0),
            progress_us: AtomicU64::new(0),
            epoch: Instant::now(),
            late: AtomicU64::new(0),
            held_back: AtomicU64::new(0),
            deadlines,
        })
    }

    /// Whether a view whose local sounds overrun their buffers is stopped
    /// ([`Deadlines::overrun_stops`]), and its sounds stepped down by the
    /// render budget (DEC-7888 item 4).
    #[must_use]
    pub(super) fn overrun_stops(&self) -> bool {
        self.deadlines.overrun_stops
    }

    /// When a gather stops waiting for this process's block, gathered at
    /// `gathered_at` in a buffer whose waits end at `buffer_deadline`: at
    /// that deadline, or where no device waits, the link's ceiling after
    /// the gather began.
    #[must_use]
    pub(super) fn block_deadline(&self, gathered_at: Instant, buffer_deadline: Instant) -> Instant {
        match self.deadlines.block {
            None => buffer_deadline,
            Some(ceiling) => gathered_at.checked_add(ceiling).unwrap_or(gathered_at),
        }
    }

    /// Whether the link has failed for good.
    #[must_use]
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    /// The blocks played as silence so far, for the audio trace.
    #[must_use]
    pub fn silences(&self) -> Silences {
        Silences { late: self.late.load(Ordering::Relaxed), held_back: self.held_back.load(Ordering::Relaxed) }
    }

    /// The process is about to be ended, its identity's last view gone:
    /// nothing more plays through the link, and its end is no failure to
    /// report.
    pub fn let_go(&self) {
        self.failed.store(true, Ordering::Relaxed);
    }

    fn fail(&self, why: &str) {
        if !self.failed.swap(true, Ordering::Relaxed) {
            eprintln!("neoteletext-sound: the instrument process failed ({why}): local sounds are silent");
        }
    }

    /// Microseconds since the link was made.
    fn now_us(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    /// Fails the link if the process has owed an answer longer than
    /// [`Deadlines::answer`]: stuck, not slow.
    fn check_stuck(&self) {
        if self.asked.load(Ordering::Relaxed) == self.answered.load(Ordering::Relaxed) {
            return;
        }
        let owed_us = self.now_us().saturating_sub(self.progress_us.load(Ordering::Relaxed));
        if u128::from(owed_us) > self.deadlines.answer.as_micros() {
            self.fail("it answered nothing for as long as an answer may take");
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
        let _one_at_a_time = self.starting.lock().unwrap_or_else(PoisonError::into_inner);
        let local = self.next_local.fetch_add(1, Ordering::Relaxed);
        {
            let mut reading = self.reading.lock().unwrap_or_else(PoisonError::into_inner);
            reading.starting = Some(local);
            reading.started = None;
        }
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
            {
                let mut reading = self.reading.lock().unwrap_or_else(PoisonError::into_inner);
                if let Err(why) = self.read_come(&mut reading) {
                    drop(reading);
                    self.fail(&why);
                    return None;
                }
                if let Some(made) = reading.started.take() {
                    return made.then_some(local);
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.fail("no instrument made in time");
                return None;
            }
            if let Err(error) = self.replies.wait(left) {
                self.fail(&error.to_string());
                return None;
            }
            if self.failed() {
                return None;
            }
        }
    }

    /// Whether the process still owes the block asked for as `sequence`,
    /// once what it has written is read: a device that owes its request
    /// before last is not asked again until it is answered, or the process
    /// is found stuck. On the audio thread: no wait.
    #[must_use]
    pub(super) fn owes(&self, sequence: u32) -> bool {
        let mut reading = self.reading.lock().unwrap_or_else(PoisonError::into_inner);
        let read = self.read_come(&mut reading);
        drop(reading);
        if let Err(why) = read {
            self.fail(&why);
            return false;
        }
        let owed = after(sequence, self.answered.load(Ordering::Relaxed));
        if owed {
            self.check_stuck();
        }
        owed
    }

    /// A block played as silence without being asked for.
    pub(super) fn held_back(&self) {
        self.held_back.fetch_add(1, Ordering::Relaxed);
    }

    /// Asks for the next block of local sound `local`, `samples` long, with
    /// the messages `placed` in it, every note released at `release`, held
    /// to half its voices while `fewer_voices`, and an effect's `taps`:
    /// the request is written and not waited for (DEC-7888 item 3). On the
    /// audio thread: no allocation, and no wait for the pipe, which a start
    /// may hold.
    pub(super) fn ask(&self, local: u32, release: Option<u8>, fewer_voices: bool, samples: usize, placed: &PlacedBytes, taps: &TapBlock) -> Asked {
        if self.failed() {
            return Asked::Lost;
        }
        let mut requests = match self.requests.try_lock() {
            Ok(requests) => requests,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return Asked::Busy,
        };
        // Sequences are given with the pipe held, so they go out in order.
        let last = self.asked.load(Ordering::Relaxed);
        let sequence = last.wrapping_add(1);
        let mut request = [0_u8; MAX_RENDER_BYTES];
        let Ok(length) = encode_render(&mut request, RenderHead { local, sequence, release, fewer_voices, samples }, placed, taps) else {
            // Only a block out of the mixer's bounds: every message was
            // checked as it was placed.
            return Asked::Busy;
        };
        // The clock of an owed answer starts with the first request owed.
        if last == self.answered.load(Ordering::Relaxed) {
            self.progress_us.store(self.now_us(), Ordering::Relaxed);
        }
        // Before the write: its answer may be read on another thread at
        // once, and must not be taken for one never asked.
        self.asked.store(sequence, Ordering::Relaxed);
        let written = requests.write_all(request.get(..length).unwrap_or_default()).and_then(|()| requests.flush());
        drop(requests);
        if written.is_err() {
            self.fail("its pipe closed");
            return Asked::Lost;
        }
        Asked::Sent(sequence)
    }

    /// Takes the block asked for as `sequence` into `out`, which is as long
    /// as the block asked for, and keeps each part's meter after it in
    /// `meters` and the sound's channel masks in `masks`; waiting on the
    /// pipe until `deadline` at most. A block that has not come by then is
    /// silence, and counted. On the audio thread: no allocation.
    pub(super) fn gather(
        &self,
        sequence: u32,
        deadline: Instant,
        out: &mut [i16],
        meters: &mut [PartMeter; METER_PARTS],
        masks: &mut ChannelMasks,
    ) -> Gathered {
        out.fill(0);
        loop {
            if self.failed() {
                return Gathered::Lost;
            }
            {
                let mut reading = self.reading.lock().unwrap_or_else(PoisonError::into_inner);
                if let Err(why) = self.read_come(&mut reading) {
                    drop(reading);
                    self.fail(&why);
                    return Gathered::Lost;
                }
                let came = reading.place(sequence).and_then(|place| place.take_if(|block| block.sequence == sequence));
                drop(reading);
                if let Some(block) = came {
                    if block.count != out.len() {
                        self.fail("a block of the wrong length");
                        return Gathered::Lost;
                    }
                    out.copy_from_slice(block.samples());
                    *meters = block.meters;
                    *masks = block.masks;
                    return Gathered::Came;
                }
            }
            // Answered and not held: it was passed over and will not come.
            let owed = after(sequence, self.answered.load(Ordering::Relaxed));
            let left = deadline.saturating_duration_since(Instant::now());
            if !owed || left.is_zero() {
                self.late.fetch_add(1, Ordering::Relaxed);
                self.check_stuck();
                return Gathered::Late;
            }
            if let Err(error) = self.replies.wait(left) {
                self.fail(&error.to_string());
                return Gathered::Lost;
            }
        }
    }

    /// Reads what the process has written, without waiting, and decodes
    /// every whole answer in it: a block held in its place for its gather,
    /// passing over the stale one there; a start's answer for its start.
    /// An error, the link's failure, for anything a working process never
    /// sends. Nothing is allocated but on an error.
    fn read_come(&self, reading: &mut Reading) -> Result<(), String> {
        loop {
            let length = reading.length;
            // Never empty: every whole answer is decoded as it is read, and
            // what is left is less than one.
            let Some(free) = reading.bytes.get_mut(length..).filter(|free| !free.is_empty()) else { return Err(String::from("an answer past its bound")) };
            let read = match self.replies.read_now(free) {
                Ok(None) => return Ok(()),
                Ok(Some(0)) => return Err(String::from("its pipe closed")),
                Ok(Some(read)) => read,
                Err(error) => return Err(error.to_string()),
            };
            reading.length = length.saturating_add(read);
            self.decode(reading)?;
        }
    }

    /// Decodes every whole answer read, keeping the part of one still to
    /// come.
    fn decode(&self, reading: &mut Reading) -> Result<(), String> {
        let mut used = 0_usize;
        loop {
            let come = reading.bytes.get(used..reading.length).unwrap_or_default();
            let Some((answer, length)) = decode_from_instruments(come).map_err(|error| format!("a bad message: {error}"))? else { break };
            used = used.saturating_add(length);
            match answer {
                FromInstruments::Block(block) => {
                    let (answered, asked) = (self.answered.load(Ordering::Relaxed), self.asked.load(Ordering::Relaxed));
                    // In the order asked, each once, none never asked.
                    if !after(block.sequence, answered) || after(block.sequence, asked) {
                        return Err(format!("a block it was not asked for, or out of order (sequence {})", block.sequence));
                    }
                    self.answered.store(block.sequence, Ordering::Relaxed);
                    self.progress_us.store(self.now_us(), Ordering::Relaxed);
                    let sequence = block.sequence;
                    if let Some(place) = reading.place(sequence) {
                        *place = Some(block);
                    }
                }
                FromInstruments::Started { local, made } => {
                    if reading.starting != Some(local) {
                        return Err(String::from("an answer to no start"));
                    }
                    reading.starting = None;
                    reading.started = Some(made);
                    self.progress_us.store(self.now_us(), Ordering::Relaxed);
                }
            }
        }
        let length = reading.length;
        reading.bytes.copy_within(used..length, 0);
        reading.length = length.saturating_sub(used);
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    /// TODO-8086 (DEC-7888 item 3): every wait of a device buffer ends at
    /// one deadline, `LOCAL_RENDER_SHARE` of the buffer's own time after it
    /// began, the time left before the device needs its samples with the
    /// rest for mixing: 3,733 microseconds for the small buffer of 256
    /// frames at 48 kHz, 14,933 for 1,024, and the same time at another
    /// rate. Fails on the code before it, whose waits were each step's
    /// share of that time (it does not compile there).
    #[test]
    fn a_buffers_waits_end_at_its_deadline() {
        let began = Instant::now();
        let deadline = |frames, rate_hz| buffer_deadline(began, frames, rate_hz).duration_since(began);
        assert_eq!(deadline(256, 48_000), Duration::from_micros(3_733), "70 per cent of 5.33 milliseconds");
        assert_eq!(deadline(1_024, 48_000), Duration::from_micros(14_933), "70 per cent of 21.33 milliseconds");
        assert_eq!(deadline(441, 44_100), Duration::from_millis(7), "70 per cent of 10 milliseconds");
        assert_eq!(deadline(0, 0), Duration::ZERO, "no buffer, no wait");
    }

    /// Sequences wrap: the one after is the one less than half the
    /// sequences ahead, and none is after itself.
    #[test]
    fn a_sequence_is_after_another_across_the_wrap() {
        assert!(after(2, 1));
        assert!(after(0, u32::MAX), "across the wrap");
        assert!(!after(1, 1));
        assert!(!after(1, 2));
        assert!(!after(u32::MAX, 0));
    }
}
