use super::*;
use alloc::vec::Vec;

use crate::browser::local_access::LOCAL_NETWORK_SETTING;
use crate::browser::{Browser, Frame, Key, Modifiers, Output};
use crate::geometry::{Point, Rect};
use crate::settings::{ProxyView, SettingChange, SettingsView, UpdateView};
use crate::test_canvas::Recorder;

fn view() -> SettingsView {
    SettingsView {
        home: "neoteletext:home".into(),
        sound: true,
        volume: 80,
        proxy: ProxyView::None,
        restore_session: true,
        channels_may_know: true,
        aspect: false,
        wheel_inverted: false,
        regis_contain: true,
        paint_gradually: true,
        share_connections: true,
        tab_pictures: true,
        regis_font: String::new(),
        naplps_font: String::new(),
        refusal: None,
        loopback_exemption: None,
        proxy_address: None,
    }
}

fn open() -> Browser {
    let mut browser = Browser::new(Frame { left_inset: 0.0, window_buttons: false });
    browser.set_settings(view());
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 0);
    browser.toggle_settings();
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 0);
    browser.take_outputs();
    browser
}

fn press(browser: &mut Browser, rect: Rect) -> Vec<Output> {
    assert!(browser.settings_press(Point::new(f64::midpoint(rect.x0, rect.x1), f64::midpoint(rect.y0, rect.y1))));
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 0);
    browser.take_outputs()
}

fn typed(browser: &mut Browser, text: &str) {
    browser.key(Key::Text(text), Modifiers::default(), 0);
}

/// Where `field` was last drawn.
fn field_at(browser: &Browser, field: Field) -> Rect {
    browser.settings.controls.fields.iter().find(|(each, _)| *each == field).map(|&(_, rect)| rect).unwrap()
}

/// TODO-7757 step 7: any volume from 0 to 100 is set, not only the tens
/// the old buttons stepped through: typed in the volume's field and sent
/// on Enter; stepped by one with Up and Down and with the buttons, and by
/// ten with Page Up and Page Down, each sent at once; held to 0 to 100;
/// and anything else typed goes to the trusted core to refuse.
#[test]
fn the_panel_sets_any_volume() {
    let mut browser = open();
    let volume = field_at(&browser, Field::Volume);
    assert_eq!(press(&mut browser, volume), [Output::TextInput(true)]);
    typed(&mut browser, "37");
    browser.key(Key::Enter, Modifiers::default(), 0);
    assert_eq!(browser.take_outputs(), [Output::TextInput(false), Output::Setting(SettingChange::Volume(37))], "what is typed replaces 80");

    browser.set_settings(SettingsView { volume: 37, ..view() });
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 0);
    let (quieter, louder) = (browser.settings.controls.quieter, browser.settings.controls.louder);
    assert_eq!(press(&mut browser, louder), [Output::Setting(SettingChange::Volume(38))]);
    assert_eq!(press(&mut browser, quieter), [Output::Setting(SettingChange::Volume(36))]);

    assert_eq!(press(&mut browser, volume), [Output::TextInput(true)]);
    let mut stepped = |key| {
        browser.key(key, Modifiers::default(), 0);
        browser.take_outputs()
    };
    assert_eq!(stepped(Key::Up), [Output::Setting(SettingChange::Volume(38))]);
    assert_eq!(stepped(Key::Up), [Output::Setting(SettingChange::Volume(39))], "from the step shown, before the trusted core answers");
    assert_eq!(stepped(Key::PageDown), [Output::Setting(SettingChange::Volume(29))]);
    assert_eq!(stepped(Key::Down), [Output::Setting(SettingChange::Volume(28))]);
    for _ in 0..4 {
        stepped(Key::PageDown);
    }
    assert_eq!(stepped(Key::PageDown), [Output::Setting(SettingChange::Volume(0))], "never below 0");
    for _ in 0..10 {
        stepped(Key::PageUp);
    }
    assert_eq!(stepped(Key::Up), [Output::Setting(SettingChange::Volume(100))], "never above 100");
    assert_eq!(browser.settings.volume.text(), "100", "the field shows the step");

    typed(&mut browser, "x");
    browser.key(Key::Enter, Modifiers::default(), 0);
    assert_eq!(
        browser.take_outputs(),
        [Output::TextInput(false), Output::Setting(SettingChange::Volume(NOT_A_VOLUME))],
        "not a volume: the trusted core refuses it, as the panel decides nothing"
    );
}

/// `installation-and-updates.md` section 3.4: the panel says the
/// version and the trusted core's word, offers Install only when the
/// trusted core offers a version, and asks for checking on or off.
#[test]
fn the_panel_offers_an_update_only_when_the_trusted_core_does() {
    let mut browser = open();
    assert_eq!(browser.settings.controls.updates_on, Rect::ZERO, "no updates row before the trusted core says");
    browser.set_update(UpdateView { version: "0.1.0".into(), status: "NeoTeletext is up to date".into(), offer: None, checking: true });
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, 1440.0, 900.0, 0);
    assert!(canvas.texts.iter().any(|(_, text)| text == crate::COPYRIGHT), "the copyright under the version, as an About panel says it");
    assert_eq!(browser.settings.controls.install, Rect::ZERO, "nothing to install");
    let off = browser.settings.controls.updates_off;
    assert_eq!(press(&mut browser, off), [Output::Setting(SettingChange::CheckUpdates(false))]);
    browser.set_update(UpdateView { version: "0.1.0".into(), status: "NeoTeletext 0.2.0 is available".into(), offer: Some("0.2.0".into()), checking: true });
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 0);
    let install = browser.settings.controls.install;
    assert_ne!(install, Rect::ZERO);
    assert_eq!(press(&mut browser, install), [Output::InstallUpdate]);
    let on = browser.settings.controls.updates_on;
    assert_eq!(press(&mut browser, on), [Output::Setting(SettingChange::CheckUpdates(true))]);
}

/// Requirement 19.3: each control asks the trusted core for its change.
#[test]
fn each_control_asks_for_its_change() {
    let mut browser = open();
    let controls = &browser.settings.controls;
    let (this_page, off, quieter, louder) = (controls.this_page, controls.sound_off, controls.quieter, controls.louder);
    let socks = controls.kinds[2].1;
    let none = controls.kinds[0].1;
    let home = controls.fields[0].1;
    assert_eq!(press(&mut browser, this_page), [Output::Setting(SettingChange::HomeIsThisPage)]);
    assert_eq!(press(&mut browser, off), [Output::Setting(SettingChange::Sound(false))]);
    assert_eq!(press(&mut browser, quieter), [Output::Setting(SettingChange::Volume(79))]);
    assert_eq!(press(&mut browser, louder), [Output::Setting(SettingChange::Volume(81))]);
    // A proxy's kind waits for its host and port.
    assert_eq!(press(&mut browser, socks), []);
    let (host, port, apply) = (field_at(&browser, Field::ProxyHost), field_at(&browser, Field::ProxyPort), browser.settings.controls.apply);
    assert_eq!(press(&mut browser, host), [Output::TextInput(true)]);
    typed(&mut browser, "127.0.0.1");
    browser.key(Key::Tab, Modifiers::default(), 0);
    assert_eq!(browser.settings.focus, Some(Field::ProxyPort));
    typed(&mut browser, "1080");
    browser.take_outputs();
    assert_eq!(
        press(&mut browser, apply),
        [Output::TextInput(false), Output::Setting(SettingChange::Proxy(ProxyView::Socks5 { host: "127.0.0.1".into(), port: 1080 }))]
    );
    let _ = port;
    assert_eq!(press(&mut browser, none), [Output::Setting(SettingChange::Proxy(ProxyView::None))]);
    let (restore, home_at_start) = (browser.settings.controls.restore_on, browser.settings.controls.restore_off);
    assert_eq!(press(&mut browser, home_at_start), [Output::Setting(SettingChange::RestoreSession(false))]);
    assert_eq!(press(&mut browser, restore), [Output::Setting(SettingChange::RestoreSession(true))]);
    // REQ-6351: the wheel's two buttons ask for the change, and a notch is
    // the other way only while the trusted core's view says inverted.
    let (normal, inverted) = (browser.settings.controls.wheel_normal, browser.settings.controls.wheel_inverted);
    assert_eq!(press(&mut browser, inverted), [Output::Setting(SettingChange::WheelInverted(true))]);
    assert_eq!(press(&mut browser, normal), [Output::Setting(SettingChange::WheelInverted(false))]);
    assert!((browser.wheel_notches(1.0) - 1.0).abs() < f64::EPSILON, "as it comes until the trusted core says");
    browser.set_settings(SettingsView { wheel_inverted: true, ..view() });
    assert!((browser.wheel_notches(1.0) + 1.0).abs() < f64::EPSILON, "inverted");
    browser.set_settings(view());
    // REQ-6363: the two ways of fitting a ReGIS picture ask for the change.
    let (contain, teletext) = (browser.settings.controls.regis_contain, browser.settings.controls.regis_teletext);
    assert_eq!(press(&mut browser, teletext), [Output::Setting(SettingChange::RegisContain(false))]);
    assert_eq!(press(&mut browser, contain), [Output::Setting(SettingChange::RegisContain(true))]);
    // ANIM-15 (REQ-6536): drawings painted gradually, or at once.
    let (gradual, whole) = (browser.settings.controls.paint_gradual, browser.settings.controls.paint_whole);
    assert_eq!(press(&mut browser, whole), [Output::Setting(SettingChange::PaintGradually(false))]);
    assert_eq!(press(&mut browser, gradual), [Output::Setting(SettingChange::PaintGradually(true))]);
    // REQ-6982: a channel's tabs share a connection, or have one each.
    let (shared, separate) = (browser.settings.controls.connections_shared, browser.settings.controls.connections_separate);
    assert_eq!(press(&mut browser, separate), [Output::Setting(SettingChange::ShareConnections(false))]);
    assert_eq!(press(&mut browser, shared), [Output::Setting(SettingChange::ShareConnections(true))]);
    // REQ-6886 item 9: tab pictures on or off.
    let (on, off) = (browser.settings.controls.tab_pictures_on, browser.settings.controls.tab_pictures_off);
    assert_eq!(press(&mut browser, off), [Output::Setting(SettingChange::TabPictures(false))]);
    assert_eq!(press(&mut browser, on), [Output::Setting(SettingChange::TabPictures(true))]);
    // VS-112 and open question Q16: Allow and Never ask for the change;
    // "Which…" shows the list in the panel, and its close button goes back
    // to the settings.
    let (allow, never) = (browser.settings.controls.know_allow, browser.settings.controls.know_never);
    assert_eq!(press(&mut browser, never), [Output::Setting(SettingChange::ChannelsMayKnow(false))]);
    assert_eq!(press(&mut browser, allow), [Output::Setting(SettingChange::ChannelsMayKnow(true))]);
    let manage = browser.settings.controls.manage_known;
    assert_eq!(press(&mut browser, manage), [Output::Known(crate::viewer_state::KnownRequest::Panel(true))], "the list takes the settings panel");
    assert!(browser.known_open() && browser.settings_open() && !browser.console_open());
    let close = browser.settings.controls.close;
    assert_eq!(press(&mut browser, close), [Output::Known(crate::viewer_state::KnownRequest::Panel(false))], "back to the settings");
    assert!(!browser.known_open() && browser.settings_open());
    // A field's change goes on Enter.
    press(&mut browser, home);
    browser.key(Key::Text("a"), Modifiers { command: true, ..Modifiers::default() }, 0);
    typed(&mut browser, "news.example");
    browser.key(Key::Enter, Modifiers::default(), 0);
    assert_eq!(browser.take_outputs(), [Output::TextInput(false), Output::Setting(SettingChange::Home("news.example".into()))]);
}

/// Requirement 19.3: a refusal is the trusted core's, shown as sent;
/// the panel shows the settings it was sent.
#[test]
fn the_panel_shows_the_settings_and_the_refusal() {
    let mut browser = open();
    browser.set_settings(SettingsView {
        refusal: Some("Not an address on this computer or the local network".into()),
        proxy: ProxyView::Http { host: "proxy.example".into(), port: 3128 },
        ..view()
    });
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, 1440.0, 900.0, 0);
    let texts: Vec<&str> = canvas.texts.iter().map(|(_, text)| text.as_str()).collect();
    for expected in
        ["Settings", "neoteletext:home", "80", LOCAL_NETWORK_SETTING, "proxy.example", "3128", "Not an address on this computer or the local network"]
    {
        assert!(texts.contains(&expected), "{expected} in {texts:?}");
    }
    assert!(browser.settings_key(Key::Escape, Modifiers::default()) == Some(true) && !browser.settings_open(), "Escape closes it");
}

/// DEC-1761: Noto Teletext is the only font, so the panel offers no choice of
/// one.
#[test]
fn the_panel_offers_no_font() {
    let mut browser = open();
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, 1440.0, 900.0, 0);
    let texts: Vec<&str> = canvas.texts.iter().map(|(_, text)| text.as_str()).collect();
    for gone in ["Page font", "Noto Teletext", "Bedstead"] {
        assert!(!texts.contains(&gone), "{gone} in {texts:?}");
    }
}

#[test]
fn the_gear_and_its_shortcut_open_the_panel() {
    let mut browser = Browser::new(Frame { left_inset: 0.0, window_buttons: false });
    browser.draw(&mut Recorder::new(), 1440.0, 900.0, 0);
    let gear = browser.regions.gear;
    browser.pointer_moved(f64::midpoint(gear.x0, gear.x1), f64::midpoint(gear.y0, gear.y1), 0);
    browser.pointer_pressed(&mut Recorder::new(), false, 0);
    assert!(browser.settings_open());
    browser.key(Key::Text(","), Modifiers { command: true, ..Modifiers::default() }, 0);
    assert!(!browser.settings_open());
}

#[test]
fn the_mouse_selects_in_a_field() {
    let (mut browser, mut canvas) = crate::browser::fixture::browser();
    browser.toggle_settings();
    browser.draw(&mut canvas, crate::browser::fixture::WIDTH, crate::browser::fixture::HEIGHT, 0);
    let home = browser.settings.controls.fields[0].1;
    crate::browser::field_mouse::tests::the_mouse_selects(&mut browser, &mut canvas, home);
}

/// REQ-2402, TODO-1251 (decision 78): on Windows the trusted core gives the
/// administrator's loopback exemption, and the panel says why it is needed
/// and shows the command with the fetcher container's SID, which Copy puts
/// on the clipboard; with none, as on macOS and Linux, the panel says
/// nothing of it. Before, the panel had no such line.
#[test]
fn the_panel_gives_the_loopback_exemption_when_there_is_one() {
    let command = "CheckNetIsolation.exe LoopbackExempt -a -p=S-1-15-2-1-2-3-4-5-6-7";
    let mut browser = open();
    browser.set_settings(SettingsView { loopback_exemption: Some(command.into()), ..view() });
    browser.set_update(UpdateView { version: "0.1.0".into(), status: "This copy was not installed by the installer".into(), offer: None, checking: true });
    let mut canvas = Recorder::new();
    // A window lower than the panel, with the updates' rows, as the
    // virtual machine's was.
    browser.draw(&mut canvas, 900.0, 650.0, 0);
    let texts: Vec<&str> = canvas.texts.iter().map(|(_, text)| text.as_str()).collect();
    for expected in
        ["This computer's channels need an administrator to run once:", "CheckNetIsolation.exe LoopbackExempt -a", "-p=S-1-15-2-1-2-3-4-5-6-7", "Copy"]
    {
        assert!(texts.contains(&expected), "{expected} in {texts:?}");
    }
    // Below the local network it concerns, clear of every other control
    // (seen overlapping the updates' lines in the Windows virtual machine
    // on 4 November 2026, when it was placed from the panel's foot).
    let copy = browser.settings.controls.copy_exemption;
    let controls = &browser.settings.controls;
    for (_, field) in &controls.fields {
        assert!(copy.y0 >= field.y1, "{copy:?} below {field:?}");
    }
    browser.take_outputs();
    assert_eq!(press(&mut browser, copy), [Output::Copy(command.into())]);

    let mut browser = open();
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, 1440.0, 1200.0, 0);
    let texts: Vec<&str> = canvas.texts.iter().map(|(_, text)| text.as_str()).collect();
    assert!(!texts.iter().any(|text| text.contains("CheckNetIsolation") || text.contains("administrator")), "{texts:?}");
    assert_eq!(browser.settings.controls.copy_exemption, Rect::default());
}

/// Renderer parity PAR-35: each picture language's font is chosen through
/// the file dialog and goes back to the one compiled in by a change; the
/// panel names the file the trusted core says is in force.
#[test]
fn each_picture_language_has_a_font_to_choose() {
    let mut browser = open();
    let [regis_choose, naplps_choose] = browser.settings.controls.font_choose;
    let [regis_built_in, naplps_built_in] = browser.settings.controls.font_built_in;
    assert_eq!(press(&mut browser, regis_choose), [Output::OpenFile(crate::browser::OpenKind::RegisFont)]);
    assert_eq!(press(&mut browser, naplps_choose), [Output::OpenFile(crate::browser::OpenKind::NaplpsFont)]);
    assert_eq!(press(&mut browser, regis_built_in), [Output::Setting(SettingChange::BuiltInFont(crate::canvas::PictureLanguage::Regis))]);
    assert_eq!(press(&mut browser, naplps_built_in), [Output::Setting(SettingChange::BuiltInFont(crate::canvas::PictureLanguage::Naplps))]);
    browser.set_settings(SettingsView { naplps_font: "mine.strokes".into(), ..view() });
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, 1440.0, 900.0, 0);
    assert!(canvas.texts.iter().any(|(_, text)| text == "mine.strokes"), "the font in force is named");
}

/// DEC-637 version 4 item 3: the address the proxy's name resolved to is
/// shown beside the proxy, on its row, clear of the kinds; none is shown
/// without one.
#[test]
fn the_panel_shows_the_proxys_resolved_address() {
    let mut browser = open();
    browser.set_settings(SettingsView { proxy_address: Some("203.0.113.9:3128".into()), ..view() });
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, 900.0, 650.0, 0);
    let shown = canvas.texts.iter().find(|(_, text)| text == "at 203.0.113.9:3128").map(|(at, _)| *at);
    let Some(at) = shown else { panic!("no address in {:?}", canvas.texts) };
    let kinds = &browser.settings.controls.kinds;
    assert!(kinds.iter().all(|(_, rect)| at.x0 >= rect.x1), "{at:?} right of {kinds:?}");
    let mut browser = open();
    browser.set_settings(SettingsView { proxy_address: None, ..view() });
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, 900.0, 650.0, 0);
    assert!(!canvas.texts.iter().any(|(_, text)| text.starts_with("at ")), "{:?}", canvas.texts);
}
