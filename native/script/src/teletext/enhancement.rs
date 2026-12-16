//! The triplet encoder (script-api.md sections 5.2 to 5.4; TODO-7734
//! step 4): the page's local enhancement data as a program of triplets,
//! each a function of EN 300 706 Tables 27 to 29 by its own name, and the
//! page's Local Objects (clause 13.1), laid out together in the page's
//! packets X/26.
//!
//! A script's triplets arrive as the JSON documents of
//! `nt-teletext.schema.json` (`TeletextTriplet`, `TeletextObjectDefinition`)
//! and are read here into the triplets they stand for, every field checked
//! as the schema checks it, and the nesting of clauses 13.3 to 13.5 checked
//! by where the triplet is: the local enhancement data, or an Active,
//! Adaptive or Passive Object. The address, mode and data of each are the
//! engine's own encoding ([`TripletFunction::to_triplet`]), so the decoder
//! that reads them back is the encoder's inverse.
//!
//! [`Enhancement::layout`] writes the whole of the page's packets X/26 in
//! the order clause 13.1 places it: the local enhancement data, the
//! Termination Marker, then each Local Object's Object Definition triplet
//! and its triplets, and a closing Termination Marker where the 208
//! triplets leave room for one. A local invocation is resolved there, by
//! the id the script gave the object, to the packet designation code and
//! triplet number of the definition the layout placed (Table 28, Object
//! Invocation, Local Object), so that an object keeps its id wherever the
//! data before it moves it.
//!
//! Each Local Object belongs to the context that defined it: the page
//! context's, or the channel context's for the sprites it draws in the
//! overlay (script-api.md section 3.1, "the objects they show"). Each
//! context names its own by its own ids, and an invocation resolves to an
//! object of its holder's context: the local enhancement data's to the
//! page context's, a Local Object's to its own context's.
//!
//! No DRCS triplet of any kind has a form (REQ-2196, DEC-7800), nor Font
//! Style or the PDC triplets (script-api.md section 5.12).

use std::fmt::Write as _;

use neoteletext_core::consts::{
    COLOUR_MAP_ENTRIES, COLOURS, COLUMNS, FLASH_MODE_ADJACENT_CLUT, FLASH_MODE_INVERT_PHASE, FLASH_MODE_NORMAL, FLASH_MODE_STEADY, FLASH_RATE_DECREMENTAL,
    FLASH_RATE_INCREMENTAL, FLASH_RATE_PHASE_1, FLASH_RATE_PHASE_2, FLASH_RATE_PHASE_3, FLASH_RATE_SLOW, LEVEL_BIT_25, LEVEL_BIT_35, LOCAL_TRIPLETS,
    MODE_CONTROL, MODE_ROW_SET, OBJECT_NUMBER_BITS, OBJECT_NUMBER_N4_SHIFT, ROW_ADDRESS_BASE, ROW_COLOUR_DOWN_TO_BOTTOM, ROW_COLOUR_THIS_ROW,
    TERMINATION_LOCAL_DATA_END, TERMINATION_LOCAL_DATA_OBJECTS_FOLLOW, TERMINATION_LOCAL_OBJECT_LAST, TRIPLETS_PER_PACKET,
};
use neoteletext_core::objects::row_of;
use neoteletext_core::packet::{ColourData, DisplayAttributes, ObjectKind, ObjectNumber, ObjectSource, ObjectUsage, Triplet, TripletFunction};
use protocol::script::ContextId;

use super::limits::{LAST_ROW, MAX_ID_BYTES, MAX_ORIGIN_COLUMN_OFFSET};
use crate::host::Reply;
use crate::json::{Fields, Path, Value, boolean, integer, list, one_of, quote, text};

/// The page's local enhancement data and Local Objects, at most
/// `LOCAL_TRIPLETS` together (clauses 9.4.1 and 12.3.1).
pub const LOCAL: usize = LOCAL_TRIPLETS as usize;
/// A Local Object's own triplets: the 208 less the Termination Marker
/// that ends the local enhancement data and the object's own Object
/// Definition triplet (DEC-7834 item 54; clause 13.1).
pub const LOCAL_OBJECT_TRIPLETS: usize = LOCAL - 2;
/// The greatest public or global object number: nine bits, N8 to N0
/// (Table 28).
pub const LAST_OBJECT_NUMBER: i64 = (1 << OBJECT_NUMBER_BITS) - 1;
/// The greatest code a character triplet carries: seven bits, of which
/// codes below 2/0 write nothing (the schema's `TeletextCharacterCode`).
const LAST_CODE: i64 = 0x7F;
/// The greatest Table 34 designation: seven bits of data.
const LAST_DESIGNATION: i64 = 0x7F;
/// The greatest diacritical mark of mode 1xxxx: four bits (Table 29).
const LAST_MARK: i64 = 0x0F;

/// The first code a character triplet writes (Table 29; the engine's
/// REQ-L15-006).
fn first_code() -> i64 {
    i64::from(neoteletext_core::consts::TRIPLET_FIRST_CHARACTER)
}

/// The greatest Colour Map entry (Table 30).
fn last_entry() -> i64 {
    i64::try_from(COLOUR_MAP_ENTRIES).unwrap_or(0).saturating_sub(1)
}

/// The greatest column, 39.
fn last_column() -> i64 {
    i64::try_from(COLUMNS).unwrap_or(0).saturating_sub(1)
}

/// CLUT 0's eight colours by name, entries 0 to 7 (Table 30).
pub const COLOUR_NAMES: [&str; COLOURS] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
/// Table 29 mode 00111's D1 D0, by the schema's names.
const FLASH_MODES: [(&str, u8); 4] =
    [("steady", FLASH_MODE_STEADY), ("normal", FLASH_MODE_NORMAL), ("invert", FLASH_MODE_INVERT_PHASE), ("adjacent-clut", FLASH_MODE_ADJACENT_CLUT)];
/// Table 29 mode 00111's D4 to D2, by the schema's names.
const FLASH_RATES: [(&str, u8); 6] = [
    ("slow", FLASH_RATE_SLOW),
    ("fast-phase-1", FLASH_RATE_PHASE_1),
    ("fast-phase-2", FLASH_RATE_PHASE_2),
    ("fast-phase-3", FLASH_RATE_PHASE_3),
    ("incremental", FLASH_RATE_INCREMENTAL),
    ("decremental", FLASH_RATE_DECREMENTAL),
];
/// The Display Attributes' bits by the schema's names (Table 29, mode
/// 01100).
const DISPLAY_ATTRIBUTES: [&str; 6] = ["doubleHeight", "boxingWindow", "conceal", "invertColour", "underlineSeparatedMosaics", "doubleWidth"];

/// Every function a triplet document may name, for the nearest name.
const FUNCTIONS: [&str; 20] = [
    "setActivePosition",
    "fullRowColour",
    "fullScreenColour",
    "originModifier",
    "activeObjectInvocation",
    "adaptiveObjectInvocation",
    "passiveObjectInvocation",
    "foregroundColour",
    "blockMosaicCharacterFromG1Set",
    "g3CharacterAtLevel15",
    "backgroundColour",
    "additionalFlashFunctions",
    "modifiedG0AndG2CharacterSetDesignation",
    "g0Character",
    "g3Character",
    "displayAttributes",
    "g2Character",
    "g0CharacterWithDiacriticalMark",
    // Not functions a script writes, named so that a script that tries
    // them is told why (below).
    "drcsMode",
    "drcsCharacterInvocation",
];
/// Functions of Tables 28 and 29 that have no form (script-api.md section
/// 5.12), each with the record or reason that leaves it out.
const LEFT_OUT: [(&str, &str); 3] = [
    ("drcsMode", "DRCS of every kind is banned (REQ-2196, DEC-7800; Table 28 row mode 11000)"),
    ("drcsCharacterInvocation", "DRCS of every kind is banned (REQ-2196, DEC-7800; Table 29 column mode 01101)"),
    ("fontStyle", "the engine draws no font style but underline (its decision E.96; Table 29 column mode 01110)"),
];

/// Where a triplet is, which decides what it may be (clauses 13.3 to
/// 13.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The page's local enhancement data: every form, and only here an
    /// Active Object Invocation (section 5.4).
    Local,
    /// An Active Object (clause 13.3).
    Active,
    /// An Adaptive Object (clause 13.4).
    Adaptive,
    /// A Passive Object (clause 13.5).
    Passive,
}

impl Place {
    /// The place an object of `kind` makes.
    #[must_use]
    pub const fn of(kind: ObjectKind) -> Self {
        match kind {
            ObjectKind::Active => Self::Active,
            ObjectKind::Adaptive => Self::Adaptive,
            ObjectKind::Passive => Self::Passive,
        }
    }

    /// Whether a triplet of the row function `function` may be here, or
    /// the clause that says it may not.
    fn allows(self, function: &str) -> Result<(), &'static str> {
        let invocation = |kind| match (self, kind) {
            (Self::Local, _) | (Self::Active, ObjectKind::Adaptive | ObjectKind::Passive) | (Self::Adaptive, ObjectKind::Passive) => Ok(()),
            (Self::Active, ObjectKind::Active) => {
                Err("an Active Object is invoked from the local enhancement data only (script-api.md section 5.4; clause 13.6)")
            }
            (Self::Adaptive, _) => Err("\"Adaptive Objects may invoke Passive Objects only\" (clause 13.4 property 4)"),
            (Self::Passive, _) => Err("\"Passive Object cannot invoke objects of any type\" (clause 13.5 property 4)"),
        };
        match function {
            "activeObjectInvocation" => invocation(ObjectKind::Active),
            "adaptiveObjectInvocation" => invocation(ObjectKind::Adaptive),
            "passiveObjectInvocation" => invocation(ObjectKind::Passive),
            "originModifier" if self == Self::Passive => {
                Err("a Passive Object invokes nothing, so it has no Origin Modifier (clause 13.5 property 4; Table 28)")
            }
            "fullRowColour" | "fullScreenColour" if matches!(self, Self::Adaptive | Self::Passive) => {
                Err("Full Row and Full Screen Colour are for the local enhancement data and Active Objects only (Table 28; clauses 13.3 to 13.5)")
            }
            _ => Ok(()),
        }
    }
}

/// Where an invoked object is (Table 28, Object Invocation; clause 13.6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reference {
    /// A Local Object of this page, by the id `defineObject` gave it.
    Local(String),
    /// An object of the page's Public Object Page, by its 9-bit number.
    Public(u16),
    /// An object of the page's Global Public Object Page.
    Global(u16),
}

/// One triplet of a program or an object as the host holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Element {
    /// A triplet whose address, mode and data are known.
    Fixed(Triplet),
    /// An Object Invocation, written when the layout knows where a local
    /// object's definition is.
    Invocation {
        /// The type of object invoked.
        kind: ObjectKind,
        /// Where it is.
        reference: Reference,
    },
}

/// A Local Object (clause 13.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Object {
    /// Active, Adaptive or Passive.
    pub kind: ObjectKind,
    /// The levels it is for: its definition's address bits S1 S0 (Table
    /// 28, Object Usage).
    pub usage: u8,
    /// Its triplets, after its Object Definition triplet.
    pub elements: Vec<Element>,
}

/// The page's local enhancement data as a script wrote it and its Local
/// Objects, each by the context that defined it and its id there, in the
/// order they were first defined.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Enhancement {
    /// The program: `enhancement.program`'s triplets and the encoders'.
    /// It is the page context's.
    pub program: Vec<Element>,
    /// The Local Objects.
    pub objects: Vec<(ContextId, String, Object)>,
}

/// The page's packets X/26 laid out: what is sent, and what the cost
/// report says of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    /// Every triplet, in order: designation code `n` carries triplets
    /// `13 n` to `13 n + 12` (clause 9.4.1).
    pub triplets: Vec<Triplet>,
    /// Each of the page context's Local Objects' id and its triplets, its
    /// definition's included: the cost report's, which the page context
    /// alone asks for (the channel context's objects are counted in the
    /// triplets used).
    pub objects: Vec<(String, usize)>,
    /// Each Local Object's context, id, type and number (Table 28): where
    /// an invocation of it, a sprite's frame among them, points.
    pub placed: Vec<(ContextId, String, ObjectKind, ObjectNumber)>,
    /// The number an invocation of an object no longer defined points at:
    /// the Termination Marker, where the receiver finds no definition.
    pub nowhere: Option<ObjectNumber>,
}

impl Layout {
    /// The type and number of `owner`'s Local Object `id`, as laid out.
    #[must_use]
    pub fn local(&self, owner: ContextId, id: &str) -> Option<(ObjectKind, ObjectNumber)> {
        self.placed.iter().find(|(context, held, _, _)| *context == owner && held == id).map(|(_, _, kind, number)| (*kind, *number))
    }
}

/// A triplet `function` writes.
const fn fixed(function: TripletFunction) -> Element {
    Element::Fixed(function.to_triplet())
}

/// A Colour Map entry as a colour field with D6 D5 = 00 (Tables 28 and
/// 29).
const fn colour_data(index: u8) -> ColourData {
    ColourData { index, high: 0 }
}

/// The row address of `row` (clause 12.3.2: 40 plus the row; Table 28).
fn row_address(row: i64) -> u8 {
    u8::try_from(row).unwrap_or(0).saturating_add(ROW_ADDRESS_BASE)
}

/// A Set Active Position triplet (Table 28, row mode 00100).
#[must_use]
pub fn set_active_position(row: u8, column: u8) -> Triplet {
    TripletFunction::SetActivePosition { address: ROW_ADDRESS_BASE.saturating_add(row), column }.to_triplet()
}

/// A colour, as the schema's `TeletextColour` takes it: an entry 0 to 31
/// or a name of CLUT 0's eight (Table 30).
///
/// # Errors
/// A `TypeError` for anything else, a `RangeError` for an entry past 31.
pub fn colour(value: &Value, path: &Path) -> Result<u8, Reply> {
    let entry = match value {
        Value::Text(_) => {
            let name = one_of(value, path, &COLOUR_NAMES)?;
            COLOUR_NAMES.iter().position(|known| *known == name).unwrap_or(0)
        }
        _ => usize::try_from(integer(value, path, 0, last_entry(), "COLOUR_MAP_ENTRIES")?).unwrap_or(0),
    };
    Ok(u8::try_from(entry).unwrap_or(0))
}

/// A whole number from `low` to `high` as a byte.
fn byte(value: &Value, path: &Path, low: i64, high: i64, bound: &str) -> Result<u8, Reply> {
    integer(value, path, low, high, bound).map(|whole| u8::try_from(whole).unwrap_or(0))
}

/// A character code of a character triplet, 2/0 to 7/15.
fn code(fields: &mut Fields<'_>) -> Result<u8, Reply> {
    let (value, path) = fields.required("code")?;
    byte(value, &path, first_code(), LAST_CODE, "TELETEXT_CHARACTER_CODE")
}

/// A column address, 0 to 39 (clause 12.3.1: six bits, and the page's
/// columns).
fn column(fields: &mut Fields<'_>) -> Result<u8, Reply> {
    let (value, path) = fields.required("column")?;
    byte(value, &path, 0, last_column(), "COLUMNS")
}

/// A row, 1 to 23 (script-api.md section 5: rows 0 and 24 are the
/// receiver's).
fn row(fields: &mut Fields<'_>) -> Result<i64, Reply> {
    let (value, path) = fields.required("row")?;
    integer(value, &path, 1, i64::from(LAST_ROW), "TELETEXT_ROWS")
}

/// `{ mode, rate? }` of Additional Flash Functions (Table 29, mode 00111).
///
/// # Errors
/// What the schema's `TeletextFlash` refuses.
pub fn flash(value: &Value, path: &Path) -> Result<(u8, u8), Reply> {
    let mut fields = Fields::of(value, path)?;
    let (mode, at) = fields.required("mode")?;
    let mode = one_of(mode, &at, &FLASH_MODES.map(|(name, _)| name))?;
    let rate = match fields.optional("rate") {
        Some((rate, at)) => one_of(rate, &at, &FLASH_RATES.map(|(name, _)| name))?,
        None => "slow",
    };
    fields.finish(&["mode", "rate"])?;
    let mode = FLASH_MODES.iter().find(|(name, _)| *name == mode).map_or(FLASH_MODE_STEADY, |(_, bits)| *bits);
    let rate = FLASH_RATES.iter().find(|(name, _)| *name == rate).map_or(FLASH_RATE_SLOW, |(_, bits)| *bits);
    Ok((mode, rate))
}

/// An id a script names a thing by (script-api.md section 3.9, `NtId`):
/// 1 to `MAX_ID_BYTES` bytes of UTF-8 not starting with a full stop.
///
/// # Errors
/// A `TypeError` for anything else, a `RangeError` past the bound.
pub fn id<'v>(value: &'v Value, path: &Path) -> Result<&'v str, Reply> {
    let id = text(value, path)?;
    if id.is_empty() || id.starts_with('.') {
        return Err(path.type_error("an id is at least one character and does not start with a full stop, which marks a class (section 3.9)"));
    }
    if id.len() > MAX_ID_BYTES {
        return Err(path.range("MAX_ID_BYTES", &format!("an id is at most {MAX_ID_BYTES} bytes of UTF-8, not {}", id.len())));
    }
    Ok(id)
}

/// `TeletextObjectReference` (Table 28; clause 13.6).
fn reference(value: &Value, path: &Path) -> Result<Reference, Reply> {
    let mut fields = Fields::of(value, path)?;
    let (source, at) = fields.required("source")?;
    let source = one_of(source, &at, &["local", "public", "global"])?;
    let read = if source == "local" {
        let (value, at) = fields.required("id")?;
        let read = Reference::Local(id(value, &at)?.to_owned());
        fields.finish(&["source", "id"])?;
        read
    } else {
        let (value, at) = fields.required("objectNumber")?;
        let number = u16::try_from(integer(value, &at, 0, LAST_OBJECT_NUMBER, "OBJECT_NUMBER_BITS")?).unwrap_or(0);
        fields.finish(&["source", "objectNumber"])?;
        if source == "public" { Reference::Public(number) } else { Reference::Global(number) }
    };
    Ok(read)
}

/// A sprite's frame (section 5.7): a Local Object's id, or a
/// `TeletextObjectReference`.
///
/// # Errors
/// A `TypeError` for a document the schema refuses, a `RangeError` for
/// an object number out of range.
pub fn frame_reference(value: &Value, path: &Path) -> Result<Reference, Reply> {
    match value {
        Value::Text(_) => Ok(Reference::Local(id(value, path)?.to_owned())),
        _ => reference(value, path),
    }
}

/// One `TeletextTriplet` document at `place`.
///
/// # Errors
/// A `TypeError` for a document the schema refuses, a `RangeError` for a
/// value out of range or a form `place` may not hold (clauses 13.3 to
/// 13.5).
pub fn read(value: &Value, path: &Path, place: Place) -> Result<Element, Reply> {
    let mut fields = Fields::of(value, path)?;
    let (name, at) = fields.required("function")?;
    if let Some((_, why)) = LEFT_OUT.iter().find(|(left, _)| name.text() == Some(*left)) {
        return Err(at.type_error(&format!("{name:?} has no form: {why}", name = name.text().unwrap_or_default())));
    }
    let function = one_of(name, &at, &FUNCTIONS)?;
    if let Err(why) = place.allows(function) {
        return Err(at.range("TELETEXT_OBJECT_NESTING", &format!("{function} is not allowed here: {why}")));
    }
    let colour_of = |fields: &mut Fields<'_>| {
        let (value, at) = fields.required("colour")?;
        colour(value, &at)
    };
    let (element, known): (Element, &[&str]) = match function {
        "setActivePosition" => {
            let row = row(&mut fields)?;
            let column = match fields.optional("column") {
                Some((value, at)) => byte(value, &at, 0, last_column(), "COLUMNS")?,
                None => 0,
            };
            (fixed(TripletFunction::SetActivePosition { address: row_address(row), column }), &["function", "row", "column"])
        }
        "fullRowColour" => {
            let row = row(&mut fields)?;
            let index = colour_of(&mut fields)?;
            let to_bottom = fields.optional("toBottom").map(|(value, at)| boolean(value, &at)).transpose()?.unwrap_or(false);
            // S1 S0 in D6 D5: 00 this row only, 11 this row and every row
            // below (Table 28, row mode 00001).
            let high = if to_bottom { ROW_COLOUR_DOWN_TO_BOTTOM } else { ROW_COLOUR_THIS_ROW };
            (
                fixed(TripletFunction::FullRowColour { address: row_address(row), colour: ColourData { index, high } }),
                &["function", "row", "colour", "toBottom"],
            )
        }
        // The address is reserved; the engine writes 41, as Annex A.5
        // note 1 advises (DEC-7834 item 60).
        "fullScreenColour" => (fixed(TripletFunction::FullScreenColour(colour_data(colour_of(&mut fields)?))), &["function", "colour"]),
        "originModifier" => {
            let (value, at) = fields.required("rowOffset")?;
            let row_offset = // The row offset is 0 to 23 (Table 28, row mode 10000).
            byte(value, &at, 0, i64::from(LAST_ROW), "TELETEXT_ROWS")?;
            let (value, at) = fields.required("columnOffset")?;
            // "The valid range is 0 to 71 ... allowing access to the
            // side-panels" (Table 28, row mode 10000).
            let column_offset = byte(value, &at, 0, i64::from(MAX_ORIGIN_COLUMN_OFFSET), "ORIGIN_MODIFIER_COLUMN_OFFSET")?;
            (fixed(TripletFunction::OriginModifier { row_offset, column_offset }), &["function", "rowOffset", "columnOffset"])
        }
        "activeObjectInvocation" | "adaptiveObjectInvocation" | "passiveObjectInvocation" => {
            let kind = match function {
                "activeObjectInvocation" => ObjectKind::Active,
                "adaptiveObjectInvocation" => ObjectKind::Adaptive,
                _ => ObjectKind::Passive,
            };
            let (value, at) = fields.required("object")?;
            (Element::Invocation { kind, reference: reference(value, &at)? }, &["function", "object"])
        }
        "foregroundColour" | "backgroundColour" => {
            let column = column(&mut fields)?;
            let colour = colour_data(colour_of(&mut fields)?);
            let function = if function == "foregroundColour" {
                TripletFunction::ForegroundColour { column, colour }
            } else {
                TripletFunction::BackgroundColour { column, colour }
            };
            (fixed(function), &["function", "column", "colour"])
        }
        "blockMosaicCharacterFromG1Set" | "g3CharacterAtLevel15" | "g0Character" | "g3Character" | "g2Character" => {
            let column = column(&mut fields)?;
            let code = code(&mut fields)?;
            let function = match function {
                "blockMosaicCharacterFromG1Set" => TripletFunction::G1Character { column, code },
                "g3CharacterAtLevel15" => TripletFunction::G3Character { column, code, level_15_form: true },
                "g3Character" => TripletFunction::G3Character { column, code, level_15_form: false },
                "g0Character" => TripletFunction::G0Character { column, code },
                _ => TripletFunction::G2Character { column, code },
            };
            (fixed(function), &["function", "column", "code"])
        }
        "additionalFlashFunctions" => {
            let column = column(&mut fields)?;
            let (value, at) = fields.required("flash")?;
            let (mode, rate) = flash(value, &at)?;
            (fixed(TripletFunction::AdditionalFlash { column, mode, rate, reserved: 0 }), &["function", "column", "flash"])
        }
        "modifiedG0AndG2CharacterSetDesignation" => {
            let column = column(&mut fields)?;
            let (value, at) = fields.required("designation")?;
            let designation = byte(value, &at, 0, LAST_DESIGNATION, "TELETEXT_DESIGNATION")?;
            (fixed(TripletFunction::ModifiedDesignation { column, designation }), &["function", "column", "designation"])
        }
        "displayAttributes" => {
            let column = column(&mut fields)?;
            let (value, at) = fields.required("attributes")?;
            let attributes = display_attributes(value, &at)?;
            (fixed(TripletFunction::DisplayAttributes { column, attributes }), &["function", "column", "attributes"])
        }
        _ => {
            let column = column(&mut fields)?;
            let code = code(&mut fields)?;
            let (value, at) = fields.required("diacriticalMark")?;
            let diacritic = byte(value, &at, 0, LAST_MARK, "TELETEXT_DIACRITICAL_MARK")?;
            (fixed(TripletFunction::G0Diacritic { column, code, diacritic }), &["function", "column", "code", "diacriticalMark"])
        }
    };
    fields.finish(known)?;
    Ok(element)
}

/// `TeletextDisplayAttributes`: each bit by name, a bit left out 0.
fn display_attributes(value: &Value, path: &Path) -> Result<DisplayAttributes, Reply> {
    let mut fields = Fields::of(value, path)?;
    let mut bit = |name: &str| fields.optional(name).map(|(value, at)| boolean(value, &at)).transpose().map(Option::unwrap_or_default);
    let attributes = DisplayAttributes {
        double_height: bit("doubleHeight")?,
        boxing: bit("boxingWindow")?,
        conceal: bit("conceal")?,
        invert: bit("invertColour")?,
        underline: bit("underlineSeparatedMosaics")?,
        double_width: bit("doubleWidth")?,
    };
    fields.finish(&DISPLAY_ATTRIBUTES)?;
    Ok(attributes)
}

/// A list of triplet documents at `place`, at most `most`: an Origin
/// Modifier must be followed at once by an invocation, to which it
/// applies (Table 28, row mode 10000: "the object whose invocation
/// triplet immediately follows it").
///
/// # Errors
/// As [`read`]; `RangeError ORIGIN_MODIFIER` for an Origin Modifier
/// followed by anything else or by nothing; `RangeError` naming `bound`
/// for a list past `most`.
pub fn read_list(value: &Value, path: &Path, place: Place, most: usize, bound: &str) -> Result<Vec<Element>, Reply> {
    let items = list(value, path)?;
    if items.len() > most {
        return Err(path.range(bound, &format!("at most {most} triplets here, not {} (clauses 9.4.1 and 10.3.1)", items.len())));
    }
    let mut elements = Vec::with_capacity(items.len());
    for (at, item) in items.iter().enumerate() {
        elements.push(read(item, &path.item(at), place)?);
    }
    for (at, element) in elements.iter().enumerate() {
        if is_origin_modifier(element) && !matches!(elements.get(at.saturating_add(1)), Some(Element::Invocation { .. })) {
            return Err(path.item(at).range(
                "ORIGIN_MODIFIER",
                "an Origin Modifier applies to \"the object whose invocation triplet immediately follows it\" (Table 28), and an invocation does not follow it",
            ));
        }
    }
    Ok(elements)
}

/// Whether `element` is an Origin Modifier.
fn is_origin_modifier(element: &Element) -> bool {
    matches!(element, Element::Fixed(triplet) if matches!(triplet.function(), TripletFunction::OriginModifier { .. }))
}

/// `TeletextObjectDefinition`: `{ type, usage?, triplets }`.
///
/// # Errors
/// As [`read_list`]; `RangeError LOCAL_OBJECT_TRIPLETS` past 206 triplets.
pub fn read_object(value: &Value, path: &Path) -> Result<Object, Reply> {
    let mut fields = Fields::of(value, path)?;
    let (kind, at) = fields.required("type")?;
    let kind = match one_of(kind, &at, &["active", "adaptive", "passive"])? {
        "active" => ObjectKind::Active,
        "adaptive" => ObjectKind::Adaptive,
        _ => ObjectKind::Passive,
    };
    // Object Usage, the definition's S1 S0 (Table 28): 01 Level 2.5, 10
    // Level 3.5, 11 both, which is the default (script-api.md 5.4).
    let usage = match fields.optional("usage") {
        Some((value, at)) => match one_of(value, &at, &["2.5", "3.5", "2.5-and-3.5"])? {
            "2.5" => LEVEL_BIT_25,
            "3.5" => LEVEL_BIT_35,
            _ => LEVEL_BIT_25 | LEVEL_BIT_35,
        },
        None => LEVEL_BIT_25 | LEVEL_BIT_35,
    };
    let (value, at) = fields.required("triplets")?;
    let elements = read_list(value, &at, Place::of(kind), LOCAL_OBJECT_TRIPLETS, "LOCAL_OBJECT_TRIPLETS")?;
    fields.finish(&["type", "usage", "triplets"])?;
    Ok(Object { kind, usage, elements })
}

/// The active position after `triplet` from `at`, as clause 12.3.2 moves
/// it, for ordering (Annex A.4): a row triplet that sets the row, a column
/// triplet its column. NeoTeletext's control and row set triplets, in
/// modes Table 29 reserves, move nothing in the engine, but are placed by
/// their address all the same.
fn position_after(triplet: Triplet, at: (u8, u8)) -> (u8, u8) {
    match triplet.function() {
        TripletFunction::SetActivePosition { address, column } => (row_of(address), if usize::from(column) < COLUMNS { column } else { at.1 }),
        TripletFunction::FullRowColour { address, .. } => (row_of(address), 0),
        TripletFunction::ReservedColumn { column, mode, .. } if mode == MODE_CONTROL || mode == MODE_ROW_SET => (at.0, column),
        function => function.active_column().map_or(at, |column| (at.0, column)),
    }
}

/// Whether `triplet` sets the row of the active position.
fn sets_row(triplet: Triplet) -> bool {
    matches!(triplet.function(), TripletFunction::SetActivePosition { .. } | TripletFunction::FullRowColour { .. })
}

/// Whether `triplet` moves the active position at all.
fn moves(triplet: Triplet) -> bool {
    position_after(triplet, (u8::MAX, u8::MAX)) != (u8::MAX, u8::MAX)
}

/// The triplets the page plane needs (its marks, its runs' sets, the
/// bitmap's colours, the components' looks and the controls; [`super::model::Model::stream`]),
/// each with the cell it is at, its Set Active Position triplets dropped.
fn placed(plane: &[Triplet]) -> Vec<((u8, u8), Triplet)> {
    let mut at = (0, 0);
    let mut out = Vec::with_capacity(plane.len());
    for triplet in plane {
        at = position_after(*triplet, at);
        if !sets_row(*triplet) {
            out.push((at, *triplet));
        }
    }
    out
}

/// Where [`merge_into`] puts what it lays out: kept as elements for
/// [`Enhancement::layout`], or only counted for the page's running count
/// (G0 of DEC-7699 item 10; TODO-7705). One walk serves both, so the count
/// is the layout's length by construction.
trait Sink {
    /// A triplet the merge writes itself: a plane triplet, or the Set
    /// Active Position before one.
    fn fixed(&mut self, triplet: Triplet);
    /// One of the program's own elements.
    fn element(&mut self, element: &Element);
}

impl Sink for Vec<Element> {
    fn fixed(&mut self, triplet: Triplet) {
        self.push(Element::Fixed(triplet));
    }

    fn element(&mut self, element: &Element) {
        self.push(element.clone());
    }
}

/// A [`Sink`] that counts.
struct Count(usize);

impl Sink for Count {
    fn fixed(&mut self, _: Triplet) {
        self.0 = self.0.saturating_add(1);
    }

    fn element(&mut self, _: &Element) {
        self.0 = self.0.saturating_add(1);
    }
}

/// The plane triplets of one row, `triplets` as [`super::model::Model::row_triplets`]
/// writes them (column triplets only, by column), each with the cell it is
/// at: what [`placed`] gives for that row of the whole stream, whose Set
/// Active Position before the row puts the active position at the row's
/// column 0.
pub fn placed_in_row(row: u8, triplets: &[Triplet]) -> impl Iterator<Item = ((u8, u8), Triplet)> + '_ {
    triplets.iter().scan((row, 0_u8), |at, triplet| {
        *at = position_after(*triplet, *at);
        Some((*at, *triplet))
    })
}

/// The program with the plane's triplets merged into it by position, so
/// that the whole is in the order of increasing address Annex A.4 asks
/// for wherever the program itself is: a plane triplet goes before the
/// first program triplet that moves the active position past it, never
/// between an Origin Modifier and its invocation, and never so as to
/// change the row a program's column triplet acts on.
fn merge(program: &[Element], plane: &[Triplet]) -> Vec<Element> {
    let placed = placed(plane);
    let mut out = Vec::with_capacity(program.len().saturating_add(placed.len()));
    merge_into(program, placed.into_iter(), &mut out);
    out
}

/// [`merge`]'s walk, with the plane's triplets already placed and what it
/// lays out given to `out`.
fn merge_into(program: &[Element], placed: impl Iterator<Item = ((u8, u8), Triplet)>, out: &mut impl Sink) {
    /// A plane triplet at `cell`, after a Set Active Position when the
    /// active position is on another row or past its column.
    fn emit(out: &mut impl Sink, at: &mut (u8, u8), cell: (u8, u8), triplet: Triplet) {
        if at.0 != cell.0 || at.1 > cell.1 {
            out.fixed(set_active_position(cell.0, 0));
            *at = (cell.0, 0);
        }
        out.fixed(triplet);
        *at = (cell.0, at.1.max(cell.1));
    }
    let mut pending = placed.peekable();
    let mut at = (0_u8, 0_u8);
    for element in program {
        if let Element::Fixed(triplet) = element
            && moves(*triplet)
        {
            let target = position_after(*triplet, at);
            let row_too = sets_row(*triplet);
            while let Some((cell, plane)) = pending.next_if(|(cell, _)| *cell <= target && (row_too || cell.0 == at.0)) {
                emit(out, &mut at, cell, plane);
            }
        }
        out.element(element);
        if let Element::Fixed(triplet) = element {
            at = position_after(*triplet, at);
        }
    }
    for (cell, plane) in pending {
        emit(out, &mut at, cell, plane);
    }
}

/// The local object number of the triplet at `index` of the packets X/26:
/// N7 to N4 the designation code, N3 to N0 the triplet number (Table 28,
/// Local Object), N8 zero.
fn local_number(index: usize) -> ObjectNumber {
    let designation = index.checked_div(TRIPLETS_PER_PACKET).unwrap_or(0);
    let triplet = index.checked_rem(TRIPLETS_PER_PACKET).unwrap_or(0);
    let number = designation.checked_shl(OBJECT_NUMBER_N4_SHIFT).unwrap_or(0) | triplet;
    ObjectNumber(u16::try_from(number).unwrap_or(0))
}

impl Enhancement {
    /// `owner`'s Local Object `id`.
    #[must_use]
    pub fn object(&self, owner: ContextId, id: &str) -> Option<&Object> {
        self.objects.iter().find(|(context, held, _)| *context == owner && held == id).map(|(_, _, object)| object)
    }

    /// Defines or replaces `owner`'s Local Object `id`; a replaced object
    /// keeps its place, so its id keeps its definition's order.
    pub fn define(&mut self, owner: ContextId, id: &str, object: Object) {
        match self.objects.iter_mut().find(|(context, held, _)| *context == owner && held == id) {
            Some((_, _, held)) => *held = object,
            None => self.objects.push((owner, id.to_owned(), object)),
        }
    }

    /// Removes `owner`'s Local Object `id`; whether it was defined.
    pub fn remove(&mut self, owner: ContextId, id: &str) -> bool {
        let before = self.objects.len();
        self.objects.retain(|(context, held, _)| !(*context == owner && held == id));
        self.objects.len() != before
    }

    /// Removes every Local Object of `owner`; whether there was one.
    pub fn remove_owner(&mut self, owner: ContextId) -> bool {
        let before = self.objects.len();
        self.objects.retain(|(context, _, _)| *context != owner);
        self.objects.len() != before
    }

    /// Checks that every local invocation of the program and of every
    /// Local Object names a Local Object of its type (clause 13.6; Table
    /// 28), as the next change of the program must (DEC-7834 item 56).
    ///
    /// # Errors
    /// As [`Self::check`].
    pub fn check_references(&self, call: &'static str) -> Result<(), Reply> {
        self.check(call, ContextId::Page, "the local enhancement data", &self.program)?;
        for (owner, id, object) in &self.objects {
            self.check(call, *owner, id, &object.elements)?;
        }
        Ok(())
    }

    /// Checks the invocations of `owner`'s Local Object `id` alone, as
    /// defining it must.
    ///
    /// # Errors
    /// As [`Self::check`].
    pub fn check_object(&self, call: &'static str, owner: ContextId, id: &str) -> Result<(), Reply> {
        self.object(owner, id).map_or(Ok(()), |object| self.check(call, owner, id, &object.elements))
    }

    /// Checks that each local invocation of `elements`, held by `holder`
    /// of the context `owner`, names a Local Object of `owner`'s of its
    /// type. A local id defined nowhere is
    /// the `RangeError LOCAL_OBJECT` section 5.2 names; one of another
    /// type a `TypeError`, since the receiver would find no definition of
    /// the type invoked.
    ///
    /// # Errors
    /// The first invocation that names no such object.
    fn check(&self, call: &'static str, owner: ContextId, holder: &str, elements: &[Element]) -> Result<(), Reply> {
        for element in elements {
            let Element::Invocation { kind, reference: Reference::Local(id) } = element else { continue };
            match self.object(owner, id) {
                None => {
                    return Err(Reply::Range(format!(
                        "LOCAL_OBJECT: {call}: {holder} invokes the Local Object {}, which defineObject has not defined (or removeObject removed); define it, or change what invokes it (script-api.md section 5.4; clause 13.6)",
                        quote(id)
                    )));
                }
                Some(object) if object.kind != *kind => {
                    return Err(Reply::Type(format!(
                        "{call}: {holder} invokes the Local Object {} as {} Object, and it is {} Object (Table 28: the invocation's type is the definition's)",
                        quote(id),
                        kind_name(*kind),
                        kind_name(object.kind)
                    )));
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// Whether the local enhancement data of `data` triplets ends with a
    /// Termination Marker: always, but where no Object Definition follows
    /// and the data fills every triplet, `LOCAL_TRIPLETS`. EN 300 706
    /// Annex A.3: "a Termination Marker triplet should be transmitted
    /// after the local enhancement data, prior to any Object Definition
    /// triplets"; with no definition after it and no triplet left there is
    /// nothing to mark, and a receiver reads no further than the last; without this rule a page could
    /// not reach the engine's `MAX_CONTROLS` (202: five rows of forty
    /// controls and a sixth of two, beside their six row addresses, every
    /// triplet; the engine's DEC-8349, the limits audit's T-2), only 201.
    const fn data_marker(data: usize, no_objects: bool) -> bool {
        !(no_objects && data >= LOCAL)
    }

    /// The number of triplets [`Self::layout`] would give for the plane
    /// triplets `placed` (as [`placed_in_row`] gives them, row after
    /// row), counted without writing them: the page's running count (G0
    /// of DEC-7699 item 10; TODO-7705; script-api.md section 5.3). It
    /// follows `layout` step by step: the merged data, the Termination
    /// Marker, each Local Object's definition and triplets, and the
    /// closing marker where there is room.
    #[must_use]
    pub fn count(&self, placed: impl Iterator<Item = ((u8, u8), Triplet)>) -> usize {
        let mut data = Count(0);
        merge_into(&self.program, placed, &mut data);
        if data.0 == 0 && self.objects.is_empty() {
            return 0;
        }
        let mut total = data.0.saturating_add(usize::from(Self::data_marker(data.0, self.objects.is_empty())));
        for (_, _, object) in &self.objects {
            total = total.saturating_add(object.elements.len()).saturating_add(1);
        }
        if !self.objects.is_empty() && total < LOCAL {
            total = total.saturating_add(1);
        }
        total
    }

    /// The page's packets X/26 with `plane`, the page plane's own triplets
    /// in increasing order, merged into the local enhancement data
    /// (clause 13.1's order; see the module's text). Nothing at all when
    /// there is no data and no object. A local invocation whose object is
    /// no longer defined (DEC-7834 item 56: the next change refuses it) is
    /// pointed at the Termination Marker, where the receiver finds no
    /// definition and draws nothing.
    #[must_use]
    pub fn layout(&self, plane: &[Triplet]) -> Layout {
        let data = merge(&self.program, plane);
        if data.is_empty() && self.objects.is_empty() {
            return Layout::default();
        }
        // Where each object's definition lies, before any invocation is
        // written: an invocation may name an object defined after it.
        let marker = data.len();
        let mut placed = Vec::with_capacity(self.objects.len());
        let mut sizes = Vec::new();
        let mut index = marker.saturating_add(1);
        for (owner, id, object) in &self.objects {
            placed.push((*owner, id.as_str(), object.kind, local_number(index)));
            let size = object.elements.len().saturating_add(1);
            if *owner == ContextId::Page {
                sizes.push((id.clone(), size));
            }
            index = index.saturating_add(size);
        }
        let nowhere = local_number(marker);
        // A local invocation names an object of its holder's context.
        let resolve = |owner: ContextId, element: &Element| match element {
            Element::Fixed(triplet) => *triplet,
            Element::Invocation { kind, reference } => {
                let (source, number) = match reference {
                    Reference::Local(id) => (
                        ObjectSource::Local,
                        placed
                            .iter()
                            .find(|(context, held, held_kind, _)| *context == owner && *held == id && held_kind == kind)
                            .map_or(nowhere, |(_, _, _, number)| *number),
                    ),
                    Reference::Public(number) => (ObjectSource::Public, ObjectNumber(*number)),
                    Reference::Global(number) => (ObjectSource::Global, ObjectNumber(*number)),
                };
                TripletFunction::ObjectInvocation { source, kind: *kind, number }.to_triplet()
            }
        };
        let mut triplets: Vec<Triplet> = data.iter().map(|element| resolve(ContextId::Page, element)).collect();
        if Self::data_marker(triplets.len(), self.objects.is_empty()) {
            let ending = if self.objects.is_empty() { TERMINATION_LOCAL_DATA_END } else { TERMINATION_LOCAL_DATA_OBJECTS_FOLLOW };
            triplets.push(TripletFunction::Termination { kind: ending }.to_triplet());
        }
        for ((owner, _, object), (_, _, _, number)) in self.objects.iter().zip(&placed) {
            triplets.push(TripletFunction::ObjectDefinition { usage: ObjectUsage(object.usage), kind: object.kind, number: *number }.to_triplet());
            triplets.extend(object.elements.iter().map(|element| resolve(*owner, element)));
        }
        // The last packet's unused triplets repeat its last (the
        // engine's packer, Table 28's "filled with repetitions of the data
        // in the termination group"), so the objects end with a
        // Termination Marker where there is room, lest an object's last
        // triplet be repeated.
        if !self.objects.is_empty() && triplets.len() < LOCAL {
            triplets.push(TripletFunction::Termination { kind: TERMINATION_LOCAL_OBJECT_LAST }.to_triplet());
        }
        let placed = placed.into_iter().map(|(owner, id, kind, number)| (owner, id.to_owned(), kind, number)).collect();
        Layout { triplets, objects: sizes, placed, nowhere: Some(nowhere) }
    }
}

/// "an Active", "an Adaptive" or "a Passive", for errors.
const fn kind_name(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Active => "an Active",
        ObjectKind::Adaptive => "an Adaptive",
        ObjectKind::Passive => "a Passive",
    }
}

/// The name the cost report counts a triplet under: its Table 27 to 29
/// function in camelCase, as the documents name it, the Termination
/// Marker as `terminationMarker`, and NeoTeletext's own triplets in modes
/// Table 29 reserves as `control` (the engine's decision E.127) and
/// `rowSet` (DEC-2179).
#[must_use]
pub fn function_name(triplet: Triplet) -> &'static str {
    match triplet.function() {
        TripletFunction::FullScreenColour(_) => "fullScreenColour",
        TripletFunction::FullRowColour { .. } => "fullRowColour",
        TripletFunction::SetActivePosition { .. } => "setActivePosition",
        TripletFunction::OriginModifier { .. } => "originModifier",
        TripletFunction::ObjectInvocation { kind: ObjectKind::Active, .. } => "activeObjectInvocation",
        TripletFunction::ObjectInvocation { kind: ObjectKind::Adaptive, .. } => "adaptiveObjectInvocation",
        TripletFunction::ObjectInvocation { kind: ObjectKind::Passive, .. } => "passiveObjectInvocation",
        TripletFunction::ObjectDefinition { kind: ObjectKind::Active, .. } => "activeObjectDefinition",
        TripletFunction::ObjectDefinition { kind: ObjectKind::Adaptive, .. } => "adaptiveObjectDefinition",
        TripletFunction::ObjectDefinition { kind: ObjectKind::Passive, .. } => "passiveObjectDefinition",
        TripletFunction::Termination { .. } => "terminationMarker",
        TripletFunction::ForegroundColour { .. } => "foregroundColour",
        TripletFunction::G1Character { .. } => "blockMosaicCharacterFromG1Set",
        TripletFunction::G3Character { level_15_form: true, .. } => "g3CharacterAtLevel15",
        TripletFunction::G3Character { level_15_form: false, .. } => "g3Character",
        TripletFunction::BackgroundColour { .. } => "backgroundColour",
        TripletFunction::AdditionalFlash { .. } => "additionalFlashFunctions",
        TripletFunction::ModifiedDesignation { .. } => "modifiedG0AndG2CharacterSetDesignation",
        TripletFunction::G0Character { .. } => "g0Character",
        TripletFunction::DisplayAttributes { .. } => "displayAttributes",
        TripletFunction::G2Character { .. } => "g2Character",
        TripletFunction::G0Diacritic { .. } => "g0CharacterWithDiacriticalMark",
        TripletFunction::ReservedColumn { mode, .. } if mode == MODE_CONTROL => "control",
        TripletFunction::ReservedColumn { mode, .. } if mode == MODE_ROW_SET => "rowSet",
        _ => "reserved",
    }
}

impl Layout {
    /// The packets X/26 the triplets fill, 13 a packet (clause 12.3.1).
    #[must_use]
    pub fn packets(&self) -> usize {
        self.triplets.len().div_ceil(TRIPLETS_PER_PACKET)
    }

    /// The triplet-cost report, `TeletextTripletCost` (script-api.md
    /// section 5.3), as JSON text.
    #[must_use]
    pub fn cost_json(&self) -> String {
        let mut by_function: Vec<(&str, usize)> = Vec::new();
        for triplet in &self.triplets {
            let name = function_name(*triplet);
            match by_function.iter_mut().find(|(held, _)| *held == name) {
                Some((_, count)) => *count = count.saturating_add(1),
                None => by_function.push((name, 1)),
            }
        }
        let mut out = format!("{{\"limit\":{LOCAL},\"used\":{},\"packets\":{},\"byFunction\":{{", self.triplets.len(), self.packets());
        for (at, (name, count)) in by_function.iter().enumerate() {
            let comma = if at == 0 { "" } else { "," };
            let _ = write!(out, "{comma}\"{name}\":{count}");
        }
        out.push_str("},\"byObject\":{");
        for (at, (id, count)) in self.objects.iter().enumerate() {
            let comma = if at == 0 { "" } else { "," };
            let _ = write!(out, "{comma}{}:{count}", quote(id));
        }
        out.push_str("}}");
        out
    }
}

/// The name of a flash mode or rate, from its bits.
fn flash_name(names: &[(&'static str, u8)], bits: u8) -> &'static str {
    names.iter().find(|(_, held)| *held == bits).map_or("slow", |(name, _)| *name)
}

/// `element` as the `TeletextTriplet` document that writes it, for the
/// encoders' replies (script-api.md section 5.3: the same result can be
/// written with `program`); `None` for a triplet no document writes.
#[must_use]
pub fn document(element: &Element) -> Option<String> {
    let triplet = match element {
        Element::Fixed(triplet) => *triplet,
        Element::Invocation { kind, reference } => {
            let function = match kind {
                ObjectKind::Active => "activeObjectInvocation",
                ObjectKind::Adaptive => "adaptiveObjectInvocation",
                ObjectKind::Passive => "passiveObjectInvocation",
            };
            let object = match reference {
                Reference::Local(id) => format!("{{\"source\":\"local\",\"id\":{}}}", quote(id)),
                Reference::Public(number) => format!("{{\"source\":\"public\",\"objectNumber\":{number}}}"),
                Reference::Global(number) => format!("{{\"source\":\"global\",\"objectNumber\":{number}}}"),
            };
            return Some(format!("{{\"function\":\"{function}\",\"object\":{object}}}"));
        }
    };
    let name = function_name(triplet);
    let body = match triplet.function() {
        TripletFunction::SetActivePosition { address, column } => format!("\"row\":{},\"column\":{column}", row_of(address)),
        TripletFunction::FullRowColour { address, colour } => {
            format!("\"row\":{},\"colour\":{},\"toBottom\":{}", row_of(address), colour.index, colour.high == ROW_COLOUR_DOWN_TO_BOTTOM)
        }
        TripletFunction::FullScreenColour(colour) => format!("\"colour\":{}", colour.index),
        TripletFunction::OriginModifier { row_offset, column_offset } => format!("\"rowOffset\":{row_offset},\"columnOffset\":{column_offset}"),
        TripletFunction::ForegroundColour { column, colour } | TripletFunction::BackgroundColour { column, colour } => {
            format!("\"column\":{column},\"colour\":{}", colour.index)
        }
        TripletFunction::G1Character { column, code }
        | TripletFunction::G3Character { column, code, .. }
        | TripletFunction::G0Character { column, code }
        | TripletFunction::G2Character { column, code } => format!("\"column\":{column},\"code\":{code}"),
        TripletFunction::G0Diacritic { column, code, diacritic } => format!("\"column\":{column},\"code\":{code},\"diacriticalMark\":{diacritic}"),
        TripletFunction::AdditionalFlash { column, mode, rate, .. } => {
            format!("\"column\":{column},\"flash\":{{\"mode\":\"{}\",\"rate\":\"{}\"}}", flash_name(&FLASH_MODES, mode), flash_name(&FLASH_RATES, rate))
        }
        TripletFunction::ModifiedDesignation { column, designation } => format!("\"column\":{column},\"designation\":{designation}"),
        TripletFunction::DisplayAttributes { column, attributes } => {
            let bits = [attributes.double_height, attributes.boxing, attributes.conceal, attributes.invert, attributes.underline, attributes.double_width];
            let set: Vec<String> = DISPLAY_ATTRIBUTES.iter().zip(bits).filter(|(_, on)| *on).map(|(name, _)| format!("\"{name}\":true")).collect();
            format!("\"column\":{column},\"attributes\":{{{}}}", set.join(","))
        }
        _ => return None,
    };
    Some(format!("{{\"function\":\"{name}\",{body}}}"))
}
