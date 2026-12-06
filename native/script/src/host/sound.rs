//! Version 3's sound (script-api.md section 3.5; rdm DEC-7830, TODO-7831):
//! operations 22 to 24 and 30 to 39 of section 10.2.
//!
//! Every message a script sends a local sound is checked here, at the
//! call, by the engine's own interface of the family
//! (`watch::accepts`), every patch by the family's own patch check
//! (`inline::patch_messages`, MIDI-63), every effect setting by the
//! effect's own table (`effects::interface::set_messages`), and ASID's
//! register data is written by the chip's own encoder
//! (`synth6581::interface::RegisterData`). The decoder checks all of it
//! again before it leaves (section 2.3 item 2). The one rate bound is the
//! trusted core's `SOUND_COMMAND_BUDGET` a step (section 3.5.1).
//!
//! What every device shares is here: channels, local ids, starts, watched
//! values and the budget. What is particular to a device is the engine's
//! interface module of its family, reached through the kind's code and
//! variant, so that no device's surface is flattened here (DEC-7880).

use neoteletext_audio_instruments::effects::interface as effect;
use neoteletext_audio_instruments::inline;
use neoteletext_audio_instruments::midi::block::{BlockWriter, WriteError};
use neoteletext_audio_instruments::midi::{CHANNEL_MASK, ChannelMessage, Message, status};
use neoteletext_audio_instruments::synth8::interface::KEY_MODE_SPLIT;
use neoteletext_audio_instruments::synth6581::interface::{CLOCK_NTSC, MOST_MESSAGE_BYTES, REGISTER_IDS, RegisterData};
use neoteletext_audio_instruments::watch;
use neoteletext_core::types::SoundName;
use neoteletext_rules::table::{CLASS_BEND, SOUND_LOCAL, SOUND_PLAYING, SPACE_SOUND, SPACE_SYNTH};
use protocol::script::batch::{MIDI_KIND_MASK, MIDI_STATUSES, SoundOperation, WatchItem, WatchTarget};
use protocol::script::sound::{
    LoadOutcome, MAX_SOUND_LOADS_IN_FLIGHT, MAX_STREAM_MILLISECONDS, PLAY_AFTER, PLAY_LOOP, SCRIPT_SOUND_HANDLES, SCRIPT_STREAM_HANDLE, STREAM_PAUSED,
    StreamControl, StreamState,
};
use protocol::script::{ContextId, Refusal, SoundReport};

use super::{Host, Ints, Payload, Reply, range, type_error, within};
use crate::limits::{
    AUDIO_CHANNELS, CONTEXTS, MAX_DUCK, MAX_FADE_MS, MAX_GAIN, MAX_MIDI_DATA, MAX_PENDING_NOTES, MAX_SOUND_NUMBER, MAX_TIMER_TICKS, MAX_WATCHED, MIDI_CHANNELS,
    MIN_FADE_MS, MOST_LOCAL_SOUNDS, MOST_SYSTEM_EXCLUSIVE_BYTES, SOUND_COMMAND_BUDGET,
};
use crate::link::Context as _;
use crate::ops::Op;

/// One kind a script may start or be given (section 3.5.3): its name as
/// the program protocol names it (`server.md` SRV-3), its family's codec
/// code and variant, and its family document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kind {
    /// The kind's name.
    pub name: &'static str,
    /// The codec code, which is also the family code.
    pub code: u8,
    /// The variant within the family.
    pub variant: u8,
    /// The family document, under neoteletext-common's `docs/`.
    pub document: &'static str,
}

/// Every kind of section 3.5.3's table, in its order.
pub const KINDS: [Kind; 16] = [
    Kind { name: "synth6581", code: 12, variant: 0, document: "audio/synth6581-synth8580.md" },
    Kind { name: "synth8580", code: 12, variant: 1, document: "audio/synth6581-synth8580.md" },
    Kind { name: "synth7", code: 13, variant: 0, document: "audio/synth7.md" },
    Kind { name: "synth106", code: 14, variant: 0, document: "audio/synth106-synth60.md" },
    Kind { name: "synth60", code: 14, variant: 1, document: "audio/synth106-synth60.md" },
    Kind { name: "synthd", code: 15, variant: 0, document: "audio/synthd.md" },
    Kind { name: "synth53", code: 16, variant: 0, document: "audio/synth53-synth52-synth51.md" },
    Kind { name: "synth52", code: 16, variant: 1, document: "audio/synth53-synth52-synth51.md" },
    Kind { name: "synth51", code: 16, variant: 2, document: "audio/synth53-synth52-synth51.md" },
    Kind { name: "synth8", code: 17, variant: 0, document: "audio/synth8.md" },
    Kind { name: "synth80", code: 18, variant: 0, document: "audio/synth80.md" },
    Kind { name: "synth303", code: 20, variant: 0, document: "audio/synth303.md" },
    Kind { name: "synth808", code: 21, variant: 0, document: "audio/synth808.md" },
    Kind { name: "tapeecho", code: 22, variant: 0, document: "audio/tapeecho.md" },
    Kind { name: "hallreverb", code: 23, variant: 0, document: "audio/hallreverb.md" },
    Kind { name: "bandvocoder", code: 24, variant: 0, document: "audio/bandvocoder.md" },
];

/// The synth6581 family's code: its option byte is its clock (S6581-39).
const SYNTH6581: u8 = neoteletext_audio::Codec::Synth6581.code();
/// synth8's code: its option byte is its key mode, with a split key.
const SYNTH8: u8 = neoteletext_audio::Codec::Synth8.code();
/// The effects' codes (effects.md EFX-1): effects are not counted against
/// [`MOST_LOCAL_SOUNDS`] (EFX-9).
const EFFECT_CODES: core::ops::RangeInclusive<u8> = 22..=24;

/// What a note's off carries as its release velocity: MIDI 1.0's value
/// for a sender without one, which `noteOff`'s default also is.
const NOTE_OFF_VELOCITY: u8 = 64;
/// The most bytes of a register write payload: each of ASID's register
/// IDs once, as an ID and a value (S6581-11).
const MOST_REGISTER_PAIRS: usize = REGISTER_IDS;

/// The forms operation 23 takes (DEC-7854's record of this build): the
/// engine encodes each, so that its checks are the family's own.
const FORM_SYSTEM_EXCLUSIVE: i32 = 0;
/// A patch in the family's patch form (MIDI-54) for one MIDI channel.
const FORM_PATCH: i32 = 1;
/// ASID register writes, as pairs of ID and value.
const FORM_REGISTERS: i32 = 2;
/// An effect's setting by its field number and value.
const FORM_SETTING: i32 = 3;

/// The entries of a start's setup list, which the host encodes into the
/// setup block (operation 32's payload).
const SETUP_PATCH: u8 = 1;
const SETUP_CONTROL: u8 = 2;
const SETUP_SETTING: u8 = 3;
const SETUP_REGISTERS: u8 = 4;

/// The ints a watched item takes in operation 24's list: its target, its
/// number, and RULE-44's space, `a`, `b`, `c` and `d`.
const WATCH_ITEM_INTS: usize = 7;
/// Operation 24's targets.
const WATCH_CHANNEL: i32 = 0;
const WATCH_LOCAL: i32 = 1;

/// A sound of a load, as the decoder reported it (N6): what `play` of its
/// handle starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LoadedKind {
    pub handle: u8,
    pub code: u8,
    pub variant: u8,
    pub local: bool,
}

/// A local sound a context started or played: its id, unique in the
/// container while it lives, its channel and its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScriptLocal {
    id: u16,
    context: ContextId,
    channel: u8,
    code: u8,
    variant: u8,
    /// Started before sound was allowed: its start waits in
    /// [`ScriptAudio::deferred`] (section 3.5.1).
    deferred: bool,
}

/// A note waiting for its note off.
#[derive(Debug, Clone, Copy)]
pub(super) struct PendingNote {
    /// The presentation tick its note off falls due at.
    pub due: u64,
    local: u16,
    /// The note off's status, with the MIDI channel.
    status: u8,
    key: u8,
    pub context: ContextId,
}

/// One context's watch list and its values (section 3.5.7).
#[derive(Debug, Default)]
struct Watching {
    items: Vec<WatchItem>,
    /// The list changed and is still to be sent.
    changed: bool,
    /// The values the last step carried, in the list's order.
    values: Vec<i32>,
}

/// The container's sound state of version 3.
#[derive(Debug, Default)]
pub(super) struct ScriptAudio {
    locals: Vec<ScriptLocal>,
    last_local: u16,
    /// Starts asked before sound was allowed, sent when it is.
    deferred: Vec<SoundOperation>,
    watching: [Watching; CONTEXTS],
    pub pending_notes: Vec<PendingNote>,
}

/// What a checked call sends, and what it changes here when it is sent.
struct Planned {
    operations: Vec<SoundOperation>,
    reply: Reply,
    /// A local sound it makes.
    made: Option<ScriptLocal>,
    /// A note off it leaves waiting.
    note: Option<PendingNote>,
    /// Whether it sounds, so that before the viewer's first press it does
    /// nothing (section 3.5.1).
    sounds: bool,
    /// A local sound whose start never left, which it ends here and
    /// nowhere else, so that a call refused after it was planned changes
    /// nothing.
    ends: Option<u16>,
}

impl Planned {
    fn one(operation: SoundOperation, sounds: bool) -> Self {
        Self { operations: vec![operation], reply: Reply::Undefined, made: None, note: None, sounds, ends: None }
    }
}

/// The bytes a sound operation is counted as costing in a batch.
pub(super) fn operation_bytes(operation: &SoundOperation) -> usize {
    let heap = match operation {
        SoundOperation::LocalStart { setup, .. } => setup.len(),
        SoundOperation::SystemExclusive { bytes, .. } => bytes.len(),
        SoundOperation::Watch { items, .. } => items.len().saturating_mul(size_of::<WatchItem>()),
        _ => 0,
    };
    size_of::<SoundOperation>().saturating_add(heap)
}

/// A payload of bytes, or none.
fn bytes_of(payload: Payload<'_>) -> Result<&[u8], Reply> {
    match payload {
        Payload::Bytes(bytes) => Ok(bytes),
        Payload::None => Ok(&[]),
        _ => Err(type_error("this operation's payload is bytes")),
    }
}

/// A fade in milliseconds, or the `RangeError` naming its bounds.
fn fade_of(value: i32) -> Result<u16, Reply> {
    if !(MIN_FADE_MS..=MAX_FADE_MS).contains(&value) {
        return Err(range("MAX_FADE_MS", &format!("a fade is {MIN_FADE_MS} to {MAX_FADE_MS} milliseconds, not {value}")));
    }
    u16::try_from(value).map_err(|_| range("MAX_FADE_MS", "a fade"))
}

/// A MIDI channel 1 to 16 as the status byte's low four bits.
fn midi_channel(value: i32) -> Result<u8, Reply> {
    let channel = within(value, 1, MIDI_CHANNELS, "MIDI_CHANNELS", "a MIDI channel")?;
    Ok(channel.saturating_sub(1) & CHANNEL_MASK)
}

/// Whether `code` is an effect's.
fn is_effect(code: u8) -> bool {
    EFFECT_CODES.contains(&code)
}

/// The kind of `code` and `variant`, if a script may start it.
fn kind_of(code: u8, variant: u8) -> Option<&'static Kind> {
    KINDS.iter().find(|kind| kind.code == code && kind.variant == variant)
}

/// Why a block could not hold a setup's message, as the bound it names.
fn block_error(error: WriteError) -> Reply {
    match error {
        WriteError::TooManyEvents => range("MOST_EVENTS", "a setup holds too many messages for one block"),
        WriteError::Full => range("MOST_BLOCK_BYTES", "a setup holds more than one block's bytes"),
        _ => type_error("a setup's message cannot be carried in a block"),
    }
}

/// ASID register data from `pairs` of ID and value, as the bytes after
/// its `0xF0`: the chip's own encoder (S6581-10 to S6581-13).
fn register_message(pairs: &[u8]) -> Result<Vec<u8>, Reply> {
    let (whole, rest) = pairs.as_chunks::<2>();
    if whole.is_empty() || !rest.is_empty() || whole.len() > MOST_REGISTER_PAIRS {
        return Err(type_error("register writes are pairs of an ID and a value, each ID at most once"));
    }
    let mut data = RegisterData::empty();
    for &[id, value] in whole {
        if usize::from(id) >= REGISTER_IDS {
            return Err(range("REGISTER_IDS", &format!("an ASID register ID is 0 to {}, not {id}", REGISTER_IDS.saturating_sub(1))));
        }
        if data.has(id) {
            return Err(type_error("an ASID register ID is written at most once a message"));
        }
        data.set(id, value);
    }
    let mut out = [0_u8; MOST_MESSAGE_BYTES];
    let length = data.write_midi(&mut out);
    // The message from its `0xF0` on; a script's carries what follows it.
    Ok(out.get(1..length).map(<[u8]>::to_vec).unwrap_or_default())
}

/// The messages a family's patch stands for, each checked by the
/// family's own patch check (MIDI-63), as owned messages.
fn patch_of(code: u8, variant: u8, bytes: &[u8], channel: u8) -> Result<Vec<Owned>, Reply> {
    let mut messages = Vec::new();
    inline::patch_messages(code, variant, bytes, channel, &mut |message| messages.push(Owned::of(&message))).map_err(|refused| match refused {
        inline::Refused::NoPatch => type_error("this kind has no patch on that channel"),
        inline::Refused::Patch => type_error("the family's patch check refused the patch"),
    })?;
    Ok(messages)
}

/// An effect's setting as its messages (EFX-13): one control change, or
/// the tape echo's time pair; `starting` for the setup block, which alone
/// sets the tape length (TE-3).
fn setting_of(code: u8, number: u16, value: i32, starting: bool) -> Result<Vec<Owned>, Reply> {
    let settings = effect::settings(code);
    let setting = settings.get(usize::from(number)).ok_or_else(|| type_error("the effect has no setting of that number"))?;
    if !starting && !setting.settable_after_start() {
        return Err(type_error("that setting is set only at the start"));
    }
    let (messages, count) =
        effect::set_messages(code, number, value).ok_or_else(|| range("FIELD_RANGE", "a setting's value is within its field's least and greatest"))?;
    Ok(messages.iter().take(count).map(|message| Owned::Channel(*message)).collect())
}

/// A message held: a channel voice message or a system exclusive message
/// after its `0xF0`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Owned {
    Channel(ChannelMessage),
    SystemExclusive(Vec<u8>),
}

impl Owned {
    fn of(message: &Message<'_>) -> Self {
        match message {
            Message::Channel(channel) => Self::Channel(*channel),
            Message::SystemExclusive(bytes) => Self::SystemExclusive(bytes.to_vec()),
        }
    }

    fn message(&self) -> Message<'_> {
        match self {
            Self::Channel(channel) => Message::Channel(*channel),
            Self::SystemExclusive(bytes) => Message::SystemExclusive(bytes),
        }
    }

    fn operation(self, local: u16) -> SoundOperation {
        match self {
            Self::Channel(ChannelMessage { status, data1, data2 }) => SoundOperation::Midi { local, status, data1, data2 },
            Self::SystemExclusive(bytes) => SoundOperation::SystemExclusive { local, bytes },
        }
    }
}

/// A cursor over a setup list's bytes.
struct SetupReader<'a> {
    rest: &'a [u8],
}

impl SetupReader<'_> {
    fn byte(&mut self) -> Result<u8, Reply> {
        let (&first, rest) = self.rest.split_first().ok_or_else(|| type_error("a start's setup list ends inside an entry"))?;
        self.rest = rest;
        Ok(first)
    }

    fn take(&mut self, length: usize) -> Result<&[u8], Reply> {
        if length > self.rest.len() {
            return Err(type_error("a start's setup list ends inside an entry"));
        }
        let (taken, rest) = self.rest.split_at(length);
        self.rest = rest;
        Ok(taken)
    }
}

/// A start's setup list as the messages it stands for, in order.
fn setup_messages(code: u8, variant: u8, list: &[u8]) -> Result<Vec<Owned>, Reply> {
    let mut reader = SetupReader { rest: list };
    let mut messages = Vec::new();
    while !reader.rest.is_empty() {
        match reader.byte()? {
            SETUP_PATCH => {
                let channel = reader.byte()?;
                let length = usize::from(u16::from_be_bytes([reader.byte()?, reader.byte()?]));
                let bytes = reader.take(length)?;
                messages.extend(patch_of(code, variant, bytes, channel)?);
            }
            SETUP_CONTROL => {
                let channel = reader.byte()?;
                let (controller, value) = (reader.byte()?, reader.byte()?);
                if channel > CHANNEL_MASK {
                    return Err(type_error("a setup's control is on MIDI channel 1 to 16"));
                }
                messages.push(Owned::Channel(ChannelMessage { status: status::CONTROL_CHANGE | channel, data1: controller, data2: value }));
            }
            SETUP_SETTING => {
                let number = u16::from(reader.byte()?);
                let value = i32::from(u16::from_be_bytes([reader.byte()?, reader.byte()?]));
                if !is_effect(code) {
                    return Err(type_error("only an effect has settings"));
                }
                messages.extend(setting_of(code, number, value, true)?);
            }
            SETUP_REGISTERS => {
                let count = usize::from(reader.byte()?);
                let pairs = reader.take(count.saturating_mul(2))?;
                if code != SYNTH6581 {
                    return Err(type_error("only a chip takes register writes"));
                }
                messages.push(Owned::SystemExclusive(register_message(pairs)?));
            }
            _ => return Err(type_error("a start's setup list holds an entry of no known kind")),
        }
    }
    Ok(messages)
}

impl ScriptAudio {
    /// The budget report's sound entries for `context` (section 3.7):
    /// the items it watches and the instruments it has playing, the
    /// latter counted as the start's `MOST_LOCAL_SOUNDS` check counts them.
    pub(super) fn budget(&self, context: ContextId) -> (usize, usize) {
        let watched = self.watching.get(context.index()).map_or(0, |watching| watching.items.len());
        let instruments = self.locals.iter().filter(|local| local.context == context && !is_effect(local.code)).count();
        (watched, instruments)
    }

    /// The live local sound `id` of `context`.
    fn local(&self, context: ContextId, id: i32) -> Result<ScriptLocal, Reply> {
        let id = u16::try_from(id).ok().filter(|id| *id != 0);
        id.and_then(|id| self.locals.iter().find(|local| local.id == id && local.context == context).copied())
            .ok_or_else(|| type_error("the local sound is no longer live"))
    }

    /// A free local id: the next after the last, never 0 and never one
    /// still live.
    fn next_id(&self) -> u16 {
        let mut id = self.last_local;
        loop {
            id = id.wrapping_add(1).max(1);
            if !self.locals.iter().any(|local| local.id == id) {
                return id;
            }
        }
    }

    /// A channel's sound ends: the local sound on it, any start waiting
    /// for it, and the notes waiting for that sound's note off.
    fn channel_ended(&mut self, channel: u8) {
        let ended: Vec<u16> = self.locals.iter().filter(|local| local.channel == channel).map(|local| local.id).collect();
        self.locals.retain(|local| local.channel != channel);
        self.deferred.retain(|operation| !matches!(operation, SoundOperation::LocalStart { channel: on, .. } if *on == channel));
        self.pending_notes.retain(|note| !ended.contains(&note.local));
    }

    /// The local sound `id` ends.
    fn local_ended(&mut self, id: u16) {
        self.locals.retain(|local| local.id != id);
        self.deferred.retain(|operation| !matches!(operation, SoundOperation::LocalStart { local, .. } if *local == id));
        self.pending_notes.retain(|note| note.local != id);
    }

    /// Whether `id` is a start still waiting for sound to be allowed.
    fn is_deferred(&self, id: u16) -> bool {
        self.locals.iter().any(|local| local.id == id && local.deferred)
    }

    /// The bytes held here.
    pub(super) fn held_bytes(&self) -> usize {
        let watching = self.watching.iter().fold(0_usize, |sum, one| {
            sum.saturating_add(one.items.len().saturating_mul(size_of::<WatchItem>())).saturating_add(one.values.len().saturating_mul(size_of::<i32>()))
        });
        self.locals
            .len()
            .saturating_mul(size_of::<ScriptLocal>())
            .saturating_add(self.deferred.iter().map(operation_bytes).fold(0, usize::saturating_add))
            .saturating_add(self.pending_notes.len().saturating_mul(size_of::<PendingNote>()))
            .saturating_add(watching)
    }
}

impl Host {
    /// Operations 22 to 24 and 30 to 39: checked whole, then counted
    /// against the step's `SOUND_COMMAND_BUDGET`, then carried out. One
    /// that fails changes nothing and is not counted.
    pub(super) fn sound_operation(
        &mut self,
        context: ContextId,
        op: Op,
        ints: &Ints<'_>,
        payload: Payload<'_>,
        name: Option<SoundName>,
    ) -> Result<Reply, Reply> {
        // Reading a watched value is no command.
        if op == Op::SOUND_WATCH && payload == Payload::None {
            let [index] = ints.exactly()?;
            let values: &[i32] = self.audio.watching.get(context.index()).map_or(&[], |watching| watching.values.as_slice());
            let value: Option<&i32> = usize::try_from(index).ok().and_then(|index| values.get(index));
            return Ok(Reply::Int(value.copied().unwrap_or(0)));
        }
        let planned = self.plan(context, op, ints, payload, name)?;
        let commands = planned.operations.iter().filter(|operation| operation.is_command()).count();
        if self.sound_step.saturating_add(commands) > SOUND_COMMAND_BUDGET {
            return Err(range("SOUND_COMMAND_BUDGET", "the step's sound commands are spent"));
        }
        let bytes = planned.operations.iter().map(operation_bytes).fold(0_usize, usize::saturating_add);
        self.room(bytes.saturating_add(size_of::<PendingNote>()).saturating_add(size_of::<ScriptLocal>()), bytes)?;
        self.sound_step = self.sound_step.saturating_add(commands);
        Ok(self.commit(context, planned))
    }

    /// Carries out a checked and counted call.
    fn commit(&mut self, context: ContextId, planned: Planned) -> Reply {
        let Planned { operations, reply, made, note, sounds, ends } = planned;
        if let Some(id) = ends {
            self.audio.local_ended(id);
        }
        // A start before sound is allowed waits for it; anything else that
        // sounds does nothing and says so once (section 3.5.1).
        let waits = !self.sound_allowed && operations.iter().any(|operation| matches!(operation, SoundOperation::LocalStart { .. }));
        if !self.sound_allowed && sounds && !waits {
            if !self.sound_refusal_logged {
                self.sound_refusal_logged = true;
                self.log_line(3, Some(context), "sound does nothing until the viewer has pressed a key or the pointer in this tab");
            }
            return if matches!(operations.first(), Some(SoundOperation::Play { .. })) { Reply::Int(0) } else { Reply::Undefined };
        }
        for operation in &operations {
            match *operation {
                SoundOperation::Play { channel, .. } | SoundOperation::LocalStart { channel, .. } => {
                    self.audio.channel_ended(channel);
                    if let Some(held) = self.context_mut(context) {
                        held.played |= 1_u8.checked_shl(u32::from(channel)).unwrap_or(0);
                    }
                }
                SoundOperation::Stop { channel, .. } => self.audio.channel_ended(channel),
                SoundOperation::LocalStop { local, .. } => self.audio.local_ended(local),
                _ => {}
            }
            self.sound_committed(context, operation);
        }
        if let Some(mut local) = made {
            local.deferred = waits;
            self.audio.last_local = local.id;
            self.audio.locals.push(local);
        }
        if let Some(note) = note {
            self.audio.pending_notes.push(note);
        }
        for operation in operations {
            match operation {
                start @ SoundOperation::LocalStart { .. } if waits => self.audio.deferred.push(start),
                other => self.sound.push(other),
            }
        }
        reply
    }

    /// Checks a call whole and plans what it sends.
    #[expect(clippy::too_many_lines, reason = "one arm for each sound operation of section 10.2's table")]
    fn plan(&mut self, context: ContextId, op: Op, ints: &Ints<'_>, payload: Payload<'_>, name: Option<SoundName>) -> Result<Planned, Reply> {
        let channels = AUDIO_CHANNELS.saturating_sub(1);
        let channel_of = |value: i32| within(value, 0, channels, "AUDIO_CHANNELS", "an audio channel");
        if !matches!(op, Op::SYNTH_START | Op::SYNTH_SYSEX | Op::SYNTH_MIDI | Op::SOUND_WATCH | Op::SOUND_LOAD | Op::STREAM_OPEN) && payload != Payload::None {
            return Err(type_error("this sound operation takes no payload"));
        }
        Ok(match op {
            Op::SOUND_GAIN => {
                let [channel, gain, fade] = ints.exactly()?;
                let operation =
                    SoundOperation::Gain { channel: channel_of(channel)?, gain: within(gain, 0, MAX_GAIN, "MAX_GAIN", "a gain")?, fade_ms: fade_of(fade)? };
                Planned::one(operation, false)
            }
            Op::SOUND_PLAY => {
                let [channel, sound, gain, flags, fade, duck] = ints.exactly()?;
                let channel = channel_of(channel)?;
                let sound = within(sound, 1, MAX_SOUND_NUMBER, "MAX_SOUND_NUMBER", "a sound's handle")?;
                let gain = within(gain, 0, MAX_GAIN, "MAX_GAIN", "a gain")?;
                let flags = u8::try_from(flags)
                    .ok()
                    .filter(|flags| flags & !(PLAY_LOOP | PLAY_AFTER) == 0)
                    .ok_or_else(|| type_error("a play's flags are loop 1 and after 2"))?;
                let fade_ms = fade_of(fade)?;
                let duck = within(duck, 0, MAX_DUCK, "MAX_DUCK", "a ducking step")?;
                let held = self.context(context).ok_or_else(|| type_error("no such context"))?;
                let loaded = if SCRIPT_SOUND_HANDLES.contains(&sound) {
                    let found = held.loaded.iter().flat_map(|(_, sounds)| sounds).find(|loaded| loaded.handle == sound).copied();
                    Some(found.ok_or_else(|| type_error("this context holds no loaded sound of that handle"))?)
                } else if held.open.sounds.contains(&sound) && sound != SCRIPT_STREAM_HANDLE {
                    None
                } else {
                    return Err(type_error("the channel announced no such sound, and this context holds no loaded sound of that handle"));
                };
                // A local sound of a load is a local sound of this context
                // (section 3.5.2): its id is the play's answer.
                let made = loaded.filter(|loaded| loaded.local).map(|loaded| ScriptLocal {
                    id: self.audio.next_id(),
                    context,
                    channel,
                    code: loaded.code,
                    variant: loaded.variant,
                    deferred: false,
                });
                let local = made.map_or(0, |made| made.id);
                let operation = SoundOperation::Play { context, channel, sound, gain, flags, fade_ms, duck, local };
                Planned { operations: vec![operation], reply: Reply::Int(i32::from(local)), made, note: None, sounds: true, ends: None }
            }
            Op::SOUND_STOP => {
                let [channel, fade] = ints.exactly()?;
                Planned::one(SoundOperation::Stop { channel: channel_of(channel)?, fade_ms: fade_of(fade)? }, false)
            }
            Op::SYNTH_START => self.plan_start(context, ints, bytes_of(payload)?)?,
            Op::SYNTH_MIDI => {
                let [local, first, data1, data2] = ints.exactly()?;
                let sound = self.audio.local(context, local)?;
                let more = bytes_of(payload)?;
                let (more, rest) = more.as_chunks::<3>();
                if !rest.is_empty() {
                    return Err(type_error("further MIDI messages are three bytes each"));
                }
                // Further messages make one call atomic: a program change
                // after its bank select, or a registered parameter's four
                // controllers, all sent or none (section 3.5.1).
                let mut triples = vec![[first, data1, data2]];
                triples.extend(more.iter().map(|three| three.map(i32::from)));
                let mut operations = Vec::with_capacity(triples.len());
                for [status, data1, data2] in triples {
                    let status = u8::try_from(status)
                        .ok()
                        .filter(|status| MIDI_STATUSES.contains(&(status & MIDI_KIND_MASK)))
                        .ok_or_else(|| type_error("a MIDI message is a note off, note on, control change, program change or pitch bend"))?;
                    let data1 = within(data1, 0, MAX_MIDI_DATA, "MAX_MIDI_DATA", "a MIDI data byte")?;
                    let data2 = within(data2, 0, MAX_MIDI_DATA, "MAX_MIDI_DATA", "a MIDI data byte")?;
                    operations.push(SoundOperation::Midi { local: sound.id, status, data1, data2 });
                }
                // Every message's bytes are checked before any family's rule,
                // so a byte out of range is the same RangeError whichever
                // message of the call holds it.
                for operation in &operations {
                    let SoundOperation::Midi { status, data1, data2, .. } = *operation else { continue };
                    if !watch::accepts(sound.code, sound.variant, &Message::Channel(ChannelMessage { status, data1, data2 })) {
                        return Err(type_error("the family does not take that message (its document lists what it takes)"));
                    }
                }
                Planned { operations, reply: Reply::Undefined, made: None, note: None, sounds: true, ends: None }
            }
            Op::SYNTH_NOTE => {
                let [local, channel, key, velocity, ticks] = ints.exactly()?;
                let sound = self.audio.local(context, local)?;
                let channel = midi_channel(channel)?;
                let key = within(key, 0, MAX_MIDI_DATA, "MAX_MIDI_DATA", "a key")?;
                let velocity = within(velocity, 1, MAX_MIDI_DATA, "MAX_MIDI_DATA", "a note's velocity")?;
                if !(1..=MAX_TIMER_TICKS).contains(&ticks) {
                    return Err(range("MAX_TIMER_TICKS", &format!("a note is held for 1 to {MAX_TIMER_TICKS} ticks")));
                }
                if self.audio.pending_notes.len() >= MAX_PENDING_NOTES {
                    return Err(range("MAX_PENDING_NOTES", "as many notes wait for their note off as may"));
                }
                let on = ChannelMessage { status: status::NOTE_ON | channel, data1: key, data2: velocity };
                let off = ChannelMessage { status: status::NOTE_OFF | channel, data1: key, data2: NOTE_OFF_VELOCITY };
                if !watch::accepts(sound.code, sound.variant, &Message::Channel(on)) || !watch::accepts(sound.code, sound.variant, &Message::Channel(off)) {
                    return Err(type_error("the family takes no note on that channel"));
                }
                let due = self.tick.saturating_add(u64::try_from(ticks).unwrap_or(1));
                Planned {
                    operations: vec![SoundOperation::Midi { local: sound.id, status: on.status, data1: key, data2: velocity }],
                    reply: Reply::Undefined,
                    made: None,
                    note: Some(PendingNote { due, local: sound.id, status: off.status, key, context }),
                    sounds: true,
                    ends: None,
                }
            }
            Op::SYNTH_STOP => {
                let [local, fade] = ints.exactly()?;
                let sound = self.audio.local(context, local)?;
                let fade_ms = fade_of(fade)?;
                if self.audio.is_deferred(sound.id) {
                    // Its start never left: ending it sends nothing.
                    return Ok(Planned { operations: Vec::new(), reply: Reply::Undefined, made: None, note: None, sounds: false, ends: Some(sound.id) });
                }
                Planned::one(SoundOperation::LocalStop { local: sound.id, fade_ms }, false)
            }
            Op::SYNTH_SYSEX => {
                let [local, form, first, second] = ints.exactly()?;
                let sound = self.audio.local(context, local)?;
                let bytes = bytes_of(payload)?;
                let messages = match form {
                    FORM_SYSTEM_EXCLUSIVE => {
                        if !protocol::script::batch::whole_system_exclusive(bytes) {
                            return Err(range(
                                "MOST_SYSTEM_EXCLUSIVE_BYTES",
                                &format!(
                                    "a system exclusive message is 1 to {MOST_SYSTEM_EXCLUSIVE_BYTES} bytes after its 0xF0, the last 0xF7 and every other 0 to 127"
                                ),
                            ));
                        }
                        vec![Owned::SystemExclusive(bytes.to_vec())]
                    }
                    FORM_PATCH => patch_of(sound.code, sound.variant, bytes, midi_channel(first)?)?,
                    FORM_REGISTERS if sound.code == SYNTH6581 => vec![Owned::SystemExclusive(register_message(bytes)?)],
                    FORM_SETTING if is_effect(sound.code) => {
                        let number = u16::try_from(first).map_err(|_| type_error("the effect has no setting of that number"))?;
                        setting_of(sound.code, number, second, false)?
                    }
                    _ => return Err(type_error("this kind takes no message of that form")),
                };
                if !messages.iter().all(|message| watch::accepts(sound.code, sound.variant, &message.message())) {
                    return Err(type_error("the family does not take that message (its document lists what it takes)"));
                }
                Planned {
                    operations: messages.into_iter().map(|message| message.operation(sound.id)).collect(),
                    reply: Reply::Undefined,
                    made: None,
                    note: None,
                    sounds: true,
                    ends: None,
                }
            }
            Op::SOUND_WATCH => {
                let Payload::Ints(list) = payload else { return Err(type_error("a watch list is an Int32Array")) };
                let items = self.watch_list(context, list)?;
                if let Some(watching) = self.audio.watching.get_mut(context.index()) {
                    watching.values = vec![0; items.len()];
                    watching.items = items;
                    watching.changed = true;
                }
                Planned { operations: Vec::new(), reply: Reply::Undefined, made: None, note: None, sounds: false, ends: None }
            }
            _ => self.plan_files(context, op, ints, name)?,
        })
    }

    /// Operation 32: a local start, its setup list encoded by the engine
    /// into the setup block (MIDI-23 at tick 0), every message checked.
    fn plan_start(&self, context: ContextId, ints: &Ints<'_>, list: &[u8]) -> Result<Planned, Reply> {
        let [channel, code, variant, gain, fade, duck, option, split] = ints.exactly()?;
        let channel = within(channel, 0, AUDIO_CHANNELS.saturating_sub(1), "AUDIO_CHANNELS", "an audio channel")?;
        let kind = u8::try_from(code).ok().zip(u8::try_from(variant).ok()).and_then(|(code, variant)| kind_of(code, variant));
        let kind = kind.ok_or_else(|| type_error("no such kind (section 3.5.3)"))?;
        let gain = within(gain, 0, MAX_GAIN, "MAX_GAIN", "a gain")?;
        let fade_ms = fade_of(fade)?;
        let duck = within(duck, 0, MAX_DUCK, "MAX_DUCK", "a ducking step")?;
        let option = match kind.code {
            SYNTH6581 => within(option, 0, i32::from(CLOCK_NTSC), "CLOCK_NTSC", "a chip's clock")?,
            SYNTH8 => within(option, 0, i32::from(KEY_MODE_SPLIT), "KEY_MODE_SPLIT", "synth8's key mode")?,
            _ => within(option, 0, 0, "OPTION", "this kind's option")?,
        };
        let split = if kind.code == SYNTH8 {
            within(split, 0, MAX_MIDI_DATA, "MAX_MIDI_DATA", "a split key")?
        } else {
            within(split, 0, 0, "SPLIT", "this kind's split")?
        };
        // Instruments of this context at once; the one it replaces on
        // its channel is not counted, nor are effects (EFX-9).
        if !is_effect(kind.code) {
            let playing = self.audio.locals.iter().filter(|local| local.context == context && local.channel != channel && !is_effect(local.code)).count();
            if playing >= MOST_LOCAL_SOUNDS {
                return Err(range("MOST_LOCAL_SOUNDS", "as many instruments of this context play as may"));
            }
        }
        let messages = setup_messages(kind.code, kind.variant, list)?;
        let mut buffer = vec![0_u8; crate::limits::MOST_BLOCK_BYTES];
        let mut block = BlockWriter::new(&mut buffer);
        for message in &messages {
            if !watch::accepts(kind.code, kind.variant, &message.message()) {
                return Err(type_error("the family does not take a message of the setup (its document lists what it takes)"));
            }
            block.push(0, &message.message()).map_err(block_error)?;
        }
        let setup = block.bytes().to_vec();
        let id = self.audio.next_id();
        let operation =
            SoundOperation::LocalStart { context, local: id, channel, code: kind.code, variant: kind.variant, gain, fade_ms, duck, option, split, setup };
        let made = ScriptLocal { id, context, channel, code: kind.code, variant: kind.variant, deferred: false };
        Ok(Planned { operations: vec![operation], reply: Reply::Int(i32::from(id)), made: Some(made), note: None, sounds: true, ends: None })
    }

    /// Operation 24's list read whole: at most [`MAX_WATCHED`] items of
    /// RULE-27's and RULE-28's values.
    fn watch_list(&self, context: ContextId, list: &[u8]) -> Result<Vec<WatchItem>, Reply> {
        let (fours, rest) = list.as_chunks::<4>();
        let ints: Vec<i32> = fours.iter().map(|four| i32::from_le_bytes(*four)).collect();
        let (listed, left) = ints.as_chunks::<WATCH_ITEM_INTS>();
        if !rest.is_empty() || !left.is_empty() {
            return Err(type_error("a watch list is seven whole numbers an item"));
        }
        if listed.len() > MAX_WATCHED {
            return Err(range("MAX_WATCHED", &format!("a context watches at most {MAX_WATCHED} values")));
        }
        let field = |value: i32, what: &str| u16::try_from(value).map_err(|_| type_error(&format!("a watched value's {what} is 0 to 65,535")));
        let mut items = Vec::with_capacity(listed.len());
        for &[target, number, space, _a, b, c, d] in listed {
            let target = match target {
                WATCH_CHANNEL => WatchTarget::Channel(within(number, 0, AUDIO_CHANNELS.saturating_sub(1), "AUDIO_CHANNELS", "an audio channel")?),
                // A local sound that has ended reads 0; another context's
                // live one is not this context's to watch.
                WATCH_LOCAL => {
                    let id = u16::try_from(number).ok().filter(|id| *id != 0).ok_or_else(|| type_error("no such local sound"))?;
                    if self.audio.locals.iter().any(|local| local.id == id && local.context != context) {
                        return Err(type_error("the local sound is another context's"));
                    }
                    WatchTarget::Local(id)
                }
                _ => return Err(type_error("a watched value's target is a channel 0 or a local sound 1")),
            };
            let (b, c, d) = (field(b, "b")?, field(c, "c")?, field(d, "d")?);
            let space = match u8::try_from(space) {
                Ok(SPACE_SOUND) if (SOUND_PLAYING..=SOUND_LOCAL).contains(&b) => SPACE_SOUND,
                Ok(SPACE_SYNTH) if (c & 0xFF) <= u16::from(CLASS_BEND) && (c >> 8) <= u16::from(CHANNEL_MASK) => SPACE_SYNTH,
                _ => return Err(type_error("a watched value is one of RULE-27's or RULE-28's")),
            };
            items.push(WatchItem { target, space, b, c, d });
        }
        Ok(items)
    }

    /// Version 2's operations 36 to 39: loads and streams.
    fn plan_files(&self, context: ContextId, op: Op, ints: &Ints<'_>, name: Option<SoundName>) -> Result<Planned, Reply> {
        let mut planned = match op {
            Op::SOUND_LOAD => {
                let [] = ints.exactly()?;
                let name = name.ok_or_else(|| type_error("a load names a sound file"))?;
                if !self.context(context).is_some_and(|held| held.open.sound_files.contains(&name)) {
                    return Err(type_error("the manifest's sounds do not declare that sound file"));
                }
                if self.loads_in_flight.len() >= MAX_SOUND_LOADS_IN_FLIGHT {
                    return Err(range("MAX_SOUND_LOADS_IN_FLIGHT", "as many sound files are loading as may"));
                }
                let load = self.last_load.wrapping_add(1).max(1);
                let mut planned = Planned::one(SoundOperation::Load { context, load, name }, false);
                planned.reply = Reply::Int(i32::from(load));
                planned
            }
            Op::SOUND_RELEASE => {
                let [load] = ints.exactly()?;
                let load = u16::try_from(load).map_err(|_| type_error("no such load"))?;
                let flying = self.loads_in_flight.iter().any(|(asked, by)| *asked == load && *by == context);
                let held = self.context(context).is_some_and(|held| held.loaded.iter().any(|(loaded, _)| *loaded == load));
                if !flying && !held {
                    return Err(type_error("no such load of this context"));
                }
                Planned::one(SoundOperation::Release { load }, false)
            }
            Op::STREAM_OPEN => {
                let [channel, from, gain, flags] = ints.exactly()?;
                let name = name.ok_or_else(|| type_error("a stream names a stream file"))?;
                if !self.context(context).is_some_and(|held| held.open.flags.stream) {
                    return Err(type_error("the manifest does not claim stream"));
                }
                if self.stream.is_some() {
                    return Err(range("MAX_STREAMS", "as many streams are open as may be"));
                }
                let channel = within(channel, 0, AUDIO_CHANNELS.saturating_sub(1), "AUDIO_CHANNELS", "an audio channel")?;
                let from_ms = u32::try_from(from)
                    .ok()
                    .filter(|from| *from <= MAX_STREAM_MILLISECONDS)
                    .ok_or_else(|| range("MAX_STREAM_SECONDS", "a stream starts within its length"))?;
                let gain = within(gain, 0, MAX_GAIN, "MAX_GAIN", "a gain")?;
                let mut flags =
                    u8::try_from(flags).ok().filter(|flags| flags & !STREAM_PAUSED == 0).ok_or_else(|| type_error("a stream's flags are paused 1"))?;
                // Until the viewer has pressed a key or the pointer, a
                // stream opens paused (section 3.5.8): it may be played then.
                if !self.sound_allowed {
                    flags |= STREAM_PAUSED;
                }
                let stream = self.last_stream.wrapping_add(1).max(1);
                let mut planned = Planned::one(SoundOperation::StreamOpen { context, stream, channel, from_ms, gain, flags, name }, false);
                planned.reply = Reply::Int(i32::from(stream));
                planned
            }
            Op::STREAM_CONTROL => {
                let [stream, control, value] = ints.exactly()?;
                let stream = u8::try_from(stream)
                    .ok()
                    .filter(|stream| self.stream == Some((context, *stream)))
                    .ok_or_else(|| Reply::Error(String::from("InvalidStateError: the stream is not open")))?;
                let control =
                    u8::try_from(control).ok().and_then(|code| StreamControl::of(code).ok()).ok_or_else(|| type_error("a stream's control is 1 to 5"))?;
                let value = match control {
                    StreamControl::Seek => u32::try_from(value)
                        .ok()
                        .filter(|value| *value <= MAX_STREAM_MILLISECONDS)
                        .ok_or_else(|| range("MAX_STREAM_SECONDS", "a place within the stream"))?,
                    StreamControl::Gain => u32::from(within(value, 0, MAX_GAIN, "MAX_GAIN", "a gain")?),
                    StreamControl::Play | StreamControl::Pause | StreamControl::Stop => 0,
                };
                // A play sounds; its other controls are allowed, so that a
                // stream can be stopped before the viewer's first press.
                Planned::one(SoundOperation::StreamControl { stream, control, value }, control == StreamControl::Play)
            }
            _ => return Err(type_error("no such sound operation")),
        };
        if !matches!(op, Op::STREAM_CONTROL) {
            planned.sounds = false;
        }
        Ok(planned)
    }

    /// What a version 2 operation that passed every check changes here.
    fn sound_committed(&mut self, context: ContextId, operation: &SoundOperation) {
        match *operation {
            SoundOperation::Load { load, .. } => {
                self.last_load = load;
                self.loads_in_flight.push((load, context));
            }
            SoundOperation::Release { load } => {
                self.loads_in_flight.retain(|(asked, _)| *asked != load);
                if let Some(held) = self.context_mut(context) {
                    held.loaded.retain(|(loaded, _)| *loaded != load);
                }
            }
            SoundOperation::StreamOpen { stream, .. } => {
                self.last_stream = stream;
                self.stream = Some((context, stream));
            }
            SoundOperation::StreamControl { control: StreamControl::Stop, .. } => self.stream = None,
            _ => {}
        }
    }

    /// Stops what `context` plays (section 3.5.1): every channel it played
    /// or started a local sound on, its waiting starts and notes, and its
    /// watch list. These are the host's own operations, not the script's,
    /// and are not counted against its budget.
    pub fn release_sound(&mut self, context: ContextId) {
        let Some(held) = self.context_mut(context) else { return };
        let mut channels = core::mem::take(&mut held.played);
        for local in self.audio.locals.iter().filter(|local| local.context == context) {
            channels |= 1_u8.checked_shl(u32::from(local.channel)).unwrap_or(0);
        }
        let ids: Vec<u16> = self.audio.locals.iter().filter(|local| local.context == context).map(|local| local.id).collect();
        for id in ids {
            self.audio.local_ended(id);
        }
        self.audio.pending_notes.retain(|note| note.context != context);
        for channel in 0..u8::try_from(AUDIO_CHANNELS).unwrap_or(0) {
            if channels & 1_u8.checked_shl(u32::from(channel)).unwrap_or(0) != 0 {
                self.audio.channel_ended(channel);
                self.sound.push(SoundOperation::Stop { channel, fade_ms: neoteletext_audio::MIN_FADE_MS });
            }
        }
        if let Some(watching) = self.audio.watching.get_mut(context.index()) {
            if !watching.items.is_empty() {
                watching.changed = true;
            }
            watching.items.clear();
            watching.values.clear();
        }
    }

    /// The note offs that fall due at the step beginning now, and the
    /// starts that waited for sound to be allowed. Note offs count against
    /// the step's budget first; one that does not fit waits for the next.
    pub(super) fn sound_step_begun(&mut self) {
        if self.sound_allowed && !self.audio.deferred.is_empty() {
            self.sound.append(&mut self.audio.deferred);
            for local in &mut self.audio.locals {
                local.deferred = false;
            }
        }
        let now = self.tick;
        let mut index = 0;
        while let Some(note) = self.audio.pending_notes.get(index).copied() {
            if note.due <= now && self.sound_step < SOUND_COMMAND_BUDGET {
                self.sound.push(SoundOperation::Midi { local: note.local, status: note.status, data1: note.key, data2: NOTE_OFF_VELOCITY });
                self.sound_step = self.sound_step.saturating_add(1);
                self.audio.pending_notes.remove(index);
            } else {
                index = index.saturating_add(1);
            }
        }
    }

    /// The step's sound section: the operations staged, at most
    /// `SOUND_COMMAND_BUDGET` commands, the rest left for the next batch in
    /// order, then each context's watch list that changed.
    pub(super) fn take_sound(&mut self) -> Option<Vec<SoundOperation>> {
        let mut taken = Vec::new();
        let mut commands = 0_usize;
        let mut staged = core::mem::take(&mut self.sound).into_iter();
        for operation in staged.by_ref() {
            if operation.is_command() {
                if commands >= SOUND_COMMAND_BUDGET {
                    self.sound.push(operation);
                    break;
                }
                commands = commands.saturating_add(1);
            }
            taken.push(operation);
        }
        self.sound.extend(staged);
        for context in [ContextId::Page, ContextId::Channel] {
            if let Some(watching) = self.audio.watching.get_mut(context.index())
                && core::mem::take(&mut watching.changed)
            {
                taken.push(SoundOperation::Watch { context, items: watching.items.clone() });
            }
        }
        (!taken.is_empty()).then_some(taken)
    }

    /// The values of `context`'s watch list a step carried.
    pub fn audio_values(&mut self, context: ContextId, values: &[i32]) {
        if let Some(watching) = self.audio.watching.get_mut(context.index())
            && values.len() == watching.items.len()
        {
            watching.values = values.to_vec();
        }
    }

    /// What the decoder reported of a load, a stream or a refusal: a
    /// load's sounds become its context's to play, a stream that failed
    /// or was stopped is no longer open, and a start refused ends its
    /// local sound. Gives the context whose event it is; `None` for one no
    /// context holds now, or for one both contexts hear.
    pub fn sound_reported(&mut self, report: &SoundReport) -> Option<ContextId> {
        match report {
            SoundReport::Loaded { load, outcome } => {
                let at = self.loads_in_flight.iter().position(|(asked, _)| asked == load)?;
                let (_, context) = self.loads_in_flight.swap_remove(at);
                if let (LoadOutcome::Loaded(sounds), Some(held)) = (outcome, self.context_mut(context)) {
                    let kinds = sounds.iter().map(|sound| LoadedKind { handle: sound.handle, code: sound.codec, variant: sound.variant, local: sound.local });
                    held.loaded.push((*load, kinds.collect()));
                }
                Some(context)
            }
            SoundReport::Stream(state) => {
                let (context, _) = self.stream.filter(|(_, open)| *open == state.stream)?;
                if matches!(state.state, StreamState::Failed | StreamState::Stopped) {
                    self.stream = None;
                }
                Some(context)
            }
            SoundReport::Refused { local, what, .. } => {
                let owner = self.audio.locals.iter().find(|held| held.id == *local).map(|held| held.context);
                if *what == Refusal::Start {
                    self.audio.local_ended(*local);
                }
                owner
            }
            SoundReport::Cue { .. } | SoundReport::Ended { .. } => None,
        }
    }

    /// The bytes held for version 3's sound.
    pub(super) fn sound_held_bytes(&self) -> usize {
        self.audio.held_bytes()
    }

    /// The context's notes still waiting, for its next step's time.
    pub(super) fn next_note_due(&self, context: ContextId) -> Option<u64> {
        self.audio.pending_notes.iter().filter(|note| note.context == context).map(|note| note.due).min()
    }
}
