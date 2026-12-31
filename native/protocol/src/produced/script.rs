//! The script link's messages as their producers make them (REQ-8058 part
//! 4(b)): a decoder's [`ToScriptHost`] (its opening of a context, its
//! script's source, its steps) and a script host's [`FromScriptHost`] (its
//! readiness, its batches, a context's failure), each field within the
//! bound its type documents and the rules its producer holds itself to.
//!
//! Where a producer cleans what it is given before it sends it, the maker
//! cleans the same way, from the same raw input: a sound's label, which
//! the decoder reads from a channel's sound file, is made as the decoder
//! makes it (`decoder/src/engine/script_sound.rs`), not as the reader
//! would like it.
//!
//! Also the makers of the sound files' asks and answers
//! ([`sound_ask`], [`sound_answer`]), which the decoder's pipes to and from
//! the trusted core carry.

use std::collections::BTreeSet;

use neoteletext_audio::record::SYNTH8_KEYS_SPLIT;
use neoteletext_audio::{Codec, MAX_FADE_MS, MIN_FADE_MS};
use neoteletext_core::consts::{COLOUR_TRANSPARENT, COLUMNS, MAX_SOUND_STEM, MIN_SOUND_STEM, SOUND_EXTENSION};
use neoteletext_core::limits::{FIRST_PAGE_ADDRESS, LAST_LAYER, LAST_PAGE_ADDRESS};
use neoteletext_core::types::SoundName;
use neoteletext_rules::animate::{Operation, OperationKind};
use neoteletext_rules::limits::{
    AUDIO_CHANNELS, BANK_CODEC, FIRST_FAMILY, KEEP_LAYER, LAST_FAMILY, LAST_SUBCODE, MAX_CONTROL, MAX_CYCLE_PERIOD, MAX_GAIN, MAX_LAYER, MAX_LOOK, MAX_MIDI_DATA,
    MAX_VARIANT,
};
use neoteletext_rules::table::{Target, TargetKind};

use super::Source;
use crate::audio::REAL_TIME_STATUSES;
use crate::script::batch::{
    Batch, ContextState, FIRST_MACRO, FIRST_SCRIPT_ROW, FrameRef, LAST_COLOUR_ENTRY, LAST_MACRO, LAST_REMAPPING, LAST_SCRIPT_ROW, LAST_SIDE_PANEL_COLUMNS, LOOKS,
    Label, LogLine, MAX_BATCH_BYTES, MAX_DUCK, MAX_LABELS, MAX_LOCAL_TRIPLETS, MAX_LOG_LEVEL, MAX_OBJECT_FRAMES, MAX_REDEFINED_COLOURS, MAX_RGB12, MAX_ROW_CODE, MAX_SPRITE_COLUMN,
    MAX_SPRITE_HEIGHT, MAX_SPRITE_ROW, MAX_SPRITE_WIDTH, MAX_SPRITES, MAX_TRIPLET_ADDRESS, MAX_TRIPLET_DATA, MAX_TRIPLET_MODE, MAX_WHEEL_THINGS, MIDI_STATUSES,
    MOST_AT, MOST_IN_SECTION, MOST_MESSAGE_BYTES, MOST_SETUP_BYTES, NaplpsAppend, NaplpsObject, NaplpsObjectKind, NaplpsObjects, RASTER_HEIGHT, RASTER_WIDTH,
    SOUND_COMMANDS, SPACE_SOUND, SPACE_SYNTH, SoundOperation, Sprite, TeletextRow, TeletextSettings, TeletextSidePanels, Triplet, Verdict, Watch, WatchItem,
    WatchTarget, is_metered,
};
use crate::script::sound::{
    FetchFailure, LoadOutcome, LoadedSound, MAX_SOUND_FILE_BYTES, MAX_SOUND_FILES, MAX_SOUND_LABEL_BYTES, MAX_SOUND_PIECE_BYTES, MAX_SOUNDS_PER_FILE,
    MAX_STREAM_FILE_BYTES, MAX_STREAM_MILLISECONDS, MAX_STREAM_PIECE_BYTES, PLAY_AFTER, PLAY_LOOP, SCRIPT_SOUND_HANDLES, STREAM_BUFFER_BYTES, STREAM_PAUSED,
    SoundAnswer, SoundAsk, SoundPiece, StreamControl, StreamReport, StreamState,
};
use crate::script::{
    AudioValues, Bounds, ContextFlags, ContextId, ContextOpen, Event, EventKind, FailReason, FaultReport, FromScriptHost, LINK_VERSION, Level,
    MAX_BOUND_NAME_BYTES, MAX_CYCLE_ENDS, MAX_EVENT_PAYLOAD_BYTES, MAX_KEY_ASKS, MAX_KEY_NAME_BYTES, MAX_LABEL_BYTES, MAX_LANGUAGE_BYTES, MAX_LOG_BYTES,
    MAX_LOG_CHARS, MAX_LOG_LINES, MAX_SCRIPT_BYTES, MAX_SOUND_HANDLES, MAX_SOUND_REPORTS, MAX_SOURCE_PIECE_BYTES, MAX_STEP_EVENTS, MAX_STEP_FAULTS,
    MAX_TICK_DIVISOR, MAX_TITLE_BYTES, MAX_TRACKED_DRAWINGS, MAX_WATCH_ITEMS, MAX_WATCHED, MAX_WATCHED_PAINTINGS, MAX_ZONE_MINUTES, Refusal, Renderer, SEED_BYTES,
    SoundReport, Step, StepFlags, ToScriptHost,
};
use crate::sound::{MOST_PERCENT, RenderShare};
use crate::web::MAX_URL_BYTES;

// The kinds of a decoder's message to its script host, as this maker
// numbers them.
const HELLO: usize = 0;
const CONTEXT_OPEN: usize = 1;
const SOURCE: usize = 2;
const STEP: usize = 3;
const CONTEXT_CLOSE: usize = 4;
const SHUTDOWN: usize = 5;
/// How many kinds a decoder sends its script host.
pub(super) const TO_HOST_KINDS: usize = 6;

// The kinds of a script host's message to its decoder.
const READY: usize = 0;
const BATCH: usize = 1;
const FAILED: usize = 2;
/// How many kinds a script host sends its decoder.
pub(super) const FROM_HOST_KINDS: usize = 3;

/// The characters of a sound file's stem: section 12.2's grammar, as the
/// engine's `SoundName::parse` holds it (letters, digits, `-` and `_`).
const STEM_CHARACTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
/// The characters of a language tag as a context is told it: BCP 47's
/// letters, digits and hyphens (`crate::script::is_language_tag`).
const LANGUAGE_CHARACTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-";
/// The characters of a bound's name: capital letters, digits and
/// underscores, as the specification's section 10.6 names its bounds.
const BOUND_NAME_CHARACTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_";
/// What stands for a text that must not be empty when the bytes drawn
/// made it so: any one plain character would do.
const FILLER: char = 'a';
/// The bits of an object reference the engine's `FrameRef` packs: a 9-bit
/// object number, 2 bits of kind and 2 of source (EN 300 706 Table 28);
/// the rest are reserved, and a reference with any set names no frame.
const FRAME_REFERENCE_BITS: u16 = 0x1FFF;
/// How many references are drawn for a frame before giving up: about one
/// in two of the 13-bit references names a frame (an illegal source or
/// kind names none), so this many fail together almost never.
const FRAME_ATTEMPTS: usize = 16;
/// The channel pressure status's kind (MIDI 1.0, "Channel Voice
/// Messages"): it has one data byte, so the second is 0.
const CHANNEL_PRESSURE: u8 = 0xD0;
/// The bits of a channel voice status that name its MIDI channel (MIDI
/// 1.0): the low four.
const MIDI_CHANNEL_BITS: u8 = 0x0F;
/// The end of a system exclusive message (MIDI 1.0, "System Exclusive").
const END_OF_EXCLUSIVE: u8 = 0xF7;
/// The synth6581 family's last clock, `CLOCK_NTSC` of the engine's
/// `synth6581::interface` (S6581-39), which the script host holds a start's
/// option to; this crate does not link that crate.
const SYNTH6581_LAST_CLOCK: u8 = 1;

/// A number from `least` to `most`, biased to the edges.
pub(super) fn within_u8(source: &mut Source<'_>, least: u8, most: u8) -> u8 {
    u8::try_from(source.within(u64::from(least), u64::from(most))).unwrap_or(least)
}

/// A number from `least` to `most`, biased to the edges.
pub(super) fn within_u16(source: &mut Source<'_>, least: u16, most: u16) -> u16 {
    u16::try_from(source.within(u64::from(least), u64::from(most))).unwrap_or(least)
}

/// A number from `least` to `most`, biased to the edges.
pub(super) fn within_u32(source: &mut Source<'_>, least: u32, most: u32) -> u32 {
    u32::try_from(source.within(u64::from(least), u64::from(most))).unwrap_or(least)
}

/// A number from `least` to `most`, biased to the edges.
pub(super) fn within_usize(source: &mut Source<'_>, least: usize, most: usize) -> usize {
    let wide = |number: usize| u64::try_from(number).unwrap_or(u64::MAX);
    usize::try_from(source.within(wide(least), wide(most))).unwrap_or(least)
}

/// A signed number from `least` to `most`, biased to the edges.
fn within_i8(source: &mut Source<'_>, least: i8, most: i8) -> i8 {
    i8::try_from(source.within_signed(i64::from(least), i64::from(most))).unwrap_or(least)
}

/// Either context.
pub(super) fn context(source: &mut Source<'_>) -> ContextId {
    source.pick(ContextId::ALL).unwrap_or(ContextId::Page)
}

/// `least` to `most` bytes of `alphabet`, which is ASCII.
pub(super) fn from_alphabet(source: &mut Source<'_>, alphabet: &[u8], least: usize, most: usize) -> String {
    let length = within_usize(source, least, most);
    let bytes: Vec<u8> = (0..length).map(|_| source.pick(alphabet).unwrap_or_default()).collect();
    String::from_utf8(bytes).unwrap_or_default()
}

/// Plain text of 1 to `most` bytes.
pub(super) fn some_plain(source: &mut Source<'_>, most: usize) -> String {
    let text = source.plain(most);
    if text.is_empty() { FILLER.to_string() } else { text }
}

/// Up to `most` bytes of any text, control characters among it, cut at a
/// character's boundary.
pub(super) fn any_text(source: &mut Source<'_>, most: usize) -> String {
    let room = source.count(most);
    let mut text = String::new();
    while !source.is_empty() {
        let drawn = source.u32().checked_rem(u32::from(char::MAX).saturating_add(1)).unwrap_or(0);
        let character = char::from_u32(drawn).unwrap_or(char::REPLACEMENT_CHARACTER);
        if text.len().saturating_add(character.len_utf8()) > room {
            break;
        }
        text.push(character);
    }
    text
}

/// A line for the developer log, as the script host cleans one: plain, and
/// at most [`MAX_LOG_CHARS`] characters.
fn log_text(source: &mut Source<'_>) -> String {
    source.plain(MAX_LOG_BYTES).chars().take(MAX_LOG_CHARS).collect()
}

/// An audio channel.
fn audio_channel(source: &mut Source<'_>) -> u8 {
    within_u8(source, 0, u8::try_from(AUDIO_CHANNELS.saturating_sub(1)).unwrap_or(0))
}

/// A page a channel may have: a page address that no reserved number
/// takes (`interface_core::channel::is_channel_page`).
fn channel_page(source: &mut Source<'_>) -> u16 {
    let page = within_u16(source, FIRST_PAGE_ADDRESS, LAST_PAGE_ADDRESS);
    if interface_core::channel::is_channel_page(page) { page } else { FIRST_PAGE_ADDRESS }
}

/// A sound file's name, by the grammar of section 12.2; none only if the
/// engine's reader refused a name of that grammar.
fn sound_name(source: &mut Source<'_>) -> Option<SoundName> {
    let mut name = from_alphabet(source, STEM_CHARACTERS, MIN_SOUND_STEM, MAX_SOUND_STEM);
    name.push_str(SOUND_EXTENSION);
    SoundName::parse(name.as_bytes())
}

/// A label the decoder makes of a label's bytes in a channel's sound
/// file: read lossily as UTF-8 and its control characters dropped
/// (`decoder/src/engine/script_sound.rs`, and `decoder/src/scripts/sound.rs`
/// for a stream's), from 1 to the record's `MAX_LABEL` bytes of any
/// value, as the engine's `check_sounds` takes them.
fn decoder_label(source: &mut Source<'_>) -> String {
    let length = within_usize(source, 1, MAX_SOUND_LABEL_BYTES);
    String::from_utf8_lossy(&source.exactly(length)).chars().filter(|character| !character.is_control()).collect()
}

/// Makes a decoder's message to its script host of the kind numbered
/// `kind`.
pub(super) fn make_to_host(kind: usize, source: &mut Source<'_>) -> Option<ToScriptHost> {
    Some(match kind {
        // The decoder's end of the link says its own version, once
        // (`crate::script::link::HostLink`).
        HELLO => ToScriptHost::Hello { link_version: LINK_VERSION },
        CONTEXT_OPEN => ToScriptHost::ContextOpen(Box::new(context_open(source))),
        SOURCE => {
            let length = within_usize(source, 1, MAX_SOURCE_PIECE_BYTES);
            let offset = within_usize(source, 0, MAX_SCRIPT_BYTES.saturating_sub(length));
            ToScriptHost::Source { context: context(source), offset: u32::try_from(offset).unwrap_or(0), bytes: source.exactly(length) }
        }
        STEP => ToScriptHost::Step(Box::new(step(source))),
        CONTEXT_CLOSE => ToScriptHost::ContextClose(context(source)),
        SHUTDOWN => ToScriptHost::Shutdown,
        _ => return None,
    })
}

/// Makes a script host's message to its decoder of the kind numbered
/// `kind`.
pub(super) fn make_from_host(kind: usize, source: &mut Source<'_>) -> Option<FromScriptHost> {
    Some(match kind {
        READY => FromScriptHost::Ready { link_version: LINK_VERSION, api_max: source.u16() },
        BATCH => FromScriptHost::Batch(Box::new(batch(source))),
        FAILED => FromScriptHost::Failed {
            context: context(source),
            reason: source.pick(FailReason::ALL).unwrap_or(FailReason::Link),
            text: log_text(source),
        },
        _ => return None,
    })
}

/// The kind number of a decoder's message to its script host.
#[cfg(test)]
pub(super) const fn to_host_kind(message: &ToScriptHost) -> usize {
    match message {
        ToScriptHost::Hello { .. } => HELLO,
        ToScriptHost::ContextOpen(_) => CONTEXT_OPEN,
        ToScriptHost::Source { .. } => SOURCE,
        ToScriptHost::Step(_) => STEP,
        ToScriptHost::ContextClose(_) => CONTEXT_CLOSE,
        ToScriptHost::Shutdown => SHUTDOWN,
    }
}

/// The kind number of a script host's message to its decoder.
#[cfg(test)]
pub(super) const fn from_host_kind(message: &FromScriptHost) -> usize {
    match message {
        FromScriptHost::Ready { .. } => READY,
        FromScriptHost::Batch(_) => BATCH,
        FromScriptHost::Failed { .. } => FAILED,
    }
}

/// A context's opening, as the decoder makes it from the page and the
/// script's manifest.
fn context_open(source: &mut Source<'_>) -> ContextOpen {
    let flags = ContextFlags {
        pointer_press: source.bool(),
        pointer_move: source.bool(),
        wheel: source.bool(),
        text: source.bool(),
        network: source.bool(),
        from_disk: source.bool(),
        stream: source.bool(),
    };
    let zone = i64::from(MAX_ZONE_MINUTES);
    let mut names: Vec<SoundName> = source.list(MAX_SOUND_FILES, sound_name).into_iter().flatten().collect();
    let mut seen = BTreeSet::new();
    // A manifest names each sound file once.
    names.retain(|name| seen.insert(name.as_bytes().to_vec()));
    ContextOpen {
        context: context(source),
        api: source.u16(),
        renderer: source.pick(Renderer::ALL).unwrap_or(Renderer::Teletext),
        level: source.pick(Level::ALL).unwrap_or(Level::One),
        page: channel_page(source),
        subcode: within_u16(source, 0, LAST_SUBCODE),
        flags,
        tick_divisor: within_u8(source, 0, MAX_TICK_DIVISOR),
        language: from_alphabet(source, LANGUAGE_CHARACTERS, 0, MAX_LANGUAGE_BYTES),
        channel_url: source.graphic(MAX_URL_BYTES),
        page_url: source.graphic(MAX_URL_BYTES),
        script_url: source.graphic(MAX_URL_BYTES),
        channel_title: source.plain(MAX_TITLE_BYTES),
        seed: core::array::from_fn::<u8, SEED_BYTES, _>(|_| source.u8()),
        epoch_seconds: source.u64(),
        zone_minutes: i16::try_from(source.within_signed(zone.saturating_neg(), zone)).unwrap_or(0),
        keys: source.list(MAX_KEY_ASKS, |source| some_plain(source, MAX_KEY_NAME_BYTES)),
        sounds: source.bytes(MAX_SOUND_HANDLES),
        sound_files: names,
        source_bytes: u32::try_from(within_usize(source, 1, MAX_SCRIPT_BYTES)).unwrap_or(1),
    }
}

/// One step, as the decoder gathers it.
fn step(source: &mut Source<'_>) -> Step {
    let flags = StepFlags { tick: source.bool(), pausing: source.bool(), resumed: source.bool(), closing: source.bool() };
    let mut audio_values = Vec::new();
    for &context in ContextId::ALL {
        if source.bool() {
            audio_values.push(AudioValues { context, values: source.list(MAX_WATCH_ITEMS, Source::i32) });
        }
    }
    Step {
        sequence: source.u32(),
        tick: source.u64(),
        missed: source.u16(),
        flags,
        events: source.list(MAX_STEP_EVENTS, event),
        painted: source.list(MAX_WATCHED_PAINTINGS, Source::i32),
        cycle_ended: source.list(MAX_CYCLE_ENDS, Source::i32),
        bounds: source.list(MAX_TRACKED_DRAWINGS, |source| Bounds {
            handle: source.i32(),
            x: source.i32(),
            y: source.i32(),
            width: source.i32(),
            height: source.i32(),
        }),
        sound: source.list(MAX_SOUND_REPORTS, sound_report),
        faults: source.list(MAX_STEP_FAULTS, |source| FaultReport {
            code: source.i32(),
            bound: from_alphabet(source, BOUND_NAME_CHARACTERS, 1, MAX_BOUND_NAME_BYTES),
        }),
        audio_values,
        render_share: source.bool().then(|| render_share(source)),
    }
}

/// The sound helper's share of the audio thread, as the trusted core
/// passes it on.
fn render_share(source: &mut Source<'_>) -> RenderShare {
    RenderShare { used_percent: within_u8(source, 0, MOST_PERCENT), fair_percent: within_u8(source, 0, MOST_PERCENT) }
}

/// An event of a step: any kind, with any numbers and payload, since the
/// script host reads each kind's numbers itself.
fn event(source: &mut Source<'_>) -> Event {
    Event {
        kind: source.pick(EventKind::ALL).unwrap_or(EventKind::Tick),
        numbers: [source.i32(), source.i32(), source.i32(), source.i32()],
        payload: source.bytes(MAX_EVENT_PAYLOAD_BYTES),
    }
}

/// What a step reports of a voice, a load or a stream.
fn sound_report(source: &mut Source<'_>) -> SoundReport {
    const CUE: usize = 0;
    const ENDED: usize = 1;
    const LOADED: usize = 2;
    const STREAM: usize = 3;
    const REPORTS: usize = 5;
    match source.below(REPORTS) {
        CUE => SoundReport::Cue { voice: source.u8(), cue: source.i32() },
        ENDED => SoundReport::Ended { voice: source.u8() },
        LOADED => SoundReport::Loaded { load: source.u16(), outcome: load_outcome(source) },
        STREAM => SoundReport::Stream(stream_report(source)),
        _ => SoundReport::Refused { channel: audio_channel(source), local: source.u16(), what: source.pick(Refusal::ALL).unwrap_or(Refusal::Start) },
    }
}

/// What became of a load, as the decoder reports it
/// (`decoder/src/scripts/sound.rs`).
fn load_outcome(source: &mut Source<'_>) -> LoadOutcome {
    const LOADED: usize = 0;
    const FAILED: usize = 1;
    const REFUSED: usize = 2;
    const BOUND: usize = 3;
    const OUTCOMES: usize = 5;
    match source.below(OUTCOMES) {
        LOADED => LoadOutcome::Loaded(source.list(MAX_SOUNDS_PER_FILE, |source| LoadedSound {
            handle: within_u8(source, *SCRIPT_SOUND_HANDLES.start(), *SCRIPT_SOUND_HANDLES.end()),
            duration_ms: source.u32(),
            codec: source.u8(),
            variant: source.u8(),
            local: source.bool(),
            label: decoder_label(source),
        })),
        FAILED => LoadOutcome::Failed,
        REFUSED => LoadOutcome::Refused,
        BOUND => LoadOutcome::Bound(from_alphabet(source, BOUND_NAME_CHARACTERS, 1, MAX_BOUND_NAME_BYTES)),
        _ => LoadOutcome::Cancelled,
    }
}

/// A stream's state, as the decoder's feeder reports it: a label only with
/// its metadata.
fn stream_report(source: &mut Source<'_>) -> StreamReport {
    let state = source.pick(StreamState::ALL).unwrap_or(StreamState::Playing);
    StreamReport {
        stream: source.u8(),
        state,
        position_ms: within_u32(source, 0, MAX_STREAM_MILLISECONDS),
        duration_ms: source.bool().then(|| within_u32(source, 0, MAX_STREAM_MILLISECONDS)),
        buffered_ms: source.u32(),
        label: if state == StreamState::Metadata { decoder_label(source) } else { String::new() },
    }
}

/// One step's whole output, as the script host builds it: each section
/// present or not.
fn batch(source: &mut Source<'_>) -> Batch {
    Batch {
        sequence: source.u32(),
        verdicts: maybe(source, |source| source.list(MAX_STEP_EVENTS, |source| Verdict { cancelled: source.bool(), handled: source.bool() })),
        teletext_rows: maybe(source, rows),
        teletext_enhancement: maybe(source, |source| source.list(MAX_LOCAL_TRIPLETS, triplet)),
        teletext_settings: maybe(source, settings),
        sprites: maybe(source, sprites),
        animate: maybe(source, |source| source.list(MOST_IN_SECTION, operation)).filter(|operations| !operations.is_empty()),
        regis: maybe(source, |source| source.bytes(MAX_BATCH_BYTES)),
        naplps: maybe(source, |source| NaplpsAppend { new_generation: source.bool(), bytes: source.bytes(MAX_BATCH_BYTES) }),
        naplps_objects: maybe(source, naplps_objects),
        sound: maybe(source, sound_operations),
        watch: maybe(source, watch),
        labels: maybe(source, |source| source.list(MAX_LABELS, |source| Label { handle: source.i32(), label: source.plain(MAX_LABEL_BYTES) })),
        title: maybe(source, |source| source.plain(MAX_TITLE_BYTES)),
        navigate: maybe(source, |source| some_plain(source, MAX_URL_BYTES)),
        log: maybe(source, |source| {
            source.list(MAX_LOG_LINES, |source| LogLine { level: within_u8(source, 0, MAX_LOG_LEVEL), context: context(source), text: log_text(source) })
        }),
        state: maybe(source, states),
    }
}

/// A section, or none.
fn maybe<'a, T>(source: &mut Source<'a>, make: impl FnOnce(&mut Source<'a>) -> T) -> Option<T> {
    if source.bool() { Some(make(source)) } else { None }
}

/// The rows that changed, each once and in rising order.
fn rows(source: &mut Source<'_>) -> Vec<TeletextRow> {
    let mut rows = Vec::new();
    for row in FIRST_SCRIPT_ROW..=LAST_SCRIPT_ROW {
        if source.bool() {
            rows.push(TeletextRow { row, codes: core::array::from_fn::<u8, COLUMNS, _>(|_| within_u8(source, 0, MAX_ROW_CODE)) });
        }
    }
    rows
}

/// An enhancement triplet within its fields' widths.
fn triplet(source: &mut Source<'_>) -> Triplet {
    Triplet {
        address: within_u8(source, 0, MAX_TRIPLET_ADDRESS),
        mode: within_u8(source, 0, MAX_TRIPLET_MODE),
        data: within_u8(source, 0, MAX_TRIPLET_DATA),
    }
}

/// The page's settings: the colours redefined in rising order, never the
/// fixed transparent entry.
fn settings(source: &mut Source<'_>) -> TeletextSettings {
    let mut colours = Vec::new();
    for entry in 0..=LAST_COLOUR_ENTRY {
        if entry != COLOUR_TRANSPARENT && colours.len() < MAX_REDEFINED_COLOURS && source.bool() {
            colours.push((entry, within_u16(source, 0, MAX_RGB12)));
        }
    }
    TeletextSettings {
        screen_colour: within_u8(source, 0, LAST_COLOUR_ENTRY),
        row_colour: within_u8(source, 0, LAST_COLOUR_ENTRY),
        substitution: source.bool(),
        colours,
        remapping: within_u8(source, 0, LAST_REMAPPING),
        side_panels: source.bool().then(|| TeletextSidePanels {
            left: source.bool(),
            right: source.bool(),
            status_flag: source.bool(),
            left_columns: within_u8(source, 0, LAST_SIDE_PANEL_COLUMNS),
        }),
    }
}

/// An object reference that names a frame, or none if none of the draws
/// did.
fn frame(source: &mut Source<'_>) -> Option<FrameRef> {
    (0..FRAME_ATTEMPTS).find_map(|_| FrameRef::from_reference(source.u16() & FRAME_REFERENCE_BITS))
}

/// The page's sprites, each number once.
fn sprites(source: &mut Source<'_>) -> Vec<Sprite> {
    let mut sprites: Vec<Sprite> = source.list(MAX_SPRITES, sprite).into_iter().flatten().collect();
    let mut seen = BTreeSet::new();
    sprites.retain(|sprite| seen.insert(sprite.number));
    sprites
}

/// A sprite, or none if no frame was drawn for it.
fn sprite(source: &mut Source<'_>) -> Option<Sprite> {
    let column_reach = i8::try_from(MAX_SPRITE_COLUMN).unwrap_or(i8::MAX);
    let row_reach = i8::try_from(MAX_SPRITE_ROW).unwrap_or(i8::MAX);
    let wanted = within_usize(source, 1, MAX_OBJECT_FRAMES);
    let frames: Vec<FrameRef> = (0..wanted).filter_map(|_| frame(source)).collect();
    if frames.is_empty() {
        return None;
    }
    Some(Sprite {
        number: within_u16(source, 1, u16::MAX),
        shown: source.bool(),
        detectable: source.bool(),
        layer: within_u8(source, 1, LAST_LAYER),
        order: source.i8(),
        column: within_i8(source, column_reach.saturating_neg(), column_reach),
        row: within_i8(source, row_reach.saturating_neg(), row_reach),
        width: within_u8(source, 1, MAX_SPRITE_WIDTH),
        height: within_u8(source, 1, MAX_SPRITE_HEIGHT),
        frames,
    })
}

/// An animation operation a script may make: any but `reset`, a control
/// the target only of `show`, `hide` and `look` (ANIM-6).
fn operation(source: &mut Source<'_>) -> Operation {
    const SHOW: usize = 0;
    const HIDE: usize = 1;
    const LOOK: usize = 2;
    const MOVE: usize = 3;
    const ORDER: usize = 4;
    const FRAME: usize = 5;
    const CYCLE: usize = 6;
    const OPERATIONS: usize = 8;
    let which = source.below(OPERATIONS);
    let kind = match which {
        SHOW => OperationKind::Show,
        HIDE => OperationKind::Hide,
        LOOK => OperationKind::Look(within_u8(source, 0, MAX_LOOK)),
        MOVE => OperationKind::Move { relative: source.bool(), x: source.i16(), y: source.i16() },
        ORDER => OperationKind::Order { layer: if source.bool() { KEEP_LAYER } else { within_u8(source, 0, MAX_LAYER) }, order: source.i8() },
        FRAME => OperationKind::Frame(source.u8()),
        CYCLE => {
            let first = source.u8();
            OperationKind::Cycle { first, last: within_u8(source, first, u8::MAX), period: within_u16(source, 1, MAX_CYCLE_PERIOD), once: source.bool() }
        }
        _ => OperationKind::StopCycle,
    };
    let control = matches!(which, SHOW | HIDE | LOOK) && source.bool();
    let target = if control {
        Target { kind: TargetKind::Control, number: within_u16(source, 1, MAX_CONTROL) }
    } else {
        Target { kind: TargetKind::Object, number: within_u16(source, 1, u16::MAX) }
    };
    Operation { target, kind }
}

/// The page's NAPLPS objects, each number once; one alone, and no title,
/// when only one is replaced.
fn naplps_objects(source: &mut Source<'_>) -> NaplpsObjects {
    let one = source.bool();
    let mut objects = if one { vec![naplps_object(source)] } else { source.list(MOST_IN_SECTION, naplps_object) };
    let mut seen = BTreeSet::new();
    objects.retain(|object| seen.insert(object.number));
    NaplpsObjects { one, title: if one { String::new() } else { source.plain(MAX_TITLE_BYTES) }, objects }
}

/// A macro's code (ANSI X3.110-1983 section 6.2).
fn macro_code(source: &mut Source<'_>) -> u8 {
    within_u8(source, FIRST_MACRO, LAST_MACRO)
}

/// A NAPLPS object: a macro object's frames are macros, a region has none.
fn naplps_object(source: &mut Source<'_>) -> NaplpsObject {
    let kind = if source.bool() { NaplpsObjectKind::Macro } else { NaplpsObjectKind::Region };
    NaplpsObject {
        number: within_u16(source, 1, u16::MAX),
        kind,
        shown: source.bool(),
        detectable: source.bool(),
        layer: within_u8(source, 1, LAST_LAYER),
        order: source.i8(),
        x: source.i16(),
        y: source.i16(),
        width: within_u16(source, 1, RASTER_WIDTH),
        height: within_u16(source, 1, RASTER_HEIGHT),
        origin: (source.i16(), source.i16()),
        cover: source.u8(),
        looks: core::array::from_fn::<u8, LOOKS, _>(|_| if source.bool() { 0 } else { macro_code(source) }),
        frames: match kind {
            NaplpsObjectKind::Macro => {
                let count = within_usize(source, 1, MAX_OBJECT_FRAMES);
                (0..count).map(|_| macro_code(source)).collect()
            }
            NaplpsObjectKind::Region => Vec::new(),
        },
        label: source.plain(MAX_LABEL_BYTES),
    }
}

/// The section SOUND: at most [`SOUND_COMMANDS`] commands, and at most one
/// watch list for each context.
fn sound_operations(source: &mut Source<'_>) -> Vec<SoundOperation> {
    let mut operations = source.list(SOUND_COMMANDS, sound_command);
    for &context in ContextId::ALL {
        if source.bool() {
            operations.push(SoundOperation::Watch { context, items: watch_items(source) });
        }
    }
    operations
}

/// A context's watch list: at most [`MAX_WATCH_ITEMS`], of which at most
/// [`MAX_WATCHED`] are metered (script-api.md section 3.5.7).
fn watch_items(source: &mut Source<'_>) -> Vec<WatchItem> {
    let mut items = source.list(MAX_WATCH_ITEMS, |source| WatchItem {
        target: if source.bool() { WatchTarget::Channel(audio_channel(source)) } else { WatchTarget::Local(within_u16(source, 1, u16::MAX)) },
        space: source.pick(&[SPACE_SOUND, SPACE_SYNTH]).unwrap_or(SPACE_SOUND),
        b: source.u16(),
        c: source.u16(),
        d: source.u16(),
    });
    let mut metered = 0_usize;
    items.retain(|item| {
        if !is_metered(item) {
            return true;
        }
        metered = metered.saturating_add(1);
        metered <= MAX_WATCHED
    });
    items
}

/// A fade's ramp.
fn fade(source: &mut Source<'_>) -> u16 {
    within_u16(source, MIN_FADE_MS, MAX_FADE_MS)
}

/// When an operation takes effect after its step.
fn at(source: &mut Source<'_>) -> u16 {
    within_u16(source, 0, MOST_AT)
}

/// A local sound's local id: never 0.
fn local(source: &mut Source<'_>) -> u16 {
    within_u16(source, 1, u16::MAX)
}

/// One sound command of the section SOUND.
fn sound_command(source: &mut Source<'_>) -> SoundOperation {
    const PLAY: usize = 0;
    const STOP: usize = 1;
    const GAIN: usize = 2;
    const LOCAL_START: usize = 3;
    const MIDI: usize = 4;
    const SYSTEM_EXCLUSIVE: usize = 5;
    const LOCAL_STOP: usize = 6;
    const CLEAR: usize = 7;
    const LOAD: usize = 8;
    const RELEASE: usize = 9;
    const STREAM_OPEN: usize = 10;
    const COMMANDS: usize = 12;
    match source.below(COMMANDS) {
        PLAY => SoundOperation::Play {
            context: context(source),
            channel: audio_channel(source),
            sound: source.u8(),
            gain: within_u8(source, 0, MAX_GAIN),
            flags: source.u8() & (PLAY_LOOP | PLAY_AFTER),
            fade_ms: fade(source),
            duck: within_u8(source, 0, MAX_DUCK),
            local: source.u16(),
            at: at(source),
        },
        STOP => SoundOperation::Stop { channel: audio_channel(source), fade_ms: fade(source), at: at(source) },
        GAIN => SoundOperation::Gain { channel: audio_channel(source), gain: within_u8(source, 0, MAX_GAIN), fade_ms: fade(source), at: at(source) },
        LOCAL_START => local_start(source),
        MIDI => midi(source),
        SYSTEM_EXCLUSIVE => {
            let length = within_usize(source, 1, MOST_MESSAGE_BYTES);
            let mut bytes: Vec<u8> = (1..length).map(|_| within_u8(source, 0, MAX_MIDI_DATA)).collect();
            bytes.push(END_OF_EXCLUSIVE);
            SoundOperation::SystemExclusive { local: local(source), bytes, at: at(source) }
        }
        LOCAL_STOP => SoundOperation::LocalStop { local: local(source), fade_ms: fade(source), at: at(source) },
        CLEAR => SoundOperation::Clear { local: local(source) },
        LOAD => match sound_name(source) {
            Some(name) => SoundOperation::Load { context: context(source), load: source.u16(), name },
            None => SoundOperation::Release { load: source.u16() },
        },
        RELEASE => SoundOperation::Release { load: source.u16() },
        STREAM_OPEN => match sound_name(source) {
            Some(name) => SoundOperation::StreamOpen {
                context: context(source),
                stream: source.u8(),
                channel: audio_channel(source),
                from_ms: within_u32(source, 0, MAX_STREAM_MILLISECONDS),
                gain: within_u8(source, 0, MAX_GAIN),
                flags: source.u8() & STREAM_PAUSED,
                name,
            },
            None => SoundOperation::Release { load: source.u16() },
        },
        _ => {
            let control = source.pick(StreamControl::ALL).unwrap_or(StreamControl::Play);
            let value = match control {
                StreamControl::Seek => within_u32(source, 0, MAX_STREAM_MILLISECONDS),
                StreamControl::Gain => u32::from(within_u8(source, 0, MAX_GAIN)),
                StreamControl::Play | StreamControl::Pause | StreamControl::Stop => 0,
            };
            SoundOperation::StreamControl { stream: source.u8(), control, value }
        }
    }
}

/// A local start, as the script host plans one (`script/src/host/sound.rs`,
/// `plan_start`): a family's code and variant, its option byte a clock for
/// the synth6581 family and a key mode with a split key for synth8, else 0.
fn local_start(source: &mut Source<'_>) -> SoundOperation {
    let mut code = within_u8(source, FIRST_FAMILY, LAST_FAMILY);
    if code == BANK_CODEC {
        code = FIRST_FAMILY;
    }
    let option = if code == Codec::Synth6581.code() {
        within_u8(source, 0, SYNTH6581_LAST_CLOCK)
    } else if code == Codec::Synth8.code() {
        within_u8(source, 0, SYNTH8_KEYS_SPLIT)
    } else {
        0
    };
    let split = if code == Codec::Synth8.code() { within_u8(source, 0, MAX_MIDI_DATA) } else { 0 };
    SoundOperation::LocalStart {
        context: context(source),
        local: local(source),
        channel: audio_channel(source),
        code,
        variant: within_u8(source, 0, MAX_VARIANT),
        gain: within_u8(source, 0, MAX_GAIN),
        fade_ms: fade(source),
        duck: within_u8(source, 0, MAX_DUCK),
        option,
        split,
        setup: source.bytes(MOST_SETUP_BYTES),
        at: at(source),
    }
}

/// A MIDI message to a local sound: a channel voice message on any MIDI
/// channel, or a real-time message, which has no data.
fn midi(source: &mut Source<'_>) -> SoundOperation {
    let (status, data1, data2) = if source.bool() {
        (source.pick(&REAL_TIME_STATUSES).unwrap_or_default(), 0, 0)
    } else {
        let kind = source.pick(&MIDI_STATUSES).unwrap_or_default();
        let data1 = within_u8(source, 0, MAX_MIDI_DATA);
        let data2 = if kind == CHANNEL_PRESSURE { 0 } else { within_u8(source, 0, MAX_MIDI_DATA) };
        (kind | (source.u8() & MIDI_CHANNEL_BITS), data1, data2)
    };
    SoundOperation::Midi { local: local(source), status, data1, data2, at: at(source) }
}

/// The watch lists that changed: at least one.
fn watch(source: &mut Source<'_>) -> Watch {
    let mut watch = Watch {
        painted: maybe(source, |source| source.list(MAX_WATCHED_PAINTINGS, Source::i32)),
        tracked: maybe(source, |source| source.list(MAX_TRACKED_DRAWINGS, Source::i32)),
        wheel: maybe(source, |source| source.list(MAX_WHEEL_THINGS, Source::i32)),
    };
    if watch.painted.is_none() && watch.tracked.is_none() && watch.wheel.is_none() {
        watch.painted = Some(Vec::new());
    }
    watch
}

/// How each context stands, in the contexts' order.
fn states(source: &mut Source<'_>) -> Vec<ContextState> {
    let mut states = Vec::new();
    for &context in ContextId::ALL {
        if source.bool() {
            states.push(ContextState {
                context,
                stopped: maybe(source, |source| source.pick(FailReason::ALL).unwrap_or(FailReason::Time)),
                failures: source.u16(),
                next_due: maybe(source, Source::u64),
            });
        }
    }
    states
}

/// An ask of the sound files, as the decoder makes one for the fetcher.
pub(super) fn sound_ask(source: &mut Source<'_>) -> SoundAsk {
    const WANTED: usize = 0;
    const STREAM_OPEN: usize = 1;
    const STREAM_MORE: usize = 2;
    const ASKS: usize = 4;
    let (stream, request) = (source.u8(), source.u16());
    match source.below(ASKS) {
        which @ (WANTED | STREAM_OPEN) => match sound_name(source) {
            Some(name) if which == WANTED => SoundAsk::Wanted { load: request, name },
            Some(name) => SoundAsk::StreamOpen { stream, request, name, from_byte: source.within(0, MAX_STREAM_FILE_BYTES) },
            None => SoundAsk::StreamClose { stream, request },
        },
        STREAM_MORE => {
            let bytes = within_usize(source, 1, STREAM_BUFFER_BYTES);
            SoundAsk::StreamMore { stream, request, bytes: u32::try_from(bytes).unwrap_or(1) }
        }
        _ => SoundAsk::StreamClose { stream, request },
    }
}

/// An answer about the sound files, as the fetcher makes one for the
/// decoder.
pub(super) fn sound_answer(source: &mut Source<'_>) -> SoundAnswer {
    const PIECE: usize = 0;
    const FAILED: usize = 1;
    const STREAM_HEAD: usize = 2;
    const STREAM_PIECE: usize = 3;
    const STREAM_END: usize = 4;
    const ANSWERS: usize = 6;
    let (stream, request) = (source.u8(), source.u16());
    let reason = source.pick(FetchFailure::ALL).unwrap_or(FetchFailure::Network);
    match source.below(ANSWERS) {
        PIECE => {
            let total = within_usize(source, 1, MAX_SOUND_FILE_BYTES);
            let length = within_usize(source, 1, total.min(MAX_SOUND_PIECE_BYTES));
            let offset = within_usize(source, 0, total.saturating_sub(length));
            SoundAnswer::Piece(SoundPiece {
                load: request,
                total: u32::try_from(total).unwrap_or(1),
                offset: u32::try_from(offset).unwrap_or(0),
                bytes: source.exactly(length),
            })
        }
        FAILED => SoundAnswer::Failed { load: request, reason },
        STREAM_HEAD => {
            let start_byte = source.within(0, MAX_STREAM_FILE_BYTES);
            SoundAnswer::StreamHead { stream, request, start_byte, total_bytes: source.bool().then(|| source.within(start_byte, MAX_STREAM_FILE_BYTES)) }
        }
        STREAM_PIECE => {
            let length = within_usize(source, 1, MAX_STREAM_PIECE_BYTES);
            SoundAnswer::StreamPiece { stream, request, bytes: source.exactly(length) }
        }
        STREAM_END => SoundAnswer::StreamEnd { stream, request },
        _ => SoundAnswer::StreamFailed { stream, request, reason },
    }
}
