//! The keys: what the host translates a key into, the modifiers held,
//! and where each key goes, the panels in their order, the address field,
//! links, the page's controls, and the browser's own shortcuts.

use crate::browser::{Browser, OpenKind, Output, WindowAction};

/// A key the browser handles, as the host translates it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key<'a> {
    /// Text typed or composed by an input method.
    Text(&'a str),
    /// Return or Enter.
    Enter,
    /// Escape.
    Escape,
    /// Backspace: deletes before the caret.
    Backspace,
    /// Delete: deletes after the caret.
    Delete,
    /// The left arrow.
    Left,
    /// The right arrow.
    Right,
    /// The up arrow.
    Up,
    /// The down arrow.
    Down,
    /// Home.
    Home,
    /// End.
    End,
    /// Page Up.
    PageUp,
    /// Page Down.
    PageDown,
    /// Tab: with Shift, backwards.
    Tab,
}

/// The modifier keys. `command` is Command on macOS and Control elsewhere.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "independent keys, each held or not, as the platform reports them")]
pub struct Modifiers {
    /// Shift is held.
    pub shift: bool,
    /// Command (macOS) or Control (elsewhere) is held.
    pub command: bool,
    /// Option (macOS) or Alt (elsewhere) is held.
    pub alt: bool,
    /// Control is held, on every platform: macOS's text keys want it apart
    /// from `command`.
    pub control: bool,
    /// The key is held down and repeating.
    pub repeat: bool,
}

impl Browser {
    /// Returns whether the window needs drawing again.
    pub fn key(&mut self, key: Key<'_>, modifiers: Modifiers, now: u64) -> bool {
        // In full screen a key the browser keeps shows the strip as it
        // acts, and Escape leaves (decision 85); a channel's keys never
        // come here.
        if self.full_screen() {
            if modifiers.command {
                self.full_screen_key(now);
            } else if key == Key::Escape {
                self.leave_full_screen();
                return true;
            }
        }
        if modifiers.command && !self.field_takes(key, modifiers) {
            return self.shortcut(key, modifiers, now);
        }
        // Alt-Home, the Home button's key away from macOS (requirement 19.6).
        if modifiers.alt && key == Key::Home {
            self.outputs.push(Output::Home);
            return true;
        }
        if key == Key::Escape && (self.close_popup() || self.tabs_cancel() || self.filmstrip_escape(now)) {
            return true;
        }
        if let Some(changed) = self.star_key(key, modifiers) {
            return changed;
        }
        if let Some(changed) = self.history_key(key, modifiers) {
            return changed;
        }
        if let Some(changed) = self.known_key(key, modifiers) {
            return changed;
        }
        if let Some(changed) = self.console_key(key, modifiers) {
            return changed;
        }
        if let Some(changed) = self.bookmarks_key(key, modifiers) {
            return changed;
        }
        if let Some(changed) = self.settings_key(key, modifiers) {
            return changed;
        }
        if self.editing {
            return self.edit(key, modifiers);
        }
        if key == Key::Escape && self.picture_escape() {
            return true;
        }
        // While a tab goes to another channel the body is cleared, and no
        // key reaches its links, page controls, lists or pages (REQ-7164
        // item 1).
        if self.strip.navigating {
            return false;
        }
        #[cfg(feature = "links")]
        if let Some(changed) = self.link_key(key, modifiers, now) {
            return changed;
        }
        if let Some(changed) = self.control_key(key) {
            return changed;
        }
        if let Some(changed) = self.list_key(key, now) {
            return changed;
        }
        match key {
            Key::Escape => return self.wall.unzoom(now),
            Key::Left => self.wall.step(-1, now),
            Key::Right => self.wall.step(1, now),
            Key::Up | Key::Down => self.step_page(key == Key::Down, now),
            Key::PageUp | Key::PageDown => self.page_through_list(key == Key::PageDown),
            Key::Text(text) => {
                for digit in text.chars().filter(char::is_ascii_digit) {
                    self.type_digit(digit, now);
                }
            }
            _ => return false,
        }
        true
    }

    /// Whether a key with the command key held is a text field's, not a
    /// shortcut: the moving and deleting keys while a field has the keys
    /// (`crate::editor::Platform`). With Option or Alt they stay the tab
    /// keys, and with Shift a deleting key stays Clear History.
    fn field_takes(&mut self, key: Key<'_>, modifiers: Modifiers) -> bool {
        let moves = matches!(key, Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End);
        let deletes = matches!(key, Key::Backspace | Key::Delete);
        (moves || (deletes && !modifiers.shift)) && !modifiers.alt && self.focused_field().is_some()
    }

    fn shortcut(&mut self, key: Key<'_>, modifiers: Modifiers, now: u64) -> bool {
        // The browser's Escape: leaves a page whose channel has every
        // other key (`interaction.md` section 7.3).
        if key == Key::Escape {
            self.stop_editing();
            return self.wall.unzoom(now);
        }
        // Clear history: Command-Shift-Delete (section 6).
        if matches!(key, Key::Delete | Key::Backspace) && modifiers.shift {
            self.clear_history_choices();
            return true;
        }
        // The tab before or after, shown or not (decision 69): Command-Option
        // and an arrow, Control-Alt elsewhere.
        if modifiers.alt && matches!(key, Key::Left | Key::Right) {
            let count = self.tabs.len();
            if count > 0 {
                let last = count.saturating_sub(1);
                let next =
                    if key == Key::Right { self.active.saturating_add(1).checked_rem(count).unwrap_or(0) } else { self.active.checked_sub(1).unwrap_or(last) };
                self.outputs.push(Output::SelectTab(next));
            }
            return true;
        }
        // The lists at the left, stepped whoever has the keys (REQ-6390):
        // the page before or after, the page list by a list-height, and
        // the sub-page before or after; none while the body is cleared for
        // a tab going to another channel (REQ-7164 item 1).
        match key {
            Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Left | Key::Right if self.strip.navigating => return false,
            Key::Up | Key::Down => self.step_page(key == Key::Down, now),
            Key::PageUp | Key::PageDown => self.page_through_list(key == Key::PageDown),
            Key::Left | Key::Right => self.step_subpages(key == Key::Right, now),
            _ => {
                let Key::Text(text) = key else { return false };
                return self.shortcut_text(text, modifiers, now);
            }
        }
        true
    }

    /// A shortcut of the command key and what was typed as `text`.
    fn shortcut_text(&mut self, text: &str, modifiers: Modifiers, now: u64) -> bool {
        // Command-1 to 8 choose those tabs, Command-9 the last (`tab-strip.md` section 5).
        if let Some(digit) = text.chars().next().and_then(|first| first.to_digit(10)).filter(|digit| (1..=9).contains(digit) && text.len() == 1) {
            let index = if digit == 9 {
                self.tabs.len().checked_sub(1)
            } else {
                digit.checked_sub(1).and_then(|index| usize::try_from(index).ok()).filter(|index| *index < self.tabs.len())
            };
            if let Some(index) = index {
                self.outputs.push(Output::SelectTab(index));
            }
            return true;
        }
        self.shortcut_letter(text, modifiers, now)
    }

    /// A shortcut of the command key and a letter or sign typed as
    /// `text`: the browser's own, each where the platform's browsers have
    /// it. Returns whether it was one.
    fn shortcut_letter(&mut self, text: &str, modifiers: Modifiers, now: u64) -> bool {
        match text.to_ascii_lowercase().as_str() {
            "l" => self.start_editing(),
            // The 4:3 aspect correction (REQ-737), before Select All.
            "a" if modifiers.shift => self.toggle_aspect(),
            "a" => {
                let Some(field) = self.focused_field() else { return false };
                field.select_all();
            }
            // The settings panel (requirement 19.3), Home (requirement
            // 19.6) and the console (requirement 19.8): Command-comma,
            // Command-Shift-H and Command-Option-I on macOS; Control-comma
            // and Control-Shift-I elsewhere, where Home is Alt-Home.
            "," => self.toggle_settings(),
            "h" if modifiers.shift => self.outputs.push(Output::Home),
            // Reload: Command-R on macOS, Control-R elsewhere.
            // The remote control (decision 68): Command-Shift-R.
            "r" if modifiers.shift => self.toggle_remote(now),
            "r" => self.outputs.push(Output::Reload),
            "i" if modifiers.alt || modifiers.shift => self.toggle_console(),
            // View Page Source (REQ-8162): Command-U or Option-Command-U on
            // macOS, Control-U or Control-Shift-U elsewhere.
            "u" => self.view_page_source(),
            // History, bookmarks and private tabs (`history-and-bookmarks.md`
            // section 6): each platform's keys are taken everywhere.
            "y" | "h" => self.toggle_history(),
            "o" if modifiers.shift => self.toggle_bookmarks(),
            // Open File (DEC-1549 item 1): Command-O on macOS, Control-O
            // elsewhere; with Option or Alt, a folder of page files, which
            // the system's dialogs do not offer in one (DEC-1705).
            "o" if modifiers.alt => self.outputs.push(Output::OpenFile(OpenKind::Folder)),
            "o" => self.outputs.push(Output::OpenFile(OpenKind::File)),
            "b" if modifiers.alt => self.toggle_bookmarks(),
            "b" if modifiers.shift => self.toggle_bar(),
            // The overview of every page, shown or hidden (decision 109).
            "e" if modifiers.shift => self.toggle_overview_shown(),
            // The Tools menu's picture converter (`docs/picture-tools.md`):
            // Command-Shift-P on macOS, Control-Shift-P elsewhere.
            "p" if modifiers.shift => self.toggle_picture(),
            "t" if modifiers.shift => self.outputs.push(Output::History(crate::library::HistoryRequest::Reopen(None))),
            "n" if modifiers.shift => self.outputs.push(Output::NewPrivateTab),
            "t" => self.outputs.push(Output::NewTab),
            "n" => self.outputs.push(Output::NewWindow { private: false }),
            "w" if modifiers.shift => self.outputs.push(Output::Window(WindowAction::Close)),
            "w" => self.outputs.push(Output::CloseTab(self.active)),
            "[" if self.strip.back => self.outputs.push(Output::Back),
            "]" if self.strip.forward => self.outputs.push(Output::Forward),
            "d" => self.outputs.push(Output::Bookmark),
            // The wall of pages and its page size bar, or the page alone
            // (decision 126): Command-G on macOS, Control-Shift-G elsewhere
            // (REQ-772), where Control-G alone is not taken. The frame with
            // its own window buttons is the platform other than macOS, as
            // `keys_named` has it.
            "g" if modifiers.shift || !self.frame.window_buttons => self.toggle_wall(now),
            // The browser's own key that stops the open page's program
            // (script-api.md section 4.6; DEC-7282 item 6): Command and
            // the full stop on macOS, Control and the full stop elsewhere.
            #[cfg(feature = "interaction")]
            "." => return self.stop_page_program(),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::fixture::{browser, set_aspect};

    /// DEC-1549 item 1: Command-O, Control-O elsewhere, asks for the file
    /// dialog; with Option or Alt, for a folder (DEC-1705). Shift keeps the
    /// bookmarks manager.
    #[test]
    fn open_file_asks_for_the_dialog() {
        let (mut browser, _) = browser();
        browser.take_outputs();
        browser.key(Key::Text("o"), Modifiers { command: true, ..Modifiers::default() }, 0);
        assert_eq!(browser.take_outputs(), [Output::OpenFile(OpenKind::File)]);
        browser.key(Key::Text("o"), Modifiers { command: true, alt: true, ..Modifiers::default() }, 0);
        assert_eq!(browser.take_outputs(), [Output::OpenFile(OpenKind::Folder)]);
    }

    /// REQ-737 item 2: the menu bar's item is its key, and it turns the
    /// correction the other way each time, which Select All never does.
    #[test]
    fn the_browsers_key_changes_the_aspect_correction() {
        let (mut browser, _) = browser();
        browser.take_outputs();
        let shifted = Modifiers { command: true, shift: true, ..Modifiers::default() };
        assert!(browser.key(Key::Text("A"), shifted, 0));
        assert_eq!(browser.take_outputs(), [Output::Setting(crate::settings::SettingChange::Aspect(true))]);
        set_aspect(&mut browser, true);
        assert!(browser.key(Key::Text("a"), shifted, 0));
        assert_eq!(browser.take_outputs(), [Output::Setting(crate::settings::SettingChange::Aspect(false))]);
        browser.key(Key::Text("a"), Modifiers { command: true, ..Modifiers::default() }, 0);
        assert_eq!(browser.take_outputs(), []);
    }

    /// Shift-Command-W, Control-Shift-W away from macOS, closes the window
    /// (decision 84); Command-W the tab.
    #[test]
    fn shift_w_closes_the_window() {
        let (mut browser, _) = browser();
        browser.take_outputs();
        browser.key(Key::Text("W"), Modifiers { command: true, shift: true, ..Modifiers::default() }, 0);
        assert_eq!(browser.take_outputs(), [Output::Window(WindowAction::Close)]);
        browser.key(Key::Text("w"), Modifiers { command: true, ..Modifiers::default() }, 0);
        assert_eq!(browser.take_outputs(), [Output::CloseTab(browser.active)]);
    }

    /// A browser on the page alone whose channel takes input, as the
    /// trusted core says.
    #[cfg(feature = "interaction")]
    fn typing_browser() -> Browser {
        use crate::browser::typing::TypingView;
        let (mut browser, mut canvas) = browser();
        browser.toggle_wall(0);
        browser.draw(&mut canvas, crate::browser::fixture::WIDTH, crate::browser::fixture::HEIGHT, 0);
        let key = browser.opened().expect("a page is open");
        browser.set_typing(
            TypingView {
                channel: key.channel,
                page: key.page,
                on: true,
                secure: false,
                refused: false,
                cursor: None,
                round_trip_us: None,
                wheel: false,
                asks: false,
                keys: true,
            },
            0,
        );
        assert_eq!(browser.typing_target(), Some(key), "keys go to the channel");
        browser.take_outputs();
        browser
    }

    #[cfg(feature = "interaction")]
    fn sent_to_the_channel(browser: &mut Browser) -> bool {
        browser.take_outputs().iter().any(|output| matches!(output, Output::Terminal { .. }))
    }

    /// REQ-6390 item 1: with the browser's own modifier, Up and Down
    /// choose the page before and after in the page list on a page whose
    /// channel has the plain keys, and nothing goes to the channel.
    #[cfg(feature = "interaction")]
    #[test]
    fn the_browsers_modifier_with_up_and_down_steps_the_pages() {
        let mut browser = typing_browser();
        let command = Modifiers { command: true, shift: true, ..Modifiers::default() };
        let pages = browser.bank_pages();
        assert_eq!(browser.selected, Some(pages[0]));
        assert!(browser.key(Key::Down, command, 0));
        assert_eq!(browser.selected, Some(pages[1]), "the page after");
        assert_eq!(browser.opened().map(|key| key.page), crate::channel::page_number(pages[1]), "and it is the open page");
        assert!(browser.key(Key::Up, command, 0));
        assert!(browser.key(Key::Up, command, 0));
        assert_eq!(browser.selected, Some(pages[0]), "the page before, stopping at the first");
        assert!(!sent_to_the_channel(&mut browser));
    }

    /// REQ-6390 item 2: with the browser's own modifier, Page Down and
    /// Page Up move the page list a list-height, as the plain keys do in
    /// the list.
    #[cfg(feature = "interaction")]
    #[test]
    fn the_browsers_modifier_with_the_page_keys_moves_the_page_list() {
        let mut browser = typing_browser();
        let command = Modifiers { command: true, shift: true, ..Modifiers::default() };
        let pages = browser.bank_pages();
        let rows = crate::browser::page_list::rows_per_key(browser.regions.list.height());
        let landed = rows.min(pages.len() - 1);
        assert!(landed > 1, "the list holds more than a row");
        assert!(browser.key(Key::PageDown, command, 0));
        assert_eq!(browser.selected, Some(pages[landed]));
        assert!(browser.key(Key::PageUp, command, 0));
        assert_eq!(browser.selected, Some(pages[0]));
        assert!(!sent_to_the_channel(&mut browser));
    }
}
