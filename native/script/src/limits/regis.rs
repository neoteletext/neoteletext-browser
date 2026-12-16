//! The bounds of the ReGIS API (script-api.md sections 6 and 10.6; work
//! package R1), each defined once, here, or taken by name from the
//! renderer's own limits (`regis::limits`) and the link's. What a page's
//! drawings hold is bounded by the renderer's own byte bounds, for both
//! contexts together (REQ-7743: one bound per resource, measured as
//! itself; TODO-7754 steps 3 and 6), and the renderer's state is charged
//! to `MAX_HOST_STATE_BYTES` through its `held_bytes`.

/// The screen's width and height in pixels as the API gives them,
/// default addressing x 0 to 959 and y 0 to 539 (DEC-7789 items 1 and 3;
/// script-api.md section 6.1): the renderer's own `SCREEN_WIDTH` and
/// `SCREEN_HEIGHT`, by name.
#[expect(clippy::cast_possible_wrap, reason = "the assertion below holds the screen within i16")]
pub const API_SCREEN_WIDTH: i32 = regis::SCREEN_WIDTH as i32;
/// See [`API_SCREEN_WIDTH`].
#[expect(clippy::cast_possible_wrap, reason = "the assertion below holds the screen within i16")]
pub const API_SCREEN_HEIGHT: i32 = regis::SCREEN_HEIGHT as i32;
const _: () = assert!(regis::SCREEN_WIDTH <= i16::MAX as u32);
const _: () = assert!(regis::SCREEN_HEIGHT <= i16::MAX as u32);
/// The output-map locations `outputMap.define` allocates, 8 to 14
/// (script-api.md section 6.3; DEC-7732 version 5 item 3).
pub const DEFINABLE_LOCATIONS: usize = 7;
/// The longest id of a drawing or macrograph, in bytes (`NtId`,
/// script-api.md section 3.9): `MAX_UI_ID_BYTES` by name, one bound for
/// every renderer and the components. 255 since limits audit R-10
/// (DEC-8338), from 64: the full page of `MOST_DRAWINGS` drawings with
/// ids this long was measured within `MAX_HOST_STATE_BYTES`
/// (`MEASURED_FULL_REGIS_PAGE_BYTES`). An id is the host's own, never
/// sent to the renderer.
pub const MAX_ID_BYTES: usize = crate::ui::limits::MAX_UI_ID_BYTES;
/// The entries of the ReGIS colour map (the VT340's sixteen; `S(M n(…))`,
/// the manual's chapter 2, "Output Mapping").
pub const REGIS_COLOURS: usize = 16;
/// The bytes of the renderer's drawing records, its bound on how many
/// drawings the two contexts of a page hold together (DEC-6850, by name).
pub const MAX_DRAWING_RECORD_BYTES: usize = regis::limits::MAX_DRAWING_RECORD_BYTES;
/// The bytes one drawing's record costs the renderer, with its extras.
pub const DRAWING_HELD_BYTES: usize = regis::limits::DRAWING_RECORD_BYTES + regis::limits::DRAWING_EXTRAS_BYTES;
/// The most drawings the renderer's record bytes hold: derived from
/// [`MAX_DRAWING_RECORD_BYTES`], not a count of the host's own.
pub const MOST_DRAWINGS: usize = MAX_DRAWING_RECORD_BYTES / DRAWING_HELD_BYTES;
/// The bytes of contents all of a page's drawings hold together, and so
/// the most one drawing holds (the renderer's bound, by name).
pub const MAX_DRAWING_CONTENT_BYTES: usize = regis::limits::MAX_DRAWING_CONTENT_BYTES;
/// The first and the last drawing number the host gives out
/// (`regis-v2.md`, "The D command": 1 to 65,535).
pub const FIRST_DRAWING_NUMBER: u16 = 1;
/// See [`FIRST_DRAWING_NUMBER`].
pub const LAST_DRAWING_NUMBER: u16 = regis::limits::MAX_DRAWING_NUMBER;
/// The last number the page context's drawings take; the channel
/// context's take the numbers above it, so that the two never meet and
/// neither can use up the other's.
pub const LAST_PAGE_DRAWING_NUMBER: u16 = LAST_DRAWING_NUMBER / 2;
/// The deepest a chain of parents may be (the renderer's cap, by name).
pub const MAX_DRAWING_DEPTH: usize = regis::limits::MAX_DRAWING_DEPTH;
/// The fastest paint rate (the renderer's, by name).
pub const MAX_PAINT_RATE: i32 = regis::limits::MAX_PAINT_RATE as i32;
/// What operation `RG_DRAWING` and property `PAINT_RATE` give for a paint
/// rate that is unset (section 10.2: "paint rate (−1 unset)").
pub const PAINT_RATE_UNSET: i32 = -1;
/// The layers of a picture (the renderer's, by name).
pub const LAYERS: i32 = regis::limits::LAYERS as i32;
/// The layer a drawing is in unless it says otherwise (the renderer's).
pub const DEFAULT_LAYER: i32 = regis::limits::DEFAULT_LAYER as i32;
/// The overlay layer: the only one the channel context may draw in
/// (section 3.1).
pub const OVERLAY_LAYER: i32 = LAYERS - 1;
/// The least and the greatest value of a position, a depth and a
/// coordinate inside a drawing: ReGIS's signed 16 bits (the renderer's).
pub const MIN_COORDINATE: i32 = regis::limits::MIN_COORDINATE;
/// See [`MIN_COORDINATE`].
pub const MAX_COORDINATE: i32 = regis::limits::MAX_COORDINATE;
/// The most entries of a frame list: the renderer's `MAX_FRAME_ENTRIES`,
/// by the name the specification and the limits card give it (section
/// 10.6; TODO-8127: the host refused under the teletext and NAPLPS name
/// `MAX_OBJECT_FRAMES`). Every entry is one the rule table's animation
/// operations can name, frames 0 to its `MAX_FRAME` (asserted below).
pub const MAX_FRAME_ENTRIES: usize = regis::limits::MAX_FRAME_ENTRIES;
/// The highest frame an animation operation names (the rule table's).
pub const MAX_FRAME: i32 = neoteletext_rules::limits::MAX_FRAME as i32;
/// The longest period of a cycle, in ticks (the rule table's).
pub const MAX_CYCLE_PERIOD: i32 = neoteletext_rules::limits::MAX_CYCLE_PERIOD as i32;
/// The highest forced look: 0 none, 1 hover, 2 pressed, 3 alternative
/// (the rule table's).
pub const MAX_LOOK: i32 = neoteletext_rules::limits::MAX_LOOK as i32;
// A step's animation operations are as many as its output holds
// (`MAX_BATCH_BYTES`); the count of 64 was withdrawn (DEC-8009 item 1).
/// The most drawings whose painting is watched (the link's bound, which
/// is the renderer's).
pub const MAX_WATCHED_PAINTINGS: usize = protocol::script::MAX_WATCHED_PAINTINGS;
/// The most drawings that take the wheel (the link's).
pub const MAX_WHEEL_THINGS: usize = protocol::script::batch::MAX_WHEEL_THINGS;
/// The most points of one `polyline` or `polygon`: the library's one bound.
pub use super::MAX_POINTS;
/// The most vertices one `fill` may trace (the renderer's, by name).
pub const MAX_FILL_VERTICES: usize = regis::limits::MAX_FILL_VERTICES;
/// The most characters of one text command's string: the library's one bound.
pub use super::MAX_TEXT_CHARS;
/// The largest standard character size (the manual's chapter 7, table
/// 7-3: sizes 0 to 16).
pub const MAX_TEXT_SIZE: i32 = 16;
/// The longest side of a character's display cell or unit cell, in
/// pixels (the renderer's, by name).
pub const MAX_CELL_SIDE: i32 = regis::limits::MAX_CELL_SIDE;
/// The greatest height multiplier of text (the manual's chapter 7,
/// "Height Multiplier": 1 to 256).
pub const MAX_TEXT_HEIGHT: i32 = 256;
/// The step of a string's tilt, in degrees, and the greatest tilt either
/// way (VT section 7.8: "any 45 degree increment, for a full 360
/// degrees").
pub const TILT_STEP: i64 = 45;
/// See [`TILT_STEP`].
pub const MAX_TILT: i64 = 360;
/// The standard patterns of `W(P n)` (VT table 3-1: 0 to 9).
pub const MAX_STANDARD_PATTERN: i64 = 9;
/// The greatest pattern multiplier (the renderer's, by name).
pub const MAX_PATTERN_MULTIPLIER: i32 = regis::limits::MAX_PATTERN_MULTIPLIER.cast_signed();
/// The macrographs of a page: the letters A to Z (the renderer's).
pub const MACROGRAPHS: usize = regis::limits::MACROGRAPHS;
/// The bytes all macrographs hold together (the renderer's cap, by name).
pub const MAX_MACROGRAPH_BYTES: usize = regis::limits::MAX_MACROGRAPH_BYTES;
/// The longest name `outputMap.define` takes, in bytes: the longest label,
/// `MAX_LABEL_BYTES` (255), by name, as the NAPLPS host holds its colour
/// names (limits audit R-6, 16 December 2026, DEC-8338). It was 32, this
/// work package's choice, unpublished. A name is the host's own
/// bookkeeping, never sent to the renderer, held at most once for each of
/// the seven definable locations and charged its bytes to
/// `MAX_HOST_STATE_BYTES` when defined, so 255 bytes costs at most 1,785
/// bytes a context; the label's figure gives one length for every short
/// name a script gives a thing.
pub const MAX_COLOUR_NAME_BYTES: usize = super::MAX_LABEL_BYTES;
/// The greatest hue, lightness and saturation ReGIS takes (the manual's
/// chapter 2: hue in degrees, the others in percent).
pub const MAX_HUE: i32 = 360;
/// See [`MAX_HUE`].
pub const MAX_PERCENT: i32 = 100;
/// The greatest colour a `#rrggbb` form gives: 24 bits.
pub const MAX_RGB24: i32 = 0x00FF_FFFF;

// Every drawing has a number, twice over: a number freed in a step is
// not given out again in that step, so each context's range holds all
// the drawings either context may hold, before the step and after it.
const _: () = assert!(2 * MOST_DRAWINGS < (LAST_PAGE_DRAWING_NUMBER - FIRST_DRAWING_NUMBER) as usize);
const _: () = assert!(2 * MOST_DRAWINGS < (LAST_DRAWING_NUMBER - LAST_PAGE_DRAWING_NUMBER) as usize);
// The host refuses by the renderer's own record and content bounds and
// stages no more than the renderer takes in one batch, so those three
// commit errors are not reached through the host's calls.
const _: () = assert!(MOST_DRAWINGS * DRAWING_HELD_BYTES <= MAX_DRAWING_RECORD_BYTES);
const _: () = assert!(super::MAX_BATCH_BYTES <= regis::limits::MAX_STAGED_BYTES);
// The link's bounds are the renderer's.
const _: () = assert!(MAX_WATCHED_PAINTINGS == regis::limits::MAX_WATCHED_PAINTINGS);
// A label the link carries is one the renderer takes (its string bound).
const _: () = assert!(super::MAX_LABEL_BYTES <= regis::limits::MAX_STRING_BYTES);
// Every entry of a frame list can be shown by an animation operation.
const _: () = assert!(MAX_FRAME_ENTRIES <= neoteletext_rules::limits::MAX_FRAME as usize + 1);
