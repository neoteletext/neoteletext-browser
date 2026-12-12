//! The rates the decoder holds over a script host's batches, as the
//! authority (the script API's specification section 10.5; TODO-7293 step
//! 5): the script host holds each itself and tells the author at the
//! call, but "a host that has been subverted cannot be relied on to
//! count", so a batch that passes one here is never applied, and its
//! script host is failed. The two exceptions are the output rate,
//! `MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND`, and the NAPLPS drawing meter
//! below: a batch either has no room for is held, and no step asked,
//! until it has (REQ-7744, DEC-8021), so that the scripts are slowed and
//! the bound still holds; only a batch larger than a second's output
//! fails.
//!
//! Each rate is counted over any [`SECOND_TICKS`] consecutive ticks of
//! the page's clock, the tick being the one the batch's step was asked
//! at. Ticks only rise, and a paused page's do not move, so a pause
//! neither spends nor restores a budget.
//!
//! The NAPLPS a script appends is held to the renderer's own work, not to
//! its bytes (DEC-8009 item 2): a meter of drawing work, earned by the
//! ticks of the page's clock at [`NAPLPS_DRAWING_WORK_PER_SECOND`] and spent by
//! the work the renderer did drawing the open page's stream, which the
//! decoder reads from the renderer after each batch and before the next
//! ([`Rates::drawn`]). A batch that appends NAPLPS while the meter has
//! nothing in hand waits until it has ([`Rates::naplps_fits`]); counted
//! without that wait it passes the rate.

use std::collections::VecDeque;

use neoteletext_core::consts::COLOUR_MAP_ENTRIES;
use protocol::script::Batch;
use protocol::script::batch::TeletextSettings;

use super::limits::{
    MAX_COLOUR_SETS_PER_SECOND, MAX_NAVIGATIONS_PER_SECOND, MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND, NAPLPS_DRAWING_WORK_HELD, NAPLPS_DRAWING_WORK_PER_SECOND,
    NAPLPS_REPAINT_TICKS, SECOND_TICKS,
};
use crate::work_meter::Meter;

/// The bytes a teletext row takes in a batch: its number and its codes.
const ROW_BYTES: usize = 1 + neoteletext_core::consts::COLUMNS;
/// The bytes of a triplet in a batch: address, mode and data.
const TRIPLET_BYTES: usize = 3;
/// The bytes of a colour in a batch: its entry and its 12 bits.
const COLOUR_BYTES: usize = 3;
/// The bytes of the settings outside their colours: the default screen
/// and row colours, substitution and the re-mapping, then the side
/// panels' presence and four fields.
const SETTINGS_BYTES: usize = 4 + 5;
/// The bytes of a sprite outside its frames, and of each frame: the
/// engine's SPRITES record's.
const SPRITE_BYTES: usize = 10;
const FRAME_BYTES: usize = 2;
/// The bytes of a NAPLPS object outside its frames and its label: the
/// engine's `NAPLPS_OBJECTS` record's fixed fields.
const NAPLPS_OBJECT_BYTES: usize = 24;

/// An amount counted over the last second of ticks.
#[derive(Debug, Default)]
struct Window {
    /// The amounts added, by tick, oldest first; never more than a second
    /// of ticks.
    added: VecDeque<(u64, usize)>,
    total: usize,
}

impl Window {
    /// Forgets what was added a second or more before `tick`.
    fn forget(&mut self, tick: u64) {
        while let Some(&(at, amount)) = self.added.front() {
            if at.saturating_add(SECOND_TICKS) > tick {
                break;
            }
            self.total = self.total.saturating_sub(amount);
            self.added.pop_front();
        }
    }

    /// Adds `amount` at `tick` and gives the second's total. One entry a
    /// tick, so the window never holds more than a second's entries.
    fn add(&mut self, tick: u64, amount: usize) -> usize {
        self.forget(tick);
        if amount > 0 {
            match self.added.back_mut() {
                Some((at, held)) if *at == tick => *held = held.saturating_add(amount),
                _ => self.added.push_back((tick, amount)),
            }
            self.total = self.total.saturating_add(amount);
        }
        self.total
    }
}

/// Microseconds in a second: the drawing meter earns by the decoder's
/// clock, which the page's ticks are turned into.
const MICROSECONDS_PER_SECOND: u64 = 1_000_000;

/// Which stream of which sub-page the renderer drew, by page, sub-code
/// and generation: one terminal's, whose work only rises.
pub type Drawn = (u16, u16, u16);

/// The meter of the renderer's drawing work a channel's scripts cause,
/// and the work of the open page's stream as it was last read.
#[derive(Debug)]
struct Drawing {
    meter: Meter,
    /// The stream last read and the work its terminal had done then.
    seen: Option<(Drawn, u64)>,
    /// The latest tick the meter earned by.
    earned: u64,
}

impl Default for Drawing {
    fn default() -> Self {
        Self { meter: Meter::new(NAPLPS_DRAWING_WORK_HELD, NAPLPS_DRAWING_WORK_PER_SECOND), seen: None, earned: 0 }
    }
}

/// Which rate a batch passed: the bound's name, as the specification's
/// section 10.6 gives it, for the developer log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Passed(pub &'static str);

/// The rates of one channel's scripts.
#[derive(Debug, Default)]
pub struct Rates {
    output: Window,
    drawing: Drawing,
    navigations: Window,
    /// The tick of the last new generation of the page's NAPLPS picture.
    generation: Option<u64>,
    /// Each Colour Map entry's value as last set, and the ticks it was
    /// changed at within the last second: all 32, since a page redefines
    /// CLUTs 0 and 1 by X/28/4 as well as CLUTs 2 and 3 (EN 300 706
    /// clause 12.4).
    colours: [(Option<u16>, Window); COLOUR_MAP_ENTRIES],
}

/// The bytes of renderer output `batch` carries, of every kind (section
/// 10.5: "renderer output of every kind"): what each drawing section
/// takes on the link, give or take its counts.
#[must_use]
pub fn output_bytes(batch: &Batch) -> usize {
    let rows = batch.teletext_rows.as_ref().map_or(0, |rows| rows.len().saturating_mul(ROW_BYTES));
    let enhancement = batch.teletext_enhancement.as_ref().map_or(0, |triplets| triplets.len().saturating_mul(TRIPLET_BYTES));
    let settings = batch.teletext_settings.as_ref().map_or(0, |settings| SETTINGS_BYTES.saturating_add(settings.colours.len().saturating_mul(COLOUR_BYTES)));
    let sprites = batch.sprites.iter().flatten().map(|sprite| sprite.frames.len().saturating_mul(FRAME_BYTES).saturating_add(SPRITE_BYTES));
    let animate = batch.animate.as_ref().map_or(0, |operations| operations.len().saturating_mul(neoteletext_rules::animate::MAX_OPERATION_BYTES));
    let regis = batch.regis.as_ref().map_or(0, Vec::len);
    let naplps = batch.naplps.as_ref().map_or(0, |append| append.bytes.len());
    let cast = batch.naplps_objects.as_ref().map_or(0, |cast| {
        let objects = cast.objects.iter().map(|object| NAPLPS_OBJECT_BYTES.saturating_add(object.frames.len()).saturating_add(object.label.len()));
        objects.fold(cast.title.len(), usize::saturating_add)
    });
    [rows, enhancement, settings, animate, regis, naplps, cast].into_iter().chain(sprites).fold(0, usize::saturating_add)
}

/// Whether `batch` appends NAPLPS, which the drawing meter holds.
fn appends_naplps(batch: &Batch) -> bool {
    batch.naplps.as_ref().is_some_and(|append| !append.bytes.is_empty())
}

impl Rates {
    /// Whether `bytes` more of renderer output fit
    /// `MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND` at `tick`. A batch that does
    /// not is held until they do, and no step is asked meanwhile: the
    /// scripts are slowed, not stopped (REQ-7744 item 1).
    pub fn output_fits(&mut self, tick: u64, bytes: usize) -> bool {
        self.output.forget(tick);
        self.output.total.saturating_add(bytes) <= MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND
    }

    /// The first tick at which `bytes` more of renderer output fit the
    /// rate, once enough of what the second holds is a second old (0 when
    /// they fit already); none when they never can, being more than a
    /// second's output alone.
    #[must_use]
    pub fn output_fits_at(&self, bytes: usize) -> Option<u64> {
        let mut total = self.output.total;
        let mut fits_at = 0;
        for &(at, amount) in &self.output.added {
            if total.saturating_add(bytes) <= MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND {
                return Some(fits_at);
            }
            total = total.saturating_sub(amount);
            fits_at = at.saturating_add(SECOND_TICKS);
        }
        (total.saturating_add(bytes) <= MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND).then_some(fits_at)
    }

    /// The drawing meter earns what the ticks up to `tick` give it, by
    /// the decoder's clock at that tick.
    fn earn_drawing(&mut self, tick: u64) {
        self.drawing.meter.earn_time(tick.saturating_mul(MICROSECONDS_PER_SECOND).checked_div(SECOND_TICKS).unwrap_or(0));
        self.drawing.earned = self.drawing.earned.max(tick);
    }

    /// Whether `batch`'s NAPLPS may be appended at `tick`: it appends
    /// none, or the drawing meter has work in hand. A batch that may not
    /// is held until it may, and no step is asked meanwhile: the scripts
    /// are slowed, not stopped (REQ-7744, DEC-8009 item 2).
    pub fn naplps_fits(&mut self, tick: u64, batch: &Batch) -> bool {
        self.earn_drawing(tick);
        !appends_naplps(batch) || self.drawing.meter.may_spend()
    }

    /// The first tick at which `batch`'s NAPLPS may be appended, once the
    /// meter has earned back what the renderer's drawing spent (0 when it
    /// may already); none when the meter earns nothing by time.
    #[must_use]
    pub fn naplps_fits_at(&self, batch: &Batch) -> Option<u64> {
        if !appends_naplps(batch) || self.drawing.meter.may_spend() {
            return Some(0);
        }
        let wait = self.drawing.meter.microseconds_until_ready();
        // At least a tick on: the meter earns by whole milliseconds, so
        // the tick its wait ends in may still be short of its last unit,
        // and a wake that found no room must not ask again at once.
        (wait != u64::MAX).then(|| self.drawing.earned.saturating_add(wait.saturating_mul(SECOND_TICKS).div_ceil(MICROSECONDS_PER_SECOND).max(1)))
    }

    /// Counts `batch`, the answer to a step asked at `tick`, against every
    /// rate.
    ///
    /// # Errors
    /// The first rate it passes. The batch is then not applied, and
    /// nothing more of this script host's is.
    pub fn count(&mut self, tick: u64, batch: &Batch) -> Result<(), Passed> {
        if self.output.add(tick, output_bytes(batch)) > MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND {
            return Err(Passed("MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND"));
        }
        if let Some(append) = &batch.naplps {
            if append.new_generation {
                if self.generation.is_some_and(|last| tick.saturating_sub(last) < NAPLPS_REPAINT_TICKS) {
                    return Err(Passed("NAPLPS_REPAINT_TICKS"));
                }
                self.generation = Some(tick);
            }
            self.earn_drawing(tick);
            if !append.bytes.is_empty() && !self.drawing.meter.may_spend() {
                return Err(Passed("NAPLPS_DRAWING_WORK_PER_SECOND"));
            }
        }
        // Sound commands have one bound, the trusted core's
        // `SOUND_COMMAND_BUDGET` a tick, which the batch's reader holds a
        // batch to (script-api.md section 3.5.1; REQ-7743 withdrew the
        // counts of sound operations a second).
        if self.navigations.add(tick, usize::from(batch.navigate.is_some())) > MAX_NAVIGATIONS_PER_SECOND {
            return Err(Passed("MAX_NAVIGATIONS_PER_SECOND"));
        }
        batch.teletext_settings.as_ref().map_or(Ok(()), |settings| self.colours(tick, settings))
    }

    /// Counts the redefinitions a settings section makes: an entry whose
    /// value differs from the one last set. The section is whole, so an
    /// entry it leaves out is back at its default, which is a value too.
    fn colours(&mut self, tick: u64, settings: &TeletextSettings) -> Result<(), Passed> {
        for (entry, (last, changes)) in (0_u8..).zip(&mut self.colours) {
            let now = settings.colours.iter().find(|(named, _)| *named == entry).map(|(_, colour)| *colour);
            if now == *last {
                continue;
            }
            *last = now;
            if changes.add(tick, 1) > MAX_COLOUR_SETS_PER_SECOND {
                return Err(Passed("MAX_COLOUR_SETS_PER_SECOND"));
            }
        }
        Ok(())
    }

    /// The renderer's work on the open page's NAPLPS stream as it stands
    /// now (`naplps::Terminal::work_spent` of the stream `drawn`), paid
    /// for from the drawing meter: what it did since it was last read,
    /// the drawing a WAIT or a line's pace held back included. A stream
    /// not read before was begun since: with `ours`, by the batch just
    /// applied, so all of its work is the scripts'; otherwise by the
    /// channel or by another page, so none of what it did before is.
    pub fn drawn(&mut self, now: Option<(Drawn, u64)>, ours: bool) {
        let spent = match (self.drawing.seen, now) {
            (Some((was, before)), Some((stream, work))) if was == stream => work.saturating_sub(before),
            (_, Some((_, work))) if ours => work,
            _ => 0,
        };
        self.drawing.meter.spend(spent);
        self.drawing.seen = now;
    }

    /// A page context ended: the next page's colours and picture start
    /// afresh, and what the channel's scripts spent of a second stays
    /// spent, so that changing page restores no budget.
    pub fn page_ended(&mut self) {
        self.generation = None;
        for (last, _) in &mut self.colours {
            *last = None;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::arithmetic_side_effects, reason = "a test")]
mod tests {
    use super::*;
    use protocol::script::batch::{MAX_BATCH_BYTES, NaplpsAppend, SoundOperation};

    fn regis(bytes: usize) -> Batch {
        Batch { regis: Some(vec![b' '; bytes]), ..Batch::new(0) }
    }

    /// Section 10.5: `MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND` is held over
    /// any second of ticks, to the byte, and a second later the budget is
    /// whole again.
    #[test]
    fn output_is_held_to_a_second_of_ticks_to_the_byte() {
        let piece = MAX_BATCH_BYTES / 2;
        let pieces = MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND / piece;
        let mut rates = Rates::default();
        for tick in 0..u64::try_from(pieces).unwrap() {
            assert_eq!(rates.count(tick, &regis(piece)), Ok(()), "tick {tick}");
        }
        let left = MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND - pieces * piece;
        assert_eq!(rates.count(20, &regis(left)), Ok(()));
        assert_eq!(rates.count(SECOND_TICKS - 1, &regis(1)), Err(Passed("MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND")));

        let mut rates = Rates::default();
        assert_eq!(rates.count(0, &regis(piece)), Ok(()));
        for tick in 1..u64::try_from(pieces).unwrap() {
            assert_eq!(rates.count(tick, &regis(piece)), Ok(()));
        }
        // Tick 0's bytes leave the second at tick 60, and no sooner.
        assert_eq!(rates.count(SECOND_TICKS, &regis(piece)), Ok(()));
        assert!(rates.count(SECOND_TICKS, &regis(piece)).is_err());
    }

    /// Section 10.5: one NAPLPS generation each `NAPLPS_REPAINT_TICKS`;
    /// and DEC-8009 item 2: NAPLPS is appended while the renderer's work
    /// for the scripts is within `NAPLPS_DRAWING_WORK_PER_SECOND`, whatever the
    /// bytes, and a second later after it passed.
    #[test]
    fn naplps_generations_and_drawing_work_are_held() {
        let generation =
            |bytes: usize, new_generation: bool| Batch { naplps: Some(NaplpsAppend { new_generation, bytes: vec![0x20; bytes] }), ..Batch::new(0) };
        let mut rates = Rates::default();
        assert_eq!(rates.count(5, &generation(10, true)), Ok(()));
        assert_eq!(rates.count(5 + NAPLPS_REPAINT_TICKS - 1, &generation(10, false)), Ok(()), "an append is no generation");
        assert_eq!(rates.count(5 + NAPLPS_REPAINT_TICKS - 1, &generation(10, true)), Err(Passed("NAPLPS_REPAINT_TICKS")));
        let mut rates = Rates::default();
        assert_eq!(rates.count(0, &generation(10, true)), Ok(()));
        assert_eq!(rates.count(NAPLPS_REPAINT_TICKS, &generation(10, true)), Ok(()));
        rates.page_ended();
        assert_eq!(rates.count(NAPLPS_REPAINT_TICKS + 1, &generation(10, true)), Ok(()), "a new page's first generation");

        // Bytes that cost the renderer little: far more than the 262,144
        // a second the byte rate allowed.
        let mut rates = Rates::default();
        let stream = (0x300, 0, 1);
        rates.drawn(Some((stream, 0)), false);
        for tick in 0..SECOND_TICKS {
            assert_eq!(rates.count(tick, &generation(8192, false)), Ok(()), "tick {tick}");
            rates.drawn(Some((stream, tick * 10)), true);
        }
        // Drawing two seconds' work in a step: the meter is a second's
        // below nothing, and the next append waits until it is earned
        // back, a second of ticks later.
        let mut rates = Rates::default();
        assert_eq!(rates.count(0, &generation(10, true)), Ok(()));
        rates.drawn(Some((stream, 2 * NAPLPS_DRAWING_WORK_PER_SECOND)), true);
        assert_eq!(rates.count(1, &generation(10, false)), Err(Passed("NAPLPS_DRAWING_WORK_PER_SECOND")));
        let mut rates = Rates::default();
        assert_eq!(rates.count(0, &generation(10, true)), Ok(()));
        rates.drawn(Some((stream, 2 * NAPLPS_DRAWING_WORK_PER_SECOND)), true);
        assert_eq!(rates.count(SECOND_TICKS + 1, &generation(10, false)), Ok(()), "a second later");
        // Work the channel's own stream did before the scripts drew on it
        // is not theirs; what its player drew of their bytes since is.
        let mut rates = Rates::default();
        rates.drawn(Some(((0x301, 0, 4), NAPLPS_DRAWING_WORK_PER_SECOND * 3)), false);
        assert_eq!(rates.count(1, &generation(10, false)), Ok(()), "the channel's drawing is not the scripts'");
        rates.drawn(Some(((0x301, 0, 4), NAPLPS_DRAWING_WORK_PER_SECOND * 5)), false);
        assert_eq!(rates.count(2, &generation(10, false)), Err(Passed("NAPLPS_DRAWING_WORK_PER_SECOND")), "drawn by the player since");
    }

    /// Section 10.5 and the security review's finding S-10: one colour
    /// entry is redefined at most `MAX_COLOUR_SETS_PER_SECOND` times in a
    /// second of ticks; a section that repeats a value redefines nothing.
    #[test]
    fn a_colour_entry_is_redefined_at_most_six_times_a_second() {
        let set =
            |colour: u16| Batch { teletext_settings: Some(TeletextSettings { colours: vec![(17, colour)], ..TeletextSettings::default() }), ..Batch::new(0) };
        let mut rates = Rates::default();
        for change in 0..MAX_COLOUR_SETS_PER_SECOND {
            let tick = u64::try_from(change).unwrap();
            assert_eq!(rates.count(tick, &set(u16::try_from(change).unwrap() + 1)), Ok(()), "change {change}");
            assert_eq!(rates.count(tick, &set(u16::try_from(change).unwrap() + 1)), Ok(()), "the same value again");
        }
        assert_eq!(rates.count(30, &set(0xFFF)), Err(Passed("MAX_COLOUR_SETS_PER_SECOND")));
        // Another entry has its own count; leaving an entry out is a
        // change of it, back to its default.
        let mut rates = Rates::default();
        assert_eq!(rates.count(0, &set(1)), Ok(()));
        let other = Batch { teletext_settings: Some(TeletextSettings { colours: vec![(18, 5)], ..TeletextSettings::default() }), ..Batch::new(0) };
        assert_eq!(rates.count(1, &other), Ok(()));
        assert_eq!(rates.colours[17].1.total, 2, "entry 17 was set and then left out");
        assert_eq!(rates.colours[18].1.total, 1);
        // CLUTs 0 and 1, which X/28/4 redefines, are held the same way.
        let low =
            |colour: u16| Batch { teletext_settings: Some(TeletextSettings { colours: vec![(2, colour)], ..TeletextSettings::default() }), ..Batch::new(0) };
        let mut rates = Rates::default();
        for change in 0..MAX_COLOUR_SETS_PER_SECOND {
            assert_eq!(rates.count(u64::try_from(change).unwrap(), &low(u16::try_from(change).unwrap() + 1)), Ok(()), "change {change}");
        }
        assert_eq!(rates.count(30, &low(0xFFF)), Err(Passed("MAX_COLOUR_SETS_PER_SECOND")));
    }

    /// Section 10.5: navigations a second; sound commands are held only to
    /// the batch's bound, the trusted core's budget a tick (section 3.5.1).
    #[test]
    fn navigations_are_held_and_sound_commands_are_not_counted_here() {
        let stop = SoundOperation::Stop { channel: 0, fade_ms: neoteletext_audio::MIN_FADE_MS, at: 0 };
        let sounds = |count: usize| Batch { sound: Some(vec![stop.clone(); count]), ..Batch::new(0) };
        let mut rates = Rates::default();
        for tick in 0..SECOND_TICKS {
            assert_eq!(rates.count(tick, &sounds(protocol::script::batch::SOUND_COMMANDS)), Ok(()));
        }
        let go = Batch { navigate: Some("100".into()), ..Batch::new(0) };
        let mut rates = Rates::default();
        for tick in 0..u64::try_from(MAX_NAVIGATIONS_PER_SECOND).unwrap() {
            assert_eq!(rates.count(tick, &go), Ok(()));
        }
        assert_eq!(rates.count(SECOND_TICKS - 1, &go), Err(Passed("MAX_NAVIGATIONS_PER_SECOND")));
        assert_eq!(rates.count(SECOND_TICKS + 1, &go), Ok(()), "a second after the first two");
    }
}
