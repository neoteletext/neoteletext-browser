//! Teletext sprites by id (script-api.md section 5.7, operations 160 to
//! 166 of section 10.2; DEC-7732 version 5 items 2 and 6), as teletext
//! has them and not as a drawing surface would:
//!
//! - **a sprite** is one of the page's at most [`MAX_SPRITES`] numbered
//!   placements of 1 to [`MAX_OBJECT_FRAMES`] frames, declared by the
//!   engine's `SPRITES` record (ANIM-7) and drawn by the receiver, which
//!   invokes the frame's object at the sprite's origin (ANIM-8). The
//!   script names it by an id; the host gives it its number;
//! - **a frame** is an object, as an Object Invocation triplet names one
//!   (Table 28): a Local Object of the page's own packets X/26, by the id
//!   `defineObject` gave it, or an object of the page's Public or Global
//!   Public Object Page by its number. A Local Object's number is where
//!   its definition lies, which moves when the data before it changes,
//!   so the host resolves each frame again for every step and declares
//!   the sprites again when one has moved ([`Sprites::fill`]);
//! - **moving, showing, ordering and cycling** are the receiver's, by the
//!   `ANIMATE` operations 5, 6 and 15 to 19 (ANIM-6): the host sends the
//!   operation and the receiver runs it, a frame cycle included.
//!
//! The host keeps the sprites as the script and its host-run animations
//! have left them and, for each step, tells the decoder what differs from
//! what it was last told: the batch's sections `SPRITES` and `ANIMATE`.
//! The engine's rules shape that:
//!
//! - a `SPRITES` record gives all of a page's sprites and **forgets every
//!   sprite's animation state** (ANIM-6, "last writer wins"). So when a
//!   sprite is made, changed by `set` or removed, the host declares every
//!   sprite as it now stands, its place, visibility, layer and order in
//!   the record itself, and follows it with the frame of each sprite
//!   that has one. A cycle keeps its phase ([`crate::cycle`]): the host
//!   gives the receiver its frames until the tick it can start the
//!   receiver's cycle again in phase, so that no sprite's removal
//!   disturbs another's animation;
//! - a page's sprites and controls share [`MAX_ANIMATED_OBJECTS`]
//!   animation states, and the engine never gives one back but by a
//!   `SPRITES` record. The host counts them, and declares the sprites
//!   again, which frees every sprite's, before an operation would be the
//!   one the receiver has no state for;
//! - at most [`MAX_CYCLING_OBJECTS`] sprites cycle at once, and one
//!   `ANIMATE` record holds at most [`MAX_ANIMATE_OPERATIONS`].
//!
//! Everything here is bounded by the page's real tables, so a script
//! cannot make the host hold more for sprites than the record carries
//! (section 10.1 rule 7).

pub mod limits;

use std::cmp::Reverse;

use neoteletext_core::packet::{ObjectKind, ObjectNumber, ObjectSource};
use neoteletext_rules::animate::{Operation, OperationKind};
use neoteletext_rules::table::Target;
use protocol::script::batch::{FrameRef, MAX_WHEEL_THINGS, Sprite as Declared};
use protocol::script::{Batch, ContextId};

use self::limits::{
    CELL_BYTES, CELL_CHARACTER, CELL_CONTIGUOUS, CELL_NONE, CELL_SEPARATED, CHANNEL_SHARE_SPRITES, DEFAULT_INK, DEFAULT_PAPER, DEFAULT_SPRITE_LAYER,
    FIRST_SPRITE_LAYER, FIRST_SPRITE_ROW, LAST_SIXELS, LAST_SPRITE_LAYER, LAST_SPRITE_ROW, MAX_ANIMATE_OPERATIONS, MAX_ANIMATED_OBJECTS, MAX_BLOCK_COLUMNS,
    MAX_BLOCK_ROWS, MAX_CYCLE_PERIOD, MAX_CYCLING_OBJECTS, MAX_FRAMES, MAX_OBJECT_FRAMES, MAX_SPRITE_NUMBER, MAX_SPRITES, NO_SETS, PAGE_SHARE_SPRITES,
    SPRITE_COLUMN_REACH, SPRITE_NAME_BYTES, SPRITE_ROW_REACH, TEXT_BYTES,
};
use super::enhancement::{Layout, Reference};
use super::limits::MAX_ID_BYTES;
use super::text::Languages;
use super::{range, type_error};
use crate::cycle::Cycle;
use crate::host::Reply;
use crate::json::{self, Fields, Path, Value};
use crate::limits::MAX_LABEL_BYTES;

/// What a step's script or animations wrote of a sprite, for the host's
/// one writer a property (section 3.9): bits of a byte.
pub const WRITTEN_COLUMN: u8 = 1;
/// Its row.
pub const WRITTEN_ROW: u8 = 2;
/// Whether it is shown.
pub const WRITTEN_SHOWN: u8 = 4;
/// Its frame.
pub const WRITTEN_FRAME: u8 = 8;
/// Every property an animation may write.
pub const WRITTEN_ALL: u8 = WRITTEN_COLUMN | WRITTEN_ROW | WRITTEN_SHOWN | WRITTEN_FRAME;

/// The members of a `TeletextSprite` (the schema's).
const SPRITE_MEMBERS: &[&str] = &["frames", "row", "column", "rows", "columns", "layer", "order", "shown", "detectable", "wheel", "label", "class"];
/// The members a sprite's making must give.
const REQUIRED_MEMBERS: &[&str] = &["frames", "row", "column", "rows", "columns"];

/// Where and how a sprite is drawn: what the `SPRITES` record declares of
/// it and the `ANIMATE` operations show, hide, move and order change.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Placing {
    row: i8,
    column: i8,
    shown: bool,
    layer: u8,
    order: i8,
}

/// What the decoder is yet to be told of a sprite's frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FrameNews {
    /// Nothing.
    None,
    /// The frame it shows: operation `frame`, which also stops a cycle.
    Frame,
    /// The cycle it runs: operation `cycle`.
    Cycle,
    /// That its cycle stops at the frame shown: operation `stop_cycle`.
    Stop,
}

/// One sprite, as the script has left it.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Sprite {
    /// The id the script gave it.
    id: Box<str>,
    /// Its classes, space-separated.
    class: String,
    /// Its number, 1 to 65,535, which is its handle.
    number: u16,
    /// The context that made it, which alone may change it.
    owner: ContextId,
    /// The scope it belongs to, or 0.
    scope: i32,
    /// The cells it may write from its origin.
    columns: u8,
    rows: u8,
    /// Its frames as the script named them.
    frames: Vec<Reference>,
    /// Its frames as the decoder was last told them, or will be.
    refs: Vec<FrameRef>,
    detectable: bool,
    wheel: bool,
    /// Its own attributes, which `reset` returns it to.
    own: Placing,
    /// Where and how it is drawn now, and what the decoder was last told.
    now: Placing,
    told: Placing,
    /// The frame it shows, or showed when its cycle began.
    frame: u8,
    /// The cycle it runs, started at the tick after the call's.
    cycle: Option<Cycle>,
    news: FrameNews,
    /// Whether the receiver holds an animation state for it: it has been
    /// sent an operation since the sprites were last declared.
    stated: bool,
}

impl Sprite {
    /// Whether the receiver must hold an animation state for it even
    /// after the sprites are declared again: the record carries a
    /// sprite's place and look, but no frame and no cycle.
    const fn lasting(&self) -> bool {
        self.frame != 0 || self.cycle.is_some()
    }

    /// The operations that tell the decoder how it differs from what it
    /// was told.
    fn news(&self) -> Vec<OperationKind> {
        let mut kinds = Vec::new();
        if self.now.shown != self.told.shown {
            kinds.push(if self.now.shown { OperationKind::Show } else { OperationKind::Hide });
        }
        if (self.now.row, self.now.column) != (self.told.row, self.told.column) {
            kinds.push(OperationKind::Move { relative: false, x: i16::from(self.now.column), y: i16::from(self.now.row) });
        }
        if (self.now.layer, self.now.order) != (self.told.layer, self.told.order) {
            let layer = if self.now.layer == self.told.layer { limits::KEEP_LAYER } else { self.now.layer };
            kinds.push(OperationKind::Order { layer, order: self.now.order });
        }
        match (self.news, self.cycle) {
            (FrameNews::None, _) => {}
            (FrameNews::Cycle, Some(cycle)) => kinds.push(cycle.operation()),
            (FrameNews::Stop, _) => kinds.push(OperationKind::StopCycle),
            (FrameNews::Frame | FrameNews::Cycle, _) => kinds.push(OperationKind::Frame(self.frame)),
        }
        kinds
    }

    /// The sprite as a `SPRITES` record declares it.
    fn declared(&self) -> Declared {
        Declared {
            number: self.number,
            shown: self.now.shown,
            detectable: self.detectable,
            layer: self.now.layer,
            order: self.now.order,
            column: self.now.column,
            row: self.now.row,
            width: self.columns,
            height: self.rows,
            frames: self.refs.clone(),
        }
    }

    /// Whether `target` names it.
    fn matches(&self, target: &Matching<'_>) -> bool {
        match target {
            Matching::Id(id) => *self.id == **id,
            Matching::Class(class) => has_class(&self.class, class),
        }
    }

    /// The frame shown at `tick`.
    fn frame_at(&self, tick: u64) -> u8 {
        self.cycle.and_then(|cycle| cycle.frame_at(tick)).map_or(self.frame, |(frame, _)| frame)
    }

    /// What step `tick` sends for its cycle while the host runs it
    /// ([`Cycle::drive`]). A cycle that ran once to its end leaves the
    /// sprite on its last frame.
    fn drive(&mut self, tick: u64, out: &mut Vec<Operation>) {
        let Some(cycle) = &mut self.cycle else { return };
        let driven = cycle.drive(tick);
        out.extend(driven.send.map(|kind| Operation { target: Target::object(self.number), kind }));
        if let Some(frame) = driven.ended {
            (self.frame, self.cycle) = (frame, None);
        }
    }

    /// Its cells at `tick`, cut to the cells a sprite may write (section
    /// 5.7: rows 1 to 23, columns 0 to 39): column, row, width and height,
    /// or none while it is hidden or wholly off the page.
    fn cells(&self) -> Option<[i32; 4]> {
        if !self.now.shown {
            return None;
        }
        let (row, column) = (i32::from(self.now.row), i32::from(self.now.column));
        let left = column.max(0);
        let top = row.max(i32::from(FIRST_SPRITE_ROW));
        let right = column.saturating_add(i32::from(self.columns)).min(MAX_BLOCK_COLUMNS);
        let bottom = row.saturating_add(i32::from(self.rows)).min(i32::from(LAST_SPRITE_ROW).saturating_add(1));
        (right > left && bottom > top).then(|| [left, top, right.saturating_sub(left), bottom.saturating_sub(top)])
    }

    /// Where clause 13.2's order of object types puts its frame at `tick`:
    /// a Passive object over an Adaptive one, both over an Active one.
    fn type_rank(&self, tick: u64) -> u8 {
        match self.refs.get(usize::from(self.frame_at(tick))).map(|frame| frame.kind) {
            Some(ObjectKind::Passive) => 2,
            Some(ObjectKind::Adaptive) => 1,
            Some(ObjectKind::Active) | None => 0,
        }
    }
}

/// What puts a sprite in clause 13.2's order and the record's (ANIM-8):
/// its type, layer, order and number, reversed so that the topmost sorts
/// first.
pub type Stacking = Reverse<(u8, u8, i8, u16)>;

/// A sprite as a host-run animation starts on it (section 5.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpriteOwn {
    /// Its number in the `SPRITES` record.
    pub number: u16,
    /// The row of its origin.
    pub row: i8,
    /// The column of its origin.
    pub column: i8,
    /// Whether it is shown.
    pub shown: bool,
    /// The frame it shows.
    pub frame: u8,
    /// Its last frame.
    pub last_frame: u8,
}

/// Whether the space-separated `classes` hold `class`.
#[must_use]
pub fn has_class(classes: &str, class: &str) -> bool {
    classes.split_ascii_whitespace().any(|held| held == class)
}

/// What a target names (section 3.9, `NtTarget`): one id, or every thing
/// of a class after a full stop.
#[derive(Clone, Copy, Debug)]
pub enum Matching<'t> {
    /// A thing by its id.
    Id(&'t str),
    /// Every thing of a class.
    Class(&'t str),
}

impl<'t> Matching<'t> {
    /// The target `text` names.
    ///
    /// # Errors
    /// A `RangeError` for a target too long, a `TypeError` for an empty one.
    pub fn of(text: &'t str, path: &Path) -> Result<Self, Reply> {
        if text.is_empty() || text.len() > MAX_ID_BYTES.saturating_add(1) {
            return Err(path.range("MAX_ID_BYTES", "a target is an id, or a full stop and a class (section 3.9)"));
        }
        Ok(text.strip_prefix('.').map_or(Self::Id(text), Self::Class))
    }
}

/// One ANIMATE operation on a sprite or a control, as `TT_ANIMATE` reads
/// it (ANIM-6): `NtAnimateOperation` or `TeletextMove`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThingOperation {
    /// Operation 5.
    Show,
    /// Operation 6.
    Hide,
    /// Operation 7: a look, 0 none, 1 hover, 2 pressed.
    Look(u8),
    /// Operation 15, to a row and a column.
    Move {
        /// The row the sprite's origin goes to.
        row: i64,
        /// The column the sprite's origin goes to.
        column: i64,
    },
    /// Operation 16.
    Order {
        /// The layer, 1 to 3.
        layer: i64,
        /// The order within the layer.
        order: i64,
    },
    /// Operation 17.
    Frame(i64),
    /// Operation 18.
    Cycle {
        /// The first frame of the cycle.
        first: i64,
        /// The last frame of the cycle.
        last: i64,
        /// The ticks each frame stands.
        period: i64,
        /// Whether the cycle runs once and stops on its last frame.
        once: bool,
    },
    /// Operation 19.
    StopCycle,
    /// Forgets every value the script set (section 3.9).
    Reset,
}

/// The sprites of the page shown.
pub struct Sprites {
    /// The sprites, in the order they were made.
    list: Vec<Sprite>,
    /// The number the next sprite is first tried at: numbers rise, so
    /// that a number is not given again at once and, of two sprites of
    /// one layer and order, the later made lies on top (ANIM-8).
    next: u16,
    /// Whether the sprites must be declared again: one was made, changed
    /// or removed, or reset, since the decoder was told.
    declare: bool,
    /// The things that take the wheel, as the decoder was last told.
    wheel_told: Vec<i32>,
}

impl Default for Sprites {
    fn default() -> Self {
        Self { list: Vec::with_capacity(MAX_SPRITES), next: 1, declare: false, wheel_told: Vec::new() }
    }
}

/// The sprite's frames from a `frames` member: 1 to [`MAX_OBJECT_FRAMES`]
/// objects, each a Local Object id or a `TeletextObjectReference`. A
/// Local Object is one of the sprite's own context's that `defined`
/// knows, and gives its type: the channel context's sprites show the
/// Local Objects it defined (section 3.1, "the objects they show"). A
/// public or global object's type is not the script's to
/// say (the schema gives it none), so it is invoked as a Passive object,
/// which every level draws over the page (clause 13.2).
fn read_frames(value: &Value, path: &Path, defined: &dyn Fn(&str) -> Option<ObjectKind>) -> Result<Vec<(Reference, FrameRef)>, Reply> {
    let list = json::list(value, path)?;
    if list.is_empty() || list.len() > MAX_OBJECT_FRAMES {
        return Err(path.range("MAX_OBJECT_FRAMES", &format!("a sprite has 1 to {MAX_OBJECT_FRAMES} frames, not {}", list.len())));
    }
    let mut frames = Vec::with_capacity(list.len());
    for (index, one) in list.iter().enumerate() {
        let at = path.item(index);
        let reference = super::enhancement::frame_reference(one, &at)?;
        let frame = match &reference {
            Reference::Local(id) => {
                let kind = defined(id).ok_or_else(|| at.type_error(&format!("no Local Object has the id {}", json::quote(id))))?;
                FrameRef { source: ObjectSource::Local, kind, number: ObjectNumber(0) }
            }
            Reference::Public(number) => FrameRef { source: ObjectSource::Public, kind: ObjectKind::Passive, number: ObjectNumber(*number) },
            Reference::Global(number) => FrameRef { source: ObjectSource::Global, kind: ObjectKind::Passive, number: ObjectNumber(*number) },
        };
        frames.push((reference, frame));
    }
    Ok(frames)
}

/// A whole number of a member within `low` to `high`.
fn whole(value: &Value, path: &Path, low: i32, high: i32, bound: &str) -> Result<i32, Reply> {
    let whole = json::integer(value, path, i64::from(low), i64::from(high), bound)?;
    Ok(i32::try_from(whole).unwrap_or(low))
}

/// A sprite's row or column: within `reach` either way of the page's
/// first (the `SPRITES` record, ANIM-7).
fn placed(value: i64, reach: i32, bound: &str, what: &str) -> Result<i8, Reply> {
    i8::try_from(value)
        .ok()
        .filter(|_| (i64::from(reach.saturating_neg())..=i64::from(reach)).contains(&value))
        .ok_or_else(|| range(bound, &format!("{what} is -{reach} to {reach}, not {value}")))
}

/// A sprite's layer: 1 to 3, and for the channel context the overlay's
/// alone, which is all of the page it may draw on (section 3.1).
fn layer_of(context: ContextId, layer: i64) -> Result<u8, Reply> {
    let layer = u8::try_from(layer)
        .ok()
        .filter(|layer| (FIRST_SPRITE_LAYER..=LAST_SPRITE_LAYER).contains(&i32::from(*layer)))
        .ok_or_else(|| range("LAST_LAYER", &format!("a sprite's layer is {FIRST_SPRITE_LAYER} to {LAST_SPRITE_LAYER}, not {layer}")))?;
    if context == ContextId::Channel && i32::from(layer) != LAST_SPRITE_LAYER {
        return Err(type_error("the channel context draws in the overlay's layer, 3, alone"));
    }
    Ok(layer)
}

/// A sprite's order within its layer: a signed byte (ANIM-12).
fn order_of(order: i64) -> Result<i8, Reply> {
    i8::try_from(order).map_err(|_| range("SPRITE_ORDER", &format!("a sprite's order is {} to {}, not {order}", i8::MIN, i8::MAX)))
}

/// A label: plain text of at most `MAX_LABEL_BYTES` (section 10.6).
///
/// # Errors
/// A `RangeError` for a label too long, a `TypeError` for one with a
/// control character.
pub fn label_of(value: &Value, path: &Path) -> Result<String, Reply> {
    let label = json::text(value, path)?;
    if label.len() > MAX_LABEL_BYTES {
        return Err(path.range("MAX_LABEL_BYTES", &format!("a label is at most {MAX_LABEL_BYTES} bytes of UTF-8")));
    }
    if label.chars().any(char::is_control) {
        return Err(path.type_error("a label holds no control character"));
    }
    Ok(label.to_owned())
}

/// A thing's classes (`NtClassList`): space-separated names, at most
/// `MAX_ID_BYTES` in all, with no control character.
///
/// # Errors
/// A `RangeError` for classes too long, a `TypeError` for a control
/// character.
pub fn class_of(value: &Value, path: &Path) -> Result<String, Reply> {
    let class = json::text(value, path)?;
    if class.len() > MAX_ID_BYTES {
        return Err(path.range("MAX_ID_BYTES", &format!("a thing's classes are at most {MAX_ID_BYTES} bytes")));
    }
    if class.chars().any(|character| character.is_control() && character != ' ') {
        return Err(path.type_error("classes hold no control character"));
    }
    Ok(class.to_owned())
}

/// The members of a `TeletextSprite` read onto `sprite`, all of them when
/// `whole`: what changed, as [`WRITTEN_ALL`]'s bits, and the label given.
fn apply(
    sprite: &mut Sprite,
    value: &Value,
    path: &Path,
    whole_sprite: bool,
    defined: &dyn Fn(&str) -> Option<ObjectKind>,
) -> Result<(u8, Option<String>), Reply> {
    let mut fields = Fields::of(value, path)?;
    let mut get = |name: &str| if whole_sprite && REQUIRED_MEMBERS.contains(&name) { fields.required(name).map(Some) } else { Ok(fields.optional(name)) };
    let mut written = 0;
    if let Some((value, at)) = get("frames")? {
        let frames = read_frames(value, &at, defined)?;
        (sprite.frames, sprite.refs) = frames.into_iter().unzip();
        (sprite.frame, sprite.cycle, sprite.news) = (0, None, FrameNews::None);
        written |= WRITTEN_FRAME;
    }
    if let Some((value, at)) = get("row")? {
        sprite.own.row = placed(json::integer(value, &at, i64::MIN, i64::MAX, "MAX_SPRITE_ROW")?, SPRITE_ROW_REACH, "MAX_SPRITE_ROW", "a sprite's row")?;
        sprite.now.row = sprite.own.row;
        written |= WRITTEN_ROW;
    }
    if let Some((value, at)) = get("column")? {
        let column = json::integer(value, &at, i64::MIN, i64::MAX, "MAX_SPRITE_COLUMN")?;
        sprite.own.column = placed(column, SPRITE_COLUMN_REACH, "MAX_SPRITE_COLUMN", "a sprite's column")?;
        sprite.now.column = sprite.own.column;
        written |= WRITTEN_COLUMN;
    }
    if let Some((value, at)) = get("rows")? {
        sprite.rows = u8::try_from(whole(value, &at, 1, MAX_BLOCK_ROWS, "TELETEXT_ROWS")?).unwrap_or(1);
    }
    if let Some((value, at)) = get("columns")? {
        sprite.columns = u8::try_from(whole(value, &at, 1, MAX_BLOCK_COLUMNS, "COLUMNS")?).unwrap_or(1);
    }
    if let Some((value, at)) = get("layer")? {
        sprite.own.layer = layer_of(sprite.owner, json::integer(value, &at, i64::MIN, i64::MAX, "LAST_LAYER")?)?;
        sprite.now.layer = sprite.own.layer;
    }
    if let Some((value, at)) = get("order")? {
        sprite.own.order = order_of(json::integer(value, &at, i64::MIN, i64::MAX, "SPRITE_ORDER")?)?;
        sprite.now.order = sprite.own.order;
    }
    if let Some((value, at)) = get("shown")? {
        sprite.own.shown = json::boolean(value, &at)?;
        sprite.now.shown = sprite.own.shown;
        written |= WRITTEN_SHOWN;
    }
    if let Some((value, at)) = get("detectable")? {
        sprite.detectable = json::boolean(value, &at)?;
    }
    if let Some((value, at)) = get("wheel")? {
        sprite.wheel = json::boolean(value, &at)?;
    }
    let label = match get("label")? {
        Some((value, at)) => Some(label_of(value, &at)?),
        None => None,
    };
    if let Some((value, at)) = get("class")? {
        sprite.class = class_of(value, &at)?;
    }
    fields.finish(SPRITE_MEMBERS)?;
    Ok((written, label))
}

/// A sprite made: its handle, whether it replaced one of the same id, and
/// its label when one was given.
pub struct Made {
    /// The sprite's number, its handle.
    pub handle: i32,
    /// Whether an earlier sprite of the id was replaced.
    pub replaced: bool,
    /// The label to tell, when given.
    pub label: Option<String>,
}

impl Sprites {
    /// The bytes held: fixed, a page's sprites with their names at most,
    /// whatever a script asks.
    #[must_use]
    pub const fn state_bytes() -> usize {
        let frames = MAX_OBJECT_FRAMES.saturating_mul(size_of::<Reference>().saturating_add(size_of::<FrameRef>()));
        size_of::<Self>().saturating_add(MAX_SPRITES.saturating_mul(size_of::<Sprite>().saturating_add(frames).saturating_add(SPRITE_NAME_BYTES)))
    }

    /// The bytes of the step's output that grow with what a script does:
    /// the declarations, in a step that carries them.
    #[must_use]
    pub fn batch_bytes(&self) -> usize {
        let one = |sprite: &Sprite| size_of::<Declared>().saturating_add(sprite.refs.len().saturating_mul(size_of::<FrameRef>()));
        if self.declare { self.list.iter().fold(0_usize, |sum, sprite| sum.saturating_add(one(sprite))) } else { 0 }
    }

    /// The place among the sprites of `context`'s sprite `id`.
    fn place_of(&self, context: ContextId, id: &str) -> Option<usize> {
        self.list.iter().position(|sprite| sprite.owner == context && *sprite.id == *id)
    }

    /// Whether `context` may make one more sprite: each level has its
    /// share of the page's sprites, so that neither can leave the other
    /// none (section 3.1), and the page's `controls` take places of the
    /// page context's (section 5.7).
    ///
    /// # Errors
    /// The `RangeError` of the share passed.
    pub fn room(&self, context: ContextId, controls: usize) -> Result<(), Reply> {
        let own = self.count(context).saturating_add(controls);
        match context {
            ContextId::Channel if own >= CHANNEL_SHARE_SPRITES => Err(super::channel_things_full()),
            ContextId::Page if own >= PAGE_SHARE_SPRITES => Err(super::things_full()),
            _ => Ok(()),
        }
    }

    /// How many sprites `context` has.
    #[must_use]
    pub fn count(&self, context: ContextId) -> usize {
        self.list.iter().filter(|sprite| sprite.owner == context).count()
    }

    /// Whether `context` has a sprite of the id `id`.
    #[must_use]
    pub fn has(&self, context: ContextId, id: &str) -> bool {
        self.place_of(context, id).is_some()
    }

    /// Whether `handle` names a sprite of `context`: a stale or forged
    /// handle, and another context's sprite, name nothing (section 10.1
    /// rule 4).
    #[must_use]
    pub fn owns(&self, context: ContextId, handle: i32) -> bool {
        u16::try_from(handle).is_ok_and(|number| self.list.iter().any(|sprite| sprite.number == number && sprite.owner == context))
    }

    /// The sprites that would hold an animation state at the receiver
    /// though the sprites were declared again: with the controls that
    /// hold one, at most [`MAX_ANIMATED_OBJECTS`].
    #[must_use]
    pub fn lasting_states(&self) -> usize {
        self.list.iter().filter(|sprite| sprite.lasting()).count()
    }

    /// A number no sprite has, from where the last was given.
    fn free_number(&mut self) -> u16 {
        loop {
            let number = self.next;
            self.next = if number == MAX_SPRITE_NUMBER { 1 } else { number.saturating_add(1) };
            if !self.list.iter().any(|sprite| sprite.number == number) {
                return number;
            }
        }
    }

    /// Whether the sprites `others` leaves after a change still keep
    /// [`MAX_WHEEL_THINGS`]: the decoder watches the wheel for a bounded
    /// list of things.
    fn wheel_room(&self, changed: &[Sprite]) -> Result<(), Reply> {
        let kept = self.list.iter().filter(|sprite| sprite.wheel && !changed.iter().any(|other| other.number == sprite.number)).count();
        if kept.saturating_add(changed.iter().filter(|sprite| sprite.wheel).count()) > MAX_WHEEL_THINGS {
            return Err(range("MAX_WHEEL_THINGS", &format!("at most {MAX_WHEEL_THINGS} things of a page take the wheel")));
        }
        Ok(())
    }

    /// `sprite(id, sprite)` (section 5.7; operation `TT_SPRITE`): a new
    /// sprite, or with an id `context` has used one that replaces it,
    /// keeping its number and so its listeners. `defined` gives the type
    /// of a Local Object the page has.
    ///
    /// # Errors
    /// The `RangeError` or `TypeError` the script is thrown; nothing has
    /// then changed.
    pub fn define(
        &mut self,
        context: ContextId,
        scope: i32,
        id: &str,
        value: &Value,
        path: &Path,
        defined: &dyn Fn(&str) -> Option<ObjectKind>,
    ) -> Result<Made, Reply> {
        let replaced = self.place_of(context, id);
        let layer = if context == ContextId::Channel { LAST_SPRITE_LAYER } else { DEFAULT_SPRITE_LAYER };
        let placing = Placing { row: 0, column: 0, shown: true, layer: u8::try_from(layer).unwrap_or_default(), order: 0 };
        let mut sprite = Sprite {
            id: Box::from(id),
            class: String::new(),
            number: replaced.and_then(|place| self.list.get(place)).map_or(0, |held| held.number),
            owner: context,
            scope,
            columns: 1,
            rows: 1,
            frames: Vec::new(),
            refs: Vec::new(),
            detectable: false,
            wheel: false,
            own: placing,
            now: placing,
            told: placing,
            frame: 0,
            cycle: None,
            news: FrameNews::None,
            stated: false,
        };
        let (_, label) = apply(&mut sprite, value, path, true, defined)?;
        self.wheel_room(core::slice::from_ref(&sprite))?;
        if let Some(held) = replaced.and_then(|place| self.list.get_mut(place)) {
            *held = sprite;
        } else {
            sprite.number = self.free_number();
            self.list.push(sprite);
        }
        self.declare = true;
        let handle = self.list.iter().find(|sprite| sprite.owner == context && *sprite.id == *id).map_or(0, |sprite| i32::from(sprite.number));
        Ok(Made { handle, replaced: replaced.is_some(), label })
    }

    /// `set(target, changes)` (operation `TT_SET`) on `context`'s sprites:
    /// for each sprite changed its number, what it wrote and the label
    /// given. An id no sprite has is a `TypeError`; a class none has
    /// changes nothing.
    ///
    /// # Errors
    /// The `RangeError` or `TypeError` the script is thrown; nothing has
    /// then changed.
    pub fn set(
        &mut self,
        context: ContextId,
        target: Matching<'_>,
        value: &Value,
        path: &Path,
        defined: &dyn Fn(&str) -> Option<ObjectKind>,
    ) -> Result<Vec<(u16, u8, Option<String>)>, Reply> {
        let mut changed = Vec::new();
        let mut done = Vec::new();
        for sprite in self.list.iter().filter(|sprite| sprite.owner == context && sprite.matches(&target)) {
            let mut next = sprite.clone();
            let (written, label) = apply(&mut next, value, path, false, defined)?;
            done.push((next.number, written, label));
            changed.push(next);
        }
        if let (Matching::Id(id), true) = (target, changed.is_empty()) {
            return Err(path.type_error(&format!("no sprite has the id {}", json::quote(id))));
        }
        self.wheel_room(&changed)?;
        for next in changed {
            if let Some(held) = self.list.iter_mut().find(|held| held.number == next.number) {
                *held = next;
            }
        }
        self.declare |= !done.is_empty();
        Ok(done)
    }

    /// One ANIMATE operation on `context`'s sprite `id` (section 5.7;
    /// operation `TT_ANIMATE`). `control_states` is the animation states
    /// the page's controls hold at the receiver, and `tick` the
    /// presentation tick of the call. What it wrote, as
    /// [`WRITTEN_ALL`]'s bits.
    ///
    /// # Errors
    /// The `RangeError` or `TypeError` the script is thrown; nothing has
    /// then changed.
    pub fn operate(&mut self, context: ContextId, id: &str, operation: ThingOperation, control_states: usize, tick: u64) -> Result<(u16, u8), Reply> {
        let place = self.place_of(context, id).ok_or_else(|| type_error("no such thing"))?;
        let cycling = self.list.iter().filter(|sprite| sprite.cycle.is_some()).count();
        let lasting = self.lasting_states();
        let sprite = self.list.get_mut(place).ok_or_else(|| type_error("no such thing"))?;
        let frames = i64::try_from(sprite.refs.len()).unwrap_or(i64::from(MAX_FRAMES));
        let frame_of = |frame: i64| {
            u8::try_from(frame)
                .ok()
                .filter(|frame| i64::from(*frame) < frames)
                .ok_or_else(|| range("MAX_OBJECT_FRAMES", &format!("a frame of this sprite is 0 to {}, not {frame}", frames.saturating_sub(1))))
        };
        // A state the receiver must keep whatever is declared again is
        // one of the page's few (ANIM-6).
        let lasting_room = |sprite: &Sprite| {
            if !sprite.lasting() && lasting.saturating_add(control_states) >= MAX_ANIMATED_OBJECTS {
                return Err(range(
                    "MAX_ANIMATED_OBJECTS",
                    &format!("a page's sprites and controls hold at most {MAX_ANIMATED_OBJECTS} animation states, and a frame or a cycle is one"),
                ));
            }
            Ok(())
        };
        let written = match operation {
            ThingOperation::Show | ThingOperation::Hide => {
                sprite.now.shown = operation == ThingOperation::Show;
                WRITTEN_SHOWN
            }
            ThingOperation::Move { row, column } => {
                let row = placed(row, SPRITE_ROW_REACH, "MAX_SPRITE_ROW", "a sprite's row")?;
                let column = placed(column, SPRITE_COLUMN_REACH, "MAX_SPRITE_COLUMN", "a sprite's column")?;
                (sprite.now.row, sprite.now.column) = (row, column);
                WRITTEN_ROW | WRITTEN_COLUMN
            }
            ThingOperation::Order { layer, order } => {
                let layer = layer_of(context, layer)?;
                let order = order_of(order)?;
                (sprite.now.layer, sprite.now.order) = (layer, order);
                0
            }
            ThingOperation::Frame(frame) => {
                let frame = frame_of(frame)?;
                if frame != 0 {
                    lasting_room(sprite)?;
                }
                (sprite.frame, sprite.cycle, sprite.news) = (frame, None, FrameNews::Frame);
                WRITTEN_FRAME
            }
            ThingOperation::Cycle { first, last, period, once } => {
                let (from, to) = (frame_of(first)?, frame_of(last)?);
                if from > to {
                    return Err(range("MAX_OBJECT_FRAMES", &format!("a cycle's first frame, {from}, is after its last, {to}")));
                }
                let period = u16::try_from(period)
                    .ok()
                    .filter(|period| (1..=MAX_CYCLE_PERIOD).contains(period))
                    .ok_or_else(|| range("MAX_CYCLE_PERIOD", &format!("a cycle's period is 1 to {MAX_CYCLE_PERIOD} ticks a frame, not {period}")))?;
                if sprite.cycle.is_none() && cycling >= MAX_CYCLING_OBJECTS {
                    return Err(range("MAX_CYCLING_OBJECTS", &format!("at most {MAX_CYCLING_OBJECTS} sprites of a page cycle at once")));
                }
                lasting_room(sprite)?;
                // The receiver starts a cycle at the tick after its
                // operation is applied (ANIM-14).
                let cycle = Cycle::new(from, to, period, once).sent_in(tick);
                (sprite.frame, sprite.cycle, sprite.news) = (from, Some(cycle), FrameNews::Cycle);
                WRITTEN_FRAME
            }
            ThingOperation::StopCycle => {
                if let Some(cycle) = sprite.cycle.take() {
                    // The receiver stops at the frame it shows; the host
                    // follows by the cycle's own rule. A cycle the
                    // decoder was never told of is its first frame, and
                    // while the host runs a cycle the receiver has none
                    // to stop: both are given the frame.
                    sprite.frame = cycle.frame_at(tick).map_or(sprite.frame, |(frame, _)| frame);
                    sprite.news = if sprite.news == FrameNews::Cycle || cycle.driven() { FrameNews::Frame } else { FrameNews::Stop };
                }
                WRITTEN_FRAME
            }
            ThingOperation::Reset => {
                // The record the reset sends again forgets the receiver's
                // state of every sprite (ANIM-6); the others' is sent
                // again after it.
                (sprite.now, sprite.frame, sprite.cycle, sprite.news) = (sprite.own, 0, None, FrameNews::None);
                self.declare = true;
                WRITTEN_ALL
            }
            ThingOperation::Look(_) => return Err(type_error("a sprite takes no look: a control does (section 5.7)")),
        };
        Ok((sprite.number, written))
    }

    /// Forgets the sprites `gone` chooses, and gives their handles.
    fn forget(&mut self, gone: impl Fn(&Sprite) -> bool) -> Vec<i32> {
        let mut handles = Vec::new();
        self.list.retain(|sprite| {
            let going = gone(sprite);
            if going {
                handles.push(i32::from(sprite.number));
            }
            !going
        });
        self.declare |= !handles.is_empty();
        handles
    }

    /// `remove(target)` (operation `TT_REMOVE`) on `context`'s sprites:
    /// the handles of those removed.
    pub fn remove(&mut self, context: ContextId, target: Matching<'_>) -> Vec<i32> {
        self.forget(|sprite| sprite.owner == context && sprite.matches(&target))
    }

    /// The scope `scope` of `context` ends: its sprites are removed.
    pub fn remove_scope(&mut self, context: ContextId, scope: i32) -> Vec<i32> {
        self.forget(|sprite| sprite.owner == context && sprite.scope == scope)
    }

    /// Everything `context` drew goes: the page is left, or hidden from
    /// the channel context (section 3.1).
    pub fn remove_context(&mut self, context: ContextId) -> Vec<i32> {
        self.forget(|sprite| sprite.owner == context)
    }

    /// `context`'s sprite `id`'s cells (section 5.7), as [`Sprite::cells`]
    /// gives them; none for no such sprite.
    #[must_use]
    pub fn cells(&self, context: ContextId, id: &str) -> Option<Option<[i32; 4]>> {
        self.place_of(context, id).and_then(|place| self.list.get(place)).map(Sprite::cells)
    }

    /// `context`'s sprites `target` names whose cells meet `cells`, each
    /// with what puts it in clause 13.2's order at `tick` and in the
    /// record's (ANIM-8): its type, layer, order and number, the
    /// topmost the greatest.
    #[must_use]
    pub fn meeting(&self, context: ContextId, target: Matching<'_>, cells: [i32; 4], tick: u64) -> Vec<(Stacking, &str)> {
        self.list
            .iter()
            .filter(|sprite| sprite.owner == context && sprite.matches(&target))
            .filter(|sprite| sprite.cells().is_some_and(|other| overlap(cells, other)))
            .map(|sprite| (Reverse((sprite.type_rank(tick), sprite.now.layer, sprite.now.order, sprite.number)), &*sprite.id))
            .collect()
    }

    /// `context`'s sprite `id` as a host-run animation starts on it, its
    /// frame the one it shows at `tick`.
    #[must_use]
    pub fn animation_own(&self, context: ContextId, id: &str, tick: u64) -> Option<SpriteOwn> {
        let sprite = self.place_of(context, id).and_then(|place| self.list.get(place))?;
        Some(SpriteOwn {
            number: sprite.number,
            row: sprite.now.row,
            column: sprite.now.column,
            shown: sprite.now.shown,
            frame: sprite.frame_at(tick),
            last_frame: u8::try_from(sprite.refs.len().saturating_sub(1)).unwrap_or_default(),
        })
    }

    /// Whether `owner`'s sprite `id` is still the sprite `number` an
    /// animation was started on.
    #[must_use]
    pub fn animated(&self, owner: ContextId, id: &str, number: u16) -> bool {
        self.place_of(owner, id).and_then(|place| self.list.get(place)).is_some_and(|sprite| sprite.number == number)
    }

    /// Whether a frame other than the first, sent by a host-run animation
    /// of sprite `number`, would find its animation state at the
    /// receiver: always so for a sprite that holds one, and otherwise
    /// while the page's few have room.
    #[must_use]
    pub fn frame_room(&self, number: u16, control_states: usize) -> bool {
        self.list.iter().find(|sprite| sprite.number == number).is_some_and(Sprite::lasting)
            || self.lasting_states().saturating_add(control_states) < MAX_ANIMATED_OBJECTS
    }

    /// A host-run animation's values for sprite `number`: its row, its
    /// column, whether it is shown and its frame, each when the animation
    /// gives it. The step's [`Self::fill`] tells the decoder what
    /// changed, as a script's own operations are told, and the sprite's
    /// cells follow at once.
    pub fn animation_send(&mut self, number: u16, row: Option<i8>, column: Option<i8>, shown: Option<bool>, frame: Option<u8>) {
        let Some(sprite) = self.list.iter_mut().find(|sprite| sprite.number == number) else { return };
        if let Some(row) = row {
            sprite.now.row = row;
        }
        if let Some(column) = column {
            sprite.now.column = column;
        }
        if let Some(shown) = shown {
            sprite.now.shown = shown;
        }
        if let Some(frame) = frame {
            let last = u8::try_from(sprite.refs.len().saturating_sub(1)).unwrap_or_default();
            (sprite.frame, sprite.cycle, sprite.news) = (frame.min(last), None, FrameNews::Frame);
        }
    }

    /// A step begins at the tick `tick`: a cycle that ran once and has
    /// reached its last frame is over, as the receiver ended it (ANIM-14).
    /// One the host runs is ended by [`Sprite::drive`], which sends the
    /// last frame.
    pub fn begin_step(&mut self, tick: u64) {
        for sprite in &mut self.list {
            if let Some(cycle) = sprite.cycle
                && !cycle.driven()
                && let Some((frame, true)) = cycle.frame_at(tick)
                && sprite.news != FrameNews::Cycle
            {
                (sprite.frame, sprite.cycle) = (frame, None);
            }
        }
    }

    /// The step's changes, as the batch's sections; what the decoder has
    /// been told is then what the sprites are. `control_states` is the
    /// animation states the page's controls hold at the receiver, and
    /// `layout` the page's packets X/26 as this step sends them, where
    /// each Local Object frame now lies.
    pub fn fill(&mut self, batch: &mut Batch, control_states: usize, tick: u64, layout: &Layout) {
        for sprite in &mut self.list {
            for (frame, held) in sprite.frames.iter().zip(sprite.refs.iter_mut()) {
                let resolved = resolve(frame, sprite.owner, layout, *held);
                if resolved != *held {
                    *held = resolved;
                    self.declare = true;
                }
            }
        }
        let news: Vec<Vec<OperationKind>> = self.list.iter().map(Sprite::news).collect();
        // A cycle the host runs sends at most one operation a step.
        let driving = self.list.iter().filter(|sprite| sprite.cycle.is_some_and(|cycle| cycle.driven())).count();
        let operations = news.iter().fold(driving, |sum, kinds| sum.saturating_add(kinds.len()));
        let states = self.list.iter().zip(&news).filter(|(sprite, kinds)| sprite.stated || !kinds.is_empty()).count();
        let staged = batch.animate.as_ref().map_or(0, Vec::len);
        // The sprites are declared again when one was made, changed or
        // removed, when the receiver would have no animation state left
        // for an operation, and when a record could not hold the
        // operations.
        let declare = core::mem::take(&mut self.declare)
            || states.saturating_add(control_states) > MAX_ANIMATED_OBJECTS
            || staged.saturating_add(operations) > MAX_ANIMATE_OPERATIONS;
        let mut out = Vec::new();
        if declare {
            batch.sprites = Some(self.list.iter().map(Sprite::declared).collect());
            for sprite in &mut self.list {
                sprite.told = sprite.now;
                let target = Target::object(sprite.number);
                // The record leaves frame 0 shown and no cycle running
                // (ANIM-6): a frame is given back, and a cycle kept in
                // its phase, at most one operation a sprite.
                match &mut sprite.cycle {
                    Some(cycle) => out.extend(cycle.forgotten(tick).map(|kind| Operation { target, kind })),
                    None if sprite.frame != 0 => out.push(Operation { target, kind: OperationKind::Frame(sprite.frame) }),
                    None => {}
                }
                sprite.drive(tick, &mut out);
                sprite.stated = sprite.lasting();
                sprite.news = FrameNews::None;
            }
        } else {
            for (sprite, kinds) in self.list.iter_mut().zip(news) {
                sprite.stated |= !kinds.is_empty();
                sprite.told = sprite.now;
                sprite.news = FrameNews::None;
                out.extend(kinds.into_iter().map(|kind| Operation { target: Target::object(sprite.number), kind }));
                sprite.drive(tick, &mut out);
            }
        }
        if !out.is_empty() {
            batch.animate.get_or_insert_default().append(&mut out);
        }
        let wheel: Vec<i32> = self.list.iter().filter(|sprite| sprite.wheel).map(|sprite| i32::from(sprite.number)).collect();
        if wheel != self.wheel_told {
            self.wheel_told.clone_from(&wheel);
            batch.watch.get_or_insert_default().wheel = Some(wheel);
        }
    }

    /// The next tick after `tick` at which a cycle of one of `context`'s
    /// sprites that the host runs has something to send.
    #[must_use]
    pub fn next_drive(&self, context: ContextId, tick: u64) -> Option<u64> {
        self.list.iter().filter(|sprite| sprite.owner == context).filter_map(|sprite| sprite.cycle?.next_drive(tick)).min()
    }

    /// The sprites' entries of the budget report (section 3.7), each
    /// written after a comma.
    pub fn budget(&self, report: &mut crate::host::budget::Report) {
        let count = |value: usize| u64::try_from(value).unwrap_or(u64::MAX);
        report.add(crate::host::budget::SPRITES, count(self.list.len()), Some(count(MAX_SPRITES)));
    }
}

/// Whether two cell rectangles, column, row, width and height, overlap.
#[must_use]
pub const fn overlap(a: [i32; 4], b: [i32; 4]) -> bool {
    let [ax, ay, aw, ah] = a;
    let [bx, by, bw, bh] = b;
    ax < bx.saturating_add(bw) && bx < ax.saturating_add(aw) && ay < by.saturating_add(bh) && by < ay.saturating_add(ah)
}

/// Where `frame`, a frame of a sprite of `owner`'s, lies as `layout` lays
/// the page out: `owner`'s Local Object where its definition is, or, once it is no longer defined, where the
/// receiver finds no definition and draws nothing (DEC-7834 item 56), its
/// type that of `held`, what the decoder was last told.
fn resolve(frame: &Reference, owner: ContextId, layout: &Layout, held: FrameRef) -> FrameRef {
    match frame {
        Reference::Local(id) => match layout.local(owner, id) {
            Some((kind, number)) => FrameRef { source: ObjectSource::Local, kind, number },
            None => FrameRef { number: layout.nowhere.unwrap_or(held.number), ..held },
        },
        Reference::Public(_) | Reference::Global(_) => held,
    }
}

/// The numbers the prelude's block part shares with this file, written in
/// front of the prelude in the table `TT` (section 10.1: defined once, in
/// Rust).
#[must_use]
pub fn prelude_numbers() -> Vec<(&'static str, i64)> {
    let byte = |value: u8| i64::from(value);
    vec![
        ("CELL_BYTES", i64::try_from(CELL_BYTES).unwrap_or(i64::MAX)),
        ("CELL_NONE", byte(CELL_NONE)),
        ("CELL_CONTIGUOUS", byte(CELL_CONTIGUOUS)),
        ("CELL_SEPARATED", byte(CELL_SEPARATED)),
        ("CELL_CHARACTER", byte(CELL_CHARACTER)),
        ("TEXT_BYTES", i64::try_from(TEXT_BYTES).unwrap_or(i64::MAX)),
        ("SPACE_MODE", byte(neoteletext_core::consts::MODE_G0_LEVEL_25)),
        ("SPACE", byte(neoteletext_core::consts::SPACE)),
        ("NO_SETS", byte(NO_SETS)),
        ("DEFAULT_INK", byte(DEFAULT_INK)),
        ("DEFAULT_PAPER", byte(DEFAULT_PAPER)),
        ("LAST_SIXELS", byte(LAST_SIXELS)),
        ("MAX_BLOCK_COLUMNS", i64::from(MAX_BLOCK_COLUMNS)),
        ("MAX_BLOCK_ROWS", i64::from(MAX_BLOCK_ROWS)),
    ]
}

/// A text as the cells of a block (operation `TT_BLOCK_TEXT`): for each
/// cell the engine's encoder gives the text in `language`, the triplet
/// that writes its character, [`TEXT_BYTES`] bytes a cell: the triplet's
/// mode, its data, and the designation of the sets it is read in. A
/// block's definition is an object, whose characters are X/26
/// characters, so the text is encoded as the overlay's is (section 5.8).
///
/// # Errors
/// The `RangeError` or `TypeError` the script is thrown; nothing has
/// then changed.
pub fn block_text(languages: &Languages, text: &str, language: i32) -> Result<Reply, Reply> {
    let characters = languages.overlay(neoteletext_core::consts::PACKET_FIRST_ROW, 0, text, language)?;
    Ok(Reply::Bytes(characters.iter().flat_map(|character| [character.mode, character.data, character.sets]).collect()))
}

#[cfg(test)]
mod tests;
