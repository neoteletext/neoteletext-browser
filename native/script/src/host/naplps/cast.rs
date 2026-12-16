//! NAPLPS definitions and the cast (script-api.md sections 7.4 and 7.5;
//! work package N2, DEC-7247 item 4; its own choices are DEC-7377): what the format and NeoTeletext
//! retain beside the backdrop. **Symbols** are macros the host names,
//! written entirely in relative forms; **DRCS characters** and
//! **textures** are one-bit bitmaps a painter draws; the **cast** is the
//! actors and regions, the objects of the engine's `NAPLPS_OBJECTS` record
//! (animation.md ANIM-11), moved, shown, ordered and cycled by `ANIMATE`
//! operations the receiver applies (ANIM-6, ANIM-14). The cast is as large
//! as the renderer's memory for objects, `MAX_OBJECT_STATE_BYTES`, as the
//! renderer counts it, holds, the page's and the channel script's objects
//! together; the operations a step sends are as many as its output holds
//! (DEC-8009 items 1 and 4, and DEC-7745, which withdrew the counts of 64
//! objects, 8 of them the channel's, and 64 operations a step).
//!
//! The host keeps each definition's bytes, because a new generation
//! deletes the receiver's (RESET) and the host sends them again
//! (section 7.2), and it keeps each actor as its state stands, because a
//! record of all the objects makes the receiver forget their animation
//! state. Everything kept is bounded by a named constant and counted
//! against the container's host state (section 10.1 rule 7, TODO-7272).

use std::collections::BTreeSet;

use naplps::limits::{MAX_OBJECT_STATE_BYTES, object_state_bytes};
use neoteletext_rules::animate::{MAX_OPERATION_BYTES, Operation, OperationKind};
use neoteletext_rules::table::Target as AnimateTarget;
use protocol::script::batch::{MAX_WHEEL_THINGS, NAPLPS_OBJECT_LEAST_BYTES, NaplpsObject, NaplpsObjectKind, NaplpsObjects};
use protocol::script::{Batch, ContextId};

use super::limits::{CANVAS_HEIGHT, DEFINABLE_CODES, MAX_CYCLE_PERIOD, MAX_OBJECT_FRAMES, MAX_REPAINT_DEFINITION_BYTES, NAPLPS_COLOURS, TEXTURE_MASKS};
use super::stream::{self, Encoder, Lengths, MacroUse, TextAttributes, Tracked};
use super::writer::Definitions;
use super::{HANDLE_KIND_SHIFT, KIND_ACTOR, KIND_DRCS, KIND_SYMBOL};
use crate::cycle::Cycle;
use crate::host::animation::{Property as Animated, Subject};
use crate::host::{Host, Ints, Payload, Reply, has_control, range, text_of, type_error};
use crate::json::{self, Fields, Path, Value};
use crate::limits::{MAX_LABEL_BYTES, MAX_POINTER_OBJECTS};
use crate::ops::Op;
use crate::ui::limits::MAX_UI_ID_BYTES;

mod animated;

const ESC: u8 = 0x1B;
/// The C1 definitions as the final byte after ESC (ANSI X3.110-1983
/// section 6.2): DEF MACRO, DEF DRCS, DEF TEXTURE and END.
const DEF_MACRO: u8 = 0x40;
const DEF_DRCS: u8 = 0x43;
const DEF_TEXTURE: u8 = 0x44;
const END: u8 = 0x45;
/// The first code a macro or a DRCS character is named by, 2/0 (section 6.2.2).
const FIRST_CODE: u8 = 0x20;
/// The byte that names programmable pattern A in DEF TEXTURE, 4/1 (section 6.2.4).
const FIRST_TEXTURE: u8 = 0x41;
/// The bits of a symbol's handle that hold its slot; those above, below
/// the kind, count the symbols the slot has held, so that the handle of a
/// symbol removed does not name the one that takes its place.
const SLOT_BITS: u32 = 8;
const SLOT_MASK: i32 = (1 << SLOT_BITS) - 1;
const COUNT_MASK: i32 = (1 << (HANDLE_KIND_SHIFT - SLOT_BITS)) - 1;
/// The kinds of object `NP_OBJECT` takes: the record's own numbers.
pub(super) const KIND_MACRO_OBJECT: i32 = 1;
pub(super) const KIND_REGION_OBJECT: i32 = 2;
/// The looks an object has beside its frames: hover, pressed, alternative.
const LOOKS: usize = protocol::script::batch::LOOKS;
/// The look names (ANIM-11), in the record's order: hover, pressed, alternative.
const LOOK_NAMES: [&str; LOOKS] = ["hover", "pressed", "alternative"];
/// The longest id (script-api.md section 3.9: `MAX_ID_BYTES`, as `MAX_UI_ID_BYTES`).
pub(super) const MAX_ID_BYTES: usize = MAX_UI_ID_BYTES;
/// The dots of the display across the unit screen's width, and the lines
/// down its displayed height (script-api.md section 7.10; DEC-7716 item 1).
const DOTS_ACROSS: f64 = 960.0;
const DOTS_DOWN: f64 = 540.0;
/// The first and last layers a script's object may lie in (ANIM-12:
/// layer 0 is the stream's own picture).
const FIRST_LAYER: i32 = 1;
const LAST_LAYER: i32 = 3;
/// The raster line one past the canvas's last: where a macro that an
/// object runs starts drawing is the line above it (ANIM-11). The canvas
/// is the whole raster (DEC-7716 item 1).
const RASTER_FOOT: i32 = CANVAS_HEIGHT;

/// The bytes of one object in the step's `NAPLPS_OBJECTS` section: its
/// fixed fields (the link's `NAPLPS_OBJECT_LEAST_BYTES`), a code for each
/// frame and its label, at their lengths (ANIM-11). An object was charged
/// at its longest, 24 + 255 + 255 bytes; with up to 8,150 frames an object
/// since DEC-8346 item 4 the longest would hold a step's output to 31
/// objects, so each is charged at what it is.
fn record_bytes(actor: &Actor) -> usize {
    NAPLPS_OBJECT_LEAST_BYTES.saturating_add(actor.frames.len()).saturating_add(actor.label.len())
}

/// The most operations a step's taking adds for one object, beside the
/// script's own: restoring its animation state after a whole record, a
/// frame or its cycle's operation and its look ([`Cast::restore`]), and
/// the frame its cycle shows ([`Cast::drive`]).
const TAKEN_OPERATIONS_PER_OBJECT: usize = 3;

// The host counts an operation it holds at its size in memory, which is
// never less than the most bytes the link writes for one, so that a
// step's operations never take more of its output than was counted.
const _: () = assert!(size_of::<Operation>() >= MAX_OPERATION_BYTES);

/// An actor as the renderer would hold it, in what its memory for objects
/// counts (`naplps::limits::object_state_bytes`: an object, its frames and
/// its label at their length); the fields it does not count are left at
/// their least, since the record the receiver is sent is
/// [`Cast::record`]'s.
fn renderer_object(actor: &Actor) -> naplps::Object {
    naplps::Object {
        number: actor.number,
        kind: if actor.region { naplps::ObjectKind::Region } else { naplps::ObjectKind::Macro },
        shown: actor.shown,
        detectable: actor.detectable,
        layer: actor.layer,
        order: actor.order,
        x: actor.x,
        y: actor.y,
        width: actor.width,
        height: actor.height,
        origin_x: 0,
        origin_y: 0,
        cover: actor.cover,
        hover: 0,
        pressed: 0,
        alternative: 0,
        frames: actor.frames.iter().map(|slot| code_of(*slot)).collect(),
        label: actor.label.clone(),
    }
}

/// A symbol: a macro of the stream, the components' or the script's.
#[derive(Clone, Debug)]
struct Symbol {
    /// The context that defined it, which alone may name or call it: the
    /// 96 codes are one pool both contexts draw from (DEC-8009 item 4).
    context: ContextId,
    height: i32,
    /// The macro's contents.
    body: Vec<u8>,
    /// The scope it was made in, or 0.
    scope: i32,
    /// The script's macro this is, by id (section 7.6), or none for a
    /// component's.
    script: Option<ScriptMacro>,
}

/// A macro the script defined with `defineMacro` (section 7.6).
#[derive(Clone, Debug)]
pub(super) struct ScriptMacro {
    /// Its id.
    pub id: String,
    /// The DOMAIN lengths its contents were encoded at (section 7.2).
    pub entry: Lengths,
    /// What its contents leave.
    pub effect: stream::Effect,
    /// Whether it was defined at the power-up lengths, so an object may
    /// run it (section 7.2).
    pub default_domain: bool,
    /// How deep its calls nest, itself counted.
    pub depth: usize,
}

/// A DRCS character the script defined (section 7.6; clause 6.2.3).
#[derive(Clone, Debug)]
struct Character {
    id: String,
    /// The DOMAIN lengths and the character field in force when it was
    /// defined, which `repaint` writes again before it (the field gives
    /// the buffer its aspect).
    lengths: Lengths,
    field: Option<Tracked>,
    body: Vec<u8>,
}

/// A programmable texture mask (section 7.6; clause 6.2.4).
#[derive(Clone, Debug)]
struct Texture {
    /// The DOMAIN lengths in force, and the mask size in their steps.
    lengths: Lengths,
    size: (i64, i64),
    body: Vec<u8>,
}

/// An actor or a region, as its state stands.
#[derive(Clone, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "four facts of the record's object, each a field of its own there")]
struct Actor {
    number: u16,
    /// The script's id, or none for a component's.
    id: Option<String>,
    /// Its class (section 3.9), or none.
    class: Option<String>,
    /// Its rectangle in the unit screen, x, y, width and height, for a
    /// script's object (section 7.10); a component's is in canvas dots.
    unit: Option<[f64; 4]>,
    /// Where its macro puts the rectangle's top left, in the record's
    /// dots, for a script's object (section 7.10).
    unit_origin: (i16, i16),
    /// The macro's own point put at the rectangle's lower left, unit screen.
    origin_unit: (f64, f64),
    context: ContextId,
    scope: i32,
    region: bool,
    /// Its rectangle's top left, in canvas dots.
    x: i16,
    y: i16,
    width: u16,
    height: u16,
    /// Where in its symbols the rectangle's top left is.
    origin: (i32, i32),
    layer: u8,
    order: i8,
    shown: bool,
    detectable: bool,
    wheel: bool,
    cover: u8,
    /// The slots of its look symbols.
    looks: [Option<usize>; LOOKS],
    /// The slots of its frames' symbols.
    frames: Vec<usize>,
    label: String,
    frame: u16,
    cycle: Option<Cycle>,
    look: u8,
}

/// The page's definitions and cast.
#[derive(Clone, Debug)]
pub struct Cast {
    /// The symbols, by slot: the macro's code is 2/0 and the slot.
    symbols: Vec<Option<Symbol>>,
    /// How many symbols each slot has held.
    counts: Vec<u16>,
    /// The DRCS characters, by code from 2/0.
    drcs: Vec<Option<Character>>,
    /// The programmable masks A to D.
    textures: Vec<Option<Texture>>,
    /// Each script object as it was made, for `animation.reset`.
    originals: Vec<Actor>,
    actors: Vec<Actor>,
    next_number: u16,
    /// Every object must be sent again.
    whole: bool,
    /// The objects made or redefined since the last batch.
    changed: Vec<u16>,
    /// The operations waiting to leave.
    operations: Vec<Operation>,
    wheel_changed: bool,
}

impl Default for Cast {
    fn default() -> Self {
        Self {
            symbols: vec![None; DEFINABLE_CODES],
            counts: vec![0; DEFINABLE_CODES],
            drcs: vec![None; DEFINABLE_CODES],
            textures: vec![None; TEXTURE_MASKS],
            originals: Vec::new(),
            actors: Vec::new(),
            next_number: 1,
            whole: false,
            changed: Vec::new(),
            operations: Vec::new(),
            wheel_changed: false,
        }
    }
}

/// A slot's code: 2/0 and the slot.
pub(super) fn code_of(slot: usize) -> u8 {
    FIRST_CODE.saturating_add(u8::try_from(slot).unwrap_or(0))
}

/// The slots of the symbols `context` defined, of the one pool of
/// [`DEFINABLE_CODES`] the page and its channel script share: they belong
/// to one channel and hold one budget (DEC-8009 item 4), so the page has
/// all 96 when the channel script defines none, and neither names or calls
/// the other's.
fn pool(symbols: &[Option<Symbol>], context: ContextId) -> impl Iterator<Item = usize> + '_ {
    symbols.iter().enumerate().filter_map(move |(slot, symbol)| symbol.as_ref().is_some_and(|symbol| symbol.context == context).then_some(slot))
}

/// The first slot of the pool that holds no symbol.
fn free_slot(symbols: &[Option<Symbol>]) -> Option<usize> {
    symbols.iter().position(Option::is_none)
}

fn handle(kind: i32, rest: i32) -> i32 {
    kind.checked_shl(HANDLE_KIND_SHIFT).unwrap_or(0) | rest
}

/// The kind a handle names, and the rest of it.
fn parts(handle: i32) -> (i32, i32) {
    (handle.checked_shr(HANDLE_KIND_SHIFT).unwrap_or(0), handle & ((1 << HANDLE_KIND_SHIFT) - 1))
}

/// A definition: ESC, `definition`, `code`, the contents, ESC, END.
pub(super) fn definition(definition: u8, code: u8, body: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(&[ESC, definition, code]);
    out.extend_from_slice(body);
    out.extend_from_slice(&[ESC, END]);
}

impl Cast {
    /// Whether `slot` holds a symbol `context` defined.
    fn owns(&self, context: ContextId, slot: usize) -> bool {
        self.symbols.get(slot).and_then(Option::as_ref).is_some_and(|symbol| symbol.context == context)
    }

    /// The handle of the symbol in `slot`.
    fn symbol_handle(&self, slot: usize) -> i32 {
        let count = i32::from(self.counts.get(slot).copied().unwrap_or(0)) & COUNT_MASK;
        handle(KIND_SYMBOL, count.checked_shl(SLOT_BITS).unwrap_or(0) | (i32::try_from(slot).unwrap_or(0) & SLOT_MASK))
    }

    /// The slot of the live symbol `handle` names.
    fn symbol_slot(&self, handle: i32) -> Option<usize> {
        let (kind, rest) = parts(handle);
        let slot = usize::try_from(rest & SLOT_MASK).ok()?;
        (kind == KIND_SYMBOL && self.symbols.get(slot)?.is_some() && self.symbol_handle(slot) == handle).then_some(slot)
    }

    /// The place in the cast of `context`'s own actor or region `handle` names.
    fn own_actor(&self, context: ContextId, handle: i32) -> Result<usize, Reply> {
        let (kind, number) = parts(handle);
        self.actors
            .iter()
            .position(|actor| kind == KIND_ACTOR && i32::from(actor.number) == number && actor.context == context)
            .ok_or_else(|| type_error("no such actor or region"))
    }

    /// Whether `handle` names a thing of `context`'s: an actor or a region.
    pub(super) fn is_thing(&self, context: ContextId, handle: i32) -> bool {
        self.own_actor(context, handle).is_ok()
    }

    /// The bytes of every symbol's contents.
    fn symbol_bytes(&self) -> usize {
        self.symbols.iter().flatten().fold(0_usize, |sum, symbol| sum.saturating_add(symbol.body.len()))
    }

    /// The bytes of the definitions a repaint sends again: every symbol's
    /// body and every DRCS character's and texture's contents.
    fn definition_bytes(&self) -> usize {
        self.symbol_bytes().saturating_add(self.pattern_bytes())
    }

    /// Room for a definition of `bytes` in place of one of `replaced`
    /// within [`MAX_REPAINT_DEFINITION_BYTES`], or the `RangeError`.
    fn definition_room(&self, replaced: usize, bytes: usize) -> Result<(), Reply> {
        if self.definition_bytes().saturating_sub(replaced).saturating_add(bytes) > MAX_REPAINT_DEFINITION_BYTES {
            return Err(range(
                "MAX_REPAINT_DEFINITION_BYTES",
                &format!(
                    "the page's macros, DRCS characters and textures together are at most {MAX_REPAINT_DEFINITION_BYTES} bytes, which a repaint sends again in one step's output"
                ),
            ));
        }
        Ok(())
    }

    /// The room left for the DRCS character `id` at `code`: what its
    /// contents may be in bytes beside every other definition.
    pub(super) fn character_room(&self, id: &str, code: u8) -> usize {
        let old = self
            .drcs
            .get(usize::from(code.saturating_sub(FIRST_CODE)))
            .and_then(Option::as_ref)
            .map_or(0, |held| held.body.len().saturating_add(held.id.len()));
        MAX_REPAINT_DEFINITION_BYTES.saturating_sub(self.definition_bytes().saturating_sub(old)).saturating_sub(id.len())
    }

    /// The room left for texture `index`'s contents beside every other
    /// definition.
    pub(super) fn texture_room(&self, index: usize) -> usize {
        let old = self.textures.get(index).and_then(Option::as_ref).map_or(0, |held| held.body.len());
        MAX_REPAINT_DEFINITION_BYTES.saturating_sub(self.definition_bytes().saturating_sub(old))
    }

    /// The bytes of every DRCS character's and texture's contents.
    fn pattern_bytes(&self) -> usize {
        let drcs = self.drcs.iter().flatten().fold(0_usize, |sum, character| sum.saturating_add(character.body.len()).saturating_add(character.id.len()));
        self.textures.iter().flatten().fold(drcs, |sum, texture| sum.saturating_add(texture.body.len()))
    }

    /// The bytes held.
    pub(super) fn state_bytes(&self) -> usize {
        let actors = self.actors.iter().fold(0_usize, |sum, actor| {
            sum.saturating_add(size_of::<Actor>()).saturating_add(actor.label.len()).saturating_add(actor.frames.len().saturating_mul(size_of::<usize>()))
        });
        self.symbol_bytes()
            .saturating_add(self.pattern_bytes())
            .saturating_add(self.symbols.len().saturating_mul(size_of::<Option<Symbol>>()))
            .saturating_add(self.drcs.len().saturating_mul(size_of::<Option<Character>>()))
            .saturating_add(self.textures.len().saturating_mul(size_of::<Option<Texture>>()))
            .saturating_add(self.originals.len().saturating_mul(size_of::<Actor>()))
            .saturating_add(actors)
            .saturating_add(self.staged_bytes())
    }

    /// The bytes waiting for the step's batch, beside the stream's: the
    /// operations, and the objects' record when one is owed, each object
    /// at the most its record takes; and the operations taking the step
    /// may add for each object, which no count holds back to a later step.
    pub(super) fn staged_bytes(&self) -> usize {
        self.staged_after(&[])
    }

    /// The bytes [`Self::staged_bytes`] would be with `changed` in place
    /// of the actors of the same numbers, or added, and changed: what a
    /// call that changes them must find room for in the step's output.
    /// The operations, the objects' section (every object when the whole
    /// set is owed or more than one changed, else the one changed) and the
    /// operations taking may add for each object.
    fn staged_after(&self, changed: &[Actor]) -> usize {
        let replaced = |number: u16| changed.iter().any(|actor| actor.number == number);
        let kept = self.actors.iter().filter(|actor| !replaced(actor.number));
        let mut numbers: Vec<u16> = self.changed.iter().copied().chain(changed.iter().map(|actor| actor.number)).collect();
        numbers.sort_unstable();
        numbers.dedup();
        let objects = if self.whole || numbers.len() > 1 {
            kept.clone().chain(changed).map(record_bytes).fold(0, usize::saturating_add)
        } else {
            kept.clone().chain(changed).filter(|actor| numbers.contains(&actor.number)).map(record_bytes).fold(0, usize::saturating_add)
        };
        let count = kept.count().saturating_add(changed.len());
        let taken = count.saturating_mul(TAKEN_OPERATIONS_PER_OBJECT).saturating_mul(MAX_OPERATION_BYTES);
        self.operations.len().saturating_mul(size_of::<Operation>()).saturating_add(objects).saturating_add(taken)
    }

    /// Room in the renderer's memory for objects (`MAX_OBJECT_STATE_BYTES`,
    /// as the renderer counts it) for the cast with `changed` in place of
    /// the objects of the same numbers, or added: the page's and the
    /// channel script's objects together, since the receiver holds them in
    /// one record (DEC-7745; DEC-8009 item 4). A record past it the renderer
    /// refuses whole, so the script is told here instead.
    fn object_room(&self, changed: &[Actor]) -> Result<(), Reply> {
        let replaced: BTreeSet<u16> = changed.iter().map(|actor| actor.number).collect();
        let objects: Vec<naplps::Object> = self.actors.iter().filter(|actor| !replaced.contains(&actor.number)).chain(changed).map(renderer_object).collect();
        if object_state_bytes(objects.iter()) > MAX_OBJECT_STATE_BYTES {
            return Err(range("MAX_OBJECT_STATE_BYTES", "the page's objects and regions, with their frames and labels, would be more than the receiver holds"));
        }
        Ok(())
    }

    /// Every definition, written again for a new generation (section
    /// 7.3, `repaint`): the receiver's RESET deleted them. Macros as DEF
    /// MACRO (what a DEFP MACRO drew belonged to the old generation); a
    /// DRCS character after DOMAIN and TEXT as they were when it was
    /// defined; a texture after DOMAIN and TEXTURE with its mask size.
    pub(super) fn resend(&self, encoder: &mut Encoder<'_>) {
        encoder.end();
        for (slot, symbol) in self.symbols.iter().enumerate() {
            if let Some(symbol) = symbol
                && !symbol.body.is_empty()
            {
                encoder.control(&[]);
                definition(DEF_MACRO, code_of(slot), &symbol.body, &mut encoder.out);
            }
        }
        for (slot, character) in self.drcs.iter().enumerate() {
            let Some(character) = character else { continue };
            encoder.lengths_to(character.lengths);
            if let Some(field) = character.field {
                let attributes = TextAttributes { field, rotation: 0, path: 0, spacing: 0, rows: 0, motion: 0 };
                encoder.write_text_attributes(attributes);
            }
            encoder.control(&[]);
            definition(DEF_DRCS, code_of(slot), &character.body, &mut encoder.out);
            encoder.state.point = Some((0, 0));
        }
        for (slot, texture) in self.textures.iter().enumerate() {
            let Some(texture) = texture else { continue };
            encoder.lengths_to(texture.lengths);
            encoder.write_texture(0, 0, false, Some(texture.size));
            encoder.control(&[]);
            definition(DEF_TEXTURE, FIRST_TEXTURE.saturating_add(u8::try_from(slot).unwrap_or(0)), &texture.body, &mut encoder.out);
            encoder.state.point = Some((0, 0));
        }
    }

    /// Every object is to be sent again (a new generation).
    pub(super) fn send_all(&mut self) {
        self.whole = !self.actors.is_empty() || self.whole;
    }

    /// An actor as the record's object: its state as it stands.
    fn record(&self, actor: &Actor) -> NaplpsObject {
        let code = |slot: &usize| code_of(*slot);
        // A macro an object runs starts at the unit screen's origin, the
        // raster's dot (0, 479), which is its symbol's lower left; the
        // dot of the symbol that is the rectangle's top left is there.
        let tall = actor.frames.first().and_then(|slot| self.symbols.get(*slot)?.as_ref()).map_or(0, |symbol| symbol.height);
        let origin = if actor.region {
            (0, 0)
        } else {
            let down = RASTER_FOOT.saturating_sub(tall).saturating_add(actor.origin.1);
            (i16::try_from(actor.origin.0).unwrap_or(0), i16::try_from(down).unwrap_or(0))
        };
        let (y, origin) = if actor.unit.is_some() {
            // A script's object is in the record's dots already (section 7.10).
            (actor.y, if actor.region { (0, 0) } else { actor.unit_origin })
        } else {
            (actor.y, origin)
        };
        NaplpsObject {
            number: actor.number,
            kind: if actor.region { NaplpsObjectKind::Region } else { NaplpsObjectKind::Macro },
            shown: actor.shown,
            detectable: actor.detectable,
            layer: actor.layer,
            order: actor.order,
            x: actor.x,
            y,
            width: actor.width,
            height: actor.height,
            origin,
            cover: actor.cover,
            looks: actor.looks.map(|look| look.as_ref().map_or(0, code)),
            frames: actor.frames.iter().map(code).collect(),
            label: actor.label.clone(),
        }
    }

    /// The operations that give an object sent again in step `tick` its
    /// frame, cycle and forced look back: the record carries the rest of
    /// its state. A cycle keeps its phase ([`Cycle::forgotten`]).
    fn restore(actor: &mut Actor, tick: u64, out: &mut Vec<Operation>) {
        let target = AnimateTarget::object(actor.number);
        match &mut actor.cycle {
            Some(cycle) => out.extend(cycle.forgotten(tick).map(|kind| Operation { target, kind })),
            None if actor.frame != 0 => out.push(Operation { target, kind: OperationKind::Frame(actor.frame) }),
            None => {}
        }
        if actor.look != 0 {
            out.push(Operation { target, kind: OperationKind::Look(actor.look) });
        }
    }

    /// The operation step `tick` sends for an actor whose cycle the host
    /// runs ([`Cycle::drive`]). A cycle that ran once to its end leaves
    /// the actor on its last frame.
    fn drive(actor: &mut Actor, tick: u64, out: &mut Vec<Operation>) {
        let Some(cycle) = &mut actor.cycle else { return };
        let driven = cycle.drive(tick);
        out.extend(driven.send.map(|kind| Operation { target: AnimateTarget::object(actor.number), kind }));
        if let Some(frame) = driven.ended {
            (actor.frame, actor.cycle) = (frame, None);
        }
    }

    /// The next tick after `tick` at which a cycle of one of `context`'s
    /// actors that the host runs has something to send.
    pub(super) fn next_drive(&self, context: ContextId, tick: u64) -> Option<u64> {
        self.actors.iter().filter(|actor| actor.context == context).filter_map(|actor| actor.cycle?.next_drive(tick)).min()
    }

    /// The frame an actor shows at tick `tick` as the host knows it: its
    /// cycle's, or its own.
    fn frame_now(actor: &Actor, tick: u64) -> u16 {
        actor.cycle.and_then(|cycle| cycle.frame_at(tick)).map_or(actor.frame, |(frame, _)| frame)
    }

    /// Moves what step `tick` changed into its batch: the objects, whole
    /// or the one that changed, then the animation operations, all of
    /// them, since each was counted against the step's output when it was
    /// asked for ([`Self::staged_bytes`]). `title` is the page's.
    pub(super) fn take_batch(&mut self, batch: &mut Batch, title: &str, tick: u64) {
        self.changed.retain(|number| self.actors.iter().any(|actor| actor.number == *number));
        self.changed.dedup();
        if self.whole || self.changed.len() > 1 {
            // A record of every object makes the receiver forget each
            // one's animation state, and the record says where each is,
            // so the operations still waiting are spent and each object's
            // frame, cycle and look are given back.
            self.operations.clear();
            for actor in &mut self.actors {
                Self::restore(actor, tick, &mut self.operations);
            }
            batch.naplps_objects =
                Some(NaplpsObjects { one: false, title: title.to_owned(), objects: self.actors.iter().map(|actor| self.record(actor)).collect() });
        } else if let Some(actor) = self.changed.first().and_then(|number| self.actors.iter_mut().find(|actor| actor.number == *number)) {
            let target = AnimateTarget::object(actor.number);
            self.operations.retain(|operation| operation.target != target);
            Self::restore(actor, tick, &mut self.operations);
            let number = actor.number;
            let objects = self.actors.iter().filter(|actor| actor.number == number).map(|actor| self.record(actor)).collect();
            batch.naplps_objects = Some(NaplpsObjects { one: true, title: String::new(), objects });
        }
        for actor in &mut self.actors {
            Self::drive(actor, tick, &mut self.operations);
        }
        self.whole = false;
        self.changed.clear();
        if !self.operations.is_empty() {
            batch.animate.get_or_insert_default().append(&mut self.operations);
        }
        if core::mem::take(&mut self.wheel_changed) {
            let wheel = self.actors.iter().filter(|actor| actor.wheel).map(|actor| handle(KIND_ACTOR, i32::from(actor.number))).collect();
            batch.watch.get_or_insert_default().wheel = Some(wheel);
        }
    }

    /// A cast of `context`'s share alone: its actors and regions as they
    /// stand and as they were made, and the symbols of its pool. The
    /// numbers and the symbols' counts go on from where they were, so no
    /// handle the context holds names another thing. Its objects are sent
    /// again with the next batch, since what the receiver holds of them
    /// may be gone with the other context's generation.
    pub(super) fn keep_only(&self, context: ContextId) -> Self {
        let mut kept = Self { counts: self.counts.clone(), next_number: self.next_number, ..Self::default() };
        for slot in pool(&self.symbols, context) {
            if let (Some(to), Some(from)) = (kept.symbols.get_mut(slot), self.symbols.get(slot)) {
                to.clone_from(from);
            }
        }
        kept.actors = self.actors.iter().filter(|actor| actor.context == context).cloned().collect();
        kept.originals = self.originals.iter().filter(|actor| actor.context == context).cloned().collect();
        kept.whole = !kept.actors.is_empty();
        kept.wheel_changed = true;
        kept
    }

    /// The handles of `context`'s actors and regions.
    pub(super) fn handles_of(&self, context: ContextId) -> Vec<i32> {
        self.actors.iter().filter(|actor| actor.context == context).map(|actor| handle(KIND_ACTOR, i32::from(actor.number))).collect()
    }

    /// Everything of `context` goes: its actors, regions and symbols.
    pub(super) fn drop_context(&mut self, context: ContextId) {
        let before = self.actors.len();
        self.actors.retain(|actor| actor.context != context);
        self.originals.retain(|actor| actor.context != context);
        self.whole |= self.actors.len() != before;
        self.wheel_changed = true;
        let owned: Vec<usize> = pool(&self.symbols, context).collect();
        for slot in owned {
            self.free_symbol(slot);
        }
    }

    fn free_symbol(&mut self, slot: usize) {
        if let Some(held) = self.symbols.get_mut(slot)
            && held.take().is_some()
            && let Some(count) = self.counts.get_mut(slot)
        {
            *count = count.wrapping_add(1);
        }
    }

    /// The renderer's memory the objects take, as it counts it: the page's
    /// and the channel script's together, one budget for both.
    fn object_bytes(&self) -> usize {
        let objects: Vec<naplps::Object> = self.actors.iter().map(renderer_object).collect();
        object_state_bytes(objects.iter())
    }

    /// Whether any actor draws with the symbol in `slot`.
    fn in_use(&self, slot: usize) -> bool {
        self.actors.iter().any(|actor| actor.frames.contains(&slot) || actor.looks.contains(&Some(slot)))
    }

    /// The NAPLPS entries of the budget report that are the cast's
    /// (section 3.7), for `context`'s share.
    pub(super) fn budget(&self, context: ContextId, report: &mut crate::host::budget::Report) {
        use crate::host::budget;
        let count = |value: usize| u64::try_from(value).unwrap_or(u64::MAX);
        // Both contexts draw on the one pool, so what is used is every
        // context's.
        let _ = context;
        let symbols = self.symbols.iter().flatten().count();
        let drcs = self.drcs.iter().flatten().count();
        let textures = self.textures.iter().flatten().count();
        let entries: [(budget::Entry, u64, u64); 5] = [
            (budget::DEFINABLE_CODES, count(symbols), count(DEFINABLE_CODES)),
            (budget::MACRO_BYTES, count(self.definition_bytes()), count(MAX_REPAINT_DEFINITION_BYTES)),
            (budget::DRCS_CODES, count(drcs), count(DEFINABLE_CODES)),
            (budget::TEXTURES, count(textures), count(TEXTURE_MASKS)),
            (budget::OBJECT_STATE_BYTES, count(self.object_bytes()), count(MAX_OBJECT_STATE_BYTES)),
        ];
        for (entry, used, limit) in entries {
            report.add(entry, used, Some(limit));
        }
    }
}

/// An object a component owns (script-api.md section 8; work package
/// U3): what the components' painter asks of the cast, in canvas dots.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct UiObject {
    /// A region, which takes the pointer; else an actor.
    pub region: bool,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub layer: u8,
    /// An actor's frames, by their symbols' slots.
    pub frames: Vec<usize>,
    pub detectable: bool,
    /// What a screen reader says for it.
    pub label: String,
    /// The period, in ticks, at which an actor cycles its frames.
    pub cycle: Option<u16>,
}

impl Cast {
    /// A symbol of the components' own, in the page context's share:
    /// its slot. The caller appends its definition to the stream.
    pub(super) fn ui_symbol(&mut self, height: i32, body: Vec<u8>) -> Result<usize, Reply> {
        let slot = free_slot(&self.symbols)
            .ok_or_else(|| range("DEFINABLE_CODES", "the page has as many symbols as it may, and a component needs one for its highlight, caret or thumb"))?;
        self.definition_room(0, body.len())?;
        if let Some(held) = self.symbols.get_mut(slot) {
            *held = Some(Symbol { context: ContextId::Page, height, body, scope: 0, script: None });
        }
        Ok(slot)
    }

    /// Frees a symbol of the components' own.
    pub(super) fn ui_free_symbol(&mut self, slot: usize) {
        self.free_symbol(slot);
    }

    /// The definition of the symbol in `slot`, as the stream carries it.
    pub(super) fn symbol_definition(&self, slot: usize, out: &mut Vec<u8>) {
        if let Some(symbol) = self.symbols.get(slot).and_then(Option::as_ref) {
            definition(DEF_MACRO, code_of(slot), &symbol.body, out);
        }
    }

    /// Makes an object of a component, or redefines the one numbered
    /// `existing`; its number. It counts against the renderer's memory for
    /// objects as a script's own actor does.
    pub(super) fn ui_object(&mut self, existing: Option<u16>, object: UiObject) -> Result<u16, Reply> {
        let place = existing.and_then(|number| self.actors.iter().position(|actor| actor.number == number));
        let narrow = |value: i32| i16::try_from(value).unwrap_or(0);
        let side = |value: i32| u16::try_from(value.max(1)).unwrap_or(1);
        let number = if let Some(actor) = place.and_then(|place| self.actors.get(place)) {
            actor.number
        } else {
            let mut number = self.next_number.max(1);
            while self.actors.iter().any(|actor| actor.number == number) {
                number = number.checked_add(1).unwrap_or(1);
            }
            self.next_number = number.checked_add(1).unwrap_or(1);
            number
        };
        let actor = Actor {
            number,
            id: None,
            class: None,
            unit: None,
            unit_origin: (0, 0),
            origin_unit: (0.0, 0.0),
            context: ContextId::Page,
            scope: 0,
            region: object.region,
            x: narrow(object.x),
            y: narrow(object.y),
            width: side(object.width),
            height: side(object.height),
            origin: (0, 0),
            layer: object.layer,
            order: 0,
            shown: true,
            detectable: object.detectable,
            wheel: false,
            cover: 0,
            looks: [None; LOOKS],
            frames: object.frames,
            label: object.label,
            frame: 0,
            cycle: object.cycle.map(|period| Cycle::new(0, 1, period, false)),
            look: 0,
        };
        self.object_room(core::slice::from_ref(&actor)).map_err(|_| {
            range(
                "MAX_OBJECT_STATE_BYTES",
                "the page's objects and regions are as many as the receiver holds, and a component needs one for each part the pointer takes, its highlight, caret or thumb",
            )
        })?;
        match place.and_then(|place| self.actors.get_mut(place)) {
            Some(held) => *held = actor,
            None => self.actors.push(actor),
        }
        self.changed.push(number);
        Ok(number)
    }

    /// Removes an object of a component.
    pub(super) fn ui_remove_object(&mut self, number: u16) {
        let before = self.actors.len();
        self.actors.retain(|actor| actor.number != number);
        self.whole |= self.actors.len() != before;
    }

    /// Moves an object of a component to a place, by an `ANIMATE`
    /// operation: nothing is painted again.
    pub(super) fn ui_move(&mut self, number: u16, x: i32, y: i32) {
        let narrow = |value: i32| i16::try_from(value).unwrap_or(0);
        let Some(actor) = self.actors.iter_mut().find(|actor| actor.number == number) else { return };
        (actor.x, actor.y) = (narrow(x), narrow(y));
        let kind = OperationKind::Move { relative: false, x: actor.x, y: actor.y };
        self.operations.push(Operation { target: AnimateTarget::object(number), kind });
    }

    /// The number of the object `handle` names, when it names one.
    pub(super) fn object_number(handle: i32) -> Option<u16> {
        protocol::script::naplps::object_number(handle)
    }
}

/// The definitions a context's painter may name: its own symbols, and
/// the page's DRCS characters and textures.
pub(super) struct Defined<'a>(pub &'a Cast, pub ContextId);

impl Definitions for Defined<'_> {
    fn symbol(&self, handle: i32) -> Option<(u8, i32)> {
        let slot = self.0.symbol_slot(handle).filter(|&slot| self.0.owns(self.1, slot))?;
        Some((code_of(slot), self.0.symbols.get(slot)?.as_ref()?.height))
    }

    fn drcs(&self, handle: i32) -> Option<u8> {
        let (kind, slot) = parts(handle);
        let slot = usize::try_from(slot).ok().filter(|slot| self.0.drcs.get(*slot).is_some_and(Option::is_some))?;
        (kind == KIND_DRCS).then(|| code_of(slot))
    }

    /// The components draw with no texture of their own; the script's are
    /// named by version 3's instructions only.
    fn texture(&self, _: i32) -> Option<(u8, i32, i32)> {
        None
    }

    fn calls(&self, code: u8) -> bool {
        let slot = usize::from(code.wrapping_sub(FIRST_CODE));
        self.0.owns(self.1, slot)
    }
}

/// A thing's id (script-api.md section 3.9, `NtId`): 1 to `MAX_ID_BYTES`
/// bytes, not starting with a full stop, which names a class.
///
/// # Errors
/// A `TypeError` or a `RangeError` naming the rule or bound.
pub(super) fn id_of<'v>(value: &'v Value, path: &Path) -> Result<&'v str, Reply> {
    let id = json::text(value, path)?;
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err(path.range("MAX_ID_BYTES", &format!("an id is 1 to {MAX_ID_BYTES} bytes")));
    }
    if id.starts_with('.') || has_control(id) {
        return Err(path.rule("script-api.md section 3.9", "an id does not start with a full stop, which names a class, and holds no control character"));
    }
    Ok(id)
}

/// A host call's JSON document.
fn parse(op: Op, call: &'static str, payload: Payload<'_>) -> Result<(Value, Path), Reply> {
    let text = text_of(op, payload)?;
    Ok((json::parse(call, text.as_bytes())?, Path::root(call)))
}

/// What a target names (section 3.9, `NtTarget`): one id, or a class
/// after a full stop.
enum Target<'t> {
    Id(&'t str),
    Class(&'t str),
}

fn target_of<'t>(text: &'t str, path: &Path) -> Result<Target<'t>, Reply> {
    if text.is_empty() || text.len() > MAX_ID_BYTES.saturating_add(1) {
        return Err(path.range("MAX_ID_BYTES", "a target is an id, or a full stop and a class"));
    }
    Ok(text.strip_prefix('.').map_or(Target::Id(text), Target::Class))
}

impl Actor {
    fn matches(&self, target: &Target<'_>) -> bool {
        match target {
            Target::Id(id) => self.id.as_deref() == Some(*id),
            // One name among the space-separated names (section 3.9).
            Target::Class(class) => !class.is_empty() && self.class.as_deref().is_some_and(|names| names.split(' ').any(|name| name == *class)),
        }
    }

    /// Its rectangle in the record's dots: left, top, right, bottom, exclusive.
    fn dots(&self) -> (i32, i32, i32, i32) {
        let (x, y) = (i32::from(self.x), i32::from(self.y));
        (x, y, x.saturating_add(i32::from(self.width)), y.saturating_add(i32::from(self.height)))
    }

    fn overlaps(&self, other: &Self) -> bool {
        let (a, b) = (self.dots(), other.dots());
        a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
    }
}

/// The definitions the stream encoder names, by id, in one context's pool.
pub(super) struct Known<'a>(pub &'a Cast, pub ContextId);

impl stream::Definitions for Known<'_> {
    fn macro_named(&self, id: &str) -> Option<MacroUse> {
        pool(&self.0.symbols, self.1).find_map(|slot| {
            let symbol = self.0.symbols.get(slot)?.as_ref()?;
            let script = symbol.script.as_ref().filter(|script| script.id == id)?;
            Some(MacroUse { code: code_of(slot), entry: script.entry, effect: script.effect.clone(), depth: script.depth })
        })
    }

    fn macro_coded(&self, code: u8) -> Option<MacroUse> {
        let slot = usize::from(code.checked_sub(FIRST_CODE)?);
        if !self.0.owns(self.1, slot) {
            return None;
        }
        let symbol = self.0.symbols.get(slot)?.as_ref()?;
        let script = symbol.script.as_ref()?;
        Some(MacroUse { code, entry: script.entry, effect: script.effect.clone(), depth: script.depth })
    }

    fn character(&self, id: &str) -> Option<u8> {
        self.0.drcs.iter().position(|character| character.as_ref().is_some_and(|character| character.id == id)).map(code_of)
    }
}

/// A rectangle of the unit screen as the record's whole dots (section
/// 7.10): left round(x × 960), top round(540 − (y + height) × 960), width
/// round(width × 960), height round(height × 960).
fn record_dots([x, y, width, height]: [f64; 4]) -> (f64, f64, f64, f64) {
    ((x * DOTS_ACROSS).round(), (DOTS_DOWN - (y + height) * DOTS_ACROSS).round(), (width * DOTS_ACROSS).round(), (height * DOTS_ACROSS).round())
}

/// A whole number of dots as the record's signed field, or a `RangeError`.
fn signed_dots(value: f64, path: &Path, what: &str) -> Result<i16, Reply> {
    if !(f64::from(i16::MIN)..=f64::from(i16::MAX)).contains(&value) {
        return Err(path.range("RASTER_WIDTH", &format!("the {what} lies too far off the display for the objects record")));
    }
    #[allow(clippy::cast_possible_truncation, reason = "a whole number within i16's range, checked above")]
    let value = value as i16;
    Ok(value)
}

/// The record's side of `dots`, 1 to `most`, or a `RangeError` naming the
/// protocol's bound.
fn side_dots(value: f64, most: u16, bound: &str, path: &Path) -> Result<u16, Reply> {
    if !(1.0..=f64::from(most)).contains(&value) {
        return Err(path.range(bound, &format!("the objects record's side is 1 to {most} dots, and this is {value}")));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a whole number from 1 to u16's range, checked above")]
    let value = value as u16;
    Ok(value)
}

impl Cast {
    /// The slot `made`'s id has in `context`'s pool, or a free one, and
    /// whether its body is unchanged (section 7.6: an unchanged DEF MACRO
    /// body sends nothing).
    pub(super) fn macro_slot(&self, context: ContextId, made: &ScriptMacro, body: &[u8], path: &Path) -> Result<(usize, bool), Reply> {
        let held = pool(&self.symbols, context)
            .find(|slot| self.symbols.get(*slot).and_then(Option::as_ref).and_then(|symbol| symbol.script.as_ref()).is_some_and(|script| script.id == made.id));
        let old = held.and_then(|slot| self.symbols.get(slot)?.as_ref()).map_or(0, |symbol| symbol.body.len());
        self.definition_room(old, body.len()).map_err(|_| {
            path.range(
                "MAX_REPAINT_DEFINITION_BYTES",
                &format!("the page's macros, DRCS characters and textures together are at most {MAX_REPAINT_DEFINITION_BYTES} bytes, which a repaint sends again in one step's output"),
            )
        })?;
        if let Some(slot) = held {
            let unchanged = self
                .symbols
                .get(slot)
                .and_then(Option::as_ref)
                .is_some_and(|symbol| symbol.body == body && symbol.script.as_ref().is_some_and(|script| script.entry == made.entry));
            return Ok((slot, unchanged));
        }
        let slot = free_slot(&self.symbols).ok_or_else(|| path.range("DEFINABLE_CODES", "every code of the macro set holds a macro"))?;
        Ok((slot, false))
    }

    /// Keeps a script's macro in `slot`. An empty body is the null
    /// definition: the id keeps its code (section 7.6).
    pub(super) fn store_macro(&mut self, context: ContextId, slot: usize, made: ScriptMacro, body: Vec<u8>) {
        if let Some(held) = self.symbols.get_mut(slot) {
            *held = Some(Symbol { context, height: 0, body, scope: 0, script: Some(made) });
        }
        // Every object drawn by it changes (section 7.6): the receiver
        // runs the new contents; the record is unchanged.
    }

    /// RESET's macro bit cleared every macro: the script's ids are
    /// forgotten (section 7.4, RESET).
    pub(super) fn clear_script_macros(&mut self) {
        for slot in 0..self.symbols.len() {
            if self.symbols.get(slot).and_then(Option::as_ref).is_some_and(|symbol| symbol.script.is_some()) {
                self.free_symbol(slot);
            }
        }
    }

    /// The components' own macros, defined again after a RESET cleared
    /// them.
    pub(super) fn component_definitions(&self, out: &mut Vec<u8>) {
        for (slot, symbol) in self.symbols.iter().enumerate() {
            if let Some(symbol) = symbol
                && symbol.script.is_none()
            {
                definition(DEF_MACRO, code_of(slot), &symbol.body, out);
            }
        }
    }

    /// RESET's DRCS bit cleared every character: their ids are forgotten.
    pub(super) fn clear_characters(&mut self) {
        self.drcs.iter_mut().for_each(|character| *character = None);
    }

    /// The code `id`'s character has, or the first free one.
    pub(super) fn character_code(&self, id: &str) -> Option<u8> {
        let held = self.drcs.iter().position(|character| character.as_ref().is_some_and(|character| character.id == id));
        held.or_else(|| self.drcs.iter().position(Option::is_none)).map(code_of)
    }

    /// Frees `id`'s character: an empty definition (clause 5.6).
    pub(super) fn free_character(&mut self, id: &str) {
        for character in &mut self.drcs {
            if character.as_ref().is_some_and(|character| character.id == id) {
                *character = None;
            }
        }
    }

    /// Keeps a DRCS character for `repaint`.
    pub(super) fn keep_character(&mut self, id: &str, code: u8, lengths: Lengths, field: Option<Tracked>, body: Vec<u8>) {
        if let Some(slot) = self.drcs.get_mut(usize::from(code.saturating_sub(FIRST_CODE))) {
            *slot = Some(Character { id: id.to_owned(), lengths, field, body });
        }
    }

    /// Keeps a programmable mask for `repaint`.
    pub(super) fn keep_texture(&mut self, index: usize, lengths: Lengths, size: (i64, i64), body: Vec<u8>) {
        if let Some(slot) = self.textures.get_mut(index) {
            *slot = Some(Texture { lengths, size, body });
        }
    }

    /// The slot of `context`'s script macro `id` that an object may run:
    /// one defined at the power-up lengths (section 7.2).
    fn object_macro(&self, context: ContextId, id: &str, path: &Path) -> Result<usize, Reply> {
        let slot = pool(&self.symbols, context)
            .find(|slot| self.symbols.get(*slot).and_then(Option::as_ref).and_then(|symbol| symbol.script.as_ref()).is_some_and(|script| script.id == id))
            .ok_or_else(|| path.type_error(&format!("no macro has the id {}; defineMacro makes one", json::quote(id))))?;
        let default = self.symbols.get(slot).and_then(Option::as_ref).and_then(|symbol| symbol.script.as_ref()).is_some_and(|script| script.default_domain);
        if !default {
            return Err(path.rule(
                &format!("{} clauses 5.3.2.2 and 6.2.2", stream::STANDARD),
                "an object runs its macros in the power-up state, and this macro was defined with other DOMAIN lengths (script-api.md section 7.2)",
            ));
        }
        Ok(slot)
    }

    /// The place of `context`'s object `id`.
    fn object_place(&self, context: ContextId, id: &str) -> Option<usize> {
        self.actors.iter().position(|actor| actor.context == context && actor.id.as_deref() == Some(id))
    }

    /// Reads an object's or a region's fields into `actor`, each one given
    /// replacing the actor's (section 7.10); `whole` when every required
    /// field must be given (`object`, `region`) rather than some (`set`).
    /// Whether the objects record, with `changed` in place of the objects
    /// of the same numbers, has at most [`MAX_WHEEL_THINGS`] that take the
    /// wheel: the most a batch's watch section carries.
    fn wheel_room(&self, changed: &[Actor]) -> Result<(), Reply> {
        let kept = self.actors.iter().filter(|actor| actor.wheel && !changed.iter().any(|other| other.number == actor.number)).count();
        let wheels = kept.saturating_add(changed.iter().filter(|actor| actor.wheel).count());
        if wheels > MAX_WHEEL_THINGS {
            return Err(range("MAX_WHEEL_THINGS", &format!("at most {MAX_WHEEL_THINGS} objects and regions take the wheel")));
        }
        Ok(())
    }

    #[expect(clippy::too_many_lines, reason = "one closed object's fields, each read in turn as the schema lists them")]
    fn read_fields(&self, context: ContextId, actor: &mut Actor, value: &Value, path: &Path, whole: bool) -> Result<(), Reply> {
        let mut fields = Fields::of(value, path)?;
        let mut rectangle = actor.unit.unwrap_or([0.0; 4]);
        let mut origin_unit: Option<(f64, f64)> = None;
        for (index, name) in ["x", "y", "width", "height"].iter().enumerate() {
            let given = if whole { Some(fields.required(name)?) } else { fields.optional(name) };
            if let Some((value, path)) = given {
                let number = match value {
                    Value::Number(number) if number.is_finite() => *number,
                    _ => return Err(path.expected("a number", value)),
                };
                if index >= 2 && number <= 0.0 {
                    return Err(path.range("RASTER_WIDTH", "a width or height is more than 0"));
                }
                if let Some(slot) = rectangle.get_mut(index) {
                    *slot = number;
                }
            }
        }
        if let Some((value, path)) = fields.optional("layer") {
            actor.layer = u8::try_from(json::integer(value, &path, i64::from(FIRST_LAYER), i64::from(LAST_LAYER), "ANIM-12 (layers 1 to 3)")?).unwrap_or(1);
        }
        if let Some((value, path)) = fields.optional("order") {
            actor.order = i8::try_from(json::integer(value, &path, i64::from(i8::MIN), i64::from(i8::MAX), "ANIM-6 (order -128 to 127)")?).unwrap_or(0);
        }
        if let Some((value, path)) = fields.optional("shown") {
            actor.shown = json::boolean(value, &path)?;
        }
        if let Some((value, path)) = fields.optional("detectable") {
            actor.detectable = json::boolean(value, &path)?;
        }
        if let Some((value, path)) = fields.optional("wheel") {
            actor.wheel = json::boolean(value, &path)?;
        }
        for (look, name) in LOOK_NAMES.iter().enumerate() {
            if let Some((value, path)) = fields.optional(name) {
                let slot = match value {
                    Value::Null => None,
                    _ => Some(self.object_macro(context, id_of(value, &path)?, &path)?),
                };
                if let Some(held) = actor.looks.get_mut(look) {
                    *held = slot;
                }
            }
        }
        if let Some((value, path)) = fields.optional("label") {
            actor.label = if matches!(value, Value::Null) {
                String::new()
            } else {
                let label = json::text(value, &path)?;
                if label.len() > MAX_LABEL_BYTES {
                    return Err(path.range("MAX_LABEL_BYTES", &format!("a label is at most {MAX_LABEL_BYTES} bytes")));
                }
                label.to_owned()
            };
        }
        if let Some((value, path)) = fields.optional("class") {
            let class = json::text(value, &path)?;
            if class.is_empty() || class.len() > MAX_ID_BYTES || has_control(class) {
                return Err(path.range("MAX_ID_BYTES", "a class is 1 to MAX_ID_BYTES bytes with no control character"));
            }
            actor.class = Some(class.to_owned());
        }
        if actor.region {
            let given = if whole { Some(fields.required("cover")?) } else { fields.optional("cover") };
            if let Some((value, path)) = given {
                actor.cover =
                    u8::try_from(json::integer(value, &path, 0, i64::from(NAPLPS_COLOURS).saturating_sub(1), "DEC-5767 (16 colour-map entries)")?).unwrap_or(0);
            }
            fields.finish(&[
                "x",
                "y",
                "width",
                "height",
                "layer",
                "order",
                "shown",
                "detectable",
                "hover",
                "pressed",
                "alternative",
                "label",
                "class",
                "wheel",
                "cover",
            ])?;
        } else {
            let given = if whole { Some(fields.required("frames")?) } else { fields.optional("frames") };
            if let Some((value, path)) = given {
                let items = json::list(value, &path)?;
                if items.is_empty() || items.len() > MAX_OBJECT_FRAMES {
                    return Err(path.range("MAX_OBJECT_FRAMES", &format!("an object has 1 to {MAX_OBJECT_FRAMES} frames")));
                }
                actor.frames = items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| {
                        let at = path.item(index);
                        self.object_macro(context, id_of(item, &at)?, &at)
                    })
                    .collect::<Result<_, Reply>>()?;
                actor.frame = 0;
                actor.cycle = None;
            }
            let mut origin = actor.unit_origin_unit();
            for (index, name) in ["originX", "originY"].iter().enumerate() {
                if let Some((value, path)) = fields.optional(name) {
                    let number = match value {
                        Value::Number(number) if number.is_finite() => *number,
                        _ => return Err(path.expected("a number", value)),
                    };
                    if index == 0 {
                        origin.0 = number;
                    } else {
                        origin.1 = number;
                    }
                    origin_unit = Some(origin);
                }
            }
            fields.finish(&[
                "x",
                "y",
                "width",
                "height",
                "layer",
                "order",
                "shown",
                "detectable",
                "hover",
                "pressed",
                "alternative",
                "label",
                "class",
                "wheel",
                "frames",
                "originX",
                "originY",
            ])?;
        }
        // The record's dots (section 7.10), within the protocol's bounds.
        let (left, top, width, height) = record_dots(rectangle);
        actor.x = signed_dots(left, path, "left edge")?;
        actor.y = signed_dots(top, path, "top edge")?;
        actor.width = side_dots(width, protocol::script::batch::RASTER_WIDTH, "RASTER_WIDTH", path)?;
        actor.height = side_dots(height, protocol::script::batch::RASTER_HEIGHT, "RASTER_HEIGHT", path)?;
        actor.unit = Some(rectangle);
        if let Some((x, y)) = origin_unit.or_else(|| actor.unit.map(|_| actor.unit_origin_unit())) {
            // The macro's own point (x, y) lies at the rectangle's lower
            // left, so the dot of the macro at the rectangle's top left is
            // (x, y + height) in the macro's own unit screen.
            let [_, _, width, height] = rectangle;
            let (origin_left, origin_top, _, _) = record_dots([x, y, width, height]);
            actor.unit_origin = (signed_dots(origin_left, path, "origin")?, signed_dots(origin_top, path, "origin")?);
            actor.origin_unit = (x, y);
        }
        Ok(())
    }
}

impl Actor {
    /// The macro point an object puts at its rectangle's lower left.
    const fn unit_origin_unit(&self) -> (f64, f64) {
        self.origin_unit
    }
}

impl Host {
    /// The objects record's operations (section 7.10, 7.11): 308, 310,
    /// 311, 313, 317, 318 and 319.
    pub(super) fn naplps_object_operation(&mut self, context: ContextId, op: Op, ints: &Ints<'_>, payload: Payload<'_>) -> Result<Reply, Reply> {
        match op {
            Op::NP_OBJECT => {
                let [kind] = ints.exactly()?;
                let call = if kind == KIND_REGION_OBJECT { "nt.naplps.region" } else { "nt.naplps.object" };
                let (value, path) = parse(op, call, payload)?;
                self.naplps_object(context, kind, &value, &path)
            }
            Op::NP_ANIMATE => {
                let [] = ints.exactly()?;
                let (value, path) = parse(op, "nt.naplps.animation", payload)?;
                self.naplps_animate(context, &value, &path)
            }
            Op::NP_REMOVE => {
                let [] = ints.exactly()?;
                let path = Path::root("nt.naplps.remove");
                let target = target_of(text_of(op, payload)?, &path)?;
                let cast = &mut self.naplps.cast;
                let before = cast.actors.len();
                let gone: Vec<u16> = cast.actors.iter().filter(|actor| actor.context == context && actor.matches(&target)).map(|actor| actor.number).collect();
                cast.actors.retain(|actor| !gone.contains(&actor.number));
                cast.originals.retain(|actor| !gone.contains(&actor.number));
                cast.whole |= cast.actors.len() != before;
                cast.wheel_changed = true;
                Ok(Reply::Int(i32::try_from(gone.len()).unwrap_or(i32::MAX)))
            }
            Op::NP_SET => {
                let [] = ints.exactly()?;
                let (value, path) = parse(op, "nt.naplps.set", payload)?;
                self.naplps_set(context, &value, &path)
            }
            Op::NP_ANIMATION_START => {
                let [] = ints.exactly()?;
                let (value, path) = parse(op, "nt.naplps.animate", payload)?;
                self.naplps_animation_start(context, &value, &path)
            }
            Op::NP_BOUNDS => {
                let [] = ints.exactly()?;
                let path = Path::root("nt.naplps.bounds");
                let id = text_of(op, payload)?;
                let place = self
                    .naplps
                    .cast
                    .object_place(context, id)
                    .ok_or_else(|| path.type_error(&format!("no object or region has the id {}", json::quote(id))))?;
                let actor = self.naplps.cast.actors.get(place).ok_or_else(|| type_error("no such object"))?;
                Ok(Reply::Text(match (actor.shown, actor.unit) {
                    (true, Some([x, y, width, height])) => format!("{{\"x\":{x},\"y\":{y},\"width\":{width},\"height\":{height}}}"),
                    _ => "null".to_owned(),
                }))
            }
            Op::NP_OVERLAPS => {
                let [] = ints.exactly()?;
                let (value, path) = parse(op, "nt.naplps.overlaps", payload)?;
                let mut fields = Fields::of(&value, &path)?;
                let (a, a_path) = fields.required("a")?;
                let (b, b_path) = fields.required("b")?;
                fields.finish(&["a", "b"])?;
                let cast = &self.naplps.cast;
                let find = |value: &Value, path: &Path| -> Result<&Actor, Reply> {
                    let id = id_of(value, path)?;
                    cast.object_place(context, id).and_then(|place| cast.actors.get(place)).ok_or_else(|| path.type_error("no object or region has the id"))
                };
                let (a, b) = (find(a, &a_path)?, find(b, &b_path)?);
                Ok(Reply::Int(i32::from(a.shown && b.shown && a.overlaps(b))))
            }
            Op::NP_HITS => {
                let [] = ints.exactly()?;
                let (value, path) = parse(op, "nt.naplps.hits", payload)?;
                let mut fields = Fields::of(&value, &path)?;
                let (id, id_path) = fields.required("id")?;
                let id = id_of(id, &id_path)?;
                let (target, target_path) = fields.required("target")?;
                let target = target_of(json::text(target, &target_path)?, &target_path)?;
                fields.finish(&["id", "target"])?;
                let cast = &self.naplps.cast;
                let one = cast
                    .object_place(context, id)
                    .and_then(|place| cast.actors.get(place))
                    .ok_or_else(|| id_path.type_error("no object or region has the id"))?;
                let mut hits: Vec<&Actor> = cast
                    .actors
                    .iter()
                    .filter(|actor| actor.context == context && actor.number != one.number && actor.shown && actor.matches(&target) && one.overlaps(actor))
                    .collect();
                // Topmost first: the higher layer, then the higher order,
                // then the later made (ANIM-12).
                hits.sort_by_key(|actor| core::cmp::Reverse((actor.layer, actor.order, actor.number)));
                let ids: Vec<String> = hits.iter().take(MAX_POINTER_OBJECTS).filter_map(|actor| actor.id.as_deref()).map(json::quote).collect();
                Ok(Reply::Text(format!("[{}]", ids.join(","))))
            }
            _ => Err(type_error("no such NAPLPS object operation")),
        }
    }

    /// `object` and `region` (section 7.10): made, or replaced whole; its
    /// handle, which the prelude keeps for pointer events.
    fn naplps_object(&mut self, context: ContextId, kind: i32, value: &Value, path: &Path) -> Result<Reply, Reply> {
        let region = match kind {
            KIND_MACRO_OBJECT => false,
            KIND_REGION_OBJECT => true,
            _ => return Err(type_error("an object's kind is 1, a macro object, or 2, a region")),
        };
        let mut fields = Fields::of(value, path)?;
        let (id, id_path) = fields.required("id")?;
        let id = id_of(id, &id_path)?.to_owned();
        let member = if region { "region" } else { "object" };
        let (body, body_path) = fields.required(member)?;
        fields.finish(&["id", member])?;
        let cast = &self.naplps.cast;
        let place = cast.object_place(context, &id);
        let number = if let Some(actor) = place.and_then(|place| cast.actors.get(place)) {
            actor.number
        } else {
            let mut number = cast.next_number.max(1);
            while cast.actors.iter().any(|actor| actor.number == number) {
                number = number.checked_add(1).unwrap_or(1);
            }
            number
        };
        let mut actor = Actor {
            number,
            id: Some(id),
            class: None,
            unit: None,
            unit_origin: (0, 0),
            origin_unit: (0.0, 0.0),
            context,
            scope: self.scope_of(context),
            region,
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            origin: (0, 0),
            layer: u8::try_from(FIRST_LAYER).unwrap_or(1),
            order: 0,
            shown: true,
            detectable: false,
            wheel: false,
            cover: 0,
            looks: [None; LOOKS],
            frames: Vec::new(),
            label: String::new(),
            frame: 0,
            cycle: None,
            look: 0,
        };
        cast.read_fields(context, &mut actor, body, &body_path, true)?;
        cast.wheel_room(core::slice::from_ref(&actor))?;
        cast.object_room(core::slice::from_ref(&actor))?;
        let more = size_of::<Actor>().saturating_mul(2).saturating_add(actor.label.len());
        let output = cast.staged_after(core::slice::from_ref(&actor)).saturating_sub(cast.staged_bytes());
        self.room(more, output)?;
        let handle = handle(KIND_ACTOR, i32::from(number));
        let cast = &mut self.naplps.cast;
        cast.next_number = number.checked_add(1).unwrap_or(1);
        cast.wheel_changed |= actor.wheel;
        cast.originals.retain(|held| held.number != number);
        cast.originals.push(actor.clone());
        match place.and_then(|place| cast.actors.get_mut(place)) {
            Some(held) => *held = actor,
            None => cast.actors.push(actor),
        }
        cast.changed.push(number);
        // Made again whole: every value a host-run animation writes is
        // the new definition's (section 3.9, one writer a property).
        self.animation_written(&Subject::NaplpsObject { id: Box::default(), number }, &[Animated::X, Animated::Y, Animated::Shown, Animated::Frame]);
        Ok(Reply::Int(handle))
    }

    /// `set` (section 7.10): the fields given, on every object of the
    /// target; how many. Each is sent again whole.
    fn naplps_set(&mut self, context: ContextId, value: &Value, path: &Path) -> Result<Reply, Reply> {
        let mut fields = Fields::of(value, path)?;
        let (target, target_path) = fields.required("target")?;
        let target = target_of(json::text(target, &target_path)?, &target_path)?;
        let (changes, changes_path) = fields.required("changes")?;
        fields.finish(&["target", "changes"])?;
        let cast = &self.naplps.cast;
        let mut updated = Vec::new();
        for actor in cast.actors.iter().filter(|actor| actor.context == context && actor.matches(&target)) {
            let mut actor = actor.clone();
            cast.read_fields(context, &mut actor, changes, &changes_path, false)?;
            updated.push(actor);
        }
        cast.wheel_room(&updated)?;
        cast.object_room(&updated)?;
        // Every object set is sent again whole, so the step's output must
        // hold it, as a new object's is checked (DEC-8346 item 4: an
        // object's frames are no longer bounded by a one-byte count).
        let output = cast.staged_after(&updated).saturating_sub(cast.staged_bytes());
        let more =
            updated.iter().map(|actor| actor.label.len().saturating_add(actor.frames.len().saturating_mul(size_of::<usize>()))).fold(0, usize::saturating_add);
        self.room(more, output)?;
        let count = updated.len();
        let written = animated::written_by(changes);
        for actor in &updated {
            self.animation_written(&Subject::NaplpsObject { id: Box::default(), number: actor.number }, &written);
        }
        let cast = &mut self.naplps.cast;
        for actor in updated {
            cast.wheel_changed = true;
            cast.changed.push(actor.number);
            if let Some(held) = cast.actors.iter_mut().find(|held| held.number == actor.number) {
                *held = actor;
            }
        }
        Ok(Reply::Int(i32::try_from(count).unwrap_or(i32::MAX)))
    }

    /// One ANIMATE operation (section 7.11; ANIM-6), JSON
    /// `NtAnimateOperation` or `NaplpsMove`.
    #[expect(clippy::too_many_lines, reason = "one arm for each ANIMATE operation of the schema, each reading its own fields")]
    fn naplps_animate(&mut self, context: ContextId, value: &Value, path: &Path) -> Result<Reply, Reply> {
        let mut fields = Fields::of(value, path)?;
        let (operation, operation_path) = fields.required("operation")?;
        let operation = json::one_of(operation, &operation_path, &["show", "hide", "order", "frame", "cycle", "stopCycle", "look", "reset", "move"])?;
        let (id, id_path) = fields.required("id")?;
        let id = id_of(id, &id_path)?;
        let tick = self.naplps.tick;
        let cast = &self.naplps.cast;
        let place = cast.object_place(context, id).ok_or_else(|| id_path.type_error(&format!("no object or region has the id {}", json::quote(id))))?;
        let mut actor = cast.actors.get(place).cloned().ok_or_else(|| type_error("no such object"))?;
        let frame_limit = i64::try_from(actor.frames.len()).unwrap_or(0).saturating_sub(1).max(0);
        let kind = match operation {
            "show" | "hide" => {
                fields.finish(&["operation", "id"])?;
                actor.shown = operation == "show";
                Some(if actor.shown { OperationKind::Show } else { OperationKind::Hide })
            }
            "order" => {
                let (value, at) = fields.required("layer")?;
                let layer = u8::try_from(json::integer(value, &at, i64::from(FIRST_LAYER), i64::from(LAST_LAYER), "ANIM-12 (layers 1 to 3)")?).unwrap_or(1);
                let (value, at) = fields.required("order")?;
                let order = i8::try_from(json::integer(value, &at, i64::from(i8::MIN), i64::from(i8::MAX), "ANIM-6 (order -128 to 127)")?).unwrap_or(0);
                fields.finish(&["operation", "id", "layer", "order"])?;
                (actor.layer, actor.order) = (layer, order);
                Some(OperationKind::Order { layer, order })
            }
            "frame" => {
                let (value, at) = fields.required("frame")?;
                let frame = u16::try_from(json::integer(value, &at, 0, frame_limit, "MAX_OBJECT_FRAMES (a frame of the object's)")?).unwrap_or(0);
                fields.finish(&["operation", "id", "frame"])?;
                (actor.frame, actor.cycle) = (frame, None);
                Some(OperationKind::Frame(frame))
            }
            "cycle" => {
                let (value, at) = fields.required("first")?;
                let first = u16::try_from(json::integer(value, &at, 0, frame_limit, "MAX_OBJECT_FRAMES (a frame of the object's)")?).unwrap_or(0);
                let (value, at) = fields.required("last")?;
                let last = u16::try_from(json::integer(value, &at, 0, frame_limit, "MAX_OBJECT_FRAMES (a frame of the object's)")?).unwrap_or(0);
                let (value, at) = fields.required("periodTicks")?;
                let period = u16::try_from(json::integer(value, &at, 1, i64::from(MAX_CYCLE_PERIOD), "MAX_CYCLE_PERIOD")?).unwrap_or(1);
                let once = fields.optional("once").map(|(value, at)| json::boolean(value, &at)).transpose()?.unwrap_or(false);
                fields.finish(&["operation", "id", "first", "last", "periodTicks", "once"])?;
                // It leaves with this step's batch, and the receiver's
                // cycle starts at the tick after (ANIM-14).
                actor.cycle = Some(Cycle::new(first, last, period, once).sent_in(tick));
                Some(OperationKind::Cycle { first, last, period, once })
            }
            "stopCycle" => {
                fields.finish(&["operation", "id"])?;
                // The receiver keeps the frame the cycle shows at this
                // tick (ANIM-6), and so does the host, for the record
                // sent again. While the host runs the cycle the receiver
                // has none to stop, and is given that frame.
                let driven = actor.cycle.is_some_and(|cycle| cycle.driven());
                actor.frame = Cast::frame_now(&actor, tick);
                actor.cycle = None;
                Some(if driven { OperationKind::Frame(actor.frame) } else { OperationKind::StopCycle })
            }
            "look" => {
                let (value, at) = fields.required("look")?;
                let look = if matches!(value, Value::Null) {
                    0
                } else {
                    let name = json::one_of(value, &at, &LOOK_NAMES)?;
                    LOOK_NAMES.iter().position(|known| *known == name).map_or(0, |index| u8::try_from(index).unwrap_or(0).saturating_add(1))
                };
                fields.finish(&["operation", "id", "look"])?;
                actor.look = look;
                Some(OperationKind::Look(look))
            }
            "reset" => {
                fields.finish(&["operation", "id"])?;
                // Every value the script set is forgotten: the object as
                // it was made, sent again whole.
                if let Some(original) = cast.originals.iter().find(|held| held.number == actor.number) {
                    actor = original.clone();
                }
                None
            }
            _ => {
                // `NaplpsMove`: the rectangle's lower-left corner to (x, y).
                let mut corner = [0.0_f64; 2];
                for (slot, name) in corner.iter_mut().zip(["x", "y"]) {
                    let (value, at) = fields.required(name)?;
                    *slot = match value {
                        Value::Number(number) if number.is_finite() => *number,
                        _ => return Err(at.expected("a number", value)),
                    };
                }
                fields.finish(&["operation", "id", "x", "y"])?;
                let [_, _, width, height] = actor.unit.unwrap_or([0.0; 4]);
                let rectangle = [corner[0], corner[1], width, height];
                let (left, top, _, _) = record_dots(rectangle);
                actor.x = signed_dots(left, path, "left edge")?;
                actor.y = signed_dots(top, path, "top edge")?;
                actor.unit = Some(rectangle);
                Some(OperationKind::Move { relative: false, x: actor.x, y: actor.y })
            }
        };
        if kind.is_some() {
            // An operation is held to the step's output and the host's
            // state, which bound how many a step sends (DEC-8009 item 1).
            self.room(size_of::<Operation>(), size_of::<Operation>())?;
        }
        let cast = &mut self.naplps.cast;
        match kind {
            Some(kind) => {
                cast.operations.push(Operation { target: AnimateTarget::object(actor.number), kind });
            }
            None => cast.changed.push(actor.number),
        }
        let number = actor.number;
        if let Some(held) = cast.actors.get_mut(place) {
            *held = actor;
        }
        // The script's own operation is a later writer of what it changes:
        // a host-run animation of it ends (section 3.9).
        let written: &[Animated] = match kind {
            Some(OperationKind::Move { .. }) => &[Animated::X, Animated::Y],
            Some(OperationKind::Show | OperationKind::Hide) => &[Animated::Shown],
            Some(OperationKind::Frame(_) | OperationKind::Cycle { .. } | OperationKind::StopCycle) => &[Animated::Frame],
            None => &[Animated::X, Animated::Y, Animated::Shown, Animated::Frame],
            _ => &[],
        };
        self.animation_written(&Subject::NaplpsObject { id: Box::default(), number }, written);
        Ok(Reply::Undefined)
    }

    /// The scope the context is in now, which its objects are made in.
    fn scope_of(&self, context: ContextId) -> i32 {
        self.context(context).and_then(|held| held.scope_stack.last().copied()).unwrap_or(0)
    }

    /// A scope of `context` ends: the actors, regions and symbols made in
    /// it go (section 3.3). The handles of the things that went.
    pub(crate) fn naplps_scope_end(&mut self, context: ContextId, scope: i32) -> Vec<i32> {
        let cast = &mut self.naplps.cast;
        let gone: Vec<i32> = cast
            .actors
            .iter()
            .filter(|actor| actor.context == context && actor.scope == scope)
            .map(|actor| handle(KIND_ACTOR, i32::from(actor.number)))
            .collect();
        if !gone.is_empty() {
            cast.actors.retain(|actor| !(actor.context == context && actor.scope == scope));
            cast.whole = true;
            cast.wheel_changed = true;
        }
        let owned: Vec<usize> = pool(&cast.symbols, context).collect();
        for slot in owned {
            if cast.symbols.get(slot).and_then(Option::as_ref).is_some_and(|symbol| symbol.scope == scope) && !cast.in_use(slot) {
                cast.free_symbol(slot);
            }
        }
        gone
    }
}
