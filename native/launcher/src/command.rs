//! The command line: `--install` (Linux), `--uninstall-from` (Windows),
//! `--uninstall`, the macOS move to Applications, or the browser run.

use std::ffi::OsString;

use crate::Launcher;

/// Runs what the arguments ask for, and returns the exit code to end
/// with, if any.
///
/// # Errors
/// What went wrong, in words for the user.
pub fn run(arguments: &[OsString]) -> Result<Option<i32>, String> {
    let first = arguments.first().and_then(|argument| argument.to_str());
    if first == Some("--install") {
        let own = std::env::current_exe().map_err(|error| format!("cannot find this program: {error}"))?;
        #[cfg(target_os = "linux")]
        return crate::unix::install_linux(&own).map(|()| None);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = own;
            return Err(String::from("--install is Linux's; on macOS drag NeoTeletext to Applications, on Windows run NeoTeletext-Setup.exe"));
        }
    }
    #[cfg(windows)]
    if first == Some(crate::windows::UNINSTALL_FROM) {
        let root = arguments.get(1).ok_or("--uninstall-from needs a folder")?;
        let and_settings = arguments.get(2).and_then(|argument| argument.to_str()) == Some(crate::windows::AND_SETTINGS);
        return crate::windows::uninstall_from(std::path::Path::new(root), and_settings).map(|()| None);
    }
    // Linux runs only under Wayland (DEC-7604 items 1 and 2), and this is
    // looked for before a version is chosen: a session that cannot run the
    // browser then starts none and counts no trial's start, so it never
    // rolls an update back to a version that still ran under X11. Removal
    // needs no display.
    #[cfg(target_os = "linux")]
    if first != Some("--uninstall") {
        confine::display::require_wayland(tell_desktop)?;
    }
    let launcher = Launcher::this()?;
    if first == Some("--uninstall") {
        #[cfg(windows)]
        return crate::windows::uninstall(&launcher).map(|()| None);
        #[cfg(not(windows))]
        return crate::unix::uninstall(&launcher).map(|()| None);
    }
    #[cfg(target_os = "macos")]
    if let Some(bundle) = &launcher.layout.bundle
        && crate::must_move(bundle)
    {
        return crate::offer_move(bundle).map(|()| None);
    }
    launcher.run(arguments)
}

/// Shows `text` under `heading` on the desktop as a critical notification
/// (DEC-7604 item 2), since a person who starts the browser from its menu
/// entry never sees standard error.
#[cfg(target_os = "linux")]
fn tell_desktop(heading: &str, text: &str) {
    if let Err(error) = dbus::notify_critical(confine::display::APPLICATION, confine::display::DESKTOP_ENTRY, heading, text) {
        eprintln!("neoteletext: the desktop could not be told that X11 is not supported: {error}");
    }
}
