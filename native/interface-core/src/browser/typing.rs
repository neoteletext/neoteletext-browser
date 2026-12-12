//! Typing into a page (`interaction.md` section 7): while
//! the page open is a page of a channel that takes input, the viewer's
//! keys are the channel's, as a terminal's are its host's, and the mouse
//! and the contacts of a touch screen on the page too. The browser draws
//! the channel's cursor, and in the strip who is listening; what is typed
//! shows only as the channel draws it. The trusted core decides whether input goes, paces
//! the pointer and encodes it; this only gives it intents (REQ-INT-132,
//! `RETURN-CHANNEL.md` REQ-RCH-036).

use alloc::string::String;
use alloc::vec::Vec;

use neoteletext_input::event::{Action, KeyCode, MouseAction, Point, printable};
use neoteletext_input::held::MAX_HELD_KEYS;
use neoteletext_input::{MAX_COMPOSE, MAX_PASTE};

use crate::browser::{Browser, Output};
use crate::canvas::{CELL_HEIGHT, CELL_WIDTH, PAGE_HEIGHT, PAGE_WIDTH, PageKey};
use crate::input::{Intent, TouchPhase, mouse_button};
use crate::wall::cell_in;

use super::pointer::wheel_owner::WheelOwner;

mod asked;
mod draw;

pub use asked::{AskedKey, AskedKeys, KeyNamed};

pub use crate::regis::BLINK_MILLISECONDS;
/// A bar cursor's width as a share of a cell.
const BAR_SHARE: f64 = 0.15;
/// A block cursor's outline as a share of a cell's width.
const BLOCK_LINE_SHARE: f64 = 0.12;
/// The wheel's unit: 1/120th of a line (DOC-1938).
const WHEEL_UNITS_PER_LINE: f64 = crate::WHEEL_UNITS_PER_LINE as f64;
/// Turns of a wheel that moves in notches, in lines, as a channel gets
/// them: at least a whole line a notch (DOC-1938). macOS
/// reports a slow notch as a tenth of a line, which a list that moves a
/// line at a time would need ten notches to show; a faster notch, past a
/// line, keeps its acceleration. A trackpad's pixels are not notches and
/// are not changed.
#[must_use]
pub fn notched(lines: f64) -> f64 {
    if lines != 0.0 && lines.abs() < 1.0 { lines.signum() } else { lines }
}

/// Mouse buttons tracked as held, as DOC-1938's `button` numbers them:
/// a move's mask of the buttons held is a byte.
const BUTTONS: u8 = 8;
// Every button the browser sends is tracked.
const _: () = assert!(mouse_button::FORWARD < BUTTONS);

/// The cursor a channel placed, as the trusted core checked it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorView {
    /// 1 to 23.
    pub row: u8,
    /// 0 to 39.
    pub column: u8,
    /// Block, as the engine's cursor record says.
    pub flags: u8,
}

/// Whether keys go to the open page's channel, as the trusted core said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "on, secure, refused, wheel, asks and keys are independent facts the trusted core reports (protocol::interaction::Typing), not states of one thing"
)]
pub struct TypingView {
    /// The channel.
    pub channel: u32,
    /// Its open page.
    pub page: u16,
    /// Keys go to it now.
    pub on: bool,
    /// They go encrypted.
    pub secure: bool,
    /// The channel did not answer, or refused: it takes no input.
    pub refused: bool,
    /// The cursor, if the channel placed one on this page.
    pub cursor: Option<CursorView>,
    /// The push connection's last round trip, in microseconds
    /// (REQ-RCH-016).
    pub round_trip_us: Option<u32>,
    /// The channel uses the mouse wheel over its pages (`push.wheel`,
    /// DEC-6447); otherwise, over a page with sub-pages, the wheel steps
    /// them.
    pub wheel: bool,
    /// The open page's rule table asks for input of some class: the wheel
    /// over its picture is then the page's (DEC-6633 item 2, REQ-6632).
    pub asks: bool,
    /// The open page's rule table asks for the keyboard, keys or text
    /// (RULE-52 item 1): the keys it names are then the page's
    /// ([`AskedKeys`], REQ-7037). Otherwise nothing typed would leave for
    /// the page (REQ-6523), and the whole keyboard is the browser's own
    /// viewer's (REQ-756, REQ-890).
    pub keys: bool,
}

/// The browser's typing state.
#[derive(Debug, Default)]
pub(super) struct TerminalUi {
    typing: Option<TypingView>,
    /// What of the keyboard the open page's table asks for (REQ-7037).
    asked: AskedKeys,
    /// The keys whose press went to the page and that are still down, at
    /// most as many as the trusted core follows: their repeats and their
    /// release go to the page too, whatever the modifiers have become.
    page_keys: Vec<KeyCode>,
    /// The browser's own modifier is held: Command on macOS, Control and
    /// Shift elsewhere. A click is then the browser's, not the host's.
    browser_modifier: bool,
    /// When the cursor last moved, for its blink.
    moved: u64,
    /// The mouse buttons held on the page, bit `n` for button `n`.
    buttons: u8,
    /// The modifiers held, as DOC-1935 numbers them, which go with
    /// every press, release, move and wheel turn (REQ-RCH-005).
    mods: u8,
    /// Where the pointer was last given as on the open page: a move goes
    /// for each change of it, and its leaving the page is gone
    /// (REQ-RCH-030, REQ-RCH-034).
    last_dot: Option<Point>,
    /// The contacts given to the channel, each where it was last given:
    /// at most `MAX_CONTACTS`, the most the trusted core numbers.
    touches: Vec<(u64, Point)>,
    /// The contacts that began on a link, and which: the browser's, never
    /// the channel's, followed if they lift on it (REQ-RCH-048).
    link_touches: Vec<(u64, (PageKey, usize))>,
}

/// The longest prefix of `text` of at most `limit` bytes, whole characters.
fn cut(text: &str, limit: usize) -> &str {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or("")
}

impl Browser {
    /// The trusted core's word on typing for the open page.
    pub fn set_typing(&mut self, typing: TypingView, now: u64) {
        let state = &mut self.typing;
        let moved = state.typing.and_then(|old| old.cursor) != typing.cursor;
        // Another page, or none taking input: the trusted core releases
        // what the page before held (REQ-207).
        if !typing.on || state.typing.is_none_or(|old| (old.channel, old.page) != (typing.channel, typing.page)) {
            state.page_keys.clear();
        }
        if !typing.on {
            // The trusted core sends gone for what the channel held.
            state.buttons = 0;
            state.last_dot = None;
            state.touches.clear();
            state.link_touches.clear();
        }
        if moved {
            state.moved = now;
        }
        state.typing = Some(typing);
        // Nor does any contact press a control now (REQ-1370).
        #[cfg(feature = "links")]
        if !typing.on {
            self.forget_touch_look();
        }
        // Whether a click goes to the channel decides what lights.
        #[cfg(feature = "links")]
        self.relight();
    }

    /// The page keys go to now, if any: the open page, from the moment it
    /// is shown, while its channel takes input (REQ-3937 item 1). A click
    /// on a list at the left chooses a page and leaves the keys here.
    #[must_use]
    pub fn typing_target(&self) -> Option<PageKey> {
        self.mouse_target()
    }

    /// What of the keyboard the open page's table asks for, as the
    /// trusted core said with its word on typing (REQ-7037).
    pub fn set_asked_keys(&mut self, asked: AskedKeys) {
        self.typing.asked = asked;
    }

    /// The page some of the keyboard goes to now, if any: the page keys
    /// would go to, while its rule table asks for the keyboard. A page
    /// with no table, or one whose table asks for no key and no text, is
    /// sent nothing typed (REQ-6523, RULE-50); were its keys still given
    /// to its channel they would be dropped there, so they stay the
    /// browser's own viewer's, as on a channel that takes no input: page
    /// numbers, the Fastext keys, Index, reveal, hold and mix (REQ-756,
    /// REQ-890). A list or the strip that has the keys keeps them from
    /// both (REQ-2944). Which keys go is [`Browser::key_target`]'s to
    /// say, and whether text goes [`Browser::text_target`]'s.
    #[must_use]
    pub fn keyboard_target(&self) -> Option<PageKey> {
        self.typing_target().filter(|_| self.typing.typing.is_some_and(|typing| typing.keys))
    }

    /// The page a key goes to, if it is the page's and not the viewer's
    /// (REQ-7037): the page some of the keyboard goes to, when its table
    /// names the key, or asks for text and the key types. A repeat or a
    /// release follows its press: a key the page was given going down is
    /// the page's until it comes up, so the page never holds a key whose
    /// release the viewer took. Every other key is the browser's own
    /// viewer's, which then acts on it; no key goes to both.
    #[must_use]
    pub fn key_target(&self, action: Action, key: KeyCode, mods: u8, text: Option<&str>, base: Option<char>) -> Option<PageKey> {
        let state = &self.typing;
        let held = action != Action::Press && state.page_keys.contains(&key);
        // A key no script is ever given stays the browser's on a script's
        // page, whatever the page asks for (script-api.md section 4.6).
        self.keyboard_target().filter(|_| held || (state.asked.takes(key, mods, text, base) && !self.kept_from_script(key, mods)))
    }

    /// Whether Escape, pressed alone, is the page's key and not the
    /// browser's (REQ-7037, REQ-6362 item 1).
    pub(super) fn escape_is_pages(&self) -> bool {
        neoteletext_input::keys::code("Escape").is_some_and(|escape| self.key_target(Action::Press, KeyCode::Functional(escape), 0, None, None).is_some())
    }

    /// The page text that is no key goes to, if any: a paste, an input
    /// method's composition and what it commits, and a phone's typed
    /// text, while the page's table asks for text (REQ-7037). Otherwise
    /// they are the browser's own, as on a channel that takes no input.
    #[must_use]
    pub fn text_target(&self) -> Option<PageKey> {
        self.keyboard_target().filter(|_| self.typing.asked.text)
    }

    /// Whether the open page's channel takes input, by the trusted core's
    /// word: the keys are then the page's and never a list's. It goes by
    /// the channel, not the page, so that no list takes the keys in the
    /// moment between a page being chosen and the core's word on it.
    pub(super) fn channel_takes_keys(&self) -> bool {
        let channel = self.opened().map(|key| key.channel);
        self.typing.typing.is_some_and(|typing| typing.on && Some(typing.channel) == channel)
    }

    /// The page the mouse goes to while the pointer is over it: the open
    /// page, while the trusted core says its channel takes input. Pointer
    /// events go by where the pointer is (neoteletext-common's REQ-1554).
    fn mouse_target(&self) -> Option<PageKey> {
        let typing = self.typing.typing.filter(|typing| typing.on)?;
        let key = PageKey { channel: typing.channel, page: typing.page };
        // While a panel, popover or list of the strip is open, the keys are
        // the strip's (`history-and-bookmarks.md` section 2.4).
        (self.opened() == Some(key) && !self.editing && !self.strip_has_keys()).then_some(key)
    }

    /// Whether another part of the browser has the keys, so that the page
    /// does not hold the keyboard focus (neoteletext-common's REQ-1554).
    #[must_use]
    pub fn keys_elsewhere(&self) -> bool {
        self.editing || self.strip_has_keys() || self.list_with_keys().is_some()
    }

    /// Whether a panel, popover or list of the strip is open, which then
    /// takes the keys rather than the page's channel.
    pub(super) fn strip_has_keys(&self) -> bool {
        self.settings_open()
            || self.history_open()
            || self.known_editing()
            || self.console_searching()
            || self.bookmarks_open()
            || self.star_open()
            || self.popup_open()
            // The open filmstrip lies over the page: Escape closes it and
            // the wheel slides it (REQ-6640 items 6 and 9).
            || self.filmstrip_open()
    }

    /// Whether the input method's preedit goes to the channel (`interaction.md` section 7.3):
    /// whenever text goes to it.
    #[must_use]
    pub fn composes_for_channel(&self) -> bool {
        self.text_target().is_some()
    }

    /// The browser's own modifier is held or released.
    pub fn set_browser_modifier(&mut self, held: bool) {
        self.typing.browser_modifier = held;
    }

    /// The modifiers held now, as DOC-1935 numbers them: the
    /// mouse's events carry them (DOC-1938, REQ-RCH-005).
    pub fn set_mouse_modifiers(&mut self, mods: u8) {
        self.typing.mods = mods;
    }

    /// Where the pointer is on the open page, while it is over it: the cell
    /// and the page image's pixel.
    fn pointer_on_page(&self) -> Option<Point> {
        self.page_point(self.pointer)
    }

    /// The dot of the open page's image under `point`, and the cell it
    /// lies in (DOC-1946): the dot first, rounded down and kept
    /// inside the image, and the cell from it, 12 by 20 dots to a cell, so
    /// the dot is always inside its cell, as the trusted core's reader
    /// requires (REQ-INT-127).
    fn page_point(&self, point: crate::geometry::Point) -> Option<Point> {
        let (key, rect) = self.wall.open()?;
        // On a ReGIS picture with its row of prompts beneath, the place the
        // teletext page beneath has the cell under the pointer (REQ-6379).
        let point = self.wall.grid_point(key, rect, point)?;
        cell_in(rect, point)?;
        let x = (point.x - rect.x0) / rect.width() * f64::from(PAGE_WIDTH);
        let y = (point.y - rect.y0) / rect.height() * f64::from(PAGE_HEIGHT);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "within the page raster, as cell_in checked")]
        let (x, y) = (x as u32, y as u32);
        let x = x.min(u32::from(PAGE_WIDTH).saturating_sub(1));
        let y = y.min(u32::from(PAGE_HEIGHT).saturating_sub(1));
        let (column, row) = (x.checked_div(u32::from(CELL_WIDTH))?, y.checked_div(u32::from(CELL_HEIGHT))?);
        Some(Point { column, row, pixels: Some((x, y)), mods: self.typing.mods })
    }

    /// Whether the mouse is the channel's: keys go to it, the pointer is
    /// over the open page, and not with the browser's modifier, which
    /// always keeps a click the browser's (DOC-1938,
    /// REQ-INT-115, REQ-INT-136).
    fn mouse_is_hosts(&self) -> bool {
        self.mouse_target().is_some() && !self.typing.browser_modifier && self.pointer_on_page().is_some()
    }

    /// Whether a click on the open page is the host's: the mouse is, and
    /// the pointer is not on a link the page declares, which is the
    /// browser's on every page, so a plain click follows it and no press
    /// or release of any button on it reaches the channel (the owner's
    /// revision of 28 October 2026, decision 122: "links must be acted
    /// upon by the client browser"). A control is not a link.
    pub(in crate::browser) fn click_is_hosts(&self) -> bool {
        #[cfg(feature = "links")]
        if self.pointer_on_link() {
            return false;
        }
        self.mouse_is_hosts()
    }

    fn send(&mut self, target: PageKey, intent: Intent) {
        self.outputs.push(Output::Terminal { key: target, intent });
    }

    /// A key the page asks for, while keys go to a channel: `key` is its
    /// unshifted character or functional code, `mods` the protocol's
    /// bits, `text` what it typed and `base` the United States layout's
    /// character of the same physical key. A key that is not the page's
    /// ([`Browser::key_target`]) is not sent. Nothing is drawn for it: the
    /// channel draws what it makes of the key.
    pub fn terminal_key(&mut self, action: Action, key: KeyCode, mods: u8, text: Option<&str>, base: Option<char>) {
        let Some(target) = self.key_target(action, key, mods, text, base) else { return };
        let held = &mut self.typing.page_keys;
        match action {
            Action::Press if !held.contains(&key) && held.len() < MAX_HELD_KEYS => held.push(key),
            Action::Release => held.retain(|down| *down != key),
            Action::Press | Action::Repeat => {}
        }
        let text = text.map(|text| cut(text, neoteletext_input::MAX_KEY_TEXT)).filter(|text| !text.is_empty()).map(String::from);
        self.send(target, Intent::Key { action, key, mods, text, base });
    }

    /// Text an input method committed, or a phone typed, while keys go to
    /// a channel: one intent, without control characters. Nothing is
    /// drawn for it: the channel draws what it makes of the text.
    pub fn terminal_text(&mut self, text: &str) {
        let Some(target) = self.text_target() else { return };
        let printable: String = cut(text, MAX_PASTE).chars().filter(|&character| printable(character)).collect();
        if !printable.is_empty() {
            self.send(target, Intent::Text(printable));
        }
    }

    /// The browser's paste shortcut while keys go to a channel: the text as
    /// one PASTE (REQ-INT-136), data the channel never takes as keys.
    pub fn terminal_paste(&mut self, text: &str) -> bool {
        let Some(target) = self.text_target() else { return false };
        let text = cut(text, MAX_PASTE);
        if text.is_empty() {
            return false;
        }
        self.send(target, Intent::Paste(String::from(text)));
        true
    }

    /// The input method's preedit, `cursor` a code-point offset into it; an
    /// empty preedit ends composition.
    pub fn terminal_compose(&mut self, cursor: u32, text: &str) -> bool {
        let Some(target) = self.text_target() else { return false };
        let text = cut(text, MAX_COMPOSE);
        let length = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
        self.send(target, Intent::Compose { cursor: cursor.min(length), text: String::from(text) });
        true
    }

    /// A button other than the main one pressed over the open page:
    /// middle, right, back or forward, as MOUSE numbers them. It is the
    /// channel's while the mouse is (REQ-RCH-005), once the browser's own
    /// uses of the button, none of them over the page, have not taken it.
    /// Returns whether it went.
    pub fn other_button_pressed(&mut self, button: u8) -> bool {
        button != mouse_button::LEFT && self.terminal_button(MouseAction::Press, button)
    }

    /// A button other than the main one let go: released to the channel
    /// when it saw the press.
    pub fn other_button_released(&mut self, button: u8) -> bool {
        button != mouse_button::LEFT && self.terminal_button(MouseAction::Release, button)
    }

    /// A button pressed or released on the open page while the mouse is
    /// the channel's (REQ-INT-115, REQ-RCH-005).
    pub(in crate::browser) fn terminal_button(&mut self, action: MouseAction, button: u8) -> bool {
        let Some(target) = self.mouse_target() else { return false };
        let Some(at) = self.pointer_on_page() else { return false };
        if action == MouseAction::Press && !self.click_is_hosts() {
            return false;
        }
        let bit = 1_u8.checked_shl(u32::from(button)).filter(|_| button < BUTTONS).unwrap_or(0);
        match action {
            MouseAction::Press => self.typing.buttons |= bit,
            MouseAction::Release if self.typing.buttons & bit == 0 => return false,
            MouseAction::Release => self.typing.buttons &= !bit,
            MouseAction::Move | MouseAction::Gone => {}
        }
        // The channel now knows where the pointer is: leaving the page is
        // gone, even with no move since (REQ-RCH-034).
        self.typing.last_dot = Some(at);
        self.send(target, Intent::Mouse { action, button, at });
        true
    }

    /// The pointer moved: over the open page, each change of the dot is a
    /// move for the channel, buttons held or not (DOC-1945,
    /// REQ-RCH-030), which the trusted core paces; off it, onto the border,
    /// the browser's controls or out of the window, gone (REQ-RCH-034).
    pub(in crate::browser) fn terminal_moved(&mut self) {
        let Some(target) = self.mouse_target() else {
            // Keys stopped going: the trusted core sent gone itself.
            self.typing.last_dot = None;
            return;
        };
        match self.pointer_on_page() {
            Some(at) => {
                if self.typing.last_dot != Some(at) {
                    self.typing.last_dot = Some(at);
                    let buttons = self.typing.buttons;
                    self.send(target, Intent::Mouse { action: MouseAction::Move, button: buttons, at });
                }
            }
            None => {
                if self.typing.last_dot.take().is_some() {
                    // Gone releases what was held, without a click.
                    self.typing.buttons = 0;
                    self.send(target, Intent::Gone);
                }
            }
        }
    }

    /// A contact on a touch screen, at `x`, `y` in logical pixels, as the
    /// system reported it (REQ-RCH-041 to REQ-RCH-048): while keys go to
    /// the open page's channel, a contact that begins on the page is the
    /// channel's, and goes as an intent the trusted core numbers; one that
    /// begins on a link the page declares is the browser's, and follows the
    /// link if it lifts on it, the channel never told of it. A contact that
    /// leaves the page is cancelled for the channel. Returns whether the
    /// contact was taken; the browser has no touch gestures of its own yet.
    pub fn touch(&mut self, phase: TouchPhase, contact: u64, x: f64, y: f64) -> bool {
        let point = crate::geometry::Point::new(x, y);
        // A finger on a ReGIS picture presses the drawing under it, and
        // does not hover (REQ-6374).
        self.regis_finger(matches!(phase, TouchPhase::Began | TouchPhase::Moved).then_some(point));
        let Some(target) = self.mouse_target() else { return false };
        if let Some(place) = self.typing.link_touches.iter().position(|(system, _)| *system == contact) {
            if phase == TouchPhase::Ended {
                let (_, link) = self.typing.link_touches.swap_remove(place);
                self.follow_touched_link(point, link);
            } else if phase == TouchPhase::Cancelled {
                self.typing.link_touches.swap_remove(place);
            }
            return true;
        }
        let at = self.page_point(point);
        let known = self.typing.touches.iter().position(|(system, _)| *system == contact);
        match (phase, known, at) {
            (TouchPhase::Began, None, Some(at)) => {
                #[cfg(feature = "links")]
                if let Some(link) = self.link_at(point) {
                    if self.typing.link_touches.len() < neoteletext_input::MAX_CONTACTS {
                        self.typing.link_touches.push((contact, link));
                    }
                    return true;
                }
                if self.typing.touches.len() >= neoteletext_input::MAX_CONTACTS {
                    return true;
                }
                self.typing.touches.push((contact, at));
                self.send(target, Intent::Touch { phase, contact, at });
                #[cfg(feature = "links")]
                self.touch_look(contact, Some(point));
                true
            }
            (TouchPhase::Moved, Some(place), Some(at)) => {
                if self.typing.touches.get(place).is_some_and(|(_, last)| *last != at) {
                    if let Some(entry) = self.typing.touches.get_mut(place) {
                        entry.1 = at;
                    }
                    self.send(target, Intent::Touch { phase, contact, at });
                }
                #[cfg(feature = "links")]
                self.touch_look(contact, Some(point));
                true
            }
            (TouchPhase::Ended | TouchPhase::Cancelled | TouchPhase::Moved, Some(place), at) => {
                let (_, last) = self.typing.touches.swap_remove(place);
                // Lifted on the page, a lift; lifted or moved off it, or
                // taken by the system, gone.
                let phase = if phase == TouchPhase::Ended && at.is_some() { TouchPhase::Ended } else { TouchPhase::Cancelled };
                self.send(target, Intent::Touch { phase, contact, at: at.unwrap_or(last) });
                #[cfg(feature = "links")]
                self.touch_look(contact, None);
                true
            }
            _ => false,
        }
    }

    /// A contact that began on a link lifted at `point`: the link is
    /// followed when it lifted on the same link, as a click on it is
    /// (decision 122).
    #[cfg_attr(not(feature = "links"), expect(unused_variables, clippy::unused_self, reason = "without links no contact begins on a link"))]
    fn follow_touched_link(&mut self, point: crate::geometry::Point, link: (PageKey, usize)) {
        #[cfg(feature = "links")]
        if self.link_at(point) == Some(link)
            && let Some(click) = self.wall.cell_at(point)
        {
            let version = self.versions.get(&click.key).copied().unwrap_or_default();
            self.outputs.push(Output::Cell(crate::wall::CellClick { version, ..click }));
        }
    }

    /// The pointer entered or left the control whose first cell is
    /// `column`, `row` on the page `key` (DOC-1940);
    /// told only while keys go to that page. Only links know the controls.
    #[cfg(feature = "links")]
    pub(in crate::browser) fn terminal_hover(&mut self, key: PageKey, column: u8, row: u8, leave: bool) {
        if self.mouse_target() == Some(key) {
            self.send(key, Intent::Hover { leave, column, row });
        }
    }

    /// The wheel, in lines, over the open page: the channel's where its
    /// rule table claims it (DOC-1938, RULE-51 item 4), as the one
    /// decision of whose the wheel is says (REQ-6632); `None` when it is
    /// the browser's, to step or to scroll.
    pub fn terminal_wheel(&mut self, across: f64, down: f64) -> Option<bool> {
        if self.wheel_owner() != WheelOwner::Page {
            return None;
        }
        let target = self.mouse_target()?;
        let at = self.pointer_on_page()?;
        #[allow(clippy::cast_possible_truncation, reason = "a wheel's lines, far inside i32 once scaled")]
        let (dx, dy) = (libm::round(across * WHEEL_UNITS_PER_LINE) as i32, libm::round(down * WHEEL_UNITS_PER_LINE) as i32);
        if (dx, dy) == (0, 0) {
            return Some(false);
        }
        self.send(target, Intent::Wheel { dx, dy, at });
        Some(false)
    }

    /// Whether the browser's own modifier is held, which keeps the wheel
    /// the browser's (REQ-4112).
    pub(in crate::browser) const fn typing_modifier_held(&self) -> bool {
        self.typing.browser_modifier
    }

    /// Whether the open page's rule table claims the wheel at the pointer:
    /// the page takes the mouse, the pointer is on its picture, and the
    /// trusted core last said the pointer is inside a `wheel` rule's
    /// rectangle (RULE-51 item 4, DEC-6573 item 8).
    pub(in crate::browser) fn page_claims_wheel(&self) -> bool {
        self.mouse_target().is_some() && self.typing.typing.is_some_and(|typing| typing.wheel) && self.pointer_on_page().is_some()
    }

    /// Whether the open page's rule table asks for input, so that the
    /// wheel over its picture is the page's and not the browser's to step:
    /// the page takes the mouse, the pointer is on its picture, and the
    /// trusted core last said its table's interest mask is not empty
    /// (RULE-52 item 1; the owner, 18 November 2026: "if events have not
    /// been requested by the server then that behaviour is true when also
    /// over the window", DEC-6633 item 2).
    pub(in crate::browser) fn page_asks_input(&self) -> bool {
        self.mouse_target().is_some() && self.typing.typing.is_some_and(|typing| typing.asks) && self.pointer_on_page().is_some()
    }

    /// While a cursor shows, the window draws again at its blink.
    pub(in crate::browser) fn terminal_frame_interval(&self) -> Option<u64> {
        self.typing_target()?;
        let typing = self.typing.typing?;
        typing.cursor.map(|_| BLINK_MILLISECONDS)
    }
}

#[cfg(test)]
mod tests;
