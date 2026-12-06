//! The interface's sound (the engine's area AUD, decisions 37, 38 and 40): the
//! voice operations the trusted core passes on are applied to one engine
//! mixer for each channel, so every tab is heard and each can be muted, and
//! the operating system's output device plays their sum, through the
//! helper's own output stream (`sound-output`).
//! The mixers run at the pulled rate, 48,000 samples a second, whatever the
//! device's, in fixed blocks of 128 samples, and their sum is resampled to
//! the device's rate after the mix (`resample.rs`, TODO-7796): an effect's
//! taps are valid only at the pulled rate (the engine's DEC-7022 item 5),
//! and fixed blocks keep what an effect makes the same however the device
//! cuts its pulls. The resampled sum goes out through a look-ahead limiter
//! (`limiter.rs`, REQ-6933), which keeps it under -1 dBFS without cutting
//! the wave and delays it by 1.5 milliseconds.
//!
//! The mixers are shared between the thread that reads the trusted core and
//! the device's audio thread behind a mutex. The reader holds it only to
//! apply one operation; the audio thread holds it only to render one
//! buffer, which never allocates or frees. The reader allocates a sound's
//! samples, or a live sound's ring, before it takes the lock and gives the
//! buffer to the mixer whole (finding F-55): allocating the largest sound,
//! two minutes at 48 kHz, under the lock held the audio thread up for as
//! long as the allocator took: at worst 2.0 ms of 20 tries, against
//! 25 µs to apply the definition given its buffer (release build, macOS,
//! 24 October 2026), and a device buffer is about 10 ms. Under the lock
//! the mixer may still grow its small table of sounds, and frees a sound
//! that one of the same key replaces or that was forgotten. The audio
//! thread waits for the lock rather than skipping a buffer: a skipped
//! buffer is a click. What the reader frees itself (a channel's whole
//! mixer, a ring the mixer refused) it frees after letting go.
//!
//! The device runs only while a channel sounds. Whichever thread finds
//! that the channels went from silent to sounding or back, or that one
//! tab started or stopped showing it sounds, wakes a watcher
//! through a channel (decision 46: a program waits on what it needs, never
//! by looking again on a timer); the watcher tells the window, which
//! starts or stops the device. Idle, the browser then costs the audio
//! thread nothing: before this, the device ran all the time and woke the
//! process about a hundred times a second (measured 21 October 2026).
//!
//! The settings' sound and volume (requirement 19.4) are each mixer's
//! master: off silences every channel, and the volume scales them all.
//!
//! A page's local sounds (page-rules.md RULE-60, RULE-62, script-api.md
//! section 3.5) are devices rendered on the audio thread's word, a step of
//! 128 samples at a time ahead of each mixer's pulls (`local.rs`), by
//! instruments in the instrument process, confined as a decoder is, which
//! hands back only blocks of samples (`link.rs`, DEC-7605); while one
//! plays, the device runs, so that a note never waits for it to start.
//! What a view sends with a time offset waits in its schedule
//! (`schedule.rs`) and takes effect at its own sample of the mix: a device's
//! message at its offset in the device's block, a channel's start, stop
//! and gain with the mixer's block split at it (script-api.md section
//! 3.5.3, gap M2).
//!
//! The thread's time is the budget (DEC-7888): the time it waits on local
//! sounds in each device buffer is measured on its own clock, in total and
//! for each view, and held to `LOCAL_RENDER_SHARE` of the buffer; past it
//! for two buffers running, the view furthest over its fair share steps
//! down one step, and every view returns to full after a second under
//! budget. Behind it, RULE-62's stop of the view most over its share after
//! eight buffers running over their time, on the thread's total, with the
//! device reporting an underrun among them (TODO-7757 step 3). What a page's rules watch
//! (RULE-32, RULE-33) is metered after each buffer and told the trusted
//! core once half a tick of frames was rendered: each watched
//! audio channel's peak before the master volume and the mute, and a local
//! sound's envelope and voice count. Neither a condition nor a rule is
//! known here.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use neoteletext_audio_mix::{Mixer, Start};
use neoteletext_rules::table::WATCH_LEVEL;
use protocol::audio::{Audio, MAX_WATCH_SLOTS, Sound, WatchSlot};
use protocol::script::Refusal;

use held::Held;
use limiter::Limiter;
use local::{Device, Locals, ROUNDS, VOICES};
use names::{Name, Names};
use resample::{BLOCK_SAMPLES, MIX_RATE_HZ, Resampler};
use schedule::{Entry, MIX, Schedule, Visit, What};

// A script's stream is fed holding, on average, the lead the mixer trims
// a live sound's rate to keep buffered; otherwise the stream is played
// away early, or late, by the difference (TODO-7928).
const _: () = assert!(protocol::script::sound::STREAM_LEAD_MS == neoteletext_audio_mix::STREAM_TARGET_MS);

pub mod buffer;
mod device;
mod held;
mod limiter;
mod link;
mod local;
#[cfg(test)]
mod local_tests;
mod names;
mod resample;
mod schedule;
#[cfg(test)]
mod schedule_tests;
#[cfg(test)]
mod tests;

pub use device::{Speaker, render};
pub use link::{Deadlines, LOCAL_RENDER_SHARE_PERCENT, Link, MISSES_BEFORE_GIVING_UP};
pub use local::LOCAL_OVERRUN_BUFFERS;

/// The reports of the audio thread that wait for the helper's loop: a few
/// buffers' worth for every view; one that finds no room is dropped, and
/// the next takes its place.
pub const TOLD_QUEUE: usize = 64;
/// The parts of a second after which what is watched is reported: half a
/// tick of a page's rules. RULE-33 item 3 says a sixtieth of a second, by
/// which a device buffer of 10 milliseconds is reported only every second
/// time and RULE-65's 45 milliseconds from a key to its level is missed
/// by a buffer; RULE-65 counts on "the level of the device buffer in
/// which the note began [being] reported at that buffer's end". With half
/// a tick every buffer of 400 frames or more at 48 kHz is reported at its
/// end, and smaller buffers are still held to this many reports a second
/// (DEC-6573, TODO-6575).
const REPORTS_PER_SECOND: u32 = HALF_TICKS_PER_TICK * neoteletext_rules::limits::TICKS_PER_SECOND;
/// The halves of a tick.
const HALF_TICKS_PER_TICK: u32 = 2;
/// The parts of a second of silence after which a view whose local sound
/// plays nothing no longer shows as sounding (RULE-62: a view's speaker
/// mark follows what is heard).
const UNHEARD_PER_SECOND: u32 = 2;
/// Microseconds in a second.
const MICROSECONDS_PER_SECOND: u64 = 1_000_000;
/// Per cent of a whole.
const PERCENT: u64 = 100;
/// The buffers running over the render budget after which the view
/// furthest over its fair share steps down (DEC-7888 item 4: "when the
/// measured total passes the budget for 2 buffers running").
const DEGRADE_AFTER_BUFFERS: u32 = 2;
/// The microseconds under budget after which every view stepped down
/// returns to full (DEC-7888 item 4: "returns after a second under
/// budget").
const RESTORE_AFTER_US: u64 = MICROSECONDS_PER_SECOND;

/// What the audio thread tells the helper's loop, for the trusted core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Told {
    /// The values of one view's watch list, in its order (RULE-33 item 3).
    Metered {
        /// The view's channel.
        channel: u32,
        /// The values, of which the first `count` are the list's.
        values: [u8; MAX_WATCH_SLOTS],
        /// How many.
        count: usize,
    },
    /// One view's local sounds overran their time and were stopped
    /// (RULE-62).
    Overrun {
        /// The view's channel.
        channel: u32,
    },
    /// A cue of one of a view's sounds was heard (RULE-109): the device
    /// buffer holding its sample has been rendered.
    Cue {
        /// The view's channel.
        channel: u32,
        /// The audio channel.
        voice: u8,
        /// The cue's number.
        number: u8,
    },
    /// The device reported an underrun, or a buffer took longer to fill
    /// than its own time (page-rules.md RULE-97 item 3).
    DeviceTrouble,
    /// The time spent rendering one view's sounds since it was last told
    /// (REQ-6626 item 1 b).
    Spent {
        /// The view's channel.
        channel: u32,
        /// Microseconds.
        microseconds: u32,
    },
    /// The render budget stepped one of the view's devices down, or the
    /// view back to full (DEC-7888 item 4, script-api.md section 3.5.10's
    /// `degraded`): told as event 25 with reason
    /// [`Refusal::Voices`], [`Refusal::Ahead`], [`Refusal::Stopped`] or
    /// [`Refusal::Restored`].
    Degraded {
        /// The view's channel.
        channel: u32,
        /// The device's audio channel.
        voice: u8,
        /// The device: 0, or a script's local id.
        device: u16,
        /// The step.
        what: Refusal,
    },
}

/// The most frames at the device's rate rendered at once: buffers larger
/// than this are rendered in pieces, so the scratch buffer is allocated
/// once, before playing.
const SCRATCH_FRAMES: usize = 8192;

/// The mixers the reader and the audio thread share.
pub type Shared = Arc<Mutex<Mixers>>;

/// The channels of the frames the mixers make: one, copied to each of the
/// device's. The limiter is made for this many and gives them one gain,
/// so that stereo (DEC-6924 item 10 (ii)) changes this number and not the
/// limiter.
const OUTPUT_CHANNELS: usize = 1;

/// The loudest volume: the engine mixer's master is a percentage.
const MAX_VOLUME: u8 = 100;
const _: () = assert!(MAX_VOLUME == protocol::settings::MAX_VOLUME);

/// One channel's mixer, the keys it knows the decoder's names by, its
/// local sounds and what it has scheduled.
struct Channel {
    mixer: Mixer,
    names: Names,
    locals: Locals,
    schedule: Schedule,
    /// The samples its mixer holds, against what the helper may hold
    /// (REQ-5524).
    held: Held,
    /// Whether its output was other than silence lately, and for how many
    /// frames it has been silent.
    heard: bool,
    silent_frames: usize,
    /// Microseconds spent rendering it since last told (REQ-6626), and
    /// for the device buffer being filled (RULE-62).
    spent_us: u64,
    buffer_us: u64,
    /// Whether its tab showed as sounding when the watcher was last woken:
    /// a tab that starts or stops sounding while another sounds on changes
    /// the set the tabs' speakers show, though not whether the device runs.
    noted: bool,
}

impl Channel {
    fn new() -> Self {
        Self {
            mixer: Mixer::new(MIX_RATE_HZ),
            names: Names::default(),
            locals: Locals::default(),
            schedule: Schedule::default(),
            held: Held::default(),
            heard: false,
            silent_frames: 0,
            spent_us: 0,
            buffer_us: 0,
            noted: false,
        }
    }

    /// Whether the view's tab shows it sounds: something plays or is about
    /// to, and where a local sound is held, something of it was heard
    /// lately (RULE-62).
    fn sounding(&self) -> bool {
        (self.mixer.active() || self.schedule.starting()) && (!self.locals.any() || self.heard)
    }

    /// Whether it is mixed: something plays, or is scheduled to.
    fn busy(&self) -> bool {
        self.mixer.active() || self.schedule.bytes() != 0
    }
}

/// One mixer for each channel with sound, at the pulled rate, their sum
/// resampled to the output's rate.
pub struct Mixers {
    /// The output device's rate.
    rate_hz: u32,
    /// The mixers' sum between blocks, resampled to the output's rate.
    resampler: Resampler,
    channels: BTreeMap<u32, Channel>,
    /// The settings: page sounds play, and their volume.
    sound: bool,
    volume: u8,
    /// The channels whose tabs are muted.
    muted: BTreeSet<u32>,
    /// Whether any channel sounded when last looked, and how many channels
    /// showed as sounding: a channel removed while sounding changes the
    /// count, as one starting or stopping changes its own mark.
    active: bool,
    shown: usize,
    /// Each view's watch list (RULE-33 item 2), kept apart from its mixer,
    /// so a list given before the view's first sound holds when its mixer
    /// is made.
    watches: BTreeMap<u32, Vec<WatchSlot>>,
    /// The output frames rendered since what is watched was last reported.
    since_report: usize,
    /// Where the audio thread tells what it metered and what it stopped.
    told: Option<SyncSender<Told>>,
    /// Woken when that changes. It holds one wake, and a wake that finds
    /// one waiting is not needed: the watcher looks afresh each time.
    wake: Option<SyncSender<()>>,
    /// The limiter the channels' sum goes out through (REQ-6933). It is
    /// here, with the mixers and under their lock, so that what it holds
    /// back goes on into the next buffer when the device is opened again
    /// (RULE-97), and the audio thread takes no lock for it.
    limiter: Limiter,
    /// Each view's link to the instrument process of its channel identity,
    /// which renders its local sounds (DEC-7605, DEC-7773 item 2): views of
    /// other identities have other processes, so none hears another's MIDI
    /// or taps. A view with none has its local sounds refused, as one of a
    /// family with no instrument is.
    links: BTreeMap<u32, Arc<Link>>,
    /// Each view's anchor (script-api.md section 3.5.13, gap M2): the
    /// sample of the mix its step's timed operations are placed after,
    /// kept apart from its mixer as a watch list is.
    anchors: BTreeMap<u32, u64>,
    /// The samples mixed since the mixers were made: the mix's clock.
    mixed: u64,
    /// The underruns the output device has reported, counted by its
    /// trouble callback, and the count when last looked at.
    underruns: Arc<AtomicU32>,
    underruns_seen: u32,
    /// Device buffers running whose local sounds' waits passed the render
    /// budget, and microseconds of buffers under it since (DEC-7888).
    over_budget: u32,
    under_budget_us: u64,
    /// Device buffers running that took longer to render than they last,
    /// and the underruns the device reported among them (RULE-62,
    /// TODO-7757 step 3).
    overrun_run: u32,
    underruns_in_run: u32,
    /// The timed test's mark (RULE-66): the number of the mix's sample that
    /// is a note's first not silent, until the device is handed it; and
    /// that it has been, until the mark is written.
    #[cfg(feature = "timed-test")]
    note_at: Option<i64>,
    #[cfg(feature = "timed-test")]
    note_handed: bool,
}

impl Mixers {
    /// No channel has sound yet, for an output device of `rate_hz`; sound
    /// is on at full volume until the settings say otherwise.
    #[must_use]
    pub fn new(rate_hz: u32) -> Self {
        Self {
            rate_hz,
            channels: BTreeMap::new(),
            sound: true,
            volume: MAX_VOLUME,
            muted: BTreeSet::new(),
            active: false,
            shown: 0,
            watches: BTreeMap::new(),
            since_report: 0,
            told: None,
            wake: None,
            limiter: Limiter::new(rate_hz, OUTPUT_CHANNELS),
            links: BTreeMap::new(),
            anchors: BTreeMap::new(),
            mixed: 0,
            underruns: Arc::new(AtomicU32::new(0)),
            underruns_seen: 0,
            over_budget: 0,
            under_budget_us: 0,
            overrun_run: 0,
            underruns_in_run: 0,
            resampler: Resampler::new(rate_hz),
            #[cfg(feature = "timed-test")]
            note_at: None,
            #[cfg(feature = "timed-test")]
            note_handed: false,
        }
    }

    /// Whether the buffer just rendered hands the device a note's first
    /// sample that is not silence (RULE-66), told once.
    #[cfg(feature = "timed-test")]
    pub fn take_note_handed(&mut self) -> bool {
        core::mem::take(&mut self.note_handed)
    }

    /// Gives view `channel`'s local sounds their instrument process, the
    /// one of the view's channel identity (DEC-7605, DEC-7773 item 2): the
    /// local sounds it starts from now on are made and rendered there.
    pub fn attach(&mut self, channel: u32, link: Arc<Link>) {
        self.links.insert(channel, link);
    }

    /// The views given `link`, whose process was ended, have no instrument
    /// process from now on: their local sounds already made fail with it.
    pub fn detach(&mut self, link: &Arc<Link>) {
        self.links.retain(|_, held| !Arc::ptr_eq(held, link));
    }

    /// The frames by which what the device is given lags the mixers' sum
    /// resampled to its rate: the limiter's look-ahead (REQ-6933 item 3).
    #[must_use]
    pub const fn delay_frames(&self) -> usize {
        self.limiter.lookahead()
    }

    /// The views with a local sound open (RULE-97).
    #[must_use]
    pub fn views_with_locals(&self) -> Vec<u32> {
        self.channels.iter().filter(|(_, channel)| channel.locals.open() != 0).map(|(&number, _)| number).collect()
    }

    /// The local sounds open in every view.
    #[must_use]
    pub fn locals_open(&self) -> usize {
        self.channels.values().map(|channel| channel.locals.open()).sum()
    }

    /// Where the output device's trouble callback counts the underruns it
    /// reports, for RULE-62's stop (TODO-7757 step 3).
    #[must_use]
    pub fn underruns(&self) -> Arc<AtomicU32> {
        Arc::clone(&self.underruns)
    }

    /// Gives the audio thread where to tell what it metered and stopped.
    pub fn tell(&mut self, told: SyncSender<Told>) {
        self.told = Some(told);
    }

    /// Whether the output device is to run: a channel sounds or is about
    /// to. A local sound keeps it running while it plays, heard or not, so
    /// that a note never waits for the device to start (RULE-62). It
    /// runs on until the resampler and then the limiter have let out the
    /// end of the last sound.
    #[must_use]
    pub fn device_wanted(&self) -> bool {
        self.channels.values().any(Channel::busy) || self.resampler.holds_sound() || self.limiter.holds_sound()
    }

    /// Wakes the watcher when the channels went from silent to sounding or
    /// back, or when any one channel's tab started or stopped showing that
    /// it sounds. Called with the lock held, on the audio thread too: it
    /// never blocks or allocates.
    fn note_activity(&mut self) {
        let active = self.device_wanted();
        // Every tab's own mark, not only whether anything sounds: a second
        // tab that starts while the first plays on leaves the device as it
        // was, and its speaker was never shown when only that was watched.
        // A view with a local sound shows as sounding only while it is
        // heard, so its mark changes while the device runs on.
        let mut flipped = false;
        let mut shown = 0_usize;
        for channel in self.channels.values_mut() {
            let sounding = channel.sounding();
            flipped |= sounding != channel.noted;
            channel.noted = sounding;
            shown = shown.saturating_add(usize::from(sounding));
        }
        if active == self.active && shown == self.shown && !flipped {
            return;
        }
        self.active = active;
        self.shown = shown;
        if let Some(wake) = &self.wake
            && let Err(TrySendError::Disconnected(())) = wake.try_send(())
        {
            self.wake = None;
        }
    }

    /// Each channel's master: the volume, silent when sound is off or the
    /// tab is muted.
    fn master(&mut self, channel: u32) {
        let silent = !self.sound || self.muted.contains(&channel);
        if let Some(Channel { mixer, .. }) = self.channels.get_mut(&channel) {
            mixer.set_master(self.volume, silent);
        }
    }

    /// The channels sounding or about to, muted or not: their tabs show it.
    #[must_use]
    pub fn sounding(&self) -> BTreeSet<u32> {
        self.channels.iter().filter(|(_, channel)| channel.sounding()).map(|(&number, _)| number).collect()
    }

    /// Keeps the peak of exactly the audio channels of `channel` whose
    /// level its watch list reads (RULE-32: nothing is metered for a
    /// channel no rule watches).
    fn meter(&mut self, channel: u32) {
        let Some(Channel { mixer, .. }) = self.channels.get_mut(&channel) else { return };
        let watch = self.watches.get(&channel).map_or(&[][..], Vec::as_slice);
        for (voice, number) in (0..VOICES).zip(0_u8..) {
            let watched = watch.iter().any(|slot| slot.kind == WATCH_LEVEL && slot.channel == number);
            if mixer.is_metered(voice) != watched {
                mixer.set_metered(voice, watched);
            }
        }
    }

    /// Tells the helper's loop, without waiting: a report that finds no
    /// room is dropped.
    fn tell_loop(&mut self, told: Told) {
        if let Some(sender) = &self.told
            && let Err(TrySendError::Disconnected(_)) = sender.try_send(told)
        {
            self.told = None;
        }
    }

    /// One report of zeros for each view with a watch list: the output
    /// device stopped, and nothing more is reported until it runs again
    /// (RULE-33 item 3).
    pub fn report_silence(&mut self) {
        let silent: Vec<(u32, usize)> = self.watches.iter().map(|(&channel, watch)| (channel, watch.len())).collect();
        for (channel, count) in silent {
            self.tell_loop(Told::Metered { channel, values: [0; MAX_WATCH_SLOTS], count });
        }
    }

    /// Reports what each view's watch list reads, once half a tick of
    /// output frames was rendered since the last report (RULE-33 item 3,
    /// as [`REPORTS_PER_SECOND`] reads it). On the audio thread: it never allocates or waits.
    fn report_watched(&mut self, frames: usize) {
        self.since_report = self.since_report.saturating_add(frames);
        let due = usize::try_from(self.rate_hz.checked_div(REPORTS_PER_SECOND).unwrap_or(0)).unwrap_or(usize::MAX);
        if self.since_report < due {
            return;
        }
        self.since_report = 0;
        let Self { watches, channels, told, .. } = self;
        let Some(sender) = told else { return };
        // What each view's sounds cost, told as often as what is watched
        // (REQ-6626 item 1 b).
        for (&channel, held) in channels.iter_mut().filter(|(_, held)| held.spent_us != 0) {
            let microseconds = u32::try_from(core::mem::take(&mut held.spent_us)).unwrap_or(u32::MAX);
            let _ = sender.try_send(Told::Spent { channel, microseconds });
        }
        for (&channel, watch) in watches.iter() {
            let mut values = [0; MAX_WATCH_SLOTS];
            let count = match channels.get_mut(&channel) {
                Some(Channel { mixer, locals, .. }) => locals.metered(mixer, watch, &mut values),
                None => watch.len().min(MAX_WATCH_SLOTS),
            };
            let _ = sender.try_send(Told::Metered { channel, values, count });
        }
    }

    /// Renders the sum of every channel into `out`, at the output's rate,
    /// and limits it (REQ-6933): what comes out is the sum of
    /// [`Limiter::lookahead`] frames before, no sample of it above the
    /// limiter's ceiling. The channels are mixed at the pulled rate in
    /// whole blocks, as the resampler asks for them, and their sum is
    /// resampled after the mix (TODO-7796). It never allocates or frees. A
    /// channel with nothing playing or about to is silent and is not
    /// rendered: a mixer costs its work for every sample whether or not it
    /// sounds, so a few hundred tabs that once played a sound would
    /// otherwise take a whole processor core on the audio thread.
    fn render(&mut self, out: &mut [i32]) {
        let frames = u64::try_from(out.len()).unwrap_or(u64::MAX);
        let fills_us = frames.saturating_mul(MICROSECONDS_PER_SECOND).checked_div(u64::from(self.rate_hz)).unwrap_or(0);
        let mut sounding = false;
        for channel in self.channels.values_mut().filter(|channel| channel.busy()) {
            channel.buffer_us = 0;
            channel.locals.waited_us = 0;
            for device in channel.locals.strips.iter_mut().flat_map(|strip| strip.devices.iter_mut()) {
                device.waited_us = 0;
            }
            sounding = true;
        }
        let Self { resampler, channels, told, mixed, .. } = self;
        // Nothing plays or is about to, and the lock is held, so nothing
        // starts before the buffer is filled: its blocks are silence, and
        // the tabs are not walked for each (a few hundred silent tabs cost
        // four times as much walked for every block as for every buffer of
        // 512 frames: 117 milliseconds a second of audio against 30, debug
        // build, chunko under load, 6 December 2026).
        if sounding {
            // The number of the mix's sample each block begins with, for
            // the timed test's mark (RULE-66).
            #[cfg(feature = "timed-test")]
            let (mut first, note_at) = (resampler.next_block(), &mut self.note_at);
            resampler.fill(out, &mut |block| {
                mix_block(channels, told.as_ref(), *mixed, block);
                *mixed = mixed.saturating_add(u64::try_from(block.len()).unwrap_or(u64::MAX));
                #[cfg(feature = "timed-test")]
                {
                    for locals in channels.values_mut().map(|channel| &mut channel.locals) {
                        if let Some(index) = locals.note_in_block.take() {
                            let _ = note_at.get_or_insert(first.saturating_add(i64::try_from(index).unwrap_or(i64::MAX)));
                        }
                    }
                    first = first.saturating_add(i64::try_from(BLOCK_SAMPLES).unwrap_or(i64::MAX));
                }
            });
        } else {
            resampler.fill(out, &mut |block| {
                block.fill(0);
                *mixed = mixed.saturating_add(u64::try_from(block.len()).unwrap_or(u64::MAX));
            });
        }
        // RULE-66: a note's first sample is handed to the device once the
        // device's samples have played past it and the limiter has let it
        // out, its look-ahead later (here in the mix's samples, rounded up).
        #[cfg(feature = "timed-test")]
        {
            let lookahead = u64::try_from(self.limiter.lookahead()).unwrap_or(u64::MAX);
            let delay = lookahead.saturating_mul(u64::from(MIX_RATE_HZ)).div_ceil(u64::from(self.rate_hz.max(1)));
            let delay = i64::try_from(delay).unwrap_or(i64::MAX);
            if self.note_at.is_some_and(|at| self.resampler.played() > at.saturating_add(delay)) {
                self.note_at = None;
                self.note_handed = true;
            }
        }
        if sounding {
            self.budget(fills_us);
            self.backstop(fills_us);
        }
        // A view whose instrument process failed is stopped and told as
        // one that overran (DEC-7605), and its sounds end, so it is told
        // once; one view a buffer.
        let lost = self.channels.iter_mut().find(|(_, channel)| channel.locals.lost()).map(|(&number, channel)| {
            channel.locals.stop_all();
            number
        });
        if let Some(channel) = lost {
            self.tell_loop(Told::Overrun { channel });
        }
        self.limiter.process(out);
        self.report_watched(out.len());
        // A sound ends here, on the audio thread.
        self.note_activity();
    }

    /// The render budget (DEC-7888 items 1 and 4), after each device
    /// buffer: the thread's waits on local sounds against
    /// `LOCAL_RENDER_SHARE` of the buffer's time. Past it for
    /// [`DEGRADE_AFTER_BUFFERS`] running, the view whose waits are furthest
    /// over its fair share (the budget divided among the views waited on)
    /// steps down; after [`RESTORE_AFTER_US`] under it, every view stepped
    /// down returns to full. Only views held to their time take part
    /// (DEC-7681: never the page runner's). On the audio thread.
    fn budget(&mut self, fills_us: u64) {
        let budget_us = fills_us.saturating_mul(LOCAL_RENDER_SHARE_PERCENT) / PERCENT;
        let mut waited_us = 0_u64;
        let mut views = 0_u64;
        for channel in self.channels.values_mut().filter(|channel| channel.locals.any()) {
            // REQ-6626: a view's waits are its time too.
            channel.spent_us = channel.spent_us.saturating_add(channel.locals.waited_us);
            channel.buffer_us = channel.buffer_us.saturating_add(channel.locals.waited_us);
            if channel.locals.budgeted() {
                waited_us = waited_us.saturating_add(channel.locals.waited_us);
                views = views.saturating_add(1);
            }
        }
        if views == 0 {
            return;
        }
        if waited_us > budget_us {
            self.over_budget = self.over_budget.saturating_add(1);
            self.under_budget_us = 0;
        } else {
            self.over_budget = 0;
            self.under_budget_us = self.under_budget_us.saturating_add(fills_us);
        }
        if self.under_budget_us >= RESTORE_AFTER_US {
            self.under_budget_us = 0;
            let Self { channels, told, .. } = self;
            for (&channel, held) in channels.iter_mut().filter(|(_, held)| held.locals.step != 0) {
                held.locals.step = 0;
                held.locals.fewer_voices(None);
                for strip in &mut held.locals.strips {
                    strip.ahead = false;
                }
                let (voice, device) = held.locals.stepped;
                if let Some(sender) = told {
                    let _ = sender.try_send(Told::Degraded { channel, voice, device, what: Refusal::Restored });
                }
            }
        }
        if self.over_budget < DEGRADE_AFTER_BUFFERS {
            return;
        }
        self.over_budget = 0;
        let fair_us = budget_us.checked_div(views).unwrap_or(0);
        let furthest = self
            .channels
            .iter()
            .filter(|(_, held)| held.locals.budgeted() && held.locals.open() != 0)
            .max_by_key(|(_, held)| held.locals.waited_us.saturating_sub(fair_us))
            .map(|(&channel, _)| channel);
        let Some(channel) = furthest else { return };
        let Some(held) = self.channels.get_mut(&channel) else { return };
        let locals = &mut held.locals;
        let told = match locals.step {
            // (a) The most voices of its costliest device halved, through
            // the family's own "most voices" (gap M6): its instrument steals
            // voices as the hardware does.
            0 => locals.costliest().map(|(voice, device)| {
                locals.stepped = (voice, device);
                locals.fewer_voices(Some((voice, device)));
                (voice, device, Refusal::Voices)
            }),
            // (b) Its devices asked a step ahead, 2.67 milliseconds later
            // (REQ-6535 as DEC-7888 amends it).
            1 => {
                for strip in &mut locals.strips {
                    strip.ahead = true;
                }
                locals.costliest().map(|(voice, device)| (voice, device, Refusal::Ahead))
            }
            // (c) Its newest device stopped, its notes released.
            _ => locals.newest().map(|(voice, device)| {
                locals.stop_device(voice, device);
                (voice, device, Refusal::Stopped)
            }),
        };
        locals.step = locals.step.saturating_add(1);
        if let Some((voice, device, what)) = told {
            self.tell_loop(Told::Degraded { channel, voice, device, what });
        }
    }

    /// RULE-62's stop, behind the budget (DEC-7888 item 5, TODO-7757 step
    /// 3): when the thread took longer to render than the buffers last, for
    /// [`LOCAL_OVERRUN_BUFFERS`] running, and the device reported an
    /// underrun among them, the view with local sounds most over its share
    /// of the buffer has them stopped and is told. A loaded machine whose
    /// device never underran stops nothing. On the audio thread.
    fn backstop(&mut self, fills_us: u64) {
        let underruns = self.underruns.load(Ordering::Relaxed);
        let underran = underruns.wrapping_sub(self.underruns_seen);
        self.underruns_seen = underruns;
        let total_us = self.channels.values().fold(0_u64, |total, channel| total.saturating_add(channel.buffer_us));
        if total_us <= fills_us {
            self.overrun_run = 0;
            self.underruns_in_run = 0;
            return;
        }
        self.overrun_run = self.overrun_run.saturating_add(1);
        self.underruns_in_run = self.underruns_in_run.saturating_add(underran);
        if self.overrun_run < LOCAL_OVERRUN_BUFFERS || self.underruns_in_run == 0 {
            return;
        }
        self.overrun_run = 0;
        self.underruns_in_run = 0;
        let views = u64::try_from(self.channels.values().filter(|channel| channel.busy()).count()).unwrap_or(u64::MAX);
        let share_us = fills_us.checked_div(views).unwrap_or(0);
        let furthest = self
            .channels
            .iter()
            .filter(|(_, held)| held.locals.budgeted() && held.locals.open() != 0)
            .max_by_key(|(_, held)| held.buffer_us.saturating_sub(share_us))
            .map(|(&channel, _)| channel);
        let Some(channel) = furthest else { return };
        if let Some(held) = self.channels.get_mut(&channel) {
            held.locals.stop_all();
            for voice in 0..VOICES {
                held.mixer.stop(voice, neoteletext_audio::MIN_FADE_MS);
            }
        }
        self.tell_loop(Told::Overrun { channel });
    }
}

/// The view's devices rendered ahead of this block's pulls (`local.rs`):
/// the blocks asked a step ahead gathered, then every block the step needs
/// asked of every instrument process before any is waited for, then
/// gathered (DEC-7888 item 3). `now` is the mix's sample the block begins
/// at. On the audio thread.
fn render_locals(channels: &mut BTreeMap<u32, Channel>, now: u64) {
    for channel in channels.values_mut().filter(|channel| channel.busy() && channel.locals.any()) {
        channel.locals.gather_ahead();
    }
    for _ in 0..ROUNDS {
        let mut asked = false;
        for channel in channels.values_mut().filter(|channel| channel.busy()) {
            let Channel { locals, schedule, .. } = channel;
            asked |= locals.ask(schedule, now);
        }
        if !asked {
            break;
        }
        let asked_at = Instant::now();
        for channel in channels.values_mut().filter(|channel| channel.busy()) {
            channel.locals.gather(asked_at, now);
        }
    }
}

/// Applies an entry falling due in the mix at its sample: a start, stop
/// or gain of the channel, a device's begin starting the channel's voice
/// for its strip, and the end of a channel's last device stopping it.
fn apply_due(mixer: &mut Mixer, locals: &mut Locals, entry: &Entry) {
    let voice = usize::from(entry.voice);
    match entry.what {
        What::Start(start) => {
            mixer.start(voice, start);
            locals.voice_off(entry.voice);
        }
        What::Stop(fade_ms) => {
            mixer.stop(voice, fade_ms);
            locals.voice_off(entry.voice);
        }
        What::Gain { gain, fade_ms } => mixer.gain(voice, gain, fade_ms),
        What::Begin(instance) => locals.begin_voice(entry.voice, instance, mixer),
        What::End(fade_ms) => {
            if locals.strip_closed(entry.voice) {
                mixer.stop(voice, fade_ms);
                locals.voice_off(entry.voice);
            }
        }
        What::Midi(_) | What::Exclusive(_) | What::Spent => {}
    }
}

/// Renders one block of the mix, at the pulled rate, into `block`: the sum
/// of every channel that plays or is about to, not clamped (DEC-6950: the
/// limiter is to see every peak of the sum, a single channel's among
/// them). Each channel is timed (REQ-6626), and the cues whose samples
/// the block holds are told (RULE-109). On the audio thread: it never
/// allocates or waits, beyond a local sound's wait for its block.
fn mix_block(channels: &mut BTreeMap<u32, Channel>, told: Option<&SyncSender<Told>>, now: u64, block: &mut [i32]) {
    block.fill(0);
    render_locals(channels, now);
    let mut part = [0_i32; BLOCK_SAMPLES];
    let Some(part) = part.get_mut(..block.len()) else { return };
    let length = part.len();
    let unheard_after = usize::try_from(MIX_RATE_HZ.checked_div(UNHEARD_PER_SECOND).unwrap_or(0)).unwrap_or(usize::MAX);
    for (&number, channel) in channels.iter_mut().filter(|(_, channel)| channel.busy()) {
        let Channel { mixer, locals, schedule, heard, silent_frames, spent_us, buffer_us, .. } = channel;
        let started = Instant::now();
        // What falls due in this block takes effect at its own sample: the
        // block is mixed in pieces split there (script-api.md section
        // 3.5.3).
        let mut done = 0_usize;
        let end = now.saturating_add(u64::try_from(length).unwrap_or(u64::MAX));
        schedule.visit(end, MIX, |entry, _| {
            let at = usize::try_from(entry.due.saturating_sub(now)).unwrap_or(length).min(length);
            if at > done
                && let Some(piece) = part.get_mut(done..at)
            {
                mixer.render_pulling_unclamped(piece, locals);
                done = at;
            }
            apply_due(mixer, locals, entry);
            Visit::Done
        });
        if let Some(piece) = part.get_mut(done..) {
            mixer.render_pulling_unclamped(piece, locals);
        }
        for (sum, &sample) in block.iter_mut().zip(part.iter()) {
            *sum = sum.saturating_add(sample);
        }
        // The cues whose samples this block holds were heard (RULE-109):
        // told once the block is rendered, with the device buffer it is
        // rendered for. A cue in what the block leaves over for the next
        // buffer is told with this one, early by less than a block (2.67
        // milliseconds).
        if let Some(sender) = told {
            mixer.take_heard_cues(&mut |cue| {
                let voice = u8::try_from(cue.voice).unwrap_or(u8::MAX);
                let _ = sender.try_send(Told::Cue { channel: number, voice, number: cue.number });
            });
        }
        *spent_us = spent_us.saturating_add(u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX));
        // RULE-66: the instrument gave a note's first block that is not
        // silence, and the first sample of the view's mix that is not
        // silence from then on is taken as the note's (the mixer reads a
        // pulled voice ahead, so it may come in the next block).
        #[cfg(feature = "timed-test")]
        if locals.note_pulled
            && let Some(index) = part.iter().position(|&sample| sample != 0)
        {
            locals.note_pulled = false;
            locals.note_in_block = Some(index);
        }
        if locals.any() {
            if part.iter().any(|&sample| sample != 0) {
                *heard = true;
                *silent_frames = 0;
            } else {
                *silent_frames = silent_frames.saturating_add(part.len());
                *heard &= *silent_frames < unheard_after;
            }
        }
        // Every view is timed (REQ-6626); one with local sounds is held to
        // the time of the buffer its instruments fill (RULE-62).
        *buffer_us = buffer_us.saturating_add(u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX));
    }
}

/// Waits for the channels to go from silent to sounding or back, or for a
/// tab to start or stop showing it sounds, and tells
/// `changed` which channels sound, muted or not, each time that set
/// changes. Returns when the mixers are gone or `changed` says to stop.
pub fn watch(mixers: &Mutex<Mixers>, wakes: &Receiver<()>, mut changed: impl FnMut(BTreeSet<u32>) -> bool) {
    let mut last = (BTreeSet::new(), false);
    while wakes.recv().is_ok() {
        let now = {
            let mixers = mixers.lock().unwrap_or_else(PoisonError::into_inner);
            (mixers.sounding(), mixers.device_wanted())
        };
        // Told too when only the device is wanted or no longer is: a local
        // sound that plays nothing yet keeps it running (RULE-62).
        if now != last {
            last.clone_from(&now);
            if !changed(now.0) {
                return;
            }
        }
    }
}

/// The settings' sound and volume, for every channel (requirement 19.4).
pub fn set_sound(mixers: &Mutex<Mixers>, sound: bool, volume: u8) {
    let mut mixers = mixers.lock().unwrap_or_else(PoisonError::into_inner);
    mixers.sound = sound;
    mixers.volume = volume.min(MAX_VOLUME);
    let channels: Vec<u32> = mixers.channels.keys().copied().collect();
    for channel in channels {
        mixers.master(channel);
    }
}

/// Applies one voice operation of `channel` from the trusted core: its
/// buffer is allocated before the lock is taken, and what it leaves to
/// free is freed after the lock is let go (finding F-55). What of a local
/// sound it refused, for the view to be told (script-api.md section
/// 3.5.10): a start the instrument process did not make, on its audio
/// channel and device, or the first message a full schedule dropped since
/// it last took one.
pub fn apply(mixers: &Mutex<Mixers>, channel: u32, audio: Audio) -> Option<(u8, u16, Refusal)> {
    // A definition beyond the channel's share is refused before its
    // buffer is allocated: only this thread changes what a channel holds.
    if let Audio::Define { sound, samples, .. } = audio
        && !mixers.lock().unwrap_or_else(PoisonError::into_inner).has_room(channel, sound, usize::try_from(samples).unwrap_or(usize::MAX))
    {
        return None;
    }
    // A scheduled operation's room in the queue is grown here, outside the
    // lock, and only moved in under it.
    if scheduled(&audio) {
        let wants = mixers.lock().unwrap_or_else(PoisonError::into_inner).channels.get(&channel).and_then(|held| held.schedule.wants_room());
        if let Some(room) = wants {
            let room = VecDeque::with_capacity(room);
            let old = mixers.lock().unwrap_or_else(PoisonError::into_inner).channels.get_mut(&channel).map(|held| held.schedule.give_room(room));
            drop(old);
        }
    }
    let mut refused = None;
    let operation = match audio {
        // A device's instrument is made and given its setup in the
        // instrument process before the lock is taken for it, with the
        // banks given for it, which only this thread writes.
        Audio::Local { channel: voice, device, at, start } => {
            let (banks, link) = {
                let mut locked = mixers.lock().unwrap_or_else(PoisonError::into_inner);
                (locked.take_banks(channel, voice), locked.links.get(&channel).cloned())
            };
            let made = link.and_then(|link| Device::new(device, &link, &start, banks));
            if made.is_none() {
                refused = Some((voice, device, Refusal::Start));
            }
            Operation::Local { voice, at, start, ring: vec![0; Mixer::pulled_ring()], made }
        }
        // A script's system exclusive message (RULE-63's
        // `LocalSystemExclusive`) is scheduled as any message is, its bytes
        // boxed here, and placed in its device's block at its sample.
        Audio::LocalSystemExclusive { channel: voice, device, at, bytes } => Operation::Exclusive { voice, device, at, bytes: bytes.into_boxed_slice() },
        other => Operation::prepare(other),
    };
    let mut locked = mixers.lock().unwrap_or_else(PoisonError::into_inner);
    let Leftover { mixer, buffer, devices, refused: queue } = locked.apply(channel, operation);
    drop(locked);
    drop(mixer);
    drop(buffer);
    drop(devices);
    refused.or(queue)
}

/// Whether an operation waits in the view's schedule.
const fn scheduled(audio: &Audio) -> bool {
    matches!(
        audio,
        Audio::Start { .. }
            | Audio::Stop { .. }
            | Audio::Gain { .. }
            | Audio::Local { .. }
            | Audio::LocalMidi { .. }
            | Audio::LocalSystemExclusive { .. }
            | Audio::LocalEnd { .. }
    )
}

/// A voice operation from the trusted core with the buffer it gives the
/// mixer, allocated before the lock is taken.
enum Operation {
    /// [`Audio::Define`], with its silent samples.
    Define { sound: Sound, rate_hz: u32, samples: Vec<i16> },
    /// [`Audio::Stream`], with its ring.
    Stream { channel: u8, sound: Sound, rate_hz: u32, ring: Vec<i16> },
    /// [`Audio::Local`], with a pulled sound's ring and its device, made
    /// and set up; none for a family this build has no instrument of.
    Local { voice: u8, at: u16, start: protocol::audio::LocalStart, ring: Vec<i16>, made: Option<Box<Device>> },
    /// [`Audio::LocalSystemExclusive`], its bytes boxed.
    Exclusive { voice: u8, device: u16, at: u16, bytes: Box<[u8]> },
    /// Every other operation, which needs no buffer.
    Other(Audio),
}

impl Operation {
    /// Allocates the buffer `audio` needs: a definition's length is
    /// bounded by the protocol (`MAX_SOUND_SAMPLES`), and a ring is the
    /// length the mixer takes.
    fn prepare(audio: Audio) -> Self {
        match audio {
            Audio::Define { sound, rate_hz, samples } => Self::Define { sound, rate_hz, samples: vec![0; usize::try_from(samples).unwrap_or(0)] },
            Audio::Stream { channel, sound, rate_hz } => Self::Stream { channel, sound, rate_hz, ring: vec![0; Mixer::stream_ring(rate_hz)] },
            other => Self::Other(other),
        }
    }
}

/// What an operation leaves to be freed once the lock is let go.
#[derive(Default)]
struct Leftover {
    /// A channel's mixer, with every sound it held.
    mixer: Option<Channel>,
    /// A ring the mixer refused or did not need, or a buffer for a name
    /// beyond the channel's bound.
    buffer: Option<Vec<i16>>,
    /// Devices finished, or one that could not be started.
    devices: Vec<Box<Device>>,
    /// A message a full schedule dropped, on its audio channel and device.
    refused: Option<(u8, u16, Refusal)>,
}

impl Mixers {
    /// The samples every channel but `channel` holds, each settled first.
    fn held_by_others(&mut self, channel: u32) -> usize {
        self.channels.iter_mut().filter(|(number, _)| **number != channel).fold(0_usize, |sum, (_, other)| {
            other.settle();
            sum.saturating_add(other.held.samples())
        })
    }

    /// Whether `channel` has room for a definition of `sound` of `samples`.
    fn has_room(&mut self, channel: u32, sound: Sound, samples: usize) -> bool {
        let others = self.held_by_others(channel);
        match self.channels.get_mut(&channel) {
            Some(held) => {
                held.settle();
                let replaced = held.names.get(Name::Stored(sound)).map_or(0, |key| held.held.of(key));
                held.held.has_room(samples, replaced, others)
            }
            None => Held::default().has_room(samples, 0, others),
        }
    }

    /// The banks given for the local sound about to start on audio channel
    /// `voice` of `channel`, taken: it allocates nothing.
    fn take_banks(&mut self, channel: u32, voice: u8) -> Vec<Vec<u8>> {
        self.channels.get_mut(&channel).and_then(|held| held.locals.pending_banks.get_mut(usize::from(voice))).map(core::mem::take).unwrap_or_default()
    }

    /// Applies one voice operation of `channel`, with the lock held. Only
    /// a definition or a live sound makes the channel's mixer (finding
    /// F-55): any other operation on a channel without one does nothing,
    /// so the trusted core's stream cannot grow the mixers, which the
    /// audio thread walks for every buffer, with channels that never
    /// sound.
    #[must_use]
    fn apply(&mut self, channel: u32, operation: Operation) -> Leftover {
        match operation {
            // The channel is gone. Its mixer, with every sound it held, is
            // freed once the audio thread can have the lock again.
            Operation::Other(Audio::Reset) => {
                let mixer = self.channels.remove(&channel);
                self.links.remove(&channel);
                self.muted.remove(&channel);
                self.watches.remove(&channel);
                self.anchors.remove(&channel);
                self.note_activity();
                return Leftover { mixer, ..Leftover::default() };
            }
            // A step's timed operations follow (gap M2): placed after the
            // mix's next sample.
            Operation::Other(Audio::Anchor) => {
                self.anchors.insert(channel, self.mixed);
                return Leftover::default();
            }
            // Kept apart from the mixer, so a mute given before the
            // channel's first sound holds when its mixer is made.
            Operation::Other(Audio::Mute(muted)) => {
                if muted {
                    self.muted.insert(channel);
                } else {
                    self.muted.remove(&channel);
                }
                self.master(channel);
                return Leftover::default();
            }
            // The view's watch list, replacing the one before (RULE-33
            // item 2): kept apart from the mixer, as a mute is.
            Operation::Other(Audio::Watch(slots)) => {
                if slots.is_empty() {
                    self.watches.remove(&channel);
                } else {
                    self.watches.insert(channel, slots);
                }
                // A tick of frames from now, the new list's first report.
                self.since_report = 0;
                self.meter(channel);
                return Leftover::default();
            }
            Operation::Define { .. } | Operation::Stream { .. } | Operation::Local { .. } | Operation::Other(Audio::LocalBank { .. }) => {
                if let std::collections::btree_map::Entry::Vacant(vacant) = self.channels.entry(channel) {
                    // A new mixer holds no sound yet, so it allocates nothing.
                    vacant.insert(Channel::new());
                    self.master(channel);
                    self.meter(channel);
                }
            }
            Operation::Exclusive { .. } | Operation::Other(_) => {}
        }
        let others = self.held_by_others(channel);
        let now = self.mixed;
        let anchor = self.anchors.get(&channel).copied();
        let leftover = match self.channels.get_mut(&channel) {
            Some(held) => held.apply(operation, others, Clock { anchor, now }),
            None => Leftover { buffer: operation.into_buffer(), ..Leftover::default() },
        };
        // A sound starts here, on the reader's thread, while the device
        // may be stopped.
        self.note_activity();
        leftover
    }
}

/// Where a view's timed operations are placed: its anchor and the mix's
/// next sample.
#[derive(Clone, Copy)]
struct Clock {
    anchor: Option<u64>,
    now: u64,
}

impl Clock {
    /// The sample of the mix an operation with offset `at` takes effect at.
    fn due(self, at: u16) -> u64 {
        schedule::due(self.anchor, at, self.now)
    }
}

impl Operation {
    /// The buffer an operation on no channel leaves to be freed.
    fn into_buffer(self) -> Option<Vec<i16>> {
        match self {
            Self::Define { samples, .. } => Some(samples),
            Self::Stream { ring, .. } | Self::Local { ring, .. } => Some(ring),
            Self::Exclusive { .. } | Self::Other(_) => None,
        }
    }
}

impl Channel {
    /// Applies one voice operation to this channel's mixer, and frees what
    /// the audio thread has finished with.
    #[must_use]
    fn apply(&mut self, operation: Operation, others: usize, clock: Clock) -> Leftover {
        self.settle();
        let mut leftover = self.apply_settled(operation, others, clock);
        self.settle();
        self.schedule.reclaim();
        self.locals.sweep(&mut leftover.devices);
        leftover
    }

    /// Schedules `entry`: the refusal to tell the view of, once for each
    /// time the schedule fills (script-api.md section 3.5.10, `"queue"`).
    fn schedule(&mut self, entry: Entry, exclusive: Option<Box<[u8]>>) -> Option<(u8, u16, Refusal)> {
        let (voice, device) = (entry.voice, entry.device);
        match self.schedule.insert(entry, exclusive) {
            Ok(()) => None,
            Err(first) => first.then_some((voice, device, Refusal::Queue)),
        }
    }

    /// A channel's start, stop or gain: applied as it arrives where it is
    /// due at the next sample mixed and nothing of its audio channel waits
    /// before it, so that a rule's or the server's takes effect as before
    /// (a stream's start never waits for the device to open, which would
    /// skip what it buffered meanwhile); otherwise scheduled. A stop drops
    /// what the channel's devices scheduled after it.
    fn channel_operation(&mut self, entry: Entry, clock: Clock) -> Option<(u8, u16, Refusal)> {
        let voice = entry.voice;
        let stop = matches!(entry.what, What::Stop(_));
        if entry.due <= clock.now && !self.schedule.holds_for(voice, entry.due) {
            let Self { mixer, locals, schedule, .. } = self;
            locals.settle_now(voice, entry.what);
            apply_due(mixer, locals, &entry);
            if stop {
                // Everything of the channel waiting is due after it.
                schedule.remove(|waiting| waiting.voice == voice && (waiting.what.is_message() || matches!(waiting.what, What::Begin(_) | What::End(_))));
            }
            return None;
        }
        let refused = self.schedule(entry, None);
        if stop && refused.is_none() {
            self.drop_after_last(voice, None);
        }
        refused
    }

    /// Drops what `voice`'s devices (or device `device` alone) have
    /// scheduled after the entry just scheduled: a stop or an end, so that
    /// nothing sounds after it (script-api.md section 3.5.3). A device whose
    /// begin is dropped never begins.
    fn drop_after_last(&mut self, voice: u8, device: Option<u16>) {
        let Some(key) = self.schedule.last_key() else { return };
        let Self { schedule, locals, .. } = self;
        schedule.remove(|entry| {
            let ours = entry.voice == voice && device.is_none_or(|device| device == entry.device);
            let dropped =
                ours && Schedule::after(entry, key) && (entry.what.is_message() || (device.is_none() && matches!(entry.what, What::Begin(_) | What::End(_))));
            if dropped && let What::Begin(instance) = entry.what {
                locals.forget_instance(voice, instance);
            }
            dropped
        });
    }

    /// With no voice playing, the mixer frees every buffer it let go of
    /// the next time it is given or told to forget one, before it keeps
    /// another: none is counted any more.
    fn settle(&mut self) {
        if !self.mixer.active() && !self.schedule.starting() {
            self.held.settled();
        }
    }

    /// [`Channel::apply`], what the channel holds counted, while the other
    /// channels hold `others`.
    #[must_use]
    fn apply_settled(&mut self, operation: Operation, others: usize, clock: Clock) -> Leftover {
        let operation = match self.apply_scheduled(operation, others, clock) {
            Ok(leftover) => return leftover,
            Err(operation) => operation,
        };
        let Self { mixer, names, locals, held, .. } = self;
        let mut leftover = Leftover::default();
        match operation {
            // Beyond what the helper may hold, refused (REQ-5524, TODO-7650
            // B5).
            Operation::Define { sound, samples, .. } if !held.has_room(samples.len(), names.get(Name::Stored(sound)).map_or(0, |key| held.of(key)), others) => {
                leftover.buffer = Some(samples);
            }
            Operation::Define { sound, rate_hz, samples } => match names.keep(Name::Stored(sound)) {
                Some(key) => {
                    held.given(key, samples.len());
                    mixer.define_with(key, rate_hz, samples);
                }
                None => leftover.buffer = Some(samples),
            },
            // A stream under a name still held replaces it (the engine's
            // INT-37): the old one's voice plays out what it holds.
            Operation::Stream { ring, .. } if !held.has_room(ring.len(), 0, others) => leftover.buffer = Some(ring),
            Operation::Stream { channel: voice, sound, rate_hz, ring } => match names.renew(Name::Stream(voice, sound)) {
                Some((key, old)) => {
                    if let Some(old) = old {
                        mixer.forget(old);
                        held.let_go(old);
                    }
                    let samples = ring.len();
                    match mixer.stream_with(key, rate_hz, ring) {
                        Ok(()) => held.given(key, samples),
                        Err(ring) => {
                            names.release(Name::Stream(voice, sound));
                            leftover.buffer = Some(ring);
                        }
                    }
                }
                None => leftover.buffer = Some(ring),
            },
            Operation::Local { .. } | Operation::Exclusive { .. } => {}
            Operation::Other(audio) => match audio {
                // One bank of the local sound about to start on an audio
                // channel: the banks of a start come in index order.
                Audio::LocalBank { channel: voice, index, image, .. } => {
                    if let Some(banks) = locals.pending_banks.get_mut(usize::from(voice)) {
                        banks.truncate(usize::from(index));
                        banks.push(image);
                    }
                }
                Audio::Samples { sound, first, pcm } => {
                    if let Some(key) = names.get(Name::Stored(sound)) {
                        mixer.samples(key, usize::try_from(first).unwrap_or(usize::MAX), &pcm);
                    }
                }
                // The sound and every stream of it end; what plays them
                // plays out what it holds.
                Audio::Forget(sound) => {
                    for key in names.release_sound(sound) {
                        mixer.forget(key);
                        held.let_go(key);
                    }
                }
                // A live sound forgotten plays what it holds, then ends,
                // and the sound queued after it on the voice starts.
                Audio::EndStream { channel: voice, sound } => {
                    if let Some(key) = names.release(Name::Stream(voice, sound)) {
                        mixer.forget(key);
                        held.let_go(key);
                    }
                }
                // A cue mark of the sound streaming on an audio channel
                // (RULE-109): a mark past the mixer's bound is dropped and
                // counted by the mixer.
                Audio::Cue { channel: voice, sound, position, number } => {
                    if let Some(key) = names.get(Name::Stream(voice, sound)) {
                        let _ = mixer.stream_cue(key, position, number);
                    }
                }
                Audio::StreamSamples { channel: voice, sound, pcm } => {
                    if let Some(key) = names.get(Name::Stream(voice, sound)) {
                        mixer.stream_samples(key, &pcm);
                    }
                }
                // Prepared with their buffers, scheduled, or applied above.
                Audio::Define { .. }
                | Audio::Stream { .. }
                | Audio::Mute(_)
                | Audio::Reset
                | Audio::Local { .. }
                | Audio::LocalSystemExclusive { .. }
                | Audio::LocalMidi { .. }
                | Audio::LocalEnd { .. }
                | Audio::LocalClear { .. }
                | Audio::Anchor
                | Audio::Start { .. }
                | Audio::Stop { .. }
                | Audio::Gain { .. }
                | Audio::Watch(_) => {}
            },
        }
        leftover
    }

    /// [`Channel::apply_settled`]'s part for what is scheduled: a device's
    /// start and messages, and a channel's start, stop and gain, each
    /// placed at its time (script-api.md section 3.5.3). The operation
    /// back when it is none of those.
    fn apply_scheduled(&mut self, operation: Operation, others: usize, clock: Clock) -> Result<Leftover, Operation> {
        let mut leftover = Leftover::default();
        match operation {
            Operation::Local { voice, at, start, ring, made } => return Ok(self.start_local(voice, at, &start, ring, made, others, clock)),
            Operation::Exclusive { voice, device, at, bytes } => {
                // A placeholder slot: the schedule numbers it.
                let entry = Entry::new(clock.due(at), voice, device, What::Exclusive(0));
                leftover.refused = self.schedule(entry, Some(bytes));
                return Ok(leftover);
            }
            Operation::Other(Audio::Start { channel: voice, sound, gain, fade_ms, looped, duck_percent, after_current, at }) => {
                if let Some(key) = self.names.started(voice, sound) {
                    self.held.started(key);
                    let start = Start { key, gain, fade_ms, looped, duck_percent, after_current };
                    leftover.refused = self.channel_operation(Entry::new(clock.due(at), voice, 0, What::Start(start)), clock);
                }
                return Ok(leftover);
            }
            // A stop releases every device of the channel (RULE-60) and
            // drops what they scheduled after it.
            Operation::Other(Audio::Stop { channel: voice, fade_ms, at }) => {
                leftover.refused = self.channel_operation(Entry::new(clock.due(at), voice, 0, What::Stop(fade_ms)), clock);
                return Ok(leftover);
            }
            Operation::Other(Audio::Gain { channel: voice, gain, fade_ms, at }) => {
                leftover.refused = self.channel_operation(Entry::new(clock.due(at), voice, 0, What::Gain { gain, fade_ms }), clock);
                return Ok(leftover);
            }
            // A rule's or a script's channel voice message (RULE-21,
            // script-api.md section 10.2), for its device's block.
            Operation::Other(Audio::LocalMidi { channel: voice, device, at, status, data1, data2 }) => {
                leftover.refused = self.schedule(Entry::new(clock.due(at), voice, device, What::Midi([status, data1, data2])), None);
                return Ok(leftover);
            }
            // One device ends; the channel's other devices play on.
            Operation::Other(Audio::LocalEnd { channel: voice, device, fade_ms, at }) => {
                leftover.refused = self.schedule(Entry::new(clock.due(at), voice, device, What::End(fade_ms)), None);
                if leftover.refused.is_none() {
                    self.drop_after_last(voice, Some(device));
                }
                return Ok(leftover);
            }
            // A device's messages not yet due are dropped, at once
            // (operation 25).
            Operation::Other(Audio::LocalClear { channel: voice, device }) => {
                self.schedule.remove(|entry| entry.voice == voice && entry.device == device && entry.what.is_message());
            }
            other => return Err(other),
        }
        Ok(leftover)
    }

    /// A device starts (RULE-60, script-api.md section 3.5.2), its begin
    /// scheduled at its time. A device joining others open on its audio
    /// channel sounds through their pulled sound; one starting the channel
    /// afresh gets a pulled sound of its own, which its begin starts on the
    /// channel's voice, replacing what played there.
    #[allow(clippy::too_many_arguments, reason = "the operation's fields, its prepared buffers and the channel's bound and clock, taken apart under the lock")]
    #[must_use]
    fn start_local(
        &mut self,
        voice: u8,
        at: u16,
        start: &protocol::audio::LocalStart,
        ring: Vec<i16>,
        made: Option<Box<Device>>,
        others: usize,
        clock: Clock,
    ) -> Leftover {
        let mut leftover = Leftover::default();
        let Some(mut device) = made else {
            leftover.buffer = Some(ring);
            return leftover;
        };
        let key = if let Some(key) = self.locals.joins(voice) {
            leftover.buffer = Some(ring);
            key
        } else {
            let Self { mixer, names, held, .. } = self;
            if !held.has_room(ring.len(), 0, others) {
                leftover.buffer = Some(ring);
                leftover.devices.push(device);
                return leftover;
            }
            let Some((key, old)) = names.renew(Name::Stream(voice, start.sound)) else {
                leftover.buffer = Some(ring);
                leftover.devices.push(device);
                return leftover;
            };
            if let Some(old) = old {
                mixer.forget(old);
                held.let_go(old);
            }
            let samples = ring.len();
            match mixer.pulled_with(key, ring) {
                Ok(()) => {
                    held.given(key, samples);
                    held.started(key);
                    key
                }
                Err(ring) => {
                    names.release(Name::Stream(voice, start.sound));
                    leftover.buffer = Some(ring);
                    leftover.devices.push(device);
                    return leftover;
                }
            }
        };
        self.locals.number(&mut device);
        let id = device.id;
        match self.locals.hold(voice, device, key) {
            Ok(instance) => {
                leftover.refused = self.schedule(Entry::new(clock.due(at), voice, id, What::Begin(instance)), None);
                if leftover.refused.is_some() {
                    self.locals.forget_instance(voice, instance);
                }
            }
            Err(device) => leftover.devices.push(device),
        }
        leftover
    }
}
