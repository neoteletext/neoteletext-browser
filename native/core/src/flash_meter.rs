//! The bound on large-area flashing of a page's frames (rdm TODO-7276
//! step 2; finding P02-1 of the security review of 3 December 2026, and
//! finding S-10 before it). Whatever draws a page (its rows, a ReGIS or
//! NAPLPS picture, a sixel bitmap, a channel's script, or a decoder that
//! is no longer the browser's own), every frame of it passes through the
//! trusted core's [`crate::frames::Frames`], and there a frame that would
//! make a large area of the page flash more than three times in any one
//! second is held, the newest kept, until the second allows it. The page
//! still ends where its channel drew it; only its flashing is slower. This
//! is a safety bound for viewers with photosensitive epilepsy, not a
//! memory-safety bound: the colour-table rule of the script library
//! (`MAX_COLOUR_SETS_PER_SECOND`) covers only colour writes, and a page can
//! flash by drawing.
//!
//! The thresholds are those of WCAG 2.2 (W3C Recommendation of 12
//! December 2024, read at <https://www.w3.org/TR/WCAG22/> on 3 December
//! 2026): success criterion 2.3.1 "Three Flashes or Below Threshold", and
//! the definitions "flash", "general flash and red flash thresholds" and
//! "relative luminance". Where that guidance is written for a field of
//! view at a viewing distance, the page is taken at its largest, filling
//! the reference screen of the definition's Note 1, since a page drawn
//! smaller "yield[s] smaller and safer images" (the same note).
//!
//! How the page is measured. The page's dots are taken in square blocks of
//! [`BLOCK_SIDE`], each block's colour the average of its dots in linear
//! light, as the definition of relative luminance (Note 4) averages a
//! colour dithered at the source; the screen colour around and below the
//! page (REQ-740) is one more place, as large as the whole page. For each
//! place the meter follows the luminance from one turning point to the
//! next (the definition's Note 2: "A transition is the change in relative
//! luminance ... between adjacent peaks and valleys"), and counts a
//! transition when the luminance has moved by a general flash's change
//! against the darker side's bound, or a red transition by Note 3. A place
//! whose transition would be its seventh in a second (more than three
//! flashes, a flash being two opposing transitions) is flashing too fast;
//! a frame is held when the places flashing too fast in it cover more than
//! a quarter of a ten-degree field, all such places on the page counted
//! together as though they were in one field, which can only hold more
//! than the definition does.

use std::time::{Duration, Instant};

use interface_core::canvas::{PAGE_HEIGHT, PAGE_WIDTH};
use protocol::frame::{MAX_FLASHES_PER_SECOND, PAGE_DOTS};

/// A flash is "a pair of opposing changes in relative luminance" (WCAG 2.2,
/// definition "flash"); "A flash consists of two opposing transitions"
/// (definition "general flash and red flash thresholds", Note 2).
const TRANSITIONS_PER_FLASH: usize = 2;
/// The most transitions one place may make in any window.
pub const MAX_TRANSITIONS_PER_SECOND: usize = MAX_FLASHES_PER_SECOND as usize * TRANSITIONS_PER_FLASH;
/// "any one-second period" (success criterion 2.3.1), in the milliseconds
/// the meter keeps its times in.
const FLASH_WINDOW_MILLIS: u32 = 1_000;
/// The window, as a duration.
pub const FLASH_WINDOW: Duration = Duration::from_millis(FLASH_WINDOW_MILLIS as u64);

/// A general flash's change: "opposing changes in relative luminance of
/// 10% or more of the maximum relative luminance (1.0)" (definition
/// "general flash and red flash thresholds").
pub const GENERAL_FLASH_CHANGE: f32 = 0.1;
/// "... where the relative luminance of the darker image is below 0.80"
/// (the same definition).
pub const GENERAL_FLASH_DARKER_BELOW: f32 = 0.8;
/// A saturated red: "a state with a value R/(R + G + B) that is greater
/// than or equal to 0.8" (the same definition, Note 3), taken here in
/// linear light, where an orange counts as red sooner than in the encoded
/// values, so more is bounded.
pub const SATURATED_RED_SHARE: f32 = 0.8;
/// A red transition's change: "the difference between states is more than
/// 0.2 (unitless) in the CIE 1976 UCS chromaticity diagram" (Note 3).
pub const RED_FLASH_CHROMATICITY_CHANGE: f32 = 0.2;

/// The reference screen of Note 1 of the definition "general flash and red
/// flash thresholds": "the content is viewed at 1024 x 768 pixels".
const REFERENCE_SCREEN: (usize, usize) = (1_024, 768);
/// The ten-degree visual field on that screen: "a 341 x 256 pixel
/// rectangle" (the same note).
const TEN_DEGREE_FIELD: (usize, usize) = (341, 256);
/// "25% of any 10 degree visual field on the screen" (the same definition).
const LARGE_SHARE_PERCENT: usize = 25;
/// The whole, in percent.
const PERCENT: usize = 100;
/// The dots of a page past which flashing places are a large area: a
/// quarter of a ten-degree field, the page taken as filling the reference
/// screen across and down, each axis rounded down so that less is allowed.
/// 1,600 dots short of it would be the field at the screen's height alone;
/// filling both axes is the larger page, so the smaller allowance.
pub const LARGE_AREA_DOTS: usize =
    (PAGE_WIDTH as usize * TEN_DEGREE_FIELD.0 / REFERENCE_SCREEN.0) * (PAGE_HEIGHT as usize * TEN_DEGREE_FIELD.1 / REFERENCE_SCREEN.1) * LARGE_SHARE_PERCENT
        / PERCENT;

/// The side of a block, in dots. The definition's exception lets pass "a
/// fine, balanced, pattern ... with 'squares' smaller than 0.1 degree":
/// at the reference screen 0.1 degree is 3.41 pixels (a tenth of 341 over
/// ten degrees), and a page filling its 768 lines draws a dot as 1.536
/// pixels, so 0.1 degree is about 2.2 dots. A block of 4 averages away a
/// balanced pattern of squares of 2 dots, as the exception does, and sees
/// every square of 4 dots or more that falls on a block whole.
pub const BLOCK_SIDE: usize = 4;
/// The blocks across a page.
const BLOCKS_ACROSS: usize = PAGE_WIDTH as usize / BLOCK_SIDE;
/// The blocks down a page.
const BLOCKS_DOWN: usize = PAGE_HEIGHT as usize / BLOCK_SIDE;
const _: () = assert!((PAGE_WIDTH as usize).is_multiple_of(BLOCK_SIDE) && (PAGE_HEIGHT as usize).is_multiple_of(BLOCK_SIDE), "blocks tile the page");
/// The dots of a block.
const BLOCK_DOTS: usize = BLOCK_SIDE * BLOCK_SIDE;
// A block's dots are counted in a byte when its average is taken.
const _: () = assert!(BLOCK_DOTS <= u8::MAX as usize);
/// The places of a page: its blocks, then its screen colour.
pub const PLACES: usize = BLOCKS_ACROSS * BLOCKS_DOWN + 1;
/// The screen colour fills the window around and below the page (REQ-740),
/// at least as large as the page: it counts as the whole page's dots, so
/// that a flashing screen colour alone is a large area.
const SCREEN_DOTS: usize = PAGE_DOTS;
const _: () = assert!(SCREEN_DOTS > LARGE_AREA_DOTS, "a flashing screen colour alone is held");

/// The relative luminance of linear red, green and blue: "L = 0.2126 * R +
/// 0.7152 * G + 0.0722 * B" (WCAG 2.2, definition "relative luminance",
/// Note 1, from IEC 61966-2-1, `sRGB`).
const LUMINANCE: [f32; 3] = [0.2126, 0.7152, 0.0722];
/// The largest value of an 8-bit component ("`RsRGB` = R8bit/255", the
/// same note).
const COMPONENT_MAX: f32 = 255.0;
/// Below this an encoded component is linear (the same note, as amended in
/// May 2021, its Note 2).
const LINEAR_LIMIT: f32 = 0.040_45;
/// The slope of the linear segment (the same note).
const LINEAR_SLOPE: f32 = 12.92;
/// The offset of the curved segment (the same note).
const CURVE_OFFSET: f32 = 0.055;
/// The exponent of the curved segment (the same note).
const CURVE_EXPONENT: f32 = 2.4;
/// The CIE XYZ X and Z of linear `sRGB` red, green and blue, the D65
/// matrix of IEC 61966-2-1 (its Y row is [`LUMINANCE`]).
const XYZ_X: [f32; 3] = [0.4124, 0.3576, 0.1805];
/// See [`XYZ_X`].
const XYZ_Z: [f32; 3] = [0.0193, 0.1192, 0.9505];
/// The CIE 1976 UCS chromaticity of the D65 white point, given to black,
/// which has none: black is achromatic, as white is.
const WHITE_CHROMATICITY: [f32; 2] = [0.1978, 0.4683];

/// A place's colour in one frame: what the flash thresholds read of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    /// Its relative luminance, 0 to 1.
    luminance: f32,
    /// Its CIE 1976 UCS chromaticity, u′ and v′.
    uv: [f32; 2],
    /// Whether it is a saturated red (Note 3).
    red: bool,
}

impl State {
    /// The state of a colour of linear red, green and blue.
    fn of(linear: [f32; 3]) -> Self {
        let dot = |weights: [f32; 3]| weights.iter().zip(linear).map(|(weight, value)| weight * value).sum::<f32>();
        let (x, y, z) = (dot(XYZ_X), dot(LUMINANCE), dot(XYZ_Z));
        // CIE 1976 UCS: u′ = 4X / (X + 15Y + 3Z), v′ = 9Y / (X + 15Y + 3Z).
        let denominator = x + 15.0 * y + 3.0 * z;
        let uv = if denominator > 0.0 { [4.0 * x / denominator, 9.0 * y / denominator] } else { WHITE_CHROMATICITY };
        let [red, green, blue] = linear;
        let total = red + green + blue;
        Self { luminance: y, uv, red: total > 0.0 && red / total >= SATURATED_RED_SHARE }
    }

    /// How far `self` is from `other` in the chromaticity diagram.
    fn chromaticity_distance(self, other: Self) -> f32 {
        self.uv.iter().zip(other.uv).map(|(own, theirs)| (own - theirs).powi(2)).sum::<f32>().sqrt()
    }
}

/// An encoded 8-bit component in linear light (WCAG 2.2, definition
/// "relative luminance", Note 1).
fn linear(component: u8) -> f32 {
    let encoded = f32::from(component) / COMPONENT_MAX;
    if encoded <= LINEAR_LIMIT { encoded / LINEAR_SLOPE } else { ((encoded + CURVE_OFFSET) / (1.0 + CURVE_OFFSET)).powf(CURVE_EXPONENT) }
}

/// The state of every place of a frame: each block of [`BLOCK_SIDE`] dots
/// square, row by row, then the screen colour. An index past the palette,
/// which the frame's reader has already refused, counts as black.
#[must_use]
pub fn states(palette: &[[u8; 3]], screen: u8, indices: &[u8]) -> Vec<State> {
    let colours: Vec<[f32; 3]> = palette.iter().map(|rgb| rgb.map(linear)).collect();
    let colour = |index: u8| colours.get(usize::from(index)).copied().unwrap_or_default();
    let mut sums = vec![[0.0_f32; 3]; BLOCKS_ACROSS * BLOCKS_DOWN];
    for (line, dots) in indices.chunks(usize::from(PAGE_WIDTH)).take(usize::from(PAGE_HEIGHT)).enumerate() {
        let first = line.checked_div(BLOCK_SIDE).and_then(|row| row.checked_mul(BLOCKS_ACROSS)).unwrap_or(0);
        for (sum, run) in sums.iter_mut().skip(first).zip(dots.chunks(BLOCK_SIDE)) {
            let [total_red, total_green, total_blue] = sum;
            for &index in run {
                let [red, green, blue] = colour(index);
                *total_red += red;
                *total_green += green;
                *total_blue += blue;
            }
        }
    }
    let dots = f32::from(u8::try_from(BLOCK_DOTS).unwrap_or(u8::MAX));
    let mut states: Vec<State> = sums.into_iter().map(|sum| State::of(sum.map(|total| total / dots))).collect();
    states.push(State::of(colour(screen)));
    states
}

/// One place's history: the luminance and chromaticity where its last
/// transition was counted, and when its last transitions were.
#[derive(Clone, Copy, Debug)]
struct Place {
    /// The luminance at the last turning point: where the last transition
    /// counted ended, moved on while the luminance goes further the same
    /// way, or the first frame's.
    turning: f32,
    /// Whether the last transition counted rose; none counted yet.
    rising: Option<bool>,
    /// The state where the last red transition counted ended, or the first
    /// frame's.
    hue: State,
    /// The times of the last transitions counted, in milliseconds since
    /// the meter's epoch plus one, oldest first; [`NO_TRANSITION`] where
    /// there were fewer.
    times: [u32; MAX_TRANSITIONS_PER_SECOND],
}

/// A slot of [`Place::times`] with no transition in it.
const NO_TRANSITION: u32 = 0;

impl Place {
    /// A place first seen in `state`.
    fn new(state: State) -> Self {
        Self { turning: state.luminance, rising: None, hue: state, times: [NO_TRANSITION; MAX_TRANSITIONS_PER_SECOND] }
    }

    /// The place after a frame shows it in `state`, and whether that is a
    /// transition of it.
    fn next(self, state: State) -> (Self, bool) {
        let mut next = self;
        let change = state.luminance - self.turning;
        let further = match self.rising {
            Some(true) => change >= 0.0,
            Some(false) => change <= 0.0,
            None => false,
        };
        let general = !further && change.abs() >= GENERAL_FLASH_CHANGE && self.turning.min(state.luminance) < GENERAL_FLASH_DARKER_BELOW;
        if further || general {
            next.turning = state.luminance;
        }
        if general {
            next.rising = Some(change > 0.0);
        }
        let red = (self.hue.red || state.red) && self.hue.chromaticity_distance(state) > RED_FLASH_CHROMATICITY_CHANGE;
        if red {
            next.hue = state;
        }
        (next, general || red)
    }

    /// When the oldest of its last [`MAX_TRANSITIONS_PER_SECOND`]
    /// transitions was, when it has had that many.
    fn oldest(&self) -> Option<u32> {
        self.times.first().copied().filter(|time| *time != NO_TRANSITION)
    }

    /// Records a transition at `time`.
    fn transition(&mut self, time: u32) {
        self.times.rotate_left(1);
        if let Some(last) = self.times.last_mut() {
            *last = time;
        }
    }
}

/// The milliseconds past which the meter starts its epoch again, so that
/// a time always fits its 32 bits: about 24 days. Starting again forgets
/// at most a second of transitions, once in that time.
const EPOCH_SPAN_MILLIS: u32 = 1 << 31;

/// One page's meter: each place's history, from the frames sent.
#[derive(Debug)]
pub struct Meter {
    epoch: Instant,
    places: Vec<Place>,
}

impl Meter {
    /// The meter of a page whose first frame, sent at `now`, shows
    /// `states`: no transition yet.
    #[must_use]
    pub fn new(states: &[State], now: Instant) -> Self {
        Self { epoch: now, places: states.iter().copied().map(Place::new).collect() }
    }

    /// `now` as a time of [`Place::times`].
    fn time(&self, now: Instant) -> u32 {
        let millis = u32::try_from(now.saturating_duration_since(self.epoch).as_millis()).unwrap_or(u32::MAX);
        millis.saturating_add(1)
    }

    /// Whether a frame showing `states` may be sent at `now`; when not,
    /// when it may. It may not when the places it would make flash more
    /// than `MAX_FLASHES_PER_SECOND` times in a second cover more than
    /// [`LARGE_AREA_DOTS`].
    ///
    /// # Errors
    /// The time at which enough of those places' oldest transitions will
    /// have left the window for the frame to go.
    pub fn check(&self, states: &[State], now: Instant) -> Result<(), Instant> {
        let time = self.time(now);
        let within = |oldest: u32| time.saturating_sub(oldest) <= FLASH_WINDOW_MILLIS;
        // Each place flashing too fast: when it stops being so, and its dots.
        let mut too_fast: Vec<(u32, usize)> = self
            .places
            .iter()
            .zip(states)
            .enumerate()
            .filter_map(|(index, (place, state))| {
                let oldest = place.oldest().filter(|oldest| within(*oldest))?;
                let (_, transition) = place.next(*state);
                let dots = if index.saturating_add(1) == PLACES { SCREEN_DOTS } else { BLOCK_DOTS };
                transition.then_some((oldest.saturating_add(FLASH_WINDOW_MILLIS).saturating_add(1), dots))
            })
            .collect();
        let mut covered = too_fast.iter().fold(0_usize, |total, (_, dots)| total.saturating_add(*dots));
        if covered <= LARGE_AREA_DOTS {
            return Ok(());
        }
        too_fast.sort_unstable();
        let mut free = time;
        for (at, dots) in too_fast {
            if covered <= LARGE_AREA_DOTS {
                break;
            }
            covered = covered.saturating_sub(dots);
            free = at;
        }
        let wait = Duration::from_millis(u64::from(free.saturating_sub(time)));
        Err(now.checked_add(wait).unwrap_or(now))
    }

    /// A frame showing `states` was sent at `now`: each place's history
    /// follows it.
    pub fn record(&mut self, states: &[State], now: Instant) {
        if self.time(now) >= EPOCH_SPAN_MILLIS {
            self.epoch = now;
            for place in &mut self.places {
                place.times = [NO_TRANSITION; MAX_TRANSITIONS_PER_SECOND];
            }
        }
        let time = self.time(now);
        for (place, state) in self.places.iter_mut().zip(states) {
            let (mut next, transition) = place.next(*state);
            if transition {
                next.transition(time);
            }
            *place = next;
        }
    }
}
