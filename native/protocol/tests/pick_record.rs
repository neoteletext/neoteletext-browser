//! A decoder's pick record names only drawings it gives an origin for
//! (finding P13-1 of the security review of 3 December 2026, TODO-7603
//! section 1; DEC-6344 item 9). A record whose runs named more drawings
//! than `MAX_PICK_ORIGINS` passed the reader, and the trusted core could
//! not tell the interface of its targets, which ended the browser.

use protocol::decoder::{FromDecoder, read_from_decoder, write_to_core};
use protocol::regis::{MAX_PART_PACKED, MAX_PICK_ORIGINS, PICTURE_PIXELS, PickOrigin, PictureLanguage, REGIS_COLOURS, RegisArea, RegisPick, RegisPicture};

/// The drawings the hostile record names: more than `MAX_PICK_ORIGINS`.
const DRAWINGS: u16 = 2025;
/// The pixels each of its runs covers, so that the runs cover a ReGIS
/// picture of 960 by 540 exactly.
const RUN: u16 = 256;
/// The bytes one run is sent in: its drawing and its length, 16 bits each.
const RUN_BYTES: usize = 4;

/// The first band of a ReGIS picture, every pixel colour 0: what carries
/// a pick record (DEC-7716 item 12).
fn picture() -> RegisPicture {
    let language = PictureLanguage::Regis;
    RegisPicture {
        commits: 1,
        work: 0,
        language,
        palette: [[0; 3]; REGIS_COLOURS],
        number: 1,
        base: 0,
        area: RegisArea::first_band(language),
        packed: vec![0; MAX_PART_PACKED],
    }
}

/// The message a decoder sends with `pick`.
fn message(pick: RegisPick) -> FromDecoder {
    FromDecoder::Regis { page: 0x100, sub: 0, picture: picture(), pick: Some(pick) }
}

/// The record of the finding: one origin, and `DRAWINGS` runs that each
/// name a different drawing.
fn hostile() -> RegisPick {
    RegisPick { origins: vec![PickOrigin { drawing: 1, x: 0, y: 0 }], runs: (1..=DRAWINGS).map(|drawing| (drawing, RUN)).collect() }
}

#[test]
fn a_pick_record_naming_drawings_with_no_origin_is_refused_by_the_reader() {
    // The same shape with every run of drawing 1, which has an origin: the
    // writer takes it, and so the bytes of the hostile record can be made
    // from it, as a compromised decoder would write them.
    let honest = RegisPick { origins: vec![PickOrigin { drawing: 1, x: 0, y: 0 }], runs: (1..=DRAWINGS).map(|_| (1, RUN)).collect() };
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &message(honest.clone())).unwrap();
    assert_eq!(read_from_decoder(&mut bytes.as_slice()).unwrap().unwrap(), message(honest), "the shape itself is one the reader takes");
    // The runs are the message's last bytes.
    let runs_at = bytes.len() - usize::from(DRAWINGS) * RUN_BYTES;
    for (run, drawing) in bytes[runs_at..].as_chunks_mut::<RUN_BYTES>().0.iter_mut().zip(1..=DRAWINGS) {
        run[..2].copy_from_slice(&drawing.to_be_bytes());
    }
    assert!(read_from_decoder(&mut bytes.as_slice()).is_err(), "2,025 drawings named, one origin");
}

#[test]
fn a_pick_record_naming_drawings_with_no_origin_is_refused_by_the_writer() {
    assert!(write_to_core(&mut Vec::new(), &message(hostile())).is_err());
    // One run of a drawing with no origin is enough.
    let mut one = RegisPick { origins: vec![PickOrigin { drawing: 1, x: 0, y: 0 }], runs: (1..=DRAWINGS).map(|_| (1, RUN)).collect() };
    one.runs[7].0 = 2;
    assert!(write_to_core(&mut Vec::new(), &message(one)).is_err());
}

/// An honest decoder's record never names a drawing with no origin,
/// whatever the renderer's record holds: such a pixel picks nothing, as
/// the renderer's own pick reports nothing there, and the record is sent.
#[test]
fn a_record_made_from_pixels_names_only_drawings_with_an_origin() {
    let mut record = vec![0_u16; PICTURE_PIXELS];
    record[100..200].fill(7);
    record[300..400].fill(9);
    let pick = RegisPick::of(&record, [(7, 0, 0)].into_iter(), PictureLanguage::Regis);
    assert!(pick.runs.iter().all(|(drawing, _)| matches!(drawing, 0 | 7)), "drawing 9 has no origin");
    assert_eq!(pick.at(PictureLanguage::Regis, 150, 0).drawing, 7);
    assert_eq!(pick.at(PictureLanguage::Regis, 350, 0).drawing, 0);
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &message(pick.clone())).unwrap();
    assert_eq!(read_from_decoder(&mut bytes.as_slice()).unwrap().unwrap(), message(pick));
}

/// The record's shape is the finding's: its runs cover a ReGIS picture
/// exactly, and name more drawings than a record may have origins.
#[test]
fn the_hostile_record_covers_a_picture_and_names_more_than_the_origins_bound() {
    assert_eq!(usize::from(DRAWINGS) * usize::from(RUN), PICTURE_PIXELS);
    assert!(usize::from(DRAWINGS) > MAX_PICK_ORIGINS);
}
