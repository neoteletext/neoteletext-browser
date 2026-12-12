//! Host-run animation (script-api.md section 3.9): the animations a
//! script starts with `animate` and `animateColor` on each renderer
//! (section 10.2, operations 219, 220, 314 and 315), held and evaluated by
//! the host each tick as a pure function of the tick, with no script
//! running, and ended by operation 410 `ANIMATION_CANCEL`, by a later
//! writer of the same property, by the thing going, or by running out.
//! Each end is told to the context that started it as event 50
//! `ANIMATION_END` (section 10.3), which resolves the animation's
//! `finished`.
//!
//! This module holds what is renderer-independent: the common timing
//! (`NtAnimationTiming`), the easing words of CSS Easing Functions Level 1
//! turned into a table of 256 Q15 values, the keyframes' offsets as Web
//! Animations computes them, and the value of each animated property at a
//! tick. What each value is sent as (ANIMATE operations, `S(M n(…))`,
//! SELECT COLOR and SET COLOR) is each renderer's (`regis.rs`,
//! `naplps/cast.rs`), through the same staging, and so the same bounds,
//! the script's own calls go through.

use protocol::script::ContextId;

use super::{Host, Reply};
use crate::json::{self, Fields, Path, Value};
use crate::limits::{MAX_TIMER_TICKS, TICKS_PER_SECOND};

/// The entries of an easing's table (section 3.9: "a table of 256 Q15
/// values").
const EASING_ENTRIES: usize = 256;
/// The last entry's place, the table's step count.
#[expect(clippy::cast_precision_loss, reason = "255 is exact in binary64")]
const EASING_STEPS: f64 = (EASING_ENTRIES - 1) as f64;
/// One in Q15: a value v is held as round(v × 2^15).
const Q15_ONE: f64 = 32_768.0;
/// The milliseconds of a second, for durations given in milliseconds
/// (`NtAnimationTiming`).
const MILLISECONDS_PER_SECOND: f64 = 1_000.0;
/// The ticks of a second, as a binary64.
#[expect(clippy::cast_precision_loss, reason = "60 is exact in binary64")]
const TICKS_A_SECOND: f64 = TICKS_PER_SECOND as f64;
/// The longest duration or delay, in ticks: the bound of a timer
/// (`MAX_TIMER_TICKS`, 2^31 - 1 milliseconds taken up to whole ticks,
/// REQ-7743 item 4), which a host-run animation is in effect.
const MAX_ANIMATION_TICKS: u64 = MAX_TIMER_TICKS.unsigned_abs() as u64;
/// The CSS easing keywords as cubic Bézier curves (CSS Easing Functions
/// Level 1, section 3.1, "the cubic Bézier easing functions").
const EASE: [f64; 4] = [0.25, 0.1, 0.25, 1.0];
const EASE_IN: [f64; 4] = [0.42, 0.0, 1.0, 1.0];
const EASE_OUT: [f64; 4] = [0.0, 0.0, 0.58, 1.0];
const EASE_IN_OUT: [f64; 4] = [0.42, 0.0, 0.58, 1.0];
/// Halvings of the parameter when a Bézier curve's x is solved for: each
/// halves the interval, so 2^-40 of the curve's parameter, far below one
/// Q15 step.
const BEZIER_HALVINGS: usize = 40;
/// The value a discrete property takes its end value at (Web Animations
/// Level 1, section 5.3.3, "discrete": the start value below 0.5 of the
/// interval, the end value from it).
const DISCRETE_SWITCH: f64 = 0.5;
/// The degrees of the hue circle (VT section 2.4.4.2).
const HUE_CIRCLE: f64 = 360.0;
/// The bound a malformed easing word is refused under.
const EASING_BOUND: &str = "CSS Easing Functions Level 1";

/// An easing (`NtEasing`): what a linear progress 0 to 1 becomes.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Easing {
    Linear,
    /// `steps(n)`, which is `steps(n, jump-end)` (CSS Easing Functions
    /// Level 1, section 4.1): computed exactly, since a table cannot hold
    /// a jump.
    Steps(u32),
    /// A cubic Bézier curve, the named words among them, as 256 Q15
    /// values from progress 0 to 1, read between entries linearly.
    Table(Box<[i32; EASING_ENTRIES]>),
}

/// The y of the cubic Bézier curve from (0, 0) to (1, 1) with the control
/// points (x1, y1) and (x2, y2) at the x `x`, solved by halving the
/// parameter: x(t) rises with t when x1 and x2 are within 0 to 1.
fn bezier(curve: [f64; 4], x: f64) -> f64 {
    let [x1, y1, x2, y2] = curve;
    let at = |first: f64, second: f64, t: f64| {
        let rest = 1.0 - t;
        3.0 * rest * rest * t * first + 3.0 * rest * t * t * second + t * t * t
    };
    let (mut low, mut high) = (0.0_f64, 1.0_f64);
    for _ in 0..BEZIER_HALVINGS {
        let middle = f64::midpoint(low, high);
        if at(x1, x2, middle) < x {
            low = middle;
        } else {
            high = middle;
        }
    }
    at(y1, y2, f64::midpoint(low, high))
}

impl Easing {
    /// Reads an easing word (`NtEasing`).
    pub(super) fn read(value: &Value, path: &Path) -> Result<Self, Reply> {
        let word = json::text(value, path)?;
        let curve = match word {
            "linear" => return Ok(Self::Linear),
            "ease" => EASE,
            "ease-in" => EASE_IN,
            "ease-out" => EASE_OUT,
            "ease-in-out" => EASE_IN_OUT,
            _ => {
                if let Some(count) = word.strip_prefix("steps(").and_then(|rest| rest.strip_suffix(')')) {
                    let steps = count
                        .parse::<u32>()
                        .ok()
                        .filter(|steps| *steps >= 1 && count.bytes().all(|digit| digit.is_ascii_digit()))
                        .ok_or_else(|| path.range(EASING_BOUND, "steps(n) takes a whole number of steps, 1 or more (section 4.1)"))?;
                    return Ok(Self::Steps(steps));
                }
                let numbers = word.strip_prefix("cubic-bezier(").and_then(|rest| rest.strip_suffix(')')).ok_or_else(|| {
                    path.type_error(&format!(
                        "{} is not an easing: linear, ease, ease-in, ease-out, ease-in-out, steps(n) or cubic-bezier(x1, y1, x2, y2)",
                        json::quote(word)
                    ))
                })?;
                let parts: Vec<f64> = numbers
                    .split(',')
                    .map(|part| part.trim().parse::<f64>().ok().filter(|number| number.is_finite()))
                    .collect::<Option<_>>()
                    .ok_or_else(|| path.type_error("cubic-bezier takes four numbers (CSS Easing Functions Level 1, section 3.1)"))?;
                let [x1, y1, x2, y2] = parts[..] else {
                    return Err(path.type_error("cubic-bezier takes four numbers (CSS Easing Functions Level 1, section 3.1)"));
                };
                if !(0.0..=1.0).contains(&x1) || !(0.0..=1.0).contains(&x2) {
                    return Err(path.range(EASING_BOUND, "a cubic Bézier curve's x1 and x2 are 0 to 1 (section 3.1)"));
                }
                [x1, y1, x2, y2]
            }
        };
        let mut table = Box::new([0_i32; EASING_ENTRIES]);
        for (index, entry) in table.iter_mut().enumerate() {
            #[expect(clippy::cast_precision_loss, reason = "an index below 256, exact in binary64")]
            let x = index as f64 / EASING_STEPS;
            *entry = q15(bezier(curve, x));
        }
        Ok(Self::Table(table))
    }

    /// The eased value of `progress`. A table is read below 0 and above 1
    /// as its first and last value; Bézier curves are defined on 0 to 1.
    pub(super) fn apply(&self, progress: f64) -> f64 {
        match self {
            Self::Linear => progress,
            Self::Steps(steps) => {
                let steps = f64::from(*steps);
                if progress >= 1.0 { 1.0 } else { (progress.max(0.0) * steps).floor() / steps }
            }
            Self::Table(table) => {
                let place = progress.clamp(0.0, 1.0) * EASING_STEPS;
                let below = place.floor();
                #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "0 to 255, clamped above")]
                let index = below as usize;
                let first = table.get(index).copied().unwrap_or(0);
                let second = table.get(index.saturating_add(1)).copied().unwrap_or(first);
                let fraction = place - below;
                (f64::from(first) + (f64::from(second) - f64::from(first)) * fraction) / Q15_ONE
            }
        }
    }
}

/// `value` in Q15, held within a whole number's range.
fn q15(value: f64) -> i32 {
    let scaled = (value * Q15_ONE).round();
    #[expect(clippy::cast_possible_truncation, reason = "a saturating conversion of a finite value: a curve's y is finite")]
    let whole = scaled as i32;
    whole
}

/// Milliseconds as whole ticks of the 60-tick clock (AN ANIM-1).
fn ticks_of(milliseconds: f64) -> u64 {
    let ticks = (milliseconds * TICKS_A_SECOND / MILLISECONDS_PER_SECOND).round();
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "checked 0 or more and at most MAX_ANIMATION_TICKS before it is used")]
    let whole = ticks as u64;
    whole
}

/// The common timing (`NtAnimationTiming`, section 3.9).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Timing {
    /// One iteration, in ticks, 1 or more.
    duration: u64,
    delay: u64,
    easing: Easing,
    /// None: until cancelled (`Infinity`).
    iterations: Option<f64>,
    alternate: bool,
}

impl Timing {
    /// Reads `NtAnimationTiming`. `iterations` is `Infinity` in the
    /// script, which JSON cannot write: `JSON.stringify` writes it null,
    /// and null is read as until cancelled.
    pub(super) fn read(value: &Value, path: &Path) -> Result<Self, Reply> {
        let mut fields = Fields::of(value, path)?;
        let (duration, duration_at) = fields.required("duration")?;
        #[expect(clippy::cast_precision_loss, reason = "MAX_ANIMATION_TICKS, about 2^27, is far below 2^53")]
        let longest = MAX_ANIMATION_TICKS as f64 * MILLISECONDS_PER_SECOND / TICKS_A_SECOND;
        let duration = json::number(duration, &duration_at, 0.0, longest, true, "MAX_TIMER_TICKS")?;
        if duration <= 0.0 {
            return Err(duration_at.range("MAX_TIMER_TICKS", "a duration is more than 0 milliseconds (section 3.9)"));
        }
        let delay = match fields.optional("delay") {
            Some((delay, at)) => json::number(delay, &at, 0.0, longest, true, "MAX_TIMER_TICKS")?,
            None => 0.0,
        };
        let easing = match fields.optional("easing") {
            Some((easing, at)) => Easing::read(easing, &at)?,
            None => Easing::Linear,
        };
        let iterations = match fields.optional("iterations") {
            Some((Value::Null, _)) => None,
            Some((iterations, at)) => {
                let count = json::number(iterations, &at, 0.0, f64::MAX, true, "NT_ITERATIONS")?;
                if count <= 0.0 {
                    return Err(at.range("NT_ITERATIONS", "iterations are more than 0, or Infinity (section 3.9)"));
                }
                Some(count)
            }
            None => Some(1.0),
        };
        let alternate = match fields.optional("direction") {
            Some((direction, at)) => json::one_of(direction, &at, &["normal", "alternate"])? == "alternate",
            None => false,
        };
        fields.finish(&["duration", "delay", "easing", "iterations", "direction"])?;
        // At least one tick (section 3.9).
        Ok(Self { duration: ticks_of(duration).max(1), delay: ticks_of(delay), easing, iterations, alternate })
    }

    /// The progress within its keyframes at `elapsed` ticks after the
    /// start, eased, and whether the animation has ended there: none
    /// while it waits out its delay (Web Animations Level 1, section 4.8:
    /// the iteration progress, directed and then eased).
    fn progress(&self, elapsed: u64) -> Option<(f64, bool)> {
        let local = elapsed.checked_sub(self.delay)?;
        #[expect(clippy::cast_precision_loss, reason = "ticks far below 2^53")]
        let (local_ticks, duration) = (local as f64, self.duration as f64);
        let (iteration, progress, ended) = match self.iterations {
            Some(iterations) if local_ticks >= duration * iterations => {
                // After the end: the last iteration's progress, 1 unless it
                // ends part-way (section 4.8.3).
                let whole = iterations.fract() == 0.0;
                let last = if whole { iterations - 1.0 } else { iterations.floor() };
                (last, if whole { 1.0 } else { iterations.fract() }, true)
            }
            _ => ((local_ticks / duration).floor(), (local_ticks % duration) / duration, false),
        };
        let reversed = self.alternate && iteration % 2.0 != 0.0;
        let directed = if reversed { 1.0 - progress } else { progress };
        Some((self.easing.apply(directed), ended))
    }
}

/// How a property's values pass between keyframes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Blend {
    /// Each part linearly (positions, an RGB colour).
    Linear,
    /// Linearly, then the nearest whole number (CSS Values and Units
    /// Level 4, section 5.1.1: an integer interpolates as a real and is
    /// rounded): a frame.
    Whole,
    /// The start value below half the interval, the end value from it
    /// (Web Animations Level 1, section 5.3.3): `shown`.
    Discrete,
    /// The first part a hue in degrees, by the shorter way round the
    /// circle (CSS Color Level 4, section 12.4.1, "shorter"), the others
    /// linearly: an HLS colour.
    Hue,
}

/// One keyframe of one property: its offset, its value and the easing to
/// the next.
#[derive(Clone, Debug, PartialEq)]
struct Point {
    offset: f64,
    value: [f64; 3],
    easing: Easing,
}

/// One property's keyframes, as computed: offsets from 0 to 1, rising.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Track {
    blend: Blend,
    points: Vec<Point>,
}

impl Track {
    /// The value at eased progress `progress`: the interval it falls in,
    /// that interval's own easing, and the blend. Before the first offset
    /// or after the last, the first or last interval (Web Animations
    /// Level 1, section 5.3.3).
    pub(super) fn at(&self, progress: f64) -> [f64; 3] {
        let (Some(first), Some(last)) = (self.points.first(), self.points.last()) else { return [0.0; 3] };
        if self.points.len() == 1 {
            return first.value;
        }
        // The interval: the last point at or before the progress, held to
        // one whose next point exists. The offsets rise, so it is found by
        // halving, whatever the count of keyframes.
        let index = self.points.partition_point(|point| point.offset <= progress).saturating_sub(1).min(self.points.len().saturating_sub(2));
        let (Some(from), Some(to)) = (self.points.get(index), self.points.get(index.saturating_add(1))) else { return last.value };
        let span = to.offset - from.offset;
        let local = if span > 0.0 { from.easing.apply((progress - from.offset) / span) } else { 1.0 };
        let mut value = [0.0; 3];
        for (part, slot) in value.iter_mut().enumerate() {
            let (start, end) = (from.value.get(part).copied().unwrap_or(0.0), to.value.get(part).copied().unwrap_or(0.0));
            *slot = match self.blend {
                Blend::Discrete => {
                    if local < DISCRETE_SWITCH {
                        start
                    } else {
                        end
                    }
                }
                Blend::Hue if part == 0 => {
                    let mut turn = (end - start) % HUE_CIRCLE;
                    if turn > HUE_CIRCLE / 2.0 {
                        turn -= HUE_CIRCLE;
                    } else if turn < -HUE_CIRCLE / 2.0 {
                        turn += HUE_CIRCLE;
                    }
                    (start + turn * local).rem_euclid(HUE_CIRCLE)
                }
                Blend::Linear | Blend::Hue => start + (end - start) * local,
                Blend::Whole => (start + (end - start) * local).round(),
            };
        }
        value
    }
}

/// The properties a keyframe may give (`RegisKeyframe`, `NaplpsKeyframe`,
/// the colour keyframes), each one writer at a time (section 3.9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Property {
    X,
    Y,
    Shown,
    Frame,
    Colour,
}

impl Property {
    /// The property's place in a list of what an animation last sent.
    pub(super) const fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Shown => 2,
            Self::Frame => 3,
            Self::Colour => 4,
        }
    }
}

/// How many properties there are.
pub(super) const PROPERTIES: usize = 5;

/// One keyframe as read: its offset if given, its easing, and the values
/// it gives.
pub(super) struct Keyframe {
    offset: Option<f64>,
    easing: Easing,
    values: Vec<(Property, [f64; 3])>,
}

impl Keyframe {
    /// A keyframe of `fields`: its `offset` (0 to 1) and, when the
    /// keyframe's schema has one (`eased`), its `easing` read here, its
    /// values by the renderer, which then calls this. A colour keyframe
    /// has no `easing` member, so one given is refused as unknown.
    pub(super) fn read(fields: &mut Fields<'_>, values: Vec<(Property, [f64; 3])>, eased: bool) -> Result<Self, Reply> {
        let offset = match fields.optional("offset") {
            Some((offset, at)) => Some(json::number(offset, &at, 0.0, 1.0, true, "NT_KEYFRAME_OFFSET")?),
            None => None,
        };
        let easing = match eased.then(|| fields.optional("easing")).flatten() {
            Some((easing, at)) => Easing::read(easing, &at)?,
            None => Easing::Linear,
        };
        Ok(Self { offset, easing, values })
    }
}

/// Each property's track from `keyframes`: the offsets left out computed
/// as Web Animations Level 1 computes them (section 5.3.1, "Computing
/// missing keyframe offsets": the first 0, the last 1, those between
/// spread evenly between the given ones), and a property no keyframe at
/// offset 0 or 1 gives taking the thing's own value `own` there (section
/// 5.3.3, the underlying value). A colour's own value is not the host's
/// to know (the receiver's map may have changed without it), so `own`
/// gives none for it and its nearest keyframe's value stands there.
///
/// # Errors
/// A `TypeError` for no keyframe, offsets that fall, or a keyframe that
/// gives no value.
pub(super) fn tracks(
    keyframes: Vec<Keyframe>,
    path: &Path,
    blend: impl Fn(Property) -> Blend,
    own: impl Fn(Property) -> Option<[f64; 3]>,
) -> Result<Vec<(Property, Track)>, Reply> {
    if keyframes.is_empty() {
        return Err(path.type_error("an animation has one keyframe or more (section 3.9)"));
    }
    let mut offsets: Vec<Option<f64>> = keyframes.iter().map(|keyframe| keyframe.offset).collect();
    let count = offsets.len();
    if let Some(first) = offsets.first_mut()
        && first.is_none()
    {
        *first = Some(if count == 1 { 1.0 } else { 0.0 });
    }
    if let Some(last) = offsets.last_mut()
        && last.is_none()
    {
        *last = Some(1.0);
    }
    let mut known = 0_usize;
    for index in 1..count {
        if let Some(Some(end)) = offsets.get(index).copied() {
            let start = offsets.get(known).copied().flatten().unwrap_or(0.0);
            let gaps = index.saturating_sub(known);
            for (step, slot) in offsets.iter_mut().enumerate().take(index).skip(known.saturating_add(1)) {
                #[expect(clippy::cast_precision_loss, reason = "keyframe counts far below 2^53")]
                let share = step.saturating_sub(known) as f64 / gaps as f64;
                *slot = Some(start + (end - start) * share);
            }
            known = index;
        }
    }
    let offsets: Vec<f64> = offsets.into_iter().map(|offset| offset.unwrap_or(1.0)).collect();
    if offsets.windows(2).any(|pair| pair.first() > pair.get(1)) {
        return Err(path.type_error("keyframe offsets do not fall (Web Animations Level 1, section 5.3.1)"));
    }
    let mut tracks: Vec<(Property, Track)> = Vec::new();
    for (index, (keyframe, offset)) in keyframes.into_iter().zip(offsets).enumerate() {
        if keyframe.values.is_empty() {
            return Err(path.item(index).type_error("a keyframe gives a value to animate (section 3.9)"));
        }
        for (property, value) in keyframe.values {
            let point = Point { offset, value, easing: keyframe.easing.clone() };
            match tracks.iter_mut().find(|(held, _)| *held == property) {
                Some((_, track)) => track.points.push(point),
                None => tracks.push((property, Track { blend: blend(property), points: vec![point] })),
            }
        }
    }
    for (property, track) in &mut tracks {
        if let Some(first) = track.points.first()
            && first.offset > 0.0
        {
            let value = own(*property).unwrap_or(first.value);
            track.points.insert(0, Point { offset: 0.0, value, easing: Easing::Linear });
        }
        if let Some(last) = track.points.last()
            && last.offset < 1.0
        {
            let value = own(*property).unwrap_or(last.value);
            track.points.push(Point { offset: 1.0, value, easing: Easing::Linear });
        }
    }
    Ok(tracks)
}

/// What an animation animates: a renderer's thing by its owner's id and
/// the number the host gave it, or a colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Subject {
    /// A ReGIS drawing (section 6.10).
    RegisDrawing { id: Box<str>, number: u16 },
    /// An output-map location (section 6.3).
    RegisLocation(u8),
    /// A NAPLPS object or region (section 7.11).
    NaplpsObject { id: Box<str>, number: u16 },
    /// A colour-map entry (section 7.8).
    NaplpsEntry(u8),
    /// A teletext sprite (section 5.7).
    TeletextSprite { id: Box<str>, number: u16 },
}

impl Subject {
    /// Whether two subjects are one thing.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::RegisDrawing { number: a, .. }, Self::RegisDrawing { number: b, .. })
            | (Self::NaplpsObject { number: a, .. }, Self::NaplpsObject { number: b, .. })
            | (Self::TeletextSprite { number: a, .. }, Self::TeletextSprite { number: b, .. }) => a == b,
            (Self::RegisLocation(a), Self::RegisLocation(b)) | (Self::NaplpsEntry(a), Self::NaplpsEntry(b)) => a == b,
            _ => false,
        }
    }
}

/// A running animation.
#[derive(Clone, Debug)]
pub(super) struct Running {
    pub(super) id: i32,
    pub(super) owner: ContextId,
    pub(super) subject: Subject,
    timing: Timing,
    /// The tick it was started at.
    start: u64,
    pub(super) tracks: Vec<(Property, Track)>,
    /// What each property was last sent as, by [`Property::index`]: a
    /// whole number for each part, after the renderer's own rounding.
    pub(super) sent: Sent,
}

/// What each property of an animation was last sent as.
pub(super) type Sent = [Option<[i64; 3]>; PROPERTIES];

/// Whether `whole` is a change from what `sent` holds for `property`.
pub(super) fn changed(sent: &Sent, property: Property, whole: [i64; 3]) -> bool {
    sent.get(property.index()).copied().flatten() != Some(whole)
}

/// Notes `whole` as sent for `property`.
pub(super) fn note_sent(sent: &mut Sent, property: Property, whole: [i64; 3]) {
    if let Some(slot) = sent.get_mut(property.index()) {
        *slot = Some(whole);
    }
}

impl Running {
    /// Whether it animates `property`.
    pub(super) fn animates(&self, property: Property) -> bool {
        self.tracks.iter().any(|(held, _)| *held == property)
    }

    /// The bytes it holds.
    fn bytes(&self) -> usize {
        let points = self.tracks.iter().map(|(_, track)| track.points.len()).sum::<usize>();
        let tables = self.tracks.iter().flat_map(|(_, track)| &track.points).filter(|point| matches!(point.easing, Easing::Table(_))).count();
        size_of::<Self>()
            .saturating_add(self.tracks.len().saturating_mul(size_of::<(Property, Track)>()))
            .saturating_add(points.saturating_mul(size_of::<Point>()))
            .saturating_add(
                tables.saturating_add(usize::from(matches!(self.timing.easing, Easing::Table(_)))).saturating_mul(size_of::<[i32; EASING_ENTRIES]>()),
            )
            .saturating_add(match &self.subject {
                Subject::RegisDrawing { id, .. } | Subject::NaplpsObject { id, .. } | Subject::TeletextSprite { id, .. } => id.len(),
                Subject::RegisLocation(_) | Subject::NaplpsEntry(_) => 0,
            })
    }
}

/// The values one animation gives at a tick, by property, and whether it
/// has run out there.
pub(super) struct Frame {
    pub(super) values: Vec<(Property, [f64; 3])>,
    pub(super) ended: bool,
}

/// An end to tell: the context, the animation and whether it ran out
/// (`completed`, section 3.9) rather than being cancelled or replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Ended {
    pub(super) context: ContextId,
    pub(super) id: i32,
    pub(super) completed: bool,
}

/// Every host-run animation of the container: one id space for every
/// renderer (DEC-7834 item 17).
#[derive(Clone, Debug, Default)]
pub(super) struct Animations {
    pub(super) running: Vec<Running>,
    /// Ends not yet told, in order.
    ended: Vec<Ended>,
    /// The id the next animation is given.
    next: i32,
}

impl Animations {
    /// The bytes held.
    pub(super) fn bytes(&self) -> usize {
        self.running.iter().fold(self.ended.len().saturating_mul(size_of::<Ended>()), |sum, running| sum.saturating_add(running.bytes()))
    }

    /// An id no running animation has, from 1 and round.
    fn allocate(&mut self) -> i32 {
        loop {
            self.next = self.next.checked_add(1).unwrap_or(1);
            if !self.running.iter().any(|running| running.id == self.next) {
                return self.next;
            }
        }
    }

    /// Starts an animation of `owner` on `subject` at tick `now`, ending
    /// every running one on the same thing that animates a property it
    /// animates (section 3.9: one writer a property). Its id.
    pub(super) fn start(&mut self, owner: ContextId, subject: Subject, timing: Timing, tracks: Vec<(Property, Track)>, now: u64) -> i32 {
        for (property, _) in &tracks {
            self.replaced(&subject, *property);
        }
        let id = self.allocate();
        self.running.push(Running { id, owner, subject, timing, start: now, tracks, sent: [None; PROPERTIES] });
        id
    }

    /// What a new running animation would hold, to be counted before it is
    /// started.
    pub(super) fn cost(subject: &Subject, timing: &Timing, tracks: &[(Property, Track)]) -> usize {
        Running { id: 0, owner: ContextId::Page, subject: subject.clone(), timing: timing.clone(), start: 0, tracks: tracks.to_vec(), sent: [None; PROPERTIES] }
            .bytes()
            .saturating_add(size_of::<Ended>())
    }

    /// Ends, not completed, each running animation of `subject` that
    /// animates `property`: a later writer of it (section 3.9).
    pub(super) fn replaced(&mut self, subject: &Subject, property: Property) {
        let mut index = 0;
        while let Some(running) = self.running.get(index) {
            if running.subject.same(subject) && running.animates(property) {
                let gone = self.running.remove(index);
                self.ended.push(Ended { context: gone.owner, id: gone.id, completed: false });
            } else {
                index = index.saturating_add(1);
            }
        }
    }

    /// `cancel()` (operation 410): ends `context`'s animation `id` where it
    /// stands. One already ended is no longer there, and nothing happens.
    pub(super) fn cancel(&mut self, context: ContextId, id: i32) {
        if let Some(index) = self.running.iter().position(|running| running.id == id && running.owner == context) {
            self.end(index, false);
        }
    }

    /// Ends the animation at `index` of the running ones: `completed` when
    /// it ran out.
    pub(super) fn end(&mut self, index: usize, completed: bool) {
        if index < self.running.len() {
            let gone = self.running.remove(index);
            self.ended.push(Ended { context: gone.owner, id: gone.id, completed });
        }
    }

    /// Forgets `context`'s animations and the ends not told to it: the
    /// context is closing, and no one is left to tell.
    pub(super) fn drop_context(&mut self, context: ContextId) {
        self.running.retain(|running| running.owner != context);
        self.ended.retain(|ended| ended.context != context);
    }

    /// The ends to tell `context`, now taken.
    pub(super) fn take_ended(&mut self, context: ContextId) -> Vec<Ended> {
        let (told, kept): (Vec<Ended>, Vec<Ended>) = self.ended.iter().partition(|ended| ended.context == context);
        self.ended = kept;
        told
    }

    /// The tick `context` next needs a step at: the next, while it has an
    /// end to be told or an animation past its delay; the end of the
    /// delay of one waiting.
    pub(super) fn next_due(&self, context: ContextId, now: u64) -> Option<u64> {
        let next = now.saturating_add(1);
        if self.ended.iter().any(|ended| ended.context == context) {
            return Some(next);
        }
        self.running.iter().filter(|running| running.owner == context).map(|running| running.start.saturating_add(running.timing.delay).max(next)).min()
    }
}

impl Running {
    /// The values at tick `now`, or none while it waits out its delay.
    pub(super) fn frame(&self, now: u64) -> Option<Frame> {
        let (progress, ended) = self.timing.progress(now.saturating_sub(self.start))?;
        Some(Frame { values: self.tracks.iter().map(|(property, track)| (*property, track.at(progress))).collect(), ended })
    }
}

impl Host {
    /// Starts an animation of `owner` on `subject`, its cost held to the
    /// host's bound on held bytes (`MAX_HOST_STATE_BYTES`); its id.
    pub(super) fn animation_start(&mut self, owner: ContextId, subject: Subject, timing: Timing, tracks: Vec<(Property, Track)>) -> Result<Reply, Reply> {
        self.room(Animations::cost(&subject, &timing, &tracks), 0)?;
        let id = self.animations.start(owner, subject, timing, tracks, self.tick);
        Ok(Reply::Int(id))
    }

    /// Ends, not completed, each running animation of `subject` that
    /// animates one of `properties`: a script's own change of them
    /// (section 3.9: one writer a property).
    pub(super) fn animation_written(&mut self, subject: &Subject, properties: &[Property]) {
        for property in properties {
            self.animations.replaced(subject, *property);
        }
    }

    /// Forgets what each running animation of `subject` last sent of
    /// `properties`: the receiver forgot it (ANIM-6), and the next tick
    /// sends it again.
    pub(super) fn animations_forgotten(&mut self, subject: &Subject, properties: &[Property]) {
        for running in self.animations.running.iter_mut().filter(|running| running.subject.same(subject)) {
            for property in properties {
                if let Some(slot) = running.sent.get_mut(property.index()) {
                    *slot = None;
                }
            }
        }
    }

    /// The animations' ends to tell `context`, taken: each its id and
    /// whether it ran its course (event 50, section 10.3).
    pub fn take_animation_ends(&mut self, context: ContextId) -> Vec<(i32, bool)> {
        self.animations.take_ended(context).into_iter().map(|ended| (ended.id, ended.completed)).collect()
    }

    /// Evaluates every running animation at the step's tick, as a pure
    /// function of the tick, with no script running (section 3.9), and
    /// sends what changed as the renderer's own operations, through the
    /// staging and so the bounds a script's own call meets. A change the
    /// bounds leave no room for is not sent, and is tried again at the
    /// next tick; an animation that has run its course ends once its last
    /// values are sent. One whose thing is gone, or whose renderer is no
    /// longer the page's, ends not completed.
    pub fn animations_run(&mut self) {
        if self.animations.running.is_empty() {
            return;
        }
        // The animations' NAPLPS is the host's own writing, between the
        // callbacks: it has a callback's allowance of bytes, and the
        // drawing it costs is held by the decoder whatever writes it
        // (`NAPLPS_DRAWING_WORK_PER_SECOND`, DEC-8009 item 2).
        self.naplps.begin_callback();
        let now = self.tick;
        let mut index = 0;
        while let Some(running) = self.animations.running.get(index) {
            let (owner, subject, mut sent) = (running.owner, running.subject.clone(), running.sent);
            if !self.runs(owner) {
                index = index.saturating_add(1);
                continue;
            }
            let Some(frame) = running.frame(now) else {
                index = index.saturating_add(1);
                continue;
            };
            let outcome = match &subject {
                Subject::RegisDrawing { id, number } => {
                    self.regis_animated(owner, id, *number).then(|| self.regis_animation_send(*number, &frame.values, &mut sent))
                }
                Subject::RegisLocation(location) => self.regis_animated_colour(owner).then(|| self.regis_animation_colour(*location, &frame.values, &mut sent)),
                Subject::NaplpsObject { id, number } => {
                    self.naplps_animated(owner, id, *number).then(|| self.naplps_animation_send(*number, &frame.values, &mut sent))
                }
                Subject::NaplpsEntry(entry) => self.naplps.active.then(|| self.naplps_animation_colour(*entry, &frame.values, &mut sent)),
                Subject::TeletextSprite { id, number } => {
                    self.teletext.animated(owner, id, *number).then(|| self.teletext_animation_send(*number, &frame.values, &mut sent))
                }
            };
            match outcome {
                None => self.animations.end(index, false),
                Some(all_sent) => {
                    if let Some(running) = self.animations.running.get_mut(index) {
                        running.sent = sent;
                    }
                    if frame.ended && all_sent {
                        self.animations.end(index, true);
                    } else {
                        index = index.saturating_add(1);
                    }
                }
            }
        }
    }

    /// A commit was refused and the receiver has none of the step's
    /// ANIMATE operations: what each ReGIS animation sent is forgotten, so
    /// that the next tick sends its values again.
    pub(super) fn animations_unsent_regis(&mut self) {
        for running in &mut self.animations.running {
            if matches!(running.subject, Subject::RegisDrawing { .. } | Subject::RegisLocation(_)) {
                running.sent = [None; PROPERTIES];
            }
        }
    }
}

/// Reads an animation's `keyframes` with `keyframe`, the renderer's
/// reader of one keyframe's values, and its `timing`, from `fields`.
pub(super) fn read_keyframes(
    fields: &mut Fields<'_>,
    mut keyframe: impl FnMut(&mut Fields<'_>) -> Result<Vec<(Property, [f64; 3])>, Reply>,
    members: &[&str],
) -> Result<(Vec<Keyframe>, Path, Timing), Reply> {
    let (list, list_at) = fields.required("keyframes")?;
    let eased = members.contains(&"easing");
    let mut keyframes = Vec::new();
    for (index, one) in json::list(list, &list_at)?.iter().enumerate() {
        let at = list_at.item(index);
        let mut members_of = Fields::of(one, &at)?;
        let values = keyframe(&mut members_of)?;
        keyframes.push(Keyframe::read(&mut members_of, values, eased)?);
        members_of.finish(members)?;
    }
    let (timing, timing_at) = fields.required("timing")?;
    Ok((keyframes, list_at, Timing::read(timing, &timing_at)?))
}

/// A whole number of `value`, rounded half away from zero, held within
/// `low` to `high`.
pub(super) fn whole_within(value: f64, low: i64, high: i64) -> i64 {
    #[expect(clippy::cast_possible_truncation, reason = "a saturating conversion, then held within the bounds")]
    let whole = value.round() as i64;
    whole.clamp(low, high)
}

#[cfg(test)]
mod tests;
