//! A page's scripts' sound in version 3 of the script API
//! (neoteletext-common's `docs/script-api.md` section 3.5): the mixer's
//! four audio channels, the local sounds a script starts on them, the
//! messages it sends them, and the values it watches. The decoder is the
//! authority on sound (section 2.3 item 2): every local start, MIDI
//! message and system exclusive message the script host checked at the
//! call is checked here again against the family's own interface
//! (`watch::accepts`) before it leaves, and the local sound's tracker
//! follows it (RULE-30), so that a script reads what a page's rules read.
//!
//! What every device shares lives here: channels, local ids, the starts
//! with their setup blocks, the watched values and the refusals. What is
//! particular to a device is the engine's (its interface module, which
//! `watch::accepts` and the tracker dispatch to), so that a device's own
//! surface changes there and in the script host's device layer, never in
//! this core (DEC-7880).

use neoteletext_audio::record::{Control, Operation as ControlOperation};
use neoteletext_audio::{CHANNELS, DUCK_PERCENT};
use neoteletext_audio_instruments::midi::block::{Events, Read};
use neoteletext_audio_instruments::midi::status::SYSTEM_EXCLUSIVE;
use neoteletext_audio_instruments::midi::{ChannelMessage, Message};
use neoteletext_audio_instruments::watch;
use neoteletext_rules::table::{
    CLASS_ENVELOPE_LEVEL, CLASS_ENVELOPE_STAGE, CLASS_VOICES, SOUND_GAIN, SOUND_HANDLE, SOUND_LEVEL, SOUND_LOCAL, SOUND_PLAYING, SPACE_SOUND, SPACE_SYNTH,
    Value, WATCH_LEVEL, WatchSlot as TableSlot,
};
use protocol::audio::{Audio, CHANNEL_DEVICE, SPECTRUM_BANDS, WATCH_BANDS, WatchSlot};
use protocol::decoder::FromDecoder;
use protocol::rules::{PageSub, RulesOpen};
use protocol::script::batch::{SPACE_BANDS, SoundOperation, WatchItem, WatchTarget};
use protocol::script::{AudioValues, ContextId, MAX_WATCHED, Refusal, SoundReport};

use super::Engine;
use crate::voice_sink::{OWN_DEVICE, Outbox, Pending};

/// The synth6581 family's code: its option byte is its clock (S6581-39).
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const synth6581: u8 = neoteletext_audio::Codec::synth6581.code();
/// synth8's code: its option byte is its key mode (synth8.md).
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const synth8: u8 = neoteletext_audio::Codec::synth8.code();
/// A watched value with nothing to read: none playing, another kind's
/// sound, or a local id no longer live (section 3.5.8, as RULE-27 reads).
const NOTHING: i32 = 0;
/// What RULE-27 reads of the handle of a channel that plays nothing.
const NO_HANDLE: i32 = -1;
/// The contexts, in the order their watch lists are metered.
const CONTEXT_ORDER: [ContextId; 2] = [ContextId::Page, ContextId::Channel];
const _: () = assert!(CONTEXT_ORDER.len() == protocol::script::batch::MAX_WATCH_LISTS);

/// A device a script started or played, as the decoder keys it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScriptDevice {
    /// The script host's local id, unique in its container.
    id: u16,
    /// The audio channel it plays on.
    channel: u8,
    /// The device on that channel: the local id of one the script started
    /// (section 3.5.2, several on a channel), or [`OWN_DEVICE`] for a
    /// sound file's local sound it played, which is the channel's own.
    device: u16,
    /// The family's code and variant, by which each message is checked.
    code: u8,
    variant: u8,
}

/// The scripts' sound state the decoder keeps.
#[derive(Debug, Default)]
pub struct ScriptSound {
    /// The devices scripts started or played that still play, in the
    /// order made.
    devices: Vec<ScriptDevice>,
    /// Whether a script last played on each audio channel, so that a
    /// refusal there is a script's to hear of.
    played: [bool; CHANNELS as usize],
    /// Each context's watch list, by [`CONTEXT_ORDER`].
    watches: [Vec<WatchItem>; 2],
    /// The open page's table's own watch request, as the rules last told
    /// it, which the scripts' metered slots follow in the list told.
    table: Option<RulesOpen>,
    /// The scripts' metered slots in the list last told, after the
    /// table's.
    told: Vec<WatchSlot>,
    /// The newest metered values of [`Self::told`], in its order.
    metered: Vec<u8>,
    /// The scripts' watch lists changed since the list was last told.
    changed: bool,
    /// Refusals for the scripts' next step.
    refusals: Vec<SoundReport>,
    /// The developer's log lines of plays that started nothing, since
    /// they were last taken, at most [`MAX_UNSTARTED_LINES`].
    unstarted: Vec<String>,
}

/// Why a stored sound longer than [`protocol::audio::MAX_SOUND_SAMPLES`]
/// plays nothing.
const TOO_LONG: &str = "the sound is longer than MAX_SOUND_SAMPLES, one channel's share of the samples the browser holds; long sound is streamed";

/// The most log lines of plays that started nothing held between two
/// takes: one for each script sound report a step carries.
const MAX_UNSTARTED_LINES: usize = protocol::script::MAX_SOUND_REPORTS;

/// Whether `audio` begins a sound on audio channel `channel`: a stored
/// sound's start, a local sound's, or a live sound's stream.
fn begins_on(audio: &Audio, channel: u8) -> bool {
    match audio {
        Audio::Start { channel: on, .. } | Audio::Local { channel: on, .. } | Audio::Stream { channel: on, .. } => *on == channel,
        _ => false,
    }
}

/// The slot the sound helper meters for `value`, read from `device` where
/// a script named one (script-api.md section 3.5.8, gap M3): a level is the
/// audio channel's, of no one device; anything else is the named device's,
/// metered apart from the others sharing its channel, or where none was
/// named the channel's own (`CHANNEL_DEVICE`), as a page's rules read it.
fn metered_slot(value: Value, device: Option<u16>) -> Option<WatchSlot> {
    let slot = TableSlot::of(&value)?;
    let device = if slot.kind == WATCH_LEVEL { slot.device } else { device.unwrap_or(slot.device) };
    Some(WatchSlot { channel: slot.channel, device, kind: slot.kind, part: slot.part })
}

/// The slots of a channel's ten octave bands, lowest first (section
/// 3.5.8, `"bands"`; DEC-8301 item 3): the channel's, of no one device.
fn band_slots(channel: u8) -> impl Iterator<Item = WatchSlot> {
    (0..SPECTRUM_BANDS).filter_map(move |band| Some(WatchSlot { channel, device: CHANNEL_DEVICE, kind: WATCH_BANDS, part: u8::try_from(band).ok()? }))
}

/// The index of `context` in [`CONTEXT_ORDER`].
fn context_place(context: ContextId) -> usize {
    match context {
        ContextId::Page => 0,
        ContextId::Channel => 1,
    }
}

/// Whether a local start's option byte is its family's: synth8's key mode,
/// the synth6581 family's clock, else 0.
#[allow(non_upper_case_globals, reason = "DEC-8236: the device codes are named by their devices, always in lower case")]
fn option_allowed(code: u8, option: u8) -> bool {
    use neoteletext_audio_instruments::synth8::interface::KEY_MODE_SPLIT;
    use neoteletext_audio_instruments::synth6581::interface::CLOCK_NTSC;
    match code {
        synth6581 => option <= CLOCK_NTSC,
        synth8 => option <= KEY_MODE_SPLIT,
        _ => option == 0,
    }
}

/// Whether every event of a setup block is one the family acts on: read
/// as the receiver reads it, nothing passed over, every message taken by
/// the family's interface (section 2.3 item 2).
fn setup_accepted(code: u8, variant: u8, setup: &[u8]) -> bool {
    if neoteletext_audio_instruments::midi::block::check(setup).is_err() {
        return false;
    }
    Events::new(setup).all(|read| match read {
        Read::Event(event) => watch::accepts(code, variant, &event.message),
        Read::Cue(_) | Read::PassedOver | Read::Malformed => false,
    })
}

/// When an operation takes effect after the step, in tenths of a
/// millisecond (section 3.5.3): 0 for one that carries no time.
fn at_of(operation: &SoundOperation) -> u16 {
    match operation {
        SoundOperation::Play { at, .. }
        | SoundOperation::Stop { at, .. }
        | SoundOperation::Gain { at, .. }
        | SoundOperation::LocalStart { at, .. }
        | SoundOperation::Midi { at, .. }
        | SoundOperation::SystemExclusive { at, .. }
        | SoundOperation::LocalStop { at, .. } => *at,
        SoundOperation::Clear { .. }
        | SoundOperation::Watch { .. }
        | SoundOperation::Load { .. }
        | SoundOperation::Release { .. }
        | SoundOperation::StreamOpen { .. }
        | SoundOperation::StreamControl { .. } => 0,
    }
}

impl ScriptSound {
    /// The live device of local id `id`.
    fn find(&self, id: u16) -> Option<ScriptDevice> {
        self.devices.iter().find(|device| device.id == id).copied()
    }

    /// The local id `id` is no longer a device.
    fn forget_device(&mut self, id: u16) {
        self.devices.retain(|device| device.id != id);
    }

    /// The developer's log lines of the plays that started nothing since
    /// they were last taken.
    pub fn take_unstarted(&mut self) -> Vec<String> {
        core::mem::take(&mut self.unstarted)
    }

    /// The scripts' refusals since the last step, at most `most`.
    pub fn take_refusals(&mut self, most: usize) -> Vec<SoundReport> {
        let taken = most.min(self.refusals.len());
        self.refusals.drain(..taken).collect()
    }

    /// Tells the scripts' next step of a refusal, once for each kind of a
    /// device (section 3.5.10).
    fn report(&mut self, channel: u8, local: u16, what: Refusal) {
        let report = SoundReport::Refused { channel, local, what };
        if !self.refusals.contains(&report) && self.refusals.len() < protocol::script::MAX_SOUND_REPORTS {
            self.refusals.push(report);
        }
    }

    /// The scripts stopped: nothing of theirs is watched or kept.
    pub fn forget(&mut self) {
        let changed = self.watches.iter().any(|watch| !watch.is_empty());
        *self = Self { table: self.table.take(), changed, ..Self::default() };
    }

    /// The scripts' metered slots: each item whose value the sound helper
    /// meters (RULE-32, RULE-31), once however many items read it, as
    /// many as `room` leaves; and beside them the bands of each channel
    /// a `"bands"` item watches, each band once, which `room` does not
    /// count (a channel's bands are one watch, DEC-8300 item 7; at most
    /// every channel's, the room [`protocol::audio::MAX_WATCH_SLOTS`] keeps for
    /// them).
    fn metered_slots(&self, room: usize) -> Vec<WatchSlot> {
        let mut slots: Vec<WatchSlot> = Vec::new();
        let mut taken = 0_usize;
        for item in self.watches.iter().flatten() {
            if let (SPACE_BANDS, WatchTarget::Channel(channel)) = (item.space, item.target) {
                for slot in band_slots(channel) {
                    if !slots.contains(&slot) {
                        slots.push(slot);
                    }
                }
                continue;
            }
            let Some((value, device)) = self.value_of(item) else { continue };
            if let Some(slot) = metered_slot(value, device)
                && !slots.contains(&slot)
                && taken < room
            {
                slots.push(slot);
                taken = taken.saturating_add(1);
            }
        }
        slots
    }

    /// RULE-44's value an item names, and the device it is read from:
    /// of a channel as the script gave it, read from the device a rule
    /// reads there (`None`); of a live device on the channel it plays on,
    /// its family and variant written here (the script host leaves them
    /// out, since a device's kind is the decoder's to know).
    fn value_of(&self, item: &WatchItem) -> Option<(Value, Option<u16>)> {
        let (channel, b, device) = match item.target {
            WatchTarget::Channel(channel) => (channel, item.b, None),
            WatchTarget::Local(id) => {
                let device = self.find(id)?;
                let b = if item.space == SPACE_SYNTH { u16::from(device.code) << u8::BITS | u16::from(device.variant) } else { item.b };
                (device.channel, b, Some(device.device))
            }
        };
        Some((Value { space: item.space, a: channel, b, c: item.c, d: item.d }, device))
    }

    /// The newest metered value of `slot`, 0 before any.
    fn metered_value(&self, slot: WatchSlot) -> i32 {
        self.told.iter().position(|told| *told == slot).and_then(|place| self.metered.get(place)).map_or(NOTHING, |value| i32::from(*value))
    }
}

impl Engine {
    /// The live device of local id `id`: one that a stop, a rule's or
    /// another play, or the sound helper's refusal ended is not.
    fn script_device(&mut self, id: u16) -> Option<ScriptDevice> {
        let device = self.script_audio.find(id)?;
        if self.heard.device_kind(device.channel, device.device) == Some((device.code, device.variant)) {
            return Some(device);
        }
        self.script_audio.forget_device(id);
        None
    }

    /// Sends `audio`, when the trusted core's reader takes it: one it
    /// refused would end this decoder.
    fn script_send(&mut self, audio: Audio) -> bool {
        let message = FromDecoder::Audio(audio);
        if protocol::decoder::write_to_core(&mut std::io::sink(), &message).is_ok()
            && let FromDecoder::Audio(audio) = message
        {
            self.sounds.push(audio);
            return true;
        }
        false
    }

    /// Carries out a batch's sound operations for the open page `page`
    /// (section 3.5): a play, a stop or a gain as a CONTROL record of the
    /// channel's for its page is carried out, at its time; a device's
    /// start, its messages, its clear and its end by its local id, beside
    /// whatever else plays on its channel (section 3.5.2); a watch list
    /// kept for the steps. An operation the audio profile or the family's
    /// interface would refuse is dropped.
    ///
    /// When any operation carries a time, `Audio::Anchor` goes first: the
    /// sound helper places each at the anchor plus its offset (section
    /// 3.5.3), so that the step's offsets are measured from one point.
    ///
    /// `generation` gives the generation a handle's sound has: a script's
    /// own loaded sound's is the one the decoder gave it.
    pub fn script_sound(&mut self, page: u16, operations: &[SoundOperation], generation: &dyn Fn(u8) -> u16) {
        if operations.iter().any(|operation| at_of(operation) > 0) {
            self.script_send(Audio::Anchor);
        }
        for operation in operations {
            let control = |channel: u8, operation: ControlOperation, handle: u8, gain: u8, fade_ms: u16, flags: u8, duck: u8| Control {
                channel,
                sequence: 0,
                operation,
                handle,
                generation: generation(handle),
                gain,
                fade_ms,
                flags,
                duck,
                page: Some(page),
                music: None,
            };
            match operation {
                &SoundOperation::Play { channel, sound, gain, flags, fade_ms, duck, local, at, .. } => {
                    let flags = super::script::play_flags(flags);
                    let command = control(channel, ControlOperation::Play, sound, gain, fade_ms, flags, duck);
                    let before = self.sounds.len();
                    self.audio.rule_command(&command, &mut Outbox::at(&mut self.sounds, &mut self.heard, at));
                    // A play after the current one of the same instrument
                    // sound goes on in the stream the sink plays, and the
                    // sink is told nothing (the engine's Begun::Continued).
                    let continued = flags & neoteletext_audio::record::FLAG_AFTER_CURRENT != 0 && self.sound_page == Some(page);
                    let began = continued || self.sounds.get(before..).is_some_and(|told| told.iter().any(|audio| begins_on(audio, channel)));
                    // What played on the channel's own sound before is
                    // replaced; a sound file's local sound, started with its
                    // banks, is the script's to send messages to.
                    self.script_audio.devices.retain(|device| !(device.channel == channel && device.device == OWN_DEVICE));
                    if let Some((code, variant)) = self.heard.device_kind(channel, OWN_DEVICE).filter(|_| local != 0) {
                        self.script_audio.devices.push(ScriptDevice { id: local, channel, device: OWN_DEVICE, code, variant });
                    }
                    if let Some(played) = self.script_audio.played.get_mut(usize::from(channel)) {
                        *played = true;
                    }
                    // A play the receiver armed or dropped and did not
                    // start is told to the page as a start refused (event
                    // 25, `refused` with the reason "start", section
                    // 3.5.10) and to the developer, never left silent
                    // (TODO-6446; TODO-7650 item 6; TODO-7903 found one
                    // armed for a page its receiver was never told open).
                    // A start refused for the sound's length is told here,
                    // with its reason, and not again by
                    // `tell_refused_starts`.
                    let too_long = self.heard.take_refused_starts_on(channel);
                    if !began {
                        self.script_audio.report(channel, local, Refusal::Start);
                        let why = if too_long {
                            TOO_LONG
                        } else if self.sound_page == Some(page) {
                            "the browser holds no whole sound of that handle and generation that it plays"
                        } else {
                            "its page is not the page the audio receiver has open"
                        };
                        if self.script_audio.unstarted.len() < MAX_UNSTARTED_LINES {
                            let generation = generation(sound);
                            self.script_audio
                                .unstarted
                                .push(format!("sound: the play of handle {sound} generation {generation} on channel {channel} started nothing: {why}"));
                        }
                    }
                }
                &SoundOperation::Stop { channel, fade_ms, at } => {
                    // The receiver's stop acts on the channel's own sound;
                    // its further devices are ended first (gap M6), so that
                    // its table holds none the sound helper has ended.
                    let devices: Vec<u16> = self.audio.devices(channel).collect();
                    for device in devices {
                        self.audio.end_device(channel, device, fade_ms, &mut Outbox::at(&mut self.sounds, &mut self.heard, at));
                    }
                    let command = control(channel, ControlOperation::Stop, 0, 0, fade_ms, 0, 0);
                    self.audio.rule_command(&command, &mut Outbox::at(&mut self.sounds, &mut self.heard, at));
                    // Every device on the channel ends (operation 31).
                    self.script_audio.devices.retain(|device| device.channel != channel);
                }
                &SoundOperation::Gain { channel, gain, fade_ms, at } => {
                    let command = control(channel, ControlOperation::Gain, 0, gain, fade_ms, 0, 0);
                    self.audio.rule_command(&command, &mut Outbox::at(&mut self.sounds, &mut self.heard, at));
                }
                SoundOperation::LocalStart { .. } => self.script_device_start(operation),
                &SoundOperation::Midi { local, status, data1, data2, at } => self.script_midi(local, [status, data1, data2], at),
                SoundOperation::SystemExclusive { local, bytes, at } => self.script_exclusive(*local, bytes, *at),
                &SoundOperation::LocalStop { local, fade_ms, at } => {
                    let Some(device) = self.script_device(local) else { continue };
                    // The device ends at its time and the channel plays on
                    // (operation 35); it is no longer the script's at once.
                    // The channel's own sound, played from a sound file, is
                    // ended as the script's (`Audio::LocalEnd`, device 0);
                    // a further device by the receiver that holds it (gap
                    // M6), whose sink tells the sound helper.
                    if device.device == OWN_DEVICE {
                        if self.script_send(Audio::LocalEnd { channel: device.channel, device: device.device, fade_ms, at }) {
                            self.heard.schedule(device.channel, device.device, at, Pending::End);
                        }
                    } else {
                        self.audio.end_device(device.channel, device.device, fade_ms, &mut Outbox::at(&mut self.sounds, &mut self.heard, at));
                    }
                    self.script_audio.forget_device(local);
                }
                &SoundOperation::Clear { local } => {
                    let Some(device) = self.script_device(local) else { continue };
                    if self.script_send(Audio::LocalClear { channel: device.channel, device: device.device }) {
                        self.heard.clear(device.channel, Some(device.device));
                    }
                }
                SoundOperation::Watch { context, items } => {
                    if let Some(watch) = self.script_audio.watches.get_mut(context_place(*context)) {
                        watch.clone_from(items);
                        self.script_audio.changed = true;
                    }
                }
                // Loads and streams are the scripts' sound keeper's
                // (`crate::scripts::sound`), which reads them before this.
                SoundOperation::Load { .. } | SoundOperation::Release { .. } | SoundOperation::StreamOpen { .. } | SoundOperation::StreamControl { .. } => {}
            }
        }
        // A sampled sound started on a channel ended every device there.
        let heard = &self.heard;
        self.script_audio.devices.retain(|device| heard.device_kind(device.channel, device.device) == Some((device.code, device.variant)));
    }

    /// A script's device start (section 3.5.2; N3): checked again against
    /// the family (its code and variant, its option, its setup block's
    /// every message), then started beside whatever plays on its channel,
    /// keyed by its local id, its tracker fed its setup (RULE-30). There
    /// is no count of devices (DEC-7904 item 14, `MOST_LOCAL_SOUNDS`
    /// withdrawn). A start refused here is told as one the instrument
    /// process refused.
    /// Operation 33 (section 3.5.7): one channel message, or a system
    /// real-time message (gap M5), to the script's device `local`.
    fn script_midi(&mut self, local: u16, [status, data1, data2]: [u8; 3], at: u16) {
        let Some(device) = self.script_device(local) else { return };
        // A real-time message is the arpeggiators' clock: sent, and
        // nothing a tracker reads (RULE-29).
        let real_time = protocol::audio::is_real_time(status);
        let message = if real_time { Message::RealTime(status) } else { Message::Channel(ChannelMessage { status, data1, data2 }) };
        if watch::accepts(device.code, device.variant, &message)
            && self.script_send(Audio::LocalMidi { channel: device.channel, device: device.device, at, status, data1, data2 })
            && !real_time
        {
            self.heard.schedule(device.channel, device.device, at, Pending::Channel { status, data1, data2 });
        }
    }

    /// Operation 34 (section 3.5.7): one system exclusive message to the
    /// script's device `local`.
    fn script_exclusive(&mut self, local: u16, bytes: &[u8], at: u16) {
        let Some(device) = self.script_device(local) else { return };
        // synth7's 32-voice dump is the device's bank (gap M7), which no
        // family's `accepts` takes as a message.
        let whole: Vec<u8> = core::iter::once(SYSTEM_EXCLUSIVE).chain(bytes.iter().copied()).collect();
        let taken = watch::accepts(device.code, device.variant, &Message::SystemExclusive(bytes)) || watch::bank_message(device.code, &whole);
        if taken && self.script_send(Audio::LocalSystemExclusive { channel: device.channel, device: device.device, at, bytes: bytes.to_vec() }) {
            self.heard.schedule(device.channel, device.device, at, Pending::Exclusive(bytes.to_vec()));
        }
    }

    fn script_device_start(&mut self, operation: &SoundOperation) {
        let SoundOperation::LocalStart { local, channel, code, variant, gain, fade_ms, duck, option, split, setup, at, .. } = operation else { return };
        let (local, channel, code, variant) = (*local, *channel, *code, *variant);
        let made = watch::fields(code, variant).is_some() && option_allowed(code, *option) && setup_accepted(code, variant, setup);
        if let Some(played) = self.script_audio.played.get_mut(usize::from(channel)) {
            *played = true;
        }
        let Some(&duck_percent) = DUCK_PERCENT.get(usize::from(*duck)).filter(|_| made) else {
            self.script_audio.report(channel, local, Refusal::Start);
            return;
        };
        let start = neoteletext_audio::port::LocalStart {
            sound: neoteletext_audio::port::SoundId { handle: 0, generation: 0 },
            family: code,
            variant,
            option: *option,
            split: *split,
            gain: *gain,
            fade_ms: *fade_ms,
            duck_percent,
            setup: setup.as_slice(),
        };
        // A start the trusted core's reader would refuse is not made: it
        // is told as refused, and the receiver never holds it.
        let told = Audio::Local { channel, device: local, at: *at, start: crate::voice_sink::local_start(&start) };
        if protocol::decoder::write_to_core(&mut std::io::sink(), &FromDecoder::Audio(told)).is_err() {
            self.script_audio.report(channel, local, Refusal::Start);
            return;
        }
        // The receiver holds it beside the channel's own local sound, in
        // the table the decoder lent it, and ends it with its page (gap
        // M6); the sink tells the sound helper at its time. A start the
        // receiver refuses (`DeviceRefusal`) is told as refused.
        if self.audio.start_device(channel, local, start, &[], &mut Outbox::at(&mut self.sounds, &mut self.heard, *at)).is_err() {
            self.script_audio.report(channel, local, Refusal::Start);
            return;
        }
        self.script_audio.forget_device(local);
        self.script_audio.devices.push(ScriptDevice { id: local, channel, device: local, code, variant });
    }

    /// Something of the view's sound was refused after it left, or the
    /// render budget's ladder acted on it (section 3.5.10, event 25): a
    /// script is told when the device is one of its own, or when it
    /// played on the channel. A start refused and a device stopped by the
    /// ladder end the device.
    pub fn script_device_refused(&mut self, channel: u8, device: u16, what: Refusal) {
        let own = self.script_audio.devices.iter().find(|held| held.channel == channel && held.device == device).copied();
        let played = self.script_audio.played.get(usize::from(channel)).copied().unwrap_or(false);
        if own.is_none() && !played {
            return;
        }
        if matches!(what, Refusal::Start | Refusal::Stopped)
            && let Some(own) = own
        {
            self.script_audio.forget_device(own.id);
            if own.device != OWN_DEVICE {
                self.heard.schedule(channel, own.device, 0, Pending::End);
            }
        }
        self.script_audio.report(channel, own.map_or(0, |own| own.id), what);
    }

    /// The scripts stopped for good (section 3.5.1): every audio channel a
    /// script played or started a device on is stopped, as a context's end
    /// stops it, and nothing of theirs is watched or kept.
    pub fn script_sound_stopped(&mut self) {
        for channel in 0..CHANNELS {
            let played = self.script_audio.played.get(usize::from(channel)).copied().unwrap_or(false);
            let device = self.script_audio.devices.iter().any(|device| device.channel == channel);
            if played || device {
                self.script_control(channel, ControlOperation::Stop, 0, 0, 0, 0, None);
            }
        }
        self.script_audio.forget();
    }

    /// The scripts' sound state, for their sound keeper and their steps.
    pub fn script_sound_state(&mut self) -> &mut ScriptSound {
        &mut self.script_audio
    }

    /// Tells each start of a stored sound refused for its length
    /// ([`protocol::audio::MAX_SOUND_SAMPLES`]) since the last call, whoever played it (the
    /// channel's records, its rules or a script): to the scripts as a
    /// start refused of the channel's own device (section 3.5.10, event
    /// 25, `refused` with the reason "start") where a script played on the
    /// channel, and otherwise to the developer console as a warning
    /// (DEC-7924: a play that starts nothing is never left silent).
    pub fn tell_refused_starts(&mut self) {
        for start in self.heard.take_refused_starts() {
            let scripts = self.script_audio.played.get(usize::from(start.channel)).copied().unwrap_or(false);
            if scripts {
                self.script_device_refused(start.channel, OWN_DEVICE, Refusal::Start);
            } else if self.logs.len() < super::feed::MAX_LOGS_HELD {
                self.logs.push(super::ChannelLog {
                    level: interface_core::console::Level::Warning,
                    page: None,
                    text: format!(
                        "sound: the start of handle {} generation {} on channel {} was refused: {TOO_LONG}",
                        start.sound.handle, start.sound.generation, start.channel
                    ),
                });
            }
        }
    }

    /// The values a context's watch list reads now (section 3.5.7), in its
    /// order, or `None` for a context that watches nothing.
    #[must_use]
    pub fn script_audio_values(&self, context: ContextId) -> Option<AudioValues> {
        let items = self.script_audio.watches.get(context_place(context)).filter(|items| !items.is_empty())?;
        let mut values = Vec::with_capacity(items.len());
        for item in items {
            // A channel's bands are ten values, lowest first (section 3.5.8).
            if let (SPACE_BANDS, WatchTarget::Channel(channel)) = (item.space, item.target) {
                values.extend(band_slots(channel).map(|slot| self.script_audio.metered_value(slot)));
            } else {
                values.push(self.script_watched(item));
            }
        }
        Some(AudioValues { context, values })
    }

    /// One watched value, as the page's rules would read it (RULE-27,
    /// RULE-28): the decoder's own state of the channel, the tracker of
    /// the device, or the sound helper's newest metered report.
    ///
    /// A metered value is the device's: the sound helper meters each
    /// device by its slot (gap M3), so two devices of one family on one
    /// channel read their own meters.
    fn script_watched(&self, item: &WatchItem) -> i32 {
        let Some((value, asked)) = self.script_audio.value_of(item) else { return NOTHING };
        let channel = value.a;
        let sound = self.heard.read(channel);
        let device = asked.or_else(|| self.heard.first_device(channel));
        let kind = device.and_then(|device| self.heard.device_kind(channel, device));
        let metered = || metered_slot(value, asked).map_or(NOTHING, |slot| self.script_audio.metered_value(slot));
        match value.space {
            SPACE_SOUND => match value.b {
                SOUND_PLAYING => i32::from(sound.playing),
                SOUND_LEVEL => metered(),
                SOUND_HANDLE if sound.playing => i32::from(sound.handle),
                SOUND_HANDLE => NO_HANDLE,
                SOUND_GAIN => i32::from(sound.gain),
                SOUND_LOCAL => i32::from(sound.playing && sound.local),
                _ => NOTHING,
            },
            SPACE_SYNTH if !sound.playing || kind != Some((value.family(), value.variant())) => NOTHING,
            SPACE_SYNTH if matches!(value.class(), CLASS_ENVELOPE_STAGE | CLASS_ENVELOPE_LEVEL | CLASS_VOICES) => metered(),
            SPACE_SYNTH => device.map_or(NOTHING, |device| self.heard.device_script(channel, device, value.part(), value.class(), value.d)),
            _ => NOTHING,
        }
    }

    /// The open page's watch list as the sound helper is to meter it: the
    /// rule table's slots, then the scripts' (section 3.5.7: "the page's
    /// one watch list, which carries the rule table's and the scripts'
    /// together and is held to that bound whole"). Each request the rules
    /// produced is given the scripts' slots, and a change of the scripts'
    /// lists is told for the open page by itself.
    pub(super) fn merge_script_watch(&mut self, produced: &mut Vec<FromDecoder>) {
        let mut told = false;
        for message in produced.iter_mut() {
            if let FromDecoder::RulesOpen(open) = message {
                self.script_audio.table = Some(open.clone());
                self.extend_watch(open);
                told = true;
            }
        }
        if !told && self.script_audio.changed {
            let Some(page) = self.rules.open() else { return };
            produced.push(FromDecoder::RulesOpen(self.scripts_open(page)));
        }
        self.script_audio.changed = false;
    }

    /// The request that tells the scripts' changed watch list for `page`
    /// by itself: the table's last request for the page with the scripts'
    /// slots after its own, or with no table a request of generation 0
    /// that asks for no input (RULE-50) and carries their slots alone
    /// (DEC-8053).
    fn scripts_open(&mut self, page: PageSub) -> RulesOpen {
        let mut open = self.script_audio.table.clone().filter(|table| table.page == page).unwrap_or(RulesOpen {
            page,
            generation: 0,
            interest: 0,
            watch: Vec::new(),
            wheel: Vec::new(),
            keys: Vec::new(),
        });
        self.extend_watch(&mut open);
        open
    }

    /// Gives `open`, the table's request, the scripts' metered slots after
    /// its own, as many as the bound leaves.
    fn extend_watch(&mut self, open: &mut RulesOpen) {
        let room = MAX_WATCHED.saturating_sub(open.watch.len());
        let slots = self.scripts_watch(room);
        open.watch.extend_from_slice(&slots);
    }

    /// The scripts' metered slots, at most `room`, as they are told to
    /// the sound helper; a list unlike the last told drops the values
    /// metered for that one.
    fn scripts_watch(&mut self, room: usize) -> Vec<WatchSlot> {
        let slots = self.script_audio.metered_slots(room);
        if slots != self.script_audio.told {
            self.script_audio.metered.clear();
        }
        self.script_audio.told.clone_from(&slots);
        slots
    }

    /// For a host that evaluates no rule table, the standalone runner
    /// (REQ-8058 part 1, TODO-8055): when the scripts' watch lists
    /// changed, the message the decoder's rule step would tell the trusted
    /// core for `page`, made by the same code as
    /// [`Self::merge_script_watch`]'s, so that the runner writes and
    /// reads what the browser's decoder writes; else `None`. The sound
    /// helper's report of it comes back as the trusted core gives it,
    /// `ToDecoder::Metered`, through [`Engine::rule_message`].
    pub fn script_watch_told(&mut self, page: PageSub) -> Option<FromDecoder> {
        if !core::mem::take(&mut self.script_audio.changed) {
            return None;
        }
        Some(FromDecoder::RulesOpen(self.scripts_open(page)))
    }

    /// Splits the sound helper's metered report of the merged list: the
    /// table's values, which its evaluator takes, and the scripts'.
    pub(super) fn split_metered<'a>(&mut self, values: &'a [u8]) -> &'a [u8] {
        let scripts = self.script_audio.told.len();
        let table = values.len().saturating_sub(scripts);
        let (own, theirs) = values.split_at(table);
        if theirs.len() == scripts {
            self.script_audio.metered = theirs.to_vec();
        }
        own
    }

    /// Whether the scripts' watch lists changed and are still to be told.
    pub(super) fn script_watch_changed(&self) -> bool {
        self.script_audio.changed
    }
}
