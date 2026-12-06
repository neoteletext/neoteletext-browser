//! The strict, bounded JSON documents the picture operations carry
//! (script-api.md section 10.2; DEC-7834 item 18; TODO-7734 step 1). A
//! script's prelude writes each document with `JSON.stringify`, and the
//! host reads it here, checking at run time everything the generated
//! declarations check at compile time, because JSON carries no types.
//!
//! The reading is the engine's own bounded pull reader
//! (`neoteletext_web::json`, RFC 8259), which checks the whole grammar
//! and bounds the nesting at `MAX_JSON_DEPTH`. This module gathers its
//! tokens into a tree and gives the encoders accessors that refuse, with
//! the path, what was expected, what was received and the nearest member
//! name, anything the schemas do not allow: an unknown member of a closed
//! object, a member given twice, a fraction where a whole number is due,
//! a number outside its range.
//!
//! No count of values is imposed beyond the payload's own bound: every
//! value but the last of a container takes at least two bytes of text (the
//! value and its separator, or an empty container's two brackets), so a
//! payload of at most `MAX_HOST_BYTES` holds at most half as many values
//! plus one, and the tree is linear in the payload.

use crate::host::Reply;
use neoteletext_web::json::{JsonReader, JsonStr, Token};

/// A JSON value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number, as IEEE 754 binary64, which is what `JSON.stringify`
    /// wrote it from.
    Number(f64),
    /// A string.
    Text(String),
    /// An array.
    List(Vec<Self>),
    /// An object: its members in the order written, no name twice.
    Object(Vec<(String, Self)>),
}

impl Value {
    /// What kind of value this is, in the words an error uses.
    #[must_use]
    pub fn kind(&self) -> String {
        match self {
            Self::Null => "null".to_owned(),
            Self::Bool(flag) => format!("{flag}"),
            Self::Number(number) => format!("the number {number}"),
            Self::Text(text) if text.len() <= SHOWN_TEXT_BYTES => format!("the string {text:?}"),
            Self::Text(_) => "a string".to_owned(),
            Self::List(items) => format!("an array of {}", items.len()),
            Self::Object(_) => "an object".to_owned(),
        }
    }

    /// The text, of a string.
    #[must_use]
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The members, of an object.
    #[must_use]
    pub fn members(&self) -> Option<&[(String, Self)]> {
        match self {
            Self::Object(members) => Some(members),
            _ => None,
        }
    }

    /// The member named `name`, of an object.
    #[must_use]
    pub fn member(&self, name: &str) -> Option<&Self> {
        self.members()?.iter().find(|(held, _)| held == name).map(|(_, value)| value)
    }
}

/// The longest string an error quotes whole; a longer one is named only.
const SHOWN_TEXT_BYTES: usize = 40;

fn decoded(text: JsonStr<'_>) -> Result<String, String> {
    let mut buffer = vec![0_u8; text.raw_len()];
    let length = text.decode_into(&mut buffer).map_err(|_| "a string longer than its text".to_owned())?;
    buffer.truncate(length);
    String::from_utf8(buffer).map_err(|_| "a string that is not well-formed Unicode".to_owned())
}

fn number_of(text: &[u8]) -> Result<f64, String> {
    // RFC 8259 section 6's grammar, which the reader has checked, is a
    // subset of what Rust's float parser reads; a number too large for
    // binary64 is refused rather than read as infinity.
    core::str::from_utf8(text)
        .ok()
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|number| number.is_finite())
        .ok_or_else(|| "a number outside binary64's range".to_owned())
}

fn value(reader: &mut JsonReader<'_>, first: Token<'_>) -> Result<Value, String> {
    let fault = |error: neoteletext_web::json::JsonError| format!("not JSON at byte {} ({:?})", error.offset, error.kind);
    match first {
        Token::Null => Ok(Value::Null),
        Token::Bool(flag) => Ok(Value::Bool(flag)),
        Token::Number(number) => number_of(number).map(Value::Number),
        Token::Str(text) => decoded(text).map(Value::Text),
        Token::BeginArray => {
            let mut items = Vec::new();
            loop {
                match reader.next_token().map_err(fault)? {
                    Some(Token::EndArray) => return Ok(Value::List(items)),
                    Some(token) => items.push(value(reader, token)?),
                    None => return Err("a document that ends inside an array".to_owned()),
                }
            }
        }
        Token::BeginObject => {
            let mut members: Vec<(String, Value)> = Vec::new();
            loop {
                match reader.next_token().map_err(fault)? {
                    Some(Token::EndObject) => return Ok(Value::Object(members)),
                    Some(Token::Key(key)) => {
                        let name = decoded(key)?;
                        if members.iter().any(|(held, _)| *held == name) {
                            return Err(format!("the member {name:?} given twice"));
                        }
                        let token = reader.next_token().map_err(fault)?.ok_or("a document that ends after a member's name")?;
                        members.push((name, value(reader, token)?));
                    }
                    _ => return Err("a document that is not JSON".to_owned()),
                }
            }
        }
        Token::EndArray | Token::EndObject | Token::Key(_) => Err("a document that is not JSON".to_owned()),
    }
}

/// Reads one JSON document, for the call named `call`.
///
/// # Errors
/// A `TypeError` naming the call, when the bytes are not one JSON document
/// or an object gives a member twice.
pub fn parse(call: &str, bytes: &[u8]) -> Result<Value, Reply> {
    let refuse = |why: String| Reply::Type(format!("{call}: the document is {why}"));
    let mut reader = JsonReader::new(bytes).map_err(|_| refuse("not UTF-8".to_owned()))?;
    let fault = |error: neoteletext_web::json::JsonError| format!("not JSON at byte {} ({:?})", error.offset, error.kind);
    let first = reader.next_token().map_err(fault).map_err(refuse)?.ok_or_else(|| refuse("empty".to_owned()))?;
    let read = value(&mut reader, first).map_err(|why| Reply::Type(format!("{call}: {why}")))?;
    match reader.next_token() {
        Ok(None) => Ok(read),
        _ => Err(refuse("followed by more text".to_owned())),
    }
}

/// Where a value is in its document, for errors: `$.contents[3].x`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Path {
    call: &'static str,
    text: String,
}

impl Path {
    /// The document's root, in the call named `call` (the script's own
    /// name for it, such as `nt.regis.define`).
    #[must_use]
    pub fn root(call: &'static str) -> Self {
        Self { call, text: "$".to_owned() }
    }

    /// The member `name` of the value here.
    #[must_use]
    pub fn member(&self, name: &str) -> Self {
        Self { call: self.call, text: format!("{}.{name}", self.text) }
    }

    /// Item `index` of the array here.
    #[must_use]
    pub fn item(&self, index: usize) -> Self {
        Self { call: self.call, text: format!("{}[{index}]", self.text) }
    }

    /// The call.
    #[must_use]
    pub const fn call(&self) -> &'static str {
        self.call
    }

    /// A `TypeError` here: what was expected and what was received.
    #[must_use]
    pub fn expected(&self, expected: &str, received: &Value) -> Reply {
        Reply::Type(format!("{}: {}: expected {expected}, received {}", self.call, self.text, received.kind()))
    }

    /// A `TypeError` here, in words of the caller's.
    #[must_use]
    pub fn type_error(&self, detail: &str) -> Reply {
        Reply::Type(format!("{}: {}: {detail}", self.call, self.text))
    }

    /// A `RangeError` here, naming the bound or rule first, as every
    /// `RangeError` of the API does (script-api.md section 3.8), and the
    /// clause, table or record that sets it.
    #[must_use]
    pub fn range(&self, bound: &str, detail: &str) -> Reply {
        Reply::Range(format!("{bound}: {}: {}: {detail}", self.call, self.text))
    }

    /// A `TypeError` naming the rule a value breaks and the clause, table
    /// or record that sets the rule.
    #[must_use]
    pub fn rule(&self, rule: &str, detail: &str) -> Reply {
        Reply::Type(format!("{rule}: {}: {}: {detail}", self.call, self.text))
    }
}

/// The member names of a closed object a reader has taken, so that what
/// is left over is refused with the nearest name (DEC-7834 item 2: every
/// object of the schemas is closed).
pub struct Fields<'a> {
    members: &'a [(String, Value)],
    taken: Vec<bool>,
    path: Path,
}

impl<'a> Fields<'a> {
    /// The object at `path`.
    ///
    /// # Errors
    /// A `TypeError` when the value is not an object.
    pub fn of(value: &'a Value, path: &Path) -> Result<Self, Reply> {
        let members = value.members().ok_or_else(|| path.expected("an object", value))?;
        Ok(Self { members, taken: vec![false; members.len()], path: path.clone() })
    }

    /// The object's path.
    #[must_use]
    pub const fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the object has a member named `name`, without taking it.
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        self.members.iter().any(|(held, _)| held == name)
    }

    /// The member `name`, if given, with its path.
    pub fn optional(&mut self, name: &str) -> Option<(&'a Value, Path)> {
        let index = self.members.iter().position(|(held, _)| held == name)?;
        if let Some(taken) = self.taken.get_mut(index) {
            *taken = true;
        }
        self.members.get(index).map(|(_, value)| (value, self.path.member(name)))
    }

    /// The member `name`, which must be given.
    ///
    /// # Errors
    /// A `TypeError` when it is missing.
    pub fn required(&mut self, name: &str) -> Result<(&'a Value, Path), Reply> {
        self.optional(name).ok_or_else(|| self.path.type_error(&format!("the member {name:?} is required")))
    }

    /// Refuses any member not taken, naming the nearest of `known`.
    ///
    /// # Errors
    /// A `TypeError` for the first member not taken.
    pub fn finish(self, known: &[&str]) -> Result<(), Reply> {
        for ((name, _), taken) in self.members.iter().zip(&self.taken) {
            if !taken {
                let hint = nearest(name, known).map_or_else(String::new, |near| format!("; did you mean {near:?}?"));
                return Err(self.path.type_error(&format!("no member {name:?} here{hint}")));
            }
        }
        Ok(())
    }
}

/// The name of `known` nearest `name` by edit distance, when it is near
/// enough to be the one meant: at most a third of the longer name's
/// letters differ, which catches a slip, a missing letter or another
/// spelling (`color` for `colour`) without proposing an unrelated name.
#[must_use]
pub fn nearest<'n>(name: &str, known: &[&'n str]) -> Option<&'n str> {
    const MOST_DIFFERENT_IN_THREE: usize = 1;
    const LETTERS_PER_DIFFERENCE: usize = 3;
    known
        .iter()
        .map(|candidate| (edit_distance(name, candidate), *candidate))
        .filter(|(distance, candidate)| {
            let longer = name.chars().count().max(candidate.chars().count());
            distance.saturating_mul(LETTERS_PER_DIFFERENCE) <= longer.saturating_mul(MOST_DIFFERENT_IN_THREE)
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, candidate)| candidate)
}

/// Levenshtein's distance between two names, by characters.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (row, letter) in a.chars().enumerate() {
        let mut current = Vec::with_capacity(previous.len());
        current.push(row.saturating_add(1));
        for (column, other) in b.iter().enumerate() {
            let substitution = previous.get(column).copied().unwrap_or(usize::MAX).saturating_add(usize::from(letter != *other));
            let deletion = previous.get(column.saturating_add(1)).copied().unwrap_or(usize::MAX).saturating_add(1);
            let insertion = current.last().copied().unwrap_or(usize::MAX).saturating_add(1);
            current.push(substitution.min(deletion).min(insertion));
        }
        previous = current;
    }
    previous.last().copied().unwrap_or(0)
}

/// A whole number from `low` to `high` inclusive.
///
/// # Errors
/// A `TypeError` for anything but a whole number; a `RangeError` naming
/// `bound` outside the range.
pub fn integer(value: &Value, path: &Path, low: i64, high: i64, bound: &str) -> Result<i64, Reply> {
    let Value::Number(number) = value else { return Err(path.expected("a whole number", value)) };
    if number.fract() != 0.0 {
        return Err(path.expected("a whole number", value));
    }
    // Every whole binary64 between the bounds is exact, and a bound of the
    // API is far inside i64.
    #[allow(clippy::cast_possible_truncation, reason = "checked whole and within the range below before it is used")]
    let whole = *number as i64;
    #[allow(clippy::cast_precision_loss, reason = "the API's bounds are far below 2^53, where binary64 is exact")]
    if *number < low as f64 || *number > high as f64 {
        return Err(path.range(bound, &format!("{whole} is outside {low} to {high}")));
    }
    Ok(whole)
}

/// A number, of any kind, from `low` inclusive to `high`, inclusive or
/// not as `high_included` says.
///
/// # Errors
/// A `TypeError` for anything but a number; a `RangeError` naming `bound`
/// outside the range.
pub fn number(value: &Value, path: &Path, low: f64, high: f64, high_included: bool, bound: &str) -> Result<f64, Reply> {
    let Value::Number(number) = value else { return Err(path.expected("a number", value)) };
    let above = if high_included { *number > high } else { *number >= high };
    if *number < low || above {
        let end = if high_included { "inclusive" } else { "exclusive" };
        return Err(path.range(bound, &format!("{number} is outside {low} to {high} ({end})")));
    }
    Ok(*number)
}

/// A string.
///
/// # Errors
/// A `TypeError` for anything else.
pub fn text<'v>(value: &'v Value, path: &Path) -> Result<&'v str, Reply> {
    value.text().ok_or_else(|| path.expected("a string", value))
}

/// `true` or `false`.
///
/// # Errors
/// A `TypeError` for anything else.
pub fn boolean(value: &Value, path: &Path) -> Result<bool, Reply> {
    match value {
        Value::Bool(flag) => Ok(*flag),
        other => Err(path.expected("true or false", other)),
    }
}

/// An array.
///
/// # Errors
/// A `TypeError` for anything else.
pub fn list<'v>(value: &'v Value, path: &Path) -> Result<&'v [Value], Reply> {
    match value {
        Value::List(items) => Ok(items),
        other => Err(path.expected("an array", other)),
    }
}

/// One of `names`, as a string.
///
/// # Errors
/// A `TypeError` naming the nearest of `names`.
pub fn one_of<'n>(value: &Value, path: &Path, names: &[&'n str]) -> Result<&'n str, Reply> {
    let given = text(value, path)?;
    names.iter().find(|name| **name == given).copied().ok_or_else(|| {
        let hint = nearest(given, names).map_or_else(String::new, |near| format!("; did you mean {near:?}?"));
        path.type_error(&format!("{given:?} is none of {}{hint}", names.join(", ")))
    })
}

/// `value` as JSON text (RFC 8259), for replies the prelude parses: a
/// whole number written without a fraction, as `JSON.stringify` writes
/// one.
#[must_use]
pub fn write(value: &Value) -> String {
    let mut out = String::new();
    write_into(value, &mut out);
    out
}

/// The largest magnitude below which every whole binary64 is exact:
/// 2^53 (IEEE 754 binary64's 53-bit significand).
const EXACT_WHOLE: f64 = 9_007_199_254_740_992.0;

fn write_into(value: &Value, out: &mut String) {
    use core::fmt::Write as _;
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) if number.fract() == 0.0 && number.abs() < EXACT_WHOLE => {
            #[expect(clippy::cast_possible_truncation, reason = "a whole number below 2^53, exact in i64")]
            let whole = *number as i64;
            let _ = write!(out, "{whole}");
        }
        // Rust writes the shortest text that reads back as the same
        // binary64, which is JSON's number grammar for a finite value;
        // the reader admits no other.
        Value::Number(number) => {
            let _ = write!(out, "{number}");
        }
        Value::Text(text) => out.push_str(&quote(text)),
        Value::List(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_into(item, out);
            }
            out.push(']');
        }
        Value::Object(members) => {
            out.push('{');
            for (index, (name, item)) in members.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&quote(name));
                out.push(':');
                write_into(item, out);
            }
            out.push('}');
        }
    }
}

/// `text` as a JSON string, quoted, for replies the prelude parses.
#[must_use]
pub fn quote(text: &str) -> String {
    use core::fmt::Write as _;
    let mut out = String::with_capacity(text.len().saturating_add(2));
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            control if control.is_control() => {
                let _ = write!(out, "\\u{:04x}", u32::from(control));
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path() -> Path {
        Path::root("test")
    }

    #[test]
    fn reads_a_document_and_refuses_a_member_twice() {
        let read = parse("test", br#"{"a":[1,2.5,"x",null,true]}"#);
        assert!(matches!(read, Ok(Value::Object(_))));
        assert!(matches!(parse("test", br#"{"a":1,"a":2}"#), Err(Reply::Type(_))));
        assert!(matches!(parse("test", b"[1] 2"), Err(Reply::Type(_))));
    }

    #[test]
    fn a_closed_object_names_the_nearest_member() {
        let Ok(value) = parse("test", br#"{"colour":1}"#) else { panic!("parses") };
        let Ok(mut fields) = Fields::of(&value, &path()) else { panic!("an object") };
        assert!(fields.optional("color").is_none());
        let Err(Reply::Type(message)) = fields.finish(&["color", "shown"]) else { panic!("refused") };
        assert!(message.contains("did you mean \"color\""), "{message}");
    }

    #[test]
    fn whole_numbers_are_whole_and_in_range() {
        assert_eq!(integer(&Value::Number(7.0), &path(), 0, 15, "B"), Ok(7));
        assert!(matches!(integer(&Value::Number(7.5), &path(), 0, 15, "B"), Err(Reply::Type(_))));
        assert!(matches!(integer(&Value::Number(16.0), &path(), 0, 15, "B"), Err(Reply::Range(message)) if message.starts_with("B: ")));
    }

    /// `write` gives what `JSON.stringify` gives for what the reader
    /// read: whole numbers without a fraction, the members in order, text
    /// quoted; and it reads back as the same value.
    #[test]
    fn writes_what_it_reads() {
        let text = r#"{"a":[1,-2.5,"x\"y",null,true,false],"b":{},"c":[],"d":-0,"e":1e300,"f":0.1}"#;
        let read = parse("test", text.as_bytes()).unwrap();
        let written = write(&read);
        assert_eq!(written, r#"{"a":[1,-2.5,"x\"y",null,true,false],"b":{},"c":[],"d":0,"e":1e300,"f":0.1}"#.replace("1e300", &format!("{}", 1e300_f64)));
        assert_eq!(parse("test", written.as_bytes()).unwrap(), read);
    }
}
