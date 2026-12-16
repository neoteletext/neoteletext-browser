//! Text in ReGIS (the VT330/VT340 Programmer Reference Manual, Volume 2,
//! chapter 7; script-api.md sections 6.5 and 6.7): the T command's
//! options under the manual's names, a string written in alphabet 0 or
//! in NeoTeletext's provided sets, and the pixels a string takes, which
//! `nt.regis.measure` (operation 212) and the text tools (operations 400
//! to 402, section 3.10) give.
//!
//! **Which alphabet.** A string of printable ASCII with no language named
//! is written as a quoted ReGIS string in alphabet 0, which typed text
//! leaves selected (section 6.12 rule 5). A string with a language, or
//! with a character outside printable ASCII, is written by the engine's
//! own picture text encoder (`neoteletext_formats::picture_text`,
//! renderer parity PAR-3 and PAR-4): in the provided sets, alphabets 100
//! to 154 (`regis-v2.md`, "Provided character sets"; DEC-6669), which
//! selects each set with `T(A n)` and returns to alphabet 0 after it.
//! The fonts are the receiver's: nothing here holds a glyph.

use neoteletext_formats::picture_text::{self, PictureTextError};

use super::super::{Reply, range, type_error};
use crate::json::{self, Fields, Path, Value};
use crate::limits::regis::{MAX_CELL_SIDE, MAX_COORDINATE, MAX_TEXT_CHARS, MAX_TEXT_HEIGHT, MAX_TEXT_SIZE, MAX_TILT, MIN_COORDINATE, TILT_STEP};

/// The longest quoted string, in bytes as written (the renderer's bound,
/// VT section 7.2).
pub(super) const MAX_STRING_BYTES: usize = regis::limits::MAX_STRING_BYTES;
/// The width of a character's display cell at the standard sizes, for
/// each unit of the size (VT table 7-3: size 0 and size 1 are 9 pixels
/// wide, size n is 9n).
const STANDARD_CELL_WIDTH: i32 = 9;
/// The height of a display cell at standard size 0, at size 1, and for
/// each unit of a larger size (VT table 7-3: 10, 20, and 15n).
const SIZE_0_HEIGHT: i32 = 10;
const SIZE_1_HEIGHT: i32 = 20;
const STANDARD_CELL_HEIGHT: i32 = 15;
/// The size a fresh drawing context starts at (VT table 1-2: standard
/// size 1).
const DEFAULT_SIZE: i64 = 1;
/// The height a height multiplier counts in: the stored cell's ten
/// pixels (VT section 7.6: "New height = option value × 10").
const HEIGHT_UNIT: i32 = 10;
/// The greatest size multiplier either way (VT section 7.7: "a width
/// value from 1 to 16").
const MAX_SIZE_MULTIPLIER: i64 = 16;
/// The directions a tilt turns to: eight, one each 45 degrees.
const TILT_DIRECTIONS: i64 = MAX_TILT / TILT_STEP;
/// The italic slants the manual maps every argument to (VT section 7.9).
const ITALICS: [i64; 5] = [0, 22, -22, 45, -45];
/// The quote that opens and closes a ReGIS string; one inside it is
/// doubled (VT section 1.3.2.3).
pub(super) const QUOTE: u8 = b'\'';
/// The printable ASCII a quoted string in alphabet 0 holds (2/0 to 7/14).
const PRINTABLE: core::ops::RangeInclusive<char> = ' '..='~';
/// The designators NeoTeletext's sets answer to (VT section 7.3, tables
/// 7-1 and 7-2; DEC-6669 item 1, DEC-7800): ASCII, and DEC Supplemental
/// Graphic, the right half of DEC Multinational.
const ASCII: &str = "(B";
const DEC_SUPPLEMENTAL: &str = ")%5";
/// The longest language tag (the link's bound).
const MAX_LANGUAGE_BYTES: usize = crate::limits::MAX_LANGUAGE_BYTES;

/// The members of `RegisTextOptions` (the schema's), for the nearest name.
const TEXT_OPTIONS: &[&str] = &[
    "size",
    "displayCell",
    "unitCell",
    "height",
    "sizeMultiplier",
    "characterPositioning",
    "stringTilt",
    "characterTilt",
    "italic",
    "pvSpacing",
    "characterSet",
    "language",
];

/// `RegisTextOptions` as read (VT chapter 7, table 7-4), each given or not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::host) struct TextOptions {
    size: Option<i64>,
    display_cell: Option<(i64, i64)>,
    unit_cell: Option<(i64, i64)>,
    height: Option<i64>,
    size_multiplier: Option<(i64, i64)>,
    character_positioning: Option<(i64, i64)>,
    string_tilt: Option<i64>,
    character_tilt: Option<i64>,
    italic: Option<i64>,
    pv_spacing: Option<String>,
    gl: Option<&'static str>,
    gr: Option<&'static str>,
    /// The language a string is written in, a tag of the engine's list.
    pub(in crate::host) language: Option<String>,
}

/// A pair of whole numbers `[a, b]`, each from `low` to `high`.
fn pair(value: &Value, path: &Path, low: i64, high: i64, bound: &str) -> Result<(i64, i64), Reply> {
    match json::list(value, path)? {
        [first, second] => Ok((json::integer(first, &path.item(0), low, high, bound)?, json::integer(second, &path.item(1), low, high, bound)?)),
        _ => Err(path.expected("a pair [x, y]", value)),
    }
}

impl TextOptions {
    /// Reads `RegisTextOptions` at `path`.
    ///
    /// # Errors
    /// The `TypeError` or `RangeError` of the first member the schema
    /// refuses.
    pub(in crate::host) fn read(value: &Value, path: &Path) -> Result<Self, Reply> {
        let mut fields = Fields::of(value, path)?;
        let cell = i64::from(MAX_CELL_SIDE);
        let mut options = Self::default();
        if let Some((value, at)) = fields.optional("size") {
            options.size = Some(json::integer(value, &at, 0, i64::from(MAX_TEXT_SIZE), "MAX_TEXT_SIZE")?);
        }
        if let Some((value, at)) = fields.optional("displayCell") {
            options.display_cell = Some(pair(value, &at, 0, cell, "MAX_CELL_SIDE")?);
        }
        if let Some((value, at)) = fields.optional("unitCell") {
            options.unit_cell = Some(pair(value, &at, 0, cell, "MAX_CELL_SIDE")?);
        }
        if let Some((value, at)) = fields.optional("height") {
            options.height = Some(json::integer(value, &at, 1, i64::from(MAX_TEXT_HEIGHT), "MAX_TEXT_HEIGHT")?);
        }
        if let Some((value, at)) = fields.optional("sizeMultiplier") {
            options.size_multiplier = Some(pair(value, &at, 1, MAX_SIZE_MULTIPLIER, "MAX_SIZE_MULTIPLIER")?);
        }
        if let Some((value, at)) = fields.optional("characterPositioning") {
            options.character_positioning = Some(pair(value, &at, i64::from(MIN_COORDINATE), i64::from(MAX_COORDINATE), "MAX_COORDINATE")?);
        }
        for (name, slot) in [("stringTilt", &mut options.string_tilt), ("characterTilt", &mut options.character_tilt)] {
            if let Some((value, at)) = fields.optional(name) {
                *slot = Some(json::integer(value, &at, MAX_TILT.saturating_neg(), MAX_TILT, "MAX_TILT")?);
            }
        }
        if let Some((value, at)) = fields.optional("italic") {
            let italic = json::integer(value, &at, TILT_STEP.saturating_neg(), TILT_STEP, "ITALIC")?;
            if !ITALICS.contains(&italic) {
                return Err(at.rule("ITALIC", &format!("{italic} is none of 0, ±22 and ±45, the slants VT section 7.9 maps every argument to")));
            }
            options.italic = Some(italic);
        }
        if let Some((value, at)) = fields.optional("pvSpacing") {
            let digits = json::text(value, &at)?;
            if digits.is_empty() || !digits.bytes().all(|digit| (b'0'..=b'7').contains(&digit)) || digits.len() > MAX_STRING_BYTES {
                return Err(at.expected("pixel-vector digits 0 to 7 (VT section 7.11)", value));
            }
            options.pv_spacing = Some(digits.to_owned());
        }
        if let Some((value, at)) = fields.optional("characterSet") {
            let mut sets = Fields::of(value, &at)?;
            if let Some((value, at)) = sets.optional("gl") {
                options.gl = Some(json::one_of(value, &at, &[ASCII])?);
            }
            if let Some((value, at)) = sets.optional("gr") {
                options.gr = Some(json::one_of(value, &at, &[ASCII, DEC_SUPPLEMENTAL])?);
            }
            sets.finish(&["gl", "gr"])?;
        }
        if let Some((value, at)) = fields.optional("language") {
            let tag = json::text(value, &at)?;
            if tag.len() > MAX_LANGUAGE_BYTES {
                return Err(at.range("MAX_LANGUAGE_BYTES", &format!("a language tag is at most {MAX_LANGUAGE_BYTES} bytes")));
            }
            options.language = Some(tag.to_owned());
        }
        fields.finish(TEXT_OPTIONS)?;
        // The string/character tilt option is one form, `D a,S n,D b`
        // (VT section 7.8.4): a character tilt comes with a string tilt
        // and a standard size.
        if options.character_tilt.is_some() && (options.string_tilt.is_none() || options.size.is_none()) {
            return Err(path.rule("CHARACTER_TILT", "characterTilt is written as T(D a,S n,D b), so stringTilt and size are given with it (VT section 7.8.4)"));
        }
        if options.language.is_some() && (options.gl.is_some() || options.gr.is_some()) {
            return Err(path.rule(
                "CHARACTER_SET",
                "characterSet selects alphabet 0's sets and language a provided set; give one (VT section 7.3; script-api.md section 6.7)",
            ));
        }
        Ok(options)
    }

    /// The options inside `T(…)`, in the order that lets each stand: a
    /// standard size sets both cells and the positioning, so it comes
    /// first (VT table 7-3), and the string/character tilt form carries
    /// its own size (VT section 7.8.4). Empty when none is given.
    fn inside(&self) -> Vec<String> {
        let mut parts = Vec::new();
        match (self.string_tilt, self.size, self.character_tilt) {
            (Some(string), Some(size), Some(character)) => parts.push(format!("D{string},S{size},D{character}")),
            (_, size, _) => {
                if let Some(size) = size {
                    parts.push(format!("S{size}"));
                }
            }
        }
        if let Some((width, height)) = self.display_cell {
            parts.push(format!("S[{width},{height}]"));
        }
        if let Some((width, height)) = self.unit_cell {
            parts.push(format!("U[{width},{height}]"));
        }
        if let Some(height) = self.height {
            parts.push(format!("H{height}"));
        }
        if let Some((width, height)) = self.size_multiplier {
            parts.push(format!("M[{width},{height}]"));
        }
        if let (Some(string), None) = (self.string_tilt, self.character_tilt) {
            parts.push(format!("D{string}"));
        }
        if let Some(italic) = self.italic {
            parts.push(format!("I{italic}"));
        }
        // VT section 7.3.1 and 7.3.2: T(A0(L"(B")) and T(A0(R")%5")).
        if let Some(gl) = self.gl {
            parts.push(format!("A0(L\"{gl}\")"));
        }
        if let Some(gr) = self.gr {
            parts.push(format!("A0(R\"{gr}\")"));
        }
        parts
    }

    /// Writes `T(…)` with these options and `write`, the temporary write
    /// controls' text (VT section 7.12), then the character positioning
    /// (VT section 7.4) and the PV spacing (VT section 7.11), which stand
    /// after the parenthesis. Nothing when nothing is given.
    pub(in crate::host) fn command(&self, write: Option<&[u8]>, out: &mut Vec<u8>) {
        let mut parts = self.inside();
        if let Some(write) = write {
            parts.insert(0, format!("W({})", String::from_utf8_lossy(write)));
        }
        if parts.is_empty() && self.character_positioning.is_none() && self.pv_spacing.is_none() {
            return;
        }
        out.push(b'T');
        if !parts.is_empty() {
            out.extend_from_slice(format!("({})", parts.join(",")).as_bytes());
        }
        if let Some((x, y)) = self.character_positioning {
            out.extend_from_slice(format!("[{x:+},{y:+}]").as_bytes());
        }
        if let Some(digits) = &self.pv_spacing {
            out.extend_from_slice(digits.as_bytes());
        }
    }

    /// The display cell, in pixels: the standard size's (VT table 7-3),
    /// then the display cell given (VT section 7.5.2), then the height
    /// multiplier's height (VT section 7.6).
    fn cell(&self) -> (i64, i64) {
        let size = self.size.unwrap_or(DEFAULT_SIZE);
        let mut width = i64::from(STANDARD_CELL_WIDTH).saturating_mul(size.max(1));
        let mut height = match size {
            0 => i64::from(SIZE_0_HEIGHT),
            1 => i64::from(SIZE_1_HEIGHT),
            _ => i64::from(STANDARD_CELL_HEIGHT).saturating_mul(size),
        };
        if let Some(cell) = self.display_cell {
            (width, height) = cell;
        }
        if let Some(multiplier) = self.height {
            height = i64::from(HEIGHT_UNIT).saturating_mul(multiplier);
        }
        (width, height)
    }

    /// The pixels `cells` characters take along the string and across
    /// it, as `{ width, height }` on the screen: each character moves the
    /// position by the character positioning given, or else by the
    /// display cell's width (VT section 7.4, table 7-3); turned by the
    /// string tilt to the nearest 45 degrees (VT section 7.8.3), a
    /// diagonal taking the square that holds both.
    pub(in crate::host) fn extent(&self, cells: i64) -> (i64, i64) {
        let (cell_width, cell_height) = self.cell();
        let (step_x, step_y) = self.character_positioning.unwrap_or((cell_width, 0));
        let along_x = step_x.saturating_mul(cells).saturating_abs();
        let along_y = step_y.saturating_mul(cells).saturating_abs();
        let width = along_x.max(if cells > 0 { cell_width } else { 0 });
        let height = cell_height.saturating_add(along_y);
        let eighths = self.string_tilt.unwrap_or(0).checked_div(TILT_STEP).unwrap_or(0).rem_euclid(TILT_DIRECTIONS);
        match eighths {
            0 | 4 => (width, height),
            2 | 6 => (height, width),
            _ => {
                let side = width.saturating_add(height);
                (side, side)
            }
        }
    }
}

/// The error for a string the provided sets cannot write.
fn text_fault(fault: &PictureTextError, text: &str) -> Reply {
    match fault {
        PictureTextError::TooLong { .. } => range("MAX_TEXT_CHARS", &format!("a string is at most {MAX_TEXT_CHARS} characters")),
        PictureTextError::Unshown { index } | PictureTextError::Forbidden { index } => {
            let character = text.chars().nth(*index).unwrap_or(char::REPLACEMENT_CHARACTER);
            Reply::Type(format!(
                "no provided character set of the language shows the character U+{:04X} of the string, at {index} (script-api.md section 6.7)",
                u32::from(character)
            ))
        }
        PictureTextError::UnknownLanguage(tag) => {
            Reply::Type(format!("'{tag}' is not a language the provided character sets write (script-api.md section 6.7)"))
        }
        _ => type_error("the string cannot be written as ReGIS text"),
    }
}

/// Whether `text` is written in alphabet 0 as it stands: printable ASCII
/// and no language named.
fn plain(text: &str, language: Option<&str>) -> bool {
    language.is_none() && text.chars().all(|character| PRINTABLE.contains(&character))
}

/// `text` as ReGIS strings, and the character cells it advances.
///
/// `language` is the tag a call names; with none, printable ASCII is
/// written in alphabet 0 and anything else in the provided sets of
/// `own`, the context's language, or of Latin English when the engine
/// has no set for that, as a page's is.
///
/// # Errors
/// A `RangeError` for text in the provided sets past `MAX_TEXT_CHARS`;
/// a `TypeError` for a language the engine does not write, or a
/// character none of its sets shows.
pub(in crate::host) fn written(text: &str, language: Option<&str>, own: &str) -> Result<(Vec<u8>, i64), Reply> {
    if plain(text, language) {
        // Printable ASCII in alphabet 0 never becomes picture text, so the
        // engine's run of picture text (`MAX_TEXT_CHARS`) does not bind it
        // (TODO-8119 option 2, limits audit R-8): it is written as quoted
        // strings each within `MAX_STRING_BYTES`, the receiver's string
        // (VT section 7.2), which one text command draws one after
        // another, so that only the call's own bound (`MAX_HOST_BYTES`)
        // and the drawing's contents bound how long it is.
        let mut bytes = Vec::with_capacity(text.len().saturating_add(2));
        quoted_strings(text.as_bytes(), &mut bytes);
        let cells = i64::try_from(text.len()).unwrap_or(i64::MAX);
        return Ok((bytes, cells));
    }
    provided(text, language.unwrap_or(""), own)
}

/// Appends `codes`, printable ASCII, as quoted strings of a text command,
/// each within `MAX_STRING_BYTES` with its quotes doubled (VT section
/// 1.3.2.3: a quote inside the string is doubled, so that no text can end
/// the string it is in), a space between two so that the second's
/// opening quote is not read as a doubled quote of the first.
fn quoted_strings(codes: &[u8], out: &mut Vec<u8>) {
    let mut length = 0_usize;
    out.push(QUOTE);
    for &code in codes {
        let width = if code == QUOTE { 2 } else { 1 };
        if length.saturating_add(width) > MAX_STRING_BYTES {
            out.extend_from_slice(&[QUOTE, b' ', QUOTE]);
            length = 0;
        }
        out.push(code);
        if code == QUOTE {
            out.push(code);
        }
        length = length.saturating_add(width);
    }
    out.push(QUOTE);
}

/// `text` in NeoTeletext's provided sets (alphabets 100 to 154), and the
/// character cells it advances: in the language `named`, or with none
/// (empty) in `own`'s, or in Latin English's when the engine has no set
/// for that. The components of section 8 write all their text so, which
/// keeps them drawn alike whatever their text holds.
///
/// The string is encoded whole when the sets hold all of it, the only
/// way a right-to-left run is put in visual order across it. Otherwise
/// each stretch the sets hold is encoded as before, and each stretch of
/// printable ASCII they do not hold is written in alphabet 0 (section
/// 6.5, "Text": a string of printable ASCII is drawn in alphabet 0;
/// TODO-7833): a teletext national option gives some of ASCII's places
/// to its own letters, English's `{ } [ ] \ | ~ ^` among them (EN 300 706
/// table 36), which alphabet 0 always holds.
///
/// # Errors
/// As [`written`]'s; a character neither the sets nor alphabet 0 hold is
/// a `TypeError` naming it.
pub(in crate::host) fn provided(text: &str, named: &str, own: &str) -> Result<(Vec<u8>, i64), Reply> {
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(range("MAX_TEXT_CHARS", &format!("a string is at most {MAX_TEXT_CHARS} characters")));
    }
    let known = |tag: &str| neoteletext_core::charset::language::language(tag).is_some();
    let language = if named.is_empty() {
        known(own).then_some(own)
    } else if known(named) {
        Some(named)
    } else {
        return Err(Reply::Type(format!("'{named}' is not a language the provided character sets write (script-api.md section 6.7)")));
    };
    let encode = |part: &str| picture_text::stretches(part, language, false);
    let mut bytes = Vec::new();
    let mut cells = 0_u32;
    // Writes `part` in the sets and gives the cells it advances.
    let in_sets = |part: &str, bytes: &mut Vec<u8>| -> Result<u32, Reply> {
        let stretches = encode(part).map_err(|fault| text_fault(&fault, part))?;
        picture_text::regis(&stretches, bytes).map_err(|fault| text_fault(&fault, part))?;
        Ok(picture_text::measure(&stretches).cells)
    };
    match encode(text) {
        Ok(_) => cells = in_sets(text, &mut bytes)?,
        Err(PictureTextError::Unshown { .. }) => {
            // Which of the string's characters the sets do not show, each
            // asked once: at most the string's own length of characters.
            let mut asked: Vec<(char, bool)> = Vec::new();
            let mut part = String::new();
            let mut ascii: Vec<u8> = Vec::new();
            for (index, character) in text.chars().enumerate() {
                let shown = if let Some(&(_, shown)) = asked.iter().find(|(known, _)| *known == character) {
                    shown
                } else {
                    let shown = !matches!(encode(character.encode_utf8(&mut [0; 4])), Err(PictureTextError::Unshown { .. }));
                    asked.push((character, shown));
                    shown
                };
                if shown {
                    cells = cells.saturating_add(u32::try_from(ascii.len()).unwrap_or(u32::MAX));
                    in_alphabet_zero(&ascii, &mut bytes);
                    ascii.clear();
                    part.push(character);
                } else if let Some(code) = alphabet_zero_code(character) {
                    if !part.is_empty() {
                        cells = cells.saturating_add(in_sets(&part, &mut bytes)?);
                        part.clear();
                    }
                    ascii.push(code);
                } else {
                    return Err(text_fault(&PictureTextError::Unshown { index }, text));
                }
            }
            if !part.is_empty() {
                cells = cells.saturating_add(in_sets(&part, &mut bytes)?);
            }
            cells = cells.saturating_add(u32::try_from(ascii.len()).unwrap_or(u32::MAX));
            in_alphabet_zero(&ascii, &mut bytes);
        }
        Err(fault) => return Err(text_fault(&fault, text)),
    }
    Ok((bytes, i64::from(cells)))
}

/// A character of printable ASCII but the space, which every provided set
/// holds, as alphabet 0 writes it (VT section 7.3.1, table 7-1: ASCII in
/// GL).
fn alphabet_zero_code(character: char) -> Option<u8> {
    matches!(character, '!'..='~').then(|| u8::try_from(character).ok()).flatten()
}

/// The text command letter, which the strings after it follow (VT
/// section 7.1).
const TEXT_COMMAND: u8 = b'T';
/// The quote `picture_text::regis` writes its strings in; this module's
/// own are [`QUOTE`] (VT section 1.3.2.3 allows either).
const DOUBLE_QUOTE: u8 = b'"';
/// The temporary overlay write control `picture_text::regis` gives the
/// text command that writes a mark over its letter.
const OVERLAY_OPTION: &[u8] = b"(W(V))";
/// The writing style's overlay letter (VT section 3.5).
const OVERLAY_STYLE: &[u8] = b"V";

/// `written`, text in one or more text commands, with the temporary write
/// controls `controls` (written without `W(` and `)`) in every one of
/// them. A text command's own write controls last only to its end (VT
/// section 7.12; script-api.md section 6.5: "as the `write` option of P,
/// V, C, T or F, until that command's end"), and text outside printable
/// ASCII is written as several text commands, one for each alphabet
/// (TODO-7956 item 3). The command that writes a mark over its letter
/// keeps its overlay style last, which wins, since a second temporary
/// write option would end the first ("Another temporary write control
/// option").
pub(in crate::host) fn with_write(written: &[u8], controls: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(written.len().saturating_add(controls.len()));
    let mut quote = None;
    let mut rest = written;
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        out.push(byte);
        match quote {
            // A doubled quote closes the string and opens it again.
            Some(open) if byte == open => quote = None,
            None if byte == QUOTE || byte == DOUBLE_QUOTE => quote = Some(byte),
            None if byte == TEXT_COMMAND => {
                out.extend_from_slice(b"(W(");
                out.extend_from_slice(controls);
                if let Some(after) = rest.strip_prefix(OVERLAY_OPTION) {
                    out.push(b',');
                    out.extend_from_slice(OVERLAY_STYLE);
                    out.extend_from_slice(b"))");
                    rest = after;
                } else if let Some(after) = rest.strip_prefix(b"(") {
                    out.extend_from_slice(b"),");
                    rest = after;
                } else {
                    out.extend_from_slice(b"))");
                }
            }
            // Inside a string, or a byte of a command between them.
            Some(_) | None => {}
        }
    }
    out
}

/// The text command selecting alphabet 0 (VT section 7.3), written after
/// the strings as `picture_text::regis` writes it after its own: it ends
/// the last string, whose closing quote could otherwise be the first of a
/// doubled one, so that the receiver draws it then, and leaves alphabet 0
/// selected.
const SELECT_ALPHABET_ZERO: &[u8] = b"T(A0)";
/// Appends `codes`, printable ASCII, as a text command in alphabet 0,
/// which is selected between strings (a fresh drawing context selects
/// it, `picture_text::regis` ends with it, and the raw escape may not
/// select another): the codes as quoted strings, each within
/// `MAX_STRING_BYTES`, then `T(A0)`.
fn in_alphabet_zero(codes: &[u8], out: &mut Vec<u8>) {
    if codes.is_empty() {
        return;
    }
    out.push(TEXT_COMMAND);
    quoted_strings(codes, out);
    out.extend_from_slice(SELECT_ALPHABET_ZERO);
}

/// The pixels of the 960 by 540 screen `text` takes along the string,
/// with `options`, a `RegisTextOptions` document (none for the
/// defaults), and in `language` when the options name none: what
/// operation 212 (`RG_MEASURE`) gives as its width, for the text tools of
/// script-api.md section 3.10 (operation 401, `TEXT_MEASURE`, and 402,
/// `TEXT_WRAP`). The options' path names them in an error.
///
/// # Errors
/// The options' `TypeError` or `RangeError`, or [`written`]'s.
pub(crate) fn measure_width(text: &str, options: Option<(&Value, Path)>, language: &str) -> Result<i64, Reply> {
    let options = match options {
        Some((options, path)) => TextOptions::read(options, &path)?,
        None => TextOptions::default(),
    };
    measure(text, &options, language).map(|(width, _)| width)
}

/// The pixels `text` takes, `(width, height)`, as [`measure_width`]
/// says.
///
/// # Errors
/// As [`written`]'s.
pub(in crate::host) fn measure(text: &str, options: &TextOptions, language: &str) -> Result<(i64, i64), Reply> {
    let (_, cells) = written(text, options.language.as_deref(), language)?;
    Ok(options.extent(cells))
}
