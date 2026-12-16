//! The decoder's voice sink: the audio receiver's operations become
//! messages for the trusted core. It also keeps what a page's rule table
//! reads of each audio channel (neoteletext-common's `docs/page-rules.md`
//! RULE-27, RULE-30): what plays there, and for a local sound the
//! family's tracker, fed with the sound's setup and then with every `midi`
//! action, so that no question is ever put to the sound helper.
//!
//! A channel reads as playing only while its sound is played to the viewer
//! (RULE-27, "while any sound plays on the channel in this view";
//! DEC-7143): not while the trusted core says the view's sound is unheard
//! (no sound helper, which is so on a machine with no output device; the
//! setting Sound off or its volume at 0; the tab muted), and not after a
//! stored sound of samples that does not repeat has played its length.
//! The sound helper does not say when a voice ends, so that end is timed
//! here from the sound's length, on the clock the decoder's ticks carry.
//!
//! Beside the channel's own local sound (device 0), a channel holds the
//! devices a page's script started on it (script-api.md section 3.5.2,
//! DEC-7904 item 6), each by its local id with its own tracker. A message
//! sent with a time offset (section 3.5.3, `at`) is given to its tracker
//! when the decoder's clock reaches the message's time, so that a tracked
//! value reads what the device has at that moment (section 3.5.8).

use std::collections::BTreeMap;

use neoteletext_audio::port::{LocalStart, SoundFormat, SoundId, Start, VoiceSink};
use neoteletext_audio::{CHANNELS, MOST_BANKS};
use neoteletext_audio_instruments::midi::Banks;
use neoteletext_audio_instruments::midi::status::SYSTEM_EXCLUSIVE;
use neoteletext_audio_instruments::watch::{self, Watched};
use neoteletext_audio_mix::meter_level;
use neoteletext_audio_mix::stretch::{STRETCH_RATE_LEAST, STRETCH_RATE_MOST, STRETCH_RATE_UNIT, Stretch};
use protocol::audio::{AT_UNITS_PER_MS, Audio, MAX_MESSAGE_SAMPLES, MAX_SOUND_SAMPLES, MIDI_KIND_MASK, MOST_SCHEDULED_BYTES, Sound, hold_bank};
use protocol::script::sound::{BLOCK_MILLISECONDS, MAX_STREAM_RATE, MIN_STREAM_RATE, SCRIPT_STREAM_HANDLE, STREAM_PEAK_SPANS, STREAM_RATE_UNIT};

/// Milliseconds in a second.
const MILLISECONDS_PER_SECOND: u64 = 1_000;
/// The channel's own local sound among its devices (`Audio::Local`'s
/// device 0): a rule's, or a sound file's played by a rule or a script.
pub(crate) const OWN_DEVICE: u16 = 0;
/// The note messages, which at one time take effect after the settings
/// (section 3.5.3 ordering rule 2): note off, note on and key pressure
/// (MIDI 1.0's status kinds 0x8n, 0x9n and 0xAn).
const NOTE_KINDS: [u8; 3] = [0x80, 0x90, 0xA0];

/// A device a script started on a channel, beside its own local sound.
#[derive(Debug)]
struct Device {
    /// The script's local id, which the sound helper keys it by.
    id: u16,
    /// Its family and variant.
    family: u8,
    variant: u8,
    /// Its tracker (RULE-30), fed its setup and every message given it.
    tracker: Box<Watched>,
    /// The bank its programs choose among: synth7's 32-voice dump a script
    /// sent it (`synth7.bank`, gap M7), as the instrument process holds it.
    banks: Vec<Vec<u8>>,
}

/// What a message given a tracker later is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pending {
    /// A channel voice message.
    Channel { status: u8, data1: u8, data2: u8 },
    /// A system exclusive message, the bytes after its `0xF0`.
    Exclusive(Vec<u8>),
    /// The device ends.
    End,
}

impl Pending {
    /// Whether it is a note, which at one time comes after the settings.
    fn is_note(&self) -> bool {
        matches!(self, Self::Channel { status, .. } if NOTE_KINDS.contains(&(status & MIDI_KIND_MASK)))
    }

    /// The bytes it holds, as charged against `MOST_SCHEDULED_BYTES`.
    fn bytes(&self) -> usize {
        let heap = if let Self::Exclusive(bytes) = self { bytes.len() } else { 0 };
        size_of::<Scheduled>().saturating_add(heap)
    }
}

/// A message to a device whose time has not come.
#[derive(Debug)]
struct Scheduled {
    /// When, in tenths of a millisecond on the clock of [`Heard::at`].
    due: u64,
    channel: u8,
    device: u16,
    what: Pending,
}

/// What plays on one audio channel, as the sink was last told.
#[derive(Debug, Default)]
pub(crate) struct ChannelSound {
    /// A sound was started and neither stopped nor ended since.
    playing: bool,
    /// When the sound ends by itself, on the clock of [`Heard::at`]: of a
    /// stored sound of samples that does not repeat. None of a sound that
    /// repeats, a stream, whose end the receiver tells, and a local sound.
    ends_at_ms: Option<u64>,
    /// The sound playing, while one is.
    sound: Option<SoundId>,
    /// The channel's gain as last commanded, 0 to 100.
    gain: u8,
    /// The bank images given for the local sound about to start, by index.
    banks: Vec<Vec<u8>>,
    /// The local sound's family, variant and tracker (RULE-30), while a
    /// local sound plays here.
    local: Option<(u8, u8, Box<Watched>)>,
    /// The devices a script started here, in the order started.
    devices: Vec<Device>,
}

impl ChannelSound {
    /// The tracker and banks of `device`, 0 the channel's own.
    fn tracker(&mut self, device: u16) -> Option<(&mut Watched, &[Vec<u8>])> {
        if device == OWN_DEVICE {
            let (_, _, tracker) = self.local.as_mut()?;
            return Some((tracker, &self.banks));
        }
        let found = self.devices.iter_mut().find(|held| held.id == device)?;
        Some((&mut found.tracker, &found.banks))
    }

    /// A channel on which nothing plays, its gain standing.
    fn silent(gain: u8) -> Self {
        Self { gain, ..Self::default() }
    }
}

/// A start of a stored sound the sink refused for its length: the
/// channel it was to play on and the sound.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct RefusedStart {
    pub(crate) channel: u8,
    pub(crate) sound: SoundId,
}

/// The most refused starts held between two takes: one for each script
/// sound report a step carries, as for the plays that started nothing.
const MOST_REFUSED_STARTS: usize = protocol::script::MAX_SOUND_REPORTS;

// The script API's playback rate is the engine's time stretcher's, in the
// same hundredths (script-api.md section 10.6; DEC-8300 item 5).
const _: () = assert!(MIN_STREAM_RATE == STRETCH_RATE_LEAST && MAX_STREAM_RATE == STRETCH_RATE_MOST && STREAM_RATE_UNIT == STRETCH_RATE_UNIT);

/// The samples one call of the stretcher writes at most: a block of the
/// stream at the slowest rate, twice its 960 samples, with room to spare.
const STRETCH_PIECE: usize = 2_048;

/// The peaks of the script's stream as the receiver decodes it, before
/// any stretching (section 3.5.9's `peaks`; DEC-8300 item 7, DEC-8301
/// item 4): each span's largest magnitude, on RULE-32's scale.
#[derive(Debug, Default)]
struct Peaks {
    /// The samples a span covers at the stream's rate; 0 before the
    /// stream's first generation says where it begins.
    span_samples: usize,
    /// The span the next sample falls in, and how many of its samples
    /// have been heard.
    span: u32,
    heard: usize,
    /// The largest magnitude of the span so far.
    peak: u16,
    /// Spans whole, by index, waiting for the feeder's next report: at
    /// most [`STREAM_PEAK_SPANS`].
    whole: Vec<(u32, u8)>,
}

impl Peaks {
    /// Hears `pcm`, the next samples decoded.
    fn hear(&mut self, pcm: &[i16]) {
        if self.span_samples == 0 {
            return;
        }
        for sample in pcm {
            self.peak = self.peak.max(sample.unsigned_abs());
            self.heard = self.heard.saturating_add(1);
            if self.heard >= self.span_samples {
                self.close();
            }
        }
    }

    /// Ends the span heard so far, if any of it was.
    fn close(&mut self) {
        let room = usize::try_from(STREAM_PEAK_SPANS).unwrap_or(usize::MAX);
        if self.heard > 0 && self.span < STREAM_PEAK_SPANS && self.whole.len() < room {
            self.whole.push((self.span, meter_level(self.peak)));
        }
        self.span = self.span.saturating_add(1);
        self.heard = 0;
        self.peak = 0;
    }
}

/// What a page's rules read of the four audio channels.
#[derive(Debug)]
pub(crate) struct Heard {
    channels: [ChannelSound; CHANNELS as usize],
    /// Whether the view's sound reaches the viewer, as the trusted core
    /// last said (`ToDecoder::SoundHeard`).
    audible: bool,
    /// The time of the decoder's newest tick, in milliseconds.
    now_ms: u64,
    /// The length in milliseconds of each stored sound of samples the sink
    /// holds, by handle with its generation: one for each of the 256
    /// handles at most.
    lengths_ms: BTreeMap<u8, (u16, u64)>,
    /// The stored sounds refused because the browser does not play one so
    /// long ([`MAX_SOUND_SAMPLES`]), by handle with its generation: their
    /// samples and starts are not sent either, and the receiver, which
    /// holds sounds of up to `MOST_EVENT_SOUND_BLOCKS` blocks, is not told.
    refused: BTreeMap<u8, u16>,
    /// The starts of [`Self::refused`] sounds since they were last taken,
    /// at most [`MOST_REFUSED_STARTS`], each once: a start refused is told,
    /// never left silent (DEC-7924).
    refused_starts: Vec<RefusedStart>,
    /// Messages to the devices whose time has not come, in the order they
    /// take effect: by time, then settings before notes, then as sent
    /// (section 3.5.3).
    scheduled: Vec<Scheduled>,
    /// The bytes [`Self::scheduled`] holds, at most
    /// `MOST_SCHEDULED_BYTES` (section 10.6).
    scheduled_bytes: usize,
    /// The script's stream's playback rate, in hundredths (section 3.5.9;
    /// DEC-8300 item 5).
    stream_rate: u16,
    /// The time stretcher of the script's stream's live sound, made at each
    /// of its generations: the samples the receiver decodes pass through it
    /// before they go to the sound helper (DEC-8301 item 1.4).
    stretch: Option<Stretch>,
    /// The script's stream's peaks as decoded.
    peaks: Peaks,
    /// Where the script's stream's generation begins, in blocks of the
    /// file, and the blocks a span of its peaks covers: told before the
    /// generation's first block is given.
    peaks_from: (u32, u32),
}

impl Default for Heard {
    /// Nothing plays, and what will is heard until the trusted core says
    /// otherwise.
    fn default() -> Self {
        Self {
            channels: Default::default(),
            audible: true,
            now_ms: 0,
            lengths_ms: BTreeMap::new(),
            refused: BTreeMap::new(),
            refused_starts: Vec::new(),
            scheduled: Vec::new(),
            scheduled_bytes: 0,
            stream_rate: STREAM_RATE_UNIT,
            stretch: None,
            peaks: Peaks::default(),
            peaks_from: (0, 0),
        }
    }
}

/// What `stretch` makes of `pcm`, all of it taken: at
/// [`STREAM_RATE_UNIT`] the samples as they are, else about `pcm`'s
/// length times the unit over the rate, less what it holds for its next
/// frame.
fn stretched(stretch: &mut Stretch, pcm: &[i16]) -> Vec<i16> {
    let mut out = Vec::with_capacity(pcm.len().saturating_mul(2));
    let mut piece = [0_i16; STRETCH_PIECE];
    let mut rest = pcm;
    loop {
        let (taken, written) = stretch.process(rest, &mut piece);
        out.extend_from_slice(piece.get(..written).unwrap_or_default());
        rest = rest.get(taken..).unwrap_or_default();
        // A piece not filled: it wants input that is not there.
        if written < STRETCH_PIECE {
            return out;
        }
    }
}

impl Heard {
    /// The script's stream plays at `rate` hundredths from the samples
    /// decoded next (DEC-8300 item 5).
    pub(crate) fn set_stream_rate(&mut self, rate: u16) {
        self.stream_rate = rate.clamp(MIN_STREAM_RATE, MAX_STREAM_RATE);
        if let Some(stretch) = self.stretch.as_mut() {
            stretch.set_rate(self.stream_rate);
        }
    }

    /// The script's stream's next generation begins at block `first` of
    /// the file, and a span of its peaks covers `span_blocks` blocks.
    pub(crate) fn stream_peaks_from(&mut self, first: u32, span_blocks: u32) {
        self.peaks_from = (first, span_blocks);
    }

    /// The script's stream's spans heard whole since last taken, by index,
    /// in the order decoded.
    pub(crate) fn take_stream_peaks(&mut self) -> Vec<(u32, u8)> {
        core::mem::take(&mut self.peaks.whole)
    }

    fn channel(&mut self, channel: u8) -> Option<&mut ChannelSound> {
        self.channels.get_mut(usize::from(channel))
    }

    /// Whether `id` is a stored sound refused for its length.
    fn is_refused(&self, id: SoundId) -> bool {
        self.refused.get(&id.handle) == Some(&id.generation)
    }

    /// A start of the refused sound `id` on `channel`, kept to be told.
    fn refused_start(&mut self, channel: u8, id: SoundId) {
        let start = RefusedStart { channel, sound: id };
        if !self.refused_starts.contains(&start) && self.refused_starts.len() < MOST_REFUSED_STARTS {
            self.refused_starts.push(start);
        }
    }

    /// The starts of sounds refused for their length since the last take.
    pub(crate) fn take_refused_starts(&mut self) -> Vec<RefusedStart> {
        core::mem::take(&mut self.refused_starts)
    }

    /// Takes the starts refused on `channel` alone, which its caller
    /// tells itself; whether there were any.
    pub(crate) fn take_refused_starts_on(&mut self, channel: u8) -> bool {
        let before = self.refused_starts.len();
        self.refused_starts.retain(|start| start.channel != channel);
        self.refused_starts.len() != before
    }

    /// The trusted core said whether the view's sound reaches the viewer.
    pub(crate) fn set_audible(&mut self, audible: bool) {
        self.audible = audible;
    }

    /// The decoder's clock moved to `now_ms`: a sound whose length has
    /// passed plays no longer. Called between the handlings of the page's
    /// rules, never within one (RULE-7, "The world").
    pub(crate) fn at(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
        for heard in &mut self.channels {
            if heard.ends_at_ms.is_some_and(|end| end <= now_ms) {
                // The stored sound ended; the devices a script started
                // beside it play on.
                let devices = core::mem::take(&mut heard.devices);
                *heard = ChannelSound { devices, ..ChannelSound::silent(heard.gain) };
            }
        }
        let now = self.now_tenths();
        let due = self.scheduled.partition_point(|scheduled| scheduled.due <= now);
        for scheduled in self.scheduled.drain(..due).collect::<Vec<_>>() {
            self.scheduled_bytes = self.scheduled_bytes.saturating_sub(scheduled.what.bytes());
            self.apply(scheduled.channel, scheduled.device, &scheduled.what);
        }
    }

    /// The decoder's clock in the time offsets' tenths of a millisecond.
    fn now_tenths(&self) -> u64 {
        self.now_ms.saturating_mul(u64::from(AT_UNITS_PER_MS))
    }

    /// Gives `what` to `device`'s tracker on `channel` now.
    fn apply(&mut self, channel: u8, device: u16, what: &Pending) {
        if *what == Pending::End {
            // What was owed to the device after its end is no longer its
            // to hear (section 3.5.2: an ended device takes nothing more).
            self.clear(channel, Some(device));
        }
        let Some(heard) = self.channel(channel) else { return };
        if *what == Pending::End {
            if device == OWN_DEVICE {
                let devices = core::mem::take(&mut heard.devices);
                *heard = ChannelSound { devices, ..ChannelSound::silent(heard.gain) };
            } else {
                heard.devices.retain(|held| held.id != device);
            }
            return;
        }
        if let Pending::Exclusive(bytes) = what
            && let Some(found) = heard.devices.iter_mut().find(|held| held.id == device)
        {
            let whole: Vec<u8> = core::iter::once(SYSTEM_EXCLUSIVE).chain(bytes.iter().copied()).collect();
            if watch::bank_message(found.family, &whole) {
                // The internal memory its programs 0 to 31 choose among
                // from now on (S7-50), as the instrument process holds it.
                hold_bank(&mut found.banks, whole);
                return;
            }
        }
        let Some((tracker, banks)) = heard.tracker(device) else { return };
        let images: Vec<&[u8]> = banks.iter().map(Vec::as_slice).collect();
        let banks = Banks::new(&images);
        match what {
            Pending::Channel { status, data1, data2 } => tracker.channel_message(*status, *data1, *data2, &banks),
            Pending::Exclusive(bytes) => tracker.system_exclusive(bytes, &banks),
            Pending::End => {}
        }
    }

    /// Gives `what` to `device` on `channel` at `at` tenths of a
    /// millisecond from now: at once at 0, else when the clock reaches it
    /// (section 3.5.3). Past `MOST_SCHEDULED_BYTES` it is dropped, as the
    /// sound helper drops it (section 10.6), and false is given.
    pub(crate) fn schedule(&mut self, channel: u8, device: u16, at: u16, what: Pending) -> bool {
        if at == 0 {
            self.apply(channel, device, &what);
            return true;
        }
        let bytes = what.bytes();
        if self.scheduled_bytes.saturating_add(bytes) > MOST_SCHEDULED_BYTES {
            return false;
        }
        let due = self.now_tenths().saturating_add(u64::from(at));
        let note = what.is_note();
        // After every message due earlier; at the same time, after every
        // setting, and for a note after the notes sent before it too.
        let place = self.scheduled.partition_point(|held| held.due < due || (held.due == due && (!held.what.is_note() || note)));
        self.scheduled.insert(place, Scheduled { due, channel, device, what });
        self.scheduled_bytes = self.scheduled_bytes.saturating_add(bytes);
        true
    }

    /// Drops what `device` on `channel` has scheduled (section 3.5.3); a
    /// device of `None` drops the whole channel's.
    pub(crate) fn clear(&mut self, channel: u8, device: Option<u16>) {
        let mut freed = 0_usize;
        self.scheduled.retain(|held| {
            let dropped = held.channel == channel && device.is_none_or(|device| device == held.device);
            if dropped {
                freed = freed.saturating_add(held.what.bytes());
            }
            !dropped
        });
        self.scheduled_bytes = self.scheduled_bytes.saturating_sub(freed);
    }

    /// The receiver started device `id` of `family` and `variant` on
    /// `channel` beside what plays there (`Receiver::start_device`, gap
    /// M6), with `banks`, its tracker fed its setup (RULE-30).
    fn device_started(&mut self, channel: u8, id: u16, family: u8, variant: u8, setup: &[u8], banks: Vec<Vec<u8>>) {
        self.clear(channel, Some(id));
        let Some(heard) = self.channel(channel) else { return };
        heard.devices.retain(|held| held.id != id);
        let images: Vec<&[u8]> = banks.iter().map(Vec::as_slice).collect();
        if let Some(mut tracker) = Watched::new(family, variant, &Banks::new(&images)) {
            tracker.take_block(setup, &Banks::new(&images));
            heard.devices.push(Device { id, family, variant, tracker: Box::new(tracker), banks });
        }
    }

    /// The family and variant of `device` on `channel`, while it plays: 0
    /// its own local sound, else a script's device by its id.
    pub(crate) fn device_kind(&self, channel: u8, device: u16) -> Option<(u8, u8)> {
        let heard = self.channels.get(usize::from(channel))?;
        if device == OWN_DEVICE {
            return heard.local.as_ref().map(|(family, variant, _)| (*family, *variant));
        }
        heard.devices.iter().find(|held| held.id == device).map(|held| (held.family, held.variant))
    }

    /// The device a page's rules reach on `channel` (RULE-21; script-api.md
    /// section 3.5.2: "only the first device started on a shared
    /// channel"): its own local sound, or else the first a script started.
    pub(crate) fn first_device(&self, channel: u8) -> Option<u16> {
        let heard = self.channels.get(usize::from(channel))?;
        if heard.local.is_some() {
            return Some(OWN_DEVICE);
        }
        heard.devices.first().map(|held| held.id)
    }

    /// A tracked value of `device` on `channel` (RULE-28 classes 0 to 4, 8
    /// and 9; RULE-30); 0 when it does not play there.
    pub(crate) fn device_synth(&self, channel: u8, device: u16, part: u8, class: u8, index: u16) -> i32 {
        self.device_read(channel, device, |tracker, banks| tracker.read(class, part, index, banks))
    }

    /// The same as a page's script reads it (script-api.md section 3.5.7):
    /// a setting in the device's own scale, which for an effect's bands
    /// is decibels where a rule reads the controller's value (the engine's
    /// `Watched::setting`; DEC-8300 item 6), else as a rule reads it.
    pub(crate) fn device_script(&self, channel: u8, device: u16, part: u8, class: u8, index: u16) -> i32 {
        self.device_read(channel, device, |tracker, banks| {
            if class == neoteletext_rules::table::CLASS_FIELD {
                tracker.setting(part, index, banks).unwrap_or(0)
            } else {
                tracker.read(class, part, index, banks)
            }
        })
    }

    /// What `read` gives of `device` on `channel`, with its banks.
    fn device_read(&self, channel: u8, device: u16, read: impl Fn(&Watched, &Banks<'_>) -> i32) -> i32 {
        let Some(heard) = self.channels.get(usize::from(channel)) else { return 0 };
        if device == OWN_DEVICE {
            let Some((_, _, tracker)) = &heard.local else { return 0 };
            let images: Vec<&[u8]> = heard.banks.iter().map(Vec::as_slice).collect();
            return read(tracker, &Banks::new(&images));
        }
        heard.devices.iter().find(|held| held.id == device).map_or(0, |held| read(&held.tracker, &Banks::new(&[])))
    }

    /// The sound on `channel` as a rule's condition reads it (RULE-27):
    /// as [`Heard::state`], and playing only while the viewer is played it.
    pub(crate) fn read(&self, channel: u8) -> neoteletext_rules::evaluator::SoundState {
        let state = self.state(channel);
        neoteletext_rules::evaluator::SoundState { playing: state.playing && self.audible, ..state }
    }

    /// The sound on `channel` as the sink was told, heard or not: whether
    /// one was started and has not stopped or ended, its handle and gain,
    /// whether it is local, and a local sound's family and variant.
    ///
    /// A channel on which only a script's devices play reads as playing a
    /// local sound, the first device's (section 3.5.2).
    pub(crate) fn state(&self, channel: u8) -> neoteletext_rules::evaluator::SoundState {
        let Some(heard) = self.channels.get(usize::from(channel)) else { return neoteletext_rules::evaluator::SoundState::default() };
        let first = self.first_device(channel).and_then(|device| self.device_kind(channel, device));
        let (family, variant) = first.unwrap_or((0, 0));
        neoteletext_rules::evaluator::SoundState {
            playing: heard.playing || !heard.devices.is_empty(),
            local: first.is_some(),
            handle: heard.sound.map_or(0, |sound| sound.handle),
            gain: heard.gain,
            family,
            variant,
        }
    }

    /// Whether a local sound plays on `channel` (RULE-21): its own, or a
    /// device a script started.
    pub(crate) fn is_local(&self, channel: u8) -> bool {
        self.first_device(channel).is_some()
    }

    /// A tracked value of the device a rule reads on `channel` (RULE-28
    /// classes 0 to 4, 8 and 9; RULE-30): [`Heard::first_device`]'s; 0
    /// when none plays there.
    pub(crate) fn synth(&self, channel: u8, part: u8, class: u8, index: u16) -> i32 {
        self.first_device(channel).map_or(0, |device| self.device_synth(channel, device, part, class, index))
    }

    fn started(&mut self, channel: u8, start: &Start) {
        let length_ms = self
            .lengths_ms
            .get(&start.sound.handle)
            .filter(|(generation, _)| *generation == start.sound.generation && !start.looped)
            .map(|(_, length)| *length);
        let now_ms = self.now_ms;
        if let Some(heard) = self.channel(channel) {
            // A sound that waits for the channel's current one begins at
            // that one's end; where that end is not known here, neither
            // is its own.
            let begins_ms = if start.after_current && heard.playing { heard.ends_at_ms } else { Some(now_ms) };
            let ends_at_ms = begins_ms.zip(length_ms).map(|(begins, length)| begins.saturating_add(length));
            // A sound started on the channel ends every device on it, as
            // the sound helper ends them.
            *heard = ChannelSound { playing: true, ends_at_ms, sound: Some(start.sound), gain: start.gain, ..ChannelSound::default() };
        }
        self.clear(channel, None);
    }
}

/// The decoder's sink for a script's stream alone, driven as the engine's
/// receiver drives `Outbox` for the handle `SCRIPT_STREAM_HANDLE`: a
/// generation begins, its decoded samples pass through the stream's peaks
/// and its time stretcher at the stream's playback rate, and it ends. The
/// decoder reaches the same code through its engine; this gives it alone,
/// for the fuzz target 39, `stream_rate_and_peaks` (script-api.md section
/// 11.4; DEC-8300 items 5 and 7), which drives it with arbitrary rates and
/// sample runs.
#[derive(Debug, Default)]
pub struct ScriptStreamSink {
    sounds: Vec<Audio>,
    heard: Heard,
    generation: u16,
}

impl ScriptStreamSink {
    /// A sink before any generation, at the stream's own speed.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the playback rate in hundredths, as operation 39's rate does,
    /// held to `MIN_STREAM_RATE` to `MAX_STREAM_RATE`.
    pub fn set_rate(&mut self, rate: u16) {
        self.heard.set_stream_rate(rate);
    }

    /// The next generation begins at block `first` of the file, and a span
    /// of its peaks covers `span_blocks` blocks, as the feeder says before
    /// giving the generation's first block.
    pub fn peaks_from(&mut self, first: u32, span_blocks: u32) {
        self.heard.stream_peaks_from(first, span_blocks);
    }

    /// A new generation of the stream begins on `channel`, `rate_hz`
    /// samples a second.
    pub fn begin(&mut self, channel: u8, rate_hz: u32) {
        self.generation = self.generation.wrapping_add(1);
        let id = SoundId { handle: SCRIPT_STREAM_HANDLE, generation: self.generation };
        Outbox::new(&mut self.sounds, &mut self.heard).stream(channel, id, rate_hz);
    }

    /// The generation's next decoded samples.
    pub fn samples(&mut self, channel: u8, pcm: &[i16]) {
        let id = SoundId { handle: SCRIPT_STREAM_HANDLE, generation: self.generation };
        Outbox::new(&mut self.sounds, &mut self.heard).stream_samples(channel, id, pcm);
    }

    /// The generation ends: what the stretcher holds plays out first.
    pub fn end(&mut self, channel: u8) {
        let id = SoundId { handle: SCRIPT_STREAM_HANDLE, generation: self.generation };
        Outbox::new(&mut self.sounds, &mut self.heard).end_stream(channel, id);
    }

    /// The messages for the trusted core made since last taken.
    pub fn take_sounds(&mut self) -> Vec<Audio> {
        core::mem::take(&mut self.sounds)
    }

    /// The spans heard whole since last taken, by index, with their peaks.
    pub fn take_peaks(&mut self) -> Vec<(u32, u8)> {
        self.heard.take_stream_peaks()
    }
}

/// The voice sink of a decoder: each operation becomes a message for the
/// trusted core, and what plays on each channel is noted.
pub(crate) struct Outbox<'a> {
    sounds: &'a mut Vec<Audio>,
    heard: &'a mut Heard,
    /// The time offset its starts, stops, gains and local starts carry
    /// (script-api.md section 3.5.3): a script's `at`; 0 for the rules'
    /// and the server's, which take effect at once.
    at: u16,
}

impl<'a> Outbox<'a> {
    /// The sink that adds each operation's message to `sounds` and notes
    /// what plays in `heard`.
    pub(crate) fn new(sounds: &'a mut Vec<Audio>, heard: &'a mut Heard) -> Self {
        Self { sounds, heard, at: 0 }
    }

    /// The same, its messages taking effect `at` tenths of a millisecond
    /// after the step's anchor (`Audio::Anchor`).
    pub(crate) fn at(sounds: &'a mut Vec<Audio>, heard: &'a mut Heard, at: u16) -> Self {
        Self { sounds, heard, at }
    }
}

fn sound(id: SoundId) -> Sound {
    Sound { handle: id.handle, generation: id.generation }
}

impl VoiceSink for Outbox<'_> {
    fn define(&mut self, id: SoundId, format: SoundFormat) {
        // The receiver holds a stored sound of up to
        // MOST_EVENT_SOUND_BLOCKS (65,535) blocks, 21.8 minutes of Opus;
        // the browser plays one of at most MAX_SOUND_SAMPLES, one
        // channel's share of the sound helper's held samples, which bounds
        // what one definition makes the sound helper allocate. A longer
        // one is refused here, with what follows of it, and each start of
        // it is told as refused: a definition the trusted core's reader
        // refuses fails its writing, and that ended this decoder
        // (TODO-7650 B5). Long sound is streamed (DEC-7649 item 2).
        if format.samples > MAX_SOUND_SAMPLES {
            self.heard.refused.insert(id.handle, id.generation);
            self.heard.lengths_ms.remove(&id.handle);
            return;
        }
        self.heard.refused.remove(&id.handle);
        // Rounded up: a sound is never taken to have ended before it has.
        let length_ms = u64::from(format.samples).saturating_mul(MILLISECONDS_PER_SECOND).div_ceil(u64::from(format.rate_hz.max(1)));
        self.heard.lengths_ms.insert(id.handle, (id.generation, length_ms));
        self.sounds.push(Audio::Define { sound: sound(id), rate_hz: format.rate_hz, samples: format.samples });
    }

    fn samples(&mut self, id: SoundId, first: u32, pcm: &[i16]) {
        if self.heard.is_refused(id) {
            return;
        }
        let mut start = first;
        for piece in pcm.chunks(MAX_MESSAGE_SAMPLES) {
            self.sounds.push(Audio::Samples { sound: sound(id), first: start, pcm: piece.to_vec() });
            start = start.saturating_add(u32::try_from(piece.len()).unwrap_or(u32::MAX));
        }
    }

    fn forget(&mut self, id: SoundId) {
        if self.heard.is_refused(id) {
            self.heard.refused.remove(&id.handle);
            return;
        }
        // A voice already playing it plays to its end, so the end noted
        // for a channel stands.
        if self.heard.lengths_ms.get(&id.handle).is_some_and(|(generation, _)| *generation == id.generation) {
            self.heard.lengths_ms.remove(&id.handle);
        }
        self.sounds.push(Audio::Forget(sound(id)));
    }

    fn stream(&mut self, channel: u8, id: SoundId, rate_hz: u32) {
        if id.handle == SCRIPT_STREAM_HANDLE {
            // The peaks start again where the generation begins, a span
            // of whole blocks at the stream's rate.
            let (first, span_blocks) = self.heard.peaks_from;
            let block_samples = u64::from(rate_hz).saturating_mul(u64::from(BLOCK_MILLISECONDS)).checked_div(MILLISECONDS_PER_SECOND).unwrap_or(0);
            let span_samples = usize::try_from(block_samples.saturating_mul(u64::from(span_blocks))).unwrap_or(0);
            let whole = core::mem::take(&mut self.heard.peaks.whole);
            self.heard.peaks = Peaks {
                span_samples,
                span: first.checked_div(span_blocks).unwrap_or(0),
                heard: usize::try_from(u64::from(first.checked_rem(span_blocks).unwrap_or(0)).saturating_mul(block_samples)).unwrap_or(0),
                peak: 0,
                whole,
            };
            let mut stretch = Stretch::new(rate_hz);
            stretch.set_rate(self.heard.stream_rate);
            self.heard.stretch = Some(stretch);
        }
        self.sounds.push(Audio::Stream { channel, sound: sound(id), rate_hz });
    }

    fn stream_samples(&mut self, channel: u8, id: SoundId, pcm: &[i16]) {
        if id.handle == SCRIPT_STREAM_HANDLE {
            self.heard.peaks.hear(pcm);
        }
        let stretched = match self.heard.stretch.as_mut() {
            Some(stretch) if id.handle == SCRIPT_STREAM_HANDLE => Some(stretched(stretch, pcm)),
            _ => None,
        };
        for piece in stretched.as_deref().unwrap_or(pcm).chunks(MAX_MESSAGE_SAMPLES) {
            self.sounds.push(Audio::StreamSamples { channel, sound: sound(id), pcm: piece.to_vec() });
        }
    }

    fn end_stream(&mut self, channel: u8, id: SoundId) {
        // What the stretcher holds of the stream's last frame is played out
        // before the end.
        if id.handle == SCRIPT_STREAM_HANDLE {
            // The last span, though short.
            self.heard.peaks.close();
        }
        if id.handle == SCRIPT_STREAM_HANDLE
            && let Some(mut stretch) = self.heard.stretch.take()
        {
            stretch.finish();
            for piece in stretched(&mut stretch, &[]).chunks(MAX_MESSAGE_SAMPLES) {
                self.sounds.push(Audio::StreamSamples { channel, sound: sound(id), pcm: piece.to_vec() });
            }
        }
        // A streamed sound that reached its end plays no longer (RULE-27),
        // as rendered: what is heard follows by the stream's buffer.
        if let Some(heard) = self.heard.channel(channel)
            && heard.sound == Some(id)
            && heard.local.is_none()
        {
            let devices = core::mem::take(&mut heard.devices);
            *heard = ChannelSound { devices, ..ChannelSound::silent(heard.gain) };
        }
        self.sounds.push(Audio::EndStream { channel, sound: sound(id) });
    }

    /// A cue point of the stream on `channel` (page-rules.md RULE-109):
    /// the sound helper marks it, and says when it is heard.
    fn stream_cue(&mut self, channel: u8, id: SoundId, position: u64, number: u8) {
        self.sounds.push(Audio::Cue { channel, sound: sound(id), position, number });
    }

    fn start(&mut self, channel: u8, start: Start) {
        // A refused sound plays nothing, and what the channel played plays
        // on, as for a sound the sound helper never held; the start is
        // kept to be told as refused (`Engine::tell_refused_starts`).
        if self.heard.is_refused(start.sound) {
            self.heard.refused_start(channel, start.sound);
            return;
        }
        self.heard.started(channel, &start);
        self.sounds.push(Audio::Start {
            channel,
            sound: sound(start.sound),
            gain: start.gain,
            fade_ms: start.fade_ms,
            looped: start.looped,
            duck_percent: start.duck_percent,
            after_current: start.after_current,
            at: self.at,
        });
    }

    /// A stop ends every device on the channel and drops what they
    /// scheduled (script-api.md section 3.5.5, operation 31).
    fn stop(&mut self, channel: u8, fade_ms: u16) {
        if let Some(heard) = self.heard.channel(channel) {
            *heard = ChannelSound::silent(heard.gain);
        }
        self.heard.clear(channel, None);
        self.sounds.push(Audio::Stop { channel, fade_ms, at: self.at });
    }

    fn gain(&mut self, channel: u8, gain: u8, fade_ms: u16) {
        if let Some(heard) = self.heard.channel(channel) {
            heard.gain = gain;
        }
        self.sounds.push(Audio::Gain { channel, gain, fade_ms, at: self.at });
    }

    /// The sound helper holds a family's instrument and renders it as it
    /// mixes (RULE-62).
    fn plays_local(&self) -> bool {
        true
    }

    fn local_bank(&mut self, channel: u8, id: SoundId, index: u8, image: &[u8]) {
        if usize::from(index) >= MOST_BANKS || image.is_empty() || image.len() > protocol::audio::MAX_BANK_IMAGE {
            return;
        }
        if let Some(heard) = self.heard.channel(channel) {
            // The banks of a start come in index order, from 0.
            heard.banks.truncate(usize::from(index));
            heard.banks.push(image.to_vec());
        }
        self.sounds.push(Audio::LocalBank { channel, sound: sound(id), index, image: image.to_vec() });
    }

    fn local(&mut self, channel: u8, start: LocalStart<'_>) {
        let audio = Audio::Local { channel, device: OWN_DEVICE, at: self.at, start: local_start(&start) };
        if !core_takes(&audio) {
            return;
        }
        if let Some(heard) = self.heard.channel(channel) {
            let banks = core::mem::take(&mut heard.banks);
            let images: Vec<&[u8]> = banks.iter().map(Vec::as_slice).collect();
            // The tracker is fed the setup, as the instrument is (RULE-30).
            let tracker = Watched::new(start.family, start.variant, &Banks::new(&images)).map(|mut tracker| {
                tracker.take_block(start.setup, &Banks::new(&images));
                (start.family, start.variant, Box::new(tracker))
            });
            // The channel's own local sound is replaced; the devices a
            // script started beside it play on.
            let devices = core::mem::take(&mut heard.devices);
            *heard = ChannelSound { playing: true, ends_at_ms: None, sound: Some(start.sound), gain: start.gain, banks, local: tracker, devices };
        }
        self.heard.clear(channel, Some(OWN_DEVICE));
        self.sounds.push(audio);
    }

    /// A bank of the further device about to start on `channel` (gap M6):
    /// the sound helper takes the banks given on a channel for the next
    /// start there, whichever device it is, so they go as the channel's
    /// own local sound's do, and are kept for the device's tracker.
    fn local_device_bank(&mut self, channel: u8, _device: u16, index: u8, image: &[u8]) {
        if usize::from(index) >= MOST_BANKS || image.is_empty() || image.len() > protocol::audio::MAX_BANK_IMAGE {
            return;
        }
        if let Some(heard) = self.heard.channel(channel) {
            heard.banks.truncate(usize::from(index));
            heard.banks.push(image.to_vec());
        }
        self.sounds.push(Audio::LocalBank { channel, sound: NO_SOUND, index, image: image.to_vec() });
    }

    /// A further device starts on `channel` beside what plays there, at
    /// this sink's time (gap M6; section 3.5.2), keyed by its number, a
    /// script's local id.
    fn local_device(&mut self, channel: u8, device: u16, start: LocalStart<'_>) {
        let audio = Audio::Local { channel, device, at: self.at, start: local_start(&start) };
        let banks = self.heard.channel(channel).map(|heard| core::mem::take(&mut heard.banks)).unwrap_or_default();
        if !core_takes(&audio) {
            return;
        }
        self.heard.device_started(channel, device, start.family, start.variant, start.setup, banks);
        self.sounds.push(audio);
    }

    /// A further device ends at this sink's time: its notes released, it
    /// fades out and leaves the channel (operation 35), and its tracker
    /// ends then.
    fn end_local_device(&mut self, channel: u8, device: u16, fade_ms: u16) {
        let audio = Audio::LocalEnd { channel, device, fade_ms, at: self.at };
        if core_takes(&audio) {
            self.heard.schedule(channel, device, self.at, Pending::End);
            self.sounds.push(audio);
        }
    }
}

/// The sound of a start that names none: a script's device, which plays no
/// stored sound (section 3.5.2).
const NO_SOUND: Sound = Sound { handle: 0, generation: 0 };

/// A local sound's start as the sound helper is told it.
pub(crate) fn local_start(start: &LocalStart<'_>) -> protocol::audio::LocalStart {
    protocol::audio::LocalStart {
        sound: sound(start.sound),
        family: start.family,
        variant: start.variant,
        option: start.option,
        split: start.split,
        gain: start.gain,
        fade_ms: start.fade_ms,
        duck_percent: start.duck_percent,
        setup: start.setup.to_vec(),
    }
}

/// Whether the trusted core's reader takes `audio`: one it refuses would
/// end this decoder (RULE-63), so one is never sent, whoever asked for it.
fn core_takes(audio: &Audio) -> bool {
    protocol::decoder::write_to_core(&mut std::io::sink(), &protocol::decoder::FromDecoder::Audio(audio.clone())).is_ok()
}
