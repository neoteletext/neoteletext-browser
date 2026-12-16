//! The text tools `nt.text.runs`, `nt.text.measure` and `nt.text.wrap`
//! (script-api.md section 3.10; DEC-7699 item 10's G3; operations 400 to
//! 402):
//! renderer-independent, allowed in either context, each one host call
//! doing in Rust what a script would otherwise loop over in JavaScript.
//! Widths are in the renderer's own unit (DEC-7834 item 7): teletext cells
//! of the Level 1 page, ReGIS pixels of the 960 by 540 screen, or the
//! NAPLPS unit screen. Offsets are UTF-16 code units, so that JavaScript
//! slices with them.
//!
//! Each width comes from the measure the renderer's own text is written
//! with, so that what `measure` says is what the page shows: teletext's
//! is the engine's encoder (`write_runs`, DEC-2199).
//!
//! Every call reads the clock against its entry's deadline as it works
//! ([`Clock`], one unit a character encoded or measured), so its time is
//! the script's (REQ-7695's conditions).

use super::{Host, Ints, Payload, Reply, text_of};
use crate::graphics::Clock;
use crate::json::{self, Fields, Path, Value};
use crate::ops::Op;
use crate::teletext::limits::MAX_TEXT_CHARS;
use crate::teletext::text::{Languages, attached};
use protocol::script::ContextId;
use protocol::script::Renderer;

/// The most strings one `measure` call takes, and the most lines one
/// `wrap` call gives (script-api.md section 10.6): set by the time one call
/// takes, not by what its result carries. Measured on 16 December 2026
/// (chunko, release build, the unit test `measure_and_wrap_at_their_bounds`):
/// a string of eleven characters costs about 4.5 microseconds to measure and
/// a line about 3.9 to wrap, so 131,072 of them, all that one result
/// (`MAX_RESULT_BYTES`) carries, took 592 ms and 511 ms, past the entry's
/// `RUNAWAY_TIME_LIMIT` (500 ms), at which the call would end the script.
/// 16,384 take about 74 ms and 64 ms there, a seventh of that limit, with
/// room for a machine several times slower; their results are 128 KiB.
/// DEC-8338, the limits audit's T-7: raised from the starting values 1,024
/// and 8,192 of DEC-7699 item 10's G3.
pub const MAX_MEASURE_STRINGS: usize = 16_384;
/// See [`MAX_MEASURE_STRINGS`].
pub const MAX_WRAP_LINES: usize = 16_384;
// Each result fits one result: eight bytes a width, two four-byte offsets
// a line.
const _: () = assert!(MAX_MEASURE_STRINGS * size_of::<f64>() <= crate::limits::MAX_RESULT_BYTES);
const _: () = assert!(MAX_WRAP_LINES * 2 * size_of::<i32>() <= crate::limits::MAX_RESULT_BYTES);
/// The widest line measured in cells: the widest grid of cells any
/// renderer has, NAPLPS's 80 columns (DEC-7716 item 4), since the text
/// tools serve every renderer and a teletext page is 40 (EN 300 706
/// clause 12.2).
const MOST_CELLS: i64 = super::naplps::stream::GRID_COLUMNS;
const _: () = assert!(MOST_CELLS >= 40 && MOST_CELLS < 1 << 24);
/// The narrowest line measured in cells or ReGIS pixels: one of them.
const LEAST_CELLS_OR_PIXELS: f64 = 1.0;
/// The widest ReGIS line: the screen's 960 pixels (DEC-7789).
const REGIS_MOST_PIXELS: f64 = 960.0;
/// The widest NAPLPS line: the unit screen's width, 1 (ANSI X3.110
/// clause 4.2.2).
const NAPLPS_MOST_WIDTH: f64 = 1.0;

/// The members of `runs`'s document (section 10.2): the text, and the
/// language alone of the options, since runs are the teletext encoder's
/// (nt-common.d.ts `NtText.runs`).
const RUNS_MEMBERS: [&str; 2] = ["text", "language"];
/// The whole numbers `runs` gives for each run: start, end and set.
const RUN_INTS: usize = 3;

/// The members of `NtTextOptions` (nt-common.schema.json).
const OPTION_MEMBERS: [&str; 4] = ["renderer", "language", "regis", "naplps"];
/// The renderers' names, as `NtRenderer` gives them.
const RENDERERS: [&str; 3] = ["teletext", "regis", "naplps"];

/// What a width is measured with: the renderer and its options.
struct Measure<'v> {
    renderer: Renderer,
    language: String,
    /// The manifest's language, which a measure without a `language` uses.
    page_language: String,
    options: Option<(&'v Value, Path)>,
    languages: Languages,
}

impl Measure<'_> {
    /// The width of `text`, found at `at` in the call, in the renderer's
    /// unit; `clock` counts its characters.
    fn width(&self, text: &str, at: &Path, clock: &mut Clock) -> Result<f64, Reply> {
        clock.spend(text.chars().count())?;
        match self.renderer {
            Renderer::Teletext => {
                let language = self.languages.index_of(&self.language)?;
                let cells = self.languages.measure(text, language)?;
                // A count of cells of at most `MAX_TEXT_CHARS` is exact in
                // binary64.
                #[allow(clippy::cast_precision_loss, reason = "a cell count far below 2^53")]
                Ok(cells as f64)
            }
            Renderer::Naplps => {
                let language = if self.language.is_empty() { &self.page_language } else { &self.language };
                let attributes = self.options.as_ref().map(|(value, path)| (*value, path.clone()));
                Ok(super::naplps::measure_text(text, at, attributes, language)?.0)
            }
            Renderer::Regis => {
                let language = if self.language.is_empty() { &self.page_language } else { &self.language };
                let options = self.options.as_ref().map(|(value, path)| (*value, path.clone()));
                // A width of at most the screen's pixels is exact in
                // binary64.
                #[allow(clippy::cast_precision_loss, reason = "a pixel count far below 2^53")]
                Ok(super::regis::measure_width(text, options, language)? as f64)
            }
        }
    }

    /// The narrowest a line may be, in the renderer's unit: a cell or a
    /// pixel; NAPLPS's least is any width above 0, checked apart.
    const fn least(&self) -> f64 {
        match self.renderer {
            Renderer::Teletext | Renderer::Regis => LEAST_CELLS_OR_PIXELS,
            Renderer::Naplps => 0.0,
        }
    }

    /// The widest a line may be, in the renderer's unit.
    const fn most(&self) -> f64 {
        match self.renderer {
            // Exact: far below 2^53, asserted with the constant.
            #[allow(clippy::cast_precision_loss, reason = "80, asserted below 2^24")]
            Renderer::Teletext => MOST_CELLS as f64,
            Renderer::Regis => REGIS_MOST_PIXELS,
            Renderer::Naplps => NAPLPS_MOST_WIDTH,
        }
    }
}

impl Host {
    /// Operations 400 `TEXT_RUNS`, 401 `TEXT_MEASURE` and 402 `TEXT_WRAP`,
    /// each a JSON document as a string, as the prelude writes it:
    /// `{ text, language? }` for `runs` (section 10.2),
    /// `{ strings, options? }` for `measure` and `{ text, width, options? }`
    /// for `wrap`. Each answers with an `Int32Array`'s or a
    /// `Float64Array`'s bytes, little-endian as WebAssembly reads them.
    pub(super) fn text_tool(&mut self, context: ContextId, op: Op, ints: &Ints<'_>, payload: Payload<'_>, clock: &mut Clock) -> Result<Reply, Reply> {
        let [] = ints.exactly()?;
        let call = match op {
            Op::TEXT_RUNS => "nt.text.runs",
            Op::TEXT_MEASURE => "nt.text.measure",
            _ => "nt.text.wrap",
        };
        let document = json::parse(call, text_of(op, payload)?.as_bytes())?;
        let root = Path::root(call);
        let held = self.context(context).ok_or_else(|| Reply::Error("no such context".to_owned()))?;
        let (page_renderer, page_language) = (held.open.renderer, held.open.language.clone());
        let mut fields = Fields::of(&document, &root)?;
        if op == Op::TEXT_RUNS {
            let (text, text_at) = fields.required("text")?;
            let language = fields.optional("language");
            fields.finish(&RUNS_MEMBERS)?;
            let text = json::text(text, &text_at)?;
            return runs(text, language, &page_language, clock);
        }
        let measure = read_options(fields.optional("options"), page_renderer, &page_language)?;
        if op == Op::TEXT_MEASURE {
            let (strings, at) = fields.required("strings")?;
            fields.finish(&["strings", "options"])?;
            measure_strings(json::list(strings, &at)?, &at, &measure, clock)
        } else {
            let (text, text_at) = fields.required("text")?;
            let (width, width_at) = fields.required("width")?;
            fields.finish(&["text", "width", "options"])?;
            let text = json::text(text, &text_at)?;
            let width = wrap_width(width, &width_at, &measure)?;
            let lines = wrap(text, &text_at, width, &measure, clock)?;
            let mut out = Vec::with_capacity(lines.len().saturating_mul(2).saturating_mul(size_of::<i32>()));
            for (start, end) in lines {
                for offset in [start, end] {
                    out.extend_from_slice(&i32::try_from(offset).unwrap_or(i32::MAX).to_le_bytes());
                }
            }
            Ok(Reply::Bytes(out))
        }
    }
}

/// `nt.text.measure`: the width of each of `strings`, at most
/// [`MAX_MEASURE_STRINGS`], as a `Float64Array`'s bytes.
fn measure_strings(strings: &[Value], at: &Path, measure: &Measure<'_>, clock: &mut Clock) -> Result<Reply, Reply> {
    if strings.len() > MAX_MEASURE_STRINGS {
        return Err(at.range("MAX_MEASURE_STRINGS", &format!("{} strings; at most {MAX_MEASURE_STRINGS} a call", strings.len())));
    }
    let mut out = Vec::with_capacity(strings.len().saturating_mul(size_of::<f64>()));
    for (index, string) in strings.iter().enumerate() {
        let item = at.item(index);
        let width = measure.width(json::text(string, &item)?, &item, clock)?;
        out.extend_from_slice(&width.to_le_bytes());
    }
    Ok(Reply::Bytes(out))
}

/// `nt.text.runs`: the runs of one character set the engine's encoder
/// writes `text` in ([`Languages::runs`]), in the language `language`
/// names (the manifest's when left out), as an `Int32Array` of triples:
/// start and end in UTF-16 code units, and the set's Table 32 value
/// (EN 300 706 clause 15.2, Table 32). The text is at most
/// `MAX_TEXT_CHARS` characters, refused before any is encoded.
fn runs(text: &str, language: Option<(&Value, Path)>, page_language: &str, clock: &mut Clock) -> Result<Reply, Reply> {
    let characters = text.chars().count();
    if characters > MAX_TEXT_CHARS {
        return Err(Reply::Range(format!("MAX_TEXT_CHARS: nt.text.runs: a text is at most {MAX_TEXT_CHARS} characters, not {characters}")));
    }
    let languages = Languages::new(page_language);
    let language = match language {
        Some((tag, at)) => languages.index_of(json::text(tag, &at)?)?,
        None => -1,
    };
    clock.spend(characters)?;
    let found = languages.runs(text, language)?;
    let units = utf16_offsets(text);
    let unit = |byte: usize| units.get(byte).copied().unwrap_or(0);
    let mut out = Vec::with_capacity(found.len().saturating_mul(RUN_INTS).saturating_mul(size_of::<i32>()));
    for (start, end, set) in found {
        for value in [unit(start), unit(end), usize::from(set)] {
            out.extend_from_slice(&i32::try_from(value).unwrap_or(i32::MAX).to_le_bytes());
        }
    }
    Ok(Reply::Bytes(out))
}

/// For each byte offset of `text` and the end, the UTF-16 offset of the
/// character it lies in, in one pass.
fn utf16_offsets(text: &str) -> Vec<usize> {
    let mut units = Vec::with_capacity(text.len().saturating_add(1));
    let mut count = 0_usize;
    for character in text.chars() {
        for _ in 0..character.len_utf8() {
            units.push(count);
        }
        count = count.saturating_add(character.len_utf16());
    }
    units.push(count);
    units
}

/// Reads `NtTextOptions`: the renderer (the page's when left out), the
/// language (the manifest's when left out) and the renderer's own text
/// options.
fn read_options<'v>(given: Option<(&'v Value, Path)>, page_renderer: Renderer, page_language: &str) -> Result<Measure<'v>, Reply> {
    let mut renderer = page_renderer;
    let mut language = String::new();
    let mut options = None;
    if let Some((value, at)) = given {
        let mut fields = Fields::of(value, &at)?;
        if let Some((name, name_at)) = fields.optional("renderer") {
            renderer = match json::one_of(name, &name_at, &RENDERERS)? {
                "regis" => Renderer::Regis,
                "naplps" => Renderer::Naplps,
                _ => Renderer::Teletext,
            };
        }
        if let Some((tag, tag_at)) = fields.optional("language") {
            json::text(tag, &tag_at)?.clone_into(&mut language);
        }
        let regis = fields.optional("regis");
        let naplps = fields.optional("naplps");
        fields.finish(&OPTION_MEMBERS)?;
        options = match (renderer, regis, naplps) {
            (Renderer::Regis, regis, None) => regis,
            (Renderer::Naplps, None, naplps) => naplps,
            (Renderer::Teletext, None, None) => None,
            (_, _, _) => return Err(at.type_error("only the renderer measured with takes its own text options")),
        };
    }
    Ok(Measure { renderer, language, page_language: page_language.to_owned(), options, languages: Languages::new(page_language) })
}

/// One piece of the text that a line may end after: a word with the
/// spaces or the hyphen that end it, or the text before a line feed.
struct Piece {
    /// Its first byte.
    start: usize,
    /// The byte after its last character that counts for width: trailing
    /// spaces hang past the line's end and are not measured.
    end_measured: usize,
    /// Whether a line feed follows it, forcing a break.
    forced: bool,
}

/// Cuts `text` into pieces: a break is allowed after a space or a hyphen,
/// and a line feed forces one (script-api.md section 3.10).
fn pieces(text: &str) -> Vec<Piece> {
    const LINE_FEED: char = '\n';
    const SPACE: char = ' ';
    const HYPHEN: char = '-';
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, character)) = chars.next() {
        let after = at.saturating_add(character.len_utf8());
        if character == LINE_FEED {
            out.push(Piece { start, end_measured: trimmed(text, start, at), forced: true });
            start = after;
        } else if character == HYPHEN || (character == SPACE && chars.peek().is_none_or(|(_, next)| *next != SPACE)) {
            out.push(Piece { start, end_measured: trimmed(text, start, after), forced: false });
            start = after;
        }
    }
    if start < text.len() || out.is_empty() {
        out.push(Piece { start, end_measured: trimmed(text, start, text.len()), forced: false });
    }
    out
}

/// The end of `text[start..end]` without its trailing spaces.
fn trimmed(text: &str, start: usize, end: usize) -> usize {
    text.get(start..end).map_or(end, |part| start.saturating_add(part.trim_end_matches(' ').len()))
}

/// The lines of `text` no wider than `width`, as byte ranges: greedy,
/// piece by piece; a piece wider than a line alone is cut at the width,
/// and a single character wider than the line takes a line of its own.
///
/// A span of more than `MAX_TEXT_CHARS` characters (1,000, the engine's
/// bound on one run of text, `MAX_PART_CHARACTERS`) is taken not to fit
/// without being measured, since every measure refuses it. No renderer's
/// widest line holds that many characters of any width a set gives (40
/// cells; 960 pixels; the unit screen's width), so a line is at worst cut
/// earlier than it had to be by characters of no width, never made wider
/// than `width`.
///
/// The cut inside a piece is found by halving the characters left, each
/// trial measured, so a long word costs a few measures a line rather than
/// one a character. A width that grows with the characters, as every
/// renderer's does, makes it the greedy cut; whatever a measure does, a
/// cut is only ever made where the line was measured to fit, or after its
/// first character.
fn byte_lines(text: &str, at: &Path, width: f64, measure: &Measure<'_>, clock: &mut Clock) -> Result<Vec<(usize, usize)>, Reply> {
    let mut fits = |start: usize, end: usize| -> Result<bool, Reply> {
        let span = text.get(start..end).unwrap_or("");
        // More bytes than MAX_TEXT_CHARS characters of the longest UTF-8
        // can hold is more characters, known without counting them: a
        // long word's rest is refused at once, not counted a line at a
        // time (RFC 3629 section 3, at most four bytes a character).
        if span.len() > MAX_TEXT_CHARS.saturating_mul(char::MAX_LEN_UTF8) || span.chars().nth(MAX_TEXT_CHARS).is_some() {
            return Ok(false);
        }
        Ok(measure.width(span, at, clock)? <= width)
    };
    let mut lines: Vec<(usize, usize)> = Vec::new();
    let mut line: Option<(usize, usize)> = None;
    for piece in pieces(text) {
        if let Some((start, end)) = line {
            if fits(start, piece.end_measured)? {
                line = Some((start, piece.end_measured));
            } else {
                lines.push((start, end));
                line = None;
            }
        }
        if line.is_none() {
            let mut start = piece.start;
            loop {
                if fits(start, piece.end_measured)? {
                    line = Some((start, piece.end_measured));
                    break;
                }
                // The character boundaries after `start` within the piece
                // that no mark written over the character before it
                // follows (a combining mark, a kana voicing mark), so that
                // a mark stays with its letter; the last that fits, found by halving,
                // else the first letter with its marks, fitting or not.
                let span = text.get(start..piece.end_measured).unwrap_or("");
                let mut boundaries = span
                    .char_indices()
                    .map(|(offset, character)| offset.saturating_add(character.len_utf8()))
                    .filter(|end| !span.get(*end..).and_then(|rest| rest.chars().next()).is_some_and(attached))
                    .map(|end| start.saturating_add(end))
                    // A span past MAX_TEXT_CHARS never fits, so no cut lies
                    // past the first MAX_TEXT_CHARS + 1 boundaries.
                    .take(MAX_TEXT_CHARS.saturating_add(1));
                let Some(first) = boundaries.next() else {
                    line = Some((start, start));
                    break;
                };
                // The boundaries are read only as far as the search goes,
                // so a line costs its own length, not the rest of the
                // piece's (a text cut into many short lines is linear).
                let mut ends = vec![first];
                let mut end_at = |index: usize, ends: &mut Vec<usize>| -> Option<usize> {
                    while ends.len() <= index {
                        ends.push(boundaries.next()?);
                    }
                    ends.get(index).copied()
                };
                // Galloping: 1, 2, 4 ... boundaries until one does not fit or
                // the boundaries end, the last of which does not fit (the
                // whole piece, or a span past MAX_TEXT_CHARS, was tried);
                // then halving between the last that fit and it.
                let (mut low, mut high) = (0_usize, 1_usize);
                loop {
                    match end_at(high, &mut ends) {
                        Some(end) if fits(start, end)? => {
                            low = high;
                            high = high.saturating_mul(2);
                        }
                        Some(_) => break,
                        None => {
                            high = ends.len().saturating_sub(1).max(low);
                            break;
                        }
                    }
                }
                // ends[high] does not fit, or is the last boundary, which
                // does not.
                while low.saturating_add(1) < high {
                    let middle = low.saturating_add(high.saturating_sub(low) / 2);
                    if fits(start, end_at(middle, &mut ends).unwrap_or(first))? {
                        low = middle;
                    } else {
                        high = middle;
                    }
                }
                // At `low` 0 the first letter goes alone with its marks,
                // fitting or not: the line runs over rather than leave a
                // mark to start the next.
                let end = ends.get(low).copied().unwrap_or(first);
                lines.push((start, end));
                check_lines(lines.len())?;
                start = end;
                if start >= piece.end_measured {
                    break;
                }
            }
        }
        if piece.forced {
            lines.extend(line.take());
        }
        check_lines(lines.len())?;
    }
    lines.extend(line);
    check_lines(lines.len())?;
    Ok(lines)
}

/// A wrap's width, within its renderer's bounds (section 10.2):
/// [`Measure::least`] to [`Measure::most`], and above 0.
fn wrap_width(width: &Value, at: &Path, measure: &Measure<'_>) -> Result<f64, Reply> {
    let width = json::number(width, at, measure.least(), measure.most(), true, "TEXT_WRAP_WIDTH")?;
    if width <= 0.0 {
        return Err(at.range("TEXT_WRAP_WIDTH", "a width is above 0"));
    }
    Ok(width)
}

/// Refuses more lines than `MAX_WRAP_LINES`.
fn check_lines(count: usize) -> Result<(), Reply> {
    if count > MAX_WRAP_LINES {
        return Err(Reply::Range(format!("MAX_WRAP_LINES: nt.text.wrap: more than {MAX_WRAP_LINES} lines")));
    }
    Ok(())
}

/// `text` wrapped to `width`, as line starts and ends in UTF-16 code units.
fn wrap(text: &str, at: &Path, width: f64, measure: &Measure<'_>, clock: &mut Clock) -> Result<Vec<(usize, usize)>, Reply> {
    let lines = byte_lines(text, at, width, measure, clock)?;
    let units = utf16_offsets(text);
    let total = units.last().copied().unwrap_or(0);
    Ok(lines.into_iter().map(|(start, end)| (units.get(start).copied().unwrap_or(total), units.get(end).copied().unwrap_or(total))).collect())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::arithmetic_side_effects, clippy::panic, reason = "tests")]

    use super::*;
    use neoteletext_core::charset::language::language_value;
    use std::time::Duration;

    fn teletext() -> Measure<'static> {
        Measure { renderer: Renderer::Teletext, language: String::new(), page_language: "en".to_owned(), options: None, languages: Languages::new("en") }
    }

    fn lines(text: &str, width: f64) -> Vec<(usize, usize)> {
        wrap(text, &Path::root("test"), width, &teletext(), &mut Clock::new(None)).unwrap()
    }

    /// `runs`'s triples, read back from the `Int32Array`'s bytes.
    fn runs_of(text: &str, language: Option<&str>) -> Result<Vec<[i32; 3]>, Reply> {
        let tag = language.map(|tag| Value::Text(tag.to_owned()));
        let reply = runs(text, tag.as_ref().map(|value| (value, Path::root("test"))), "en", &mut Clock::new(None))?;
        let Reply::Bytes(bytes) = reply else { panic!("runs gave {reply:?}") };
        Ok(bytes.as_chunks::<4>().0.chunks(3).map(|triple| [0, 1, 2].map(|at| i32::from_le_bytes(triple[at]))).collect())
    }

    /// The runs cover the text from 0 to its UTF-16 length, in order,
    /// with no gap or overlap and no two neighbours of one set.
    fn assert_cover(found: &[[i32; 3]], text: &str) {
        let mut at = 0;
        for (index, [start, end, set]) in found.iter().copied().enumerate() {
            assert_eq!(start, at, "run {index} starts where the last ended");
            assert!(end > start, "run {index} is not empty");
            if index > 0 {
                assert_ne!(found[index - 1][2], set, "runs {} and {index} are of one set", index - 1);
            }
            at = end;
        }
        assert_eq!(usize::try_from(at).unwrap(), text.encode_utf16().count());
    }

    #[test]
    fn breaks_after_spaces_and_hyphens_and_at_line_feeds() {
        assert_eq!(lines("the quick brown fox", 10.0), vec![(0, 9), (10, 19)]);
        assert_eq!(lines("well-known words", 6.0), vec![(0, 5), (5, 10), (11, 16)]);
        assert_eq!(lines("a\nb", 10.0), vec![(0, 1), (2, 3)]);
    }

    #[test]
    fn a_word_wider_than_the_line_is_cut_at_the_width() {
        assert_eq!(lines("abcdefghij", 4.0), vec![(0, 4), (4, 8), (8, 10)]);
    }

    #[test]
    fn offsets_are_utf16_code_units() {
        // "é" is two bytes of UTF-8 and one code unit of UTF-16.
        assert_eq!(lines("café au", 4.0), vec![(0, 4), (5, 7)]);
    }

    /// A word longer than `MAX_TEXT_CHARS`, which every measure refuses
    /// whole, is wrapped and not refused, every line within the width
    /// (the measure used to throw `RangeError MAX_TEXT_CHARS` for it).
    #[test]
    fn a_word_longer_than_the_measure_takes_is_wrapped() {
        let word = "x".repeat(MAX_TEXT_CHARS * 3 + 7);
        let found = lines(&word, 40.0);
        assert_eq!(found.len(), (MAX_TEXT_CHARS * 3 + 7).div_ceil(40));
        let mut at = 0;
        for (start, end) in found {
            assert_eq!(start, at);
            assert!(end - start <= 40 && end > start);
            at = end;
        }
        assert_eq!(at, word.len());
    }

    #[test]
    fn runs_of_one_set_are_one_run_and_offsets_are_utf16() {
        let english = i32::from(language_value("en", true).unwrap());
        // "é" is written with a mark over the page's own set, so the whole
        // text is one run; the run ends at the UTF-16 length.
        assert_eq!(runs_of("café au lait", None).unwrap(), vec![[0, 12, english]]);
        assert_eq!(runs_of("", None).unwrap(), Vec::<[i32; 3]>::new());
    }

    /// Russian text with a Latin word: the encoder writes the Latin word
    /// through Latin English (TODO-2343, DEC-2473), so the runs change set
    /// there and back, and cover the text in order.
    #[test]
    fn runs_follow_the_sets_the_encoder_chooses() {
        let (english, russian) = (i32::from(language_value("en", true).unwrap()), i32::from(language_value("ru", true).unwrap()));
        let text = "Привет world Привет";
        let found = runs_of(text, Some("ru")).unwrap();
        assert_cover(&found, text);
        let set_at = |unit: i32| found.iter().find(|[start, end, _]| (*start..*end).contains(&unit)).unwrap()[2];
        assert_eq!(set_at(0), russian);
        assert_eq!(set_at(7), english, "the w of world");
        assert_eq!(set_at(18), russian);
    }

    /// A text longer than a row is encoded a row's characters at a time
    /// and its runs still cover it whole.
    #[test]
    fn runs_cover_a_text_longer_than_a_row() {
        let text = "Привет world ".repeat(12);
        let found = runs_of(&text, Some("ru")).unwrap();
        assert_cover(&found, &text);
    }

    #[test]
    fn runs_refuse_a_text_past_max_text_chars_before_encoding() {
        let text = "a".repeat(MAX_TEXT_CHARS + 1);
        match runs_of(&text, None) {
            Err(Reply::Range(message)) => assert!(message.starts_with("MAX_TEXT_CHARS"), "{message}"),
            other => panic!("{other:?}"),
        }
    }

    /// The limits audit's T-7 (DEC-8338): a measure of
    /// `MAX_MEASURE_STRINGS` strings and a wrap into `MAX_WRAP_LINES` lines
    /// are given, each result within `MAX_RESULT_BYTES`; one more is
    /// refused by name. The times are printed, the measurement the bounds
    /// record.
    #[test]
    fn measure_and_wrap_at_their_bounds() {
        let strings = vec![Value::Text("HELLO WORLD".to_owned()); MAX_MEASURE_STRINGS];
        let started = std::time::Instant::now();
        let Reply::Bytes(widths) = measure_strings(&strings, &Path::root("test"), &teletext(), &mut Clock::new(None)).unwrap() else { panic!("no widths") };
        let measured = started.elapsed();
        assert_eq!(widths.len(), MAX_MEASURE_STRINGS * 8);
        assert!(widths.len() <= crate::limits::MAX_RESULT_BYTES);
        let more = vec![Value::Text(String::new()); MAX_MEASURE_STRINGS + 1];
        let refused = measure_strings(&more, &Path::root("test"), &teletext(), &mut Clock::new(None));
        assert!(matches!(&refused, Err(Reply::Range(message)) if message.contains("MAX_MEASURE_STRINGS")), "{refused:?}");
        let text = "a".repeat(MAX_WRAP_LINES);
        let started = std::time::Instant::now();
        assert_eq!(lines(&text, 1.0).len(), MAX_WRAP_LINES);
        let wrapped = started.elapsed();
        let longer = "a".repeat(MAX_WRAP_LINES + 1);
        assert!(wrap(&longer, &Path::root("test"), 1.0, &teletext(), &mut Clock::new(None)).is_err());
        let words = "word ".repeat(MAX_WRAP_LINES / 2);
        let started = std::time::Instant::now();
        let found = lines(&words, 9.0).len();
        let wrapped_words = started.elapsed();
        println!(
            "measure of {MAX_MEASURE_STRINGS} strings of 11 characters: {measured:?}; wrap of {MAX_WRAP_LINES} characters into as many lines: {wrapped:?}; wrap of {} words into {found} lines: {wrapped_words:?}",
            MAX_WRAP_LINES / 2
        );
    }

    /// A deadline already passed stops a long wrap at the next read of the
    /// clock, and the call fails rather than finishing.
    #[test]
    fn the_clock_stops_a_long_call() {
        let past = crate::clock::now().checked_sub(Duration::from_secs(1)).unwrap();
        let mut clock = Clock::new(Some(past));
        let text = "word ".repeat(crate::graphics::GRAPHICS_CHECK_UNITS);
        assert!(wrap(&text, &Path::root("test"), 40.0, &teletext(), &mut clock).is_err());
        assert!(clock.expired());
    }

    /// A measure of `renderer` with no options, the page in English.
    fn measure_of(renderer: Renderer) -> Measure<'static> {
        Measure { renderer, language: String::new(), page_language: "en".to_owned(), options: None, languages: Languages::new("en") }
    }

    /// A wrap so narrow that a cut could fall between a letter and its
    /// combining mark (U+0300 to U+036F) keeps the mark with its letter
    /// and does not throw: a line runs over its width rather than start
    /// with a mark no letter carries. Every renderer's measure, at its
    /// least width.
    #[test]
    fn a_narrow_wrap_keeps_a_combining_mark_with_its_letter() {
        // "e" with a combining acute, three times: nine bytes, three
        // letters each followed by its two-byte mark.
        let text = "e\u{301}e\u{301}e\u{301}";
        let starts_on_a_mark = |lines: &[(usize, usize)]| lines.iter().any(|(start, _)| text.encode_utf16().nth(*start) == Some(0x301));
        for (renderer, width) in [(Renderer::Teletext, 1.0), (Renderer::Regis, 1.0), (Renderer::Naplps, 0.001)] {
            let found = wrap(text, &Path::root("test"), width, &measure_of(renderer), &mut Clock::new(None));
            let found = found.unwrap_or_else(|reply| panic!("{renderer:?} at width {width}: {reply:?}"));
            assert!(!starts_on_a_mark(&found), "{renderer:?}: a line starts on a mark: {found:?}");
            assert_eq!(found, vec![(0, 2), (2, 4), (4, 6)], "{renderer:?}: each letter with its mark");
        }
    }

    /// The width of a wrap measured in cells is 1 to 80, the widest grid
    /// of cells (NAPLPS's), since the text tools serve every renderer; in
    /// ReGIS pixels 1 to 960; for NAPLPS above 0 and at most 1.
    #[test]
    fn a_wraps_width_is_within_its_renderers_bounds() {
        let checked = |renderer: Renderer, width: f64| wrap_width(&Value::Number(width), &Path::root("test"), &measure_of(renderer));
        let refused = |renderer: Renderer, width: f64| {
            let reply = wrap_width(&Value::Number(width), &Path::root("test"), &measure_of(renderer)).expect_err("refused");
            assert!(matches!(&reply, Reply::Range(message) if message.starts_with("TEXT_WRAP_WIDTH")), "{renderer:?} {width}: {reply:?}");
        };
        for width in [1.0, 40.0, 80.0] {
            assert!(checked(Renderer::Teletext, width).is_ok(), "{width} cells");
        }
        refused(Renderer::Teletext, 0.5);
        refused(Renderer::Teletext, 81.0);
        assert!(checked(Renderer::Regis, 1.0).is_ok() && checked(Renderer::Regis, 960.0).is_ok());
        refused(Renderer::Regis, 0.5);
        refused(Renderer::Regis, 961.0);
        assert!(checked(Renderer::Naplps, 0.01).is_ok() && checked(Renderer::Naplps, 1.0).is_ok());
        refused(Renderer::Naplps, 0.0);
        refused(Renderer::Naplps, 1.5);
    }
}
