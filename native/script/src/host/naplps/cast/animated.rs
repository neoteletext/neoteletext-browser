//! Host-run animation on NAPLPS pages (script-api.md sections 3.9 and
//! 7.11; operations 314 and 315 of section 10.2): `animate` sends ANIMATE
//! moves, shows, hides and frames each tick from `NaplpsKeyframe`s in the
//! unit screen, and `animateColor` sends SELECT COLOR and SET COLOR
//! (X3.110 clauses 5.3.2.6 and 5.3.2.5) for a colour-map entry each tick
//! its value changes, with no script running.
//!
//! The objects' operations go where `nt.naplps.animation`'s go, bounded by
//! `MAX_ANIMATE_OPERATIONS` a step, and change the object as the host
//! holds it, so that `bounds` answers "at this tick, as the host-run
//! animations have placed it" (section 7.11). The colours go through the
//! picture stream's own writer, bounded by `NAPLPS_MAX_BYTES_PER_SECOND`,
//! and so through the decoder's repaint meter (REQ-7617) as any NAPLPS
//! the page appends does.

use neoteletext_rules::animate::{Operation, OperationKind};
use neoteletext_rules::table::Target as AnimateTarget;
use protocol::script::ContextId;

use super::super::stream;
use super::{Actor, MAX_ANIMATE_OPERATIONS, id_of, record_dots};
use crate::host::animation::{self, Blend, Property as Animated, Subject};
use crate::host::{Host, Reply};
use crate::json::{self, Fields, Path, Value};

/// The members of a `NaplpsKeyframe` (the schema's).
const KEYFRAME_MEMBERS: &[&str] = &["offset", "x", "y", "shown", "frame", "easing"];
/// The members of a `NaplpsColorKeyframe` (the schema's).
const COLOUR_KEYFRAME_MEMBERS: &[&str] = &["color", "offset"];

/// How each property passes between keyframes: a position in the unit
/// screen linearly, a frame as a whole number, `shown` discretely, a
/// colour by each primary linearly (clause 5.3.2.5.1's green, red and
/// blue).
const fn blend(property: Animated) -> Blend {
    match property {
        Animated::X | Animated::Y | Animated::Colour => Blend::Linear,
        Animated::Shown => Blend::Discrete,
        Animated::Frame => Blend::Whole,
    }
}

/// One number as a keyframe's value.
const fn value_of(value: f64) -> [f64; 3] {
    [value, 0.0, 0.0]
}

/// A number of the unit screen: any finite number, as `NaplpsMove`'s.
fn unit(value: &Value, path: &Path) -> Result<f64, Reply> {
    match value {
        Value::Number(number) if number.is_finite() => Ok(*number),
        _ => Err(path.expected("a number", value)),
    }
}

/// The last frame of `actor`'s frame list, which a frame may name
/// (section 7.11: "frames 0 to 255 of its 1 to 256 macros").
fn last_frame(actor: &Actor) -> i64 {
    i64::try_from(actor.frames.len()).unwrap_or(0).saturating_sub(1).max(0)
}

/// A whole number of dots as the objects record's signed field, held
/// within it.
fn dots(value: f64) -> i16 {
    i16::try_from(animation::whole_within(value, i64::from(i16::MIN), i64::from(i16::MAX))).unwrap_or_default()
}

impl Host {
    /// `animate(id, keyframes, timing)` (operation 314): the animation's id.
    pub(in crate::host) fn naplps_animation_start(&mut self, context: ContextId, value: &Value, path: &Path) -> Result<Reply, Reply> {
        let mut fields = Fields::of(value, path)?;
        let (id, id_path) = fields.required("id")?;
        let id = id_of(id, &id_path)?;
        let cast = &self.naplps.cast;
        let actor = cast
            .object_place(context, id)
            .and_then(|place| cast.actors.get(place))
            .ok_or_else(|| id_path.type_error(&format!("no object or region has the id {}", json::quote(id))))?;
        let frames = last_frame(actor);
        let (keyframes, keyframes_path, timing) = animation::read_keyframes(
            &mut fields,
            |members| {
                let mut values = Vec::new();
                for (name, property) in [("x", Animated::X), ("y", Animated::Y)] {
                    if let Some((given, at)) = members.optional(name) {
                        values.push((property, value_of(unit(given, &at)?)));
                    }
                }
                if let Some((given, at)) = members.optional("shown") {
                    values.push((Animated::Shown, value_of(f64::from(u8::from(json::boolean(given, &at)?)))));
                }
                if let Some((given, at)) = members.optional("frame") {
                    let frame = json::integer(given, &at, 0, frames, "MAX_OBJECT_FRAMES (a frame of the object's)")?;
                    values.push((Animated::Frame, value_of(f64::from(u8::try_from(frame).unwrap_or_default()))));
                }
                Ok(values)
            },
            KEYFRAME_MEMBERS,
        )?;
        fields.finish(&["id", "keyframes", "timing"])?;
        let [x, y, _, _] = actor.unit.unwrap_or_default();
        let own = |property: Animated| {
            Some(match property {
                Animated::X => value_of(x),
                Animated::Y => value_of(y),
                Animated::Shown => value_of(f64::from(u8::from(actor.shown))),
                Animated::Frame => value_of(f64::from(actor.frame)),
                Animated::Colour => return None,
            })
        };
        let tracks = animation::tracks(keyframes, &keyframes_path, blend, own)?;
        let number = actor.number;
        self.animation_start(context, Subject::NaplpsObject { id: Box::from(id), number }, timing, tracks)
    }

    /// `animateColor(entry, keyframes, timing)` (operation 315): the
    /// animation's id. The colour map is the page context's (section
    /// 3.1), which `naplps_operation` has checked.
    pub(in crate::host) fn naplps_animate_colour_start(&mut self, context: ContextId, value: &Value, path: &Path) -> Result<Reply, Reply> {
        let mut fields = Fields::of(value, path)?;
        let (entry, entry_path) = fields.required("entry")?;
        let entry = stream::entry_of(entry, &entry_path)?;
        let (keyframes, keyframes_path, timing) = animation::read_keyframes(
            &mut fields,
            |members| {
                let (colour, at) = members.required("color")?;
                Ok(vec![(Animated::Colour, stream::colour_of(colour, &at)?)])
            },
            COLOUR_KEYFRAME_MEMBERS,
        )?;
        fields.finish(&["entry", "keyframes", "timing"])?;
        let tracks = animation::tracks(keyframes, &keyframes_path, blend, |_| None)?;
        self.animation_start(context, Subject::NaplpsEntry(entry), timing, tracks)
    }

    /// Whether `owner`'s object `id` is still the object `number` an
    /// animation was started on, on a NAPLPS page.
    pub(in crate::host) fn naplps_animated(&self, owner: ContextId, id: &str, number: u16) -> bool {
        let cast = &self.naplps.cast;
        self.naplps.active && cast.object_place(owner, id).and_then(|place| cast.actors.get(place)).is_some_and(|actor| actor.number == number)
    }

    /// Sends the values of object `number` that changed from `sent`, as
    /// ANIMATE operations (AN ANIM-6): move (15) to the rectangle's whole
    /// dots, as `animation.move` writes them (section 7.11); show (5) or
    /// hide (6); frame (17), within the object's frames. Whether every
    /// change was sent.
    pub(in crate::host) fn naplps_animation_send(&mut self, number: u16, values: &[(Animated, [f64; 3])], sent: &mut animation::Sent) -> bool {
        let cast = &self.naplps.cast;
        let Some(place) = cast.actors.iter().position(|actor| actor.number == number) else { return false };
        let Some(mut actor) = cast.actors.get(place).cloned() else { return false };
        let mut kinds = Vec::new();
        let mut wholes = Vec::new();
        let find = |property: Animated| values.iter().find_map(|(held, [value, ..])| (*held == property).then_some(*value));
        let (x, y) = (find(Animated::X), find(Animated::Y));
        if x.is_some() || y.is_some() {
            let [own_x, own_y, width, height] = actor.unit.unwrap_or_default();
            let rectangle = [x.unwrap_or(own_x), y.unwrap_or(own_y), width, height];
            let (left, top, _, _) = record_dots(rectangle);
            let (left, top) = (dots(left), dots(top));
            let moved = [(Animated::X, [i64::from(left), 0, 0]), (Animated::Y, [i64::from(top), 0, 0])];
            if moved.iter().any(|(property, whole)| animation::changed(sent, *property, *whole)) {
                (actor.x, actor.y, actor.unit) = (left, top, Some(rectangle));
                kinds.push(OperationKind::Move { relative: false, x: left, y: top });
                wholes.extend(moved);
            }
        }
        if let Some(shown) = find(Animated::Shown) {
            let shown = shown >= 1.0;
            let whole = [i64::from(shown), 0, 0];
            if animation::changed(sent, Animated::Shown, whole) {
                actor.shown = shown;
                kinds.push(if shown { OperationKind::Show } else { OperationKind::Hide });
                wholes.push((Animated::Shown, whole));
            }
        }
        if let Some(frame) = find(Animated::Frame) {
            let frame = u8::try_from(animation::whole_within(frame, 0, last_frame(&actor))).unwrap_or_default();
            let whole = [i64::from(frame), 0, 0];
            if animation::changed(sent, Animated::Frame, whole) {
                (actor.frame, actor.cycle) = (frame, None);
                kinds.push(OperationKind::Frame(frame));
                wholes.push((Animated::Frame, whole));
            }
        }
        if kinds.is_empty() {
            return true;
        }
        // The step's operations and the host's bytes, as a script's own
        // ANIMATE operations meet them; all of this tick's or none.
        let operations = kinds.len();
        if cast.operations.len().saturating_add(operations) > MAX_ANIMATE_OPERATIONS
            || self.room(operations.saturating_mul(size_of::<Operation>()), operations.saturating_mul(size_of::<Operation>())).is_err()
        {
            return false;
        }
        let cast = &mut self.naplps.cast;
        cast.operations.extend(kinds.into_iter().map(|kind| Operation { target: AnimateTarget::object(number), kind }));
        if let Some(held) = cast.actors.get_mut(place) {
            *held = actor;
        }
        for (property, whole) in wholes {
            animation::note_sent(sent, property, whole);
        }
        true
    }

    /// Sets colour-map entry `entry` to the colour in `values` when the
    /// colour the receiver would read changed from `sent`: SELECT COLOR
    /// and SET COLOR (clauses 5.3.2.6 and 5.3.2.5), appended to the
    /// picture stream. Whether it was sent.
    pub(in crate::host) fn naplps_animation_colour(&mut self, entry: u8, values: &[(Animated, [f64; 3])], sent: &mut animation::Sent) -> bool {
        let Some((_, colour)) = values.iter().find(|(property, _)| *property == Animated::Colour) else { return true };
        let colour = colour.map(|primary| primary.clamp(0.0, 1.0));
        let read = stream::colour_read(colour, self.naplps.state.lengths);
        let whole = read.map(i64::from);
        if !animation::changed(sent, Animated::Colour, whole) {
            return true;
        }
        let written = self.naplps_write(|encoder| {
            encoder.set_entry(entry, colour);
            Ok(())
        });
        if written.is_err() {
            return false;
        }
        animation::note_sent(sent, Animated::Colour, whole);
        true
    }
}

/// The animated properties a script's own change of these object fields
/// writes (section 3.9, one writer a property): `x`, `y`, `shown`, and
/// the frame list.
pub(super) fn written_by(value: &Value) -> Vec<Animated> {
    let mut written = Vec::new();
    for (name, property) in [("x", Animated::X), ("y", Animated::Y), ("shown", Animated::Shown), ("frames", Animated::Frame)] {
        if value.member(name).is_some() {
            written.push(property);
        }
    }
    written
}

#[cfg(test)]
mod tests;
