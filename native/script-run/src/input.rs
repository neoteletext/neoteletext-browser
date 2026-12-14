//! The input script (`--input FILE`, script-api.md section 16): every
//! event of section 4.2, each on the tick it is given. One event a line:
//!
//! ```text
//! TICK kind fields
//! ```
//!
//! `TICK` is the tick whose step carries the event, counted from 0, and
//! never goes down from one line to the next. A line that is empty or
//! begins with `#` is skipped. The kinds, with `[...]` optional:
//!
//! | Line | Event |
//! |---|---|
//! | `keydown NAME [shift] [ctrl] [alt] [meta] [repeat]` | `keydown` |
//! | `keyup NAME [shift] [ctrl] [alt] [meta] [lost]` | `keyup` |
//! | `key NAME [shift] [ctrl] [alt] [meta]` | a `keydown` and its `keyup` |
//! | `text TEXT` | `text`; the rest of the line, with `\n`, `\t`, `\s` and `\\` |
//!
//! A key's `NAME` is read with the escapes a `text` line reads, so that a
//! key whose name is no word can be given: the space bar, whose W3C UI
//! Events key value is one space, is `\s` (TODO-7415).
//! | `pointer ACTION X Y [button=N] [buttons=N] [type=mouse\|touch\|pen] [id=N] [secondary] [thing=H] [local=X,Y] [under=H,H,...]` | `pointerdown`, `pointerup`, `pointermove`, `pointerenter`, `pointerleave`, `pointercancel` for the actions `down`, `up`, `move`, `enter`, `leave`, `cancel` |
//! | `wheel DX DY [thing=H] [at=X,Y] [local=X,Y]` | `wheel`: the amounts in 1/120ths of a wheel step, as the browser sends them (`WHEEL_UNITS_PER_LINE`), so that a smooth device's fractions are given; the pointer at X,Y of the renderer's coordinates, and at the local X,Y of the thing. A line that names no thing is sent as the decoder sends the viewer's wheel: to the thing at X,Y that the scripts made to take the wheel, detectable or not, with the place within it, and not at all where there is none (sections 4.2 and 4.3); `thing=H` gives the thing as written |
//! | `focus`, `blur` | `focus`, `blur` |
//! | `hide`, `show` | `visibilitychange`: the tab hidden (the step is the last before the pause), or shown again |
//! | `navigate CAUSE DESTINATION` | `navigate`; the cause is `script`, `link`, `key` or `browser` |
//! | `ui H WHAT [JSON]` | a component's event (section 8) |
//! | `close` | the contexts close and the run ends after this tick |
//!
//! And what a decoder reports to a script of what its renderer did, so
//! that a script's handling of each can be tested with no renderer:
//!
//! | Line | Report |
//! |---|---|
//! | `painted H` | `painted` on the thing `H` |
//! | `cycleend H` | `cycleend` on the thing `H` |
//! | `cue VOICE CUE`, `ended VOICE` | `cue` and `ended` on `nt.sound` |
//! | `fault CODE BOUND` | `fault` |
//! | `bounds H X Y WIDTH HEIGHT` | a tracked drawing's bounds |
//!
//! A thing is named by its handle number, as the developer view writes
//! it; `x` and `y` are in the renderer's own units (section 4.4). The
//! browser's developer view records a session in this form.

use core::fmt::Write as _;

use decoder::scripts::manifest::Manifest;
use neoteletext_script::limits::{MAX_KEY_NAME_BYTES, MAX_POINTER_OBJECTS, MAX_TEXT_EVENT_BYTES, MAX_URL_BYTES};
use neoteletext_script::ops::{KeyBit, NavigateCause, PointerAction};
use protocol::script::{Bounds, Event, EventKind, FaultReport, MAX_BOUND_NAME_BYTES, MAX_EVENT_PAYLOAD_BYTES, SoundReport};

use crate::limits::{KEY_HOLD_TICKS, KEY_SPACING_TICKS, MAX_INPUT_BYTES, MAX_INPUT_EVENTS, MAX_INPUT_LINE_BYTES, MAX_TICKS};

/// Where a pointer event's first number holds its button: bits 4 to 7,
/// above the action (DEC-7334's packing of event 5, which the script
/// library's prelude unpacks; the runner's tests give an event through
/// the prelude and read every field back).
pub const POINTER_BUTTON_SHIFT: u32 = 4;
/// The most a button number is: four bits.
pub const MAX_POINTER_BUTTON: i32 = 15;
/// Where it holds the pointer's type: bits 8 and 9.
pub const POINTER_TYPE_SHIFT: u32 = 8;
/// The bit that says the pointer is the primary one.
pub const POINTER_PRIMARY_BIT: i32 = 1 << 10;
/// The pointer types, by their codes: `mouse` 0, `touch` 1, `pen` 2.
pub const POINTER_TYPES: [&str; 3] = ["mouse", "touch", "pen"];

/// One thing an input script puts on a tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// An event the step carries.
    Event(Event),
    /// A pointer event, which the runner completes as the decoder does
    /// before the step carries it: the things under it when the line
    /// names none, and its place within the thing hit unless the line
    /// gives it with `local=` (section 4.4).
    Pointer {
        /// The event as the line gives it.
        event: Event,
        /// Whether the line gave `local=`.
        local_given: bool,
    },
    /// A wheel event, which the runner completes as the decoder does
    /// when the line names no thing: given to the thing under it that
    /// takes the wheel, with its place within it unless the line gives
    /// that with `local=`, and dropped where no such thing is (sections
    /// 4.2 and 4.3).
    Wheel {
        /// The event as the line gives it.
        event: Event,
        /// Whether the line gave `thing=`.
        thing_given: bool,
        /// Whether the line gave `local=`.
        local_given: bool,
    },
    /// The tab is hidden: this step is the last before the pause.
    Hide,
    /// The tab is shown again.
    Show,
    /// The contexts close after this tick, and the run ends.
    Close,
    /// A watched thing was painted.
    Painted(i32),
    /// A thing's cycle ended.
    CycleEnded(i32),
    /// A voice's cue or end.
    Sound(SoundReport),
    /// A bound the decoder held the script to.
    Fault(FaultReport),
    /// A tracked drawing's bounds.
    Bounds(Bounds),
}

/// How `render --keys` names the space bar.
pub const SPACE_NAME: &str = "Space";

/// The bits of a pointer event's first number that hold its action.
pub const POINTER_ACTION_MASK: i32 = (1 << POINTER_BUTTON_SHIFT) - 1;

/// An input script, read: its items in the order written, each with its
/// tick, the ticks never going down.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputScript {
    /// The items.
    pub items: Vec<(u64, Item)>,
}

impl InputScript {
    /// The keys `render --keys` presses, each held for
    /// [`KEY_HOLD_TICKS`], as a person's finger holds it, so that an
    /// instrument a key plays sounds; [`KEY_SPACING_TICKS`] apart, the
    /// first that long after the page opens, once its scripts have had
    /// their first steps.
    ///
    /// Each is given as the browser gives a viewer's key to the page's
    /// scripts, whose `manifests` say what they claim (section 4.6):
    /// - its `keydown` and `keyup` only when a manifest names the key, as
    ///   the decoder gives a key (`decoder::scripts::Scripts::input`);
    /// - what the key types, as a `text` event after its `keydown`, when a
    ///   manifest claims text, whether or not one names the key, as the
    ///   trusted core's gate gives it (`neoteletext::script_gate`,
    ///   `Gate::input`) and the decoder passes it on (`ScriptOrder::Text`).
    ///   A key types its own name when that is one character that is not
    ///   a control character; a named key such as `ArrowLeft` or `Enter`
    ///   types nothing.
    ///
    /// So a focused field is typed into as in the browser, and its caret
    /// moved by the arrows a manifest claims (TODO-7967).
    ///
    /// # Errors
    /// A name the input script's reader refuses, said by it.
    pub fn of_keys(keys: &[String], manifests: &[&Manifest]) -> Result<Self, String> {
        let claims_text = manifests.iter().any(|manifest| manifest.text);
        let mut text = String::new();
        for (index, given) in keys.iter().enumerate() {
            let tick = u64::try_from(index).unwrap_or(u64::MAX).saturating_add(1).saturating_mul(KEY_SPACING_TICKS);
            // The space bar's key value is one space (W3C UI Events), which
            // a comma-separated list cannot hold: it is given as `Space`.
            let name = if given == SPACE_NAME { " " } else { given.as_str() };
            let written = escaped(name);
            let claimed = manifests.iter().any(|manifest| manifest.keys.iter().any(|key| key == name));
            let mut characters = name.chars();
            let types = matches!((characters.next(), characters.next()), (Some(character), None) if !character.is_control());
            if claimed {
                let _ = writeln!(text, "{tick} keydown {written}");
            }
            if claims_text && types {
                let _ = writeln!(text, "{tick} text {written}");
            }
            if claimed {
                let _ = writeln!(text, "{} keyup {written}", tick.saturating_add(KEY_HOLD_TICKS));
            }
        }
        parse(text.as_bytes())
    }

    /// The tick of the last item, when there is one.
    #[must_use]
    pub fn last_tick(&self) -> Option<u64> {
        self.items.last().map(|(tick, _)| *tick)
    }

    /// The items of `tick`, in the order written.
    pub fn at(&self, tick: u64) -> impl Iterator<Item = &Item> {
        let start = self.items.partition_point(|(at, _)| *at < tick);
        self.items.iter().skip(start).take_while(move |(at, _)| *at == tick).map(|(_, item)| item)
    }
}

fn whole(word: &str, what: &str) -> Result<i32, String> {
    word.parse::<i32>().map_err(|_| format!("{what} `{word}` is not a whole number"))
}

fn text_event(kind: EventKind, numbers: [i32; 4], text: &str) -> Event {
    Event { kind, numbers, payload: text.as_bytes().to_vec() }
}

/// A key line's name and modifier bits; `last` names the one word a
/// `keydown` (`repeat`) or a `keyup` (`lost`) may add.
fn key(words: &[&str], last: Option<&str>) -> Result<(String, i32), String> {
    let (name, modifiers) = words.split_first().ok_or("a key line names its key")?;
    let name = unescaped(name)?;
    if name.is_empty() || name.len() > MAX_KEY_NAME_BYTES {
        return Err(format!("MAX_KEY_NAME_BYTES: the key name `{name}` is not 1 to {MAX_KEY_NAME_BYTES} bytes"));
    }
    let mut bits = 0;
    for word in modifiers {
        bits |= match *word {
            "shift" => KeyBit::SHIFT.number(),
            "ctrl" => KeyBit::CTRL.number(),
            "alt" => KeyBit::ALT.number(),
            "meta" => KeyBit::META.number(),
            other if Some(other) == last => KeyBit::REPEAT_OR_LOST.number(),
            other => return Err(format!("`{other}` is not a modifier this key line takes")),
        };
    }
    Ok((name, bits))
}

/// `text` written with the escapes [`unescaped`] reads, so that a line
/// holds it whole: a space as `\s`, since a line's words are split at
/// spaces and its end trimmed.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            ' ' => out.push_str("\\s"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

/// The text of a `text` line, its escapes read.
fn unescaped(text: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        out.push(match characters.next() {
            Some('n') => '\n',
            Some('t') => '\t',
            Some('s') => ' ',
            Some('\\') => '\\',
            _ => return Err("a `\\` in text is followed by `n`, `t`, `s` or `\\`".into()),
        });
    }
    Ok(out)
}

fn handles(list: &str) -> Result<Vec<i32>, String> {
    list.split(',').map(|word| whole(word, "the handle")).collect()
}

/// A wheel line's item.
fn wheel(words: &[&str]) -> Result<Item, String> {
    let [delta_x, delta_y, options @ ..] = words else { return Err("a wheel line is `wheel DX DY [thing=H] [at=X,Y] [local=X,Y]`".into()) };
    let (mut thing, mut at, mut local) = (None, (0, 0), None);
    for option in options {
        match option.split_once('=') {
            Some(("thing", value)) => thing = Some(whole(value, "the thing's handle")?),
            Some(("at", value)) => at = pair(value, "`at=` takes X,Y")?,
            Some(("local", value)) => local = Some(pair(value, "`local=` takes X,Y")?),
            _ => return Err(format!("`{option}` is not an option of a wheel line: thing=H, at=X,Y or local=X,Y")),
        }
    }
    let (thing_given, local_given) = (thing.is_some(), local.is_some());
    let (thing, local) = (thing.unwrap_or(0), local.unwrap_or((0, 0)));
    // The decoder's payload (section 4.2: a wheel event carries the
    // pointer's fields): the mouse's pointer id, its place, its place
    // within the thing.
    let ints = [decoder::scripts::events::POINTER_ID, at.0, at.1, local.0, local.1];
    let event = Event {
        kind: EventKind::Wheel,
        numbers: [whole(delta_x, "the wheel's x")?, whole(delta_y, "the wheel's y")?, thing, 0],
        payload: ints.into_iter().flat_map(i32::to_be_bytes).collect(),
    };
    Ok(Item::Wheel { event, thing_given, local_given })
}

/// Reads `X,Y` of a line's option.
fn pair(value: &str, what: &str) -> Result<(i32, i32), String> {
    let (x, y) = value.split_once(',').ok_or(what)?;
    Ok((whole(x, "the x")?, whole(y, "the y")?))
}

fn pointer(words: &[&str]) -> Result<Item, String> {
    let [action, x, y, options @ ..] = words else { return Err("a pointer line is `pointer ACTION X Y` and its options".into()) };
    let action = match *action {
        "down" => PointerAction::DOWN,
        "up" => PointerAction::UP,
        "move" => PointerAction::MOVE,
        "enter" => PointerAction::ENTER,
        "leave" => PointerAction::LEAVE,
        "cancel" => PointerAction::CANCEL,
        other => return Err(format!("`{other}` is not a pointer action: down, up, move, enter, leave or cancel")),
    };
    let (mut button, mut buttons, mut kind, mut id, mut primary, mut thing, mut local, mut under) = (0, 0, 0, 1, true, 0, None, Vec::new());
    for option in options {
        match option.split_once('=') {
            None if *option == "secondary" => primary = false,
            Some(("button", value)) => {
                button = whole(value, "the button")?;
                if !(0..=MAX_POINTER_BUTTON).contains(&button) {
                    return Err(format!("the button {button} is not 0 to {MAX_POINTER_BUTTON}"));
                }
            }
            Some(("buttons", value)) => buttons = whole(value, "the buttons")?,
            Some(("type", value)) => {
                let code =
                    POINTER_TYPES.iter().position(|name| *name == value).ok_or_else(|| format!("`{value}` is not a pointer type: mouse, touch or pen"))?;
                kind = i32::try_from(code).unwrap_or(0);
            }
            Some(("id", value)) => id = whole(value, "the pointer id")?,
            Some(("thing", value)) => thing = whole(value, "the thing's handle")?,
            Some(("local", value)) => {
                let (local_x, local_y) = value.split_once(',').ok_or("`local=` takes X,Y")?;
                local = Some((whole(local_x, "the local x")?, whole(local_y, "the local y")?));
            }
            Some(("under", value)) => {
                under = handles(value)?;
                if under.len() > MAX_POINTER_OBJECTS {
                    return Err(format!("MAX_POINTER_OBJECTS: `under=` names more than {MAX_POINTER_OBJECTS} things"));
                }
            }
            _ => return Err(format!("`{option}` is not an option of a pointer line")),
        }
    }
    let first = action.number() | (button << POINTER_BUTTON_SHIFT) | (kind << POINTER_TYPE_SHIFT) | if primary { POINTER_PRIMARY_BIT } else { 0 };
    let (local_x, local_y) = local.unwrap_or_default();
    let ints = [id, buttons, local_x, local_y].into_iter().chain(under);
    let event = Event {
        kind: EventKind::Pointer,
        numbers: [first, whole(x, "the pointer's x")?, whole(y, "the pointer's y")?, thing],
        payload: ints.flat_map(i32::to_be_bytes).collect(),
    };
    Ok(Item::Pointer { event, local_given: local.is_some() })
}

fn voice(word: &str) -> Result<u8, String> {
    word.parse::<u8>().map_err(|_| format!("the voice `{word}` is not a small whole number"))
}

/// The items of one line's kind and fields.
fn items(kind: &str, rest: &str) -> Result<Vec<Item>, String> {
    let words: Vec<&str> = rest.split_ascii_whitespace().collect();
    let event = |event: Event| Ok(vec![Item::Event(event)]);
    let plain = |kind: EventKind| Event { kind, numbers: [0; 4], payload: Vec::new() };
    let none = |item: Item| if words.is_empty() { Ok(vec![item]) } else { Err(format!("`{kind}` takes no fields")) };
    match kind {
        "keydown" => {
            let (name, bits) = key(&words, Some("repeat"))?;
            event(text_event(EventKind::KeyDown, [bits, 0, 0, 0], &name))
        }
        "keyup" => {
            let (name, bits) = key(&words, Some("lost"))?;
            event(text_event(EventKind::KeyUp, [bits, 0, 0, 0], &name))
        }
        "key" => {
            let (name, bits) = key(&words, None)?;
            Ok(vec![Item::Event(text_event(EventKind::KeyDown, [bits, 0, 0, 0], &name)), Item::Event(text_event(EventKind::KeyUp, [bits, 0, 0, 0], &name))])
        }
        "text" => {
            let text = unescaped(rest)?;
            if text.is_empty() || text.len() > MAX_TEXT_EVENT_BYTES {
                return Err(format!("MAX_TEXT_EVENT_BYTES: the text is not 1 to {MAX_TEXT_EVENT_BYTES} bytes"));
            }
            event(text_event(EventKind::Text, [0; 4], &text))
        }
        "pointer" => Ok(vec![pointer(&words)?]),
        "wheel" => Ok(vec![wheel(&words)?]),
        "focus" => none(Item::Event(plain(EventKind::Focus))),
        "blur" => none(Item::Event(plain(EventKind::Blur))),
        "hide" => none(Item::Hide),
        "show" => none(Item::Show),
        "close" => none(Item::Close),
        "navigate" => {
            let [cause, destination] = words.as_slice() else { return Err("a navigate line is `navigate CAUSE DESTINATION`".into()) };
            let cause = match *cause {
                "script" => NavigateCause::SCRIPT,
                "link" => NavigateCause::LINK,
                "key" => NavigateCause::KEY,
                "browser" => NavigateCause::BROWSER,
                other => return Err(format!("`{other}` is not a cause: script, link, key or browser")),
            };
            if destination.len() > MAX_URL_BYTES {
                return Err(format!("MAX_URL_BYTES: the destination is longer than {MAX_URL_BYTES} bytes"));
            }
            event(text_event(EventKind::Navigate, [cause.number(), 0, 0, 0], destination))
        }
        "ui" => {
            let (handle, after) = rest.split_once(' ').unwrap_or((rest, ""));
            let (what, value) = after.trim_start().split_once(' ').unwrap_or((after.trim_start(), ""));
            if value.len() > MAX_EVENT_PAYLOAD_BYTES {
                return Err(format!("MAX_EVENT_PAYLOAD_BYTES: the value is longer than {MAX_EVENT_PAYLOAD_BYTES} bytes"));
            }
            event(text_event(EventKind::Ui, [whole(handle, "the component's handle")?, whole(what, "the component event's number")?, 0, 0], value.trim()))
        }
        "painted" | "cycleend" => {
            let [handle] = words.as_slice() else { return Err(format!("a {kind} line is `{kind} H`")) };
            let handle = whole(handle, "the thing's handle")?;
            Ok(vec![if kind == "painted" { Item::Painted(handle) } else { Item::CycleEnded(handle) }])
        }
        "cue" => {
            let [voice_word, cue] = words.as_slice() else { return Err("a cue line is `cue VOICE CUE`".into()) };
            Ok(vec![Item::Sound(SoundReport::Cue { voice: voice(voice_word)?, cue: whole(cue, "the cue")? })])
        }
        "ended" => {
            let [voice_word] = words.as_slice() else { return Err("an ended line is `ended VOICE`".into()) };
            Ok(vec![Item::Sound(SoundReport::Ended { voice: voice(voice_word)? })])
        }
        "fault" => {
            let [code, bound] = words.as_slice() else { return Err("a fault line is `fault CODE BOUND`".into()) };
            let named = |byte: u8| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_';
            if bound.len() > MAX_BOUND_NAME_BYTES || !bound.bytes().all(named) {
                return Err(format!("the bound `{bound}` is not a name in capitals of at most {MAX_BOUND_NAME_BYTES} bytes"));
            }
            Ok(vec![Item::Fault(FaultReport { code: whole(code, "the fault's code")?, bound: (*bound).to_owned() })])
        }
        "bounds" => {
            let [handle, x, y, width, height] = words.as_slice() else { return Err("a bounds line is `bounds H X Y WIDTH HEIGHT`".into()) };
            Ok(vec![Item::Bounds(Bounds {
                handle: whole(handle, "the drawing's handle")?,
                x: whole(x, "x")?,
                y: whole(y, "y")?,
                width: whole(width, "the width")?,
                height: whole(height, "the height")?,
            })])
        }
        other => Err(format!("`{other}` is not a kind of input line")),
    }
}

/// Reads an input script.
///
/// # Errors
/// The first line that is wrong, by its number, and why.
pub fn parse(bytes: &[u8]) -> Result<InputScript, String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(format!("the input script is longer than {MAX_INPUT_BYTES} bytes"));
    }
    let text = core::str::from_utf8(bytes).map_err(|_| "the input script is not UTF-8")?;
    let mut script = InputScript::default();
    let mut last = 0_u64;
    for (index, line) in text.lines().enumerate() {
        let number = index.saturating_add(1);
        let fail = |why: String| format!("line {number} of the input script: {why}");
        if line.len() > MAX_INPUT_LINE_BYTES {
            return Err(fail(format!("longer than {MAX_INPUT_LINE_BYTES} bytes")));
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let (tick, after) = line.split_once(' ').ok_or_else(|| fail("a line is `TICK kind fields`".into()))?;
        let tick = tick
            .parse::<u64>()
            .ok()
            .filter(|tick| *tick < MAX_TICKS)
            .ok_or_else(|| fail(format!("`{tick}` is not a tick from 0 to {}", MAX_TICKS.saturating_sub(1))))?;
        if tick < last {
            return Err(fail(format!("tick {tick} comes after tick {last}: the ticks never go down")));
        }
        last = tick;
        let (kind, rest) = after.split_once(' ').unwrap_or((after, ""));
        for item in items(kind, rest).map_err(fail)? {
            if script.items.len() >= MAX_INPUT_EVENTS {
                return Err(fail(format!("more than {MAX_INPUT_EVENTS} events")));
            }
            script.items.push((tick, item));
        }
    }
    Ok(script)
}
