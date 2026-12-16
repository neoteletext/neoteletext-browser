//! Page images' tests: every form reads back exactly, and a broken image is
//! refused.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::arithmetic_side_effects, reason = "a test")]

use super::*;

const PALETTE: [[u8; 3]; 3] = [[0, 0, 0], [255, 0, 0], [17, 51, 255]];

fn page() -> Vec<u8> {
    (0..PAGE_DOTS).map(|dot| u8::from(dot / 1000 % 3 == 1)).collect()
}

/// Requirement 9.3: each form gives back the exact palette, screen
/// colour and dots.
#[test]
fn every_form_reads_back_exactly() {
    let first = page();
    let runs = encode(&PALETTE, 2, &first, None).unwrap();
    assert_eq!(runs[1 + 3 * 3 + 1], FORM_RUNS);
    assert_eq!(decode(&runs, None).unwrap(), Image { palette: PALETTE.to_vec(), screen: 2, indices: first.clone() });

    let mut flashed = first.clone();
    flashed[1234..1300].fill(2);
    flashed[PAGE_DOTS - 1] = 2;
    let against = encode(&PALETTE, 2, &flashed, Some((7, &first))).unwrap();
    assert_eq!(base(&against), Some(7));
    assert!(against.len() < 200, "a few changed dots are a few bytes: {}", against.len());
    assert_eq!(decode(&against, Some((7, &first))).unwrap().indices, flashed);
    assert_eq!(decode(&against, Some((6, &first))), Err(FrameError::Base), "against another frame");
    assert_eq!(decode(&against, None), Err(FrameError::Base), "against no frame");

    // Alternate dots make the longest runs: raw is chosen, and the
    // largest image is within its bound.
    let noise: Vec<u8> = (0..PAGE_DOTS).map(|dot| u8::try_from(dot % 2).unwrap()).collect();
    let raw = encode(&PALETTE, 0, &noise, Some((1, &first))).unwrap();
    assert_eq!(raw[1 + 3 * 3 + 1], FORM_RAW);
    assert!(raw.len() <= MAX_IMAGE);
    assert_eq!(decode(&raw, None).unwrap().indices, noise);
    assert_eq!(base(&raw), None);
}

/// Requirement 9.3: anything else is refused.
#[test]
fn a_broken_image_is_refused() {
    let first = page();
    assert_eq!(encode(&PALETTE, 3, &first, None), None, "screen outside the palette");
    assert_eq!(encode(&[], 0, &first, None), None);
    assert_eq!(encode(&PALETTE, 0, &first[1..], None), None);
    // REQ-1645: an image any wider than 40 columns is not a page.
    assert_eq!(encode(&PALETTE, 0, &vec![0; PAGE_DOTS + usize::from(PAGE_HEIGHT)], None), None);
    let good = encode(&PALETTE, 1, &first, None).unwrap();
    let broken = |at: usize, value: u8| {
        let mut bytes = good.clone();
        bytes[at] = value;
        decode(&bytes, None)
    };
    assert_eq!(broken(0, 0), Err(FrameError::Palette));
    assert_eq!(broken(0, u8::try_from(MAX_COLOURS + 1).unwrap()), Err(FrameError::Palette));
    assert_eq!(broken(10, 3), Err(FrameError::Index), "screen");
    assert_eq!(broken(11, 9), Err(FrameError::Form));
    assert_eq!(broken(12, 3), Err(FrameError::Index), "a dot");
    assert_eq!(broken(13, 0), Err(FrameError::Empty));
    assert_eq!(decode(&good[..good.len() - 2], None), Err(FrameError::Shape), "short");
    let mut long = good.clone();
    long.extend_from_slice(&[0, 1]);
    assert_eq!(decode(&long, None), Err(FrameError::Shape), "too many dots");
    // A changes form whose groups run past the page.
    let mut flashed = first.clone();
    flashed[0] = 2;
    let mut against = encode(&PALETTE, 0, &flashed, Some((1, &first))).unwrap();
    let groups = 1 + 9 + 2 + VERSION_BYTES;
    against[groups..groups + 2].copy_from_slice(&u16::MAX.to_be_bytes());
    assert_eq!(decode(&against, Some((1, &first))), Err(FrameError::Shape));
    // Every dot unchanged, but the palette shrank below the held dots'
    // index: each dot is checked against the new palette.
    let held: Vec<u8> = vec![2; PAGE_DOTS];
    let mut unchanged = header(&PALETTE[..2], 0, FORM_CHANGES, 0);
    unchanged.extend_from_slice(&5_u32.to_be_bytes());
    let mut left = PAGE_DOTS;
    while left > 0 {
        let same = left.min(MAX_GROUP);
        unchanged.extend_from_slice(&u16::try_from(same).unwrap().to_be_bytes());
        unchanged.extend_from_slice(&0_u16.to_be_bytes());
        left -= same;
    }
    assert_eq!(decode(&unchanged, Some((5, &held))), Err(FrameError::Index));
}

/// DEC-8358: the rectangles that changed, one in each of two bands far
/// apart, are laid over the frame held and nothing else, and the form is
/// a few runs, not the rows between them.
#[test]
fn areas_are_laid_over_the_frame_held_and_nothing_else() {
    let first = page();
    let areas = [PageArea { x: 36, y: 40, width: 12, height: 20 }, PageArea { x: 400, y: 460, width: 24, height: 20 }];
    let mut changed = first.clone();
    for area in areas {
        for row in 0..usize::from(area.height) {
            changed[area.row(row).unwrap()].fill(2);
        }
    }
    let bytes = encode_areas(&PALETTE, 1, &changed, &areas, 9).unwrap();
    assert_eq!(bytes[1 + 3 * 3 + 1], FORM_AREAS);
    assert_eq!(base(&bytes), Some(9));
    assert!(bytes.len() < 96, "two cells of one colour are a few runs: {}", bytes.len());
    let mut held = first.clone();
    let address = held.as_ptr();
    let read = decode_into(&bytes, Some(Held { version: 9, colours: Some(PALETTE.len()) }), &mut held).unwrap();
    assert_eq!(read.areas, areas.to_vec());
    assert_eq!((read.palette.as_slice(), read.screen), (PALETTE.as_slice(), 1));
    assert_eq!(held, changed, "the areas laid, the rest as held");
    assert_eq!(held.as_ptr(), address, "read in place, with no copy of the page");
    assert_eq!(decode(&bytes, Some((9, &first))).unwrap().indices, changed, "the copying reader agrees");
    assert_eq!(decode(&bytes, Some((8, &first))), Err(FrameError::Base), "against another frame");
    assert_eq!(decode(&bytes, None), Err(FrameError::Base), "against no frame");
}

/// DEC-8358: what changed is kept as one rectangle a band, each the union
/// of what changed in it, and a rectangle across bands is cut at them.
#[test]
fn bands_keep_a_rectangle_a_band() {
    let mut bands = Bands::of(PageArea { x: 10, y: 15, width: 4, height: 10 });
    assert_eq!(bands.areas().collect::<Vec<_>>(), [PageArea { x: 10, y: 15, width: 4, height: 5 }, PageArea { x: 10, y: 20, width: 4, height: 5 }]);
    bands.add(PageArea { x: 100, y: 0, width: 2, height: 2 });
    bands.add(PageArea { x: 300, y: 480, width: 2, height: 20 });
    assert_eq!(
        bands.areas().collect::<Vec<_>>(),
        [PageArea { x: 10, y: 0, width: 92, height: 20 }, PageArea { x: 10, y: 20, width: 4, height: 5 }, PageArea { x: 300, y: 480, width: 2, height: 20 }]
    );
    assert!(areas_sent(&bands.areas().collect::<Vec<_>>()));
    assert!(Bands::whole().whole_page());
    assert_eq!(Bands::whole().areas().count(), MAX_AREAS);
    assert!(Bands::of(PageArea { width: 0, ..PageArea::WHOLE }).is_empty(), "nothing off the page or empty");
}

/// TODO-6563 item 3 and DEC-8358: an areas form is read as strictly as a
/// whole image: an area reaching off the page, across a band or holding no
/// dot, areas out of band order or too many, runs that do not fill them
/// exactly, and a dot outside the palette are each refused.
#[test]
fn a_broken_area_is_refused() {
    let first = page();
    let area = PageArea { x: 0, y: 0, width: 4, height: 2 };
    let good = encode_areas(&PALETTE, 0, &first, &[area], 3).unwrap();
    let fields = 1 + 3 * 3 + 2 + VERSION_BYTES + 1;
    let with_area = |area: PageArea| {
        let mut bytes = good.clone();
        for (at, field) in [area.x, area.y, area.width, area.height].into_iter().enumerate() {
            bytes[fields + 2 * at..fields + 2 * at + 2].copy_from_slice(&field.to_be_bytes());
        }
        decode(&bytes, Some((3, &first)))
    };
    assert_eq!(with_area(PageArea { x: PAGE_WIDTH - 3, ..area }), Err(FrameError::Shape), "off the page to the right");
    assert_eq!(with_area(PageArea { y: PAGE_HEIGHT - 1, ..area }), Err(FrameError::Shape), "off the page below");
    assert_eq!(with_area(PageArea { width: 0, ..area }), Err(FrameError::Shape), "no dot");
    assert_eq!(with_area(PageArea { width: 5, ..area }), Err(FrameError::Shape), "runs short of the area");
    assert_eq!(with_area(PageArea { width: 2, ..area }), Err(FrameError::Shape), "runs past the area");
    assert_eq!(with_area(PageArea { y: BAND_ROWS - 1, ..area }), Err(FrameError::Shape), "across two bands");
    let two = [PageArea { y: 40, ..area }, PageArea { y: 20, ..area }];
    assert_eq!(encode_areas(&PALETTE, 0, &first, &two, 3), None, "the writer refuses areas out of band order");
    let mut swapped = encode_areas(&PALETTE, 0, &first, &[two[1], two[0]], 3).unwrap();
    let count_at = fields - 1;
    swapped[fields..fields + AREA_BYTES * 2].rotate_left(AREA_BYTES);
    assert_eq!(decode(&swapped, Some((3, &first))), Err(FrameError::Shape), "the reader refuses them too");
    let mut same_band = encode_areas(&PALETTE, 0, &first, &[two[1], two[0]], 3).unwrap();
    same_band[fields + AREA_BYTES + 2..fields + AREA_BYTES + 4].copy_from_slice(&20_u16.to_be_bytes());
    assert_eq!(decode(&same_band, Some((3, &first))), Err(FrameError::Shape), "two areas in one band");
    let mut none = good.clone();
    none[count_at] = 0;
    assert_eq!(decode(&none, Some((3, &first))), Err(FrameError::Shape), "no area");
    let mut many = good.clone();
    many[count_at] = u8::try_from(MAX_AREAS + 1).unwrap();
    assert_eq!(decode(&many, Some((3, &first))), Err(FrameError::Shape), "more areas than bands");
    let mut outside = good.clone();
    let runs = fields + AREA_BYTES;
    outside[runs] = 3;
    assert_eq!(decode(&outside, Some((3, &first))), Err(FrameError::Index), "a dot outside the palette");
    assert_eq!(encode_areas(&PALETTE, 0, &first, &[PageArea { x: PAGE_WIDTH, ..area }], 3), None, "the writer refuses an area off the page");
    // Every dot laid within the palette, but the frame held has a dot past
    // this image's fewer colours: the frame that results is refused.
    let held: Vec<u8> = vec![2; PAGE_DOTS];
    let fewer = encode_areas(&PALETTE[..2], 0, &vec![0; PAGE_DOTS], &[area], 3).unwrap();
    assert_eq!(decode(&fewer, Some((3, &held))), Err(FrameError::Index));
}
