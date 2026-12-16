//! The ReGIS API's host half (script-api.md section 6; the ReGIS rows of
//! section 10.2, operations 200 to 217; TODO-7734 step 2): ReGIS v2's
//! numbered drawings (`neoteletext-renderer-regis/docs/regis-v2.md`) by
//! the ids a script gives them (section 3.9), their contents written by
//! the contents encoder from strict JSON (`contents`), the base's stream
//! (section 6.2), the output map (section 6.3), macrographs by id (section
//! 6.8), and the queries of section 6.13 answered from the host's own
//! receiver.
//!
//! The host allocates every drawing number and macrograph letter, and a
//! script never sees one (DEC-7732 version 5 item 6). An attribute change
//! stages `D(S n(…))`, a definition `D(B n) … D(E)`, a removal `D(K n)`.
//! At the end of a step that staged a drawing operation the host appends
//! one `D(C)` (and at the end of one that wrote only base commands or
//! macrograph definitions, one `;`, so that a string or number they end
//! with is drawn in that step: DEC-7952, TODO-7945)
//! and feeds the step's bytes to its own copy of the renderer's
//! [`Terminal`] (the code the receiver runs): if the commit would fail at
//! the receiver it fails here, the step's drawing operations are not sent,
//! the tables are put back as they stood before the step, and the
//! contexts are told. The same terminal answers `bounds`, `hits` and
//! `overlaps` from what the stream committed (section 6.13).
//!
//! The base's commands and macrograph definitions take effect at the
//! receiver at once, commit or no commit (`regis-v2.md`, "Rules for
//! contents", rules 2 and 4): they are kept apart as the step is written
//! and still sent when its commit is refused, so that the receiver and the
//! host's terminal hold the same base and the same macrographs.
//!
//! Every byte held is counted (section 10.1 rule 7; TODO-7272): a call
//! that would pass [`MAX_HOST_STATE_BYTES`](crate::limits::MAX_HOST_STATE_BYTES)
//! or [`MAX_BATCH_BYTES`](crate::limits::MAX_BATCH_BYTES) throws and
//! changes nothing.

use std::collections::HashMap;
use std::io::Write as _;
use std::sync::Arc;

use neoteletext_rules::animate::{Operation, OperationKind, code};
use neoteletext_rules::table::{Target, TargetKind};
use protocol::script::batch::Watch;
use protocol::script::{Batch, ContextId, EventKind as Carried, Renderer, Step};
use regis::{CommitError, Event as RegisEvent, Screen, Terminal};

use super::animation::{Property as Animated, Subject};
use super::{Host, Ints, LEVEL_WARN, Payload, Reply, cost, has_control, no_payload, range, renderer_name, text_of, type_error};
use crate::json::{self, Fields, Path, Value};
use crate::limits::regis::{
    API_SCREEN_HEIGHT, API_SCREEN_WIDTH, DEFAULT_LAYER, DEFINABLE_LOCATIONS, FIRST_DRAWING_NUMBER, LAST_DRAWING_NUMBER, LAST_PAGE_DRAWING_NUMBER, LAYERS,
    MACROGRAPHS, MAX_COLOUR_NAME_BYTES, MAX_COORDINATE, MAX_CYCLE_PERIOD, MAX_DRAWING_CONTENT_BYTES, MAX_DRAWING_DEPTH, MAX_DRAWING_RECORD_BYTES,
    MAX_FILL_VERTICES, MAX_FRAME, MAX_FRAME_ENTRIES, MAX_ID_BYTES, MAX_LOOK, MAX_MACROGRAPH_BYTES, MAX_PAINT_RATE, MAX_POINTS, MAX_WATCHED_PAINTINGS,
    MAX_WHEEL_THINGS, MIN_COORDINATE, MOST_DRAWINGS, OVERLAY_LAYER, PAINT_RATE_UNSET, REGIS_COLOURS,
};
use crate::limits::{CONTEXTS, MAX_LABEL_BYTES, MAX_POINTER_OBJECTS};
use crate::link::Context as _;
use crate::ops::{EventKind, Op, Property};

mod animated;
mod check;
mod contents;
mod rotated;
mod text;
mod ui;

use text::TextOptions;
pub(crate) use text::measure_width;
pub(super) use ui::Components;

use contents::{Piece, Place, Setting};

#[cfg(test)]
mod tests;

/// The text that commits a step's operations (`regis-v2.md`, "D operations").
const COMMIT: &[u8] = b"D(C)";
/// ReGIS's resynchronisation character (VT section 1.3.1), and a commit.
const RESYNCHRONISE_AND_COMMIT: &[u8] = b";D(C)";
/// What ends a step's output that carries no commit: ReGIS's
/// resynchronisation character (VT section 1.3.1). The renderer holds a
/// quoted string after its closing quote, and a number, until the next
/// byte, and the receiver never ends a script's appends itself
/// (`naplps-raster.md` RAS-12, DEC-7952), so a step that wrote only base
/// commands or macrograph definitions ends with this byte, as a step with
/// drawing operations ends with its `D(C)`. At command level it does
/// nothing else.
const END_WITHOUT_COMMIT: &[u8] = b";";
// `Regis::batch_bytes` counts a commit for every step with output, so
// the end without one must be no longer.
const _: () = assert!(END_WITHOUT_COMMIT.len() <= COMMIT.len());
/// The most bytes that wrap one attribute change: `D(S65535(` and `))`.
const SET_WRAPPER_BYTES: usize = 11;
/// The most bytes that wrap a definition: `D(B65535)` and `D(E)`.
const DEFINE_WRAPPER_BYTES: usize = 13;
/// The bytes that wrap one output-map setting: `S(M15` and `)` (VT
/// section 2.4).
const COLOUR_WRAPPER_BYTES: usize = 6;
/// What the host counts as held for each byte staged, beside the byte
/// itself in the step's output: the terminal's copy of the staged
/// operations, the staged scene's copy of a definition, and the
/// definition while it is being received. Counted until the commit, after
/// which the terminal's own figure says what it holds.
const HELD_FOR_STAGED_BYTE: usize = 3;
/// What the host counts as held for a drawing made in this step, until
/// the commit: its record in the terminal's staged scene and, from the
/// commit, in its committed scene, at the renderer's own figure for an
/// empty drawing's record (a label and a frame list are counted when
/// given, [`HELD_FOR_EXTRAS`]). After the commit the terminal's own
/// figure says what it holds (TODO-8142: the longest label and frame list
/// were counted for every drawing before).
const HELD_FOR_NEW_DRAWING: usize = 2 * regis::limits::DRAWING_RECORD_BYTES;
/// What the host counts as held, until the commit, for a label or a frame
/// list given to a drawing: the allocation the terminal's staged and
/// committed scenes each keep them in (their bytes are counted as staged,
/// [`HELD_FOR_STAGED_BYTE`]).
const HELD_FOR_EXTRAS: usize = 2 * regis::limits::DRAWING_EXTRAS_BYTES;
/// The two counts in front of an `Arc`'s value (the standard library's
/// `ArcInner`): a drawing's id is held in one, shared by the table, the
/// map from ids and the step's snapshot.
const SHARED_COUNTS_BYTES: usize = 2 * size_of::<usize>();
/// The control bytes the standard library's hash map keeps beyond one
/// for each bucket: one group, so that a probe never wraps (16 on the
/// targets with SSE2 or NEON, 8 elsewhere; 16 counted).
const MAP_GROUP_BYTES: usize = 16;
/// The places a table of drawings is first given, as the standard
/// library's vector first gives four for a value of this size; the table
/// then doubles.
const MIN_DRAWING_PLACES: usize = 4;

/// The memory one allocation of `bytes` holds, the allocator's header and
/// rounding with it (the renderer's figure, `ALLOCATION_OVERHEAD_BYTES`);
/// none for none.
const fn allocation(bytes: usize) -> usize {
    if bytes == 0 { 0 } else { bytes.saturating_add(regis::limits::ALLOCATION_OVERHEAD_BYTES) }
}

/// What the renderer charges its drawing records for a drawing with a
/// label of `label_bytes` (ISO 8859-1, a byte a character) and a frame
/// list of `frames` entries, as its stage charges them against
/// `MAX_DRAWING_RECORD_BYTES`: the record, and the allocation that holds
/// a label and a frame list, once either is given, with each at its
/// length (`neoteletext-renderer-regis`, `scene/stage.rs`, `create` and
/// `set_extra`).
const fn renderer_record_bytes(label_bytes: usize, frames: usize) -> usize {
    let extras = if label_bytes == 0 && frames == 0 {
        0
    } else {
        regis::limits::DRAWING_EXTRAS_BYTES.saturating_add(allocation(label_bytes)).saturating_add(allocation(frames.saturating_mul(size_of::<u16>())))
    };
    regis::limits::DRAWING_RECORD_BYTES.saturating_add(extras)
}

/// The buckets of the standard library's hash map of `capacity`: a power
/// of two, at least one more than the capacity, of which at most seven of
/// each eight are full from eight buckets up.
fn map_buckets(capacity: usize) -> usize {
    if capacity == 0 { 0 } else { capacity.saturating_add(1).max(capacity.saturating_mul(8) / 7).next_power_of_two() }
}

/// The memory the map from ids holds with `buckets`: an entry and a
/// control byte for each, and one group of control bytes more.
const fn map_bytes(buckets: usize) -> usize {
    if buckets == 0 { 0 } else { allocation(buckets.saturating_mul(size_of::<(Arc<str>, u16)>().saturating_add(1)).saturating_add(MAP_GROUP_BYTES)) }
}

/// What a change to the ReGIS state holds beside the step's output: in
/// the host's own tables, and in its terminal until the commit.
#[derive(Clone, Copy, Debug, Default)]
struct Holds {
    table: usize,
    until_commit: usize,
}

impl Holds {
    /// A change that holds nothing beside its output.
    const NONE: Self = Self { table: 0, until_commit: 0 };
}
/// The most bytes that wrap a macrograph's definition: `@:A` and `@;`
/// (VT section 9.1).
const MACROGRAPH_WRAPPER_BYTES: usize = 5;
/// The letter of the first macrograph (VT section 9.1: A to Z).
const FIRST_MACROGRAPH_LETTER: u8 = b'A';
/// The first output-map location `define` allocates; it allocates
/// [`DEFINABLE_LOCATIONS`] from here, 8 to 14 (section 6.3; DEC-7732
/// version 5 item 3).
const FIRST_DEFINABLE_LOCATION: usize = 8;
/// The bytes the screen of the host's terminal holds: two pages of the
/// renderer's screen, a byte a pixel.
const SCREEN_BYTES: usize = 2 * (regis::SCREEN_WIDTH as usize) * (regis::SCREEN_HEIGHT as usize);
/// The full stop that begins a class target (`NtTarget`, section 3.9).
const CLASS_MARK: char = '.';

const _: () = assert!(FIRST_DEFINABLE_LOCATION + DEFINABLE_LOCATIONS < REGIS_COLOURS, "location 15 stays the default's");
const _: () = assert!(MAX_POINTS <= MAX_FILL_VERTICES);

/// The bounds the ReGIS part of the prelude gives a script as
/// `nt.regis.limits` (`RegisLimits`, neoteletext-common
/// `api/limits/nt-regis.limits.json`), by name, each the constant the
/// host and the renderer enforce.
pub(crate) fn prelude_bounds() -> Vec<(&'static str, i64)> {
    let whole = |value: usize| i64::try_from(value).unwrap_or(i64::MAX);
    vec![
        ("width", i64::from(API_SCREEN_WIDTH)),
        ("height", i64::from(API_SCREEN_HEIGHT)),
        ("outputMapLocations", whole(REGIS_COLOURS)),
        ("definableLocations", whole(DEFINABLE_LOCATIONS)),
        ("maxColourNameBytes", whole(MAX_COLOUR_NAME_BYTES)),
        ("maxCoordinate", i64::from(MAX_COORDINATE)),
        ("maxDrawingNumber", i64::from(regis::limits::MAX_DRAWING_NUMBER)),
        ("maxContentsBytes", whole(regis::limits::MAX_DRAWING_CONTENT_BYTES)),
        // The host holds no counts of its own (TODO-7754): what it holds a
        // page's two contexts to together is the renderer's bounds.
        ("hostMaxDrawings", whole(MOST_DRAWINGS)),
        ("hostMaxContentsBytes", whole(MAX_DRAWING_CONTENT_BYTES)),
        ("hostMaxTotalContentsBytes", whole(MAX_DRAWING_CONTENT_BYTES)),
        ("maxStagedBytes", whole(regis::limits::MAX_STAGED_BYTES)),
        ("maxDepth", whole(MAX_DRAWING_DEPTH)),
        ("layers", i64::from(LAYERS)),
        ("maxFrames", whole(MAX_FRAME_ENTRIES)),
        ("maxPaintRate", i64::from(MAX_PAINT_RATE)),
        ("maxWatchedPaintings", whole(MAX_WATCHED_PAINTINGS)),
        ("macrographs", whole(MACROGRAPHS)),
        ("maxMacrographBytes", whole(MAX_MACROGRAPH_BYTES)),
        ("maxMacrographNesting", whole(regis::limits::MAX_MACROGRAPH_DEPTH)),
        ("maxPositionStack", whole(regis::limits::MAX_POSITION_STACK)),
        ("maxTextStack", whole(regis::limits::MAX_TEXT_STACK)),
        ("maxFillVertices", whole(MAX_FILL_VERTICES)),
        ("maxStringBytes", whole(regis::limits::MAX_STRING_BYTES)),
        ("maxTextChars", whole(crate::limits::MAX_TEXT_CHARS)),
        ("maxPatternMultiplier", i64::from(regis::limits::MAX_PATTERN_MULTIPLIER)),
        ("maxCellSide", i64::from(regis::limits::MAX_CELL_SIDE)),
        ("firstProvidedAlphabet", i64::from(regis::limits::FIRST_PROVIDED_ALPHABET)),
        ("providedSets", i64::from(regis::limits::PROVIDED_SETS)),
        ("maxPoints", whole(MAX_POINTS)),
        ("maxIdBytes", whole(MAX_ID_BYTES)),
        ("grantedWorkPerSecond", i64::try_from(regis::limits::GRANTED_WORK_PER_SECOND).unwrap_or(i64::MAX)),
    ]
}

/// The name the API gives a commit error (`regis-v2.md`, "Failed
/// commits"), and the bound a `RangeError` for it begins with.
pub(crate) const fn commit_error_name(error: u8) -> (&'static str, &'static str) {
    match error {
        1 => ("contents", "MAX_DRAWING_CONTENT_BYTES"),
        2 => ("staged", "MAX_STAGED_BYTES"),
        3 => ("depth", "MAX_DRAWING_DEPTH"),
        4 => ("cycle", "REGIS_COMMIT_CYCLE"),
        5 => ("parent", "REGIS_COMMIT_PARENT"),
        6 => ("work", "MAX_REBUILD_WORK"),
        8 => ("drawings", "MAX_DRAWING_RECORD_BYTES"),
        _ => ("malformed", "REGIS_COMMIT_MALFORMED"),
    }
}

/// One numbered drawing as the host holds it: its owner and id, its
/// attributes as staged, its classes, the size of the contents last sent
/// and where the step's output holds them while they wait for its
/// commit, and what the receiver's animation state was last asked for.
/// The contents themselves are held once, by the host's terminal once
/// committed and in the step's output until then (DEC-8300 item 1,
/// TODO-8235): [`Regis::sent`] reads them from there.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "each is one attribute or one fact of section 6.4's table, read where it is named")]
struct Drawing {
    number: u16,
    owner: ContextId,
    /// The id the script gave it (section 3.9); a component's drawing has
    /// one beginning with a full stop, which no script can name. Held once,
    /// shared by the map from ids and the step's snapshot.
    id: Arc<str>,
    /// Its class names, space-separated as given.
    class: Box<str>,
    parent: u16,
    source: u16,
    hover: u16,
    pressed: u16,
    alternative: u16,
    x: i16,
    y: i16,
    /// `order` (v2's L, ReGIS v2's `depth`).
    depth: i16,
    layer: u8,
    /// None while the stream has given it no `T` (DEC-7031 item 2).
    paint_rate: Option<u16>,
    visible: bool,
    detectable: bool,
    wheel: bool,
    /// Whether the receiver holds animation state for it.
    animated: bool,
    cycling: bool,
    frame: u16,
    look: u8,
    /// Where the last ANIMATE move (operation 15) put it, its `X` and `Y`
    /// as the receiver now takes them, until a reset or a change of `X`
    /// or `Y` forgets it (ANIM-6): what `bounds`, `hits` and `overlaps`
    /// follow (section 6.13, "at this tick").
    moved: Option<(i16, i16)>,
    clip: Option<[i16; 4]>,
    /// The bytes of the contents last sent, counted against
    /// `MAX_DRAWING_CONTENT_BYTES`.
    contents: usize,
    /// Where in the step's output its contents are staged, when the step
    /// defined them; `None` once they are committed, or when the step did
    /// not define them.
    staged: Option<core::ops::Range<usize>>,
    label: Option<Box<str>>,
    frames: Option<Box<[u16]>>,
    /// Whether it is a part of a component (section 8), which a script
    /// changes only through `nt.ui`.
    component: bool,
    /// The scope it was made in, which removes it when it ends (section
    /// 3.3); 0 when it was made in none.
    scope: i32,
}

impl Drawing {
    /// The memory it holds beside its place in the table: its id, and
    /// what [`Self::copied_bytes`] gives.
    fn heap_bytes(&self) -> usize {
        allocation(SHARED_COUNTS_BYTES.saturating_add(self.id.len())).saturating_add(self.copied_bytes())
    }

    /// The memory a copy of it allocates beside its place in a table: its
    /// classes, label and frame list, each at its length (its id is shared).
    fn copied_bytes(&self) -> usize {
        allocation(self.class.len())
            .saturating_add(self.label.as_deref().map_or(0, |label| allocation(label.len())))
            .saturating_add(self.frames.as_deref().map_or(0, |frames| allocation(size_of_val(frames))))
    }

    /// What the renderer charges its drawing records for it.
    fn record_bytes(&self) -> usize {
        renderer_record_bytes(self.label.as_deref().map_or(0, |label| label.chars().count()), self.frames.as_deref().map_or(0, <[u16]>::len))
    }

    /// Whether it has the class `name`.
    fn has_class(&self, name: &str) -> bool {
        self.class.split(' ').any(|class| class == name)
    }
}

/// What makes a drawing: its references and attributes as `D(S n(…))`
/// first gives them.
#[derive(Clone, Copy, Debug)]
pub(super) struct NewDrawing {
    pub(super) parent: u16,
    pub(super) source: u16,
    pub(super) layer: u8,
    pub(super) x: i16,
    pub(super) y: i16,
    pub(super) depth: i16,
    pub(super) rate: Option<u16>,
    pub(super) visible: bool,
    pub(super) detectable: bool,
    pub(super) wheel: bool,
}

/// One output-map location as the host holds it (section 6.3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Colour {
    /// The name `outputMap.define` gave it.
    name: Option<String>,
    /// The colour set and not yet written, as `S(M n…)` writes it.
    pending: Option<String>,
    /// The hue, lightness and saturation a host-run animation last sent,
    /// which `outputMap.get` answers until the script sets the location
    /// itself (section 6.3; section 3.9, one writer a property).
    animated: Option<[i64; 3]>,
}

/// One macrograph as the host holds it (section 6.8): its owner, its id
/// and its body, in the pieces that tell the host's writing from the
/// script's, for reading it back where it is called.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Macrograph {
    owner: ContextId,
    id: Box<str>,
    pieces: Vec<Piece>,
    /// The body's bytes.
    body: usize,
}

/// The tables as a step began, to put back if its commit fails.
struct Snapshot {
    /// The memory its copy of the drawings holds: their places, what each
    /// copy allocated, and the ids of drawings removed since, which only
    /// it holds now.
    held: usize,
    macrographs: [Option<Macrograph>; MACROGRAPHS],
    drawings: Vec<Drawing>,
    next: [u16; CONTEXTS],
    contents: [usize; CONTEXTS],
    colours: [Colour; REGIS_COLOURS],
    /// The drawings each context listened to, and for what.
    listens: Vec<(ContextId, i32, EventKind)>,
    /// The components' drawings as the step began.
    components: Vec<ui::Node>,
}

/// A failed commit, for one context to be told of: the `RangeError`'s
/// text.
struct Failure {
    message: String,
}

/// The host's own receiver: the renderer's terminal and a screen, fed
/// every step's checked bytes.
struct Receiver {
    terminal: Terminal,
    screen: Screen,
    /// The step's tick of the last grant of work by time; `None` before
    /// the first ([`Self::grant_to`]).
    granted: Option<u64>,
    /// Sixtieths of a unit granted and not yet given.
    remainder: u64,
}

impl Receiver {
    fn new() -> Self {
        Self { terminal: Terminal::new(), screen: Screen::new(), granted: None, remainder: 0 }
    }

    /// Grants the terminal the work the ticks since the last grant buy, to
    /// the step's tick `tick`, as the decoder grants the terminal that
    /// draws the page's base: the renderer's `GRANTED_WORK_PER_SECOND` for
    /// each second, a tick a sixtieth, the remainder carried (the limits
    /// audit's R-1, DEC-8351). So the host's terminal, which tells the
    /// script of a commit that fails, runs out of work where the
    /// receiver's would, and no sooner.
    fn grant_to(&mut self, tick: u64) {
        let ticks = self.granted.map_or(0, |from| tick.saturating_sub(from));
        self.granted = Some(self.granted.map_or(tick, |from| from.max(tick)));
        let scaled = ticks.saturating_mul(regis::limits::GRANTED_WORK_PER_SECOND).saturating_add(self.remainder);
        self.remainder = scaled.checked_rem(regis::limits::TICKS_PER_SECOND).unwrap_or(0);
        self.terminal.grant_work(scaled.checked_div(regis::limits::TICKS_PER_SECOND).unwrap_or(0));
    }

    fn feed(&mut self, bytes: &[u8]) -> Vec<RegisEvent> {
        self.terminal.feed_regis(&mut self.screen, bytes)
    }

    fn held_bytes(&self) -> usize {
        self.terminal.held_bytes().saturating_add(SCREEN_BYTES)
    }
}

/// The ReGIS state the host keeps for one page.
pub(super) struct Regis {
    /// The drawings, in order of number.
    drawings: Vec<Drawing>,
    /// The number of each script's drawing by its id, for each context:
    /// what names a drawing in every call (section 3.9), found without
    /// looking through the drawings. A component's drawings have none.
    ids: [HashMap<Arc<str>, u16>; CONTEXTS],
    /// The memory the drawings hold beside their places in the table
    /// (each one's [`Drawing::heap_bytes`]), kept as they change, so that
    /// counting the host's bytes at every call does not visit every
    /// drawing.
    heap: usize,
    /// What the renderer charges its drawing records for the drawings
    /// (each one's [`Drawing::record_bytes`]), kept as they change: the
    /// host refuses by `MAX_DRAWING_RECORD_BYTES` before its commit would
    /// be refused for it.
    records: usize,
    /// Where each context's next number is looked for.
    next: [u16; CONTEXTS],
    /// The bytes of contents each context's drawings hold.
    contents: [usize; CONTEXTS],
    /// The step's operations so far, in order: D operations, the base's
    /// commands and macrograph definitions.
    out: Vec<u8>,
    /// The base's commands and macrograph definitions alone, in order:
    /// what the receiver takes even when the commit is refused.
    base: Vec<u8>,
    /// The drawing whose `D(S n(…))` ends `out`, to which a further
    /// attribute is added.
    open_set: Option<u16>,
    /// What is counted as held for the step's operations until its commit.
    pending: usize,
    /// The step's animation operations.
    animate: Vec<Operation>,
    colours: [Colour; REGIS_COLOURS],
    /// The macrographs, by letter from A.
    macrographs: [Option<Macrograph>; MACROGRAPHS],
    snapshot: Option<Box<Snapshot>>,
    /// Made at the first step that sends ReGIS, so that a page of
    /// another renderer holds no screen for it.
    receiver: Option<Box<Receiver>>,
    /// What the receiver held after the last commit.
    receiver_held: usize,
    /// How many steps' commits were made or refused.
    epoch: u32,
    /// The step's bytes, checked, for the batch.
    ready: Option<Vec<u8>>,
    /// Whether the step's commit was already made.
    committed: bool,
    failures: [Option<Failure>; CONTEXTS],
    /// Whether the wheel list may differ from the one told.
    lists_changed: bool,
    wheel_told: Vec<i32>,
    /// What the components of the page are drawn as (section 8).
    ui: ui::Held,
    /// Whether this state began with the opening of the page context of
    /// the page now shown, and the channel context has not yet heard that
    /// the page before it was left.
    began_with_its_page: bool,
}

/// Writes text to a vector, which cannot fail.
fn put(out: &mut Vec<u8>, text: core::fmt::Arguments<'_>) {
    let _ = out.write_fmt(text);
}

/// The context's place in the per-context tables.
fn slot(context: ContextId) -> usize {
    context.index()
}

impl Regis {
    pub(super) fn new() -> Self {
        Self {
            drawings: Vec::new(),
            heap: 0,
            records: 0,
            ids: Default::default(),
            next: Self::first_numbers(),
            contents: [0; CONTEXTS],
            out: Vec::new(),
            base: Vec::new(),
            open_set: None,
            pending: 0,
            animate: Vec::new(),
            colours: Default::default(),
            macrographs: Default::default(),
            snapshot: None,
            receiver: None,
            receiver_held: 0,
            epoch: 0,
            ready: None,
            committed: false,
            failures: [None, None],
            lists_changed: false,
            wheel_told: Vec::new(),
            ui: ui::Held::default(),
            began_with_its_page: false,
        }
    }

    /// Where each context's numbers begin.
    fn first_numbers() -> [u16; CONTEXTS] {
        let mut first = [FIRST_DRAWING_NUMBER; CONTEXTS];
        if let Some(channel) = first.get_mut(slot(ContextId::Channel)) {
            *channel = LAST_PAGE_DRAWING_NUMBER.saturating_add(1);
        }
        first
    }

    /// The first and last number of `context`'s drawings.
    const fn numbers_of(context: ContextId) -> (u16, u16) {
        match context {
            ContextId::Page => (FIRST_DRAWING_NUMBER, LAST_PAGE_DRAWING_NUMBER),
            ContextId::Channel => (LAST_PAGE_DRAWING_NUMBER.saturating_add(1), LAST_DRAWING_NUMBER),
        }
    }

    /// Whether nothing is held: no drawing, nothing staged, no colour named.
    fn is_empty(&self) -> bool {
        self.drawings.is_empty()
            && self.out.is_empty()
            && self.animate.is_empty()
            && self.colours.iter().all(|colour| *colour == Colour::default())
            && self.macrographs.iter().all(Option::is_none)
    }

    fn get(&self, number: u16) -> Option<&Drawing> {
        self.drawings.binary_search_by_key(&number, |drawing| drawing.number).ok().and_then(|index| self.drawings.get(index))
    }

    fn get_mut(&mut self, number: u16) -> Option<&mut Drawing> {
        self.drawings.binary_search_by_key(&number, |drawing| drawing.number).ok().and_then(|index| self.drawings.get_mut(index))
    }

    /// The drawing of `context` named `id`, if any.
    fn find(&self, context: ContextId, id: &str) -> Option<u16> {
        self.ids.get(slot(context))?.get(id).copied()
    }

    /// Makes the map from ids to numbers, and the counts of what the
    /// drawings hold and of their records, again from the drawings, after
    /// the drawings were put back as they stood.
    fn index_again(&mut self) {
        self.heap = self.drawings.iter().fold(0, |sum, drawing| sum.saturating_add(drawing.heap_bytes()));
        self.records = self.drawings.iter().fold(0, |sum, drawing| sum.saturating_add(drawing.record_bytes()));
        // Each map keeps its room: what the host counts it holding is
        // what it allocated.
        for ids in &mut self.ids {
            ids.clear();
        }
        for drawing in self.drawings.iter().filter(|drawing| !drawing.component) {
            if let Some(ids) = self.ids.get_mut(slot(drawing.owner)) {
                ids.insert(drawing.id.clone(), drawing.number);
            }
        }
    }

    /// The drawing of `context` that `id` names, or the `TypeError`
    /// (section 10.1 rule 4: a checked lookup in the context's own table).
    fn resolve(&self, context: ContextId, id: &str, path: &Path) -> Result<u16, Reply> {
        self.find(context, id).ok_or_else(|| path.type_error(&format!("{} names no drawing of this context (section 3.9)", json::quote(id))))
    }

    /// The drawings of `context` that `target` names: one by its id, or
    /// every one of a class (`NtTarget`, section 3.9), in order of number.
    fn targets(&self, context: ContextId, target: &str, path: &Path) -> Result<Vec<u16>, Reply> {
        match target.strip_prefix(CLASS_MARK) {
            Some(class) => {
                if class.is_empty() || class.contains(' ') {
                    return Err(path.type_error("a class target is a full stop and one class name (section 3.9)"));
                }
                Ok(self
                    .drawings
                    .iter()
                    .filter(|drawing| drawing.owner == context && !drawing.component && drawing.has_class(class))
                    .map(|drawing| drawing.number)
                    .collect())
            }
            None => self.resolve(context, target, path).map(|number| vec![number]),
        }
    }

    /// The letter of the macrograph of `context` named `id`.
    fn macrograph_letter(&self, context: ContextId, id: &str) -> Option<u8> {
        let index = self.macrographs.iter().position(|held| held.as_ref().is_some_and(|held| held.owner == context && &*held.id == id))?;
        Some(letter_of(index))
    }

    /// How many macrographs `context` holds, and the bytes of their bodies.
    fn macrographs_of(&self, context: ContextId) -> (usize, usize) {
        self.macrographs
            .iter()
            .flatten()
            .filter(|held| held.owner == context)
            .fold((0, 0), |(count, bytes), held| (count.saturating_add(1), bytes.saturating_add(held.body)))
    }

    /// The bytes of every macrograph's body, both contexts' together.
    fn all_macrograph_bytes(&self) -> usize {
        self.macrographs.iter().flatten().fold(0, |bytes, held| bytes.saturating_add(held.body))
    }

    /// How many drawings `context` holds.
    fn count(&self, context: ContextId) -> usize {
        self.drawings.iter().filter(|drawing| drawing.owner == context).count()
    }

    /// The bytes of contents both contexts' drawings hold together.
    fn all_contents(&self) -> usize {
        self.contents.iter().fold(0, |sum, held| sum.saturating_add(*held))
    }

    /// The contents last sent for `drawing`, to send nothing when the next
    /// encoding is the same (section 6.4; TODO-7734 step 5) and to read
    /// them again where they call a macrograph (section 6.8): staged in
    /// the step's output when the step defined them, else as the host's
    /// terminal took them at the last commit. Never a copy (TODO-8235).
    fn sent(&self, drawing: &Drawing) -> &[u8] {
        match &drawing.staged {
            Some(staged) => self.out.get(staged.clone()).unwrap_or_default(),
            None => self.receiver.as_ref().and_then(|receiver| receiver.terminal.contents(drawing.number)).unwrap_or_default(),
        }
    }

    /// Whether contents of `bytes` may take the place of contents of
    /// `before` bytes: the renderer's bound on every drawing's contents
    /// together, or the `RangeError` naming it.
    fn contents_fit(&self, before: usize, bytes: usize) -> Result<(), Reply> {
        if self.all_contents().saturating_sub(before).saturating_add(bytes) > MAX_DRAWING_CONTENT_BYTES {
            return Err(range("MAX_DRAWING_CONTENT_BYTES", "the page's drawings hold as many bytes of contents as the renderer holds"));
        }
        Ok(())
    }

    /// How many drawings are in the chain from `number` up to its
    /// top-level ancestor, `number` among them; none when the chain is
    /// longer than a chain may be.
    fn chain(&self, number: u16) -> Option<usize> {
        let mut length = 0_usize;
        let mut at = number;
        while at != 0 {
            length = length.saturating_add(1);
            if length > MAX_DRAWING_DEPTH {
                return None;
            }
            at = self.get(at).map_or(0, |drawing| drawing.parent);
        }
        Some(length)
    }

    /// Whether `ancestor` is `number` or above it.
    fn is_at_or_above(&self, ancestor: u16, number: u16) -> bool {
        let mut at = number;
        // A chain is never longer than the table.
        for _ in 0..=self.drawings.len() {
            if at == ancestor {
                return true;
            }
            if at == 0 {
                return false;
            }
            at = self.get(at).map_or(0, |drawing| drawing.parent);
        }
        false
    }

    /// The top-level drawing above `number`, or itself.
    fn top(&self, number: u16) -> u16 {
        let mut at = number;
        for _ in 0..=self.drawings.len() {
            match self.get(at).map(|drawing| drawing.parent) {
                Some(parent) if parent != 0 => at = parent,
                _ => break,
            }
        }
        at
    }

    /// A number for a new drawing of `context`: the next from where the
    /// last was found that no drawing has and none had as the step began,
    /// so that a number freed in a step names nothing else until the
    /// step's commit has been made or refused.
    fn allocate(&mut self, context: ContextId) -> Option<u16> {
        let (first, last) = Self::numbers_of(context);
        let mut number = self.next.get(slot(context)).copied().unwrap_or(first).clamp(first, last);
        let taken = |regis: &Self, number: u16| {
            regis.get(number).is_some()
                || regis.snapshot.as_ref().is_some_and(|snapshot| snapshot.drawings.binary_search_by_key(&number, |drawing| drawing.number).is_ok())
        };
        // The range holds more numbers than can be taken (asserted in the
        // limits), so a free one is found within this many looks.
        for _ in 0..=MOST_DRAWINGS.saturating_mul(2) {
            let after = if number >= last { first } else { number.saturating_add(1) };
            if !taken(self, number) {
                if let Some(next) = self.next.get_mut(slot(context)) {
                    *next = after;
                }
                return Some(number);
            }
            number = after;
        }
        None
    }

    /// Adds attribute text to the step's operations for drawing `number`:
    /// to the `D(S n(…))` that ends them when that is this drawing's, or
    /// in a new one.
    fn stage_set(&mut self, number: u16, attributes: &[u8]) {
        if self.open_set == Some(number) && self.out.ends_with(b"))") {
            self.out.truncate(self.out.len().saturating_sub(2));
            self.out.push(b',');
        } else {
            put(&mut self.out, format_args!("D(S{number}("));
        }
        self.out.extend_from_slice(attributes);
        self.out.extend_from_slice(b"))");
        self.open_set = Some(number);
    }

    /// Adds an operation that is not an attribute change.
    fn stage(&mut self, operation: &[u8]) {
        self.out.extend_from_slice(operation);
        self.open_set = None;
    }

    /// Adds base commands or a macrograph definition: taken by the
    /// receiver at once, commit or no commit.
    fn stage_base(&mut self, bytes: &[u8]) {
        self.stage(bytes);
        self.base.extend_from_slice(bytes);
    }

    /// The bytes of the step's output so far, with what its end will
    /// add: the commit (or the shorter end of a step with none), once
    /// anything is staged, and each colour that waits to be written.
    pub(super) fn batch_bytes(&self) -> usize {
        let commit = if self.out.is_empty() { 0 } else { COMMIT.len() };
        let colours = self
            .colours
            .iter()
            .filter_map(|colour| colour.pending.as_ref())
            .fold(0_usize, |sum, colour| sum.saturating_add(colour.len()).saturating_add(COLOUR_WRAPPER_BYTES));
        self.out
            .len()
            .saturating_add(commit)
            .saturating_add(colours)
            .saturating_add(self.base.len())
            .saturating_add(self.animate.len().saturating_mul(size_of::<Operation>()))
    }

    /// The memory the table of drawings holds, at their real sizes
    /// (TODO-8142): the vector's places, every one it has room for, and
    /// each drawing's id, classes, label and frame list at their lengths.
    /// Its contents are not held here: the terminal's figure counts them
    /// once committed, and what is staged counts them until then.
    fn table_bytes(&self) -> usize {
        allocation(self.drawings.capacity().saturating_mul(size_of::<Drawing>())).saturating_add(self.heap)
    }

    /// Changes drawing `number` by `change`, keeping the count of what
    /// the drawings hold.
    fn change_held(&mut self, number: u16, change: impl FnOnce(&mut Drawing)) {
        let (mut heap, mut records) = (self.heap, self.records);
        if let Some(drawing) = self.get_mut(number) {
            heap = heap.saturating_sub(drawing.heap_bytes());
            records = records.saturating_sub(drawing.record_bytes());
            change(drawing);
            heap = heap.saturating_add(drawing.heap_bytes());
            records = records.saturating_add(drawing.record_bytes());
        }
        (self.heap, self.records) = (heap, records);
    }

    /// Whether the renderer's drawing records have room for drawing
    /// `number` (none for a drawing not yet made) to be charged `after`,
    /// or the `RangeError` naming `MAX_DRAWING_RECORD_BYTES`.
    fn records_fit(&self, number: u16, after: usize) -> Result<(), Reply> {
        let before = self.get(number).map_or(0, Drawing::record_bytes);
        if self.records.saturating_sub(before).saturating_add(after) > MAX_DRAWING_RECORD_BYTES {
            return Err(range("MAX_DRAWING_RECORD_BYTES", "the renderer's drawing records hold as much as they may"));
        }
        Ok(())
    }

    /// The memory the maps from ids hold, each at the buckets its capacity
    /// gives (the ids themselves are the drawings').
    fn index_bytes(&self) -> usize {
        self.ids.iter().fold(0, |sum, ids| sum.saturating_add(map_bytes(map_buckets(ids.capacity()))))
    }

    /// What a copy of the drawings made now for the step's snapshot holds:
    /// exactly their places, and what each copy allocates.
    fn snapshot_drawings_bytes(&self) -> usize {
        let places = allocation(self.drawings.len().saturating_mul(size_of::<Drawing>()));
        self.drawings.iter().fold(places, |sum, drawing| sum.saturating_add(drawing.copied_bytes()))
    }

    /// What making one more drawing of `context` with an id of `id_bytes`
    /// holds: the table's growth when it is full (it doubles, the new
    /// places held beside the old while they are moved), the id, the map
    /// from ids' growth when it is full, and the drawing's records in the
    /// terminal until the commit.
    fn new_drawing_holds(&self, context: ContextId, id_bytes: usize, component: bool) -> Holds {
        let grows = if self.drawings.len() < self.drawings.capacity() {
            0
        } else {
            allocation(self.drawings.capacity().saturating_mul(2).max(MIN_DRAWING_PLACES).saturating_mul(size_of::<Drawing>()))
        };
        let index = match self.ids.get(slot(context)) {
            Some(ids) if !component && ids.len() >= ids.capacity() => map_bytes(map_buckets(ids.capacity().saturating_add(1))),
            _ => 0,
        };
        let id = allocation(SHARED_COUNTS_BYTES.saturating_add(id_bytes));
        Holds { table: grows.saturating_add(index).saturating_add(id), until_commit: HELD_FOR_NEW_DRAWING }
    }

    /// The bytes held beside the step's output: the table, its snapshot
    /// while a step changes it, the maps from ids; the receiver; what the
    /// step's operations will add to it; the colour names; a failure not
    /// yet told; and the bytes checked and waiting for the batch.
    pub(super) fn held_bytes(&self) -> usize {
        let mut bytes = self.table_bytes().saturating_add(self.index_bytes());
        bytes = bytes.saturating_add(self.snapshot.as_ref().map_or(0, |snapshot| {
            snapshot.held.saturating_add(
                snapshot
                    .listens
                    .len()
                    .saturating_mul(size_of::<(ContextId, i32, EventKind)>())
                    .saturating_add(REGIS_COLOURS.saturating_mul(size_of::<Colour>()))
                    .saturating_add(snapshot.components.len().saturating_mul(size_of::<ui::Node>())),
            )
        }));
        bytes = bytes.saturating_add(self.receiver_held).saturating_add(self.pending);
        bytes = self
            .colours
            .iter()
            .fold(bytes, |sum, colour| sum.saturating_add(colour.name.as_deref().map_or(0, cost)).saturating_add(colour.pending.as_deref().map_or(0, cost)));
        // The macrographs' bodies, as they are and as the step began.
        bytes = self
            .macrographs
            .iter()
            .flatten()
            .fold(bytes, |sum, held| sum.saturating_add(held.body.saturating_mul(2)).saturating_add(held.id.len()).saturating_add(size_of::<Macrograph>()));
        bytes = bytes.saturating_add(self.ui.held_bytes());
        bytes = self.failures.iter().flatten().fold(bytes, |sum, failure| sum.saturating_add(failure.message.len()));
        bytes = bytes.saturating_add(self.wheel_told.len().saturating_mul(size_of::<i32>()));
        bytes.saturating_add(self.ready.as_ref().map_or(0, Vec::len))
    }

    /// The numbers of `number` and every drawing below it, in order.
    fn with_descendants(&self, number: u16) -> Vec<u16> {
        let mut found = vec![number];
        // Each pass finds the children of those found; a chain is at most
        // as long as the table, and usually a few drawings.
        loop {
            let before = found.len();
            for drawing in &self.drawings {
                if drawing.parent != 0 && found.binary_search(&drawing.parent).is_ok() && found.binary_search(&drawing.number).is_err() {
                    let at = found.binary_search(&drawing.number).unwrap_or_else(|at| at);
                    found.insert(at, drawing.number);
                }
            }
            if found.len() == before {
                return found;
            }
        }
    }

    /// Forgets the drawings `numbers` (in order): their records and their
    /// contents' bytes.
    fn forget(&mut self, numbers: &[u16]) {
        for drawing in self.drawings.iter().filter(|drawing| numbers.binary_search(&drawing.number).is_ok()) {
            if let Some(held) = self.contents.get_mut(slot(drawing.owner)) {
                *held = held.saturating_sub(drawing.contents);
            }
            self.heap = self.heap.saturating_sub(drawing.heap_bytes());
            self.records = self.records.saturating_sub(drawing.record_bytes());
            // The step's snapshot shares its id, and now alone holds it.
            if let Some(snapshot) = &mut self.snapshot {
                snapshot.held = snapshot.held.saturating_add(allocation(SHARED_COUNTS_BYTES.saturating_add(drawing.id.len())));
            }
        }
        self.drawings.retain(|drawing| numbers.binary_search(&drawing.number).is_err());
        for ids in &mut self.ids {
            ids.retain(|_, number| numbers.binary_search(number).is_err());
        }
        // An animation operation of this step on a drawing that is gone
        // has nothing to act on.
        self.animate.retain(|operation| numbers.binary_search(&operation.target.number).is_err());
        self.lists_changed = true;
    }

    /// The drawings that take the wheel, as the decoder is told them: by
    /// number.
    fn wheel_list(&self) -> Vec<i32> {
        self.drawings.iter().filter(|drawing| drawing.wheel).map(|drawing| i32::from(drawing.number)).collect()
    }

    /// Drawing `number`'s rectangle on the renderer's screen as the stream
    /// last committed it (section 6.13), from the host's own terminal.
    /// The host's terminal draws the committed stream, which carries no
    /// ANIMATE operation, so the rectangle is moved here by what each
    /// ANIMATE move of the drawing and of its ancestors changed of its
    /// position, and cut to the screen as the receiver cuts it.
    fn bounds(&self, number: u16) -> Option<regis::Rectangle> {
        let drawn = self.receiver.as_ref()?.terminal.bounds(number)?;
        let (mut right_by, mut down_by) = (0_i64, 0_i64);
        let mut at = number;
        for _ in 0..=self.drawings.len() {
            let Some(drawing) = self.get(at) else { break };
            if let Some((x, y)) = drawing.moved {
                right_by = right_by.saturating_add(i64::from(x).saturating_sub(i64::from(drawing.x)));
                down_by = down_by.saturating_add(i64::from(y).saturating_sub(i64::from(drawing.y)));
            }
            if drawing.parent == 0 {
                break;
            }
            at = drawing.parent;
        }
        let cut = |start: u32, length: u32, by: i64, screen: u32| -> Option<(u32, u32)> {
            let from = i64::from(start).saturating_add(by);
            let to = from.saturating_add(i64::from(length)).min(i64::from(screen));
            let from = from.max(0);
            (to > from).then(|| (u32::try_from(from).unwrap_or(0), u32::try_from(to.saturating_sub(from)).unwrap_or(0)))
        };
        let (x, width) = cut(drawn.x, drawn.width, right_by, regis::SCREEN_WIDTH)?;
        let (y, height) = cut(drawn.y, drawn.height, down_by, regis::SCREEN_HEIGHT)?;
        Some(regis::Rectangle { x, y, width, height })
    }

    /// Where drawing `number` stands among those on the screen, topmost
    /// last: its top-level drawing's layer, order and number, then its
    /// own (section 6.4, "Order among top-level drawings").
    fn stacking(&self, number: u16) -> (u8, i16, u16, u16) {
        let top = self.top(number);
        self.get(top).map_or((0, 0, 0, number), |drawing| (drawing.layer, drawing.depth, top, number))
    }
}

/// `value` as a signed 16-bit attribute value, or the `RangeError`.
fn attribute(value: i32, what: &str) -> Result<i16, Reply> {
    i16::try_from(value).map_err(|_| Reply::Range(format!("MAX_COORDINATE: {what} is {MIN_COORDINATE} to {MAX_COORDINATE}, not {value}")))
}

/// The letter of the macrograph at `index`.
fn letter_of(index: usize) -> u8 {
    FIRST_MACROGRAPH_LETTER.saturating_add(u8::try_from(index).unwrap_or(0))
}

/// The macrographs a reading expands, the context's own as they stand.
struct Bodies<'a> {
    macrographs: &'a [Option<Macrograph>],
    context: ContextId,
}

impl check::Macrographs for Bodies<'_> {
    fn body(&self, letter: u8) -> Option<&[Piece]> {
        let index = usize::from(letter.checked_sub(FIRST_MACROGRAPH_LETTER)?);
        let held = self.macrographs.get(index)?.as_ref()?;
        (held.owner == self.context).then_some(held.pieces.as_slice())
    }
}

/// Whether two rectangles share a pixel.
fn intersect(a: &regis::Rectangle, b: &regis::Rectangle) -> bool {
    let (a_right, a_bottom) = (a.x.saturating_add(a.width), a.y.saturating_add(a.height));
    let (b_right, b_bottom) = (b.x.saturating_add(b.width), b.y.saturating_add(b.height));
    a.x < b_right && b.x < a_right && a.y < b_bottom && b.y < a_bottom
}

/// An id (`NtId`, section 3.9): 1 to `MAX_ID_BYTES` bytes, not starting
/// with a full stop.
fn id_of<'v>(value: &'v Value, path: &Path) -> Result<&'v str, Reply> {
    let id = json::text(value, path)?;
    if id.is_empty() || id.starts_with(CLASS_MARK) {
        return Err(path.type_error("an id is 1 or more bytes not starting with a full stop; \".name\" is a class (section 3.9)"));
    }
    if id.len() > MAX_ID_BYTES {
        return Err(path.range("MAX_ID_BYTES", &format!("an id is at most {MAX_ID_BYTES} bytes (section 3.9)")));
    }
    Ok(id)
}

/// A target (`NtTarget`): an id, or a full stop and a class name.
fn target_of<'v>(value: &'v Value, path: &Path) -> Result<&'v str, Reply> {
    let target = json::text(value, path)?;
    if target.is_empty() {
        return Err(path.type_error("a target is an id or \".class\" (section 3.9)"));
    }
    if target.len() > MAX_ID_BYTES.saturating_add(CLASS_MARK.len_utf8()) {
        return Err(path.range("MAX_ID_BYTES", &format!("an id or a class name is at most {MAX_ID_BYTES} bytes (section 3.9)")));
    }
    Ok(target)
}

/// A whole number of a JSON document within `low` to `high`.
fn whole_number<T: TryFrom<i64>>(value: &Value, path: &Path, low: i64, high: i64, bound: &str) -> Result<T, Reply> {
    let number = json::integer(value, path, low, high, bound)?;
    T::try_from(number).map_err(|_| path.range(bound, "out of range"))
}

/// The attributes of section 6.4 a call gives (`RegisAttributes`), each
/// given or not, read and checked whole before any is taken.
#[derive(Default)]
#[expect(clippy::option_option, reason = "an attribute not given differs from one given as null")]
struct Attributes {
    x: Option<i16>,
    y: Option<i16>,
    order: Option<i16>,
    shown: Option<bool>,
    parent: Option<u16>,
    source: Option<u16>,
    hover: Option<u16>,
    pressed: Option<u16>,
    alternative: Option<u16>,
    detectable: Option<bool>,
    clip: Option<Option<[i16; 4]>>,
    layer: Option<u8>,
    frames: Option<Vec<u16>>,
    paint_rate: Option<Option<u16>>,
    label: Option<String>,
    class: Option<String>,
    wheel: Option<bool>,
}

/// The members of `RegisAttributes` (the schema's), and with them
/// `contents` for `RegisDrawing`.
const ATTRIBUTES: &[&str] = &[
    "x",
    "y",
    "order",
    "shown",
    "parent",
    "source",
    "hover",
    "pressed",
    "alternative",
    "detectable",
    "clip",
    "layer",
    "frames",
    "paintRate",
    "label",
    "class",
    "wheel",
];
const DRAWING_MEMBERS: &[&str] = &[
    "x",
    "y",
    "order",
    "shown",
    "parent",
    "source",
    "hover",
    "pressed",
    "alternative",
    "detectable",
    "clip",
    "layer",
    "frames",
    "paintRate",
    "label",
    "class",
    "wheel",
    "contents",
];
/// `NtOrder`'s range (section 3.9: -128 to 127).
const MIN_ORDER: i64 = i8::MIN as i64;
const MAX_ORDER: i64 = i8::MAX as i64;

impl Attributes {
    /// Reads the attributes of `fields`, resolving each reference among
    /// `context`'s drawings.
    fn read(fields: &mut Fields<'_>, regis: &Regis, context: ContextId) -> Result<Self, Reply> {
        let signed = |value: &Value, at: &Path| whole_number::<i16>(value, at, i64::from(MIN_COORDINATE), i64::from(MAX_COORDINATE), "MAX_COORDINATE");
        let flag = |value: &Value, at: &Path| json::boolean(value, at);
        let reference =
            |value: &Value, at: &Path| -> Result<u16, Reply> { if *value == Value::Null { Ok(0) } else { regis.resolve(context, id_of(value, at)?, at) } };
        let mut read = Self::default();
        if let Some((value, at)) = fields.optional("x") {
            read.x = Some(signed(value, &at)?);
        }
        if let Some((value, at)) = fields.optional("y") {
            read.y = Some(signed(value, &at)?);
        }
        if let Some((value, at)) = fields.optional("order") {
            read.order = Some(whole_number(value, &at, MIN_ORDER, MAX_ORDER, "NT_ORDER")?);
        }
        if let Some((value, at)) = fields.optional("shown") {
            read.shown = Some(flag(value, &at)?);
        }
        for (name, slot) in [
            ("parent", &mut read.parent),
            ("source", &mut read.source),
            ("hover", &mut read.hover),
            ("pressed", &mut read.pressed),
            ("alternative", &mut read.alternative),
        ] {
            if let Some((value, at)) = fields.optional(name) {
                *slot = Some(reference(value, &at)?);
            }
        }
        if let Some((value, at)) = fields.optional("detectable") {
            read.detectable = Some(flag(value, &at)?);
        }
        if let Some((value, at)) = fields.optional("clip") {
            read.clip = Some(if *value == Value::Null {
                None
            } else {
                let mut clip = Fields::of(value, &at)?;
                let mut part = |name: &str, low: i64| -> Result<i16, Reply> {
                    let (member, member_at) = clip.required(name)?;
                    whole_number(member, &member_at, low, i64::from(MAX_COORDINATE), "MAX_COORDINATE")
                };
                let rectangle = [part("x", i64::from(MIN_COORDINATE))?, part("y", i64::from(MIN_COORDINATE))?, part("width", 0)?, part("height", 0)?];
                clip.finish(&["x", "y", "width", "height"])?;
                Some(rectangle)
            });
        }
        if let Some((value, at)) = fields.optional("layer") {
            read.layer = Some(whole_number(value, &at, 0, i64::from(LAYERS).saturating_sub(1), "LAYERS")?);
        }
        if let Some((value, at)) = fields.optional("frames") {
            read.frames = Some(if *value == Value::Null {
                Vec::new()
            } else {
                let items = json::list(value, &at)?;
                if items.is_empty() {
                    return Err(at.expected("1 or more ids, or null", value));
                }
                if items.len() > MAX_FRAME_ENTRIES {
                    return Err(at.range("MAX_FRAME_ENTRIES", &format!("a frame list has at most {MAX_FRAME_ENTRIES} entries")));
                }
                items.iter().enumerate().map(|(index, item)| reference(item, &at.item(index))).collect::<Result<Vec<u16>, Reply>>()?
            });
        }
        if let Some((value, at)) = fields.optional("paintRate") {
            read.paint_rate = Some(if *value == Value::Null { None } else { Some(whole_number(value, &at, 0, i64::from(MAX_PAINT_RATE), "MAX_PAINT_RATE")?) });
        }
        if let Some((value, at)) = fields.optional("label") {
            read.label = Some(if *value == Value::Null { String::new() } else { json::text(value, &at)?.to_owned() });
        }
        if let Some((value, at)) = fields.optional("class") {
            // A drawing's class names are the host's own bookkeeping, never
            // sent to the renderer: they are bounded by the one call's copy
            // (`MAX_HOST_BYTES`) and charged their bytes to
            // `MAX_HOST_STATE_BYTES` with the drawing's other held bytes, as every table
            // of the host is (REQ-7743 item 2). The count of 1,024 bytes
            // that refused naming `MAX_STRING_BYTES`, a string of the
            // renderer's they never become, was withdrawn (limits audit
            // R-7, 16 December 2026, DEC-8338). A class target scans the
            // drawings' names, which those two bounds hold.
            let class = json::text(value, &at)?;
            if class.split(' ').any(|name| name.starts_with(CLASS_MARK)) || has_control(class) {
                return Err(at.type_error("class names are separated by spaces, hold no control character and do not start with a full stop"));
            }
            read.class = Some(class.to_owned());
        }
        if let Some((value, at)) = fields.optional("wheel") {
            read.wheel = Some(flag(value, &at)?);
        }
        Ok(read)
    }
}

/// The attributes of a new drawing's set command: only what differs from
/// a new drawing's defaults is written (`regis-v2.md`, "Attributes"); `X0`
/// alone makes the drawing.
fn drawing_attributes(new: &NewDrawing) -> Vec<u8> {
    let NewDrawing { parent, source, layer: in_layer, x, y, depth, rate, visible, detectable, .. } = *new;
    let mut text = Vec::new();
    let add = |text: &mut Vec<u8>, attribute: core::fmt::Arguments<'_>| {
        if !text.is_empty() {
            text.push(b',');
        }
        put(text, attribute);
    };
    if parent != 0 {
        add(&mut text, format_args!("P{parent}"));
    }
    if source != 0 {
        add(&mut text, format_args!("R{source}"));
    }
    if i32::from(in_layer) != DEFAULT_LAYER {
        add(&mut text, format_args!("G{in_layer}"));
    }
    if x != 0 || (text.is_empty() && y == 0 && depth == 0 && rate.is_none() && visible && !detectable) {
        add(&mut text, format_args!("X{x}"));
    }
    if y != 0 {
        add(&mut text, format_args!("Y{y}"));
    }
    if depth != 0 {
        add(&mut text, format_args!("L{depth}"));
    }
    if let Some(rate) = rate {
        add(&mut text, format_args!("T{rate}"));
    }
    if !visible {
        add(&mut text, format_args!("V0"));
    }
    if detectable {
        add(&mut text, format_args!("I1"));
    }
    text
}

/// What a change to the step's ReGIS adds: to the host's bytes, to the
/// step's output, and to what is counted as held until the commit.
struct Needs {
    held: usize,
    output: usize,
    until_commit: usize,
}

impl Host {
    /// Whether the ReGIS API is `context`'s to call: the page shown is a
    /// ReGIS page (section 3.1: the channel context is given the renderer
    /// API of the page shown).
    fn regis_available(&self, context: ContextId) -> Result<(), Reply> {
        let held = self.context(context).ok_or_else(|| type_error("the context is not open"))?;
        let renderer = match (context, &held.shown) {
            (ContextId::Channel, Some(shown)) => shown.renderer,
            _ => renderer_name(held.open.renderer),
        };
        if renderer == renderer_name(Renderer::Regis) { Ok(()) } else { Err(type_error("the page shown is not a ReGIS page: nt.regis draws only on one")) }
    }

    /// Room for `output` more bytes of ReGIS in the step's output and
    /// what the change `holds` beside it, or the `RangeError`; then the
    /// step's first change keeps the tables as they stood.
    fn regis_room(&mut self, output: usize, holds: Holds) -> Result<(), Reply> {
        let needs = self.regis_needs(output, holds);
        self.room(needs.held, needs.output)?;
        self.regis_begin_change();
        self.regis.pending = self.regis.pending.saturating_add(needs.until_commit);
        Ok(())
    }

    /// What staging `output` more bytes of ReGIS, with what the change
    /// `holds` beside them, adds to the host's bytes and to the step's
    /// output, as [`Self::regis_room`] asks room for them.
    fn regis_needs(&self, output: usize, holds: Holds) -> Needs {
        let until_commit = output.saturating_mul(HELD_FOR_STAGED_BYTE).saturating_add(holds.until_commit);
        // Before the snapshot, its cost is the cost of what it would hold.
        let snapshot = if self.regis.snapshot.is_none() {
            self.regis_listens()
                .len()
                .saturating_mul(size_of::<(ContextId, i32, EventKind)>())
                .saturating_add(self.regis.ui.nodes.len().saturating_mul(size_of::<ui::Node>()))
                .saturating_add(self.regis.snapshot_drawings_bytes())
        } else {
            0
        };
        // The first operation staged brings the step's commit with it.
        let output = if output > 0 && self.regis.out.is_empty() { output.saturating_add(COMMIT.len()) } else { output };
        Needs { held: until_commit.saturating_add(output).saturating_add(holds.table).saturating_add(snapshot), output, until_commit }
    }

    /// The drawings the contexts listen to, and for what.
    fn regis_listens(&self) -> Vec<(ContextId, i32, EventKind)> {
        [ContextId::Channel, ContextId::Page]
            .into_iter()
            .filter_map(|context| self.context(context).map(|held| (context, held)))
            .flat_map(|(context, held)| held.listens.iter().filter(|(handle, _)| *handle > 0).map(move |(handle, kind)| (context, *handle, *kind)))
            .collect()
    }

    /// Keeps the tables as they stand, before the step's first change.
    fn regis_begin_change(&mut self) {
        if self.regis.snapshot.is_none() {
            let listens = self.regis_listens();
            let regis = &self.regis;
            let snapshot = Snapshot {
                held: regis.snapshot_drawings_bytes(),
                macrographs: regis.macrographs.clone(),
                drawings: regis.drawings.clone(),
                next: regis.next,
                contents: regis.contents,
                colours: regis.colours.clone(),
                listens,
                components: regis.ui.nodes.clone(),
            };
            self.regis.snapshot = Some(Box::new(snapshot));
        }
    }

    /// Drops what the contexts listen for on the drawings `numbers` (in order).
    fn regis_unlisten(&mut self, numbers: &[u16]) {
        for held in self.contexts.iter_mut().flatten() {
            let before = held.listens.len();
            held.listens.retain(|(handle, _)| u16::try_from(*handle).map_or(true, |number| numbers.binary_search(&number).is_err()));
            if held.listens.len() != before {
                self.watch_changed = true;
            }
        }
    }

    /// Forgets the page's ReGIS state: the page context ended or the page
    /// shown was left, and with it the page's one stream.
    pub(super) fn regis_reset(&mut self) {
        self.regis.began_with_its_page = false;
        if self.regis.is_empty() && self.regis.failures.iter().all(Option::is_none) {
            return;
        }
        let numbers: Vec<u16> = self.regis.drawings.iter().map(|drawing| drawing.number).collect();
        self.regis_unlisten(&numbers);
        self.regis = Regis::new();
    }

    /// A context opens. The page context's opening begins the page's one
    /// ReGIS stream. What the channel context drew on a page it was shown
    /// is of the page before, which is being left, and is forgotten here,
    /// before the new page's script draws; what it drew before it was
    /// shown any page is on the page now opening, and stays.
    pub(super) fn regis_opened(&mut self, context: ContextId) {
        if context != ContextId::Page {
            return;
        }
        if self.context(ContextId::Channel).is_some_and(|held| held.shown.is_some()) {
            self.regis_reset();
        }
        self.regis.began_with_its_page = true;
    }

    /// Takes in what a step reports of the page's drawings before its
    /// events are given: the page shown was left (the stream ends with
    /// it), and a `once` cycle ended.
    pub fn regis_reports(&mut self, step: &Step) {
        // The channel context hears that a page was left after the page
        // context of the page now shown has opened (section 4.2), and
        // that opening began this state: the news is of the page before
        // and ends nothing here.
        let left = step.events.iter().any(|event| event.kind == Carried::PageHide);
        if left && !core::mem::take(&mut self.regis.began_with_its_page) {
            self.regis_reset();
        }
        self.regis.committed = false;
        for handle in &step.cycle_ended {
            if let Some(drawing) = u16::try_from(*handle).ok().and_then(|number| self.regis.get_mut(number)) {
                drawing.cycling = false;
            }
        }
    }

    /// Whether `context` may listen, or stop listening, for events of
    /// `kind` on the thing `handle`, a drawing's number (operation
    /// `LISTEN`; section 6.11: adding a `painted` listener watches the
    /// drawing, at most [`MAX_WATCHED_PAINTINGS`]).
    pub(super) fn regis_listen(&self, context: ContextId, handle: i32, kind: EventKind, on: bool) -> Result<(), Reply> {
        let owned = u16::try_from(handle).ok().and_then(|number| self.regis.get(number)).is_some_and(|drawing| drawing.owner == context);
        if !owned {
            return Err(type_error("no such thing"));
        }
        if on && kind == EventKind::PAINTED && !self.listens_to(context, handle, kind) {
            let mut watched: Vec<i32> = self
                .contexts
                .iter()
                .flatten()
                .flat_map(|held| &held.listens)
                .filter(|(_, kind)| *kind == EventKind::PAINTED)
                .map(|(handle, _)| *handle)
                .collect();
            watched.sort_unstable();
            watched.dedup();
            if watched.len() >= MAX_WATCHED_PAINTINGS {
                return Err(range("MAX_WATCHED_PAINTINGS", "as many drawings' painting is watched as may be"));
            }
        }
        Ok(())
    }

    /// The step at which a context must be woken for ReGIS's sake: the
    /// next, while a failed commit waits to be told.
    pub(super) fn regis_wake(&self, context: ContextId) -> Option<u64> {
        let waiting = self.regis.failures.get(slot(context)).is_some_and(Option::is_some);
        waiting.then(|| self.tick.saturating_add(1))
    }

    /// The ReGIS entries of the budget report (section 3.7), added to `out`.
    pub(super) fn regis_budget(&self, context: ContextId, report: &mut super::budget::Report) {
        use super::budget;
        if self.regis_available(context).is_err() {
            return;
        }
        let regis = &self.regis;
        let count = |value: usize| u64::try_from(value).unwrap_or(u64::MAX);
        let watched = self.watched_paintings().len();
        // A figure with no bound of its own is reported with a null limit:
        // any drawing may hold animation state and cycle (the renderer
        // withdrew `MAX_ANIMATED_DRAWINGS` and `MAX_CYCLING_OBJECTS`).
        let entries: [(budget::Entry, usize, Option<usize>); 9] = [
            // Both contexts draw on the renderer's one bound (TODO-7754
            // step 6): the limit is what the other context leaves.
            (budget::DRAWINGS, regis.count(context), Some(MOST_DRAWINGS.saturating_sub(regis.drawings.len().saturating_sub(regis.count(context))))),
            (
                budget::CONTENTS_BYTES,
                regis.contents.get(slot(context)).copied().unwrap_or(0),
                Some(MAX_DRAWING_CONTENT_BYTES.saturating_sub(regis.all_contents().saturating_sub(regis.contents.get(slot(context)).copied().unwrap_or(0)))),
            ),
            (budget::STAGED_BYTES, regis.out.len(), Some(self.batch_limit)),
            (budget::ANIMATED, regis.drawings.iter().filter(|drawing| drawing.animated).count(), None),
            (budget::CYCLING, regis.drawings.iter().filter(|drawing| drawing.cycling).count(), None),
            (budget::WATCHED, watched, Some(MAX_WATCHED_PAINTINGS)),
            (
                budget::MACROGRAPH_BYTES,
                regis.macrographs_of(context).1,
                Some(MAX_MACROGRAPH_BYTES.saturating_sub(regis.all_macrograph_bytes().saturating_sub(regis.macrographs_of(context).1))),
            ),
            (budget::OUTPUT_MAP_LOCATIONS, regis.colours.iter().filter(|colour| colour.name.is_some()).count(), Some(DEFINABLE_LOCATIONS)),
            // The terminal does not say what a commit's rebuild costs
            // (the renderer's to-do); the limit is the renderer's.
            (budget::REBUILD_WORK, 0, Some(usize::try_from(regis::limits::MAX_REBUILD_WORK).unwrap_or(usize::MAX))),
        ];
        for (entry, used, limit) in entries {
            report.add(entry, count(used), limit.map(count));
        }
    }

    /// The language a context writes in.
    fn regis_language(&self, context: ContextId) -> String {
        self.context(context).map_or_else(String::new, |held| held.open.language.clone())
    }

    /// One ReGIS operation of `context` (section 10.2, 200 to 217).
    #[expect(clippy::too_many_lines, reason = "one arm for each operation of section 10.2's ReGIS rows, in the table's order")]
    pub(super) fn regis_operate(&mut self, context: ContextId, op: Op, ints: &Ints<'_>, payload: Payload<'_>) -> Result<Reply, Reply> {
        self.regis_available(context)?;
        let call = Op::ALL.iter().find(|(_, one)| *one == op).map_or("regis", |(name, _)| *name);
        let document = |payload: Payload<'_>| match payload {
            Payload::Text(bytes) => json::parse(call, bytes),
            _ => Err(Reply::Type(format!("{call}: takes a JSON document"))),
        };
        let root = Path::root(call);
        match op {
            Op::RG_OUTPUT_MAP_DEFINE => {
                let [] = ints.exactly()?;
                let value = document(payload)?;
                self.regis_output_map_define(context, &value, &root)
            }
            Op::RG_OUTPUT_MAP_SET => {
                let [location] = ints.exactly()?;
                let value = document(payload)?;
                let location = usize::try_from(location)
                    .ok()
                    .filter(|location| *location < REGIS_COLOURS)
                    .ok_or_else(|| range("REGIS_COLOURS", "an output-map location is 0 to 15 (VT section 2.4, table 2-3)"))?;
                let colour = contents::output_map_colour(&value, &root)?;
                self.regis_colour_set(context, location, colour)?;
                self.regis_colour_written(location);
                Ok(Reply::Undefined)
            }
            Op::RG_OUTPUT_MAP_GET => {
                let [location] = ints.exactly()?;
                let held = usize::try_from(location)
                    .ok()
                    .and_then(|location| self.regis.colours.get(location))
                    .ok_or_else(|| range("REGIS_COLOURS", "an output-map location is 0 to 15 (VT section 2.4, table 2-3)"))?;
                Ok(Reply::Text(held.animated.map_or_else(|| "null".to_owned(), |[h, l, s]| format!("{{\"h\":{h},\"l\":{l},\"s\":{s}}}"))))
            }
            Op::RG_DRAWING => {
                let [] = ints.exactly()?;
                let value = document(payload)?;
                self.regis_drawing_call(context, &value, &root)
            }
            Op::RG_SET => {
                let [] = ints.exactly()?;
                let value = document(payload)?;
                let mut fields = Fields::of(&value, &root)?;
                let (target, target_at) = fields.required("target")?;
                let numbers = self.regis.targets(context, target_of(target, &target_at)?, &target_at)?;
                let (attributes, attributes_at) = fields.required("attributes")?;
                fields.finish(&["target", "attributes"])?;
                let mut members = Fields::of(attributes, &attributes_at)?;
                let read = Attributes::read(&mut members, &self.regis, context)?;
                members.finish(ATTRIBUTES)?;
                for number in &numbers {
                    self.regis_apply(context, *number, &read, &attributes_at)?;
                }
                Ok(Reply::Int(i32::try_from(numbers.len()).unwrap_or(i32::MAX)))
            }
            Op::RG_DEFINE => {
                let [] = ints.exactly()?;
                let value = document(payload)?;
                let mut fields = Fields::of(&value, &root)?;
                let (id, id_at) = fields.required("id")?;
                let number = self.regis.resolve(context, id_of(id, &id_at)?, &id_at)?;
                let (contents, contents_at) = fields.required("contents")?;
                fields.finish(&["id", "contents"])?;
                let bytes = self.regis_encode(context, contents, &contents_at, Place::Drawing)?;
                self.regis_define_contents(context, number, &bytes)?;
                Ok(Reply::Undefined)
            }
            Op::RG_REMOVE => {
                let [] = ints.exactly()?;
                let value = document(payload)?;
                let numbers = self.regis.targets(context, target_of(&value, &root)?, &root)?;
                let mut removed = 0_usize;
                for number in numbers {
                    // One already gone with its parent is not removed twice.
                    if self.regis.get(number).is_some() {
                        removed = removed.saturating_add(self.regis_remove(number)?);
                    }
                }
                Ok(Reply::Int(i32::try_from(removed).unwrap_or(i32::MAX)))
            }
            Op::RG_REMOVE_ALL => {
                let [] = ints.exactly()?;
                no_payload(op, payload)?;
                self.regis_remove_all(context)?;
                Ok(Reply::Undefined)
            }
            Op::RG_ANIMATE => {
                let [] = ints.exactly()?;
                let value = document(payload)?;
                self.regis_animate_call(context, &value, &root)?;
                Ok(Reply::Undefined)
            }
            Op::RG_ANIMATION_START => {
                let [] = ints.exactly()?;
                let value = document(payload)?;
                self.regis_animation_start(context, &value, &root)
            }
            Op::RG_ANIMATE_COLOR => {
                let [location] = ints.exactly()?;
                let value = document(payload)?;
                self.regis_animate_colour_start(context, location, &value, &root)
            }
            Op::RG_ROTATED => {
                let [] = ints.exactly()?;
                let value = document(payload)?;
                self.regis_rotated(context, &value, &root)
            }
            Op::RG_MACROGRAPH => {
                let [] = ints.exactly()?;
                let value = document(payload)?;
                self.regis_macrograph(context, &value, &root)
            }
            Op::RG_MEASURE => {
                let [] = ints.exactly()?;
                let value = document(payload)?;
                let mut fields = Fields::of(&value, &root)?;
                let (string, string_at) = fields.required("text")?;
                let string = json::text(string, &string_at)?;
                let options = match fields.optional("options") {
                    Some((options, at)) => TextOptions::read(options, &at)?,
                    None => TextOptions::default(),
                };
                fields.finish(&["text", "options"])?;
                let (width, height) = text::measure(string, &options, &self.regis_language(context))?;
                let maximum = i64::from(MAX_COORDINATE);
                if width > maximum || height > maximum {
                    return Err(range("MAX_COORDINATE", "the text is longer than a drawing's coordinates reach"));
                }
                let packed = height.saturating_mul(1 << u16::BITS).saturating_add(width);
                Ok(Reply::Int(i32::try_from(packed).unwrap_or(i32::MAX)))
            }
            Op::RG_BOUNDS => {
                let [] = ints.exactly()?;
                let id = text_of(op, payload)?;
                let number = self.regis.resolve(context, id, &root)?;
                Ok(Reply::Text(self.regis.bounds(number).map_or_else(
                    || "null".to_owned(),
                    |rectangle| format!("{{\"x\":{},\"y\":{},\"width\":{},\"height\":{}}}", rectangle.x, rectangle.y, rectangle.width, rectangle.height),
                )))
            }
            Op::RG_SCREEN => {
                let [] = ints.exactly()?;
                let value = document(payload)?;
                self.regis_screen(context, &value, &root)?;
                Ok(Reply::Undefined)
            }
            Op::RG_CLEAR_MACROGRAPH => {
                let [] = ints.exactly()?;
                let id = if payload == Payload::None { None } else { Some(text_of(op, payload)?) };
                self.regis_clear_macrograph(context, id)?;
                Ok(Reply::Undefined)
            }
            Op::RG_HITS => {
                let [] = ints.exactly()?;
                let value = document(payload)?;
                let mut fields = Fields::of(&value, &root)?;
                let (id, id_at) = fields.required("id")?;
                let number = self.regis.resolve(context, id_of(id, &id_at)?, &id_at)?;
                let (target, target_at) = fields.required("target")?;
                let candidates = self.regis.targets(context, target_of(target, &target_at)?, &target_at)?;
                fields.finish(&["id", "target"])?;
                let regis = &self.regis;
                let mut hits: Vec<u16> = match regis.bounds(number) {
                    Some(own) => candidates
                        .into_iter()
                        .filter(|candidate| *candidate != number && regis.bounds(*candidate).is_some_and(|other| intersect(&own, &other)))
                        .collect(),
                    None => Vec::new(),
                };
                // Topmost first: the last drawn (section 6.4's order).
                hits.sort_by_key(|hit| core::cmp::Reverse(regis.stacking(*hit)));
                hits.truncate(MAX_POINTER_OBJECTS);
                let ids: Vec<String> = hits.iter().filter_map(|hit| regis.get(*hit)).map(|drawing| json::quote(&drawing.id)).collect();
                Ok(Reply::Text(format!("[{}]", ids.join(","))))
            }
            Op::RG_OVERLAPS => {
                let [] = ints.exactly()?;
                let value = document(payload)?;
                let mut fields = Fields::of(&value, &root)?;
                let (a, a_at) = fields.required("a")?;
                let a = self.regis.resolve(context, id_of(a, &a_at)?, &a_at)?;
                let (b, b_at) = fields.required("b")?;
                let b = self.regis.resolve(context, id_of(b, &b_at)?, &b_at)?;
                fields.finish(&["a", "b"])?;
                let overlaps = match (self.regis.bounds(a), self.regis.bounds(b)) {
                    (Some(a), Some(b)) => intersect(&a, &b),
                    _ => false,
                };
                Ok(Reply::Int(i32::from(overlaps)))
            }
            _ => Err(type_error("not a ReGIS operation")),
        }
    }

    /// Encodes `value` (`RegisContents`, or on the base
    /// `RegisScreenContents`) and reads it back whole (section 6.12).
    fn regis_encode(&self, context: ContextId, value: &Value, path: &Path, place: Place) -> Result<Vec<u8>, Reply> {
        let pieces = self.regis_pieces(context, value, path, place)?;
        check::contents(&pieces, place, &Bodies { macrographs: &self.regis.macrographs, context })?;
        Ok(contents::joined(&pieces))
    }

    /// Encodes `value` into its pieces.
    fn regis_pieces(&self, context: ContextId, value: &Value, path: &Path, place: Place) -> Result<Vec<Piece>, Reply> {
        let language = self.regis_language(context);
        let regis = &self.regis;
        let letter = |id: &str| regis.macrograph_letter(context, id);
        contents::encode(value, path, &Setting { place, letter: &letter, language: &language })
    }

    /// `drawing(id, drawing)` (operation 202): makes the drawing with its
    /// attributes and contents.
    fn regis_drawing_call(&mut self, context: ContextId, value: &Value, root: &Path) -> Result<Reply, Reply> {
        let mut fields = Fields::of(value, root)?;
        let (id, id_at) = fields.required("id")?;
        let id = id_of(id, &id_at)?;
        if self.regis.find(context, id).is_some() {
            return Err(id_at.type_error(&format!(
                "{} names a drawing already: a second drawing takes another id, and define changes its contents (section 6.4)",
                json::quote(id)
            )));
        }
        let mut read = Attributes::default();
        let mut contents_bytes = None;
        if let Some((drawing, drawing_at)) = fields.optional("drawing") {
            let mut members = Fields::of(drawing, &drawing_at)?;
            read = Attributes::read(&mut members, &self.regis, context)?;
            if let Some((contents, contents_at)) = members.optional("contents") {
                contents_bytes = Some((self.regis_encode(context, contents, &contents_at, Place::Drawing)?, contents_at));
            }
            members.finish(DRAWING_MEMBERS)?;
        }
        fields.finish(&["id", "drawing"])?;
        // The channel context's drawings are in the overlay layer, and a
        // page's in layer 1, unless the drawing says (section 3.1; section
        // 6.4, `layer`).
        let default = if context == ContextId::Channel { OVERLAY_LAYER } else { DEFAULT_LAYER };
        let layer = read.layer.unwrap_or_else(|| u8::try_from(default).unwrap_or(0));
        // A label or frame list the records have no room for refuses the
        // call before the drawing is made (section 3.8).
        let label_bytes = read.label.as_deref().map_or(0, |label| label.chars().count());
        self.regis.records_fit(0, renderer_record_bytes(label_bytes, read.frames.as_ref().map_or(0, Vec::len)))?;
        let new = NewDrawing {
            parent: read.parent.unwrap_or(0),
            source: read.source.unwrap_or(0),
            layer,
            x: read.x.unwrap_or(0),
            y: read.y.unwrap_or(0),
            depth: read.order.unwrap_or(0),
            rate: read.paint_rate.flatten(),
            visible: read.shown.unwrap_or(true),
            detectable: read.detectable.unwrap_or(false),
            wheel: read.wheel.unwrap_or(false),
        };
        if let Some((bytes, _)) = &contents_bytes {
            // A refused call changes nothing (section 3.8): contents that do
            // not fit are refused before the drawing is made, so that none is
            // left behind without them. What making it and defining it will
            // ask room for, together.
            self.regis.contents_fit(0, bytes.len())?;
            let staged = drawing_attributes(&new).len().saturating_add(SET_WRAPPER_BYTES).saturating_add(bytes.len()).saturating_add(DEFINE_WRAPPER_BYTES);
            let needs = self.regis_needs(staged, self.regis.new_drawing_holds(context, id.len(), self.regis.ui.painting));
            self.room(needs.held, needs.output)?;
        }
        let number = self.regis_drawing(context, new, id)?;
        // What making it did not give: the looks, the clip, frames, label
        // and class.
        let rest = Attributes {
            hover: read.hover,
            pressed: read.pressed,
            alternative: read.alternative,
            clip: read.clip,
            frames: read.frames,
            label: read.label,
            class: read.class,
            ..Attributes::default()
        };
        self.regis_apply(context, number, &rest, root)?;
        if let Some((bytes, _)) = contents_bytes {
            self.regis_define_contents(context, number, &bytes)?;
        }
        // The prelude's own: the number is the handle its events name
        // (section 10.3); the script never sees it (section 3.9).
        Ok(Reply::Int(i32::from(number)))
    }

    /// Takes the attributes `read` for drawing `number`.
    fn regis_apply(&mut self, context: ContextId, number: u16, read: &Attributes, path: &Path) -> Result<(), Reply> {
        let numbers = [
            (Property::X, read.x.map(i32::from)),
            (Property::Y, read.y.map(i32::from)),
            (Property::DEPTH, read.order.map(i32::from)),
            (Property::VISIBLE, read.shown.map(i32::from)),
            (Property::DETECTABLE, read.detectable.map(i32::from)),
            (Property::LAYER, read.layer.map(i32::from)),
            (Property::PARENT, read.parent.map(i32::from)),
            (Property::SOURCE, read.source.map(i32::from)),
            (Property::HOVER, read.hover.map(i32::from)),
            (Property::PRESSED, read.pressed.map(i32::from)),
            (Property::ALTERNATIVE, read.alternative.map(i32::from)),
            (Property::PAINT_RATE, read.paint_rate.map(|rate| rate.map_or(PAINT_RATE_UNSET, i32::from))),
            (Property::WHEEL, read.wheel.map(i32::from)),
        ];
        for (property, value) in numbers {
            if let Some(value) = value {
                self.regis_set(context, number, property, value).map_err(|reply| at_path(path, reply))?;
            }
        }
        if let Some(clip) = read.clip
            && self.regis.get(number).is_some_and(|drawing| drawing.clip != clip)
        {
            self.regis_clip(number, clip)?;
        }
        if let Some(frames) = &read.frames
            && self.regis.get(number).is_some_and(|drawing| drawing.frames.as_deref().unwrap_or(&[]) != frames.as_slice())
        {
            self.regis_frames(number, frames.clone())?;
        }
        if let Some(label) = &read.label
            && self.regis.get(number).is_some_and(|drawing| drawing.label.as_deref().unwrap_or("") != label)
        {
            self.regis_label(number, label)?;
        }
        if let Some(class) = &read.class {
            self.regis_room(0, Holds { table: allocation(class.len()), until_commit: 0 })?;
            self.regis.change_held(number, |drawing| drawing.class = class.as_str().into());
        }
        Ok(())
    }

    /// Sets or lifts the clip rectangle of drawing `number` (`clip`).
    fn regis_clip(&mut self, number: u16, clip: Option<[i16; 4]>) -> Result<(), Reply> {
        let mut text = Vec::new();
        match clip {
            Some([x, y, width, height]) => put(&mut text, format_args!("C(X{x},Y{y},W{width},H{height})")),
            None => text.extend_from_slice(b"C0"),
        }
        self.regis_room(text.len().saturating_add(SET_WRAPPER_BYTES), Holds::NONE)?;
        if let Some(drawing) = self.regis.get_mut(number) {
            drawing.clip = clip;
        }
        self.regis.stage_set(number, &text);
        Ok(())
    }

    /// Sets the frame list of drawing `number`, or with none lifts it
    /// (`frames`).
    fn regis_frames(&mut self, number: u16, frames: Vec<u16>) -> Result<(), Reply> {
        let mut text = Vec::new();
        if frames.is_empty() {
            text.extend_from_slice(b"F0");
        } else {
            text.extend_from_slice(b"F(");
            for (index, frame) in frames.iter().enumerate() {
                put(&mut text, format_args!("{}{frame}", if index > 0 { "," } else { "" }));
            }
            text.push(b')');
        }
        let label_bytes = self.regis.get(number).and_then(|drawing| drawing.label.as_deref()).map_or(0, |label| label.chars().count());
        self.regis.records_fit(number, renderer_record_bytes(label_bytes, frames.len()))?;
        let holds = Holds { table: allocation(size_of_val(frames.as_slice())), until_commit: HELD_FOR_EXTRAS };
        self.regis_room(text.len().saturating_add(SET_WRAPPER_BYTES), holds)?;
        self.regis.change_held(number, |drawing| drawing.frames = (!frames.is_empty()).then(|| frames.into_boxed_slice()));
        self.regis.stage_set(number, &text);
        Ok(())
    }

    /// Sets what a screen reader speaks for drawing `number` (`label`).
    fn regis_label(&mut self, number: u16, label: &str) -> Result<(), Reply> {
        // Plain text as a v1 quoted string keeps it: ISO 8859-1's
        // printable characters (`regis-v2.md`, "Attributes").
        let mut text = Vec::from(*b"U'");
        let mut length = 0_usize;
        for character in label.chars() {
            let byte = u8::try_from(u32::from(character)).ok().filter(|byte| matches!(byte, 0x20..=0x7E | 0xA0..=0xFF));
            let byte = byte.ok_or_else(|| type_error("a label holds only ISO 8859-1's printable characters (regis-v2.md, \"Attributes\")"))?;
            length = length.saturating_add(1);
            if length > MAX_LABEL_BYTES {
                return Err(range("MAX_LABEL_BYTES", &format!("a label is at most {MAX_LABEL_BYTES} bytes")));
            }
            // A quote is doubled inside a quoted string (VT section 1.3.2.3).
            if byte == b'\'' {
                text.push(byte);
            }
            text.push(byte);
        }
        text.push(b'\'');
        let frames = self.regis.get(number).and_then(|drawing| drawing.frames.as_deref()).map_or(0, <[u16]>::len);
        self.regis.records_fit(number, renderer_record_bytes(length, frames))?;
        let holds = Holds { table: allocation(label.len()), until_commit: HELD_FOR_EXTRAS };
        self.regis_room(text.len().saturating_add(SET_WRAPPER_BYTES), holds)?;
        self.regis.change_held(number, |drawing| drawing.label = (!label.is_empty()).then(|| label.into()));
        self.regis.stage_set(number, &text);
        Ok(())
    }

    /// Gives drawing `number` of `context` the contents `contents`, the
    /// encoder's checked text (`define`); stages nothing when they are
    /// the contents last sent (section 6.4; TODO-7734 step 5).
    pub(super) fn regis_define_contents(&mut self, context: ContextId, number: u16, contents: &[u8]) -> Result<(), Reply> {
        let Some(drawing) = self.regis.get(number) else { return Err(type_error("not a drawing")) };
        let before = drawing.contents;
        if before == contents.len() && self.regis.sent(drawing) == contents {
            return Ok(());
        }
        let held = self.regis.contents.get(slot(context)).copied().unwrap_or(0);
        let after = held.saturating_sub(before).saturating_add(contents.len());
        self.regis.contents_fit(before, contents.len())?;
        self.regis_room(contents.len().saturating_add(DEFINE_WRAPPER_BYTES), Holds::NONE)?;
        let mut begin = Vec::new();
        put(&mut begin, format_args!("D(B{number})"));
        self.regis.stage(&begin);
        let start = self.regis.out.len();
        self.regis.stage(contents);
        let staged = start..self.regis.out.len();
        self.regis.stage(b"D(E)");
        if let Some(drawing) = self.regis.get_mut(number) {
            drawing.contents = contents.len();
            drawing.staged = Some(staged);
        }
        if let Some(held) = self.regis.contents.get_mut(slot(context)) {
            *held = after;
        }
        Ok(())
    }

    /// Deletes drawing `number` and every drawing below it (`remove`), and
    /// says how many went.
    fn regis_remove(&mut self, number: u16) -> Result<usize, Reply> {
        let mut text = Vec::new();
        put(&mut text, format_args!("D(K{number})"));
        self.regis_room(text.len(), Holds::NONE)?;
        let removed = self.regis.with_descendants(number);
        self.regis.stage(&text);
        self.regis_removed(&removed);
        Ok(removed.len())
    }

    /// `removeAll()` (operation 209): every drawing of `context` that is
    /// not a component's.
    fn regis_remove_all(&mut self, context: ContextId) -> Result<(), Reply> {
        let regis = &self.regis;
        let own: Vec<u16> = regis.drawings.iter().filter(|drawing| drawing.owner == context && !drawing.component).map(|drawing| drawing.number).collect();
        if own.is_empty() {
            return Ok(());
        }
        // `D(Z)` deletes every numbered drawing: it is written when the
        // other context and the page's components have none, and otherwise
        // each of this context's top-level drawings is deleted, with its
        // children.
        let mut text = Vec::new();
        if own.len() == regis.drawings.len() {
            text.extend_from_slice(b"D(Z)");
        } else {
            for drawing in regis.drawings.iter().filter(|drawing| drawing.owner == context && drawing.parent == 0 && !drawing.component) {
                put(&mut text, format_args!("D(K{})", drawing.number));
            }
        }
        self.regis_room(text.len(), Holds::NONE)?;
        self.regis.stage(&text);
        self.regis_removed(&own);
        Ok(())
    }

    /// A scope of `context` ends: the drawings made in it go, each with
    /// its children, as `remove` takes them (section 3.3: "`scope.end()`
    /// removes them all"; section 6.4, `remove`).
    pub(super) fn regis_scope_end(&mut self, context: ContextId, scope: i32) -> Result<(), Reply> {
        let made: Vec<u16> = self
            .regis
            .drawings
            .iter()
            .filter(|drawing| drawing.owner == context && !drawing.component && drawing.scope == scope)
            .map(|drawing| drawing.number)
            .collect();
        for number in made {
            // One already gone with its parent is not removed twice.
            if self.regis.get(number).is_some() {
                self.regis_remove(number)?;
            }
        }
        Ok(())
    }

    /// Forgets the drawings `removed` (in order) and what the contexts
    /// listen for on them.
    fn regis_removed(&mut self, removed: &[u16]) {
        self.regis.forget(removed);
        self.regis_unlisten(removed);
    }

    /// `macrograph(id, contents)` (operation 211; section 6.8): `@:x … @;`,
    /// written among the step's operations and outside every drawing's
    /// definition, where the renderer takes it at once; drawings use it as
    /// it stood at the step's commit (`regis-v2.md`, "Rules for contents",
    /// rule 4). Gives the letter.
    fn regis_macrograph(&mut self, context: ContextId, value: &Value, root: &Path) -> Result<Reply, Reply> {
        let mut fields = Fields::of(value, root)?;
        let (id, id_at) = fields.required("id")?;
        let id = id_of(id, &id_at)?;
        let (contents, contents_at) = fields.required("contents")?;
        fields.finish(&["id", "contents"])?;
        let pieces = self.regis_pieces(context, contents, &contents_at, Place::Macrograph)?;
        check::body(&pieces).map_err(|reply| at_path(&contents_at, reply))?;
        let body = contents::joined(&pieces);
        let regis = &self.regis;
        // Both contexts share the renderer's 26 macrographs and their bytes
        // (TODO-7754 step 6).
        let held_bytes = regis.all_macrograph_bytes();
        let existing = regis.macrographs.iter().position(|held| held.as_ref().is_some_and(|held| held.owner == context && &*held.id == id));
        let index = if let Some(index) = existing {
            index
        } else {
            regis
                .macrographs
                .iter()
                .position(Option::is_none)
                .ok_or_else(|| range("MACROGRAPHS", "every macrograph letter is defined (VT section 9.1: A to Z)"))?
        };
        let before = existing.and_then(|index| regis.macrographs.get(index)).and_then(Option::as_ref).map_or(0, |held| held.body);
        if held_bytes.saturating_sub(before).saturating_add(body.len()) > MAX_MACROGRAPH_BYTES {
            return Err(range("MAX_MACROGRAPH_BYTES", "the macrographs hold as many bytes as they may (VT section 9.1)"));
        }
        let letter = letter_of(index);
        check::calls_itself(&pieces, letter).map_err(|reply| at_path(&contents_at, reply))?;
        // A drawing written to call this macrograph is read again with the
        // new body where it calls it: the receiver replays it so.
        let new = Macrograph { owner: context, id: id.into(), pieces, body: body.len() };
        if existing.is_some() {
            let mut trial: [Option<Macrograph>; MACROGRAPHS] = regis.macrographs.clone();
            if let Some(slot) = trial.get_mut(index) {
                *slot = Some(new.clone());
            }
            let calls = [b'@', letter];
            let lower = [b'@', letter.to_ascii_lowercase()];
            for drawing in regis.drawings.iter().filter(|drawing| drawing.owner == context) {
                let sent = regis.sent(drawing);
                let calls_it = sent.windows(calls.len()).any(|window| window == calls || window == lower);
                if calls_it {
                    let piece = Piece { kind: contents::Kind::Typed, bytes: sent.to_vec() };
                    if let Err(reply) = check::contents(&[piece], Place::Drawing, &Bodies { macrographs: &trial, context }) {
                        let detail = match reply {
                            Reply::Type(text) | Reply::Range(text) => text,
                            _ => String::new(),
                        };
                        return Err(contents_at.type_error(&format!(
                            "drawing {} calls this macrograph, and with this body its contents would not stand: {detail}",
                            json::quote(&drawing.id)
                        )));
                    }
                }
            }
        }
        self.regis_room(body.len().saturating_add(MACROGRAPH_WRAPPER_BYTES), Holds::NONE)?;
        self.room(body.len().saturating_add(id.len()), 0)?;
        let mut text = vec![b'@', b':', letter];
        text.extend_from_slice(&body);
        text.extend_from_slice(b"@;");
        self.regis.stage_base(&text);
        if let Some(slot) = self.regis.macrographs.get_mut(index) {
            *slot = Some(new);
        }
        Ok(Reply::Int(i32::from(letter)))
    }

    /// `clearMacrograph(id?)` (operation 215): one macrograph is defined
    /// empty, `@:x@;`; every one of the context's is cleared with `@.`
    /// when the context holds them all, else each so (VT section 9.4).
    fn regis_clear_macrograph(&mut self, context: ContextId, id: Option<&str>) -> Result<(), Reply> {
        let regis = &self.regis;
        let indices: Vec<usize> = match id {
            Some(id) => {
                let letter = regis
                    .macrograph_letter(context, id)
                    .ok_or_else(|| Reply::Type(format!("{} names no macrograph of this context (section 6.8)", json::quote(id))))?;
                vec![usize::from(letter.saturating_sub(FIRST_MACROGRAPH_LETTER))]
            }
            None => regis
                .macrographs
                .iter()
                .enumerate()
                .filter(|(_, held)| held.as_ref().is_some_and(|held| held.owner == context))
                .map(|(index, _)| index)
                .collect(),
        };
        if indices.is_empty() {
            return Ok(());
        }
        let mut text = Vec::new();
        if id.is_none() && indices.len() == regis.macrographs.iter().flatten().count() {
            text.extend_from_slice(b"@.");
        } else {
            for index in &indices {
                text.extend_from_slice(&[b'@', b':', letter_of(*index), b'@', b';']);
            }
        }
        self.regis_room(text.len(), Holds::NONE)?;
        self.regis.stage_base(&text);
        for index in indices {
            if let Some(slot) = self.regis.macrographs.get_mut(index) {
                *slot = None;
            }
        }
        Ok(())
    }

    /// `screen(commands)` (operation 214): the base's stream (section 6.2).
    fn regis_screen(&mut self, context: ContextId, value: &Value, root: &Path) -> Result<(), Reply> {
        // The base is the page's one bitmap; the channel context draws in
        // the overlay layer and leaves the page's base alone.
        if context != ContextId::Page {
            return Err(type_error("only the page context draws on the base (section 6.2)"));
        }
        let bytes = self.regis_encode(context, value, root, Place::Base)?;
        self.regis_room(bytes.len(), Holds::NONE)?;
        self.regis.stage_base(&bytes);
        Ok(())
    }

    /// `outputMap.define(name, colour)` (operation 200; section 6.3):
    /// allocates a location from 8 to 14 and sets it.
    fn regis_output_map_define(&mut self, context: ContextId, value: &Value, root: &Path) -> Result<Reply, Reply> {
        let mut fields = Fields::of(value, root)?;
        let (name, name_at) = fields.required("name")?;
        let name = json::text(name, &name_at)?;
        let (colour, colour_at) = fields.required("color")?;
        let colour = contents::output_map_colour(colour, &colour_at)?;
        fields.finish(&["name", "color"])?;
        if name.len() > MAX_COLOUR_NAME_BYTES {
            return Err(name_at.range("MAX_COLOUR_NAME_BYTES", &format!("a colour's name is at most {MAX_COLOUR_NAME_BYTES} bytes")));
        }
        if has_control(name) {
            return Err(name_at.type_error("a colour's name holds no control character"));
        }
        let definable = FIRST_DEFINABLE_LOCATION..FIRST_DEFINABLE_LOCATION.saturating_add(DEFINABLE_LOCATIONS);
        // A name defined before names the same location again.
        let named = self.regis.colours.iter().position(|entry| entry.name.as_deref() == Some(name));
        let location = named
            .or_else(|| {
                self.regis.colours.iter().enumerate().filter(|(index, entry)| definable.contains(index) && entry.name.is_none()).map(|(index, _)| index).next()
            })
            .ok_or_else(|| range("DEFINABLE_LOCATIONS", "every location from 8 to 14 is defined; set changes any location (section 6.3)"))?;
        if named.is_none() {
            self.room(cost(name), 0)?;
        }
        self.regis_colour_set(context, location, colour)?;
        self.regis_colour_written(location);
        if let Some(held) = self.regis.colours.get_mut(location) {
            held.name = Some(name.to_owned());
        }
        Ok(Reply::Int(i32::try_from(location).unwrap_or(0)))
    }

    /// The script set output-map location `location`: an animation of it
    /// ends (section 3.9, one writer a property).
    fn regis_colour_written(&mut self, location: usize) {
        if let Some(held) = self.regis.colours.get_mut(location) {
            held.animated = None;
        }
        if let Ok(location) = u8::try_from(location) {
            self.animation_written(&Subject::RegisLocation(location), &[Animated::Colour]);
        }
    }

    /// Sets an output-map location: written with the step's commit
    /// (section 6.3; not rate-limited, DEC-7724).
    fn regis_colour_set(&mut self, context: ContextId, location: usize, colour: String) -> Result<(), Reply> {
        // The output map is the page's: one for the whole screen
        // (`regis-v2.md`, "Rules for contents", rule 4). The channel
        // context draws only in the overlay layer and changes no colour
        // under the page's drawings.
        if context != ContextId::Page {
            return Err(type_error("only the page context sets the output map (section 6.3)"));
        }
        self.regis_room(colour.len().saturating_add(COLOUR_WRAPPER_BYTES), Holds::NONE)?;
        self.room(colour.len(), 0)?;
        if let Some(held) = self.regis.colours.get_mut(location) {
            held.pending = Some(colour);
        }
        Ok(())
    }

    /// Makes a drawing of `context` named `id` (a component's are named
    /// by the host), and gives its number.
    pub(super) fn regis_drawing(&mut self, context: ContextId, new: NewDrawing, id: &str) -> Result<u16, Reply> {
        let NewDrawing { parent, source, layer: in_layer, x, y, depth, rate, visible, detectable, wheel } = new;
        let regis = &self.regis;
        for reference in [parent, source] {
            if reference != 0 && regis.get(reference).is_none_or(|drawing| drawing.owner != context) {
                return Err(type_error("a drawing named is not one of this context's"));
            }
        }
        if i32::from(in_layer) >= LAYERS {
            return Err(range("LAYERS", "a layer is 0 to 3"));
        }
        if context == ContextId::Channel && parent == 0 && i32::from(in_layer) != OVERLAY_LAYER {
            return Err(type_error("the channel context draws only in the overlay layer, 3"));
        }
        if regis.drawings.len() >= MOST_DRAWINGS {
            return Err(range("MOST_DRAWINGS", &format!("a page's two contexts hold at most {MOST_DRAWINGS} drawings together")));
        }
        regis.records_fit(0, renderer_record_bytes(0, 0))?;
        if parent != 0 && regis.chain(parent).is_none_or(|length| length >= MAX_DRAWING_DEPTH) {
            return Err(range("MAX_DRAWING_DEPTH", &format!("a chain of parents is at most {MAX_DRAWING_DEPTH} drawings")));
        }
        if wheel && regis.drawings.iter().filter(|drawing| drawing.wheel).count() >= MAX_WHEEL_THINGS {
            return Err(range("MAX_WHEEL_THINGS", "as many drawings take the wheel as may"));
        }
        let text = drawing_attributes(&new);
        let component = self.regis.ui.painting;
        // A component's drawing is named by its number after a full stop,
        // which no script's id can be; its number is not given yet, so the
        // longest is counted.
        let id_bytes = if component { CLASS_MARK.len_utf8().saturating_add(LAST_DRAWING_NUMBER.to_string().len()) } else { id.len() };
        let holds = self.regis.new_drawing_holds(context, id_bytes, component);
        self.regis_room(text.len().saturating_add(SET_WRAPPER_BYTES), holds)?;
        let Some(number) = self.regis.allocate(context) else { return Err(Reply::Error("no drawing number is free".to_owned())) };
        let scope = self.context(context).and_then(|held| held.scope_stack.last().copied()).unwrap_or(0);
        let drawing = Drawing {
            number,
            owner: context,
            id: if component { Arc::from(format!("{CLASS_MARK}{number}")) } else { Arc::from(id) },
            class: "".into(),
            parent,
            source,
            hover: 0,
            pressed: 0,
            alternative: 0,
            x,
            y,
            depth,
            layer: in_layer,
            paint_rate: rate,
            visible,
            detectable,
            wheel,
            animated: false,
            cycling: false,
            frame: 0,
            look: 0,
            moved: None,
            clip: None,
            contents: 0,
            staged: None,
            label: None,
            frames: None,
            component,
            scope,
        };
        let regis = &mut self.regis;
        if !component && let Some(ids) = regis.ids.get_mut(slot(context)) {
            ids.insert(Arc::clone(&drawing.id), number);
        }
        // The table doubles when full, as its room was asked for.
        if regis.drawings.len() >= regis.drawings.capacity() {
            regis.drawings.reserve_exact(regis.drawings.capacity().max(MIN_DRAWING_PLACES));
        }
        let at = regis.drawings.binary_search_by_key(&number, |drawing| drawing.number).unwrap_or_else(|at| at);
        regis.heap = regis.heap.saturating_add(drawing.heap_bytes());
        regis.records = regis.records.saturating_add(drawing.record_bytes());
        regis.drawings.insert(at, drawing);
        regis.stage_set(number, &text);
        regis.lists_changed |= wheel;
        Ok(number)
    }

    /// Changes one attribute of drawing `number`; a reference is a drawing
    /// number of the same context, or 0 for none.
    #[expect(clippy::too_many_lines, reason = "one arm for each attribute of section 6.4's table, in its order")]
    pub(super) fn regis_set(&mut self, context: ContextId, number: u16, property: Property, value: i32) -> Result<(), Reply> {
        let Some(now) = self.regis.get(number).cloned() else { return Err(type_error("not a drawing")) };
        // The attribute's text, and the change to the record. A value the
        // drawing already has stages nothing.
        let mut text = Vec::new();
        let mut change: Box<dyn FnOnce(&mut Drawing)> = Box::new(|_| {});
        let regis = &self.regis;
        let reference = |value: i32| -> Result<u16, Reply> {
            let named = u16::try_from(value).map_err(|_| type_error("not a drawing"))?;
            if named != 0 && regis.get(named).is_none_or(|drawing| drawing.owner != context) {
                return Err(type_error("the drawing named is not one of this context's"));
            }
            Ok(named)
        };
        let attribute =
            |value: i32| i16::try_from(value).map_err(|_| Reply::Range(format!("MAX_COORDINATE: {MIN_COORDINATE} to {MAX_COORDINATE}, not {value}")));
        let flag = |value: i32| match value {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(type_error("a flag is 0 or 1")),
        };
        match property {
            Property::X | Property::Y | Property::DEPTH => {
                let (letter, held) = match property {
                    Property::X => ('X', now.x),
                    Property::Y => ('Y', now.y),
                    _ => ('L', now.depth),
                };
                let value = attribute(value)?;
                if value != held {
                    put(&mut text, format_args!("{letter}{value}"));
                    change = Box::new(move |drawing| match property {
                        Property::X => drawing.x = value,
                        Property::Y => drawing.y = value,
                        _ => drawing.depth = value,
                    });
                }
            }
            Property::VISIBLE | Property::DETECTABLE => {
                let on = flag(value)?;
                let (letter, held) = if property == Property::VISIBLE { ('V', now.visible) } else { ('I', now.detectable) };
                if on != held {
                    put(&mut text, format_args!("{letter}{}", u8::from(on)));
                    change = Box::new(move |drawing| if property == Property::VISIBLE { drawing.visible = on } else { drawing.detectable = on });
                }
            }
            Property::LAYER => {
                let in_layer = u8::try_from(value).ok().filter(|layer| i32::from(*layer) < LAYERS).ok_or_else(|| range("LAYERS", "a layer is 0 to 3"))?;
                if context == ContextId::Channel && now.parent == 0 && i32::from(in_layer) != OVERLAY_LAYER {
                    return Err(type_error("the channel context draws only in the overlay layer, 3"));
                }
                if in_layer != now.layer {
                    put(&mut text, format_args!("G{in_layer}"));
                    change = Box::new(move |drawing| drawing.layer = in_layer);
                }
            }
            Property::PARENT => {
                let parent = reference(value)?;
                if parent != 0 {
                    // A drawing is never its own ancestor (`regis-v2.md`,
                    // "References"). A chain made too long by what hangs
                    // below this drawing is the commit's to refuse.
                    if regis.is_at_or_above(number, parent) {
                        return Err(type_error("a drawing is not its own parent, nor the parent of a drawing above it"));
                    }
                    if regis.chain(parent).is_none_or(|length| length >= MAX_DRAWING_DEPTH) {
                        return Err(range("MAX_DRAWING_DEPTH", &format!("a chain of parents is at most {MAX_DRAWING_DEPTH} drawings")));
                    }
                } else if context == ContextId::Channel && i32::from(now.layer) != OVERLAY_LAYER {
                    return Err(type_error("the channel context draws only in the overlay layer, 3"));
                }
                if parent != now.parent {
                    put(&mut text, format_args!("P{parent}"));
                    change = Box::new(move |drawing| drawing.parent = parent);
                }
            }
            Property::SOURCE | Property::HOVER | Property::PRESSED | Property::ALTERNATIVE => {
                let named = reference(value)?;
                let (letter, held) = match property {
                    Property::SOURCE => ('R', now.source),
                    Property::HOVER => ('H', now.hover),
                    Property::PRESSED => ('A', now.pressed),
                    _ => ('N', now.alternative),
                };
                if named != held {
                    put(&mut text, format_args!("{letter}{named}"));
                    change = Box::new(move |drawing| match property {
                        Property::SOURCE => drawing.source = named,
                        Property::HOVER => drawing.hover = named,
                        Property::PRESSED => drawing.pressed = named,
                        _ => drawing.alternative = named,
                    });
                }
            }
            Property::PAINT_RATE => {
                let rate = if value == PAINT_RATE_UNSET {
                    None
                } else {
                    Some(
                        u16::try_from(value)
                            .ok()
                            .filter(|rate| i32::from(*rate) <= MAX_PAINT_RATE)
                            .ok_or_else(|| range("MAX_PAINT_RATE", "a paint rate is 0 to 32,767, or null"))?,
                    )
                };
                // No operation of the stream unsets a rate once given
                // (`regis-v2.md`, "Paint rate"; DEC-7031 item 2).
                if rate.is_none() && now.paint_rate.is_some() {
                    return Err(type_error("a paint rate once given cannot be unset: ReGIS v2 has no operation for it; 0 paints at once"));
                }
                if let Some(given) = rate
                    && rate != now.paint_rate
                {
                    put(&mut text, format_args!("T{given}"));
                    change = Box::new(move |drawing| drawing.paint_rate = rate);
                }
            }
            Property::WHEEL => {
                let on = flag(value)?;
                if on && !now.wheel && regis.drawings.iter().filter(|drawing| drawing.wheel).count() >= MAX_WHEEL_THINGS {
                    return Err(range("MAX_WHEEL_THINGS", "as many drawings take the wheel as may"));
                }
                // The host's own, never written to the stream; kept with
                // the step all the same, to be put back if its commit fails.
                self.regis_room(0, Holds::NONE)?;
                let regis = &mut self.regis;
                if let Some(drawing) = regis.get_mut(number) {
                    drawing.wheel = on;
                }
                regis.lists_changed = true;
                return Ok(());
            }
            Property::TRACK => return Err(type_error("a ReGIS drawing's bounds are the host's own (section 6.13): nothing is tracked")),
        }
        // A script's change of a property a host-run animation writes ends
        // that animation (section 3.9, one writer a property).
        let written: &[Animated] = match property {
            Property::X => &[Animated::X],
            Property::Y => &[Animated::Y],
            Property::VISIBLE => &[Animated::Shown],
            _ => &[],
        };
        self.animation_written(&Subject::RegisDrawing { id: Box::default(), number }, written);
        if text.is_empty() {
            return Ok(());
        }
        // The receiver forgets the animation state's part the change
        // touches when the `D(S)` is committed (ANIM-6: X or Y the whole
        // position, V the visibility), so what the running animations of
        // the drawing last sent of it is forgotten too, and the next tick
        // sends it again: an animation of Y alone moves the drawing back
        // after a script's change of X.
        let forgotten: &[Animated] = match property {
            Property::X | Property::Y => &[Animated::X, Animated::Y],
            Property::VISIBLE => &[Animated::Shown],
            _ => &[],
        };
        self.regis_room(text.len().saturating_add(SET_WRAPPER_BYTES), Holds::NONE)?;
        self.animations_forgotten(&Subject::RegisDrawing { id: Box::default(), number }, forgotten);
        if let Some(drawing) = self.regis.get_mut(number) {
            change(drawing);
            if matches!(property, Property::X | Property::Y) {
                drawing.moved = None;
            }
        }
        self.regis.stage_set(number, &text);
        Ok(())
    }

    /// One operation of the ANIMATE record (operation 210; section 6.10;
    /// AN ANIM-6): `NtAnimateOperation` or `RegisMove`.
    fn regis_animate_call(&mut self, context: ContextId, value: &Value, root: &Path) -> Result<(), Reply> {
        let mut fields = Fields::of(value, root)?;
        let (operation, operation_at) = fields.required("operation")?;
        let operation = json::one_of(operation, &operation_at, &["show", "hide", "order", "frame", "cycle", "stopCycle", "look", "reset", "move"])?;
        let (id, id_at) = fields.required("id")?;
        let number = self.regis.resolve(context, id_of(id, &id_at)?, &id_at)?;
        if operation == "reset" {
            fields.finish(&["operation", "id"])?;
            return self.regis_animation_reset(number);
        }
        let mut whole = |name: &str, low: i64, high: i64, bound: &str| -> Result<i64, Reply> {
            let (member, at) = fields.required(name)?;
            json::integer(member, &at, low, high, bound)
        };
        let frame_of = |value: i64| u16::try_from(value).map_err(|_| range("MAX_FRAME", &format!("a frame is 0 to {MAX_FRAME}")));
        let kind = match operation {
            "show" => OperationKind::Show,
            "hide" => OperationKind::Hide,
            "stopCycle" => OperationKind::StopCycle,
            "order" => {
                let layer = whole("layer", 0, i64::from(LAYERS).saturating_sub(1), "LAYERS")?;
                let order = whole("order", MIN_ORDER, MAX_ORDER, "NT_ORDER")?;
                OperationKind::Order { layer: u8::try_from(layer).unwrap_or(0), order: i8::try_from(order).unwrap_or(0) }
            }
            "frame" => OperationKind::Frame(frame_of(whole("frame", 0, i64::from(MAX_FRAME), "MAX_FRAME")?)?),
            "cycle" => {
                let first = frame_of(whole("first", 0, i64::from(MAX_FRAME), "MAX_FRAME")?)?;
                let last = frame_of(whole("last", 0, i64::from(MAX_FRAME), "MAX_FRAME")?)?;
                let period = u16::try_from(whole("periodTicks", 1, i64::from(MAX_CYCLE_PERIOD), "MAX_CYCLE_PERIOD")?).unwrap_or(1);
                let once = match fields.optional("once") {
                    Some((once, at)) => json::boolean(once, &at)?,
                    None => false,
                };
                if first > last {
                    return Err(root.type_error("a cycle's first frame is not after its last (AN ANIM-6 operation 18)"));
                }
                OperationKind::Cycle { first, last, period, once }
            }
            "look" => {
                let (look, at) = fields.required("look")?;
                let look = if *look == Value::Null {
                    0
                } else {
                    // ReGIS v2's looks: H hover, A pressed, N alternative
                    // (DEC-7748), numbered as the ANIMATE record's.
                    match json::one_of(look, &at, &["hover", "pressed", "alternative"])? {
                        "hover" => 1,
                        "pressed" => 2,
                        _ => 3,
                    }
                };
                OperationKind::Look(look)
            }
            _ => {
                let x = whole("x", i64::from(MIN_COORDINATE), i64::from(MAX_COORDINATE), "MAX_COORDINATE")?;
                let y = whole("y", i64::from(MIN_COORDINATE), i64::from(MAX_COORDINATE), "MAX_COORDINATE")?;
                OperationKind::Move { relative: false, x: i16::try_from(x).unwrap_or(0), y: i16::try_from(y).unwrap_or(0) }
            }
        };
        fields.finish(&["operation", "id", "layer", "order", "frame", "first", "last", "periodTicks", "once", "look", "x", "y"])?;
        self.regis_animate_kind(number, kind)?;
        // The script's own operation is a later writer of what it stands
        // in for: a host-run animation of it ends (section 3.9).
        let written: &[Animated] = match kind {
            OperationKind::Move { .. } => &[Animated::X, Animated::Y],
            OperationKind::Show | OperationKind::Hide => &[Animated::Shown],
            OperationKind::Frame(_) | OperationKind::Cycle { .. } | OperationKind::StopCycle => &[Animated::Frame],
            _ => &[],
        };
        self.animation_written(&Subject::RegisDrawing { id: Box::default(), number }, written);
        Ok(())
    }

    /// `reset` (ANIM-6): drawing `number` back to its own frame, look,
    /// place and visibility. The link carries no RESET from a script (it
    /// is the decoder's own when a thing is replaced), so the host sends
    /// the operations a reset amounts to; the drawing's order is its
    /// attributes' already, since no ANIMATE order of a drawing is held.
    fn regis_animation_reset(&mut self, number: u16) -> Result<(), Reply> {
        let Some(drawing) = self.regis.get(number) else { return Err(type_error("not a drawing")) };
        let mut kinds = vec![OperationKind::StopCycle, OperationKind::Frame(0), OperationKind::Look(0)];
        kinds.push(if drawing.visible { OperationKind::Show } else { OperationKind::Hide });
        if drawing.moved.is_some() {
            kinds.push(OperationKind::Move { relative: false, x: drawing.x, y: drawing.y });
        }
        // All of the reset's operations or none: the step's output and the
        // host's state hold them, as they hold one (DEC-8009 item 1).
        let bytes = kinds.len().saturating_mul(size_of::<Operation>());
        self.room(bytes, bytes)?;
        for kind in kinds {
            self.regis_animate_kind(number, kind)?;
        }
        if let Some(drawing) = self.regis.get_mut(number) {
            drawing.moved = None;
        }
        // The script's own reset is a later writer of everything a
        // host-run animation of the drawing runs (section 3.9).
        self.animation_written(&Subject::RegisDrawing { id: Box::default(), number }, &[Animated::X, Animated::Y, Animated::Shown, Animated::Frame]);
        Ok(())
    }

    /// An animation operation on drawing `number` by the ANIMATE record's
    /// codes, as the components ask for one.
    pub(super) fn regis_animate(&mut self, number: u16, operation: i32, operands: [i32; 4]) -> Result<(), Reply> {
        let [first, second, third, fourth] = operands;
        let frame_of = |value: i32| {
            u16::try_from(value).ok().filter(|frame| i32::from(*frame) <= MAX_FRAME).ok_or_else(|| range("MAX_FRAME", &format!("a frame is 0 to {MAX_FRAME}")))
        };
        let kind = match u8::try_from(operation).unwrap_or(0) {
            code::LOOK => OperationKind::Look(u8::try_from(first).ok().filter(|look| i32::from(*look) <= MAX_LOOK).ok_or_else(|| type_error("no such look"))?),
            code::FRAME => OperationKind::Frame(frame_of(first)?),
            code::CYCLE => OperationKind::Cycle {
                first: frame_of(first)?,
                last: frame_of(second)?,
                period: u16::try_from(third)
                    .ok()
                    .filter(|period| (1..=MAX_CYCLE_PERIOD).contains(&i32::from(*period)))
                    .ok_or_else(|| range("MAX_CYCLE_PERIOD", &format!("a cycle's period is 1 to {MAX_CYCLE_PERIOD} ticks")))?,
                once: fourth != 0,
            },
            code::STOP_CYCLE => OperationKind::StopCycle,
            _ => return Err(type_error("a drawing's animation operations are look, frame, cycle and stop_cycle")),
        };
        self.regis_animate_kind(number, kind)
    }

    /// Asks the receiver's animation state for `kind` on drawing `number`.
    fn regis_animate_kind(&mut self, number: u16, kind: OperationKind) -> Result<(), Reply> {
        let regis = &self.regis;
        if regis.get(number).is_none() {
            return Err(type_error("not a drawing"));
        }
        let operation = Operation { target: Target { kind: TargetKind::Object, number }, kind };
        if operation.check().is_err() {
            return Err(type_error("not an animation operation a drawing takes (AN ANIM-6)"));
        }
        self.room(size_of::<Operation>(), size_of::<Operation>())?;
        self.regis_begin_change();
        let regis = &mut self.regis;
        if let Some(drawing) = regis.get_mut(number) {
            drawing.animated = true;
            match kind {
                OperationKind::Move { relative: false, x, y } => drawing.moved = Some((x, y)),
                OperationKind::Move { relative: true, x, y } => {
                    let (from_x, from_y) = drawing.moved.unwrap_or((drawing.x, drawing.y));
                    drawing.moved = Some((from_x.saturating_add(x), from_y.saturating_add(y)));
                }
                OperationKind::Look(look) => drawing.look = look,
                OperationKind::Frame(frame) => {
                    drawing.frame = frame;
                    drawing.cycling = false;
                }
                OperationKind::Cycle { first, .. } => {
                    drawing.frame = first;
                    drawing.cycling = true;
                }
                OperationKind::StopCycle => drawing.cycling = false,
                _ => {}
            }
        }
        regis.animate.push(operation);
        Ok(())
    }

    /// Ends the step's ReGIS: writes each output-map location set, appends
    /// the commit (or, after base commands alone, [`END_WITHOUT_COMMIT`]),
    /// and feeds the whole to the host's terminal. A commit
    /// that would fail is not sent: the tables are put back, the base's
    /// commands and macrograph definitions alone are sent, and each
    /// context that held drawings is told at the next step. Done once a
    /// step; [`Self::regis_take`] does it if the container has not.
    pub fn regis_commit(&mut self) {
        if core::mem::replace(&mut self.regis.committed, true) {
            return;
        }
        let tick = self.tick;
        // A container stopped during the step commits nothing of it: the
        // last committed picture stays (section 3.1).
        if self.contexts.iter().flatten().all(|held| held.stopped.is_some()) && self.regis.snapshot.is_some() {
            self.regis.out.clear();
            self.regis.base.clear();
            self.regis.open_set = None;
            self.regis.pending = 0;
            if let Some(snapshot) = self.regis.snapshot.take() {
                self.regis_put_back(*snapshot, None, true);
            }
            self.regis.failures = [None, None];
            return;
        }
        let regis = &mut self.regis;
        let mut bytes = core::mem::take(&mut regis.out);
        // The output leaves now: what it staged is the terminal's at the
        // commit, or is put back with the tables if the commit fails.
        for drawing in &mut regis.drawings {
            drawing.staged = None;
        }
        let base = core::mem::take(&mut regis.base);
        regis.open_set = None;
        let batch = bytes.len() > base.len();
        // Inside the step's batch a colour is held with the commit and
        // discarded with it; with no batch open it takes effect at once
        // (`regis-v2.md`, "Rules for contents", rule 4).
        for (location, colour) in regis.colours.iter_mut().enumerate() {
            if let Some(written) = colour.pending.take() {
                put(&mut bytes, format_args!("S(M{location}{written})"));
            }
        }
        if batch {
            bytes.extend_from_slice(COMMIT);
        } else if !base.is_empty() {
            bytes.extend_from_slice(END_WITHOUT_COMMIT);
        }
        let mut failure = None;
        if !bytes.is_empty() {
            let receiver = regis.receiver.get_or_insert_with(|| Box::new(Receiver::new()));
            receiver.grant_to(tick);
            let events = receiver.feed(&bytes);
            failure = events.iter().find_map(|event| match event {
                RegisEvent::CommitFailed { error, drawing } => Some((error.code(), *drawing)),
                _ => None,
            });
            // A batch that neither committed nor failed is one the
            // terminal did not read to its commit: after a malformed
            // operation the renderer reads nothing until the next
            // semicolon (`regis-v2.md`, "D operations"). The terminal is
            // given the semicolon and the commit, which fails and drops
            // the batch.
            if batch && failure.is_none() && !events.iter().any(|event| matches!(event, RegisEvent::Committed(_))) {
                let events = receiver.feed(RESYNCHRONISE_AND_COMMIT);
                failure = events
                    .iter()
                    .find_map(|event| match event {
                        RegisEvent::CommitFailed { error, drawing } => Some((error.code(), *drawing)),
                        _ => None,
                    })
                    .or(Some((CommitError::Malformed.code(), 0)));
            }
        }
        regis.receiver_held = regis.receiver.as_ref().map_or(0, |receiver| receiver.held_bytes());
        regis.pending = 0;
        regis.epoch = regis.epoch.wrapping_add(1);
        let snapshot = regis.snapshot.take();
        match failure {
            None => {
                regis.ui.committed();
                regis.ready = (!bytes.is_empty()).then_some(bytes);
            }
            Some((error, drawing)) => {
                // The base's commands and the macrograph definitions were
                // taken by the terminal at once, as the receiver takes
                // them: they alone are sent, ended as a step's output with
                // no commit is.
                regis.ready = (!base.is_empty()).then(|| {
                    let mut base = base;
                    base.extend_from_slice(END_WITHOUT_COMMIT);
                    base
                });
                let (name, bound) = commit_error_name(error);
                let id = regis.get(drawing).map_or_else(String::new, |held| held.id.to_string());
                let message = format!(
                    "{bound}: the step's ReGIS commit would fail ({name}, code {error}) at drawing {}: its drawing changes were discarded (section 6.4, \"Commit\")",
                    json::quote(&id)
                );
                if let Some(snapshot) = snapshot {
                    self.regis_put_back(*snapshot, Some(&message), false);
                }
                self.log_line(LEVEL_WARN, None, &message);
            }
        }
    }

    /// Puts the tables back as `snapshot` kept them (the macrographs too
    /// when `macrographs`) and notes, for each context that held or made
    /// drawings, the failure's `message`.
    fn regis_put_back(&mut self, snapshot: Snapshot, message: Option<&str>, macrographs: bool) {
        let regis = &mut self.regis;
        let had = |drawings: &[Drawing], number: u16| drawings.binary_search_by_key(&number, |drawing| drawing.number).is_ok();
        let mut gone_from_all: Vec<u16> =
            regis.drawings.iter().filter(|drawing| !had(&snapshot.drawings, drawing.number)).map(|drawing| drawing.number).collect();
        gone_from_all.sort_unstable();
        if let Some(message) = message {
            for context in [ContextId::Channel, ContextId::Page] {
                let touched = regis.drawings.iter().chain(&snapshot.drawings).any(|drawing| drawing.owner == context);
                if let Some(failure) = regis.failures.get_mut(slot(context)) {
                    *failure = touched.then(|| Failure { message: message.to_owned() });
                }
            }
        }
        regis.drawings = snapshot.drawings;
        regis.index_again();
        // The numbers go on from where they were: one given out in the
        // step is not given out again at once.
        let _ = snapshot.next;
        regis.contents = snapshot.contents;
        regis.colours = snapshot.colours;
        if macrographs {
            regis.macrographs = snapshot.macrographs;
        }
        regis.animate.clear();
        regis.ui.put_back(snapshot.components);
        // The receiver has none of the step's animation operations or
        // colours: the host-run animations send theirs again.
        self.animations_unsent_regis();
        let regis = &mut self.regis;
        regis.lists_changed = true;
        // What was listened for on a drawing that is back is listened for
        // again; on one that is gone, no longer.
        self.regis_unlisten(&gone_from_all);
        for (context, handle, kind) in snapshot.listens {
            let exists = u16::try_from(handle).is_ok_and(|number| self.regis.get(number).is_some());
            if exists
                && let Some(held) = self.context_mut(context)
                && !held.listens.contains(&(handle, kind))
            {
                held.listens.push((handle, kind));
                self.watch_changed = true;
            }
        }
    }

    /// A failed commit `context` has not been told of: the `RangeError`'s
    /// text, which the prelude gives the context's `error` event (section
    /// 6.4, "Commit").
    pub fn regis_take_failure(&mut self, context: ContextId) -> Option<String> {
        self.regis.failures.get_mut(slot(context))?.take().map(|failure| failure.message)
    }

    /// Gives the step's ReGIS to its batch: the checked bytes, the
    /// animation operations, and the wheel list when it changed.
    pub(super) fn regis_take(&mut self, batch: &mut Batch) {
        self.regis_commit();
        let regis = &mut self.regis;
        regis.committed = false;
        batch.regis = regis.ready.take();
        if !regis.animate.is_empty() {
            batch.animate = Some(core::mem::take(&mut regis.animate));
        }
        if core::mem::take(&mut regis.lists_changed) {
            let wheel = regis.wheel_list();
            if wheel != regis.wheel_told {
                regis.wheel_told.clone_from(&wheel);
                batch.watch.get_or_insert_with(Watch::default).wheel = Some(wheel);
            }
        }
    }
}

/// A reply about a value, given its path.
fn at_path(path: &Path, reply: Reply) -> Reply {
    match reply {
        Reply::Range(text) => match text.split_once(": ") {
            Some((bound, detail)) => path.range(bound, detail),
            None => path.range(&text, ""),
        },
        Reply::Type(text) => path.type_error(&text),
        other => other,
    }
}

/// What strict JSON `RegisContents` writes as ReGIS text, on its own:
/// with no macrograph defined and in Latin English, read back by the
/// renderer's reader as a call would. For the fuzz target of
/// script-api.md section 11.4 that gives the encoder arbitrary documents.
///
/// # Errors
/// The `TypeError` or `RangeError` that refuses the document whole.
pub fn contents_text(document: &[u8], base: bool) -> Result<Vec<u8>, Reply> {
    let value = json::parse("regis", document)?;
    let path = Path::root("regis");
    let place = if base { Place::Base } else { Place::Drawing };
    let pieces = contents::encode(&value, &path, &Setting { place, letter: &|_| None, language: "en" })?;
    check::contents(&pieces, place, &Bodies { macrographs: &[], context: ContextId::Page })?;
    Ok(contents::joined(&pieces))
}
