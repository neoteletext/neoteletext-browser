//! Cell programs against the single operations (script-api.md section
//! 5.9; operation 120 `TT_PROGRAM`; DEC-7699 item 10's G1; TODO-7705): an
//! arbitrary program runs on one host as one call, and on a second host
//! as the `page.codes`, `page.at` and `page.put` calls it stands for, with
//! the box's frame from a reference of clause 15.6.1 written here.
//!
//! Nothing panics, and:
//! - the program is accepted exactly when every single operation is;
//! - accepted, the two planes are the same, and the result is the count
//!   of cells that differ from before;
//! - refused, the first host's plane is what it was before the call, and
//!   its batch carries no row: a program applies completely or not at
//!   all;
//! - every row sent is one of rows 1 to 23.
//!
//! The text is plain ASCII in English, which needs no triplet, so that
//! `LOCAL_TRIPLETS` (whose count `script_triplet_count` tests) never
//! decides between the two.
#![no_main]

use libfuzzer_sys::fuzz_target;
use neoteletext_script::host::{Host, Payload, Reply};
use neoteletext_script::ops::Op;
use neoteletext_script::teletext::program::{BOX, CODES, COPY, FILL, RUNS};
use protocol::script::batch::{FIRST_SCRIPT_ROW, LAST_SCRIPT_ROW};
use protocol::script::{ContextFlags, ContextId, ContextOpen, Level, Renderer};

/// The most programs one input gives.
const MAX_PROGRAMS: usize = 16;
/// The most sub-operations a program here gives.
const MAX_STEPS: u8 = 8;
/// Whole numbers at the edges: rows 0, 1, 23 and 24, columns 39 and 40,
/// "not given", seven bits and past them, and the ends of the numbers.
const EDGES: [i32; 12] = [0, 1, -1, 22, 23, 24, 39, 40, 127, 128, i32::MAX, i32::MIN];
/// ASCII runs.
const TEXTS: [&str; 4] = ["A", "HELLO", "SCORE 000", "0123456789ABCDEFGHIJ"];
/// The space, and Table 26's Mosaics Black, to which a Mosaic colour is
/// added.
const SPACE: u8 = 0x20;
const MOSAIC_BLACK: u8 = 0x10;
/// Separated Mosaics, 1/10 (Table 26).
const SEPARATED_MOSAICS: u8 = 0x1A;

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

/// Clause 15.6.1 and Table 47, written apart from the host's: sixels 0
/// to 4 are the code's low bits, sixel 5 its 0x40, and 0x20 is set.
fn reference_mosaic(pattern: u8) -> u8 {
    SPACE | (pattern & 0x1F) | if pattern & 0x20 != 0 { 0x40 } else { 0 }
}

/// One sub-operation, as words and as what it does.
enum Step {
    Fill([i32; 5]),
    Copy([i32; 6]),
    Codes([i32; 4], Vec<u8>),
    Runs(i32, Vec<([i32; 6], &'static str)>),
    Box([i32; 6]),
}

impl Step {
    fn words(&self, out: &mut Vec<i32>) {
        match self {
            Self::Fill(ints) => {
                out.push(FILL);
                out.extend(ints);
            }
            Self::Copy(ints) => {
                out.push(COPY);
                out.extend(ints);
            }
            Self::Codes(ints, codes) => {
                out.push(CODES);
                out.extend(ints);
                out.push(i32::try_from(codes.len()).unwrap_or(0));
                out.extend(codes.chunks(4).map(|chunk| {
                    let mut word = [0; 4];
                    word.iter_mut().zip(chunk).for_each(|(slot, code)| *slot = *code);
                    i32::from_le_bytes(word)
                }));
            }
            Self::Runs(row, runs) => {
                out.extend([RUNS, *row, i32::try_from(runs.len()).unwrap_or(0)]);
                for (ints, text) in runs {
                    out.extend(ints);
                    out.push(i32::try_from(text.len()).unwrap_or(0));
                    out.extend(text.bytes().map(i32::from));
                }
            }
            Self::Box(ints) => {
                out.push(BOX);
                out.extend(ints);
            }
        }
    }

    /// The single operations it stands for, on `host`; false at the first
    /// one refused.
    fn single(&self, host: &mut Host) -> bool {
        let codes = |host: &mut Host, row: i32, column: i32, codes: &[u8]| matches!(host.call(PAGE, Op::TT_CODES.number(), &[row, column], Payload::Bytes(codes)), Reply::Undefined);
        let inside = |row: i32, column: i32, rows: i32, columns: i32| {
            (1..=23).contains(&row) && (0..40).contains(&column) && rows >= 1 && columns >= 1 && row.checked_add(rows).is_some_and(|end| end <= 24) && column.checked_add(columns).is_some_and(|end| end <= 40)
        };
        match self {
            Self::Fill([row, column, rows, columns, code]) => {
                let Ok(code) = u8::try_from(*code) else { return false };
                inside(*row, *column, *rows, *columns)
                    && (*row..row + rows).all(|line| codes(host, line, *column, &vec![code; usize::try_from(*columns).unwrap_or(0)]))
            }
            Self::Copy([row, column, rows, columns, to_row, to_column]) => {
                if !inside(*row, *column, *rows, *columns) || !inside(*to_row, *to_column, *rows, *columns) {
                    return false;
                }
                let before = plane(host);
                (0..*rows).all(|down| {
                    let from = &before[usize::try_from(row + down - 1).unwrap_or(0)];
                    let start = usize::try_from(*column).unwrap_or(0);
                    let cells = &from[start..start + usize::try_from(*columns).unwrap_or(0)];
                    codes(host, to_row + down, *to_column, cells)
                })
            }
            Self::Codes([row, column, rows, columns], all) => {
                inside(*row, *column, *rows, *columns)
                    && all.chunks(usize::try_from(*columns).unwrap_or(1)).zip(*row..).all(|(line, at)| codes(host, at, *column, line))
            }
            Self::Runs(row, runs) => runs.iter().all(|(ints, text)| {
                let mut put = vec![*row];
                put.extend(ints);
                matches!(host.call(PAGE, Op::TT_PUT.number(), &put, Payload::Text(text.as_bytes())), Reply::Int(_))
            }),
            Self::Box([row, column, rows, columns, foreground, separated]) => {
                if !inside(*row, *column, *rows, *columns) || !(1..=7).contains(foreground) || !(0..=1).contains(separated) {
                    return false;
                }
                let mut attributes = Vec::new();
                if *separated == 1 {
                    attributes.push(SEPARATED_MOSAICS);
                }
                attributes.push(MOSAIC_BLACK | u8::try_from(*foreground).unwrap_or(0));
                let first = column - i32::try_from(attributes.len()).unwrap_or(0);
                if first < 0 {
                    return false;
                }
                let before = plane(host);
                for down in 0..*rows {
                    let line = &before[usize::try_from(row + down - 1).unwrap_or(0)];
                    let held = &line[usize::try_from(first).unwrap_or(0)..usize::try_from(*column).unwrap_or(0)];
                    if held.iter().zip(&attributes).any(|(code, attribute)| *code != SPACE && code != attribute) {
                        return false;
                    }
                }
                (0..*rows).all(|down| {
                    let mut row_ok = codes(host, row + down, first, &attributes);
                    for across in 0..*columns {
                        let mut pattern = 0;
                        if down == 0 {
                            pattern |= 0b00_0011;
                        }
                        if down == rows - 1 {
                            pattern |= 0b11_0000;
                        }
                        if across == 0 {
                            pattern |= 0b01_0101;
                        }
                        if across == columns - 1 {
                            pattern |= 0b10_1010;
                        }
                        if pattern != 0 {
                            row_ok &= codes(host, row + down, column + across, &[reference_mosaic(pattern)]);
                        }
                    }
                    row_ok
                })
            }
        }
    }
}

/// A rectangle: mostly inside the plane, now and then anywhere.
fn rect(input: &mut Bytes<'_>) -> [i32; 4] {
    if input.byte().is_multiple_of(8) {
        [input.int(), input.int(), input.int(), input.int()]
    } else {
        let (row, column) = (i32::from(input.byte() % 23) + 1, i32::from(input.byte() % 40));
        [row, column, i32::from(input.byte() % 4) + 1, i32::from(input.byte() % 10) + 1]
    }
}

fn step(input: &mut Bytes<'_>) -> Step {
    match input.byte() % 5 {
        0 => {
            let [row, column, rows, columns] = rect(input);
            let code = if input.byte().is_multiple_of(16) { input.int() } else { i32::from(input.byte() % 0x60) + 0x20 };
            Step::Fill([row, column, rows, columns, code])
        }
        1 => {
            let [row, column, rows, columns] = rect(input);
            // The rectangle may be anywhere in i32, so the nudge saturates
            // rather than overflowing the harness itself.
            let (to_row, to_column) = (row.saturating_add(i32::from(input.byte() % 5) - 2), column.saturating_add(i32::from(input.byte() % 5) - 2));
            Step::Copy([row, column, rows, columns, to_row, to_column])
        }
        2 => {
            // Codes only for a rectangle the host takes, whose count is the
            // length the program states.
            let (row, column, rows, columns) = (i32::from(input.byte() % 23) + 1, i32::from(input.byte() % 30), i32::from(input.byte() % 3) + 1, i32::from(input.byte() % 10) + 1);
            let rows = rows.min(24 - row);
            let codes = (0..rows * columns).map(|_| input.byte() & 0x7F).collect();
            Step::Codes([row, column, rows, columns], codes)
        }
        3 => {
            let row = i32::from(input.byte() % 23) + 1;
            let runs = (0..input.byte() % 3)
                .map(|_| {
                    let ints = [i32::from(input.byte() % 44) - 2, i32::from(input.byte() % 9) - 1, i32::from(input.byte() % 9) - 1, i32::from(input.byte() % 5), 0, -1];
                    (ints, TEXTS[usize::from(input.byte()) % TEXTS.len()])
                })
                .collect();
            Step::Runs(row, runs)
        }
        _ => {
            let [row, column, rows, columns] = rect(input);
            Step::Box([row, column, rows, columns, i32::from(input.byte() % 9), i32::from(input.byte() % 3)])
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let mut input = Bytes(data);
    let mut programmed = page_host("en");
    let mut single = page_host("en");
    for _ in 0..MAX_PROGRAMS {
        if input.0.is_empty() {
            break;
        }
        let steps: Vec<Step> = (0..=input.byte() % MAX_STEPS).map(|_| step(&mut input)).collect();
        let mut words = Vec::new();
        for step in &steps {
            step.words(&mut words);
        }
        let before = plane(&mut programmed);
        let _ = programmed.take_batch(1, &[]);
        let reply = programmed.call(PAGE, Op::TT_PROGRAM.number(), &[], Payload::Ints(&int32_bytes(&words)));
        let accepted = steps.iter().all(|step| step.single(&mut single));
        let after = plane(&mut programmed);
        match reply {
            Reply::Int(changed) => {
                assert!(accepted, "the program was accepted and a single operation refused");
                let differing = before.iter().flatten().zip(after.iter().flatten()).filter(|(was, now)| was != now).count();
                assert_eq!(usize::try_from(changed).ok(), Some(differing));
                assert_eq!(after, plane(&mut single), "the program and the single operations differ");
                let batch = programmed.take_batch(2, &[]);
                for row in batch.teletext_rows.iter().flatten() {
                    assert!((FIRST_SCRIPT_ROW..=LAST_SCRIPT_ROW).contains(&row.row), "{row:?}");
                }
            }
            Reply::Range(_) | Reply::Type(_) => {
                assert!(!accepted, "the program was refused and every single operation accepted: {reply:?}");
                assert_eq!(after, before, "a refused program changed the plane");
                assert!(programmed.take_batch(2, &[]).teletext_rows.is_none(), "a refused program sent rows");
                // The second host starts again from the first's plane.
                single = page_host("en");
                for (row, codes) in (1..).zip(&after) {
                    let _ = single.call(PAGE, Op::TT_CODES.number(), &[row, 0], Payload::Bytes(codes));
                }
            }
            other => panic!("a cell program gave {other:?}"),
        }
    }
});
