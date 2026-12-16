//! Mosaic surfaces, `nt.teletext.mosaic` (script-api.md section 5.10;
//! DEC-7699 item 10's G2; TODO-7705; operations 140 to 143): a one-bit
//! pixel buffer of `columns × 2` by `rows × 3` pixels over a rectangle of
//! cells, presented as G1 block mosaics (EN 300 706 clause 15.6.1, Table
//! 47) through the cell programs' differencing.
//!
//! - **The look** is one Mosaic colour (Table 26, 1/1 to 1/7) for the whole
//!   surface, with New Background or Black Background before it when a
//!   background is given and Separated Mosaics (1/10) when asked, in the
//!   cells before each row and in `put`'s order (section 5.1). Those cells
//!   must be free when the surface is made, as `put` asks.
//! - **Ownership.** The surface owns its rectangle and those attribute
//!   cells: `put`, `codes`, `blit`, `clear`, `scroll`, the encoders'
//!   fallback and cell programs there are a `TypeError`. It may not lie on
//!   a row the sixel bitmap owns, nor meet another surface.
//! - **Drawing** (operation 141) is a surface program, an `Int32Array` read
//!   as cell programs are ([`super::program::Words`]): [`CLEAR`], [`SET`],
//!   [`LINE`], [`RECT`] and [`BITS`]. It is checked whole first: a
//!   coordinate outside the surface is a `RangeError MOSAIC_SURFACE` and
//!   nothing is clipped. A checked program cannot fail as it is applied.
//! - **Presenting** (operation 142) makes each cell's six pixels its G1 code
//!   in clause 15.6.1's bit order and writes them, and the attribute
//!   cells, through the page's plane-only change ([`super::Teletext::change_plane`]),
//!   which lays out again only rows that changed and keeps the page within
//!   `LOCAL_TRIPLETS`. It gives the cells that changed.
//! - **Removing** (operation 143) ends the surface; its cells keep what they
//!   show and are the plane's again.
//!
//! Surfaces never meet, so together they own at most the plane's cells
//! and their pixels are at most the plane's sixels, however many there
//! are: [`MAX_SURFACES`] is the most the plane holds, and the buffers held
//! are bounded by [`Surfaces::state_bytes`], counted in
//! `MAX_HOST_STATE_BYTES`. Work: a line at most the surface's width plus
//! height in pixels, a rectangle or `bits` at most its pixels (5,520), a
//! present at most 920 cells; the clock is read every
//! `GRAPHICS_CHECK_UNITS` pixels or cells ([`crate::graphics`]).

use neoteletext_core::consts::{ALPHA_BLACK, BLACK_BACKGROUND, COLOUR_BLACK, COLUMNS, MOSAIC_BIT6, MOSAIC_LOW_BITS, NEW_BACKGROUND, SPACE};
use neoteletext_picture::bitmap::{BITMAP_HEIGHT, BITMAP_WIDTH};

use super::limits::{LAST_COLOUR8, PLANE_ROWS};
use super::model::{self, PlaneCell, Rect};
use super::program::{FIRST_MOSAIC_COLOUR, LAST_MOSAIC_COLOUR, Words, located, mosaic_attributes};
use super::{NONE, Teletext, exactly, no_payload, optional, range, rect_of, type_error, within};
use crate::graphics::Clock;
use crate::host::{Payload, Reply};
use crate::ops::Op;

/// The fewest cells a surface owns: one cell of its rectangle and the one
/// attribute cell before it that holds its Mosaic colour, which every
/// surface takes (`mosaic_attributes`, Table 26's 1/1 to 1/7).
const LEAST_SURFACE_CELLS: usize = 2;
/// `MAX_SURFACES`: the mosaic surfaces of a page context, the most the
/// plane holds. Surfaces never meet (section 5.10), so the plane's 920
/// cells (rows 1 to 23 of forty columns) hold at most 920 / 2 = 460 of the
/// smallest, a cell and its attribute cell; their pixels together are at
/// most the plane's 5,520 sixels, so the count costs only each surface's
/// own fixed bytes ([`Surfaces::state_bytes`]). It replaced the starting
/// value 8 (DEC-7699 item 10's G2) under DEC-8338, the limits audit's
/// T-3. Measured on 16 December 2026 (chunko, release build, the unit
/// test `the_plane_holds_its_most_surfaces`): 460 surfaces made and
/// presented blank in 1.06 ms, a pixel drawn in each in 0.16 ms and all
/// presented again in 0.80 ms (26, 3.3 and 9.9 ms in a debug build).
/// Their bound in the host state is 73,768 bytes.
pub const MAX_SURFACES: usize = PLANE_ROWS * COLUMNS / LEAST_SURFACE_CELLS;
const _: () = assert!(MAX_SURFACES == 460);
// A handle is the slot and its generation, which must fit a whole number.
const _: () = assert!((u16::MAX as usize + 1) * MAX_SURFACES < i32::MAX as usize);

/// Sixels across a cell: the plane's sixels over its forty columns (clause
/// 15.6.1, two by three a cell).
pub const SIXELS_ACROSS: usize = BITMAP_WIDTH / COLUMNS;
/// Sixels down a cell: the plane's sixels over its rows.
pub const SIXELS_DOWN: usize = BITMAP_HEIGHT / PLANE_ROWS;
const _: () = assert!(SIXELS_ACROSS == 2 && SIXELS_DOWN == 3);

/// A cell's six sixels as a pattern, bit 0 the top left to bit 5 the
/// bottom right, left to right then top to bottom (clause 15.6.1, as
/// `block.sixels` takes them, section 5.4): the top row's two.
pub const SIXELS_BOX_TOP: u8 = 0b00_0011;
/// The bottom row's two sixels.
pub const SIXELS_BOX_BOTTOM: u8 = 0b11_0000;
/// The left column's three sixels.
pub const SIXELS_BOX_LEFT: u8 = 0b01_0101;
/// The right column's three sixels.
pub const SIXELS_BOX_RIGHT: u8 = 0b10_1010;
/// Sixel 5, the bottom right, which Table 47 carries in the code's bit 7
/// (value [`MOSAIC_BIT6`], 0x40) rather than its bit 6: the code's 0x20 is
/// always set for a block mosaic.
const SIXEL_BOTTOM_RIGHT: u8 = 1 << 5;

/// The G1 block mosaic code (Table 47) of a pattern of six sixels: sixels
/// 0 to 4 are the code's low five bits, sixel 5 its 0x40, and 0x20 is
/// always set, so the codes are 2/0 to 3/15 and 6/0 to 7/15.
#[must_use]
pub const fn mosaic_code(pattern: u8) -> u8 {
    let high = if pattern & SIXEL_BOTTOM_RIGHT != 0 { MOSAIC_BIT6 } else { 0 };
    SPACE | (pattern & MOSAIC_LOW_BITS) | high
}

/// CLEAR: every pixel off.
pub const CLEAR: i32 = 1;
/// SET: x, y, on (0 or 1).
pub const SET: i32 = 2;
/// LINE: x0, y0, x1, y1; the pixels on, both ends included.
pub const LINE: i32 = 3;
/// RECT: x, y, width, height, fill (0 an outline one pixel thick, 1
/// filled); the pixels on.
pub const RECT: i32 = 4;
/// BITS: x, y, width, height, then `height × ceil(width / 8)` bytes, rows
/// from the top, each row starting on a new byte, most significant bit
/// first; each bit sets its pixel on or off.
pub const BITS: i32 = 5;

/// The pixels a byte of a BITS image holds.
const BITS_PER_BYTE: usize = 8;
/// A BITS row's first pixel: its byte's most significant bit (section
/// 5.10).
const FIRST_PIXEL_BIT: u8 = 0x80;

/// The numbers the prelude's surfaces share with this file, in its table
/// `TT`.
#[must_use]
pub fn prelude_numbers() -> Vec<(&'static str, i64)> {
    let count = |value: usize| i64::try_from(value).unwrap_or(i64::MAX);
    vec![
        ("SURFACE_CLEAR", i64::from(CLEAR)),
        ("SURFACE_SET", i64::from(SET)),
        ("SURFACE_LINE", i64::from(LINE)),
        ("SURFACE_RECT", i64::from(RECT)),
        ("SURFACE_BITS", i64::from(BITS)),
        ("SIXELS_ACROSS", count(SIXELS_ACROSS)),
        ("SIXELS_DOWN", count(SIXELS_DOWN)),
        ("LIMIT_maxSurfaces", count(MAX_SURFACES)),
    ]
}

/// One surface.
#[derive(Debug)]
struct Surface {
    /// Its cells.
    rect: Rect,
    /// The codes in the cells before each row, in order.
    attributes: Vec<u8>,
    /// Pixels across and down.
    width: usize,
    height: usize,
    /// One a pixel, row by row from the top left: on or off.
    pixels: Vec<bool>,
    /// Its slot's generation when it was made, which its handle carries.
    generation: u16,
}

impl Surface {
    /// The cells it owns: its rectangle and the attribute cells before each
    /// row.
    fn region(&self) -> Rect {
        let width = u8::try_from(self.attributes.len()).unwrap_or(0);
        Rect { row: self.rect.row, column: self.rect.column.saturating_sub(width), rows: self.rect.rows, columns: self.rect.columns.saturating_add(width) }
    }

    /// The pixel at (`x`, `y`), which the caller has held inside.
    fn pixel_mut(&mut self, x: usize, y: usize) -> Option<&mut bool> {
        let at = y.checked_mul(self.width)?.checked_add(x)?;
        self.pixels.get_mut(at)
    }

    /// The pattern of the cell at (`down`, `across`) of the rectangle.
    fn pattern(&self, down: usize, across: usize) -> u8 {
        let mut pattern = 0;
        for bit in 0..SIXELS_ACROSS.saturating_mul(SIXELS_DOWN) {
            let x = across.saturating_mul(SIXELS_ACROSS).saturating_add(bit % SIXELS_ACROSS);
            let y = down.saturating_mul(SIXELS_DOWN).saturating_add(bit / SIXELS_ACROSS);
            let on = y.checked_mul(self.width).and_then(|row| row.checked_add(x)).and_then(|at| self.pixels.get(at)).copied().unwrap_or(false);
            if on {
                pattern |= 1_u8.checked_shl(u32::try_from(bit).unwrap_or(u32::MAX)).unwrap_or(0);
            }
        }
        pattern
    }
}

/// Whether two rectangles share a cell.
fn meet(a: Rect, b: Rect) -> bool {
    let end = |start: u8, length: u8| u16::from(start).saturating_add(u16::from(length));
    let (a_bottom, b_bottom) = (end(a.row, a.rows), end(b.row, b.rows));
    let (a_right, b_right) = (end(a.column, a.columns), end(b.column, b.columns));
    u16::from(a.row) < b_bottom && u16::from(b.row) < a_bottom && u16::from(a.column) < b_right && u16::from(b.column) < a_right
}

/// The `TypeError` text of a write on a surface's cells.
fn owned(region: Rect) -> String {
    format!(
        "rows {} to {}, columns {} to {} are a mosaic surface's: put, codes, blit, clear, scroll, the encoders' fallback and cell programs do not write them (section 5.10)",
        region.row,
        region.row.saturating_add(region.rows).saturating_sub(1),
        region.column,
        region.column.saturating_add(region.columns).saturating_sub(1)
    )
}

/// The page's mosaic surfaces, by slot: slots are made as they are first
/// needed, up to [`MAX_SURFACES`].
#[derive(Debug, Default)]
pub struct Surfaces {
    slots: Vec<Option<Surface>>,
    /// Each slot's generation, raised when its surface is removed, so that
    /// a stale handle names nothing (section 10.1 rule 4).
    generations: Vec<u16>,
}

impl Surfaces {
    /// The most bytes the surfaces hold, whatever a script makes: the
    /// plane's sixels once and its cells once, since surfaces never meet
    /// and so their pixels and their attribute codes together are at most
    /// those; and for each of [`MAX_SURFACES`] its slot, its generation
    /// and the allocator's overhead of its two buffers (the ReGIS
    /// renderer's measured `ALLOCATION_OVERHEAD_BYTES`), the slots counted
    /// at the doubling capacity a vector of that many reaches: 73,768
    /// bytes, where eight surfaces each charged a whole plane were about
    /// 45 KB.
    #[must_use]
    pub const fn state_bytes() -> usize {
        let pixels = BITMAP_WIDTH.saturating_mul(BITMAP_HEIGHT).saturating_mul(size_of::<bool>());
        let attribute_codes = PLANE_ROWS.saturating_mul(COLUMNS);
        let slots = MAX_SURFACES.next_power_of_two().saturating_mul(size_of::<Option<Surface>>().saturating_add(size_of::<u16>()));
        let buffers = MAX_SURFACES.saturating_mul(2).saturating_mul(regis::limits::ALLOCATION_OVERHEAD_BYTES);
        pixels.saturating_add(attribute_codes).saturating_add(slots).saturating_add(buffers)
    }

    /// A free slot, made when every slot is taken and fewer than
    /// [`MAX_SURFACES`] are; none when the page has its most.
    fn free_slot(&mut self) -> Option<usize> {
        if let Some(slot) = self.slots.iter().position(Option::is_none) {
            return Some(slot);
        }
        if self.slots.len() >= MAX_SURFACES {
            return None;
        }
        self.slots.push(None);
        self.generations.push(0);
        Some(self.slots.len().saturating_sub(1))
    }

    /// Whether any surface exists.
    #[must_use]
    pub fn any(&self) -> bool {
        self.slots.iter().any(Option::is_some)
    }

    /// Why `rect` may not be written: it meets a surface's cells.
    #[must_use]
    pub fn refuses_rect(&self, rect: Rect) -> Option<String> {
        self.slots.iter().flatten().map(Surface::region).find(|region| meet(*region, rect)).map(owned)
    }

    /// Why the rows `first` to `last` may not be written whole.
    #[must_use]
    pub fn refuses_rows(&self, first: u8, last: u8) -> Option<String> {
        let rows = last.saturating_sub(first).saturating_add(1);
        self.refuses_rect(Rect { row: first, column: 0, rows, columns: u8::try_from(COLUMNS).unwrap_or(u8::MAX) })
    }

    /// Why operation `op` may not run with `ints`, where its whole numbers
    /// say what it writes: `blit` writes every row, `clear` and `scroll`
    /// their band. `put`, `codes` and the encoders' fallback are checked
    /// where their cells are known.
    #[must_use]
    pub fn refuses(&self, op: Op, ints: &[i32]) -> Option<String> {
        match (op, ints) {
            (Op::TT_BLIT, _) => self.slots.iter().flatten().next().map(|surface| owned(surface.region())),
            (Op::TT_CLEAR | Op::TT_SCROLL, [first, last, ..]) => {
                let (first, last) = (u8::try_from(*first).ok()?, u8::try_from(*last).ok()?);
                self.refuses_rows(first, last)
            }
            _ => None,
        }
    }

    /// The slot and surface `handle` names, or the `TypeError` of a stale
    /// or forged handle.
    fn slot_of(&self, handle: i32) -> Result<usize, Reply> {
        let stale = || type_error("no such mosaic surface: it was removed, or the handle is not one");
        let number = usize::try_from(handle).ok().and_then(|handle| handle.checked_sub(1)).ok_or_else(stale)?;
        let slot = number % MAX_SURFACES;
        let generation = number / MAX_SURFACES;
        match self.slots.get(slot) {
            Some(Some(surface)) if usize::from(surface.generation) == generation => Ok(slot),
            _ => Err(stale()),
        }
    }

    /// The handle of the surface in `slot` of `generation`: never 0, and
    /// distinct for each surface a slot has held.
    fn handle(slot: usize, generation: u16) -> i32 {
        let number = usize::from(generation).saturating_mul(MAX_SURFACES).saturating_add(slot).saturating_add(1);
        i32::try_from(number).unwrap_or(i32::MAX)
    }
}

/// One checked drawing sub-operation, in pixels inside the surface.
#[derive(Debug)]
enum Draw {
    Clear,
    Set { x: usize, y: usize, on: bool },
    Line { from: (i32, i32), to: (i32, i32) },
    Rect { x: usize, y: usize, width: usize, height: usize, fill: bool },
    Bits { x: usize, y: usize, width: usize, height: usize, data: Vec<u8> },
}

/// A coordinate inside a surface's extent `extent`, or the `RangeError`.
fn inside(value: i32, extent: usize, what: &str) -> Result<usize, Reply> {
    usize::try_from(value)
        .ok()
        .filter(|value| *value < extent)
        .ok_or_else(|| range("MOSAIC_SURFACE", &format!("{what} is 0 to {} on this surface, not {value}; nothing is clipped", extent.saturating_sub(1))))
}

/// An extent from `start` within `extent`: 1 to what is left.
fn span(value: i32, start: usize, extent: usize, what: &str) -> Result<usize, Reply> {
    let left = extent.saturating_sub(start);
    usize::try_from(value)
        .ok()
        .filter(|value| (1..=left).contains(value))
        .ok_or_else(|| range("MOSAIC_SURFACE", &format!("{what} is 1 to {left} from there on this surface, not {value}; nothing is clipped")))
}

/// On or off.
fn flag(value: i32, what: &str) -> Result<bool, Reply> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(type_error(&format!("{what} is true or false"))),
    }
}

/// The name of a drawing sub-operation, for errors.
const fn draw_name(operation: i32) -> &'static str {
    match operation {
        CLEAR => "CLEAR",
        SET => "SET",
        LINE => "LINE",
        RECT => "RECT",
        BITS => "BITS",
        _ => "an unknown sub-operation",
    }
}

/// Reads and checks a whole surface program for a surface of `width` by
/// `height` pixels.
fn read_draws(words: &mut Words<'_>, width: usize, height: usize, clock: &mut Clock) -> Result<Vec<Draw>, Reply> {
    const CALL: &str = "a mosaic surface's drawing";
    let mut draws = Vec::new();
    while !words.done() {
        let index = draws.len();
        let operation = words.next()?;
        let draw = read_draw(operation, words, width, height).map_err(|reply| located(CALL, index, draw_name(operation), reply))?;
        if let Draw::Bits { data, .. } = &draw {
            clock.spend(data.len())?;
        }
        draws.push(draw);
    }
    Ok(draws)
}

/// One drawing sub-operation after its number.
fn read_draw(operation: i32, words: &mut Words<'_>, width: usize, height: usize) -> Result<Draw, Reply> {
    Ok(match operation {
        CLEAR => Draw::Clear,
        SET => {
            let [x, y, on] = words.take()?;
            Draw::Set { x: inside(x, width, "x")?, y: inside(y, height, "y")?, on: flag(on, "on")? }
        }
        LINE => {
            let [x0, y0, x1, y1] = words.take()?;
            for (value, extent, what) in [(x0, width, "x0"), (y0, height, "y0"), (x1, width, "x1"), (y1, height, "y1")] {
                inside(value, extent, what)?;
            }
            Draw::Line { from: (x0, y0), to: (x1, y1) }
        }
        RECT => {
            let [x, y, across, down, fill] = words.take()?;
            let (x, y) = (inside(x, width, "x")?, inside(y, height, "y")?);
            Draw::Rect { x, y, width: span(across, x, width, "width")?, height: span(down, y, height, "height")?, fill: flag(fill, "fill")? }
        }
        BITS => {
            let [x, y, across, down] = words.take()?;
            let (x, y) = (inside(x, width, "x")?, inside(y, height, "y")?);
            let (across, down) = (span(across, x, width, "width")?, span(down, y, height, "height")?);
            let data = words.bytes(down.saturating_mul(across.div_ceil(BITS_PER_BYTE)), "a BITS image's bytes")?;
            Draw::Bits { x, y, width: across, height: down, data }
        }
        _ => return Err(type_error("a surface program's sub-operation is CLEAR (1), SET (2), LINE (3), RECT (4) or BITS (5)")),
    })
}

/// Visits the pixels of a line from `from` to `to`, both ends included,
/// by Bresenham's algorithm in whole numbers, as the bitmap's `line` draws
/// (section 5.11): at most the larger of its two extents plus one pixels.
pub fn line_pixels((x0, y0): (i32, i32), (x1, y1): (i32, i32), mut plot: impl FnMut(i32, i32)) {
    let (across, down) = (x1.saturating_sub(x0).saturating_abs(), y1.saturating_sub(y0).saturating_abs());
    let (step_x, step_y) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
    let (mut x, mut y) = (x0, y0);
    let mut error = across.saturating_sub(down);
    for _ in 0..=across.max(down) {
        plot(x, y);
        if (x, y) == (x1, y1) {
            return;
        }
        let doubled = error.saturating_mul(2);
        if doubled > down.saturating_neg() {
            error = error.saturating_sub(down);
            x = x.saturating_add(step_x);
        }
        if doubled < across {
            error = error.saturating_add(across);
            y = y.saturating_add(step_y);
        }
    }
}

/// Applies one checked drawing sub-operation.
fn draw(surface: &mut Surface, step: Draw, clock: &mut Clock) -> Result<(), Reply> {
    match step {
        Draw::Clear => {
            clock.spend(surface.pixels.len())?;
            surface.pixels.fill(false);
        }
        Draw::Set { x, y, on } => {
            if let Some(pixel) = surface.pixel_mut(x, y) {
                *pixel = on;
            }
        }
        Draw::Line { from, to } => {
            clock.spend(surface.width.saturating_add(surface.height))?;
            line_pixels(from, to, |x, y| {
                if let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y))
                    && let Some(pixel) = surface.pixel_mut(x, y)
                {
                    *pixel = true;
                }
            });
        }
        Draw::Rect { x, y, width, height, fill } => {
            clock.spend(width.saturating_mul(height))?;
            let (right, bottom) = (x.saturating_add(width).saturating_sub(1), y.saturating_add(height).saturating_sub(1));
            for down in y..=bottom {
                for across in x..=right {
                    let edge = down == y || down == bottom || across == x || across == right;
                    if (fill || edge)
                        && let Some(pixel) = surface.pixel_mut(across, down)
                    {
                        *pixel = true;
                    }
                }
            }
        }
        Draw::Bits { x, y, width, height, data } => {
            clock.spend(width.saturating_mul(height))?;
            let stride = width.div_ceil(BITS_PER_BYTE);
            for (down, row) in data.chunks(stride.max(1)).take(height).enumerate() {
                for across in 0..width {
                    let byte = row.get(across / BITS_PER_BYTE).copied().unwrap_or(0);
                    let mask = FIRST_PIXEL_BIT.checked_shr(u32::try_from(across % BITS_PER_BYTE).unwrap_or(u32::MAX)).unwrap_or(0);
                    let on = byte & mask != 0;
                    if let Some(pixel) = surface.pixel_mut(x.saturating_add(across), y.saturating_add(down)) {
                        *pixel = on;
                    }
                }
            }
        }
    }
    Ok(())
}

impl Teletext {
    /// Operations 140 to 143 (section 5.10).
    pub(super) fn surface_operate(&mut self, op: Op, ints: &[i32], payload: Payload<'_>, clock: &mut Clock) -> Result<Reply, Reply> {
        match op {
            Op::TT_SURFACE => {
                no_payload(op, payload)?;
                self.surface_make(op, ints, clock)
            }
            Op::TT_SURFACE_DRAW => {
                let [handle] = exactly(op, ints)?;
                let slot = self.surfaces.slot_of(handle)?;
                let mut words = Words::of(op, payload, "a mosaic surface's drawing")?;
                let Some(Some(surface)) = self.surfaces.slots.get_mut(slot) else { return Err(type_error("no such mosaic surface")) };
                // Checked whole, then applied: nothing applied can fail but
                // for time, which ends the entry (`crate::graphics`).
                let draws = read_draws(&mut words, surface.width, surface.height, clock)?;
                for step in draws {
                    draw(surface, step, clock)?;
                }
                Ok(Reply::Undefined)
            }
            Op::TT_SURFACE_PRESENT => {
                let [handle] = exactly(op, ints)?;
                no_payload(op, payload)?;
                let slot = self.surfaces.slot_of(handle)?;
                self.surface_present(slot, clock).map(Reply::Int)
            }
            _ => {
                let [handle] = exactly(op, ints)?;
                no_payload(op, payload)?;
                let slot = self.surfaces.slot_of(handle)?;
                if let (Some(held), Some(generation)) = (self.surfaces.slots.get_mut(slot), self.surfaces.generations.get_mut(slot)) {
                    *held = None;
                    *generation = generation.wrapping_add(1);
                }
                Ok(Reply::Undefined)
            }
        }
    }

    /// Operation 140: a surface over `row`, `column`, `rows`, `columns`
    /// with its Mosaic colour, background and form; its attribute cells
    /// and a blank surface are written at once.
    fn surface_make(&mut self, op: Op, ints: &[i32], clock: &mut Clock) -> Result<Reply, Reply> {
        let [row, column, rows, columns, foreground, background, separated] = exactly(op, ints)?;
        let rect = rect_of(row, column, rows, columns)?;
        let foreground = within(foreground, FIRST_MOSAIC_COLOUR, LAST_MOSAIC_COLOUR, "COLOURS", "a surface's Mosaic colour")?;
        let background = optional(background, LAST_COLOUR8, "COLOURS", "a Level 1 colour")?;
        let separated = match separated {
            0 => false,
            1 => true,
            _ => return Err(type_error("separated is true or false")),
        };
        // `put`'s order (section 5.1): the background first, then the form
        // and the Mosaic colour.
        let mut attributes = match background {
            Some(COLOUR_BLACK) => vec![BLACK_BACKGROUND],
            Some(colour) => vec![ALPHA_BLACK | colour, NEW_BACKGROUND],
            None => Vec::new(),
        };
        attributes.extend(mosaic_attributes(foreground, separated));
        if usize::from(rect.column) < attributes.len() {
            return Err(range(
                "TELETEXT_ATTRIBUTE_CELL",
                &format!("the surface needs {} attribute cells before column {column}, and the row has {column} cells there", attributes.len()),
            ));
        }
        let Some(slot) = self.surfaces.free_slot() else {
            return Err(range("MAX_SURFACES", &format!("a page has at most {MAX_SURFACES} mosaic surfaces")));
        };
        let width = usize::from(rect.columns).saturating_mul(SIXELS_ACROSS);
        let height = usize::from(rect.rows).saturating_mul(SIXELS_DOWN);
        let generation = self.surfaces.generations.get(slot).copied().unwrap_or(0);
        let surface = Surface { rect, attributes, width, height, pixels: vec![false; width.saturating_mul(height)], generation };
        let region = surface.region();
        let last = region.row.saturating_add(region.rows).saturating_sub(1);
        if self.bitmap.owns_any(i32::from(region.row), i32::from(last)) {
            return Err(type_error(&format!("rows {} to {last} include the bitmap's, which owns whole rows (section 5.11)", region.row)));
        }
        if let Some(why) = self.surfaces.refuses_rect(region) {
            return Err(type_error(&format!("a surface may not meet another: {why}")));
        }
        // The attribute cells are free, as `put` asks (section 5.1).
        for line in rect.row..rect.row.saturating_add(rect.rows) {
            let cells = self.model.row(line).copied().unwrap_or([PlaneCell::BLANK; COLUMNS]);
            for (place, attribute) in (region.column..).zip(&surface.attributes) {
                let cell = cells.get(usize::from(place)).copied().unwrap_or(PlaneCell::BLANK);
                if cell.code != SPACE && (cell.code != *attribute || cell.mark.is_some()) {
                    return Err(range(
                        "TELETEXT_ATTRIBUTE_CELL",
                        &format!("row {line}, column {place} holds the code {}, and the surface needs that cell for a spacing attribute", cell.code),
                    ));
                }
            }
        }
        if let Some(held) = self.surfaces.slots.get_mut(slot) {
            *held = Some(surface);
        }
        match self.surface_present(slot, clock) {
            Ok(_) => Ok(Reply::Int(Surfaces::handle(slot, generation))),
            Err(error) => {
                // Made only if it could be shown.
                if let Some(held) = self.surfaces.slots.get_mut(slot) {
                    *held = None;
                }
                Err(error)
            }
        }
    }

    /// Operation 142: the surface in `slot` written to its cells, through
    /// the plane-only change; the cells that changed.
    fn surface_present(&mut self, slot: usize, clock: &mut Clock) -> Result<i32, Reply> {
        let Some(Some(surface)) = self.surfaces.slots.get(slot) else { return Err(type_error("no such mosaic surface")) };
        let region = surface.region();
        clock.spend(usize::from(region.rows).saturating_mul(usize::from(region.columns)))?;
        let mut rows: Vec<(u8, Vec<PlaneCell>)> = Vec::with_capacity(usize::from(region.rows));
        for down in 0..usize::from(surface.rect.rows) {
            let row = surface.rect.row.saturating_add(u8::try_from(down).unwrap_or(u8::MAX));
            let codes = surface
                .attributes
                .iter()
                .copied()
                .chain((0..usize::from(surface.rect.columns)).map(|across| mosaic_code(surface.pattern(down, across))))
                .map(PlaneCell::code)
                .collect();
            rows.push((row, codes));
        }
        self.change_plane(|plane, _| {
            let mut changed = 0_usize;
            for (row, cells) in rows {
                if let Some(line) = plane.get(usize::from(row.saturating_sub(super::limits::FIRST_ROW_BYTE))) {
                    changed = changed.saturating_add(line.iter().skip(usize::from(region.column)).zip(&cells).filter(|(was, now)| was != now).count());
                }
                model::write(plane, row, region.column, cells.into_iter());
            }
            Ok(i32::try_from(changed).unwrap_or(i32::MAX))
        })
    }
}

#[cfg(test)]
mod tests;

/// What the prelude needs of `NONE` to leave a background out, asserted
/// equal to the teletext part's own (section 10.1: one definition).
const _: () = assert!(NONE == -1);
