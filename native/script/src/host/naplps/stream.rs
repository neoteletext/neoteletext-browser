//! The NAPLPS stream encoder (script-api.md sections 7.1 to 7.7 and 7.12;
//! TODO-7734 step 3): a strict JSON `NaplpsInstruction[]` written as the
//! presentation-layer bytes of ANSI X3.110-1983, cited here by clause.
//!
//! **Coordinates** are the standard's (clause 4.2.2): fractions of the
//! unit screen, y upward, each a two's complement binary fraction from -1
//! inclusive to 1 exclusive (clause 5.3.1.1), written at the multi-value
//! length of the DOMAIN in force (clause 5.3.2.2.3, Table 5) and truncated
//! to the step below, Appendix B's "eliminating unrepresentable least
//! significant bits". The host keeps every coordinate it tracks at the
//! longest length's precision, eight bytes, so that a value written at
//! any length is held exactly.
//!
//! **The presentation state** ([`State`]) is tracked so that only what
//! differs is written where the host writes state of its own (`gridText`,
//! the colour map, a texture's mask) and so that the host can check what
//! depends on it (INCREMENTAL POINT's rows, a macro's lengths). A part
//! the host cannot know (after raw bytes, inside a definition that runs
//! in a state not yet known) is `None`, and nothing is assumed of it.
//!
//! An [`Encoder`] writes into its own copy of the state and its own
//! buffer; the caller keeps them only when the whole call succeeded, so a
//! refused call changes nothing (script-api.md section 3.8).

use naplps::Palette;
use naplps::limits::{MAX_PDI_BYTES, MAX_VERTICES};
use naplps::operand::{Domain, Reader};
use naplps::{Rounding, multi_value_operand, unit_steps};

use super::limits::MIN_BLINK_CYCLE_TENTHS;
use super::raw;
use super::writer::{self, Run};
use crate::host::Reply;
use crate::json::{self, Fields, Path, Value};

/// The standard's name in errors: every refusal names the clause it
/// follows (script-api.md section 3.8).
pub const STANDARD: &str = "ANSI X3.110";
/// The call errors name where the caller gives none.
const CALL: &str = "nt.naplps";

/// The byte that names programmable mask A in DEF TEXTURE, 4/1 (clause 6.2.4).
pub const FIRST_TEXTURE: u8 = 0x41;

/// The C0 codes the encoder writes (clause 6.1, Figure 64).
pub mod c0 {
    /// APB, active position back (clause 6.1.2.1).
    pub const APB: u8 = 0x08;
    /// APF, active position forward (clause 6.1.2.2).
    pub const APF: u8 = 0x09;
    /// APD, active position down (clause 6.1.2.3).
    pub const APD: u8 = 0x0A;
    /// APU, active position up (clause 6.1.2.3).
    pub const APU: u8 = 0x0B;
    /// CS, clear screen (clause 6.1.2.6).
    pub const CS: u8 = 0x0C;
    /// APR, active position return (clause 6.1.2.5).
    pub const APR: u8 = 0x0D;
    /// SO, shift out: G1 into the left half (clause 6.1.3.1).
    pub const SO: u8 = 0x0E;
    /// SI, shift in: G0 into the left half (clause 6.1.3.1).
    pub const SI: u8 = 0x0F;
    /// CAN, cancel (clause 6.1.6.3).
    pub const CAN: u8 = 0x18;
    /// SS2, single shift 2 (clause 6.1.3.3).
    pub const SS2: u8 = 0x19;
    /// SUB, which ends a PDI and does nothing else (clause 6.1.6.4).
    pub const SUB: u8 = 0x1A;
    /// ESC (clause 6.1.4).
    pub const ESC: u8 = 0x1B;
    /// APS, active position set (clause 6.1.2.4).
    pub const APS: u8 = 0x1C;
    /// SS3, single shift 3 (clause 6.1.3.3).
    pub const SS3: u8 = 0x1D;
    /// APH, active position home (clause 6.1.2.8).
    pub const APH: u8 = 0x1E;
    /// NSR, non-selective reset (clause 6.1.6.5).
    pub const NSR: u8 = 0x1F;
}

/// The C1 codes the encoder writes, as the final byte after ESC in the
/// seven-bit form: column 8 is ESC 4/x and column 9 ESC 5/x (clause 4.3,
/// clause 6.2, Figure 65).
pub mod c1 {
    /// DEF MACRO, 8/0 (clause 6.2.2.1).
    pub const DEF_MACRO: u8 = 0x40;
    /// DEFP MACRO, 8/1 (clause 6.2.2.2).
    pub const DEFP_MACRO: u8 = 0x41;
    /// DEF DRCS, 8/3 (clause 6.2.3).
    pub const DEF_DRCS: u8 = 0x43;
    /// DEF TEXTURE, 8/4 (clause 6.2.4).
    pub const DEF_TEXTURE: u8 = 0x44;
    /// END, 8/5 (clause 6.2.5).
    pub const END: u8 = 0x45;
    /// REPEAT, 8/6 (clause 6.2.7.2).
    pub const REPEAT: u8 = 0x46;
    /// REPEAT TO EOL, 8/7 (clause 6.2.7.3).
    pub const REPEAT_TO_END_OF_LINE: u8 = 0x47;
    /// REVERSE VIDEO, 8/8 (clause 6.2.7.4).
    pub const REVERSE_VIDEO: u8 = 0x48;
    /// NORMAL VIDEO, 8/9 (clause 6.2.7.5).
    pub const NORMAL_VIDEO: u8 = 0x49;
    /// SMALL TEXT, 8/10 (clause 6.2.7.6).
    pub const SMALL_TEXT: u8 = 0x4A;
    /// MEDIUM TEXT, 8/11 (clause 6.2.7.7).
    pub const MEDIUM_TEXT: u8 = 0x4B;
    /// NORMAL TEXT, 8/12 (clause 6.2.7.8).
    pub const NORMAL_TEXT: u8 = 0x4C;
    /// DOUBLE HEIGHT, 8/13 (clause 6.2.7.9).
    pub const DOUBLE_HEIGHT: u8 = 0x4D;
    /// BLINK START, 8/14 (clause 6.2.8.1).
    pub const BLINK_START: u8 = 0x4E;
    /// DOUBLE SIZE, 8/15 (clause 6.2.7.10).
    pub const DOUBLE_SIZE: u8 = 0x4F;
    /// WORD WRAP ON, 9/5 (clause 6.2.7.11).
    pub const WORD_WRAP_ON: u8 = 0x55;
    /// WORD WRAP OFF, 9/6 (clause 6.2.7.12).
    pub const WORD_WRAP_OFF: u8 = 0x56;
    /// SCROLL ON, 9/7 (clause 6.2.7.13).
    pub const SCROLL_ON: u8 = 0x57;
    /// SCROLL OFF, 9/8 (clause 6.2.7.14).
    pub const SCROLL_OFF: u8 = 0x58;
    /// UNDERLINE START, 9/9 (clause 6.2.7.15).
    pub const UNDERLINE_START: u8 = 0x59;
    /// UNDERLINE STOP, 9/10 (clause 6.2.7.16).
    pub const UNDERLINE_STOP: u8 = 0x5A;
    /// BLINK STOP, 9/14 (clause 6.2.8.2).
    pub const BLINK_STOP: u8 = 0x5E;
}

/// The PDI opcodes (clause 5.3.1.1, Figure 9 and Figure 13).
pub mod opcode {
    /// RESET, 2/0 (clause 5.3.2.9).
    pub const RESET: u8 = 0x20;
    /// DOMAIN, 2/1 (clause 5.3.2.2).
    pub const DOMAIN: u8 = 0x21;
    /// TEXT, 2/2 (clause 5.3.2.3).
    pub const TEXT: u8 = 0x22;
    /// TEXTURE, 2/3 (clause 5.3.2.4).
    pub const TEXTURE: u8 = 0x23;
    /// POINT SET (ABSOLUTE), 2/4; the relative form is the next code (clause 5.3.3.1).
    pub const POINT_SET: u8 = 0x24;
    /// POINT (ABSOLUTE), 2/6 (clause 5.3.3.1.4).
    pub const POINT: u8 = 0x26;
    /// LINE (ABSOLUTE), 2/8 (clause 5.3.3.2.2).
    pub const LINE: u8 = 0x28;
    /// SET & LINE (ABSOLUTE), 2/10 (clause 5.3.3.2.4).
    pub const SET_LINE: u8 = 0x2A;
    /// ARC (OUTLINED), 2/12 (clause 5.3.3.3.2).
    pub const ARC: u8 = 0x2C;
    /// SET & ARC (OUTLINED), 2/14 (clause 5.3.3.3.4).
    pub const SET_ARC: u8 = 0x2E;
    /// RECTANGLE (OUTLINED), 3/0 (clause 5.3.3.4.2).
    pub const RECTANGLE: u8 = 0x30;
    /// SET & RECTANGLE (OUTLINED), 3/2 (clause 5.3.3.4.4).
    pub const SET_RECTANGLE: u8 = 0x32;
    /// POLYGON (OUTLINED), 3/4 (clause 5.3.3.5.2).
    pub const POLYGON: u8 = 0x34;
    /// SET & POLYGON (OUTLINED), 3/6 (clause 5.3.3.5.4).
    pub const SET_POLYGON: u8 = 0x36;
    /// FIELD, 3/8 (clause 5.3.3.6.2).
    pub const FIELD: u8 = 0x38;
    /// INCREMENTAL POINT, 3/9 (clause 5.3.3.6.3).
    pub const INCREMENTAL_POINT: u8 = 0x39;
    /// INCREMENTAL LINE, 3/10 (clause 5.3.3.6.4).
    pub const INCREMENTAL_LINE: u8 = 0x3A;
    /// INCREMENTAL POLYGON (FILLED), 3/11 (clause 5.3.3.6.5).
    pub const INCREMENTAL_POLYGON: u8 = 0x3B;
    /// SET COLOR, 3/12 (clause 5.3.2.5).
    pub const SET_COLOR: u8 = 0x3C;
    /// WAIT, 3/13 (clause 5.3.2.8).
    pub const WAIT: u8 = 0x3D;
    /// SELECT COLOR, 3/14 (clause 5.3.2.6).
    pub const SELECT_COLOR: u8 = 0x3E;
    /// BLINK, 3/15 (clause 5.3.2.7).
    pub const BLINK: u8 = 0x3F;
    /// The relative form of POINT SET, POINT, LINE and SET & LINE, and the
    /// filled form of ARC, SET & ARC, RECTANGLE, SET & RECTANGLE, POLYGON
    /// and SET & POLYGON: b1 set (Figure 13).
    pub const OTHER_FORM: u8 = 1;
}

/// The bit every operand byte carries, b7, which puts it in columns 4 to 7
/// (clause 5.3.1.1: "If b7 is set to 1, numeric data ... is indicated").
pub const DATA_BIT: u8 = 0x40;
/// The six data bits of an operand byte, b6 to b1 (clause 5.3.1.1).
pub const DATA_BITS: u32 = 6;
/// The largest value of an operand byte's data bits.
const DATA_MASK: u8 = 0x3F;
/// The bits of each axis a byte of a two-dimensional multi-value operand
/// carries (clause 5.3.1.1, Figure 11).
const AXIS_BITS_PER_BYTE: u32 = 3;
/// The bits of each primary a byte of a colour carries (Figure 12).
const PRIMARY_BITS_PER_BYTE: u32 = 2;
/// The longest multi-value operand, and the precision the host tracks
/// coordinates at (clause 5.3.2.2.3, Table 5).
pub const MAX_MULTI_BYTES: u8 = 8;
/// The longest single-value operand (clause 5.3.2.2.2, Table 4).
pub const MAX_SINGLE_BYTES: u8 = 4;
/// The power-up lengths (clause 5.3.2.2: three-byte multi-values,
/// one-byte single values).
pub const DEFAULT_LENGTHS: Lengths = Lengths::POWER_UP;
/// The fraction bits of a tracked coordinate: one sign bit and 23 of
/// fraction at eight bytes.
const TRACKED_FRACTION_BITS: u32 = AXIS_BITS_PER_BYTE * MAX_MULTI_BYTES as u32 - 1;
/// The colour map's address bits: 16 entries (DEC-5767), N = 4.
pub const ENTRY_BITS: u32 = 4;
/// The colour map's entries.
pub const ENTRIES: u8 = 1 << ENTRY_BITS;
/// The most tenths of a second one byte of WAIT or BLINK holds: six bits
/// (clauses 5.3.2.7.3 and 5.3.2.8.2).
pub const MAX_TENTHS_A_BYTE: u32 = DATA_MASK as u32;
/// WAIT's fixed-format byte, 1011100 (clause 5.3.2.8.2, Figure 28).
const WAIT_FORMAT: u8 = 0x5C;
/// The most a packing counter may be (clause 5.3.3.6.3: "1 to 48, inclusive").
pub const MAX_PACKING_COUNTER: u32 = 48;
/// The designation sequences' intermediate bytes: a 94-character set into
/// G0, G1, G2 and G3 (clause 4.3.2, Table 1).
const INTO_G2: u8 = 0x2A;
const INTO_G3: u8 = 0x2B;
/// The final bytes of the supplementary, mosaic, macro and DRCS sets
/// (clause 4.3.2, Table 1).
const SUPPLEMENTARY_SET: u8 = 0x7C;
const MOSAIC_SET: u8 = 0x7D;
const MACRO_SET: u8 = 0x7A;
const DRCS_SET: u8 = 0x7B;
/// APS's row and column bytes are columns 2 to 7, the value counted from
/// 2/0 (clause 6.1.2.4).
const APS_FIRST: u8 = 0x20;
/// The largest row or column APS names: 2/0 to 7/15.
pub const MAX_APS: i64 = 95;
/// NSR's and REPEAT's bytes are columns 4 to 7, the value counted from 4/0
/// (clauses 6.1.6.5 and 6.2.7.2).
const NSR_FIRST: u8 = DATA_BIT;
/// The largest row or column NSR names, and the largest count of REPEAT.
pub const MAX_NSR: i64 = 63;
/// The mosaic set's codes (clause 5.4, Figure 62): 2/0 to 3/15, 5/15 and
/// 6/0 to 7/15.
const MOSAIC_CODES: [core::ops::RangeInclusive<i64>; 3] = [0x20..=0x3F, 0x5F..=0x5F, 0x60..=0x7F];

/// The operand lengths DOMAIN sets (clause 5.3.2.2.2 and 5.3.2.2.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lengths {
    /// Bytes of a multi-value operand, 1 to 8.
    pub multi: u8,
    /// Bytes of a single-value operand, 1 to 4.
    pub single: u8,
}

impl Lengths {
    /// The power-up lengths (clause 5.3.2.2): three-byte multi-values,
    /// one-byte single values.
    pub const POWER_UP: Self = Self { multi: 3, single: 1 };

    /// DOMAIN's fixed-format byte for these lengths in two dimensions
    /// (clause 5.3.2.2, Figure 14: b2 b1 the single-value bytes less one,
    /// b5 b4 b3 the multi-value bytes less one, b6 zero for two dimensions).
    #[must_use]
    pub fn domain_byte(self) -> u8 {
        let multi = self.multi.saturating_sub(1) & 0b111;
        let single = self.single.saturating_sub(1) & 0b11;
        DATA_BIT | (multi << 2) | single
    }

    /// The renderer's reading of these lengths, for reading back.
    #[must_use]
    pub fn domain(self) -> Domain {
        Domain::from_byte(self.domain_byte())
    }

    /// The fraction bits of a coordinate at these lengths.
    pub(super) const fn fraction_bits(self) -> u32 {
        AXIS_BITS_PER_BYTE.saturating_mul(self.multi as u32).saturating_sub(1)
    }

    /// How many tracked steps one step at these lengths is.
    pub(super) fn step(self) -> i64 {
        1_i64.checked_shl(TRACKED_FRACTION_BITS.saturating_sub(self.fraction_bits())).unwrap_or(1)
    }
}

/// A point of the unit screen, or a displacement, at the tracked
/// precision: 2^23 steps to the unit.
pub type Tracked = (i64, i64);

/// The colour mode and what is selected (clause 5.3.2.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Colour mode 0: colours drawn by value.
    Direct,
    /// Colour mode 1: the entry drawn with.
    Map(u8),
    /// Colour mode 2: the entry drawn with, on the background entry.
    MapWithBackground(u8, u8),
}

/// TEXT's attributes (clause 5.3.2.3): each as its bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextAttributes {
    /// The character field, at the tracked precision.
    pub field: Tracked,
    /// Rotation in quarter turns counterclockwise, b2 b1 of byte 1 (5.3.2.3.2).
    pub rotation: u8,
    /// Path, b4 b3 of byte 1 (5.3.2.3.3).
    pub path: u8,
    /// Intercharacter spacing, b6 b5 of byte 1 (5.3.2.3.4).
    pub spacing: u8,
    /// Interrow spacing, b2 b1 of byte 2 (5.3.2.3.5).
    pub rows: u8,
    /// The move attributes, b4 b3 of byte 2 (5.3.2.3.7, Table 10).
    pub motion: u8,
}

/// TEXT's defaults (clause 5.3.2.3): a field of 1/40 by 5/128, rotation 0,
/// path right, spacing 1, interrow 1, cursor and drawing point together.
fn default_text() -> TextAttributes {
    TextAttributes { field: (tracked_ratio(1, 40), tracked_ratio(5, 128)), rotation: 0, path: 0, spacing: 0, rows: 0, motion: MOTION_TOGETHER }
}

/// TEXT's move attribute "cursor and drawing point move together" (Table 10).
const MOTION_TOGETHER: u8 = 0b00;
/// "cursor leads" (Table 10).
const MOTION_CURSOR_LEADS: u8 = 0b01;

/// TEXTURE's attributes (clause 5.3.2.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureAttributes {
    /// Line texture, b2 b1 (Table 12).
    pub line: u8,
    /// Texture pattern, b6 b5 b4 (Table 13).
    pub fill: u8,
    /// Highlight, b3 (5.3.2.4.4).
    pub highlight: bool,
    /// The mask size, at the tracked precision.
    pub mask: Tracked,
}

/// TEXTURE's defaults (clause 5.3.2.9, Table 14's texture bit): solid line
/// and fill, no highlight, a mask of 1/40 by 5/128.
fn default_texture() -> TextureAttributes {
    TextureAttributes { line: 0, fill: 0, highlight: false, mask: (tracked_ratio(1, 40), tracked_ratio(5, 128)) }
}

/// The active field (clause 5.3.3.6.2): the whole unit screen, or an
/// origin and a size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveField {
    /// FIELD with no operands: the full unit screen, origin (0, 0).
    Screen,
    /// An origin and a signed size.
    Rectangle {
        /// The origin, absolute.
        origin: Tracked,
        /// The size, either sign.
        size: Tracked,
    },
}

/// What the receiver holds after the bytes written so far: `None` where
/// the host does not know.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    /// DOMAIN's lengths: always known, because the host writes them back
    /// where something it cannot read changed them (section 7.12).
    pub lengths: Lengths,
    /// The logical pel (clause 5.3.2.2.6).
    pub pel: Option<Tracked>,
    /// The drawing point.
    pub point: Option<Tracked>,
    /// The active field.
    pub field: Option<ActiveField>,
    /// The colour mode and selection.
    pub mode: Option<Mode>,
    /// TEXT.
    pub text: Option<TextAttributes>,
    /// TEXTURE.
    pub texture: Option<TextureAttributes>,
    /// Whether the PDI set is in use in the left half (SO), when known.
    pub pdi_in_use: Option<bool>,
    /// The colour map the host's calls and the typed instructions changed,
    /// modelled by the renderer's own [`Palette`]; `false` once something
    /// the host cannot read may have changed it.
    pub palette: Palette,
    /// Whether [`State::palette`] is the receiver's.
    pub palette_known: bool,
}

impl State {
    /// The power-up state (clause 5.3.2.9 and each attribute's default):
    /// what the first paint of a page starts from, and what NSR and RESET
    /// return parts of.
    #[must_use]
    pub fn power_up() -> Self {
        Self {
            lengths: DEFAULT_LENGTHS,
            pel: Some((0, 0)),
            point: Some((0, 0)),
            field: Some(ActiveField::Screen),
            // Section 5.3.2.6: colour mode 0 at power-up, drawing in white.
            mode: Some(Mode::Direct),
            text: Some(default_text()),
            texture: Some(default_texture()),
            pdi_in_use: Some(false),
            palette: Palette::new(ENTRY_BITS),
            palette_known: true,
        }
    }

    /// A state whose every part but the lengths is unknown: what a
    /// definition's contents start in when the place they run in is not
    /// known (a macro called from anywhere).
    #[must_use]
    pub fn unknown(lengths: Lengths) -> Self {
        Self {
            lengths,
            pel: None,
            point: None,
            field: None,
            mode: None,
            text: None,
            texture: None,
            pdi_in_use: None,
            palette: Palette::new(ENTRY_BITS),
            palette_known: false,
        }
    }

    /// Forgets every part but the lengths: after bytes whose effect the
    /// host cannot read (section 7.12).
    pub fn forget(&mut self) {
        let lengths = self.lengths;
        *self = Self::unknown(lengths);
    }

    /// Applies what a macro's contents leave (clause 6.2.2: its bytes are
    /// processed "in the state the terminal is in"): every part the
    /// contents set is theirs; every part they leave unknown is unknown
    /// when `forgets` says they may have changed it.
    pub fn apply(&mut self, effect: &Effect) {
        if effect.forgets {
            self.forget();
        }
        let exit = &effect.exit;
        self.lengths = exit.lengths;
        take_known(&mut self.pel, exit.pel.as_ref());
        take_known(&mut self.point, exit.point.as_ref());
        take_known(&mut self.field, exit.field.as_ref());
        take_known(&mut self.mode, exit.mode.as_ref());
        take_known(&mut self.text, exit.text.as_ref());
        take_known(&mut self.texture, exit.texture.as_ref());
        take_known(&mut self.pdi_in_use, exit.pdi_in_use.as_ref());
        if effect.colour_map {
            self.palette_known = false;
        }
    }
}

/// `theirs` in place of `mine` where it is known.
fn take_known<T: Clone>(mine: &mut Option<T>, theirs: Option<&T>) {
    if let Some(theirs) = theirs {
        *mine = Some(theirs.clone());
    }
}

/// What running a definition's contents leaves: the state at their end
/// from a state of unknowns, and whether they may have changed what they
/// leave unknown.
#[derive(Clone, Debug, PartialEq)]
pub struct Effect {
    /// The state at the end, from [`State::unknown`] at the entry lengths.
    pub exit: State,
    /// Whether the contents hold something the host cannot read (raw bytes,
    /// a call of a macro that does), so that every part not known at the
    /// end may have changed.
    pub forgets: bool,
    /// Whether the contents may change the colour map.
    pub colour_map: bool,
}

/// Where the instructions being encoded will run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The picture stream.
    Stream,
    /// A macro's contents (DEF MACRO or DEFP MACRO).
    Macro,
    /// A DRCS character's or a texture's contents (DEF DRCS, DEF TEXTURE).
    Pattern,
}

/// A macro as the encoder needs it.
#[derive(Clone, Debug)]
pub struct MacroUse {
    /// Its code, 2/0 to 7/15 of the macro set.
    pub code: u8,
    /// The lengths its contents were encoded at.
    pub entry: Lengths,
    /// What its contents leave.
    pub effect: Effect,
    /// How deep its calls nest, itself counted (clause 6.2.2).
    pub depth: usize,
}

/// The definitions the instructions may name, which the host keeps.
pub trait Definitions {
    /// The macro `id`, defined (possibly as the null definition).
    fn macro_named(&self, id: &str) -> Option<MacroUse>;
    /// The macro with `code`, for a call a raw fragment makes.
    fn macro_coded(&self, code: u8) -> Option<MacroUse>;
    /// The code of the DRCS character `id`.
    fn character(&self, id: &str) -> Option<u8>;
}

/// No definitions.
pub struct NoDefinitions;

impl Definitions for NoDefinitions {
    fn macro_named(&self, _: &str) -> Option<MacroUse> {
        None
    }
    fn macro_coded(&self, _: u8) -> Option<MacroUse> {
        None
    }
    fn character(&self, _: &str) -> Option<u8> {
        None
    }
}

/// The colour-map entries the script's instructions changed, with the
/// colour each now holds, for `repaint` (script-api.md section 7.3): each
/// a `[green, red, blue]` of intensities 0 to 1.
pub type Changed = [Option<[f64; 3]>; ENTRIES as usize];

/// `numerator / denominator` of the unit screen at the tracked precision,
/// rounded down: the standard's own fractions (TEXT's and TEXTURE's
/// defaults) are exact there.
fn tracked_ratio(numerator: i64, denominator: i64) -> i64 {
    unit_steps(numerator, denominator, MAX_MULTI_BYTES, Rounding::Down)
}

/// The most tracked steps a coordinate has: 2^23, the unit.
fn tracked_one() -> i64 {
    1_i64.checked_shl(TRACKED_FRACTION_BITS).unwrap_or(i64::MAX)
}

/// A clause's error text: the standard and the clause.
fn clause(number: &str) -> String {
    format!("{STANDARD} clause {number}")
}

/// One coordinate: a number from -1 inclusive to 1 exclusive (clause
/// 5.3.1.1), truncated to the step below at `lengths` (Appendix B). The
/// result is in steps of those lengths.
///
/// # Errors
/// A `TypeError` for a value that is not a number; a `RangeError` naming
/// clause 5.3.1.1 outside the range.
pub fn coordinate(value: &Value, path: &Path, lengths: Lengths) -> Result<i64, Reply> {
    let number = json::number(value, path, -1.0, 1.0, false, &clause("5.3.1.1"))?;
    Ok(truncated(number, lengths))
}

/// `number`, within -1 to 1, as steps of `lengths`, truncated to the step
/// below (Appendix B).
#[must_use]
pub fn truncated(number: f64, lengths: Lengths) -> i64 {
    // Scaling by a power of two is exact in binary64, and the floor of a
    // value within -1 to 1 times at most 2^23 is a whole number below 2^23.
    let scale = f64::from(1_u32.checked_shl(lengths.fraction_bits()).unwrap_or(0));
    #[allow(clippy::cast_possible_truncation, reason = "the floor of a number from -1 to 1 times at most 2^23 is a whole number within i64")]
    let steps = (number * scale).floor() as i64;
    steps
}

/// Two points: SET & LINE's start and end, SET & RECTANGLE's corner and size.
type PointPair = ((i64, i64), (i64, i64));

/// A pair of coordinates, `[x, y]`, in steps of `lengths`.
fn pair(value: &Value, path: &Path, lengths: Lengths) -> Result<(i64, i64), Reply> {
    let items = json::list(value, path)?;
    let [x, y] = items else { return Err(path.expected("an array of two numbers, [x, y]", value)) };
    Ok((coordinate(x, &path.item(0), lengths)?, coordinate(y, &path.item(1), lengths)?))
}

/// Steps of `lengths` at the tracked precision.
fn to_tracked((x, y): (i64, i64), lengths: Lengths) -> Tracked {
    (x.saturating_mul(lengths.step()), y.saturating_mul(lengths.step()))
}

/// The sum of two tracked values.
const fn plus(a: Tracked, b: Tracked) -> Tracked {
    (a.0.saturating_add(b.0), a.1.saturating_add(b.1))
}

/// A colour's levels at `lengths`: each primary of 2 bits a byte, the
/// intensity from 0 to 1 rounded to the nearest level, the largest level
/// being full intensity (clause 5.3.2.5.1: "the maximum color fraction
/// attainable ... shall be interpreted as full intensity").
fn colour_levels([green, red, blue]: [f64; 3], lengths: Lengths) -> [u32; 3] {
    let bits = PRIMARY_BITS_PER_BYTE.saturating_mul(u32::from(lengths.multi));
    let most = 1_u32.checked_shl(bits).unwrap_or(0).saturating_sub(1);
    let level = |intensity: f64| {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "an intensity from 0 to 1 times at most 2^16 - 1, rounded, is a whole number within u32"
        )]
        let level = (intensity * f64::from(most)).round() as u32;
        level.min(most)
    };
    [level(green), level(red), level(blue)]
}

/// A colour as a multi-value operand (clause 5.3.2.5.1, Figure 12): the
/// primaries' bits interleaved G R B, most significant first, two bits of
/// each a byte.
pub fn colour_operand(colour: [f64; 3], lengths: Lengths, out: &mut Vec<u8>) {
    let [green, red, blue] = colour_levels(colour, lengths);
    let bit = |value: u32, at: u32| u8::from(value.checked_shr(at).unwrap_or(0) & 1 == 1);
    for byte in (0..u32::from(lengths.multi)).rev() {
        let low = byte.saturating_mul(PRIMARY_BITS_PER_BYTE);
        let high = low.saturating_add(1);
        out.push(DATA_BIT | bit(green, high) << 5 | bit(red, high) << 4 | bit(blue, high) << 3 | bit(green, low) << 2 | bit(red, low) << 1 | bit(blue, low));
    }
}

/// The colour the renderer reads from [`colour_operand`]'s bytes, as its
/// colour map holds it.
#[must_use]
pub fn colour_read(colour: [f64; 3], lengths: Lengths) -> [u8; 3] {
    let mut bytes = Vec::with_capacity(usize::from(lengths.multi));
    colour_operand(colour, lengths, &mut bytes);
    Reader::new(&bytes).colour(lengths.domain()).unwrap_or([0; 3])
}

/// A colour-map entry as a single-value operand, left-justified (clause
/// 5.3.2.6.1: the most significant bits of the operand address the map).
pub fn entry_operand(entry: u8, lengths: Lengths, out: &mut Vec<u8>) {
    let bits = DATA_BITS.saturating_mul(u32::from(lengths.single));
    let value = u64::from(entry).checked_shl(bits.saturating_sub(ENTRY_BITS)).unwrap_or(0);
    for byte in (0..u32::from(lengths.single)).rev() {
        let data = value.checked_shr(byte.saturating_mul(DATA_BITS)).unwrap_or(0) & u64::from(DATA_MASK);
        out.push(DATA_BIT | u8::try_from(data).unwrap_or(0));
    }
}

/// A colour `{ green, red, blue }` (clause 5.3.2.5.1), each from 0 to 1.
pub(super) fn colour_of(value: &Value, path: &Path) -> Result<[f64; 3], Reply> {
    let mut fields = Fields::of(value, path)?;
    let mut primary = |name: &str| -> Result<f64, Reply> {
        let (value, path) = fields.required(name)?;
        json::number(value, &path, 0.0, 1.0, true, &clause("5.3.2.5.1"))
    };
    let colour = [primary("green")?, primary("red")?, primary("blue")?];
    fields.finish(&["green", "red", "blue"])?;
    Ok(colour)
}

/// A colour-map entry, 0 to 15 (clause 5.3.2.5.1 with N = 4, DEC-5767).
pub(super) fn entry_of(value: &Value, path: &Path) -> Result<u8, Reply> {
    let entry = json::integer(value, path, 0, i64::from(ENTRIES).saturating_sub(1), "DEC-5767 (16 colour-map entries)")?;
    Ok(u8::try_from(entry).unwrap_or(0))
}

/// The entry after `entry` by the standard's incrementing of an implicit
/// SET COLOR or BLINK (clause 5.3.2.5.1), by the renderer's own rule.
fn next_entry(palette: &Palette, entry: u8) -> Option<u8> {
    palette.next_entry(entry)
}

/// What a call of the encoder wrote beside its bytes.
#[derive(Clone, Debug, Default, PartialEq)]
#[expect(clippy::struct_excessive_bools, reason = "each a separate fact of what one run of the encoder wrote")]
pub struct Written {
    /// The tenths of a second of WAIT written.
    pub wait_tenths: u32,
    /// Whether something the host cannot read was written.
    pub forgets: bool,
    /// Whether the colour map may have changed.
    pub colour_map: bool,
    /// The macros a RESET cleared, and the DRCS characters.
    pub cleared_macros: bool,
    /// See [`Written::cleared_macros`].
    pub cleared_characters: bool,
    /// Whether the colour map was reset to the default (RESET's colour bits).
    pub colour_map_reset: bool,
    /// The deepest nesting of the macros called.
    pub depth: usize,
}

/// What an encoder wrote: the state after, the bytes, what was written
/// beside them and the colour-map entries changed.
#[derive(Clone, Debug)]
pub struct Outcome {
    /// The state after the bytes.
    pub state: State,
    /// The bytes.
    pub out: Vec<u8>,
    /// What was written beside the bytes.
    pub written: Written,
    /// The colour-map entries changed, with their colours.
    pub changed: Changed,
}

/// The encoder: a state, the bytes written from it, and where they run.
pub struct Encoder<'a> {
    /// The state after the bytes written so far.
    pub state: State,
    /// The bytes.
    pub out: Vec<u8>,
    /// What was written beside the bytes.
    pub written: Written,
    /// The colour-map entries changed, with their colours.
    pub changed: Changed,
    place: Place,
    definitions: &'a dyn Definitions,
    language: &'a str,
    /// A PDI was written and nothing since has ended it.
    open: bool,
    /// Raw bytes were written in a macro's contents: the drawing point is
    /// not known after them, so nothing typed may follow (section 7.12).
    raw_in_macro: bool,
    /// Where the instruction being encoded is, for errors.
    here: Path,
}

/// The names of every instruction's `op` (script-api.md sections 7.4 and 7.5).
const OPS: [&str; 42] = [
    "reset",
    "domain",
    "text",
    "texture",
    "pointSet",
    "point",
    "line",
    "setLine",
    "arc",
    "setArc",
    "rectangle",
    "setRectangle",
    "polygon",
    "setPolygon",
    "field",
    "incrementalPoint",
    "incrementalLine",
    "incrementalPolygon",
    "setColor",
    "wait",
    "selectColor",
    "blink",
    "characters",
    "mosaics",
    "drcs",
    "macro",
    "gridText",
    "cursor",
    "cursorTo",
    "clearScreen",
    "cancel",
    "nonSelectiveReset",
    "size",
    "reverseVideo",
    "underline",
    "wordWrap",
    "scroll",
    "repeat",
    "repeatToEndOfLine",
    "blinkStart",
    "blinkStop",
    "raw",
];

impl<'a> Encoder<'a> {
    /// An encoder from `state`, for instructions that run at `place`, with
    /// text in `language` where an instruction names none.
    #[must_use]
    pub fn new(state: State, place: Place, definitions: &'a dyn Definitions, language: &'a str) -> Self {
        Self {
            state,
            out: Vec::new(),
            written: Written::default(),
            changed: [None; ENTRIES as usize],
            place,
            definitions,
            language,
            open: false,
            raw_in_macro: false,
            here: Path::root(CALL),
        }
    }

    /// Where the next instructions run: a definition's contents begin
    /// and end inside the stream's own encoding (DEF DRCS, DEF TEXTURE).
    pub fn set_place(&mut self, place: Place) {
        self.place = place;
    }

    /// DOMAIN back to the power-up lengths, where others are in force.
    pub fn lengths_to_power_up(&mut self) {
        self.lengths_to(Lengths::POWER_UP);
    }

    /// What the encoder wrote, without the definitions it borrowed.
    #[must_use]
    pub fn finish(self) -> Outcome {
        Outcome { state: self.state, out: self.out, written: self.written, changed: self.changed }
    }

    /// Encodes the instruction list `value` at `path`.
    ///
    /// # Errors
    /// The first refusal: a `TypeError` or a `RangeError` with the path.
    pub fn instructions(&mut self, value: &Value, path: &Path) -> Result<(), Reply> {
        for (index, item) in json::list(value, path)?.iter().enumerate() {
            self.instruction(item, &path.item(index))?;
        }
        Ok(())
    }

    /// Ends the last PDI, so that the receiver draws it now: SUB, which
    /// does nothing else (clause 6.1.6.4).
    pub fn end(&mut self) {
        if self.open {
            self.out.push(c0::SUB);
            self.open = false;
        }
    }

    /// The colour map's default and the ids' forgetting after RESET's
    /// colour bits, which the caller applies to the map it keeps.
    fn colour_map_reset(&mut self) {
        self.state.palette.reset();
        self.state.palette_known = true;
        self.changed = [None; ENTRIES as usize];
        self.written.colour_map_reset = true;
    }

    /// Writes `opcode`, the PDI set put in use first (SO) where it is not.
    fn pdi(&mut self, opcode: u8) {
        if self.state.pdi_in_use != Some(true) {
            self.out.push(c0::SO);
            self.state.pdi_in_use = Some(true);
        }
        self.out.push(opcode);
        self.open = true;
    }

    /// Writes a control or a sequence that ends any PDI before it.
    pub(super) fn control(&mut self, bytes: &[u8]) {
        self.open = false;
        self.out.extend_from_slice(bytes);
    }

    /// A multi-value operand of steps at the lengths in force.
    fn operand(&mut self, (x, y): (i64, i64)) {
        multi_value_operand(x, y, self.state.lengths.multi, &mut self.out);
    }

    fn operand_bytes(&self) -> usize {
        usize::from(self.state.lengths.multi)
    }

    /// Refuses a PDI whose data passes the renderer's bound.
    fn data_bound(path: &Path, bytes: usize) -> Result<(), Reply> {
        if bytes > MAX_PDI_BYTES {
            return Err(path.range("MAX_PDI_BYTES", &format!("the instruction's data is {bytes} bytes, more than one PDI may carry")));
        }
        Ok(())
    }

    /// Refuses a figure of more vertices than the renderer draws.
    fn vertex_bound(path: &Path, vertices: usize) -> Result<(), Reply> {
        if vertices > MAX_VERTICES {
            return Err(path.range("MAX_VERTICES", &format!("the figure has {vertices} vertices, more than the renderer draws")));
        }
        Ok(())
    }

    /// Refuses a typed instruction after raw bytes in a macro's contents
    /// (section 7.12: the drawing point after them is not known).
    fn typed(&self, path: &Path) -> Result<(), Reply> {
        if self.raw_in_macro {
            return Err(path.rule(
                "script-api.md section 7.12",
                "a typed instruction follows raw bytes in a macro's contents, where the drawing point they leave is not known; put the raw bytes last or write the contents raw",
            ));
        }
        Ok(())
    }

    /// One instruction.
    ///
    /// # Errors
    /// Its refusal.
    pub fn instruction(&mut self, value: &Value, path: &Path) -> Result<(), Reply> {
        let mut fields = Fields::of(value, path)?;
        let (op_value, op_path) = fields.required("op")?;
        let op = json::one_of(op_value, &op_path, &OPS)?;
        self.here = path.clone();
        if op != "raw" {
            self.typed(path)?;
        }
        match op {
            "reset" => self.reset(fields),
            "domain" => self.domain(fields),
            "text" => self.text(fields),
            "texture" => self.texture(fields),
            "pointSet" | "point" | "line" => self.points(op, fields),
            "setLine" => self.set_line(fields),
            "arc" | "setArc" => self.arc(op == "setArc", fields),
            "rectangle" | "setRectangle" => self.rectangle(op == "setRectangle", fields),
            "polygon" | "setPolygon" => self.polygon(op == "setPolygon", fields),
            "field" => self.field(fields),
            "incrementalPoint" => self.incremental_point(fields),
            "incrementalLine" | "incrementalPolygon" => self.incremental_line(op == "incrementalPolygon", fields),
            "setColor" => self.set_color(fields),
            "wait" => self.wait(fields),
            "selectColor" => self.select_color(fields),
            "blink" => self.blink(fields),
            "characters" => self.characters(fields),
            "mosaics" => self.mosaics(fields),
            "drcs" => self.drcs(fields),
            "macro" => self.macro_call(fields),
            "gridText" => self.grid_text(fields),
            "raw" => self.raw(fields),
            _ => self.c_control(op, fields),
        }
    }

    // ----- control instructions of the PDI set ---------------------------------------------

    /// RESET (clause 5.3.2.9, Tables 14 and 15).
    fn reset(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let flag = |fields: &mut Fields<'_>, name: &str| -> Result<bool, Reply> {
            fields.optional(name).map_or(Ok(false), |(value, path)| json::boolean(value, &path))
        };
        let domain = flag(&mut fields, "domain")?;
        let colour_mode = match fields.optional("colorMode") {
            None => 0b00,
            Some((value, path)) => match json::one_of(value, &path, &["mode-0", "mode-1", "mode-1-white"])? {
                "mode-0" => 0b01,
                "mode-1" => 0b10,
                _ => 0b11,
            },
        };
        let screen = match fields.optional("screen") {
            None => 0b000,
            Some((value, path)) => {
                if json::one_of(value, &path, &["nominal-black", "drawing-color"])? == "nominal-black" {
                    0b001
                } else {
                    0b010
                }
            }
        };
        let [text, blinks, texture, macros, drcs] =
            [flag(&mut fields, "text")?, flag(&mut fields, "blinks")?, flag(&mut fields, "texture")?, flag(&mut fields, "macros")?, flag(&mut fields, "drcs")?];
        fields.finish(&["op", "domain", "colorMode", "screen", "text", "blinks", "texture", "macros", "drcs"])?;
        let first = DATA_BIT | u8::from(domain) | (colour_mode << 1) | (screen << 3);
        // Byte 2: b1 text, b2 blinks, b3 the unprotected fields (not
        // offered, section 7.13), b4 texture, b5 macros, b6 DRCS.
        let second = DATA_BIT | u8::from(text) | (u8::from(blinks) << 1) | (u8::from(texture) << 3) | (u8::from(macros) << 4) | (u8::from(drcs) << 5);
        self.pdi(opcode::RESET);
        self.out.extend_from_slice(&[first, second]);
        // What each part returns to, as the renderer's RESET does it.
        if domain {
            self.state.lengths = DEFAULT_LENGTHS;
            self.state.pel = Some((0, 0));
        }
        match colour_mode {
            0b01 => {
                self.state.mode = Some(Mode::Direct);
                self.colour_map_reset();
            }
            0b10 => {
                // Colour mode 1 and the default map; the drawing entry
                // kept where the mode already addressed the map.
                self.state.mode = match self.state.mode {
                    Some(Mode::Map(entry) | Mode::MapWithBackground(entry, _)) => Some(Mode::Map(entry)),
                    _ => None,
                };
                self.colour_map_reset();
            }
            0b11 => {
                self.state.mode = Some(Mode::Map(self.state.palette.white()));
                self.colour_map_reset();
            }
            _ => {}
        }
        if text {
            self.state.text = Some(default_text());
            self.state.field = Some(ActiveField::Screen);
            // The cursor goes home, and the drawing point with it in the
            // default move attribute.
            self.state.point = None;
        }
        if texture {
            self.state.texture = Some(default_texture());
        }
        self.written.cleared_macros |= macros;
        self.written.cleared_characters |= drcs;
        Ok(())
    }

    /// DOMAIN (clause 5.3.2.2): lengths left out keep the ones in force; a
    /// pel left out is not changed.
    fn domain(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let mut lengths = self.state.lengths;
        if let Some((value, path)) = fields.optional("multiValueBytes") {
            lengths.multi = u8::try_from(json::integer(value, &path, 1, i64::from(MAX_MULTI_BYTES), &clause("5.3.2.2.3 (Table 5)"))?).unwrap_or(1);
        }
        if let Some((value, path)) = fields.optional("singleValueBytes") {
            lengths.single = u8::try_from(json::integer(value, &path, 1, i64::from(MAX_SINGLE_BYTES), &clause("5.3.2.2.2 (Table 4)"))?).unwrap_or(1);
        }
        let pel = fields.optional("pel").map(|(value, path)| pair(value, &path, lengths)).transpose()?;
        fields.finish(&["op", "multiValueBytes", "singleValueBytes", "pel"])?;
        self.write_domain(lengths, pel);
        Ok(())
    }

    /// Writes DOMAIN with `lengths` and, if given, the pel in their steps.
    pub(super) fn write_domain(&mut self, lengths: Lengths, pel: Option<(i64, i64)>) {
        self.pdi(opcode::DOMAIN);
        self.out.push(lengths.domain_byte());
        self.state.lengths = lengths;
        if let Some(pel) = pel {
            self.operand(pel);
            self.state.pel = Some(to_tracked(pel, lengths));
        }
    }

    /// Writes DOMAIN with `lengths` and the tracked `pel`, if known, then
    /// ends it: what puts the stream's DOMAIN back after bytes that
    /// changed it (section 7.12; the components' own writing).
    pub fn rewrite_domain(&mut self, lengths: Lengths, pel: Option<Tracked>) {
        let step = lengths.step().max(1);
        let pel = pel.map(|pel| (pel.0.div_euclid(step), pel.1.div_euclid(step)));
        self.write_domain(lengths, pel);
        self.end();
    }

    /// Writes DOMAIN's fixed byte for `lengths` when they are not in force.
    pub(super) fn lengths_to(&mut self, lengths: Lengths) {
        if self.state.lengths != lengths {
            self.write_domain(lengths, None);
        }
    }

    /// TEXT (clause 5.3.2.3).
    fn text(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let lengths = self.state.lengths;
        let field = fields.optional("field").map(|(value, path)| pair(value, &path, lengths)).transpose()?;
        let rotation = fields
            .optional("rotation")
            .map(|(value, path)| {
                let degrees = json::integer(value, &path, 0, 270, &clause("5.3.2.3.2"))?;
                match degrees {
                    0 => Ok(0),
                    90 => Ok(1),
                    180 => Ok(2),
                    270 => Ok(3),
                    _ => Err(path.rule(&clause("5.3.2.3.2"), "a rotation is 0, 90, 180 or 270 degrees")),
                }
            })
            .transpose()?;
        let path_bits = fields
            .optional("path")
            .map(|(value, path)| {
                json::one_of(value, &path, &["right", "left", "up", "down"]).map(|name| match name {
                    "right" => 0,
                    "left" => 1,
                    "up" => 2,
                    _ => 3,
                })
            })
            .transpose()?;
        let spacing = fields.optional("spacing").map(|(value, path)| spacing_bits(value, &path, &[(1.0, 0), (1.25, 1), (1.5, 2)], true)).transpose()?;
        let rows =
            fields.optional("rowSpacing").map(|(value, path)| spacing_bits(value, &path, &[(1.0, 0), (1.25, 1), (1.5, 2), (2.0, 3)], false)).transpose()?;
        let motion = fields
            .optional("move")
            .map(|(value, path)| {
                json::one_of(value, &path, &["together", "cursor-leads", "drawing-point-leads", "independently"]).map(|name| match name {
                    "together" => 0,
                    "cursor-leads" => 1,
                    "drawing-point-leads" => 2,
                    _ => 3,
                })
            })
            .transpose()?;
        let path = self.here.clone();
        fields.finish(&["op", "field", "rotation", "path", "spacing", "rowSpacing", "move"])?;
        let wants_second = rows.is_some() || motion.is_some() || field.is_some();
        let known = self.state.text;
        let need = |given: Option<u8>, held: Option<u8>, name: &str| -> Result<u8, Reply> {
            given.or(held).ok_or_else(|| {
                path.rule(&clause("5.3.2.3"), &format!("TEXT's fixed bytes carry {name} with the attributes given, and it is not known here; give it too"))
            })
        };
        let rotation = need(rotation, known.map(|text| text.rotation), "the rotation")?;
        let path_bits = need(path_bits, known.map(|text| text.path), "the path")?;
        let spacing = need(spacing, known.map(|text| text.spacing), "the spacing")?;
        let (rows, motion) = if wants_second {
            (need(rows, known.map(|text| text.rows), "the row spacing")?, need(motion, known.map(|text| text.motion), "the move attribute")?)
        } else {
            (known.map_or(0, |text| text.rows), known.map_or(MOTION_TOGETHER, |text| text.motion))
        };
        let field_tracked = match field {
            Some(field) => Some(to_tracked(field, lengths)),
            None if wants_second || known.is_some() => known.map(|text| text.field),
            None => None,
        };
        self.pdi(opcode::TEXT);
        self.out.push(DATA_BIT | (spacing << 4) | (path_bits << 2) | rotation);
        if wants_second {
            // b6 b5 the cursor style, underscore: the style is not offered (section 7.13).
            self.out.push(DATA_BIT | (motion << 2) | rows);
        }
        if let Some(field) = field {
            self.operand(field);
        }
        self.state.text = field_tracked.map(|field| TextAttributes { field, rotation, path: path_bits, spacing, rows, motion });
        // TEXT puts the drawing point at the cursor where the cursor leads
        // or the two move together (clause 5.3.2.3.7, as the renderer does).
        if matches!(motion, MOTION_TOGETHER | MOTION_CURSOR_LEADS) {
            self.state.point = None;
        }
        Ok(())
    }

    /// TEXTURE (clause 5.3.2.4).
    fn texture(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let line = fields
            .optional("line")
            .map(|(value, path)| {
                json::one_of(value, &path, &["solid", "dotted", "dashed", "dotted-dashed"]).map(|name| match name {
                    "solid" => 0,
                    "dotted" => 1,
                    "dashed" => 2,
                    _ => 3,
                })
            })
            .transpose()?;
        let fill = fields
            .optional("fill")
            .map(|(value, path)| {
                let names = ["solid", "vertical-hatching", "horizontal-hatching", "cross-hatching", "mask-A", "mask-B", "mask-C", "mask-D"];
                let name = json::one_of(value, &path, &names)?;
                Ok::<u8, Reply>(names.iter().position(|known| *known == name).and_then(|at| u8::try_from(at).ok()).unwrap_or(0))
            })
            .transpose()?;
        let highlight = fields.optional("highlight").map(|(value, path)| json::boolean(value, &path)).transpose()?;
        let lengths = self.state.lengths;
        let mask = fields.optional("mask").map(|(value, path)| pair(value, &path, lengths)).transpose()?;
        let path = self.here.clone();
        fields.finish(&["op", "line", "fill", "highlight", "mask"])?;
        let known = self.state.texture;
        let missing = |name: &str| {
            path.rule(&clause("5.3.2.4"), &format!("TEXTURE's fixed byte carries {name} with the attributes given, and it is not known here; give it too"))
        };
        let line = line.or(known.map(|texture| texture.line)).ok_or_else(|| missing("the line texture"))?;
        let fill = fill.or(known.map(|texture| texture.fill)).ok_or_else(|| missing("the texture pattern"))?;
        let highlight = highlight.or(known.map(|texture| texture.highlight)).ok_or_else(|| missing("the highlight"))?;
        self.write_texture(line, fill, highlight, mask);
        Ok(())
    }

    pub(super) fn write_texture(&mut self, line: u8, fill: u8, highlight: bool, mask: Option<(i64, i64)>) {
        let lengths = self.state.lengths;
        self.pdi(opcode::TEXTURE);
        self.out.push(DATA_BIT | (fill << 3) | (u8::from(highlight) << 2) | line);
        if let Some(mask) = mask {
            self.operand(mask);
        }
        let mask = mask.map(|mask| to_tracked(mask, lengths)).or(self.state.texture.map(|texture| texture.mask));
        self.state.texture = mask.map(|mask| TextureAttributes { line, fill, highlight, mask });
    }

    // ----- geometric primitives ----------------------------------------------------------

    /// A list of points: `{ to: [...] }` or one point.
    fn point_list(&self, value: &Value, path: &Path) -> Result<Vec<(i64, i64)>, Reply> {
        let lengths = self.state.lengths;
        let items = json::list(value, path)?;
        if items.is_empty() {
            return Err(path.rule(&clause("5.3.1.1"), "at least one point is given"));
        }
        items.iter().enumerate().map(|(index, item)| pair(item, &path.item(index), lengths)).collect()
    }

    fn relative_of(fields: &mut Fields<'_>) -> Result<bool, Reply> {
        fields.optional("relative").map_or(Ok(false), |(value, path)| json::boolean(value, &path))
    }

    fn filled_of(fields: &mut Fields<'_>) -> Result<bool, Reply> {
        fields.optional("filled").map_or(Ok(false), |(value, path)| json::boolean(value, &path))
    }

    /// The drawing point after a step from it, or the absolute point.
    fn moved(&self, relative: bool, value: (i64, i64)) -> Option<Tracked> {
        let value = to_tracked(value, self.state.lengths);
        if relative { self.state.point.map(|point| plus(point, value)) } else { Some(value) }
    }

    /// POINT SET, POINT and LINE (clauses 5.3.3.1 and 5.3.3.2).
    fn points(&mut self, op: &str, mut fields: Fields<'_>) -> Result<(), Reply> {
        let relative = Self::relative_of(&mut fields)?;
        let (value, path) = fields.required("to")?;
        let points = if op == "pointSet" {
            let lengths = self.state.lengths;
            vec![pair(value, &path, lengths)?]
        } else {
            self.point_list(value, &path)?
        };
        let here = self.here.clone();
        fields.finish(&["op", "to", "relative"])?;
        Self::data_bound(&here, points.len().saturating_mul(self.operand_bytes()))?;
        let base = match op {
            "pointSet" => opcode::POINT_SET,
            "point" => opcode::POINT,
            _ => opcode::LINE,
        };
        self.pdi(base | if relative { opcode::OTHER_FORM } else { 0 });
        for point in points {
            self.operand(point);
            self.state.point = self.moved(relative, point);
        }
        Ok(())
    }

    /// SET & LINE (clauses 5.3.3.2.4 and 5.3.3.2.5): pairs of a start,
    /// always absolute, and an end, displaced from the start in the
    /// relative form.
    fn set_line(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let relative = Self::relative_of(&mut fields)?;
        let (value, path) = fields.required("pairs")?;
        let pairs = self.pairs(value, &path)?;
        let here = self.here.clone();
        fields.finish(&["op", "pairs", "relative"])?;
        Self::data_bound(&here, pairs.len().saturating_mul(2).saturating_mul(self.operand_bytes()))?;
        self.pdi(opcode::SET_LINE | if relative { opcode::OTHER_FORM } else { 0 });
        let lengths = self.state.lengths;
        for (start, end) in pairs {
            self.operand(start);
            self.operand(end);
            let start = to_tracked(start, lengths);
            let end = to_tracked(end, lengths);
            self.state.point = Some(if relative { plus(start, end) } else { end });
        }
        Ok(())
    }

    /// Pairs of points, `[[a, b], ...]`.
    fn pairs(&self, value: &Value, path: &Path) -> Result<Vec<PointPair>, Reply> {
        let lengths = self.state.lengths;
        let items = json::list(value, path)?;
        if items.is_empty() {
            return Err(path.rule(&clause("5.3.2.2.5"), "at least one pair is given"));
        }
        items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let at = path.item(index);
                let both = json::list(item, &at)?;
                let [first, second] = both else { return Err(at.expected("an array of two points", item)) };
                Ok((pair(first, &at.item(0), lengths)?, pair(second, &at.item(1), lengths)?))
            })
            .collect()
    }

    /// ARC and SET & ARC (clause 5.3.3.3).
    fn arc(&mut self, set: bool, mut fields: Fields<'_>) -> Result<(), Reply> {
        let filled = Self::filled_of(&mut fields)?;
        let lengths = self.state.lengths;
        let start = if set {
            let (value, path) = fields.required("start")?;
            Some(pair(value, &path, lengths)?)
        } else {
            None
        };
        let (value, path) = fields.required("steps")?;
        let steps = self.point_list(value, &path)?;
        let here = self.here.clone();
        fields.finish(&["op", "start", "steps", "filled"])?;
        Self::vertex_bound(&here, steps.len().saturating_add(1))?;
        Self::data_bound(&here, steps.len().saturating_add(usize::from(set)).saturating_mul(self.operand_bytes()))?;
        self.pdi(if set { opcode::SET_ARC } else { opcode::ARC } | if filled { opcode::OTHER_FORM } else { 0 });
        let mut at = self.state.point;
        if let Some(start) = start {
            self.operand(start);
            at = Some(to_tracked(start, lengths));
        }
        let mut last = at;
        for step in &steps {
            self.operand(*step);
            last = last.map(|point| plus(point, to_tracked(*step, lengths)));
        }
        // The drawing point is the end point of an arc of two steps or
        // more, and the start of a circle (as the renderer does it).
        self.state.point = if steps.len() >= 2 { last } else { at };
        Ok(())
    }

    /// RECTANGLE and SET & RECTANGLE (clause 5.3.3.4): each further size
    /// adjoins, the drawing point moved by dx alone (5.3.3.4.1); SET &
    /// RECTANGLE's pairs repeat the opcode with new operands (5.3.2.2.5).
    fn rectangle(&mut self, set: bool, mut fields: Fields<'_>) -> Result<(), Reply> {
        let filled = Self::filled_of(&mut fields)?;
        let lengths = self.state.lengths;
        let form = if filled { opcode::OTHER_FORM } else { 0 };
        if set {
            let (value, path) = fields.required("pairs")?;
            let pairs = self.pairs(value, &path)?;
            let here = self.here.clone();
            fields.finish(&["op", "pairs", "filled"])?;
            for (corner, size) in pairs {
                Self::data_bound(&here, self.operand_bytes().saturating_mul(2))?;
                self.pdi(opcode::SET_RECTANGLE | form);
                self.operand(corner);
                self.operand(size);
                let corner = to_tracked(corner, lengths);
                self.state.point = Some((corner.0.saturating_add(to_tracked(size, lengths).0), corner.1));
            }
        } else {
            let (value, path) = fields.required("sizes")?;
            let sizes = self.point_list(value, &path)?;
            let here = self.here.clone();
            fields.finish(&["op", "sizes", "filled"])?;
            Self::data_bound(&here, sizes.len().saturating_mul(self.operand_bytes()))?;
            self.pdi(opcode::RECTANGLE | form);
            for size in sizes {
                self.operand(size);
                let across = to_tracked(size, lengths).0;
                self.state.point = self.state.point.map(|point| (point.0.saturating_add(across), point.1));
            }
        }
        Ok(())
    }

    /// POLYGON and SET & POLYGON (clause 5.3.3.5): steps from the drawing
    /// point to each next vertex, closed; the drawing point is the start.
    fn polygon(&mut self, set: bool, mut fields: Fields<'_>) -> Result<(), Reply> {
        let filled = Self::filled_of(&mut fields)?;
        let lengths = self.state.lengths;
        let first = if set {
            let (value, path) = fields.required("first")?;
            Some(pair(value, &path, lengths)?)
        } else {
            None
        };
        let (value, path) = fields.required("steps")?;
        let steps = self.point_list(value, &path)?;
        let here = self.here.clone();
        fields.finish(&["op", "first", "steps", "filled"])?;
        Self::vertex_bound(&here, steps.len().saturating_add(1))?;
        Self::data_bound(&here, steps.len().saturating_add(usize::from(set)).saturating_mul(self.operand_bytes()))?;
        self.pdi(if set { opcode::SET_POLYGON } else { opcode::POLYGON } | if filled { opcode::OTHER_FORM } else { 0 });
        if let Some(first) = first {
            self.operand(first);
            self.state.point = Some(to_tracked(first, lengths));
        }
        for step in steps {
            self.operand(step);
        }
        Ok(())
    }

    /// FIELD's three forms (clause 5.3.3.6.2); an origin alone is not one.
    fn field(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let lengths = self.state.lengths;
        let origin = fields.optional("origin").map(|(value, path)| pair(value, &path, lengths)).transpose()?;
        let size = fields.optional("size").map(|(value, path)| pair(value, &path, lengths)).transpose()?;
        let path = self.here.clone();
        fields.finish(&["op", "origin", "size"])?;
        self.pdi(opcode::FIELD);
        match (origin, size) {
            (None, None) => {
                self.state.field = Some(ActiveField::Screen);
                self.state.point = Some((0, 0));
            }
            (None, Some(size)) => {
                self.operand(size);
                let size = to_tracked(size, lengths);
                self.state.field = self.state.point.map(|origin| ActiveField::Rectangle { origin, size });
            }
            (Some(origin), Some(size)) => {
                self.operand(origin);
                self.operand(size);
                let origin = to_tracked(origin, lengths);
                self.state.field = Some(ActiveField::Rectangle { origin, size: to_tracked(size, lengths) });
                self.state.point = Some(origin);
            }
            (Some(_), None) => {
                return Err(path.rule(&clause("5.3.3.6.2"), "FIELD takes no operand, a size, or an origin and a size; an origin alone is not a form"));
            }
        }
        Ok(())
    }

    /// INCREMENTAL POINT (clause 5.3.3.6.3, script-api.md section 7.7).
    fn incremental_point(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let (value, path) = fields.required("packingCounter")?;
        let counter = u32::try_from(json::integer(value, &path, 1, i64::from(MAX_PACKING_COUNTER), &clause("5.3.3.6.3"))?).unwrap_or(1);
        let here = self.here.clone();
        let data = if let Some((value, path)) = fields.optional("data") {
            let items = json::list(value, &path)?;
            let mut data = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let six = json::integer(item, &path.item(index), 0, i64::from(DATA_MASK), &clause("5.3.3.6.3"))?;
                data.push(DATA_BIT | u8::try_from(six).unwrap_or(0));
            }
            fields.finish(&["op", "packingCounter", "data"])?;
            data
        } else {
            let (value, path) = fields.required("rows")?;
            let rows = json::list(value, &path)?;
            if rows.is_empty() {
                return Err(path.rule(&clause("5.3.3.6.3"), "at least one row is given"));
            }
            fields.finish(&["op", "packingCounter", "rows"])?;
            let geometry = self.row_geometry(&here)?;
            Self::pack_rows(rows, &path, counter, &geometry)?
        };
        Self::data_bound(&here, data.len().saturating_add(1))?;
        self.pdi(opcode::INCREMENTAL_POINT);
        self.out.push(DATA_BIT | u8::try_from(counter).unwrap_or(1));
        self.out.extend_from_slice(&data);
        // "If the operation has terminated, the drawing point is then set
        // to the origin of the active field."
        self.state.point = match self.state.field {
            Some(ActiveField::Screen) => Some((0, 0)),
            Some(ActiveField::Rectangle { origin, .. }) => Some(origin),
            None => None,
        };
        if self.state.mode == Some(Mode::Direct) || self.state.mode.is_none() {
            // Colour mode 0 allocates entries as it draws.
            self.written.colour_map = true;
            self.state.palette_known = false;
        }
        Ok(())
    }

    /// The pels a row of INCREMENTAL POINT holds: the first row from the
    /// drawing point, the others from the field's opposite boundary.
    fn row_geometry(&self, path: &Path) -> Result<RowGeometry, Reply> {
        let unknown = |what: &str| {
            path.rule(
                &clause("5.3.3.6.3"),
                &format!("the rows are checked against the active field and the logical pel, and {what} is not known here; set it first, or give data"),
            )
        };
        let field = self.state.field.ok_or_else(|| unknown("the active field"))?;
        let pel = self.state.pel.ok_or_else(|| unknown("the logical pel"))?;
        let point = self.state.point.ok_or_else(|| unknown("the drawing point"))?;
        // A zero pel dimension is "the smallest positive value specifiable
        // within the current domain" (clause 5.3.3.6.3).
        let smallest = self.state.lengths.step();
        let pel = (if pel.0 == 0 { smallest } else { pel.0 }, if pel.1 == 0 { smallest } else { pel.1 });
        let (low_x, high_x, low_y, high_y) = match field {
            // FIELD with no operands is the full unit screen (5.3.3.6.2).
            ActiveField::Screen => (0, tracked_one(), 0, tracked_one()),
            ActiveField::Rectangle { origin, size } => {
                let x = (origin.0.min(origin.0.saturating_add(size.0)), origin.0.max(origin.0.saturating_add(size.0)));
                let y = (origin.1.min(origin.1.saturating_add(size.1)), origin.1.max(origin.1.saturating_add(size.1)));
                (x.0, x.1, y.0, y.1)
            }
        };
        // Step (2): "If no portion of the logical pel exceeds the active
        // field" a colour is deposited: the pel spans from the point by dx
        // and dy, either sign.
        let span = |at: i64, size: i64| (at.min(at.saturating_add(size)), at.max(at.saturating_add(size)));
        let (left, right) = span(point.0, pel.0);
        let (bottom, top) = span(point.1, pel.1);
        if left < low_x || right > high_x || bottom < low_y || top > high_y {
            return Err(path.rule(&clause("5.3.3.6.3"), "the drawing point's logical pel does not lie inside the active field, so nothing would be deposited"));
        }
        let width = pel.0.unsigned_abs();
        // Pels whose whole span fits between `from` and the field's far edge.
        let count = |from: i64| -> u64 {
            let room = if pel.0 > 0 { high_x.saturating_sub(from) } else { from.saturating_sub(low_x) };
            u64::try_from(room).unwrap_or(0).checked_div(width).unwrap_or(0)
        };
        // Step (3): the next row starts at the opposite boundary.
        let restart = if pel.0 > 0 { low_x } else { high_x };
        Ok(RowGeometry { first: count(point.0), others: count(restart) })
    }

    /// Packs `rows` of values of `counter` bits, six bits a byte, b6 first,
    /// each row on a new byte (clause 5.3.3.6.3, step (3): at a row's end
    /// "any remaining bits in the byte ... are discarded").
    fn pack_rows(rows: &[Value], path: &Path, counter: u32, geometry: &RowGeometry) -> Result<Vec<u8>, Reply> {
        let largest = 1_u64.checked_shl(counter).unwrap_or(0).saturating_sub(1);
        let mut data = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            let at = path.item(index);
            let values = json::list(row, &at)?;
            let expected = if index == 0 { geometry.first } else { geometry.others };
            if u64::try_from(values.len()).unwrap_or(u64::MAX) != expected {
                return Err(at.rule(
                    &clause("5.3.3.6.3"),
                    &format!("the row has {} values, and the active field holds {expected} logical pels across from where it starts", values.len()),
                ));
            }
            let (mut held, mut bits) = (0_u64, 0_u32);
            for (place, item) in values.iter().enumerate() {
                let value =
                    json::integer(item, &at.item(place), 0, i64::try_from(largest).unwrap_or(i64::MAX), &clause("5.3.3.6.3 (the packing counter's bits)"))?;
                held = held.checked_shl(counter).unwrap_or(0) | u64::try_from(value).unwrap_or(0);
                bits = bits.saturating_add(counter);
                while bits >= DATA_BITS {
                    bits = bits.saturating_sub(DATA_BITS);
                    let six = held.checked_shr(bits).unwrap_or(0) & u64::from(DATA_MASK);
                    data.push(DATA_BIT | u8::try_from(six).unwrap_or(0));
                    held &= 1_u64.checked_shl(bits).unwrap_or(0).saturating_sub(1);
                }
            }
            if bits > 0 {
                let six = held.checked_shl(DATA_BITS.saturating_sub(bits)).unwrap_or(0) & u64::from(DATA_MASK);
                data.push(DATA_BIT | u8::try_from(six).unwrap_or(0));
            }
            if data.len() > MAX_PDI_BYTES {
                return Err(path.range("MAX_PDI_BYTES", "the packed rows are more than one PDI may carry"));
            }
        }
        Ok(data)
    }

    /// INCREMENTAL LINE and INCREMENTAL POLYGON (FILLED) (clauses 5.3.3.6.4
    /// and 5.3.3.6.5, Tables 16 and 17).
    fn incremental_line(&mut self, polygon: bool, mut fields: Fields<'_>) -> Result<(), Reply> {
        let lengths = self.state.lengths;
        let (value, path) = fields.required("step")?;
        let step = pair(value, &path, lengths)?;
        let (value, moves_path) = fields.required("moves")?;
        let moves = json::text(value, &moves_path)?;
        let here = self.here.clone();
        fields.finish(&["op", "step", "moves"])?;
        // Each letter as its two-bit codes (Tables 16 and 17).
        let mut codes: Vec<u8> = Vec::with_capacity(moves.len().saturating_mul(2));
        let (mut dx, mut dy) = (step.0, step.1);
        let (mut x, mut y) = (0_i64, 0_i64);
        let mut vertices: usize = 1;
        for (index, letter) in moves.chars().enumerate() {
            match letter {
                'x' => {
                    codes.push(0b01);
                    x = x.saturating_add(dx);
                }
                'y' => {
                    codes.push(0b10);
                    y = y.saturating_add(dy);
                }
                'd' => {
                    codes.push(0b11);
                    x = x.saturating_add(dx);
                    y = y.saturating_add(dy);
                }
                'f' if polygon => {
                    return Err(moves_path.rule(
                        &clause("5.3.3.6.5"),
                        &format!("the move at {index} changes the draw flag, and in INCREMENTAL POLYGON \"the draw flag is always on\""),
                    ));
                }
                'f' => codes.extend_from_slice(&[0b00, 0b00]),
                '<' => {
                    codes.extend_from_slice(&[0b00, 0b01]);
                    dx = dx.saturating_neg();
                }
                '^' => {
                    codes.extend_from_slice(&[0b00, 0b10]);
                    dy = dy.saturating_neg();
                }
                '%' => {
                    codes.extend_from_slice(&[0b00, 0b11]);
                    dx = dx.saturating_neg();
                    dy = dy.saturating_neg();
                }
                other => {
                    let allowed = if polygon { "x, y, d, <, ^ and %" } else { "x, y, d, f, <, ^ and %" };
                    return Err(moves_path.rule(&clause("5.3.3.6.4 (Tables 16 and 17)"), &format!("the move {other:?} at {index} is none of {allowed}")));
                }
            }
            if matches!(letter, 'x' | 'y' | 'd') {
                vertices = vertices.saturating_add(1);
            }
        }
        // The last byte is padded with nibbles that move nothing: a modify
        // parameter instruction changing dx's sign (00 01), then a lone 00.
        match codes.len() % 3 {
            1 => codes.extend_from_slice(&[0b00, 0b01]),
            2 => codes.push(0b00),
            _ => {}
        }
        if polygon {
            Self::vertex_bound(&here, vertices)?;
        }
        let bytes = codes.len().checked_div(3).unwrap_or(0);
        Self::data_bound(&here, bytes.saturating_add(self.operand_bytes()))?;
        self.pdi(if polygon { opcode::INCREMENTAL_POLYGON } else { opcode::INCREMENTAL_LINE });
        self.operand(step);
        for group in codes.chunks(3) {
            let code = |at: usize| group.get(at).copied().unwrap_or(0);
            self.out.push(DATA_BIT | (code(0) << 4) | (code(1) << 2) | code(2));
        }
        if !polygon {
            self.state.point = self.state.point.map(|point| plus(point, to_tracked((x, y), lengths)));
        }
        Ok(())
    }

    // ----- colour ------------------------------------------------------------------------

    /// SET COLOR (clause 5.3.2.5): in colour mode 0 the colour drawn with;
    /// in modes 1 and 2 the selected entry's colour, each further colour
    /// going to the next address; no colour, the transparent colour.
    fn set_color(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let (value, path) = fields.required("colors")?;
        let items = json::list(value, &path)?;
        let colours = items.iter().enumerate().map(|(index, item)| colour_of(item, &path.item(index))).collect::<Result<Vec<_>, Reply>>()?;
        let here = self.here.clone();
        fields.finish(&["op", "colors"])?;
        Self::data_bound(&here, colours.len().saturating_mul(self.operand_bytes()))?;
        self.write_set_color(&colours);
        Ok(())
    }

    pub(super) fn write_set_color(&mut self, colours: &[[f64; 3]]) {
        let lengths = self.state.lengths;
        self.pdi(opcode::SET_COLOR);
        for colour in colours {
            colour_operand(*colour, lengths, &mut self.out);
        }
        if colours.is_empty() {
            return;
        }
        self.written.colour_map = true;
        match self.state.mode {
            Some(Mode::Direct) => {
                if let Some(colour) = colours.last() {
                    let entry = self.state.palette.allocate(colour_read(*colour, lengths));
                    if let Some(slot) = self.changed.get_mut(usize::from(entry)) {
                        *slot = Some(*colour);
                    }
                }
            }
            Some(Mode::Map(entry) | Mode::MapWithBackground(entry, _)) => {
                let mut entry = Some(entry);
                for colour in colours {
                    let Some(at) = entry else { break };
                    self.state.palette.set(at, colour_read(*colour, lengths));
                    if let Some(slot) = self.changed.get_mut(usize::from(at)) {
                        *slot = Some(*colour);
                    }
                    entry = next_entry(&self.state.palette, at);
                }
            }
            None => self.state.palette_known = false,
        }
    }

    /// SELECT COLOR's four forms (clause 5.3.2.6).
    fn select_color(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let entry = fields.optional("entry").map(|(value, path)| entry_of(value, &path)).transpose()?;
        let background = fields.optional("background").map(|(value, path)| entry_of(value, &path)).transpose()?;
        fields.finish(&["op", "entry", "background"])?;
        self.write_select(entry, background);
        Ok(())
    }

    /// Writes SELECT COLOR: no operand colour mode 0; an entry colour mode
    /// 1; an entry and a background colour mode 2; a background alone as
    /// two identical operands, which leaves the drawing colour (5.3.2.6.3).
    pub(super) fn write_select(&mut self, entry: Option<u8>, background: Option<u8>) {
        let lengths = self.state.lengths;
        self.pdi(opcode::SELECT_COLOR);
        let mark = |palette: &mut Palette, entry: u8| palette.mark_used(entry);
        self.state.mode = match (entry, background) {
            (None, None) => Some(Mode::Direct),
            (Some(entry), None) => {
                entry_operand(entry, lengths, &mut self.out);
                mark(&mut self.state.palette, entry);
                Some(Mode::Map(entry))
            }
            (Some(entry), Some(background)) => {
                entry_operand(entry, lengths, &mut self.out);
                entry_operand(background, lengths, &mut self.out);
                mark(&mut self.state.palette, entry);
                mark(&mut self.state.palette, background);
                // "If the two operands are identical, the drawing color is
                // ... left at its current value" (5.3.2.6.3).
                let drawing = if entry == background {
                    match self.state.mode {
                        Some(Mode::Map(held) | Mode::MapWithBackground(held, _)) => Some(held),
                        _ => None,
                    }
                } else {
                    Some(entry)
                };
                drawing.map(|drawing| Mode::MapWithBackground(drawing, background))
            }
            (None, Some(background)) => {
                entry_operand(background, lengths, &mut self.out);
                entry_operand(background, lengths, &mut self.out);
                mark(&mut self.state.palette, background);
                match self.state.mode {
                    Some(Mode::Map(held) | Mode::MapWithBackground(held, _)) => Some(Mode::MapWithBackground(held, background)),
                    _ => None,
                }
            }
        };
    }

    /// Selects `mode` again, as the host's own writing must leave it
    /// (section 7.3): SELECT COLOR in the form that gives it.
    pub fn restore_mode(&mut self, mode: Option<Mode>) {
        if self.state.mode == mode {
            return;
        }
        match mode {
            Some(Mode::Direct) => self.write_select(None, None),
            Some(Mode::Map(entry)) => self.write_select(Some(entry), None),
            Some(Mode::MapWithBackground(entry, background)) => {
                if entry == background {
                    self.write_select(Some(entry), None);
                    self.write_select(None, Some(background));
                } else {
                    self.write_select(Some(entry), Some(background));
                }
            }
            None => {}
        }
    }

    /// Sets colour-map entry `entry` to `colour` and leaves the colour mode
    /// and entries as they were (section 7.3: SELECT COLOR with the entry,
    /// SET COLOR, then SELECT COLOR back).
    pub fn set_entry(&mut self, entry: u8, colour: [f64; 3]) {
        let before = self.state.mode;
        self.write_select(Some(entry), None);
        self.write_set_color(&[colour]);
        self.restore_mode(before);
    }

    /// WAIT (clause 5.3.2.8): the format byte, then intervals of at most 63
    /// tenths a byte, which the receiver adds.
    fn wait(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let most = i64::try_from(MAX_PDI_BYTES.saturating_sub(1)).unwrap_or(0).saturating_mul(i64::from(MAX_TENTHS_A_BYTE));
        let (value, path) = fields.required("tenths")?;
        let tenths = u32::try_from(json::integer(value, &path, 0, most, "MAX_PDI_BYTES")?).unwrap_or(0);
        fields.finish(&["op", "tenths"])?;
        self.pdi(opcode::WAIT);
        self.out.push(WAIT_FORMAT);
        let mut left = tenths;
        loop {
            let interval = left.min(MAX_TENTHS_A_BYTE);
            self.out.push(DATA_BIT | u8::try_from(interval).unwrap_or(0));
            left = left.saturating_sub(interval);
            if left == 0 {
                break;
            }
        }
        self.written.wait_tenths = self.written.wait_tenths.saturating_add(tenths);
        Ok(())
    }

    /// BLINK (clause 5.3.2.7, script-api.md section 7.9).
    fn blink(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let groups = match fields.optional("groups") {
            None => Vec::new(),
            Some((value, path)) => {
                let items = json::list(value, &path)?;
                if items.is_empty() {
                    return Err(path.rule(&clause("5.3.2.7"), "groups, when given, are at least one; leave them out to end the drawing colour's blinks"));
                }
                let last = items.len().saturating_sub(1);
                let mut groups = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    let at = path.item(index);
                    let mut group = Fields::of(item, &at)?;
                    let (to, to_path) = group.required("to")?;
                    let to = entry_of(to, &to_path)?;
                    let tenths = |name: &str, group: &mut Fields<'_>| -> Result<Option<u8>, Reply> {
                        group
                            .optional(name)
                            .map(|(value, path)| {
                                json::integer(value, &path, 0, i64::from(MAX_TENTHS_A_BYTE), &clause("5.3.2.7.3")).map(|n| u8::try_from(n).unwrap_or(0))
                            })
                            .transpose()
                    };
                    let on = tenths("on", &mut group)?.ok_or_else(|| at.type_error("the member \"on\" is required"))?;
                    let off = tenths("off", &mut group)?.ok_or_else(|| at.type_error("the member \"off\" is required"))?;
                    let delay = tenths("delay", &mut group)?;
                    group.finish(&["to", "on", "off", "delay"])?;
                    // At most three flashes a second (WCAG 2.2 success
                    // criterion 2.3.1; the security review of 3 December
                    // 2026, finding P02-1). An interval of 0 only ends the
                    // process (clause 5.3.2.7.4), so it flashes nothing.
                    if on != 0 && off != 0 && u32::from(on).saturating_add(u32::from(off)) < MIN_BLINK_CYCLE_TENTHS {
                        return Err(at.range(
                            "MIN_BLINK_CYCLE_TENTHS",
                            &format!("a blink's on and off together are at least {MIN_BLINK_CYCLE_TENTHS} tenths of a second, three flashes a second"),
                        ));
                    }
                    if delay.is_none() && index != last {
                        return Err(at.rule(
                            &clause("5.3.2.7.3"),
                            "only the last group may leave out its start delay: a delay left out elsewhere would be read from the next group's bytes",
                        ));
                    }
                    groups.push((to, on, off, delay));
                }
                groups
            }
        };
        fields.finish(&["op", "groups"])?;
        let lengths = self.state.lengths;
        self.pdi(opcode::BLINK);
        for (to, on, off, delay) in groups {
            entry_operand(to, lengths, &mut self.out);
            self.out.extend_from_slice(&[DATA_BIT | on, DATA_BIT | off]);
            if let Some(delay) = delay {
                self.out.push(DATA_BIT | delay);
            }
        }
        Ok(())
    }

    // ----- characters ---------------------------------------------------------------------

    /// After text: the cursor moved, and the drawing point with it unless
    /// the move attribute keeps them apart (clause 5.3.2.3.7).
    fn text_moved(&mut self) {
        self.open = false;
        let keeps_point = self.state.text.is_some_and(|text| !matches!(text.motion, MOTION_TOGETHER | MOTION_CURSOR_LEADS));
        if !keeps_point {
            self.state.point = None;
        }
    }

    /// Text in the provided sets for `language`, designated and shifted by
    /// the engine's picture text encoder (clause 4.3; REQ-6668, DEC-6669).
    fn write_characters(&mut self, text: &str, language: &str, path: &Path) -> Result<(), Reply> {
        let runs = writer::runs(text, language).map_err(|fault| match fault {
            super::Fault::Range(message) => path.range("MAX_TEXT_CHARS", &message),
            super::Fault::Type(message) => path.rule(&clause("4.3"), &message),
        })?;
        let mut shifted_in = false;
        for run in &runs {
            match run {
                Run::Sets(stretches) => {
                    neoteletext_formats::picture_text::naplps(stretches, &mut self.out).map_err(|fault| path.rule(&clause("4.3"), &format!("{fault}")))?;
                    shifted_in |= !stretches.is_empty();
                }
                Run::Primary(bytes) => {
                    if !shifted_in {
                        self.out.push(c0::SI);
                        shifted_in = true;
                    }
                    self.out.extend_from_slice(bytes);
                }
            }
        }
        if shifted_in {
            self.state.pdi_in_use = Some(false);
        }
        self.text_moved();
        Ok(())
    }

    /// The language of a text instruction.
    fn language_of(&self, fields: &mut Fields<'_>) -> Result<String, Reply> {
        match fields.optional("language") {
            None => Ok(self.language.to_owned()),
            Some((value, path)) => {
                let tag = json::text(value, &path)?;
                if tag.len() > crate::limits::MAX_LANGUAGE_BYTES {
                    return Err(path.range("MAX_LANGUAGE_BYTES", "the language tag is too long"));
                }
                Ok(tag.to_owned())
            }
        }
    }

    /// `characters` (clauses 4.3, 5.1, 5.2).
    fn characters(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let (value, path) = fields.required("text")?;
        let text = json::text(value, &path)?.to_owned();
        let language = self.language_of(&mut fields)?;
        fields.finish(&["op", "text", "language"])?;
        self.write_characters(&text, &language, &path)
    }

    /// `mosaics` (clause 5.4): each code by SS3 from G3, the mosaic set.
    fn mosaics(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let (value, path) = fields.required("codes")?;
        let items = json::list(value, &path)?;
        if items.is_empty() {
            return Err(path.rule(&clause("5.4"), "at least one code is given"));
        }
        let mut codes = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let at = path.item(index);
            let code = json::integer(item, &at, 0, 0x7F, &clause("5.4 (Figure 62)"))?;
            if !MOSAIC_CODES.iter().any(|range| range.contains(&code)) {
                return Err(at.rule(&clause("5.4 (Figure 62)"), &format!("{code} is not a code of the mosaic set: 2/0 to 3/15, 5/15 and 6/0 to 7/15")));
            }
            codes.push(u8::try_from(code).unwrap_or(0));
        }
        fields.finish(&["op", "codes"])?;
        self.open = false;
        for code in codes {
            self.out.extend_from_slice(&[c0::SS3, code]);
        }
        self.text_moved();
        Ok(())
    }

    /// `drcs` (clause 5.6): the DRCS set designated into G2, each code by
    /// SS2, then the supplementary set designated back.
    fn drcs(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let (value, path) = fields.required("characters")?;
        let items = json::list(value, &path)?;
        if items.is_empty() {
            return Err(path.rule(&clause("5.6"), "at least one character is given"));
        }
        let mut codes = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let at = path.item(index);
            let id = json::text(item, &at)?;
            codes
                .push(self.definitions.character(id).ok_or_else(|| at.type_error(&format!("no DRCS character has the id {id:?}; defineCharacter makes one")))?);
        }
        fields.finish(&["op", "characters"])?;
        self.control(&[c0::ESC, INTO_G2, DRCS_SET]);
        for code in codes {
            self.out.extend_from_slice(&[c0::SS2, code]);
        }
        self.out.extend_from_slice(&[c0::ESC, INTO_G2, SUPPLEMENTARY_SET]);
        self.text_moved();
        Ok(())
    }

    /// A macro call (clauses 5.5 and 6.2.2): the macro set designated into
    /// G3, its code by SS3, then the mosaic set designated back.
    fn macro_call(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let (value, path) = fields.required("id")?;
        let id = json::text(value, &path)?;
        let called = self.definitions.macro_named(id).ok_or_else(|| path.type_error(&format!("no macro has the id {id:?}; defineMacro makes one")))?;
        fields.finish(&["op", "id"])?;
        if called.entry != self.state.lengths {
            return Err(path.rule(
                &format!("{STANDARD} clauses 5.3.2.2 and 6.2.2"),
                &format!(
                    "the macro {id:?} was encoded for {}-byte multi-values and {}-byte single values, and {} and {} are in force; its bytes would be read at the lengths in force",
                    called.entry.multi, called.entry.single, self.state.lengths.multi, self.state.lengths.single
                ),
            ));
        }
        self.write_call(&called);
        Ok(())
    }

    /// Writes a call of `called` and applies what it leaves.
    pub fn write_call(&mut self, called: &MacroUse) {
        self.control(&[c0::ESC, INTO_G3, MACRO_SET, c0::SS3, called.code, c0::ESC, INTO_G3, MOSAIC_SET]);
        self.state.apply(&called.effect);
        self.written.forgets |= called.effect.forgets;
        self.written.colour_map |= called.effect.colour_map;
        self.written.depth = self.written.depth.max(called.depth);
        // The call's own bytes ended any PDI before it; what the body left
        // open its END ended.
        self.open = false;
    }

    /// `gridText` (DEC-7716 items 4 and 5; script-api.md section 7.5).
    fn grid_text(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let (value, path) = fields.required("row")?;
        let row = json::integer(value, &path, 0, GRID_ROWS.saturating_sub(1), "DEC-7716 item 4 (rows 0 to 26)")?;
        let (value, path) = fields.required("column")?;
        let column = json::integer(value, &path, 0, GRID_COLUMNS.saturating_sub(1), "DEC-7716 item 4 (columns 0 to 79)")?;
        let (value, text_path) = fields.required("text")?;
        let text = json::text(value, &text_path)?.to_owned();
        let size = match fields.optional("size") {
            None => GridSize::Normal,
            Some((value, path)) => match json::one_of(value, &path, &["normal", "double-height", "double-width", "double-size"])? {
                "double-height" => GridSize::DoubleHeight,
                "double-width" => GridSize::DoubleWidth,
                "double-size" => GridSize::DoubleSize,
                _ => GridSize::Normal,
            },
        };
        let language = self.language_of(&mut fields)?;
        let here = self.here.clone();
        fields.finish(&["op", "row", "column", "text", "size", "language"])?;
        if matches!(size, GridSize::DoubleHeight | GridSize::DoubleSize) && row >= GRID_ROWS.saturating_sub(1) {
            return Err(here.member("row").range("DEC-7716 item 5", "double height takes the row and the one below, so its upper row is 0 to 25"));
        }
        let before_lengths = self.state.lengths;
        let before_text = self.state.text;
        let before_point = self.state.point;
        self.write_grid_text(row, column, size, &text, &language, &text_path)?;
        // Back to what was in force: TEXT, DOMAIN, then the drawing point.
        if let Some(text) = before_text
            && self.state.text != Some(text)
        {
            self.write_text_attributes(text);
        }
        self.lengths_to(before_lengths);
        if let Some(point) = before_point {
            self.point_set_tracked(point);
        }
        Ok(())
    }

    /// The text grid's DOMAIN, TEXT, POINT SET and characters.
    fn write_grid_text(&mut self, row: i64, column: i64, size: GridSize, text: &str, language: &str, path: &Path) -> Result<(), Reply> {
        let grid = Lengths { multi: GRID_MULTI_BYTES, single: self.state.lengths.single };
        self.lengths_to(grid);
        let (wide, tall) = size.cells();
        let field = (
            unit_steps(GRID_CELL_DOTS.saturating_mul(wide), GRID_DOTS_ACROSS, GRID_MULTI_BYTES, Rounding::Down),
            unit_steps(GRID_CELL_LINES.saturating_mul(tall), GRID_DOTS_ACROSS, GRID_MULTI_BYTES, Rounding::Down),
        );
        let attributes = TextAttributes { field: to_tracked(field, grid), rotation: 0, path: 0, spacing: 0, rows: 0, motion: MOTION_TOGETHER };
        if self.state.text != Some(attributes) {
            self.write_text_attributes(attributes);
        }
        // The cell's lower left: dot (12c, 20r + 19), or the row below's
        // for double height (DEC-7716 items 4 and 5).
        let bottom_row = row.saturating_add(tall.saturating_sub(1));
        let dot_y = bottom_row.saturating_mul(GRID_CELL_LINES).saturating_add(GRID_CELL_LINES.saturating_sub(1));
        let point = (
            unit_steps(column.saturating_mul(GRID_CELL_DOTS), GRID_DOTS_ACROSS, GRID_MULTI_BYTES, Rounding::Down),
            unit_steps(GRID_LAST_LINE.saturating_sub(dot_y), GRID_DOTS_ACROSS, GRID_MULTI_BYTES, Rounding::Down),
        );
        self.pdi(opcode::POINT_SET);
        self.operand(point);
        self.state.point = Some(to_tracked(point, grid));
        self.write_characters(text, language, path)
    }

    /// TEXT with every attribute: both fixed bytes and the field.
    pub(super) fn write_text_attributes(&mut self, text: TextAttributes) {
        let lengths = self.state.lengths;
        let step = lengths.step();
        let field = (text.field.0.checked_div(step).unwrap_or(0), text.field.1.checked_div(step).unwrap_or(0));
        self.pdi(opcode::TEXT);
        self.out.push(DATA_BIT | (text.spacing << 4) | (text.path << 2) | text.rotation);
        self.out.push(DATA_BIT | (text.motion << 2) | text.rows);
        self.operand(field);
        self.state.text = Some(TextAttributes { field: to_tracked(field, lengths), ..text });
        if matches!(text.motion, MOTION_TOGETHER | MOTION_CURSOR_LEADS) {
            self.state.point = None;
        }
    }

    /// POINT SET (ABSOLUTE) to a tracked point, at the lengths in force,
    /// truncated.
    fn point_set_tracked(&mut self, point: Tracked) {
        let step = self.state.lengths.step();
        let steps = (point.0.div_euclid(step.max(1)), point.1.div_euclid(step.max(1)));
        self.pdi(opcode::POINT_SET);
        self.operand(steps);
        self.state.point = Some(to_tracked(steps, self.state.lengths));
    }

    // ----- controls ----------------------------------------------------------------------

    /// The C0 and C1 controls (clause 6; script-api.md section 7.5).
    #[expect(clippy::too_many_lines, reason = "one arm for each control of section 7.5's table")]
    fn c_control(&mut self, op: &str, mut fields: Fields<'_>) -> Result<(), Reply> {
        let on = |fields: &mut Fields<'_>| -> Result<bool, Reply> {
            let (value, path) = fields.required("on")?;
            json::boolean(value, &path)
        };
        match op {
            "cursor" => {
                let (value, path) = fields.required("move")?;
                let code = match json::one_of(value, &path, &["back", "forward", "down", "up", "return", "home"])? {
                    "back" => c0::APB,
                    "forward" => c0::APF,
                    "down" => c0::APD,
                    "up" => c0::APU,
                    "return" => c0::APR,
                    _ => c0::APH,
                };
                fields.finish(&["op", "move"])?;
                self.control(&[code]);
                self.text_moved();
            }
            "cursorTo" => {
                let (value, path) = fields.required("row")?;
                let row = json::integer(value, &path, 0, MAX_APS, &clause("6.1.2.4"))?;
                let (value, path) = fields.required("column")?;
                let column = json::integer(value, &path, 0, MAX_APS, &clause("6.1.2.4"))?;
                fields.finish(&["op", "row", "column"])?;
                let byte = |value: i64| APS_FIRST.saturating_add(u8::try_from(value).unwrap_or(0));
                self.control(&[c0::APS, byte(row), byte(column)]);
                self.text_moved();
            }
            "clearScreen" => {
                fields.finish(&["op"])?;
                self.control(&[c0::CS]);
                self.text_moved();
            }
            "cancel" => {
                fields.finish(&["op"])?;
                self.control(&[c0::CAN]);
            }
            "nonSelectiveReset" => {
                let row = fields.optional("row").map(|(value, path)| json::integer(value, &path, 0, MAX_NSR, &clause("6.1.6.5"))).transpose()?;
                let column = fields.optional("column").map(|(value, path)| json::integer(value, &path, 0, MAX_NSR, &clause("6.1.6.5"))).transpose()?;
                let path = self.here.clone();
                fields.finish(&["op", "row", "column"])?;
                self.control(&[c0::NSR]);
                match (row, column) {
                    (Some(row), Some(column)) => {
                        let byte = |value: i64| NSR_FIRST.saturating_add(u8::try_from(value).unwrap_or(0));
                        self.out.extend_from_slice(&[byte(row), byte(column)]);
                    }
                    (None, None) => {}
                    _ => return Err(path.rule(&clause("6.1.6.5"), "NSR's position is a row and a column together, or neither")),
                }
                self.nsr();
            }
            "size" => {
                let (value, path) = fields.required("size")?;
                // Each control sets the character field alone (clauses 6.2.7.6
                // to 6.2.7.10); TEXT's rotation, path, spacing and move
                // attribute are kept, so a later TEXT that leaves them out
                // keeps them (section 7.4).
                let (code, field) = match json::one_of(value, &path, &["small", "medium", "normal", "double-height", "double-size"])? {
                    "small" => (c1::SMALL_TEXT, (tracked_ratio(1, 80), tracked_ratio(5, 128))),
                    "medium" => (c1::MEDIUM_TEXT, (tracked_ratio(1, 32), tracked_ratio(3, 64))),
                    "normal" => (c1::NORMAL_TEXT, (tracked_ratio(1, 40), tracked_ratio(5, 128))),
                    "double-height" => (c1::DOUBLE_HEIGHT, (tracked_ratio(1, 40), tracked_ratio(5, 64))),
                    _ => (c1::DOUBLE_SIZE, (tracked_ratio(1, 20), tracked_ratio(5, 64))),
                };
                fields.finish(&["op", "size"])?;
                self.control(&[c0::ESC, code]);
                self.state.text = self.state.text.map(|text| TextAttributes { field, ..text });
            }
            "reverseVideo" | "underline" | "wordWrap" | "scroll" => {
                let flag = on(&mut fields)?;
                fields.finish(&["op", "on"])?;
                let (yes, no) = match op {
                    "reverseVideo" => (c1::REVERSE_VIDEO, c1::NORMAL_VIDEO),
                    "underline" => (c1::UNDERLINE_START, c1::UNDERLINE_STOP),
                    "wordWrap" => (c1::WORD_WRAP_ON, c1::WORD_WRAP_OFF),
                    _ => (c1::SCROLL_ON, c1::SCROLL_OFF),
                };
                self.control(&[c0::ESC, if flag { yes } else { no }]);
            }
            "repeat" => {
                let (value, path) = fields.required("count")?;
                let count = json::integer(value, &path, 0, MAX_NSR, &clause("6.2.7.2"))?;
                fields.finish(&["op", "count"])?;
                self.control(&[c0::ESC, c1::REPEAT, NSR_FIRST.saturating_add(u8::try_from(count).unwrap_or(0))]);
                self.text_moved();
            }
            "repeatToEndOfLine" => {
                fields.finish(&["op"])?;
                self.control(&[c0::ESC, c1::REPEAT_TO_END_OF_LINE]);
                self.text_moved();
            }
            "blinkStart" | "blinkStop" => {
                fields.finish(&["op"])?;
                self.control(&[c0::ESC, if op == "blinkStart" { c1::BLINK_START } else { c1::BLINK_STOP }]);
                if op == "blinkStart" && matches!(self.state.mode, Some(Mode::Direct) | None) {
                    // In colour mode 0 BLINK START takes an entry of its own (6.2.8.1).
                    self.state.palette_known = false;
                    self.written.colour_map = true;
                }
            }
            _ => return Err(self.here.type_error(&format!("no instruction {op:?}"))),
        }
        Ok(())
    }

    /// What NSR returns to its defaults (clause 6.1.6.5): the designations
    /// and shifts, DOMAIN, TEXT, the active field, TEXTURE, and colour mode
    /// 0 in white; the colour map is kept.
    fn nsr(&mut self) {
        let power = State::power_up();
        self.state.lengths = power.lengths;
        self.state.pel = power.pel;
        self.state.text = power.text;
        self.state.field = power.field;
        self.state.texture = power.texture;
        self.state.mode = Some(Mode::Direct);
        self.state.pdi_in_use = Some(false);
        // The cursor moves; with the default move attribute the drawing
        // point goes with it where a position is given.
        self.state.point = None;
    }

    // ----- raw ---------------------------------------------------------------------------

    /// `raw` (script-api.md section 7.12; REQ-7711, DEC-7713).
    fn raw(&mut self, mut fields: Fields<'_>) -> Result<(), Reply> {
        let (value, path) = fields.required("bytes")?;
        let items = json::list(value, &path)?;
        let mut bytes = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let byte = json::integer(item, &path.item(index), 0, i64::from(u8::MAX), "script-api.md section 7.12 rule 1")?;
            bytes.push(u8::try_from(byte).unwrap_or(0));
        }
        fields.finish(&["op", "bytes"])?;
        let definitions = self.definitions;
        let lengths = self.state.lengths;
        let calls = |code: u8| definitions.macro_coded(code).map(|called| called.entry == lengths);
        let read = raw::check(&bytes, self.place == Place::Stream, lengths, &calls).map_err(|fault| match fault {
            super::Fault::Range(message) => Reply::Range(message),
            super::Fault::Type(message) => path.rule("script-api.md section 7.12", &message),
        })?;
        self.control(&raw::ENTRY);
        self.out.extend_from_slice(&bytes);
        self.out.extend_from_slice(&raw::EXIT);
        self.written.wait_tenths = self.written.wait_tenths.saturating_add(read.wait_tenths);
        self.written.forgets = true;
        self.written.colour_map |= read.colour_map;
        // The colour map is kept where the fragment cannot have changed it.
        let palette = (!read.colour_map).then(|| (self.state.palette.clone(), self.state.palette_known));
        self.state.forget();
        if let Some((palette, known)) = palette {
            self.state.palette = palette;
            self.state.palette_known = known;
        }
        // The exit framing leaves G0 in use and the designations as at power-up.
        self.state.pdi_in_use = Some(false);
        if read.lengths_changed {
            // The renderer's reader does not report the lengths a fragment
            // leaves, so the host writes back the ones it had: DOMAIN's
            // fixed byte alone, which keeps the fragment's pel (5.3.2.2).
            self.write_domain(lengths, None);
            self.end();
        }
        if self.place == Place::Macro {
            self.raw_in_macro = true;
        }
        Ok(())
    }
}

/// The pels the rows of an INCREMENTAL POINT hold across.
#[derive(Clone, Copy, Debug)]
struct RowGeometry {
    first: u64,
    others: u64,
}

/// An intercharacter or interrow spacing: one of `known` by its value, or
/// "proportional" where `proportional` allows it (clause 5.3.2.3.4).
fn spacing_bits(value: &Value, path: &Path, known: &[(f64, u8)], proportional: bool) -> Result<u8, Reply> {
    if proportional && value.text() == Some("proportional") {
        return Ok(0b11);
    }
    if let Value::Number(number) = value
        && let Some((_, bits)) = known.iter().find(|(held, _)| held.to_bits() == number.to_bits())
    {
        return Ok(*bits);
    }
    let names: Vec<String> = known.iter().map(|(held, _)| format!("{held}")).chain(proportional.then(|| "\"proportional\"".to_owned())).collect();
    Err(path.rule(&clause("5.3.2.3.4"), &format!("expected one of {}, received {}", names.join(", "), value.kind())))
}

/// The sizes of `gridText` (DEC-7716 item 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GridSize {
    Normal,
    DoubleHeight,
    DoubleWidth,
    DoubleSize,
}

impl GridSize {
    /// Cells across and down a character takes.
    const fn cells(self) -> (i64, i64) {
        match self {
            Self::Normal => (1, 1),
            Self::DoubleHeight => (1, 2),
            Self::DoubleWidth => (2, 1),
            Self::DoubleSize => (2, 2),
        }
    }
}

/// The text grid of DEC-7716 item 4: 80 columns by 27 rows of cells of 12
/// dots by 20 lines on the 960 by 540 display, written at six-byte
/// operands (item 6).
pub const GRID_COLUMNS: i64 = 80;
/// See [`GRID_COLUMNS`].
pub const GRID_ROWS: i64 = 27;
/// See [`GRID_COLUMNS`].
pub const GRID_CELL_DOTS: i64 = 12;
/// See [`GRID_COLUMNS`].
pub const GRID_CELL_LINES: i64 = 20;
/// The dots across the display, one dot being 1/960 of the unit screen
/// both ways (DEC-7716 item 2; script-api.md section 7.1).
pub const GRID_DOTS_ACROSS: i64 = 960;
/// The lines down the display (DEC-7716 item 2).
pub const GRID_DOTS_DOWN: i64 = 540;
/// The last line, whose dots lie on the unit screen's foot, y = 0.
const GRID_LAST_LINE: i64 = GRID_DOTS_DOWN - 1;
/// The multi-value length every writer of grid text uses (DEC-7716 item 6).
pub const GRID_MULTI_BYTES: u8 = 6;

const _: () = assert!(GRID_COLUMNS * GRID_CELL_DOTS == GRID_DOTS_ACROSS && GRID_ROWS * GRID_CELL_LINES == GRID_DOTS_DOWN);
