//! The lines of a page's source for the developer console's Source tab
//! (`settings-home-console-proxy.md` section 3.3, DEC-8160, REQ-8161 to
//! REQ-8167): each line bounded as it is made, the whole bounded, and
//! every character a reader could not see written as an escape that
//! shows it (`view-source-security.md` finding V4).

use std::fmt::Write as _;

use interface_core::editor::hidden;
use protocol::source::{MAX_SOURCE_BYTES, MAX_SOURCE_LINE, MAX_SOURCE_LINES, MAX_SOURCE_LINES_PER_MESSAGE, SourceKind, SourceLine, SourcePart};

/// What the source says where it is cut.
pub const CUT_NOTE: &str = "The source is cut here: it is longer than the console shows";
/// What a line says where it is cut, after the part kept.
const LINE_CUT: &str = " [line cut]";
/// The columns a tab advances to the next multiple of, as most editors
/// show a script's tabs.
pub const SOURCE_TAB_WIDTH: usize = 4;
/// The bytes below the space that are controls: an escape writes each.
const FIRST_PRINTABLE: char = ' ';

/// A page's source being written: its lines, within the bounds.
#[derive(Debug, Default)]
pub struct SourceWriter {
    lines: Vec<SourceLine>,
    bytes: usize,
    cut: bool,
}

impl SourceWriter {
    /// An empty source.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A section's heading.
    pub fn heading(&mut self, text: &str) {
        self.push(SourceKind::Heading, text);
    }

    /// The browser's own statement.
    pub fn note(&mut self, text: &str) {
        self.push(SourceKind::Note, text);
    }

    /// A line of the page's, its picture's, its scripts' or its channel's
    /// text, already escaped.
    pub fn text(&mut self, text: &str) {
        self.push(SourceKind::Text, text);
    }

    /// Whether the source was cut: nothing more is written.
    #[must_use]
    pub const fn is_cut(&self) -> bool {
        self.cut
    }

    /// Adds a line, cut to [`MAX_SOURCE_LINE`] bytes; past the source's
    /// bounds, the note that it is cut, once, and nothing more.
    fn push(&mut self, kind: SourceKind, text: &str) {
        if self.cut {
            return;
        }
        let text = cut_line(text);
        let fits_lines = self.lines.len().saturating_add(2) <= MAX_SOURCE_LINES;
        let fits_bytes = self.bytes.saturating_add(text.len()).saturating_add(CUT_NOTE.len()) <= MAX_SOURCE_BYTES;
        if !fits_lines || !fits_bytes {
            self.cut = true;
            self.lines.push(SourceLine { kind: SourceKind::Note, text: CUT_NOTE.into() });
            return;
        }
        self.bytes = self.bytes.saturating_add(text.len());
        self.lines.push(SourceLine { kind, text });
    }

    /// The source as the parts of one answer, the last marked, at most
    /// [`MAX_SOURCE_LINES_PER_MESSAGE`] lines each; one empty part for an
    /// empty source.
    #[must_use]
    pub fn into_parts(self, generation: u32) -> Vec<SourcePart> {
        let mut parts: Vec<SourcePart> =
            self.lines.chunks(MAX_SOURCE_LINES_PER_MESSAGE).map(|lines| SourcePart { generation, last: false, lines: lines.to_vec() }).collect();
        match parts.last_mut() {
            Some(last) => last.last = true,
            None => parts.push(SourcePart { generation, last: true, lines: Vec::new() }),
        }
        parts
    }

    /// The lines written.
    #[cfg(test)]
    #[must_use]
    pub fn lines(&self) -> &[SourceLine] {
        &self.lines
    }
}

/// `text` within [`MAX_SOURCE_LINE`] bytes, cut on a character boundary
/// with a mark that it was.
fn cut_line(text: &str) -> String {
    if text.len() <= MAX_SOURCE_LINE {
        return text.to_owned();
    }
    let room = MAX_SOURCE_LINE.saturating_sub(LINE_CUT.len());
    let end = (0..=room).rev().find(|&end| text.is_char_boundary(end)).unwrap_or(0);
    let mut cut = text.get(..end).unwrap_or_default().to_owned();
    cut.push_str(LINE_CUT);
    cut
}

/// `text` with every character a reader could not see written so that
/// it shows: a control below the space as `\xNN`, any other control or
/// invisible character (those the trusted core's cleaning removes) as
/// `\u{NNNN}`, and a backslash doubled, so that an escape in the text is
/// told from one written here. A tab is written as spaces to the next
/// multiple of [`SOURCE_TAB_WIDTH`] columns.
#[must_use]
pub fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut column = 0_usize;
    for character in text.chars() {
        if character == '\t' {
            let spaces = SOURCE_TAB_WIDTH.saturating_sub(column % SOURCE_TAB_WIDTH);
            out.extend(std::iter::repeat_n(' ', spaces));
            column = column.saturating_add(spaces);
            continue;
        }
        let before = out.len();
        if character == '\\' {
            out.push_str("\\\\");
        } else if character < FIRST_PRINTABLE {
            let _ = write!(out, "\\x{:02X}", u32::from(character));
        } else if hidden(character) {
            let _ = write!(out, "\\u{{{:04X}}}", u32::from(character));
        } else {
            out.push(character);
        }
        column = column.saturating_add(out.len().saturating_sub(before).min(1));
    }
    out
}

/// Bytes as text, each outside printable ASCII written as `\xNN` and a
/// backslash doubled: a TTI line's or a ReGIS command's bytes, which are
/// not UTF-8 text.
#[must_use]
pub fn escaped_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        match byte {
            b'\\' => out.push_str("\\\\"),
            b' '..=b'~' => out.push(char::from(byte)),
            _ => {
                let _ = write!(out, "\\x{byte:02X}");
            }
        }
    }
    out
}

/// Lines of `source`, a script's text, numbered as the script host numbers
/// them (REQ-8165), so that a line the Log tab names is the line numbered
/// so here: QuickJS, which evaluates the text whole, ends a line at a line
/// feed, a carriage return and line feed together, or a carriage return
/// alone (quickjs-ng 0.18.0, `quickjs.c`, `next_token`'s "accept DOS and
/// MAC newline sequences"), and so does this. Inside a block comment it
/// counts a line feed alone, and in code it counts U+2028 and U+2029 too:
/// those are shown as escapes, so that where the counts part is seen. Each
/// line is escaped.
pub fn numbered(source: &str, out: &mut SourceWriter) {
    let mut lines = Vec::new();
    let mut rest = source;
    while let Some(end) = rest.find(['\r', '\n']) {
        lines.push(rest.get(..end).unwrap_or_default());
        let after = if rest.get(end..).is_some_and(|tail| tail.starts_with("\r\n")) { end.saturating_add(2) } else { end.saturating_add(1) };
        rest = rest.get(after..).unwrap_or_default();
    }
    lines.push(rest);
    let width = lines.len().to_string().len();
    for (number, line) in (1_usize..).zip(lines) {
        if out.is_cut() {
            return;
        }
        out.text(&format!("{number:>width$}  {}", escaped(line)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// REQ-8165 and finding V4: a right-to-left override, a zero-width
    /// space and an escape character are written so that they show, a
    /// backslash is doubled, and a tab is spaces to the next tab stop.
    #[test]
    fn hidden_characters_are_shown_as_escapes() {
        assert_eq!(escaped("a\u{202e}b\u{200b}c\u{1b}d\\e"), "a\\u{202E}b\\u{200B}c\\x1Bd\\\\e");
        assert_eq!(escaped("ab\tc"), "ab  c");
        assert_eq!(escaped("\tx"), "    x");
        assert_eq!(escaped_bytes(b"PN,10000\x1b\\\x80"), "PN,10000\\x1B\\\\\\x80");
    }

    /// REQ-8165: lines are numbered from 1 as QuickJS numbers them, at a
    /// line feed, a carriage return and line feed, or a carriage return
    /// alone; a last line feed makes an empty last line; U+2028 is shown.
    #[test]
    fn script_lines_are_numbered_as_quickjs_numbers_them() {
        let mut out = SourceWriter::new();
        numbered("let a = 1;\r\nlet b = 2;\nthrow b;\rx\u{2028}y\n", &mut out);
        let texts: Vec<&str> = out.lines().iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, ["1  let a = 1;", "2  let b = 2;", "3  throw b;", "4  x\\u{2028}y", "5  "]);
    }

    /// REQ-8167 item 3: a source past its bounds ends with one note, and
    /// a line past its bound is cut with a mark.
    #[test]
    fn the_source_is_bounded() {
        let mut out = SourceWriter::new();
        let long = "y".repeat(MAX_SOURCE_LINE * 2);
        out.text(&long);
        assert!(out.lines()[0].text.len() <= MAX_SOURCE_LINE && out.lines()[0].text.ends_with(LINE_CUT));
        for _ in 0..=MAX_SOURCE_LINES {
            out.text("z");
        }
        assert!(out.is_cut());
        assert_eq!(out.lines().len(), MAX_SOURCE_LINES);
        assert_eq!(out.lines().last().map(|line| line.text.as_str()), Some(CUT_NOTE));
        let parts = out.into_parts(4);
        assert_eq!(parts.len(), MAX_SOURCE_LINES.div_ceil(MAX_SOURCE_LINES_PER_MESSAGE));
        assert!(parts.iter().all(|part| part.generation == 4 && part.lines.len() <= MAX_SOURCE_LINES_PER_MESSAGE));
        assert!(parts.iter().rev().skip(1).all(|part| !part.last) && parts.last().is_some_and(|part| part.last));
    }
}
