//! The sound helper's link to its instrument process (DEC-7605, TODO-7590).
//! A page's local sounds (page-rules.md RULE-60, RULE-62) are parsed and
//! rendered there, in a process confined as a decoder is, so that this
//! helper, which holds the sound server's socket, never reads a bank
//! image, a setup block or a MIDI message itself: it hands them on,
//! bounded and unread, and takes back only fixed-format blocks of samples
//! and meters (`protocol::instruments`), each checked as it is read.
//!
//! RULE-62's latency is kept (REQ-6535, as DEC-7888 amends it): a block
//! is asked for in the step it is played in, except for a view the render
//! budget has stepped down, whose blocks are asked for a step ahead. At
//! each 128-sample step the audio thread asks for every device's block,
//! with the messages due in it, of every instrument process, before it
//! waits for any ([`Link::ask`], then [`Link::gather`]; DEC-7888 item 3):
//! the processes, one per channel identity, render on their own cores at
//! once, and the thread waits for the slowest, not the sum. The request is
//! encoded into a buffer on the stack and the answer comes through a
//! bounded channel from the link's reader thread, so the audio thread
//! neither allocates nor frees. An answer that comes while another is
//! awaited is held for its own gather.
//!
//! The instrument process is untrusted: a block that does not come in its
//! step's time is silence, and after [`MISSES_BEFORE_GIVING_UP`] running,
//! or any message out of its bounds, or the end of its pipe, the link has
//! failed for good. Every local sound is then silent, its views are told
//! their local sounds were stopped (RULE-62's overrun report), and no
//! request is written again, so a stalled or hostile instrument process
//! costs the audio thread at most each step's share of the render budget
//! ([`StepWaits`]) for a few steps.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError, TryLockError, Weak};
use std::time::{Duration, Instant};

use protocol::audio::LocalStart;
use protocol::instruments::{
    Block, ChannelMasks, FromInstruments, MAX_BLOCK_SAMPLES, MAX_INSTRUMENTS, MAX_RENDER_BYTES, METER_PARTS, PartMeter, PlacedBytes, RenderHead, Start,
    TAP_CHANNELS, TapBlock, ToInstruments, encode_render, read_from_instruments, write_to_instruments,
};

use super::resample::MIX_RATE_HZ;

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
/// The share of each step's time the audio thread may spend waiting on
/// local sounds, in per cent (DEC-7888 item 1, `LOCAL_RENDER_SHARE`,
/// script-api.md section 3.5.2): the rest is left for mixing, the limiter
/// and scheduling jitter. Starred in the specification until the mixer's
/// own cost per view is measured.
pub const LOCAL_RENDER_SHARE_PERCENT: u64 = 70;
/// Per cent of a whole.
const PERCENT: u64 = 100;
/// The samples of the mix one step renders: a pulled block.
const STEP_SAMPLES: u64 = MAX_BLOCK_SAMPLES as u64;
/// How long the reader of the trusted core waits for an instrument to be
/// made: on that thread alone, never the audio thread's. Making one and
/// reading its banks and setup block takes well under a millisecond; a
/// second covers a loaded machine, while an instrument process that
/// takes longer holds up the trusted core's next operations by no more.
const START_DEADLINE: Duration = Duration::from_secs(1);
/// Blocks running that did not come in their step's time, after which the
/// link has failed (DEC-7614): eight steps, 21 milliseconds, two usual
/// device buffers. A process that misses that many steps running is not
/// held up by a passing hiccup of the machine but stalled or hostile, and
/// until it fails each step it costs the audio thread its wait (the
/// step's share of the budget, `StepWaits`), so eight bounds what it can
/// take from every other tab to eight steps' share of the budget. Its own value since
/// TODO-7757 step 3, no longer RULE-62's count of buffers.
pub const MISSES_BEFORE_GIVING_UP: u32 = 8;
/// Blocks the reader thread may hold for the audio thread: one for each
/// device of the process asked at once, and as many again for blocks that
/// came after their step's time and wait to be passed over.
const BLOCKS_WAITING: usize = 2 * MAX_INSTRUMENTS;
/// Answers to a start the reader thread may hold: starts are made one at a
/// time, and a start that is not answered in its time fails the link.
const STARTS_WAITING: usize = 1;

/// How long the link waits for its answers, and whether a buffer's own
/// time is a deadline too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deadlines {
    /// For one block, on the audio thread. `None` where a device waits
    /// for each buffer: the wait ends when the step's share of the render
    /// budget of the buffer being filled is spent (DEC-7888 item 3), so a
    /// small buffer and a large one both keep the thread within
    /// `LOCAL_RENDER_SHARE` (TODO-7757 step 9). `Some` where no device
    /// waits: as long as this from the request, a ceiling against an
    /// instrument that has hung, not a budget.
    pub block: Option<Duration>,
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
    /// The browser's: a block waited for as long as its step's share of
    /// the render budget, a second for a start, and a view that overruns
    /// its buffers stopped.
    pub const SHIPPED: Self = Self { block: None, start: START_DEADLINE, overrun_stops: true };
    /// For rendering that no device waits for (`neoteletext-script-run`'s
    /// file) and for tests on a loaded machine: a block may take as long
    /// as a start, and a view is never stopped for overrunning, so a slow
    /// build never turns a note into silence.
    pub const PATIENT: Self = Self { block: Some(START_DEADLINE), start: START_DEADLINE, overrun_stops: false };
    /// For sound rendered offline (`neoteletext-script-run render`,
    /// script-api.md section 3.5.11): no device waits, so a block is
    /// waited for as long as it takes to render, whatever the machine's
    /// load, and a view is never stopped. The wait is a ceiling against an
    /// instrument that has hung, not a budget.
    pub const OFFLINE: Self = Self { block: Some(OFFLINE_CEILING), start: OFFLINE_CEILING, overrun_stops: false };
}

/// What the audio thread may still wait on local sounds in the device
/// buffer it is filling, shared among the buffer's steps as they come
/// (DEC-7888 item 3: "the wait for the gathered blocks ends when the
/// step's share of the budget is spent"). The budget is
/// [`LOCAL_RENDER_SHARE_PERCENT`] of the buffer's own time, so it follows
/// the buffer RULE-97's policy has the device open with: 3,733
/// microseconds over the two steps of the small buffer of 256 frames,
/// 14,933 over the eight of 1,024. Each step may wait for what is left of
/// it, shared over the steps left, so a step that waited less leaves the
/// rest to those after it, and the waits of a whole buffer, however many
/// steps and rounds it takes, never pass its budget. The densest family
/// renders its block in 16.4 per cent of a step on oldvga, the slowest
/// machine measured (DEC-7888's table), well within a step's share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StepWaits {
    /// What is left of the buffer's budget.
    left: Duration,
    /// The steps of the mix the buffer has yet to render, as its length
    /// gives them.
    steps_left: u32,
}

impl StepWaits {
    /// The budget of a device buffer of `frames` at `rate_hz`, over the
    /// steps of the mix it takes, rounded up so no step is given another's
    /// share. A buffer rendered in pieces (`SCRATCH_FRAMES`) has a budget
    /// for each, which together are the buffer's.
    #[must_use]
    pub(super) fn for_buffer(frames: usize, rate_hz: u32) -> Self {
        let frames = u64::try_from(frames).unwrap_or(u64::MAX);
        let rate_hz = u64::from(rate_hz.max(1));
        let budget_us =
            frames.saturating_mul(MICROSECONDS_PER_SECOND).saturating_mul(LOCAL_RENDER_SHARE_PERCENT).checked_div(rate_hz.saturating_mul(PERCENT)).unwrap_or(0);
        let mixed = frames.saturating_mul(u64::from(MIX_RATE_HZ)).div_ceil(rate_hz);
        let steps = mixed.div_ceil(STEP_SAMPLES);
        Self { left: Duration::from_micros(budget_us), steps_left: u32::try_from(steps).unwrap_or(u32::MAX) }
    }

    /// How long the next step may wait for its blocks: what is left of the
    /// budget shared over the steps left, or all of it for a step past
    /// those the buffer's length gave (the mix's blocks fall across
    /// buffers, so one buffer may take one step more).
    #[must_use]
    pub(super) fn allowance(&self) -> Duration {
        self.left.checked_div(self.steps_left.max(1)).unwrap_or(Duration::ZERO)
    }

    /// A step's local sounds took `waited`: the steps after it share what
    /// is left.
    pub(super) fn spent(&mut self, waited: Duration) {
        self.left = self.left.saturating_sub(waited);
        self.steps_left = self.steps_left.saturating_sub(1);
    }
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
    blocks: Mutex<Gather>,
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

/// The blocks as they come, and those that came while another was
/// awaited, each held in the place its sequence gives it until it is
/// gathered or another takes its place.
struct Gather {
    blocks: Receiver<Block>,
    held: Box<[Option<Block>]>,
}

impl Gather {
    /// The place of the block of `sequence` among the held.
    fn place(&mut self, sequence: u32) -> Option<&mut Option<Block>> {
        let length = u32::try_from(self.held.len()).ok()?;
        self.held.get_mut(usize::try_from(sequence.checked_rem(length)?).ok()?)
    }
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
    /// It did not come in its time: silence, and one more miss.
    Late,
    /// The link has failed.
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
            blocks: Mutex::new(Gather { blocks, held: vec![None; BLOCKS_WAITING].into_boxed_slice() }),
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
    /// ([`Deadlines::overrun_stops`]), and its sounds stepped down by the
    /// render budget (DEC-7888 item 4).
    #[must_use]
    pub(super) fn overrun_stops(&self) -> bool {
        self.deadlines.overrun_stops
    }

    /// When a step's gather stops waiting for this process's block asked
    /// at `asked_at`: at `step_deadline`, where the step's share of the
    /// render budget is spent ([`StepWaits`]), or where no device waits,
    /// the link's ceiling after the request.
    #[must_use]
    pub(super) fn block_deadline(&self, asked_at: Instant, step_deadline: Instant) -> Instant {
        match self.deadlines.block {
            None => step_deadline,
            Some(ceiling) => asked_at.checked_add(ceiling).unwrap_or(asked_at),
        }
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
        let sequence = self.next_sequence.fetch_add(1, Ordering::Relaxed);
        let mut request = [0_u8; MAX_RENDER_BYTES];
        let Ok(length) = encode_render(&mut request, RenderHead { local, sequence, release, fewer_voices, samples }, placed, taps) else {
            // Only a block out of the mixer's bounds: every message was
            // checked as it was placed.
            return Asked::Busy;
        };
        let mut requests = match self.requests.try_lock() {
            Ok(requests) => requests,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return Asked::Busy,
        };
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
    /// `meters` and the sound's channel masks in `masks`; waiting until
    /// `deadline` at most. A block that does not come by then is silence
    /// and one more miss. On the audio thread: no allocation.
    pub(super) fn gather(
        &self,
        sequence: u32,
        deadline: Instant,
        out: &mut [i16],
        meters: &mut [PartMeter; METER_PARTS],
        masks: &mut ChannelMasks,
    ) -> Gathered {
        out.fill(0);
        if self.failed() {
            return Gathered::Lost;
        }
        let mut gather = self.blocks.lock().unwrap_or_else(PoisonError::into_inner);
        let mut came = gather.place(sequence).and_then(|place| place.take_if(|block| block.sequence == sequence));
        while came.is_none() {
            match gather.blocks.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(block) if block.sequence == sequence => came = Some(block),
                // Another device's, asked in the same step and gathered
                // later; or one that came after its time, which the next
                // block in its place passes over.
                Ok(block) => {
                    if let Some(place) = gather.place(block.sequence) {
                        *place = Some(block);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    drop(gather);
                    if self.misses.fetch_add(1, Ordering::Relaxed) >= MISSES_BEFORE_GIVING_UP.saturating_sub(1) {
                        self.fail("its blocks stopped coming in time");
                    }
                    return Gathered::Late;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    drop(gather);
                    self.fail("its pipe closed");
                    return Gathered::Lost;
                }
            }
        }
        drop(gather);
        let Some(block) = came else { return Gathered::Late };
        if block.count != out.len() {
            self.fail("a block of the wrong length");
            return Gathered::Lost;
        }
        out.copy_from_slice(block.samples());
        *meters = block.meters;
        *masks = block.masks;
        self.misses.store(0, Ordering::Relaxed);
        Gathered::Came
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

#[cfg(test)]
mod tests {
    use super::*;

    /// TODO-7757 step 9 (DEC-7888 item 3): a step's wait for its blocks
    /// follows the device buffer being filled. With the small buffer of
    /// 256 frames each of its two steps may wait half of that buffer's
    /// share, and with 1,024 frames an eighth of that one's; what a step
    /// waits is taken from those after it, and a whole buffer's waits never
    /// pass its share, one step more than its length gives included. Fails
    /// on the code before it, whose wait was a fixed 1,866 microseconds a
    /// gather, however many steps and rounds the buffer took (it does not
    /// compile there: the budget is new).
    #[test]
    fn a_steps_wait_follows_the_buffer_in_use() {
        const RATE_HZ: u32 = 48_000;
        let share = |frames: u64| Duration::from_micros(frames * MICROSECONDS_PER_SECOND * LOCAL_RENDER_SHARE_PERCENT / (u64::from(RATE_HZ) * PERCENT));
        assert_eq!(share(256), Duration::from_micros(3_733), "70 per cent of 5.33 milliseconds");
        let mut small = StepWaits::for_buffer(256, RATE_HZ);
        let mut large = StepWaits::for_buffer(1_024, RATE_HZ);
        assert_eq!(small.allowance(), share(256) / 2, "two steps of 128");
        assert_eq!(large.allowance(), share(1_024) / 8, "eight steps of 128");

        let first = Duration::from_micros(3_000);
        small.spent(first);
        large.spent(first);
        assert_eq!(small.allowance(), share(256).checked_sub(first).unwrap(), "the small buffer's last step has only what is left of its share");
        assert_eq!(large.allowance(), share(1_024).checked_sub(first).unwrap() / 7, "the large buffer's seven steps share what is left of theirs");

        for (frames, rate_hz) in [(256, RATE_HZ), (1_024, RATE_HZ), (480, RATE_HZ), (441, 44_100), (4_096, 192_000)] {
            let mut waits = StepWaits::for_buffer(frames, rate_hz);
            let budget = waits.left;
            let mut waited = Duration::ZERO;
            for _ in 0..=waits.steps_left {
                let allowance = waits.allowance();
                waited += allowance;
                waits.spent(allowance);
            }
            assert!(waited <= budget, "{frames} frames at {rate_hz} Hz: {waited:?} waited of {budget:?}");
        }
        assert_eq!(StepWaits::for_buffer(441, 44_100).steps_left, 4, "10 milliseconds at 44.1 kHz is 480 samples of the mix, four steps");
    }
}
