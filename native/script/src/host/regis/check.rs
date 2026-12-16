//! Reading an encoding back with the renderer's own reader
//! (`regis::Reader`, REQ-7711), before anything is staged: the rules of
//! script-api.md section 6.12 for raw fragments and ReGIS text from the
//! `regis` template (DEC-7818), with each macrograph call expanded as
//! the receiver expands it (VT section 9.3: `@x` is replaced by its body
//! in the byte stream, before the lexer), and the position stack counted
//! (VT sections 4.2.3 and 5.4; DEC-7834 item 41).
//!
//! The host's own writing of typed commands is read too, for the stack
//! and the commands a fill holds; only the rules about what a script
//! wrote (no alphabet selection, section 6.12 rule 5) are kept to the
//! script's text and raw pieces.

use regis::limits::{MAX_MACROGRAPH_DEPTH, MAX_POSITION_STACK, MAX_STRING_BYTES, MAX_TEXT_STACK};
use regis::{Part, Reader};

use super::super::{Reply, range, type_error};
use super::contents::{Kind, Piece, Place};
use crate::limits::regis::{MAX_FILL_VERTICES, MAX_POINTS};

/// Printable ASCII, 2/0 to 7/14 (section 6.12 rule 2).
const PRINTABLE: core::ops::RangeInclusive<char> = ' '..='~';
/// The commands contents hold at command level, and inside a fill's body
/// (section 6.12 rule 3; VT table 1-1 and chapter 11).
const COMMANDS: &[u8] = b"WPVCTF";
const FILL_COMMANDS: &[u8] = b"WPVC";
/// The command the base adds, and the options of it the base may use
/// (section 6.2: A, I and E; scroll is an extent after S, not an option).
const SCREEN: u8 = b'S';
const SCREEN_OPTIONS: &[u8] = b"AIE";
/// The commands never written in contents (`regis-v2.md` rule 3), and L,
/// withdrawn by the owner's DEC-7800.
const LOAD: u8 = b'L';
const NEVER_IN_CONTENTS: &[u8] = b"SRD";
/// The commands whose options B, S and E push and pop the position stack
/// (VT sections 4.2.3 and 5.4).
const STACKING: &[u8] = b"PV";
const BEGIN_BOUNDED: u8 = b'B';
const BEGIN_UNBOUNDED: u8 = b'S';
const END: u8 = b'E';
/// T's alphabet option (VT section 7.3).
const TEXT_COMMAND: u8 = b'T';
const ALPHABET_OPTION: u8 = b'A';
/// T's temporary text control options: B saves the text controls and E
/// restores them (VT section 7.10).
const TEXT_SAVE: u8 = b'B';
const TEXT_RESTORE: u8 = b'E';

const _: () = assert!(MAX_POINTS <= MAX_FILL_VERTICES, "a raw fragment's points fit in one fill");

/// A macrograph of the context, as a call expands it.
pub(super) trait Macrographs {
    /// The pieces of the body `letter` names, if the context defined it.
    fn body(&self, letter: u8) -> Option<&[Piece]>;
}

/// The state of one reading.
struct Reading<'a> {
    place: Place,
    macrographs: &'a dyn Macrographs,
    reader: Reader,
    stack: usize,
    /// The text controls saved by T(B) and not yet restored by T(E).
    text_stack: usize,
    depth: usize,
    fault: Option<Reply>,
}

/// The name of a command letter, for an error.
fn named(letter: u8) -> char {
    char::from(letter)
}

impl Reading<'_> {
    /// Judges one part; `script` when the script wrote it.
    fn judge(&mut self, part: Part, script: bool) -> Option<Reply> {
        match part {
            Part::Command { letter, in_fill } => {
                let allowed = if in_fill { FILL_COMMANDS } else { COMMANDS };
                if allowed.contains(&letter) || (letter == SCREEN && !in_fill && self.place == Place::Base) {
                    return None;
                }
                Some(Reply::Type(if letter == LOAD {
                    "the command L loads a character set, which NeoTeletext does not offer (DEC-7800; VT chapter 8)".to_owned()
                } else if NEVER_IN_CONTENTS.contains(&letter) {
                    format!(
                        "the command {} is never written in a drawing's contents (regis-v2.md rule 3; section 6.12 rule 3); the base's S is nt.regis.screen",
                        named(letter)
                    )
                } else if in_fill && COMMANDS.contains(&letter) {
                    format!("the command {} is not written inside a fill (VT chapter 11; section 6.12 rule 3)", named(letter))
                } else {
                    format!("{} is not a ReGIS command (VT table 1-1)", named(letter))
                }))
            }
            Part::Option { command: SCREEN, letter } => (!SCREEN_OPTIONS.contains(&letter))
                .then(|| Reply::Type(format!("S({}…) is not one of the base's options A, scroll, I and E (section 6.2)", named(letter)))),
            Part::Option { command: TEXT_COMMAND, letter: ALPHABET_OPTION } if script => Some(type_error(
                "T(A…) selects an alphabet; ReGIS text is drawn in alphabet 0, and text in other scripts is { text, options: { language } } (section 6.12 rule 5; DEC-7800)",
            )),
            // The receiver keeps at most MAX_TEXT_STACK saved controls and
            // drops a save past them (the renderer's `machine/text.rs`), so
            // a later restore would not give back what the script saved
            // (TODO-8123). A restore with nothing saved does nothing there
            // (VT section 7.10 gives no fault), so it is not refused.
            Part::Option { command: TEXT_COMMAND, letter: TEXT_SAVE } => {
                self.text_stack = self.text_stack.saturating_add(1);
                (self.text_stack > MAX_TEXT_STACK)
                    .then(|| range("MAX_TEXT_STACK", &format!("the text controls are saved by T(B) at most {MAX_TEXT_STACK} deep (VT section 7.10)")))
            }
            Part::Option { command: TEXT_COMMAND, letter: TEXT_RESTORE } => {
                self.text_stack = self.text_stack.saturating_sub(1);
                None
            }
            Part::Option { command, letter } if STACKING.contains(&command) => {
                if letter == BEGIN_BOUNDED || letter == BEGIN_UNBOUNDED {
                    self.stack = self.stack.saturating_add(1);
                    (self.stack > MAX_POSITION_STACK)
                        .then(|| range("MAX_POSITION_STACK", &format!("the position stack holds at most {MAX_POSITION_STACK} entries (VT section 4.2.3)")))
                } else if letter == END {
                    match self.stack.checked_sub(1) {
                        Some(stack) => {
                            self.stack = stack;
                            None
                        }
                        None => Some(type_error("UNBALANCED_STACK: (E) ends a position stack no (B) or (S) began (VT section 4.2.3; DEC-7834 item 41)")),
                    }
                } else {
                    None
                }
            }
            Part::Option { .. } | Part::Resynchronisation | Part::Extent | Part::PixelVector => None,
            Part::Call(letter) => self.call(letter),
            Part::Definition(letter) => {
                Some(Reply::Type(format!("@:{} defines a macrograph; macrographs are defined with nt.regis.macrograph (section 6.12 rule 4)", named(letter))))
            }
            Part::ClearMacrographs => Some(type_error("@. clears the macrographs, which contents never do (section 6.12 rule 4)")),
            Part::StrayAt(byte) => Some(Reply::Type(format!("@{} is no macrograph operation (section 6.12 rule 4; VT chapter 9)", named(byte)))),
            Part::Text { bytes } => {
                (bytes > MAX_STRING_BYTES).then(|| range("MAX_STRING_BYTES", &format!("a quoted string is at most {MAX_STRING_BYTES} bytes (VT section 7.2)")))
            }
            _ => Some(type_error("the contents hold a part of ReGIS the host does not check")),
        }
    }

    /// Expands the call of `letter`: the body is read where the call
    /// stands, as the receiver reads it (VT section 9.3).
    fn call(&mut self, letter: u8) -> Option<Reply> {
        let macrographs = self.macrographs;
        let Some(body) = macrographs.body(letter) else {
            return Some(Reply::Type(format!("@{} calls a macrograph this context did not define (section 6.12 rule 4; DEC-7713 item 5)", named(letter))));
        };
        self.depth = self.depth.saturating_add(1);
        if self.depth > MAX_MACROGRAPH_DEPTH {
            return Some(range(
                "MAX_MACROGRAPH_DEPTH",
                &format!("macrographs call one another at most {MAX_MACROGRAPH_DEPTH} deep, and never themselves (VT section 9.3)"),
            ));
        }
        for piece in body {
            // The body's own rules about what a script wrote were judged
            // when it was defined; here it is read for where it stands.
            self.feed(&piece.bytes, false);
        }
        self.depth = self.depth.saturating_sub(1);
        None
    }

    /// Reads `bytes` one at a time, so that a call found is expanded
    /// before the byte after it is read.
    fn feed(&mut self, bytes: &[u8], script: bool) {
        let mut parts = Vec::new();
        for byte in bytes {
            if self.fault.is_some() {
                return;
            }
            parts.clear();
            self.reader.read(core::slice::from_ref(byte), &mut |part| parts.push(part));
            for part in parts.drain(..) {
                // A call's body is read inside `judge`, and a fault found
                // there is already held: the first fault is kept, never
                // replaced by the call's own verdict (TODO-8129).
                if self.fault.is_none()
                    && let Some(fault) = self.judge(part, script)
                {
                    self.fault.get_or_insert(fault);
                }
            }
        }
    }
}

/// Reads `pieces` back whole, as the receiver will, with `macrographs`
/// expanded at their calls.
///
/// # Errors
/// The `TypeError` or `RangeError` of the first rule of section 6.12 the
/// contents break, or of an unbalanced position stack.
pub(super) fn contents(pieces: &[Piece], place: Place, macrographs: &dyn Macrographs) -> Result<(), Reply> {
    let mut reading = Reading { place, macrographs, reader: Reader::new(), stack: 0, text_stack: 0, depth: 0, fault: None };
    for piece in pieces {
        reading.feed(&piece.bytes, piece.kind != Kind::Typed);
    }
    let mut parts = Vec::new();
    reading.reader.finish(&mut |part| parts.push(part));
    for part in parts {
        if reading.fault.is_none()
            && let Some(fault) = reading.judge(part, true)
        {
            reading.fault.get_or_insert(fault);
        }
    }
    if let Some(fault) = reading.fault {
        return Err(fault);
    }
    if !reading.reader.at_rest() {
        return Err(type_error("the contents end with a quoted string, extent, parenthesis or @ open (section 6.12 rule 6; VT section 1.3)"));
    }
    if reading.stack != 0 {
        return Err(Reply::Type(format!(
            "UNBALANCED_STACK: the contents leave {} position stack entr{} open; each (B) or (S) is ended by (E) in the same contents (VT section 4.2.3; DEC-7834 item 41)",
            reading.stack,
            if reading.stack == 1 { "y" } else { "ies" }
        )));
    }
    Ok(())
}

/// A fragment read alone: its calls expand to nothing here, and are
/// judged in the whole reading.
struct NoBodies;

impl Macrographs for NoBodies {
    fn body(&self, _: u8) -> Option<&[Piece]> {
        Some(&[])
    }
}

/// Checks one raw fragment by itself (section 6.12): printable ASCII,
/// the commands of `place`, no alphabet selection, no macrograph
/// definition or clear, at most `MAX_POINTS` extents and pixel-vector
/// digits, and at rest at its end. Calls are judged in the whole reading.
///
/// # Errors
/// The `TypeError` or `RangeError` of the first rule it breaks, prefixed
/// "raw: ".
pub(super) fn raw(text: &str, place: Place) -> Result<(), Reply> {
    if let Some((at, character)) = text.chars().enumerate().find(|(_, character)| !PRINTABLE.contains(character)) {
        return Err(Reply::Type(format!(
            "raw: raw ReGIS is printable ASCII (section 6.12 rule 2), and the character U+{:04X} at {at} is not",
            u32::from(character)
        )));
    }
    let mut reading = Reading { place, macrographs: &NoBodies, reader: Reader::new(), stack: 0, text_stack: 0, depth: 0, fault: None };
    let mut points = 0_usize;
    let mut parts = Vec::new();
    reading.reader.read(text.as_bytes(), &mut |part| parts.push(part));
    reading.reader.finish(&mut |part| parts.push(part));
    for part in parts {
        if matches!(part, Part::Extent | Part::PixelVector) {
            points = points.saturating_add(1);
            if points > MAX_POINTS {
                return Err(range(
                    "MAX_POINTS",
                    &format!("raw: a raw fragment holds at most {MAX_POINTS} extents and pixel-vector digits (section 6.12 rule 7)"),
                ));
            }
        }
        if let Some(fault) = reading.judge(part, true) {
            return Err(match fault {
                Reply::Type(text) => Reply::Type(format!("raw: {text}")),
                Reply::Range(text) => Reply::Range(format!("raw: {text}")),
                other => other,
            });
        }
    }
    if !reading.reader.at_rest() {
        return Err(type_error("raw: the fragment leaves a quoted string, extent, parenthesis, macrograph definition or @ open (section 6.12 rule 6)"));
    }
    Ok(())
}

/// Checks that a macrograph's body, to be defined under `letter`, does
/// not call itself (section 6.8: macrographs "never call themselves";
/// VT section 9.1), so that the call is refused where it is written and
/// not only when a drawing calls it and it is read to its depth
/// (TODO-8129). Every piece is read, the host's typed calls too, with one
/// reader, as the receiver reads the joined body.
///
/// # Errors
/// A `TypeError` naming the rule.
pub(super) fn calls_itself(pieces: &[Piece], letter: u8) -> Result<(), Reply> {
    let mut reader = Reader::new();
    let mut found = false;
    for piece in pieces {
        reader.read(&piece.bytes, &mut |part| found |= part == Part::Call(letter.to_ascii_uppercase()));
    }
    reader.finish(&mut |part| found |= part == Part::Call(letter.to_ascii_uppercase()));
    if found {
        return Err(Reply::Type(format!("a macrograph's body never calls the macrograph itself, @{} (section 6.8; VT section 9.1)", named(letter))));
    }
    Ok(())
}

/// Checks a macrograph's body at its definition (section 6.8): printable
/// ASCII, no definition or clear (a call of itself is [`calls_itself`]),
/// and at most
/// `MAX_MACROGRAPH_BYTES`. The rest is checked where it is called, since
/// a body may be part of a command (VT section 9.1).
///
/// # Errors
/// A `TypeError` or `RangeError` naming the rule.
pub(super) fn body(pieces: &[Piece]) -> Result<(), Reply> {
    let size = pieces.iter().map(|piece| piece.bytes.len()).fold(0_usize, usize::saturating_add);
    if size > regis::limits::MAX_MACROGRAPH_BYTES {
        return Err(range("MAX_MACROGRAPH_BYTES", &format!("a macrograph's body is at most {} bytes (VT section 9.1)", regis::limits::MAX_MACROGRAPH_BYTES)));
    }
    for piece in pieces.iter().filter(|piece| piece.kind != Kind::Typed) {
        let mut fault = None;
        let mut reader = Reader::new();
        reader.read(&piece.bytes, &mut |part| {
            if fault.is_none() {
                fault = match part {
                    Part::Definition(_) | Part::ClearMacrographs => {
                        Some(type_error("a macrograph's body defines or clears no macrograph (section 6.8; VT section 9.1)"))
                    }
                    Part::Option { command: TEXT_COMMAND, letter: ALPHABET_OPTION } => {
                        Some(type_error("T(A…) selects an alphabet; ReGIS text is drawn in alphabet 0 (section 6.12 rule 5; DEC-7800)"))
                    }
                    Part::Command { letter: LOAD, .. } => {
                        Some(type_error("the command L loads a character set, which NeoTeletext does not offer (DEC-7800; VT chapter 8)"))
                    }
                    _ => None,
                };
            }
        });
        if let Some(fault) = fault {
            return Err(fault);
        }
    }
    Ok(())
}
