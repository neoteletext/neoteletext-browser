//! Version 3's sound (script-api.md section 3.5; rdm DEC-7830 as DEC-7904
//! revises it, TODO-7831): operations 22 to 28 and 30 to 39 of section
//! 10.2.
//!
//! Every message a script sends a local sound is checked here, at the
//! call, by the engine's own interface of the family
//! (`watch::accepts`), every patch by the family's own patch check
//! (`inline::patch_messages`, MIDI-63), every effect setting by the
//! effect's own table (`effects::interface::set_messages`), and ASID's
//! register data is written by the chip's own encoder
//! (`synth6581::interface::RegisterData`). The decoder checks all of it
//! again before it leaves (section 2.3 item 2). The one rate bound is the
//! trusted core's `SOUND_COMMAND_BUDGET` a step (section 3.5.2).
//!
//! Every sending call carries `at`, when after the step its message takes
//! effect, in the wire's tenths of a millisecond up to the horizon
//! (section 3.5.3). A note's off beyond the horizon is held here, keyed by
//! device, part and key, and sent when it comes within it.
//!
//! What every device shares is here: channels, local ids, starts, watched
//! values and the budget. What is particular to a device is the engine's
//! interface module of its family, reached through the kind's code and
//! variant, so that no device's surface is flattened here (DEC-7880).

use neoteletext_audio_instruments::midi::block::{BlockWriter, WriteError};
use neoteletext_audio_instruments::midi::{CHANNEL_MASK, ChannelMessage, Message, family, status};
use neoteletext_audio_instruments::synth8::interface::KEY_MODE_SPLIT;
use neoteletext_audio_instruments::synth6581::interface::{self as chip, CLOCK_NTSC, REGISTER_IDS, RegisterData};
use neoteletext_audio_instruments::watch;
use neoteletext_audio_instruments::{inline, packing};
use neoteletext_core::types::SoundName;
use neoteletext_rules::table::{CLASS_BEND, SOUND_LOCAL, SOUND_PLAYING, SPACE_SOUND, SPACE_SYNTH};
use protocol::script::batch::{SPACE_BANDS, SoundOperation, WatchItem, WatchTarget, is_metered};
use protocol::script::sound::{
    LoadOutcome, MAX_SOUND_LOADS_IN_FLIGHT, MAX_STREAM_MILLISECONDS, MAX_STREAM_RATE, MIN_STREAM_RATE, PLAY_AFTER, PLAY_LOOP, SCRIPT_SOUND_HANDLES,
    SCRIPT_STREAM_HANDLE, STREAM_PAUSED, StreamControl, StreamState,
};
use protocol::script::{ContextId, Refusal, SoundReport};

use super::{Host, Ints, Payload, Reply, range, type_error, within};
use crate::limits::{
    AT_UNITS_PER_MS, AUDIO_CHANNELS, CONTEXTS, MAX_DUCK, MAX_FADE_MS, MAX_GAIN, MAX_MIDI_DATA, MAX_SOUND_NUMBER, MAX_WATCH_ITEMS, MAX_WATCHED, MIDI_CHANNELS,
    MIN_FADE_MS, MOST_AT, MOST_MESSAGE_BYTES, MOST_NOTE_LENGTH_MS, SCHEDULE_HORIZON_MS, SOUND_COMMAND_BUDGET, TICKS_PER_SECOND,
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
pub const KINDS: [Kind; 17] = [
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
    Kind { name: "graphicequaliser", code: 25, variant: 0, document: "audio/graphicequaliser.md" },
];

/// The synth6581 family's code: its option byte is its clock (S6581-39).
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const synth6581: u8 = neoteletext_audio::Codec::synth6581.code();
/// synth8's code: its option byte is its key mode, with a split key.
#[allow(non_upper_case_globals, reason = "DEC-8236: a device's name is always lower case")]
const synth8: u8 = neoteletext_audio::Codec::synth8.code();
/// The effects' codes (effects.md EFX-1): the tape echo's to the graphic
/// equaliser's (DEC-8300 item 6).
const EFFECT_CODES: core::ops::RangeInclusive<u8> = neoteletext_audio::Codec::tapeecho.code()..=neoteletext_audio::Codec::graphicequaliser.code();
const _: () = assert!(family::synth6581 == synth6581 && family::synth8 == synth8);

mod settings;
pub(crate) use settings::{default_value, preset_settings, synth80_TONE_PREFIXES};

/// The wire's time offsets in a second: tenths of a millisecond.
const AT_UNITS_PER_SECOND: u64 = 1_000 * AT_UNITS_PER_MS as u64;
const _: () = assert!(MOST_AT as u64 == SCHEDULE_HORIZON_MS as u64 * AT_UNITS_PER_MS as u64);
/// The longest note in the wire's tenths of a millisecond (operation 34).
const MOST_NOTE_LENGTH: u64 = MOST_NOTE_LENGTH_MS * AT_UNITS_PER_MS as u64;
/// The bytes of one setting in a payload: a field number and a value,
/// each a big-endian u16 (operations 23 form 3, 26 and 27).
const SETTING_BYTES: usize = 4;

/// What a note's off carries as its release velocity: MIDI 1.0's value
/// for a sender without one, which `noteOff`'s default also is.
const NOTE_OFF_VELOCITY: u8 = 64;
/// The most bytes of a register write payload: each of ASID's register
/// IDs once, as an ID and a value (S6581-11).
const MOST_REGISTER_PAIRS: usize = REGISTER_IDS;

/// The forms operation 23 takes (section 10.2, DEC-7894 item 6): the
/// engine encodes each, so that its checks are the family's own.
const FORM_SYSTEM_EXCLUSIVE: i32 = 0;
/// A patch in the family's patch form (MIDI-54) for one MIDI channel.
const FORM_PATCH: i32 = 1;
/// ASID register writes, as pairs of ID and value.
const FORM_REGISTERS: i32 = 2;
/// Settings, as pairs of field number and value, each sent as the one
/// message its family document names (section 3.5.4).
const FORM_SETTINGS: i32 = 3;
/// A synth80 preset tone (S80-42): waits for the families' packers and the
/// preset tones' table (gap M4).
const FORM_PRESET: i32 = 4;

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

/// A device a context started or played: its id, unique in the
/// container while it lives, its channel and its kind. Any number share a
/// channel (DEC-7904 item 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScriptLocal {
    id: u16,
    context: ContextId,
    channel: u8,
    code: u8,
    variant: u8,
}

/// A note's off that falls beyond the horizon, held until it comes within
/// it (section 3.5.3): one a device, part and key, a new note on the key
/// replacing it, so there are never more than the devices have keys.
#[derive(Debug, Clone, Copy)]
pub(super) struct PendingNote {
    /// When its note off falls due, in the wire's tenths of a millisecond
    /// of the presentation clock.
    pub due: u64,
    local: u16,
    /// The note off's status, with the MIDI channel: the part.
    status: u8,
    key: u8,
    pub context: ContextId,
}

/// A message sent with an `at` still ahead, as the budget report's
/// `scheduledBytes` counts it (section 3.7): its due time, its bytes, and
/// the device or channel a clear or a stop drops it with.
#[derive(Debug, Clone, Copy)]
struct Scheduled {
    due: u64,
    bytes: usize,
    context: ContextId,
    /// The device, or 0 for a channel's own operation.
    local: u16,
    channel: u8,
}

/// One context's watch list and its values (section 3.5.7).
#[derive(Debug, Default)]
struct Watching {
    items: Vec<WatchItem>,
    /// The list changed and is still to be sent.
    changed: bool,
    /// The values the last step carried, in the list's order: one an
    /// item, ten for a channel's bands.
    values: Vec<i32>,
}

/// The values `item` reads in a step: a channel's ten octave bands
/// (section 3.5.8, `"bands"`; DEC-8300 item 7), else one.
fn width(item: &WatchItem) -> usize {
    if item.space == SPACE_BANDS { protocol::audio::SPECTRUM_BANDS } else { 1 }
}

/// Where item `index` of `items` begins in a step's values, and how many
/// it reads.
fn place_of(items: &[WatchItem], index: usize) -> Option<(usize, usize)> {
    let item = items.get(index)?;
    Some((items.iter().take(index).map(width).sum(), width(item)))
}

/// The container's sound state of version 3.
#[derive(Debug, Default)]
pub(super) struct ScriptAudio {
    locals: Vec<ScriptLocal>,
    last_local: u16,
    watching: [Watching; CONTEXTS],
    pub pending_notes: Vec<PendingNote>,
    scheduled: Vec<Scheduled>,
}

/// What a checked call sends, and what it changes here when it is sent.
struct Planned {
    operations: Vec<SoundOperation>,
    reply: Reply,
    /// A device it makes.
    made: Option<ScriptLocal>,
    /// A note off it leaves held.
    note: Option<PendingNote>,
}

impl Planned {
    fn of(operations: Vec<SoundOperation>) -> Self {
        Self { operations, reply: Reply::Undefined, made: None, note: None }
    }

    fn one(operation: SoundOperation) -> Self {
        Self::of(vec![operation])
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

/// A time offset in the wire's tenths of a millisecond, 0 to the
/// horizon, or the `RangeError` naming `SCHEDULE_HORIZON_MS` (section
/// 3.5.3).
fn at_of(value: i32) -> Result<u16, Reply> {
    u16::try_from(value).ok().filter(|at| *at <= MOST_AT).ok_or_else(|| {
        range("SCHEDULE_HORIZON_MS", &format!("a message is scheduled 0 to {SCHEDULE_HORIZON_MS} milliseconds ahead, not {value} tenths of one"))
    })
}

/// The presentation clock at `tick`, in the wire's tenths of a
/// millisecond: the time base of `at` and of held notes.
pub(super) fn time_of(tick: u64) -> u64 {
    tick.saturating_mul(AT_UNITS_PER_SECOND).checked_div(TICKS_PER_SECOND).unwrap_or(0)
}

/// The first presentation tick at which the clock reaches `time`.
fn tick_of(time: u64) -> u64 {
    time.saturating_mul(TICKS_PER_SECOND).div_ceil(AT_UNITS_PER_SECOND)
}

/// A MIDI channel 1 to 16 as the status byte's low four bits.
fn midi_channel(value: i32) -> Result<u8, Reply> {
    let channel = within(value, 1, MIDI_CHANNELS, "MIDI_CHANNELS", "a MIDI channel")?;
    Ok(channel.saturating_sub(1) & CHANNEL_MASK)
}

/// Whether `code` is an effect's.
pub(crate) fn is_effect(code: u8) -> bool {
    EFFECT_CODES.contains(&code)
}

/// The kind of `code` and `variant`, if a script may start it.
fn kind_of(code: u8, variant: u8) -> Option<&'static Kind> {
    KINDS.iter().find(|kind| kind.code == code && kind.variant == variant)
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
    let mut out = [0_u8; chip::MOST_MESSAGE_BYTES];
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

/// Settings as pairs of a field number and a value, each a big-endian u16
/// (operations 23 form 3 and 26).
fn settings_of(bytes: &[u8]) -> Result<Vec<(u16, i32)>, Reply> {
    let (whole, rest) = bytes.as_chunks::<SETTING_BYTES>();
    if !rest.is_empty() {
        return Err(type_error("settings are pairs of a field number and a value, two bytes each"));
    }
    Ok(whole
        .iter()
        // The value is signed (section 10.2, operation 23's form 3): the
        // graphic equaliser's bands are -12 to +12 decibels (DEC-8300 item
        // 6), and every setting's range fits 16 bits so (16,383 the most).
        .map(|&[high, low, value_high, value_low]| (u16::from_be_bytes([high, low]), i32::from(i16::from_be_bytes([value_high, value_low]))))
        .collect())
}

/// A message held: a channel voice message, a system exclusive message
/// after its `0xF0`, or a system real-time message.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Owned {
    Channel(ChannelMessage),
    SystemExclusive(Vec<u8>),
    RealTime(u8),
}

impl Owned {
    fn of(message: &Message<'_>) -> Self {
        match message {
            Message::Channel(channel) => Self::Channel(*channel),
            Message::SystemExclusive(bytes) => Self::SystemExclusive(bytes.to_vec()),
            Message::RealTime(byte) => Self::RealTime(*byte),
        }
    }

    fn message(&self) -> Message<'_> {
        match self {
            Self::Channel(channel) => Message::Channel(*channel),
            Self::SystemExclusive(bytes) => Message::SystemExclusive(bytes),
            Self::RealTime(byte) => Message::RealTime(*byte),
        }
    }

    fn operation(self, local: u16, at: u16) -> SoundOperation {
        match self {
            Self::Channel(ChannelMessage { status, data1, data2 }) => SoundOperation::Midi { local, status, data1, data2, at },
            Self::SystemExclusive(bytes) => SoundOperation::SystemExclusive { local, bytes, at },
            // Carried as a status with both data bytes 0
            // (`protocol::audio::REAL_TIME_STATUSES`).
            Self::RealTime(status) => SoundOperation::Midi { local, status, data1: 0, data2: 0, at },
        }
    }
}

/// A message a script's `raw.message` names: a system real-time message
/// for one of `protocol::audio::REAL_TIME_STATUSES`, else a channel voice
/// message.
fn midi_message(status: u8, data1: u8, data2: u8) -> Message<'static> {
    if protocol::audio::is_real_time(status) { Message::RealTime(status) } else { Message::Channel(ChannelMessage { status, data1, data2 }) }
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

/// One message of a start's setup, and whether a setting that only a
/// start sets gave it (TE-3), so that it must be in the setup block.
struct SetupMessage {
    message: Owned,
    start_only: bool,
}

/// A start's setup list as the messages it stands for, in order.
fn setup_messages(code: u8, variant: u8, list: &[u8]) -> Result<Vec<SetupMessage>, Reply> {
    let mut reader = SetupReader { rest: list };
    let mut messages = Vec::new();
    let mut any = |owned: Vec<Owned>, start_only: bool| messages.extend(owned.into_iter().map(|message| SetupMessage { message, start_only }));
    while !reader.rest.is_empty() {
        match reader.byte()? {
            SETUP_PATCH => {
                let channel = reader.byte()?;
                let length = usize::from(u16::from_be_bytes([reader.byte()?, reader.byte()?]));
                let bytes = reader.take(length)?;
                any(patch_of(code, variant, bytes, channel)?, false);
            }
            SETUP_CONTROL => {
                let channel = reader.byte()?;
                let (controller, value) = (reader.byte()?, reader.byte()?);
                if channel > CHANNEL_MASK {
                    return Err(type_error("a setup's control is on MIDI channel 1 to 16"));
                }
                any(vec![Owned::Channel(ChannelMessage { status: status::CONTROL_CHANGE | channel, data1: controller, data2: value })], false);
            }
            // Section 10.2, operation 32's kind 3: a field number and a
            // value, each two bytes, as form 3 of operation 23, on the
            // device's first part.
            SETUP_SETTING => {
                let number = u16::from_be_bytes([reader.byte()?, reader.byte()?]);
                let value = i32::from(u16::from_be_bytes([reader.byte()?, reader.byte()?]));
                any(settings::set_field(code, variant, 0, number, value, true)?, settings::start_only(code, variant, number));
            }
            SETUP_REGISTERS => {
                let count = usize::from(reader.byte()?);
                let pairs = reader.take(count.saturating_mul(2))?;
                if code != synth6581 {
                    return Err(type_error("only a chip takes register writes"));
                }
                any(vec![Owned::SystemExclusive(register_message(pairs)?)], false);
            }
            _ => return Err(type_error("a start's setup list holds an entry of no known kind")),
        }
    }
    Ok(messages)
}

impl ScriptAudio {
    /// The budget report's sound entries for `context` (section 3.7): its
    /// metered values, against `MAX_WATCHED` (tracked values are not
    /// counted, DEC-7904 item 14), and the bytes of the messages it sent
    /// that are still ahead, against `MOST_SCHEDULED_BYTES`.
    pub(super) fn budget(&self, context: ContextId) -> (usize, usize) {
        let metered = self.watching.get(context.index()).map_or(0, |watching| watching.items.iter().filter(|item| is_metered(item)).count());
        let scheduled = self.scheduled.iter().filter(|one| one.context == context).map(|one| one.bytes).fold(0, usize::saturating_add);
        let held = self.pending_notes.iter().filter(|note| note.context == context).count().saturating_mul(size_of::<PendingNote>());
        (metered, scheduled.saturating_add(held))
    }

    /// The live device `id` of `context`.
    fn local(&self, context: ContextId, id: i32) -> Result<ScriptLocal, Reply> {
        let id = u16::try_from(id).ok().filter(|id| *id != 0);
        id.and_then(|id| self.locals.iter().find(|local| local.id == id && local.context == context).copied())
            .ok_or_else(|| type_error("the device is no longer live"))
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

    /// A channel's sound ends: every device on it, their held note offs
    /// and what they scheduled (section 3.5.3: nothing sounds after a
    /// stop).
    fn channel_ended(&mut self, channel: u8) {
        let ended: Vec<u16> = self.locals.iter().filter(|local| local.channel == channel).map(|local| local.id).collect();
        self.locals.retain(|local| local.channel != channel);
        self.pending_notes.retain(|note| !ended.contains(&note.local));
        self.scheduled.retain(|one| one.channel != channel);
    }

    /// The device `id` ends.
    fn local_ended(&mut self, id: u16) {
        self.locals.retain(|local| local.id != id);
        self.cleared(id);
    }

    /// The device `id`'s held note offs and scheduled messages are dropped.
    fn cleared(&mut self, id: u16) {
        self.pending_notes.retain(|note| note.local != id);
        self.scheduled.retain(|one| one.local != id);
    }

    /// The bytes held here.
    pub(super) fn held_bytes(&self) -> usize {
        let watching = self.watching.iter().fold(0_usize, |sum, one| {
            sum.saturating_add(one.items.len().saturating_mul(size_of::<WatchItem>())).saturating_add(one.values.len().saturating_mul(size_of::<i32>()))
        });
        self.locals
            .len()
            .saturating_mul(size_of::<ScriptLocal>())
            .saturating_add(self.pending_notes.len().saturating_mul(size_of::<PendingNote>()))
            .saturating_add(self.scheduled.len().saturating_mul(size_of::<Scheduled>()))
            .saturating_add(watching)
    }
}

/// The device or channel an operation acts on, and its `at`, for the
/// record of what is scheduled.
fn scheduled_of(operation: &SoundOperation, locals: &[ScriptLocal]) -> Option<(u16, u8, u16)> {
    let on = |local: u16, at: u16| locals.iter().find(|held| held.id == local).map(|held| (local, held.channel, at));
    match *operation {
        SoundOperation::Play { channel, at, .. } | SoundOperation::Stop { channel, at, .. } | SoundOperation::Gain { channel, at, .. } => {
            Some((0, channel, at))
        }
        SoundOperation::LocalStart { local, channel, at, .. } => Some((local, channel, at)),
        SoundOperation::Midi { local, at, .. } | SoundOperation::SystemExclusive { local, at, .. } | SoundOperation::LocalStop { local, at, .. } => {
            on(local, at)
        }
        _ => None,
    }
}

impl Host {
    /// Operations 22 to 28 and 30 to 39: checked whole, then counted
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
        // Reading a watched value, the budget, and converting a patch are
        // no commands (section 10.2).
        match op {
            Op::SOUND_WATCH if payload == Payload::None => {
                let [index] = ints.exactly()?;
                let Some(watching) = self.audio.watching.get(context.index()) else { return Ok(Reply::Int(0)) };
                let Some((first, count)) = usize::try_from(index).ok().and_then(|index| place_of(&watching.items, index)) else { return Ok(Reply::Int(0)) };
                let values = watching.values.get(first..first.saturating_add(count)).unwrap_or_default();
                // A channel's bands are ten levels of 0 to 255, given as
                // bytes (section 10.2, operation 24's read form).
                if watching.items.get(usize::try_from(index).unwrap_or(usize::MAX)).is_some_and(|item| item.space == SPACE_BANDS) {
                    return Ok(Reply::Bytes(values.iter().map(|value| u8::try_from(*value).unwrap_or(0)).collect()));
                }
                return Ok(Reply::Int(values.first().copied().unwrap_or(0)));
            }
            Op::SOUND_BUDGET => {
                let [] = ints.exactly()?;
                if payload != Payload::None {
                    return Err(type_error("this sound operation takes no payload"));
                }
                return Ok(Reply::Int(i32::try_from(self.sound_step).unwrap_or(i32::MAX)));
            }
            Op::PATCH_PACK | Op::PATCH_UNPACK => return Self::patch_conversion(op, ints, payload),
            // A watch list replaces the context's list and is sent once in
            // the step's batch; it is no command (section 3.5.8).
            Op::SOUND_WATCH => {
                let Payload::Ints(list) = payload else { return Err(type_error("a watch list is an Int32Array")) };
                let items = self.watch_list(context, list)?;
                let bytes = items.len().saturating_mul(size_of::<WatchItem>().saturating_add(size_of::<i32>()));
                self.room(bytes, bytes)?;
                if let Some(watching) = self.audio.watching.get_mut(context.index()) {
                    watching.values = vec![0; items.iter().map(width).sum()];
                    watching.items = items;
                    watching.changed = true;
                }
                return Ok(Reply::Undefined);
            }
            _ => {}
        }
        let planned = self.plan(context, op, ints, payload, name)?;
        let commands = planned.operations.iter().filter(|operation| operation.is_command()).count();
        if self.sound_step.saturating_add(commands) > SOUND_COMMAND_BUDGET {
            return Err(range("SOUND_COMMAND_BUDGET", "the step's sound commands are spent"));
        }
        let bytes = planned.operations.iter().map(operation_bytes).fold(0_usize, usize::saturating_add);
        let records = planned.operations.len().saturating_mul(size_of::<Scheduled>());
        self.room(bytes.saturating_add(records).saturating_add(size_of::<PendingNote>()).saturating_add(size_of::<ScriptLocal>()), bytes)?;
        self.sound_step = self.sound_step.saturating_add(commands);
        Ok(self.commit(context, planned))
    }

    /// Operations 26 and 27: a family's patch bytes from settings, and
    /// settings from them (section 3.5.4).
    fn patch_conversion(op: Op, ints: &Ints<'_>, payload: Payload<'_>) -> Result<Reply, Reply> {
        let [code, variant] = ints.exactly()?;
        let kind = u8::try_from(code).ok().zip(u8::try_from(variant).ok()).and_then(|(code, variant)| kind_of(code, variant));
        let kind = kind.ok_or_else(|| type_error("no such kind (section 3.5.6)"))?;
        let bytes = bytes_of(payload)?;
        let refused = |refused: packing::Refused| match refused {
            packing::Refused::NoPatch => type_error("this kind has no patch"),
            packing::Refused::Patch => type_error("the family's patch check refused the patch"),
            packing::Refused::Field(number) => range("FIELD_RANGE", &format!("setting {number} is outside its range, or no setting of the patch")),
        };
        if op == Op::PATCH_PACK {
            // The family's own packer, every setting left out at the
            // default patch's value (gap M4).
            let pairs: Vec<(u16, u16)> = settings_of(bytes)?.into_iter().map(|(number, value)| (number, u16::try_from(value).unwrap_or(u16::MAX))).collect();
            let mut out = [0_u8; packing::MOST_PATCH_FORM_BYTES];
            let length = packing::pack(kind.code, kind.variant, &pairs, &mut out).map_err(refused)?;
            return Ok(Reply::Bytes(out.get(..length).map(<[u8]>::to_vec).unwrap_or_default()));
        }
        // The family's own patch check first, then every setting the patch
        // holds, read by the family's own table.
        let mut out = Vec::new();
        packing::unpack(kind.code, kind.variant, bytes, &mut |number, value| {
            out.extend_from_slice(&number.to_be_bytes());
            out.extend_from_slice(&value.to_be_bytes());
        })
        .map_err(refused)?;
        Ok(Reply::Bytes(out))
    }

    /// Carries out a checked and counted call.
    fn commit(&mut self, context: ContextId, planned: Planned) -> Reply {
        let Planned { operations, reply, made, note } = planned;
        let now = time_of(self.tick);
        for operation in &operations {
            match *operation {
                SoundOperation::Play { channel, .. } => {
                    // A sampled sound replaces every device on its channel.
                    self.audio.channel_ended(channel);
                    if let Some(held) = self.context_mut(context) {
                        held.played |= 1_u8.checked_shl(u32::from(channel)).unwrap_or(0);
                    }
                }
                SoundOperation::LocalStart { channel, .. } => {
                    if let Some(held) = self.context_mut(context) {
                        held.played |= 1_u8.checked_shl(u32::from(channel)).unwrap_or(0);
                    }
                }
                SoundOperation::Stop { channel, .. } => self.audio.channel_ended(channel),
                SoundOperation::LocalStop { local, .. } => self.audio.local_ended(local),
                SoundOperation::Clear { local } => self.audio.cleared(local),
                SoundOperation::Midi { local, status, data1, data2, .. } if status & !CHANNEL_MASK == status::NOTE_ON && data2 != 0 => {
                    // A new note on the key replaces its held off (3.5.3).
                    let part = status & CHANNEL_MASK;
                    self.audio.pending_notes.retain(|held| !(held.local == local && held.status & CHANNEL_MASK == part && held.key == data1));
                }
                _ => {}
            }
            self.sound_committed(context, operation);
        }
        if let Some(local) = made {
            self.audio.last_local = local.id;
            self.audio.locals.push(local);
        }
        for operation in &operations {
            if let Some((local, channel, at)) = scheduled_of(operation, &self.audio.locals)
                && at > 0
            {
                let due = now.saturating_add(u64::from(at));
                self.audio.scheduled.push(Scheduled { due, bytes: operation_bytes(operation), context, local, channel });
            }
        }
        if let Some(note) = note {
            self.audio.pending_notes.push(note);
        }
        self.sound.extend(operations);
        reply
    }

    /// Checks a call whole and plans what it sends.
    #[expect(clippy::too_many_lines, reason = "one arm for each sound operation of section 10.2's table")]
    fn plan(&self, context: ContextId, op: Op, ints: &Ints<'_>, payload: Payload<'_>, name: Option<SoundName>) -> Result<Planned, Reply> {
        let channels = AUDIO_CHANNELS.saturating_sub(1);
        let channel_of = |value: i32| within(value, 0, channels, "AUDIO_CHANNELS", "an audio channel");
        if !matches!(op, Op::SYNTH_START | Op::SYNTH_SYSEX | Op::SYNTH_MIDI | Op::SOUND_LOAD | Op::STREAM_OPEN) && payload != Payload::None {
            return Err(type_error("this sound operation takes no payload"));
        }
        Ok(match op {
            Op::SOUND_GAIN => {
                let [channel, gain, fade, at] = ints.exactly()?;
                let operation = SoundOperation::Gain {
                    channel: channel_of(channel)?,
                    gain: within(gain, 0, MAX_GAIN, "MAX_GAIN", "a gain")?,
                    fade_ms: fade_of(fade)?,
                    at: at_of(at)?,
                };
                Planned::one(operation)
            }
            Op::SOUND_PLAY => {
                let [channel, sound, gain, flags, fade, duck, at] = ints.exactly()?;
                let channel = channel_of(channel)?;
                let sound = within(sound, 1, MAX_SOUND_NUMBER, "MAX_SOUND_NUMBER", "a sound's handle")?;
                let gain = within(gain, 0, MAX_GAIN, "MAX_GAIN", "a gain")?;
                let flags = u8::try_from(flags)
                    .ok()
                    .filter(|flags| flags & !(PLAY_LOOP | PLAY_AFTER) == 0)
                    .ok_or_else(|| type_error("a play's flags are loop 1 and after 2"))?;
                let fade_ms = fade_of(fade)?;
                let duck = within(duck, 0, MAX_DUCK, "MAX_DUCK", "a ducking step")?;
                let at = at_of(at)?;
                let held = self.context(context).ok_or_else(|| type_error("no such context"))?;
                let loaded = if SCRIPT_SOUND_HANDLES.contains(&sound) {
                    let found = held.loaded.iter().flat_map(|(_, sounds)| sounds).find(|loaded| loaded.handle == sound).copied();
                    Some(found.ok_or_else(|| type_error("this context holds no loaded sound of that handle"))?)
                } else if held.open.sounds.contains(&sound) && sound != SCRIPT_STREAM_HANDLE {
                    None
                } else {
                    return Err(type_error("the channel announced no such sound, and this context holds no loaded sound of that handle"));
                };
                // A local sound of a load is a device of this context
                // (section 3.5.5): its id is the play's answer.
                let made = loaded.filter(|loaded| loaded.local).map(|loaded| ScriptLocal {
                    id: self.audio.next_id(),
                    context,
                    channel,
                    code: loaded.code,
                    variant: loaded.variant,
                });
                let local = made.map_or(0, |made| made.id);
                let operation = SoundOperation::Play { context, channel, sound, gain, flags, fade_ms, duck, local, at };
                Planned { operations: vec![operation], reply: Reply::Int(i32::from(local)), made, note: None }
            }
            Op::SOUND_STOP => {
                let [channel, fade, at] = ints.exactly()?;
                Planned::one(SoundOperation::Stop { channel: channel_of(channel)?, fade_ms: fade_of(fade)?, at: at_of(at)? })
            }
            Op::SYNTH_START => self.plan_start(context, ints, bytes_of(payload)?)?,
            Op::SYNTH_MIDI => {
                let [local, first, data1, data2, at] = ints.exactly()?;
                let sound = self.audio.local(context, local)?;
                let at = at_of(at)?;
                let more = bytes_of(payload)?;
                let (more, rest) = more.as_chunks::<3>();
                if !rest.is_empty() {
                    return Err(type_error("further MIDI messages are three bytes each"));
                }
                // Further messages make one call atomic: a program change
                // after its bank select, or a registered parameter's four
                // controllers, all sent or none (section 3.5.2).
                let mut triples = vec![[first, data1, data2]];
                triples.extend(more.iter().map(|three| three.map(i32::from)));
                let mut operations = Vec::with_capacity(triples.len());
                for [status, data1, data2] in triples {
                    let status = u8::try_from(status).map_err(|_| type_error("a MIDI message's status is a byte"))?;
                    let data1 = within(data1, 0, MAX_MIDI_DATA, "MAX_MIDI_DATA", "a MIDI data byte")?;
                    let data2 = within(data2, 0, MAX_MIDI_DATA, "MAX_MIDI_DATA", "a MIDI data byte")?;
                    protocol::audio::check_device_midi(status, data1, data2).map_err(|_| {
                        type_error(
                            "a MIDI message is a note off, note on, key pressure, control change, program change, channel pressure (second byte 0), pitch bend, or a timing clock, start, continue or stop (both data bytes 0)",
                        )
                    })?;
                    operations.push(SoundOperation::Midi { local: sound.id, status, data1, data2, at });
                }
                // Every message's bytes are checked before any family's rule,
                // so a byte out of range is the same RangeError whichever
                // message of the call holds it.
                for operation in &operations {
                    let SoundOperation::Midi { status, data1, data2, .. } = *operation else { continue };
                    if !watch::accepts(sound.code, sound.variant, &midi_message(status, data1, data2)) {
                        return Err(type_error("the family does not take that message (its document lists what it takes)"));
                    }
                }
                Planned::of(operations)
            }
            Op::SYNTH_NOTE => self.plan_note(context, ints)?,
            Op::SYNTH_STOP => {
                let [local, fade, at] = ints.exactly()?;
                let sound = self.audio.local(context, local)?;
                Planned::one(SoundOperation::LocalStop { local: sound.id, fade_ms: fade_of(fade)?, at: at_of(at)? })
            }
            Op::SOUND_CLEAR => {
                let [local] = ints.exactly()?;
                let sound = self.audio.local(context, local)?;
                Planned::one(SoundOperation::Clear { local: sound.id })
            }
            Op::SYNTH_SYSEX => {
                let [local, form, channel, at] = ints.exactly()?;
                let sound = self.audio.local(context, local)?;
                let at = at_of(at)?;
                let bytes = bytes_of(payload)?;
                let messages = match form {
                    FORM_SYSTEM_EXCLUSIVE => {
                        if !protocol::script::batch::whole_system_exclusive(bytes) {
                            return Err(range(
                                "MOST_MESSAGE_BYTES",
                                &format!(
                                    "a system exclusive message is 1 to {MOST_MESSAGE_BYTES} bytes after its 0xF0, the last 0xF7 and every other 0 to 127"
                                ),
                            ));
                        }
                        // The family's own largest message (gap M7): synth7's
                        // 32-voice dump, 256 bytes for every other family.
                        if bytes.len() >= watch::most_message_bytes(sound.code) {
                            return Err(range(
                                "MOST_MESSAGE_BYTES",
                                &format!("this kind's system exclusive message is at most {} bytes from its 0xF0", watch::most_message_bytes(sound.code)),
                            ));
                        }
                        let whole: Vec<u8> = core::iter::once(status::SYSTEM_EXCLUSIVE).chain(bytes.iter().copied()).collect();
                        if watch::bank_message(sound.code, &whole) {
                            // A synth7 bank (`synth7.bank`, S7-41): the bank its
                            // programs choose among, which the instrument
                            // process holds, not a message the family's
                            // interface takes.
                            let operation = Owned::SystemExclusive(bytes.to_vec()).operation(sound.id, at);
                            return Ok(Planned::one(operation));
                        }
                        vec![Owned::SystemExclusive(bytes.to_vec())]
                    }
                    FORM_PATCH => patch_of(sound.code, sound.variant, bytes, midi_channel(channel)?)?,
                    FORM_REGISTERS if sound.code == synth6581 => vec![Owned::SystemExclusive(register_message(bytes)?)],
                    FORM_SETTINGS => {
                        let part = if is_effect(sound.code) { 0 } else { midi_channel(channel)? };
                        let mut messages = Vec::new();
                        for (number, value) in settings_of(bytes)? {
                            messages.extend(settings::set_field(sound.code, sound.variant, part, number, value, false)?);
                        }
                        messages
                    }
                    // S80-42: the tone's settings from the preset's values,
                    // each sent as its control (form 4).
                    FORM_PRESET if sound.code == family::synth80 => {
                        let &[tone, preset] = bytes else {
                            return Err(type_error("a preset tone is the tone, 0 or 1, and the preset's number"));
                        };
                        let pairs = preset_settings(usize::from(tone), usize::from(preset))
                            .ok_or_else(|| range("FIELD_RANGE", "a preset tone is for tone 0 or 1, and one of the 22 presets of S80-42"))?;
                        let part = midi_channel(channel)?;
                        let mut messages = Vec::new();
                        for (number, value) in pairs {
                            messages.extend(settings::set_field(sound.code, sound.variant, part, number, value, false)?);
                        }
                        messages
                    }
                    _ => return Err(type_error("this kind takes no message of that form")),
                };
                if messages.is_empty() {
                    return Err(type_error("the call sends no message"));
                }
                if !messages.iter().all(|message| watch::accepts(sound.code, sound.variant, &message.message())) {
                    return Err(type_error("the family does not take that message (its document lists what it takes)"));
                }
                Planned::of(messages.into_iter().map(|message| message.operation(sound.id, at)).collect())
            }
            _ => self.plan_files(context, op, ints, name)?,
        })
    }

    /// Operation 34: a note on at `at` and its off `length` later. An off
    /// within the horizon is sent with the on; one beyond it is held here
    /// until it comes within it (section 3.5.3). Two sound commands either
    /// way: the held off is counted when it leaves.
    fn plan_note(&self, context: ContextId, ints: &Ints<'_>) -> Result<Planned, Reply> {
        let [local, channel, key, velocity, length, at] = ints.exactly()?;
        let sound = self.audio.local(context, local)?;
        let channel = midi_channel(channel)?;
        let key = within(key, 0, MAX_MIDI_DATA, "MAX_MIDI_DATA", "a key")?;
        let velocity = within(velocity, 1, MAX_MIDI_DATA, "MAX_MIDI_DATA", "a note's velocity")?;
        let length = u64::try_from(length)
            .ok()
            .filter(|length| (1..=MOST_NOTE_LENGTH).contains(length))
            .ok_or_else(|| range("MOST_NOTE_LENGTH_MS", &format!("a note is held for more than 0 and at most {MOST_NOTE_LENGTH_MS} milliseconds")))?;
        let at = at_of(at)?;
        let on = ChannelMessage { status: status::NOTE_ON | channel, data1: key, data2: velocity };
        let off = ChannelMessage { status: status::NOTE_OFF | channel, data1: key, data2: NOTE_OFF_VELOCITY };
        if !watch::accepts(sound.code, sound.variant, &Message::Channel(on)) || !watch::accepts(sound.code, sound.variant, &Message::Channel(off)) {
            return Err(type_error("the family takes no note on that part"));
        }
        let mut planned = Planned::one(SoundOperation::Midi { local: sound.id, status: on.status, data1: key, data2: velocity, at });
        let off_at = u64::from(at).saturating_add(length);
        if let Some(off_at) = u16::try_from(off_at).ok().filter(|off_at| *off_at <= MOST_AT) {
            planned.operations.push(SoundOperation::Midi { local: sound.id, status: off.status, data1: key, data2: NOTE_OFF_VELOCITY, at: off_at });
        } else {
            let due = time_of(self.tick).saturating_add(off_at);
            planned.note = Some(PendingNote { due, local: sound.id, status: off.status, key, context });
        }
        Ok(planned)
    }

    /// Operation 32: a device's start, its setup list encoded by the engine
    /// into the setup block (MIDI-23 at tick 0), every message checked. No
    /// count of devices (`MOST_LOCAL_SOUNDS` withdrawn, DEC-7904 item 14):
    /// only the instrument process refuses a start, as event 25.
    ///
    /// Section 3.5.5's `start` and section 16's `MOST_BLOCK_BYTES`: the
    /// setup block holds as many of the setup's messages as fit in one
    /// block's bytes and events, in order, and what does not fit follows
    /// the start as the ordinary messages it is, at the start's own time,
    /// each a sound command. A message of a setting only a start sets
    /// (TE-3) is in the block or the start is refused, since sent after it
    /// the device would not take it.
    #[allow(non_upper_case_globals, reason = "DEC-8236: the device codes are named by their devices, always in lower case")]
    fn plan_start(&self, context: ContextId, ints: &Ints<'_>, list: &[u8]) -> Result<Planned, Reply> {
        let [channel, code, variant, gain, fade, duck, option, split, at] = ints.exactly()?;
        let channel = within(channel, 0, AUDIO_CHANNELS.saturating_sub(1), "AUDIO_CHANNELS", "an audio channel")?;
        let kind = u8::try_from(code).ok().zip(u8::try_from(variant).ok()).and_then(|(code, variant)| kind_of(code, variant));
        let kind = kind.ok_or_else(|| type_error("no such kind (section 3.5.6)"))?;
        let gain = within(gain, 0, MAX_GAIN, "MAX_GAIN", "a gain")?;
        let fade_ms = fade_of(fade)?;
        let duck = within(duck, 0, MAX_DUCK, "MAX_DUCK", "a ducking step")?;
        let option = match kind.code {
            synth6581 => within(option, 0, i32::from(CLOCK_NTSC), "CLOCK_NTSC", "a chip's clock")?,
            synth8 => within(option, 0, i32::from(KEY_MODE_SPLIT), "KEY_MODE_SPLIT", "synth8's key mode")?,
            _ => within(option, 0, 0, "OPTION", "this kind's option")?,
        };
        let split = if kind.code == synth8 {
            within(split, 0, MAX_MIDI_DATA, "MAX_MIDI_DATA", "a split key")?
        } else {
            within(split, 0, 0, "SPLIT", "this kind's split")?
        };
        let at = at_of(at)?;
        let messages = setup_messages(kind.code, kind.variant, list)?;
        let mut buffer = vec![0_u8; crate::limits::MOST_BLOCK_BYTES];
        let mut block = BlockWriter::new(&mut buffer);
        let mut beyond = Vec::new();
        for SetupMessage { message, start_only } in messages {
            if !watch::accepts(kind.code, kind.variant, &message.message()) {
                return Err(type_error("the family does not take a message of the setup (its document lists what it takes)"));
            }
            // Once one message has not fit, every later one follows it, so
            // that the setup's order is kept.
            if beyond.is_empty() {
                match block.push(0, &message.message()) {
                    Ok(()) => continue,
                    Err(WriteError::Full | WriteError::TooManyEvents) => {}
                    Err(_) => return Err(type_error("a setup's message cannot be carried in a block")),
                }
            }
            if start_only {
                return Err(range("MOST_BLOCK_BYTES", "a setting only a start sets falls beyond the setup block's bytes"));
            }
            if let Owned::SystemExclusive(bytes) = &message
                && !protocol::script::batch::whole_system_exclusive(bytes)
            {
                return Err(range("MOST_MESSAGE_BYTES", "a setup's system exclusive message beyond the setup block is longer than an ordinary message"));
            }
            beyond.push(message);
        }
        let setup = block.bytes().to_vec();
        let id = self.audio.next_id();
        let start =
            SoundOperation::LocalStart { context, local: id, channel, code: kind.code, variant: kind.variant, gain, fade_ms, duck, option, split, setup, at };
        let operations = core::iter::once(start).chain(beyond.into_iter().map(|message| message.operation(id, at))).collect();
        let made = ScriptLocal { id, context, channel, code: kind.code, variant: kind.variant };
        Ok(Planned { operations, reply: Reply::Int(i32::from(id)), made: Some(made), note: None })
    }

    /// Operation 24's list read whole: RULE-27's and RULE-28's values, at
    /// most [`MAX_WATCHED`] metered and [`MAX_WATCH_ITEMS`] in all (section
    /// 3.5.8; tracked values are not counted, DEC-7904 item 14).
    fn watch_list(&self, context: ContextId, list: &[u8]) -> Result<Vec<WatchItem>, Reply> {
        let (fours, rest) = list.as_chunks::<4>();
        let ints: Vec<i32> = fours.iter().map(|four| i32::from_le_bytes(*four)).collect();
        let (listed, left) = ints.as_chunks::<WATCH_ITEM_INTS>();
        if !rest.is_empty() || !left.is_empty() {
            return Err(type_error("a watch list is seven whole numbers an item"));
        }
        if listed.len() > MAX_WATCH_ITEMS {
            return Err(range("MAX_WATCH_ITEMS", &format!("a context watches at most {MAX_WATCH_ITEMS} values, metered and tracked")));
        }
        let field = |value: i32, what: &str| u16::try_from(value).map_err(|_| type_error(&format!("a watched value's {what} is 0 to 65,535")));
        let mut items = Vec::with_capacity(listed.len());
        for &[target, number, space, _a, b, c, d] in listed {
            let target = match target {
                WATCH_CHANNEL => WatchTarget::Channel(within(number, 0, AUDIO_CHANNELS.saturating_sub(1), "AUDIO_CHANNELS", "an audio channel")?),
                // A device that has ended reads 0; another context's live
                // one is not this context's to watch.
                WATCH_LOCAL => {
                    let id = u16::try_from(number).ok().filter(|id| *id != 0).ok_or_else(|| type_error("no such device"))?;
                    if self.audio.locals.iter().any(|local| local.id == id && local.context != context) {
                        return Err(type_error("the device is another context's"));
                    }
                    WatchTarget::Local(id)
                }
                _ => return Err(type_error("a watched value's target is a channel 0 or a device 1")),
            };
            let (b, c, d) = (field(b, "b")?, field(c, "c")?, field(d, "d")?);
            let space = match u8::try_from(space) {
                Ok(SPACE_SOUND) if (SOUND_PLAYING..=SOUND_LOCAL).contains(&b) => SPACE_SOUND,
                Ok(SPACE_BANDS) if matches!(target, WatchTarget::Channel(_)) && (b, c, d) == (0, 0, 0) => SPACE_BANDS,
                Ok(SPACE_SYNTH) if (c & 0xFF) <= u16::from(CLASS_BEND) && (c >> 8) <= u16::from(CHANNEL_MASK) => SPACE_SYNTH,
                _ => return Err(type_error("a watched value is one of RULE-27's or RULE-28's, or a channel's bands")),
            };
            items.push(WatchItem { target, space, b, c, d });
        }
        if items.iter().filter(|item| is_metered(item)).count() > MAX_WATCHED {
            return Err(range("MAX_WATCHED", &format!("a context watches at most {MAX_WATCHED} metered values (levels, bands, envelopes and voices)")));
        }
        // A channel's bands are one watch but ten values of a step.
        if items.iter().map(width).sum::<usize>() > MAX_WATCH_ITEMS {
            return Err(range("MAX_WATCH_ITEMS", &format!("a context watches at most {MAX_WATCH_ITEMS} values, a channel's bands ten of them")));
        }
        Ok(items)
    }

    /// Version 2's operations 36 to 39: loads and streams.
    fn plan_files(&self, context: ContextId, op: Op, ints: &Ints<'_>, name: Option<SoundName>) -> Result<Planned, Reply> {
        let planned = match op {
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
                let mut planned = Planned::one(SoundOperation::Load { context, load, name });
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
                Planned::one(SoundOperation::Release { load })
            }
            Op::STREAM_OPEN => {
                let [channel, from, gain, flags, rate] = ints.exactly()?;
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
                let flags = u8::try_from(flags).ok().filter(|flags| flags & !STREAM_PAUSED == 0).ok_or_else(|| type_error("a stream's flags are paused 1"))?;
                let rate = stream_rate(rate)?;
                let stream = self.last_stream.wrapping_add(1).max(1);
                let mut planned = Planned::one(SoundOperation::StreamOpen { context, stream, channel, from_ms, gain, flags, rate, name });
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
                    u8::try_from(control).ok().and_then(|code| StreamControl::of(code).ok()).ok_or_else(|| type_error("a stream's control is 1 to 6"))?;
                let value = match control {
                    StreamControl::Seek => u32::try_from(value)
                        .ok()
                        .filter(|value| *value <= MAX_STREAM_MILLISECONDS)
                        .ok_or_else(|| range("MAX_STREAM_SECONDS", "a place within the stream"))?,
                    StreamControl::Gain => u32::from(within(value, 0, MAX_GAIN, "MAX_GAIN", "a gain")?),
                    StreamControl::Rate => u32::from(stream_rate(value)?),
                    StreamControl::Play | StreamControl::Pause | StreamControl::Stop => 0,
                };
                Planned::one(SoundOperation::StreamControl { stream, control, value })
            }
            _ => return Err(type_error("no such sound operation")),
        };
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

    /// Stops what `context` plays (section 3.5.2's end): every channel it
    /// played or started a device on, which drops what their devices
    /// scheduled, its held notes, and its watch list. These are the host's own operations, not the script's,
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
                self.sound.push(SoundOperation::Stop { channel, fade_ms: neoteletext_audio::MIN_FADE_MS, at: 0 });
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

    /// The held note offs that come within the horizon at the step
    /// beginning now, each sent at its own time after the step (section
    /// 3.5.3), and the record of what is scheduled brought up to now. Note
    /// offs count against the step's budget first; one that does not fit
    /// waits for the next.
    pub(super) fn sound_step_begun(&mut self) {
        let now = time_of(self.tick);
        self.audio.scheduled.retain(|one| one.due > now);
        let mut index = 0;
        while let Some(note) = self.audio.pending_notes.get(index).copied() {
            let ahead = note.due.saturating_sub(now);
            if let Some(at) = u16::try_from(ahead).ok().filter(|at| *at <= MOST_AT)
                && self.sound_step < SOUND_COMMAND_BUDGET
            {
                let operation = SoundOperation::Midi { local: note.local, status: note.status, data1: note.key, data2: NOTE_OFF_VELOCITY, at };
                if let Some(local) = self.audio.locals.iter().find(|local| local.id == note.local) {
                    self.audio.scheduled.push(Scheduled {
                        due: note.due,
                        bytes: operation_bytes(&operation),
                        context: note.context,
                        local: note.local,
                        channel: local.channel,
                    });
                }
                self.sound.push(operation);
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

    /// The view's share of the audio thread's time a step carried, kept
    /// for the budget report until the next (section 3.7's `renderShare`).
    pub fn render_share(&mut self, share: protocol::sound::RenderShare) {
        self.render_share = Some(share);
    }

    /// The values of `context`'s watch list a step carried.
    pub fn audio_values(&mut self, context: ContextId, values: &[i32]) {
        if let Some(watching) = self.audio.watching.get_mut(context.index())
            && values.len() == watching.items.iter().map(width).sum::<usize>()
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
            SoundReport::StreamPeaks(peaks) => self.stream.filter(|(_, open)| *open == peaks.stream).map(|(context, _)| context),
            SoundReport::Stream(state) => {
                let (context, _) = self.stream.filter(|(_, open)| *open == state.stream)?;
                if matches!(state.state, StreamState::Failed | StreamState::Stopped) {
                    self.stream = None;
                }
                Some(context)
            }
            SoundReport::Refused { local, what, .. } => {
                let owner = self.audio.locals.iter().find(|held| held.id == *local).map(|held| held.context);
                // A start refused, or the render budget's ladder stopping
                // the device, ends it (section 3.5.10).
                if matches!(what, Refusal::Start | Refusal::Stopped) {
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

    /// The presentation tick at which the context's first held note off
    /// comes within the horizon, for its next step's time.
    pub(super) fn next_note_due(&self, context: ContextId) -> Option<u64> {
        let due = self.audio.pending_notes.iter().filter(|note| note.context == context).map(|note| note.due).min()?;
        Some(tick_of(due.saturating_sub(u64::from(MOST_AT))))
    }

    /// The tab is hidden and its scripts pause (section 3.1's table, until
    /// TODO-7759 lets them run throttled): its devices keep sounding
    /// (DEC-7746 item 2), so the held note offs are sent now, at the
    /// horizon if they fall beyond it, as far as the step's sound command
    /// budget allows; any past it stay held and leave in the first step
    /// after the scripts resume, so that no off is lost to the trusted
    /// core's budget.
    pub fn sound_pausing(&mut self) {
        let now = time_of(self.tick);
        let room = SOUND_COMMAND_BUDGET.saturating_sub(self.sound_step).min(self.audio.pending_notes.len());
        for note in self.audio.pending_notes.drain(..room) {
            let at = u16::try_from(note.due.saturating_sub(now)).unwrap_or(MOST_AT).min(MOST_AT);
            self.sound.push(SoundOperation::Midi { local: note.local, status: note.status, data1: note.key, data2: NOTE_OFF_VELOCITY, at });
            self.sound_step = self.sound_step.saturating_add(1);
        }
    }
}

/// A stream's playback rate in hundredths, refused past either bound by
/// that bound's name (section 3.5.9; DEC-8300 item 5): the prelude has
/// rounded it to a whole hundredth already.
fn stream_rate(value: i32) -> Result<u16, Reply> {
    if value < i32::from(MIN_STREAM_RATE) {
        return Err(range("MIN_STREAM_RATE", &format!("a stream plays at {MIN_STREAM_RATE} hundredths of its speed or more, not {value}")));
    }
    u16::try_from(value)
        .ok()
        .filter(|rate| *rate <= MAX_STREAM_RATE)
        .ok_or_else(|| range("MAX_STREAM_RATE", &format!("a stream plays at {MAX_STREAM_RATE} hundredths of its speed or less, not {value}")))
}

/// The audio API's limits card as the prelude gives it, `nt.sound.limits`
/// (`SoundLimits`, neoteletext-common `api/limits/nt-audio.limits.json`;
/// script-api.md section 3.5.15, DEC-8301 item 6), by name, each the
/// constant the host, the decoder or the engine enforces: the equaliser's
/// bands read from the engine's own table of its settings.
pub(crate) fn prelude_limits() -> Vec<(&'static str, i64)> {
    use protocol::script::sound::{MAX_STREAM_PEAKS, STREAM_PEAK_MS, STREAM_PEAK_SPANS, STREAM_PEAKS_PER_REPORT, STREAM_RATE_UNIT};
    let whole = |value: usize| i64::try_from(value).unwrap_or(i64::MAX);
    let equaliser = neoteletext_audio::Codec::graphicequaliser.code();
    let bands: Vec<&neoteletext_audio_instruments::midi::PatchField> =
        watch::settings(equaliser, 0).unwrap_or(&[]).iter().filter(|field| field.name.starts_with("band_")).collect();
    vec![
        ("audioChannels", i64::from(AUDIO_CHANNELS)),
        ("maxGain", i64::from(MAX_GAIN)),
        ("maxWatched", whole(MAX_WATCHED)),
        ("minStreamRate", i64::from(MIN_STREAM_RATE)),
        ("maxStreamRate", i64::from(MAX_STREAM_RATE)),
        ("streamRateUnit", i64::from(STREAM_RATE_UNIT)),
        ("equaliserBands", whole(bands.len())),
        ("equaliserMostDecibels", bands.first().map_or(0, |band| i64::from(band.greatest))),
        ("spectrumBands", whole(protocol::audio::SPECTRUM_BANDS)),
        ("maxStreamPeaks", i64::from(MAX_STREAM_PEAKS)),
        ("streamPeakMs", i64::from(STREAM_PEAK_MS)),
        ("streamPeakSpans", i64::from(STREAM_PEAK_SPANS)),
        ("streamPeaksPerReport", whole(STREAM_PEAKS_PER_REPORT)),
    ]
}
