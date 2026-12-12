//! The settings panel's input: the keys of its fields, and presses on
//! its controls, each a change asked of the trusted core.

use alloc::format;

use super::{Field, Kind, MAX_VOLUME, PANEL_WIDTH, VOLUME_FINE_STEP};
use crate::browser::widgets::panel_rect;
use crate::browser::{Browser, Key, Modifiers, OpenKind, Output};
use crate::canvas::PictureLanguage;
use crate::geometry::{Point, Rect};
use crate::settings::{ProxyView, SettingChange};

impl Browser {
    /// A key while the panel is open; `None` when it is not the panel's.
    pub(in crate::browser) fn settings_key(&mut self, key: Key<'_>, modifiers: Modifiers) -> Option<bool> {
        if !self.settings.open {
            return None;
        }
        let Some(field) = self.settings.focus else {
            if key == Key::Escape {
                self.toggle_settings();
                return Some(true);
            }
            return None;
        };
        if field == Field::Volume
            && let Some(volume) = self.settings.volume_stepped(key)
        {
            // Each step is asked for at once, as a button's press is, and
            // the field shows it while it keeps the keys.
            self.settings.volume.set(&format!("{volume}"));
            self.change(SettingChange::Volume(volume));
            return Some(true);
        }
        let editor = self.settings.editor(field);
        match key {
            Key::Text(_) | Key::Backspace | Key::Delete | Key::Left | Key::Right | Key::Home | Key::End | Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                editor.key(key, modifiers);
            }
            Key::Escape => self.unfocus_settings(),
            Key::Enter => self.submit(field),
            Key::Tab => {
                let at = Field::ALL.iter().position(|&each| each == field).unwrap_or(0);
                let count = Field::ALL.len();
                let next =
                    if modifiers.shift { at.checked_sub(1).unwrap_or(count.saturating_sub(1)) } else { at.saturating_add(1).checked_rem(count).unwrap_or(0) };
                if let Some(&next) = Field::ALL.get(next) {
                    self.focus_settings(next);
                }
            }
        }
        Some(true)
    }

    /// A press on the panel; returns whether it was the panel's.
    /// Whether `point` is on the open settings panel.
    pub(in crate::browser) fn over_settings(&self, point: Point) -> bool {
        self.settings.open && panel_rect(self.settings_area(), PANEL_WIDTH, self.settings_height()).contains(point)
    }

    pub(in crate::browser) fn settings_press(&mut self, point: Point) -> bool {
        if !self.settings.open {
            return false;
        }
        let controls = &self.settings.controls;
        if controls.close.contains(point) {
            // The list's close button goes back to the settings.
            if self.known_open() {
                self.set_known_open(false);
            } else {
                self.toggle_settings();
            }
            return true;
        }
        if self.known_open() {
            self.known_press(point);
            return true;
        }
        if let Some(&(field, _)) = controls.fields.iter().find(|(_, rect)| rect.contains(point)) {
            self.focus_settings(field);
            return true;
        }
        let view = self.settings.view.clone();
        let volume = view.as_ref().map_or(MAX_VOLUME, |view| view.volume);
        let controls = &self.settings.controls;
        // A font for pictures is chosen through the file dialog, as a
        // picture to convert is (renderer parity PAR-35).
        for (naplps, rect) in [false, true].into_iter().zip(controls.font_choose) {
            if rect.contains(point) {
                self.outputs.push(Output::OpenFile(if naplps { OpenKind::NaplpsFont } else { OpenKind::RegisFont }));
                return true;
            }
        }
        let built_in = [PictureLanguage::Regis, PictureLanguage::Naplps].into_iter().zip(controls.font_built_in).find(|(_, rect)| rect.contains(point));
        let change = if let Some((language, _)) = built_in {
            Some(SettingChange::BuiltInFont(language))
        } else if controls.this_page.contains(point) {
            Some(SettingChange::HomeIsThisPage)
        } else if controls.restore_on.contains(point) {
            Some(SettingChange::RestoreSession(true))
        } else if controls.restore_off.contains(point) {
            Some(SettingChange::RestoreSession(false))
        } else if controls.wheel_normal.contains(point) {
            Some(SettingChange::WheelInverted(false))
        } else if controls.wheel_inverted.contains(point) {
            Some(SettingChange::WheelInverted(true))
        } else if controls.regis_contain.contains(point) {
            Some(SettingChange::RegisContain(true))
        } else if controls.regis_teletext.contains(point) {
            Some(SettingChange::RegisContain(false))
        } else if let Some(gradual) = one_of_two(controls.paint_gradual, controls.paint_whole, point) {
            Some(SettingChange::PaintGradually(gradual))
        } else if let Some(shared) = one_of_two(controls.connections_shared, controls.connections_separate, point) {
            Some(SettingChange::ShareConnections(shared))
        } else if controls.tab_pictures_on.contains(point) {
            Some(SettingChange::TabPictures(true))
        } else if controls.tab_pictures_off.contains(point) {
            Some(SettingChange::TabPictures(false))
        } else if controls.know_allow.contains(point) {
            Some(SettingChange::ChannelsMayKnow(true))
        } else if controls.know_never.contains(point) {
            Some(SettingChange::ChannelsMayKnow(false))
        } else if controls.manage_known.contains(point) {
            self.manage_known();
            return true;
        } else if controls.copy_exemption.contains(point) {
            if let Some(command) = view.as_ref().and_then(|view| view.loopback_exemption.clone()) {
                self.outputs.push(Output::Copy(command));
            }
            return true;
        } else if controls.install.contains(point) {
            self.outputs.push(Output::InstallUpdate);
            return true;
        } else if controls.updates_on.contains(point) {
            Some(SettingChange::CheckUpdates(true))
        } else if controls.updates_off.contains(point) {
            Some(SettingChange::CheckUpdates(false))
        } else if controls.sound_on.contains(point) {
            Some(SettingChange::Sound(true))
        } else if controls.sound_off.contains(point) {
            Some(SettingChange::Sound(false))
        } else if controls.quieter.contains(point) {
            Some(SettingChange::Volume(volume.saturating_sub(VOLUME_FINE_STEP)))
        } else if controls.louder.contains(point) {
            Some(SettingChange::Volume(volume.saturating_add(VOLUME_FINE_STEP).min(MAX_VOLUME)))
        } else if controls.apply.contains(point) {
            Some(SettingChange::Proxy(self.settings.proxy()))
        } else if let Some(&(kind, _)) = controls.kinds.iter().find(|(_, rect)| rect.contains(point)) {
            self.settings.kind = kind;
            // None goes at once; a proxy waits for its host and port.
            (kind == Kind::None).then_some(SettingChange::Proxy(ProxyView::None))
        } else {
            None
        };
        self.unfocus_settings();
        if let Some(change) = change {
            self.change(change);
        }
        // The panel takes every press on it.
        panel_rect(self.settings_area(), PANEL_WIDTH, self.settings_height()).contains(point)
    }
}

/// Which of a setting's two buttons `point` is on: true for `on`, false
/// for `off`, none for neither.
fn one_of_two(on: Rect, off: Rect, point: Point) -> Option<bool> {
    if on.contains(point) {
        Some(true)
    } else if off.contains(point) {
        Some(false)
    } else {
        None
    }
}
