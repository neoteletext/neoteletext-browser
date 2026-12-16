//! A page's frames are not held for flashing (the owner's DEC-7729, which
//! removed the large-area flash meter of TODO-7276 with every other rule
//! taken from WCAG): a page drawn to flash, whatever drew it, reaches the
//! interface a frame a tick, as every other change does.
//!
//! Each test plays the trusted core's part on its own clock, a tick at a
//! time: the frame the decoder drew that tick is given to `Frames`, and
//! whatever falls due is taken, as the core's loop does. What the
//! interface is shown is read back from the encoded frames. With the
//! meter, a whole page alternating black and white reached the interface
//! at most six times a second.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test")]

use std::time::{Duration, Instant};

use interface_core::canvas::{PAGE_HEIGHT, PAGE_WIDTH, PageKey};
use neoteletext::frames::{Current, Frames, MIN_FRAME_INTERVAL};
use protocol::frame;

const KEY: PageKey = PageKey { channel: 1, page: 0x100 };
/// Every dot of a page.
const DOTS: usize = PAGE_WIDTH as usize * PAGE_HEIGHT as usize;
/// "any one-second period".
const SECOND: Duration = Duration::from_secs(1);
/// How long each test draws for.
const DRAWN_FOR: Duration = Duration::from_secs(3);

/// `image`, drawn whole, as the trusted core holds it.
fn current(image: &frame::Image, serial: u64) -> Current<'_> {
    Current { palette: &image.palette, screen: image.screen, indices: &image.indices, serial, after: 0 }
}

/// What the interface was shown.
struct Shown {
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
    let mut take = |_at: Instant, version: u32, bytes: &[u8], shown: &mut Vec<Shown>| {
        let image = frame::decode(bytes, held.as_ref().map(|(version, indices)| (*version, indices.as_slice()))).unwrap();
        held = Some((version, image.indices.clone()));
        shown.push(Shown { image });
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

/// The ticks of [`DRAWN_FOR`].
fn ticks() -> usize {
    usize::try_from(DRAWN_FOR.as_micros() / MIN_FRAME_INTERVAL.as_micros()).unwrap()
}

/// A whole page alternating black and white every tick, the full-screen
/// fill a script, a ReGIS or NAPLPS picture or a sixel bitmap could draw,
/// reaches the interface every tick, each frame as drawn. With the meter,
/// 6 of the 180 frames of three seconds a second did.
#[test]
fn a_page_alternating_black_and_white_is_shown_every_tick() {
    let palette = [[0, 0, 0], [255, 255, 255]];
    let (shown, _) = play(|tick| whole(&palette, 0, u8::try_from(tick % 2).unwrap()));
    assert_eq!(shown.len(), ticks(), "a frame a tick");
    for (tick, frame) in shown.iter().enumerate() {
        assert!(frame.image.indices.iter().all(|&index| usize::from(index) == tick % 2), "frame {tick} as drawn");
    }
}

/// The screen colour around and below the page (REQ-740) alternating every
/// tick, the page itself unchanged, is shown every tick too.
#[test]
fn a_screen_colour_alternating_every_tick_is_shown_every_tick() {
    let palette = [[0, 0, 0], [255, 255, 255], [0, 0, 255]];
    let (shown, _) = play(|tick| whole(&palette, u8::try_from(tick % 2).unwrap(), 2));
    assert_eq!(shown.len(), ticks(), "a frame a tick");
    assert!(shown.iter().enumerate().all(|(tick, frame)| usize::from(frame.image.screen) == tick % 2), "each as drawn");
}

/// A red flash, saturated red and magenta every tick, is shown every tick.
#[test]
fn a_red_flash_is_shown_every_tick() {
    let palette = [[255, 0, 0], [255, 0, 255]];
    let (shown, _) = play(|tick| whole(&palette, 0, u8::try_from(tick % 2).unwrap()));
    assert_eq!(shown.len(), ticks(), "a frame a tick");
}
