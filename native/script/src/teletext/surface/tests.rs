//! Mosaic surfaces at the host call (script-api.md section 5.10; DEC-7699
//! item 10's G2): the attribute cells before each row, clause 15.6.1's
//! sixel order, drawing checked whole, ownership, and stale handles.
#![allow(clippy::arithmetic_side_effects, clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, reason = "tests")]

use neoteletext_core::consts::{ALPHA_BLACK, MOSAIC_BLACK, NEW_BACKGROUND, SEPARATED_MOSAICS, SPACE};

use super::super::tests::{PAGE, PLAIN, call, host, put, refused, type_refused};
use super::{BITS, CLEAR, LINE, MAX_SURFACES, RECT, SET, line_pixels, mosaic_code};
use crate::host::{Host, Payload, Reply};
use crate::ops::Op;
use crate::teletext::NONE;
use crate::teletext::program::MAX_PROGRAM_WORDS;

/// A surface over rows `row` to `row + rows - 1`, columns `column` on,
/// its handle.
fn make(host: &mut Host, rect: [i32; 4], foreground: i32, background: i32, separated: i32) -> Reply {
    let [row, column, rows, columns] = rect;
    call(host, Op::TT_SURFACE, &[row, column, rows, columns, foreground, background, separated])
}

fn handle(reply: &Reply) -> i32 {
    match reply {
        Reply::Int(handle) => *handle,
        other => panic!("no surface: {other:?}"),
    }
}

fn draw(host: &mut Host, handle: i32, program: &[i32]) -> Reply {
    let bytes: Vec<u8> = program.iter().flat_map(|word| word.to_le_bytes()).collect();
    host.call(PAGE, Op::TT_SURFACE_DRAW.number(), &[handle], Payload::Ints(&bytes))
}

fn at(host: &mut Host, row: i32, column: i32) -> u8 {
    let Reply::Int(code) = call(host, Op::TT_AT, &[row, column]) else { panic!("no code") };
    u8::try_from(code).unwrap()
}

#[test]
fn the_g1_code_of_a_pattern_follows_table_47() {
    assert_eq!(mosaic_code(0), SPACE);
    assert_eq!(mosaic_code(0b11_1111), 0x7F);
    assert_eq!(mosaic_code(0b01_1111), 0x3F);
    assert_eq!(mosaic_code(0b10_0000), 0x60);
    // Every pattern is a block mosaic: 0x20 set, and distinct.
    let codes: std::collections::BTreeSet<u8> = (0..64).map(mosaic_code).collect();
    assert_eq!(codes.len(), 64);
    assert!(codes.iter().all(|code| code & 0x20 != 0));
}

#[test]
fn a_surface_writes_its_attributes_and_a_blank_surface() {
    let mut host = host();
    let surface = handle(&make(&mut host, [4, 6, 2, 5], 4, 2, 1));
    let _ = host.take_batch(1, &[]);
    for row in 4..6 {
        let attributes: Vec<u8> = (2..6).map(|column| at(&mut host, row, column)).collect();
        assert_eq!(attributes, vec![ALPHA_BLACK | 2, NEW_BACKGROUND, SEPARATED_MOSAICS, MOSAIC_BLACK | 4]);
        assert!((6..11).all(|column| at(&mut host, row, column) == SPACE));
    }
    // Pixel (0, 0) is cell (0, 0)'s sixel 0; pixel (9, 5) the last cell's
    // sixel 5.
    assert_eq!(draw(&mut host, surface, &[SET, 0, 0, 1, SET, 9, 5, 1]), Reply::Undefined);
    assert_eq!(call(&mut host, Op::TT_SURFACE_PRESENT, &[surface]), Reply::Int(2));
    assert_eq!(at(&mut host, 4, 6), mosaic_code(1));
    assert_eq!(at(&mut host, 5, 10), mosaic_code(1 << 5));
    // Presenting again changes nothing.
    assert_eq!(call(&mut host, Op::TT_SURFACE_PRESENT, &[surface]), Reply::Int(0));
}

#[test]
fn lines_rectangles_and_bits_draw_the_pixels_they_name() {
    let mut host = host();
    let surface = handle(&make(&mut host, [2, 1, 3, 8], 2, NONE, 0));
    // A filled rectangle over the first cell, an outline elsewhere, a
    // diagonal and a bit image.
    let mut program = vec![RECT, 0, 0, 2, 3, 1, RECT, 4, 0, 4, 3, 0, LINE, 0, 3, 15, 8, BITS, 8, 0, 8, 1, 1];
    program.push(i32::from_le_bytes([0b1000_0001, 0, 0, 0]));
    assert_eq!(draw(&mut host, surface, &program), Reply::Undefined);
    assert!(matches!(call(&mut host, Op::TT_SURFACE_PRESENT, &[surface]), Reply::Int(_)));
    assert_eq!(at(&mut host, 2, 0), MOSAIC_BLACK | 2);
    assert_eq!(at(&mut host, 2, 1), 0x7F);
    // The outline x 4 to 7, y 0 to 2 is cells 2 and 3 of the top row: all
    // but the inner middle sixel of each (bit = y × 2 + x mod 2).
    assert_eq!(at(&mut host, 2, 3), mosaic_code(0b11_0111));
    assert_eq!(at(&mut host, 2, 4), mosaic_code(0b11_1011));
    // The bit image's first pixel is x 8 (cell 4, left), its last x 15
    // (cell 7, right).
    assert_eq!(at(&mut host, 2, 5) & 0x01, 0x01);
    let mut expected = Vec::new();
    line_pixels((0, 3), (15, 8), |x, y| expected.push((x, y)));
    assert_eq!(expected.first(), Some(&(0, 3)));
    assert_eq!(expected.last(), Some(&(15, 8)));
    assert_eq!(expected.len(), 16);
}

#[test]
fn drawing_outside_the_surface_is_refused_whole() {
    let mut host = host();
    let surface = handle(&make(&mut host, [2, 1, 1, 1], 2, NONE, 0));
    let _ = host.take_batch(1, &[]);
    for program in [vec![SET, 0, 0, 1, SET, 2, 0, 1], vec![LINE, 0, 0, 1, 3], vec![RECT, 1, 0, 2, 1, 0], vec![BITS, 0, 0, 2, 4, 1, 0]] {
        let reply = draw(&mut host, surface, &program);
        refused(&mut host, &reply, "MOSAIC_SURFACE");
    }
    // Nothing of the first program's good SET was applied.
    assert_eq!(call(&mut host, Op::TT_SURFACE_PRESENT, &[surface]), Reply::Int(0));
    for program in [vec![9], vec![SET, 0], vec![SET, 0, 0, 2], vec![BITS, 0, 0, 1, 1, 2, 0]] {
        let reply = draw(&mut host, surface, &program);
        type_refused(&mut host, &reply);
    }
    assert_eq!(draw(&mut host, surface, &[CLEAR]), Reply::Undefined);
}

#[test]
fn a_surface_owns_its_cells() {
    let mut host = host();
    let surface = handle(&make(&mut host, [5, 10, 2, 4], 1, NONE, 0));
    let _ = host.take_batch(1, &[]);
    for reply in [
        put(&mut host, 5, 12, "X", PLAIN),
        put(&mut host, 4, 8, "TALL", [NONE, NONE, 2, 0]),
        call(&mut host, Op::TT_CLEAR, &[1, 23]),
        call(&mut host, Op::TT_SCROLL, &[4, 8, 1]),
        make(&mut host, [6, 12, 1, 1], 1, NONE, 0),
        call(&mut host, Op::BM_ROWS, &[6, 7]),
    ] {
        type_refused(&mut host, &reply);
    }
    // Rows outside it are free; removed, its cells are the plane's again.
    assert!(matches!(put(&mut host, 8, 0, "FREE", PLAIN), Reply::Int(_)));
    assert_eq!(call(&mut host, Op::TT_SURFACE_REMOVE, &[surface]), Reply::Undefined);
    assert!(matches!(put(&mut host, 5, 12, "X", PLAIN), Reply::Int(_)));
    let _ = host.take_batch(1, &[]);
    // The handle is stale now.
    let reply = call(&mut host, Op::TT_SURFACE_PRESENT, &[surface]);
    type_refused(&mut host, &reply);
}

/// The plane filled with the smallest surfaces, a cell and its attribute
/// cell, twenty a row on rows 1 to 23: `MAX_SURFACES` of them, their
/// handles.
fn fill_plane(host: &mut Host) -> Vec<i32> {
    let mut handles = Vec::with_capacity(MAX_SURFACES);
    for row in 1..=23 {
        for column in (1..40).step_by(2) {
            handles.push(handle(&make(host, [row, column, 1, 1], 1 + (column % 7), NONE, 0)));
        }
    }
    assert_eq!(handles.len(), MAX_SURFACES);
    handles
}

/// The limits audit's T-3 (DEC-8338): surfaces never meet, so the plane
/// holds `MAX_SURFACES` (460) of the smallest, and every one of them is
/// made, drawn and presented; the next is refused by name. The time each
/// part takes is printed, the measurement `MAX_SURFACES` records.
#[test]
fn the_plane_holds_its_most_surfaces() {
    let mut host = host();
    let started = std::time::Instant::now();
    let handles = fill_plane(&mut host);
    let made = started.elapsed();
    let _ = host.take_batch(1, &[]);
    let reply = make(&mut host, [12, 2, 1, 1], 1, NONE, 0);
    refused(&mut host, &reply, "MAX_SURFACES");
    let started = std::time::Instant::now();
    for surface in &handles {
        assert_eq!(draw(&mut host, *surface, &[SET, 0, 0, 1, SET, 1, 2, 1]), Reply::Undefined);
    }
    let drawn = started.elapsed();
    let started = std::time::Instant::now();
    for surface in &handles {
        assert_eq!(call(&mut host, Op::TT_SURFACE_PRESENT, &[*surface]), Reply::Int(1));
    }
    let presented = started.elapsed();
    let _ = host.take_batch(2, &[]);
    assert_eq!(at(&mut host, 23, 39), mosaic_code(0b10_0001));
    println!(
        "{MAX_SURFACES} surfaces: made and presented blank in {made:?}, drawn in {drawn:?}, presented in {presented:?}; the surfaces' bound {} bytes",
        super::Surfaces::state_bytes()
    );
}

#[test]
fn bounds_refuse_before_anything_changes() {
    let mut host = host();
    for (reply, bound) in [
        (make(&mut host, [5, 0, 1, 1], 1, NONE, 0), "TELETEXT_ATTRIBUTE_CELL"),
        (make(&mut host, [5, 2, 1, 1], 0, NONE, 0), "COLOURS"),
        (make(&mut host, [5, 2, 1, 1], 8, NONE, 0), "COLOURS"),
        (make(&mut host, [5, 2, 1, 1], 1, 8, 0), "COLOURS"),
        (make(&mut host, [23, 2, 2, 1], 1, NONE, 0), "TELETEXT_ROWS"),
    ] {
        refused(&mut host, &reply, bound);
    }
    let reply = make(&mut host, [5, 2, 1, 1], 1, NONE, 2);
    type_refused(&mut host, &reply);
    let _ = fill_plane(&mut host);
    let _ = host.take_batch(1, &[]);
    let reply = make(&mut host, [20, 2, 1, 1], 1, NONE, 0);
    refused(&mut host, &reply, "MAX_SURFACES");
    for forged in [0, -1, 9999, i32::MAX] {
        let reply = call(&mut host, Op::TT_SURFACE_PRESENT, &[forged]);
        type_refused(&mut host, &reply);
    }
}

#[test]
fn a_held_attribute_cell_refuses_the_surface() {
    let mut host = host();
    assert!(matches!(put(&mut host, 3, 0, "AB", PLAIN), Reply::Int(_)));
    let _ = host.take_batch(1, &[]);
    let reply = make(&mut host, [3, 2, 1, 2], 1, NONE, 0);
    refused(&mut host, &reply, "TELETEXT_ATTRIBUTE_CELL");
}

/// The limits audit's T-4 (DEC-8338): a surface program as long as one
/// host call's payload carries, `MAX_PROGRAM_WORDS` (65,536), runs whole
/// on a surface of the whole plane: 10,922 filled RECTs of every pixel,
/// the dearest work a payload buys, and a SET. A word more is refused by
/// name. The time is printed, the measurement `MAX_PROGRAM_WORDS` records.
#[test]
fn a_surface_program_of_a_whole_payload_runs() {
    let mut host = host();
    let surface = handle(&make(&mut host, [1, 1, 23, 39], 7, NONE, 0));
    let (width, height) = (39 * 2, 23 * 3);
    let rects = (MAX_PROGRAM_WORDS - 4) / 6;
    let mut program: Vec<i32> = (0..rects).flat_map(|_| [RECT, 0, 0, width, height, 1]).collect();
    program.extend([SET, 0, 0, 0]);
    assert_eq!(program.len(), MAX_PROGRAM_WORDS);
    let started = std::time::Instant::now();
    assert_eq!(draw(&mut host, surface, &program), Reply::Undefined);
    let took = started.elapsed();
    println!("a surface program of {MAX_PROGRAM_WORDS} words, {} sub-operations of {} pixels: {took:?}", rects + 1, width * height);
    let _ = host.take_batch(1, &[]);
    program.push(CLEAR);
    let reply = draw(&mut host, surface, &program);
    refused(&mut host, &reply, "MAX_PROGRAM_WORDS");
}
