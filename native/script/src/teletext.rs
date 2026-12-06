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
//! budget before it changes anything (rule 3): a change is made to a copy
//! of the page, the copy's enhancement data is written and counted, and
//! only a copy within the budget replaces the page.

pub mod bitmap;
pub mod colours;
pub mod encoders;
pub mod enhancement;
pub mod limits;
pub mod model;
pub mod sprites;
pub mod text;
pub mod ui;

use std::fmt::Write as _;

use neoteletext_core::consts::{
    ALPHA_BLACK, BLACK_BACKGROUND, COLOUR_BLACK, COLUMNS, CONCEAL, CONTIGUOUS_MOSAICS, DOUBLE_HEIGHT, DOUBLE_SIZE, DOUBLE_WIDTH, END_BOX, FLASH, HOLD_MOSAICS,
    MOSAIC_BLACK, NEW_BACKGROUND, NORMAL_SIZE, RELEASE_MOSAICS, SEPARATED_MOSAICS, SPACE, START_BOX, STEADY,
};
use neoteletext_rules::animate::{Operation, OperationKind, code};
use neoteletext_rules::table::Target;
use protocol::script::batch::{Label, MAX_ROW_CODE, TeletextRow, TeletextSettings, Triplet};
use protocol::script::teletext::{CONTROL_HANDLE_BASE, control_cell, control_handle};
use protocol::script::{Batch, ContextId, ContextOpen, Level, Renderer};

use self::colours::ColourMap;
use self::enhancement::{LOCAL, Place, document, read_list, read_object};
use self::limits::{
    BLIT_CODES, FIRST_ROW, LAST_COLOUR8, LAST_COLUMN, LAST_CONTROL_LOOK, LAST_DOUBLE_HEIGHT_ROW, LAST_ROW, LOCAL_TRIPLETS, MAX_CONTROLS, PLANE_ROWS,
    TELETEXT_DEFINABLE_COLOURS,
};
use self::model::{Control, Model, PlaneCell, Rect, foreground_at};
use self::sprites::Sprites;
use self::sprites::limits::MAX_ANIMATED_OBJECTS;
use self::text::Languages;
use crate::host::{Payload, Reply};
use crate::json::{self, Fields, Path};
use crate::limits::MAX_LABEL_BYTES;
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
        ("LOOK", i64::from(code::LOOK)),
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
    numbers.extend(limit_numbers());
    numbers
}

/// `nt.teletext.limits` (script-api.md section 10.6; the limits card
/// `nt-teletext.limits.json`), each from the constant that defines it, as
/// the prelude's table `TT` carries them under `LIMIT_` and the card's
/// name. The bounds of cell programs and mosaic surfaces are TODO-7705's,
/// which defines them when it builds them.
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
        ("LIMIT_maxSprites", count(sprites::limits::MAX_SPRITES)),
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
fn enhancement_id_value(id: &str) -> json::Value {
    json::Value::Text(id.to_owned())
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

/// What the host holds for the teletext page a script draws on.
pub struct Teletext {
    /// The page as the script drew it.
    model: Box<Model>,
    /// The triplets its local enhancement data takes.
    used: usize,
    colours: ColourMap,
    languages: Languages,
    /// The receiver's presentation level: 10, 15, 25 or 35.
    level: u8,
    /// What the decoder was last told: the rows' codes, the enhancement
    /// data, the settings, and the look forced on each control by the
    /// number the engine gives it.
    rows_told: Box<[[u8; COLUMNS]; PLANE_ROWS]>,
    stream_told: Vec<Triplet>,
    settings_told: TeletextSettings,
    looks_told: [u8; MAX_CONTROLS],
    /// Labels not yet told, one at most for a control or a sprite.
    labels: Vec<Label>,
    /// The page's sprites and the Object page their frames are on (work
    /// package T2).
    sprites: Sprites,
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
            colours: ColourMap::default(),
            languages: Languages::new(language),
            level: level.code(),
            rows_told: Box::new([[SPACE; COLUMNS]; PLANE_ROWS]),
            stream_told: Vec::new(),
            settings_told: TeletextSettings::default(),
            looks_told: [0; MAX_CONTROLS],
            labels: Vec::new(),
            sprites: Sprites::default(),
            control_states: [false; MAX_CONTROLS],
            shown,
            page_open: false,
            channel_shown: false,
            tick: 0,
            ui_parts: Vec::new(),
            ui_drawn: Vec::new(),
            bitmap: bitmap::Bitmap::new(),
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
            .saturating_add(size_of::<bitmap::Bitmap>());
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
            *slot |= control.look != 0;
        }
        held.iter().filter(|held| **held).count()
    }

    /// Makes a change to a copy of the page and keeps the copy only when
    /// its local enhancement data and Local Objects fit the page's
    /// triplets (sections 5.2 and 5.3): otherwise `RangeError
    /// LOCAL_TRIPLETS` and nothing has changed. The whole is laid out
    /// again for each change, which costs microseconds for 208 triplets;
    /// the running count of section 5.3 is not built.
    fn change<T>(&mut self, edit: impl FnOnce(&mut Model) -> Result<T, Reply>) -> Result<T, Reply> {
        let mut next = self.model.clone();
        let value = edit(&mut next)?;
        let used = next.layout(self.languages.page_value()).triplets.len();
        if used > LOCAL_TRIPLETS {
            return Err(range(
                "LOCAL_TRIPLETS",
                &format!(
                    "the page's local enhancement data and Local Objects would take {used} triplets, past the {LOCAL_TRIPLETS} of 16 packets X/26 of 13 triplets (EN 300 706 clauses 9.4 and 10.3.1); they hold {} now",
                    self.used
                ),
            ));
        }
        self.model = next;
        self.used = used;
        Ok(value)
    }

    /// `page.put` (section 5.1).
    fn put(&mut self, op: Op, ints: &[i32], payload: Payload<'_>) -> Result<Reply, Reply> {
        let [row, column, foreground, background, size, flags, language] = exactly(op, ints)?;
        let text = text_of(op, payload)?;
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
        let cells = self.model.row(line).ok_or_else(|| type_error("no such row"))?;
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
        // A cell an attribute goes in is free: it holds a space, or the
        // very attribute already, as it does when the same text is put
        // again.
        for ((place, cell), attribute) in cells.iter().enumerate().skip(start).zip(&attributes) {
            if cell.code != SPACE && (cell.code != *attribute || cell.mark.is_some()) {
                return Err(range(
                    "TELETEXT_ATTRIBUTE_CELL",
                    &format!("row {row}, column {place} holds the code {}, and the style needs that cell for a spacing attribute", cell.code),
                ));
            }
        }
        let before = cells.get(..usize::from(at)).unwrap_or_default();
        let mut written = self.languages.plane(line, at, text, language, before)?;
        if style.size.is_some_and(Size::wide) {
            // Each character covers the next cell, whose own character is
            // not shown (Annex C.3), so a space follows each; one in
            // column 39 is drawn at normal width (rule 1), so the last
            // space may fall off the row.
            let room = COLUMNS.saturating_sub(usize::from(at));
            if written.len() > room.div_ceil(2) {
                return Err(range(
                    "COLUMNS",
                    &format!("double width takes two cells a character, so {} characters from column {column} pass the row's last column, 39", written.len()),
                ));
            }
            written = written.into_iter().flat_map(|cell| [cell, PlaneCell::code(SPACE)]).take(room).collect();
        }
        let count = attributes.len().saturating_add(written.len());
        let first = u8::try_from(start).unwrap_or(at);
        self.change(|model| {
            model.write(line, first, attributes.iter().map(|code| PlaneCell::code(*code)).chain(written));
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
                self.change(|model| {
                    model.write(line, at, codes.iter().map(|code| PlaneCell::code(*code)));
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
                self.change(|model| {
                    model.blit(codes);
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
                self.change(|model| {
                    if op == Op::TT_CLEAR {
                        model.clear_rows(top, bottom);
                    } else {
                        model.scroll(top, bottom, rows);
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
    fn enhancement(&mut self, op: Op, ints: &[i32], payload: Payload<'_>) -> Result<Reply, Reply> {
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
                if self.model.enhancement.object(&id) != Some(&object) {
                    self.change(|model| {
                        model.enhancement.define(&id, object);
                        model.enhancement.check_object(call, &id)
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
                    model.enhancement.remove(id);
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

    /// `control(...)` (section 5.4): a new control, or with `joined` one
    /// more row of the control that ends on the row above.
    fn control(&mut self, op: Op, ints: &[i32], payload: Payload<'_>, scope: i32) -> Result<Reply, Reply> {
        let [row, column, columns, joined] = exactly(op, ints)?;
        no_payload(op, payload)?;
        let (line, at) = (row_of(row)?, column_of(column)?);
        let width = within(columns, 1, LAST_COLUMN.saturating_sub(column).saturating_add(1), "COLUMNS", "the columns of a control from this column")?;
        if !(0..=1).contains(&joined) {
            return Err(type_error("joined is true or false"));
        }
        if self.model.control_over(line, at, at.saturating_add(width)) {
            return Err(type_error("a control already holds one of those cells"));
        }
        let above = if joined == 1 {
            Some(
                self.model
                    .control_above(line, at, width)
                    .ok_or_else(|| type_error("a joined control continues one that ends on the row above at the same column and width"))?,
            )
        } else {
            if self.model.controls.len() >= MAX_CONTROLS {
                return Err(range("MAX_CONTROLS", &format!("a page has at most {MAX_CONTROLS} controls")));
            }
            None
        };
        let first = self.change(|model| {
            if let Some(place) = above {
                let control = model.controls.get_mut(place).ok_or_else(|| type_error("no such thing"))?;
                control.height = control.height.saturating_add(1);
                Ok((control.row, control.column))
            } else {
                model.controls.push(Control { row: line, column: at, width, height: 1, look: 0, scope });
                Ok((line, at))
            }
        })?;
        control_handle(first.0, first.1).map(Reply::Int).ok_or_else(|| type_error("no such thing"))
    }

    /// `TT_LABEL`, `TT_ANIMATE` and `TT_REMOVE` for a control or a sprite
    /// (sections 5.3, 5.4 and 3.9). A handle below every control's is a
    /// sprite's number; a control is the page context's.
    fn thing(&mut self, op: Op, ints: &[i32], payload: Payload<'_>, context: ContextId) -> Result<Reply, Reply> {
        let sprite = ints.first().is_some_and(|handle| *handle < CONTROL_HANDLE_BASE);
        if !sprite && context != ContextId::Page {
            return Err(type_error("no such thing"));
        }
        match op {
            Op::TT_LABEL => {
                let [handle] = exactly(op, ints)?;
                let label = text_of(op, payload)?;
                if sprite {
                    if !self.sprites.owns(context, handle) {
                        return Err(type_error("no such thing"));
                    }
                } else {
                    self.control_of(handle)?;
                }
                if label.len() > MAX_LABEL_BYTES {
                    return Err(range("MAX_LABEL_BYTES", &format!("a label is at most {MAX_LABEL_BYTES} bytes of UTF-8")));
                }
                if label.chars().any(char::is_control) {
                    return Err(type_error("a label holds no control character"));
                }
                self.labels.retain(|staged| staged.handle != handle);
                self.labels.push(Label { handle, label: label.to_owned() });
            }
            Op::TT_ANIMATE => {
                let [handle, operation, look, second, third, fourth] = exactly(op, ints)?;
                no_payload(op, payload)?;
                if sprite {
                    let states = self.control_states();
                    self.sprites.animate(context, handle, [operation, look, second, third, fourth], states, self.tick)?;
                    return Ok(Reply::Undefined);
                }
                let place = self.control_of(handle)?;
                if operation != i32::from(code::LOOK) || (second, third, fourth) != (0, 0, 0) {
                    return Err(type_error("a control takes the animation operation look alone"));
                }
                let look = within(look, 0, LAST_CONTROL_LOOK, "MAX_LOOK", "a control's look")?;
                let before = self.model.controls.get(place).map_or(0, |control| control.look);
                if let Some(control) = self.model.controls.get_mut(place) {
                    control.look = look;
                }
                // The control's animation state is one of the few the
                // page's sprites and controls share (ANIM-6).
                if self.control_states().saturating_add(self.sprites.lasting_states()) > MAX_ANIMATED_OBJECTS {
                    if let Some(control) = self.model.controls.get_mut(place) {
                        control.look = before;
                    }
                    return Err(range(
                        "MAX_ANIMATED_OBJECTS",
                        &format!("a page's sprites and controls hold at most {MAX_ANIMATED_OBJECTS} animation states, and a control's look is one"),
                    ));
                }
            }
            _ => {
                let [handle] = exactly(op, ints)?;
                no_payload(op, payload)?;
                if sprite {
                    self.sprites.remove(context, handle)?;
                    self.labels.retain(|staged| staged.handle != handle);
                    return Ok(Reply::Undefined);
                }
                let place = self.control_of(handle)?;
                self.labels.retain(|staged| staged.handle != handle);
                self.change(|model| {
                    model.controls.remove(place);
                    Ok(())
                })?;
            }
        }
        Ok(Reply::Undefined)
    }

    /// One operation of a context that may draw: any of the page
    /// context's, and of the channel context's those of sprites alone
    /// (section 3.1).
    fn operate(&mut self, context: ContextId, op: Op, ints: &[i32], payload: Payload<'_>, scope: i32, tick: u64) -> Result<Reply, Reply> {
        self.tick = tick;
        match op {
            Op::TT_SPRITE => return self.sprites.create(op, ints, payload, context, scope),
            Op::TT_LABEL | Op::TT_ANIMATE | Op::TT_REMOVE => return self.thing(op, ints, payload, context),
            // Renderer state belongs to the page: the plane, the overlay,
            // the Colour Map and the controls are the page context's.
            _ if context != ContextId::Page => {
                return Err(type_error("only the page context draws on the page plane, the local enhancement data, the Colour Map and the controls"));
            }
            _ => {}
        }
        // The page plane writes no row the sixel bitmap owns (section 5.7).
        if let Some(why) = self.bitmap.refuses(op, ints) {
            return Err(Reply::Type(why));
        }
        match op {
            Op::BM_ROWS | Op::BM_CLEAR | Op::BM_SET | Op::BM_GET | Op::BM_LINE | Op::BM_RECT | Op::BM_BLIT | Op::BM_TEXT | Op::BM_PRESENT => {
                self.bitmap_operate(op, ints, payload)
            }
            Op::TT_PUT => self.put(op, ints, payload),
            Op::TT_CODES | Op::TT_BLIT | Op::TT_AT | Op::TT_CLEAR | Op::TT_SCROLL | Op::TT_SETTINGS => self.plane(op, ints, payload),
            Op::TT_ENHANCEMENT_PROGRAM
            | Op::TT_ENHANCEMENT_PUT
            | Op::TT_ENHANCEMENT_FILL
            | Op::TT_ENHANCEMENT_CLEAR
            | Op::TT_ENHANCEMENT_COST
            | Op::TT_OBJECT_DEFINE
            | Op::TT_OBJECT_REMOVE => self.enhancement(op, ints, payload),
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
            Op::TT_CONTROL => self.control(op, ints, payload, scope),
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
        let stream = self.model.stream(self.languages.page_value());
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
        // The engine keeps a forced look by the control's number, and
        // numbers controls in the order their triplets come: a control
        // made or removed renumbers those after it. So what is told is
        // the look each number is to have, wherever that differs from
        // what the number was last told.
        let mut looks = [0_u8; MAX_CONTROLS];
        for (look, control) in looks.iter_mut().zip(self.model.controls_in_order()) {
            *look = control.look;
        }
        let mut operations = Vec::new();
        for ((number, look), told) in (1_u16..).zip(looks).zip(self.looks_told.iter_mut()) {
            if look != *told {
                *told = look;
                operations.push(Operation { target: Target::control(number), kind: OperationKind::Look(look) });
                if let Some(held) = self.control_states.get_mut(usize::from(number.saturating_sub(1))) {
                    *held = true;
                }
            }
        }
        if !operations.is_empty() {
            batch.animate.get_or_insert_default().append(&mut operations);
        }
        if !self.labels.is_empty() {
            batch.labels.get_or_insert_default().append(&mut self.labels);
        }
        let states = self.control_states();
        self.sprites.fill(batch, states, self.tick);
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
        let handles = held.sprites.remove_context(ContextId::Channel);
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
        if context == ContextId::Page {
            let controls: Vec<i32> =
                held.model.controls.iter().filter(|control| control.scope == scope).filter_map(|control| control_handle(control.row, control.column)).collect();
            if !controls.is_empty() {
                held.model.controls.retain(|control| control.scope != scope);
                held.used = held.model.stream(held.languages.page_value()).len();
            }
            handles.extend(controls);
        }
        held.labels.retain(|staged| !handles.contains(&staged.handle));
        handles
    }

    /// Whether `handle` names a thing of `context`: what operation
    /// `LISTEN` accepts beside the shared core's two.
    #[must_use]
    pub fn has_thing(&self, context: ContextId, handle: i32) -> bool {
        self.drawn_by(context).is_some_and(|held| held.sprites.owns(context, handle) || (context == ContextId::Page && held.control_of(handle).is_ok()))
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

    /// The tick the page next needs a step at with no input: when a
    /// colour that waits for its rate can be applied.
    #[must_use]
    pub fn next_due(&self, tick: u64) -> Option<u64> {
        self.0.as_ref().and_then(|held| held.colours.next_due(tick))
    }

    /// Adds the step's teletext sections to `batch`.
    pub fn fill(&mut self, batch: &mut Batch) {
        if let Some(held) = self.0.as_mut() {
            held.fill(batch);
        }
    }

    /// The teletext entries of the budget report (section 3.7), each
    /// written after a comma.
    pub fn budget(&self, out: &mut String) {
        if let Some(held) = self.0.as_ref() {
            let _ = write!(
                out,
                ",\"triplets\":{{\"used\":{},\"limit\":{LOCAL_TRIPLETS}}},\"colours\":{{\"used\":{},\"limit\":{TELETEXT_DEFINABLE_COLOURS}}},\"controls\":{{\"used\":{},\"limit\":{MAX_CONTROLS}}}",
                held.used,
                held.colours.defined(),
                held.model.controls.len(),
            );
            held.sprites.budget(out);
            let _ = write!(out, ",\"bitmapCellsLossy\":{{\"used\":{},\"limit\":{}}}", held.bitmap.lossy(), bitmap::CELLS);
        }
    }

    /// One teletext operation of `context`, at the presentation tick
    /// `tick`, with `scope` the scope new things belong to (0 for none).
    ///
    /// # Errors
    /// The `RangeError` or `TypeError` the script is thrown; nothing has
    /// then changed.
    pub fn call(&mut self, context: ContextId, op: Op, ints: &[i32], payload: Payload<'_>, scope: i32, tick: u64) -> Result<Reply, Reply> {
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
            // Of the page, the channel context draws sprites alone, shown
            // the page or not.
            let sprites = matches!(op, Op::TT_SPRITE | Op::TT_LABEL | Op::TT_ANIMATE | Op::TT_REMOVE);
            return Err(type_error(if context == ContextId::Channel && !sprites {
                "only the page context draws on the page plane, the local enhancement data, the Colour Map and the controls"
            } else {
                "the page shown is not a teletext page this context has been opened on or shown"
            }));
        }
        held.operate(context, op, ints, payload, scope, tick)
    }
}

#[cfg(test)]
mod tests;
