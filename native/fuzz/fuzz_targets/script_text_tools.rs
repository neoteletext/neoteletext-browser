//! The text tools at the host call (script-api.md section 3.10 and
//! operations 400 to 402 of section 10.2; DEC-7699 item 10's G3; section
//! 11.4 asks a target of every reader, and a script's arguments are
//! outside input): `nt.text.runs`, `nt.text.measure` and `nt.text.wrap`
//! with arbitrary UTF-8 text, strings, widths and options, from either
//! context, on teletext, ReGIS and NAPLPS pages in several languages.
//!
//! Nothing panics, and:
//! - `runs` gives whole triples whose starts and ends lie on UTF-16
//!   code-unit boundaries of the text (never inside a surrogate pair) and
//!   cover it from 0 to its end in order, with no gap, no overlap, no
//!   empty run and no two neighbours of one set; each set is the Table 32
//!   value of one of the engine's languages (EN 300 706 Table 32);
//! - `measure` gives one finite, non-negative width a string;
//! - `wrap` gives pairs of offsets in order, each on a code-unit boundary
//!   and inside the text, each line no wider than the width when measured
//!   by `measure` with the same options, unless it is a single letter,
//!   its marks with it, which `wrap` never parts;
//! - a refused call changes nothing the host holds: the budget report is
//!   the same before and after it.
#![no_main]

use libfuzzer_sys::fuzz_target;
use neoteletext_core::charset::language::{LANGUAGES, language_value};
use neoteletext_script::host::{Host, Payload, Reply};
use neoteletext_script::ops::Op;
use protocol::script::{ContextFlags, ContextId, ContextOpen, Level, Renderer};

/// The most calls one input gives.
const MAX_CALLS: usize = 64;
/// The longest text one call gives: past `MAX_TEXT_CHARS` (1,000) for
/// `runs`, and enough for several hundred lines of `wrap`.
const MAX_TEXT_BYTES: usize = 8192;
/// The most strings one `measure` gives.
const MAX_STRINGS: usize = 24;
/// Pieces the text is built from: spaces, hyphens and line feeds where
/// lines break, Latin with marks, Greek, Cyrillic, Hebrew, Arabic and its
/// ligature, kana with voicing marks, a combining mark alone, an emoji
/// (a surrogate pair in UTF-16) and what no set shows.
const PIECES: [&str; 18] = [
    " ", "  ", "-", "\n", "word", "caf\u{e9}", "e\u{301}", "\u{3b1}\u{3b2}\u{3b3}", "\u{41f}\u{440}\u{438}", "\u{5e9}\u{5dc}\u{5d5}\u{5dd}", "\u{644}\u{627}", "\u{639}\u{631}\u{628}\u{64a}",
    "\u{304b}\u{3099}", "\u{ff76}\u{ff9e}", "\u{301}", "\u{1f600}", "12:30", "@#",
];
/// Languages a call or an opening names: the engine's, and one it has not.
const TAGS: [&str; 9] = ["en", "de", "ru", "el", "he", "ar", "ja", "pl", "xx"];
/// Widths at the edges of each renderer's range: none, the smallest, a
/// fraction, a cell, the teletext row, the ReGIS screen, past them, and
/// what is no number.
const WIDTHS: [f64; 12] = [0.0, -1.0, 0.25, 1.0, 1.5, 7.0, 40.0, 41.0, 960.0, 961.0, f64::NAN, f64::INFINITY];

/// How many letters a line holds, each with the marks written over it: the
/// combining marks U+0300 to U+036F and the four kana voicing marks, which
/// `wrap` keeps with the letter before them even past the width (the
/// wrapper's `attached`). A mark that starts the line counts as a letter.
fn letters(line: &str) -> usize {
    let mark = |character: char| matches!(character, '\u{300}'..='\u{36F}' | '\u{3099}' | '\u{309A}' | '\u{FF9E}' | '\u{FF9F}');
    line.chars().enumerate().filter(|(index, character)| *index == 0 || !mark(*character)).count()
}

/// Reads the input a piece at a time; past its end every read is zero.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn byte(&mut self) -> u8 {
        let Some((first, rest)) = self.0.split_first() else { return 0 };
        self.0 = rest;
        *first
    }

    /// A text of pieces, or now and then the input's own bytes where they
    /// are UTF-8.
    fn text(&mut self) -> String {
        let length = usize::from(self.byte()) * 32 + usize::from(self.byte() % 32);
        if self.byte().is_multiple_of(8) {
            let (raw, rest) = self.0.split_at(length.min(self.0.len()).min(MAX_TEXT_BYTES));
            self.0 = rest;
            return String::from_utf8_lossy(raw).into_owned();
        }
        let mut out = String::new();
        while out.len() < length.min(MAX_TEXT_BYTES) && !self.0.is_empty() {
            out.push_str(PIECES[usize::from(self.byte()) % PIECES.len()]);
        }
        out
    }

    /// The options, as JSON: none, a language, a renderer and its own
    /// options, or members the call does not know.
    fn options(&mut self) -> Option<String> {
        let tag = TAGS[usize::from(self.byte()) % TAGS.len()];
        match self.byte() % 8 {
            0 | 1 => None,
            2 | 3 => Some(format!("{{\"language\":\"{tag}\"}}")),
            4 => Some("{\"renderer\":\"teletext\"}".to_owned()),
            5 => Some(format!("{{\"renderer\":\"regis\",\"language\":\"{tag}\"}}")),
            6 => Some("{\"renderer\":\"naplps\"}".to_owned()),
            _ => Some("{\"colour\":1}".to_owned()),
        }
    }
}

fn opening(context: ContextId, input: &mut Bytes<'_>) -> ContextOpen {
    let choice = input.byte();
    ContextOpen {
        context,
        api: 3,
        renderer: [Renderer::Teletext, Renderer::Regis, Renderer::Naplps][usize::from(choice % 3)],
        level: Level::TwoFive,
        page: 0x100,
        subcode: 0,
        flags: ContextFlags::default(),
        tick_divisor: 1,
        language: TAGS[usize::from(choice / 3) % TAGS.len()].into(),
        channel_url: "https://example.test/chan/".into(),
        page_url: "https://example.test/chan/100.js".into(),
        script_url: "https://example.test/chan/page.js".into(),
        channel_title: "Example".into(),
        seed: [choice; 32],
        epoch_seconds: 1_800_000_000,
        zone_minutes: 0,
        keys: Vec::new(),
        sounds: Vec::new(),
        sound_files: Vec::new(),
        source_bytes: 10,
    }
}

/// A JSON string of `text`.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            control if u32::from(control) < 0x20 => {
                // JSON's escape of a control character: \u00 and its two
                // hexadecimal digits (RFC 8259 section 7).
                let value = u32::from(control);
                out.push_str("\\u00");
                out.extend([value >> 4, value & 0xF].into_iter().filter_map(|digit| char::from_digit(digit, 16)));
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// The whole numbers of an `Int32Array`'s bytes; none when they are not
/// whole numbers.
fn ints_of(bytes: &[u8]) -> Option<Vec<i32>> {
    let (words, rest) = bytes.as_chunks::<4>();
    rest.is_empty().then(|| words.iter().map(|word| i32::from_le_bytes(*word)).collect())
}

/// The UTF-16 offsets that lie between two code units of one character
/// of `text`: inside a surrogate pair.
fn inside_pairs(text: &str) -> Vec<i32> {
    let mut out = Vec::new();
    let mut at = 0_i32;
    for character in text.chars() {
        if character.len_utf16() == 2 {
            out.push(at + 1);
        }
        at += i32::try_from(character.len_utf16()).unwrap_or(0);
    }
    out
}

/// The Table 32 values of the engine's languages.
fn set_values() -> Vec<i32> {
    LANGUAGES
        .iter()
        .filter_map(|entry| {
            let (language, script) = entry.tag_parts();
            let tag = script.map_or_else(|| language.to_owned(), |script| format!("{language}-{script}"));
            language_value(&tag, true).map(i32::from)
        })
        .collect()
}

/// `text` from UTF-16 offset `start` to `end`.
fn slice16(text: &str, start: i32, end: i32) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let (start, end) = (usize::try_from(start).unwrap_or(0), usize::try_from(end).unwrap_or(0));
    String::from_utf16_lossy(units.get(start..end).unwrap_or(&[]))
}

fuzz_target!(|data: &[u8]| {
    let mut input = Bytes(data);
    let sets = set_values();
    let mut host = Host::new();
    host.open(opening(ContextId::Channel, &mut input), 10);
    host.open(opening(ContextId::Page, &mut input), 10);
    host.begin_step(0);
    host.begin_callback(ContextId::Page, None, 0);
    for _ in 0..MAX_CALLS {
        if input.0.is_empty() {
            break;
        }
        let context = if input.byte().is_multiple_of(4) { 1 } else { 2 };
        let budget = |host: &mut Host| host.call(context, Op::BUDGET.number(), &[], Payload::None);
        let before = budget(&mut host);
        let text = input.text();
        let options = input.options();
        let with_options = |document: String| match &options {
            Some(options) => format!("{{{document},\"options\":{options}}}"),
            None => format!("{{{document}}}"),
        };
        let units = i32::try_from(text.encode_utf16().count()).unwrap_or(i32::MAX);
        let pairs = inside_pairs(&text);
        let refused = match input.byte() % 3 {
            0 => {
                // Section 10.2's document: the text and a language, or a
                // member it does not know.
                let tag = TAGS[usize::from(input.byte()) % TAGS.len()];
                let document = match input.byte() % 4 {
                    0 => format!("{{\"text\":{}}}", quoted(&text)),
                    1 => format!("{{\"text\":{},\"options\":{{\"language\":\"{tag}\"}}}}", quoted(&text)),
                    _ => format!("{{\"text\":{},\"language\":\"{tag}\"}}", quoted(&text)),
                };
                let reply = host.call(context, Op::TEXT_RUNS.number(), &[], Payload::Text(document.as_bytes()));
                match reply {
                    Reply::Bytes(bytes) => {
                        let ints = ints_of(&bytes).unwrap_or_else(|| panic!("runs gave {} bytes", bytes.len()));
                        assert!(ints.len().is_multiple_of(3), "runs gave {} whole numbers", ints.len());
                        let mut at = 0;
                        let mut last_set = None;
                        for triple in ints.chunks(3) {
                            let [start, end, set] = [triple[0], triple[1], triple[2]];
                            assert!(start == at && end > start && end <= units, "the run {start} to {end} after {at} in {units} units");
                            assert!(!pairs.contains(&start) && !pairs.contains(&end), "a run's end inside a surrogate pair");
                            assert!(sets.contains(&set), "the set {set} is no language's");
                            assert!(last_set != Some(set), "two neighbouring runs of the set {set}");
                            last_set = Some(set);
                            at = end;
                        }
                        assert!(at == units, "the runs end at {at} of {units} units");
                        false
                    }
                    Reply::Range(_) | Reply::Type(_) => true,
                    other => panic!("runs gave {other:?}"),
                }
            }
            1 => {
                let count = usize::from(input.byte()) % MAX_STRINGS;
                let strings: Vec<String> = (0..count).map(|_| input.text().chars().take(64).collect()).collect();
                let list = strings.iter().map(|string| quoted(string)).collect::<Vec<_>>().join(",");
                let document = with_options(format!("\"strings\":[{list}]"));
                match host.call(context, Op::TEXT_MEASURE.number(), &[], Payload::Text(document.as_bytes())) {
                    Reply::Bytes(bytes) => {
                        let (widths, rest) = bytes.as_chunks::<8>();
                        assert!(rest.is_empty() && widths.len() == count, "measure gave {} bytes for {count} strings", bytes.len());
                        for width in widths.iter().map(|bytes| f64::from_le_bytes(*bytes)) {
                            assert!(width.is_finite() && width >= 0.0, "measure gave {width}");
                        }
                        false
                    }
                    Reply::Range(_) | Reply::Type(_) => true,
                    other => panic!("measure gave {other:?}"),
                }
            }
            _ => {
                let width = WIDTHS[usize::from(input.byte()) % WIDTHS.len()];
                // JSON has no NaN or infinity: those are written as text,
                // which the host refuses as no number.
                let written = if width.is_finite() { format!("{width}") } else { "\"wide\"".to_owned() };
                let document = with_options(format!("\"text\":{},\"width\":{written}", quoted(&text)));
                match host.call(context, Op::TEXT_WRAP.number(), &[], Payload::Text(document.as_bytes())) {
                    Reply::Bytes(bytes) => {
                        let ints = ints_of(&bytes).unwrap_or_else(|| panic!("wrap gave {} bytes", bytes.len()));
                        assert!(ints.len().is_multiple_of(2), "wrap gave {} whole numbers", ints.len());
                        let mut at = 0;
                        for pair in ints.chunks(2) {
                            let [start, end] = [pair[0], pair[1]];
                            assert!(at <= start && start <= end && end <= units, "the line {start} to {end} after {at} in {units} units");
                            assert!(!pairs.contains(&start) && !pairs.contains(&end), "a line's end inside a surrogate pair");
                            let line = slice16(&text, start, end);
                            if letters(&line) > 1 {
                                let document = with_options(format!("\"strings\":[{}]", quoted(&line)));
                                if let Reply::Bytes(measured) = host.call(context, Op::TEXT_MEASURE.number(), &[], Payload::Text(document.as_bytes())) {
                                    let measured = measured.as_chunks::<8>().0.first().map_or(0.0, |bytes| f64::from_le_bytes(*bytes));
                                    assert!(measured <= width, "the line {line:?} measures {measured}, past the width {width}");
                                }
                            }
                            at = end;
                        }
                        false
                    }
                    Reply::Range(_) | Reply::Type(_) => true,
                    other => panic!("wrap gave {other:?}"),
                }
            }
        };
        if refused {
            assert!(budget(&mut host) == before, "a refused call changed the budget report");
        }
    }
});
