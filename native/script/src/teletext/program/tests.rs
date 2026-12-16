//! Cell programs at the host call (script-api.md section 5.9; DEC-7699
//! item 10's G1): each sub-operation equals the single operations it
//! stands for, a program is checked whole and applies completely or not
//! at all, the result is the cells changed, and every bound refuses
//! before anything changes.
#![allow(clippy::arithmetic_side_effects, clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, reason = "tests")]

use neoteletext_core::consts::{COLUMNS, MOSAIC_RED, SEPARATED_MOSAICS, SPACE};
use protocol::script::batch::MAX_ROW_CODE;

use super::super::limits::{LOCAL_TRIPLETS, PLANE_ROWS};
use super::super::tests::{CHANNEL, PAGE, PLAIN, call, host, language, put, refused, text, type_refused, unchanged};
use super::{BOX, CODES, COPY, FILL, MAX_PROGRAM_WORDS, RUNS};
use crate::host::{Host, Payload, Reply};
use crate::ops::Op;
use crate::teletext::NONE;

/// A program's words as the `Int32Array` payload carries them.
fn words(program: &[i32]) -> Vec<u8> {
    program.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// Runs `program` in the page context.
fn run(host: &mut Host, program: &[i32]) -> Reply {
    let bytes = words(program);
    host.call(PAGE, Op::TT_PROGRAM.number(), &[], Payload::Ints(&bytes))
}

/// The host's whole plane, by `page.at`.
fn plane(host: &mut Host) -> Vec<[u8; COLUMNS]> {
    (1..=23)
        .map(|row| {
            let mut codes = [0; COLUMNS];
            for (column, code) in codes.iter_mut().enumerate() {
                let Reply::Int(value) = call(host, Op::TT_AT, &[row, i32::try_from(column).unwrap()]) else { panic!("no code") };
                *code = u8::try_from(value).unwrap();
            }
            codes
        })
        .collect()
}

/// A string as programs carry it.
fn string(text: &str) -> Vec<i32> {
    let mut out = vec![i32::try_from(text.chars().count()).unwrap()];
    out.extend(text.chars().map(|character| i32::try_from(u32::from(character)).unwrap()));
    out
}

/// Bytes as programs carry them.
fn packed(bytes: &[u8]) -> Vec<i32> {
    let mut out = vec![i32::try_from(bytes.len()).unwrap()];
    out.extend(bytes.chunks(4).map(|chunk| {
        let mut word = [0; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        i32::from_le_bytes(word)
    }));
    out
}

#[test]
fn fill_copy_and_codes_write_what_the_single_operations_write() {
    let mut host = host();
    let mut program = vec![FILL, 2, 3, 2, 4, i32::from(b'#')];
    program.extend([CODES, 5, 0, 2, 3]);
    program.extend(packed(b"abcdef"));
    // Down one row and right one column, overlapping itself.
    program.extend([COPY, 2, 3, 2, 4, 3, 4]);
    // The fill's 8 cells and the codes' 6, then what the copy adds: row 3's
    // last column and row 4's four.
    assert_eq!(run(&mut host, &program), Reply::Int(4 * 2 + 6 + 1 + 4));
    let seen = plane(&mut host);
    let mut expected = vec![[SPACE; COLUMNS]; PLANE_ROWS];
    expected[1][3..7].fill(b'#');
    expected[2][3..8].fill(b'#');
    expected[3][4..8].fill(b'#');
    expected[4][..3].copy_from_slice(b"abc");
    expected[5][..3].copy_from_slice(b"def");
    assert_eq!(seen, expected);
}

#[test]
fn copy_moves_like_memmove_in_every_direction() {
    for (to_row, to_column) in [(4, 10), (6, 10), (5, 9), (5, 11), (4, 9), (6, 11)] {
        let mut host = host();
        let mut program = vec![CODES, 5, 10, 2, 3];
        program.extend(packed(b"ABCDEF"));
        assert_eq!(run(&mut host, &program), Reply::Int(6));
        let before = plane(&mut host);
        assert!(matches!(run(&mut host, &[COPY, 5, 10, 2, 3, to_row, to_column]), Reply::Int(_)));
        let after = plane(&mut host);
        for down in 0..2 {
            for across in 0..3 {
                let from = before[4 + down][10 + across];
                let to = after[usize::try_from(to_row - 1).unwrap() + down][usize::try_from(to_column).unwrap() + across];
                assert_eq!(to, from, "copy to {to_row},{to_column}");
            }
        }
    }
}

#[test]
fn runs_are_puts_on_one_row() {
    let mut single = host();
    assert!(matches!(put(&mut single, 7, 2, "HELLO", [3, NONE, 0, 0]), Reply::Int(_)));
    assert!(matches!(put(&mut single, 7, 20, "WORLD", PLAIN), Reply::Int(_)));
    let mut programmed = host();
    let mut program = vec![RUNS, 7, 2, 2, 3, NONE, 0, 0, NONE];
    program.extend(string("HELLO"));
    program.extend([20, NONE, NONE, 0, 0, NONE]);
    program.extend(string("WORLD"));
    assert!(matches!(run(&mut programmed, &program), Reply::Int(11)));
    assert_eq!(plane(&mut programmed), plane(&mut single));
}

#[test]
fn a_box_is_a_frame_of_mosaics_with_its_colour_before_each_row() {
    let mut host = host();
    assert!(matches!(run(&mut host, &[BOX, 3, 6, 3, 4, 1, 1]), Reply::Int(_)));
    let seen = plane(&mut host);
    for row in &seen[2..5] {
        assert_eq!(&row[4..6], &[SEPARATED_MOSAICS, MOSAIC_RED]);
    }
    // Corners take both their edges; the top row's middle its top sixels;
    // the middle row's ends their side sixels; the inner cell is kept.
    assert_eq!(seen[2][6], 0x20 | 0x03 | 0x15);
    assert_eq!(seen[2][7], 0x20 | 0x03);
    assert_eq!(seen[3][6], 0x20 | 0x15);
    assert_eq!(seen[3][7], SPACE);
    assert_eq!(seen[3][9], 0x20 | 0x0A | 0x40);
    assert_eq!(seen[4][9], 0x60 | 0x10 | 0x0A);
}

#[test]
fn the_result_counts_only_cells_that_differ() {
    let mut host = host();
    assert_eq!(run(&mut host, &[FILL, 1, 0, 1, 40, i32::from(b'x')]), Reply::Int(40));
    assert_eq!(host.take_batch(1, &[]).teletext_rows.map(|rows| rows.len()), Some(1));
    // The same again changes nothing and sends nothing.
    assert_eq!(run(&mut host, &[FILL, 1, 0, 1, 40, i32::from(b'x')]), Reply::Int(0));
    unchanged(&mut host);
}

#[test]
fn a_program_refused_part_way_changes_nothing() {
    let mut host = host();
    let before = plane(&mut host);
    // The FILL is good; the RUNS's attribute cell is taken by it.
    let mut program = vec![FILL, 4, 0, 1, 40, i32::from(b'z'), RUNS, 4, 1, 5, 2, NONE, 0, 0, NONE];
    program.extend(string("X"));
    let reply = run(&mut host, &program);
    refused(&mut host, &reply, "TELETEXT_ATTRIBUTE_CELL");
    assert_eq!(plane(&mut host), before);
    // A code past seven bits in the second sub-operation: nothing written.
    let reply = run(&mut host, &[FILL, 1, 0, 1, 1, 0x41, FILL, 2, 0, 1, 1, i32::from(MAX_ROW_CODE) + 1]);
    refused(&mut host, &reply, "MAX_ROW_CODE");
    match reply {
        Reply::Range(message) => assert!(message.contains("sub-operation 1 (FILL)"), "{message}"),
        other => panic!("not a RangeError: {other:?}"),
    }
    assert_eq!(plane(&mut host), before);
}

#[test]
fn bounds_refuse_before_anything_changes() {
    let mut host = host();
    for (program, bound) in [
        (vec![FILL, 0, 0, 1, 1, 0x41], "TELETEXT_ROWS"),
        (vec![FILL, 24, 0, 1, 1, 0x41], "TELETEXT_ROWS"),
        (vec![FILL, 23, 0, 2, 1, 0x41], "TELETEXT_ROWS"),
        (vec![FILL, 1, 39, 1, 2, 0x41], "COLUMNS"),
        (vec![COPY, 1, 0, 2, 2, 23, 0], "TELETEXT_ROWS"),
        (vec![BOX, 1, 0, 1, 1, 1, 0], "TELETEXT_ATTRIBUTE_CELL"),
        (vec![BOX, 1, 5, 1, 1, 0, 0], "COLOURS"),
        (vec![RUNS, 1, 41], "COLUMNS"),
    ] {
        let reply = run(&mut host, &program);
        refused(&mut host, &reply, bound);
    }
    let too_long = vec![0; MAX_PROGRAM_WORDS + 1];
    let reply = run(&mut host, &too_long);
    refused(&mut host, &reply, "MAX_PROGRAM_WORDS");
    // A run's text past MAX_TEXT_CHARS is refused from its length alone.
    let reply = run(&mut host, &[RUNS, 1, 1, 0, NONE, NONE, 0, 0, NONE, i32::MAX]);
    refused(&mut host, &reply, "MAX_TEXT_CHARS");
    // Shapes: an unknown sub-operation, a program cut short, a surrogate.
    for program in [vec![9], vec![FILL, 1, 0], vec![RUNS, 1, 1, 0, NONE, NONE, 0, 0, NONE, 1, 0xD800]] {
        let reply = run(&mut host, &program);
        type_refused(&mut host, &reply);
    }
}

#[test]
fn diacritical_marks_count_against_local_triplets() {
    let mut host = host();
    // Each "é" in English is a G0 character with a mark: one triplet, and
    // a row's Set Active Position. 22 rows of 40 is past the 208.
    let row = "é".repeat(40);
    let mut program = Vec::new();
    for line in 1..=22 {
        program.extend([RUNS, line, 1, 0, NONE, NONE, 0, 0, NONE]);
        program.extend(string(&row));
    }
    let reply = run(&mut host, &program);
    refused(&mut host, &reply, "LOCAL_TRIPLETS");
    // Five rows fit, and the budget says what the full layout says.
    let mut program = Vec::new();
    for line in 1..=5 {
        program.extend([RUNS, line, 1, 0, NONE, NONE, 0, 0, NONE]);
        program.extend(string(&row));
    }
    assert!(matches!(run(&mut host, &program), Reply::Int(200)));
    let Reply::Text(cost) = call(&mut host, Op::TT_ENHANCEMENT_COST, &[]) else { panic!("no cost") };
    // A row's Set Active Position and its forty marks, then the
    // Termination Marker the layout closes with.
    let used: usize = cost.split("\"used\":").nth(1).unwrap().split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap();
    assert!((5 * 41..=5 * 41 + 1).contains(&used), "{cost}");
    assert!(used <= LOCAL_TRIPLETS);
}

#[test]
fn the_channel_context_may_not_run_one() {
    let mut host = host();
    let bytes = words(&[FILL, 1, 0, 1, 1, 0x41]);
    let reply = host.call(CHANNEL, Op::TT_PROGRAM.number(), &[], Payload::Ints(&bytes));
    type_refused(&mut host, &reply);
}

#[test]
fn rows_the_bitmap_owns_are_refused() {
    let mut host = host();
    assert_eq!(call(&mut host, Op::BM_ROWS, &[10, 12]), Reply::Undefined);
    let _ = host.take_batch(1, &[]);
    let reply = run(&mut host, &[FILL, 9, 0, 2, 1, 0x41]);
    type_refused(&mut host, &reply);
    // A double-height run hides the row below, the bitmap's.
    let mut program = vec![RUNS, 9, 1, 2, NONE, NONE, 2, 0, NONE];
    program.extend(string("A"));
    let reply = run(&mut host, &program);
    type_refused(&mut host, &reply);
}

#[test]
fn a_run_in_another_language_writes_its_set() {
    let mut host = host();
    let greek = language(&mut host, "el");
    let mut program = vec![RUNS, 2, 1, 0, NONE, NONE, 0, 0, greek];
    program.extend(string("αβγ"));
    assert!(matches!(run(&mut host, &program), Reply::Int(3)));
    let mut single = super::super::tests::host();
    assert!(matches!(text(&mut single, Op::TT_PUT, &[2, 0, NONE, NONE, 0, 0, greek], "αβγ"), Reply::Int(3)));
    assert_eq!(plane(&mut host), plane(&mut single));
    let cost = |host: &mut Host| call(host, Op::TT_ENHANCEMENT_COST, &[]);
    assert_eq!(cost(&mut host), cost(&mut single));
}

/// The limits audit's T-4 (DEC-8338): a cell program as long as one host
/// call's payload carries, `MAX_PROGRAM_WORDS` (65,536), runs whole, with
/// as many sub-operations as its words hold (the count of sub-operations
/// withdrawn): 10,918 FILLs of the whole plane and four COPYs, the dearest
/// work a payload buys. A word more is refused by name. The time is
/// printed, the measurement `MAX_PROGRAM_WORDS` records.
#[test]
fn a_cell_program_of_a_whole_payload_runs() {
    let mut host = host();
    let rows = i32::try_from(PLANE_ROWS).unwrap();
    let columns = i32::try_from(COLUMNS).unwrap();
    let fills = (MAX_PROGRAM_WORDS - 4 * 7) / 6;
    let mut program: Vec<i32> = (0..fills).flat_map(|at| [FILL, 1, 0, rows, columns, 0x41 + i32::try_from(at % 26).unwrap()]).collect();
    program.extend((0..4).flat_map(|_| [COPY, 1, 0, rows, columns - 1, 1, 1]));
    assert_eq!(program.len(), MAX_PROGRAM_WORDS);
    let started = std::time::Instant::now();
    let reply = run(&mut host, &program);
    let took = started.elapsed();
    assert!(matches!(reply, Reply::Int(_)), "{reply:?}");
    println!("a cell program of {MAX_PROGRAM_WORDS} words, {} sub-operations: {took:?}", fills + 4);
    let _ = host.take_batch(1, &[]);
    program.push(0);
    let reply = run(&mut host, &program);
    refused(&mut host, &reply, "MAX_PROGRAM_WORDS");
}
