//! The bounds of teletext sprites (script-api.md sections 5.7 and 10.6),
//! each defined once: the engine's by its own name, the link's by the
//! name the messages give it, and the few that are this API's own.
//! Teletext's object model is surfaced as it is, so its real limits are
//! here by the standard's clauses, not rounder figures.

use neoteletext_core::consts::COLUMNS;
use protocol::script::batch::{MAX_SPRITE_COLUMN, MAX_SPRITE_HEIGHT, MAX_SPRITE_ROW, MAX_SPRITE_WIDTH};
use protocol::script::teletext::CONTROL_HANDLE_BASE;

/// The frames all the sprites of a page hold together: the engine core's
/// one frame pool of a sub-page, `MAX_POOLED_FRAMES`, by name (4,009, the
/// most one SPRITES record carries within the record frame's 8,184 bytes;
/// DEC-8017). The decoder gives the engine every sprite of a step's
/// declaration in one record and refuses the whole batch when their
/// frames would pass the pool, so the host refuses the call that would
/// pass it, naming it (DEC-8338; the limits audit's T-1).
pub use neoteletext_core::limits::MAX_POOLED_FRAMES;
/// The sprites of a page, the page script's and the channel script's
/// together, are the engine core's `MAX_SPRITES`, by name: 127 after
/// DEC-8009 item 3, the most invocations of one object type a page can
/// draw (EN 300 706 Annex A.8), which the core enforces as
/// `OBJECT_INVOCATIONS_PER_TYPE`.
pub use neoteletext_core::limits::MAX_SPRITES;
pub use neoteletext_core::limits::{FIRST_SPRITE_ROW, LAST_FRAME, LAST_LAYER, LAST_SPRITE_ROW, MAX_OBJECT_FRAMES};
pub use neoteletext_rules::limits::{KEEP_LAYER, MAX_CYCLE_PERIOD};

use super::super::limits::{MAX_CONTROLS, PLANE_ROWS};

/// `value` as a signed whole number, at compile time; a constant that did
/// not fit would fail the build here.
const fn wide(value: usize) -> i32 {
    assert!(value <= i32::MAX as usize);
    #[expect(clippy::cast_possible_truncation, clippy::cast_possible_wrap, reason = "the assertion above holds it to 31 bits")]
    let wide = value as i32;
    wide
}

/// The widest block or sprite, in cells: a row.
pub const MAX_BLOCK_COLUMNS: i32 = wide(COLUMNS);
/// The tallest block or sprite, in cells: the rows a script draws on, 1
/// to 23.
pub const MAX_BLOCK_ROWS: i32 = wide(PLANE_ROWS);
/// The most frames of a sprite, as a host call's whole number.
pub const MAX_FRAMES: i32 = wide(MAX_OBJECT_FRAMES);
/// The farthest column of a sprite's origin, either way (the `SPRITES`
/// record, ANIM-7).
pub const SPRITE_COLUMN_REACH: i32 = MAX_SPRITE_COLUMN as i32;
/// The farthest row of a sprite's origin, either way.
pub const SPRITE_ROW_REACH: i32 = MAX_SPRITE_ROW as i32;
/// The first layer a sprite may be in: layer 0 is the page itself
/// (ANIM-12).
pub const FIRST_SPRITE_LAYER: i32 = 1;
/// The last layer, the overlay's: the only one the channel context's
/// sprites may be in (section 3.1).
pub const LAST_SPRITE_LAYER: i32 = LAST_LAYER as i32;
/// The greatest sprite number, which is its handle: sixteen bits, below
/// every control's handle.
pub const MAX_SPRITE_NUMBER: u16 = u16::MAX;
/// The bytes of one cell of a block as the prelude keeps it: its kind,
/// its code, its ink, its paper, and for a character its triplet's mode
/// and the designation of its sets.
pub const CELL_BYTES: usize = 6;
/// A cell's kind, the first of its [`CELL_BYTES`]: never set, so
/// transparent.
pub const CELL_NONE: u8 = 0;
/// A contiguous mosaic; its code is the six sixels.
pub const CELL_CONTIGUOUS: u8 = 1;
/// A separated mosaic.
pub const CELL_SEPARATED: u8 = 2;
/// A character; its code, mode and sets are the triplet the engine's
/// encoder gave for it (operation `TT_BLOCK_TEXT`).
pub const CELL_CHARACTER: u8 = 3;
/// The bytes of one cell of a text, as operation `TT_BLOCK_TEXT` gives
/// it: its triplet's mode, its data and the designation of its sets.
pub const TEXT_BYTES: usize = 3;
/// The layer of a sprite that names none: the sprites' layer (ANIM-12).
pub const DEFAULT_SPRITE_LAYER: i32 = 2;
/// The greatest six-bit mosaic: bit 0 the top left sixel, bit 5 the
/// bottom right (EN 300 706 clause 15.6.1).
pub const LAST_SIXELS: u8 = 0x3F;
/// The ink of a block's cell that names none: white, which a Passive
/// object starts with (clause 13.5).
pub const DEFAULT_INK: u8 = neoteletext_core::consts::COLOUR_WHITE;
/// The paper of a block's cell that names none: black, likewise.
pub const DEFAULT_PAPER: u8 = neoteletext_core::consts::COLOUR_BLACK;
/// The most one sprite's declaration takes in a step's output: the
/// sprite with every frame. A sprite's making or changing adds the
/// declaration of every sprite as it stands, and this for each sprite it
/// makes or changes ([`super::Sprites::output_bound`]): with 127 sprites
/// of their most frames, a fixed bound of every sprite at every frame would ask
/// for half a step's output before any sprite was made (DEC-8009 item 3,
/// DEC-8017).
pub const SPRITE_DECLARED_BYTES: usize = size_of::<protocol::script::batch::Sprite>() + MAX_OBJECT_FRAMES * size_of::<protocol::script::batch::FrameRef>();
/// A character cell's designation byte when no Modified G0 and G2
/// Character Set Designation is to be written for it: a space, which
/// every set shows alike.
pub const NO_SETS: u8 = super::super::text::NO_PAGE_SET;

// A sprite's number is never a control's handle; a sprite of the tallest
// block and the widest fits the record; the labels a step may carry hold
// one for every thing; the sprites are no more than the invocations of
// one type a page can draw (Annex A.8). A step's operations have no count
// of their own: its output holds them (DEC-8009 item 1).
const _: () = assert!((MAX_SPRITE_NUMBER as i32) < CONTROL_HANDLE_BASE);
const _: () = assert!(MAX_BLOCK_ROWS <= MAX_SPRITE_HEIGHT as i32 && MAX_BLOCK_COLUMNS <= MAX_SPRITE_WIDTH as i32);
const _: () = assert!(MAX_SPRITES + MAX_CONTROLS <= protocol::script::batch::MAX_LABELS);
const _: () = assert!(MAX_SPRITES <= neoteletext_core::consts::OBJECT_INVOCATIONS_PER_TYPE as usize);
// Every frame of a sprite has a frame number: 1 to 4,083 frames, numbered
// 0 to 65,535 (DEC-8017; DEC-8346 item 3 widened both).
const _: () = assert!(MAX_OBJECT_FRAMES <= LAST_FRAME as usize + 1);
// The engine's core and its rule table agree on the animation state's
// bounds, which the host's count of them rests on; the sprites' rows are
// the rows a script draws on.
const _: () = assert!(LAST_LAYER == neoteletext_rules::limits::MAX_LAYER);
const _: () = assert!(LAST_SPRITE_ROW as usize - FIRST_SPRITE_ROW as usize + 1 == PLANE_ROWS);
const _: () = assert!(FIRST_SPRITE_LAYER <= DEFAULT_SPRITE_LAYER && DEFAULT_SPRITE_LAYER <= LAST_SPRITE_LAYER && TEXT_BYTES < CELL_BYTES);
