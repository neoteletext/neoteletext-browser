//! The settings panel drawn: a row of controls for each setting, and the
//! trusted core's word; and its tips.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{
    BUTTON_WIDTH, Controls, Field, GAP, HEADING_HEIGHT, Kind, LABEL_WIDTH, PADDING, PANEL_WIDTH, PORT_WIDTH, ROW, ROW_GAP, SMALL_BUTTON, VOLUME_FIELD_WIDTH,
    WIDE_BUTTON,
};
use crate::browser::Browser;
use crate::browser::widgets::{button, field, panel, panel_rect};
use crate::canvas::Canvas;
use crate::geometry::Rect;
use crate::settings::SettingsView;
use crate::text::left_centred;
use crate::theme::{HEADING, INSECURE, MUTED, ROW_STATUS, ROW_TITLE, WHITE};

impl Browser {
    /// The panel's symbol buttons.
    pub(in crate::browser) fn settings_tips(&self, tips: &mut Vec<(Rect, String)>) {
        let controls = &self.settings.controls;
        tips.push((controls.close, format!("Close settings ({})", self.keys_named("Cmd+,", "Ctrl+,"))));
        tips.push((controls.quieter, "Quieter".into()));
        tips.push((controls.louder, "Louder".into()));
        if let Some(&(_, volume)) = controls.fields.iter().find(|(field, _)| *field == Field::Volume) {
            tips.push((volume, "Volume, 0 to 100: type it, or step it with the arrow keys".into()));
        }
    }

    /// The panel, over the window below the strip, while it is open.
    pub(in crate::browser) fn draw_settings_panel<C: Canvas + ?Sized>(&mut self, canvas: &mut C) {
        let mut controls = Controls::default();
        if !self.settings.open {
            self.settings.controls = controls;
            return;
        }
        let panel_area = panel_rect(self.settings_area(), PANEL_WIDTH, self.settings_height());
        panel(canvas, panel_area);
        let panel = panel_area;
        let left = panel.x0 + PADDING;
        let right = panel.x1 - PADDING;
        let heading = Rect::new(left, panel.y0 + PADDING, right, panel.y0 + PADDING + HEADING_HEIGHT);
        controls.close = Rect::new(right - SMALL_BUTTON, heading.y0, right, heading.y0 + SMALL_BUTTON);
        button(canvas, controls.close, "\u{00D7}", false);
        if !self.known_open() {
            left_centred(canvas, heading, 0.0, "Settings", HEADING, WHITE);
        }
        // The list "Channels that know you" takes the panel while it is
        // shown; the close button goes back to the settings (VS-112).
        if self.known_open() {
            left_centred(canvas, heading, 0.0, "Channels that know you", HEADING, WHITE);
            self.settings.controls = controls;
            self.draw_known(canvas, Rect::new(left, heading.y1 + ROW_GAP, right, panel.y1 - PADDING));
            return;
        }
        let view = self.settings.view.clone();
        let mut y = heading.y1 + ROW_GAP;
        let field_left = left + LABEL_WIDTH;
        let row = |y: f64| Rect::new(left, y, right, y + ROW);

        y = self.draw_settings_home(canvas, &mut controls, row(y), field_left);
        y = self.draw_settings_sound(canvas, view.as_ref(), &mut controls, row(y), field_left);
        y = self.draw_settings_proxy(canvas, &mut controls, row(y), field_left);
        y = draw_settings_connections(canvas, view.as_ref(), &mut controls, row(y), field_left);
        y = draw_settings_restore(canvas, view.as_ref(), &mut controls, row(y), field_left);
        y = draw_settings_wheel(canvas, view.as_ref(), &mut controls, row(y), field_left);
        y = draw_settings_regis(canvas, view.as_ref(), &mut controls, row(y), field_left);
        y = draw_settings_painting(canvas, view.as_ref(), &mut controls, row(y), field_left);
        y = draw_settings_tab_pictures(canvas, view.as_ref(), &mut controls, row(y), field_left);
        y = draw_settings_font(canvas, view.as_ref(), &mut controls, row(y), field_left, false);
        y = draw_settings_font(canvas, view.as_ref(), &mut controls, row(y), field_left, true);
        y = draw_settings_known(canvas, view.as_ref(), &mut controls, row(y), field_left);
        y = self.draw_settings_updates(canvas, &mut controls, row(y), field_left);
        y = draw_settings_local(canvas, row(y), field_left);
        // Below the local network it concerns, across the panel's whole
        // width, which the container's SID needs.
        if let Some(command) = view.as_ref().and_then(|view| view.loopback_exemption.as_deref()) {
            controls.copy_exemption = draw_exemption(canvas, command, Rect::new(left, y + GAP, right, y + GAP + 3.0 * ROW));
        }
        draw_refusal_line(canvas, view.as_ref(), Rect::new(left, panel.y1 - PADDING - ROW, right, panel.y1 - PADDING));
        self.settings.controls = controls;
    }

    /// Home: the address, and "Use this page", in `line`. Returns where
    /// the next row starts.
    fn draw_settings_home<C: Canvas + ?Sized>(&mut self, canvas: &mut C, controls: &mut Controls, line: Rect, field_left: f64) -> f64 {
        let (right, y) = (line.x1, line.y0);
        left_centred(canvas, line, 0.0, "Home", ROW_TITLE, WHITE);
        controls.this_page = Rect::new(right - WIDE_BUTTON, y, right, y + ROW);
        button(canvas, controls.this_page, "Use this page", false);
        let home = Rect::new(field_left, y, controls.this_page.x0 - GAP, y + ROW);
        self.draw_settings_field(canvas, Field::Home, home);
        controls.fields.push((Field::Home, home));
        y + ROW + ROW_GAP
    }

    /// Proxy: its kind, then its host and port, from `line` down. Returns
    /// where the next row starts.
    fn draw_settings_proxy<C: Canvas + ?Sized>(&mut self, canvas: &mut C, controls: &mut Controls, line: Rect, field_left: f64) -> f64 {
        let (right, mut y) = (line.x1, line.y0);
        left_centred(canvas, line, 0.0, "Proxy", ROW_TITLE, WHITE);
        let mut x = field_left;
        for (kind, word) in [(Kind::None, "None"), (Kind::Http, "HTTP"), (Kind::Socks5, "SOCKS5")] {
            let rect = Rect::new(x, y, x + BUTTON_WIDTH, y + ROW);
            button(canvas, rect, word, self.settings.kind == kind);
            controls.kinds.push((kind, rect));
            x = rect.x1 + GAP;
        }
        // Beside the kinds, the address the proxy's name resolved to,
        // which alone is reached as the proxy (DEC-637 version 4 item 3).
        if let Some(address) = self.settings.view.as_ref().and_then(|view| view.proxy_address.as_deref()) {
            left_centred(canvas, Rect::new(x, y, right, y + ROW), 0.0, &format!("at {address}"), ROW_STATUS, MUTED);
        }
        y += ROW + GAP;
        if self.settings.kind == Kind::None {
            left_centred(canvas, Rect::new(field_left, y, right, y + ROW), 0.0, "Channels connect directly", ROW_STATUS, MUTED);
        } else {
            controls.apply = Rect::new(right - BUTTON_WIDTH, y, right, y + ROW);
            button(canvas, controls.apply, "Apply", false);
            let port = Rect::new(controls.apply.x0 - GAP - PORT_WIDTH, y, controls.apply.x0 - GAP, y + ROW);
            let host = Rect::new(field_left, y, port.x0 - GAP, y + ROW);
            self.draw_settings_field(canvas, Field::ProxyHost, host);
            self.draw_settings_field(canvas, Field::ProxyPort, port);
            controls.fields.push((Field::ProxyHost, host));
            controls.fields.push((Field::ProxyPort, port));
        }
        y + ROW + ROW_GAP
    }

    /// Updates: checking on or off, the version, the trusted core's word
    /// on updates and, when there is one to install, Install
    /// (`installation-and-updates.md` section 3.4), from `line` down, once
    /// the trusted core has said. Returns where the next row starts.
    fn draw_settings_updates<C: Canvas + ?Sized>(&self, canvas: &mut C, controls: &mut Controls, line: Rect, field_left: f64) -> f64 {
        let (right, mut y) = (line.x1, line.y0);
        if let Some(update) = self.settings.update.clone() {
            left_centred(canvas, line, 0.0, "Updates", ROW_TITLE, WHITE);
            controls.updates_on = Rect::new(field_left, y, field_left + BUTTON_WIDTH * 1.2, y + ROW);
            controls.updates_off = Rect::new(controls.updates_on.x1 + GAP, y, controls.updates_on.x1 + GAP + BUTTON_WIDTH * 1.2, y + ROW);
            button(canvas, controls.updates_on, "Check", update.checking);
            button(canvas, controls.updates_off, "Don\u{2019}t", !update.checking);
            if let Some(offer) = &update.offer {
                controls.install = Rect::new(right - WIDE_BUTTON, y, right, y + ROW);
                button(canvas, controls.install, &format!("Install {offer}"), false);
            }
            y += ROW + GAP;
            let line = Rect::new(field_left, y, right, y + ROW);
            let said = if update.version.is_empty() { update.status.clone() } else { format!("Version {} \u{00B7} {}", update.version, update.status) };
            canvas.push_clip(line);
            left_centred(canvas, line, 0.0, &said, ROW_STATUS, MUTED);
            canvas.pop_clip();
            y += ROW + GAP;
            // Where there is no About panel of the system's, this is it.
            let line = Rect::new(field_left, y, right, y + ROW);
            canvas.push_clip(line);
            left_centred(canvas, line, 0.0, crate::COPYRIGHT, ROW_STATUS, MUTED);
            canvas.pop_clip();
            y += ROW + ROW_GAP;
        }
        y
    }

    /// Sound: on or off, and the volume, a field between its buttons, in
    /// `line`: any volume from 0 to 100 is typed there, or stepped with
    /// the buttons or the arrow and page keys (TODO-7757 step 7). Returns
    /// where the next row starts.
    fn draw_settings_sound<C: Canvas + ?Sized>(
        &mut self,
        canvas: &mut C,
        view: Option<&SettingsView>,
        controls: &mut Controls,
        line: Rect,
        field_left: f64,
    ) -> f64 {
        let (right, y) = (line.x1, line.y0);
        let sound = view.is_none_or(|view| view.sound);
        left_centred(canvas, line, 0.0, "Sound", ROW_TITLE, WHITE);
        controls.sound_on = Rect::new(field_left, y, field_left + BUTTON_WIDTH, y + ROW);
        controls.sound_off = Rect::new(controls.sound_on.x1 + GAP, y, controls.sound_on.x1 + GAP + BUTTON_WIDTH, y + ROW);
        button(canvas, controls.sound_on, "On", sound);
        button(canvas, controls.sound_off, "Off", !sound);
        controls.louder = Rect::new(right - SMALL_BUTTON, y, right, y + ROW);
        let volume = Rect::new(controls.louder.x0 - GAP - VOLUME_FIELD_WIDTH, y, controls.louder.x0 - GAP, y + ROW);
        controls.quieter = Rect::new(volume.x0 - GAP - SMALL_BUTTON, y, volume.x0 - GAP, y + ROW);
        button(canvas, controls.quieter, "\u{2212}", false);
        button(canvas, controls.louder, "+", false);
        self.draw_settings_field(canvas, Field::Volume, volume);
        controls.fields.push((Field::Volume, volume));
        left_centred(canvas, Rect::new(controls.sound_off.x1 + GAP * 3.0, y, controls.quieter.x0, y + ROW), 0.0, "Volume", ROW_STATUS, MUTED);
        y + ROW + ROW_GAP
    }

    fn draw_settings_field<C: Canvas + ?Sized>(&mut self, canvas: &mut C, which: Field, rect: Rect) {
        let focused = self.settings.focus == Some(which);
        field(canvas, rect, self.settings.editor(which), focused);
    }
}

/// The local network: no setting reaches it, only the flag the browser is
/// started with (the browser's DEC-7466 item 2), which the line says, in
/// `line`. Returns where what follows starts.
fn draw_settings_local<C: Canvas + ?Sized>(canvas: &mut C, line: Rect, field_left: f64) -> f64 {
    left_centred(canvas, line, 0.0, "Local network", ROW_TITLE, WHITE);
    let said = Rect::new(field_left, line.y0, line.x1, line.y1);
    canvas.push_clip(said);
    left_centred(canvas, said, 0.0, crate::browser::local_access::LOCAL_NETWORK_SETTING, ROW_STATUS, MUTED);
    canvas.pop_clip();
    line.y1 + ROW_GAP
}

/// At start, the last session restored or the home address (requirement
/// 20.24), in `line`. Returns where the next row starts.
fn draw_settings_restore<C: Canvas + ?Sized>(canvas: &mut C, view: Option<&SettingsView>, controls: &mut Controls, line: Rect, field_left: f64) -> f64 {
    let y = line.y0;
    let restore = view.is_none_or(|view| view.restore_session);
    left_centred(canvas, line, 0.0, "Tabs at start", ROW_TITLE, WHITE);
    controls.restore_on = Rect::new(field_left, y, field_left + BUTTON_WIDTH * 1.5, y + ROW);
    controls.restore_off = Rect::new(controls.restore_on.x1 + GAP, y, controls.restore_on.x1 + GAP + BUTTON_WIDTH * 1.5, y + ROW);
    button(canvas, controls.restore_on, "Restore", restore);
    button(canvas, controls.restore_off, "Home", !restore);
    y + ROW + ROW_GAP
}

/// A mouse wheel's direction, as it comes or inverted (REQ-6351), in
/// `line`. Returns where the next row starts.
fn draw_settings_wheel<C: Canvas + ?Sized>(canvas: &mut C, view: Option<&SettingsView>, controls: &mut Controls, line: Rect, field_left: f64) -> f64 {
    let y = line.y0;
    let inverted = view.is_some_and(|view| view.wheel_inverted);
    left_centred(canvas, line, 0.0, "Mouse wheel", ROW_TITLE, WHITE);
    controls.wheel_normal = Rect::new(field_left, y, field_left + BUTTON_WIDTH * 1.5, y + ROW);
    controls.wheel_inverted = Rect::new(controls.wheel_normal.x1 + GAP, y, controls.wheel_normal.x1 + GAP + BUTTON_WIDTH * 1.5, y + ROW);
    button(canvas, controls.wheel_normal, "Normal", !inverted);
    button(canvas, controls.wheel_inverted, "Inverted", inverted);
    y + ROW + ROW_GAP
}

/// How a ReGIS picture is fitted: contained in the page area or to the
/// teletext page (REQ-6363), in `line`. Returns where the next row starts.
fn draw_settings_regis<C: Canvas + ?Sized>(canvas: &mut C, view: Option<&SettingsView>, controls: &mut Controls, line: Rect, field_left: f64) -> f64 {
    let y = line.y0;
    let contain = view.is_none_or(|view| view.regis_contain);
    left_centred(canvas, line, 0.0, "ReGIS pictures", ROW_TITLE, WHITE);
    controls.regis_contain = Rect::new(field_left, y, field_left + BUTTON_WIDTH * 1.5, y + ROW);
    controls.regis_teletext = Rect::new(controls.regis_contain.x1 + GAP, y, controls.regis_contain.x1 + GAP + BUTTON_WIDTH * 2.6, y + ROW);
    button(canvas, controls.regis_contain, "Contain", contain);
    button(canvas, controls.regis_teletext, "Contain to teletext", !contain);
    y + ROW + ROW_GAP
}

/// The font of a picture language, the file the viewer chose or the one
/// compiled in, with a button to choose a file and one to go back
/// (renderer parity PAR-35), in `line`; NAPLPS's when `naplps`. Returns
/// where the next row starts.
fn draw_settings_font<C: Canvas + ?Sized>(
    canvas: &mut C,
    view: Option<&SettingsView>,
    controls: &mut Controls,
    line: Rect,
    field_left: f64,
    naplps: bool,
) -> f64 {
    let y = line.y0;
    let index = usize::from(naplps);
    let chosen = view.map(|view| if naplps { view.naplps_font.as_str() } else { view.regis_font.as_str() }).unwrap_or_default();
    left_centred(canvas, line, 0.0, if naplps { "NAPLPS font" } else { "ReGIS font" }, ROW_TITLE, WHITE);
    let choose = Rect::new(field_left, y, field_left + BUTTON_WIDTH * 1.5, y + ROW);
    let built_in = Rect::new(choose.x1 + GAP, y, choose.x1 + GAP + BUTTON_WIDTH * 1.5, y + ROW);
    button(canvas, choose, "Choose\u{2026}", !chosen.is_empty());
    button(canvas, built_in, "Built in", chosen.is_empty());
    let name = Rect::new(built_in.x1 + GAP, y, line.x1, y + ROW);
    canvas.push_clip(name);
    left_centred(canvas, name, 0.0, chosen, ROW_STATUS, MUTED);
    canvas.pop_clip();
    if let (Some(choose_slot), Some(built_in_slot)) = (controls.font_choose.get_mut(index), controls.font_built_in.get_mut(index)) {
        *choose_slot = choose;
        *built_in_slot = built_in;
    }
    y + ROW + ROW_GAP
}

/// Whether drawings with a paint rate appear gradually, or everything at
/// once (animation.md ANIM-15), in `line`. Returns where the next row
/// starts.
fn draw_settings_painting<C: Canvas + ?Sized>(canvas: &mut C, view: Option<&SettingsView>, controls: &mut Controls, line: Rect, field_left: f64) -> f64 {
    let y = line.y0;
    let gradual = view.is_none_or(|view| view.paint_gradually);
    left_centred(canvas, line, 0.0, "Paint drawings", ROW_TITLE, WHITE);
    controls.paint_gradual = Rect::new(field_left, y, field_left + BUTTON_WIDTH * 1.5, y + ROW);
    controls.paint_whole = Rect::new(controls.paint_gradual.x1 + GAP, y, controls.paint_gradual.x1 + GAP + BUTTON_WIDTH * 1.5, y + ROW);
    button(canvas, controls.paint_gradual, "Gradually", gradual);
    button(canvas, controls.paint_whole, "At once", !gradual);
    y + ROW + ROW_GAP
}

/// Whether a channel's tabs share one connection to its server, or each
/// has its own (REQ-6982), in `line`. Returns where the next row starts.
fn draw_settings_connections<C: Canvas + ?Sized>(canvas: &mut C, view: Option<&SettingsView>, controls: &mut Controls, line: Rect, field_left: f64) -> f64 {
    let y = line.y0;
    let shared = view.is_none_or(|view| view.share_connections);
    left_centred(canvas, line, 0.0, "A channel's tabs", ROW_TITLE, WHITE);
    controls.connections_shared = Rect::new(field_left, y, field_left + BUTTON_WIDTH * 2.0, y + ROW);
    controls.connections_separate = Rect::new(controls.connections_shared.x1 + GAP, y, controls.connections_shared.x1 + GAP + BUTTON_WIDTH * 2.0, y + ROW);
    button(canvas, controls.connections_shared, "Share a connection", shared);
    button(canvas, controls.connections_separate, "One each", !shared);
    y + ROW + ROW_GAP
}

/// What "Tab pictures" does, as the panel explains it (REQ-6886 item 9),
/// a sentence a line.
const TAB_PICTURES_EXPLAINED: [&str; 2] = [
    "Show pictures of tabs you have not looked at since NeoTeletext started.",
    "The pictures are fetched without saying who you are, only for tabs in view, and kept on this computer.",
];

/// Whether tabs not looked at this run show snapshots, On or Off, with
/// what that means (REQ-6886 item 9), in `line`. Returns where the next
/// row starts.
fn draw_settings_tab_pictures<C: Canvas + ?Sized>(canvas: &mut C, view: Option<&SettingsView>, controls: &mut Controls, line: Rect, field_left: f64) -> f64 {
    let y = line.y0;
    let on = view.is_none_or(|view| view.tab_pictures);
    left_centred(canvas, line, 0.0, "Tab pictures", ROW_TITLE, WHITE);
    controls.tab_pictures_on = Rect::new(field_left, y, field_left + BUTTON_WIDTH * 1.5, y + ROW);
    controls.tab_pictures_off = Rect::new(controls.tab_pictures_on.x1 + GAP, y, controls.tab_pictures_on.x1 + GAP + BUTTON_WIDTH * 1.5, y + ROW);
    button(canvas, controls.tab_pictures_on, "On", on);
    button(canvas, controls.tab_pictures_off, "Off", !on);
    let mut below = y + ROW;
    for sentence in TAB_PICTURES_EXPLAINED {
        let text = Rect::new(line.x0, below, line.x1, below + ROW);
        canvas.push_clip(text);
        left_centred(canvas, text, 0.0, sentence, ROW_STATUS, MUTED);
        canvas.pop_clip();
        below += ROW;
    }
    below + ROW_GAP
}

/// Whether channels may ask to know the viewer, Allow or Never, and the
/// list of the channels that do (VS-112, open question Q16), in `line`.
/// Returns where the next row starts.
fn draw_settings_known<C: Canvas + ?Sized>(canvas: &mut C, view: Option<&SettingsView>, controls: &mut Controls, line: Rect, field_left: f64) -> f64 {
    let (right, y) = (line.x1, line.y0);
    let allowed = view.is_none_or(|view| view.channels_may_know);
    left_centred(canvas, line, 0.0, "Channels may know you", ROW_TITLE, WHITE);
    controls.know_allow = Rect::new(field_left + GAP * 4.0, y, field_left + GAP * 4.0 + BUTTON_WIDTH, y + ROW);
    controls.know_never = Rect::new(controls.know_allow.x1 + GAP, y, controls.know_allow.x1 + GAP + BUTTON_WIDTH, y + ROW);
    button(canvas, controls.know_allow, "Allow", allowed);
    button(canvas, controls.know_never, "Never", !allowed);
    controls.manage_known = Rect::new(right - WIDE_BUTTON, y, right, y + ROW);
    button(canvas, controls.manage_known, "Which\u{2026}", false);
    y + ROW + ROW_GAP
}

/// The trusted core's word on the last change, in `line`.
/// The administrator's loopback exemption, on Windows (decision 78,
/// TODO-1251): why a channel on this computer needs it, a Copy button, and
/// the command, broken before its container's SID, in `area`, three rows
/// high. Returns the Copy button.
fn draw_exemption<C: Canvas + ?Sized>(canvas: &mut C, command: &str, area: Rect) -> Rect {
    let row = |index: f64| Rect::new(area.x0, area.y0 + index * ROW, area.x1, area.y0 + (index + 1.0) * ROW);
    let copy = Rect::new(area.x1 - BUTTON_WIDTH, area.y0, area.x1, area.y0 + ROW);
    button(canvas, copy, "Copy", false);
    let first = row(0.0);
    canvas.push_clip(Rect::new(first.x0, first.y0, copy.x0 - GAP, first.y1));
    left_centred(canvas, first, 0.0, EXEMPTION_NOTE, ROW_STATUS, MUTED);
    canvas.pop_clip();
    let (before, sid) = command.find(" -p=").map_or((command, ""), |at| command.split_at(at));
    for (index, line) in [(1.0, before), (2.0, sid.trim_start())] {
        let line_rect = row(index);
        canvas.push_clip(line_rect);
        left_centred(canvas, line_rect, 0.0, line, ROW_STATUS, WHITE);
        canvas.pop_clip();
    }
    copy
}

/// What the panel says of the loopback exemption, before the command.
const EXEMPTION_NOTE: &str = "This computer's channels need an administrator to run once:";

fn draw_refusal_line<C: Canvas + ?Sized>(canvas: &mut C, view: Option<&SettingsView>, line: Rect) {
    if let Some(refusal) = view.and_then(|view| view.refusal.as_deref()) {
        canvas.push_clip(line);
        left_centred(canvas, line, 0.0, refusal, ROW_STATUS, INSECURE);
        canvas.pop_clip();
    }
}
