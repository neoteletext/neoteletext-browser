//! The host boundary's numbers (script-api.md sections 10.2 to 10.4):
//! every operation a script may ask of its host and every event the host
//! gives a context, each defined once, here. The prelude (`prelude.js`) is
//! given the same numbers by [`prelude`], which writes them in front of
//! it, so the two halves cannot disagree. A number is never reused; a
//! change is a new API version.

/// Defines a set of numbers: each name and number once.
macro_rules! numbered {
    ($(#[$meta:meta])* $kind:ident: $($(#[$doc:meta])* $name:ident = $number:literal,)*) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        #[repr(i32)]
        #[allow(non_camel_case_types, reason = "each name is the prelude's JavaScript constant, written as JavaScript writes constants")]
        pub enum $kind {
            $(
                $(#[$doc])*
                $name = $number,
            )*
        }

        impl $kind {
            /// Every one, with its name.
            pub const ALL: &[(&str, $kind)] = &[$((stringify!($name), $kind::$name),)*];

            /// The one numbered `number`.
            #[must_use]
            pub fn from_number(number: i32) -> Option<Self> {
                Self::ALL.iter().find(|(_, one)| *one as i32 == number).map(|(_, one)| *one)
            }

            /// Its number.
            #[must_use]
            pub const fn number(self) -> i32 {
                self as i32
            }
        }
    };
}

numbered! {
    /// An operation a script asks of its host (section 10.2): the shared
    /// core's, 1 to 21, and sound, 22 to 28 and 30 to 39 (version 3,
    /// section 3.5).
    Op:
    /// A log line: a level 0 to 4 and its text.
    LOG = 1,
    /// The context's tick count.
    NOW = 2,
    /// A field of `nt.page`, `nt.channel`, `nt.level` or `nt.version`.
    INFO = 3,
    /// Sets a timer: ticks and whether it repeats; gives its number.
    TIMER = 4,
    /// Cancels a timer.
    CANCEL = 5,
    /// The budget report, as JSON text the host writes.
    BUDGET = 6,
    /// Whether a claimed key is down (0) or went down this step (1).
    KEY_STATE = 7,
    /// The pointer as of this step: text `x,y,buttons,inside,h`.
    POINTER_STATE = 8,
    /// Sets the page's title.
    TITLE = 9,
    /// Asks the browser to go to another page.
    NAVIGATE = 10,
    /// Begins a scope; gives its number.
    SCOPE_BEGIN = 11,
    /// Stops assigning new things to a scope.
    SCOPE_LEAVE = 12,
    /// Removes everything in a scope.
    SCOPE_END = 13,
    /// A value of the shared store, or undefined.
    SHARED_GET = 14,
    /// Sets a value of the shared store: the key's length, then the key and the JSON text.
    SHARED_SET = 15,
    /// Deletes a key of the shared store.
    SHARED_DELETE = 16,
    /// The shared store's keys, as JSON text.
    SHARED_KEYS = 17,
    /// Random bytes from the context's cryptographic generator.
    RANDOM = 18,
    /// The time: text, milliseconds since the epoch, to the tick.
    CLOCK = 19,
    /// Minutes east of UTC.
    ZONE = 20,
    /// Tells the host a thing has, or no longer has, a listener for a kind of event.
    LISTEN = 21,
    /// Ramps an audio channel's gain: channel, gain, fade, at (version 3).
    SOUND_GAIN = 22,
    /// Messages of a form to a device: a system exclusive message, a
    /// patch, register writes, settings or a preset tone; local id, form,
    /// MIDI channel, at (version 3).
    SYNTH_SYSEX = 23,
    /// A context's whole watch list, or with one index and no payload the
    /// value the last step gave it (version 3).
    SOUND_WATCH = 24,
    /// Drops a device's messages scheduled and not yet due: local id
    /// (version 3, DEC-7904).
    SOUND_CLEAR = 25,
    /// A family's patch bytes from settings: code, variant; the settings
    /// as pairs of field number and value (version 3, DEC-7904).
    PATCH_PACK = 26,
    /// Settings from a family's patch bytes: code, variant; the bytes
    /// (version 3, DEC-7904).
    PATCH_UNPACK = 27,
    /// The sound commands both contexts used in this step (version 3,
    /// DEC-7904).
    SOUND_BUDGET = 28,
    /// Plays a sound on an audio channel: channel, sound, gain, flags,
    /// fade, duck, at; gives the local id of a local sound it starts, or 0.
    SOUND_PLAY = 30,
    /// Stops an audio channel and every device on it: channel, fade, at.
    SOUND_STOP = 31,
    /// Starts a device of a kind on an audio channel, with its setup
    /// list; gives its local id.
    SYNTH_START = 32,
    /// MIDI channel messages for a device: the first in the ints, any
    /// further as bytes, all at one `at`, all sent or none.
    SYNTH_MIDI = 33,
    /// A note and its off: local id, MIDI channel, key, velocity, length
    /// in tenths of a millisecond, at.
    SYNTH_NOTE = 34,
    /// A device's end: local id, fade, at.
    SYNTH_STOP = 35,
    /// Loads a sound file the manifest declared, by its name; gives the load's number (version 2).
    SOUND_LOAD = 36,
    /// Releases a load (version 2).
    SOUND_RELEASE = 37,
    /// Opens a stream of a stream file, by its name: voice, from, gain and flags; gives the stream's number (version 2).
    STREAM_OPEN = 38,
    /// Plays, pauses, seeks, stops or sets the gain of a stream (version 2).
    STREAM_CONTROL = 39,
    /// Parses an address against a base: the serialised address and where its components lie, or undefined.
    URL_PARSE = 40,
    /// Starts a fetch or an event stream: its flags and its body's length; its head. Gives its number.
    FETCH = 41,
    /// The next bytes of a request's body.
    FETCH_BODY = 42,
    /// Gives up a fetch or an event stream.
    FETCH_ABORT = 43,
    /// Makes room for more of an answer's body.
    FETCH_CREDIT = 44,
    /// Opens a socket: its address and subprotocols. Gives its number.
    WS_OPEN = 45,
    /// A piece of a message for a socket.
    WS_SEND = 46,
    /// Closes a socket: its code; its reason.
    WS_CLOSE = 47,
    /// Sets a component of an address, as the URL standard's setter of
    /// that name does (work package W2's number: section 10.2 has none
    /// for the setters, and 48 was free between the web's operations).
    URL_SET = 48,
    /// Decodes bytes in an encoding of the Encoding standard, names a label's encoding, or encodes a string as UTF-8.
    DECODE = 49,
    /// Components: makes one of a kind at an area, with its options as JSON; gives its handle.
    UI_CREATE = 60,
    /// Components: changes a component's options.
    UI_SET = 61,
    /// Components: removes a component.
    UI_REMOVE = 62,
    /// Components: gives a component the focus.
    UI_FOCUS = 63,
    /// Components: the names of the keys a kind uses, as JSON text.
    UI_KEYS = 64,
    /// Components: a component's value, as JSON text.
    UI_VALUE = 65,
    /// Components: offers a key, typed text or the pointer to a component; gives what it would do, as JSON text.
    UI_OFFER = 66,
    /// Components: carries out, or drops, what a component would do.
    UI_SETTLE = 67,
    /// Teletext: text on the page plane, its style's spacing attributes before it.
    TT_PUT = 100,
    /// Teletext: raw seven-bit codes on a row.
    TT_CODES = 101,
    /// Teletext: the whole plane, rows 1 to 23.
    TT_BLIT = 102,
    /// Teletext: the code of a cell of the host's plane.
    TT_AT = 103,
    /// Teletext: fills rows with spaces.
    TT_CLEAR = 104,
    /// Teletext: moves the rows of a band up or down.
    TT_SCROLL = 105,
    /// Teletext: the default screen and row colours and black background substitution.
    TT_SETTINGS = 106,
    /// Teletext: characters with non-spacing attributes on the overlay.
    TT_OVERLAY_PUT = 107,
    /// Teletext: colours a rectangle of the overlay.
    TT_OVERLAY_FILL = 108,
    /// Teletext: removes the overlay, wholly or in a rectangle.
    TT_OVERLAY_CLEAR = 109,
    /// Teletext: defines the next free Colour Map entry of 16 to 31.
    TT_COLOUR_DEFINE = 110,
    /// Teletext: redefines a Colour Map entry.
    TT_COLOUR_SET = 111,
    /// Teletext: makes a sprite of frames given as blocks' cells; gives its handle.
    TT_SPRITE = 112,
    /// Teletext: labels a sprite or a control.
    TT_LABEL = 113,
    /// Teletext: an animation operation on a sprite or a control.
    TT_ANIMATE = 114,
    /// Teletext: removes a sprite or a control.
    TT_REMOVE = 115,
    /// Teletext: declares a control.
    TT_CONTROL = 116,
    /// Teletext: the cells a text takes.
    TT_MEASURE = 117,
    /// Teletext: the languages the engine writes, as JSON text.
    TT_LANGUAGES = 118,
    /// Teletext: the receiver's presentation level.
    TT_LEVEL = 119,
    /// Teletext: a text as the cells of a block, three bytes a cell.
    TT_BLOCK_TEXT = 120,
    /// The teletext sixel bitmap: the rows it owns.
    BM_ROWS = 130,
    /// The sixel bitmap: fills the back buffer and frees its text cells.
    BM_CLEAR = 131,
    /// The sixel bitmap: one sixel of the back buffer.
    BM_SET = 132,
    /// The sixel bitmap: the colour of a sixel of the back buffer.
    BM_GET = 133,
    /// The sixel bitmap: a line.
    BM_LINE = 134,
    /// The sixel bitmap: a rectangle, filled or outlined.
    BM_RECT = 135,
    /// The sixel bitmap: a rectangle of sixels, one byte each.
    BM_BLIT = 136,
    /// The sixel bitmap: cells reserved for characters.
    BM_TEXT = 137,
    /// The sixel bitmap: shows the back buffer; the cells changed plus 65,536 times the cells that lost detail.
    BM_PRESENT = 138,
    /// ReGIS: names a colour and sets it; gives its entry.
    RG_COLOUR_DEFINE = 200,
    /// ReGIS: sets a colour entry.
    RG_COLOUR_SET = 201,
    /// ReGIS: makes a numbered drawing; gives its handle.
    RG_DRAWING = 202,
    /// ReGIS: sets a property of a drawing.
    RG_SET = 203,
    /// ReGIS: sets or removes a drawing's clip rectangle.
    RG_CLIP = 204,
    /// ReGIS: sets or removes a drawing's frame list.
    RG_FRAMES = 205,
    /// ReGIS: sets or removes a drawing's label.
    RG_LABEL = 206,
    /// ReGIS: defines a drawing's contents from a painter program.
    RG_DEFINE = 207,
    /// ReGIS: removes a drawing and its children.
    RG_REMOVE = 208,
    /// ReGIS: removes every drawing of the context.
    RG_CLEAR = 209,
    /// ReGIS: an animation operation on a drawing.
    RG_ANIMATE = 210,
    /// ReGIS: defines a macrograph (work package R2).
    RG_MACROGRAPH = 211,
    /// ReGIS: measures text (work package R2).
    RG_MEASURE = 212,
    /// ReGIS: a tracked drawing's rectangle as of the last step.
    RG_BOUNDS = 213,
    /// ReGIS: a property or other field of a drawing as the host holds it.
    RG_GET = 214,
    /// ReGIS: sets one property of many drawings: the drawings' handles, then as many values.
    RG_SET_MANY = 215,
    /// NAPLPS: defines a colour; its 24 bits and its name; gives its entry.
    NP_COLOUR_DEFINE = 300,
    /// NAPLPS: redefines a colour entry.
    NP_COLOUR_SET = 301,
    /// NAPLPS: an entry blinks to another, or (to -1) is steady.
    NP_BLINK = 302,
    /// NAPLPS: appends a painter program to the backdrop.
    NP_PAINT = 303,
    /// NAPLPS: starts a new generation with a painter program.
    NP_REPAINT = 304,
    /// NAPLPS: defines or redefines a symbol from a painter program; gives its handle.
    NP_SYMBOL = 305,
    /// NAPLPS: defines a DRCS character from a painter program; gives its handle.
    NP_DRCS = 306,
    /// NAPLPS: defines a texture from a painter program; gives its handle.
    NP_TEXTURE = 307,
    /// NAPLPS: makes or redefines an actor or a region; gives its handle.
    NP_ACTOR = 308,
    /// NAPLPS: labels an actor or a region.
    NP_LABEL = 309,
    /// NAPLPS: an animation operation on an actor or a region.
    NP_ANIMATE = 310,
    /// NAPLPS: removes an actor, a region or a symbol.
    NP_REMOVE = 311,
    /// NAPLPS: measures text; gives `width,height` in dots.
    NP_MEASURE = 312,
}

numbered! {
    /// An event the host gives a context (section 10.3). Event 22, the
    /// first press's `allowed`, is withdrawn (DEC-7746 item 1) and its
    /// number not reused.
    EventKind:
    /// A presentation tick the manifest asked for: the tick and how many were missed.
    TICK = 1,
    /// A claimed key went down: modifiers and repeat; the key's name.
    KEY_DOWN = 2,
    /// A claimed key came up: modifiers and lost; the key's name.
    KEY_UP = 3,
    /// Committed text.
    TEXT = 4,
    /// The pointer: action, button and type packed; x; y; the thing's handle.
    POINTER = 5,
    /// The wheel: delta x, delta y, the thing's handle.
    WHEEL = 6,
    /// The page took the keyboard.
    FOCUS = 7,
    /// The page lost the keyboard.
    BLUR = 8,
    /// The tab was hidden or shown.
    VISIBILITY = 9,
    /// A timer is due.
    TIMER = 10,
    /// The browser is about to go to another page.
    NAVIGATE = 11,
    /// A page is shown (the channel context only).
    PAGE_SHOW = 12,
    /// The page shown is left (the channel context only).
    PAGE_HIDE = 13,
    /// The context is closing.
    CLOSE = 14,
    /// The other context changed a key of the shared store.
    SHARED = 15,
    /// A watched thing was painted.
    PAINTED = 16,
    /// A thing's `once` cycle ended.
    CYCLE_END = 17,
    /// A cue point in a playing sound.
    SOUND_CUE = 18,
    /// A sound ended.
    SOUND_ENDED = 19,
    /// A renderer's fault.
    FAULT = 20,
    /// A component's event.
    UI = 21,
    /// What became of a load: its number, its result and its sounds' count; its sounds, or the bound passed (version 2).
    SOUND_LOADED = 23,
    /// A stream's state: its number and 256 times the state, its place, its length and what is held ahead; its label (version 2).
    STREAM_STATE = 24,
    /// Something of the context's sound was refused after it left: the
    /// audio channel, the local id, and what: 1 a start, 2 the queue, 3
    /// the budget (refused), 4 voices halved, 5 rendered ahead, 6 stopped,
    /// 7 restored (degraded; DEC-7888 as DEC-7904 item 7 adopts it).
    SOUND_REFUSED = 25,
    /// An answer's head: the request, the status, the response type and whether redirected; the address, status text and headers.
    FETCH_HEAD = 30,
    /// A piece of an answer's body.
    FETCH_CHUNK = 31,
    /// An answer's body is complete.
    FETCH_END = 32,
    /// A request, an event stream or a socket failed: which error the script is given.
    FETCH_FAILED = 33,
    /// Bytes of a request's body were written; with no bytes, the request may send more of its body.
    FETCH_SENT = 34,
    /// A socket is open: its subprotocol.
    WS_OPENED = 35,
    /// A piece of a socket's message: binary or text, and whether the last.
    WS_MESSAGE = 36,
    /// A socket closed: its code and whether cleanly; its reason.
    WS_CLOSED = 37,
    /// Bytes of a socket's messages were written.
    WS_SENT = 38,
    /// An event stream is open: its final address, or empty.
    SSE_OPENED = 39,
    /// An event of an event stream: the lengths of its type and of its last event ID; the type, the ID and the data.
    SSE_EVENT = 40,
    /// An event stream was lost and is being reconnected.
    SSE_RETRYING = 41,
    /// ReGIS: the last step's commit failed and its changes were
    /// discarded (section 6.2, "Commit"): the commit error's code and the
    /// drawing concerned; the drawings that are gone and those that are back.
    RG_COMMIT_FAILED = 50,
}

impl EventKind {
    /// Whether the kind is one of the network's (30 to 41), which the
    /// host makes from the web client's answers and no step carries.
    #[must_use]
    pub const fn is_network(self) -> bool {
        self.number() >= Self::FETCH_HEAD.number() && self.number() <= Self::SSE_RETRYING.number()
    }

    /// The kind a step's event names. Every kind a step can carry has its
    /// number here, the same number (the crate's tests compare them);
    /// event 22 is the host's own and no step carries it.
    #[must_use]
    pub const fn of(kind: protocol::script::EventKind) -> Self {
        use protocol::script::EventKind as Carried;
        match kind {
            Carried::Tick => Self::TICK,
            Carried::KeyDown => Self::KEY_DOWN,
            Carried::KeyUp => Self::KEY_UP,
            Carried::Text => Self::TEXT,
            Carried::Pointer => Self::POINTER,
            Carried::Wheel => Self::WHEEL,
            Carried::Focus => Self::FOCUS,
            Carried::Blur => Self::BLUR,
            Carried::Visibility => Self::VISIBILITY,
            Carried::Timer => Self::TIMER,
            Carried::Navigate => Self::NAVIGATE,
            Carried::PageShow => Self::PAGE_SHOW,
            Carried::PageHide => Self::PAGE_HIDE,
            Carried::Close => Self::CLOSE,
            Carried::Shared => Self::SHARED,
            Carried::Painted => Self::PAINTED,
            Carried::CycleEnd => Self::CYCLE_END,
            Carried::SoundCue => Self::SOUND_CUE,
            Carried::SoundEnded => Self::SOUND_ENDED,
            Carried::Fault => Self::FAULT,
            Carried::Ui => Self::UI,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two crates number the events of section 10.3 alike: each kind
    /// a step can carry has the number the script library gives it; the
    /// host's own are not carried, and the withdrawn event 22 is neither.
    #[test]
    fn a_steps_event_kinds_are_the_librarys_numbers() {
        use protocol::script::EventKind as Carried;
        for carried in Carried::ALL {
            assert_eq!(EventKind::of(*carried).number(), i32::from(carried.code()), "{carried:?}");
        }
        let own: Vec<EventKind> =
            EventKind::ALL.iter().map(|(_, kind)| *kind).filter(|kind| !Carried::ALL.iter().any(|carried| EventKind::of(*carried) == *kind)).collect();
        // The network's events are the host's own too: it makes them from the web client's answers.
        assert_eq!(
            own.iter().copied().filter(|kind| !kind.is_network()).collect::<Vec<_>>(),
            vec![EventKind::SOUND_LOADED, EventKind::STREAM_STATE, EventKind::SOUND_REFUSED, EventKind::RG_COMMIT_FAILED]
        );
        assert!(own.iter().filter(|kind| kind.is_network()).all(|kind| Carried::of(u8::try_from(kind.number()).unwrap()).is_err()));
        assert!(Carried::of(22).is_err(), "event 22 is withdrawn");
        assert!(!EventKind::ALL.iter().any(|(_, kind)| kind.number() == 22), "event 22 is withdrawn");
    }

    /// The kinds a script may start are every family and effect the
    /// batch's reader takes, the rule table's first to its last less the
    /// bank codec, each with every variant the engine's interface has, and
    /// each has its readable fields (section 3.5.3).
    #[test]
    fn the_kinds_are_every_family_and_variant() {
        use neoteletext_audio_instruments::watch;
        use neoteletext_rules::limits::{BANK_CODEC, FIRST_FAMILY, LAST_FAMILY, MAX_VARIANT};
        let mut expected = Vec::new();
        for code in (FIRST_FAMILY..=LAST_FAMILY).filter(|code| *code != BANK_CODEC) {
            for variant in 0..=MAX_VARIANT {
                if watch::fields(code, variant).is_some_and(|fields| !fields.is_empty()) {
                    expected.push((code, variant));
                }
            }
        }
        let kinds: Vec<(u8, u8)> = crate::host::sound::KINDS.iter().map(|kind| (kind.code, kind.variant)).collect();
        assert_eq!(kinds, expected);
    }

    /// Each TR-808 drum's name is at a key the engine's key map plays as
    /// that drum, and the sixteen names are sixteen drums (S808-3).
    #[test]
    fn drums_name_the_engines_keys() {
        use neoteletext_audio_instruments::synth808::patch::{Drum, drum_of_key};
        let expected = [
            Drum::BassDrum,
            Drum::RimShot,
            Drum::Snare,
            Drum::HandClap,
            Drum::LowTom,
            Drum::ClosedHat,
            Drum::MidTom,
            Drum::OpenHat,
            Drum::HighTom,
            Drum::Cymbal,
            Drum::Cowbell,
            Drum::HighConga,
            Drum::MidConga,
            Drum::LowConga,
            Drum::Maracas,
            Drum::Claves,
        ];
        let played: Vec<Option<Drum>> = DRUMS.iter().map(|(_, key)| drum_of_key(*key)).collect();
        assert_eq!(played, expected.map(Some).to_vec());
    }
}

numbered! {
    /// A field operation `INFO` gives (this session's numbering; section
    /// 10.2 names the fields without numbering them).
    Info:
    /// The host's highest API version.
    VERSION = 1,
    /// The context's level: 1 the channel's, 2 the page's.
    LEVEL = 2,
    /// The channel's address.
    CHANNEL_URL = 3,
    /// The channel's title.
    CHANNEL_TITLE = 4,
    /// The page's number, three hexadecimal digits.
    PAGE_NUMBER = 5,
    /// The page's sub-page, four hexadecimal digits, or undefined.
    PAGE_SUBPAGE = 6,
    /// The page file's address.
    PAGE_URL = 7,
    /// The page's renderer: `teletext`, `regis` or `naplps`.
    PAGE_RENDERER = 8,
    /// The page's title.
    PAGE_TITLE = 9,
    /// Whether the tab is hidden.
    HIDDEN = 10,
    // 11 was whether sound was allowed yet, withdrawn (DEC-7746 item 1).
    /// The API version the script's manifest names.
    API = 12,
    /// The script's own address.
    SCRIPT_URL = 13,
    /// The language text is encoded for.
    LANGUAGE = 14,
    /// The time the context started: text, milliseconds since the epoch.
    ORIGIN = 15,
}

numbered! {
    /// A property of a thing (section 10.4).
    Property:
    /// Its horizontal position.
    X = 1,
    /// Its vertical position.
    Y = 2,
    /// Whether it is shown.
    VISIBLE = 3,
    /// Its depth among its siblings.
    DEPTH = 4,
    /// Its layer.
    LAYER = 5,
    /// Its parent.
    PARENT = 6,
    /// What it draws.
    SOURCE = 7,
    /// Whether the pointer can hit it.
    DETECTABLE = 8,
    /// Its paint rate.
    PAINT_RATE = 9,
    /// Its look under the pointer.
    HOVER = 10,
    /// Its look while pressed.
    PRESSED = 11,
    /// Its alternative text.
    ALTERNATIVE = 12,
    /// Whether it takes the wheel.
    WHEEL = 13,
    /// Whether its bounds are reported.
    TRACK = 14,
}

numbered! {
    /// What operation `RG_GET` gives of a drawing beside the properties
    /// of section 10.4, which it gives by their own numbers (work package
    /// R1's numbering; the specification has no operation that reads).
    RegisField:
    /// Its clip rectangle: text `x,y,width,height`, or undefined.
    CLIP = 20,
    /// Its frame list: the frames' handles as text with commas between, or undefined.
    FRAMES = 21,
    /// Its label, or undefined.
    LABEL = 22,
    /// The frame last set.
    FRAME = 23,
    /// The look last forced: 0 none, 1 hover, 2 pressed, 3 alternative.
    LOOK = 24,
}

numbered! {
    /// A call of a ReGIS painter program (sections 6.3 and 10.2): one for
    /// each call of section 6.3's table, in its order from 1. Work
    /// package R1 encodes the first eight, `FILL` and `INK`; the rest are
    /// work package R2's.
    RegisPaint:
    /// `moveTo(x, y)`.
    MOVE_TO = 1,
    /// `moveBy(dx, dy)`.
    MOVE_BY = 2,
    /// `lineTo(x, y)`.
    LINE_TO = 3,
    /// `lineBy(dx, dy)`.
    LINE_BY = 4,
    /// `dot()`.
    DOT = 5,
    /// `polyline(points)`: the count of points, then each point's x and y.
    POLYLINE = 6,
    /// `polygon(points)`: as `POLYLINE`.
    POLYGON = 7,
    /// `rect(x, y, width, height)`.
    RECT = 8,
    /// `vector(digits, { multiplier })`.
    VECTOR = 9,
    /// `circle(radius)`.
    CIRCLE = 10,
    /// `circleThrough(x, y)`.
    CIRCLE_THROUGH = 11,
    /// `arc(cx, cy, degrees)`.
    ARC = 12,
    /// `curve(points, { closed })`.
    CURVE = 13,
    /// `fill(fn)`: the length of its body in whole numbers, then the body.
    FILL = 14,
    /// `ink(entry)`.
    INK = 15,
    /// `mode(m)`.
    MODE = 16,
    /// `negative(on)`.
    NEGATIVE = 17,
    /// `pattern(p, { multiplier })`.
    PATTERN = 18,
    /// `planes(mask)`.
    PLANES = 19,
    /// `shade(s)`.
    SHADE = 20,
    /// `text(string, options)`.
    TEXT = 21,
    /// `call(macrograph)`.
    CALL = 22,
    /// `raw(text)`: the fragment as a string (REQ-7711).
    RAW = 23,
}

numbered! {
    /// What a pointer event says the pointer did, in the low four bits of
    /// its first whole number (this session's packing; section 10.3 says
    /// only "action, button and type packed"): bits 4 to 7 hold the
    /// button, bits 8 and 9 the pointer's type (0 mouse, 1 touch, 2 pen)
    /// and bit 10 whether it is the primary pointer.
    PointerAction:
    /// A button or contact went down.
    DOWN = 1,
    /// It came up.
    UP = 2,
    /// The pointer moved.
    MOVE = 3,
    /// It entered a thing.
    ENTER = 4,
    /// It left a thing.
    LEAVE = 5,
    /// The press was taken away.
    CANCEL = 6,
}

numbered! {
    /// The bits of a key event's first whole number (this session's
    /// packing; section 10.3 says "modifiers and repeat" and "modifiers
    /// and lost").
    KeyBit:
    /// Shift is held.
    SHIFT = 1,
    /// Control is held.
    CTRL = 2,
    /// Alt is held.
    ALT = 4,
    /// Meta is held.
    META = 8,
    /// `KEY_DOWN`: the key repeats. `KEY_UP`: the release was not seen.
    REPEAT_OR_LOST = 16,
}

numbered! {
    /// The bits of what the prelude's dispatch function returns for an
    /// event (section 10.3: bit 0 is "the default was cancelled").
    DispatchBit:
    /// The default action was cancelled.
    CANCELLED = 1,
    /// A listener was called.
    HANDLED = 2,
    /// A listener threw.
    THREW = 4,
}

numbered! {
    /// What a `navigate` event says caused it.
    NavigateCause:
    /// A script's `nt.navigate`.
    SCRIPT = 1,
    /// A link of the page.
    LINK = 2,
    /// A key the page claimed.
    KEY = 3,
    /// The browser's own controls: never cancelable.
    BROWSER = 4,
}

numbered! {
    /// The handles of the two things every context has without making
    /// them: what operation `LISTEN` names as the target of the shared
    /// core's own events. Things the renderers add take positive numbers.
    Handle:
    /// `nt` itself.
    NT = 0,
    /// `nt.sound`.
    SOUND = -1,
}

/// The parts of the prelude beside the shared core. Every context's realm
/// runs them all ([`crate::Container::open`]); a choice of them is for
/// measuring what each costs a context's start (`tests/start.rs`, rdm
/// TODO-7386).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "four independent parts, each named where it is chosen")]
pub struct Parts {
    /// `nt.teletext` with the sixel bitmap and sprites.
    pub teletext: bool,
    /// `nt.regis`.
    pub regis: bool,
    /// `nt.naplps`.
    pub naplps: bool,
    /// The web APIs every context has: `TextEncoder`, `TextDecoder`, `URL`
    /// and `URLSearchParams`.
    pub web: bool,
    /// With `web`, the network's web APIs and the bundled streams, which
    /// only a context with `network: true` has (DEC-7863).
    pub network: bool,
}

impl Parts {
    /// Every part: a context with the network.
    pub const ALL: Self = Self { teletext: true, regis: true, naplps: true, web: true, network: true };
    /// Every part but the network's: a context without the network.
    pub const LOCAL: Self = Self { network: false, ..Self::ALL };
    /// The shared core alone.
    pub const CORE: Self = Self { teletext: false, regis: false, naplps: false, web: false, network: false };

    /// The parts a context gets: every part, and the network's only when
    /// its manifest says `network: true`.
    #[must_use]
    pub const fn for_context(network: bool) -> Self {
        if network { Self::ALL } else { Self::LOCAL }
    }
}

/// The whole prelude: the shared core and every part.
#[must_use]
pub fn prelude() -> String {
    prelude_of(Parts::ALL)
}

/// The prelude with the numbers and bounds in front of it, as a context's
/// realm runs it before any script: the shared core and the parts named.
/// A part left out leaves in its place only the names the core reads it
/// by, undefined.
#[must_use]
pub fn prelude_of(parts: Parts) -> String {
    use crate::limits;
    // One function holds the tables and the prelude, so that none of
    // their names is a global of the script's realm.
    let mut out = String::from("(function () {\n\"use strict\";\n");
    table(&mut out, "OP", &mut Op::ALL.iter().map(|(name, one)| (*name, i64::from(one.number()))));
    table(&mut out, "EV", &mut EventKind::ALL.iter().map(|(name, one)| (*name, i64::from(one.number()))));
    table(&mut out, "INFO", &mut Info::ALL.iter().map(|(name, one)| (*name, i64::from(one.number()))));
    table(&mut out, "PROP", &mut Property::ALL.iter().map(|(name, one)| (*name, i64::from(one.number()))));
    table(&mut out, "POINTER_ACTION", &mut PointerAction::ALL.iter().map(|(name, one)| (*name, i64::from(one.number()))));
    table(&mut out, "KEY_BIT", &mut KeyBit::ALL.iter().map(|(name, one)| (*name, i64::from(one.number()))));
    table(&mut out, "DISPATCH", &mut DispatchBit::ALL.iter().map(|(name, one)| (*name, i64::from(one.number()))));
    table(&mut out, "CAUSE", &mut NavigateCause::ALL.iter().map(|(name, one)| (*name, i64::from(one.number()))));
    table(&mut out, "HANDLE", &mut Handle::ALL.iter().map(|(name, one)| (*name, i64::from(one.number()))));
    kinds(&mut out);
    sid_addresses(&mut out);
    table(&mut out, "MIDI", &mut midi_numbers().into_iter());
    // The bounds the prelude itself needs: to round delays to ticks, to
    // cut a log line before it is sent, and to give the standard's errors
    // where a standard names one.
    let bounds: [(&str, i64); 18] = [
        ("TICKS_PER_SECOND", i64::try_from(limits::TICKS_PER_SECOND).unwrap_or(i64::MAX)),
        ("MAX_TIMER_TICKS", i64::from(limits::MAX_TIMER_TICKS)),
        ("MAX_LOG_CHARS", i64::try_from(limits::MAX_LOG_CHARS).unwrap_or(i64::MAX)),
        ("MAX_RANDOM_BYTES", i64::try_from(limits::MAX_RANDOM_BYTES).unwrap_or(i64::MAX)),
        ("MAX_GAIN", i64::from(limits::MAX_GAIN)),
        ("MIN_FADE_MS", i64::from(limits::MIN_FADE_MS)),
        ("AUDIO_CHANNELS", i64::from(limits::AUDIO_CHANNELS)),
        ("MAX_WATCHED", i64::try_from(limits::MAX_WATCHED).unwrap_or(i64::MAX)),
        ("REGISTER_IDS", i64::try_from(neoteletext_audio_instruments::synth6581::interface::REGISTER_IDS).unwrap_or(i64::MAX)),
        ("MIDI_CHANNELS", i64::from(limits::MIDI_CHANNELS)),
        ("MAX_MIDI_DATA", i64::from(limits::MAX_MIDI_DATA)),
        ("MAX_MIDI_BEND", i64::from(limits::MAX_MIDI_BEND)),
        ("SOUND_COMMAND_BUDGET", i64::try_from(limits::SOUND_COMMAND_BUDGET).unwrap_or(i64::MAX)),
        ("SCHEDULE_HORIZON_MS", i64::from(limits::SCHEDULE_HORIZON_MS)),
        ("AT_UNITS_PER_MS", i64::from(limits::AT_UNITS_PER_MS)),
        ("MOST_AT", i64::from(limits::MOST_AT)),
        ("MOST_NOTE_LENGTH_MS", i64::try_from(limits::MOST_NOTE_LENGTH_MS).unwrap_or(i64::MAX)),
        ("SID_REGISTERS", i64::try_from(neoteletext_audio_instruments::synth6581::interface::REGISTERS).unwrap_or(i64::MAX)),
    ];
    table(&mut out, "BOUND", &mut bounds.iter().copied());
    out.push_str(include_str!("prelude.js"));
    // The device layer of `nt.sound` (section 3.5), which reaches the host
    // only through the port the core gives it.
    out.push_str(include_str!("sound.js"));
    if parts.naplps {
        table(&mut out, "NP", &mut crate::host::naplps::program::table());
        table(&mut out, "NP_BOUND", &mut crate::host::naplps::prelude_bounds().into_iter());
        out.push_str(include_str!("host/naplps/prelude.js"));
    } else {
        out.push_str("\nfunction naplpsNow() { return undefined; }\n");
    }
    if parts.teletext {
        table(&mut out, "TT", &mut crate::teletext::prelude_numbers().iter().copied());
        table(&mut out, "TTB", &mut crate::teletext::bitmap::prelude_numbers().iter().copied());
        out.push_str(crate::teletext::bitmap::PRELUDE);
        out.push_str(crate::teletext::PRELUDE);
    } else {
        out.push_str("\nconst teletextApi = undefined;\n");
    }
    if parts.regis {
        table(&mut out, "RG_FIELD", &mut RegisField::ALL.iter().map(|(name, one)| (*name, i64::from(one.number()))));
        table(&mut out, "RG_PAINT", &mut RegisPaint::ALL.iter().map(|(name, one)| (*name, i64::from(one.number()))));
        table(&mut out, "RG_BOUND", &mut crate::host::regis_prelude_bounds().into_iter());
        out.push_str(include_str!("regis.js"));
    }
    // The components (work package U1) are the same on every renderer and
    // the core's dispatcher names them: every realm has them.
    table(&mut out, "UI", &mut crate::host::ui_prelude_numbers().into_iter());
    out.push_str(include_str!("ui.js"));
    if parts.web {
        // The web APIs (work package W2), inside the same function.
        crate::web::write_prelude(&mut out, parts.network);
    } else {
        // No event of the network reaches a realm without them.
        out.push_str("\nfunction webDispatch() { return 0; }\n");
    }
    out.push_str("\n})();\n");
    out
}

/// The MIDI 1.0 numbers the device layer sends by name (MIDI 1.0
/// detailed specification, Table 1 and Table 3), the engine's constants,
/// and the effects' controllers (effects.md section 3).
fn midi_numbers() -> Vec<(&'static str, i64)> {
    use neoteletext_audio_instruments::effects::interface::{INPUT_LEVEL_FIRST, TAKE_MASK};
    use neoteletext_audio_instruments::midi::{controller, status};
    [
        ("NOTE_OFF", status::NOTE_OFF),
        ("NOTE_ON", status::NOTE_ON),
        ("CONTROL_CHANGE", status::CONTROL_CHANGE),
        ("PROGRAM_CHANGE", status::PROGRAM_CHANGE),
        ("PITCH_BEND", status::PITCH_BEND),
        ("KEY_PRESSURE", status::KEY_PRESSURE),
        ("CHANNEL_PRESSURE", status::CHANNEL_PRESSURE),
        ("BANK_SELECT", controller::BANK_SELECT),
        ("BANK_SELECT_FINE", controller::BANK_SELECT_FINE),
        ("DATA_ENTRY", controller::DATA_ENTRY),
        ("DATA_ENTRY_FINE", controller::DATA_ENTRY_FINE),
        ("RPN_FINE", controller::RPN_FINE),
        ("RPN_COARSE", controller::RPN_COARSE),
        ("ALL_SOUND_OFF", controller::ALL_SOUND_OFF),
        ("RESET_ALL_CONTROLLERS", controller::RESET_ALL_CONTROLLERS),
        ("ALL_NOTES_OFF", controller::ALL_NOTES_OFF),
        ("INPUT_LEVEL_FIRST", INPUT_LEVEL_FIRST),
        ("TAKE_MASK", TAKE_MASK),
    ]
    .into_iter()
    .map(|(name, number)| (name, i64::from(number)))
    .collect()
}

/// Writes `KINDS`, section 3.5.6's record of every kind a script may
/// start, from the engine's tables: each kind's code, variant, family
/// document and readable fields (RULE-29), each field with its value on
/// the family's default patch (MIDI-61, as the engine's tracker starts it)
/// and whether it may be set after the start (TE-3); and the TR-808's
/// drums by name with the first key of each (S808-3), frozen. A field's
/// group, priority, unit and law are not published by the engine at its
/// pinned commit (gap M3 of section 3.5.13, TODO-7908).
fn kinds(out: &mut String) {
    use core::fmt::Write as _;
    use neoteletext_audio_instruments::effects::interface as effect;
    use neoteletext_audio_instruments::midi::Banks;
    use neoteletext_audio_instruments::watch;
    let quoted = |text: &str| format!("{text:?}");
    let banks = Banks::none();
    out.push_str("const KINDS = Object.freeze({");
    for kind in &crate::host::sound::KINDS {
        let _ = write!(
            out,
            "{}: Object.freeze({{ kind: {}, code: {}, variant: {}, document: {}, fields: Object.freeze([",
            kind.name,
            quoted(kind.name),
            kind.code,
            kind.variant,
            quoted(kind.document)
        );
        let tracker = watch::Watched::new(kind.code, kind.variant, &banks);
        let effect = crate::host::sound::is_effect(kind.code);
        for (number, field) in (0_u16..).zip(watch::fields(kind.code, kind.variant).unwrap_or(&[])) {
            let values: Vec<String> = field.values.iter().map(|value| quoted(value)).collect();
            let start = tracker.as_ref().and_then(|tracker| tracker.field(0, number, &banks)).unwrap_or(field.least);
            let settable = !effect || effect::settings(kind.code).get(usize::from(number)).is_none_or(|setting| setting.settable_after_start());
            let _ = write!(
                out,
                "Object.freeze({{ name: {}, least: {}, greatest: {}, values: Object.freeze([{}]), start: {start}, settable: {settable} }}),",
                quoted(api_name(kind.code, field.name)),
                field.least,
                field.greatest,
                values.join(",")
            );
        }
        out.push_str("]), drums: Object.freeze([");
        if kind.code == neoteletext_audio_instruments::midi::family::SYNTH808 {
            for (name, key) in DRUMS {
                let _ = write!(out, "Object.freeze({{ name: {}, key: {key} }}),", quoted(name));
            }
        }
        out.push_str("]) }),");
    }
    out.push_str("});\n");
}

/// A field's name in the API: the engine's, but where page-rules.md
/// appendix A renamed it ahead of the instruments' tables (6 December
/// 2026, DEC-7904 item 1): synth303's ACCENT and synth808's ACCENT LEVEL
/// knobs are `accent_level`, not `accent`, so that the knob's name does
/// not collide with a step's or a hit's accent. TODO-7908 renames them in
/// the tables, and this is then deleted.
fn api_name(code: u8, name: &'static str) -> &'static str {
    use neoteletext_audio_instruments::midi::family;
    if matches!(code, family::SYNTH303 | family::SYNTH808) && name == "accent" { "accent_level" } else { name }
}

/// The TR-808's drums in the API's words, each with the first of its keys
/// in S808-3 (section 3.5.7); `drums_name_the_engines_keys` holds each to
/// the engine's own key map.
const DRUMS: [(&str, u8); 16] = [
    ("bass_drum", 36),
    ("rim_shot", 37),
    ("snare_drum", 38),
    ("hand_clap", 39),
    ("low_tom", 41),
    ("closed_hi_hat", 42),
    ("mid_tom", 45),
    ("open_hi_hat", 46),
    ("high_tom", 48),
    ("cymbal", 49),
    ("cowbell", 56),
    ("high_conga", 62),
    ("mid_conga", 63),
    ("low_conga", 64),
    ("maracas", 70),
    ("claves", 75),
];

/// Writes `SID_ADDRESS`: the chip address each ASID register identifier
/// writes (S6581-11), so that the SID's own words write the identifier
/// the chip's register has.
fn sid_addresses(out: &mut String) {
    use neoteletext_audio_instruments::synth6581::interface::ADDRESS_OF_ID;
    let addresses: Vec<String> = ADDRESS_OF_ID.iter().map(u8::to_string).collect();
    out.push_str("const SID_ADDRESS = Object.freeze([");
    out.push_str(&addresses.join(","));
    out.push_str("]);\n");
}

/// Writes a table of numbers into the prelude: a frozen object of the
/// name given.
fn table(out: &mut String, name: &str, entries: &mut dyn Iterator<Item = (&str, i64)>) {
    use core::fmt::Write as _;
    let _ = write!(out, "const {name} = Object.freeze({{");
    for (key, number) in entries {
        let _ = write!(out, "{key}: {number}, ");
    }
    out.push_str("});\n");
}
