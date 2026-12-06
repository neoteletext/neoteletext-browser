//! The environment each role is given: only what it needs (requirement
//! 3.7).

use std::ffi::OsString;

use crate::Role;

/// What a process needs of the environment to start at all on this
/// platform; on Windows an `AppContainer` also needs the user's profile
/// folders, or it cannot be created.
#[cfg(windows)]
const ENVIRONMENT_NEEDED: &[&str] = &[
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "LOCALAPPDATA",
    "APPDATA",
    "PROGRAMDATA",
    "ALLUSERSPROFILE",
    "USERNAME",
    "HOMEDRIVE",
    "HOMEPATH",
];
#[cfg(not(windows))]
const ENVIRONMENT_NEEDED: &[&str] = &[];
/// What the interface needs besides: the window system, the user's
/// folders for fonts and preferences, the locale, and its own
/// diagnostics. Not the session bus's address: nothing in the interface
/// uses D-Bus (decision 86). Neither `DISPLAY` nor `XAUTHORITY`: X11 is
/// not supported, and an interface that could name an X server, Xwayland
/// included, could type into and read every other X client (DEC-7604 item
/// 3).
const ENVIRONMENT_WINDOW: &[&str] = &[
    "HOME",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "TMPDIR",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_TYPE",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_DATA_DIRS",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "NEOTELETEXT_FRAME_TRACE",
];
/// What the interface is given besides in a debug build: the switch with
/// which a check opens the browser's window without taking the focus from
/// what the person at the computer is using (TODO-1258). A release build
/// reads none.
#[cfg(debug_assertions)]
const ENVIRONMENT_WINDOW_DEBUG: &[&str] = &["NEOTELETEXT_BACKGROUND"];
#[cfg(not(debug_assertions))]
const ENVIRONMENT_WINDOW_DEBUG: &[&str] = &[];
/// What the sound helper needs: the sound server and the user's sound
/// configuration, and its own diagnostics.
const ENVIRONMENT_SOUND: &[&str] =
    &["HOME", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME", "PULSE_SERVER", "PULSE_RUNTIME_PATH", "PIPEWIRE_RUNTIME_DIR", "NEOTELETEXT_AUDIO_TRACE"];
/// What a decoder is given: only the sound trace's switch, with which it
/// writes a script's play that started nothing beside the sound helper's
/// trace (TODO-6446, DEC-7924). It names no file, address or key.
const ENVIRONMENT_DECODER: &[&str] = &["NEOTELETEXT_AUDIO_TRACE"];
/// What the trusted core needs: where its settings are, and in a debug
/// build the phone keyboard's relay override a test asks for. A release
/// build does not pass the relay (finding F-64, decision 100 item 3): the
/// phone keyboard pairs with qrkeyboard.com, and an attacker's relay must
/// not be honoured. The core itself reads the variable only in a debug
/// build, so this keeps the two in step.
#[cfg(debug_assertions)]
const ENVIRONMENT_CORE: &[&str] = &["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "NEOTELETEXT_QRKEYBOARD_RELAY"];
#[cfg(not(debug_assertions))]
const ENVIRONMENT_CORE: &[&str] = &["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME"];

/// What the updater needs: the home folder, under which macOS keeps its
/// staging folder (`installation-and-updates.md` section 4.1), and in a
/// debug build the fault point a test asks for (section 13); a release
/// build reads none.
#[cfg(debug_assertions)]
const ENVIRONMENT_UPDATER: &[&str] = &["HOME", "NEOTELETEXT_FAULT"];
#[cfg(not(debug_assertions))]
const ENVIRONMENT_UPDATER: &[&str] = &["HOME"];

/// The timed test's settings variable (the protocol crate's
/// `timed_test::SETTINGS_VARIABLE`, which this crate does not depend on).
const TIMED_TEST_SETTINGS: &str = "NEOTELETEXT_TIMED_TEST";

/// The environment a process of `role` is given, taken from this
/// process's: only what it needs, nothing else.
#[must_use]
pub fn environment(role: Role) -> Vec<(OsString, OsString)> {
    let extra: &[&str] = match role {
        Role::Interface => ENVIRONMENT_WINDOW,
        Role::Sound => ENVIRONMENT_SOUND,
        Role::Core => ENVIRONMENT_CORE,
        Role::Updater => ENVIRONMENT_UPDATER,
        Role::Decoder => ENVIRONMENT_DECODER,
        Role::Script | Role::Instruments | Role::Network => &[],
    };
    let debug: &[&str] = if role == Role::Interface { ENVIRONMENT_WINDOW_DEBUG } else { &[] };
    let mut names: Vec<&str> = ENVIRONMENT_NEEDED.iter().chain(extra).chain(debug).copied().collect();
    // The timed test's settings (page-rules.md RULE-66), only in its own
    // build: what the shipped browser is given is unchanged.
    if cfg!(feature = "timed-test") && matches!(role, Role::Interface | Role::Decoder | Role::Sound) {
        names.push(TIMED_TEST_SETTINGS);
    }
    names.sort_unstable();
    names.dedup();
    names.into_iter().filter_map(|name| std::env::var_os(name).map(|value| (OsString::from(name), value))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finding F-64 (decision 100 item 3): the phone keyboard's relay
    /// override is a debug-build variable only, so a release build never
    /// passes it to the trusted core; the core reads it only in a debug
    /// build too. On the code before, it was passed in every build, so in
    /// a release build this assertion failed.
    #[test]
    fn the_relay_override_is_a_debug_build_variable() {
        let present = ENVIRONMENT_CORE.contains(&"NEOTELETEXT_QRKEYBOARD_RELAY");
        assert_eq!(present, cfg!(debug_assertions), "the relay override must be passed only in a debug build");
    }

    /// DEC-7604 item 3: the interface is told of no X server, so neither
    /// the display's name nor its authority file is in what it is given.
    /// On the code before both were passed.
    #[test]
    fn the_interface_is_told_of_no_x_server() {
        for name in ["DISPLAY", "XAUTHORITY"] {
            assert!(!ENVIRONMENT_WINDOW.contains(&name) && !ENVIRONMENT_WINDOW_DEBUG.contains(&name), "{name} is passed to the interface");
        }
        assert!(ENVIRONMENT_WINDOW.contains(&"WAYLAND_DISPLAY"), "the Wayland display is still named");
    }

    /// TODO-1258: the switch that opens the window without taking the
    /// focus is a debug-build variable only, as the interface reads it only
    /// in a debug build.
    #[test]
    fn the_background_switch_is_a_debug_build_variable() {
        assert_eq!(ENVIRONMENT_WINDOW_DEBUG.contains(&"NEOTELETEXT_BACKGROUND"), cfg!(debug_assertions));
        assert!(!ENVIRONMENT_WINDOW.contains(&"NEOTELETEXT_BACKGROUND"), "the release list never has it");
    }
}
