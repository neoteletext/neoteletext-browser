//! The teletext API's host (work package T1 of script-api.md; sections
//! 5.1, 5.2, 5.4, 5.5 and 5.6, operations 100 to 119 of section 10.2;
//! DEC-7247 item 2). Teletext is programmed as what it is, not behind a
//! drawing surface:
//!
//! - **the page plane** ([`model`]): rows 1 to 23 of forty cells, each a
//!   seven-bit code. A spacing attribute occupies a cell, so `page.put`
//!   places the attributes its style needs in the cells before its text,
//!   as a Level 1 page is authored (EN 300 706 clause 12.2, Table 26),
//!   and refuses by `RangeError TELETEXT_ATTRIBUTE_CELL` when one of
//!   those cells is not free;
//! - **the local enhancement data** ([`enhancement`], [`encoders`]):
//!   packets X/26 (clause 12.3), a program of triplets each named by its
//!   Table 27 to 29 function, and the page's Local Objects (clause 13.1),
//!   every triplet of them paid for from [`LOCAL_TRIPLETS`]; the
//!   components' looks (`nt.ui`) are written into the same data;
//! - **controls**: cells the page answers itself, by NeoTeletext's
//!   control triplet (the engine's decision E.127);
//! - **the Colour Map** ([`colours`]): entries 0 to 31 but entry 8,
//!   redefined by X/28/0 Format 1 and X/28/4, and the page's settings
//!   (X/28/0 Format 1, Table 4);
//! - **text** ([`text`]): through the engine's own encoder, for the
//!   page's language or a run's own;
//! - **the sixel bitmap** ([`bitmap`], work package T3): two buffers of
//!   sixels beside these, which `present()` has the engine turn into the
//!   codes of the plane's rows it owns and into triplets of the same
//!   local enhancement data.
//!
//! The host holds the page as the script drew it and, for each step,
//! stages only what changed as the batch's sections `TELETEXT_ROWS`,
//! `TELETEXT_ENHANCEMENT`, `TELETEXT_SETTINGS`, `ANIMATE` and `LABELS`
//! ([`Teletext::fill`]). It writes no packet: the decoder does (section
//! 11.2). Everything here is fixed in size, so a script cannot make the
//! host hold more for teletext than a page (section 10.1 rule 7).
//!
//! Every operation validates all of its arguments and the page's triplet
//! budget before it changes anything (rule 3). A change of the plane
//! alone is made in place with a copy of the plane kept to restore; any
//! other is made to a copy of the page. Either way only the rows that
//! changed are laid out again and the page's triplets are counted from
//! the rows kept ([`count`], G0 of DEC-7699 item 10), and a change past
//! the budget is undone.

pub mod bitmap;
pub mod colours;
pub mod count;
pub mod encoders;
pub mod enhancement;
pub mod limits;
pub mod model;
pub mod program;
pub mod sprites;
pub mod surface;
pub mod text;
pub mod ui;

use neoteletext_core::consts::{
    ALPHA_BLACK, BLACK_BACKGROUND, COLOUR_BLACK, COLUMNS, CONCEAL, CONTIGUOUS_MOSAICS, DOUBLE_HEIGHT, DOUBLE_SIZE, DOUBLE_WIDTH, END_BOX, FLASH, HOLD_MOSAICS,
    MOSAIC_BLACK, NEW_BACKGROUND, NORMAL_SIZE, RELEASE_MOSAICS, SEPARATED_MOSAICS, SPACE, START_BOX, STEADY,
};
use neoteletext_rules::animate::{Operation, OperationKind};
use neoteletext_rules::table::Target;
use protocol::script::batch::{Label, MAX_ROW_CODE, TeletextRow, TeletextSettings, Triplet};
use protocol::script::teletext::{control_cell, control_handle};
use protocol::script::{Batch, ContextId, ContextOpen, Level, Renderer};

use self::colours::ColourMap;
use self::enhancement::{LOCAL, Place, document, read_list, read_object};
use self::limits::{
    BLIT_CODES, FIRST_ROW, LAST_COLOUR8, LAST_COLUMN, LAST_DOUBLE_HEIGHT_ROW, LAST_ROW, LOCAL_TRIPLETS, MAX_CONTROLS, PLANE_ROWS, TELETEXT_DEFINABLE_COLOURS,
};
use self::model::{Control, Model, PlaneCell, Rect, foreground_at};
use self::sprites::limits::{CHANNEL_SHARE_SPRITES, CONTROL_SHARE_OPERATIONS, MAX_ANIMATED_OBJECTS, MAX_SPRITES, PAGE_SHARE_SPRITES};
use self::sprites::{Matching, SpriteOwn, Sprites, ThingOperation, WRITTEN_ALL, class_of, has_class, label_of, overlap};
use self::text::Languages;
use crate::host::{Payload, Reply};
use crate::json::{self, Fields, Path, Value};
use crate::limits::{MAX_LABEL_BYTES, MAX_POINTER_OBJECTS};
use crate::ops::Op;

/// The script-side half of the teletext API, which follows the shared
/// core's in the prelude.
pub const PRELUDE: &str = concat!(include_str!("teletext.js"), include_str!("teletext_sprites.js"));

/// How a style member that is on or off crosses the host call, two bits
/// each of an operation's `flags` (this session's packing; section 10.2
/// says only "flags"): not given, off, on.
const NOT_GIVEN: i32 = 0;
const OFF: i32 = 1;
const ON: i32 = 2;
/// `mosaic` has a third value beside off (`false`) and on
/// (`"contiguous"`): `"separated"`.
const SEPARATED: i32 = 3;
/// The mask of one style member's two bits.
const MEMBER_MASK: i32 = 3;
/// Where each style member's bits lie in `flags`.
const FLASH_SHIFT: u32 = 0;
const CONCEAL_SHIFT: u32 = 2;
const BOX_SHIFT: u32 = 4;
const HOLD_SHIFT: u32 = 6;
const MOSAIC_SHIFT: u32 = 8;
/// One past the greatest `flags` of `page.put`.
const PUT_FLAGS_END: i32 = 1 << (MOSAIC_SHIFT + 2);
/// An argument that stands for "not given" or "leave as it is".
const NONE: i32 = -1;

/// The numbers the prelude's teletext part shares with this file, written
/// in front of the prelude as the table `TT` (section 10.1: defined once,
/// in Rust).
#[must_use]
pub fn prelude_numbers() -> Vec<(&'static str, i64)> {
    let mut numbers = vec![
        ("NOT_GIVEN", i64::from(NOT_GIVEN)),
        ("OFF", i64::from(OFF)),
        ("ON", i64::from(ON)),
        ("SEPARATED", i64::from(SEPARATED)),
        ("FLASH_SHIFT", i64::from(FLASH_SHIFT)),
        ("CONCEAL_SHIFT", i64::from(CONCEAL_SHIFT)),
        ("BOX_SHIFT", i64::from(BOX_SHIFT)),
        ("HOLD_SHIFT", i64::from(HOLD_SHIFT)),
        ("MOSAIC_SHIFT", i64::from(MOSAIC_SHIFT)),
        ("NONE", i64::from(NONE)),
        ("QUERY_BOUNDS", i64::from(QUERY_BOUNDS)),
        ("QUERY_OVERLAPS", i64::from(QUERY_OVERLAPS)),
        ("QUERY_HITS", i64::from(QUERY_HITS)),
        ("FIRST_ROW", i64::from(FIRST_ROW)),
        ("LAST_ROW", i64::from(LAST_ROW)),
        ("LAST_COLUMN", i64::from(LAST_COLUMN)),
        // A block's cells as object triplets (section 5.4): a pattern's
        // sixels 0 to 4 and its sixel 5 (clause 15.6.1), and the modes of
        // a G2 character and a G0 character with no mark (Table 29).
        ("G1_LOW_SIXELS", i64::from(neoteletext_core::consts::MOSAIC_LOW_BITS)),
        ("G1_LAST_SIXEL", i64::from(neoteletext_core::consts::MOSAIC_BIT5)),
        ("MODE_G2", i64::from(neoteletext_core::consts::MODE_G2)),
        ("MODE_G0_NO_DIACRITIC", i64::from(neoteletext_core::consts::MODE_G0_NO_DIACRITIC)),
    ];
    numbers.extend(sprites::prelude_numbers());
    numbers.extend(program::prelude_numbers());
    numbers.extend(surface::prelude_numbers());
    numbers.extend(limit_numbers());
    numbers
}

/// `nt.teletext.limits` (script-api.md section 10.6; the limits card
/// `nt-teletext.limits.json`), each from the constant that defines it, as
/// the prelude's table `TT` carries them under `LIMIT_` and the card's
/// name. The bounds of cell programs and mosaic surfaces are with their
/// numbers ([`program::prelude_numbers`], [`surface::prelude_numbers`]).
fn limit_numbers() -> Vec<(&'static str, i64)> {
    use neoteletext_core::consts::{
        COLOUR_MAP_ENTRIES, DOUBLE_HEIGHT_LAST_ROW, OBJECT_BODY_TRIPLETS, OBJECT_INVOCATIONS_PER_TYPE, OBJECT_NUMBER_BITS, SIDE_PANEL_HALF_COLUMNS,
        TRIPLETS_PER_PACKET,
    };
    use neoteletext_picture::bitmap::{BITMAP_HEIGHT, BITMAP_WIDTH};
    let count = |value: usize| i64::try_from(value).unwrap_or(i64::MAX);
    vec![
        ("LIMIT_firstRow", i64::from(FIRST_ROW)),
        ("LIMIT_lastRow", i64::from(LAST_ROW)),
        ("LIMIT_columns", count(COLUMNS)),
        ("LIMIT_doubleHeightLastRow", count(DOUBLE_HEIGHT_LAST_ROW)),
        ("LIMIT_localEnhancementTriplets", count(LOCAL_TRIPLETS)),
        // Designation codes 0 to 14 only, which some Level 1.5 decoders
        // read (clause 10.1): one packet of 13 fewer.
        ("LIMIT_level15Triplets", count(LOCAL_TRIPLETS.saturating_sub(TRIPLETS_PER_PACKET))),
        ("LIMIT_objectBodyTriplets", i64::from(OBJECT_BODY_TRIPLETS)),
        ("LIMIT_objectInvocationsPerType", i64::from(OBJECT_INVOCATIONS_PER_TYPE)),
        ("LIMIT_objectNumberBits", i64::from(OBJECT_NUMBER_BITS)),
        // The right panel and the left together, two halves of Table
        // 21's width each (clause 12.5.3: columns 40 to 71 in all, 16 a
        // side at most).
        ("LIMIT_sidePanelColumns", i64::from(SIDE_PANEL_HALF_COLUMNS).saturating_mul(2)),
        ("LIMIT_colourMapEntries", count(COLOUR_MAP_ENTRIES)),
        ("LIMIT_definableColours", count(TELETEXT_DEFINABLE_COLOURS)),
        ("LIMIT_maxSprites", count(MAX_SPRITES)),
        ("LIMIT_maxObjectFrames", count(sprites::limits::MAX_OBJECT_FRAMES)),
        ("LIMIT_maxControls", count(MAX_CONTROLS)),
        ("LIMIT_maxTextChars", count(limits::MAX_TEXT_CHARS)),
        ("LIMIT_bitmapWidth", count(BITMAP_WIDTH)),
        ("LIMIT_bitmapHeight", count(BITMAP_HEIGHT)),
    ]
}

/// A `RangeError` naming `bound`.
fn range(bound: &str, detail: &str) -> Reply {
    Reply::Range(format!("{bound}: {detail}"))
}

/// A `TypeError`.
fn type_error(detail: &str) -> Reply {
    Reply::Type(detail.to_owned())
}

/// Exactly `N` whole numbers, or a `TypeError` saying so.
fn exactly<const N: usize>(op: Op, ints: &[i32]) -> Result<[i32; N], Reply> {
    <[i32; N]>::try_from(ints).map_err(|_| Reply::Type(format!("operation {op:?} takes {N} whole numbers, not {}", ints.len())))
}

/// The payload as a string, or a `TypeError`.
fn text_of(op: Op, payload: Payload<'_>) -> Result<&str, Reply> {
    match payload {
        Payload::Text(bytes) => core::str::from_utf8(bytes).map_err(|_| Reply::Type(format!("operation {op:?}'s string is not well-formed Unicode"))),
        _ => Err(Reply::Type(format!("operation {op:?} takes a string"))),
    }
}

/// The payload as bytes, or a `TypeError`.
fn bytes_of(op: Op, payload: Payload<'_>) -> Result<&[u8], Reply> {
    match payload {
        Payload::Bytes(bytes) => Ok(bytes),
        _ => Err(Reply::Type(format!("operation {op:?} takes a Uint8Array"))),
    }
}

/// No payload, or a `TypeError`.
fn no_payload(op: Op, payload: Payload<'_>) -> Result<(), Reply> {
    if payload == Payload::None { Ok(()) } else { Err(Reply::Type(format!("operation {op:?} takes no payload"))) }
}

/// The payload as a JSON document's bytes: a string the prelude wrote with
/// `JSON.stringify` (section 10.2), or a `TypeError`.
fn json_of(op: Op, payload: Payload<'_>) -> Result<&[u8], Reply> {
    match payload {
        Payload::Text(bytes) => Ok(bytes),
        _ => Err(Reply::Type(format!("operation {op:?} takes a JSON document as a string"))),
    }
}

/// The triplets an encoder wrote, as the JSON array of `TeletextTriplet`
/// it returns (section 5.3).
fn documents(elements: &[enhancement::Element]) -> String {
    let written: Vec<String> = elements.iter().filter_map(document).collect();
    format!("[{}]", written.join(","))
}

/// An id given as a payload string, as the JSON reader's value of it.
fn enhancement_id_value(id: &str) -> Value {
    Value::Text(id.to_owned())
}

/// `value` from `low` to `high` as a byte, or a `RangeError` naming
/// `bound`.
fn within(value: i32, low: i32, high: i32, bound: &str, what: &str) -> Result<u8, Reply> {
    u8::try_from(value).ok().filter(|_| (low..=high).contains(&value)).ok_or_else(|| Reply::Range(format!("{bound}: {what} is {low} to {high}, not {value}")))
}

/// A row of the plane, 1 to 23.
fn row_of(row: i32) -> Result<u8, Reply> {
    within(row, FIRST_ROW, LAST_ROW, "TELETEXT_ROWS", "a row")
}

/// A column, 0 to 39.
fn column_of(column: i32) -> Result<u8, Reply> {
    within(column, 0, LAST_COLUMN, "COLUMNS", "a column")
}

/// A colour that may be left out: [`NONE`], or 0 to `last`.
fn optional(value: i32, last: i32, bound: &str, what: &str) -> Result<Option<u8>, Reply> {
    if value == NONE { Ok(None) } else { within(value, 0, last, bound, what).map(Some) }
}

/// The two bits of the style member at `shift` of `flags`.
const fn member(flags: i32, shift: u32) -> i32 {
    (flags >> shift) & MEMBER_MASK
}

/// A style member that is given as on or off, or not given.
fn on_off(flags: i32, shift: u32, what: &str) -> Result<Option<bool>, Reply> {
    match member(flags, shift) {
        NOT_GIVEN => Ok(None),
        OFF => Ok(Some(false)),
        ON => Ok(Some(true)),
        _ => Err(Reply::Type(format!("{what} is true or false"))),
    }
}

/// A rectangle of cells inside the plane, or the `RangeError`.
fn rect_of(row: i32, column: i32, rows: i32, columns: i32) -> Result<Rect, Reply> {
    let (top, left) = (row_of(row)?, column_of(column)?);
    let rows = within(rows, 1, LAST_ROW.saturating_sub(row).saturating_add(1), "TELETEXT_ROWS", "the rows of a rectangle from this row")?;
    let columns = within(columns, 1, LAST_COLUMN.saturating_sub(column).saturating_add(1), "COLUMNS", "the columns of a rectangle from this column")?;
    Ok(Rect { row: top, column: left, rows, columns })
}

/// The style member `mosaic`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mosaic {
    /// `false`: alphanumerics.
    Off,
    /// `"contiguous"`.
    Contiguous,
    /// `"separated"`.
    Separated,
}

/// `page.put`'s `size` (section 5.1; Table 26), as operation 100's int:
/// 0 not given, then in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Size {
    /// Normal Size, 0/12.
    Normal = 1,
    /// Double Height, 0/13.
    DoubleHeight = 2,
    /// Double Width, 0/14.
    DoubleWidth = 3,
    /// Double Size, 0/15.
    DoubleHeightAndWidth = 4,
}

impl Size {
    /// The size operation 100 names by `value`, or none for 0.
    pub(crate) fn of(value: i32) -> Result<Option<Self>, Reply> {
        Ok(Some(match value {
            0 => return Ok(None),
            1 => Self::Normal,
            2 => Self::DoubleHeight,
            3 => Self::DoubleWidth,
            4 => Self::DoubleHeightAndWidth,
            _ => return Err(type_error("size is \"normal\", \"double-height\", \"double-width\" or \"double-size\"")),
        }))
    }

    /// Its spacing attribute (Table 26).
    const fn code(self) -> u8 {
        match self {
            Self::Normal => NORMAL_SIZE,
            Self::DoubleHeight => DOUBLE_HEIGHT,
            Self::DoubleWidth => DOUBLE_WIDTH,
            Self::DoubleHeightAndWidth => DOUBLE_SIZE,
        }
    }

    /// Whether it takes the row below (Annex C.3).
    const fn tall(self) -> bool {
        matches!(self, Self::DoubleHeight | Self::DoubleHeightAndWidth)
    }

    /// Whether it takes the next cell (Annex C.3).
    const fn wide(self) -> bool {
        matches!(self, Self::DoubleWidth | Self::DoubleHeightAndWidth)
    }
}

/// What `page.put`'s style asks for (section 5.1).
#[derive(Clone, Copy, Debug)]
struct Style {
    foreground: Option<u8>,
    background: Option<u8>,
    size: Option<Size>,
    flash: Option<bool>,
    conceal: Option<bool>,
    boxed: Option<bool>,
    mosaic: Option<Mosaic>,
    hold: Option<bool>,
}

impl Style {
    /// The spacing attributes the style needs, in the order they are
    /// placed before the text (EN 300 706 clause 12.2, Table 26). One
    /// attribute for each member given, whatever the row already holds,
    /// so that an author knows what a style costs:
    ///
    /// - `background`: Black Background for black; otherwise the colour as
    ///   an alphanumeric colour and New Background, which takes the
    ///   foreground in force as the background ("set-at"). The colour
    ///   code changed the foreground, so the foreground follows;
    /// - `box`: Start Box or End Box, twice, as clause 12.2 has both sent;
    /// - `size`: Normal Size ("set-at"), or Double Height, Double Width or
    ///   Double Size ("set-after");
    /// - `flash`: Flash ("set-after") or Steady ("set-at");
    /// - `mosaic`: Contiguous or Separated Mosaics ("set-at"), and the
    ///   ink as a mosaic colour; `false`, the ink as an alphanumeric
    ///   colour;
    /// - `holdMosaics`: Hold Mosaics ("set-at") or Release Mosaics
    ///   ("set-after");
    /// - `foreground`: the alphanumeric or mosaic colour ("set-after").
    ///   When `background` or `mosaic` needs it and no foreground is given
    ///   it is `in_force`, the foreground the row has where the attributes
    ///   begin;
    /// - `conceal`: Conceal ("set-at"), last, since a colour ends it.
    ///
    /// A "set-after" attribute acts from the next cell and every
    /// attribute lies before the text, so all are in force at the text's
    /// first character.
    fn attributes(&self, in_force: u8) -> Vec<u8> {
        let mut codes = Vec::new();
        let mut ink_needed = self.foreground.is_some();
        match self.background {
            Some(COLOUR_BLACK) => codes.push(BLACK_BACKGROUND),
            Some(colour) => {
                codes.extend([ALPHA_BLACK | colour, NEW_BACKGROUND]);
                ink_needed = true;
            }
            None => {}
        }
        match self.boxed {
            Some(true) => codes.extend([START_BOX, START_BOX]),
            Some(false) => codes.extend([END_BOX, END_BOX]),
            None => {}
        }
        if let Some(size) = self.size {
            codes.push(size.code());
        }
        match self.flash {
            Some(true) => codes.push(FLASH),
            Some(false) => codes.push(STEADY),
            None => {}
        }
        match self.mosaic {
            Some(Mosaic::Separated) => codes.push(SEPARATED_MOSAICS),
            Some(Mosaic::Contiguous) => codes.push(CONTIGUOUS_MOSAICS),
            Some(Mosaic::Off) | None => {}
        }
        ink_needed |= self.mosaic.is_some();
        match self.hold {
            Some(true) => codes.push(HOLD_MOSAICS),
            Some(false) => codes.push(RELEASE_MOSAICS),
            None => {}
        }
        if ink_needed {
            let base = if matches!(self.mosaic, Some(Mosaic::Contiguous | Mosaic::Separated)) { MOSAIC_BLACK } else { ALPHA_BLACK };
            codes.push(base | self.foreground.unwrap_or(in_force));
        }
        if self.conceal == Some(true) {
            codes.push(CONCEAL);
        }
        codes
    }
}

/// What one `put` writes (section 5.1): its row, the first column of its
/// attributes, and its cells, attributes included.
struct PutPlan {
    /// Its row.
    line: u8,
    /// The first cell it writes: its first attribute's, or its text's.
    first: u8,
    /// What it writes there, in order.
    cells: Vec<PlaneCell>,
}

/// Plans `page.put` on `plane` as it is, checking everything and changing
/// nothing: `ints` are operation 100's row, column, foreground,
/// background, size, flags and language. A cell program's RUNS plans each
/// run with it on the plane as the program's earlier sub-operations left
/// it (section 5.9).
fn put_plan(languages: &Languages, plane: &model::Plane, ints: [i32; 7], text: &str) -> Result<PutPlan, Reply> {
    let [row, column, foreground, background, size, flags, language] = ints;
    let (line, at) = (row_of(row)?, column_of(column)?);
    if !(0..PUT_FLAGS_END).contains(&flags) {
        return Err(type_error("the style holds a member this host does not know"));
    }
    let style = Style {
        foreground: optional(foreground, LAST_COLOUR8, "COLOURS", "a Level 1 colour")?,
        background: optional(background, LAST_COLOUR8, "COLOURS", "a Level 1 colour")?,
        size: Size::of(size)?,
        flash: on_off(flags, FLASH_SHIFT, "flash")?,
        conceal: on_off(flags, CONCEAL_SHIFT, "conceal")?,
        boxed: on_off(flags, BOX_SHIFT, "box")?,
        mosaic: match member(flags, MOSAIC_SHIFT) {
            NOT_GIVEN => None,
            OFF => Some(Mosaic::Off),
            ON => Some(Mosaic::Contiguous),
            _ => Some(Mosaic::Separated),
        },
        hold: on_off(flags, HOLD_SHIFT, "holdMosaics")?,
    };
    if style.size.is_some_and(Size::tall) && row > LAST_DOUBLE_HEIGHT_ROW {
        return Err(range(
            "DOUBLE_HEIGHT_LAST_ROW",
            &format!(
                "double height and double size take the row below, so they start on rows {FIRST_ROW} to {LAST_DOUBLE_HEIGHT_ROW}, not {row} (Table 26; the engine's decision E.15)"
            ),
        ));
    }
    let cells = plane.get(usize::from(line.saturating_sub(limits::FIRST_ROW_BYTE))).ok_or_else(|| type_error("no such row"))?;
    // The attributes' number does not depend on the row; the ink that
    // restores the foreground does.
    let needed = style.attributes(COLOUR_BLACK).len();
    let Some(start) = usize::from(at).checked_sub(needed) else {
        return Err(range(
            "TELETEXT_ATTRIBUTE_CELL",
            &format!("the style needs {needed} attribute cells before row {row}, column {column}, and the row has {column} cells there"),
        ));
    };
    let attributes = style.attributes(foreground_at(cells, start));
    // A cell an attribute goes in is free: it holds a space, or the very
    // attribute already, as it does when the same text is put again.
    for ((place, cell), attribute) in cells.iter().enumerate().skip(start).zip(&attributes) {
        if cell.code != SPACE && (cell.code != *attribute || cell.mark.is_some()) {
            return Err(range(
                "TELETEXT_ATTRIBUTE_CELL",
                &format!("row {row}, column {place} holds the code {}, and the style needs that cell for a spacing attribute", cell.code),
            ));
        }
    }
    let before = cells.get(..usize::from(at)).unwrap_or_default();
    let mut written = languages.plane(line, at, text, language, before)?;
    if style.size.is_some_and(Size::wide) {
        // Each character covers the next cell, whose own character is not
        // shown (Annex C.3), so a space follows each; one in column 39 is
        // drawn at normal width (rule 1), so the last space may fall off
        // the row.
        let room = COLUMNS.saturating_sub(usize::from(at));
        if written.len() > room.div_ceil(2) {
            return Err(range(
                "COLUMNS",
                &format!("double width takes two cells a character, so {} characters from column {column} pass the row's last column, 39", written.len()),
            ));
        }
        written = written.into_iter().flat_map(|cell| [cell, PlaneCell::code(SPACE)]).take(room).collect();
    }
    let first = u8::try_from(start).unwrap_or(at);
    let cells = attributes.iter().map(|code| PlaneCell::code(*code)).chain(written).collect();
    Ok(PutPlan { line, first, cells })
}

/// Whether `size`, operation 100's int, is one that takes the row below
/// (Annex C.3): what a RUNS checks against the rows the bitmap and the
/// surfaces own.
fn tall(size: i32) -> bool {
    matches!(Size::of(size), Ok(Some(size)) if size.tall())
}

/// `TT_QUERY`'s kinds (section 10.2): a thing's bounds, whether two
/// overlap, and what a thing hits.
const QUERY_BOUNDS: i32 = 0;
const QUERY_OVERLAPS: i32 = 1;
const QUERY_HITS: i32 = 2;
/// The things a page has at most: the record's sprites and the controls.
const MAX_SPRITES_AND_CONTROLS: usize = MAX_SPRITES + MAX_CONTROLS;
/// The looks a control takes by name (ANIM-6 operation 7; section 5.7),
/// by their numbers: none, hover and pressed.
const LOOKS: [&str; 2] = ["hover", "pressed"];

/// A script's control by id (section 5.7).
#[derive(Clone, Debug)]
struct ControlName {
    /// The context that declared it, which alone may change it and hears
    /// its events (section 3.1).
    owner: ContextId,
    id: Box<str>,
    /// Its classes, space-separated.
    class: String,
    /// Its first cell, row and column, which names it among the page's
    /// controls and gives its handle.
    cell: (u8, u8),
}

impl ControlName {
    fn matches(&self, target: &Matching<'_>) -> bool {
        match target {
            Matching::Id(id) => *self.id == **id,
            Matching::Class(class) => has_class(&self.class, class),
        }
    }
}

/// The members of each ANIMATE operation as strict JSON
/// (`NtAnimateOperation`, `TeletextMove`), after `operation` and `id`.
const OPERATION_MEMBERS: [(&str, &[&str]); 9] = [
    ("show", &[]),
    ("hide", &[]),
    ("look", &["look"]),
    ("move", &["row", "column"]),
    ("order", &["layer", "order"]),
    ("frame", &["frame"]),
    ("cycle", &["first", "last", "periodTicks", "once"]),
    ("stopCycle", &[]),
    ("reset", &[]),
];

/// The channel context's refusal of what is the page context's alone
/// (section 3.1).
const CHANNEL_REFUSED: &str = "only the page context draws on the page plane, the local enhancement data's program and the Colour Map: the channel context draws in the overlay alone, its sprites, its controls and the Local Objects its sprites show (section 3.1)";

/// How many of `controls` are `context`'s: those whose first cell is in
/// `channel_cells` are the channel context's, the rest the page context's.
fn owned_controls(controls: &[Control], channel_cells: &[(u8, u8)], context: ContextId) -> usize {
    controls.iter().filter(|control| channel_cells.contains(&(control.row, control.column)) == (context == ContextId::Channel)).count()
}

/// The channel context's share of the page's places is full.
fn channel_things_full() -> Reply {
    range("CHANNEL_SHARE_SPRITES", &format!("the channel context has at most {CHANNEL_SHARE_SPRITES} of a page's {MAX_SPRITES} sprites and controls"))
}

/// The `RangeError` of a page context whose sprites and controls hold
/// its whole share of `MAX_SPRITES` (section 5.7: the record's places are
/// shared with controls).
fn things_full() -> Reply {
    range(
        "MAX_SPRITES",
        &format!("a page has at most {MAX_SPRITES} sprites and controls, of which {CHANNEL_SHARE_SPRITES} are kept for the channel context's sprites"),
    )
}

/// One ANIMATE operation as strict JSON: the thing's id and the
/// operation. Its values are held to their ranges where the thing's
/// own are known.
fn read_operation(document: &Value, path: &Path) -> Result<(String, ThingOperation), Reply> {
    let mut fields = Fields::of(document, path)?;
    let (value, at) = fields.required("operation")?;
    let names = OPERATION_MEMBERS.map(|(name, _)| name);
    let name = json::one_of(value, &at, &names)?;
    let (value, at) = fields.required("id")?;
    let id = enhancement::id(value, &at)?.to_owned();
    let mut number = |member: &str| -> Result<i64, Reply> {
        let (value, at) = fields.required(member)?;
        json::integer(value, &at, i64::from(i32::MIN), i64::from(i32::MAX), "the operation's field")
    };
    let operation = match name {
        "show" => ThingOperation::Show,
        "hide" => ThingOperation::Hide,
        "move" => ThingOperation::Move { row: number("row")?, column: number("column")? },
        "order" => ThingOperation::Order { layer: number("layer")?, order: number("order")? },
        "frame" => ThingOperation::Frame(number("frame")?),
        "cycle" => {
            let (first, last, period) = (number("first")?, number("last")?, number("periodTicks")?);
            let once = fields.optional("once").map(|(value, at)| json::boolean(value, &at)).transpose()?.unwrap_or(false);
            ThingOperation::Cycle { first, last, period, once }
        }
        "stopCycle" => ThingOperation::StopCycle,
        "look" => {
            let (value, at) = fields.required("look")?;
            let look = match value {
                Value::Null => 0,
                _ => json::one_of(value, &at, &LOOKS).map(|look| if look == LOOKS[0] { 1 } else { 2 })?,
            };
            ThingOperation::Look(look)
        }
        _ => ThingOperation::Reset,
    };
    let own = OPERATION_MEMBERS.iter().find(|(held, _)| *held == name).map_or(&[][..], |(_, members)| members);
    let known: Vec<&str> = ["operation", "id"].into_iter().chain(own.iter().copied()).collect();
    fields.finish(&known)?;
    Ok((id, operation))
}

/// What the host holds for the teletext page a script draws on.
pub struct Teletext {
    /// The page as the script drew it.
    model: Box<Model>,
    /// The triplets its local enhancement data takes.
    used: usize,
    /// Each plane row's own triplets, from which `used` is counted
    /// (G0 of DEC-7699 item 10).
    laid: count::Laid,
    colours: ColourMap,
    languages: Languages,
    /// The receiver's presentation level: 10, 15, 25 or 35.
    level: u8,
    /// What the decoder was last told: the rows' codes, the enhancement
    /// data, the settings, and the look forced on each control and
    /// whether it is hidden, by the number the engine gives it.
    rows_told: Box<[[u8; COLUMNS]; PLANE_ROWS]>,
    stream_told: Vec<Triplet>,
    settings_told: TeletextSettings,
    looks_told: [(u8, bool); MAX_CONTROLS],
    /// Labels not yet told, one at most for a control or a sprite.
    labels: Vec<Label>,
    /// The page's sprites (section 5.7).
    sprites: Sprites,
    /// The script's controls by id: each its id, its classes and its
    /// first cell, which names it in the page's controls.
    names: Vec<ControlName>,
    /// What the calls since the host last asked wrote of each sprite, by
    /// its number, for one writer a property (section 3.9).
    written: Vec<(u16, u8)>,
    /// The handles of the things removed since the host last asked, whose
    /// listeners go with them.
    removed: Vec<i32>,
    /// The control numbers the receiver holds an animation state for: it
    /// keeps one from a number's first look on (ANIM-6), and the page's
    /// sprites share its few.
    control_states: [bool; MAX_CONTROLS],
    /// The page and sub-code the state is of.
    shown: (u16, u16),
    /// Whether the page context is open on it, and whether the channel
    /// context has been shown it: each may draw only then.
    page_open: bool,
    channel_shown: bool,
    /// The presentation tick of the step.
    tick: u64,
    /// The controls that are parts of components (work package U1).
    ui_parts: Vec<ui::Part>,
    /// The cells each component wrote and the overlay it set, by its
    /// handle: what erasing it clears.
    ui_drawn: Vec<(i32, Rect)>,
    /// The sixel bitmap's two buffers (section 5.7).
    bitmap: Box<bitmap::Bitmap>,
    /// The page's mosaic surfaces (section 5.10; DEC-7699 item 10's G2).
    surfaces: surface::Surfaces,
}

impl Teletext {
    /// A blank page for the context `open` opens: the decoder shows the
    /// script a blank plane, no enhancement and the default settings.
    fn new(open: &ContextOpen) -> Box<Self> {
        let mut page = Self::blank((open.page, open.subcode), &open.language, open.level);
        page.page_open = true;
        page
    }

    /// A blank page for the page and sub-code `shown`, in `language`, on
    /// a receiver of `level`.
    fn blank(shown: (u16, u16), language: &str, level: Level) -> Box<Self> {
        Box::new(Self {
            model: Model::new(),
            used: 0,
            laid: count::Laid::default(),
            colours: ColourMap::default(),
            languages: Languages::new(language),
            level: level.code(),
            rows_told: Box::new([[SPACE; COLUMNS]; PLANE_ROWS]),
            stream_told: Vec::new(),
            settings_told: TeletextSettings::default(),
            looks_told: [(0, false); MAX_CONTROLS],
            labels: Vec::new(),
            sprites: Sprites::default(),
            names: Vec::new(),
            written: Vec::new(),
            removed: Vec::new(),
            control_states: [false; MAX_CONTROLS],
            shown,
            page_open: false,
            channel_shown: false,
            tick: 0,
            ui_parts: Vec::new(),
            ui_drawn: Vec::new(),
            bitmap: bitmap::Bitmap::new(),
            surfaces: surface::Surfaces::default(),
        })
    }

    /// The bytes held: fixed, but for the labels waiting, which are at
    /// most one of [`MAX_LABEL_BYTES`] for each control.
    fn state_bytes(&self) -> usize {
        let fixed = size_of::<Self>()
            .saturating_add(size_of::<Model>())
            .saturating_add(MAX_CONTROLS.saturating_mul(size_of::<Control>()))
            .saturating_add(size_of::<[[u8; COLUMNS]; PLANE_ROWS]>())
            .saturating_add(LOCAL_TRIPLETS.saturating_mul(size_of::<Triplet>()).saturating_mul(2))
            .saturating_add(self.languages.state_bytes())
            .saturating_add(Sprites::state_bytes())
            .saturating_add(MAX_CONTROLS.saturating_mul(size_of::<ControlName>().saturating_add(limits::MAX_ID_BYTES.saturating_mul(2))))
            .saturating_add(MAX_SPRITES_AND_CONTROLS.saturating_mul(size_of::<(u16, u8)>().saturating_add(size_of::<i32>())))
            .saturating_add(size_of::<bitmap::Bitmap>())
            .saturating_add(surface::Surfaces::state_bytes())
            .saturating_add(self.laid.state_bytes());
        fixed.saturating_add(self.batch_bytes())
    }

    /// The bytes of the labels waiting to leave, and of the sprites'
    /// sections.
    fn batch_bytes(&self) -> usize {
        self.labels.iter().fold(self.sprites.batch_bytes(), |sum, label| sum.saturating_add(size_of::<Label>()).saturating_add(label.label.len()))
    }

    /// The animation states the receiver holds, or will after this step,
    /// for the page's controls: one for each control number that has
    /// ever been told a look or now has one (ANIM-6).
    fn control_states(&self) -> usize {
        let mut held = self.control_states;
        for (slot, control) in held.iter_mut().zip(self.model.controls_in_order()) {
            *slot |= control.look != 0 || control.hidden;
        }
        held.iter().filter(|held| **held).count()
    }

    /// The `RangeError` of a change that would take `used` triplets.
    fn over_budget(&self, used: usize) -> Reply {
        range(
            "LOCAL_TRIPLETS",
            &format!(
                "the page's local enhancement data and Local Objects would take {used} triplets, past the {LOCAL_TRIPLETS} of 16 packets X/26 of 13 triplets (EN 300 706 clauses 9.4 and 10.3.1); they hold {} now",
                self.used
            ),
        )
    }

    /// Makes a change to a copy of the page and keeps the copy only when
    /// its local enhancement data and Local Objects fit the page's
    /// triplets (sections 5.2 and 5.3): otherwise `RangeError
    /// LOCAL_TRIPLETS` and nothing has changed. Only the rows the change
    /// touched are laid out again, and the page is counted from the rows
    /// kept (G0 of DEC-7699 item 10; [`count`]). A change of the plane
    /// alone takes [`Self::change_plane`], which makes no copy of the page.
    fn change<T>(&mut self, edit: impl FnOnce(&mut Model) -> Result<T, Reply>) -> Result<T, Reply> {
        let mut next = self.model.clone();
        let value = edit(&mut next)?;
        let fresh = count::Laid::relay(&self.model, &next, self.languages.page_value());
        let used = self.laid.count_with(&fresh, &next.enhancement);
        if used > LOCAL_TRIPLETS {
            return Err(self.over_budget(used));
        }
        self.model = next;
        self.laid.install(fresh);
        self.used = used;
        Ok(value)
    }

    /// A change of the page plane's cells alone, made in place: a copy of
    /// the plane is kept, the rows whose cells changed are laid out again
    /// and the page counted, and the plane is restored when `edit` fails
    /// or the page would pass `LOCAL_TRIPLETS` (G0 of DEC-7699 item 10).
    /// `edit` is given the plane and nothing else to change, so nothing
    /// else can change, and the page's languages to encode text with.
    fn change_plane<T>(&mut self, edit: impl FnOnce(&mut model::Plane, &Languages) -> Result<T, Reply>) -> Result<T, Reply> {
        let before = self.model.plane;
        let value = match edit(&mut self.model.plane, &self.languages) {
            Ok(value) => value,
            Err(error) => {
                self.model.plane = before;
                return Err(error);
            }
        };
        let fresh = count::Laid::relay_plane(&before, &self.model, self.languages.page_value());
        let used = self.laid.count_with(&fresh, &self.model.enhancement);
        if used > LOCAL_TRIPLETS {
            self.model.plane = before;
            return Err(self.over_budget(used));
        }
        self.laid.install(fresh);
        self.used = used;
        Ok(value)
    }

    /// Every row laid out again and the page counted, after a change made
    /// outside [`Self::change`] (a scope's controls removed) or a change of
    /// the page's language.
    fn resync(&mut self) {
        self.laid.rebuild(&self.model, self.languages.page_value());
        self.used = self.laid.count_with(&count::Fresh::new(), &self.model.enhancement);
    }

    /// `page.put` (section 5.1).
    fn put(&mut self, op: Op, ints: &[i32], payload: Payload<'_>) -> Result<Reply, Reply> {
        let ints = exactly::<7>(op, ints)?;
        let text = text_of(op, payload)?;
        let planned = put_plan(&self.languages, &self.model.plane, ints, text)?;
        let count = planned.cells.len();
        // A double-height text hides the row below (Annex C.3), which may
        // not be a surface's either (section 5.10).
        let [.., size, _, _] = ints;
        let rows = if tall(size) { 2 } else { 1 };
        if let Some(why) = u8::try_from(count)
            .ok()
            .filter(|count| *count > 0)
            .and_then(|columns| self.surfaces.refuses_rect(Rect { row: planned.line, column: planned.first, rows, columns }))
        {
            return Err(Reply::Type(why));
        }
        self.change_plane(|plane, _| {
            model::write(plane, planned.line, planned.first, planned.cells.into_iter());
            Ok(())
        })?;
        Ok(Reply::Int(i32::try_from(count).unwrap_or(i32::MAX)))
    }

    /// `page.codes`, `page.blit`, `page.at`, `page.clear`, `page.scroll`
    /// and `page.settings` (section 5.1).
    fn plane(&mut self, op: Op, ints: &[i32], payload: Payload<'_>) -> Result<Reply, Reply> {
        let seven_bits = |codes: &[u8]| match codes.iter().find(|code| **code > MAX_ROW_CODE) {
            Some(code) => Err(range("MAX_ROW_CODE", &format!("a code is seven bits, 0 to {MAX_ROW_CODE}, not {code}"))),
            None => Ok(()),
        };
        match op {
            Op::TT_CODES => {
                let [row, column] = exactly(op, ints)?;
                let codes = bytes_of(op, payload)?;
                let (line, at) = (row_of(row)?, column_of(column)?);
                if codes.len() > COLUMNS.saturating_sub(usize::from(at)) {
                    return Err(range("COLUMNS", &format!("{} codes from column {column} would pass the row's last column, 39", codes.len())));
                }
                seven_bits(codes)?;
                if let Some(why) = u8::try_from(codes.len())
                    .ok()
                    .filter(|count| *count > 0)
                    .and_then(|columns| self.surfaces.refuses_rect(Rect { row: line, column: at, rows: 1, columns }))
                {
                    return Err(Reply::Type(why));
                }
                self.change_plane(|plane, _| {
                    model::write(plane, line, at, codes.iter().map(|code| PlaneCell::code(*code)));
                    Ok(())
                })?;
            }
            Op::TT_BLIT => {
                let [] = exactly(op, ints)?;
                let codes = bytes_of(op, payload)?;
                if codes.len() != BLIT_CODES {
                    return Err(range("BLIT_CODES", &format!("the plane is exactly {BLIT_CODES} codes, {PLANE_ROWS} rows of {COLUMNS}, not {}", codes.len())));
                }
                seven_bits(codes)?;
                self.change_plane(|plane, _| {
                    model::blit(plane, codes);
                    Ok(())
                })?;
            }
            Op::TT_AT => {
                let [row, column] = exactly(op, ints)?;
                no_payload(op, payload)?;
                let (line, at) = (row_of(row)?, column_of(column)?);
                let code = self.model.row(line).and_then(|cells| cells.get(usize::from(at))).map_or(SPACE, |cell| cell.code);
                return Ok(Reply::Int(i32::from(code)));
            }
            Op::TT_CLEAR | Op::TT_SCROLL => {
                let (first, last, rows) = if op == Op::TT_CLEAR {
                    let [first, last] = exactly(op, ints)?;
                    (first, last, 0)
                } else {
                    let [first, last, rows] = exactly(op, ints)?;
                    (first, last, rows)
                };
                no_payload(op, payload)?;
                let (top, bottom) = (row_of(first)?, row_of(last)?);
                if top > bottom {
                    return Err(range("TELETEXT_ROWS", &format!("the first row, {first}, is after the last, {last}")));
                }
                self.change_plane(|plane, _| {
                    if op == Op::TT_CLEAR {
                        model::clear_rows(plane, top, bottom);
                    } else {
                        model::scroll(plane, top, bottom, rows);
                    }
                    Ok(())
                })?;
            }
            _ => {
                let [] = exactly(op, ints)?;
                let call = "nt.teletext.page.settings";
                let document = json::parse(call, json_of(op, payload)?)?;
                let settings = encoders::settings(&document, &Path::root(call), self.model.settings)?;
                if settings.substitution
                    && let Some(why) = self.bitmap.refuses_substitution()
                {
                    return Err(Reply::Type(why));
                }
                self.change(|model| {
                    model.settings = settings;
                    Ok(())
                })?;
            }
        }
        Ok(Reply::Undefined)
    }

    /// The local enhancement data and Local Objects: operations 150 to
    /// 156 (sections 5.2 to 5.4).
    fn enhancement(&mut self, context: ContextId, op: Op, ints: &[i32], payload: Payload<'_>) -> Result<Reply, Reply> {
        match op {
            Op::TT_ENHANCEMENT_PROGRAM => {
                let [] = exactly(op, ints)?;
                let call = "nt.teletext.enhancement.program";
                let document = json::parse(call, json_of(op, payload)?)?;
                // The program and the Termination Marker after it fit in
                // the page's triplets, the schema's `maxItems` (clause
                // 12.3.1).
                let elements = read_list(&document, &Path::root(call), Place::Local, LOCAL.saturating_sub(1), "LOCAL_TRIPLETS")?;
                let count = elements.len();
                self.change(|model| {
                    model.enhancement.program.extend(elements);
                    model.enhancement.check_references(call)
                })?;
                Ok(Reply::Int(i32::try_from(count).unwrap_or(i32::MAX)))
            }
            Op::TT_ENHANCEMENT_PUT => {
                let [row, column] = exactly(op, ints)?;
                let (line, at) = (row_of(row)?, column_of(column)?);
                let call = "nt.teletext.enhancement.put";
                let document = json::parse(call, json_of(op, payload)?)?;
                let put = encoders::put(&self.model, &self.languages, line, at, &document, &Path::root(call))?;
                if let Some(why) = put
                    .fallback
                    .as_ref()
                    .and_then(|fallback| u8::try_from(fallback.len()).ok())
                    .filter(|count| *count > 0)
                    .and_then(|columns| self.surfaces.refuses_rect(Rect { row: line, column: at, rows: 1, columns }))
                {
                    return Err(Reply::Type(why));
                }
                let reply = documents(&put.elements);
                self.change(|model| {
                    if let Some(fallback) = put.fallback {
                        model.write(line, at, fallback.into_iter());
                    }
                    model.enhancement.program.extend(put.elements);
                    Ok(())
                })?;
                Ok(Reply::Text(reply))
            }
            Op::TT_ENHANCEMENT_FILL => {
                let [row, column, rows, columns] = exactly(op, ints)?;
                let rect = rect_of(row, column, rows, columns)?;
                let call = "nt.teletext.enhancement.fill";
                let document = json::parse(call, json_of(op, payload)?)?;
                let elements = encoders::fill(&self.model, rect.row, rect.column, rect.rows, rect.columns, &document, &Path::root(call))?;
                let reply = documents(&elements);
                self.change(|model| {
                    model.enhancement.program.extend(elements);
                    Ok(())
                })?;
                Ok(Reply::Text(reply))
            }
            Op::TT_ENHANCEMENT_CLEAR => {
                let [] = exactly(op, ints)?;
                no_payload(op, payload)?;
                self.change(|model| {
                    model.enhancement.program.clear();
                    Ok(())
                })?;
                Ok(Reply::Undefined)
            }
            Op::TT_ENHANCEMENT_COST => {
                let [] = exactly(op, ints)?;
                no_payload(op, payload)?;
                Ok(Reply::Text(self.model.layout(self.languages.page_value()).cost_json()))
            }
            Op::TT_OBJECT_DEFINE => {
                let [] = exactly(op, ints)?;
                let call = "nt.teletext.defineObject";
                let document = json::parse(call, json_of(op, payload)?)?;
                let path = Path::root(call);
                let mut fields = Fields::of(&document, &path)?;
                let (value, at) = fields.required("id")?;
                let id = enhancement::id(value, &at)?.to_owned();
                let (value, at) = fields.required("definition")?;
                let object = read_object(value, &at)?;
                fields.finish(&["id", "definition"])?;
                let spent = object.elements.len().saturating_add(1);
                // Defined again with the same triplets, it sends nothing
                // (section 5.4): the page is unchanged.
                if self.model.enhancement.object(context, &id) != Some(&object) {
                    self.change(|model| {
                        model.enhancement.define(context, &id, object);
                        model.enhancement.check_object(call, context, &id)
                    })?;
                }
                Ok(Reply::Int(i32::try_from(spent).unwrap_or(i32::MAX)))
            }
            _ => {
                let [] = exactly(op, ints)?;
                let call = "nt.teletext.removeObject";
                let id = text_of(op, payload)?;
                enhancement::id(&enhancement_id_value(id), &Path::root(call))?;
                // An invocation of it stays until the program or sprite
                // that holds it changes, which is then refused (DEC-7834
                // item 56).
                self.change(|model| {
                    model.enhancement.remove(context, id);
                    Ok(())
                })?;
                Ok(Reply::Undefined)
            }
        }
    }

    /// The place among the controls of the one `handle` names, or the
    /// `TypeError` of a stale or forged handle (section 10.1 rule 4).
    fn control_of(&self, handle: i32) -> Result<usize, Reply> {
        control_cell(handle).and_then(|(row, column)| self.model.control_at(row, column)).ok_or_else(|| type_error("no such thing"))
    }

    /// The place among the controls of `context`'s control `id`.
    fn control_named(&self, context: ContextId, id: &str) -> Option<usize> {
        let name = self.names.iter().find(|name| name.owner == context && *name.id == *id)?;
        self.model.control_at(name.cell.0, name.cell.1)
    }

    /// The context whose control has its first cell at `cell`: the
    /// channel context's when it declared one there, otherwise the page
    /// context's, whose components' controls have no name.
    fn control_owner(&self, cell: (u8, u8)) -> ContextId {
        self.names.iter().find(|name| name.cell == cell).map_or(ContextId::Page, |name| name.owner)
    }

    /// How many of the page's controls are `context`'s.
    fn controls_of(&self, context: ContextId) -> usize {
        owned_controls(&self.model.controls, &self.channel_cells(), context)
    }

    /// The first cells of the channel context's controls.
    fn channel_cells(&self) -> Vec<(u8, u8)> {
        self.names.iter().filter(|name| name.owner == ContextId::Channel).map(|name| name.cell).collect()
    }

    /// `control(id, row, column, columns, options)` (section 5.7;
    /// operation `TT_CONTROL`): a new control, one that replaces the
    /// control of the same id, or with `joined` one more row of the
    /// control of the id that ends on the row above. Its handle.
    fn control(&mut self, context: ContextId, op: Op, ints: &[i32], payload: Payload<'_>, scope: i32) -> Result<Reply, Reply> {
        let [row, column, columns, joined] = exactly(op, ints)?;
        let call = "nt.teletext.control";
        let document = json::parse(call, json_of(op, payload)?)?;
        let path = Path::root(call);
        let mut fields = Fields::of(&document, &path)?;
        let (value, at) = fields.required("id")?;
        let id = enhancement::id(value, &at)?.to_owned();
        let label = fields.optional("label").map(|(value, at)| label_of(value, &at)).transpose()?;
        let class = fields.optional("class").map(|(value, at)| class_of(value, &at)).transpose()?;
        fields.finish(&["id", "label", "class"])?;
        if self.sprites.has(context, &id) {
            return Err(at.type_error("a sprite has the id: a sprite and a control are named apart (section 3.9)"));
        }
        let (line, start) = (row_of(row)?, column_of(column)?);
        let width = within(columns, 1, LAST_COLUMN.saturating_sub(column).saturating_add(1), "COLUMNS", "the columns of a control from this column")?;
        if !(0..=1).contains(&joined) {
            return Err(type_error("joined is true or false"));
        }
        let held = self.control_named(context, &id);
        let room = self.control_room(context);
        let channel_cells = self.channel_cells();
        let above = if joined == 1 {
            let above = self
                .model
                .control_above(line, start, width)
                .ok_or_else(|| type_error("a joined control continues one that ends on the row above at the same column and width"))?;
            if held != Some(above) {
                return Err(at.type_error("a joined control continues the control of the same id"));
            }
            Some(above)
        } else {
            None
        };
        let first = self.change(|model| {
            if let Some(place) = above {
                if model.control_over(line, start, start.saturating_add(width)) {
                    return Err(type_error("a control already holds one of those cells"));
                }
                let control = model.controls.get_mut(place).ok_or_else(|| type_error("no such thing"))?;
                control.height = control.height.saturating_add(1);
                return Ok((control.row, control.column));
            }
            // An id given again redefines its control (section 3.9).
            if let Some(place) = held {
                model.controls.remove(place);
            }
            if model.control_over(line, start, start.saturating_add(width)) {
                return Err(type_error("a control already holds one of those cells"));
            }
            if owned_controls(&model.controls, &channel_cells, context) >= room {
                return Err(if context == ContextId::Page { things_full() } else { channel_things_full() });
            }
            model.controls.push(Control { row: line, column: start, width, height: 1, look: 0, hidden: false, scope });
            Ok((line, start))
        })?;
        let handle = control_handle(first.0, first.1).ok_or_else(|| type_error("no such thing"))?;
        if above.is_none() {
            if let Some(name) = self.names.iter().find(|name| name.owner == context && *name.id == *id)
                && name.cell != first
                && let Some(old) = control_handle(name.cell.0, name.cell.1)
            {
                self.labels.retain(|staged| staged.handle != old);
                self.removed.push(old);
            }
            self.names.retain(|name| !(name.owner == context && *name.id == *id));
            self.names.push(ControlName { owner: context, id: Box::from(id.as_str()), class: class.unwrap_or_default(), cell: first });
        } else if let (Some(class), Some(name)) = (class, self.names.iter_mut().find(|name| name.owner == context && *name.id == *id)) {
            name.class = class;
        }
        if let Some(label) = label {
            self.stage_label(handle, label);
        }
        Ok(Reply::Int(handle))
    }

    /// Drops the channel context's controls and Local Objects, which go
    /// with the page it was shown (section 3.1), and gives the handles of
    /// the controls. Removing what is held only shrinks the packets X/26,
    /// so it is never refused.
    fn drop_channel_drawing(&mut self) -> Vec<i32> {
        let going = self.channel_cells();
        self.names.retain(|name| name.owner != ContextId::Channel);
        let dropped = self.model.enhancement.remove_owner(ContextId::Channel);
        if going.is_empty() && !dropped {
            return Vec::new();
        }
        self.model.controls.retain(|control| !going.contains(&(control.row, control.column)));
        self.resync();
        going.iter().filter_map(|(row, column)| control_handle(*row, *column)).collect()
    }

    /// How many controls `context` may hold with its sprites: its share
    /// of `MAX_SPRITES`, which its sprites and controls share (section
    /// 5.7), the page context's `PAGE_SHARE_SPRITES` and the channel
    /// context's `CHANNEL_SHARE_SPRITES`.
    pub(super) fn control_room(&self, context: ContextId) -> usize {
        let share = if context == ContextId::Page { PAGE_SHARE_SPRITES } else { CHANNEL_SHARE_SPRITES };
        share.saturating_sub(self.sprites.count(context))
    }

    /// Stages a label for the thing `handle` names, in place of one
    /// waiting.
    fn stage_label(&mut self, handle: i32, label: String) {
        self.labels.retain(|staged| staged.handle != handle);
        self.labels.push(Label { handle, label });
    }

    /// The type of `context`'s Local Object `id`, when it defines one.
    fn local_kind(model: &Model, context: ContextId, id: &str) -> Option<neoteletext_core::packet::ObjectKind> {
        model.enhancement.object(context, id).map(|object| object.kind)
    }

    /// `sprite(id, sprite)` (section 5.7; operation `TT_SPRITE`): its
    /// handle, for the prelude's events.
    fn sprite(&mut self, context: ContextId, op: Op, ints: &[i32], payload: Payload<'_>, scope: i32) -> Result<Reply, Reply> {
        let [] = exactly(op, ints)?;
        let call = "nt.teletext.sprite";
        let document = json::parse(call, json_of(op, payload)?)?;
        let path = Path::root(call);
        let mut fields = Fields::of(&document, &path)?;
        let (value, at) = fields.required("id")?;
        let id = enhancement::id(value, &at)?.to_owned();
        let (sprite, sprite_at) = fields.required("sprite")?;
        fields.finish(&["id", "sprite"])?;
        if self.names.iter().any(|name| name.owner == context && *name.id == *id) {
            return Err(at.type_error("a control has the id: a sprite and a control are named apart (section 3.9)"));
        }
        if !self.sprites.has(context, &id) {
            self.sprites.room(context, self.controls_of(context))?;
        }
        let model = &self.model;
        let made = self.sprites.define(context, scope, &id, sprite, &sprite_at, &|local| Self::local_kind(model, context, local))?;
        if let Ok(number) = u16::try_from(made.handle)
            && made.replaced
        {
            // A sprite replaced is written whole: its animations end.
            self.written.push((number, WRITTEN_ALL));
        }
        match made.label {
            Some(label) => self.stage_label(made.handle, label),
            None if made.replaced => self.stage_label(made.handle, String::new()),
            None => {}
        }
        Ok(Reply::Int(made.handle))
    }

    /// `set(target, changes)` (section 5.7; operation `TT_SET`): how many
    /// sprites changed.
    fn set(&mut self, context: ContextId, op: Op, ints: &[i32], payload: Payload<'_>) -> Result<Reply, Reply> {
        let [] = exactly(op, ints)?;
        let call = "nt.teletext.set";
        let document = json::parse(call, json_of(op, payload)?)?;
        let path = Path::root(call);
        let mut fields = Fields::of(&document, &path)?;
        let (value, at) = fields.required("target")?;
        let target = Matching::of(json::text(value, &at)?, &at)?;
        let (changes, changes_at) = fields.required("changes")?;
        fields.finish(&["target", "changes"])?;
        let model = &self.model;
        let done = self.sprites.set(context, target, changes, &changes_at, &|local| Self::local_kind(model, context, local))?;
        let count = done.len();
        for (number, written, label) in done {
            self.written.push((number, written));
            if let Some(label) = label {
                self.stage_label(i32::from(number), label);
            }
        }
        Ok(Reply::Int(i32::try_from(count).unwrap_or(i32::MAX)))
    }

    /// `remove(target)` (section 5.7; operation `TT_REMOVE`): how many
    /// sprites and controls went.
    fn remove(&mut self, context: ContextId, op: Op, ints: &[i32], payload: Payload<'_>) -> Result<Reply, Reply> {
        let [] = exactly(op, ints)?;
        let text = text_of(op, payload)?;
        let target = Matching::of(text, &Path::root("nt.teletext.remove"))?;
        let mut handles = self.sprites.remove(context, target);
        let going: Vec<(u8, u8)> = self.names.iter().filter(|name| name.owner == context && name.matches(&target)).map(|name| name.cell).collect();
        if !going.is_empty() {
            self.change(|model| {
                model.controls.retain(|control| !going.contains(&(control.row, control.column)));
                Ok(())
            })?;
            self.names.retain(|name| !going.contains(&name.cell));
            handles.extend(going.iter().filter_map(|(row, column)| control_handle(*row, *column)));
        }
        self.labels.retain(|staged| !handles.contains(&staged.handle));
        let count = handles.len();
        self.removed.extend(handles);
        Ok(Reply::Int(i32::try_from(count).unwrap_or(i32::MAX)))
    }

    /// One ANIMATE operation (section 5.7; operation `TT_ANIMATE`): a
    /// sprite takes every one but `look`; a control `show`, `hide`,
    /// `look` and `reset`.
    fn animate(&mut self, context: ContextId, op: Op, ints: &[i32], payload: Payload<'_>) -> Result<Reply, Reply> {
        let [] = exactly(op, ints)?;
        let call = "nt.teletext.animation";
        let document = json::parse(call, json_of(op, payload)?)?;
        let (id, operation) = read_operation(&document, &Path::root(call))?;
        if self.sprites.has(context, &id) {
            let states = self.control_states();
            let written = self.sprites.operate(context, &id, operation, states, self.tick)?;
            self.written.push(written);
            return Ok(Reply::Undefined);
        }
        let place = self.control_named(context, &id).ok_or_else(|| type_error("no sprite or control has the id"))?;
        let before = self.model.controls.get(place).map(|control| (control.look, control.hidden)).unwrap_or_default();
        let after = match operation {
            ThingOperation::Show => (before.0, false),
            ThingOperation::Hide => (before.0, true),
            ThingOperation::Look(look) => (look, before.1),
            ThingOperation::Reset => (0, false),
            _ => return Err(type_error("a control takes the animation operations show, hide, look and reset (section 5.7)")),
        };
        if let Some(control) = self.model.controls.get_mut(place) {
            (control.look, control.hidden) = after;
        }
        // The control's animation state is one of the few the page's
        // sprites and controls share (ANIM-6).
        if self.control_states().saturating_add(self.sprites.lasting_states()) > MAX_ANIMATED_OBJECTS {
            if let Some(control) = self.model.controls.get_mut(place) {
                (control.look, control.hidden) = before;
            }
            return Err(range(
                "MAX_ANIMATED_OBJECTS",
                &format!("a page's sprites and controls hold at most {MAX_ANIMATED_OBJECTS} animation states, and a control's look or hiding is one"),
            ));
        }
        Ok(Reply::Undefined)
    }

    /// The cells of `context`'s sprite or control `id`, or none while it
    /// is hidden; a `TypeError` for no such thing.
    fn cells_of(&self, context: ContextId, id: &str, path: &Path) -> Result<Option<[i32; 4]>, Reply> {
        if let Some(cells) = self.sprites.cells(context, id) {
            return Ok(cells);
        }
        self.control_named(context, id)
            .and_then(|place| self.model.controls.get(place))
            .map(Control::cells)
            .ok_or_else(|| path.type_error(&format!("no sprite or control has the id {}", json::quote(id))))
    }

    /// `bounds`, `overlaps` and `hits` (section 5.7; operation
    /// `TT_QUERY`), in cells at this tick, as the host-run animations
    /// have placed the sprites.
    fn query(&self, context: ContextId, op: Op, ints: &[i32], payload: Payload<'_>) -> Result<Reply, Reply> {
        let [kind] = exactly(op, ints)?;
        let call = match kind {
            QUERY_BOUNDS => "nt.teletext.bounds",
            QUERY_OVERLAPS => "nt.teletext.overlaps",
            QUERY_HITS => "nt.teletext.hits",
            _ => return Err(type_error("a query is bounds (0), overlaps (1) or hits (2)")),
        };
        let document = json::parse(call, json_of(op, payload)?)?;
        let path = Path::root(call);
        let mut fields = Fields::of(&document, &path)?;
        let (value, at) = fields.required("id")?;
        let id = json::text(value, &at)?;
        let cells = self.cells_of(context, id, &at)?;
        let answer = match kind {
            QUERY_BOUNDS => {
                fields.finish(&["id"])?;
                cells.map_or_else(|| "null".to_owned(), |[x, y, width, height]| format!("{{\"x\":{x},\"y\":{y},\"width\":{width},\"height\":{height}}}"))
            }
            QUERY_OVERLAPS => {
                let (value, other_at) = fields.required("other")?;
                let other = self.cells_of(context, json::text(value, &other_at)?, &other_at)?;
                fields.finish(&["id", "other"])?;
                let meet = cells.zip(other).is_some_and(|(a, b)| overlap(a, b));
                meet.to_string()
            }
            _ => {
                let (value, target_at) = fields.required("target")?;
                let target = Matching::of(json::text(value, &target_at)?, &target_at)?;
                fields.finish(&["id", "target"])?;
                let mut ids: Vec<&str> = Vec::new();
                if let Some(cells) = cells {
                    // Sprites lie over the page and its controls (clause
                    // 13.2; section 5.7), topmost first among them.
                    let mut sprites = self.sprites.meeting(context, target, cells, self.tick);
                    sprites.sort_unstable_by_key(|(rank, _)| *rank);
                    ids.extend(sprites.into_iter().map(|(_, found)| found));
                    for name in self.names.iter().filter(|name| name.owner == context && name.matches(&target)) {
                        let place = self.model.control_at(name.cell.0, name.cell.1);
                        if place.and_then(|place| self.model.controls.get(place)).and_then(Control::cells).is_some_and(|other| overlap(cells, other)) {
                            ids.push(&name.id);
                        }
                    }
                }
                ids.retain(|found| *found != id);
                ids.truncate(MAX_POINTER_OBJECTS);
                format!("[{}]", ids.iter().map(|found| json::quote(found)).collect::<Vec<_>>().join(","))
            }
        };
        Ok(Reply::Text(answer))
    }

    /// One operation of a context that may draw: any of the page
    /// context's, and of the channel context's those of the overlay:
    /// sprites, controls and the Local Objects its sprites show (section
    /// 3.1).
    #[allow(clippy::too_many_arguments, reason = "the host call's parts, the scope and tick it runs at, and its graphics clock")]
    fn operate(
        &mut self,
        context: ContextId,
        op: Op,
        ints: &[i32],
        payload: Payload<'_>,
        scope: i32,
        tick: u64,
        clock: &mut crate::graphics::Clock,
    ) -> Result<Reply, Reply> {
        self.tick = tick;
        match op {
            Op::TT_SPRITE => return self.sprite(context, op, ints, payload, scope),
            Op::TT_SET => return self.set(context, op, ints, payload),
            Op::TT_REMOVE => return self.remove(context, op, ints, payload),
            Op::TT_ANIMATE => return self.animate(context, op, ints, payload),
            Op::TT_QUERY => return self.query(context, op, ints, payload),
            Op::TT_CONTROL => return self.control(context, op, ints, payload, scope),
            Op::TT_OBJECT_DEFINE | Op::TT_OBJECT_REMOVE => return self.enhancement(context, op, ints, payload),
            // Renderer state belongs to the page: the plane, the local
            // enhancement data's program and the Colour Map are the page
            // context's.
            _ if context != ContextId::Page => {
                return Err(type_error(CHANNEL_REFUSED));
            }
            _ => {}
        }
        // The page plane writes no row the sixel bitmap owns (section 5.7),
        // and no cell a mosaic surface owns (section 5.10).
        if let Some(why) = self.bitmap.refuses(op, ints) {
            return Err(Reply::Type(why));
        }
        if let Some(why) = self.surfaces.refuses(op, ints) {
            return Err(Reply::Type(why));
        }
        match op {
            Op::BM_ROWS | Op::BM_CLEAR | Op::BM_SET | Op::BM_GET | Op::BM_LINE | Op::BM_RECT | Op::BM_BLIT | Op::BM_TEXT | Op::BM_PRESENT => {
                self.bitmap_operate(op, ints, payload)
            }
            Op::TT_PUT => self.put(op, ints, payload),
            Op::TT_PROGRAM => self.program(op, ints, payload, clock),
            Op::TT_SURFACE | Op::TT_SURFACE_DRAW | Op::TT_SURFACE_PRESENT | Op::TT_SURFACE_REMOVE => self.surface_operate(op, ints, payload, clock),
            Op::TT_CODES | Op::TT_BLIT | Op::TT_AT | Op::TT_CLEAR | Op::TT_SCROLL | Op::TT_SETTINGS => self.plane(op, ints, payload),
            Op::TT_ENHANCEMENT_PROGRAM | Op::TT_ENHANCEMENT_PUT | Op::TT_ENHANCEMENT_FILL | Op::TT_ENHANCEMENT_CLEAR | Op::TT_ENHANCEMENT_COST => {
                self.enhancement(context, op, ints, payload)
            }
            Op::TT_COLOUR_DEFINE => {
                let [colour, level35] = exactly(op, ints)?;
                let level35 = match level35 {
                    0 => false,
                    1 => true,
                    _ => return Err(type_error("level35 is true or false")),
                };
                // The name is the script's own word for the colour. The
                // budget report counts colours and names none, so the
                // name is checked as any label is and not kept.
                let name = text_of(op, payload)?;
                if name.len() > MAX_LABEL_BYTES {
                    return Err(range("MAX_LABEL_BYTES", &format!("a colour's name is at most {MAX_LABEL_BYTES} bytes of UTF-8")));
                }
                self.colours.define(colour, level35, tick).map(Reply::Int)
            }
            Op::TT_COLOUR_SET => {
                let [entry, colour] = exactly(op, ints)?;
                no_payload(op, payload)?;
                self.colours.set(entry, colour, tick).map(|()| Reply::Undefined)
            }
            _ => Err(Reply::Type(format!("operation {op:?} is not the teletext page's"))),
        }
    }

    /// What every context may ask: the level, the languages, and a text's
    /// measure (section 5.6).
    fn ask(&self, op: Op, ints: &[i32], payload: Payload<'_>) -> Option<Result<Reply, Reply>> {
        Some(match op {
            Op::TT_LEVEL => exactly::<0>(op, ints).and_then(|[]| no_payload(op, payload)).map(|()| Reply::Int(i32::from(self.level))),
            Op::TT_LANGUAGES => exactly::<0>(op, ints).and_then(|[]| no_payload(op, payload)).map(|()| Reply::Text(self.languages.json())),
            Op::TT_MEASURE => exactly(op, ints).and_then(|[language]| {
                let cells = self.languages.measure(text_of(op, payload)?, language)?;
                Ok(Reply::Int(i32::try_from(cells).unwrap_or(i32::MAX)))
            }),
            Op::TT_BLOCK_TEXT => exactly(op, ints).and_then(|[language]| sprites::block_text(&self.languages, text_of(op, payload)?, language)),
            _ => return None,
        })
    }

    /// The step's changes, as the batch's sections; what the decoder has
    /// been told is then what the page is.
    fn fill(&mut self, batch: &mut Batch) {
        let mut rows = Vec::new();
        for ((row, cells), told) in (limits::FIRST_ROW_BYTE..).zip(&self.model.plane).zip(self.rows_told.iter_mut()) {
            let mut codes = [SPACE; COLUMNS];
            for (code, cell) in codes.iter_mut().zip(cells) {
                *code = cell.code;
            }
            if codes != *told {
                *told = codes;
                rows.push(TeletextRow { row, codes });
            }
        }
        if !rows.is_empty() {
            batch.teletext_rows = Some(rows);
        }
        let layout = self.laid.layout(&self.model.enhancement);
        let stream: Vec<Triplet> = layout.triplets.iter().map(|triplet| Triplet { address: triplet.address, mode: triplet.mode, data: triplet.data }).collect();
        if stream != self.stream_told {
            self.stream_told.clone_from(&stream);
            batch.teletext_enhancement = Some(stream);
        }
        let held = self.model.settings;
        let settings = TeletextSettings {
            screen_colour: held.screen,
            row_colour: held.row_colour,
            substitution: held.substitution,
            colours: self.colours.shown(),
            remapping: held.remapping,
            side_panels: held.side_panels,
        };
        if settings != self.settings_told {
            self.settings_told.clone_from(&settings);
            batch.teletext_settings = Some(settings);
        }
        // The engine keeps a forced look and a hiding by the control's
        // number, and numbers controls in the order their triplets come:
        // a control made or removed renumbers those after it. So what is
        // told is the look and the hiding each number is to have,
        // wherever that differs from what the number was last told; past
        // the controls' share of the record, the rest wait for the next
        // step.
        let mut looks = [(0_u8, false); MAX_CONTROLS];
        for (look, control) in looks.iter_mut().zip(self.model.controls_in_order()) {
            *look = (control.look, control.hidden);
        }
        let mut operations = Vec::new();
        for ((number, (look, hidden)), told) in (1_u16..).zip(looks).zip(self.looks_told.iter_mut()) {
            let mut kinds = Vec::new();
            if look != told.0 {
                kinds.push(OperationKind::Look(look));
            }
            if hidden != told.1 {
                kinds.push(if hidden { OperationKind::Hide } else { OperationKind::Show });
            }
            if kinds.is_empty() || operations.len().saturating_add(kinds.len()) > CONTROL_SHARE_OPERATIONS {
                continue;
            }
            *told = (look, hidden);
            operations.extend(kinds.into_iter().map(|kind| Operation { target: Target::control(number), kind }));
            if let Some(held) = self.control_states.get_mut(usize::from(number.saturating_sub(1))) {
                *held = true;
            }
        }
        if !operations.is_empty() {
            batch.animate.get_or_insert_default().append(&mut operations);
        }
        if !self.labels.is_empty() {
            batch.labels.get_or_insert_default().append(&mut self.labels);
        }
        let states = self.control_states();
        self.sprites.fill(batch, states, self.tick, &layout);
    }
}

/// The teletext state of a container's host: the state of the teletext
/// page shown, since a page's renderer state belongs to the page (section
/// 3.1). It is there while the page context is open on the page, and
/// while the channel context has been shown the page and not yet told it
/// is hidden, so that a channel-level script can draw its sprites on a
/// page that has no script of its own.
///
/// The decoder opens and closes the page context and shows and hides the
/// page to the channel context in an order of its own, so the state says
/// which page it is of: a context opened on, or shown, the page the state
/// is of joins it, and one opened on or shown another page starts a blank
/// state, which the contexts of the page before then cannot draw on.
#[derive(Default)]
pub struct Slot(Option<Box<Teletext>>);

impl Slot {
    /// A context opens: the page context of a teletext page draws on the
    /// state of that page, which is blank unless the channel context was
    /// shown the page first.
    pub fn open(&mut self, open: &ContextOpen) {
        if open.context != ContextId::Page {
            return;
        }
        if open.renderer != Renderer::Teletext {
            self.0 = None;
            return;
        }
        match self.0.as_mut().filter(|held| held.shown == (open.page, open.subcode) && !held.page_open) {
            Some(held) => {
                // The page context's own opening names the page's
                // language and level, which text is encoded for.
                held.languages = Languages::new(&open.language);
                held.level = open.level.code();
                held.page_open = true;
                // The rows' sets are written against the page's own.
                held.resync();
            }
            None => self.0 = Some(Teletext::new(open)),
        }
    }

    /// A context closes: the page's state goes with the page context that
    /// drew on it. A state the channel context has since been shown, of
    /// another page, stays.
    pub fn close(&mut self, context: ContextId) {
        match context {
            ContextId::Page => {
                if self.0.as_ref().is_some_and(|held| held.page_open) {
                    self.0 = None;
                }
            }
            ContextId::Channel => {
                self.page_hidden();
            }
        }
    }

    /// The channel context is shown the page `page`, sub-code `subcode`
    /// (its `pageshow`): when that is a teletext page it may draw its
    /// sprites there, on the state the page context has, or on a blank
    /// one of its own made for the language and level of `open`, the
    /// channel context's opening.
    /// The handles of what it had drawn on a page it was never told was
    /// hidden are given.
    pub fn page_shown(&mut self, renderer: Renderer, page: u16, subcode: u16, open: &ContextOpen) -> Vec<i32> {
        let removed = self.page_hidden();
        if renderer != Renderer::Teletext {
            if self.0.as_ref().is_some_and(|held| held.shown != (page, subcode)) {
                self.0 = None;
            }
            return removed;
        }
        if let Some(held) = self.0.as_mut().filter(|held| held.shown == (page, subcode)) {
            held.channel_shown = true;
        } else {
            let mut held = Teletext::blank((page, subcode), &open.language, open.level);
            held.channel_shown = true;
            self.0 = Some(held);
        }
        removed
    }

    /// The page is hidden from the channel context (its `pagehide`), or
    /// the channel context ends: everything it drew is dropped with the
    /// page (section 3.1), and the handles of what it drew are given.
    pub fn page_hidden(&mut self) -> Vec<i32> {
        let Some(held) = self.0.as_mut().filter(|held| held.channel_shown) else { return Vec::new() };
        held.channel_shown = false;
        let mut handles = held.sprites.remove_context(ContextId::Channel);
        handles.extend(held.drop_channel_drawing());
        held.labels.retain(|staged| !handles.contains(&staged.handle));
        if !held.page_open {
            self.0 = None;
        }
        handles
    }

    /// The page's drawing of components, for the page context: on
    /// teletext a component is cells of the page plane, which is the page
    /// context's alone (section 3.1).
    pub fn painter(&mut self, context: ContextId) -> Option<&mut dyn crate::ui::Painter> {
        let held = self.0.as_deref_mut().filter(|held| context == ContextId::Page && held.page_open)?;
        Some(held)
    }

    /// The state `context` may draw on, when it has one.
    fn drawn_by(&self, context: ContextId) -> Option<&Teletext> {
        self.0.as_deref().filter(|held| match context {
            ContextId::Page => held.page_open,
            ContextId::Channel => held.channel_shown,
        })
    }

    /// A step begins at the presentation tick `tick`: colours that waited
    /// for their rate are applied, and cycles that ran once have ended.
    pub fn begin_step(&mut self, tick: u64) {
        if let Some(held) = self.0.as_mut() {
            held.tick = tick;
            held.colours.begin_step(tick);
            held.sprites.begin_step(tick);
        }
    }

    /// The scope `scope` of `context` ends: its controls and sprites are
    /// removed, and their handles given.
    pub fn scope_end(&mut self, context: ContextId, scope: i32) -> Vec<i32> {
        if self.drawn_by(context).is_none() {
            return Vec::new();
        }
        let Some(held) = self.0.as_mut() else { return Vec::new() };
        let mut handles = held.sprites.remove_scope(context, scope);
        let going: Vec<(u8, u8)> = held
            .model
            .controls
            .iter()
            .filter(|control| control.scope == scope && held.control_owner((control.row, control.column)) == context)
            .map(|control| (control.row, control.column))
            .collect();
        if !going.is_empty() {
            held.model.controls.retain(|control| !going.contains(&(control.row, control.column)));
            held.names.retain(|name| !going.contains(&name.cell));
            held.resync();
            handles.extend(going.iter().filter_map(|(row, column)| control_handle(*row, *column)));
        }
        held.labels.retain(|staged| !handles.contains(&staged.handle));
        handles
    }

    /// Whether `handle` names a thing of `context`: what operation
    /// `LISTEN` accepts beside the shared core's two.
    #[must_use]
    pub fn has_thing(&self, context: ContextId, handle: i32) -> bool {
        self.drawn_by(context).is_some_and(|held| {
            held.sprites.owns(context, handle)
                || held
                    .control_of(handle)
                    .ok()
                    .and_then(|place| held.model.controls.get(place))
                    .is_some_and(|control| held.control_owner((control.row, control.column)) == context)
        })
    }

    /// What the last call wrote of each sprite, by its number, as
    /// [`sprites::WRITTEN_ALL`]'s bits, now taken: the host ends the
    /// running animations of what a script writes itself (section 3.9).
    pub fn take_written(&mut self) -> Vec<(u16, u8)> {
        self.0.as_mut().map(|held| core::mem::take(&mut held.written)).unwrap_or_default()
    }

    /// The handles of the things the last call removed, now taken: their
    /// listeners go with them.
    pub fn take_removed(&mut self) -> Vec<i32> {
        self.0.as_mut().map(|held| core::mem::take(&mut held.removed)).unwrap_or_default()
    }

    /// `context`'s sprite `id` as a host-run animation starts on it (see
    /// [`Sprites::animation_own`]), and whether a frame past the first
    /// would find room for its animation state; none for no such sprite
    /// or a page `context` may not draw on.
    #[must_use]
    pub fn animation_own(&self, context: ContextId, id: &str) -> Option<(SpriteOwn, bool)> {
        let held = self.drawn_by(context)?;
        let own = held.sprites.animation_own(context, id, held.tick)?;
        Some((own, held.sprites.frame_room(own.number, held.control_states())))
    }

    /// Whether `owner`'s sprite `id` is still the sprite `number` an
    /// animation was started on, on a page `owner` may draw on.
    #[must_use]
    pub fn animated(&self, owner: ContextId, id: &str, number: u16) -> bool {
        self.drawn_by(owner).is_some_and(|held| held.sprites.animated(owner, id, number))
    }

    /// A host-run animation's values for sprite `number` (see
    /// [`Sprites::animation_send`]).
    pub fn animation_send(&mut self, number: u16, row: Option<i8>, column: Option<i8>, shown: Option<bool>, frame: Option<u8>) {
        if let Some(held) = self.0.as_mut() {
            held.sprites.animation_send(number, row, column, shown, frame);
        }
    }

    /// The bytes held for the page.
    #[must_use]
    pub fn state_bytes(&self) -> usize {
        self.0.as_ref().map_or(0, |held| held.state_bytes())
    }

    /// The bytes of the step's output that grow with what a script does:
    /// its labels. The other sections are fixed in size, a page's rows,
    /// triplets and settings at most, and are counted in what is held.
    #[must_use]
    pub fn batch_bytes(&self) -> usize {
        self.0.as_ref().map_or(0, |held| held.batch_bytes())
    }

    /// The tick `context` next needs a step at with no input: for the
    /// page context, when a colour that waits for its rate can be
    /// applied; for either, when a cycle of its sprites that the host
    /// runs has a frame to send or can be started again in phase.
    #[must_use]
    pub fn next_due(&self, context: ContextId, tick: u64) -> Option<u64> {
        let colours = if context == ContextId::Page { self.0.as_ref().and_then(|held| held.colours.next_due(tick)) } else { None };
        let sprites = self.drawn_by(context).and_then(|held| held.sprites.next_drive(context, tick));
        [colours, sprites].into_iter().flatten().min()
    }

    /// Adds the step's teletext sections to `batch`.
    pub fn fill(&mut self, batch: &mut Batch) {
        if let Some(held) = self.0.as_mut() {
            held.fill(batch);
        }
    }

    /// The teletext entries of the budget report (section 3.7), each
    /// written after a comma.
    pub fn budget(&self, report: &mut crate::host::budget::Report) {
        use crate::host::budget;
        let count = |value: usize| u64::try_from(value).unwrap_or(u64::MAX);
        if let Some(held) = self.0.as_ref() {
            report.add(budget::LOCAL_ENHANCEMENT_TRIPLETS, count(held.used), Some(count(LOCAL_TRIPLETS)));
            report.add(budget::COLOUR_MAP_ENTRIES, count(held.colours.defined()), Some(count(TELETEXT_DEFINABLE_COLOURS)));
            report.add(budget::CONTROLS, count(held.model.controls.len()), Some(count(MAX_CONTROLS)));
            held.sprites.budget(report);
            report.add(budget::BITMAP_CELLS_LOSSY, count(held.bitmap.lossy()), Some(count(bitmap::CELLS)));
        }
    }

    /// One teletext operation of `context`, at the presentation tick
    /// `tick`, with `scope` the scope new things belong to (0 for none),
    /// and `clock` the call's graphics clock ([`crate::graphics`]).
    ///
    /// # Errors
    /// The `RangeError` or `TypeError` the script is thrown; nothing has
    /// then changed.
    #[allow(clippy::too_many_arguments, reason = "the host call's parts, the scope and tick it runs at, and its graphics clock")]
    pub fn call(
        &mut self,
        context: ContextId,
        op: Op,
        ints: &[i32],
        payload: Payload<'_>,
        scope: i32,
        tick: u64,
        clock: &mut crate::graphics::Clock,
    ) -> Result<Reply, Reply> {
        let Some(held) = self.0.as_mut() else {
            return Err(type_error("the page shown is not a teletext page with a script of its own"));
        };
        if let Some(reply) = held.ask(op, ints, payload) {
            return reply;
        }
        // A context draws on the page it was opened on or shown, and on
        // no other: the state may by now be another page's.
        let may = match context {
            ContextId::Page => held.page_open,
            ContextId::Channel => held.channel_shown,
        };
        if !may {
            // Of the page, the channel context draws the overlay alone,
            // shown the page or not.
            let overlay = matches!(
                op,
                Op::TT_SPRITE | Op::TT_SET | Op::TT_REMOVE | Op::TT_ANIMATE | Op::TT_QUERY | Op::TT_CONTROL | Op::TT_OBJECT_DEFINE | Op::TT_OBJECT_REMOVE
            );
            return Err(type_error(if context == ContextId::Channel && !overlay {
                CHANNEL_REFUSED
            } else {
                "the page shown is not a teletext page this context has been opened on or shown"
            }));
        }
        held.operate(context, op, ints, payload, scope, tick, clock)
    }
}

#[cfg(test)]
mod tests;
