//! A raw NAPLPS fragment (script-api.md section 7.3, "Raw NAPLPS";
//! REQ-7711, DEC-7713; ANSI X3.110-1983, cited by section): read by the
//! renderer's own reading, a fresh `naplps::Validator`'s
//! `feed_reading`, which records each thing the terminal did as it read
//! the bytes, and refused whole on the first rule it breaks. Nothing here
//! reads NAPLPS a second way: every judgement is made on an [`Act`], an
//! [`Event`] or the [`naplps::Diagnostics`] the renderer gave.
//!
//! **Framing.** The fragment is written between [`ENTRY`] and [`EXIT`].
//! [`ENTRY`] puts the receiver's designations and left half where a
//! fresh validator's power-up state has them, so the receiver reads the
//! fragment exactly as the validator did. [`EXIT`] begins with SUB, which
//! the validator is given after the fragment too: it ends a PDI and
//! cancels any escape, cursor-position, REPEAT or single-shift sequence
//! the fragment left incomplete (sections 6.1.3.3, 6.1.6, 6.2.7.2). Then
//! it puts back the designations and the C1 modes the painter does not
//! track, and the painter forgets the rest, writing it in full when it
//! is next needed.

use naplps::limits::{MAX_PDI_BYTES, MAX_PROCESSED_BYTES, MAX_VERTICES, WORK_CAP};
use naplps::{Act, CharSet, Event, Refusal, Validator};

use super::Fault;
use super::writer::Definitions;

const ESC: u8 = 0x1B;
const SI: u8 = 0x0F;
/// SUB (1/10): a control with no effect of its own, which ends a PDI and
/// every incomplete sequence before it (the renderer's `control0`).
const SUB: u8 = 0x1A;

/// The power-up designations (section 4.3.2, Table 1; the renderer's
/// `Terminal::new`): G0 the primary set, G1 PDI, G2 the supplementary set,
/// G3 the mosaic set; then SI, G0 into the left half.
const DESIGNATIONS: [u8; 13] = [ESC, 0x28, 0x42, ESC, 0x29, 0x57, ESC, 0x2A, 0x7C, ESC, 0x2B, 0x7D, SI];

/// What the host writes before a fragment.
pub const ENTRY: [u8; 13] = DESIGNATIONS;

/// What the host writes after a fragment: SUB, the designations again,
/// then reverse video, underline, word wrap and scroll off (section
/// 6.2.7, by their seven-bit forms ESC 4/9, 5/10, 5/6 and 5/8), which the
/// painter takes as off and does not otherwise write.
pub const EXIT: [u8; 22] = [SUB, ESC, 0x28, 0x42, ESC, 0x29, 0x57, ESC, 0x2A, 0x7C, ESC, 0x2B, 0x7D, SI, ESC, 0x49, ESC, 0x5A, ESC, 0x56, ESC, 0x58];

/// The first byte of the eight-bit form: a fragment is written in the
/// seven-bit form, as the painter writes (rule 1).
const EIGHT_BIT: u8 = 0x80;
/// The C0 controls a fragment may not hold (rule 3): NUL to BEL, which
/// belong to other layers or sound (section 6.1); clear screen (0/12),
/// which is `repaint`'s; DLE to ETB, which belong to other layers; CAN
/// (1/8), which ends the macros being run.
const fn refused_control0(code: u8) -> Option<&'static str> {
    match code {
        0x00..=0x07 => Some("a control of another layer, or BEL"),
        0x0C => Some("clear screen, which is repaint's"),
        0x10..=0x17 => Some("a control of another layer"),
        0x18 => Some("CAN, which ends the macros being run"),
        _ => None,
    }
}
/// The C1 controls a fragment may not hold (rules 2 and 3): the
/// definitions and END (8/0 to 8/5, section 6.2.2 to 6.2.4), and BLINK
/// START and STOP (8/14, 9/14, section 6.2.8).
const fn refused_control1(code: u8) -> Option<&'static str> {
    match code {
        0x80 => Some("DEF MACRO"),
        0x81 => Some("DEFP MACRO"),
        0x82 => Some("DEFT MACRO"),
        0x83 => Some("DEF DRCS"),
        0x84 => Some("DEF TEXTURE"),
        0x85 => Some("END"),
        0x8E => Some("BLINK START"),
        0x9E => Some("BLINK STOP"),
        _ => None,
    }
}
/// The PDI opcodes a fragment holds in some places only (rules 3 to 5;
/// section 5.3.1.1, Figure 9).
const RESET: u8 = 0x20;
const SET_COLOR: u8 = 0x3C;
const WAIT: u8 = 0x3D;
const BLINK: u8 = 0x3F;

/// What an accepted fragment did beside drawing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Read {
    /// The tenths of a second of WAIT it holds.
    pub wait_tenths: u32,
}

fn refuse(what: &str, why: &str) -> Fault {
    Fault::Type(format!("raw: the command {what} {why}"))
}

/// What one act says about the fragment: nothing when it is allowed.
fn judge(act: Act, backdrop: bool, definitions: &dyn Definitions) -> Option<Fault> {
    match act {
        Act::Control0(code) => refused_control0(code).map(|name| refuse(&format!("{name} (0x{code:02X})"), "is not written raw")),
        Act::Control1(code) => refused_control1(code).map(|name| {
            refuse(
                name,
                if code <= 0x85 {
                    "is not written raw: definitions are made with symbol, drcs and texture"
                } else {
                    "is not written raw: blinks are made with colours.blink"
                },
            )
        }),
        Act::Opcode(RESET) => Some(refuse("RESET", "is not written raw")),
        Act::Opcode(BLINK) => Some(refuse("BLINK", "is not written raw: blinks are made with colours.blink")),
        Act::Opcode(code @ (SET_COLOR | WAIT)) if !backdrop => Some(refuse(
            if code == WAIT { "WAIT" } else { "SET COLOR" },
            "is written in the backdrop only: a symbol or definition cannot change the colour map or wait",
        )),
        Act::Designation { set: CharSet::Null, slot } => Some(refuse(&format!("ESC designating G{slot}"), "names a set the renderer does not hold")),
        Act::OtherEscape => Some(refuse("ESC", "begins a sequence that designates and shifts nothing")),
        Act::MacroCall(code) if !definitions.calls(code) => {
            Some(refuse(&format!("macro 0x{code:02X}"), "calls a macro that is not one of this context's symbols"))
        }
        Act::Opcode(_) | Act::Designation { .. } | Act::LockingShift { .. } | Act::Character { .. } | Act::MacroCall(_) => None,
        // An act this host does not know is refused: the check fails
        // closed when the renderer's reading learns something new.
        _ => Some(Fault::Type("raw: the fragment holds something the host does not check".to_owned())),
    }
}

/// The bound a refusal the renderer counted is held to.
const fn bound_of(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::PdiTooLong => "MAX_PDI_BYTES",
        Refusal::TooManyVertices => "MAX_VERTICES",
        Refusal::WorkLimit => "WORK_CAP",
        _ => "MAX_PROCESSED_BYTES",
    }
}

// The bounds a refusal names are the renderer's own.
const _: () = assert!(MAX_PDI_BYTES > 0 && MAX_VERTICES > 0 && MAX_PROCESSED_BYTES > 0 && WORK_CAP > 0);

/// Checks `words` as a raw fragment's bytes, for the backdrop
/// (`backdrop`) or a symbol or definition, whose macro calls
/// `definitions` answers; gives the bytes.
///
/// # Errors
///
/// A `TypeError` naming the command, or a `RangeError` naming the bound,
/// for the first rule the fragment breaks.
pub fn check(words: &[i32], backdrop: bool, definitions: &dyn Definitions) -> Result<(Vec<u8>, Read), Fault> {
    let mut bytes = Vec::with_capacity(words.len().saturating_add(1));
    for (at, word) in words.iter().enumerate() {
        match u8::try_from(*word) {
            Ok(byte) if byte < EIGHT_BIT => bytes.push(byte),
            _ => return Err(Fault::Type(format!("raw: raw NAPLPS is seven-bit codes, 0 to 127, and {word} at {at} is not"))),
        }
    }
    // The validator reads what the receiver reads: the fragment, then the
    // SUB that ends it.
    bytes.push(SUB);
    let mut validator = Validator::new();
    let (events, acts) = validator.feed_reading(&bytes);
    bytes.pop();
    if let Some(fault) = acts.into_iter().find_map(|act| judge(act, backdrop, definitions)) {
        return Err(fault);
    }
    let mut read = Read::default();
    for event in events {
        match event {
            Event::Wait(tenths) => read.wait_tenths = read.wait_tenths.saturating_add(tenths),
            Event::LimitReached => return Err(Fault::Range("MAX_PROCESSED_BYTES: the renderer stopped reading the fragment".to_owned())),
            Event::WorkLimitReached => return Err(Fault::Range("WORK_CAP: drawing the fragment costs more than a stream's whole work allowance".to_owned())),
            // BEL is refused as a control above.
            Event::Bell => {}
        }
    }
    let diagnostics = validator.diagnostics();
    if let Some(offset) = diagnostics.first_passed_over {
        return Err(Fault::Type(format!("raw: the byte at {offset} means nothing to the renderer, which passes it over")));
    }
    if let Some(refusal) = Refusal::ALL.into_iter().find(|refusal| diagnostics.count(*refusal) > 0) {
        return Err(Fault::Range(format!("{}: the renderer refused part of the fragment ({})", bound_of(refusal), refusal.name())));
    }
    Ok((bytes, read))
}

#[cfg(test)]
mod tests {
    use super::{DESIGNATIONS, ENTRY, ESC, EXIT, SUB};

    /// The C1 modes [`EXIT`] turns off, by their seven-bit forms: reverse
    /// video, underline, word wrap and scroll off (section 6.2.7).
    const MODES_OFF: [u8; 8] = [ESC, 0x49, ESC, 0x5A, ESC, 0x56, ESC, 0x58];

    /// What the host writes after a fragment is SUB, the power-up
    /// designations and the modes off, in that order.
    #[test]
    fn the_exit_is_sub_the_designations_and_the_modes_off() {
        let mut exit = vec![SUB];
        exit.extend_from_slice(&DESIGNATIONS);
        exit.extend_from_slice(&MODES_OFF);
        assert_eq!(EXIT.to_vec(), exit);
        assert_eq!(ENTRY, DESIGNATIONS);
    }
}
