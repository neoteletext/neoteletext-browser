//! Local sounds (neoteletext-common's `docs/page-rules.md` RULE-60 and
//! RULE-62, script-api.md section 3.5): synthesizer devices with no blocks
//! from the server, rendered by the instrument process just in time as the
//! mixer plays their audio channel.
//!
//! **Devices on a channel** (script-api.md section 3.5.2, DEC-7904 item 6).
//! An audio channel holds any number of devices, each by its number:
//! device 0 is the channel's own local sound, which a page's rules and the
//! server's records reach and a start of device 0 replaces; every other
//! number is a script's local id. They are summed into one strip, the
//! channel's pulled voice, so the channel's gain, fade and ducking act on
//! their sum and an effect above hears the channel as one source.
//!
//! **Asked a block ahead, a step at a time** (TODO-8086). At each
//! 128-sample step of the mix, before the mixer runs, each strip's devices'
//! blocks asked at the step before are gathered, summed and held for the
//! mixer's pulls, and the next block of each is asked for, to be gathered
//! at the next step (`link.rs`): the instrument process renders while the
//! mix plays, and a strip holds one block more than the step's pulls. A
//! strip's first step asks and gathers what its pulls need at once, the
//! mixer's look-ahead besides, so its blocks fall a few samples off the
//! steps' edges, and then asks for the block ahead; a message sent for
//! "now" is heard one block and that look-ahead later (REQ-6535). An effect
//! is given the taps of the channels below it from the step before.
//!
//! **Placed messages.** Each message waits in the view's schedule
//! (`schedule.rs`) until the block of its device that holds its sample is
//! asked for, and goes with that request at its offset in the block, so
//! the instrument process applies it at its own sample (gap M2). One due
//! before the block asked for, which a message for "now" always is, goes
//! at the block's first sample: the lead delays it by the same block as
//! every other and never reorders two.
//!
//! **A late block is silence.** A block that has not come by the buffer's
//! deadline is silence and the strip keeps its time; a device whose
//! request before last is still unanswered is not asked, its block silence
//! too, and its messages wait for its next request (`link.rs`).
//!
//! The instruments are not here (DEC-7605, TODO-7590): everything given to
//! one is untrusted, its bank images, its setup block and every message
//! from a page's channel, and this helper holds the sound server's socket.
//! A device here is the instrument process's number for it, its request in
//! the making, its last block and meters.
//!
//! An effect (neoteletext-common `docs/audio/effects.md`, the engine's
//! DEC-7769) is a device made from the audio channels below its own. Its
//! last block said which channels it wants (`reads`) and which channels'
//! direct sound it replaces (`take`). Both are held here to the channels
//! below the effect's own, whatever the instrument process says: none is
//! read before the first block, which is silent.

use std::sync::Arc;
use std::time::Instant;

use neoteletext_audio::CHANNELS;
use neoteletext_audio_mix::{LOCAL_BLOCK_SAMPLES, Mixer, PULLED_LOOKAHEAD_SAMPLES, Pull, SoundKey, Taps, meter_level};
use neoteletext_rules::table::{WATCH_ENVELOPE_LEVEL, WATCH_ENVELOPE_STAGE, WATCH_LEVEL, WATCH_VOICES};
use protocol::audio::{CHANNEL_DEVICE, LocalStart, MAX_WATCH_SLOTS, SPECTRUM_BANDS, WATCH_BANDS, WatchSlot};
use protocol::instruments::{ChannelMasks, MAX_BLOCK_SAMPLES, METER_PARTS, PartMeter, PlacedBytes, TAP_CHANNELS, TapBlock};

use super::link::{Asked, Gathered, Link, REQUESTS_IN_FLIGHT};
use super::resample::MIX_RATE_HZ;
use super::schedule::{DEVICES, Entry, Schedule, Visit, What};

/// The buffers running over their time, with the device reporting an
/// underrun among them, after which the view most over its share has its
/// local sounds stopped (RULE-62, measured on the thread's total by
/// DEC-7888 item 5, and charged to a view only for an underrun by
/// TODO-7757 step 3).
pub const LOCAL_OVERRUN_BUFFERS: u32 = 8;
/// The audio channels of a view, as a count of voices.
pub(super) const VOICES: usize = CHANNELS as usize;
/// A block of a device, the mixer's pulled block.
pub(super) const BLOCK: usize = MAX_BLOCK_SAMPLES;
// The link's block is the mixer's.
const _: () = assert!(BLOCK == LOCAL_BLOCK_SAMPLES);
/// A block's samples, as the mix counts them.
const BLOCK_SAMPLES: u64 = BLOCK as u64;
/// The last offset in a block.
const LAST_OFFSET: u64 = BLOCK_SAMPLES - 1;
/// The samples past a voice's position the mixer pulls before it mixes
/// that position: a strip's first step renders this much more than a
/// block.
const LOOKAHEAD: u64 = PULLED_LOOKAHEAD_SAMPLES as u64;
/// The samples a strip holds for the mixer: a step's pull with the
/// look-ahead, the block asked ahead, and a block to spare.
const HELD_SAMPLES: usize = 4 * BLOCK;
const _: () = assert!(HELD_SAMPLES >= BLOCK + PULLED_LOOKAHEAD_SAMPLES + BLOCK + BLOCK);
/// The asks of one step: a strip just begun asks twice for its first pull,
/// which reaches past one block by the look-ahead, gathering each at once,
/// and a third time for the block ahead.
pub(super) const ROUNDS: usize = 3;
// The ahead block and the one before it, late, are what a device may owe.
const _: () = assert!(REQUESTS_IN_FLIGHT == 2);
/// Milliseconds in a second.
const MILLISECONDS_PER_SECOND: u32 = 1_000;

/// A MIDI note-on's status, its channel in the low four bits.
#[cfg(feature = "timed-test")]
const NOTE_ON: u8 = 0x90;
#[cfg(feature = "timed-test")]
const STATUS_KIND: u8 = 0xF0;

/// The samples of a fade of `fade_ms`, at the mix's rate.
fn fade_samples(fade_ms: u16) -> u32 {
    u32::from(fade_ms).saturating_mul(MIX_RATE_HZ) / MILLISECONDS_PER_SECOND
}

/// Where a device is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Its begin has yet to take effect.
    Waiting,
    /// Begun, and an open local sound (RULE-97).
    Playing,
    /// Stopped, ended or replaced: its notes ring out as it fades, and it
    /// is no longer an open local sound.
    Fading,
    /// Its fade is over, or it never began: no longer asked, and freed by
    /// the reader.
    Finished,
}

/// A device's block still to be gathered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outstanding {
    /// Asked of the instrument process, by this sequence.
    Asked(u32),
    /// Not asked, while its request before last was unanswered or a start
    /// held the pipe (TODO-8086): silence.
    Silent,
}

/// One device: the instrument process's number for it, its next request
/// in the making, and its last block.
pub(super) struct Device {
    /// Its number on its audio channel: 0, or a script's local id.
    pub(super) id: u16,
    /// This start of it, which its begin names.
    instance: u32,
    link: Arc<Link>,
    /// The instrument process's number for it.
    local: u32,
    /// The pulled sound it sounds through: its strip's, or the one its
    /// begin makes its strip's.
    key: SoundKey,
    /// Its start's gain, fade and ducking, for the voice its begin starts.
    start: LocalStart,
    /// Where it is in its life.
    stage: Stage,
    /// The samples of its fade still to come, of how many; with the
    /// offset in its next block the fade starts at.
    fade: Option<(u32, u32, usize)>,
    /// Its notes are released at this offset of its next block.
    release: Option<u8>,
    /// The messages placed in its next block.
    placed: PlacedBytes,
    /// The taps its next request carries, from the step before.
    taps: TapBlock,
    /// Its block asked for and not yet gathered, and that block's samples.
    outstanding: Option<Outstanding>,
    asked: usize,
    /// The sequence of its last request, and of the one before: it is not
    /// asked again while that one is unanswered (TODO-8086).
    last_sequence: Option<u32>,
    previous_sequence: Option<u32>,
    /// Its last block.
    block: [i16; BLOCK],
    /// Each part's meter after its last block (RULE-31).
    meters: [PartMeter; METER_PARTS],
    /// What its last block asked of the mixer: an effect's channels to
    /// read and to take; none for an instrument.
    masks: ChannelMasks,
    /// The order it was made in among the view's devices: the newest is
    /// the one the render budget stops (DEC-7888 item 4 (c)).
    order: u64,
    /// Microseconds the audio thread waited for it in this device buffer.
    pub(super) waited_us: u64,
    /// The render budget's first rung holds it to half its voices
    /// (DEC-7888 item 4 (a), gap M6): carried in every request until the
    /// view is restored.
    pub(super) fewer_voices: bool,
    /// A note-on went with its last request, and its first sample that is
    /// not silence is still to come (RULE-66).
    #[cfg(feature = "timed-test")]
    note_awaited: bool,
}

impl Device {
    /// The device a start names, made and given its setup and the banks
    /// given for it, in the instrument process; `None` for a family, a
    /// variant or an option it has no instrument for, or when it did not
    /// answer. This waits for the instrument process, and is called before
    /// the mixers' lock is taken.
    pub(super) fn new(id: u16, link: &Arc<Link>, start: &LocalStart, banks: Vec<Vec<u8>>) -> Option<Box<Self>> {
        // RULE-66's hops of a local sound's start (TODO-8275): asked of the
        // instrument process, and made.
        #[cfg(feature = "timed-test")]
        protocol::timed_test::mark("sound", "local-asked", Instant::now(), format_args!(""));
        let local = link.start(start, banks)?;
        #[cfg(feature = "timed-test")]
        protocol::timed_test::mark("sound", "local-made", Instant::now(), format_args!(""));
        Some(Box::new(Self {
            id,
            instance: 0,
            link: Arc::clone(link),
            local,
            key: (0, 0),
            start: LocalStart { setup: Vec::new(), ..start.clone() },
            stage: Stage::Waiting,
            fade: None,
            release: None,
            placed: PlacedBytes::new(),
            taps: TapBlock::NONE,
            outstanding: None,
            asked: 0,
            last_sequence: None,
            previous_sequence: None,
            block: [0; BLOCK],
            meters: [PartMeter::default(); METER_PARTS],
            masks: ChannelMasks::default(),
            order: 0,
            waited_us: 0,
            fewer_voices: false,
            #[cfg(feature = "timed-test")]
            note_awaited: false,
        }))
    }

    /// Whether it is an open local sound: begun, and not ended.
    pub(super) const fn live(&self) -> bool {
        matches!(self.stage, Stage::Playing)
    }

    /// Whether it is asked for blocks: begun, and its fade not over.
    const fn rendered(&self) -> bool {
        matches!(self.stage, Stage::Playing | Stage::Fading)
    }

    /// Whether it is open or about to begin.
    const fn open(&self) -> bool {
        matches!(self.stage, Stage::Waiting | Stage::Playing)
    }

    /// Ends it at `offset` of its next block: its notes released there,
    /// and its sound faded out over `fade_ms` from there.
    pub(super) fn end(&mut self, offset: u8, fade_ms: u16) {
        if self.stage != Stage::Playing {
            return;
        }
        self.stage = Stage::Fading;
        self.release = Some(self.release.map_or(offset, |at| at.min(offset)));
        let samples = fade_samples(fade_ms).max(1);
        self.fade = Some((samples, samples, usize::from(offset)));
    }

    /// One metered value after its last block (RULE-31, RULE-33).
    fn meter(&self, kind: u8, part: u8) -> u8 {
        let meter = self.meters.get(usize::from(part)).copied().unwrap_or_default();
        match kind {
            WATCH_ENVELOPE_STAGE => meter.stage,
            WATCH_ENVELOPE_LEVEL => meter.level,
            WATCH_VOICES => meter.voices,
            _ => 0,
        }
    }

    /// Asks for its next block, of `samples`, with what is placed in it:
    /// whether it is to be gathered, asked or silence. On the audio thread.
    fn ask(&mut self, samples: usize) -> bool {
        // Two requests owed at most: its messages wait for the next.
        if self.previous_sequence.is_some_and(|previous| self.link.owes(previous)) {
            self.link.held_back();
            self.outstanding = Some(Outstanding::Silent);
            self.asked = samples;
            return true;
        }
        #[cfg(feature = "timed-test")]
        let note_began = is_note_on(self.placed.as_bytes());
        match self.link.ask(self.local, self.release, self.fewer_voices, samples, &self.placed, &self.taps) {
            Asked::Sent(sequence) => {
                self.outstanding = Some(Outstanding::Asked(sequence));
                self.previous_sequence = self.last_sequence.replace(sequence);
                self.asked = samples;
                self.placed.clear();
                self.release = None;
                #[cfg(feature = "timed-test")]
                {
                    self.note_awaited |= note_began;
                }
                true
            }
            // A start holds the pipe: this block is silence and the strip
            // keeps its time; its messages wait for the next request.
            Asked::Busy => {
                self.link.held_back();
                self.outstanding = Some(Outstanding::Silent);
                self.asked = samples;
                true
            }
            // Its instrument process is gone: nothing it asked holds, so
            // every channel it took is heard again.
            Asked::Lost => {
                self.placed.clear();
                self.release = None;
                self.masks = ChannelMasks::default();
                false
            }
        }
    }

    /// Gathers the block it asked for, waiting until `deadline` at most,
    /// and adds it into `sum` through its fade. On the audio thread.
    fn gather(&mut self, deadline: Instant, sum: &mut [i32; BLOCK]) {
        let Some(outstanding) = self.outstanding.take() else { return };
        let started = Instant::now();
        let Some(block) = self.block.get_mut(..self.asked) else { return };
        let gathered = match outstanding {
            Outstanding::Asked(sequence) => self.link.gather(sequence, deadline, block, &mut self.meters, &mut self.masks),
            Outstanding::Silent => {
                block.fill(0);
                Gathered::Late
            }
        };
        self.waited_us = self.waited_us.saturating_add(u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX));
        if gathered == Gathered::Lost {
            self.masks = ChannelMasks::default();
        }
        for (index, (total, &sample)) in sum.iter_mut().zip(self.block.iter().take(self.asked)).enumerate() {
            let gain = match &mut self.fade {
                Some((left, of, from)) if index >= *from => {
                    let gain = (i64::from(*left), i64::from((*of).max(1)));
                    *left = left.saturating_sub(1);
                    Some(gain)
                }
                _ => None,
            };
            let sample = gain.map_or(i64::from(sample), |(left, of)| i64::from(sample).saturating_mul(left).checked_div(of).unwrap_or(0));
            *total = total.saturating_add(i32::try_from(sample).unwrap_or(0));
        }
        if let Some((left, _, from)) = &mut self.fade {
            *from = 0;
            if *left == 0 {
                self.stage = Stage::Finished;
            }
        }
        #[cfg(feature = "timed-test")]
        if self.note_awaited && self.block.iter().any(|&sample| sample != 0) {
            self.note_awaited = false;
        }
    }
}

impl Drop for Device {
    /// Its instrument is forgotten in the instrument process. A device is
    /// dropped by the reader of the trusted core, after the mixers' lock is
    /// let go, never on the audio thread.
    fn drop(&mut self) {
        self.link.end(self.local);
    }
}

/// Whether placed messages hold a note-on (RULE-66).
#[cfg(feature = "timed-test")]
fn is_note_on(placed: &[u8]) -> bool {
    // Channel messages are four bytes, offset first; a system exclusive
    // message is passed over by its length.
    let mut at = 0_usize;
    while let Some(&lead) = placed.get(at.saturating_add(1)) {
        if lead == 0xF0 {
            let high = placed.get(at.saturating_add(2)).copied().unwrap_or(0);
            let low = placed.get(at.saturating_add(3)).copied().unwrap_or(0);
            at = at.saturating_add(4).saturating_add(usize::from(u16::from_be_bytes([high, low])));
        } else {
            if lead & STATUS_KIND == NOTE_ON && placed.get(at.saturating_add(3)).is_some_and(|&velocity| velocity != 0) {
                return true;
            }
            at = at.saturating_add(4);
        }
    }
    false
}

/// The taps a request carries: the newest `length` samples of each channel
/// `reads` names that the voice may read, which are the channels below its
/// own ([`Taps::may_read`]); the others are not carried.
fn carried_taps(reads: u8, taps: &Taps<'_>, length: usize, carried: &mut TapBlock) {
    carried.mask = 0;
    for (channel, samples) in carried.samples.iter_mut().enumerate().take(TAP_CHANNELS) {
        let named = u32::try_from(channel).ok().and_then(|bit| reads.checked_shr(bit)).is_some_and(|bits| bits & 1 == 1);
        if named
            && taps.may_read(channel)
            && let Some(into) = samples.get_mut(..length)
        {
            taps.read(channel, into);
            carried.mask |= 1 << channel;
        }
    }
}

/// One audio channel's devices, summed into the pulled sound the mixer
/// plays on it, and the samples rendered for the mixer's pulls.
#[derive(Default)]
pub(super) struct Strip {
    /// The pulled sound its devices sound through, once one has begun.
    pub(super) key: Option<SoundKey>,
    /// Its devices, oldest first: those still to begin, those playing and
    /// those fading out.
    pub(super) devices: Vec<Box<Device>>,
    /// The mixer's voice was started for it.
    voice_on: bool,
    /// The sample of the mix its first sample is played at.
    first: Option<u64>,
    /// Samples rendered and held for the mixer, and how many it pulled.
    held: Held,
    rendered: u64,
    pulled: u64,
    /// The samples of the block its devices were last asked for.
    asking: usize,
    /// The timed test's word (RULE-66): a device's first block of a note
    /// that is not silence is held, for the mixer to pull.
    #[cfg(feature = "timed-test")]
    note_held: bool,
}

/// Samples rendered and not yet pulled, oldest first: a ring of fixed size.
struct Held {
    samples: [i16; HELD_SAMPLES],
    first: usize,
    length: usize,
}

impl Default for Held {
    fn default() -> Self {
        Self { samples: [0; HELD_SAMPLES], first: 0, length: 0 }
    }
}

impl Held {
    /// Adds a block; what does not fit is dropped, which the strip's
    /// targets never ask for.
    fn push(&mut self, block: &[i32]) {
        for &sample in block {
            if self.length >= HELD_SAMPLES {
                return;
            }
            let at = self.first.saturating_add(self.length).checked_rem(HELD_SAMPLES).unwrap_or(0);
            if let Some(place) = self.samples.get_mut(at) {
                *place = i16::try_from(sample.clamp(i32::from(i16::MIN), i32::from(i16::MAX))).unwrap_or(0);
            }
            self.length = self.length.saturating_add(1);
        }
    }

    /// Takes the oldest samples into `out`; silence for any not rendered.
    fn take(&mut self, out: &mut [i16]) {
        for sample in out.iter_mut() {
            *sample = if self.length == 0 {
                0
            } else {
                let taken = self.samples.get(self.first).copied().unwrap_or(0);
                self.first = self.first.saturating_add(1).checked_rem(HELD_SAMPLES).unwrap_or(0);
                self.length = self.length.saturating_sub(1);
                taken
            };
        }
    }
}

impl Strip {
    /// The device that answers for device number `id`: the one begun and
    /// still open, if any.
    fn live_mut(&mut self, id: u16) -> Option<&mut Device> {
        self.devices.iter_mut().map(Box::as_mut).find(|device| device.id == id && device.live())
    }

    /// Whether any device of it is open or about to begin.
    pub(super) fn open(&self) -> bool {
        self.devices.iter().any(|device| device.open())
    }

    /// Whether any device of it is playing, begun and not ended: only then
    /// is it rendered at every step, so that its samples keep pace with the
    /// mix.
    fn playing(&self) -> bool {
        self.devices.iter().any(|device| device.live())
    }

    /// The sample of the mix the end of the block it asks for in the step
    /// ending at `step_end` falls at: what is due before it is placed in
    /// that block, and only what is already past where it asks for none.
    fn limit(&self, step_end: u64) -> Option<u64> {
        let samples = self.request(step_end).map_or(0, |samples| u64::try_from(samples).unwrap_or(0));
        self.first.map(|first| first.saturating_add(self.rendered).saturating_add(samples))
    }

    /// The samples of the block its devices are to be asked for in the step
    /// ending at `step_end`, if it needs one: as much as reaches its target,
    /// a block at most.
    fn request(&self, step_end: u64) -> Option<usize> {
        let wanted = self.target(step_end)?.checked_sub(self.rendered).filter(|&wanted| wanted > 0)?;
        usize::try_from(wanted.min(BLOCK_SAMPLES)).ok()
    }

    /// The offset in the block being asked for of the mix's sample `due`;
    /// 0 for one already past.
    fn offset(&self, due: u64) -> u8 {
        let begins = self.first.unwrap_or(due).saturating_add(self.rendered);
        u8::try_from(due.saturating_sub(begins).min(LAST_OFFSET)).unwrap_or(0)
    }

    /// The samples the strip is to have rendered or asked for in the step
    /// ending at `step_end`: what the step's pulls need, and the block
    /// ahead.
    fn target(&self, step_end: u64) -> Option<u64> {
        Some(self.needed(step_end)?.saturating_add(BLOCK_SAMPLES))
    }

    /// The samples the pulls of the step ending at `step_end` need: before
    /// the mixer's first pull, the step's samples from the strip's first,
    /// with the look-ahead; after, a step more than it has pulled, which
    /// holds the strip to the mixer however long it waited.
    fn needed(&self, step_end: u64) -> Option<u64> {
        let first = self.first?;
        Some(if self.pulled == 0 { step_end.saturating_sub(first).saturating_add(LOOKAHEAD) } else { self.pulled.saturating_add(BLOCK_SAMPLES) })
    }

    /// Whether a device of it waits for its block.
    fn outstanding(&self) -> bool {
        self.devices.iter().any(|device| device.outstanding.is_some())
    }

    /// Starts the strip afresh for `key`, its first sample played at mix
    /// sample `first`: what its old devices still rang is dropped.
    fn restart(&mut self, key: SoundKey, first: u64) {
        for device in self.devices.iter_mut().filter(|device| device.stage != Stage::Waiting) {
            device.stage = Stage::Finished;
            device.outstanding = None;
        }
        self.key = Some(key);
        self.voice_on = false;
        self.first = Some(first);
        self.held = Held::default();
        self.rendered = 0;
        self.pulled = 0;
    }

    /// Ends every device at `offset`, faded over `fade_ms`.
    fn end_all(&mut self, offset: u8, fade_ms: u16) {
        for device in &mut self.devices {
            device.end(offset, fade_ms);
        }
    }
}

/// The local sounds of one view, by audio channel, and the banks given for
/// the device about to start on each.
#[derive(Default)]
pub(super) struct Locals {
    pub(super) strips: [Strip; VOICES],
    pub(super) pending_banks: [Vec<Vec<u8>>; VOICES],
    /// The order the next device is given.
    next_order: u64,
    /// The instance the next device's start is given.
    next_instance: u32,
    /// Microseconds the audio thread waited on this view's devices in this
    /// device buffer (DEC-7888 item 1).
    pub(super) waited_us: u64,
    /// The render budget's step for this view (DEC-7888 item 4): 0 at
    /// full, 1 the most voices halved, beyond that one more device stopped
    /// for each.
    pub(super) step: u8,
    /// The audio channel and device the view's first step was told of, for
    /// its restoring.
    pub(super) stepped: (u8, u16),
    /// The timed test's word (RULE-66): a device gave the first block of a
    /// note that is not silence, and the mixer has yet to play its first
    /// such sample.
    #[cfg(feature = "timed-test")]
    pub(super) note_pulled: bool,
    /// Where in the block of the mix just rendered that first sample is.
    #[cfg(feature = "timed-test")]
    pub(super) note_in_block: Option<usize>,
}

impl Locals {
    /// Whether any device is held.
    pub(super) fn any(&self) -> bool {
        self.strips.iter().any(|strip| !strip.devices.is_empty())
    }

    /// The devices open, begun and not ended (RULE-97).
    pub(super) fn open(&self) -> usize {
        self.strips.iter().flat_map(|strip| strip.devices.iter()).filter(|device| device.live()).count()
    }

    /// Whether a device's instrument process has failed for good
    /// (DEC-7605): its sounds are then stopped and the view told, as for an
    /// overrun (RULE-62).
    pub(super) fn lost(&self) -> bool {
        self.strips.iter().flat_map(|strip| strip.devices.iter()).any(|device| device.live() && device.link.failed())
    }

    /// Whether the view's devices are held to their time and stepped down
    /// by the render budget: where a device waits for each buffer
    /// (DEC-7681).
    pub(super) fn budgeted(&self) -> bool {
        self.strips.iter().flat_map(|strip| strip.devices.iter()).any(|device| device.link.overrun_stops())
    }

    /// Stops every device, its notes released at once (RULE-62's stop).
    pub(super) fn stop_all(&mut self) {
        for strip in &mut self.strips {
            strip.end_all(0, neoteletext_audio::MIN_FADE_MS);
        }
    }

    /// Numbers a device about to be held: its order and its instance.
    pub(super) fn number(&mut self, device: &mut Device) {
        device.order = self.next_order;
        self.next_order = self.next_order.saturating_add(1);
        device.instance = self.next_instance;
        self.next_instance = self.next_instance.wrapping_add(1);
    }

    /// Holds `device` on audio channel `voice`, to begin by its key: the
    /// key it sounds through is `key`. Its instance, for its begin.
    pub(super) fn hold(&mut self, voice: u8, mut device: Box<Device>, key: SoundKey) -> Result<u32, Box<Device>> {
        let Some(strip) = self.strips.get_mut(usize::from(voice)) else { return Err(device) };
        device.key = key;
        let instance = device.instance;
        strip.devices.push(device);
        Ok(instance)
    }

    /// The key a device about to start on `voice` sounds through, if it
    /// joins the devices playing there; `None` when it begins the strip
    /// afresh, through a pulled sound of its own.
    pub(super) fn joins(&self, voice: u8) -> Option<SoundKey> {
        let strip = self.strips.get(usize::from(voice))?;
        if strip.open() { strip.devices.iter().rev().find(|device| device.open()).map(|device| device.key) } else { None }
    }

    /// A device that never began, its begin dropped: finished.
    pub(super) fn forget_instance(&mut self, voice: u8, instance: u32) {
        if let Some(device) = self
            .strips
            .get_mut(usize::from(voice))
            .and_then(|strip| strip.devices.iter_mut().find(|device| device.instance == instance && device.stage == Stage::Waiting))
        {
            device.stage = Stage::Finished;
        }
    }

    /// Takes every finished device out, for the reader to free after the
    /// lock is let go.
    pub(super) fn sweep(&mut self, into: &mut Vec<Box<Device>>) {
        for strip in &mut self.strips {
            let mut index = 0;
            while index < strip.devices.len() {
                if strip.devices.get(index).is_some_and(|device| device.stage == Stage::Finished && device.outstanding.is_none()) {
                    into.push(strip.devices.remove(index));
                } else {
                    index = index.saturating_add(1);
                }
            }
        }
    }

    /// The newest open device, for the render budget's stop (DEC-7888 item
    /// 4 (c)): its audio channel and number.
    pub(super) fn newest(&self) -> Option<(u8, u16)> {
        self.strips
            .iter()
            .zip(0_u8..)
            .flat_map(|(strip, voice)| strip.devices.iter().filter(|device| device.live()).map(move |device| (device.order, voice, device.id)))
            .max()
            .map(|(_, voice, id)| (voice, id))
    }

    /// The device the audio thread waited on longest in this buffer: its
    /// audio channel and number.
    pub(super) fn costliest(&self) -> Option<(u8, u16)> {
        self.strips
            .iter()
            .zip(0_u8..)
            .flat_map(|(strip, voice)| strip.devices.iter().filter(|device| device.live()).map(move |device| (device.waited_us, voice, device.id)))
            .max()
            .map(|(_, voice, id)| (voice, id))
    }

    /// Holds the open device `id` of `voice` to half its voices, or every
    /// device of the view back to its full voices with `None` (DEC-7888
    /// item 4 (a)): the instrument process gives the family its "most
    /// voices" with the next request.
    pub(super) fn fewer_voices(&mut self, device: Option<(u8, u16)>) {
        match device {
            Some((voice, id)) => {
                if let Some(device) = self.strips.get_mut(usize::from(voice)).and_then(|strip| strip.live_mut(id)) {
                    device.fewer_voices = true;
                }
            }
            None => {
                for device in self.strips.iter_mut().flat_map(|strip| strip.devices.iter_mut()) {
                    device.fewer_voices = false;
                }
            }
        }
    }

    /// Stops the open device `id` of `voice`, its notes released at once
    /// (DEC-7888 item 4 (c)).
    pub(super) fn stop_device(&mut self, voice: u8, id: u16) {
        if let Some(device) = self.strips.get_mut(usize::from(voice)).and_then(|strip| strip.live_mut(id)) {
            device.end(0, neoteletext_audio::MIN_FADE_MS);
        }
    }

    /// Gathers the blocks asked a step before, waiting for each no later
    /// than its process's deadline: they have had a step to come. On the
    /// audio thread.
    pub(super) fn gather_ahead(&mut self, buffer_deadline: Instant) {
        let mut waited = 0;
        for strip in self.strips.iter_mut().filter(|strip| strip.outstanding()) {
            waited = gather_strip(strip, Instant::now(), buffer_deadline).saturating_add(waited);
        }
        self.waited_us = self.waited_us.saturating_add(waited);
    }

    /// Takes what falls due for the view's devices before the blocks about
    /// to be asked for end, and asks every strip that needs samples for
    /// this step: whether anything was asked. `now` is the mix's sample
    /// this step begins at. On the audio thread: no allocation.
    pub(super) fn ask(&mut self, schedule: &mut Schedule, now: u64) -> bool {
        let step_end = now.saturating_add(BLOCK_SAMPLES);
        self.place(schedule, now);
        let mut asked = false;
        for strip in &mut self.strips {
            if strip.outstanding() {
                continue;
            }
            let Some(samples) = strip.request(step_end) else { continue };
            strip.asking = samples;
            for device in strip.devices.iter_mut().filter(|device| device.rendered()) {
                asked |= device.ask(samples);
            }
        }
        asked
    }

    /// Gathers the blocks asked for this step that its pulls need, a
    /// strip's first, waiting for each no later than its process's
    /// deadline: `buffer_deadline`, where the device needs the buffer, or
    /// the process's ceiling from `asked_at` where no device waits
    /// (`Link::block_deadline`); and holds them for the mixer. The block
    /// asked ahead is left for the next step. On the audio thread.
    pub(super) fn gather(&mut self, asked_at: Instant, buffer_deadline: Instant, now: u64) {
        let step_end = now.saturating_add(BLOCK_SAMPLES);
        let mut waited = 0;
        for strip in &mut self.strips {
            if !strip.outstanding() || strip.needed(step_end).is_some_and(|needed| strip.rendered >= needed) {
                continue;
            }
            waited = gather_strip(strip, asked_at, buffer_deadline).saturating_add(waited);
        }
        self.waited_us = self.waited_us.saturating_add(waited);
    }

    /// Places what falls due for each device in its next request (gap M2):
    /// every message, begin and end due before the device's block being
    /// asked for ends, at its offset in that block; a message for a device
    /// not open when it falls due is dropped.
    fn place(&mut self, schedule: &mut Schedule, now: u64) {
        let step_end = now.saturating_add(BLOCK_SAMPLES);
        // Past every strip's block, and a strip begun in this visit's.
        let before = self.strips.iter().filter_map(|strip| strip.limit(step_end)).fold(step_end.saturating_add(BLOCK_SAMPLES), u64::max);
        let strips = &mut self.strips;
        schedule.visit(before, DEVICES, |entry, exclusive| {
            let Some(strip) = strips.get_mut(usize::from(entry.voice)) else { return Visit::Done };
            place_one(strip, entry, exclusive, now, step_end)
        });
    }

    /// The values of a watch list, in its order (RULE-33 item 3): a level
    /// from the mixer's peak of that audio channel's voice since the last
    /// report, a band from its octave band's peak since then (DEC-8301
    /// item 3.2), the envelope's stage and level and the voice count from
    /// the device the slot names (script-api.md section 3.5.8, gap M3).
    /// The count written.
    pub(super) fn metered(&self, mixer: &mut Mixer, watch: &[WatchSlot], values: &mut [u8; MAX_WATCH_SLOTS]) -> usize {
        // One peak, and one set of bands, for each audio channel, taken
        // once however many slots read them.
        let mut peaks = [None; VOICES];
        let mut bands: [Option<[u16; SPECTRUM_BANDS]>; VOICES] = [None; VOICES];
        let mut count = 0_usize;
        for (slot, value) in watch.iter().zip(values.iter_mut()) {
            let voice = usize::from(slot.channel);
            *value = if slot.kind == WATCH_LEVEL {
                match peaks.get_mut(voice) {
                    Some(peak) => *peak.get_or_insert_with(|| meter_level(mixer.take_peak(voice))),
                    None => 0,
                }
            } else if slot.kind == WATCH_BANDS {
                match bands.get_mut(voice) {
                    Some(held) => held.get_or_insert_with(|| mixer.take_bands(voice)).get(usize::from(slot.part)).map_or(0, |peak| meter_level(*peak)),
                    None => 0,
                }
            } else {
                self.strips.get(voice).and_then(|strip| metered_device(strip, slot.device)).map_or(0, |device| device.meter(slot.kind, slot.part))
            };
            count = count.saturating_add(1);
        }
        count
    }

    /// A channel's start or stop applied as it arrives, for its devices:
    /// a start of another sound ends them, a stop ends them, each from
    /// their next block.
    pub(super) fn settle_now(&mut self, voice: u8, what: What) {
        let Some(strip) = self.strips.get_mut(usize::from(voice)) else { return };
        match what {
            What::Start(start) if strip.key != Some(start.key) => strip.end_all(0, start.fade_ms),
            What::Stop(fade_ms) => strip.end_all(0, fade_ms),
            _ => {}
        }
    }

    /// Applies what falls due in the mix (`schedule::MIX`) for the voice of
    /// a begin: the mixer's voice started for the strip, if it is not
    /// playing it already.
    pub(super) fn begin_voice(&mut self, voice: u8, instance: u32, mixer: &mut Mixer) {
        let Some(strip) = self.strips.get_mut(usize::from(voice)) else { return };
        let Some(device) = strip.devices.iter().find(|device| device.instance == instance && device.rendered()) else { return };
        if strip.voice_on || strip.key != Some(device.key) {
            return;
        }
        let start = &device.start;
        let begin = neoteletext_audio_mix::Start {
            key: device.key,
            gain: start.gain,
            fade_ms: start.fade_ms,
            looped: false,
            duck_percent: start.duck_percent,
            after_current: false,
        };
        mixer.start(usize::from(voice), begin);
        strip.voice_on = true;
    }

    /// The mixer's voice for `voice` no longer plays its strip: a stop, or
    /// another sound started there.
    pub(super) fn voice_off(&mut self, voice: u8) {
        if let Some(strip) = self.strips.get_mut(usize::from(voice)) {
            strip.voice_on = false;
        }
    }

    /// Whether `voice`'s strip has no open device left: an end of its last
    /// stops the voice.
    pub(super) fn strip_closed(&self, voice: u8) -> bool {
        self.strips.get(usize::from(voice)).is_some_and(|strip| strip.voice_on && !strip.open())
    }
}

/// The device a watch slot naming `device` reads on a strip: a script's
/// device by its local id, so that two devices of one family sharing the
/// channel are metered apart (gap M3); for [`CHANNEL_DEVICE`], the one a
/// page's rules reach, device 0 if open, else the oldest open one
/// (script-api.md section 3.5.2).
fn metered_device(strip: &Strip, device: u16) -> Option<&Device> {
    let open = || strip.devices.iter().map(Box::as_ref).filter(|open| open.live());
    if device != CHANNEL_DEVICE {
        return open().find(|open| open.id == device);
    }
    open().find(|open| open.id == CHANNEL_DEVICE).or_else(|| open().next())
}

/// Places one scheduled entry for a device of `strip`, if it falls due in
/// the block being asked for; `now` and `step_end` are the step's first
/// mix sample and the one after its last.
fn place_one(strip: &mut Strip, entry: &Entry, exclusive: &[u8], now: u64, step_end: u64) -> Visit {
    // A strip playing takes what falls due before the block it asks for
    // ends. One with no device playing takes effect in the mix's own step:
    // it has no samples yet, or only those of devices stopped, which
    // ended where the mix stopped rendering it (the channel fell silent and
    // the device ran on, or stopped and started again), so a begin due at
    // the mix's sample now would wait behind them for ever.
    let limit = if strip.playing() { strip.limit(step_end).unwrap_or(step_end) } else { step_end };
    if entry.due >= limit {
        return Visit::Keep;
    }
    let offset = strip.offset(entry.due);
    match entry.what {
        What::Midi(message) => match strip.live_mut(entry.device) {
            Some(device) => {
                if device.placed.push_channel(offset, message).is_ok() {
                    Visit::Done
                } else {
                    Visit::Hold
                }
            }
            None => Visit::Done,
        },
        What::Exclusive(_) => match strip.live_mut(entry.device) {
            Some(device) => {
                if device.placed.push_system_exclusive(offset, exclusive).is_ok() {
                    Visit::Done
                } else {
                    Visit::Hold
                }
            }
            None => Visit::Done,
        },
        What::End(fade_ms) => {
            if let Some(device) = strip.live_mut(entry.device) {
                device.end(offset, fade_ms);
            }
            Visit::Done
        }
        What::Begin(instance) => {
            let Some(index) = strip.devices.iter().position(|device| device.instance == instance && device.stage == Stage::Waiting) else {
                return Visit::Done;
            };
            let key = strip.devices.get(index).map(|device| device.key);
            let joins = strip.open() && key.is_some() && key == strip.key && strip.first.is_some();
            if !joins && let Some(key) = key {
                strip.restart(key, entry.due.max(now));
            }
            let offset = strip.offset(entry.due);
            // A device of the same number open on the channel is replaced
            // (script-api.md section 3.5.2: a start of device 0 replaces
            // it).
            let id = strip.devices.get(index).map_or(0, |device| device.id);
            for other in strip.devices.iter_mut().filter(|other| other.id == id && other.live()) {
                other.end(offset, neoteletext_audio::MIN_FADE_MS);
            }
            if let Some(device) = strip.devices.get_mut(index) {
                device.stage = Stage::Playing;
                // When its begin took effect on the audio thread (TODO-8275).
                #[cfg(feature = "timed-test")]
                protocol::timed_test::mark("sound", "local-begun", Instant::now(), format_args!(""));
            }
            Visit::Done
        }
        // A sound started on the channel replaces its devices; a stop ends
        // them, each over its own fade.
        What::Start(start) => {
            if strip.key != Some(start.key) {
                strip.end_all(offset, start.fade_ms);
            }
            Visit::Done
        }
        What::Stop(fade_ms) => {
            strip.end_all(offset, fade_ms);
            Visit::Done
        }
        What::Gain { .. } | What::Spent => Visit::Done,
    }
}

/// Gathers every block a strip's devices were asked for, sums them through
/// their fades and holds the sum for the mixer: the microseconds waited.
/// Each block is waited for until its link's deadline for a gather begun
/// at `asked_at` in a buffer that ends its waits at `buffer_deadline`.
fn gather_strip(strip: &mut Strip, asked_at: Instant, buffer_deadline: Instant) -> u64 {
    let mut sum = [0_i32; BLOCK];
    let mut waited = 0_u64;
    for device in strip.devices.iter_mut().filter(|device| device.outstanding.is_some()) {
        let before = device.waited_us;
        let deadline = device.link.block_deadline(asked_at, buffer_deadline);
        device.gather(deadline, &mut sum);
        waited = waited.saturating_add(device.waited_us.saturating_sub(before));
        #[cfg(feature = "timed-test")]
        if !device.note_awaited && device.block.iter().any(|&sample| sample != 0) {
            strip.note_held = true;
        }
    }
    let samples = strip.asking.min(BLOCK);
    strip.held.push(sum.get(..samples).unwrap_or_default());
    strip.rendered = strip.rendered.saturating_add(u64::try_from(samples).unwrap_or(0));
    waited
}

impl Pull for Locals {
    // The strip's rendered samples, oldest first; an effect's taps for its
    // next request kept from them (effects.md section 2).
    fn pull(&mut self, voice: usize, key: SoundKey, taps: &Taps<'_>, block: &mut [i16]) {
        let Some(strip) = self.strips.get_mut(voice).filter(|strip| strip.key == Some(key)) else {
            block.fill(0);
            return;
        };
        strip.held.take(block);
        strip.pulled = strip.pulled.saturating_add(u64::try_from(block.len()).unwrap_or(u64::MAX));
        for device in strip.devices.iter_mut().filter(|device| device.rendered() && device.masks.reads != 0) {
            carried_taps(device.masks.reads, taps, BLOCK, &mut device.taps);
        }
        #[cfg(feature = "timed-test")]
        if core::mem::take(&mut strip.note_held) {
            self.note_pulled = true;
        }
    }

    // An effect replaces the direct sound of the channels its last block
    // takes (the engine's DEC-7022 item 1); the mixer passes over any bit
    // not below the voice.
    fn take_mask(&mut self, voice: usize, key: SoundKey) -> u8 {
        self.strips
            .get(voice)
            .filter(|strip| strip.key == Some(key))
            .map_or(0, |strip| strip.devices.iter().filter(|device| device.rendered()).fold(0, |take, device| take | device.masks.take))
    }
}
