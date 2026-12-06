//! Host-run animation on ReGIS pages (script-api.md sections 3.9 and
//! 6.10; operations 219 and 220 of section 10.2): `animate` sends ANIMATE
//! moves, shows, hides and frames each tick from `RegisKeyframe`s, and
//! `animateColor` sends `S(M n(…))` for an output-map location each tick
//! its value changes, with no script running. What is sent goes through
//! the same staging as `nt.regis.animation` and `outputMap.set`, so the
//! same bounds hold it: `MAX_ANIMATED_DRAWINGS`, `MAX_ANIMATE_OPERATIONS`,
//! the step's output and the host's held bytes, and the step's commit.

use neoteletext_rules::animate::OperationKind;
use protocol::script::ContextId;

use super::super::animation::{self, Blend, Property as Animated, Subject};
use super::contents::{self, MAX_HUE, MAX_PERCENT};
use super::{Host, Reply, id_of, range, type_error};
use crate::json::{self, Fields, Path, Value};
use crate::limits::regis::{MAX_ANIMATED_DRAWINGS, MAX_COORDINATE, MAX_FRAME, MIN_COORDINATE, REGIS_COLOURS};

/// The members of a `RegisKeyframe` (the schema's).
const KEYFRAME_MEMBERS: &[&str] = &["offset", "x", "y", "shown", "frame", "easing"];
/// The members of a `RegisColorKeyframe` (the schema's).
const COLOUR_KEYFRAME_MEMBERS: &[&str] = &["color", "offset"];

/// How each property passes between keyframes: a position linearly, a
/// frame as a whole number, `shown` discretely, a colour in HLS by the
/// shorter way round the hue circle (VT section 2.4.4.2's circle).
const fn blend(property: Animated) -> Blend {
    match property {
        Animated::X | Animated::Y => Blend::Linear,
        Animated::Shown => Blend::Discrete,
        Animated::Frame => Blend::Whole,
        Animated::Colour => Blend::Hue,
    }
}

/// A whole number as a keyframe's value.
fn value_of(whole: i64) -> [f64; 3] {
    #[expect(clippy::cast_precision_loss, reason = "a coordinate, frame or colour part, far below 2^53")]
    let value = whole as f64;
    [value, 0.0, 0.0]
}

impl Host {
    /// `animate(id, keyframes, timing)` (operation 219): the animation's id.
    pub(super) fn regis_animation_start(&mut self, context: ContextId, value: &Value, root: &Path) -> Result<Reply, Reply> {
        let mut fields = Fields::of(value, root)?;
        let (id, id_at) = fields.required("id")?;
        let id = id_of(id, &id_at)?;
        let number = self.regis.resolve(context, id, &id_at)?;
        let (keyframes, keyframes_at, timing) = animation::read_keyframes(
            &mut fields,
            |members| {
                let mut values = Vec::new();
                for (name, property) in [("x", Animated::X), ("y", Animated::Y)] {
                    if let Some((given, at)) = members.optional(name) {
                        values.push((property, value_of(json::integer(given, &at, i64::from(MIN_COORDINATE), i64::from(MAX_COORDINATE), "MAX_COORDINATE")?)));
                    }
                }
                if let Some((given, at)) = members.optional("shown") {
                    values.push((Animated::Shown, value_of(i64::from(json::boolean(given, &at)?))));
                }
                if let Some((given, at)) = members.optional("frame") {
                    values.push((Animated::Frame, value_of(json::integer(given, &at, 0, i64::from(MAX_FRAME), "MAX_FRAME")?)));
                }
                Ok(values)
            },
            KEYFRAME_MEMBERS,
        )?;
        fields.finish(&["id", "keyframes", "timing"])?;
        let regis = &self.regis;
        let drawing = regis.get(number).ok_or_else(|| type_error("not a drawing"))?;
        // Section 10.2's bound of operation 219: the drawing will hold
        // the receiver's animation state.
        if !drawing.animated && regis.drawings.iter().filter(|drawing| drawing.animated).count() >= MAX_ANIMATED_DRAWINGS {
            return Err(range("MAX_ANIMATED_DRAWINGS", "as many drawings hold animation state as may"));
        }
        let own = |property: Animated| {
            Some(match property {
                Animated::X => value_of(i64::from(drawing.x)),
                Animated::Y => value_of(i64::from(drawing.y)),
                Animated::Shown => value_of(i64::from(drawing.visible)),
                Animated::Frame => value_of(i64::from(drawing.frame)),
                Animated::Colour => return None,
            })
        };
        let tracks = animation::tracks(keyframes, &keyframes_at, blend, own)?;
        self.animation_start(context, Subject::RegisDrawing { id: Box::from(id), number }, timing, tracks)
    }

    /// `animateColor(location, keyframes, timing)` (operation 220): the
    /// animation's id. The output map is the page context's (section 6.3).
    pub(super) fn regis_animate_colour_start(&mut self, context: ContextId, location: i32, value: &Value, root: &Path) -> Result<Reply, Reply> {
        if context != ContextId::Page {
            return Err(type_error("only the page context sets the output map (section 6.3)"));
        }
        let location = u8::try_from(location)
            .ok()
            .filter(|location| usize::from(*location) < REGIS_COLOURS)
            .ok_or_else(|| range("REGIS_COLOURS", "an output-map location is 0 to 15 (VT section 2.4, table 2-3)"))?;
        let mut fields = Fields::of(value, root)?;
        let (keyframes, keyframes_at, timing) = animation::read_keyframes(
            &mut fields,
            |members| {
                let (colour, at) = members.required("color")?;
                let [hue, lightness, saturation] = contents::output_map_hls(colour, &at)?;
                #[expect(clippy::cast_precision_loss, reason = "a hue or a percentage, far below 2^53")]
                let colour = [hue as f64, lightness as f64, saturation as f64];
                Ok(vec![(Animated::Colour, colour)])
            },
            COLOUR_KEYFRAME_MEMBERS,
        )?;
        fields.finish(&["keyframes", "timing"])?;
        let tracks = animation::tracks(keyframes, &keyframes_at, blend, |_| None)?;
        self.animation_start(context, Subject::RegisLocation(location), timing, tracks)
    }

    /// Whether `owner`'s drawing `id` is still the drawing `number` an
    /// animation was started on, on a ReGIS page.
    pub(in crate::host) fn regis_animated(&self, owner: ContextId, id: &str, number: u16) -> bool {
        self.regis_available(owner).is_ok() && self.regis.find(owner, id) == Some(number)
    }

    /// Whether `owner` may still set the output map.
    pub(in crate::host) fn regis_animated_colour(&self, owner: ContextId) -> bool {
        owner == ContextId::Page && self.regis_available(owner).is_ok()
    }

    /// Sends the values of drawing `number` that changed from `sent`, as
    /// ANIMATE operations (AN ANIM-6): move (15) with both coordinates, the
    /// one not animated being the drawing's own; show (5) or hide (6);
    /// frame (17). Whether every change was sent.
    pub(in crate::host) fn regis_animation_send(&mut self, number: u16, values: &[(Animated, [f64; 3])], sent: &mut animation::Sent) -> bool {
        let Some(drawing) = self.regis.get(number) else { return false };
        let (own_x, own_y) = (drawing.x, drawing.y);
        let coordinate = |property: Animated| {
            values.iter().find(|(held, _)| *held == property).map(|(_, [value, ..])| {
                let whole = animation::whole_within(*value, i64::from(MIN_COORDINATE), i64::from(MAX_COORDINATE));
                i16::try_from(whole).unwrap_or_default()
            })
        };
        let (x, y) = (coordinate(Animated::X), coordinate(Animated::Y));
        let mut all = true;
        if x.is_some() || y.is_some() {
            let (x, y) = (x.unwrap_or(own_x), y.unwrap_or(own_y));
            let wholes = [(Animated::X, [i64::from(x), 0, 0]), (Animated::Y, [i64::from(y), 0, 0])];
            if wholes.iter().any(|(property, whole)| animation::changed(sent, *property, *whole)) {
                if self.regis_animate_kind(number, OperationKind::Move { relative: false, x, y }).is_ok() {
                    for (property, whole) in wholes {
                        animation::note_sent(sent, property, whole);
                    }
                } else {
                    all = false;
                }
            }
        }
        for (property, [value, ..]) in values {
            let (whole, kind) = match property {
                Animated::Shown => {
                    let shown = *value >= 1.0;
                    (i64::from(shown), if shown { OperationKind::Show } else { OperationKind::Hide })
                }
                Animated::Frame => {
                    let frame = animation::whole_within(*value, 0, i64::from(MAX_FRAME));
                    (frame, OperationKind::Frame(u8::try_from(frame).unwrap_or_default()))
                }
                Animated::X | Animated::Y | Animated::Colour => continue,
            };
            let whole = [whole, 0, 0];
            if animation::changed(sent, *property, whole) {
                if self.regis_animate_kind(number, kind).is_ok() {
                    animation::note_sent(sent, *property, whole);
                } else {
                    all = false;
                }
            }
        }
        all
    }

    /// Sets output-map location `location` to the colour in `values` when
    /// it changed from `sent`, written as `S(M n(H…L…S…))` at the commit
    /// (section 6.10; VT section 2.4.4). Whether it was sent.
    pub(in crate::host) fn regis_animation_colour(&mut self, location: u8, values: &[(Animated, [f64; 3])], sent: &mut animation::Sent) -> bool {
        let Some((_, [hue, lightness, saturation])) = values.iter().find(|(property, _)| *property == Animated::Colour) else { return true };
        // A hue of 360 is 0 (VT section 2.4.4.2's circle).
        let whole = [
            animation::whole_within(*hue, 0, MAX_HUE) % MAX_HUE,
            animation::whole_within(*lightness, 0, MAX_PERCENT),
            animation::whole_within(*saturation, 0, MAX_PERCENT),
        ];
        if !animation::changed(sent, Animated::Colour, whole) {
            return true;
        }
        let [hue, lightness, saturation] = whole;
        if self.regis_colour_set(ContextId::Page, usize::from(location), format!("(H{hue}L{lightness}S{saturation})")).is_err() {
            return false;
        }
        animation::note_sent(sent, Animated::Colour, whole);
        if let Some(held) = self.regis.colours.get_mut(usize::from(location)) {
            held.animated = Some(whole);
        }
        true
    }
}

#[cfg(test)]
mod tests;
