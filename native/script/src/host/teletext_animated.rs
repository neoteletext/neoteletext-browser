//! Host-run animation on teletext pages (script-api.md sections 3.9 and
//! 5.7; operation 166 of section 10.2): `animate` sends ANIMATE moves,
//! shows, hides and frames of a sprite each tick from `TeletextKeyframe`s,
//! with no script running.
//!
//! The values go onto the sprite as the host holds it, and the step's
//! teletext fill tells the decoder what changed from what it was last
//! told, as a script's own operations are told (`Sprites::fill`): so the
//! sprite's `bounds`, `overlaps` and `hits` answer at this tick as the
//! animation has placed it, a `SPRITES` record declared again carries
//! the animated values, and the record's bounds on operations and
//! animation states are met as they are for a script's own operations.

use protocol::script::ContextId;

use super::animation::{self, Blend, Property as Animated, Subject};
use super::{Host, Payload, Reply};
use crate::json::{self, Fields, Path, Value};
use crate::teletext::sprites::limits::{MAX_ANIMATED_OBJECTS, SPRITE_COLUMN_REACH, SPRITE_ROW_REACH};
use crate::teletext::sprites::{SpriteOwn, WRITTEN_COLUMN, WRITTEN_FRAME, WRITTEN_ROW, WRITTEN_SHOWN};

/// The members of a `TeletextKeyframe` (the schema's).
const KEYFRAME_MEMBERS: &[&str] = &["offset", "row", "column", "shown", "frame", "easing"];
/// The call operation 166 serves, as an error names it.
const CALL: &str = "nt.teletext.animate";

/// How each property passes between keyframes: a row, a column and a
/// frame as whole numbers, since a sprite moves by cells (ANIM-7) and
/// shows whole frames; `shown` discretely.
const fn blend(property: Animated) -> Blend {
    match property {
        Animated::X | Animated::Y | Animated::Frame | Animated::Colour => Blend::Whole,
        Animated::Shown => Blend::Discrete,
    }
}

/// One number as a keyframe's value.
const fn value_of(value: f64) -> [f64; 3] {
    [value, 0.0, 0.0]
}

/// A whole number of the signed byte the `SPRITES` record carries, held
/// within `reach` either way (ANIM-7).
fn cell(value: f64, reach: i32) -> i8 {
    i8::try_from(animation::whole_within(value, i64::from(reach.saturating_neg()), i64::from(reach))).unwrap_or_default()
}

impl Host {
    /// `animate(id, keyframes, timing)` (operation 166) on `context`'s
    /// sprite: the animation's id.
    pub(super) fn teletext_animation_start(&mut self, context: ContextId, payload: Payload<'_>) -> Result<Reply, Reply> {
        let Payload::Text(bytes) = payload else { return Err(Reply::Type(format!("{CALL}: takes a JSON document"))) };
        let value: Value = json::parse(CALL, bytes)?;
        let path = Path::root(CALL);
        let mut fields = Fields::of(&value, &path)?;
        let (id, id_path) = fields.required("id")?;
        let id = json::text(id, &id_path)?;
        let (SpriteOwn { number, row, column, shown, frame, last_frame }, frame_room) =
            self.teletext.animation_own(context, id).ok_or_else(|| id_path.type_error(&format!("no sprite has the id {}", json::quote(id))))?;
        let (keyframes, keyframes_path, timing) = animation::read_keyframes(
            &mut fields,
            |members| {
                let mut values = Vec::new();
                if let Some((given, at)) = members.optional("row") {
                    let reach = i64::from(SPRITE_ROW_REACH);
                    values.push((
                        Animated::Y,
                        value_of(f64::from(i8::try_from(json::integer(given, &at, reach.saturating_neg(), reach, "MAX_SPRITE_ROW")?).unwrap_or_default())),
                    ));
                }
                if let Some((given, at)) = members.optional("column") {
                    let reach = i64::from(SPRITE_COLUMN_REACH);
                    let column = json::integer(given, &at, reach.saturating_neg(), reach, "MAX_SPRITE_COLUMN")?;
                    values.push((Animated::X, value_of(f64::from(i8::try_from(column).unwrap_or_default()))));
                }
                if let Some((given, at)) = members.optional("shown") {
                    values.push((Animated::Shown, value_of(f64::from(u8::from(json::boolean(given, &at)?)))));
                }
                if let Some((given, at)) = members.optional("frame") {
                    let frame = json::integer(given, &at, 0, i64::from(last_frame), "MAX_OBJECT_FRAMES")?;
                    values.push((Animated::Frame, value_of(f64::from(u8::try_from(frame).unwrap_or_default()))));
                }
                Ok(values)
            },
            KEYFRAME_MEMBERS,
        )?;
        fields.finish(&["id", "keyframes", "timing"])?;
        let own = |property: Animated| {
            Some(match property {
                Animated::X => value_of(f64::from(column)),
                Animated::Y => value_of(f64::from(row)),
                Animated::Shown => value_of(f64::from(u8::from(shown))),
                Animated::Frame => value_of(f64::from(frame)),
                Animated::Colour => return None,
            })
        };
        let tracks = animation::tracks(keyframes, &keyframes_path, blend, own)?;
        // A frame past the first is an animation state the receiver keeps
        // whatever is declared again, one of the page's few (ANIM-6), as
        // a script's own `frame` is.
        if tracks.iter().any(|(property, _)| *property == Animated::Frame) && !frame_room {
            return Err(keyframes_path.range(
                "MAX_ANIMATED_OBJECTS",
                &format!("a page's sprites and controls hold at most {MAX_ANIMATED_OBJECTS} animation states, and a frame or a cycle is one"),
            ));
        }
        self.animation_start(context, Subject::TeletextSprite { id: Box::from(id), number }, timing, tracks)
    }

    /// Ends the running animations of what the last teletext call
    /// wrote of its sprites (section 3.9: one writer a property).
    pub(super) fn teletext_written(&mut self) {
        for (number, written) in self.teletext.take_written() {
            let properties: Vec<Animated> =
                [(WRITTEN_COLUMN, Animated::X), (WRITTEN_ROW, Animated::Y), (WRITTEN_SHOWN, Animated::Shown), (WRITTEN_FRAME, Animated::Frame)]
                    .into_iter()
                    .filter(|(bit, _)| written & bit != 0)
                    .map(|(_, property)| property)
                    .collect();
            self.animation_written(&Subject::TeletextSprite { id: Box::from(""), number }, &properties);
        }
    }

    /// Sets the values of sprite `number` that changed from `sent`; the
    /// step's fill sends them as ANIMATE operations (ANIM-6): move (15),
    /// show (5) or hide (6), and frame (17). Every change is taken, so
    /// it is always all sent.
    pub(super) fn teletext_animation_send(&mut self, number: u16, values: &[(Animated, [f64; 3])], sent: &mut animation::Sent) -> bool {
        let find = |property: Animated| values.iter().find_map(|(held, [value, ..])| (*held == property).then_some(*value));
        let mut changed = |property: Animated, whole: i64| {
            let wholes = [whole, 0, 0];
            let news = animation::changed(sent, property, wholes);
            animation::note_sent(sent, property, wholes);
            news
        };
        let row = find(Animated::Y).map(|row| cell(row, SPRITE_ROW_REACH)).filter(|row| changed(Animated::Y, i64::from(*row)));
        let column = find(Animated::X).map(|column| cell(column, SPRITE_COLUMN_REACH)).filter(|column| changed(Animated::X, i64::from(*column)));
        let shown = find(Animated::Shown).map(|shown| shown >= 1.0).filter(|shown| changed(Animated::Shown, i64::from(*shown)));
        let frame = find(Animated::Frame)
            .map(|frame| u8::try_from(animation::whole_within(frame, 0, i64::from(u8::MAX))).unwrap_or_default())
            .filter(|frame| changed(Animated::Frame, i64::from(*frame)));
        self.teletext.animation_send(number, row, column, shown, frame);
        true
    }
}
