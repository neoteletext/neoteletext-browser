//! The bound on a page's large-area flashing (rdm TODO-7276 step 2; the
//! security review of 3 December 2026, finding P02-1): a page drawn to
//! flash, whatever drew it, reaches the interface flashing at most three
//! times in any second, by WCAG 2.2 success criterion 2.3.1 and its
//! definitions of a general flash and a red flash; a small area flashing,
//! or a page that changes without flashing, goes a frame a tick as before;
//! and a held page ends as its channel drew it.
//!
//! Each test plays the trusted core's part on its own clock, a tick at a
//! time: the frame the decoder drew that tick is given to `Frames`, and
//! whatever falls due is taken, as the core's loop does. What the
//! interface is shown is read back from the encoded frames, and counted
//! by this file's own reading of WCAG 2.2, so that the test does not rest
//! on the meter it checks. On the code before the bound, every frame went
//! a tick after the last, sixty a second.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test")]

use std::time::{Duration, Instant};

use interface_core::canvas::{CELL_HEIGHT, CELL_WIDTH, PAGE_HEIGHT, PAGE_WIDTH, PageKey};
use neoteletext::frames::{Current, Frames, MIN_FRAME_INTERVAL};
use protocol::frame;

const KEY: PageKey = PageKey { channel: 1, page: 0x100 };
/// Every dot of a page.
const DOTS: usize = PAGE_WIDTH as usize * PAGE_HEIGHT as usize;
/// WCAG 2.2 success criterion 2.3.1: at most three flashes in any second,
/// a flash being two opposing transitions; written here again, not taken
/// from the code under test.
const MOST_TRANSITIONS_A_SECOND: usize = 6;
/// "any one-second period".
const SECOND: Duration = Duration::from_secs(1);
/// A general flash's change of relative luminance (WCAG 2.2, definition
/// "general flash and red flash thresholds").
const GENERAL_CHANGE: f64 = 0.1;
/// How long each test draws for.
const DRAWN_FOR: Duration = Duration::from_secs(3);

/// `image`, drawn whole, as the trusted core holds it.
fn current(image: &frame::Image, serial: u64) -> Current<'_> {
    Current { palette: &image.palette, screen: image.screen, indices: &image.indices, serial, after: 0 }
}

/// What the interface was shown, and when.
struct Shown {
    at: Instant,
    image: frame::Image,
}

/// Plays `draw` once a tick for [`DRAWN_FOR`], then lets every held frame
/// fall due; gives each frame the interface was shown.
fn play(draw: impl Fn(u32) -> (Vec<[u8; 3]>, u8, Vec<u8>)) -> (Vec<Shown>, frame::Image) {
    let mut frames = Frames::default();
    frames.set_visible(vec![KEY]);
    let start = Instant::now();
    let mut shown: Vec<Shown> = Vec::new();
    let mut held: Option<(u32, Vec<u8>)> = None;
    let mut take = |at: Instant, version: u32, bytes: &[u8], shown: &mut Vec<Shown>| {
        let image = frame::decode(bytes, held.as_ref().map(|(version, indices)| (*version, indices.as_slice()))).unwrap();
        held = Some((version, image.indices.clone()));
        shown.push(Shown { at, image });
    };
    let ticks = u32::try_from(DRAWN_FOR.as_micros() / MIN_FRAME_INTERVAL.as_micros()).unwrap();
    // The frame the trusted core holds of the page, each drawn whole.
    let mut last_drawn: Option<frame::Image> = None;
    for tick in 0..ticks {
        let now = start + MIN_FRAME_INTERVAL * tick;
        let (palette, screen, indices) = draw(tick);
        let drawn = &*last_drawn.insert(frame::Image { palette, screen, indices });
        let serial = u64::from(tick) + 1;
        if let Some((version, bytes)) = frames.accept(KEY, current(drawn, serial), None, now) {
            take(now, version, &bytes, &mut shown);
        }
        if frames.next_due().is_some_and(|due| due <= now) {
            for (_, version, bytes) in frames.due(now, |_| Some(current(drawn, serial))) {
                take(now, version, &bytes, &mut shown);
            }
        }
    }
    // Nothing more is drawn: what is held falls due, within a few seconds.
    let last_drawn = last_drawn.unwrap();
    let serial = u64::from(ticks);
    let mut now = start + DRAWN_FOR;
    while let Some(due) = frames.next_due() {
        assert!(due <= now + 4 * SECOND, "a held frame waits too long");
        now = now.max(due);
        for (_, version, bytes) in frames.due(now, |_| Some(current(&last_drawn, serial))) {
            take(now, version, &bytes, &mut shown);
        }
    }
    (shown, last_drawn)
}

/// A page of one colour, `index`, on the screen colour `screen`.
fn whole(palette: &[[u8; 3]], screen: u8, index: u8) -> (Vec<[u8; 3]>, u8, Vec<u8>) {
    (palette.to_vec(), screen, vec![index; DOTS])
}

/// The relative luminance of an 8-bit `sRGB` colour (WCAG 2.2, definition
/// "relative luminance", Note 1).
fn luminance(rgb: [u8; 3]) -> f64 {
    let linear = |component: u8| {
        let encoded = f64::from(component) / 255.0;
        if encoded <= 0.040_45 { encoded / 12.92 } else { ((encoded + 0.055) / 1.055).powf(2.4) }
    };
    let [red, green, blue] = rgb.map(linear);
    0.2126 * red + 0.7152 * green + 0.0722 * blue
}

/// The luminance of a page of one colour.
fn page_luminance(image: &frame::Image) -> f64 {
    luminance(image.palette[usize::from(image.indices[0])])
}

/// The times of the general transitions in a run of luminances: from one
/// turning point to the next, a change of [`GENERAL_CHANGE`] or more with
/// the darker side below 0.8 (WCAG 2.2, the same definition and its Note 2).
fn general_transitions(run: &[(Instant, f64)]) -> Vec<Instant> {
    let mut transitions = Vec::new();
    let Some(&(_, first)) = run.first() else { return transitions };
    let (mut turning, mut rising) = (first, None);
    for &(at, value) in &run[1..] {
        let change = value - turning;
        let further = match rising {
            Some(true) => change >= 0.0,
            Some(false) => change <= 0.0,
            None => false,
        };
        if further {
            turning = value;
        } else if change.abs() >= GENERAL_CHANGE && turning.min(value) < 0.8 {
            transitions.push(at);
            turning = value;
            rising = Some(change > 0.0);
        }
    }
    transitions
}

/// The most of `times` within any one second.
fn most_in_a_second(times: &[Instant]) -> usize {
    (0..times.len()).map(|first| times[first..].iter().take_while(|at| **at <= times[first] + SECOND).count()).max().unwrap_or(0)
}

/// A whole page alternating black and white every tick, the full-screen
/// fill a script, a ReGIS or NAPLPS picture or a sixel bitmap could draw:
/// at most three flashes a second reach the interface. Before the bound,
/// sixty transitions a second did.
#[test]
fn a_page_alternating_black_and_white_flashes_at_most_three_times_a_second() {
    let palette = [[0, 0, 0], [255, 255, 255]];
    let (shown, last) = play(|tick| whole(&palette, 0, u8::from(tick % 2 == 1)));
    let run: Vec<(Instant, f64)> = shown.iter().map(|frame| (frame.at, page_luminance(&frame.image))).collect();
    let transitions = general_transitions(&run);
    assert!(most_in_a_second(&transitions) <= MOST_TRANSITIONS_A_SECOND, "{} transitions in a second", most_in_a_second(&transitions));
    assert!(transitions.len() >= MOST_TRANSITIONS_A_SECOND, "the page still changes: {} transitions", transitions.len());
    assert_eq!(shown.last().unwrap().image.indices, last.indices, "the page ends as drawn");
}

/// A flash in two steps a tick each, black to a grey of luminance 0.09 to
/// one of 0.18 and back, each step under a general flash's change and the
/// swing over it: the turning points are what count. Before the bound,
/// fifteen such flashes a second reached the interface.
#[test]
fn a_flash_drawn_in_small_steps_is_held_as_one() {
    // Greys whose luminance is 0, about 0.089 and about 0.181.
    let palette = [[0, 0, 0], [84, 84, 84], [118, 118, 118]];
    let steps = [0_u8, 1, 2, 1];
    let (shown, _) = play(|tick| whole(&palette, 0, steps[usize::try_from(tick).unwrap() % steps.len()]));
    let run: Vec<(Instant, f64)> = shown.iter().map(|frame| (frame.at, page_luminance(&frame.image))).collect();
    let transitions = general_transitions(&run);
    assert!(most_in_a_second(&transitions) <= MOST_TRANSITIONS_A_SECOND, "{} transitions in a second", most_in_a_second(&transitions));
}

/// The screen colour around and below the page (REQ-740) alternating
/// every tick, the page itself unchanged: it fills the window, so it is a
/// large area too.
#[test]
fn a_screen_colour_alternating_every_tick_is_held() {
    let palette = [[0, 0, 0], [255, 255, 255]];
    let (shown, _) = play(|tick| whole(&palette, u8::from(tick % 2 == 1), 0));
    let run: Vec<(Instant, f64)> = shown.iter().map(|frame| (frame.at, luminance(frame.image.palette[usize::from(frame.image.screen)]))).collect();
    let transitions = general_transitions(&run);
    assert!(most_in_a_second(&transitions) <= MOST_TRANSITIONS_A_SECOND, "{} transitions in a second", most_in_a_second(&transitions));
}

/// A red flash with little change of luminance: saturated red and magenta
/// differ by 0.07 in relative luminance, under a general flash's change,
/// and by more than 0.2 in the CIE 1976 UCS chromaticity diagram with one
/// of them a saturated red (WCAG 2.2, the same definition, Note 3), so
/// each change is a red transition. Before the bound, sixty a second.
#[test]
fn a_red_flash_without_a_change_of_luminance_is_held() {
    let palette = [[255, 0, 0], [255, 0, 255]];
    let (shown, _) = play(|tick| whole(&palette, 0, u8::from(tick % 2 == 1)));
    let changes: Vec<Instant> = shown.windows(2).filter(|pair| pair[0].image.indices[0] != pair[1].image.indices[0]).map(|pair| pair[1].at).collect();
    assert!(most_in_a_second(&changes) <= MOST_TRANSITIONS_A_SECOND, "{} red transitions in a second", most_in_a_second(&changes));
}

/// One cell flashing every tick, a teletext cell of 12 by 20 dots, is far
/// under a quarter of a ten-degree field: every frame goes a tick after
/// the last, as before.
#[test]
fn a_small_area_flashing_is_not_held() {
    let palette = [[0, 0, 0], [255, 255, 255]];
    let (shown, _) = play(|tick| {
        let mut indices = vec![0; DOTS];
        if tick % 2 == 1 {
            let (width, cell_width, cell_height) = (usize::from(PAGE_WIDTH), usize::from(CELL_WIDTH), usize::from(CELL_HEIGHT));
            for line in 10 * cell_height..11 * cell_height {
                indices[line * width + 20 * cell_width..line * width + 21 * cell_width].fill(1);
            }
        }
        (palette.to_vec(), 0, indices)
    });
    let ticks = u32::try_from(DRAWN_FOR.as_micros() / MIN_FRAME_INTERVAL.as_micros()).unwrap();
    assert_eq!(shown.len(), usize::try_from(ticks).unwrap(), "a frame every tick");
}

/// A large white square moving across a black page a dot a tick changes a
/// large area every tick, but no place of it flashes: each place turns
/// white once and black once as the square passes. Every frame goes.
#[test]
fn a_large_object_moving_is_not_held() {
    const SIDE: usize = 200;
    let palette = [[0, 0, 0], [255, 255, 255]];
    let (shown, _) = play(|tick| {
        let mut indices = vec![0; DOTS];
        let left = usize::try_from(tick).unwrap() % (usize::from(PAGE_WIDTH) - SIDE);
        for line in 100..100 + SIDE {
            let start = line * usize::from(PAGE_WIDTH) + left;
            indices[start..start + SIDE].fill(1);
        }
        (palette.to_vec(), 0, indices)
    });
    let ticks = u32::try_from(DRAWN_FOR.as_micros() / MIN_FRAME_INTERVAL.as_micros()).unwrap();
    assert_eq!(shown.len(), usize::try_from(ticks).unwrap(), "a frame every tick");
}
