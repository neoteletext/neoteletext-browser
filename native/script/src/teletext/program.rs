//! Cell programs, `page.program()` (script-api.md section 5.9; DEC-7699
//! item 10's G1; TODO-7705; operation 120 `TT_PROGRAM`): many cell
//! operations on the page plane in one host call, so that a game's field or
//! a scrolling list costs one call a step and a script never compares
//! frames itself.
//!
//! A program is an `Int32Array` (section 10.2's convention for programs:
//! a sub-operation is its number then its ints; a string is its length then
//! its code points; bytes are their length then the bytes four to a word,
//! least significant first):
//!
//! | Sub-operation | Words after its number |
//! |---|---|
//! | [`FILL`] | row, column, rows, columns, code |
//! | [`COPY`] | row, column, rows, columns, to row, to column |
//! | [`CODES`] | row, column, rows, columns, then `rows × columns` bytes |
//! | [`RUNS`] | row, count, then for each run: column, foreground, background, size, flags, language (operation 100's ints after its row), then its text as a string |
//! | [`BOX`] | row, column, rows, columns, foreground, separated |
//!
//! It is read whole first: every word, count, rectangle, code and colour is
//! checked before the plane is touched, and a refusal names the
//! sub-operation's index and the bound (rule 1). It is then applied to the
//! plane in order, each sub-operation seeing what the ones before it wrote,
//! with a copy of the plane kept: a check that depends on the plane as it
//! then is (a run's attribute cells, a character no set shows, the page's
//! triplets) refuses the whole program and restores the copy, so the
//! program applies completely or not at all (rule 3). The result is the
//! number of cells that differ after the program from before it; only rows
//! that changed leave in the step's frame ([`super::Teletext::fill`]).
//!
//! No rectangle may lie on a row the sixel bitmap owns or a cell a mosaic
//! surface owns (a `TypeError`, as for `put` there); rows 0 and 24 cannot
//! be addressed. The channel context may not run one (the caller refuses
//! it, section 3.1).

use neoteletext_core::consts::{COLUMNS, MOSAIC_BLACK, SEPARATED_MOSAICS, SPACE};
use protocol::script::batch::MAX_ROW_CODE;

use super::limits::{FIRST_ROW_BYTE, MAX_TEXT_CHARS};
use super::model::{self, Plane, PlaneCell, Rect};
use super::surface::{SIXELS_BOX_BOTTOM, SIXELS_BOX_LEFT, SIXELS_BOX_RIGHT, SIXELS_BOX_TOP, mosaic_code};
use super::{Teletext, exactly, put_plan, range, rect_of, row_of, tall, type_error, within};
use crate::graphics::Clock;
use crate::host::{Payload, Reply};
use crate::ops::Op;

/// `MAX_PROGRAM_WORDS`: the words of one cell program or surface program,
/// as many as one host call's payload carries, `MAX_HOST_BYTES` of four
/// bytes a word: 65,536. It replaced the starting value 16,384 (DEC-7699
/// item 10's G1) under DEC-8338, the limits audit's T-4. The dearest
/// whole program, measured on 16 December 2026 (chunko, release build,
/// the unit tests `a_cell_program_of_a_whole_payload_runs` and
/// `a_surface_program_of_a_whole_payload_runs`): 10,922 FILLs of the whole
/// plane in 11.2 ms; 10,922 filled RECTs of a whole-plane surface, 59
/// million pixels, in 44.9 ms (301 ms and 1.23 s in a debug build), both
/// within the entry's `RUNAWAY_TIME_LIMIT` (500 ms); and a program's work
/// is held to its entry's deadline by the clock (`crate::graphics`)
/// whatever its length. Each sub-operation is at least one word, so this bound also
/// holds their count: the count of sub-operations, `MAX_PROGRAM_OPERATIONS`
/// (256), was withdrawn with it (REQ-7743: one bound a resource).
pub const MAX_PROGRAM_WORDS: usize = crate::limits::MAX_HOST_BYTES / size_of::<i32>();
const _: () = assert!(MAX_PROGRAM_WORDS == 65_536);

/// FILL: every cell of a rectangle takes one code.
pub const FILL: i32 = 1;
/// COPY: a rectangle moved as `memmove` does.
pub const COPY: i32 = 2;
/// CODES: a rectangle of codes, row by row.
pub const CODES: i32 = 3;
/// RUNS: several `put`s on one row.
pub const RUNS: i32 = 4;
/// BOX: a frame of G1 mosaics around a rectangle, its Mosaic colour before
/// each row.
pub const BOX: i32 = 5;

/// The first and last Mosaic colour a BOX or surface takes: Table 26's
/// 1/1 to 1/7 (Mosaics Black, 1/0, is a Level 2.5 code and is not
/// offered, as section 5.9 says).
pub const FIRST_MOSAIC_COLOUR: i32 = 1;
/// See [`FIRST_MOSAIC_COLOUR`].
pub const LAST_MOSAIC_COLOUR: i32 = 7;

/// The numbers the prelude's cell programs and surface programs share with
/// this file, in its table `TT` (section 10.1: defined once, in Rust).
#[must_use]
pub fn prelude_numbers() -> Vec<(&'static str, i64)> {
    let count = |value: usize| i64::try_from(value).unwrap_or(i64::MAX);
    vec![
        ("PROGRAM_FILL", i64::from(FILL)),
        ("PROGRAM_COPY", i64::from(COPY)),
        ("PROGRAM_CODES", i64::from(CODES)),
        ("PROGRAM_RUNS", i64::from(RUNS)),
        ("PROGRAM_BOX", i64::from(BOX)),
        ("MAX_PROGRAM_WORDS", count(MAX_PROGRAM_WORDS)),
        ("LIMIT_maxProgramWords", count(MAX_PROGRAM_WORDS)),
        ("LIMIT_graphicsCheckUnits", count(crate::graphics::GRAPHICS_CHECK_UNITS)),
    ]
}

/// A program's words, read in order: an `Int32Array`'s bytes, four to a
/// word, little-endian (section 10.1). Shared with the surface programs.
pub(super) struct Words<'a> {
    bytes: &'a [u8],
    /// The words read so far.
    read: usize,
}

impl<'a> Words<'a> {
    /// The words of `payload`, an `Int32Array` of at most
    /// [`MAX_PROGRAM_WORDS`], checked before any is read.
    pub(super) fn of(op: Op, payload: Payload<'a>, call: &str) -> Result<Self, Reply> {
        let Payload::Ints(bytes) = payload else {
            return Err(Reply::Type(format!("{call} takes its program as an Int32Array (operation {op:?})")));
        };
        let words = bytes.len().checked_div(size_of::<i32>()).unwrap_or(0);
        if words > MAX_PROGRAM_WORDS {
            return Err(range("MAX_PROGRAM_WORDS", &format!("{call}: a program is at most {MAX_PROGRAM_WORDS} words, not {words}")));
        }
        Ok(Self { bytes, read: 0 })
    }

    /// Whether every word has been read.
    pub(super) fn done(&self) -> bool {
        self.read.saturating_mul(size_of::<i32>()) >= self.bytes.len()
    }

    /// The next word, or the `TypeError` of a program that ends inside a
    /// sub-operation.
    pub(super) fn next(&mut self) -> Result<i32, Reply> {
        let start = self.read.saturating_mul(size_of::<i32>());
        let word = self
            .bytes
            .get(start..start.saturating_add(size_of::<i32>()))
            .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
            .ok_or_else(|| type_error("the program ends inside a sub-operation"))?;
        self.read = self.read.saturating_add(1);
        Ok(i32::from_le_bytes(word))
    }

    /// `N` words.
    pub(super) fn take<const N: usize>(&mut self) -> Result<[i32; N], Reply> {
        let mut out = [0; N];
        for slot in &mut out {
            *slot = self.next()?;
        }
        Ok(out)
    }

    /// Bytes: their length, which must be `wanted`, then the bytes four to
    /// a word, least significant first; the length is checked before a
    /// byte is copied.
    pub(super) fn bytes(&mut self, wanted: usize, what: &str) -> Result<Vec<u8>, Reply> {
        let length = self.next()?;
        if usize::try_from(length).ok() != Some(wanted) {
            return Err(type_error(&format!("{what} are exactly {wanted} bytes, not {length}")));
        }
        let mut out = Vec::with_capacity(wanted);
        while out.len() < wanted {
            let word = self.next()?.to_le_bytes();
            let left = wanted.saturating_sub(out.len());
            out.extend(word.iter().take(left));
        }
        Ok(out)
    }

    /// A string: its length in code points, at most [`MAX_TEXT_CHARS`]
    /// (checked before a code point is read), then each code point, which
    /// must be a Unicode scalar value.
    fn string(&mut self) -> Result<String, Reply> {
        let length = self.next()?;
        let Some(length) = usize::try_from(length).ok().filter(|length| *length <= MAX_TEXT_CHARS) else {
            return Err(range("MAX_TEXT_CHARS", &format!("a run's text is 0 to {MAX_TEXT_CHARS} characters, not {length}")));
        };
        let mut out = String::with_capacity(length);
        for _ in 0..length {
            let point = self.next()?;
            let character = u32::try_from(point).ok().and_then(char::from_u32).ok_or_else(|| type_error(&format!("{point} is not a Unicode scalar value")))?;
            out.push(character);
        }
        Ok(out)
    }
}

/// One run of a RUNS: operation 100's ints and its text.
#[derive(Debug)]
struct Run {
    /// Row, column, foreground, background, size, flags and language.
    ints: [i32; 7],
    text: String,
}

/// One sub-operation, read and checked.
#[derive(Debug)]
enum Step {
    Fill {
        rect: Rect,
        code: u8,
    },
    Copy {
        from: Rect,
        to: (u8, u8),
    },
    Codes {
        rect: Rect,
        codes: Vec<u8>,
    },
    /// Each run carries its row, the RUNS row, as its first int.
    Runs {
        runs: Vec<Run>,
    },
    Box {
        rect: Rect,
        attributes: Vec<u8>,
    },
}

/// A sub-operation's name, for errors.
const fn name(operation: i32) -> &'static str {
    match operation {
        FILL => "FILL",
        COPY => "COPY",
        CODES => "CODES",
        RUNS => "RUNS",
        BOX => "BOX",
        _ => "an unknown sub-operation",
    }
}

/// `reply` placed at sub-operation `index` of `call`: a `RangeError` keeps
/// its bound's name first (section 1's conventions).
pub(super) fn located(call: &str, index: usize, what: &str, reply: Reply) -> Reply {
    let place = format!("{call}, sub-operation {index} ({what}): ");
    match reply {
        Reply::Range(message) => match message.split_once(": ") {
            Some((bound, rest)) => Reply::Range(format!("{bound}: {place}{rest}")),
            None => Reply::Range(format!("{message}: {place}")),
        },
        Reply::Type(message) => Reply::Type(format!("{place}{message}")),
        other => other,
    }
}

/// The cells of a rectangle, for the clock.
fn cells(rect: Rect) -> usize {
    usize::from(rect.rows).saturating_mul(usize::from(rect.columns))
}

/// The place of `row` among the plane's rows.
fn line(row: u8) -> usize {
    usize::from(row.saturating_sub(FIRST_ROW_BYTE))
}

/// The Mosaic colour code and the form a BOX writes before each row, in
/// the order `put` places them (Table 26; section 5.1): Separated Mosaics
/// (1/10, Set-At) when asked, then the Mosaic colour (1/1 to 1/7,
/// Set-After). A contiguous box writes no form code: a row starts
/// contiguous (clause 12.2), and a form set earlier on the row is the
/// author's.
pub(super) fn mosaic_attributes(foreground: u8, separated: bool) -> Vec<u8> {
    let mut codes = Vec::with_capacity(2);
    if separated {
        codes.push(SEPARATED_MOSAICS);
    }
    codes.push(MOSAIC_BLACK | foreground);
    codes
}

/// Reads and checks the whole program; nothing is changed.
fn read(words: &mut Words<'_>, clock: &mut Clock) -> Result<Vec<Step>, Reply> {
    const CALL: &str = "nt.teletext.page.program";
    let mut steps = Vec::new();
    while !words.done() {
        let index = steps.len();
        let start = words.read;
        let operation = words.next()?;
        let step = read_step(operation, words).map_err(|reply| located(CALL, index, name(operation), reply))?;
        // Reading is linear in the words; a CODES or RUNS reads many.
        clock.spend(words.read.saturating_sub(start))?;
        steps.push(step);
    }
    Ok(steps)
}

/// One sub-operation after its number.
fn read_step(operation: i32, words: &mut Words<'_>) -> Result<Step, Reply> {
    Ok(match operation {
        FILL => {
            let [row, column, rows, columns, code] = words.take()?;
            let rect = rect_of(row, column, rows, columns)?;
            let code = within(code, 0, i32::from(MAX_ROW_CODE), "MAX_ROW_CODE", "a code")?;
            Step::Fill { rect, code }
        }
        COPY => {
            let [row, column, rows, columns, to_row, to_column] = words.take()?;
            let from = rect_of(row, column, rows, columns)?;
            // The destination is the same size, and lies in the plane too.
            let to = rect_of(to_row, to_column, rows, columns)?;
            Step::Copy { from, to: (to.row, to.column) }
        }
        CODES => {
            let [row, column, rows, columns] = words.take()?;
            let rect = rect_of(row, column, rows, columns)?;
            let codes = words.bytes(cells(rect), "a CODES's codes")?;
            if let Some(code) = codes.iter().find(|code| **code > MAX_ROW_CODE) {
                return Err(range("MAX_ROW_CODE", &format!("a code is seven bits, 0 to {MAX_ROW_CODE}, not {code}")));
            }
            Step::Codes { rect, codes }
        }
        RUNS => {
            let [row, count] = words.take()?;
            let row = row_of(row)?;
            let Some(count) = usize::try_from(count).ok().filter(|count| *count <= COLUMNS) else {
                return Err(range("COLUMNS", &format!("a RUNS is 0 to {COLUMNS} runs on its row, each at least a cell, not {count}")));
            };
            let mut runs = Vec::with_capacity(count);
            for _ in 0..count {
                let [column, foreground, background, size, flags, language] = words.take()?;
                let text = words.string()?;
                runs.push(Run { ints: [i32::from(row), column, foreground, background, size, flags, language], text });
            }
            Step::Runs { runs }
        }
        BOX => {
            let [row, column, rows, columns, foreground, separated] = words.take()?;
            let rect = rect_of(row, column, rows, columns)?;
            let foreground = within(foreground, FIRST_MOSAIC_COLOUR, LAST_MOSAIC_COLOUR, "COLOURS", "a box's Mosaic colour")?;
            let separated = match separated {
                0 => false,
                1 => true,
                _ => return Err(type_error("separated is true or false")),
            };
            let attributes = mosaic_attributes(foreground, separated);
            if usize::from(rect.column) < attributes.len() {
                return Err(range(
                    "TELETEXT_ATTRIBUTE_CELL",
                    &format!("the box needs {} attribute cells before column {}, and the row has {} cells there", attributes.len(), rect.column, rect.column),
                ));
            }
            Step::Box { rect, attributes }
        }
        _ => return Err(type_error("a cell program's sub-operation is FILL (1), COPY (2), CODES (3), RUNS (4) or BOX (5)")),
    })
}

/// The rectangle a BOX writes, its attribute cells included.
fn box_region(rect: Rect, attributes: usize) -> Rect {
    let width = u8::try_from(attributes).unwrap_or(0);
    Rect { row: rect.row, column: rect.column.saturating_sub(width), rows: rect.rows, columns: rect.columns.saturating_add(width) }
}

/// The sixels of the frame cell at (`down`, `across`) of a `rows` by
/// `columns` box: the top row's top sixels, the bottom row's bottom ones,
/// the left column's left ones and the right column's right ones (clause
/// 15.6.1's bit order), as one pattern; none for an inner cell.
fn frame_pattern(down: u8, across: u8, rows: u8, columns: u8) -> Option<u8> {
    let mut pattern = 0;
    if down == 0 {
        pattern |= SIXELS_BOX_TOP;
    }
    if down.saturating_add(1) == rows {
        pattern |= SIXELS_BOX_BOTTOM;
    }
    if across == 0 {
        pattern |= SIXELS_BOX_LEFT;
    }
    if across.saturating_add(1) == columns {
        pattern |= SIXELS_BOX_RIGHT;
    }
    (pattern != 0).then_some(pattern)
}

/// Why a run's cells may not be written: its row, the first cell it
/// writes, how many, and whether it takes the row below.
type Owners<'a> = &'a dyn Fn(u8, u8, usize, bool) -> Option<String>;

/// Applies one checked sub-operation to `plane`.
fn apply(step: Step, plane: &mut Plane, languages: &super::text::Languages, owners: Owners<'_>, clock: &mut Clock) -> Result<(), Reply> {
    match step {
        Step::Fill { rect, code } => {
            clock.spend(cells(rect))?;
            for row in rect.row..rect.row.saturating_add(rect.rows) {
                model::write(plane, row, rect.column, core::iter::repeat_n(PlaneCell::code(code), usize::from(rect.columns)));
            }
        }
        Step::Copy { from, to } => {
            clock.spend(cells(from).saturating_mul(2))?;
            // Read whole before writing, so an overlapping move is safe in
            // any direction, as `memmove` is.
            let mut taken: Vec<PlaneCell> = Vec::with_capacity(cells(from));
            for row in from.row..from.row.saturating_add(from.rows) {
                let cells = plane.get(line(row)).map_or(&[][..], |cells| cells.as_slice());
                taken.extend(cells.iter().skip(usize::from(from.column)).take(usize::from(from.columns)));
            }
            for (row, cells) in (to.0..).zip(taken.chunks(usize::from(from.columns))) {
                model::write(plane, row, to.1, cells.iter().copied());
            }
        }
        Step::Codes { rect, codes } => {
            clock.spend(cells(rect))?;
            for (row, codes) in (rect.row..).zip(codes.chunks(usize::from(rect.columns))) {
                model::write(plane, row, rect.column, codes.iter().map(|code| PlaneCell::code(*code)));
            }
        }
        Step::Runs { runs } => {
            for run in runs {
                clock.spend(run.text.len().saturating_add(COLUMNS))?;
                let [.., size, _, _] = run.ints;
                let planned = put_plan(languages, plane, run.ints, &run.text)?;
                if let Some(why) = owners(planned.line, planned.first, planned.cells.len(), tall(size)) {
                    return Err(Reply::Type(why));
                }
                model::write(plane, planned.line, planned.first, planned.cells.into_iter());
            }
        }
        Step::Box { rect, attributes } => {
            clock.spend(cells(rect).saturating_add(usize::from(rect.rows).saturating_mul(attributes.len())))?;
            let first = rect.column.saturating_sub(u8::try_from(attributes.len()).unwrap_or(0));
            for (down, row) in (rect.row..rect.row.saturating_add(rect.rows)).enumerate() {
                let cells = plane.get(line(row)).copied().unwrap_or([PlaneCell::BLANK; COLUMNS]);
                // The attribute cells are free, as `put` asks (section 5.1).
                for (place, attribute) in (first..).zip(&attributes) {
                    let cell = cells.get(usize::from(place)).copied().unwrap_or(PlaneCell::BLANK);
                    if cell.code != SPACE && (cell.code != *attribute || cell.mark.is_some()) {
                        return Err(range(
                            "TELETEXT_ATTRIBUTE_CELL",
                            &format!("row {row}, column {place} holds the code {}, and the box needs that cell for a spacing attribute", cell.code),
                        ));
                    }
                }
                model::write(plane, row, first, attributes.iter().map(|code| PlaneCell::code(*code)));
                let down = u8::try_from(down).unwrap_or(u8::MAX);
                for across in 0..rect.columns {
                    if let Some(pattern) = frame_pattern(down, across, rect.rows, rect.columns) {
                        model::write(plane, row, rect.column.saturating_add(across), core::iter::once(PlaneCell::code(mosaic_code(pattern))));
                    }
                }
            }
        }
    }
    Ok(())
}

impl Teletext {
    /// Why `rect` may not be written: a row the bitmap owns, or a cell a
    /// mosaic surface owns (sections 5.9 to 5.11).
    fn refuses_rect(&self, rect: Rect) -> Option<String> {
        let last = rect.row.saturating_add(rect.rows).saturating_sub(1);
        if self.bitmap.owns_any(i32::from(rect.row), i32::from(last)) {
            return Some(format!("rows {} to {last} include the bitmap's: a cell program writes the other rows (section 5.11)", rect.row));
        }
        self.surfaces.refuses_rect(rect)
    }

    /// Operation 120 `TT_PROGRAM`: reads and checks the whole program,
    /// then applies it with a copy of the plane kept, and gives the cells
    /// that differ after it.
    pub(super) fn program(&mut self, op: Op, ints: &[i32], payload: Payload<'_>, clock: &mut Clock) -> Result<Reply, Reply> {
        const CALL: &str = "nt.teletext.page.program";
        let [] = exactly(op, ints)?;
        let mut words = Words::of(op, payload, CALL)?;
        let steps = read(&mut words, clock)?;
        // Every rectangle known before the plane is read is checked against
        // what the bitmap and the surfaces own.
        for (index, step) in steps.iter().enumerate() {
            let (rects, what): (Vec<Rect>, &str) = match step {
                Step::Fill { rect, .. } => (vec![*rect], "FILL"),
                Step::Copy { from, to } => (vec![*from, Rect { row: to.0, column: to.1, rows: from.rows, columns: from.columns }], "COPY"),
                Step::Codes { rect, .. } => (vec![*rect], "CODES"),
                Step::Box { rect, attributes } => (vec![box_region(*rect, attributes.len())], "BOX"),
                Step::Runs { .. } => (Vec::new(), "RUNS"),
            };
            if let Some(why) = rects.into_iter().find_map(|rect| self.refuses_rect(rect)) {
                return Err(located(CALL, index, what, Reply::Type(why)));
            }
        }
        // What a RUNS writes is known only once each run is planned on
        // the plane as the program leaves it: its cells, and the row below
        // a double-height run, are checked then.
        let owners = |row: u8, first: u8, count: usize, tall: bool| -> Option<String> {
            let columns = u8::try_from(count).unwrap_or(u8::MAX);
            // `put_plan` has held a double-height run to rows that have a
            // row below (Table 26; the engine's decision E.15).
            let rows = if tall { 2 } else { 1 };
            (columns > 0).then(|| self.refuses_rect(Rect { row, column: first, rows, columns })).flatten()
        };
        // Applied to a copy of the plane, which becomes the page's only if
        // every sub-operation applied.
        let mut planned = self.model.plane;
        for (index, step) in steps.into_iter().enumerate() {
            let what = match &step {
                Step::Fill { .. } => "FILL",
                Step::Copy { .. } => "COPY",
                Step::Codes { .. } => "CODES",
                Step::Runs { .. } => "RUNS",
                Step::Box { .. } => "BOX",
            };
            apply(step, &mut planned, &self.languages, &owners, clock).map_err(|reply| located(CALL, index, what, reply))?;
        }
        // The plane the program leaves, made the page's if its triplets fit
        // (G0's count, [`Self::change_plane`]).
        let before = self.model.plane;
        let changed = before.iter().flatten().zip(planned.iter().flatten()).filter(|(was, now)| was != now).count();
        self.change_plane(|plane, _| {
            *plane = planned;
            Ok(())
        })?;
        Ok(Reply::Int(i32::try_from(changed).unwrap_or(i32::MAX)))
    }
}

#[cfg(test)]
mod tests;
