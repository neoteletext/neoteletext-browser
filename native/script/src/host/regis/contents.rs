//! The contents encoder (script-api.md sections 6.5 to 6.9; TODO-7734
//! step 2): a strict JSON `RegisContents` or `RegisScreenContents`
//! (neoteletext-common `api/schemas/nt-regis.schema.json`) written as
//! ReGIS text, each typed command as the manual writes it, ReGIS text
//! from the `regis` template as it stands (DEC-7818), and raw text behind
//! the `;` that puts the receiver at command level (section 6.12).
//!
//! The encoder writes; it does not judge what text holds. Every encoding
//! is then read back whole by the renderer's own reader, with each
//! macrograph call expanded as the receiver expands it ([`super::check`]),
//! which refuses what the rules of sections 6.5 and 6.12 refuse and
//! finds an unbalanced position stack.
//!
//! Coordinates are the manual's (VT section 4.1): a number is absolute and
//! never negative ("There is no valid way to specify an absolute negative
//! address", VT section 2.1.2), a string `"+n"` or `"-n"` is relative and
//! written as given, and null leaves that part where it is (VT section
//! 4.1.3). Whole numbers only (DEC-7834 item 28).

use super::super::Reply;
use super::text::{self, TextOptions};
use crate::json::{self, Fields, Path, Value};
use crate::limits::regis::{MAX_COORDINATE, MAX_PATTERN_MULTIPLIER, MAX_STANDARD_PATTERN};

/// What a piece of an encoding is: the host's own writing of a typed
/// command, ReGIS text from the template, or a raw fragment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Typed,
    Text,
    Raw,
}

/// One piece of an encoding, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Piece {
    pub(super) kind: Kind,
    pub(super) bytes: Vec<u8>,
}

/// Where contents are written: a drawing's contents, the base's stream
/// (section 6.2) or a macrograph's body (section 6.8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Drawing,
    Base,
    Macrograph,
}

/// What the encoder needs of the host.
pub(super) struct Setting<'a> {
    pub(super) place: Place,
    /// The macrograph letter of an id of the calling context, if it names
    /// one (section 6.8).
    pub(super) letter: &'a dyn Fn(&str) -> Option<u8>,
    /// The context's language, for text with a character outside
    /// printable ASCII and no language named.
    pub(super) language: &'a str,
}

/// The resynchronisation command written before a raw fragment, so that
/// the receiver reads it from command level (section 6.12; VT section
/// 1.3.1).
const RESYNCHRONISATION: u8 = b';';
/// The greatest number a relative coordinate's digits may give: a move
/// across the whole signed range (VT section 4.1.2).
pub(super) const MAX_RELATIVE: i64 = 2 * MAX_COORDINATE as i64 + 1;
/// A binary pattern's length, 2 to 8 bits (VT section 3.2.2).
const BINARY_PATTERN_BITS: core::ops::RangeInclusive<usize> = 2..=8;
/// The highest plane mask: four planes (VT section 3.4, table 3-3).
const MAX_PLANE_SELECT: i64 = 15;
/// The highest output-map location (VT section 2.4, table 2-3).
pub(super) const MAX_LOCATION: i64 = 15;
/// The hue circle and the percentages of the HLS system (VT section
/// 2.4.4.2).
pub(super) const MAX_HUE: i64 = 360;
pub(super) const MAX_PERCENT: i64 = 100;
/// The greatest arc either way, in degrees (VT section 6.3).
const MAX_ARC: i64 = 360;
/// The RGB system's letters (VT section 2.4.4.1).
pub(super) const COLOUR_LETTERS: &[&str] = &["D", "R", "G", "B", "C", "Y", "M", "W"];

/// The commands' keys, for the nearest name.
const COMMANDS: &[&str] = &["position", "vector", "curve", "text", "textOptions", "textControls", "fill", "call", "raw", "write", "screen", "regisText"];
/// The write controls' members (VT table 3-6), in the order written.
const WRITE_CONTROLS: &[&str] =
    &["writingStyle", "planeSelect", "foregroundIntensity", "pattern", "patternMultiplication", "negativePattern", "shading", "pvMultiplication"];

/// Writes text to bytes, which cannot fail.
fn put(out: &mut Vec<u8>, text: core::fmt::Arguments<'_>) {
    use std::io::Write as _;
    let _ = out.write_fmt(text);
}

/// One coordinate (`RegisCoordinate`): its text.
fn coordinate(value: &Value, path: &Path) -> Result<String, Reply> {
    match value {
        Value::Number(number) => {
            if *number < 0.0 {
                return Err(path.range(
                    "ABSOLUTE_COORDINATE",
                    &format!(
                        "{number} is negative: \"There is no valid way to specify an absolute negative address\" (VT section 2.1.2); write a relative \"-n\" instead"
                    ),
                ));
            }
            Ok(json::integer(value, path, 0, i64::from(MAX_COORDINATE), "MAX_COORDINATE")?.to_string())
        }
        Value::Text(text) => {
            let digits = text.strip_prefix('+').or_else(|| text.strip_prefix('-')).unwrap_or("");
            let magnitude = (!digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_digit())).then(|| digits.parse::<i64>().ok()).flatten();
            match magnitude {
                Some(magnitude) if magnitude <= MAX_RELATIVE => Ok(text.clone()),
                Some(_) => Err(path.range("MAX_COORDINATE", &format!("{text} moves past the signed 16-bit range (VT section 4.1.2)"))),
                None => Err(path.expected("a whole number, or a relative \"+n\" or \"-n\" (VT section 4.1)", value)),
            }
        }
        other => Err(path.expected("a whole number, or a relative \"+n\" or \"-n\" (VT section 4.1)", other)),
    }
}

/// An extent `[x, y]` (`RegisExtent`, VT sections 1.3.2.2 and 4.1): `[x,y]`,
/// `[x]`, `[,y]` or `[]`.
fn extent(value: &Value, path: &Path, out: &mut Vec<u8>) -> Result<(), Reply> {
    let [x, y] = json::list(value, path)? else { return Err(path.expected("an extent [x, y]", value)) };
    let part = |value: &Value, at: Path| if *value == Value::Null { Ok(None) } else { coordinate(value, &at).map(Some) };
    let (x, y) = (part(x, path.item(0))?, part(y, path.item(1))?);
    out.push(b'[');
    match (x, y) {
        (Some(x), Some(y)) => put(out, format_args!("{x},{y}")),
        (Some(x), None) => out.extend_from_slice(x.as_bytes()),
        (None, Some(y)) => put(out, format_args!(",{y}")),
        (None, None) => {}
    }
    out.push(b']');
    Ok(())
}

/// Pixel-vector digits (`RegisPixelVectors`, VT section 4.1.4).
fn pixel_vectors(value: &Value, path: &Path, out: &mut Vec<u8>) -> Result<(), Reply> {
    let mut fields = Fields::of(value, path)?;
    let (digits, at) = fields.required("pixelVectors")?;
    let digits_text = json::text(digits, &at)?;
    if digits_text.is_empty() || !digits_text.bytes().all(|digit| (b'0'..=b'7').contains(&digit)) {
        return Err(at.expected("digits 0 to 7 (VT section 1.11)", digits));
    }
    fields.finish(&["pixelVectors"])?;
    out.extend_from_slice(digits_text.as_bytes());
    Ok(())
}

/// The steps of P or V (`RegisStep`): extents, pixel vectors and the
/// position stack's options (VT sections 4.2 and 5.4).
fn steps(value: &Value, path: &Path, out: &mut Vec<u8>) -> Result<(), Reply> {
    let items = json::list(value, path)?;
    if items.is_empty() {
        return Err(path.expected("at least one step", value));
    }
    for (index, item) in items.iter().enumerate() {
        let at = path.item(index);
        match item {
            Value::List(_) => extent(item, &at, out)?,
            Value::Object(_) if item.member("pixelVectors").is_some() => pixel_vectors(item, &at, out)?,
            Value::Object(_) if item.member("begin").is_some() => {
                let mut fields = Fields::of(item, &at)?;
                let (begin, begin_at) = fields.required("begin")?;
                let letter = match json::one_of(begin, &begin_at, &["bounded", "unbounded"])? {
                    "bounded" => "(B)",
                    _ => "(S)",
                };
                fields.finish(&["begin"])?;
                out.extend_from_slice(letter.as_bytes());
            }
            Value::Object(_) => {
                let mut fields = Fields::of(item, &at)?;
                let (end, end_at) = fields.required("end")?;
                if end != &Value::Bool(true) {
                    return Err(end_at.expected("true", end));
                }
                fields.finish(&["end", "begin", "pixelVectors"])?;
                out.extend_from_slice(b"(E)");
            }
            other => return Err(at.expected("an extent, { pixelVectors }, { begin } or { end: true }", other)),
        }
    }
    Ok(())
}

/// A colour specifier (`RegisColorSpecifier`) or a location: `n`, `(R)` or
/// `(H…L…S…)` (VT sections 2.4.4, 2.5 and 3.3).
fn intensity(value: &Value, path: &Path, out: &mut Vec<u8>) -> Result<(), Reply> {
    match value {
        Value::Number(_) => {
            let location = json::integer(value, path, 0, MAX_LOCATION, "REGIS_COLOURS")?;
            put(out, format_args!("{location}"));
        }
        Value::Text(_) => {
            let letter = json::one_of(value, path, COLOUR_LETTERS)?;
            put(out, format_args!("({letter})"));
        }
        _ => {
            let (hue, lightness, saturation) = hls(value, path)?;
            put(out, format_args!("(H{hue}L{lightness}S{saturation})"));
        }
    }
    Ok(())
}

/// An HLS colour `{ h, l, s }` (VT section 2.4.4.2: hue 0 to 360 with 0
/// blue, lightness and saturation 0 to 100 per cent).
pub(super) fn hls(value: &Value, path: &Path) -> Result<(i64, i64, i64), Reply> {
    let mut fields = Fields::of(value, path)?;
    let (hue, at) = fields.required("h")?;
    let hue = json::integer(hue, &at, 0, MAX_HUE, "MAX_HUE")?;
    let (lightness, at) = fields.required("l")?;
    let lightness = json::integer(lightness, &at, 0, MAX_PERCENT, "MAX_PERCENT")?;
    let (saturation, at) = fields.required("s")?;
    let saturation = json::integer(saturation, &at, 0, MAX_PERCENT, "MAX_PERCENT")?;
    fields.finish(&["h", "l", "s"])?;
    Ok((hue, lightness, saturation))
}

/// The RGB system's letters as HLS, in the order of [`COLOUR_LETTERS`]
/// (VT section 2.4.4.1, with the hue circle of VT section 2.4.4.2: 0
/// blue, 120 red, 240 green), at full saturation; D dark and W white have
/// none. The prelude's `LETTERS` table is the same.
const LETTER_HLS: [[i64; 3]; 8] = [
    [0, 0, 0],
    [120, LETTER_LIGHTNESS, MAX_PERCENT],
    [240, LETTER_LIGHTNESS, MAX_PERCENT],
    [0, LETTER_LIGHTNESS, MAX_PERCENT],
    [300, LETTER_LIGHTNESS, MAX_PERCENT],
    [180, LETTER_LIGHTNESS, MAX_PERCENT],
    [60, LETTER_LIGHTNESS, MAX_PERCENT],
    [0, MAX_PERCENT, 0],
];
/// The lightness of a fully saturated colour, halfway between black and
/// white (VT section 2.4.4.2's HLS double cone).
const LETTER_LIGHTNESS: i64 = MAX_PERCENT / 2;
const _: () = assert!(LETTER_HLS.len() == COLOUR_LETTERS.len());

/// A colour of the output map (`RegisColor`) as hue, lightness and
/// saturation: a letter as [`LETTER_HLS`] gives it, lightness alone as a
/// grey (VT section 2.4.3), for a colour animation to pass between.
pub(super) fn output_map_hls(value: &Value, path: &Path) -> Result<[i64; 3], Reply> {
    // The same reading `S(M n(…))` is written from, so that the same
    // colours are taken and refused.
    output_map_colour(value, path)?;
    match value {
        Value::Text(_) => {
            let letter = json::one_of(value, path, COLOUR_LETTERS)?;
            Ok(COLOUR_LETTERS.iter().position(|known| *known == letter).and_then(|index| LETTER_HLS.get(index)).copied().unwrap_or([0; 3]))
        }
        Value::Object(members) if members.len() == 1 && value.member("l").is_some() => {
            let (lightness, at) = Fields::of(value, path)?.required("l")?;
            Ok([0, json::integer(lightness, &at, 0, MAX_PERCENT, "MAX_PERCENT")?, 0])
        }
        _ => {
            let (hue, lightness, saturation) = hls(value, path)?;
            Ok([hue, lightness, saturation])
        }
    }
}

/// A colour of the output map (`RegisColor`) as `S(M n(…))` writes it:
/// HLS, an RGB letter, or lightness alone (VT sections 2.4.3 and 2.4.4).
pub(super) fn output_map_colour(value: &Value, path: &Path) -> Result<String, Reply> {
    match value {
        Value::Text(_) => Ok(format!("({})", json::one_of(value, path, COLOUR_LETTERS)?)),
        Value::Object(members) if members.len() == 1 && value.member("l").is_some() => {
            let mut fields = Fields::of(value, path)?;
            let (lightness, at) = fields.required("l")?;
            let lightness = json::integer(lightness, &at, 0, MAX_PERCENT, "MAX_PERCENT")?;
            fields.finish(&["l"])?;
            Ok(format!("(L{lightness})"))
        }
        _ => {
            let (hue, lightness, saturation) = hls(value, path)?;
            Ok(format!("(H{hue}L{lightness}S{saturation})"))
        }
    }
}

/// A shading character, quoted (VT section 3.7.3).
fn shading_character(value: &Value, path: &Path, out: &mut Vec<u8>) -> Result<(), Reply> {
    let character = json::text(value, path)?;
    let mut characters = character.chars();
    let (Some(only), None) = (characters.next(), characters.next()) else { return Err(path.expected("one character", value)) };
    if !(' '..='~').contains(&only) {
        return Err(path.expected("one printable ASCII character of alphabet 0 (VT section 3.7.3)", value));
    }
    out.push(b'\'');
    if only == '\'' {
        out.push(b'\'');
    }
    put(out, format_args!("{only}'"));
    Ok(())
}

/// Shading (`RegisShading`, VT sections 3.7.1 to 3.7.3, table 3-6). The
/// character's horizontal reference line is written `[,y]` (DEC-7834 item
/// 39).
fn shading(value: &Value, path: &Path, out: &mut Vec<u8>) -> Result<(), Reply> {
    if let Value::Bool(on) = value {
        put(out, format_args!("S{}", u8::from(*on)));
        return Ok(());
    }
    let mut fields = Fields::of(value, path)?;
    out.push(b'S');
    match fields.optional("character") {
        Some((character, at)) => shading_character(character, &at, out)?,
        None => out.push(b'1'),
    }
    if let Some((to_y, at)) = fields.optional("toY") {
        put(out, format_args!("[,{}]", coordinate(to_y, &at)?));
    } else if let Some((to_x, at)) = fields.optional("toX") {
        put(out, format_args!("(X)[{}]", coordinate(to_x, &at)?));
    } else if !fields.has("character") {
        return Err(path.expected("true, false, { toY }, { toX } or { character } (VT section 3.7)", value));
    }
    fields.finish(&["toY", "toX", "character"])
}

/// The write controls (`RegisWriteControls`, VT chapter 3), without the
/// `W(` and `)`, in one fixed order whatever the order of the members,
/// so that equal controls are always the same text: writing style, plane
/// select, foreground intensity, pattern and its multiplication, negative
/// pattern, shading, PV multiplication.
pub(super) fn write_controls(value: &Value, path: &Path) -> Result<Vec<u8>, Reply> {
    let mut fields = Fields::of(value, path)?;
    let mut parts: Vec<Vec<u8>> = Vec::new();
    if let Some((style, at)) = fields.optional("writingStyle") {
        let letter = match json::one_of(style, &at, &["overlay", "replace", "complement", "erase"])? {
            "overlay" => "V",
            "replace" => "R",
            "complement" => "C",
            _ => "E",
        };
        parts.push(letter.as_bytes().to_vec());
    }
    if let Some((planes, at)) = fields.optional("planeSelect") {
        parts.push(format!("F{}", json::integer(planes, &at, 0, MAX_PLANE_SELECT, "PLANE_SELECT")?).into_bytes());
    }
    if let Some((foreground, at)) = fields.optional("foregroundIntensity") {
        let mut part = vec![b'I'];
        intensity(foreground, &at, &mut part)?;
        parts.push(part);
    }
    let pattern = fields.optional("pattern");
    let multiplication = fields.optional("patternMultiplication");
    if pattern.is_some() || multiplication.is_some() {
        let mut part = vec![b'P'];
        if let Some((pattern, at)) = pattern {
            match pattern {
                Value::Text(bits) => {
                    if !BINARY_PATTERN_BITS.contains(&bits.len()) || !bits.bytes().all(|bit| bit == b'0' || bit == b'1') {
                        return Err(at.expected("a binary pattern of 2 to 8 bits (VT section 3.2.2)", pattern));
                    }
                    part.extend_from_slice(bits.as_bytes());
                }
                _ => put(&mut part, format_args!("{}", json::integer(pattern, &at, 0, MAX_STANDARD_PATTERN, "STANDARD_PATTERN")?)),
            }
        }
        if let Some((multiplier, at)) = multiplication {
            put(&mut part, format_args!("(M{})", json::integer(multiplier, &at, 1, i64::from(MAX_PATTERN_MULTIPLIER), "MAX_PATTERN_MULTIPLIER")?));
        }
        parts.push(part);
    }
    if let Some((negative, at)) = fields.optional("negativePattern") {
        parts.push(format!("N{}", u8::from(json::boolean(negative, &at)?)).into_bytes());
    }
    if let Some((shade, at)) = fields.optional("shading") {
        let mut part = Vec::new();
        shading(shade, &at, &mut part)?;
        parts.push(part);
    }
    if let Some((multiplier, at)) = fields.optional("pvMultiplication") {
        parts.push(format!("M{}", json::integer(multiplier, &at, 0, i64::from(MAX_COORDINATE), "MAX_COORDINATE")?).into_bytes());
    }
    fields.finish(WRITE_CONTROLS)?;
    Ok(parts.join(&b","[..]))
}

/// A command's temporary write controls, `(W(…))`, when given (VT
/// sections 5.5, 6.5 and 7.12).
fn temporary_write(fields: &mut Fields<'_>, out: &mut Vec<u8>) -> Result<(), Reply> {
    if let Some((write, at)) = fields.optional("write") {
        let controls = write_controls(write, &at)?;
        out.extend_from_slice(b"(W(");
        out.extend_from_slice(&controls);
        out.extend_from_slice(b"))");
    }
    Ok(())
}

/// One curve (`RegisCurve`, VT chapter 6) as one C command, with the
/// temporary write controls `write`. Each curve is its own C because the
/// arc option "stays in effect until you enter a new command" (VT
/// section 6.3.1): a circle after an arc in the same C would be read as
/// an arc.
fn curve(value: &Value, path: &Path, write: &[u8], out: &mut Vec<u8>) -> Result<(), Reply> {
    let mut fields = Fields::of(value, path)?;
    out.push(b'C');
    out.extend_from_slice(write);
    if let Some((circle, at)) = fields.optional("circle") {
        let mut circle_fields = Fields::of(circle, &at)?;
        if let Some((through, through_at)) = circle_fields.optional("through") {
            extent(through, &through_at, out)?;
        } else {
            let (center, center_at) = circle_fields.required("center")?;
            out.extend_from_slice(b"(C)");
            extent(center, &center_at, out)?;
        }
        circle_fields.finish(&["through", "center"])?;
        return fields.finish(&["circle"]);
    }
    if let Some((arc, at)) = fields.optional("arc") {
        let degrees = json::integer(arc, &at, MAX_ARC.saturating_neg(), MAX_ARC, "MAX_ARC")?;
        if let Some((start, start_at)) = fields.optional("start") {
            put(out, format_args!("(A{degrees})"));
            extent(start, &start_at, out)?;
        } else {
            let (center, center_at) = fields.required("center")?;
            put(out, format_args!("(A{degrees}C)"));
            extent(center, &center_at, out)?;
        }
        return fields.finish(&["arc", "start", "center"]);
    }
    let (points, at, option) = if let Some((points, at)) = fields.optional("open") {
        (points, at, "(S)")
    } else if let Some((points, at)) = fields.optional("closed") {
        (points, at, "(B)")
    } else {
        fields.finish(&["circle", "arc", "start", "center", "open", "closed"])?;
        return Err(path.expected("a curve: { circle }, { arc, start }, { arc, center }, { open } or { closed } (VT chapter 6)", value));
    };
    let items = json::list(points, &at)?;
    if items.is_empty() {
        return Err(at.expected("at least one position", points));
    }
    out.extend_from_slice(option.as_bytes());
    for (index, item) in items.iter().enumerate() {
        extent(item, &at.item(index), out)?;
    }
    out.extend_from_slice(b"(E)");
    fields.finish(&["open", "closed"])
}

/// The encoder of one contents document.
struct Encoder<'a, 'b> {
    setting: &'a Setting<'b>,
    pieces: Vec<Piece>,
    /// The host's writing since the last text or raw piece.
    written: Vec<u8>,
}

impl Encoder<'_, '_> {
    /// The typed piece being written.
    const fn typed(&mut self) -> &mut Vec<u8> {
        &mut self.written
    }

    /// Ends the typed piece being written, if any, and adds `piece`.
    fn push(&mut self, piece: Option<Piece>) {
        if !self.written.is_empty() {
            self.pieces.push(Piece { kind: Kind::Typed, bytes: core::mem::take(&mut self.written) });
        }
        self.pieces.extend(piece);
    }

    /// A macrograph call, `@x` (VT section 9.3).
    fn call(&mut self, value: &Value, path: &Path) -> Result<(), Reply> {
        let id = json::text(value, path)?;
        let letter =
            (self.setting.letter)(id).ok_or_else(|| path.type_error(&format!("{id:?} names no macrograph of this context (section 6.8; DEC-7713 item 5)")))?;
        let out = self.typed();
        out.push(b'@');
        out.push(letter);
        Ok(())
    }

    /// `RegisText` (`{ regisText }`, with `letter` when it is a
    /// macrograph's call): the text as it stands (DEC-7818).
    fn text_piece(&mut self, value: &Value, path: &Path) -> Result<(), Reply> {
        let mut fields = Fields::of(value, path)?;
        let (text, at) = fields.required("regisText")?;
        let text = json::text(text, &at)?;
        if let Some((letter, letter_at)) = fields.optional("letter") {
            json::text(letter, &letter_at)?;
        }
        fields.finish(&["regisText", "letter"])?;
        if let Some((index, character)) = text.chars().enumerate().find(|(_, character)| !(' '..='~').contains(character)) {
            return Err(at.type_error(&format!(
                "ReGIS text is printable ASCII (section 6.12 rule 2), and the character U+{:04X} at {index} is not; text in other scripts is {{ text, options: {{ language }} }}",
                u32::from(character)
            )));
        }
        self.push(Some(Piece { kind: Kind::Text, bytes: text.as_bytes().to_vec() }));
        Ok(())
    }

    /// One command of a fill's body (`RegisFillCommand`, VT chapter 11).
    fn fill_command(&mut self, value: &Value, path: &Path) -> Result<(), Reply> {
        let fields = Fields::of(value, path)?;
        if !["position", "vector", "curve", "call", "write"].iter().any(|key| fields.has(key)) {
            return Err(path.type_error("a fill holds P, V, C, W and a macrograph call (VT chapter 11; section 6.9)"));
        }
        self.command(value, path, true)
    }

    /// One typed command (`RegisCommand`, or on the base
    /// `RegisScreenCommand`).
    #[expect(clippy::too_many_lines, reason = "one arm for each command of VT table 1-1, in the schema's order")]
    fn command(&mut self, value: &Value, path: &Path, in_fill: bool) -> Result<(), Reply> {
        let mut fields = Fields::of(value, path)?;
        if let Some((step_list, at)) = fields.optional("position") {
            let mut out = vec![b'P'];
            if let Some((write, write_at)) = fields.optional("write") {
                // Only PV multiplication affects a move (VT section
                // 1.3.2.1; REVIEW-REQ-7784 R4).
                let mut write_fields = Fields::of(write, &write_at)?;
                if let Some((multiplier, multiplier_at)) = write_fields.optional("pvMultiplication") {
                    put(&mut out, format_args!("(W(M{}))", json::integer(multiplier, &multiplier_at, 0, i64::from(MAX_COORDINATE), "MAX_COORDINATE")?));
                }
                write_fields.finish(&["pvMultiplication"])?;
            }
            steps(step_list, &at, &mut out)?;
            fields.finish(&["position", "write"])?;
            self.typed().extend_from_slice(&out);
        } else if let Some((step_list, at)) = fields.optional("vector") {
            let mut out = vec![b'V'];
            temporary_write(&mut fields, &mut out)?;
            steps(step_list, &at, &mut out)?;
            fields.finish(&["vector", "write"])?;
            self.typed().extend_from_slice(&out);
        } else if let Some((curves, at)) = fields.optional("curve") {
            let mut write = Vec::new();
            temporary_write(&mut fields, &mut write)?;
            let mut out = Vec::new();
            match curves {
                Value::List(items) => {
                    if items.is_empty() {
                        return Err(at.expected("at least one curve", curves));
                    }
                    for (index, item) in items.iter().enumerate() {
                        curve(item, &at.item(index), &write, &mut out)?;
                    }
                }
                _ => curve(curves, &at, &write, &mut out)?,
            }
            fields.finish(&["curve", "write"])?;
            self.typed().extend_from_slice(&out);
        } else if let Some((id, at)) = fields.optional("call") {
            fields.finish(&["call"])?;
            self.call(id, &at)?;
        } else if in_fill {
            let (write, at) = fields.required("write")?;
            fields.finish(&["position", "vector", "curve", "call", "write"])?;
            let controls = write_controls(write, &at)?;
            let out = self.typed();
            out.extend_from_slice(b"W(");
            out.extend_from_slice(&controls);
            out.push(b')');
        } else if let Some((string, at)) = fields.optional("text") {
            let string = json::text(string, &at)?;
            let options = match fields.optional("options") {
                Some((options, options_at)) => TextOptions::read(options, &options_at)?,
                None => TextOptions::default(),
            };
            let write = match fields.optional("write") {
                Some((write, write_at)) => Some(write_controls(write, &write_at)?),
                None => None,
            };
            fields.finish(&["text", "options", "write"])?;
            let (written, _) = text::written(string, options.language.as_deref(), self.setting.language).map_err(|reply| at_path(&at, reply))?;
            let mut out = Vec::new();
            let plain = written.first() == Some(&text::QUOTE);
            match write {
                // Text in several text commands takes the write controls
                // in each (VT section 7.12).
                Some(write) if !plain => {
                    options.command(None, &mut out);
                    out.extend_from_slice(&text::with_write(&written, &write));
                }
                write => {
                    options.command(write.as_deref(), &mut out);
                    // A quoted string is text only as a T command's (VT
                    // section 7.1): with no option before it, the command
                    // letter alone.
                    if out.is_empty() && plain {
                        out.push(b'T');
                    }
                    out.extend_from_slice(&written);
                }
            }
            self.typed().extend_from_slice(&out);
        } else if let Some((options, at)) = fields.optional("textOptions") {
            fields.finish(&["textOptions"])?;
            let options = TextOptions::read(options, &at)?;
            if options.language.is_some() {
                return Err(at.type_error("a language is given with the string it writes, { text, options: { language } } (section 6.7)"));
            }
            let mut out = Vec::new();
            options.command(None, &mut out);
            self.typed().extend_from_slice(&out);
        } else if let Some((control, at)) = fields.optional("textControls") {
            fields.finish(&["textControls"])?;
            let text = match json::one_of(control, &at, &["save", "restore"])? {
                "save" => "T(B)",
                _ => "T(E)",
            };
            self.typed().extend_from_slice(text.as_bytes());
        } else if let Some((body, at)) = fields.optional("fill") {
            let mut out = b"F(".to_vec();
            if let Some((write, write_at)) = fields.optional("write") {
                // VT section 11.4: a W inside the fill's parentheses.
                out.extend_from_slice(b"W(");
                out.extend_from_slice(&write_controls(write, &write_at)?);
                out.push(b')');
            }
            fields.finish(&["fill", "write"])?;
            let items = json::list(body, &at)?;
            if items.is_empty() {
                return Err(at.expected("at least one command", body));
            }
            self.typed().extend_from_slice(&out);
            for (index, item) in items.iter().enumerate() {
                self.fill_command(item, &at.item(index))?;
            }
            self.typed().push(b')');
        } else if let Some((raw, at)) = fields.optional("raw") {
            fields.finish(&["raw"])?;
            if self.setting.place == Place::Macrograph {
                return Err(
                    at.type_error("raw ReGIS is written in a drawing's contents or the base's stream, not in a macrograph's body (section 6.12 rule 1)")
                );
            }
            let text = json::text(raw, &at)?;
            super::check::raw(text, self.setting.place).map_err(|reply| at_path(&at, reply))?;
            let mut bytes = vec![RESYNCHRONISATION];
            bytes.extend_from_slice(text.as_bytes());
            self.push(Some(Piece { kind: Kind::Raw, bytes }));
        } else if let Some((options, at)) = fields.optional("screen") {
            fields.finish(&["screen"])?;
            if self.setting.place != Place::Base {
                return Err(at.type_error("S is written on the base only, with nt.regis.screen (section 6.2; regis-v2.md rule 3)"));
            }
            self.screen(options, &at)?;
        } else if let Some((write, at)) = fields.optional("write") {
            fields.finish(&["write"])?;
            let controls = write_controls(write, &at)?;
            let out = self.typed();
            out.extend_from_slice(b"W(");
            out.extend_from_slice(&controls);
            out.push(b')');
        } else {
            fields.finish(COMMANDS)?;
            return Err(
                path.type_error("a command is one of position, vector, curve, text, textOptions, textControls, fill, call, raw and write (VT table 1-1)")
            );
        }
        Ok(())
    }

    /// S with the four options of section 6.2, one S command for each
    /// option, in the order given (DEC-7834 item 40).
    fn screen(&mut self, value: &Value, path: &Path) -> Result<(), Reply> {
        let items = json::list(value, path)?;
        if items.is_empty() {
            return Err(path.expected("at least one option", value));
        }
        let mut out = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let at = path.item(index);
            let mut fields = Fields::of(item, &at)?;
            if let Some((corners, corners_at)) = fields.optional("addressing") {
                // VT section 2.1.2: each value 0 or more (DEC-7834 item 30).
                let [first, second] = json::list(corners, &corners_at)? else {
                    return Err(corners_at.expected("two corners [[x1, y1], [x2, y2]]", corners));
                };
                let corner = |value: &Value, corner_at: Path| -> Result<String, Reply> {
                    let [x, y] = json::list(value, &corner_at)? else { return Err(corner_at.expected("a corner [x, y]", value)) };
                    let maximum = i64::from(MAX_COORDINATE);
                    Ok(format!(
                        "[{},{}]",
                        json::integer(x, &corner_at.item(0), 0, maximum, "MAX_COORDINATE")?,
                        json::integer(y, &corner_at.item(1), 0, maximum, "MAX_COORDINATE")?
                    ))
                };
                let (upper_left, lower_right) = (corner(first, corners_at.item(0))?, corner(second, corners_at.item(1))?);
                put(&mut out, format_args!("S(A{upper_left}{lower_right})"));
            } else if let Some((scroll, scroll_at)) = fields.optional("scroll") {
                out.push(b'S');
                match scroll {
                    Value::List(_) => extent(scroll, &scroll_at, &mut out)?,
                    _ => pixel_vectors(scroll, &scroll_at, &mut out)?,
                }
            } else if let Some((background, background_at)) = fields.optional("backgroundIntensity") {
                out.extend_from_slice(b"S(I");
                intensity(background, &background_at, &mut out)?;
                out.push(b')');
            } else if let Some((erase, erase_at)) = fields.optional("erase") {
                if erase != &Value::Bool(true) {
                    return Err(erase_at.expected("true", erase));
                }
                out.extend_from_slice(b"S(E)");
            } else {
                fields.finish(&["addressing", "scroll", "backgroundIntensity", "erase"])?;
                return Err(at.type_error("S's options here are addressing, scroll, backgroundIntensity and erase (section 6.2; VT table 2-4)"));
            }
            fields.finish(&["addressing", "scroll", "backgroundIntensity", "erase"])?;
        }
        self.typed().extend_from_slice(&out);
        Ok(())
    }
}

/// A reply about a value, given its path.
fn at_path(path: &Path, reply: Reply) -> Reply {
    match reply {
        Reply::Range(text) => match text.split_once(": ") {
            Some((bound, detail)) => path.range(bound, detail),
            None => path.range(&text, ""),
        },
        Reply::Type(text) => path.type_error(&text),
        other => other,
    }
}

/// Encodes `RegisContents` (or on the base `RegisScreenContents`): ReGIS
/// text, or an array of typed commands and ReGIS text, mixed.
///
/// # Errors
/// The `TypeError` or `RangeError` of the first command the schema or the
/// manual refuses.
pub(super) fn encode(value: &Value, path: &Path, setting: &Setting<'_>) -> Result<Vec<Piece>, Reply> {
    let mut encoder = Encoder { setting, pieces: Vec::new(), written: Vec::new() };
    match value {
        Value::List(items) => {
            for (index, item) in items.iter().enumerate() {
                let at = path.item(index);
                if item.member("regisText").is_some() {
                    encoder.text_piece(item, &at)?;
                } else {
                    encoder.command(item, &at, false)?;
                }
            }
        }
        Value::Object(_) => encoder.text_piece(value, path)?,
        other => return Err(path.expected("ReGIS text from the regis template, or an array of commands (RegisContents)", other)),
    }
    encoder.push(None);
    Ok(encoder.pieces)
}

/// The pieces' bytes, in order.
pub(super) fn joined(pieces: &[Piece]) -> Vec<u8> {
    pieces.iter().flat_map(|piece| piece.bytes.iter().copied()).collect()
}
