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

use neoteletext_audio::port::{LocalStart, SoundId, VoiceSink};
use neoteletext_audio::record::{Control, Operation as ControlOperation};
use neoteletext_audio::{CHANNELS, DUCK_PERCENT, MOST_LOCAL_SOUNDS};
use neoteletext_audio_instruments::midi::block::{Events, Read};
use neoteletext_audio_instruments::midi::{ChannelMessage, Message};
use neoteletext_audio_instruments::watch;
use neoteletext_rules::table::{
    CLASS_ENVELOPE_LEVEL, CLASS_ENVELOPE_STAGE, CLASS_VOICES, SOUND_GAIN, SOUND_HANDLE, SOUND_LEVEL, SOUND_LOCAL, SOUND_PLAYING, SPACE_SOUND, SPACE_SYNTH,
    Value, WatchSlot as TableSlot,
};
use protocol::audio::{Audio, MAX_WATCH_SLOTS, WatchSlot};
use protocol::decoder::FromDecoder;
use protocol::rules::RulesOpen;
use protocol::script::batch::{SoundOperation, WatchItem, WatchTarget};
use protocol::script::{AudioValues, ContextId, Refusal, SoundReport};

use super::Engine;
use crate::voice_sink::Outbox;

/// The effects' codec codes (effects.md EFX-1, the engine's DEC-7769 item
/// 4): an effect is no instrument, so it is not counted against
/// [`MOST_LOCAL_SOUNDS`] (EFX-9).
const EFFECT_CODES: core::ops::RangeInclusive<u8> = 22..=24;
/// The synth6581 family's code: its option byte is its clock (S6581-39).
const SYNTH6581: u8 = neoteletext_audio::Codec::Synth6581.code();
/// synth8's code: its option byte is its key mode (synth8.md).
const SYNTH8: u8 = neoteletext_audio::Codec::Synth8.code();
/// A watched value with nothing to read: none playing, another kind's
/// sound, or a local id no longer live (section 3.5.7, as RULE-27 reads).
const NOTHING: i32 = 0;
/// What RULE-27 reads of the handle of a channel that plays nothing.
const NO_HANDLE: i32 = -1;
/// The contexts, in the order their watch lists are metered.
const CONTEXT_ORDER: [ContextId; 2] = [ContextId::Page, ContextId::Channel];
const _: () = assert!(CONTEXT_ORDER.len() == protocol::script::batch::MAX_WATCH_LISTS);

/// A local sound a script started, on the audio channel it plays on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScriptLocal {
    /// The script host's local id, unique in its container.
    id: u16,
    /// The family's code and variant, by which each message is checked.
    code: u8,
    variant: u8,
}

/// The scripts' sound state the decoder keeps.
#[derive(Debug, Default)]
pub struct ScriptSound {
    /// The local sound a script started on each audio channel, while it
    /// is the one there.
    on_channel: [Option<ScriptLocal>; CHANNELS as usize],
    /// Whether a script last played on each audio channel, so that a
    /// refusal there is a script's to hear of.
    played: [bool; CHANNELS as usize],
    /// Each context's watch list, at most `MAX_WATCHED` items, by
    /// [`CONTEXT_ORDER`].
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

/// Whether `code` is an effect's.
fn is_effect(code: u8) -> bool {
    EFFECT_CODES.contains(&code)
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
fn option_allowed(code: u8, option: u8) -> bool {
    use neoteletext_audio_instruments::synth8::interface::KEY_MODE_SPLIT;
    use neoteletext_audio_instruments::synth6581::interface::CLOCK_NTSC;
    match code {
        SYNTH6581 => option <= CLOCK_NTSC,
        SYNTH8 => option <= KEY_MODE_SPLIT,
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

impl ScriptSound {
    /// The audio channel of the live local sound `id`, and the sound.
    fn find(&self, id: u16) -> Option<(u8, ScriptLocal)> {
        (0_u8..).zip(&self.on_channel).find_map(|(channel, local)| local.filter(|local| local.id == id).map(|local| (channel, local)))
    }

    fn slot(&mut self, channel: u8) -> Option<&mut Option<ScriptLocal>> {
        self.on_channel.get_mut(usize::from(channel))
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

    /// Something of the view's sound on `channel` was refused after it
    /// left (section 3.5.9): a script is told when its local sound, or
    /// what it played, is there. A start refused ends the local sound.
    pub fn refused(&mut self, channel: u8, what: Refusal) {
        let local = self.on_channel.get(usize::from(channel)).copied().flatten();
        let played = self.played.get(usize::from(channel)).copied().unwrap_or(false);
        if local.is_none() && !played {
            return;
        }
        if what == Refusal::Start
            && let Some(slot) = self.slot(channel)
        {
            *slot = None;
        }
        // One report of each kind a channel waits for the step.
        let report = SoundReport::Refused { channel, local: local.map_or(0, |local| local.id), what };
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
    /// many as `room` leaves.
    fn metered_slots(&self, room: usize) -> Vec<WatchSlot> {
        let mut slots: Vec<WatchSlot> = Vec::new();
        for item in self.watches.iter().flatten() {
            let Some(value) = self.value_of(item) else { continue };
            if let Some(slot) = TableSlot::of(&value).map(|slot| WatchSlot { channel: slot.channel, kind: slot.kind, part: slot.part })
                && !slots.contains(&slot)
                && slots.len() < room
            {
                slots.push(slot);
            }
        }
        slots
    }

    /// RULE-44's value an item names: of a channel as the script gave
    /// it, of a live local sound on the channel it plays on, its family
    /// and variant written here (the script host leaves them out, since a
    /// local sound's kind is the decoder's to know).
    fn value_of(&self, item: &WatchItem) -> Option<Value> {
        let (channel, b) = match item.target {
            WatchTarget::Channel(channel) => (channel, item.b),
            WatchTarget::Local(id) => {
                let (channel, local) = self.find(id)?;
                let b = if item.space == SPACE_SYNTH { u16::from(local.code) << u8::BITS | u16::from(local.variant) } else { item.b };
                (channel, b)
            }
        };
        Some(Value { space: item.space, a: channel, b, c: item.c, d: item.d })
    }

    /// The newest metered value of `slot`, 0 before any.
    fn metered_value(&self, slot: WatchSlot) -> i32 {
        self.told.iter().position(|told| *told == slot).and_then(|place| self.metered.get(place)).map_or(NOTHING, |value| i32::from(*value))
    }
}

impl Engine {
    /// The live local sound `id` of a script, and its audio channel: a
    /// sound that a rule, another play or a stop replaced is not.
    fn script_local(&mut self, id: u16) -> Option<(u8, ScriptLocal)> {
        let (channel, local) = self.script_audio.find(id)?;
        let state = self.heard.state(channel);
        if state.local && state.family == local.code && state.variant == local.variant {
            return Some((channel, local));
        }
        if let Some(slot) = self.script_audio.slot(channel) {
            *slot = None;
        }
        None
    }

    /// Sends `audio`, when the trusted core's reader takes it: one it
    /// refused would end this decoder.
    fn script_send(&mut self, audio: Audio) {
        let message = FromDecoder::Audio(audio);
        if protocol::decoder::write_to_core(&mut std::io::sink(), &message).is_ok()
            && let FromDecoder::Audio(audio) = message
        {
            self.sounds.push(audio);
        }
    }

    /// Carries out a batch's sound operations for the open page `page`
    /// (section 3.5): a play, a stop or a gain as a CONTROL record of the
    /// channel's for its page is carried out; a local start, a message to
    /// a local sound and its stop as a page's local sound's are; a watch
    /// list kept for the steps. An operation the audio profile or the
    /// family's interface would refuse is dropped.
    ///
    /// `generation` gives the generation a handle's sound has: a script's
    /// own loaded sound's is the one the decoder gave it.
    pub fn script_sound(&mut self, page: u16, operations: &[SoundOperation], generation: &dyn Fn(u8) -> u16) {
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
                &SoundOperation::Play { channel, sound, gain, flags, fade_ms, duck, local, .. } => {
                    let flags = super::script::play_flags(flags);
                    let command = control(channel, ControlOperation::Play, sound, gain, fade_ms, flags, duck);
                    let before = self.sounds.len();
                    self.audio.rule_command(&command, &mut Outbox::new(&mut self.sounds, &mut self.heard));
                    // A play after the current one of the same instrument
                    // sound goes on in the stream the sink plays, and the
                    // sink is told nothing (the engine's Begun::Continued).
                    let continued = flags & neoteletext_audio::record::FLAG_AFTER_CURRENT != 0 && self.sound_page == Some(page);
                    let began = continued || self.sounds.get(before..).is_some_and(|told| told.iter().any(|audio| begins_on(audio, channel)));
                    // A sound file's local sound, started with its banks,
                    // is the script's to send messages to.
                    let state = self.heard.state(channel);
                    let started = (local != 0 && state.local).then_some(ScriptLocal { id: local, code: state.family, variant: state.variant });
                    if let Some(slot) = self.script_audio.slot(channel) {
                        *slot = started;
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
                    if !began {
                        self.script_audio.refused(channel, Refusal::Start);
                        let why = if self.sound_page == Some(page) {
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
                &SoundOperation::Stop { channel, fade_ms } => {
                    self.audio
                        .rule_command(&control(channel, ControlOperation::Stop, 0, 0, fade_ms, 0, 0), &mut Outbox::new(&mut self.sounds, &mut self.heard));
                    if let Some(slot) = self.script_audio.slot(channel) {
                        *slot = None;
                    }
                }
                &SoundOperation::Gain { channel, gain, fade_ms } => {
                    self.audio
                        .rule_command(&control(channel, ControlOperation::Gain, 0, gain, fade_ms, 0, 0), &mut Outbox::new(&mut self.sounds, &mut self.heard));
                }
                SoundOperation::LocalStart { .. } => self.script_local_start(operation),
                &SoundOperation::Midi { local, status, data1, data2 } => {
                    let Some((channel, sound)) = self.script_local(local) else { continue };
                    let message = Message::Channel(ChannelMessage { status, data1, data2 });
                    if watch::accepts(sound.code, sound.variant, &message) {
                        self.heard.midi(channel, status, data1, data2);
                        self.script_send(Audio::LocalMidi { channel, status, data1, data2 });
                    }
                }
                SoundOperation::SystemExclusive { local, bytes } => {
                    let Some((channel, sound)) = self.script_local(*local) else { continue };
                    if watch::accepts(sound.code, sound.variant, &Message::SystemExclusive(bytes)) {
                        self.heard.system_exclusive(channel, bytes);
                        self.script_send(Audio::LocalSystemExclusive { channel, bytes: bytes.clone() });
                    }
                }
                &SoundOperation::LocalStop { local, fade_ms } => {
                    let Some((channel, _)) = self.script_local(local) else { continue };
                    Outbox::new(&mut self.sounds, &mut self.heard).stop(channel, fade_ms);
                    if let Some(slot) = self.script_audio.slot(channel) {
                        *slot = None;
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
    }

    /// A script's local start (section 3.5.2; N3): checked again against
    /// the family (its code and variant, its option, its setup block's
    /// every message) and against the instruments that play at once
    /// (`MOST_LOCAL_SOUNDS`, effects not counted, EFX-9), then started as
    /// a page's local sound is, its tracker fed its setup (RULE-30). A
    /// start refused here is told as one the instrument process refused.
    fn script_local_start(&mut self, operation: &SoundOperation) {
        let SoundOperation::LocalStart { local, channel, code, variant, gain, fade_ms, duck, option, split, setup, .. } = operation else { return };
        let (local, channel, code, variant) = (*local, *channel, *code, *variant);
        let instruments = (0_u8..CHANNELS)
            .filter(|other| *other != channel)
            .filter(|other| {
                let state = self.heard.state(*other);
                state.local && !is_effect(state.family)
            })
            .count();
        let made = watch::fields(code, variant).is_some()
            && option_allowed(code, *option)
            && setup_accepted(code, variant, setup)
            && (is_effect(code) || instruments < MOST_LOCAL_SOUNDS);
        let Some(&duck_percent) = DUCK_PERCENT.get(usize::from(*duck)).filter(|_| made) else {
            if let Some(slot) = self.script_audio.slot(channel) {
                *slot = Some(ScriptLocal { id: local, code, variant });
            }
            self.script_audio.refused(channel, Refusal::Start);
            return;
        };
        let start = LocalStart {
            sound: SoundId { handle: 0, generation: 0 },
            family: code,
            variant,
            option: *option,
            split: *split,
            gain: *gain,
            fade_ms: *fade_ms,
            duck_percent,
            setup,
        };
        let before = self.sounds.len();
        Outbox::new(&mut self.sounds, &mut self.heard).local(channel, start);
        if let Some(slot) = self.script_audio.slot(channel) {
            *slot = Some(ScriptLocal { id: local, code, variant });
        }
        if let Some(played) = self.script_audio.played.get_mut(usize::from(channel)) {
            *played = true;
        }
        // A start the trusted core's reader would refuse is not sent
        // (`Outbox::local`): it is told as refused.
        if self.sounds.len() == before {
            self.script_audio.refused(channel, Refusal::Start);
        }
    }

    /// The scripts stopped for good (section 3.5.1): every audio channel a
    /// script played or started a local sound on is stopped, as a
    /// context's end stops it, and nothing of theirs is watched or kept.
    pub fn script_sound_stopped(&mut self) {
        for channel in 0..CHANNELS {
            let index = usize::from(channel);
            let played = self.script_audio.played.get(index).copied().unwrap_or(false);
            let local = self.script_audio.on_channel.get(index).copied().flatten().is_some();
            if played || local {
                self.script_control(channel, ControlOperation::Stop, 0, 0, 0, 0, None);
            }
        }
        self.script_audio.forget();
    }

    /// The scripts' sound state, for their sound keeper and their steps.
    pub fn script_sound_state(&mut self) -> &mut ScriptSound {
        &mut self.script_audio
    }

    /// The values a context's watch list reads now (section 3.5.7), in its
    /// order, or `None` for a context that watches nothing.
    #[must_use]
    pub fn script_audio_values(&self, context: ContextId) -> Option<AudioValues> {
        let items = self.script_audio.watches.get(context_place(context)).filter(|items| !items.is_empty())?;
        let values = items.iter().map(|item| self.script_watched(item)).collect();
        Some(AudioValues { context, values })
    }

    /// One watched value, as the page's rules would read it (RULE-27,
    /// RULE-28): the decoder's own state of the channel, the tracker of
    /// the local sound, or the sound helper's newest metered report.
    fn script_watched(&self, item: &WatchItem) -> i32 {
        let Some(value) = self.script_audio.value_of(item) else { return NOTHING };
        let channel = value.a;
        let sound = self.heard.read(channel);
        let metered = || {
            TableSlot::of(&value).map_or(NOTHING, |slot| self.script_audio.metered_value(WatchSlot { channel: slot.channel, kind: slot.kind, part: slot.part }))
        };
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
            SPACE_SYNTH if !sound.playing || sound.family != value.family() || sound.variant != value.variant() => NOTHING,
            SPACE_SYNTH if matches!(value.class(), CLASS_ENVELOPE_STAGE | CLASS_ENVELOPE_LEVEL | CLASS_VOICES) => metered(),
            SPACE_SYNTH => self.heard.synth(channel, value.part(), value.class(), value.d),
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
            let mut open = self.script_audio.table.clone().filter(|table| table.page == page).unwrap_or(RulesOpen {
                page,
                generation: 0,
                interest: 0,
                watch: Vec::new(),
                wheel: Vec::new(),
                keys: Vec::new(),
            });
            self.extend_watch(&mut open);
            produced.push(FromDecoder::RulesOpen(open));
        }
        self.script_audio.changed = false;
    }

    /// Gives `open`, the table's request, the scripts' metered slots after
    /// its own, as many as the bound leaves.
    fn extend_watch(&mut self, open: &mut RulesOpen) {
        let room = MAX_WATCH_SLOTS.saturating_sub(open.watch.len());
        let slots = self.script_audio.metered_slots(room);
        if slots != self.script_audio.told {
            self.script_audio.metered.clear();
        }
        open.watch.extend_from_slice(&slots);
        self.script_audio.told = slots;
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
