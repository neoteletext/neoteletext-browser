//! The clipboard and the menus: the fields' cut, copy and paste, the menu
//! bar's items, and the Dock menu's choices.

use dock_menu::{Choice, EditAction, MenuAction, MenuItem, Shortcut, ShortcutKey};
use interface_core::browser::{Key as BrowserKey, Modifiers};
use protocol::ToCore;
use winit::event_loop::ActiveEventLoop;

use super::App;

/// The edit a clipboard key makes with the browser's modifier; Select All
/// is the interface core's own shortcut.
pub(super) fn clipboard_key(character: &str) -> Option<EditAction> {
    match character.to_ascii_lowercase().as_str() {
        "x" => Some(EditAction::Cut),
        "c" => Some(EditAction::Copy),
        "v" => Some(EditAction::Paste),
        _ => None,
    }
}

/// The key, with the browser's modifier, that a menu bar item with the
/// browser's action gives the interface core.
fn menu_key(shortcut: Shortcut) -> (BrowserKey<'static>, Modifiers) {
    let key = match shortcut.key {
        ShortcutKey::Text(text) => BrowserKey::Text(text),
        ShortcutKey::Left => BrowserKey::Left,
        ShortcutKey::Right => BrowserKey::Right,
    };
    (key, Modifiers { command: true, shift: shortcut.shift, alt: shortcut.alt, ..Modifiers::default() })
}

/// The most of the clipboard any taker uses: the longest field, the address
/// field, or a paste to a channel, a PASTE of at most `MAX_PASTE` bytes (the
/// input system's REQ-INT-103), which cuts its own to that.
#[cfg(feature = "interaction")]
const MAX_CLIPBOARD: usize =
    if neoteletext_input::MAX_PASTE > interface_core::browser::MAX_ADDRESS { neoteletext_input::MAX_PASTE } else { interface_core::browser::MAX_ADDRESS };
#[cfg(not(feature = "interaction"))]
const MAX_CLIPBOARD: usize = interface_core::browser::MAX_ADDRESS;

/// The clipboard's text as far as any taker uses it, cut on a character
/// boundary as soon as it is read (finding F-54), the rest let go: the
/// clipboard is any program's to fill, and nothing past the bound is
/// kept or passed on.
fn bounded(mut text: String) -> String {
    if text.len() > MAX_CLIPBOARD {
        let end = (0..=MAX_CLIPBOARD).rev().find(|&end| text.is_char_boundary(end)).unwrap_or(0);
        text.truncate(end);
        text.shrink_to_fit();
    }
    text
}

/// The system clipboard: `AppKit`'s pasteboard on macOS and the Win32
/// clipboard on Windows.
#[cfg(not(target_os = "linux"))]
pub(super) type SystemClipboard = arboard::Clipboard;

/// Linux has no system clipboard the interface can open, so this has no
/// value: the only clipboard built for Linux was an X11 client's, X11 is
/// not supported and none of its code is built (DEC-7604 item 4), and the
/// interface is given no X display (item 3). Cut, Copy and Paste therefore
/// find no clipboard on Linux until one is built on the Wayland connection
/// the window already holds.
#[cfg(target_os = "linux")]
pub(super) enum SystemClipboard {}

/// Why Linux's clipboard cannot be opened: there is none.
#[cfg(target_os = "linux")]
pub(super) struct Unavailable;

#[cfg(target_os = "linux")]
impl SystemClipboard {
    /// Never opens: see the type.
    fn new() -> Result<Self, Unavailable> {
        Err(Unavailable)
    }

    /// Never called: the type has no value.
    fn get_text(&mut self) -> Result<String, Unavailable> {
        match *self {}
    }

    /// Never called: the type has no value.
    fn set_text(&mut self, _text: &str) -> Result<(), Unavailable> {
        match *self {}
    }
}

impl App {
    /// The system clipboard, opened when first needed.
    fn clipboard(&mut self) -> Option<&mut SystemClipboard> {
        if self.clipboard.is_none() {
            self.clipboard = SystemClipboard::new().ok();
        }
        self.clipboard.as_mut()
    }

    /// The clipboard's text; `None` when it holds none.
    pub(super) fn clipboard_text(&mut self) -> Option<String> {
        self.clipboard()?.get_text().ok().map(bounded)
    }

    /// Puts `text` on the clipboard; returns whether it is there.
    pub(super) fn copy_text(&mut self, text: &str) -> bool {
        self.clipboard().is_some_and(|clipboard| clipboard.set_text(text).is_ok())
    }

    /// Cut, Copy, Paste or Select All in the browser's field with the keys
    /// (`menu-bar.md` section 4); a paste while keys go to a channel goes
    /// to the channel (decision 49). Returns whether the window needs
    /// drawing again.
    pub(super) fn edit_field(&mut self, action: EditAction) -> bool {
        let now = self.now();
        match action {
            EditAction::Copy => {
                if let Some(text) = self.view.browser.selected_text() {
                    self.copy_text(&text);
                }
                false
            }
            // Removed only once it is on the clipboard.
            EditAction::Cut => {
                let copied = self.view.browser.selected_text().is_some_and(|text| self.copy_text(&text));
                copied && self.view.browser.cut(now).is_some()
            }
            EditAction::Paste => {
                #[cfg(feature = "interaction")]
                if self.view.browser.text_target().is_some() {
                    return self.paste();
                }
                self.clipboard_text().is_some_and(|text| self.view.browser.paste_text(&text, now))
            }
            EditAction::SelectAll => self.view.browser.key(BrowserKey::Text("a"), Modifiers { command: true, ..Modifiers::default() }, now),
        }
    }

    /// An item of the menu bar: the key it names given to the interface
    /// core, so a menu item and its key do the same (requirement 12.5).
    /// Returns whether the window needs drawing again.
    pub(super) fn menu_chosen(&mut self, event_loop: &ActiveEventLoop, item: &MenuItem) -> bool {
        match item.action {
            MenuAction::Browser => {
                let Some(shortcut) = item.shortcut else { return false };
                let (key, modifiers) = menu_key(shortcut);
                let now = self.now();
                self.view.browser.key(key, modifiers, now)
            }
            MenuAction::NewPrivateWindow => {
                self.send(event_loop, &ToCore::NewWindow { private: true });
                false
            }
            MenuAction::TabToNewWindow => {
                if let Some(message) = self.tab_to_new_window() {
                    self.send(event_loop, &message);
                }
                false
            }
            MenuAction::FullScreen => {
                let now = self.now();
                self.view.browser.toggle_full_screen(now)
            }
            MenuAction::Edit(action) => self.edit_field(action),
            // The system answers its own items; they never come here.
            MenuAction::System(_) => false,
        }
    }

    /// An item of the Dock menu: a tab chosen, or every tab muted or not.
    pub(super) fn dock_chosen(&mut self, event_loop: &ActiveEventLoop, choice: Choice) {
        let message = match choice {
            Choice::Tab(index) => match u8::try_from(index) {
                Ok(index) => ToCore::SelectTab(index),
                Err(_) => return,
            },
            Choice::MuteAll(muted) => ToCore::MuteAll(muted),
        };
        self.send(event_loop, &message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finding F-54: the clipboard's text is cut to what any taker uses as
    /// soon as it is read, on a character boundary.
    #[test]
    fn the_clipboard_is_cut_as_soon_as_it_is_read() {
        let huge = "é".repeat(MAX_CLIPBOARD);
        let cut = bounded(huge);
        assert!(cut.len() <= MAX_CLIPBOARD && cut.len() > MAX_CLIPBOARD - "é".len(), "{}", cut.len());
        assert!(cut.chars().all(|character| character == 'é'), "cut on a character boundary");
        assert!(cut.capacity() <= MAX_CLIPBOARD, "the rest is let go");
        assert_eq!(bounded("short".into()), "short");
    }

    /// An address of RFC 9110's 8,000 octets pastes whole (neoteletext-common's
    /// REQ-1661 item 3).
    #[test]
    fn the_clipboard_holds_a_whole_address() {
        let longest = "a".repeat(8_000);
        assert_eq!(bounded(longest.clone()), longest);
    }

    /// Every menu bar item with the browser's action does what its key
    /// does: the interface core takes the key, in a window with two tabs,
    /// history either way and an open page. A key the core does not know
    /// would make the item do nothing. The menu bar is macOS's, so its keys
    /// are tried in macOS's frame on every platform the test runs on: the
    /// wall's Command-G is Control-Shift-G elsewhere (REQ-772).
    #[test]
    fn every_menu_item_s_key_is_taken() {
        use interface_core::browser::{Browser, Frame, StripState, TabInfo};
        let window = || {
            let mut browser = Browser::new(Frame { window_buttons: false, ..crate::window::FRAME });
            let tab = |title: &str| TabInfo {
                title: title.into(),
                colour: 0,
                channel: 1,
                muted: false,
                private: false,
                costly: false,
                address: String::new(),
                page: None,
                subpage: None,
                page_title: String::new(),
            };
            browser.set_tabs(vec![tab("one"), tab("two")], 0);
            browser.set_strip(StripState { back: true, forward: true, ..StripState::default() });
            browser
        };
        let mut checked = 0;
        for item in dock_menu::menu_items().filter(|item| item.action == MenuAction::Browser) {
            let shortcut = item.shortcut.expect("a browser item has a key");
            let (key, modifiers) = menu_key(shortcut);
            let mut browser = window();
            assert!(browser.key(key, modifiers, 0), "{} ({shortcut:?}) is not taken", item.title);
            checked += 1;
        }
        assert!(checked >= 20, "the menu bar's browser items: {checked}");
    }
}
