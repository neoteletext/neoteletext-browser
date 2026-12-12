//! The running count of the page's local triplets (script-api.md section
//! 5.3; DEC-7699 item 10's G0; TODO-7705): arbitrary edits of the plane,
//! the overlay of marks and sets, the enhancement data, the settings,
//! the sixel bitmap's presents and cell programs, through the host call, in languages whose text needs
//! triplets.
//!
//! After every call, accepted or refused, the triplets the budget report
//! says are used (the running count, kept row by row) equal the length of
//! the full layout `enhancement.cost()` makes from the whole page, and
//! neither passes `LOCAL_TRIPLETS`: the incremental count is the full
//! layout's, by construction and here by test.
#![no_main]

use libfuzzer_sys::fuzz_target;
use neoteletext_script::host::{Host, Payload, Reply};
use neoteletext_script::ops::Op;
use neoteletext_script::teletext::limits::LOCAL_TRIPLETS;
use neoteletext_script::teletext::program::{CODES, COPY, FILL, RUNS};
use protocol::script::{ContextFlags, ContextId, ContextOpen, Level, Renderer};

/// The most calls one input gives.
const MAX_CALLS: usize = 256;
/// Whole numbers at the edges: rows 0, 1, 23 and 24, columns 39 and 40,
/// "not given", seven bits and past them, and the ends of the numbers.
const EDGES: [i32; 12] = [0, 1, -1, 22, 23, 24, 39, 40, 127, 128, i32::MAX, i32::MIN];
/// Text whose cells need triplets: marks, G2 characters, other sets.
const TEXTS: [&str; 7] = ["caf\u{e9} cr\u{e8}me", "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}", "\u{a3}5", "\u{3b1}\u{3b2}\u{3b3}", "\u{41f}\u{440}\u{438}", "PLAIN", "\u{2603}"];
/// Languages the page opens in.
const LANGUAGES: [&str; 3] = ["en", "de", "ru"];
/// `enhancement.put` documents: characters over the page, with a colour,
/// and a Level 1 fallback, each some triplets.
const ENHANCEMENTS: [&str; 3] = [r#"{"text":"\u00e9\u00e8"}"#, r#"{"text":"AB","style":{"foreground":5}}"#, r#"{"text":"\u00e9","style":{"fallback":"e"}}"#];
/// Settings that change how every row is laid out.
const SETTINGS: [&str; 3] = [r#"{"blackBackgroundColourSubstitution":true}"#, r#"{"blackBackgroundColourSubstitution":false}"#, r#"{"defaultRowColour":17}"#];

/// Reads the input a piece at a time; past its end every read is zero.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn byte(&mut self) -> u8 {
        let Some((first, rest)) = self.0.split_first() else { return 0 };
        self.0 = rest;
        *first
    }

    /// A whole number: mostly small, now and then an edge or any.
    fn int(&mut self) -> i32 {
        let choice = self.byte();
        match choice {
            0..=191 => i32::from(choice % 48) - 4,
            192..=247 => EDGES[usize::from(choice) % EDGES.len()],
            _ => i32::from_le_bytes([self.byte(), self.byte(), self.byte(), self.byte()]),
        }
    }
}

/// A page context's opening, teletext at Level 2.5 in `language`.
fn opening(context: ContextId, language: &str) -> ContextOpen {
    ContextOpen {
        context,
        api: 3,
        renderer: Renderer::Teletext,
        level: Level::TwoFive,
        page: 0x100,
        subcode: 0,
        flags: ContextFlags::default(),
        tick_divisor: 1,
        language: language.into(),
        channel_url: "https://example.test/chan/".into(),
        page_url: "https://example.test/chan/100.tti".into(),
        script_url: "https://example.test/chan/page.js".into(),
        channel_title: "Example".into(),
        seed: [0; 32],
        epoch_seconds: 1_800_000_000,
        zone_minutes: 0,
        keys: Vec::new(),
        sounds: Vec::new(),
        sound_files: Vec::new(),
        source_bytes: 10,
    }
}

/// A host with a page context open in `language`, in a callback.
fn page_host(language: &str) -> Host {
    let mut host = Host::new();
    host.open(opening(ContextId::Channel, language), 10);
    host.open(opening(ContextId::Page, language), 10);
    host.begin_step(0);
    host.begin_callback(ContextId::Page, None, 0);
    host
}

/// The page context's number in a host call.
const PAGE: i32 = 2;

/// The host's plane, rows 1 to 23, by `page.at`.
fn plane(host: &mut Host) -> Vec<[u8; 40]> {
    (1..=23)
        .map(|row| {
            let mut codes = [0; 40];
            for (column, code) in (0..).zip(codes.iter_mut()) {
                if let Reply::Int(value) = host.call(PAGE, Op::TT_AT.number(), &[row, column], Payload::None) {
                    *code = u8::try_from(value).unwrap_or(u8::MAX);
                }
            }
            codes
        })
        .collect()
}

/// Words as the `Int32Array` payload carries them.
fn int32_bytes(words: &[i32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// A number from a JSON report: the first after `key`.
fn number_after(json: &str, key: &str) -> Option<usize> {
    json.split(key).nth(1)?.split(|character: char| !character.is_ascii_digit()).find(|digits| !digits.is_empty())?.parse().ok()
}

/// The running count, from the budget report.
fn counted(host: &mut Host) -> usize {
    let Reply::Text(json) = host.call(PAGE, Op::BUDGET.number(), &[], Payload::None) else { panic!("no budget report") };
    number_after(&json, "\"triplets\":{\"used\":").unwrap_or_else(|| panic!("no triplets in {json}"))
}

/// The full layout's length, from `enhancement.cost()`.
fn laid_out(host: &mut Host) -> usize {
    let Reply::Text(json) = host.call(PAGE, Op::TT_ENHANCEMENT_COST.number(), &[], Payload::None) else { panic!("no cost") };
    number_after(&json, "\"used\":").unwrap_or_else(|| panic!("no used in {json}"))
}

/// A cell program of a few sub-operations.
fn program(input: &mut Bytes<'_>) -> Vec<i32> {
    let mut words = Vec::new();
    for _ in 0..input.byte() % 6 {
        match input.byte() % 4 {
            0 => words.extend([FILL, input.int(), input.int(), input.int(), input.int(), input.int()]),
            1 => words.extend([COPY, input.int(), input.int(), input.int(), input.int(), input.int(), input.int()]),
            2 => {
                let (rows, columns) = (i32::from(input.byte() % 3) + 1, i32::from(input.byte() % 8) + 1);
                words.extend([CODES, input.int(), input.int(), rows, columns, rows * columns]);
                let codes: Vec<u8> = (0..rows * columns).map(|_| input.byte()).collect();
                words.extend(codes.chunks(4).map(|chunk| {
                    let mut word = [0; 4];
                    word.iter_mut().zip(chunk).for_each(|(slot, code)| *slot = *code);
                    i32::from_le_bytes(word)
                }));
            }
            _ => {
                let runs = input.byte() % 3;
                words.extend([RUNS, input.int(), i32::from(runs)]);
                for _ in 0..runs {
                    words.extend([input.int(), -1, -1, 0, 0, -1]);
                    let text = TEXTS[usize::from(input.byte()) % TEXTS.len()];
                    words.push(i32::try_from(text.chars().count()).unwrap_or(0));
                    words.extend(text.chars().map(|character| i32::try_from(u32::from(character)).unwrap_or(0)));
                }
            }
        }
    }
    words
}

fuzz_target!(|data: &[u8]| {
    let mut input = Bytes(data);
    let mut host = page_host(LANGUAGES[usize::from(input.byte()) % LANGUAGES.len()]);
    for _ in 0..MAX_CALLS {
        if input.0.is_empty() {
            break;
        }
        let text = TEXTS[usize::from(input.byte()) % TEXTS.len()];
        match input.byte() % 10 {
            0 | 1 => {
                let ints = [input.int(), input.int(), -1, -1, i32::from(input.byte() % 5), 0, -1];
                let _ = host.call(PAGE, Op::TT_PUT.number(), &ints, Payload::Text(text.as_bytes()));
            }
            2 => {
                let codes: Vec<u8> = (0..input.byte() % 12).map(|_| input.byte() & 0x7F).collect();
                let _ = host.call(PAGE, Op::TT_CODES.number(), &[input.int(), input.int()], Payload::Bytes(&codes));
            }
            3 => {
                let _ = host.call(PAGE, Op::TT_CLEAR.number(), &[input.int(), input.int()], Payload::None);
            }
            4 => {
                let _ = host.call(PAGE, Op::TT_SCROLL.number(), &[input.int(), input.int(), input.int()], Payload::None);
            }
            5 => {
                let document = ENHANCEMENTS[usize::from(input.byte()) % ENHANCEMENTS.len()];
                let _ = host.call(PAGE, Op::TT_ENHANCEMENT_PUT.number(), &[input.int(), input.int()], Payload::Text(document.as_bytes()));
            }
            6 => {
                let _ = host.call(PAGE, Op::TT_ENHANCEMENT_CLEAR.number(), &[], Payload::None);
            }
            7 => {
                let document = SETTINGS[usize::from(input.byte()) % SETTINGS.len()];
                let _ = host.call(PAGE, Op::TT_SETTINGS.number(), &[], Payload::Text(document.as_bytes()));
            }
            // The bitmap's rows, a sixel of some colour, and a present,
            // whose attribute codes and colour triplets join the count.
            8 if input.byte().is_multiple_of(2) => {
                let (first, last) = (input.int(), input.int());
                let _ = host.call(PAGE, Op::BM_ROWS.number(), &[first, last], Payload::None);
                let (x, y, colour) = (i32::from(input.byte() % 80), i32::from(input.byte() % 69), i32::from(input.byte() % 32));
                let _ = host.call(PAGE, Op::BM_SET.number(), &[x, y, colour], Payload::None);
                let _ = host.call(PAGE, Op::BM_PRESENT.number(), &[], Payload::None);
            }
            8 => {
                let _ = host.take_batch(1, &[]);
                host.end_callback();
                host.begin_step(0);
                host.begin_callback(ContextId::Page, None, 0);
            }
            _ => {
                let bytes = int32_bytes(&program(&mut input));
                let _ = host.call(PAGE, Op::TT_PROGRAM.number(), &[], Payload::Ints(&bytes));
            }
        }
        let (running, full) = (counted(&mut host), laid_out(&mut host));
        assert_eq!(running, full, "the running count is {running}, the full layout {full}");
        assert!(running <= LOCAL_TRIPLETS, "{running} triplets");
    }
});
