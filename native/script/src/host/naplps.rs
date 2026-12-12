//! The NAPLPS API's host half, version 3 (script-api.md section 7;
//! TODO-7734 step 3): the picture stream a script writes as the
//! standard's own instructions, as strict JSON `NaplpsInstruction[]`,
//! which [`stream`] encodes; the colour map, which starts as the
//! standard's default and is every entry the script's; the definitions
//! (macros, DRCS characters, textures); and NeoTeletext's objects record,
//! in the module `cast`.
//!
//! Every bound is in [`limits`] or the renderer's own; every byte held is
//! counted against the container's host state (section 10.1 rule 7) and
//! every byte staged against one step's output.

mod cast;
pub mod limits;
pub mod program;
pub mod raw;
pub mod stream;
mod ui;
pub mod writer;

use std::collections::VecDeque;
use std::fmt::Write as _;

use protocol::script::batch::NaplpsAppend;
use protocol::script::{Batch, ContextId, ContextOpen, Renderer};

use self::limits::{MAX_COLOUR_NAME_BYTES, MAX_TEXT_CHARS, NAPLPS_MAX_BYTES_PER_CALLBACK, NAPLPS_MAX_BYTES_PER_SECOND, NAPLPS_REPAINT_TICKS};
use self::stream::{Changed, ENTRIES, Encoder, Lengths, Mode, Place, State, Tracked};
use self::writer::Painter;
use super::{Host, Ints, Payload, Reply, has_control, no_payload, range, text_of, type_error};
use crate::json::{self, Fields, Path, Value};
use crate::limits::TICKS_PER_SECOND;
use crate::ops::Op;

/// Why a call was refused: the two errors a script is thrown (section 3.8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// A bound was passed; the message begins with the bound's name.
    Range(String),
    /// A wrong type, or a call the place does not allow.
    Type(String),
}

impl From<Fault> for Reply {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Range(message) => Self::Range(message),
            Fault::Type(message) => Self::Type(message),
        }
    }
}

/// The handles of NAPLPS things: a kind in the bits from
/// [`HANDLE_KIND_SHIFT`] up, and the thing's number below (section 10.1
/// rule 4). The protocol crate's are the one definition, since the
/// decoder names the thing under the pointer by the same handles
/// (section 4.4). Version 3 names things by id; the prelude keeps each
/// id's handle for pointer events and never shows it to the script.
pub use protocol::script::naplps::{BACKDROP_HANDLE, HANDLE_KIND_SHIFT, KIND_ACTOR, KIND_BACKDROP, KIND_DRCS, KIND_SYMBOL, KIND_TEXTURE};

/// The names errors give the calls (script-api.md section 3.8).
const CALL_PAINT: &str = "nt.naplps.paint";
const CALL_REPAINT: &str = "nt.naplps.repaint";
const CALL_DEFINE: &str = "nt.naplps.colorMap.define";
const CALL_SET: &str = "nt.naplps.colorMap.set";
const CALL_ANIMATE_COLOR: &str = "nt.naplps.animateColor";
const CALL_MACRO: &str = "nt.naplps.defineMacro";
const CALL_CHARACTER: &str = "nt.naplps.defineCharacter";
const CALL_TEXTURE: &str = "nt.naplps.defineTexture";
const CALL_MEASURE: &str = "nt.naplps.measure";

/// RESET with both bytes 7/15 (clause 5.3.2.9, Tables 14 and 15): DOMAIN,
/// colour mode 1 with the default map drawing in white, the screen,
/// text, blinks, texture, macros and DRCS all reset; what `repaint`
/// opens a generation with (script-api.md section 7.3).
const RESET_EVERYTHING: [u8; 2] = [0x7F, 0x7F];

/// A colour-map entry as the script named it with `colorMap.define`.
type Names = [Option<String>; ENTRIES as usize];

/// A repaint the rate holds: its generation's bytes, written from the
/// opening's state, and what later calls appended after it in call order
/// (section 7.3: "deferred and merged to what the decoder's repaint meter
/// allows; it never throws for rate").
#[derive(Clone, Debug, Default)]
struct Held {
    bytes: Vec<u8>,
}

/// The stream as it was before a call began its first generation.
struct Unstarted {
    state: State,
    staged: Vec<u8>,
    new_generation: bool,
    callback_bytes: usize,
    second: VecDeque<(u64, usize)>,
    generation_tick: Option<u64>,
    wait_tenths: u32,
}

/// What the host keeps for the open page's NAPLPS.
#[derive(Clone, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "four independent facts: which context draws, whether the generation started and whether the step opens one")]
pub struct Naplps {
    /// The page context is open and its page is drawn in NAPLPS.
    pub(super) active: bool,
    /// The channel context was shown a NAPLPS page (`pageshow`) and has
    /// not been told it is hidden: its share (section 3.1) is drawn on it
    /// whether or not the page has a context of its own yet.
    channel_shown: bool,
    /// The language text is written in where an instruction names none.
    language: String,
    /// The generation's opening bytes were written.
    started: bool,
    /// The receiver's presentation state after everything appended.
    state: State,
    /// The colour-map entries the script changed, with their colours, for
    /// `repaint` (section 7.3).
    changed: Changed,
    /// The names `colorMap.define` gave entries, for the budget report.
    names: Names,
    /// A repaint the rate holds.
    held: Option<Held>,
    /// The bytes to append at the step's end.
    staged: Vec<u8>,
    /// Whether they begin a new generation.
    new_generation: bool,
    /// The bytes the callback running has appended.
    callback_bytes: usize,
    /// The bytes appended in the last second: tick and count.
    second: VecDeque<(u64, usize)>,
    /// The tick of the last generation's start.
    generation_tick: Option<u64>,
    /// The tenths of a second of WAIT written in this generation.
    wait_tenths: u32,
    tick: u64,
    /// The definitions and the objects record.
    cast: cast::Cast,
    /// The page's components as NAPLPS draws them (work package U3).
    components: ui::Components,
    /// The components' painter's opening, written before its bytes.
    component_prefix: Vec<u8>,
}

impl Default for Naplps {
    fn default() -> Self {
        Self {
            active: false,
            channel_shown: false,
            language: String::new(),
            started: false,
            state: State::power_up(),
            changed: [None; ENTRIES as usize],
            names: Default::default(),
            held: None,
            staged: Vec::new(),
            new_generation: false,
            callback_bytes: 0,
            second: VecDeque::new(),
            generation_tick: None,
            wait_tenths: 0,
            tick: 0,
            cast: cast::Cast::default(),
            components: ui::Components::default(),
            component_prefix: Vec::new(),
        }
    }
}

impl Naplps {
    /// A context opens: the page context of a NAPLPS page begins with the
    /// power-up state and the default colour map. The channel context's
    /// share, its objects, regions and the macros they use, stays: a
    /// page's script that arrives late opens the page context after the
    /// channel context drew on the page at its `pageshow` (section 3.1;
    /// DEC-7965 item 4), and the page's generations write the channel's
    /// macros again (`Cast::resend`).
    pub(super) fn open(&mut self, open: &ContextOpen) {
        if open.context == ContextId::Page {
            *self = Self {
                active: open.renderer == Renderer::Naplps,
                channel_shown: self.channel_shown,
                language: open.language.clone(),
                tick: self.tick,
                cast: self.cast.keep_only(ContextId::Channel),
                ..Self::default()
            };
        }
    }

    /// A context closes: the page's NAPLPS goes with the page context,
    /// and the channel context's share stays while its page is shown (a
    /// page's script replaced on the page shown closes and opens the
    /// page context with no `pagehide`). The channel context's goes with
    /// it.
    pub(super) fn close(&mut self, context: ContextId) {
        if context == ContextId::Page {
            *self = Self {
                channel_shown: self.channel_shown,
                language: core::mem::take(&mut self.language),
                tick: self.tick,
                cast: self.cast.keep_only(ContextId::Channel),
                ..Self::default()
            };
        } else {
            self.channel_shown = false;
            self.cast.drop_context(context);
        }
    }

    /// The channel context is shown a page (`pageshow`): its share is
    /// drawn there when the page is drawn in NAPLPS (section 3.1), with
    /// the channel context's language when the page has no context yet.
    pub(super) fn page_shown(&mut self, renderer: Renderer, open: &ContextOpen) {
        self.channel_shown = renderer == Renderer::Naplps;
        if !self.active {
            self.language.clone_from(&open.language);
        }
    }

    /// The channel context is told its page is hidden (`pagehide`):
    /// everything of its share goes with the page (section 3.1), and the
    /// handles that named it are given back for its listeners to go.
    pub(super) fn page_hidden(&mut self) -> Vec<i32> {
        self.channel_shown = false;
        let removed = self.cast.handles_of(ContextId::Channel);
        self.cast.drop_context(ContextId::Channel);
        removed
    }

    /// Whether the page shown is drawn in NAPLPS for a context: the page
    /// context's page, or the channel context's share on the page it was
    /// shown.
    pub(super) const fn drawn(&self) -> bool {
        self.active || self.channel_shown
    }

    /// A callback begins: its allowance of bytes starts again.
    pub(super) const fn begin_callback(&mut self) {
        self.callback_bytes = 0;
    }

    /// Whether `handle` names a thing of the page's NAPLPS.
    pub(super) fn is_thing(&self, context: ContextId, handle: i32) -> bool {
        self.drawn() && ((context == ContextId::Page && handle == BACKDROP_HANDLE) || self.cast.is_thing(context, handle))
    }

    /// The bytes held, beside those staged.
    pub(super) fn state_bytes(&self) -> usize {
        let names = self.names.iter().flatten().fold(0_usize, |sum, name| sum.saturating_add(name.len()));
        size_of::<Self>()
            .saturating_add(self.language.len())
            .saturating_add(names)
            .saturating_add(self.held.as_ref().map_or(0, |held| held.bytes.len()))
            .saturating_add(self.second.len().saturating_mul(size_of::<(u64, usize)>()))
            .saturating_add(self.cast.state_bytes())
            .saturating_add(self.components.state_bytes())
    }

    /// The bytes staged for the step's output.
    pub(super) fn staged_bytes(&self) -> usize {
        self.staged.len().saturating_add(self.cast.staged_bytes())
    }

    /// Moves what is staged into the step's batch. `title` is the page's,
    /// which the objects' record carries.
    fn take_batch(&mut self, batch: &mut Batch, title: &str) {
        if !self.staged.is_empty() {
            batch.naplps = Some(NaplpsAppend { new_generation: core::mem::take(&mut self.new_generation), bytes: core::mem::take(&mut self.staged) });
        }
        if self.drawn() {
            self.cast.take_batch(batch, title, self.tick);
        }
    }

    /// The bytes that may still be appended in this callback, and in this second.
    fn rooms(&mut self) -> (usize, usize) {
        (NAPLPS_MAX_BYTES_PER_CALLBACK.saturating_sub(self.callback_bytes), NAPLPS_MAX_BYTES_PER_SECOND.saturating_sub(self.second_bytes()))
    }

    /// The bytes appended in the second ending now.
    fn second_bytes(&mut self) -> usize {
        let tick = self.tick;
        while self.second.front().is_some_and(|(at, _)| at.saturating_add(TICKS_PER_SECOND) <= tick) {
            self.second.pop_front();
        }
        self.second.iter().fold(0_usize, |sum, (_, count)| sum.saturating_add(*count))
    }

    /// Counts `bytes` appended now against the callback and the second.
    fn count(&mut self, bytes: usize) {
        self.callback_bytes = self.callback_bytes.saturating_add(bytes);
        match self.second.back_mut() {
            Some((at, count)) if *at == self.tick => *count = count.saturating_add(bytes),
            _ => self.second.push_back((self.tick, bytes)),
        }
    }

    /// Appends `bytes` where the stream's next bytes go: after a held
    /// repaint, when there is one, else to the step's output.
    fn put(&mut self, bytes: &[u8]) {
        match &mut self.held {
            Some(held) => held.bytes.extend_from_slice(bytes),
            None => self.staged.extend_from_slice(bytes),
        }
    }

    /// Counts and appends bytes a script's call wrote.
    fn stage(&mut self, bytes: &[u8]) {
        self.count(bytes.len());
        self.put(bytes);
    }

    /// Counts against the second only, and appends, bytes the host owes
    /// (a generation's opening; the components' drawing).
    fn stage_owed(&mut self, bytes: &[u8]) {
        let callback = self.callback_bytes;
        self.stage(bytes);
        self.callback_bytes = callback;
    }

    /// What opens a generation (section 7.3, `repaint`): RESET with both
    /// bytes 7/15, the definitions again (macros as DEF MACRO), each entry
    /// the script changed, then NSR; and the state that leaves.
    fn opening(&self) -> (Vec<u8>, State) {
        let mut state = State::power_up();
        // RESET's colour bits 11: colour mode 1, drawing in white (Table 14).
        state.mode = Some(Mode::Map(state.palette.white()));
        let mut encoder = Encoder::new(state, Place::Stream, &stream::NoDefinitions, "");
        encoder.control(&[stream::c0::SO, stream::opcode::RESET]);
        encoder.out.extend_from_slice(&RESET_EVERYTHING);
        encoder.state.pdi_in_use = Some(true);
        self.cast.resend(&mut encoder);
        encoder.lengths_to_power_up();
        for (entry, colour) in (0_u8..).zip(self.changed.iter()) {
            if let Some(colour) = colour {
                encoder.write_select(Some(entry), None);
                encoder.write_set_color(&[*colour]);
            }
        }
        encoder.end();
        encoder.control(&[stream::c0::NSR]);
        let mut state = State::power_up();
        state.palette = encoder.state.palette.clone();
        state.palette_known = true;
        (encoder.out, state)
    }

    /// What [`Naplps::begin`] changes, kept while no generation has begun,
    /// so that a refused call can leave things as they were.
    fn unstarted(&self) -> Option<Unstarted> {
        (!self.started).then(|| Unstarted {
            state: self.state.clone(),
            staged: self.staged.clone(),
            new_generation: self.new_generation,
            callback_bytes: self.callback_bytes,
            second: self.second.clone(),
            generation_tick: self.generation_tick,
            wait_tenths: self.wait_tenths,
        })
    }

    /// Undoes [`Naplps::begin`] to what [`Naplps::unstarted`] kept.
    fn unbegin(&mut self, unstarted: Unstarted) {
        self.started = false;
        self.state = unstarted.state;
        self.staged = unstarted.staged;
        self.new_generation = unstarted.new_generation;
        self.callback_bytes = unstarted.callback_bytes;
        self.second = unstarted.second;
        self.generation_tick = unstarted.generation_tick;
        self.wait_tenths = unstarted.wait_tenths;
    }

    /// Starts the first generation if none has begun: its opening is
    /// owed by the host and staged as a new generation.
    fn begin(&mut self) {
        if !self.started {
            let (out, state) = self.opening();
            self.state = state;
            self.started = true;
            self.new_generation = true;
            self.generation_tick = Some(self.tick);
            self.wait_tenths = 0;
            self.staged.clear();
            self.stage_owed(&out);
        }
    }

    /// A step begins: a repaint the rate held is let through once it allows.
    pub(super) fn begin_step(&mut self, tick: u64) {
        self.tick = tick;
        if self.held.is_some() && self.generation_tick.is_none_or(|last| tick >= last.saturating_add(NAPLPS_REPAINT_TICKS)) {
            let held = self.held.take().unwrap_or_default();
            self.staged = held.bytes;
            self.new_generation = true;
            self.generation_tick = Some(tick);
        }
    }

    /// The NAPLPS entries of the budget report (section 3.7), appended to
    /// the report's JSON object.
    pub(super) fn budget(&self, context: ContextId, out: &mut String) {
        if !self.active {
            return;
        }
        self.cast.budget(context, out);
        let count = |value: usize| u64::try_from(value).unwrap_or(u64::MAX);
        let second =
            self.second.iter().filter(|(at, _)| at.saturating_add(TICKS_PER_SECOND) > self.tick).fold(0_usize, |sum, (_, bytes)| sum.saturating_add(*bytes));
        // A figure with no bound of its own is reported with a null
        // limit: WAITs play whole (the renderer withdrew its WAIT budget).
        let entries: [(&str, u64, Option<u64>); 3] = [
            ("appendedBytesThisSecond", count(second), Some(count(NAPLPS_MAX_BYTES_PER_SECOND))),
            ("waitTicks", u64::from(self.wait_tenths.saturating_mul(naplps::limits::TENTH_TICKS)), None),
            ("colorMapNames", count(self.names.iter().flatten().count()), Some(u64::from(ENTRIES))),
        ];
        for (name, used, limit) in entries {
            let _ = match limit {
                Some(limit) => write!(out, ",\"{name}\":{{\"used\":{used},\"limit\":{limit}}}"),
                None => write!(out, ",\"{name}\":{{\"used\":{used},\"limit\":null}}"),
            };
        }
    }

    /// Notes what an encoder's run changed beside the state: the entries
    /// set, a colour map RESET returned to its default, the definitions a
    /// RESET cleared.
    fn note_changes(&mut self, outcome: &stream::Outcome) {
        if outcome.written.colour_map_reset {
            self.changed = [None; ENTRIES as usize];
            self.names = Default::default();
            self.components.palette = false;
        }
        for (slot, colour) in self.changed.iter_mut().zip(outcome.changed.iter()) {
            if colour.is_some() {
                *slot = *colour;
            }
        }
        if outcome.written.cleared_macros {
            self.cast.clear_script_macros();
        }
        if outcome.written.cleared_characters {
            self.cast.clear_characters();
        }
    }

    /// The components' painter, after the bytes that put the receiver in
    /// the state it writes from; [`Naplps::append_owed`] appends its bytes.
    fn components_painter(&mut self) -> Painter {
        self.begin();
        self.component_prefix.clear();
        Painter::for_components(&mut self.component_prefix)
    }

    /// Appends what the components' painter wrote, framed: its opening
    /// before, its end after, then the stream's DOMAIN back. The stream's
    /// other state is forgotten, since the painter wrote it (the colour
    /// map is kept: the painter selects entries and sets none).
    fn append_owed(&mut self, mut painter: Painter, bytes: &[u8]) {
        let mut out = core::mem::take(&mut self.component_prefix);
        out.extend_from_slice(bytes);
        painter.close(&mut out);
        let lengths = self.state.lengths;
        let pel = self.state.pel;
        let mut state = self.state.clone();
        let palette = state.palette.clone();
        let known = state.palette_known;
        state.forget();
        state.palette = palette;
        state.palette_known = known;
        let mut encoder = Encoder::new(state, Place::Stream, &stream::NoDefinitions, "");
        encoder.rewrite_domain(lengths, pel);
        out.extend_from_slice(&encoder.out);
        self.state = encoder.state;
        self.stage_owed(&out);
    }
}

/// The numbers the prelude's NAPLPS part needs, written in front of it
/// as `NP_BOUND` so that the two halves cannot disagree.
#[must_use]
pub fn prelude_bounds() -> [(&'static str, i64); 13] {
    let count = |value: usize| i64::try_from(value).unwrap_or(i64::MAX);
    [
        ("GRID_COLUMNS", stream::GRID_COLUMNS),
        ("GRID_ROWS", stream::GRID_ROWS),
        ("GRID_CELL_DOTS", stream::GRID_CELL_DOTS),
        ("GRID_CELL_LINES", stream::GRID_CELL_LINES),
        ("DOTS_ACROSS", stream::GRID_DOTS_ACROSS),
        ("DOTS_DOWN", stream::GRID_DOTS_DOWN),
        ("KIND_MACRO_OBJECT", i64::from(cast::KIND_MACRO_OBJECT)),
        ("KIND_REGION", i64::from(cast::KIND_REGION_OBJECT)),
        ("MAX_OBJECT_FRAMES", count(limits::MAX_OBJECT_FRAMES)),
        ("MAX_OBJECTS", count(limits::MAX_OBJECTS)),
        ("DEFINABLE_CODES", count(limits::DEFINABLE_CODES)),
        ("MAX_LABEL_BYTES", count(crate::limits::MAX_LABEL_BYTES)),
        ("BACKDROP_HANDLE", i64::from(BACKDROP_HANDLE)),
    ]
}

/// A host call's JSON document.
fn document(op: Op, call: &'static str, payload: Payload<'_>) -> Result<(Value, Path), Reply> {
    let text = text_of(op, payload)?;
    Ok((json::parse(call, text.as_bytes())?, Path::root(call)))
}

/// The width and height `text` takes in the unit screen with the TEXT
/// attributes `attributes` (a `NaplpsTextFields` document, or none for
/// the defaults) in `language`: what `nt.naplps.measure` (operation 312)
/// gives, and what `nt.text.measure` and `nt.text.wrap` take as their
/// `naplps` option (script-api.md sections 3.10 and 7.5).
///
/// The renderer offers no measure: text in the provided sets is one
/// character field a character (clause 5.3.2.3.9), so the extent along
/// the path is the cells the engine's encoder counts times the field and
/// the intercharacter spacing (clause 5.3.2.3.4), proportional spacing
/// measured as fixed, its upper bound; across the path it is one field.
/// Rotation by a quarter turn swaps the two (clause 5.3.2.3.2).
///
/// # Errors
/// A `TypeError` or `RangeError` for a document the schema refuses, a
/// character no provided set holds, or a text past `MAX_TEXT_CHARS`.
pub(crate) fn measure_text(text: &str, text_path: &Path, attributes: Option<(&Value, Path)>, language: &str) -> Result<(f64, f64), Reply> {
    if text.chars().take(MAX_TEXT_CHARS.saturating_add(1)).count() > MAX_TEXT_CHARS {
        return Err(text_path.range("MAX_TEXT_CHARS", "the text is too long"));
    }
    // The defaults (clause 5.3.2.3): a field of 1/40 by 5/128, spacing 1,
    // path right, no rotation.
    let mut field = (1.0 / 40.0, 5.0 / 128.0);
    let (mut spacing, mut row_spacing, mut vertical, mut turned) = (1.0, 1.0, false, false);
    if let Some((attributes, at)) = attributes {
        let mut fields = Fields::of(attributes, &at)?;
        if let Some((value, path)) = fields.optional("field") {
            let items = json::list(value, &path)?;
            let [width, height] = items else { return Err(path.expected("an array of two numbers, [width, height]", value)) };
            let bound = format!("{} clause 5.3.1.1", stream::STANDARD);
            field = (json::number(width, &path.item(0), -1.0, 1.0, false, &bound)?, json::number(height, &path.item(1), -1.0, 1.0, false, &bound)?);
        }
        if let Some((value, path)) = fields.optional("rotation") {
            let degrees = json::integer(value, &path, 0, 270, &format!("{} clause 5.3.2.3.2", stream::STANDARD))?;
            turned = matches!(degrees, 90 | 270);
            if !matches!(degrees, 0 | 90 | 180 | 270) {
                return Err(path.rule(&format!("{} clause 5.3.2.3.2", stream::STANDARD), "a rotation is 0, 90, 180 or 270 degrees"));
            }
        }
        if let Some((value, path)) = fields.optional("path") {
            vertical = matches!(json::one_of(value, &path, &["right", "left", "up", "down"])?, "up" | "down");
        }
        if let Some((value, path)) = fields.optional("spacing") {
            spacing = match value {
                Value::Text(word) if word == "proportional" => 1.0,
                Value::Number(number) if [1.0_f64, 1.25, 1.5].iter().any(|known| known.to_bits() == number.to_bits()) => *number,
                _ => return Err(path.expected("1, 1.25, 1.5 or \"proportional\"", value)),
            };
        }
        if let Some((value, path)) = fields.optional("rowSpacing") {
            row_spacing = match value {
                Value::Number(number) if [1.0_f64, 1.25, 1.5, 2.0].iter().any(|known| known.to_bits() == number.to_bits()) => *number,
                _ => return Err(path.expected("1, 1.25, 1.5 or 2", value)),
            };
        }
        if let Some((value, path)) = fields.optional("move") {
            json::one_of(value, &path, &["together", "cursor-leads", "drawing-point-leads", "independently"])?;
        }
        fields.finish(&["field", "rotation", "path", "spacing", "rowSpacing", "move"])?;
    }
    let cells = f64::from(writer::cells(&writer::runs(text, language).map_err(Reply::from)?));
    let (width, height) = (field.0.abs(), field.1.abs());
    let along = if vertical { (width, cells * height * row_spacing) } else { (cells * width * spacing, height) };
    Ok(if turned { (along.1, along.0) } else { along })
}

impl Host {
    /// The NAPLPS operations (section 10.2, 300 to 319).
    pub(super) fn naplps_operation(&mut self, context: ContextId, op: Op, ints: &Ints<'_>, payload: Payload<'_>) -> Result<Reply, Reply> {
        if !self.naplps.drawn() {
            return Err(type_error("the page shown is not drawn in NAPLPS"));
        }
        if matches!(op, Op::NP_OBJECT | Op::NP_ANIMATE | Op::NP_ANIMATION_START | Op::NP_REMOVE | Op::NP_SET | Op::NP_BOUNDS | Op::NP_OVERLAPS | Op::NP_HITS) {
            return self.naplps_object_operation(context, op, ints, payload);
        }
        if op == Op::NP_MEASURE {
            let [] = ints.exactly()?;
            let (value, path) = document(op, CALL_MEASURE, payload)?;
            let mut fields = Fields::of(&value, &path)?;
            let (text, text_path) = fields.required("text")?;
            let text = json::text(text, &text_path)?;
            let attributes = fields.optional("attributes");
            fields.finish(&["text", "attributes"])?;
            let (width, height) = measure_text(text, &text_path, attributes, &self.naplps.language)?;
            return Ok(Reply::Text(format!("{{\"width\":{width},\"height\":{height}}}")));
        }
        // A call that throws changes nothing (script-api.md's conventions):
        // one refused while it would open the first generation does not
        // leave that generation's opening, a RESET that wipes the page
        // file's picture, staged.
        let unstarted = self.naplps.unstarted();
        let reply = self.naplps_stream_operation(context, op, ints, payload);
        if reply.is_err()
            && let Some(unstarted) = unstarted
        {
            self.naplps.unbegin(unstarted);
        }
        reply
    }

    /// The NAPLPS operations on the picture stream, the colour map and the
    /// definitions: every one that may open the first generation.
    fn naplps_stream_operation(&mut self, context: ContextId, op: Op, ints: &Ints<'_>, payload: Payload<'_>) -> Result<Reply, Reply> {
        // The channel context defines the macros its objects use, in its
        // own share of the macro set (section 3.1: "NAPLPS objects and
        // regions in layer 3 and the macros they use").
        if op == Op::NP_DEFINE_MACRO {
            let [] = ints.exactly()?;
            let (value, path) = document(op, CALL_MACRO, payload)?;
            return self.naplps_define_macro(context, &value, &path);
        }
        // The picture stream, the colour map and the other definitions are
        // the page's (section 3.1: renderer state belongs to the page).
        if context != ContextId::Page {
            return Err(type_error("the picture stream, the colour map, DRCS characters and textures are the page context's"));
        }
        let [] = ints.exactly()?;
        match op {
            Op::NP_COLOR_DEFINE => {
                let (value, path) = document(op, CALL_DEFINE, payload)?;
                self.naplps_color_define(&value, &path)
            }
            Op::NP_COLOR_SET => {
                let (value, path) = document(op, CALL_SET, payload)?;
                self.naplps_color_set(&value, &path)
            }
            Op::NP_ANIMATE_COLOR => {
                let (value, path) = document(op, CALL_ANIMATE_COLOR, payload)?;
                self.naplps_animate_colour_start(context, &value, &path)
            }
            Op::NP_PAINT | Op::NP_REPAINT => {
                let call = if op == Op::NP_REPAINT { CALL_REPAINT } else { CALL_PAINT };
                let (value, path) = document(op, call, payload)?;
                self.naplps_paint(op == Op::NP_REPAINT, &value, &path)
            }
            Op::NP_DEFINE_CHARACTER => {
                let (value, path) = document(op, CALL_CHARACTER, payload)?;
                self.naplps_define_character(&value, &path)
            }
            Op::NP_DEFINE_TEXTURE => {
                let (value, path) = document(op, CALL_TEXTURE, payload)?;
                self.naplps_define_texture(&value, &path)
            }
            _ => {
                no_payload(op, payload)?;
                Err(type_error("no such NAPLPS operation"))
            }
        }
    }

    /// Room in the step's output and the host's state for `bytes` more of
    /// NAPLPS, and in the callback's and the second's allowances.
    fn naplps_room(&mut self, bytes: usize) -> Result<(), Reply> {
        let (callback, second) = self.naplps.rooms();
        if bytes > second {
            return Err(Reply::Range("NAPLPS_MAX_BYTES_PER_SECOND: no more NAPLPS may be appended in this second".to_owned()));
        }
        if bytes > callback {
            return Err(Reply::Range("NAPLPS_MAX_BYTES_PER_CALLBACK: no more NAPLPS may be appended in this callback".to_owned()));
        }
        self.room(bytes, bytes)
    }

    /// Runs `write` on an encoder from the stream's state and, if it
    /// succeeds and the bytes fit, appends them and keeps the state it
    /// leaves; otherwise nothing changes.
    fn naplps_write<T>(&mut self, write: impl FnOnce(&mut Encoder<'_>) -> Result<T, Reply>) -> Result<T, Reply> {
        self.naplps.begin();
        self.naplps_append(write)
    }

    /// As [`Host::naplps_write`], appended to the stream as it stands,
    /// in the generation it is in, opening none.
    fn naplps_append<T>(&mut self, write: impl FnOnce(&mut Encoder<'_>) -> Result<T, Reply>) -> Result<T, Reply> {
        let language = self.naplps.language.clone();
        let known = cast::Known(&self.naplps.cast, ContextId::Page);
        let mut encoder = Encoder::new(self.naplps.state.clone(), Place::Stream, &known, &language);
        let value = write(&mut encoder)?;
        encoder.end();
        let outcome = encoder.finish();
        self.naplps_keep(&outcome)?;
        Ok(value)
    }

    /// Keeps what an encoder wrote: its bytes appended, its state the
    /// stream's, the colour-map entries it changed, the definitions a
    /// RESET cleared forgotten.
    fn naplps_keep(&mut self, outcome: &stream::Outcome) -> Result<(), Reply> {
        self.naplps_room(outcome.out.len())?;
        let naplps = &mut self.naplps;
        naplps.note_changes(outcome);
        naplps.wait_tenths = naplps.wait_tenths.saturating_add(outcome.written.wait_tenths);
        naplps.state = outcome.state.clone();
        naplps.stage(&outcome.out);
        if outcome.written.cleared_macros {
            // RESET cleared the components' macros too: they are defined again.
            let mut again = Vec::new();
            naplps.cast.component_definitions(&mut again);
            naplps.stage_owed(&again);
        }
        if outcome.written.colour_map_reset && naplps.components.any() {
            // RESET returned the components' entries to the default map:
            // they are set again, unless the script set one of them after
            // the RESET, which is then the script's.
            let _ = naplps.ui_palette();
        }
        Ok(())
    }

    /// `paint` and `repaint` (section 7.3).
    fn naplps_paint(&mut self, repaint: bool, value: &Value, path: &Path) -> Result<Reply, Reply> {
        if !repaint {
            self.naplps_write(|encoder| encoder.instructions(value, path))?;
            return Ok(Reply::Undefined);
        }
        // A new generation: its opening, then the instructions from the
        // state it leaves, all or nothing.
        self.naplps.begin();
        let (opening, state) = self.naplps.opening();
        let language = self.naplps.language.clone();
        let known = cast::Known(&self.naplps.cast, ContextId::Page);
        let mut encoder = Encoder::new(state, Place::Stream, &known, &language);
        encoder.instructions(value, path)?;
        encoder.end();
        let encoder = encoder.finish();
        // The components, painted on the stream, are painted again over
        // the new generation (work package U3).
        let own = encoder.out.len();
        if own > self.naplps.rooms().0.min(self.naplps.rooms().1.saturating_sub(opening.len())) {
            return Err(Reply::Range("NAPLPS_MAX_BYTES_PER_CALLBACK: the repaint's instructions are more than may be appended now".to_owned()));
        }
        let replaced = if self.naplps.held.is_some() { 0 } else { self.naplps.staged.len() };
        let total = opening.len().saturating_add(own);
        if self.batch_bytes().saturating_sub(replaced).saturating_add(total) > self.batch_limit {
            return Err(Reply::Range("MAX_BATCH_BYTES: one step's output is full".to_owned()));
        }
        if self.state_bytes().saturating_add(total) > self.state_limit {
            return Err(Reply::Range("MAX_HOST_STATE_BYTES: the host holds as much for this container as it may".to_owned()));
        }
        let tick = self.naplps.tick;
        let naplps = &mut self.naplps;
        naplps.count(own);
        let mut bytes = opening;
        bytes.extend_from_slice(&encoder.out);
        naplps.wait_tenths = 0;
        naplps.note_changes(&encoder);
        naplps.state = encoder.state;
        // Rate: a generation at most once in NAPLPS_REPAINT_TICKS; a later
        // one is held, never thrown (section 7.3), and replaces one held.
        if naplps.generation_tick.is_some_and(|last| tick < last.saturating_add(NAPLPS_REPAINT_TICKS)) {
            naplps.held = Some(Held { bytes });
        } else {
            naplps.held = None;
            naplps.staged = bytes;
            naplps.new_generation = true;
            naplps.generation_tick = Some(tick);
        }
        naplps.cast.send_all();
        self.naplps_repaint_components();
        Ok(Reply::Undefined)
    }

    /// The components' drawing, painted again after a new generation.
    fn naplps_repaint_components(&mut self) {
        let programs: Vec<(Vec<i32>, String)> = self.naplps.components.programs().map(|(program, language)| (program.to_vec(), language.to_owned())).collect();
        // A repaint whose instructions reset the colour map, then set an
        // entry the components draw in, leaves the components undrawn
        // rather than drawn in the script's colours.
        if !programs.is_empty() && self.naplps.ui_palette().is_err() {
            return;
        }
        for (program, named) in programs {
            let language = if named.is_empty() { self.naplps.language.clone() } else { named };
            let mut painter = self.naplps.components_painter();
            let mut out = Vec::new();
            if painter.run(&program, &language, &cast::Defined(&self.naplps.cast, ContextId::Page), &mut out, usize::MAX, "NAPLPS_MAX_BYTES_PER_SECOND").is_ok()
            {
                self.naplps.append_owed(painter, &out);
            }
        }
    }

    /// `colorMap.define` (section 7.8): the lowest entry not used since the
    /// colour map's last reset that is neither nominal black nor nominal
    /// white, as colour mode 0 allocates (clause 5.3.2.5.1), set as
    /// `colorMap.set` sets.
    fn naplps_color_define(&mut self, value: &Value, path: &Path) -> Result<Reply, Reply> {
        let mut fields = Fields::of(value, path)?;
        let (name, name_path) = fields.required("name")?;
        let name = json::text(name, &name_path)?;
        if name.is_empty() || name.len() > MAX_COLOUR_NAME_BYTES {
            return Err(name_path.range("MAX_COLOUR_NAME_BYTES", "a colour's name is 1 to 32 bytes"));
        }
        if has_control(name) {
            return Err(name_path.type_error("a colour's name holds no control character"));
        }
        let (given, given_path) = fields.required("color")?;
        let colour = stream::colour_of(given, &given_path)?;
        fields.finish(&["name", "color"])?;
        self.naplps.begin();
        let mut palette = self.naplps.state.palette.clone();
        let entry = palette
            .allocate_unused(stream::colour_read(colour, self.naplps.state.lengths))
            .ok_or_else(|| path.range("NAPLPS_COLORS", "every entry but nominal black and nominal white is in use since the colour map's last reset"))?;
        self.naplps_write(|encoder| {
            encoder.set_entry(entry, colour);
            Ok(())
        })?;
        self.naplps_colour_written(entry);
        if let Some(slot) = self.naplps.names.get_mut(usize::from(entry)) {
            *slot = Some(name.to_owned());
        }
        Ok(Reply::Int(i32::from(entry)))
    }

    /// `colorMap.set` (section 7.8): any entry, 0 to 15.
    fn naplps_color_set(&mut self, value: &Value, path: &Path) -> Result<Reply, Reply> {
        let mut fields = Fields::of(value, path)?;
        let (entry, entry_path) = fields.required("entry")?;
        let entry = stream::entry_of(entry, &entry_path)?;
        let (given, given_path) = fields.required("color")?;
        let colour = stream::colour_of(given, &given_path)?;
        fields.finish(&["entry", "color"])?;
        self.naplps_write(|encoder| {
            encoder.set_entry(entry, colour);
            Ok(())
        })?;
        self.naplps_colour_written(entry);
        Ok(Reply::Undefined)
    }

    /// The script set colour-map entry `entry`: an animation of it ends
    /// (section 3.9, one writer a property).
    fn naplps_colour_written(&mut self, entry: u8) {
        self.animation_written(&super::animation::Subject::NaplpsEntry(entry), &[super::animation::Property::Colour]);
    }

    /// `defineMacro` (section 7.6).
    fn naplps_define_macro(&mut self, context: ContextId, value: &Value, path: &Path) -> Result<Reply, Reply> {
        let mut fields = Fields::of(value, path)?;
        let (id, id_path) = fields.required("id")?;
        let id = cast::id_of(id, &id_path)?.to_owned();
        let (instructions, instructions_path) = fields.required("instructions")?;
        let (mut execute, mut entry, mut default_domain) = (false, Lengths::POWER_UP, true);
        if let Some((options, options_path)) = fields.optional("options") {
            let mut options = Fields::of(options, &options_path)?;
            if let Some((value, path)) = options.optional("execute") {
                execute = json::boolean(value, &path)?;
            }
            if let Some((value, path)) = options.optional("domain") {
                let mut domain = Fields::of(value, &path)?;
                let bound = |clause: &str| format!("{} clause {clause}", stream::STANDARD);
                if let Some((value, path)) = domain.optional("multiValueBytes") {
                    entry.multi = u8::try_from(json::integer(value, &path, 1, i64::from(stream::MAX_MULTI_BYTES), &bound("5.3.2.2.3 (Table 5)"))?).unwrap_or(1);
                }
                if let Some((value, path)) = domain.optional("singleValueBytes") {
                    entry.single =
                        u8::try_from(json::integer(value, &path, 1, i64::from(stream::MAX_SINGLE_BYTES), &bound("5.3.2.2.2 (Table 4)"))?).unwrap_or(1);
                }
                domain.finish(&["multiValueBytes", "singleValueBytes"])?;
                default_domain = entry == Lengths::POWER_UP;
            }
            options.finish(&["execute", "domain"])?;
        }
        fields.finish(&["id", "instructions", "options"])?;
        // DEFP MACRO draws as it stores, into the picture stream, which is
        // the page's (section 3.1): the channel context's macros are drawn
        // by its objects alone.
        if execute && context != ContextId::Page {
            return Err(path.type_error("the channel context's macros are drawn by its objects: a DEFP MACRO (execute) draws into the picture stream, which is the page context's (script-api.md section 3.1)"));
        }
        // The channel context's DEF MACRO opens no generation: where the
        // page context has begun none, a generation's RESET would wipe the
        // page file's picture, so it is appended to the stream as it
        // stands, and a later generation defines it again
        // (`Cast::resend`).
        let opens = context == ContextId::Page;
        if opens {
            self.naplps.begin();
        }
        if execute && entry != self.naplps.state.lengths {
            return Err(path.rule(
                &format!("{} clauses 5.3.2.2 and 6.2.2.2", stream::STANDARD),
                "a DEFP MACRO executes as it is stored, so its DOMAIN lengths are the stream's where it is defined (script-api.md section 7.2)",
            ));
        }
        // The body: whole instructions, from a state of nothing known but
        // the lengths (a macro runs wherever it is called, clause 6.2.2).
        let language = self.naplps.language.clone();
        let known = cast::Known(&self.naplps.cast, context);
        let mut body = Encoder::new(State::unknown(entry), Place::Macro, &known, &language);
        body.instructions(instructions, &instructions_path)?;
        body.end();
        let body = body.finish();
        let depth = body.written.depth.saturating_add(1);
        if depth > naplps::limits::MAX_MACRO_DEPTH {
            return Err(path.range("MAX_MACRO_DEPTH", "the macro's calls nest deeper than the receiver runs them"));
        }
        let effect = stream::Effect { exit: body.state.clone(), forgets: body.written.forgets, colour_map: body.written.colour_map };
        let made = cast::ScriptMacro { id: id.clone(), entry, effect: effect.clone(), default_domain, depth };
        let (slot, unchanged) = self.naplps.cast.macro_slot(context, &made, &body.out, path)?;
        if unchanged && !execute {
            return Ok(Reply::Undefined);
        }
        let write = |encoder: &mut Encoder<'_>| {
            let kind = if execute { stream::c1::DEFP_MACRO } else { stream::c1::DEF_MACRO };
            encoder.control(&[stream::c0::ESC, kind, cast::code_of(slot)]);
            encoder.out.extend_from_slice(&body.out);
            encoder.out.extend_from_slice(&[stream::c0::ESC, stream::c1::END]);
            if execute {
                // DEFP executes as it stores, and what it changes persists.
                encoder.state.apply(&effect);
            }
            Ok(())
        };
        if opens {
            self.naplps_write(write)?;
        } else {
            self.naplps_append(write)?;
        }
        self.naplps.cast.store_macro(context, slot, made, body.out);
        Ok(Reply::Undefined)
    }

    /// `defineCharacter` (section 7.6): DEF DRCS, the instructions drawn
    /// into the character's buffer in the stream's state, END. Every
    /// change persists; at the end the drawing point is (0, 0) (clause
    /// 6.2.3).
    fn naplps_define_character(&mut self, value: &Value, path: &Path) -> Result<Reply, Reply> {
        let mut fields = Fields::of(value, path)?;
        let (id, id_path) = fields.required("id")?;
        let id = cast::id_of(id, &id_path)?.to_owned();
        let (instructions, instructions_path) = fields.required("instructions")?;
        fields.finish(&["id", "instructions"])?;
        let empty = json::list(instructions, &instructions_path)?.is_empty();
        let code = self.naplps.cast.character_code(&id).ok_or_else(|| path.range("DEFINABLE_CODES", "every code of the DRCS set holds a character"))?;
        let lengths = self.naplps.state.lengths;
        let field = self.naplps.state.text.map(|text| text.field);
        let mut body_bytes = Vec::new();
        self.naplps_write(|encoder| {
            encoder.control(&[stream::c0::ESC, stream::c1::DEF_DRCS, code]);
            let start = encoder.out.len();
            encoder.state.point = Some((0, 0));
            encoder.set_place(Place::Pattern);
            encoder.instructions(instructions, &instructions_path)?;
            encoder.end();
            body_bytes = encoder.out.get(start..).map(<[u8]>::to_vec).unwrap_or_default();
            encoder.control(&[stream::c0::ESC, stream::c1::END]);
            encoder.state.point = Some((0, 0));
            encoder.set_place(Place::Stream);
            Ok(())
        })?;
        if empty {
            self.naplps.cast.free_character(&id);
        } else {
            self.naplps.cast.keep_character(&id, code, lengths, field, body_bytes);
        }
        Ok(Reply::Undefined)
    }

    /// `defineTexture` (section 7.6): TEXTURE with the mask size, then DEF
    /// TEXTURE, the instructions, END (clauses 5.3.2.4.5 and 6.2.4).
    fn naplps_define_texture(&mut self, value: &Value, path: &Path) -> Result<Reply, Reply> {
        let mut fields = Fields::of(value, path)?;
        let (pattern, pattern_path) = fields.required("pattern")?;
        let letter = json::one_of(pattern, &pattern_path, &["A", "B", "C", "D"])?;
        let index = ["A", "B", "C", "D"].iter().position(|known| *known == letter).unwrap_or(0);
        let (mask, mask_path) = fields.required("mask")?;
        let (instructions, instructions_path) = fields.required("instructions")?;
        fields.finish(&["pattern", "mask", "instructions"])?;
        let lengths = self.naplps.state.lengths;
        let items = json::list(mask, &mask_path)?;
        let [width, height] = items else { return Err(mask_path.expected("an array of two numbers, [width, height]", mask)) };
        let size = (stream::coordinate(width, &mask_path.item(0), lengths)?, stream::coordinate(height, &mask_path.item(1), lengths)?);
        let mut body_bytes = Vec::new();
        self.naplps_write(|encoder| {
            // The texture attributes in force are kept; those not known are
            // written as their defaults (clause 5.3.2.9's texture reset).
            let texture = encoder.state.texture;
            let (line, fill, highlight) = texture.map_or((0, 0, false), |texture| (texture.line, texture.fill, texture.highlight));
            encoder.write_texture(line, fill, highlight, Some(size));
            let code = stream::FIRST_TEXTURE.saturating_add(u8::try_from(index).unwrap_or(0));
            encoder.control(&[stream::c0::ESC, stream::c1::DEF_TEXTURE, code]);
            let start = encoder.out.len();
            encoder.state.point = Some((0, 0));
            encoder.set_place(Place::Pattern);
            encoder.instructions(instructions, &instructions_path)?;
            encoder.end();
            body_bytes = encoder.out.get(start..).map(<[u8]>::to_vec).unwrap_or_default();
            encoder.control(&[stream::c0::ESC, stream::c1::END]);
            encoder.state.point = Some((0, 0));
            encoder.set_place(Place::Stream);
            Ok(())
        })?;
        self.naplps.cast.keep_texture(index, lengths, size, body_bytes);
        Ok(Reply::Undefined)
    }

    /// The next tick at which the host has a frame of one of `context`'s
    /// cycles to send, or the cycle's own operation to start it again in
    /// phase, after a record made the receiver forget it (TODO-7993).
    pub(super) fn naplps_wake(&self, context: ContextId) -> Option<u64> {
        if !self.naplps.drawn() {
            return None;
        }
        self.naplps.cast.next_drive(context, self.naplps.tick)
    }

    /// Moves the step's NAPLPS into its batch.
    pub(super) fn naplps_take(&mut self, batch: &mut Batch) {
        let title = self.context(ContextId::Page).map(|page| page.title.clone()).unwrap_or_default();
        self.naplps.take_batch(batch, &title);
    }
}

/// A tracked point's coordinates as the unit screen's numbers.
#[must_use]
pub fn unit_of(point: Tracked) -> (f64, f64) {
    let scale = f64::from(1_u32 << Lengths { multi: stream::MAX_MULTI_BYTES, single: 1 }.fraction_bits());
    #[allow(clippy::cast_precision_loss, reason = "a tracked coordinate is below 2^24 in magnitude, which a binary64 holds exactly")]
    let point = (point.0 as f64 / scale, point.1 as f64 / scale);
    point
}

#[cfg(test)]
mod tests;
