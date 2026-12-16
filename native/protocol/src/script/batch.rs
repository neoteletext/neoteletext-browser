//! A step's output: one message of named sections, each at most once and
//! in their order, each a tag, a four-byte length and a body (the script
//! API's specification section 11.2). A section is a typed drawing
//! command for the page and sub-page that are open. None names a page,
//! and none carries a record or a packet: the decoder builds every packet
//! and record itself, so a script host that has been subverted cannot
//! write another page, a row 0 or 24, or a record of any other kind
//! (TODO-7274).
//!
//! What is checked here is each field's own bound and shape. What only
//! the page's state can decide (that a sprite's object exists, that a
//! handle is live, that the rates hold) is the decoder's to check, as the
//! authority.

use neoteletext_audio::{DUCK_PERCENT, MAX_FADE_MS, MIN_FADE_MS};
use neoteletext_core::consts::{COLOUR_MAP_ENTRIES, COLOUR_TRANSPARENT, COLUMNS, LOCAL_TRIPLETS, NIBBLE_MASK, OBJECT_NUMBER_BITS, REMAPPING_MASK, ROWS};
use neoteletext_core::limits::LAST_LAYER;
/// The most frames a sprite has, and the most sprites a page has: the
/// engine's, by its names (`MAX_OBJECT_FRAMES` 4,083 since DEC-8346 item 3,
/// the frame pool one SPRITES record fills; it was 255).
pub use neoteletext_core::limits::{MAX_OBJECT_FRAMES, MAX_SPRITES};
/// The most frames a NAPLPS object has: as many as one `NAPLPS_OBJECTS`
/// record carries for one object beside the record's fixed fields (9
/// bytes) and the object's (25), 8,184 − 9 − 25 = 8,150 (ANIM-11; DEC-8346
/// item 4; it was 255, a one-byte count). It is the engine's
/// `naplps_objects::MAX_OBJECT_FRAMES`, derived here as the engine derives
/// it, since the library does not link the engine's records, and asserted
/// equal in the tests. The NAPLPS renderer holds up to 65,536, as many as a
/// frame number names; a script reaches the record's figure.
pub const MAX_NAPLPS_OBJECT_FRAMES: usize = neoteletext_audio::MAX_FRAMED_BODY - (2 + 2 + 2 + 2 + 1) - (2 + 4 + 12 + 2 + 5);
pub use neoteletext_core::sprites::FrameRef;
use neoteletext_core::types::SoundName;
use neoteletext_rules::animate::{self, MAX_OPERATION_BYTES, Operation};
use neoteletext_rules::limits::{AUDIO_CHANNELS, BANK_CODEC, FIRST_FAMILY, LAST_FAMILY, MAX_GAIN, MAX_MIDI_DATA, MAX_POINTER_OBJECTS, MAX_VARIANT};

use super::sound::{MAX_STREAM_MILLISECONDS, MAX_STREAM_RATE, MIN_STREAM_RATE, PLAY_AFTER, PLAY_LOOP, STREAM_PAUSED, StreamControl, push_name, read_name};
use super::{
    CONTEXTS, ContextId, FailReason, MAX_LABEL_BYTES, MAX_LOG_BYTES, MAX_LOG_LINES, MAX_STEP_EVENTS, MAX_TITLE_BYTES, MAX_WATCHED_PAINTINGS, check_log,
    check_plain, pack, push_handles, take_handles, unpack,
};
use crate::web::MAX_URL_BYTES;
use crate::{Fields, MAX_PAYLOAD, ProtocolError, push_bytes, push_count};

/// The most bytes of one step's output, the whole message: the engine's
/// largest frame, asserted equal in the tests. A batch is always one
/// payload.
pub const MAX_BATCH_BYTES: usize = MAX_PAYLOAD;
const _: () = assert!(MAX_BATCH_BYTES <= MAX_PAYLOAD);

/// `value` as a byte, at compile time; a constant that did not fit would
/// fail the build here.
const fn narrow(value: usize) -> u8 {
    assert!(value <= u8::MAX as usize);
    #[expect(clippy::cast_possible_truncation, reason = "the assertion above holds it to 8 bits")]
    let narrowed = value as u8;
    narrowed
}

/// The first row a script writes: row 0, the header, is never a script's.
pub const FIRST_SCRIPT_ROW: u8 = 1;
/// The last row a script writes: row 24 is never a script's.
pub const LAST_SCRIPT_ROW: u8 = narrow(ROWS - 2);
/// The most rows of one batch: every row a script writes.
pub const MAX_SCRIPT_ROWS: usize = (LAST_SCRIPT_ROW - FIRST_SCRIPT_ROW + 1) as usize;
/// The greatest character code of a row: seven bits (EN 300 706 clause
/// 7.1).
pub const MAX_ROW_CODE: u8 = 0x7F;
/// The greatest address of an enhancement triplet: six bits (EN 300 706
/// clause 12.3.1).
pub const MAX_TRIPLET_ADDRESS: u8 = 0x3F;
/// The greatest mode of an enhancement triplet: five bits.
pub const MAX_TRIPLET_MODE: u8 = 0x1F;
/// The greatest data of an enhancement triplet: seven bits.
pub const MAX_TRIPLET_DATA: u8 = 0x7F;
/// The most triplets of a page's local enhancement data: the engine's.
pub const MAX_LOCAL_TRIPLETS: usize = LOCAL_TRIPLETS as usize;
/// The greatest object number: nine bits (EN 300 706 Table 28).
pub const MAX_OBJECT_NUMBER: u16 = (1 << OBJECT_NUMBER_BITS) - 1;
/// The greatest colour-map entry (EN 300 706 clause 12.4): 32 entries.
pub const LAST_COLOUR_ENTRY: u8 = 31;
/// The first colour-map entry a page may redefine: those of CLUTs 2 and 3
/// (EN 300 706 clause 9.4.2.2).
pub const FIRST_DEFINABLE_ENTRY: u8 = 16;
/// The most colours a page defines at Level 2.5: CLUTs 2 and 3.
pub const MAX_DEFINABLE_COLOURS: usize = (LAST_COLOUR_ENTRY - FIRST_DEFINABLE_ENTRY + 1) as usize;
/// The most Colour Map entries a page redefines: every one but CLUT 1
/// entry 0, which is fixed transparent (EN 300 706 Table 30), CLUTs 0 and
/// 1 by X/28/4 and CLUTs 2 and 3 by X/28/0 Format 1 (clause 12.4).
pub const MAX_REDEFINED_COLOURS: usize = COLOUR_MAP_ENTRIES - 1;
/// The greatest Colour Table Re-mapping value: three bits (EN 300 706
/// Table 4, triplet 13 bits 16 to 18).
pub const LAST_REMAPPING: u8 = {
    assert!(REMAPPING_MASK <= u8::MAX as u32);
    #[expect(clippy::cast_possible_truncation, reason = "the assertion above holds it to eight bits")]
    let last = REMAPPING_MASK as u8;
    last
};
/// The greatest Number of Columns in Side Panels: four bits (EN 300 706
/// Table 4, triplet 2 bits 7 to 10).
pub const LAST_SIDE_PANEL_COLUMNS: u8 = NIBBLE_MASK;
/// The greatest colour: four bits each of red, green and blue.
pub const MAX_RGB12: u16 = 0x0FFF;
/// The farthest column of a sprite's origin, either way: one short of the
/// page's columns (the engine's `SPRITES` record, ANIM-7).
pub const MAX_SPRITE_COLUMN: u8 = narrow(COLUMNS - 1);
/// The farthest row of a sprite's origin, either way.
pub const MAX_SPRITE_ROW: u8 = narrow(ROWS - 1);
/// The widest sprite, in cells: the page.
pub const MAX_SPRITE_WIDTH: u8 = narrow(COLUMNS);
/// The tallest sprite, in cells: the page.
pub const MAX_SPRITE_HEIGHT: u8 = narrow(ROWS);
/// The most things a section's two-byte count can name: the count's
/// own range, the only count the sections ANIMATE and `NAPLPS_OBJECTS`
/// have (DEC-8009 item 1; DEC-7745 for the objects, carried out with DEC-8009). What bounds them is their bytes: each
/// is held to the bytes left in the batch before anything is made room
/// for ([`ANIMATE_OPERATION_LEAST_BYTES`], [`NAPLPS_OBJECT_LEAST_BYTES`]),
/// the batch to [`MAX_BATCH_BYTES`], and the decoder holds a channel's
/// batches to its output rate.
pub const MOST_IN_SECTION: usize = u16::MAX as usize;
/// The fewest bytes an operation of the section ANIMATE takes: its code
/// and its target (the engine's `OPERATION_FIXED`, ANIM-6), as `show` and
/// `hide` are.
pub const ANIMATE_OPERATION_LEAST_BYTES: usize = animate::OPERATION_FIXED;
/// The fewest bytes an object of the section `NAPLPS_OBJECTS` takes: its
/// number (2), kind, flags, layer and order (1 each), its rectangle and
/// origin (2 each of six), its cover (1) and three looks, its frames'
/// count (2) and its label's length (4), with no frame and no label, as
/// a region has (`NaplpsObjects::write`).
pub const NAPLPS_OBJECT_LEAST_BYTES: usize = 2 + 4 + 6 * 2 + 1 + LOOKS + 2 + 4;
/// The widest NAPLPS object, in dots: the renderer's raster, 960 by 540
/// (DEC-7715 item 4, DEC-7716 item 2), the figures of the engine's
/// `NAPLPS_OBJECTS` record, asserted equal in the tests (the library
/// takes neither crate).
pub const RASTER_WIDTH: u16 = 960;
/// The tallest NAPLPS object, in lines.
pub const RASTER_HEIGHT: u16 = 540;
/// The first macro code (ANSI X3.110-1983 section 6.2): 2/0.
pub const FIRST_MACRO: u8 = 0x20;
/// The last macro code: 7/15.
pub const LAST_MACRO: u8 = 0x7F;
/// The looks an object has beside its frames: hover, pressed and
/// alternative.
pub const LOOKS: usize = 3;
/// The most sound commands of one step from both contexts together
/// (script-api.md sections 3.5.1 and 11.2, version 3): the trusted core's
/// own bound on sound commands a tick from one view (RULE-52 item 5),
/// which drops what passes it, so a step never asks for more.
pub const SOUND_COMMANDS: usize = crate::rules::SOUND_COMMAND_BUDGET as usize;
/// The most watch lists of one step's section SOUND: one for each context.
pub const MAX_WATCH_LISTS: usize = CONTEXTS;
/// The most entries of the section SOUND: the step's sound commands and
/// each context's watch list, which is no command.
pub const MAX_SOUND_OPERATIONS: usize = SOUND_COMMANDS + MAX_WATCH_LISTS;
/// The time offsets of the section SOUND (script-api.md sections 3.5.3 and
/// 10.2): tenths of a millisecond after the step, at most [`MOST_AT`].
pub use crate::audio::{AT_UNITS_PER_MS, MOST_AT, SCHEDULE_HORIZON_MS};
/// The most bytes of a script's system exclusive message after its
/// `0xF0`, the `0xF7` included: the largest message any family's
/// interface defines (script-api.md section 10.6, `MOST_MESSAGE_BYTES`,
/// DEC-7904 item 13). The family's own bound is held by its interface's
/// `accepts`, in the script host and again in the decoder.
pub use crate::audio::{MOST_MESSAGE_BYTES, MOST_OTHER_MESSAGE_BYTES};
/// The most bytes of a local start's setup block: one event block of the
/// audio profile (`crate::audio::MAX_LOCAL_SETUP`, RULE-60).
pub const MOST_SETUP_BYTES: usize = crate::audio::MAX_LOCAL_SETUP;
/// The largest ducking step: the last of EN 300 708 Table 19's, as the
/// engine's `DUCK_PERCENT` lists them.
pub const MAX_DUCK: u8 = narrow(DUCK_PERCENT.len() - 1);
/// The end of a system exclusive message (MIDI 1.0, "System Exclusive").
const END_OF_EXCLUSIVE: u8 = 0xF7;
/// The most things that take the wheel.
pub const MAX_WHEEL_THINGS: usize = MAX_POINTER_OBJECTS;
/// The most labels of one batch: one for each thing of a teletext page
/// that has one, its sprites and its controls, the engine's `MAX_SPRITES`
/// and `MAX_CONTROLS` by name (DEC-8009 item 3). The script host keeps
/// one label a thing waiting, so a batch carries no more.
pub const MAX_LABELS: usize = MAX_SPRITES + neoteletext_core::controls::MAX_CONTROLS;
/// The level of a log line a script made with `console.debug`.
pub const LOG_DEBUG: u8 = 0;
/// With `console.log` and `nt.log`.
pub const LOG_LOG: u8 = 1;
/// With `console.info`.
pub const LOG_INFO: u8 = 2;
/// With `console.warn`, and a warning of the script host's own.
pub const LOG_WARN: u8 = 3;
/// With `console.error`, and an uncaught exception or an unhandled
/// rejection.
pub const LOG_ERROR: u8 = 4;
/// The greatest level of a log line: 0 to 4.
pub const MAX_LOG_LEVEL: u8 = LOG_ERROR;

/// The level of the developer log a script's line of `level` is shown
/// at (TODO-7414): the one mapping, for the script host that numbers a
/// line and the trusted core that shows it. An error is an error, a
/// warning a warning, and everything quieter is information.
#[must_use]
pub const fn console_level(level: u8) -> crate::console::Level {
    match level {
        LOG_ERROR => crate::console::Level::Error,
        LOG_WARN => crate::console::Level::Warning,
        _ => crate::console::Level::Info,
    }
}
/// The MIDI statuses a script sends, by their high four bits, each with
/// any MIDI channel in its low four (version 3): note off, note on,
/// control change, program change, pitch bend (MIDI 1.0, "Channel Voice
/// Messages").
pub const MIDI_STATUSES: [u8; 7] = crate::audio::MIDI_STATUS_KINDS;
/// The bits of a status byte that name its kind; the rest are its MIDI
/// channel less one.
pub const MIDI_KIND_MASK: u8 = crate::audio::MIDI_KIND_MASK;

// The sections' tags, in the order a batch holds them.
pub(super) const VERDICTS: u8 = 1;
pub(super) const TELETEXT_ROWS: u8 = 2;
pub(super) const TELETEXT_ENHANCEMENT: u8 = 3;
pub(super) const TELETEXT_SETTINGS: u8 = 4;
pub(super) const SPRITES: u8 = 5;
pub(super) const ANIMATE: u8 = 6;
pub(super) const REGIS: u8 = 7;
pub(super) const NAPLPS: u8 = 8;
pub(super) const NAPLPS_OBJECTS: u8 = 9;
pub(super) const SOUND: u8 = 10;
pub(super) const WATCH: u8 = 11;
pub(super) const LABELS: u8 = 12;
pub(super) const TITLE: u8 = 13;
pub(super) const NAVIGATE: u8 = 14;
pub(super) const LOG: u8 = 15;
pub(super) const STATE: u8 = 16;

/// What became of one event of the step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    /// A handler cancelled the event's default action.
    pub cancelled: bool,
    /// A listener handled the event.
    pub handled: bool,
}

/// One row of the page, whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TeletextRow {
    /// The row, [`FIRST_SCRIPT_ROW`] to [`LAST_SCRIPT_ROW`].
    pub row: u8,
    /// Its codes, each at most [`MAX_ROW_CODE`].
    pub codes: [u8; COLUMNS],
}

/// An enhancement triplet (EN 300 706 clause 12.3.1), unchecked beyond
/// its fields' widths: the decoder checks and orders a page's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Triplet {
    /// The address, at most [`MAX_TRIPLET_ADDRESS`].
    pub address: u8,
    /// The mode, at most [`MAX_TRIPLET_MODE`].
    pub mode: u8,
    /// The data, at most [`MAX_TRIPLET_DATA`].
    pub data: u8,
}

/// The page's settings, whole.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TeletextSettings {
    /// The default screen colour, a colour-map entry.
    pub screen_colour: u8,
    /// The default row colour, a colour-map entry.
    pub row_colour: u8,
    /// Black background colour substitution.
    pub substitution: bool,
    /// The colours redefined: entries 0 to [`LAST_COLOUR_ENTRY`] but
    /// [`COLOUR_TRANSPARENT`], in rising order, each with its 12-bit
    /// colour. Entries 16 to 31 go in X/28/0 Format 1, entries 0 to 15 in
    /// X/28/4, read at Level 3.5 only (EN 300 706 clause 12.4).
    pub colours: Vec<(u8, u16)>,
    /// Colour Table Re-mapping, 0 to [`LAST_REMAPPING`] (EN 300 706 Table
    /// 4, triplet 13 bits 16 to 18).
    pub remapping: u8,
    /// The side panels, when the page declares them (Table 4, triplet 2
    /// bits 4 to 10).
    pub side_panels: Option<TeletextSidePanels>,
}

/// The side-panel fields of X/28/0 Format 1 (EN 300 706 Table 4, triplet
/// 2 bits 4 to 10; clause 12.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TeletextSidePanels {
    /// Bit 4: Left Side Panel.
    pub left: bool,
    /// Bit 5: Right Side Panel.
    pub right: bool,
    /// Bit 6: Side Panel Status Flag, set when the panels are required at
    /// Levels 2.5 and 3.5, clear when at Level 3.5 only.
    pub status_flag: bool,
    /// Bits 7 to 10: Number of Columns in Side Panels, the left panel's
    /// width, 0 to [`LAST_SIDE_PANEL_COLUMNS`].
    pub left_columns: u8,
}

/// A teletext sprite: the fields of the engine's `SPRITES` record for one
/// sprite, with no page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sprite {
    /// Its number, 1 to 65,535, distinct among a batch's.
    pub number: u16,
    /// Whether it is shown.
    pub shown: bool,
    /// Whether the pointer sees it.
    pub detectable: bool,
    /// Its layer, 1 to the last.
    pub layer: u8,
    /// Its order within the layer.
    pub order: i8,
    /// The column of its origin, within [`MAX_SPRITE_COLUMN`] either way.
    pub column: i8,
    /// The row of its origin, within [`MAX_SPRITE_ROW`] either way.
    pub row: i8,
    /// Its width in cells, 1 to [`MAX_SPRITE_WIDTH`].
    pub width: u8,
    /// Its height in cells, 1 to [`MAX_SPRITE_HEIGHT`].
    pub height: u8,
    /// Its frames: 1 to the engine's `MAX_OBJECT_FRAMES` objects, each
    /// with the fields of an Object Invocation triplet (EN 300 706 Table
    /// 28), as the engine's `SPRITES` record carries them (ANIM-7): a
    /// Local Object of the page's own packets X/26, or an object of its
    /// Public or Global Public Object Page.
    pub frames: Vec<FrameRef>,
}

/// NAPLPS bytes to append to the open page's stream.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NaplpsAppend {
    /// Whether they start a new generation of the picture.
    pub new_generation: bool,
    /// The bytes.
    pub bytes: Vec<u8>,
}

/// What a NAPLPS object is (ANIM-11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NaplpsObjectKind {
    /// Drawn by executing its frame's macro.
    Macro,
    /// A rectangle of the stream's own picture.
    Region,
}

const KIND_MACRO: u8 = 1;
const KIND_REGION: u8 = 2;

/// A NAPLPS object: the per-object fields of the engine's
/// `NAPLPS_OBJECTS` record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NaplpsObject {
    /// Its number, 1 to 65,535, distinct among a batch's.
    pub number: u16,
    /// A macro object or a region.
    pub kind: NaplpsObjectKind,
    /// Whether it is shown.
    pub shown: bool,
    /// Whether the pointer sees it.
    pub detectable: bool,
    /// Its layer, 1 to the last.
    pub layer: u8,
    /// Its order within the layer.
    pub order: i8,
    /// The raster dot of its rectangle's left.
    pub x: i16,
    /// The raster line of its rectangle's top.
    pub y: i16,
    /// Its width in dots, 1 to [`RASTER_WIDTH`].
    pub width: u16,
    /// Its height in lines, 1 to [`RASTER_HEIGHT`].
    pub height: u16,
    /// Where its macro puts the rectangle's top left.
    pub origin: (i16, i16),
    /// A region's colour-map entry while it is hidden.
    pub cover: u8,
    /// The hover, pressed and alternative looks: each a macro's code, or 0
    /// for none.
    pub looks: [u8; LOOKS],
    /// The frames' macro codes: 1 to [`MAX_NAPLPS_OBJECT_FRAMES`] for a
    /// macro object, none for a region.
    pub frames: Vec<u8>,
    /// What a screen reader says for it: plain text of at most
    /// [`MAX_LABEL_BYTES`], or empty.
    pub label: String,
}

/// The open page's NAPLPS objects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NaplpsObjects {
    /// Whether the one object given replaces the page's object of its
    /// number and every other is kept; else these are all the page's.
    pub one: bool,
    /// The picture's title: plain text of at most [`MAX_TITLE_BYTES`], or
    /// empty; always empty with `one`.
    pub title: String,
    /// The objects, as many as the batch's bytes hold; with `one`, exactly
    /// one.
    pub objects: Vec<NaplpsObject>,
}

/// One value a context watches (script-api.md section 3.5.7, operation
/// 24): what it is read from, and RULE-44's name of the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchItem {
    /// An audio channel, or a local sound by its local id.
    pub target: WatchTarget,
    /// RULE-44's space: 5, a sound on an audio channel (RULE-27), or 6, a
    /// synthesizer's state (RULE-28).
    pub space: u8,
    /// RULE-44's `b`: the property of space 5; of space 6 the decoder
    /// writes the family and variant of the local sound itself.
    pub b: u16,
    /// RULE-44's `c`: of space 6, the part's MIDI channel less one in the
    /// high byte and the class in the low.
    pub c: u16,
    /// RULE-44's `d`: the index within the class.
    pub d: u16,
}

/// What a watched value is read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchTarget {
    /// An audio channel, 0 to 3: RULE-44's `a`.
    Channel(u8),
    /// A local sound the context started, by its local id: the decoder
    /// reads it from the channel it plays on.
    Local(u16),
}

/// The space of a sound on an audio channel (RULE-27).
pub const SPACE_SOUND: u8 = 5;
/// The space of a synthesizer's state (RULE-28).
pub const SPACE_SYNTH: u8 = 6;
/// The space of an audio channel's ten octave band levels, `"bands"`
/// (script-api.md section 3.5.8; DEC-8300 item 7): the script API's own
/// value, outside RULE-44's spaces, so that no rule table names it; one
/// item, metered, whose values are [`crate::audio::SPECTRUM_BANDS`].
pub const SPACE_BANDS: u8 = 0x80;

/// One sound operation (script-api.md section 11.2's section SOUND,
/// version 3). A local sound is named by the local id the script host
/// gave it, unique in the container while it lives, which the decoder
/// binds to the channel it plays on and to the context that started it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoundOperation {
    /// Plays a sound on an audio channel.
    Play {
        /// The context that plays it, whose local sound it starts.
        context: ContextId,
        /// The audio channel.
        channel: u8,
        /// The sound's handle.
        sound: u8,
        /// The gain, at most the audio profile's.
        gain: u8,
        /// [`PLAY_LOOP`] and [`PLAY_AFTER`]; no other bit.
        flags: u8,
        /// The ramp in milliseconds, `MIN_FADE_MS` to `MAX_FADE_MS`.
        fade_ms: u16,
        /// The other channels' ducking step while it plays, 0 to
        /// [`MAX_DUCK`].
        duck: u8,
        /// The local id of the local sound it starts, when the script
        /// host knows the handle for one of a sound file it loaded; 0
        /// otherwise.
        local: u16,
        /// When it takes effect after the step, in tenths of a
        /// millisecond, 0 to [`MOST_AT`] (section 10.2's last int).
        at: u16,
    },
    /// Stops an audio channel and every device on it, dropping what they
    /// scheduled.
    Stop {
        /// The audio channel.
        channel: u8,
        /// The ramp in milliseconds.
        fade_ms: u16,
        /// As [`SoundOperation::Play`]'s.
        at: u16,
    },
    /// Ramps an audio channel's gain.
    Gain {
        /// The audio channel.
        channel: u8,
        /// The gain.
        gain: u8,
        /// The ramp in milliseconds.
        fade_ms: u16,
        /// As [`SoundOperation::Play`]'s.
        at: u16,
    },
    /// Starts a local sound with no bank on an audio channel (RULE-60).
    LocalStart {
        /// The context that starts it.
        context: ContextId,
        /// Its local id, not 0.
        local: u16,
        /// The audio channel.
        channel: u8,
        /// The family's codec code: 12 to 18 or 20 to 24.
        code: u8,
        /// The variant, 0 to the rule table's largest.
        variant: u8,
        /// The gain.
        gain: u8,
        /// The ramp in milliseconds.
        fade_ms: u16,
        /// The ducking step.
        duck: u8,
        /// The family's option byte: synth8's key mode, the synth6581
        /// family's clock, else 0.
        option: u8,
        /// synth8's split key; 0 for every other family.
        split: u8,
        /// The setup block, an event list at tick 0 (MIDI-23), at most
        /// [`MOST_SETUP_BYTES`].
        setup: Vec<u8>,
        /// As [`SoundOperation::Play`]'s.
        at: u16,
    },
    /// One MIDI channel voice message to a local sound.
    Midi {
        /// The local sound.
        local: u16,
        /// The status, one of [`MIDI_STATUSES`] with any MIDI channel, or
        /// one of [`crate::audio::REAL_TIME_STATUSES`] (the arpeggiators'
        /// clock, DEC-7960).
        status: u8,
        /// The first data byte.
        data1: u8,
        /// The second data byte; 0 for channel pressure.
        data2: u8,
        /// As [`SoundOperation::Play`]'s.
        at: u16,
    },
    /// One system exclusive message to a local sound.
    SystemExclusive {
        /// The local sound.
        local: u16,
        /// The bytes after its `0xF0`: 1 to [`MOST_MESSAGE_BYTES`], the
        /// last `0xF7` and every other 0 to 127.
        bytes: Vec<u8>,
        /// As [`SoundOperation::Play`]'s.
        at: u16,
    },
    /// Ends a local sound.
    LocalStop {
        /// The local sound.
        local: u16,
        /// The ramp in milliseconds.
        fade_ms: u16,
        /// As [`SoundOperation::Play`]'s.
        at: u16,
    },
    /// Drops a local sound's messages scheduled and not yet due (operation
    /// 25, `SOUND_CLEAR`, DEC-7904).
    Clear {
        /// The local sound.
        local: u16,
    },
    /// A context's whole watch list, replacing the one before (operation
    /// 24): at most [`super::MAX_WATCHED`] metered items ([`is_metered`])
    /// and [`super::MAX_WATCH_ITEMS`] in all.
    Watch {
        /// Whose list it is.
        context: ContextId,
        /// The values, in the order the step's `audio_values` gives them.
        items: Vec<WatchItem>,
    },
    /// Loads a sound file the context's manifest declares (version 2,
    /// operation 36).
    Load {
        /// The context that loads it: its loads are released when it ends.
        context: ContextId,
        /// The script host's number for the load, which its report names.
        load: u16,
        /// The file's name.
        name: SoundName,
    },
    /// Releases a load (operation 37).
    Release {
        /// The load.
        load: u16,
    },
    /// Opens a stream (operation 38).
    StreamOpen {
        /// The context that opens it: a page context's stream belongs to
        /// its page, the channel context's lasts across pages.
        context: ContextId,
        /// The script host's number for the stream.
        stream: u8,
        /// The audio channel it plays on.
        channel: u8,
        /// Where it starts, in milliseconds, at most
        /// [`MAX_STREAM_MILLISECONDS`].
        from_ms: u32,
        /// The gain, at most the audio profile's.
        gain: u8,
        /// [`STREAM_PAUSED`]; no other bit.
        flags: u8,
        /// Its playback rate, in hundredths, [`MIN_STREAM_RATE`] to
        /// [`MAX_STREAM_RATE`] (DEC-8300 item 5).
        rate: u16,
        /// The stream file's name.
        name: SoundName,
    },
    /// Controls a stream (operation 39).
    StreamControl {
        /// The stream.
        stream: u8,
        /// What to do.
        control: StreamControl,
        /// A seek's place in milliseconds, at most
        /// [`MAX_STREAM_MILLISECONDS`]; a gain, at most the audio
        /// profile's; otherwise 0.
        value: u32,
    },
}

impl SoundOperation {
    /// Whether it is a sound command the trusted core counts against
    /// [`SOUND_COMMANDS`]: every operation but a watch list.
    #[must_use]
    pub const fn is_command(&self) -> bool {
        !matches!(self, Self::Watch { .. })
    }
}

/// Whether `bytes` are one whole system exclusive message after its
/// `0xF0`, by the engine's rule (`midi::block::whole_system_exclusive`,
/// MIDI-27) with the largest family's bound: 1 to [`MOST_MESSAGE_BYTES`]
/// bytes, the last `0xF7` and every other a data byte.
#[must_use]
pub fn whole_system_exclusive(bytes: &[u8]) -> bool {
    let Some((&last, data)) = bytes.split_last() else { return false };
    bytes.len() <= MOST_MESSAGE_BYTES && last == END_OF_EXCLUSIVE && data.iter().all(|&byte| byte <= MAX_MIDI_DATA)
}

/// Whether a watched item is one the sound helper meters (script-api.md
/// section 3.5.8): a channel's `level` (RULE-32), or an instrument's
/// envelope stage, envelope level or voices (RULE-31). Only these count
/// against [`super::MAX_WATCHED`] (DEC-7904 item 14); the rest are the
/// decoder's own record of what it sent.
#[must_use]
pub fn is_metered(item: &WatchItem) -> bool {
    use neoteletext_rules::table::{CLASS_ENVELOPE_LEVEL, CLASS_ENVELOPE_STAGE, CLASS_VOICES, SOUND_LEVEL};
    /// The class in the low byte of RULE-44's `c` (RULE-28).
    const CLASS_MASK: u16 = 0xFF;
    match item.space {
        SPACE_SOUND => item.b == SOUND_LEVEL,
        SPACE_BANDS => true,
        SPACE_SYNTH => [CLASS_ENVELOPE_STAGE, CLASS_ENVELOPE_LEVEL, CLASS_VOICES].map(u16::from).contains(&(item.c & CLASS_MASK)),
        _ => false,
    }
}

const SOUND_PLAY: u8 = 1;
const SOUND_STOP: u8 = 2;
const SOUND_LOCAL_START: u8 = 3;
const SOUND_MIDI: u8 = 4;
const SOUND_LOCAL_STOP: u8 = 5;
const SOUND_LOAD: u8 = 6;
const SOUND_RELEASE: u8 = 7;
const SOUND_STREAM_OPEN: u8 = 8;
const SOUND_STREAM_CONTROL: u8 = 9;
const SOUND_GAIN: u8 = 10;
const SOUND_SYSTEM_EXCLUSIVE: u8 = 11;
const SOUND_WATCH: u8 = 12;
const SOUND_CLEAR: u8 = 13;
const WATCH_CHANNEL: u8 = 0;
const WATCH_LOCAL: u8 = 1;

/// The lists the decoder watches for a script, each sent whole when it
/// changed and absent when it did not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Watch {
    /// The things whose painting is reported, at most
    /// [`MAX_WATCHED_PAINTINGS`].
    pub painted: Option<Vec<i32>>,
    /// The things that take the wheel, at most [`MAX_WHEEL_THINGS`].
    pub wheel: Option<Vec<i32>>,
}

/// The bits that say which of [`Watch`]'s lists a section holds: the
/// things painted at bit 0 and the wheel's at bit 2. Bit 1 named the
/// drawings whose bounds a step reported, withdrawn (limits audit R-4,
/// DEC-8338: `MAX_TRACKED_DRAWINGS` in `script.rs`), and a section that
/// sets it is refused.
const WATCH_LISTS: usize = 3;
/// The bit of the withdrawn tracked list.
const WATCH_WITHDRAWN: usize = 1;

/// A label for a thing whose record carries none: a teletext sprite or
/// control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    /// The thing's handle.
    pub handle: i32,
    /// Plain text of at most [`MAX_LABEL_BYTES`].
    pub label: String,
}

/// A line of the developer log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    /// Its level, 0 to [`MAX_LOG_LEVEL`].
    pub level: u8,
    /// The context that wrote it.
    pub context: ContextId,
    /// Plain text of at most `MAX_LOG_CHARS` characters.
    pub text: String,
}

/// How a context stands after the step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextState {
    /// Which context.
    pub context: ContextId,
    /// Why it stopped; `None` while it runs.
    pub stopped: Option<FailReason>,
    /// How many callbacks have failed one after another.
    pub failures: u16,
    /// The tick of its earliest timer, so that the decoder wakes for it
    /// and never polls; `None` with no timer.
    pub next_due: Option<u64>,
}

/// The code of a context that runs, where a stopped one has its reason's.
const RUNNING: u8 = 0;

/// One step's whole output. A section that is `None` is absent: the step
/// changed nothing of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Batch {
    /// The number of the step this answers.
    pub sequence: u32,
    /// A verdict for each event of the step, in the events' order.
    pub verdicts: Option<Vec<Verdict>>,
    /// The rows that changed, in rising order.
    pub teletext_rows: Option<Vec<TeletextRow>>,
    /// The open page's local enhancement data, whole.
    pub teletext_enhancement: Option<Vec<Triplet>>,
    /// The page's settings, whole.
    pub teletext_settings: Option<TeletextSettings>,
    /// The page's sprites, whole.
    pub sprites: Option<Vec<Sprite>>,
    /// Animation operations: `show`, `hide`, `look`, `move`, `order`,
    /// `frame`, `cycle` and `stop_cycle`, and never `reset`.
    pub animate: Option<Vec<Operation>>,
    /// ReGIS text to append to the open page's one stream.
    pub regis: Option<Vec<u8>>,
    /// NAPLPS bytes to append.
    pub naplps: Option<NaplpsAppend>,
    /// The page's NAPLPS objects.
    pub naplps_objects: Option<NaplpsObjects>,
    /// Sound operations, in order.
    pub sound: Option<Vec<SoundOperation>>,
    /// The watch lists that changed.
    pub watch: Option<Watch>,
    /// Labels.
    pub labels: Option<Vec<Label>>,
    /// The page's title: plain text of at most [`MAX_TITLE_BYTES`].
    pub title: Option<String>,
    /// Where to navigate: plain text, not empty, of at most
    /// [`MAX_URL_BYTES`], which the decoder reads as a target.
    pub navigate: Option<String>,
    /// Lines for the developer log.
    pub log: Option<Vec<LogLine>>,
    /// How each context stands, in the contexts' order.
    pub state: Option<Vec<ContextState>>,
}

fn bad<T>(what: &'static str) -> Result<T, ProtocolError> {
    Err(ProtocolError::BadValue(what))
}

/// Holds `condition`, or refuses by `what`.
fn hold(condition: bool, what: &'static str) -> Result<(), ProtocolError> {
    if condition { Ok(()) } else { bad(what) }
}

/// Whether each of `numbers` is greater than the one before.
fn rising<T: PartialOrd + Copy>(numbers: impl Iterator<Item = T>) -> bool {
    let mut last = None;
    numbers.into_iter().all(|number| {
        let risen = last.is_none_or(|last| number > last);
        last = Some(number);
        risen
    })
}

/// Whether no two of `numbers` are the same. The lists it is given are a
/// few dozen long at most.
/// Whether no number is given twice: sorted, so that a section of many
/// things, which only its bytes bound (DEC-8009), costs the reader no
/// more than sorting them.
fn distinct(numbers: &[u16]) -> bool {
    let mut sorted = numbers.to_vec();
    sorted.sort_unstable();
    sorted.windows(2).all(|pair| pair.first() != pair.last())
}

fn push_flag_byte(body: &mut Vec<u8>, flags: [bool; 2]) {
    body.push(pack(flags));
}

fn write_verdicts(verdicts: &[Verdict], body: &mut Vec<u8>) -> Result<(), ProtocolError> {
    hold(verdicts.len() <= MAX_STEP_EVENTS, "too many verdicts")?;
    body.extend(verdicts.iter().map(|verdict| pack([verdict.cancelled, verdict.handled])));
    Ok(())
}

fn read_verdicts(section: &mut Fields<'_>) -> Result<Vec<Verdict>, ProtocolError> {
    let bytes = section.rest();
    hold(bytes.len() <= MAX_STEP_EVENTS, "too many verdicts")?;
    bytes
        .iter()
        .map(|&byte| {
            let [cancelled, handled] = unpack(byte, "verdict")?;
            Ok(Verdict { cancelled, handled })
        })
        .collect()
}

fn check_rows(rows: &[TeletextRow]) -> Result<(), ProtocolError> {
    hold(rows.len() <= MAX_SCRIPT_ROWS, "too many rows")?;
    hold(rows.iter().all(|row| (FIRST_SCRIPT_ROW..=LAST_SCRIPT_ROW).contains(&row.row)), "row")?;
    hold(rising(rows.iter().map(|row| row.row)), "rows out of order")?;
    hold(rows.iter().all(|row| row.codes.iter().all(|&code| code <= MAX_ROW_CODE)), "row code")
}

fn write_rows(rows: &[TeletextRow], body: &mut Vec<u8>) -> Result<(), ProtocolError> {
    check_rows(rows)?;
    push_count(body, rows.len(), MAX_SCRIPT_ROWS, "too many rows")?;
    for row in rows {
        body.push(row.row);
        body.extend_from_slice(&row.codes);
    }
    Ok(())
}

fn read_rows(section: &mut Fields<'_>) -> Result<Vec<TeletextRow>, ProtocolError> {
    let count = section.count_u16(MAX_SCRIPT_ROWS, "too many rows")?;
    let mut rows = Vec::with_capacity(count);
    for _ in 0..count {
        rows.push(TeletextRow { row: section.u8()?, codes: section.array()? });
    }
    check_rows(&rows)?;
    Ok(rows)
}

fn check_triplets(triplets: &[Triplet], most: usize) -> Result<(), ProtocolError> {
    hold(triplets.len() <= most, "too many triplets")?;
    let within = |triplet: &Triplet| triplet.address <= MAX_TRIPLET_ADDRESS && triplet.mode <= MAX_TRIPLET_MODE && triplet.data <= MAX_TRIPLET_DATA;
    hold(triplets.iter().all(within), "triplet")
}

fn write_triplets(triplets: &[Triplet], most: usize, body: &mut Vec<u8>) -> Result<(), ProtocolError> {
    check_triplets(triplets, most)?;
    push_count(body, triplets.len(), most, "too many triplets")?;
    for triplet in triplets {
        body.extend_from_slice(&[triplet.address, triplet.mode, triplet.data]);
    }
    Ok(())
}

fn read_triplets(section: &mut Fields<'_>, most: usize) -> Result<Vec<Triplet>, ProtocolError> {
    let count = section.count_u16(most, "too many triplets")?;
    let mut triplets = Vec::with_capacity(count);
    for _ in 0..count {
        let [address, mode, data] = section.array()?;
        triplets.push(Triplet { address, mode, data });
    }
    check_triplets(&triplets, most)?;
    Ok(triplets)
}

impl TeletextSettings {
    fn check(&self) -> Result<(), ProtocolError> {
        hold(self.screen_colour <= LAST_COLOUR_ENTRY && self.row_colour <= LAST_COLOUR_ENTRY, "default colour")?;
        hold(self.colours.len() <= MAX_REDEFINED_COLOURS, "too many colours")?;
        hold(self.colours.iter().all(|&(entry, colour)| entry <= LAST_COLOUR_ENTRY && entry != COLOUR_TRANSPARENT && colour <= MAX_RGB12), "colour")?;
        hold(self.remapping <= LAST_REMAPPING, "colour table re-mapping")?;
        hold(self.side_panels.is_none_or(|panels| panels.left_columns <= LAST_SIDE_PANEL_COLUMNS), "side panel columns")?;
        hold(rising(self.colours.iter().map(|&(entry, _)| entry)), "colours out of order")
    }

    fn write(&self, body: &mut Vec<u8>) -> Result<(), ProtocolError> {
        self.check()?;
        body.extend_from_slice(&[self.screen_colour, self.row_colour, u8::from(self.substitution), self.remapping]);
        let panels = self.side_panels.unwrap_or_default();
        body.extend_from_slice(&[
            u8::from(self.side_panels.is_some()),
            u8::from(panels.left),
            u8::from(panels.right),
            u8::from(panels.status_flag),
            panels.left_columns,
        ]);
        push_count(body, self.colours.len(), MAX_REDEFINED_COLOURS, "too many colours")?;
        for &(entry, colour) in &self.colours {
            body.push(entry);
            body.extend_from_slice(&colour.to_be_bytes());
        }
        Ok(())
    }

    fn read(section: &mut Fields<'_>) -> Result<Self, ProtocolError> {
        let (screen_colour, row_colour, substitution, remapping) = (section.u8()?, section.u8()?, section.flag("substitution")?, section.u8()?);
        let declared = section.flag("side panels")?;
        let panels = TeletextSidePanels {
            left: section.flag("left side panel")?,
            right: section.flag("right side panel")?,
            status_flag: section.flag("side panel status flag")?,
            left_columns: section.u8()?,
        };
        let count = section.count_u16(MAX_REDEFINED_COLOURS, "too many colours")?;
        let mut colours = Vec::with_capacity(count);
        for _ in 0..count {
            colours.push((section.u8()?, section.u16()?));
        }
        let settings = Self { screen_colour, row_colour, substitution, colours, remapping, side_panels: declared.then_some(panels) };
        settings.check()?;
        Ok(settings)
    }
}

impl Sprite {
    fn check(&self) -> Result<(), ProtocolError> {
        hold(self.number >= 1, "sprite number")?;
        hold((1..=LAST_LAYER).contains(&self.layer), "sprite layer")?;
        hold(self.column.unsigned_abs() <= MAX_SPRITE_COLUMN && self.row.unsigned_abs() <= MAX_SPRITE_ROW, "sprite origin")?;
        hold((1..=MAX_SPRITE_WIDTH).contains(&self.width) && (1..=MAX_SPRITE_HEIGHT).contains(&self.height), "sprite size")?;
        hold((1..=MAX_OBJECT_FRAMES).contains(&self.frames.len()), "sprite frames")?;
        hold(self.frames.iter().all(|frame| FrameRef::from_reference(frame.reference()) == Some(*frame)), "sprite frame")
    }
}

fn check_sprites(sprites: &[Sprite]) -> Result<(), ProtocolError> {
    hold(sprites.len() <= MAX_SPRITES, "too many sprites")?;
    sprites.iter().try_for_each(Sprite::check)?;
    let numbers: Vec<u16> = sprites.iter().map(|sprite| sprite.number).collect();
    hold(distinct(&numbers), "sprite numbers")
}

fn write_sprites(sprites: &[Sprite], body: &mut Vec<u8>) -> Result<(), ProtocolError> {
    check_sprites(sprites)?;
    push_count(body, sprites.len(), MAX_SPRITES, "too many sprites")?;
    for sprite in sprites {
        body.extend_from_slice(&sprite.number.to_be_bytes());
        push_flag_byte(body, [sprite.shown, sprite.detectable]);
        body.push(sprite.layer);
        for signed in [sprite.order, sprite.column, sprite.row] {
            body.extend_from_slice(&signed.to_be_bytes());
        }
        body.extend_from_slice(&[sprite.width, sprite.height]);
        push_count(body, sprite.frames.len(), MAX_OBJECT_FRAMES, "sprite frames")?;
        for frame in &sprite.frames {
            body.extend_from_slice(&frame.reference().to_be_bytes());
        }
    }
    Ok(())
}

fn read_sprites(section: &mut Fields<'_>) -> Result<Vec<Sprite>, ProtocolError> {
    let count = section.count_u16(MAX_SPRITES, "too many sprites")?;
    let mut sprites = Vec::with_capacity(count);
    for _ in 0..count {
        let number = section.u16()?;
        let [shown, detectable] = unpack(section.u8()?, "sprite flags")?;
        let (layer, order, column, row, width, height) = (section.u8()?, section.i8()?, section.i8()?, section.i8()?, section.u8()?, section.u8()?);
        let frames = section.count_u16(MAX_OBJECT_FRAMES, "sprite frames")?;
        let frames = (0..frames)
            .map(|_| section.u16().and_then(|reference| FrameRef::from_reference(reference).ok_or(ProtocolError::BadValue("sprite frame"))))
            .collect::<Result<_, _>>()?;
        sprites.push(Sprite { number, shown, detectable, layer, order, column, row, width, height, frames });
    }
    check_sprites(&sprites)?;
    Ok(sprites)
}

/// An operation a script may make: any but `reset`, which is the
/// decoder's own when a thing is replaced.
fn check_operation(operation: &Operation) -> Result<(), ProtocolError> {
    hold(operation.code() != animate::code::RESET && operation.check().is_ok(), "animate operation")
}

fn write_animate(operations: &[Operation], body: &mut Vec<u8>) -> Result<(), ProtocolError> {
    hold(!operations.is_empty(), "animate operations")?;
    push_count(body, operations.len(), MOST_IN_SECTION, "animate operations")?;
    for operation in operations {
        check_operation(operation)?;
        let mut bytes = [0_u8; MAX_OPERATION_BYTES];
        let used = animate::write(operation, &mut bytes).map_err(|_| ProtocolError::BadValue("animate operation"))?;
        body.extend_from_slice(bytes.get(..used).ok_or(ProtocolError::BadValue("animate operation"))?);
    }
    Ok(())
}

fn read_animate(section: &mut Fields<'_>) -> Result<Vec<Operation>, ProtocolError> {
    let count = section.count_within(ANIMATE_OPERATION_LEAST_BYTES, "animate operations")?;
    hold(count >= 1, "animate operations")?;
    let mut rest = section.rest();
    let mut operations = Vec::with_capacity(count);
    for _ in 0..count {
        // The engine's own reader of an operation's bytes (ANIM-6).
        let (operation, used) = animate::read(rest).map_err(|_| ProtocolError::BadValue("animate operation"))?;
        check_operation(&operation)?;
        rest = rest.get(used..).ok_or(ProtocolError::BadValue("animate operation"))?;
        operations.push(operation);
    }
    hold(rest.is_empty(), "payload longer than its fields")?;
    Ok(operations)
}

impl NaplpsAppend {
    fn write(&self, body: &mut Vec<u8>) {
        body.push(u8::from(self.new_generation));
        body.extend_from_slice(&self.bytes);
    }

    fn read(section: &mut Fields<'_>) -> Result<Self, ProtocolError> {
        Ok(Self { new_generation: section.flag("new generation")?, bytes: section.rest().to_vec() })
    }
}

impl NaplpsObject {
    fn check(&self) -> Result<(), ProtocolError> {
        let is_macro = |code: u8| (FIRST_MACRO..=LAST_MACRO).contains(&code);
        hold(self.number >= 1, "object number")?;
        hold((1..=LAST_LAYER).contains(&self.layer), "object layer")?;
        hold((1..=RASTER_WIDTH).contains(&self.width) && (1..=RASTER_HEIGHT).contains(&self.height), "object size")?;
        hold(self.looks.iter().all(|&look| look == 0 || is_macro(look)), "object look")?;
        let frames = match self.kind {
            NaplpsObjectKind::Macro => (1..=MAX_NAPLPS_OBJECT_FRAMES).contains(&self.frames.len()) && self.frames.iter().all(|&frame| is_macro(frame)),
            NaplpsObjectKind::Region => self.frames.is_empty(),
        };
        hold(frames, "object frames")?;
        check_plain(&self.label, MAX_LABEL_BYTES, "label")
    }
}

impl NaplpsObjects {
    fn check(&self) -> Result<(), ProtocolError> {
        // The count first, before any object's own check is paid for.
        hold(self.objects.len() <= MOST_IN_SECTION, "too many objects")?;
        hold(!self.one || (self.objects.len() == 1 && self.title.is_empty()), "one object")?;
        check_plain(&self.title, MAX_TITLE_BYTES, "title")?;
        self.objects.iter().try_for_each(NaplpsObject::check)?;
        let numbers: Vec<u16> = self.objects.iter().map(|object| object.number).collect();
        hold(distinct(&numbers), "object numbers")
    }

    fn write(&self, body: &mut Vec<u8>) -> Result<(), ProtocolError> {
        self.check()?;
        body.push(u8::from(self.one));
        push_bytes(body, self.title.as_bytes())?;
        push_count(body, self.objects.len(), MOST_IN_SECTION, "too many objects")?;
        for object in &self.objects {
            body.extend_from_slice(&object.number.to_be_bytes());
            body.push(match object.kind {
                NaplpsObjectKind::Macro => KIND_MACRO,
                NaplpsObjectKind::Region => KIND_REGION,
            });
            push_flag_byte(body, [object.shown, object.detectable]);
            body.push(object.layer);
            body.extend_from_slice(&object.order.to_be_bytes());
            for signed in [object.x, object.y] {
                body.extend_from_slice(&signed.to_be_bytes());
            }
            for size in [object.width, object.height] {
                body.extend_from_slice(&size.to_be_bytes());
            }
            for signed in [object.origin.0, object.origin.1] {
                body.extend_from_slice(&signed.to_be_bytes());
            }
            body.push(object.cover);
            body.extend_from_slice(&object.looks);
            push_count(body, object.frames.len(), MAX_NAPLPS_OBJECT_FRAMES, "object frames")?;
            body.extend_from_slice(&object.frames);
            push_bytes(body, object.label.as_bytes())?;
        }
        Ok(())
    }

    fn read(section: &mut Fields<'_>) -> Result<Self, ProtocolError> {
        let one = section.flag("one object")?;
        let title = section.string(MAX_TITLE_BYTES, "title")?;
        let count = section.count_within(NAPLPS_OBJECT_LEAST_BYTES, "too many objects")?;
        let mut objects = Vec::with_capacity(count);
        for _ in 0..count {
            let number = section.u16()?;
            let kind = match section.u8()? {
                KIND_MACRO => NaplpsObjectKind::Macro,
                KIND_REGION => NaplpsObjectKind::Region,
                _ => return bad("object kind"),
            };
            let [shown, detectable] = unpack(section.u8()?, "object flags")?;
            let (layer, order) = (section.u8()?, section.i8()?);
            let (x, y, width, height) = (section.i16()?, section.i16()?, section.u16()?, section.u16()?);
            let origin = (section.i16()?, section.i16()?);
            let (cover, looks) = (section.u8()?, section.array()?);
            let frames = section.count_u16(MAX_NAPLPS_OBJECT_FRAMES, "object frames")?;
            let frames = section.take(frames)?.to_vec();
            let label = section.string(MAX_LABEL_BYTES, "label")?;
            objects.push(NaplpsObject { number, kind, shown, detectable, layer, order, x, y, width, height, origin, cover, looks, frames, label });
        }
        let all = Self { one, title, objects };
        all.check()?;
        Ok(all)
    }
}

impl SoundOperation {
    fn check(&self) -> Result<(), ProtocolError> {
        let channel = |channel: u8| usize::from(channel) < AUDIO_CHANNELS;
        let fade = |fade_ms: u16| (MIN_FADE_MS..=MAX_FADE_MS).contains(&fade_ms);
        let family = |code: u8| (FIRST_FAMILY..=LAST_FAMILY).contains(&code) && code != BANK_CODEC;
        let held = match self {
            Self::Play { channel: on, gain, flags, fade_ms, duck, at, .. } => {
                channel(*on) && *gain <= MAX_GAIN && flags & !(PLAY_LOOP | PLAY_AFTER) == 0 && fade(*fade_ms) && *duck <= MAX_DUCK && *at <= MOST_AT
            }
            Self::Stop { channel: on, fade_ms, at } => channel(*on) && fade(*fade_ms) && *at <= MOST_AT,
            Self::Gain { channel: on, gain, fade_ms, at } => channel(*on) && *gain <= MAX_GAIN && fade(*fade_ms) && *at <= MOST_AT,
            Self::LocalStart { local, channel: on, code, variant, gain, fade_ms, duck, option, split, setup, at, .. } => {
                *local != 0
                    && *at <= MOST_AT
                    && channel(*on)
                    && family(*code)
                    && *variant <= MAX_VARIANT
                    // The trusted core's own check of a local start's
                    // instrument (RULE-60), so that nothing the decoder
                    // carries out of a batch is one the core refuses.
                    && crate::audio::check_instrument(*code, *variant, *option, *split).is_ok()
                    && *gain <= MAX_GAIN
                    && fade(*fade_ms)
                    && *duck <= MAX_DUCK
                    && setup.len() <= MOST_SETUP_BYTES
            }
            Self::Midi { local, status, data1, data2, at } => *local != 0 && crate::audio::check_device_midi(*status, *data1, *data2).is_ok() && *at <= MOST_AT,
            Self::SystemExclusive { local, bytes, at } => *local != 0 && whole_system_exclusive(bytes) && *at <= MOST_AT,
            Self::LocalStop { local, fade_ms, at } => *local != 0 && fade(*fade_ms) && *at <= MOST_AT,
            Self::Clear { local } => *local != 0,
            Self::Watch { items, .. } => {
                items.len() <= super::MAX_WATCH_ITEMS
                    && items.iter().filter(|item| is_metered(item)).count() <= super::MAX_WATCHED
                    && items.iter().all(|item| {
                        let target = match item.target {
                            WatchTarget::Channel(on) => channel(on),
                            WatchTarget::Local(local) => local != 0,
                        };
                        let bands = item.space == SPACE_BANDS && matches!(item.target, WatchTarget::Channel(_)) && item.b == 0 && item.c == 0 && item.d == 0;
                        target && (matches!(item.space, SPACE_SOUND | SPACE_SYNTH) || bands)
                    })
            }
            Self::Load { .. } | Self::Release { .. } => true,
            Self::StreamOpen { channel: on, from_ms, gain, flags, rate, .. } => {
                channel(*on) && *from_ms <= MAX_STREAM_MILLISECONDS && *gain <= MAX_GAIN && flags & !STREAM_PAUSED == 0 && is_stream_rate(*rate)
            }
            Self::StreamControl { control, value, .. } => match control {
                StreamControl::Seek => *value <= MAX_STREAM_MILLISECONDS,
                StreamControl::Gain => *value <= u32::from(MAX_GAIN),
                StreamControl::Rate => u16::try_from(*value).is_ok_and(is_stream_rate),
                StreamControl::Play | StreamControl::Pause | StreamControl::Stop => *value == 0,
            },
        };
        hold(held, "sound operation")
    }
}

/// Whether `rate` is a stream's playback rate, in hundredths
/// (DEC-8300 item 5).
fn is_stream_rate(rate: u16) -> bool {
    (MIN_STREAM_RATE..=MAX_STREAM_RATE).contains(&rate)
}

fn write_sound(operations: &[SoundOperation], body: &mut Vec<u8>) -> Result<(), ProtocolError> {
    push_count(body, operations.len(), MAX_SOUND_OPERATIONS, "too many sound operations")?;
    hold(operations.iter().filter(|operation| operation.is_command()).count() <= SOUND_COMMANDS, "too many sound commands")?;
    for operation in operations {
        operation.check()?;
        match operation {
            SoundOperation::Play { context, channel, sound, gain, flags, fade_ms, duck, local, at } => {
                body.extend_from_slice(&[SOUND_PLAY, context.code(), *channel, *sound, *gain, *flags]);
                body.extend_from_slice(&fade_ms.to_be_bytes());
                body.push(*duck);
                body.extend_from_slice(&local.to_be_bytes());
                body.extend_from_slice(&at.to_be_bytes());
            }
            SoundOperation::Stop { channel, fade_ms, at } => {
                body.extend_from_slice(&[SOUND_STOP, *channel]);
                body.extend_from_slice(&fade_ms.to_be_bytes());
                body.extend_from_slice(&at.to_be_bytes());
            }
            SoundOperation::Gain { channel, gain, fade_ms, at } => {
                body.extend_from_slice(&[SOUND_GAIN, *channel, *gain]);
                body.extend_from_slice(&fade_ms.to_be_bytes());
                body.extend_from_slice(&at.to_be_bytes());
            }
            SoundOperation::LocalStart { context, local, channel, code, variant, gain, fade_ms, duck, option, split, setup, at } => {
                body.extend_from_slice(&[SOUND_LOCAL_START, context.code()]);
                body.extend_from_slice(&local.to_be_bytes());
                body.extend_from_slice(&[*channel, *code, *variant, *gain]);
                body.extend_from_slice(&fade_ms.to_be_bytes());
                body.extend_from_slice(&[*duck, *option, *split]);
                push_bytes(body, setup)?;
                body.extend_from_slice(&at.to_be_bytes());
            }
            SoundOperation::Midi { local, status, data1, data2, at } => {
                body.push(SOUND_MIDI);
                body.extend_from_slice(&local.to_be_bytes());
                body.extend_from_slice(&[*status, *data1, *data2]);
                body.extend_from_slice(&at.to_be_bytes());
            }
            SoundOperation::SystemExclusive { local, bytes, at } => {
                body.push(SOUND_SYSTEM_EXCLUSIVE);
                body.extend_from_slice(&local.to_be_bytes());
                push_bytes(body, bytes)?;
                body.extend_from_slice(&at.to_be_bytes());
            }
            SoundOperation::LocalStop { local, fade_ms, at } => {
                body.push(SOUND_LOCAL_STOP);
                body.extend_from_slice(&local.to_be_bytes());
                body.extend_from_slice(&fade_ms.to_be_bytes());
                body.extend_from_slice(&at.to_be_bytes());
            }
            SoundOperation::Clear { local } => {
                body.push(SOUND_CLEAR);
                body.extend_from_slice(&local.to_be_bytes());
            }
            SoundOperation::Watch { context, items } => {
                body.extend_from_slice(&[SOUND_WATCH, context.code()]);
                push_count(body, items.len(), super::MAX_WATCH_ITEMS, "too many watched values")?;
                for item in items {
                    match item.target {
                        WatchTarget::Channel(channel) => body.extend_from_slice(&[WATCH_CHANNEL, 0, channel]),
                        WatchTarget::Local(local) => {
                            body.push(WATCH_LOCAL);
                            body.extend_from_slice(&local.to_be_bytes());
                        }
                    }
                    body.push(item.space);
                    for field in [item.b, item.c, item.d] {
                        body.extend_from_slice(&field.to_be_bytes());
                    }
                }
            }
            SoundOperation::Load { context, load, name } => {
                body.extend_from_slice(&[SOUND_LOAD, context.code()]);
                body.extend_from_slice(&load.to_be_bytes());
                push_name(body, name)?;
            }
            SoundOperation::Release { load } => {
                body.push(SOUND_RELEASE);
                body.extend_from_slice(&load.to_be_bytes());
            }
            SoundOperation::StreamOpen { context, stream, channel, from_ms, gain, flags, rate, name } => {
                body.extend_from_slice(&[SOUND_STREAM_OPEN, context.code(), *stream, *channel]);
                body.extend_from_slice(&from_ms.to_be_bytes());
                body.extend_from_slice(&[*gain, *flags]);
                body.extend_from_slice(&rate.to_be_bytes());
                push_name(body, name)?;
            }
            SoundOperation::StreamControl { stream, control, value } => {
                body.extend_from_slice(&[SOUND_STREAM_CONTROL, *stream, control.code()]);
                body.extend_from_slice(&value.to_be_bytes());
            }
        }
    }
    Ok(())
}

fn read_watch_items(section: &mut Fields<'_>) -> Result<Vec<WatchItem>, ProtocolError> {
    let count = section.count_u16(super::MAX_WATCH_ITEMS, "too many watched values")?;
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        let target = match section.u8()? {
            WATCH_CHANNEL => {
                hold(section.u8()? == 0, "watch target")?;
                WatchTarget::Channel(section.u8()?)
            }
            WATCH_LOCAL => WatchTarget::Local(section.u16()?),
            _ => return bad("watch target"),
        };
        items.push(WatchItem { target, space: section.u8()?, b: section.u16()?, c: section.u16()?, d: section.u16()? });
    }
    Ok(items)
}

fn read_sound(section: &mut Fields<'_>) -> Result<Vec<SoundOperation>, ProtocolError> {
    let count = section.count_u16(MAX_SOUND_OPERATIONS, "too many sound operations")?;
    let mut operations = Vec::with_capacity(count);
    for _ in 0..count {
        let operation = match section.u8()? {
            SOUND_PLAY => SoundOperation::Play {
                context: ContextId::of(section.u8()?)?,
                channel: section.u8()?,
                sound: section.u8()?,
                gain: section.u8()?,
                flags: section.u8()?,
                fade_ms: section.u16()?,
                duck: section.u8()?,
                local: section.u16()?,
                at: section.u16()?,
            },
            SOUND_STOP => SoundOperation::Stop { channel: section.u8()?, fade_ms: section.u16()?, at: section.u16()? },
            SOUND_GAIN => SoundOperation::Gain { channel: section.u8()?, gain: section.u8()?, fade_ms: section.u16()?, at: section.u16()? },
            SOUND_LOCAL_START => SoundOperation::LocalStart {
                context: ContextId::of(section.u8()?)?,
                local: section.u16()?,
                channel: section.u8()?,
                code: section.u8()?,
                variant: section.u8()?,
                gain: section.u8()?,
                fade_ms: section.u16()?,
                duck: section.u8()?,
                option: section.u8()?,
                split: section.u8()?,
                setup: section.bytes(MOST_SETUP_BYTES, "setup block")?.to_vec(),
                at: section.u16()?,
            },
            SOUND_MIDI => SoundOperation::Midi { local: section.u16()?, status: section.u8()?, data1: section.u8()?, data2: section.u8()?, at: section.u16()? },
            SOUND_SYSTEM_EXCLUSIVE => SoundOperation::SystemExclusive {
                local: section.u16()?,
                bytes: section.bytes(MOST_MESSAGE_BYTES, "system exclusive")?.to_vec(),
                at: section.u16()?,
            },
            SOUND_LOCAL_STOP => SoundOperation::LocalStop { local: section.u16()?, fade_ms: section.u16()?, at: section.u16()? },
            SOUND_CLEAR => SoundOperation::Clear { local: section.u16()? },
            SOUND_WATCH => SoundOperation::Watch { context: ContextId::of(section.u8()?)?, items: read_watch_items(section)? },
            SOUND_LOAD => SoundOperation::Load { context: ContextId::of(section.u8()?)?, load: section.u16()?, name: read_name(section)? },
            SOUND_RELEASE => SoundOperation::Release { load: section.u16()? },
            SOUND_STREAM_OPEN => SoundOperation::StreamOpen {
                context: ContextId::of(section.u8()?)?,
                stream: section.u8()?,
                channel: section.u8()?,
                from_ms: section.u32()?,
                gain: section.u8()?,
                flags: section.u8()?,
                rate: section.u16()?,
                name: read_name(section)?,
            },
            SOUND_STREAM_CONTROL => SoundOperation::StreamControl { stream: section.u8()?, control: StreamControl::of(section.u8()?)?, value: section.u32()? },
            _ => return bad("sound operation"),
        };
        operation.check()?;
        operations.push(operation);
    }
    hold(operations.iter().filter(|operation| operation.is_command()).count() <= SOUND_COMMANDS, "too many sound commands")?;
    Ok(operations)
}

impl Watch {
    /// The lists with their bounds, in the order of the bits that say
    /// which are held.
    fn lists(&self) -> [(&Option<Vec<i32>>, usize); WATCH_LISTS] {
        [(&self.painted, MAX_WATCHED_PAINTINGS), (&None, 0), (&self.wheel, MAX_WHEEL_THINGS)]
    }

    fn write(&self, body: &mut Vec<u8>) -> Result<(), ProtocolError> {
        let lists = self.lists();
        // A section that held no list would say nothing.
        hold(lists.iter().any(|(list, _)| list.is_some()), "watch lists")?;
        body.push(pack(lists.map(|(list, _)| list.is_some())));
        for (list, most) in lists {
            if let Some(handles) = list {
                push_handles(body, handles, most, "too many watched")?;
            }
        }
        Ok(())
    }

    fn read(section: &mut Fields<'_>) -> Result<Self, ProtocolError> {
        let held: [bool; WATCH_LISTS] = unpack(section.u8()?, "watch lists")?;
        hold(held.contains(&true) && !held.get(WATCH_WITHDRAWN).copied().unwrap_or(false), "watch lists")?;
        let mut watch = Self::default();
        let bounds = watch.lists().map(|(_, most)| most);
        let mut withdrawn = None;
        for ((list, held), most) in [&mut watch.painted, &mut withdrawn, &mut watch.wheel].into_iter().zip(held).zip(bounds) {
            if held {
                *list = Some(take_handles(section, most, "too many watched")?);
            }
        }
        Ok(watch)
    }
}

fn write_labels(labels: &[Label], body: &mut Vec<u8>) -> Result<(), ProtocolError> {
    push_count(body, labels.len(), MAX_LABELS, "too many labels")?;
    for label in labels {
        check_plain(&label.label, MAX_LABEL_BYTES, "label")?;
        body.extend_from_slice(&label.handle.to_be_bytes());
        push_bytes(body, label.label.as_bytes())?;
    }
    Ok(())
}

fn read_labels(section: &mut Fields<'_>) -> Result<Vec<Label>, ProtocolError> {
    let count = section.count_u16(MAX_LABELS, "too many labels")?;
    let mut labels = Vec::with_capacity(count);
    for _ in 0..count {
        let label = Label { handle: section.i32()?, label: section.string(MAX_LABEL_BYTES, "label")? };
        check_plain(&label.label, MAX_LABEL_BYTES, "label")?;
        labels.push(label);
    }
    Ok(labels)
}

fn check_target(target: &str) -> Result<(), ProtocolError> {
    hold(!target.is_empty(), "navigation target")?;
    check_plain(target, MAX_URL_BYTES, "navigation target")
}

fn write_log(lines: &[LogLine], body: &mut Vec<u8>) -> Result<(), ProtocolError> {
    push_count(body, lines.len(), MAX_LOG_LINES, "too many log lines")?;
    for line in lines {
        hold(line.level <= MAX_LOG_LEVEL, "log level")?;
        check_log(&line.text)?;
        body.extend_from_slice(&[line.level, line.context.code()]);
        push_bytes(body, line.text.as_bytes())?;
    }
    Ok(())
}

fn read_log(section: &mut Fields<'_>) -> Result<Vec<LogLine>, ProtocolError> {
    let count = section.count_u16(MAX_LOG_LINES, "too many log lines")?;
    let mut lines = Vec::with_capacity(count);
    for _ in 0..count {
        let level = section.u8()?;
        hold(level <= MAX_LOG_LEVEL, "log level")?;
        let line = LogLine { level, context: ContextId::of(section.u8()?)?, text: section.string(MAX_LOG_BYTES, "log line")? };
        check_log(&line.text)?;
        lines.push(line);
    }
    Ok(lines)
}

fn check_states(states: &[ContextState]) -> Result<(), ProtocolError> {
    hold(states.len() <= CONTEXTS, "too many contexts")?;
    hold(rising(states.iter().map(|state| state.context)), "contexts out of order")
}

fn write_states(states: &[ContextState], body: &mut Vec<u8>) -> Result<(), ProtocolError> {
    check_states(states)?;
    push_count(body, states.len(), CONTEXTS, "too many contexts")?;
    for state in states {
        body.extend_from_slice(&[state.context.code(), state.stopped.map_or(RUNNING, FailReason::code)]);
        body.extend_from_slice(&state.failures.to_be_bytes());
        body.push(u8::from(state.next_due.is_some()));
        body.extend_from_slice(&state.next_due.unwrap_or_default().to_be_bytes());
    }
    Ok(())
}

fn read_states(section: &mut Fields<'_>) -> Result<Vec<ContextState>, ProtocolError> {
    let count = section.count_u16(CONTEXTS, "too many contexts")?;
    let mut states = Vec::with_capacity(count);
    for _ in 0..count {
        let context = ContextId::of(section.u8()?)?;
        let stopped = match section.u8()? {
            RUNNING => None,
            reason => Some(FailReason::of(reason)?),
        };
        let failures = section.u16()?;
        let (timed, due) = (section.flag("next due")?, section.u64()?);
        // One way to say "no timer": the tick is then 0.
        hold(timed || due == 0, "next due")?;
        states.push(ContextState { context, stopped, failures, next_due: timed.then_some(due) });
    }
    check_states(&states)?;
    Ok(states)
}

/// Appends a section to `payload`: its tag, its body's length and its
/// body, which `write` fills.
fn section(payload: &mut Vec<u8>, tag: u8, write: impl FnOnce(&mut Vec<u8>) -> Result<(), ProtocolError>) -> Result<(), ProtocolError> {
    let mut body = Vec::new();
    write(&mut body)?;
    payload.push(tag);
    push_bytes(payload, &body)
}

impl Batch {
    /// A batch for the step `sequence` that changes nothing.
    #[must_use]
    pub fn new(sequence: u32) -> Self {
        Self { sequence, ..Self::default() }
    }

    /// The batch as a payload.
    ///
    /// # Errors
    /// [`ProtocolError::BadValue`] naming the first field out of its
    /// bounds, and [`ProtocolError::TooLong`] for a batch of more than
    /// [`MAX_BATCH_BYTES`].
    pub(crate) fn write(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut payload = self.sequence.to_be_bytes().to_vec();
        let out = &mut payload;
        if let Some(verdicts) = &self.verdicts {
            section(out, VERDICTS, |body| write_verdicts(verdicts, body))?;
        }
        if let Some(rows) = &self.teletext_rows {
            section(out, TELETEXT_ROWS, |body| write_rows(rows, body))?;
        }
        if let Some(triplets) = &self.teletext_enhancement {
            section(out, TELETEXT_ENHANCEMENT, |body| write_triplets(triplets, MAX_LOCAL_TRIPLETS, body))?;
        }
        if let Some(settings) = &self.teletext_settings {
            section(out, TELETEXT_SETTINGS, |body| settings.write(body))?;
        }
        if let Some(sprites) = &self.sprites {
            section(out, SPRITES, |body| write_sprites(sprites, body))?;
        }
        if let Some(operations) = &self.animate {
            section(out, ANIMATE, |body| write_animate(operations, body))?;
        }
        if let Some(text) = &self.regis {
            section(out, REGIS, |body| {
                body.extend_from_slice(text);
                Ok(())
            })?;
        }
        if let Some(naplps) = &self.naplps {
            section(out, NAPLPS, |body| {
                naplps.write(body);
                Ok(())
            })?;
        }
        if let Some(objects) = &self.naplps_objects {
            section(out, NAPLPS_OBJECTS, |body| objects.write(body))?;
        }
        if let Some(operations) = &self.sound {
            section(out, SOUND, |body| write_sound(operations, body))?;
        }
        if let Some(watch) = &self.watch {
            section(out, WATCH, |body| watch.write(body))?;
        }
        if let Some(labels) = &self.labels {
            section(out, LABELS, |body| write_labels(labels, body))?;
        }
        if let Some(title) = &self.title {
            check_plain(title, MAX_TITLE_BYTES, "title")?;
            section(out, TITLE, |body| {
                body.extend_from_slice(title.as_bytes());
                Ok(())
            })?;
        }
        if let Some(target) = &self.navigate {
            check_target(target)?;
            section(out, NAVIGATE, |body| {
                body.extend_from_slice(target.as_bytes());
                Ok(())
            })?;
        }
        if let Some(lines) = &self.log {
            section(out, LOG, |body| write_log(lines, body))?;
        }
        if let Some(states) = &self.state {
            section(out, STATE, |body| write_states(states, body))?;
        }
        if payload.len() > MAX_BATCH_BYTES { Err(ProtocolError::TooLong(payload.len())) } else { Ok(payload) }
    }

    /// Reads a batch's payload: its sections each at most once and in
    /// their order, each read to its exact length.
    pub(crate) fn read(fields: &mut Fields<'_>) -> Result<Self, ProtocolError> {
        let mut batch = Self::new(fields.u32()?);
        let mut last = 0_u8;
        while !fields.is_empty() {
            let tag = fields.u8()?;
            // Rising tags: none twice, none out of its place.
            hold(tag > last, "section order")?;
            last = tag;
            let mut body = Fields::new(fields.bytes(MAX_BATCH_BYTES, "section length")?);
            let text = |body: &mut Fields<'_>, what| core::str::from_utf8(body.rest()).map(str::to_owned).map_err(|_| ProtocolError::BadValue(what));
            match tag {
                VERDICTS => batch.verdicts = Some(read_verdicts(&mut body)?),
                TELETEXT_ROWS => batch.teletext_rows = Some(read_rows(&mut body)?),
                TELETEXT_ENHANCEMENT => batch.teletext_enhancement = Some(read_triplets(&mut body, MAX_LOCAL_TRIPLETS)?),
                TELETEXT_SETTINGS => batch.teletext_settings = Some(TeletextSettings::read(&mut body)?),
                SPRITES => batch.sprites = Some(read_sprites(&mut body)?),
                ANIMATE => batch.animate = Some(read_animate(&mut body)?),
                REGIS => batch.regis = Some(body.rest().to_vec()),
                NAPLPS => batch.naplps = Some(NaplpsAppend::read(&mut body)?),
                NAPLPS_OBJECTS => batch.naplps_objects = Some(NaplpsObjects::read(&mut body)?),
                SOUND => batch.sound = Some(read_sound(&mut body)?),
                WATCH => batch.watch = Some(Watch::read(&mut body)?),
                LABELS => batch.labels = Some(read_labels(&mut body)?),
                TITLE => {
                    let title = text(&mut body, "title")?;
                    check_plain(&title, MAX_TITLE_BYTES, "title")?;
                    batch.title = Some(title);
                }
                NAVIGATE => {
                    let target = text(&mut body, "navigation target")?;
                    check_target(&target)?;
                    batch.navigate = Some(target);
                }
                LOG => batch.log = Some(read_log(&mut body)?),
                STATE => batch.state = Some(read_states(&mut body)?),
                _ => return bad("section"),
            }
            body.end()?;
        }
        Ok(batch)
    }
}
