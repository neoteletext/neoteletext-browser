//! The text tools `nt.text.measure` and `nt.text.wrap` (script-api.md
//! section 3.10; DEC-7699 item 10's G3; operations 401 and 402):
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

use super::{Host, Ints, Payload, Reply, text_of};
use crate::json::{self, Fields, Path, Value};
use crate::ops::Op;
use crate::teletext::text::Languages;
use protocol::script::ContextId;
use protocol::script::Renderer;

/// The most strings one `measure` call takes (script-api.md section 10.6,
/// a starting value of DEC-7699 item 10's G3).
pub const MAX_MEASURE_STRINGS: usize = 1024;
/// The most lines one `wrap` call gives (script-api.md section 10.6, a
/// starting value of DEC-7699 item 10's G3).
pub const MAX_WRAP_LINES: usize = 8192;
/// The widest teletext line: the Level 1 page's 40 columns (EN 300 706
/// clause 12.2).
const TELETEXT_MOST_CELLS: f64 = 40.0;
/// The widest ReGIS line: the screen's 960 pixels (DEC-7789).
const REGIS_MOST_PIXELS: f64 = 960.0;
/// The widest NAPLPS line: the unit screen's width, 1 (ANSI X3.110
/// clause 4.2.2).
const NAPLPS_MOST_WIDTH: f64 = 1.0;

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
    /// unit.
    fn width(&self, text: &str, at: &Path) -> Result<f64, Reply> {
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

    /// The widest a line may be, in the renderer's unit.
    const fn most(&self) -> f64 {
        match self.renderer {
            Renderer::Teletext => TELETEXT_MOST_CELLS,
            Renderer::Regis => REGIS_MOST_PIXELS,
            Renderer::Naplps => NAPLPS_MOST_WIDTH,
        }
    }
}

impl Host {
    /// Operations 401 `TEXT_MEASURE` and 402 `TEXT_WRAP`.
    pub(super) fn text_tool(&mut self, context: ContextId, op: Op, ints: &Ints<'_>, payload: Payload<'_>) -> Result<Reply, Reply> {
        let [] = ints.exactly()?;
        let call = if op == Op::TEXT_MEASURE { "nt.text.measure" } else { "nt.text.wrap" };
        let document = json::parse(call, text_of(op, payload)?.as_bytes())?;
        let root = Path::root(call);
        let held = self.context(context).ok_or_else(|| Reply::Error("no such context".to_owned()))?;
        let (page_renderer, page_language) = (held.open.renderer, held.open.language.clone());
        let mut fields = Fields::of(&document, &root)?;
        let measure = read_options(fields.optional("options"), page_renderer, &page_language)?;
        if op == Op::TEXT_MEASURE {
            let (strings, at) = fields.required("strings")?;
            fields.finish(&["strings", "options"])?;
            let strings = json::list(strings, &at)?;
            if strings.len() > MAX_MEASURE_STRINGS {
                return Err(at.range("MAX_MEASURE_STRINGS", &format!("{} strings; at most {MAX_MEASURE_STRINGS} a call", strings.len())));
            }
            let mut out = Vec::with_capacity(strings.len().saturating_mul(size_of::<f64>()));
            for (index, string) in strings.iter().enumerate() {
                let item = at.item(index);
                let width = measure.width(json::text(string, &item)?, &item)?;
                out.extend_from_slice(&width.to_le_bytes());
            }
            Ok(Reply::Bytes(out))
        } else {
            let (text, text_at) = fields.required("text")?;
            let (width, width_at) = fields.required("width")?;
            fields.finish(&["text", "width", "options"])?;
            let text = json::text(text, &text_at)?;
            let width = json::number(width, &width_at, 0.0, measure.most(), true, "TEXT_WRAP_WIDTH")?;
            if width <= 0.0 {
                return Err(width_at.range("TEXT_WRAP_WIDTH", "a width is above 0"));
            }
            let lines = wrap(text, &text_at, width, &measure)?;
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
/// character by character, and a single character wider than the line
/// takes a line of its own.
fn byte_lines(text: &str, at: &Path, width: f64, measure: &Measure<'_>) -> Result<Vec<(usize, usize)>, Reply> {
    let fits = |start: usize, end: usize| -> Result<bool, Reply> { Ok(measure.width(text.get(start..end).unwrap_or(""), at)? <= width) };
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
            let mut end = start;
            if fits(start, piece.end_measured)? {
                end = piece.end_measured;
            } else {
                for (offset, character) in text.get(piece.start..piece.end_measured).unwrap_or("").char_indices() {
                    let next = piece.start.saturating_add(offset).saturating_add(character.len_utf8());
                    if end > start && !fits(start, next)? {
                        lines.push((start, end));
                        start = end;
                    }
                    end = next;
                }
            }
            line = Some((start, end));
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

/// Refuses more lines than `MAX_WRAP_LINES`.
fn check_lines(count: usize) -> Result<(), Reply> {
    if count > MAX_WRAP_LINES {
        return Err(Reply::Range(format!("MAX_WRAP_LINES: nt.text.wrap: more than {MAX_WRAP_LINES} lines")));
    }
    Ok(())
}

/// `text` wrapped to `width`, as line starts and ends in UTF-16 code units.
fn wrap(text: &str, at: &Path, width: f64, measure: &Measure<'_>) -> Result<Vec<(usize, usize)>, Reply> {
    let lines = byte_lines(text, at, width, measure)?;
    // Byte offsets to UTF-16 offsets, in one pass over the text.
    let mut units = Vec::with_capacity(text.len().saturating_add(1));
    let mut count = 0_usize;
    for character in text.chars() {
        for _ in 0..character.len_utf8() {
            units.push(count);
        }
        count = count.saturating_add(character.len_utf16());
    }
    units.push(count);
    Ok(lines.into_iter().map(|(start, end)| (units.get(start).copied().unwrap_or(count), units.get(end).copied().unwrap_or(count))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn teletext() -> Measure<'static> {
        Measure { renderer: Renderer::Teletext, language: String::new(), page_language: "en".to_owned(), options: None, languages: Languages::new("en") }
    }

    fn lines(text: &str, width: f64) -> Vec<(usize, usize)> {
        wrap(text, &Path::root("test"), width, &teletext()).unwrap()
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
}
