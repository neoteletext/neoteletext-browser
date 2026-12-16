//! Every bound of the NAPLPS API (script-api.md section 10.6), each
//! defined once: the renderer's own by its name, and the host's.

use naplps::limits::{CELL_HEIGHT, CELL_WIDTH, MASK_SIDE, MAX_PDI_BYTES, MAX_VERTICES, RASTER_HEIGHT, RASTER_WIDTH, TEXT_COLUMNS, TEXT_ROWS};

/// A renderer's `u32` as the whole number a script's argument is.
const fn whole(value: u32) -> i32 {
    assert!(value <= i32::MAX as u32);
    #[expect(clippy::cast_possible_wrap, reason = "the assertion above holds it to 31 bits")]
    let whole = value as i32;
    whole
}

/// The canvas a script draws on, in dots: the renderer's whole 960 by 540
/// raster (DEC-7716 item 1).
pub const CANVAS_WIDTH: i32 = whole(RASTER_WIDTH);
/// See [`CANVAS_WIDTH`].
pub const CANVAS_HEIGHT: i32 = whole(RASTER_HEIGHT);
/// The places a coordinate may name (DEC-7716 item 7): a canvas's width to the left of the
/// canvas and its height below it, and the rows above it that a six-byte
/// operand still reaches, so that a shape may begin or end off the
/// picture. The module's tests show that `dot_steps` holds none of these
/// to the operand's range.
pub const MIN_X: i32 = -CANVAS_WIDTH;
/// See [`MIN_X`].
pub const MAX_X: i32 = CANVAS_WIDTH - 1;
/// See [`MIN_X`]: five text rows above the canvas.
pub const MIN_Y: i32 = -5 * CELL_LINES;
/// See [`MIN_X`].
pub const MAX_Y: i32 = 2 * CANVAS_HEIGHT - 1;

/// The colour map's entries: the browser's decoder draws NAPLPS with four
/// address bits (`decoder/src/naplps.rs`, `PALETTE_BITS`).
pub const PALETTE_BITS: u8 = 4;
/// See [`PALETTE_BITS`].
pub const NAPLPS_COLOURS: i32 = 1 << PALETTE_BITS;
/// The longest name of a defined colour, in bytes: as long as an
/// object's label, the one bound on a name a script gives a NAPLPS thing
/// (DEC-8338). It was 32, a figure never measured; a name is held once
/// for each of the colour map's 16 entries and charged to the host's
/// state, so the longest names together are 16 times 255 bytes, 4,080.
pub const MAX_COLOUR_NAME_BYTES: usize = crate::limits::MAX_LABEL_BYTES;
/// The most redefinitions of one colour entry in a second (section 10.5),
/// which every renderer holds: the script library's one definition.
pub use crate::limits::MAX_COLOUR_SETS_PER_SECOND;
/// The shortest cycle of a blink that flashes (section 10.5): the script
/// library's one definition.
pub use crate::limits::MIN_BLINK_CYCLE_TENTHS;

// A callback's NAPLPS has no bound of its own (DEC-8338): it withdrew
// `NAPLPS_MAX_BYTES_PER_CALLBACK`, 65,536 bytes, a figure from the first
// prototype never measured against a cost (TODO-7754 calls it a proxy).
// What a callback's bytes cost is bounded where the cost is: the step's
// output (`MAX_BATCH_BYTES`, 256 KiB), the channel's output in a second
// (`MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND`, 1 MiB, in the decoder), the host's
// state (`MAX_HOST_STATE_BYTES`), and the renderer's drawing work, which
// the decoder measures and holds a channel's scripts to
// (`NAPLPS_DRAWING_WORK_PER_SECOND`, DEC-8009 item 2), since only drawing
// tells what bytes cost. The drawing meter replaced 262,144 bytes a
// second here and in the decoder (`NAPLPS_MAX_BYTES_PER_SECOND`).
/// The most pels of one `image` (section 10.6).
pub const NAPLPS_MAX_IMAGE_PELS: usize = 16_384;
/// The tallest `image`, in lines (DEC-7716 item 7). An image's rows are
/// stepped by a whole number of operand steps, 136 where a line is 136.53
/// (a six-byte operand's 2^17 steps of the unit over the unit's 960
/// lines), so each row drifts 1/256 of a line from its dot; the last row
/// of this many drifts 127/256, under the half that would move a row to
/// its neighbour. A dot is the same 1/960 of the unit across, so a wider
/// image is laid as strips of this many pels, each a field of its own.
pub const NAPLPS_MAX_IMAGE_HEIGHT: i32 = {
    // A six-byte operand's steps in the unit (eighteen bits, signed), and
    // the unit's lines: a line is 1/960 of the unit up (DEC-7716 item 2).
    let unit: i64 = 1 << 17;
    let lines = RASTER_WIDTH as i64;
    let row_steps = unit / lines;
    // Each row's shortfall, and half a line, in 1/960ths of a step.
    let (drift, half) = (unit - row_steps * lines, unit / 2);
    let rows = (half - 1) / drift + 1;
    assert!(rows <= i32::MAX as i64);
    #[expect(clippy::cast_possible_truncation, reason = "the assertion above holds it to 31 bits")]
    let rows = rows as i32;
    rows
};
/// The most points of a polyline: the library's one bound.
pub use crate::limits::MAX_POINTS;
/// The most vertices of a polygon (the renderer's bound, by name).
pub const MAX_POLYGON_VERTICES: usize = MAX_VERTICES;
/// The most moves of a trace: a filled trace is a polygon of a vertex for
/// each move and its start.
pub const MAX_TRACE_MOVES: usize = MAX_VERTICES - 1;
/// The most characters of one text call: the library's one bound.
pub use crate::limits::MAX_TEXT_CHARS;
/// The longest side of a texture's pattern, in dots (the renderer's
/// bound on a mask, by name).
pub const MAX_MASK_DOTS: i32 = whole(MASK_SIDE);
/// The longest one WAIT, in tenths of a second: the renderer plays every
/// WAIT whole (it withdrew its budget of WAIT ticks, `WAIT_BUDGET_TICKS`),
/// and a WAIT's tenths are the sum of its interval bytes, six bits each
/// (ANSI X3.110-1983 section 5.3.2.8), so the longest is one PDI of the
/// renderer's `MAX_PDI_BYTES`, its format byte and then intervals of the
/// most one byte holds, `MAX_TENTHS_A_BYTE` (REQ-7743 item 4).
pub const MAX_WAIT_TENTHS: i32 = {
    let tenths = (MAX_PDI_BYTES - 1) * super::stream::MAX_TENTHS_A_BYTE as usize;
    assert!(tenths <= i32::MAX as usize);
    #[expect(clippy::cast_possible_truncation, clippy::cast_possible_wrap, reason = "the assertion above holds it to 31 bits")]
    let whole = tenths as i32;
    whole
};

/// The text grid: the renderer's 80 columns of 12 dots by 27 rows of 20
/// lines (DEC-7716 item 4).
pub const GRID_COLUMNS: i32 = whole(TEXT_COLUMNS);
/// A cell's width in dots.
pub const CELL_DOTS: i32 = whole(CELL_WIDTH);
/// A cell's height in lines.
pub const CELL_LINES: i32 = whole(CELL_HEIGHT);
/// The first and last text rows of the canvas: rows 0 to 26.
pub const FIRST_TEXT_ROW: i32 = 0;
/// See [`FIRST_TEXT_ROW`].
pub const LAST_TEXT_ROW: i32 = whole(TEXT_ROWS) - 1;

const _: () = assert!(CELL_DOTS * GRID_COLUMNS == CANVAS_WIDTH && CELL_LINES * (LAST_TEXT_ROW + 1) == CANVAS_HEIGHT && LAST_TEXT_ROW == 26);
const _: () = assert!(NAPLPS_MAX_IMAGE_HEIGHT == 128);
// An image's rows of four bits a pel, each padded to a whole byte, fit one PDI.
const _: () = assert!(NAPLPS_MAX_IMAGE_PELS + NAPLPS_MAX_IMAGE_HEIGHT as usize <= MAX_PDI_BYTES);
// A polygon's operands, six bytes a vertex, fit one PDI.
const _: () = assert!(MAX_POLYGON_VERTICES * 6 < MAX_PDI_BYTES);

/// The codes a macro or a DRCS character is named by, and so the most
/// symbols and the most DRCS characters (the renderer's bound, by name).
pub const DEFINABLE_CODES: usize = naplps::limits::DEFINABLE_CODES;
/// The most bytes of every symbol's contents together, and so of one
/// symbol, DRCS character or texture: the renderer's bound on its
/// definitions, by name. The renderer withdrew its bound on one macro
/// (`MAX_MACRO_BYTES`); a definition may hold every byte the definitions
/// together may (REQ-7743, one bound per resource).
pub const MAX_ALL_MACRO_BYTES: usize = naplps::limits::MAX_ALL_MACRO_BYTES;
/// The most bytes of a script's definitions together: its macros' bodies
/// (symbols), its DRCS characters' and its textures' contents, as the host
/// keeps them to send again with each new generation (`Cast::resend`). A
/// `repaint` sends them all in its step's batch, the new generation's
/// opening, so they must fit one batch beside the picture drawn afresh:
/// half of `MAX_BATCH_BYTES`, 131,072 bytes, leaves the other half to the
/// repaint's own instructions, the components painted again and the
/// objects' record (the limits audit's N-2 and N-4, DEC-8338). The
/// renderer's own bound, `MAX_ALL_MACRO_BYTES`, was raised to 1 MiB for a
/// channel's stream (DEC-8359), which no repaint resends; held to it, a
/// script with more than one batch of definitions could never repaint
/// (its repaint refused as `MAX_BATCH_BYTES`), so a script meets this
/// bound first. It replaces the 65,536 bytes of macros and the 65,536 of
/// characters and textures the host held before the raise, the same room
/// in all, now shared as a script needs it. Measured in the test
/// `a_repaint_at_the_definitions_bound_fits_one_batch`.
pub const MAX_REPAINT_DEFINITION_BYTES: usize = crate::limits::MAX_BATCH_BYTES / 2;
const _: () = assert!(MAX_REPAINT_DEFINITION_BYTES <= MAX_ALL_MACRO_BYTES);
/// The programmable fill patterns, A to D (the renderer's bound, by name).
pub const TEXTURE_MASKS: usize = naplps::limits::TEXTURE_MASKS;
/// The memory the receiver's NAPLPS renderer holds for a page's actors and
/// regions, as it counts it (the renderer's bound, by name): the page's
/// and the channel script's objects together, one budget for both. It
/// replaced a count of 64 objects, 8 of them the channel's (DEC-7745;
/// DEC-8009 item 4), which the record's format had and no longer has.
pub const MAX_OBJECT_STATE_BYTES: usize = naplps::limits::MAX_OBJECT_STATE_BYTES;
/// The most frames of an actor: the engine's record's, by name, 8,150
/// since DEC-8346 item 4 (it was 255).
pub const MAX_OBJECT_FRAMES: usize = neoteletext_web::records::naplps_objects::MAX_OBJECT_FRAMES;
/// The last frame an object shows: the rule table's operation carries
/// frames 0 to this (by name), one less than the record's frames.
pub const MAX_FRAME: i32 = neoteletext_rules::limits::MAX_FRAME as i32;
/// The longest period of a frame cycle, in ticks (the rule table's bound, by name).
pub const MAX_CYCLE_PERIOD: i32 = neoteletext_rules::limits::MAX_CYCLE_PERIOD as i32;
// The animation operations of one step are as many as its output holds
// (`MAX_BATCH_BYTES`, at the most bytes the link writes for one): the
// count of 64 a step was withdrawn (DEC-8009 item 1).
// The channel context's shares are withdrawn, of the objects and of the
// 96 macro codes (CHANNEL_SHARE_SYMBOLS, 16): the page and its channel
// script belong to one channel and share one budget, the objects'
// MAX_OBJECT_STATE_BYTES and the format's DEFINABLE_CODES, each symbol
// held by the context that defined it (DEC-8009 item 4).
// The frames of one object are the record's; the renderer shows every
// frame the record carries.
const _: () = assert!(MAX_OBJECT_FRAMES == protocol::script::batch::MAX_NAPLPS_OBJECT_FRAMES);
// DEC-8346 item 4: frame numbers are 0 to MAX_FRAME (65,535), and an
// object has at most the frames one record carries for it (8,150), so
// the frames a record carries are within the numbers an operation can
// name, not equal to them.
const _: () = assert!(MAX_OBJECT_FRAMES <= MAX_FRAME as usize + 1 && MAX_OBJECT_FRAMES <= naplps::limits::MAX_OBJECT_FRAMES);
// The renderer derives MAX_OBJECT_STATE_BYTES from the largest objects
// record (DEC-8027); the record it measures is the engine's, which the
// decoder reads: the same body bound and the same most frames an object.
const _: () = assert!(naplps::limits::OBJECTS_RECORD_MAX_BODY_BYTES == neoteletext_web::records::naplps_objects::MAX_BYTES);
const _: () = assert!(naplps::limits::OBJECTS_RECORD_MOST_FRAMES == neoteletext_web::records::naplps_objects::MAX_OBJECT_FRAMES);
// A symbol's handle holds its slot in eight bits.
const _: () = assert!(DEFINABLE_CODES <= 256);
