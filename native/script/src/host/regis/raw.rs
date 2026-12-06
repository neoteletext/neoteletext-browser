//! A raw ReGIS fragment (script-api.md section 6.3, "Raw ReGIS";
//! REQ-7711, DEC-7713): checked by the renderer's own reader,
//! `regis::Reader`, which reads bytes with the interpreter's own lexer,
//! `@` handling and command table, and refused whole on the first rule
//! it breaks. Nothing here reads ReGIS a second way: every judgement is
//! made on a [`Part`] the renderer's reader found.

use regis::limits::MAX_STRING_BYTES;
use regis::{Part, Reader};

use super::super::{Reply, range, type_error};
use crate::limits::regis::{MAX_FILL_VERTICES, MAX_POINTS};

/// The bytes a fragment may hold: printable ASCII, 2/0 to 7/14, so that
/// nothing in it can end the device control string the picture travels
/// in and quoted text is ASCII (rule 2).
const PRINTABLE: core::ops::RangeInclusive<char> = ' '..='~';
/// The key letters a fragment may write at command level: write
/// controls, position, vector, curve, text and fill (rule 3). `S`, `L`,
/// `R` and `D` are the commands never written inside contents.
const COMMANDS: &[u8] = b"WPVCTF";
/// The key letters a polygon fill's body may hold (the manual's chapter
/// 11; the renderer's `allowed_in_fill`).
const FILL_COMMANDS: &[u8] = b"WPVC";
/// The commands a drawing's contents never hold (script-api.md section
/// 6.3), named in their refusal.
const NEVER_IN_CONTENTS: &[u8] = b"SLRD";
/// Text's option that selects an alphabet (chapter 7), which a fragment
/// may not write (rule 5).
const TEXT_COMMAND: u8 = b'T';
const ALPHABET_OPTION: u8 = b'A';
/// The first macrograph's letter; bit 0 of a calls mask is it.
const FIRST_LETTER: u8 = b'A';

// A fragment's extents bound the vertices a fill inside it traces.
const _: () = assert!(MAX_POINTS <= MAX_FILL_VERTICES);

/// A fragment the host accepts: its bytes, and the macrographs it calls
/// (bit 0 for A).
pub(super) struct Fragment {
    pub(super) bytes: Vec<u8>,
    pub(super) calls: u32,
}

/// What one part found says about the fragment: nothing when it is
/// allowed.
fn judge(part: Part, owns: &dyn Fn(u8) -> bool, coordinates: &mut usize, calls: &mut u32) -> Option<Reply> {
    match part {
        Part::Command { letter, in_fill } => {
            let allowed = if in_fill { FILL_COMMANDS } else { COMMANDS };
            if allowed.contains(&letter) {
                return None;
            }
            let command = char::from(letter);
            Some(Reply::Type(if NEVER_IN_CONTENTS.contains(&letter) {
                format!("raw: the command {command} is never written inside a drawing's contents")
            } else if in_fill && COMMANDS.contains(&letter) {
                format!("raw: the command {command} is not written inside a fill")
            } else {
                format!("raw: {command} is not a ReGIS command")
            }))
        }
        Part::Option { command: TEXT_COMMAND, letter: ALPHABET_OPTION } => {
            Some(type_error("raw: the command T(A…) selects an alphabet; raw text is ASCII in alphabet 0, and text in other scripts is written with text()"))
        }
        Part::Option { .. } | Part::Resynchronisation => None,
        Part::Call(letter) => {
            if owns(letter) {
                *calls |= 1_u32.checked_shl(u32::from(letter.saturating_sub(FIRST_LETTER))).unwrap_or(0);
                None
            } else {
                Some(Reply::Type(format!("raw: the command @{} calls a macrograph this context did not define", char::from(letter))))
            }
        }
        Part::Definition(letter) => {
            Some(Reply::Type(format!("raw: the command @:{} defines a macrograph; macrographs are defined with nt.regis.macrograph", char::from(letter))))
        }
        Part::ClearMacrographs => Some(type_error("raw: the command @. clears the macrographs, which a drawing's contents never do")),
        Part::StrayAt(byte) => Some(Reply::Type(format!("raw: the command @{} is no macrograph operation", char::from(byte)))),
        Part::Extent | Part::PixelVector => {
            *coordinates = coordinates.saturating_add(1);
            (*coordinates > MAX_POINTS).then(|| range("MAX_POINTS", &format!("a raw fragment holds at most {MAX_POINTS} extents and pixel-vector digits")))
        }
        Part::Text { bytes } => (bytes > MAX_STRING_BYTES).then(|| range("MAX_STRING_BYTES", "a quoted string is at most 1,024 bytes")),
        // A part this host does not know is refused: the check fails
        // closed when the renderer's reader learns something new.
        _ => Some(type_error("raw: the fragment holds a part of ReGIS the host does not check")),
    }
}

/// Checks `text` as a raw fragment of a drawing's contents; `owns` says
/// whether a macrograph letter is one the context defined.
///
/// # Errors
///
/// A `TypeError` naming the command, or a `RangeError` naming the bound,
/// for the first rule the fragment breaks.
pub(super) fn check(text: &str, owns: &dyn Fn(u8) -> bool) -> Result<Fragment, Reply> {
    if let Some((at, character)) = text.chars().enumerate().find(|(_, character)| !PRINTABLE.contains(character)) {
        return Err(Reply::Type(format!("raw: raw ReGIS is printable ASCII, and the character U+{:04X} at {at} is not", u32::from(character))));
    }
    let bytes = text.as_bytes();
    let mut reader = Reader::new();
    let (mut fault, mut coordinates, mut calls) = (None, 0, 0);
    let mut found = |part: Part| {
        if fault.is_none() {
            fault = judge(part, owns, &mut coordinates, &mut calls);
        }
    };
    reader.read(bytes, &mut found);
    reader.finish(&mut found);
    if let Some(fault) = fault {
        return Err(fault);
    }
    if !reader.at_rest() {
        return Err(type_error("raw: the fragment leaves a quoted string, extent, parenthesis, macrograph definition or @ open"));
    }
    Ok(Fragment { bytes: bytes.to_vec(), calls })
}
