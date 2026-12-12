//! The settings panel of the trusted strip (`settings-home-console-proxy.md`
//! section 1.3, requirement 19.3): opened by the gear button, Command-comma
//! on macOS and Control-comma elsewhere; it shows the settings the trusted
//! core sent and asks for each change as strip input, which the trusted
//! core checks. It decides nothing itself: a refused change is the trusted
//! core's word, shown as it was sent.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::browser::{Browser, Key, Output};
use crate::canvas::PageShape;
use crate::editor::Editor;
use crate::geometry::Rect;
use crate::settings::{ProxyView, SettingChange, SettingsView, UpdateView};

mod draw;
mod input;

const PANEL_WIDTH: f64 = 600.0;
/// Room for its heading, twelve rows, two rows of chips and the trusted
/// core's word, and the two rows of fonts for pictures (renderer parity
/// PAR-35).
const PANEL_HEIGHT: f64 = 648.0 + 11.0 * ROW + GAP + 8.0 * ROW_GAP;
/// Room added, on Windows, for the loopback exemption: a line saying why
/// with its Copy button, and the command on two lines (TODO-1251).
const EXEMPTION_ROOM: f64 = 3.0 * ROW + GAP;
const PADDING: f64 = 20.0;
const HEADING_HEIGHT: f64 = 34.0;
const ROW: f64 = 32.0;
const ROW_GAP: f64 = 12.0;
const LABEL_WIDTH: f64 = 130.0;
const GAP: f64 = 8.0;
const BUTTON_WIDTH: f64 = 80.0;
const WIDE_BUTTON: f64 = 130.0;
const SMALL_BUTTON: f64 = 32.0;
const PORT_WIDTH: f64 = 90.0;
/// The volume field: room for its three digits and the caret within a
/// field's padding.
const VOLUME_FIELD_WIDTH: f64 = 56.0;
const MAX_VOLUME: u8 = 100;
/// The volume's least step, of its buttons and of Up and Down in its
/// field: one, so that any volume from 0 to 100 can be set (TODO-7757
/// step 7), as a spin button's step is (WAI-ARIA Authoring Practices,
/// the spinbutton pattern).
const VOLUME_FINE_STEP: u8 = 1;
/// The volume's larger step, of Page Up and Page Down in its field: a
/// tenth of its range, for the same pattern's larger step.
const VOLUME_PAGE_STEP: u8 = MAX_VOLUME / 10;
/// The volume field's limit: the digits of [`MAX_VOLUME`].
const VOLUME_LIMIT: usize = MAX_VOLUME.ilog10() as usize + 1;
/// What the volume field sends when its text is not a number of 0 to 255:
/// a volume the trusted core refuses with its word, as a port that is not
/// a number goes as 0; the panel decides nothing.
const NOT_A_VOLUME: u8 = u8::MAX;
const _: () = assert!(NOT_A_VOLUME > MAX_VOLUME, "the trusted core refuses it");
/// The fields' limits: the address field's; a proxy's host, which SOCKS5
/// carries in at most 255 bytes; a port's five digits.
const HOME_LIMIT: usize = crate::browser::MAX_ADDRESS;
const HOST_LIMIT: usize = 255;
const PORT_LIMIT: usize = 5;

/// A text field of the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Home,
    /// The volume, typed, or stepped with the arrow and page keys.
    Volume,
    ProxyHost,
    ProxyPort,
}

impl Field {
    /// In the order they are drawn, which Tab follows.
    const ALL: [Self; 4] = [Self::Home, Self::Volume, Self::ProxyHost, Self::ProxyPort];
}

/// A proxy's kind, as the panel's buttons choose it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    None,
    Http,
    Socks5,
}

/// Where the panel's controls were last drawn.
#[derive(Debug, Default)]
struct Controls {
    close: Rect,
    fields: Vec<(Field, Rect)>,
    this_page: Rect,
    sound_on: Rect,
    sound_off: Rect,
    quieter: Rect,
    louder: Rect,
    kinds: Vec<(Kind, Rect)>,
    apply: Rect,
    restore_on: Rect,
    restore_off: Rect,
    wheel_normal: Rect,
    wheel_inverted: Rect,
    regis_contain: Rect,
    regis_teletext: Rect,
    paint_gradual: Rect,
    paint_whole: Rect,
    connections_shared: Rect,
    connections_separate: Rect,
    tab_pictures_on: Rect,
    tab_pictures_off: Rect,
    /// Each picture language's font: choose a file, or the one compiled in
    /// (renderer parity PAR-35); ReGIS, then NAPLPS.
    font_choose: [Rect; 2],
    font_built_in: [Rect; 2],
    know_allow: Rect,
    know_never: Rect,
    manage_known: Rect,
    updates_on: Rect,
    updates_off: Rect,
    install: Rect,
    copy_exemption: Rect,
}

/// The panel's state in the browser.
pub(super) struct SettingsUi {
    view: Option<SettingsView>,
    /// Updates, as the trusted core says them.
    update: Option<UpdateView>,
    open: bool,
    focus: Option<Field>,
    home: Editor,
    volume: Editor,
    host: Editor,
    port: Editor,
    /// The proxy kind chosen, applied with the host and port.
    kind: Kind,
    controls: Controls,
}

impl Default for SettingsUi {
    fn default() -> Self {
        Self {
            view: None,
            update: None,
            open: false,
            focus: None,
            home: Editor::new(HOME_LIMIT),
            volume: Editor::new(VOLUME_LIMIT),
            host: Editor::new(HOST_LIMIT),
            port: Editor::new(PORT_LIMIT),
            kind: Kind::None,
            controls: Controls::default(),
        }
    }
}

impl SettingsUi {
    fn editor(&mut self, field: Field) -> &mut Editor {
        match field {
            Field::Home => &mut self.home,
            Field::Volume => &mut self.volume,
            Field::ProxyHost => &mut self.host,
            Field::ProxyPort => &mut self.port,
        }
    }

    /// The fields show the settings again, but for the one being edited.
    fn refresh(&mut self) {
        let Some(view) = self.view.clone() else { return };
        let focus = self.focus;
        if focus != Some(Field::Home) {
            self.home.set(&view.home);
        }
        if focus != Some(Field::Volume) {
            self.volume.set(&format!("{}", view.volume));
        }
        let (kind, host, port) = match &view.proxy {
            ProxyView::None => (Kind::None, String::new(), String::new()),
            ProxyView::Http { host, port } => (Kind::Http, host.clone(), format!("{port}")),
            ProxyView::Socks5 { host, port } => (Kind::Socks5, host.clone(), format!("{port}")),
        };
        if !matches!(focus, Some(Field::ProxyHost | Field::ProxyPort)) {
            self.kind = kind;
            self.host.set(&host);
            self.port.set(&port);
        }
    }

    /// The volume the settings hold, or the most until the trusted core
    /// has said.
    fn volume_setting(&self) -> u8 {
        self.view.as_ref().map_or(MAX_VOLUME, |view| view.volume)
    }

    /// The volume typed in its field.
    fn typed_volume(&self) -> u8 {
        self.volume.text().trim().parse().unwrap_or(NOT_A_VOLUME)
    }

    /// The volume `key` steps the volume field to, from the volume typed,
    /// or from the setting while the text is not a volume: Up and Down by
    /// [`VOLUME_FINE_STEP`], Page Up and Page Down by [`VOLUME_PAGE_STEP`],
    /// held to 0 to 100 (the spinbutton pattern's keys). `None` for any
    /// other key, which edits the text.
    fn volume_stepped(&self, key: Key<'_>) -> Option<u8> {
        let typed = self.typed_volume();
        let from = if typed <= MAX_VOLUME { typed } else { self.volume_setting() };
        let stepped = match key {
            Key::Up => from.saturating_add(VOLUME_FINE_STEP),
            Key::Down => from.saturating_sub(VOLUME_FINE_STEP),
            Key::PageUp => from.saturating_add(VOLUME_PAGE_STEP),
            Key::PageDown => from.saturating_sub(VOLUME_PAGE_STEP),
            _ => return None,
        };
        Some(stepped.min(MAX_VOLUME))
    }

    /// The proxy the kind, host and port fields name.
    fn proxy(&self) -> ProxyView {
        let host = String::from(self.host.text().trim());
        // A port that is not a number goes as 0, which the trusted core refuses.
        let port = self.port.text().trim().parse().unwrap_or(0);
        match self.kind {
            Kind::None => ProxyView::None,
            Kind::Http => ProxyView::Http { host, port },
            Kind::Socks5 => ProxyView::Socks5 { host, port },
        }
    }
}

impl Browser {
    /// The settings as the trusted core sent them.
    pub fn set_settings(&mut self, view: SettingsView) {
        self.wall.set_shape(PageShape::of_setting(view.aspect));
        self.settings.view = Some(view);
        self.settings.refresh();
        self.lay_out_pictures();
    }

    /// Whether pages are drawn with the 4:3 aspect correction (REQ-737).
    #[must_use]
    pub fn aspect_corrected(&self) -> bool {
        self.wall.shape() == PageShape::Corrected
    }

    /// Whether a ReGIS picture is contained in the page area, the default
    /// until the trusted core says, or to the teletext page (REQ-6363).
    #[must_use]
    pub fn regis_contained(&self) -> bool {
        self.settings.view.as_ref().is_none_or(|view| view.regis_contain)
    }

    /// A mouse wheel's notches as the browser takes them: the other way
    /// while the viewer's setting inverts the wheel (REQ-6351). A
    /// trackpad's pixels do not pass through here: their direction is the
    /// operating system's setting.
    #[must_use]
    pub fn wheel_notches(&self, lines: f64) -> f64 {
        if self.settings.view.as_ref().is_some_and(|view| view.wheel_inverted) { -lines } else { lines }
    }

    /// The View menu's aspect correction: the trusted core keeps it, as it
    /// keeps the bookmarks bar, and its answer is what changes the pages.
    pub(super) fn toggle_aspect(&mut self) {
        self.outputs.push(Output::Setting(SettingChange::Aspect(!self.aspect_corrected())));
    }

    /// Updates as the trusted core sent them (`installation-and-updates.md`
    /// section 3.4).
    pub fn set_update(&mut self, view: UpdateView) {
        self.settings.update = Some(view);
    }

    /// The version the trusted core reports running, once it has: the
    /// tab strip's label shows it (decision 123).
    pub(in crate::browser) fn running_version(&self) -> Option<&str> {
        self.settings.update.as_ref().map(|update| update.version.as_str()).filter(|version| !version.is_empty())
    }

    /// Whether the settings panel is open.
    #[must_use]
    pub fn settings_open(&self) -> bool {
        self.settings.open
    }

    /// Whether a field of the panel takes the keys.
    pub(in crate::browser) fn settings_editing(&self) -> bool {
        self.settings.open && self.settings.focus.is_some()
    }

    /// The gear button or its shortcut: the panel opens, or closes.
    pub(in crate::browser) fn toggle_settings(&mut self) {
        self.settings.open = !self.settings.open;
        if self.settings.open {
            self.stop_editing();
            self.settings.refresh();
        } else {
            self.unfocus_settings();
            self.set_known_open(false);
        }
    }

    /// "Channels that know you…": the settings panel shows the list
    /// (VS-112), opening first if it is closed.
    pub(in crate::browser) fn manage_known(&mut self) {
        if !self.settings.open {
            self.toggle_settings();
        }
        self.unfocus_settings();
        self.set_known_open(true);
    }

    fn focus_settings(&mut self, field: Field) {
        if self.settings.focus.is_none() {
            self.outputs.push(Output::TextInput(true));
        }
        self.settings.focus = Some(field);
        let editor = self.settings.editor(field);
        if field == Field::Volume {
            // A volume is typed whole: what is typed replaces it.
            editor.select_all();
        } else {
            let end = editor.text().len();
            editor.place(end, false);
        }
    }

    fn unfocus_settings(&mut self) {
        if self.settings.focus.take().is_some() {
            self.outputs.push(Output::TextInput(false));
            self.settings.refresh();
        }
    }

    fn change(&mut self, change: SettingChange) {
        self.outputs.push(Output::Setting(change));
    }

    /// Enter in `field`: its change goes to the trusted core.
    fn submit(&mut self, field: Field) {
        let change = match field {
            Field::Home => SettingChange::Home(String::from(self.settings.home.text().trim())),
            Field::Volume => SettingChange::Volume(self.settings.typed_volume()),
            Field::ProxyHost | Field::ProxyPort => SettingChange::Proxy(self.settings.proxy()),
        };
        self.unfocus_settings();
        self.change(change);
    }

    /// The panel's field with the keys.
    pub(in crate::browser) fn settings_field(&mut self) -> Option<&mut Editor> {
        let field = self.settings.focus.filter(|_| self.settings.open)?;
        Some(self.settings.editor(field))
    }

    /// The area the panel is centred in: below the strip.
    /// The panel's height: more where the trusted core gave the loopback
    /// exemption to show.
    fn settings_height(&self) -> f64 {
        if self.settings.view.as_ref().is_some_and(|view| view.loopback_exemption.is_some()) { PANEL_HEIGHT + EXEMPTION_ROOM } else { PANEL_HEIGHT }
    }

    fn settings_area(&self) -> Rect {
        self.body
    }
}

#[cfg(test)]
mod tests;
