//! Typing into a page (DOC-1781 of `neoteletext-common/PROTOCOL.html`, and `interaction.md` section 7,
//! REQ-INT-122 to REQ-INT-127 and REQ-INT-130 to REQ-INT-137): the trusted
//! core's rules for when the viewer's input goes to a channel, the input
//! session it keeps with each channel, the pointer's pace and contacts, and
//! the cursor it passes back.
//!
//! Input goes to a channel only while the page the viewer opened in the
//! tab in front is that channel's, a page of it is on screen, the page
//! holds the keyboard focus (the window has it and no other part of the
//! browser has the keys), and the channel's push WebSocket is open with its
//! descriptor declaring input and its session welcomed (neoteletext-common's
//! REQ-1554). Every event is stamped with the page on screen (REQ-1555).
//! The interface
//! sends intents; this decides, paces the pointer's moves, numbers the
//! contacts of a touch screen, and alone encodes the protocol (REQ-INT-132,
//! `RETURN-CHANNEL.md` REQ-RCH-036 and REQ-RCH-053). Nothing a channel or a
//! decoder sends can start it.
//!
//! A channel number here is a tab's: each tab has its own connection and
//! session, even on a channel another tab shows (DEC-1527).
//!
//! Times are microseconds of the trusted core's clock: the pointer's
//! period of 1000/60 ms is not a whole number of milliseconds
//! (`neoteletext_input::pace`).

use std::borrow::Cow;
use std::collections::BTreeMap;

use interface_core::canvas::PageKey;
use neoteletext_core::limits::SUBCODE_ANY;
use neoteletext_input::MAX_CONTACTS;
use neoteletext_input::caps::{CURSOR_CAP, REGIS_CAP, SELECT_CAP, TOUCH_CAP};
use neoteletext_input::contacts::Contacts;
use neoteletext_input::cursor::{BLOCK, Cursor};
use neoteletext_input::event::{self, Event, Item, Point, Select, Stamp};
use neoteletext_input::held::Held;
use neoteletext_input::pace::Pacer;
use neoteletext_input::session::{ResumableSession, State};
use neoteletext_input::{MAX_MESSAGE, MAX_ROWS};
use protocol::interaction::{CursorState, InputIntent, Intent, Typing as TypingState};

/// What NeoTeletext offers in HELLO (DOC-1922): it draws the
/// cursor and sends touch (REQ-RCH-041 to REQ-RCH-043); the
/// resumable session adds RESUME (DOC-1923, REQ-RCH-013); and it says
/// which page or sub-page each view selects with SELECT (REQ-INT-140,
/// decision 128). It echoes
/// nothing: what is typed shows only as the channel draws it (the owner,
/// 28 October 2026). It draws both picture languages, ReGIS and NAPLPS,
/// with their links and cursors (neoteletext-common's
/// `docs/renderer-parity.md` PAR-1 and PAR-36 item 3): every decoder has
/// both renderers, so `REGIS_CAP` is offered whatever the build. NAPLPS
/// needs no bit: its records of types 38 and 39 are drawn on any
/// connection, and bit 24, which once said NAPLPS, is retired and never
/// offered (DEC-7716 item 8).
const OFFERED: u32 = CURSOR_CAP | TOUCH_CAP | SELECT_CAP | REGIS_CAP;
/// A teletext page's text area, in cells (DOC-1942's RESIZE): 40
/// columns; the drawn size goes as 0, unknown, as it changes with the
/// window.
const PAGE_COLUMNS: u32 = 40;
/// The page of a SELECT that says no page is selected (DOC-1753).
const NO_PAGE: u16 = 0;
/// Microseconds in the session's millisecond.
const MICROSECONDS_PER_MILLISECOND: u64 = 1_000;

/// A message for a process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Send {
    /// An input message for the fetcher of a channel.
    Fetcher {
        /// The channel.
        channel: u32,
        /// The encoded message.
        bytes: Vec<u8>,
        /// The contact whose move it is, alone (0 the mouse's, 1 to 9 a
        /// TOUCH's): the fetcher holds it while the socket is congested
        /// (REQ-RCH-035).
        move_of: Option<u8>,
        /// More messages of the same moment follow for the same channel:
        /// written together, in one send (REQ-RCH-010).
        more: bool,
    },
    /// Measure the channel's round trip by ping and pong, or stop
    /// (REQ-RCH-016): on exactly while keys go to it.
    Measure {
        /// The channel.
        channel: u32,
        /// Measure.
        on: bool,
    },
    /// The typing state for the interface.
    Interface(TypingState),
    /// An input event of the viewer for the open page's decoder, whose
    /// table asked for its class (page-rules.md RULE-52 item 1): what the
    /// evaluator matches, under the sequence number a report names it by.
    Decoder {
        /// The channel.
        channel: u32,
        /// The open page and its sub-code.
        page: protocol::rules::PageSub,
        /// This core's number for the event.
        sequence: u32,
        /// The event as the evaluator matches it.
        input: protocol::rules::RuleInput,
        /// The event as this core keeps it, encoded: never given to the
        /// decoder, and here only so that a test can read what was given.
        #[cfg(test)]
        kept: Vec<u8>,
    },
    /// The page of a channel that is the open page of the active tab, or
    /// none, for the channel's decoder: only its table is evaluated
    /// (RULE-58).
    RulesPage {
        /// The channel.
        channel: u32,
        /// The page and sub-code, or none: the pause (RULE-111 case 4).
        page: Option<protocol::rules::PageSub>,
    },
    /// The view's push connection ended (RULE-111 case 2): its decoder
    /// drops every local state of the page at once.
    ConnectionEnded {
        /// The channel.
        channel: u32,
    },
}

/// One channel's input connection.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools, reason = "open, secure and started are independent facts about one connection, not states of one thing")]
struct Channel {
    open: bool,
    secure: bool,
    /// The gate of the open page's rule table (page-rules.md RULE-52):
    /// what its decoder said it asks for, and the events given it.
    gate: gate::Gate,
    /// The session, kept across a lost connection when the channel set
    /// RESUME (DOC-1923).
    session: ResumableSession,
    /// Welcomed, and told the size and the focus (DOC-1921).
    started: bool,
    /// The cursor the channel placed, and for which page.
    cursor: Option<Cursor>,
    /// The push connection's last round trip, from the fetcher.
    round_trip_us: Option<u32>,
    /// The page and sub-code on screen in the tab, as its decoder last
    /// drew them, which every input event is stamped with (REQ-1555). A new
    /// selection leaves the old page here until the new one is drawn.
    on_screen: Option<Stamp>,
    /// What the tab selects: its page and the sub-code chosen, or 3F7F
    /// when the page was chosen and none of its sub-pages
    /// (neoteletext-common's REQ-1502).
    selected: Option<(u16, u16)>,
    /// The page parameters of what the tab selects, none when another
    /// selection left them behind (REQ-1693 item 6).
    parameters: String,
    /// The selection the channel was last told with SELECT.
    select_told: Option<(u16, u16)>,
    /// The parameters it was told with it.
    parameters_told: String,
    /// The focus the channel was last told, which is whether keys go to it
    /// and the round trip is measured.
    focus_told: Option<bool>,
    /// The keys, buttons and contacts down, as sent: a held key's lost
    /// release is sent from here (REQ-207).
    down: Held,
    /// The page the pointer's last event was stamped with, which its gone
    /// is stamped with too.
    pointer_on: Option<Stamp>,
    /// The pointer's and each contact's moves, at most 60 a second
    /// (REQ-RCH-031 to REQ-RCH-033, REQ-RCH-045).
    pacer: Pacer,
    /// The contacts on a touch screen, numbered (REQ-RCH-043, REQ-RCH-053).
    contacts: Contacts,
    /// The system's identifier of the first contact, while it is down: MOUSE
    /// is then a finger's.
    finger: Option<u64>,
    /// The mouse's buttons held, as sent: bit `n` is button `n`.
    held: u8,
    /// Where each contact was last sent, 0 the mouse's: what its gone says
    /// (DOC-1938), and whether the channel knows of it at all.
    last_at: [Option<Point>; MAX_CONTACTS],
    /// When another event may next send waiting moves before their period
    /// has ended (REQ-1357, DEC-2383): at most once a period, so an interface
    /// alternating moves with other events gains no more than that.
    early_flush_at_us: u64,
}

impl Channel {
    fn new() -> Self {
        Self {
            open: false,
            secure: false,
            gate: gate::Gate::default(),
            session: ResumableSession::new(OFFERED),
            started: false,
            cursor: None,
            round_trip_us: None,
            on_screen: None,
            selected: None,
            parameters: String::new(),
            select_told: None,
            parameters_told: String::new(),
            focus_told: None,
            down: Held::new(),
            pointer_on: None,
            pacer: Pacer::new(),
            contacts: Contacts::new(),
            finger: None,
            held: 0,
            last_at: [None; MAX_CONTACTS],
            early_flush_at_us: 0,
        }
    }

    /// Encodes `item` and gives it to the tab's fetcher; the input
    /// count after it, if it went. A move is tagged with its contact, and
    /// every pointer event's position is kept for its gone.
    fn send(&mut self, channel: u32, item: &Item<'_>, now_us: u64, sends: &mut Vec<Send>) -> Option<u16> {
        // RULE-46, RULE-50, RULE-52: a viewer's input goes to the page's
        // decoder when its table asks for it, and to the channel only as a
        // report that table's rules make.
        if event::is_page_input(item) {
            if !self.give(channel, item, now_us, sends) {
                return None;
            }
            self.sent_pointer(item);
            self.down.take(item, &mut |_, _| {});
            return Some(self.session.count());
        }
        let mut out = [0_u8; MAX_MESSAGE];
        match self.session.send(item, clock(now_us), &mut out) {
            Ok(length @ 1..) => {
                let move_of = match item {
                    Item::Event(event) => event::move_contact(event).and_then(|contact| u8::try_from(contact).ok()),
                    Item::Text(_) => None,
                };
                sends.push(Send::Fetcher { channel, bytes: out.get(..length).unwrap_or(&[]).to_vec(), move_of, more: false });
                self.sent_pointer(item);
                self.down.take(item, &mut |_, _| {});
                Some(self.session.count())
            }
            Ok(0) | Err(_) => None,
        }
    }

    /// Forgets the pointer and every contact, as the channel does when the
    /// connection is lost or it is told they have gone (DOC-1944).
    fn pointer_forgotten(&mut self) {
        self.pacer.clear();
        self.contacts.clear();
        self.finger = None;
        self.held = 0;
        self.last_at = [None; MAX_CONTACTS];
    }

    /// Tells the channel the tab's selection with SELECT when it changed,
    /// once the session has started, whether or not keys go to it
    /// (REQ-INT-140). A channel that did not agree SELECT is told nothing:
    /// the session refuses the event.
    /// What is held is let go first: a change of selection ends the input
    /// (REQ-207).
    fn tell_select(&mut self, channel: u32, now_us: u64, sends: &mut Vec<Send>) {
        if !self.started || (self.selected == self.select_told && self.parameters == self.parameters_told) {
            return;
        }
        self.let_go(channel, now_us, sends);
        self.select_told = self.selected;
        self.parameters_told.clone_from(&self.parameters);
        let Some((page, sub)) = self.selected else { return };
        if let Some(select) = Select::new(page, sub) {
            let parameters = self.parameters.clone();
            self.send(channel, &Item::Event(Event::Select(select, &parameters)), now_us, sends);
        }
    }

    /// The connection opened: the session's first message, HELLO, with
    /// RESUME after it when the session may be resumed.
    fn hello(&mut self, channel: u32, now_us: u64, sends: &mut Vec<Send>) {
        let mut out = [0_u8; MAX_MESSAGE];
        if let Ok(length) = self.session.open(clock(now_us), None, &mut out) {
            sends.push(Send::Fetcher { channel, bytes: out.get(..length).unwrap_or(&[]).to_vec(), move_of: None, more: false });
        }
    }
}

/// `text` in Unicode Normalization Form C, borrowed when it already is.
fn nfc(text: &str) -> Cow<'_, str> {
    use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};
    if is_nfc_quick(text.chars()) == IsNormalized::Yes { Cow::Borrowed(text) } else { Cow::Owned(text.nfc().collect()) }
}

/// The session's clock: the core's milliseconds, wrapping.
fn clock(now_us: u64) -> u32 {
    let milliseconds = now_us.checked_div(MICROSECONDS_PER_MILLISECOND).unwrap_or(0);
    u32::try_from(milliseconds & u64::from(u32::MAX)).unwrap_or(0)
}

/// Marks every message to a channel's fetcher but its last in `sends` as
/// having more after it: the messages of one moment leave in one write
/// (REQ-RCH-010).
fn together(mut sends: Vec<Send>) -> Vec<Send> {
    let mut later: Vec<u32> = Vec::new();
    for send in sends.iter_mut().rev() {
        if let Send::Fetcher { channel, more, .. } = send {
            *more = later.contains(channel);
            if !*more {
                later.push(*channel);
            }
        }
    }
    sends
}

/// The trusted core's typing state for every channel.
#[derive(Debug, Default)]
pub struct Typing {
    channels: BTreeMap<u32, Channel>,
    /// The active tab's channel.
    active: Option<u32>,
    /// The page the viewer opened in the active tab.
    opened: Option<PageKey>,
    /// The page and sub-code last told a decoder as the open page whose
    /// table it evaluates (RULE-58, RULE-112), and its channel.
    rules_open: Option<(u32, protocol::rules::PageSub)>,
    /// The window does not have the keyboard focus.
    unfocused: bool,
    /// The viewer is editing the address: the keys are the strip's.
    editing: bool,
}

impl Typing {
    /// Whether the keys are away from the page: the window lost the focus,
    /// or the address is being edited.
    const fn away(&self) -> bool {
        self.unfocused || self.editing
    }

    /// Whether `channel`'s page is open in the active tab, with its input
    /// socket open.
    fn showing(&self, channel: u32) -> bool {
        self.active == Some(channel)
            && self.opened.is_some_and(|opened| opened.channel == channel)
            && self.channels.get(&channel).is_some_and(|state| state.open)
    }

    /// Whether input goes to `channel` now (`interaction.md` section 7.3): its page
    /// showing and its session welcomed.
    fn on(&self, channel: u32) -> bool {
        self.showing(channel) && self.channels.get(&channel).is_some_and(|state| state.session.welcomed())
    }

    /// The state the interface draws: for the open page of the active
    /// channel, or nothing when no page is open.
    fn state(&self) -> Option<TypingState> {
        let opened = self.opened?;
        let state = self.channels.get(&opened.channel);
        let on = self.on(opened.channel);
        let cursor = state
            .and_then(|state| state.cursor)
            .filter(|cursor| cursor.page == opened.page)
            .and_then(|cursor| cursor.place.map(|place| CursorState { row: place.row, column: place.column, flags: cursor.flags & BLOCK }));
        Some(TypingState {
            channel: opened.channel,
            page: opened.page,
            on,
            secure: state.is_some_and(|state| state.secure),
            refused: state.is_some_and(|state| state.open && state.session.state() == State::Refused),
            cursor: cursor.filter(|_| on),
            round_trip_us: state.and_then(|state| state.round_trip_us).filter(|_| on),
            // The wheel is the page's only where an enabled `wheel` rule
            // applies under the pointer (RULE-51 item 4).
            wheel: on && state.is_some_and(|state| state.gate.wheel_here()),
            // The owner, 18 November 2026: "if events have not been
            // requested by the server then that behaviour is true when also
            // over the window" (DEC-6633 item 2).
            asks: on && state.is_some_and(|state| state.gate.asks_input()),
            // A page whose table asks for no key and no text is sent none
            // (REQ-6523): its keyboard stays the browser's own viewer's.
            keys: on && state.is_some_and(|state| state.gate.asks_keyboard()),
            // Which keys: one the table names is the page's, and every
            // other key stays the viewer's (REQ-7037).
            asked: state.filter(|_| on).map(|state| state.gate.asked_keys()).unwrap_or_default(),
        })
    }

    /// The state the interface draws now, for a caller that has changed
    /// what is put into it: what the open page's scripts hold
    /// (script-api.md section 4.6).
    #[must_use]
    pub fn interface_state(&self) -> Option<TypingState> {
        self.state()
    }

    /// Whether the keys are away from the page: the window lost the
    /// focus, or another part of the browser has them (REQ-1554).
    #[must_use]
    pub const fn keys_away(&self) -> bool {
        self.away()
    }

    fn tell_interface(&self, sends: &mut Vec<Send>) {
        if let Some(state) = self.state() {
            sends.push(Send::Interface(state));
        }
    }

    /// Tells `channel` whether its page holds the keyboard focus, when that
    /// changed (`interaction.md` section 7.3): `FOCUS_IN` when it gains it, `FOCUS_OUT` when
    /// it loses it. Before `FOCUS_OUT`, the waiting moves, each held key's
    /// lost release, and gone for the pointer and every contact, since the
    /// page stopped taking input (REQ-207, REQ-RCH-034); and the round trip
    /// is measured exactly while keys go (REQ-RCH-016). The selection is
    /// not touched: the page stays active (REQ-1553).
    fn tell(&mut self, channel: u32, now_us: u64, sends: &mut Vec<Send>) {
        let focus = self.showing(channel) && !self.away();
        let Some(state) = self.channels.get_mut(&channel) else { return };
        if !state.started || state.focus_told == Some(focus) {
            return;
        }
        state.let_go(channel, now_us, sends);
        sends.push(Send::Measure { channel, on: focus });
        state.focus_told = Some(focus);
        state.send(channel, &Item::Event(if focus { Event::FocusIn } else { Event::FocusOut }), now_us, sends);
    }

    /// Once welcomed, the session's start (DOC-1921): RESIZE, the focus,
    /// the selection.
    fn start(&mut self, channel: u32, now_us: u64, sends: &mut Vec<Send>) {
        let Some(state) = self.channels.get_mut(&channel) else { return };
        if state.started || !state.session.welcomed() {
            return;
        }
        state.started = true;
        let resize = Event::Resize { columns: PAGE_COLUMNS, rows: MAX_ROWS, width: 0, height: 0 };
        state.send(channel, &Item::Event(resize), now_us, sends);
        self.tell(channel, now_us, sends);
        // Each session's start tells the channel what the tab selects, so a
        // reconnected channel is told its page again (REQ-INT-140).
        if let Some(state) = self.channels.get_mut(&channel) {
            state.tell_select(channel, now_us, sends);
        }
        // A table taken before the welcome was said to a gate that refused
        // it, the session not being welcomed (`rules_page_open`), and a
        // decoder says what a table asks for only when that changes: the
        // channel's answer to the SELECT above is the same table, at which
        // it says nothing. Pausing the open page and opening it again makes
        // it say so now (RULE-111 case 4: the page goes on as it was, with
        // no `open`), or the page's input would never reach its channel
        // (TODO-7233).
        if let Some(page) = self.rules_open(channel) {
            sends.push(Send::RulesPage { channel, page: None });
            sends.push(Send::RulesPage { channel, page: Some(page) });
        }
    }

    /// What the tab of `channel` selects, as `select` or `opened` set it.
    #[must_use]
    pub fn selection(&self, channel: u32) -> Option<(u16, u16)> {
        self.channels.get(&channel).and_then(|state| state.selected)
    }

    /// The page parameters of what the tab of `channel` selects.
    #[must_use]
    pub fn parameters(&self, channel: u32) -> Option<&str> {
        self.channels.get(&channel).map(|state| state.parameters.as_str())
    }

    /// The first sub-page that arrived for a page selected with 3F7F is the
    /// tab's selection from now on, exactly as if chosen (DEC-1526): the
    /// channel answered with it and holds it, so nothing is sent.
    pub fn adopt(&mut self, channel: u32, page: u16, sub: u16) {
        let Some(state) = self.channels.get_mut(&channel) else { return };
        if state.selected != Some((page, SUBCODE_ANY)) {
            return;
        }
        if state.select_told == state.selected {
            state.select_told = Some((page, sub));
        }
        state.selected = Some((page, sub));
    }

    /// The tab of `channel` selected `page` and `sub`, a sub-code or 3F7F
    /// for the page and none of its sub-pages (neoteletext-common's
    /// REQ-1502), with the page parameters that came with this selection:
    /// told to the channel with SELECT at once, or when its session starts.
    pub fn select(&mut self, channel: u32, page: u16, sub: u16, parameters: &str, now_us: u64) -> Vec<Send> {
        let mut sends = Vec::new();
        let told = self.state();
        let state = self.channels.entry(channel).or_insert_with(Channel::new);
        state.selected = Some((page, sub));
        state.parameters.clear();
        state.parameters.push_str(parameters);
        if page == NO_PAGE {
            state.on_screen = None;
        }
        state.tell_select(channel, now_us, &mut sends);
        self.settle_selection(told.as_ref(), now_us, &mut sends);
        sends
    }

    /// The selection of a tab changed by something other than the viewer
    /// opening a page (`opened`): a page the trusted core opens itself, or
    /// a channel's redirect. The open page is left from this moment, not
    /// from when the interface reports the new page as opened: the channel
    /// answers the selection at once, and a decoder still told that the
    /// page left is the open page drops the new page's rule table as
    /// another page's (RULE-58), after which the new page has no table and
    /// no key reaches it (TODO-7214). `told` is the typing state before the
    /// change, which the interface hears of when it differs.
    fn settle_selection(&mut self, told: Option<&TypingState>, now_us: u64, sends: &mut Vec<Send>) {
        self.settle_rules_page(now_us, sends);
        if self.state().as_ref() != told {
            self.tell_interface(sends);
        }
    }

    /// The channel's program redirected the tab to `page` and `sub`, with
    /// the page parameters its address now holds (neoteletext-common's
    /// DEC-1683). The server recorded that as the connection's selection,
    /// exactly as a SELECT would (neoteletext-app-server's REQ-1472 item 4),
    /// so it is the tab's selection, already told: a SELECT of it would be a
    /// new selection, and ask the program again (DOC-1753). What was held on
    /// the page left goes up, lost, as for any selection (REQ-207).
    pub fn redirected(&mut self, channel: u32, page: u16, sub: u16, parameters: &str, now_us: u64) -> Vec<Send> {
        let mut sends = Vec::new();
        let told = self.state();
        let state = self.channels.entry(channel).or_insert_with(Channel::new);
        state.selected = Some((page, sub));
        state.parameters.clear();
        state.parameters.push_str(parameters);
        if state.started {
            state.let_go(channel, now_us, &mut sends);
            state.select_told = state.selected;
            state.parameters_told.clone_from(&state.parameters);
        }
        self.settle_selection(told.as_ref(), now_us, &mut sends);
        together(sends)
    }

    /// A redirect the trusted core did not follow: the server took it as a
    /// selection, so the tab says again what it selects, and the two agree
    /// (neoteletext-common's DEC-1707).
    pub fn select_again(&mut self, channel: u32, now_us: u64) -> Vec<Send> {
        let mut sends = Vec::new();
        if let Some(state) = self.channels.get_mut(&channel) {
            state.select_told = None;
            state.tell_select(channel, now_us, &mut sends);
        }
        together(sends)
    }

    /// The tab of `channel` shows no page of it (the wall, with no page
    /// zoomed): SELECT with page 0 (neoteletext-common's DEC-1538 item 9).
    pub fn selects_nothing(&mut self, channel: u32, now_us: u64) -> Vec<Send> {
        together(self.select(channel, NO_PAGE, SUBCODE_ANY, "", now_us))
    }

    /// The stamp of the page on screen in `channel`, when one is.
    #[must_use]
    pub fn on_screen(&self, channel: u32) -> Option<Stamp> {
        self.channels.get(&channel).and_then(|state| state.on_screen)
    }

    /// The page open in the active tab, if any.
    #[must_use]
    pub const fn opened_page(&self) -> Option<PageKey> {
        self.opened
    }

    /// Whether keys go to the channel for `key`: it is the open page, its
    /// channel's session is welcomed, and the window has the keyboard.
    #[must_use]
    pub fn takes_keys(&self, key: PageKey) -> bool {
        self.on(key.channel) && self.opened == Some(key) && !self.away()
    }

    /// `DRAWING_HOVER` (the engine's REQ-6369): the pointer came onto a
    /// detectable numbered drawing of the picture of `key`'s sub-page
    /// `on`, or went off it. Nothing goes unless keys go to the channel
    /// and that sub-page is still the one on screen, whose stamp tells the
    /// channel the rest.
    pub fn drawing_hover(&mut self, key: PageKey, on: Stamp, leave: bool, drawing: u16, commits: u32, now_us: u64) -> Vec<Send> {
        let mut sends = Vec::new();
        if !self.takes_keys(key) {
            return sends;
        }
        if let Some(state) = self.channels.get_mut(&key.channel).filter(|state| state.on_screen == Some(on)) {
            state.send(key.channel, &Item::Event(Event::DrawingHover { on, leave, drawing, commits }), now_us, &mut sends);
        }
        sends
    }

    /// PICK (the engine's REQ-6337): what lay under the pointer of the
    /// pointer event just given for `key`, a page the ReGIS renderer draws.
    /// It is kept with that event and follows it inside the event's report
    /// (page-rules.md RULE-46); whether it was kept.
    pub fn pick(&mut self, key: PageKey, pick: event::Pick) -> bool {
        if !self.on(key.channel) || self.opened != Some(key) || self.away() {
            return false;
        }
        self.channels.get_mut(&key.channel).filter(|state| state.on_screen == Some(pick.on)).is_some_and(|state| state.keep_pick(pick))
    }

    /// The decoder of `key`'s channel drew `key`'s sub-page `sub`: what
    /// input is stamped with from now on (REQ-1555). A page whose table
    /// asks for the focus hears that it holds it, if it was not on screen
    /// when its table was taken.
    pub fn drawn(&mut self, key: PageKey, sub: u16) -> Vec<Send> {
        let mut sends = Vec::new();
        let holds = self.takes_keys(key);
        let told = self.state();
        if let Some(state) = self.channels.get_mut(&key.channel) {
            state.on_screen = Stamp::new(key.page, sub);
        }
        // Another sub-code on screen is another page (RULE-112): the one
        // left is closed and this one opened, and the interface hears that
        // the table it had asks for nothing now.
        self.settle_rules_page(0, &mut sends);
        if self.state() != told {
            self.tell_interface(&mut sends);
        }
        if holds && let Some(state) = self.channels.get_mut(&key.channel) {
            state.give_focus_owed(key.channel, 0, &mut sends);
        }
        sends
    }

    /// The page and sub-code whose table the decoder of the active tab is
    /// to evaluate: the open page, as its sub-page is on screen.
    fn rules_wanted(&self) -> Option<(u32, protocol::rules::PageSub)> {
        let opened = self.opened.filter(|opened| self.active == Some(opened.channel))?;
        let state = self.channels.get(&opened.channel)?;
        // A page the tab no longer selects is not the open page, though the
        // interface still shows it until it reports the page now selected
        // as opened: its channel sends for the page selected (TODO-7214).
        if state.selected.is_some_and(|(page, _)| page != opened.page) {
            return None;
        }
        let stamp = state.on_screen.filter(|stamp| stamp.page == opened.page)?;
        Some((opened.channel, protocol::rules::PageSub::new(stamp.page, stamp.sub)))
    }

    /// Tells the decoders which page is open for its table (RULE-58,
    /// RULE-111): a page left in the same view is closed by naming the one
    /// now open; a view no longer active is told none, the pause.
    fn settle_rules_page(&mut self, now_us: u64, sends: &mut Vec<Send>) {
        let wanted = self.rules_wanted();
        if wanted == self.rules_open {
            return;
        }
        let before = core::mem::replace(&mut self.rules_open, wanted);
        if let Some((channel, _)) = before {
            if let Some(state) = self.channels.get_mut(&channel) {
                state.gate.closing(now_us);
            }
            if wanted.is_none_or(|(now, _)| now != channel) {
                sends.push(Send::RulesPage { channel, page: None });
            }
        }
        if let Some((channel, page)) = wanted {
            sends.push(Send::RulesPage { channel, page: Some(page) });
        }
    }

    /// The page and sub-code a channel's decoder evaluates the table of,
    /// if one is open in it now.
    #[must_use]
    pub fn rules_open(&self, channel: u32) -> Option<protocol::rules::PageSub> {
        self.rules_open.filter(|(open, _)| *open == channel).map(|(_, page)| page)
    }

    /// Whether a page is open for typing: the active tab's open page's
    /// channel takes input now (`interaction.md` section 7.3). Only then do a phone's keys
    /// go beyond page navigation (decision 99).
    #[must_use]
    pub fn page_takes_keys(&self) -> bool {
        self.opened.is_some_and(|opened| self.on(opened.channel))
    }

    /// The viewer opened `opened` in the active tab, whose channel is
    /// `active`, or switched tabs.
    pub fn opened(&mut self, active: Option<u32>, opened: Option<PageKey>, now_us: u64) -> Vec<Send> {
        let mut sends = Vec::new();
        let opened = opened.filter(|key| Some(key.channel) == active);
        if (active, opened) == (self.active, self.opened) {
            return sends;
        }
        let before = (self.active, self.opened);
        self.active = active;
        self.opened = opened;
        // A page opened is a page selection, 3F7F (REQ-1502); the tab's
        // sub-page selections come by `select`.
        if let Some(key) = opened {
            let state = self.channels.entry(key.channel).or_insert_with(Channel::new);
            if state.selected.map(|(page, _)| page) != Some(key.page) {
                state.selected = Some((key.page, SUBCODE_ANY));
                state.parameters.clear();
                state.tell_select(key.channel, now_us, &mut sends);
            }
        }
        for channel in [before.0, active].into_iter().flatten() {
            self.tell(channel, now_us, &mut sends);
        }
        // The page that was open is no longer the one keys go to: its
        // table is evaluated no more, and nothing more is given for it
        // (page-rules.md RULE-58). The page now open is its channel's,
        // once its sub-page is on screen.
        self.settle_rules_page(now_us, &mut sends);
        if opened.is_none()
            && let Some(before) = before.1
        {
            // The interface stops typing into the page it had.
            sends.push(Send::Interface(TypingState {
                channel: before.channel,
                page: before.page,
                on: false,
                secure: false,
                refused: false,
                cursor: None,
                round_trip_us: None,
                wheel: false,
                asks: false,
                keys: false,
                asked: protocol::rules::KeyAsks::default(),
            }));
        }
        self.tell_interface(&mut sends);
        together(sends)
    }

    /// The push protocol version of the connection a channel is about to
    /// open, the one its WebSocket subprotocol named: the session's next
    /// HELLO names it and offers only what that version defines (the
    /// engine's DEC-6953 items 1 to 3). A version the engine does not
    /// speak changes nothing.
    pub fn push_version(&mut self, channel: u32, version: u32) {
        self.channels.entry(channel).or_insert_with(Channel::new).session.set_version(version);
    }

    /// A channel's input socket opened or closed. A connection begins with
    /// HELLO, and RESUME after it when the channel set RESUME and the
    /// session may be resumed (DOC-1923, REQ-RCH-013); a lost
    /// connection keeps what a resumption needs (`close`).
    pub fn input(&mut self, channel: u32, open: bool, secure: bool, now_us: u64) -> Vec<Send> {
        let mut sends = Vec::new();
        let state = self.channels.entry(channel).or_insert_with(Channel::new);
        let was_open = state.open;
        state.open = open;
        state.secure = open && secure;
        // The channel takes everything held as released when the connection
        // goes (DOC-1923), resumed or not.
        state.pointer_forgotten();
        state.down = Held::new();
        if open && !was_open {
            state.started = false;
            state.select_told = None;
            state.focus_told = None;
            state.cursor = None;
            state.round_trip_us = None;
            state.hello(channel, now_us, &mut sends);
        } else if !open {
            // RULE-111 case 2: everything local of the page is dropped,
            // and a report not yet acknowledged is never sent again
            // (RULE-46). The engine's session drops every RULE_EVENT sent
            // so far at the resumption, keeping the session and counting
            // what is sent again as the channel counts it (the engine's
            // DEC-6693 item 2), so a session whose page took input resumes
            // as any other (DEC-6659 item 3, as revised).
            state.session.discard_rule_events();
            state.session.close();
            if was_open {
                state.gate.forget();
                sends.push(Send::ConnectionEnded { channel });
            }
            state.started = false;
            state.select_told = None;
            state.focus_told = None;
            state.round_trip_us = None;
        }
        self.tell_interface(&mut sends);
        sends
    }

    /// The window gained or lost the keyboard focus.
    pub fn focused(&mut self, focused: bool, now_us: u64) -> Vec<Send> {
        self.unfocused = !focused;
        self.keys_moved(now_us)
    }

    /// A part of the browser took the keys from the page, or gave them
    /// back: the address field, a panel, a list.
    pub fn editing(&mut self, editing: bool, now_us: u64) -> Vec<Send> {
        self.editing = editing;
        self.keys_moved(now_us)
    }

    fn keys_moved(&mut self, now_us: u64) -> Vec<Send> {
        let mut sends = Vec::new();
        if let Some(channel) = self.active {
            self.tell(channel, now_us, &mut sends);
        }
        together(sends)
    }

    /// An intent from the interface (or the phone, through it): encoded
    /// and sent on only under every condition of REQ-INT-130, under the
    /// session's rate, a move at the pointer's pace; otherwise dropped.
    pub fn input_intent(&mut self, input: &InputIntent, now_us: u64) -> Vec<Send> {
        let mut sends = Vec::new();
        let mut wheel_changed = false;
        let channel = input.key.channel;
        if !self.on(channel) || self.opened != Some(input.key) || self.away() {
            return sends;
        }
        let Some(state) = self.channels.get_mut(&channel) else { return sends };
        // Nothing on screen, nothing to act on (REQ-1554 item 3); a new
        // selection not yet drawn leaves the old page's stamp, which the
        // channel drops (REQ-1555).
        let Some(on) = state.on_screen else { return sends };
        // Where the pointer is decides whose the wheel is (RULE-51 item 4).
        if let Intent::Mouse { at, .. } | Intent::Touch { at, .. } | Intent::Wheel { at, .. } = &input.intent {
            let before = state.gate.wheel_here();
            state.gate.pointer_at(*at);
            if state.gate.wheel_here() != before {
                wheel_changed = true;
            }
        }
        if matches!(input.intent, Intent::Mouse { .. } | Intent::Gone | Intent::Touch { .. }) {
            state.pointer(channel, &input.intent, on, now_us, &mut sends);
            if wheel_changed {
                self.tell_interface(&mut sends);
            }
            return together(sends);
        }
        // The wheel goes to the page only inside a rectangle an enabled
        // `wheel` rule applies in; anywhere else it is the browser's.
        if matches!(input.intent, Intent::Wheel { .. }) && !state.gate.wheel_here() {
            return sends;
        }
        // Text goes in Normalization Form C (DOC-1937,
        // REQ-INT-116), a KEY's text too; a paste goes as it was copied.
        let normalized = match &input.intent {
            Intent::Text(text) | Intent::Key { text: Some(text), .. } => nfc(text),
            _ => Cow::Borrowed(""),
        };
        // Every key goes as KEY, carrying its text (DOC-1935);
        // raw text is only what does not come from a key.
        let item = match &input.intent {
            Intent::Text(_) => Item::Text(&normalized),
            Intent::Key { action, key, mods, text: Some(_), base } => {
                Item::Event(Event::Key(event::Key { on, action: *action, key: *key, mods: *mods, text: Some(&normalized), base: *base, lost: false }))
            }
            intent => match intent.item(on) {
                Some(item) => item,
                None => return sends,
            },
        };
        // The waiting moves go before any other event (REQ-RCH-033), as
        // often as the pace allows (REQ-1357).
        state.flush_before_event(channel, now_us, &mut sends);
        state.send(channel, &item, now_us, &mut sends);
        together(sends)
    }

    /// The push connection's round trip, as the tab's fetcher measured
    /// it (REQ-RCH-016): shown in the strip while keys go to the channel.
    pub fn round_trip(&mut self, channel: u32, microseconds: u64) -> Vec<Send> {
        let mut sends = Vec::new();
        let Some(state) = self.channels.get_mut(&channel).filter(|state| state.open && state.focus_told == Some(true)) else { return sends };
        state.round_trip_us = Some(u32::try_from(microseconds).unwrap_or(u32::MAX));
        if self.on(channel) {
            self.tell_interface(&mut sends);
        }
        sends
    }

    /// Whether a channel is being waited on to answer HELLO, so
    /// [`Typing::tick`] has something to time.
    #[must_use]
    pub fn waiting(&self) -> bool {
        self.channels.values().any(|state| matches!(state.session.state(), State::Waiting(_)))
    }

    /// Time passes: a channel that has not answered HELLO within
    /// `WELCOME_TIMEOUT` takes no input, and the strip says so.
    pub fn tick(&mut self, now_us: u64) -> Vec<Send> {
        let mut sends = Vec::new();
        let mut refused = false;
        for state in self.channels.values_mut() {
            let waiting = matches!(state.session.state(), State::Waiting(_));
            state.session.tick(clock(now_us));
            refused |= waiting && state.session.state() == State::Refused;
        }
        if refused {
            self.tell_interface(&mut sends);
        }
        sends
    }

    /// `key` is about to open at sub-page `subpage`: that is its tab's
    /// selection, which the opening then does not replace with the page
    /// alone. Nothing is told yet; the sub-page's showing tells it.
    pub fn preselect(&mut self, key: PageKey, subpage: u16) {
        let state = self.channels.entry(key.channel).or_insert_with(Channel::new);
        state.selected = Some((key.page, subpage));
    }

    /// A channel's decoder is put to sleep while its tab stays: its
    /// session is forgotten as when the channel goes (REQ-INT-125), but
    /// the tab's selection is kept, and told again when the session next
    /// starts. Forgetting it lost the tab the sub-page it showed (DEC-6358,
    /// fault 9).
    pub fn channel_asleep(&mut self, channel: u32) {
        if let Some(mut state) = self.channels.remove(&channel) {
            state.session.forget();
            let mut kept = Channel::new();
            kept.selected = state.selected;
            kept.parameters = core::mem::take(&mut state.parameters);
            self.channels.insert(channel, kept);
        }
    }

    /// A channel no tab shows any more: its session is forgotten whole, so
    /// another connection to it is a new session (REQ-INT-125).
    pub fn channel_gone(&mut self, channel: u32) {
        if let Some(mut state) = self.channels.remove(&channel) {
            state.session.forget();
        }
    }
}

mod gate;
mod pointer;
mod records;
mod rules;

#[cfg(test)]
mod tests;
