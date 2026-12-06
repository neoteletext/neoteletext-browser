//! `rotated(contents, degrees, pivot)` (script-api.md section 6.13;
//! operation 218 of section 10.2): contents turned about a pivot as new
//! ReGIS commands, for frame lists of headings (section 6.10; solution
//! 12). ReGIS drawings only translate (`regis-v2.md`, "Attributes":
//! "Position is the only transform"), so a heading is drawn once a
//! heading, turned here.
//!
//! The rounding rule is section 6.13's (DEC-7732 version 5 item 3): each
//! absolute coordinate is turned about the pivot in exact arithmetic and
//! rounded to the nearest whole pixel, halves away from zero; a relative
//! coordinate is turned as a displacement and rounded the same way, so
//! rounding never accumulates along a path. At multiples of 90 degrees
//! the turn is exact. Positive degrees turn counterclockwise as VT
//! chapter 6 counts, on a screen whose y grows downwards (VT section
//! 2.1).

use protocol::script::ContextId;

use super::contents::MAX_RELATIVE;
use super::{Host, Place, Reply};
use crate::json::{self, Fields, Path, Value};
use crate::limits::MAX_RESULT_BYTES;
use crate::limits::regis::{MAX_COORDINATE, MIN_COORDINATE, TILT_STEP};

/// The degrees of a whole turn.
const FULL_TURN: f64 = 360.0;
/// A quarter turn, at whose multiples the turn is exact (section 6.13).
const QUARTER_TURN: f64 = 90.0;
/// The exact cosine and sine of each quarter turn, 0, 90, 180 and 270
/// degrees.
const QUARTERS: [(f64, f64); 4] = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)];
/// A text tilt's and a pixel vector's step (VT sections 7.8.3 and 1.11:
/// eight directions, one each 45 degrees).
#[expect(clippy::cast_precision_loss, reason = "45 is exact in binary64")]
const EIGHTH_TURN: f64 = TILT_STEP as f64;
/// The eight pixel-vector directions (VT section 1.11).
const DIRECTIONS: i64 = 8;
/// The bound a refusal names.
const BOUND: &str = "ROTATED";

/// The turn: its cosine and sine, its pivot, and its eighths of a turn
/// when it is a whole number of them, which text and pixel vectors need.
struct Turn {
    cos: f64,
    sin: f64,
    pivot: (f64, f64),
    /// Degrees reduced to 0 up to 360, when a multiple of 45.
    degrees: Option<i64>,
    /// Whether a string tilt was given in the contents so far: one never
    /// given is the default 0, which the turn makes one (VT section
    /// 7.8.3).
    tilt_given: bool,
    /// [`Turn::tilt_given`] at each `textControls` save (VT section
    /// 7.13).
    saved: Vec<bool>,
}

/// A whole number as JSON.
fn number(value: i64) -> Value {
    #[expect(clippy::cast_precision_loss, reason = "a coordinate, far below 2^53")]
    let value = value as f64;
    Value::Number(value)
}

/// Rounds half away from zero (section 6.13) to a whole number.
fn rounded(value: f64) -> i64 {
    #[expect(clippy::cast_possible_truncation, reason = "a saturating conversion; the result is bounded by its caller")]
    let whole = value.round() as i64;
    whole
}

/// A relative part `"+n"` or `"-n"` as a number; null as 0.
fn relative(value: &Value) -> Option<f64> {
    match value {
        Value::Null => Some(0.0),
        Value::Text(text) => {
            let (sign, digits) = if let Some(digits) = text.strip_prefix('+') { (1.0, digits) } else { (-1.0, text.strip_prefix('-')?) };
            digits.parse::<u32>().ok().map(|magnitude| sign * f64::from(magnitude))
        }
        _ => None,
    }
}

/// A relative part as ReGIS writes it (VT section 4.1.2).
fn relative_text(value: i64) -> Value {
    Value::Text(if value < 0 { format!("{value}") } else { format!("+{value}") })
}

impl Turn {
    /// The turn of `degrees` about `pivot`.
    fn new(degrees: f64, pivot: (f64, f64)) -> Self {
        let reduced = degrees.rem_euclid(FULL_TURN);
        let (cos, sin) = if reduced % QUARTER_TURN == 0.0 {
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "0 to 3, a whole number of quarters")]
            let quarter = (reduced / QUARTER_TURN) as usize;
            QUARTERS.get(quarter).copied().unwrap_or((1.0, 0.0))
        } else {
            let radians = reduced.to_radians();
            (radians.cos(), radians.sin())
        };
        #[expect(clippy::cast_possible_truncation, reason = "0 to 360, whole")]
        let whole = (reduced % EIGHTH_TURN == 0.0).then_some(reduced as i64);
        Self { cos, sin, pivot, degrees: whole, tilt_given: false, saved: Vec::new() }
    }

    /// A displacement turned: x' = dx cos + dy sin, y' = dy cos - dx sin,
    /// counterclockwise with y down.
    fn displaced(&self, dx: f64, dy: f64) -> (f64, f64) {
        (dx * self.cos + dy * self.sin, dy * self.cos - dx * self.sin)
    }

    /// The degrees, or the refusal of `what` at `path`: text and pixel
    /// vectors turn only by whole eighths (section 6.13).
    fn whole_degrees(&self, path: &Path, what: &str) -> Result<i64, Reply> {
        self.degrees.ok_or_else(|| path.range(BOUND, &format!("{what} turns only by a multiple of 45 degrees (section 6.13; VT sections 1.11 and 7.8.3)")))
    }

    /// An extent turned: absolute about the pivot, relative as a
    /// displacement, a part left out as no move of it.
    fn extent(&self, value: &Value, path: &Path) -> Result<Value, Reply> {
        let [x, y] = json::list(value, path)? else { return Err(path.expected("an extent [x, y]", value)) };
        match (x, y) {
            (Value::Null, Value::Null) => Ok(value.clone()),
            (Value::Number(x), Value::Number(y)) => {
                let (dx, dy) = self.displaced(x - self.pivot.0, y - self.pivot.1);
                let (turned_x, turned_y) = (rounded(self.pivot.0 + dx), rounded(self.pivot.1 + dy));
                let within = 0..=i64::from(MAX_COORDINATE);
                if !within.contains(&turned_x) || !within.contains(&turned_y) {
                    return Err(path.range(
                        "ABSOLUTE_COORDINATE",
                        &format!("turned, [{x}, {y}] is at [{turned_x}, {turned_y}], outside 0 to {MAX_COORDINATE}: an absolute address is never negative (VT section 2.1.2); draw about the pivot with relative coordinates"),
                    ));
                }
                Ok(Value::List(vec![number(turned_x), number(turned_y)]))
            }
            _ => {
                let (Some(dx), Some(dy)) = (relative(x), relative(y)) else {
                    return Err(path.range(
                        BOUND,
                        "an extent with one part absolute and the other relative or left out depends on the current position, which rotated does not know (section 6.13)",
                    ));
                };
                let (dx, dy) = self.displaced(dx, dy);
                let turned = [rounded(dx), rounded(dy)];
                if turned.iter().any(|part| part.abs() > MAX_RELATIVE) {
                    return Err(path.range("MAX_COORDINATE", "turned, the move passes the signed 16-bit range (VT section 4.1.2)"));
                }
                Ok(Value::List(turned.into_iter().map(relative_text).collect()))
            }
        }
    }

    /// Pixel-vector digits turned by whole eighths (VT section 1.11: digit
    /// d is d times 45 degrees counterclockwise from the right).
    fn digits(&self, value: &Value, path: &Path, what: &str) -> Result<Value, Reply> {
        let eighths = self.whole_degrees(path, what)?.checked_div(TILT_STEP).unwrap_or(0);
        let digits = json::text(value, path)?;
        let turned: String = digits
            .bytes()
            .map(|digit| {
                let turned = (i64::from(digit.saturating_sub(b'0')).saturating_add(eighths)).rem_euclid(DIRECTIONS);
                char::from(b'0'.saturating_add(u8::try_from(turned).unwrap_or(0)))
            })
            .collect();
        Ok(Value::Text(turned))
    }

    /// The steps of P or V.
    fn steps(&self, value: &Value, path: &Path) -> Result<Value, Reply> {
        let mut turned = Vec::new();
        for (index, item) in json::list(value, path)?.iter().enumerate() {
            let at = path.item(index);
            turned.push(match item {
                Value::List(_) => self.extent(item, &at)?,
                Value::Object(_) => match item.member("pixelVectors") {
                    Some(digits) => Value::Object(vec![("pixelVectors".to_owned(), self.digits(digits, &at.member("pixelVectors"), "a pixel vector")?)]),
                    None => item.clone(),
                },
                other => other.clone(),
            });
        }
        Ok(Value::List(turned))
    }

    /// One curve of C (VT chapter 6): a circle keeps its radius, an arc
    /// its angle.
    fn curve(&self, value: &Value, path: &Path) -> Result<Value, Reply> {
        let mut members = value.members().map(<[(String, Value)]>::to_vec).unwrap_or_default();
        if members.iter().any(|(name, _)| name == "open" || name == "closed") {
            return Err(path.range(BOUND, "an interpolated curve, { open } or { closed }, is not turned: its shape is the receiver's spline through the points (section 6.13; VT section 6.4)"));
        }
        for (name, member) in &mut members {
            let at = path.member(name);
            match name.as_str() {
                "circle" => {
                    let mut parts = member.members().map(<[(String, Value)]>::to_vec).unwrap_or_default();
                    for (part, extent) in &mut parts {
                        // A point on the circle given relative to its
                        // centre is left as it is: the radius is kept
                        // exactly, and the circle is the same.
                        let relative_through =
                            part == "through" && matches!(extent, Value::List(items) if items.iter().all(|item| !matches!(item, Value::Number(_))));
                        if !relative_through {
                            *extent = self.extent(extent, &at.member(part))?;
                        }
                    }
                    *member = Value::Object(parts);
                }
                "start" | "center" => *member = self.extent(member, &at)?,
                _ => {}
            }
        }
        Ok(Value::Object(members))
    }

    /// A string tilt or character tilt turned by the turn's degrees, kept
    /// within one turn (VT section 7.8.3).
    fn tilt(&self, value: &Value, path: &Path, what: &str) -> Result<Value, Reply> {
        let degrees = self.whole_degrees(path, what)?;
        let tilt = json::integer(value, path, i64::MIN, i64::MAX, "MAX_TILT")?;
        Ok(number(tilt.saturating_add(degrees).rem_euclid(FULL_TURN_WHOLE)))
    }

    /// Text options turned: their tilts and PV spacing. `writes` when they
    /// stand before a string, which takes the turn's tilt when none was
    /// given before.
    fn options(&mut self, value: Option<&Value>, path: &Path, writes: bool) -> Result<Option<Value>, Reply> {
        let mut members = value.and_then(Value::members).map(<[(String, Value)]>::to_vec).unwrap_or_default();
        let mut has_tilt = false;
        for (name, member) in &mut members {
            let at = path.member(name);
            match name.as_str() {
                "stringTilt" => {
                    has_tilt = true;
                    *member = self.tilt(member, &at, "text")?;
                }
                "characterTilt" => *member = self.tilt(member, &at, "text")?,
                "pvSpacing" => *member = self.digits(member, &at, "a PV spacing")?,
                _ => {}
            }
        }
        if writes && !has_tilt && !self.tilt_given {
            let degrees = self.whole_degrees(path, "text")?;
            members.push(("stringTilt".to_owned(), number(degrees)));
            has_tilt = true;
        }
        self.tilt_given |= has_tilt;
        Ok((value.is_some() || !members.is_empty()).then_some(Value::Object(members)))
    }

    /// One command turned (`RegisCommand`, or a fill's `RegisFillCommand`).
    fn command(&mut self, value: &Value, path: &Path) -> Result<Value, Reply> {
        let fields = Fields::of(value, path)?;
        let named = |name: &str| fields.has(name);
        if named("regisText") {
            return Err(path.range(
                BOUND,
                "ReGIS text is not turned yet: the renderer's reader gives no coordinate values (rdm TODO-7886 in neoteletext-renderer-regis); write the contents as commands",
            ));
        }
        if named("call") {
            return Err(path.range(BOUND, "a macrograph call is not turned: its body is the macrograph's (section 6.13)"));
        }
        if named("raw") {
            return Err(path.range(BOUND, "raw ReGIS is not turned (section 6.13)"));
        }
        let mut members = value.members().map(<[(String, Value)]>::to_vec).unwrap_or_default();
        if named("text") {
            self.whole_degrees(path, "text")?;
            let given = members.iter().position(|(name, _)| name == "options");
            let options = self.options(given.and_then(|index| members.get(index)).map(|(_, options)| options), &path.member("options"), true)?;
            match (given, options) {
                (Some(index), Some(options)) => {
                    if let Some((_, slot)) = members.get_mut(index) {
                        *slot = options;
                    }
                }
                (None, Some(options)) => members.push(("options".to_owned(), options)),
                _ => {}
            }
            return Ok(Value::Object(members));
        }
        for (name, member) in &mut members {
            let at = path.member(name);
            match name.as_str() {
                "position" | "vector" => *member = self.steps(member, &at)?,
                "curve" => {
                    *member = match &*member {
                        Value::List(items) => {
                            let mut turned = Vec::new();
                            for (index, item) in items.iter().enumerate() {
                                turned.push(self.curve(item, &at.item(index))?);
                            }
                            Value::List(turned)
                        }
                        single => self.curve(single, &at)?,
                    }
                }
                "fill" => {
                    let mut turned = Vec::new();
                    for (index, item) in json::list(member, &at)?.iter().enumerate() {
                        turned.push(self.command(item, &at.item(index))?);
                    }
                    *member = Value::List(turned);
                }
                "textOptions" => *member = self.options(Some(member), &at, false)?.unwrap_or(Value::Object(Vec::new())),
                "textControls" => match member.text() {
                    Some("save") => self.saved.push(self.tilt_given),
                    _ => self.tilt_given = self.saved.pop().unwrap_or(self.tilt_given),
                },
                _ => {}
            }
        }
        Ok(Value::Object(members))
    }
}

/// A whole turn, in whole degrees.
#[expect(clippy::cast_possible_truncation, reason = "360 is whole")]
const FULL_TURN_WHOLE: i64 = FULL_TURN as i64;

impl Host {
    /// `rotated` (operation 218): JSON `{ contents, degrees, pivot }`;
    /// the turned commands as JSON `RegisCommand[]`.
    pub(super) fn regis_rotated(&self, context: ContextId, value: &Value, root: &Path) -> Result<Reply, Reply> {
        let mut fields = Fields::of(value, root)?;
        let (contents, contents_at) = fields.required("contents")?;
        let (degrees, degrees_at) = fields.required("degrees")?;
        let degrees = json::number(degrees, &degrees_at, f64::MIN, f64::MAX, true, "ROTATED")?;
        let pivot = match fields.optional("pivot") {
            Some((pivot, at)) => {
                let [x, y] = json::list(pivot, &at)? else { return Err(at.expected("a pivot [x, y]", pivot)) };
                let part = |value: &Value, at: Path| json::integer(value, &at, i64::from(MIN_COORDINATE), i64::from(MAX_COORDINATE), "MAX_COORDINATE");
                (part(x, at.item(0))?, part(y, at.item(1))?)
            }
            None => (0, 0),
        };
        fields.finish(&["contents", "degrees", "pivot"])?;
        // The contents are read as a drawing's first: what the encoder
        // refuses is refused here with its own error.
        self.regis_encode(context, contents, &contents_at, Place::Drawing)?;
        let Value::List(items) = contents else {
            return Err(contents_at.range(
                BOUND,
                "ReGIS text is not turned yet: the renderer's reader gives no coordinate values (rdm TODO-7886 in neoteletext-renderer-regis); write the contents as commands",
            ));
        };
        #[expect(clippy::cast_precision_loss, reason = "a coordinate, far below 2^53")]
        let mut turn = Turn::new(degrees, (pivot.0 as f64, pivot.1 as f64));
        let mut turned = Vec::new();
        for (index, item) in items.iter().enumerate() {
            turned.push(turn.command(item, &contents_at.item(index))?);
        }
        let turned = Value::List(turned);
        // The result is held to what one drawing's contents may be
        // (MAX_DRAWING_CONTENT_BYTES, section 10.2), encoded as it will be.
        let encoded = self.regis_encode(context, &turned, &contents_at, Place::Drawing)?;
        if encoded.len() > regis::limits::MAX_DRAWING_CONTENT_BYTES {
            return Err(contents_at.range("MAX_DRAWING_CONTENT_BYTES", "the turned contents are longer than a drawing's contents may be"));
        }
        // And the reply to what one host call may give back, which a
        // turned text's added tilt could otherwise pass.
        let written = json::write(&turned);
        if written.len() > MAX_RESULT_BYTES {
            return Err(contents_at.range("MAX_RESULT_BYTES", "the turned contents written as JSON are longer than a host call's result may be"));
        }
        Ok(Reply::Text(written))
    }
}

#[cfg(test)]
mod tests;
