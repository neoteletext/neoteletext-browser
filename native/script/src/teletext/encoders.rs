//! The convenience encoders of the local enhancement data,
//! `enhancement.put` and `enhancement.fill` (script-api.md section 5.3),
//! and the page's settings document, `page.settings` (section 5.1; packet
//! X/28/0 Format 1, EN 300 706 Table 4).
//!
//! The encoders write ordinary triplets of section 5.2 and give them back,
//! so that what they cost is visible and the same result can be written
//! with `enhancement.program`. A run's attributes hold "to the end of the
//! row" unless something changes them (Table 29; clause 12.3.4), so after
//! the run each encoder writes the triplets that put back what the page
//! plane gives the next cell, and the run touches no neighbour.

use neoteletext_core::charset::modified_designation;
use neoteletext_core::consts::{
    COLUMNS, FLASH_MODE_NORMAL, FLASH_MODE_STEADY, FLASH_RATE_SLOW, MODE_G0_LEVEL_25, MODE_G0_NO_DIACRITIC, REMAPPING_CLUTS, TRIPLET_COLOUR_INDEX_MASK,
};
use neoteletext_core::packet::{ColourData, DisplayAttributes, Triplet, TripletFunction};
use protocol::script::batch::{LAST_SIDE_PANEL_COLUMNS, TeletextSidePanels};

use super::enhancement::{Element, colour, flash, set_active_position};
use super::model::{Model, PageSettings, PlaneCell, display_at};
use super::text::Languages;
use crate::host::Reply;
use crate::json::{Fields, Path, Value, boolean, integer, one_of, text};

/// The sizes of `TeletextSize` (Table 26; Table 29 Display Attributes D0
/// and D6).
const SIZES: [&str; 4] = ["normal", "double-height", "double-width", "double-size"];
/// The members of `TeletextNonSpacingStyle`.
const NON_SPACING: [&str; 10] = ["foreground", "background", "flash", "size", "underline", "invert", "conceal", "boxingWindow", "language", "fallback"];
/// The Side Panel Status Flag's two values, by the schema's names: 0
/// "required at Level 3.5 only", 1 "required at Levels 2.5 & 3.5" (Table
/// 4, triplet 2 bit 6).
const STATUS_FLAGS: [&str; 2] = ["level-3.5-only", "levels-2.5-and-3.5"];

/// What `enhancement.put` writes: its triplets, and the Level 1 fallback
/// characters for the page plane, from the run's first column.
pub struct Put {
    /// The triplets, in the order they are appended.
    pub elements: Vec<Element>,
    /// The fallback's cells, when one was given.
    pub fallback: Option<Vec<PlaneCell>>,
}

/// A column triplet of `function` at `column`.
const fn at(function: TripletFunction) -> Element {
    Element::Fixed(function.to_triplet())
}

/// A colour of a colour triplet: a Colour Map entry, D6 D5 zero (Table
/// 29).
const fn colour_data(index: u8) -> ColourData {
    ColourData { index: index & TRIPLET_COLOUR_INDEX_MASK, high: 0 }
}

/// Additional Flash Functions as a flash in force: steady, or the Level 1
/// flash, which is normal flash at the slow rate (Table 29, mode 00111;
/// section 5.3: "`style.flash: true` is normal flash at the slow rate").
const fn flash_of(on: bool) -> (u8, u8) {
    if on { (FLASH_MODE_NORMAL, FLASH_RATE_SLOW) } else { (FLASH_MODE_STEADY, FLASH_RATE_SLOW) }
}

/// The non-spacing style's members, read.
#[derive(Default)]
struct Style {
    foreground: Option<u8>,
    background: Option<u8>,
    flash: Option<(u8, u8)>,
    display: Option<DisplayAttributes>,
    /// Two columns a character: double width or double size (Annex C.3).
    wide: bool,
    language: i32,
    fallback: Option<String>,
}

/// `TeletextNonSpacingStyle`.
fn style(value: Option<(&Value, Path)>, languages: &Languages) -> Result<Style, Reply> {
    let Some((value, path)) = value else { return Ok(Style { language: -1, ..Style::default() }) };
    let mut fields = Fields::of(value, &path)?;
    let mut read = Style { language: -1, ..Style::default() };
    if let Some((value, at)) = fields.optional("foreground") {
        read.foreground = Some(colour(value, &at)?);
    }
    if let Some((value, at)) = fields.optional("background") {
        read.background = Some(colour(value, &at)?);
    }
    if let Some((value, at)) = fields.optional("flash") {
        read.flash = Some(match value {
            Value::Bool(on) => flash_of(*on),
            _ => flash(value, &at)?,
        });
    }
    let mut display = DisplayAttributes::default();
    let mut any = false;
    if let Some((value, at)) = fields.optional("size") {
        let size = one_of(value, &at, &SIZES)?;
        display.double_height = matches!(size, "double-height" | "double-size");
        display.double_width = matches!(size, "double-width" | "double-size");
        read.wide = display.double_width;
        any = true;
    }
    for (name, bit) in
        [("underline", &mut display.underline), ("invert", &mut display.invert), ("conceal", &mut display.conceal), ("boxingWindow", &mut display.boxing)]
    {
        if let Some((value, at)) = fields.optional(name) {
            *bit = boolean(value, &at)?;
            any = true;
        }
    }
    read.display = any.then_some(display);
    if let Some((value, at)) = fields.optional("language") {
        read.language = languages.index_of(text(value, &at)?)?;
    }
    if let Some((value, at)) = fields.optional("fallback") {
        read.fallback = Some(text(value, &at)?.to_owned());
    }
    fields.finish(&NON_SPACING)?;
    Ok(read)
}

/// The triplets that put back, at `column` of `row`, what the page plane
/// gives there, for each member a run changed.
fn restore(model: &Model, row: u8, column: u8, style: &Style, cells: &[PlaneCell; COLUMNS], out: &mut Vec<Element>) {
    let (foreground, background, flashing) = model.look_at(row, column);
    if style.foreground.is_some() {
        out.push(at(TripletFunction::ForegroundColour { column, colour: colour_data(foreground) }));
    }
    if style.background.is_some() {
        out.push(at(TripletFunction::BackgroundColour { column, colour: colour_data(background) }));
    }
    if style.flash.is_some() {
        let (mode, rate) = flash_of(flashing);
        out.push(at(TripletFunction::AdditionalFlash { column, mode, rate, reserved: 0 }));
    }
    if style.display.is_some() {
        out.push(at(TripletFunction::DisplayAttributes { column, attributes: display_at(cells, usize::from(column)) }));
    }
}

/// `enhancement.put(row, column, text, style)`: operation 151's JSON
/// `{ text, style }`.
///
/// Set Active Position, then at the run's first column the colour, flash
/// and display attribute triplets the style names (Table 29, in rising
/// mode), then a character triplet for each character that is not what
/// the Level 1 page already shows there, with the fallback written first
/// (Table 25), then the triplets that restore the first cell after the
/// run. A double-width run puts a character every second column, since
/// each covers the next cell (Annex C.3).
///
/// # Errors
/// What the document's reader, the encoder and the bounds refuse: a run
/// past column 39 is `RangeError COLUMNS`.
pub fn put(model: &Model, languages: &Languages, row: u8, column: u8, document: &Value, path: &Path) -> Result<Put, Reply> {
    let mut fields = Fields::of(document, path)?;
    let (value, at_text) = fields.required("text")?;
    let words = text(value, &at_text)?;
    let style = style(fields.optional("style"), languages)?;
    fields.finish(&["text", "style"])?;
    let mut cells = *model.row(row).ok_or_else(|| path.type_error("no such row"))?;
    let fallback = match &style.fallback {
        Some(fallback) => {
            let before = cells.get(..usize::from(column)).unwrap_or_default();
            let written = languages.plane(row, column, fallback, style.language, before)?;
            for (slot, cell) in cells.iter_mut().skip(usize::from(column)).zip(&written) {
                *slot = *cell;
            }
            Some(written)
        }
        None => None,
    };
    let characters = languages.overlay(row, column, words, style.language)?;
    let step = if style.wide { 2 } else { 1 };
    let end = characters.len().saturating_mul(step).saturating_add(usize::from(column));
    // The last character's own cell must be on the row; a double-width
    // one in column 39 is drawn at normal width (Annex C.3 rule 1).
    if end.saturating_sub(step) >= COLUMNS {
        return Err(path.range(
            "COLUMNS",
            &format!("the text takes {} columns from column {column}, past the row's last column, 39", end.saturating_sub(usize::from(column))),
        ));
    }
    let mut elements = vec![Element::Fixed(set_active_position(row, column))];
    if let Some(foreground) = style.foreground {
        elements.push(at(TripletFunction::ForegroundColour { column, colour: colour_data(foreground) }));
    }
    if let Some(background) = style.background {
        elements.push(at(TripletFunction::BackgroundColour { column, colour: colour_data(background) }));
    }
    if let Some((mode, rate)) = style.flash {
        elements.push(at(TripletFunction::AdditionalFlash { column, mode, rate, reserved: 0 }));
    }
    if let Some(attributes) = style.display {
        elements.push(at(TripletFunction::DisplayAttributes { column, attributes }));
    }
    // X/26 characters are read in the sets of the page's designation
    // unless a Modified G0 and G2 Character Set Designation names others
    // (Table 29, mode 01000), which holds to the end of the row.
    let page_value = languages.page_value();
    let run_sets = characters.first().map(|character| character.sets).filter(|sets| modified_designation(*sets).is_some());
    let designated = run_sets.filter(|sets| modified_designation(*sets) != modified_designation(page_value));
    if let Some(designation) = designated {
        elements.push(at(TripletFunction::ModifiedDesignation { column, designation }));
    }
    for (index, character) in characters.iter().enumerate() {
        let place = usize::from(column).saturating_add(index.saturating_mul(step));
        let Ok(address) = u8::try_from(place) else { continue };
        let shown = cells.get(place).copied().unwrap_or_else(|| PlaneCell::code(0));
        let same_set = shown.set.unwrap_or(page_value) == run_sets.unwrap_or(page_value);
        let same = match shown.mark {
            Some(mark) => mark == (character.mode, character.data) && same_set,
            // A G0 character with no mark is the Level 1 code itself, in
            // either of Table 29's forms (modes 01001 and 10000).
            None => matches!(character.mode, MODE_G0_NO_DIACRITIC | MODE_G0_LEVEL_25) && character.data == shown.code && same_set,
        };
        if !same {
            elements.push(Element::Fixed(Triplet { address, mode: character.mode, data: character.data }));
        }
    }
    if let Ok(after) = u8::try_from(end)
        && end < COLUMNS
    {
        restore(model, row, after, &style, &cells, &mut elements);
        if designated.is_some() {
            elements.push(at(TripletFunction::ModifiedDesignation { column: after, designation: page_value }));
        }
    }
    Ok(Put { elements, fallback })
}

/// `enhancement.fill(row, column, rows, columns, style)`: operation 152's
/// JSON `TeletextFillStyle`. For each row, Set Active Position, the colour
/// triplets at the first column, and the triplets that restore the first
/// cell after the last column (section 5.3).
///
/// # Errors
/// What the document's reader refuses.
pub fn fill(model: &Model, top: u8, column: u8, rows: u8, columns: u8, document: &Value, path: &Path) -> Result<Vec<Element>, Reply> {
    let mut fields = Fields::of(document, path)?;
    let mut style = Style { language: -1, ..Style::default() };
    if let Some((value, at)) = fields.optional("foreground") {
        style.foreground = Some(colour(value, &at)?);
    }
    if let Some((value, at)) = fields.optional("background") {
        style.background = Some(colour(value, &at)?);
    }
    fields.finish(&["foreground", "background"])?;
    let mut elements = Vec::new();
    let after = column.saturating_add(columns);
    for row in top..top.saturating_add(rows) {
        elements.push(Element::Fixed(set_active_position(row, column)));
        if let Some(foreground) = style.foreground {
            elements.push(at(TripletFunction::ForegroundColour { column, colour: colour_data(foreground) }));
        }
        if let Some(background) = style.background {
            elements.push(at(TripletFunction::BackgroundColour { column, colour: colour_data(background) }));
        }
        if usize::from(after) < COLUMNS
            && let Some(cells) = model.row(row)
        {
            restore(model, row, after, &style, cells, &mut elements);
        }
    }
    Ok(elements)
}

/// `page.settings(settings)`: operation 106's JSON `TeletextPageSettings`
/// over the settings `held`; a field left out keeps its value (section
/// 5.1).
///
/// # Errors
/// What the document's reader refuses; a re-mapping pair Table 4 has no
/// code for is `RangeError COLOUR_TABLE_REMAPPING`.
pub fn settings(document: &Value, path: &Path, held: PageSettings) -> Result<PageSettings, Reply> {
    let mut fields = Fields::of(document, path)?;
    let mut next = held;
    if let Some((value, at)) = fields.optional("defaultScreenColour") {
        next.screen = colour(value, &at)?;
    }
    if let Some((value, at)) = fields.optional("defaultRowColour") {
        next.row_colour = colour(value, &at)?;
    }
    if let Some((value, at)) = fields.optional("blackBackgroundColourSubstitution") {
        next.substitution = boolean(value, &at)?;
    }
    if let Some((value, at)) = fields.optional("colourTableRemapping") {
        next.remapping = remapping(value, &at)?;
    }
    if let Some((value, at)) = fields.optional("sidePanels") {
        next.side_panels = Some(side_panels(value, &at)?);
    }
    fields.finish(&["defaultScreenColour", "defaultRowColour", "blackBackgroundColourSubstitution", "colourTableRemapping", "sidePanels"])?;
    Ok(next)
}

/// `TeletextColourTableRemapping`: one of Table 4's eight pairs, as its
/// three-bit code.
fn remapping(value: &Value, path: &Path) -> Result<u8, Reply> {
    let mut fields = Fields::of(value, path)?;
    let mut clut = |name: &str| -> Result<u8, Reply> {
        let (value, at) = fields.required(name)?;
        // Four CLUTs, 0 to 3 (Table 30).
        let last = i64::try_from(neoteletext_core::consts::CLUTS).unwrap_or(0).saturating_sub(1);
        integer(value, &at, 0, last, "CLUTS").map(|clut| u8::try_from(clut).unwrap_or(0))
    };
    let pair = [clut("foregroundClut")?, clut("backgroundClut")?];
    fields.finish(&["foregroundClut", "backgroundClut"])?;
    let [foreground, background] = pair;
    let code = REMAPPING_CLUTS.iter().position(|known| *known == pair).ok_or_else(|| {
        path.range(
            "COLOUR_TABLE_REMAPPING",
            &format!(
                "foreground CLUT {foreground} with background CLUT {background} is not one of Table 4's eight pairs: 0/0, 0/1, 0/2, 1/1, 1/2, 2/1, 2/2, 2/3 (triplet 13 bits 16 to 18)",
            ),
        )
    })?;
    Ok(u8::try_from(code).unwrap_or(0))
}

/// `TeletextSidePanels`, every field required (DEC-7834 item 61).
fn side_panels(value: &Value, path: &Path) -> Result<TeletextSidePanels, Reply> {
    let mut fields = Fields::of(value, path)?;
    let (value, at) = fields.required("leftSidePanel")?;
    let left = boolean(value, &at)?;
    let (value, at) = fields.required("rightSidePanel")?;
    let right = boolean(value, &at)?;
    let (value, at) = fields.required("sidePanelStatusFlag")?;
    let status_flag = one_of(value, &at, &STATUS_FLAGS)? == "levels-2.5-and-3.5";
    let (value, at) = fields.required("numberOfColumnsInSidePanels")?;
    let left_columns = u8::try_from(integer(value, &at, 0, i64::from(LAST_SIDE_PANEL_COLUMNS), "SIDE_PANEL_COLUMNS")?).unwrap_or(0);
    fields.finish(&["leftSidePanel", "rightSidePanel", "sidePanelStatusFlag", "numberOfColumnsInSidePanels"])?;
    Ok(TeletextSidePanels { left, right, status_flag, left_columns })
}
