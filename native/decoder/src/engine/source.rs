//! A page's source as this decoder draws it, for the developer console's
//! Source tab (`settings-home-console-proxy.md` section 3.3, DEC-8160,
//! REQ-8161, REQ-8163, REQ-8164): the sub-page the page area shows, its
//! rows with the spacing attributes named, its TTI lines when it came in a
//! page file, its packets, and its picture's commands. Everything is
//! written by the engine's and the renderers' own writers and readers;
//! nothing is read a second way.
//!
//! Concealed text (EN 300 706 clause 12.2, Table 26) is shown only when the
//! viewer revealed the page: the decoder's view of it is the reference.
//! Otherwise every form is made from a copy of the sub-page with every
//! concealed character blanked, and every row the page area does not show
//! (row 25, and a row under a double-height row) emptied, then checked; a
//! copy that fails the check gives no rows, TTI or packets at all
//! (`view-source-security.md` section 4.2).

use neoteletext_core::acq::StoredPage;
use neoteletext_core::charset::{latin_text, mosaic_to_unicode, to_unicode};
use neoteletext_core::config::ParityPolicy;
use neoteletext_core::consts::{
    ALPHA_BLACK, ALPHA_WHITE, ATTRIBUTE_LAST, BLACK_BACKGROUND, CODE_MASK_7BIT, COLOUR_ATTRIBUTE_MASK, COLOUR_BLUE_BIT, COLOUR_GREEN_BIT, COLOUR_RED_BIT,
    COLUMNS, CONCEAL, CONTIGUOUS_MOSAICS, DOUBLE_HEIGHT, DOUBLE_SIZE, DOUBLE_WIDTH, END_BOX, ESC, FLASH, HEADER_DISPLAY_COLUMN, HOLD_MOSAICS, MOSAIC_BLACK,
    MOSAIC_WHITE, NEW_BACKGROUND, NIBBLE_MASK, NORMAL_SIZE, RELEASE_MOSAICS, ROWS, SEPARATED_MOSAICS, SPACE, START_BOX, STEADY, STORED_ROWS,
};
use neoteletext_core::level1::{Cell, Glyph, Grid};
use neoteletext_core::packet::Packet;
use protocol::decoder::View;

use super::Engine;
use super::snapshot::{blank_concealed, page_file, set_space};
use crate::animation::frames::Language;
use crate::view_source::{SourceWriter, escaped, escaped_bytes};

/// The header's line when concealed text is shown.
pub(crate) const REVEALED: &str = "Concealed text is shown: the page is revealed";
/// The header's line when it is not.
pub(crate) const NOT_REVEALED: &str = "Concealed text is hidden: the page is not revealed";
/// What stands in for the rows, TTI lines and packets of a page whose
/// concealed text could not be blanked.
pub(crate) const WITHHELD: &str = "The page's text is withheld: its concealed text could not be blanked";
/// What follows a row the page area does not show.
const NOT_DISPLAYED: &str = "  (not displayed)";
/// The longest marker, which a row's line must hold forty of.
const LONGEST_MARKER: &str = "[BLACK BACKGROUND]";
// A row's line holds its number and forty of the longest marker.
const _: () = assert!("25 ".len() + COLUMNS * LONGEST_MARKER.len() <= protocol::source::MAX_SOURCE_LINE);

/// The name of a colour from its red, green and blue bits (EN 300 706
/// Table 26: each colour attribute's three low bits are its colour's),
/// read with the engine's bits, so that no code is written here.
fn colour_name(code: u8) -> &'static str {
    let colour = code & COLOUR_ATTRIBUTE_MASK;
    match (colour & COLOUR_RED_BIT != 0, colour & COLOUR_GREEN_BIT != 0, colour & COLOUR_BLUE_BIT != 0) {
        (false, false, false) => "BLACK",
        (true, false, false) => "RED",
        (false, true, false) => "GREEN",
        (true, true, false) => "YELLOW",
        (false, false, true) => "BLUE",
        (true, false, true) => "MAGENTA",
        (false, true, true) => "CYAN",
        (true, true, true) => "WHITE",
    }
}

/// The marker of a spacing attribute, a code at most `ATTRIBUTE_LAST`
/// (REQ-8163), each found by the engine's own constant; a code that names
/// none as its value in hexadecimal. TODO-8170 takes the engine's own names
/// once it publishes them (TODO-8168).
pub(crate) fn attribute_marker(code: u8) -> String {
    let name = match code {
        ALPHA_BLACK..=ALPHA_WHITE => colour_name(code),
        MOSAIC_BLACK..=MOSAIC_WHITE => return format!("[MOSAIC {}]", colour_name(code)),
        FLASH => "FLASH",
        STEADY => "STEADY",
        END_BOX => "END BOX",
        START_BOX => "START BOX",
        NORMAL_SIZE => "NORMAL SIZE",
        DOUBLE_HEIGHT => "DOUBLE HEIGHT",
        DOUBLE_WIDTH => "DOUBLE WIDTH",
        DOUBLE_SIZE => "DOUBLE SIZE",
        CONCEAL => "CONCEAL",
        CONTIGUOUS_MOSAICS => "CONTIGUOUS",
        SEPARATED_MOSAICS => "SEPARATED",
        ESC => "ESC",
        BLACK_BACKGROUND => "BLACK BACKGROUND",
        NEW_BACKGROUND => "NEW BACKGROUND",
        HOLD_MOSAICS => "HOLD",
        RELEASE_MOSAICS => "RELEASE",
        _ => return format!("[{code:02X}]"),
    };
    format!("[{name}]")
}

/// A stored row's codes, seven bits each; a byte that failed parity as a
/// space, as the engine's page writer takes it (the engine's decision E.8).
fn row_codes(page: &StoredPage, row: usize) -> [u8; COLUMNS] {
    let mut codes = [SPACE; COLUMNS];
    for (column, code) in codes.iter_mut().enumerate() {
        let (byte, passed) = page.byte(row, column, ParityPolicy::KeepLastGood);
        *code = if passed { byte & CODE_MASK_7BIT } else { SPACE };
    }
    codes
}

/// Whether the page area shows `row` of a page composed as `grid`: not
/// row 25, which no display row is, nor a row after a row with double
/// height, which that row's lower half covers (EN 300 706 clause 12.2,
/// Table 26 note on double height).
fn displayed(grid: &Grid, row: usize) -> bool {
    row < ROWS && !row.checked_sub(1).is_some_and(|above| grid.row_has_double_height(above))
}

/// The rows the page has: row 0, and each other the store holds.
fn rows_held(page: &StoredPage) -> impl Iterator<Item = usize> + '_ {
    (0..STORED_ROWS).filter(|&row| row == 0 || u8::try_from(row).is_ok_and(|number| page.has_row(number)))
}

/// What a cell shows as text: its glyph's character.
fn glyph_text(cell: &Cell, out: &mut String) {
    match cell.glyph {
        Glyph::Space => out.push(' '),
        Glyph::Char(character) => {
            let unicode = to_unicode(character);
            out.push(unicode.base);
            if let Some(mark) = unicode.combining {
                out.push(mark);
            }
        }
        Glyph::Mosaic { pattern, separated } => out.push(mosaic_to_unicode(pattern, separated)),
    }
}

/// A row's line: its number, then each cell, a spacing attribute as its
/// marker and any other as what `grid` shows in it; a concealed cell as a
/// space unless `revealed`. A row the page area does not show is written
/// as its codes read as text.
fn row_line(page: &StoredPage, grid: &Grid, row: usize, revealed: bool) -> String {
    let codes = row_codes(page, row);
    let shown = displayed(grid, row);
    let plain = latin_text(&codes);
    let mut text = String::new();
    for (column, &code) in codes.iter().enumerate() {
        if row == 0 && column < HEADER_DISPLAY_COLUMN {
            // The header's first columns hold its address and control
            // bits, not text: the page area shows the receiver's there.
            text.push(' ');
        } else if code <= ATTRIBUTE_LAST {
            text.push_str(&attribute_marker(code));
        } else if !shown {
            text.push(plain.get(column).copied().unwrap_or(' '));
        } else {
            match grid.cell(row, column) {
                Some(cell) if revealed || !cell.conceal => glyph_text(cell, &mut text),
                _ => text.push(' '),
            }
        }
    }
    let mut line = format!("{row:02} {}", escaped(&text));
    if !shown {
        line.push_str(NOT_DISPLAYED);
    }
    line
}

/// Empties every row of `page` the page area does not show, as composed
/// in `grid`: only spacing attributes stay.
fn blank_undisplayed(page: &mut StoredPage, grid: &Grid) {
    for row in 0..STORED_ROWS {
        if displayed(grid, row) {
            continue;
        }
        let codes = row_codes(page, row);
        for (column, &code) in codes.iter().enumerate() {
            if code > ATTRIBUTE_LAST {
                set_space(page, row, column);
            }
        }
    }
}

/// REQ-8164 item 3: `page`, composed as `grid`, shows nothing in a
/// concealed cell but a space, or in an attribute's own cell a held
/// mosaic, which a cell not concealed showed first; and holds no text in a
/// row the page area does not show.
fn shows_nothing_concealed(page: &StoredPage, grid: &Grid) -> bool {
    rows_held(page).all(|row| {
        let codes = row_codes(page, row);
        if !displayed(grid, row) {
            return codes.iter().all(|&code| code <= ATTRIBUTE_LAST || code == SPACE);
        }
        codes.iter().enumerate().all(|(column, &code)| match grid.cell(row, column) {
            Some(cell) if cell.conceal && !(row == 0 && column < HEADER_DISPLAY_COLUMN) => {
                cell.glyph.is_blank() || (code <= ATTRIBUTE_LAST && matches!(cell.glyph, Glyph::Mosaic { .. }))
            }
            _ => true,
        })
    })
}

impl Engine {
    /// Writes the source of `page` as this decoder draws it now, the
    /// sub-page its view shows (REQ-8161, REQ-8164); its sub-code, or none
    /// when no complete version of the page is held.
    pub fn page_source(&self, page: u16, out: &mut SourceWriter) -> Option<u16> {
        let view = self.views.get(&page).copied().unwrap_or(View { page, ..View::default() });
        let Some((grid, stored)) = self.grid(page) else {
            out.heading(&format!("Page {page:03X}"));
            out.note("The decoder holds no complete version of this page");
            return None;
        };
        let stored = *stored;
        let sub = stored.key.subcode.value();
        let tti = self.tti_pages.contains(&(page, sub));
        out.heading(&format!("Page {page:03X}, sub-page {sub:04X}"));
        out.text(if tti { "Arrived as a TTI page file" } else { "Arrived as packets" });
        out.text(if view.reveal { REVEALED } else { NOT_REVEALED });
        let source = if view.reveal { Some(stored) } else { self.blanked_for_source(page, &stored, &grid, view) };
        match source {
            Some(source) => {
                let drawn = self.compose(page, &source, view);
                out.heading("Rows: each cell as shown, spacing attributes named");
                for row in rows_held(&source) {
                    out.text(&row_line(&source, &drawn, row, view.reveal));
                }
                let file = page_file(&source);
                if tti {
                    out.heading("TTI: the page file as the engine writes it");
                    let mut bytes = Vec::new();
                    // Writing to memory does not fail.
                    let _ = neoteletext_formats::write::write_tti(&[&file], &mut bytes);
                    for line in bytes.split(|&byte| byte == b'\n') {
                        let line = line.strip_suffix(b"\r").unwrap_or(line);
                        if !line.is_empty() {
                            out.text(&escaped_bytes(line));
                        }
                    }
                }
                out.heading("Packets: as the engine encodes the page");
                neoteletext_formats::encode::encode_page(&file, &mut |packet: Packet| out.text(&protocol::source::packet_text(packet.bytes)));
            }
            None => out.note(WITHHELD),
        }
        self.picture_source(page, sub, out);
        Some(sub)
    }

    /// `stored` with every concealed character blanked, strictly, and
    /// every row the page area does not show emptied, when the result is
    /// checked to show none (REQ-8164 items 2 and 3).
    fn blanked_for_source(&self, page: u16, stored: &StoredPage, original: &Grid, view: View) -> Option<StoredPage> {
        let mut blanked = blank_concealed(stored, original, true, |candidate| self.compose(page, candidate, view));
        blank_undisplayed(&mut blanked, original);
        let check = self.compose(page, &blanked, view);
        shows_nothing_concealed(&blanked, &check).then_some(blanked)
    }

    /// The sub-page's picture stream as kept for drawing it again (PAR-34),
    /// one command a line, split by its renderer's own reader (REQ-8161
    /// item 5).
    fn picture_source(&self, page: u16, sub: u16, out: &mut SourceWriter) {
        let Some((language, offset, bytes)) = self.pictures.stream(page, sub) else { return };
        match language {
            Language::Regis => {
                out.heading("Picture: ReGIS, one command a line");
                regis_lines(bytes, out);
            }
            Language::Naplps => {
                out.heading("Picture: NAPLPS, one instruction or text run a line");
                naplps_lines(bytes, out);
            }
        }
        if offset > 0 {
            out.note(&format!("The stream's first {offset} bytes are no longer held"));
        }
    }
}

/// What begins a macrograph's definition (the VT330/VT340 programmer
/// reference manual, chapter 9): the reader names the definition at the
/// letter after it.
const DEFINITION_PREFIX: &[u8] = b"@:";

/// ReGIS bytes, a line from each command letter the renderer's reader
/// finds at command level, and from each macrograph definition's `@:`
/// (REQ-8161 item 5). The bytes are read one at a time, so that a line
/// breaks at the byte the reader names a part at.
fn regis_lines(bytes: &[u8], out: &mut SourceWriter) {
    let mut reader = regis::Reader::new();
    let mut start = 0_usize;
    for (at, byte) in bytes.iter().enumerate() {
        let mut begins = None;
        reader.read(core::slice::from_ref(byte), &mut |part| match part {
            regis::Part::Command { .. } => begins = Some(at),
            regis::Part::Definition(_) => {
                let prefix = at.saturating_sub(DEFINITION_PREFIX.len());
                let defined = bytes.get(prefix..at) == Some(DEFINITION_PREFIX);
                begins = Some(if defined { prefix } else { at });
            }
            _ => {}
        });
        // A run with no command in it goes on into the next line, so that
        // no line is made longer than a line may be.
        let long = at.saturating_sub(start) >= PICTURE_BYTES_PER_LINE;
        if let Some(begins) = begins.or(long.then_some(at)).filter(|&begins| begins > start) {
            out.text(&escaped_bytes(bytes.get(start..begins).unwrap_or_default()));
            start = begins;
        }
        if out.is_cut() {
            return;
        }
    }
    if start < bytes.len() {
        out.text(&escaped_bytes(bytes.get(start..).unwrap_or_default()));
    }
}

/// The bits of a code's row in the code table: its low four; its column
/// is the four above them (ANSI X3.110 section 4.1, written "2/4").
const ROW_BITS: u32 = 4;

/// How a NAPLPS act is written: its kind, and the column and row of its
/// code in the code table.
fn naplps_act(act: naplps::Act) -> Option<String> {
    let table = |code: u8| format!("{}/{}", code.checked_shr(ROW_BITS).unwrap_or(0), code & NIBBLE_MASK);
    Some(match act {
        naplps::Act::Control0(code) | naplps::Act::Control1(code) => format!("control {}", table(code)),
        naplps::Act::Designation { slot, set } => format!("designation G{slot} {set:?}"),
        naplps::Act::LockingShift { left, slot } => format!("locking shift G{slot} into {}", if left { "GL" } else { "GR" }),
        naplps::Act::OtherEscape => "escape sequence".into(),
        naplps::Act::Opcode(code) => format!("opcode {}", table(code)),
        naplps::Act::MacroCall(code) => format!("macro call {}", table(code)),
        naplps::Act::Character { .. } => return None,
        // The renderer may name more acts than this pin does: the act is
        // still shown, with its bytes.
        _ => "act".into(),
    })
}

/// NAPLPS bytes, a line for each act the renderer's validator reads that
/// is not a character, with its bytes in hexadecimal, and a line for each
/// run of characters, as text (REQ-8161 item 5). TODO-8169 asks the
/// renderer for its opcodes' names.
fn naplps_lines(bytes: &[u8], out: &mut SourceWriter) {
    let mut validator = naplps::Validator::new();
    let mut run = NaplpsRun::default();
    for &byte in bytes {
        let (_, acts) = validator.feed_reading(core::slice::from_ref(&byte));
        match acts.first() {
            Some(naplps::Act::Character { code, .. }) => run.character(char::from(*code), out),
            Some(act) => run.act(naplps_act(*act).unwrap_or_default(), byte, out),
            None => run.operand(byte, out),
        }
        if out.is_cut() {
            return;
        }
    }
    run.flush(out);
}

/// The most bytes one line of a picture's source shows: each is at most
/// four characters (`\xNN`, or two hexadecimal digits and a space), so a
/// line stays within its bound with room for its name; a longer run goes
/// on into the next line.
const PICTURE_BYTES_PER_LINE: usize = protocol::source::MAX_SOURCE_LINE / 4;

/// The NAPLPS line being made: a run of characters, or an act and the
/// bytes that belong to it.
#[derive(Default)]
struct NaplpsRun {
    text: String,
    act: Option<(String, Vec<u8>)>,
}

impl NaplpsRun {
    fn character(&mut self, character: char, out: &mut SourceWriter) {
        if self.act.is_some() || self.text.len() >= PICTURE_BYTES_PER_LINE {
            self.flush(out);
        }
        self.text.push(character);
    }

    fn act(&mut self, name: String, byte: u8, out: &mut SourceWriter) {
        self.flush(out);
        self.act = Some((name, vec![byte]));
    }

    fn operand(&mut self, byte: u8, out: &mut SourceWriter) {
        match self.act.as_mut() {
            Some((_, codes)) if codes.len() < PICTURE_BYTES_PER_LINE => codes.push(byte),
            _ => self.act("operands".into(), byte, out),
        }
    }

    fn flush(&mut self, out: &mut SourceWriter) {
        use std::fmt::Write as _;
        if !self.text.is_empty() {
            out.text(&format!("text \"{}\"", escaped(&self.text)));
            self.text.clear();
        }
        if let Some((name, codes)) = self.act.take() {
            let mut written = name;
            written.push(':');
            for code in codes {
                let _ = write!(written, " {code:02X}");
            }
            out.text(&written);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing, reason = "a test")]

    use super::*;

    fn texts(out: &SourceWriter) -> Vec<&str> {
        out.lines().iter().map(|line| line.text.as_str()).collect()
    }

    /// REQ-8161 item 5: a ReGIS stream is a line for each command the
    /// renderer's reader finds, and for each macrograph definition from
    /// its `@:`, whose body is not read as commands.
    #[test]
    fn a_regis_stream_is_a_command_a_line() {
        let mut out = SourceWriter::new();
        regis_lines(b"P[100,100]V[200,200]@:AT'hi'@;@A", &mut out);
        assert_eq!(texts(&out), ["P[100,100]", "V[200,200]", "@:AT'hi'@;@A"]);
    }

    /// REQ-8161 item 5, REQ-8167 item 3: a run with no command in it is
    /// broken into lines of at most `PICTURE_BYTES_PER_LINE` bytes, each
    /// within a line's bound, never one line of the whole stream.
    #[test]
    fn a_picture_run_with_no_command_is_bounded_as_it_is_made() {
        let run = vec![b'['; PICTURE_BYTES_PER_LINE * 3];
        let mut out = SourceWriter::new();
        regis_lines(&run, &mut out);
        assert_eq!(out.lines().len(), 3);
        assert!(out.lines().iter().all(|line| line.text.len() == PICTURE_BYTES_PER_LINE));
        let text = vec![b'A'; PICTURE_BYTES_PER_LINE * 2];
        let mut out = SourceWriter::new();
        naplps_lines(&text, &mut out);
        assert_eq!(out.lines().len(), 2);
        assert!(out.lines().iter().all(|line| line.text.len() <= protocol::source::MAX_SOURCE_LINE));
    }

    /// REQ-8161 item 5: NAPLPS text is a run of characters a line, as
    /// the renderer's validator reads them.
    #[test]
    fn naplps_text_is_a_run_a_line() {
        let mut out = SourceWriter::new();
        naplps_lines(b"Hello", &mut out);
        assert_eq!(texts(&out), ["text \"Hello\""]);
    }
}
