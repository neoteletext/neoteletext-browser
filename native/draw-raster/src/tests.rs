//! The painter's tests: a frame that changed nothing is not drawn, a
//! frame drawn in part matches one drawn whole, and a broken page image
//! is refused.

use super::*;
use crate::text::small_capitals;
use interface_core::geometry::Rect;
use interface_core::theme::Colour;

use decoder::Engine;
use interface_core::browser::{Browser, Frame as WindowFrame, TabInfo};
use interface_core::canvas::{Canvas, PictureLanguage};
use interface_core::channel::{Channel, PageInfo, Status, page_index};
use interface_core::library::BarView;
use interface_core::settings::{ProxyView, SettingsView};

const WIDTH: u16 = 720;
const HEIGHT: u16 = 450;
const CHANNEL: u32 = 3;
/// Long after any transition, in milliseconds.
const SETTLED: u64 = 10_000;
const FRONT: PageKey = PageKey { channel: CHANNEL, page: 0x100 };
/// The smallest window the interface allows: `MINIMUM_WIDTH` and
/// `MINIMUM_HEIGHT` in `native/interface/src/window.rs`, which this crate
/// cannot reach, so the two are kept equal by hand.
const SMALLEST: (u16, u16) = (1000, 640);
/// Moments part of the way through the slide between pages (220
/// milliseconds) and the zoom from the wall (300), early and late on their
/// eased curves: a test that uses them asserts the wall is still moving.
const PART_WAY: [u64; 4] = [25, 50, 100, 150];

/// A sample page as the engine renders it.
struct Sample {
    page: u16,
    title: String,
    palette: Vec<[u8; 3]>,
    screen: u8,
    indices: Vec<u8>,
}

/// A channel of sample pages, decoded by the teletext engine.
fn pages() -> Vec<Sample> {
    let mut engine = Engine::new();
    let mut arrived = engine.feed(&decoder::sample::tti(&[0x100, 0x101, 0x102, 0x103], &["Headlines", "World", "Sport", "Weather"]));
    arrived.extend(engine.finish());
    arrived
        .into_iter()
        .map(|(page, title)| {
            let rendered = engine.render(page).unwrap();
            Sample { page, title, palette: rendered.palette.clone(), screen: rendered.screen, indices: rendered.indices.clone() }
        })
        .collect()
}

fn browser(painter: &mut Painter, pages: &[Sample]) -> Browser {
    let mut channel = Channel::empty();
    channel.channel = CHANNEL;
    for sample in pages {
        channel.pages[page_index(sample.page).unwrap()] = Some(PageInfo { title: sample.title.clone(), status: Status::Loaded, subpages: 0 });
        painter.set_page(PageKey { channel: CHANNEL, page: sample.page }, &sample.palette, sample.screen, &sample.indices).unwrap();
    }
    let mut browser = Browser::new(WindowFrame { left_inset: 0.0, window_buttons: true });
    browser.set_tabs(
        vec![TabInfo {
            title: "sample".into(),
            colour: 0,
            channel: CHANNEL,
            muted: false,
            private: false,
            costly: false,
            address: "https://example.invalid/".into(),
            page: None,
            subpage: None,
            page_title: String::new(),
        }],
        0,
    );
    browser.set_channel(channel);
    // These tests draw the wall of pages and the overview; a new window
    // shows the page alone (decision 126) and no overview.
    browser.wall_mut().toggle_single(0);
    browser.toggle_overview_shown();
    browser
}

/// The window as `browser` draws it at `now`, by `painter`.
fn frame(painter: &mut Painter, browser: &mut Browser, now: u64) -> (Vec<DeviceBox>, Vec<u32>) {
    scaled_frame(painter, browser, (WIDTH, HEIGHT), 1, now)
}

/// The window `size` points across and down, drawn at a scale of one.
fn sized_frame(painter: &mut Painter, browser: &mut Browser, size: (u16, u16), now: u64) -> (Vec<DeviceBox>, Vec<u32>) {
    scaled_frame(painter, browser, size, 1, now)
}

/// The window `size` points across and down, drawn at `scale` device
/// pixels to the point.
fn scaled_frame(painter: &mut Painter, browser: &mut Browser, size: (u16, u16), scale: u16, now: u64) -> (Vec<DeviceBox>, Vec<u32>) {
    let device = (size.0.saturating_mul(scale), size.1.saturating_mul(scale));
    painter.begin(device.0, device.1, f64::from(scale));
    browser.draw(painter, f64::from(size.0), f64::from(size.1), now);
    let damage = painter.render();
    let mut words = vec![0; usize::from(device.0).saturating_mul(usize::from(device.1))];
    painter.copy_to(&mut words, &damage, 0);
    (damage.boxes().to_vec(), words)
}

fn covered(boxes: &[DeviceBox]) -> u32 {
    boxes.iter().map(|area| area.area()).sum()
}

/// The same window drawn whole, every pixel, by another painter.
fn fresh(pages: &[Sample], now: u64, change: impl Fn(&mut Painter, &mut Browser)) -> Vec<u32> {
    fresh_scaled(pages, (WIDTH, HEIGHT), 1, now, change)
}

/// As [`fresh`], `size` points at `scale`.
fn fresh_scaled(pages: &[Sample], size: (u16, u16), scale: u16, now: u64, change: impl Fn(&mut Painter, &mut Browser)) -> Vec<u32> {
    let mut painter = Painter::new(Family::Roboto);
    let mut browser = browser(&mut painter, pages);
    // The first frame reports which pages are on screen.
    scaled_frame(&mut painter, &mut browser, size, scale, SETTLED);
    change(&mut painter, &mut browser);
    painter.redraw_whole();
    scaled_frame(&mut painter, &mut browser, size, scale, now).1
}

fn differing(left: &[u32], right: &[u32]) -> usize {
    left.iter().zip(right).filter(|(a, b)| a != b).count()
}

#[test]
fn a_frame_that_changed_nothing_is_not_drawn() {
    let pages = pages();
    let mut painter = Painter::new(Family::Roboto);
    let mut browser = browser(&mut painter, &pages);
    assert_eq!(frame(&mut painter, &mut browser, SETTLED).0, [DeviceBox::whole(WIDTH, HEIGHT)], "the first frame is whole");
    frame(&mut painter, &mut browser, SETTLED);
    assert_eq!(frame(&mut painter, &mut browser, SETTLED).0, []);
    painter.redraw_whole();
    assert_eq!(frame(&mut painter, &mut browser, SETTLED).0, [DeviceBox::whole(WIDTH, HEIGHT)], "asked to, every pixel");
}

#[test]
fn a_page_whose_dots_changed_redraws_only_them_and_matches_a_whole_frame() {
    let pages = pages();
    let mut painter = Painter::new(Family::Roboto);
    let mut browser = browser(&mut painter, &pages);
    frame(&mut painter, &mut browser, SETTLED);
    frame(&mut painter, &mut browser, SETTLED);
    // As a clock's seconds tick in the header: a few dots of one row.
    let change = |painter: &mut Painter, _: &mut Browser| {
        let front = &pages[0];
        let mut ticked = front.indices.clone();
        let row = usize::from(PAGE_WIDTH) * 5;
        for dot in &mut ticked[row + 400..row + 412] {
            *dot = if *dot == 7 { 0 } else { 7 };
        }
        painter.set_page(FRONT, &front.palette, front.screen, &ticked).unwrap();
    };
    change(&mut painter, &mut browser);
    let (damage, words) = frame(&mut painter, &mut browser, SETTLED);
    assert!(!damage.is_empty() && covered(&damage) < 200, "only the dots that changed: {damage:?}");
    assert_eq!(differing(&words, &fresh(&pages, SETTLED, change)), 0);
}

#[test]
fn a_hover_redraws_only_where_it_shows_and_matches_a_whole_frame() {
    let pages = pages();
    let mut painter = Painter::new(Family::Roboto);
    let mut browser = browser(&mut painter, &pages);
    frame(&mut painter, &mut browser, SETTLED);
    let shown: Vec<_> = browser.wall().shown().collect();
    assert!(!shown.is_empty(), "pages on the wall");
    let (_, rect) = shown[shown.len() - 1];
    let (x, y) = (f64::midpoint(rect.x0, rect.x1), f64::midpoint(rect.y0, rect.y1));
    browser.pointer_moved(x, y, SETTLED);
    // The hover fades in; long after, it shows.
    let (damage, words) = frame(&mut painter, &mut browser, SETTLED * 2);
    assert!(!damage.is_empty() && covered(&damage) < u32::from(WIDTH) * u32::from(HEIGHT) / 2, "a part of the window: {damage:?}");
    let expected = fresh(&pages, SETTLED * 2, |_, browser| {
        browser.pointer_moved(x, y, SETTLED);
    });
    assert_eq!(differing(&words, &expected), 0);
}

/// REQ-740 in pixels: a later version of the open page with a screen colour
/// of its own colours its border and all the window below the strip, every
/// pixel of the strip stays as it was, and the wall keeps the browser's own.
/// With REQ-785 (requirement 14.5), the spoofing review of 3 November
/// 2026: the colour starts on exactly the row the strip ends on
/// (`Browser::strip_end`, the toolbar's foot or the bookmarks bar's), at
/// the drawing's scale, so it neither reaches into the strip nor leaves a
/// band of the browser's own between them; in a window of the tests' size
/// and in the smallest the interface allows, with the bar hidden and shown,
/// at one and two device pixels to the point.
#[test]
fn a_pages_colour_reaches_every_pixel_below_the_strip_and_no_further() {
    let check = |size: (u16, u16), scale: u16, bar: bool| {
        const SCREEN: [u8; 3] = [0x77, 0x00, 0x77];
        const SCREEN_WORD: u32 = 0x0077_0077;
        /// `WINDOW`, the window behind the wall.
        const WINDOW_WORD: u32 = 0x0012_1214;
        let case = format!("{size:?} at {scale}, bar {bar}");
        let across = usize::from(size.0 * scale);
        let down = usize::from(size.1 * scale);
        // In the window's left margin, halfway down.
        let margin = (2, down / 2);
        let pages = pages();
        let recolour = |painter: &mut Painter, browser: &mut Browser| {
            browser.set_bar(BarView { shown: bar, ..BarView::default() });
            let front = &pages[0];
            let palette: Vec<[u8; 3]> = front.palette.iter().copied().chain([SCREEN]).collect();
            painter.set_page(FRONT, &palette, u8::try_from(front.palette.len()).unwrap(), &front.indices).unwrap();
        };
        let mut painter = Painter::new(Family::Roboto);
        let mut browser = browser(&mut painter, &pages);
        browser.set_bar(BarView { shown: bar, ..BarView::default() });
        browser.wall_mut().toggle_single(SETTLED);
        scaled_frame(&mut painter, &mut browser, size, scale, SETTLED);
        let black = scaled_frame(&mut painter, &mut browser, size, scale, SETTLED).1;
        recolour(&mut painter, &mut browser);
        let coloured = scaled_frame(&mut painter, &mut browser, size, scale, SETTLED).1;
        assert_eq!(coloured[margin.1 * across + margin.0], SCREEN_WORD, "{case}: the margin");
        let strip_end = (0..down).find(|&row| coloured[row * across + margin.0] == SCREEN_WORD).unwrap();
        #[allow(clippy::cast_precision_loss, reason = "a row of the window")]
        let found = strip_end as f64;
        assert_eq!(found, browser.strip_end(SETTLED) * f64::from(scale), "{case}: the colour starts where the strip ends");
        assert_eq!(differing(&coloured[..strip_end * across], &black[..strip_end * across]), 0, "{case}: the strip's pixels");
        let (_, image) = browser.wall().shown().next().unwrap();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "inside the window")]
        let (left, middle) = ((image.x0 * f64::from(scale)) as usize - 1, (f64::midpoint(image.y0, image.y1) * f64::from(scale)) as usize);
        assert_eq!(coloured[middle * across + left], SCREEN_WORD, "{case}: the page's border");
        let expected = fresh_scaled(&pages, size, scale, SETTLED, |painter, browser| {
            browser.wall_mut().toggle_single(SETTLED);
            recolour(painter, browser);
        });
        // Text's edges blended over a colour round either way by a level,
        // depending on where the drawn part starts.
        let channels = |word: u32| word.to_be_bytes().map(i16::from);
        let apart = |a: u32, b: u32| channels(a).into_iter().zip(channels(b)).any(|(a, b)| (a - b).abs() > 1);
        assert_eq!(coloured.iter().zip(&expected).filter(|&(&a, &b)| apart(a, b)).count(), 0, "{case}: drawn in part, as a frame drawn whole");
        browser.wall_mut().toggle_single(SETTLED);
        let wall = scaled_frame(&mut painter, &mut browser, size, scale, SETTLED * 2).1;
        assert_eq!(wall[margin.1 * across + margin.0], WINDOW_WORD, "{case}: the wall's margin");
    };
    for (size, scale) in [((WIDTH, HEIGHT), 1), (SMALLEST, 1), (SMALLEST, 2)] {
        for bar in [false, true] {
            check(size, scale, bar);
        }
    }
}

/// REQ-785 (requirement 14.5), the spoofing review of 3 November 2026:
/// what moves in the page area stays inside it. Part of the way through
/// the zoom from the wall, the slide between zoomed pages and the slide
/// between pages alone, at the smallest window with the bookmarks bar
/// hidden and shown, every pixel above the page area's clip (the trusted
/// strip, the margin under it and the wall's size controls) is as it is
/// once the move has ended. The strip is drawn after the page area and
/// covers its own rows whatever reaches them; the clip alone keeps a
/// sliding neighbour out of the margin between the strip and the page
/// area, where it would stand against the strip's edge. The interface
/// core's test canvas records no clip, so only a canvas that clips can
/// show this. With the wall's and the lone page's clips taken out, the
/// slides fail here, a neighbour reaching the row the strip ends on; the
/// zoom runs between two places inside the area and needs no clip.
#[test]
fn what_moves_in_the_page_area_never_leaves_its_clip() {
    #[derive(Clone, Copy, Debug)]
    enum Move {
        Zoom,
        WallSlide,
        AloneSlide,
    }
    let pages = pages();
    let across = usize::from(SMALLEST.0);
    for bar in [false, true] {
        for case in [Move::Zoom, Move::WallSlide, Move::AloneSlide] {
            let mut painter = Painter::new(Family::Roboto);
            let mut browser = browser(&mut painter, &pages);
            browser.set_bar(BarView { shown: bar, ..BarView::default() });
            if matches!(case, Move::AloneSlide) {
                browser.wall_mut().toggle_single(SETTLED);
            }
            sized_frame(&mut painter, &mut browser, SMALLEST, SETTLED);
            let mut start = SETTLED;
            match case {
                Move::Zoom => browser.wall_mut().zoom(FRONT, start),
                Move::WallSlide => {
                    browser.wall_mut().zoom(FRONT, start);
                    start += SETTLED;
                    sized_frame(&mut painter, &mut browser, SMALLEST, start);
                    assert!(browser.wall_mut().step_zoom(1, start).is_some(), "{case:?}: a next page");
                }
                Move::AloneSlide => assert!(browser.wall_mut().step_zoom(1, start).is_some(), "{case:?}: a next page"),
            }
            let mut moving = Vec::new();
            for after in PART_WAY {
                painter.redraw_whole();
                moving.push((after, sized_frame(&mut painter, &mut browser, SMALLEST, start + after).1));
                assert!(browser.wall().animating(start + after), "{case:?}: still moving {after} milliseconds in");
            }
            let clip = browser.wall().area();
            painter.redraw_whole();
            let rest = sized_frame(&mut painter, &mut browser, SMALLEST, start + SETTLED).1;
            assert_eq!(browser.wall().area(), clip, "{case:?}: the same page area at rest");
            let strip_end = browser.strip_end(start + SETTLED);
            assert!(clip.y0 > strip_end, "{case:?}, bar {bar}: the page area {clip:?} starts below the strip's end {strip_end}");
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "inside the window, at a scale of one")]
            let above = clip.y0.floor() as usize * across;
            for (after, moving) in moving {
                let changed = differing(&moving[..above], &rest[..above]);
                let first = moving[..above].iter().zip(&rest[..above]).position(|(a, b)| a != b).map(|index| (index % across, index / across));
                assert_eq!(changed, 0, "{case:?}, bar {bar}, {after} ms in: pixels above the area's top {} moved, first {first:?}", clip.y0);
            }
        }
    }
}

/// REQ-737 item 2 with REQ-740, in pixels: a page of one colour on a screen
/// of another, alone in the window. With the correction on it is 16/13 as
/// wide at the same height, and its screen stands either side of it.
#[test]
fn the_aspect_correction_stretches_the_drawn_page_and_keeps_its_screen() {
    const WINDOW: (u16, u16) = (1440, 900);
    const SCREEN_WORD: u32 = 0x0000_00FF;
    const PAGE_WORD: u32 = 0x00FF_0000;
    let across = usize::from(WINDOW.0);
    // How wide and high the page's own colour is, in pixels, and the words
    // either side of it along its middle row.
    let drawn = |aspect: bool| {
        let mut painter = Painter::new(Family::Roboto);
        let mut browser = browser(&mut painter, &pages());
        browser.wall_mut().toggle_single(0);
        browser.toggle_overview_shown();
        painter.set_page(FRONT, &[[0, 0, 0xFF], [0xFF, 0, 0]], 0, &vec![1; PAGE_DOTS]).unwrap();
        browser.set_settings(SettingsView {
            home: String::new(),
            sound: true,
            volume: 0,
            proxy: ProxyView::None,
            restore_session: true,
            channels_may_know: true,
            aspect,
            wheel_inverted: false,
            regis_contain: true,
            paint_gradually: true,
            share_connections: true,
            tab_pictures: true,
            regis_font: String::new(),
            naplps_font: String::new(),
            refusal: None,
            loopback_exemption: None,
            proxy_address: None,
        });
        for _ in 0..2 {
            painter.begin(WINDOW.0, WINDOW.1, 1.0);
            browser.draw(&mut painter, f64::from(WINDOW.0), f64::from(WINDOW.1), SETTLED);
            painter.render();
        }
        let mut words = vec![0; across * usize::from(WINDOW.1)];
        painter.redraw_whole();
        painter.begin(WINDOW.0, WINDOW.1, 1.0);
        browser.draw(&mut painter, f64::from(WINDOW.0), f64::from(WINDOW.1), SETTLED);
        let damage = painter.render();
        painter.copy_to(&mut words, &damage, 0);
        let page: Vec<usize> = words.iter().enumerate().filter(|&(_, &word)| word == PAGE_WORD).map(|(index, _)| index).collect();
        let (top, bottom) = (page[0] / across, page[page.len() - 1] / across);
        let row = &words[usize::midpoint(top, bottom) * across..][..across];
        let left = row.iter().position(|&word| word == PAGE_WORD).unwrap();
        let right = row.iter().rposition(|&word| word == PAGE_WORD).unwrap();
        // A pixel out from the page's edge, which blends the two colours.
        (right - left + 1, bottom - top + 1, row[left - 2], row[right + 2])
    };
    let (off, on) = (drawn(false), drawn(true));
    assert_eq!((off.2, off.3), (SCREEN_WORD, SCREEN_WORD), "the screen around the page: {off:?}");
    assert_eq!((on.2, on.3), (SCREEN_WORD, SCREEN_WORD), "the screen around the corrected page: {on:?}");
    assert_eq!(on.1, off.1, "the same height: {off:?} {on:?}");
    assert!(on.0.abs_diff(off.0 * 16 / 13) <= 1, "16/13 as wide: {off:?} {on:?}");
}

/// TODO-6563 idea 18: drawn straight into a buffer that holds the last
/// frame, into one of two buffers presented in turn (an age of two, as
/// Wayland's are), or into a new buffer, every buffer presented holds what
/// a painter drawing every frame whole draws; so does one presented after
/// frames drawn into another, which the painter's own copy was behind.
#[test]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "a test's small frame numbers and sizes"
)]
fn a_frame_drawn_into_the_buffer_is_the_frame_drawn_whole() {
    const SIZE: (u16, u16) = (8, 6);
    const FRAMES: usize = 12;
    let words = usize::from(SIZE.0) * usize::from(SIZE.1);
    // A frame: the window grey, and a box that moves and changes colour.
    let scene = |painter: &mut Painter, frame: usize| {
        painter.begin(SIZE.0, SIZE.1, 1.0);
        painter.fill(Rect { x0: 0.0, y0: 0.0, x1: 8.0, y1: 6.0 }, 0.0, Colour { red: 9, green: 9, blue: 9 });
        let at = (frame % 6) as f64;
        let ink = (frame * 20) as u8;
        painter.fill(Rect { x0: at, y0: at.min(4.0), x1: at + 2.0, y1: at.min(4.0) + 2.0 }, 0.0, Colour { red: ink, green: 1, blue: 2 });
    };
    // The buffers a presenter cycles through, each with the frame it last
    // held; which is presented each frame.
    for (name, buffers, order) in [
        ("one buffer", 1, (0..FRAMES).map(|_| 0).collect::<Vec<usize>>()),
        ("two in turn", 2, (0..FRAMES).map(|frame| frame % 2).collect()),
        ("one, then another, then the first", 2, (0..FRAMES).map(|frame| usize::from((5..8).contains(&frame))).collect()),
    ] {
        let (mut painter, mut whole) = (Painter::new(Family::Roboto), Painter::new(Family::Roboto));
        let mut held: Vec<(Vec<u32>, Option<usize>)> = (0..buffers).map(|_| (vec![0; words], None)).collect();
        let mut expected = vec![0; words];
        for (frame, &buffer) in order.iter().enumerate() {
            scene(&mut painter, frame);
            let damage = painter.prepare();
            scene(&mut whole, frame);
            whole.redraw_whole();
            whole.finish(&mut expected);
            let (target, last) = &mut held[buffer];
            let age = last.map_or(0, |last| u8::try_from(frame - last).unwrap_or(0));
            painter.draw_into(target, &damage, age);
            *last = Some(frame);
            assert_eq!(*target, expected, "{name}: frame {frame}, age {age}");
        }
    }
}

#[test]
fn a_surface_that_holds_the_last_frame_takes_only_the_damage() {
    let mut painter = Painter::new(Family::Roboto);
    painter.begin(4, 3, 1.0);
    painter.fill(Rect { x0: 0.0, y0: 0.0, x1: 4.0, y1: 3.0 }, 0.0, Colour { red: 1, green: 2, blue: 3 });
    let whole = painter.render();
    let mut words = vec![0; 12];
    painter.copy_to(&mut words, &whole, 1);
    assert!(words.iter().all(|&word| word == 0x0001_0203));
    let mut held = vec![9; 12];
    let mut damage = Damage::default();
    damage.add(DeviceBox { x0: 1, y0: 1, x1: 3, y1: 2 });
    painter.copy_to(&mut held, &damage, 1);
    assert_eq!(held, [9, 9, 9, 9, 9, 0x0001_0203, 0x0001_0203, 9, 9, 9, 9, 9]);
    painter.copy_to(&mut held, &damage, 0);
    assert_eq!(held, words, "a fresh surface takes every pixel");
}

/// A layout of no text still measures a character, the font's own empty
/// line, which put the caret and a selection from the address's start a
/// letter along and left the first letter unselectable.
#[test]
fn no_text_has_no_width() {
    let mut painter = Painter::new(Family::Roboto);
    let style = interface_core::theme::ADDRESS;
    assert_eq!(painter.text_width("", style), 0.0);
    assert!(painter.text_width("h", style) > 0.0);
}

#[test]
fn small_capitals_mark_what_was_lower_case() {
    let (text, small) = small_capitals("Page size ß");
    assert_eq!(text, "PAGE SIZE SS");
    assert_eq!(small, [1..4, 5..9, 10..12]);
}

#[test]
fn a_page_with_an_index_outside_its_palette_is_refused() {
    let mut painter = Painter::new(Family::Roboto);
    let key = PageKey { channel: 1, page: 0x100 };
    let mut indices = vec![0; PAGE_DOTS];
    assert_eq!(painter.set_page(key, &[[0, 0, 0]], 0, &indices[1..]), Err(PageError::Size));
    assert_eq!(painter.set_page(key, &[[0, 0, 0]], 1, &indices), Err(PageError::Index), "the screen colour");
    indices[7] = 1;
    assert_eq!(painter.set_page(key, &[[0, 0, 0]], 0, &indices), Err(PageError::Index));
    indices[7] = 0;
    assert_eq!(painter.set_page(key, &[[9, 8, 7]], 0, &indices), Ok(()));
    assert_eq!(painter.screen(key), Some(Colour { red: 9, green: 8, blue: 7 }));
}

/// TODO-6563 item 3: a page's new frame given with the area it changed is
/// coloured again only there, in place, and draws and marks as changed
/// what the same frame given whole does; an area outside the page, or an
/// index outside the palette, is refused.
#[test]
#[allow(clippy::arithmetic_side_effects, clippy::indexing_slicing, reason = "a test's own sizes and places")]
fn a_page_area_is_the_page_set_whole() {
    const WINDOW: (u16, u16) = (600, 500);
    let key = PageKey { channel: 1, page: 0x100 };
    let palette = [[0, 0, 0], [255, 255, 255], [255, 0, 0]];
    let before = vec![1; PAGE_DOTS];
    let width = usize::from(PAGE_WIDTH);
    // The cell at column 3, row 2, part of it red, and the area given
    // larger than what changed, as a decoder's damage may be.
    let mut after = before.clone();
    for y in 42..58 {
        for x in 38..46 {
            after[y * width + x] = 2;
        }
    }
    let area = DeviceBox { x0: 36, y0: 40, x1: 48, y1: 60 };
    let drawn = |painter: &mut Painter| {
        painter.begin(WINDOW.0, WINDOW.1, 1.0);
        assert!(painter.page(key, Rect { x0: 0.0, y0: 0.0, x1: f64::from(WINDOW.0), y1: f64::from(WINDOW.1) }));
        let mut words = vec![0; usize::from(WINDOW.0) * usize::from(WINDOW.1)];
        painter.finish(&mut words);
        words
    };
    let (mut whole, mut part) = (Painter::new(Family::Roboto), Painter::new(Family::Roboto));
    for painter in [&mut whole, &mut part] {
        painter.set_page(key, &palette, 0, &before).unwrap();
        drawn(painter);
    }
    whole.set_page(key, &palette, 0, &after).unwrap();
    part.set_page_area(key, &palette, 0, &after, area).unwrap();
    assert_eq!(part.changed.get(&key), whole.changed.get(&key), "the dots that changed, and no more");
    assert_eq!(part.changed.get(&key).map(Damage::boxes), Some([DeviceBox { x0: 38, y0: 42, x1: 46, y1: 58 }].as_slice()));
    assert!(drawn(&mut part) == drawn(&mut whole), "drawn alike");
    let outside = DeviceBox { x0: PAGE_WIDTH - 4, y0: 0, x1: PAGE_WIDTH + 8, y1: 20 };
    assert_eq!(part.set_page_area(key, &palette, 0, &after, outside), Err(PageError::Size));
    let mut broken = after.clone();
    broken[41 * width + 40] = 3;
    assert_eq!(part.set_page_area(key, &palette, 0, &broken, area), Err(PageError::Index));
}

/// A ReGIS picture's bytes: every pixel colour 0 but `lit`, pixels of
/// colour 7 from `lit.0` for `lit.2` pixels on row `lit.1`.
#[allow(clippy::arithmetic_side_effects, reason = "a test's own sizes and places, far inside usize")]
fn regis_packed(lit: Option<(usize, usize, usize)>) -> Vec<u8> {
    let (across, down) = (usize::from(interface_core::canvas::PICTURE_WIDTH), usize::from(interface_core::canvas::PICTURE_HEIGHT));
    let mut pixels = vec![0_u8; across * down];
    if let Some((x, y, count)) = lit {
        pixels[y * across + x..][..count].fill(7);
    }
    pixels.as_chunks::<2>().0.iter().map(|[left, right]| (left << 4) | right).collect()
}

/// Sixteen colours: black, and white as colour 7.
fn regis_palette() -> [[u8; 3]; interface_core::canvas::REGIS_COLOURS] {
    let mut palette = [[0_u8; 3]; interface_core::canvas::REGIS_COLOURS];
    palette[7] = [255, 255, 255];
    palette
}

/// REQ-6399 item 3: a ReGIS picture in which a few pixels changed is
/// drawn again only there, and the window is what a whole frame of the
/// new picture gives; a picture that changed nowhere draws nothing.
#[test]
fn a_regis_picture_whose_pixels_changed_redraws_only_them_and_matches_a_whole_frame() {
    let pages = pages();
    let mut painter = Painter::new(Family::Roboto);
    let mut browser = browser(&mut painter, &pages);
    painter.set_regis(FRONT, &regis_palette(), RegisPart::whole(1, PictureLanguage::Regis), &regis_packed(None)).unwrap();
    frame(&mut painter, &mut browser, SETTLED);
    frame(&mut painter, &mut browser, SETTLED);
    let whole = covered(&[DeviceBox::whole(WIDTH, HEIGHT)]);
    // A few pixels near the picture's top, which this small window shows.
    let change = |painter: &mut Painter, _: &mut Browser| {
        painter.set_regis(FRONT, &regis_palette(), RegisPart::whole(2, PictureLanguage::Regis), &regis_packed(Some((300, 5, 12)))).unwrap();
    };
    change(&mut painter, &mut browser);
    let (damage, words) = frame(&mut painter, &mut browser, SETTLED);
    assert!(!damage.is_empty() && covered(&damage) < whole / 100, "only the pixels that changed: {damage:?}");
    assert_eq!(differing(&words, &fresh(&pages, SETTLED, change)), 0);
    change(&mut painter, &mut browser);
    assert_eq!(frame(&mut painter, &mut browser, SETTLED).0, [], "the same picture again changes nothing");
}

/// ANIM-5: a part that changes only the colours, as a NAPLPS BLINK does,
/// carries no pixels; the picture is coloured again from the pixels held,
/// only what changed colour is drawn again, and the window is what a whole
/// picture in the new colours gives.
#[test]
fn a_part_of_new_colours_alone_recolours_the_picture() {
    let pages = pages();
    let mut painter = Painter::new(Family::Roboto);
    let mut browser = browser(&mut painter, &pages);
    painter.set_regis(FRONT, &regis_palette(), RegisPart::whole(1, PictureLanguage::Regis), &regis_packed(Some((300, 5, 12)))).unwrap();
    frame(&mut painter, &mut browser, SETTLED);
    frame(&mut painter, &mut browser, SETTLED);
    let mut blinked = regis_palette();
    blinked[7] = [255, 0, 0];
    let part = RegisPart { language: PictureLanguage::Regis, number: 2, base: 1, x: 0, y: 0, width: 0, height: 0 };
    painter.set_regis(FRONT, &blinked, part, &[]).unwrap();
    let (damage, words) = frame(&mut painter, &mut browser, SETTLED);
    let whole = covered(&[DeviceBox::whole(WIDTH, HEIGHT)]);
    assert!(!damage.is_empty() && covered(&damage) < whole / 100, "only the pixels whose colour changed: {damage:?}");
    let whole_picture = |painter: &mut Painter, _: &mut Browser| {
        painter.set_regis(FRONT, &blinked, RegisPart::whole(2, PictureLanguage::Regis), &regis_packed(Some((300, 5, 12)))).unwrap();
    };
    assert_eq!(differing(&words, &fresh(&pages, SETTLED, whole_picture)), 0, "the same as the whole picture in its new colours");
}

/// One frame of a ReGIS picture alone in a window, drawn across `area`.
#[allow(clippy::arithmetic_side_effects, reason = "a test's own sizes and places, far inside usize")]
fn regis_alone(size: (u16, u16), area: Rect, lit: (usize, usize, usize)) -> Vec<u32> {
    let mut painter = Painter::new(Family::Roboto);
    // A picture is drawn in the place of its page, which is held too.
    let pages = pages();
    painter.set_page(FRONT, &pages[0].palette, pages[0].screen, &pages[0].indices).unwrap();
    painter.set_regis(FRONT, &regis_palette(), RegisPart::whole(1, PictureLanguage::Regis), &regis_packed(Some(lit))).unwrap();
    painter.begin(size.0, size.1, 1.0);
    painter.page(FRONT, area);
    let damage = painter.render();
    let mut words = vec![0; usize::from(size.0) * usize::from(size.1)];
    painter.copy_to(&mut words, &damage, 0);
    words
}

/// REQ-6401 item 1: at exactly twice its size every pixel of a ReGIS
/// picture is a block of two by two display pixels of its own colour,
/// with no colour between it and its neighbours; at a size between, the
/// picture is sampled smoothly, so a lone pixel's colour is spread.
#[allow(clippy::arithmetic_side_effects, reason = "a test's own sizes and places, far inside usize")]
#[test]
fn a_regis_picture_at_a_whole_multiple_is_drawn_without_smoothing() {
    const WHITE_WORD: u32 = 0x00FF_FFFF;
    let (width, height) = (f64::from(interface_core::canvas::PICTURE_WIDTH), f64::from(interface_core::canvas::PICTURE_HEIGHT));
    // Room for the picture at twice its size and a margin.
    let size = (interface_core::canvas::PICTURE_WIDTH * 2 + 100, interface_core::canvas::PICTURE_HEIGHT * 2 + 100);
    let across = usize::from(size.0);
    // One white pixel at (100, 50), the picture at twice its size from (10,
    // 10): the area holds row 0 above it too (renderer parity PAR-31), a
    // teletext row's height at the picture's width.
    let header = 2.0 * width * interface_core::canvas::ROW_HEIGHT_PER_WIDTH;
    let words = regis_alone(size, Rect::new(10.0, 10.0 - header, 10.0 + 2.0 * width, 10.0 + 2.0 * height), (100, 50, 1));
    let at = |x: usize, y: usize| words[y * across + x] & WHITE_WORD;
    for (x, y) in [(210, 110), (211, 110), (210, 111), (211, 111)] {
        assert_eq!(at(x, y), WHITE_WORD, "the pixel's block at {x}, {y}");
    }
    for (x, y) in [(209, 110), (212, 110), (210, 109), (210, 112), (209, 109), (212, 112)] {
        assert_eq!(at(x, y), 0, "beside the block at {x}, {y}: the neighbour's colour alone");
    }
    // At one and a half times its size the pixel's colour is spread.
    let words = regis_alone(size, Rect::new(10.0, 10.0, 10.0 + 1.5 * width, 10.0 + 1.5 * height), (100, 50, 1));
    let greys = words.iter().filter(|&&word| !matches!(word & WHITE_WORD, 0 | WHITE_WORD)).count();
    assert!(greys > 0, "sampled smoothly between whole multiples");
}

/// DEC-7715, DEC-7716 item 11: a NAPLPS picture is the 960 by 540 raster,
/// laid as a ReGIS picture is: drawn in a page's place of 960 by 560 it
/// lies under the teletext page's row 0, 20 lines, dot for dot, line 539
/// and the last column included; pixels that are not the picture's are
/// refused.
#[allow(clippy::arithmetic_side_effects, reason = "a test's own sizes and places, far inside usize")]
#[test]
fn a_naplps_picture_is_laid_under_row_0_dot_for_dot() {
    const WHITE_WORD: u32 = 0x00FF_FFFF;
    let (width, height) = (usize::from(interface_core::canvas::PICTURE_WIDTH), usize::from(interface_core::canvas::PICTURE_HEIGHT));
    let mut pixels = vec![0_u8; width * height];
    // Colour 7 at dot (0, 0), at dot (13, 250), along line 539 and down
    // the last column.
    pixels[0] = 7;
    pixels[250 * width + 13] = 7;
    pixels[539 * width..].fill(7);
    for line in 0..height {
        pixels[line * width + width - 1] = 7;
    }
    let packed: Vec<u8> = pixels.as_chunks::<2>().0.iter().map(|[left, right]| (left << 4) | right).collect();
    let mut painter = Painter::new(Family::Roboto);
    let pages = pages();
    painter.set_page(FRONT, &pages[0].palette, pages[0].screen, &pages[0].indices).unwrap();
    assert!(painter.set_regis(FRONT, &regis_palette(), RegisPart::whole(1, PictureLanguage::Naplps), &packed[1..]).is_err(), "a byte short");
    painter.set_regis(FRONT, &regis_palette(), RegisPart::whole(1, PictureLanguage::Naplps), &packed).unwrap();
    let size = (1_000_u16, 600_u16);
    painter.begin(size.0, size.1, 1.0);
    // Row 0 is 20 lines at the picture's width: the picture starts 20
    // lines below the page's place.
    let (left, top) = (20_usize, 20_usize + 20);
    painter.page(FRONT, Rect::new(20.0, 20.0, 20.0 + 960.0, 20.0 + 560.0));
    let damage = painter.render();
    let mut words = vec![0; usize::from(size.0) * usize::from(size.1)];
    painter.copy_to(&mut words, &damage, 0);
    let across = usize::from(size.0);
    let at = |x: usize, y: usize| words[(top + y) * across + left + x] & WHITE_WORD;
    for (x, y) in [(0, 0), (13, 250), (0, 539), (959, 539), (959, 0), (500, 539)] {
        assert_eq!(at(x, y), WHITE_WORD, "dot {x}, {y}");
    }
    for (x, y) in [(1, 0), (0, 1), (12, 250), (14, 250), (13, 249), (958, 538), (500, 538)] {
        assert_eq!(at(x, y), 0, "dot {x}, {y} is colour 0, the picture's own");
    }
}

/// DEC-7716 item 12: a whole picture sent as it is drawn arrives as its
/// first band and a part of lines 400 to 539; nothing of it is shown until
/// the last band is laid, and then it is the whole picture. A band that
/// names another base than the one arriving is not laid.
#[test]
fn a_picture_arriving_in_bands_is_shown_once_its_last_band_is_laid() {
    let packed = regis_packed(Some((300, 450, 12)));
    let row = usize::from(interface_core::canvas::PICTURE_WIDTH) / 2;
    let (top, bottom) = packed.split_at(400 * row);
    let first = RegisPart { language: PictureLanguage::Regis, number: 1, base: 0, x: 0, y: 0, width: 960, height: 400 };
    let last = RegisPart { number: 2, base: 1, y: 400, height: 140, ..first };
    let mut painter = Painter::new(Family::Roboto);
    painter.set_regis(FRONT, &regis_palette(), first, top).unwrap();
    assert!(!painter.regis.contains_key(&FRONT), "the first band alone is not shown");
    painter.set_regis(FRONT, &regis_palette(), RegisPart { base: 7, ..last }, bottom).unwrap();
    assert!(!painter.regis.contains_key(&FRONT), "a band of another picture is not laid");
    painter.set_regis(FRONT, &regis_palette(), last, bottom).unwrap();
    let mut whole = Painter::new(Family::Roboto);
    whole.set_regis(FRONT, &regis_palette(), RegisPart::whole(2, PictureLanguage::Regis), &packed).unwrap();
    let (shown, expected) = (&painter.regis[&FRONT], &whole.regis[&FRONT]);
    assert_eq!((shown.sequence, &shown.indices), (expected.sequence, &expected.indices), "the bands laid are the whole picture");
    assert!(!painter.regis_arriving.contains_key(&FRONT));
    let part = RegisPart { number: 3, base: 2, x: 300, y: 450, width: 12, height: 1, ..first };
    painter.set_regis(FRONT, &regis_palette(), part, &[0; 6]).unwrap();
    assert_eq!(painter.regis[&FRONT].sequence, 3, "a part is laid over the shown picture");
}

/// REQ-6401 item 2: a teletext page at exactly twice its size has every
/// dot as a block of two by two display pixels: only the page's own
/// colours appear in it, none between.
#[allow(clippy::arithmetic_side_effects, reason = "a test's own sizes and places, far inside usize")]
#[test]
fn a_teletext_page_at_twice_its_size_is_whole_blocks() {
    let pages = pages();
    let front = &pages[0];
    let mut painter = Painter::new(Family::Roboto);
    painter.set_page(FRONT, &front.palette, front.screen, &front.indices).unwrap();
    let size = (1_000_u16, 1_040_u16);
    painter.begin(size.0, size.1, 1.0);
    let (left, top) = (20_usize, 20_usize);
    painter.page(FRONT, Rect::new(20.0, 20.0, 20.0 + 2.0 * f64::from(PAGE_WIDTH), 20.0 + 2.0 * f64::from(PAGE_HEIGHT)));
    let damage = painter.render();
    let mut words = vec![0; usize::from(size.0) * usize::from(size.1)];
    painter.copy_to(&mut words, &damage, 0);
    let across = usize::from(size.0);
    for y in 0..usize::from(PAGE_HEIGHT) {
        for x in 0..usize::from(PAGE_WIDTH) {
            let [red, green, blue] = front.palette[usize::from(front.indices[y * usize::from(PAGE_WIDTH) + x])];
            let word = (u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let drawn = words[(top + 2 * y + dy) * across + left + 2 * x + dx] & 0x00FF_FFFF;
                assert_eq!(drawn, word, "dot {x}, {y} at +{dx}, +{dy}");
            }
        }
    }
}

/// REQ-6399 item 3: a part of a ReGIS picture is laid over the picture it
/// names and drawn only where it lies, and the window is what a whole
/// frame of the new picture gives; a part of another picture than the one
/// held is dropped.
#[test]
#[allow(clippy::arithmetic_side_effects, reason = "a test's own sizes and places, far inside usize")]
fn a_part_of_a_regis_picture_is_laid_over_it_and_drawn_only_there() {
    let pages = pages();
    let mut painter = Painter::new(Family::Roboto);
    let mut browser = browser(&mut painter, &pages);
    painter.set_regis(FRONT, &regis_palette(), RegisPart::whole(1, PictureLanguage::Regis), &regis_packed(None)).unwrap();
    frame(&mut painter, &mut browser, SETTLED);
    frame(&mut painter, &mut browser, SETTLED);
    let whole = covered(&[DeviceBox::whole(WIDTH, HEIGHT)]);
    // Twelve pixels of colour 7 on row 5, six bytes, as a part of picture 1.
    let part = RegisPart { language: PictureLanguage::Regis, number: 2, base: 1, x: 300, y: 5, width: 12, height: 1 };
    painter.set_regis(FRONT, &regis_palette(), part, &[0x77; 6]).unwrap();
    let (damage, words) = frame(&mut painter, &mut browser, SETTLED);
    assert!(!damage.is_empty() && covered(&damage) < whole / 100, "only the part: {damage:?}");
    let lit = |painter: &mut Painter, _: &mut Browser| {
        painter.set_regis(FRONT, &regis_palette(), RegisPart::whole(1, PictureLanguage::Regis), &regis_packed(Some((300, 5, 12)))).unwrap();
    };
    assert_eq!(differing(&words, &fresh(&pages, SETTLED, lit)), 0, "as the whole picture would be drawn");
    // A part of picture 7, which is not the one held, changes nothing.
    painter
        .set_regis(FRONT, &regis_palette(), RegisPart { language: PictureLanguage::Regis, number: 9, base: 7, x: 0, y: 0, width: 12, height: 1 }, &[0x77; 6])
        .unwrap();
    assert_eq!(frame(&mut painter, &mut browser, SETTLED).0, [], "dropped");
    // The next part of the picture held is still taken.
    painter
        .set_regis(FRONT, &regis_palette(), RegisPart { language: PictureLanguage::Regis, number: 3, base: 2, x: 300, y: 5, width: 12, height: 1 }, &[0x00; 6])
        .unwrap();
    assert_ne!(frame(&mut painter, &mut browser, SETTLED).0, [], "taken");
    // A part that does not fit, or is not its pixels, is refused.
    assert!(
        painter
            .set_regis(
                FRONT,
                &regis_palette(),
                RegisPart { language: PictureLanguage::Regis, number: 4, base: 3, x: interface_core::canvas::PICTURE_WIDTH - 4, y: 0, width: 12, height: 1 },
                &[0; 6]
            )
            .is_err(),
        "past the picture's right edge"
    );
    assert!(
        painter
            .set_regis(FRONT, &regis_palette(), RegisPart { language: PictureLanguage::Regis, number: 4, base: 3, x: 0, y: 0, width: 12, height: 1 }, &[0; 5])
            .is_err()
    );
}

/// RULE-65: two parts of one repaint that lie far apart, as a key pressed
/// and a meter lit are, draw two small boxes, not the one box that holds
/// both, and the window is what a whole frame of the new picture gives.
#[test]
#[allow(clippy::arithmetic_side_effects, reason = "a test's own sizes and places, far inside usize")]
fn two_parts_far_apart_draw_two_boxes() {
    let pages = pages();
    let mut painter = Painter::new(Family::Roboto);
    let mut browser = browser(&mut painter, &pages);
    painter.set_regis(FRONT, &regis_palette(), RegisPart::whole(1, PictureLanguage::Regis), &regis_packed(None)).unwrap();
    frame(&mut painter, &mut browser, SETTLED);
    frame(&mut painter, &mut browser, SETTLED);
    // Twelve pixels on row 5 at the left, and twelve at the right.
    painter
        .set_regis(FRONT, &regis_palette(), RegisPart { language: PictureLanguage::Regis, number: 2, base: 1, x: 20, y: 5, width: 12, height: 1 }, &[0x77; 6])
        .unwrap();
    painter
        .set_regis(FRONT, &regis_palette(), RegisPart { language: PictureLanguage::Regis, number: 3, base: 2, x: 700, y: 5, width: 12, height: 1 }, &[0x77; 6])
        .unwrap();
    let (damage, words) = frame(&mut painter, &mut browser, SETTLED);
    assert_eq!(damage.len(), 2, "a box for each part: {damage:?}");
    let joined = damage.iter().fold(DeviceBox::default(), |joined, area| joined.union(*area));
    assert!(covered(&damage) * 10 < joined.area(), "far less than the box that holds both: {damage:?}");
    let both = |painter: &mut Painter, _: &mut Browser| {
        let mut packed = regis_packed(Some((20, 5, 12)));
        let lit = regis_packed(Some((700, 5, 12)));
        for (byte, other) in packed.iter_mut().zip(lit) {
            *byte |= other;
        }
        painter.set_regis(FRONT, &regis_palette(), RegisPart::whole(1, PictureLanguage::Regis), &packed).unwrap();
    };
    assert_eq!(differing(&words, &fresh(&pages, SETTLED, both)), 0, "as the whole picture would be drawn");
}

/// REQ-6640 item 3: a still is the page with its screen as a frame draws
/// it, made at the still's size, and a later image of the page does not
/// change it; with no image held there is none.
#[test]
fn a_still_is_the_page_as_drawn_and_stays_as_it_was() {
    use interface_core::canvas::{STILL_HEIGHT, STILL_WIDTH, image_within};
    let samples = pages();
    let (first, second) = (&samples[0], &samples[1]);
    let colour = |sample: &Sample| {
        let [red, green, blue] = sample.palette[usize::from(sample.screen)];
        Colour { red, green, blue }
    };
    let whole = Rect::new(0.0, 0.0, f64::from(STILL_WIDTH), f64::from(STILL_HEIGHT));
    let draw = |painter: &mut Painter, paint: &dyn Fn(&mut Painter)| {
        let mut words = vec![0; usize::from(STILL_WIDTH) * usize::from(STILL_HEIGHT)];
        painter.begin(STILL_WIDTH, STILL_HEIGHT, 1.0);
        paint(painter);
        painter.finish(&mut words);
        words
    };
    let mut painter = Painter::new(Family::Roboto);
    assert!(!painter.keep_still(1, FRONT), "no image of the page, no still");
    painter.set_page(FRONT, &first.palette, first.screen, &first.indices).unwrap();
    let as_drawn = draw(&mut painter, &|painter| {
        painter.fill(whole, 0.0, colour(first));
        painter.page(FRONT, image_within(whole));
    });
    assert!(painter.keep_still(1, FRONT));
    painter.set_page(FRONT, &second.palette, second.screen, &second.indices).unwrap();
    let newer = draw(&mut painter, &|painter| {
        painter.fill(whole, 0.0, colour(second));
        painter.page(FRONT, image_within(whole));
    });
    let still = draw(&mut painter, &|painter| {
        assert!(painter.still(1, whole));
    });
    let differing = |a: &[u32], b: &[u32]| a.iter().zip(b).filter(|(a, b)| a != b).count();
    assert!(differing(&as_drawn, &newer) > 0, "the two images differ");
    assert_eq!(differing(&still, &as_drawn), 0, "the still is the first image as drawn");
    painter.forget_still(1);
    assert!(!painter.still(1, whole), "forgotten");
}

/// The most taking the key and meter parts may cost in the median, in an
/// optimised build. Measured on chunko (Ubuntu, 20 processors), one build
/// after the other: 84 microseconds when each part copied the whole
/// picture's pixel buffer because the drawing context still held it, 41
/// once the context let it go after each frame, 28 with each pixel's
/// colour taken from a table of the sixteen.
const PARTS_TAKEN_MEDIAN: std::time::Duration = std::time::Duration::from_micros(60);
/// The most drawing the frame of the two parts and the cost line may cost
/// in the median, in an optimised build, against RULE-98's lead of 4
/// milliseconds for the decoder's compose and the interface's drawing
/// together: measured on chunko at 355 to 755 microseconds with the
/// drawing library used before (load average 6 to 11), and at 256 to 470
/// with the painter's own rasteriser (DEC-7168; load average 45 to 63, 22
/// November 2026). In this window the picture is shown at 0.92 of its
/// size, so it is sampled smoothly.
const PARTS_DRAWN_MEDIAN: std::time::Duration = std::time::Duration::from_millis(1);

/// The music player's key-and-meter frame as the interface draws it
/// (RULE-65, REQ-6535 item 6): in the timed test's window of 1280 by 900,
/// showing the page alone as a new window does, two parts of a ReGIS
/// picture, the key A's column at the left and the meter's at the right,
/// 64 and 56 pixels wide and 227 tall, as the decoder sends them, each
/// laid over the picture, and the cost line above the picture told the
/// repaint's work, as the interface tells it with every picture; each
/// frame draws those three boxes. Prints the
/// time of taking the parts and of drawing the frame, and in an optimised
/// build holds the taking to [`PARTS_TAKEN_MEDIAN`] in the median and the
/// drawing to [`PARTS_DRAWN_MEDIAN`].
#[test]
#[allow(clippy::arithmetic_side_effects, reason = "a test's own sizes and places, far inside usize")]
fn the_key_and_meter_parts_are_taken_and_drawn_in_their_own_boxes() {
    use std::time::{Duration, Instant};
    const WINDOW: (u16, u16) = (1280, 900);
    const FRAMES: usize = 1000;
    let pages = pages();
    let mut painter = Painter::new(Family::Roboto);
    let mut browser = browser(&mut painter, &pages);
    // As a new window shows it: the page alone, no overview (decision 126).
    browser.toggle_overview_shown();
    browser.wall_mut().toggle_single(0);
    browser.set_regis(FRONT, 1, 825_754, PictureLanguage::Regis);
    let mut palette = regis_palette();
    for (index, colour) in palette.iter_mut().enumerate() {
        let shade = u8::try_from(index * 16).unwrap();
        *colour = [shade, 255 - shade, shade / 2];
    }
    // A picture with something in every row, as page 101's has.
    let mut packed = regis_packed(None);
    for (index, byte) in packed.iter_mut().enumerate() {
        *byte = u8::try_from((index / 400) % 16).unwrap() * 0x11;
    }
    painter.set_regis(FRONT, &palette, RegisPart::whole(1, PictureLanguage::Regis), &packed).unwrap();
    sized_frame(&mut painter, &mut browser, WINDOW, SETTLED);
    let mut surface = sized_frame(&mut painter, &mut browser, WINDOW, SETTLED).1;
    let (mut taken, mut drawn) = (Vec::<Duration>::new(), Vec::<Duration>::new());
    let mut number = 1;
    for frame in 0..FRAMES {
        let ink = if frame % 2 == 0 { 0x55 } else { 0xAA };
        let started = Instant::now();
        for (x, width) in [(72, 64), (700, 56)] {
            let part = RegisPart { language: PictureLanguage::Regis, number: number + 1, base: number, x, y: 201, width, height: 227 };
            painter.set_regis(FRONT, &palette, part, &vec![ink; usize::from(width) * 227 / 2]).unwrap();
            number += 1;
        }
        // The interface is told what the repaint cost with every picture
        // (DEC-6335 item 4); it goes to the Stats tab, not over the page
        // (renderer parity PAR-31), so it costs no repaint.
        browser.set_regis(FRONT, number, 52_706 + u64::try_from(frame % 7).unwrap() * 6_436, PictureLanguage::Regis);
        let between = Instant::now();
        // As the interface draws a frame: the scene, its damage drawn, and
        // that copied to a surface that holds the last frame.
        painter.begin(WINDOW.0, WINDOW.1, 1.0);
        browser.draw(&mut painter, f64::from(WINDOW.0), f64::from(WINDOW.1), SETTLED);
        let damage = painter.render();
        painter.copy_to(&mut surface, &damage, 1);
        drawn.push(between.elapsed());
        let damage = damage.boxes();
        taken.push(between - started);
        assert_eq!(damage.len(), 2, "a box for each part, and none for the cost, drawn nowhere on the page: {damage:?}");
    }
    taken.sort_unstable();
    drawn.sort_unstable();
    if !cfg!(debug_assertions) {
        assert!(taken[FRAMES / 2] <= PARTS_TAKEN_MEDIAN, "taken in {:?}", taken[FRAMES / 2]);
        assert!(drawn[FRAMES / 2] <= PARTS_DRAWN_MEDIAN, "drawn in {:?}", drawn[FRAMES / 2]);
    }
    println!(
        "the key and meter parts in a window of {} by {}, {FRAMES} frames: taken in {:?} in the median and {:?} at most; drawn in {:?} and {:?}",
        WINDOW.0,
        WINDOW.1,
        taken[FRAMES / 2],
        taken[FRAMES - 1],
        drawn[FRAMES / 2],
        drawn[FRAMES - 1]
    );
}

/// Whether two words (0x00RRGGBB) differ by at most `tolerance` in each
/// channel.
fn near(left: u32, right: u32, tolerance: u32) -> bool {
    left.to_be_bytes().iter().zip(right.to_be_bytes()).all(|(left, right)| u32::from(left.abs_diff(right)) <= tolerance)
}

/// REQ-6887 item 2, drawn by the painter: with the filmstrip open, a tab
/// with no still shows its card, whose band is the tab's colour darkened
/// by the card's dimming, a colour found nowhere in the window while the
/// filmstrip is closed. (The dashed border is checked in the drawing's
/// record by `interface-core`'s filmstrip tests; in the painter's pixels
/// it could not be told apart, TODO-6915.)
#[test]
#[allow(clippy::arithmetic_side_effects, clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a test's own colours and times")]
fn the_card_is_drawn_in_the_tabs_colour_darkened() {
    use interface_core::theme::TAB_COLOURS;
    /// The card's dimming, `CARD_DIM` in `interface-core`'s filmstrip,
    /// which this crate cannot reach: a black of this strength laid over it.
    const CARD_DIM: f64 = 0.35;
    /// Rounding in the blend: a channel may be one or two off.
    const BLEND_TOLERANCE: u32 = 2;
    /// Long enough for a rest to open the filmstrip (300 milliseconds)
    /// and for it to slide out (200).
    const OPENED: u64 = 1_000;
    /// The fewest pixels of the darkened band: measured at more than 100
    /// with the card darkened, and 8 with the dimming removed.
    const BAND_PIXELS: usize = 100;
    let pages = pages();
    let mut painter = Painter::new(Family::Roboto);
    let mut browser = browser(&mut painter, &pages);
    let tab = |channel: u32, colour: u8| TabInfo {
        title: format!("Channel {channel}"),
        colour,
        channel,
        muted: false,
        private: false,
        costly: false,
        address: format!("https://tab{channel}.invalid/"),
        page: Some(0x302),
        subpage: None,
        page_title: String::from("Weather"),
    };
    let banded = 5;
    browser.set_tabs(vec![tab(CHANNEL, 0), tab(CHANNEL + 1, banded)], 0);
    let closed = frame(&mut painter, &mut browser, SETTLED).1;
    let (band, _) = TAB_COLOURS[usize::from(banded)];
    let darken = |channel: u8| (f64::from(channel) * (1.0 - CARD_DIM)).round() as u8;
    let dimmed_band = u32::from_be_bytes([0, darken(band.red), darken(band.green), darken(band.blue)]);
    let count = |words: &[u32]| words.iter().filter(|&&word| near(word, dimmed_band, BLEND_TOLERANCE)).count();
    assert_eq!(count(&closed), 0, "no darkened band before the filmstrip opens");
    // Rest the pointer down the tab strip's left until a rest opens it.
    let mut now = SETTLED;
    let opened = (0..u32::from(HEIGHT) / 8).any(|row| {
        now += OPENED;
        browser.pointer_moved(60.0, f64::from(row * 2), now);
        browser.settle(now + OPENED / 2) && browser.filmstrip_open()
    });
    assert!(opened, "a rest on the tabs opens the filmstrip");
    let open = frame(&mut painter, &mut browser, now + OPENED).1;
    let band_pixels = count(&open);
    assert!(band_pixels > BAND_PIXELS, "the band in the tab's colour, darkened: {band_pixels} pixels");
}
