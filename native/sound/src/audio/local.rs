//! Local sounds (neoteletext-common's `docs/page-rules.md` RULE-60 and
//! RULE-62): a synthesizer sound with no blocks from the server, whose
//! instrument is rendered just in time as the mixer asks for its pulled
//! voice's samples, in blocks of `LOCAL_BLOCK_SAMPLES`. A rule's MIDI
//! message waits in a small queue and goes with the next block's request,
//! so it waits at most one block.
//!
//! The instruments are not here (DEC-7605, TODO-7590): everything given to
//! one is untrusted, its bank images, its setup block and every MIDI
//! message coming from a page's channel through its decoder, and this
//! helper holds the sound server's socket. They are made, fed and
//! rendered in the instrument process, confined as a decoder is, through
//! the link (`link.rs`); a local sound here is that process's number for
//! it, its queue, and the meters of its last block.
//!
//! An effect (neoteletext-common `docs/audio/effects.md`, the engine's
//! DEC-7769) is a local sound made from the audio channels below its own.
//! Its last block said which channels it wants (`reads`) and which
//! channels' direct sound it replaces (`take`); each request carries the
//! mixer's taps of the channels it wants, and the mixer leaves out the
//! channels it takes. Both are held here to the channels below the
//! effect's own, whatever the instrument process says: none is read
//! before the first block, which is silent.

use std::sync::Arc;

use neoteletext_audio::CHANNELS;
use neoteletext_audio_mix::{Mixer, Pull, SoundKey, Taps, meter_level};
use neoteletext_rules::table::{WATCH_ENVELOPE_LEVEL, WATCH_ENVELOPE_STAGE, WATCH_LEVEL, WATCH_VOICES};
use protocol::audio::{LocalStart, MAX_WATCH_SLOTS, WatchSlot};
use protocol::instruments::{ChannelMasks, MAX_QUEUED_MIDI, METER_PARTS, PartMeter, TAP_CHANNELS, TapBlock};

use super::link::{Link, Rendered};

/// The MIDI messages that wait for a local sound's next block (RULE-62,
/// REQ-6535 item 2): one arriving at a full queue is dropped and counted.
/// All of them go with that block's request.
pub const LOCAL_MIDI_QUEUE: usize = MAX_QUEUED_MIDI;
/// The buffers running whose local sounds took longer to render than the
/// time they fill, after which a view's local sounds are stopped (RULE-62).
pub const LOCAL_OVERRUN_BUFFERS: u32 = 8;
/// The audio channels of a view, as a count of voices.
pub(super) const VOICES: usize = CHANNELS as usize;

/// A MIDI note-on's status, its channel in the low four bits.
#[cfg(feature = "timed-test")]
const NOTE_ON: u8 = 0x90;
#[cfg(feature = "timed-test")]
const STATUS_KIND: u8 = 0xF0;

/// One MIDI channel voice message of a rule: its status and two data bytes.
type Midi = [u8; 3];

/// One local sound: the instrument process's number for it, and the
/// messages waiting for its next block.
pub(super) struct LocalVoice {
    /// The mixer's key of its pulled sound.
    pub(super) key: SoundKey,
    link: Arc<Link>,
    /// The instrument process's number for it.
    local: u32,
    /// The messages waiting, oldest first, in arrival order.
    queue: [Midi; LOCAL_MIDI_QUEUE],
    queue_length: usize,
    /// Messages that arrived at a full queue.
    pub(super) dropped: u32,
    /// A message was dropped since the queue last went with a block, and
    /// the view was told (script-api.md section 3.5.9): one report for
    /// each full queue, not one for each message.
    drop_told: bool,
    /// Every note is to be released before the next block: the sound was
    /// stopped or replaced.
    release: bool,
    /// It was stopped, or replaced on its audio channel: its notes ring
    /// out, and it is no longer an open local sound (RULE-97).
    pub(super) ended: bool,
    /// Each part's meter after its last block (RULE-31).
    meters: [PartMeter; METER_PARTS],
    /// What its last block asked of the mixer: an effect's channels to
    /// read and to take; none for an instrument.
    masks: ChannelMasks,
    /// Where a note's first sample that is not silence stands (RULE-66).
    #[cfg(feature = "timed-test")]
    note: NoteWatch,
}

/// The timed test's watch for a note's first sample that is not silence
/// (RULE-66).
#[cfg(feature = "timed-test")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum NoteWatch {
    /// No note-on waits for its first sample.
    Idle,
    /// A note-on was sent and its first sample is still to come.
    Awaiting,
    /// The block just rendered holds it.
    Sounded,
}

impl LocalVoice {
    /// The instrument a start names, made and given its setup and the
    /// banks given for it, in the instrument process; `None` for a family,
    /// a variant or an option it has no instrument for, or when it did not
    /// answer. This waits for the instrument process, and is called before
    /// the mixers' lock is taken.
    pub(super) fn new(key: SoundKey, link: &Arc<Link>, start: &LocalStart, banks: Vec<Vec<u8>>) -> Option<Box<Self>> {
        let local = link.start(start, banks)?;
        Some(Box::new(Self {
            key,
            link: Arc::clone(link),
            local,
            queue: [[0; 3]; LOCAL_MIDI_QUEUE],
            queue_length: 0,
            dropped: 0,
            drop_told: false,
            release: false,
            ended: false,
            meters: [PartMeter::default(); METER_PARTS],
            masks: ChannelMasks::default(),
            #[cfg(feature = "timed-test")]
            note: NoteWatch::Idle,
        }))
    }

    /// Queues a rule's MIDI message for the next block (RULE-62): whether
    /// a full queue dropped it, for the first time since the queue last
    /// went with a block, so that the view is told once.
    pub(super) fn queue(&mut self, message: Midi) -> bool {
        if let Some(slot) = self.queue.get_mut(self.queue_length) {
            *slot = message;
            self.queue_length = self.queue_length.saturating_add(1);
            return false;
        }
        self.dropped = self.dropped.saturating_add(1);
        !core::mem::replace(&mut self.drop_told, true)
    }

    /// The link and the instrument process's number for this sound, for a
    /// message sent outside a block's request.
    pub(super) fn target(&self) -> (Arc<Link>, u32) {
        (Arc::clone(&self.link), self.local)
    }

    /// The sound was stopped or replaced: every note is released before
    /// the next block, and what waited is forgotten (RULE-60).
    pub(super) fn release(&mut self) {
        self.queue_length = 0;
        self.release = true;
    }

    /// Whether its instrument process has failed for good.
    pub(super) fn lost(&self) -> bool {
        self.link.failed()
    }

    /// Sends every message waiting, in arrival order, with the request for
    /// the next block and the taps its last block asked for, and takes the
    /// block back (RULE-62). On the audio thread: no allocation, and a wait
    /// bounded by the link's deadline.
    fn render(&mut self, taps: &Taps<'_>, block: &mut [i16]) {
        let Self { link, local, queue, queue_length, release, meters, masks, drop_told, .. } = self;
        let waiting = queue.get(..*queue_length).unwrap_or(&[]);
        #[cfg(feature = "timed-test")]
        let note_began = waiting.iter().any(|&[status, _, velocity]| status & STATUS_KIND == NOTE_ON && velocity != 0);
        let carried = carried_taps(masks.reads, taps, block.len());
        let rendered = link.render(*local, *release, waiting, &carried, block, meters, masks);
        match rendered {
            Rendered::Sent => {
                *queue_length = 0;
                *release = false;
                *drop_told = false;
            }
            Rendered::Busy => {}
            // Its instrument process is gone: nothing it asked holds, so
            // every channel it took is heard again.
            Rendered::Lost => {
                *queue_length = 0;
                *release = false;
                *masks = ChannelMasks::default();
            }
        }
        #[cfg(feature = "timed-test")]
        {
            if note_began && rendered != Rendered::Busy {
                self.note = NoteWatch::Awaiting;
            }
            if self.note == NoteWatch::Awaiting && block.iter().any(|sample| *sample != 0) {
                self.note = NoteWatch::Sounded;
            }
        }
    }

    /// One metered value of the instrument after its last block (RULE-31,
    /// RULE-33).
    fn meter(&self, kind: u8, part: u8) -> u8 {
        let meter = self.meters.get(usize::from(part)).copied().unwrap_or_default();
        match kind {
            WATCH_ENVELOPE_STAGE => meter.stage,
            WATCH_ENVELOPE_LEVEL => meter.level,
            WATCH_VOICES => meter.voices,
            _ => 0,
        }
    }
}

/// The taps a request carries: the newest `length` samples of each channel
/// `reads` names that the voice may read, which are the channels below its
/// own ([`Taps::may_read`]); the others are not carried.
fn carried_taps(reads: u8, taps: &Taps<'_>, length: usize) -> TapBlock {
    let mut carried = TapBlock::NONE;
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
    carried
}

impl Drop for LocalVoice {
    /// Its instrument is forgotten in the instrument process. A local
    /// sound is dropped by the reader of the trusted core, after the
    /// mixers' lock is let go, never on the audio thread.
    fn drop(&mut self) {
        self.link.end(self.local);
    }
}

/// The local sounds of one view, by audio channel, and the banks given for
/// the one about to start on each.
#[derive(Default)]
pub(super) struct Locals {
    pub(super) voices: [Option<Box<LocalVoice>>; VOICES],
    pub(super) pending_banks: [Vec<Vec<u8>>; VOICES],
    /// Buffers running whose local sounds overran their time.
    overruns: u32,
    /// The page the local sounds belong to is paused (RULE-111 case 4,
    /// RULE-62): nothing is rendered for them, their notes released and
    /// their instruments kept.
    pub(super) paused: bool,
    /// The timed test's word (RULE-66): a local sound's instrument gave the
    /// first block of a note that is not silence, and the mixer has yet to
    /// play its first such sample.
    #[cfg(feature = "timed-test")]
    pub(super) note_pulled: bool,
    /// Where in the block of the mix just rendered that first sample is.
    #[cfg(feature = "timed-test")]
    pub(super) note_in_block: Option<usize>,
}

impl Locals {
    /// Pauses every local sound with its notes released, or lets them
    /// render again (RULE-111 case 4). A note held when the page was
    /// paused does not sound on its return.
    pub(super) fn pause(&mut self, paused: bool) {
        if paused && !self.paused {
            for local in self.voices.iter_mut().flatten() {
                local.release();
            }
        }
        self.paused = paused;
    }

    /// Queues a rule's or a script's MIDI message for the local sound on
    /// audio channel `voice` (RULE-62): the refusal to tell the view of,
    /// once for each full queue.
    pub(super) fn queue(&mut self, voice: u8, message: Midi) -> Option<(u8, protocol::script::Refusal)> {
        let local = self.voices.get_mut(usize::from(voice)).and_then(Option::as_mut)?;
        local.queue(message).then_some((voice, protocol::script::Refusal::Queue))
    }

    /// Whether any local sound is held.
    pub(super) fn any(&self) -> bool {
        self.voices.iter().any(Option::is_some)
    }

    /// Whether an open local sound's instrument process has failed for
    /// good (DEC-7605): its sounds are then stopped and the view told, as
    /// for an overrun (RULE-62).
    pub(super) fn lost(&self) -> bool {
        self.voices.iter().flatten().any(|local| !local.ended && local.lost())
    }

    /// Notes how long rendering one buffer took against the time it
    /// fills, when this view has local sounds; true once it overran for
    /// [`LOCAL_OVERRUN_BUFFERS`] buffers running (RULE-62).
    pub(super) fn overran(&mut self, took_us: u64, fills_us: u64) -> bool {
        if !self.any() || took_us <= fills_us {
            self.overruns = 0;
            return false;
        }
        self.overruns = self.overruns.saturating_add(1);
        if self.overruns < LOCAL_OVERRUN_BUFFERS {
            return false;
        }
        self.overruns = 0;
        true
    }

    /// The values of a watch list, in its order (RULE-33 item 3): a level
    /// from the mixer's peak of that audio channel's voice since the last
    /// report, the envelope's stage and level and the voice count from the
    /// local sound's instrument. The count written.
    pub(super) fn metered(&self, mixer: &mut Mixer, watch: &[WatchSlot], values: &mut [u8; MAX_WATCH_SLOTS]) -> usize {
        // One peak for each audio channel, taken once however many slots
        // read it.
        let mut peaks = [None; VOICES];
        let mut count = 0_usize;
        for (slot, value) in watch.iter().zip(values.iter_mut()) {
            let voice = usize::from(slot.channel);
            *value = if slot.kind == WATCH_LEVEL {
                match peaks.get_mut(voice) {
                    Some(peak) => *peak.get_or_insert_with(|| meter_level(mixer.take_peak(voice))),
                    None => 0,
                }
            } else {
                self.voices.get(voice).and_then(Option::as_ref).map_or(0, |local| local.meter(slot.kind, slot.part))
            };
            count = count.saturating_add(1);
        }
        count
    }
}

impl Pull for Locals {
    // An instrument makes its own sound and asks for no taps; an effect
    // is given the taps its last block asked for (effects.md section 2).
    fn pull(&mut self, voice: usize, key: SoundKey, taps: &Taps<'_>, block: &mut [i16]) {
        match self.voices.get_mut(voice).and_then(Option::as_mut).filter(|local| local.key == key && !self.paused) {
            Some(local) => {
                local.render(taps, block);
                #[cfg(feature = "timed-test")]
                {
                    if local.note == NoteWatch::Sounded {
                        local.note = NoteWatch::Idle;
                        self.note_pulled = true;
                    }
                }
            }
            None => block.fill(0),
        }
    }

    // An effect replaces the direct sound of the channels its last block
    // takes (the engine's DEC-7022 item 1); the mixer passes over any bit
    // not below the voice. A paused view's effect takes nothing, so its
    // sources are heard as they are.
    fn take_mask(&mut self, voice: usize, key: SoundKey) -> u8 {
        self.voices.get(voice).and_then(Option::as_ref).filter(|local| local.key == key && !self.paused).map_or(0, |local| local.masks.take)
    }
}
