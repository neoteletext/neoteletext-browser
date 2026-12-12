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
    /// Teletext: the page's packet X/28/0 Format 1, a JSON `TeletextPageSettings`.
    TT_SETTINGS = 106,
    /// Teletext: defines the next free Colour Map entry, never entry 8.
    TT_COLOUR_DEFINE = 110,
    /// Teletext: redefines a Colour Map entry.
    TT_COLOUR_SET = 111,
    /// Teletext: the cells a text takes.
    TT_MEASURE = 117,
    /// Teletext: the languages the engine writes, as JSON text.
    TT_LANGUAGES = 118,
    /// Teletext: the receiver's presentation level.
    TT_LEVEL = 119,
    /// Teletext: a text as the cells of a block, three bytes a cell. 121,
    /// which section 10.2 leaves free: 120 is `TT_PROGRAM`, the cell
    /// programs (section 5.9).
    TT_BLOCK_TEXT = 121,
    /// Teletext: a cell program, an `Int32Array` of FILL, COPY, CODES, RUNS
    /// and BOX sub-operations on the plane, checked whole then applied with
    /// the host's differencing; gives the cells changed (section 5.9;
    /// DEC-7699 item 10's G1).
    TT_PROGRAM = 120,
    /// Teletext: appends a JSON array of `TeletextTriplet` to the local enhancement data; gives the triplets used.
    TT_ENHANCEMENT_PROGRAM = 150,
    /// Teletext: text in non-spacing attributes as X/26 triplets; gives them as JSON.
    TT_ENHANCEMENT_PUT = 151,
    /// Teletext: Foreground and Background Colour triplets over a rectangle; gives them as JSON.
    TT_ENHANCEMENT_FILL = 152,
    /// Teletext: empties the local enhancement data; the Local Objects stay.
    TT_ENHANCEMENT_CLEAR = 153,
    /// Teletext: the triplet-cost report, as JSON.
    TT_ENHANCEMENT_COST = 154,
    /// Teletext: defines or replaces a Local Object; gives the triplets it spends.
    TT_OBJECT_DEFINE = 155,
    /// Teletext: removes a Local Object.
    TT_OBJECT_REMOVE = 156,
    /// Teletext: makes or replaces a sprite: JSON `{ id, sprite }`; gives its handle, for the prelude's events (section 5.7).
    TT_SPRITE = 160,
    /// Teletext: changes the sprites of a target: JSON `{ target, changes }`; gives the count (section 5.7).
    TT_SET = 161,
    /// Teletext: removes the sprites and controls of a target, given as text; gives the count (section 5.7).
    TT_REMOVE = 162,
    /// Teletext: an ANIMATE operation on a sprite or a control: JSON `NtAnimateOperation` or `TeletextMove` (section 5.7).
    TT_ANIMATE = 163,
    /// Teletext: declares a control: row, column, columns, joined, and JSON `{ id, label?, class? }`; gives its handle (section 5.7).
    TT_CONTROL = 164,
    /// Teletext: asks of sprites and controls: the kind (0 bounds, 1 overlaps, 2 hits), and JSON `{ id }`, `{ id, other }` or `{ id, target }`; gives JSON (section 5.7).
    TT_QUERY = 165,
    /// Teletext: starts a host-run animation of a sprite: JSON `{ id, keyframes, timing }`; gives the animation's id (sections 3.9 and 5.7).
    TT_ANIMATION_START = 166,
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
    /// Teletext: a mosaic surface over a rectangle of cells: row, column, rows, columns, foreground, background, separated; gives its handle (section 5.10; DEC-7699 item 10's G2).
    TT_SURFACE = 140,
    /// Teletext: a surface program on a mosaic surface: the handle, and an `Int32Array` of CLEAR, SET, LINE, RECT and BITS (section 5.10).
    TT_SURFACE_DRAW = 141,
    /// Teletext: a mosaic surface's pixels made its cells' G1 codes through the cell programs' differencing: the handle; gives the cells changed (section 5.10).
    TT_SURFACE_PRESENT = 142,
    /// Teletext: ends a mosaic surface; its cells keep what they show (section 5.10).
    TT_SURFACE_REMOVE = 143,
    /// ReGIS: allocates an output-map location, 8 to 14, and sets it: JSON `{ name, color }`; gives the location (section 6.3).
    RG_OUTPUT_MAP_DEFINE = 200,
    /// ReGIS: sets an output-map location: the location, and JSON `RegisColor` (section 6.3).
    RG_OUTPUT_MAP_SET = 201,
    /// ReGIS: makes a numbered drawing: JSON `{ id, drawing }` (section 6.4).
    RG_DRAWING = 202,
    /// ReGIS: changes the attributes of a drawing or a class: JSON `{ target, attributes }`; gives the count (section 6.4).
    RG_SET = 203,
    /// ReGIS: defines a drawing's contents again: JSON `{ id, contents }`; nothing is sent when the encoding is the last sent (section 6.4).
    RG_DEFINE = 207,
    /// ReGIS: removes a drawing or a class with their children: JSON `NtTarget`; gives the count (section 6.4).
    RG_REMOVE = 208,
    /// ReGIS: removes every drawing of the context, `D(Z)` (section 6.4).
    RG_REMOVE_ALL = 209,
    /// ReGIS: an animation operation on a drawing (section 6.10; another work package's).
    RG_ANIMATE = 210,
    /// ReGIS: defines a macrograph: JSON `{ id, contents }`; gives its letter, 65 to 90 (section 6.8).
    RG_MACROGRAPH = 211,
    /// ReGIS: measures text: JSON `{ text, options }`; gives the width plus 65,536 times the height (section 6.13).
    RG_MEASURE = 212,
    /// ReGIS: a drawing's rectangle on the screen: its id; gives JSON `RegisBox` or null (section 6.13).
    RG_BOUNDS = 213,
    /// ReGIS: appends to the base's stream: JSON `RegisScreenContents` (section 6.2).
    RG_SCREEN = 214,
    /// ReGIS: clears a macrograph by its id, or every one of the context's with none (section 6.8).
    RG_CLEAR_MACROGRAPH = 215,
    /// ReGIS: the drawings of a target whose rectangles overlap a drawing's: JSON `{ id, target }`; gives a JSON array of ids (section 6.13).
    RG_HITS = 216,
    /// ReGIS: whether two drawings' rectangles intersect: JSON `{ a, b }`; gives 0 or 1 (section 6.13).
    RG_OVERLAPS = 217,
    /// ReGIS: contents turned about a pivot: JSON `{ contents, degrees, pivot }`, the degrees any finite number; gives JSON `RegisCommand[]` (section 6.13).
    RG_ROTATED = 218,
    /// ReGIS: starts a host-run animation of a drawing: JSON `{ id, keyframes, timing }`; gives the animation's id (section 3.9, 6.10).
    RG_ANIMATION_START = 219,
    /// ReGIS: starts a host-run animation of an output-map location: the location, and JSON `{ keyframes, timing }`; gives the animation's id (section 6.10).
    RG_ANIMATE_COLOR = 220,
    /// ReGIS: an output-map location's colour as a host-run animation last sent it: the location; gives JSON `{ h, l, s }`, or null when the script's own value stands (section 6.3). 221, which section 10.2 leaves free.
    RG_OUTPUT_MAP_GET = 221,
    /// NAPLPS: allocates and sets a colour-map entry, JSON `{ name, color }`; gives the entry.
    NP_COLOR_DEFINE = 300,
    /// NAPLPS: sets a colour-map entry, JSON `{ entry, color }`.
    NP_COLOR_SET = 301,
    /// NAPLPS: appends instructions to the picture stream, JSON `NaplpsInstruction[]`.
    NP_PAINT = 303,
    /// NAPLPS: a new generation, then instructions, JSON `NaplpsInstruction[]`.
    NP_REPAINT = 304,
    /// NAPLPS: defines a macro, JSON `{ id, instructions, options? }`.
    NP_DEFINE_MACRO = 305,
    /// NAPLPS: defines a DRCS character, JSON `{ id, instructions }`.
    NP_DEFINE_CHARACTER = 306,
    /// NAPLPS: defines a programmable texture mask, JSON `{ pattern, mask, instructions }`.
    NP_DEFINE_TEXTURE = 307,
    /// NAPLPS: makes or replaces a macro object (kind 1) or a region (kind 2), JSON `{ id, object }` or `{ id, region }`.
    NP_OBJECT = 308,
    /// NAPLPS: an ANIMATE operation, JSON `NtAnimateOperation` or `NaplpsMove`.
    NP_ANIMATE = 310,
    /// NAPLPS: removes objects and regions by id or class; gives how many.
    NP_REMOVE = 311,
    /// NAPLPS: measures text, JSON `{ text, attributes? }`; gives JSON `{ width, height }` in the unit screen.
    NP_MEASURE = 312,
    /// NAPLPS: changes objects or regions, JSON `{ target, changes }`; gives how many.
    NP_SET = 313,
    /// NAPLPS: starts a host-run animation of an object or region: JSON `{ id, keyframes, timing }`; gives the animation's id (section 3.9, 7.11).
    NP_ANIMATION_START = 314,
    /// NAPLPS: starts a host-run animation of a colour-map entry: JSON `{ entry, keyframes, timing }`; gives the animation's id (section 7.11).
    NP_ANIMATE_COLOR = 315,
    /// NAPLPS: an object's or region's rectangle in the unit screen, or null.
    NP_BOUNDS = 317,
    /// NAPLPS: whether two objects' rectangles overlap, JSON `{ a, b }`.
    NP_OVERLAPS = 318,
    /// NAPLPS: the objects matching a target whose rectangles overlap one's, JSON `{ id, target }`.
    NP_HITS = 319,
    /// The text tools (section 3.10): the runs of one character set the
    /// engine's encoder splits a text into, start and end in UTF-16 code
    /// units and the set's number, as an `Int32Array`'s bytes (DEC-7699
    /// item 10's G3).
    TEXT_RUNS = 400,
    /// The text tools (section 3.10): each string's width in the
    /// renderer's own unit, as a `Float64Array`'s bytes.
    TEXT_MEASURE = 401,
    /// The text tools (section 3.10): line starts and ends in UTF-16 code
    /// units, as an `Int32Array`'s bytes.
    TEXT_WRAP = 402,
    /// Host-run animation (section 3.9): cancels an animation by its id; its `finished` resolves with `completed` false.
    ANIMATION_CANCEL = 410,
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
    /// A host-run animation ended (section 3.9): its id, and 1 when it ran
    /// its course, 0 when it was cancelled or replaced.
    ANIMATION_END = 50,
    /// ReGIS: the last step's commit failed and its changes were
    /// discarded (section 6.2, "Commit"): the commit error's code and the
    /// drawing concerned; the drawings that are gone and those that are back.
    /// Section 10.3 gives 50 to `ANIMATION_END`, so this is 51.
    RG_COMMIT_FAILED = 51,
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
            vec![EventKind::SOUND_LOADED, EventKind::STREAM_STATE, EventKind::SOUND_REFUSED, EventKind::ANIMATION_END, EventKind::RG_COMMIT_FAILED]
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

    /// The export neoteletext-common's generator reads (TODO-7908) is one
    /// JSON document (RFC 8259) that names the engine's commit and holds
    /// every kind of the prelude's `KINDS` in its order, each with every
    /// setting of its whole table (`watch::settings`, not appendix A's
    /// `watch::fields`) in table order, the CS-80 its 22 preset tones and
    /// the TR-808 its 16 drums.
    #[test]
    fn the_sound_tables_are_one_json_document_of_every_kind() {
        use crate::json::Value;
        use neoteletext_audio_instruments::synth80::interface::PRESETS;
        use neoteletext_audio_instruments::watch;
        let engine = "the engine's commit";
        let document = crate::json::parse("sound_tables", sound_tables(engine).as_bytes()).unwrap();
        assert_eq!(document.member("engine").and_then(Value::text), Some(engine));
        let Some(Value::List(kinds)) = document.member("kinds") else { panic!("the export holds no list of kinds") };
        let names: Vec<&str> = kinds.iter().filter_map(|kind| kind.member("kind")?.text()).collect();
        let expected: Vec<&str> = crate::host::sound::KINDS.iter().map(|kind| kind.name).collect();
        assert_eq!(names, expected);
        let list = |kind: &Value, member: &str| -> Vec<Value> {
            let Some(Value::List(items)) = kind.member(member) else { panic!("a kind's {member} is not a list") };
            items.clone()
        };
        for (exported, kind) in kinds.iter().zip(&crate::host::sound::KINDS) {
            let settings: Vec<String> = list(exported, "settings").iter().filter_map(|setting| Some(setting.member("name")?.text()?.to_owned())).collect();
            let table: Vec<String> = watch::settings(kind.code, kind.variant).unwrap_or(&[]).iter().map(|field| field.name.to_owned()).collect();
            assert_eq!(settings, table, "{}", kind.name);
            let presets = if kind.name == "synth80" { PRESETS.len() } else { 0 };
            assert_eq!(list(exported, "presets").len(), presets, "{}", kind.name);
            let drums = if kind.name == "synth808" { DRUMS.len() } else { 0 };
            assert_eq!(list(exported, "drums").len(), drums, "{}", kind.name);
        }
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
    kinds(&mut out, &kind_tables());
    device_tables(&mut out);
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
        table(&mut out, "RG_LIMITS", &mut crate::host::regis_prelude_bounds().into_iter());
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
    use neoteletext_audio_instruments::synth80::interface::{RIBBON, RIBBON_FINE};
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
        // The system real-time messages synth8's and synth60's
        // arpeggiators follow (MIDI 1.0 Table VI; S8-33, S106-42).
        ("TIMING_CLOCK", status::TIMING_CLOCK),
        ("START", status::START),
        ("CONTINUE", status::CONTINUE),
        ("STOP", status::STOP),
        // S80-48: the CS-80's ribbon, coarse and fine.
        ("CS80_RIBBON", RIBBON),
        ("CS80_RIBBON_FINE", RIBBON_FINE),
    ]
    .into_iter()
    .map(|(name, number)| (name, i64::from(number)))
    .collect()
}

/// One kind as section 3.5.6's `nt.sound.kinds` describes it, read once
/// from the engine's generated tables (gap M3, TODO-7908) for both of its
/// outputs: the prelude's `KINDS` ([`kinds`]) and the tables
/// neoteletext-common's generator reads ([`sound_tables`]), so that the
/// declarations and the prelude cannot describe a kind two ways.
struct KindTable {
    /// The kind's name.
    name: &'static str,
    /// The codec code, which is also the family code.
    code: u8,
    /// The variant within the family.
    variant: u8,
    /// The family document, under neoteletext-common's `docs/`.
    document: &'static str,
    /// Every setting in table order: `watch::settings`, appendix A's
    /// fields and then the settings no patch holds.
    settings: Vec<Described>,
    /// The TR-808's drums by name with the first key of each (S808-3);
    /// empty for every other kind.
    drums: &'static [(&'static str, u8)],
}

/// One setting as section 3.5.4's `Setting` describes it.
struct Described {
    /// The devices' core's own entry: the name, the range, the positions,
    /// whether it may be set after the start (TE-3), the panel group and
    /// the unit.
    field: &'static neoteletext_audio_instruments::midi::PatchField,
    /// Its value when nothing sets it: the family's `default_value`.
    start: i32,
    /// Why it changes nothing, or none.
    inert: Option<&'static str>,
    /// Its rank among the family's main controls, or none.
    priority: Option<u8>,
    /// Its law as `describe` shows it and as the devices' core publishes
    /// it, where the core publishes one.
    law: Option<(String, neoteletext_audio_instruments::midi::Linear)>,
}

/// Every kind a script may start, in section 3.5.6's order, each with its
/// settings as the devices' core publishes them.
fn kind_tables() -> Vec<KindTable> {
    use neoteletext_audio_instruments::midi::{Law, Priority, family};
    use neoteletext_audio_instruments::watch;
    crate::host::sound::KINDS
        .iter()
        .map(|kind| {
            let settings = (0_u16..)
                .zip(watch::settings(kind.code, kind.variant).unwrap_or(&[]))
                .map(|(number, field)| Described {
                    field,
                    start: crate::host::sound::default_value(kind.code, kind.variant, number).unwrap_or(field.least),
                    // script-api.md section 3.5.4: inert is why, or null, in
                    // the family document's own words as the devices' core
                    // publishes them (hallreverb's HR-5; gap M3, DEC-7960
                    // item 5 withdrawn).
                    inert: field.inert,
                    priority: match field.priority {
                        Priority::Main => Some(MAIN_PRIORITY),
                        Priority::Ordinary => None,
                    },
                    law: match field.law {
                        Law::None => None,
                        Law::Linear(linear) => Some((law_text(&linear), linear)),
                    },
                })
                .collect();
            let drums: &'static [(&'static str, u8)] = if kind.code == family::SYNTH808 { &DRUMS } else { &[] };
            KindTable { name: kind.name, code: kind.code, variant: kind.variant, document: kind.document, settings, drums }
        })
        .collect()
}

/// The priority of a family's main controls (script-api.md section 3.5.4:
/// "1 first"). The devices' core ranks only its main controls
/// (`Priority::Main`), so they are the first rank and every other setting
/// has none.
const MAIN_PRIORITY: u8 = 1;

/// `value`, or the word `null`, which JavaScript and JSON both read as
/// null.
fn or_null(value: Option<String>) -> String {
    value.unwrap_or_else(|| "null".to_owned())
}

/// Writes `KINDS`, section 3.5.6's record of every kind a script may
/// start, from [`kind_tables`]: each kind's code, variant, family document
/// and settings, each with its start, whether it may be set after the
/// start, whether it is inert, its panel group, its priority, its unit and
/// its law; and the TR-808's drums by name with the first key of each,
/// frozen.
fn kinds(out: &mut String, tables: &[KindTable]) {
    use core::fmt::Write as _;
    let quoted = |text: &str| format!("{text:?}");
    out.push_str("const KINDS = Object.freeze({");
    for table in tables {
        let _ = write!(
            out,
            "{}: Object.freeze({{ kind: {}, code: {}, variant: {}, document: {}, fields: Object.freeze([",
            table.name,
            quoted(table.name),
            table.code,
            table.variant,
            quoted(table.document)
        );
        for setting in &table.settings {
            let field = setting.field;
            let values: Vec<String> = field.values.iter().map(|value| quoted(value)).collect();
            let inert = or_null(setting.inert.map(quoted));
            let priority = or_null(setting.priority.map(|priority| format!("{priority}")));
            let law = or_null(setting.law.as_ref().map(|(text, linear)| {
                format!(
                    "Object.freeze({{ text: {}, offset: {}, numerator: {}, denominator: {}, fraction: {}, onFrom: {}, low: {}, high: {} }})",
                    quoted(text),
                    linear.offset,
                    linear.numerator,
                    linear.denominator,
                    linear.fraction,
                    bound(linear.on_from),
                    bound(linear.low),
                    bound(linear.high)
                )
            }));
            let _ = write!(
                out,
                "Object.freeze({{ name: {}, least: {}, greatest: {}, values: Object.freeze([{}]), start: {}, settable: {}, inert: {inert}, group: {}, priority: {priority}, unit: {}, law: {law} }}),",
                quoted(field.name),
                field.least,
                field.greatest,
                values.join(","),
                setting.start,
                field.settable,
                quoted(field.group),
                quoted(field.unit.name()),
            );
        }
        out.push_str("]), drums: Object.freeze([");
        for (name, key) in table.drums {
            let _ = write!(out, "Object.freeze({{ name: {}, key: {key} }}),", quoted(name));
        }
        out.push_str("]) }),");
    }
    out.push_str("});\n");
}

/// The instruments' tables as `nt.sound.kinds` carries them, as the JSON
/// document neoteletext-common checks in as
/// `api/schemas/nt-audio.tables.json` (TODO-7908; script-api.md sections
/// 3.5.4, 3.5.6 and 3.5.14 item 5), from which its generator
/// (`api/tools/sound.mts`) writes the settings types of the declarations
/// and the data of `nt.sound.kinds`: every kind in section 3.5.6's order
/// with its code, variant, family document and every setting (name, least,
/// greatest, positions, start, settable, inert, group, priority, unit and
/// law), the CS-80's preset tones with their tone settings (S80-42), the
/// TR-808's drums (S808-3), and the selector bands the prelude's
/// `DEVICE_BANDS` holds. `engine` is the commit of the engine,
/// neoteletext-renderer-teletext, the tables are read from, which the
/// document names. It is written from [`kind_tables`], [`preset_tones`]
/// and [`device_bands`], which also write the prelude, so the export and
/// the prelude cannot differ. One setting, preset or drum is one line, so
/// that a change to one is one changed line.
#[must_use]
pub fn sound_tables(engine: &str) -> String {
    use core::fmt::Write as _;
    use neoteletext_audio_instruments::midi::family;
    let text = |value: &str| {
        let mut out = String::new();
        crate::host::json_string(&mut out, value);
        out
    };
    let kinds: Vec<String> = kind_tables()
        .iter()
        .map(|table| {
            let settings: Vec<String> = table
                .settings
                .iter()
                .map(|setting| {
                    let field = setting.field;
                    let positions: Vec<String> = field.values.iter().map(|value| text(value)).collect();
                    let law = setting.law.as_ref().map(|(law, linear)| {
                        format!(
                            "{{\"text\": {}, \"offset\": {}, \"numerator\": {}, \"denominator\": {}, \"fraction\": {}, \"onFrom\": {}, \"low\": {}, \"high\": {}}}",
                            text(law),
                            linear.offset,
                            linear.numerator,
                            linear.denominator,
                            linear.fraction,
                            bound(linear.on_from),
                            bound(linear.low),
                            bound(linear.high)
                        )
                    });
                    format!(
                        "{{\"name\": {}, \"least\": {}, \"greatest\": {}, \"positions\": [{}], \"start\": {}, \"settable\": {}, \"inert\": {}, \"group\": {}, \"priority\": {}, \"unit\": {}, \"law\": {}}}",
                        text(field.name),
                        field.least,
                        field.greatest,
                        positions.join(", "),
                        setting.start,
                        field.settable,
                        or_null(setting.inert.map(text)),
                        text(field.group),
                        or_null(setting.priority.map(|priority| format!("{priority}"))),
                        text(field.unit.name()),
                        or_null(law)
                    )
                })
                .collect();
            let presets: Vec<String> = if table.code == family::SYNTH80 {
                preset_tones()
                    .iter()
                    .map(|(name, tone)| {
                        let tone: Vec<String> = tone.iter().map(|(field, value)| format!("{}: {value}", text(field))).collect();
                        format!("{{\"name\": {}, \"tone\": {{{}}}}}", text(name), tone.join(", "))
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let drums: Vec<String> = table.drums.iter().map(|(name, key)| format!("{{\"name\": {}, \"key\": {key}}}", text(name))).collect();
            let mut kind = String::new();
            let _ = write!(
                kind,
                "{{\"kind\": {}, \"code\": {}, \"variant\": {}, \"document\": {}, \"settings\": ",
                text(table.name),
                table.code,
                table.variant,
                text(table.document)
            );
            json_lines(&mut kind, &settings, KIND_INDENT);
            kind.push_str(", \"presets\": ");
            json_lines(&mut kind, &presets, KIND_INDENT);
            kind.push_str(", \"drums\": ");
            json_lines(&mut kind, &drums, KIND_INDENT);
            kind.push('}');
            kind
        })
        .collect();
    let bands: Vec<String> = device_bands().iter().map(|(name, values)| format!("{}: [{}]", text(name), numbers(values, ", "))).collect();
    let mut out =
        format!("{{\n{MEMBER_INDENT}\"$comment\": {},\n{MEMBER_INDENT}\"engine\": {},\n{MEMBER_INDENT}\"kinds\": ", text(TABLES_COMMENT), text(engine));
    json_lines(&mut out, &kinds, MEMBER_INDENT);
    let _ = write!(out, ",\n{MEMBER_INDENT}\"bands\": {{{}}}\n}}\n", bands.join(", "));
    out
}

/// What [`sound_tables`] says of itself in its `$comment`: what it is and
/// how it is written again.
const TABLES_COMMENT: &str = "The instruments' tables as nt.sound.kinds carries them (docs/script-api.md sections 3.5.4 and 3.5.6; rdm TODO-7908), \
     read from the engine neoteletext-renderer-teletext at the commit `engine` names by neoteletext-browser's script library \
     (native/script/src/ops.rs, sound_tables), the same code that writes the script host's prelude. Do not edit it: in \
     neoteletext-browser's native folder run `NT_BLESS=1 NEOTELETEXT_COMMON=<this checkout> cargo test -p neoteletext-script \
     --test sound_tables`, then `node api/tools/generate.mts` here.";

/// The indent of the export's members, and of a kind's members, two
/// spaces a level as `JSON.stringify(value, null, 2)` writes them.
const MEMBER_INDENT: &str = "  ";
/// See [`MEMBER_INDENT`].
const KIND_INDENT: &str = "    ";

/// Writes `items`, each already JSON, as a JSON array of one item a line,
/// the items one level in from `indent` and the closing bracket at it.
fn json_lines(out: &mut String, items: &[String], indent: &str) {
    if items.is_empty() {
        out.push_str("[]");
        return;
    }
    out.push('[');
    for (place, item) in items.iter().enumerate() {
        if place > 0 {
            out.push(',');
        }
        out.push('\n');
        out.push_str(indent);
        out.push_str(MEMBER_INDENT);
        out.push_str(item);
    }
    out.push('\n');
    out.push_str(indent);
    out.push(']');
}

/// `values` written as decimal numbers, separated by `separator`.
fn numbers(values: &[u8], separator: &str) -> String {
    values.iter().map(u8::to_string).collect::<Vec<_>>().join(separator)
}

/// A linear law as `describe` shows it: the amount in its unit from the
/// value `v`, as the devices' core's `Linear::amount` computes it.
fn law_text(law: &neoteletext_audio_instruments::midi::Linear) -> String {
    let mut text = format!("floor(({} + v × {}) ÷ {})", law.offset, law.numerator, law.denominator);
    if law.fraction != 1 {
        text = format!("{text} ÷ {}", law.fraction);
    }
    text = format!("{text} {}", law.unit.name());
    if law.low != i32::MIN || law.high != i32::MAX {
        text = format!("{text}, v held to {} to {}", law.low, law.high);
    }
    if law.on_from != i32::MIN {
        text = format!("{text}, off below {}", law.on_from);
    }
    text
}

/// A law's bound in the prelude: null where the law has none (the
/// devices' core's `i32::MIN` and `i32::MAX`).
fn bound(value: i32) -> String {
    if value == i32::MIN || value == i32::MAX { "null".to_owned() } else { value.to_string() }
}

/// Writes `CS80_PRESET_TONES`, the CS-80's preset tones ([`preset_tones`]),
/// and `DEVICE_BANDS`, the selectors' bands ([`device_bands`]).
fn device_tables(out: &mut String) {
    use core::fmt::Write as _;
    out.push_str("const CS80_PRESET_TONES = Object.freeze([");
    for (name, tone) in preset_tones() {
        let _ = write!(out, "Object.freeze({{ name: {name:?}, tone: Object.freeze({{");
        for (field, value) in tone {
            let _ = write!(out, "{field}: {value}, ");
        }
        out.push_str("}) }),");
    }
    out.push_str("]);\n");
    let bands: Vec<String> = device_bands().iter().map(|(name, values)| format!("{name}: Object.freeze([{}])", numbers(values, ","))).collect();
    let _ = writeln!(out, "const DEVICE_BANDS = Object.freeze({{ {} }});", bands.join(", "));
}

/// The CS-80's 22 preset tones in S80-42's order, each its name and its
/// tone settings by name after the channel's prefix, from synth80's own
/// `PRESETS` read through its table (gap M4).
fn preset_tones() -> Vec<(&'static str, Vec<(&'static str, i32)>)> {
    use neoteletext_audio_instruments::synth80::interface::{PARAMETERS, PRESETS};
    let prefix = crate::host::sound::SYNTH80_TONE_PREFIXES[0];
    PRESETS
        .iter()
        .enumerate()
        .map(|(place, (name, _))| {
            let tone = crate::host::sound::preset_settings(0, place)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(number, value)| Some((PARAMETERS.get(usize::from(number))?.name.strip_prefix(prefix)?, value)))
                .collect();
            (*name, tone)
        })
        .collect()
}

/// The value of each position of synth8's banded selectors that no patch
/// holds (S8-21 item 4, the family's own `canonical`) and of the CS-80's
/// GLIDE MODE (S80-27, its `GLIDE_BANDS`), each by the name the prelude's
/// `DEVICE_BANDS` gives it.
fn device_bands() -> [(&'static str, Vec<u8>); 5] {
    use neoteletext_audio_instruments::synth8::interface::{ARPEGGIO_CLOCKS, ARPEGGIO_MODES, ARPEGGIO_OCTAVES, KEY_MODES, canonical};
    use neoteletext_audio_instruments::synth80::patch::GLIDE_BANDS;
    let bands = |positions: usize| -> Vec<u8> {
        let positions = u8::try_from(positions).unwrap_or(u8::MAX);
        (0..positions).map(|position| canonical(position, positions)).collect()
    };
    [
        ("keyMode", bands(usize::from(KEY_MODES))),
        ("arpeggioMode", bands(ARPEGGIO_MODES.len())),
        ("arpeggioRange", bands(usize::from(ARPEGGIO_OCTAVES))),
        ("arpeggioClock", bands(ARPEGGIO_CLOCKS.len())),
        ("cs80Glide", GLIDE_BANDS.to_vec()),
    ]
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
