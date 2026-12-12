//! Frame handling in the trusted core (`architecture.md` section 10, steps
//! 2, 3 and 6): only frames of pages the interface shows are passed on, a
//! frame identical to the last one sent for its page is never resent, a
//! page's frames are sent at most once a tick on each of its clocks, and
//! each frame sent is encoded in `protocol::frame`'s smallest form,
//! against the last one sent for its page, which the interface holds
//! (decision 61).
//!
//! A page has three clocks (finding F-11, requirement 18.12, REQ-RCH-002
//! of `~/devel/neoteletext-common/RETURN-CHANNEL.md`): its content, the
//! look under the pointer, and the first frame after the viewer's input to
//! it. With one clock the channel's answer waited behind the frame of a
//! pressed look, or of the header's clock, sent a few milliseconds before
//! it; with three, a frame of one kind never waits for a frame of another,
//! and each kind still goes at most once a tick.
//!
//! The frame a decoder last sent of a page is the trusted core's own copy,
//! which a changed rectangle is laid over (animation.md ANIM-5); it is
//! given here by reference, with the rectangle laid, and never copied. Only
//! the rectangles laid since the last frame sent can differ from it, so
//! only they are compared, looked at for the looks asked for, and sent, in
//! the area form, which the interface lays over the frame it holds and
//! draws alone (TODO-6563 item 3). A frame that comes whole, or after one
//! this window did not see, is compared and sent whole.
//!
//! Every frame of a page passes here, whatever drew it, so here too a page
//! is held to at most three large-area flashes in any second
//! ([`crate::flash_meter`], rdm TODO-7276): a frame that would pass that
//! is held as a frame that comes too soon is, the newest kept, until the
//! second allows it.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use interface_core::canvas::{CELL_HEIGHT, CELL_WIDTH, COLUMNS, PageKey, ROWS};
use protocol::frame::{self, PageArea};

use crate::flash_meter::{self, Meter};

/// The least time between two frames of one page on each of its clocks
/// (finding F-11): one tick of the presentation clock, a sixtieth of a
/// second (neoteletext-common's `docs/animation.md` ANIM-1, the engine's
/// `presentation_tick_due_us`). No rendering legitimately changes faster:
/// a decoder composes animation, paints a rule's change and answers input
/// once a tick, and flash is timed in ticks. A decoder sending faster has
/// its frames held, the newest kept, so it cannot fill the interface's
/// queue: at most [`CLOCKS`] frames of a page a tick.
pub const MIN_FRAME_INTERVAL: Duration = Duration::from_micros(neoteletext_core::consts::presentation_tick_due_us(1));

/// The clocks of a page, each letting one frame go a tick: its content,
/// the look under the pointer, and the answer to an input.
pub const CLOCKS: u32 = 3;

/// The cells of a page whose look under the pointer was asked for, a bit
/// a column in a word a row.
type Cells = [u64; ROWS as usize];
// A row's columns fit its word.
const _: () = assert!(COLUMNS as u32 <= u64::BITS);

/// The frame a decoder last sent of a page, as the trusted core holds it:
/// its palette, screen colour and indices, already checked, and the serial
/// numbers of it and of the frame it was made from, by which a window that
/// missed a change knows to compare the whole page. The trusted core gives
/// every change of every page a serial of its own, never reused.
#[derive(Clone, Copy, Debug)]
pub struct Current<'a> {
    /// Red, green and blue of each colour.
    pub palette: &'a [[u8; 3]],
    /// The palette index of the screen around the page.
    pub screen: u8,
    /// One palette index per dot, row by row.
    pub indices: &'a [u8],
    /// The serial of this frame.
    pub serial: u64,
    /// The serial of the frame a changed rectangle was laid over to make
    /// it; of no frame (it came whole), any other.
    pub after: u64,
}

/// A frame sent: its palette, screen colour and indices.
struct Image {
    palette: Vec<[u8; 3]>,
    screen: u8,
    indices: Vec<u8>,
}

/// What a frame changed against the last one sent for its page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// The page itself: its content, its flash, its clock.
    Content,
    /// Only cells whose look under the pointer was asked for: the look,
    /// hovered or pressed, which counts nothing towards the content's
    /// interval (REQ-RCH-002).
    Look,
}

/// A frame sent: its version, the image it showed, what has changed of
/// the decoder's frame since, and when each clock last let a frame go.
struct Sent {
    version: u32,
    image: Image,
    /// The only dots of the decoder's frame that may differ from `image`:
    /// the union of the rectangles laid since it was sent, none when none
    /// were.
    pending: Option<PageArea>,
    /// The serial of the decoder's frame last seen.
    seen: u64,
    /// The last frame of the page's content.
    at: Instant,
    /// The last frame of only the look under the pointer.
    look_at: Option<Instant>,
    /// The last frame the input's clock let go.
    input_at: Option<Instant>,
}

impl Sent {
    /// When the clock of frames of `kind` last let one go; never, for a
    /// page's first look.
    fn clock(&self, kind: Kind) -> Option<Instant> {
        match kind {
            Kind::Content => Some(self.at),
            Kind::Look => self.look_at,
        }
    }
}

/// A frame held until a clock lets it go: the decoder's frame as it then
/// stands, which the trusted core holds.
struct Held {
    kind: Kind,
    /// It came after an input to its page that no frame has answered, so
    /// the input's clock may let it go.
    after_input: bool,
    /// It would have made a large area of the page flash too fast: no
    /// clock lets it go before this (TODO-7276).
    not_before: Option<Instant>,
}

/// The frames sent of each visible page, and which of them hold a newer
/// frame that came too soon after the last.
#[derive(Default)]
pub struct Frames {
    visible: Vec<PageKey>,
    /// The frame last sent for each visible page.
    sent: BTreeMap<PageKey, Sent>,
    /// The pages whose newest frame came too soon on its clocks.
    held: BTreeMap<PageKey, Held>,
    /// The visible pages the viewer gave input to that no frame has
    /// answered yet.
    inputs: BTreeSet<PageKey>,
    /// The cells of each visible page whose look was asked for: a frame
    /// that changes nothing else is the look's.
    looks: BTreeMap<PageKey, Cells>,
    /// How each visible page's places have flashed in the frames sent.
    meters: BTreeMap<PageKey, Meter>,
}

/// Whether a clock that last let a frame go at `at`, or never, lets one go
/// at `now`.
fn open(at: Option<Instant>, now: Instant) -> bool {
    at.is_none_or(|at| now.saturating_duration_since(at) >= MIN_FRAME_INTERVAL)
}

/// When a clock that last let a frame go at `at` lets the next go; at
/// `since`, already past, when it never has.
fn opens(at: Option<Instant>, since: Instant) -> Option<Instant> {
    at.map_or(Some(since), |at| at.checked_add(MIN_FRAME_INTERVAL))
}

/// Whether `one` and `other`, whole pages, are the same within `area`.
fn same_within(one: &[u8], other: &[u8], area: PageArea) -> bool {
    if area.whole() {
        return one == other;
    }
    (0..usize::from(area.height)).all(|row| area.row(row).is_some_and(|range| one.get(range.clone()) == other.get(range)))
}

impl Frames {
    /// Records the pages now visible.
    pub fn set_visible(&mut self, visible: Vec<PageKey>) {
        // The interface drops images of pages it stops showing, so a page
        // shown again must be sent again, whole.
        self.sent.retain(|key, _| visible.contains(key));
        self.held.retain(|key, _| visible.contains(key));
        self.inputs.retain(|key| visible.contains(key));
        self.looks.retain(|key, _| visible.contains(key));
        self.meters.retain(|key, _| visible.contains(key));
        self.visible = visible;
    }

    /// The viewer's input went to the channel of `key`, the page open: the
    /// next frame of the page is its answer, which the content's clock
    /// does not hold (REQ-RCH-002). A frame held before the input is not
    /// an answer and keeps its clock.
    pub fn input(&mut self, key: PageKey) {
        if self.visible.contains(&key) {
            self.inputs.insert(key);
        }
    }

    /// The decoder of `key`'s channel was told to draw the look under the
    /// pointer on `area`, or on none: a frame that changes only cells of
    /// the looks asked for is the look's. The cells are kept while the
    /// page is visible, so a look's frame that comes after the next look
    /// is asked for is still the look's; a change of content that falls
    /// only within them is then paced as a look, still once a tick.
    #[cfg(feature = "links")]
    pub fn looked(&mut self, key: PageKey, area: Option<interface_core::links::Area>) {
        let (Some(area), true) = (area, self.visible.contains(&key)) else { return };
        let cells = self.looks.entry(key).or_insert([0; ROWS as usize]);
        for (row, word) in (0..u8::MAX).zip(cells.iter_mut()) {
            for column in (0..u8::MAX).take(usize::from(COLUMNS)) {
                if area.contains(column, row) {
                    *word |= 1_u64.checked_shl(u32::from(column)).unwrap_or(0);
                }
            }
        }
    }

    /// The frame to send now, when one should be: a visible page's frame
    /// that changed, unless its clock let one go within
    /// [`MIN_FRAME_INTERVAL`], when it is held, replacing any held before,
    /// until [`Frames::due`]. `current` is the decoder's frame as the
    /// trusted core now holds it, already checked by the protocol reader,
    /// and `area` the rectangle laid over it to make it, none when it came
    /// whole: only the rectangles laid since the last frame sent are
    /// compared, so an unchanged rectangle costs its own comparison and
    /// nothing else.
    pub fn accept(&mut self, key: PageKey, current: Current<'_>, area: Option<PageArea>, now: Instant) -> Option<(u32, Vec<u8>)> {
        if !self.visible.contains(&key) {
            return None;
        }
        self.held.remove(&key);
        let Some(last) = self.sent.get_mut(&key) else {
            let states = flash_meter::states(current.palette, current.screen, current.indices);
            return self.send(key, current, &states, Kind::Content, false, now);
        };
        // A rectangle laid over the frame this window saw last; anything
        // else may have changed the whole page.
        let area = area.filter(|area| area.fits() && last.seen == current.after).unwrap_or(PageArea::WHOLE);
        last.seen = current.serial;
        let pending = last.pending.map_or(area, |pending| pending.union(area));
        last.pending = Some(pending);
        if last.image.palette == current.palette && last.image.screen == current.screen && same_within(&last.image.indices, current.indices, pending) {
            // The page is back to what was sent: nothing held is wanted.
            last.pending = None;
            return None;
        }
        let last = self.sent.get(&key)?;
        let kind = self.kind(key, &last.image, current, pending);
        let after_input = self.inputs.contains(&key);
        let by_own = open(last.clock(kind), now);
        let by_input = !by_own && after_input && open(last.input_at, now);
        if !by_own && !by_input {
            self.held.insert(key, Held { kind, after_input, not_before: None });
            return None;
        }
        let states = flash_meter::states(current.palette, current.screen, current.indices);
        if let Err(until) = self.flashing(key, &states, now) {
            self.held.insert(key, Held { kind, after_input, not_before: Some(until) });
            return None;
        }
        self.send(key, current, &states, kind, by_input, now)
    }

    /// Whether a frame of `key` showing `states` may go at `now` by the
    /// flash bound; when not, when it may.
    fn flashing(&self, key: PageKey, states: &[flash_meter::State], now: Instant) -> Result<(), Instant> {
        self.meters.get(&key).map_or(Ok(()), |meter| meter.check(states, now))
    }

    /// What `current` changed against `last`, the last frame sent for
    /// `key`, which differ only within `area`.
    fn kind(&self, key: PageKey, last: &Image, current: Current<'_>, area: PageArea) -> Kind {
        let Some(cells) = self.looks.get(&key) else { return Kind::Content };
        if last.palette != current.palette || last.screen != current.screen || last.indices.len() != current.indices.len() {
            return Kind::Content;
        }
        let (cell_width, cell_height) = (usize::from(CELL_WIDTH), usize::from(CELL_HEIGHT));
        let looked = |x: usize, y: usize| {
            let row = y.checked_div(cell_height);
            let column = x.checked_div(cell_width);
            let bit = column.and_then(|column| u32::try_from(column).ok()).and_then(|column| 1_u64.checked_shl(column)).unwrap_or(0);
            row.and_then(|row| cells.get(row)).is_some_and(|word| word & bit != 0)
        };
        let only_looks = (0..usize::from(area.height)).all(|row| {
            let Some(range) = area.row(row) else { return false };
            let (Some(before), Some(after)) = (last.indices.get(range.clone()), current.indices.get(range)) else { return false };
            let y = usize::from(area.y).saturating_add(row);
            before == after
                || before.iter().zip(after).enumerate().all(|(column, (was, now))| was == now || looked(usize::from(area.x).saturating_add(column), y))
        });
        if only_looks { Kind::Look } else { Kind::Content }
    }

    /// When the first held frame falls due.
    #[must_use]
    pub fn next_due(&self) -> Option<Instant> {
        self.held.iter().filter_map(|(key, held)| self.due_at(*key, held)).min()
    }

    /// When the frame held for `key` may go: on its kind's clock, or on the
    /// input's when it answers one.
    fn due_at(&self, key: PageKey, held: &Held) -> Option<Instant> {
        let sent = self.sent.get(&key)?;
        let own = opens(sent.clock(held.kind), sent.at);
        let by_input = (held.after_input && self.inputs.contains(&key)).then(|| opens(sent.input_at, sent.at)).flatten();
        let clock = own.into_iter().chain(by_input).min();
        clock.map(|at| held.not_before.map_or(at, |not_before| at.max(not_before)))
    }

    /// The held frames whose interval has passed, each with its page and
    /// version, encoded against the last frame sent for its page. `current`
    /// gives the decoder's frame of a page as the trusted core now holds
    /// it: what was held is that frame, as it stood at its last
    /// [`Frames::accept`]. A page with none is no longer held.
    pub fn due<'a>(&mut self, now: Instant, current: impl Fn(PageKey) -> Option<Current<'a>>) -> Vec<(PageKey, u32, Vec<u8>)> {
        let due: Vec<PageKey> = self.held.iter().filter(|(key, held)| self.due_at(**key, held).is_none_or(|at| at <= now)).map(|(key, _)| *key).collect();
        let mut sent = Vec::new();
        for key in due {
            let Some(held) = self.held.remove(&key) else { continue };
            let Some(image) = current(key) else { continue };
            let states = flash_meter::states(image.palette, image.screen, image.indices);
            if let Err(until) = self.flashing(key, &states, now) {
                self.held.insert(key, Held { not_before: Some(until), ..held });
                continue;
            }
            let by_input = self.sent.get(&key).is_some_and(|last| !open(last.clock(held.kind), now));
            if let Some((version, encoded)) = self.send(key, image, &states, held.kind, by_input, now) {
                sent.push((key, version, encoded));
            }
        }
        sent
    }

    /// Sends `current`, whose places are in `states`, as `key`'s next
    /// frame, of `kind`, let go by the input's clock when `by_input`: in
    /// the area form when only a rectangle of it changed since the last
    /// frame sent, in the same colours, else whole against the last.
    fn send(&mut self, key: PageKey, current: Current<'_>, states: &[flash_meter::State], kind: Kind, by_input: bool, now: Instant) -> Option<(u32, Vec<u8>)> {
        let last = self.sent.get(&key);
        let version = last.map_or(0, |last| last.version.wrapping_add(1));
        // The rectangle that alone changed, when the colours did not.
        // A change of the decoder's frame this window was not told of (a
        // frame due after one it missed) may lie anywhere: whole.
        let area = last
            .filter(|last| last.seen == current.serial && last.image.palette == current.palette && last.image.screen == current.screen)
            .and_then(|last| last.pending)
            .filter(|area| !area.whole());
        let against = last.map(|last| (last.version, last.image.indices.as_slice()));
        let encoded = match (area, against) {
            (Some(area), Some((base, _))) => frame::encode_area(current.palette, current.screen, current.indices, area, base),
            _ => None,
        };
        let encoded = match encoded {
            Some(encoded) => encoded,
            None => frame::encode(current.palette, current.screen, current.indices, against)?,
        };
        let (mut at, mut look_at, mut input_at) = last.map_or((now, None, None), |last| (last.at, last.look_at, last.input_at));
        if by_input {
            input_at = Some(now);
        } else {
            match kind {
                Kind::Content => at = now,
                Kind::Look => look_at = Some(now),
            }
        }
        // A look's frame is not the answer: the input stays unanswered
        // until a frame of content goes.
        if kind == Kind::Content || by_input {
            self.inputs.remove(&key);
        }
        // The frame sent becomes the one the next is compared with: only
        // its changed rectangle is copied, in place.
        let image = match (self.sent.remove(&key), area) {
            (Some(mut sent), Some(area)) => {
                for row in 0..usize::from(area.height) {
                    let Some(range) = area.row(row) else { continue };
                    if let (Some(place), Some(line)) = (sent.image.indices.get_mut(range.clone()), current.indices.get(range)) {
                        place.copy_from_slice(line);
                    }
                }
                sent.image
            }
            (Some(mut sent), None) => {
                sent.image.palette.clear();
                sent.image.palette.extend_from_slice(current.palette);
                sent.image.screen = current.screen;
                sent.image.indices.clear();
                sent.image.indices.extend_from_slice(current.indices);
                sent.image
            }
            (None, _) => Image { palette: current.palette.to_vec(), screen: current.screen, indices: current.indices.to_vec() },
        };
        self.sent.insert(key, Sent { version, image, pending: None, seen: current.serial, at, look_at, input_at });
        match self.meters.get_mut(&key) {
            Some(meter) => meter.record(states, now),
            None => {
                self.meters.insert(key, Meter::new(states, now));
            }
        }
        Some((version, encoded))
    }
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, reason = "a test's clock and counts")]
mod tests {
    use super::*;
    use interface_core::canvas::{PAGE_HEIGHT, PAGE_WIDTH};

    /// A decoder's last frame as the core holds it: palette, screen
    /// colour, dots, its serial and the serial it was laid after.
    type Decoded = (Vec<[u8; 3]>, u8, Vec<u8>, u64, u64);

    /// The trusted core's side of a test: the frame each decoder last sent
    /// of each page, as the core holds it, with its serial, and the
    /// window's frames given it as the core gives them.
    #[derive(Default)]
    struct Harness {
        frames: Frames,
        decoded: BTreeMap<PageKey, Decoded>,
        serial: u64,
    }

    impl Harness {
        fn current(decoded: &BTreeMap<PageKey, Decoded>, key: PageKey) -> Option<Current<'_>> {
            decoded.get(&key).map(|(palette, screen, indices, serial, after)| Current { palette, screen: *screen, indices, serial: *serial, after: *after })
        }

        fn set_visible(&mut self, visible: Vec<PageKey>) {
            self.frames.set_visible(visible);
        }

        fn input(&mut self, key: PageKey) {
            self.frames.input(key);
        }

        #[cfg(feature = "links")]
        fn looked(&mut self, key: PageKey, area: Option<interface_core::links::Area>) {
            self.frames.looked(key, area);
        }

        fn next_due(&self) -> Option<Instant> {
            self.frames.next_due()
        }

        /// A whole frame from the decoder.
        fn accept(&mut self, key: PageKey, palette: Vec<[u8; 3]>, screen: u8, indices: Vec<u8>, now: Instant) -> Option<(u32, Vec<u8>)> {
            self.serial += 1;
            self.decoded.insert(key, (palette, screen, indices, self.serial, 0));
            self.frames.accept(key, Self::current(&self.decoded, key)?, None, now)
        }

        /// A changed rectangle from the decoder, laid over its last frame;
        /// `missed` changes made in between that this window never saw.
        fn accept_area(&mut self, key: PageKey, area: PageArea, index: u8, missed: u64, now: Instant) -> Option<(u32, Vec<u8>)> {
            let held = self.decoded.get_mut(&key)?;
            for row in 0..usize::from(area.height) {
                held.2[area.row(row).unwrap()].fill(index);
            }
            // A change missed was made from the frame seen, and this one
            // from it.
            self.serial += 1 + missed;
            held.4 = held.3 + missed;
            held.3 = self.serial;
            self.frames.accept(key, Self::current(&self.decoded, key)?, Some(area), now)
        }

        /// A dot of the decoder's frame changed where this window does not
        /// hear of it.
        fn change_unseen(&mut self, key: PageKey, dot: usize, index: u8) {
            self.decoded.get_mut(&key).unwrap().2[dot] = index;
        }

        fn due(&mut self, now: Instant) -> Vec<(PageKey, u32, Vec<u8>)> {
            let decoded = &self.decoded;
            self.frames.due(now, |key| Self::current(decoded, key))
        }
    }

    const KEY: PageKey = PageKey { channel: 1, page: 0x100 };
    const DOTS: usize = PAGE_WIDTH as usize * PAGE_HEIGHT as usize;
    /// Past every interval.
    const LATER: Duration = Duration::from_secs(1);

    fn page(fill: u8) -> (Vec<[u8; 3]>, Vec<u8>) {
        (vec![[0, 0, 0], [255, 255, 255]], vec![fill; DOTS])
    }

    /// A clock for a test: each reading a second after the one before.
    struct Clock(Instant);

    impl Clock {
        fn new() -> Self {
            Self(Instant::now())
        }

        fn next(&mut self) -> Instant {
            self.0 += LATER;
            self.0
        }
    }

    /// The interface's side: reads each image against the one it holds.
    fn read(image: &[u8], held: Option<(u32, &[u8])>) -> Vec<u8> {
        frame::decode(image, held).unwrap().indices
    }

    #[test]
    fn only_visible_and_changed_frames_are_sent() {
        let mut frames = Harness::default();
        let mut clock = Clock::new();
        let (palette, black) = page(0);
        assert!(frames.accept(KEY, palette.clone(), 0, black.clone(), clock.next()).is_none(), "not visible");
        frames.set_visible(vec![KEY]);
        assert_eq!(frames.accept(KEY, palette.clone(), 0, black.clone(), clock.next()).map(|(version, _)| version), Some(0));
        assert!(frames.accept(KEY, palette.clone(), 0, black, clock.next()).is_none(), "unchanged");
        let (_, white) = page(1);
        assert_eq!(frames.accept(KEY, palette.clone(), 0, white.clone(), clock.next()).map(|(version, _)| version), Some(1), "flash changed it");
        let other = vec![[0, 0, 0], [255, 0, 0]];
        assert_eq!(frames.accept(KEY, other, 0, white, clock.next()).map(|(version, _)| version), Some(2), "a new palette changed it");
    }

    #[test]
    fn a_page_shown_again_is_sent_again() {
        let mut frames = Harness::default();
        let mut clock = Clock::new();
        let (palette, black) = page(0);
        frames.set_visible(vec![KEY]);
        assert!(frames.accept(KEY, palette.clone(), 0, black.clone(), clock.next()).is_some());
        frames.set_visible(Vec::new());
        frames.set_visible(vec![KEY]);
        let (_, image) = frames.accept(KEY, palette, 0, black, clock.next()).unwrap();
        assert_eq!(frame::base(&image), None, "whole, as the interface dropped it");
    }

    /// Decision 61: the first frame of a page stands alone; the next is
    /// sent as its changes against the first, which the interface holds,
    /// and a new screen colour is a new frame.
    #[test]
    fn a_frame_is_sent_as_its_changes_against_the_last() {
        let mut frames = Harness::default();
        let mut clock = Clock::new();
        frames.set_visible(vec![KEY]);
        let (palette, black) = page(0);
        let (version, first) = frames.accept(KEY, palette.clone(), 0, black.clone(), clock.next()).unwrap();
        assert_eq!(frame::base(&first), None);
        assert_eq!(read(&first, None), black);
        let mut flashed = black.clone();
        flashed[100..140].fill(1);
        let (next, image) = frames.accept(KEY, palette.clone(), 0, flashed.clone(), clock.next()).unwrap();
        assert_eq!(frame::base(&image), Some(version));
        assert!(image.len() < 128, "forty changed dots: {} bytes", image.len());
        assert_eq!(read(&image, Some((version, &black))), flashed);
        let (_, screen) = frames.accept(KEY, palette, 1, flashed.clone(), clock.next()).unwrap();
        assert_eq!(frame::decode(&screen, Some((next, &flashed))).unwrap().screen, 1);
    }

    /// Finding F-11: a decoder alternating two images for one visible page
    /// a thousand times a second, for a second, gets at most one frame a
    /// field through, the newest held frame sent when its interval is up,
    /// and the last image is the one the interface ends with. The images
    /// differ in one cell, too small an area for the flash bound
    /// (TODO-7276), which a whole page alternating would meet first.
    #[test]
    fn a_page_s_frames_are_sent_at_most_once_a_field() {
        const SENDS: u32 = 1_000;
        const SPACING: Duration = Duration::from_millis(1);
        let mut frames = Harness::default();
        frames.set_visible(vec![KEY]);
        let (palette, black) = page(0);
        let white = painted(&black, 20, 10, 1);
        let start = Instant::now();
        let mut sent = 0_u32;
        let mut last = None;
        for step in 0..SENDS {
            let now = start + SPACING * step;
            let image = if step % 2 == 0 { black.clone() } else { white.clone() };
            if let Some((version, _)) = frames.accept(KEY, palette.clone(), 0, image, now) {
                last = Some(version);
                sent += 1;
            }
            if frames.next_due().is_some_and(|due| due <= now) {
                for (key, version, _) in frames.due(now) {
                    assert_eq!(key, KEY);
                    last = Some(version);
                    sent += 1;
                }
            }
        }
        let end = start + SPACING * SENDS + MIN_FRAME_INTERVAL;
        for (_, version, _) in frames.due(end) {
            last = Some(version);
            sent += 1;
        }
        let most = (SPACING * SENDS).as_micros().div_ceil(MIN_FRAME_INTERVAL.as_micros()) + 1;
        assert!(u128::from(sent) <= most, "{sent} frames for one page in a second; at most {most}");
        assert!(sent > 1, "frames still go through");
        assert_eq!(last, Some(sent - 1), "every frame sent was the next version");
        assert_eq!(frames.next_due(), None, "the newest held frame was sent, and none waits");
    }

    /// A millisecond: how soon the channel's answer follows an input on
    /// the local server (`RETURN-CHANNEL.md` section 2.1).
    const MILLISECOND: Duration = Duration::from_millis(1);

    /// `image` with the cell at `column`, `row` filled with `index`.
    fn painted(image: &[u8], column: usize, row: usize, index: u8) -> Vec<u8> {
        let mut painted = image.to_vec();
        let (width, cell_width, cell_height) = (usize::from(PAGE_WIDTH), usize::from(CELL_WIDTH), usize::from(CELL_HEIGHT));
        for line in row * cell_height..(row + 1) * cell_height {
            painted[line * width + column * cell_width..line * width + (column + 1) * cell_width].fill(index);
        }
        painted
    }

    /// A button of four cells on row 20, as a control would be.
    #[cfg(feature = "links")]
    const BUTTON: interface_core::links::Area = interface_core::links::Area { row: 20, column: 2, width: 4, height: 1 };

    /// REQ-RCH-002: a click on a control, its pressed look drawn, then the
    /// channel's answer within a millisecond: the look and the answer are
    /// each sent at once. With one clock the look's frame held the answer
    /// for a field.
    #[cfg(feature = "links")]
    #[test]
    fn a_click_on_a_control_its_look_then_the_answer_goes_at_once() {
        let mut frames = Harness::default();
        frames.set_visible(vec![KEY]);
        let (palette, black) = page(0);
        let start = Instant::now();
        assert!(frames.accept(KEY, palette.clone(), 0, black.clone(), start).is_some());
        // The press: its look asked for, and the click sent to the channel.
        let pressed_at = start + LATER;
        frames.looked(KEY, Some(BUTTON));
        frames.input(KEY);
        let pressed = painted(&black, 3, 20, 1);
        assert!(frames.accept(KEY, palette.clone(), 0, pressed.clone(), pressed_at).is_some(), "the pressed look goes at once");
        // The channel's answer, a line of text elsewhere on the page.
        let answer = painted(&pressed, 10, 5, 1);
        assert!(frames.accept(KEY, palette, 0, answer, pressed_at + MILLISECOND).is_some(), "the answer goes at once, not a tick after the look");
        assert_eq!(frames.next_due(), None, "nothing held");
    }

    /// REQ-RCH-002: the first frame after an input is not held by the
    /// content's clock, here the header's clock drawn five milliseconds
    /// before the key; the frame after it is.
    #[test]
    fn the_first_frame_after_an_input_is_not_held() {
        let mut frames = Harness::default();
        frames.set_visible(vec![KEY]);
        let (palette, black) = page(0);
        let start = Instant::now();
        assert!(frames.accept(KEY, palette.clone(), 0, black.clone(), start).is_some());
        let ticked_at = start + LATER;
        let ticked = painted(&black, 39, 0, 1);
        assert!(frames.accept(KEY, palette.clone(), 0, ticked.clone(), ticked_at).is_some(), "the header's clock");
        let typed_at = ticked_at + 5 * MILLISECOND;
        frames.input(KEY);
        let answer = painted(&ticked, 1, 5, 1);
        assert!(frames.accept(KEY, palette.clone(), 0, answer.clone(), typed_at + MILLISECOND).is_some(), "the answer goes at once");
        // A frame no input asked for is held by the content's clock.
        let flashed = painted(&answer, 20, 10, 1);
        assert!(frames.accept(KEY, palette, 0, flashed, typed_at + 2 * MILLISECOND).is_none(), "held");
        assert_eq!(frames.next_due(), Some(ticked_at + MIN_FRAME_INTERVAL), "on the content's clock");
        assert_eq!(frames.due(ticked_at + MIN_FRAME_INTERVAL).len(), 1);
    }

    /// A frame held before an input is not its answer: the input does not
    /// let it go early, and the answer that replaces it goes at once.
    #[test]
    fn a_frame_held_before_an_input_keeps_its_clock() {
        let mut frames = Harness::default();
        frames.set_visible(vec![KEY]);
        let (palette, black) = page(0);
        let start = Instant::now();
        assert!(frames.accept(KEY, palette.clone(), 0, black.clone(), start).is_some());
        let ticked = painted(&black, 39, 0, 1);
        assert!(frames.accept(KEY, palette.clone(), 0, ticked.clone(), start + 5 * MILLISECOND).is_none(), "held");
        frames.input(KEY);
        assert_eq!(frames.next_due(), Some(start + MIN_FRAME_INTERVAL), "the input does not hurry it");
        assert_eq!(frames.due(start + 6 * MILLISECOND), Vec::new(), "not yet due");
        let answer = painted(&ticked, 1, 5, 1);
        assert!(frames.accept(KEY, palette, 0, answer, start + 7 * MILLISECOND).is_some(), "the answer, with the tick, goes at once");
        assert_eq!(frames.next_due(), None);
    }

    /// Finding F-11 with every clock in use: a decoder alternating images
    /// a thousand times a second, some changing only the looked cells and
    /// some the content, while the interface asks for a look and sends an
    /// input every millisecond, gets at most [`CLOCKS`] frames of the page
    /// through in any field, and the interface ends with the last image.
    #[cfg(feature = "links")]
    #[test]
    fn inputs_and_looks_keep_a_page_to_its_clocks() {
        const SENDS: u32 = 1_000;
        const SPACING: Duration = Duration::from_millis(1);
        let mut frames = Harness::default();
        frames.set_visible(vec![KEY]);
        let (palette, black) = page(0);
        let images = [painted(&black, 3, 20, 1), painted(&black, 10, 5, 1), painted(&black, 4, 20, 1), painted(&black, 11, 6, 1)];
        let start = Instant::now();
        let mut times = Vec::new();
        let mut last = None;
        assert!(frames.accept(KEY, palette.clone(), 0, black, start).is_some());
        for step in 1..=SENDS {
            let now = start + SPACING * step;
            frames.looked(KEY, Some(BUTTON));
            frames.input(KEY);
            let image = images[usize::try_from(step).unwrap() % images.len()].clone();
            let mut sent: Vec<u32> = frames.accept(KEY, palette.clone(), 0, image, now).map(|(version, _)| version).into_iter().collect();
            if frames.next_due().is_some_and(|due| due <= now) {
                sent.extend(frames.due(now).into_iter().map(|(_, version, _)| version));
            }
            for version in sent {
                times.push(now);
                last = Some(version);
            }
        }
        let end = start + SPACING * SENDS + MIN_FRAME_INTERVAL;
        for (_, version, _) in frames.due(end) {
            times.push(end);
            last = Some(version);
        }
        let clocks = usize::try_from(CLOCKS).unwrap();
        for (index, &at) in times.iter().enumerate() {
            let within = times[index..].iter().take_while(|&&later| later < at + MIN_FRAME_INTERVAL).count();
            assert!(within <= clocks, "{within} frames in the field from {:?}", at - start);
        }
        assert!(times.len() > clocks, "frames still go through: {}", times.len());
        assert_eq!(last, u32::try_from(times.len()).ok(), "every frame sent was the next version");
        assert_eq!(frames.next_due(), None, "the newest held frame was sent, and none waits");
    }

    /// The cell at `column`, `row` as an area of dots.
    fn cell(column: u16, row: u16) -> PageArea {
        PageArea { x: column * CELL_WIDTH, y: row * CELL_HEIGHT, width: CELL_WIDTH, height: CELL_HEIGHT }
    }

    /// TODO-6563 item 3: a rectangle the decoder changed is sent to the
    /// interface as that rectangle alone, in the area form against the
    /// frame it holds, which it lays it over to make the whole page; a
    /// rectangle laid as it was sends nothing.
    #[test]
    fn a_changed_rectangle_is_sent_as_its_area() {
        let mut frames = Harness::default();
        let mut clock = Clock::new();
        frames.set_visible(vec![KEY]);
        let (palette, black) = page(0);
        let (first, image) = frames.accept(KEY, palette.clone(), 0, black.clone(), clock.next()).unwrap();
        let held = read(&image, None);
        let (version, image) = frames.accept_area(KEY, cell(20, 10), 1, 0, clock.next()).unwrap();
        assert_eq!(frame::base(&image), Some(first), "against the frame the interface holds");
        assert!(image.len() < 64, "one cell is a few bytes: {}", image.len());
        let mut held_area = held.clone();
        let read_area = frame::decode_into(&image, Some(frame::Held { version: first, colours: Some(palette.len()) }), &mut held_area).unwrap();
        assert_eq!(read_area.area, Some(cell(20, 10)), "the interface is told the area to draw again");
        assert_eq!(held_area, painted(&black, 20, 10, 1), "and the page it makes is the decoder's");
        assert_eq!(frames.accept_area(KEY, cell(20, 10), 1, 0, clock.next()), None, "the same cell again: nothing new");
        let (_, again) = frames.accept_area(KEY, cell(3, 4), 1, 0, clock.next()).unwrap();
        assert_eq!(frame::base(&again), Some(version));
        assert_eq!(read(&again, Some((version, &held_area))), painted(&painted(&black, 20, 10, 1), 3, 4, 1));
    }

    /// TODO-6563 item 3: rectangles that come too soon are held, and the
    /// frame that then falls due carries all of them, as the union of
    /// their areas, so the interface ends with the decoder's page.
    #[test]
    fn rectangles_held_go_together() {
        let mut frames = Harness::default();
        frames.set_visible(vec![KEY]);
        let (palette, black) = page(0);
        let start = Instant::now();
        let (version, _) = frames.accept(KEY, palette, 0, black.clone(), start).unwrap();
        assert!(frames.accept_area(KEY, cell(1, 1), 1, 0, start + MILLISECOND).is_none(), "held");
        assert!(frames.accept_area(KEY, cell(30, 20), 1, 0, start + 2 * MILLISECOND).is_none(), "held");
        let due = frames.due(start + MIN_FRAME_INTERVAL);
        assert_eq!(due.len(), 1);
        let (_, next, image) = &due[0];
        assert_eq!(*next, version + 1);
        assert_eq!(frame::base(image), Some(version));
        assert_eq!(read(image, Some((version, &black))), painted(&painted(&black, 1, 1, 1), 30, 20, 1), "both cells");
    }

    /// TODO-6563 item 3: a window that missed a change of the decoder's
    /// frame, as one set aside while its channel's frames went elsewhere,
    /// compares the whole page, so what it never saw is sent too.
    #[test]
    fn a_change_this_window_missed_is_compared_whole() {
        let mut frames = Harness::default();
        let mut clock = Clock::new();
        frames.set_visible(vec![KEY]);
        let (palette, black) = page(0);
        let (version, _) = frames.accept(KEY, palette, 0, black.clone(), clock.next()).unwrap();
        frames.change_unseen(KEY, 0, 1);
        let (_, image) = frames.accept_area(KEY, cell(20, 10), 1, 1, clock.next()).unwrap();
        let mut expected = painted(&black, 20, 10, 1);
        expected[0] = 1;
        assert_eq!(read(&image, Some((version, &black))), expected, "the dot outside the rectangle is sent");
    }
}
