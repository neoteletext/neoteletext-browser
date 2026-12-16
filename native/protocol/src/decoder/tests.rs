//! The decoder pipe's tests: every kind round trips, and what a decoder
//! may not send, or sends malformed, is refused.

#[cfg(feature = "interaction")]
use super::kinds::KIND_INPUT_CONTROL;
use super::kinds::{KIND_ARRIVED, KIND_BOOKMARK_FOLDER, KIND_END, KIND_FRAME, KIND_PICTURE_FONT, KIND_PICTURE_OUTPUT};
use super::*;
use crate::frame::PAGE_DOTS;
use crate::{MAX_PAGE_TITLE, ProtocolError};
use neoteletext_core::limits::SUBCODE_ANY;

#[test]
fn a_long_title_is_cut_on_a_character_boundary() {
    // Two-byte 'é' straddles the limit: cutting at the byte would leave
    // half a character, which arrives as U+FFFD.
    let title = format!("{}é", "a".repeat(MAX_PAGE_TITLE - 1));
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &FromDecoder::Arrived { page: 0x100, title }).unwrap();
    let arrived = read_from_decoder(&mut bytes.as_slice()).unwrap();
    assert_eq!(arrived, Some(FromDecoder::Arrived { page: 0x100, title: "a".repeat(MAX_PAGE_TITLE - 1) }));
}

/// The first band of a ReGIS picture, as a picture sent as it is drawn
/// begins (DEC-7716 item 12), with one pixel that is not colour 0.
fn regis_picture() -> crate::regis::RegisPicture {
    let mut packed = vec![0; crate::regis::MAX_PART_PACKED];
    packed[9] = 0x3A;
    let mut palette = [[0; 3]; crate::regis::REGIS_COLOURS];
    palette[3] = [51, 204, 51];
    crate::regis::RegisPicture {
        commits: 7,
        work: 709_728,
        language: crate::regis::PictureLanguage::Regis,
        palette,
        number: 1,
        base: 0,
        area: crate::regis::RegisArea::first_band(crate::regis::PictureLanguage::Regis),
        packed,
    }
}

/// A whole ReGIS picture in one, as a snapshot's is.
fn regis_whole_picture() -> crate::regis::RegisPicture {
    let mut packed = vec![0; crate::regis::PICTURE_PACKED];
    packed[9] = 0x3A;
    crate::regis::RegisPicture { area: crate::regis::RegisArea::whole(crate::regis::PictureLanguage::Regis), packed, ..regis_picture() }
}

/// A part of a picture: `area` of it, laid over picture 1.
fn regis_part(area: crate::regis::RegisArea) -> crate::regis::RegisPicture {
    crate::regis::RegisPicture { number: 2, base: 1, area, packed: vec![0x3A; area.pixels() / 2], ..regis_picture() }
}

/// TODO-8317: a view's place in the channel's list of sub-pages is sent
/// only within its bounds, and only with a sub-page chosen.
#[test]
fn a_sub_page_place_outside_its_bounds_or_without_a_sub_page_is_refused() {
    let refused = |view: View| write_to_decoder(&mut Vec::new(), &ToDecoder::View(view)).is_err();
    assert!(refused(View { page: 0x852, subpage: Some(3), place: Some(0), ..View::default() }), "places count from 1");
    assert!(refused(View { page: 0x852, subpage: Some(3), place: Some(8_191), ..View::default() }), "past the most sub-pages a page has");
    assert!(refused(View { page: 0x852, place: Some(1), ..View::default() }), "a place with no sub-page chosen");
}

/// REQ-6399 item 2: a part outside the picture, on an odd column, of the
/// wrong length, or a whole picture that is not the whole area, is refused.
#[test]
fn a_regis_part_that_does_not_fit_is_refused() {
    use crate::regis::RegisArea;
    let refused =
        |picture: crate::regis::RegisPicture| write_to_core(&mut Vec::new(), &FromDecoder::Regis { page: 0x123, sub: 0, picture, pick: None }).is_err();
    assert!(!refused(regis_part(RegisArea { x: 958, y: 539, width: 2, height: 1 })), "the last two pixels");
    assert!(refused(regis_part(RegisArea { x: 958, y: 539, width: 4, height: 1 })), "past the right edge");
    assert!(refused(regis_part(RegisArea { x: 0, y: 539, width: 2, height: 2 })), "past the bottom");
    assert!(refused(regis_part(RegisArea { x: 1, y: 0, width: 2, height: 1 })), "an odd column");
    assert!(refused(regis_part(RegisArea { x: 0, y: 0, width: 3, height: 1 })), "an odd width");
    let mut short = regis_part(RegisArea { x: 0, y: 0, width: 4, height: 2 });
    short.packed.pop();
    assert!(refused(short), "not its area's pixels");
    assert!(refused(crate::regis::RegisPicture { base: 0, ..regis_part(RegisArea { x: 0, y: 0, width: 4, height: 2 }) }), "a whole picture of a part's area");
    assert!(refused(crate::regis::RegisPicture { number: 0, ..regis_picture() }), "no number");
}

/// A pick record of one drawing under the picture's first twenty pixels.
fn regis_pick() -> crate::regis::RegisPick {
    let mut record = vec![0_u16; crate::regis::PICTURE_PIXELS];
    record[..20].fill(12);
    crate::regis::RegisPick::of(&record, [(12, -5, 3)].into_iter(), crate::regis::PictureLanguage::Regis)
}

/// DEC-6335: a decoder cannot send a ReGIS picture of the wrong size, a
/// sub-code that names no sub-page, or a pick record that does not cover
/// the picture; each is refused whole.
#[test]
fn a_regis_picture_out_of_bounds_is_refused() {
    let good = FromDecoder::Regis { page: 0x123, sub: 0, picture: regis_picture(), pick: Some(regis_pick()) };
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &good).unwrap();
    assert_eq!(read_from_decoder(&mut bytes.as_slice()).unwrap().unwrap(), good);
    // A byte short, and a byte over.
    let length = bytes.len();
    for wrong in [length - 1, length + 1] {
        let mut cut = bytes.clone();
        cut.resize(wrong, 0);
        let payload = u32::try_from(wrong - 5).unwrap().to_be_bytes();
        cut[1..5].copy_from_slice(&payload);
        assert!(read_from_decoder(&mut cut.as_slice()).is_err(), "{wrong} bytes");
    }
    // Sub-code 3F7F, in the two bytes after the page.
    let mut any = bytes.clone();
    any[7..9].copy_from_slice(&0x3F7F_u16.to_be_bytes());
    assert!(read_from_decoder(&mut any.as_slice()).is_err());
    let short = crate::regis::RegisPick { origins: Vec::new(), runs: vec![(1, 10)] };
    assert!(write_to_core(&mut Vec::new(), &FromDecoder::Regis { page: 0x123, sub: 0, picture: regis_picture(), pick: Some(short) }).is_err());
    let mut small = regis_picture();
    small.packed.pop();
    assert!(write_to_core(&mut Vec::new(), &FromDecoder::Regis { page: 0x123, sub: 0, picture: small, pick: Some(regis_pick()) }).is_err());
}

/// DEC-7715, DEC-7716 item 12: a NAPLPS picture's first band, 960 by
/// 400, with a pick record covering the whole 960 by 540 raster, goes
/// from the decoder to the trusted core; a pick record that does not cover
/// the raster is refused with it.
#[test]
fn a_naplps_pictures_first_band_and_its_pick_record_go_to_the_core() {
    use crate::regis::{MAX_PART_PACKED, PICTURE_WIDTH, PictureLanguage, RegisArea, RegisPick, RegisPicture};
    let picture = RegisPicture {
        language: PictureLanguage::Naplps,
        area: RegisArea::first_band(PictureLanguage::Naplps),
        packed: vec![0x12; MAX_PART_PACKED],
        ..regis_picture()
    };
    let mut record = vec![0_u16; PictureLanguage::Naplps.pixels()];
    record[539 * PICTURE_WIDTH..].fill(4);
    let pick = RegisPick::of(&record, [(4, 0, 539)].into_iter(), PictureLanguage::Naplps);
    let good = FromDecoder::Regis { page: 0x200, sub: 0, picture: picture.clone(), pick: Some(pick) };
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &good).unwrap();
    assert_eq!(read_from_decoder(&mut bytes.as_slice()).unwrap().unwrap(), good);
    let short = RegisPick { origins: vec![crate::regis::PickOrigin { drawing: 4, x: 0, y: 0 }], runs: vec![(4, 960)] };
    assert!(write_to_core(&mut Vec::new(), &FromDecoder::Regis { page: 0x200, sub: 0, picture, pick: Some(short) }).is_err(), "one row's pick record");
}

#[test]
fn every_kind_round_trips() {
    for message in [
        ToDecoder::Data(vec![1, 2, 3]),
        ToDecoder::Whole { packets: true, pushed: true, more: false, bytes: vec![0; 42] },
        ToDecoder::Whole { packets: false, pushed: false, more: false, bytes: b"PN,10000\n".to_vec() },
        ToDecoder::Whole { packets: true, pushed: false, more: true, bytes: vec![0; 42] },
        ToDecoder::End,
        ToDecoder::Showing(vec![0x100, 0x899]),
        ToDecoder::Close,
        ToDecoder::Region(Some(NIBBLE_MASK)),
        ToDecoder::Region(None),
        // ANIM-15 (REQ-6536): the viewer's setting, either way.
        ToDecoder::PaintGradually(false),
        ToDecoder::PaintGradually(true),
        // RULE-27 (DEC-7143): whether the view's sound is heard, either way.
        ToDecoder::SoundHeard(false),
        ToDecoder::SoundHeard(true),
        // Script-api.md section 3.7's `renderShare` (DEC-7888), at both
        // ends of its bounds.
        ToDecoder::RenderShare(crate::sound::RenderShare { used_percent: 0, fair_percent: 0 }),
        ToDecoder::RenderShare(crate::sound::RenderShare { used_percent: crate::sound::MOST_PERCENT, fair_percent: 70 }),
        ToDecoder::PictureFont(FontPart { language: interface_core::canvas::PictureLanguage::Regis, total: 0, offset: 0, bytes: Vec::new() }),
        ToDecoder::PictureFont(FontPart { language: interface_core::canvas::PictureLanguage::Naplps, total: 9, offset: 4, bytes: b"glyph".to_vec() }),
        ToDecoder::View(View { page: 0x302, reveal: true, hold: false, mix: true, subpage: Some(2), place: None }),
        // TODO-8317: the place in the channel's list, at both its bounds.
        ToDecoder::View(View { page: 0x852, subpage: Some(3), place: Some(1), ..View::default() }),
        ToDecoder::View(View { page: 0x852, subpage: Some(0x3F7E), place: Some(8_190), ..View::default() }),
        ToDecoder::View(View { page: 0x100, ..View::default() }),
        ToDecoder::SubPageRows { page: 0x210, range: SubPageRange { first: 8_126, count: 64 } },
        ToDecoder::Picture(interface_core::picture::PictureChoice { level: 0, fit: 1, align: 8, background: 7, hold_mosaics: true }),
        // REQ-6374: what the pointer is doing to a sub-page's ReGIS picture.
        ToDecoder::RegisViewer { page: 0x103, sub: 2, viewer: crate::regis::RegisViewer { hovered: 12, pressed: 65_535, typing: true } },
        ToDecoder::RegisViewer { page: 0x103, sub: 0, viewer: crate::regis::RegisViewer::default() },
    ] {
        let mut bytes = Vec::new();
        write_to_decoder(&mut bytes, &message).unwrap();
        assert_eq!(read_from_core(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
    let mut indices = vec![0; PAGE_DOTS];
    indices[7] = 1;
    for message in [
        FromDecoder::Arrived { page: 0x100, title: "Headlines".into() },
        // TODO-6748: a picture's title after its page arrived.
        FromDecoder::PictureTitle { page: 0x104, title: "Weather map".into() },
        FromDecoder::Updated { page: 0x302 },
        FromDecoder::Confined,
        FromDecoder::AudioReceiver(AudioReceiver { store_bytes: 4_194_304, objects: 256, records_in_flight: 8 }),
        FromDecoder::StoreFull,
        FromDecoder::Missing(vec![0x100, 0x899]),
        FromDecoder::Frame { page: 0x123, palette: vec![[0, 0, 0], [255, 255, 255]], screen: 1, indices },
        // ANIM-5 and DEC-8358: a page's changed rectangles, one cell; two
        // cells in bands far apart; and the page's last dot.
        FromDecoder::FrameAreas {
            page: 0x123,
            palette: vec![[0, 0, 0], [255, 255, 255]],
            screen: 1,
            areas: vec![PageArea { x: 12, y: 20, width: 12, height: 20 }],
            indices: vec![1; 240],
        },
        FromDecoder::FrameAreas {
            page: 0x123,
            palette: vec![[0, 0, 0], [255, 255, 255]],
            screen: 1,
            areas: vec![PageArea { x: 12, y: 20, width: 12, height: 20 }, PageArea { x: 300, y: 440, width: 24, height: 20 }],
            indices: [vec![1; 240], vec![0; 480]].concat(),
        },
        FromDecoder::FrameAreas {
            page: 0x123,
            palette: vec![[0, 0, 0]],
            screen: 0,
            areas: vec![PageArea { x: 479, y: 499, width: 1, height: 1 }],
            indices: vec![0],
        },
        FromDecoder::Regis { page: 0x123, sub: 2, picture: regis_picture(), pick: Some(regis_pick()) },
        // REQ-6399: a part of a picture, with no pick record; and a part that changed nowhere.
        FromDecoder::Regis { page: 0x123, sub: 2, picture: regis_part(crate::regis::RegisArea { x: 10, y: 20, width: 6, height: 2 }), pick: None },
        FromDecoder::Regis { page: 0x123, sub: 2, picture: regis_part(crate::regis::RegisArea::default()), pick: None },
        FromDecoder::Regis { page: 0x123, sub: 0, picture: regis_picture(), pick: Some(crate::regis::RegisPick::default()) },
        // REQ-6376: a sub-page's drawing links, some and none.
        #[cfg(feature = "links")]
        FromDecoder::RegisLinks { page: 0x105, sub: 0, links: vec![(11, "100".into()), (65_535, "web:https://example.invalid/a".into())] },
        #[cfg(feature = "links")]
        FromDecoder::RegisLinks { page: 0x105, sub: 3, links: Vec::new() },
        FromDecoder::SubPages { page: 0x302, step: SubPageStep { count: 3, shown: 2, place: Some(1), previous: Some(1), next: Some(3) } },
        FromDecoder::SubPageCount { page: 0x210, count: 8_190 },
        FromDecoder::SubPageCount { page: 0x210, count: 0 },
        FromDecoder::SubPageRows { page: 0x210, rows: SubPageRows { count: 3, first: 1, rows: vec![(2, "Story 2/3".into()), (3, "Comments".into())] } },
        FromDecoder::SubPages { page: 0x100, step: SubPageStep { count: 1, shown: SUBCODE_ANY, place: Some(0), previous: None, next: None } },
        FromDecoder::Bookmark(BookmarkEntry::Folder("Bookmarks bar".into())),
        FromDecoder::Bookmark(BookmarkEntry::FolderEnd),
        FromDecoder::Bookmark(BookmarkEntry::Link { name: "Teefax".into(), address: "https://teastop.co.uk/teefax/".into() }),
        FromDecoder::BookmarksRead { skipped: 3 },
        FromDecoder::ChannelLog { level: interface_core::console::Level::Warning, page: Some(0x1A0 - 0xA0), text: "Weather feed late".into() },
        FromDecoder::ChannelLog { level: interface_core::console::Level::Info, page: None, text: "Started".into() },
        FromDecoder::PictureConverted { tti: b"PN,10000\n".to_vec(), t42: vec![0; 42], summary: "8 colours".into() },
        FromDecoder::PictureRefused("the picture could not be read".into()),
        FromDecoder::PictureOutput { language: interface_core::canvas::PictureLanguage::Regis, output: Ok(b"\x1bPpS(E)\x1b\\".to_vec()) },
        FromDecoder::PictureOutput { language: interface_core::canvas::PictureLanguage::Naplps, output: Err("too large".into()) },
        FromDecoder::FontChecked { language: interface_core::canvas::PictureLanguage::Regis, refusal: None },
        FromDecoder::FontChecked { language: interface_core::canvas::PictureLanguage::Naplps, refusal: Some("line 3: no glyph".into()) },
    ] {
        let mut bytes = Vec::new();
        write_to_core(&mut bytes, &message).unwrap();
        assert_eq!(read_from_decoder(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
}

/// Decision 71: a bookmark's text longer than its bound is refused,
/// and the Netscape file is known by its first line alone.
#[test]
fn a_bookmark_entry_is_held_to_its_bounds() {
    let mut bytes = vec![KIND_BOOKMARK_FOLDER];
    let length = MAX_BOOKMARK_NAME + 1;
    bytes.extend_from_slice(&u32::try_from(length + 2).unwrap().to_be_bytes());
    bytes.extend_from_slice(&u16::try_from(length).unwrap().to_be_bytes());
    bytes.extend(std::iter::repeat_n(b'a', length));
    assert!(read_from_decoder(&mut bytes.as_slice()).is_err());
    let link = FromDecoder::Bookmark(BookmarkEntry::Link { name: "n".into(), address: "h".repeat(crate::MAX_ADDRESS + 9) });
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &link).unwrap();
    let Some(FromDecoder::Bookmark(BookmarkEntry::Link { address, .. })) = read_from_decoder(&mut bytes.as_slice()).unwrap() else { panic!("a link") };
    assert_eq!(address.len(), crate::MAX_ADDRESS, "cut to its bound as it is sent");
    assert!(is_netscape_bookmarks(b"\xef\xbb\xbf \n<!doctype netscape-bookmark-file-1>\n<DL>"));
    assert!(!is_netscape_bookmarks(b"<html><!DOCTYPE NETSCAPE-Bookmark-file-1>"));
    assert!(!is_netscape_bookmarks(b"<!DOCTYPE NETSCAPE"));
}

/// REQ-INT-111: a control record's body goes to the trusted core as
/// sent, within one fragment's body.
#[cfg(feature = "interaction")]
#[test]
fn an_input_control_body_round_trips_within_its_bound() {
    let message = FromDecoder::InputControl { body: vec![0xFF, 0x01, 2, 0] };
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &message).unwrap();
    assert_eq!(read_from_decoder(&mut bytes.as_slice()).unwrap().unwrap(), message);
    let long = FromDecoder::InputControl { body: vec![0; neoteletext_input::control::MAX_BODY + 1] };
    assert!(write_to_core(&mut Vec::new(), &long).is_err());
    let mut bytes = vec![KIND_INPUT_CONTROL];
    bytes.extend_from_slice(&u32::try_from(neoteletext_input::control::MAX_BODY + 1).unwrap().to_be_bytes());
    bytes.extend(std::iter::repeat_n(0, neoteletext_input::control::MAX_BODY + 1));
    assert!(read_from_decoder(&mut bytes.as_slice()).is_err());
}

/// Decision 67: a view names a real sub-page, never "any"; a sub-page
/// list is bounded; Fastext's targets round-trip and their bounds hold.
#[test]
fn page_controls_keep_their_bounds() {
    let any = View { page: 0x100, subpage: Some(SUBCODE_ANY), ..View::default() };
    assert!(write_to_decoder(&mut Vec::new(), &ToDecoder::View(any)).is_err());
    let mut bytes = Vec::new();
    write_to_decoder(&mut bytes, &ToDecoder::View(View { page: 0x100, ..View::default() })).unwrap();
    bytes[5] = 0x10;
    assert!(read_from_core(&mut bytes.as_slice()).is_err(), "an unknown view flag");
    // Decision 112: the standard's 8,190, never more, and rows within the
    // budget a message carries.
    let most = u16::try_from(neoteletext_core::limits::MAX_SUBPAGES).unwrap();
    assert!(write_to_core(&mut Vec::new(), &FromDecoder::SubPageCount { page: 0x100, count: most }).is_ok());
    assert!(write_to_core(&mut Vec::new(), &FromDecoder::SubPageCount { page: 0x100, count: most + 1 }).is_err());
    let many = FromDecoder::SubPages { page: 0x100, step: SubPageStep { count: most + 1, shown: 1, ..SubPageStep::default() } };
    assert!(write_to_core(&mut Vec::new(), &many).is_err());
    let rows = SubPageRows { count: most, first: 0, rows: vec![(1, String::new()); SUBPAGE_ROWS + 1] };
    assert!(write_to_core(&mut Vec::new(), &FromDecoder::SubPageRows { page: 0x100, rows }).is_err());
    #[cfg(feature = "links")]
    {
        use crate::links::{Fastext, FastextTarget};
        let target = |page, subcode, service| Some(FastextTarget { page, subcode, service });
        let fastext = Fastext {
            keys: [target(0x200, None, None), None, target(0x302, Some(4), None), target(0x101, None, Some(1)), target(0x100, None, None)],
            row24: true,
            linked: true,
            prompts: [Some((1, 8)), None, Some((20, 10)), None],
        };
        let message = FromDecoder::Links { page: 0x100, with_image: true, candidates: Vec::new(), numbers: Vec::new(), controls: Vec::new(), fastext };
        let mut bytes = Vec::new();
        write_to_core(&mut bytes, &message).unwrap();
        assert_eq!(read_from_decoder(&mut bytes.as_slice()).unwrap().unwrap(), message);
        let wrong = Fastext { keys: [target(0x0FF, None, None), None, None, None, None], row24: false, linked: true, prompts: [None; 4] };
        let wrong = FromDecoder::Links { page: 0x100, with_image: true, candidates: Vec::new(), numbers: Vec::new(), controls: Vec::new(), fastext: wrong };
        assert!(write_to_core(&mut Vec::new(), &wrong).is_err(), "not a display page");
        let wrong = Fastext { keys: [None; 5], row24: true, linked: false, prompts: [Some((35, 6)), None, None, None] };
        let wrong = FromDecoder::Links { page: 0x100, with_image: true, candidates: Vec::new(), numbers: Vec::new(), controls: Vec::new(), fastext: wrong };
        assert!(write_to_core(&mut Vec::new(), &wrong).is_err(), "a prompt past the row's end");
    }
}

#[test]
fn a_decoder_cannot_send_what_it_may_not() {
    // A decoder sending the trusted core's own kind.
    let mut bytes = Vec::new();
    write_to_decoder(&mut bytes, &ToDecoder::End).unwrap();
    assert!(matches!(read_from_decoder(&mut bytes.as_slice()), Err(ProtocolError::UnknownKind(KIND_END))));
    // A screen colour outside its palette, then an index.
    let mut payload = vec![0x01, 0x00, 1, 0, 0, 0, 1];
    payload.extend(std::iter::repeat_n(0, PAGE_DOTS));
    let mut bytes = vec![KIND_FRAME];
    bytes.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(&payload);
    assert!(matches!(read_from_decoder(&mut bytes.as_slice()), Err(ProtocolError::BadValue("screen colour outside the palette"))));
    payload[6] = 0;
    payload[7] = 1;
    let mut bytes = vec![KIND_FRAME];
    bytes.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(&payload);
    assert!(matches!(read_from_decoder(&mut bytes.as_slice()), Err(ProtocolError::BadValue("index outside the palette"))));
    // A hexadecimal page number.
    let mut bytes = vec![KIND_ARRIVED, 0, 0, 0, 4, 0x1A, 0x00, 0, 0];
    assert!(matches!(read_from_decoder(&mut bytes.as_slice()), Err(ProtocolError::BadValue("page number"))));
    // A title longer than a row.
    bytes = vec![KIND_ARRIVED, 0, 0, 0, 4, 0x01, 0x00, 0xFF, 0xFF];
    assert!(matches!(read_from_decoder(&mut bytes.as_slice()), Err(ProtocolError::BadValue("title too long"))));
}

/// Finding F-29: the trusted core never writes a decoder a page it would
/// refuse, nor more pages than a channel has. REQ-300: a page with a
/// hexadecimal digit, reached by a link, is shown like any other; a number
/// the standard reserves is no page.
#[test]
fn showing_holds_channel_pages_and_no_more_than_a_channel_has() {
    let write = |pages: Vec<u16>| write_to_decoder(&mut Vec::new(), &ToDecoder::Showing(pages));
    assert!(write(vec![0x100, 0x899]).is_ok());
    assert!(write(vec![0x100, 0x1A0, 0x8FC]).is_ok(), "a hexadecimal page");
    for reserved in [0x1FD, 0x2FE, 0x8FF, 0x1BE, 0x1F0, 0x0FF, 0x900] {
        assert!(write(vec![0x100, reserved]).is_err(), "{reserved:X}");
    }
    assert!(write(vec![0x100; PAGES + 1]).is_err(), "too many");
}

/// A region is four bits, on either side of the pipe.
#[test]
fn a_region_over_four_bits_is_refused() {
    assert!(write_to_decoder(&mut Vec::new(), &ToDecoder::Region(Some(NIBBLE_MASK + 1))).is_err());
}

/// The picture converter's messages are bounded both ways: a choice outside
/// its lists, hold mosaics above Level 1.5, and a page past the bound are
/// refused when written and when read.
#[test]
fn picture_messages_are_bounded() {
    use crate::picture::MAX_PICTURE_PAGE;
    use interface_core::picture::PictureChoice;
    let mut bytes = Vec::new();
    for bad in [PictureChoice { level: 3, ..PictureChoice::default() }, PictureChoice { hold_mosaics: true, ..PictureChoice::default() }] {
        assert!(write_to_decoder(&mut bytes, &ToDecoder::Picture(bad)).is_err());
    }
    let too_long = FromDecoder::PictureConverted { tti: vec![b' '; MAX_PICTURE_PAGE + 1], t42: Vec::new(), summary: String::new() };
    assert!(write_to_core(&mut bytes, &too_long).is_err());
    // Read: a choice whose hold flag is 2, and a page claiming more than the bound.
    let mut frame = vec![145, 0, 0, 0, 5, 0, 0, 4, 0, 2];
    assert!(read_from_core(&mut frame.as_slice()).is_err());
    let length = u32::try_from(MAX_PICTURE_PAGE + 1).unwrap().to_be_bytes();
    frame = vec![146, 0, 0, 0, 4];
    frame.extend(length);
    assert!(read_from_decoder(&mut frame.as_slice()).is_err());
}

/// ANIM-5: a page's rectangle is refused outside the page, empty, with
/// dots that are not its own, or an index outside the palette.
/// DEC-8358: a decoder's changed rectangles are refused when one is off
/// the page, empty, across two bands, in a band at or above the one before
/// it, or more than the bands, or when the dots are not theirs or lie
/// outside the palette; written past the writer's check, the reader
/// refuses them too.
#[test]
fn frame_areas_outside_their_bounds_are_refused() {
    let palette = vec![[0, 0, 0], [255, 255, 255]];
    let cell = |y: u16| PageArea { x: 0, y, width: 1, height: 1 };
    let mut too_many: Vec<PageArea> = (0..25).map(|band| cell(band * 20)).collect();
    too_many.push(cell(499));
    for (areas, indices) in [
        (vec![PageArea { x: 470, y: 0, width: 11, height: 1 }], vec![0; 11]),
        (vec![PageArea { x: 0, y: 499, width: 1, height: 2 }], vec![0; 2]),
        (vec![PageArea { x: 0, y: 0, width: 0, height: 5 }], vec![]),
        (vec![PageArea { x: 0, y: 0, width: 2, height: 2 }], vec![0; 3]),
        (vec![PageArea { x: 0, y: 0, width: 1, height: 1 }], vec![2]),
        (vec![PageArea { x: 0, y: 19, width: 1, height: 2 }], vec![0; 2]),
        (vec![cell(40), cell(20)], vec![0; 2]),
        (vec![cell(20), cell(39)], vec![0; 2]),
        (vec![], vec![]),
        (too_many, vec![0; 26]),
    ] {
        let message = FromDecoder::FrameAreas { page: 0x100, palette: palette.clone(), screen: 0, areas: areas.clone(), indices };
        assert!(write_to_core(&mut Vec::new(), &message).is_err(), "{areas:?}");
    }
    let read = |areas: &[[u16; 4]], dots: usize| {
        let mut payload = vec![0x01, 0x00, 1, 0, 0, 0, 0, u8::try_from(areas.len()).unwrap()];
        for area in areas {
            for field in area {
                payload.extend_from_slice(&field.to_be_bytes());
            }
        }
        payload.extend_from_slice(&vec![0; dots]);
        let mut bytes = vec![kinds::KIND_FRAME_AREAS];
        bytes.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
        bytes.extend_from_slice(&payload);
        read_from_decoder(&mut bytes.as_slice())
    };
    assert!(read(&[[0, 0, 1, 1]], 1).is_ok(), "the reader's own form, well made");
    assert!(read(&[[470, 0, 11, 1]], 11).is_err(), "off the page");
    assert!(read(&[[0, 40, 1, 1], [0, 20, 1, 1]], 2).is_err(), "bands out of order");
    assert!(read(&[[0, 20, 1, 1], [0, 39, 1, 1]], 2).is_err(), "two in one band");
    assert!(read(&[[0, 19, 1, 2]], 2).is_err(), "across two bands");
    assert!(read(&[], 0).is_err(), "no area");
}

/// Renderer parity PAR-36 item 2: a picture converter's output in a
/// picture language is carried up to its bound, and one longer is refused
/// both when written and when read.
#[test]
fn a_picture_output_is_held_to_its_bound() {
    use crate::picture::MAX_PICTURE_OUTPUT;
    use interface_core::canvas::PictureLanguage;
    let largest = FromDecoder::PictureOutput { language: PictureLanguage::Naplps, output: Ok(vec![0x20; MAX_PICTURE_OUTPUT]) };
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &largest).unwrap();
    assert_eq!(read_from_decoder(&mut bytes.as_slice()).unwrap().unwrap(), largest);
    let longer = FromDecoder::PictureOutput { language: PictureLanguage::Regis, output: Ok(vec![0x20; MAX_PICTURE_OUTPUT + 1]) };
    assert!(write_to_core(&mut Vec::new(), &longer).is_err());
    let mut bytes = vec![KIND_PICTURE_OUTPUT];
    let length = MAX_PICTURE_OUTPUT + 1;
    bytes.extend_from_slice(&u32::try_from(length + 6).unwrap().to_be_bytes());
    bytes.extend_from_slice(&[0, 1]);
    bytes.extend_from_slice(&u32::try_from(length).unwrap().to_be_bytes());
    bytes.extend(std::iter::repeat_n(0x20, length));
    assert!(read_from_decoder(&mut bytes.as_slice()).is_err());
}

/// Renderer parity PAR-35: a font for pictures goes to a decoder in parts
/// of at most a chunk that cover it exactly; a font over its language's
/// bound, or a part past the font's end, is refused when written and when
/// read.
#[test]
fn a_picture_font_goes_in_bounded_parts() {
    use crate::regis::{MAX_NAPLPS_FONT_BYTES, MAX_REGIS_FONT_BYTES, font_parts};
    use interface_core::canvas::PictureLanguage;
    let font = vec![b'#'; MAX_REGIS_FONT_BYTES];
    let parts = font_parts(PictureLanguage::Regis, &font);
    assert_eq!(parts.len(), MAX_REGIS_FONT_BYTES.div_ceil(MAX_CHUNK));
    let mut joined = Vec::new();
    for part in &parts {
        assert_eq!(usize::try_from(part.offset).unwrap(), joined.len());
        let mut bytes = Vec::new();
        write_to_decoder(&mut bytes, &ToDecoder::PictureFont(part.clone())).unwrap();
        let Some(ToDecoder::PictureFont(read)) = read_from_core(&mut bytes.as_slice()).unwrap() else { panic!("a font part") };
        joined.extend_from_slice(&read.bytes);
    }
    assert_eq!(joined, font);
    let over = FontPart { language: PictureLanguage::Naplps, total: u32::try_from(MAX_NAPLPS_FONT_BYTES + 1).unwrap(), offset: 0, bytes: b"#".to_vec() };
    assert!(write_to_decoder(&mut Vec::new(), &ToDecoder::PictureFont(over)).is_err(), "a NAPLPS font over 256 KiB");
    let past = FontPart { language: PictureLanguage::Regis, total: 3, offset: 2, bytes: b"##".to_vec() };
    assert!(write_to_decoder(&mut Vec::new(), &ToDecoder::PictureFont(past)).is_err(), "a part past the font's end");
    let mut bytes = vec![KIND_PICTURE_FONT, 0, 0, 0, 11, 1];
    bytes.extend_from_slice(&u32::try_from(MAX_NAPLPS_FONT_BYTES + 1).unwrap().to_be_bytes());
    bytes.extend_from_slice(&[0, 0, 0, 0, b'#', b'#']);
    assert!(read_from_core(&mut bytes.as_slice()).is_err(), "read: over the bound");
}

/// REQ-6885 items 1, 3 and 4: the snapshot place, its blanked source's
/// pieces, its image as a frame or a whole ReGIS picture, and a refusal
/// each round trip.
#[test]
fn snapshot_messages_round_trip() {
    for message in [ToDecoder::Snapshot { page: 0x100, sub: SUBCODE_ANY }, ToDecoder::Snapshot { page: 0x899, sub: 0x3F7E }] {
        let mut bytes = Vec::new();
        write_to_decoder(&mut bytes, &message).unwrap();
        assert_eq!(read_from_core(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
    let mut indices = vec![0; PAGE_DOTS];
    indices[PAGE_DOTS - 1] = 1;
    for message in [
        FromDecoder::SnapshotSource(vec![0x15; 42 * 3]),
        FromDecoder::SnapshotDrawn { page: 0x100, sub: 0, image: SnapshotImage::Frame { palette: vec![[0, 0, 0], [255, 255, 0]], screen: 0, indices } },
        FromDecoder::SnapshotDrawn { page: 0x302, sub: 0x0002, image: SnapshotImage::Regis(regis_whole_picture()) },
        FromDecoder::SnapshotRefused { page: 0x100, sub: SUBCODE_ANY, reason: SnapshotRefusal::NoSuchSubPage },
        FromDecoder::SnapshotRefused { page: 0x100, sub: 1, reason: SnapshotRefusal::Rejected },
        FromDecoder::SnapshotRefused { page: 0x100, sub: 1, reason: SnapshotRefusal::PictureFailed },
        FromDecoder::SnapshotRefused { page: 0x100, sub: 1, reason: SnapshotRefusal::TooLarge },
    ] {
        let mut bytes = Vec::new();
        write_to_core(&mut bytes, &message).unwrap();
        assert_eq!(read_from_decoder(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
}

/// REQ-6885: a snapshot drawn names one sub-page, never 3F7F; a page is a
/// display page; a ReGIS picture is whole; a frame is a page's shape; an
/// empty source piece and a refusal of no kind are refused.
#[test]
fn malformed_snapshot_messages_are_refused() {
    let frame = || SnapshotImage::Frame { palette: vec![[0, 0, 0]], screen: 0, indices: vec![0; PAGE_DOTS] };
    let refused = |message: FromDecoder| write_to_core(&mut Vec::new(), &message).is_err();
    assert!(refused(FromDecoder::SnapshotDrawn { page: 0x100, sub: SUBCODE_ANY, image: frame() }));
    assert!(refused(FromDecoder::SnapshotDrawn { page: 0x0FF, sub: 0, image: frame() }));
    assert!(refused(FromDecoder::SnapshotDrawn {
        page: 0x100,
        sub: 0,
        image: SnapshotImage::Frame { palette: vec![[0, 0, 0]], screen: 0, indices: vec![0; 9] }
    }));
    assert!(refused(FromDecoder::SnapshotDrawn {
        page: 0x100,
        sub: 0,
        image: SnapshotImage::Frame { palette: vec![[0, 0, 0]], screen: 1, indices: vec![0; PAGE_DOTS] }
    }));
    assert!(refused(FromDecoder::SnapshotDrawn {
        page: 0x100,
        sub: 0,
        image: SnapshotImage::Regis(regis_part(crate::regis::RegisArea { x: 0, y: 0, width: 2, height: 1 }))
    }));
    assert!(refused(FromDecoder::SnapshotSource(Vec::new())));
    assert!(refused(FromDecoder::SnapshotRefused { page: 0x100, sub: 0x3F80, reason: SnapshotRefusal::Rejected }));
    assert!(write_to_decoder(&mut Vec::new(), &ToDecoder::Snapshot { page: 0x100, sub: 0x4000 }).is_err());
    let raw = |kind: u8, payload: &[u8]| {
        let mut bytes = vec![kind];
        bytes.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
        bytes.extend_from_slice(payload);
        read_from_decoder(&mut bytes.as_slice())
    };
    assert!(raw(kinds::KIND_SNAPSHOT_SOURCE, &[]).is_err());
    assert!(raw(kinds::KIND_SNAPSHOT_REFUSED, &[1, 0, 0, 0, 9]).is_err());
    assert!(raw(kinds::KIND_SNAPSHOT_REFUSED, &[1, 0, 0, 0, 0, 0]).is_err(), "runs on");
    assert!(raw(kinds::KIND_SNAPSHOT_DRAWN, &[1, 0, 0, 0, 7]).is_err(), "an image of no kind");
}

/// Script-api.md section 3.7's `renderShare` (DEC-7888): a share past a
/// whole per cent is refused on writing and on reading, and one that runs
/// on is refused. Does not compile on the code before it, which had no
/// such message.
#[test]
fn a_render_share_past_a_whole_is_refused() {
    let past = crate::sound::MOST_PERCENT + 1;
    assert!(write_to_decoder(&mut Vec::new(), &ToDecoder::RenderShare(crate::sound::RenderShare { used_percent: past, fair_percent: 0 })).is_err());
    let raw = |payload: &[u8]| {
        let mut bytes = vec![kinds::KIND_RENDER_SHARE];
        bytes.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
        bytes.extend_from_slice(payload);
        read_from_core(&mut bytes.as_slice())
    };
    assert_eq!(raw(&[1, 2]).unwrap(), Some(ToDecoder::RenderShare(crate::sound::RenderShare { used_percent: 1, fair_percent: 2 })));
    assert!(raw(&[0, past]).is_err());
    assert!(raw(&[past, 0]).is_err());
    assert!(raw(&[1, 2, 3]).is_err(), "runs on");
}

/// REQ-8167 items 2 and 3: the request of a page's source and a part of
/// it round trip; a request for no display page is refused on both sides.
#[test]
fn source_messages_round_trip() {
    use crate::source::{SourceKind, SourceLine, SourcePart};
    let message = ToDecoder::Source { generation: 9, page: 0x1A0 };
    let mut bytes = Vec::new();
    write_to_decoder(&mut bytes, &message).unwrap();
    assert_eq!(read_from_core(&mut bytes.as_slice()).unwrap().unwrap(), message);
    assert!(write_to_decoder(&mut Vec::new(), &ToDecoder::Source { generation: 1, page: 0x0FF }).is_err());
    let part = FromDecoder::Source(SourcePart {
        generation: 9,
        last: true,
        lines: vec![
            SourceLine { kind: SourceKind::Heading, text: "Rows".into() },
            SourceLine { kind: SourceKind::Text, text: "01 [RED]Weather".into() },
            SourceLine { kind: SourceKind::Note, text: "The source is cut here".into() },
        ],
    });
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &part).unwrap();
    assert_eq!(read_from_decoder(&mut bytes.as_slice()).unwrap().unwrap(), part);
}
