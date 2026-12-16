//! What a tab's kept picture sources cost to keep (security review of 3
//! December 2026, P10-1; TODO-7599 section 1): a channel's
//! `NAPLPS_OBJECTS` records of one object each replace one another as
//! the renderer replaces them, and the bytes kept are counted as they
//! come, not counted again from the start at each record.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "a test reports a failure by panicking, and counts what it made"
)]

use super::{PictureSources, held_bytes};
use crate::animation::frames::{Held, Language};
use crate::naplps::Scope;

const PAGE: u16 = 0x300;
const SUB: u16 = 0;
/// The stream generation the records are of.
const GENERATION: u16 = 1;
/// The object numbers the records redefine, in turn.
const OBJECTS: u16 = 8;
/// The records sent: on the code before the fix each was kept, and the
/// whole list counted again at each, so 5,000 cost 12.5 million counts.
const RECORDS: u16 = 5000;

/// Object `number` at `x`: the object of Appendix A's `run_objects` in
/// TODO-7599.
fn object(number: u16, x: i16) -> naplps::Object {
    naplps::Object {
        number,
        kind: naplps::ObjectKind::Macro,
        shown: true,
        detectable: true,
        layer: 2,
        order: 0,
        x,
        y: 100,
        width: 60,
        height: 60,
        origin_x: 0,
        origin_y: 420,
        cover: 0,
        hover: 0,
        pressed: 0,
        alternative: 0,
        frames: vec![0x20],
        label: String::new(),
    }
}

/// A `NAPLPS_OBJECTS` record of one object, `number`, at `x`.
fn one(number: u16, x: i16) -> Held {
    Held::Objects { page: PAGE, sub: SUB, generation: GENERATION, scope: Scope::Merge, title: None, objects: vec![object(number, x)] }
}

/// P10-1: a source keeps one record for each object number however many
/// records redefine it, the last of each, and its bytes are those of the
/// records it keeps. Before the fix every record was kept until the
/// tab's 32 MiB budget, about 220,000 of them, and each recount made the
/// time quadratic.
#[test]
fn records_of_one_object_replace_each_other_and_the_bytes_kept_are_those_held() {
    let mut sources = PictureSources::default();
    sources.record(&Held::Stream { language: Language::Naplps, page: PAGE, sub: SUB, generation: GENERATION, offset: 0, data: b"A".to_vec() }, 0);
    for index in 0..RECORDS {
        sources.record(&one(1 + index % OBJECTS, i16::try_from(index).unwrap()), 0);
    }
    let (records, _) = sources.restore(PAGE, Some(SUB), 0).unwrap();
    let mut kept: Vec<(u16, i16)> = records
        .iter()
        .filter_map(|record| match record {
            Held::Objects { objects, .. } => Some((objects[0].number, objects[0].x)),
            _ => None,
        })
        .collect();
    kept.sort_unstable();
    let last = |number: u16| i16::try_from(RECORDS - OBJECTS + number - 1).unwrap();
    let expected: Vec<(u16, i16)> = (1..=OBJECTS).map(|number| (number, last(number))).collect();
    assert_eq!(kept, expected, "the last record of each object, and no other");
    assert_eq!(sources.bytes(), records.iter().map(held_bytes).sum::<usize>(), "the bytes counted are the bytes held");
}

/// P10-1, as the renderer holds them: a record of an object a whole
/// record defined replaces that object inside it, and a record of a new
/// object past the renderer's `MAX_OBJECTS` is not kept, since the
/// renderer refuses it.
#[test]
fn an_object_of_a_whole_record_is_replaced_in_it_and_no_more_than_the_renderer_holds_are_kept() {
    let mut sources = PictureSources::default();
    sources.record(&Held::Stream { language: Language::Naplps, page: PAGE, sub: SUB, generation: GENERATION, offset: 0, data: b"A".to_vec() }, 0);
    let whole = Held::Objects {
        page: PAGE,
        sub: SUB,
        generation: GENERATION,
        scope: Scope::Whole,
        title: Some(String::from("Map")),
        objects: vec![object(1, 0), object(2, 0)],
    };
    sources.record(&whole, 0);
    sources.record(&one(2, 77), 0);
    let objects_of = |sources: &mut PictureSources| {
        let (records, _) = sources.restore(PAGE, Some(SUB), 0).unwrap();
        records.into_iter().filter(|record| matches!(record, Held::Objects { .. })).collect::<Vec<_>>()
    };
    let held = objects_of(&mut sources);
    assert!(
        matches!(held.as_slice(), [Held::Objects { scope: Scope::Whole, title: Some(title), objects, .. }] if title == "Map" && objects.len() == 2 && objects[1].x == 77),
        "{held:?}"
    );
    // The renderer holds objects up to MAX_OBJECT_STATE_BYTES as it
    // measures them (3,080,256 bytes since DEC-8363, about 14,000 of these
    // objects); merging records of many objects (DEC-8346 item 4) are kept
    // object by object, and none past it is kept.
    let mut first = 3_u16;
    while first <= 20_000 {
        let last = first + 499;
        let objects = (first..=last).map(|number| object(number, 0)).collect();
        sources.record(&Held::Objects { page: PAGE, sub: SUB, generation: GENERATION, scope: Scope::Merge, title: None, objects }, 0);
        first = last + 1;
    }
    let kept: Vec<naplps::Object> =
        objects_of(&mut sources).into_iter().flat_map(|record| if let Held::Objects { objects, .. } = record { objects } else { Vec::new() }).collect();
    assert!(kept.len() > 2, "objects were kept");
    assert!(naplps::limits::object_state_bytes(kept.iter()) <= naplps::limits::MAX_OBJECT_STATE_BYTES, "no more than the renderer holds");
    let more = naplps::Object { number: 30_000, ..kept[0].clone() };
    assert!(
        naplps::limits::object_state_bytes(kept.iter().chain(core::iter::once(&more))) > naplps::limits::MAX_OBJECT_STATE_BYTES,
        "the store was filled to the renderer's bound"
    );
}
